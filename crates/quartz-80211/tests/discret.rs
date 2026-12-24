// SPDX-License-Identifier: BSD-3-Clause
//! Rien de ce qui s'affiche ne porte un nom de réseau, une adresse entière
//! ni le contenu d'une trame : sorties `Debug` et lignes du journal.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use quartz_80211::Band;
use quartz_80211::discreet::{Eapol, Seen};
use quartz_80211::networks::{Network, Networks, Security};
use quartz_80211::sme::{Sme, Target};
use quartz_80211::wlan::{AssocRequest, AssocResponse, AuthResponse, DataHeader, Leave, Left};
use quartz_essai::leaks;
use quartz_wire::line::Line;

const BSSID: [u8; 6] = [0x02, 0xA1, 0xB2, 0xC3, 0xD4, 0xE5];
const STATION: [u8; 6] = [0x06, 0x1A, 0x2B, 0x3C, 0x4D, 0x5E];

/// Un nom ordinaire, et des noms hostiles : séquence d'échappement d'un
/// terminal, saut de ligne qui imite une ligne du journal, octets nuls,
/// UTF-8 coupé, longueur pleine.
// Les deux premiers seulement sous Miri : tout jouer y prenait 1 198 s
// (discret.rs), au-delà du plafond d'une tranche.
fn names() -> Vec<Vec<u8>> {
    vec![
        b"maison".to_vec(),
        b"\x1b[2J\x1b]0;x\x07".to_vec(),
        b"a\nzqxj: vwkz hjqx".to_vec(),
        vec![0, 1, 2, 0xC3],
        vec![b'%'; 32],
    ]
    .into_iter()
    .take(if cfg!(miri) { 2 } else { usize::MAX })
    .collect()
}

fn network(name: &[u8]) -> Network {
    let mut ssid = [0; 32];
    ssid[..name.len()].copy_from_slice(name);
    Network {
        bssid: BSSID,
        ssid,
        ssid_len: u8::try_from(name.len()).unwrap(),
        channel: 40,
        signal: Some(-69),
        security: Security::Rsn,
        ..Network::EMPTY
    }
}

fn silent(text: &str, name: &[u8]) {
    for secret in [name, &BSSID[3..], &BSSID, &STATION[3..], &STATION] {
        assert!(!leaks(text.as_bytes(), secret), "{text}");
    }
}

#[test]
fn debug_never_shows_a_name_nor_a_whole_address() {
    for name in names() {
        let network = network(&name);
        let mut list = Networks::new();
        list.add(network);
        let target = Target {
            bssid: BSSID,
            channel: 40,
        };
        let mut sme = Sme::new();
        let _ = sme.start(target, 0);
        let request = AssocRequest {
            sta: STATION,
            bssid: BSSID,
            seq: 1,
            band: Band::Band5G,
            ssid: &name,
            rates: &[0x8C],
            listen_interval: 5,
            rsne: None,
            wmm: false,
            ht: &[],
        };
        let auth = AuthResponse {
            from: BSSID,
            to: STATION,
            algorithm: 0,
            transaction: 2,
            status: 0,
        };
        let assoc = AssocResponse {
            from: BSSID,
            to: STATION,
            capability: 0,
            status: 0,
            aid: 1,
            elements: &name,
        };
        let left = Left {
            kind: Leave::Deauth,
            from: BSSID,
            to: STATION,
            reason: 3,
        };
        let header = DataHeader {
            bssid: BSSID,
            seq: 1,
            qos: None,
            ccmp: None,
        };
        for text in [
            format!("{network:?} {network:#?}"),
            format!("{list:?} {list:#?}"),
            format!("{target:?} {sme:?} {sme:#?}"),
            format!("{request:?} {request:#?}"),
            format!("{auth:?} {assoc:?} {assoc:#?}"),
            format!("{left:?} {header:?}"),
        ] {
            silent(&text, &name);
        }
        // Ce qui sert à un diagnostic reste lisible.
        let text = format!("{network:?}");
        assert!(text.contains("02:a1:b2:xx:xx:xx"), "{text}");
        assert!(text.contains(&format!("<{} bytes>", name.len())), "{text}");
        assert!(text.contains("channel: 40"), "{text}");
    }
}

