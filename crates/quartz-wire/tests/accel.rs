//! Protocole de l'accélération : un seul client, des blobs rangés dans la
//! fenêtre de l'hôte par le pilote, un budget ; le client est hostile.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_essai::campaign;
use quartz_wire::accel::{
    Action, FLAG_MAPPABLE, LABEL, Limits, MAX_BLOBS, MAX_SUBMIT_BYTES, OP_BLOB_CREATE,
    OP_BLOB_DESTROY, OP_HELLO, OP_SUBMIT, RESOURCE_FIRST, STATUS_BAD_REQUEST, STATUS_BUSY,
    STATUS_DENIED, STATUS_DEVICE, STATUS_NONE, STATUS_OK, Server, status,
};
use quartz_wire::{Call, Words};

const CLIENT: u64 = 7;
const PAGE: u64 = 4096;
const WINDOW: u64 = 256 << 20;
const LIMITS: Limits = Limits {
    blobs: 8,
    bytes: 64 << 20,
};

fn call(caller: u64, words: Words, bytes: u16) -> Call {
    Call {
        caller,
        label: LABEL,
        bytes,
        handles: 0,
        words,
    }
}

fn ask(server: &mut Server, words: Words) -> Action {
    server.decide(&call(CLIENT, words, 0))
}

fn refused(refusal: u64) -> Action {
    Action::Reply(status(refusal))
}

/// Un serveur dont le client a dit bonjour.
fn greeted() -> Server {
    let mut server = Server::new(CLIENT, WINDOW, 160, LIMITS);
    assert_eq!(
        ask(&mut server, [OP_HELLO, 0, 0, 0]),
        Action::Hello { again: false }
    );
    assert_eq!(server.greeted(true), [STATUS_OK, 160, WINDOW, 0]);
    server
}

/// Crée un blob et le dit fait ; rend (ressource, décalage).
fn create(server: &mut Server, bytes: u64, blob: u64) -> (u32, u64) {
    let Action::Create {
        slot,
        resource,
        blob: carried,
        offset,
        bytes: kept,
    } = ask(server, [OP_BLOB_CREATE, bytes, blob, FLAG_MAPPABLE])
    else {
        panic!("création de {bytes} octets refusée");
    };
    assert_eq!((carried, kept), (blob, bytes));
    assert_eq!(
        server.created(slot, Some(3)),
        [STATUS_OK, u64::from(resource), bytes, 3]
    );
    (resource, offset)
}

#[test]
fn only_the_client_named_by_the_driver_is_served() {
    let mut server = Server::new(CLIENT, WINDOW, 160, LIMITS);
    for other in [0, CLIENT + 1, u64::MAX] {
        assert_eq!(
            server.decide(&call(other, [OP_HELLO, 0, 0, 0], 0)),
            refused(STATUS_DENIED)
        );
    }
    // Un autre protocole, une poignée jointe, des octets sans objet.
    let mut wrong = call(CLIENT, [OP_HELLO, 0, 0, 0], 0);
    wrong.label = LABEL + 1;
    assert_eq!(server.decide(&wrong), refused(STATUS_BAD_REQUEST));
    let mut wrong = call(CLIENT, [OP_HELLO, 0, 0, 0], 0);
    wrong.handles = 1;
    assert_eq!(server.decide(&wrong), refused(STATUS_BAD_REQUEST));
    assert_eq!(
        server.decide(&call(CLIENT, [OP_HELLO, 0, 0, 0], 4)),
        refused(STATUS_BAD_REQUEST)
    );
    for words in [
        [0, 0, 0, 0],
        [OP_HELLO, 1, 0, 0],
        [OP_HELLO, 0, 0, 1],
        [99, 0, 0, 0],
    ] {
        assert_eq!(
            ask(&mut server, words),
            refused(STATUS_BAD_REQUEST),
            "{words:?}"
        );
    }
}

