//! Le protocole des trames d'une carte Wi-Fi : balayage, association,
//! clés, et la forme d'un réseau dans la fenêtre.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_essai::campaign;
use quartz_wire::frames::{
    Action, Client, Error, FLAG_LINK_UP, FLAG_WIFI, LABEL, Link, OP_ASSOCIATE, OP_ASSOCIATION,
    OP_ATTACH, OP_DISASSOCIATE, OP_INFO, OP_KEYS, OP_POWER_DOWN, OP_SCAN, OP_SCAN_RESULT,
    OP_SCAN_STATE, STATUS_BAD_REQUEST, STATUS_FULL, STATUS_NO_WINDOW, STATUS_OK, Server,
    WINDOW_BYTES, status,
};
use quartz_wire::wifi::{Association, BSS_BYTES, Bss, Security};
use quartz_wire::{Call, Words};

const MAC: [u8; 6] = [0x02, 0, 0, 0x12, 0x34, 0x56];

fn call(caller: u64, words: Words, handles: u8) -> Call {
    Call {
        caller,
        label: LABEL,
        bytes: 0,
        handles,
        words,
    }
}

fn wifi_owned_by(caller: u64) -> Server {
    let mut server = Server::wifi(MAC);
    assert_eq!(
        server.decide(&call(caller, [OP_ATTACH, 0, 0, 0], 1)),
        Action::Attach { caller }
    );
    assert_eq!(
        server.attached(caller, WINDOW_BYTES),
        [STATUS_OK, WINDOW_BYTES, 0, 0]
    );
    server
}

fn bss() -> Bss {
    let mut ssid = [0; 32];
    ssid[..6].copy_from_slice(b"maison");
    Bss {
        bssid: [1, 2, 3, 4, 5, 6],
        ssid,
        ssid_len: 6,
        channel: 149,
        signal_dbm: -61,
        security: Security::Wpa2Personal,
    }
}

#[test]
fn a_wifi_card_says_so_and_starts_down() {
    let mut server = Server::wifi(MAC);
    let Action::Reply(reply) = server.decide(&call(3, [OP_INFO, 0, 0, 0], 0)) else {
        panic!()
    };
    assert_eq!(reply[2], FLAG_WIFI);
    server.set_link(true);
    let Action::Reply(reply) = server.decide(&call(3, [OP_INFO, 0, 0, 0], 0)) else {
        panic!()
    };
    assert_eq!(reply[2], FLAG_WIFI | FLAG_LINK_UP);
}

#[test]
fn wifi_requests_are_for_the_owner_of_a_wifi_card_only() {
    let mut ethernet = Server::new(MAC, true);
    assert_eq!(
        ethernet.decide(&call(3, [OP_SCAN, 0, 0, 0], 0)),
        Action::Reply(status(STATUS_BAD_REQUEST))
    );
    let mut server = wifi_owned_by(3);
    assert_eq!(
        server.decide(&call(4, [OP_SCAN, 0, 0, 0], 0)),
        Action::Reply(status(STATUS_NO_WINDOW))
    );
    assert_eq!(server.decide(&call(3, [OP_SCAN, 0, 0, 0], 0)), Action::Scan);
    assert_eq!(
        server.decide(&call(3, [OP_SCAN_STATE, 0, 0, 0], 0)),
        Action::ScanState
    );
    assert_eq!(
        server.decide(&call(3, [OP_SCAN_RESULT, 7, 0, 0], 0)),
        Action::ScanResult { index: 7 }
    );
    assert_eq!(
        server.decide(&call(3, [OP_ASSOCIATE, 0, 0, 0], 0)),
        Action::Associate
    );
    assert_eq!(
        server.decide(&call(3, [OP_ASSOCIATION, 0, 0, 0], 0)),
        Action::Association
    );
    assert_eq!(
        server.decide(&call(3, [OP_DISASSOCIATE, 0, 0, 0], 0)),
        Action::Disassociate
    );
    assert_eq!(
        server.decide(&call(3, [OP_KEYS, 16, 16, 2], 0)),
        Action::Keys { group_index: 2 }
    );
}

#[test]
fn keys_are_ccmp_with_a_group_index_from_one_to_three() {
    let mut server = wifi_owned_by(3);
    for words in [
        [OP_KEYS, 16, 16, 0],
        [OP_KEYS, 16, 16, 4],
        [OP_KEYS, 32, 16, 1],
        [OP_KEYS, 16, 5, 1],
        [OP_SCAN, 1, 0, 0],
        [OP_ASSOCIATION, 0, 0, 1],
    ] {
        assert_eq!(
            server.decide(&call(3, words, 0)),
            Action::Reply(status(STATUS_BAD_REQUEST)),
            "{words:?}"
        );
    }
}

