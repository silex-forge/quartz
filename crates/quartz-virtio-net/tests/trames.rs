//! virtio-net : configuration, files de réception et d'émission face à un
//! périphérique simulé, honnête puis hostile.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_banc::norme::{constant, size};
use quartz_banc::virtio::{Device, Memory};
use quartz_essai::campaign;
use quartz_virtio::features::{Features, VERSION_1};
use quartz_virtio::{Layout, Queue};
use quartz_virtio_net::{
    CONFIG_BYTES, Config, ConfigError, Error, FEATURE_MAC, FEATURE_STATUS, HEADER_BYTES, MAX_FRAME,
    MIN_FRAME, Receiver, SLOT_BYTES, Transmitter, WANTED,
};

const AREA: u64 = 0x0040_0000;

fn area<const N: usize>() -> Memory {
    Memory {
        bytes: vec![0xEE; (N as u32 * SLOT_BYTES) as usize],
        failing: false,
        stores: 0,
    }
}

fn frame(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(7) ^ seed).collect()
}

// --- Norme ----------------------------------------------------------------

#[test]
fn constants_match_the_published_headers() {
    assert_eq!(
        u64::from(HEADER_BYTES),
        size("virtio_net_hdr_mrg_rxbuf") as u64
    );
    assert_eq!(FEATURE_MAC, 1 << constant("VIRTIO_NET_F_MAC"));
    assert_eq!(FEATURE_STATUS, 1 << constant("VIRTIO_NET_F_STATUS"));
    assert_eq!(constant("VIRTIO_NET_S_LINK_UP"), 1);
    assert_eq!(WANTED.bits(), FEATURE_MAC | FEATURE_STATUS);
    const { assert!(SLOT_BYTES >= HEADER_BYTES + MAX_FRAME) };
}

// --- Configuration ----------------------------------------------------------

fn config_bytes(mac: [u8; 6], status: u16) -> [u8; CONFIG_BYTES] {
    let mut bytes = [0; CONFIG_BYTES];
    bytes[..6].copy_from_slice(&mac);
    bytes[6..8].copy_from_slice(&status.to_le_bytes());
    bytes
}

#[test]
fn the_configuration_gives_the_address_and_the_link() {
    let mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
    let both = Features::from_bits(VERSION_1 | FEATURE_MAC | FEATURE_STATUS);
    let up = Config::parse(&config_bytes(mac, 1), both).unwrap();
    assert_eq!(up.mac(), mac);
    assert!(up.link_up());
    assert!(
        !Config::parse(&config_bytes(mac, 0), both)
            .unwrap()
            .link_up()
    );
    // Sans l'état négocié, le lien est tenu pour établi.
    let mac_only = Features::from_bits(VERSION_1 | FEATURE_MAC);
    assert!(
        Config::parse(&config_bytes(mac, 0), mac_only)
            .unwrap()
            .link_up()
    );
}

#[test]
fn debug_of_the_configuration_shows_half_the_address() {
    let mac = [0x02, 0x11, 0x22, 0x93, 0xA4, 0xB5];
    let both = Features::from_bits(VERSION_1 | FEATURE_MAC | FEATURE_STATUS);
    let config = Config::parse(&config_bytes(mac, 1), both).unwrap();
    let text = format!("{config:?} {config:#?}");
    assert!(text.contains("02:11:22:xx:xx:xx"), "{text}");
    assert!(!quartz_essai::leaks(text.as_bytes(), &mac[3..]), "{text}");
}

#[test]
fn an_address_is_required_and_must_be_individual() {
    let mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
    let none = Features::from_bits(VERSION_1 | FEATURE_STATUS);
    assert_eq!(
        Config::parse(&config_bytes(mac, 1), none),
        Err(ConfigError::NoAddress)
    );
    let with = Features::from_bits(VERSION_1 | FEATURE_MAC);
    for bad in [[0xFF; 6], [0; 6], [0x01, 0, 0x5E, 0, 0, 1]] {
        assert_eq!(
            Config::parse(&config_bytes(bad, 1), with),
            Err(ConfigError::BadAddress)
        );
    }
}

// --- Réception ----------------------------------------------------------------

struct Rx {
    receiver: Receiver<8>,
    ring: Memory,
    area: Memory,
    device: Device,
    offered: Vec<(u16, u64, u32)>,
}

impl Rx {
    fn new() -> Self {
        let layout = Layout::new(8).unwrap();
        let mut ring = Memory::new(&layout);
        let mut queue = Queue::<8>::new(8, false).unwrap();
        queue.initialize(&mut ring).unwrap();
        let mut rx = Self {
            receiver: Receiver::new(queue, AREA),
            ring,
            area: area::<8>(),
            device: Device::new(&layout),
            offered: Vec::new(),
        };
        rx.receiver.fill(&mut rx.ring).unwrap();
        rx.collect();
        rx
    }

