//! Calibrations RF de `rtw8851b_rfk_channel` contre la puce simulée :
//! ordre des calibrations, commandes du moteur de calibration, tables TSSI
//! et décalages de l'efuse, attentes bornées.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

mod phy_sim;

use phy_sim::{BB, SWSI_DATA, Sim};
use quartz_rtw89::Error;
use quartz_rtw89::channel::{Band, Channel};
use quartz_rtw89::efuse::Tssi;
use quartz_rtw89::rfk::{self, State};
use quartz_rtw89::tssi::Track;

const NCTL_CFG: u32 = BB + 0x8000;
const NCTL_RPT: u32 = 0x8008;
const KIP_RPT1: u32 = 0x80d4;
const DPK_CFG3: u32 = 0x80c0;
const RPT_COM: u32 = 0x80fc;
const RPT_PER: u32 = 0x81fc;
const TXIQC: u32 = 0x8138;
const RXIQC: u32 = 0x813c;
const DPD_CH0A: u32 = 0x81bc;
const KIP_SYSCFG: u32 = 0x8088;
const TSSI_TRK: u32 = 0x5818;
const TSSI_AVG: u32 = 0x5820;
const TSSI_BASE: u32 = 0x5c00;
const SRAM_IQRX: u32 = 0x80d8;

/// Rapport du moteur selon la sélection (`R_KIP_RPT1`, `R_DPK_CFG3`) :
/// - juste après une commande (`R_NCTL_CFG`) : fini (0x8000) ;
/// - sélection 0 : gain numérique 0x580, corrélation 200 ;
/// - sélection 6 : perte de gain 3, mesures PAS 256 puis 128.
fn engine(s: &Sim, offset: u32) -> Option<u32> {
    if offset != BB + RPT_COM {
        return None;
    }
    if s.writes.last().map(|w| w.0) == Some(NCTL_CFG) {
        return Some(0x8000);
    }
    let sel = (s.bb(KIP_RPT1) >> 16) & 0x3f;
    Some(match sel {
        0x0 => 0x0580_c800,
        0x6 if s.bb(DPK_CFG3) >> 24 == 0x1f => 0x0080_0030,
        0x6 => 0x0100_0030,
        _ => 0,
    })
}

/// Comme [`engine`], gain numérique hors bornes : une synchronisation de
/// plus.
fn engine_dgain_high(s: &Sim, offset: u32) -> Option<u32> {
    let value = engine(s, offset)?;
    let sel = (s.bb(KIP_RPT1) >> 16) & 0x3f;
    if value != 0x8000 && sel == 0 {
        Some(0x0600_c800)
    } else {
        Some(value)
    }
}

/// Comme [`engine`], corrélation trop faible : la DPK échoue.
fn engine_no_sync(s: &Sim, offset: u32) -> Option<u32> {
    let value = engine(s, offset)?;
    let sel = (s.bb(KIP_RPT1) >> 16) & 0x3f;
    if value != 0x8000 && sel == 0 {
        Some(0x0580_1000)
    } else {
        Some(value)
    }
}

/// Comme [`engine`], et le moteur signale l'échec de chaque IQK.
fn engine_iqk_fail(s: &Sim, offset: u32) -> Option<u32> {
    if offset == BB + NCTL_RPT {
        return Some(0x0400_0000);
    }
    engine(s, offset)
}

/// Une puce dont toutes les attentes finissent tout de suite.
fn ready() -> Sim {
    let mut s = Sim::new();
    // DCK RX fini (RF 0x92 bit 8).
    s.rf_or[0x92] = 0x100;
    // Moteur de calibration prêt (0xbff8 = 0x55).
    s.regs.insert(BB + 0xbff8, 0x55);
    // Jeu de coefficients 1 (cur_k_set 0), relevés de la DPK.
    s.regs.insert(BB + RPT_PER, 0x2000_0000);
    s.regs.insert(BB + 0x8190, (0x1a << 26) | (0x2d << 10));
    s.hook = Some(engine);
    s
}

fn efuse() -> Tssi {
    Tssi {
        thermal: 0xff,
        cck: [0x10, 0x11, 0x12, 0x13, 0x14, 0x15],
        mcs: [
            -5, 1, 2, 3, 4, -3, 0, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18,
        ],
        trim: [-2, 1, 3, 0, 0, 0, 0, 0],
    }
}

