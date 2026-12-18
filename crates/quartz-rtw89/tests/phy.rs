//! Bande de base et radio contre la puce simulée, et chargement des
//! quatre tables du vrai fichier du micrologiciel.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod phy_sim;

use phy_sim::{BB, Sim, XTAL_SI_CTRL};
use quartz_rtw89::channel::{Band, Channel, Efuse, Subband, set_channel};
use quartz_rtw89::elements::{
    self, RTW89_FW_ELEMENT_ID_BB_GAIN, RTW89_FW_ELEMENT_ID_BB_REG, RTW89_FW_ELEMENT_ID_RADIO_A,
    RTW89_FW_ELEMENT_ID_RF_NCTL,
};
use quartz_rtw89::gain::Gains;
use quartz_rtw89::phy::{
    self, H2C_CAT_OUTSRC, H2C_CL_OUTSRC_RF_REG_A, RfPages, antdiv_init, bb_sethw, cfg_txrx_path,
    config_bb_reg, init_bb, init_nctl, init_rf, read_rf, rfe_gpio, write_rf,
};
use quartz_rtw89::{Error, Host};

/// Le vrai fichier du micrologiciel, décompressé, s'il est donné : il
/// n'est jamais dans le dépôt.
const FW: &str = "QUARTZ_RTW89_FW";

#[test]
fn rf_swsi_and_direct_paths() {
    let mut s = Sim::new();
    // SWSI, masque plein : pas de BIT_MASK, valeur entière.
    write_rf(&mut s, 0x18, 0xfffff, 0x1_2345).unwrap();
    assert_eq!(s.rf[0x18], 0x1_2345);
    assert_eq!(s.writes.last(), Some(&(BB + 0x370, 0x0181_2345)));
    // SWSI, champ : BIT_MASK écrit, donnée décalée, bit 31.
    write_rf(&mut s, 0x18, 0xc00, 0x3).unwrap();
    assert_eq!(s.reg(BB + 0x374), 0xc00);
    assert_eq!(s.writes.last(), Some(&(BB + 0x370, 0x8180_0c00)));
    assert_eq!(s.rf[0x18], 0x1_2f45);
    assert_eq!(read_rf(&mut s, 0x18, 0xff).unwrap(), 0x45);
    assert_eq!(s.reg(BB + 0x378), 0x18);
    // Direct (ADSEL) : fenêtre 0xe000 + 4 × adresse.
    write_rf(&mut s, 0x1_0018, 0xfffff, 0x2_0000).unwrap();
    assert_eq!(s.writes.last(), Some(&(BB + 0xe060, 0x2_0000)));
    assert_eq!(read_rf(&mut s, 0x1_0018, 0x3_0000).unwrap(), 2);
    // Bus occupé : Timeout, rien écrit.
    s.swsi_stuck = true;
    let before = s.writes.len();
    assert_eq!(write_rf(&mut s, 0x18, 0xfffff, 0), Err(Error::Timeout));
    assert_eq!(read_rf(&mut s, 0x18, 0xfffff), Err(Error::Timeout));
    assert_eq!(s.writes.len(), before);
}

#[test]
fn bb_pseudo_addresses_wait() {
    let mut s = Sim::new();
    for (addr, us) in [
        (0xfe, 50_000),
        (0xfd, 5_000),
        (0xfc, 1_000),
        (0xfb, 50),
        (0xfa, 5),
        (0xf9, 1),
    ] {
        let before = s.waited;
        config_bb_reg(&mut s, addr, 0);
        assert_eq!(s.waited - before, us);
    }
    config_bb_reg(&mut s, 0x704, 0xbabe_cafe);
    assert!(s.writes.is_empty());
    config_bb_reg(&mut s, 0x704, 0x601e_0500);
    assert_eq!(s.writes, [(0x1_0704, 0x601e_0500)]);
}

#[test]
fn enable_and_reset_bb_rf() {
    let mut s = Sim::new();
    s.xtal[0x80] = 0xff;
    s.xtal[0x81] = 0xff;
    phy::disable_bb_rf(&mut s).unwrap();
    assert_eq!((s.xtal[0x80], s.xtal[0x81]), (0xf8, 0xf8));
    phy::reset_bb_rf(&mut s).unwrap();
    assert_eq!(s.reg(0x0) & 0x0003_0000, 0x0003_0000); // SYS_FUNC_EN (octet 2)
    assert_eq!(s.reg(0x2f0) & 0x2_0000, 0x2_0000);
    assert_eq!((s.xtal[0x80], s.xtal[0x81]), (0xc7, 0xc7));
    assert_eq!(s.reg(0x8040) & 0xff, 0x0e);
    assert!(s.writes.iter().any(|&(a, _)| a == XTAL_SI_CTRL));
}

