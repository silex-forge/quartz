//! Propriétés de l'analyse sous un espace de configuration hostile : elle ne
//! panique pas, lit un nombre borné de registres, laisse la fonction comme
//! elle l'a trouvée, et ce qu'elle accepte tient ses bornes.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

mod commun;

use commun::Sim;
use quartz_essai::{XorShift, campaign};
use quartz_pci::{BarKind, ConfigAccess, Function, MAX_CAPABILITIES, inspect};

/// Nombre exact de lectures de la plus longue analyse : 6 pour l'en-tête,
/// 2 par emplacement de BAR, le pointeur et 48 capacités, 1 pour MSI et 3
/// pour MSI-X.
const READS_MAX: usize = 6 + 12 + 49 + 1 + 3;

/// Ce qu'une fonction acceptée garantit à son appelant.
fn check(function: &Function) {
    for (slot, bar) in function.bars.iter().enumerate() {
        let Some(bar) = bar else { continue };
        assert!(bar.size.is_power_of_two());
        assert_eq!(bar.address % bar.size, 0);
        let end = bar.address.checked_add(bar.size).unwrap();
        match bar.kind {
            BarKind::Io => assert!(bar.size >= 4 && end <= 1 << 32),
            BarKind::Memory32 => assert!(bar.size >= 16 && end <= 1 << 32),
            BarKind::Memory64 => {
                assert!(bar.size >= 16);
                assert!(function.bars[slot + 1].is_none());
            }
        }
    }
    assert!(function.capabilities.len() <= MAX_CAPABILITIES);
    let mut offsets: Vec<u8> = function.capabilities.iter().map(|c| c.offset).collect();
    assert!(
        offsets
            .iter()
            .all(|&offset| offset >= 0x40 && offset % 4 == 0)
    );
    offsets.sort_unstable();
    offsets.dedup();
    assert_eq!(offsets.len(), function.capabilities.len());
    if let Some(msi) = function.msi {
        assert!(msi.max_vectors.is_power_of_two() && msi.max_vectors <= 32);
    }
    if let Some(msix) = function.msix {
        assert!((1..=2048).contains(&msix.table_size));
        let entries = u64::from(msix.table_size);
        let table = function.bars[usize::from(msix.table.bar)].unwrap();
        let pending = function.bars[usize::from(msix.pending.bar)].unwrap();
        assert_ne!(table.kind, BarKind::Io);
        assert_ne!(pending.kind, BarKind::Io);
        let table_end = u64::from(msix.table.offset) + 16 * entries;
        let pending_end = u64::from(msix.pending.offset) + 8 * entries.div_ceil(64);
        assert!(table_end <= table.size);
        assert!(pending_end <= pending.size);
        if msix.table.bar == msix.pending.bar {
            assert!(
                table_end <= u64::from(msix.pending.offset)
                    || pending_end <= u64::from(msix.table.offset)
            );
        }
    }
}

/// Fonction plausible : en-tête valide, quelques BAR, une chaîne de
/// capacités.
fn plausible(rng: &mut XorShift) -> Sim {
    let mut sim = if rng.chance(1, 5) {
        Sim::bridge(0, 1, 1)
    } else {
        Sim::endpoint()
    };
    let mut slot = 0;
    while slot < 6 {
        match rng.below(4) {
            0 => sim.memory32(
                slot,
                (rng.next_u32() & 0xFFF0_0000) >> 1,
                1 << (4 + rng.below(16)),
                rng.chance(1, 2),
            ),
            1 if slot < 5 => {
                sim.memory64(
                    slot,
                    (rng.next_u64() >> 4) & !0xFFFF_FFFF,
                    1 << (4 + rng.below(28)),
                );
                slot += 1;
            }
            2 => sim.io(slot, 0xC000, 0xFFFF_FF00),
            _ => {}
        }
        slot += 1;
    }
    let mut offset = 0x40_u8;
    for _ in 0..rng.below(6) {
        match rng.below(3) {
            0 => sim.capability(offset, 0x05, &rng.next_u16().to_le_bytes()),
            1 => sim.msix(
                offset,
                1 + (rng.next_u16() & 0x7FF),
                (rng.byte() & 7, rng.next_u32() & 0xFFF8),
                (rng.byte() & 7, rng.next_u32() & 0xFFF8),
            ),
            _ => sim.capability(offset, rng.byte(), &[]),
        }
        offset += 0x18;
    }
    sim
}

#[test]
fn fuzz_hostile_content_is_bounded_and_leaves_the_function_untouched() {
    campaign("pci-contenu", |rng| {
        let mut sim = match rng.below(3) {
            // N'importe quels octets, n'importe quels masques.
            0 => {
                let mut sim = Sim::endpoint();
                rng.fill(&mut sim.bytes);
                for mask in &mut sim.masks {
                    *mask = rng.next_u32();
                }
                // Le plus souvent, un type d'en-tête connu et une liste de
                // capacités : sinon l'analyse s'arrête à l'en-tête.
                if rng.chance(3, 4) {
                    sim.bytes[0x0E] &= 0x81;
                    sim.bytes[0x06] |= 0x10;
                }
                sim
            }
            // Une fonction plausible, puis quelques octets abîmés.
            1 => {
                let mut sim = plausible(rng);
                for _ in 0..rng.below(8) {
                    sim.bytes[rng.index(256)] = rng.byte();
                }
                sim
            }
            _ => plausible(rng),
        };
        let before = sim.bytes;
        let outcome = inspect(&mut sim);
        assert!(sim.reads <= READS_MAX, "{} lectures", sim.reads);
        // Le statut s'efface à l'écriture d'un un : aucune écriture ne doit
        // en porter, et tout le reste retrouve sa valeur.
        assert_eq!(sim.bytes, before);
        assert!(
            sim.writes
                .iter()
                .all(|&(offset, value)| offset != 0x04 || value >> 16 == 0)
        );
        if let Ok(function) = outcome {
            check(&function);
        }
    });
}

/// Fonction qui répond autre chose à chaque lecture.
struct Chaos<'a> {
    rng: &'a mut XorShift,
    reads: usize,
}

impl ConfigAccess for Chaos<'_> {
    fn read(&mut self, _offset: u16) -> u32 {
        self.reads += 1;
        // Souvent des valeurs proches de la structure attendue.
        match self.rng.below(4) {
            0 => self.rng.next_u32(),
            1 => self.rng.next_u32() & 0x00FF_FFFF,
            2 => 0xFFFF_FFFF,
            _ => u32::from(self.rng.byte()) << (8 * self.rng.below(4)),
        }
    }

    fn write(&mut self, _offset: u16, _value: u32) {}
}

#[test]
fn fuzz_unstable_answers_are_bounded() {
    campaign("pci-instable", |rng| {
        let mut chaos = Chaos { rng, reads: 0 };
        let outcome = inspect(&mut chaos);
        assert!(chaos.reads <= READS_MAX, "{} lectures", chaos.reads);
        if let Ok(function) = outcome {
            check(&function);
        }
    });
}

#[test]
fn fuzz_plausible_functions_are_often_accepted() {
    // Garde du générateur : si presque rien n'est accepté, les propriétés
    // de `check` ne sont presque jamais exercées.
    let mut accepted = 0_u64;
    let mut total = 0_u64;
    campaign("pci-plausible", |rng| {
        let mut sim = plausible(rng);
        total += 1;
        if let Ok(function) = inspect(&mut sim) {
            check(&function);
            accepted += 1;
        }
    });
    assert!(
        accepted * 4 >= total,
        "{accepted} fonctions acceptées sur {total}"
    );
}
