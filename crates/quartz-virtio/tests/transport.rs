//! Transport virtio sur PCI face à un périphérique simulé, honnête puis
//! menteur à chaque étape.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_banc::pci::Sim;
use quartz_essai::{XorShift, campaign};
use quartz_pci::{BarKind, inspect};
use quartz_virtio::features::{self, Features, NegotiationError};
use quartz_virtio::transport::{
    Error, Isr, LocateError, Locations, MAX_CONFIG_RETRIES, MAX_RESET_POLLS, NO_VECTOR,
    QueueAddresses, Region, Registers, STATUS_FAILED, STATUS_NEEDS_RESET, Transport, locate,
    read_isr,
};

// --- Où sont les structures ------------------------------------------------

/// Corps d'une capacité virtio (après l'identifiant et le lien).
fn body(kind: u8, bar: u8, offset: u32, length: u32, multiplier: Option<u32>) -> Vec<u8> {
    let mut body = vec![
        if multiplier.is_some() { 20 } else { 16 },
        kind,
        bar,
        0,
        0,
        0,
    ];
    body.extend_from_slice(&offset.to_le_bytes());
    body.extend_from_slice(&length.to_le_bytes());
    if let Some(multiplier) = multiplier {
        body.extend_from_slice(&multiplier.to_le_bytes());
    }
    body
}

/// Fonction à la façon de QEMU : structures dans le BAR 4, MSI-X dans le
/// BAR 1.
fn modern() -> Sim {
    let mut sim = Sim::endpoint();
    sim.memory32(1, 0xFEB0_0000, 0x1000, false);
    sim.memory64(4, 0xFE00_0000, 0x4000);
    sim.capability(0x40, 0x09, &body(1, 4, 0, 0x38, None));
    sim.capability(0x50, 0x09, &body(3, 4, 0x1000, 1, None));
    sim.capability(0x60, 0x09, &body(4, 4, 0x2000, 0x1000, None));
    sim.capability(0x70, 0x09, &body(2, 4, 0x3000, 0x1000, Some(4)));
    sim.msix(0x88, 4, (1, 0), (1, 0x800));
    sim
}

fn located(sim: &mut Sim) -> Result<Locations, LocateError> {
    let function = inspect(sim).unwrap();
    locate(sim, &function)
}

#[test]
fn modern_structures_are_found() {
    let locations = located(&mut modern()).unwrap();
    assert_eq!(
        locations,
        Locations {
            common: Region {
                bar: 4,
                offset: 0,
                length: 0x38
            },
            notify: Region {
                bar: 4,
                offset: 0x3000,
                length: 0x1000
            },
            notify_multiplier: 4,
            isr: Region {
                bar: 4,
                offset: 0x1000,
                length: 1
            },
            device: Some(Region {
                bar: 4,
                offset: 0x2000,
                length: 0x1000
            }),
        }
    );
}

#[test]
fn locating_writes_nothing() {
    let mut sim = modern();
    let function = inspect(&mut sim).unwrap();
    let writes = sim.writes.len();
    locate(&mut sim, &function).unwrap();
    assert_eq!(sim.writes.len(), writes);
}

/// Fonction dont la capacité de type `kind` est remplacée par `body`.
fn with(kind: u8, replacement: &[u8]) -> Sim {
    let mut sim = modern();
    let offset = match kind {
        1 => 0x40,
        3 => 0x50,
        4 => 0x60,
        _ => 0x70,
    };
    for (at, &byte) in replacement.iter().enumerate() {
        sim.bytes[offset + 2 + at] = byte;
    }
    sim
}

#[test]
fn a_required_structure_that_is_missing_refuses_the_device() {
    for kind in [1, 2, 3] {
        // Type inconnu à la place : la capacité est ignorée.
        let mut sim = with(kind, &[16, 9]);
        assert_eq!(located(&mut sim), Err(LocateError::Missing), "type {kind}");
    }
    // La configuration propre au type est facultative.
    let mut sim = with(4, &[16, 9]);
    assert_eq!(located(&mut sim).unwrap().device, None);
}

#[test]
fn broken_capabilities_refuse_the_device() {
    let cases: [(u8, Vec<u8>, LocateError); 10] = [
        (1, vec![15, 1], LocateError::Capability),
        (2, vec![16, 2], LocateError::Capability),
        (1, body(1, 6, 0, 0x38, None), LocateError::Bar),
        (1, body(1, 0, 0, 0x38, None), LocateError::Bar),
        (1, body(1, 4, 0x3FD0, 0x38, None), LocateError::Range),
        (1, body(1, 4, u32::MAX, u32::MAX, None), LocateError::Range),
        (1, body(1, 4, 0, 0x37, None), LocateError::Layout),
        (1, body(1, 4, 2, 0x38, None), LocateError::Layout),
        (2, body(2, 4, 0x3000, 1, Some(4)), LocateError::Layout),
        (3, body(3, 4, 0x1000, 0, None), LocateError::Layout),
    ];
    for (kind, replacement, error) in cases {
        let mut sim = with(kind, &replacement);
        assert_eq!(located(&mut sim), Err(error), "{replacement:?}");
    }
}

