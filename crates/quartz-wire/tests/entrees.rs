//! Protocole des entrées : format des événements, file du pilote, client.
//! Chaque côté tient l'autre pour hostile.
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

use quartz_essai::{XorShift, campaign};
use quartz_hid::Transition;
use quartz_wire::input::{
    Client, Error, Event, LABEL, Link, OP_READ, OP_SUBSCRIBE, Outbox, Presence, QUEUE_EVENTS,
    REPLY_EVENTS, STATUS_BAD_REQUEST, STATUS_NOT_SUBSCRIBED, STATUS_OK, Served,
};
use quartz_wire::{Call, Words};

const BUREAU: u64 = 4;
const INTRUS: u64 = 9;

fn key(usage: u8, transition: Transition) -> Event {
    Event::Key { usage, transition }
}

fn pointer(dx: i16, dy: i16, wheel: i8, buttons: u8) -> Event {
    Event::Pointer {
        dx,
        dy,
        wheel,
        buttons,
    }
}

fn present(keyboard: bool, pointer: bool) -> Event {
    Event::Present(Presence { keyboard, pointer })
}

fn call(caller: u64, words: Words, handles: u8) -> Call {
    Call {
        caller,
        label: LABEL,
        bytes: 0,
        handles,
        words,
    }
}

fn subscribe(outbox: &mut Outbox, caller: u64, bits: u64) -> Served {
    outbox.serve(&call(caller, [OP_SUBSCRIBE, bits, 0, 0], 1))
}

fn read(outbox: &mut Outbox, caller: u64) -> Words {
    match outbox.serve(&call(caller, [OP_READ, 0, 0, 0], 0)) {
        Served::Reply(words) => words,
        Served::Subscribed { .. } => panic!("une lecture n'abonne personne"),
    }
}

/// Événements d'une réponse, vérifiée comme le ferait un client.
fn events(reply: Words) -> Vec<Event> {
    assert_eq!(reply[0] & 0xFF, STATUS_OK);
    assert_eq!(reply[0] >> 16, 0);
    let count = (reply[0] >> 8) as usize;
    assert!(count <= REPLY_EVENTS);
    for unused in &reply[1 + count..] {
        assert_eq!(*unused, 0);
    }
    reply[1..=count]
        .iter()
        .map(|word| Event::decode(*word).unwrap())
        .collect()
}

#[test]
fn the_wire_format_of_each_event_is_fixed() {
    let table = [
        (key(0x04, Transition::Pressed), 0x0001_0401),
        (key(0xE1, Transition::Released), 0x0000_E101),
        (key(0x4F, Transition::Repeated), 0x0002_4F01),
        (pointer(7, -5, -1, 0x01), 0x00FF_FFFB_0007_0102),
        (
            pointer(i16::MIN, i16::MAX, i8::MIN, 0x1F),
            0x0080_7FFF_8000_1F02,
        ),
        (Event::Lost, 0x03),
        (present(false, false), 0x04),
        (present(true, false), 0x0104),
        (present(false, true), 0x0204),
        (present(true, true), 0x0304),
    ];
    for (event, word) in table {
        assert_eq!(event.encode(), word, "{event:?}");
        assert_eq!(Event::decode(word), Some(event), "{word:#x}");
    }
}

#[test]
fn a_word_that_is_not_exactly_an_event_is_refused() {
    for word in [
        0,                     // aucun genre
        0x05,                  // genre inconnu
        0x0404,                // présence d'un troisième genre de périphérique
        0x0001_0104,           // bits au-delà d'une présence
        0x0003_0401,           // transition inconnue
        0x0100_0401,           // bits au-delà d'une touche
        0x2002,                // bouton au-delà du cinquième
        0x0100_0000_0000_0002, // bits au-delà d'un paquet de pointeur
        0x0103,                // bits au-delà de « perdu »
        u64::MAX,
    ] {
        assert_eq!(Event::decode(word), None, "{word:#x}");
    }
}

#[test]
fn buttons_beyond_the_fifth_never_reach_the_wire() {
    assert_eq!(
        pointer(0, 0, 0, 0xFF).encode(),
        pointer(0, 0, 0, 0x1F).encode()
    );
}

