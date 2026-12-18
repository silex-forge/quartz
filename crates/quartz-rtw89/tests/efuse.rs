//! L'efuse : lecture octet par octet, carte logique, adresse MAC.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod sim;

use quartz_essai::campaign;
use quartz_rtw89::Error;
use quartz_rtw89::efuse::{self, Info, LOGICAL_SIZE, PHYSICAL_SIZE, SEC_CTRL_SIZE};
use sim::{EFUSE_CTRL, Sim};

/// Un bloc de la carte physique : en-tête de deux octets (bloc logique
/// `block`, mots présents `words`), puis les mots présents.
fn block(block: u8, words: [Option<[u8; 2]>; 4]) -> Vec<u8> {
    let mut absent = 0u8;
    for (index, word) in words.iter().enumerate() {
        if word.is_none() {
            absent |= 1 << index;
        }
    }
    let mut bytes = vec![0x30 | block >> 4, (block & 0x0F) << 4 | absent];
    for word in words.iter().flatten() {
        bytes.extend_from_slice(word);
    }
    bytes
}

fn physical(blocks: &[Vec<u8>]) -> Vec<u8> {
    let mut map = vec![0xFF; PHYSICAL_SIZE];
    let mut at = SEC_CTRL_SIZE;
    for bytes in blocks {
        map[at..at + bytes.len()].copy_from_slice(bytes);
        at += bytes.len();
    }
    map
}

#[test]
fn present_words_land_at_block_times_eight_plus_word_times_two() {
    // Bloc 0x80 = octets logiques 0x400 à 0x407 : l'adresse MAC.
    let map = physical(&[
        block(
            0x80,
            [
                Some([0x00, 0xE0]),
                Some([0x4C, 0x12]),
                Some([0x34, 0x56]),
                None,
            ],
        ),
        block(0x59, [None, None, Some([0x02, 0x7F]), None]),
    ]);
    let mut logical = [0xFFu8; LOGICAL_SIZE];
    efuse::logical(&map, &mut logical).unwrap();
    assert_eq!(
        &logical[0x400..0x406],
        &[0x00, 0xE0, 0x4C, 0x12, 0x34, 0x56]
    );
    assert_eq!(
        &logical[0x406..0x408],
        &[0xFF, 0xFF],
        "mot absent : laissé à un"
    );
    assert_eq!(logical[0x2CC], 0x02);
    assert_eq!(logical[0x2CD], 0x7F);
    assert!(logical[..0x2CC].iter().all(|byte| *byte == 0xFF));
}

#[test]
fn the_info_reads_mac_address_rfe_type_and_crystal_trim() {
    let mut logical = [0xFFu8; LOGICAL_SIZE];
    logical[0x400..0x406].copy_from_slice(&[2, 0, 0, 0xAA, 0xBB, 0xCC]);
    logical[0x2CA] = 2;
    logical[0x2B9] = 0x3F;
    logical[0x2CB..0x2CD].copy_from_slice(b"FR");
    assert_eq!(
        efuse::info(&logical),
        Info {
            mac: [2, 0, 0, 0xAA, 0xBB, 0xCC],
            rfe_type: 2,
            xtal_cap: 0x3F,
            country: *b"FR",
        }
    );
}

#[test]
fn a_block_running_past_the_map_is_refused() {
    let mut map = vec![0xFF; PHYSICAL_SIZE];
    let end = PHYSICAL_SIZE - SEC_CTRL_SIZE;
    // Des blocs sans mot jusqu'à deux octets de la fin, puis un en-tête
    // qui annonce quatre mots.
    for at in (SEC_CTRL_SIZE..end - 2).step_by(2) {
        map[at] = 0x30;
        map[at + 1] = 0x0F;
    }
    map[end - 2] = 0x30;
    map[end - 1] = 0x00;
    let mut logical = [0u8; LOGICAL_SIZE];
    assert_eq!(efuse::logical(&map, &mut logical), Err(Error::Corrupt));
}

#[test]
fn any_physical_map_decodes_or_is_refused_without_panicking() {
    campaign("efuse_logical", |rng| {
        let mut map = vec![0xFF; PHYSICAL_SIZE];
        let len = rng.index(600);
        for byte in &mut map[SEC_CTRL_SIZE..SEC_CTRL_SIZE + len] {
            *byte = rng.byte();
        }
        let mut logical = [0u8; LOGICAL_SIZE];
        let _ = efuse::logical(&map, &mut logical);
    });
}

#[test]
fn the_physical_map_is_read_byte_by_byte_under_efuse_power() {
    let mut sim = Sim::new();
    sim.efuse[0] = 0x11;
    sim.efuse[1] = 0x22;
    sim.efuse[2] = 0x33;
    let mut bytes = [0u8; 3];
    efuse::read(&mut sim, 0, &mut bytes).unwrap();
    assert_eq!(bytes, [0x11, 0x22, 0x33]);
    // Adresse aux bits 16 à 26, prêt (bit 29) baissé à chaque demande.
    assert_eq!(
        sim.writes_to(EFUSE_CTRL),
        vec![0x0000_0000, 0x0001_0000, 0x0002_0000]
    );
    // Alimentation de l'efuse rendue : EV2EF baissés, isolation levée.
    assert_eq!(sim.reg(0x00) & 0xC100, 0x0100);
    assert_eq!(sim.reg(0xCC) & 4, 0);
}

#[test]
fn an_efuse_that_never_answers_times_out() {
    let mut sim = Sim::new();
    sim.efuse_stuck = true;
    let mut bytes = [0u8; 1];
    assert_eq!(efuse::read(&mut sim, 0, &mut bytes), Err(Error::Timeout));
}

#[test]
fn a_header_with_either_byte_erased_ends_the_map() {
    let mut map = physical(&[
        vec![0x30, 0xFF],
        block(0x80, [Some([1, 2]), None, None, None]),
    ]);
    let mut logical = [0xFFu8; LOGICAL_SIZE];
    efuse::logical(&map, &mut logical).unwrap();
    assert!(logical.iter().all(|byte| *byte == 0xFF));
    map[SEC_CTRL_SIZE] = 0xFF;
    map[SEC_CTRL_SIZE + 1] = 0x30;
    efuse::logical(&map, &mut logical).unwrap();
    assert!(logical.iter().all(|byte| *byte == 0xFF));
}
