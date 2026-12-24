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

use quartz_80211::discreet::Seen;
use quartz_80211::networks::Network;
use quartz_essai::leaks;
use quartz_rtw89::assoc::Bss;
use quartz_rtw89::efuse::{self, Info};
use quartz_rtw89::pci::{self, Commands};
use quartz_rtw89::rx;
use quartz_rtw89::station::{Heard, Link};
use quartz_wire::line::Line;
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

// Les deux premiers seulement sous Miri : tout jouer y prenait 1 198 s
// (discret.rs), au-delà du plafond d'une tranche.
fn names() -> Vec<Vec<u8>> {
    [
        b"maison".to_vec(),
        b"\x1b[2J\x1b]0;x\x07".to_vec(),
        b"a\nzqxj: vwkz hjqx".to_vec(),
        vec![b'%'; 32],
    ]
    .into_iter()
    .take(if cfg!(miri) { 2 } else { usize::MAX })
    .collect()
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
    for secret in [name, &BSSID[3..], &BSSID, &MAC[3..], &MAC] {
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
        let line = Seen::of(&heard(&name)).write(Line::new(), 1);
        silent(line.bytes(), &name);
        let expected = format!(
            "network 1: name of {} bytes, 02:a1:b2:xx:xx:xx, channel 6, ",
            name.len()
        );
        assert!(line.bytes().starts_with(expected.as_bytes()));
        assert!(line.bytes().iter().all(|byte| (0x20..0x7F).contains(byte)));
    }
}

/// La requête de sonde porte l'adresse de la carte (relecture de c9dccd8,
/// M1 : `Debug` dérivé, l'adresse entière en décimal).
#[test]
fn debug_of_a_probe_request_is_silent() {
    for band in [quartz_80211::Band::Band2G, quartz_80211::Band::Band5G] {
        let frame = quartz_rtw89::probe::probe_request(MAC, band);
        assert!(frame.as_bytes().windows(6).any(|part| part == MAC));
        let text = format!("{frame:?} {frame:#?}");
        silent(text.as_bytes(), &frame.as_bytes()[24..]);
        assert!(text.contains(&format!("<{} bytes>", frame.as_bytes().len())));
    }
}

/// Un bloc de quatre mots de la carte physique de l'efuse.
fn efuse_block(block: u8, bytes: [u8; 8]) -> Vec<u8> {
    let mut coded = vec![0x30 | block >> 4, (block & 0x0F) << 4];
    coded.extend_from_slice(&bytes);
    coded
}

/// La ligne `wifi: address …`, de l'efuse lue sur la carte simulée à la
/// ligne exacte (relecture de c9dccd8, M3 : aucun essai ne la tenait).
#[test]
fn the_journal_of_the_efuse_shows_half_the_address() {
    let mut sim = Sim::new();
    let [m0, m1, m2, m3, m4, m5] = MAC;
    let blocks = [
        // 0x400 : l'adresse ; 0x2C8 : la façade radio ; 0x2B8 : le quartz.
        efuse_block(0x80, [m0, m1, m2, m3, m4, m5, 0xFF, 0xFF]),
        efuse_block(0x59, [0xFF, 0xFF, 2, b'F', b'R', 0xFF, 0xFF, 0xFF]),
        efuse_block(0x57, [0xFF, 0x3F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
    ]
    .concat();
    sim.efuse[efuse::SEC_CTRL_SIZE..][..blocks.len()].copy_from_slice(&blocks);
    let mut physical = [0; efuse::PHYSICAL_SIZE];
    let mut logical = [0xFF; efuse::LOGICAL_SIZE];
    efuse::read(&mut sim, 0, &mut physical).unwrap();
    efuse::logical(&physical, &mut logical).unwrap();
    let info = efuse::info(&logical);
    assert_eq!(info.mac, MAC);
    let line = info.written().write(Line::new());
    assert_eq!(
        line.bytes().escape_ascii().to_string(),
        "address 02:11:22:xx:xx:xx, RFE type 2, crystal 3f"
    );
    silent(format!("{:?}", info.written()).as_bytes(), b"");
}

/// Les octets d'un micrologiciel ne s'affichent pas davantage.
#[test]
fn debug_of_firmware_bytes_gives_only_their_length() {
    let bytes = [0x5A, 0xC3, 0x96, 0x7E, 0x11];
    let page = quartz_rtw89::phy::RfH2c {
        cat: 2,
        class: 8,
        func: 0,
        payload: &bytes,
    };
    let text = format!("{page:?}");
    assert!(text.contains("<5 bytes>"), "{text}");
    assert!(!leaks(text.as_bytes(), &bytes), "{text}");
}
