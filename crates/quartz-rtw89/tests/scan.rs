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

use quartz_essai::campaign;
use quartz_rtw89::Error;
use quartz_rtw89::h2c::Sequence;
use quartz_rtw89::rx::{self, C2h, Event, Packet};
use quartz_rtw89::scan::{self, CHANNELS, Security};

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

/// Une balise : en-tête de gestion, horodatage, intervalle, capacités,
/// éléments, somme de contrôle.
fn beacon(subtype: u16, bssid: [u8; 6], capabilities: u16, elements: &[(u8, &[u8])]) -> Vec<u8> {
    let mut frame = Vec::new();
    frame.extend_from_slice(&(subtype << 4).to_le_bytes());
    frame.extend_from_slice(&[0; 2]);
    frame.extend_from_slice(&[0xFF; 6]);
    frame.extend_from_slice(&bssid);
    frame.extend_from_slice(&bssid);
    frame.extend_from_slice(&[0; 2]);
    frame.extend_from_slice(&[0; 10]);
    frame.extend_from_slice(&capabilities.to_le_bytes());
    for (id, value) in elements {
        frame.push(*id);
        frame.push(value.len() as u8);
        frame.extend_from_slice(value);
    }
    frame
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
fn a_beacon_gives_its_network() {
    let bssid = [2, 0, 0, 0, 0, 1];
    let frame = beacon(
        8,
        bssid,
        0x11,
        &[(0, b"maison"), (1, &[0x82]), (3, &[6]), (48, &[1, 0])],
    );
    let network = scan::network(&frame, 1).unwrap();
    assert_eq!(network.bssid, bssid);
    assert_eq!(network.ssid(), b"maison");
    assert_eq!(network.channel, 6);
    assert_eq!(network.security, Security::Rsn);
    assert_eq!(network.signal, None);
}

#[test]
fn probe_responses_hidden_and_open_networks() {
    let open = beacon(5, [1; 6], 0x01, &[(0, b""), (61, &[44, 0])]);
    let network = scan::network(&open, 40).unwrap();
    assert_eq!(network.ssid(), b"");
    assert_eq!(network.channel, 44);
    assert_eq!(network.security, Security::Open);
    // Un élément RSN sans le bit de confidentialité ne rend pas le réseau
    // chiffré.
    let open_rsn = beacon(8, [1; 6], 0x01, &[(0, b"x"), (48, &[1, 0])]);
    assert_eq!(
        scan::network(&open_rsn, 1).unwrap().security,
        Security::Open
    );
    let legacy = beacon(8, [1; 6], 0x10, &[(0, b"vieux")]);
    let network = scan::network(&legacy, 11).unwrap();
    assert_eq!((network.channel, network.security), (11, Security::Legacy));
}

#[test]
fn other_or_broken_frames_give_nothing() {
    assert_eq!(scan::network(&beacon(4, [1; 6], 0, &[]), 1), None);
    let mut data = beacon(8, [1; 6], 0, &[]);
    data[0] |= 0x08;
    assert_eq!(scan::network(&data, 1), None);
    let mut cut = beacon(8, [1; 6], 0, &[(0, b"tronque")]);
    cut.truncate(cut.len() - 2);
    assert_eq!(scan::network(&cut, 1), None);
    let long = [b'x'; 33];
    assert_eq!(scan::network(&beacon(8, [1; 6], 0, &[(0, &long)]), 1), None);
    assert_eq!(scan::network(&[0x80, 0], 1), None);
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
        if let Some(network) = scan::network(&buf, 1) {
            assert!(network.ssid().len() <= 32);
        }
    });
}

fn seen(bssid: u8, ssid: &[u8], signal: Option<i8>, channel: u8) -> scan::Network {
    let mut name = [0; 32];
    name[..ssid.len()].copy_from_slice(ssid);
    scan::Network {
        bssid: [bssid; 6],
        ssid: name,
        ssid_len: ssid.len() as u8,
        channel,
        signal,
        security: Security::Open,
        ..scan::Network::EMPTY
    }
}

