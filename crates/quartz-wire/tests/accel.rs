//! Protocole de l'accélération : un seul client nommé par le manifeste,
//! des blobs rangés dans la fenêtre de l'hôte par le pilote, un budget,
//! aucune attente de la carte ; le client est hostile, la carte lente ou
//! menteuse.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use std::collections::{BTreeMap, BTreeSet};

use quartz_essai::campaign;
use quartz_wire::accel::{
    Action, Answer, CAPSET_VENUS, Duty, FLAG_MAPPABLE, LABEL, Limits, MAX_BLOBS, MAX_CAPSET_BYTES,
    MAX_SUBMIT_BYTES, OP_BLOB_CREATE, OP_BLOB_DESTROY, OP_BLOB_OFFER, OP_BLOB_TAKE, OP_BYE,
    OP_HELLO, OP_RESULT, OP_SUBMIT, Offer, RESOURCE_FIRST, Route, STATUS_BAD_REQUEST, STATUS_BUSY,
    STATUS_DENIED, STATUS_DEVICE, STATUS_NONE, STATUS_OK, STATUS_PENDING, STATUS_WINDOW, Server,
    Silence, Step, opening, pump, route, silence, sole_renderer, status,
};
use quartz_wire::gpu::{STATUS_BLOB_TAKEN, STATUS_NO_BLOB};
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
        handles: u8::from(words[0] == OP_HELLO),
        words,
    }
}

fn ask(server: &mut Server, words: Words) -> Action {
    server.decide(&call(CLIENT, words, 0))
}

fn refused(refusal: u64) -> Action {
    Action::Reply(status(refusal))
}

const PENDING: Action = Action::Reply([STATUS_PENDING, 0, 0, 0]);
const RESULT: Words = [OP_RESULT, 0, 0, 0];
const HELLO: Words = [OP_HELLO, 0, 0, 0];
const BYE: Words = [OP_BYE, 0, 0, 0];

/// La carte d'essai : elle tient ce que l'hôte tiendrait, refuse ce qu'on
/// lui dit de refuser, et juge chaque commande (une commande qui n'a pas
/// de sens fait échouer l'essai).
#[derive(Default)]
struct Card {
    /// Rang du capset de Venus parmi ceux annoncés, et sa taille.
    venus: Option<(u32, u32)>,
    context: bool,
    created: BTreeSet<u32>,
    attached: BTreeSet<u32>,
    /// Ressource → (décalage, octets).
    mapped: BTreeMap<u32, (u64, u64)>,
    sizes: BTreeMap<u32, u64>,
    /// Toutes les ressources jamais créées.
    ever: BTreeSet<u32>,
    /// Fin de la plus haute plage confiée depuis le départ : personne ne
    /// prouve que la projection en est morte, quoi que dise le témoin.
    high: u64,
    /// Toutes les commandes reçues.
    steps: Vec<Step>,
    /// Les commandes à refuser : chacune une fois.
    refuse: Vec<fn(&Step) -> bool>,
    submitted: Vec<u16>,
    /// Octets de la fenêtre.
    window: u64,
}

impl Card {
    fn venus() -> Self {
        Self {
            venus: Some((1, 160)),
            window: WINDOW,
            ..Self::default()
        }
    }

    fn answer(&mut self, step: Step) -> Answer {
        self.steps.push(step);
        if let Some(at) = self.refuse.iter().position(|refuse| refuse(&step)) {
            self.refuse.remove(at);
            return Answer::Refused;
        }
        match step {
            Step::CapsetInfo { index } => match self.venus {
                Some((rank, bytes)) if rank == index => Answer::Info {
                    id: CAPSET_VENUS,
                    version: 3,
                    bytes,
                },
                _ => Answer::Info {
                    id: 1 + index % 3,
                    version: 1,
                    bytes: 80,
                },
            },
            Step::Capset { version, bytes } => {
                assert_eq!(version, 3);
                assert_eq!(Some(bytes), self.venus.map(|(_, bytes)| bytes));
                Answer::Capset { bytes }
            }
            Step::ContextCreate => {
                assert!(!self.context, "contexte créé deux fois");
                assert!(self.created.is_empty(), "contexte créé sur des restes");
                self.context = true;
                Answer::Done
            }
            Step::ContextDestroy => {
                assert!(self.context, "contexte détruit sans exister");
                assert!(self.created.is_empty(), "contexte détruit avant ses blobs");
                self.context = false;
                Answer::Done
            }
            Step::Create {
                resource, bytes, ..
            } => {
                assert!(self.context);
                assert!(self.ever.insert(resource), "numéro de ressource repris");
                assert!(resource >= RESOURCE_FIRST);
                assert!(bytes != 0 && bytes.is_multiple_of(PAGE));
                self.created.insert(resource);
                self.sizes.insert(resource, bytes);
                Answer::Done
            }
            Step::Attach { resource } => {
                assert!(self.created.contains(&resource));
                assert!(self.attached.insert(resource));
                Answer::Done
            }
            Step::Map { resource, offset } => {
                assert!(self.attached.contains(&resource));
                let bytes = self.sizes[&resource];
                assert!(offset.is_multiple_of(PAGE));
                // Une plage confiée ne ressert pas tant que son client vit.
                assert!(
                    offset >= self.high,
                    "plage reprise trop tôt : {offset} sous {}",
                    self.high
                );
                for (other, size) in self.mapped.values() {
                    assert!(offset + bytes <= *other || other + size <= offset);
                }
                assert!(self.mapped.insert(resource, (offset, bytes)).is_none());
                Answer::Mapped { info: 0x31 }
            }
            Step::Unmap { resource } => {
                assert!(
                    self.mapped.remove(&resource).is_some(),
                    "retrait sans projection"
                );
                Answer::Done
            }
            Step::Detach { resource } => {
                assert!(!self.mapped.contains_key(&resource));
                assert!(self.attached.remove(&resource), "reprise sans don");
                Answer::Done
            }
            Step::Unref { resource } => {
                assert!(!self.attached.contains(&resource));
                assert!(self.created.remove(&resource), "libération sans création");
                Answer::Done
            }
            Step::Submit { bytes } => {
                assert!(self.context);
                self.submitted.push(bytes);
                Answer::Done
            }
        }
    }

    /// Le client a reçu la poignée de cette plage.
    fn given(&mut self, offset: u64, bytes: u64) {
        self.high = self.high.max(offset + bytes);
    }

    /// Fait tout ce que le serveur a à faire.
    fn pump(&mut self, server: &mut Server) {
        while let Some(step) = server.step() {
            let answer = self.answer(step);
            server.answered(answer);
        }
    }

    /// Les commandes reçues depuis le dernier appel.
    fn take(&mut self) -> Vec<Step> {
        std::mem::take(&mut self.steps)
    }
}

/// Un serveur dont le capset est lu.
fn probed() -> (Server, Card) {
    let mut server = Server::new(Some(CLIENT), WINDOW, 3, LIMITS);
    let mut card = Card::venus();
    card.pump(&mut server);
    assert_eq!(server.capset(), Some((3, 160)));
    card.take();
    (server, card)
}

/// Un serveur dont le client a dit bonjour.
fn greeted() -> (Server, Card) {
    let (mut server, mut card) = probed();
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    assert_eq!(
        ask(&mut server, RESULT),
        Action::Greet([STATUS_OK, 160, WINDOW, 0])
    );
    card.take();
    (server, card)
}

