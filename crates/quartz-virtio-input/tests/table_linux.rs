//! Tables des codes de Linux vérifiées contre une source indépendante :
//! l'en-tête publié `linux/input-event-codes.h` (`scripts/table-evdev.py`,
//! fichier `donnees/linux-input.tsv`).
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

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use quartz_virtio_input::{Button, Decoder, Key, Output, Pointer, RawEvent, Transition};

const TABLE: &str = include_str!("donnees/linux-input.tsv");

/// Valeur d'une constante de l'en-tête.
fn code(name: &str) -> u16 {
    // La table est lue une fois : un essai interroge chaque code possible.
    static CODES: OnceLock<BTreeMap<&str, u16>> = OnceLock::new();
    let codes = CODES.get_or_init(|| {
        TABLE
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
            .map(|line| {
                let (name, value) = line.split_once('\t').unwrap();
                (name, value.parse().unwrap())
            })
            .collect()
    });
    *codes
        .get(name)
        .unwrap_or_else(|| panic!("{name} absent de l'en-tête"))
}

fn event(kind: &str, code: u16, value: u32) -> RawEvent {
    RawEvent {
        kind: self::code(kind),
        code,
        value,
    }
}

/// Touches attendues, par nom de l'en-tête de Linux : la correspondance
/// entre ces noms et les usages USB HID, écrite ici à la main.
const KEYS: [(&str, Key); 105] = [
    ("KEY_ESC", Key::ESCAPE),
    ("KEY_1", Key::DIGIT_1),
    ("KEY_2", Key::DIGIT_2),
    ("KEY_3", Key::DIGIT_3),
    ("KEY_4", Key::DIGIT_4),
    ("KEY_5", Key::DIGIT_5),
    ("KEY_6", Key::DIGIT_6),
    ("KEY_7", Key::DIGIT_7),
    ("KEY_8", Key::DIGIT_8),
    ("KEY_9", Key::DIGIT_9),
    ("KEY_0", Key::DIGIT_0),
    ("KEY_MINUS", Key::MINUS),
    ("KEY_EQUAL", Key::EQUAL),
    ("KEY_BACKSPACE", Key::BACKSPACE),
    ("KEY_TAB", Key::TAB),
    ("KEY_Q", Key::Q),
    ("KEY_W", Key::W),
    ("KEY_E", Key::E),
    ("KEY_R", Key::R),
    ("KEY_T", Key::T),
    ("KEY_Y", Key::Y),
    ("KEY_U", Key::U),
    ("KEY_I", Key::I),
    ("KEY_O", Key::O),
    ("KEY_P", Key::P),
    ("KEY_LEFTBRACE", Key::LEFT_BRACKET),
    ("KEY_RIGHTBRACE", Key::RIGHT_BRACKET),
    ("KEY_ENTER", Key::ENTER),
    ("KEY_LEFTCTRL", Key::LEFT_CONTROL),
    ("KEY_A", Key::A),
    ("KEY_S", Key::S),
    ("KEY_D", Key::D),
    ("KEY_F", Key::F),
    ("KEY_G", Key::G),
    ("KEY_H", Key::H),
    ("KEY_J", Key::J),
    ("KEY_K", Key::K),
    ("KEY_L", Key::L),
    ("KEY_SEMICOLON", Key::SEMICOLON),
    ("KEY_APOSTROPHE", Key::APOSTROPHE),
    ("KEY_GRAVE", Key::GRAVE),
    ("KEY_LEFTSHIFT", Key::LEFT_SHIFT),
    ("KEY_BACKSLASH", Key::BACKSLASH),
    ("KEY_Z", Key::Z),
    ("KEY_X", Key::X),
    ("KEY_C", Key::C),
    ("KEY_V", Key::V),
    ("KEY_B", Key::B),
    ("KEY_N", Key::N),
    ("KEY_M", Key::M),
    ("KEY_COMMA", Key::COMMA),
    ("KEY_DOT", Key::PERIOD),
    ("KEY_SLASH", Key::SLASH),
    ("KEY_RIGHTSHIFT", Key::RIGHT_SHIFT),
    ("KEY_KPASTERISK", Key::KEYPAD_ASTERISK),
    ("KEY_LEFTALT", Key::LEFT_ALT),
    ("KEY_SPACE", Key::SPACE),
    ("KEY_CAPSLOCK", Key::CAPS_LOCK),
    ("KEY_F1", Key::F1),
    ("KEY_F2", Key::F2),
    ("KEY_F3", Key::F3),
    ("KEY_F4", Key::F4),
    ("KEY_F5", Key::F5),
    ("KEY_F6", Key::F6),
    ("KEY_F7", Key::F7),
    ("KEY_F8", Key::F8),
    ("KEY_F9", Key::F9),
    ("KEY_F10", Key::F10),
    ("KEY_NUMLOCK", Key::NUM_LOCK),
    ("KEY_SCROLLLOCK", Key::SCROLL_LOCK),
    ("KEY_KP7", Key::KEYPAD_7),
    ("KEY_KP8", Key::KEYPAD_8),
    ("KEY_KP9", Key::KEYPAD_9),
    ("KEY_KPMINUS", Key::KEYPAD_MINUS),
    ("KEY_KP4", Key::KEYPAD_4),
    ("KEY_KP5", Key::KEYPAD_5),
    ("KEY_KP6", Key::KEYPAD_6),
    ("KEY_KPPLUS", Key::KEYPAD_PLUS),
    ("KEY_KP1", Key::KEYPAD_1),
    ("KEY_KP2", Key::KEYPAD_2),
    ("KEY_KP3", Key::KEYPAD_3),
    ("KEY_KP0", Key::KEYPAD_0),
    ("KEY_KPDOT", Key::KEYPAD_PERIOD),
    ("KEY_102ND", Key::NON_US_BACKSLASH),
    ("KEY_F11", Key::F11),
    ("KEY_F12", Key::F12),
    ("KEY_KPENTER", Key::KEYPAD_ENTER),
    ("KEY_RIGHTCTRL", Key::RIGHT_CONTROL),
    ("KEY_KPSLASH", Key::KEYPAD_SLASH),
    ("KEY_SYSRQ", Key::PRINT_SCREEN),
    ("KEY_RIGHTALT", Key::RIGHT_ALT),
    ("KEY_HOME", Key::HOME),
    ("KEY_UP", Key::UP),
    ("KEY_PAGEUP", Key::PAGE_UP),
    ("KEY_LEFT", Key::LEFT),
    ("KEY_RIGHT", Key::RIGHT),
    ("KEY_END", Key::END),
    ("KEY_DOWN", Key::DOWN),
    ("KEY_PAGEDOWN", Key::PAGE_DOWN),
    ("KEY_INSERT", Key::INSERT),
    ("KEY_DELETE", Key::DELETE),
    ("KEY_PAUSE", Key::PAUSE),
    ("KEY_LEFTMETA", Key::LEFT_GUI),
    ("KEY_RIGHTMETA", Key::RIGHT_GUI),
    ("KEY_COMPOSE", Key::APPLICATION),
];

