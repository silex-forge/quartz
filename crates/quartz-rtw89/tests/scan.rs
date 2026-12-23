// SPDX-License-Identifier: BSD-3-Clause
//! Essais du balayage : en-têtes H2C, liste des canaux, ordre de balayage,
//! lecture des tampons reçus et des balises.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::panic
)]

use quartz_80211::networks;
use quartz_essai::campaign;
use quartz_rtw89::Error;
use quartz_rtw89::h2c::Sequence;
use quartz_rtw89::rx::{self, C2h, Event, Packet};
use quartz_rtw89::scan::{self, CHANNELS};

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// Un tampon tel que la carte l'écrit : mot de tête, descripteur court
/// (ou long), `drv_info` mots de 8 octets, puis `data`.
fn buffer(kind: u32, data: &[u8], long: bool, drv_info: u32, dword1: u32, dword3: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(0xC000u32 | data.len() as u32).to_le_bytes());
    let dword0 = data.len() as u32 | kind << 24 | drv_info << 28 | u32::from(long) << 31;
    out.extend_from_slice(&dword0.to_le_bytes());
    out.extend_from_slice(&dword1.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&dword3.to_le_bytes());
    if long {
        out.extend_from_slice(&[0; 16]);
    }
    out.extend(std::iter::repeat_n(0xEE, drv_info as usize * 8));
    out.extend_from_slice(data);
    out
}