#[test]
fn a_network_heard_twice_keeps_its_best_signal() {
    let mut networks = scan::Networks::new();
    networks.add(seen(1, b"", Some(-80), 1));
    networks.add(seen(2, b"autre", None, 6));
    networks.add(seen(1, b"maison", Some(-50), 2));
    networks.add(seen(1, b"maison", Some(-70), 3));
    networks.add(seen(1, b"", None, 4));
    let all: Vec<_> = networks.iter().collect();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].ssid(), b"maison");
    assert_eq!((all[0].signal, all[0].channel), (Some(-50), 2));
    assert_eq!(all[1].ssid(), b"autre");
}

#[test]
fn beyond_sixty_four_networks_are_counted_not_kept() {
    let mut networks = scan::Networks::new();
    assert!(networks.is_empty());
    for bssid in 0..70 {
        networks.add(seen(bssid, b"x", None, 1));
    }
    assert_eq!((networks.len(), networks.lost()), (64, 6));
}

/// L'élément RSN de WPA2-Personnel (groupe CCMP, paire CCMP, PSK).
const RSN_PSK: [u8; 20] = [
    1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];

#[test]
fn the_rsn_element_says_which_keys_the_network_takes() {
    let psk = scan::rsn(&RSN_PSK).unwrap();
    assert_eq!(
        psk,
        scan::Rsn {
            psk: true,
            sae: false,
            eap: false,
            ccmp: true
        }
    );
    // Mode de transition : PSK et SAE.
    let mut mixed = RSN_PSK.to_vec();
    mixed[12] = 2;
    mixed.splice(18..18, [0, 0x0f, 0xac, 8]);
    let mixed = scan::rsn(&mixed).unwrap();
    assert!(mixed.psk && mixed.sae && mixed.ccmp);
    // Groupe TKIP : pas de CCMP partout.
    let mut tkip = RSN_PSK;
    tkip[5] = 2;
    assert!(!scan::rsn(&tkip).unwrap().ccmp);
    // 802.1X seul.
    let mut eap = RSN_PSK;
    eap[17] = 1;
    let eap = scan::rsn(&eap).unwrap();
    assert!(eap.eap && !eap.psk);
    // Version seule : les valeurs par défaut de 802.11 (CCMP, 802.1X).
    let bare = scan::rsn(&[1, 0]).unwrap();
    assert!(bare.ccmp && bare.eap && !bare.psk);
    // Version inconnue, listes tronquées : refusé.
    assert_eq!(scan::rsn(&[2, 0]), None);
    assert_eq!(scan::rsn(&RSN_PSK[..10]), None);
    assert_eq!(scan::rsn(&[]), None);
}

#[test]
fn a_beacon_gives_what_association_needs() {
    // Intervalle de balise 100, débits 1, 2, 5.5, 11 de base puis 6…54,
    // TIM de période 3, élément WMM de Microsoft.
    let mut frame = beacon(
        8,
        [2; 6],
        0x11,
        &[
            (0, b"maison"),
            (1, &[0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]),
            (5, &[0, 3, 0, 0]),
            (48, &RSN_PSK),
            (50, &[0x30, 0x48, 0x60, 0x6c]),
            (221, &[0x00, 0x50, 0xf2, 2, 1, 1, 0]),
        ],
    );
    frame[32..34].copy_from_slice(&100u16.to_le_bytes());
    let network = scan::network(&frame, 6).unwrap();
    assert_eq!(network.beacon_int, 100);
    assert_eq!(network.dtim_period, 3);
    assert!(network.wmm);
    assert_eq!(
        network.rates(),
        [
            0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24, 0x30, 0x48, 0x60, 0x6c
        ]
    );
    assert_eq!(network.rsn, scan::rsn(&RSN_PSK));
    // Sans TIM ni WMM : période 1, pas de WMM ; un autre élément du
    // fabricant n'est pas le WMM.
    let plain = beacon(8, [2; 6], 0x01, &[(0, b"x"), (221, &[0x00, 0x50, 0xf2, 4])]);
    let network = scan::network(&plain, 1).unwrap();
    assert_eq!(
        (network.dtim_period, network.wmm, network.rsn),
        (1, false, None)
    );
    assert!(network.rates().is_empty());
}
