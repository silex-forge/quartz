// SPDX-License-Identifier: BSD-3-Clause
//! Ce que la carte simulée entend ne va ni au journal ni dans une sortie
//! `Debug` : ni nom de réseau, ni adresse entière, ni trame.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod sim;

use quartz_80211::discreet;
use quartz_80211::networks::Network;
use quartz_essai::leaks;
use quartz_rtw89::assoc::Bss;
use quartz_rtw89::efuse::Info;
use quartz_rtw89::pci::{self, Commands};
use quartz_rtw89::rx;
use quartz_rtw89::station::{Heard, Link};
use sim::{Sim, c2h_buffer, rx_buffer};

const MAC: [u8; 6] = [2, 0x11, 0x22, 0x93, 0xA4, 0xB5];
const BSSID: [u8; 6] = [0x02, 0xA1, 0xB2, 0xC3, 0xD4, 0xE5];

fn beacon(ssid: &[u8]) -> Vec<u8> {
    let mut frame = vec![0x80, 0, 0, 0];
    frame.extend_from_slice(&[0xFF; 6]);
    frame.extend_from_slice(&BSSID);
    frame.extend_from_slice(&BSSID);
    frame.extend_from_slice(&[0; 2 + 8 + 2]);
    frame.extend_from_slice(&0x11u16.to_le_bytes());
    frame.extend_from_slice(&[0, ssid.len() as u8]);
    frame.extend_from_slice(ssid);
    frame.extend_from_slice(&[3, 1, 6, 48, 2, 1, 0]);
    frame.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    frame
}

fn names() -> [Vec<u8>; 4] {
    [
        b"maison".to_vec(),
        b"\x1b[2J\x1b]0;x\x07".to_vec(),
        b"a\nwifi: keys installed".to_vec(),
        vec![b'%'; 32],
    ]
}

/// Le réseau que la carte simulée rend après avoir entendu `name`.
fn heard(name: &[u8]) -> Network {
    let mut sim = Sim::new();
    pci::pre_init(&mut sim).unwrap();
    sim.running = true;
    sim.scan_packets = vec![
        c2h_buffer(1, 9, &(1u32 | 3 << 16).to_le_bytes()),
        rx_buffer(0, 2, &beacon(name)),
    ];
    let mut link = Link::new(Commands::new());
    let mut buffer = Box::new([0; pci::RX_BUFFER_BYTES]);
    let mut seen = Vec::new();
    link.scan(&mut sim, &mut buffer, &mut Heard::default(), |n| {
        seen.push(n);
    })
    .unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].ssid(), name);
    seen[0]
}

fn silent(text: &[u8], name: &[u8]) {
    for secret in [name, &BSSID[3..], &MAC[3..]] {
        assert!(!leaks(text, secret), "{}", text.escape_ascii());
    }
}

#[test]
fn debug_of_what_the_card_heard_is_silent() {
    for name in names() {
        let network = heard(&name);
        silent(format!("{network:?} {network:#?}").as_bytes(), &name);
        let packet = rx_buffer(0, 2, &beacon(&name));
        let packet = rx::parse(&packet).unwrap();
        silent(format!("{packet:?} {packet:#?}").as_bytes(), &name);
        // Un message du micrologiciel peut recopier une trame.
        let message = c2h_buffer(1, 9, &name);
        let message = rx::parse(&message).unwrap();
        silent(format!("{message:?}").as_bytes(), &name);
        let info = Info {
            mac: MAC,
            rfe_type: 2,
            xtal_cap: 0x40,
            country: [0xFF; 2],
        };
        let bss = Bss {
            bssid: BSSID,
            band: quartz_80211::Band::Band5G,
            beacon_int: 100,
            dtim_period: 1,
        };
        silent(format!("{info:?} {bss:?}").as_bytes(), &name);
    }
}

/// Le lien d'une association tient l'adresse de la carte et celle du point
/// d'accès.
#[test]
fn debug_of_a_session_is_silent() {
    let mut sim = Sim::new();
    pci::pre_init(&mut sim).unwrap();
    sim.running = true;
    let mut link = Link::new(Commands::new());
    let mut buffer = Box::new([0; pci::RX_BUFFER_BYTES]);
    let bss = Bss {
        bssid: BSSID,
        band: quartz_80211::Band::Band5G,
        beacon_int: 100,
        dtim_period: 1,
    };
    let session = link.join(&mut sim, &mut buffer, MAC, &bss).unwrap();
    silent(format!("{session:?} {session:#?}").as_bytes(), b"");
}

/// Les lignes du service, composées de ce que la carte a entendu.
#[test]
fn the_journal_of_a_scan_shows_no_name_nor_whole_address() {
    for name in names() {
        let mut line = Vec::new();
        discreet::network(1, &heard(&name), &mut |piece| line.extend_from_slice(piece));
        silent(&line, &name);
        assert!(line.iter().all(|byte| (0x20..0x7F).contains(byte)));
        assert!(line.windows(17).any(|part| part == b"02:a1:b2:xx:xx:xx"));
        assert_eq!(&discreet::masked(MAC), b"02:11:22:xx:xx:xx");
    }
}
