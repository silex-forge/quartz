//! Protocole de la carte graphique : un seul détenteur, image périmée
//! quand la définition change, zones portées trois par message, client qui
//! ne croit rien de ce que le pilote annonce.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use std::collections::VecDeque;

use quartz_essai::campaign;
use quartz_fb::RawRect;
use quartz_wire::gpu::{
    Action, CAP_CURSOR, CAP_SCANOUT, Error, Granted, LABEL, Link, OP_ACQUIRE, OP_CURSOR_HIDE,
    OP_CURSOR_IMAGE, OP_CURSOR_MOVE, OP_CURSOR_SET, OP_DAMAGE, OP_HELLO, OP_PRESENT, OP_SHOW_BLOB,
    Presented, Rects, STATUS_BAD_REQUEST, STATUS_BUSY, STATUS_DEVICE, STATUS_LOST, STATUS_NOT_HELD,
    STATUS_OK, STATUS_STALE, Server, acquire, cursor_hide, cursor_image, cursor_move, cursor_set,
    hello, pack_rect, present, show_blob, unpack_rect,
};
use quartz_wire::{Call, Words};

const BUREAU: u64 = 4;
const INTRUS: u64 = 9;
const CAPS: u64 = CAP_SCANOUT | CAP_CURSOR;
const SIZE: u64 = 1360 | 768 << 32;

fn call(caller: u64, words: Words) -> Call {
    Call {
        caller,
        label: LABEL,
        bytes: 0,
        handles: 0,
        words,
    }
}

fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> RawRect {
    RawRect { x0, y0, x1, y1 }
}

fn held() -> Server {
    let mut server = Server::new(Some((1360, 768)), CAPS);
    assert!(matches!(
        server.decide(&call(BUREAU, [OP_ACQUIRE, 0, 0, 0])),
        Action::GrantScanout(_)
    ));
    server
}

// --- Le pilote ----------------------------------------------------------------

#[test]
fn hello_says_what_the_card_offers() {
    let mut server = Server::new(Some((1360, 768)), CAPS);
    assert_eq!(
        server.decide(&call(INTRUS, [OP_HELLO, 0, 0, 0])),
        Action::Reply([STATUS_OK, SIZE, CAPS, 1])
    );
    let mut none = Server::new(None, CAPS);
    assert_eq!(
        none.decide(&call(BUREAU, [OP_HELLO, 0, 0, 0])),
        Action::Reply([STATUS_OK, 0, 0, 1])
    );
    assert_eq!(
        none.decide(&call(BUREAU, [OP_ACQUIRE, 0, 0, 0])),
        Action::Reply([STATUS_DEVICE, 0, 0, 0])
    );
}

#[test]
fn the_first_caller_holds_the_image_and_nobody_else() {
    let mut server = Server::new(Some((1360, 768)), CAPS);
    let grant = Action::GrantScanout([STATUS_OK, SIZE, 5440, 1]);
    assert_eq!(server.decide(&call(BUREAU, [OP_ACQUIRE, 0, 0, 0])), grant);
    assert_eq!(server.holder(), Some(BUREAU));
    assert_eq!(
        server.decide(&call(INTRUS, [OP_ACQUIRE, 0, 0, 0])),
        Action::Reply([STATUS_BUSY, 0, 0, 0])
    );
    // Le détenteur relancé la reprend.
    assert_eq!(server.decide(&call(BUREAU, [OP_ACQUIRE, 0, 0, 0])), grant);
    // Un autre ne présente pas, ne touche pas le curseur.
    for op in [OP_DAMAGE, OP_PRESENT, OP_CURSOR_IMAGE, OP_CURSOR_HIDE] {
        assert_eq!(
            server.decide(&call(INTRUS, [op, 0, 0, 0])),
            Action::Reply([STATUS_NOT_HELD, 0, 0, 0])
        );
    }
    server.forget();
    assert_eq!(server.holder(), None);
    assert!(matches!(
        server.decide(&call(INTRUS, [OP_ACQUIRE, 0, 0, 0])),
        Action::GrantScanout(_)
    ));
}

#[test]
fn a_restarted_driver_starts_another_generation() {
    let server = Server::new(Some((1360, 768)), CAPS).starting_at(123_456);
    assert_eq!(server.generation(), 123_456);
}

