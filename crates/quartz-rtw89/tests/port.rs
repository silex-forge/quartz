//! Le port 0 d'une station sans lien, contre la puce simulée.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod sim;

use quartz_rtw89::{Host, port};
use sim::Sim;

#[test]
fn a_stopped_port_is_set_up_for_no_link_then_started() {
    let mut sim = Sim::new();
    // Bits laissés par un autre : type de réseau, filtre BSSID, balises.
    sim.regs
        .insert(0xC400, 0b10 << 10 | 1 << 4 | 1 << 12 | 1 << 13 | 0b11);
    sim.regs.insert(0xC63C, 0x0001_0001 | 0x0002_0000);
    sim.regs.insert(0xC568, 0x00FF_FFFF);
    port::update(&mut sim).unwrap();
    assert_eq!(sim.read32(0xC400), 1 << 2);
    assert_eq!(sim.read32(0xC414) & 0xFFFF, 100);
    assert_eq!(sim.read32(0xC404), 200 << 16 | 2);
    assert_eq!(sim.read32(0xC40C) & 0x0FFF, 160);
    assert_eq!(sim.read32(0xC40C) >> 16 & 0x0FFF, 5);
    assert_eq!(sim.read32(0xC410) >> 16 & 0xFF00, 1 << 8);
    assert_eq!(sim.read32(0xC63C), 0x0002_0000);
    assert_eq!(sim.read32(0xC568), 1);
    assert_eq!(sim.read32(0xCA08) & 0b11, 0b11);
    // La fonction du port s'allume en dernier, avant l'avance des balises.
    let order: Vec<u32> = sim.writes.iter().map(|(at, _, _)| *at).collect();
    let started = order.iter().rposition(|at| *at == 0xC400).unwrap();
    assert!(order[started + 1..].contains(&0xC40C));
    // Un port arrêté ne se remet pas à zéro et ne fait pas attendre.
    assert!(sim.writes_to(0xC434).is_empty());
    assert!(sim.waited < 1000);
}

#[test]
fn a_running_port_is_stopped_after_a_beacon_and_its_timer_reset() {
    let mut sim = Sim::new();
    sim.regs.insert(0xC400, 1 << 2 | 1 << 16);
    port::update(&mut sim).unwrap();
    let writes = sim.writes_to(0xC400);
    assert_eq!(writes[0], 0);
    assert_eq!(writes[1], 1 << 5);
    assert_eq!(sim.writes_to(0xC434), vec![0]);
    assert!(sim.waited >= 101_000);
    assert_eq!(sim.read32(0xC400) & 1 << 2, 1 << 2);
}

#[test]
fn a_missing_card_is_reported() {
    let mut sim = Sim::new();
    sim.dead = true;
    assert_eq!(port::update(&mut sim), Err(quartz_rtw89::Error::Absent));
}

#[test]
fn an_infra_port_follows_the_beacons_of_its_bss() {
    let mut sim = Sim::new();
    sim.regs.insert(0xC400, 1 << 12);
    let config = port::Config::infra(200, 3);
    port::configure(&mut sim, &config).unwrap();
    // Type 2 (INFRA), protection TBTT et BRK_SETUP, filtre BSSID,
    // synchronisation sur les balises ; pas d'émission de balises.
    assert_eq!(
        sim.read32(0xC400),
        1 << 2 | 2 << 10 | 1 << 13 | 1 << 16 | 1 << 4 | 1 << 3
    );
    assert_eq!(sim.read32(0xC414) & 0xFFFF, 200);
    // Période DTIM dans B_AX_DTIM_NUM_MASK (bits 15:8 de 0xC426).
    assert_eq!(sim.read32(0xC424) >> 16 & 0xFF00, 3 << 8);
    assert!(sim.waited < 1000);
}

#[test]
fn a_running_infra_port_waits_one_of_its_own_beacons() {
    let mut sim = Sim::new();
    sim.regs.insert(0xC400, 1 << 2);
    port::configure(&mut sim, &port::Config::infra(50, 1)).unwrap();
    assert!((51_000..52_000).contains(&sim.waited));
}

#[test]
fn a_bss_without_beacon_interval_gets_the_default() {
    let mut sim = Sim::new();
    port::configure(&mut sim, &port::Config::infra(0, 1)).unwrap();
    assert_eq!(sim.read32(0xC414) & 0xFFFF, 100);
}

#[test]
fn update_is_the_no_link_configuration() {
    let mut a = Sim::new();
    let mut b = Sim::new();
    port::update(&mut a).unwrap();
    port::configure(&mut b, &port::Config::NO_LINK).unwrap();
    assert_eq!(a.writes, b.writes);
}
