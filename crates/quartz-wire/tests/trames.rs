//! Protocole des trames : serveur du pilote de la carte réseau, client
//! unique, chaque côté tenant l'autre pour hostile.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_essai::campaign;
use quartz_wire::frames::{
    Action, Client, Error, FLAG_LINK_UP, LABEL, Link, MAX_FRAME, MIN_FRAME, OP_ATTACH, OP_DETACH,
    OP_INFO, OP_RECEIVE, OP_SEND, RECEIVE_OFFSET, SEND_OFFSET, STATUS_BAD_REQUEST, STATUS_BUSY,
    STATUS_DEVICE, STATUS_FULL, STATUS_NO_WINDOW, STATUS_OK, Sent, Server, WINDOW_BYTES, done,
    status,
};
use quartz_wire::{Call, Words};

const MAC: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];

fn call(caller: u64, words: Words, handles: u8) -> Call {
    Call {
        caller,
        label: LABEL,
        bytes: 0,
        handles,
        words,
    }
}

fn owned_by(caller: u64) -> Server {
    let mut server = Server::new(MAC, true);
    assert_eq!(
        server.decide(&call(caller, [OP_ATTACH, 0, 0, 0], 1)),
        Action::Attach { caller }
    );
    assert_eq!(
        server.attached(caller, WINDOW_BYTES),
        [STATUS_OK, WINDOW_BYTES, 0, 0]
    );
    server
}

#[test]
fn the_window_holds_one_frame_each_way() {
    assert!(SEND_OFFSET + MAX_FRAME as u64 <= RECEIVE_OFFSET);
    assert!(RECEIVE_OFFSET + MAX_FRAME as u64 <= WINDOW_BYTES);
    assert_eq!((MIN_FRAME, MAX_FRAME), (14, 1514));
}

#[test]
fn info_gives_the_address_and_the_link() {
    let mut server = Server::new(MAC, true);
    let Action::Reply(reply) = server.decide(&call(3, [OP_INFO, 0, 0, 0], 0)) else {
        panic!()
    };
    assert_eq!(reply[0], STATUS_OK);
    assert_eq!(reply[2], FLAG_LINK_UP);
    server.set_link(false);
    let Action::Reply(reply) = server.decide(&call(3, [OP_INFO, 0, 0, 0], 0)) else {
        panic!()
    };
    assert_eq!(reply[2], 0);
}

#[test]
fn one_client_owns_the_card() {
    let mut server = owned_by(7);
    assert_eq!(
        server.decide(&call(8, [OP_ATTACH, 0, 0, 0], 1)),
        Action::Reply(status(STATUS_BUSY))
    );
    for words in [
        [OP_SEND, 60, 0, 0],
        [OP_RECEIVE, 0, 0, 0],
        [OP_DETACH, 0, 0, 0],
    ] {
        assert_eq!(
            server.decide(&call(8, words, 0)),
            Action::Reply(status(STATUS_NO_WINDOW)),
            "{words:?}"
        );
    }
    // Le propriétaire peut confier une autre fenêtre.
    assert_eq!(
        server.decide(&call(7, [OP_ATTACH, 0, 0, 0], 1)),
        Action::Attach { caller: 7 }
    );
    // Mort du client : la carte est libre.
    server.forget();
    assert_eq!(
        server.decide(&call(8, [OP_ATTACH, 0, 0, 0], 1)),
        Action::Attach { caller: 8 }
    );
}

#[test]
fn only_a_window_of_the_exact_size_is_kept() {
    let mut server = Server::new(MAC, true);
    for bytes in [0, 4095, 8192, u64::MAX] {
        assert_eq!(
            server.decide(&call(7, [OP_ATTACH, 0, 0, 0], 1)),
            Action::Attach { caller: 7 }
        );
        assert_eq!(server.attached(7, bytes), status(STATUS_BAD_REQUEST));
        assert_eq!(
            server.decide(&call(7, [OP_RECEIVE, 0, 0, 0], 0)),
            Action::Reply(status(STATUS_NO_WINDOW))
        );
    }
    // Une réponse pour un autre appelant que celui de la demande : refusée.
    assert_eq!(server.attached(9, WINDOW_BYTES), status(STATUS_BAD_REQUEST));
}