fn ch(n: u8, band: Band) -> Channel {
    Channel::new(n, band).unwrap()
}

fn run(s: &mut Sim, channel: &Channel) -> Result<rfk::Report, rfk::Failed> {
    let mut state = State::new();
    rfk::channel(s, &mut state, channel, &efuse(), &Track::DEFAULT)
}

/// Commandes du moteur de calibration, dans l'ordre.
fn commands(s: &Sim) -> Vec<u32> {
    s.writes
        .iter()
        .filter(|(o, _)| *o == NCTL_CFG)
        .map(|(_, v)| *v)
        .collect()
}

/// Rangs des écritures du registre BB `addr`.
fn bb_at(s: &Sim, addr: u32) -> Vec<usize> {
    s.writes
        .iter()
        .enumerate()
        .filter(|(_, (o, _))| *o == BB + addr)
        .map(|(i, _)| i)
        .collect()
}

/// Valeurs écrites dans le registre BB `addr`, dans l'ordre.
fn bb_values(s: &Sim, addr: u32) -> Vec<u32> {
    s.writes
        .iter()
        .filter(|(o, _)| *o == BB + addr)
        .map(|(_, v)| *v)
        .collect()
}

/// Commandes de l'IQK : LOK (10 pas, grossier puis fin), TXK (NB puis
/// large bande, par groupe), RXK (RXAGC, NB, large bande, par groupe),
/// fin.
fn iqk_commands(txk_groups: usize) -> Vec<u32> {
    let mut c = Vec::new();
    for _ in 0..10 {
        c.extend([0x119, 0x319]);
    }
    for _ in 0..txk_groups {
        c.extend([0x419, 0x819]);
    }
    for _ in 0..4 {
        c.extend([0x719, 0x619, 0xc19]);
    }
    c.push(0x1219);
    c
}

#[test]
fn channel_2g_runs_linux_sequence() {
    let mut s = ready();
    let report = run(&mut s, &ch(1, Band::Band2G)).unwrap();
    assert!(!report.late());
    assert!(!report.iqk_tx_fail && !report.iqk_rx_fail && !report.dpk_fail);
    assert_eq!(report.dpk_path_ok, 1);

    // IQK puis DPK : preset, TXAGC, RXAGC, perte de gain, TXAGC, IDL,
    // restauration.
    let mut expected = iqk_commands(1);
    expected.extend([0x2819, 0x2919, 0x2a19, 0x2c19, 0x2919, 0x2d19, 0x3119]);
    assert_eq!(commands(&s), expected);

    // Larges bandes acceptées.
    assert_eq!(s.bb(TXIQC), 0x4000_0000);
    assert_eq!(s.bb(RXIQC), 0x4000_0000);
    // DPK en marche : jeu 1, ordre (5,3,1) converti en 6.
    let dpd = s.bb(DPD_CH0A);
    assert_eq!(dpd >> 28, 1);
    assert_eq!((dpd >> 24) & 0x7, 6);
    assert_eq!((dpd >> 8) & 0x3f, 1);
    // Fin de la DPK : moteur éteint.
    assert_eq!(s.bb(KIP_SYSCFG), 0x8000_0000);
    assert_eq!(s.bb(0x80f4) & (1 << 18), 1 << 18);
}

#[test]
fn channel_5g_runs_two_txk_groups_and_loopback_iqk() {
    let mut s = ready();
    run(&mut s, &ch(36, Band::Band5G)).unwrap();
    let mut expected = iqk_commands(2);
    // La DPK 5 GHz fait l'IQK de la boucle (LBK_RXIQK) après la RXAGC.
    expected.extend([
        0x2819, 0x2919, 0x2a19, 0x0619, 0x2c19, 0x2919, 0x2d19, 0x3119,
    ]);
    assert_eq!(commands(&s), expected);
    // Coefficients TX 5 GHz (R_CFIR_COEF).
    assert_eq!(bb_values(&s, 0x810c)[0], 0x3333_2222);
}

