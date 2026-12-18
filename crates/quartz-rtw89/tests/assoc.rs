// SPDX-License-Identifier: BSD-3-Clause
//! L'association d'une station et ses clés matérielles, contre la puce
//! simulée : les commandes et les registres que Linux écrirait, dans
//! l'ordre.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod sim;

use quartz_rtw89::assoc::{Bss, Ht, Peer, Session, TxKey};
use quartz_rtw89::channel::Band;
use quartz_rtw89::pci::{self, Commands};
use quartz_rtw89::station::{Buffer, Link};
use quartz_rtw89::{Error, Host};
use sim::Sim;

const MAC: [u8; 6] = [2, 0x11, 0x22, 0x33, 0x44, 0x55];
const BSSID: [u8; 6] = [0xA0, 0xB1, 0xC2, 0xD3, 0xE4, 0xF5];
const PTK: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0xA, 0xB, 0xC, 0xD, 0xE, 0xF];
const GTK: [u8; 16] = [0x55; 16];
/// Le registre de la ligne des commandes H2C (`CH12_IDX`).
const CH12_IDX: u32 = 0x1080;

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

fn sent(sim: &Sim) -> Vec<(u8, u8, u8)> {
    sim.h2c.iter().map(|(c, k, f, _)| (*c, *k, *f)).collect()
}

fn bss(band: Band) -> Bss {
    Bss {
        bssid: BSSID,
        band,
        beacon_int: 100,
        dtim_period: 2,
    }
}

/// Un point d'accès HT20 sur 2,4 GHz, tous débits, SGI 20, à −50 dBm.
fn ht_peer() -> Peer {
    Peer {
        aid: 5,
        rates: 0xFFF,
        ht: Some(Ht {
            mcs: 0xFF,
            sgi20: true,
            ldpc: false,
            rx_stbc: true,
        }),
        rssi: 2 * (110 - 50),
    }
}

fn xor(address: [u8; 6]) -> u32 {
    u32::from(address.iter().fold(0, |h, b| h ^ b))
}

fn joined(band: Band) -> (Sim, Link, Box<Buffer>, Session) {
    let (mut sim, mut link, mut buffer) = running();
    let session = link.join(&mut sim, &mut buffer, MAC, &bss(band)).unwrap();
    sim.h2c.clear();
    sim.writes.clear();
    (sim, link, buffer, session)
}

fn associated() -> (Sim, Link, Box<Buffer>, Session) {
    let (mut sim, mut link, mut buffer, mut session) = joined(Band::Band2G);
    link.associated(&mut sim, &mut buffer, &mut session, &ht_peer())
        .unwrap();
    sim.h2c.clear();
    sim.writes.clear();
    (sim, link, buffer, session)
}

#[test]
fn opening_the_station_is_linux_vif_init() {
    let (mut sim, mut link, mut buffer) = running();
    link.open_station(&mut sim, &mut buffer, MAC).unwrap();
    assert_eq!(
        sent(&sim),
        [(1, 9, 8), (1, 8, 4), (1, 8, 0), (1, 6, 0), (1, 5, 2)]
    );
    // rtw89_mac_dmac_tbl_init puis cmac_tbl_init, par l'accès indirect.
    let indirect: Vec<(u32, u32)> = sim
        .writes
        .iter()
        .filter(|(at, _, _)| *at == 0x0C04 || *at >= 0x40000)
        .map(|(at, value, _)| (*at, *value))
        .collect();
    let mut expected = Vec::new();
    for i in 0..4 {
        expected.push((0x0C04, 0x1880_0000 + i * 4));
        expected.push((0x40000, 0));
    }
    expected.push((0x0C04, 0x1884_0000));
    for (i, value) in [4, 0x400A_0004, 0, 0, 0, 0x0E43_000B, 0, 0xB_8109]
        .into_iter()
        .enumerate()
    {
        expected.push((0x40000 + 4 * i as u32, value));
    }
    assert_eq!(indirect, expected);
    // Le port d'abord, puis les tables, puis la première commande.
    let at = |pred: &dyn Fn(u32) -> bool| sim.writes.iter().position(|(a, _, _)| pred(*a));
    let port = at(&|a| a == 0xC400).unwrap();
    let tables = at(&|a| a == 0x0C04).unwrap();
    let first_h2c = at(&|a| a == CH12_IDX).unwrap();
    assert!(port < tables && tables < first_h2c);
    // La table d'adresses porte le mode des clés RTW89_ADDR_CAM_SEC_NORMAL.
    let cam = &sim.h2c[3].3;
    assert_eq!(word(cam, 36), 2 << 16);
    // rtw89_fw_h2c_default_cmac_tbl, macid 0, voie A seule.
    let cmac = &sim.h2c[4].3;
    assert_eq!(cmac.len(), 68);
    assert_eq!(word(cmac, 0), 0x80);
    assert_eq!(word(cmac, 4 * 6), 1 << 16);
    assert_eq!(word(cmac, 4 * 9), 1 << 21);
    assert_eq!(word(cmac, 4 * 13), 7 << 9);
    assert_eq!(word(cmac, 4 * 14), 0xFFFF_0000);
    assert_eq!(word(cmac, 4 * 15), 3 << 18 | 0xF << 24);
    let others: u32 = [1, 2, 3, 4, 5, 7, 8, 10, 11, 12, 16]
        .iter()
        .map(|w| word(cmac, 4 * w))
        .sum();
    assert_eq!(others, 0);
}