/// Un écran perdu se dit à toute demande, « bonjour » compris : le compositeur
/// ne doit pas le prendre pour une carte absente et se croire visible.
#[test]
fn a_lost_screen_is_said_to_every_request() {
    let mut server = held();
    server.set_lost(true);
    for op in 1..=9 {
        let refused = Action::Reply([STATUS_LOST, 0, 0, 0]);
        assert_eq!(server.decide(&call(BUREAU, [op, 0, 0, 0])), refused, "{op}");
    }
    server.set_lost(false);
    let hello = server.decide(&call(BUREAU, [OP_HELLO, 0, 0, 0]));
    assert!(matches!(hello, Action::Reply([STATUS_OK, ..])));
}

#[test]
fn a_restarted_driver_knows_nobody() {
    let mut fresh = Server::new(Some((1360, 768)), CAPS);
    assert_eq!(
        fresh.decide(&call(
            BUREAU,
            [OP_PRESENT, pack_rect(rect(0, 0, 1, 1)), 0, 0]
        )),
        Action::Reply([STATUS_NOT_HELD, 0, 0, 0])
    );
}

#[test]
fn zones_come_three_by_three() {
    let mut server = held();
    let a = pack_rect(rect(100, 50, 164, 82));
    let b = pack_rect(rect(0, 0, 1360, 1));
    assert_eq!(
        server.decide(&call(BUREAU, [OP_DAMAGE, a, 0, b])),
        Action::Damage([
            Some(rect(100, 50, 164, 82)),
            None,
            Some(rect(0, 0, 1360, 1))
        ])
    );
    assert_eq!(
        server.decide(&call(BUREAU, [OP_PRESENT, 0, 0, 0])),
        Action::Present([None, None, None])
    );
    // Un rectangle vide ou inversé sur le fil : la demande est fausse.
    let inverted = 10 | 10 << 16 | 5 << 32 | 20 << 48;
    assert_eq!(
        server.decide(&call(BUREAU, [OP_PRESENT, inverted, 0, 0])),
        Action::Reply([STATUS_BAD_REQUEST, 0, 0, 0])
    );
    assert_eq!(Server::presented(2, 2048), [STATUS_OK, 2, 2048, 0]);
}

#[test]
fn a_new_mode_makes_the_held_image_stale() {
    let mut server = held();
    server.set_mode(Some((2560, 1600)));
    assert_eq!(server.generation(), 2);
    assert_eq!(
        server.decide(&call(
            BUREAU,
            [OP_PRESENT, pack_rect(rect(0, 0, 1, 1)), 0, 0]
        )),
        Action::Reply([STATUS_STALE, 0, 0, 0])
    );
    assert_eq!(
        server.decide(&call(BUREAU, [OP_ACQUIRE, 0, 0, 0])),
        Action::GrantScanout([STATUS_OK, 2560 | 1600 << 32, 10240, 2])
    );
    assert!(matches!(
        server.decide(&call(
            BUREAU,
            [OP_PRESENT, pack_rect(rect(0, 0, 1, 1)), 0, 0]
        )),
        Action::Present(_)
    ));
    server.set_mode(None);
    assert_eq!(
        server.decide(&call(BUREAU, [OP_PRESENT, 0, 0, 0])),
        Action::Reply([STATUS_DEVICE, 0, 0, 0])
    );
}

#[test]
fn the_cursor_is_bounded() {
    let mut server = held();
    assert_eq!(
        server.decide(&call(BUREAU, [OP_CURSOR_IMAGE, 0, 0, 0])),
        Action::GrantCursor([STATUS_OK, 64 | 64 << 32, 256, 0])
    );
    assert_eq!(
        server.decide(&call(BUREAU, [OP_CURSOR_SET, 3 | 63 << 32, 0, 0])),
        Action::CursorSet {
            hot_x: 3,
            hot_y: 63
        }
    );
    for hot in [64_u64, 64 << 32, u64::MAX] {
        assert_eq!(
            server.decide(&call(BUREAU, [OP_CURSOR_SET, hot, 0, 0])),
            Action::Reply([STATUS_BAD_REQUEST, 0, 0, 0])
        );
    }
    assert_eq!(
        server.decide(&call(
            BUREAU,
            [OP_CURSOR_MOVE, u64::from((-5_i32) as u32) | 7 << 32, 0, 0]
        )),
        Action::CursorMove { x: -5, y: 7 }
    );
    assert_eq!(
        server.decide(&call(BUREAU, [OP_CURSOR_HIDE, 0, 0, 0])),
        Action::CursorHide
    );
    // Sans curseur matériel, rien de tout cela.
    let mut plain = Server::new(Some((1360, 768)), CAP_SCANOUT);
    plain.decide(&call(BUREAU, [OP_ACQUIRE, 0, 0, 0]));
    for op in [OP_CURSOR_IMAGE, OP_CURSOR_HIDE] {
        assert_eq!(
            plain.decide(&call(BUREAU, [op, 0, 0, 0])),
            Action::Reply([STATUS_BAD_REQUEST, 0, 0, 0])
        );
    }
}

