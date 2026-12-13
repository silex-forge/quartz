//! virtio-input : la file des événements face à un périphérique simulé,
//! et le décodeur sous un flux hostile.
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

use std::collections::BTreeSet;

use quartz_banc::virtio::{Device, Memory};
use quartz_essai::{XorShift, campaign, guided};
use quartz_virtio::{Layout, Queue};
use quartz_virtio_input::{
    AbsRange, Button, Decoder, Error, EventQueue, Key, Output, Pointer, RawEvent, Transition,
};

const AREA: u64 = 0x0020_0000;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const KEY_A: u16 = 30;
const KEY_LEFTSHIFT: u16 = 42;
const BTN_LEFT: u16 = 0x110;

fn event(kind: u16, code: u16, value: u32) -> RawEvent {
    RawEvent { kind, code, value }
}

fn bytes(event: RawEvent) -> [u8; 8] {
    let mut bytes = [0_u8; 8];
    bytes[..2].copy_from_slice(&event.kind.to_le_bytes());
    bytes[2..4].copy_from_slice(&event.code.to_le_bytes());
    bytes[4..].copy_from_slice(&event.value.to_le_bytes());
    bytes
}

// --- File des événements ---------------------------------------------------

struct Bench {
    events: EventQueue<8>,
    ring: Memory,
    area: Memory,
    device: Device,
    /// Tampons offerts et pas encore remplis : (tête, adresse).
    offered: Vec<(u16, u64)>,
}

impl Bench {
    fn new(event_index: bool) -> Self {
        let layout = Layout::new(8).unwrap();
        let mut ring = Memory::new(&layout);
        let mut queue = Queue::<8>::new(8, event_index).unwrap();
        queue.initialize(&mut ring).unwrap();
        let mut bench = Self {
            events: EventQueue::new(queue, AREA),
            ring,
            area: Memory {
                bytes: vec![0xEE; EventQueue::<8>::area_bytes() as usize],
                failing: false,
                stores: 0,
            },
            device: Device::new(&layout),
            offered: Vec::new(),
        };
        bench.events.fill(&mut bench.ring).unwrap();
        bench
    }

    /// Le périphérique prend connaissance des tampons offerts.
    fn collect(&mut self) {
        while let Some(taken) = self.device.take(&self.ring) {
            assert_eq!(taken.buffers.len(), 1);
            let buffer = taken.buffers[0];
            assert!(buffer.writable && buffer.len == 8);
            assert!(buffer.address >= AREA && buffer.address + 8 <= AREA + 64);
            assert_eq!((buffer.address - AREA) % 8, 0);
            self.offered.push((taken.head, buffer.address));
        }
        // Comme un périphérique réel : il dit jusqu'où il a lu l'anneau
        // (`avail_event`), et veut être prévenu de la suite.
        let seen = self.device.available_index(&self.ring);
        self.device.set_available_event(&mut self.ring, seen);
    }

    /// Le périphérique écrit un événement dans le plus ancien tampon.
    fn inject(&mut self, event: RawEvent) {
        self.collect();
        let (head, address) = self.offered.remove(0);
        let at = (address - AREA) as usize;
        self.area.bytes[at..at + 8].copy_from_slice(&bytes(event));
        self.device.complete(&mut self.ring, head, 8);
    }

    fn next(&mut self) -> Result<Option<RawEvent>, Error> {
        self.events.next(&mut self.ring, &self.area)
    }
}

#[test]
fn every_buffer_is_offered_once_at_its_own_address() {
    let mut bench = Bench::new(false);
    bench.collect();
    let addresses: BTreeSet<u64> = bench.offered.iter().map(|&(_, address)| address).collect();
    assert_eq!(addresses.len(), 8);
    assert_eq!(bench.events.needs_notification(&mut bench.ring), Ok(true));
    assert_eq!(bench.next(), Ok(None));
}

#[test]
fn an_event_is_copied_and_its_buffer_offered_again() {
    let mut bench = Bench::new(false);
    let press = event(EV_KEY, KEY_A, 1);
    bench.inject(press);
    assert_eq!(bench.next(), Ok(Some(press)));
    assert_eq!(bench.next(), Ok(None));
    // Vingt événements sur huit tampons : chacun revient au périphérique.
    for value in 0..20 {
        let moved = event(EV_REL, 0, value);
        bench.inject(moved);
        assert_eq!(bench.next(), Ok(Some(moved)));
    }
    bench.collect();
    assert_eq!(bench.offered.len(), 8);
}

