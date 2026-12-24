// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Porté de phy.h (rtw89_phy_write32*, rtw89_phy_read32*), de phy.c
// (rtw89_phy_read_rf, rtw89_phy_read_rf_a, rtw89_phy_read_rf_v1,
// rtw89_phy_write_rf, rtw89_phy_write_rf_a, rtw89_phy_write_rf_v1,
// rtw89_phy_config_bb_reg, rtw89_phy_cofig_rf_reg_store,
// rtw89_phy_config_rf_reg_fw, rtw89_phy_config_rf_reg_v1,
// rtw89_phy_init_bb_reg, rtw89_phy_init_rf_reg, rtw89_phy_nctl_poll,
// rtw89_phy_preinit_rf_nctl_ax, rtw89_phy_init_rf_nctl), de fw.c
// (rtw89_fw_h2c_rf_reg), de mac.h (rtw89_chip_reset_bb_rf,
// rtw89_mac_txpwr_write32), de mac.c (rtw89_mac_get_txpwr_cr_ax), de
// rtw8851b.c (rtw8851b_mac_enable_bb_rf, rtw8851b_mac_disable_bb_rf,
// rtw8851b_init_txpwr_unit, rtw8851b_set_txpwr_ul_tb_offset,
// rtw8851b_bb_reset_all, rtw8851b_bb_reset_en, rtw8851b_bb_reset,
// rtw8851b_bb_gpio_trsw, rtw8851b_bb_gpio_init,
// rtw8851b_bb_macid_ctrl_init, rtw8851b_bb_sethw, rtw8851b_set_bb_gpio,
// rtw8851b_set_mac_gpio, rtw8851b_rfe_gpio, rtw8851b_bb_ctrl_rx_path,
// rtw8851b_bb_cfg_txrx_path) et de rtw8851b_rfk_table.c
// (rtw8851b_nctl_post_defs).
//! Bande de base et radio de la RTL8851B : accès aux registres BB (MMIO à
//! `0x10000` + adresse BB) et RF (chemin A seul), chargement des tables,
//! réglages fixes.
//!
//! Ordre de Linux (`rtw89_core_start`) : [`reset_bb_rf`], [`init_bb`],
//! [`init_rf`] (puis envoi de [`RfPages::h2c`]), et dans
//! `rtw89_phy_dm_init` : [`bb_sethw`], [`rfe_gpio`], [`init_nctl`],
//! [`cfg_txrx_path`].

use crate::channel::{Efuse, Subband, set_gain_offset};
use crate::gain::Gains;
use crate::io::{self, shifted};
use crate::phy_regs::*;
use crate::{Error, Host, tables, xtal};
use core::fmt;
use quartz_wire::discreet::Bytes;

// --- Accès BB (phy.h) -----------------------------------------------------
//
// Linux ne lit pas les registres BB comme un signe d'absence : un registre
// BB peut valoir tout à un (R_RFE_E_A2 en est un). Ces accès lisent donc
// sans vérifier ; les attentes, elles, passent par `io::poll32`.

/// `addr + cr_base`, à la manière de C (sans débordement signalé).
const fn bb(addr: u32) -> u32 {
    addr.wrapping_add(PHY_CR_BASE)
}

/// `rtw89_phy_write32` (phy.h:745).
pub(crate) fn phy_write32<H: Host>(host: &mut H, addr: u32, data: u32) {
    host.write32(bb(addr), data);
}

/// `rtw89_phy_read32` (phy.h:789).
pub(crate) fn phy_read32<H: Host>(host: &mut H, addr: u32) -> u32 {
    host.read32(bb(addr))
}

/// `rtw89_phy_write32_mask` (phy.h:767) ; aussi `rtw89_phy_write32_idx`
/// pour la PHY 0 sans DBCC.
pub(crate) fn phy_write32_mask<H: Host>(host: &mut H, addr: u32, mask: u32, data: u32) {
    let orig = host.read32(bb(addr));
    host.write32(bb(addr), orig & !mask | shifted(data, mask));
}

/// `rtw89_phy_read32_mask` (phy.h:796).
pub(crate) fn phy_read32_mask<H: Host>(host: &mut H, addr: u32, mask: u32) -> u32 {
    (host.read32(bb(addr)) & mask)
        .checked_shr(mask.trailing_zeros())
        .unwrap_or(0)
}

/// `rtw89_phy_write32_set` (phy.h:751).
pub(crate) fn phy_write32_set<H: Host>(host: &mut H, addr: u32, bits: u32) {
    let orig = host.read32(bb(addr));
    host.write32(bb(addr), orig | bits);
}

/// `rtw89_phy_write32_clr` (phy.h:759).
pub(crate) fn phy_write32_clr<H: Host>(host: &mut H, addr: u32, bits: u32) {
    let orig = host.read32(bb(addr));
    host.write32(bb(addr), orig & !bits);
}

/// Un `s32` de C passé là où Linux attend un `u32` (complément à deux).
pub(crate) const fn s32_bits(value: i32) -> u32 {
    u32::from_ne_bytes(value.to_ne_bytes())
}

/// `rtw89_write8_mask` (core.h:8445) : le champ `mask` de l'octet prend
/// `data`.
pub(crate) fn write8_mask<H: Host>(host: &mut H, addr: u32, mask: u8, data: u8) {
    let placed = data.checked_shl(mask.trailing_zeros()).unwrap_or(0) & mask;
    let orig = host.read8(addr);
    host.write8(addr, orig & !mask | placed);
}

// --- Accès RF, chemin A (phy.c) ------------------------------------------

/// Attente du bus SWSI : 1 µs entre deux lectures, 30 µs en tout
/// (`read_poll_timeout_atomic(…, 1, 30, …)`).
const SWSI_TRIES: u32 = 31;

/// `RF_PATH_A` : la seule radio de la puce (`rf_path_num` = 1).
const RF_PATH_A: u32 = 0;

