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

use quartz_essai::{XorShift, campaign};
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

#[test]
fn fuzz_keyboard_state_matches_its_outputs() {
    campaign("ps2-clavier", |rng| {
        let mut keyboard = Keyboard::new();
        let mut held = BTreeSet::new();
        let mut caps = false;
        for _ in 0..rng.below(96) {
            match keyboard.feed(hostile_byte(rng)) {
                Output::None | Output::Response(Response::Acknowledge | Response::Echo) => {}
                Output::Response(Response::Resend | Response::SelfTestFailed) => {}
                Output::Response(Response::SelfTestPassed) | Output::Lost => held.clear(),
                Output::Key(event) => {
                    let usage = event.key.usage();
                    match event.transition {
                        Transition::Pressed => {
                            assert!(held.insert(usage), "appui d'une touche déjà tenue");
                            caps ^= event.key == Key::CAPS_LOCK;
                        }
                        Transition::Repeated => assert!(held.contains(&usage)),
                        Transition::Released => assert!(held.remove(&usage)),
                    }
                    assert_eq!(event.modifiers.bits(), modifiers_of(&held));
                    assert_eq!(event.locks.caps, caps);
                }
            }
            let listed: Vec<u8> = keyboard.pressed().map(Key::usage).collect();
            assert_eq!(listed, held.iter().copied().collect::<Vec<_>>());
            assert_eq!(keyboard.modifiers().bits(), modifiers_of(&held));
            assert_eq!(keyboard.locks().caps, caps);
        }
    });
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
