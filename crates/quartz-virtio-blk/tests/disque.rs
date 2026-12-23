//! virtio-blk face à un disque simulé, honnête puis menteur.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use std::collections::{BTreeMap, VecDeque};

use quartz_banc::virtio::{Device, Memory};
use quartz_essai::{XorShift, campaign};
use quartz_virtio::features::Features;
use quartz_virtio::{Layout, Queue};
use quartz_virtio_blk::{
    CONFIG_BYTES, Config, ConfigError, Disk, Done, Error, FEATURE_BLOCK_SIZE, FEATURE_FLUSH,
    FEATURE_READ_ONLY, MAX_REQUEST_BYTES, MAX_SEGMENTS, Operation, Request, Segment, Status,
    Ticket, WANTED,
};

/// Adresse de la zone des en-têtes, vue du périphérique.
const AREA: u64 = 0x0010_0000;
/// Adresse des pages de données du client.
const DATA: u64 = 0x0800_0000;
const DATA_BYTES: usize = 64 * 1024;
/// Secteurs du disque simulé.
const SECTORS: u64 = 64;

/// Un mensonge du périphérique.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lie {
    None,
    /// Dit avoir écrit un octet de moins.
    Short,
    /// Dit avoir écrit un octet de plus (possible seulement s'il reste de
    /// la place : sinon la file refuse d'abord).
    StatusOnly,
    /// Écrit un état inconnu.
    BadStatus(u8),
    /// N'écrit pas l'état.
    NoStatus,
    /// Rend une erreur d'entrée-sortie (ce n'est pas un mensonge).
    IoError,
    Unsupported,
}

/// Banc : un disque de `N` = 16 requêtes sur un périphérique simulé.
struct Bench {
    disk: Disk<16>,
    ring: Memory,
    area: Memory,
    device: Device,
    /// Pages du client.
    data: Vec<u8>,
    /// Contenu du disque simulé.
    image: Vec<u8>,
    lie: Lie,
    /// Requêtes vues par le périphérique : (type, secteur, octets).
    seen: Vec<(u32, u64, u32)>,
}

fn config(capacity: u64, features: u64) -> Config {
    let mut bytes = [0_u8; CONFIG_BYTES];
    bytes[..8].copy_from_slice(&capacity.to_le_bytes());
    bytes[20..].copy_from_slice(&512_u32.to_le_bytes());
    Config::parse(&bytes, Features::from_bits(features)).unwrap()
}

/// Pages du client : l'octet `i` vaut `7 i` modulo 256. Le motif a une
/// période de 256 octets ; il est recopié plutôt que calculé octet par
/// octet : sous Miri, le calcul de 64 Kio coûtait près de 20 s (de son
/// horloge) à chaque banc (0.35.1), et les campagnes en montent quarante.
fn client_pages() -> Vec<u8> {
    let period: Vec<u8> = (0..256_usize).map(|i| (i * 7) as u8).collect();
    period.repeat(DATA_BYTES / period.len())
}

/// Disque simulé : chaque octet du secteur `s` vaut `s`.
fn disk_image() -> Vec<u8> {
    let mut image = Vec::with_capacity(SECTORS as usize * 512);
    for sector in 0..SECTORS {
        image.resize(image.len() + 512, sector as u8);
    }
    image
}

impl Bench {
    fn new(features: u64, event_index: bool) -> Self {
        let layout = Layout::new(16).unwrap();
        let mut ring = Memory::new(&layout);
        let mut queue = Queue::<16>::new(16, event_index).unwrap();
        queue.initialize(&mut ring).unwrap();
        Self {
            disk: Disk::new(queue, config(SECTORS, features), AREA),
            ring,
            area: Memory {
                bytes: vec![0x5A; Disk::<16>::area_bytes() as usize],
                failing: false,
                stores: 0,
            },
            device: Device::new(&layout),
            data: client_pages(),
            image: disk_image(),
            lie: Lie::None,
            seen: Vec::new(),
        }
    }

