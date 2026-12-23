// SPDX-License-Identifier: BSD-3-Clause
//! L'analyse du fichier `.ucode`, tenu pour hostile : fichiers bien formés,
//! tronqués, menteurs, et campagne de fuzz.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod common;

use common::fichier::{
    File, TLV_OTHER, pattern, sample, sample_iml, sample_sections, sample_versioned,
};
use quartz_essai::campaign;
use quartz_iwlwifi::ucode::{
    CPU1_CPU2_SEPARATOR, Error, MAX_PAGING_SIZE, MAX_SECTIONS, PAGING_SEPARATOR, Part,
    TLV_ENABLED_CAPABILITIES, TLV_LMAC_DEBUG_ADDRS, TLV_SEC_RT, TLV_UMAC_DEBUG_ADDRS, Ucode,
};

fn parse(file: &File) -> Result<Ucode<'_>, Error> {
    Ucode::parse(&file.bytes)
}

/// Un fichier minimal valable : une LMAC, une UMAC, un IML.
fn minimal() -> File {
    File::new()
        .iml(&[1, 2, 3, 4])
        .section(0x10, &[1])
        .cpu_separator()
        .section(0x20, &[2])
}

#[test]
fn the_sample_file_is_read_part_by_part_without_copy() {
    let file = sample();
    let ucode = parse(&file).unwrap();
    assert_eq!(ucode.version, 89);
    assert_eq!(ucode.build, 7);
    assert_eq!(ucode.iml, sample_iml().as_slice());
    assert_eq!(ucode.paging_size, Some(8192));
    let range = file.bytes.as_ptr_range();
    for (part, expected) in [Part::Lmac, Part::Umac, Part::Paging]
        .into_iter()
        .zip(sample_sections())
    {
        assert_eq!(ucode.count(part), expected.len(), "{part:?}");
        let read: Vec<_> = ucode.sections(part).collect();
        assert_eq!(read.len(), expected.len(), "{part:?}");
        for (section, (offset, data)) in read.iter().zip(&expected) {
            assert_eq!(section.offset, *offset);
            assert_eq!(section.data, data.as_slice());
            // Pris dans le fichier, jamais copié.
            assert!(range.contains(&section.data.as_ptr()));
        }
    }
}

#[test]
fn a_file_shorter_than_its_header_is_refused() {
    let file = sample();
    for len in 0..88 {
        assert_eq!(
            Ucode::parse(&file.bytes[..len]).err(),
            Some(Error::Short),
            "{len}"
        );
    }
}

/// Les longueurs où couper le fichier modèle : toutes hors Miri. Sous
/// Miri, autour de chaque TLV seulement : chaque frontière, chaque coupe
/// dans l'en-tête de 8 octets et les 4 premiers octets de données, et les
/// 4 derniers octets avant la frontière suivante (fin des données ou
/// complément). Ce sont les mêmes chemins de `Ucode::parse` (en-tête
/// incomplet, données ou complément manquants, fichier valable plus
/// court) ; le reste des 25 000 coupes ne fait que les répéter, à plus de
/// 500 s de l'horloge de Miri pour le fichier entier.
fn cuts(file: &File) -> Vec<usize> {
    if !cfg!(miri) {
        return (88..file.bytes.len()).collect();
    }
    let mut cuts = Vec::new();
    for pair in file.bounds.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        cuts.extend(start..end.min(start + 12));
        cuts.extend(end.saturating_sub(4).max(start)..end);
    }
    cuts.sort_unstable();
    cuts.dedup();
    cuts
}

#[test]
fn every_cut_inside_a_tlv_is_refused_as_truncated() {
    let file = sample();
    for len in cuts(&file) {
        let result = Ucode::parse(&file.bytes[..len]);
        if file.bounds.contains(&len) {
            // Coupé entre deux TLV : un fichier plus court, valable ou non,
            // mais jamais lu au-delà de sa fin.
            if let Ok(ucode) = result {
                for part in [Part::Lmac, Part::Umac, Part::Paging] {
                    for section in ucode.sections(part) {
                        let end = section.data.as_ptr_range().end as usize;
                        assert!(end <= file.bytes.as_ptr() as usize + len);
                    }
                }
            }
        } else {
            assert_eq!(result.err(), Some(Error::Truncated), "coupé à {len}");
        }
    }
}

