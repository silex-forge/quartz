//! Régions de mémoire partagée d'un périphérique virtio sur PCI (capacité
//! de type 8) : espaces de configuration fabriqués, sains puis menteurs.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_banc::norme::{constant, field, size};
use quartz_banc::pci::Sim;
use quartz_essai::{XorShift, campaign};
use quartz_pci::inspect;
use quartz_virtio::transport::{
    MAX_SHARED, Shared, SharedError, SharedRegions, locate, locate_shared, memory_bases,
    window_clear, window_clear_of,
};

/// Corps d'une capacité virtio ordinaire (après l'identifiant et le lien).
fn body(kind: u8, bar: u8, offset: u32, length: u32, multiplier: Option<u32>) -> Vec<u8> {
    let mut body = vec![
        if multiplier.is_some() { 20 } else { 16 },
        kind,
        bar,
        0,
        0,
        0,
    ];
    body.extend_from_slice(&offset.to_le_bytes());
    body.extend_from_slice(&length.to_le_bytes());
    if let Some(multiplier) = multiplier {
        body.extend_from_slice(&multiplier.to_le_bytes());
    }
    body
}

/// Corps d'une capacité de mémoire partagée : `virtio_pci_cap64`, de 24
/// octets, l'identifiant de la région dans l'octet `id`.
fn shared(id: u8, bar: u8, offset: u64, length: u64) -> Vec<u8> {
    let mut body = vec![24, 8, bar, id, 0, 0];
    body.extend_from_slice(&(offset as u32).to_le_bytes());
    body.extend_from_slice(&(length as u32).to_le_bytes());
    body.extend_from_slice(&((offset >> 32) as u32).to_le_bytes());
    body.extend_from_slice(&((length >> 32) as u32).to_le_bytes());
    body
}

#[test]
fn the_capability_is_laid_out_as_the_published_headers_say() {
    // La capacité fabriquée ici (octets après l'identifiant et le lien)
    // suit `virtio_pci_cap64` des en-têtes publiés : c'est contre eux que
    // la lecture est jugée, pas contre une disposition écrite deux fois de
    // la même main.
    assert_eq!(constant("VIRTIO_PCI_CAP_SHARED_MEMORY_CFG"), 8);
    assert_eq!(size("virtio_pci_cap64"), 24);
    let mut whole = vec![0x09, 0];
    whole.extend(shared(
        0x5A,
        3,
        0x1122_3344_5566_7000,
        0x0FED_CBA9_8765_4000,
    ));
    assert_eq!(whole.len(), 24);
    let at = |name: &str| {
        let (at, width) = field(&format!("virtio_pci_cap64.{name}"));
        whole[at..at + width]
            .iter()
            .rev()
            .fold(0u64, |value, byte| value << 8 | u64::from(*byte))
    };
    assert_eq!(at("cap.cap_len"), 24);
    assert_eq!(at("cap.cfg_type"), 8);
    assert_eq!(at("cap.bar"), 3);
    assert_eq!(at("cap.id"), 0x5A);
    assert_eq!(at("cap.offset"), 0x5566_7000);
    assert_eq!(at("cap.length"), 0x8765_4000);
    assert_eq!(at("offset_hi"), 0x1122_3344);
    assert_eq!(at("length_hi"), 0x0FED_CBA9);
}

/// Taille de la fenêtre de l'hôte de la carte d'essai : 8 Gio, pour que les
/// moitiés hautes comptent.
const WINDOW: u64 = 8 << 30;

/// Carte graphique à la façon de QEMU : structures dans le BAR 4, MSI-X
/// dans le BAR 1, fenêtre de l'hôte dans le BAR 2 (64 bits).
fn card() -> Sim {
    let mut sim = Sim::endpoint();
    sim.memory32(1, 0xFEB0_0000, 0x1000, false);
    sim.memory64(2, 0x8_0000_0000, WINDOW);
    sim.memory64(4, 0xFE00_0000, 0x10000);
    sim.capability(0x40, 0x09, &body(1, 4, 0, 0x38, None));
    sim.capability(0x50, 0x09, &body(3, 4, 0x1000, 1, None));
    sim.capability(0x60, 0x09, &body(4, 4, 0x2000, 0x1000, None));
    sim.capability(0x70, 0x09, &body(2, 4, 0x3000, 0x1000, Some(4)));
    sim.msix(0x88, 4, (1, 0), (1, 0x800));
    sim
}

fn found(sim: &mut Sim) -> Result<SharedRegions, SharedError> {
    let function = inspect(sim).unwrap();
    let locations = locate(sim, &function).unwrap();
    locate_shared(sim, &function, &locations)
}