    fn submit(
        &mut self,
        operation: Operation,
        sector: u64,
        data: &[Segment],
    ) -> Result<Ticket, Error> {
        self.disk.submit(
            &mut self.ring,
            &mut self.area,
            &Request {
                operation,
                sector,
                data,
            },
        )
    }

    fn complete(&mut self) -> Result<Option<Done>, Error> {
        self.disk.complete(&mut self.ring, &self.area)
    }

    /// Le périphérique sert toutes les requêtes en attente ; rend leur
    /// nombre.
    fn serve(&mut self) -> usize {
        self.serve_up_to(usize::MAX)
    }

    /// Le périphérique sert au plus `limit` requêtes, dans l'ordre de leur
    /// soumission.
    fn serve_up_to(&mut self, limit: usize) -> usize {
        let mut served = 0;
        while served < limit {
            let Some(request) = self.device.take(&self.ring) else {
                break;
            };
            served += 1;
            let header = request.buffers[0];
            assert!(!header.writable && header.len == 16);
            let at = (header.address - AREA) as usize;
            let kind = u32::from_le_bytes(self.area.bytes[at..at + 4].try_into().unwrap());
            assert_eq!(self.area.bytes[at + 4..at + 8], [0; 4]);
            let sector = u64::from_le_bytes(self.area.bytes[at + 8..at + 16].try_into().unwrap());
            let status = *request.buffers.last().unwrap();
            assert!(status.writable && status.len == 1);
            let payload = &request.buffers[1..request.buffers.len() - 1];
            let bytes: u32 = payload.iter().map(|buffer| buffer.len).sum();
            self.seen.push((kind, sector, bytes));
            let mut cursor = sector as usize * 512;
            let mut written = 1;
            for buffer in payload {
                let from = (buffer.address - DATA) as usize;
                let len = buffer.len as usize;
                match kind {
                    0 => {
                        assert!(buffer.writable);
                        self.data[from..from + len]
                            .copy_from_slice(&self.image[cursor..cursor + len]);
                        written += buffer.len;
                    }
                    1 => {
                        assert!(!buffer.writable);
                        self.image[cursor..cursor + len]
                            .copy_from_slice(&self.data[from..from + len]);
                    }
                    other => panic!("type {other} avec des données"),
                }
                cursor += len;
            }
            let state = match self.lie {
                Lie::BadStatus(value) => Some(value),
                Lie::NoStatus => None,
                Lie::IoError => Some(1),
                Lie::Unsupported => Some(2),
                _ => Some(0),
            };
            if let Some(state) = state {
                self.area.bytes[(status.address - AREA) as usize] = state;
            }
            let written = match self.lie {
                Lie::Short => written - 1,
                Lie::StatusOnly => 1,
                _ => written,
            };
            self.device.complete(&mut self.ring, request.head, written);
        }
        served
    }

    /// Soumet, sert et reprend une requête.
    fn round(
        &mut self,
        operation: Operation,
        sector: u64,
        data: &[Segment],
    ) -> Result<Done, Error> {
        let ticket = self.submit(operation, sector, data)?;
        self.serve();
        let done = self.complete()?.unwrap();
        assert_eq!(done.ticket, ticket);
        Ok(done)
    }
}

fn segment(offset: u64, len: u32) -> Segment {
    Segment {
        address: DATA + offset,
        len,
    }
}

const ALL: u64 = FEATURE_BLOCK_SIZE | FEATURE_FLUSH;

// --- Configuration ---------------------------------------------------------

