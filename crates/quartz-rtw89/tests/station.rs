// SPDX-License-Identifier: BSD-3-Clause
//! Le dialogue avec le micrologiciel, contre la puce simulée : commandes
//! acquittées ou refusées, rôle de station, balayage.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod sim;

use quartz_80211::networks::{Network, Security};
use quartz_rtw89::pci::{self, Commands};
use quartz_rtw89::station::{Buffer, Heard, Link};
use quartz_rtw89::tx;
use quartz_rtw89::{Error, Host};
use sim::{Sim, c2h_buffer, rx_buffer};

const MAC: [u8; 6] = [2, 0x11, 0x22, 0x33, 0x44, 0x55];

/// L'efuse de la carte d'essai : RFE 2.
const INFO: quartz_rtw89::efuse::Info = quartz_rtw89::efuse::Info {
    mac: MAC,
    rfe_type: 2,
    xtal_cap: 0x40,
    country: [0xFF; 2],
};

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

fn beacon(bssid: [u8; 6], ssid: &[u8], channel: u8) -> Vec<u8> {
    let mut frame = vec![0x80, 0, 0, 0];
    frame.extend_from_slice(&[0xFF; 6]);
    frame.extend_from_slice(&bssid);
    frame.extend_from_slice(&bssid);
    frame.extend_from_slice(&[0; 2 + 8 + 2]);
    frame.extend_from_slice(&0x11u16.to_le_bytes());
    frame.extend_from_slice(&[0, ssid.len() as u8]);
    frame.extend_from_slice(ssid);
    frame.extend_from_slice(&[3, 1, channel, 48, 2, 1, 0]);
    frame.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    frame
}

fn report(rssi: u8) -> Vec<u8> {
    vec![0x80, 0, 0, 0, rssi, 0, 0, 0]
}

#[test]
fn the_station_is_declared_like_linux() {
    let (mut sim, mut link, mut buffer) = running();
    assert_eq!(link.station(&mut sim, &mut buffer, MAC), Ok([0; 3]));
    let sent: Vec<_> = sim.h2c.iter().map(|(c, k, f, _)| (*c, *k, *f)).collect();
    assert_eq!(sent, [(1, 9, 8), (1, 8, 4), (1, 8, 0), (1, 6, 0)]);
    // macid 0 délié : pause_grp nul, mask_grp[0] = 1.
    assert_eq!(sim.h2c[0].3.len(), 32);
    assert_eq!(word(&sim.h2c[0].3, 0), 0);
    assert_eq!(word(&sim.h2c[0].3, 16), 1);
    // upd_mode 0 (RTW89_ROLE_CREATE) ; 1 serait une suppression.
    assert_eq!(word(&sim.h2c[1].3, 0), 1 << 13);
    assert_eq!(word(&sim.h2c[2].3, 0), 1 << 8 | 1 << 26);
    // Le port 0 tourne, sans lien.
    assert_eq!(sim.read32(0xC400) & (1 << 2 | 0b11 << 10), 1 << 2);
    let cam = &sim.h2c[3].3;
    assert_eq!(cam.len(), 60);
    assert_eq!(word(cam, 4), 0x40 << 16);
    let hash = MAC.iter().fold(0, |h, b| h ^ b);
    assert_eq!(word(cam, 8), 1 | u32::from(hash) << 16);
    assert_eq!(&cam[16..22], &MAC);
    assert_eq!(word(cam, 48), 0x08 << 16);
    assert_eq!(word(cam, 52), 1 | 0x3F << 2);
}

