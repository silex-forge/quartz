//! Le fichier du micrologiciel : choix de l'entrée, en-tête, sections.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use quartz_essai::campaign;
use quartz_rtw89::Error;
use quartz_rtw89::firmware::{self, Image, PART_SIZE};

/// Une entrée du fichier : version de puce, type, production.
struct Entry {
    cv: u8,
    kind: u8,
    mp: u8,
    data: Vec<u8>,
}

/// Fichier multi-micrologiciel : en-tête 0xFF, table, puis les entrées.
fn multi(entries: &[Entry]) -> Vec<u8> {
    let mut file = vec![0xFF, entries.len() as u8, 0, 0, 0, 29, 41, 5];
    file.extend_from_slice(&[0; 8]);
    let mut shift = 16 + 16 * entries.len();
    for entry in entries {
        file.extend_from_slice(&[entry.cv, entry.kind, entry.mp, 0]);
        file.extend_from_slice(&(shift as u32).to_le_bytes());
        file.extend_from_slice(&(entry.data.len() as u32).to_le_bytes());
        file.extend_from_slice(&[0; 4]);
        shift += entry.data.len();
    }
    for entry in entries {
        file.extend_from_slice(&entry.data);
    }
    file
}

/// Une section : type, taille, somme de contrôle, adresse de chargement.
#[derive(Clone, Copy)]
struct Sec {
    kind: u8,
    len: usize,
    checksum: bool,
    address: u32,
    mssc: u32,
}

const fn sec(kind: u8, len: usize) -> Sec {
    Sec {
        kind,
        len,
        checksum: false,
        address: 0x1897_0000,
        mssc: 0,
    }
}

/// Un micrologiciel au format d'en-tête 0, avec en-tête dynamique de
/// `dynamic` octets (0 : aucun) ; le contenu de chaque section est rempli
/// d'octets qui disent leur position.
fn image(sections: &[Sec], dynamic: usize) -> Vec<u8> {
    let base = 32 + 16 * sections.len();
    let hdr_len = base + dynamic;
    let mut words = [0u32; 8];
    words[0] = 0x8851_0102;
    words[1] = 0x0529_1D00;
    words[3] = (hdr_len as u32) << 16;
    words[6] = (sections.len() as u32) << 8 | 0x0050_0000;
    words[7] = if dynamic > 0 { 1 << 16 } else { 0 } | 0x07E4;
    let mut bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    for section in sections {
        let w1 = (section.len as u32)
            | u32::from(section.kind) << 24
            | u32::from(section.checksum) << 28;
        for word in [section.address | 0x8000_0000, w1, section.mssc, 0] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }
    if dynamic > 0 {
        bytes.extend_from_slice(&(dynamic as u32).to_le_bytes());
        bytes.resize(hdr_len, 0xD0);
    }
    for (index, section) in sections.iter().enumerate() {
        let total =
            section.len + if section.checksum { 8 } else { 0 } + section.mssc as usize * 512;
        bytes.extend((0..total).map(|at| (at as u8) ^ (index as u8 * 0x40)));
    }
    bytes
}

fn entry(cv: u8, kind: u8, data: Vec<u8>) -> Entry {
    Entry {
        cv,
        kind,
        mp: 0,
        data,
    }
}

#[test]
fn the_closest_version_at_most_the_chip_one_is_chosen() {
    let file = multi(&[
        entry(0, 5, vec![0xA0; 4]),
        entry(2, 5, vec![0xA2; 4]),
        entry(1, 5, vec![0xA1; 4]),
        entry(1, 3, vec![0xB1; 4]),
    ]);
    assert_eq!(firmware::select(&file, 1), Ok(&[0xA1; 4][..]));
    assert_eq!(firmware::select(&file, 0), Ok(&[0xA0; 4][..]));
    assert_eq!(firmware::select(&file, 7), Ok(&[0xA2; 4][..]));
}

#[test]
fn the_ce_firmware_is_preferred_then_the_normal_one() {
    let both = multi(&[entry(1, 1, vec![0x01; 4]), entry(1, 5, vec![0x05; 4])]);
    assert_eq!(firmware::select(&both, 1), Ok(&[0x05; 4][..]));
    let normal = multi(&[entry(1, 1, vec![0x01; 4]), entry(1, 3, vec![0x03; 4])]);
    assert_eq!(firmware::select(&normal, 1), Ok(&[0x01; 4][..]));
}

