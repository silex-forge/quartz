//! Logique pure de virtio-net : trames Ethernet reçues et émises sur deux
//! files de [`quartz_virtio`], face à un périphérique hostile.
//!
//! Cette crate ne fait aucune entrée-sortie. Trois pièces :
//!
//! - [`Config`] lit l'adresse de la carte et l'état du lien dans la
//!   configuration du périphérique ;
//! - [`Receiver`] tient la file de réception : il offre des tampons d'une
//!   case ([`SLOT_BYTES`]), reprend ceux que le périphérique a remplis,
//!   copie la trame une fois et rend le tampon ;
//! - [`Transmitter`] tient la file d'émission : chaque trame est copiée,
//!   derrière un en-tête nul, dans une case libre de sa zone.
//!
//! Seules les fonctionnalités [`WANTED`] sont demandées : ni sommes de
//! contrôle déléguées, ni segmentation, ni tampons fusionnés ; l'en-tête
//! de 12 octets reste donc nul à l'émission et ignoré à la réception.
//! Une longueur annoncée impossible casse la file ; une trame trop courte
//! est seulement perdue et comptée.
//!
//! Aucune allocation.
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

use quartz_virtio::features::Features;
use quartz_virtio::{Buffer, Fault, Queue, RingMemory};
use quartz_wire::discreet::Masked;

/// Fonctionnalité : l'adresse de la carte est dans la configuration.
pub const FEATURE_MAC: u64 = 1 << 5;
/// Fonctionnalité : l'état du lien est dans la configuration.
pub const FEATURE_STATUS: u64 = 1 << 16;
/// Fonctionnalités que ce pilote demande.
pub const WANTED: Features = Features::from_bits(FEATURE_MAC | FEATURE_STATUS);

/// Octets de la configuration lus par [`Config::parse`] : adresse, état.
pub const CONFIG_BYTES: usize = 8;
/// Octets de l'en-tête qui précède chaque trame (`virtio_net_hdr_v1`).
pub const HEADER_BYTES: u32 = 12;
/// Octets d'une trame au plus : en-tête Ethernet et 1500 octets de charge,
/// sans somme de contrôle finale.
pub const MAX_FRAME: u32 = 1514;
/// Octets d'une trame au moins : l'en-tête Ethernet.
pub const MIN_FRAME: u32 = 14;
/// Octets d'une case : en-tête et trame la plus longue, arrondis à 64.
pub const SLOT_BYTES: u32 = 1536;

const LINK_UP: u16 = 1;

/// Configuration refusée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    /// Le périphérique ne donne pas d'adresse.
    NoAddress,
    /// L'adresse donnée est nulle ou de groupe.
    BadAddress,
}

/// Ce que dit la configuration du périphérique.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Config {
    mac: [u8; 6],
    link_up: bool,
}

/// L'adresse à moitié : une sortie `Debug` finit au journal (0.39.2).
impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("mac", &Masked::of(self.mac))
            .field("link_up", &self.link_up)
            .finish()
    }
}

impl Config {
    /// Lit les [`CONFIG_BYTES`] premiers octets de la configuration, avec
    /// les fonctionnalités négociées.
    ///
    /// # Errors
    ///
    /// [`ConfigError`] : pas d'adresse, ou une adresse inutilisable.
    pub fn parse(bytes: &[u8; CONFIG_BYTES], features: Features) -> Result<Self, ConfigError> {
        if features.bits() & FEATURE_MAC == 0 {
            return Err(ConfigError::NoAddress);
        }
        let [m0, m1, m2, m3, m4, m5, s0, s1] = *bytes;
        let mac = [m0, m1, m2, m3, m4, m5];
        if mac == [0; 6] || m0 & 1 != 0 {
            return Err(ConfigError::BadAddress);
        }
        let link_up =
            features.bits() & FEATURE_STATUS == 0 || u16::from_le_bytes([s0, s1]) & LINK_UP != 0;
        Ok(Self { mac, link_up })
    }

