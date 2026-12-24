// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Parties tirées de quartz-rtw89, portées de rtw89 (core.c) sous
// « GPL-2.0 OR BSD-3-Clause », prises ici sous BSD-3-Clause ; le reste est
// écrit pour Silex d'après la norme 802.11 et ce que fait mac80211.
//! Logique pure 802.11 d'une station, commune aux pilotes Wi-Fi de Quartz
//! (RTL8851BE aujourd'hui, Intel AX211 ensuite).
//!
//! Rien ne touche une carte : ce qui est propre à une puce (capacités HT,
//! descripteurs, micrologiciel) reste dans la crate de son pilote.
//!
//! - [`wlan`] : trames de connexion (authentification, association,
//!   départ) et passage des données entre 802.11 et Ethernet (802.3) ;
//! - [`networks`] : ce qu'une balise ou une réponse de sonde dit d'un
//!   réseau (nom, canal, débits, RSN, WMM), et la liste d'un balayage ;
//! - [`discreet`] : ce qui peut s'en écrire au journal ;
//! - [`sme`] : conduite de l'authentification et de l'association, avec
//!   les délais et les essais de mac80211, écrite pour Silex.
//!
//! Toute trame lue vient de l'air : elle est tenue pour **hostile**.
#![no_std]
#![forbid(unsafe_code)]

pub mod discreet;
pub mod networks;
pub mod sme;
pub mod wlan;

/// Ce qu'une trame ou une demande a d'inacceptable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Ce qui a été lu, ou donné, est incohérent.
    Corrupt,
    /// Ce que ce code ne sait pas faire, ou une place trop petite.
    Unsupported,
}

/// Une bande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    /// 2,4 GHz (`RTW89_BAND_2G`, `NL80211_BAND_2GHZ`).
    Band2G,
    /// 5 GHz (`RTW89_BAND_5G`, `NL80211_BAND_5GHZ`).
    Band5G,
}

impl Band {
    /// La bande d'un canal (numéros de 1 à 14 : 2,4 GHz).
    #[must_use]
    pub const fn of(channel: u8) -> Self {
        if channel <= 14 {
            Self::Band2G
        } else {
            Self::Band5G
        }
    }
}
