//! Protocole des blocs : serveur du pilote, relais de lecture seule,
//! client, chaque côté tenant l'autre pour hostile.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_essai::campaign;
use quartz_wire::block::{
    Action, CLIENTS, Client, Error, FLAG_WRITABLE, Geometry, LABEL, Link, OP_ATTACH, OP_DETACH,
    OP_FLUSH, OP_INFO, OP_READ, OP_WRITE, ReadOnly, Relayed, STATUS_BAD_REQUEST, STATUS_BUSY,
    STATUS_DEVICE, STATUS_NO_WINDOW, STATUS_OK, STATUS_OUT_OF_RANGE, STATUS_READ_ONLY, Server,
    Span, WINDOW_MAX, WINDOW_MIN, done, status,
};
use quartz_wire::{Call, Words};

fn call(caller: u64, words: Words, handles: u8) -> Call {
    Call {
        caller,
        label: LABEL,
        bytes: 0,
        handles,
        words,
    }
}

fn disk() -> Geometry {
    Geometry::new(512, 1000).unwrap()
}

/// Serveur dont le demandeur 7 a confié une fenêtre de `bytes` octets.
fn attached(writable: bool, bytes: u64) -> Server {
    let mut server = Server::new(disk(), writable);
    let action = server.decide(&call(7, [OP_ATTACH, 0, 0, 0], 1));
    assert_eq!(action, Action::Attach { slot: 0, caller: 7 });
    assert_eq!(server.attached(0, 7, bytes), [STATUS_OK, bytes, 0, 0]);
    server
}

#[test]
fn a_geometry_is_a_sound_disk_or_nothing() {
    for bytes in [512, 1024, 2048, 4096] {
        assert!(Geometry::new(bytes, 1).is_some());
    }
    for bytes in [0, 1, 256, 513, 1000, 8192, u32::MAX] {
        assert!(Geometry::new(bytes, 1).is_none(), "{bytes}");
    }
    assert!(Geometry::new(512, 0).is_none());
    // Le disque tient en octets dans 63 bits, pas plus.
    assert!(Geometry::new(4096, (u64::MAX >> 1) / 4096).is_some());
    assert!(Geometry::new(4096, (u64::MAX >> 1) / 4096 + 1).is_none());
    let disk = disk();
    assert_eq!((disk.block_bytes(), disk.blocks()), (512, 1000));
}

#[test]
fn the_server_describes_its_disk_and_says_whether_it_writes() {
    let mut server = Server::new(disk(), true);
    assert_eq!(
        server.decide(&call(7, [OP_INFO, 0, 0, 0], 0)),
        Action::Reply([STATUS_OK, 512 | FLAG_WRITABLE << 32, 1000, 0])
    );
    let mut server = Server::new(disk(), false);
    assert_eq!(
        server.decide(&call(7, [OP_INFO, 0, 0, 0], 0)),
        Action::Reply([STATUS_OK, 512, 1000, 0])
    );
}

#[test]
fn a_request_that_is_not_exactly_one_of_the_protocol_is_refused() {
    let mut server = attached(true, 8192);
    let bad = Action::Reply(status(STATUS_BAD_REQUEST));
    let mut other = call(7, [OP_INFO, 0, 0, 0], 0);
    other.label = LABEL + 1;
    assert_eq!(server.decide(&other), bad);
    let mut bytes = call(7, [OP_INFO, 0, 0, 0], 0);
    bytes.bytes = 1;
    assert_eq!(server.decide(&bytes), bad);
    for (words, handles) in [
        ([0, 0, 0, 0], 0),
        ([7, 0, 0, 0], 0),
        ([OP_INFO, 1, 0, 0], 0),
        ([OP_INFO, 0, 0, 1], 0),
        ([OP_INFO, 0, 0, 0], 1),
        ([OP_ATTACH, 0, 0, 0], 0),
        ([OP_ATTACH, 0, 0, 0], 2),
        ([OP_ATTACH, 0, 1, 0], 1),
        ([OP_READ, 0, 1, 0], 1),
        ([OP_WRITE, 0, 1, 0], 1),
        ([OP_FLUSH, 0, 0, 1], 0),
        ([OP_FLUSH, 0, 0, 0], 1),
        ([OP_DETACH, 1, 0, 0], 0),
        ([OP_DETACH, 0, 0, 0], 1),
    ] {
        assert_eq!(
            server.decide(&call(7, words, handles)),
            bad,
            "{words:?} {handles}"
        );
    }
    // Rien de tout cela n'a touché la fenêtre.
    assert!(matches!(
        server.decide(&call(7, [OP_READ, 0, 1, 0], 0)),
        Action::Read { slot: 0, .. }
    ));
}