    /// Adresse de la carte.
    #[must_use]
    pub const fn mac(&self) -> [u8; 6] {
        self.mac
    }

    /// Le lien est-il établi ?
    #[must_use]
    pub const fn link_up(&self) -> bool {
        self.link_up
    }
}

/// Raison d'un échec d'une file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// La file ou la zone partagée a refusé : la file est cassée.
    Queue(quartz_virtio::Error),
    /// Le périphérique a annoncé une longueur impossible : la file est
    /// cassée.
    Device,
    /// La file est cassée : elle refuse tout jusqu'à sa reconstruction.
    Broken,
    /// Trame à émettre plus courte que [`MIN_FRAME`] ou plus longue que
    /// [`MAX_FRAME`] : refusée, la file reste saine.
    Frame,
    /// La trame reçue ne tient pas dans la sortie donnée : elle est
    /// perdue, la file reste saine.
    Output,
}

/// Ce qui est commun aux deux files : la file, sa zone de cases, la case
/// de chaque tête en vol.
#[derive(Debug, Clone)]
struct Slots<const N: usize> {
    queue: Queue<N>,
    area: u64,
    /// Pour chaque tête, la case qu'elle porte plus un ; zéro si la tête
    /// n'est pas en vol.
    slot_of_head: [u16; N],
    broken: bool,
}

