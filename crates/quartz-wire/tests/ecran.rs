//! Protocole de l'écran : le pilote ne confie le tampon qu'à un seul
//! appelant, le client ne croit rien de ce que le pilote annonce.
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

use quartz_essai::{XorShift, campaign};
use quartz_fb::{Format, GeometryError};
use quartz_wire::screen::{
    Error, Granted, LABEL, Link, Mode, OP_ACQUIRE, Offer, STATUS_BAD_REQUEST, STATUS_BUSY,
    STATUS_NO_SCREEN, STATUS_OK, Served, acquire,
};
use quartz_wire::{Call, Words};

const BUREAU: u64 = 4;
const INTRUS: u64 = 9;

const MODE: Mode = Mode {
    width: 1280,
    height: 800,
    stride: 5120,
    bgr: true,
};
/// Mots d'une réponse qui confie `MODE`.
const GRANT: Words = [STATUS_OK, 1280 | 800 << 32, 5120 | 1 << 32, 0];

fn call(caller: u64, words: Words) -> Call {
    Call {
        caller,
        label: LABEL,
        bytes: 0,
        handles: 0,
        words,
    }
}

fn ask(offer: &mut Offer, caller: u64) -> Served {
    offer.serve(&call(caller, [OP_ACQUIRE, 0, 0, 0]))
}

#[test]
fn a_driver_without_screen_says_so() {
    let mut offer = Offer::new(None);
    assert_eq!(
        ask(&mut offer, BUREAU),
        Served::Reply([STATUS_NO_SCREEN, 0, 0, 0])
    );
    assert_eq!(offer.holder(), None);
}

#[test]
fn the_first_caller_gets_the_buffer_and_its_mode() {
    let mut offer = Offer::new(Some(MODE));
    assert_eq!(ask(&mut offer, BUREAU), Served::Grant(GRANT));
    assert_eq!(offer.holder(), Some(BUREAU));
}

#[test]
fn nobody_else_gets_it_afterwards() {
    let mut offer = Offer::new(Some(MODE));
    ask(&mut offer, BUREAU);
    assert_eq!(
        ask(&mut offer, INTRUS),
        Served::Reply([STATUS_BUSY, 0, 0, 0])
    );
    assert_eq!(offer.holder(), Some(BUREAU));
}

#[test]
fn the_holder_restarted_gets_it_again() {
    let mut offer = Offer::new(Some(MODE));
    ask(&mut offer, BUREAU);
    assert_eq!(ask(&mut offer, BUREAU), Served::Grant(GRANT));
}

#[test]
fn a_request_that_is_not_exactly_the_one_is_refused_and_holds_nothing() {
    let bad = Served::Reply([STATUS_BAD_REQUEST, 0, 0, 0]);
    let mut offer = Offer::new(Some(MODE));
    let refused = [
        Call {
            label: LABEL ^ 1,
            ..call(BUREAU, [OP_ACQUIRE, 0, 0, 0])
        },
        Call {
            bytes: 1,
            ..call(BUREAU, [OP_ACQUIRE, 0, 0, 0])
        },
        Call {
            handles: 1,
            ..call(BUREAU, [OP_ACQUIRE, 0, 0, 0])
        },
        call(BUREAU, [0, 0, 0, 0]),
        call(BUREAU, [2, 0, 0, 0]),
        call(BUREAU, [OP_ACQUIRE, 1, 0, 0]),
        call(BUREAU, [OP_ACQUIRE, 0, 1, 0]),
        call(BUREAU, [OP_ACQUIRE, 0, 0, 1]),
    ];
    for request in refused {
        assert_eq!(offer.serve(&request), bad, "{request:?}");
        assert_eq!(offer.holder(), None, "{request:?}");
    }
}

/// Pilote d'essai : rend une réponse écrite d'avance.
struct Scripted {
    reply: Result<(Words, Option<Granted>), &'static str>,
    discarded: Vec<u64>,
    asked: Option<(u32, Words)>,
}

impl Scripted {
    fn new(words: Words, granted: Option<Granted>) -> Self {
        Self {
            reply: Ok((words, granted)),
            discarded: Vec::new(),
            asked: None,
        }
    }
}

