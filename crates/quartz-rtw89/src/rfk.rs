// SPDX-License-Identifier: BSD-3-Clause
// Porté de rtw8851b.c (rtw8851b_rfk_init), de rtw8851b_rfk.c
// (rtw8851b_lck_init, rtw8851b_dpk_init, rtw8851b_by_rate_dpd,
// rtw8851b_aack, rtw8851b_rck, _rck, rtw8851b_dack, _dac_cal, _drck,
// _addck, _addck_backup, _addck_reload, _dack_manual_off, _dack, _dack_s0,
// _dack_s0_poll, _dack_reset, _dack_backup_s0, _dack_reload,
// _dack_reload_by_path, _new_dadck, rtw8851b_rx_dck, _wait_rx_mode, _rx_dck,
// _set_rx_dck, _rxbb_ofst_swap), de rtw8851b_rfk_table.c
// (rtw8851b_dadck_setup_defs, rtw8851b_dadck_post_defs,
// rtw8851b_dack_s0_1_defs, rtw8851b_dack_s0_2_defs,
// rtw8851b_dack_manual_off_defs) et de phy.c (rtw89_rfk_parser) du pilote
// rtw89 de Linux, sous « GPL-2.0 OR BSD-3-Clause », pris ici sous
// BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Calibrations RF faites une fois à l'initialisation
//! (`rtw8851b_rfk_init`, rtw8851b.c:1754), chemin A et PHY 0 seuls : la
//! RTL8851B n'a qu'une radio.
//!
//! Ordre de Linux : `lck_init` (rien à écrire), `dpk_init`, `aack`, `rck`,
//! `dack` (avec l'ADDCK), `rx_dck`. Toutes sont faites par le pilote,
//! aucune par le micrologiciel.
//!
//! Linux ne fait que journaliser une attente échue, puis continue. Ici, la
//! suite est faite jusqu'au bout de la même façon, et [`init`] rend
//! [`Error::Timeout`] à la fin si une attente a échoué : la puce est dans
//! l'état où Linux la laisse.
//!
//! Non porté :
//! - `rtw89_btc_ntfy_wl_rfk` (coexistence Bluetooth, avant et après
//!   `rx_dck`) : notification au micrologiciel ;
//! - `rtw89_chip_stop_sch_tx` et `rtw89_chip_resume_sch_tx` autour de
//!   `rx_dck` : micrologiciel prêt, `rtw89_set_hw_sch_tx_en` passe par une
//!   H2C (`rtw89_hw_sch_tx_en_h2c`). Rien n'émet à l'initialisation ;
//! - les lectures qui ne servent qu'au journal, et l'état de `lck_init`
//!   (moyenne thermique pour `lck_track`).

use crate::io;
use crate::phy::{phy_read32_mask, phy_write32, phy_write32_mask, read_rf, write_rf};
use crate::phy_regs::*;
use crate::{Error, Host};

/// `RF_RX` (rtw8851b_rfk.c:82), mode RF de réception.
const RF_RX: u32 = 0x3;
/// `RTW89_DACK_MSBK_NR` (core.h:6730).
const RTW89_DACK_MSBK_NR: usize = 16;

/// Fait les calibrations RF de l'initialisation (`rtw8851b_rfk_init`,
/// rtw8851b.c:1754). Linux l'appelle dans `rtw89_phy_dm_init` (phy.c:8276)
/// juste après `rtw89_phy_init_rf_nctl` et avant `cfg_txrx_path`.
///
/// # Errors
///
/// [`Error::Absent`] sans carte, [`Error::Timeout`] si le bus SWSI reste
/// occupé (l'écriture RF est perdue, la suite abandonnée) ou si une
/// calibration n'a pas fini à temps (la suite est faite, voir le module).
pub fn init<H: Host>(host: &mut H) -> Result<(), Error> {
    // rtw8851b_lck_init : ne note que la moyenne thermique.
    dpk_init(host)?;
    let aack = aack(host)?;
    let rck = rck(host)?;
    let dack = dack(host)?;
    let rx_dck = rx_dck(host)?;
    if aack && rck && dack && rx_dck {
        Ok(())
    } else {
        Err(Error::Timeout)
    }
}

