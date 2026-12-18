// SPDX-License-Identifier: BSD-3-Clause
// Portage de rtw89_mac_init (mac.c:4366) après rtw89_mac_partial_init, de rtw89_pci_ops_mac_post_init_ax (pci.c:3238), de rtw89_mac_set_rx_fltr (mac.c:2678), de rtw89_mac_cfg_ppdu_status_ax (mac.c:6301) et de rtw8851b_btc_init_cfg (rtw8851b.c:2178) suivi de _set_ant(BTC_ANT_WONLY) (coex.c:5936), pour la RTL8851B en PCIe.
// Copyright(c) 2019-2026 Realtek Corporation
//! La MAC mise en service après le téléchargement du micrologiciel.
//!
//! - [`init`] : `sys_init_ax`, `trx_init_ax` (DMAC avec les quotas SCC,
//!   CMAC de la bande 0, masques d'interruptions d'erreur, rapports de
//!   libération), `rtw89_mac_feat_init` (rien pour cette puce), puis
//!   `rtw89_pci_ops_mac_post_init_ax` ;
//! - [`rx_filter`] : le filtre de réception, normal ou « balayage » ;
//! - [`ppdu_status`] : les rapports PPDU (signal reçu) envoyés à l'hôte ;
//! - [`coex_wifi`] : la coexistence Bluetooth réglée, l'antenne donnée au
//!   Wi-Fi.
//!
//! Avant [`init`], le pilote doit avoir fait `rtw89_mac_partial_init`
//! (mise sous tension, files DLFW, micrologiciel) et
//! `rtw8851b_mac_enable_bb_rf`, que ce module ne porte pas.

use crate::io::{
    clear8, clear32, field, mac_read8, mac_read16, mask8, mask32, poll8, poll16, poll32, replace,
    replace16, set8, set32, shifted,
};
use crate::{Error, Host, read32};

// --- Vérification que la MAC tourne (rtw89_mac_check_mac_en_ax, mac.c:62) ---

/// `R_AX_DMAC_FUNC_EN` (mac.c:68).
const R_AX_DMAC_FUNC_EN: u32 = 0x8400;
/// `R_AX_DMAC_CLK_EN` (mac.c:1686).
const R_AX_DMAC_CLK_EN: u32 = 0x8404;
/// `R_AX_CMAC_FUNC_EN` (mac.c:71).
const R_AX_CMAC_FUNC_EN: u32 = 0xC000;
/// `R_AX_CK_EN` (mac.c:1616).
const R_AX_CK_EN: u32 = 0xC004;
/// `B_AX_MAC_FUNC_EN | B_AX_DMAC_FUNC_EN` (mac.c:69).
const DMAC_SEL_EN: u32 = 0x6000_0000;
/// `B_AX_CMAC_EN` (mac.c:72).
const B_AX_CMAC_EN: u32 = 0x4000_0000;
/// `RTW89_R32_EA` (mac.c:79).
const RTW89_R32_EA: u32 = 0xEAEA_EAEA;
/// `RTW89_R32_DEAD` (mac.c:79).
const RTW89_R32_DEAD: u32 = 0xDEAD_BEEF;

/// `rtw89_mac_check_mac_en_ax(RTW89_MAC_0, sel)` (mac.c:62).
fn check_mac_en<H: Host>(host: &mut H, register: u32, bits: u32) -> Result<(), Error> {
    let value = read32(host, register)?;
    if value == RTW89_R32_EA || value == RTW89_R32_DEAD || value & bits != bits {
        return Err(Error::Corrupt);
    }
    Ok(())
}

/// `rtw89_mac_check_mac_en(rtwdev, RTW89_MAC_0, RTW89_DMAC_SEL)`.
fn check_dmac<H: Host>(host: &mut H) -> Result<(), Error> {
    check_mac_en(host, R_AX_DMAC_FUNC_EN, DMAC_SEL_EN)
}

/// `rtw89_mac_check_mac_en(rtwdev, RTW89_MAC_0, RTW89_CMAC_SEL)`.
fn check_cmac<H: Host>(host: &mut H) -> Result<(), Error> {
    check_mac_en(host, R_AX_CMAC_FUNC_EN, B_AX_CMAC_EN)
}

/// Un lire-modifier-écrire de 32 bits, dans l'ordre de Linux.
#[derive(Clone, Copy)]
enum Rmw {
    /// `rtw89_write32_clr(registre, bits)`.
    Clear(u32, u32),
    /// `rtw89_write32_set(registre, bits)`.
    Set(u32, u32),
}

/// Applique `ops` dans l'ordre.
fn apply<H: Host>(host: &mut H, ops: &[Rmw]) -> Result<(), Error> {
    for op in ops {
        match *op {
            Rmw::Clear(register, bits) => clear32(host, register, bits)?,
            Rmw::Set(register, bits) => set32(host, register, bits)?,
        }
    }
    Ok(())
}

// --- sys_init_ax (mac.c:1701) ---

/// `dmac_func_en_ax` (mac.c:1656) : `MAC_FUNC_EN | DMAC_FUNC_EN |
/// MAC_SEC_EN | DISPATCHER_EN | DLE_CPUIO_EN | PKT_IN_EN | DMAC_TBL_EN |
/// PKT_BUF_EN | STA_SCH_EN | TXPKT_CTRL_EN | WD_RLS_EN | MPDU_PROC_EN |
/// DMAC_CRPRT`.
const DMAC_FUNC_EN_VAL: u32 = 0xFB7D_0000;
/// `dmac_func_en_ax` (mac.c:1679) : `MAC_SEC_CLK_EN | DISPATCHER_CLK_EN |
/// DLE_CPUIO_CLK_EN | PKT_IN_CLK_EN | STA_SCH_CLK_EN | TXPKT_CTRL_CLK_EN |
/// WD_RLS_CLK_EN | BBRPT_CLK_EN` (sans `AXIDMA_CLK_EN`, réservé à la
/// RTL8852BT).
const DMAC_CLK_EN_VAL: u32 = 0x0B1F_0000;
/// `cmac_func_en_ax` (mac.c:1618) : `CMAC_EN | CMAC_TXEN | CMAC_RXEN |
/// PHYINTF_EN | CMAC_DMA_EN | PTCLTOP_EN | SCHEDULER_EN | TMAC_EN |
/// RMAC_EN | CMAC_CRPRT`.
const CMAC_FUNC_EN_VAL: u32 = 0xF000_003F;
/// `cmac_func_en_ax` (mac.c:1622) : `CMAC_CKEN | PHYINTF_CKEN |
/// CMAC_DMA_CKEN | PTCLTOP_CKEN | SCHEDULER_CKEN | TMAC_CKEN | RMAC_CKEN`.
const CMAC_CK_EN_VAL: u32 = 0x4000_003F;
/// `R_AX_SPS_DIG_ON_CTRL0` (mac.c:1695).
const R_AX_SPS_DIG_ON_CTRL0: u32 = 0x0200;
/// `B_AX_OCP_L1_MASK` (mac.c:1696).
const B_AX_OCP_L1_MASK: u32 = 0xE000;

/// `sys_init_ax` (mac.c:1701).
fn sys_init<H: Host>(host: &mut H) -> Result<(), Error> {
    // dmac_func_en_ax (mac.c:1656) : écrase aussi DLE_WDE_EN | DLE_PLE_EN,
    // que dle_init remet.
    host.write32(R_AX_DMAC_FUNC_EN, DMAC_FUNC_EN_VAL);
    host.write32(R_AX_DMAC_CLK_EN, DMAC_CLK_EN_VAL);
    // cmac_func_en_ax(0, true) (mac.c:1610) : horloges puis fonctions.
    set32(host, R_AX_CK_EN, CMAC_CK_EN_VAL)?;
    set32(host, R_AX_CMAC_FUNC_EN, CMAC_FUNC_EN_VAL)?;
    // chip_func_en_ax (mac.c:1690), cas 885xb.
    set32(host, R_AX_SPS_DIG_ON_CTRL0, B_AX_OCP_L1_MASK)
}

// --- rtw89_mac_dle_init(RTW89_QTA_SCC) (mac.c:2274) ---

/// `B_AX_DLE_WDE_EN | B_AX_DLE_PLE_EN` (mac.c:2073).
const DLE_EN: u32 = 0x0480_0000;
/// `B_AX_DLE_WDE_CLK_EN | B_AX_DLE_PLE_CLK_EN | B_AX_AXIDMA_CLK_EN`
/// (mac.c:2079, RTL8851B).
const DLE_CLK_EN: u32 = 0x0480_0200;
/// `R_AX_WDE_PKTBUF_CFG` (mac.c:2098).
const R_AX_WDE_PKTBUF_CFG: u32 = 0x8C08;
/// `R_AX_PLE_PKTBUF_CFG` (mac.c:2122).
const R_AX_PLE_PKTBUF_CFG: u32 = 0x9008;
/// `B_AX_WDE_PAGE_SEL_MASK`, et `B_AX_PLE_PAGE_SEL_MASK` (mac.c:2104).
const B_AX_PAGE_SEL_MASK: u32 = 0x3;
/// `B_AX_WDE_START_BOUND_MASK`, et celui de PLE (mac.c:2117).
const B_AX_START_BOUND_MASK: u32 = 0x3F00;
/// `B_AX_WDE_FREE_PAGE_NUM_MASK`, et celui de PLE (mac.c:2118).
const B_AX_FREE_PAGE_NUM_MASK: u32 = 0x1FFF_0000;
/// `S_AX_WDE_PAGE_SEL_64` (mac.c:2104).
const S_AX_WDE_PAGE_SEL_64: u32 = 0x0;
/// `S_AX_PLE_PAGE_SEL_128` (mac.c:2133).
const S_AX_PLE_PAGE_SEL_128: u32 = 0x1;
/// `wde_size6` (mac.c:1735) : pages de 64 octets, 512 liées, 0 non liées.
const WDE_PGE_SIZE: u32 = 64;
const WDE_LNK_PGE_NUM: u32 = 512;
const WDE_UNLNK_PGE_NUM: u32 = 0;
/// `ple_size6` (mac.c:1768) : pages de 128 octets, 496 liées, 16 non liées.
const PLE_PGE_SIZE: u32 = 128;
const PLE_LNK_PGE_NUM: u32 = 496;
const PLE_UNLNK_PGE_NUM: u32 = 16;
/// `DLE_BOUND_UNIT` (mac.h:597).
const DLE_BOUND_UNIT: u32 = 0x2000;
/// Début de PLE : `(512 + 0) × 64 / 8192` = 4 (mac.c:2124).
const PLE_START_BOUND: u32 = 0x4;
/// `chip->fifo_size − chip->dle_scc_rsvd_size` (rtw8851b.c:2596, 2598) :
/// ce que doivent occuper WDE et PLE en SCC (`dle_expected_used_size`,
/// mac.c:2058).
const DLE_EXPECTED_SIZE: u32 = 0x18000;

// La vérification de rtw89_mac_dle_init (mac.c:2304), faite à la
// compilation : les tables sont constantes.
const _: () = assert!(
    WDE_PGE_SIZE * (WDE_LNK_PGE_NUM + WDE_UNLNK_PGE_NUM)
        + PLE_PGE_SIZE * (PLE_LNK_PGE_NUM + PLE_UNLNK_PGE_NUM)
        == DLE_EXPECTED_SIZE
);
const _: () = assert!(
    WDE_PGE_SIZE * (WDE_LNK_PGE_NUM + WDE_UNLNK_PGE_NUM) / DLE_BOUND_UNIT == PLE_START_BOUND
);

/// `B_AX_WDE_MIN_SIZE_MASK` et `B_AX_PLE_MIN_SIZE_MASK` (mac.c:2169).
const B_AX_MIN_SIZE_MASK: u32 = 0x0FFF;
/// `B_AX_WDE_MAX_SIZE_MASK` et `B_AX_PLE_MAX_SIZE_MASK` (mac.c:2170).
const B_AX_MAX_SIZE_MASK: u32 = 0x0FFF_0000;

/// `SET_QUOTA_VAL` (mac.c:2170) : minimum et maximum d'une file.
const fn quota(min: u32, max: u32) -> u32 {
    shifted(min, B_AX_MIN_SIZE_MASK) | shifted(max, B_AX_MAX_SIZE_MASK)
}

