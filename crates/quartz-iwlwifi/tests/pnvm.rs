// SPDX-License-Identifier: BSD-3-Clause
//! L'analyse du fichier PNVM, tenu pour hostile (0.39.0, préparée pour le
//! banc J3, pas encore chargée) : parties retenues comme Linux, fichiers
//! mal formés refusés, campagne de fuzz.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use quartz_essai::campaign;
use quartz_iwlwifi::pnvm::{
    BYTES_MAX, CHUNKS_MAX, Card, Error, Pnvm, SEPARATOR, TLV_HW_TYPE, TLV_MEM_DESC, TLV_PNVM_SKU,
    TLV_PNVM_VERSION,
};
use quartz_iwlwifi::ucode::TLV_SEC_RT;

/// Une AX211 : MAC de type 0x44, radio de type 0x10D (« gf »), le SKU de
/// la première partie du vrai fichier.
const CARD: Card = Card {
    sku: [0x0006_10D1, 0, 0],
    hw_rev: 0x0000_0441,
    rf_id: 0x0010_D000,
};
const HW: u32 = 0x010D_0044;

/// Un fichier PNVM : des TLV, chacun complété à 4 octets ; `bounds` garde
/// le début de chacun, et la fin.
#[derive(Clone, Default)]
struct File {
    bytes: Vec<u8>,
    bounds: Vec<usize>,
}

impl File {
    fn tlv(mut self, kind: u32, data: &[u8]) -> Self {
        self.bounds.push(self.bytes.len());
        self.bytes.extend_from_slice(&kind.to_le_bytes());
        self.bytes
            .extend_from_slice(&(data.len() as u32).to_le_bytes());
        self.bytes.extend_from_slice(data);
        while !self.bytes.len().is_multiple_of(4) {
            self.bytes.push(0);
        }
        self
    }

    fn sku(self, sku: [u32; 3]) -> Self {
        let data: Vec<u8> = sku.iter().flat_map(|word| word.to_le_bytes()).collect();
        self.tlv(TLV_PNVM_SKU, &data)
    }

    fn hw(self, pair: u32) -> Self {
        // Linux lit deux mots de 16 bits ; le vrai fichier en donne 12 octets.
        let mut data = pair.to_le_bytes().to_vec();
        data.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
        self.tlv(TLV_HW_TYPE, &data)
    }

    fn version(self, version: u32) -> Self {
        self.tlv(TLV_PNVM_VERSION, &version.to_le_bytes())
    }

    fn chunk(self, offset: u32, data: &[u8]) -> Self {
        let mut bytes = offset.to_le_bytes().to_vec();
        bytes.extend_from_slice(data);
        self.tlv(TLV_SEC_RT, &bytes)
    }

    fn parse(&self) -> Result<Pnvm<'_>, Error> {
        Pnvm::parse(&self.bytes, &CARD)
    }

    fn ends(mut self) -> Self {
        self.bounds.push(self.bytes.len());
        self
    }
}

/// La forme du vrai fichier : quatre parties, la carte dans la deuxième.
fn sample() -> File {
    let mut file = File::default();
    for (sku, data) in [
        ([0x0006_10D1, 3, 0], 0x10),
        (CARD.sku, 0x20),
        ([0x000A_10D1, 0, 0], 0x30),
    ] {
        file = file
            .sku(sku)
            .hw(HW)
            .version(0x9B0C_876B)
            .chunk(0xCAFE_DEAD, &[data; 6])
            .chunk(0xDEAD_CAFE, &[data + 1; 10]);
    }
    file.ends()
}

#[test]
fn the_part_of_the_card_is_retained_like_linux() {
    let file = sample();
    let pnvm = file.parse().unwrap();
    assert_eq!(pnvm.version, Some(0x9B0C_876B));
    let chunks = pnvm.chunks();
    assert_eq!(chunks.len(), 2);
    assert_eq!(
        (chunks[0].offset, chunks[0].data),
        (0xCAFE_DEAD, &[0x20; 6][..])
    );
    assert_eq!(
        (chunks[1].offset, chunks[1].data),
        (0xDEAD_CAFE, &[0x21; 10][..])
    );
    assert_eq!(pnvm.bytes(), 16);
}

#[test]
fn the_types_compared_are_those_of_linux() {
    // `CSR_HW_REV_TYPE` et `CSR_HW_RFID_TYPE` : le pas et la version
    // n'entrent pas.
    let card = Card {
        sku: [0; 3],
        hw_rev: 0xFFF0_044F,
        rf_id: 0xFF10_DFFF,
    };
    assert_eq!((card.mac_type(), card.rf_type()), (0x44, 0x10D));
}