#[test]
fn calibrations_follow_linux_order() {
    let mut s = ready();
    run(&mut s, &ch(6, Band::Band2G)).unwrap();
    let rf_dck = s
        .writes
        .iter()
        .position(|(o, v)| *o == SWSI_DATA && (v >> 20) & 0xff == 0x92)
        .unwrap();
    let iqk = s
        .writes
        .iter()
        .position(|w| *w == (NCTL_CFG, 0x119))
        .unwrap();
    let tssi = bb_at(&s, TSSI_AVG)[0];
    let dpk = s
        .writes
        .iter()
        .position(|w| *w == (NCTL_CFG, 0x2819))
        .unwrap();
    assert!(rf_dck < iqk && iqk < tssi && tssi < dpk);
}

#[test]
fn iqk_restores_backed_up_registers() {
    let mut s = ready();
    s.regs.insert(BB + 0xc0d4, 0x1234_5678);
    s.regs.insert(BB + 0x12a0, 0x0bad_cafe);
    s.rf[0x1e] = 0x5_5555;
    s.rf[0xef] = 0x0_0123;
    run(&mut s, &ch(1, Band::Band2G)).unwrap();
    // Restaurés par l'IQK après sa dernière commande. 0x12a0 porte aussi
    // R_P0_RXCK : la DPK le restaure puis en efface B_P0_TXCK_ALL
    // (_dpk_bb_afe_restore), comme Linux.
    let end = s
        .writes
        .iter()
        .position(|w| *w == (NCTL_CFG, 0x1219))
        .unwrap();
    let after = |addr: u32| {
        s.writes[end..]
            .iter()
            .find(|(o, _)| *o == BB + addr)
            .map(|(_, v)| *v)
    };
    // L'IQK écrit 0x12a0 dans afebb_restore, puis le restaure.
    let restored: Vec<u32> = s.writes[end..]
        .iter()
        .filter(|(o, _)| *o == BB + 0x12a0)
        .map(|(_, v)| *v)
        .take(2)
        .collect();
    assert_eq!(restored[1], 0x0bad_cafe);
    assert_eq!(after(0xc0d4), Some(0x1234_5678));
    assert_eq!(s.bb(0x12a0), 0x0ba0_0afe);
    assert_eq!(s.bb(0xc0d4), 0x1234_5678);
    assert_eq!(s.rf[0x1e], 0x5_5555);
    assert_eq!(s.rf[0xef], 0x0_0123);
}

#[test]
fn iqk_failure_keeps_narrow_band_correction() {
    let mut s = ready();
    s.hook = Some(engine_iqk_fail);
    s.regs.insert(BB + TXIQC, 0x1111_1110);
    s.regs.insert(BB + RXIQC, 0x2222_2220);
    let report = run(&mut s, &ch(1, Band::Band2G)).unwrap();
    assert!(report.iqk_tx_fail && report.iqk_rx_fail);
    // nb_txcfir | 0x2, nb_rxcfir | 0x2 (la DPK restaure R_RXIQC tel que
    // l'IQK l'a laissé).
    assert_eq!(s.bb(TXIQC), 0x1111_1112);
    assert_eq!(s.bb(RXIQC), 0x2222_2222);
    // Relevé de la SRAM : 2 × 160 adresses.
    let sram = bb_values(&s, SRAM_IQRX);
    assert_eq!(sram.iter().filter(|v| **v == 0x1_009f).count(), 2);
    assert_eq!(*sram.last().unwrap(), 0);
}

#[test]
fn dpk_resyncs_when_digital_gain_is_off() {
    let mut s = ready();
    s.hook = Some(engine_dgain_high);
    run(&mut s, &ch(1, Band::Band2G)).unwrap();
    let c = commands(&s);
    let dpk = &c[c.iter().position(|v| *v == 0x2819).unwrap()..];
    assert_eq!(
        dpk,
        [
            0x2819, 0x2919, 0x2a19, 0x2b19, 0x2c19, 0x2919, 0x2d19, 0x3119
        ]
    );
}

#[test]
fn dpk_sync_failure_leaves_predistortion_off() {
    let mut s = ready();
    s.hook = Some(engine_no_sync);
    let report = run(&mut s, &ch(1, Band::Band2G)).unwrap();
    assert!(report.dpk_fail);
    assert_eq!(report.dpk_path_ok, 0);
    let c = commands(&s);
    let dpk = &c[c.iter().position(|v| *v == 0x2819).unwrap()..];
    assert_eq!(dpk, [0x2819, 0x2919, 0x2a19, 0x3119]);
    assert_eq!(s.bb(DPD_CH0A) >> 28, 0);
}