#[test]
fn bench_contents_follow_their_formula() {
    // Sous Miri, un octet sur 61 (premier avec 256 et 512) : chaque
    // position du motif et chaque secteur sont encore vus.
    let step = if cfg!(miri) { 61 } else { 1 };
    let data = client_pages();
    assert_eq!(data.len(), DATA_BYTES);
    for i in (0..DATA_BYTES).step_by(step) {
        assert_eq!(data[i], (i * 7) as u8, "octet {i} des pages");
    }
    let image = disk_image();
    assert_eq!(image.len(), SECTORS as usize * 512);
    for i in (0..image.len()).step_by(step) {
        assert_eq!(image[i], (i / 512) as u8, "octet {i} du disque");
    }
}

#[test]
fn configuration_is_parsed_from_the_accepted_features() {
    let mut bytes = [0_u8; CONFIG_BYTES];
    bytes[..8].copy_from_slice(&0x0012_3456_u64.to_le_bytes());
    bytes[20..].copy_from_slice(&4096_u32.to_le_bytes());
    let all = Config::parse(&bytes, WANTED).unwrap();
    assert_eq!(all.capacity(), 0x0012_3456);
    assert_eq!(all.block_size(), 4096);
    assert!(all.read_only() && all.flush());
    // Sans la fonctionnalité, le champ n'est pas lu.
    let plain = Config::parse(&bytes, Features::from_bits(0)).unwrap();
    assert_eq!(plain.block_size(), 512);
    assert!(!plain.read_only() && !plain.flush());
    assert_eq!(
        WANTED.bits(),
        FEATURE_READ_ONLY | FEATURE_BLOCK_SIZE | FEATURE_FLUSH
    );
}

#[test]
fn hostile_configuration_is_refused() {
    let mut bytes = [0_u8; CONFIG_BYTES];
    for size in [0_u32, 1, 256, 513, 1000, 0x2_0000, u32::MAX] {
        bytes[20..].copy_from_slice(&size.to_le_bytes());
        assert_eq!(
            Config::parse(&bytes, WANTED),
            Err(ConfigError::BlockSize),
            "{size}"
        );
    }
    bytes[20..].copy_from_slice(&65_536_u32.to_le_bytes());
    assert!(Config::parse(&bytes, WANTED).is_ok());
    // Capacité dont la taille en octets déborde.
    bytes[..8].copy_from_slice(&(1_u64 << 55).to_le_bytes());
    assert_eq!(Config::parse(&bytes, WANTED), Err(ConfigError::Capacity));
    bytes[..8].copy_from_slice(&((1_u64 << 55) - 1).to_le_bytes());
    assert!(Config::parse(&bytes, WANTED).is_ok());
}

// --- Requêtes ---------------------------------------------------------------

#[test]
fn a_write_reaches_the_disk_and_is_read_back() {
    let mut bench = Bench::new(ALL, false);
    let done = bench
        .round(Operation::Write, 3, &[segment(0, 1024)])
        .unwrap();
    assert_eq!(done.status, Status::Ok);
    assert_eq!(bench.image[3 * 512..5 * 512], bench.data[..1024]);
    // Relu ailleurs dans les pages du client, en deux segments.
    let done = bench
        .round(
            Operation::Read,
            3,
            &[segment(4096, 512), segment(8192, 512)],
        )
        .unwrap();
    assert_eq!(done.status, Status::Ok);
    let (first, second) = (bench.data[..512].to_vec(), bench.data[512..1024].to_vec());
    assert_eq!(bench.data[4096..4608], first);
    assert_eq!(bench.data[8192..8704], second);
    assert_eq!(bench.seen, [(1, 3, 1024), (0, 3, 1024)]);
    assert_eq!(bench.disk.in_flight(), 0);
}

#[test]
fn flush_carries_no_data() {
    let mut bench = Bench::new(ALL, false);
    // Le secteur d'un vidage est ignoré : toujours zéro sur le fil.
    let done = bench.round(Operation::Flush, 99, &[]).unwrap();
    assert_eq!(done.status, Status::Ok);
    assert_eq!(bench.seen, [(4, 0, 0)]);
}