/// Quotas WDE du mode SCC (`wde_qt6`, mac.c:1802, en minimum et en
/// maximum), écrits par `wde_quota_cfg_ax` (mac.c:2178) : hif, wcpu,
/// pkt_in, cpu_io.
pub const WDE_QUOTAS_SCC: [(u32, u32); 4] = [
    (0x8C40, quota(448, 448)), // R_AX_WDE_QTA0_CFG
    (0x8C44, quota(48, 48)),   // R_AX_WDE_QTA1_CFG
    (0x8C4C, quota(0, 0)),     // R_AX_WDE_QTA3_CFG
    (0x8C50, quota(16, 16)),   // R_AX_WDE_QTA4_CFG
];

/// Quotas PLE du mode SCC (minimum `ple_qt18`, mac.c:1845 ; maximum
/// `ple_qt58`, mac.c:1869), écrits par `ple_quota_cfg_ax` (mac.c:2193).
pub const PLE_QUOTAS_SCC: [(u32, u32); 11] = [
    (0x9040, quota(147, 147)), // R_AX_PLE_QTA0_CFG, cma0_tx
    (0x9044, quota(0, 0)),     // R_AX_PLE_QTA1_CFG, cma1_tx
    (0x9048, quota(16, 16)),   // R_AX_PLE_QTA2_CFG, c2h
    (0x904C, quota(20, 20)),   // R_AX_PLE_QTA3_CFG, h2c
    (0x9050, quota(17, 157)),  // R_AX_PLE_QTA4_CFG, wcpu
    (0x9054, quota(13, 13)),   // R_AX_PLE_QTA5_CFG, mpdu_proc
    (0x9058, quota(89, 229)),  // R_AX_PLE_QTA6_CFG, cma0_dma
    (0x905C, quota(0, 0)),     // R_AX_PLE_QTA7_CFG, cma1_dma
    (0x9060, quota(32, 172)),  // R_AX_PLE_QTA8_CFG, bb_rpt
    (0x9064, quota(14, 14)),   // R_AX_PLE_QTA9_CFG, wd_rel
    (0x9068, quota(8, 24)),    // R_AX_PLE_QTA10_CFG, cpu_io
];

/// `R_AX_WDE_INI_STATUS` (mac.c:2155).
const R_AX_WDE_INI_STATUS: u32 = 0x8D00;
/// `R_AX_PLE_INI_STATUS` (mac.c:2158).
const R_AX_PLE_INI_STATUS: u32 = 0x9100;
/// `WDE_MGN_INI_RDY` et `PLE_MGN_INI_RDY` (mac.c:2156).
const MGN_INI_RDY: u32 = 0x3;
/// `chk_dle_rdy_ax` (mac.c:2162) : 1 µs entre deux lectures, 2 ms en tout.
const DLE_RDY_TRIES: u32 = 2000;

/// `rtw89_mac_dle_init(RTW89_QTA_SCC, RTW89_QTA_INVALID)` (mac.c:2274).
fn dle_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_dmac(host)?;
    // dle_func_en_ax(false) (mac.c:2069), dle_clk_en_ax(true) (mac.c:2079).
    clear32(host, R_AX_DMAC_FUNC_EN, DLE_EN)?;
    set32(host, R_AX_DMAC_CLK_EN, DLE_CLK_EN)?;
    // dle_mix_cfg_ax (mac.c:2092).
    let wde = read32(host, R_AX_WDE_PKTBUF_CFG)?;
    let wde = replace(wde, B_AX_PAGE_SEL_MASK, S_AX_WDE_PAGE_SEL_64);
    let wde = replace(wde, B_AX_START_BOUND_MASK, 0);
    let wde = replace(wde, B_AX_FREE_PAGE_NUM_MASK, WDE_LNK_PGE_NUM);
    host.write32(R_AX_WDE_PKTBUF_CFG, wde);
    let ple = read32(host, R_AX_PLE_PKTBUF_CFG)?;
    let ple = replace(ple, B_AX_PAGE_SEL_MASK, S_AX_PLE_PAGE_SEL_128);
    let ple = replace(ple, B_AX_START_BOUND_MASK, PLE_START_BOUND);
    let ple = replace(ple, B_AX_FREE_PAGE_NUM_MASK, PLE_LNK_PGE_NUM);
    host.write32(R_AX_PLE_PKTBUF_CFG, ple);
    // dle_quota_cfg (mac.c:2264).
    for (register, value) in WDE_QUOTAS_SCC.into_iter().chain(PLE_QUOTAS_SCC) {
        host.write32(register, value);
    }
    // dle_func_en_ax(true), puis chk_dle_rdy_ax WDE et PLE (mac.c:2149).
    set32(host, R_AX_DMAC_FUNC_EN, DLE_EN)?;
    poll32(
        host,
        R_AX_WDE_INI_STATUS,
        MGN_INI_RDY,
        MGN_INI_RDY,
        DLE_RDY_TRIES,
        1,
    )?;
    poll32(
        host,
        R_AX_PLE_INI_STATUS,
        MGN_INI_RDY,
        MGN_INI_RDY,
        DLE_RDY_TRIES,
        1,
    )
}

// --- rtw89_mac_hfc_init(reset, en, h2c_en) (mac.c:1194) ---

/// `R_AX_HCI_FC_CTRL` (rtw8851b.c:181).
const R_AX_HCI_FC_CTRL: u32 = 0x8A00;
/// `R_AX_CH_PAGE_CTRL` (rtw8851b.c:182).
const R_AX_CH_PAGE_CTRL: u32 = 0x8A04;
/// `R_AX_PUB_PAGE_CTRL1` (rtw8851b.c:186).
const R_AX_PUB_PAGE_CTRL1: u32 = 0x8A90;
/// `R_AX_PUB_PAGE_CTRL2` (rtw8851b.c:187).
const R_AX_PUB_PAGE_CTRL2: u32 = 0x8A94;
/// `R_AX_PUB_PAGE_INFO1` (rtw8851b.c:188).
const R_AX_PUB_PAGE_INFO1: u32 = 0x8A98;
/// `R_AX_PUB_PAGE_INFO2` (rtw8851b.c:189).
const R_AX_PUB_PAGE_INFO2: u32 = 0x8A9C;
/// `R_AX_WP_PAGE_CTRL1` (rtw8851b.c:190).
const R_AX_WP_PAGE_CTRL1: u32 = 0x8AA0;
/// `R_AX_WP_PAGE_CTRL2` (rtw8851b.c:191).
const R_AX_WP_PAGE_CTRL2: u32 = 0x8AA4;
/// `B_AX_HCI_FC_EN` (mac.c:1187).
const B_AX_HCI_FC_EN: u32 = 0x1;
/// `B_AX_HCI_FC_CH12_EN` (mac.c:1188).
const B_AX_HCI_FC_CH12_EN: u32 = 0x8;
/// `B_AX_HCI_FC_MODE_MASK` (mac.c:1166).
const B_AX_HCI_FC_MODE_MASK: u32 = 0x6;
/// `B_AX_HCI_FC_WD_FULL_COND_MASK` (mac.c:1168).
const B_AX_HCI_FC_WD_FULL_COND_MASK: u32 = 0x30;
/// `B_AX_HCI_FC_CH12_FULL_COND_MASK` (mac.c:1170).
const B_AX_HCI_FC_CH12_FULL_COND_MASK: u32 = 0x0C00;
/// `B_AX_HCI_FC_WP_CH07_FULL_COND_MASK` (mac.c:1172).
const B_AX_HCI_FC_WP_CH07_FULL_COND_MASK: u32 = 0x00C0;
/// `B_AX_HCI_FC_WP_CH811_FULL_COND_MASK` (mac.c:1174).
const B_AX_HCI_FC_WP_CH811_FULL_COND_MASK: u32 = 0x0300;
/// `B_AX_PREC_PAGE_CH011_MASK` (mac.c:1152).
const B_AX_PREC_PAGE_CH011_MASK: u32 = 0x01FF;
/// `B_AX_PREC_PAGE_CH12_MASK` (mac.c:1153).
const B_AX_PREC_PAGE_CH12_MASK: u32 = 0x01FF_0000;
/// `B_AX_PREC_PAGE_WP_CH07_MASK` (mac.c:1159).
const B_AX_PREC_PAGE_WP_CH07_MASK: u32 = 0x01FF;
/// `B_AX_PREC_PAGE_WP_CH811_MASK` (mac.c:1161).
const B_AX_PREC_PAGE_WP_CH811_MASK: u32 = 0x01FF_0000;
/// `B_AX_PUBPG_ALL_MASK` (mac.c:1156).
const B_AX_PUBPG_ALL_MASK: u32 = 0x1FFF;
/// `B_AX_PUBPG_G0_MASK` (mac.c:1042).
const B_AX_PUBPG_G0_MASK: u32 = 0x1FFF;
/// `B_AX_PUBPG_G1_MASK` (mac.c:1043).
const B_AX_PUBPG_G1_MASK: u32 = 0x1FFF_0000;
/// `B_AX_MIN_PG_MASK` (mac.c:990).
const B_AX_MIN_PG_MASK: u32 = 0x1FFF;
/// `B_AX_MAX_PG_MASK` (mac.c:991).
const B_AX_MAX_PG_MASK: u32 = 0x1FFF_0000;
/// `B_AX_G0_USE_PG_MASK` (mac.c:1062).
const B_AX_G0_USE_PG_MASK: u32 = 0x1FFF;
/// `B_AX_G1_USE_PG_MASK` (mac.c:1063).
const B_AX_G1_USE_PG_MASK: u32 = 0x1FFF_0000;
/// `B_AX_PUB_AVAL_PG_MASK` (mac.c:1069).
const B_AX_PUB_AVAL_PG_MASK: u32 = 0x1FFF;

/// `rtw8851b_hfc_pubcfg_pcie` (rtw8851b.c:38) : groupe 0, groupe 1,
/// maximum public, seuil WP.
const PUB_GRP0: u32 = 448;
const PUB_GRP1: u32 = 0;
const PUB_MAX: u32 = 448;
const PUB_WP_THRD: u32 = 0;
/// `hfc_preccfg_pcie` (mac.c:1717) : ch011_prec, h2c_prec, wp_ch07_prec,
/// wp_ch811_prec, ch011_full_cond, h2c_full_cond, wp_ch07_full_cond,
/// wp_ch811_full_cond.
const PREC_CH011: u32 = 2;
const PREC_H2C: u32 = 40;
const PREC_WP_CH07: u32 = 0;
const PREC_WP_CH811: u32 = 0;
const CH011_FULL_COND: u32 = 1;
const H2C_FULL_COND: u32 = 0;
const WP_CH07_FULL_COND: u32 = 0;
const WP_CH811_FULL_COND: u32 = 0;
/// `RTW89_HCIFC_POH` (core.h:5988), mode de `rtw8851b_hfc_param_ini_pcie`.
const HCIFC_POH: u32 = 0;

/// Pages d'un canal DMA (`hfc_ch_ctrl`, mac.c:972), groupe 0.
const fn ch_page(min: u32, max: u32) -> u32 {
    shifted(min, B_AX_MIN_PG_MASK) | shifted(max, B_AX_MAX_PG_MASK)
}

/// `rtw8851b_hfc_chcfg_pcie` (rtw8851b.c:23), sans les canaux de
/// `dma_ch_mask` (ACH4-7, B1MG, B1HI ; rtw8851b.c:2728) : registre
/// `R_AX_ACH0_PAGE_CTRL + ch × 4` et valeur.
const HFC_CHANNELS: [(u32, u32); 6] = [
    (0x8A10, ch_page(5, 343)), // ACH0
    (0x8A14, ch_page(5, 343)), // ACH1
    (0x8A18, ch_page(5, 343)), // ACH2
    (0x8A1C, ch_page(5, 343)), // ACH3
    (0x8A30, ch_page(4, 344)), // B0MGQ
    (0x8A34, ch_page(4, 344)), // B0HIQ
];