#[test]
fn engine_timeout_is_reported_after_everything_ran() {
    let mut s = ready();
    s.regs.insert(BB + 0xbff8, 0);
    let failed = run(&mut s, &ch(1, Band::Band2G)).unwrap_err();
    assert_eq!(failed.error, Error::Timeout);
    assert!(failed.report.iqk_timeout && failed.report.dpk_timeout);
    assert!(!failed.report.rx_dck_timeout);
    // Tout a été fait : IQK restaurée, TSSI en marche, DPK restaurée.
    assert!(commands(&s).contains(&0x1219));
    assert!(commands(&s).contains(&0x3119));
    assert_eq!(s.bb(KIP_SYSCFG), 0x8000_0000);
    assert_eq!(s.bb(TSSI_AVG) >> 31, 1);
}

#[test]
fn rx_dck_timeout_is_reported() {
    let mut s = ready();
    s.rf_or[0x92] = 0;
    let failed = run(&mut s, &ch(1, Band::Band2G)).unwrap_err();
    assert_eq!(failed.error, Error::Timeout);
    assert!(failed.report.rx_dck_timeout);
    assert!(!failed.report.iqk_timeout);
}

#[test]
fn swsi_stuck_stops_at_once() {
    let mut s = ready();
    s.swsi_stuck = true;
    let failed = run(&mut s, &ch(1, Band::Band2G)).unwrap_err();
    assert_eq!(failed.error, Error::Timeout);
    assert!(commands(&s).is_empty());
}

#[test]
fn second_channel_pauses_tssi_tracking() {
    let mut s = ready();
    let mut state = State::new();
    let c = ch(1, Band::Band2G);
    rfk::channel(&mut s, &mut state, &c, &efuse(), &Track::DEFAULT).unwrap();
    assert!(state.tssi_mode());
    s.writes.clear();
    rfk::channel(&mut s, &mut state, &c, &efuse(), &Track::DEFAULT).unwrap();
    // RX DCK : suivi TSSI suspendu (bit 30) puis repris, avant l'IQK.
    let iqk = s
        .writes
        .iter()
        .position(|w| *w == (NCTL_CFG, 0x119))
        .unwrap();
    let trk: Vec<u32> = s.writes[..iqk]
        .iter()
        .filter(|(o, _)| *o == BB + TSSI_TRK)
        .map(|(_, v)| (v >> 30) & 1)
        .collect();
    assert_eq!(trk, [1, 0]);
    // DPK : de même autour de la mesure.
    let dpk = s
        .writes
        .iter()
        .position(|w| *w == (NCTL_CFG, 0x2819))
        .unwrap();
    let paused = s.writes[..dpk]
        .iter()
        .rposition(|(o, _)| *o == BB + TSSI_TRK)
        .unwrap();
    assert_eq!((s.writes[paused].1 >> 30) & 1, 1);
    assert_eq!((s.bb(TSSI_TRK) >> 30) & 1, 0);
}

// --- TSSI ------------------------------------------------------------------

/// Champ DE (bits 21:12) du registre BB `addr`.
fn de(s: &Sim, addr: u32) -> u32 {
    (s.bb(addr) >> 12) & 0x3ff
}

#[test]
fn tssi_writes_efuse_offsets_2g() {
    let mut s = ready();
    run(&mut s, &ch(1, Band::Band2G)).unwrap();
    // CCK : cck[0] + trim[0] = 0x10 - 2.
    assert_eq!(de(&s, 0x5858), 0xe);
    assert_eq!(de(&s, 0x5860), 0xe);
    // OFDM : mcs[0] + trim[0] = -7, sur 10 bits.
    for addr in [0x5838, 0x5840, 0x5848, 0x5850, 0x5828, 0x5830] {
        assert_eq!(de(&s, addr), 0x3f9, "{addr:#x}");
    }
    // Table du système 2,4 GHz.
    assert_eq!(s.bb(0x120c) & 0xff, 0x33);
    // TSSI en marche, décalage 0xc0.
    assert_eq!(s.bb(TSSI_AVG) >> 31, 1);
    assert_eq!(s.bb(TSSI_TRK) & 0xff, 0xc0);
    assert_eq!((s.bb(TSSI_TRK) >> 28) & 1, 1);
}