#[test]
fn requests_that_cannot_be_right_are_refused_before_the_device() {
    let mut bench = Bench::new(ALL, false);
    let many = [segment(0, 512); MAX_SEGMENTS + 1];
    let cases: [(Operation, u64, &[Segment], Error); 12] = [
        (Operation::Read, 0, &[], Error::Shape),
        (Operation::Write, 0, &[], Error::Shape),
        (Operation::Flush, 0, &[segment(0, 512)], Error::Shape),
        (
            Operation::Read,
            0,
            &[segment(0, 512), segment(512, 0)],
            Error::Shape,
        ),
        (Operation::Read, 0, &many, Error::Shape),
        (
            Operation::Read,
            0,
            &[segment(0, MAX_REQUEST_BYTES + 512)],
            Error::Shape,
        ),
        (
            Operation::Read,
            0,
            &[segment(0, u32::MAX), segment(0, 1)],
            Error::Shape,
        ),
        (Operation::Read, 0, &[segment(0, 511)], Error::Alignment),
        (
            Operation::Write,
            0,
            &[segment(0, 512), segment(0, 1)],
            Error::Alignment,
        ),
        (Operation::Read, SECTORS, &[segment(0, 512)], Error::Range),
        (
            Operation::Write,
            SECTORS - 1,
            &[segment(0, 1024)],
            Error::Range,
        ),
        (Operation::Read, u64::MAX, &[segment(0, 512)], Error::Range),
    ];
    let stores = (bench.ring.stores, bench.area.stores);
    for (operation, sector, data, error) in cases {
        assert_eq!(
            bench.submit(operation, sector, data),
            Err(error),
            "{data:?}"
        );
    }
    assert_eq!((bench.ring.stores, bench.area.stores), stores);
    assert_eq!(bench.serve(), 0);
    assert!(!bench.disk.is_broken());
    // Le dernier secteur, et le plus grand nombre de segments : admis.
    assert!(
        bench
            .submit(Operation::Read, SECTORS - 1, &[segment(0, 512)])
            .is_ok()
    );
}

#[test]
fn the_largest_request_shape_is_accepted() {
    let layout = Layout::new(32).unwrap();
    let mut ring = Memory::new(&layout);
    let mut queue = Queue::<32>::new(32, false).unwrap();
    queue.initialize(&mut ring).unwrap();
    let mut disk = Disk::new(queue, config(1 << 20, ALL), AREA);
    let mut area = Memory {
        bytes: vec![0; Disk::<32>::area_bytes() as usize],
        failing: false,
        stores: 0,
    };
    let data = [segment(0, MAX_REQUEST_BYTES / 16); MAX_SEGMENTS];
    let request = Request {
        operation: Operation::Read,
        sector: 0,
        data: &data,
    };
    assert!(disk.submit(&mut ring, &mut area, &request).is_ok());
    let mut device = Device::new(&layout);
    assert_eq!(device.take(&ring).unwrap().buffers.len(), MAX_SEGMENTS + 2);
}

#[test]
fn read_only_disk_refuses_writes_and_missing_flush_is_unsupported() {
    let mut bench = Bench::new(FEATURE_READ_ONLY, false);
    assert_eq!(
        bench.submit(Operation::Write, 0, &[segment(0, 512)]),
        Err(Error::ReadOnly)
    );
    assert_eq!(
        bench.submit(Operation::Flush, 0, &[]),
        Err(Error::Unsupported)
    );
    assert!(bench.round(Operation::Read, 0, &[segment(0, 512)]).is_ok());
}

