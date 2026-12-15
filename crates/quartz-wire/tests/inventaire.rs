//! Protocole de l'inventaire : catalogue du pilote, client, chaque côté
//! tenant l'autre pour hostile.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_essai::campaign;
use quartz_wire::inventory::{
    CHUNK_BYTES, Catalog, Error, LABEL, LINE_BYTES, LINES, Link, OP_COUNT, OP_LINE,
    STATUS_BAD_REQUEST, STATUS_NO_LINE, Section, count, line,
};
use quartz_wire::{Call, Words};

fn call(words: Words) -> Call {
    Call {
        caller: 7,
        label: LABEL,
        bytes: 0,
        handles: 0,
        words,
    }
}

/// Lien direct vers un catalogue.
struct Direct<'a>(&'a Catalog);

impl Link for Direct<'_> {
    type Error = ();

    fn call(&mut self, label: u32, words: Words) -> Result<Words, ()> {
        Ok(self.0.serve(&Call {
            label,
            ..call(words)
        }))
    }
}

fn sample() -> Catalog {
    let mut catalog = Catalog::new();
    assert!(catalog.push(Section::Processor, b"brand", b"Some CPU @ 3.00GHz"));
    assert!(catalog.push(
        Section::Pci,
        b"00:14.0",
        b"1b36:000d class 0c.03.30 driver quartz-xhcid"
    ));
    catalog
}

#[test]
fn the_label_and_the_sizes_are_fixed() {
    assert_eq!(LABEL, 0x5156_0001);
    assert_eq!((LINE_BYTES, CHUNK_BYTES, LINES), (96, 24, 96));
}

#[test]
fn a_client_reads_back_what_the_driver_listed() {
    let catalog = sample();
    let mut link = Direct(&catalog);
    assert_eq!(count(&mut link), Ok(2));
    let first = line(&mut link, 0).unwrap();
    assert_eq!(first.section, Section::Processor);
    assert_eq!(first.label(), "brand");
    assert_eq!(first.value(), "Some CPU @ 3.00GHz");
    let second = line(&mut link, 1).unwrap();
    assert_eq!(second.section, Section::Pci);
    assert_eq!(second.label(), "00:14.0");
    assert_eq!(
        second.value(),
        "1b36:000d class 0c.03.30 driver quartz-xhcid"
    );
    assert_eq!(
        line(&mut link, 2).unwrap_err(),
        Error::Refused(STATUS_NO_LINE)
    );
}

#[test]
fn a_cleared_catalog_is_empty_and_takes_new_lines() {
    // Un pilote dont la liste change (périphériques USB) la refait.
    let mut catalog = sample();
    catalog.clear();
    assert!(catalog.is_empty());
    assert_eq!(
        line(&mut Direct(&catalog), 0).unwrap_err(),
        Error::Refused(STATUS_NO_LINE)
    );
    assert!(catalog.push(Section::Usb, b"00:14.0 port 3", b"1234:abcd"));
    let mut link = Direct(&catalog);
    assert_eq!(count(&mut link), Ok(1));
    let only = line(&mut link, 0).unwrap();
    assert_eq!(
        (only.section, only.label(), only.value()),
        (Section::Usb, "00:14.0 port 3", "1234:abcd")
    );
}

#[test]
fn the_wire_format_of_a_line_is_fixed() {
    let catalog = sample();
    let reply = catalog.serve(&call([OP_LINE, 0, 0, 0]));
    // État 0, longueur 24 (« brand », tabulation, 18 octets), section 1.
    assert_eq!(reply[0], 24 << 8 | 1 << 16);
    assert_eq!(&reply[1].to_le_bytes(), b"brand\tSo");
    let tail = catalog.serve(&call([OP_LINE, 0, 1, 0]));
    assert_eq!(tail, [24 << 8 | 1 << 16, 0, 0, 0]);
    assert_eq!(catalog.serve(&call([OP_COUNT, 0, 0, 0])), [0, 2, 0, 0]);
}

