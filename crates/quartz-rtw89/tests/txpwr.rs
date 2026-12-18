// SPDX-License-Identifier: BSD-3-Clause
//! La puissance d'émission, contre la bande de base simulée : registres
//! écrits dans l'ordre de Linux, tables choisies comme Linux, et les mots
//! que Linux écrirait pour le vrai fichier du micrologiciel.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::type_complexity
)]

mod phy_sim;

use phy_sim::{BB, Sim};
use quartz_rtw89::channel::{Band, Channel};
use quartz_rtw89::txpwr::{self, Power, Regd, Tables, Trim};

const PWR_BY_RATE: u32 = 0xD2C0;
const PWR_LMT: u32 = 0xD2EC;
const PWR_RU_LMT: u32 = 0xD33C;
const OFST_CTRL: u32 = 0xD204;
const DCFO_OPT: u32 = BB + 0x4494;
const TXFIR0: u32 = BB + 0x2300;

/// Un élément de table de puissance : identifiant, `aid`, façade, taille
/// d'entrée et entrées.
fn txpwr_element(id: u32, aid: u16, rfe: u8, ent_sz: u8, entries: &[&[u8]]) -> Vec<u8> {
    let mut content = Vec::new();
    for e in entries {
        assert_eq!(e.len(), usize::from(ent_sz));
        content.extend_from_slice(e);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&(content.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&aid.to_le_bytes());
    out.extend_from_slice(&[0; 10]);
    out.extend_from_slice(&[0, 0, rfe, ent_sz]);
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    out.extend_from_slice(&content);
    while out.len() % 16 != 0 {
        out.push(0);
    }
    out
}

fn regd_element(ent_sz: u8, entries: &[&[u8]]) -> Vec<u8> {
    let mut out = txpwr_element(20, 7, 0, ent_sz, entries);
    // L'en-tête REGD : trois octets réservés, ent_sz, num_ents.
    out[24..28].copy_from_slice(&[0, 0, 0, ent_sz]);
    out
}

/// Entrée par débit : bande, nss, section, premier débit, nombre, quatre
/// valeurs (unités RF, 0,25 dB), bw et ofdma absents (taille 9).
fn byr(band: u8, rs: u8, shf: u8, len: u8, values: [i8; 4]) -> Vec<u8> {
    let mut e = vec![band, 0, rs, shf, len];
    e.extend(values.map(|v| v as u8));
    e
}

/// Entrée de limite : bw, ntx, section, bf, réglementation, canal, valeur.
fn lmt(bw: u8, rs: u8, bf: u8, regd: u8, ch_idx: u8, v: i8) -> Vec<u8> {
    vec![bw, 0, rs, bf, regd, ch_idx, v as u8]
}

fn ru(ru: u8, regd: u8, ch_idx: u8, v: i8) -> Vec<u8> {
    vec![ru, 0, regd, ch_idx, v as u8]
}

/// Un fichier d'éléments minimal, mais complet.
fn file(extra: &[Vec<u8>]) -> Vec<u8> {
    let mut f = vec![0xAA; 16];
    let byrate = [
        byr(0, 0, 0, 4, [40, 40, 42, 44]),
        byr(0, 1, 0, 4, [60, 58, 56, 54]),
        byr(0, 1, 4, 4, [52, 50, 48, 46]),
        byr(1, 1, 0, 4, [30, 30, 30, 30]),
        // MCS 0 à 3, puis 8 et 9 seulement.
        byr(0, 2, 0, 4, [20, 21, 22, 23]),
        byr(0, 2, 8, 2, [-7, 9, 0, 0]),
        byr(0, 3, 0, 4, [4, 4, 4, 4]),
        // Décalages : -2 et 6 (unités RF), soit -1 et 3 en unités MAC.
        byr(0, 4, 0, 2, [-2, 6, 0, 0]),
        // Hors limites : refusée (CCK n'a que quatre débits).
        byr(0, 0, 2, 4, [99, 99, 99, 99]),
    ];
    let refs: Vec<&[u8]> = byrate.iter().map(Vec::as_slice).collect();
    f.extend(txpwr_element(9, 0, 0, 9, &refs));
    let lmt2 = [
        lmt(0, 0, 0, 0, 0, 36),  // CCK 20 MHz, mondial, canal 1
        lmt(1, 0, 0, 0, 0, 30),  // CCK 40 MHz
        lmt(0, 1, 0, 0, 0, 32),  // OFDM
        lmt(0, 2, 0, 0, 0, 34),  // MCS
        lmt(0, 2, 1, 0, 0, 33),  // MCS BF
        lmt(0, 1, 0, 1, 0, 26),  // OFDM, ETSI
        lmt(0, 1, 0, 1, 0, 24),  // la dernière l'emporte
        lmt(0, 0, 0, 1, 13, 20), // CCK, ETSI, canal 14
        lmt(0, 1, 0, 0, 0, 127), // la dernière mondiale l'emporte : 63
    ];
    let refs: Vec<&[u8]> = lmt2.iter().map(Vec::as_slice).collect();
    f.extend(txpwr_element(10, 0, 0, 7, &refs));
    let lmt5 = [lmt(0, 1, 0, 0, 15, 28), lmt(0, 2, 0, 0, 15, 26)];
    let refs: Vec<&[u8]> = lmt5.iter().map(Vec::as_slice).collect();
    f.extend(txpwr_element(11, 0, 0, 7, &refs));
    let ru2 = [
        ru(0, 0, 0, 10),
        ru(1, 0, 0, 12),
        ru(2, 0, 0, 14),
        ru(2, 1, 0, 8),
    ];
    let refs: Vec<&[u8]> = ru2.iter().map(Vec::as_slice).collect();
    f.extend(txpwr_element(13, 0, 0, 5, &refs));
    let ru5 = [ru(0, 0, 15, 6)];
    let refs: Vec<&[u8]> = ru5.iter().map(Vec::as_slice).collect();
    f.extend(txpwr_element(14, 0, 0, 5, &refs));
    // Forme du spectre (taille 4, sans reg6_pwr) : 2,4 GHz ETSI raide.
    f.extend(txpwr_element(
        16,
        0,
        0,
        4,
        &[&[0, 0, 1, 1], &[0, 1, 1, 3], &[1, 1, 0, 2]],
    ));
    for e in extra {
        f.extend_from_slice(e);
    }
    f
}

fn writes_in(sim: &Sim, lo: u32, hi: u32) -> Vec<(u32, u32)> {
    sim.writes
        .iter()
        .copied()
        .filter(|(a, _)| (lo..hi).contains(a))
        .collect()
}

#[test]
fn channel_1_world_writes_linux_words_in_order() {
    let f = file(&[]);
    let power = Power {
        tables: Tables::find(&f, 16, 2).unwrap(),
        regd: Regd::WORLD,
    };
    let mut sim = Sim::new();
    let ch = Channel::new(1, Band::Band2G).unwrap();
    power.set(&mut sim, &ch).unwrap();

    let by_rate: Vec<u32> = writes_in(&sim, PWR_BY_RATE, PWR_BY_RATE + 28)
        .iter()
        .map(|w| w.1)
        .collect();
    // Unités MAC (÷ 2) ; MCS 8 et 9 : -7 → -4 (décalage arithmétique).
    assert_eq!(
        by_rate,
        [
            u32::from_le_bytes([20, 20, 21, 22]),
            u32::from_le_bytes([30, 29, 28, 27]),
            u32::from_le_bytes([26, 25, 24, 23]),
            u32::from_le_bytes([10, 10, 11, 11]),
            0,
            u32::from_le_bytes([(-4i8) as u8, 4, 0, 0]),
            u32::from_le_bytes([2, 2, 2, 2]),
        ]
    );
    // Décalages : -1 et 3 sur quatre bits.
    assert_eq!(sim.reg(OFST_CTRL) & 0xF_FFFF, 0xF | 3 << 4);
    // Limites : cck_20m, cck_40m, ofdm (63 : valeur 127 ramenée), mcs.
    let limits: Vec<u32> = writes_in(&sim, PWR_LMT, PWR_LMT + 40)
        .iter()
        .map(|w| w.1)
        .collect();
    assert_eq!(limits.len(), 10);
    assert_eq!(limits[0], u32::from_le_bytes([18, 0, 15, 0]));
    assert_eq!(limits[1], u32::from_le_bytes([63, 0, 17, 16]));
    assert!(limits[2..].iter().all(|w| *w == 0));
    let rus: Vec<u32> = writes_in(&sim, PWR_RU_LMT, PWR_RU_LMT + 24)
        .iter()
        .map(|w| w.1)
        .collect();
    assert_eq!(rus, [5, 0, 6, 0, 7, 0]);
    // Forme plate : filtre CCK plat, OFDM 0.
    assert_eq!(sim.reg(TXFIR0), 0x023D_23FF);
    assert_eq!(sim.reg(TXFIR0 + 28), 0x00FF_DFF5);
    assert_eq!(sim.reg(DCFO_OPT) >> 24 & 3, 0);

    // Ordre de rtw8851b_set_txpwr : par débit, décalages, forme, limites,
    // limites RU.
    let order: Vec<u32> = sim
        .writes
        .iter()
        .map(|(a, _)| match *a {
            a if (PWR_BY_RATE..PWR_BY_RATE + 28).contains(&a) => 1,
            OFST_CTRL => 2,
            a if (TXFIR0..TXFIR0 + 32).contains(&a) || a == DCFO_OPT => 3,
            a if (PWR_LMT..PWR_LMT + 40).contains(&a) => 4,
            a if (PWR_RU_LMT..PWR_RU_LMT + 24).contains(&a) => 5,
            a => panic!("écriture inattendue à {a:#x}"),
        })
        .collect();
    assert!(order.windows(2).all(|w| w[0] <= w[1]), "{order:?}");
    assert_eq!(order.len(), 7 + 1 + 9 + 10 + 6);
}

#[test]
fn regulation_falls_back_to_world_and_picks_the_last_entry() {
    let f = file(&[]);
    let etsi = Regd {
        alpha2: *b"FR",
        ghz2: 1,
        ghz5: 1,
    };
    let power = Power {
        tables: Tables::find(&f, 16, 0).unwrap(),
        regd: etsi,
    };
    let mut sim = Sim::new();
    power
        .set(&mut sim, &Channel::new(1, Band::Band2G).unwrap())
        .unwrap();
    let limits = writes_in(&sim, PWR_LMT, PWR_LMT + 8);
    // CCK ETSI absent : la mondiale (18) ; OFDM ETSI : 24 → 12.
    assert_eq!(limits[0].1, u32::from_le_bytes([18, 0, 15, 0]));
    assert_eq!(limits[1].1, u32::from_le_bytes([12, 0, 17, 16]));
    // RU106 ETSI : 8 → 4.
    let rus = writes_in(&sim, PWR_RU_LMT, PWR_RU_LMT + 24);
    assert_eq!(rus[4].1, 4);
    // Forme ETSI 2,4 GHz : CCK raide, OFDM 3.
    assert_eq!(sim.reg(TXFIR0), 0x023D_83FF);
    assert_eq!(sim.reg(DCFO_OPT) >> 24 & 3, 3);

    // Canal 14 : filtre propre, limite CCK ETSI du canal 14.
    let mut sim = Sim::new();
    power
        .set(&mut sim, &Channel::new(14, Band::Band2G).unwrap())
        .unwrap();
    assert_eq!(sim.reg(TXFIR0), 0x023B_13FF);
    assert_eq!(writes_in(&sim, PWR_LMT, PWR_LMT + 4)[0].1, 10);
}

#[test]
fn five_ghz_uses_its_tables_and_leaves_the_cck_filter() {
    let f = file(&[]);
    let power = Power {
        tables: Tables::find(&f, 16, 0).unwrap(),
        regd: Regd::WORLD,
    };
    let mut sim = Sim::new();
    power
        .set(&mut sim, &Channel::new(100, Band::Band5G).unwrap())
        .unwrap();
    assert!(writes_in(&sim, TXFIR0, TXFIR0 + 32).is_empty());
    // OFDM 5 GHz : 30 → 15 ; CCK lu en 2,4 GHz comme Linux.
    let by_rate = writes_in(&sim, PWR_BY_RATE, PWR_BY_RATE + 28);
    assert_eq!(by_rate[0].1, u32::from_le_bytes([20, 20, 21, 22]));
    assert_eq!(by_rate[1].1, u32::from_le_bytes([15; 4]));
    assert_eq!(by_rate[3].1, 0);
    // Limites : canal 100 = index 15.
    let limits = writes_in(&sim, PWR_LMT, PWR_LMT + 8);
    assert_eq!(limits[0].1, 0);
    assert_eq!(limits[1].1, u32::from_le_bytes([14, 0, 13, 0]));
    assert_eq!(writes_in(&sim, PWR_RU_LMT, PWR_RU_LMT + 4)[0].1, 3);
    // Forme OFDM 5 GHz mondiale : 2.
    assert_eq!(sim.reg(DCFO_OPT) >> 24 & 3, 2);
}

#[test]
fn tables_follow_the_rfe_type_then_the_default() {
    // Une table de la façade 2, une étrangère (aid 7), une autre par
    // défaut après.
    let extra = vec![
        txpwr_element(9, 0, 2, 9, &[&byr(0, 1, 0, 4, [8; 4])]),
        txpwr_element(9, 7, 2, 9, &[&byr(0, 1, 0, 4, [100; 4])]),
        txpwr_element(9, 0, 0, 9, &[&byr(0, 1, 0, 4, [16; 4])]),
        txpwr_element(9, 0, 3, 9, &[&byr(0, 1, 0, 4, [24; 4])]),
    ];
    let f = file(&extra);
    let ch = Channel::new(6, Band::Band2G).unwrap();
    let ofdm = |rfe: u8| {
        let power = Power {
            tables: Tables::find(&f, 16, rfe).unwrap(),
            regd: Regd::WORLD,
        };
        let mut sim = Sim::new();
        power.set(&mut sim, &ch).unwrap();
        writes_in(&sim, PWR_BY_RATE + 4, PWR_BY_RATE + 8)[0].1
    };
    assert_eq!(ofdm(2), u32::from_le_bytes([4; 4]));
    assert_eq!(ofdm(3), u32::from_le_bytes([12; 4]));
    // Façade sans table : la dernière par défaut.
    assert_eq!(ofdm(1), u32::from_le_bytes([8; 4]));
    assert_eq!(Tables::find(&f, 16, 2).unwrap().byrate().rfe_type(), 2);

    // Une table manquante : refusé, comme Linux refuse le fichier.
    let mut lone = vec![0xAA; 16];
    lone.extend(txpwr_element(9, 0, 0, 9, &[&byr(0, 1, 0, 4, [8; 4])]));
    assert!(Tables::find(&lone, 16, 0).is_err());
}

#[test]
fn entries_longer_than_known_need_zero_tails() {
    // Taille 12 : la queue doit être nulle.
    let mut good = byr(0, 1, 0, 4, [10; 4]);
    good.extend_from_slice(&[0, 0, 0]);
    let mut bad = byr(0, 1, 4, 4, [10; 4]);
    bad.extend_from_slice(&[0, 0, 1]);
    let extra = [txpwr_element(9, 0, 5, 12, &[&good, &bad])];
    let f = file(&extra);
    let power = Power {
        tables: Tables::find(&f, 16, 5).unwrap(),
        regd: Regd::WORLD,
    };
    let mut sim = Sim::new();
    power
        .set(&mut sim, &Channel::new(1, Band::Band2G).unwrap())
        .unwrap();
    let by_rate = writes_in(&sim, PWR_BY_RATE, PWR_BY_RATE + 12);
    assert_eq!(by_rate[1].1, u32::from_le_bytes([5; 4]));
    assert_eq!(by_rate[2].1, 0);
}

#[test]
fn regulation_comes_from_the_regd_element() {
    let mut extra = vec![
        regd_element(9, &[b"XX\x02\x02\x00\x00\x00\x00\x00"]),
        regd_element(
            9,
            &[
                b"FR\x01\x01\x01\x00\x00\x00\x00",
                b"GB\x0e\x0e\x0e\x00\x00\x00\x00",
                b"US\x02\x63\x02\x00\x00\x00\x00",
                b"FR\x02\x02\x02\x00\x00\x00\x00",
            ],
        ),
    ];
    let f = file(&extra);
    // Le premier pays qui correspond l'emporte.
    let fr = Regd::find(&f, 16, *b"FR");
    assert_eq!((fr.alpha2, fr.ghz2, fr.ghz5), (*b"FR", 1, 1));
    // Le Royaume-Uni suit l'ETSI ; une règle inconnue devient NA (4).
    assert_eq!(Regd::find(&f, 16, *b"GB").get(Band::Band5G), 1);
    let us = Regd::find(&f, 16, *b"US");
    assert_eq!((us.get(Band::Band2G), us.get(Band::Band5G)), (2, 4));
    // Le dernier élément l'emporte : XX n'y est plus.
    assert_eq!(Regd::find(&f, 16, *b"XX"), Regd::WORLD);
    assert_eq!(Regd::find(&f, 16, [0xFF, 0xFF]), Regd::WORLD);
    // Entrée courte : règles NA.
    let short: &[u8] = b"DE";
    extra.push(regd_element(2, &[short]));
    let f = file(&extra);
    let de = Regd::find(&f, 16, *b"DE");
    assert_eq!((de.ghz2, de.ghz5), (4, 4));
    assert_eq!(Regd::find(&f, 16, *b"FR"), Regd::WORLD);
    // Sans élément REGD : mondial.
    assert_eq!(Regd::find(&file(&[]), 16, *b"FR"), Regd::WORLD);
}

#[test]
fn the_reference_is_set_like_linux() {
    let mut sim = Sim::new();
    sim.regs.insert(0xD200, 0xFFFF_FFFF);
    txpwr::ctrl_init(&mut sim).unwrap();
    assert_eq!(sim.reg(0xD200), 0xF000_03FF);
    let word = 0xac << 18 | 0x138 << 9;
    assert_eq!(sim.writes[1], (BB + 0x5804, word));
    assert_eq!(sim.writes[2], (BB + 0x5808, word));
}

#[test]
fn factory_trims_reach_the_radio() {
    let mut phycap = [0xFF; txpwr::PHYCAP_SIZE];
    phycap[0x5DF - 0x580] = 0x13;
    phycap[0x5DE - 0x580] = 0x5A;
    let trim = Trim::parse(&phycap);
    assert_eq!(
        trim,
        Trim {
            thermal: 0x13,
            pa_bias: 0x5A
        }
    );
    let mut sim = Sim::new();
    sim.rf[0x43] = 0xF_FFFF;
    txpwr::power_trim(&mut sim, &trim).unwrap();
    // 0x13 : (1 << 3) | (0x13 >> 1 = 9) = 0x9 ; bits 19..16.
    assert_eq!(sim.rf[0x43], 0x9_FFFF);
    // 2,4 GHz : 0xA aux bits 15..12 ; 5 GHz : 0x5 aux bits 19..16.
    assert_eq!(sim.rf[0x60], 0x5_A000);

    let mut sim = Sim::new();
    txpwr::power_trim(&mut sim, &Trim::NONE).unwrap();
    assert!(sim.rf_writes.is_empty());
    assert!(sim.writes.is_empty());
}

/// Le vrai fichier du micrologiciel, décompressé, si `QUARTZ_WIFI_FW_BIN`
/// le désigne (jamais dans le dépôt ni dans la CI) : les mots doivent être
/// ceux que calcule une réécriture en Python de la logique de Linux.
#[test]
fn real_firmware_matches_the_linux_reference() {
    let Some(path) = std::env::var_os("QUARTZ_WIFI_FW_BIN") else {
        return;
    };
    let Ok(f) = std::fs::read(path) else {
        return;
    };
    let cases: [(u8, [u8; 2], u8, [u32; 7], u32, [u32; 2], [u32; 3]); 4] = [
        (
            2,
            [0xFF; 2],
            1,
            [
                0x2a2a2a2a, 0x2a2c2c2c, 0x22242628, 0x282a2c2c, 0x20222426, 0x181a1c1e, 0x2c2c2c2c,
            ],
            0,
            [0x1c, 0x1d001d],
            [0xf, 0x15, 0x1b],
        ),
        (
            2,
            [0xFF; 2],
            36,
            [
                0x2a2a2a2a, 0x2c2c2c2c, 0x2426282a, 0x2a2c2c2c, 0x22242628, 0x1a1c1e20, 0x2a2c2c2c,
            ],
            0,
            [0, 0x1e001d],
            [0x8, 0xd, 0x14],
        ),
        (
            2,
            *b"FR",
            149,
            [
                0x2a2a2a2a, 0x2c2c2c2c, 0x2426282a, 0x2a2c2c2c, 0x22242628, 0x1a1c1e20, 0x2a2c2c2c,
            ],
            0,
            [0, 0xf000f],
            [0xe, 0xe, 0xe],
        ),
        (
            2,
            *b"US",
            11,
            [
                0x2a2a2a2a, 0x2a2c2c2c, 0x22242628, 0x282a2c2c, 0x20222426, 0x181a1c1e, 0x2c2c2c2c,
            ],
            3,
            [0x3f0028, 0x250026],
            [0x1c, 0x22, 0x23],
        ),
    ];
    for (rfe, country, ch, by_rate, ofdm_shape, limits, rus) in cases {
        let power = Power::new(&f, rfe, country).unwrap();
        let band = if ch <= 14 { Band::Band2G } else { Band::Band5G };
        let mut sim = Sim::new();
        power
            .set(&mut sim, &Channel::new(ch, band).unwrap())
            .unwrap();
        let got: Vec<u32> = writes_in(&sim, PWR_BY_RATE, PWR_BY_RATE + 28)
            .iter()
            .map(|w| w.1)
            .collect();
        assert_eq!(got, by_rate, "canal {ch}");
        let got: Vec<u32> = writes_in(&sim, PWR_LMT, PWR_LMT + 40)
            .iter()
            .map(|w| w.1)
            .collect();
        assert_eq!(got[..2], limits, "canal {ch}");
        assert!(got[2..].iter().all(|w| *w == 0));
        let got: Vec<u32> = writes_in(&sim, PWR_RU_LMT, PWR_RU_LMT + 24)
            .iter()
            .map(|w| w.1)
            .collect();
        assert_eq!(got, [rus[0], 0, rus[1], 0, rus[2], 0], "canal {ch}");
        assert_eq!(sim.reg(DCFO_OPT) >> 24 & 3, ofdm_shape, "canal {ch}");
        assert_eq!(sim.reg(OFST_CTRL), 0);
    }
}