#[test]
fn only_exact_requests_are_served() {
    let mut server = held();
    let bad = Action::Reply([STATUS_BAD_REQUEST, 0, 0, 0]);
    let mut wrong_label = call(BUREAU, [OP_HELLO, 0, 0, 0]);
    wrong_label.label = 0x5153_0001;
    assert_eq!(server.decide(&wrong_label), bad);
    let mut with_handle = call(BUREAU, [OP_HELLO, 0, 0, 0]);
    with_handle.handles = 1;
    assert_eq!(server.decide(&with_handle), bad);
    let mut with_bytes = call(BUREAU, [OP_HELLO, 0, 0, 0]);
    with_bytes.bytes = 1;
    assert_eq!(server.decide(&with_bytes), bad);
    for words in [
        [OP_HELLO, 1, 0, 0],
        [OP_ACQUIRE, 0, 0, 1],
        [OP_CURSOR_IMAGE, 1, 0, 0],
        [OP_CURSOR_MOVE, 0, 1, 0],
        [0, 0, 0, 0],
        [99, 0, 0, 0],
    ] {
        assert_eq!(server.decide(&call(BUREAU, words)), bad, "{words:?}");
    }
}

#[test]
fn rectangles_survive_the_wire_once_clamped() {
    assert_eq!(
        unpack_rect(pack_rect(rect(1, 2, 3, 4))),
        Some(rect(1, 2, 3, 4))
    );
    assert_eq!(
        unpack_rect(pack_rect(rect(-50, -1, 99_999, 20_000))),
        Some(rect(0, 0, 16_384, 16_384))
    );
    assert_eq!(pack_rect(rect(5, 5, 5, 9)), 0);
    assert_eq!(pack_rect(rect(5, 9, 6, 2)), 0);
    assert_eq!(unpack_rect(0), None);
}

// --- Le client ----------------------------------------------------------------

/// Le client parle à un vrai `Server`, qui confie des mémoires de
/// `scanout` et `cursor` octets.
struct Direct {
    server: Server,
    caller: u64,
    scanout: u64,
    cursor: u64,
    sent: Vec<Words>,
    discarded: Vec<u64>,
    /// Blobs montrés.
    shown: Vec<(u32, Rects)>,
    /// Réponses imposées à la place du serveur.
    forced: VecDeque<(Words, Option<Granted>)>,
}

impl Direct {
    fn new(server: Server) -> Self {
        Self {
            server,
            caller: BUREAU,
            scanout: 1360 * 768 * 4,
            cursor: 64 * 64 * 4,
            sent: Vec::new(),
            discarded: Vec::new(),
            shown: Vec::new(),
            forced: VecDeque::new(),
        }
    }
}

impl Link for Direct {
    type Error = ();

    fn call_for_handle(
        &mut self,
        label: u32,
        words: Words,
    ) -> Result<(Words, Option<Granted>), ()> {
        self.sent.push(words);
        if let Some(forced) = self.forced.pop_front() {
            return Ok(forced);
        }
        let request = Call {
            label,
            ..call(self.caller, words)
        };
        let grant = |bytes| Some(Granted { handle: 77, bytes });
        Ok(match self.server.decide(&request) {
            Action::Reply(words) => (words, None),
            Action::GrantScanout(words) => (words, grant(self.scanout)),
            Action::GrantCursor(words) => (words, grant(self.cursor)),
            Action::Damage(_) => (Server::ok(), None),
            Action::Present(rects) => {
                let count = rects.iter().flatten().count() as u64;
                (Server::presented(count, 10 * count), None)
            }
            Action::ShowBlob { resource, rects } => {
                self.shown.push((resource, rects));
                (Server::presented(1, 10), None)
            }
            Action::CursorSet { .. } | Action::CursorMove { .. } | Action::CursorHide => {
                (Server::ok(), None)
            }
        })
    }