// hfc_ch_cfg_chk (mac.c:926) et hfc_pub_cfg_chk (mac.c:961), faits à la
// compilation : min ≥ ch011_prec (ou nul), max ≤ pub_max, groupes 0 + 1 =
// maximum public.
const _: () = assert!(5 >= PREC_CH011 && 4 >= PREC_CH011 && 344 <= PUB_MAX);
const _: () = assert!(PUB_GRP0 + PUB_GRP1 == PUB_MAX);

/// `hfc_func_en_ax(en, h2c_en)` (mac.c:1178).
fn hfc_func_en<H: Host>(host: &mut H, en: bool, h2c_en: bool) -> Result<(), Error> {
    let value = read32(host, R_AX_HCI_FC_CTRL)?;
    let value = if en {
        value | B_AX_HCI_FC_EN
    } else {
        value & !B_AX_HCI_FC_EN
    };
    let value = if h2c_en {
        value | B_AX_HCI_FC_CH12_EN
    } else {
        value & !B_AX_HCI_FC_CH12_EN
    };
    host.write32(R_AX_HCI_FC_CTRL, value);
    Ok(())
}

/// `rtw89_mac_hfc_init(rtwdev, true, true, true)` (mac.c:1194), en mode
/// SCC.
fn hfc_init<H: Host>(host: &mut H) -> Result<(), Error> {
    // hfc_reset_param (mac.c:895) : les tables ci-dessus.
    check_dmac(host)?;
    hfc_func_en(host, false, false)?;
    // hfc_ch_ctrl (mac.c:972) pour ACH0 à B1HI, hors dma_ch_mask.
    for (register, value) in HFC_CHANNELS {
        check_dmac(host)?;
        host.write32(register, value);
    }
    // hfc_pub_ctrl (mac.c:1027).
    check_dmac(host)?;
    host.write32(
        R_AX_PUB_PAGE_CTRL1,
        shifted(PUB_GRP0, B_AX_PUBPG_G0_MASK) | shifted(PUB_GRP1, B_AX_PUBPG_G1_MASK),
    );
    host.write32(R_AX_WP_PAGE_CTRL2, PUB_WP_THRD);
    // hfc_mix_cfg_ax (mac.c:1143).
    host.write32(
        R_AX_CH_PAGE_CTRL,
        shifted(PREC_CH011, B_AX_PREC_PAGE_CH011_MASK)
            | shifted(PREC_H2C, B_AX_PREC_PAGE_CH12_MASK),
    );
    host.write32(R_AX_PUB_PAGE_CTRL2, shifted(PUB_MAX, B_AX_PUBPG_ALL_MASK));
    host.write32(
        R_AX_WP_PAGE_CTRL1,
        shifted(PREC_WP_CH07, B_AX_PREC_PAGE_WP_CH07_MASK)
            | shifted(PREC_WP_CH811, B_AX_PREC_PAGE_WP_CH811_MASK),
    );
    let control = read32(host, R_AX_HCI_FC_CTRL)?;
    let control = replace(control, B_AX_HCI_FC_MODE_MASK, HCIFC_POH);
    let control = replace(control, B_AX_HCI_FC_WD_FULL_COND_MASK, CH011_FULL_COND);
    let control = replace(control, B_AX_HCI_FC_CH12_FULL_COND_MASK, H2C_FULL_COND);
    let control = replace(
        control,
        B_AX_HCI_FC_WP_CH07_FULL_COND_MASK,
        WP_CH07_FULL_COND,
    );
    let control = replace(
        control,
        B_AX_HCI_FC_WP_CH811_FULL_COND_MASK,
        WP_CH811_FULL_COND,
    );
    host.write32(R_AX_HCI_FC_CTRL, control);
    // en || h2c_en : contrôle de flux en marche, puis udelay(10).
    hfc_func_en(host, true, true)?;
    host.pause(10);
    // hfc_upd_ch_info (mac.c:1000) ne fait que lire l'état des canaux pour
    // les statistiques de Linux ; seule sa vérification est gardée.
    for _ in HFC_CHANNELS {
        check_dmac(host)?;
    }
    // hfc_upd_mix_info (mac.c:1108) : hfc_get_mix_info_ax (mac.c:1053) puis
    // hfc_pub_info_chk (mac.c:945), fatal si le contrôle de flux tourne.
    check_dmac(host)?;
    let info1 = read32(host, R_AX_PUB_PAGE_INFO1)?;
    let info2 = read32(host, R_AX_PUB_PAGE_INFO2)?;
    let enabled = read32(host, R_AX_HCI_FC_CTRL)? & B_AX_HCI_FC_EN != 0;
    let pub_max = read32(host, R_AX_PUB_PAGE_CTRL2)? & B_AX_PUBPG_ALL_MASK;
    let g0_used = field(info1, B_AX_G0_USE_PG_MASK);
    let g1_used = field(info1, B_AX_G1_USE_PG_MASK);
    let pub_aval = field(info2, B_AX_PUB_AVAL_PG_MASK);
    let total = g0_used
        .checked_add(g1_used)
        .and_then(|sum| sum.checked_add(pub_aval));
    if enabled && total != Some(pub_max) {
        return Err(Error::Corrupt);
    }
    Ok(())
}

// --- sta_sch_init_ax (mac.c:2425) ---

/// `R_AX_SS_CTRL` (mac.c:2435).
const R_AX_SS_CTRL: u32 = 0x9E10;
/// `B_AX_SS_EN` (mac.c:2436).
const B_AX_SS_EN: u8 = 0x1;
/// `B_AX_SS_INIT_DONE_1` (mac.c:2439).
const B_AX_SS_INIT_DONE_1: u32 = 0x8000_0000;
/// `B_AX_SS_WARM_INIT_FLG` (mac.c:2448).
const B_AX_SS_WARM_INIT_FLG: u32 = 0x2000_0000;
/// `B_AX_SS_NONEMPTY_SS2FINFO_EN` (mac.c:2449).
const B_AX_SS_NONEMPTY_SS2FINFO_EN: u32 = 0x1000_0000;
/// `TRXCFG_WAIT_CNT` (mac.h:599) : 2 000 lectures à 1 µs, 2 ms en tout.
const TRXCFG_WAIT_CNT: u32 = 2000;

/// `sta_sch_init_ax` (mac.c:2425).
fn sta_sch_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_dmac(host)?;
    let value = mac_read8(host, R_AX_SS_CTRL);
    host.write8(R_AX_SS_CTRL, value | B_AX_SS_EN);
    poll32(
        host,
        R_AX_SS_CTRL,
        B_AX_SS_INIT_DONE_1,
        B_AX_SS_INIT_DONE_1,
        TRXCFG_WAIT_CNT,
        1,
    )?;
    set32(host, R_AX_SS_CTRL, B_AX_SS_WARM_INIT_FLG)?;
    clear32(host, R_AX_SS_CTRL, B_AX_SS_NONEMPTY_SS2FINFO_EN)
    // _patch_ss2f_path (mac.c:2414) : rien pour 885xb.
}

// --- mpdu_proc_init_ax (mac.c:2458) ---

/// `R_AX_ACTION_FWD0` (mac.c:2468).
const R_AX_ACTION_FWD0: u32 = 0x9C04;
/// `TRXCFG_MPDU_PROC_ACT_FRWD` (reg.h:1825).
const TRXCFG_MPDU_PROC_ACT_FRWD: u32 = 0x02A9_5A95;
/// `R_AX_TF_FWD` (mac.c:2469).
const R_AX_TF_FWD: u32 = 0x9C14;
/// `TRXCFG_MPDU_PROC_TF_FRWD` (reg.h:1830).
const TRXCFG_MPDU_PROC_TF_FRWD: u32 = 0x0000_AA55;
/// `R_AX_MPDU_PROC` (mac.c:2470).
const R_AX_MPDU_PROC: u32 = 0x9C00;
/// `B_AX_APPEND_FCS | B_AX_A_ICV_ERR` (mac.c:2471).
const MPDU_PROC_BITS: u32 = 0x3;
/// `R_AX_CUT_AMSDU_CTRL` (mac.c:2472).
const R_AX_CUT_AMSDU_CTRL: u32 = 0x9C40;
/// `TRXCFG_MPDU_PROC_CUT_CTRL` (reg.h:1838).
const TRXCFG_MPDU_PROC_CUT_CTRL: u32 = 0x010E_05F0;

/// `mpdu_proc_init_ax` (mac.c:2458) : chaque trame reçue garde son FCS.
fn mpdu_proc_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_dmac(host)?;
    host.write32(R_AX_ACTION_FWD0, TRXCFG_MPDU_PROC_ACT_FRWD);
    host.write32(R_AX_TF_FWD, TRXCFG_MPDU_PROC_TF_FRWD);
    set32(host, R_AX_MPDU_PROC, MPDU_PROC_BITS)?;
    host.write32(R_AX_CUT_AMSDU_CTRL, TRXCFG_MPDU_PROC_CUT_CTRL);
    Ok(())
}

// --- sec_eng_init_ax (mac.c:2479) ---

/// `R_AX_SEC_ENG_CTRL` (mac.c:2491).
const R_AX_SEC_ENG_CTRL: u32 = 0x9D00;
/// `B_AX_CLK_EN_CGCMP | B_AX_CLK_EN_WAPI | B_AX_CLK_EN_WEP_TKIP |
/// B_AX_SEC_TX_ENC | B_AX_SEC_RX_DEC | B_AX_MC_DEC | B_AX_BC_DEC`
/// (mac.c:2493-2496).
const SEC_ENG_BITS: u32 = 0x070F;
/// `B_AX_TX_PARTIAL_MODE` (mac.c:2502), effacé pour la RTL8851B.
const B_AX_TX_PARTIAL_MODE: u32 = 0x0800;
/// `R_AX_SEC_MPDU_PROC` (mac.c:2506).
const R_AX_SEC_MPDU_PROC: u32 = 0x9D04;
/// `B_AX_APPEND_ICV | B_AX_APPEND_MIC` (mac.c:2507).
const SEC_MPDU_BITS: u32 = 0x3;

/// `sec_eng_init_ax` (mac.c:2479).
fn sec_eng_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_dmac(host)?;
    let value = read32(host, R_AX_SEC_ENG_CTRL)?;
    host.write32(
        R_AX_SEC_ENG_CTRL,
        (value | SEC_ENG_BITS) & !B_AX_TX_PARTIAL_MODE,
    );
    let value = read32(host, R_AX_SEC_MPDU_PROC)?;
    host.write32(R_AX_SEC_MPDU_PROC, value | SEC_MPDU_BITS);
    Ok(())
}

/// `dmac_init_ax(rtwdev, 0)` (mac.c:2521). Le préchargement
/// (`rtw89_mac_preload_init`, mac.c:2375) ne fait rien pour 885xb.
fn dmac_init<H: Host>(host: &mut H) -> Result<(), Error> {
    dle_init(host)?;
    hfc_init(host)?;
    sta_sch_init(host)?;
    mpdu_proc_init(host)?;
    sec_eng_init(host)
}

// --- cmac_init_ax(rtwdev, 0) (mac.c:3093) ---

/// `R_AX_PREBKF_CFG_1` (mac.c:2603).
const R_AX_PREBKF_CFG_1: u32 = 0xC33C;
/// `B_AX_SIFS_MACTXEN_T1_MASK` (mac.c:2608).
const B_AX_SIFS_MACTXEN_T1_MASK: u32 = 0x7F;
/// `SIFS_MACTXEN_T1` (mac.c:2609).
const SIFS_MACTXEN_T1: u32 = 0x47;
/// `R_AX_SCH_EXT_CTRL` (mac.c:2612).
const R_AX_SCH_EXT_CTRL: u32 = 0xC3FC;
/// `B_AX_PORT_RST_TSF_ADV` (mac.c:2613).
const B_AX_PORT_RST_TSF_ADV: u32 = 0x2;
/// `R_AX_CCA_CFG_0` (mac.c:2616).
const R_AX_CCA_CFG_0: u32 = 0xC340;
/// `B_AX_BTCCA_EN` (mac.c:2617).
const B_AX_BTCCA_EN: u32 = 0x20;
/// `R_AX_PREBKF_CFG_0` (mac.c:2619).
const R_AX_PREBKF_CFG_0: u32 = 0xC338;
/// `B_AX_PREBKF_TIME_MASK` (mac.c:2627).
const B_AX_PREBKF_TIME_MASK: u32 = 0x1F;
/// `SCH_PREBKF_24US` (mac.c:2628).
const SCH_PREBKF_24US: u32 = 0x18;