/// `rtw89_phy_write_rf` (phy.c:1128) : accès direct par la fenêtre MMIO
/// de la radio.
fn write_rf_direct<H: Host>(host: &mut H, addr: u32, mask: u32, data: u32) {
    let direct = RF_BASE_ADDR_A.wrapping_add((addr & 0xff) << 2);
    phy_write32_mask(host, direct, mask & RFREG_MASK, data);
    // « delay to ensure writing properly »
    host.pause(1);
}

/// `rtw89_phy_check_swsi_busy` (phy.c:922) attendu jusqu'au repos.
fn wait_swsi_idle<H: Host>(host: &mut H) -> Result<(), Error> {
    io::poll32(
        host,
        bb(R_SWSI_V1),
        B_SWSI_W_BUSY_V1 | B_SWSI_R_BUSY_V1,
        0,
        SWSI_TRIES,
        1,
    )
}

/// `rtw89_phy_write_rf_a` (phy.c:1153) : écriture par le bus série SWSI.
fn write_rf_swsi<H: Host>(host: &mut H, addr: u32, mask: u32, data: u32) -> Result<(), Error> {
    wait_swsi_idle(host)?;
    let mut data = data & RFREG_MASK;
    let mask = mask & RFREG_MASK;
    let b_msk_en = mask != RFREG_MASK;
    if b_msk_en {
        phy_write32_mask(host, R_SWSI_BIT_MASK_V1, RFREG_MASK, mask);
        data = data.checked_shl(mask.trailing_zeros()).unwrap_or(0) & RFREG_MASK;
    }
    let val = shifted(u32::from(b_msk_en), B_SWSI_DATA_BIT_MASK_EN_V1)
        | shifted(RF_PATH_A, B_SWSI_DATA_PATH_V1)
        | shifted(addr, B_SWSI_DATA_ADDR_V1)
        | shifted(data, B_SWSI_DATA_VAL_V1);
    phy_write32_mask(host, R_SWSI_DATA_V1, MASKDWORD, val);
    Ok(())
}

/// `rtw89_phy_read_rf` (phy.c:928) : lecture directe.
fn read_rf_direct<H: Host>(host: &mut H, addr: u32, mask: u32) -> u32 {
    let direct = RF_BASE_ADDR_A.wrapping_add((addr & 0xff) << 2);
    phy_read32_mask(host, direct, mask & RFREG_MASK)
}

/// `rtw89_phy_read_rf_a` (phy.c:950) : lecture par le bus série SWSI.
fn read_rf_swsi<H: Host>(host: &mut H, addr: u32, mask: u32) -> Result<u32, Error> {
    wait_swsi_idle(host)?;
    let val =
        shifted(RF_PATH_A, B_SWSI_READ_ADDR_PATH_V1) | shifted(addr, B_SWSI_READ_ADDR_ADDR_V1);
    phy_write32_mask(host, R_SWSI_READ_ADDR_V1, B_SWSI_READ_ADDR_V1, val);
    host.pause(2);
    io::poll32(
        host,
        bb(R_SWSI_V1),
        B_SWSI_R_DATA_DONE_V1,
        B_SWSI_R_DATA_DONE_V1,
        SWSI_TRIES,
        1,
    )?;
    Ok(phy_read32_mask(host, R_SWSI_V1, mask & RFREG_MASK))
}

/// Écrit le champ `mask` du registre RF `addr` du chemin A
/// (`rtw89_phy_write_rf_v1`, phy.c:1190) : accès direct si le bit ADSEL
/// (`0x10000`) de l'adresse est mis, bus SWSI sinon.
///
/// # Errors
///
/// [`Error::Timeout`] si le bus SWSI reste occupé 30 µs (Linux : « write
/// rf busy swsi », l'écriture est perdue), [`Error::Absent`] sans carte.
pub fn write_rf<H: Host>(host: &mut H, addr: u32, mask: u32, data: u32) -> Result<(), Error> {
    if addr & RTW89_RF_ADDR_ADSEL_MASK != 0 {
        write_rf_direct(host, addr, mask, data);
        Ok(())
    } else {
        write_rf_swsi(host, addr, mask, data)
    }
}

/// Lit le champ `mask` du registre RF `addr` du chemin A
/// (`rtw89_phy_read_rf_v1`, phy.c:984).
///
/// # Errors
///
/// [`Error::Timeout`] là où Linux rend `INV_RF_DATA` (bus SWSI occupé ou
/// lecture jamais finie), [`Error::Absent`] sans carte.
pub fn read_rf<H: Host>(host: &mut H, addr: u32, mask: u32) -> Result<u32, Error> {
    if addr & RTW89_RF_ADDR_ADSEL_MASK != 0 {
        Ok(read_rf_direct(host, addr, mask))
    } else {
        read_rf_swsi(host, addr, mask)
    }
}

// --- Mise en marche de la bande de base (rtw8851b.c) ----------------------

/// Alimente la bande de base et la radio (`rtw8851b_mac_enable_bb_rf`,
/// rtw8851b.c:2445).
///
/// # Errors
///
/// [`Error::Absent`] sans carte, [`Error::Timeout`] si le bus du quartz se
/// tait.
pub fn enable_bb_rf<H: Host>(host: &mut H) -> Result<(), Error> {
    io::set8(
        host,
        R_AX_SYS_FUNC_EN,
        B_AX_FEN_BBRSTB | B_AX_FEN_BB_GLB_RSTN,
    );
    io::set32(host, R_AX_WLRF_CTRL, B_AX_AFC_AFEDIG)?;
    io::clear32(host, R_AX_WLRF_CTRL, B_AX_AFC_AFEDIG)?;
    io::set32(host, R_AX_WLRF_CTRL, B_AX_AFC_AFEDIG)?;
    xtal::write(host, XTAL_SI_WL_RFC_S0, 0xc7, FULL_BIT_MASK)?;
    xtal::write(host, XTAL_SI_WL_RFC_S1, 0xc7, FULL_BIT_MASK)?;
    host.write8(R_AX_PHYREG_SET, PHYREG_SET_XYN_CYCLE);
    Ok(())
}

