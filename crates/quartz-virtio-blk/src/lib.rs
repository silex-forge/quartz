//! Logique pure de virtio-blk : requêtes de lecture, d'écriture et de
//! vidage sur une file de [`quartz_virtio`], face à un périphérique
//! hostile.
//!
//! Cette crate ne fait aucune entrée-sortie. Le processus pilote lit la
//! configuration du périphérique par le transport, la fait vérifier
//! ([`Config::parse`]), puis soumet des requêtes ([`Disk::submit`]) et
//! reprend leurs résultats ([`Disk::complete`]).
//!
//! **Requêtes regroupées** : soumettre ne prévient pas le périphérique. Le
//! pilote soumet tout un lot, puis demande une seule fois
//! [`Disk::needs_notification`] ; de même il reprend tous les résultats
//! d'une interruption en boucle.
//!
//! Ce que dit le périphérique ne pilote rien sans être vérifié :
//!
//! - la capacité et la taille de bloc sont bornées à la lecture ; une
//!   requête qui sort de la capacité est refusée ici, sans être envoyée ;
//! - une requête rendue doit avoir été soumise (garanti par la file), avec
//!   exactement la longueur attendue : toutes les données et l'octet d'état
//!   pour une lecture, l'octet d'état seul sinon ;
//! - l'octet d'état est lu une fois, par copie ; il est effacé avant la
//!   soumission, si bien qu'un périphérique qui ne l'écrit pas est vu ;
//!   une valeur inconnue est un mensonge ;
//! - au premier mensonge le disque est cassé ([`Error::Broken`] ensuite) :
//!   le pilote sort en échec, son superviseur le relance.
//!
//! Aucune allocation : `N` requêtes au plus en vol, dans des tableaux.
//! L'en-tête et l'octet d'état de chaque requête vivent dans une zone
//! partagée à part, de [`Disk::area_bytes`] octets, que le pilote alloue
//! dans sa mémoire DMA et réalise par [`RingMemory`]. Les données sont les
//! pages du client, déjà en adresses vues du périphérique.
#![no_std]
#![forbid(unsafe_code)]

use quartz_virtio::features::Features;
use quartz_virtio::{Buffer, Fault, Queue, RingMemory};

/// Taille d'un secteur de virtio-blk, en octets.
pub const SECTOR_BYTES: u32 = 512;

/// Périphérique en lecture seule.
pub const FEATURE_READ_ONLY: u64 = 1 << 5;
/// La taille de bloc est dans la configuration.
pub const FEATURE_BLOCK_SIZE: u64 = 1 << 6;
/// Le vidage du cache est pris en charge.
pub const FEATURE_FLUSH: u64 = 1 << 9;

/// Fonctionnalités que ce pilote demande.
pub const WANTED: Features =
    Features::from_bits(FEATURE_READ_ONLY | FEATURE_BLOCK_SIZE | FEATURE_FLUSH);

/// Octets de la configuration lus par [`Config::parse`].
pub const CONFIG_BYTES: usize = 24;

/// Segments de données au plus par requête.
pub const MAX_SEGMENTS: usize = 16;

/// Octets de données au plus par requête.
pub const MAX_REQUEST_BYTES: u32 = 4 << 20;

/// Octets de la zone partagée réservés à chaque requête : 16 d'en-tête,
/// 1 d'état, alignés.
const SLOT_BYTES: u32 = 32;
const HEADER_BYTES: u32 = 16;

const TYPE_IN: u32 = 0;
const TYPE_OUT: u32 = 1;
const TYPE_FLUSH: u32 = 4;

const STATUS_OK: u8 = 0;
const STATUS_IO_ERROR: u8 = 1;
const STATUS_UNSUPPORTED: u8 = 2;
/// Valeur posée avant la soumission : aucun état de la norme.
const STATUS_UNWRITTEN: u8 = 0xFF;

/// Raison du refus d'une configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    /// Capacité dont la taille en octets ne tient pas dans 64 bits.
    Capacity,
    /// Taille de bloc qui n'est pas une puissance de deux entre 512 et
    /// 65 536.
    BlockSize,
}

/// Configuration vérifiée d'un disque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    capacity: u64,
    block_size: u32,
    read_only: bool,
    flush: bool,
}

