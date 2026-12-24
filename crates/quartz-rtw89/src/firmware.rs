// SPDX-License-Identifier: BSD-3-Clause
// Portage de fw.c et fw.h du pilote rtw89 de Linux (rtw89_mfw_recognize,
// rtw89_fw_hdr_parser_v0, __parse_security_section,
// __rtw89_fw_download_tweak_hdr_v0), sous « GPL-2.0 OR BSD-3-Clause »,
// pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Le fichier du micrologiciel (`rtw8851b_fw-1.bin`), lu à l'exécution et
//! jamais copié dans le dépôt : choix de l'entrée qui convient à la puce,
//! puis en-tête et sections de cette entrée.
//!
//! Le fichier vient du disque : il est tenu pour **hostile**. Toute
//! longueur est vérifiée contre ce qui est lu, et les octets rendus sont
//! toujours des tranches du fichier.

use crate::Error;
use core::fmt;
use quartz_wire::discreet::Bytes;

/// Octets d'une section envoyés par paquet (`FWDL_SECTION_PER_PKT_LEN`).
pub const PART_SIZE: usize = 2020;
/// Sections au plus (`FWDL_SECTION_MAX_NUM`).
pub const MAX_SECTIONS: usize = 10;

/// Signature d'un fichier multi-micrologiciel (`RTW89_MFW_SIG`).
const MFW_SIG: u8 = 0xFF;
/// En-tête du fichier multiple, puis une entrée de table.
const MFW_HEADER: usize = 16;
const MFW_ENTRY: usize = 16;
/// Types d'entrée (`enum rtw89_fw_type`) : normal, normal « CE ».
const FW_NORMAL: u8 = 1;
const FW_NORMAL_CE: u8 = 5;

/// En-tête fixe (huit mots), puis une entrée par section.
const HEADER: usize = 32;
const SECTION: usize = 16;
/// Somme de contrôle qui suit une section (`FWDL_SECTION_CHKSUM_LEN`).
const CHECKSUM: usize = 8;
/// Section de sécurité, et taille d'une de ses signatures.
const SECURITY_SECTION: u8 = 9;
const SIGNATURE: usize = 512;
/// Signatures « formatées » : format que ce pilote ne lit pas.
const FORMATTED_MSSC: u32 = 0xFF;

/// L'entrée du fichier à télécharger pour une puce de version `cv` :
/// celle de type normal « CE », sinon normal, dont la version est la plus
/// proche sans dépasser `cv`, hors micrologiciel de production. Un fichier
/// sans signature multiple est lui-même le micrologiciel.
///
/// # Errors
///
/// [`Error::Corrupt`] si la table sort du fichier ; [`Error::Unsupported`]
/// si aucune entrée ne convient.
pub fn select(file: &[u8], cv: u8) -> Result<&[u8], Error> {
    let Some((&MFW_SIG, rest)) = file.split_first() else {
        return Ok(file);
    };
    let count = usize::from(*rest.first().ok_or(Error::Corrupt)?);
    let table_end = count
        .checked_mul(MFW_ENTRY)
        .and_then(|len| len.checked_add(MFW_HEADER))
        .ok_or(Error::Corrupt)?;
    let table = file.get(MFW_HEADER..table_end).ok_or(Error::Corrupt)?;
    if count == 0 {
        return Err(Error::Corrupt);
    }
    for kind in [FW_NORMAL_CE, FW_NORMAL] {
        let mut best: Option<(u8, &[u8])> = None;
        for entry in table.chunks_exact(MFW_ENTRY) {
            let [entry_cv, entry_kind, mp, ..] = *entry else {
                return Err(Error::Corrupt);
            };
            if entry_kind != kind || mp != 0 || entry_cv > cv {
                continue;
            }
            if best.is_some_and(|(found, _)| found >= entry_cv) {
                continue;
            }
            let shift = word(entry, 4)?;
            let size = word(entry, 8)?;
            let end = shift.checked_add(size).ok_or(Error::Corrupt)?;
            best = Some((entry_cv, file.get(shift..end).ok_or(Error::Corrupt)?));
        }
        if let Some((_, data)) = best {
            return Ok(data);
        }
    }
    Err(Error::Unsupported)
}