    fn discard(&mut self, handle: u64) {
        self.discarded.push(handle);
    }
}

#[test]
fn the_client_takes_the_image_and_presents() {
    let mut link = Direct::new(Server::new(Some((1360, 768)), CAPS));
    let offer = hello(&mut link).unwrap();
    assert_eq!(
        (offer.width, offer.height, offer.caps, offer.generation),
        (1360, 768, CAPS, 1)
    );
    let scanout = acquire(&mut link).unwrap();
    assert_eq!(
        (
            scanout.width,
            scanout.height,
            scanout.stride,
            scanout.handle
        ),
        (1360, 768, 5440, 77)
    );
    // Sept zones : deux messages de zones, un de présentation.
    let zones: Vec<_> = (0..7).map(|i| rect(i, i, i + 10, i + 10)).collect();
    link.sent.clear();
    let done = present(&mut link, &zones).unwrap();
    assert_eq!(
        done,
        Presented {
            rects: 1,
            pixels: 10
        }
    );
    assert_eq!(link.sent.len(), 3);
    assert_eq!(link.sent[0][0], OP_DAMAGE);
    assert_eq!(link.sent[1][0], OP_DAMAGE);
    assert_eq!(link.sent[2][0], OP_PRESENT);
    assert_eq!(unpack_rect(link.sent[2][1]), Some(rect(6, 6, 16, 16)));
    // Rien à présenter : rien d'envoyé.
    link.sent.clear();
    assert_eq!(present(&mut link, &[rect(3, 3, 3, 3)]).unwrap().rects, 0);
    assert!(link.sent.is_empty());
    let image = cursor_image(&mut link).unwrap();
    assert_eq!(image.bytes, 16_384);
    cursor_set(&mut link, 1, 2).unwrap();
    cursor_move(&mut link, -3, 900).unwrap();
    cursor_hide(&mut link).unwrap();
    assert!(link.discarded.is_empty());
}

#[test]
fn the_client_sees_a_stale_image() {
    let mut link = Direct::new(Server::new(Some((1360, 768)), CAPS));
    acquire(&mut link).unwrap();
    link.server.set_mode(Some((2560, 1600)));
    assert_eq!(
        present(&mut link, &[rect(0, 0, 4, 4)]),
        Err(Error::Refused(STATUS_STALE))
    );
    // La nouvelle image est plus grande : une mémoire de l'ancienne taille
    // est refusée, et rendue.
    assert_eq!(acquire(&mut link), Err(Error::Malformed));
    assert_eq!(link.discarded, vec![77]);
    link.scanout = 2560 * 1600 * 4;
    let scanout = acquire(&mut link).unwrap();
    assert_eq!((scanout.width, scanout.generation), (2560, 2));
}