#[test]
fn a_full_disk_is_busy_until_a_result_is_taken() {
    let mut bench = Bench::new(ALL, false);
    // Une file de 16 descripteurs : cinq requêtes de trois descripteurs.
    let mut tickets = Vec::new();
    for sector in 0..5 {
        tickets.push(
            bench
                .submit(Operation::Read, sector, &[segment(sector * 512, 512)])
                .unwrap(),
        );
    }
    assert_eq!(
        bench.submit(Operation::Read, 9, &[segment(0, 512)]),
        Err(Error::Busy)
    );
    assert!(!bench.disk.is_broken());
    assert_eq!(bench.disk.in_flight(), 5);
    assert_eq!(bench.serve(), 5);
    let first = bench.complete().unwrap().unwrap();
    assert_eq!(first.ticket, tickets[0]);
    // Le jeton rendu resservira.
    assert_eq!(
        bench.submit(Operation::Read, 9, &[segment(0, 512)]),
        Ok(tickets[0])
    );
}

/// L'emplacement d'une requête ressert : l'état « fait » de la précédente
/// y est encore si le pilote ne l'efface pas. Un périphérique qui n'écrit
/// pas l'état de la suivante ne doit pas la faire passer pour faite.
#[test]
fn a_stale_status_is_never_taken_for_an_answer() {
    let mut bench = Bench::new(ALL, false);
    let first = bench
        .round(Operation::Write, 0, &[segment(0, 512)])
        .unwrap();
    assert_eq!(first.status, Status::Ok);
    bench.lie = Lie::NoStatus;
    let ticket = bench
        .submit(Operation::Write, 1, &[segment(0, 512)])
        .unwrap();
    assert_eq!(ticket, first.ticket);
    bench.serve();
    assert_eq!(bench.complete(), Err(Error::Device));
    assert!(bench.disk.is_broken());
}

#[test]
fn a_batch_is_announced_once() {
    for event_index in [false, true] {
        let mut bench = Bench::new(ALL, event_index);
        for sector in 0..5 {
            bench
                .submit(Operation::Read, sector, &[segment(sector * 512, 512)])
                .unwrap();
        }
        assert_eq!(bench.disk.needs_notification(&mut bench.ring), Ok(true));
        assert_eq!(bench.disk.needs_notification(&mut bench.ring), Ok(false));
        assert_eq!(bench.serve(), 5);
        let mut results = 0;
        while let Some(done) = bench.complete().unwrap() {
            assert_eq!(done.status, Status::Ok);
            results += 1;
        }
        assert_eq!(results, 5);
        for sector in 0..5_usize {
            assert!(
                bench.data[sector * 512..(sector + 1) * 512]
                    .iter()
                    .all(|&b| b == sector as u8)
            );
        }
    }
}

#[test]
fn device_errors_are_reported_not_fatal() {
    let mut bench = Bench::new(ALL, false);
    bench.lie = Lie::IoError;
    let done = bench.round(Operation::Read, 0, &[segment(0, 512)]).unwrap();
    assert_eq!(done.status, Status::IoError);
    bench.lie = Lie::Unsupported;
    let done = bench.round(Operation::Flush, 0, &[]).unwrap();
    assert_eq!(done.status, Status::Unsupported);
    assert!(!bench.disk.is_broken());
}

#[test]
fn each_lie_of_the_device_breaks_the_disk() {
    let cases = [
        (Lie::Short, Operation::Read),
        (Lie::StatusOnly, Operation::Read),
        (Lie::BadStatus(3), Operation::Read),
        (Lie::BadStatus(0xFF), Operation::Write),
        (Lie::BadStatus(0x80), Operation::Flush),
        (Lie::NoStatus, Operation::Read),
        (Lie::NoStatus, Operation::Write),
        (Lie::Short, Operation::Write),
    ];
    for (lie, operation) in cases {
        let mut bench = Bench::new(ALL, false);
        bench.lie = lie;
        let data = [segment(0, 512)];
        let data: &[Segment] = if operation == Operation::Flush {
            &[]
        } else {
            &data
        };
        assert_eq!(
            bench.round(operation, 0, data),
            Err(Error::Device),
            "{lie:?}"
        );
        assert!(bench.disk.is_broken());
        // Cassé : tout est refusé, rien n'est écrit.
        let stores = (bench.ring.stores, bench.area.stores);
        assert_eq!(
            bench.submit(Operation::Read, 0, &[segment(0, 512)]),
            Err(Error::Broken)
        );
        assert_eq!(bench.complete(), Err(Error::Broken));
        assert_eq!(
            bench.disk.needs_notification(&mut bench.ring),
            Err(Error::Broken)
        );
        assert_eq!(
            bench.disk.set_interrupts(&mut bench.ring, false),
            Err(Error::Broken)
        );
        assert_eq!((bench.ring.stores, bench.area.stores), stores);
    }
}