impl Link for Scripted {
    type Error = &'static str;

    fn call_for_handle(
        &mut self,
        label: u32,
        words: Words,
    ) -> Result<(Words, Option<Granted>), Self::Error> {
        self.asked = Some((label, words));
        self.reply
    }

    fn discard(&mut self, handle: u64) {
        self.discarded.push(handle);
    }
}

const HANDLE: u64 = 0x2A;
/// Octets du mode d'essai : le pas fois la hauteur.
const BYTES: u64 = 5120 * 800;

fn granted(bytes: u64) -> Option<Granted> {
    Some(Granted {
        handle: HANDLE,
        bytes,
    })
}

#[test]
fn the_client_gets_a_verified_geometry_and_the_handle() {
    let mut link = Scripted::new(GRANT, granted(BYTES));
    let screen = acquire(&mut link).unwrap();
    assert_eq!(link.asked, Some((LABEL, [OP_ACQUIRE, 0, 0, 0])));
    assert_eq!(screen.handle, HANDLE);
    assert_eq!(screen.geometry.width(), 1280);
    assert_eq!(screen.geometry.height(), 800);
    assert_eq!(screen.geometry.stride(), 5120);
    assert_eq!(screen.geometry.format(), Format::Bgrx);
    assert!(link.discarded.is_empty());

    let rgb = [STATUS_OK, 1280 | 800 << 32, 5120, 0];
    let mut link = Scripted::new(rgb, granted(BYTES));
    assert_eq!(acquire(&mut link).unwrap().geometry.format(), Format::Rgbx);
}

#[test]
fn a_mode_larger_than_the_memory_received_is_refused_and_the_handle_given_back() {
    let mut link = Scripted::new(GRANT, granted(BYTES - 4097));
    assert_eq!(
        acquire(&mut link).unwrap_err(),
        Error::Geometry(GeometryError::Size)
    );
    assert_eq!(link.discarded, [HANDLE]);
}

#[test]
fn a_reply_that_lies_is_refused_and_any_handle_given_back() {
    let cases = [
        // Format inconnu.
        (
            [STATUS_OK, 1280 | 800 << 32, 5120 | 2 << 32, 0],
            Error::Malformed,
        ),
        // Dernier mot non nul.
        (
            [STATUS_OK, 1280 | 800 << 32, 5120 | 1 << 32, 1],
            Error::Malformed,
        ),
        // Bits inconnus dans l'état.
        (
            [STATUS_OK | 1 << 8, 1280 | 800 << 32, 5120 | 1 << 32, 0],
            Error::Malformed,
        ),
        // Largeur nulle.
        (
            [STATUS_OK, 800 << 32, 5120 | 1 << 32, 0],
            Error::Geometry(GeometryError::Dimensions),
        ),
        // Pas plus court qu'une ligne.
        (
            [STATUS_OK, 1280 | 800 << 32, 5116 | 1 << 32, 0],
            Error::Geometry(GeometryError::Stride),
        ),
        // Un refus qui porte quand même une poignée.
        ([STATUS_BUSY, 0, 0, 0], Error::Refused(STATUS_BUSY)),
        (
            [STATUS_NO_SCREEN, 0, 0, 0],
            Error::Refused(STATUS_NO_SCREEN),
        ),
        // Un refus qui porte autre chose que son état.
        ([STATUS_BUSY, 1, 0, 0], Error::Malformed),
    ];
    for (words, error) in cases {
        let mut link = Scripted::new(words, granted(BYTES));
        assert_eq!(acquire(&mut link).unwrap_err(), error, "{words:x?}");
        assert_eq!(link.discarded, [HANDLE], "{words:x?}");
    }
}

#[test]
fn a_grant_without_handle_is_refused() {
    let mut link = Scripted::new(GRANT, None);
    assert_eq!(acquire(&mut link).unwrap_err(), Error::Malformed);
    assert!(link.discarded.is_empty());
}