#[test]
fn the_client_believes_nothing() {
    let sound = Granted {
        handle: 5,
        bytes: 1360 * 768 * 4,
    };
    let lies: [(Words, Option<Granted>); 7] = [
        ([STATUS_OK, SIZE, 5440, 1], None),
        ([STATUS_OK, SIZE, 5441, 1], Some(sound)),
        ([STATUS_OK, SIZE, 5440 | 1 << 32, 1], Some(sound)),
        ([STATUS_OK, 0, 0, 1], Some(sound)),
        ([STATUS_OK, 16_385 | 1 << 32, 16_385 * 4, 1], Some(sound)),
        ([STATUS_BUSY, 1, 0, 0], Some(sound)),
        (
            [STATUS_OK, SIZE, 5440, 1],
            Some(Granted {
                handle: 5,
                bytes: 1360 * 768 * 4 - 1,
            }),
        ),
    ];
    for (words, granted) in lies {
        let mut link = Direct::new(Server::new(None, 0));
        link.forced.push_back((words, granted));
        assert!(acquire(&mut link).is_err(), "{words:?}");
        assert_eq!(
            link.discarded.len(),
            usize::from(granted.is_some()),
            "{words:?}"
        );
    }
    // Une poignée jointe à une réponse qui n'en porte pas : rendue.
    let mut link = Direct::new(Server::new(None, 0));
    link.forced.push_back(([STATUS_OK, 0, 0, 0], Some(sound)));
    assert_eq!(cursor_hide(&mut link), Err(Error::Malformed));
    assert_eq!(link.discarded, vec![5]);
    // Une présentation qui ment sur son dernier mot.
    let mut link = Direct::new(Server::new(None, 0));
    link.forced.push_back(([STATUS_OK, 1, 1, 1], None));
    assert_eq!(
        present(&mut link, &[rect(0, 0, 1, 1)]),
        Err(Error::Malformed)
    );
    // Des capacités inconnues, une définition sans capacité.
    for words in [
        [STATUS_OK, SIZE, 4, 1],
        [STATUS_OK, SIZE, 0, 1],
        [STATUS_OK, 0, 1, 1],
    ] {
        let mut link = Direct::new(Server::new(None, 0));
        link.forced.push_back((words, None));
        assert_eq!(hello(&mut link), Err(Error::Malformed), "{words:?}");
    }
    // Un refus est un refus.
    let mut link = Direct::new(Server::new(None, 0));
    assert_eq!(acquire(&mut link), Err(Error::Refused(STATUS_DEVICE)));
}

#[test]
fn fuzz_one_holder_and_fresh_images_only() {
    campaign("wire-gpu-serveur", |rng| {
        let mut server = Server::new(rng.chance(9, 10).then_some((1360, 768)), CAPS);
        let mut holder = None;
        let mut held = None;
        for _ in 0..rng.below(40) {
            if rng.chance(1, 10) {
                server.set_mode(rng.chance(4, 5).then_some((2560, 1600)));
            }
            let op = rng.below(11);
            let word = |rng: &mut quartz_essai::XorShift| {
                if rng.chance(1, 2) { 0 } else { rng.next_u64() }
            };
            let request = Call {
                caller: rng.below(3),
                label: if rng.chance(9, 10) {
                    LABEL
                } else {
                    rng.next_u32()
                },
                bytes: u16::from(rng.chance(1, 10)),
                handles: u8::from(rng.chance(1, 10)),
                words: [op, word(rng), word(rng), word(rng)],
            };
            match server.decide(&request) {
                Action::GrantScanout(words) => {
                    assert_eq!(*holder.get_or_insert(request.caller), request.caller);
                    assert_eq!(words[3], server.generation());
                    held = Some(server.generation());
                }
                Action::Reply(words) => {
                    if words[0] != STATUS_OK {
                        assert_eq!(words[1..], [0, 0, 0]);
                    } else {
                        assert_eq!(request.words[0], OP_HELLO);
                    }
                }
                Action::Damage(rects) | Action::Present(rects) => {
                    assert_eq!(Some(request.caller), holder);
                    assert_eq!(held, Some(server.generation()));
                    for zone in rects.iter().flatten() {
                        assert!(zone.x0 < zone.x1 && zone.y0 < zone.y1);
                        assert!(zone.x1 <= 65_535 && zone.y1 <= 65_535);
                    }
                }
                Action::ShowBlob { rects, .. } => {
                    assert_eq!(Some(request.caller), holder);
                    assert_eq!(held, Some(server.generation()));
                    for zone in rects.iter().flatten() {
                        assert!(zone.x0 < zone.x1 && zone.y0 < zone.y1);
                    }
                }
                Action::GrantCursor(_) | Action::CursorMove { .. } | Action::CursorHide => {
                    assert_eq!(Some(request.caller), holder);
                    assert_eq!(held, Some(server.generation()));
                }
                Action::CursorSet { hot_x, hot_y } => {
                    assert_eq!(Some(request.caller), holder);
                    assert!(hot_x < 64 && hot_y < 64);
                }
            }
            assert_eq!(server.holder(), holder);
        }
    });
}