#[test]
fn a_call_is_read_from_the_info_word_of_basalte() {
    // Longueur sur neuf bits, poignées sur trois, étiquette du protocole ;
    // les bits 12 et 13 ne sont pas à l'appel.
    let info = 0x105 | 4 << 9 | 3 << 12 | u64::from(LABEL) << 16;
    assert_eq!(
        Call::from_info(BUREAU, info, [1, 2, 3, 4]),
        Call {
            caller: BUREAU,
            label: LABEL,
            bytes: 0x105,
            handles: 4,
            words: [1, 2, 3, 4],
        }
    );
}

#[test]
fn nothing_is_kept_while_nobody_listens() {
    let mut outbox = Outbox::new();
    assert!(!outbox.push(key(4, Transition::Pressed)));
    assert!(outbox.is_empty());
    assert_eq!(read(&mut outbox, BUREAU), [STATUS_NOT_SUBSCRIBED, 0, 0, 0]);
}

#[test]
fn a_subscriber_first_learns_that_the_state_is_lost() {
    let mut outbox = Outbox::new();
    assert_eq!(
        subscribe(&mut outbox, BUREAU, 0x10),
        Served::Subscribed {
            reply: [STATUS_OK, 0, 0, 0],
            bits: 0x10,
        }
    );
    assert_eq!(outbox.subscriber(), Some(BUREAU));
    assert_eq!(events(read(&mut outbox, BUREAU)), [Event::Lost]);
    assert_eq!(events(read(&mut outbox, BUREAU)), []);
}

#[test]
fn events_come_out_in_order_three_at_most_per_reply() {
    let mut outbox = Outbox::new();
    subscribe(&mut outbox, BUREAU, 1);
    read(&mut outbox, BUREAU);
    let sent = [
        key(4, Transition::Pressed),
        pointer(1, 2, 0, 1),
        key(4, Transition::Released),
        Event::Lost,
        pointer(-1, -2, 1, 0),
    ];
    for event in sent {
        assert!(outbox.push(event));
    }
    assert_eq!(outbox.len(), 5);
    assert_eq!(events(read(&mut outbox, BUREAU)), sent[..3]);
    assert_eq!(events(read(&mut outbox, BUREAU)), sent[3..]);
    assert!(outbox.is_empty());
}

#[test]
fn only_the_subscriber_reads() {
    let mut outbox = Outbox::new();
    subscribe(&mut outbox, BUREAU, 1);
    outbox.push(key(4, Transition::Pressed));
    assert_eq!(read(&mut outbox, INTRUS), [STATUS_NOT_SUBSCRIBED, 0, 0, 0]);
    assert_eq!(outbox.len(), 2, "rien n'a été pris");
}

#[test]
fn a_new_subscriber_replaces_the_old_one_and_inherits_nothing() {
    let mut outbox = Outbox::new();
    subscribe(&mut outbox, BUREAU, 1);
    outbox.push(key(4, Transition::Pressed));
    assert_eq!(
        subscribe(&mut outbox, INTRUS, 2),
        Served::Subscribed {
            reply: [STATUS_OK, 0, 0, 0],
            bits: 2,
        }
    );
    assert_eq!(read(&mut outbox, BUREAU), [STATUS_NOT_SUBSCRIBED, 0, 0, 0]);
    assert_eq!(events(read(&mut outbox, INTRUS)), [Event::Lost]);
}

#[test]
fn a_slow_reader_loses_everything_and_is_told() {
    let mut outbox = Outbox::new();
    subscribe(&mut outbox, BUREAU, 1);
    read(&mut outbox, BUREAU);
    for _ in 0..QUEUE_EVENTS {
        assert!(outbox.push(key(4, Transition::Pressed)));
    }
    assert_eq!(outbox.len(), QUEUE_EVENTS);
    assert!(outbox.push(key(5, Transition::Released)));
    assert_eq!(outbox.len(), 2);
    assert_eq!(
        events(read(&mut outbox, BUREAU)),
        [Event::Lost, key(5, Transition::Released)]
    );
}

