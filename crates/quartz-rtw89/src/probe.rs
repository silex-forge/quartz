// SPDX-License-Identifier: BSD-3-Clause
// Portage de rtw89_fw_h2c_add_pkt_offload, rtw89_fw_h2c_del_pkt_offload,
// rtw89_hw_scan_update_probe_req, rtw89_append_probe_req_ie,
// rtw89_hw_scan_add_chan_ax, rtw89_hw_scan_prep_chan_list_ax et
// rtw89_fw_h2c_scan_list_offload_ax (fw.c), de
// rtw89_mac_c2h_pkt_ofld_rsp (mac.c) et de rtw89_init_ht_cap (core.c), du
// pilote rtw89 de Linux, sous « GPL-2.0 OR BSD-3-Clause », pris ici sous
// BSD-3-Clause ; la requête de sonde suit ce que mac80211 construit
// (ieee80211_probereq_get, ieee80211_build_preq_ies_band), réécrit ici
// depuis la norme IEEE 802.11.
// Copyright(c) 2019-2026 Realtek Corporation
//! Le balayage actif : les requêtes de sonde que le micrologiciel émet
//! lui-même, déposées chez lui par délestage de paquets
//! (`H2C_FUNC_PACKET_OFLD`), et les éléments de la liste des canaux qui
//! les désignent.

use crate::channel::Band;
use crate::rx::C2h;
use crate::scan::{CHANNEL_ENTRY, CHANNELS};
use crate::{Error, h2c};
use core::fmt;
use quartz_wire::discreet::Bytes;

/// `H2C_FUNC_PACKET_OFLD` (fw.h:4843), classe `H2C_CL_MAC_FW_OFLD`.
pub const FUNC_PACKET_OFLD: u8 = 0x1;
/// `RTW89_PKT_OFLD_OP_ADD`, `RTW89_PKT_OFLD_OP_DEL` (fw.h:217).
pub const PKT_OFLD_OP_ADD: u8 = 0;
/// Retrait d'un paquet.
pub const PKT_OFLD_OP_DEL: u8 = 1;
/// Numéros des requêtes de sonde 2,4 et 5 GHz : les premiers que donne
/// `rtw89_core_acquire_bit_map` sur une carte qui n'a rien délesté.
pub const PROBE_ID_2G: u8 = 0;
/// Requête de sonde 5 GHz.
pub const PROBE_ID_5G: u8 = 1;

/// `RTW89_MAC_C2H_CLASS_OFLD` et `RTW89_MAC_C2H_FUNC_PKT_OFLD_RSP`
/// (mac.h:409, mac.h:476).
const C2H_CLASS_OFLD: u8 = 1;
const C2H_FUNC_PKT_OFLD_RSP: u8 = 2;

/// Temps sur un canal (`RTW89_CHANNEL_TIME`), sur un canal DFS ou passif
/// (`RTW89_DFS_CHAN_TIME`), et écoute avant d'émettre sur ce dernier
/// (`RTW89_DWELL_TIME`), en ms (fw.h:330).
const CHANNEL_TIME: u8 = 45;
const DFS_CHAN_TIME: u8 = 105;
const DWELL_TIME: u8 = 20;
/// `RTW89_SCANOFLD_DEBUG_MASK`, `RTW89_SCANOFLD_PKT_NONE`.
const NOTIFY_ALL: u32 = 0x1F;
const PKT_NONE: u32 = 0xFF;

/// Octets les plus nombreux d'une requête de sonde (2,4 GHz) : en-tête de
/// gestion, SSID vide, débits, débits étendus, capacités HT.
pub const PROBE_MAX: usize = 24 + 2 + 10 + 6 + 28;

/// Débits de la RTL8851B (`rtw89_bitrates`, core.c:153), en unités de
/// 500 kb/s, sans le bit « de base » (mac80211 ne le met pas dans une
/// requête de sonde) : 1, 2, 5,5, 11, puis 6 à 54 Mb/s.
const RATES_2G: [u8; 8] = [0x02, 0x04, 0x0B, 0x16, 0x0C, 0x12, 0x18, 0x24];
const EXT_RATES_2G: [u8; 4] = [0x30, 0x48, 0x60, 0x6C];
const RATES_5G: [u8; 8] = [0x0C, 0x12, 0x18, 0x24, 0x30, 0x48, 0x60, 0x6C];

