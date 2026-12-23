// SPDX-License-Identifier: BSD-3-Clause
// Portage de fw.c du pilote rtw89 de Linux (rtw89_hw_scan_add_chan,
// rtw89_fw_h2c_scan_list_offload_ax, rtw89_fw_h2c_scan_offload_ax), sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Le balayage délégué au micrologiciel : la liste des canaux et l'ordre
//! de départ. Ce que disent les balises est dans
//! [`quartz_80211::networks`].

use crate::channel::Band;

/// Taille d'un élément de la liste des canaux (`RTW89_MAC_CHINFO_SIZE`).
pub const CHANNEL_ENTRY: usize = 28;
/// Taille de l'ordre de balayage (`struct rtw89_h2c_scanofld`).
pub const SCAN_ORDER: usize = 28;
/// Temps passé sur chaque canal, en ms (`RTW89_DFS_CHAN_TIME`). Linux
/// ne le donne qu'aux canaux passifs et reste 45 ms
/// (`RTW89_CHANNEL_TIME`) là où il envoie des requêtes de sonde ; ce
/// pilote n'en envoie pas, il écoute donc partout un intervalle de
/// balise entier (102,4 ms).
const PASSIVE_CHANNEL_TIME: u8 = 105;
/// Attente minimale sur un canal passif (`RTW89_DWELL_TIME`).
const DWELL_TIME: u8 = 20;
/// Aucun paquet délesté (`RTW89_SCANOFLD_PKT_NONE`).
const PKT_NONE: u8 = 0xFF;
/// Prévenir de tout (`RTW89_SCANOFLD_DEBUG_MASK`).
const NOTIFY_ALL: u32 = 0x1F;

/// Les canaux balayés, tous écoutés sans émettre : 2,4 GHz de 1 à 13,
/// puis 5 GHz (36-64, 100-144, 149-165).
pub const CHANNELS: [u8; 38] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, //
    36, 40, 44, 48, 52, 56, 60, 64, //
    100, 104, 108, 112, 116, 120, 124, 128, 132, 136, 140, 144, //
    149, 153, 157, 161, 165,
];

/// Écrit l'élément de la liste pour un canal écouté sans émettre
/// (`rtw89_hw_scan_add_chan` en passif, `rtw89_h2c_chinfo_elem`).
#[must_use]
pub fn channel_entry(channel: u8) -> [u8; CHANNEL_ENTRY] {
    let band = Band::of(channel);
    let (period, dwell, dfs) = match band {
        Band::Band2G => (PASSIVE_CHANNEL_TIME, 0, false),
        Band::Band5G => (
            PASSIVE_CHANNEL_TIME,
            DWELL_TIME,
            (52..=144).contains(&channel),
        ),
    };
    let w0 = u32::from(period)
        | u32::from(dwell) << 8
        | u32::from(channel) << 16
        | u32::from(channel) << 24;
    let w1 = NOTIFY_ALL << 3
        | 1 << 12
        | 1 << 13
        | u32::from(matches!(band, Band::Band5G)) << 14
        | u32::from(PKT_NONE) << 16
        | u32::from(dfs) << 24;
    let pkts = u32::from_le_bytes([PKT_NONE; 4]);
    let mut out = [0u8; CHANNEL_ENTRY];
    for (chunk, word) in out.chunks_exact_mut(4).zip([w0, w1, pkts, pkts]) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// L'ordre de balayage (`rtw89_fw_h2c_scan_offload_ax`) : départ
/// immédiat, une seule fois, fin annoncée, sans requête de sonde, sur le
/// macid 0, port 0, bande MAC 0 ; `start` faux l'arrête.
#[must_use]
pub fn scan_order(start: bool) -> [u8; SCAN_ORDER] {
    let w0 = u32::from(start) << 20;
    let w1 = 1 | u32::from(PKT_NONE) << 24;
    let mut out = [0u8; SCAN_ORDER];
    for (chunk, word) in out.chunks_exact_mut(4).zip([w0, w1]) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    out
}