#[test]
fn a_card_without_acceleration_serves_no_one() {
    // Pas de fenêtre, ou pas de capset : rien, même au bon client.
    for (window, capset) in [(0, 160), (WINDOW, 0)] {
        let mut server = Server::new(CLIENT, window, capset, LIMITS);
        assert_eq!(ask(&mut server, [OP_HELLO, 0, 0, 0]), refused(STATUS_NONE));
        assert_eq!(
            ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
            refused(STATUS_NONE)
        );
    }
}

#[test]
fn a_capset_that_no_message_carries_is_no_acceleration() {
    use quartz_wire::accel::MAX_CAPSET_BYTES;
    assert_eq!(MAX_CAPSET_BYTES, 256);
    let mut server = Server::new(CLIENT, WINDOW, MAX_CAPSET_BYTES + 1, LIMITS);
    assert_eq!(ask(&mut server, [OP_HELLO, 0, 0, 0]), refused(STATUS_NONE));
    let mut server = Server::new(CLIENT, WINDOW, MAX_CAPSET_BYTES, LIMITS);
    assert_eq!(
        ask(&mut server, [OP_HELLO, 0, 0, 0]),
        Action::Hello { again: false }
    );
    assert_eq!(server.greeted(true), [STATUS_OK, 256, WINDOW, 0]);
}

#[test]
fn nothing_is_done_before_hello_and_hello_again_starts_over() {
    let mut server = Server::new(CLIENT, WINDOW, 160, LIMITS);
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BAD_REQUEST)
    );
    assert_eq!(
        server.decide(&call(CLIENT, [OP_SUBMIT, 0, 0, 0], 8)),
        refused(STATUS_BAD_REQUEST)
    );
    assert_eq!(
        ask(&mut server, [OP_BLOB_DESTROY, 0x100, 0, 0]),
        refused(STATUS_BAD_REQUEST)
    );
    // Le contexte que la carte refuse : pas de session.
    assert_eq!(
        ask(&mut server, [OP_HELLO, 0, 0, 0]),
        Action::Hello { again: false }
    );
    assert_eq!(server.greeted(false), status(STATUS_DEVICE));
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BAD_REQUEST)
    );
    // Un client relancé redit bonjour : tout ce que tenait l'ancien est à
    // rendre par le pilote (`again`), et la session repart de rien.
    let mut server = greeted();
    let (first, _) = create(&mut server, PAGE, 0);
    assert_eq!(server.live().count(), 1);
    assert_eq!(
        ask(&mut server, [OP_HELLO, 0, 0, 0]),
        Action::Hello { again: true }
    );
    // Tant que le pilote n'a pas répondu, l'ancienne session se laisse
    // encore lire (il lui faut ses ressources pour les rendre).
    assert_eq!(server.live().collect::<Vec<_>>(), [(first, 0, PAGE)]);
    assert_eq!(server.greeted(true), [STATUS_OK, 160, WINDOW, 0]);
    assert_eq!(server.live().count(), 0);
    assert_eq!(
        ask(&mut server, [OP_BLOB_DESTROY, u64::from(first), 0, 0]),
        refused(STATUS_NONE)
    );
    // Les numéros de ressource ne sont pas repris d'une session à l'autre.
    let (second, offset) = create(&mut server, PAGE, 0);
    assert!(second > first);
    assert_eq!(offset, 0);
}

#[test]
fn blobs_are_laid_in_the_window_by_the_driver_without_overlap() {
    let mut server = greeted();
    let (a, at_a) = create(&mut server, 2 * PAGE, 0);
    let (b, at_b) = create(&mut server, 32 * PAGE, 0x55);
    let (c, at_c) = create(&mut server, PAGE, 0);
    assert_eq!(
        (a, b, c),
        (RESOURCE_FIRST, RESOURCE_FIRST + 1, RESOURCE_FIRST + 2)
    );
    assert_eq!((at_a, at_b, at_c), (0, 2 * PAGE, 34 * PAGE));
    // Un trou rendu est repris par le premier blob qui y tient.
    assert_eq!(
        ask(&mut server, [OP_BLOB_DESTROY, u64::from(b), 0, 0]),
        Action::Destroy {
            slot: 1,
            resource: b
        }
    );
    assert_eq!(server.destroyed(1), status(STATUS_OK));
    let (_, at_d) = create(&mut server, 33 * PAGE, 0);
    assert_eq!(at_d, 35 * PAGE);
    let (_, at_e) = create(&mut server, 32 * PAGE, 0);
    assert_eq!(at_e, 2 * PAGE);
    // Détruire deux fois, ou une ressource d'ailleurs (le 2D en tient de
    // 1 à 3) : rien.
    for resource in [u64::from(b), 1, 2, 3, 0, u64::MAX, 1 << 32 | u64::from(a)] {
        assert_eq!(
            ask(&mut server, [OP_BLOB_DESTROY, resource, 0, 0]),
            refused(STATUS_NONE),
            "{resource:#x}"
        );
    }
}