/// Crée un blob et le confie ; rend (ressource, décalage).
fn blob(server: &mut Server, card: &mut Card, bytes: u64) -> (u32, u64) {
    assert_eq!(
        ask(server, [OP_BLOB_CREATE, bytes, 0, FLAG_MAPPABLE]),
        Action::Started
    );
    card.pump(server);
    let Action::Grant {
        slot,
        offset,
        bytes: granted,
        words,
    } = ask(server, RESULT)
    else {
        panic!("création refusée")
    };
    assert_eq!(granted, bytes);
    assert_eq!(words[0], STATUS_OK);
    assert_eq!(words[2], bytes);
    card.given(offset, bytes);
    server.granted(slot, true);
    (words[1] as u32, offset)
}

fn destroy(server: &mut Server, card: &mut Card, resource: u32) {
    assert_eq!(
        ask(server, [OP_BLOB_DESTROY, u64::from(resource), 0, 0]),
        Action::Started
    );
    card.pump(server);
    assert_eq!(ask(server, RESULT), refused(STATUS_OK));
}

#[test]
fn the_renderer_speaks_acceleration_only_and_nobody_else_does() {
    let display = quartz_wire::gpu::LABEL;
    let one = || [7];
    assert_eq!(sole_renderer(one()), Some(7));
    assert_eq!(route(one(), 7, LABEL), Route::Accel);
    // L'écran n'est pas à lui, quoi qu'il demande.
    assert_eq!(route(one(), 7, display), Route::Denied);
    assert_eq!(route(one(), 7, 0), Route::Denied);
    // Les autres n'ont que l'écran.
    assert_eq!(route(one(), 6, LABEL), Route::Denied);
    assert_eq!(route(one(), 6, display), Route::Display);
    // Aucun nommé : personne ne parle l'accélération.
    assert_eq!(sole_renderer([]), None);
    assert_eq!(route([], 7, LABEL), Route::Denied);
    assert_eq!(route([], 0, LABEL), Route::Denied);
    assert_eq!(route([], 7, display), Route::Display);
    // Plusieurs nommés : aucun n'a l'accélération, aucun n'a l'écran.
    assert_eq!(sole_renderer([7, 8]), None);
    for named in [7, 8] {
        assert_eq!(route([7, 8], named, LABEL), Route::Denied);
        assert_eq!(route([7, 8], named, display), Route::Denied);
    }
    assert_eq!(route([7, 8], 6, display), Route::Display);
    assert_eq!(route([7, 8], 6, LABEL), Route::Denied);
    // Le même nommé deux fois : un manifeste qu'on ne devine pas.
    assert_eq!(sole_renderer([7, 7]), None);
    assert_eq!(route([7, 7], 7, LABEL), Route::Denied);
}

#[test]
fn the_capset_of_venus_is_looked_for_before_anyone_is_served() {
    let mut server = Server::new(Some(CLIENT), WINDOW, 3, LIMITS);
    let mut card = Card::venus();
    assert!(server.probing());
    // Avant la fin de la recherche : revenir plus tard.
    assert_eq!(ask(&mut server, HELLO), refused(STATUS_BUSY));
    assert_eq!(server.step(), Some(Step::CapsetInfo { index: 0 }));
    assert!(server.flying());
    // Une seule commande à la fois.
    assert_eq!(server.step(), None);
    server.answered(card.answer(Step::CapsetInfo { index: 0 }));
    assert!(!server.flying());
    card.pump(&mut server);
    assert_eq!(
        card.take(),
        [
            Step::CapsetInfo { index: 0 },
            Step::CapsetInfo { index: 1 },
            Step::Capset {
                version: 3,
                bytes: 160
            }
        ]
    );
    assert_eq!(server.capset(), Some((3, 160)));
    assert!(!server.probing());
    assert_eq!(server.step(), None);
}

#[test]
fn without_a_window_or_a_capset_a_message_can_carry_there_is_no_acceleration() {
    let none = |mut server: Server, mut card: Card| {
        card.pump(&mut server);
        assert_eq!(server.capset(), None);
        assert_eq!(ask(&mut server, HELLO), refused(STATUS_NONE));
        assert_eq!(ask(&mut server, RESULT), refused(STATUS_NONE));
        card.pump(&mut server);
        card.take()
    };
    // Ni fenêtre, ni capset annoncé : rien n'est demandé à la carte.
    let steps = none(Server::new(Some(CLIENT), 0, 3, LIMITS), Card::venus());
    assert_eq!(steps, []);
    let steps = none(Server::new(Some(CLIENT), WINDOW, 0, LIMITS), Card::venus());
    assert_eq!(steps, []);
    // Pas de Venus parmi les capsets : tous sont regardés, pas un de plus.
    let steps = none(
        Server::new(Some(CLIENT), WINDOW, 3, LIMITS),
        Card::default(),
    );
    assert_eq!(steps.len(), 3);
    // Venus au-delà de ce que la carte annonce.
    let mut card = Card::venus();
    card.venus = Some((3, 160));
    assert_eq!(
        none(Server::new(Some(CLIENT), WINDOW, 3, LIMITS), card).len(),
        3
    );
    // Capset vide, ou trop grand pour un message : pas lu.
    for bytes in [0, MAX_CAPSET_BYTES + 1] {
        let mut card = Card::venus();
        card.venus = Some((0, bytes));
        let steps = none(Server::new(Some(CLIENT), WINDOW, 3, LIMITS), card);
        assert_eq!(steps, [Step::CapsetInfo { index: 0 }]);
    }
    // À la limite : lu.
    let mut card = Card::venus();
    card.venus = Some((0, MAX_CAPSET_BYTES));
    let mut server = Server::new(Some(CLIENT), WINDOW, 3, LIMITS);
    card.pump(&mut server);
    assert_eq!(server.capset(), Some((3, MAX_CAPSET_BYTES)));
    // La carte refuse, ou répond autre chose : pas d'accélération.
    let mut card = Card::venus();
    card.refuse.push(|_| true);
    none(Server::new(Some(CLIENT), WINDOW, 3, LIMITS), card);
    let mut card = Card::venus();
    card.refuse.push(|step| matches!(step, Step::Capset { .. }));
    none(Server::new(Some(CLIENT), WINDOW, 3, LIMITS), card);
    let mut server = Server::new(Some(CLIENT), WINDOW, 3, LIMITS);
    server.step();
    server.answered(Answer::Done);
    assert!(!server.probing());
    assert_eq!(ask(&mut server, HELLO), refused(STATUS_NONE));
    // Une lecture qui dit plus qu'un message ne porte, ou rien.
    for bytes in [0, MAX_CAPSET_BYTES + 1] {
        let mut server = Server::new(Some(CLIENT), WINDOW, 3, LIMITS);
        server.step();
        server.answered(Answer::Info {
            id: CAPSET_VENUS,
            version: 1,
            bytes: 100,
        });
        server.step();
        server.answered(Answer::Capset { bytes });
        assert_eq!(server.capset(), None);
    }
}

#[test]
fn hello_opens_a_session_without_waiting_for_the_card() {
    let (mut server, mut card) = probed();
    assert!(!server.held());
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    // Rien n'a attendu la carte : l'issue se cherche.
    assert_eq!(ask(&mut server, RESULT), PENDING);
    assert_eq!(server.step(), Some(Step::ContextCreate));
    assert_eq!(ask(&mut server, RESULT), PENDING);
    // Une demande à la fois.
    assert_eq!(ask(&mut server, HELLO), refused(STATUS_BUSY));
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BUSY)
    );
    server.answered(card.answer(Step::ContextCreate));
    // L'issue n'est pas encore cherchée : toujours une à la fois.
    assert_eq!(ask(&mut server, HELLO), refused(STATUS_BUSY));
    assert_eq!(
        ask(&mut server, RESULT),
        Action::Greet([STATUS_OK, 160, WINDOW, 0])
    );
    assert!(server.held());
    // Cherchée une fois.
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_BAD_REQUEST));
    assert_eq!(server.step(), None);
}