#[test]
fn a_wrong_magic_or_a_non_zero_first_word_is_refused() {
    let mut file = minimal();
    file.bytes[4] ^= 1;
    assert_eq!(parse(&file).err(), Some(Error::Magic));
    let mut file = minimal();
    file.bytes[0] = 1;
    assert_eq!(parse(&file).err(), Some(Error::Magic));
}

#[test]
fn a_tlv_that_claims_more_than_the_file_holds_is_refused() {
    // Le dernier TLV (5 octets, 8 avec le complément) dit 9 octets ou
    // plus : au-delà du fichier. Une longueur de 6 à 8 resterait dans le
    // complément, lu alors comme données, comme sous Linux.
    for lie in [4u32, 0x1000, u32::MAX >> 1, u32::MAX] {
        let mut file = minimal();
        // Le dernier TLV ment sur sa longueur.
        let last = file.bounds[file.bounds.len() - 2];
        let real = u32::from_le_bytes(file.bytes[last + 4..last + 8].try_into().unwrap());
        let claimed = real.saturating_add(lie);
        file.bytes[last + 4..last + 8].copy_from_slice(&claimed.to_le_bytes());
        assert_eq!(parse(&file).err(), Some(Error::Truncated), "{claimed}");
    }
}

#[test]
fn a_missing_padding_or_trailing_bytes_are_refused() {
    let mut file = minimal().tlv(TLV_OTHER, &[7, 7, 7]);
    file.bytes.pop();
    assert_eq!(parse(&file).err(), Some(Error::Truncated));
    for extra in 1..8 {
        let mut file = minimal();
        file.bytes.extend(std::iter::repeat_n(0, extra));
        assert_eq!(parse(&file).err(), Some(Error::Truncated), "{extra}");
    }
}

#[test]
fn a_section_too_short_for_its_offset_or_empty_is_refused() {
    for body in [&[][..], &[1], &[1, 2, 3]] {
        let file = minimal().tlv(TLV_SEC_RT, body);
        assert_eq!(parse(&file).err(), Some(Error::Section), "{body:?}");
    }
    let file = minimal().section(0x30, &[]);
    assert_eq!(parse(&file).err(), Some(Error::Section));
}

#[test]
fn separators_out_of_place_are_refused() {
    // La pagination avant l'UMAC.
    let file = File::new()
        .iml(&[1])
        .section(0x10, &[1])
        .paging_separator()
        .section(0x20, &[2]);
    assert_eq!(parse(&file).err(), Some(Error::Section));
    // Deux séparateurs LMAC/UMAC.
    let file = minimal().cpu_separator().section(0x30, &[3]);
    assert_eq!(parse(&file).err(), Some(Error::Section));
    // Un troisième séparateur.
    let file = minimal()
        .paging_separator()
        .section(0, &[3])
        .paging_separator();
    assert_eq!(parse(&file).err(), Some(Error::Section));
    // Les séparateurs ne comptent pas comme sections, même suivis d'octets.
    let file = File::new()
        .iml(&[1])
        .section(0x10, &[1])
        .section(CPU1_CPU2_SEPARATOR, &[9, 9])
        .section(0x20, &[2])
        .section(PAGING_SEPARATOR, &[9]);
    let ucode = parse(&file).unwrap();
    assert_eq!(
        [Part::Lmac, Part::Umac, Part::Paging].map(|part| ucode.count(part)),
        [1, 1, 0]
    );
}

#[test]
fn at_most_64_sections_per_part() {
    for part in 0..3 {
        for count in [MAX_SECTIONS, MAX_SECTIONS + 1] {
            let mut file = File::new().iml(&[1]);
            for index in 0..3 {
                let sections = if index == part { count } else { 1 };
                for at in 0..sections {
                    file = file.section(at as u32 * 4, &[index as u8]);
                }
                file = match index {
                    0 => file.cpu_separator(),
                    1 => file.paging_separator(),
                    _ => file,
                };
            }
            let result = parse(&file);
            if count == MAX_SECTIONS {
                assert_eq!(
                    result
                        .unwrap()
                        .count([Part::Lmac, Part::Umac, Part::Paging][part]),
                    count
                );
            } else {
                assert_eq!(result.err(), Some(Error::TooMany), "part {part}");
            }
        }
    }
}