#[test]
fn rf_pages_format_and_split() {
    let mut s = Sim::new();
    let mut pages = RfPages::new();
    // 1 200 lignes ≥ 0x100, une < 0x100, une attente.
    let mut table: Vec<(u32, u32)> = (0..1200u32).map(|i| (0x100 + (i & 0xff), i)).collect();
    table.push((0x18, 5));
    table.push((0xfe, 0));
    init_rf(&mut s, table.iter().copied(), 2, 1, &mut pages).unwrap();
    assert_eq!(pages.len(), 1200);
    let cmds: Vec<_> = pages.h2c().collect();
    assert_eq!(cmds.len(), 3);
    for (i, c) in cmds.iter().enumerate() {
        assert_eq!(
            (c.cat, c.class, usize::from(c.func)),
            (H2C_CAT_OUTSRC, H2C_CL_OUTSRC_RF_REG_A, i)
        );
    }
    assert_eq!(
        cmds.iter().map(|c| c.payload.len()).collect::<Vec<_>>(),
        [2000, 2000, 800]
    );
    // Premier mot : le32(0x100 << 20 | 0).
    assert_eq!(&cmds[0].payload[..4], &0x1000_0000u32.to_le_bytes());
    assert_eq!(
        &cmds[2].payload[796..],
        &((0x1afu32 << 20) | 1199).to_le_bytes()
    );
    // Au-delà de 1 500 mots : perdus et comptés.
    let big: Vec<(u32, u32)> = (0..1600u32).map(|i| (0x200, i)).collect();
    init_rf(&mut s, big.iter().copied(), 2, 1, &mut pages).unwrap();
    assert_eq!((pages.len(), pages.dropped()), (1500, 100));
    assert_eq!(pages.h2c().count(), 3);
}

#[test]
fn rfe_gpio_rfe_2() {
    let mut s = Sim::new();
    rfe_gpio(&mut s, 2);
    // GPIO 16 et 17 : RFE_SEL0_A2 + 4, bits 1:0 et 3:2 à 0 (chemin A).
    assert!(s.writes.contains(&(BB + 0x340, 0)));
    assert_eq!(s.bb(0x5890), 1 << 16); // 16 inversé, 17 non
    assert_eq!(s.bb(0x5888), 0x88); // ANTSEL_0 pour 16 et 17
    assert_eq!(s.reg(0x2d8) & 0xff, 0x88);
    let mut s = Sim::new();
    rfe_gpio(&mut s, 1);
    assert!(s.writes.is_empty());
}

#[test]
fn antenna_diversity_is_set_for_rfe_2_like_linux() {
    let mut s = Sim::new();
    s.regs.insert(BB + 0x5868, 0x1003);
    s.regs.insert(BB + 0x0728, 0x100F);
    s.regs.insert(BB + 0x586C, 0x0283_F0F0);
    antdiv_init(&mut s, 2);
    assert_eq!(s.bb(0x5868), 0);
    assert_eq!(s.bb(0x0728), 0);
    assert_eq!(s.bb(0x5870), 0x0100);
    // Puis rtw89_phy_antdiv_set_ant, antenne RF_A : principale (0) en
    // réception et en émission, auxiliaire (1) en réception de secours.
    assert_eq!(s.bb(0x586C), 0x0020_0100);
    let mut s = Sim::new();
    antdiv_init(&mut s, 1);
    assert!(s.writes.is_empty());
}

#[test]
fn nctl_waits_and_reports() {
    let mut s = Sim::new();
    init_nctl(&mut s, [(0x8000, 0x8)].into_iter(), 2, 1).unwrap();
    assert_eq!(s.bb(0x8000), 0x8);
    assert_eq!(s.bb(0x5864) >> 27 & 3, 3); // nctl_post_defs
    // Un bloc qui ne répond pas : tout est écrit, puis Timeout.
    struct Deaf(Sim);
    impl Host for Deaf {
        fn read32(&mut self, o: u32) -> u32 {
            if o == BB + 0x8080 {
                0
            } else {
                self.0.read32(o)
            }
        }
        fn write32(&mut self, o: u32, v: u32) {
            self.0.write32(o, v);
        }
        fn read8(&mut self, o: u32) -> u8 {
            self.0.read8(o)
        }
        fn write8(&mut self, o: u32, v: u8) {
            self.0.write8(o, v);
        }
        fn read16(&mut self, o: u32) -> u16 {
            self.0.read16(o)
        }
        fn write16(&mut self, o: u32, v: u16) {
            self.0.write16(o, v);
        }
        fn pause(&mut self, us: u32) {
            self.0.pause(us);
        }
    }
    let mut d = Deaf(Sim::new());
    assert_eq!(
        init_nctl(&mut d, [(0x8000, 0x8)].into_iter(), 2, 1),
        Err(Error::Timeout)
    );
    assert_eq!(d.0.bb(0x8000), 0x8);
    assert_eq!(d.0.bb(0x78fc), 0);
    assert!(d.0.waited >= 1000);
}

