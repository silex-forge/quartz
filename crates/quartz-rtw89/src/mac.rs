// SPDX-License-Identifier: BSD-3-Clause
// Portage de mac.c et mac.h du pilote rtw89 de Linux
// (rtw89_mac_ctrl_hci_dma_trx, rtw89_mac_dmac_pre_init,
// rtw89_mac_dle_init en mode RTW89_QTA_DLFW, rtw89_mac_hfc_init) et des
// quotas de rtw8851b.c, sous « GPL-2.0 OR BSD-3-Clause », pris ici sous
// BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Les files de la MAC, préparées pour le téléchargement du micrologiciel :
//! fonctions DMA de la MAC, mémoire des paquets partagée entre les files
//! WDE et PLE avec les quotas du mode « téléchargement », contrôle de flux
//! du canal des commandes.

use crate::io::{clear32, poll32, set32};
use crate::{Error, Host, read32};

const HCI_FUNC_EN: u32 = 0x8380;
const DMAC_FUNC_EN: u32 = 0x8400;
const DMAC_CLK_EN: u32 = 0x8404;
const WDE_PKTBUF_CFG: u32 = 0x8C08;
const PLE_PKTBUF_CFG: u32 = 0x9008;
const WDE_INI_STATUS: u32 = 0x8D00;
const PLE_INI_STATUS: u32 = 0x9100;
const HCI_FC_CTRL: u32 = 0x8A00;
const CH_PAGE_CTRL: u32 = 0x8A04;

/// `HCI_TXDMA_EN | HCI_RXDMA_EN`.
const HCI_DMA_TRX: u32 = 0x3;
/// `MAC_FUNC_EN | DMAC_FUNC_EN | DISPATCHER_EN | PKT_BUF_EN`.
const DMAC_FUNCTIONS: u32 = 0x6044_0000;
/// `MAC_FUNC_EN | DMAC_FUNC_EN` : la MAC est en marche.
const MAC_ENABLED: u32 = 0x6000_0000;
/// `DISPATCHER_CLK_EN | AXIDMA_CLK_EN` (RTL8851B).
const DMAC_CLOCKS: u32 = 0x0004_0200;
/// `DLE_WDE_EN | DLE_PLE_EN`, et leurs horloges avec `AXIDMA_CLK_EN`.
const DLE_EN: u32 = 0x0480_0000;
const DLE_CLOCKS: u32 = 0x0480_0200;
/// Champs `PAGE_SEL`, `START_BOUND` et `FREE_PAGE_NUM` des mémoires.
const PKTBUF_FIELDS: u32 = 0x1FFF_3F03;
/// PLE : pages de 128 octets, début à 8 × 8 Kio, 64 pages liées.
const PLE_PKTBUF: u32 = 0x0040_0801;
/// `WDE_MGN_INI_RDY | WDE_Q_MGN_INI_RDY`.
const INI_RDY: u32 = 0x3;
/// Attente des files : 2 ms.
const INI_POLLS: u32 = 2000;
/// Quotas WDE (`wde_qt4`, minimum du processeur pris au mode SCC).
const WDE_QUOTAS: [(u32, u32); 4] = [(0x8C40, 0), (0x8C44, 0x30), (0x8C4C, 0), (0x8C50, 0)];
/// Quotas PLE (`ple_qt13`) : 16 pages de C2H, 48 de H2C.
const PLE_QUOTAS: [(u32, u32); 11] = [
    (0x9040, 0),
    (0x9044, 0),
    (0x9048, 0x0010_0010),
    (0x904C, 0x0030_0030),
    (0x9050, 0),
    (0x9054, 0),
    (0x9058, 0),
    (0x905C, 0),
    (0x9060, 0),
    (0x9064, 0),
    (0x9068, 0),
];
/// `HCI_FC_EN` et `HCI_FC_CH12_EN`.
const FC_EN: u32 = 0x1;
const FC_CH12_EN: u32 = 0x8;
/// `HCI_FC_CH12_FULL_COND`.
const FC_CH12_FULL_COND: u32 = 0xC00;
/// `PREC_PAGE_CH12` = 40 pages.
const CH12_PAGES: u32 = 0x0028_0000;

/// Valeurs que rend une MAC non alimentée.
const DEAD: [u32; 2] = [0xEAEA_EAEA, 0xDEAD_BEEF];

/// La MAC est-elle en marche (`rtw89_mac_check_mac_en`) ?
fn check_enabled<H: Host>(host: &mut H) -> Result<(), Error> {
    let value = read32(host, DMAC_FUNC_EN)?;
    if value & MAC_ENABLED != MAC_ENABLED || DEAD.contains(&value) {
        return Err(Error::Corrupt);
    }
    Ok(())
}

/// Prépare les files de la MAC au téléchargement
/// (`rtw89_mac_ctrl_hci_dma_trx(true)` puis `rtw89_mac_dmac_pre_init`).
///
/// # Errors
///
/// [`Error::Corrupt`] si la MAC n'est pas en marche ; [`Error::Timeout`]
/// si ses files ne se disent pas prêtes en 2 ms.
pub fn pre_init<H: Host>(host: &mut H) -> Result<(), Error> {
    set32(host, HCI_FUNC_EN, HCI_DMA_TRX)?;
    host.write32(DMAC_FUNC_EN, DMAC_FUNCTIONS);
    host.write32(DMAC_CLK_EN, DMAC_CLOCKS);

    // rtw89_mac_dle_init(RTW89_QTA_DLFW)
    check_enabled(host)?;
    clear32(host, DMAC_FUNC_EN, DLE_EN)?;
    set32(host, DMAC_CLK_EN, DLE_CLOCKS)?;
    let wde = read32(host, WDE_PKTBUF_CFG)?;
    host.write32(WDE_PKTBUF_CFG, wde & !PKTBUF_FIELDS);
    let ple = read32(host, PLE_PKTBUF_CFG)?;
    host.write32(PLE_PKTBUF_CFG, ple & !PKTBUF_FIELDS | PLE_PKTBUF);
    for (register, value) in WDE_QUOTAS.into_iter().chain(PLE_QUOTAS) {
        host.write32(register, value);
    }
    set32(host, DMAC_FUNC_EN, DLE_EN)?;
    poll32(host, WDE_INI_STATUS, INI_RDY, INI_RDY, INI_POLLS, 1)?;
    poll32(host, PLE_INI_STATUS, INI_RDY, INI_RDY, INI_POLLS, 1)?;

    // rtw89_mac_hfc_init(reset, !en, h2c_en)
    check_enabled(host)?;
    clear32(host, HCI_FC_CTRL, FC_EN | FC_CH12_EN)?;
    host.write32(CH_PAGE_CTRL, CH12_PAGES);
    clear32(host, HCI_FC_CTRL, FC_CH12_FULL_COND)?;
    let control = read32(host, HCI_FC_CTRL)?;
    host.write32(HCI_FC_CTRL, control & !FC_EN | FC_CH12_EN);
    Ok(())
}