#[test]
fn commands_are_numbered_and_ask_for_their_end() {
    let (mut sim, mut link, mut buffer) = running();
    link.station(&mut sim, &mut buffer, MAC).unwrap();
    let seqs: Vec<u8> = sim.packets.iter().map(|packet| packet.payload[3]).collect();
    assert_eq!(seqs, [0, 1, 2, 3]);
    // La levée de pause ne demande pas sa fin ; les trois autres, si.
    assert_eq!(sim.packets[0].payload[5] & 0x80, 0);
    assert!(sim.packets[1..].iter().all(|p| p.payload[5] & 0x80 != 0));
    // Accusé de réception forcé pour le numéro 0, pas pour le 1.
    assert_eq!(sim.packets[0].payload[5] & 0x40, 0x40);
    assert_eq!(sim.packets[1].payload[5] & 0x40, 0);
}

#[test]
fn the_codes_of_the_station_commands_are_given_not_judged() {
    let (mut sim, mut link, mut buffer) = running();
    sim.refuse.insert((8, 0), 0x42);
    assert_eq!(link.station(&mut sim, &mut buffer, MAC), Ok([0, 0x42, 0]));
    assert_eq!(sim.h2c.len(), 4);
}

#[test]
fn a_silent_firmware_times_out_after_a_second() {
    let (mut sim, mut link, mut buffer) = running();
    sim.mute = true;
    assert_eq!(
        link.station(&mut sim, &mut buffer, MAC),
        Err(Error::Timeout)
    );
    assert!((1_000_000..1_100_000).contains(&sim.waited));
}

#[test]
fn an_answer_to_another_command_is_not_taken() {
    let (mut sim, mut link, mut buffer) = running();
    sim.mute = true;
    let stale = 8u32 << 2 | 4 << 8 | 7 << 24;
    sim.deliver(c2h_buffer(0, 1, &stale.to_le_bytes()));
    assert_eq!(
        link.station(&mut sim, &mut buffer, MAC),
        Err(Error::Timeout)
    );
    assert_eq!(sim.h2c.len(), 2);
}

#[test]
fn a_scan_lists_networks_with_their_signal() {
    let (mut sim, mut link, mut buffer) = running();
    sim.scan_packets = vec![
        c2h_buffer(1, 9, &(1u32 | 3 << 16).to_le_bytes()),
        rx_buffer(0, 2, &beacon([0xA; 6], b"maison", 6)),
        rx_buffer(1, 2, &report(100)),
        rx_buffer(0, 3, &beacon([0xB; 6], b"voisin", 0)),
        rx_buffer(7, 0, &[0; 8]),
    ];
    let mut seen: Vec<Network> = Vec::new();
    let mut heard = Heard::default();
    assert_eq!(
        link.scan(&mut sim, &mut buffer, &mut heard, |n| seen.push(n)),
        Ok(())
    );
    // Messages : le canal et la fin du balayage (les accusés de fin des
    // commandes sont pris par elles).
    assert_eq!(
        heard,
        Heard {
            frames: 2,
            reports: 1,
            messages: 2,
            channels: 1,
            others: 1,
            first: [
                (1, 1, 9, 3 << 16 | 1),
                (1, 1, 9, 5 << 16),
                (0, 0, 0, 0),
                (0, 0, 0, 0)
            ],
        }
    );
    assert_eq!(seen.len(), 2);
    // Accusés compris : chaque paquet de RXQ compte.
    // Deux accusés de fin et les six paquets entendus.
    assert_eq!(link.taken(), [8, 0]);
    assert_eq!(seen[0].ssid(), b"maison");
    assert_eq!((seen[0].channel, seen[0].signal), (6, Some(-60)));
    assert_eq!(seen[0].security, Security::Rsn);
    assert_eq!(seen[1].ssid(), b"voisin");
    assert_eq!((seen[1].channel, seen[1].signal), (1, None));
    let sent: Vec<_> = sim.h2c.iter().map(|(c, k, f, _)| (*c, *k, *f)).collect();
    assert_eq!(sent, [(1, 9, 0x16), (1, 9, 0x17)]);
    let list = &sim.h2c[0].3;
    assert_eq!(&list[..4], &[38, 7, 0, 0]);
    assert_eq!(list.len(), 4 + 38 * 28);
    // Filtre de balayage pendant, filtre normal après.
    let filters = sim.writes_to(0xCE20);
    assert_eq!(filters.len(), 2);
    assert_ne!(filters[0], filters[1]);
}