#[test]
fn a_subscriber_learns_what_the_driver_found_right_after_lost() {
    let mut outbox = Outbox::new();
    // Annoncée avant tout abonné : gardée, rien en file.
    assert!(!outbox.set_presence(Presence {
        keyboard: true,
        pointer: false,
    }));
    assert!(outbox.is_empty());
    subscribe(&mut outbox, BUREAU, 1);
    assert_eq!(
        events(read(&mut outbox, BUREAU)),
        [Event::Lost, present(true, false)]
    );
}

#[test]
fn a_change_of_presence_is_an_event_and_a_repeat_is_not() {
    let mut outbox = Outbox::new();
    subscribe(&mut outbox, BUREAU, 1);
    // Pilote qui n'a encore rien annoncé : « perdu » seul.
    assert_eq!(events(read(&mut outbox, BUREAU)), [Event::Lost]);
    let found = Presence {
        keyboard: true,
        pointer: true,
    };
    assert!(outbox.set_presence(found));
    assert!(!outbox.set_presence(found));
    assert!(outbox.set_presence(Presence::NONE));
    assert_eq!(
        events(read(&mut outbox, BUREAU)),
        [present(true, true), present(false, false)]
    );
    assert_eq!(outbox.presence(), Some(Presence::NONE));
}

#[test]
fn an_overflowing_queue_restarts_from_lost_and_the_presence() {
    let mut outbox = Outbox::new();
    outbox.set_presence(Presence {
        keyboard: false,
        pointer: true,
    });
    subscribe(&mut outbox, BUREAU, 1);
    for _ in 0..QUEUE_EVENTS - 1 {
        outbox.push(key(4, Transition::Pressed));
    }
    assert_eq!(
        events(read(&mut outbox, BUREAU)),
        [
            Event::Lost,
            present(false, true),
            key(4, Transition::Pressed)
        ]
    );
    assert!(outbox.is_empty());
}

#[test]
fn a_presence_that_overflows_the_queue_is_told_once() {
    let mut outbox = Outbox::new();
    subscribe(&mut outbox, BUREAU, 1);
    for _ in 0..QUEUE_EVENTS - 1 {
        outbox.push(key(4, Transition::Pressed));
    }
    assert_eq!(outbox.len(), QUEUE_EVENTS);
    assert!(outbox.set_presence(Presence {
        keyboard: true,
        pointer: true,
    }));
    assert_eq!(outbox.len(), 2);
    assert_eq!(
        events(read(&mut outbox, BUREAU)),
        [Event::Lost, present(true, true)]
    );
}

#[test]
fn the_label_names_version_two() {
    assert_eq!(LABEL, 0x5149_0002);
}

#[test]
fn a_request_that_is_not_exactly_one_of_the_two_is_refused_and_changes_nothing() {
    let bad = Served::Reply([STATUS_BAD_REQUEST, 0, 0, 0]);
    let mut outbox = Outbox::new();
    subscribe(&mut outbox, BUREAU, 1);
    outbox.push(key(4, Transition::Pressed));
    let before = outbox.clone();
    let refused = [
        Call {
            label: LABEL ^ 1,
            ..call(BUREAU, [OP_READ, 0, 0, 0], 0)
        },
        Call {
            bytes: 1,
            ..call(BUREAU, [OP_READ, 0, 0, 0], 0)
        },
        call(BUREAU, [OP_READ, 0, 0, 0], 1),
        call(BUREAU, [OP_READ, 1, 0, 0], 0),
        call(BUREAU, [OP_READ, 0, 0, 1], 0),
        call(BUREAU, [0, 0, 0, 0], 0),
        call(BUREAU, [3, 0, 0, 0], 0),
        call(INTRUS, [OP_SUBSCRIBE, 1, 0, 0], 0),
        call(INTRUS, [OP_SUBSCRIBE, 1, 0, 0], 2),
        call(INTRUS, [OP_SUBSCRIBE, 0, 0, 0], 1),
        call(INTRUS, [OP_SUBSCRIBE, 1, 1, 0], 1),
        call(INTRUS, [OP_SUBSCRIBE, 1, 0, 1], 1),
    ];
    for request in refused {
        assert_eq!(outbox.serve(&request), bad, "{request:?}");
        assert_eq!(outbox, before, "{request:?}");
    }
}

