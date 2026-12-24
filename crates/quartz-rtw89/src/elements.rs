// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Porté de fw.c (__rtw89_fw_recognize_elements, rtw89_build_phy_tbl_from_elm)
// et de fw.h (struct rtw89_fw_element_hdr, RTW89_FW_ELEMENT_*), pour les
// seuls éléments « reg2 » : tables BB, gains, radio A et NCTL.
//! Les tables BB et RF que porte le fichier du micrologiciel, à la suite
//! des micrologiciels : une suite d'éléments alignés sur 16 octets, chacun
//! un en-tête de 32 octets puis son corps.
//!
//! Corps « reg2 » : Linux lit `size / 8` paires `{le32 addr, le32 data}`
//! à partir de l'octet 32 de l'élément (`u.reg2.regs`, après `idx` et
//! `rsvd[7]`). Rien n'est copié : [`Pairs`] lit le fichier en place.

use core::fmt;
use quartz_wire::discreet::Bytes;

/// `RTW89_FW_ELEMENT_ALIGN` (fw.h:4456).
pub const RTW89_FW_ELEMENT_ALIGN: usize = 0x10;
/// `RTW89_FW_ELEMENT_ID_BB_REG` (fw.h:4461).
pub const RTW89_FW_ELEMENT_ID_BB_REG: u32 = 0x2;
/// `RTW89_FW_ELEMENT_ID_BB_GAIN` (fw.h:4462).
pub const RTW89_FW_ELEMENT_ID_BB_GAIN: u32 = 0x3;
/// `RTW89_FW_ELEMENT_ID_RADIO_A` (fw.h:4463).
pub const RTW89_FW_ELEMENT_ID_RADIO_A: u32 = 0x4;
/// `RTW89_FW_ELEMENT_ID_RF_NCTL` (fw.h:4467).
pub const RTW89_FW_ELEMENT_ID_RF_NCTL: u32 = 0x8;

/// Taille de `struct rtw89_fw_element_hdr` jusqu'à l'union (fw.h:4646).
const HDR_SIZE: usize = 24;
/// Décalage des paires reg2 dans l'élément : en-tête, `idx`, `rsvd[7]`.
const REG2_REGS: usize = 32;
/// Octets d'une paire.
const PAIR: usize = 8;

fn le32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let raw: [u8; 4] = bytes.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(raw))
}

fn le16(bytes: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let raw: [u8; 2] = bytes.get(offset..end)?.try_into().ok()?;
    Some(u16::from_le_bytes(raw))
}

/// Les paires `(addr, data)` d'une table reg2, lues en place.
#[derive(Debug, Clone)]
pub struct Pairs<'a> {
    chunks: core::slice::ChunksExact<'a, u8>,
}

impl Iterator for Pairs<'_> {
    type Item = (u32, u32);

    fn next(&mut self) -> Option<(u32, u32)> {
        let pair = self.chunks.next()?;
        Some((le32(pair, 0)?, le32(pair, 4)?))
    }
}

/// Une table reg2 trouvée dans le fichier.
#[derive(Clone, Copy)]
pub struct Reg2<'a> {
    body: &'a [u8],
}

impl fmt::Debug for Reg2<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reg2")
            .field("body", &Bytes(self.body.len()))
            .finish()
    }
}

impl<'a> Reg2<'a> {
    /// Les paires de la table.
    #[must_use]
    pub fn pairs(&self) -> Pairs<'a> {
        Pairs {
            chunks: self.body.chunks_exact(PAIR),
        }
    }

    /// Nombre de paires (`n_regs`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.body.len() / PAIR
    }

    /// Vrai si la table est vide.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.body.len() < PAIR
    }
}

/// Un élément du fichier, lu en place.
#[derive(Clone, Copy)]
pub(crate) struct Element<'a> {
    /// `hdr->id`.
    pub id: u32,
    /// `hdr->aid`.
    pub aid: u16,
    /// L'union qui suit la partie fixe de l'en-tête (octet 24), avec le
    /// corps : `size + 8` octets.
    pub body: &'a [u8],
}

impl fmt::Debug for Element<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Element")
            .field("id", &self.id)
            .field("aid", &self.aid)
            .field("body", &Bytes(self.body.len()))
            .finish()
    }
}

/// Les éléments à partir de `start`, dans l'ordre de
/// `__rtw89_fw_recognize_elements` (fw.c:1663) : chacun aligné sur 16
/// octets après le précédent. Le parcours s'arrête au premier élément
/// dont le corps dépasse le fichier.
pub(crate) fn walk(file: &[u8], start: usize) -> impl Iterator<Item = Element<'_>> {
    let mut offset = Some(start);
    core::iter::from_fn(move || {
        let at = offset.take()?;
        if at.checked_add(HDR_SIZE)? >= file.len() {
            return None;
        }
        let size = usize::try_from(le32(file, at.checked_add(4)?)?).ok()?;
        let elm_end = at.checked_add(REG2_REGS)?.checked_add(size)?;
        if elm_end > file.len() {
            return None;
        }
        let element = Element {
            id: le32(file, at)?,
            aid: le16(file, at.checked_add(12)?)?,
            body: file.get(at.checked_add(HDR_SIZE)?..elm_end)?,
        };
        // offset += sizeof(*hdr) + elm_size, aligné sur 16. L'en-tête
        // compte 32 octets avec la partie fixe de l'union.
        offset = elm_end.checked_next_multiple_of(RTW89_FW_ELEMENT_ALIGN);
        Some(element)
    })
}

