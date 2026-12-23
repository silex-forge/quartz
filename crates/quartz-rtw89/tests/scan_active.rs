// SPDX-License-Identifier: BSD-3-Clause
//! Le balayage actif délégué au micrologiciel : requêtes de sonde
//! déposées chez lui (délestage de paquets), liste des canaux qui les
//! désigne, puis retrait des paquets, contre la puce simulée.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod sim;

use quartz_80211::networks::Network;
use quartz_rtw89::Error;
use quartz_rtw89::channel::Band;
use quartz_rtw89::pci::{self, Commands};
use quartz_rtw89::probe;
use quartz_rtw89::scan;
use quartz_rtw89::station::{Buffer, Heard, Link};
use sim::{Sim, c2h_buffer, rx_buffer};

const MAC: [u8; 6] = [2, 0x11, 0x22, 0x33, 0x44, 0x55];

fn running() -> (Sim, Link, Box<Buffer>) {
    let mut sim = Sim::new();
    pci::pre_init(&mut sim).unwrap();
    sim.running = true;
    (
        sim,
        Link::new(Commands::new()),
        Box::new([0; pci::RX_BUFFER_BYTES]),
    )
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// L'élément HT de rtw89 (`rtw89_init_ht_cap`, une chaîne) tel que
/// mac80211 l'écrit (`ieee80211_ie_build_ht_cap`).
const HT: [u8; 28] = [
    45, 26, 0xE3, 0x19, 0x03, 0xFF, 0, 0, 0, 1, 0, 0, 0, 0, 0, 150, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0,
];

fn header() -> Vec<u8> {
    let mut f = vec![0x40, 0, 0, 0];
    f.extend_from_slice(&[0xFF; 6]);
    f.extend_from_slice(&MAC);
    f.extend_from_slice(&[0xFF; 6]);
    f.extend_from_slice(&[0, 0, 0, 0]);
    f
}

#[test]
fn probe_requests_are_wildcard_with_rates_and_ht() {
    let mut g2 = header();
    g2.extend_from_slice(&[1, 8, 0x02, 0x04, 0x0B, 0x16, 0x0C, 0x12, 0x18, 0x24]);
    g2.extend_from_slice(&[50, 4, 0x30, 0x48, 0x60, 0x6C]);
    g2.extend_from_slice(&HT);
    assert_eq!(probe::probe_request(MAC, Band::Band2G).as_bytes(), g2);

    let mut g5 = header();
    g5.extend_from_slice(&[1, 8, 0x0C, 0x12, 0x18, 0x24, 0x30, 0x48, 0x60, 0x6C]);
    g5.extend_from_slice(&HT);
    assert_eq!(probe::probe_request(MAC, Band::Band5G).as_bytes(), g5);
}

#[test]
fn active_channels_carry_their_probe() {
    // Canal 1 : 45 ms, pas d'attente, une sonde (n° 0), émission,
    // données suspendues, bande 2,4 GHz.
    let e = probe::active_entry(1, 0);
    assert_eq!(word(&e, 0), 45 | 1 << 16 | 1 << 24);
    assert_eq!(
        word(&e, 4),
        0x1F << 3 | 1 << 8 | 1 << 12 | 1 << 13 | 0xFF << 16
    );
    assert_eq!(&e[8..], &[0; 20]);
    // Canal 36 : 5 GHz, sonde n° 1.
    let e = probe::active_entry(36, 1);
    assert_eq!(word(&e, 0), 45 | 36 << 16 | 36 << 24);
    assert_eq!(
        word(&e, 4),
        0x1F << 3 | 1 << 8 | 1 << 12 | 1 << 13 | 1 << 14 | 0xFF << 16
    );
    assert_eq!(word(&e, 8), 1);
    // Canal 100 (DFS) : 105 ms, 20 ms d'écoute avant d'émettre, DFS ; la
    // sonde reste désignée comme dans Linux.
    let e = probe::active_entry(100, 1);
    assert_eq!(word(&e, 0), 105 | 20 << 8 | 100 << 16 | 100 << 24);
    assert_eq!(
        word(&e, 4),
        0x1F << 3 | 1 << 8 | 1 << 12 | 1 << 13 | 1 << 14 | 0xFF << 16 | 1 << 24
    );
    assert_eq!(probe::active_entry(144, 1)[0], 105);
    assert_eq!(probe::active_entry(149, 1)[0], 45);
    assert_eq!(probe::active_entry(48, 1)[0], 45);
}

fn probe_response(bssid: [u8; 6], ssid: &[u8], channel: u8) -> Vec<u8> {
    let mut frame = vec![0x50, 0, 0, 0];
    frame.extend_from_slice(&MAC);
    frame.extend_from_slice(&bssid);
    frame.extend_from_slice(&bssid);
    frame.extend_from_slice(&[0; 2 + 8 + 2]);
    frame.extend_from_slice(&0x01u16.to_le_bytes());
    frame.extend_from_slice(&[0, ssid.len() as u8]);
    frame.extend_from_slice(ssid);
    frame.extend_from_slice(&[3, 1, channel]);
    frame.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    frame
}

#[test]
fn an_active_scan_offloads_probes_and_removes_them() {
    let (mut sim, mut link, mut buffer) = running();
    sim.scan_packets = vec![
        c2h_buffer(1, 9, &(36u32 | 3 << 16).to_le_bytes()),
        rx_buffer(0, 1, &probe_response([0xC; 6], b"cachee", 36)),
        rx_buffer(1, 1, &[0x80, 0, 0, 0, 90, 0, 0, 0]),
    ];
    let mut seen: Vec<Network> = Vec::new();
    let mut heard = Heard::default();
    assert_eq!(
        link.scan_active(&mut sim, &mut buffer, &mut heard, MAC, |n| seen.push(n)),
        Ok(())
    );
    let sent: Vec<_> = sim.h2c.iter().map(|(c, k, f, _)| (*c, *k, *f)).collect();
    assert_eq!(
        sent,
        [
            (1, 9, 1),
            (1, 9, 1),
            (1, 9, 0x16),
            (1, 9, 0x17),
            (1, 9, 1),
            (1, 9, 1)
        ]
    );
    // Accusés de réception et de fin demandés partout (rack, dack).
    assert!(sim.h2c_hdr1.iter().all(|h| h & 3 << 14 == 3 << 14));
    // Ajouts : numéro, opération 0, longueur, puis la trame.
    let g2 = probe::probe_request(MAC, Band::Band2G);
    let g5 = probe::probe_request(MAC, Band::Band5G);
    assert_eq!(word(&sim.h2c[0].3, 0), (g2.as_bytes().len() as u32) << 16);
    assert_eq!(&sim.h2c[0].3[4..], g2.as_bytes());
    assert_eq!(
        word(&sim.h2c[1].3, 0),
        1 | (g5.as_bytes().len() as u32) << 16
    );
    assert_eq!(&sim.h2c[1].3[4..], g5.as_bytes());
    // Liste : 38 canaux, la sonde de leur bande.
    let list = &sim.h2c[2].3;
    assert_eq!(&list[..4], &[38, 7, 0, 0]);
    for (chunk, channel) in list[4..].chunks(28).zip(scan::CHANNELS) {
        let id = if channel <= 14 { 0 } else { 1 };
        assert_eq!(chunk, probe::active_entry(channel, id), "canal {channel}");
    }
    assert_eq!(sim.h2c[3].3, scan::scan_order(true));
    // Retraits : numéro, opération 1.
    assert_eq!(sim.h2c[4].3, [0, 1, 0, 0]);
    assert_eq!(sim.h2c[5].3, [1, 1, 0, 0]);
    assert!(sim.offloaded.is_empty());
    // Le réseau répondu est vu.
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].ssid(), b"cachee");
    assert_eq!((seen[0].channel, seen[0].signal), (36, Some(-65)));
    assert_eq!(heard.channels, 1);
    // Filtre de balayage pendant, normal après.
    let filters = sim.writes_to(0xCE20);
    assert_eq!(filters.len(), 2);
    assert_ne!(filters[0], filters[1]);
}