#[test]
fn io_bar_is_refused() {
    let mut sim = modern();
    sim.io(0, 0xC000, 0xFFFF_FFE0);
    let mut sim2 = with(3, &body(3, 0, 0, 1, None));
    sim2.io(0, 0xC000, 0xFFFF_FFE0);
    let function = inspect(&mut sim2).unwrap();
    assert_eq!(function.bars[0].unwrap().kind, BarKind::Io);
    assert_eq!(locate(&mut sim2, &function), Err(LocateError::Bar));
    assert!(located(&mut sim).is_ok());
}

#[test]
fn a_capability_that_leaves_the_configuration_space_is_refused() {
    let mut sim = Sim::endpoint();
    sim.memory64(4, 0xFE00_0000, 0x4000);
    sim.capability(0x40, 0x09, &body(1, 4, 0, 0x38, None));
    sim.capability(0x50, 0x09, &body(3, 4, 0x1000, 1, None));
    // Notification à 0xF0 : ses 20 octets annoncés finiraient à 0x104.
    let mut notify = body(2, 4, 0x3000, 0x1000, None);
    notify[0] = 20;
    sim.capability(0xF0, 0x09, &notify);
    assert_eq!(located(&mut sim), Err(LocateError::Capability));
}

#[test]
fn a_structure_over_the_msix_table_is_refused() {
    // Table : BAR 1, 4 entrées de 16 octets ; bits en attente à 0x800.
    for (offset, length) in [(0, 2), (0x3E, 4), (0x800, 2), (0x7FF, 2)] {
        let mut sim = with(2, &body(2, 1, offset, length, Some(0)));
        assert_eq!(located(&mut sim), Err(LocateError::MsiX), "{offset:#x}");
    }
    // Juste après la table, juste avant les bits en attente : admis.
    let mut sim = with(2, &body(2, 1, 0x40, 0x7C0, Some(0)));
    assert_eq!(located(&mut sim).unwrap().notify.bar, 1);
}

#[test]
fn the_first_capability_of_a_type_wins() {
    let mut sim = modern();
    // Seconde configuration commune, fausse : jamais regardée.
    sim.capability(0xA0, 0x09, &body(1, 6, 0, 0, None));
    assert_eq!(located(&mut sim).unwrap().common.bar, 4);
}

// --- Périphérique simulé ---------------------------------------------------

#[derive(Clone, Default)]
struct QueueRegisters {
    max: u16,
    size: u16,
    vector: u16,
    enable: u16,
    notify_off: u16,
    addresses: [u64; 3],
}

/// Configuration commune simulée. Honnête par défaut ; chaque champ de
/// mensonge fausse une étape.
#[derive(Default)]
struct Common {
    status: u8,
    offered: u64,
    accepted: u64,
    device_select: u32,
    driver_select: u32,
    msix_config: u16,
    generation: u8,
    select: u16,
    queues: Vec<QueueRegisters>,
    /// Statuts écrits par le pilote, dans l'ordre.
    statuses: Vec<u8>,
    writes: usize,
    reads: usize,
    // Mensonges.
    /// Le statut reste non nul pendant ce nombre de lectures après une
    /// remise à zéro.
    reset_polls: u32,
    resetting: u32,
    refuse_features: bool,
    needs_reset: bool,
    drop_size: bool,
    drop_vector: bool,
    refuse_enable: bool,
    /// La génération avance à chacune de ces lectures.
    generation_moves: u32,
    /// La taille maximale devient celle-ci après la première question.
    shrink_to: Option<u16>,
}

impl Common {
    fn new(queues: &[u16]) -> Self {
        Self {
            offered: features::VERSION_1 | features::EVENT_IDX | features::INDIRECT_DESC | 0x65,
            queues: queues
                .iter()
                .enumerate()
                .map(|(index, &max)| QueueRegisters {
                    max,
                    size: max,
                    vector: NO_VECTOR,
                    notify_off: index as u16,
                    ..QueueRegisters::default()
                })
                .collect(),
            msix_config: NO_VECTOR,
            ..Self::default()
        }
    }

    fn queue(&mut self) -> Option<&mut QueueRegisters> {
        self.queues.get_mut(usize::from(self.select))
    }
}

impl Registers for Common {
    fn read8(&mut self, offset: u32) -> u8 {
        self.reads += 1;
        match offset {
            20 => {
                if self.resetting > 0 {
                    self.resetting -= 1;
                    return 0xFF;
                }
                self.status
                    | if self.needs_reset && self.status != 0 {
                        STATUS_NEEDS_RESET
                    } else {
                        0
                    }
            }
            21 => {
                if self.generation_moves > 0 {
                    self.generation_moves -= 1;
                    self.generation = self.generation.wrapping_add(1);
                }
                self.generation
            }
            _ => panic!("lecture de 8 bits inattendue à {offset}"),
        }
    }

    fn read16(&mut self, offset: u32) -> u16 {
        self.reads += 1;
        let shrink = self.shrink_to;
        match offset {
            16 => self.msix_config,
            18 => self.queues.len() as u16,
            24 => self.queue().map_or(0, |queue| {
                let size = queue.size;
                if let Some(smaller) = shrink {
                    queue.size = smaller;
                    queue.max = smaller;
                }
                size
            }),
            26 => self.queue().map_or(NO_VECTOR, |queue| queue.vector),
            28 => self.queue().map_or(0, |queue| queue.enable),
            30 => self.queue().map_or(0, |queue| queue.notify_off),
            _ => panic!("lecture de 16 bits inattendue à {offset}"),
        }
    }

