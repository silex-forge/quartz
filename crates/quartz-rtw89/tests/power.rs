//! Extinction de la puce, contre la puce simulée.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod sim;

use quartz_rtw89::power::{self, State};
use quartz_rtw89::{Chip, Error};
use sim::{IC_PWR_STATE, SYS_PW_CTRL, Sim};

const CBV: Chip = Chip { cv: 1, acv: 0 };

fn powered() -> Sim {
    let mut sim = Sim::new();
    sim.regs.insert(IC_PWR_STATE, 0x100);
    sim.regs.insert(0x00, 0x3_0000);
    sim
}

#[test]
fn the_power_state_is_read_from_ic_pwr_state() {
    let mut sim = Sim::new();
    assert_eq!(power::state(&mut sim), Ok(State::Off));
    sim.regs.insert(IC_PWR_STATE, 0x100);
    assert_eq!(power::state(&mut sim), Ok(State::On));
    sim.regs.insert(IC_PWR_STATE, 0x300);
    assert_eq!(power::state(&mut sim), Ok(State::Other(3)));
    sim.dead = true;
    assert_eq!(power::state(&mut sim), Err(Error::Absent));
}

#[test]
fn power_off_follows_rtw8851b_pwr_off_func_and_leaves_the_mac_off() {
    let mut sim = powered();
    sim.xtal[0x90] = 0xFF;
    sim.xtal[0x80] = 0xFF;
    power::off(&mut sim, CBV).unwrap();
    // Sur le bus du quartz : RFC2RF levé, OFF_EI, OFF_WEI, RF00 baissés,
    // SRAM2RFC levé, PON_EI et PON_WEI baissés, dans cet ordre.
    let si: Vec<u32> = sim.writes_to(0x270);
    assert_eq!(
        si,
        vec![
            0x8010_1090,
            0x8008_0090,
            0x8004_0090,
            0x8001_0080,
            0x8080_8090,
            0x8002_0090,
            0x8001_0090
        ]
    );
    assert_eq!(sim.xtal[0x90], 0xF0);
    assert_eq!(sim.xtal[0x80], 0xFE);
    assert_eq!(sim.reg(0x274) & 1, 1);
    assert_eq!(sim.reg(0x2F0) & 0x2_0000, 0);
    // SYS_FUNC_EN est l'octet 2 du mot 0x00 : BB remis à zéro.
    assert_eq!(sim.reg(0x00) & 0x3_0000, 0);
    // La demande d'extinction a été faite, et la MAC est éteinte.
    assert!(
        sim.writes_to(SYS_PW_CTRL)
            .iter()
            .any(|value| value & 0x200 != 0)
    );
    assert_eq!(power::state(&mut sim), Ok(State::Off));
    assert_eq!(sim.reg(0x90), 0x1_A0B2, "WLLPS_CTRL = SW_LPS_OPTION");
    assert_eq!(sim.reg(0x204) & 8, 8);
    assert_eq!(sim.reg(0x224) & 8, 8);
    assert_eq!(
        sim.reg(SYS_PW_CTRL) & 0x400,
        0x400,
        "APFM_SWLPS levé en dernier"
    );
    // Le tableau partagé avec le Bluetooth : « alimentation coupée ».
    assert_eq!(sim.writes.last(), Some(&(0xAF, 0x80, 1)));
}

#[test]
fn the_first_cut_chip_gets_the_regulator_patch_instead() {
    let mut sim = powered();
    power::off(&mut sim, Chip { cv: 0, acv: 0 }).unwrap();
    assert_eq!(sim.reg(SYS_PW_CTRL) & 0xA000_0000, 0xA000_0000);
    assert_eq!(sim.reg(0x90) & 0x2_0200, 0x2_0200);
    assert_eq!(sim.reg(0x204) & 8, 0);
}

#[test]
fn shutdown_only_switches_off_a_powered_mac() {
    let mut sim = Sim::new();
    assert_eq!(power::shutdown(&mut sim, CBV), Ok(false));
    assert!(sim.writes.is_empty(), "une puce éteinte n'est pas touchée");
    let mut sim = powered();
    assert_eq!(power::shutdown(&mut sim, CBV), Ok(true));
    assert_eq!(power::state(&mut sim), Ok(State::Off));
}

