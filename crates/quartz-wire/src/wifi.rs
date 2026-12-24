//! Ce qu'une carte Wi-Fi ajoute au protocole des trames
//! ([`crate::frames`]) : la forme des réseaux vus au balayage dans la
//! fenêtre, les sécurités et les états de l'association.
//!
//! Un réseau occupe [`BSS_BYTES`] octets :
//!
//! | Octets | Champ |
//! |---|---|
//! | 0..6 | BSSID |
//! | 6 | longueur du SSID (0 à 32) |
//! | 7..39 | SSID, complété de zéros |
//! | 39..41 | canal, petit-boutiste |
//! | 41 | signal en dBm (signé) |
//! | 42 | sécurité ([`Security`]) |
//! | 43..48 | zéros |
//!
//! Un enregistrement qui ne respecte pas cette forme (SSID trop long,
//! octets de bourrage non nuls, sécurité inconnue) est refusé des deux
//! côtés.

use core::fmt;

use crate::discreet::{Bytes, Masked};

/// Octets d'un réseau dans la fenêtre.
pub const BSS_BYTES: usize = 48;
/// Réseaux d'un balayage, au plus : un pilote n'en annonce pas davantage,
/// un client refuse une annonce qui dépasse.
pub const NETWORKS_MAX: usize = 64;
/// Octets d'un SSID au plus.
pub const SSID_MAX: usize = 32;
/// Octets d'une clé CCMP (clé temporelle de la paire ou du groupe).
pub const CCMP_KEY_BYTES: u64 = 16;

/// Sécurité annoncée par un réseau.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// Ouvert.
    Open = 0,
    /// WEP ou WPA de première génération : chiffré, sans RSN utilisable.
    Wep = 1,
    /// WPA2-Personnel : RSN, clé partagée, CCMP pour la paire et le groupe.
    Wpa2Personal = 2,
    /// WPA3-Personnel (SAE) seulement.
    Wpa3Personal = 3,
    /// 802.1X, ou un RSN que ce pilote ne classe pas.
    Enterprise = 4,
}

impl Security {
    /// La sécurité de code `code`.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::Open,
            1 => Self::Wep,
            2 => Self::Wpa2Personal,
            3 => Self::Wpa3Personal,
            4 => Self::Enterprise,
            _ => return None,
        })
    }
}

/// Un réseau vu au balayage.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Bss {
    /// Adresse du point d'accès.
    pub bssid: [u8; 6],
    /// SSID, les `ssid_len` premiers octets comptent.
    pub ssid: [u8; SSID_MAX],
    /// Longueur du SSID.
    pub ssid_len: u8,
    /// Canal.
    pub channel: u16,
    /// Signal, en dBm.
    pub signal_dbm: i8,
    /// Sécurité.
    pub security: Security,
}

impl fmt::Debug for Bss {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bss")
            .field("bssid", &Masked::of(self.bssid))
            .field("ssid", &Bytes(self.ssid().len()))
            .field("ssid_len", &self.ssid_len)
            .field("channel", &self.channel)
            .field("signal_dbm", &self.signal_dbm)
            .field("security", &self.security)
            .finish()
    }
}

impl Bss {
    /// Le SSID.
    #[must_use]
    pub fn ssid(&self) -> &[u8] {
        self.ssid
            .get(..usize::from(self.ssid_len))
            .unwrap_or(&self.ssid)
    }

    /// La forme de ce réseau dans la fenêtre.
    #[must_use]
    pub fn encode(&self) -> [u8; BSS_BYTES] {
        let mut out = [0; BSS_BYTES];
        let len = self.ssid_len.min(32);
        let [c0, c1] = self.channel.to_le_bytes();
        let [signal] = self.signal_dbm.to_le_bytes();
        let head = [len];
        let tail = [c0, c1, signal, self.security as u8];
        let fields = self
            .bssid
            .iter()
            .chain(&head)
            .chain(&self.ssid)
            .chain(&tail);
        for (at, byte) in out.iter_mut().zip(fields) {
            *at = *byte;
        }
        // Un SSID plus court que 32 octets ne garde rien au-delà.
        if let Some(rest) = out.get_mut(7_usize.saturating_add(usize::from(len))..39) {
            rest.fill(0);
        }
        out
    }

    /// Le réseau dont la forme est `bytes`, s'il est bien formé.
    #[must_use]
    pub fn decode(bytes: &[u8; BSS_BYTES]) -> Option<Self> {
        let (bssid, rest) = bytes.split_first_chunk::<6>()?;
        let (&ssid_len, rest) = rest.split_first()?;
        let (ssid, rest) = rest.split_first_chunk::<SSID_MAX>()?;
        let (channel, rest) = rest.split_first_chunk::<2>()?;
        let (&signal, rest) = rest.split_first()?;
        let (&security, padding) = rest.split_first()?;
        let len = usize::from(ssid_len);
        if len > SSID_MAX
            || padding.iter().any(|byte| *byte != 0)
            || ssid.get(len..)?.iter().any(|byte| *byte != 0)
        {
            return None;
        }
        Some(Self {
            bssid: *bssid,
            ssid: *ssid,
            ssid_len,
            channel: u16::from_le_bytes(*channel),
            signal_dbm: i8::from_le_bytes([signal]),
            security: Security::from_code(security)?,
        })
    }
}

/// État de l'association.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Association {
    /// Aucune.
    Idle = 0,
    /// Demandée, pas encore conclue.
    Pending = 1,
    /// Associé.
    Associated = 2,
    /// Refusée ou perdue.
    Failed = 3,
}

impl Association {
    /// L'état de code `code`.
    #[must_use]
    pub const fn from_code(code: u64) -> Option<Self> {
        Some(match code {
            0 => Self::Idle,
            1 => Self::Pending,
            2 => Self::Associated,
            3 => Self::Failed,
            _ => return None,
        })
    }
}