impl<const N: usize> Slots<N> {
    const fn new(queue: Queue<N>, area: u64) -> Self {
        Self {
            queue,
            area,
            slot_of_head: [0; N],
            broken: false,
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

    fn queue_error(&mut self, error: quartz_virtio::Error) -> Error {
        self.fail(Error::Queue(error))
    }

    fn offset(slot: u16) -> u32 {
        u32::from(slot).saturating_mul(SLOT_BYTES)
    }

    /// Confie au périphérique la case `slot`, `len` octets.
    fn offer(
        &mut self,
        ring: &mut impl RingMemory,
        slot: u16,
        len: u32,
        writable: bool,
    ) -> Result<(), Error> {
        let buffer = Buffer {
            address: self.area.saturating_add(u64::from(Self::offset(slot))),
            len,
            writable,
        };
        let head = match self.queue.add(ring, &[buffer]) {
            Ok(head) => head,
            Err(error) => return Err(self.queue_error(error)),
        };
        if let Some(entry) = self.slot_of_head.get_mut(usize::from(head.index())) {
            *entry = slot.saturating_add(1);
        }
        Ok(())
    }

    /// Reprend une tête rendue : sa case et la longueur annoncée.
    fn pop(&mut self, ring: &mut impl RingMemory) -> Result<Option<(u16, u32)>, Error> {
        let completion = match self.queue.pop(ring) {
            Ok(Some(completion)) => completion,
            Ok(None) => return Ok(None),
            Err(error) => return Err(self.queue_error(error)),
        };
        match self
            .slot_of_head
            .get_mut(usize::from(completion.head.index()))
        {
            Some(entry) if *entry != 0 => {
                let slot = entry.saturating_sub(1);
                *entry = 0;
                Ok(Some((slot, completion.written)))
            }
            // Inatteignable : la file ne rend que des têtes soumises.
            _ => Err(self.fail(Error::Device)),
        }
    }

    fn needs_notification(&mut self, ring: &mut impl RingMemory) -> Result<bool, Error> {
        self.alive()?;
        match self.queue.needs_notification(ring) {
            Ok(needed) => Ok(needed),
            Err(error) => Err(self.queue_error(error)),
        }
    }

    fn set_interrupts(&mut self, ring: &mut impl RingMemory, enabled: bool) -> Result<(), Error> {
        self.alive()?;
        match self.queue.set_interrupts(ring, enabled) {
            Ok(()) => Ok(()),
            Err(error) => Err(self.queue_error(error)),
        }
    }

    fn size(&self) -> u16 {
        self.queue.size()
    }
}

/// Octets de la zone de cases d'une file de `N` têtes.
fn area_bytes<const N: usize>() -> u32 {
    u32::try_from(N)
        .unwrap_or(u32::MAX)
        .saturating_mul(SLOT_BYTES)
}

/// File de réception d'au plus `N` tampons.
#[derive(Debug, Clone)]
pub struct Receiver<const N: usize> {
    slots: Slots<N>,
    dropped: u64,
}

impl<const N: usize> Receiver<N> {
    /// File de réception sur `queue` (déjà initialisée), dont la zone des
    /// cases est à l'adresse `area` pour le périphérique.
    #[must_use]
    pub const fn new(queue: Queue<N>, area: u64) -> Self {
        Self {
            slots: Slots::new(queue, area),
            dropped: 0,
        }
    }

    /// Octets de la zone des cases.
    #[must_use]
    pub fn area_bytes() -> u32 {
        area_bytes::<N>()
    }

    /// La file est-elle cassée ?
    #[must_use]
    pub const fn is_broken(&self) -> bool {
        self.slots.broken
    }

    /// Trames trop courtes ou trop longues pour la sortie, perdues.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Offre au périphérique toutes les cases. À appeler une fois, avant
    /// la mise en service.
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : la file est cassée. [`Error::Broken`].
    pub fn fill(&mut self, ring: &mut impl RingMemory) -> Result<(), Error> {
        self.slots.alive()?;
        for slot in 0..self.slots.size() {
            if self.slots.queue.free() == 0 {
                break;
            }
            self.slots.offer(ring, slot, SLOT_BYTES, true)?;
        }
        Ok(())
    }

    /// Faut-il prévenir le périphérique des cases rendues ?
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : la file est cassée. [`Error::Broken`].
    pub fn needs_notification(&mut self, ring: &mut impl RingMemory) -> Result<bool, Error> {
        self.slots.needs_notification(ring)
    }

    /// Demande ou suspend les interruptions de la file.
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : la file est cassée. [`Error::Broken`].
    pub fn set_interrupts(
        &mut self,
        ring: &mut impl RingMemory,
        enabled: bool,
    ) -> Result<(), Error> {
        self.slots.set_interrupts(ring, enabled)
    }

    /// Reprend une trame, s'il y en a une, et la copie dans `out` ; rend
    /// sa longueur. La case est rendue au périphérique. Une trame trop
    /// courte est perdue et la suivante est prise. À appeler en boucle
    /// jusqu'à `None`.
    ///
    /// # Errors
    ///
    /// [`Error::Queue`], [`Error::Device`] : la file est cassée.
    /// [`Error::Output`] : la trame ne tenait pas dans `out`, elle est
    /// perdue. [`Error::Broken`].
    pub fn next(
        &mut self,
        ring: &mut impl RingMemory,
        area: &impl RingMemory,
        out: &mut [u8],
    ) -> Result<Option<usize>, Error> {
        self.slots.alive()?;
        loop {
            let Some((slot, written)) = self.slots.pop(ring)? else {
                return Ok(None);
            };
            if !(HEADER_BYTES..=SLOT_BYTES).contains(&written) {
                return Err(self.slots.fail(Error::Device));
            }
            let len = written.saturating_sub(HEADER_BYTES);
            if !(MIN_FRAME..=MAX_FRAME).contains(&len) {
                self.dropped = self.dropped.saturating_add(1);
                self.slots.offer(ring, slot, SLOT_BYTES, true)?;
                continue;
            }
            let len = usize::try_from(len).unwrap_or(usize::MAX);
            let copied = match out.get_mut(..len) {
                Some(target) => {
                    let start = Slots::<N>::offset(slot).saturating_add(HEADER_BYTES);
                    if area.load(start, target) == Err(Fault) {
                        return Err(self.slots.queue_error(quartz_virtio::Error::Memory));
                    }
                    Ok(Some(len))
                }
                None => {
                    self.dropped = self.dropped.saturating_add(1);
                    Err(Error::Output)
                }
            };
            self.slots.offer(ring, slot, SLOT_BYTES, true)?;
            return copied;
        }
    }
}

/// File d'émission d'au plus `N` trames en vol.
#[derive(Debug, Clone)]
pub struct Transmitter<const N: usize> {
    slots: Slots<N>,
    /// Cases libres, un bit chacune.
    free: u128,
}

impl<const N: usize> Transmitter<N> {
    /// File d'émission sur `queue` (déjà initialisée), dont la zone des
    /// cases est à l'adresse `area` pour le périphérique. Au plus 128
    /// cases servent.
    #[must_use]
    pub fn new(queue: Queue<N>, area: u64) -> Self {
        let count = u32::from(queue.size()).min(128);
        let free = match 1_u128.checked_shl(count) {
            Some(bit) => bit.wrapping_sub(1),
            None => u128::MAX,
        };
        Self {
            slots: Slots::new(queue, area),
            free,
        }
    }

    /// Octets de la zone des cases.
    #[must_use]
    pub fn area_bytes() -> u32 {
        area_bytes::<N>()
    }

    /// La file est-elle cassée ?
    #[must_use]
    pub const fn is_broken(&self) -> bool {
        self.slots.broken
    }

    /// Reprend les cases des trames que le périphérique a envoyées.
    ///
    /// # Errors
    ///
    /// [`Error::Queue`], [`Error::Device`] : la file est cassée.
    /// [`Error::Broken`].
    pub fn reclaim(&mut self, ring: &mut impl RingMemory) -> Result<(), Error> {
        self.slots.alive()?;
        while let Some((slot, _)) = self.slots.pop(ring)? {
            self.free |= 1_u128.checked_shl(u32::from(slot)).unwrap_or(0);
        }
        Ok(())
    }

    /// Met `frame` en file. `Ok(false)` : toutes les cases sont en vol,
    /// rien n'est envoyé. Demander ensuite
    /// [`Transmitter::needs_notification`].
    ///
    /// # Errors
    ///
    /// [`Error::Frame`] : taille impossible, refusée. [`Error::Queue`],
    /// [`Error::Device`] : la file est cassée. [`Error::Broken`].
    pub fn send(
        &mut self,
        ring: &mut impl RingMemory,
        area: &mut impl RingMemory,
        frame: &[u8],
    ) -> Result<bool, Error> {
        self.reclaim(ring)?;
        let len = u32::try_from(frame.len()).unwrap_or(u32::MAX);
        if !(MIN_FRAME..=MAX_FRAME).contains(&len) {
            return Err(Error::Frame);
        }
        if self.free == 0 {
            return Ok(false);
        }
        let slot = self.free.trailing_zeros();
        let start = Slots::<N>::offset(u16::try_from(slot).unwrap_or(u16::MAX));
        let header = [0_u8; 12];
        if area.store(start, &header) == Err(Fault)
            || area.store(start.saturating_add(HEADER_BYTES), frame) == Err(Fault)
        {
            return Err(self.slots.queue_error(quartz_virtio::Error::Memory));
        }
        self.slots.offer(
            ring,
            u16::try_from(slot).unwrap_or(u16::MAX),
            HEADER_BYTES.saturating_add(len),
            false,
        )?;
        self.free &= !1_u128.checked_shl(slot).unwrap_or(0);
        Ok(true)
    }

    /// Faut-il prévenir le périphérique des trames mises en file ?
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : la file est cassée. [`Error::Broken`].
    pub fn needs_notification(&mut self, ring: &mut impl RingMemory) -> Result<bool, Error> {
        self.slots.needs_notification(ring)
    }

    /// Demande ou suspend les interruptions de la file.
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : la file est cassée. [`Error::Broken`].
    pub fn set_interrupts(
        &mut self,
        ring: &mut impl RingMemory,
        enabled: bool,
    ) -> Result<(), Error> {
        self.slots.set_interrupts(ring, enabled)
    }
}