/// `scheduler_init_ax` (mac.c:2591).
fn scheduler_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    mask32(
        host,
        R_AX_PREBKF_CFG_1,
        B_AX_SIFS_MACTXEN_T1_MASK,
        SIFS_MACTXEN_T1,
    )?;
    set32(host, R_AX_SCH_EXT_CTRL, B_AX_PORT_RST_TSF_ADV)?;
    clear32(host, R_AX_CCA_CFG_0, B_AX_BTCCA_EN)?;
    mask32(
        host,
        R_AX_PREBKF_CFG_0,
        B_AX_PREBKF_TIME_MASK,
        SCH_PREBKF_24US,
    )
}

/// `R_AX_ADDR_CAM_CTRL` (mac.c:2574).
const R_AX_ADDR_CAM_CTRL: u32 = 0xCE34;
/// `B_AX_ADDR_CAM_RANGE_MASK` (mac.c:2577).
const B_AX_ADDR_CAM_RANGE_MASK: u32 = 0x00FF_0000;
/// `B_AX_ADDR_CAM_CLR` (mac.c:2578).
const B_AX_ADDR_CAM_CLR: u32 = 0x0100;
/// `B_AX_ADDR_CAM_EN` (mac.c:2578).
const B_AX_ADDR_CAM_EN: u32 = 0x1;

/// `addr_cam_init_ax` (mac.c:2564) : attente de `CLR`, 2 ms au plus.
fn addr_cam_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    let value = read32(host, R_AX_ADDR_CAM_CTRL)?;
    host.write32(
        R_AX_ADDR_CAM_CTRL,
        value | shifted(0x7F, B_AX_ADDR_CAM_RANGE_MASK) | B_AX_ADDR_CAM_CLR | B_AX_ADDR_CAM_EN,
    );
    // read_poll_timeout(rtw89_read16, …, 1, TRXCFG_WAIT_CNT) (mac.c:2581).
    poll16(host, R_AX_ADDR_CAM_CTRL, 0x0100, 0, TRXCFG_WAIT_CNT, 1)
}

/// `R_AX_MGNT_FLTR` (mac.c:2661).
const R_AX_MGNT_FLTR: u32 = 0xCE28;
/// `R_AX_CTRL_FLTR` (mac.c:2664).
const R_AX_CTRL_FLTR: u32 = 0xCE24;
/// `R_AX_DATA_FLTR` (mac.c:2667).
const R_AX_DATA_FLTR: u32 = 0xCE2C;
/// `RX_FLTR_FRAME_TO_HOST` (mac.c:2648) : chaque sous-type à l'hôte.
const RX_FLTR_FRAME_TO_HOST: u32 = 0x5555_5555;
/// `R_AX_RX_FLTR_OPT` (mac.c:2713, `mac->rx_fltr`, mac.c:7464).
const R_AX_RX_FLTR_OPT: u32 = 0xCE20;
/// `R_AX_PLCP_HDR_FLTR` (mac.c:2715).
const R_AX_PLCP_HDR_FLTR: u32 = 0xCE04;
/// `B_AX_CCK_CRC_CHK | B_AX_CCK_SIG_CHK | B_AX_LSIG_PARITY_CHK_EN |
/// B_AX_SIGA_CRC_CHK | B_AX_VHT_SU_SIGB_CRC_CHK | B_AX_VHT_MU_SIGB_CRC_CHK |
/// B_AX_HE_SIGB_CRC_CHK` (mac.c:2708).
const PLCP_FLTR: u16 = 0x7F;
/// `B_AX_VHT_SU_SIGB_CRC_CHK` (mac.c:2976).
const B_AX_VHT_SU_SIGB_CRC_CHK: u8 = 0x10;

/// `DEFAULT_AX_RX_FLTR` (reg.h:3348, `mac->default_rx_fltr`, mac.c:7465) :
/// `A1_MATCH | BC | MC | UC_CAM_MATCH | BC_CAM_MATCH | PWR_MGNT | FTM_REQ |
/// UID_FILTER = 3 | BCN_CHK_EN`.
pub const DEFAULT_AX_RX_FLTR: u32 = 0x0300_44BE;
/// `B_AX_A_A1_MATCH` (reg.h:3346).
const B_AX_A_A1_MATCH: u32 = 0x2;
/// `B_AX_A_BC` (reg.h:3345).
const B_AX_A_BC: u32 = 0x4;
/// `B_AX_A_BCN_CHK_EN` (reg.h:3340).
const B_AX_A_BCN_CHK_EN: u32 = 0x80;
/// Le filtre du balayage (`rtw89_hw_scan_start`, fw.c:10982) : sans
/// `BCN_CHK_EN`, `BC` ni `A1_MATCH`, balises et réponses de sonde de tout
/// BSSID montent à l'hôte.
pub const SCAN_AX_RX_FLTR: u32 =
    DEFAULT_AX_RX_FLTR & !(B_AX_A_BCN_CHK_EN | B_AX_A_BC | B_AX_A_A1_MATCH);
/// `B_AX_RX_MPDU_MAX_LEN_MASK` (mac.c:2962).
pub const B_AX_RX_MPDU_MAX_LEN_MASK: u32 = 0x003F_0000;
/// `B_AX_RX_FLTR_CFG_MASK` (reg.h:3353) : tout sauf `MPDU_MAX_LEN`.
const B_AX_RX_FLTR_CFG_MASK: u32 = !B_AX_RX_MPDU_MAX_LEN_MASK;

/// `rx_fltr_init_ax` (mac.c:2692), avec `rtwdev->hal.rx_fltr` à sa valeur
/// d'ouverture (core.c:7021).
fn rx_fltr_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    // rtw89_mac_typ_fltr_opt_ax (mac.c:2636), MGNT, CTRL puis DATA.
    host.write32(R_AX_MGNT_FLTR, RX_FLTR_FRAME_TO_HOST);
    host.write32(R_AX_CTRL_FLTR, RX_FLTR_FRAME_TO_HOST);
    host.write32(R_AX_DATA_FLTR, RX_FLTR_FRAME_TO_HOST);
    // Le registre entier : MPDU_MAX_LEN y est mis par rmac_init_ax.
    host.write32(R_AX_RX_FLTR_OPT, DEFAULT_AX_RX_FLTR);
    host.write16(R_AX_PLCP_HDR_FLTR, PLCP_FLTR);
    Ok(())
}

/// `R_AX_CCA_CONTROL` (mac.c:2769).
const R_AX_CCA_CONTROL: u32 = 0xC390;
/// `TB_CHK_BASIC_NAV | TB_CHK_BTCCA | TB_CHK_EDCCA | TB_CHK_CCA_P20 |
/// SIFS_CHK_BTCCA | SIFS_CHK_CCA_P20 | CTN_CHK_INTRA_NAV | CTN_CHK_BASIC_NAV
/// | CTN_CHK_BTCCA | CTN_CHK_EDCCA | CTN_CHK_CCA_S80 | CTN_CHK_CCA_S40 |
/// CTN_CHK_CCA_S20 | CTN_CHK_CCA_P20` (mac.c:2771).
const CCA_SET: u32 = 0x7121_00FF;
/// `TB_CHK_TX_NAV | TB_CHK_CCA_S80 | TB_CHK_CCA_S40 | TB_CHK_CCA_S20 |
/// SIFS_CHK_CCA_S80 | SIFS_CHK_CCA_S40 | SIFS_CHK_CCA_S20 | CTN_CHK_TXNAV |
/// SIFS_CHK_EDCCA` (mac.c:2779).
const CCA_CLEAR: u32 = 0x8E1E_0100;
/// `R_AX_RSP_CHK_SIG` (mac.c:2747).
const R_AX_RSP_CHK_SIG: u32 = 0xCC00;
/// `B_AX_RSP_CHK_TXNAV | B_AX_RSP_CHK_INTRA_NAV | B_AX_RSP_CHK_BASIC_NAV`
/// (mac.c:2729).
const RSP_CHK_NAV: u32 = 0x0038_0000;
/// `R_AX_TRXPTCL_RESP_0` (mac.c:2751).
const R_AX_TRXPTCL_RESP_0: u32 = 0xCC04;
/// `B_AX_RSP_CHK_SEC_CCA_80 | _40 | _20 | B_AX_RSP_CHK_BTCCA |
/// B_AX_RSP_CHK_EDCCA | B_AX_RSP_CHK_CCA` (mac.c:2731).
const RSP_CHK_CCA: u32 = 0x1F80_0000;

/// `cca_ctrl_init_ax` (mac.c:2758) puis `_patch_dis_resp_chk` (mac.c:2724),
/// branche `default` : la RTL8851B *lève* les contrôles de réponse.
fn cca_ctrl_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    let value = read32(host, R_AX_CCA_CONTROL)?;
    host.write32(R_AX_CCA_CONTROL, (value | CCA_SET) & !CCA_CLEAR);
    set32(host, R_AX_RSP_CHK_SIG, RSP_CHK_NAV)?;
    set32(host, R_AX_TRXPTCL_RESP_0, RSP_CHK_CCA)
}

/// `R_AX_WMAC_NAV_CTL` (mac.c:2798).
const R_AX_WMAC_NAV_CTL: u32 = 0xCC80;
/// `B_AX_WMAC_PLCP_UP_NAV_EN | B_AX_WMAC_TF_UP_NAV_EN |
/// B_AX_WMAC_NAV_UPPER_EN` (mac.c:2798).
const WMAC_NAV_BITS: u32 = 0x0403_0000;
/// `B_AX_WMAC_NAV_UPPER_MASK` (mac.c:2801).
const B_AX_WMAC_NAV_UPPER_MASK: u32 = 0xFF00;
/// `NAV_25MS` (mac.c:2801).
const NAV_25MS: u32 = 0xC4;

/// `nav_ctrl_init_ax` (mac.c:2794), sans vérification dans Linux.
fn nav_ctrl_init<H: Host>(host: &mut H) -> Result<(), Error> {
    set32(host, R_AX_WMAC_NAV_CTL, WMAC_NAV_BITS)?;
    mask32(host, R_AX_WMAC_NAV_CTL, B_AX_WMAC_NAV_UPPER_MASK, NAV_25MS)
}

/// `R_AX_RX_SR_CTRL` (mac.c:2819).
const R_AX_RX_SR_CTRL: u32 = 0xCE4A;
/// `B_AX_SR_EN` (mac.c:2820).
const B_AX_SR_EN: u8 = 0x1;
/// `R_AX_BSSID_SRC_CTRL` (mac.c:2822).
const R_AX_BSSID_SRC_CTRL: u32 = 0xCE4B;
/// `B_AX_PLCP_SRC_EN` (mac.c:2823).
const B_AX_PLCP_SRC_EN: u8 = 0x1;

/// `spatial_reuse_init_ax` (mac.c:2808).
fn spatial_reuse_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    clear8(host, R_AX_RX_SR_CTRL, B_AX_SR_EN);
    set8(host, R_AX_BSSID_SRC_CTRL, B_AX_PLCP_SRC_EN);
    Ok(())
}

/// `R_AX_MAC_LOOPBACK` (mac.c:2841).
const R_AX_MAC_LOOPBACK: u32 = 0xCC20;
/// `B_AX_MACLBK_EN` (mac.c:2842).
const B_AX_MACLBK_EN: u32 = 0x1;
/// `R_AX_TCR0` (mac.c:2844).
const R_AX_TCR0: u32 = 0xCA00;
/// `B_AX_TCR_UDF_THSD_MASK` (mac.c:2845).
const B_AX_TCR_UDF_THSD_MASK: u32 = 0x007F_0000;
/// `TCR_UDF_THSD` (mac.c:2845).
const TCR_UDF_THSD: u32 = 0x6;
/// `R_AX_TXD_FIFO_CTRL` (mac.c:2847).
const R_AX_TXD_FIFO_CTRL: u32 = 0xCA1C;
/// `B_AX_TXDFIFO_HIGH_MCS_THRE_MASK` (mac.c:2848).
const B_AX_TXDFIFO_HIGH_MCS_THRE_MASK: u32 = 0xF000;
/// `TXDFIFO_HIGH_MCS_THRE` (mac.c:2848).
const TXDFIFO_HIGH_MCS_THRE: u32 = 0x7;
/// `B_AX_TXDFIFO_LOW_MCS_THRE_MASK` (mac.c:2849).
const B_AX_TXDFIFO_LOW_MCS_THRE_MASK: u32 = 0x0F00;
/// `TXDFIFO_LOW_MCS_THRE` (mac.c:2849).
const TXDFIFO_LOW_MCS_THRE: u32 = 0x7;