// --- Attentes ------------------------------------------------------------

/// Lectures de `read_poll_timeout_atomic(…, interval, timeout, …)` :
/// une toutes les `interval` µs jusqu'à `timeout` compris.
const fn tries(interval: u32, timeout: u32) -> u32 {
    match timeout.checked_div(interval) {
        Some(n) => n.saturating_add(1),
        None => 1,
    }
}

/// `read_poll_timeout_atomic` : vrai si `ready` l'a dit à temps.
fn poll<H, F>(host: &mut H, interval: u32, timeout: u32, mut ready: F) -> Result<bool, Error>
where
    H: Host,
    F: FnMut(&mut H) -> Result<bool, Error>,
{
    for _ in 0..tries(interval, timeout) {
        if ready(host)? {
            return Ok(true);
        }
        host.pause(interval);
    }
    Ok(false)
}

/// Attend un champ RF non nul (`read_poll_timeout_atomic(rtw89_read_rf,
/// val, val, …)`).
fn poll_rf<H: Host>(
    host: &mut H,
    addr: u32,
    mask: u32,
    interval: u32,
    timeout: u32,
) -> Result<bool, Error> {
    poll(host, interval, timeout, |host| {
        Ok(read_rf(host, addr, mask)? != 0)
    })
}

/// Attend qu'un bit BB soit mis (`read_poll_timeout_atomic(
/// rtw89_phy_read32_mask, val, val, 1, 10000, …)`) : vrai s'il l'est à
/// temps.
fn poll_bb_bit<H: Host>(host: &mut H, addr: u32, bit: u32) -> Result<bool, Error> {
    match io::poll32(
        host,
        addr.wrapping_add(PHY_CR_BASE),
        bit,
        bit,
        tries(1, 10_000),
        1,
    ) {
        Ok(()) => Ok(true),
        Err(Error::Timeout) => Ok(false),
        Err(error) => Err(error),
    }
}

// --- Tables (rtw8851b_rfk_table.c) ---------------------------------------

/// Une ligne d'une table de calibration (`struct rtw89_reg5_def`).
#[derive(Clone, Copy)]
enum Def {
    /// `RTW89_DECL_RFK_WM` : champ d'un registre BB.
    Wm(u32, u32, u32),
    /// `RTW89_DECL_RFK_DELAY` : attente en µs.
    Delay(u32),
}

/// `rtw8851b_dadck_setup_defs` (rtw8851b_rfk_table.c:7).
const DADCK_SETUP_DEFS: [Def; 17] = [
    Def::Wm(0xc210, 0x003f_c000, 0x80),
    Def::Wm(0xc224, 0x003f_c000, 0x80),
    Def::Wm(0xc0f8, 0x3000_0000, 0x3),
    Def::Wm(0x12b8, 0x4000_0000, 0x1),
    Def::Wm(0x030c, 0x1f00_0000, 0x1f),
    Def::Wm(0x032c, 0xc000_0000, 0x0),
    Def::Wm(0x032c, 0x0040_0000, 0x0),
    Def::Wm(0x032c, 0x0040_0000, 0x1),
    Def::Wm(0x032c, 0x0001_0000, 0x0),
    Def::Wm(0x032c, 0x0010_0000, 0x1),
    Def::Wm(0x030c, 0x0f00_0000, 0x3),
    Def::Wm(0xc0f4, 0x4, 0x0),
    Def::Wm(0xc0f4, 0x10, 0x0),
    Def::Wm(0xc0f4, 0x800, 0x1),
    Def::Wm(0xc0f4, 0x800, 0x0),
    Def::Delay(1),
    Def::Wm(0xc0f4, 0x300, 0x1),
];