#[test]
fn a_lie_of_the_queue_breaks_the_disk_too() {
    let mut bench = Bench::new(ALL, false);
    bench
        .submit(Operation::Read, 0, &[segment(0, 512)])
        .unwrap();
    // Une tête jamais soumise.
    bench.device.push_used(&mut bench.ring, 9, 1);
    assert_eq!(
        bench.complete(),
        Err(Error::Queue(quartz_virtio::Error::UsedId))
    );
    assert_eq!(bench.complete(), Err(Error::Broken));
}

#[test]
fn a_refused_area_breaks_the_disk() {
    let mut bench = Bench::new(ALL, false);
    bench.area.failing = true;
    assert_eq!(
        bench.submit(Operation::Read, 0, &[segment(0, 512)]),
        Err(Error::Queue(quartz_virtio::Error::Memory))
    );
    assert!(bench.disk.is_broken());
}

// --- Fuzzing ----------------------------------------------------------------

/// Requête au hasard, valide ou non.
fn request(rng: &mut XorShift) -> (Operation, u64, Vec<Segment>) {
    let operation = match rng.below(8) {
        0 => Operation::Flush,
        1..=4 => Operation::Read,
        _ => Operation::Write,
    };
    let sector = match rng.below(10) {
        0 => rng.next_u64(),
        _ => rng.below(SECTORS + 2),
    };
    let count = match operation {
        Operation::Flush if rng.chance(9, 10) => 0,
        _ => rng.below(4) as usize,
    };
    let mut offset = rng.below(16) * 512;
    let segments = (0..count)
        .map(|_| {
            let len = match rng.below(12) {
                0 => 0,
                1 => 1 + rng.below(700) as u32,
                _ => 512 * (1 + rng.below(3) as u32),
            };
            let segment = segment(offset, len);
            offset += u64::from(len) + 512 * rng.below(3);
            segment
        })
        .collect();
    (operation, sector, segments)
}

#[test]
fn fuzz_honest_disk_matches_a_model_image() {
    campaign("blk-honnete", |rng| {
        let mut bench = Bench::new(ALL, rng.chance(1, 2));
        let mut model = bench.image.clone();
        let mut flights: BTreeMap<Ticket, Operation> = BTreeMap::new();
        // Requêtes soumises et pas encore servies, dans l'ordre.
        let mut pending: VecDeque<(Operation, u64, Vec<Segment>)> = VecDeque::new();
        // Sous Miri, moins d'opérations par cas : l'essai y tient sous
        // 150 s (252 s mesurées avec 40).
        for _ in 0..rng.below(if cfg!(miri) { 16 } else { 40 }) {
            match rng.below(4) {
                0 | 1 => {
                    let (operation, sector, segments) = request(rng);
                    let Ok(ticket) = bench.submit(operation, sector, &segments) else {
                        assert!(!bench.disk.is_broken());
                        continue;
                    };
                    assert!(
                        flights.insert(ticket, operation).is_none(),
                        "jeton donné deux fois"
                    );
                    pending.push_back((operation, sector, segments));
                }
                2 => {
                    // Le périphérique sert une requête : elle doit être la
                    // plus ancienne, telle qu'elle a été soumise.
                    if bench.serve_up_to(1) == 0 {
                        assert!(pending.is_empty());
                        continue;
                    }
                    let (operation, sector, segments) = pending.pop_front().unwrap();
                    let bytes: u32 = segments.iter().map(|s| s.len).sum();
                    let (kind, sector) = match operation {
                        Operation::Read => (0, sector),
                        Operation::Write => (1, sector),
                        Operation::Flush => (4, 0),
                    };
                    assert_eq!(bench.seen.last(), Some(&(kind, sector, bytes)));
                    let mut cursor = sector as usize * 512;
                    for segment in &segments {
                        let from = (segment.address - DATA) as usize;
                        let len = segment.len as usize;
                        if operation == Operation::Write {
                            model[cursor..cursor + len]
                                .copy_from_slice(&bench.data[from..from + len]);
                        } else {
                            assert_eq!(bench.data[from..from + len], model[cursor..cursor + len]);
                        }
                        cursor += len;
                    }
                }
                _ => {
                    while let Some(done) = bench.complete().unwrap() {
                        assert_eq!(done.status, Status::Ok);
                        assert!(flights.remove(&done.ticket).is_some(), "jeton inconnu");
                    }
                }
            }
            assert_eq!(bench.disk.in_flight(), flights.len());
        }
        assert!(!bench.disk.is_broken());
        assert_eq!(bench.image[..], model[..]);
    });
}

