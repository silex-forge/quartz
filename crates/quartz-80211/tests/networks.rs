// SPDX-License-Identifier: BSD-3-Clause
//! Ce que disent les balises et les réponses de sonde : réseau, RSN, liste
//! d'un balayage.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use quartz_80211::networks::{self, Security};
use quartz_essai::campaign;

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
fn a_beacon_gives_its_network() {
    let bssid = [2, 0, 0, 0, 0, 1];
    let frame = beacon(
        8,
        bssid,
        0x11,
        &[(0, b"maison"), (1, &[0x82]), (3, &[6]), (48, &[1, 0])],
    );
    let network = networks::network(&frame, 1).unwrap();
    assert_eq!(network.bssid, bssid);
    assert_eq!(network.ssid(), b"maison");
    assert_eq!(network.channel, 6);
    assert_eq!(network.security, Security::Rsn);
    assert_eq!(network.signal, None);
}

#[test]
fn probe_responses_hidden_and_open_networks() {
    let open = beacon(5, [1; 6], 0x01, &[(0, b""), (61, &[44, 0])]);
    let network = networks::network(&open, 40).unwrap();
    assert_eq!(network.ssid(), b"");
    assert_eq!(network.channel, 44);
    assert_eq!(network.security, Security::Open);
    // Un élément RSN sans le bit de confidentialité ne rend pas le réseau
    // chiffré.
    let open_rsn = beacon(8, [1; 6], 0x01, &[(0, b"x"), (48, &[1, 0])]);
    assert_eq!(
        networks::network(&open_rsn, 1).unwrap().security,
        Security::Open
    );
    let legacy = beacon(8, [1; 6], 0x10, &[(0, b"vieux")]);
    let network = networks::network(&legacy, 11).unwrap();
    assert_eq!((network.channel, network.security), (11, Security::Legacy));
}

#[test]
fn other_or_broken_frames_give_nothing() {
    assert_eq!(networks::network(&beacon(4, [1; 6], 0, &[]), 1), None);
    let mut data = beacon(8, [1; 6], 0, &[]);
    data[0] |= 0x08;
    assert_eq!(networks::network(&data, 1), None);
    let mut cut = beacon(8, [1; 6], 0, &[(0, b"tronque")]);
    cut.truncate(cut.len() - 2);
    assert_eq!(networks::network(&cut, 1), None);
    let long = [b'x'; 33];
    assert_eq!(
        networks::network(&beacon(8, [1; 6], 0, &[(0, &long)]), 1),
        None
    );
    assert_eq!(networks::network(&[0x80, 0], 1), None);
}

fn seen(bssid: u8, ssid: &[u8], signal: Option<i8>, channel: u8) -> networks::Network {
    let mut name = [0; 32];
    name[..ssid.len()].copy_from_slice(ssid);
    networks::Network {
        bssid: [bssid; 6],
        ssid: name,
        ssid_len: ssid.len() as u8,
        channel,
        signal,
        security: Security::Open,
        ..networks::Network::EMPTY
    }
}

#[test]
fn a_network_heard_twice_keeps_its_best_signal() {
    let mut networks = networks::Networks::new();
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
    let mut networks = networks::Networks::new();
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
    let psk = networks::rsn(&RSN_PSK).unwrap();
    assert_eq!(
        psk,
        networks::Rsn {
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
    let mixed = networks::rsn(&mixed).unwrap();
    assert!(mixed.psk && mixed.sae && mixed.ccmp);
    // Groupe TKIP : pas de CCMP partout.
    let mut tkip = RSN_PSK;
    tkip[5] = 2;
    assert!(!networks::rsn(&tkip).unwrap().ccmp);
    // 802.1X seul.
    let mut eap = RSN_PSK;
    eap[17] = 1;
    let eap = networks::rsn(&eap).unwrap();
    assert!(eap.eap && !eap.psk);
    // Version seule : les valeurs par défaut de 802.11 (CCMP, 802.1X).
    let bare = networks::rsn(&[1, 0]).unwrap();
    assert!(bare.ccmp && bare.eap && !bare.psk);
    // Version inconnue, listes tronquées : refusé.
    assert_eq!(networks::rsn(&[2, 0]), None);
    assert_eq!(networks::rsn(&RSN_PSK[..10]), None);
    assert_eq!(networks::rsn(&[]), None);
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
    let network = networks::network(&frame, 6).unwrap();
    assert_eq!(network.beacon_int, 100);
    assert_eq!(network.dtim_period, 3);
    assert!(network.wmm);
    assert_eq!(
        network.rates(),
        [
            0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24, 0x30, 0x48, 0x60, 0x6c
        ]
    );
    assert_eq!(network.rsn, networks::rsn(&RSN_PSK));
    // Sans TIM ni WMM : période 1, pas de WMM ; un autre élément du
    // fabricant n'est pas le WMM.
    let plain = beacon(8, [2; 6], 0x01, &[(0, b"x"), (221, &[0x00, 0x50, 0xf2, 4])]);
    let network = networks::network(&plain, 1).unwrap();
    assert_eq!(
        (network.dtim_period, network.wmm, network.rsn),
        (1, false, None)
    );
    assert!(network.rates().is_empty());
}

#[test]
fn fuzz_hostile_beacons_never_escape_their_bounds() {
    // Une balise valide dont les éléments sont tirés au hasard, parfois
    // tronqués, parfois de longueur mensongère : rien ne panique, et ce
    // qui est rendu tient dans ses bornes.
    campaign("networks", |rng| {
        let mut elements = Vec::new();
        for _ in 0..rng.index(12) {
            let id = [0u8, 1, 3, 5, 48, 50, 61, 221][rng.index(8)];
            let len = rng.index(40);
            let value: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
            elements.push((id, value));
        }
        let pairs: Vec<(u8, &[u8])> = elements.iter().map(|(id, v)| (*id, &v[..])).collect();
        let mut frame = beacon(8, [2, 0, 0, 0, 0, 9], rng.byte().into(), &pairs);
        if rng.chance(1, 3) {
            let cut = rng.index(frame.len() + 1);
            frame.truncate(cut);
        }
        if rng.chance(1, 4) && frame.len() > 37 {
            let at = 37 + rng.index(frame.len() - 37);
            frame[at] = rng.byte();
        }
        if let Some(network) = networks::network(&frame, 1) {
            assert!(network.ssid().len() <= networks::SSID_MAX);
            assert!(network.rates().len() <= networks::RATES_MAX);
            assert_ne!(network.channel, 0);
        }
        for (_, value) in &elements {
            let _ = networks::rsn(value);
        }
    });
}
