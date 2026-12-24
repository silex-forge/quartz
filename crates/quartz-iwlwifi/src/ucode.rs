// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2005-2014, 2018-2026 Intel Corporation
// Copyright (C) 2013-2015 Intel Mobile Communications GmbH
// Copyright (C) 2016-2017 Intel Deutschland GmbH
// Porté d'iwl-drv.c (iwl_parse_tlv_firmware, iwl_store_ucode_sec), de
// fw/file.h (en-tête, types de TLV, séparateurs), de fw/img.h (taille
// de la pagination) et de pcie/ctxt-info.c (iwl_pcie_init_fw_sec,
// répartition des sections), Linux v7.4, sous « GPL-2.0 OR
// BSD-3-Clause », pris ici sous BSD-3-Clause.
//! Analyse du fichier de micrologiciel `.ucode` (format TLV d'iwlwifi),
//! tenu pour **hostile** : chaque longueur est bornée par ce qui reste du
//! fichier, rien n'est copié, et tout ce qui ne suit pas la forme attendue
//! refuse le fichier entier.
//!
//! Le fichier : un en-tête de 88 octets (mot nul, signature `IWL\n`,
//! texte, version, construction), puis des TLV (type, longueur, données
//! complétées à 4 octets). Le chargement n'en lit que trois sortes :
//! - les sections du micrologiciel (`IWL_UCODE_TLV_SEC_RT`) : adresse de
//!   destination sur 32 bits, puis les octets. Deux sections
//!   « séparateurs » découpent la suite en trois parts : LMAC, puis UMAC
//!   après `CPU1_CPU2_SEPARATOR`, puis pagination après
//!   `PAGING_SEPARATOR` ;
//! - le chargeur d'image (`IWL_UCODE_TLV_IML`), que la ROM de la carte
//!   exécute d'abord ;
//! - la taille de la pagination (`IWL_UCODE_TLV_PAGING`), vérifiée comme
//!   Linux la vérifie.
//!
//! Écarts à Linux, tous plus stricts : un TLV répété (IML, pagination) ou
//! un séparateur hors de sa place refusent le fichier (Linux garde le
//! dernier, ou prend tout séparateur pour une frontière) ; une section
//! vide, plus de 64 sections dans une part, un fichier sans IML, sans
//! LMAC ou sans UMAC aussi.

use core::fmt;
use quartz_wire::discreet::Bytes;

/// Signature de l'en-tête (`IWL_TLV_UCODE_MAGIC`, « IWL\n »).
pub const MAGIC: u32 = 0x0A4C_5749;
/// Octets de l'en-tête (`struct iwl_tlv_ucode_header` sans les données).
pub const HEADER_LEN: usize = 88;
/// Section du micrologiciel « en marche » (`IWL_UCODE_TLV_SEC_RT`).
pub const TLV_SEC_RT: u32 = 19;
/// Taille de la pagination (`IWL_UCODE_TLV_PAGING`).
pub const TLV_PAGING: u32 = 32;
/// Chargeur d'image (`IWL_UCODE_TLV_IML`).
pub const TLV_IML: u32 = 52;
/// Versions des commandes et des notifications
/// (`IWL_UCODE_TLV_CMD_VERSIONS`, entrées `iwl_fw_cmd_version` de 4
/// octets).
pub const TLV_CMD_VERSIONS: u32 = 48;
/// Adresses de mise au point de l'UMAC (`IWL_UCODE_TLV_UMAC_DEBUG_ADDRS`,
/// `iwl_umac_debug_addrs`, 8 octets : la table d'erreur en tête).
pub const TLV_UMAC_DEBUG_ADDRS: u32 = 54;
/// Adresses de mise au point de la LMAC (`IWL_UCODE_TLV_LMAC_DEBUG_ADDRS`,
/// `iwl_lmac_debug_addrs`, 32 octets : la table d'erreur en tête).
pub const TLV_LMAC_DEBUG_ADDRS: u32 = 55;
/// Capacités du micrologiciel (`IWL_UCODE_TLV_ENABLED_CAPABILITIES`,
/// `iwl_ucode_capa` : rang du mot, puis 32 bits).
pub const TLV_ENABLED_CAPABILITIES: u32 = 30;
/// `IWL_UCODE_TLV_CAPA_FRAGMENTED_PNVM_IMG`.
pub const CAPA_FRAGMENTED_PNVM_IMG: u32 = 32;
/// Bits de cache d'une adresse de la carte (`FW_ADDR_CACHE_CONTROL`),
/// ôtés avant de la lire.
pub const FW_ADDR_CACHE_CONTROL: u32 = 0xC000_0000;
/// Version inconnue d'une entrée (`IWL_FW_CMD_VER_UNKNOWN`).
const VERSION_UNKNOWN: u8 = 99;
/// Séparateur des parts LMAC et UMAC (`CPU1_CPU2_SEPARATOR_SECTION`).
pub const CPU1_CPU2_SEPARATOR: u32 = 0xFFFF_CCCC;
/// Séparateur de la part de pagination (`PAGING_SEPARATOR_SECTION`).
pub const PAGING_SEPARATOR: u32 = 0xAAAA_BBBB;
/// Sections d'une part, au plus : la table de la carte en a 64
/// (`IWL_MAX_DRAM_ENTRY`).
pub const MAX_SECTIONS: usize = 64;
/// Unité de la pagination (`FW_PAGING_SIZE`).
pub const PAGING_UNIT: u32 = 4096;
/// Pagination la plus grande (`MAX_PAGING_IMAGE_SIZE` : 32 blocs de 8
/// pages de 4 Kio).
pub const MAX_PAGING_SIZE: u32 = 32 * 8 * PAGING_UNIT;