#[test]
fn a_card_without_shared_memory_has_none() {
    let regions = found(&mut card()).unwrap();
    assert_eq!(regions.iter().count(), 0);
    assert_eq!(regions.get(1), None);
}

#[test]
fn the_host_window_is_found_whole_with_its_high_halves() {
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(1, 2, 0, WINDOW));
    let regions = found(&mut sim).unwrap();
    let window = Shared {
        id: 1,
        bar: 2,
        offset: 0,
        length: WINDOW,
    };
    assert_eq!(regions.get(1), Some(window));
    assert_eq!(regions.get(0), None);
    assert_eq!(regions.iter().collect::<Vec<_>>(), [window]);
    // Une région qui commence au-delà de 4 Gio dans son BAR.
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(7, 2, 5 << 30, 1 << 30));
    assert_eq!(
        found(&mut sim).unwrap().get(7),
        Some(Shared {
            id: 7,
            bar: 2,
            offset: 5 << 30,
            length: 1 << 30,
        })
    );
}

#[test]
fn a_region_says_which_frames_of_the_machine_it_covers() {
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(1, 2, 5 << 30, 1 << 30));
    let function = inspect(&mut sim).unwrap();
    let window = found(&mut sim).unwrap().get(1).unwrap();
    // Le BAR 2 est à 32 Gio : la région commence 5 Gio plus loin.
    assert_eq!(
        window.frames(&function),
        Some(((0x8_0000_0000 + (5 << 30)) / 4096, (1 << 30) / 4096))
    );
    let moved = |change: &dyn Fn(&mut quartz_pci::Bar)| {
        let mut function = function;
        change(function.bars[2].as_mut().unwrap());
        window.frames(&function)
    };
    // Un BAR que le micrologiciel n'a pas posé, ou pas au début d'une page.
    assert_eq!(moved(&|bar| bar.address = 0), None);
    assert_eq!(moved(&|bar| bar.address += 0x800), None);
    // Un BAR de ports.
    assert_eq!(moved(&|bar| bar.kind = quartz_pci::BarKind::Io), None);
    // Un BAR devenu trop court pour la région.
    assert!(moved(&|bar| bar.size = 6 << 30).is_some());
    assert_eq!(moved(&|bar| bar.size = (6 << 30) - 4096), None);
    // Une fin au-delà de ce qu'une adresse physique peut dire (52 bits),
    // ou qui déborde de 64 bits.
    assert_eq!(
        moved(&|bar| bar.address = (1 << 52) - (6 << 30)),
        Some((((1_u64 << 52) - (1 << 30)) / 4096, (1 << 30) / 4096))
    );
    assert_eq!(
        moved(&|bar| bar.address = (1 << 52) - (6 << 30) + 4096),
        None
    );
    assert_eq!(moved(&|bar| bar.address = u64::MAX - 0xFFF), None);
    // Un BAR absent, ou un numéro que la carte n'a pas.
    let mut without = function;
    without.bars[2] = None;
    assert_eq!(window.frames(&without), None);
    assert_eq!(Shared { bar: 6, ..window }.frames(&function), None);
    // Une région faite à la main, hors pages : rien.
    assert_eq!(
        Shared {
            offset: 0x800,
            ..window
        }
        .frames(&function),
        None
    );
    assert_eq!(
        Shared {
            length: 0x800,
            ..window
        }
        .frames(&function),
        None
    );
    assert_eq!(
        Shared {
            length: 0,
            ..window
        }
        .frames(&function),
        None
    );
}

#[test]
fn locating_shared_memory_writes_nothing() {
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(1, 2, 0, WINDOW));
    let function = inspect(&mut sim).unwrap();
    let locations = locate(&mut sim, &function).unwrap();
    let writes = sim.writes.len();
    locate_shared(&mut sim, &function, &locations).unwrap();
    assert_eq!(sim.writes.len(), writes);
}

#[test]
fn several_regions_are_kept_apart() {
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(1, 2, 0, 1 << 30));
    sim.capability(0xC0, 0x09, &shared(2, 2, 1 << 30, 1 << 30));
    let regions = found(&mut sim).unwrap();
    assert_eq!(regions.iter().count(), 2);
    assert_eq!(regions.get(2).unwrap().offset, 1 << 30);
}