    fn read32(&mut self, offset: u32) -> u32 {
        self.reads += 1;
        match (offset, self.device_select) {
            (4, 0) => self.offered as u32,
            (4, 1) => (self.offered >> 32) as u32,
            (4, _) => 0,
            _ => panic!("lecture de 32 bits inattendue à {offset}"),
        }
    }

    fn write8(&mut self, offset: u32, value: u8) {
        self.writes += 1;
        assert_eq!(offset, 20, "écriture de 8 bits inattendue");
        self.statuses.push(value);
        if value == 0 {
            let queues: Vec<u16> = self.queues.iter().map(|queue| queue.max).collect();
            let fresh = Self::new(&queues);
            self.status = 0;
            self.accepted = 0;
            self.queues = fresh.queues;
            self.resetting = self.reset_polls;
            return;
        }
        self.status = value;
        let acceptable = self.accepted & !self.offered == 0
            && self.accepted & features::VERSION_1 != 0
            && !self.refuse_features;
        if value & 8 != 0 && !acceptable {
            self.status &= !8;
        }
    }

    fn write16(&mut self, offset: u32, value: u16) {
        self.writes += 1;
        let (drop_size, drop_vector, refuse_enable) =
            (self.drop_size, self.drop_vector, self.refuse_enable);
        match offset {
            16 => self.msix_config = if drop_vector { NO_VECTOR } else { value },
            22 => self.select = value,
            24 => {
                if let Some(queue) = self.queue().filter(|_| !drop_size) {
                    queue.size = value;
                }
            }
            26 => {
                if let Some(queue) = self.queue() {
                    queue.vector = if drop_vector { NO_VECTOR } else { value };
                }
            }
            28 => {
                if let Some(queue) = self.queue().filter(|_| !refuse_enable) {
                    queue.enable = value;
                }
            }
            _ => panic!("écriture de 16 bits inattendue à {offset}"),
        }
    }

    fn write32(&mut self, offset: u32, value: u32) {
        self.writes += 1;
        let value64 = u64::from(value);
        match offset {
            0 => self.device_select = value,
            8 => self.driver_select = value,
            12 => match self.driver_select {
                0 => self.accepted = (self.accepted & !0xFFFF_FFFF) | value64,
                1 => self.accepted = (self.accepted & 0xFFFF_FFFF) | value64 << 32,
                _ => {}
            },
            32..=52 => {
                let part = ((offset - 32) / 8) as usize;
                let high = (offset - 32) % 8 == 4;
                if let Some(queue) = self.queue() {
                    let old = queue.addresses[part];
                    queue.addresses[part] = if high {
                        (old & 0xFFFF_FFFF) | value64 << 32
                    } else {
                        (old & !0xFFFF_FFFF) | value64
                    };
                }
            }
            _ => panic!("écriture de 32 bits inattendue à {offset}"),
        }
    }
}

/// Configuration propre au type, simulée.
struct Config(Vec<u8>, usize);

impl Registers for Config {
    fn read8(&mut self, offset: u32) -> u8 {
        self.1 += 1;
        self.0[offset as usize]
    }
    fn read16(&mut self, _: u32) -> u16 {
        panic!("la configuration se lit octet par octet")
    }
    fn read32(&mut self, _: u32) -> u32 {
        panic!("la configuration se lit octet par octet")
    }
    fn write8(&mut self, _: u32, _: u8) {
        panic!("la configuration n'est pas écrite")
    }
    fn write16(&mut self, _: u32, _: u16) {
        panic!("la configuration n'est pas écrite")
    }
    fn write32(&mut self, _: u32, _: u32) {
        panic!("la configuration n'est pas écrite")
    }
}

fn locations() -> Locations {
    located(&mut modern()).unwrap()
}

const ADDRESSES: QueueAddresses = QueueAddresses {
    descriptors: 0x0000_0001_2345_6000,
    driver: 0x0000_0001_2345_7000,
    device: 0x0000_0001_2345_8000,
};

/// Transport remis à zéro, prêt à négocier.
fn reset(common: &mut Common) -> Transport {
    let mut transport = Transport::new(&locations());
    transport.begin_reset(common);
    assert_eq!(transport.poll_reset(common), Ok(true));
    transport
}

/// Transport négocié.
fn negotiated(common: &mut Common) -> Transport {
    let mut transport = reset(common);
    transport
        .negotiate(common, Features::from_bits(0x21))
        .unwrap();
    transport
}

// --- Initialisation --------------------------------------------------------