#[test]
fn joining_points_the_cams_at_the_bss() {
    let (mut sim, mut link, mut buffer) = running();
    link.join(&mut sim, &mut buffer, MAC, &bss(Band::Band2G))
        .unwrap();
    assert_eq!(sent(&sim), [(1, 6, 0)]);
    let cam = &sim.h2c[0].3;
    assert_eq!(cam.len(), 60);
    // Valide, sans lien, hachages de l'adresse propre et du BSSID.
    assert_eq!(word(cam, 8), 1 | xor(MAC) << 16 | xor(BSSID) << 24);
    assert_eq!(&cam[16..22], &MAC);
    assert_eq!(&cam[22..28], &BSSID);
    assert_eq!(word(cam, 36), 2 << 16);
    assert_eq!(word(cam, 52), 1 | 0x3F << 2 | 0xA0 << 16 | 0xB1 << 24);
    assert_eq!(word(cam, 56), 0xF5E4_D3C2);
    // Aucun registre du port n'est touché avant l'association.
    assert!(sim.writes_to(0xC400).is_empty());
}

#[test]
fn association_follows_core_sta_link_assoc_then_the_port() {
    let (mut sim, mut link, mut buffer, mut session) = joined(Band::Band2G);
    link.associated(&mut sim, &mut buffer, &mut session, &ht_peer())
        .unwrap();
    assert_eq!(sent(&sim), [(1, 5, 2), (1, 8, 0), (1, 6, 0), (2, 1, 0)]);
    // rtw89_fw_h2c_assoc_cmac_tbl : CCK 1 M au plus bas sur 2,4 GHz.
    let cmac = &sim.h2c[0].3;
    assert_eq!(word(cmac, 0), 0x80);
    assert_eq!(word(cmac, 4), 1 << 25 | 1 << 26);
    assert_eq!(word(cmac, 8), 0);
    assert_eq!(word(cmac, 4 * 7), 1 << 17);
    assert_eq!(word(cmac, 4 * 9), 3 << 25);
    assert_eq!(word(cmac, 4 * 10), 0xF << 28 | 1 << 11);
    assert_eq!(word(cmac, 4 * 11), 1 << 6);
    assert_eq!(word(cmac, 4 * 13), 7);
    assert_eq!(word(cmac, 4 * 14), 1 << 13);
    assert_eq!(word(cmac, 4 * 15), 1 << 17 | 0xF << 20 | 3 << 30);
    assert_eq!(word(cmac, 4 * 16), 3 << 28);
    // join_info : connectée, INFRA, station.
    assert_eq!(word(&sim.h2c[1].3, 0), 2 << 24 | 1 << 26);
    // Table d'adresses : INFRA, AID.
    let cam = &sim.h2c[2].3;
    assert_eq!(word(cam, 8) & 0b111, 1 | 2 << 1);
    assert_eq!(word(cam, 36), 5 | 2 << 16);
    // Adaptation de débit : CCK, OFDM, HT ; −50 dBm garde MCS 4 à 7.
    let ra = &sim.h2c[3].3;
    assert_eq!(ra.len(), 16);
    assert_eq!(word(ra, 0), 7 << 1 | 1 << 18 | 1 << 20 | 1 << 21 | 1 << 23);
    assert_eq!(word(ra, 4), 0xF_0000);
    assert_eq!(word(ra, 8), 0);
    assert_eq!(word(ra, 12), 0);
    // L'adaptation de débit ne demande pas sa fin.
    let ra_packet = sim.packets.last().unwrap();
    assert_eq!(ra_packet.payload[5] & 0x80, 0);
    // Le port passe en INFRA après les commandes.
    assert_eq!(sim.read32(0xC400) >> 10 & 0b11, 2);
    let last_h2c = sim.writes.iter().rposition(|(a, _, _)| *a == CH12_IDX);
    let first_port = sim.writes.iter().position(|(a, _, _)| *a == 0xC400);
    assert!(last_h2c < first_port);
    assert_eq!(sim.read32(0xC414) & 0xFFFF, 100);
    assert_eq!(sim.read32(0xC424) >> 16 & 0xFF00, 2 << 8);
}