/// Pourquoi le fichier est refusé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Plus court que l'en-tête.
    Short,
    /// Mot nul ou signature faux : pas un fichier TLV d'iwlwifi.
    Magic,
    /// Un TLV dépasse le fichier, son complément à 4 manque, ou des
    /// octets restent après le dernier.
    Truncated,
    /// Une section trop courte pour son adresse, vide, ou un séparateur
    /// hors de sa place.
    Section,
    /// Plus de [`MAX_SECTIONS`] sections dans une part.
    TooMany,
    /// Un IML, une taille de pagination ou une table des versions donnés
    /// deux fois.
    Duplicate,
    /// Taille de pagination mal formée, trop grande ou pas multiple de
    /// 4 Kio.
    Paging,
    /// Pas d'IML, de LMAC ou d'UMAC.
    Missing,
    /// Adresses de mise au point d'une longueur autre que celle de Linux
    /// (32 octets pour la LMAC, 8 pour l'UMAC).
    DebugAddrs,
    /// Un TLV de capacités qui n'a pas ses 8 octets.
    Capabilities,
}

/// Une des trois parts du micrologiciel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Processeur LMAC, avant `CPU1_CPU2_SEPARATOR`.
    Lmac,
    /// Processeur UMAC, entre les deux séparateurs.
    Umac,
    /// Pages que le micrologiciel appelle à la demande, après
    /// `PAGING_SEPARATOR`.
    Paging,
}

impl Part {
    const fn index(self) -> usize {
        match self {
            Self::Lmac => 0,
            Self::Umac => 1,
            Self::Paging => 2,
        }
    }
}

/// Une section : où la carte la place, et ses octets, pris dans le
/// fichier.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Section<'a> {
    /// Adresse de destination dans la carte.
    pub offset: u32,
    /// Octets de la section, jamais vides.
    pub data: &'a [u8],
}

impl fmt::Debug for Section<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Section")
            .field("offset", &self.offset)
            .field("data", &Bytes(self.data.len()))
            .finish()
    }
}

/// Un fichier `.ucode` vérifié.
#[derive(Clone, Copy)]
pub struct Ucode<'a> {
    /// Les TLV, en-tête ôté, déjà parcourus sans faute.
    tlvs: &'a [u8],
    /// Version de l'en-tête (`ver`).
    pub version: u32,
    /// Numéro de construction de l'en-tête (`build`).
    pub build: u32,
    /// Le chargeur d'image, jamais vide.
    pub iml: &'a [u8],
    /// Taille de la pagination annoncée, s'il y en a une.
    pub paging_size: Option<u32>,
    /// La table des versions, vide sans elle.
    versions: &'a [u8],
    counts: [usize; 3],
    /// Où sont les tables d'erreur de la LMAC et de l'UMAC, d'après le
    /// fichier (TLV 55 et 54), bits de cache ôtés ; `None` sans elles. Les
    /// seules adresses que J3 lit après une faute : celles de l'ALIVE n'y
    /// sont lues que si elles leur sont égales.
    pub error_tables: [Option<u32>; 2],
    /// Capacité `FRAGMENTED_PNVM_IMG` (32, TLV `ENABLED_CAPABILITIES`) :
    /// le PNVM se donne en morceaux, chacun à sa place
    /// (`iwl_pcie_load_payloads_segments`), et non bout à bout.
    pub fragmented_pnvm: bool,
}