#[test]
fn a_region_that_leaves_its_bar_is_refused() {
    for (offset, length) in [
        (0, WINDOW + 0x1000),
        (0x1000, WINDOW),
        (WINDOW, 0x1000),
        // La somme déborde de 64 bits.
        (!0xFFF_u64, 0x2000),
        (0x1000, !0xFFF_u64),
    ] {
        let mut sim = card();
        sim.capability(0xA0, 0x09, &shared(1, 2, offset, length));
        assert_eq!(
            found(&mut sim),
            Err(SharedError::Range),
            "{offset:#x}+{length:#x}"
        );
    }
}

#[test]
fn an_empty_region_is_refused() {
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(1, 2, 0x1000, 0));
    assert_eq!(found(&mut sim), Err(SharedError::Empty));
}

#[test]
fn a_region_not_made_of_whole_pages_is_refused() {
    // Une région se projette par pages : mal alignée, elle ferait projeter
    // avec elle ce qui partage ses pages.
    for (offset, length) in [(0x800, 0x1000), (0, 0x1800), (4, 0x1000), (0, 1)] {
        let mut sim = card();
        sim.capability(0xA0, 0x09, &shared(1, 2, offset, length));
        assert_eq!(
            found(&mut sim),
            Err(SharedError::Alignment),
            "{offset:#x}+{length:#x}"
        );
    }
}

#[test]
fn a_bar_that_is_absent_or_of_ports_is_refused() {
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(1, 0, 0, 0x1000));
    assert_eq!(found(&mut sim), Err(SharedError::Bar));
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(1, 6, 0, 0x1000));
    assert_eq!(found(&mut sim), Err(SharedError::Bar));
    let mut sim = card();
    sim.io(0, 0xC000, 0xFFFF_FF00);
    sim.capability(0xA0, 0x09, &shared(1, 0, 0, 0x1000));
    assert_eq!(found(&mut sim), Err(SharedError::Bar));
}

#[test]
fn a_region_over_a_structure_of_the_card_is_refused() {
    // Commune (0, 0x38), ISR (0x1000, 1), périphérique (0x2000, 0x1000),
    // notifications (0x3000, 0x1000), toutes dans le BAR 4 : une région
    // partagée qui en touche une donnerait ses registres à qui la projette.
    for (offset, length) in [
        (0, 0x1000),
        (0x1000, 0x1000),
        (0x2000, 0x1000),
        (0x3000, 0x1000),
        (0, 0x10000),
        (0x3000, 0x2000),
    ] {
        let mut sim = card();
        sim.capability(0xA0, 0x09, &shared(1, 4, offset, length));
        assert_eq!(
            found(&mut sim),
            Err(SharedError::Overlap),
            "{offset:#x}+{length:#x}"
        );
    }
    // Juste après la dernière structure : admis.
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(1, 4, 0x4000, 0x1000));
    found(&mut sim).unwrap();
}

#[test]
fn a_region_over_the_msix_table_is_refused() {
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(1, 1, 0, 0x1000));
    assert_eq!(found(&mut sim), Err(SharedError::MsiX));
    // Les bits en attente, sur une autre page que la table.
    let wide = |region: Vec<u8>| {
        let mut sim = Sim::endpoint();
        sim.memory32(1, 0xFEB0_0000, 0x4000, false);
        sim.memory64(4, 0xFE00_0000, 0x10000);
        sim.capability(0x40, 0x09, &body(1, 4, 0, 0x38, None));
        sim.capability(0x50, 0x09, &body(3, 4, 0x1000, 1, None));
        sim.capability(0x70, 0x09, &body(2, 4, 0x3000, 0x1000, Some(4)));
        sim.msix(0x88, 4, (1, 0), (1, 0x1000));
        sim.capability(0xA0, 0x09, &region);
        found(&mut sim)
    };
    assert_eq!(wide(shared(1, 1, 0x1000, 0x1000)), Err(SharedError::MsiX));
    assert_eq!(wide(shared(1, 1, 0, 0x1000)), Err(SharedError::MsiX));
    wide(shared(1, 1, 0x2000, 0x2000)).unwrap();
}

#[test]
fn two_regions_that_overlap_or_share_an_identifier_are_refused() {
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(1, 2, 0, 0x2000));
    sim.capability(0xC0, 0x09, &shared(2, 2, 0x1000, 0x2000));
    assert_eq!(found(&mut sim), Err(SharedError::Overlap));
    let mut sim = card();
    sim.capability(0xA0, 0x09, &shared(1, 2, 0, 0x1000));
    sim.capability(0xC0, 0x09, &shared(1, 2, 0x1000, 0x1000));
    assert_eq!(found(&mut sim), Err(SharedError::Duplicate));
}