#[test]
fn a_legacy_peer_on_5_ghz_gets_ofdm_only() {
    let (mut sim, mut link, mut buffer, mut session) = joined(Band::Band5G);
    let peer = Peer {
        aid: 1,
        rates: 0xFF,
        ht: None,
        rssi: 0,
    };
    link.associated(&mut sim, &mut buffer, &mut session, &peer)
        .unwrap();
    // OFDM 6 M au plus bas.
    assert_eq!(word(&sim.h2c[0].3, 8), 4 << 28);
    let ra = &sim.h2c[3].3;
    assert_eq!(word(ra, 0), 2 << 1 | 1 << 20);
    assert_eq!(word(ra, 4), 0xFF0);
}

#[test]
fn a_pairwise_key_goes_to_sec_cam_0_and_slot_0() {
    let (mut sim, mut link, mut buffer, mut session) = associated();
    let key = link
        .install_pairwise(&mut sim, &mut buffer, &mut session, &PTK)
        .unwrap();
    assert_eq!(
        key,
        TxKey {
            sec_cam_idx: 0,
            sec_type: 6,
            key_id: 0
        }
    );
    assert_eq!(sent(&sim), [(1, 10, 1), (1, 6, 0)]);
    let sec = &sim.h2c[0].3;
    assert_eq!(sec.len(), 24);
    assert_eq!(word(sec, 0), 20 << 16);
    assert_eq!(word(sec, 4), 6);
    assert_eq!(&sec[8..24], &PTK);
    // Accusé de réception demandé, fin non demandée.
    let hdr1 = sim.packets[sim.packets.len() - 2].payload[5];
    assert_eq!(hdr1 & 0xC0, 0x40);
    let cam = &sim.h2c[1].3;
    assert_eq!(word(cam, 36), 5 | 2 << 16);
    assert_eq!(word(cam, 40), 1);
    assert_eq!(word(cam, 44), 0);
}

#[test]
fn a_group_key_takes_the_next_sec_cam_and_a_group_slot() {
    let (mut sim, mut link, mut buffer, mut session) = associated();
    link.install_pairwise(&mut sim, &mut buffer, &mut session, &PTK)
        .unwrap();
    let index = link
        .install_group(&mut sim, &mut buffer, &mut session, 2, &GTK)
        .unwrap();
    assert_eq!(index, 1);
    let sec = &sim.h2c[2].3;
    assert_eq!(word(sec, 0), 1 | 20 << 16);
    assert_eq!(&sec[8..24], &GTK);
    let cam = &sim.h2c[3].3;
    // Entrée 2 : identifiant de clé 2 (bits 23:22), clé 1 de la table.
    assert_eq!(word(cam, 36), 5 | 2 << 16 | 2 << 22);
    assert_eq!(word(cam, 40), 0b101 | 1 << 24);
}

#[test]
fn keys_out_of_place_are_refused_before_any_command() {
    let (mut sim, mut link, mut buffer, mut session) = associated();
    for id in [0, 4] {
        assert_eq!(
            link.install_group(&mut sim, &mut buffer, &mut session, id, &GTK),
            Err(Error::Unsupported)
        );
    }
    for _ in 0..2 {
        link.install_pairwise(&mut sim, &mut buffer, &mut session, &PTK)
            .unwrap();
    }
    let commands = sim.h2c.len();
    assert_eq!(
        link.install_pairwise(&mut sim, &mut buffer, &mut session, &PTK),
        Err(Error::Unsupported)
    );
    assert_eq!(sim.h2c.len(), commands);
}