#[test]
fn a_repeated_iml_or_paging_size_is_refused() {
    assert_eq!(parse(&minimal().iml(&[5])).err(), Some(Error::Duplicate));
    assert_eq!(
        parse(&minimal().paging(4096).paging(4096)).err(),
        Some(Error::Duplicate)
    );
    // Un IML vide compte : un second, même plein, est refusé.
    let file = File::new()
        .iml(&[])
        .iml(&[1])
        .section(0x10, &[1])
        .cpu_separator()
        .section(0x20, &[2]);
    assert_eq!(parse(&file).err(), Some(Error::Duplicate));
}

#[test]
fn the_paging_size_is_checked_like_linux() {
    assert_eq!(
        parse(&minimal().paging(MAX_PAGING_SIZE))
            .unwrap()
            .paging_size,
        Some(MAX_PAGING_SIZE)
    );
    assert_eq!(parse(&minimal().paging(0)).unwrap().paging_size, Some(0));
    // 32 blocs de 8 pages de 4 Kio, soit 1 Mio (`MAX_PAGING_IMAGE_SIZE`).
    assert_eq!(MAX_PAGING_SIZE, 1 << 20);
    for size in [(1 << 20) + 4096, 4095, 4097, u32::MAX] {
        assert_eq!(
            parse(&minimal().paging(size)).err(),
            Some(Error::Paging),
            "{size}"
        );
    }
    for body in [&[0u8, 0x10, 0][..], &[0, 0x10, 0, 0, 0], &[0; 8]] {
        assert_eq!(
            parse(&minimal().tlv(32, body)).err(),
            Some(Error::Paging),
            "{body:?}"
        );
    }
}

#[test]
fn a_file_without_iml_lmac_or_umac_is_refused() {
    let no_iml = File::new()
        .section(0x10, &[1])
        .cpu_separator()
        .section(0x20, &[2]);
    assert_eq!(parse(&no_iml).err(), Some(Error::Missing));
    let empty_iml = File::new()
        .iml(&[])
        .section(0x10, &[1])
        .cpu_separator()
        .section(0x20, &[2]);
    assert_eq!(parse(&empty_iml).err(), Some(Error::Missing));
    let no_umac = File::new().iml(&[1]).section(0x10, &[1]);
    assert_eq!(parse(&no_umac).err(), Some(Error::Missing));
    let no_umac = File::new().iml(&[1]).section(0x10, &[1]).cpu_separator();
    assert_eq!(parse(&no_umac).err(), Some(Error::Missing));
    let no_lmac = File::new().iml(&[1]).cpu_separator().section(0x20, &[2]);
    assert_eq!(parse(&no_lmac).err(), Some(Error::Missing));
}

#[test]
fn unknown_tlvs_are_skipped() {
    let file = File::new()
        .tlv(0xFFFF_FFFF, &pattern(3, 77))
        .tlv(TLV_OTHER, &[])
        .iml(&[1])
        .section(0x10, &[1])
        .tlv(TLV_OTHER, &[1])
        .cpu_separator()
        .section(0x20, &[2]);
    let ucode = parse(&file).unwrap();
    assert_eq!(ucode.sections(Part::Umac).next().unwrap().data, &[2]);
}

#[test]
fn fuzz_hostile_files_never_panic_nor_read_outside() {
    let base = sample();
    campaign("iwl-ucode", |rng| {
        let mut bytes = base.bytes.clone();
        match rng.index(4) {
            // Octets changés au hasard.
            0 => {
                for _ in 0..=rng.index(8) {
                    let at = rng.index(bytes.len());
                    bytes[at] = rng.byte();
                }
            }
            // Une longueur de TLV changée.
            1 => {
                let bound = base.bounds[rng.index(base.bounds.len() - 1)];
                let length = match rng.index(3) {
                    0 => rng.next_u32(),
                    1 => rng.next_u32() % 0x4000,
                    _ => u32::from_le_bytes(bytes[bound + 4..bound + 8].try_into().unwrap())
                        .wrapping_add(rng.next_u32() % 9)
                        .wrapping_sub(4),
                };
                bytes[bound + 4..bound + 8].copy_from_slice(&length.to_le_bytes());
            }
            // Coupé n'importe où.
            2 => bytes.truncate(rng.index(bytes.len())),
            // Un TLV répété ou déplacé.
            _ => {
                let at = rng.index(base.bounds.len() - 1);
                let piece = bytes[base.bounds[at]..base.bounds[at + 1]].to_vec();
                let to = base.bounds[rng.index(base.bounds.len())];
                bytes.splice(to..to, piece);
            }
        }
        let range = bytes.as_ptr_range();
        if let Ok(ucode) = Ucode::parse(&bytes) {
            assert!(!ucode.iml.is_empty());
            for part in [Part::Lmac, Part::Umac, Part::Paging] {
                let sections: Vec<_> = ucode.sections(part).collect();
                assert_eq!(sections.len(), ucode.count(part));
                assert!(sections.len() <= MAX_SECTIONS);
                for section in sections {
                    assert!(!section.data.is_empty());
                    let inside = section.data.as_ptr_range();
                    assert!(range.start <= inside.start && inside.end <= range.end);
                }
            }
        }
    });
}