#[test]
fn a_card_that_refuses_the_context_opens_nothing() {
    let (mut server, mut card) = probed();
    card.refuse.push(|step| *step == Step::ContextCreate);
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_DEVICE));
    assert_eq!(server.refusals(), 1);
    assert!(!server.held());
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BAD_REQUEST)
    );
    // Rien n'est condamné : bonjour se redit.
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    assert!(matches!(ask(&mut server, RESULT), Action::Greet(_)));
}

#[test]
fn only_the_named_client_is_served() {
    let (mut server, _) = greeted();
    for words in [
        HELLO,
        RESULT,
        [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE],
        [OP_BLOB_DESTROY, 0x100, 0, 0],
        [OP_SUBMIT, 0, 0, 0],
        [99, 0, 0, 0],
    ] {
        assert_eq!(
            server.decide(&call(CLIENT + 1, words, 8)),
            refused(STATUS_DENIED)
        );
    }
    // Sans client nommé : personne, pas même l'étiquette 0.
    let mut nobody = Server::new(None, WINDOW, 3, LIMITS);
    Card::venus().pump(&mut nobody);
    for caller in [0, CLIENT] {
        assert_eq!(
            nobody.decide(&call(caller, HELLO, 0)),
            refused(STATUS_DENIED)
        );
    }
    // Un autre protocole.
    let mut other = call(CLIENT, HELLO, 0);
    other.label = LABEL + 1;
    assert_eq!(server.decide(&other), refused(STATUS_BAD_REQUEST));
}

#[test]
fn a_request_that_is_not_of_the_protocol_is_refused() {
    let (mut server, mut card) = greeted();
    let shaped = |words: Words, bytes: u16, handles: u8| Call {
        caller: CLIENT,
        label: LABEL,
        bytes,
        handles,
        words,
    };
    let bad = [
        // Bonjour sans témoin de vie, avec deux, avec des mots ou des octets.
        shaped(HELLO, 0, 0),
        shaped(HELLO, 0, 2),
        shaped([OP_HELLO, 1, 0, 0], 0, 1),
        shaped([OP_HELLO, 0, 0, 1], 0, 1),
        shaped(HELLO, 4, 1),
        // Une poignée là où il n'en faut pas.
        shaped(RESULT, 0, 1),
        shaped([OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE], 0, 1),
        shaped([OP_BLOB_DESTROY, 0x100, 0, 0], 0, 1),
        shaped([OP_SUBMIT, 0, 0, 0], 8, 1),
        shaped([OP_RESULT, 1, 0, 0], 0, 0),
        shaped([OP_RESULT, 0, 0, 1], 0, 0),
        shaped(RESULT, 4, 0),
        // Blob vide, hors pages, sans le drapeau, plus grand que la fenêtre.
        shaped([OP_BLOB_CREATE, 0, 0, FLAG_MAPPABLE], 0, 0),
        shaped([OP_BLOB_CREATE, PAGE + 1, 0, FLAG_MAPPABLE], 0, 0),
        shaped([OP_BLOB_CREATE, PAGE, 0, 0], 0, 0),
        shaped([OP_BLOB_CREATE, PAGE, 0, 3], 0, 0),
        shaped([OP_BLOB_CREATE, WINDOW + PAGE, 0, FLAG_MAPPABLE], 0, 0),
        shaped([OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE], 4, 0),
        shaped([OP_BLOB_DESTROY, 0x100, 1, 0], 0, 0),
        shaped([OP_BLOB_DESTROY, 0x100, 0, 1], 0, 0),
        shaped([OP_BLOB_DESTROY, 0x100, 0, 0], 4, 0),
        // Soumission vide, hors mots entiers, trop longue, avec des mots.
        shaped([OP_SUBMIT, 0, 0, 0], 0, 0),
        shaped([OP_SUBMIT, 0, 0, 0], 6, 0),
        shaped([OP_SUBMIT, 0, 0, 0], MAX_SUBMIT_BYTES + 4, 0),
        shaped([OP_SUBMIT, 1, 0, 0], 8, 0),
        shaped([OP_SUBMIT, 0, 0, 1], 8, 0),
        shaped([0, 0, 0, 0], 0, 0),
        shaped([9, 0, 0, 0], 0, 0),
        // Une offre avec des octets, ou une poignée.
        shaped([OP_BLOB_OFFER, 0x100, pack(8, 8), 32], 4, 0),
        shaped([OP_BLOB_OFFER, 0x100, pack(8, 8), 32], 0, 1),
    ];
    for call in bad {
        assert_eq!(
            server.decide(&call),
            refused(STATUS_BAD_REQUEST),
            "{call:?}"
        );
    }
    card.pump(&mut server);
    assert_eq!(card.take(), []);
    // Un blob de toute la fenêtre a la bonne forme (le budget le refuse).
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, WINDOW, 0, FLAG_MAPPABLE]),
        refused(STATUS_BUSY)
    );
    // Avant bonjour : rien d'autre que bonjour.
    let (mut server, _) = probed();
    for words in [
        [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE],
        [OP_BLOB_DESTROY, 0x100, 0, 0],
        RESULT,
    ] {
        assert_eq!(ask(&mut server, words), refused(STATUS_BAD_REQUEST));
    }
    assert_eq!(
        server.decide(&call(CLIENT, [OP_SUBMIT, 0, 0, 0], 8)),
        refused(STATUS_BAD_REQUEST)
    );
}

#[test]
fn a_blob_is_created_given_to_the_context_mapped_then_granted() {
    let (mut server, mut card) = greeted();
    assert_eq!(
        ask(
            &mut server,
            [OP_BLOB_CREATE, 3 * PAGE, 0xABCD, FLAG_MAPPABLE]
        ),
        Action::Started
    );
    assert_eq!(ask(&mut server, RESULT), PENDING);
    card.pump(&mut server);
    assert_eq!(
        card.take(),
        [
            Step::Create {
                resource: RESOURCE_FIRST,
                blob: 0xABCD,
                bytes: 3 * PAGE
            },
            Step::Attach {
                resource: RESOURCE_FIRST
            },
            Step::Map {
                resource: RESOURCE_FIRST,
                offset: 0
            },
        ]
    );
    // Pas encore confié : il n'est pas « en vie » tant que la poignée
    // n'est pas partie.
    assert_eq!(server.live().count(), 0);
    assert_eq!(
        ask(&mut server, RESULT),
        Action::Grant {
            slot: 0,
            offset: 0,
            bytes: 3 * PAGE,
            // Le mode de cache : les quatre bits bas de ce que dit la carte.
            words: [STATUS_OK, u64::from(RESOURCE_FIRST), 3 * PAGE, 1],
        }
    );
    server.granted(0, true);
    assert_eq!(
        server.live().collect::<Vec<_>>(),
        [(RESOURCE_FIRST, 0, 3 * PAGE)]
    );
    // Dit deux fois, ou d'une autre case : sans effet.
    server.granted(0, false);
    server.granted(5, false);
    server.granted(MAX_BLOBS, true);
    card.pump(&mut server);
    assert_eq!(card.take(), []);
    assert_eq!(server.live().count(), 1);
}

