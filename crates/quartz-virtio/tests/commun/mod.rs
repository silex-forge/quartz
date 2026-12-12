//! Mémoire partagée et périphérique simulés pour la file virtio.
//!
//! Le périphérique a deux visages : honnête (`take`, `complete`), pour
//! vérifier ce que le pilote écrit ; adversaire (`push_used`,
//! `set_used_index`, `scribble`…), pour écrire n'importe quoi dans la zone
//! partagée.
#![allow(dead_code)]

use quartz_virtio::{Fault, Layout, RingMemory};

/// Zone partagée de la file : des octets, bornes vérifiées.
pub struct Memory {
    pub bytes: Vec<u8>,
    /// Refuse tout accès (fenêtre retirée).
    pub failing: bool,
    /// Nombre d'écritures du pilote.
    pub stores: usize,
}

impl Memory {
    pub fn new(layout: &Layout) -> Self {
        // Des octets non nuls : la file doit tout initialiser elle-même.
        Self {
            bytes: vec![0xA5; layout.bytes() as usize],
            failing: false,
            stores: 0,
        }
    }

    fn range(&self, offset: u32, len: usize) -> Result<std::ops::Range<usize>, Fault> {
        let start = offset as usize;
        let end = start.checked_add(len).ok_or(Fault)?;
        if self.failing || end > self.bytes.len() {
            Err(Fault)
        } else {
            Ok(start..end)
        }
    }

    pub fn u16_at(&self, offset: u32) -> u16 {
        let at = offset as usize;
        u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]])
    }

    pub fn u32_at(&self, offset: u32) -> u32 {
        let at = offset as usize;
        u32::from_le_bytes(self.bytes[at..at + 4].try_into().unwrap())
    }

    pub fn u64_at(&self, offset: u32) -> u64 {
        let at = offset as usize;
        u64::from_le_bytes(self.bytes[at..at + 8].try_into().unwrap())
    }

    pub fn put(&mut self, offset: u32, bytes: &[u8]) {
        let at = offset as usize;
        self.bytes[at..at + bytes.len()].copy_from_slice(bytes);
    }
}

impl RingMemory for Memory {
    fn load(&self, offset: u32, bytes: &mut [u8]) -> Result<(), Fault> {
        let range = self.range(offset, bytes.len())?;
        bytes.copy_from_slice(&self.bytes[range]);
        Ok(())
    }

    fn store(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Fault> {
        let range = self.range(offset, bytes.len())?;
        self.bytes[range].copy_from_slice(bytes);
        self.stores += 1;
        Ok(())
    }
}

/// Un tampon vu par le périphérique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub address: u64,
    pub len: u32,
    pub writable: bool,
}

/// Une chaîne prise dans l'anneau des tampons disponibles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub head: u16,
    /// Descripteurs de la chaîne, dans l'ordre.
    pub indices: Vec<u16>,
    pub buffers: Vec<Seen>,
}

/// Périphérique simulé.
pub struct Device {
    layout: Layout,
    /// Prochaine entrée à lire dans l'anneau des tampons disponibles.
    last_available: u16,
    /// Index de l'anneau des tampons utilisés, tel que le périphérique le
    /// tient.
    pub used_index: u16,
}

impl Device {
    pub fn new(layout: &Layout) -> Self {
        Self {
            layout: *layout,
            last_available: 0,
            used_index: 0,
        }
    }

    fn size(&self) -> u32 {
        u32::from(self.layout.size())
    }

    // --- Lecture de ce que le pilote a écrit ---

    pub fn available_flags(&self, memory: &Memory) -> u16 {
        memory.u16_at(self.layout.available())
    }

    pub fn available_index(&self, memory: &Memory) -> u16 {
        memory.u16_at(self.layout.available() + 2)
    }

    /// `used_event` : dernier mot de l'anneau des tampons disponibles.
    pub fn used_event(&self, memory: &Memory) -> u16 {
        memory.u16_at(self.layout.available() + 4 + 2 * self.size())
    }

    /// Périphérique honnête : prend la chaîne suivante et la suit dans la
    /// table des descripteurs, en vérifiant sa forme.
    pub fn take(&mut self, memory: &Memory) -> Option<Request> {
        if self.last_available == self.available_index(memory) {
            return None;
        }
        let slot = u32::from(self.last_available) % self.size();
        self.last_available = self.last_available.wrapping_add(1);
        let head = memory.u16_at(self.layout.available() + 4 + 2 * slot);
        assert!(u32::from(head) < self.size(), "tête hors de la file");
        let mut buffers = Vec::new();
        let mut indices = Vec::new();
        let mut index = head;
        loop {
            assert!(buffers.len() < self.size() as usize, "chaîne qui boucle");
            let at = self.layout.descriptors() + 16 * u32::from(index);
            let flags = memory.u16_at(at + 12);
            assert_eq!(flags & !0b11, 0, "drapeau inconnu");
            indices.push(index);
            buffers.push(Seen {
                address: memory.u64_at(at),
                len: memory.u32_at(at + 8),
                writable: flags & 2 != 0,
            });
            if flags & 1 == 0 {
                break;
            }
            index = memory.u16_at(at + 14);
            assert!(
                u32::from(index) < self.size(),
                "descripteur suivant hors de la file"
            );
        }
        Some(Request {
            head,
            indices,
            buffers,
        })
    }

    // --- Écriture, honnête ou non ---

    /// Pose une entrée dans l'anneau des tampons utilisés et publie l'index.
    pub fn push_used(&mut self, memory: &mut Memory, id: u32, len: u32) {
        let slot = u32::from(self.used_index) % self.size();
        let at = self.layout.used() + 4 + 8 * slot;
        memory.put(at, &id.to_le_bytes());
        memory.put(at + 4, &len.to_le_bytes());
        self.set_used_index(memory, self.used_index.wrapping_add(1));
    }

    /// Périphérique honnête : rend une chaîne.
    pub fn complete(&mut self, memory: &mut Memory, head: u16, written: u32) {
        self.push_used(memory, u32::from(head), written);
    }

    /// Publie un index quelconque.
    pub fn set_used_index(&mut self, memory: &mut Memory, index: u16) {
        self.used_index = index;
        memory.put(self.layout.used() + 2, &index.to_le_bytes());
    }

    pub fn set_used_flags(&self, memory: &mut Memory, flags: u16) {
        memory.put(self.layout.used(), &flags.to_le_bytes());
    }

    /// `avail_event` : dernier mot de l'anneau des tampons utilisés.
    pub fn set_available_event(&self, memory: &mut Memory, index: u16) {
        memory.put(
            self.layout.used() + 4 + 8 * self.size(),
            &index.to_le_bytes(),
        );
    }

    /// Écrase la table des descripteurs.
    pub fn scribble_descriptors(&self, memory: &mut Memory, mut byte: impl FnMut() -> u8) {
        let start = self.layout.descriptors() as usize;
        let end = self.layout.available() as usize;
        memory.bytes[start..end]
            .iter_mut()
            .for_each(|b| *b = byte());
    }

    /// Écrase l'anneau des tampons disponibles (drapeaux, index, entrées).
    pub fn scribble_available(&self, memory: &mut Memory, mut byte: impl FnMut() -> u8) {
        let start = self.layout.available() as usize;
        let end = self.layout.used() as usize;
        memory.bytes[start..end]
            .iter_mut()
            .for_each(|b| *b = byte());
    }
}
