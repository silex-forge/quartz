// SPDX-License-Identifier: BSD-3-Clause
// Portage en Rust de parties du pilote rtw89 de Linux
// (drivers/net/wireless/realtek/rtw89), fichiers sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Logique pure du pilote Wi-Fi de la puce Realtek RTL8851B (carte
//! PCIe RTL8851BE), portée du pilote `rtw89` de Linux.
//!
//! La crate ne touche à rien : le pilote lui donne un [`Host`], qui lit et
//! écrit les registres de la carte (BAR 2) et attend. Elle se teste donc
//! sur l'hôte, contre une puce simulée.
//!
//! Ce qu'elle sait faire :
//! - [`identify`] : version de la puce (`rtw89_read_chip_ver`) ;
//! - [`xtal`] : le bus série du quartz (`rtw89_mac_{read,write}_xtal_si_ax`) ;
//! - [`power`] : état d'alimentation et extinction de la MAC
//!   (`rtw8851b_pwr_on_func`, `rtw8851b_pwr_off_func`) ;
//! - [`efuse`] : la carte physique de l'efuse, la carte logique qu'elle
//!   code, l'adresse MAC ;
//! - [`firmware`] : le fichier du micrologiciel, lu à l'exécution ;
//! - [`mac`], [`pci`], [`fwdl`] : files de la MAC, anneaux DMA du PCIe et
//!   téléchargement du micrologiciel (`rtw89_mac_partial_init`) ;
//! - [`mac_init`] : la suite de `rtw89_mac_init` (MAC, DMA, filtre de
//!   réception, coexistence Bluetooth qui laisse l'antenne au Wi-Fi) ;
//! - [`elements`], [`tables`], [`gain`], [`phy`], [`channel`] : tables BB
//!   et RF du fichier du micrologiciel, bande de base, radio, canal ;
//! - [`rfk`] : calibrations RF de l'initialisation (`rtw8851b_rfk_init`)
//!   et de chaque canal (`rtw8851b_rfk_channel` : DCK RX, IQK, [`tssi`],
//!   DPK) ;
//! - [`radio`] : de la fin du téléchargement à une carte qui écoute ;
//! - [`h2c`], [`rx`], [`station`], [`scan`] : commandes au micrologiciel,
//!   paquets reçus, rôle de station et balayage délégué ;
//! - [`assoc`] : rejoindre un BSS, s'y associer, le quitter, et les clés
//!   CCMP chiffrées par la carte ;
//! - [`tx`] : émission par l'hôte (anneaux ACH0 et CH8, rapports de
//!   libération) ; les trames 802.11, les balises et la conduite de
//!   l'association, communes aux pilotes, sont dans `quartz-80211` ;
//! - [`txpwr`] : puissance d'émission (par débit, limites réglementaires,
//!   forme du spectre, référence, ajustements d'usine) ;
//! - [`sch`] : ordonnanceur d'émission arrêté et repris par les registres
//!   de commande du micrologiciel, réglage complet d'un canal ;
//! - [`probe`] : requêtes de sonde déposées chez le micrologiciel et liste
//!   des canaux du balayage actif ([`station::Link::scan_active`]).
//!
//! La carte est tenue pour **hostile** : toute attente est bornée, et un
//! registre tout à un dit qu'il n'y a plus de carte.
#![no_std]
#![forbid(unsafe_code)]

pub mod assoc;
pub mod channel;
mod dpk;
pub mod efuse;
pub mod elements;
pub mod firmware;
pub mod fwdl;
pub mod gain;
pub mod h2c;
mod io;
mod iqk;
pub mod mac;
pub mod mac_init;
pub mod pci;
pub mod phy;
pub mod phy_regs;
pub mod port;
pub mod power;
pub mod probe;
pub mod radio;
pub mod regs;
pub mod rfk;
pub mod rfk_regs;
mod rfk_tables;
pub mod rx;
pub mod scan;
pub mod sch;
pub mod station;
pub mod tables;
pub mod tssi;
pub mod tx;
pub mod txpwr;
pub mod xtal;