#[test]
fn initialization_follows_the_order_of_the_standard() {
    let mut common = Common::new(&[256, 64]);
    let mut transport = reset(&mut common);
    let accepted = transport
        .negotiate(&mut common, Features::from_bits(0x21))
        .unwrap();
    assert_eq!(
        accepted.bits(),
        features::VERSION_1 | features::EVENT_IDX | 0x21
    );
    assert_eq!(common.accepted, accepted.bits());
    assert_eq!(transport.features(), accepted);
    assert_eq!(transport.queue_count(), 2);
    assert_eq!(transport.queue_max_size(&mut common, 1), Ok(64));
    let notify = transport
        .enable_queue(&mut common, 1, 32, ADDRESSES, 3)
        .unwrap();
    // Décalage de notification de la file 1 × multiplicateur 4.
    assert_eq!(notify, 4);
    let queue = &common.queues[1];
    assert_eq!((queue.size, queue.vector, queue.enable), (32, 3, 1));
    assert_eq!(
        queue.addresses,
        [ADDRESSES.descriptors, ADDRESSES.driver, ADDRESSES.device]
    );
    transport.set_config_vector(&mut common, 0).unwrap();
    assert_eq!(common.msix_config, 0);
    transport.driver_ok(&mut common).unwrap();
    assert!(transport.is_live());
    // Remise à zéro, ACKNOWLEDGE, DRIVER, FEATURES_OK, DRIVER_OK.
    assert_eq!(common.statuses, [0, 1, 3, 11, 15]);
    assert_eq!(transport.check(&mut common), Ok(()));
}

#[test]
fn reset_is_polled_until_the_status_is_zero() {
    let mut common = Common::new(&[8]);
    common.reset_polls = 5;
    let mut transport = Transport::new(&locations());
    transport.begin_reset(&mut common);
    for _ in 0..5 {
        assert_eq!(transport.poll_reset(&mut common), Ok(false));
    }
    assert_eq!(transport.poll_reset(&mut common), Ok(true));
    assert_eq!(transport.poll_reset(&mut common), Err(Error::Order));
}

#[test]
fn a_reset_that_never_ends_is_abandoned_after_a_bounded_number_of_reads() {
    let mut common = Common::new(&[8]);
    common.reset_polls = u32::MAX;
    let mut transport = Transport::new(&locations());
    transport.begin_reset(&mut common);
    for _ in 1..MAX_RESET_POLLS {
        assert_eq!(transport.poll_reset(&mut common), Ok(false));
    }
    assert_eq!(transport.poll_reset(&mut common), Err(Error::ResetTimeout));
    assert_eq!(common.reads as u32, MAX_RESET_POLLS);
    assert!(transport.is_failed());
    assert_eq!(transport.poll_reset(&mut common), Err(Error::Failed));
    // Une nouvelle remise à zéro est la seule sortie.
    common.reset_polls = 0;
    transport.begin_reset(&mut common);
    assert_eq!(transport.poll_reset(&mut common), Ok(true));
}

#[test]
fn a_legacy_device_is_refused_and_told_so() {
    let mut common = Common::new(&[8]);
    common.offered = features::EVENT_IDX | 1;
    let mut transport = reset(&mut common);
    assert_eq!(
        transport.negotiate(&mut common, Features::from_bits(1)),
        Err(Error::Negotiation(NegotiationError::Legacy))
    );
    assert_eq!(common.statuses.last().copied(), Some(3 | STATUS_FAILED));
    assert!(transport.is_failed());
}

#[test]
fn a_driver_that_wants_a_transport_bit_is_refused() {
    let mut common = Common::new(&[8]);
    let mut transport = reset(&mut common);
    assert_eq!(
        transport.negotiate(&mut common, Features::from_bits(features::INDIRECT_DESC)),
        Err(Error::Negotiation(NegotiationError::Wanted))
    );
}

#[test]
fn a_status_that_does_not_follow_fails_the_transport() {
    let mut common = Common::new(&[8]);
    common.refuse_features = true;
    let mut transport = reset(&mut common);
    assert_eq!(
        transport.negotiate(&mut common, Features::from_bits(0)),
        Err(Error::Status)
    );
    assert!(transport.is_failed());

    let mut common = Common::new(&[8]);
    common.needs_reset = true;
    let mut transport = reset(&mut common);
    assert_eq!(
        transport.negotiate(&mut common, Features::from_bits(0)),
        Err(Error::NeedsReset)
    );
}

#[test]
fn needs_reset_while_live_is_seen() {
    let mut common = Common::new(&[8]);
    let mut transport = negotiated(&mut common);
    transport.driver_ok(&mut common).unwrap();
    common.needs_reset = true;
    assert_eq!(transport.check(&mut common), Err(Error::NeedsReset));
    assert_eq!(transport.check(&mut common), Err(Error::Failed));
}

#[test]
fn calls_out_of_order_are_refused_without_touching_the_device() {
    let mut common = Common::new(&[8]);
    let mut transport = Transport::new(&locations());
    let wanted = Features::from_bits(0);
    assert_eq!(transport.poll_reset(&mut common), Err(Error::Order));
    assert_eq!(transport.negotiate(&mut common, wanted), Err(Error::Order));
    assert_eq!(transport.queue_max_size(&mut common, 0), Err(Error::Order));
    assert_eq!(
        transport.enable_queue(&mut common, 0, 8, ADDRESSES, NO_VECTOR),
        Err(Error::Order)
    );
    assert_eq!(transport.driver_ok(&mut common), Err(Error::Order));
    assert_eq!(transport.check(&mut common), Err(Error::Order));
    assert_eq!(
        transport.set_config_vector(&mut common, 0),
        Err(Error::Order)
    );
    assert_eq!((common.reads, common.writes), (0, 0));

    let mut transport = negotiated(&mut common);
    let (reads, writes) = (common.reads, common.writes);
    assert_eq!(transport.negotiate(&mut common, wanted), Err(Error::Order));
    // File hors du nombre annoncé, taille qui n'en est pas une.
    assert_eq!(transport.queue_max_size(&mut common, 1), Err(Error::Order));
    for size in [0, 3, 6, 0xFFFF] {
        assert_eq!(
            transport.enable_queue(&mut common, 0, size, ADDRESSES, NO_VECTOR),
            Err(Error::Order)
        );
    }
    assert_eq!(transport.check(&mut common), Err(Error::Order));
    assert_eq!((common.reads, common.writes), (reads, writes));
    assert!(!transport.is_failed());
}

