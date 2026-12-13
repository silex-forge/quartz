//! Parcours des bus d'un segment : chaque fonction présente est rendue une
//! fois, les ponts sont suivis, et un segment hostile ne fait ni boucler
//! ni paniquer.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use std::collections::BTreeMap;

use quartz_banc::pci::Sim;
use quartz_essai::campaign;
use quartz_pci::{Address, Kind, Segment, scan};

/// Segment simulé : des fonctions rangées par adresse.
#[derive(Default)]
struct Machine {
    functions: BTreeMap<(u8, u8, u8), Sim>,
    reads: usize,
}

impl Machine {
    fn put(&mut self, bus: u8, device: u8, function: u8, sim: Sim) {
        self.functions.insert((bus, device, function), sim);
    }
}

impl Segment for Machine {
    fn read(&mut self, address: Address, offset: u16) -> u32 {
        self.reads += 1;
        let key = (address.bus(), address.device(), address.function());
        match self.functions.get(&key) {
            Some(sim) => sim.get32(usize::from(offset)),
            None => u32::MAX,
        }
    }
}

fn multifunction(mut sim: Sim) -> Sim {
    sim.bytes[0x0E] |= 0x80;
    sim
}

fn found(machine: &mut Machine, first: u8, last: u8) -> Vec<(u8, u8, u8)> {
    let mut list = Vec::new();
    scan(machine, first, last, &mut |function| {
        let at = function.address;
        list.push((at.bus(), at.device(), at.function()));
    });
    list
}

#[test]
fn an_empty_segment_yields_nothing_after_one_read_per_device() {
    let mut machine = Machine::default();
    assert_eq!(found(&mut machine, 0, 255), []);
    assert_eq!(machine.reads, 32);
}

#[test]
fn functions_beyond_zero_are_read_only_on_a_multifunction_device() {
    let mut machine = Machine::default();
    machine.put(0, 3, 0, Sim::endpoint());
    machine.put(0, 3, 1, Sim::endpoint()); // jamais vue : la fonction 0 ne l'annonce pas
    machine.put(0, 5, 0, multifunction(Sim::endpoint()));
    machine.put(0, 5, 2, Sim::endpoint());
    machine.put(0, 5, 7, Sim::endpoint());
    assert_eq!(
        found(&mut machine, 0, 0),
        [(0, 3, 0), (0, 5, 0), (0, 5, 2), (0, 5, 7)]
    );
}

#[test]
fn a_bridge_leads_to_its_secondary_bus() {
    let mut machine = Machine::default();
    machine.put(0, 1, 0, Sim::bridge(0, 2, 3));
    machine.put(2, 0, 0, Sim::bridge(2, 3, 3));
    machine.put(3, 4, 0, Sim::endpoint());
    machine.put(1, 0, 0, Sim::endpoint()); // bus 1 : aucun pont n'y mène
    let mut kinds = Vec::new();
    scan(&mut machine, 0, 255, &mut |function| {
        kinds.push((
            function.address.bus(),
            matches!(function.header.kind, Kind::Bridge { .. }),
        ));
    });
    assert_eq!(kinds, [(0, true), (2, true), (3, false)]);
}

#[test]
fn a_bridge_outside_the_window_or_back_to_a_visited_bus_is_not_followed() {
    let mut machine = Machine::default();
    machine.put(0, 1, 0, Sim::bridge(0, 0, 0)); // vers lui-même
    machine.put(0, 2, 0, Sim::bridge(0, 9, 9)); // hors de la fenêtre
    machine.put(0, 3, 0, Sim::bridge(0, 1, 1));
    machine.put(1, 0, 0, Sim::bridge(1, 0, 0)); // retour au bus 0
    machine.put(9, 0, 0, Sim::endpoint());
    assert_eq!(
        found(&mut machine, 0, 4),
        [(0, 1, 0), (0, 2, 0), (0, 3, 0), (1, 0, 0)]
    );
}

#[test]
fn an_inverted_window_yields_nothing() {
    let mut machine = Machine::default();
    machine.put(0, 0, 0, Sim::endpoint());
    assert_eq!(found(&mut machine, 5, 4), []);
    assert_eq!(machine.reads, 0);
}

/// Segment qui répond n'importe quoi, différemment à chaque lecture.
struct Hostile<'a> {
    rng: &'a mut quartz_essai::XorShift,
    reads: usize,
}

impl Segment for Hostile<'_> {
    fn read(&mut self, _: Address, offset: u16) -> u32 {
        self.reads += 1;
        match self.rng.below(4) {
            0 => u32::MAX,
            // Souvent un pont multifonction : le pire pour le parcours.
            1 if offset == 0x0C => 0x0081_0000,
            1 if offset == 0x18 => self.rng.next_u32(),
            _ => self.rng.next_u32(),
        }
    }
}

#[test]
fn fuzz_a_hostile_segment_is_walked_in_bounded_reads() {
    campaign("pci-parcours", |rng| {
        let mut hostile = Hostile { rng, reads: 0 };
        let mut count = 0usize;
        let mut seen = std::collections::BTreeSet::new();
        scan(&mut hostile, 0, 7, &mut |function| {
            count += 1;
            let at = function.address;
            assert!(seen.insert((at.bus(), at.device(), at.function())));
        });
        // 8 bus, 32 périphériques, 8 fonctions, 6 lectures d'en-tête.
        assert!(count <= 8 * 32 * 8);
        assert!(hostile.reads <= 8 * 32 * 8 * 6);
    });
}