fn network_line(seen: &Network) -> Vec<u8> {
    Seen::of(seen).write(Line::new(), 7).bytes().to_vec()
}

fn eapol_line(frame: &[u8], eth: &[u8]) -> Vec<u8> {
    Eapol::of(frame, eth).write(Line::new()).bytes().to_vec()
}

#[test]
fn the_line_of_a_network_is_silent_and_printable() {
    for name in names() {
        let line = network_line(&network(&name));
        silent(&String::from_utf8(line.clone()).unwrap(), &name);
        silent(&format!("{:?}", Seen::of(&network(&name))), &name);
        // Aucun octet de l'air : rien qu'un terminal interprète.
        assert!(line.iter().all(|byte| (0x20..0x7F).contains(byte)));
        let expected = format!(
            "network 7: name of {} bytes, 02:a1:b2:xx:xx:xx, channel 40, -69 dBm, rsn",
            name.len()
        );
        assert_eq!(line, expected.as_bytes());
    }
}

#[test]
fn a_network_line_says_every_security_and_an_unknown_signal() {
    let mut seen = network(b"");
    seen.signal = None;
    seen.security = Security::Open;
    assert_eq!(
        network_line(&seen),
        b"network 7: name of 0 bytes, 02:a1:b2:xx:xx:xx, channel 40, signal unknown, open"
    );
    seen.signal = Some(3);
    seen.security = Security::Legacy;
    // Une longueur menteuse vaut un nom vide.
    seen.ssid_len = 255;
    assert_eq!(
        network_line(&seen),
        b"network 7: name of 0 bytes, 02:a1:b2:xx:xx:xx, channel 40, 3 dBm, wep-or-wpa1"
    );
    // La plus longue tient dans une ligne du journal, « wifi: » compris.
    seen.channel = 255;
    seen.signal = Some(-128);
    assert!(network_line(&seen).len() < 100);
}

/// Une trame EAPOL en Ethernet : adresses, type, puis `body`.
fn ethernet(body: &[u8]) -> Vec<u8> {
    let mut eth = [&STATION[..], &BSSID, &[0x88, 0x8E]].concat();
    eth.extend_from_slice(body);
    eth
}

#[test]
fn a_key_frame_gives_its_counters_and_never_its_contents() {
    let nonce = *b"un-alea-de-trente-deux-octets-xx";
    let mut body = vec![2, 3, 0, 95, 2, 0x00, 0x8A, 0, 16];
    body.extend_from_slice(&7u64.to_be_bytes());
    body.extend_from_slice(&nonce);
    let mut frame = vec![0x88, 0x08];
    frame.extend_from_slice(&[0; 20]);
    frame.extend_from_slice(&(5u16 << 4).to_le_bytes());
    let eth = ethernet(&body);
    let line = eapol_line(&frame, &eth);
    assert_eq!(
        String::from_utf8(line.clone()).unwrap(),
        format!(" seq 5 retry 1 info 138 replay 7 len {}", eth.len())
    );
    silent(&String::from_utf8(line).unwrap(), &nonce);
    // Ni `Debug` de ce que le journal reçoit.
    silent(&format!("{:?}", Eapol::of(&frame, &eth)), &nonce);
}

#[test]
fn an_identity_answer_gives_only_its_length() {
    // Réponse d'identité 802.1X : elle porte un nom d'utilisateur.
    let mut body = vec![2, 0, 0, 13, 2, 1, 0, 13, 1];
    body.extend_from_slice(b"prenom.nom");
    let eth = ethernet(&body);
    let line = eapol_line(&[0; 24], &eth);
    assert_eq!(line, b" seq 0 retry 0 not a key len 33");
    // Trames tronquées à toute longueur : jamais de panique.
    for cut in 0..eth.len() {
        let _ = eapol_line(&eth[..cut], &eth[..cut]);
    }
}