#[test]
fn replies_say_what_the_driver_did() {
    assert_eq!(Server::scanning(true), status(STATUS_OK));
    assert_eq!(Server::scanning(false), status(STATUS_FULL));
    assert_eq!(Server::scan_state(None), status(STATUS_OK));
    assert_eq!(Server::scan_state(Some(5)), [STATUS_OK, 1, 5, 0]);
    assert_eq!(Server::scan_result(false), status(STATUS_OK));
    assert_eq!(
        Server::scan_result(true),
        [STATUS_OK, BSS_BYTES as u64, 0, 0]
    );
    assert_eq!(
        Server::association(Association::Associated),
        [STATUS_OK, 2, 0, 0]
    );
}

#[test]
fn a_network_has_one_shape_in_the_window() {
    let encoded = bss().encode();
    assert_eq!(&encoded[..6], &[1, 2, 3, 4, 5, 6]);
    assert_eq!(encoded[6], 6);
    assert_eq!(&encoded[7..13], b"maison");
    assert!(encoded[13..39].iter().all(|b| *b == 0));
    assert_eq!(&encoded[39..43], &[149, 0, (-61i8).cast_unsigned(), 2]);
    assert!(encoded[43..].iter().all(|b| *b == 0));
    assert_eq!(Bss::decode(&encoded), Some(bss()));
    assert_eq!(Bss::decode(&encoded).unwrap().ssid(), b"maison");
}

#[test]
fn a_malformed_network_is_refused() {
    let good = bss().encode();
    let mut long = good;
    long[6] = 33;
    let mut padded = good;
    padded[47] = 1;
    let mut trailing = good;
    trailing[20] = b'x';
    let mut unknown = good;
    unknown[42] = 5;
    for bad in [long, padded, trailing, unknown] {
        assert_eq!(Bss::decode(&bad), None);
    }
}

#[test]
fn fuzz_networks_decode_only_to_what_they_encode() {
    campaign("wifi-bss", |rng| {
        let mut bytes = [0u8; BSS_BYTES];
        for byte in &mut bytes {
            *byte = rng.byte();
        }
        if rng.chance(1, 2) {
            bytes[6] %= 33;
            let len = usize::from(bytes[6]);
            bytes[7 + len..39].fill(0);
            bytes[42] %= 5;
            bytes[43..].fill(0);
        }
        if let Some(bss) = Bss::decode(&bytes) {
            assert_eq!(bss.encode(), bytes);
        }
    });
}

/// Un pilote qui répond toujours la même chose et note les demandes.
struct Fixed {
    reply: Words,
    asked: Vec<Words>,
}

impl Link for Fixed {
    type Error = ();

    fn call(&mut self, label: u32, words: Words, _window: Option<u64>) -> Result<Words, ()> {
        assert_eq!(label, LABEL);
        self.asked.push(words);
        Ok(self.reply)
    }
}

fn wifi_client() -> Client {
    let mut link = Fixed {
        reply: [STATUS_OK, 0x5634_1200_0002, FLAG_WIFI, 0],
        asked: Vec::new(),
    };
    let mut client = Client::open(&mut link).unwrap();
    assert!(client.is_wifi());
    assert!(!client.link_up());
    link.reply = [STATUS_OK, WINDOW_BYTES, 0, 0];
    client.attach(&mut link, 9, WINDOW_BYTES).unwrap();
    client
}

fn answering(reply: Words) -> Fixed {
    Fixed {
        reply,
        asked: Vec::new(),
    }
}

#[test]
fn the_client_reads_each_wifi_answer_strictly() {
    let mut client = wifi_client();
    assert_eq!(client.scan(&mut answering(status(STATUS_OK))), Ok(true));
    assert_eq!(client.scan(&mut answering(status(STATUS_FULL))), Ok(false));
    assert_eq!(
        client.scan_state(&mut answering(status(STATUS_OK))),
        Ok(None)
    );
    assert_eq!(
        client.scan_state(&mut answering([STATUS_OK, 1, 4, 0])),
        Ok(Some(4))
    );
    assert_eq!(
        client.scan_state(&mut answering([STATUS_OK, 2, 4, 0])),
        Err(Error::Malformed)
    );
    let mut link = answering([STATUS_OK, BSS_BYTES as u64, 0, 0]);
    assert_eq!(client.scan_result(&mut link, 3), Ok(true));
    assert_eq!(link.asked, [[OP_SCAN_RESULT, 3, 0, 0]]);
    assert_eq!(
        client.scan_result(&mut answering([STATUS_OK, 47, 0, 0]), 0),
        Err(Error::Malformed)
    );
    assert_eq!(client.associate(&mut answering(status(STATUS_OK))), Ok(()));
    assert_eq!(
        client.association(&mut answering([STATUS_OK, 1, 0, 0])),
        Ok(Association::Pending)
    );
    assert_eq!(
        client.association(&mut answering([STATUS_OK, 9, 0, 0])),
        Err(Error::Malformed)
    );
    assert_eq!(
        client.disassociate(&mut answering(status(STATUS_OK))),
        Ok(())
    );
    let mut link = answering(status(STATUS_OK));
    assert_eq!(client.install_keys(&mut link, 1), Ok(()));
    assert_eq!(link.asked, [[OP_KEYS, 16, 16, 1]]);
    assert_eq!(
        client.install_keys(&mut answering(status(STATUS_OK)), 4),
        Err(Error::Invalid(STATUS_BAD_REQUEST))
    );
}