#[test]
fn what_is_not_plain_text_never_enters_the_catalog() {
    let mut catalog = Catalog::new();
    assert!(catalog.push(Section::Processor, b"br\tand", b"a\x00b\xFFc\n"));
    let listed = line(&mut Direct(&catalog), 0).unwrap();
    assert_eq!(listed.label(), "br?and");
    assert_eq!(listed.value(), "a?b?c?");
}

#[test]
fn a_long_value_is_cut_and_a_full_catalog_refuses() {
    let mut catalog = Catalog::new();
    assert!(catalog.push(Section::Acpi, b"tables", &[b'A'; 200]));
    let listed = line(&mut Direct(&catalog), 0).unwrap();
    assert_eq!(listed.value().len(), LINE_BYTES - "tables\t".len());
    // Un libellé qui ne laisse pas de place à la tabulation est refusé.
    assert!(!catalog.push(Section::Acpi, &[b'L'; LINE_BYTES], b""));
    for _ in 1..LINES {
        assert!(catalog.push(Section::Acpi, b"k", b"v"));
    }
    assert!(!catalog.push(Section::Acpi, b"k", b"v"));
    assert_eq!(count(&mut Direct(&catalog)), Ok(LINES));
}

#[test]
fn a_request_that_is_not_exact_is_refused() {
    let catalog = sample();
    let bad = [STATUS_BAD_REQUEST, 0, 0, 0];
    for words in [
        [0, 0, 0, 0],
        [3, 0, 0, 0],
        [OP_COUNT, 1, 0, 0],
        [OP_COUNT, 0, 0, 1],
        [OP_LINE, 0, 4, 0],
        [OP_LINE, 0, 0, 1],
    ] {
        assert_eq!(catalog.serve(&call(words)), bad, "{words:?}");
    }
    for spoiled in [
        Call {
            label: LABEL ^ 1,
            ..call([OP_COUNT, 0, 0, 0])
        },
        Call {
            bytes: 1,
            ..call([OP_COUNT, 0, 0, 0])
        },
        Call {
            handles: 1,
            ..call([OP_COUNT, 0, 0, 0])
        },
    ] {
        assert_eq!(catalog.serve(&spoiled), bad);
    }
    assert_eq!(
        catalog.serve(&call([OP_LINE, 2, 0, 0])),
        [STATUS_NO_LINE, 0, 0, 0]
    );
    assert_eq!(
        catalog.serve(&call([OP_LINE, u64::MAX, 0, 0])),
        [STATUS_NO_LINE, 0, 0, 0]
    );
}

/// Pilote qui répond des mots choisis.
struct Liar(Vec<Words>);

impl Link for Liar {
    type Error = ();

    fn call(&mut self, _: u32, _: Words) -> Result<Words, ()> {
        if self.0.is_empty() {
            Err(())
        } else {
            Ok(self.0.remove(0))
        }
    }
}

