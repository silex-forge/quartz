//! Identification de la puce et bus série du quartz, contre la puce
//! simulée.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod sim;

use quartz_rtw89::{Chip, Error, identify, xtal};
use sim::{Sim, XTAL_SI_CTRL};

#[test]
fn the_chip_version_comes_from_sys_cfg1_and_the_analog_one_from_the_crystal_bus() {
    let mut sim = Sim::new();
    let chip = identify(&mut sim).unwrap();
    assert_eq!(chip, Chip { cv: 1, acv: 0 });
    sim.xtal[0x41] = 0x37;
    sim.regs.insert(0xF0, 0xDEAD_2ABC);
    assert_eq!(identify(&mut sim).unwrap(), Chip { cv: 2, acv: 7 });
}

#[test]
fn registers_all_ones_mean_no_chip() {
    let mut sim = Sim::new();
    sim.dead = true;
    assert_eq!(identify(&mut sim), Err(Error::Absent));
}

#[test]
fn a_crystal_read_encodes_address_and_read_mode_then_waits_for_the_poll_bit() {
    let mut sim = Sim::new();
    sim.xtal[0x90] = 0xA5;
    assert_eq!(xtal::read(&mut sim, 0x90), Ok(0xA5));
    // Adresse 0x90, mode lecture (1) aux bits 24-25, demande au bit 31.
    assert_eq!(sim.writes_to(XTAL_SI_CTRL), vec![0x8100_0090]);
}

#[test]
fn a_crystal_write_changes_only_the_masked_bits() {
    let mut sim = Sim::new();
    sim.xtal[0x90] = 0b1010_0000;
    xtal::write(&mut sim, 0x90, 0b0000_0101, 0b0000_1111).unwrap();
    assert_eq!(sim.xtal[0x90], 0b1010_0101);
    assert_eq!(sim.writes_to(XTAL_SI_CTRL), vec![0x800F_0590]);
}

#[test]
fn a_silent_crystal_bus_times_out_after_fifty_milliseconds() {
    let mut sim = Sim::new();
    sim.si_stuck = true;
    assert_eq!(xtal::read(&mut sim, 0x41), Err(Error::Timeout));
    assert!(
        sim.waited >= 50_000 && sim.waited <= 51_000,
        "{}",
        sim.waited
    );
    assert_eq!(xtal::write(&mut sim, 0x90, 1, 1), Err(Error::Timeout));
}