#[test]
fn notification_versions_are_looked_up_like_linux() {
    let file = sample_versioned();
    let ucode = parse(&file).unwrap();
    assert_eq!(ucode.notif_version(0x0, 0x1), Some(6));
    assert_eq!(ucode.notif_version(0xC, 0x2), Some(4));
    // Absente, ou à 0 sans valeur connue : rien à dire, la version par
    // défaut de l'appelant vaut (`iwl_fw_lookup_notif_ver`, `def`).
    assert_eq!(ucode.notif_version(0x2, 0x3), Some(0));
    assert_eq!(ucode.notif_version(0xC, 0x9), None);
    // Le numéro seul ne suffit pas : 2 n'est connu qu'au groupe 0xC.
    assert_eq!(ucode.notif_version(0x0, 0x2), None);
    // 99 (`IWL_FW_CMD_VER_UNKNOWN`) vaut absente.
    let unknown = minimal().versions(&[(0x2, 0xC, 1, 99)]);
    assert_eq!(parse(&unknown).unwrap().notif_version(0xC, 0x2), None);
    // Sans TLV de versions : rien.
    assert_eq!(parse(&minimal()).unwrap().notif_version(0x0, 0x1), None);
}

#[test]
fn a_repeated_version_table_is_refused_and_a_ragged_one_cut_like_linux() {
    let twice = minimal()
        .versions(&[(1, 0, 1, 6)])
        .versions(&[(1, 0, 1, 6)]);
    assert_eq!(parse(&twice).err(), Some(Error::Duplicate));
    // Une longueur qui n'est pas un multiple de 4 : Linux garde les
    // entrées entières et laisse le reste.
    let ragged = minimal().tlv(
        quartz_iwlwifi::ucode::TLV_CMD_VERSIONS,
        &[2, 0xC, 1, 4, 9, 9],
    );
    let ucode = parse(&ragged).unwrap();
    assert_eq!(ucode.notif_version(0xC, 0x2), Some(4));
    assert_eq!(ucode.notif_version(0x9, 0x9), None);
}

/// Le vrai fichier, s'il est donné (`QUARTZ_IWL_UCODE=<chemin>`) : il
/// n'entre jamais dans le dépôt.
#[test]
fn the_real_file_parses_when_given() {
    let Ok(path) = std::env::var("QUARTZ_IWL_UCODE") else {
        eprintln!("QUARTZ_IWL_UCODE absent : essai sur le vrai fichier sauté");
        return;
    };
    let bytes = std::fs::read(path).unwrap();
    let ucode = Ucode::parse(&bytes).unwrap();
    let counts = [Part::Lmac, Part::Umac, Part::Paging].map(|part| ucode.count(part));
    let layout = quartz_iwlwifi::boot::Layout::of(&ucode).unwrap();
    eprintln!(
        "version {}, IML {} octets, sections {counts:?}, pagination {:?}, {} pages DMA",
        ucode.version,
        ucode.iml.len(),
        ucode.paging_size,
        layout.pages()
    );
    assert!(layout.pages() <= 512);
    // Ce que J3 lit : ALIVE en version 6, `NVM_GET_INFO` en version 4.
    assert_eq!(ucode.notif_version(0x0, 0x1), Some(6));
    assert_eq!(ucode.notif_version(0xC, 0x2), Some(4));
    // Les tables d'erreur où Linux les lit (TLV 55 et 54 du fichier 89).
    assert_eq!(ucode.error_tables, [Some(0x002F_7208), Some(0x0024_B5C0)]);
    // Le PNVM s'y donne en morceaux ; avec le vrai PNVM, la part entière.
    assert!(ucode.fragmented_pnvm);
    if let Ok(path) = std::env::var("QUARTZ_IWL_PNVM") {
        let pnvm = std::fs::read(path).unwrap();
        let reserve = quartz_iwlwifi::pnvm::Pnvm::largest(&pnvm, true).unwrap();
        let pages = layout.with_pnvm(reserve).unwrap().pages();
        eprintln!("PNVM : réserve de {reserve} pages, part de {pages} pages");
        assert!(pages <= 512);
    }
}

