//! Calibrations RF de `rtw8851b_rfk_init` contre la puce simulée : ordre
//! des calibrations, écritures clés, attentes bornées.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod phy_sim;

use phy_sim::{BB, SWSI_DATA, Sim};
use quartz_rtw89::{Error, rfk};

/// `R_AX_PWR_SWING_OTHER_CTRL0` (registre MAC).
const PWR_SWING_OTHER_CTRL0: u32 = 0xd230;

/// Une puce dont toutes les calibrations finissent tout de suite.
fn ready() -> Sim {
    let mut s = Sim::new();
    // AACK fini (RF 0xd0 bit 16), quatre courants VCO non nuls (RF 0xc9).
    s.rf_or[0xd0] = 0x1_0000;
    s.rf_or[0xc9] = 0x3;
    // RCK fini (RF 0x1c bit 3), DCK RX fini (RF 0x92 bit 8).
    s.rf_or[0x1c] = 0x8;
    s.rf_or[0x92] = 0x100;
    // DRCK fini (R_DRCK_RES bit 3), ADDCK et DADCK finis (R_ADDCKR0 bit 0).
    s.regs.insert(BB + 0xc0c8, 0x8);
    s.regs.insert(BB + 0xc0fc, 0x1);
    // MSBK finis : R_DACK_S0P0..3.
    s.regs.insert(BB + 0xc040, 0x8000_0000);
    s.regs.insert(BB + 0xc064, 0x8000_0000);
    s.regs.insert(BB + 0xc05c, 0x4);
    s.regs.insert(BB + 0xc080, 0x4);
    s
}