/// `rtw8851b_dadck_post_defs` (rtw8851b_rfk_table.c:29).
const DADCK_POST_DEFS: [Def; 5] = [
    Def::Wm(0x032c, 0x0001_0000, 0x1),
    Def::Wm(0x032c, 0x0010_0000, 0x0),
    Def::Wm(0x030c, 0x1f00_0000, 0xc),
    Def::Wm(0x032c, 0xc000_0000, 0x1),
    Def::Wm(0x12b8, 0x4000_0000, 0x0),
];

/// `rtw8851b_dack_s0_1_defs` (rtw8851b_rfk_table.c:39).
const DACK_S0_1_DEFS: [Def; 5] = [
    Def::Wm(0x12a0, 0x8000, 0x1),
    Def::Wm(0x12a0, 0x7000, 0x3),
    Def::Wm(0x12b8, 0x4000_0000, 0x1),
    Def::Wm(0x030c, 0x1000_0000, 0x1),
    Def::Wm(0x032c, 0x8000_0000, 0x0),
];

/// `rtw8851b_dack_s0_2_defs` (rtw8851b_rfk_table.c:49).
const DACK_S0_2_DEFS: [Def; 3] = [
    Def::Wm(0xc004, 0x1, 0x0),
    Def::Wm(0x12a0, 0x8000, 0x0),
    Def::Wm(0x12a0, 0x7000, 0x7),
];

/// `rtw8851b_dack_manual_off_defs` (rtw8851b_rfk_table.c:57).
const DACK_MANUAL_OFF_DEFS: [Def; 3] = [
    Def::Wm(0xc0f8, 0x3000_0000, 0x0),
    Def::Wm(0xc210, 0x1, 0x0),
    Def::Wm(0xc224, 0x1, 0x0),
];

/// `rtw89_rfk_parser` (phy.c:8472), lignes `WM` et `DELAY` seules.
fn parse<H: Host>(host: &mut H, defs: &[Def]) {
    for def in defs {
        match *def {
            Def::Wm(addr, mask, data) => phy_write32_mask(host, addr, mask, data),
            Def::Delay(us) => host.pause(us),
        }
    }
}

// --- dpk_init, aack, rck --------------------------------------------------

/// `rtw8851b_dpk_init` (rtw8851b_rfk.c:3300), soit
/// `rtw8851b_by_rate_dpd` (3294).
fn dpk_init<H: Host>(host: &mut H) -> Result<(), Error> {
    io::mask32(
        host,
        R_AX_PWR_SWING_OTHER_CTRL0,
        B_AX_CFIR_BY_RATE_OFF_MASK,
        0x2_1861,
    )
}

/// `rtw8851b_aack` (rtw8851b_rfk.c:3305) : vrai si chaque attente a fini
/// à temps.
fn aack<H: Host>(host: &mut H) -> Result<bool, Error> {
    let tmp05 = read_rf(host, RR_RSV1, RFREG_MASK)?;
    let tmpd3 = read_rf(host, RR_LCK_TRG, RFREG_MASK)?;
    write_rf(host, RR_MOD, RR_MOD_MASK, 0x3)?;
    write_rf(host, RR_RSV1, RFREG_MASK, 0x0)?;
    write_rf(host, RR_LCK_TRG, RR_LCK_ST, 0x0)?;

    let mut in_time = true;
    for _rek in 0..4 {
        write_rf(host, RR_AACK, RFREG_MASK, 0x8_201e)?;
        write_rf(host, RR_AACK, RFREG_MASK, 0x8_201f)?;
        host.pause(100);
        // « [LCK]AACK timeout »
        in_time &= poll_rf(host, 0xd0, 0x1_0000, 1, 1000)?;

        write_rf(host, RR_VCI, RR_VCI_ON, 0x1)?;
        let mut all_set = true;
        for i in 0..4 {
            write_rf(host, RR_VCO, RR_VCO_SEL, i)?;
            all_set &= read_rf(host, RR_IBD, RR_IBD_VAL)? != 0;
        }
        write_rf(host, RR_VCI, RR_VCI_ON, 0x0)?;
        if all_set {
            break;
        }
    }

    write_rf(host, RR_RSV1, RFREG_MASK, tmp05)?;
    write_rf(host, RR_LCK_TRG, RFREG_MASK, tmpd3)?;
    Ok(in_time)
}