// --- Files : le périphérique ment ------------------------------------------

/// Pose la file 0 en taille 8 sur un périphérique dont `lie` a faussé une
/// étape.
fn enable_with(lie: impl FnOnce(&mut Common)) -> (Result<u32, Error>, Common, Transport) {
    let mut common = Common::new(&[16]);
    let mut transport = negotiated(&mut common);
    lie(&mut common);
    let result = transport.enable_queue(&mut common, 0, 8, ADDRESSES, 1);
    (result, common, transport)
}

/// Un mensonge du périphérique simulé.
type Lie = fn(&mut Common);

#[test]
fn a_configuration_vector_that_is_not_kept_fails_the_transport() {
    let mut common = Common::new(&[16]);
    let mut transport = negotiated(&mut common);
    common.drop_vector = true;
    assert_eq!(
        transport.set_config_vector(&mut common, 3),
        Err(Error::Vector)
    );
    assert!(transport.is_failed());
    assert_ne!(common.statuses.last().unwrap() & STATUS_FAILED, 0);
}

#[test]
fn each_lie_about_a_queue_fails_the_transport() {
    let cases: [(Lie, Error); 10] = [
        (|c| c.queues[0].size = 0, Error::QueueUnavailable),
        (|c| c.queues[0].size = 12, Error::QueueSize),
        (|c| c.queues[0].size = 0xFFFF, Error::QueueSize),
        (|c| c.queues[0].size = 4, Error::QueueSize),
        (|c| c.drop_size = true, Error::QueueSize),
        (|c| c.queues[0].enable = 1, Error::QueueBusy),
        (|c| c.drop_vector = true, Error::Vector),
        (|c| c.queues[0].notify_off = 0x400, Error::QueueNotify),
        (|c| c.queues[0].notify_off = 0xFFFF, Error::QueueNotify),
        (|c| c.refuse_enable = true, Error::QueueEnable),
    ];
    for (index, (lie, error)) in cases.into_iter().enumerate() {
        let (result, common, transport) = enable_with(lie);
        assert_eq!(result, Err(error), "cas {index}");
        assert!(transport.is_failed(), "cas {index}");
        assert_ne!(common.statuses.last().unwrap() & STATUS_FAILED, 0);
        // Une file refusée n'est jamais mise en service par le pilote.
        if error != Error::QueueBusy {
            assert_eq!(common.queues[0].enable, 0, "cas {index}");
        }
    }
    // Dernier registre de notification de la zone : admis.
    let (result, ..) = enable_with(|c| c.queues[0].notify_off = 0x3FF);
    assert_eq!(result, Ok(0xFFC));
}

#[test]
fn a_maximum_that_shrinks_after_the_question_is_seen() {
    let mut common = Common::new(&[16]);
    let mut transport = negotiated(&mut common);
    common.shrink_to = Some(4);
    assert_eq!(transport.queue_max_size(&mut common, 0), Ok(16));
    assert_eq!(
        transport.enable_queue(&mut common, 0, 16, ADDRESSES, NO_VECTOR),
        Err(Error::QueueSize)
    );
}

#[test]
fn the_largest_queue_of_the_standard_is_accepted() {
    let mut common = Common::new(&[0x8000]);
    let mut transport = negotiated(&mut common);
    assert_eq!(transport.queue_max_size(&mut common, 0), Ok(0x8000));
}

#[test]
fn a_failed_transport_does_nothing_until_reset() {
    let (_, mut common, mut transport) = enable_with(|c| c.drop_vector = true);
    let (reads, writes) = (common.reads, common.writes);
    assert_eq!(
        transport.negotiate(&mut common, Features::from_bits(0)),
        Err(Error::Failed)
    );
    assert_eq!(transport.queue_max_size(&mut common, 0), Err(Error::Failed));
    assert_eq!(
        transport.enable_queue(&mut common, 0, 8, ADDRESSES, 1),
        Err(Error::Failed)
    );
    assert_eq!(
        transport.enable_queue(&mut common, 0, 3, ADDRESSES, 1),
        Err(Error::Failed)
    );
    assert_eq!(transport.driver_ok(&mut common), Err(Error::Failed));
    assert_eq!(
        transport.set_config_vector(&mut common, 1),
        Err(Error::Failed)
    );
    transport.give_up(&mut common);
    assert_eq!((common.reads, common.writes), (reads, writes));
    common.drop_vector = false;
    transport.begin_reset(&mut common);
    assert_eq!(transport.poll_reset(&mut common), Ok(true));
    assert!(
        transport
            .negotiate(&mut common, Features::from_bits(0))
            .is_ok()
    );
}