#[test]
fn a_window_is_whole_pages_within_bounds() {
    for bytes in [
        0,
        1,
        4095,
        4097,
        WINDOW_MIN - 4096,
        WINDOW_MAX + 4096,
        u64::MAX,
    ] {
        let mut server = Server::new(disk(), true);
        assert!(matches!(
            server.decide(&call(7, [OP_ATTACH, 0, 0, 0], 1)),
            Action::Attach { slot: 0, caller: 7 }
        ));
        assert_eq!(
            server.attached(0, 7, bytes),
            status(STATUS_BAD_REQUEST),
            "{bytes}"
        );
        // Une fenêtre refusée n'en est pas une.
        assert_eq!(
            server.decide(&call(7, [OP_READ, 0, 1, 0], 0)),
            Action::Reply(status(STATUS_NO_WINDOW))
        );
        // Sans fenêtre, c'est ce que le client apprend d'abord, même pour
        // des blocs hors du disque : il n'a rien à corriger d'autre avant.
        assert_eq!(
            server.decide(&call(7, [OP_READ, u64::MAX, 1, 0], 0)),
            Action::Reply(status(STATUS_NO_WINDOW))
        );
    }
    for bytes in [WINDOW_MIN, 8192, WINDOW_MAX] {
        attached(true, bytes);
    }
    // Une place hors de la table, ou déjà prise : refus.
    let mut server = attached(true, 4096);
    assert_eq!(
        server.attached(CLIENTS, 9, 4096),
        status(STATUS_BAD_REQUEST)
    );
    assert_eq!(server.attached(0, 9, 4096), status(STATUS_BAD_REQUEST));
}

#[test]
fn a_transfer_stays_on_the_disk_and_in_the_window() {
    let mut server = attached(true, 8192);
    let read = |server: &mut Server, lba, blocks, offset| {
        server.decide(&call(7, [OP_READ, lba, blocks, offset], 0))
    };
    assert_eq!(
        read(&mut server, 10, 4, 512),
        Action::Read {
            slot: 0,
            span: Span {
                lba: 10,
                blocks: 4,
                offset: 512,
                bytes: 2048
            }
        }
    );
    // Le dernier bloc, la fenêtre entière : permis, au bloc près.
    assert!(matches!(read(&mut server, 999, 1, 0), Action::Read { .. }));
    assert!(matches!(read(&mut server, 0, 16, 0), Action::Read { .. }));
    assert!(matches!(
        read(&mut server, 0, 1, 8192 - 512),
        Action::Read { .. }
    ));
    let refused = |status_| Action::Reply(status(status_));
    assert_eq!(read(&mut server, 0, 0, 0), refused(STATUS_OUT_OF_RANGE));
    assert_eq!(read(&mut server, 1000, 1, 0), refused(STATUS_OUT_OF_RANGE));
    assert_eq!(read(&mut server, 999, 2, 0), refused(STATUS_OUT_OF_RANGE));
    assert_eq!(
        read(&mut server, u64::MAX, 1, 0),
        refused(STATUS_OUT_OF_RANGE)
    );
    assert_eq!(
        read(&mut server, 1, u64::MAX, 0),
        refused(STATUS_OUT_OF_RANGE)
    );
    assert_eq!(read(&mut server, 0, 17, 0), refused(STATUS_NO_WINDOW));
    assert_eq!(read(&mut server, 0, 1, 8192), refused(STATUS_NO_WINDOW));
    assert_eq!(read(&mut server, 0, 16, 512), refused(STATUS_NO_WINDOW));
    assert_eq!(
        read(&mut server, 0, 1, u64::MAX - 511),
        refused(STATUS_NO_WINDOW)
    );
    assert_eq!(read(&mut server, 0, 1, 100), refused(STATUS_BAD_REQUEST));
    // L'écriture suit les mêmes règles.
    assert_eq!(
        server.decide(&call(7, [OP_WRITE, 3, 2, 1024], 0)),
        Action::Write {
            slot: 0,
            span: Span {
                lba: 3,
                blocks: 2,
                offset: 1024,
                bytes: 1024
            }
        }
    );
    assert_eq!(
        server.decide(&call(7, [OP_WRITE, 999, 2, 0], 0)),
        refused(STATUS_OUT_OF_RANGE)
    );
    assert_eq!(
        server.decide(&call(7, [OP_FLUSH, 0, 0, 0], 0)),
        Action::Flush
    );
}

