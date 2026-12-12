//! Propriétés du décodeur sous un flux hostile : il ne panique jamais et
//! son état reste celui que ses sorties décrivent.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use std::collections::BTreeSet;

use quartz_essai::{XorShift, campaign, guided};
use quartz_ps2::Key;
use quartz_ps2::keyboard::{Keyboard, Output, Response, Transition};
use quartz_ps2::mouse::{Decoder, Protocol};

/// Octet d'un flux hostile : une fois sur deux un octet qui compte pour le
/// protocole (préfixes, réponses, débordements), sinon n'importe lequel.
fn hostile_byte(rng: &mut XorShift) -> u8 {
    const SPECIAL: [u8; 14] = [
        0xE0, 0xE1, 0xF0, 0x00, 0xFF, 0xAA, 0xFA, 0xFE, 0x14, 0x77, 0x12, 0x59, 0x7C, 0x58,
    ];
    if rng.chance(1, 2) {
        SPECIAL[rng.index(SPECIAL.len())]
    } else {
        rng.byte()
    }
}

/// Modificateurs attendus pour un ensemble de touches tenues.
fn modifiers_of(held: &BTreeSet<u8>) -> u8 {
    held.iter()
        .filter(|&&usage| usage >= 0xE0)
        .fold(0, |bits, &usage| bits | 1 << (usage - 0xE0))
}

/// Ce que les sorties du clavier disent de son état.
#[derive(Default)]
struct Model {
    held: BTreeSet<u8>,
    caps: bool,
}

impl Model {
    /// Suit une sortie, puis compare l'état du clavier à celui du modèle.
    fn observe(&mut self, keyboard: &Keyboard, output: Output) {
        match output {
            Output::None | Output::Response(Response::Acknowledge | Response::Echo) => {}
            Output::Response(Response::Resend | Response::SelfTestFailed) => {}
            Output::Response(Response::SelfTestPassed) | Output::Lost => self.held.clear(),
            Output::Key(event) => {
                let usage = event.key.usage();
                match event.transition {
                    Transition::Pressed => {
                        assert!(self.held.insert(usage), "appui d'une touche déjà tenue");
                        self.caps ^= event.key == Key::CAPS_LOCK;
                    }
                    Transition::Repeated => assert!(self.held.contains(&usage)),
                    Transition::Released => assert!(self.held.remove(&usage)),
                }
                assert_eq!(event.modifiers.bits(), modifiers_of(&self.held));
                assert_eq!(event.locks.caps, self.caps);
            }
        }
        let listed: Vec<u8> = keyboard.pressed().map(Key::usage).collect();
        assert_eq!(listed, self.held.iter().copied().collect::<Vec<_>>());
        assert_eq!(keyboard.modifiers().bits(), modifiers_of(&self.held));
        assert_eq!(keyboard.locks().caps, self.caps);
    }
}

#[test]
fn fuzz_keyboard_state_matches_its_outputs() {
    campaign("ps2-clavier", |rng| {
        let mut keyboard = Keyboard::new();
        let mut model = Model::default();
        for _ in 0..rng.below(96) {
            let output = keyboard.feed(hostile_byte(rng));
            model.observe(&keyboard, output);
        }
    });
}

/// Campagne guidée : les marques sont la sorte de sortie de chaque octet,
/// Pause tenue ou non, et la longueur de la suite muette qui la précède (la profondeur atteinte dans
/// une suite du jeu 2). La suite de Pause, huit octets exacts, est hors de
/// portée du hasard ; le corpus y mène octet par octet.
#[test]
fn fuzz_guided_keyboard_reaches_the_long_sequences() {
    let mut pause_pressed = false;
    let mut pause_released = false;
    let mut print_screen = false;
    let run = guided(
        "ps2-clavier-guide",
        &[0xE0, 0xE1, 0xF0, 0x14, 0x77, 0x12, 0x7C],
        48,
        |input, marks| {
            let mut keyboard = Keyboard::new();
            let mut model = Model::default();
            let mut silent = 0_u64;
            for &byte in input {
                let anomalies = keyboard.anomalies();
                let output = keyboard.feed(byte);
                model.observe(&keyboard, output);
                let anomaly = u64::from(keyboard.anomalies() != anomalies);
                let kind = match output {
                    Output::None => 0,
                    Output::Lost => 1,
                    Output::Response(_) => 2,
                    Output::Key(event) => {
                        let pause = event.key == Key::PAUSE;
                        pause_pressed |= pause && event.transition == Transition::Pressed;
                        pause_released |= pause && event.transition == Transition::Released;
                        print_screen |= event.key == Key::PRINT_SCREEN;
                        // Sans la touche : une marque par touche noierait
                        // le corpus sous des entrées d'un octet.
                        0x100 | event.transition as u64
                    }
                };
                // Pause tenue : son relâchement est une seconde suite muette,
                // à distinguer de celles qui la précèdent.
                let pause = u64::from(keyboard.is_pressed(Key::PAUSE));
                marks.mark(kind << 8 | pause << 5 | anomaly << 4 | silent.min(8));
                silent = if output == Output::None && anomaly == 0 {
                    silent + 1
                } else {
                    0
                };
            }
        },
    );
    // Sous Miri la campagne est trop courte pour aller loin.
    if run.cases >= 20_000 {
        assert!(pause_pressed && pause_released && print_screen, "{run:?}");
    }
}