/// `rtw8851b_rck` (rtw8851b_rfk.c:3408), soit `_rck` (2745) sur le
/// chemin A : constante RC du filtre de réception.
fn rck<H: Host>(host: &mut H) -> Result<bool, Error> {
    let rf_reg5 = read_rf(host, RR_RSV1, RFREG_MASK)?;
    write_rf(host, RR_RSV1, RR_RSV1_RST, 0x0)?;
    write_rf(host, RR_MOD, RR_MOD_MASK, RR_MOD_V_RX)?;
    // RCK trigger
    write_rf(host, RR_RCKC, RFREG_MASK, 0x0_0240)?;
    let in_time = poll_rf(host, RR_RCKS, 0x8, 2, 30)?;
    let rck_val = read_rf(host, RR_RCKC, RR_RCKC_CA)?;
    write_rf(host, RR_RCKC, RFREG_MASK, rck_val)?;
    write_rf(host, RR_RSV1, RFREG_MASK, rf_reg5)?;
    Ok(in_time)
}

// --- dack (_dac_cal) -------------------------------------------------------

/// Ce que `_dac_cal` garde du chemin A (`struct rtw89_dack_info`,
/// core.h:6731, `[0]`).
#[derive(Default)]
struct Dack {
    /// `msbk_d[0][index]`.
    msbk: [[u8; RTW89_DACK_MSBK_NR]; 2],
    /// `dadck_d[0][index]`.
    dadck: [u8; 2],
    /// `addck_d[0][index]`.
    addck: [u32; 2],
    /// `biask_d[0][index]`.
    biask: [u32; 2],
}

/// L'octet de poids faible (le `u8` de C où Linux range la valeur).
const fn low8(value: u32) -> u8 {
    value.to_le_bytes()[0]
}

/// `rtw8851b_dack` (rtw8851b_rfk.c:3413), soit `_dac_cal(rtwdev, false)`
/// (546) : vrai si chaque attente a fini à temps.
fn dack<H: Host>(host: &mut H) -> Result<bool, Error> {
    let mut dack = Dack::default();
    let drck = drck(host)?;
    parse(host, &DACK_MANUAL_OFF_DEFS);
    write_rf(host, RR_MOD, RFREG_MASK, 0x3_37e1)?;
    write_rf(host, RR_RSV1, RR_RSV1_RST, 0x0)?;

    let addck = addck(host)?;
    addck_backup(host, &mut dack);
    addck_reload(host, &dack);
    write_rf(host, RR_MOD, RFREG_MASK, 0x4_0001)?;

    let msbk = dack_s0(host, &mut dack)?;
    let dadck = new_dadck(host, &mut dack)?;
    write_rf(host, RR_RSV1, RR_RSV1_RST, 0x1)?;
    Ok(drck && addck && msbk && dadck)
}

/// `_drck` (rtw8851b_rfk.c:246) : constante RC numérique.
fn drck<H: Host>(host: &mut H) -> Result<bool, Error> {
    phy_write32_mask(host, R_DRCK, B_DRCK_IDLE, 0x1);
    phy_write32_mask(host, R_DRCK, B_DRCK_EN, 0x1);
    // « [DACK]DRCK timeout »
    let in_time = poll_bb_bit(host, R_DRCK_RES, B_DRCK_POL)?;
    phy_write32_mask(host, R_DRCK, B_DRCK_EN, 0x0);
    phy_write32_mask(host, R_DRCK_FH, B_DRCK_LAT, 0x1);
    host.pause(1);
    phy_write32_mask(host, R_DRCK_FH, B_DRCK_LAT, 0x0);
    let rck_d = phy_read32_mask(host, R_DRCK_RES, 0x7c00);
    phy_write32_mask(host, R_DRCK, B_DRCK_IDLE, 0x0);
    phy_write32_mask(host, R_DRCK, B_DRCK_VAL, rck_d);
    Ok(in_time)
}