#[test]
fn set_channel_programs_rf18_and_gains() {
    let mut gains = Gains::new();
    gains.lna_gain[0] = [1, 2, 3, 4, 5, 6, -7];
    gains.tia_gain[1] = [8, 9];
    let efuse = Efuse::default();

    let mut s = Sim::new();
    s.rf[0x18] = 0xf_ffff;
    let ch = Channel::new(6, Band::Band2G).unwrap();
    set_channel(&mut s, &gains, &efuse, &ch).unwrap();
    // RF 0x18 : canal 6, bande 2G, BW 20 (3 << 10), BW2.
    assert_eq!(s.rf[0x18] & 0xff, 6);
    assert_eq!(s.rf[0x18] & 0x3_0300, 0);
    assert_eq!(s.rf[0x18] & 0xfc00, 0x0c00 | 0x1000);
    assert_eq!(s.rf[0x3f], 0x1b);
    // Gains LNA en 2G : 0x4678 octets 2 et 3, 0x467c, 0x4680.
    assert_eq!(s.bb(0x4678) >> 16, 0x0201);
    assert_eq!(s.bb(0x467c), 0x0605_0403);
    assert_eq!(s.bb(0x4680) & 0xff, 0xf9);
    // Rapports PPDU rallumés à la sortie.
    assert_eq!(s.reg(0xce40), 0x2b);

    let ch = Channel::new(36, Band::Band5G).unwrap();
    set_channel(&mut s, &gains, &efuse, &ch).unwrap();
    assert_eq!(s.rf[0x18] & 0xff, 36);
    assert_eq!(s.rf[0x18] & 0x3_0300, 0x1_0100);
    assert_eq!(s.bb(0x4664) >> 16, 0x0908);
    assert_eq!(s.bb(0x49c0) & 0x7f, 51); // SCO
}

#[test]
fn set_channel_lck_recovery_when_unlocked() {
    let mut s = Sim::new();
    s.lock = false;
    let ch = Channel::new(1, Band::Band2G).unwrap();
    set_channel(&mut s, &Gains::new(), &Efuse::default(), &ch).unwrap();
    // MMD remis à zéro, synthétiseur arrêté et relancé (RF 0xa0 bits 3:2).
    assert!(s.rf_writes.iter().any(|&(a, _)| a == 0xd5));
    assert!(
        s.rf_writes
            .iter()
            .any(|&(a, v)| a == 0xa0 && v & 0xc == 0xc)
    );
}

#[test]
fn set_channel_swsi_stuck_still_leaves_help() {
    let mut s = Sim::new();
    s.swsi_stuck = true;
    let ch = Channel::new(1, Band::Band2G).unwrap();
    assert_eq!(
        set_channel(&mut s, &Gains::new(), &Efuse::default(), &ch),
        Err(Error::Timeout)
    );
    // Sortie faite : rapports PPDU et convertisseurs rallumés.
    assert_eq!(s.reg(0xce40), 0x2b);
    assert_eq!(s.bb(0x20fc) >> 24, 0);
    assert!(s.writes.contains(&(BB + 0x20fc, 0x0f00_0000)));
}

#[test]
fn gain_offset_from_efuse() {
    let mut s = Sim::new();
    s.regs.insert(BB + 0x49b0, 0x20); // offset_base
    s.regs.insert(BB + 0x4a00, 0x10); // rssi_base
    let mut efuse = Efuse::default();
    bb_sethw(&mut s, &mut efuse).unwrap();
    assert_eq!((efuse.offset_base, efuse.rssi_base), (0x20, 0x10));
    efuse.offset_valid = true;
    efuse.offset[1] = 2; // 2G OFDM
    efuse.offset[0] = 1; // 2G CCK
    cfg_txrx_path(&mut s, &efuse, Subband::Ch2G);
    // (-2 << 4) + 0x20 = 0 ; (-2 << 4) + 0x10 = -16.
    assert_eq!(s.bb(0x49b0) & 0xff, 0);
    assert_eq!(s.bb(0x4a00) & 0xff, 0xf0);
    // CCK : (-1 << 3) + (0x20 >> 1) = 8.
    assert_eq!(s.bb(0x23ac) & 0x7f, 8);
}