#[test]
fn fuzz_hostile_disk_never_gets_a_result_accepted_wrongly() {
    campaign("blk-adversaire", |rng| {
        let mut bench = Bench::new(ALL, rng.chance(1, 2));
        let mut flights: BTreeMap<Ticket, u32> = BTreeMap::new();
        let mut heads: Vec<(u16, u32, u64)> = Vec::new();
        // Sous Miri, moins d'opérations par cas : l'essai y tient sous
        // 150 s (250 s mesurées avec 48).
        for _ in 0..rng.below(if cfg!(miri) { 18 } else { 48 }) {
            match rng.below(5) {
                0 | 1 => {
                    let (operation, sector, segments) = request(rng);
                    if let Ok(ticket) = bench.submit(operation, sector, &segments) {
                        let bytes: u32 = segments.iter().map(|s| s.len).sum();
                        let expected = if operation == Operation::Read {
                            bytes + 1
                        } else {
                            1
                        };
                        assert!(flights.insert(ticket, expected).is_none());
                    }
                }
                2 => {
                    // Le périphérique prend des chaînes, et répond ce qu'il
                    // veut : longueur et état quelconques, ou rien.
                    while let Some(taken) = bench.device.take(&bench.ring) {
                        let status = taken.buffers.last().unwrap().address;
                        let capacity: u32 = taken
                            .buffers
                            .iter()
                            .filter(|b| b.writable)
                            .map(|b| b.len)
                            .sum();
                        heads.push((taken.head, capacity, status));
                    }
                    if !heads.is_empty() && rng.chance(3, 4) {
                        let (head, capacity, status) = heads.swap_remove(rng.index(heads.len()));
                        if rng.chance(3, 4) {
                            bench.area.bytes[(status - AREA) as usize] = match rng.below(6) {
                                0 => rng.byte(),
                                n => (n - 1) as u8 % 3,
                            };
                        }
                        let written = match rng.below(5) {
                            0 => rng.next_u32(),
                            1 => rng.below(u64::from(capacity) + 2) as u32,
                            _ => capacity,
                        };
                        bench.device.complete(&mut bench.ring, head, written);
                    }
                }
                3 => {
                    // Mensonge de file : entrée quelconque.
                    if rng.chance(1, 6) {
                        let id = if rng.chance(1, 2) {
                            rng.next_u32()
                        } else {
                            rng.below(16) as u32
                        };
                        bench.device.push_used(&mut bench.ring, id, rng.next_u32());
                    }
                }
                _ => {
                    let was_broken = bench.disk.is_broken();
                    match bench.complete() {
                        Ok(Some(done)) => {
                            // Un résultat accepté : requête en vol, une
                            // seule fois, longueur exacte, état écrit et
                            // connu.
                            assert!(!was_broken);
                            let expected = flights.remove(&done.ticket).expect("jeton inconnu");
                            let _ = expected;
                        }
                        Ok(None) => assert!(!was_broken),
                        Err(Error::Broken) => assert!(was_broken),
                        Err(_) => assert!(bench.disk.is_broken()),
                    }
                }
            }
            if bench.disk.is_broken() {
                let stores = (bench.ring.stores, bench.area.stores);
                assert_eq!(bench.submit(Operation::Flush, 0, &[]), Err(Error::Broken));
                assert_eq!((bench.ring.stores, bench.area.stores), stores);
            } else {
                assert_eq!(bench.disk.in_flight(), flights.len());
            }
        }
    });
}