#[test]
fn a_blob_must_be_whole_pages_mappable_and_within_the_budget() {
    let mut server = greeted();
    for (bytes, flags) in [
        (0, FLAG_MAPPABLE),
        (PAGE - 1, FLAG_MAPPABLE),
        (PAGE + 1, FLAG_MAPPABLE),
        (!0xFFF_u64, FLAG_MAPPABLE),
        // Seul « projetable » est servi : ni partage, ni autre carte.
        (PAGE, 0),
        (PAGE, FLAG_MAPPABLE | 2),
        (PAGE, FLAG_MAPPABLE | 4),
        (PAGE, u64::MAX),
    ] {
        assert_eq!(
            ask(&mut server, [OP_BLOB_CREATE, bytes, 0, flags]),
            refused(STATUS_BAD_REQUEST),
            "{bytes:#x} {flags:#x}"
        );
    }
    // Le budget d'octets, juste, puis dépassé d'une page.
    assert_eq!(
        ask(
            &mut server,
            [OP_BLOB_CREATE, LIMITS.bytes + PAGE, 0, FLAG_MAPPABLE]
        ),
        refused(STATUS_BUSY)
    );
    create(&mut server, LIMITS.bytes - PAGE, 0);
    create(&mut server, PAGE, 0);
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BUSY)
    );
    // Le nombre de blobs.
    let mut server = greeted();
    for _ in 0..LIMITS.blobs {
        create(&mut server, PAGE, 0);
    }
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BUSY)
    );
    // Une fenêtre plus petite que le budget borne aussi.
    let mut small = Server::new(CLIENT, 4 * PAGE, 160, LIMITS);
    ask(&mut small, [OP_HELLO, 0, 0, 0]);
    small.greeted(true);
    create(&mut small, 3 * PAGE, 0);
    assert_eq!(
        ask(&mut small, [OP_BLOB_CREATE, 2 * PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BUSY)
    );
    create(&mut small, PAGE, 0);
    // Des bornes démesurées sont ramenées à ce que le pilote sait tenir.
    let huge = Limits {
        blobs: usize::MAX,
        bytes: u64::MAX,
    };
    let mut server = Server::new(CLIENT, WINDOW, 160, huge);
    ask(&mut server, [OP_HELLO, 0, 0, 0]);
    server.greeted(true);
    for _ in 0..MAX_BLOBS {
        create(&mut server, PAGE, 0);
    }
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BUSY)
    );
}

#[test]
fn a_blob_the_card_refuses_leaves_nothing_behind() {
    let mut server = greeted();
    let Action::Create { slot, resource, .. } =
        ask(&mut server, [OP_BLOB_CREATE, 8 * PAGE, 0, FLAG_MAPPABLE])
    else {
        panic!()
    };
    // Une seule demande à la fois : le pilote répond avant d'en recevoir
    // une autre ; s'il ne l'a pas fait, la suivante est refusée.
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BUSY)
    );
    assert_eq!(server.created(slot, None), status(STATUS_DEVICE));
    assert_eq!(server.live().count(), 0);
    // La place et le budget sont rendus, pas le numéro.
    let (next, offset) = create(&mut server, LIMITS.bytes, 0);
    assert_eq!((next, offset), (resource + 1, 0));
    // Dire fait ce qui n'est pas en cours : rien.
    assert_eq!(server.created(slot, Some(1)), status(STATUS_BAD_REQUEST));
    assert_eq!(
        server.created(usize::MAX, Some(1)),
        status(STATUS_BAD_REQUEST)
    );
    assert_eq!(server.destroyed(5), status(STATUS_BAD_REQUEST));
    assert_eq!(server.destroyed(usize::MAX), status(STATUS_BAD_REQUEST));
}