impl Config {
    /// Vérifie les 24 premiers octets de la configuration du
    /// périphérique, d'après les fonctionnalités acceptées.
    ///
    /// # Errors
    ///
    /// [`ConfigError`] : le périphérique est refusé.
    pub fn parse(bytes: &[u8; CONFIG_BYTES], features: Features) -> Result<Self, ConfigError> {
        let [c0, c1, c2, c3, c4, c5, c6, c7, .., b0, b1, b2, b3] = *bytes;
        let capacity = u64::from_le_bytes([c0, c1, c2, c3, c4, c5, c6, c7]);
        if capacity.checked_mul(u64::from(SECTOR_BYTES)).is_none() {
            return Err(ConfigError::Capacity);
        }
        let block_size = if features.has(FEATURE_BLOCK_SIZE) {
            u32::from_le_bytes([b0, b1, b2, b3])
        } else {
            SECTOR_BYTES
        };
        if !block_size.is_power_of_two() || !(SECTOR_BYTES..=65_536).contains(&block_size) {
            return Err(ConfigError::BlockSize);
        }
        Ok(Self {
            capacity,
            block_size,
            read_only: features.has(FEATURE_READ_ONLY),
            flush: features.has(FEATURE_FLUSH),
        })
    }

    /// Capacité, en secteurs de 512 octets.
    #[must_use]
    pub const fn capacity(&self) -> u64 {
        self.capacity
    }

    /// Taille de bloc logique, en octets : une indication pour le client.
    #[must_use]
    pub const fn block_size(&self) -> u32 {
        self.block_size
    }

    /// Le disque refuse-t-il les écritures ?
    #[must_use]
    pub const fn read_only(&self) -> bool {
        self.read_only
    }

    /// Le vidage du cache est-il pris en charge ?
    #[must_use]
    pub const fn flush(&self) -> bool {
        self.flush
    }
}

/// Opération d'une requête.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// Lire des secteurs.
    Read,
    /// Écrire des secteurs.
    Write,
    /// Faire écrire le cache du périphérique.
    Flush,
}

/// Un segment de données : une plage de mémoire du client, en adresse vue
/// du périphérique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    /// Adresse vue du périphérique.
    pub address: u64,
    /// Longueur en octets, non nulle.
    pub len: u32,
}

/// Une requête à soumettre. Elle vient d'un client : tout y est vérifié.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// Opération.
    pub operation: Operation,
    /// Premier secteur (ignoré pour un vidage).
    pub sector: u64,
    /// Données : un nombre entier de secteurs en tout, vide pour un vidage.
    pub data: &'a [Segment],
}

/// Jeton d'une requête en vol : il revient avec son résultat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ticket(u16);

impl Ticket {
    /// Numéro de la requête, inférieur à `N`.
    #[must_use]
    pub const fn index(self) -> u16 {
        self.0
    }
}

/// État rendu par le périphérique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Fait.
    Ok,
    /// Erreur d'entrée-sortie.
    IoError,
    /// Opération non prise en charge.
    Unsupported,
}

/// Résultat d'une requête.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done {
    /// La requête.
    pub ticket: Ticket,
    /// Son état. Les données lues restent une donnée hostile.
    pub status: Status,
}

/// Raison d'un refus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Lecture ou écriture sans donnée, vidage avec données, segment nul,
    /// trop de segments, ou trop d'octets. Rien n'est soumis.
    Shape,
    /// Longueur qui n'est pas un nombre entier de secteurs. Rien n'est
    /// soumis.
    Alignment,
    /// Requête qui sort de la capacité. Rien n'est soumis.
    Range,
    /// Écriture sur un disque en lecture seule. Rien n'est soumis.
    ReadOnly,
    /// Vidage que le périphérique ne prend pas en charge. Rien n'est
    /// soumis.
    Unsupported,
    /// Plus de place : `N` requêtes en vol, ou file pleine. Rien n'est
    /// soumis ; reprendre des résultats d'abord.
    Busy,
    /// La file ou la zone partagée a refusé : le disque est cassé.
    Queue(quartz_virtio::Error),
    /// Le périphérique a menti : longueur rendue fausse, ou octet d'état
    /// absent ou inconnu. Le disque est cassé.
    Device,
    /// Le disque est cassé : il refuse tout jusqu'à sa reconstruction.
    Broken,
}

/// Une requête en vol.
#[derive(Debug, Clone, Copy)]
struct Flight {
    /// Octets que le périphérique doit dire avoir écrits.
    expected: u32,
    /// Tête de la chaîne dans la file.
    head: u16,
    busy: bool,
}

/// Disque virtio-blk d'au plus `N` requêtes en vol, sur une file d'au plus
/// `N` descripteurs.
#[derive(Debug, Clone)]
pub struct Disk<const N: usize> {
    queue: Queue<N>,
    config: Config,
    /// Adresse, vue du périphérique, de la zone des en-têtes.
    area: u64,
    flights: [Flight; N],
    broken: bool,
}