#[test]
fn sending_and_receiving_are_checked() {
    let mut server = owned_by(7);
    assert_eq!(
        server.decide(&call(7, [OP_SEND, 60, 0, 0], 0)),
        Action::Send { len: 60 }
    );
    for len in [
        0,
        u64::from(MIN_FRAME) - 1,
        u64::from(MAX_FRAME) + 1,
        u64::MAX,
    ] {
        assert_eq!(
            server.decide(&call(7, [OP_SEND, len, 0, 0], 0)),
            Action::Reply(status(STATUS_BAD_REQUEST))
        );
    }
    assert_eq!(
        server.decide(&call(7, [OP_RECEIVE, 0, 0, 0], 0)),
        Action::Receive
    );
    assert_eq!(
        server.decide(&call(7, [OP_DETACH, 0, 0, 0], 0)),
        Action::Detach
    );
    assert_eq!(
        server.decide(&call(7, [OP_RECEIVE, 0, 0, 0], 0)),
        Action::Reply(status(STATUS_NO_WINDOW))
    );
    // Rien d'autre n'est du protocole.
    let mut server = owned_by(7);
    for (words, handles) in [
        ([OP_SEND, 60, 1, 0], 0),
        ([OP_RECEIVE, 0, 0, 1], 0),
        ([OP_INFO, 0, 0, 0], 1),
        ([OP_ATTACH, 0, 0, 0], 0),
        ([99, 0, 0, 0], 0),
    ] {
        assert_eq!(
            server.decide(&call(7, words, handles)),
            Action::Reply(status(STATUS_BAD_REQUEST)),
            "{words:?}"
        );
    }
    let mut other = call(7, [OP_INFO, 0, 0, 0], 0);
    other.label = 0x5142_0001;
    assert_eq!(
        server.decide(&other),
        Action::Reply(status(STATUS_BAD_REQUEST))
    );
}

#[test]
fn replies_say_what_happened() {
    assert_eq!(Server::sent(Sent::Queued), status(STATUS_OK));
    assert_eq!(Server::sent(Sent::Full), status(STATUS_FULL));
    assert_eq!(Server::sent(Sent::Failed), status(STATUS_DEVICE));
    assert_eq!(Server::received(Some(60), true), [STATUS_OK, 60, 1, 0]);
    assert_eq!(Server::received(None, false), [STATUS_OK, 0, 0, 0]);
    assert_eq!(done(true), status(STATUS_OK));
    assert_eq!(done(false), status(STATUS_DEVICE));
}

// --- Client -----------------------------------------------------------------

/// Un pilote : le vrai serveur, ou des réponses forgées.
struct Wire {
    server: Server,
    forged: Option<Words>,
    calls: Vec<(Words, Option<u64>)>,
}

impl Link for Wire {
    type Error = ();

    fn call(&mut self, label: u32, words: Words, window: Option<u64>) -> Result<Words, ()> {
        self.calls.push((words, window));
        if let Some(forged) = self.forged {
            return Ok(forged);
        }
        let mut call = call(7, words, u8::from(window.is_some()));
        call.label = label;
        Ok(match self.server.decide(&call) {
            Action::Reply(words) => words,
            Action::Attach { caller } => self.server.attached(caller, WINDOW_BYTES),
            Action::Send { .. } => Server::sent(Sent::Queued),
            Action::Receive => Server::received(Some(64), false),
            Action::Detach => done(true),
            other => panic!("une carte Ethernet ne rend pas {other:?}"),
        })
    }
}

fn wire() -> Wire {
    Wire {
        server: Server::new(MAC, true),
        forged: None,
        calls: Vec::new(),
    }
}