/// Coupe la bande de base et la radio (`rtw8851b_mac_disable_bb_rf`,
/// rtw8851b.c:2470).
///
/// # Errors
///
/// Comme [`enable_bb_rf`].
pub fn disable_bb_rf<H: Host>(host: &mut H) -> Result<(), Error> {
    io::clear32(host, R_AX_WLRF_CTRL, B_AX_AFC_AFEDIG)?;
    io::clear8(
        host,
        R_AX_SYS_FUNC_EN,
        B_AX_FEN_BBRSTB | B_AX_FEN_BB_GLB_RSTN,
    );
    let s0 = xtal::read(host, XTAL_SI_WL_RFC_S0)? & !XTAL_SI_RF00S_EN;
    xtal::write(host, XTAL_SI_WL_RFC_S0, s0, FULL_BIT_MASK)?;
    let s1 = xtal::read(host, XTAL_SI_WL_RFC_S1)? & !XTAL_SI_RF10S_EN;
    xtal::write(host, XTAL_SI_WL_RFC_S1, s1, FULL_BIT_MASK)
}

/// Coupe puis rallume bande de base et radio (`rtw89_chip_reset_bb_rf`,
/// mac.h:1377).
///
/// # Errors
///
/// Comme [`enable_bb_rf`].
pub fn reset_bb_rf<H: Host>(host: &mut H) -> Result<(), Error> {
    disable_bb_rf(host)?;
    enable_bb_rf(host)
}

/// `rtw8851b_bb_reset_all` (rtw8851b.c:1548), PHY 0.
pub(crate) fn bb_reset_all<H: Host>(host: &mut H) {
    phy_write32_mask(host, R_S0_HW_SI_DIS, B_S0_HW_SI_DIS_W_R_TRIG, 0x7);
    host.pause(1);
    phy_write32_mask(host, R_RSTB_ASYNC, B_RSTB_ASYNC_ALL, 1);
    phy_write32_mask(host, R_RSTB_ASYNC, B_RSTB_ASYNC_ALL, 0);
    phy_write32_mask(host, R_S0_HW_SI_DIS, B_S0_HW_SI_DIS_W_R_TRIG, 0x0);
    phy_write32_mask(host, R_RSTB_ASYNC, B_RSTB_ASYNC_ALL, 1);
}

/// `rtw8851b_bb_reset_en` (rtw8851b.c:1558), PHY 0.
pub(crate) fn bb_reset_en<H: Host>(host: &mut H, band_2g: bool, en: bool) {
    if en {
        phy_write32_mask(host, R_S0_HW_SI_DIS, B_S0_HW_SI_DIS_W_R_TRIG, 0x0);
        phy_write32_mask(host, R_RSTB_ASYNC, B_RSTB_ASYNC_ALL, 1);
        if band_2g {
            phy_write32_mask(host, R_RXCCA, B_RXCCA_DIS, 0x0);
        }
        phy_write32_mask(host, R_PD_CTRL, B_PD_HIT_DIS, 0x0);
    } else {
        phy_write32_mask(host, R_RXCCA, B_RXCCA_DIS, 0x1);
        phy_write32_mask(host, R_PD_CTRL, B_PD_HIT_DIS, 0x1);
        phy_write32_mask(host, R_S0_HW_SI_DIS, B_S0_HW_SI_DIS_W_R_TRIG, 0x7);
        host.pause(1);
        phy_write32_mask(host, R_RSTB_ASYNC, B_RSTB_ASYNC_ALL, 0);
    }
}

/// Remet la bande de base à zéro (`rtw8851b_bb_reset`, rtw8851b.c:1578,
/// appelé par `rtw89_phy_bb_reset`, PHY 0).
pub fn bb_reset<H: Host>(host: &mut H) {
    let rst = B_P0_TXPW_RSTB_MANON | B_P0_TXPW_RSTB_TSSI;
    phy_write32_mask(host, R_P0_TXPW_RSTB, rst, 0x1);
    phy_write32_set(host, R_P0_TSSI_TRK, B_P0_TSSI_TRK_EN);
    bb_reset_all(host);
    phy_write32_mask(host, R_P0_TXPW_RSTB, rst, 0x3);
    phy_write32_clr(host, R_P0_TSSI_TRK, B_P0_TSSI_TRK_EN);
}

// --- Tables BB -------------------------------------------------------------

/// Une ligne de table BB ou NCTL (`rtw89_phy_config_bb_reg`, phy.c:1347) :
/// pseudo-adresses d'attente `0xf9` à `0xfe`, ligne sautée si
/// `data == BYPASS_CR_DATA`, sinon écriture au registre BB `addr`.
pub fn config_bb_reg<H: Host>(host: &mut H, addr: u32, data: u32) {
    match addr {
        0xfe => host.pause(50_000),
        0xfd => host.pause(5_000),
        0xfc => host.pause(1_000),
        0xfb => host.pause(50),
        0xfa => host.pause(5),
        0xf9 => host.pause(1),
        _ if data == BYPASS_CR_DATA => {}
        _ => phy_write32(host, addr, data),
    }
}

/// `rtw89_mac_txpwr_write32` (mac.h:1588) par `rtw89_mac_get_txpwr_cr_ax`
/// (mac.c:6269), PHY 0, quota SCC : seuls `R_AX_PWR_RATE_CTRL` à
/// `CMAC1_START_ADDR_AX` exclu sont permis.
pub(crate) fn txpwr_write32<H: Host>(host: &mut H, reg: u32, val: u32) -> Result<(), Error> {
    if !(R_AX_PWR_RATE_CTRL..CMAC1_START_ADDR_AX).contains(&reg) {
        return Err(Error::Unsupported);
    }
    host.write32(reg, val);
    Ok(())
}