/// `tmac_init_ax` (mac.c:2830).
fn tmac_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    clear32(host, R_AX_MAC_LOOPBACK, B_AX_MACLBK_EN)?;
    mask32(host, R_AX_TCR0, B_AX_TCR_UDF_THSD_MASK, TCR_UDF_THSD)?;
    mask32(
        host,
        R_AX_TXD_FIFO_CTRL,
        B_AX_TXDFIFO_HIGH_MCS_THRE_MASK,
        TXDFIFO_HIGH_MCS_THRE,
    )?;
    mask32(
        host,
        R_AX_TXD_FIFO_CTRL,
        B_AX_TXDFIFO_LOW_MCS_THRE_MASK,
        TXDFIFO_LOW_MCS_THRE,
    )
}

/// `B_AX_WMAC_SPEC_SIFS_CCK_MASK` (mac.c:2869).
const B_AX_WMAC_SPEC_SIFS_CCK_MASK: u32 = 0xFF;
/// `WMAC_SPEC_SIFS_CCK` (mac.c:2870).
const WMAC_SPEC_SIFS_CCK: u32 = 0xA;
/// `B_AX_WMAC_SPEC_SIFS_OFDM_MASK` (mac.c:2884).
const B_AX_WMAC_SPEC_SIFS_OFDM_MASK: u32 = 0xFF00;
/// `WMAC_SPEC_SIFS_OFDM_52B` (mac.c:2878), cas RTL8851B.
const WMAC_SPEC_SIFS_OFDM_52B: u32 = 0x11;
/// `R_AX_RXTRIG_TEST_USER_2` (mac.c:2888).
const R_AX_RXTRIG_TEST_USER_2: u32 = 0xCCB0;
/// `B_AX_RXTRIG_FCSCHK_EN` (mac.c:2889).
const B_AX_RXTRIG_FCSCHK_EN: u32 = 0x0010_0000;
/// `R_AX_TRXPTCL_RRSR_CTL_0` (`rtw8851b_rrsr_cfgs`, rtw8851b.c:251).
const R_AX_TRXPTCL_RRSR_CTL_0: u32 = 0xCC08;
/// `B_AX_WMAC_RESP_REF_RATE_SEL` (rtw8851b.c:252), donnée 0.
const B_AX_WMAC_RESP_REF_RATE_SEL: u32 = 0x0200;
/// `B_AX_WMAC_RESP_RSC_MASK` (rtw8851b.c:253), donnée 2.
const B_AX_WMAC_RESP_RSC_MASK: u32 = 0x0C00;

/// `trxptcl_init_ax` (mac.c:2856).
fn trxptcl_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    let value = read32(host, R_AX_TRXPTCL_RESP_0)?;
    let value = replace(value, B_AX_WMAC_SPEC_SIFS_CCK_MASK, WMAC_SPEC_SIFS_CCK);
    let value = replace(
        value,
        B_AX_WMAC_SPEC_SIFS_OFDM_MASK,
        WMAC_SPEC_SIFS_OFDM_52B,
    );
    host.write32(R_AX_TRXPTCL_RESP_0, value);
    set32(host, R_AX_RXTRIG_TEST_USER_2, B_AX_RXTRIG_FCSCHK_EN)?;
    mask32(
        host,
        R_AX_TRXPTCL_RRSR_CTL_0,
        B_AX_WMAC_RESP_REF_RATE_SEL,
        0,
    )?;
    mask32(host, R_AX_TRXPTCL_RRSR_CTL_0, B_AX_WMAC_RESP_RSC_MASK, 2)
}

/// `R_AX_RESPBA_CAM_CTRL` (mac.c:2909).
const R_AX_RESPBA_CAM_CTRL: u32 = 0xCE3C;
/// `B_AX_BACAM_RST_MASK` (mac.c:2909).
const B_AX_BACAM_RST_MASK: u32 = 0x3;
/// `S_AX_BACAM_RST_ALL` (mac.c:2910).
const S_AX_BACAM_RST_ALL: u32 = 0x2;
/// `rst_bacam` (mac.c:2912) : 1 µs entre deux lectures, 1 ms en tout.
const BACAM_RST_TRIES: u32 = 1000;
/// `B_AX_SSN_SEL` (mac.c:2943).
const B_AX_SSN_SEL: u8 = 0x4;
/// `R_AX_DLK_PROTECT_CTL` (mac.c:2945).
const R_AX_DLK_PROTECT_CTL: u32 = 0xCE02;
/// `B_AX_RX_DLK_DATA_TIME_MASK` (mac.c:2948).
const B_AX_RX_DLK_DATA_TIME_MASK: u16 = 0x00F0;
/// `B_AX_RX_DLK_CCA_TIME_MASK` (mac.c:2950).
const B_AX_RX_DLK_CCA_TIME_MASK: u16 = 0xFF00;
/// `TRXCFG_RMAC_DATA_TO` (mac.c:2922).
const TRXCFG_RMAC_DATA_TO: u16 = 15;
/// `TRXCFG_RMAC_CCA_TO` (mac.c:2921).
const TRXCFG_RMAC_CCA_TO: u16 = 32;
/// `R_AX_RCR` (mac.c:2955).
const R_AX_RCR: u32 = 0xCE00;
/// `B_AX_CH_EN_MASK` (mac.c:2956).
const B_AX_CH_EN_MASK: u8 = 0xF;
/// `MPDU_MAX_LEN` de la réception (mac.c:2958-2963) : `c0_rx_qta` =
/// `ple_qt18.cma0_dma` = 89 pages, borné à `PLD_RLS_MAX_PG` = 127, fois
/// 128 octets = 11 392, borné à `RX_SPEC_MAX_LEN` = 11 966, divisé par
/// `RX_MAX_LEN_UNIT` = 512 : 22.
pub const RX_MPDU_MAX_LEN: u32 = 0x16;
const _: () = assert!(
    (if 89 < 127 { 89 } else { 127 }) * PLE_PGE_SIZE / 512 == RX_MPDU_MAX_LEN
        && 89 * PLE_PGE_SIZE <= 11454 + 512
);

/// `rmac_init_ax` (mac.c:2919), bande 0.
fn rmac_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    // rst_bacam (mac.c:2904) : un échec n'y est qu'un avertissement.
    mask32(
        host,
        R_AX_RESPBA_CAM_CTRL,
        B_AX_BACAM_RST_MASK,
        S_AX_BACAM_RST_ALL,
    )?;
    match poll32(
        host,
        R_AX_RESPBA_CAM_CTRL,
        B_AX_BACAM_RST_MASK,
        0,
        BACAM_RST_TRIES,
        1,
    ) {
        Ok(()) | Err(Error::Timeout) => {}
        Err(error) => return Err(error),
    }
    set8(host, R_AX_RESPBA_CAM_CTRL, B_AX_SSN_SEL);
    let value = mac_read16(host, R_AX_DLK_PROTECT_CTL);
    let value = replace16(value, B_AX_RX_DLK_DATA_TIME_MASK, TRXCFG_RMAC_DATA_TO);
    let value = replace16(value, B_AX_RX_DLK_CCA_TIME_MASK, TRXCFG_RMAC_CCA_TO);
    host.write16(R_AX_DLK_PROTECT_CTL, value);
    mask8(host, R_AX_RCR, B_AX_CH_EN_MASK, 0x1);
    mask32(
        host,
        R_AX_RX_FLTR_OPT,
        B_AX_RX_MPDU_MAX_LEN_MASK,
        RX_MPDU_MAX_LEN,
    )?;
    clear8(host, R_AX_PLCP_HDR_FLTR, B_AX_VHT_SU_SIGB_CRC_CHK);
    Ok(())
}

/// `R_AX_TX_SUB_CARRIER_VALUE` (mac.c:2993).
const R_AX_TX_SUB_CARRIER_VALUE: u32 = 0xC088;
/// `B_AX_TXSC_20M_MASK | B_AX_TXSC_40M_MASK | B_AX_TXSC_80M_MASK`
/// (mac.c:2995-2997), tous trois à 0.
const TXSC_MASKS: u32 = 0x0FFF;
/// `R_AX_PTCL_RRSR1` (mac.c:3001).
const R_AX_PTCL_RRSR1: u32 = 0xC090;
/// `B_AX_RRSR_RATE_EN_MASK` (mac.c:3002).
const B_AX_RRSR_RATE_EN_MASK: u32 = 0x0F00;
/// `RRSR_OFDM_CCK_EN` (mac.c:3002).
const RRSR_OFDM_CCK_EN: u32 = 0x3;

/// `cmac_com_init_ax` (mac.c:2983).
fn cmac_com_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    let value = read32(host, R_AX_TX_SUB_CARRIER_VALUE)?;
    host.write32(R_AX_TX_SUB_CARRIER_VALUE, value & !TXSC_MASKS);
    mask32(
        host,
        R_AX_PTCL_RRSR1,
        B_AX_RRSR_RATE_EN_MASK,
        RRSR_OFDM_CCK_EN,
    )
}

/// `R_AX_SIFS_SETTING` (mac.c:3033).
const R_AX_SIFS_SETTING: u32 = 0xC624;
/// `B_AX_HW_CTS2SELF_PKT_LEN_TH_MASK` (mac.c:3036).
const B_AX_HW_CTS2SELF_PKT_LEN_TH_MASK: u32 = 0xFF00_0000;
/// `S_AX_CTS2S_TH_1K` (mac.c:3035).
const S_AX_CTS2S_TH_1K: u32 = 0x4;
/// `B_AX_HW_CTS2SELF_PKT_LEN_TH_TWW_MASK` (mac.c:3038).
const B_AX_HW_CTS2SELF_PKT_LEN_TH_TWW_MASK: u32 = 0x00FC_0000;
/// `S_AX_CTS2S_TH_SEC_256B` (mac.c:3037).
const S_AX_CTS2S_TH_SEC_256B: u32 = 0x1;
/// `B_AX_HW_CTS2SELF_EN` (mac.c:3039).
const B_AX_HW_CTS2SELF_EN: u32 = 0x0001_0000;
/// `R_AX_PTCL_FSM_MON` (mac.c:3042).
const R_AX_PTCL_FSM_MON: u32 = 0xC6E8;
/// `B_AX_PTCL_TX_ARB_TO_THR_MASK` (mac.c:3044).
const B_AX_PTCL_TX_ARB_TO_THR_MASK: u32 = 0x3F;
/// `S_AX_PTCL_TO_2MS` (mac.c:3044).
const S_AX_PTCL_TO_2MS: u32 = 0x3F;
/// `B_AX_PTCL_TX_ARB_TO_MODE` (mac.c:3045), effacé.
const B_AX_PTCL_TX_ARB_TO_MODE: u32 = 0x40;
/// `R_AX_PTCL_COMMON_SETTING_0` (mac.c:3050).
const R_AX_PTCL_COMMON_SETTING_0: u32 = 0xC600;
/// `B_AX_CMAC_TX_MODE_0 | B_AX_CMAC_TX_MODE_1` (mac.c:3051).
const CMAC_TX_MODES: u8 = 0x3;
/// `B_AX_PTCL_TRIGGER_SS_EN_0 | _1 | _UL` (mac.c:3053).
const PTCL_TRIGGER_SS: u8 = 0x1C;
/// `R_AX_PTCLRPT_FULL_HDL` (mac.c:3056).
const R_AX_PTCLRPT_FULL_HDL: u32 = 0xC660;
/// `B_AX_SPE_RPT_PATH_MASK` (mac.c:3057).
const B_AX_SPE_RPT_PATH_MASK: u8 = 0x30;
/// `FWD_TO_WLCPU` (mac.c:3057).
const FWD_TO_WLCPU: u8 = 0x1;
/// `R_AX_AGG_LEN_VHT_0` (mac.c:3064).
const R_AX_AGG_LEN_VHT_0: u32 = 0xC618;
/// `B_AX_AMPDU_MAX_LEN_VHT_MASK` (mac.c:3066).
const B_AX_AMPDU_MAX_LEN_VHT_MASK: u32 = 0x000F_FFFF;
/// Longueur A-MPDU VHT maximale (mac.c:3066).
const AMPDU_MAX_LEN_VHT: u32 = 0x3_FF80;