/// Rangs, dans toutes les écritures, des écritures SWSI du registre RF
/// `addr`.
fn rf_at(s: &Sim, addr: u32) -> Vec<usize> {
    s.writes
        .iter()
        .enumerate()
        .filter(|(_, (o, v))| *o == SWSI_DATA && (v >> 20) & 0xff == addr)
        .map(|(i, _)| i)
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

/// Valeurs écrites dans le registre RF `addr`, dans l'ordre.
fn rf_values(s: &Sim, addr: u8) -> Vec<u32> {
    s.rf_writes
        .iter()
        .filter(|(a, _)| *a == addr)
        .map(|(_, v)| *v)
        .collect()
}

#[test]
fn init_runs_calibrations_in_linux_order() {
    let mut s = ready();
    rfk::init(&mut s).unwrap();

    // dpk_init : une seule écriture MAC, la toute première.
    assert_eq!(s.writes[0].0, PWR_SWING_OTHER_CTRL0);
    assert_eq!(s.writes[0].1 & 0x3_ffff, 0x2_1861);

    // aack (RF 0xca), puis rck (RF 0x1b), puis dack (R_DRCK, BB 0xc0c4),
    // puis rx_dck (RF 0x92).
    let aack = rf_at(&s, 0xca);
    let rck = rf_at(&s, 0x1b);
    let drck = bb_at(&s, 0xc0c4);
    let dck = rf_at(&s, 0x92);
    assert_eq!(aack.len(), 2);
    assert!(aack[1] < rck[0]);
    assert!(rck[1] < drck[0]);
    let dack_end = *bb_at(&s, 0x12b8).last().unwrap();
    assert!(dack_end < dck[0]);
    // rx_dck termine : LUTWE2 rendu, puis RF 5 restauré.
    let last_lut = *rf_at(&s, 0xee).last().unwrap();
    assert!(last_lut < *rf_at(&s, 0x05).last().unwrap());
}

#[test]
fn aack_triggers_then_restores() {
    let mut s = ready();
    s.rf[0x05] = 0x1_2345;
    s.rf[0xd3] = 0x0_abcd;
    rfk::init(&mut s).unwrap();
    // Déclenchement 0x8201e puis 0x8201f.
    assert_eq!(rf_values(&s, 0xca), [0x8_201e, 0x8_201f]);
    // VCO 0 à 3 lus, VCI allumé puis éteint.
    let vco: Vec<u32> = rf_values(&s, 0xb2).iter().map(|v| v >> 8 & 0x3).collect();
    assert_eq!(vco, [0, 1, 2, 3]);
    assert_eq!(rf_values(&s, 0xb3), [0x80, 0x00]);
    // LCK_TRG restauré par aack ; RF 5 restauré en dernier par rx_dck.
    assert_eq!(*rf_values(&s, 0xd3).last().unwrap(), 0x0_abcd);
    assert_eq!(s.rf[0x05], 0x1_2345);
}

#[test]
fn aack_retries_four_times_when_a_vco_current_is_zero() {
    let mut s = ready();
    s.rf_or[0xc9] = 0;
    rfk::init(&mut s).unwrap();
    assert_eq!(rf_values(&s, 0xca).len(), 8);
}

#[test]
fn rck_writes_back_the_measured_code() {
    let mut s = ready();
    s.rf_or[0x1b] = 0x15 << 10;
    rfk::init(&mut s).unwrap();
    assert_eq!(rf_values(&s, 0x1b), [0x240, 0x15]);
}

#[test]
fn dack_backs_up_then_reloads() {
    let mut s = ready();
    // MSBK : 0xa5 sur I, 0x5a sur Q.
    s.regs.insert(BB + 0xc05c, 0xa500_0004);
    s.regs.insert(BB + 0xc080, 0x5a00_0004);
    // Biais et DADCK de la sauvegarde.
    s.regs.insert(BB + 0xc048, 0x155 << 2);
    s.regs.insert(BB + 0xc06c, 0x0aa << 2);
    s.regs.insert(BB + 0xc060, 0x10 << 24);
    s.regs.insert(BB + 0xc084, 0x20 << 24);
    // ADDCK : fin (bit 0), et décalage continu de -1 (bits 15:4).
    s.regs.insert(BB + 0xc0fc, 0xfff1);
    rfk::init(&mut s).unwrap();

    let written = |addr: u32, value: u32| s.writes.contains(&(BB + addr, value));
    for addr in [0xc200, 0xc204, 0xc208, 0xc20c] {
        assert!(written(addr, 0xa5a5_a5a5), "{addr:#x}");
    }
    for addr in [0xc214, 0xc218, 0xc21c, 0xc220] {
        assert!(written(addr, 0x5a5a_5a5a), "{addr:#x}");
    }
    // biask << 22 | (dadck + 24) << 14.
    assert!(written(0xc210, 0x155 << 22 | 0x28 << 14));
    assert!(written(0xc224, 0x0aa << 22 | 0x38 << 14));

    // ADDCK rechargé : A0 (19:10) vers RL1, A1 (9:0) vers RL0 ; puis
    // dadck_setup remet RLS à 3.
    let rl = s.bb(0xc0f8);
    assert_eq!(rl >> 18 & 0x3ff, 0xfff1 >> 10 & 0x3ff);
    assert_eq!(rl >> 8 & 0x3ff, 0xfff1 & 0x3ff);
    assert_eq!(rl >> 28 & 0x3, 0x3);
    // RLS est mis à 3 deux fois : à la fin du rechargement d'ADDCK, puis
    // par dadck_setup.
    let rls = s
        .writes
        .iter()
        .filter(|(addr, value)| *addr == BB + 0xc0f8 && value >> 28 & 0x3 == 0x3)
        .count();
    assert!(rls >= 2, "{rls}");

    // Nouveau DADCK : 0x80 - (-1) × 6 = 0x86 dans B_DACKN0_V et B_DACKN1_V.
    assert_eq!(s.bb(0xc210) >> 14 & 0xff, 0x86);
    assert_eq!(s.bb(0xc224) >> 14 & 0xff, 0x86);
    // Fin : NRBW_DBG et 0x12b8 bit 30 remis à zéro, RF 5 RST à un.
    assert_eq!(s.bb(0x12b8) & 0x4000_0000, 0);
}

#[test]
fn dack_programs_rf_modes_around_addck() {
    let mut s = ready();
    rfk::init(&mut s).unwrap();
    let modes = rf_values(&s, 0x00);
    // aack : MOD = 3 ; rck : MOD = 3 ; dack : 0x337e1 puis 0x40001 ;
    // rx_dck : MOD = 3.
    let full: Vec<u32> = modes
        .iter()
        .copied()
        .filter(|v| *v == 0x3_37e1 || *v == 0x4_0001)
        .collect();
    assert_eq!(full, [0x3_37e1, 0x4_0001]);
    assert_eq!(modes.last().unwrap() >> 16, 0x3);
}

#[test]
fn rx_dck_swaps_offsets_into_the_lut() {
    let mut s = ready();
    s.rf_or[0x92] = 0x100 | 0x5 << 16;
    s.rf_or[0x93] = 0xa << 16;
    rfk::init(&mut s).unwrap();
    // DCK_LV : 0, 1, 0.
    let lv: Vec<u32> = rf_values(&s, 0x92).iter().map(|v| v & 1).collect();
    assert_eq!(lv, [0, 1, 0]);
    assert_eq!(rf_values(&s, 0x33), [0x3]);
    assert_eq!(rf_values(&s, 0x3f), [0xa5]);
    let dis: Vec<u32> = rf_values(&s, 0xee).iter().map(|v| v >> 6 & 1).collect();
    assert_eq!(dis, [1, 0]);
}

#[test]
fn late_calibration_still_runs_to_the_end_then_times_out() {
    let mut s = ready();
    // ADDCK ne finit jamais : deux attentes de 10 ms.
    s.regs.insert(BB + 0xc0fc, 0);
    assert_eq!(rfk::init(&mut s), Err(Error::Timeout));
    assert!(s.waited >= 20_000);
    // La suite a tout de même tourné jusqu'à rx_dck.
    assert_eq!(rf_values(&s, 0x33), [0x3]);
}