/// `rtw8851b_set_txpwr_ul_tb_offset` (rtw8851b.c:1950), MAC 0.
fn set_txpwr_ul_tb_offset<H: Host>(host: &mut H, pw_ofst: i8) -> Result<(), Error> {
    if !(-16..=15).contains(&pw_ofst) {
        return Ok(()); // « [ULTB] Err pwr_offset » : rien n'est écrit
    }
    io::set32(host, R_AX_PWR_UL_TB_CTRL, B_AX_PWR_UL_TB_CTRL_EN)?;
    io::mask32(
        host,
        R_AX_PWR_UL_TB_1T,
        B_AX_PWR_UL_TB_1T_MASK,
        s32_bits(pw_ofst.into()),
    )?;
    let pw_ofst = pw_ofst.saturating_sub(3).max(-16);
    io::mask32(
        host,
        R_AX_PWR_UL_TB_2T,
        B_AX_PWR_UL_TB_2T_MASK,
        s32_bits(pw_ofst.into()),
    )
}

/// `rtw8851b_init_txpwr_unit` (rtw8851b.c:1972), PHY 0.
fn init_txpwr_unit<H: Host>(host: &mut H) -> Result<(), Error> {
    txpwr_write32(host, R_AX_PWR_UL_CTRL2, 0x0776_3333)?;
    txpwr_write32(host, R_AX_PWR_COEXT_CTRL, 0x01eb_f000)?;
    txpwr_write32(host, R_AX_PWR_UL_CTRL0, 0x0002_f8ff)?;
    set_txpwr_ul_tb_offset(host, 0)
}

/// Charge la bande de base (`rtw89_phy_init_bb_reg`, phy.c:1885) : la
/// table BB_REG (écrite), l'unité de puissance, la table BB_GAIN (gardée
/// dans les [`Gains`] rendus), puis la remise à zéro BB.
///
/// # Errors
///
/// Celles de [`tables::init_reg`] (Linux les journalise et poursuit ;
/// ici le chargement s'arrête) et [`Error::Absent`] sans carte.
pub fn init_bb<H, R, G>(
    host: &mut H,
    bb_reg: R,
    bb_gain: G,
    rfe: u8,
    cv: u8,
) -> Result<Gains, Error>
where
    H: Host,
    R: Iterator<Item = (u32, u32)> + Clone,
    G: Iterator<Item = (u32, u32)> + Clone,
{
    tables::init_reg(bb_reg, rfe, cv, |addr, data| {
        config_bb_reg(host, addr, data);
        Ok(())
    })?;
    init_txpwr_unit(host)?;
    let mut gains = Gains::new();
    tables::init_reg(bb_gain, rfe, cv, |addr, data| {
        gains.config(addr, data, rfe);
        Ok(())
    })?;
    bb_reset(host);
    Ok(gains)
}

// --- Tables RF et pages H2C ------------------------------------------------

/// `RTW89_H2C_RF_PAGE_SIZE` (fw.h:4739) : mots par page.
pub const RTW89_H2C_RF_PAGE_SIZE: usize = 500;
/// `RTW89_H2C_RF_PAGE_NUM` (fw.h:4740).
pub const RTW89_H2C_RF_PAGE_NUM: usize = 3;
/// `H2C_CAT_OUTSRC` (fw.h:4953).
pub const H2C_CAT_OUTSRC: u8 = 0x2;
/// `H2C_CL_OUTSRC_RF_REG_A` (fw.h:4967).
pub const H2C_CL_OUTSRC_RF_REG_A: u8 = 0x8;

const PAGE_BYTES: usize = RTW89_H2C_RF_PAGE_SIZE * 4;
const PAGES_BYTES: usize = PAGE_BYTES * RTW89_H2C_RF_PAGE_NUM;
const PAGES_WORDS: usize = RTW89_H2C_RF_PAGE_SIZE * RTW89_H2C_RF_PAGE_NUM;

/// Les réglages RF que le micrologiciel garde pour changer lui-même de
/// canal (`struct rtw89_fw_h2c_rf_reg_info`, fw.h:4741) : au plus trois
/// pages de 500 mots `le32(addr << 20 | data)`.
#[derive(Clone)]
pub struct RfPages {
    bytes: [u8; PAGES_BYTES],
    count: usize,
    dropped: u32,
}

impl fmt::Debug for RfPages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RfPages")
            .field("bytes", &Bytes(self.bytes.len()))
            .field("count", &self.count)
            .field("dropped", &self.dropped)
            .finish()
    }
}

impl Default for RfPages {
    fn default() -> Self {
        Self::new()
    }
}

/// Une commande H2C de pages RF : catégorie `H2C_CAT_OUTSRC`, classe
/// `H2C_CL_OUTSRC_RF_REG_A`, fonction = numéro de page, sans demande
/// d'accusé (`rtw89_fw_h2c_rf_reg`, fw.c:8653).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RfH2c<'a> {
    /// Catégorie (`H2C_CAT_OUTSRC`).
    pub cat: u8,
    /// Classe (`H2C_CL_OUTSRC_RF_REG_A`).
    pub class: u8,
    /// Fonction : numéro de la page, de 0 à 2.
    pub func: u8,
    /// Les mots de la page, petit-boutistes ; `len` = 4 × mots.
    pub payload: &'a [u8],
}

impl fmt::Debug for RfH2c<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RfH2c")
            .field("cat", &self.cat)
            .field("class", &self.class)
            .field("func", &self.func)
            .field("payload", &Bytes(self.payload.len()))
            .finish()
    }
}