fn c2h(class: u32, func: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(1 | class << 2 | func << 8).to_le_bytes());
    out.extend_from_slice(&(8 + body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
    out
}

#[test]
fn h2c_headers_count_and_ask_a_receipt_one_time_in_four() {
    let mut seq = Sequence::default();
    let (first, n) = seq.header(1, 9, 0x17, true, 28);
    assert_eq!(n, 0);
    assert_eq!(word(&first, 0), 1 | 9 << 2 | 0x17 << 8);
    assert_eq!(word(&first, 4), 36 | 1 << 14 | 1 << 15);
    let (second, n) = seq.header(1, 8, 4, false, 4);
    assert_eq!(n, 1);
    assert_eq!(word(&second, 0), 1 | 8 << 2 | 4 << 8 | 1 << 24);
    assert_eq!(word(&second, 4), 12);
    for _ in 0..2 {
        let _ = seq.header(1, 0, 0, false, 0);
    }
    let (fifth, n) = seq.header(1, 0, 0, false, 0);
    assert_eq!(n, 4);
    assert_ne!(word(&fifth, 4) & 1 << 14, 0);
}

#[test]
fn passive_channels_are_listed_like_linux() {
    let six = scan::channel_entry(6);
    // Sans requête de sonde, chaque canal est écouté un intervalle de
    // balise entier (RTW89_DFS_CHAN_TIME), pas les 45 ms d'un balayage actif.
    assert_eq!(word(&six, 0), 105 | 6 << 16 | 6 << 24);
    assert_eq!(word(&six, 4), 0x1F << 3 | 1 << 12 | 1 << 13 | 0xFF << 16);
    assert_eq!(word(&six, 8), 0xFFFF_FFFF);
    assert_eq!(word(&six, 12), 0xFFFF_FFFF);
    assert_eq!(&six[16..], &[0; 12]);
    let dfs = scan::channel_entry(100);
    assert_eq!(word(&dfs, 0), 105 | 20 << 8 | 100 << 16 | 100 << 24);
    assert_eq!(
        word(&dfs, 4),
        0x1F << 3 | 1 << 12 | 1 << 13 | 1 << 14 | 0xFF << 16 | 1 << 24
    );
    let free = scan::channel_entry(36);
    assert_eq!(word(&free, 4) & 1 << 24, 0);
    assert_eq!(CHANNELS.iter().filter(|c| **c <= 14).count(), 13);
}

#[test]
fn the_scan_order_starts_or_stops() {
    let start = scan::scan_order(true);
    assert_eq!(word(&start, 0), 1 << 20);
    assert_eq!(word(&start, 4), 1 | 0xFF << 24);
    assert!(start[8..].iter().all(|b| *b == 0));
    assert_eq!(word(&scan::scan_order(false), 0), 0);
}

#[test]
fn a_frame_is_given_without_its_checksum() {
    let data = [1, 2, 3, 4, 5, 6, 0xA, 0xB, 0xC, 0xD];
    let buf = buffer(0, &data, false, 0, 3 << 4, 0);
    assert_eq!(
        rx::parse(&buf),
        Ok(Packet::Frame {
            frame: &data[..6],
            ppdu: 3
        })
    );
    let long = buffer(0, &data, true, 2, 0, 0);
    assert_eq!(
        rx::parse(&long),
        Ok(Packet::Frame {
            frame: &data[..6],
            ppdu: 0
        })
    );
}

#[test]
fn damaged_or_foreign_packets_are_ignored() {
    let data = [0u8; 10];
    assert_eq!(
        rx::parse(&buffer(0, &data, false, 0, 0, 1 << 9)),
        Ok(Packet::Other)
    );
    assert_eq!(
        rx::parse(&buffer(0, &data[..3], false, 0, 0, 0)),
        Ok(Packet::Other)
    );
    assert_eq!(
        rx::parse(&buffer(7, &data, false, 0, 0, 0)),
        Ok(Packet::Other)
    );
}

#[test]
fn lengths_beyond_the_buffer_are_refused() {
    let mut buf = buffer(0, &[0; 10], false, 0, 0, 0);
    buf.truncate(buf.len() - 1);
    assert_eq!(rx::parse(&buf), Err(Error::Corrupt));
    let mut split = buffer(0, &[0; 10], false, 0, 0, 0);
    split[1] &= !0x40;
    assert_eq!(rx::parse(&split), Err(Error::Corrupt));
    assert_eq!(rx::parse(&[0xFF; 7]), Err(Error::Corrupt));
}

#[test]
fn firmware_messages_are_read() {
    let done = c2h(
        0,
        1,
        &(9u32 << 2 | 0x17 << 8 | 0x05 << 16 | 42 << 24).to_le_bytes(),
    );
    let received = buffer(10, &done, false, 0, 0, 0);
    let Ok(Packet::C2h(message)) = rx::parse(&received) else {
        panic!("pas un message");
    };
    assert_eq!((message.cat, message.class, message.func), (1, 0, 1));
    assert_eq!(
        rx::event(&message),
        Ok(Event::Done {
            class: 9,
            func: 0x17,
            status: 5,
            seq: 42
        })
    );
    let enter = c2h(1, 9, &(11u32 | 3 << 16).to_le_bytes());
    let message = C2h {
        cat: 1,
        class: 1,
        func: 9,
        body: &enter[8..],
    };
    assert_eq!(rx::event(&message), Ok(Event::EnterChannel(11)));
    let end = (5u32 << 16).to_le_bytes();
    let message = C2h {
        cat: 1,
        class: 1,
        func: 9,
        body: &end,
    };
    assert_eq!(rx::event(&message), Ok(Event::ScanEnd));
    let short = C2h {
        cat: 1,
        class: 0,
        func: 1,
        body: &[1, 2],
    };
    assert_eq!(rx::event(&short), Err(Error::Corrupt));
    let other = C2h {
        cat: 1,
        class: 0,
        func: 2,
        body: &[],
    };
    assert_eq!(rx::event(&other), Ok(Event::Other));
    assert_eq!(
        rx::event(&C2h {
            cat: 1,
            class: 0,
            func: 0,
            body: &[]
        }),
        Ok(Event::Received)
    );
}

#[test]
fn a_c2h_longer_than_its_packet_is_refused() {
    let mut message = c2h(0, 1, &[0; 4]);
    message[4] = 200;
    assert_eq!(
        rx::parse(&buffer(10, &message, false, 0, 0, 0)),
        Err(Error::Corrupt)
    );
}

#[test]
fn the_signal_comes_from_path_a() {
    // Sans informations MAC : rapport PHY valide, RSSI A = 100 -> -60 dBm.
    let mut report = vec![0x80, 0, 0, 0, 100, 0, 0, 0];
    assert_eq!(rx::signal(&report, false), Some(-60));
    report[0] = 0;
    assert_eq!(rx::signal(&report, false), None);
    // Avec informations MAC : un utilisateur (+4, +4 pour l'impair),
    // compteurs (+96), PLCP d'un mot de 8 octets.
    let mut mac = vec![0u8; 8 + 8 + 96 + 8];
    mac[0] = 1;
    mac[3] = 0x20;
    mac[6] = 1;
    mac.extend_from_slice(&[0x80, 0, 0, 0, 40, 0, 0, 0]);
    assert_eq!(rx::signal(&mac, true), Some(-90));
    assert_eq!(rx::signal(&mac[..20], true), None);
}

#[test]
fn fuzz_received_buffers_never_escape() {
    campaign("rx", |rng| {
        let len = rng.index(200);
        let mut buf: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
        if buf.len() >= 4 && rng.chance(1, 2) {
            buf[1] |= 0xC0;
        }
        if let Ok(Packet::C2h(message)) = rx::parse(&buf) {
            let _ = rx::event(&message);
        }
        let _ = rx::signal(&buf, rng.chance(1, 2));
        if let Some(network) = networks::network(&buf, 1) {
            assert!(network.ssid().len() <= 32);
        }
    });
}

#[test]
fn the_rx_descriptor_says_whether_the_card_decrypted() {
    // Tampon : mot de tête, descripteur court (dword3 : bit 2 HW_DEC,
    // bit 1 SW_DEC, bit 10 ICV_ERR), une trame de 8 octets.
    let buffer = |dword3: u32| {
        let mut out = Vec::new();
        out.extend_from_slice(&(0xC000u32 | 28).to_le_bytes());
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(&dword3.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out
    };
    assert_eq!(rx::decrypted(&buffer(1 << 2)), Ok(true));
    assert_eq!(rx::decrypted(&buffer(0)), Ok(false));
    assert_eq!(rx::decrypted(&buffer(1 << 2 | 1 << 1)), Ok(false));
    assert_eq!(rx::decrypted(&buffer(1 << 2 | 1 << 10)), Ok(false));
    assert_eq!(rx::decrypted(&[0; 10]), Err(Error::Corrupt));
}