/// Ce que le pilote donne à la logique : les registres de la carte.
pub trait Host {
    /// Registre de 32 bits à `offset` (aligné sur 4) ; tout à un hors du BAR.
    fn read32(&mut self, offset: u32) -> u32;
    /// Écrit le registre de 32 bits à `offset` ; rien hors du BAR.
    fn write32(&mut self, offset: u32, value: u32);
    /// Octet à `offset` ; un hors du BAR.
    fn read8(&mut self, offset: u32) -> u8;
    /// Écrit l'octet à `offset` ; rien hors du BAR.
    fn write8(&mut self, offset: u32, value: u8);
    /// Mot de 16 bits à `offset` (aligné sur 2) ; tout à un hors du BAR.
    fn read16(&mut self, offset: u32) -> u16;
    /// Écrit le mot de 16 bits à `offset` ; rien hors du BAR.
    fn write16(&mut self, offset: u32, value: u16);
    /// Attend `microseconds` microsecondes environ.
    fn pause(&mut self, microseconds: u32);
}

/// Pourquoi la carte ne sert pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Registres tout à un : pas de carte derrière ce BAR.
    Absent,
    /// La carte n'a pas répondu dans le temps permis.
    Timeout,
    /// Ce que la carte ou le fichier du micrologiciel a donné est
    /// incohérent.
    Corrupt,
    /// Un format que ce pilote ne sait pas lire, rien pour cette puce, ou
    /// une mémoire DMA que la carte ne peut pas atteindre.
    Unsupported,
    /// Le micrologiciel téléchargé a été refusé par la puce, avec l'état
    /// qu'elle donne (2 : somme de contrôle, 3 : sécurité, 4 : version).
    Rejected(u8),
}

impl From<quartz_80211::Error> for Error {
    fn from(error: quartz_80211::Error) -> Self {
        match error {
            quartz_80211::Error::Corrupt => Self::Corrupt,
            quartz_80211::Error::Unsupported => Self::Unsupported,
        }
    }
}

/// La mémoire DMA que le pilote donne à la logique : contiguë, vue par la
/// carte à partir de [`Dma::address`]. La carte y lit et écrit pendant
/// que la logique s'en sert.
pub trait Dma {
    /// Adresse, pour la carte, du premier octet.
    fn address(&self) -> u64;
    /// Octets de la mémoire.
    fn size(&self) -> usize;
    /// Écrit `bytes` à `offset` ; faux, sans rien écrire, hors de la
    /// mémoire.
    fn store(&mut self, offset: usize, bytes: &[u8]) -> bool;
    /// Lit `bytes.len()` octets à `offset` ; faux, sans rien lire, hors de
    /// la mémoire.
    fn load(&mut self, offset: usize, bytes: &mut [u8]) -> bool;
}

/// Version de la puce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chip {
    /// Version numérique (`CHIP_CAV` = 0, `CHIP_CBV` = 1…).
    pub cv: u8,
    /// Version de la partie analogique, lue sur le bus du quartz.
    pub acv: u8,
}

/// Lit `register` et dit si la carte est encore là.
///
/// Certains registres valent tout à un sur une carte bien vivante (les
/// horloges CMAC toutes ouvertes, `R_AX_CK_EN`) : une valeur tout à un
/// n'est une absence que si `SYS_CFG1`, qui porte la version de la puce et
/// ne vaut jamais tout à un, le dit aussi.
///
/// # Errors
///
/// [`Error::Absent`] si la carte ne répond plus que des uns.
pub fn read32<H: Host>(host: &mut H, register: u32) -> Result<u32, Error> {
    match io::mac_read32(host, register) {
        u32::MAX if register == regs::SYS_CFG1 || host.read32(regs::SYS_CFG1) == u32::MAX => {
            Err(Error::Absent)
        }
        value => Ok(value),
    }
}

/// Lit la version de la puce (`rtw89_read_chip_ver`, cas RTL885xB).
///
/// # Errors
///
/// [`Error::Absent`] sans carte, [`Error::Timeout`] si le bus du quartz se
/// tait.
pub fn identify<H: Host>(host: &mut H) -> Result<Chip, Error> {
    let cfg = read32(host, regs::SYS_CFG1)?;
    let cv = field(cfg, regs::CHIP_VER_MASK);
    let acv = xtal::read(host, regs::XTAL_SI_CV)? & regs::XTAL_SI_ACV_MASK;
    Ok(Chip { cv, acv })
}

/// Le champ `mask` de `value`, ramené au bit 0 (un octet au plus).
#[must_use]
pub const fn field(value: u32, mask: u32) -> u8 {
    let shifted = match (value & mask).checked_shr(mask.trailing_zeros()) {
        Some(shifted) => shifted,
        None => 0,
    };
    shifted.to_le_bytes()[0]
}