const BUTTONS: [(&str, Button); 5] = [
    ("BTN_LEFT", Button::Left),
    ("BTN_RIGHT", Button::Right),
    ("BTN_MIDDLE", Button::Middle),
    ("BTN_SIDE", Button::Side),
    ("BTN_EXTRA", Button::Extra),
];

#[test]
fn every_named_key_of_the_header_decodes_to_its_usage() {
    for (name, key) in KEYS {
        let mut decoder = Decoder::new();
        assert_eq!(
            decoder.feed(event("EV_KEY", code(name), 1)),
            Output::Key {
                key,
                transition: Transition::Pressed
            },
            "{name}"
        );
        assert!(decoder.is_pressed(key));
        assert_eq!(
            decoder.feed(event("EV_KEY", code(name), 0)),
            Output::Key {
                key,
                transition: Transition::Released
            },
            "{name}"
        );
        assert_eq!(decoder.anomalies(), 0);
    }
}

#[test]
fn every_named_button_of_the_header_decodes() {
    for (name, button) in BUTTONS {
        let mut decoder = Decoder::new();
        assert_eq!(
            decoder.feed(event("EV_KEY", code(name), 1)),
            Output::Button {
                button,
                pressed: true
            },
            "{name}"
        );
        assert!(decoder.is_button_pressed(button));
    }
}

/// Tout code que les tables traduisent est une constante de l'en-tête, du
/// nom attendu : les tables ne contiennent rien que la source indépendante
/// n'ait confirmé.
#[test]
fn every_code_of_the_tables_is_confirmed_by_the_header() {
    let keys: BTreeSet<(u16, Key)> = KEYS.iter().map(|&(name, key)| (code(name), key)).collect();
    let buttons: BTreeSet<(u16, Button)> = BUTTONS
        .iter()
        .map(|&(name, button)| (code(name), button))
        .collect();
    assert_eq!(keys.len(), KEYS.len());
    let mut unconfirmed = Vec::new();
    // Sous Miri, seulement jusqu'au plus grand code de touche de Linux
    // (`KEY_MAX`, 0x2FF) : l'interpréteur est trop lent pour 65 536 essais.
    let last = if cfg!(miri) { 0x2FF } else { u16::MAX };
    for candidate in 0..=last {
        match Decoder::new().feed(event("EV_KEY", candidate, 1)) {
            Output::None => {}
            Output::Key { key, .. } if keys.contains(&(candidate, key)) => {}
            Output::Button { button, .. } if buttons.contains(&(candidate, button)) => {}
            other => unconfirmed.push((candidate, other)),
        }
    }
    assert!(
        unconfirmed.is_empty(),
        "codes non confirmés : {unconfirmed:?}"
    );
}

#[test]
fn types_axes_and_synchronization_codes_are_those_of_the_header() {
    let mut decoder = Decoder::new();
    for (axis, value) in [
        ("REL_X", 3_i32),
        ("REL_Y", -4),
        ("REL_WHEEL", 1),
        ("REL_HWHEEL", -2),
    ] {
        assert_eq!(
            decoder.feed(event("EV_REL", code(axis), value as u32)),
            Output::None
        );
    }
    assert_eq!(
        decoder.feed(event("EV_SYN", code("SYN_REPORT"), 0)),
        Output::Pointer(Pointer {
            dx: 3,
            dy: -4,
            wheel: 1,
            horizontal_wheel: -2,
            position: None,
        })
    );
    decoder.feed(event("EV_KEY", code("KEY_A"), 1));
    assert_eq!(
        decoder.feed(event("EV_SYN", code("SYN_DROPPED"), 0)),
        Output::Lost
    );
    assert!(!decoder.is_pressed(Key::A));
    assert_eq!(decoder.anomalies(), 0);
    // Axes absolus : voir `tests/entree.rs` pour les étendues.
    assert_eq!((code("ABS_X"), code("ABS_Y"), code("EV_ABS")), (0, 1, 3));
}
