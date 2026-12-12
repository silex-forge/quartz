//! Décodeur du jeu de codes 2 et état du clavier.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use quartz_ps2::Key;
use quartz_ps2::keyboard::{Keyboard, Output, Response, Transition};

/// Donne `bytes` au clavier et rend les sorties non vides.
fn feed(keyboard: &mut Keyboard, bytes: &[u8]) -> Vec<Output> {
    bytes
        .iter()
        .map(|&byte| keyboard.feed(byte))
        .filter(|output| *output != Output::None)
        .collect()
}

/// Touches et transitions seulement.
fn keys(outputs: &[Output]) -> Vec<(Key, Transition)> {
    outputs
        .iter()
        .map(|output| match output {
            Output::Key(event) => (event.key, event.transition),
            other => panic!("sortie inattendue : {other:?}"),
        })
        .collect()
}

#[test]
fn simple_key_is_pressed_then_released() {
    let mut keyboard = Keyboard::new();
    let outputs = feed(&mut keyboard, &[0x1C, 0xF0, 0x1C]);
    assert_eq!(
        keys(&outputs),
        [
            (Key::A, Transition::Pressed),
            (Key::A, Transition::Released)
        ]
    );
    assert_eq!(keyboard.anomalies(), 0);
}

#[test]
fn every_base_code_of_the_table_maps_to_its_key() {
    let table: &[(u8, Key)] = &[
        (0x01, Key::F9),
        (0x03, Key::F5),
        (0x04, Key::F3),
        (0x05, Key::F1),
        (0x06, Key::F2),
        (0x07, Key::F12),
        (0x09, Key::F10),
        (0x0A, Key::F8),
        (0x0B, Key::F6),
        (0x0C, Key::F4),
        (0x0D, Key::TAB),
        (0x0E, Key::GRAVE),
        (0x11, Key::LEFT_ALT),
        (0x12, Key::LEFT_SHIFT),
        (0x14, Key::LEFT_CONTROL),
        (0x15, Key::Q),
        (0x16, Key::DIGIT_1),
        (0x1A, Key::Z),
        (0x1B, Key::S),
        (0x1C, Key::A),
        (0x1D, Key::W),
        (0x1E, Key::DIGIT_2),
        (0x21, Key::C),
        (0x22, Key::X),
        (0x23, Key::D),
        (0x24, Key::E),
        (0x25, Key::DIGIT_4),
        (0x26, Key::DIGIT_3),
        (0x29, Key::SPACE),
        (0x2A, Key::V),
        (0x2B, Key::F),
        (0x2C, Key::T),
        (0x2D, Key::R),
        (0x2E, Key::DIGIT_5),
        (0x31, Key::N),
        (0x32, Key::B),
        (0x33, Key::H),
        (0x34, Key::G),
        (0x35, Key::Y),
        (0x36, Key::DIGIT_6),
        (0x3A, Key::M),
        (0x3B, Key::J),
        (0x3C, Key::U),
        (0x3D, Key::DIGIT_7),
        (0x3E, Key::DIGIT_8),
        (0x41, Key::COMMA),
        (0x42, Key::K),
        (0x43, Key::I),
        (0x44, Key::O),
        (0x45, Key::DIGIT_0),
        (0x46, Key::DIGIT_9),
        (0x49, Key::PERIOD),
        (0x4A, Key::SLASH),
        (0x4B, Key::L),
        (0x4C, Key::SEMICOLON),
        (0x4D, Key::P),
        (0x4E, Key::MINUS),
        (0x52, Key::APOSTROPHE),
        (0x54, Key::LEFT_BRACKET),
        (0x55, Key::EQUAL),
        (0x58, Key::CAPS_LOCK),
        (0x59, Key::RIGHT_SHIFT),
        (0x5A, Key::ENTER),
        (0x5B, Key::RIGHT_BRACKET),
        (0x5D, Key::BACKSLASH),
        (0x61, Key::NON_US_BACKSLASH),
        (0x66, Key::BACKSPACE),
        (0x69, Key::KEYPAD_1),
        (0x6B, Key::KEYPAD_4),
        (0x6C, Key::KEYPAD_7),
        (0x70, Key::KEYPAD_0),
        (0x71, Key::KEYPAD_PERIOD),
        (0x72, Key::KEYPAD_2),
        (0x73, Key::KEYPAD_5),
        (0x74, Key::KEYPAD_6),
        (0x75, Key::KEYPAD_8),
        (0x76, Key::ESCAPE),
        (0x77, Key::NUM_LOCK),
        (0x78, Key::F11),
        (0x79, Key::KEYPAD_PLUS),
        (0x7A, Key::KEYPAD_3),
        (0x7B, Key::KEYPAD_MINUS),
        (0x7C, Key::KEYPAD_ASTERISK),
        (0x7D, Key::KEYPAD_9),
        (0x7E, Key::SCROLL_LOCK),
        (0x83, Key::F7),
    ];
    for &(code, key) in table {
        let mut keyboard = Keyboard::new();
        let outputs = feed(&mut keyboard, &[code, 0xF0, code]);
        assert_eq!(
            keys(&outputs),
            [(key, Transition::Pressed), (key, Transition::Released)],
            "code {code:#04x}"
        );
    }
    // Deux codes ne donnent jamais la même touche.
    let mut usages: Vec<u8> = table.iter().map(|&(_, key)| key.usage()).collect();
    usages.sort_unstable();
    usages.dedup();
    assert_eq!(usages.len(), table.len());
}

