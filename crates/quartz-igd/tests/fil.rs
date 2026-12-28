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
use quartz_wire::registry::{
    Asked, Claim, Error, Granted, Interrupt, LABEL, Link, STATUS_DENIED, STATUS_DEVICE, STATUS_OK,
    STATUS_OWED, ask, asked, borrow, granted, status,
};
use quartz_wire::{Call, Words};

/// L'étiquette de la porte servie.
const DOOR: u64 = 1 << 63 | 1;
const CLAIM: Claim = Claim {
    address: 0x0010,
    interrupt: Interrupt::Polled,
    registers: 2 << 20,
    dma_pages: 0,
};

/// Le fil de l'écran du gestionnaire, et l'étiquette de qui l'appelle.
struct Manager<'k> {
    caller: u64,
    gate: Gate,
    kept: &'k Kept,
    machine: Machine,
    tenure: Option<Tenure<'k>>,
}

impl Manager<'_> {
    fn state(&self) -> State {
        self.tenure.as_ref().unwrap().state()
    }
}

impl Link for Manager<'_> {
    type Error = ();

    fn call_for_handle(&mut self, _: u32, words: Words) -> Result<(Words, Option<Granted>), ()> {
        let refused = (status(STATUS_DEVICE), None);
        let call = Call {
            caller: self.caller,
            label: LABEL,
            bytes: 0,
            handles: 0,
            words,
        };
        Ok(match asked(&call, DOOR, CLAIM.address) {
            // La règle du service (`opening::lend`) : un seul prêt par démarrage.
            Ok(Asked::Borrow { .. }) if self.tenure.is_some() => refused,
            Ok(Asked::Borrow { decision }) => {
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
            Ok(Asked::Loan { decision, want }) => {
                let tenure = self.tenure.as_mut().unwrap();
                let done = tenure.ask(&mut self.machine, decision, want, || true);
                let word = if done { STATUS_OK } else { STATUS_DEVICE };
                (status(word), None)
            }
            Err(words) => (words, None),
        })
    }

    fn discard(&mut self, handle: u64) {
        panic!("poignée {handle} refusée");
    }
}

fn manager(kept: &Kept) -> Manager<'_> {
    let mut machine = Machine::new();
    let gate = machine.gate(First::new(0)).unwrap();
    Manager {
        caller: DOOR,
        gate,
        kept,
        machine,
        tenure: None,
    }
}

#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn du_pilote_a_la_carte_et_retour() {
    let kept: Vec<_> = (0..ENTRIES_MAX).map(|_| AtomicU64::new(0)).collect();
    let kept: Box<Kept> = kept.try_into().unwrap();

    // La porte d'une autre réclamation : rien n'est prêté ni écrit.
    let mut link = manager(&kept);
    let decision = link.gate.decision();
    link.caller = DOOR + 1;
    let denied = borrow(&mut link, &CLAIM, decision);
    assert_eq!(denied, Err(Error::Refused(STATUS_DENIED)));
    assert_eq!(link.machine.writes, 0);
    link.caller = DOOR;

    // Une autre décision : refusée, rien n'est écrit, et la bonne passe après.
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
    let mut link = manager(&kept);
    link.machine.faults.shaken = Some((1, 2));
    let owed = borrow(&mut link, &CLAIM, decision);
    assert_eq!(owed, Err(Error::Refused(STATUS_OWED)));
    // Refusé avant la première entrée : rien n'est dû.
    let mut link = manager(&kept);
    link.machine.period = 62_000_000;
    let untouched = borrow(&mut link, &CLAIM, decision);
    assert_eq!(untouched, Err(Error::Refused(STATUS_DEVICE)));

    // Une image que la carte ne prend pas : refusée, puis l'écran se rend.
    let mut link = manager(&kept);
    borrow(&mut link, &CLAIM, decision).unwrap();
    link.machine.faults.deaf = true;
    let shown = ask(&mut link, &CLAIM, decision, Want::Show(0));
    assert_eq!(shown, refused);
    link.machine.faults.deaf = false;
    link.machine.pause(1);
    assert_eq!(ask(&mut link, &CLAIM, decision, Want::Return), Ok(()));
}