impl fmt::Debug for Ucode<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ucode")
            .field("tlvs", &Bytes(self.tlvs.len()))
            .field("version", &self.version)
            .field("build", &self.build)
            .field("iml", &Bytes(self.iml.len()))
            .field("paging_size", &self.paging_size)
            .field("versions", &Bytes(self.versions.len()))
            .field("counts", &self.counts)
            .field("error_tables", &self.error_tables)
            .field("fragmented_pnvm", &self.fragmented_pnvm)
            .finish()
    }
}

pub(crate) fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    let word = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(word.try_into().ok()?))
}

/// Parcourt les TLV : chaque élément est `(type, données)`, ou l'erreur
/// qui arrête le parcours.
pub(crate) struct Tlvs<'a> {
    pub(crate) rest: &'a [u8],
}

impl<'a> Iterator for Tlvs<'a> {
    type Item = Result<(u32, &'a [u8]), Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let parsed = (|| {
            let (head, body) = self.rest.split_at_checked(8).ok_or(Error::Truncated)?;
            let kind = le32(head, 0).ok_or(Error::Truncated)?;
            let length = usize::try_from(le32(head, 4).ok_or(Error::Truncated)?)
                .map_err(|_| Error::Truncated)?;
            // Le complément à 4 octets doit être là, même au dernier TLV.
            let padded = length.checked_next_multiple_of(4).ok_or(Error::Truncated)?;
            let (field, rest) = body.split_at_checked(padded).ok_or(Error::Truncated)?;
            // `length` <= `padded` : la prise ne peut manquer.
            let data = field.get(..length).unwrap_or(field);
            Ok((kind, data, rest))
        })();
        match parsed {
            Ok((kind, data, rest)) => {
                self.rest = rest;
                Some(Ok((kind, data)))
            }
            Err(error) => {
                // Une faute arrête le parcours.
                self.rest = &[];
                Some(Err(error))
            }
        }
    }
}

/// Une section `SEC_RT` lue : un séparateur, ou une section.
enum Piece<'a> {
    Separator(u32),
    Section(Section<'a>),
}

fn piece(data: &[u8]) -> Result<Piece<'_>, Error> {
    let offset = le32(data, 0).ok_or(Error::Section)?;
    if offset == CPU1_CPU2_SEPARATOR || offset == PAGING_SEPARATOR {
        return Ok(Piece::Separator(offset));
    }
    match data.get(4..) {
        Some(bytes) if !bytes.is_empty() => Ok(Piece::Section(Section {
            offset,
            data: bytes,
        })),
        _ => Err(Error::Section),
    }
}