    fn collect(&mut self) {
        while let Some(taken) = self.device.take(&self.ring) {
            assert_eq!(taken.buffers.len(), 1);
            let buffer = taken.buffers[0];
            assert!(buffer.writable);
            assert_eq!(buffer.len, SLOT_BYTES);
            assert!(buffer.address >= AREA);
            assert_eq!((buffer.address - AREA) % u64::from(SLOT_BYTES), 0);
            assert!(buffer.address - AREA < 8 * u64::from(SLOT_BYTES));
            self.offered.push((taken.head, buffer.address, buffer.len));
        }
    }

    /// Le périphérique écrit `bytes` (en-tête compris) dans le premier
    /// tampon offert et le rend en annonçant `written` octets.
    fn deliver(&mut self, bytes: &[u8], written: u32) {
        let (head, address, _) = self.offered.remove(0);
        self.area.put((address - AREA) as u32, bytes);
        self.device.complete(&mut self.ring, head, written);
    }

    fn deliver_frame(&mut self, frame: &[u8]) {
        let mut bytes = vec![0; HEADER_BYTES as usize];
        bytes[10] = 1; // num_buffers
        bytes.extend_from_slice(frame);
        let written = bytes.len() as u32;
        self.deliver(&bytes, written);
    }

    fn next(&mut self) -> Result<Option<Vec<u8>>, Error> {
        let mut out = [0; MAX_FRAME as usize];
        self.receiver
            .next(&mut self.ring, &self.area, &mut out)
            .map(|got| got.map(|len| out[..len].to_vec()))
    }
}

#[test]
fn received_frames_come_out_in_order_and_buffers_go_back() {
    let mut rx = Rx::new();
    assert_eq!(rx.offered.len(), 8);
    assert_eq!(rx.next(), Ok(None));
    for round in 0..40_u8 {
        let a = frame(60 + usize::from(round), round);
        let b = frame(MAX_FRAME as usize, round ^ 0x55);
        rx.deliver_frame(&a);
        rx.deliver_frame(&b);
        assert_eq!(rx.next(), Ok(Some(a)));
        assert_eq!(rx.next(), Ok(Some(b)));
        assert_eq!(rx.next(), Ok(None));
        rx.collect();
        assert_eq!(rx.offered.len(), 8, "chaque tampon est rendu");
    }
    assert_eq!(rx.receiver.dropped(), 0);
}

#[test]
fn runt_frames_are_dropped_without_breaking_the_queue() {
    let mut rx = Rx::new();
    rx.deliver_frame(&frame(MIN_FRAME as usize - 1, 1));
    let good = frame(64, 2);
    rx.deliver_frame(&good);
    assert_eq!(rx.next(), Ok(Some(good)));
    assert_eq!(rx.receiver.dropped(), 1);
    rx.collect();
    assert_eq!(rx.offered.len(), 8);
}

#[test]
fn an_impossible_length_breaks_the_queue() {
    for written in [0, HEADER_BYTES - 1, SLOT_BYTES + 1, u32::MAX] {
        let mut rx = Rx::new();
        rx.deliver(&[0; 4], written);
        // Au-delà de la case, la file elle-même refuse.
        assert!(
            matches!(rx.next(), Err(Error::Device | Error::Queue(_))),
            "{written}"
        );
        assert!(rx.receiver.is_broken());
        assert_eq!(rx.next(), Err(Error::Broken));
    }
}

#[test]
fn a_frame_longer_than_the_output_is_refused() {
    let mut rx = Rx::new();
    rx.deliver_frame(&frame(100, 3));
    let mut small = [0; 50];
    assert_eq!(
        rx.receiver.next(&mut rx.ring, &rx.area, &mut small),
        Err(Error::Output)
    );
    // La trame est perdue, pas la file.
    assert!(!rx.receiver.is_broken());
    rx.collect();
    assert_eq!(rx.offered.len(), 8);
}

#[test]
fn fuzz_receiver_survives_a_hostile_device() {
    campaign("net-reception", |rng| {
        let mut rx = Rx::new();
        let mut scribbled = false;
        for _ in 0..rng.below(64) {
            if rx.offered.is_empty() || rx.receiver.is_broken() {
                break;
            }
            match rng.below(4) {
                0 => {
                    let len = rng.index(SLOT_BYTES as usize);
                    let mut bytes = vec![0; len];
                    rng.fill(&mut bytes);
                    rx.deliver(&bytes, rng.next_u32() % (SLOT_BYTES + 64));
                }
                1 => {
                    rx.device.scribble_descriptors(&mut rx.ring, || rng.byte());
                    scribbled = true;
                }
                2 => {
                    let used = rng.next_u16();
                    rx.device.set_used_index(&mut rx.ring, used);
                }
                _ => {
                    let len = MIN_FRAME as usize + rng.index(1000);
                    rx.deliver_frame(&frame(len, rng.byte()));
                }
            }
            if let Ok(Some(got)) = rx.next() {
                assert!(got.len() >= MIN_FRAME as usize && got.len() <= MAX_FRAME as usize);
            }
            // Un anneau griffonné n'est plus lisible par le banc honnête.
            if !scribbled {
                rx.collect();
            }
        }
    });
}

