// SPDX-License-Identifier: BSD-3-Clause
// Portage de rtw89_mac_port_update et de ses rtw89_mac_port_cfg_* (mac.c)
// pour le port 0 d'une station sans lien.
// Copyright(c) 2019-2026 Realtek Corporation
//! Le port 0 de la MAC, réglé pour une station qui n'est encore liée à
//! aucun réseau (`RTW89_NET_TYPE_NO_LINK`) : sa minuterie (TSF) tourne,
//! il n'émet ni ne suit aucune balise.

use crate::io::{clear32, mac_read32, mask16, mask32, set8, set32};
use crate::{Error, Host};

/// `R_AX_PORT_CFG_P0`.
const PORT_CFG: u32 = 0xC400;
/// `B_AX_RXBCN_RPT_EN`.
const RXBCN_RPT_EN: u32 = 1 << 0;
/// `B_AX_TXBCN_RPT_EN`.
const TXBCN_RPT_EN: u32 = 1 << 1;
/// `B_AX_PORT_FUNC_EN`.
const PORT_FUNC_EN: u32 = 1 << 2;
/// `B_AX_TSF_UDT_EN`.
const TSF_UDT_EN: u32 = 1 << 3;
/// `B_AX_RX_BSSID_FIT_EN`.
const RX_BSSID_FIT_EN: u32 = 1 << 4;
/// `B_AX_TSFTR_RST`.
const TSFTR_RST: u32 = 1 << 5;
/// `B_AX_NET_TYPE_MASK` (0 : `RTW89_NET_TYPE_NO_LINK`).
const NET_TYPE: u32 = 0b11 << 10;
/// `B_AX_BCNTX_EN`.
const BCNTX_EN: u32 = 1 << 12;
/// `B_AX_TBTT_PROHIB_EN`.
const TBTT_PROHIB_EN: u32 = 1 << 13;
/// `B_AX_BRK_SETUP`.
const BRK_SETUP: u32 = 1 << 16;
/// `R_AX_TBTT_PROHIB_P0` : `B_AX_TBTT_SETUP_MASK`, `B_AX_TBTT_HOLD_MASK`.
const TBTT_PROHIB: u32 = 0xC404;
/// `R_AX_BCN_AREA_P0`, `B_AX_BCN_MSK_AREA_MASK`.
const BCN_AREA: u32 = 0xC408;
/// `R_AX_BCNERLYINT_CFG_P0`, `B_AX_BCNERLY_MASK`.
const BCN_EARLY: u32 = 0xC40C;
/// `R_AX_TBTTERLYINT_CFG_P0`, `B_AX_TBTTERLY_MASK` (registre de 16 bits).
const TBTT_EARLY: u32 = 0xC40E;
/// `R_AX_TBTT_AGG_P0`, `B_AX_TBTT_AGG_NUM_MASK` (registre de 16 bits).
const TBTT_AGG: u32 = 0xC412;
/// `R_AX_BCN_SPACE_CFG_P0`, `B_AX_BCN_SPACE_MASK`.
const BCN_SPACE: u32 = 0xC414;
/// `R_AX_DTIM_CTRL_P0`, `B_AX_DTIM_NUM_MASK` (registre de 16 bits).
const DTIM_CTRL: u32 = 0xC426;
/// `R_AX_BCN_CNT_TMR_P0`.
const BCN_CNT_TMR: u32 = 0xC434;
/// `R_AX_MBSSID_CTRL`, `B_AX_P0MB_ALL_MASK`.
const MBSSID_CTRL: u32 = 0xC568;
/// `R_AX_P0MB_HGQ_WINDOW_CFG_0`.
const HGQ_WINDOW: u32 = 0xC590;
/// `R_AX_MBSSID_DROP_0`.
const MBSSID_DROP: u32 = 0xC63C;
/// `R_AX_PTCL_BSS_COLOR_0`, `B_AX_BSS_COLOB_AX_PORT_0_MASK`.
const BSS_COLOR: u32 = 0xC6A0;
/// `R_AX_MD_TSFT_STMP_CTL` : `B_AX_UPD_HGQMD | B_AX_UPD_TIMIE`.
const MD_TSFT: u32 = 0xCA08;
/// `R_AX_BCN_PSR_RPT_P0`, `B_AX_BCAID_P0_MASK`.
const BCN_PSR_RPT: u32 = 0xCE84;