#[test]
fn a_scan_that_never_ends_restores_the_filter() {
    let (mut sim, mut link, mut buffer) = running();
    sim.refuse.insert((9, 0x17), 1);
    let mut seen = 0;
    assert_eq!(
        link.scan(&mut sim, &mut buffer, &mut Heard::default(), |_| seen += 1),
        Err(Error::Rejected(1))
    );
    assert_eq!(sim.writes_to(0xCE20).len(), 2);
    assert_eq!(seen, 0);
}

#[test]
fn more_packets_than_buffers_are_all_read() {
    let (mut sim, mut link, mut buffer) = running();
    sim.scan_packets = (0..40u8)
        .map(|i| rx_buffer(0, 0, &beacon([i; 6], b"x", 1)))
        .collect();
    let mut seen = 0;
    assert_eq!(
        link.scan(&mut sim, &mut buffer, &mut Heard::default(), |_| seen += 1),
        Ok(())
    );
    assert_eq!(seen, 40);
    assert_eq!(sim.read32(0x1050) & 0xFFF, sim.read32(0x1050) >> 16 & 0xFFF);
}

#[test]
fn a_file_without_tables_is_refused_before_touching_the_card() {
    let (mut sim, mut link, mut buffer) = running();
    let writes = sim.writes.len();
    assert_eq!(
        quartz_rtw89::radio::start(&mut sim, &mut link, &mut buffer, &[0x00; 64], &INFO, 1),
        Err(quartz_rtw89::radio::Failed {
            step: "tables",
            error: Error::Unsupported
        })
    );
    let mfw = [
        0xFF, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 5, 0, 0, 32, 0, 0, 0, 4, 0, 0, 0, 0,
        0, 0, 0, 1, 2, 3, 4,
    ];
    assert_eq!(
        quartz_rtw89::radio::start(&mut sim, &mut link, &mut buffer, &mfw, &INFO, 1),
        Err(quartz_rtw89::radio::Failed {
            step: "tables",
            error: Error::Unsupported
        })
    );
    assert_eq!(sim.writes.len(), writes);
}

#[test]
fn only_the_six_low_bits_of_a_scan_answer_count() {
    let (mut sim, mut link, mut buffer) = running();
    sim.refuse.insert((9, 0x16), 0x40);
    assert_eq!(
        link.scan(&mut sim, &mut buffer, &mut Heard::default(), |_| {}),
        Ok(())
    );
}

#[test]
fn frames_sent_through_the_link_come_back_while_it_receives() {
    let (mut sim, mut link, mut buffer) = running();
    sim.release = Some(0);
    let mut frame = vec![0xB0, 0, 0, 0];
    frame.extend_from_slice(&[0x02; 6]);
    frame.extend_from_slice(&MAC);
    frame.extend_from_slice(&[0x02; 6]);
    frame.extend_from_slice(&[0, 0, 0, 0, 1, 0, 0, 0]);
    // Plus de trames que de tampons de gestion : la réception rend les
    // tampons au fil des rapports de libération.
    for _ in 0..3 * tx::MGMT_SLOTS {
        link.transmit(&mut sim, &frame, tx::Kind::Mgmt, None)
            .unwrap();
        while link.receive(&mut sim, &mut buffer).unwrap().is_some() {}
    }
    assert_eq!(link.in_flight(), (0, 0));
    // Les rapports s'additionnent : toutes acquittées, aucune perdue.
    let released = link.released();
    assert_eq!(released.acked, 3 * u16::from(tx::MGMT_SLOTS));
    assert_eq!(released.failed, 0);
    link.set_band(quartz_rtw89::channel::Band::Band5G);
}
