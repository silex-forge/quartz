// SPDX-License-Identifier: BSD-3-Clause
//! L'émission par l'hôte, contre la puce simulée : descripteurs WD des
//! trames de gestion (CH8) et de données (ACH0), poussée de l'index
//! d'écriture, rapports de libération lus sur RPQ.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod sim;

use quartz_rtw89::channel::Band;
use quartz_rtw89::pci::{self, Queue, Receiver};
use quartz_rtw89::tx::{self, Cipher, Kind, Released, Security, Transmitter};
use quartz_rtw89::{Dma, Error};
use sim::{ACH0_IDX, CH8_IDX, DMA_ADDRESS, Sim, rpp_buffer};

const AP: [u8; 6] = [0x02, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE];
const STA: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];

fn ready() -> Sim {
    let mut sim = Sim::new();
    pci::pre_init(&mut sim).unwrap();
    sim
}

/// Une demande d'authentification de 30 octets, numéro de séquence `seq`.
fn auth(addr1: [u8; 6], seq: u16) -> Vec<u8> {
    let mut frame = vec![0xB0, 0, 0, 0];
    frame.extend_from_slice(&addr1);
    frame.extend_from_slice(&STA);
    frame.extend_from_slice(&AP);
    frame.extend_from_slice(&(seq << 4).to_le_bytes());
    frame.extend_from_slice(&[0, 0, 1, 0, 0, 0]);
    frame
}