#[test]
fn a_read_only_server_refuses_to_write_before_anything_else() {
    let mut server = attached(false, 8192);
    let read_only = Action::Reply(status(STATUS_READ_ONLY));
    assert_eq!(server.decide(&call(7, [OP_WRITE, 3, 2, 0], 0)), read_only);
    assert_eq!(server.decide(&call(7, [OP_FLUSH, 0, 0, 0], 0)), read_only);
    // Même hors du disque, même sans fenêtre, même mal formée.
    assert_eq!(
        server.decide(&call(7, [OP_WRITE, u64::MAX, 0, 1], 0)),
        read_only
    );
    assert_eq!(server.decide(&call(9, [OP_WRITE, 0, 1, 0], 0)), read_only);
    assert_eq!(server.decide(&call(7, [OP_FLUSH, 1, 1, 1], 1)), read_only);
    // Lire reste permis.
    assert!(matches!(
        server.decide(&call(7, [OP_READ, 3, 2, 0], 0)),
        Action::Read { .. }
    ));
}

#[test]
fn each_caller_has_its_own_window_and_only_its_own() {
    let mut server = Server::new(disk(), true);
    for (rank, caller) in [10u64, 11, 12, 13].into_iter().enumerate() {
        assert_eq!(
            server.decide(&call(caller, [OP_ATTACH, 0, 0, 0], 1)),
            Action::Attach { slot: rank, caller }
        );
        let bytes = 4096 * (rank as u64 + 1);
        assert_eq!(
            server.attached(rank, caller, bytes),
            [STATUS_OK, bytes, 0, 0]
        );
    }
    // Un cinquième client : plus de place, et rien n'est pris à personne.
    assert_eq!(
        server.decide(&call(14, [OP_ATTACH, 0, 0, 0], 1)),
        Action::Reply(status(STATUS_BUSY))
    );
    assert_eq!(
        server.decide(&call(14, [OP_READ, 0, 1, 0], 0)),
        Action::Reply(status(STATUS_NO_WINDOW))
    );
    assert_eq!(
        server.decide(&call(14, [OP_DETACH, 0, 0, 0], 0)),
        Action::Reply(status(STATUS_NO_WINDOW))
    );
    // Chacun lit dans sa place, dans les bornes de sa fenêtre.
    assert!(matches!(
        server.decide(&call(12, [OP_READ, 0, 24, 0], 0)),
        Action::Read { slot: 2, .. }
    ));
    assert_eq!(
        server.decide(&call(10, [OP_READ, 0, 24, 0], 0)),
        Action::Reply(status(STATUS_NO_WINDOW))
    );
    // Reprendre libère la place, pour un autre.
    assert_eq!(
        server.decide(&call(11, [OP_DETACH, 0, 0, 0], 0)),
        Action::Detach { slot: 1 }
    );
    assert_eq!(
        server.decide(&call(11, [OP_READ, 0, 1, 0], 0)),
        Action::Reply(status(STATUS_NO_WINDOW))
    );
    assert_eq!(
        server.decide(&call(14, [OP_ATTACH, 0, 0, 0], 1)),
        Action::Attach {
            slot: 1,
            caller: 14
        }
    );
}