// --- Émission -----------------------------------------------------------------

struct Tx {
    transmitter: Transmitter<4>,
    ring: Memory,
    area: Memory,
    device: Device,
}

impl Tx {
    fn new() -> Self {
        let layout = Layout::new(4).unwrap();
        let mut ring = Memory::new(&layout);
        let mut queue = Queue::<4>::new(4, false).unwrap();
        queue.initialize(&mut ring).unwrap();
        Self {
            transmitter: Transmitter::new(queue, AREA),
            ring,
            area: area::<4>(),
            device: Device::new(&layout),
        }
    }

    fn send(&mut self, frame: &[u8]) -> Result<bool, Error> {
        self.transmitter.send(&mut self.ring, &mut self.area, frame)
    }

    /// Le périphérique prend une trame : en-tête nul, puis la trame.
    fn take(&mut self) -> Option<(u16, Vec<u8>)> {
        let taken = self.device.take(&self.ring)?;
        assert_eq!(taken.buffers.len(), 1);
        let buffer = taken.buffers[0];
        assert!(!buffer.writable);
        let start = (buffer.address - AREA) as usize;
        let bytes = &self.area.bytes[start..start + buffer.len as usize];
        assert_eq!(&bytes[..HEADER_BYTES as usize], &[0; HEADER_BYTES as usize]);
        Some((taken.head, bytes[HEADER_BYTES as usize..].to_vec()))
    }
}

#[test]
fn sent_frames_reach_the_device_with_a_blank_header() {
    let mut tx = Tx::new();
    for round in 0..20_u8 {
        let a = frame(MIN_FRAME as usize + usize::from(round), round);
        assert_eq!(tx.send(&a), Ok(true));
        let (head, got) = tx.take().unwrap();
        assert_eq!(got, a);
        tx.device.complete(&mut tx.ring, head, 0);
    }
}

#[test]
fn a_full_queue_says_so_and_recovers_once_the_device_is_done() {
    let mut tx = Tx::new();
    for i in 0..4 {
        assert_eq!(tx.send(&frame(64, i)), Ok(true));
    }
    assert_eq!(tx.send(&frame(64, 9)), Ok(false));
    let mut heads = Vec::new();
    while let Some((head, got)) = tx.take() {
        assert_eq!(got.len(), 64);
        heads.push(head);
    }
    assert_eq!(heads.len(), 4);
    tx.device.complete(&mut tx.ring, heads[2], 0);
    let next = frame(80, 10);
    assert_eq!(tx.send(&next), Ok(true));
    assert_eq!(tx.take().unwrap().1, next);
}

#[test]
fn frames_of_impossible_size_are_refused_without_breaking() {
    let mut tx = Tx::new();
    assert_eq!(
        tx.send(&frame(MIN_FRAME as usize - 1, 0)),
        Err(Error::Frame)
    );
    assert_eq!(
        tx.send(&frame(MAX_FRAME as usize + 1, 0)),
        Err(Error::Frame)
    );
    assert!(!tx.transmitter.is_broken());
    assert_eq!(tx.send(&frame(MAX_FRAME as usize, 0)), Ok(true));
}

#[test]
fn notification_follows_the_queue() {
    let mut tx = Tx::new();
    tx.send(&frame(64, 0)).unwrap();
    assert_eq!(tx.transmitter.needs_notification(&mut tx.ring), Ok(true));
}

#[test]
fn fuzz_transmitter_survives_a_hostile_device() {
    campaign("net-emission", |rng| {
        let mut tx = Tx::new();
        let mut scribbled = false;
        for _ in 0..rng.below(64) {
            match rng.below(4) {
                0 => {
                    let head = rng.next_u16() % 8;
                    let written = rng.next_u32();
                    tx.device.complete(&mut tx.ring, head, written);
                }
                1 => {
                    tx.device.scribble_descriptors(&mut tx.ring, || rng.byte());
                    scribbled = true;
                }
                2 if !scribbled => {
                    if let Some((head, _)) = tx.take() {
                        tx.device.complete(&mut tx.ring, head, 0);
                    }
                }
                2 => {}
                _ => {
                    let len = rng.index(MAX_FRAME as usize + 10);
                    let _ = tx.send(&frame(len, rng.byte()));
                }
            }
            if tx.transmitter.is_broken() {
                assert_eq!(tx.send(&frame(64, 0)), Err(Error::Broken));
                break;
            }
        }
    });
}