#[test]
fn an_ethernet_client_does_not_ask_wifi_questions() {
    let mut link = answering([STATUS_OK, 0x5634_1200_0002, FLAG_LINK_UP, 0]);
    let mut client = Client::open(&mut link).unwrap();
    link.reply = [STATUS_OK, WINDOW_BYTES, 0, 0];
    client.attach(&mut link, 9, WINDOW_BYTES).unwrap();
    let mut link = answering(status(STATUS_OK));
    assert_eq!(
        client.scan(&mut link),
        Err(Error::Invalid(STATUS_BAD_REQUEST))
    );
    assert!(link.asked.is_empty());
}

#[test]
fn any_holder_of_the_endpoint_may_power_the_card_down_before_the_machine_stops() {
    // Le bureau, qui ne tient pas la carte, la fait éteindre avant l'arrêt.
    let mut server = wifi_owned_by(7);
    assert_eq!(
        server.decide(&call(9, [OP_POWER_DOWN, 0, 0, 0], 0)),
        Action::PowerDown
    );
    assert_eq!(
        server.decide(&call(7, [OP_POWER_DOWN, 0, 0, 0], 0)),
        Action::PowerDown
    );
    // Mots en trop, poignée jointe : refusé.
    assert_eq!(
        server.decide(&call(9, [OP_POWER_DOWN, 1, 0, 0], 0)),
        Action::Reply(status(STATUS_BAD_REQUEST))
    );
    // Une carte Ethernet ne connaît pas cette demande.
    let mut ethernet = Server::new(MAC, true);
    assert_eq!(
        ethernet.decide(&call(9, [OP_POWER_DOWN, 0, 0, 0], 0)),
        Action::Reply(status(STATUS_BAD_REQUEST))
    );
    assert_eq!(frames_power_down(), [OP_POWER_DOWN, 0, 0, 0]);
}

fn frames_power_down() -> Words {
    quartz_wire::frames::power_down_request()
}

/// Relecture de la surface cliente (audit du 2026-12-22) : le nombre de
/// réseaux annoncé par le pilote n'était borné par rien, et un client qui
/// les lit tous suivait un pilote hostile aussi loin qu'il le disait.
#[test]
fn the_number_of_networks_found_is_bounded() {
    let mut client = wifi_client();
    let most = quartz_wire::wifi::NETWORKS_MAX;
    assert_eq!(
        client.scan_state(&mut answering([STATUS_OK, 1, most as u64, 0])),
        Ok(Some(most))
    );
    for found in [most as u64 + 1, u64::from(u32::MAX), u64::MAX] {
        assert_eq!(
            client.scan_state(&mut answering([STATUS_OK, 1, found, 0])),
            Err(Error::Malformed),
            "{found}"
        );
    }
    // Le pilote ne l'annonce pas non plus.
    assert_eq!(
        Server::scan_state(Some(most)),
        [STATUS_OK, 1, most as u64, 0]
    );
    assert_eq!(
        Server::scan_state(Some(most + 1)),
        [STATUS_OK, 1, most as u64, 0]
    );
    assert_eq!(
        Server::scan_state(Some(usize::MAX)),
        [STATUS_OK, 1, most as u64, 0]
    );
    // Le client ne demande pas un rang que le protocole n'a pas.
    let mut link = answering([STATUS_OK, BSS_BYTES as u64, 0, 0]);
    assert_eq!(client.scan_result(&mut link, most - 1), Ok(true));
    assert_eq!(
        client.scan_result(&mut link, most),
        Err(Error::Invalid(STATUS_BAD_REQUEST))
    );
    assert_eq!(link.asked.len(), 1);
}

/// Un client qui écrit un réseau ou sa carte en `Debug` (l'assemblage l'a
/// fait) n'écrit ni le nom ni une adresse entière.
#[test]
fn debug_of_a_network_or_a_card_shows_neither_name_nor_address() {
    let bssid = [0x02, 0xA1, 0xB2, 0xC3, 0xD4, 0xE5];
    for name in [&b"maison"[..], b"\x1b[2J", b"a\nzqxj: vw"] {
        let mut ssid = [0; 32];
        ssid[..name.len()].copy_from_slice(name);
        let bss = Bss {
            bssid,
            ssid,
            ssid_len: u8::try_from(name.len()).unwrap(),
            channel: 40,
            signal_dbm: -69,
            security: Security::Wpa2Personal,
        };
        let server = quartz_wire::frames::Server::wifi(bssid);
        let text = format!("{bss:?} {bss:#?} {server:?} {server:#?}");
        assert!(!quartz_essai::leaks(text.as_bytes(), name), "{text}");
        assert!(!quartz_essai::leaks(text.as_bytes(), &bssid[3..]), "{text}");
        assert!(text.contains("02:a1:b2:xx:xx:xx"), "{text}");
    }
}
