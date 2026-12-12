//! Fonction PCI simulée : 256 octets d'espace de configuration, avec le
//! comportement des BAR à l'écriture (seuls les bits d'adresse changent).
#![allow(dead_code)]

use quartz_pci::ConfigAccess;

/// Fonction simulée, honnête dans son comportement ; son contenu peut être
/// n'importe quoi.
pub struct Sim {
    /// Les 256 octets de l'espace de configuration.
    pub bytes: [u8; 256],
    /// Bits inscriptibles de chaque emplacement de BAR.
    pub masks: [u32; 6],
    /// Nombre de lectures servies.
    pub reads: usize,
    /// Écritures reçues, dans l'ordre.
    pub writes: Vec<(u16, u32)>,
    /// Décalage de la dernière capacité posée.
    last_capability: Option<u8>,
}

impl Sim {
    /// Fonction absente : tout se lit à un.
    pub fn absent() -> Self {
        Self {
            bytes: [0xFF; 256],
            masks: [0; 6],
            reads: 0,
            writes: Vec::new(),
            last_capability: None,
        }
    }

    /// Point final sans BAR ni capacité (identité d'un périphérique virtio).
    pub fn endpoint() -> Self {
        let mut sim = Self {
            bytes: [0; 256],
            ..Self::absent()
        };
        sim.set16(0x00, 0x1AF4);
        sim.set16(0x02, 0x1042);
        sim.set16(0x04, 0x0007);
        sim.bytes[0x08] = 0x01;
        sim.bytes[0x09] = 0x00;
        sim.bytes[0x0A] = 0x00;
        sim.bytes[0x0B] = 0x01;
        sim.set16(0x2C, 0x1AF4);
        sim.set16(0x2E, 0x0002);
        sim.bytes[0x3C] = 11;
        sim.bytes[0x3D] = 1;
        sim
    }

    /// Pont PCI-PCI.
    pub fn bridge(primary: u8, secondary: u8, subordinate: u8) -> Self {
        let mut sim = Self::endpoint();
        sim.bytes[0x0E] = 0x01;
        sim.bytes[0x0A] = 0x04;
        sim.bytes[0x0B] = 0x06;
        sim.bytes[0x18] = primary;
        sim.bytes[0x19] = secondary;
        sim.bytes[0x1A] = subordinate;
        sim
    }

    pub fn get16(&self, offset: usize) -> u16 {
        u16::from_le_bytes([self.bytes[offset], self.bytes[offset + 1]])
    }

    pub fn set16(&mut self, offset: usize, value: u16) {
        self.bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    pub fn get32(&self, offset: usize) -> u32 {
        u32::from_le_bytes(self.bytes[offset..offset + 4].try_into().unwrap())
    }

    pub fn set32(&mut self, offset: usize, value: u32) {
        self.bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// BAR mémoire de 32 bits.
    pub fn memory32(&mut self, slot: usize, address: u32, size: u32, prefetchable: bool) {
        self.masks[slot] = !(size - 1);
        self.set32(0x10 + 4 * slot, address | u32::from(prefetchable) << 3);
    }

    /// BAR mémoire de 64 bits (deux emplacements).
    pub fn memory64(&mut self, slot: usize, address: u64, size: u64) {
        let mask = !(size - 1);
        self.masks[slot] = mask as u32;
        self.masks[slot + 1] = (mask >> 32) as u32;
        self.set32(0x10 + 4 * slot, address as u32 | 0b100);
        self.set32(0x14 + 4 * slot, (address >> 32) as u32);
    }

    /// BAR de ports ; `masque` choisit les bits inscriptibles.
    pub fn io(&mut self, slot: usize, address: u32, mask: u32) {
        self.masks[slot] = mask;
        self.set32(0x10 + 4 * slot, address | 1);
    }

    /// Pose une capacité à `offset` et la chaîne à la précédente.
    pub fn capability(&mut self, offset: u8, id: u8, body: &[u8]) {
        self.bytes[0x06] |= 0x10;
        match self.last_capability {
            None => self.bytes[0x34] = offset,
            Some(previous) => self.bytes[usize::from(previous) + 1] = offset,
        }
        let at = usize::from(offset);
        self.bytes[at] = id;
        self.bytes[at + 1] = 0;
        self.bytes[at + 2..at + 2 + body.len()].copy_from_slice(body);
        self.last_capability = Some(offset);
    }

    /// Capacité MSI-X : `entries` entrées, table et bits en attente.
    pub fn msix(&mut self, offset: u8, entries: u16, table: (u8, u32), pending: (u8, u32)) {
        let mut body = [0_u8; 10];
        body[0..2].copy_from_slice(&(entries - 1).to_le_bytes());
        body[2..6].copy_from_slice(&(table.1 | u32::from(table.0)).to_le_bytes());
        body[6..10].copy_from_slice(&(pending.1 | u32::from(pending.0)).to_le_bytes());
        self.capability(offset, 0x11, &body);
    }
}

impl ConfigAccess for Sim {
    fn read(&mut self, offset: u16) -> u32 {
        self.reads += 1;
        let at = usize::from(offset);
        if at % 4 != 0 || at + 4 > self.bytes.len() {
            return 0xFFFF_FFFF;
        }
        self.get32(at)
    }

    fn write(&mut self, offset: u16, value: u32) {
        self.writes.push((offset, value));
        let at = usize::from(offset);
        match at {
            0x04 => {
                // Commande inscriptible ; statut effacé par l'écriture d'un un.
                let status = self.get16(0x06) & !((value >> 16) as u16);
                self.set16(0x04, value as u16);
                self.set16(0x06, status);
            }
            0x10..=0x24 if at % 4 == 0 => {
                let mask = self.masks[(at - 0x10) / 4];
                let kept = self.get32(at) & !mask;
                self.set32(at, (value & mask) | kept);
            }
            _ => {}
        }
    }
}
