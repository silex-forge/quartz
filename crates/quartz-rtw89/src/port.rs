// SPDX-License-Identifier: BSD-3-Clause
// Portage de rtw89_mac_port_update et de ses rtw89_mac_port_cfg_* (mac.c)
// pour le port 0 d'une station, sans lien ou associée (INFRA), sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Le port 0 de la MAC, réglé pour une station : sans lien
//! (`RTW89_NET_TYPE_NO_LINK`), sa minuterie (TSF) tourne, il n'émet ni ne
//! suit aucune balise ; associée (`RTW89_NET_TYPE_INFRA`), il filtre sur
//! le BSSID, se synchronise sur les balises du BSS et protège leur TBTT.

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

/// Le type de réseau du port (`enum rtw89_net_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetType {
    /// `RTW89_NET_TYPE_NO_LINK` : station liée à aucun réseau.
    NoLink = 0,
    /// `RTW89_NET_TYPE_INFRA` : station associée à un point d'accès.
    Infra = 2,
}

/// Ce que `rtw89_mac_port_update` lit du rôle et du BSS : type de réseau,
/// intervalle des balises (TU) et période DTIM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// Type de réseau (`rtwvif_link->net_type`).
    pub net_type: NetType,
    /// Intervalle des balises en TU (`bss_conf->beacon_int`) ; 0 vaut
    /// `BCN_INTERVAL` pour le registre.
    pub beacon_int: u16,
    /// Période DTIM (`bss_conf->dtim_period`).
    pub dtim_period: u8,
}

impl Config {
    /// Une station sans lien, comme à la création du rôle.
    pub const NO_LINK: Self = Self {
        net_type: NetType::NoLink,
        beacon_int: 100,
        dtim_period: 0,
    };

    /// Une station associée à un BSS de cet intervalle et de cette
    /// période DTIM.
    #[must_use]
    pub const fn infra(beacon_int: u16, dtim_period: u8) -> Self {
        Self {
            net_type: NetType::Infra,
            beacon_int,
            dtim_period,
        }
    }
}

/// Règle le port 0 pour une station sans lien (`rtw89_mac_port_update`,
/// [`Config::NO_LINK`]).
///
/// # Errors
///
/// [`crate::Error::Absent`] si la carte ne répond plus.
pub fn update<H: Host>(host: &mut H) -> Result<(), Error> {
    configure(host, &Config::NO_LINK)
}

/// Pose `bits` dans `PORT_CFG` si `on`, les efface sinon.
fn port_bits<H: Host>(host: &mut H, bits: u32, on: bool) -> Result<(), Error> {
    if on {
        set32(host, PORT_CFG, bits)
    } else {
        clear32(host, PORT_CFG, bits)
    }
}

/// Règle le port 0 (`rtw89_mac_port_update` et ses
/// `rtw89_mac_port_cfg_*`, mac.c:5110), écriture par écriture dans
/// l'ordre de Linux. Un port déjà en marche est d'abord arrêté, après une
/// balise et une milliseconde d'attente, et sa minuterie remise à zéro.
///
/// # Errors
///
/// [`crate::Error::Absent`] si la carte ne répond plus.
pub fn configure<H: Host>(host: &mut H, config: &Config) -> Result<(), Error> {
    let linked = config.net_type != NetType::NoLink;
    let infra = config.net_type == NetType::Infra;
    // rtw89_mac_port_cfg_func_sw.
    if mac_read32(host, PORT_CFG) & PORT_FUNC_EN != 0 {
        let wait = u32::from(config.beacon_int).saturating_add(1);
        host.pause(wait.saturating_mul(1000));
        clear32(host, PORT_CFG, PORT_FUNC_EN | BRK_SETUP)?;
        set32(host, PORT_CFG, TSFTR_RST)?;
        host.write32(BCN_CNT_TMR, 0);
    }
    // _tx_rpt, _rx_rpt : rapports de balises éteints.
    clear32(host, PORT_CFG, TXBCN_RPT_EN)?;
    clear32(host, PORT_CFG, RXBCN_RPT_EN)?;
    // _net_type.
    mask32(host, PORT_CFG, NET_TYPE, config.net_type as u32)?;
    // _bcn_prct : protection TBTT dès qu'il y a un réseau.
    port_bits(host, TBTT_PROHIB_EN | BRK_SETUP, linked)?;
    // _rx_sw : filtre BSSID ; _rx_sync_by_nettype : synchronisation TSF.
    port_bits(host, RX_BSSID_FIT_EN, infra)?;
    port_bits(host, TSF_UDT_EN, infra)?;
    // _tx_sw_by_nettype : une station n'émet pas de balises.
    clear32(host, PORT_CFG, BCNTX_EN)?;
    // _bcn_intv.
    let interval = match config.beacon_int {
        0 => BCN_INTERVAL,
        tu => u32::from(tu),
    };
    mask32(host, BCN_SPACE, 0xFFFF, interval)?;
    // _hiq_win, _hiq_dtim, _hiq_drop.
    host.write8(HGQ_WINDOW, 0);
    set8(host, MD_TSFT, 0b11);
    mask16(host, DTIM_CTRL, 0xFF00, u16::from(config.dtim_period));
    let drop = mac_read32(host, MBSSID_DROP) & !(1 << 16) & !1;
    host.write32(MBSSID_DROP, drop);
    // Temps de préparation, de garde et zone masquée des balises.
    mask32(host, TBTT_PROHIB, 0xFF, BCN_SETUP_DEF)?;
    mask32(host, TBTT_PROHIB, 0x0FFF_0000, BCN_HOLD_DEF)?;
    mask32(host, BCN_AREA, 0x0FFF_0000, 0)?;
    mask16(host, TBTT_EARLY, 0x0FFF, TBTT_ERLY_DEF);
    mask16(host, TBTT_AGG, 0xFF00, TBTT_AGG_DEF);
    // _bss_color : 0 sans HE ; _mbssid.
    mask32(host, BSS_COLOR, 0x3F, 0)?;
    clear32(host, MBSSID_CTRL, 0x00FF_FFFE)?;
    // rtw89_mac_port_cfg_func_en : la minuterie du port tourne.
    // rtw89_mac_port_tsf_resync_all ne fait rien sans point d'accès.
    set32(host, PORT_CFG, PORT_FUNC_EN)?;
    host.pause(BCN_ERLY_SET_DLY_US);
    mask32(host, BCN_EARLY, 0x0FFF, BCN_ERLY_DEF)?;
    // _bcn_psr_rpt : BSSID non transmis 0.
    mask32(host, BCN_PSR_RPT, 0x07FF, 0)
}
