// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2003-2015, 2018-2026 Intel Corporation
// Copyright (C) 2013-2015 Intel Mobile Communications GmbH
// Copyright (C) 2015-2017 Intel Deutschland GmbH
// Portage en Rust de parties du pilote iwlwifi de Linux
// (drivers/net/wireless/intel/iwlwifi, Linux v7.4, commit
// 87b69755cfd30f028f8f8822a7f1ea88036f7d88), fichiers sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
//! Logique pure du pilote Wi-Fi de la carte Intel AX211 (CNVi, PCI
//! `8086:7e40`) : MAC « ma » intégrée au PCH, radio compagnon « gf ».
//!
//! La crate ne touche à rien : le pilote lui donne un [`Host`], qui lit et
//! écrit les registres du BAR 0 et attend. Elle se teste sur l'hôte,
//! contre une carte simulée.
//!
//! Ce qu'elle sait faire :
//! - [`ident`] (jalon J1) : prendre la carte à la plateforme, réveiller la
//!   MAC, lire la MAC, la radio et le CRF, et nommer le micrologiciel qui
//!   leur va (`iwl_pci_probe`, `iwl_drv_get_fwname_pre`) ;
//! - [`ucode`] (jalon J2) : vérifier le fichier `.ucode`, tenu pour
//!   hostile, et en tirer l'IML et les sections ;
//! - [`boot`] (jalon J2) : poser en mémoire DMA le contexte de démarrage,
//!   l'IML et les sections, lancer la carte et attendre son ALIVE
//!   (`iwl_trans_pcie_gen2_start_fw`, contexte v2) ;
//! - [`hcmd`] et [`nvm`] (jalon J3, commencé) : commandes vers le
//!   micrologiciel, paquets qu'il rend lus comme hostiles, adresse MAC ;
//! - [`pnvm`] : le fichier PNVM, hostile, la partie qui va à la carte et
//!   ce qu'elle demande de la part DMA ([`init`] la pose).
//!
//! La carte est tenue pour **hostile** : toute attente est bornée, un
//! registre tout à un dit qu'il n'y a plus de carte, et ce qu'elle écrit
//! en mémoire DMA est relu borné.
#![no_std]
#![forbid(unsafe_code)]

pub mod boot;
pub mod csr;
pub mod hcmd;
pub mod ident;
pub mod init;
pub mod nvm;
pub mod pnvm;
pub mod ucode;

/// Fabricant Intel.
pub const VENDOR_INTEL: u16 = 0x8086;
/// La carte AX211 CNVi des PCH récents (`IWL_PCI_DEVICE(0x7E40, …)`).
pub const DEVICE_AX211: u16 = 0x7E40;

/// Ce que le pilote donne à la logique : les registres du BAR 0 et le
/// temps.
pub trait Host {
    /// Registre de 32 bits à `offset` (aligné sur 4) ; tout à un hors du BAR.
    fn read32(&mut self, offset: u32) -> u32;
    /// Écrit le registre de 32 bits à `offset` ; rien hors du BAR.
    fn write32(&mut self, offset: u32, value: u32);
    /// Attend au moins `microseconds` microsecondes, et rend la durée
    /// réellement attendue, en µs : un sommeil finit après son échéance.
    ///
    /// # Errors
    ///
    /// [`Error::Clock`] si l'attente n'a pas pu se faire : l'identification
    /// s'arrête, plutôt que de conclure trop tôt à un délai dépassé.
    fn pause(&mut self, microseconds: u32) -> Result<u32, Error>;
}

/// La part de mémoire DMA du pilote : un seul bloc contigu, que la carte
/// voit à [`Dma::address`] (adresse de bus).
pub trait Dma {
    /// Adresse, pour la carte, du premier octet.
    fn address(&self) -> u64;
    /// Octets de la part.
    fn size(&self) -> usize;
    /// Écrit `bytes` à `offset` ; faux, sans rien écrire, hors de la part.
    fn store(&mut self, offset: usize, bytes: &[u8]) -> bool;
    /// Lit `bytes.len()` octets à `offset` ; faux, sans rien lire, hors de
    /// la part.
    fn load(&mut self, offset: usize, bytes: &mut [u8]) -> bool;
}

/// Pourquoi la carte ne sert pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Registres tout à un : pas de carte derrière ce BAR.
    Absent,
    /// La carte n'a pas répondu dans le temps permis.
    Timeout,
    /// Une MAC, une radio ou un CRF que ce pilote ne sert pas.
    Unsupported,
    /// Le système a refusé une attente.
    Clock,
    /// La part DMA est trop petite pour le micrologiciel, franchit une
    /// frontière de 4 Gio, ou a refusé une écriture.
    Memory,
    /// La carte a rendu un ALIVE mal formé, ou autre chose qu'un ALIVE.
    Firmware,
    /// La carte n'a pas dit sa maîtrise du bus arrêtée : elle peut encore
    /// écrire en mémoire (départ non confirmé, [`ident::leave`]).
    Master,
    /// Le SKU de l'ALIVE demande un PNVM et aucun ne lui est donné, ou
    /// celui donné n'est pas le sien.
    Pnvm,
    /// La partie du PNVM donnée ne tient pas dans les pages réservées en
    /// fin de part (relecture de f4da7ed, q3).
    PnvmReserve,
    /// Le micrologiciel prend le PNVM d'un bloc et la partie donnée n'a pas
    /// exactement deux morceaux (`UNFRAGMENTED_PNVM_PAYLOADS_NUMBER`, q3).
    PnvmPieces,
}