/// Lien d'essai : le client parle à une file dans le même processus.
struct Direct {
    outbox: Outbox,
    caller: u64,
    notified: u64,
    broken: bool,
}

impl Direct {
    fn new() -> Self {
        Self {
            outbox: Outbox::new(),
            caller: BUREAU,
            notified: 0,
            broken: false,
        }
    }

    fn serve(&mut self, label: u32, words: Words, handles: u8) -> Result<Words, &'static str> {
        if self.broken {
            return Err("pilote abandonné");
        }
        let request = Call {
            label,
            ..call(self.caller, words, handles)
        };
        Ok(match self.outbox.serve(&request) {
            Served::Reply(reply) => reply,
            Served::Subscribed { reply, bits } => {
                self.notified |= bits;
                reply
            }
        })
    }
}

impl Link for Direct {
    type Error = &'static str;

    fn call(&mut self, label: u32, words: Words) -> Result<Words, Self::Error> {
        self.serve(label, words, 0)
    }

    fn call_with_notification(&mut self, label: u32, words: Words) -> Result<Words, Self::Error> {
        self.serve(label, words, 1)
    }
}

#[test]
fn the_client_subscribes_by_itself_and_starts_from_a_lost_state() {
    let mut link = Direct::new();
    let mut client = Client::new(0x40);
    assert_eq!(client.next(&mut link), Ok(Some(Event::Lost)));
    assert_eq!(link.notified, 0x40);
    assert_eq!(client.next(&mut link), Ok(None));
}

#[test]
fn the_client_yields_every_event_in_order() {
    let mut link = Direct::new();
    let mut client = Client::new(1);
    assert_eq!(client.next(&mut link), Ok(Some(Event::Lost)));
    let sent: Vec<Event> = (0..7).map(|n| key(n, Transition::Pressed)).collect();
    for event in &sent {
        link.outbox.push(*event);
    }
    let mut got = Vec::new();
    while let Some(event) = client.next(&mut link).unwrap() {
        got.push(event);
    }
    assert_eq!(got, sent);
}

#[test]
fn a_restarted_driver_is_noticed_at_the_next_read() {
    let mut link = Direct::new();
    let mut client = Client::new(1);
    assert_eq!(client.next(&mut link), Ok(Some(Event::Lost)));
    link.outbox.push(key(4, Transition::Pressed));
    // Le pilote meurt, touche tenue ; son remplaçant ne connaît personne.
    link.outbox = Outbox::new();
    link.notified = 0;
    assert_eq!(client.next(&mut link), Ok(Some(Event::Lost)));
    assert_eq!(link.notified, 1);
    link.outbox.push(key(5, Transition::Pressed));
    assert_eq!(
        client.next(&mut link),
        Ok(Some(key(5, Transition::Pressed)))
    );
}

#[test]
fn a_dead_link_is_an_error_not_a_silence() {
    let mut link = Direct::new();
    link.broken = true;
    let mut client = Client::new(1);
    assert_eq!(client.next(&mut link), Err(Error::Link("pilote abandonné")));
}

#[test]
fn a_client_without_bits_is_refused() {
    let mut link = Direct::new();
    let mut client = Client::new(0);
    assert_eq!(
        client.next(&mut link),
        Err(Error::Refused(STATUS_BAD_REQUEST))
    );
}

/// Pilote hostile : rend les réponses écrites d'avance.
struct Scripted {
    replies: VecDeque<Words>,
    subscriptions: u32,
}

impl Scripted {
    fn new(replies: &[Words]) -> Self {
        Self {
            replies: replies.iter().copied().collect(),
            subscriptions: 0,
        }
    }
}

impl Link for Scripted {
    type Error = ();

    fn call(&mut self, _: u32, _: Words) -> Result<Words, ()> {
        self.replies.pop_front().ok_or(())
    }

    fn call_with_notification(&mut self, _: u32, _: Words) -> Result<Words, ()> {
        self.subscriptions += 1;
        self.replies.pop_front().ok_or(())
    }
}