#[test]
fn every_extended_code_of_the_table_maps_to_its_key() {
    let table: &[(u8, Key)] = &[
        (0x11, Key::RIGHT_ALT),
        (0x14, Key::RIGHT_CONTROL),
        (0x1F, Key::LEFT_GUI),
        (0x27, Key::RIGHT_GUI),
        (0x2F, Key::APPLICATION),
        (0x4A, Key::KEYPAD_SLASH),
        (0x5A, Key::KEYPAD_ENTER),
        (0x69, Key::END),
        (0x6B, Key::LEFT),
        (0x6C, Key::HOME),
        (0x70, Key::INSERT),
        (0x71, Key::DELETE),
        (0x72, Key::DOWN),
        (0x74, Key::RIGHT),
        (0x75, Key::UP),
        (0x7A, Key::PAGE_DOWN),
        (0x7C, Key::PRINT_SCREEN),
        (0x7D, Key::PAGE_UP),
        (0x7E, Key::PAUSE),
    ];
    for &(code, key) in table {
        let mut keyboard = Keyboard::new();
        let outputs = feed(&mut keyboard, &[0xE0, code, 0xE0, 0xF0, code]);
        assert_eq!(
            keys(&outputs),
            [(key, Transition::Pressed), (key, Transition::Released)],
            "code E0 {code:#04x}"
        );
    }
}

#[test]
fn unknown_codes_are_counted_and_give_nothing() {
    let mut keyboard = Keyboard::new();
    // 0x02 n'est pas un code du jeu 2 ; E0 3A est une touche multimédia non
    // traduite : son second octet ne doit pas devenir la touche M.
    assert!(
        feed(
            &mut keyboard,
            &[0x02, 0xE0, 0x3A, 0xE0, 0xF0, 0x3A, 0xF0, 0x02]
        )
        .is_empty()
    );
    assert_eq!(keyboard.anomalies(), 4);
    assert!(keyboard.pressed().next().is_none());
}

#[test]
fn print_screen_ignores_the_fake_shifts() {
    let mut keyboard = Keyboard::new();
    let outputs = feed(
        &mut keyboard,
        &[0xE0, 0x12, 0xE0, 0x7C, 0xE0, 0xF0, 0x7C, 0xE0, 0xF0, 0x12],
    );
    assert_eq!(
        keys(&outputs),
        [
            (Key::PRINT_SCREEN, Transition::Pressed),
            (Key::PRINT_SCREEN, Transition::Released)
        ]
    );
    assert_eq!(keyboard.anomalies(), 0);
    assert!(!keyboard.modifiers().shift());
}