#[test]
fn a_range_is_never_used_again_during_a_session_nor_a_number_ever() {
    let (mut server, mut card) = greeted();
    let (first, at_first) = blob(&mut server, &mut card, 2 * PAGE);
    let (second, at_second) = blob(&mut server, &mut card, PAGE);
    assert_eq!((at_first, at_second), (0, 2 * PAGE));
    destroy(&mut server, &mut card, first);
    // La plage du blob détruit n'est pas redonnée : le client peut en
    // garder la projection.
    let (third, at_third) = blob(&mut server, &mut card, PAGE);
    assert_eq!(at_third, 3 * PAGE);
    assert_eq!([first, second, third], [0x100, 0x101, 0x102]);
    // Tout détruit : tant qu'il reste de la place, les plages d'avant ne
    // servent toujours pas (leurs projections peuvent vivre).
    destroy(&mut server, &mut card, second);
    destroy(&mut server, &mut card, third);
    assert_eq!(blob(&mut server, &mut card, PAGE), (0x103, 4 * PAGE));
    // Bonjour redit par le même client, vivant : ni la fenêtre ni les
    // numéros ne repartent.
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    assert!(matches!(ask(&mut server, RESULT), Action::Greet(_)));
    assert_eq!(blob(&mut server, &mut card, PAGE), (0x104, 5 * PAGE));
    // Témoin de vie mort : c'est une mémoire que le client a choisie, peut-être
    // payée par un autre. La fenêtre ne repart pas.
    server.client_gone();
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    assert!(matches!(ask(&mut server, RESULT), Action::Greet(_)));
    assert_eq!(blob(&mut server, &mut card, PAGE), (0x105, 6 * PAGE));
    // Une session fermée sur un délai n'est pas une mort.
    server.decide(&call(CLIENT, [OP_SUBMIT, 0, 0, 0], 4));
    let step = server.step().unwrap();
    server.expired();
    let answer = card.answer(step);
    server.answered(answer);
    card.pump(&mut server);
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    assert!(matches!(ask(&mut server, RESULT), Action::Greet(_)));
    assert_eq!(blob(&mut server, &mut card, PAGE), (0x106, 7 * PAGE));
}

#[test]
fn a_session_holds_no_more_than_its_budget_and_ranges_no_more_than_the_window() {
    let (mut server, mut card) = greeted();
    let create = [OP_BLOB_CREATE, 16 << 20, 0, FLAG_MAPPABLE];
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(blob(&mut server, &mut card, 16 << 20).0);
    }
    // 64 Mio tenus : plus rien.
    assert_eq!(ask(&mut server, create), refused(STATUS_BUSY));
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BUSY)
    );
    // Détruire rend du budget.
    destroy(&mut server, &mut card, held[0]);
    held[0] = blob(&mut server, &mut card, 16 << 20).0;
    // Huit blobs au plus.
    destroy(&mut server, &mut card, held[1]);
    for _ in 0..5 {
        blob(&mut server, &mut card, PAGE);
    }
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BUSY)
    );
    // Une plage confiée ne ressert pas tant que le client vit, même tout
    // détruit : la fenêtre épuisée le dit, autrement qu'un budget épuisé.
    let small = Limits {
        blobs: 64,
        bytes: 64 << 20,
    };
    let mut server = Server::new(Some(CLIENT), 4 * PAGE, 3, small);
    let mut card = Card::venus();
    card.window = 4 * PAGE;
    card.pump(&mut server);
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    ask(&mut server, RESULT);
    // Le budget est ramené à la fenêtre.
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, 8 * PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BAD_REQUEST)
    );
    let (a, _) = blob(&mut server, &mut card, 3 * PAGE);
    let two = [OP_BLOB_CREATE, 2 * PAGE, 0, FLAG_MAPPABLE];
    // Le budget d'abord : il se libère, lui, en détruisant.
    assert_eq!(ask(&mut server, two), refused(STATUS_BUSY));
    destroy(&mut server, &mut card, a);
    assert_eq!(ask(&mut server, two), refused(STATUS_WINDOW));
    // La dernière page, qui finit avec la fenêtre.
    let (last, at) = blob(&mut server, &mut card, PAGE);
    assert_eq!(at, 3 * PAGE);
    destroy(&mut server, &mut card, last);
    let one = [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE];
    assert_eq!(ask(&mut server, one), refused(STATUS_WINDOW));
    // Ni redire bonjour, ni un témoin de vie mort n'y changent rien.
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    ask(&mut server, RESULT);
    assert_eq!(ask(&mut server, one), refused(STATUS_WINDOW));
    server.client_gone();
    card.pump(&mut server);
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    ask(&mut server, RESULT);
    assert_eq!(ask(&mut server, one), refused(STATUS_WINDOW));
    // Les bornes ne dépassent pas ce que le serveur sait tenir.
    let wide = Limits {
        blobs: 1000,
        bytes: u64::MAX,
    };
    let mut server = Server::new(Some(CLIENT), WINDOW, 3, wide);
    let mut card = Card::venus();
    card.pump(&mut server);
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    ask(&mut server, RESULT);
    for _ in 0..MAX_BLOBS {
        blob(&mut server, &mut card, PAGE);
    }
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BUSY)
    );
}

/// Une étape que la carte refuse, et les commandes attendues alors.
type RefusedAt = (fn(&Step) -> bool, &'static [&'static str]);

#[test]
fn a_blob_the_card_refuses_is_undone_step_by_step() {
    let cases: [RefusedAt; 3] = [
        (|s| matches!(s, Step::Create { .. }), &["create"]),
        (
            |s| matches!(s, Step::Attach { .. }),
            &["create", "attach", "unref"],
        ),
        (
            |s| matches!(s, Step::Map { .. }),
            &["create", "attach", "map", "detach", "unref"],
        ),
    ];
    for (refuse, expected) in cases {
        let (mut server, mut card) = greeted();
        card.refuse.push(refuse);
        assert_eq!(
            ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
            Action::Started
        );
        card.pump(&mut server);
        let names: Vec<&str> = card
            .take()
            .iter()
            .map(|step| match step {
                Step::Create { .. } => "create",
                Step::Attach { .. } => "attach",
                Step::Map { .. } => "map",
                Step::Detach { .. } => "detach",
                Step::Unref { .. } => "unref",
                _ => "?",
            })
            .collect();
        assert_eq!(names, expected);
        assert_eq!(ask(&mut server, RESULT), refused(STATUS_DEVICE));
        assert!(card.created.is_empty() && card.attached.is_empty());
        assert!(!server.broken());
        // La case et le budget sont rendus ; le suivant a un autre numéro.
        let (resource, _) = blob(&mut server, &mut card, 64 << 20);
        assert_eq!(resource, RESOURCE_FIRST + 1);
    }
}

#[test]
fn a_card_that_refuses_to_give_back_condemns_acceleration_for_good() {
    let refusals: [fn(&Step) -> bool; 5] = [
        |s| matches!(s, Step::Unmap { .. }),
        |s| matches!(s, Step::Detach { .. }),
        |s| matches!(s, Step::Unref { .. }),
        |s| matches!(s, Step::ContextDestroy),
        |s| matches!(s, Step::Unmap { .. }),
    ];
    for (rank, refuse) in refusals.into_iter().enumerate() {
        let (mut server, mut card) = greeted();
        let (resource, _) = blob(&mut server, &mut card, PAGE);
        card.refuse.push(refuse);
        if rank == 4 {
            // À la destruction demandée par le client.
            assert_eq!(
                ask(&mut server, [OP_BLOB_DESTROY, u64::from(resource), 0, 0]),
                Action::Started
            );
        } else {
            // À la fermeture de la session d'avant.
            assert_eq!(ask(&mut server, HELLO), Action::Hello);
        }
        card.pump(&mut server);
        assert!(server.broken(), "rang {rank}");
        // La plage n'est redonnée à personne : plus rien n'est servi.
        for words in [
            HELLO,
            RESULT,
            [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE],
            [OP_BLOB_DESTROY, u64::from(resource), 0, 0],
        ] {
            assert_eq!(ask(&mut server, words), refused(STATUS_DEVICE));
        }
        card.take();
        server.client_gone();
        card.pump(&mut server);
        assert_eq!(card.take(), []);
    }
    // Le recul d'une création refusé de même.
    for refuse in [
        (|s| matches!(s, Step::Detach { .. })) as fn(&Step) -> bool,
        |s| matches!(s, Step::Unref { .. }),
    ] {
        let (mut server, mut card) = greeted();
        card.refuse.push(|s| matches!(s, Step::Map { .. }));
        card.refuse.push(refuse);
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]);
        card.pump(&mut server);
        assert!(server.broken());
        assert_eq!(ask(&mut server, RESULT), refused(STATUS_DEVICE));
    }
}

