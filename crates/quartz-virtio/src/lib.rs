//! Logique pure de virtio : la file partagée (split virtqueue) de la norme
//! virtio 1.2, côté pilote.
//!
//! Cette crate ne fait aucune entrée-sortie : le processus pilote réalise
//! [`RingMemory`] sur la zone DMA de la file, donne au périphérique les
//! adresses des trois parties ([`Layout`]) et le prévient par son registre
//! de notification quand [`Queue::needs_notification`] le demande.
//!
//! Le périphérique est **hostile par défaut** : il peut écrire n'importe
//! quoi, n'importe quand, dans toute la zone partagée. Garanties, vérifiées
//! par les campagnes de `tests/fuzz.rs` :
//!
//! - aucune panique et **aucune allocation** : la file tient dans des
//!   tableaux dont la taille est choisie par le pilote à la compilation ;
//! - la liste libre, les chaînes et les index du pilote sont **privés** :
//!   rien n'est jamais relu de la table des descripteurs ni de l'anneau des
//!   tampons disponibles, que le périphérique peut écraser ;
//! - chaque valeur écrite par le périphérique est lue une fois, vérifiée,
//!   puis utilisée : l'index des tampons utilisés ne peut pas avancer plus
//!   que le nombre de chaînes en vol, un identifiant doit être la tête d'une
//!   chaîne en vol, une longueur ne peut pas dépasser les tampons
//!   inscriptibles de cette chaîne ;
//! - une tête n'est rendue qu'une fois ; au premier mensonge la file est
//!   **cassée** ([`Error::Broken`]) : elle refuse tout et n'écrit plus rien.
//!   Le pilote remet alors le périphérique à zéro, ou sort en échec.
//!
//! Hors de cette crate pour l'instant : les descripteurs indirects, la file
//! compacte (packed virtqueue) et le transport sur PCI. L'ordre des accès
//! vu par le périphérique (barrières mémoire) est l'affaire de la
//! réalisation de [`RingMemory`].
#![no_std]
#![forbid(unsafe_code)]

/// La zone partagée a refusé un accès (hors de la zone, fenêtre retirée).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fault;

/// Accès à la zone partagée d'une file, par copie.
///
/// Les décalages viennent du pilote seul, jamais du périphérique. Les
/// entiers y sont petit-boutistes. La réalisation fait des accès volatils
/// et place les barrières mémoire : une écriture est visible du
/// périphérique avant le retour de `store`.
pub trait RingMemory {
    /// Copie `bytes.len()` octets depuis le décalage `offset`.
    ///
    /// # Errors
    ///
    /// [`Fault`] si la plage sort de la zone.
    fn load(&self, offset: u32, bytes: &mut [u8]) -> Result<(), Fault>;

    /// Copie `bytes` vers le décalage `offset`.
    ///
    /// # Errors
    ///
    /// [`Fault`] si la plage sort de la zone.
    fn store(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Fault>;
}

/// Plus grande taille de file de la norme.
pub const MAX_QUEUE_SIZE: u16 = 32768;

const DESCRIPTOR_BYTES: u32 = 16;
/// Drapeau d'un descripteur : la chaîne continue.
const DESCRIPTOR_NEXT: u16 = 1;
/// Drapeau d'un descripteur : le périphérique écrit dans ce tampon.
const DESCRIPTOR_WRITE: u16 = 2;
/// Drapeau de l'anneau des tampons disponibles : pas d'interruption.
const AVAILABLE_NO_INTERRUPT: u16 = 1;
/// Drapeau de l'anneau des tampons utilisés : pas de notification.
const USED_NO_NOTIFY: u16 = 1;

/// Bloc de zéros pour l'initialisation de la zone.
const ZEROES: [u8; 64] = [0; 64];

/// Raison d'un refus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Taille de file qui n'est pas une puissance de deux entre 1 et
    /// [`MAX_QUEUE_SIZE`], ou qui dépasse la place réservée.
    Size,
    /// Chaîne vide. La file n'est pas touchée.
    Empty,
    /// Tampon de longueur nulle. La file n'est pas touchée.
    ZeroLength,
    /// Tampon lisible après un tampon inscriptible. La file n'est pas
    /// touchée.
    Order,
    /// Pas assez de descripteurs libres. La file n'est pas touchée.
    Full,
    /// La zone partagée a refusé un accès. La file est cassée.
    Memory,
    /// Le périphérique annonce plus de retours qu'il n'y a de chaînes en
    /// vol. La file est cassée.
    UsedIndex,
    /// Le périphérique rend un identifiant qui n'est pas la tête d'une
    /// chaîne en vol. La file est cassée.
    UsedId,
    /// Le périphérique dit avoir écrit plus que les tampons inscriptibles
    /// de la chaîne. La file est cassée.
    UsedLength,
    /// La file est cassée : elle refuse tout jusqu'à sa reconstruction.
    Broken,
}