#[test]
fn tssi_writes_efuse_offsets_5g() {
    let mut s = ready();
    run(&mut s, &ch(36, Band::Band5G)).unwrap();
    // CCK : groupe 0 hors 2,4 GHz ; trim du groupe 2 (canaux 36-48).
    assert_eq!(de(&s, 0x5858), 0x10 + 3);
    // OFDM : mcs[5] + trim[2] = -3 + 3.
    assert_eq!(de(&s, 0x5838), 0);
    assert_eq!(s.bb(0x120c) & 0xff, 0x44);
}

#[test]
fn tssi_averages_extra_groups_toward_zero() {
    let mut s = ready();
    // Canal 42 : moyenne de mcs[5] et mcs[6], (-3 + 0) / 2 = -1.
    run(&mut s, &ch(42, Band::Band5G)).unwrap();
    assert_eq!(de(&s, 0x5838), (-1i32 + 3) as u32);
}

#[test]
fn tssi_thermal_table_unprogrammed_is_flat() {
    let mut s = ready();
    run(&mut s, &ch(1, Band::Band2G)).unwrap();
    for i in 0..16 {
        assert_eq!(s.bb(TSSI_BASE + 4 * i), 0);
    }
    // B_P0_TMETER (15:10) = 32.
    assert_eq!((s.bb(0x5810) >> 10) & 0x3f, 32);
}

#[test]
fn tssi_thermal_table_from_track() {
    let mut s = ready();
    let mut state = State::new();
    let mut e = efuse();
    e.thermal = 0x20;
    rfk::channel(
        &mut s,
        &mut state,
        &ch(1, Band::Band2G),
        &e,
        &Track::DEFAULT,
    )
    .unwrap();
    // -down_2g : 0,0,0,0 | 1,1,1,2 | … | 6,6,6,6 (dernier répété).
    assert_eq!(s.bb(TSSI_BASE), 0);
    assert_eq!(s.bb(TSSI_BASE + 4), 0x0201_0101);
    assert_eq!(s.bb(TSSI_BASE + 28), 0x0606_0606);
    // up_2g de 63 à 32 : ofst[32..36] = up[29] ; ofst[36..40] = up[28],
    // up[27], up[26], up[25].
    assert_eq!(s.bb(TSSI_BASE + 32), 0x0404_0404);
    assert_eq!(s.bb(TSSI_BASE + 36), 0x0303_0304);
    assert_eq!(s.bb(TSSI_BASE + 60), 0);
    assert_eq!((s.bb(0x5810) >> 10) & 0x3f, 0x20);
}

#[test]
fn band_changed_sets_band_part_only() {
    let mut s = Sim::new();
    let mut state = State::new();
    rfk::band_changed(
        &mut s,
        &mut state,
        &ch(149, Band::Band5G),
        &efuse(),
        &Track::DEFAULT,
    )
    .unwrap();
    assert!(state.tssi_mode());
    // Système 5 GHz, mais ni la table DAC (0x58b0) ni la table init
    // (0x5800).
    assert_eq!(s.bb(0x120c) & 0xff, 0x44);
    assert!(bb_at(&s, 0x58b0).is_empty());
    assert!(bb_at(&s, 0x5800).is_empty());
    // Désactivée d'abord, en marche à la fin.
    assert_eq!(s.writes[0].0, BB + TSSI_AVG);
    assert_eq!(s.bb(TSSI_AVG) >> 31, 1);
    // mcs[15] + trim[7].
    assert_eq!(de(&s, 0x5838), 15);
}

#[test]
fn scan_end_restores_tssi_offset() {
    let mut s = Sim::new();
    rfk::scan(&mut s, true);
    assert!(s.writes.is_empty());
    rfk::scan(&mut s, false);
    assert_eq!(
        bb_values(&s, TSSI_TRK),
        [0xc0, 0xc0, 0x1000_00c0],
        "OFT = 0xc0, puis OFT_EN 0 puis 1"
    );
    assert_eq!(s.writes.len(), 3);
}
