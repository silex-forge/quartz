//! Tables du jeu 2 vérifiées contre une source indépendante : les octets
//! relus sur l'i8042 de QEMU, touche par touche (`scripts/capture-set2.py`,
//! fichier `donnees/qemu-set2.tsv`).
//!
//! Ce que cette source vaut : les tables de QEMU viennent de
//! `keycodemapdb`, pas de ce dépôt. Ce qu'elle ne vaut pas : un clavier
//! réel peut différer de QEMU (touches multimédias, claviers japonais).
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use quartz_ps2::Key;
use quartz_ps2::keyboard::{Keyboard, Output, Transition};
use std::collections::BTreeSet;

const CAPTURE: &str = include_str!("donnees/qemu-set2.tsv");

/// Touche attendue pour un nom de touche de QEMU : la correspondance entre
/// ces noms et les usages USB HID, écrite ici à la main.
fn expected(name: &str) -> Key {
    match name {
        "a" => Key::A,
        "b" => Key::B,
        "c" => Key::C,
        "d" => Key::D,
        "e" => Key::E,
        "f" => Key::F,
        "g" => Key::G,
        "h" => Key::H,
        "i" => Key::I,
        "j" => Key::J,
        "k" => Key::K,
        "l" => Key::L,
        "m" => Key::M,
        "n" => Key::N,
        "o" => Key::O,
        "p" => Key::P,
        "q" => Key::Q,
        "r" => Key::R,
        "s" => Key::S,
        "t" => Key::T,
        "u" => Key::U,
        "v" => Key::V,
        "w" => Key::W,
        "x" => Key::X,
        "y" => Key::Y,
        "z" => Key::Z,
        "1" => Key::DIGIT_1,
        "2" => Key::DIGIT_2,
        "3" => Key::DIGIT_3,
        "4" => Key::DIGIT_4,
        "5" => Key::DIGIT_5,
        "6" => Key::DIGIT_6,
        "7" => Key::DIGIT_7,
        "8" => Key::DIGIT_8,
        "9" => Key::DIGIT_9,
        "0" => Key::DIGIT_0,
        "ret" => Key::ENTER,
        "esc" => Key::ESCAPE,
        "backspace" => Key::BACKSPACE,
        "tab" => Key::TAB,
        "spc" => Key::SPACE,
        "minus" => Key::MINUS,
        "equal" => Key::EQUAL,
        "bracket_left" => Key::LEFT_BRACKET,
        "bracket_right" => Key::RIGHT_BRACKET,
        "backslash" => Key::BACKSLASH,
        "semicolon" => Key::SEMICOLON,
        "apostrophe" => Key::APOSTROPHE,
        "grave_accent" => Key::GRAVE,
        "comma" => Key::COMMA,
        "dot" => Key::PERIOD,
        "slash" => Key::SLASH,
        "caps_lock" => Key::CAPS_LOCK,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        "print" => Key::PRINT_SCREEN,
        "scroll_lock" => Key::SCROLL_LOCK,
        "pause" => Key::PAUSE,
        "insert" => Key::INSERT,
        "home" => Key::HOME,
        "pgup" => Key::PAGE_UP,
        "delete" => Key::DELETE,
        "end" => Key::END,
        "pgdn" => Key::PAGE_DOWN,
        "right" => Key::RIGHT,
        "left" => Key::LEFT,
        "down" => Key::DOWN,
        "up" => Key::UP,
        "num_lock" => Key::NUM_LOCK,
        "kp_divide" => Key::KEYPAD_SLASH,
        "kp_multiply" => Key::KEYPAD_ASTERISK,
        "kp_subtract" => Key::KEYPAD_MINUS,
        "kp_add" => Key::KEYPAD_PLUS,
        "kp_enter" => Key::KEYPAD_ENTER,
        "kp_1" => Key::KEYPAD_1,
        "kp_2" => Key::KEYPAD_2,
        "kp_3" => Key::KEYPAD_3,
        "kp_4" => Key::KEYPAD_4,
        "kp_5" => Key::KEYPAD_5,
        "kp_6" => Key::KEYPAD_6,
        "kp_7" => Key::KEYPAD_7,
        "kp_8" => Key::KEYPAD_8,
        "kp_9" => Key::KEYPAD_9,
        "kp_0" => Key::KEYPAD_0,
        "kp_decimal" => Key::KEYPAD_PERIOD,
        "less" => Key::NON_US_BACKSLASH,
        "compose" => Key::APPLICATION,
        "ctrl" => Key::LEFT_CONTROL,
        "shift" => Key::LEFT_SHIFT,
        "alt" => Key::LEFT_ALT,
        "meta_l" => Key::LEFT_GUI,
        "ctrl_r" => Key::RIGHT_CONTROL,
        "shift_r" => Key::RIGHT_SHIFT,
        "alt_r" => Key::RIGHT_ALT,
        "meta_r" => Key::RIGHT_GUI,
        other => panic!("touche de la capture sans attente : {other}"),
    }
}