/// `_addck` (rtw8851b_rfk.c:402) : décalage continu des CAN.
fn addck<H: Host>(host: &mut H) -> Result<bool, Error> {
    phy_write32_mask(host, R_ADDCK0, B_ADDCK0_RST, 0x1);
    phy_write32_mask(host, R_ADDCK0, B_ADDCK0_EN, 0x1);
    phy_write32_mask(host, R_ADDCK0, B_ADDCK0_EN, 0x0);
    host.pause(1);
    phy_write32_mask(host, R_ADDCK0, B_ADDCK0, 0x1);
    // « [DACK]S0 ADDCK timeout »
    let in_time = poll_bb_bit(host, R_ADDCKR0, 0x1)?;
    phy_write32_mask(host, R_ADDCK0, B_ADDCK0_RST, 0x0);
    Ok(in_time)
}

/// `_addck_backup` (rtw8851b_rfk.c:276).
fn addck_backup<H: Host>(host: &mut H, dack: &mut Dack) {
    phy_write32_mask(host, R_ADDCK0, B_ADDCK0, 0x0);
    dack.addck = [
        phy_read32_mask(host, R_ADDCKR0, B_ADDCKR0_A0),
        phy_read32_mask(host, R_ADDCKR0, B_ADDCKR0_A1),
    ];
}

/// `_addck_reload` (rtw8851b_rfk.c:286).
fn addck_reload<H: Host>(host: &mut H, dack: &Dack) {
    let [a0, a1] = dack.addck;
    phy_write32_mask(host, R_ADDCK0_RL, B_ADDCK0_RL1, a0);
    phy_write32_mask(host, R_ADDCK0_RL, B_ADDCK0_RL0, a1);
    phy_write32_mask(host, R_ADDCK0_RL, B_ADDCK0_RLS, 0x3);
}

/// `_dack_s0_poll` (rtw8851b_rfk.c:470).
fn dack_s0_done<H: Host>(host: &mut H) -> bool {
    phy_read32_mask(host, R_DACK_S0P0, B_DACK_S0P0_OK) != 0
        && phy_read32_mask(host, R_DACK_S0P1, B_DACK_S0P1_OK) != 0
        && phy_read32_mask(host, R_DACK_S0P2, B_DACK_S0P2_OK) != 0
        && phy_read32_mask(host, R_DACK_S0P3, B_DACK_S0P3_OK) != 0
}

/// `_dack_s0` (rtw8851b_rfk.c:481), seul appel de `_dack`.
fn dack_s0<H: Host>(host: &mut H, dack: &mut Dack) -> Result<bool, Error> {
    parse(host, &DACK_S0_1_DEFS);
    // _dack_reset (240)
    phy_write32_mask(host, R_DCOF0, B_DCOF0_RST, 0x0);
    phy_write32_mask(host, R_DCOF0, B_DCOF0_RST, 0x1);
    phy_write32_mask(host, R_DCOF1, B_DCOF1_S, 0x1);
    // « [DACK]S0 DACK timeout »
    let in_time = poll(host, 1, 10_000, |host| Ok(dack_s0_done(host)))?;
    parse(host, &DACK_S0_2_DEFS);
    dack_backup_s0(host, dack);
    for index in 0..2 {
        dack_reload_by_path(host, dack, index);
    }
    phy_write32_mask(host, R_P0_NRBW, B_P0_NRBW_DBG, 0x0);
    Ok(in_time)
}