#[test]
fn confiding_again_replaces_the_window_and_a_refused_one_leaves_none() {
    let mut server = attached(true, 8192);
    assert_eq!(
        server.decide(&call(7, [OP_ATTACH, 0, 0, 0], 1)),
        Action::Attach { slot: 0, caller: 7 }
    );
    // Entre la demande et la projection, pas de fenêtre.
    assert_eq!(
        server.decide(&call(7, [OP_READ, 0, 1, 0], 0)),
        Action::Reply(status(STATUS_NO_WINDOW))
    );
    assert_eq!(server.attached(0, 7, 4096), [STATUS_OK, 4096, 0, 0]);
    assert_eq!(
        server.decide(&call(7, [OP_READ, 0, 16, 0], 0)),
        Action::Reply(status(STATUS_NO_WINDOW))
    );
    assert!(matches!(
        server.decide(&call(7, [OP_READ, 0, 8, 0], 0)),
        Action::Read { slot: 0, .. }
    ));
}

#[test]
fn a_done_action_is_answered_by_its_state_alone() {
    assert_eq!(done(true), [STATUS_OK, 0, 0, 0]);
    assert_eq!(done(false), [STATUS_DEVICE, 0, 0, 0]);
}

#[test]
fn the_relay_lets_no_write_through() {
    let relay = ReadOnly::new();
    let read_only = Relayed::Reply(status(STATUS_READ_ONLY));
    for words in [
        [OP_WRITE, 0, 1, 0],
        [OP_WRITE, u64::MAX, u64::MAX, u64::MAX],
        [OP_FLUSH, 0, 0, 0],
        [OP_FLUSH, 9, 9, 9],
    ] {
        for handles in [0, 1, 7] {
            assert_eq!(relay.decide(&call(7, words, handles)), read_only);
        }
    }
    // Un détenteur n'y change rien.
    let mut relay = ReadOnly::new();
    let attach = call(7, [OP_ATTACH, 0, 0, 0], 1);
    assert_eq!(relay.decide(&attach), Relayed::Forward);
    relay.answer(&attach, Some([STATUS_OK, 4096, 0, 0]));
    assert_eq!(relay.decide(&call(7, [OP_WRITE, 0, 1, 0], 0)), read_only);
    assert_eq!(relay.decide(&call(7, [OP_FLUSH, 0, 0, 0], 0)), read_only);
}

#[test]
fn the_relay_serves_one_holder_and_describes_to_all() {
    let mut relay = ReadOnly::new();
    let no_window = Relayed::Reply(status(STATUS_NO_WINDOW));
    // Sans détenteur : décrire et confier passent, lire non.
    assert_eq!(
        relay.decide(&call(7, [OP_INFO, 0, 0, 0], 0)),
        Relayed::Forward
    );
    assert_eq!(relay.decide(&call(7, [OP_READ, 0, 1, 0], 0)), no_window);
    assert_eq!(relay.decide(&call(7, [OP_DETACH, 0, 0, 0], 0)), no_window);
    let attach = call(7, [OP_ATTACH, 0, 0, 0], 1);
    assert_eq!(relay.decide(&attach), Relayed::Forward);
    // Une fenêtre que le pilote refuse ne fait pas un détenteur.
    assert_eq!(
        relay.answer(&attach, Some(status(STATUS_BAD_REQUEST))),
        status(STATUS_BAD_REQUEST)
    );
    assert_eq!(relay.decide(&call(7, [OP_READ, 0, 1, 0], 0)), no_window);
    assert_eq!(relay.answer(&attach, None), status(STATUS_DEVICE));
    assert_eq!(relay.decide(&call(7, [OP_READ, 0, 1, 0], 0)), no_window);
    assert_eq!(
        relay.answer(&attach, Some([STATUS_OK, 8192, 0, 0])),
        [STATUS_OK, 8192, 0, 0]
    );
    assert_eq!(
        relay.decide(&call(7, [OP_READ, 5, 1, 0], 0)),
        Relayed::Forward
    );
    // Un autre : décrire, rien de plus.
    assert_eq!(
        relay.decide(&call(8, [OP_INFO, 0, 0, 0], 0)),
        Relayed::Forward
    );
    assert_eq!(
        relay.decide(&call(8, [OP_ATTACH, 0, 0, 0], 1)),
        Relayed::Reply(status(STATUS_BUSY))
    );
    assert_eq!(relay.decide(&call(8, [OP_READ, 5, 1, 0], 0)), no_window);
    assert_eq!(relay.decide(&call(8, [OP_DETACH, 0, 0, 0], 0)), no_window);
    // Le détenteur relancé confie de nouveau.
    assert_eq!(relay.decide(&attach), Relayed::Forward);
    // Il reprend : la place est libre, quoi que dise le pilote.
    let detach = call(7, [OP_DETACH, 0, 0, 0], 0);
    assert_eq!(relay.decide(&detach), Relayed::Forward);
    assert_eq!(relay.answer(&detach, None), status(STATUS_DEVICE));
    assert_eq!(relay.decide(&call(7, [OP_READ, 5, 1, 0], 0)), no_window);
    assert_eq!(
        relay.decide(&call(8, [OP_ATTACH, 0, 0, 0], 1)),
        Relayed::Forward
    );
}