#[test]
fn production_test_firmware_and_wowlan_are_never_chosen() {
    let mut mp = entry(1, 5, vec![0x0F; 4]);
    mp.mp = 1;
    let file = multi(&[mp, entry(1, 3, vec![0x03; 4])]);
    assert_eq!(firmware::select(&file, 1), Err(Error::Unsupported));
}

#[test]
fn a_legacy_file_is_its_own_firmware() {
    let file = vec![0x02, 1, 2, 3];
    assert_eq!(firmware::select(&file, 1), Ok(&file[..]));
}

#[test]
fn entries_outside_the_file_are_refused() {
    let mut file = multi(&[entry(1, 5, vec![0x05; 4])]);
    file.truncate(file.len() - 1);
    assert_eq!(firmware::select(&file, 1), Err(Error::Corrupt));
    let empty = multi(&[]);
    assert_eq!(firmware::select(&empty, 1), Err(Error::Corrupt));
    let mut table = multi(&[entry(1, 5, vec![0x05; 4])]);
    table[1] = 9;
    assert_eq!(firmware::select(&table, 1), Err(Error::Corrupt));
}

#[test]
fn sections_are_found_after_the_dynamic_header() {
    let sections = [sec(2, 300), sec(1, 120), sec(9, 64)];
    let bytes = image(&sections, 64);
    let parsed = Image::parse(&bytes).unwrap();
    assert_eq!(parsed.version(), [0, 0x1D, 0x29, 0x05]);
    assert_eq!(parsed.sections().len(), 3);
    let base = 32 + 48;
    let mut at = base + 64;
    for (index, (found, wanted)) in parsed.sections().iter().zip(sections).enumerate() {
        assert_eq!(found.kind, wanted.kind);
        assert_eq!(found.address, 0x1897_0000);
        let data = parsed.data(found);
        assert_eq!(data.len(), wanted.len);
        assert_eq!(data, &bytes[at..at + wanted.len], "section {index}");
        at += wanted.len;
    }
}

#[test]
fn the_header_sent_leaves_out_the_dynamic_part_and_sets_the_part_size() {
    let bytes = image(&[sec(2, 300), sec(1, 120)], 64);
    let parsed = Image::parse(&bytes).unwrap();
    let mut out = [0u8; 512];
    let len = parsed.header(&mut out).unwrap();
    assert_eq!(len, 32 + 32);
    assert_eq!(&out[..28], &bytes[..28]);
    assert_eq!(&out[32..len], &bytes[32..len]);
    let w7 = u32::from_le_bytes(out[28..32].try_into().unwrap());
    assert_eq!(w7 & 0xFFFF, PART_SIZE as u32);
    assert_eq!(w7 & !0xFFFF, 1 << 16, "les autres champs restent");
    assert_eq!(parsed.header(&mut [0u8; 63]), Err(Error::Corrupt));
}

#[test]
fn checksums_are_sent_with_their_section() {
    let mut first = sec(2, 100);
    first.checksum = true;
    let bytes = image(&[first, sec(1, 10)], 0);
    let parsed = Image::parse(&bytes).unwrap();
    assert_eq!(parsed.data(&parsed.sections()[0]).len(), 108);
    assert_eq!(
        parsed.data(&parsed.sections()[1]),
        &bytes[bytes.len() - 10..]
    );
}

#[test]
fn security_signatures_are_skipped_not_sent() {
    let mut signed = sec(9, 64);
    signed.mssc = 2;
    let bytes = image(&[signed, sec(1, 10)], 0);
    let parsed = Image::parse(&bytes).unwrap();
    assert_eq!(parsed.data(&parsed.sections()[0]).len(), 64);
    assert_eq!(
        parsed.data(&parsed.sections()[1]),
        &bytes[bytes.len() - 10..]
    );
    let mut formatted = sec(9, 64);
    formatted.mssc = 0xFF;
    let mut bytes = image(&[formatted], 0);
    bytes.truncate(32 + 16 + 64);
    assert_eq!(Image::parse(&bytes), Err(Error::Unsupported));
}

