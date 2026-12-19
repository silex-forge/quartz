//! Les deux files de virtio-gpu, côté pilote.
//!
//! [`Control`] tient la file de contrôle : chaque commande occupe une case
//! de la zone des commandes ([`SLOT_BYTES`] octets : la commande, puis la
//! place de sa réponse) et part en une chaîne de deux tampons, trois pour
//! `Attach` (la liste des pages, dans une zone à part). Plusieurs commandes
//! peuvent être en vol ; chacune revient avec sa réponse, vérifiée contre
//! ce qu'elle attend.
//!
//! [`Cursor`] tient la file du curseur : une commande par case, lue par le
//! périphérique, sans réponse.
//!
//! Au premier mensonge (tête inconnue, réponse trop courte ou d'un autre
//! type, barrière perdue) la file est cassée et refuse tout. Un refus du
//! périphérique (`ERR_*`) est rendu tel quel : la file reste saine.

use quartz_virtio::{Buffer, Fault, Queue, RingMemory};

use crate::command::{
    Command, ENTRY_BYTES, Expect, MAX_COMMAND_BYTES, MAX_RESPONSE_BYTES, Malformed, Refusal, Reply,
    decode,
};

/// Octets d'une case de la file de contrôle.
pub const SLOT_BYTES: u32 = 2048;
/// Décalage de la réponse dans sa case.
pub const RESPONSE_OFFSET: u32 = 512;
/// Cases de la file de contrôle, au plus.
pub const MAX_SLOTS: usize = 32;
/// [`MAX_SLOTS`], en `u32`.
const MAX_SLOTS_U32: u32 = 32;
const _: () = assert!(MAX_SLOTS_U32 as usize == MAX_SLOTS);
/// Octets d'une case de la file du curseur.
pub const CURSOR_SLOT_BYTES: u32 = 64;

const _: () = assert!(MAX_COMMAND_BYTES <= RESPONSE_OFFSET as usize);
const _: () = assert!(RESPONSE_OFFSET as usize + MAX_RESPONSE_BYTES <= SLOT_BYTES as usize);

/// Échec d'une file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// La file ou une zone partagée a refusé : la file est cassée.
    Queue(quartz_virtio::Error),
    /// Le périphérique ment : la file est cassée.
    Device,
    /// La file est cassée : elle refuse tout.
    Broken,
    /// La liste des pages est vide ou ne tient pas dans `u32`.
    Entries,
}

/// Ce qu'une case attend de sa réponse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pending {
    expect: Expect,
    fence: Option<u64>,
}

/// Un retour de la file de contrôle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done {
    /// Type de la commande faite.
    pub kind: u32,
    /// La réponse, ou le refus du périphérique.
    pub outcome: Result<Reply, Refusal>,
}

/// La file de contrôle d'au plus `N` descripteurs.
#[derive(Debug, Clone)]
pub struct Control<const N: usize> {
    queue: Queue<N>,
    area: u64,
    slots: u32,
    free: u32,
    pending: [Option<(Pending, u32)>; MAX_SLOTS],
    slot_of_head: [u8; N],
    broken: bool,
}

impl<const N: usize> Control<N> {
    /// File de contrôle sur `queue` (déjà initialisée) ; la zone des cases
    /// est à l'adresse `area` pour le périphérique. Une commande prend
    /// trois descripteurs au plus : `size / 3` cases, au plus
    /// [`MAX_SLOTS`].
    #[must_use]
    pub fn new(queue: Queue<N>, area: u64) -> Self {
        let slots = (u32::from(queue.size()) / 3).min(MAX_SLOTS_U32);
        let free = match 1_u32.checked_shl(slots) {
            Some(bit) => bit.wrapping_sub(1),
            None => u32::MAX,
        };
        Self {
            queue,
            area,
            slots,
            free,
            pending: [None; MAX_SLOTS],
            slot_of_head: [0; N],
            broken: false,
        }
    }

    /// Octets de la zone des cases.
    #[must_use]
    pub const fn area_bytes(&self) -> u32 {
        self.slots.saturating_mul(SLOT_BYTES)
    }

    /// Cases de la file.
    #[must_use]
    pub const fn slots(&self) -> u32 {
        self.slots
    }

    /// Commandes en vol.
    #[must_use]
    pub const fn in_flight(&self) -> u32 {
        self.slots.saturating_sub(self.free.count_ones())
    }

    /// La file est-elle cassée ?
    #[must_use]
    pub const fn is_broken(&self) -> bool {
        self.broken
    }

    fn fail(&mut self, error: Error) -> Error {
        self.broken = true;
        error
    }

