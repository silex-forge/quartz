// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2020-2026 Intel Corporation
// Portage en Rust de l'analyse du fichier PNVM d'iwlwifi
// (drivers/net/wireless/intel/iwlwifi/fw/pnvm.c, Linux v7.4), fichier
// sous « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
//! Le fichier PNVM (`iwlwifi-ma-b0-gf-a0.pnvm`), tenu pour **hostile**
//! comme le `.ucode`. Sans lui, la vraie carte s'arrête sur « PNVM data is
//! missing » (banc J3 du 2026-12-24). Ce module dit quelles données donner
//! à la carte et combien de pages elles demandent ; il n'écrit rien en
//! mémoire DMA ([`crate::init`] les pose). Le fichier arrive par l'image de
//! démarrage comme le micrologiciel (entrée `iwl_pnvm`) ; aucun `.pnvm`
//! n'entre dans le dépôt.
//!
//! Forme (`iwl_pnvm_parse`, `iwl_pnvm_handle_section`) : une suite de TLV
//! sans en-tête. Chaque `PNVM_SKU` (64) ouvre une partie, qui court
//! jusqu'au `PNVM_SKU` suivant : `HW_TYPE` (58, type de MAC et de radio),
//! `PNVM_VERSION` (62), et des `SEC_RT` (19, adresse puis données). La
//! partie retenue est la première dont le SKU est celui de l'ALIVE, dont
//! un `HW_TYPE` est celui de la carte, et qui porte au moins une donnée.
//!
//! Plus strict que Linux, par principe :
//! - tout le fichier est parcouru et doit être bien formé (Linux ne lit que
//!   les parties qu'il essaie) ; le complément à 4 octets est exigé ;
//! - un TLV connu trop court refuse le fichier (Linux l'ignore, ou, pour
//!   un `SEC_RT` de moins de 4 octets, calcule une longueur négative) ;
//! - une partie retenue mal formée refuse le fichier (Linux passe à la
//!   suivante) ;
//! - `MEM_DESC` (7), que Linux confie au code de l'UEFI, refuse le
//!   fichier : il ne vient pas d'un fichier externe de l'AX211 ;
//! - une partie de plus de [`BYTES_MAX`] octets de données est refusée
//!   (Linux n'en borne pas le total).

use crate::boot::PAGE;
use crate::ucode::{Error as TlvError, TLV_SEC_RT, Tlvs, le32};
use core::fmt;
use quartz_wire::discreet::Bytes;

/// Une partie par SKU (`IWL_UCODE_TLV_PNVM_SKU`, trois mots).
pub const TLV_PNVM_SKU: u32 = 64;
/// Type de MAC et de radio de la partie (`IWL_UCODE_TLV_HW_TYPE`).
pub const TLV_HW_TYPE: u32 = 58;
/// Version de la partie (`IWL_UCODE_TLV_PNVM_VERSION`).
pub const TLV_PNVM_VERSION: u32 = 62;
/// Description mémoire de l'UEFI (`IWL_UCODE_TLV_MEM_DESC`), refusée ici.
pub const TLV_MEM_DESC: u32 = 7;
/// Données au plus dans une partie (`IPC_DRAM_MAP_ENTRY_NUM_MAX`).
pub const CHUNKS_MAX: usize = 64;
/// Octets de données au plus dans une partie : Linux n'en borne pas le
/// total (chaque donnée a sa propre allocation) ; ici, 32 pages de la part
/// DMA au plus (le fichier de l'AX211 en demande 13 660 octets).
pub const BYTES_MAX: usize = 32 * PAGE;
/// Ancien séparateur d'un `SEC_RT`, sauté comme Linux.
pub const SEPARATOR: u32 = 0xDDDD_EEEE;

/// Pourquoi le fichier est refusé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Un TLV dépasse le fichier, son complément manque, ou des octets
    /// restent après le dernier.
    Truncated,
    /// Un `PNVM_SKU`, `HW_TYPE`, `PNVM_VERSION` ou `SEC_RT` trop court, ou
    /// un `SEC_RT` sans donnée.
    Field,
    /// Un TLV avant le premier `PNVM_SKU`.
    Orphan,
    /// Plus de [`CHUNKS_MAX`] données dans la partie retenue.
    TooMany,
    /// Un `MEM_DESC`.
    MemDesc,
    /// Plus de [`BYTES_MAX`] octets de données dans la partie retenue.
    TooBig,
    /// Aucune partie pour ce SKU et cette carte (`-ENOENT` de Linux).
    NoMatch,
}

