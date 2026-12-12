//! Paquets de la souris PS/2 : trois octets, molette, cinq boutons.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use quartz_ps2::mouse::{Decoder, Motion, Protocol};

fn feed(decoder: &mut Decoder, bytes: &[u8]) -> Vec<Motion> {
    bytes
        .iter()
        .filter_map(|&byte| decoder.feed(byte))
        .collect()
}

#[test]
fn standard_packet_gives_buttons_and_signed_motion() {
    let mut decoder = Decoder::new(Protocol::Standard);
    // Bouton gauche, dx = +5, dy = -3 (bit de signe de Y).
    let motions = feed(&mut decoder, &[0b0010_1001, 5, 0xFD]);
    assert_eq!(motions.len(), 1);
    let motion = motions[0];
    assert_eq!((motion.dx, motion.dy, motion.wheel), (5, -3, 0));
    assert!(motion.buttons.left());
    assert!(!motion.buttons.right());
    assert!(!motion.buttons.middle());
    assert!(!motion.overflowed);
}

#[test]
fn motion_covers_the_nine_bit_range() {
    let mut decoder = Decoder::new(Protocol::Standard);
    let motions = feed(
        &mut decoder,
        &[0b0001_1000, 0x00, 0xFF, 0b0010_1000, 0xFF, 0x00],
    );
    assert_eq!((motions[0].dx, motions[0].dy), (-256, 255));
    assert_eq!((motions[1].dx, motions[1].dy), (255, -256));
}

#[test]
fn all_three_buttons_are_read() {
    let mut decoder = Decoder::new(Protocol::Standard);
    let motion = feed(&mut decoder, &[0b0000_1111, 0, 0])[0];
    assert!(motion.buttons.left() && motion.buttons.right() && motion.buttons.middle());
    assert_eq!(motion.buttons.bits(), 0b111);
}

#[test]
fn overflow_drops_the_motion_and_keeps_the_buttons() {
    let mut decoder = Decoder::new(Protocol::Standard);
    let motion = feed(&mut decoder, &[0b0100_1010, 200, 7])[0];
    assert!(motion.overflowed);
    assert_eq!((motion.dx, motion.dy), (0, 0));
    assert!(motion.buttons.right());
    assert_eq!(decoder.anomalies(), 1);
}

#[test]
fn wheel_packet_has_a_fourth_signed_byte() {
    let mut decoder = Decoder::new(Protocol::Wheel);
    let motions = feed(&mut decoder, &[0x08, 1, 2, 0xFF, 0x08, 0, 0, 0x01]);
    assert_eq!((motions[0].dx, motions[0].dy, motions[0].wheel), (1, 2, -1));
    assert_eq!(motions[1].wheel, 1);
}

#[test]
fn five_button_packet_has_a_nibble_wheel_and_two_more_buttons() {
    let mut decoder = Decoder::new(Protocol::FiveButton);
    let motions = feed(
        &mut decoder,
        &[0x08, 0, 0, 0b0001_1111, 0x08, 0, 0, 0b0010_0111],
    );
    assert_eq!(motions[0].wheel, -1);
    assert!(motions[0].buttons.fourth() && !motions[0].buttons.fifth());
    assert_eq!(motions[1].wheel, 7);
    assert!(!motions[1].buttons.fourth() && motions[1].buttons.fifth());
}

#[test]
fn five_button_packet_with_reserved_bits_is_dropped() {
    let mut decoder = Decoder::new(Protocol::FiveButton);
    assert!(feed(&mut decoder, &[0x08, 1, 1, 0b0100_0000]).is_empty());
    assert_eq!(decoder.anomalies(), 1);
    // Le paquet suivant est lu depuis son premier octet.
    assert_eq!(feed(&mut decoder, &[0x08, 1, 1, 0]).len(), 1);
}

#[test]
fn first_byte_without_its_sync_bit_is_skipped() {
    let mut decoder = Decoder::new(Protocol::Standard);
    // Trois octets parasites (bit 3 nul), puis un vrai paquet.
    let motions = feed(&mut decoder, &[0x00, 0xF7, 0x10, 0x09, 4, 4]);
    assert_eq!(motions.len(), 1);
    assert_eq!((motions[0].dx, motions[0].dy), (4, 4));
    assert_eq!(decoder.anomalies(), 3);
}

#[test]
fn reset_drops_a_partial_packet() {
    let mut decoder = Decoder::new(Protocol::Standard);
    assert!(feed(&mut decoder, &[0x08, 9]).is_empty());
    decoder.reset();
    let motions = feed(&mut decoder, &[0x09, 1, 2]);
    assert_eq!((motions[0].dx, motions[0].dy), (1, 2));
    assert!(motions[0].buttons.left());
}

#[test]
fn protocol_can_change_after_detection() {
    let mut decoder = Decoder::new(Protocol::Standard);
    assert!(feed(&mut decoder, &[0x08, 1]).is_empty());
    // Le changement de protocole abandonne le paquet en cours.
    decoder.set_protocol(Protocol::Wheel);
    assert_eq!(decoder.protocol(), Protocol::Wheel);
    assert!(feed(&mut decoder, &[0x08, 0, 0]).is_empty());
    assert_eq!(feed(&mut decoder, &[0x02])[0].wheel, 2);
}

#[test]
fn packet_lengths() {
    assert_eq!(Protocol::Standard.packet_len(), 3);
    assert_eq!(Protocol::Wheel.packet_len(), 4);
    assert_eq!(Protocol::FiveButton.packet_len(), 4);
}