#[test]
fn an_answer_that_is_not_the_commands_condemns_acceleration() {
    let wrong = [
        (HELLO, Answer::Mapped { info: 0 }),
        (
            [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE],
            Answer::Mapped { info: 0 },
        ),
        (
            [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE],
            Answer::Capset { bytes: 4 },
        ),
        (
            [OP_BLOB_DESTROY, 0x100, 0, 0],
            Answer::Info {
                id: 4,
                version: 0,
                bytes: 4,
            },
        ),
    ];
    for (words, answer) in wrong {
        let (mut server, mut card) = greeted();
        blob(&mut server, &mut card, PAGE);
        assert!(matches!(
            ask(&mut server, words),
            Action::Hello | Action::Started
        ));
        assert!(server.step().is_some());
        server.answered(answer);
        assert!(server.broken(), "{words:?}");
        assert_eq!(server.step(), None);
    }
    // Projeter sans dire le mode : pas une réponse de projection.
    let (mut server, mut card) = greeted();
    ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]);
    for _ in 0..2 {
        let step = server.step().unwrap();
        server.answered(card.answer(step));
    }
    assert!(matches!(server.step(), Some(Step::Map { .. })));
    server.answered(Answer::Done);
    assert!(server.broken());
    // Une réponse quand rien n'est parti : ignorée.
    let (mut server, _) = greeted();
    server.answered(Answer::Refused);
    assert!(!server.broken());
    assert_eq!(server.refusals(), 0);
}

#[test]
fn a_blob_is_destroyed_by_its_number_once() {
    let (mut server, mut card) = greeted();
    let (first, _) = blob(&mut server, &mut card, PAGE);
    let (second, _) = blob(&mut server, &mut card, PAGE);
    card.take();
    assert_eq!(
        ask(&mut server, [OP_BLOB_DESTROY, u64::from(second), 0, 0]),
        Action::Started
    );
    assert_eq!(ask(&mut server, RESULT), PENDING);
    card.pump(&mut server);
    assert_eq!(
        card.take(),
        [
            Step::Unmap { resource: second },
            Step::Detach { resource: second },
            Step::Unref { resource: second },
        ]
    );
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_OK));
    assert_eq!(
        server
            .live()
            .map(|(resource, ..)| resource)
            .collect::<Vec<_>>(),
        [first]
    );
    for resource in [u64::from(second), 0, 0x1FF, u64::from(first) | 1 << 32] {
        assert_eq!(
            ask(&mut server, [OP_BLOB_DESTROY, resource, 0, 0]),
            refused(STATUS_NONE)
        );
    }
    // Un blob pas encore confié ne se détruit pas par son numéro.
    ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]);
    card.pump(&mut server);
    let Action::Grant { slot, words, .. } = ask(&mut server, RESULT) else {
        panic!()
    };
    assert_eq!(
        ask(&mut server, [OP_BLOB_DESTROY, words[1], 0, 0]),
        refused(STATUS_NONE)
    );
    // La poignée n'est pas partie : le blob est rendu à la carte.
    card.take();
    server.granted(slot, false);
    card.pump(&mut server);
    assert_eq!(card.take().len(), 3);
    assert_eq!(card.created.len(), 1);
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_BAD_REQUEST));
}

#[test]
fn a_submission_is_relayed_and_its_fate_told() {
    let (mut server, mut card) = greeted();
    assert_eq!(
        server.decide(&call(CLIENT, [OP_SUBMIT, 0, 0, 0], 64)),
        Action::Submit { bytes: 64 }
    );
    assert_eq!(
        server.decide(&call(CLIENT, [OP_SUBMIT, 0, 0, 0], 8)),
        refused(STATUS_BUSY)
    );
    card.pump(&mut server);
    assert_eq!(card.take(), [Step::Submit { bytes: 64 }]);
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_OK));
    // À la limite, et refusée par la carte.
    card.refuse.push(|_| true);
    assert_eq!(
        server.decide(&call(CLIENT, [OP_SUBMIT, 0, 0, 0], MAX_SUBMIT_BYTES)),
        Action::Submit {
            bytes: MAX_SUBMIT_BYTES
        }
    );
    card.pump(&mut server);
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_DEVICE));
    assert!(!server.broken());
    assert_eq!(card.submitted, [64]);
}

#[test]
fn hello_said_again_gives_back_everything_first() {
    let (mut server, mut card) = greeted();
    let (first, _) = blob(&mut server, &mut card, PAGE);
    let (second, _) = blob(&mut server, &mut card, 2 * PAGE);
    // Un troisième, créé chez l'hôte mais jamais cherché.
    ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]);
    card.pump(&mut server);
    assert_eq!(ask(&mut server, RESULT).clone(), ask_grant(&card));
    card.take();
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    assert_eq!(ask(&mut server, RESULT), PENDING);
    card.pump(&mut server);
    let steps = card.take();
    assert_eq!(steps.len(), 3 * 3 + 2);
    assert_eq!(steps[0], Step::Unmap { resource: first });
    assert_eq!(steps[3], Step::Unmap { resource: second });
    assert_eq!(steps[9..], [Step::ContextDestroy, Step::ContextCreate]);
    assert!(card.created.is_empty() && card.context);
    assert_eq!(
        ask(&mut server, RESULT),
        Action::Greet([STATUS_OK, 160, WINDOW, 0])
    );
    assert_eq!(server.live().count(), 0);
}

/// L'issue attendue du troisième blob de l'essai ci-dessus.
fn ask_grant(card: &Card) -> Action {
    let (resource, (offset, bytes)) = card.mapped.iter().next_back().unwrap();
    Action::Grant {
        slot: 2,
        offset: *offset,
        bytes: *bytes,
        words: [STATUS_OK, u64::from(*resource), *bytes, 1],
    }
}

#[test]
fn a_dead_client_leaves_nothing_at_the_card() {
    // Mort au repos, avec des blobs.
    let (mut server, mut card) = greeted();
    blob(&mut server, &mut card, PAGE);
    blob(&mut server, &mut card, PAGE);
    card.take();
    server.client_gone();
    card.pump(&mut server);
    assert_eq!(card.take().len(), 7);
    assert!(card.created.is_empty() && !card.context);
    assert!(!server.held());
    // La session est fermée : rien d'autre que bonjour.
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_BAD_REQUEST));
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        refused(STATUS_BAD_REQUEST)
    );
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    assert!(matches!(ask(&mut server, RESULT), Action::Greet(_)));

    // Mort pendant une création : elle finit, puis tout est rendu ; son
    // issue n'est donnée à personne.
    let (mut server, mut card) = greeted();
    ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]);
    let step = server.step().unwrap();
    server.client_gone();
    server.answered(card.answer(step));
    // Le client relancé attend la fin de la fermeture.
    assert_eq!(ask(&mut server, HELLO), refused(STATUS_BUSY));
    card.pump(&mut server);
    assert!(card.created.is_empty() && !card.context);
    assert!(!server.held());
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_BAD_REQUEST));

    // Mort pendant bonjour : le contexte créé est détruit.
    let (mut server, mut card) = probed();
    ask(&mut server, HELLO);
    let step = server.step().unwrap();
    server.client_gone();
    server.answered(card.answer(step));
    card.pump(&mut server);
    assert!(!card.context);
    assert!(!server.held());
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_BAD_REQUEST));

    // Mort avec une issue non cherchée : le blob prêt est rendu aussi.
    let (mut server, mut card) = greeted();
    ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]);
    card.pump(&mut server);
    server.client_gone();
    card.pump(&mut server);
    assert!(card.created.is_empty() && !card.context);

    // Mort sans session : rien à faire.
    let (mut server, mut card) = probed();
    server.client_gone();
    card.pump(&mut server);
    assert_eq!(card.take(), []);
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
}

