//! La mémoire volée d'une carte graphique intégrée : la table d'adresses
//! et la mémoire elle-même, confiées au seul pilote que la table des puces
//! nomme.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use quartz_wire::chips::Chips;
use quartz_wire::registry::{
    Action, Claim, Error, Function, Granted, Interrupt, LABEL, Link, OP_CLAIM, OP_TAKE, Registry,
    STATUS_DENIED, STATUS_NONE, STATUS_OK, STOLEN_MAX, STOLEN_TABLE_BYTES, What, granted, status,
    take, take_stolen,
};
use quartz_wire::{Call, Words};

const VGA: u32 = 0x03_00_00;
/// Droit par puce du pilote, et droit de la classe entière.
const CHIP: u64 = 0x0203_0000;
const CLASS: u64 = VGA as u64;
const CARD: u64 = 0x0010;
const MIB: u64 = 1 << 20;

fn call(caller: u64, words: Words) -> Call {
    Call {
        caller,
        label: LABEL,
        bytes: 0,
        handles: 0,
        words,
    }
}

fn machine(vendor: u16, chips: bool) -> Registry {
    let mut registry = Registry::new(0);
    assert!(registry.push(Function {
        address: 0x0010,
        class: VGA,
        vendor,
        device: 0x7D55,
    }));
    if chips {
        let table = format!("0x02030000 = {vendor:04x}:7d55\n");
        registry.restrict(Chips::parse(table.as_bytes()).unwrap());
    }
    registry
}

fn in_service(registry: &mut Registry, caller: u64) {
    let claim = registry.decide(&call(caller, [OP_CLAIM, u64::from(VGA), 0, 0]));
    assert!(matches!(claim, Action::Claim { slot: 0, .. }), "{claim:?}");
    let words = registry.claimed(0, Interrupt::Polled, 16 * MIB);
    assert_eq!(words[0], STATUS_OK);
}

fn take_of(registry: &mut Registry, caller: u64, what: What) -> Action {
    registry.decide(&call(caller, [OP_TAKE, CARD, what as u64, 0]))
}

const BOTH: [What; 2] = [What::StolenTable, What::StolenMemory];

#[test]
fn le_pilote_de_la_puce_prend_la_table_et_la_memoire() {
    assert_eq!(BOTH.map(|what| what as u64), [5, 6]);
    let mut registry = machine(0x8086, true);
    in_service(&mut registry, CHIP);
    for what in BOTH {
        // Rien avant que le gestionnaire l'ait trouvée.
        assert_eq!(
            take_of(&mut registry, CHIP, what),
            Action::Reply(status(STATUS_NONE))
        );
    }
    assert!(registry.stolen(0, 104 * MIB));
    for what in BOTH {
        assert_eq!(
            take_of(&mut registry, CHIP, what),
            Action::Take {
                slot: 0,
                address: 0x0010,
                what,
                first: 0,
                pages: 0
            }
        );
        // Un autre droit n'en voit rien.
        for other in [CLASS, 0x03_80_00] {
            assert_eq!(
                take_of(&mut registry, other, what),
                Action::Reply(status(STATUS_DENIED))
            );
        }
    }
    // Une nouvelle réclamation l'oublie.
    in_service(&mut registry, CHIP);
    assert_eq!(
        take_of(&mut registry, CHIP, What::StolenMemory),
        Action::Reply(status(STATUS_NONE))
    );
}

#[test]
fn elle_n_est_annoncee_que_pour_qui_peut_la_tenir() {
    // La classe entière, sans nommer la puce : non.
    let mut registry = machine(0x8086, false);
    in_service(&mut registry, CLASS);
    assert!(!registry.stolen(0, 104 * MIB));
    // Un autre fabricant : ces registres n'y ont pas ce sens.
    let mut registry = machine(0x1AF4, true);
    in_service(&mut registry, CHIP);
    assert!(!registry.stolen(0, 104 * MIB));
    // Pas en service, vide, hors des pages, trop grande, inconnue.
    let mut registry = machine(0x8086, true);
    assert!(!registry.stolen(0, 104 * MIB));
    in_service(&mut registry, CHIP);
    for bytes in [0, 4095, STOLEN_MAX + 4096] {
        assert!(!registry.stolen(0, bytes), "{bytes}");
    }
    assert!(!registry.stolen(1, MIB));
    assert!(!registry.stolen(usize::MAX, MIB));
    assert!(registry.stolen(0, STOLEN_MAX));
}

/// Un gestionnaire qui répond ces mots, et la taille que le noyau dit de
/// la poignée jointe.
struct Manager {
    words: Words,
    handle: Option<u64>,
    discarded: Vec<u64>,
}

impl Link for Manager {
    type Error = ();

    fn call_for_handle(&mut self, _: u32, _: Words) -> Result<(Words, Option<Granted>), ()> {
        Ok((
            self.words,
            self.handle.map(|bytes| Granted { handle: 77, bytes }),
        ))
    }

    fn discard(&mut self, handle: u64) {
        self.discarded.push(handle);
    }
}

fn claim() -> Claim {
    Claim {
        address: 0x0010,
        interrupt: Interrupt::Polled,
        registers: 16 * MIB,
        dma_pages: 0,
    }
}

#[test]
fn le_pilote_verifie_les_tailles_annoncees() {
    let ask = |what, bytes: u64, kernel: Option<u64>| {
        let mut manager = Manager {
            words: granted(bytes),
            handle: kernel,
            discarded: Vec::new(),
        };
        let outcome = match what {
            What::StolenTable => take(&mut manager, &claim(), what),
            _ => take_stolen(&mut manager, &claim()).map(|granted| granted.handle),
        };
        (outcome, manager.discarded)
    };
    let table = STOLEN_TABLE_BYTES;
    assert_eq!(ask(What::StolenTable, table, Some(table)), (Ok(77), vec![]));
    assert_eq!(
        ask(What::StolenTable, 4096, Some(4096)),
        (Err(Error::Malformed), vec![77])
    );
    let size = 104 * MIB;
    assert_eq!(ask(What::StolenMemory, size, Some(size)), (Ok(77), vec![]));
    for (said, kernel) in [
        (size, size - 4096),
        (0, 0),
        (100, 100),
        (STOLEN_MAX + 4096, STOLEN_MAX + 4096),
    ] {
        assert_eq!(
            ask(What::StolenMemory, said, Some(kernel)),
            (Err(Error::Malformed), vec![77])
        );
    }
    assert_eq!(
        ask(What::StolenMemory, size, None),
        (Err(Error::Malformed), vec![])
    );
    let mut manager = Manager {
        words: status(STATUS_NONE),
        handle: None,
        discarded: Vec::new(),
    };
    assert_eq!(
        take_stolen(&mut manager, &claim()),
        Err(Error::Refused(STATUS_NONE))
    );
}