#[test]
fn a_reply_that_lies_yields_no_event_at_all() {
    let good = key(4, Transition::Pressed).encode();
    let malformed = [
        [STATUS_OK | 4 << 8, good, good, good], // plus d'événements que de mots
        [STATUS_OK | 1 << 8, 0, 0, 0],          // événement annoncé, mot vide
        [STATUS_OK | 1 << 8, good, good, 0],    // mot plein non annoncé
        [STATUS_OK | 2 << 8, good, 0xFFFF, 0],  // second événement faux
        [STATUS_OK | 1 << 16, 0, 0, 0],         // bits inconnus dans l'en-tête
        [STATUS_BAD_REQUEST, good, 0, 0],       // refus qui porte un événement
        [STATUS_BAD_REQUEST | 1 << 8, 0, 0, 0], // refus qui en annonce un
    ];
    for reply in malformed {
        let mut client = Client::new(1);
        let mut link = Scripted::new(&[reply]);
        assert_eq!(client.next(&mut link), Err(Error::Malformed), "{reply:x?}");
        // Rien n'a été retenu de la réponse refusée.
        link.replies.push_back([STATUS_OK, 0, 0, 0]);
        assert_eq!(client.next(&mut link), Ok(None), "{reply:x?}");
    }
}

#[test]
fn a_driver_that_never_accepts_the_subscription_does_not_loop() {
    let unknown = [STATUS_NOT_SUBSCRIBED, 0, 0, 0];
    let mut link = Scripted::new(&[unknown, [STATUS_OK, 0, 0, 0], unknown]);
    let mut client = Client::new(1);
    assert_eq!(
        client.next(&mut link),
        Err(Error::Refused(STATUS_NOT_SUBSCRIBED))
    );
    assert_eq!(link.subscriptions, 1);

    let mut link = Scripted::new(&[unknown, [STATUS_OK, 1, 0, 0]]);
    assert_eq!(client.next(&mut link), Err(Error::Malformed));
    // Un abonnement ne rend pas d'événement.
    let event = key(4, Transition::Pressed).encode();
    let mut link = Scripted::new(&[unknown, [STATUS_OK | 1 << 8, event, 0, 0]]);
    assert_eq!(client.next(&mut link), Err(Error::Malformed));
    let mut link = Scripted::new(&[[7, 0, 0, 0]]);
    assert_eq!(client.next(&mut link), Err(Error::Refused(7)));
}

fn any_event(rng: &mut XorShift) -> Event {
    match rng.below(9) {
        0 => Event::Lost,
        8 => present(rng.chance(1, 2), rng.chance(1, 2)),
        1..=4 => key(
            rng.byte(),
            [
                Transition::Pressed,
                Transition::Repeated,
                Transition::Released,
            ][rng.index(3)],
        ),
        _ => pointer(
            rng.next_u16() as i16,
            rng.next_u16() as i16,
            rng.byte() as i8,
            rng.byte() & 0x1F,
        ),
    }
}

#[test]
fn fuzz_every_event_survives_the_wire() {
    campaign("wire-entrees-format", |rng| {
        let event = any_event(rng);
        assert_eq!(Event::decode(event.encode()), Some(event));
        // Un mot quelconque : refusé, ou rendu tel quel.
        let word = if rng.chance(1, 2) {
            rng.next_u64()
        } else {
            event.encode() ^ 1 << rng.below(64)
        };
        if let Some(decoded) = Event::decode(word) {
            assert_eq!(decoded.encode(), word);
        }
    });
}

/// Mot hostile : souvent presque juste.
fn hostile_word(rng: &mut XorShift) -> u64 {
    match rng.below(6) {
        0 => 0,
        1 => rng.below(6),
        2 => rng.next_u64(),
        3 => any_event(rng).encode(),
        _ => rng.below(6) | rng.below(5) << 8,
    }
}