/// Cherche le premier élément `id` à partir de `start` (fin des
/// micrologiciels, alignée sur 16), comme `__rtw89_fw_recognize_elements`
/// (fw.c:1663) puis `rtw89_build_phy_tbl_from_elm` (fw.c:1194) :
/// - un élément dont `aid` n'est ni 0 ni `aid` est ignoré ;
/// - le premier élément retenu l'emporte (`if (*pp) return 1`) ;
/// - une table radio va au chemin `u.reg2.idx` : seul le chemin A (0)
///   est retenu ici.
///
/// Plus strict que Linux, qui ne vérifie que `offset + size < taille` :
/// un élément dont le corps dépasse le fichier arrête le parcours.
#[must_use]
pub fn find(file: &[u8], start: usize, id: u32, aid: u16) -> Option<Reg2<'_>> {
    let element = walk(file, start).find(|e| {
        e.id == id
            && (e.aid == 0 || e.aid == aid)
            && (id != RTW89_FW_ELEMENT_ID_RADIO_A || e.body.first() == Some(&0))
    })?;
    // Les paires suivent `idx` et `rsvd[7]`.
    let regs = element.body.get(REG2_REGS.checked_sub(HDR_SIZE)?..)?;
    let pairs = regs.len() / PAIR;
    Some(Reg2 {
        body: regs.get(..pairs.checked_mul(PAIR)?)?,
    })
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    fn element(id: u32, aid: u16, idx: u8, pairs: &[(u32, u32)]) -> Vec<u8> {
        let size = u32::try_from(pairs.len().checked_mul(8).unwrap()).unwrap();
        let mut e = Vec::new();
        e.extend_from_slice(&id.to_le_bytes());
        e.extend_from_slice(&size.to_le_bytes());
        e.extend_from_slice(&[1, 2, 3, 4]);
        e.extend_from_slice(&aid.to_le_bytes());
        e.extend_from_slice(&[0; 10]);
        e.push(idx);
        e.extend_from_slice(&[0; 7]);
        for (a, d) in pairs {
            e.extend_from_slice(&a.to_le_bytes());
            e.extend_from_slice(&d.to_le_bytes());
        }
        while !e.len().is_multiple_of(16) {
            e.push(0);
        }
        e
    }

    #[test]
    fn finds_tables_in_order() {
        let mut f = std::vec![0xaa; 16];
        f.extend(element(9, 0, 0, &[(1, 1)]));
        f.extend(element(2, 0, 0, &[(0x704, 0x601e_0500), (0x708, 2)]));
        f.extend(element(2, 0, 0, &[(0xdead, 0)]));
        f.extend(element(4, 0, 1, &[(0xb, 0)]));
        f.extend(element(4, 7, 0, &[(0xc, 0)]));
        f.extend(element(4, 0, 0, &[(0xd, 0)]));
        let bb = find(&f, 16, RTW89_FW_ELEMENT_ID_BB_REG, 0).unwrap();
        assert_eq!(bb.len(), 2);
        assert_eq!(
            bb.pairs().collect::<Vec<_>>(),
            [(0x704, 0x601e_0500), (0x708, 2)]
        );
        // Chemin B ignoré, aid étranger ignoré.
        let a = find(&f, 16, RTW89_FW_ELEMENT_ID_RADIO_A, 0).unwrap();
        assert_eq!(a.pairs().collect::<Vec<_>>(), [(0xd, 0)]);
        // aid égal retenu.
        let a = find(&f, 16, RTW89_FW_ELEMENT_ID_RADIO_A, 7).unwrap();
        assert_eq!(a.pairs().collect::<Vec<_>>(), [(0xc, 0)]);
        assert!(find(&f, 16, RTW89_FW_ELEMENT_ID_RF_NCTL, 0).is_none());
    }

    #[test]
    fn truncated_element_stops() {
        let mut f = element(2, 0, 0, &[(1, 2), (3, 4)]);
        f.truncate(40);
        assert!(find(&f, 0, RTW89_FW_ELEMENT_ID_BB_REG, 0).is_none());
        // Taille énorme : pas de débordement.
        let mut f = element(2, 0, 0, &[(1, 2)]);
        f[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(find(&f, 0, RTW89_FW_ELEMENT_ID_BB_REG, 0).is_none());
        assert!(find(&f, usize::MAX - 3, RTW89_FW_ELEMENT_ID_BB_REG, 0).is_none());
    }
}