#[test]
fn the_relay_refuses_what_is_not_of_the_protocol_and_hides_the_write_flag() {
    let mut relay = ReadOnly::new();
    let bad = Relayed::Reply(status(STATUS_BAD_REQUEST));
    let mut other = call(7, [OP_INFO, 0, 0, 0], 0);
    other.label = LABEL + 1;
    assert_eq!(relay.decide(&other), bad);
    let mut bytes = call(7, [OP_INFO, 0, 0, 0], 0);
    bytes.bytes = 3;
    assert_eq!(relay.decide(&bytes), bad);
    for (words, handles) in [
        ([0, 0, 0, 0], 0),
        ([9, 0, 0, 0], 0),
        ([OP_INFO, 0, 1, 0], 0),
        ([OP_INFO, 0, 0, 0], 1),
        ([OP_ATTACH, 0, 0, 0], 0),
        ([OP_ATTACH, 1, 0, 0], 1),
        ([OP_READ, 0, 1, 0], 1),
        ([OP_DETACH, 0, 0, 1], 0),
    ] {
        assert_eq!(relay.decide(&call(7, words, handles)), bad, "{words:?}");
    }
    let info = call(7, [OP_INFO, 0, 0, 0], 0);
    assert_eq!(
        relay.answer(&info, Some([STATUS_OK, 512 | FLAG_WRITABLE << 32, 1000, 0])),
        [STATUS_OK, 512, 1000, 0]
    );
    // Une réponse qui n'est pas une description passe telle quelle : le
    // client la jugera.
    assert_eq!(
        relay.answer(&info, Some([STATUS_OK, 1 << 32, 2, 3])),
        [STATUS_OK, 1 << 32, 2, 3]
    );
}

/// Un pilote en mémoire : le serveur, un disque, les fenêtres des places.
struct Driver {
    server: Server,
    disk: Vec<u8>,
    windows: Vec<Vec<u8>>,
    /// Octets de la mémoire que le prochain « confier » apporte.
    offered: u64,
    /// Le disque refuse tout.
    broken: bool,
    writes: usize,
}

impl Driver {
    fn new(writable: bool) -> Self {
        let geometry = disk();
        let bytes = geometry.blocks() as usize * geometry.block_bytes() as usize;
        Self {
            server: Server::new(geometry, writable),
            disk: (0..bytes).map(|at| (at / 512 + at % 251) as u8).collect(),
            windows: vec![Vec::new(); CLIENTS],
            offered: 0,
            broken: false,
            writes: 0,
        }
    }

    fn serve(&mut self, call: &Call) -> Words {
        match self.server.decide(call) {
            Action::Reply(words) => words,
            Action::Attach { slot, caller } => {
                let reply = self.server.attached(slot, caller, self.offered);
                self.windows[slot] = if reply[0] == STATUS_OK {
                    vec![0xEE; self.offered as usize]
                } else {
                    Vec::new()
                };
                reply
            }
            Action::Read { slot, span } => {
                if self.broken {
                    return done(false);
                }
                let from = span.lba as usize * 512;
                let (at, len) = (span.offset as usize, span.bytes as usize);
                self.windows[slot][at..at + len].copy_from_slice(&self.disk[from..from + len]);
                done(true)
            }
            Action::Write { slot, span } => {
                if self.broken {
                    return done(false);
                }
                let to = span.lba as usize * 512;
                let (at, len) = (span.offset as usize, span.bytes as usize);
                self.disk[to..to + len].copy_from_slice(&self.windows[slot][at..at + len]);
                self.writes += 1;
                done(true)
            }
            Action::Flush => done(!self.broken),
            Action::Detach { slot } => {
                self.windows[slot] = Vec::new();
                done(true)
            }
        }
    }
}