#[test]
fn fuzz_the_queue_matches_its_model_under_hostile_callers() {
    campaign("wire-entrees-file", |rng| {
        let mut outbox = Outbox::new();
        let mut model: VecDeque<Event> = VecDeque::new();
        let mut subscriber = None;
        let mut presence: Option<Presence> = None;
        for _ in 0..rng.below(600) {
            match rng.below(11) {
                10 => {
                    let new = Presence {
                        keyboard: rng.chance(1, 2),
                        pointer: rng.chance(1, 2),
                    };
                    let changed = presence != Some(new);
                    presence = Some(new);
                    let queued = outbox.set_presence(new);
                    assert_eq!(queued, changed && subscriber.is_some());
                    if queued {
                        if model.len() == QUEUE_EVENTS {
                            model.clear();
                            model.push_back(Event::Lost);
                            // Le « perdu » d'un débordement porte déjà la
                            // présence nouvelle.
                        }
                        model.push_back(Event::Present(new));
                    }
                }
                0..=5 => {
                    let event = any_event(rng);
                    let kept = outbox.push(event);
                    assert_eq!(kept, subscriber.is_some());
                    if kept {
                        if model.len() == QUEUE_EVENTS {
                            model.clear();
                            model.push_back(Event::Lost);
                            model.extend(presence.map(Event::Present));
                        }
                        model.push_back(event);
                    }
                }
                6..=7 => {
                    let caller = rng.below(3);
                    let reply = read(&mut outbox, caller);
                    if subscriber == Some(caller) {
                        for event in events(reply) {
                            assert_eq!(model.pop_front(), Some(event));
                        }
                        // Une réponse courte dit que la file est vide.
                        if (reply[0] >> 8) < REPLY_EVENTS as u64 {
                            assert!(model.is_empty());
                        }
                    } else {
                        assert_eq!(reply, [STATUS_NOT_SUBSCRIBED, 0, 0, 0]);
                    }
                }
                8 => {
                    let caller = rng.below(3);
                    let bits = rng.next_u64() | 1;
                    assert_eq!(
                        subscribe(&mut outbox, caller, bits),
                        Served::Subscribed {
                            reply: [STATUS_OK, 0, 0, 0],
                            bits,
                        }
                    );
                    subscriber = Some(caller);
                    model.clear();
                    model.push_back(Event::Lost);
                    model.extend(presence.map(Event::Present));
                }
                _ => {
                    // N'importe quoi : la file ne change que par une
                    // demande exacte.
                    let request = Call {
                        caller: rng.below(3),
                        label: if rng.chance(3, 4) {
                            LABEL
                        } else {
                            rng.next_u32()
                        },
                        bytes: rng.below(3) as u16,
                        handles: rng.below(3) as u8,
                        words: [
                            hostile_word(rng),
                            hostile_word(rng),
                            hostile_word(rng),
                            hostile_word(rng),
                        ],
                    };
                    let exact = request.label == LABEL
                        && request.bytes == 0
                        && request.words[2] == 0
                        && request.words[3] == 0
                        && ((request.words[0] == OP_READ
                            && request.handles == 0
                            && request.words[1] == 0)
                            || (request.words[0] == OP_SUBSCRIBE
                                && request.handles == 1
                                && request.words[1] != 0));
                    if !exact {
                        let before = outbox.clone();
                        assert_eq!(
                            outbox.serve(&request),
                            Served::Reply([STATUS_BAD_REQUEST, 0, 0, 0])
                        );
                        assert_eq!(outbox, before);
                    }
                }
            }
            assert_eq!(outbox.len(), model.len());
            assert_eq!(outbox.subscriber(), subscriber);
            assert_eq!(outbox.presence(), presence);
        }
    });
}

#[test]
fn fuzz_the_client_survives_any_driver() {
    campaign("wire-entrees-client", |rng| {
        let replies: Vec<Words> = (0..rng.below(12))
            .map(|_| {
                [
                    hostile_word(rng),
                    hostile_word(rng),
                    hostile_word(rng),
                    hostile_word(rng),
                ]
            })
            .collect();
        let mut link = Scripted::new(&replies);
        let mut client = Client::new(1);
        for _ in 0..40 {
            match client.next(&mut link) {
                // Tout événement rendu est un événement du format.
                Ok(Some(event)) => assert_eq!(Event::decode(event.encode()), Some(event)),
                Ok(None) | Err(Error::Malformed | Error::Refused(_)) => {}
                Err(Error::Link(())) => break,
            }
        }
    });
}