#[test]
fn firmware_tables_load() {
    let Some(file) = std::env::var_os(FW).and_then(|path| std::fs::read(path).ok()) else {
        eprintln!("{FW} absent : essai sauté");
        return;
    };
    let elements = quartz_rtw89::firmware::elements_start(&file)
        .unwrap()
        .unwrap();
    let bb = elements::find(&file, elements, RTW89_FW_ELEMENT_ID_BB_REG, 0).unwrap();
    let gain = elements::find(&file, elements, RTW89_FW_ELEMENT_ID_BB_GAIN, 0).unwrap();
    let radio = elements::find(&file, elements, RTW89_FW_ELEMENT_ID_RADIO_A, 0).unwrap();
    let nctl = elements::find(&file, elements, RTW89_FW_ELEMENT_ID_RF_NCTL, 0).unwrap();
    assert_eq!(
        (bb.len(), gain.len(), radio.len(), nctl.len()),
        (977, 328, 978, 991)
    );
    assert_eq!(bb.pairs().next(), Some((0x704, 0x601e_0500)));
    assert_eq!(radio.pairs().next(), Some((0xf001_0000, 0)));

    let (rfe, cv) = (2, 1);
    let mut s = Sim::new();
    phy::reset_bb_rf(&mut s).unwrap();

    let before = s.writes.len();
    let gains = init_bb(&mut s, bb.pairs(), gain.pairs(), rfe, cv).unwrap();
    let bb_writes = s.writes.len() - before;
    assert!((900..1200).contains(&bb_writes), "{bb_writes} écritures BB");
    assert_eq!(s.writes[before], (BB + 0x704, 0x601e_0500));
    assert_ne!(gains, Gains::new());
    assert_eq!(gains.ignored, 0);

    let mut pages = RfPages::new();
    let before = s.rf_writes.len();
    init_rf(&mut s, radio.pairs(), rfe, cv, &mut pages).unwrap();
    let rf_writes = s.rf_writes.len() - before;
    // 978 lignes moins 9 en-têtes et 3 attentes (0xfe).
    let waits = radio.pairs().skip(9).filter(|&(a, _)| a == 0xfe).count();
    assert_eq!(waits, 3);
    assert_eq!(rf_writes, 978 - 9 - waits);
    let kept = radio
        .pairs()
        .skip(9)
        .filter(|&(a, _)| a != 0xfe && a >= 0x100)
        .count();
    assert!(!pages.is_empty());
    assert_eq!((pages.len(), pages.dropped()), (kept, 0));
    let total: usize = pages.h2c().map(|c| c.payload.len()).sum();
    assert_eq!(total, kept * 4);

    let mut efuse = Efuse::default();
    bb_sethw(&mut s, &mut efuse).unwrap();
    rfe_gpio(&mut s, rfe);
    init_nctl(&mut s, nctl.pairs(), rfe, cv).unwrap();
    cfg_txrx_path(&mut s, &efuse, Subband::Ch2G);

    for (n, band) in [
        (1, Band::Band2G),
        (11, Band::Band2G),
        (36, Band::Band5G),
        (153, Band::Band5G),
    ] {
        let ch = Channel::new(n, band).unwrap();
        set_channel(&mut s, &gains, &efuse, &ch).unwrap();
        assert_eq!(s.rf[0x18] & 0xff, u32::from(n));
    }
    eprintln!(
        "BB {bb_writes} écritures, RF {rf_writes}, pages {} mots en {} H2C, attente {} µs",
        pages.len(),
        pages.h2c().count(),
        s.waited
    );
}

#[test]
fn the_crystal_is_trimmed_from_the_efuse_and_cfo_compensated_like_linux() {
    let mut s = Sim::new();
    s.regs.insert(0x028C, 0xFFFF_0000);
    s.regs.insert(0xD248, 0xFFFF_FFF8);
    phy::cfo_init(&mut s, 0xC5).unwrap();
    // XO aux bits 14:8 et XI aux bits 6:0, sur 7 bits.
    assert_eq!(s.regs[&0x028C], 0xFFFF_4545);
    assert_eq!(s.bb(0x4494) & 1 << 29, 1 << 29);
    assert_eq!(s.bb(0x4490) >> 24 & 0xF, 8);
    // Compensation matérielle (cfo_hw_comp) : B_AX_PWR_UL_CFO_MASK = 6.
    assert_eq!(s.regs[&0xD248], 0xFFFF_FFFE);
}