/// Où commencent les éléments (tables BB et RF) : après la dernière
/// entrée du fichier, aligné sur 16 octets (`rtw89_mfw_get_size`, puis
/// `ALIGN(offset, RTW89_FW_ELEMENT_ALIGN)`) ; `None` pour un fichier sans
/// signature multiple, qui n'en porte pas.
///
/// # Errors
///
/// [`Error::Corrupt`] si la table sort du fichier.
pub fn elements_start(file: &[u8]) -> Result<Option<usize>, Error> {
    let Some((&MFW_SIG, rest)) = file.split_first() else {
        return Ok(None);
    };
    let count = usize::from(*rest.first().ok_or(Error::Corrupt)?);
    let last = count
        .checked_sub(1)
        .and_then(|index| index.checked_mul(MFW_ENTRY))
        .and_then(|at| at.checked_add(MFW_HEADER))
        .ok_or(Error::Corrupt)?;
    let end = word(file, last.checked_add(4).ok_or(Error::Corrupt)?)?
        .checked_add(word(file, last.checked_add(8).ok_or(Error::Corrupt)?)?)
        .and_then(|end| end.checked_next_multiple_of(16))
        .ok_or(Error::Corrupt)?;
    Ok(Some(end))
}

/// Mot de 32 bits petit-boutiste à `at`, en `usize`.
fn word(bytes: &[u8], at: usize) -> Result<usize, Error> {
    let end = at.checked_add(4).ok_or(Error::Corrupt)?;
    let raw: [u8; 4] = bytes
        .get(at..end)
        .and_then(|slice| slice.try_into().ok())
        .ok_or(Error::Corrupt)?;
    usize::try_from(u32::from_le_bytes(raw)).map_err(|_| Error::Corrupt)
}

/// Une section du micrologiciel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Section {
    /// Type (`FWSECTION_HDR_W1_SECTIONTYPE`).
    pub kind: u8,
    /// Adresse de chargement dans la puce (29 bits).
    pub address: u32,
    /// Début des octets envoyés, dans l'entrée.
    start: usize,
    /// Nombre d'octets envoyés (somme de contrôle comprise, signatures
    /// non comprises).
    len: usize,
}

/// Une entrée analysée : en-tête et sections, au format d'en-tête 0
/// (celui du RTL8851B).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Image<'a> {
    bytes: &'a [u8],
    /// Octets de l'en-tête envoyés à la puce (en-tête dynamique exclu).
    sent_header: usize,
    sections: [Section; MAX_SECTIONS],
    count: usize,
}

impl fmt::Debug for Image<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("bytes", &Bytes(self.bytes.len()))
            .field("sent_header", &self.sent_header)
            .field("sections", &self.sections)
            .field("count", &self.count)
            .finish()
    }
}