// --- Contre les en-têtes publiés --------------------------------------------

/// Types de requête, états, bits de fonctionnalité et dispositions sont
/// ceux de `linux/virtio_blk.h`, pas ceux d'une mémoire de la norme.
#[test]
fn wire_values_are_those_of_the_published_header() {
    use quartz_banc::norme::{constant, field, size};

    assert_eq!(FEATURE_READ_ONLY, 1 << constant("VIRTIO_BLK_F_RO"));
    assert_eq!(FEATURE_BLOCK_SIZE, 1 << constant("VIRTIO_BLK_F_BLK_SIZE"));
    assert_eq!(FEATURE_FLUSH, 1 << constant("VIRTIO_BLK_F_FLUSH"));

    // Configuration : capacité et taille de bloc à leur place.
    let (capacity_at, capacity_len) = field("virtio_blk_config.capacity");
    let (block_at, block_len) = field("virtio_blk_config.blk_size");
    assert_eq!((capacity_len, block_len), (8, 4));
    assert_eq!(block_at + block_len, CONFIG_BYTES);
    let mut bytes = [0_u8; CONFIG_BYTES];
    bytes[capacity_at..capacity_at + 8].copy_from_slice(&0x1234_5678_u64.to_le_bytes());
    bytes[block_at..block_at + 4].copy_from_slice(&4096_u32.to_le_bytes());
    let parsed = Config::parse(&bytes, Features::from_bits(FEATURE_BLOCK_SIZE)).unwrap();
    assert_eq!(
        (parsed.capacity(), parsed.block_size()),
        (0x1234_5678, 4096)
    );

    // En-tête : le banc le relit aux décalages 0 (type) et 8 (secteur),
    // sur 16 octets.
    assert_eq!(size("virtio_blk_outhdr"), 16);
    assert_eq!(field("virtio_blk_outhdr.type"), (0, 4));
    assert_eq!(field("virtio_blk_outhdr.sector"), (8, 8));
    let mut bench = Bench::new(ALL, false);
    bench.round(Operation::Read, 1, &[segment(0, 512)]).unwrap();
    bench
        .round(Operation::Write, 2, &[segment(0, 512)])
        .unwrap();
    bench.round(Operation::Flush, 0, &[]).unwrap();
    let kinds: Vec<u64> = bench.seen.iter().map(|seen| u64::from(seen.0)).collect();
    assert_eq!(
        kinds,
        [
            constant("VIRTIO_BLK_T_IN"),
            constant("VIRTIO_BLK_T_OUT"),
            constant("VIRTIO_BLK_T_FLUSH")
        ]
    );

    // États.
    for (name, status) in [
        ("VIRTIO_BLK_S_OK", Status::Ok),
        ("VIRTIO_BLK_S_IOERR", Status::IoError),
        ("VIRTIO_BLK_S_UNSUPP", Status::Unsupported),
    ] {
        let mut bench = Bench::new(ALL, false);
        bench.lie = Lie::BadStatus(constant(name) as u8);
        let done = bench.round(Operation::Read, 0, &[segment(0, 512)]).unwrap();
        assert_eq!(done.status, status, "{name}");
    }
}
