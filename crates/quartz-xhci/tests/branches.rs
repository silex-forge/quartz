//! La liste de ce qui est branché, d'après les notes du pilote.

use quartz_essai::campaign;
use quartz_xhci::roster::{ENTRIES, Entry, Roster, State};
use quartz_xhci::{Identity, Note, Step};

const MOUSE: Identity = Identity {
    vendor: 0x1234,
    product: 0xABCD,
    class: 0,
    subclass: 0,
    protocol: 0,
};

fn list(roster: &Roster) -> Vec<Entry> {
    roster.entries().collect()
}

#[test]
fn a_device_enters_with_its_name_then_its_fate_and_leaves() {
    let mut roster = Roster::new();
    assert_eq!(list(&roster), []);
    assert!(roster.apply(Note::Identified {
        port: 3,
        identity: MOUSE
    }));
    assert_eq!(
        list(&roster),
        [Entry {
            port: 3,
            identity: Some(MOUSE),
            state: State::Seen
        }]
    );
    assert!(roster.apply(Note::Attached {
        port: 3,
        keyboard: false,
        pointer: true
    }));
    let served = State::Served {
        keyboard: false,
        pointer: true,
    };
    assert_eq!(list(&roster)[0].state, served);
    assert_eq!(list(&roster)[0].identity, Some(MOUSE));
    // La même note deux fois ne change rien.
    assert!(!roster.apply(Note::Attached {
        port: 3,
        keyboard: false,
        pointer: true
    }));
    // Un autre port qui s'en va non plus.
    assert!(!roster.apply(Note::Detached { port: 4 }));
    assert!(roster.apply(Note::Detached { port: 3 }));
    assert_eq!(list(&roster), []);
}

#[test]
fn a_device_without_a_name_is_listed_by_its_fate() {
    let mut roster = Roster::new();
    assert!(roster.apply(Note::Ignored { port: 2 }));
    assert!(roster.apply(Note::Failed {
        port: 5,
        step: Step::Descriptor
    }));
    assert_eq!(
        list(&roster),
        [
            Entry {
                port: 2,
                identity: None,
                state: State::Ignored
            },
            Entry {
                port: 5,
                identity: None,
                state: State::Failed
            }
        ]
    );
    assert!(roster.apply(Note::Gone { port: 2 }));
    assert_eq!(list(&roster).len(), 1);
    assert_eq!(list(&roster)[0].port, 5);
}

#[test]
fn a_new_name_on_a_port_replaces_the_device_that_was_there() {
    let mut roster = Roster::new();
    roster.apply(Note::Ignored { port: 1 });
    let other = Identity { vendor: 7, ..MOUSE };
    assert!(roster.apply(Note::Identified {
        port: 1,
        identity: other
    }));
    assert_eq!(
        list(&roster),
        [Entry {
            port: 1,
            identity: Some(other),
            state: State::Seen
        }]
    );
}

#[test]
fn a_full_list_drops_the_newcomers_and_keeps_its_bound() {
    let mut roster = Roster::new();
    for port in 1..=40 {
        roster.apply(Note::Ignored { port });
    }
    assert_eq!(list(&roster).len(), ENTRIES);
    assert!(list(&roster).iter().all(|entry| entry.port <= 32));
    // Une place rendue est reprise.
    roster.apply(Note::Gone { port: 7 });
    assert!(roster.apply(Note::Ignored { port: 40 }));
    assert_eq!(list(&roster).len(), ENTRIES);
}

#[test]
fn the_same_name_said_again_changes_nothing_wherever_the_entry_sits() {
    let mut roster = Roster::new();
    let named = |port| Note::Identified {
        port,
        identity: MOUSE,
    };
    assert!(roster.apply(named(1)));
    assert!(roster.apply(named(2)));
    // La première place se libère : l'entrée du port 2 n'y remonte pas.
    assert!(roster.apply(Note::Gone { port: 1 }));
    let before = list(&roster);
    assert!(!roster.apply(named(2)));
    assert_eq!(list(&roster), before);
    // Un autre nom au même port : l'entrée change, sans doublon.
    assert!(roster.apply(Note::Identified {
        port: 2,
        identity: Identity {
            vendor: 0x4242,
            ..MOUSE
        },
    }));
    assert_eq!(list(&roster).len(), 1);
    assert_eq!(
        list(&roster)[0].identity.map(|identity| identity.vendor),
        Some(0x4242)
    );
}

#[test]
fn fuzz_one_entry_a_port_whatever_the_notes() {
    campaign("xhci-branches", |rng| {
        let mut roster = Roster::new();
        for _ in 0..64 {
            let port = rng.byte() % 48;
            let note = match rng.below(6) {
                0 => Note::Identified {
                    port,
                    identity: Identity {
                        vendor: 1 + u16::from(rng.byte()),
                        ..MOUSE
                    },
                },
                1 => Note::Attached {
                    port,
                    keyboard: rng.chance(1, 2),
                    pointer: rng.chance(1, 2),
                },
                2 => Note::Ignored { port },
                3 => Note::Failed {
                    port,
                    step: Step::Reset,
                },
                4 => Note::Detached { port },
                _ => Note::Gone { port },
            };
            let before = list(&roster);
            let changed = roster.apply(note);
            let after = list(&roster);
            assert_eq!(changed, before != after);
            assert!(after.len() <= ENTRIES);
            for entry in &after {
                assert_eq!(after.iter().filter(|e| e.port == entry.port).count(), 1);
            }
            if matches!(note, Note::Detached { .. } | Note::Gone { .. }) {
                assert!(after.iter().all(|entry| entry.port != port));
            }
        }
    });
}