    /// Met `command` en file, avec la barrière `fence`. Pour
    /// [`Command::Attach`], `entries` donne l'adresse et la longueur de la
    /// liste des pages (déjà écrite par l'appelant). `Ok(false)` : toutes
    /// les cases sont en vol, rien n'est envoyé.
    ///
    /// # Errors
    ///
    /// [`Error::Entries`] : liste des pages vide ou absente pour `Attach`.
    /// [`Error::Queue`] : la file est cassée. [`Error::Broken`].
    pub fn submit(
        &mut self,
        ring: &mut impl RingMemory,
        area: &mut impl RingMemory,
        command: &Command,
        fence: Option<u64>,
        entries: Option<(u64, u32)>,
    ) -> Result<bool, Error> {
        if self.broken {
            return Err(Error::Broken);
        }
        let list = match (command, entries) {
            (Command::Attach { entries: count, .. }, Some((address, len))) => {
                let wanted = u64::from(*count).saturating_mul(ENTRY_BYTES as u64);
                if *count == 0 || u64::from(len) != wanted {
                    return Err(Error::Entries);
                }
                Some(Buffer {
                    address,
                    len,
                    writable: false,
                })
            }
            (Command::Attach { .. }, None) => return Err(Error::Entries),
            _ => None,
        };
        if self.free == 0 {
            return Ok(false);
        }
        let slot = self.free.trailing_zeros();
        let start = slot.saturating_mul(SLOT_BYTES);
        let mut bytes = [0_u8; MAX_COMMAND_BYTES];
        let Some(len) = command.encode(fence, &mut bytes) else {
            return Err(self.fail(Error::Device));
        };
        let encoded = bytes.get(..len).unwrap_or(&[]);
        if area.store(start, encoded) == Err(Fault) {
            return Err(self.fail(Error::Queue(quartz_virtio::Error::Memory)));
        }
        let expect = command.expects();
        let request = Buffer {
            address: self.area.saturating_add(u64::from(start)),
            len: u32::try_from(len).unwrap_or(0),
            writable: false,
        };
        let response = Buffer {
            address: self
                .area
                .saturating_add(u64::from(start.saturating_add(RESPONSE_OFFSET))),
            len: u32::try_from(expect.bytes()).unwrap_or(0),
            writable: true,
        };
        let added = match list {
            Some(list) => self.queue.add(ring, &[request, list, response]),
            None => self.queue.add(ring, &[request, response]),
        };
        let head = match added {
            Ok(head) => head,
            Err(error) => return Err(self.fail(Error::Queue(error))),
        };
        if let Some(entry) = self.slot_of_head.get_mut(usize::from(head.index())) {
            *entry = u8::try_from(slot.saturating_add(1)).unwrap_or(0);
        }
        if let Some(pending) = self.pending.get_mut(slot as usize) {
            *pending = Some((Pending { expect, fence }, command.kind()));
        }
        self.free &= !1_u32.checked_shl(slot).unwrap_or(0);
        Ok(true)
    }

    /// Reprend une commande faite, s'il y en a une, et rend sa réponse
    /// vérifiée.
    ///
    /// # Errors
    ///
    /// [`Error::Device`] : réponse fausse. [`Error::Queue`] : la file est
    /// cassée. [`Error::Broken`].
    pub fn complete(
        &mut self,
        ring: &mut impl RingMemory,
        area: &impl RingMemory,
    ) -> Result<Option<Done>, Error> {
        if self.broken {
            return Err(Error::Broken);
        }
        let completion = match self.queue.pop(ring) {
            Ok(Some(completion)) => completion,
            Ok(None) => return Ok(None),
            Err(error) => return Err(self.fail(Error::Queue(error))),
        };
        let slot = match self
            .slot_of_head
            .get_mut(usize::from(completion.head.index()))
        {
            Some(entry) if *entry != 0 => {
                let slot = u32::from(entry.saturating_sub(1));
                *entry = 0;
                slot
            }
            // Inatteignable : la file ne rend que des têtes soumises.
            _ => return Err(self.fail(Error::Device)),
        };
        let Some((pending, kind)) = self.pending.get_mut(slot as usize).and_then(Option::take)
        else {
            return Err(self.fail(Error::Device));
        };
        self.free |= 1_u32.checked_shl(slot).unwrap_or(0);
        let written = usize::try_from(completion.written).unwrap_or(usize::MAX);
        let mut response = [0_u8; MAX_RESPONSE_BYTES];
        let Some(read) = response.get_mut(..written.min(pending.expect.bytes())) else {
            return Err(self.fail(Error::Device));
        };
        let at = slot
            .saturating_mul(SLOT_BYTES)
            .saturating_add(RESPONSE_OFFSET);
        if area.load(at, read) == Err(Fault) {
            return Err(self.fail(Error::Queue(quartz_virtio::Error::Memory)));
        }
        match decode(read, pending.expect, pending.fence) {
            Ok(outcome) => Ok(Some(Done { kind, outcome })),
            Err(Malformed) => Err(self.fail(Error::Device)),
        }
    }

