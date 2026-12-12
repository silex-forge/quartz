//! Tables du jeu de codes 2 : code de frappe → touche.
//!
//! Des `match`, pas des tableaux indexés : un octet hors table donne `None`,
//! jamais un accès hors bornes.
//!
//! Chaque entrée est confirmée par une capture de l'i8042 de QEMU, touche
//! par touche (`tests/capture_qemu.rs`) : aucune ne repose sur la seule
//! mémoire de la norme.

use crate::Key;

/// Touche d'un code simple (sans préfixe).
pub(crate) const fn base(code: u8) -> Option<Key> {
    Some(match code {
        0x01 => Key::F9,
        0x03 => Key::F5,
        0x04 => Key::F3,
        0x05 => Key::F1,
        0x06 => Key::F2,
        0x07 => Key::F12,
        0x09 => Key::F10,
        0x0A => Key::F8,
        0x0B => Key::F6,
        0x0C => Key::F4,
        0x0D => Key::TAB,
        0x0E => Key::GRAVE,
        0x11 => Key::LEFT_ALT,
        0x12 => Key::LEFT_SHIFT,
        0x14 => Key::LEFT_CONTROL,
        0x15 => Key::Q,
        0x16 => Key::DIGIT_1,
        0x1A => Key::Z,
        0x1B => Key::S,
        0x1C => Key::A,
        0x1D => Key::W,
        0x1E => Key::DIGIT_2,
        0x21 => Key::C,
        0x22 => Key::X,
        0x23 => Key::D,
        0x24 => Key::E,
        0x25 => Key::DIGIT_4,
        0x26 => Key::DIGIT_3,
        0x29 => Key::SPACE,
        0x2A => Key::V,
        0x2B => Key::F,
        0x2C => Key::T,
        0x2D => Key::R,
        0x2E => Key::DIGIT_5,
        0x31 => Key::N,
        0x32 => Key::B,
        0x33 => Key::H,
        0x34 => Key::G,
        0x35 => Key::Y,
        0x36 => Key::DIGIT_6,
        0x3A => Key::M,
        0x3B => Key::J,
        0x3C => Key::U,
        0x3D => Key::DIGIT_7,
        0x3E => Key::DIGIT_8,
        0x41 => Key::COMMA,
        0x42 => Key::K,
        0x43 => Key::I,
        0x44 => Key::O,
        0x45 => Key::DIGIT_0,
        0x46 => Key::DIGIT_9,
        0x49 => Key::PERIOD,
        0x4A => Key::SLASH,
        0x4B => Key::L,
        0x4C => Key::SEMICOLON,
        0x4D => Key::P,
        0x4E => Key::MINUS,
        0x52 => Key::APOSTROPHE,
        0x54 => Key::LEFT_BRACKET,
        0x55 => Key::EQUAL,
        0x58 => Key::CAPS_LOCK,
        0x59 => Key::RIGHT_SHIFT,
        0x5A => Key::ENTER,
        0x5B => Key::RIGHT_BRACKET,
        0x5D => Key::BACKSLASH,
        0x61 => Key::NON_US_BACKSLASH,
        0x66 => Key::BACKSPACE,
        0x69 => Key::KEYPAD_1,
        0x6B => Key::KEYPAD_4,
        0x6C => Key::KEYPAD_7,
        0x70 => Key::KEYPAD_0,
        0x71 => Key::KEYPAD_PERIOD,
        0x72 => Key::KEYPAD_2,
        0x73 => Key::KEYPAD_5,
        0x74 => Key::KEYPAD_6,
        0x75 => Key::KEYPAD_8,
        0x76 => Key::ESCAPE,
        0x77 => Key::NUM_LOCK,
        0x78 => Key::F11,
        0x79 => Key::KEYPAD_PLUS,
        0x7A => Key::KEYPAD_3,
        0x7B => Key::KEYPAD_MINUS,
        0x7C => Key::KEYPAD_ASTERISK,
        0x7D => Key::KEYPAD_9,
        0x7E => Key::SCROLL_LOCK,
        0x83 => Key::F7,
        // Alt + Impr. écran (Syst) : la même touche, vue sur l'i8042 de
        // QEMU (`tests/capture_qemu.rs`).
        0x84 => Key::PRINT_SCREEN,
        _ => return None,
    })
}

/// Touche d'un code étendu (après `E0`).
///
/// `E0 7E` est la touche Pause frappée avec Contrôle : la même touche.
/// Les touches multimédias et d'alimentation ne sont pas traduites.
pub(crate) const fn extended(code: u8) -> Option<Key> {
    Some(match code {
        0x11 => Key::RIGHT_ALT,
        0x14 => Key::RIGHT_CONTROL,
        0x1F => Key::LEFT_GUI,
        0x27 => Key::RIGHT_GUI,
        0x2F => Key::APPLICATION,
        0x4A => Key::KEYPAD_SLASH,
        0x5A => Key::KEYPAD_ENTER,
        0x69 => Key::END,
        0x6B => Key::LEFT,
        0x6C => Key::HOME,
        0x70 => Key::INSERT,
        0x71 => Key::DELETE,
        0x72 => Key::DOWN,
        0x74 => Key::RIGHT,
        0x75 => Key::UP,
        0x7A => Key::PAGE_DOWN,
        0x7C => Key::PRINT_SCREEN,
        0x7D => Key::PAGE_UP,
        0x7E => Key::PAUSE,
        _ => return None,
    })
}

/// Maj fictif : le clavier l'ajoute autour de certaines touches étendues
/// (`E0 12`, `E0 59`) ; ce n'est pas une frappe.
pub(crate) const fn is_fake_shift(code: u8) -> bool {
    matches!(code, 0x12 | 0x59)
}