#[test]
fn a_refused_probe_is_removed_and_offered_again() {
    let (mut sim, mut link, mut buffer) = running();
    sim.pkt_refusals = 1;
    assert_eq!(
        link.scan_active(&mut sim, &mut buffer, &mut Heard::default(), MAC, |_| {}),
        Ok(())
    );
    let ops: Vec<_> = sim
        .h2c
        .iter()
        .filter(|(_, k, f, _)| (*k, *f) == (9, 1))
        .map(|(_, _, _, b)| (b[0], b[1]))
        .collect();
    // Ajout 0 refusé, retrait 0, ajout 0, ajout 1 ; à la fin, retraits.
    assert_eq!(ops, [(0, 0), (0, 1), (0, 0), (1, 0), (0, 1), (1, 1)]);
}

#[test]
fn probes_that_cannot_be_offloaded_stop_the_scan() {
    let (mut sim, mut link, mut buffer) = running();
    // Le premier paquet est refusé deux fois.
    sim.pkt_refusals = 2;
    assert_eq!(
        link.scan_active(&mut sim, &mut buffer, &mut Heard::default(), MAC, |_| {}),
        Err(Error::Rejected(0))
    );
    let sent: Vec<_> = sim
        .h2c
        .iter()
        .map(|(_, k, f, b)| (*k, *f, b.get(..2).map(|x| (x[0], x[1]))))
        .collect();
    // Ajout 0 refusé, retrait, ajout 0 refusé, retrait : rien de plus, ni
    // liste ni filtre.
    assert_eq!(
        sent,
        [
            (9, 1, Some((0, 0))),
            (9, 1, Some((0, 1))),
            (9, 1, Some((0, 0))),
            (9, 1, Some((0, 1)))
        ]
    );
    assert!(sim.writes_to(0xCE20).is_empty());
}

#[test]
fn a_refused_scan_removes_the_probes_and_restores_the_filter() {
    let (mut sim, mut link, mut buffer) = running();
    sim.refuse.insert((9, 0x17), 2);
    assert_eq!(
        link.scan_active(&mut sim, &mut buffer, &mut Heard::default(), MAC, |_| {}),
        Err(Error::Rejected(2))
    );
    // Les deux sondes sont retirées, le filtre rendu.
    assert!(sim.offloaded.is_empty());
    assert_eq!(sim.writes_to(0xCE20).len(), 2);
}