#[test]
fn pause_is_pressed_after_three_bytes_and_released_after_eight() {
    let mut keyboard = Keyboard::new();
    assert!(feed(&mut keyboard, &[0xE1, 0x14]).is_empty());
    assert_eq!(
        keys(&feed(&mut keyboard, &[0x77])),
        [(Key::PAUSE, Transition::Pressed)]
    );
    // Le 0x14 de la suite n'est pas la touche Contrôle.
    assert!(!keyboard.modifiers().control());
    assert!(feed(&mut keyboard, &[0xE1, 0xF0, 0x14, 0xF0]).is_empty());
    assert_eq!(
        keys(&feed(&mut keyboard, &[0x77])),
        [(Key::PAUSE, Transition::Released)]
    );
    assert_eq!(keyboard.anomalies(), 0);
}

#[test]
fn broken_pause_before_its_press_restarts_on_the_offending_byte() {
    let mut keyboard = Keyboard::new();
    // E1 puis un A : la suite est abandonnée, le A est une frappe.
    let outputs = feed(&mut keyboard, &[0xE1, 0x1C]);
    assert_eq!(keys(&outputs), [(Key::A, Transition::Pressed)]);
    assert_eq!(keyboard.anomalies(), 1);
}

#[test]
fn broken_pause_after_its_press_loses_the_state() {
    let mut keyboard = Keyboard::new();
    feed(&mut keyboard, &[0x12, 0xE1, 0x14, 0x77, 0xE1]);
    assert!(keyboard.is_pressed(Key::PAUSE));
    assert_eq!(feed(&mut keyboard, &[0x1C]), [Output::Lost]);
    assert!(keyboard.pressed().next().is_none());
    assert!(!keyboard.modifiers().shift());
    assert_eq!(keyboard.anomalies(), 1);
}

#[test]
fn held_key_repeats_without_a_second_press() {
    let mut keyboard = Keyboard::new();
    let outputs = feed(&mut keyboard, &[0x1C, 0x1C, 0x1C, 0xF0, 0x1C]);
    assert_eq!(
        keys(&outputs),
        [
            (Key::A, Transition::Pressed),
            (Key::A, Transition::Repeated),
            (Key::A, Transition::Repeated),
            (Key::A, Transition::Released),
        ]
    );
}

#[test]
fn release_of_a_key_that_is_not_held_is_dropped() {
    let mut keyboard = Keyboard::new();
    assert!(feed(&mut keyboard, &[0xF0, 0x1C, 0xE0, 0xF0, 0x75]).is_empty());
    assert_eq!(keyboard.anomalies(), 2);
}

#[test]
fn modifiers_follow_each_side() {
    let mut keyboard = Keyboard::new();
    feed(&mut keyboard, &[0x12]);
    assert!(keyboard.modifiers().shift());
    feed(&mut keyboard, &[0x59]);
    feed(&mut keyboard, &[0xF0, 0x12]);
    // Le Maj de droite est encore tenu.
    assert!(keyboard.modifiers().shift());
    feed(&mut keyboard, &[0xF0, 0x59]);
    assert!(!keyboard.modifiers().shift());

    feed(&mut keyboard, &[0xE0, 0x14]);
    assert!(keyboard.modifiers().control());
    assert_eq!(keyboard.modifiers().bits(), 0b0001_0000);
    feed(&mut keyboard, &[0x11, 0xE0, 0x1F]);
    assert!(keyboard.modifiers().alt());
    assert!(keyboard.modifiers().gui());
    assert_eq!(keyboard.modifiers().bits(), 0b0001_1100);
}

#[test]
fn event_carries_the_modifiers_after_the_transition() {
    let mut keyboard = Keyboard::new();
    let outputs = feed(&mut keyboard, &[0x12, 0x1C, 0xF0, 0x12]);
    let modifiers: Vec<bool> = outputs
        .iter()
        .map(|output| match output {
            Output::Key(event) => event.modifiers.shift(),
            other => panic!("sortie inattendue : {other:?}"),
        })
        .collect();
    assert_eq!(modifiers, [true, true, false]);
}