impl RfPages {
    /// Des pages vides.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: [0; PAGES_BYTES],
            count: 0,
            dropped: 0,
        }
    }

    /// Vide les pages (`info->curr_idx = 0`).
    pub fn clear(&mut self) {
        self.count = 0;
        self.dropped = 0;
    }

    /// Mots gardés.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Vrai sans aucun mot.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Mots perdus faute de place (Linux : « RF parameters exceed size »).
    #[must_use]
    pub const fn dropped(&self) -> u32 {
        self.dropped
    }

    /// `rtw89_phy_cofig_rf_reg_store` (phy.c:1624).
    fn store(&mut self, addr: u32, data: u32) {
        if self.count >= PAGES_WORDS {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        // (addr << 20) | data, en u32 de C : les bits au-delà de 31 tombent.
        let word = addr.wrapping_shl(20) | data;
        let at = self.count.saturating_mul(4);
        if let Some(slot) = self.bytes.get_mut(at..at.saturating_add(4)) {
            slot.copy_from_slice(&word.to_le_bytes());
            self.count = self.count.saturating_add(1);
        }
    }

    /// Les commandes à envoyer, dans l'ordre (`rtw89_phy_config_rf_reg_fw`,
    /// phy.c:1643) : une par page non vide.
    pub fn h2c(&self) -> impl Iterator<Item = RfH2c<'_>> {
        (0..RTW89_H2C_RF_PAGE_NUM).filter_map(move |page| {
            let first = page.checked_mul(RTW89_H2C_RF_PAGE_SIZE)?;
            let words = self.count.checked_sub(first)?.min(RTW89_H2C_RF_PAGE_SIZE);
            if words == 0 {
                return None;
            }
            let start = first.checked_mul(4)?;
            let end = start.checked_add(words.checked_mul(4)?)?;
            Some(RfH2c {
                cat: H2C_CAT_OUTSRC,
                class: H2C_CL_OUTSRC_RF_REG_A,
                func: u8::try_from(page).ok()?,
                payload: self.bytes.get(start..end)?,
            })
        })
    }
}

/// Une ligne de la table radio (`rtw89_phy_config_rf_reg_v1`,
/// phy.c:1713) : `0xfe` attend 50 ms ; toute autre adresse est écrite en
/// entier (`RFREG_MASK`), et gardée dans les pages si elle vaut au moins
/// `0x100`.
///
/// # Errors
///
/// Celles de [`write_rf`] (Linux poursuit, et garde quand même la ligne).
pub fn config_rf_reg_v1<H: Host>(
    host: &mut H,
    pages: &mut RfPages,
    addr: u32,
    data: u32,
) -> Result<(), Error> {
    if addr == 0xfe {
        host.pause(50_000);
        return Ok(());
    }
    write_rf(host, addr, RFREG_MASK, data)?;
    if addr < 0x100 {
        return Ok(());
    }
    pages.store(addr, data);
    Ok(())
}

/// Charge la radio A (`rtw89_phy_init_rf_reg`, phy.c:2005, sans `noio`) et
/// remplit `pages`, à envoyer ensuite par [`RfPages::h2c`].
///
/// # Errors
///
/// Celles de [`tables::init_reg`] et de [`write_rf`].
pub fn init_rf<H, R>(
    host: &mut H,
    radio_a: R,
    rfe: u8,
    cv: u8,
    pages: &mut RfPages,
) -> Result<(), Error>
where
    H: Host,
    R: Iterator<Item = (u32, u32)> + Clone,
{
    pages.clear();
    // by_acv ne vaut que pour la RTL8922D : cv est celui de la puce.
    tables::init_reg(radio_a, rfe, cv, |addr, data| {
        config_rf_reg_v1(host, pages, addr, data)
    })
}

// --- NCTL ----------------------------------------------------------------

/// `rtw8851b_nctl_post_defs` (rtw8851b_rfk_table.c:480) : `{adresse BB,
/// masque, valeur}`, tous `RTW89_RFK_F_WM`.
const NCTL_POST_DEFS: [(u32, u32, u32); 17] = [
    (0x5864, 0x1800_0000, 0x3),
    (0x7864, 0x1800_0000, 0x3),
    (0x030c, 0xff00_0000, 0x13),
    (0x032c, 0xffff_0000, 0x0041),
    (0x12b8, 0x1000_0000, 0x1),
    (0x2008, 0x01ff_ffff, 0x00f_ffff),
    (0x0c60, 0x0000_0003, 0x3),
    (0x0c6c, 0x0000_0001, 0x1),
    (0x58ac, 0x0800_0000, 0x1),
    (0x78ac, 0x0800_0000, 0x1),
    (0x0730, 0x0000_3800, 0x7),
    (0x2730, 0x0000_3800, 0x7),
    (0x0c7c, 0x00e0_0000, 0x1),
    (0x58c0, 0x0001_ffff, 0x00000),
    (0x78c0, 0x0001_ffff, 0x00000),
    (0x58fc, 0x3f00_0000, 0x00),
    (0x78fc, 0x3f00_0000, 0x00),
];

/// `rtw89_phy_nctl_poll` (phy.c:1998).
fn nctl_poll<H: Host>(host: &mut H) -> u32 {
    phy_write32(host, 0x8080, 0x4);
    host.pause(1);
    phy_read32(host, 0x8080)
}

/// `rtw89_phy_preinit_rf_nctl_ax` (phy.c:2041), cas RTL8851B : rend vrai
/// si le bloc NCTL a répondu (`read_poll_timeout(…, 10, 1000, …)`).
fn preinit_rf_nctl<H: Host>(host: &mut H) -> bool {
    // Horloge et remise à zéro IQK/DPK.
    phy_write32_set(host, R_IOQ_IQK_DPK, 0x3);
    phy_write32_set(host, R_GNT_BT_WGT_EN, 0x1);
    phy_write32_set(host, R_P0_PATH_RST, 0x800_0000);
    // check 0x8080
    phy_write32(host, R_NCTL_CFG, 0x8);
    for _ in 0..100 {
        if nctl_poll(host) == 0x4 {
            return true;
        }
        host.pause(10);
    }
    nctl_poll(host) == 0x4
}