/// `_dack_backup_s0` (rtw8851b_rfk.c:295).
fn dack_backup_s0<H: Host>(host: &mut H, dack: &mut Dack) {
    phy_write32_mask(host, R_P0_NRBW, B_P0_NRBW_DBG, 0x1);
    let [msbk_i, msbk_q] = &mut dack.msbk;
    for (i, (ic, qc)) in (0u32..).zip(msbk_i.iter_mut().zip(msbk_q.iter_mut())) {
        phy_write32_mask(host, R_DCOF0, B_DCOF0_V, i);
        *ic = low8(phy_read32_mask(host, R_DACK_S0P2, B_DACK_S0M0));
        phy_write32_mask(host, R_DCOF8, B_DCOF8_V, i);
        *qc = low8(phy_read32_mask(host, R_DACK_S0P3, B_DACK_S0M1));
    }
    dack.biask = [
        phy_read32_mask(host, R_DACK_BIAS00, B_DACK_BIAS00),
        phy_read32_mask(host, R_DACK_BIAS01, B_DACK_BIAS01),
    ];
    // `u8` de C : la somme garde ses huit bits de poids faible.
    dack.dadck = [
        low8(phy_read32_mask(host, R_DACK_DADCK00, B_DACK_DADCK00)).wrapping_add(24),
        low8(phy_read32_mask(host, R_DACK_DADCK01, B_DACK_DADCK01)).wrapping_add(24),
    ];
}

/// `_dack_reload_by_path` (rtw8851b_rfk.c:322), chemin A ; `index` vaut
/// 0 (I) ou 1 (Q).
fn dack_reload_by_path<H: Host>(host: &mut H, dack: &Dack, index: usize) {
    let offset: u32 = if index == 0 { 0 } else { 0x14 };
    phy_write32_mask(host, R_DCOF1, B_DCOF1_RST, 0x1);
    phy_write32_mask(host, R_DCOF9, B_DCOF9_RST, 0x1);

    let (msbk, biask, dadck) = match (
        dack.msbk.get(index),
        dack.biask.get(index),
        dack.dadck.get(index),
    ) {
        (Some(msbk), Some(biask), Some(dadck)) => (msbk, *biask, *dadck),
        _ => return,
    };
    // msbk_d 15/14/13/12 à 0xc200, 11/10/9/8 à 0xc204, 7/6/5/4 à 0xc208,
    // 3/2/1/0 à 0xc20c : l'indice le plus bas dans l'octet de poids faible.
    for (reg, word) in [0xc200_u32, 0xc204, 0xc208, 0xc20c]
        .into_iter()
        .zip(msbk.rchunks_exact(4))
    {
        let bytes = <[u8; 4]>::try_from(word).unwrap_or_default();
        phy_write32(host, reg.wrapping_add(offset), u32::from_le_bytes(bytes));
    }
    // dadck_d/biask_d
    let tmp = biask.wrapping_shl(22) | u32::from(dadck).wrapping_shl(14);
    phy_write32(host, 0xc210_u32.wrapping_add(offset), tmp);
    phy_write32_mask(host, R_DACKN0_CTL.wrapping_add(offset), B_DACKN0_EN, 0x1);
}

/// `sign_extend32(value, 11)` : le champ de 12 bits est signé.
const fn sign_extend12(value: u32) -> i32 {
    i32::from_ne_bytes(value.wrapping_shl(20).to_ne_bytes()).wrapping_shr(20)
}

/// `0x80 - sign_extend32(dc, 11) * 6`, rangé dans le `u8` de Linux.
const fn dadck_code(dc: u32) -> u8 {
    let code = 0x80_i32.wrapping_sub(sign_extend12(dc).wrapping_mul(6));
    code.to_le_bytes()[0]
}