#[test]
fn fuzz_keyboard_recovers_after_garbage() {
    campaign("ps2-clavier-reprise", |rng| {
        let mut keyboard = Keyboard::new();
        for _ in 0..rng.below(64) {
            keyboard.feed(hostile_byte(rng));
        }
        // Neuf octets nuls : chacun est un débordement, et aucune suite du
        // jeu 2 n'en contient ; la plus longue (Pause) fait huit octets.
        for _ in 0..9 {
            keyboard.feed(0x00);
        }
        assert!(keyboard.pressed().next().is_none());
        let outputs: Vec<Output> = [0x1C, 0xF0, 0x1C]
            .iter()
            .map(|&b| keyboard.feed(b))
            .collect();
        assert!(
            matches!(outputs[0], Output::Key(event) if event.key == Key::A && event.transition == Transition::Pressed)
        );
        assert_eq!(outputs[1], Output::None);
        assert!(
            matches!(outputs[2], Output::Key(event) if event.key == Key::A && event.transition == Transition::Released)
        );
    });
}

fn protocol(rng: &mut XorShift) -> Protocol {
    [Protocol::Standard, Protocol::Wheel, Protocol::FiveButton][rng.index(3)]
}

#[test]
fn fuzz_mouse_never_leaves_its_ranges() {
    campaign("ps2-souris", |rng| {
        let mut decoder = Decoder::new(protocol(rng));
        for _ in 0..rng.below(96) {
            if rng.chance(1, 40) {
                decoder.set_protocol(protocol(rng));
            }
            if let Some(motion) = decoder.feed(rng.byte()) {
                assert!((-256..=255).contains(&motion.dx));
                assert!((-256..=255).contains(&motion.dy));
                assert_eq!(motion.buttons.bits() & 0b1110_0000, 0);
                match decoder.protocol() {
                    Protocol::Standard => {
                        assert_eq!(motion.wheel, 0);
                        assert_eq!(motion.buttons.bits() & 0b1_1000, 0);
                    }
                    Protocol::Wheel => assert_eq!(motion.buttons.bits() & 0b1_1000, 0),
                    Protocol::FiveButton => assert!((-8..=7).contains(&motion.wheel)),
                }
                if motion.overflowed {
                    assert_eq!((motion.dx, motion.dy), (0, 0));
                }
            }
        }
    });
}

#[test]
fn fuzz_mouse_decodes_valid_packets_after_reset() {
    campaign("ps2-souris-reprise", |rng| {
        let kind = protocol(rng);
        let mut decoder = Decoder::new(kind);
        for _ in 0..rng.below(32) {
            decoder.feed(rng.byte());
        }
        // Le pilote remet le décodeur à zéro après un silence entre octets.
        decoder.reset();
        for _ in 0..8 {
            let dx = i16::try_from(rng.below(512)).unwrap() - 256;
            let dy = i16::try_from(rng.below(512)).unwrap() - 256;
            let buttons = rng.byte() & 0b111;
            let first = 0x08 | buttons | u8::from(dx < 0) << 4 | u8::from(dy < 0) << 5;
            let mut packet = vec![first, dx.to_le_bytes()[0], dy.to_le_bytes()[0]];
            let wheel = match kind {
                Protocol::Standard => 0,
                Protocol::Wheel => {
                    let byte = rng.byte();
                    packet.push(byte);
                    i8::from_le_bytes([byte])
                }
                Protocol::FiveButton => {
                    let nibble = rng.byte() & 0x0F;
                    packet.push(nibble);
                    if nibble < 8 {
                        i8::try_from(nibble).unwrap()
                    } else {
                        i8::try_from(nibble).unwrap() - 16
                    }
                }
            };
            let motions: Vec<_> = packet
                .iter()
                .filter_map(|&byte| decoder.feed(byte))
                .collect();
            assert_eq!(motions.len(), 1);
            assert_eq!(
                (motions[0].dx, motions[0].dy, motions[0].wheel),
                (dx, dy, wheel)
            );
            assert_eq!(motions[0].buttons.bits(), buttons);
        }
    });
}
