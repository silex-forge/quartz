// SPDX-License-Identifier: BSD-3-Clause
//! Les trames 802.11 de la connexion et le passage 802.11 ↔ 802.3, sur
//! l'hôte : octets attendus de mac80211, réponses du point d'accès.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use quartz_80211::wlan::{self, AssocRequest, Ccmp, DataHeader, Leave, Left, Received};
use quartz_80211::{Band, Error};

const AP: [u8; 6] = [0x02, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE];
const STA: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
const PEER: [u8; 6] = [0x02, 0x99, 0x88, 0x77, 0x66, 0x55];

/// `RSNE_WPA2_PSK_CCMP` de Tourmaline.
const RSNE: [u8; 22] = [
    0x30, 20, 1, 0, 0x00, 0x0f, 0xac, 4, 1, 0, 0x00, 0x0f, 0xac, 4, 1, 0, 0x00, 0x0f, 0xac, 2, 0, 0,
];

/// En-tête de gestion vers le point d'accès.
fn mgmt(subtype: u8, seq: u16) -> Vec<u8> {
    let mut out = vec![subtype, 0, 0, 0];
    out.extend_from_slice(&AP);
    out.extend_from_slice(&STA);
    out.extend_from_slice(&AP);
    out.extend_from_slice(&(seq << 4).to_le_bytes());
    out
}

/// En-tête de gestion venant du point d'accès.
fn from_ap(subtype: u8) -> Vec<u8> {
    let mut out = vec![subtype, 0, 0x3A, 0x01];
    out.extend_from_slice(&STA);
    out.extend_from_slice(&AP);
    out.extend_from_slice(&AP);
    out.extend_from_slice(&[0x10, 0]);
    out
}

#[test]
fn an_open_system_authentication_request() {
    let mut out = [0u8; 64];
    let len = wlan::auth_request(&mut out, STA, AP, 5).unwrap();
    let mut expected = mgmt(0xB0, 5);
    expected.extend_from_slice(&[0, 0, 1, 0, 0, 0]);
    assert_eq!(&out[..len], &expected[..]);
    assert_eq!(
        wlan::auth_request(&mut out[..29], STA, AP, 5),
        Err(Error::Unsupported)
    );
}

/// Les capacités HT d'une station 1x1 en 20 MHz, telles que mac80211 les
/// tire de `rtw89_init_ht_cap` (40 MHz et SGI 40 retirés, SMPS désactivé).
const HT_CAP: [u8; 28] = [
    45, 26, 0xAD, 0x19, 0x03, 0xFF, 0, 0, 0, 0x01, 0, 0, 0, 0, 0, 150, 0, 0x01, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0,
];
const WMM_INFO: [u8; 9] = [0xDD, 7, 0x00, 0x50, 0xF2, 2, 0, 1, 0];

#[test]
fn an_association_request_on_2_4_ghz_with_wmm_and_rsn() {
    // Le point d'accès : 802.11b de base, puis 802.11g, et un sélecteur
    // de BSS HT (0xFF) qui n'est pas un débit.
    let ap_rates = [
        0x82, 0x84, 0x8B, 0x96, 0x0C, 0x12, 0x18, 0x24, 0x30, 0x48, 0x60, 0x6C, 0xFF,
    ];
    let request = AssocRequest {
        sta: STA,
        bssid: AP,
        seq: 9,
        band: Band::Band2G,
        ssid: b"maison",
        rates: &ap_rates,
        listen_interval: 5,
        rsne: Some(&RSNE),
        wmm: true,
        ht: &HT_CAP,
    };
    let mut out = [0u8; 256];
    let len = wlan::assoc_request(&mut out, &request).unwrap();
    let mut expected = mgmt(0x00, 9);
    // ESS, confidentialité, préambule court, créneau court ; écoute 5.
    expected.extend_from_slice(&[0x31, 0x04, 5, 0]);
    expected.extend_from_slice(&[0, 6]);
    expected.extend_from_slice(b"maison");
    // Débits dans l'ordre de la bande, sans le bit « de base ».
    expected.extend_from_slice(&[1, 8, 2, 4, 11, 22, 12, 18, 24, 36]);
    expected.extend_from_slice(&[50, 4, 48, 72, 96, 108]);
    expected.extend_from_slice(&RSNE);
    expected.extend_from_slice(&HT_CAP);
    expected.extend_from_slice(&WMM_INFO);
    assert_eq!(&out[..len], &expected[..]);
}