/// Ce qui choisit la partie : le SKU de l'ALIVE et l'identité de la carte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Card {
    /// `sku_id` de l'ALIVE, tel quel.
    pub sku: [u32; 3],
    /// `CSR_HW_REV`, dont le type est comparé (`CSR_HW_REV_TYPE`).
    pub hw_rev: u32,
    /// `CSR_HW_RF_ID`, dont le type est comparé (`CSR_HW_RFID_TYPE`).
    pub rf_id: u32,
}

impl Card {
    /// `CSR_HW_REV_TYPE` : bits 4 à 15.
    #[must_use]
    pub const fn mac_type(&self) -> u16 {
        ((self.hw_rev & 0x000F_FFF0) >> 4) as u16
    }

    /// `CSR_HW_RFID_TYPE` : bits 12 à 23.
    #[must_use]
    pub const fn rf_type(&self) -> u16 {
        ((self.rf_id & 0x00FF_F000) >> 12) as u16
    }
}

/// Une donnée à donner à la carte : son adresse et ses octets (jamais
/// vides), pris dans le fichier.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Chunk<'a> {
    /// L'adresse que le fichier dit (`iwl_pnvm_section.offset`) : ni Linux
    /// ni ce pilote ne s'en servent ni ne la donnent à la carte (la carte
    /// reçoit l'adresse de bus de chaque donnée) ; gardée pour les essais.
    pub offset: u32,
    /// Les octets, dans le fichier.
    pub data: &'a [u8],
}

impl fmt::Debug for Chunk<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chunk")
            .field("offset", &self.offset)
            .field("data", &Bytes(self.data.len()))
            .finish()
    }
}

/// La partie retenue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pnvm<'a> {
    /// Le SKU de la partie, celui de l'ALIVE.
    pub sku: [u32; 3],
    /// `PNVM_VERSION`, si la partie la donne.
    pub version: Option<u32>,
    chunks: [Chunk<'a>; CHUNKS_MAX],
    count: usize,
}

impl<'a> Pnvm<'a> {
    /// Les données, dans l'ordre du fichier.
    #[must_use]
    pub fn chunks(&self) -> &[Chunk<'a>] {
        self.chunks.get(..self.count).unwrap_or(&[])
    }

    /// Octets de toutes les données (au plus [`BYTES_MAX`]).
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.chunks().iter().fold(0usize, |total, chunk| {
            total.saturating_add(chunk.data.len())
        })
    }

    /// Pages de la part DMA qu'il faut pour donner la partie à la carte :
    /// en morceaux (`fragmented`, capacité `FRAGMENTED_PNVM_IMG`), une page
    /// pour le tableau des adresses puis chaque donnée à sa page
    /// (`iwl_pcie_load_payloads_segments`) ; sinon un seul bloc, données
    /// bout à bout (`iwl_pcie_load_payloads_contig`).
    #[must_use]
    pub fn pages(&self, fragmented: bool) -> usize {
        if fragmented {
            self.chunks().iter().fold(1usize, |pages, chunk| {
                pages.saturating_add(chunk.data.len().div_ceil(PAGE))
            })
        } else {
            self.bytes().div_ceil(PAGE)
        }
    }

    /// Analyse `file` et retient la partie de `card`.
    ///
    /// # Errors
    ///
    /// [`Error`] : fichier mal formé, ou aucune partie pour cette carte.
    pub fn parse(file: &'a [u8], card: &Card) -> Result<Self, Error> {
        // La première partie retenue, bonne ou refusée.
        let mut found: Option<Result<Self, Error>> = None;
        walk(file, Some(card), |done| {
            found = found.or_else(|| done.retained(card));
        })?;
        found.unwrap_or(Err(Error::NoMatch))
    }

    /// Les pages qu'il faut, au plus, pour la partie que retiendra une
    /// carte encore inconnue (le SKU vient de l'ALIVE) : le maximum sur les
    /// parties que [`Self::parse`] pourrait retenir. Le fichier entier est
    /// vérifié comme par [`Self::parse`].
    ///
    /// # Errors
    ///
    /// [`Error`] : fichier mal formé.
    pub fn largest(file: &[u8], fragmented: bool) -> Result<usize, Error> {
        let mut largest = 0usize;
        walk(file, None, |done| {
            if let Some(pnvm) = done.usable() {
                largest = largest.max(pnvm.pages(fragmented));
            }
        })?;
        Ok(largest)
    }
}