#[test]
fn another_sku_or_another_card_is_not_retained() {
    let other_sku = File::default().sku([1, 2, 3]).hw(HW).chunk(0, &[1]);
    assert_eq!(other_sku.parse().err(), Some(Error::NoMatch));
    let other_mac = File::default().sku(CARD.sku).hw(0x010D_0045).chunk(0, &[1]);
    assert_eq!(other_mac.parse().err(), Some(Error::NoMatch));
    let other_radio = File::default().sku(CARD.sku).hw(0x010E_0044).chunk(0, &[1]);
    assert_eq!(other_radio.parse().err(), Some(Error::NoMatch));
    let no_hw = File::default().sku(CARD.sku).chunk(0, &[1]);
    assert_eq!(no_hw.parse().err(), Some(Error::NoMatch));
    // Une partie qui ne va pas laisse chercher la suivante.
    let later = other_mac.sku(CARD.sku).hw(HW).chunk(7, &[7]);
    assert_eq!(later.parse().unwrap().chunks()[0].offset, 7);
}

#[test]
fn any_hw_type_of_the_part_may_be_the_card() {
    let file = File::default()
        .sku(CARD.sku)
        .hw(0x0001_0002)
        .hw(HW)
        .hw(0x0003_0004)
        .chunk(5, &[5]);
    assert_eq!(file.parse().unwrap().chunks().len(), 1);
}

#[test]
fn an_empty_part_is_skipped_and_the_first_good_one_wins() {
    let file = File::default()
        .sku(CARD.sku)
        .hw(HW)
        .version(1)
        .sku(CARD.sku)
        .hw(HW)
        .version(2)
        .chunk(2, &[2])
        .sku(CARD.sku)
        .hw(HW)
        .version(3)
        .chunk(3, &[3])
        // Une partie d'un autre SKU ferme la précédente : la première bonne
        // reste retenue, quel que soit l'endroit où elle se ferme.
        .sku([9; 3]);
    let pnvm = file.parse().unwrap();
    assert_eq!((pnvm.version, pnvm.chunks()[0].offset), (Some(2), 2));
    assert_eq!(File::default().parse().err(), Some(Error::NoMatch));
}

#[test]
fn the_old_separator_is_skipped_like_linux() {
    let file = File::default()
        .sku(CARD.sku)
        .hw(HW)
        .chunk(SEPARATOR, &[9; 4])
        .chunk(1, &[1]);
    let pnvm = file.parse().unwrap();
    assert_eq!(pnvm.chunks().len(), 1);
    assert_eq!(pnvm.chunks()[0].offset, 1);
}

#[test]
fn unknown_tlvs_are_skipped_like_linux() {
    let file = File::default()
        .sku(CARD.sku)
        .tlv(0xFFFF_FFFF, &[1, 2, 3])
        .hw(HW)
        .tlv(1234, &[])
        .chunk(1, &[1]);
    assert_eq!(file.parse().unwrap().chunks().len(), 1);
}

#[test]
fn a_tlv_outside_the_file_or_without_its_padding_is_refused() {
    let good = File::default().sku(CARD.sku).hw(HW).chunk(1, &[1, 2, 3]);
    // Longueur qui dépasse.
    let mut long = good.clone();
    let at = long.bounds[2];
    long.bytes[at + 4..at + 8].copy_from_slice(&100u32.to_le_bytes());
    assert_eq!(long.parse().err(), Some(Error::Truncated));
    // Complément manquant au dernier TLV.
    let mut unpadded = good.clone();
    unpadded.bytes.pop();
    assert_eq!(unpadded.parse().err(), Some(Error::Truncated));
    // Octets après le dernier TLV, moins qu'un en-tête.
    let mut trailing = good.clone();
    trailing.bytes.extend_from_slice(&[0; 4]);
    assert_eq!(trailing.parse().err(), Some(Error::Truncated));
    // Une longueur de 2^32 - 1 ne déborde pas.
    let mut huge = good;
    huge.bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(huge.parse().err(), Some(Error::Truncated));
}

#[test]
fn a_known_tlv_too_short_is_refused() {
    let short_sku = File::default().tlv(TLV_PNVM_SKU, &[0; 11]);
    assert_eq!(short_sku.parse().err(), Some(Error::Field));
    let short_hw = File::default().sku(CARD.sku).tlv(TLV_HW_TYPE, &[0; 3]);
    assert_eq!(short_hw.parse().err(), Some(Error::Field));
    let short_version = File::default().sku(CARD.sku).tlv(TLV_PNVM_VERSION, &[0; 3]);
    assert_eq!(short_version.parse().err(), Some(Error::Field));
    // Linux calcule ici une longueur négative.
    let short_chunk = File::default()
        .sku(CARD.sku)
        .hw(HW)
        .tlv(TLV_SEC_RT, &[0; 3]);
    assert_eq!(short_chunk.parse().err(), Some(Error::Field));
    let empty_chunk = File::default().sku(CARD.sku).hw(HW).chunk(1, &[]);
    assert_eq!(empty_chunk.parse().err(), Some(Error::Field));
    // Même dans une partie qui ne va pas à la carte.
    let elsewhere = File::default().sku([9; 3]).tlv(TLV_HW_TYPE, &[0; 2]);
    assert_eq!(elsewhere.parse().err(), Some(Error::Field));
}

