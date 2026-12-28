//! Le pilote et le gestionnaire se parlent par le protocole : ce que l'un
//! demande est ce que l'autre fait, et une réponse favorable dit l'état où le
//! prêt a fini. Reste hors d'ici la boucle des deux services, qui n'est faite
//! que d'appels au noyau.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

mod commun;
#[path = "commun/machine.rs"]
mod machine;

use std::sync::atomic::AtomicU64;

use machine::{HOME, IMAGES, Machine};
use quartz_igd::takeover::{First, Kept, State, Tenure, Want};
use quartz_igd::{Clock, ENTRIES_MAX, Gate};
use quartz_wire::chips::Chips;
use quartz_wire::registry::{
    Action, Claim, Error, Function, Granted, Interrupt, LABEL, Link, OP_CLAIM, Registry,
    STATUS_DEVICE, STATUS_NONE, STATUS_OK, STATUS_OWED, ask, borrow, granted, status,
};
use quartz_wire::{Call, Words};

const CALLER: u64 = 0x0203_0000;
const CLAIM: Claim = Claim {
    address: 0x0010,
    interrupt: Interrupt::Polled,
    registers: 2 << 20,
    dma_pages: 0,
};

/// Le gestionnaire : son registre des cartes, puis le prêt.
struct Manager<'k> {
    registry: Registry,
    gate: Gate,
    kept: &'k Kept,
    machine: Machine,
    tenure: Option<Tenure<'k>>,
}

impl Manager<'_> {
    fn decide(&mut self, words: Words) -> Action {
        self.registry.decide(&Call {
            caller: CALLER,
            label: LABEL,
            bytes: 0,
            handles: 0,
            words,
        })
    }

    fn state(&self) -> State {
        self.tenure.as_ref().unwrap().state()
    }
}

impl Link for Manager<'_> {
    type Error = ();

    fn call_for_handle(&mut self, _: u32, words: Words) -> Result<(Words, Option<Granted>), ()> {
        let refused = (status(STATUS_DEVICE), None);
        Ok(match self.decide(words) {
            // La règle du service (`opening::lend`) : un seul prêt par démarrage.
            Action::Borrow { .. } if self.tenure.is_some() => refused,
            Action::Borrow { slot: 0, decision } => {
                let bytes = self.gate.images().bytes;
                let kept = self.kept;
                let lent = self.gate.open(&mut self.machine, decision, || true, kept);
                let Some((tenure, ready)) = lent else {
                    return Ok(refused);
                };
                self.tenure = Some(tenure);
                match ready {
                    Ok(()) => (granted(bytes), Some(Granted { handle: 9, bytes })),
                    Err(_) if self.state() == State::Free => refused,
                    Err(_) => (status(STATUS_OWED), None),
                }
            }
            Action::Loan {
                slot: 0,
                decision,
                want,
            } => {
                let tenure = self.tenure.as_mut().unwrap();
                let done = tenure.ask(&mut self.machine, decision, want, || true);
                let word = if done { STATUS_OK } else { STATUS_DEVICE };
                (status(word), None)
            }
            Action::Reply(words) => (words, None),
            other => panic!("{other:?}"),
        })
    }

    fn discard(&mut self, handle: u64) {
        panic!("poignée {handle} refusée");
    }
}

fn manager(kept: &Kept, opened: bool) -> Manager<'_> {
    let mut registry = Registry::new(0);
    assert!(registry.push(Function {
        address: CLAIM.address,
        class: 0x03_00_00,
        vendor: 0x8086,
        device: 0x7D55,
    }));
    registry.restrict(Chips::parse(b"0x02030000 = 8086:7d55\n").unwrap());
    let mut machine = Machine::new();
    let gate = machine.gate(First::new(0)).unwrap();
    let mut manager = Manager {
        registry,
        gate,
        kept,
        machine,
        tenure: None,
    };
    let claim = manager.decide([OP_CLAIM, CALLER & 0xFF_FFFF, 0, 0]);
    assert!(matches!(claim, Action::Claim { slot: 0, .. }), "{claim:?}");
    let registers = CLAIM.registers;
    manager.registry.claimed(0, Interrupt::Polled, registers);
    manager.registry.adopted(0);
    if opened {
        assert!(manager.registry.open(0, gate.images().bytes));
    }
    manager
}

#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn du_pilote_a_la_carte_et_retour() {
    let kept: Vec<_> = (0..ENTRIES_MAX).map(|_| AtomicU64::new(0)).collect();
    let kept: Box<Kept> = kept.try_into().unwrap();

    // Une carte que le gestionnaire n'ouvre pas : rien n'est prêté.
    let mut shut = manager(&kept, false);
    let decision = shut.gate.decision();
    let none = borrow(&mut shut, &CLAIM, decision);
    assert_eq!(none, Err(Error::Refused(STATUS_NONE)));

    // Une autre décision : refusée, rien n'est écrit, et la bonne passe après.
    let mut link = manager(&kept, true);
    let refused = Err(Error::Refused(STATUS_DEVICE));
    assert_eq!(borrow(&mut link, &CLAIM, decision ^ 1), refused);
    assert_eq!(link.machine.writes, 0);
    let lent = borrow(&mut link, &CLAIM, decision).unwrap();
    assert_eq!(lent.bytes, link.gate.images().bytes);
    assert!(matches!(link.state(), State::Posed { .. }));

    // Un second emprunt est refusé sans toucher au premier.
    let before = (link.state(), link.machine.writes);
    assert_eq!(borrow(&mut link, &CLAIM, decision), refused);
    assert_eq!((link.state(), link.machine.writes), before);

    let refused = Err(Error::Refused(STATUS_DEVICE));
    for rank in [0, 1] {
        assert_eq!(ask(&mut link, &CLAIM, decision, Want::Show(rank)), Ok(()));
        assert_eq!(link.machine.live(), IMAGES[usize::from(rank)]);
        assert_eq!(ask(&mut link, &CLAIM, decision, Want::Renew), Ok(()));
        assert!(matches!(link.state(), State::Shown { .. }));
    }
    assert_eq!(ask(&mut link, &CLAIM, decision, Want::Return), Ok(()));
    assert_eq!(link.state(), State::Returned);
    assert_eq!(link.machine.live(), HOME);
    for want in [Want::Show(0), Want::Renew] {
        assert_eq!(ask(&mut link, &CLAIM, decision, want), refused);
    }
    assert_eq!(ask(&mut link, &CLAIM, decision, Want::Return), Ok(()));

    // Une entrée dérangée pendant la pose : refusé, mais un retour est dû, et
    // le pilote sait qu'il doit le demander.
    let mut link = manager(&kept, true);
    link.machine.faults.shaken = Some((1, 2));
    let owed = borrow(&mut link, &CLAIM, decision);
    assert_eq!(owed, Err(Error::Refused(STATUS_OWED)));
    // Refusé avant la première entrée : rien n'est dû.
    let mut link = manager(&kept, true);
    link.machine.period = 62_000_000;
    let untouched = borrow(&mut link, &CLAIM, decision);
    assert_eq!(untouched, Err(Error::Refused(STATUS_DEVICE)));

    // Une image que la carte ne prend pas : refusée, puis l'écran se rend.
    let mut link = manager(&kept, true);
    borrow(&mut link, &CLAIM, decision).unwrap();
    link.machine.faults.deaf = true;
    let shown = ask(&mut link, &CLAIM, decision, Want::Show(0));
    assert_eq!(shown, refused);
    link.machine.faults.deaf = false;
    link.machine.pause(1);
    assert_eq!(ask(&mut link, &CLAIM, decision, Want::Return), Ok(()));
}