#[test]
fn a_range_nobody_was_given_is_used_again() {
    let (mut server, mut card) = greeted();
    let (_, at) = blob(&mut server, &mut card, 2 * PAGE);
    assert_eq!(at, 0);
    // Refusée par la carte, à chacune des trois étapes.
    let stages: [fn(&Step) -> bool; 3] = [
        |step| matches!(step, Step::Create { .. }),
        |step| matches!(step, Step::Attach { .. }),
        |step| matches!(step, Step::Map { .. }),
    ];
    for stage in stages {
        card.refuse.push(stage);
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]);
        card.pump(&mut server);
        assert_eq!(ask(&mut server, RESULT), refused(STATUS_DEVICE));
    }
    // Créée, mais la poignée n'est pas partie.
    ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]);
    card.pump(&mut server);
    let Action::Grant { slot, offset, .. } = ask(&mut server, RESULT) else {
        panic!("création non confiée");
    };
    assert_eq!(offset, 2 * PAGE);
    server.granted(slot, false);
    card.pump(&mut server);
    let (third, at) = blob(&mut server, &mut card, PAGE);
    assert_eq!(at, 2 * PAGE);
    // Confiée une fois, elle ne revient pas.
    destroy(&mut server, &mut card, third);
    assert_eq!(blob(&mut server, &mut card, PAGE).1, 3 * PAGE);
}

#[test]
fn a_silent_batch_is_forgiven_only_while_an_accelerated_command_may_hold_it() {
    const S: u64 = 1_000_000_000;
    // Sans commande accélérée devant lui : une seconde, comme toujours.
    assert_eq!(silence(0, false), Silence::Wait { until: S });
    assert_eq!(silence(S, false), Silence::Wait { until: S });
    assert_eq!(silence(S + 1, false), Silence::Dead);
    // Avec : la session est de trop dès une seconde, la carte à dix.
    assert_eq!(silence(S, true), Silence::Wait { until: S });
    assert_eq!(silence(S + 1, true), Silence::Held { until: 10 * S });
    assert_eq!(silence(10 * S, true), Silence::Held { until: 10 * S });
    assert_eq!(silence(10 * S + 1, true), Silence::Dead);
    assert_eq!(silence(u64::MAX, true), Silence::Dead);
}

#[test]
fn a_driver_started_again_rests_acceleration_longer_than_its_supervisor_counts() {
    // Premier départ : tout de suite.
    assert_eq!(opening(0, 5), 5);
    // Relancé : une minute, deux fois la fenêtre de `restart = 5/30s`.
    assert_eq!(opening(1, 5), 60_000_000_005);
    assert_eq!(opening(u64::MAX, 0), 60_000_000_000);
    assert_eq!(opening(1, u64::MAX), u64::MAX);
}

#[test]
fn a_command_the_card_never_answers_costs_the_session_only() {
    let (mut server, mut card) = greeted();
    let (kept, _) = blob(&mut server, &mut card, PAGE);
    card.take();
    assert_eq!(
        server.decide(&call(CLIENT, [OP_SUBMIT, 0, 0, 0], 8)),
        Action::Submit { bytes: 8 }
    );
    let step = server.step().unwrap();
    // Sans commande partie, un délai n'a pas de sens ; ici il en a un.
    server.expired();
    assert!(server.stuck() && server.flying());
    // La session est condamnée : le client l'apprend à sa prochaine
    // demande, quelle qu'elle soit ; plus rien ne part.
    for words in [
        RESULT,
        HELLO,
        [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE],
        [OP_BLOB_DESTROY, u64::from(kept), 0, 0],
    ] {
        assert_eq!(ask(&mut server, words), refused(STATUS_DEVICE));
    }
    assert_eq!(server.step(), None);
    server.expired();
    // La réponse vient enfin : tout ce que la session tenait est rendu.
    server.answered(card.answer(step));
    assert!(!server.stuck());
    card.pump(&mut server);
    assert_eq!(card.take().len(), 1 + 3 + 1);
    assert!(card.created.is_empty() && !card.context);
    assert!(!server.held() && !server.broken());
    // L'issue de la soumission n'est plus due ; bonjour est permis.
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_BAD_REQUEST));
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    assert!(matches!(ask(&mut server, RESULT), Action::Greet(_)));

    // Un délai sans rien de parti : sans effet.
    let (mut server, _) = greeted();
    server.expired();
    assert!(!server.stuck());
    assert_eq!(
        ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]),
        Action::Started
    );

    // Une création coupée par le délai : la réponse tardive la laisse
    // finir, puis le blob est rendu.
    let (mut server, mut card) = greeted();
    ask(&mut server, [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE]);
    let step = server.step().unwrap();
    server.expired();
    server.answered(card.answer(step));
    card.pump(&mut server);
    assert!(card.created.is_empty() && !card.context);
    assert_eq!(card.ever.len(), 1);
    assert!(!server.held());
}

#[test]
fn a_slow_capset_only_delays_acceleration() {
    let mut server = Server::new(Some(CLIENT), WINDOW, 3, LIMITS);
    let mut card = Card::venus();
    let step = server.step().unwrap();
    server.expired();
    assert!(server.stuck());
    // Pas d'accélération pour l'instant : « plus tard », pas « jamais »,
    // et rien n'est cassé.
    assert_eq!(ask(&mut server, HELLO), refused(STATUS_BUSY));
    assert!(!server.broken());
    // La réponse tardive : la recherche reprend où elle en était.
    server.answered(card.answer(step));
    assert!(!server.stuck());
    card.pump(&mut server);
    assert_eq!(server.capset(), Some((3, 160)));
    assert_eq!(card.take().len(), 3);
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
}

