// SPDX-License-Identifier: BSD-3-Clause
//! Jalon J3 : commandes vers le micrologiciel et paquets qu'il rend, tenus
//! pour hostiles ; adresse MAC lue dans les registres.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use quartz_essai::campaign;
use quartz_iwlwifi::csr::{
    CSR_MAC_ADDR0_OTP, CSR_MAC_ADDR0_STRAP, CSR_MAC_ADDR1_OTP, CSR_MAC_ADDR1_STRAP,
};
use quartz_iwlwifi::hcmd::{
    CMD_QUEUE, Command, INIT_EXTENDED_CFG_CMD, MAX_TBS, NVM_ACCESS_COMPLETE, NVM_GET_INFO, Packet,
    PacketError, REGULATORY_AND_NVM_GROUP, SYSTEM_GROUP, header, sequence, tfd,
};
use quartz_iwlwifi::nvm::mac_address;
use quartz_iwlwifi::{Error, Host};

#[test]
fn the_wide_header_is_laid_out_like_linux() {
    // `iwl_cmd_header_wide` : cmd, groupe, séquence, longueur, réservé,
    // version.
    let command = Command {
        group: SYSTEM_GROUP,
        id: INIT_EXTENDED_CFG_CMD,
        version: 0,
    };
    let seq = sequence(CMD_QUEUE, 5);
    assert_eq!(
        header(command, seq, 12),
        [0x03, 0x02, 0x05, 0x00, 12, 0, 0, 0]
    );
    // File 0, indice 255 ; la file est sur 5 bits, l'indice sur 8.
    assert_eq!(sequence(0, 255), 0x00FF);
    assert_eq!(sequence(31, 0), 0x1F00);
    assert_eq!(sequence(32, 0), 0x0000);
    assert_eq!(
        (REGULATORY_AND_NVM_GROUP, NVM_ACCESS_COMPLETE, NVM_GET_INFO),
        (0x0C, 0x00, 0x02)
    );
}

#[test]
fn a_tfd_holds_its_buffers_like_iwl_tfh_tfd() {
    let made = tfd(&[(0x1_2345_6000, 64), (0xABCD_E000, 300)]).unwrap();
    assert_eq!(made.len(), 256);
    assert_eq!(&made[0..2], &2u16.to_le_bytes());
    assert_eq!(&made[2..4], &64u16.to_le_bytes());
    assert_eq!(&made[4..12], &0x1_2345_6000u64.to_le_bytes());
    assert_eq!(&made[12..14], &300u16.to_le_bytes());
    assert_eq!(&made[14..22], &0xABCD_E000u64.to_le_bytes());
    assert!(made[22..].iter().all(|byte| *byte == 0));
}

#[test]
fn a_tfd_refuses_no_buffer_too_many_or_an_empty_one() {
    assert_eq!(tfd(&[]), None);
    let many = [(0x1000_u64, 4_u16); MAX_TBS + 1];
    assert_eq!(tfd(&many), None);
    assert!(tfd(&many[..MAX_TBS]).is_some());
    assert_eq!(tfd(&[(0x1000, 0)]), None);
}

