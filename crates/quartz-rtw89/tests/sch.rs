// SPDX-License-Identifier: BSD-3-Clause
//! L'ordonnanceur d'émission, arrêté et repris par les registres de
//! commande du micrologiciel, et le réglage complet d'un canal.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod phy_sim;

use phy_sim::{C2HREG_CTRL, H2CREG_CTRL, Sim};
use quartz_rtw89::Error;
use quartz_rtw89::channel::{Band, Channel, Efuse};
use quartz_rtw89::gain::Gains;
use quartz_rtw89::sch::{self, Mailbox};

const CTN_TXEN: u32 = 0xC348;
const UDM1: u32 = 0x1F4;

#[test]
fn stop_and_resume_go_through_the_mailbox() {
    let mut sim = Sim::new();
    sim.regs.insert(CTN_TXEN, 0xABCD_FFFF);
    let mut mailbox = Mailbox::new();
    let tx_en = sch::stop_sch_tx(&mut sim, Some(&mut mailbox)).unwrap();
    assert_eq!(tx_en, 0xFFFF);
    // SCH_TX_EN (5), deux mots, tx_en 0 ; masque 0xFFFF, bande 0.
    assert_eq!(sim.h2c_regs, [[5 | 2 << 8, 0xFFFF, 0, 0]]);
    // Compteurs : commandes aux bits 11..8 d'UDM1, réponses aux bits
    // 15..12 ; la boîte de réponse est rendue.
    assert_eq!(sim.reg(UDM1) >> 8 & 0xFF, 0x11);
    assert_eq!(sim.reg(C2HREG_CTRL) & 0xFF, 0);
    // Le registre n'est pas touché quand le micrologiciel tourne.
    assert_eq!(sim.reg(CTN_TXEN), 0xABCD_FFFF);

    sch::resume_sch_tx(&mut sim, Some(&mut mailbox), tx_en).unwrap();
    assert_eq!(sim.h2c_regs[1], [5 | 2 << 8 | 0xFFFF << 16, 0xFFFF, 0, 0]);
    assert_eq!(sim.reg(UDM1) >> 8 & 0xFF, 0x22);
    // Déclencheur écrit en dernier, une fois par commande.
    assert_eq!(sim.reg(H2CREG_CTRL) & 0xFF, 0);
}

#[test]
fn without_firmware_the_register_is_written() {
    let mut sim = Sim::new();
    sim.regs.insert(CTN_TXEN, 0x1234_00F3);
    let tx_en = sch::stop_sch_tx(&mut sim, None).unwrap();
    assert_eq!(tx_en, 0x00F3);
    assert_eq!(sim.reg(CTN_TXEN), 0x1234_0000);
    sch::resume_sch_tx(&mut sim, None, tx_en).unwrap();
    assert_eq!(sim.reg(CTN_TXEN), 0x1234_00F3);
    assert!(sim.h2c_regs.is_empty());
}

#[test]
fn a_busy_mailbox_is_left_alone() {
    let mut sim = Sim::new();
    sim.regs.insert(H2CREG_CTRL, 1);
    let mut mailbox = Mailbox::new();
    assert_eq!(
        sch::stop_sch_tx(&mut sim, Some(&mut mailbox)),
        Err(Error::Timeout)
    );
    assert!(sim.writes.is_empty());
    // Six lectures espacées d'une milliseconde au plus.
    assert!(sim.waited <= 6_000, "{}", sim.waited);
}

#[test]
fn a_silent_or_wrong_reply_fails() {
    let mut sim = Sim::new();
    sim.fw_reply = None;
    let mut mailbox = Mailbox::new();
    assert_eq!(
        sch::stop_sch_tx(&mut sim, Some(&mut mailbox)),
        Err(Error::Timeout)
    );
    // Une seconde d'attente, bornée.
    assert!(
        (1_000_000..=1_001_000).contains(&sim.waited),
        "{}",
        sim.waited
    );

    let mut sim = Sim::new();
    sim.fw_reply = Some(3);
    let mut mailbox = Mailbox::new();
    assert_eq!(
        sch::stop_sch_tx(&mut sim, Some(&mut mailbox)),
        Err(Error::Corrupt)
    );
}

#[test]
fn a_stopped_cmac_is_refused() {
    let mut sim = Sim::new();
    sim.regs.insert(0xC000, 0);
    let mut mailbox = Mailbox::new();
    assert_eq!(
        sch::stop_sch_tx(&mut sim, Some(&mut mailbox)),
        Err(Error::Corrupt)
    );
    assert!(sim.h2c_regs.is_empty());
}

#[test]
fn a_channel_is_set_with_the_scheduler_stopped() {
    let mut sim = Sim::new();
    sim.regs.insert(CTN_TXEN, 0x0000_00FF);
    let mut mailbox = Mailbox::new();
    let ch = Channel::new(6, Band::Band2G).unwrap();
    sch::set_channel(
        &mut sim,
        Some(&mut mailbox),
        &Gains::new(),
        &Efuse::default(),
        None,
        &ch,
    )
    .unwrap();
    // Arrêt, puis reprise avec la valeur lue.
    assert_eq!(sim.h2c_regs.len(), 2);
    assert_eq!(sim.h2c_regs[0][0] >> 16, 0);
    assert_eq!(sim.h2c_regs[1][0] >> 16, 0xFF);
    // Le canal est bien réglé entre les deux : RF 0x18 porte le canal 6.
    assert_eq!(sim.rf[0x18] & 0xFF, 6);

    // Même si l'arrêt échoue, le canal est réglé et l'erreur rendue.
    let mut sim = Sim::new();
    sim.fw_reply = Some(1);
    let mut mailbox = Mailbox::new();
    assert_eq!(
        sch::set_channel(
            &mut sim,
            Some(&mut mailbox),
            &Gains::new(),
            &Efuse::default(),
            None,
            &ch,
        ),
        Err(Error::Corrupt)
    );
    assert_eq!(sim.rf[0x18] & 0xFF, 6);
    assert_eq!(sim.h2c_regs.len(), 2);
}