#[test]
fn a_batch_of_events_is_announced_once() {
    for event_index in [false, true] {
        let mut bench = Bench::new(event_index);
        bench.events.needs_notification(&mut bench.ring).unwrap();
        for value in 0..5 {
            bench.inject(event(EV_REL, 1, value));
        }
        for value in 0..5 {
            assert_eq!(bench.next(), Ok(Some(event(EV_REL, 1, value))));
        }
        assert_eq!(bench.next(), Ok(None));
        assert_eq!(bench.events.needs_notification(&mut bench.ring), Ok(true));
        assert_eq!(bench.events.needs_notification(&mut bench.ring), Ok(false));
    }
}

#[test]
fn a_buffer_returned_without_exactly_one_event_breaks_the_queue() {
    for written in [0, 1, 7] {
        let mut bench = Bench::new(false);
        bench.collect();
        let (head, _) = bench.offered[0];
        bench.device.complete(&mut bench.ring, head, written);
        assert_eq!(bench.next(), Err(Error::Device), "{written}");
        assert!(bench.events.is_broken());
        let stores = bench.ring.stores;
        assert_eq!(bench.next(), Err(Error::Broken));
        assert_eq!(bench.events.fill(&mut bench.ring), Err(Error::Broken));
        assert_eq!(
            bench.events.needs_notification(&mut bench.ring),
            Err(Error::Broken)
        );
        assert_eq!(
            bench.events.set_interrupts(&mut bench.ring, true),
            Err(Error::Broken)
        );
        assert_eq!(bench.ring.stores, stores);
    }
    // Plus que le tampon : la file le voit avant.
    let mut bench = Bench::new(false);
    bench.collect();
    let (head, _) = bench.offered[0];
    bench.device.complete(&mut bench.ring, head, 9);
    assert_eq!(
        bench.next(),
        Err(Error::Queue(quartz_virtio::Error::UsedLength))
    );
}

#[test]
fn a_refused_area_breaks_the_queue() {
    let mut bench = Bench::new(false);
    bench.inject(event(EV_KEY, KEY_A, 1));
    bench.area.failing = true;
    assert_eq!(
        bench.next(),
        Err(Error::Queue(quartz_virtio::Error::Memory))
    );
    assert!(bench.events.is_broken());
}

// --- Décodeur ---------------------------------------------------------------

fn key(key: Key, transition: Transition) -> Output {
    Output::Key { key, transition }
}

#[test]
fn key_press_repeat_and_release() {
    let mut decoder = Decoder::new();
    assert_eq!(
        decoder.feed(event(EV_KEY, KEY_A, 1)),
        key(Key::A, Transition::Pressed)
    );
    assert_eq!(
        decoder.feed(event(EV_KEY, KEY_A, 2)),
        key(Key::A, Transition::Repeated)
    );
    // Un second appui sans relâchement est une répétition : une touche
    // n'est jamais annoncée enfoncée deux fois.
    assert_eq!(
        decoder.feed(event(EV_KEY, KEY_A, 1)),
        key(Key::A, Transition::Repeated)
    );
    assert_eq!(
        decoder.feed(event(EV_KEY, KEY_LEFTSHIFT, 1)),
        key(Key::LEFT_SHIFT, Transition::Pressed)
    );
    assert_eq!(
        decoder.pressed().collect::<Vec<_>>(),
        [Key::A, Key::LEFT_SHIFT]
    );
    assert_eq!(
        decoder.feed(event(EV_KEY, KEY_A, 0)),
        key(Key::A, Transition::Released)
    );
    assert!(!decoder.is_pressed(Key::A));
    assert_eq!(decoder.anomalies(), 0);
}