#[test]
fn a_key_whose_cam_update_fails_is_forgotten() {
    let (mut sim, mut link, mut buffer, mut session) = associated();
    sim.mute = true;
    assert_eq!(
        link.install_pairwise(&mut sim, &mut buffer, &mut session, &PTK),
        Err(Error::Timeout)
    );
    sim.mute = false;
    sim.h2c.clear();
    let key = link
        .install_pairwise(&mut sim, &mut buffer, &mut session, &PTK)
        .unwrap();
    assert_eq!(key.sec_cam_idx, 0);
    assert_eq!(word(&sim.h2c[1].3, 40), 1);
}

#[test]
fn leaving_undoes_keys_then_the_link_then_the_bssid() {
    let (mut sim, mut link, mut buffer, mut session) = associated();
    sim.regs.insert(0xCD80, 0xF0 | 0b111);
    link.install_pairwise(&mut sim, &mut buffer, &mut session, &PTK)
        .unwrap();
    link.install_group(&mut sim, &mut buffer, &mut session, 1, &GTK)
        .unwrap();
    sim.h2c.clear();
    link.leave(&mut sim, &mut buffer, session).unwrap();
    assert_eq!(
        sent(&sim),
        [
            (1, 6, 0),
            (1, 6, 0),
            (1, 5, 2),
            (1, 8, 0),
            (1, 6, 0),
            (1, 6, 0)
        ]
    );
    // Les clés tombent une à une : la paire, puis le groupe. Comme dans
    // Linux, seul le bit de validité tombe ; numéro et identifiant restent.
    assert_eq!(word(&sim.h2c[0].3, 40), 0b100 | 1 << 24);
    assert_eq!(word(&sim.h2c[1].3, 40), 1 << 24);
    // Réception des NDPA de formation de faisceau coupée.
    assert_eq!(sim.read32(0xCD80), 0xF0);
    // join_info déconnectée ; table sans lien ni AID.
    assert_eq!(word(&sim.h2c[3].3, 0), 1 << 8 | 1 << 26);
    let cam = &sim.h2c[4].3;
    assert_eq!(word(cam, 8) & 0b111, 1);
    assert_eq!(word(cam, 36), 2 << 16 | 1 << 22);
    assert_eq!(word(cam, 40), 1 << 24);
    assert_eq!(&cam[22..28], &BSSID);
    // Puis le BSSID remis à zéro.
    let cam = &sim.h2c[5].3;
    assert_eq!(&cam[22..28], &[0; 6]);
    assert_eq!(word(cam, 52), 1 | 0x3F << 2);
}

#[test]
fn the_rates_of_the_access_point_become_the_mask_of_rtw89_bitrates() {
    use quartz_rtw89::assoc::rate_mask;
    // 1, 2, 5,5, 11 de base, 6 à 54 : les douze bits en 2,4 GHz.
    let all = [
        0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24, 0x30, 0x48, 0x60, 0x6c,
    ];
    assert_eq!(rate_mask(Band::Band2G, &all), 0x0FFF);
    // En 5 GHz, seuls les débits OFDM comptent, à partir du bit 0.
    assert_eq!(rate_mask(Band::Band5G, &all), 0x00FF);
    assert_eq!(rate_mask(Band::Band5G, &[0x8c, 0x98, 0xb0]), 0b1_0101);
    // Un débit inconnu (le sélecteur HT 0xFF) est ignoré.
    assert_eq!(rate_mask(Band::Band2G, &[0xFF, 0x82]), 1);
}

#[test]
fn ht_capabilities_are_crossed_with_ours() {
    use quartz_rtw89::assoc::peer_ht;
    // Élément 45 : capacités LDPC, SGI 20, RX STBC 1 ; MCS 0 à 15.
    let mut ht = vec![45, 26];
    ht.extend_from_slice(&(0x0001u16 | 0x0020 | 0x0100).to_le_bytes());
    ht.push(0x17);
    ht.extend_from_slice(&[0xFF, 0xFF]);
    ht.extend_from_slice(&[0; 21]);
    let elements = [&[1u8, 1, 0x82][..], &ht].concat();
    assert_eq!(
        peer_ht(&elements, true),
        Some(Ht {
            mcs: 0xFF,
            sgi20: true,
            ldpc: true,
            rx_stbc: true,
        })
    );
    // Sans WMM, nous n'annonçons pas le HT : pas de HT.
    assert_eq!(peer_ht(&elements, false), None);
    // Sans élément HT, ou tronqué : pas de HT.
    assert_eq!(peer_ht(&[1, 1, 0x82], true), None);
    assert_eq!(peer_ht(&ht[..10], true), None);
}