impl<const N: usize> Disk<N> {
    /// Disque sur la file `queue` (déjà initialisée et mise en service),
    /// de configuration `config`, dont la zone des en-têtes est à
    /// l'adresse `area` pour le périphérique.
    #[must_use]
    pub const fn new(queue: Queue<N>, config: Config, area: u64) -> Self {
        Self {
            queue,
            config,
            area,
            flights: [Flight {
                expected: 0,
                head: 0,
                busy: false,
            }; N],
            broken: false,
        }
    }

    /// Octets de la zone des en-têtes pour `N` requêtes.
    #[must_use]
    pub fn area_bytes() -> u32 {
        u32::try_from(N)
            .unwrap_or(u32::MAX)
            .saturating_mul(SLOT_BYTES)
    }

    /// Configuration du disque.
    #[must_use]
    pub const fn config(&self) -> Config {
        self.config
    }

    /// Requêtes en vol.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.flights.iter().filter(|flight| flight.busy).count()
    }

    /// Le disque est-il cassé ?
    #[must_use]
    pub const fn is_broken(&self) -> bool {
        self.broken
    }

    /// Soumet une requête, sans prévenir le périphérique : voir
    /// [`Disk::needs_notification`].
    ///
    /// # Errors
    ///
    /// [`Error::Shape`], [`Error::Alignment`], [`Error::Range`],
    /// [`Error::ReadOnly`], [`Error::Unsupported`], [`Error::Busy`] : rien
    /// n'est soumis. [`Error::Queue`] : le disque est cassé.
    /// [`Error::Broken`].
    pub fn submit(
        &mut self,
        ring: &mut impl RingMemory,
        area: &mut impl RingMemory,
        request: &Request<'_>,
    ) -> Result<Ticket, Error> {
        self.alive()?;
        let bytes = self.check(request)?;
        let Some((slot, index)) = (0_u16..)
            .zip(self.flights.iter())
            .find_map(|(index, flight)| (!flight.busy).then_some((u32::from(index), index)))
        else {
            return Err(Error::Busy);
        };
        let needed = request.data.len().saturating_add(2);
        if usize::from(self.queue.free()) < needed {
            return Err(Error::Busy);
        }

        let offset = slot.saturating_mul(SLOT_BYTES);
        let kind = match request.operation {
            Operation::Read => TYPE_IN,
            Operation::Write => TYPE_OUT,
            Operation::Flush => TYPE_FLUSH,
        };
        let sector = match request.operation {
            Operation::Flush => 0,
            _ => request.sector,
        };
        let mut header = [0_u8; HEADER_BYTES as usize];
        let (kind_bytes, rest) = header.split_at_mut(4);
        kind_bytes.copy_from_slice(&kind.to_le_bytes());
        let (_, sector_bytes) = rest.split_at_mut(4);
        sector_bytes.copy_from_slice(&sector.to_le_bytes());
        self.store(area, offset, &header)?;
        // L'état est effacé : le périphérique doit l'écrire.
        let status_at = offset.saturating_add(HEADER_BYTES);
        self.store(area, status_at, &[STATUS_UNWRITTEN])?;

        let base = self.area.saturating_add(u64::from(offset));
        let empty = Buffer {
            address: 0,
            len: 0,
            writable: false,
        };
        let mut chain = [empty; MAX_SEGMENTS + 2];
        let reading = request.operation == Operation::Read;
        let header_buffer = Buffer {
            address: base,
            len: HEADER_BYTES,
            writable: false,
        };
        let status_buffer = Buffer {
            address: base.saturating_add(u64::from(HEADER_BYTES)),
            len: 1,
            writable: true,
        };
        let data = request.data.iter().map(|segment| Buffer {
            address: segment.address,
            len: segment.len,
            writable: reading,
        });
        let buffers = core::iter::once(header_buffer)
            .chain(data)
            .chain(core::iter::once(status_buffer));
        for (slot, buffer) in chain.iter_mut().zip(buffers) {
            *slot = buffer;
        }
        let chain = chain.get(..needed).unwrap_or(&[]);
        let head = match self.queue.add(ring, chain) {
            Ok(head) => head,
            Err(error) => return Err(self.fail(Error::Queue(error))),
        };
        let expected = if reading { bytes.saturating_add(1) } else { 1 };
        if let Some(flight) = self.flights.get_mut(usize::from(index)) {
            *flight = Flight {
                expected,
                head: head.index(),
                busy: true,
            };
        }
        Ok(Ticket(index))
    }

    /// Faut-il prévenir le périphérique des requêtes soumises depuis la
    /// dernière demande ? À appeler une fois par lot.
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : le disque est cassé. [`Error::Broken`].
    pub fn needs_notification(&mut self, ring: &mut impl RingMemory) -> Result<bool, Error> {
        self.alive()?;
        match self.queue.needs_notification(ring) {
            Ok(needed) => Ok(needed),
            Err(error) => Err(self.fail(Error::Queue(error))),
        }
    }

    /// Demande ou suspend les interruptions de la file.
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : le disque est cassé. [`Error::Broken`].
    pub fn set_interrupts(
        &mut self,
        ring: &mut impl RingMemory,
        enabled: bool,
    ) -> Result<(), Error> {
        self.alive()?;
        match self.queue.set_interrupts(ring, enabled) {
            Ok(()) => Ok(()),
            Err(error) => Err(self.fail(Error::Queue(error))),
        }
    }

    /// Reprend le résultat d'une requête, s'il y en a un. À appeler en
    /// boucle jusqu'à `None`.
    ///
    /// # Errors
    ///
    /// [`Error::Queue`], [`Error::Device`] : le disque est cassé.
    /// [`Error::Broken`].
    pub fn complete(
        &mut self,
        ring: &mut impl RingMemory,
        area: &impl RingMemory,
    ) -> Result<Option<Done>, Error> {
        self.alive()?;
        let completion = match self.queue.pop(ring) {
            Ok(Some(completion)) => completion,
            Ok(None) => return Ok(None),
            Err(error) => return Err(self.fail(Error::Queue(error))),
        };
        let found = (0_u16..)
            .zip(self.flights.iter())
            .find_map(|(index, flight)| {
                (flight.busy && flight.head == completion.head.index()).then_some((index, *flight))
            });
        let Some((index, flight)) = found else {
            // Inatteignable : la file ne rend que des têtes soumises.
            return Err(self.fail(Error::Device));
        };
        // Une lecture courte, ou un état « non écrit », seraient pris pour
        // des données : la longueur doit être exacte.
        if completion.written != flight.expected {
            return Err(self.fail(Error::Device));
        }
        let offset = u32::from(index)
            .saturating_mul(SLOT_BYTES)
            .saturating_add(HEADER_BYTES);
        let mut status = [STATUS_UNWRITTEN];
        if area.load(offset, &mut status) == Err(Fault) {
            return Err(self.fail(Error::Queue(quartz_virtio::Error::Memory)));
        }
        let status = match status {
            [STATUS_OK] => Status::Ok,
            [STATUS_IO_ERROR] => Status::IoError,
            [STATUS_UNSUPPORTED] => Status::Unsupported,
            _ => return Err(self.fail(Error::Device)),
        };
        if let Some(flight) = self.flights.get_mut(usize::from(index)) {
            flight.busy = false;
        }
        Ok(Some(Done {
            ticket: Ticket(index),
            status,
        }))
    }

    /// Vérifie une requête ; rend ses octets de données.
    fn check(&self, request: &Request<'_>) -> Result<u32, Error> {
        let mut bytes = 0_u32;
        for segment in request.data {
            if segment.len == 0 {
                return Err(Error::Shape);
            }
            bytes = bytes.checked_add(segment.len).ok_or(Error::Shape)?;
        }
        if request.data.len() > MAX_SEGMENTS || bytes > MAX_REQUEST_BYTES {
            return Err(Error::Shape);
        }
        match request.operation {
            Operation::Flush => {
                if bytes != 0 {
                    return Err(Error::Shape);
                }
                if !self.config.flush {
                    return Err(Error::Unsupported);
                }
                return Ok(0);
            }
            Operation::Write if self.config.read_only => return Err(Error::ReadOnly),
            Operation::Read | Operation::Write => {}
        }
        if bytes == 0 {
            return Err(Error::Shape);
        }
        if !bytes.is_multiple_of(SECTOR_BYTES) {
            return Err(Error::Alignment);
        }
        let sectors = u64::from(bytes / SECTOR_BYTES);
        match request.sector.checked_add(sectors) {
            Some(end) if end <= self.config.capacity => Ok(bytes),
            _ => Err(Error::Range),
        }
    }

    fn alive(&self) -> Result<(), Error> {
        if self.broken {
            Err(Error::Broken)
        } else {
            Ok(())
        }
    }

    fn fail(&mut self, error: Error) -> Error {
        self.broken = true;
        error
    }

    fn store(
        &mut self,
        area: &mut impl RingMemory,
        offset: u32,
        bytes: &[u8],
    ) -> Result<(), Error> {
        area.store(offset, bytes)
            .map_err(|Fault| self.fail(Error::Queue(quartz_virtio::Error::Memory)))
    }
}