/// `BCN_INTERVAL` : l'intervalle des balises, en TU, sans réseau.
const BCN_INTERVAL: u32 = 100;
/// `BCN_SETUP_DEF`.
const BCN_SETUP_DEF: u32 = 2;
/// `BCN_HOLD_DEF`.
const BCN_HOLD_DEF: u32 = 200;
/// `BCN_ERLY_DEF`.
const BCN_ERLY_DEF: u32 = 160;
/// `TBTT_ERLY_DEF`.
const TBTT_ERLY_DEF: u16 = 5;
/// `TBTT_AGG_DEF`.
const TBTT_AGG_DEF: u16 = 1;
/// `BCN_ERLY_SET_DLY`, en microsecondes.
const BCN_ERLY_SET_DLY_US: u32 = 20;

/// Règle le port 0 pour une station sans lien (`rtw89_mac_port_update`).
/// Un port déjà en marche est d'abord arrêté, après une balise et une
/// milliseconde d'attente, et sa minuterie remise à zéro.
///
/// # Errors
///
/// [`crate::Error::Absent`] si la carte ne répond plus.
pub fn update<H: Host>(host: &mut H) -> Result<(), Error> {
    // rtw89_mac_port_cfg_func_sw.
    if mac_read32(host, PORT_CFG) & PORT_FUNC_EN != 0 {
        host.pause((BCN_INTERVAL + 1) * 1000);
        clear32(host, PORT_CFG, PORT_FUNC_EN | BRK_SETUP)?;
        set32(host, PORT_CFG, TSFTR_RST)?;
        host.write32(BCN_CNT_TMR, 0);
    }
    // Rapports de balises, type de réseau, protection TBTT, filtre BSSID,
    // synchronisation et émission de balises : tous éteints sans lien.
    clear32(host, PORT_CFG, TXBCN_RPT_EN | RXBCN_RPT_EN)?;
    mask32(host, PORT_CFG, NET_TYPE, 0)?;
    clear32(
        host,
        PORT_CFG,
        TBTT_PROHIB_EN | BRK_SETUP | RX_BSSID_FIT_EN | TSF_UDT_EN | BCNTX_EN,
    )?;
    mask32(host, BCN_SPACE, 0xFFFF, BCN_INTERVAL)?;
    // rtw89_mac_port_cfg_hiq_win, _hiq_dtim, _hiq_drop.
    host.write8(HGQ_WINDOW, 0);
    set8(host, MD_TSFT, 0b11);
    mask16(host, DTIM_CTRL, 0xFF00, 0);
    let drop = mac_read32(host, MBSSID_DROP) & !(1 << 16) & !1;
    host.write32(MBSSID_DROP, drop);
    // Temps de préparation, de garde et zone masquée des balises.
    mask32(host, TBTT_PROHIB, 0xFF, BCN_SETUP_DEF)?;
    mask32(host, TBTT_PROHIB, 0x0FFF_0000, BCN_HOLD_DEF)?;
    mask32(host, BCN_AREA, 0x0FFF_0000, 0)?;
    mask16(host, TBTT_EARLY, 0x0FFF, TBTT_ERLY_DEF);
    mask16(host, TBTT_AGG, 0xFF00, TBTT_AGG_DEF);
    mask32(host, BSS_COLOR, 0x3F, 0)?;
    clear32(host, MBSSID_CTRL, 0x00FF_FFFE)?;
    // rtw89_mac_port_cfg_func_en : la minuterie du port tourne.
    set32(host, PORT_CFG, PORT_FUNC_EN)?;
    host.pause(BCN_ERLY_SET_DLY_US);
    mask32(host, BCN_EARLY, 0x0FFF, BCN_ERLY_DEF)?;
    mask32(host, BCN_PSR_RPT, 0x07FF, 0)
}