#[test]
fn a_tlv_before_the_first_sku_is_refused() {
    let file = File::default().hw(HW).sku(CARD.sku).hw(HW).chunk(1, &[1]);
    assert_eq!(file.parse().err(), Some(Error::Orphan));
}

#[test]
fn a_uefi_memory_description_is_refused() {
    let file = File::default()
        .sku([9; 3])
        .tlv(TLV_MEM_DESC, &[0; 16])
        .sku(CARD.sku)
        .hw(HW)
        .chunk(1, &[1]);
    assert_eq!(file.parse().err(), Some(Error::MemDesc));
}

#[test]
fn more_chunks_than_the_card_takes_are_refused_only_for_its_part() {
    let mut full = File::default().sku(CARD.sku).hw(HW);
    for index in 0..CHUNKS_MAX {
        full = full.chunk(index as u32, &[1]);
    }
    assert_eq!(full.parse().unwrap().chunks().len(), CHUNKS_MAX);
    let over = full.clone().chunk(99, &[1]);
    assert_eq!(over.parse().err(), Some(Error::TooMany));
    // Une autre partie trop pleine ne gêne pas.
    let mut other = File::default().sku([9; 3]).hw(HW);
    for index in 0..=CHUNKS_MAX {
        other = other.chunk(index as u32, &[1]);
    }
    let then = other.sku(CARD.sku).hw(HW).chunk(5, &[5]);
    assert_eq!(then.parse().unwrap().chunks().len(), 1);
}

#[test]
fn more_bytes_than_the_bound_are_refused_only_for_its_part() {
    // p6 (relecture de b054d21) : le total des octets d'une partie est
    // borné avant de toucher la part DMA.
    let half = vec![7u8; BYTES_MAX / 2];
    let exact = File::default()
        .sku(CARD.sku)
        .hw(HW)
        .chunk(1, &half)
        .chunk(2, &half);
    assert_eq!(exact.parse().unwrap().bytes(), BYTES_MAX);
    let over = File::default()
        .sku(CARD.sku)
        .hw(HW)
        .chunk(1, &half)
        .chunk(2, &half)
        .chunk(3, &[1]);
    assert_eq!(over.parse().err(), Some(Error::TooBig));
    // Une autre partie trop grosse ne gêne pas, et ne compte pas dans la
    // réserve de pages.
    let other = File::default()
        .sku([9; 3])
        .hw(HW)
        .chunk(1, &half)
        .chunk(2, &half)
        .chunk(3, &[1])
        .sku(CARD.sku)
        .hw(HW)
        .chunk(5, &[5]);
    assert_eq!(other.parse().unwrap().chunks().len(), 1);
    assert_eq!(Pnvm::largest(&other.bytes, true).unwrap(), 2);
}

#[test]
fn the_pages_are_counted_like_the_two_ways_of_linux() {
    let file = File::default()
        .sku(CARD.sku)
        .hw(HW)
        .chunk(1, &[1; 1652])
        .chunk(2, &[2; 12004]);
    let pnvm = file.parse().unwrap();
    assert_eq!(pnvm.sku, CARD.sku);
    // En morceaux : le tableau des adresses, puis 1 et 3 pages.
    assert_eq!(pnvm.pages(true), 5);
    // Bout à bout : 13 656 octets, 4 pages.
    assert_eq!(pnvm.pages(false), 4);
}

#[test]
fn the_reserve_is_the_largest_part_any_card_could_get() {
    let file = File::default()
        .sku([1; 3])
        .hw(0x0001_0001)
        .chunk(1, &[1; 5000])
        .sku(CARD.sku)
        .hw(HW)
        .chunk(1, &[1; 100])
        // Vide : jamais retenue, ne compte pas.
        .sku([2; 3])
        .hw(HW);
    assert_eq!(Pnvm::largest(&file.bytes, true).unwrap(), 3);
    assert_eq!(Pnvm::largest(&file.bytes, false).unwrap(), 2);
    assert_eq!(Pnvm::largest(&[], true).unwrap(), 0);
    // Une partie vide, seule : rien à réserver, pas même la page du
    // tableau (mutant survivant de la passe longue de f4da7ed).
    let empty = File::default().sku(CARD.sku).hw(HW);
    assert_eq!(Pnvm::largest(&empty.bytes, true).unwrap(), 0);
    assert_eq!(Pnvm::largest(&empty.bytes, false).unwrap(), 0);
    let mut broken = file.bytes.clone();
    broken.pop();
    assert_eq!(Pnvm::largest(&broken, true).err(), Some(Error::Truncated));
}