#[test]
fn a_mac_that_never_switches_off_times_out() {
    let mut sim = powered();
    sim.stuck_on = true;
    assert_eq!(power::off(&mut sim, CBV), Err(Error::Timeout));
    assert!(sim.waited <= 21_000 + 1_000, "{}", sim.waited);
}

#[test]
fn power_on_follows_rtw8851b_pwr_on_func_and_leaves_the_mac_on() {
    let mut sim = Sim::new();
    sim.xtal[0x90] = 0x10 | 0x80;
    sim.xtal[0xA1] = 0x02;
    assert_eq!(power::on(&mut sim, CBV), Ok(CBV));
    assert_eq!(power::state(&mut sim), Ok(State::On));
    // Sur le bus du quartz : isolations et mises sous tension levées,
    // radio et mémoire détachées, sommeil des LDO et latch baissés.
    assert_eq!(
        sim.writes_to(0x270),
        vec![
            0x8004_0490,
            0x8008_0890,
            0x8010_0090,
            0x8001_0190,
            0x8002_0290,
            0x8080_0090,
            0x8002_00A1,
            0x8070_0024,
            0x800F_0026,
            0x8010_0015
        ]
    );
    assert_eq!(sim.xtal[0x90], 0x0F);
    assert_eq!(sim.xtal[0xA1], 0);
    // La plateforme a été basculée cinq fois et reste en marche.
    assert_eq!(sim.writes_to(0x88), vec![1, 0, 1, 0, 1]);
    assert_eq!(sim.reg(0x8400), 0x7FFF_8000);
    assert_eq!(sim.reg(0xC000), 0x7000_803F);
    assert_eq!(sim.reg(0x2D8) & 0xF0, 0x10);
    assert_eq!(sim.reg(0x2E4) & 0x8_0400, 0x8_0400);
    assert_eq!(sim.reg(0x274) & 1, 0);
    assert_eq!(sim.reg(0x204) & 8, 8);
    assert_eq!(
        sim.reg(0x00) & 0xC100,
        0x0100,
        "ISO_EB2CORE levé, EV2EF baissés"
    );
    assert_eq!(
        sim.reg(SYS_PW_CTRL) & 0x9C00,
        0,
        "suspensions et sommeil coupés"
    );
    assert_eq!(sim.writes.last(), Some(&(0xAF, 0x81, 1)));
}

#[test]
fn a_mac_found_on_is_switched_off_then_on_again() {
    let mut sim = powered();
    assert_eq!(power::on(&mut sim, CBV), Ok(CBV));
    assert_eq!(power::state(&mut sim), Ok(State::On));
    let off = sim
        .writes
        .iter()
        .position(|write| *write == (0xAF, 0x80, 1));
    let on = sim
        .writes
        .iter()
        .position(|write| *write == (0xAF, 0x81, 1));
    assert!(off.is_some() && on > off, "extinction puis allumage");
}

#[test]
fn a_chip_without_system_power_times_out() {
    let mut sim = Sim::new();
    sim.no_power = true;
    assert_eq!(power::on(&mut sim, CBV), Err(Error::Timeout));
    // Linux réessaie une fois, après une extinction.
    assert!(sim.waited <= 45_000, "{}", sim.waited);
}

#[test]
fn a_first_cut_version_is_replaced_by_the_one_in_the_efuse() {
    let mut sim = Sim::new();
    sim.efuse[0x5EA] = 0x1F;
    let chip = power::on(&mut sim, Chip { cv: 0, acv: 0 }).unwrap();
    assert_eq!(chip, Chip { cv: 1, acv: 0 });
    // Version relue : le chemin courant des régulateurs.
    assert_eq!(sim.reg(0x204) & 8, 8);
    let mut sim = Sim::new();
    let chip = power::on(&mut sim, Chip { cv: 0, acv: 0 }).unwrap();
    assert_eq!(chip.cv, 0, "efuse vierge (0xF) : version gardée");
    assert_eq!(sim.reg(0x204) & 8, 0);
    let mut sim = Sim::new();
    sim.efuse[0x5EA] = 0x00;
    assert_eq!(
        power::on(&mut sim, CBV).unwrap(),
        CBV,
        "l'efuse n'est lu qu'en CAV"
    );
}