#[test]
fn without_wmm_no_ht_and_5_ghz_has_only_ofdm_rates() {
    // Un point d'accès 5 GHz ouvert, sans WMM : mac80211 n'y associe pas
    // en HT. Ses débits sont pris tels quels, au plus huit : pas
    // d'élément étendu.
    let ap_rates = [0x8C, 0x12, 0x98, 0x24, 0xB0, 0x48, 0x60, 0x6C];
    let request = AssocRequest {
        sta: STA,
        bssid: AP,
        seq: 0,
        band: Band::Band5G,
        ssid: b"x",
        rates: &ap_rates,
        listen_interval: 5,
        rsne: None,
        wmm: false,
        ht: &HT_CAP,
    };
    let mut out = [0u8; 256];
    let len = wlan::assoc_request(&mut out, &request).unwrap();
    let mut expected = mgmt(0x00, 0);
    expected.extend_from_slice(&[0x01, 0x00, 5, 0, 0, 1, b'x']);
    expected.extend_from_slice(&[1, 8, 12, 18, 24, 36, 48, 72, 96, 108]);
    assert_eq!(&out[..len], &expected[..]);
}

#[test]
fn rates_the_ap_does_not_share_fall_back_to_the_whole_band() {
    // Aucun débit commun (802.11b seul en 5 GHz) : tous ceux de la bande,
    // comme mac80211.
    let request = AssocRequest {
        sta: STA,
        bssid: AP,
        seq: 0,
        band: Band::Band5G,
        ssid: b"",
        rates: &[0x82, 0x84],
        listen_interval: 5,
        rsne: None,
        wmm: false,
        ht: &HT_CAP,
    };
    let mut out = [0u8; 256];
    let len = wlan::assoc_request(&mut out, &request).unwrap();
    assert_eq!(
        &out[28..len],
        &[0, 0, 1, 8, 12, 18, 24, 36, 48, 72, 96, 108]
    );
}

#[test]
fn a_request_that_does_not_fit_is_refused() {
    let long = [b'a'; 33];
    let request = AssocRequest {
        sta: STA,
        bssid: AP,
        seq: 0,
        band: Band::Band2G,
        ssid: &long,
        rates: &[],
        listen_interval: 5,
        rsne: None,
        wmm: false,
        ht: &HT_CAP,
    };
    let mut out = [0u8; 256];
    assert_eq!(
        wlan::assoc_request(&mut out, &request),
        Err(Error::Unsupported)
    );
    let request = AssocRequest {
        ssid: b"ok",
        ..request
    };
    assert_eq!(
        wlan::assoc_request(&mut out[..40], &request),
        Err(Error::Unsupported)
    );
    // Un élément RSN incohérent n'est pas recopié.
    let request = AssocRequest {
        rsne: Some(&[0x30, 5, 1]),
        ..request
    };
    assert_eq!(wlan::assoc_request(&mut out, &request), Err(Error::Corrupt));
}