/// Lien direct d'un client (étiquette 7) vers le pilote.
struct Direct<'a>(&'a mut Driver);

impl Link for Direct<'_> {
    type Error = ();

    fn call(&mut self, label: u32, words: Words, window: Option<u64>) -> Result<Words, ()> {
        let mut request = call(7, words, u8::from(window.is_some()));
        request.label = label;
        Ok(self.0.serve(&request))
    }
}

/// Lien d'un client vers le pilote à travers le relais (étiquette 3 chez
/// le pilote).
struct Through<'a> {
    relay: &'a mut ReadOnly,
    driver: &'a mut Driver,
    caller: u64,
    forwarded: usize,
}

impl Link for Through<'_> {
    type Error = ();

    fn call(&mut self, label: u32, words: Words, window: Option<u64>) -> Result<Words, ()> {
        let mut request = call(self.caller, words, u8::from(window.is_some()));
        request.label = label;
        Ok(match self.relay.decide(&request) {
            Relayed::Reply(words) => words,
            Relayed::Forward => {
                self.forwarded += 1;
                let mut onward = request;
                onward.caller = 3;
                let reply = self.driver.serve(&onward);
                self.relay.answer(&request, Some(reply))
            }
        })
    }
}

#[test]
fn a_client_reads_and_writes_through_its_window() {
    let mut driver = Driver::new(true);
    driver.offered = 8192;
    let mut link = Direct(&mut driver);
    let mut client = Client::open(&mut link).unwrap();
    assert_eq!(client.geometry(), disk());
    assert!(client.writable());
    assert_eq!(client.window(), 0);
    // Sans fenêtre, rien n'est envoyé.
    assert_eq!(
        client.read(&mut link, 0, 1, 0),
        Err(Error::Invalid(STATUS_NO_WINDOW))
    );
    // Et c'est ce qui est dit d'abord, même pour des blocs hors du disque.
    assert_eq!(
        client.read(&mut link, 999, 2, 0),
        Err(Error::Invalid(STATUS_NO_WINDOW))
    );
    client.attach(&mut link, 42, 8192).unwrap();
    assert_eq!(client.window(), 8192);
    let span = client.read(&mut link, 10, 4, 1024).unwrap();
    assert_eq!((span.offset, span.bytes), (1024, 2048));
    assert_eq!(link.0.windows[0][1024..3072], link.0.disk[5120..7168]);
    assert_eq!(link.0.windows[0][0], 0xEE);
    // Écrire ce qui vient d'être lu, ailleurs.
    client.write(&mut link, 500, 4, 1024).unwrap();
    assert_eq!(
        link.0.disk[500 * 512..504 * 512],
        link.0.windows[0][1024..3072]
    );
    client.flush(&mut link).unwrap();
    // Refus locaux : mêmes états que le pilote, sans appel.
    assert_eq!(
        client.read(&mut link, 999, 2, 0),
        Err(Error::Invalid(STATUS_OUT_OF_RANGE))
    );
    assert_eq!(
        client.read(&mut link, 0, 17, 0),
        Err(Error::Invalid(STATUS_NO_WINDOW))
    );
    // Le disque refuse.
    link.0.broken = true;
    assert_eq!(
        client.read(&mut link, 0, 1, 0),
        Err(Error::Refused(STATUS_DEVICE))
    );
    assert_eq!(
        client.write(&mut link, 0, 1, 0),
        Err(Error::Refused(STATUS_DEVICE))
    );
    assert_eq!(client.flush(&mut link), Err(Error::Refused(STATUS_DEVICE)));
    link.0.broken = false;
    client.detach(&mut link).unwrap();
    assert_eq!(client.window(), 0);
    assert!(link.0.windows[0].is_empty());
    assert_eq!(
        client.detach(&mut link),
        Err(Error::Refused(STATUS_NO_WINDOW))
    );
}