/// Prépare le bloc NCTL des calibrations (`rtw89_phy_init_rf_nctl`,
/// phy.c:2065) : attente du bloc, table RF_NCTL (écrite comme une table
/// BB), puis `rtw8851b_nctl_post_defs`.
///
/// # Errors
///
/// Celles de [`tables::init_reg`] ; [`Error::Timeout`] si le bloc n'a pas
/// répondu, rendu **après** la table et les réglages qui suivent : Linux
/// signale « failed to poll nctl block » et poursuit, la puce est donc
/// dans l'état où Linux la laisse.
pub fn init_nctl<H, R>(host: &mut H, nctl: R, rfe: u8, cv: u8) -> Result<(), Error>
where
    H: Host,
    R: Iterator<Item = (u32, u32)> + Clone,
{
    let ready = preinit_rf_nctl(host);
    tables::init_reg(nctl, rfe, cv, |addr, data| {
        config_bb_reg(host, addr, data);
        Ok(())
    })?;
    for (addr, mask, data) in NCTL_POST_DEFS {
        phy_write32_mask(host, addr, mask, data);
    }
    if ready { Ok(()) } else { Err(Error::Timeout) }
}

// --- Réglages fixes (chip->ops->bb_sethw, rfe_gpio, cfg_txrx_path) ---------

/// `rtw8851b_bb_macid_ctrl_init` (rtw8851b.c:1632), PHY 0.
fn bb_macid_ctrl_init<H: Host>(host: &mut H) -> Result<(), Error> {
    let mut addr = R_AX_PWR_MACID_LMT_TABLE0;
    while addr <= R_AX_PWR_MACID_LMT_TABLE127 {
        txpwr_write32(host, addr, 0)?;
        addr = addr.saturating_add(4);
    }
    Ok(())
}

/// `rtw8851b_bb_gpio_trsw` (rtw8851b.c:1591), chemin A.
fn bb_gpio_trsw<H: Host>(
    host: &mut H,
    tx_path_en: bool,
    trsw_tx: bool,
    trsw_rx: bool,
    trsw_a: u32,
    trsw_b: u32,
) {
    let mask_ofst =
        16 | (u32::from(tx_path_en) << 3) | (u32::from(trsw_tx) << 2) | (u32::from(trsw_rx) << 1);
    let val = shifted(trsw_a, B_P0_TRSW_A) | shifted(trsw_b, B_P0_TRSW_B);
    let mask = (B_P0_TRSW_A | B_P0_TRSW_B)
        .checked_shl(mask_ofst)
        .unwrap_or(0);
    phy_write32_mask(host, R_P0_TRSW, mask, val);
}

/// `rtw8851b_bb_gpio_init` (rtw8851b.c:1609).
fn bb_gpio_init<H: Host>(host: &mut H) {
    phy_write32_set(host, R_P0_TRSW, B_P0_TRSW_A);
    phy_write32_clr(host, R_P0_TRSW, B_P0_TRSW_X);
    phy_write32_clr(host, R_P0_TRSW, B_P0_TRSW_SO_A2);
    phy_write32(host, R_RFE_SEL0_BASE, 0x7777_7777);
    phy_write32(host, R_RFE_SEL32_BASE, 0x7777_7777);

    phy_write32(host, R_RFE_E_A2, 0xffff_ffff);
    phy_write32(host, R_RFE_O_SEL_A2, 0);
    phy_write32(host, R_RFE_SEL0_A2, 0);
    phy_write32(host, R_RFE_SEL32_A2, 0);

    bb_gpio_trsw(host, false, false, false, 0, 1);
    bb_gpio_trsw(host, false, false, true, 1, 0);
    bb_gpio_trsw(host, false, true, false, 1, 0);
    bb_gpio_trsw(host, false, true, true, 1, 0);
    bb_gpio_trsw(host, true, false, false, 0, 1);
    bb_gpio_trsw(host, true, false, true, 1, 0);
    bb_gpio_trsw(host, true, true, false, 1, 0);
    bb_gpio_trsw(host, true, true, true, 1, 0);
}

/// Réglages fixes de la bande de base (`rtw8851b_bb_sethw`,
/// rtw8851b.c:1642), à faire après le chargement des tables : lit aussi
/// les bases de gain de `efuse` (`offset_base`, `rssi_base`).
///
/// # Errors
///
/// [`Error::Absent`] sans carte.
pub fn bb_sethw<H: Host>(host: &mut H, efuse: &mut Efuse) -> Result<(), Error> {
    phy_write32_clr(host, R_P0_EN_SOUND_WO_NDP, B_P0_EN_SOUND_WO_NDP);
    bb_macid_ctrl_init(host)?;
    bb_gpio_init(host);
    io::clear32(host, R_AX_PWR_NORM_FORCE1, B_AX_FORCE_NTX_VALUE)?;
    io::set32(host, R_AX_PWR_NORM_FORCE1, B_AX_FORCE_NTX_EN)?;
    // « read these registers after loading BB parameters » ; s8 de C.
    let low = |v: u32| i8::from_ne_bytes([v.to_le_bytes()[0]]);
    efuse.offset_base = low(phy_read32_mask(host, R_P0_RPL1, B_P0_RPL1_BIAS_MASK));
    efuse.rssi_base = low(phy_read32_mask(host, R_P1_RPL1, B_P0_RPL1_BIAS_MASK));
    Ok(())
}

/// `rtw8851b_set_bb_gpio` (rtw8851b.c:859).
fn set_bb_gpio<H: Host>(host: &mut H, gpio_idx: u8, inv: bool, src_sel: u32) {
    if gpio_idx >= 32 {
        return;
    }
    let idx = u32::from(gpio_idx);
    // Deux registres de 32 bits pour 32 GPIO, deux bits chacun.
    let addr = R_RFE_SEL0_A2.wrapping_add((idx >> 4) << 2);
    let mask = B_RFE_SEL0_MASK.checked_shl((idx & 0xf) << 1).unwrap_or(0);
    phy_write32_mask(host, addr, mask, RF_PATH_A);
    phy_write32_mask(
        host,
        R_RFE_INV0,
        1u32.checked_shl(idx).unwrap_or(0),
        u32::from(inv),
    );
    // Quatre registres de 32 bits pour 32 GPIO, quatre bits chacun.
    let addr = R_RFE_SEL0_BASE.wrapping_add((idx >> 3) << 2);
    let mask = B_RFE_SEL0_SRC_MASK
        .checked_shl((idx & 0x7) << 2)
        .unwrap_or(0);
    phy_write32_mask(host, addr, mask, src_sel);
}