#[test]
fn the_ht_element_of_the_card_is_copied_whole_or_refused() {
    let base = AssocRequest {
        sta: STA,
        bssid: AP,
        seq: 0,
        band: Band::Band5G,
        ssid: b"ok",
        rates: &[],
        listen_interval: 5,
        rsne: None,
        wmm: true,
        ht: &HT_CAP,
    };
    let mut out = [0u8; 256];
    let with = wlan::assoc_request(&mut out, &base).unwrap();
    assert_eq!(
        &out[with - HT_CAP.len() - WMM_INFO.len()..with - WMM_INFO.len()],
        &HT_CAP
    );
    // Vide : aucune capacité HT, l'information WMM reste.
    let none = AssocRequest { ht: &[], ..base };
    let without = wlan::assoc_request(&mut out, &none).unwrap();
    assert_eq!(without, with - HT_CAP.len());
    assert_eq!(&out[without - WMM_INFO.len()..without], &WMM_INFO);
    // Tout ce qui n'est pas un élément 45 de 26 octets est refusé.
    let mut other_id = HT_CAP;
    other_id[0] = 61;
    let mut short_len = HT_CAP;
    short_len[1] = 25;
    for ht in [
        &other_id[..],
        &short_len[..],
        &HT_CAP[..27],
        &[45, 26][..],
        &[45][..],
    ] {
        let request = AssocRequest { ht, ..base };
        assert_eq!(
            wlan::assoc_request(&mut out, &request),
            Err(Error::Corrupt),
            "{ht:?}"
        );
    }
    let mut longer = HT_CAP.to_vec();
    longer.push(0);
    let request = AssocRequest {
        ht: &longer,
        ..base
    };
    assert_eq!(wlan::assoc_request(&mut out, &request), Err(Error::Corrupt));
}

#[test]
fn the_80211_header_length_follows_the_frame_control() {
    // Données simples, quatre adresses, QoS, QoS avec l'ordre (contrôle HT).
    assert_eq!(wlan::header_len(0x0008), 24);
    assert_eq!(wlan::header_len(0x0308), 30);
    assert_eq!(wlan::header_len(0x0088), 26);
    assert_eq!(wlan::header_len(0x8088), 30);
    assert_eq!(wlan::header_len(0x0388), 32);
    assert_eq!(wlan::header_len(0x8388), 36);
    // L'ordre sans QoS ne compte pas.
    assert_eq!(wlan::header_len(0x8008), 24);
}

#[test]
fn authentication_and_association_responses_are_read() {
    let mut auth = from_ap(0xB0);
    auth.extend_from_slice(&[0, 0, 2, 0, 0, 0]);
    let response = wlan::parse_auth(&auth).unwrap();
    assert_eq!(response.from, AP);
    assert_eq!(response.to, STA);
    assert_eq!(response.algorithm, 0);
    assert_eq!(response.transaction, 2);
    assert_eq!(response.status, 0);
    auth[28] = 17; // refusée : trop de stations
    assert_eq!(wlan::parse_auth(&auth).unwrap().status, 17);
    assert_eq!(wlan::parse_auth(&auth[..29]), None);

    for subtype in [0x10, 0x30] {
        let mut assoc = from_ap(subtype);
        assoc.extend_from_slice(&[0x11, 0x04, 0, 0, 0x05, 0xC0]);
        assoc.extend_from_slice(&[1, 1, 0x82]);
        let response = wlan::parse_assoc(&assoc).unwrap();
        assert_eq!(response.from, AP);
        assert_eq!(response.capability, 0x0411);
        assert_eq!(response.status, 0);
        assert_eq!(response.aid, 5);
        assert_eq!(response.elements, &[1, 1, 0x82]);
    }
    // Une autre trame n'est pas une réponse.
    assert_eq!(wlan::parse_assoc(&auth), None);
    assert_eq!(wlan::parse_auth(&from_ap(0x10)), None);
}