#[test]
fn what_makes_no_sense_is_counted_and_ignored() {
    let mut decoder = Decoder::new();
    for bad in [
        event(EV_KEY, KEY_A, 0),         // relâchement sans appui
        event(EV_KEY, KEY_A, 3),         // valeur inconnue
        event(EV_KEY, 240, 1),           // touche non traduite
        event(EV_KEY, BTN_LEFT, 0),      // bouton relâché sans appui
        event(EV_KEY, BTN_LEFT, 7),      // valeur inconnue
        event(EV_REL, 9, 1),             // axe inconnu
        event(EV_ABS, 0, 100),           // axe absolu sans étendue
        event(EV_SYN, 1, 0),             // synchronisation inconnue
        event(0x11, 0, 1),               // type inconnu (voyants)
        event(0xFFFF, 0xFFFF, u32::MAX), // n'importe quoi
    ] {
        assert_eq!(decoder.feed(bad), Output::None, "{bad:?}");
    }
    assert_eq!(decoder.anomalies(), 10);
    assert!(decoder.pressed().next().is_none());
    assert_eq!(decoder.feed(event(EV_SYN, 0, 0)), Output::None);
}

#[test]
fn buttons_are_reported_once_per_change() {
    let mut decoder = Decoder::new();
    let left = |pressed| Output::Button {
        button: Button::Left,
        pressed,
    };
    assert_eq!(decoder.feed(event(EV_KEY, BTN_LEFT, 1)), left(true));
    assert_eq!(decoder.feed(event(EV_KEY, BTN_LEFT, 1)), Output::None);
    assert_eq!(decoder.feed(event(EV_KEY, BTN_LEFT, 2)), Output::None);
    assert!(decoder.is_button_pressed(Button::Left));
    assert!(!decoder.is_button_pressed(Button::Right));
    assert_eq!(decoder.feed(event(EV_KEY, BTN_LEFT, 0)), left(false));
    assert_eq!(decoder.anomalies(), 0);
}

#[test]
fn motion_is_summed_until_the_end_of_the_packet_without_overflow() {
    let mut decoder = Decoder::new();
    decoder.feed(event(EV_REL, 0, 5));
    decoder.feed(event(EV_REL, 0, (-2_i32) as u32));
    decoder.feed(event(EV_REL, 1, i32::MAX as u32));
    decoder.feed(event(EV_REL, 1, i32::MAX as u32));
    decoder.feed(event(EV_REL, 8, i32::MIN as u32));
    decoder.feed(event(EV_REL, 8, (-1_i32) as u32));
    assert_eq!(
        decoder.feed(event(EV_SYN, 0, 0)),
        Output::Pointer(Pointer {
            dx: 3,
            dy: i32::MAX,
            wheel: i32::MIN,
            horizontal_wheel: 0,
            position: None,
        })
    );
    // Le paquet suivant repart de zéro.
    assert_eq!(decoder.feed(event(EV_SYN, 0, 0)), Output::None);
}

fn range(min: i32, max: i32) -> Option<AbsRange> {
    let mut bytes = [0_u8; 8];
    bytes[..4].copy_from_slice(&min.to_le_bytes());
    bytes[4..].copy_from_slice(&max.to_le_bytes());
    AbsRange::parse(bytes)
}

#[test]
fn absolute_ranges_must_not_be_empty_or_inverted() {
    assert!(range(0, 32767).is_some());
    assert!(range(i32::MIN, i32::MAX).is_some());
    assert!(range(0, 0).is_none());
    assert!(range(5, 4).is_none());
    assert!(range(i32::MAX, i32::MIN).is_none());
}