/// `rtw8851b_set_mac_gpio` (rtw8851b.c:881), GPIO 16 et 17.
fn set_mac_gpio<H: Host>(host: &mut H, func: u8) {
    match func {
        16 => write8_mask(
            host,
            R_AX_GPIO16_23_FUNC_SEL,
            B_AX_PINMUX_GPIO16_FUNC_SEL_MASK,
            1 << 3,
        ),
        17 => write8_mask(
            host,
            R_AX_GPIO16_23_FUNC_SEL,
            B_AX_PINMUX_GPIO17_FUNC_SEL_MASK,
            (1 << 7) >> 4,
        ),
        _ => {} // « undefined gpio func »
    }
}

/// Commutateur d'antenne (`rtw8851b_rfe_gpio`, rtw8851b.c:906) : pour
/// `rfe % 3 == 2` (rfe 2 compris), GPIO 16 (inversé) et 17 menés par
/// ANTSEL_0 du chemin A.
pub fn rfe_gpio<H: Host>(host: &mut H, rfe: u8) {
    if rfe > 50 {
        return;
    }
    if rfe % 3 == 2 {
        set_bb_gpio(host, 16, true, RFE_SEL0_SRC_ANTSEL_0);
        set_bb_gpio(host, 17, false, RFE_SEL0_SRC_ANTSEL_0);
        set_mac_gpio(host, 16);
        set_mac_gpio(host, 17);
    }
}

/// `R_P0_TRSW` (reg.h).
const R_P0_TRSW: u32 = 0x5868;
/// `B_P0_ANT_TRAIN_EN`, `B_P0_TX_ANT_SEL`, `B_P0_BT_FORCE_ANTIDX_EN`.
const B_P0_ANT_TRAIN_EN: u32 = 0x1;
const B_P0_TX_ANT_SEL: u32 = 0x2;
const B_P0_BT_FORCE_ANTIDX_EN: u32 = 0x1000;
/// `R_P0_ANT_SW` (reg.h), `B_P0_TRSW_TX_EXTEND`,
/// `B_P0_HW_ANTSW_DIS_BY_GNT_BT`.
const R_P0_ANT_SW: u32 = 0x0728;
const B_P0_TRSW_TX_EXTEND: u32 = 0xF;
const B_P0_HW_ANTSW_DIS_BY_GNT_BT: u32 = 0x1000;
/// `R_RFSW_CTRL_ANT0_BASE` (reg.h), `B_RFSW_CTRL_ANT_MAPPING`.
const R_RFSW_CTRL_ANT0_BASE: u32 = 0x5870;
const B_RFSW_CTRL_ANT_MAPPING: u32 = 0xFFFF;
/// `R_AX_XTAL_ON_CTRL3` (reg.h:291), réglage du quartz de la 8851B
/// (`rtw8851b_xtal_info`) : `B_AX_XTAL_SC_XO_A_BLOCK_MASK` et
/// `B_AX_XTAL_SC_XI_A_BLOCK_MASK`.
const R_AX_XTAL_ON_CTRL3: u32 = 0x028C;
const B_AX_XTAL_SC_XO_A_BLOCK_MASK: u32 = 0x7F00;
const B_AX_XTAL_SC_XI_A_BLOCK_MASK: u32 = 0x007F;
/// `R_DCFO_OPT`, `B_DCFO_OPT_EN` (reg.h:9535).
const R_DCFO_OPT: u32 = 0x4494;
const B_DCFO_OPT_EN: u32 = 1 << 29;
/// `R_DCFO_WEIGHT`, `B_DCFO_WEIGHT_MSK` (reg.h:9532).
const R_DCFO_WEIGHT: u32 = 0x4490;
const B_DCFO_WEIGHT_MSK: u32 = 0x0F00_0000;
/// `R_AX_PWR_UL_CTRL2`, `B_AX_PWR_UL_CFO_MASK` (reg.h:3509).
const R_AX_PWR_UL_CTRL2: u32 = 0xD248;
const B_AX_PWR_UL_CFO_MASK: u32 = 0x7;

/// Écart de fréquence (`rtw89_phy_cfo_init`, phy.c) : le quartz prend le
/// réglage de l'efuse (`xtal_cap`, `rtw89_phy_cfo_set_crystal_cap`, qui
/// écrit XO puis XI sur la 8851B), puis la compensation est mise en
/// marche (`rtw89_dcfo_comp_init`, `cfo_hw_comp` vrai sur cette puce).
///
/// # Errors
///
/// [`Error::Absent`] si la carte ne répond plus.
pub fn cfo_init<H: Host>(host: &mut H, xtal_cap: u8) -> Result<(), Error> {
    // `& B_AX_XTAL_SC_MASK` (7 bits) de Linux : l'écriture de champ ne
    // garde déjà que 7 bits.
    let cap = u32::from(xtal_cap);
    io::mask32(host, R_AX_XTAL_ON_CTRL3, B_AX_XTAL_SC_XO_A_BLOCK_MASK, cap)?;
    io::mask32(host, R_AX_XTAL_ON_CTRL3, B_AX_XTAL_SC_XI_A_BLOCK_MASK, cap)?;
    phy_write32_mask(host, R_DCFO_OPT, B_DCFO_OPT_EN, 1);
    phy_write32_mask(host, R_DCFO_WEIGHT, B_DCFO_WEIGHT_MSK, 8);
    io::mask32(host, R_AX_PWR_UL_CTRL2, B_AX_PWR_UL_CFO_MASK, 6)
}

