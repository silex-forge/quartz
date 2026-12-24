// SPDX-License-Identifier: BSD-3-Clause
//! Ce qu'un pilote Wi-Fi peut écrire d'un réseau ou d'une trame : le
//! journal se lit dans le Terminal (essai sur matériel réel du
//! 2026-12-24).
//!
//! [`Seen`] et [`Eapol`] ne gardent que ce qui peut s'écrire : le module du
//! journal d'un service les reçoit, jamais le réseau ni la trame. D'un nom,
//! sa **longueur** ; d'une adresse, ses **trois premiers octets** ; d'une
//! trame, des compteurs et sa longueur.

pub use quartz_wire::discreet::{Bytes, Masked};
use quartz_wire::line::Line;

use crate::networks::{Network, Security};

/// Ce qui peut s'écrire d'un réseau entendu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    name_len: usize,
    access_point: Masked,
    channel: u8,
    signal: Option<i8>,
    security: Security,
}

impl Seen {
    /// Ce qui peut s'écrire de `network`.
    #[must_use]
    pub fn of(network: &Network) -> Self {
        Self {
            name_len: network.ssid().len(),
            access_point: Masked::of(network.bssid),
            channel: network.channel,
            signal: network.signal,
            security: network.security,
        }
    }

    /// Ajoute à `line` le réseau, au rang `rank` du balayage : `network 1:
    /// name of 6 bytes, aa:bb:cc:xx:xx:xx, channel 40, -69 dBm, rsn`.
    #[must_use]
    pub fn write(&self, line: Line, rank: usize) -> Line {
        let line = line
            .text(b"network ")
            .decimal(rank as u64)
            .text(b": name of ")
            .decimal(self.name_len as u64)
            .text(b" bytes, ")
            .address(self.access_point)
            .text(b", channel ")
            .decimal(u64::from(self.channel));
        match self.signal {
            Some(dbm) => line
                .text(if dbm < 0 { b", -" } else { b", " })
                .decimal(u64::from(dbm.unsigned_abs()))
                .text(b" dBm, "),
            None => line.text(b", signal unknown, "),
        }
        .text(match self.security {
            Security::Open => b"open",
            Security::Legacy => b"wep-or-wpa1",
            Security::Rsn => b"rsn",
        })
    }
}

/// Type EAPOL d'une trame de clé.
const EAPOL_KEY: u8 = 3;

/// Ce qui peut s'écrire d'une trame EAPOL : numéro de séquence 802.11, bit
/// de répétition et longueur ; pour une trame de **clé** seulement, les
/// informations de clé et le compteur de rejeu. Les autres (une réponse
/// d'identité 802.1X porte un nom d'utilisateur) n'ont pas ces deux-là.
/// Jamais une adresse, un aléa, un code d'intégrité ni des données de clé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Eapol {
    sequence: u16,
    retry: bool,
    key: Option<(u16, u64)>,
    len: usize,
}

impl Eapol {
    /// Ce qui peut s'écrire de la trame `frame` (802.11), `eth` la même en
    /// Ethernet.
    #[must_use]
    pub fn of(frame: &[u8], eth: &[u8]) -> Self {
        let be = |from: usize, len: usize| {
            eth.get(from..from.saturating_add(len)).map_or(0, |bytes| {
                bytes
                    .iter()
                    .fold(0_u64, |value, byte| value << 8 | u64::from(*byte))
            })
        };
        Self {
            sequence: match frame.get(22..24) {
                Some([low, high]) => u16::from_le_bytes([*low, *high]) >> 4,
                _ => 0,
            },
            retry: frame.get(1).is_some_and(|flags| flags >> 3 & 1 != 0),
            key: (eth.get(15) == Some(&EAPOL_KEY))
                .then(|| (u16::try_from(be(19, 2)).unwrap_or(0), be(23, 8))),
            len: eth.len(),
        }
    }

    /// Ajoute à `line` ` seq 5 retry 1 info 138 replay 7 len 113`, ou
    /// ` seq 5 retry 1 not a key len 33`.
    #[must_use]
    pub fn write(&self, line: Line) -> Line {
        let line = line
            .text(b" seq ")
            .decimal(u64::from(self.sequence))
            .text(b" retry ")
            .decimal(u64::from(self.retry));
        match self.key {
            Some((info, replay)) => line
                .text(b" info ")
                .decimal(u64::from(info))
                .text(b" replay ")
                .decimal(replay),
            None => line.text(b" not a key"),
        }
        .text(b" len ")
        .decimal(self.len as u64)
    }
}