    /// Faut-il prévenir le périphérique ?
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : la file est cassée. [`Error::Broken`].
    pub fn needs_notification(&mut self, ring: &mut impl RingMemory) -> Result<bool, Error> {
        if self.broken {
            return Err(Error::Broken);
        }
        match self.queue.needs_notification(ring) {
            Ok(needed) => Ok(needed),
            Err(error) => Err(self.fail(Error::Queue(error))),
        }
    }
}

/// La file du curseur d'au plus `N` descripteurs : une case de
/// [`CURSOR_SLOT_BYTES`] octets par descripteur, au plus 32.
#[derive(Debug, Clone)]
pub struct Cursor<const N: usize> {
    queue: Queue<N>,
    area: u64,
    free: u32,
    slots: u32,
    slot_of_head: [u8; N],
    broken: bool,
}

impl<const N: usize> Cursor<N> {
    /// File du curseur sur `queue` (déjà initialisée) ; la zone des cases
    /// est à l'adresse `area` pour le périphérique.
    #[must_use]
    pub fn new(queue: Queue<N>, area: u64) -> Self {
        let slots = u32::from(queue.size()).min(32);
        let free = match 1_u32.checked_shl(slots) {
            Some(bit) => bit.wrapping_sub(1),
            None => u32::MAX,
        };
        Self {
            queue,
            area,
            free,
            slots,
            slot_of_head: [0; N],
            broken: false,
        }
    }

    /// Octets de la zone des cases.
    #[must_use]
    pub const fn area_bytes(&self) -> u32 {
        self.slots.saturating_mul(CURSOR_SLOT_BYTES)
    }

    /// La file est-elle cassée ?
    #[must_use]
    pub const fn is_broken(&self) -> bool {
        self.broken
    }

    fn fail(&mut self, error: Error) -> Error {
        self.broken = true;
        error
    }

    /// Reprend les cases que le périphérique a lues.
    ///
    /// # Errors
    ///
    /// [`Error::Device`], [`Error::Queue`] : la file est cassée.
    /// [`Error::Broken`].
    pub fn reclaim(&mut self, ring: &mut impl RingMemory) -> Result<(), Error> {
        if self.broken {
            return Err(Error::Broken);
        }
        loop {
            let completion = match self.queue.pop(ring) {
                Ok(Some(completion)) => completion,
                Ok(None) => return Ok(()),
                Err(error) => return Err(self.fail(Error::Queue(error))),
            };
            match self
                .slot_of_head
                .get_mut(usize::from(completion.head.index()))
            {
                Some(entry) if *entry != 0 => {
                    let slot = u32::from(entry.saturating_sub(1));
                    *entry = 0;
                    self.free |= 1_u32.checked_shl(slot).unwrap_or(0);
                }
                _ => return Err(self.fail(Error::Device)),
            }
        }
    }

    /// Met en file une commande du curseur (`UpdateCursor` ou
    /// `MoveCursor`). `Ok(false)` : toutes les cases sont en vol.
    ///
    /// # Errors
    ///
    /// [`Error::Device`] : ce n'est pas une commande du curseur (refusée,
    /// la file reste saine). [`Error::Queue`] : la file est cassée.
    /// [`Error::Broken`].
    pub fn submit(
        &mut self,
        ring: &mut impl RingMemory,
        area: &mut impl RingMemory,
        command: &Command,
    ) -> Result<bool, Error> {
        self.reclaim(ring)?;
        if !matches!(
            command,
            Command::UpdateCursor { .. } | Command::MoveCursor { .. }
        ) {
            return Err(Error::Device);
        }
        if self.free == 0 {
            return Ok(false);
        }
        let slot = self.free.trailing_zeros();
        let start = slot.saturating_mul(CURSOR_SLOT_BYTES);
        let mut bytes = [0_u8; MAX_COMMAND_BYTES];
        let len = command.encode(None, &mut bytes).unwrap_or(0);
        if area.store(start, bytes.get(..len).unwrap_or(&[])) == Err(Fault) {
            return Err(self.fail(Error::Queue(quartz_virtio::Error::Memory)));
        }
        let buffer = Buffer {
            address: self.area.saturating_add(u64::from(start)),
            len: u32::try_from(len).unwrap_or(0),
            writable: false,
        };
        let head = match self.queue.add(ring, &[buffer]) {
            Ok(head) => head,
            Err(error) => return Err(self.fail(Error::Queue(error))),
        };
        if let Some(entry) = self.slot_of_head.get_mut(usize::from(head.index())) {
            *entry = u8::try_from(slot.saturating_add(1)).unwrap_or(0);
        }
        self.free &= !1_u32.checked_shl(slot).unwrap_or(0);
        Ok(true)
    }

    /// Faut-il prévenir le périphérique ?
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : la file est cassée. [`Error::Broken`].
    pub fn needs_notification(&mut self, ring: &mut impl RingMemory) -> Result<bool, Error> {
        if self.broken {
            return Err(Error::Broken);
        }
        match self.queue.needs_notification(ring) {
            Ok(needed) => Ok(needed),
            Err(error) => Err(self.fail(Error::Queue(error))),
        }
    }
}