/// L'élément « capacités HT » de `rtw89_init_ht_cap` (core.c:6063) pour
/// une chaîne : SGI 20 et 40, LDPC, 20/40 MHz, DSSS/CCK 40, émission et
/// réception STBC (un flux), A-MSDU de 7935 octets ; A-MPDU de 64 Ko sans
/// espacement ; MCS 0 à 7 et 32, 150 Mb/s au plus ; débits d'émission
/// définis.
const HT_CAP: [u8; 28] = [
    45, 26, // élément 45, 26 octets
    0xE3, 0x19, // capacités : 0x19E3
    0x03, // paramètres A-MPDU
    0xFF, 0, 0, 0, 0x01, 0, 0, 0, 0, 0, // masque MCS reçus
    150, 0, // débit reçu le plus haut
    0x01, 0, 0, 0, // débits d'émission définis
    0, 0, // capacités étendues
    0, 0, 0, 0, // formation de faisceau
    0, // sélection d'antenne
];

/// Une requête de sonde.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    bytes: [u8; PROBE_MAX],
    len: usize,
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frame")
            .field("bytes", &Bytes(self.len))
            .finish()
    }
}

impl Frame {
    /// Les octets de la trame.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or(&[])
    }

    fn push(&mut self, part: &[u8]) {
        let end = self.len.saturating_add(part.len());
        if let Some(slot) = self.bytes.get_mut(self.len..end) {
            slot.copy_from_slice(part);
            self.len = end;
        }
    }
}

/// La requête de sonde générique de `band`, émise depuis `mac`
/// (`rtw89_hw_scan_update_probe_req` pour la requête de mac80211 à SSID
/// vide) : en-tête de gestion (sous-type 4, destination et BSSID de
/// diffusion), SSID vide, débits de la bande, débits étendus en 2,4 GHz,
/// capacités HT.
///
/// Écart : mac80211 ajoute aussi les capacités VHT (5 GHz), HE et les
/// capacités étendues ; elles sont omises, la trame reste valide.
#[must_use]
pub fn probe_request(mac: [u8; 6], band: Band) -> Frame {
    let mut frame = Frame {
        bytes: [0; PROBE_MAX],
        len: 0,
    };
    frame.push(&[0x40, 0x00, 0x00, 0x00]);
    frame.push(&[0xFF; 6]);
    frame.push(&mac);
    frame.push(&[0xFF; 6]);
    frame.push(&[0x00, 0x00]);
    frame.push(&[0, 0]);
    match band {
        Band::Band2G => {
            frame.push(&[1, 8]);
            frame.push(&RATES_2G);
            frame.push(&[50, 4]);
            frame.push(&EXT_RATES_2G);
        }
        Band::Band5G => {
            frame.push(&[1, 8]);
            frame.push(&RATES_5G);
        }
    }
    frame.push(&HT_CAP);
    frame
}

/// Le contenu fixe d'une commande de délestage (`H2C_LEN_PKT_OFLD`) :
/// numéro du paquet, opération, longueur de la trame qui suit.
///
/// # Errors
///
/// [`Error::Unsupported`] pour une trame de plus de 65 535 octets.
pub fn pkt_ofld_command(id: u8, op: u8, len: usize) -> Result<[u8; 4], Error> {
    let len = u16::try_from(len).map_err(|_| Error::Unsupported)?;
    let word = u32::from(id) | u32::from(op & 0x7) << 8 | u32::from(len) << 16;
    Ok(word.to_le_bytes())
}

/// Une réponse de délestage (`struct rtw89_c2h_pkt_ofld_rsp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PktOfld {
    /// Numéro du paquet.
    pub id: u8,
    /// Opération.
    pub op: u8,
    /// Longueur gardée ; 0 dit que l'opération a échoué.
    pub len: u16,
}

