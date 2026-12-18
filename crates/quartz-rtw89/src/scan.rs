// SPDX-License-Identifier: BSD-3-Clause
// Portage de fw.c du pilote rtw89 de Linux (rtw89_hw_scan_add_chan,
// rtw89_fw_h2c_scan_list_offload_ax, rtw89_fw_h2c_scan_offload_ax) et de
// core.c (rtw89_core_rx_freq_from_ie), sous « GPL-2.0 OR BSD-3-Clause »,
// pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Le balayage délégué au micrologiciel : la liste des canaux, l'ordre de
//! départ, et ce qu'on tire des balises et des réponses de sonde.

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

/// Une bande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    /// 2,4 GHz.
    Ghz2,
    /// 5 GHz.
    Ghz5,
}

impl Band {
    /// La bande d'un canal (numéros de 1 à 14 : 2,4 GHz).
    #[must_use]
    pub const fn of(channel: u8) -> Self {
        if channel <= 14 {
            Self::Ghz2
        } else {
            Self::Ghz5
        }
    }
}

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
        Band::Ghz2 => (PASSIVE_CHANNEL_TIME, 0, false),
        Band::Ghz5 => (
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
        | u32::from(matches!(band, Band::Ghz5)) << 14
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

/// Longueur la plus grande d'un nom de réseau.
pub const SSID_MAX: usize = 32;

/// Sécurité annoncée par un réseau.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// Ouvert.
    Open,
    /// Chiffré sans élément RSN (WEP ou WPA1).
    Legacy,
    /// Élément RSN présent (WPA2 ou WPA3).
    Rsn,
}

/// Un réseau vu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Network {
    /// Adresse du point d'accès.
    pub bssid: [u8; 6],
    /// Nom, sur `ssid_len` octets (0 : réseau caché).
    pub ssid: [u8; SSID_MAX],
    /// Longueur du nom.
    pub ssid_len: u8,
    /// Canal annoncé, ou celui de l'écoute.
    pub channel: u8,
    /// Signal en dBm, s'il est connu.
    pub signal: Option<i8>,
    /// Sécurité.
    pub security: Security,
}

impl Network {
    /// Le nom.
    #[must_use]
    pub fn ssid(&self) -> &[u8] {
        self.ssid.get(..usize::from(self.ssid_len)).unwrap_or(&[])
    }
}

/// Lit une balise ou une réponse de sonde (en-tête de gestion de 24
/// octets, puis horodatage, intervalle, capacités et éléments) ;
/// `listening` est le canal qu'écoutait la carte. `None` pour toute autre
/// trame ou une trame mal formée.
#[must_use]
pub fn network(frame: &[u8], listening: u8) -> Option<Network> {
    let fc = u16::from_le_bytes([*frame.first()?, *frame.get(1)?]);
    let kind = (fc >> 2) & 0x3;
    let subtype = (fc >> 4) & 0xF;
    if kind != 0 || !(subtype == 8 || subtype == 5) {
        return None;
    }
    let bssid: [u8; 6] = frame.get(16..22)?.try_into().ok()?;
    let capabilities = u16::from_le_bytes([*frame.get(34)?, *frame.get(35)?]);
    let mut found = Network {
        bssid,
        ssid: [0; SSID_MAX],
        ssid_len: 0,
        channel: listening,
        signal: None,
        security: if capabilities & 0x10 != 0 {
            Security::Legacy
        } else {
            Security::Open
        },
    };
    let mut elements = frame.get(36..)?;
    let mut ds = None;
    let mut ht = None;
    while let [id, len, rest @ ..] = elements {
        let value = rest.get(..usize::from(*len))?;
        match id {
            0 => {
                let ssid = found.ssid.get_mut(..value.len())?;
                ssid.copy_from_slice(value);
                found.ssid_len = *len;
            }
            3 => ds = value.first().copied(),
            48 if found.security != Security::Open => found.security = Security::Rsn,
            61 => ht = value.first().copied(),
            _ => {}
        }
        elements = rest.get(usize::from(*len)..)?;
    }
    if let Some(channel) = ds.or(ht).filter(|channel| *channel != 0) {
        found.channel = channel;
    }
    Some(found)
}

/// Réseaux gardés au plus par [`Networks`].
pub const NETWORKS_MAX: usize = 64;

/// Les réseaux vus pendant un balayage, un par point d'accès, avec le
/// meilleur signal entendu ; au-delà de [`NETWORKS_MAX`], les nouveaux
/// sont comptés et perdus.
#[derive(Debug, Clone)]
pub struct Networks {
    seen: [Option<Network>; NETWORKS_MAX],
    len: usize,
    lost: u32,
}

impl Default for Networks {
    fn default() -> Self {
        Self::new()
    }
}

impl Networks {
    /// Aucun réseau.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            seen: [None; NETWORKS_MAX],
            len: 0,
            lost: 0,
        }
    }

    /// Ajoute `network`, ou met à jour le point d'accès déjà vu : signal le
    /// plus fort, et nom s'il était caché.
    pub fn add(&mut self, network: Network) {
        let known = self
            .seen
            .iter_mut()
            .flatten()
            .find(|known| known.bssid == network.bssid);
        if let Some(known) = known {
            if network.signal > known.signal {
                known.signal = network.signal;
                known.channel = network.channel;
            }
            if known.ssid_len == 0 {
                known.ssid = network.ssid;
                known.ssid_len = network.ssid_len;
            }
            return;
        }
        match self.seen.get_mut(self.len) {
            Some(slot) => {
                *slot = Some(network);
                self.len = self.len.saturating_add(1);
            }
            None => self.lost = self.lost.saturating_add(1),
        }
    }

    /// Les réseaux, dans l'ordre où ils ont été vus.
    pub fn iter(&self) -> impl Iterator<Item = &Network> {
        self.seen.iter().flatten()
    }

    /// Nombre de réseaux gardés.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Vrai sans aucun réseau.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Points d'accès perdus faute de place.
    #[must_use]
    pub const fn lost(&self) -> u32 {
        self.lost
    }
}