/// Disposition d'une file dans sa zone partagée : table des descripteurs,
/// anneau des tampons disponibles, anneau des tampons utilisés.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    size: u16,
    available: u32,
    used: u32,
    len: u32,
}

impl Layout {
    /// Disposition d'une file de `size` descripteurs.
    ///
    /// # Errors
    ///
    /// [`Error::Size`] si `size` n'est pas une puissance de deux entre 1 et
    /// [`MAX_QUEUE_SIZE`].
    pub const fn new(size: u16) -> Result<Self, Error> {
        if !size.is_power_of_two() || size > MAX_QUEUE_SIZE {
            return Err(Error::Size);
        }
        // Au plus 32 768 descripteurs : aucun de ces calculs ne déborde de
        // 32 bits (la zone fait moins d'un mébioctet).
        let entries = size as u32;
        let available = entries.saturating_mul(DESCRIPTOR_BYTES);
        // Drapeaux, index, une entrée de 2 octets par descripteur,
        // `used_event` ; puis alignement sur 4 octets.
        let used = (available
            .saturating_add(entries.saturating_mul(2))
            .saturating_add(6)
            .saturating_add(3))
            & !3;
        // Drapeaux, index, une entrée de 8 octets par descripteur,
        // `avail_event`.
        let len = used
            .saturating_add(entries.saturating_mul(8))
            .saturating_add(6);
        Ok(Self {
            size,
            available,
            used,
            len,
        })
    }

    /// Nombre de descripteurs.
    #[must_use]
    pub const fn size(&self) -> u16 {
        self.size
    }

    /// Décalage de la table des descripteurs.
    #[must_use]
    pub const fn descriptors(&self) -> u32 {
        0
    }

    /// Décalage de l'anneau des tampons disponibles (écrit par le pilote).
    #[must_use]
    pub const fn available(&self) -> u32 {
        self.available
    }

    /// Décalage de l'anneau des tampons utilisés (écrit par le
    /// périphérique).
    #[must_use]
    pub const fn used(&self) -> u32 {
        self.used
    }

    /// Longueur de la zone, en octets.
    #[must_use]
    pub const fn bytes(&self) -> u32 {
        self.len
    }

    /// Décalage du descripteur `index`.
    const fn descriptor(&self, index: u16) -> u32 {
        (index as u32).saturating_mul(DESCRIPTOR_BYTES)
    }

    /// Décalage de l'entrée de l'anneau des tampons disponibles pour
    /// l'index `index`.
    const fn available_entry(&self, index: u16) -> u32 {
        self.available
            .saturating_add(4)
            .saturating_add((self.slot(index) as u32).saturating_mul(2))
    }

    /// Décalage de `used_event`, que le pilote écrit.
    const fn used_event(&self) -> u32 {
        self.available
            .saturating_add(4)
            .saturating_add((self.size as u32).saturating_mul(2))
    }

    /// Décalage de l'entrée de l'anneau des tampons utilisés pour l'index
    /// `index`.
    const fn used_entry(&self, index: u16) -> u32 {
        self.used
            .saturating_add(4)
            .saturating_add((self.slot(index) as u32).saturating_mul(8))
    }

    /// Décalage d'`avail_event`, que le périphérique écrit.
    const fn available_event(&self) -> u32 {
        self.used
            .saturating_add(4)
            .saturating_add((self.size as u32).saturating_mul(8))
    }

    /// Place d'un index dans un anneau : l'index modulo la taille, qui est
    /// une puissance de deux.
    const fn slot(&self, index: u16) -> u16 {
        index & self.size.wrapping_sub(1)
    }
}

/// Un tampon d'une chaîne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Buffer {
    /// Adresse vue par le périphérique (physique, ou traduite par l'IOMMU).
    pub address: u64,
    /// Longueur en octets, non nulle.
    pub len: u32,
    /// Le périphérique écrit dans ce tampon (sinon il le lit).
    pub writable: bool,
}

/// Tête d'une chaîne soumise : le jeton qui revient avec son retour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Head(u16);

impl Head {
    /// Indice du premier descripteur de la chaîne, inférieur à la taille de
    /// la file.
    #[must_use]
    pub const fn index(self) -> u16 {
        self.0
    }
}