#[test]
fn giving_up_writes_failed_once() {
    let mut common = Common::new(&[8]);
    let mut transport = negotiated(&mut common);
    transport.give_up(&mut common);
    transport.give_up(&mut common);
    assert_eq!(common.statuses, [0, 1, 3, 11, 11 | STATUS_FAILED]);
}

// --- Configuration propre au type -----------------------------------------

#[test]
fn device_configuration_is_read_under_a_stable_generation() {
    let mut common = Common::new(&[8]);
    let mut transport = negotiated(&mut common);
    let mut config = Config((0..=255).collect(), 0);
    let mut bytes = [0_u8; 8];
    transport
        .read_device_config(&mut common, &mut config, 16, &mut bytes)
        .unwrap();
    assert_eq!(bytes, [16, 17, 18, 19, 20, 21, 22, 23]);
    assert_eq!(config.1, 8);

    // La génération bouge pendant quatre lectures : deux passes perdues,
    // la troisième est stable.
    common.generation_moves = 4;
    config.1 = 0;
    transport
        .read_device_config(&mut common, &mut config, 0, &mut bytes)
        .unwrap();
    assert_eq!(config.1, 8 * 3);
}

#[test]
fn a_generation_that_always_moves_is_abandoned() {
    let mut common = Common::new(&[8]);
    let mut transport = negotiated(&mut common);
    common.generation_moves = u32::MAX;
    let mut config = Config(vec![7; 0x1000], 0);
    let mut bytes = [0_u8; 4];
    assert_eq!(
        transport.read_device_config(&mut common, &mut config, 0, &mut bytes),
        Err(Error::ConfigUnstable)
    );
    assert_eq!(config.1 as u32, 4 * MAX_CONFIG_RETRIES);
    assert!(transport.is_failed());
}

#[test]
fn reading_outside_the_device_configuration_is_refused_without_a_read() {
    let mut common = Common::new(&[8]);
    let mut transport = negotiated(&mut common);
    let mut config = Config(vec![0; 0x1000], 0);
    let reads = common.reads;
    let mut bytes = [0_u8; 4];
    for offset in [0x0FFD, 0x1000, u32::MAX] {
        assert_eq!(
            transport.read_device_config(&mut common, &mut config, offset, &mut bytes),
            Err(Error::Order)
        );
    }
    assert_eq!((common.reads, config.1), (reads, 0));
    // Dernière plage valide.
    assert!(
        transport
            .read_device_config(&mut common, &mut config, 0x0FFC, &mut bytes)
            .is_ok()
    );
    // Avant la négociation : refusé.
    let mut early = reset(&mut common);
    assert_eq!(
        early.read_device_config(&mut common, &mut config, 0, &mut bytes),
        Err(Error::Order)
    );
}

#[test]
fn interrupt_status_bits_are_decoded() {
    let mut isr = Config(vec![0b0000_0011], 0);
    assert_eq!(
        read_isr(&mut isr),
        Isr {
            queue: true,
            config: true
        }
    );
    let mut isr = Config(vec![0b1111_1100], 0);
    assert_eq!(
        read_isr(&mut isr),
        Isr {
            queue: false,
            config: false
        }
    );
    assert_eq!(isr.1, 1);
}

// --- Fuzzing ----------------------------------------------------------------

/// Registres qui répondent n'importe quoi, souvent une valeur plausible.
struct Hostile<'a> {
    rng: &'a mut XorShift,
    reads: usize,
    writes: usize,
}

impl Hostile<'_> {
    fn value(&mut self) -> u32 {
        self.reads += 1;
        match self.rng.below(8) {
            0 => 0,
            1 => 1,
            2 => 1 << self.rng.below(17),
            3 => 0xFFFF_FFFF,
            4 => 0x0B,
            5 => 0x0F,
            _ => self.rng.next_u32(),
        }
    }
}

impl Registers for Hostile<'_> {
    fn read8(&mut self, _: u32) -> u8 {
        self.value() as u8
    }
    fn read16(&mut self, _: u32) -> u16 {
        self.value() as u16
    }
    fn read32(&mut self, _: u32) -> u32 {
        if self.rng.chance(1, 2) {
            self.reads += 1;
            // Moitié haute plausible : VERSION_1.
            1 | self.rng.next_u32() & 0x7
        } else {
            self.value()
        }
    }
    fn write8(&mut self, offset: u32, _: u8) {
        assert_eq!(offset, 20);
        self.writes += 1;
    }
    fn write16(&mut self, offset: u32, _: u16) {
        assert!(offset < 56);
        self.writes += 1;
    }
    fn write32(&mut self, offset: u32, _: u32) {
        assert!(offset < 56);
        self.writes += 1;
    }
}