#[test]
fn inconsistent_headers_are_refused() {
    let good = image(&[sec(2, 30), sec(1, 10)], 16);
    assert!(Image::parse(&good).is_ok());
    // Une section de trop, une de moins, aucune, onze.
    for (count, error) in [
        (3u32, Error::Corrupt),
        (1, Error::Corrupt),
        (0, Error::Corrupt),
        (11, Error::Corrupt),
    ] {
        let mut bytes = good.clone();
        bytes[25] = count as u8;
        assert_eq!(Image::parse(&bytes), Err(error), "{count} sections");
    }
    let mut dynamic = good.clone();
    dynamic[32 + 32] = 17;
    assert_eq!(Image::parse(&dynamic), Err(Error::Corrupt));
    let mut version = good.clone();
    version[15] = 1;
    assert_eq!(Image::parse(&version), Err(Error::Unsupported));
    assert_eq!(Image::parse(&good[..good.len() - 1]), Err(Error::Corrupt));
    let mut longer = good.clone();
    longer.push(0);
    assert_eq!(Image::parse(&longer), Err(Error::Corrupt));
    assert_eq!(Image::parse(&good[..20]), Err(Error::Corrupt));
}

#[test]
fn fuzz_parsing_never_panics_and_stays_inside_the_file() {
    let good = image(&[sec(2, 40), sec(1, 20), sec(9, 8)], 16);
    let file = multi(&[entry(1, 5, good.clone()), entry(0, 1, good)]);
    campaign("firmware", |rng| {
        let mut bytes = file.clone();
        for _ in 0..1 + rng.index(8) {
            let at = rng.index(bytes.len());
            bytes[at] = rng.byte();
        }
        if rng.index(4) == 0 {
            bytes.truncate(rng.index(bytes.len()));
        }
        let Ok(suit) = firmware::select(&bytes, rng.byte()) else {
            return;
        };
        if let Ok(parsed) = Image::parse(suit) {
            let mut out = [0u8; 256];
            let _ = parsed.header(&mut out);
            for section in parsed.sections() {
                assert!(parsed.data(section).len() <= suit.len());
            }
        }
    });
}

#[test]
fn a_truncated_file_never_panics_at_any_length() {
    // L'entrée de l'image peut être coupée n'importe où : chaque préfixe
    // d'un fichier valide est refusé ou reste dans ses octets, y compris
    // le fichier vide.
    let good = image(&[sec(2, 40), sec(1, 20), sec(9, 8)], 16);
    let file = multi(&[entry(1, 5, good.clone()), entry(0, 1, good)]);
    for len in 0..=file.len() {
        let prefix = &file[..len];
        let _ = firmware::elements_start(prefix);
        let Ok(suit) = firmware::select(prefix, 1) else {
            continue;
        };
        assert!(suit.len() <= len);
        if let Ok(parsed) = Image::parse(suit) {
            for section in parsed.sections() {
                assert!(parsed.data(section).len() <= suit.len());
            }
        }
    }
}

#[test]
fn elements_start_after_the_last_entry_aligned_on_sixteen() {
    // Table de 16 + 2 × 16 octets, puis 10 et 7 octets : fin à 65, 80.
    let file = multi(&[entry(1, 5, vec![1; 10]), entry(0, 1, vec![2; 7])]);
    assert_eq!(firmware::elements_start(&file), Ok(Some(80)));
    let exact = multi(&[entry(1, 5, vec![1; 16])]);
    assert_eq!(firmware::elements_start(&exact), Ok(Some(48)));
    assert_eq!(firmware::elements_start(&[0x00, 1, 2]), Ok(None));
    assert_eq!(firmware::elements_start(&file[..40]), Err(Error::Corrupt));
    let mut none = file.clone();
    none[1] = 0;
    assert_eq!(firmware::elements_start(&none), Err(Error::Corrupt));
}

#[test]
fn the_real_file_has_its_tables_where_linux_finds_them() {
    // Le fichier n'est jamais dans le dépôt : essai sauté sans lui.
    let Some(file) = std::env::var_os("QUARTZ_RTW89_FW").and_then(|path| std::fs::read(path).ok())
    else {
        return;
    };
    assert_eq!(firmware::elements_start(&file), Ok(Some(1_164_448)));
}