#[test]
fn a_reply_that_lies_yields_nothing() {
    let text = u64::from_le_bytes(*b"k\tvalue!");
    let cases: [Vec<Words>; 8] = [
        vec![[0, (LINES + 1) as u64, 0, 0]],            // trop de lignes
        vec![[0, 1, 1, 0]],                             // mot inutilisé non nul
        vec![[97 << 8 | 1 << 16, text, 0, 0]],          // longueur au-delà d'une ligne
        vec![[8 << 8 | 9 << 16, text, 0, 0]],           // section inconnue
        vec![[8 << 8 | 1 << 16 | 1 << 24, text, 0, 0]], // bits au-delà de la section
        vec![[7 << 8 | 1 << 16, text, 0, 0]],           // octet au-delà de la longueur
        vec![[8 << 8 | 1 << 16, u64::from_le_bytes(*b"kXvalue!"), 0, 0]], // pas de tabulation
        vec![[8 << 8 | 1 << 16, u64::from_le_bytes(*b"k\tval\x07e!"), 0, 0]], // pas du texte
    ];
    for (rank, replies) in cases.into_iter().enumerate() {
        let mut liar = Liar(replies);
        let result = if rank < 2 {
            count(&mut liar).map(|_| ())
        } else {
            line(&mut liar, 0).map(|_| ())
        };
        assert_eq!(result, Err(Error::Malformed), "cas {rank}");
    }
    // Une ligne dont les morceaux ne s'accordent pas entre eux.
    let long = [b'a'; 24];
    let mut first = long;
    first[1] = b'\t';
    let chunk = |bytes: &[u8; 24]| {
        let word = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
        [word(0), word(8), word(16)]
    };
    let [a, b, c] = chunk(&first);
    let [d, e, f] = chunk(&long);
    let mut liar = Liar(vec![
        [30 << 8 | 1 << 16, a, b, c],
        [48 << 8 | 1 << 16, d, e, f],
    ]);
    assert_eq!(line(&mut liar, 0).map(|_| ()), Err(Error::Malformed));
    // Deux tabulations : la valeur n'en porte jamais.
    let two = u64::from_le_bytes(*b"k\tva\tue!");
    let mut liar = Liar(vec![[8 << 8 | 1 << 16, two, 0, 0]]);
    assert_eq!(line(&mut liar, 0).map(|_| ()), Err(Error::Malformed));
    // Une longueur au-delà d'une ligne, même sur quatre morceaux de texte.
    let head = 97 << 8 | 1 << 16;
    let mut liar = Liar(vec![
        [head, a, b, c],
        [head, d, e, f],
        [head, d, e, f],
        [head, d, e, f],
    ]);
    assert_eq!(line(&mut liar, 0).map(|_| ()), Err(Error::Malformed));
    assert_eq!(count(&mut Liar(vec![])), Err(Error::Link(())));
    assert_eq!(count(&mut Liar(vec![[5, 0, 0, 0]])), Err(Error::Refused(5)));
}

#[test]
fn fuzz_the_client_survives_any_driver_and_any_catalog_reads_back() {
    campaign("wire-inventaire", |rng| {
        // Un catalogue quelconque se relit tel qu'il a été rangé.
        let mut catalog = Catalog::new();
        let mut expected = Vec::new();
        for _ in 0..rng.below(8) {
            let mut label = vec![0u8; rng.index(12) + 1];
            let mut value = vec![0u8; rng.index(120)];
            rng.fill(&mut label);
            rng.fill(&mut value);
            if catalog.push(Section::Usb, &label, &value) {
                expected.push(label.len());
            }
        }
        let mut link = Direct(&catalog);
        assert_eq!(count(&mut link), Ok(expected.len()));
        for (index, label_len) in expected.iter().enumerate() {
            let listed = line(&mut link, index).unwrap();
            assert_eq!(listed.label().len(), *label_len);
            assert!(listed.label().len() + 1 + listed.value().len() <= LINE_BYTES);
        }
        // Un pilote quelconque : une erreur ou une ligne de texte, jamais
        // une panique.
        let mut replies = Vec::new();
        for _ in 0..4 {
            let header = if rng.chance(1, 2) {
                rng.below(97) << 8 | rng.below(10) << 16
            } else {
                rng.next_u64()
            };
            let mut text = [0u8; 24];
            rng.fill(&mut text);
            if rng.chance(1, 2) {
                for byte in &mut text {
                    *byte = b' ' + *byte % 95;
                }
                text[rng.index(24)] = b'\t';
            }
            let word = |at: usize| u64::from_le_bytes(text[at..at + 8].try_into().unwrap());
            replies.push([header, word(0), word(8), word(16)]);
        }
        if let Ok(listed) = line(&mut Liar(replies), 0) {
            assert!(listed.label().len() + 1 + listed.value().len() <= LINE_BYTES);
        }
    });
}