#[test]
fn deauthentication_and_disassociation_both_ways() {
    let mut out = [0u8; 64];
    let len = wlan::leave(&mut out, Leave::Deauth, STA, AP, 3, 3).unwrap();
    let mut expected = mgmt(0xC0, 3);
    expected.extend_from_slice(&[3, 0]);
    assert_eq!(&out[..len], &expected[..]);
    let len = wlan::leave(&mut out, Leave::Disassoc, STA, AP, 4, 8).unwrap();
    let mut expected = mgmt(0xA0, 4);
    expected.extend_from_slice(&[8, 0]);
    assert_eq!(&out[..len], &expected[..]);

    let mut deauth = from_ap(0xC0);
    deauth.extend_from_slice(&[7, 0]);
    assert_eq!(
        wlan::parse_leave(&deauth),
        Some(Left {
            kind: Leave::Deauth,
            from: AP,
            to: STA,
            reason: 7
        })
    );
    let mut disassoc = from_ap(0xA0);
    disassoc.extend_from_slice(&[1, 0]);
    assert_eq!(wlan::parse_leave(&disassoc).unwrap().kind, Leave::Disassoc);
    assert_eq!(wlan::parse_leave(&disassoc[..25]), None);
    assert_eq!(wlan::parse_leave(&from_ap(0xB0)), None);
}

/// Une trame de données venue du point d'accès (FromDS) : DA = STA,
/// BSSID, SA = PEER.
fn downlink(qos: bool, protected: bool, body: &[u8]) -> Vec<u8> {
    let mut out = vec![
        if qos { 0x88 } else { 0x08 },
        0x02 | if protected { 0x40 } else { 0 },
    ];
    out.extend_from_slice(&[0x2C, 0]);
    out.extend_from_slice(&STA);
    out.extend_from_slice(&AP);
    out.extend_from_slice(&PEER);
    out.extend_from_slice(&[0x20, 0x01]);
    if qos {
        out.extend_from_slice(&[6, 0]);
    }
    if protected {
        out.extend_from_slice(&[0x01, 0x02, 0, 0x20, 0x03, 0x04, 0x05, 0x06]);
    }
    out.extend_from_slice(body);
    if protected {
        out.extend_from_slice(&[0xEE; 8]);
    }
    out
}