#[test]
fn locks_toggle_on_press_only() {
    let mut keyboard = Keyboard::new();
    assert_eq!(keyboard.locks().leds(), 0);
    // Appui, deux répétitions, relâchement : une seule bascule.
    feed(&mut keyboard, &[0x58, 0x58, 0x58, 0xF0, 0x58]);
    assert!(keyboard.locks().caps);
    assert_eq!(keyboard.locks().leds(), 0b100);
    feed(&mut keyboard, &[0x77, 0xF0, 0x77, 0x7E, 0xF0, 0x7E]);
    assert_eq!(keyboard.locks().leds(), 0b111);
    feed(&mut keyboard, &[0x58, 0xF0, 0x58]);
    assert!(!keyboard.locks().caps);
    assert_eq!(keyboard.locks().leds(), 0b011);
}

#[test]
fn controller_responses_are_reported() {
    let mut keyboard = Keyboard::new();
    assert_eq!(
        feed(&mut keyboard, &[0xFA, 0xEE, 0xFE, 0xFC, 0xFD]),
        [
            Output::Response(Response::Acknowledge),
            Output::Response(Response::Echo),
            Output::Response(Response::Resend),
            Output::Response(Response::SelfTestFailed),
            Output::Response(Response::SelfTestFailed),
        ]
    );
    assert_eq!(keyboard.anomalies(), 0);
}

#[test]
fn self_test_passed_means_the_keyboard_restarted() {
    let mut keyboard = Keyboard::new();
    feed(&mut keyboard, &[0x12, 0x1C]);
    assert_eq!(
        feed(&mut keyboard, &[0xAA]),
        [Output::Response(Response::SelfTestPassed)]
    );
    // Le clavier vient de redémarrer : plus aucune touche tenue.
    assert!(keyboard.pressed().next().is_none());
    assert!(!keyboard.modifiers().shift());
}

#[test]
fn overrun_releases_everything() {
    for overrun in [0x00, 0xFF] {
        let mut keyboard = Keyboard::new();
        feed(&mut keyboard, &[0x12, 0x1C, 0x58]);
        assert_eq!(feed(&mut keyboard, &[overrun]), [Output::Lost]);
        assert!(keyboard.pressed().next().is_none());
        assert_eq!(keyboard.modifiers().bits(), 0);
        // Les verrous sont un état du système, pas des touches tenues.
        assert!(keyboard.locks().caps);
        // Après la perte, un appui est un appui, pas une répétition.
        assert_eq!(
            keys(&feed(&mut keyboard, &[0x1C])),
            [(Key::A, Transition::Pressed)]
        );
    }
}

#[test]
fn special_byte_inside_a_prefix_restarts_on_it() {
    let mut keyboard = Keyboard::new();
    // F0 puis E0 75 : le relâchement est abandonné, la flèche est frappée.
    let outputs = feed(&mut keyboard, &[0xF0, 0xE0, 0x75]);
    assert_eq!(keys(&outputs), [(Key::UP, Transition::Pressed)]);
    // E0 puis un accusé : la suite est abandonnée, l'accusé est rendu.
    assert_eq!(
        feed(&mut keyboard, &[0xE0, 0xFA]),
        [Output::Response(Response::Acknowledge)]
    );
    assert_eq!(keyboard.anomalies(), 2);
}

#[test]
fn reset_forgets_a_pending_prefix_and_the_held_keys() {
    let mut keyboard = Keyboard::new();
    feed(&mut keyboard, &[0x12, 0xF0]);
    keyboard.reset();
    assert!(keyboard.pressed().next().is_none());
    // Sans le préfixe oublié, ce serait un relâchement.
    assert_eq!(
        keys(&feed(&mut keyboard, &[0x1C])),
        [(Key::A, Transition::Pressed)]
    );
}

#[test]
fn pressed_lists_the_held_keys_in_usage_order() {
    let mut keyboard = Keyboard::new();
    feed(&mut keyboard, &[0x12, 0x1C, 0xE0, 0x75]);
    let held: Vec<Key> = keyboard.pressed().collect();
    assert_eq!(held, [Key::A, Key::UP, Key::LEFT_SHIFT]);
}
