//! Ce que partagent les pilotes virtio sur PCI : les structures du
//! périphérique dans les registres projetés, des pages DMA vues comme une
//! zone partagée, la remise à zéro et la mise en service d'une file.
//!
//! Le gestionnaire de périphériques donne la place de chaque structure
//! (`quartz_wire::registry::virtio`), vérifiée contre les registres
//! annoncés ; la logique de la file vient de `quartz-virtio`.

use basalte_sys::spin_delay;
use quartz_virtio::transport::{self, Locations, QueueAddresses, Registers, Transport};
use quartz_virtio::{Fault, Layout, Queue, RingMemory};
use quartz_wire::registry::{self, VirtioLayout};

use crate::device::{Lasting, PAGE};

/// Attente entre deux lectures pendant la remise à zéro.
const PAUSE_NS: u64 = 100_000;

/// Une structure virtio dans les registres projetés.
#[derive(Debug, Clone, Copy)]
pub struct Mmio {
    region: Lasting,
    base: u64,
    length: u32,
}

impl Mmio {
    /// La plage `region` des registres projetés `registers`.
    #[must_use]
    pub const fn new(registers: Lasting, region: registry::Region) -> Self {
        Self {
            region: registers,
            base: region.offset as u64,
            length: region.length,
        }
    }

    fn at(&self, offset: u32, len: u32) -> Option<u64> {
        let end = offset.checked_add(len)?;
        (end <= self.length).then(|| self.base.saturating_add(u64::from(offset)))
    }
}

impl Registers for Mmio {
    fn read8(&mut self, offset: u32) -> u8 {
        self.at(offset, 1)
            .map_or(u8::MAX, |at| self.region.region().read8_exact(at))
    }

    fn read16(&mut self, offset: u32) -> u16 {
        self.at(offset, 2)
            .map_or(u16::MAX, |at| self.region.region().read16(at))
    }

    fn read32(&mut self, offset: u32) -> u32 {
        self.at(offset, 4)
            .map_or(u32::MAX, |at| self.region.region().read32(at))
    }

    fn write8(&mut self, offset: u32, value: u8) {
        if let Some(at) = self.at(offset, 1) {
            self.region.region().write8(at, value);
        }
    }

    fn write16(&mut self, offset: u32, value: u16) {
        if let Some(at) = self.at(offset, 2) {
            self.region.region().write16(at, value);
        }
    }

    fn write32(&mut self, offset: u32, value: u32) {
        if let Some(at) = self.at(offset, 4) {
            self.region.region().write32(at, value);
        }
    }
}

/// Des pages DMA vues comme une zone partagée avec le périphérique.
#[derive(Debug, Clone, Copy)]
pub struct Dma {
    region: Lasting,
    base: u64,
    bytes: u64,
}

impl Dma {
    /// Les `pages` pages de `region` à partir de `first_page`.
    #[must_use]
    pub const fn new(region: Lasting, first_page: u64, pages: u64) -> Self {
        Self {
            region,
            base: first_page.saturating_mul(PAGE),
            bytes: pages.saturating_mul(PAGE),
        }
    }

    fn at(&self, offset: u32, len: usize) -> Result<u64, Fault> {
        let end = u64::from(offset).checked_add(len as u64).ok_or(Fault)?;
        if end > self.bytes {
            return Err(Fault);
        }
        Ok(self.base.saturating_add(u64::from(offset)))
    }
}

impl RingMemory for Dma {
    fn load(&self, offset: u32, bytes: &mut [u8]) -> Result<(), Fault> {
        let at = self.at(offset, bytes.len())?;
        if self.region.region().load(at, bytes) {
            Ok(())
        } else {
            Err(Fault)
        }
    }

    fn store(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Fault> {
        let at = self.at(offset, bytes.len())?;
        if self.region.region().store(at, bytes) {
            Ok(())
        } else {
            Err(Fault)
        }
    }
}

/// Les places des structures, pour `quartz-virtio`.
#[must_use]
pub fn located(layout: &VirtioLayout) -> Locations {
    let region = |region: registry::Region| transport::Region {
        bar: 0,
        offset: region.offset,
        length: region.length,
    };
    Locations {
        common: region(layout.common),
        notify: region(layout.notify),
        notify_multiplier: layout.notify_multiplier,
        isr: region(layout.isr),
        device: layout.device.map(region),
    }
}

/// Remet le périphérique à zéro et attend qu'il le dise, borné ; faux
/// s'il ne le dit jamais.
pub fn reset(transport: &mut Transport, common: &mut Mmio) -> bool {
    transport.begin_reset(common);
    for _ in 0..transport::MAX_RESET_POLLS {
        match transport.poll_reset(common) {
            Ok(true) => return true,
            Ok(false) => {
                // Une attente refusée raccourcirait le délai : pas de
                // remise à zéro conclue trop tôt.
                if spin_delay(PAUSE_NS).is_err() {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    false
}

/// La plus grande puissance de deux d'au plus `wanted` et `max`.
#[must_use]
pub fn queue_size(wanted: usize, max: u16) -> Option<u16> {
    let limit = u16::try_from(wanted).unwrap_or(u16::MAX).min(max);
    (limit != 0).then(|| 1_u16 << (15_u32.saturating_sub(limit.leading_zeros())))
}

/// Une file à mettre en service : son numéro, la page de son anneau
/// parmi les pages DMA, et le vecteur MSI-X qui annonce ses retours
/// (`NO_VECTOR` : aucun, la file est relue).
#[derive(Clone, Copy, Debug)]
pub struct Slot {
    /// Le numéro de la file.
    pub index: u16,
    /// La page de son anneau parmi les pages DMA.
    pub ring_page: u64,
    /// Le vecteur MSI-X de ses retours, ou `NO_VECTOR`.
    pub vector: u16,
}

/// Met en service la file `slot`, anneau dans les pages DMA d'adresse
/// physique `physical`. Rend la file initialisée et son décalage de
/// notification.
pub fn enable<const N: usize>(
    transport: &mut Transport,
    common: &mut Mmio,
    ring: &mut Dma,
    physical: u64,
    slot: Slot,
    event_index: bool,
) -> Option<(Queue<N>, u32)> {
    let Slot {
        index,
        ring_page,
        vector,
    } = slot;
    let max = transport.queue_max_size(common, index).ok()?;
    let size = queue_size(N, max)?;
    let layout = Layout::new(size).ok()?;
    let mut queue = Queue::<N>::new(size, event_index).ok()?;
    queue.initialize(ring).ok()?;
    let base = physical.saturating_add(ring_page.saturating_mul(PAGE));
    let addresses = QueueAddresses {
        descriptors: base.saturating_add(u64::from(layout.descriptors())),
        driver: base.saturating_add(u64::from(layout.available())),
        device: base.saturating_add(u64::from(layout.used())),
    };
    let notify = transport
        .enable_queue(common, index, size, addresses, vector)
        .ok()?;
    Some((queue, notify))
}