fn snap(ethertype: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0xAA, 0xAA, 3, 0, 0, 0];
    out.extend_from_slice(&ethertype.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn ethernet(dst: [u8; 6], src: [u8; 6], ethertype: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&dst);
    out.extend_from_slice(&src);
    out.extend_from_slice(&ethertype.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

#[test]
fn a_received_data_frame_becomes_ethernet() {
    let eapol = [1, 3, 0, 0x5F, 2];
    let mut out = [0u8; 2048];
    for qos in [false, true] {
        let frame = downlink(qos, false, &snap(0x888E, &eapol));
        let received = wlan::to_ethernet(&frame, false, &mut out).unwrap();
        assert_eq!(received, Received { len: 19, pn: None });
        assert_eq!(&out[..19], &ethernet(STA, PEER, 0x888E, &eapol)[..]);
    }
}

#[test]
fn a_frame_the_card_decrypted_loses_its_ccmp_header_and_mic() {
    let mut out = [0u8; 2048];
    let ip = [0x45; 20];
    let frame = downlink(true, true, &snap(0x0800, &ip));
    let received = wlan::to_ethernet(&frame, true, &mut out).unwrap();
    assert_eq!(received.len, 34);
    assert_eq!(received.pn, Some(0x0605_0403_0201));
    assert_eq!(&out[..34], &ethernet(STA, PEER, 0x0800, &ip)[..]);
    // Pas déchiffrée par la carte : rien n'est livré.
    assert_eq!(
        wlan::to_ethernet(&frame, false, &mut out),
        Err(Error::Unsupported)
    );
    // Sans ExtIV, ce n'est pas du CCMP.
    let mut wep = frame.clone();
    wep[26 + 3] = 0;
    assert_eq!(wlan::to_ethernet(&wep, true, &mut out), Err(Error::Corrupt));
    // Trop courte pour l'en-tête et le MIC.
    assert_eq!(
        wlan::to_ethernet(&frame[..40], true, &mut out),
        Err(Error::Corrupt)
    );
}

#[test]
fn what_is_not_a_downlink_data_frame_is_refused() {
    let mut out = [0u8; 2048];
    let body = snap(0x0800, &[1, 2, 3]);
    // ToDS au lieu de FromDS.
    let mut uplink = downlink(false, false, &body);
    uplink[1] = 0x01;
    assert_eq!(
        wlan::to_ethernet(&uplink, false, &mut out),
        Err(Error::Unsupported)
    );
    // Une trame nulle (sous-type 4) ne porte rien.
    let mut null = downlink(false, false, &[]);
    null[0] = 0x48;
    assert_eq!(
        wlan::to_ethernet(&null, false, &mut out),
        Err(Error::Unsupported)
    );
    // Un A-MSDU n'est pas lu.
    let mut amsdu = downlink(true, false, &body);
    amsdu[24] |= 0x80;
    assert_eq!(
        wlan::to_ethernet(&amsdu, false, &mut out),
        Err(Error::Unsupported)
    );
    // Une trame de gestion n'est pas une trame de données.
    assert_eq!(
        wlan::to_ethernet(&from_ap(0x80), false, &mut out),
        Err(Error::Unsupported)
    );
    // Trop petite pour la sortie.
    let frame = downlink(false, false, &body);
    assert_eq!(
        wlan::to_ethernet(&frame, false, &mut out[..16]),
        Err(Error::Unsupported)
    );
    assert_eq!(
        wlan::to_ethernet(&frame[..20], false, &mut out),
        Err(Error::Corrupt)
    );
}

#[test]
fn without_snap_the_length_becomes_the_type() {
    // Ni RFC 1042 ni tunnel : la longueur du corps devient le type
    // (ieee80211_data_to_8023_exthdr).
    let mut out = [0u8; 2048];
    let frame = downlink(false, false, &[0x42, 0x42, 3, 1, 2]);
    let received = wlan::to_ethernet(&frame, false, &mut out).unwrap();
    assert_eq!(
        &out[..received.len],
        &ethernet(STA, PEER, 5, &[0x42, 0x42, 3, 1, 2])[..]
    );
    // RFC 1042 avec IPX : l'en-tête est gardé.
    let ipx = snap(0x8137, &[9]);
    let frame = downlink(false, false, &ipx);
    let received = wlan::to_ethernet(&frame, false, &mut out).unwrap();
    assert_eq!(&out[..received.len], &ethernet(STA, PEER, 9, &ipx)[..]);
    // Le tunnel 802.1H est retiré.
    let tunnel = vec![0xAA, 0xAA, 3, 0, 0, 0xF8, 0x81, 0x37, 7];
    let frame = downlink(false, false, &tunnel);
    let received = wlan::to_ethernet(&frame, false, &mut out).unwrap();
    assert_eq!(&out[..received.len], &ethernet(STA, PEER, 0x8137, &[7])[..]);
}

#[test]
fn ethernet_becomes_a_data_frame_to_the_bssid() {
    let ip = [0x45; 20];
    let eth = ethernet(PEER, STA, 0x0800, &ip);
    let mut out = [0u8; 2048];

    let plain = DataHeader {
        bssid: AP,
        seq: 0x123,
        qos: None,
        ccmp: None,
    };
    let len = wlan::from_ethernet(&eth, &plain, &mut out).unwrap();
    let mut expected = vec![0x08, 0x01, 0, 0];
    expected.extend_from_slice(&AP);
    expected.extend_from_slice(&STA);
    expected.extend_from_slice(&PEER);
    expected.extend_from_slice(&[0x30, 0x12]);
    expected.extend_from_slice(&snap(0x0800, &ip));
    assert_eq!(&out[..len], &expected[..]);

    let qos = DataHeader {
        qos: Some(3),
        ccmp: Some(Ccmp {
            pn: 0x0605_0403_0201,
            key_id: 0,
        }),
        ..plain
    };
    let len = wlan::from_ethernet(&eth, &qos, &mut out).unwrap();
    let mut expected = vec![0x88, 0x41, 0, 0];
    expected.extend_from_slice(&AP);
    expected.extend_from_slice(&STA);
    expected.extend_from_slice(&PEER);
    expected.extend_from_slice(&[0x30, 0x12, 3, 0]);
    expected.extend_from_slice(&[0x01, 0x02, 0, 0x20, 0x03, 0x04, 0x05, 0x06]);
    expected.extend_from_slice(&snap(0x0800, &ip));
    assert_eq!(&out[..len], &expected[..]);

    // IPX passe par le tunnel 802.1H.
    let len = wlan::from_ethernet(&ethernet(PEER, STA, 0x8137, &[1]), &plain, &mut out).unwrap();
    assert_eq!(&out[24..len], &[0xAA, 0xAA, 3, 0, 0, 0xF8, 0x81, 0x37, 1]);
}

#[test]
fn ethernet_that_cannot_be_framed_is_refused() {
    let mut out = [0u8; 2048];
    let plain = DataHeader {
        bssid: AP,
        seq: 0,
        qos: None,
        ccmp: None,
    };
    // Une longueur 802.3, pas un type.
    let raw = ethernet(PEER, STA, 100, &[0; 100]);
    assert_eq!(
        wlan::from_ethernet(&raw, &plain, &mut out),
        Err(Error::Unsupported)
    );
    assert_eq!(
        wlan::from_ethernet(&[0; 13], &plain, &mut out),
        Err(Error::Corrupt)
    );
    let eth = ethernet(PEER, STA, 0x0800, &[0; 64]);
    assert_eq!(
        wlan::from_ethernet(&eth, &plain, &mut out[..60]),
        Err(Error::Unsupported)
    );
    let bad_tid = DataHeader {
        qos: Some(8),
        ..plain
    };
    assert_eq!(
        wlan::from_ethernet(&eth, &bad_tid, &mut out),
        Err(Error::Unsupported)
    );
}

#[test]
fn ethernet_round_trips_through_802_11() {
    // Ce que la station émet, vu par le point d'accès qui le renverrait
    // en FromDS, redonne la même trame Ethernet.
    let eth = ethernet(PEER, STA, 0x86DD, &[0x60; 40]);
    let mut frame = [0u8; 2048];
    let header = DataHeader {
        bssid: AP,
        seq: 1,
        qos: Some(0),
        ccmp: None,
    };
    let len = wlan::from_ethernet(&eth, &header, &mut frame).unwrap();
    // Le point d'accès relaie : FromDS, A1 = DA, A3 = SA.
    let mut relayed = frame[..len].to_vec();
    relayed[1] = 0x02;
    relayed[4..10].copy_from_slice(&PEER);
    relayed[16..22].copy_from_slice(&STA);
    let mut out = [0u8; 2048];
    let received = wlan::to_ethernet(&relayed, false, &mut out).unwrap();
    assert_eq!(&out[..received.len], &eth[..]);
    assert_eq!(wlan::CCMP_HEADER + wlan::CCMP_MIC, 16);
}

#[test]
fn the_ccmp_header_is_built_and_stripped() {
    assert_eq!(
        wlan::ccmp_header(0x0605_0403_0201, 0),
        [0x01, 0x02, 0, 0x20, 0x03, 0x04, 0x05, 0x06]
    );
    assert_eq!(
        wlan::ccmp_header(0xFFFF_0000_0000_0001, 2)[..4],
        [1, 0, 0, 0xA0]
    );
    let mut body = wlan::ccmp_header(7, 1).to_vec();
    body.extend_from_slice(b"clair");
    body.extend_from_slice(&[0xEE; 8]);
    assert_eq!(wlan::strip_ccmp(&body), Ok((7, &b"clair"[..])));
    assert_eq!(wlan::strip_ccmp(&body[..15]), Err(Error::Corrupt));
    body[3] = 0;
    assert_eq!(wlan::strip_ccmp(&body), Err(Error::Corrupt));
}