#[test]
fn a_capability_too_short_or_cut_is_refused() {
    // Longueur annoncée de 16 : les moitiés hautes manquent.
    let mut sim = card();
    let mut short = shared(1, 2, 0, 0x1000);
    short[0] = 16;
    sim.capability(0xA0, 0x09, &short);
    assert_eq!(found(&mut sim), Err(SharedError::Capability));
    // Capacité qui sort de l'espace de configuration.
    let mut sim = card();
    sim.capability(0xEC, 0x09, &shared(1, 2, 0, 0x1000)[..18]);
    assert_eq!(found(&mut sim), Err(SharedError::Capability));
}

#[test]
fn more_regions_than_kept_are_refused() {
    // Sans MSI-X ni configuration propre, pour avoir la place de cinq
    // capacités de 24 octets, de 0x88 à 0xFF.
    let mut sim = Sim::endpoint();
    sim.memory64(2, 0x8_0000_0000, WINDOW);
    sim.memory64(4, 0xFE00_0000, 0x10000);
    sim.capability(0x40, 0x09, &body(1, 4, 0, 0x38, None));
    sim.capability(0x50, 0x09, &body(3, 4, 0x1000, 1, None));
    sim.capability(0x70, 0x09, &body(2, 4, 0x3000, 0x1000, Some(4)));
    assert_eq!(MAX_SHARED, 4);
    for rank in 0..=MAX_SHARED as u8 {
        let at = u64::from(rank) << 20;
        sim.capability(0x88 + rank * 0x18, 0x09, &shared(rank, 2, at, 0x1000));
        if rank + 1 == MAX_SHARED as u8 {
            // Quatre tiennent.
            assert_eq!(found(&mut sim).unwrap().iter().count(), 4);
        }
    }
    assert_eq!(found(&mut sim), Err(SharedError::TooMany));
}

#[test]
fn hostile_capabilities_never_give_a_region_outside_its_bar() {
    campaign("virtio-partage", |rng: &mut XorShift| {
        let mut sim = card();
        let pick = |rng: &mut XorShift| match rng.below(4) {
            0 => rng.next_u64(),
            1 => rng.below(WINDOW + 0x3000) & !0xFFF,
            2 => rng.below(0x12000),
            _ => rng.below(16) << 12,
        };
        let count = 1 + rng.below(2) as u8;
        for rank in 0..count {
            let bar = [1, 2, 4, 0, 5][rng.below(5) as usize];
            let (offset, length) = (pick(rng), pick(rng));
            let id = rng.below(3) as u8;
            sim.capability(0xA0 + rank * 0x20, 0x09, &shared(id, bar, offset, length));
        }
        let function = inspect(&mut sim).unwrap();
        let locations = locate(&mut sim, &function).unwrap();
        let Ok(regions) = locate_shared(&mut sim, &function, &locations) else {
            return;
        };
        let structures = [
            Some(locations.common),
            Some(locations.notify),
            Some(locations.isr),
            locations.device,
        ];
        for region in regions.iter() {
            let bar = function.bars[usize::from(region.bar)].unwrap();
            let end = region.offset.checked_add(region.length).unwrap();
            assert!(region.length != 0 && end <= bar.size);
            assert!(region.offset % 4096 == 0 && region.length % 4096 == 0);
            for structure in structures.into_iter().flatten() {
                let (start, stop) = (
                    u64::from(structure.offset),
                    u64::from(structure.offset) + u64::from(structure.length),
                );
                assert!(structure.bar != region.bar || end <= start || stop <= region.offset);
            }
            for other in regions.iter() {
                let apart = other.bar != region.bar
                    || other.offset + other.length <= region.offset
                    || end <= other.offset;
                assert!(other == region || (apart && other.id != region.id));
            }
        }
    });
}