/// Lit une réponse de délestage (`rtw89_mac_c2h_pkt_ofld_rsp`,
/// mac.c:5592) ; `None` pour un autre message.
#[must_use]
pub fn pkt_ofld_rsp(c2h: &C2h<'_>) -> Option<PktOfld> {
    if (c2h.cat, c2h.class, c2h.func) != (h2c::CAT_MAC, C2H_CLASS_OFLD, C2H_FUNC_PKT_OFLD_RSP) {
        return None;
    }
    let w2: [u8; 4] = c2h.body.get(..4)?.try_into().ok()?;
    let [id, op, len0, len1] = w2;
    Some(PktOfld {
        id,
        op: op & 0x7,
        len: u16::from_le_bytes([len0, len1]),
    })
}

/// Vrai pour un canal DFS, sur lequel il faut entendre une balise avant
/// d'émettre (52 à 144).
#[must_use]
pub const fn dfs(channel: u8) -> bool {
    matches!(channel, 52..=144)
}

/// L'élément de la liste pour un canal balayé activement avec la sonde
/// `probe` (`rtw89_hw_scan_prep_chan_list_ax` puis
/// `rtw89_hw_scan_add_chan_ax`, fw.c:10191, un SSID générique) : 45 ms,
/// une sonde, émission, données suspendues, 20 MHz ; un canal DFS
/// (`RTW89_CHAN_DFS`) garde la sonde mais passe à 105 ms au moins, avec
/// 20 ms d'écoute avant d'émettre. Les numéros de paquet inutilisés valent
/// 0 (structure remise à zéro par Linux).
#[must_use]
pub fn active_entry(channel: u8, probe: u8) -> [u8; CHANNEL_ENTRY] {
    let band = Band::of(channel);
    let (period, dwell) = if dfs(channel) {
        (CHANNEL_TIME.max(DFS_CHAN_TIME), DWELL_TIME)
    } else {
        (CHANNEL_TIME, 0)
    };
    let w0 = u32::from(period)
        | u32::from(dwell) << 8
        | u32::from(channel) << 16
        | u32::from(channel) << 24;
    let w1 = NOTIFY_ALL << 3
        | 1 << 8 // num_pkt
        | 1 << 12 // tx_pkt
        | 1 << 13 // pause_data
        | u32::from(matches!(band, Band::Band5G)) << 14
        | PKT_NONE << 16 // probe_id
        | u32::from(dfs(channel)) << 24;
    let w2 = u32::from(probe);
    let mut out = [0u8; CHANNEL_ENTRY];
    for (chunk, word) in out.chunks_exact_mut(4).zip([w0, w1, w2, 0]) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// Le numéro de la sonde de la bande de `channel`.
#[must_use]
pub const fn probe_id(channel: u8) -> u8 {
    match Band::of(channel) {
        Band::Band2G => PROBE_ID_2G,
        Band::Band5G => PROBE_ID_5G,
    }
}

/// La liste des canaux du balayage actif (`struct rtw89_h2c_chinfo`) :
/// tous les [`CHANNELS`], chacun avec la sonde de sa bande.
///
/// # Errors
///
/// [`Error::Corrupt`] si la liste ne tient pas dans ses champs.
pub fn active_channel_list() -> Result<[u8; 4 + CHANNEL_ENTRY * CHANNELS.len()], Error> {
    let mut list = [0u8; 4 + CHANNEL_ENTRY * CHANNELS.len()];
    let count = u8::try_from(CHANNELS.len()).map_err(|_| Error::Corrupt)?;
    let words = u8::try_from(CHANNEL_ENTRY / 4).map_err(|_| Error::Corrupt)?;
    for (at, byte) in list.iter_mut().zip([count, words, 0, 0]) {
        *at = byte;
    }
    if let Some(entries) = list.get_mut(4..) {
        for (chunk, channel) in entries.chunks_exact_mut(CHANNEL_ENTRY).zip(CHANNELS) {
            chunk.copy_from_slice(&active_entry(channel, probe_id(channel)));
        }
    }
    Ok(list)
}
