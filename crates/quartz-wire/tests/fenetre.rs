//! La fenêtre de l'hôte d'une carte graphique : la quatrième chose qu'un
//! pilote d'affichage prend au gestionnaire, et lui seul.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_wire::registry::{
    Action, Claim, Error, Function, Granted, Interrupt, LABEL, Link, OP_CLAIM, OP_TAKE, Registry,
    STATUS_DENIED, STATUS_NONE, STATUS_OK, WINDOW_MAX, What, granted, status, take, take_window,
};
use quartz_wire::{Call, Words};

const DISPLAY: u32 = 0x03_80_00;
const XHCI: u32 = 0x0C_03_30;
const SCREEN: u64 = DISPLAY as u64;
const SERIAL: u64 = XHCI as u64;
const MIB256: u64 = 256 << 20;

fn function(address: u16, class: u32) -> Function {
    Function {
        address,
        class,
        vendor: 0x1AF4,
        device: 0x1000 | address,
    }
}

fn call(caller: u64, words: Words) -> Call {
    Call {
        caller,
        label: LABEL,
        bytes: 0,
        handles: 0,
        words,
    }
}

/// Une carte graphique en 00:03.0 (case 0), un xHCI en 00:04.0 (case 1).
fn machine() -> Registry {
    let mut registry = Registry::new(1000);
    assert!(registry.push(function(0x0018, DISPLAY)));
    assert!(registry.push(function(0x0020, XHCI)));
    registry
}

fn claim(registry: &mut Registry, caller: u64, class: u32) {
    assert!(matches!(
        registry.decide(&call(caller, [OP_CLAIM, u64::from(class), 0, 8])),
        Action::Claim { .. }
    ));
}

fn take_of(registry: &mut Registry, caller: u64, address: u64) -> Action {
    registry.decide(&call(
        caller,
        [OP_TAKE, address, What::HostWindow as u64, 0],
    ))
}

#[test]
fn the_window_is_the_fourth_thing_to_take() {
    assert_eq!(What::HostWindow as u64, 4);
    // 16 Gio : au-delà, la carte ment ou ce n'est pas une fenêtre.
    assert_eq!(WINDOW_MAX, 16 << 30);
}

#[test]
fn a_display_function_in_service_gives_its_window_to_its_holder_only() {
    let mut registry = machine();
    claim(&mut registry, SCREEN, DISPLAY);
    registry.claimed(0, Interrupt::MsiX, 0x4000);
    // Pas de fenêtre annoncée : rien à prendre.
    assert_eq!(
        take_of(&mut registry, SCREEN, 0x0018),
        Action::Reply(status(STATUS_NONE))
    );
    assert!(registry.window(0, MIB256));
    assert_eq!(
        take_of(&mut registry, SCREEN, 0x0018),
        Action::Take {
            slot: 0,
            address: 0x0018,
            what: What::HostWindow,
            rank: 0,
            first: 0,
            pages: 8
        }
    );
    // Un autre droit n'en prend rien.
    assert_eq!(
        take_of(&mut registry, SERIAL, 0x0018),
        Action::Reply(status(STATUS_DENIED))
    );
    // Les trois autres choses se prennent comme avant.
    assert!(matches!(
        registry.decide(&call(SCREEN, [OP_TAKE, 0x0018, What::Registers as u64, 0])),
        Action::Take {
            what: What::Registers,
            ..
        }
    ));
}

#[test]
fn a_window_is_kept_only_when_it_can_be_one() {
    let fresh = || {
        let mut registry = machine();
        claim(&mut registry, SCREEN, DISPLAY);
        claim(&mut registry, SERIAL, XHCI);
        registry
    };
    // Avant la mise en service : non.
    let mut registry = fresh();
    assert!(!registry.window(0, MIB256));
    registry.claimed(0, Interrupt::MsiX, 0x4000);
    registry.claimed(1, Interrupt::MsiX, 0x4000);
    // Vide, hors pages entières, démesurée : non.
    for bytes in [0, 4095, MIB256 + 1, WINDOW_MAX + 4096, u64::MAX] {
        assert!(!registry.window(0, bytes), "{bytes:#x}");
    }
    // Une fonction qui n'est pas d'affichage : non.
    assert!(!registry.window(1, MIB256));
    // Une case vide ou hors du registre : non.
    assert!(!registry.window(2, MIB256));
    assert!(!registry.window(usize::MAX, MIB256));
    assert_eq!(
        take_of(&mut registry, SCREEN, 0x0018),
        Action::Reply(status(STATUS_NONE))
    );
    assert_eq!(
        take_of(&mut registry, SERIAL, 0x0020),
        Action::Reply(status(STATUS_NONE))
    );
    // Les bornes mêmes : oui ; et une seule fois par mise en service.
    assert!(registry.window(0, WINDOW_MAX));
    assert!(!registry.window(0, 4096));
    let mut registry = fresh();
    registry.claimed(0, Interrupt::MsiX, 0x4000);
    assert!(registry.window(0, 4096));
}

#[test]
fn a_claim_again_forgets_the_window() {
    let mut registry = machine();
    claim(&mut registry, SCREEN, DISPLAY);
    registry.claimed(0, Interrupt::MsiX, 0x4000);
    assert!(registry.window(0, MIB256));
    // Le pilote relancé réclame de nouveau : la carte est remise en
    // service, sa fenêtre est à annoncer de nouveau.
    claim(&mut registry, SCREEN, DISPLAY);
    assert_eq!(
        take_of(&mut registry, SCREEN, 0x0018),
        Action::Reply(status(STATUS_DENIED))
    );
    registry.claimed(0, Interrupt::MsiX, 0x4000);
    assert_eq!(
        take_of(&mut registry, SCREEN, 0x0018),
        Action::Reply(status(STATUS_NONE))
    );
    // Une mise en service qui échoue n'en garde pas non plus.
    assert!(registry.window(0, MIB256));
    claim(&mut registry, SCREEN, DISPLAY);
    registry.failed(0);
    assert!(!registry.window(0, MIB256));
}