#[test]
fn a_client_refuses_a_window_it_cannot_offer_or_that_the_driver_miscounts() {
    let mut driver = Driver::new(true);
    let mut link = Direct(&mut driver);
    let mut client = Client::open(&mut link).unwrap();
    for bytes in [0, 100, 4097, WINDOW_MAX + 4096] {
        assert_eq!(
            client.attach(&mut link, 42, bytes),
            Err(Error::Invalid(STATUS_BAD_REQUEST))
        );
    }
    // Le pilote reçoit une mémoire d'une autre taille que celle annoncée.
    link.0.offered = 4096;
    assert_eq!(client.attach(&mut link, 42, 8192), Err(Error::Malformed));
    assert_eq!(client.window(), 0);
    link.0.offered = 100;
    assert_eq!(
        client.attach(&mut link, 42, 8192),
        Err(Error::Refused(STATUS_BAD_REQUEST))
    );
}

#[test]
fn through_the_relay_a_client_reads_and_nothing_is_ever_written() {
    let mut driver = Driver::new(true);
    driver.offered = 8192;
    let before = driver.disk.clone();
    let mut relay = ReadOnly::new();
    let mut link = Through {
        relay: &mut relay,
        driver: &mut driver,
        caller: 7,
        forwarded: 0,
    };
    let mut client = Client::open(&mut link).unwrap();
    assert_eq!(client.geometry(), disk());
    assert!(!client.writable());
    client.attach(&mut link, 42, 8192).unwrap();
    client.read(&mut link, 20, 2, 0).unwrap();
    assert_eq!(
        link.driver.windows[0][..1024],
        link.driver.disk[20 * 512..22 * 512]
    );
    // Le client honnête refuse d'écrire sans rien envoyer.
    let forwarded = link.forwarded;
    assert_eq!(
        client.write(&mut link, 0, 1, 0),
        Err(Error::Invalid(STATUS_READ_ONLY))
    );
    assert_eq!(
        client.flush(&mut link),
        Err(Error::Invalid(STATUS_READ_ONLY))
    );
    // Le client malhonnête envoie quand même : le relais ne transmet pas.
    for words in [
        [OP_WRITE, 0, 1, 0],
        [OP_FLUSH, 0, 0, 0],
        [OP_WRITE, 20, 2, 0],
    ] {
        assert_eq!(link.call(LABEL, words, None), Ok(status(STATUS_READ_ONLY)));
    }
    assert_eq!(link.forwarded, forwarded);
    client.detach(&mut link).unwrap();
    assert_eq!(link.driver.writes, 0);
    assert_eq!(link.driver.disk, before);
}

/// Lien qui répond toujours ces mots.
struct Fixed(Words);

impl Link for Fixed {
    type Error = ();

    fn call(&mut self, _: u32, _: Words, _: Option<u64>) -> Result<Words, ()> {
        Ok(self.0)
    }
}

/// Lien dont l'appel au noyau échoue.
struct Dead;

impl Link for Dead {
    type Error = u8;

    fn call(&mut self, _: u32, _: Words, _: Option<u64>) -> Result<Words, u8> {
        Err(9)
    }
}