#[test]
fn a_submission_is_whole_words_within_the_message() {
    let mut server = greeted();
    for bytes in [4, 8, 96, MAX_SUBMIT_BYTES] {
        assert_eq!(
            server.decide(&call(CLIENT, [OP_SUBMIT, 0, 0, 0], bytes)),
            Action::Submit { bytes }
        );
    }
    for bytes in [
        0,
        1,
        2,
        3,
        6,
        MAX_SUBMIT_BYTES + 1,
        MAX_SUBMIT_BYTES + 3,
        511,
    ] {
        assert_eq!(
            server.decide(&call(CLIENT, [OP_SUBMIT, 0, 0, 0], bytes)),
            refused(STATUS_BAD_REQUEST),
            "{bytes}"
        );
    }
    assert_eq!(
        server.decide(&call(CLIENT, [OP_SUBMIT, 1, 0, 0], 8)),
        refused(STATUS_BAD_REQUEST)
    );
    // Ce qu'un message de Basalte porte (`MESSAGE_MAX_BYTES`).
    assert_eq!(MAX_SUBMIT_BYTES, 256);
}

#[test]
fn a_hostile_client_never_gets_overlapping_blobs_nor_more_than_its_budget() {
    campaign("accel-fenetre", |rng| {
        let window = (1 + rng.below(64)) * PAGE;
        let limits = Limits {
            blobs: 1 + rng.below(12) as usize,
            bytes: (1 + rng.below(80)) * PAGE,
        };
        let mut server = Server::new(CLIENT, window, 160, limits);
        ask(&mut server, [OP_HELLO, 0, 0, 0]);
        server.greeted(true);
        let mut seen = Vec::new();
        for _ in 0..200 {
            let words = match rng.below(8) {
                0..=3 => [
                    OP_BLOB_CREATE,
                    rng.below(12) * PAGE,
                    rng.next_u64(),
                    FLAG_MAPPABLE,
                ],
                4..=5 => {
                    let known = seen.len() as u64;
                    let resource = if known != 0 && rng.below(4) != 0 {
                        seen[rng.below(known) as usize]
                    } else {
                        rng.below(0x200)
                    };
                    [OP_BLOB_DESTROY, resource, 0, 0]
                }
                6 => [OP_HELLO, 0, 0, 0],
                _ => [rng.below(6), rng.next_u64(), rng.below(3), rng.below(3)],
            };
            match ask(&mut server, words) {
                Action::Create { slot, resource, .. } => {
                    assert!(!seen.contains(&u64::from(resource)), "numéro repris");
                    seen.push(u64::from(resource));
                    let done = (rng.below(5) != 0).then_some(1);
                    server.created(slot, done);
                }
                Action::Destroy { slot, .. } => {
                    server.destroyed(slot);
                }
                Action::Hello { .. } => {
                    server.greeted(rng.below(6) != 0);
                }
                Action::Submit { .. } | Action::Reply(_) => {}
            }
            let live: Vec<_> = server.live().collect();
            assert!(live.len() <= limits.blobs.min(MAX_BLOBS));
            assert!(live.iter().map(|blob| blob.2).sum::<u64>() <= limits.bytes.min(window));
            for (index, (resource, offset, bytes)) in live.iter().enumerate() {
                assert!(*resource >= RESOURCE_FIRST);
                assert!(*bytes != 0 && bytes % PAGE == 0 && offset % PAGE == 0);
                assert!(offset + bytes <= window);
                for (other, at, len) in &live[index + 1..] {
                    assert_ne!(other, resource);
                    assert!(offset + bytes <= *at || at + len <= *offset, "recouvrement");
                }
            }
        }
    });
}