#[test]
fn fuzz_transport_survives_registers_that_answer_anything() {
    let locations = locations();
    campaign("virtio-transport", |rng| {
        let mut transport = Transport::new(&locations);
        let mut config_rng = XorShift::new(rng.next_u64());
        let mut common = Hostile {
            rng,
            reads: 0,
            writes: 0,
        };
        for _ in 0..40 {
            let (reads, writes) = (common.reads, common.writes);
            let failed = transport.is_failed();
            let choice = common.rng.below(9);
            let mut reset = false;
            let outcome: Result<(), Error> = match choice {
                0 => {
                    reset = true;
                    transport.begin_reset(&mut common);
                    Ok(())
                }
                1 => transport.poll_reset(&mut common).map(|_| ()),
                2 => {
                    let wanted = common.rng.next_u64() & features::DEVICE_BITS;
                    transport
                        .negotiate(&mut common, Features::from_bits(wanted))
                        .map(|accepted| {
                            let bits = accepted.bits();
                            assert_eq!(bits & !(wanted | features::SUPPORTED_TRANSPORT), 0);
                            assert_ne!(bits & features::VERSION_1, 0);
                        })
                }
                3 => {
                    let index = common.rng.next_u16();
                    transport.queue_max_size(&mut common, index).map(|size| {
                        assert!(size.is_power_of_two() && size <= 0x8000);
                        assert!(index < transport.queue_count());
                    })
                }
                4 => {
                    let index = common.rng.below(4) as u16;
                    let size = 1 << common.rng.below(16);
                    transport
                        .enable_queue(&mut common, index, size, ADDRESSES, 2)
                        .map(|notify| {
                            // Le registre de notification tient dans la zone.
                            assert!(notify + 2 <= locations.notify.length);
                        })
                }
                5 => transport.set_config_vector(&mut common, 1),
                6 => transport.driver_ok(&mut common),
                7 => transport.check(&mut common),
                _ => {
                    let mut device = Hostile {
                        rng: &mut config_rng,
                        reads: 0,
                        writes: 0,
                    };
                    let mut bytes = [0_u8; 24];
                    let offset = common.rng.below(0x1100) as u32;
                    transport.read_device_config(&mut common, &mut device, offset, &mut bytes)
                }
            };
            // Chaque opération est bornée : une négociation, la pose
            // d'une file, ou huit relectures de génération.
            assert!(common.reads - reads <= 2 * MAX_CONFIG_RETRIES as usize);
            assert!(common.writes - writes <= 12);
            if failed && !reset {
                // En échec : plus aucun accès, tout est refusé.
                assert_eq!(outcome, Err(Error::Failed));
                assert_eq!((common.reads, common.writes), (reads, writes));
            }
            if matches!(outcome, Err(Error::Order)) {
                assert_eq!((common.reads, common.writes), (reads, writes));
            }
        }
    });
}

#[test]
fn fuzz_located_structures_always_fit_their_bar() {
    campaign("virtio-localisation", |rng| {
        let mut sim = Sim::endpoint();
        sim.memory32(1, 0xFEB0_0000, 0x1000, false);
        sim.memory64(4, 0xFE00_0000, 1 << (6 + rng.below(12)));
        if rng.chance(1, 4) {
            sim.io(0, 0xC000, 0xFFFF_FFE0);
        }
        let mut offset = 0x40_u8;
        for _ in 0..rng.below(8) {
            let kind = match rng.below(6) {
                0 => rng.byte(),
                n => n as u8,
            };
            let mut body = body(
                kind,
                match rng.below(4) {
                    0 => rng.byte(),
                    1 => 1,
                    2 => 0,
                    _ => 4,
                },
                if rng.chance(1, 4) {
                    rng.next_u32()
                } else {
                    rng.below(0x1000) as u32 & !3
                },
                if rng.chance(1, 4) {
                    rng.next_u32()
                } else {
                    rng.below(0x1000) as u32
                },
                (kind == 2 || rng.chance(1, 8)).then(|| rng.next_u32()),
            );
            if rng.chance(1, 8) {
                body[0] = rng.byte();
            }
            let step = 4 + (body.len() as u8).div_ceil(4) * 4;
            if u16::from(offset) + u16::from(step) > 0xE0 {
                break;
            }
            sim.capability(offset, 0x09, &body);
            offset += step;
        }
        if rng.chance(1, 2) {
            sim.msix(
                0xE0,
                1 + rng.below(64) as u16,
                (1, rng.below(0x100) as u32 & !7),
                (1, 0x800),
            );
        }
        let Ok(function) = inspect(&mut sim) else {
            return;
        };
        let writes = sim.writes.len();
        let found = locate(&mut sim, &function);
        assert_eq!(sim.writes.len(), writes);
        let Ok(locations) = found else {
            return;
        };
        let mut regions = vec![locations.common, locations.notify, locations.isr];
        regions.extend(locations.device);
        for region in regions {
            let bar = function.bars[usize::from(region.bar)].unwrap();
            assert_ne!(bar.kind, BarKind::Io);
            assert!(u64::from(region.offset) + u64::from(region.length) <= bar.size);
            if let Some(msix) = function.msix {
                let table = u64::from(msix.table_size) * 16;
                let disjoint = |start: u64, bytes: u64| {
                    u64::from(region.offset) >= start + bytes
                        || start >= u64::from(region.offset) + u64::from(region.length)
                };
                if msix.table.bar == region.bar {
                    assert!(disjoint(u64::from(msix.table.offset), table));
                }
                if msix.pending.bar == region.bar {
                    let bytes = u64::from(msix.table_size).div_ceil(64) * 8;
                    assert!(disjoint(u64::from(msix.pending.offset), bytes));
                }
            }
        }
        assert!(locations.common.length >= 56);
        assert_eq!(locations.common.offset % 4, 0);
        assert!(locations.notify.length >= 2);
        assert!(locations.isr.length >= 1);
    });
}