/// Retour d'une chaîne par le périphérique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completion {
    /// La chaîne rendue.
    pub head: Head,
    /// Octets que le périphérique dit avoir écrits ; au plus la somme des
    /// tampons inscriptibles de la chaîne. Le contenu de ces tampons reste
    /// une donnée hostile.
    pub written: u32,
}

/// File partagée, côté pilote, d'au plus `N` descripteurs.
///
/// `N` est la place réservée à la compilation ; la taille négociée avec le
/// périphérique peut être plus petite.
#[derive(Debug, Clone)]
pub struct Queue<const N: usize> {
    layout: Layout,
    event_index: bool,
    /// Descripteur suivant : dans la liste libre, ou dans une chaîne en vol.
    next: [u16; N],
    /// Pour une tête en vol, le nombre de descripteurs de sa chaîne ; zéro
    /// pour tout autre descripteur.
    chain: [u16; N],
    /// Pour une tête en vol, la somme de ses tampons inscriptibles.
    capacity: [u64; N],
    free_head: u16,
    free: u16,
    in_flight: u16,
    /// Index de l'anneau des tampons disponibles, tenu en privé.
    available_index: u16,
    /// Index disponible à la dernière demande de notification.
    notified_index: u16,
    /// Prochain index à lire dans l'anneau des tampons utilisés.
    last_used: u16,
    interrupts: bool,
    broken: bool,
}

impl<const N: usize> Queue<N> {
    /// File de `size` descripteurs. `event_index` dit si la fonctionnalité
    /// `VIRTIO_F_EVENT_IDX` a été négociée.
    ///
    /// La zone partagée n'est pas touchée : appeler [`Queue::initialize`]
    /// avant de donner ses adresses au périphérique.
    ///
    /// # Errors
    ///
    /// [`Error::Size`] si `size` n'est pas une taille de file, ou dépasse
    /// `N`.
    pub fn new(size: u16, event_index: bool) -> Result<Self, Error> {
        let layout = Layout::new(size)?;
        if usize::from(size) > N {
            return Err(Error::Size);
        }
        let mut next = [0_u16; N];
        // Liste libre : chaque descripteur mène au suivant. Le dernier mène
        // à zéro, jamais suivi : `free` compte ce qui reste.
        for (index, entry) in (1..size).zip(next.iter_mut()) {
            *entry = index;
        }
        Ok(Self {
            layout,
            event_index,
            next,
            chain: [0; N],
            capacity: [0; N],
            free_head: 0,
            free: size,
            in_flight: 0,
            available_index: 0,
            notified_index: 0,
            last_used: 0,
            interrupts: true,
            broken: false,
        })
    }

    /// Disposition de la file dans sa zone.
    #[must_use]
    pub const fn layout(&self) -> Layout {
        self.layout
    }

    /// Taille de la file.
    #[must_use]
    pub const fn size(&self) -> u16 {
        self.layout.size
    }

    /// Descripteurs libres.
    #[must_use]
    pub const fn free(&self) -> u16 {
        self.free
    }

    /// Chaînes soumises et pas encore rendues.
    #[must_use]
    pub const fn in_flight(&self) -> u16 {
        self.in_flight
    }

    /// La file est-elle cassée ?
    #[must_use]
    pub const fn is_broken(&self) -> bool {
        self.broken
    }

    /// Met toute la zone partagée à zéro. À faire avant de donner ses
    /// adresses au périphérique.
    ///
    /// # Errors
    ///
    /// [`Error::Broken`], ou [`Error::Memory`] si la zone est trop courte.
    pub fn initialize(&mut self, memory: &mut impl RingMemory) -> Result<(), Error> {
        self.alive()?;
        let mut offset = 0_u32;
        while offset < self.layout.len {
            let rest = self.layout.len.saturating_sub(offset);
            let chunk = ZEROES
                .get(..usize::try_from(rest).unwrap_or(usize::MAX))
                .unwrap_or(&ZEROES);
            self.store(memory, offset, chunk)?;
            offset = offset.saturating_add(u32::try_from(chunk.len()).unwrap_or(u32::MAX));
        }
        Ok(())
    }