/// `R_P0_ANTSEL` (reg.h) et ses champs.
const R_P0_ANTSEL: u32 = 0x586C;
const B_P0_ANTSEL_HW_CTRL: u32 = 0x0001_0000;
const B_P0_ANTSEL_BTG_TRX: u32 = 0x0020_0000;
const B_P0_ANTSEL_SW_2G: u32 = 0x0080_0000;
const B_P0_ANTSEL_SW_5G: u32 = 0x0200_0000;
const B_P0_ANTSEL_RX_ORI: u32 = 0x0000_00F0;
const B_P0_ANTSEL_RX_ALT: u32 = 0x0000_0F00;
const B_P0_ANTSEL_TX_ORI: u32 = 0x0000_F000;
const B_P0_ANTSEL_CGCS_CTRL: u32 = 0x0002_0000;
/// `ANTDIV_MAIN` et `ANTDIV_AUX` (phy.c).
const ANTDIV_MAIN: u32 = 0;
const ANTDIV_AUX: u32 = 1;

/// Diversité d'antenne (`rtw89_phy_antdiv_init`, phy.c:5766, et
/// `rtw89_phy_antdiv_reg_init`, phy.c:5729) : Linux la met en marche pour
/// une seule chaîne et `rfe % 3 == 2` (`rtw89_mac_setup_phycap_part0`,
/// mac.c:3268), qui choisit aussi `RF_A` pour émettre et recevoir. Suit
/// `rtw89_phy_antdiv_set_ant` (phy.c:8061) : antenne principale par
/// défaut, auxiliaire en secours. Linux place `rtw89_chip_rfe_gpio` entre
/// les deux, qui ne touche pas ces registres.
pub fn antdiv_init<H: Host>(host: &mut H, rfe: u8) {
    if rfe % 3 != 2 {
        return;
    }
    phy_write32_mask(host, R_P0_TRSW, B_P0_ANT_TRAIN_EN, 0);
    phy_write32_mask(host, R_P0_TRSW, B_P0_TX_ANT_SEL, 0);
    phy_write32_mask(host, R_P0_ANT_SW, B_P0_TRSW_TX_EXTEND, 0);
    phy_write32_mask(host, R_P0_ANT_SW, B_P0_HW_ANTSW_DIS_BY_GNT_BT, 0);
    phy_write32_mask(host, R_P0_TRSW, B_P0_BT_FORCE_ANTIDX_EN, 0);
    phy_write32_mask(host, R_RFSW_CTRL_ANT0_BASE, B_RFSW_CTRL_ANT_MAPPING, 0x0100);
    phy_write32_mask(host, R_P0_ANTSEL, B_P0_ANTSEL_BTG_TRX, 1);
    phy_write32_mask(host, R_P0_ANTSEL, B_P0_ANTSEL_HW_CTRL, 0);
    phy_write32_mask(host, R_P0_ANTSEL, B_P0_ANTSEL_SW_2G, 0);
    phy_write32_mask(host, R_P0_ANTSEL, B_P0_ANTSEL_SW_5G, 0);
    // rtw89_phy_antdiv_set_ant, antenna_tx = RF_A.
    phy_write32_mask(host, R_P0_ANTSEL, B_P0_ANTSEL_CGCS_CTRL, ANTDIV_MAIN);
    phy_write32_mask(host, R_P0_ANTSEL, B_P0_ANTSEL_RX_ORI, ANTDIV_MAIN);
    phy_write32_mask(host, R_P0_ANTSEL, B_P0_ANTSEL_RX_ALT, ANTDIV_AUX);
    phy_write32_mask(host, R_P0_ANTSEL, B_P0_ANTSEL_TX_ORI, ANTDIV_MAIN);
}

/// `rtw8851b_bb_ctrl_rx_path` (rtw8851b.c:2062), `RF_A`.
fn bb_ctrl_rx_path<H: Host>(host: &mut H, efuse: &Efuse, subband: Subband) {
    phy_write32_mask(host, R_CHBW_MOD_V1, B_ANT_RX_SEG0, 1);
    phy_write32_mask(host, R_FC0_BW_V1, B_ANT_RX_1RCCA_SEG0, 1);
    phy_write32_mask(host, R_FC0_BW_V1, B_ANT_RX_1RCCA_SEG1, 1);
    phy_write32_mask(host, R_RXHT_MCS_LIMIT, B_RXHT_MCS_LIMIT, 0);
    phy_write32_mask(host, R_RXVHT_MCS_LIMIT, B_RXVHT_MCS_LIMIT, 0);
    phy_write32_mask(host, R_RXHE, B_RXHE_USER_MAX, 4);
    phy_write32_mask(host, R_RXHE, B_RXHE_MAX_NSS, 0);
    phy_write32_mask(host, R_RXHE, B_RXHETB_MAX_NSS, 0);

    set_gain_offset(host, efuse, subband);

    let rst_mask0 = B_P0_TXPW_RSTB_MANON | B_P0_TXPW_RSTB_TSSI;
    phy_write32_mask(host, R_P0_TXPW_RSTB, rst_mask0, 1);
    phy_write32_mask(host, R_P0_TXPW_RSTB, rst_mask0, 3);
}

/// Chemins d'émission et de réception (`rtw8851b_bb_cfg_txrx_path`,
/// rtw8851b.c:2088) : réception sur A, un flux (`rx_nss` = 1). `subband`
/// est celle du canal courant (`rtw89_chan_get(RTW89_CHANCTX_0)`).
pub fn cfg_txrx_path<H: Host>(host: &mut H, efuse: &Efuse, subband: Subband) {
    bb_ctrl_rx_path(host, efuse, subband);
    // rx_nss == 1
    phy_write32_mask(host, R_RXHT_MCS_LIMIT, B_RXHT_MCS_LIMIT, 0);
    phy_write32_mask(host, R_RXVHT_MCS_LIMIT, B_RXVHT_MCS_LIMIT, 0);
    phy_write32_mask(host, R_RXHE, B_RXHE_MAX_NSS, 0);
    phy_write32_mask(host, R_RXHE, B_RXHETB_MAX_NSS, 0);
    phy_write32_mask(host, R_MAC_SEL, B_MAC_SEL_MOD, 0x0);
}
