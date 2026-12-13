//! Codes d'événements de Linux, que virtio-input reprend : code → touche
//! ou bouton.
//!
//! Chaque constante et chaque entrée de la table est confirmée par
//! l'en-tête publié `linux/input-event-codes.h`, dont un extrait est
//! rejoué par `tests/table_linux.rs` : aucune ne repose sur la seule
//! mémoire.

use crate::{Button, Key};

pub(crate) const EV_SYN: u16 = 0x00;
pub(crate) const EV_KEY: u16 = 0x01;
pub(crate) const EV_REL: u16 = 0x02;
pub(crate) const EV_ABS: u16 = 0x03;

pub(crate) const SYN_REPORT: u16 = 0;
pub(crate) const SYN_DROPPED: u16 = 3;

pub(crate) const REL_X: u16 = 0x00;
pub(crate) const REL_Y: u16 = 0x01;
pub(crate) const REL_HWHEEL: u16 = 0x06;
pub(crate) const REL_WHEEL: u16 = 0x08;

pub(crate) const ABS_X: u16 = 0x00;
pub(crate) const ABS_Y: u16 = 0x01;

/// Bouton d'un code `BTN_*`.
pub(crate) const fn button(code: u16) -> Option<Button> {
    Some(match code {
        0x110 => Button::Left,
        0x111 => Button::Right,
        0x112 => Button::Middle,
        0x113 => Button::Side,
        0x114 => Button::Extra,
        _ => return None,
    })
}

/// Touche d'un code `KEY_*`. Les touches multimédias et d'alimentation ne
/// sont pas traduites.
pub(crate) const fn key(code: u16) -> Option<Key> {
    Some(match code {
        1 => Key::ESCAPE,
        2 => Key::DIGIT_1,
        3 => Key::DIGIT_2,
        4 => Key::DIGIT_3,
        5 => Key::DIGIT_4,
        6 => Key::DIGIT_5,
        7 => Key::DIGIT_6,
        8 => Key::DIGIT_7,
        9 => Key::DIGIT_8,
        10 => Key::DIGIT_9,
        11 => Key::DIGIT_0,
        12 => Key::MINUS,
        13 => Key::EQUAL,
        14 => Key::BACKSPACE,
        15 => Key::TAB,
        16 => Key::Q,
        17 => Key::W,
        18 => Key::E,
        19 => Key::R,
        20 => Key::T,
        21 => Key::Y,
        22 => Key::U,
        23 => Key::I,
        24 => Key::O,
        25 => Key::P,
        26 => Key::LEFT_BRACKET,
        27 => Key::RIGHT_BRACKET,
        28 => Key::ENTER,
        29 => Key::LEFT_CONTROL,
        30 => Key::A,
        31 => Key::S,
        32 => Key::D,
        33 => Key::F,
        34 => Key::G,
        35 => Key::H,
        36 => Key::J,
        37 => Key::K,
        38 => Key::L,
        39 => Key::SEMICOLON,
        40 => Key::APOSTROPHE,
        41 => Key::GRAVE,
        42 => Key::LEFT_SHIFT,
        43 => Key::BACKSLASH,
        44 => Key::Z,
        45 => Key::X,
        46 => Key::C,
        47 => Key::V,
        48 => Key::B,
        49 => Key::N,
        50 => Key::M,
        51 => Key::COMMA,
        52 => Key::PERIOD,
        53 => Key::SLASH,
        54 => Key::RIGHT_SHIFT,
        55 => Key::KEYPAD_ASTERISK,
        56 => Key::LEFT_ALT,
        57 => Key::SPACE,
        58 => Key::CAPS_LOCK,
        59 => Key::F1,
        60 => Key::F2,
        61 => Key::F3,
        62 => Key::F4,
        63 => Key::F5,
        64 => Key::F6,
        65 => Key::F7,
        66 => Key::F8,
        67 => Key::F9,
        68 => Key::F10,
        69 => Key::NUM_LOCK,
        70 => Key::SCROLL_LOCK,
        71 => Key::KEYPAD_7,
        72 => Key::KEYPAD_8,
        73 => Key::KEYPAD_9,
        74 => Key::KEYPAD_MINUS,
        75 => Key::KEYPAD_4,
        76 => Key::KEYPAD_5,
        77 => Key::KEYPAD_6,
        78 => Key::KEYPAD_PLUS,
        79 => Key::KEYPAD_1,
        80 => Key::KEYPAD_2,
        81 => Key::KEYPAD_3,
        82 => Key::KEYPAD_0,
        83 => Key::KEYPAD_PERIOD,
        86 => Key::NON_US_BACKSLASH,
        87 => Key::F11,
        88 => Key::F12,
        96 => Key::KEYPAD_ENTER,
        97 => Key::RIGHT_CONTROL,
        98 => Key::KEYPAD_SLASH,
        99 => Key::PRINT_SCREEN,
        100 => Key::RIGHT_ALT,
        102 => Key::HOME,
        103 => Key::UP,
        104 => Key::PAGE_UP,
        105 => Key::LEFT,
        106 => Key::RIGHT,
        107 => Key::END,
        108 => Key::DOWN,
        109 => Key::PAGE_DOWN,
        110 => Key::INSERT,
        111 => Key::DELETE,
        119 => Key::PAUSE,
        125 => Key::LEFT_GUI,
        126 => Key::RIGHT_GUI,
        127 => Key::APPLICATION,
        _ => return None,
    })
}