#[test]
fn a_client_keeps_nothing_of_an_answer_that_is_not_of_the_protocol() {
    assert_eq!(Client::open(&mut Dead).err(), Some(Error::Link(9)));
    for (reply, expected) in [
        ([STATUS_OK, 512, 0, 0], Error::Malformed),
        ([STATUS_OK, 513, 10, 0], Error::Malformed),
        ([STATUS_OK, 512, 10, 1], Error::Malformed),
        ([STATUS_OK, 512 | 2 << 32, 10, 0], Error::Malformed),
        ([STATUS_OK, 4096, u64::MAX, 0], Error::Malformed),
        ([STATUS_BUSY, 0, 0, 0], Error::Refused(STATUS_BUSY)),
        ([STATUS_BUSY, 1, 0, 0], Error::Malformed),
        ([0x100, 0, 0, 0], Error::Malformed),
    ] {
        assert_eq!(
            Client::open(&mut Fixed(reply)).err(),
            Some(expected),
            "{reply:?}"
        );
    }
    let mut client =
        Client::open(&mut Fixed([STATUS_OK, 512 | FLAG_WRITABLE << 32, 100, 0])).unwrap();
    client
        .attach(&mut Fixed([STATUS_OK, 4096, 0, 0]), 1, 4096)
        .unwrap();
    for reply in [
        [STATUS_OK, 1, 0, 0],
        [STATUS_OK, 0, 0, 9],
        [0x1000, 0, 0, 0],
    ] {
        assert_eq!(
            client.read(&mut Fixed(reply), 0, 1, 0),
            Err(Error::Malformed)
        );
        assert_eq!(
            client.write(&mut Fixed(reply), 0, 1, 0),
            Err(Error::Malformed)
        );
        assert_eq!(client.flush(&mut Fixed(reply)), Err(Error::Malformed));
    }
    assert_eq!(client.read(&mut Dead, 0, 1, 0), Err(Error::Link(9)));
    assert_eq!(
        client.attach(&mut Fixed([STATUS_OK, 4096, 1, 0]), 1, 4096),
        Err(Error::Malformed)
    );
    assert_eq!(client.window(), 0);
    assert_eq!(
        client.detach(&mut Fixed([STATUS_OK, 0, 1, 0])),
        Err(Error::Malformed)
    );
}

#[test]
fn any_call_leads_to_a_transfer_inside_the_disk_and_the_window() {
    campaign("wire-blocs", |rng| {
        let geometry = Geometry::new(512 << rng.below(4), rng.below(5000) + 1).unwrap();
        let writable = rng.chance(1, 2);
        let mut server = Server::new(geometry, writable);
        let mut relay = ReadOnly::new();
        let mut windows = [0u64; CLIENTS];
        for _ in 0..40 {
            let small = |rng: &mut quartz_essai::XorShift| match rng.below(4) {
                0 => rng.next_u64(),
                1 => rng.below(6000),
                _ => rng.below(64) * 512,
            };
            let words = [
                if rng.chance(9, 10) {
                    rng.below(8)
                } else {
                    rng.next_u64()
                },
                if rng.chance(1, 2) { 0 } else { small(rng) },
                if rng.chance(1, 4) { 0 } else { small(rng) },
                if rng.chance(1, 2) { 0 } else { small(rng) },
            ];
            let mut request = call(rng.below(6), words, rng.below(3) as u8);
            if rng.chance(1, 50) {
                request.label ^= 1 << rng.below(32);
            }
            if rng.chance(1, 50) {
                request.bytes = 1;
            }
            // Le relais ne transmet jamais ce qui écrit.
            if relay.decide(&request) == Relayed::Forward {
                assert!(!matches!(request.words[0], OP_WRITE | OP_FLUSH));
                assert_eq!(request.label, LABEL);
                let reply = rng
                    .chance(4, 5)
                    .then(|| [rng.below(3), rng.next_u64(), 0, 0]);
                relay.answer(&request, reply);
            }
            match server.decide(&request) {
                Action::Attach { slot, caller } => {
                    assert_eq!(caller, request.caller);
                    let bytes = if rng.chance(3, 4) {
                        (rng.below(256) + 1) * 4096
                    } else {
                        rng.next_u64()
                    };
                    let reply = server.attached(slot, caller, bytes);
                    windows[slot] = if reply[0] == STATUS_OK { bytes } else { 0 };
                }
                Action::Read { slot, span } | Action::Write { slot, span } => {
                    assert_eq!(request.label, LABEL);
                    assert!(span.blocks >= 1);
                    assert!(span.lba + u64::from(span.blocks) <= geometry.blocks());
                    assert_eq!(
                        u64::from(span.bytes),
                        u64::from(span.blocks) * u64::from(geometry.block_bytes())
                    );
                    assert!(windows[slot] != 0);
                    assert!(u64::from(span.offset) + u64::from(span.bytes) <= windows[slot]);
                }
                Action::Detach { slot } => windows[slot] = 0,
                Action::Flush => assert!(writable),
                Action::Reply(_) => {}
            }
            if !writable {
                assert!(!matches!(
                    server.decide(&call(request.caller, [OP_WRITE, 0, 1, 0], 0)),
                    Action::Write { .. } | Action::Flush
                ));
            }
        }
    });
}