// --- Contre les en-têtes publiés de Linux -----------------------------------

use quartz_banc::norme::{constant, field, size};

/// Les décalages que le périphérique simulé de ce fichier reconnaît (il
/// panique sur tout autre) sont ceux de `struct virtio_pci_common_cfg` :
/// le transport, qui passe ses tests contre lui, lit et écrit donc aux
/// places de la norme.
#[test]
fn register_offsets_are_those_of_the_published_header() {
    let expected = [
        ("device_feature_select", 0, 4),
        ("device_feature", 4, 4),
        ("guest_feature_select", 8, 4),
        ("guest_feature", 12, 4),
        ("msix_config", 16, 2),
        ("num_queues", 18, 2),
        ("device_status", 20, 1),
        ("config_generation", 21, 1),
        ("queue_select", 22, 2),
        ("queue_size", 24, 2),
        ("queue_msix_vector", 26, 2),
        ("queue_enable", 28, 2),
        ("queue_notify_off", 30, 2),
        ("queue_desc_lo", 32, 4),
        ("queue_desc_hi", 36, 4),
        ("queue_avail_lo", 40, 4),
        ("queue_avail_hi", 44, 4),
        ("queue_used_lo", 48, 4),
        ("queue_used_hi", 52, 4),
    ];
    for (name, offset, width) in expected {
        assert_eq!(
            field(&format!("virtio_pci_common_cfg.{name}")),
            (offset, width),
            "{name}"
        );
    }
    assert_eq!(size("virtio_pci_common_cfg"), 56);
}

/// Même chose pour les capacités : `body` et `modern` de ce fichier posent
/// les champs aux places de `struct virtio_pci_cap`.
#[test]
fn capability_layout_and_types_are_those_of_the_published_header() {
    for (name, offset, width) in [
        ("cap_len", 2, 1),
        ("cfg_type", 3, 1),
        ("bar", 4, 1),
        ("offset", 8, 4),
        ("length", 12, 4),
    ] {
        assert_eq!(
            field(&format!("virtio_pci_cap.{name}")),
            (offset, width),
            "{name}"
        );
    }
    assert_eq!(size("virtio_pci_cap"), 16);
    assert_eq!(size("virtio_pci_notify_cap"), 20);
    assert_eq!(
        field("virtio_pci_notify_cap.notify_off_multiplier"),
        (16, 4)
    );
    // Types employés par `modern` : commune 1, notification 2, état 3,
    // périphérique 4.
    assert_eq!(constant("VIRTIO_PCI_CAP_COMMON_CFG"), 1);
    assert_eq!(constant("VIRTIO_PCI_CAP_NOTIFY_CFG"), 2);
    assert_eq!(constant("VIRTIO_PCI_CAP_ISR_CFG"), 3);
    assert_eq!(constant("VIRTIO_PCI_CAP_DEVICE_CFG"), 4);
}

#[test]
fn status_and_feature_bits_are_those_of_the_published_header() {
    use quartz_virtio::transport::{
        STATUS_ACKNOWLEDGE, STATUS_DRIVER, STATUS_DRIVER_OK, STATUS_FEATURES_OK,
    };
    for (name, value) in [
        ("VIRTIO_CONFIG_S_ACKNOWLEDGE", STATUS_ACKNOWLEDGE),
        ("VIRTIO_CONFIG_S_DRIVER", STATUS_DRIVER),
        ("VIRTIO_CONFIG_S_DRIVER_OK", STATUS_DRIVER_OK),
        ("VIRTIO_CONFIG_S_FEATURES_OK", STATUS_FEATURES_OK),
        ("VIRTIO_CONFIG_S_NEEDS_RESET", STATUS_NEEDS_RESET),
        ("VIRTIO_CONFIG_S_FAILED", STATUS_FAILED),
    ] {
        assert_eq!(constant(name), u64::from(value), "{name}");
    }
    for (name, bit) in [
        ("VIRTIO_RING_F_INDIRECT_DESC", features::INDIRECT_DESC),
        ("VIRTIO_RING_F_EVENT_IDX", features::EVENT_IDX),
        ("VIRTIO_F_VERSION_1", features::VERSION_1),
        ("VIRTIO_F_ACCESS_PLATFORM", features::ACCESS_PLATFORM),
        ("VIRTIO_F_RING_PACKED", features::RING_PACKED),
    ] {
        assert_eq!(1_u64 << constant(name), bit, "{name}");
    }
    // Les bits du transport de la norme sont tous hors de ceux qu'un pilote
    // de périphérique peut demander.
    for name in [
        "VIRTIO_F_NOTIFY_ON_EMPTY",
        "VIRTIO_F_ANY_LAYOUT",
        "VIRTIO_F_IN_ORDER",
        "VIRTIO_F_ORDER_PLATFORM",
        "VIRTIO_F_SR_IOV",
        "VIRTIO_F_NOTIFICATION_DATA",
        "VIRTIO_F_NOTIF_CONFIG_DATA",
        "VIRTIO_F_RING_RESET",
        "VIRTIO_F_ADMIN_VQ",
    ] {
        assert_eq!(features::DEVICE_BITS & 1 << constant(name), 0, "{name}");
    }
}