#[test]
fn a_client_attaches_then_sends_and_receives() {
    let mut wire = wire();
    let mut client = Client::open(&mut wire).unwrap();
    assert_eq!(client.mac(), MAC);
    assert!(client.link_up());
    assert_eq!(
        client.send(&mut wire, 60),
        Err(Error::Invalid(STATUS_NO_WINDOW))
    );
    client.attach(&mut wire, 42, WINDOW_BYTES).unwrap();
    assert_eq!(wire.calls.last().unwrap().1, Some(42));
    assert_eq!(client.send(&mut wire, 60), Ok(true));
    assert_eq!(client.receive(&mut wire), Ok(Some((64, false))));
    assert_eq!(
        client.send(&mut wire, u64::from(MAX_FRAME) + 1),
        Err(Error::Invalid(STATUS_BAD_REQUEST))
    );
    client.detach(&mut wire).unwrap();
    assert_eq!(
        client.receive(&mut wire),
        Err(Error::Invalid(STATUS_NO_WINDOW))
    );
}

#[test]
fn a_full_card_is_not_an_error() {
    let mut wire = wire();
    let mut client = Client::open(&mut wire).unwrap();
    client.attach(&mut wire, 42, WINDOW_BYTES).unwrap();
    wire.forged = Some(status(STATUS_FULL));
    assert_eq!(client.send(&mut wire, 60), Ok(false));
}

#[test]
fn forged_replies_are_refused() {
    let mut wire = wire();
    let mut client = Client::open(&mut wire).unwrap();
    client.attach(&mut wire, 42, WINDOW_BYTES).unwrap();
    for forged in [
        [STATUS_OK, u64::from(MAX_FRAME) + 1, 0, 0],
        [STATUS_OK, u64::from(MIN_FRAME) - 1, 0, 0],
        [STATUS_OK, 60, 2, 0],
        [STATUS_OK, 60, 0, 1],
        [STATUS_OK, 0, 1, 0],
        [0x100, 0, 0, 0],
    ] {
        wire.forged = Some(forged);
        assert_eq!(
            client.receive(&mut wire),
            Err(Error::Malformed),
            "{forged:?}"
        );
    }
    wire.forged = Some([STATUS_OK, 1, 0, 0]);
    assert_eq!(client.send(&mut wire, 60), Err(Error::Malformed));
    wire.forged = Some([STATUS_OK, 1 << 48, 0, 0]);
    assert_eq!(Client::open(&mut wire).err(), Some(Error::Malformed));
    // Drapeau inconnu (2 est celui d'une carte Wi-Fi).
    wire.forged = Some([STATUS_OK, 0, 4, 0]);
    assert_eq!(Client::open(&mut wire).err(), Some(Error::Malformed));
    wire.forged = Some(status(STATUS_BUSY));
    assert_eq!(
        client.attach(&mut wire, 42, WINDOW_BYTES),
        Err(Error::Refused(STATUS_BUSY))
    );
}

#[test]
fn fuzz_server_never_acts_for_a_stranger() {
    campaign("trames-serveur", |rng| {
        let mut server = Server::new(MAC, true);
        let mut owner: Option<u64> = None;
        for _ in 0..rng.below(64) {
            let caller = rng.below(3);
            let op = rng.below(7);
            let words = [op, rng.below(2000), rng.below(2), rng.below(2)];
            let handles = rng.below(2) as u8;
            match server.decide(&call(caller, words, handles)) {
                Action::Reply(_) => {}
                Action::Attach { caller: who } => {
                    assert_eq!(who, caller);
                    assert!(owner.is_none() || owner == Some(caller));
                    let bytes = if rng.chance(3, 4) {
                        WINDOW_BYTES
                    } else {
                        rng.next_u64()
                    };
                    if server.attached(who, bytes)[0] == STATUS_OK {
                        owner = Some(who);
                    } else {
                        owner = None;
                    }
                }
                Action::Send { len } => {
                    assert_eq!(owner, Some(caller));
                    assert!((MIN_FRAME..=MAX_FRAME).contains(&(len as u32)));
                }
                Action::Receive => assert_eq!(owner, Some(caller)),
                Action::Detach => {
                    assert_eq!(owner, Some(caller));
                    owner = None;
                }
                other => panic!("une carte Ethernet ne rend pas {other:?}"),
            }
            if rng.chance(1, 32) {
                server.forget();
                owner = None;
            }
        }
    });
}