impl<'a> Ucode<'a> {
    /// Vérifie `file` entier.
    ///
    /// # Errors
    ///
    /// Voir [`Error`] : le fichier est refusé à la première faute.
    pub fn parse(file: &'a [u8]) -> Result<Self, Error> {
        let (header, tlvs) = file.split_at_checked(HEADER_LEN).ok_or(Error::Short)?;
        if le32(header, 0) != Some(0) || le32(header, 4) != Some(MAGIC) {
            return Err(Error::Magic);
        }
        let mut ucode = Self {
            tlvs,
            version: le32(header, 72).ok_or(Error::Short)?,
            build: le32(header, 76).ok_or(Error::Short)?,
            iml: &[],
            paging_size: None,
            versions: &[],
            counts: [0; 3],
            error_tables: [None, None],
            fragmented_pnvm: false,
        };
        let mut versions = None;
        let mut iml = None;
        // Séparateurs vus : 0, puis 1 après `CPU1_CPU2`, 2 après la
        // pagination ; c'est aussi l'indice de la part en cours.
        let mut part = 0usize;
        for tlv in (Tlvs { rest: tlvs }) {
            let (kind, data) = tlv?;
            match kind {
                TLV_SEC_RT => match piece(data)? {
                    Piece::Separator(CPU1_CPU2_SEPARATOR) if part == 0 => part = 1,
                    Piece::Separator(PAGING_SEPARATOR) if part == 1 => part = 2,
                    Piece::Separator(_) => return Err(Error::Section),
                    Piece::Section(_) => {
                        let count = ucode.counts.get_mut(part).ok_or(Error::Section)?;
                        *count = count.saturating_add(1);
                        if *count > MAX_SECTIONS {
                            return Err(Error::TooMany);
                        }
                    }
                },
                TLV_IML => {
                    if iml.replace(data).is_some() {
                        return Err(Error::Duplicate);
                    }
                }
                TLV_PAGING => {
                    if ucode.paging_size.is_some() {
                        return Err(Error::Duplicate);
                    }
                    let size = match data {
                        [a, b, c, d] => u32::from_le_bytes([*a, *b, *c, *d]),
                        _ => return Err(Error::Paging),
                    };
                    if size > MAX_PAGING_SIZE || size % PAGING_UNIT != 0 {
                        return Err(Error::Paging);
                    }
                    ucode.paging_size = Some(size);
                }
                // Linux refuse une seconde table, et ne lit que les entrées
                // entières d'une table de longueur fausse (`notif_version`
                // les lit par 4).
                TLV_CMD_VERSIONS if versions.replace(data).is_some() => {
                    return Err(Error::Duplicate);
                }
                TLV_LMAC_DEBUG_ADDRS | TLV_UMAC_DEBUG_ADDRS => {
                    let (index, length) = if kind == TLV_LMAC_DEBUG_ADDRS {
                        (0, 32)
                    } else {
                        (1, 8)
                    };
                    if data.len() != length {
                        return Err(Error::DebugAddrs);
                    }
                    let address = le32(data, 0).ok_or(Error::DebugAddrs)? & !FW_ADDR_CACHE_CONTROL;
                    let slot = ucode.error_tables.get_mut(index).ok_or(Error::DebugAddrs)?;
                    if slot.replace(address).is_some() {
                        return Err(Error::Duplicate);
                    }
                }
                // Longueur exacte comme Linux (`invalid_tlv_len`) ; un rang
                // trop grand est sauté (`iwl_set_ucode_capabilities`).
                TLV_ENABLED_CAPABILITIES => {
                    if data.len() != 8 {
                        return Err(Error::Capabilities);
                    }
                    let index = le32(data, 0).ok_or(Error::Capabilities)?;
                    let flags = le32(data, 4).ok_or(Error::Capabilities)?;
                    if index == CAPA_FRAGMENTED_PNVM_IMG / 32
                        && flags & 1 << (CAPA_FRAGMENTED_PNVM_IMG % 32) != 0
                    {
                        ucode.fragmented_pnvm = true;
                    }
                }
                // Les autres TLV ne servent pas au chargement.
                _ => {}
            }
        }
        ucode.iml = iml.unwrap_or_default();
        ucode.versions = versions.unwrap_or_default();
        if ucode.iml.is_empty() || ucode.count(Part::Lmac) == 0 || ucode.count(Part::Umac) == 0 {
            return Err(Error::Missing);
        }
        Ok(ucode)
    }

    /// Version de la notification `cmd` du groupe `group`
    /// (`iwl_fw_lookup_notif_ver`) ; `None` si la table ne la donne pas,
    /// ou la dit inconnue : l'appelant prend alors sa version par défaut.
    #[must_use]
    pub fn notif_version(&self, group: u8, cmd: u8) -> Option<u8> {
        self.versions
            .chunks_exact(4)
            .find_map(|entry| match *entry {
                [c, g, _, notif] if c == cmd && g == group => Some(notif),
                _ => None,
            })
            .filter(|notif| *notif != VERSION_UNKNOWN)
    }

    /// Sections de la part `part`.
    #[must_use]
    pub fn count(&self, part: Part) -> usize {
        self.counts.get(part.index()).copied().unwrap_or(0)
    }

    /// Les sections de `part`, dans l'ordre du fichier.
    #[must_use]
    pub const fn sections(&self, part: Part) -> Sections<'a> {
        Sections {
            tlvs: Tlvs { rest: self.tlvs },
            part: 0,
            want: part.index(),
        }
    }
}

/// Les sections d'une part, voir [`Ucode::sections`].
pub struct Sections<'a> {
    tlvs: Tlvs<'a>,
    part: usize,
    want: usize,
}

impl<'a> Iterator for Sections<'a> {
    type Item = Section<'a>;

    fn next(&mut self) -> Option<Section<'a>> {
        // Le fichier a été vérifié : une faute ici finit le parcours.
        while self.part <= self.want {
            let (kind, data) = self.tlvs.next()?.ok()?;
            if kind != TLV_SEC_RT {
                continue;
            }
            match piece(data).ok()? {
                Piece::Separator(_) => self.part = self.part.saturating_add(1),
                Piece::Section(section) if self.part == self.want => return Some(section),
                Piece::Section(_) => {}
            }
        }
        None
    }
}