/// `ptcl_init_ax` (mac.c:3021), PCIe, bande 0.
fn ptcl_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    let value = read32(host, R_AX_SIFS_SETTING)?;
    let value = replace(value, B_AX_HW_CTS2SELF_PKT_LEN_TH_MASK, S_AX_CTS2S_TH_1K);
    let value = replace(
        value,
        B_AX_HW_CTS2SELF_PKT_LEN_TH_TWW_MASK,
        S_AX_CTS2S_TH_SEC_256B,
    );
    host.write32(R_AX_SIFS_SETTING, value | B_AX_HW_CTS2SELF_EN);
    let value = read32(host, R_AX_PTCL_FSM_MON)?;
    let value = replace(value, B_AX_PTCL_TX_ARB_TO_THR_MASK, S_AX_PTCL_TO_2MS);
    host.write32(R_AX_PTCL_FSM_MON, value & !B_AX_PTCL_TX_ARB_TO_MODE);
    set8(host, R_AX_PTCL_COMMON_SETTING_0, CMAC_TX_MODES);
    clear8(host, R_AX_PTCL_COMMON_SETTING_0, PTCL_TRIGGER_SS);
    mask8(
        host,
        R_AX_PTCLRPT_FULL_HDL,
        B_AX_SPE_RPT_PATH_MASK,
        FWD_TO_WLCPU,
    );
    mask32(
        host,
        R_AX_AGG_LEN_VHT_0,
        B_AX_AMPDU_MAX_LEN_VHT_MASK,
        AMPDU_MAX_LEN_VHT,
    )
}

/// `R_AX_RXDMA_CTRL_0` (mac.c:3087).
const R_AX_RXDMA_CTRL_0: u32 = 0xC804;
/// `RX_FULL_MODE` (reg.h:2788) : `RU0..RU3 | CSI | RXSTS _PTR_FULL_MODE`.
const RX_FULL_MODE: u8 = 0x3F;

/// `cmac_dma_init_ax` (mac.c:3075), cas 885xb.
fn cmac_dma_init<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    clear8(host, R_AX_RXDMA_CTRL_0, RX_FULL_MODE);
    Ok(())
}

/// `cmac_init_ax(rtwdev, 0)` (mac.c:3093).
fn cmac_init<H: Host>(host: &mut H) -> Result<(), Error> {
    scheduler_init(host)?;
    addr_cam_init(host)?;
    rx_fltr_init(host)?;
    cca_ctrl_init(host)?;
    nav_ctrl_init(host)?;
    spatial_reuse_init(host)?;
    tmac_init(host)?;
    trxptcl_init(host)?;
    rmac_init(host)?;
    cmac_com_init(host)?;
    ptcl_init(host)?;
    cmac_dma_init(host)
}

// --- enable_imr_ax (mac.c:3941) et err_imr_ctrl_ax (mac.c:3979) ---

/// `enable_imr_ax(RTW89_MAC_0, RTW89_DMAC_SEL)` (mac.c:3953-3964), avec
/// `rtw8851b_imr_info` (rtw8851b.c:199).
const DMAC_IMR: [Rmw; 30] = [
    // rtw89_wdrls_imr_enable (mac.c:3744) : R_AX_WDRLS_ERR_IMR.
    Rmw::Clear(0x9430, 0x3337), // B_AX_WDRLS_IMR_EN_CLR
    Rmw::Set(0x9430, 0x3327),   // B_AX_WDRLS_IMR_SET
    // rtw89_wsec_imr_enable (mac.c:3752) : R_AX_SEC_DEBUG, B_AX_IMR_ERROR.
    Rmw::Set(0x9D1C, 0x8),
    // rtw89_mpdu_trx_imr_enable (mac.c:3759) : R_AX_MPDU_TX_ERR_IMR puis
    // R_AX_MPDU_RX_ERR_IMR ; les masques « set » de la puce sont nuls.
    Rmw::Clear(0x9BF4, 0x3E),
    Rmw::Set(0x9BF4, 0),
    Rmw::Clear(0x9CF4, 0xB),
    Rmw::Set(0x9CF4, 0),
    // rtw89_sta_sch_imr_enable (mac.c:3787) : R_AX_STA_SCHEDULER_ERR_IMR.
    Rmw::Clear(0x9EF0, 0x7),
    Rmw::Set(0x9EF0, 0x7), // B_AX_STA_SCHEDULER_IMR_SET
    // rtw89_txpktctl_imr_enable (mac.c:3799) : R_AX_TXPKTCTL_ERR_IMR_ISR et
    // R_AX_TXPKTCTL_ERR_IMR_ISR_B1.
    Rmw::Clear(0x9F1C, 0x30F), // B_AX_TXPKTCTL_IMR_B0_CLR
    Rmw::Set(0x9F1C, 0x101),   // B_AX_TXPKTCTL_IMR_B0_SET
    Rmw::Clear(0x9F2C, 0x30F), // B_AX_TXPKTCTL_IMR_B1_CLR
    Rmw::Set(0x9F2C, 0x303),   // B_AX_TXPKTCTL_IMR_B1_SET
    // rtw89_wde_imr_enable (mac.c:3813) : R_AX_WDE_ERR_IMR.
    Rmw::Clear(0x8C38, 0x070F_F0FF), // B_AX_WDE_IMR_CLR
    Rmw::Set(0x8C38, 0x070F_F0FF),   // B_AX_WDE_IMR_SET
    // rtw89_ple_imr_enable (mac.c:3821) : R_AX_PLE_ERR_IMR.
    Rmw::Clear(0x9038, 0x070F_F0FF), // B_AX_PLE_IMR_CLR
    Rmw::Set(0x9038, 0x070F_F0DF),   // B_AX_PLE_IMR_SET
    // rtw89_pktin_imr_enable (mac.c:3829) : R_AX_PKTIN_ERR_IMR.
    Rmw::Set(0x9A20, 0x1),
    // rtw89_dispatcher_imr_enable (mac.c:3835) : hôte, processeur, autres.
    Rmw::Clear(0x8850, 0xFF0F_FFFF), // B_AX_HOST_DISP_IMR_CLR
    Rmw::Set(0x8850, 0x0C00_0161),   // B_AX_HOST_DISP_IMR_SET
    Rmw::Clear(0x8854, 0xFF07_FFFF), // B_AX_CPU_DISP_IMR_CLR
    Rmw::Set(0x8854, 0x0400_0062),   // B_AX_CPU_DISP_IMR_SET
    Rmw::Clear(0x8858, 0x3F03_1F1F), // B_AX_OTHER_DISP_IMR_CLR
    Rmw::Set(0x8858, 0),
    // rtw89_cpuio_imr_enable (mac.c:3853) : R_AX_CPUIO_ERR_IMR.
    Rmw::Clear(0x9840, 0x1111),
    Rmw::Set(0x9840, 0x1111),
    // rtw89_bbrpt_imr_enable (mac.c:3859).
    Rmw::Set(0x960C, 0x1),    // R_AX_BBRPT_COM_ERR_IMR_ISR
    Rmw::Clear(0x962C, 0xFF), // R_AX_BBRPT_CHINFO_ERR_IMR_ISR
    Rmw::Set(0x962C, 0),
    Rmw::Set(0x963C, 0x1), // R_AX_BBRPT_DFS_ERR_IMR_ISR
];

/// Fin de `rtw89_bbrpt_imr_enable` (mac.c:3871) : `R_AX_LA_ERRFLAG`,
/// `B_AX_LA_IMR_DATA_LOSS_ERR`.
const LA_IMR: Rmw = Rmw::Set(0x966C, 0x1);

/// `enable_imr_ax(RTW89_MAC_0, RTW89_CMAC_SEL)` (mac.c:3965-3971).
const CMAC_IMR: [Rmw; 12] = [
    // rtw89_scheduler_imr_enable (mac.c:3874) : R_AX_SCHEDULE_ERR_IMR.
    Rmw::Clear(0xC3E8, 0x3),
    Rmw::Set(0xC3E8, 0x1),
    // rtw89_ptcl_imr_enable (mac.c:3884) : R_AX_PTCL_IMR0.
    Rmw::Clear(0xC6C0, 0xFFFF_FFFF), // B_AX_PTCL_IMR_CLR_ALL
    Rmw::Set(0xC6C0, 0x1080_0001),   // B_AX_PTCL_IMR_SET
    // rtw89_cdma_imr_enable (mac.c:3894) : R_AX_DLE_CTRL.
    Rmw::Clear(0xC800, 0x0080_C000), // B_AX_DLE_IMR_CLR
    Rmw::Set(0xC800, 0xC000),        // B_AX_DLE_IMR_SET
    // rtw89_phy_intf_imr_enable (mac.c:3911) : R_AX_PHYINFO_ERR_IMR, masques
    // nuls pour cette puce.
    Rmw::Clear(0xCCFC, 0),
    Rmw::Set(0xCCFC, 0),
    // rtw89_rmac_imr_enable (mac.c:3921) : R_AX_RMAC_ERR_ISR.
    Rmw::Clear(0xCEF4, 0x000F_F000), // B_AX_RMAC_IMR_CLR
    Rmw::Set(0xCEF4, 0x000E_4000),   // B_AX_RMAC_IMR_SET
    // rtw89_tmac_imr_enable (mac.c:3931) : R_AX_TMAC_ERR_IMR_ISR.
    Rmw::Clear(0xCCEC, 0x0780),
    Rmw::Set(0xCCEC, 0x0780),
];

/// `R_AX_DMAC_ERR_IMR` (mac.c:3981).
const R_AX_DMAC_ERR_IMR: u32 = 0x8520;
/// `DMAC_ERR_IMR_EN` (reg.h:678).
const DMAC_ERR_IMR_EN: u32 = 0xFFFF_FFFF;
/// `R_AX_CMAC_ERR_IMR` (mac.c:3983).
const R_AX_CMAC_ERR_IMR: u32 = 0xC160;
/// `CMAC0_ERR_IMR_EN` (reg.h:2213).
const CMAC0_ERR_IMR_EN: u32 = 0xFFFF_FFFF;

// --- set_host_rpr_ax (mac.c:4014), PCIe ---

/// `R_AX_WDRLS_CFG` (mac.c:4017).
const R_AX_WDRLS_CFG: u32 = 0x9408;
/// `B_AX_WDRLS_MODE_MASK` (mac.c:4018).
const B_AX_WDRLS_MODE_MASK: u32 = 0x3;
/// `RTW89_RPR_MODE_POH` (core.h:6007).
const RTW89_RPR_MODE_POH: u32 = 0;
/// `R_AX_RLSRPT0_CFG0` (mac.c:4019).
const R_AX_RLSRPT0_CFG0: u32 = 0x9410;
/// `B_AX_RLSRPT0_FLTR_MAP_MASK` (mac.c:4020).
const B_AX_RLSRPT0_FLTR_MAP_MASK: u32 = 0x0F00_0000;
/// `R_AX_RLSRPT0_CFG1` (mac.c:4029).
const R_AX_RLSRPT0_CFG1: u32 = 0x9414;
/// `B_AX_RLSRPT0_AGGNUM_MASK` (mac.c:4029).
const B_AX_RLSRPT0_AGGNUM_MASK: u32 = 0xFF;
/// `B_AX_RLSRPT0_TO_MASK` (mac.c:4030).
const B_AX_RLSRPT0_TO_MASK: u32 = 0x00FF_0000;

