// SPDX-License-Identifier: BSD-3-Clause
// Tiré de quartz-rtw89 (scan.rs), dont la lecture du canal porte
// rtw89_core_rx_freq_from_ie (core.c de rtw89, « GPL-2.0 OR BSD-3-Clause »,
// pris ici sous BSD-3-Clause).
// Copyright(c) 2019-2026 Realtek Corporation
//! Ce qu'une balise ou une réponse de sonde dit d'un réseau, et la liste
//! des réseaux d'un balayage.

use core::fmt;

use crate::discreet::{Bytes, Masked};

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

/// Débits gardés d'un réseau, au plus (éléments 1 et 50).
pub const RATES_MAX: usize = 16;

/// Ce que dit l'élément RSN d'un réseau.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rsn {
    /// Clé partagée (AKM 2) : WPA2-Personnel.
    pub psk: bool,
    /// SAE (AKM 8) : WPA3-Personnel.
    pub sae: bool,
    /// 802.1X (AKM 1) : entreprise.
    pub eap: bool,
    /// CCMP-128 pour le groupe et parmi les chiffrements de la paire.
    pub ccmp: bool,
}

/// Suite de l'IEEE (00-0F-AC) de type `kind`.
const fn suite(kind: u8) -> [u8; 4] {
    [0x00, 0x0f, 0xac, kind]
}

/// Lit le contenu d'un élément RSN (802.11-2020, 9.4.2.24) ; les champs
/// absents prennent leur valeur par défaut (CCMP, 802.1X). `None` pour une
/// version autre que 1 ou une liste tronquée.
#[must_use]
pub fn rsn(value: &[u8]) -> Option<Rsn> {
    let (version, rest) = value.split_first_chunk::<2>()?;
    if *version != [1, 0] {
        return None;
    }
    let ccmp = suite(4);
    let (group, rest) = match rest.split_first_chunk::<4>() {
        Some((group, rest)) => (*group, rest),
        None if rest.is_empty() => (ccmp, rest),
        None => return None,
    };
    let (pairwise_ccmp, rest) = match list(rest)? {
        Some((suites, rest)) => (suites.contains(&ccmp), rest),
        None => (true, rest),
    };
    let mut found = Rsn {
        psk: false,
        sae: false,
        eap: false,
        ccmp: group == ccmp && pairwise_ccmp,
    };
    match list(rest)? {
        Some((suites, _)) => {
            for akm in suites {
                found.eap |= *akm == suite(1);
                found.psk |= *akm == suite(2);
                found.sae |= *akm == suite(8);
            }
        }
        None => found.eap = true,
    }
    Some(found)
}

/// Une liste de suites (compte sur 2 octets puis 4 octets par suite) :
/// `Some(None)` si elle est absente, `None` si elle est tronquée.
#[allow(clippy::type_complexity)]
fn list(bytes: &[u8]) -> Option<Option<(&[[u8; 4]], &[u8])>> {
    let Some((count, rest)) = bytes.split_first_chunk::<2>() else {
        return bytes.is_empty().then_some(None);
    };
    let count = usize::from(u16::from_le_bytes(*count));
    let len = count.checked_mul(4)?;
    let (suites, rest) = rest.split_at_checked(len)?;
    let (suites, tail) = suites.as_chunks::<4>();
    tail.is_empty().then_some(Some((suites, rest)))
}

/// Un réseau vu.
#[derive(Clone, Copy, PartialEq, Eq)]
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
    /// L'élément RSN lu, s'il y en a un.
    pub rsn: Option<Rsn>,
    /// Débits annoncés (éléments 1 puis 50, bit « de base » compris), sur
    /// `rates_len` octets.
    pub rates: [u8; RATES_MAX],
    /// Nombre de débits.
    pub rates_len: u8,
    /// Le point d'accès fait du WMM (élément 221 de Microsoft, type 2).
    pub wmm: bool,
    /// Intervalle des balises, en unités de 1 024 µs.
    pub beacon_int: u16,
    /// Période DTIM (élément TIM), 1 à défaut.
    pub dtim_period: u8,
}

impl fmt::Debug for Network {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Network")
            .field("bssid", &Masked::of(self.bssid))
            .field("ssid", &Bytes(self.ssid().len()))
            .field("ssid_len", &self.ssid_len)
            .field("channel", &self.channel)
            .field("signal", &self.signal)
            .field("security", &self.security)
            .field("rsn", &self.rsn)
            .field("rates", &self.rates())
            .field("rates_len", &self.rates_len)
            .field("wmm", &self.wmm)
            .field("beacon_int", &self.beacon_int)
            .field("dtim_period", &self.dtim_period)
            .finish()
    }
}

impl Network {
    /// Un réseau sans rien : base des constructions.
    pub const EMPTY: Self = Self {
        bssid: [0; 6],
        ssid: [0; SSID_MAX],
        ssid_len: 0,
        channel: 0,
        signal: None,
        security: Security::Open,
        rsn: None,
        rates: [0; RATES_MAX],
        rates_len: 0,
        wmm: false,
        beacon_int: 0,
        dtim_period: 1,
    };

    /// Les débits annoncés.
    #[must_use]
    pub fn rates(&self) -> &[u8] {
        self.rates.get(..usize::from(self.rates_len)).unwrap_or(&[])
    }

    fn add_rates(&mut self, rates: &[u8]) {
        for rate in rates {
            if let Some(slot) = self.rates.get_mut(usize::from(self.rates_len)) {
                *slot = *rate;
                self.rates_len = self.rates_len.saturating_add(1);
            }
        }
    }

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
    let beacon_int = u16::from_le_bytes([*frame.get(32)?, *frame.get(33)?]);
    let capabilities = u16::from_le_bytes([*frame.get(34)?, *frame.get(35)?]);
    let mut found = Network {
        bssid,
        channel: listening,
        security: if capabilities & 0x10 != 0 {
            Security::Legacy
        } else {
            Security::Open
        },
        beacon_int,
        ..Network::EMPTY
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
            1 | 50 => found.add_rates(value),
            3 => ds = value.first().copied(),
            5 => {
                if let Some(period) = value.get(1).filter(|period| **period != 0) {
                    found.dtim_period = *period;
                }
            }
            48 if found.security != Security::Open => {
                found.security = Security::Rsn;
                found.rsn = rsn(value);
            }
            221 if value.get(..5) == Some(&[0x00, 0x50, 0xf2, 2, 0])
                || value.get(..5) == Some(&[0x00, 0x50, 0xf2, 2, 1]) =>
            {
                found.wmm = true;
            }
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