#[test]
fn fuzz_the_client_never_keeps_a_handle_it_refuses() {
    campaign("wire-gpu-client", |rng| {
        let mut words = [0_u64; 4];
        for word in &mut words {
            *word = match rng.below(4) {
                0 => 0,
                1 => SIZE,
                2 => 5440,
                _ => rng.next_u64(),
            };
        }
        let granted = rng.chance(1, 2).then(|| Granted {
            handle: 5,
            bytes: if rng.chance(1, 2) {
                1360 * 768 * 4
            } else {
                rng.below(1 << 24)
            },
        });
        let mut link = Direct::new(Server::new(None, 0));
        link.forced.push_back((words, granted));
        match acquire(&mut link) {
            Ok(scanout) => {
                assert!(link.discarded.is_empty());
                assert_eq!(u64::from(scanout.stride), u64::from(scanout.width) * 4);
                assert!(scanout.bytes >= u64::from(scanout.stride) * u64::from(scanout.height));
            }
            Err(_) => assert_eq!(link.discarded.len(), usize::from(granted.is_some())),
        }
    });
}

#[test]
fn only_the_holder_of_a_fresh_image_shows_a_blob() {
    let show = [OP_SHOW_BLOB, 0x101, pack_rect(rect(1, 2, 3, 4)), 0];
    let mut server = Server::new(Some((1360, 768)), CAPS);
    let refuse = |code| Action::Reply([code, 0, 0, 0]);
    assert_eq!(server.decide(&call(BUREAU, show)), refuse(STATUS_NOT_HELD));
    let mut server = held();
    assert_eq!(server.decide(&call(INTRUS, show)), refuse(STATUS_NOT_HELD));
    assert_eq!(
        server.decide(&call(BUREAU, show)),
        Action::ShowBlob {
            resource: 0x101,
            rects: [Some(rect(1, 2, 3, 4)), None, None],
        }
    );
    // Pas de ressource, une ressource de plus de 32 bits, une zone à
    // l'envers.
    for words in [
        [OP_SHOW_BLOB, 0, 0, 0],
        [OP_SHOW_BLOB, 1 << 32, 0, 0],
        [OP_SHOW_BLOB, 0x101, 0x0001_0001_0002_0002, 0],
    ] {
        assert_eq!(
            server.decide(&call(BUREAU, words)),
            refuse(STATUS_BAD_REQUEST)
        );
    }
    server.set_mode(Some((800, 600)));
    assert_eq!(server.decide(&call(BUREAU, show)), refuse(STATUS_STALE));
}

#[test]
fn the_client_shows_a_blob_with_every_zone_covered() {
    let mut link = Direct::new(held());
    // Deux zones par message : au-delà, leur rectangle englobant.
    let zones = [rect(0, 0, 4, 4), rect(8, 8, 9, 9), rect(20, 2, 30, 3)];
    show_blob(&mut link, 0x101, &zones[..2]).unwrap();
    assert_eq!(
        link.shown.pop(),
        Some((0x101, [Some(zones[0]), Some(zones[1]), None]))
    );
    show_blob(&mut link, 0x102, &zones).unwrap();
    assert_eq!(
        link.shown.pop(),
        Some((0x102, [Some(zones[0]), Some(rect(8, 2, 30, 9)), None]))
    );
    // Dans un autre ordre, le même.
    show_blob(&mut link, 0x102, &[zones[0], zones[2], zones[1]]).unwrap();
    assert_eq!(
        link.shown.pop(),
        Some((0x102, [Some(zones[0]), Some(rect(8, 2, 30, 9)), None]))
    );
    let mut link = Direct::new(Server::new(None, 0));
    assert_eq!(
        show_blob(&mut link, 0x101, &zones),
        Err(Error::Refused(STATUS_DEVICE))
    );
}

/// Des zones dites, toutes vides : rien n'a changé, et rien n'est envoyé.
/// Aucune zone dite reste « partout ».
#[test]
fn only_empty_zones_are_not_a_whole_copy() {
    let mut link = Direct::new(held());
    for empty in [
        vec![rect(5, 5, 5, 9)],
        vec![rect(5, 5, 5, 9), rect(9, 9, 3, 3)],
    ] {
        let shown = show_blob(&mut link, 0x101, &empty).unwrap();
        assert_eq!((shown.rects, shown.pixels), (0, 0));
        assert!(link.shown.is_empty(), "copie de tout l'écran demandée");
    }
    show_blob(&mut link, 0x101, &[]).unwrap();
    assert_eq!(link.shown.pop(), Some((0x101, [None, None, None])));
}