    /// Soumet une chaîne de tampons : les lisibles d'abord, puis les
    /// inscriptibles. Elle est publiée aussitôt ; demander ensuite
    /// [`Queue::needs_notification`].
    ///
    /// # Errors
    ///
    /// [`Error::Empty`], [`Error::ZeroLength`], [`Error::Order`] ou
    /// [`Error::Full`] : la file n'est pas touchée. [`Error::Memory`] : elle
    /// est cassée. [`Error::Broken`].
    pub fn add(&mut self, memory: &mut impl RingMemory, buffers: &[Buffer]) -> Result<Head, Error> {
        self.alive()?;
        let count = match u16::try_from(buffers.len()) {
            Ok(0) => return Err(Error::Empty),
            Ok(count) if count <= self.free => count,
            _ => return Err(Error::Full),
        };
        let mut capacity = 0_u64;
        let mut writing = false;
        for buffer in buffers {
            if buffer.len == 0 {
                return Err(Error::ZeroLength);
            }
            if writing && !buffer.writable {
                return Err(Error::Order);
            }
            writing = buffer.writable;
            if buffer.writable {
                capacity = capacity.saturating_add(u64::from(buffer.len));
            }
        }

        // Les descripteurs viennent de la liste libre privée ; chacun est
        // écrit en entier, lien compris.
        let head = self.free_head;
        let mut index = head;
        for (position, buffer) in buffers.iter().enumerate() {
            let following = self.link(index)?;
            let chained = position.saturating_add(1) < buffers.len();
            let chain_flag = if chained { DESCRIPTOR_NEXT } else { 0 };
            let write_flag = if buffer.writable { DESCRIPTOR_WRITE } else { 0 };
            let flags = chain_flag | write_flag;
            let mut descriptor = [0_u8; 16];
            let (address, rest) = descriptor.split_at_mut(8);
            address.copy_from_slice(&buffer.address.to_le_bytes());
            let (len, rest) = rest.split_at_mut(4);
            len.copy_from_slice(&buffer.len.to_le_bytes());
            let (flag_bytes, next_bytes) = rest.split_at_mut(2);
            flag_bytes.copy_from_slice(&flags.to_le_bytes());
            next_bytes.copy_from_slice(&if chained { following } else { 0 }.to_le_bytes());
            self.store(memory, self.layout.descriptor(index), &descriptor)?;
            index = following;
        }
        // `index` est le descripteur qui suit le dernier de la chaîne : la
        // nouvelle tête de la liste libre.
        self.free_head = index;
        self.free = self.free.saturating_sub(count);
        self.in_flight = self.in_flight.saturating_add(1);
        self.set_flight(head, count, capacity)?;

        // L'entrée d'abord, l'index ensuite : le périphérique ne voit la
        // chaîne qu'une fois l'index publié.
        self.store(
            memory,
            self.layout.available_entry(self.available_index),
            &head.to_le_bytes(),
        )?;
        self.available_index = self.available_index.wrapping_add(1);
        self.store(
            memory,
            self.layout.available.saturating_add(2),
            &self.available_index.to_le_bytes(),
        )?;
        Ok(Head(head))
    }