/// `trx_init_ax` (mac.c:4034), mode SCC sans DBCC (`ple_qt18.cma1_dma`
/// nul, `rtw89_mac_is_qta_dbcc` faux).
fn trx_init<H: Host>(host: &mut H) -> Result<(), Error> {
    dmac_init(host)?;
    cmac_init(host)?;
    check_dmac(host)?;
    apply(host, &DMAC_IMR)?;
    apply(host, &[LA_IMR])?;
    check_cmac(host)?;
    apply(host, &CMAC_IMR)?;
    // err_imr_ctrl_ax(true) (mac.c:3979) ; pas de CMAC1 pour 885xb.
    host.write32(R_AX_DMAC_ERR_IMR, DMAC_ERR_IMR_EN);
    host.write32(R_AX_CMAC_ERR_IMR, CMAC0_ERR_IMR_EN);
    // set_host_rpr_ax (mac.c:4014).
    mask32(
        host,
        R_AX_WDRLS_CFG,
        B_AX_WDRLS_MODE_MASK,
        RTW89_RPR_MODE_POH,
    )?;
    set32(host, R_AX_RLSRPT0_CFG0, B_AX_RLSRPT0_FLTR_MAP_MASK)?;
    mask32(host, R_AX_RLSRPT0_CFG1, B_AX_RLSRPT0_AGGNUM_MASK, 30)?;
    mask32(host, R_AX_RLSRPT0_CFG1, B_AX_RLSRPT0_TO_MASK, 255)
}

// --- rtw89_pci_ops_mac_post_init_ax (pci.c:3238) ---

/// `R_AX_LTR_CTRL_0` (pci.c:3160).
const R_AX_LTR_CTRL_0: u32 = 0x8410;
/// `R_AX_LTR_CTRL_1` (pci.c:3163).
const R_AX_LTR_CTRL_1: u32 = 0x8414;
/// `R_AX_LTR_IDLE_LATENCY` (pci.c:3166).
const R_AX_LTR_IDLE_LATENCY: u32 = 0x8418;
/// `R_AX_LTR_ACTIVE_LATENCY` (pci.c:3169).
const R_AX_LTR_ACTIVE_LATENCY: u32 = 0x841C;
/// `B_AX_LTR_HW_EN | B_AX_LTR_EN | B_AX_LTR_WD_NOEMP_CHK` (pci.c:3173).
const LTR_ENABLE: u32 = 0x43;
/// `B_AX_LTR_SPACE_IDX_MASK` (pci.c:3175).
const B_AX_LTR_SPACE_IDX_MASK: u32 = 0x3000;
/// `PCI_LTR_SPC_500US` (reg.h:601).
const PCI_LTR_SPC_500US: u32 = 0x2;
/// `B_AX_LTR_IDLE_TIMER_IDX_MASK` (pci.c:3177).
const B_AX_LTR_IDLE_TIMER_IDX_MASK: u32 = 0x0700;
/// `PCI_LTR_IDLE_TIMER_3_2MS` (reg.h:594).
const PCI_LTR_IDLE_TIMER_3_2MS: u32 = 0x7;
/// `B_AX_LTR_RX0_TH_MASK` (pci.c:3179).
const B_AX_LTR_RX0_TH_MASK: u32 = 0x0FFF;
/// `B_AX_LTR_RX1_TH_MASK` (pci.c:3180).
const B_AX_LTR_RX1_TH_MASK: u32 = 0x0FFF_0000;
/// Seuils de réception (pci.c:3179).
const LTR_RX_TH: u32 = 0x28;
/// Latences d'inactivité et d'activité (pci.c:3181-3182).
const LTR_IDLE_LATENCY: u32 = 0x9003_9003;
const LTR_ACTIVE_LATENCY: u32 = 0x880B_880B;
/// `R_AX_TX_ADDRESS_INFO_MODE_SETTING` (pci.c:3254).
const R_AX_TX_ADDRESS_INFO_MODE_SETTING: u32 = 0x8810;
/// `B_AX_HOST_ADDR_INFO_8B_SEL` (pci.c:3255).
const B_AX_HOST_ADDR_INFO_8B_SEL: u32 = 0x1;
/// `R_AX_PKTIN_SETTING` (pci.c:3256).
const R_AX_PKTIN_SETTING: u32 = 0x9A00;
/// `B_AX_WD_ADDR_INFO_LENGTH` (pci.c:3256).
const B_AX_WD_ADDR_INFO_LENGTH: u32 = 0x2;
/// `R_AX_PCIE_DMA_STOP1` (`dma_stop1`, rtw8851be.c:44).
const R_AX_PCIE_DMA_STOP1: u32 = 0x1010;
/// `B_AX_TX_STOP1_MASK_V1` (rtw8851be.c:44).
const B_AX_TX_STOP1_MASK_V1: u32 = 0x0007_0F00;
/// `B_AX_STOP_WPDMA | B_AX_STOP_PCIEIO` (pci.c:3264).
const STOP_WPDMA_PCIEIO: u32 = 0x0018_0000;

/// `rtw89_pci_ltr_set(rtwdev, true)` (pci.c:3153), `ltr_set` de la
/// RTL8851BE (rtw8851be.c:61). Linux n'y touche que si le bit `LTR_EN` de
/// `PCI_EXP_DEVCTL2` est levé dans l'espace de configuration
/// (`rtw89_pci_dev_ltr_enabled`, pci.c:3042), que le [`Host`] ne voit pas.
fn ltr_set<H: Host>(host: &mut H, ltr_enabled: bool) -> Result<(), Error> {
    if !ltr_enabled {
        return Ok(());
    }
    // rtw89_pci_ltr_is_err_reg_val (pci.h:1731) : tout à un ou 0xEAEAEAEA.
    for register in [
        R_AX_LTR_CTRL_0,
        R_AX_LTR_CTRL_1,
        R_AX_LTR_IDLE_LATENCY,
        R_AX_LTR_ACTIVE_LATENCY,
    ] {
        if read32(host, register)? == RTW89_R32_EA {
            return Err(Error::Corrupt);
        }
    }
    set32(host, R_AX_LTR_CTRL_0, LTR_ENABLE)?;
    mask32(
        host,
        R_AX_LTR_CTRL_0,
        B_AX_LTR_SPACE_IDX_MASK,
        PCI_LTR_SPC_500US,
    )?;
    mask32(
        host,
        R_AX_LTR_CTRL_0,
        B_AX_LTR_IDLE_TIMER_IDX_MASK,
        PCI_LTR_IDLE_TIMER_3_2MS,
    )?;
    mask32(host, R_AX_LTR_CTRL_1, B_AX_LTR_RX0_TH_MASK, LTR_RX_TH)?;
    mask32(host, R_AX_LTR_CTRL_1, B_AX_LTR_RX1_TH_MASK, LTR_RX_TH)?;
    host.write32(R_AX_LTR_IDLE_LATENCY, LTR_IDLE_LATENCY);
    host.write32(R_AX_LTR_ACTIVE_LATENCY, LTR_ACTIVE_LATENCY);
    Ok(())
}

/// `rtw89_pci_ops_mac_post_init_ax` (pci.c:3238), cas 885xb.
fn pci_post_init<H: Host>(host: &mut H, ltr_enabled: bool) -> Result<(), Error> {
    ltr_set(host, ltr_enabled)?;
    // Informations d'adresse de 8 octets (pci.c:3254).
    set32(
        host,
        R_AX_TX_ADDRESS_INFO_MODE_SETTING,
        B_AX_HOST_ADDR_INFO_8B_SEL,
    )?;
    clear32(host, R_AX_PKTIN_SETTING, B_AX_WD_ADDR_INFO_LENGTH)?;
    // rtw89_pci_ctrl_txdma_ch_ax(true) (pci.c:249) : pas de dma_stop2.
    clear32(host, R_AX_PCIE_DMA_STOP1, B_AX_TX_STOP1_MASK_V1)?;
    // Libère les entrées-sorties PCIe (pci.c:3263).
    clear32(host, R_AX_PCIE_DMA_STOP1, STOP_WPDMA_PCIEIO)
}

/// Met la MAC en service après le téléchargement du micrologiciel : la
/// suite de `rtw89_mac_init` (mac.c:4366) après `rtw89_mac_partial_init`
/// et `rtw89_chip_enable_bb_rf`, puis `rtw89_pci_ops_mac_post_init_ax`
/// (pci.c:3238), comme [`init_ltr`] sans LTR.
///
/// # Errors
///
/// Comme [`init_ltr`].
pub fn init<H: Host>(host: &mut H) -> Result<(), Error> {
    init_ltr(host, false)
}

/// Comme [`init`], `ltr_enabled` disant si le bit `LTR_EN` de
/// `PCI_EXP_DEVCTL2` de la carte est levé (`rtw89_pci_dev_ltr_enabled`,
/// pci.c:3042) : alors `rtw89_pci_ltr_set` (pci.c:3153) règle les registres
/// LTR de la carte.
///
/// `sys_init_ax` (mac.c:1701), `trx_init_ax` (mac.c:4034),
/// `rtw89_mac_feat_init` (mac.c:4087, rien en `RTW89_BACAM_V0`), puis la
/// fin PCIe. Les commandes H2C de la fin de `rtw89_mac_init`
/// (`rtw89_fw_send_all_early_h2c`, `rtw89_fw_h2c_set_ofld_cfg`) restent au
/// pilote.
///
/// # Errors
///
/// [`Error::Absent`] si un registre lu est tout à un ; [`Error::Corrupt`]
/// si la DMAC ou la CMAC ne se dit pas en marche, si le compte des pages
/// publiques ne tombe pas juste, ou si un registre LTR rend `0xEAEAEAEA` ;
/// [`Error::Timeout`] si WDE ou PLE (2 ms), l'ordonnanceur des stations
/// (2 ms) ou la remise à zéro de la CAM d'adresses (2 ms) ne répond pas.
pub fn init_ltr<H: Host>(host: &mut H, ltr_enabled: bool) -> Result<(), Error> {
    sys_init(host)?;
    trx_init(host)?;
    // rtw89_mac_feat_init (mac.c:4087) : rien en RTW89_BACAM_V0
    // (rtw8851b.c:2665).
    pci_post_init(host, ltr_enabled)
}

/// Règle le filtre de réception de la bande 0 (`rtw89_mac_set_rx_fltr`,
/// mac.c:2678), en gardant le champ `MPDU_MAX_LEN`.
///
/// Hors balayage, [`DEFAULT_AX_RX_FLTR`] (la valeur de `hal.rx_fltr` à
/// l'ouverture, core.c:7021). En balayage, [`SCAN_AX_RX_FLTR`], ce que fait
/// `rtw89_hw_scan_start` (fw.c:10982) : balises et réponses de sonde de tout
/// BSSID montent à l'hôte.
///
/// # Errors
///
/// [`Error::Absent`] si le registre est tout à un.
pub fn rx_filter<H: Host>(host: &mut H, scanning: bool) -> Result<(), Error> {
    let filter = if scanning {
        SCAN_AX_RX_FLTR
    } else {
        DEFAULT_AX_RX_FLTR
    };
    let value = read32(host, R_AX_RX_FLTR_OPT)?;
    host.write32(
        R_AX_RX_FLTR_OPT,
        value & !B_AX_RX_FLTR_CFG_MASK | filter & B_AX_RX_FLTR_CFG_MASK,
    );
    Ok(())
}

/// Envoie à l'hôte les rapports PPDU de la bande 0, d'où le signal reçu
/// (`rtw89_mac_cfg_ppdu_status_ax(rtwdev, 0, true)`, mac.c:6301).
///
/// # Errors
///
/// [`Error::Absent`] sans carte ; [`Error::Corrupt`] si la CMAC ne se dit
/// pas en marche.
pub fn ppdu_status<H: Host>(host: &mut H) -> Result<(), Error> {
    check_cmac(host)?;
    crate::channel::cfg_ppdu_status(host, true)
}

// --- Coexistence Bluetooth ---