impl<'a> Image<'a> {
    /// Analyse une entrée rendue par [`select`]
    /// (`rtw89_fw_hdr_parser_v0`) : les sections doivent couvrir
    /// exactement le reste de l'entrée.
    ///
    /// # Errors
    ///
    /// [`Error::Corrupt`] pour un en-tête incohérent ;
    /// [`Error::Unsupported`] pour un autre format d'en-tête ou des
    /// signatures formatées.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let w3 = word(bytes, 12)?;
        let w6 = word(bytes, 24)?;
        let w7 = word(bytes, 28)?;
        if w3 >> 24 != 0 {
            return Err(Error::Unsupported);
        }
        let count = w6 >> 8 & 0xFF;
        if count == 0 || count > MAX_SECTIONS {
            return Err(Error::Corrupt);
        }
        let base = count
            .checked_mul(SECTION)
            .and_then(|len| len.checked_add(HEADER))
            .ok_or(Error::Corrupt)?;
        if base > bytes.len() {
            return Err(Error::Corrupt);
        }
        let header_len = if w7 >> 16 & 1 == 1 {
            let header_len = w3 >> 16 & 0xFF;
            let dynamic = header_len.checked_sub(base).ok_or(Error::Corrupt)?;
            if word(bytes, base)? != dynamic {
                return Err(Error::Corrupt);
            }
            header_len
        } else {
            base
        };
        let mut sections = [Section::default(); MAX_SECTIONS];
        let mut at = header_len;
        for (index, slot) in sections.iter_mut().take(count).enumerate() {
            let entry = index
                .checked_mul(SECTION)
                .and_then(|offset| offset.checked_add(HEADER))
                .ok_or(Error::Corrupt)?;
            let w0 = word(bytes, entry)?;
            let w1 = word(bytes, entry.checked_add(4).ok_or(Error::Corrupt)?)?;
            let w2 = word(bytes, entry.checked_add(8).ok_or(Error::Corrupt)?)?;
            let kind = u8::try_from(w1 >> 24 & 0xF).map_err(|_| Error::Corrupt)?;
            let mut len = w1 & 0x00FF_FFFF;
            if w1 >> 28 & 1 == 1 {
                len = len.checked_add(CHECKSUM).ok_or(Error::Corrupt)?;
            }
            let signatures = if kind == SECURITY_SECTION {
                let mssc = u32::try_from(w2).map_err(|_| Error::Corrupt)?;
                if mssc & 0xFF == FORMATTED_MSSC {
                    return Err(Error::Unsupported);
                }
                w2.checked_mul(SIGNATURE).ok_or(Error::Corrupt)?
            } else {
                0
            };
            *slot = Section {
                kind,
                address: u32::try_from(w0 & 0x1FFF_FFFF).map_err(|_| Error::Corrupt)?,
                start: at,
                len,
            };
            at = at
                .checked_add(len)
                .and_then(|end| end.checked_add(signatures))
                .ok_or(Error::Corrupt)?;
        }
        if at != bytes.len() {
            return Err(Error::Corrupt);
        }
        Ok(Self {
            bytes,
            sent_header: base,
            sections,
            count,
        })
    }

    /// Version (majeure, mineure, sous-version, indice).
    #[must_use]
    pub fn version(&self) -> [u8; 4] {
        match self.bytes.get(4..8) {
            Some(&[major, minor, sub, index]) => [major, minor, sub, index],
            _ => [0; 4],
        }
    }

    /// Les sections, dans l'ordre d'envoi.
    #[must_use]
    pub fn sections(&self) -> &[Section] {
        self.sections.get(..self.count).unwrap_or(&[])
    }

    /// Les octets à envoyer pour `section` ; vide pour une section qui ne
    /// vient pas de cette image.
    #[must_use]
    pub fn data(&self, section: &Section) -> &'a [u8] {
        section
            .start
            .checked_add(section.len)
            .and_then(|end| self.bytes.get(section.start..end))
            .unwrap_or(&[])
    }

    /// Copie dans `out` l'en-tête que reçoit la puce (en-tête fixe et
    /// sections, sans l'en-tête dynamique), la taille des paquets réglée à
    /// [`PART_SIZE`] (`__rtw89_fw_download_tweak_hdr_v0`). Rend sa longueur.
    ///
    /// # Errors
    ///
    /// [`Error::Corrupt`] si `out` est trop court.
    pub fn header(&self, out: &mut [u8]) -> Result<usize, Error> {
        let len = self.sent_header;
        let source = self.bytes.get(..len).ok_or(Error::Corrupt)?;
        let target = out.get_mut(..len).ok_or(Error::Corrupt)?;
        target.copy_from_slice(source);
        let w7 = target.get_mut(28..30).ok_or(Error::Corrupt)?;
        w7.copy_from_slice(&u16::try_from(PART_SIZE).unwrap_or(u16::MAX).to_le_bytes());
        Ok(len)
    }
}