    /// Faut-il prévenir le périphérique des chaînes soumises depuis la
    /// dernière demande ?
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] (la file est cassée) ou [`Error::Broken`].
    pub fn needs_notification(&mut self, memory: &mut impl RingMemory) -> Result<bool, Error> {
        self.alive()?;
        let old = self.notified_index;
        let new = self.available_index;
        self.notified_index = new;
        if new == old {
            return Ok(false);
        }
        if self.event_index {
            // Le périphérique veut être prévenu quand l'index dépasse
            // `avail_event` : vrai si cette valeur a été franchie depuis la
            // dernière demande (arithmétique modulo 2¹⁶ de la norme).
            let event = self.load_u16(&*memory, self.layout.available_event())?;
            Ok(new.wrapping_sub(event).wrapping_sub(1) < new.wrapping_sub(old))
        } else {
            let flags = self.load_u16(&*memory, self.layout.used)?;
            Ok(flags & USED_NO_NOTIFY == 0)
        }
    }

    /// Demande ou suspend les interruptions du périphérique. C'est une
    /// indication : une interruption peut encore venir. Après les avoir
    /// redemandées, rappeler [`Queue::pop`] : un retour a pu arriver entre
    /// temps.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] (la file est cassée) ou [`Error::Broken`].
    pub fn set_interrupts(
        &mut self,
        memory: &mut impl RingMemory,
        enabled: bool,
    ) -> Result<(), Error> {
        self.alive()?;
        self.interrupts = enabled;
        if !self.event_index {
            let flags = if enabled { 0 } else { AVAILABLE_NO_INTERRUPT };
            self.store(memory, self.layout.available, &flags.to_le_bytes())
        } else if enabled {
            self.store(
                memory,
                self.layout.used_event(),
                &self.last_used.to_le_bytes(),
            )
        } else {
            // `used_event` reste en arrière : le périphérique ne le
            // franchira qu'après un tour complet de l'index.
            Ok(())
        }
    }

    /// Reprend une chaîne rendue par le périphérique, s'il y en a une.
    ///
    /// # Errors
    ///
    /// [`Error::UsedIndex`], [`Error::UsedId`], [`Error::UsedLength`] ou
    /// [`Error::Memory`] : la file est cassée. [`Error::Broken`].
    pub fn pop(&mut self, memory: &mut impl RingMemory) -> Result<Option<Completion>, Error> {
        self.alive()?;
        let used_index = self.load_u16(&*memory, self.layout.used.saturating_add(2))?;
        let pending = used_index.wrapping_sub(self.last_used);
        if pending == 0 {
            return Ok(None);
        }
        if pending > self.in_flight {
            return Err(self.fail(Error::UsedIndex));
        }
        let mut entry = [0_u8; 8];
        self.load(&*memory, self.layout.used_entry(self.last_used), &mut entry)?;
        let [id0, id1, id2, id3, len0, len1, len2, len3] = entry;
        let id = u32::from_le_bytes([id0, id1, id2, id3]);
        let written = u32::from_le_bytes([len0, len1, len2, len3]);
        // L'identifiant est un mot de 32 bits : tout entier, il doit être
        // la tête d'une chaîne en vol. Hors de la file, aucun descripteur
        // n'est une tête : `chain` y vaut zéro, ou n'existe pas.
        let Ok(head) = u16::try_from(id) else {
            return Err(self.fail(Error::UsedId));
        };
        let slot = usize::from(head);
        let (Some(&count), Some(&capacity)) = (self.chain.get(slot), self.capacity.get(slot))
        else {
            return Err(self.fail(Error::UsedId));
        };
        if count == 0 {
            return Err(self.fail(Error::UsedId));
        }
        if u64::from(written) > capacity {
            return Err(self.fail(Error::UsedLength));
        }

        // La chaîne retourne à la liste libre, suivie par les liens privés.
        let mut tail = head;
        for _ in 1..count {
            tail = self.link(tail)?;
        }
        if let Some(entry) = self.next.get_mut(usize::from(tail)) {
            *entry = self.free_head;
        }
        self.free_head = head;
        self.free = self.free.saturating_add(count);
        self.in_flight = self.in_flight.saturating_sub(1);
        self.set_flight(head, 0, 0)?;
        self.last_used = self.last_used.wrapping_add(1);
        if self.event_index && self.interrupts {
            self.store(
                memory,
                self.layout.used_event(),
                &self.last_used.to_le_bytes(),
            )?;
        }
        Ok(Some(Completion {
            head: Head(head),
            written,
        }))
    }

    fn alive(&self) -> Result<(), Error> {
        if self.broken {
            Err(Error::Broken)
        } else {
            Ok(())
        }
    }

    /// Casse la file et rend `error`.
    fn fail(&mut self, error: Error) -> Error {
        self.broken = true;
        error
    }

    /// Descripteur qui suit `index` dans les liens privés.
    fn link(&mut self, index: u16) -> Result<u16, Error> {
        match self.next.get(usize::from(index)) {
            Some(&next) => Ok(next),
            // Inatteignable tant que les invariants tiennent.
            None => Err(self.fail(Error::Broken)),
        }
    }

    /// Inscrit ou efface une tête en vol.
    fn set_flight(&mut self, head: u16, count: u16, capacity: u64) -> Result<(), Error> {
        let slot = usize::from(head);
        match (self.chain.get_mut(slot), self.capacity.get_mut(slot)) {
            (Some(chain), Some(total)) => {
                *chain = count;
                *total = capacity;
                Ok(())
            }
            // Inatteignable tant que les invariants tiennent.
            _ => Err(self.fail(Error::Broken)),
        }
    }

    fn store(
        &mut self,
        memory: &mut impl RingMemory,
        offset: u32,
        bytes: &[u8],
    ) -> Result<(), Error> {
        memory
            .store(offset, bytes)
            .map_err(|Fault| self.fail(Error::Memory))
    }

    fn load(
        &mut self,
        memory: &impl RingMemory,
        offset: u32,
        bytes: &mut [u8],
    ) -> Result<(), Error> {
        memory
            .load(offset, bytes)
            .map_err(|Fault| self.fail(Error::Memory))
    }

    fn load_u16(&mut self, memory: &impl RingMemory, offset: u32) -> Result<u16, Error> {
        let mut bytes = [0_u8; 2];
        self.load(memory, offset, &mut bytes)?;
        Ok(u16::from_le_bytes(bytes))
    }
}