/// `R_AX_LTE_CTRL` (mac.c:91).
const R_AX_LTE_CTRL: u32 = 0xDAF0;
/// `R_AX_LTE_CTRL + 3` (mac.c:92).
const R_AX_LTE_CTRL_3: u32 = 0xDAF3;
/// `R_AX_LTE_WDATA` (mac.c:96).
const R_AX_LTE_WDATA: u32 = 0xDAF4;
/// `R_AX_LTE_RDATA` (mac.c:113).
const R_AX_LTE_RDATA: u32 = 0xDAF8;
/// `BIT(5)` de `R_AX_LTE_CTRL + 3` : l'accès est possible (mac.c:91).
const LTE_READY: u8 = 0x20;
/// `read_poll_timeout(…, 50, 50000)` (mac.c:91) : 1 000 lectures à 50 µs.
const LTE_TRIES: u32 = 1000;
const LTE_INTERVAL: u32 = 50;
/// Commande d'écriture (mac.c:97).
const LTE_WRITE: u32 = 0xC00F_0000;
/// Commande de lecture (mac.c:112).
const LTE_READ: u32 = 0x800F_0000;
/// `R_AX_LTE_SW_CFG_1` (mac.c:6530).
const R_AX_LTE_SW_CFG_1: u32 = 0x38;
/// `R_AX_LTE_SW_CFG_2` (mac.c:6398).
const R_AX_LTE_SW_CFG_2: u32 = 0x3C;
/// `B_AX_WL_RX_CTRL` (mac.c:6404).
const B_AX_WL_RX_CTRL: u32 = 0x0100;

/// `rtw89_mac_write_lte` (mac.c:86). Comme Linux, écrit même si
/// l'attente a échoué, puis rend l'échec.
fn write_lte<H: Host>(host: &mut H, offset: u32, value: u32) -> Result<(), Error> {
    let ready = poll8(
        host,
        R_AX_LTE_CTRL_3,
        LTE_READY,
        LTE_READY,
        LTE_TRIES,
        LTE_INTERVAL,
    );
    host.write32(R_AX_LTE_WDATA, value);
    host.write32(R_AX_LTE_CTRL, LTE_WRITE | offset);
    ready
}

/// `rtw89_mac_read_lte` (mac.c:102). Comme Linux, lit même si l'attente a
/// échoué, puis rend l'échec.
fn read_lte<H: Host>(host: &mut H, offset: u32) -> Result<u32, Error> {
    let ready = poll8(
        host,
        R_AX_LTE_CTRL_3,
        LTE_READY,
        LTE_READY,
        LTE_TRIES,
        LTE_INTERVAL,
    );
    host.write32(R_AX_LTE_CTRL, LTE_READ | offset);
    let value = read32(host, R_AX_LTE_RDATA)?;
    ready.map(|()| value)
}

/// `R_AX_GPIO_MUXCFG` (mac.c:6385).
const R_AX_GPIO_MUXCFG: u32 = 0x40;
/// `R_AX_GPIO_MUXCFG + 1` (mac.c:6451).
const R_AX_GPIO_MUXCFG_1: u32 = 0x41;
/// `B_AX_ENBT` (mac.c:6385).
const B_AX_ENBT: u8 = 0x20;
/// `R_AX_BT_COEX_CFG_2 + 1` (mac.c:6388).
const R_AX_BT_COEX_CFG_2_1: u32 = 0xDA35;
/// `B_AX_GNT_BT_POLARITY >> 8` (mac.c:6388).
const GNT_BT_POLARITY: u8 = 0x1;
/// `R_AX_CSR_MODE` (mac.c:6389).
const R_AX_CSR_MODE: u32 = 0xDA40;
/// `R_AX_CSR_MODE + 2` (mac.c:6390).
const R_AX_CSR_MODE_2: u32 = 0xDA42;
/// `B_AX_STATIS_BT_EN | B_AX_WL_ACT_MSK` (mac.c:6389).
const CSR_STATIS_WL_ACT: u8 = 0xC;
/// `B_AX_BT_CNT_RST >> 16` (mac.c:6390).
const BT_CNT_RST_2: u8 = 0x1;
/// `B_AX_BTCCA_BRK_TXOP_EN` (mac.c:6395).
const B_AX_BTCCA_BRK_TXOP_EN: u16 = 0x0200;
/// `B_AX_BTMODE_MASK` (mac.c:6418).
const B_AX_BTMODE_MASK: u8 = 0xC0;
/// `MAC_AX_BT_MODE_0_3` (reg.h:94).
const MAC_AX_BT_MODE_0_3: u8 = 0x0;
/// `R_AX_TDMA_MODE` (mac.c:6422).
const R_AX_TDMA_MODE: u32 = 0xDA4C;
/// `B_AX_RTK_BT_ENABLE` (mac.c:6423).
const B_AX_RTK_BT_ENABLE: u8 = 0x1;
/// `R_AX_BT_COEX_CFG_5` (mac.c:6425).
const R_AX_BT_COEX_CFG_5: u32 = 0xDA6C;
/// `B_AX_BT_RPT_SAMPLE_RATE_MASK` (mac.c:6426).
const B_AX_BT_RPT_SAMPLE_RATE_MASK: u8 = 0x3F;
/// `MAC_AX_RTK_RATE` (reg.h:3760).
const MAC_AX_RTK_RATE: u8 = 0x5;

/// `rtw89_mac_coex_init` (mac.c:6377), avec les paramètres de
/// `rtw8851b_btc_init_cfg` : `RTW89_MAC_AX_COEX_RTK_MODE`,
/// `RTW89_MAC_AX_COEX_INNER`.
fn coex_init<H: Host>(host: &mut H) -> Result<(), Error> {
    set8(host, R_AX_GPIO_MUXCFG, B_AX_ENBT);
    // B_AX_PTA_WL_TX_EN : pas pour la RTL8851B (mac.c:6386).
    set8(host, R_AX_BT_COEX_CFG_2_1, GNT_BT_POLARITY);
    set8(host, R_AX_CSR_MODE, CSR_STATIS_WL_ACT);
    set8(host, R_AX_CSR_MODE_2, BT_CNT_RST_2);
    // B_AX_RSP_CHK_BTCCA : pas pour la RTL8851B (mac.c:6391).
    let cca = mac_read16(host, R_AX_CCA_CFG_0);
    let cca = (cca | 0x0020) & !B_AX_BTCCA_BRK_TXOP_EN; // B_AX_BTCCA_EN
    host.write16(R_AX_CCA_CFG_0, cca);
    let rx_ctrl = read_lte(host, R_AX_LTE_SW_CFG_2)? & B_AX_WL_RX_CTRL;
    write_lte(host, R_AX_LTE_SW_CFG_2, rx_ctrl)?;
    // RTW89_MAC_AX_COEX_RTK_MODE (mac.c:6416).
    let mux = mac_read8(host, R_AX_GPIO_MUXCFG) & !B_AX_BTMODE_MASK | MAC_AX_BT_MODE_0_3;
    host.write8(R_AX_GPIO_MUXCFG, mux);
    let tdma = mac_read8(host, R_AX_TDMA_MODE);
    host.write8(R_AX_TDMA_MODE, tdma | B_AX_RTK_BT_ENABLE);
    let rate = mac_read8(host, R_AX_BT_COEX_CFG_5) & !B_AX_BT_RPT_SAMPLE_RATE_MASK;
    host.write8(R_AX_BT_COEX_CFG_5, rate | MAC_AX_RTK_RATE);
    // RTW89_MAC_AX_COEX_INNER (mac.c:6450).
    let mux = mac_read8(host, R_AX_GPIO_MUXCFG_1);
    host.write8(R_AX_GPIO_MUXCFG_1, mux & !0x4 | 0x2);
    Ok(())
}

/// `R_BTC_BT_COEX_MSK_TABLE` (rtw8851b.c:2245).
const R_BTC_BT_COEX_MSK_TABLE: u32 = 0xDA30;
/// `B_BTC_PRI_MASK_TX_RESP_V1` (rtw8851b.c:2246).
const B_BTC_PRI_MASK_TX_RESP_V1: u32 = 0x8;
/// `R_AX_WL_PRI_MSK` (rtw8851b.c:2249).
const R_AX_WL_PRI_MSK: u32 = 0xDA10;
/// `B_AX_PTA_WL_PRI_MASK_BCNQ` (rtw8851b.c:2250).
const B_AX_PTA_WL_PRI_MASK_BCNQ: u32 = 0x0100;
/// `R_BTC_BREAK_TABLE` (rtw8851b.c:2231).
const R_BTC_BREAK_TABLE: u32 = 0xDA2C;
/// `BTC_BREAK_PARAM` (reg.h:3671).
const BTC_BREAK_PARAM: u32 = 0xF0FF_FFFF;
/// `B_AX_BT_CNT_RST | B_AX_STATIS_BT_EN` (rtw8851b.c:2234).
const BT_CNT_BITS: u32 = 0x0001_0004;

/// `rtw89_mac_cfg_gnt` (mac.c:6501) pour `_set_gnt(BTC_PHY_ALL,
/// BTC_GNT_SW_HI, BTC_GNT_SW_LO, …)` (coex.c:3942) : sur les deux bandes,
/// GNT_WL forcé à 1 et GNT_BT forcé à 0 par logiciel. Bande 0 :
/// `GNT_WL_RFC_S0_SW_VAL | GNT_WL_BB_S0_SW_VAL` (0x2200),
/// `GNT_WL_RFC_S0_SW_CTRL | GNT_WL_BB_S0_SW_CTRL` (0x1100),
/// `GNT_BT_RFC_S0_SW_CTRL | GNT_BT_BB_S0_SW_CTRL` (0x4400) ; bande 1 : les
/// mêmes en S1, seize bits plus haut.
pub const GNT_WL_ONLY: u32 = 0x7700_7700;
/// `R_AX_SYS_SDIO_CTRL + 3` (mac.c:6650).
const R_AX_SYS_SDIO_CTRL_3: u32 = 0x73;
/// `BIT(2)` : le Wi-Fi tient le PTA (mac.c:6652).
const CTRL_PATH_WL: u8 = 0x4;
/// `R_AX_BT_PLT` (mac.c:6603).
const R_AX_BT_PLT: u32 = 0xC67C;
/// `B_AX_TX_PLT_GNT_WL | B_AX_RX_PLT_GNT_WL | B_AX_PLT_EN` (mac.c:6604-6612),
/// `_set_bt_plut(BTC_PLT_GNT_WL, BTC_PLT_GNT_WL)` (coex.c:5905).
const PLT_GNT_WL: u16 = 0x0111;

/// Règle la coexistence Bluetooth et donne l'antenne au Wi-Fi, comme
/// Linux : `rtw8851b_btc_init_cfg` (rtw8851b.c:2178) sans ses écritures
/// RF, puis `_set_ant(FC_EXEC, BTC_PHY_ALL, BTC_ANT_WONLY)` (coex.c:5936),
/// c'est-à-dire `_action_wl_only` (coex.c:6048).
///
/// # Errors
///
/// [`Error::Absent`] sans carte ; [`Error::Timeout`] si le canal LTE ne se
/// dit pas prêt en 50 ms ; [`Error::Corrupt`] si la CMAC ne se dit pas en
/// marche.
pub fn coex_wifi<H: Host>(host: &mut H) -> Result<(), Error> {
    // rtw8851b_btc_init_cfg (rtw8851b.c:2178).
    coex_init(host)?;
    // btc_set_wl_pri : BTC_PRI_MASK_TX_RESP puis BTC_PRI_MASK_BEACON
    // (rtw8851b.c:2238).
    set32(host, R_BTC_BT_COEX_MSK_TABLE, B_BTC_PRI_MASK_TX_RESP_V1)?;
    set32(host, R_AX_WL_PRI_MSK, B_AX_PTA_WL_PRI_MASK_BCNQ)?;
    // Les masques TRX des chemins RF (RR_WLSEL, RR_LUTWE,
    // rtw8851b_set_trx_mask) demandent l'accès RF : non portés ici.
    host.write32(R_BTC_BREAK_TABLE, BTC_BREAK_PARAM);
    set32(host, R_AX_CSR_MODE, BT_CNT_BITS)?;
    // _set_ant(BTC_ANT_WONLY) : _set_gnt, puis cfg_ctrl_path(BTC_CTRL_BY_WL),
    // puis _set_bt_plut.
    write_lte(host, R_AX_LTE_SW_CFG_1, GNT_WL_ONLY)?;
    let path = mac_read8(host, R_AX_SYS_SDIO_CTRL_3);
    host.write8(R_AX_SYS_SDIO_CTRL_3, path | CTRL_PATH_WL);
    // rtw89_mac_cfg_plt_ax (mac.c:6594), bande 0.
    check_cmac(host)?;
    host.write16(R_AX_BT_PLT, PLT_GNT_WL);
    Ok(())
}