struct Line {
    name: &'static str,
    make: Vec<u8>,
    release: Vec<u8>,
}

fn bytes(column: &str) -> Vec<u8> {
    column
        .split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

fn lines() -> Vec<Line> {
    CAPTURE
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| {
            let mut columns = line.split('\t');
            Line {
                name: columns.next().unwrap(),
                make: bytes(columns.next().unwrap()),
                release: bytes(columns.next().unwrap_or("")),
            }
        })
        .collect()
}

/// Donne `bytes` au clavier ; toute sortie doit être une frappe.
fn decode(keyboard: &mut Keyboard, bytes: &[u8]) -> Vec<(Key, Transition)> {
    bytes
        .iter()
        .filter_map(|&byte| match keyboard.feed(byte) {
            Output::None => None,
            Output::Key(event) => Some((event.key, event.transition)),
            other => panic!("sortie inattendue : {other:?}"),
        })
        .collect()
}

#[test]
fn every_captured_key_decodes_to_its_usage() {
    let lines = lines();
    assert!(lines.len() >= 107, "capture tronquée : {}", lines.len());
    for line in lines.iter().filter(|line| !line.name.contains('+')) {
        let key = expected(line.name);
        let mut keyboard = Keyboard::new();
        let pressed = decode(&mut keyboard, &line.make);
        if line.name == "pause" {
            // Pause n'a pas de relâchement : appui et relâchement viennent
            // de la même suite de huit octets.
            assert!(line.release.is_empty());
            assert_eq!(
                pressed,
                [(key, Transition::Pressed), (key, Transition::Released)]
            );
        } else {
            assert_eq!(pressed, [(key, Transition::Pressed)], "{}", line.name);
            assert!(keyboard.is_pressed(key), "{}", line.name);
            assert_eq!(
                decode(&mut keyboard, &line.release),
                [(key, Transition::Released)],
                "{}",
                line.name
            );
        }
        assert_eq!(keyboard.anomalies(), 0, "{}", line.name);
        assert!(keyboard.pressed().next().is_none(), "{}", line.name);
    }
}

#[test]
fn captured_combinations_decode_without_anomaly() {
    use Transition::{Pressed, Released};
    let lines = lines();
    let stream = |name: &str| {
        let line = lines.iter().find(|line| line.name == name).unwrap();
        let mut keyboard = Keyboard::new();
        let keys = decode(&mut keyboard, &line.make);
        assert_eq!(keyboard.anomalies(), 0, "{name}");
        assert!(keyboard.pressed().next().is_none(), "{name}");
        keys
    };
    // Contrôle + Pause : `E0 7E`, avec relâchement.
    assert_eq!(
        stream("ctrl+pause"),
        [
            (Key::LEFT_CONTROL, Pressed),
            (Key::PAUSE, Pressed),
            (Key::PAUSE, Released),
            (Key::LEFT_CONTROL, Released),
        ]
    );
    // Alt + Impr. écran (Syst) : code simple `84` ; QEMU relâche et
    // reprend Alt autour.
    assert_eq!(
        stream("alt+print"),
        [
            (Key::LEFT_ALT, Pressed),
            (Key::LEFT_ALT, Released),
            (Key::LEFT_ALT, Pressed),
            (Key::PRINT_SCREEN, Pressed),
            (Key::PRINT_SCREEN, Released),
            (Key::LEFT_ALT, Released),
            (Key::LEFT_ALT, Pressed),
            (Key::LEFT_ALT, Released),
        ]
    );
}

/// Tout code que la table traduit a été vu dans la capture avec la même
/// touche : la table ne contient rien que la source indépendante n'ait
/// confirmé.
#[test]
fn every_code_of_the_tables_is_confirmed_by_the_capture() {
    let mut confirmed = BTreeSet::new();
    for line in lines() {
        // Un clavier neuf par ligne, comme à la capture ; les codes
        // confirmés sont ceux qui donnent un appui.
        let mut keyboard = Keyboard::new();
        let mut prefix = false;
        for &byte in &line.make {
            let before = keyboard.pressed().count();
            if let Output::Key(event) = keyboard.feed(byte)
                && event.transition == Transition::Pressed
                && keyboard.pressed().count() > before
            {
                confirmed.insert((prefix, byte, event.key));
            }
            prefix = byte == 0xE0;
        }
    }
    let mut unconfirmed = Vec::new();
    for prefix in [false, true] {
        for code in 0..=u8::MAX {
            let mut keyboard = Keyboard::new();
            if prefix {
                keyboard.feed(0xE0);
            }
            if let Output::Key(event) = keyboard.feed(code)
                && !confirmed.contains(&(prefix, code, event.key))
            {
                unconfirmed.push((prefix, code, event.key));
            }
        }
    }
    assert!(
        unconfirmed.is_empty(),
        "codes non confirmés : {unconfirmed:x?}"
    );
}