// Les adresses des tables d'erreur que le fichier donne (0.39.0, relecture
// du correctif, n1) : Linux les prend au fichier, masquées de
// `FW_ADDR_CACHE_CONTROL` ; si l'ALIVE en dit d'autres, il avertit et
// prend celles de l'ALIVE (`fw/dbg.h`) : J3, lui, ne lit alors rien.

#[test]
fn the_file_gives_where_its_error_tables_are_like_linux() {
    assert_eq!(parse(&minimal()).unwrap().error_tables, [None, None]);
    let file = minimal().error_tables(0xC02F_7208, 0x8024_B5C0);
    assert_eq!(
        parse(&file).unwrap().error_tables,
        [Some(0x002F_7208), Some(0x0024_B5C0)]
    );
    // L'une sans l'autre.
    let mut lmac = 0x2F_7208u32.to_le_bytes().to_vec();
    lmac.resize(32, 0);
    let file = minimal().tlv(TLV_LMAC_DEBUG_ADDRS, &lmac);
    assert_eq!(
        parse(&file).unwrap().error_tables,
        [Some(0x002F_7208), None]
    );
}

#[test]
fn error_table_addresses_of_the_wrong_length_or_given_twice_are_refused() {
    // Linux refuse le fichier entier (`invalid_tlv_len`).
    for (kind, length) in [
        (TLV_LMAC_DEBUG_ADDRS, 0),
        (TLV_LMAC_DEBUG_ADDRS, 4),
        (TLV_LMAC_DEBUG_ADDRS, 31),
        (TLV_LMAC_DEBUG_ADDRS, 33),
        (TLV_UMAC_DEBUG_ADDRS, 0),
        (TLV_UMAC_DEBUG_ADDRS, 4),
        (TLV_UMAC_DEBUG_ADDRS, 7),
        (TLV_UMAC_DEBUG_ADDRS, 9),
    ] {
        let file = minimal().tlv(kind, &vec![0x10; length]);
        assert_eq!(
            parse(&file).err(),
            Some(Error::DebugAddrs),
            "{kind} {length}"
        );
    }
    let twice = minimal().error_tables(0x10, 0x20).error_tables(0x10, 0x20);
    assert_eq!(parse(&twice).err(), Some(Error::Duplicate));
    let mut umac = 0x20u32.to_le_bytes().to_vec();
    umac.resize(8, 0);
    let twice = minimal()
        .tlv(TLV_UMAC_DEBUG_ADDRS, &umac)
        .tlv(TLV_UMAC_DEBUG_ADDRS, &umac);
    assert_eq!(parse(&twice).err(), Some(Error::Duplicate));
}

#[test]
fn the_fragmented_pnvm_capability_is_read_like_linux() {
    // `IWL_UCODE_TLV_CAPA_FRAGMENTED_PNVM_IMG` : mot 1, bit 0.
    assert!(!parse(&minimal()).unwrap().fragmented_pnvm);
    assert!(
        parse(&minimal().capabilities(1, 1))
            .unwrap()
            .fragmented_pnvm
    );
    // Un autre mot, un autre bit, ou un rang trop grand : sans effet.
    for (index, flags) in [(0, 1), (1, 2), (2, 1), (u32::MAX, u32::MAX)] {
        let file = minimal().capabilities(index, flags);
        assert!(!parse(&file).unwrap().fragmented_pnvm, "{index} {flags:#x}");
    }
    // Plusieurs mots : chacun compte.
    let both = minimal().capabilities(0, u32::MAX).capabilities(1, 1);
    assert!(parse(&both).unwrap().fragmented_pnvm);
    // Linux refuse le fichier entier (`invalid_tlv_len`).
    for length in [0, 4, 7, 9, 12] {
        let file = minimal().tlv(TLV_ENABLED_CAPABILITIES, &vec![1; length]);
        assert_eq!(parse(&file).err(), Some(Error::Capabilities), "{length}");
    }
}