#[test]
fn a_hostile_client_and_a_slow_card_never_break_the_window() {
    campaign("accel-fenetre", |rng| {
        let window = (1 + rng.below(64)) * PAGE;
        let limits = Limits {
            blobs: 1 + rng.below(12) as usize,
            bytes: (1 + rng.below(80)) * PAGE,
        };
        let mut server = Server::new(Some(CLIENT), window, 2, limits);
        let mut card = Card::venus();
        card.window = window;
        // La commande partie, que la carte n'a pas encore vue.
        let mut flying: Option<Step> = None;
        let mut seen: Vec<u64> = Vec::new();
        for _ in 0..300 {
            match rng.below(16) {
                0..=4 => {
                    let words = [
                        OP_BLOB_CREATE,
                        rng.below(12) * PAGE,
                        rng.next_u64(),
                        FLAG_MAPPABLE,
                    ];
                    ask(&mut server, words);
                }
                5..=6 => {
                    let known = seen.len() as u64;
                    let resource = if known != 0 && rng.below(4) != 0 {
                        seen[rng.below(known) as usize]
                    } else {
                        rng.below(0x200)
                    };
                    ask(&mut server, [OP_BLOB_DESTROY, resource, 0, 0]);
                }
                7 => {
                    ask(&mut server, HELLO);
                }
                8..=11 => match ask(&mut server, RESULT) {
                    Action::Grant {
                        slot,
                        offset,
                        bytes,
                        words,
                    } => {
                        // Ce qui est confié est ce que l'hôte projette là.
                        let resource = words[1] as u32;
                        assert_eq!(card.mapped.get(&resource), Some(&(offset, bytes)));
                        assert!(offset + bytes <= window);
                        seen.push(words[1]);
                        let given = rng.below(6) != 0;
                        if given {
                            card.given(offset, bytes);
                        }
                        server.granted(slot, given);
                    }
                    Action::Greet(words) => assert_eq!(words, [STATUS_OK, 160, window, 0]),
                    Action::Reply(_) => {}
                    other => panic!("issue impossible : {other:?}"),
                },
                12 => {
                    server.decide(&call(
                        CLIENT,
                        [OP_SUBMIT, 0, 0, 0],
                        4 * rng.below(70) as u16,
                    ));
                }
                13 if rng.below(2) == 0 && !seen.is_empty() => {
                    let resource = seen[rng.below(seen.len() as u64) as usize];
                    let (width, height) = (rng.below(70) as u32, rng.below(300) as u32);
                    let words = [OP_BLOB_OFFER, resource, pack(width, height), 256];
                    if ask(&mut server, words) == refused(STATUS_OK) {
                        assert!(server.offered(resource as u32).is_some());
                    }
                }
                13 => {
                    let words = [rng.below(8), rng.next_u64(), rng.below(3), rng.below(3)];
                    server.decide(&call(CLIENT, words, rng.below(3) as u16));
                }
                14 => match rng.below(4) {
                    0 => server.client_gone(),
                    1 => server.expired(),
                    _ => {}
                },
                _ => {
                    if rng.below(8) == 0 {
                        card.refuse.push(|_| true);
                    }
                }
            }
            // La carte avance, ou pas.
            for _ in 0..rng.below(4) {
                if flying.is_none() {
                    flying = server.step();
                }
                assert_eq!(server.flying(), flying.is_some());
                if rng.below(5) != 0
                    && let Some(step) = flying.take()
                {
                    let answer = card.answer(step);
                    server.answered(answer);
                }
            }
            // Ce que le client tient est projeté chez l'hôte, sans
            // recouvrement, dans la fenêtre et dans le budget.
            let live: Vec<_> = server.live().collect();
            for (resource, offset, bytes) in &live {
                assert_eq!(card.mapped.get(resource), Some(&(*offset, *bytes)));
            }
            // Une offre porte toujours sur un blob que le client tient, et
            // l'image tient dedans.
            for resource in &seen {
                if let Some(offer) = server.offered(*resource as u32) {
                    let (_, _, bytes) = live.iter().find(|(r, ..)| r == &offer.resource).unwrap();
                    assert!(u64::from(offer.stride) * u64::from(offer.height) <= *bytes);
                    assert!(offer.width != 0 && offer.width * 4 <= offer.stride);
                }
            }
            let held: u64 = card.mapped.values().map(|(_, bytes)| bytes).sum();
            assert!(held <= limits.bytes.min(window));
            assert!(card.mapped.len() <= limits.blobs);
            for (offset, bytes) in card.mapped.values() {
                assert!(offset + bytes <= window);
            }
            if server.broken() {
                assert_eq!(server.step(), None);
            }
        }
        // À la fin, un client mort ne laisse rien, sauf carte condamnée.
        if let Some(step) = flying.take() {
            let answer = card.answer(step);
            server.answered(answer);
        }
        card.refuse.clear();
        server.client_gone();
        card.pump(&mut server);
        if !server.broken() {
            assert!(
                card.created.is_empty() && !card.context,
                "restes chez l'hôte"
            );
            assert!(!server.held());
        }
    });
}

const fn pack(low: u32, high: u32) -> u64 {
    low as u64 | (high as u64) << 32
}

#[test]
fn a_blob_is_offered_to_the_screen_only_if_the_image_fits_in_it() {
    let (mut server, mut card) = greeted();
    let (resource, _) = blob(&mut server, &mut card, 4 * PAGE);
    let offer = |resource: u32, width, height, stride| {
        [
            OP_BLOB_OFFER,
            u64::from(resource),
            pack(width, height),
            stride,
        ]
    };
    assert_eq!(server.offered(resource), None);
    // 64 × 64 pixels, 256 octets par ligne : les quatre pages exactement.
    for bad in [
        offer(resource, 0, 64, 256),
        offer(resource, 64, 0, 256),
        offer(resource, 64, 65, 256),
        offer(resource, 65, 64, 256),
        offer(resource, 63, 64, 255),
        offer(resource, 64, 64, 256 | 1 << 32),
        offer(resource, 1, 16_385, 4),
        offer(resource, 16_385, 1, 1 << 17),
    ] {
        assert_eq!(
            ask(&mut server, bad),
            refused(STATUS_BAD_REQUEST),
            "{bad:?}"
        );
        assert_eq!(server.offered(resource), None);
    }
    assert_eq!(
        ask(&mut server, offer(resource + 1, 64, 64, 256)),
        refused(STATUS_NONE)
    );
    // Une image qui tient : dite aussitôt, sans rien demander à la carte.
    assert_eq!(
        ask(&mut server, offer(resource, 64, 64, 256)),
        refused(STATUS_OK)
    );
    assert_eq!(server.step(), None);
    assert_eq!(
        server.offered(resource),
        Some(Offer {
            resource,
            width: 64,
            height: 64,
            stride: 256
        })
    );
    assert_eq!(server.offered(resource + 1), None);
    // Une offre ne se change pas ; redite, elle est la même.
    assert_eq!(
        ask(&mut server, offer(resource, 60, 60, 256)),
        refused(STATUS_BAD_REQUEST)
    );
    assert_eq!(server.offered(resource).map(|o| o.width), Some(64));
    assert_eq!(
        ask(&mut server, offer(resource, 64, 64, 256)),
        refused(STATUS_OK)
    );
}

/// M2 : une image reprise par le moteur ne se montre plus, tant qu'il ne l'a
/// pas remise ; ce qui est déjà à l'écran (une copie) y reste.
#[test]
fn an_image_taken_back_is_not_shown_until_handed_again() {
    let (mut server, mut card) = greeted();
    let (resource, _) = blob(&mut server, &mut card, PAGE);
    let (other, _) = blob(&mut server, &mut card, PAGE);
    let offer = |resource: u32, side| [OP_BLOB_OFFER, u64::from(resource), pack(side, side), 32];
    let take = |resource: u32| [OP_BLOB_TAKE, u64::from(resource), 0, 0];
    // Jamais offerte : rien à reprendre.
    assert_eq!(
        ask(&mut server, take(resource)),
        refused(STATUS_BAD_REQUEST)
    );
    assert_eq!(ask(&mut server, take(0x999)), refused(STATUS_NONE));
    for id in [resource, other] {
        assert_eq!(ask(&mut server, offer(id, 8)), refused(STATUS_OK));
    }
    assert_eq!(server.showable(resource).ok(), server.offered(resource));
    // Reprise, aussitôt et sans la carte ; redite, sans effet.
    for _ in 0..2 {
        assert_eq!(ask(&mut server, take(resource)), refused(STATUS_OK));
        assert_eq!(server.step(), None);
        // Reprise, pas finie : le détenteur de l'écran sait la différence.
        assert_eq!(server.showable(resource), Err(STATUS_BLOB_TAKEN));
        assert!(server.offered(resource).is_some(), "la copie montrée finit");
        assert!(server.showable(other).is_ok());
        assert_eq!(server.showable(0x999), Err(STATUS_NO_BLOB));
    }
    // Une remise d'une autre forme est refusée et ne remet rien.
    assert_eq!(
        ask(&mut server, offer(resource, 4)),
        refused(STATUS_BAD_REQUEST)
    );
    assert_eq!(server.showable(resource), Err(STATUS_BLOB_TAKEN));
    assert_eq!(ask(&mut server, offer(resource, 8)), refused(STATUS_OK));
    assert!(server.showable(resource).is_ok());
    // La forme de la demande, et la session d'abord.
    for bad in [
        [OP_BLOB_TAKE, u64::from(resource), 1, 0],
        [OP_BLOB_TAKE, u64::from(resource), 0, 1],
    ] {
        assert_eq!(ask(&mut server, bad), refused(STATUS_BAD_REQUEST));
    }
    assert!(server.showable(resource).is_ok());
    server.client_gone();
    assert_eq!(server.showable(resource), Err(STATUS_NO_BLOB));
    assert_eq!(
        ask(&mut server, take(resource)),
        refused(STATUS_BAD_REQUEST)
    );
}