/// `_new_dadck` (rtw8851b_rfk.c:427) : décalage continu des CNA.
fn new_dadck<H: Host>(host: &mut H, dack: &mut Dack) -> Result<bool, Error> {
    parse(host, &DADCK_SETUP_DEFS);
    // « [DACK]S0 DADCK timeout »
    let in_time = poll_bb_bit(host, R_ADDCKR0, 0x1)?;

    phy_write32_mask(host, R_ADDCK0, B_ADDCK0_IQ, 0x0);
    let i_dc = phy_read32_mask(host, R_ADDCKR0, B_ADDCKR0_DC);
    phy_write32_mask(host, R_ADDCK0, B_ADDCK0_IQ, 0x1);
    let q_dc = phy_read32_mask(host, R_ADDCKR0, B_ADDCKR0_DC);

    dack.dadck = [dadck_code(i_dc), dadck_code(q_dc)];
    let [ic, qc] = dack.dadck;
    phy_write32_mask(host, R_DACKN0_CTL, B_DACKN0_V, u32::from(ic));
    phy_write32_mask(host, R_DACKN1_CTL, B_DACKN1_V, u32::from(qc));

    parse(host, &DADCK_POST_DEFS);
    Ok(in_time)
}

// --- rx_dck ------------------------------------------------------------------

/// `rtw8851b_rx_dck` (rtw8851b_rfk.c:3435) pour la PHY 0, sans la
/// coexistence ni l'arrêt de l'émission (voir le module) : décalage
/// continu de la réception.
fn rx_dck<H: Host>(host: &mut H) -> Result<bool, Error> {
    let rx_mode = wait_rx_mode(host)?;
    let dck = rx_dck_path_a(host)?;
    Ok(rx_mode && dck)
}

/// `_wait_rx_mode` (rtw8851b_rfk.c:221), `kpath` = `RF_A` : attend que la
/// radio ne soit plus en émission (mode 2).
fn wait_rx_mode<H: Host>(host: &mut H) -> Result<bool, Error> {
    poll(host, 2, 5000, |host| {
        Ok(read_rf(host, RR_MOD, RR_MOD_MASK)? != 2)
    })
}

/// `_rx_dck` (rtw8851b_rfk.c:633), `is_tssi_mode` faux (posé par
/// `rtw8851b_rfk_init`), une seule radio.
fn rx_dck_path_a<H: Host>(host: &mut H) -> Result<bool, Error> {
    let rf_reg5 = read_rf(host, RR_RSV1, RFREG_MASK)?;
    write_rf(host, RR_RSV1, RR_RSV1_RST, 0x0)?;
    write_rf(host, RR_MOD, RR_MOD_MASK, RF_RX)?;
    let in_time = set_rx_dck(host, RF_RX)?;
    write_rf(host, RR_RSV1, RFREG_MASK, rf_reg5)?;
    Ok(in_time)
}

/// `_set_rx_dck` (rtw8851b_rfk.c:613).
fn set_rx_dck<H: Host>(host: &mut H, rf_mode: u32) -> Result<bool, Error> {
    write_rf(host, RR_DCK, RR_DCK_LV, 0x0)?;
    write_rf(host, RR_DCK, RR_DCK_LV, 0x1)?;
    let in_time = poll_rf(host, RR_DCK, 0x100, 2, 2000)?;
    write_rf(host, RR_DCK, RR_DCK_LV, 0x0)?;
    rxbb_ofst_swap(host, rf_mode)?;
    Ok(in_time)
}

/// `_rxbb_ofst_swap` (rtw8851b_rfk.c:594).
fn rxbb_ofst_swap<H: Host>(host: &mut H, rf_mode: u32) -> Result<(), Error> {
    let val_i = read_rf(host, RR_DCK, RR_DCK_S1)?;
    let val_q = read_rf(host, RR_DCK1, RR_DCK1_S1)?;
    let val = val_q.wrapping_shl(4) | val_i;
    write_rf(host, RR_LUTWE2, RR_LUTWE2_DIS, 0x1)?;
    write_rf(host, RR_LUTWA, RFREG_MASK, rf_mode)?;
    write_rf(host, RR_LUTWD0, RFREG_MASK, val)?;
    write_rf(host, RR_LUTWE2, RR_LUTWE2_DIS, 0x0)?;
    Ok(())
}