#[test]
fn absolute_position_is_scaled_and_clamped_to_its_range() {
    let mut decoder = Decoder::new();
    decoder.set_absolute_ranges(range(0, 32767).unwrap(), range(-100, 100).unwrap());
    let mut at = |x: i32, y: i32| {
        decoder.feed(event(EV_ABS, 0, x as u32));
        decoder.feed(event(EV_ABS, 1, y as u32));
        match decoder.feed(event(EV_SYN, 0, 0)) {
            Output::Pointer(pointer) => pointer.position.unwrap(),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(at(0, -100), (0, 0));
    assert_eq!(at(32767, 100), (65535, 65535));
    assert_eq!(at(16384, 0), (32768, 32767));
    // Hors de l'étendue : ramené au bord.
    assert_eq!(at(-5, 101), (0, 65535));
    assert_eq!(at(i32::MAX, i32::MIN), (65535, 0));
    // Un seul axe change : l'autre garde sa dernière valeur.
    decoder.feed(event(EV_ABS, 0, 0));
    assert_eq!(
        decoder.feed(event(EV_SYN, 0, 0)),
        Output::Pointer(Pointer {
            position: Some((0, 0)),
            ..Pointer::default()
        })
    );
    // L'étendue la plus large ne déborde pas.
    let mut wide = Decoder::new();
    let full = range(i32::MIN, i32::MAX).unwrap();
    wide.set_absolute_ranges(full, full);
    wide.feed(event(EV_ABS, 0, i32::MAX as u32));
    wide.feed(event(EV_ABS, 1, i32::MIN as u32));
    assert_eq!(
        wide.feed(event(EV_SYN, 0, 0)),
        Output::Pointer(Pointer {
            position: Some((65535, 0)),
            ..Pointer::default()
        })
    );
}

#[test]
fn a_dropped_packet_releases_everything() {
    let mut decoder = Decoder::new();
    decoder.feed(event(EV_KEY, KEY_A, 1));
    decoder.feed(event(EV_KEY, BTN_LEFT, 1));
    decoder.feed(event(EV_REL, 0, 9));
    assert_eq!(decoder.feed(event(EV_SYN, 3, 0)), Output::Lost);
    assert!(decoder.pressed().next().is_none());
    assert!(!decoder.is_button_pressed(Button::Left));
    // Le mouvement en cours est abandonné avec le reste.
    assert_eq!(decoder.feed(event(EV_SYN, 0, 0)), Output::None);
    // La touche repart d'un appui.
    assert_eq!(
        decoder.feed(event(EV_KEY, KEY_A, 1)),
        key(Key::A, Transition::Pressed)
    );
}

// --- Fuzzing ----------------------------------------------------------------

/// Ce que les sorties du décodeur disent de son état.
#[derive(Default)]
struct Model {
    held: BTreeSet<u8>,
    buttons: BTreeSet<Button>,
}

impl Model {
    fn observe(&mut self, decoder: &Decoder, output: Output) {
        match output {
            Output::None | Output::Pointer(_) => {}
            Output::Lost => {
                self.held.clear();
                self.buttons.clear();
            }
            Output::Key { key, transition } => match transition {
                Transition::Pressed => assert!(self.held.insert(key.usage()), "appui en double"),
                Transition::Repeated => assert!(self.held.contains(&key.usage())),
                Transition::Released => assert!(self.held.remove(&key.usage())),
            },
            Output::Button { button, pressed } => {
                if pressed {
                    assert!(self.buttons.insert(button));
                } else {
                    assert!(self.buttons.remove(&button));
                }
            }
        }
        let listed: Vec<u8> = decoder.pressed().map(Key::usage).collect();
        assert_eq!(listed, self.held.iter().copied().collect::<Vec<_>>());
        for button in [
            Button::Left,
            Button::Right,
            Button::Middle,
            Button::Side,
            Button::Extra,
        ] {
            assert_eq!(
                decoder.is_button_pressed(button),
                self.buttons.contains(&button)
            );
        }
    }
}

fn hostile_event(rng: &mut XorShift) -> RawEvent {
    let kind = match rng.below(8) {
        0 => rng.next_u16(),
        n => (n % 4) as u16,
    };
    let code = match rng.below(6) {
        0 => rng.next_u16(),
        1 => 0x110 + rng.below(6) as u16,
        2 => rng.below(4) as u16,
        _ => rng.below(130) as u16,
    };
    let value = match rng.below(6) {
        0 => rng.next_u32(),
        n => (n % 3) as u32,
    };
    event(kind, code, value)
}

#[test]
fn fuzz_decoder_state_matches_its_outputs() {
    campaign("input-decodeur", |rng| {
        let mut decoder = Decoder::new();
        if rng.chance(1, 2) {
            let pick = |rng: &mut XorShift| loop {
                if let Some(found) = range(rng.next_u32() as i32, rng.next_u32() as i32) {
                    return found;
                }
            };
            decoder.set_absolute_ranges(pick(rng), pick(rng));
        }
        let mut model = Model::default();
        for _ in 0..rng.below(96) {
            let output = decoder.feed(hostile_event(rng));
            model.observe(&decoder, output);
        }
    });
}

/// Campagne guidée : l'entrée est une suite d'événements compacts de 4
/// octets (type, code sur 9 bits, valeur signée d'un octet), pour que
/// chaque retouche d'un octet change un champ ; les valeurs quelconques sont
/// l'affaire de la campagne précédente. Les marques sont la sorte de
/// sortie, l'anomalie, et le nombre de touches et de boutons tenus.
#[test]
fn fuzz_guided_decoder_reaches_every_kind_of_output() {
    let mut kinds = BTreeSet::new();
    let run = guided(
        "input-decodeur-guide",
        &[0, 1, 2, 3, 30, 42, 0x10, 0x11, 8],
        96,
        |input, marks| {
            let mut decoder = Decoder::new();
            decoder.set_absolute_ranges(range(0, 1000).unwrap(), range(0, 1000).unwrap());
            let mut model = Model::default();
            // Une entrée plus courte qu'un événement ne donne rien : sa
            // longueur est une marque, sans quoi le corpus ne grandirait
            // jamais jusqu'au premier événement entier.
            marks.mark(1 << 16 | (input.len() as u64).min(4));
            for chunk in input.chunks_exact(4) {
                let anomalies = decoder.anomalies();
                let code = u16::from(chunk[1]) | u16::from(chunk[2] & 1) << 8;
                let value = i32::from(chunk[3] as i8) as u32;
                let output = decoder.feed(event(u16::from(chunk[0]), code, value));
                model.observe(&decoder, output);
                let kind = match output {
                    Output::None => 0,
                    Output::Key { transition, .. } => 1 + transition as u64,
                    Output::Button { pressed, .. } => 4 + u64::from(pressed),
                    Output::Pointer(pointer) => 6 + u64::from(pointer.position.is_some()),
                    Output::Lost => 8,
                };
                kinds.insert(kind);
                let anomaly = u64::from(decoder.anomalies() != anomalies);
                let held = (model.held.len() as u64).min(3);
                marks.mark(kind << 8 | anomaly << 4 | held << 2 | model.buttons.len() as u64 & 3);
            }
        },
    );
    // Sous Miri la campagne est trop courte pour aller loin.
    if run.cases >= 20_000 {
        assert_eq!(kinds.len(), 9, "{run:?} {kinds:?}");
    }
}

#[test]
fn fuzz_event_queue_survives_a_hostile_device() {
    campaign("input-file", |rng| {
        let mut bench = Bench::new(rng.chance(1, 2));
        // Événements écrits par le périphérique dans des tampons rendus
        // honnêtement, dans l'ordre où le pilote doit les voir.
        let mut expected: Vec<RawEvent> = Vec::new();
        let mut lied = false;
        for _ in 0..rng.below(48) {
            match rng.below(4) {
                0 | 1 => {
                    bench.collect();
                    if bench.offered.is_empty() {
                        continue;
                    }
                    if rng.chance(1, 12) {
                        // Mensonge : longueur fausse, ou tête quelconque.
                        lied = true;
                        if rng.chance(1, 2) {
                            let (head, _) = bench.offered[0];
                            bench
                                .device
                                .complete(&mut bench.ring, head, rng.below(8) as u32);
                        } else {
                            bench
                                .device
                                .push_used(&mut bench.ring, rng.next_u32(), rng.next_u32());
                        }
                    } else {
                        let raw = hostile_event(rng);
                        bench.inject(raw);
                        if !lied {
                            expected.push(raw);
                        }
                    }
                }
                _ => {
                    let was_broken = bench.events.is_broken();
                    match bench.next() {
                        Ok(Some(raw)) => {
                            // Avant tout mensonge, les événements arrivent
                            // tels quels, dans l'ordre.
                            assert!(!was_broken);
                            if !expected.is_empty() {
                                assert_eq!(raw, expected.remove(0));
                            } else {
                                assert!(lied, "événement jamais écrit");
                            }
                        }
                        Ok(None) => assert!(!was_broken),
                        Err(Error::Broken) => assert!(was_broken),
                        Err(_) => {
                            assert!(lied && bench.events.is_broken());
                        }
                    }
                }
            }
        }
    });
}