/// Un client qui n'a plus rien à rendre ferme sa session : tout est repris,
/// le contexte aussi, et aucun autre n'est créé.
#[test]
fn a_farewell_gives_everything_back_and_opens_nothing() {
    let (mut server, mut card) = greeted();
    blob(&mut server, &mut card, PAGE);
    blob(&mut server, &mut card, PAGE);
    assert!(!server.at_rest());
    card.take();
    assert_eq!(ask(&mut server, BYE), Action::Started);
    assert_eq!(ask(&mut server, RESULT), PENDING);
    assert_eq!(ask(&mut server, HELLO), refused(STATUS_BUSY));
    card.pump(&mut server);
    assert!(!card.context && card.created.is_empty() && !server.held());
    assert!(!card.take().contains(&Step::ContextCreate));
    // L'issue pas encore cherchée : le témoin de vie sert encore.
    assert!(!server.at_rest());
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_OK));
    assert!(server.at_rest());
    let create = [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE];
    assert_eq!(ask(&mut server, create), refused(STATUS_BAD_REQUEST));
    // Redit sans rien tenir : bon, sans rien demander à la carte.
    assert_eq!(ask(&mut server, BYE), Action::Started);
    card.pump(&mut server);
    assert_eq!(card.take(), []);
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_OK));
    // La session suivante s'ouvre ; ses plages ne resservent pas.
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    card.pump(&mut server);
    assert!(matches!(ask(&mut server, RESULT), Action::Greet(_)));
    assert_eq!(blob(&mut server, &mut card, PAGE).1, 2 * PAGE);
    // Mort avant d'avoir cherché l'issue : le suivant n'attend pas.
    assert_eq!(ask(&mut server, BYE), Action::Started);
    server.client_gone();
    card.pump(&mut server);
    assert!(server.at_rest());
    assert_eq!(ask(&mut server, HELLO), Action::Hello);
    // La forme.
    assert_eq!(
        ask(&mut server, [OP_BYE, 1, 0, 0]),
        refused(STATUS_BAD_REQUEST)
    );
    // La carte refuse de rendre : jamais dit bon.
    let (mut server, mut card) = greeted();
    card.refuse
        .push(|step| matches!(step, Step::ContextDestroy));
    assert_eq!(ask(&mut server, BYE), Action::Started);
    card.pump(&mut server);
    assert_eq!(ask(&mut server, RESULT), refused(STATUS_DEVICE));
}

#[test]
fn an_offer_ends_before_its_blob_leaves_the_window() {
    let offer = |server: &mut Server, resource: u32| {
        let words = [OP_BLOB_OFFER, u64::from(resource), pack(8, 8), 32];
        assert_eq!(ask(server, words), refused(STATUS_OK));
    };
    // Détruit par le client.
    let (mut server, mut card) = greeted();
    let (resource, _) = blob(&mut server, &mut card, PAGE);
    offer(&mut server, resource);
    ask(&mut server, [OP_BLOB_DESTROY, u64::from(resource), 0, 0]);
    assert_eq!(server.offered(resource), None);
    assert_eq!(server.step(), Some(Step::Unmap { resource }));
    // Client mort, bonjour redit, commande sans réponse : avant que rien
    // ne parte à la carte.
    for end in [
        (|server: &mut Server| server.client_gone()) as fn(&mut Server),
        |server| {
            ask(server, HELLO);
        },
        |server| {
            server.decide(&call(CLIENT, [OP_SUBMIT, 0, 0, 0], 4));
            server.step();
            server.expired();
        },
    ] {
        let (mut server, mut card) = greeted();
        let (resource, _) = blob(&mut server, &mut card, PAGE);
        offer(&mut server, resource);
        end(&mut server);
        assert_eq!(server.offered(resource), None);
    }
}

/// Le tour de l'accélération : la carte, et ce que l'écran montre.
#[derive(Default)]
struct Turn {
    /// Réponse venue, pas encore prise.
    landed: Option<Answer>,
    /// Réponse qui viendra pendant le prochain lot de l'écran.
    during: Option<Answer>,
    /// Ce lot attendra trop.
    slow: bool,
    overran: bool,
    late: bool,
    shown: Option<u32>,
    sent: Vec<Step>,
}

impl Duty for Turn {
    type Error = ();

    fn hear(&mut self) -> Result<Option<Answer>, ()> {
        Ok(self.landed.take())
    }

    fn overran(&mut self) -> bool {
        std::mem::take(&mut self.overran)
    }

    fn late(&self) -> bool {
        self.late
    }

    fn retire(&mut self, server: &Server) -> Result<(), ()> {
        if self
            .shown
            .is_some_and(|name| server.offered(name).is_none())
        {
            self.shown = None;
            self.landed = self.landed.take().or(self.during.take());
            self.overran |= std::mem::take(&mut self.slow);
        }
        Ok(())
    }

    fn send(&mut self, step: Step) -> Result<(), ()> {
        if let (Some(shown), Step::Unmap { resource }) = (self.shown, step) {
            assert_ne!(shown, resource, "rendu à la carte, encore montré");
        }
        self.sent.push(step);
        // Un délai neuf pour elle.
        self.late = false;
        Ok(())
    }
}

/// Une image offerte et montrée, et une soumission partie.
fn showing() -> (Server, Turn) {
    let (mut server, mut card) = greeted();
    let (resource, _) = blob(&mut server, &mut card, PAGE);
    let offer = [OP_BLOB_OFFER, u64::from(resource), pack(8, 8), 32];
    assert_eq!(ask(&mut server, offer), refused(STATUS_OK));
    server.decide(&call(CLIENT, [OP_SUBMIT, 0, 0, 0], 4));
    let mut turn = Turn {
        shown: Some(resource),
        ..Turn::default()
    };
    pump(&mut server, &mut turn).unwrap();
    assert_eq!(turn.sent, [Step::Submit { bytes: 4 }]);
    assert_eq!(turn.shown, Some(resource));
    turn.sent.clear();
    (server, turn)
}

/// Une session fermée sur son délai, ou parce que l'écran attendait, retire
/// l'image dans le même tour : le pilote peut dormir ensuite.
#[test]
fn the_turn_that_closes_a_session_takes_its_image_off_the_screen() {
    let (mut server, mut turn) = showing();
    turn.late = true;
    pump(&mut server, &mut turn).unwrap();
    assert!(server.stuck());
    assert_eq!(turn.shown, None, "offre finie, image encore montrée");
    let (mut server, mut turn) = showing();
    turn.overran = true;
    pump(&mut server, &mut turn).unwrap();
    assert!(server.stuck());
    assert_eq!(turn.shown, None, "offre finie, image encore montrée");
}

/// Ce qui arrive pendant le retrait est pris dans le même tour : une réponse
/// déjà là ne réveillerait plus personne.
#[test]
fn an_answer_that_lands_while_the_image_leaves_is_taken_at_once() {
    let (mut server, mut turn) = showing();
    turn.late = true;
    turn.during = Some(Answer::Done);
    pump(&mut server, &mut turn).unwrap();
    assert!(!server.stuck());
    assert!(matches!(turn.sent[..], [Step::Unmap { .. }]));
    // De même une condamnation, dite pendant le retrait.
    let (mut server, mut turn) = showing();
    server.client_gone();
    turn.slow = true;
    pump(&mut server, &mut turn).unwrap();
    assert!(server.stuck());
}