/// Parcourt `file`, tout entier : chaque partie lue est donnée à `done`.
fn walk<'a>(
    file: &'a [u8],
    card: Option<&Card>,
    mut done: impl FnMut(Part<'a>),
) -> Result<(), Error> {
    let mut part: Option<Part<'a>> = None;
    for tlv in (Tlvs { rest: file }) {
        let (kind, data) = tlv.map_err(|_: TlvError| Error::Truncated)?;
        if kind == TLV_PNVM_SKU {
            if let Some(finished) = part.take() {
                done(finished);
            }
            part = Some(Part::new(sku(data)?));
            continue;
        }
        part.as_mut().ok_or(Error::Orphan)?.add(kind, data, card)?;
    }
    if let Some(finished) = part {
        done(finished);
    }
    Ok(())
}

fn word(data: &[u8], at: usize) -> Result<u32, Error> {
    le32(data, at).ok_or(Error::Field)
}

fn sku(data: &[u8]) -> Result<[u32; 3], Error> {
    Ok([word(data, 0)?, word(data, 4)?, word(data, 8)?])
}

/// Une partie en cours de lecture.
struct Part<'a> {
    /// Un de ses `HW_TYPE` est celui de la carte.
    hw: bool,
    pnvm: Pnvm<'a>,
    /// Plus de [`CHUNKS_MAX`] données : refusé si la partie est retenue.
    too_many: bool,
}

impl<'a> Part<'a> {
    const fn new(sku: [u32; 3]) -> Self {
        Self {
            hw: false,
            pnvm: Pnvm {
                sku,
                version: None,
                chunks: [Chunk {
                    offset: 0,
                    data: &[],
                }; CHUNKS_MAX],
                count: 0,
            },
            too_many: false,
        }
    }

    fn add(&mut self, kind: u32, data: &'a [u8], card: Option<&Card>) -> Result<(), Error> {
        match kind {
            TLV_HW_TYPE => {
                // `mac_type` puis `rf_id`, deux mots de 16 bits.
                let pair = word(data, 0)?;
                let mac_type = (pair & 0xFFFF) as u16;
                let rf_type = (pair >> 16) as u16;
                self.hw |= card
                    .is_some_and(|card| mac_type == card.mac_type() && rf_type == card.rf_type());
            }
            TLV_PNVM_VERSION => self.pnvm.version = Some(word(data, 0)?),
            TLV_SEC_RT => {
                let offset = word(data, 0)?;
                if offset == SEPARATOR {
                    return Ok(());
                }
                let bytes = data.get(4..).filter(|bytes| !bytes.is_empty());
                let bytes = bytes.ok_or(Error::Field)?;
                match self.pnvm.chunks.get_mut(self.pnvm.count) {
                    Some(slot) => {
                        *slot = Chunk {
                            offset,
                            data: bytes,
                        };
                        self.pnvm.count = self.pnvm.count.saturating_add(1);
                    }
                    None => self.too_many = true,
                }
            }
            TLV_MEM_DESC => return Err(Error::MemDesc),
            // Inconnu : sauté, comme Linux.
            _ => {}
        }
        Ok(())
    }

    /// La partie telle qu'elle pourrait être donnée : au moins une donnée,
    /// pas trop, pas trop d'octets.
    fn usable(&self) -> Option<Pnvm<'a>> {
        (self.pnvm.count > 0 && !self.too_many && self.pnvm.bytes() <= BYTES_MAX)
            .then_some(self.pnvm)
    }

    /// La partie, si elle va à `card` : SKU égal, un `HW_TYPE` égal, au
    /// moins une donnée (`Some(Ok)`) ; trop de données ou d'octets
    /// (`Some(Err)`) ; `None` pour une partie qui ne va pas.
    fn retained(self, card: &Card) -> Option<Result<Pnvm<'a>, Error>> {
        if self.pnvm.sku != card.sku || !self.hw {
            return None;
        }
        if self.too_many {
            return Some(Err(Error::TooMany));
        }
        if self.pnvm.bytes() > BYTES_MAX {
            return Some(Err(Error::TooBig));
        }
        (self.pnvm.count > 0).then_some(Ok(self.pnvm))
    }
}
