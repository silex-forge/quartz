//! Un pilote peut mourir entre deux écritures quelconques : le suivant rend
//! la table d'adresses telle que le micrologiciel l'avait laissée.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use std::collections::BTreeMap;

use quartz_igd::{
    Firmware, Home, Memory, PAGE, Pipe, Plan, Record, Recovery, Stolen, examine, give_back,
    install, left, regs,
};

mod commun;
use commun::Card;

/// Une table et une mémoire volée où l'on peut mourir.
#[derive(Clone, Default)]
struct Bench {
    table: BTreeMap<u32, u64>,
    data: BTreeMap<u64, u64>,
    /// Écritures restantes avant la mort ; `None` : immortel.
    alive: Option<u32>,
    writes: u32,
    /// Une entrée qui n'accepte pas l'écriture.
    stuck: Option<u32>,
}

impl Bench {
    fn may_write(&mut self) -> bool {
        self.writes += 1;
        match &mut self.alive {
            Some(0) => false,
            Some(left) => {
                *left -= 1;
                true
            }
            None => true,
        }
    }
}

impl Memory for Bench {
    fn entry(&mut self, index: u32) -> u64 {
        self.table.get(&index).copied().unwrap_or(0)
    }
    fn set_entry(&mut self, index: u32, value: u64) {
        if self.may_write() && self.stuck != Some(index) {
            self.table.insert(index, value);
        }
    }
    fn load(&mut self, offset: u64) -> u64 {
        assert!(offset.is_multiple_of(8));
        self.data.get(&offset).copied().unwrap_or(0)
    }
    fn store(&mut self, offset: u64, value: u64) {
        assert!(offset.is_multiple_of(8));
        if self.may_write() {
            self.data.insert(offset, value);
        }
    }
    fn settle(&mut self) {}
}

/// Un petit écran, pour des tables courtes.
fn scene() -> (Firmware, Stolen, Plan, Bench) {
    let mut firmware = examine(&mut Card::new()).unwrap();
    assert_eq!(firmware.pipe, Pipe::A);
    (firmware.width, firmware.height, firmware.stride) = (64, 32, 256);
    let stolen = Stolen {
        table: 0x6000_0000,
        data: 0x6080_0000,
        bytes: 104 << 20,
    };
    let home = Home {
        offset: 0,
        like: stolen.data | regs::PTE_PRESENT,
    };
    let plan = Plan::new(&firmware, &stolen, &home).unwrap();
    // Ce que le micrologiciel avait laissé, partout différent.
    let mut bench = Bench::default();
    for index in plan.first - 8..plan.first + plan.count + 8 {
        bench
            .table
            .insert(index, 0xABC0_0000_0000 + u64::from(index));
    }
    (firmware, stolen, plan, bench)
}

/// Ce que fait un pilote relancé.
fn restart(bench: &mut Bench, stolen: &Stolen, surface: u32) -> Recovery {
    bench.alive = None;
    let Some(record) = left(bench, stolen) else {
        return Recovery::Nothing;
    };
    let entry = bench.entry(record.first);
    let recovery = record.recovery(surface, entry);
    if recovery != Recovery::Nothing {
        assert!(give_back(bench, stolen, &record));
    }
    recovery
}

#[test]
fn nos_entrees_se_posent_et_se_rendent() {
    let (firmware, stolen, plan, before) = scene();
    let mut bench = before.clone();
    assert!(left(&mut bench, &stolen).is_none());
    assert!(install(&mut bench, &stolen, &plan, firmware.surface));
    for rank in 0..plan.count {
        assert_eq!(
            Some(bench.entry(plan.first + rank)),
            plan.entry(&stolen, rank)
        );
    }
    let record = left(&mut bench, &stolen).unwrap();
    assert_eq!((record.home, record.count), (firmware.surface, plan.count));
    assert_eq!(record.images, plan.images.map(|image| image.surface));
    assert!(give_back(&mut bench, &stolen, &record));
    assert_eq!(bench.table, before.table);
    assert!(left(&mut bench, &stolen).is_none());
}

#[test]
#[cfg_attr(
    miri,
    ignore = "des milliers de morts, sans aucun unsafe : trop long sous Miri"
)]
fn mort_n_importe_ou_la_table_revient() {
    let (firmware, stolen, plan, before) = scene();
    let mut whole = before.clone();
    assert!(install(&mut whole, &stolen, &plan, firmware.surface));
    let posing = whole.writes;
    for death in 0..=posing {
        let mut bench = before.clone();
        bench.alive = Some(death);
        let _ = install(&mut bench, &stolen, &plan, firmware.surface);
        restart(&mut bench, &stolen, firmware.surface);
        assert_eq!(bench.table, before.table, "mort à la pose, {death}");
    }
    // Et pendant le retour, l'écran étant déjà revenu.
    let record = left(&mut whole, &stolen).unwrap();
    let mut full = whole.clone();
    full.writes = 0;
    assert!(give_back(&mut full, &stolen, &record));
    for death in 0..=full.writes {
        let mut bench = whole.clone();
        bench.alive = Some(death);
        let _ = give_back(&mut bench, &stolen, &record);
        restart(&mut bench, &stolen, firmware.surface);
        assert_eq!(bench.table, before.table, "mort au retour, {death}");
    }
}

#[test]
fn une_table_qui_n_ecoute_pas_se_voit() {
    let (firmware, stolen, plan, mut bench) = scene();
    bench.stuck = Some(plan.first + plan.count / 2);
    assert!(!install(&mut bench, &stolen, &plan, firmware.surface));
    let mut bench = scene().3;
    assert!(install(&mut bench, &stolen, &plan, firmware.surface));
    let record = left(&mut bench, &stolen).unwrap();
    bench.stuck = Some(plan.first + 1);
    // Pas rendue : la fiche reste, pour le pilote suivant.
    assert!(!give_back(&mut bench, &stolen, &record));
    assert_eq!(left(&mut bench, &stolen), Some(record));
}

#[test]
fn une_fiche_demesuree_n_ecrit_rien() {
    let (_, stolen, _, mut bench) = scene();
    let record = Record {
        home: 0,
        images: [4096, 8192],
        first: 0,
        count: u32::MAX,
        entry: 0,
    };
    assert!(!give_back(&mut bench, &stolen, &record));
    let small = Stolen {
        bytes: PAGE,
        ..stolen
    };
    assert!(!give_back(&mut bench, &small, &record));
    assert!(left(&mut bench, &small).is_none());
    assert_eq!(bench.writes, 0);
}