#[test]
fn a_dead_link_is_an_error() {
    let mut link = Scripted::new(GRANT, None);
    link.reply = Err("pilote abandonné");
    assert_eq!(
        acquire(&mut link).unwrap_err(),
        Error::Link("pilote abandonné")
    );
}

/// Client d'essai branché sur une vraie offre.
struct Direct {
    offer: Offer,
    caller: u64,
    bytes: u64,
    discarded: u32,
}

impl Link for Direct {
    type Error = ();

    fn call_for_handle(
        &mut self,
        label: u32,
        words: Words,
    ) -> Result<(Words, Option<Granted>), ()> {
        let request = Call {
            label,
            ..call(self.caller, words)
        };
        Ok(match self.offer.serve(&request) {
            Served::Reply(words) => (words, None),
            Served::Grant(words) => (words, granted(self.bytes)),
        })
    }

    fn discard(&mut self, _: u64) {
        self.discarded += 1;
    }
}

#[test]
fn what_the_driver_offers_is_what_the_client_gets() {
    let mut link = Direct {
        offer: Offer::new(Some(MODE)),
        caller: BUREAU,
        bytes: BYTES,
        discarded: 0,
    };
    let screen = acquire(&mut link).unwrap();
    assert_eq!(
        (
            screen.geometry.width(),
            screen.geometry.height(),
            screen.geometry.stride(),
            screen.geometry.format()
        ),
        (1280, 800, 5120, Format::Bgrx)
    );
    link.caller = INTRUS;
    assert_eq!(acquire(&mut link).unwrap_err(), Error::Refused(STATUS_BUSY));
}

fn hostile(rng: &mut XorShift) -> u64 {
    match rng.below(6) {
        0 => 0,
        1 => rng.below(4),
        2 => rng.next_u64(),
        3 => 1280 | 800 << 32,
        4 => 5120 | rng.below(3) << 32,
        _ => rng.below(20_000) | rng.below(20_000) << 32,
    }
}

#[test]
fn fuzz_the_client_never_accepts_a_mode_beyond_its_memory() {
    campaign("wire-ecran-client", |rng| {
        let words = [hostile(rng), hostile(rng), hostile(rng), hostile(rng)];
        let bytes = match rng.below(3) {
            0 => rng.next_u64(),
            1 => BYTES,
            _ => rng.below(BYTES * 2),
        };
        let with_handle = rng.chance(3, 4);
        let mut link = Scripted::new(
            words,
            with_handle.then_some(Granted {
                handle: HANDLE,
                bytes,
            }),
        );
        match acquire(&mut link) {
            Ok(screen) => {
                assert!(with_handle);
                assert!(u64::from(screen.geometry.bytes()) <= bytes);
                assert!(link.discarded.is_empty());
            }
            // Une poignée reçue et refusée est toujours rendue.
            Err(_) => assert_eq!(link.discarded.len(), usize::from(with_handle)),
        }
    });
}

#[test]
fn fuzz_the_offer_has_one_holder_under_hostile_callers() {
    campaign("wire-ecran-offre", |rng| {
        let mut offer = Offer::new(rng.chance(9, 10).then_some(MODE));
        let mut holder = None;
        for _ in 0..rng.below(40) {
            let request = Call {
                caller: rng.below(3),
                label: if rng.chance(3, 4) {
                    LABEL
                } else {
                    rng.next_u32()
                },
                bytes: u16::from(rng.chance(1, 8)),
                handles: u8::from(rng.chance(1, 8)),
                words: [
                    if rng.chance(3, 4) {
                        OP_ACQUIRE
                    } else {
                        rng.below(4)
                    },
                    u64::from(rng.chance(1, 8)),
                    u64::from(rng.chance(1, 8)),
                    u64::from(rng.chance(1, 8)),
                ],
            };
            match offer.serve(&request) {
                Served::Grant(words) => {
                    assert_eq!(words, GRANT);
                    assert_eq!(*holder.get_or_insert(request.caller), request.caller);
                }
                Served::Reply(words) => {
                    assert_ne!(words[0], STATUS_OK);
                    assert_eq!(words[1..], [0, 0, 0]);
                }
            }
            assert_eq!(offer.holder(), holder);
        }
    });
}