/// Une trame de données vers le point d'accès, QoS ou non, protégée ou
/// non, portant `ethertype` derrière LLC/SNAP.
fn data(qos: Option<u8>, protected: bool, ethertype: u16, seq: u16) -> Vec<u8> {
    let fc = if qos.is_some() { 0x88u8 } else { 0x08 };
    let flags = 0x01 | if protected { 0x40 } else { 0 };
    let mut frame = vec![fc, flags, 0, 0];
    frame.extend_from_slice(&AP);
    frame.extend_from_slice(&STA);
    frame.extend_from_slice(&[0xFF; 6]);
    frame.extend_from_slice(&(seq << 4).to_le_bytes());
    if let Some(tid) = qos {
        frame.extend_from_slice(&[tid, 0]);
    }
    if protected {
        frame.extend_from_slice(&[1, 0, 0, 0x20, 0, 0, 0, 0]);
    }
    frame.extend_from_slice(&[0xAA, 0xAA, 3, 0, 0, 0]);
    frame.extend_from_slice(&ethertype.to_be_bytes());
    frame.extend_from_slice(&[0x5A; 40]);
    frame
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

// 512 pages de 4 Kio au plus pour toute la mémoire DMA.
const _: () = assert!(pci::DMA_BYTES <= 512 * 4096);
const _: () = assert!(tx::DMA_BYTES < pci::DMA_BYTES);

#[test]
fn the_tx_buffers_fit_in_the_dma_memory() {
    let mut sim = ready();
    let mut transmitter = Transmitter::new(Band::Band2G, 0);
    for seq in 0..u16::from(tx::DATA_SLOTS) {
        transmitter
            .send(
                &mut sim,
                &data(None, false, 0x0800, seq),
                Kind::Data { tid: 0 },
                None,
            )
            .unwrap();
    }
    for seq in 0..u16::from(tx::MGMT_SLOTS) {
        transmitter
            .send(&mut sim, &auth(AP, seq), Kind::Mgmt, None)
            .unwrap();
    }
    let end = DMA_ADDRESS + pci::DMA_BYTES as u64;
    for frame in &sim.tx {
        let at = u64::from(word(&frame.addr, 4));
        assert!(at >= DMA_ADDRESS && at + frame.frame.len() as u64 <= end);
    }
    // Les tampons d'émission ne recouvrent pas ceux de réception.
    let lowest = sim
        .tx
        .iter()
        .map(|f| u64::from(word(&f.addr, 4)))
        .min()
        .unwrap();
    assert!(lowest >= DMA_ADDRESS + (pci::DMA_BYTES - tx::DMA_BYTES) as u64);
}

#[test]
fn a_management_frame_goes_on_ch8_at_cck_1m_on_2_4_ghz() {
    let mut sim = ready();
    let mut transmitter = Transmitter::new(Band::Band2G, 0);
    let frame = auth(AP, 0x123);
    transmitter
        .send(&mut sim, &frame, Kind::Mgmt, None)
        .unwrap();

    assert_eq!(sim.writes_to(CH8_IDX), [1]);
    assert!(sim.writes_to(ACH0_IDX).is_empty());
    let sent = &sim.tx[0];
    assert_eq!(sent.channel, 8);
    assert_eq!(sent.frame, frame);
    assert_eq!(sent.bd_len, 64);
    // Corps : WD_INFO_EN, CHANNEL_DMA 8, WD_PAGE, HW_SSN_SEL 1,
    // HW_SSN_MODE 1 ; QSEL B0_MGMT (0x12), macid 0, taille ; SW_SEQ.
    assert_eq!(sent.word(0), 1 << 22 | 8 << 16 | 1 << 7 | 1 << 2 | 1);
    assert_eq!(sent.word(1), 0);
    assert_eq!(sent.word(2), 0x12 << 17 | frame.len() as u32);
    assert_eq!(sent.word(3), 0x123);
    assert_eq!(sent.word(4), 0);
    assert_eq!(sent.word(5), 0);
    // Informations : USE_RATE, débit CCK 1M (0), DISDATAFB.
    assert_eq!(sent.word(6), 1 << 30 | 1 << 10);
    assert_eq!(sent.word(7), 0);
    assert_eq!(sent.word(8), 0);
    assert_eq!(sent.word(9), 0);
    // RTS_EN (unicast) et HW_RTS_EN.
    assert_eq!(sent.word(10), 1 << 31 | 1 << 27);
    assert_eq!(sent.word(11), 0);
    // Tampon 0, marqué valide ; une seule adresse, MSDU_LS.
    assert_eq!(sent.wp, [0, 0x80, 0, 0, 0, 0, 0, 0]);
    assert_eq!(u16::from_le_bytes([sent.addr[0], sent.addr[1]]), 30);
    assert_eq!(u16::from_le_bytes([sent.addr[2], sent.addr[3]]), 0x8001);
}

#[test]
fn a_management_frame_uses_ofdm_6m_on_5_ghz_and_no_rts_when_broadcast() {
    let mut sim = ready();
    let mut transmitter = Transmitter::new(Band::Band5G, 0);
    transmitter
        .send(&mut sim, &auth([0xFF; 6], 0), Kind::Mgmt, None)
        .unwrap();
    let sent = &sim.tx[0];
    assert_eq!(sent.word(6), 1 << 30 | 4 << 16 | 1 << 10);
    assert_eq!(sent.word(10), 1 << 31);
}

#[test]
fn the_band_can_change_after_a_channel_switch() {
    let mut sim = ready();
    let mut transmitter = Transmitter::new(Band::Band5G, 0);
    transmitter.set_band(Band::Band2G);
    transmitter
        .send(&mut sim, &auth(AP, 0), Kind::Mgmt, None)
        .unwrap();
    assert_eq!(sim.tx[0].word(6), 1 << 30 | 1 << 10);
}

#[test]
fn a_data_frame_goes_on_ach0_with_its_header_length_and_key() {
    let mut sim = ready();
    let mut transmitter = Transmitter::new(Band::Band5G, 0);
    let frame = data(Some(0), true, 0x0800, 7);
    let key = Security {
        cam_idx: 3,
        cipher: Cipher::Ccmp128,
    };
    transmitter
        .send(&mut sim, &frame, Kind::Data { tid: 0 }, Some(key))
        .unwrap();

    assert_eq!(sim.writes_to(ACH0_IDX), [1]);
    let sent = &sim.tx[0];
    assert_eq!(sent.channel, 0);
    assert_eq!(sent.frame, frame);
    // En-tête QoS de 26 octets : HDR_LLC_LEN 13 ; pas de numéro matériel.
    assert_eq!(sent.word(0), 1 << 22 | 13 << 11 | 1 << 7);
    // QSEL BE_0 (0), TID_INDICATE 0.
    assert_eq!(sent.word(2), frame.len() as u32);
    assert_eq!(sent.word(3), 7);
    // Débit choisi par le micrologiciel ; repli au plus bas : OFDM 6M.
    assert_eq!(sent.word(6), 0);
    assert_eq!(sent.word(7), 4 << 16);
    // SEC_TYPE CCMP128 (6), SEC_HW_ENC, SEC_CAM_IDX 3.
    assert_eq!(sent.word(8), 6 << 9 | 1 << 8 | 3);
    assert_eq!(sent.word(10), 1 << 31 | 1 << 27);
}

#[test]
fn tid_3_is_indicated_and_eapol_breaks_aggregation() {
    let mut sim = ready();
    let mut transmitter = Transmitter::new(Band::Band2G, 5);
    let frame = data(Some(3), false, 0x888E, 1);
    transmitter
        .send(&mut sim, &frame, Kind::Data { tid: 3 }, None)
        .unwrap();
    let sent = &sim.tx[0];
    assert_eq!(sent.word(2), 5 << 24 | 1 << 23 | frame.len() as u32);
    // BK pour EAPOL (rtw89_core_tx_update_ampdu_info).
    assert_eq!(sent.word(3), 1 << 13 | 1);
    assert_eq!(sent.word(7), 0);
    assert_eq!(sent.word(8), 0);

    // Sans QoS : en-tête de 24 octets.
    let plain = data(None, false, 0x0800, 2);
    transmitter
        .send(&mut sim, &plain, Kind::Data { tid: 0 }, None)
        .unwrap();
    assert_eq!(sim.tx[1].word(0), 1 << 22 | 12 << 11 | 1 << 7);
    assert_eq!(sim.tx[1].word(3), 2);
}

#[test]
fn what_cannot_be_sent_is_refused_without_touching_the_card() {
    let mut sim = ready();
    let mut transmitter = Transmitter::new(Band::Band2G, 0);
    let before = sim.writes.len();
    let frame = data(Some(5), false, 0x0800, 0);
    // Seul ACH0 a des tampons : BK, VI et VO ne passent pas.
    for tid in [1, 2, 4, 5, 6, 7, 8] {
        assert_eq!(
            transmitter.send(&mut sim, &frame, Kind::Data { tid }, None),
            Err(Error::Unsupported)
        );
    }
    // La puce ne chiffre pas les trames de gestion (hw_mgmt_tx_encrypt).
    let key = Security {
        cam_idx: 0,
        cipher: Cipher::Ccmp128,
    };
    assert_eq!(
        transmitter.send(&mut sim, &auth(AP, 0), Kind::Mgmt, Some(key)),
        Err(Error::Unsupported)
    );
    assert_eq!(
        transmitter.send(&mut sim, &[0; 10], Kind::Mgmt, None),
        Err(Error::Corrupt)
    );
    let huge = vec![0u8; tx::FRAME_MAX + 1];
    assert_eq!(
        transmitter.send(&mut sim, &huge, Kind::Mgmt, None),
        Err(Error::Unsupported)
    );
    assert_eq!(sim.writes.len(), before);
    assert!(sim.tx.is_empty());
}

#[test]
fn buffers_come_back_through_the_release_reports() {
    let mut sim = ready();
    let mut transmitter = Transmitter::new(Band::Band2G, 0);
    let mut receiver = Receiver::new();
    let mut buffer = Box::new([0u8; pci::RX_BUFFER_BYTES]);
    for seq in 0..u16::from(tx::DATA_SLOTS) {
        transmitter
            .send(
                &mut sim,
                &data(None, false, 0x0800, seq),
                Kind::Data { tid: 0 },
                None,
            )
            .unwrap();
    }
    let seqs: Vec<u16> = sim.tx.iter().map(sim::TxFrame::seq).collect();
    assert_eq!(seqs, (0..u16::from(tx::DATA_SLOTS)).collect::<Vec<_>>());
    // Plus de tampon : rien n'est écrit.
    let before = sim.writes.len();
    assert_eq!(
        transmitter.send(
            &mut sim,
            &data(None, false, 0x0800, 99),
            Kind::Data { tid: 0 },
            None
        ),
        Err(Error::Timeout)
    );
    assert_eq!(sim.writes.len(), before);
    assert_eq!(transmitter.in_flight(), (tx::DATA_SLOTS, 0));
    // La gestion a ses propres tampons.
    transmitter
        .send(&mut sim, &auth(AP, 0), Kind::Mgmt, None)
        .unwrap();

    // Rapports : 3 et 4 acquittés, 5 au bout des essais ; un rapport
    // d'une file sans tampon (CH9 : B0_HI) et un numéro hors de l'anneau
    // sont ignorés.
    sim.deliver_rpq(rpp_buffer(&[
        (3, 0, 0),
        (4, 0, 0),
        (5, 0, 1),
        (0, 0x11, 0),
        (600, 0, 0),
    ]));
    assert!(receiver.take(&mut sim, Queue::Rpq, &mut buffer).unwrap());
    assert_eq!(
        transmitter.reclaim(&buffer[..]),
        Ok(Released {
            acked: 2,
            failed: 1
        })
    );
    assert_eq!(transmitter.in_flight(), (tx::DATA_SLOTS - 3, 1));
    // Le rapport de la trame de gestion la libère aussi.
    sim.deliver_rpq(rpp_buffer(&[(0, 0x12, 3)]));
    assert!(receiver.take(&mut sim, Queue::Rpq, &mut buffer).unwrap());
    assert_eq!(
        transmitter.reclaim(&buffer[..]),
        Ok(Released {
            acked: 0,
            failed: 1
        })
    );
    assert_eq!(transmitter.in_flight(), (tx::DATA_SLOTS - 3, 0));

    // Le premier tampon libre resert ; l'index d'écriture continue.
    transmitter
        .send(
            &mut sim,
            &data(None, false, 0x0800, 100),
            Kind::Data { tid: 0 },
            None,
        )
        .unwrap();
    assert_eq!(sim.tx.last().unwrap().seq(), 3);
    assert_eq!(
        sim.writes_to(ACH0_IDX).last(),
        Some(&u32::from(tx::DATA_SLOTS + 1))
    );
}

#[test]
fn a_report_twice_does_not_free_a_buffer_twice() {
    let mut sim = ready();
    let mut transmitter = Transmitter::new(Band::Band2G, 0);
    transmitter
        .send(&mut sim, &auth(AP, 0), Kind::Mgmt, None)
        .unwrap();
    let report = rpp_buffer(&[(0, 0x12, 0)]);
    let mut buffer = vec![0u8; pci::RX_BUFFER_BYTES];
    buffer[..report.len()].copy_from_slice(&report);
    assert_eq!(
        transmitter.reclaim(&buffer),
        Ok(Released {
            acked: 1,
            failed: 0
        })
    );
    assert_eq!(
        transmitter.reclaim(&buffer),
        Ok(Released {
            acked: 0,
            failed: 0
        })
    );
}

#[test]
fn a_report_the_card_garbled_is_refused() {
    let mut transmitter = Transmitter::new(Band::Band2G, 0);
    // Sans FS/LS.
    let mut report = rpp_buffer(&[(0, 0x12, 0)]);
    report[1] = 0;
    assert_eq!(transmitter.reclaim(&report), Err(Error::Corrupt));
    // Longueur au-delà du tampon.
    let mut report = rpp_buffer(&[(0, 0x12, 0)]);
    report[0] = 0xFF;
    report[1] = 0xFF;
    assert_eq!(transmitter.reclaim(&report), Err(Error::Corrupt));
    assert_eq!(transmitter.reclaim(&[]), Err(Error::Corrupt));
}

#[test]
fn the_card_sees_frames_through_the_release_loop() {
    // La puce rend un rapport par trame : on émet plus que les tampons
    // en reprenant les rapports au fil de l'eau.
    let mut sim = ready();
    sim.release = Some(0);
    let mut transmitter = Transmitter::new(Band::Band2G, 0);
    let mut receiver = Receiver::new();
    let mut buffer = Box::new([0u8; pci::RX_BUFFER_BYTES]);
    let mut acked = 0;
    for seq in 0..40 {
        transmitter
            .send(&mut sim, &auth(AP, seq), Kind::Mgmt, None)
            .unwrap();
        while receiver.take(&mut sim, Queue::Rpq, &mut buffer).unwrap() {
            acked += transmitter.reclaim(&buffer[..]).unwrap().acked;
        }
    }
    assert_eq!(acked, 40);
    assert_eq!(sim.tx.len(), 40);
    assert_eq!(sim.dma(DMA_ADDRESS, 1).len(), 1);
    assert!(sim.size() >= pci::DMA_BYTES);
}