struct Fixed(Words, Option<Granted>, Vec<u64>);

impl Link for Fixed {
    type Error = u8;

    fn call_for_handle(
        &mut self,
        label: u32,
        words: Words,
    ) -> Result<(Words, Option<Granted>), u8> {
        assert_eq!(label, LABEL);
        assert_eq!(words, [OP_TAKE, 0x18, 4, 0]);
        if self.0 == [u64::MAX; 4] {
            return Err(3);
        }
        Ok((self.0, self.1))
    }

    fn discard(&mut self, handle: u64) {
        self.2.push(handle);
    }
}

const CLAIM: Claim = Claim {
    address: 0x18,
    interrupt: Interrupt::MsiX,
    registers: 0x4000,
    dma_pages: 8,
};

#[test]
fn a_driver_takes_the_window_and_learns_its_size() {
    let handle = Granted {
        handle: 9,
        bytes: MIB256,
    };
    let mut link = Fixed(granted(MIB256), Some(handle), Vec::new());
    assert_eq!(take_window(&mut link, &CLAIM), Ok(handle));
    assert!(link.2.is_empty());
    // Par `take`, la poignée seule.
    assert_eq!(take(&mut link, &CLAIM, What::HostWindow), Ok(9));
    // La plus grande fenêtre.
    let largest = Granted {
        handle: 9,
        bytes: WINDOW_MAX,
    };
    let mut link = Fixed(granted(WINDOW_MAX), Some(largest), Vec::new());
    assert_eq!(take_window(&mut link, &CLAIM), Ok(largest));
}

#[test]
fn a_driver_keeps_nothing_of_a_window_that_is_not_of_the_protocol() {
    let with = |bytes| Some(Granted { handle: 9, bytes });
    assert_eq!(
        take_window(&mut Fixed([u64::MAX; 4], None, Vec::new()), &CLAIM),
        Err(Error::Link(3))
    );
    for (reply, handle) in [
        // Le noyau ne dit pas la taille annoncée.
        (granted(MIB256), with(MIB256 - 4096)),
        (granted(MIB256), with(0)),
        // Vide, hors pages entières, démesurée.
        (granted(0), with(0)),
        (granted(4095), with(4095)),
        (granted(WINDOW_MAX + 4096), with(WINDOW_MAX + 4096)),
        // Des mots en trop.
        ([STATUS_OK, MIB256, 1, 0], with(MIB256)),
        ([STATUS_OK, MIB256, 0, 1], with(MIB256)),
        // Un refus avec une poignée.
        (status(STATUS_NONE), with(MIB256)),
    ] {
        let mut link = Fixed(reply, handle, Vec::new());
        assert_eq!(
            take_window(&mut link, &CLAIM),
            Err(Error::Malformed),
            "{reply:?}"
        );
        assert_eq!(link.2, [9], "{reply:?}");
        let mut link = Fixed(reply, handle, Vec::new());
        assert_eq!(
            take(&mut link, &CLAIM, What::HostWindow),
            Err(Error::Malformed),
            "{reply:?}"
        );
        assert_eq!(link.2, [9], "{reply:?}");
    }
    // Un accord sans poignée.
    let mut link = Fixed(granted(MIB256), None, Vec::new());
    assert_eq!(take_window(&mut link, &CLAIM), Err(Error::Malformed));
    // Un refus propre : rendu tel quel.
    for refusal in [STATUS_NONE, STATUS_DENIED] {
        let mut link = Fixed(status(refusal), None, Vec::new());
        assert_eq!(take_window(&mut link, &CLAIM), Err(Error::Refused(refusal)));
    }
}

#[test]
fn the_window_is_taken_once_per_claim() {
    let mut registry = machine();
    claim(&mut registry, SCREEN, DISPLAY);
    registry.claimed(0, Interrupt::MsiX, 0x4000);
    assert!(registry.window(0, MIB256));
    assert!(matches!(
        take_of(&mut registry, SCREEN, 0x0018),
        Action::Take { .. }
    ));
    // Une seconde poignée sur la même fenêtre ne se prend pas : celle du
    // pilote est la seule dont des blobs sont dérivés.
    assert_eq!(
        take_of(&mut registry, SCREEN, 0x0018),
        Action::Reply(status(STATUS_NONE))
    );
    // Les registres, eux, se reprennent comme avant.
    for _ in 0..2 {
        assert!(matches!(
            registry.decide(&call(SCREEN, [OP_TAKE, 0x0018, What::Registers as u64, 0])),
            Action::Take { .. }
        ));
    }
    // Un pilote relancé réclame de nouveau : la fenêtre, annoncée de
    // nouveau, se prend une fois.
    claim(&mut registry, SCREEN, DISPLAY);
    registry.claimed(0, Interrupt::MsiX, 0x4000);
    assert!(registry.window(0, MIB256));
    assert!(matches!(
        take_of(&mut registry, SCREEN, 0x0018),
        Action::Take { .. }
    ));
    assert_eq!(
        take_of(&mut registry, SCREEN, 0x0018),
        Action::Reply(status(STATUS_NONE))
    );
}