#[test]
fn bar_bases_are_read_without_writing_anything() {
    // Emplacements 0x10 à 0x24 : mémoire 32 bits, ports, mémoire 64 bits
    // (deux emplacements), vide, mémoire 32 bits préchargeable.
    let registers = [
        0xFEB0_0000_u32,
        0x0000_C001,
        0x0000_000C,
        0x0000_0008,
        0,
        0xE000_0008,
    ];
    let mut asked = Vec::new();
    let bases = memory_bases(
        |offset| {
            asked.push(offset);
            registers[usize::from(offset - 0x10) / 4]
        },
        6,
    );
    assert_eq!(
        bases,
        [
            Some(0xFEB0_0000),
            None,
            Some(0x8_0000_0000),
            None,
            None,
            Some(0xE000_0000)
        ]
    );
    // Chaque registre lu une fois, dans l'ordre, et rien d'autre.
    assert_eq!(asked, [0x10, 0x14, 0x18, 0x1C, 0x20, 0x24]);
    // Un pont n'a que deux BAR : les registres suivants ne sont pas lus.
    let mut asked = Vec::new();
    let bases = memory_bases(
        |offset| {
            asked.push(offset);
            0xC000_0000
        },
        2,
    );
    assert_eq!(asked, [0x10, 0x14]);
    assert_eq!(bases[..2], [Some(0xC000_0000), Some(0xC000_0000)]);
    assert_eq!(bases[2..], [None; 4]);
    // Un BAR de 64 bits au dernier emplacement : sa moitié haute n'existe
    // pas, rien n'est lu au-delà.
    let mut asked = Vec::new();
    let bases = memory_bases(
        |offset| {
            asked.push(offset);
            if offset == 0x24 { 0xD000_0004 } else { 0 }
        },
        6,
    );
    assert_eq!(asked.last(), Some(&0x24));
    assert_eq!(bases[5], Some(0xD000_0000));
    // Rien ne répond (tout à un) : aucun BAR ; plus de six : six.
    assert_eq!(memory_bases(|_| u32::MAX, 6), [None; 6]);
    assert_eq!(memory_bases(|_| 0x1000, 9), [Some(0x1000); 6]);
    assert_eq!(memory_bases(|_| 0x1000, 0), [None; 6]);
    // Les bits bas (genre, préchargeable) ne sont pas de l'adresse.
    assert_eq!(memory_bases(|_| 0xF000_000A, 1)[0], Some(0xF000_0000));
}

#[test]
fn a_window_over_the_bar_of_a_neighbour_is_not_clear() {
    // Fenêtre de 16 pages à 0x8000_0000.
    let frames = (0x8_0000, 16);
    let (start, end) = (0x8000_0000_u64, 0x8001_0000_u64);
    assert!(window_clear(frames, []));
    assert!(window_clear(frames, [start - 0x1000, end, end + 0x1000, 0]));
    // La base d'un autre BAR dans la fenêtre : au début, au milieu, à la
    // dernière page, même pas au début d'une page.
    for base in [start, start + 0x4000, end - 0x1000, end - 1, start + 1] {
        assert!(!window_clear(frames, [base]), "{base:#x}");
        assert!(!window_clear(frames, [end, base, 0]), "{base:#x}");
    }
    // Une fenêtre démesurée ne fait pas déborder le calcul.
    assert!(!window_clear((1, u64::MAX), [0x5000]));
    assert!(window_clear((1, u64::MAX), [0xFFF]));
    assert!(window_clear((u64::MAX, 4), [0x5000]));
}

#[test]
fn the_bar_that_holds_the_window_is_the_only_one_forgiven() {
    let frames = (0x8_0000, 16);
    let start = 0x8000_0000_u64;
    let bars = |list: &[u64]| {
        let mut bases = [None; 6];
        for (slot, base) in bases.iter_mut().zip(list) {
            *slot = Some(*base);
        }
        bases
    };
    // La fenêtre au début de son BAR, ou plus loin dedans.
    assert!(window_clear_of(frames, bars(&[start]), true));
    assert!(window_clear_of(frames, bars(&[start - 0x10_0000]), true));
    assert!(window_clear_of(
        frames,
        bars(&[0xFEB0_0000, start, 0x1000]),
        true
    ));
    // La même base chez une autre fonction : c'est un recouvrement.
    assert!(!window_clear_of(frames, bars(&[start]), false));
    assert!(window_clear_of(frames, bars(&[start - 0x10_0000]), false));
    // Un autre BAR de la même fonction, dans la fenêtre.
    assert!(!window_clear_of(
        frames,
        bars(&[start, start + 0x2000]),
        true
    ));
    assert!(!window_clear_of(
        frames,
        bars(&[start + 0x2000, start]),
        true
    ));
    // Le BAR de la fenêtre est celui dont la base est la plus proche sous
    // son début : un BAR plus bas ne fait pas pardonner celui du début.
    assert!(window_clear_of(
        frames,
        bars(&[start - 0x1000, start]),
        true
    ));
    assert!(!window_clear_of(
        frames,
        bars(&[start - 0x1000, start + 0x1000]),
        true
    ));
    // Deux BAR à la même base : un seul est pardonné.
    assert!(!window_clear_of(frames, bars(&[start, start]), true));
    // Aucun BAR sous la fenêtre : rien n'est pardonné.
    assert!(!window_clear_of(frames, bars(&[start + 0x1000]), true));
    assert!(window_clear_of(frames, [None; 6], true));
}