/// Le vrai fichier, s'il est donné (`QUARTZ_IWL_PNVM=<chemin>`) : il
/// n'entre jamais dans le dépôt.
#[test]
fn the_real_file_parses_when_given() {
    let Ok(path) = std::env::var("QUARTZ_IWL_PNVM") else {
        eprintln!("QUARTZ_IWL_PNVM absent : essai sur le vrai fichier sauté");
        return;
    };
    let bytes = std::fs::read(path).unwrap();
    let pnvm = Pnvm::parse(&bytes, &CARD).unwrap();
    eprintln!(
        "version {:08x?}, {} données, {} octets",
        pnvm.version,
        pnvm.chunks().len(),
        pnvm.bytes()
    );
    assert_eq!(pnvm.chunks().len(), 2);
    eprintln!(
        "pages : {} en morceaux, {} bout à bout ; réserve {}",
        pnvm.pages(true),
        pnvm.pages(false),
        Pnvm::largest(&bytes, true).unwrap()
    );
    // Un SKU absent du fichier : rien.
    let other = Card {
        sku: [1, 2, 3],
        ..CARD
    };
    assert_eq!(Pnvm::parse(&bytes, &other).err(), Some(Error::NoMatch));
}

#[test]
fn fuzz_hostile_files_never_panic_nor_read_outside() {
    let base = sample();
    campaign("iwl-pnvm", |rng| {
        let mut bytes = base.bytes.clone();
        match rng.index(4) {
            0 => {
                for _ in 0..=rng.index(8) {
                    let at = rng.index(bytes.len());
                    bytes[at] = rng.byte();
                }
            }
            1 => {
                let bound = base.bounds[rng.index(base.bounds.len() - 1)];
                let length = match rng.index(3) {
                    0 => rng.next_u32(),
                    1 => rng.next_u32() % 0x100,
                    _ => u32::from_le_bytes(bytes[bound + 4..bound + 8].try_into().unwrap())
                        .wrapping_add(rng.next_u32() % 9)
                        .wrapping_sub(4),
                };
                bytes[bound + 4..bound + 8].copy_from_slice(&length.to_le_bytes());
            }
            2 => bytes.truncate(rng.index(bytes.len())),
            _ => {
                let at = rng.index(base.bounds.len() - 1);
                let piece = bytes[base.bounds[at]..base.bounds[at + 1]].to_vec();
                let to = base.bounds[rng.index(base.bounds.len())];
                bytes.splice(to..to, piece);
            }
        }
        let range = bytes.as_ptr_range();
        let card = Card {
            sku: if rng.index(2) == 0 {
                CARD.sku
            } else {
                [rng.next_u32(), 0, 0]
            },
            ..CARD
        };
        let largest = Pnvm::largest(&bytes, true);
        if let Ok(pnvm) = Pnvm::parse(&bytes, &card) {
            assert!(!pnvm.chunks().is_empty() && pnvm.chunks().len() <= CHUNKS_MAX);
            assert!(pnvm.bytes() <= BYTES_MAX);
            // La réserve couvre toute partie retenue.
            assert!(pnvm.pages(true) <= largest.unwrap());
            for chunk in pnvm.chunks() {
                assert!(!chunk.data.is_empty());
                let inside = chunk.data.as_ptr_range();
                assert!(range.start <= inside.start && inside.end <= range.end);
            }
        }
    });
}

#[test]
fn the_offset_a_piece_names_is_never_used() {
    // p6 : ni Linux ni ce pilote ne donnent `offset` à la carte (elle
    // reçoit l'adresse de bus de chaque donnée) ; toute valeur est gardée
    // telle quelle, sans effet sur les octets, ni sur les pages.
    for offset in [0, 1, 0x7FFF_FFFF, 0xDDDD_EEEF, u32::MAX] {
        let file = File::default()
            .sku(CARD.sku)
            .hw(HW)
            .chunk(offset, &[1; 4097]);
        let pnvm = file.parse().unwrap();
        assert_eq!(pnvm.chunks()[0].offset, offset);
        assert_eq!(
            (pnvm.bytes(), pnvm.pages(true), pnvm.pages(false)),
            (4097, 3, 2)
        );
    }
}