fn packet(len_n_flags: u32, cmd: u8, group: u8, seq: u16, payload: &[u8]) -> Vec<u8> {
    let mut bytes = len_n_flags.to_le_bytes().to_vec();
    bytes.extend_from_slice(&[cmd, group]);
    bytes.extend_from_slice(&seq.to_le_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

#[test]
fn a_packet_is_read_within_its_length_and_its_buffer() {
    // La longueur compte l'en-tête de 4 octets et la charge, pas le mot
    // de longueur.
    let bytes = packet(
        4 + 6,
        0x02,
        0x0C,
        sequence(CMD_QUEUE, 3),
        &[1, 2, 3, 4, 5, 6, 0xEE],
    );
    let read = Packet::parse(&bytes).unwrap();
    assert_eq!((read.cmd, read.group), (0x02, 0x0C));
    assert_eq!(read.queue(), CMD_QUEUE);
    assert_eq!(read.index(), 3);
    assert!(!read.unsolicited());
    assert_eq!(read.payload, &[1, 2, 3, 4, 5, 6]);
}

#[test]
fn a_lying_short_or_invalid_packet_is_refused() {
    let seq = sequence(CMD_QUEUE, 0);
    // Plus long que le tampon.
    let bytes = packet(4 + 7, 1, 0, seq, &[0; 6]);
    assert_eq!(Packet::parse(&bytes).err(), Some(PacketError::Length));
    // Plus court que son en-tête.
    for len in 0..4 {
        let bytes = packet(len, 1, 0, seq, &[]);
        assert_eq!(
            Packet::parse(&bytes).err(),
            Some(PacketError::Length),
            "{len}"
        );
    }
    // Tampon plus court que le mot de longueur et l'en-tête.
    for cut in 0..8 {
        let bytes = packet(4, 1, 0, seq, &[]);
        assert_eq!(
            Packet::parse(&bytes[..cut]).err(),
            Some(PacketError::Length),
            "{cut}"
        );
    }
    // Le motif « rien ici » de Linux (`FH_RSCSR_FRAME_INVALID`).
    let bytes = packet(0x5555_0000, 1, 0, seq, &[]);
    assert_eq!(Packet::parse(&bytes).err(), Some(PacketError::Invalid));
    // Les bits hauts de len_n_flags ne comptent pas dans la longueur.
    let bytes = packet(0x8000_0000 | 4, 1, 0, seq, &[]);
    assert!(Packet::parse(&bytes).unwrap().payload.is_empty());
}

#[test]
fn a_notification_is_told_apart_from_an_answer() {
    let bytes = packet(4, 0x04, 0, 0x8000, &[]);
    assert!(Packet::parse(&bytes).unwrap().unsolicited());
}

#[test]
fn fuzz_packets_never_panic_nor_read_outside() {
    campaign("iwl-paquet", |rng| {
        let mut bytes = vec![0u8; rng.index(64)];
        rng.fill(&mut bytes);
        if let Ok(read) = Packet::parse(&bytes) {
            let end = read.payload.as_ptr_range().end as usize;
            assert!(end <= bytes.as_ptr() as usize + bytes.len());
            assert!(read.payload.len() + 8 <= bytes.len());
        }
    });
}

/// Des registres fixes, sans attente.
struct Registers(Vec<(u32, u32)>);

impl Host for Registers {
    fn read32(&mut self, offset: u32) -> u32 {
        self.0
            .iter()
            .find(|(at, _)| *at == offset)
            .map_or(0, |(_, value)| *value)
    }
    fn write32(&mut self, _: u32, _: u32) {}
    fn pause(&mut self, microseconds: u32) -> Result<u32, Error> {
        Ok(microseconds)
    }
}

#[test]
fn the_mac_address_is_read_from_the_strap_then_the_otp_like_linux() {
    assert_eq!(
        (
            CSR_MAC_ADDR0_OTP,
            CSR_MAC_ADDR1_OTP,
            CSR_MAC_ADDR0_STRAP,
            CSR_MAC_ADDR1_STRAP
        ),
        (0x380, 0x384, 0x388, 0x38C)
    );
    // `iwl_flip_hw_address` : octets 3, 2, 1, 0 du premier mot, 1, 0 du
    // second.
    let strap = Registers(vec![
        (CSR_MAC_ADDR0_STRAP, 0x0012_3456),
        (CSR_MAC_ADDR1_STRAP, 0x0000_789A),
        (CSR_MAC_ADDR0_OTP, 0x00AA_BBCC),
        (CSR_MAC_ADDR1_OTP, 0x0000_DDEE),
    ]);
    assert_eq!(
        mac_address(&mut { strap }).map(|mac| mac.octets_for_mac_config()),
        Ok([0x00, 0x12, 0x34, 0x56, 0x78, 0x9A])
    );
    // Rien de fusé par le fabricant : l'OTP.
    let mut otp = Registers(vec![
        (CSR_MAC_ADDR0_OTP, 0x00AA_BBCC),
        (CSR_MAC_ADDR1_OTP, 0x0000_DDEE),
    ]);
    assert_eq!(
        mac_address(&mut otp).map(|mac| mac.octets_for_mac_config()),
        Ok([0x00, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE])
    );
    // Une adresse de groupe au fusible ne compte pas non plus.
    let mut multicast = Registers(vec![
        (CSR_MAC_ADDR0_STRAP, 0x0100_0000),
        (CSR_MAC_ADDR0_OTP, 0x00AA_BBCC),
        (CSR_MAC_ADDR1_OTP, 0x0000_DDEE),
    ]);
    assert_eq!(
        mac_address(&mut multicast).map(|mac| mac.octets_for_mac_config()),
        Ok([0x00, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE])
    );
}

#[test]
fn no_valid_mac_address_is_refused() {
    assert_eq!(
        mac_address(&mut Registers(vec![])).err(),
        Some(Error::Firmware)
    );
    let mut multicast = Registers(vec![(CSR_MAC_ADDR0_OTP, 0x0100_0000)]);
    assert_eq!(mac_address(&mut multicast).err(), Some(Error::Firmware));
    // Tout à un : plus de carte.
    let mut gone = Registers(
        [
            CSR_MAC_ADDR0_STRAP,
            CSR_MAC_ADDR1_STRAP,
            CSR_MAC_ADDR0_OTP,
            CSR_MAC_ADDR1_OTP,
        ]
        .map(|at| (at, u32::MAX))
        .to_vec(),
    );
    assert_eq!(mac_address(&mut gone).err(), Some(Error::Absent));
}
