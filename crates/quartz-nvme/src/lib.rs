//! Contrôleur NVMe sur l'hôte : mise en service, un espace de noms, lire,
//! écrire et vider par blocs, une commande à la fois.
//!
//! La crate ne touche à rien : le pilote lui donne un [`Host`], qui lit et
//! écrit les registres du contrôleur et les pages DMA du pilote. Elle se
//! teste donc sur l'hôte, contre un contrôleur simulé
//! (`quartz_banc::nvme`).
//!
//! Ce qu'elle fait, dans l'ordre de la norme (NVM Express 1.4, § 7.6.1) :
//! arrêt du contrôleur, files d'administration, mise en marche avec des
//! pages de 4 Kio, identification du contrôleur et de l'espace de noms 1,
//! une file d'entrées-sorties. Ensuite [`Controller::read`],
//! [`Controller::write`] et [`Controller::flush`], chacune attendue
//! jusqu'à sa fin en relisant la file des réponses : **aucune
//! interruption**. Les données passent par [`DATA_PAGES`] pages du
//! pilote, à partir de [`PAGE_DATA`].
//!
//! Le contrôleur est tenu pour **hostile** : toute attente est bornée,
//! une réponse qui n'est pas celle de la commande en cours, un état
//! fatal ou un silence cassent le contrôleur pour de bon (plus aucun
//! accès), une géométrie impossible est refusée. Sans IOMMU, il peut
//! pourtant lire et écrire toute la mémoire : la garde est logicielle.
//!
//! Limites : espace de noms 1 seulement, pas de métadonnées par bloc,
//! blocs de 512 à 4 096 octets, [`DATA_PAGES`] pages par commande.
#![no_std]
#![forbid(unsafe_code)]

/// Ce que le pilote donne à la logique : les registres du contrôleur et
/// ses pages DMA.
pub trait Host {
    /// Registre de 32 bits à `offset` dans le BAR du contrôleur ; tout à
    /// un hors du BAR.
    fn read(&mut self, offset: u32) -> u32;
    /// Écrit le registre de 32 bits à `offset` ; rien hors du BAR.
    fn write(&mut self, offset: u32, value: u32);
    /// Adresse physique de la page DMA `page` (inférieure à [`PAGES`]).
    fn physical(&mut self, page: usize) -> u64;
    /// Mot de 32 bits à `offset` (multiple de 4, inférieur à 4096) de la
    /// page DMA `page`.
    fn load(&mut self, page: usize, offset: usize) -> u32;
    /// Écrit ce mot.
    fn store(&mut self, page: usize, offset: usize, value: u32);
    /// Attend cent microsecondes environ.
    fn pause(&mut self);
}

/// Pages de données d'une commande, au plus : 128 Kio.
pub const DATA_PAGES: usize = 32;
/// Première page de données.
pub const PAGE_DATA: usize = 6;
/// Pages DMA du pilote.
pub const PAGES: usize = PAGE_DATA + DATA_PAGES;

const PAGE_BYTES: usize = 4096;
const PAGE_BYTES_32: u32 = 4096;
/// Octets des pages de données : 128 Kio.
const DATA_BYTES: u32 = 32 * PAGE_BYTES_32;
const PAGE_ADMIN_SQ: usize = 0;
const PAGE_ADMIN_CQ: usize = 1;
const PAGE_IO_SQ: usize = 2;
const PAGE_IO_CQ: usize = 3;
const PAGE_IDENTIFY: usize = 4;
const PAGE_PRP_LIST: usize = 5;

const REG_CAP: u32 = 0x00;
const REG_CC: u32 = 0x14;
const REG_CSTS: u32 = 0x1C;
const REG_AQA: u32 = 0x24;
const REG_ASQ: u32 = 0x28;
const REG_ACQ: u32 = 0x30;
const REG_DOORBELLS: u32 = 0x1000;

const CC_ENABLE: u32 = 1;
const CSTS_READY: u32 = 1;
const CSTS_FATAL: u32 = 2;

/// Entrées de chaque file : une commande à la fois, seize suffisent.
const ENTRIES: u16 = 16;
const SQ_ENTRY_BYTES: usize = 64;
const CQ_ENTRY_BYTES: usize = 16;

const ADMIN_CREATE_SQ: u32 = 0x01;
const ADMIN_CREATE_CQ: u32 = 0x05;
const ADMIN_IDENTIFY: u32 = 0x06;
const ADMIN_SET_FEATURES: u32 = 0x09;
const FEATURE_QUEUES: u32 = 0x07;
const NVM_FLUSH: u32 = 0x00;
const NVM_WRITE: u32 = 0x01;
const NVM_READ: u32 = 0x02;
const NAMESPACE: u32 = 1;

/// Pauses d'une unité d'attente de la norme (500 ms).
const PAUSES_PER_UNIT: u32 = 5_000;
/// Pauses laissées à une commande : cinq secondes.
const COMMAND_PAUSES: u32 = 50_000;

/// Pourquoi le contrôleur ne sert pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Registres tout à un : pas de contrôleur derrière ce BAR.
    Absent,
    /// Le contrôleur n'accepte pas des pages de 4 Kio.
    PageSize,
    /// Le contrôleur n'offre pas le jeu de commandes NVM.
    CommandSet,
    /// Le contrôleur n'accepte pas une file de deux entrées.
    QueueSize,
    /// Le contrôleur ne s'arrête pas.
    ResetTimeout,
    /// Le contrôleur ne se met pas en marche.
    EnableTimeout,
    /// Le contrôleur s'est déclaré en panne.
    Fatal,
    /// Une commande est restée sans réponse.
    CommandTimeout,
    /// Une réponse qui n'est pas celle de la commande en cours.
    Completion,
    /// La commande est refusée, avec cet état (type et code).
    Status(u16),
    /// Pas d'espace de noms 1.
    Namespace,
    /// Format de l'espace de noms que le pilote ne sert pas.
    Format,
    /// Blocs hors de l'espace de noms, ou trop pour une commande.
    Range,
    /// Le contrôleur a déjà été cassé : rien ne lui est plus demandé.
    Broken,
}

/// Ce que le contrôleur a dit de lui et de son disque, vérifié.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    /// Octets d'un bloc : 512, 1024, 2048 ou 4096.
    pub block_bytes: u32,
    /// Nombre de blocs, au moins un.
    pub blocks: u64,
    /// Blocs d'une commande, au plus.
    pub max_blocks: u32,
    /// Modèle annoncé, en ASCII imprimable, complété d'espaces.
    pub model: [u8; 40],
}

/// Une file de commandes et sa file de réponses.
#[derive(Debug, Clone, Copy)]
struct Queue {
    id: u16,
    sq_page: usize,
    cq_page: usize,
    entries: u16,
    tail: u16,
    head: u16,
    phase: bool,
    next: u16,
}

impl Queue {
    const fn new(id: u16, sq_page: usize, cq_page: usize, entries: u16) -> Self {
        Self {
            id,
            sq_page,
            cq_page,
            entries,
            tail: 0,
            head: 0,
            phase: true,
            next: 0,
        }
    }
}

/// Un contrôleur en service.
#[derive(Debug)]
pub struct Controller {
    stride: u32,
    admin: Queue,
    io: Queue,
    info: Info,
    shift: u32,
    broken: bool,
}

/// L'entrée qui suit `at` dans une file de `entries` entrées.
const fn next(at: u16, entries: u16) -> u16 {
    let following = at.saturating_add(1);
    if following >= entries { 0 } else { following }
}

fn zero<H: Host>(host: &mut H, page: usize) {
    for offset in (0..PAGE_BYTES).step_by(4) {
        host.store(page, offset, 0);
    }
}

/// Les moitiés basse et haute d'un mot de 64 bits.
const fn split(value: u64) -> (u32, u32) {
    let [b0, b1, b2, b3, b4, b5, b6, b7] = value.to_le_bytes();
    (
        u32::from_le_bytes([b0, b1, b2, b3]),
        u32::from_le_bytes([b4, b5, b6, b7]),
    )
}

fn write64<H: Host>(host: &mut H, offset: u32, value: u64) {
    let (low, high) = split(value);
    host.write(offset, low);
    host.write(offset.saturating_add(4), high);
}

/// Attend que le bit « prêt » vaille `ready`, `units` unités de 500 ms au
/// plus. Faux à l'échéance ; `Err` si le contrôleur se dit en panne en
/// démarrant.
fn await_ready<H: Host>(host: &mut H, ready: bool, units: u32) -> Result<bool, Error> {
    let pauses = units.max(1).saturating_mul(PAUSES_PER_UNIT);
    for _ in 0..pauses {
        let status = host.read(REG_CSTS);
        if status == u32::MAX {
            return Err(Error::Absent);
        }
        if ready && status & CSTS_FATAL != 0 {
            return Err(Error::Fatal);
        }
        if (status & CSTS_READY != 0) == ready {
            return Ok(true);
        }
        host.pause();
    }
    Ok(false)
}

impl Controller {
    /// Met le contrôleur en service et identifie son disque.
    ///
    /// # Errors
    ///
    /// [`Error`] ; le contrôleur est alors laissé arrêté ou tel quel, et
    /// rien n'est gardé.
    pub fn start<H: Host>(host: &mut H) -> Result<Self, Error> {
        let low = host.read(REG_CAP);
        let high = host.read(REG_CAP.saturating_add(4));
        if low == u32::MAX && high == u32::MAX {
            return Err(Error::Absent);
        }
        let max_entries = (low & 0xFFFF).saturating_add(1);
        let timeout = low >> 24;
        let stride = 4u32 << (high & 0xF);
        let sets = high >> 5 & 0xFF;
        if high >> 16 & 0xF != 0 {
            return Err(Error::PageSize);
        }
        let set = match (sets & 1 != 0, sets & 1 << 6 != 0) {
            (true, _) => 0,
            (false, true) => 6,
            (false, false) => return Err(Error::CommandSet),
        };
        if max_entries < 2 {
            return Err(Error::QueueSize);
        }
        let io_entries = u16::try_from(max_entries).map_or(ENTRIES, |max| max.min(ENTRIES));

        // Arrêt : la norme l'exige avant de toucher aux files.
        let control = host.read(REG_CC);
        host.write(REG_CC, control & !CC_ENABLE);
        if !await_ready(host, false, timeout)? {
            return Err(Error::ResetTimeout);
        }
        for page in [PAGE_ADMIN_SQ, PAGE_ADMIN_CQ, PAGE_IO_SQ, PAGE_IO_CQ] {
            zero(host, page);
        }
        let entries = u32::from(ENTRIES).saturating_sub(1);
        host.write(REG_AQA, entries << 16 | entries);
        let (sq, cq) = (host.physical(PAGE_ADMIN_SQ), host.physical(PAGE_ADMIN_CQ));
        write64(host, REG_ASQ, sq);
        write64(host, REG_ACQ, cq);
        // Pages de 4 Kio, commandes de 64 octets, réponses de 16.
        host.write(REG_CC, CC_ENABLE | set << 4 | 6 << 16 | 4 << 20);
        if !await_ready(host, true, timeout)? {
            return Err(Error::EnableTimeout);
        }

        let mut controller = Self {
            stride,
            admin: Queue::new(0, PAGE_ADMIN_SQ, PAGE_ADMIN_CQ, ENTRIES),
            io: Queue::new(1, PAGE_IO_SQ, PAGE_IO_CQ, io_entries),
            info: Info {
                block_bytes: 512,
                blocks: 1,
                max_blocks: 1,
                model: [b' '; 40],
            },
            shift: 9,
            broken: false,
        };
        controller.identify(host)?;
        // Une file de commandes et une de réponses (compte à partir de 0).
        controller.admin(host, ADMIN_SET_FEATURES, 0, 0, FEATURE_QUEUES, 0)?;
        let size = u32::from(io_entries).saturating_sub(1) << 16 | 1;
        let cq = host.physical(PAGE_IO_CQ);
        // Réponses : file contiguë, sans interruption.
        controller.admin(host, ADMIN_CREATE_CQ, 0, cq, size, 1)?;
        let sq = host.physical(PAGE_IO_SQ);
        // Commandes : file contiguë, réponses dans la file 1.
        controller.admin(host, ADMIN_CREATE_SQ, 0, sq, size, 1 << 16 | 1)?;
        Ok(controller)
    }

    /// Arrête le contrôleur et attend qu'il le dise : faux s'il ne le dit
    /// pas à l'échéance qu'il annonce ; il peut alors encore viser ses
    /// pages.
    #[must_use]
    pub fn stop<H: Host>(host: &mut H) -> bool {
        let timeout = host.read(REG_CAP) >> 24;
        let control = host.read(REG_CC);
        if control == u32::MAX {
            return false;
        }
        host.write(REG_CC, control & !CC_ENABLE);
        await_ready(host, false, timeout) == Ok(true)
    }

    fn identify<H: Host>(&mut self, host: &mut H) -> Result<(), Error> {
        let page = host.physical(PAGE_IDENTIFY);
        zero(host, PAGE_IDENTIFY);
        self.admin(host, ADMIN_IDENTIFY, 0, page, 1, 0)?;
        let mut model = [b' '; 40];
        for (rank, chunk) in model.chunks_exact_mut(4).enumerate() {
            let word = host.load(
                PAGE_IDENTIFY,
                24usize.saturating_add(rank.saturating_mul(4)),
            );
            for (byte, read) in chunk.iter_mut().zip(word.to_le_bytes()) {
                *byte = if read.is_ascii_graphic() { read } else { b' ' };
            }
        }
        // Octet 77 : transfert le plus long, en puissance de deux de pages.
        let longest = host.load(PAGE_IDENTIFY, 76) >> 8 & 0xFF;

        zero(host, PAGE_IDENTIFY);
        self.admin(host, ADMIN_IDENTIFY, NAMESPACE, page, 0, 0)?;
        let blocks =
            u64::from(host.load(PAGE_IDENTIFY, 0)) | u64::from(host.load(PAGE_IDENTIFY, 4)) << 32;
        if blocks == 0 {
            return Err(Error::Namespace);
        }
        // Octet 25 : dernier format ; octet 26 : format en service.
        let formats = host.load(PAGE_IDENTIFY, 24);
        let last = formats >> 8 & 0xFF;
        let current = formats >> 16 & 0xF;
        if current > last {
            return Err(Error::Format);
        }
        // `current` ≤ 15 : au plus l'octet 188 de la page.
        let at = usize::try_from(current).unwrap_or(0).saturating_mul(4);
        let format = host.load(PAGE_IDENTIFY, 128usize.saturating_add(at));
        let shift = format >> 16 & 0xFF;
        // Pas de métadonnées, blocs de 512 à 4 096 octets, disque qui
        // tient en octets dans 63 bits.
        if format & 0xFFFF != 0 || !(9..=12).contains(&shift) || blocks > (u64::MAX >> 1) >> shift {
            return Err(Error::Format);
        }
        let bytes = match longest {
            0 => DATA_BYTES,
            power if power >= 5 => DATA_BYTES,
            power => DATA_BYTES.min(PAGE_BYTES_32 << power),
        };
        self.shift = shift;
        self.info = Info {
            block_bytes: 1 << shift,
            blocks,
            max_blocks: bytes >> shift,
            model,
        };
        Ok(())
    }

    /// Ce que le contrôleur a dit de son disque.
    #[must_use]
    pub const fn info(&self) -> &Info {
        &self.info
    }

    /// Vrai si le contrôleur a été cassé : il faut le remettre en service.
    #[must_use]
    pub const fn broken(&self) -> bool {
        self.broken
    }

    fn admin<H: Host>(
        &mut self,
        host: &mut H,
        opcode: u32,
        namespace: u32,
        prp1: u64,
        cdw10: u32,
        cdw11: u32,
    ) -> Result<(), Error> {
        let mut command = [0u32; 16];
        command[0] = opcode;
        command[1] = namespace;
        (command[6], command[7]) = split(prp1);
        command[10] = cdw10;
        command[11] = cdw11;
        let mut queue = self.admin;
        let result = self.submit(host, &mut queue, command);
        self.admin = queue;
        result
    }

    /// Pose `command` dans `queue` et attend sa réponse.
    fn submit<H: Host>(
        &mut self,
        host: &mut H,
        queue: &mut Queue,
        mut command: [u32; 16],
    ) -> Result<(), Error> {
        if self.broken {
            return Err(Error::Broken);
        }
        let id = queue.next;
        queue.next = queue.next.wrapping_add(1);
        command[0] |= u32::from(id) << 16;
        let at = usize::from(queue.tail).saturating_mul(SQ_ENTRY_BYTES);
        for (rank, word) in command.iter().enumerate() {
            host.store(
                queue.sq_page,
                at.saturating_add(rank.saturating_mul(4)),
                *word,
            );
        }
        queue.tail = next(queue.tail, queue.entries);
        let bell = REG_DOORBELLS.saturating_add(
            u32::from(queue.id)
                .saturating_mul(2)
                .saturating_mul(self.stride),
        );
        host.write(bell, u32::from(queue.tail));

        let at = usize::from(queue.head).saturating_mul(CQ_ENTRY_BYTES);
        for _ in 0..COMMAND_PAUSES {
            let last = host.load(queue.cq_page, at.saturating_add(12));
            if (last >> 16 & 1 != 0) != queue.phase {
                let status = host.read(REG_CSTS);
                if status == u32::MAX || status & CSTS_FATAL != 0 {
                    self.broken = true;
                    return Err(Error::Fatal);
                }
                host.pause();
                continue;
            }
            let origin = host.load(queue.cq_page, at.saturating_add(8));
            // La réponse doit être celle de cette commande, dans cette
            // file, avec une tête de file possible.
            let sound = last & 0xFFFF == u32::from(id)
                && origin >> 16 == u32::from(queue.id)
                && origin & 0xFFFF < u32::from(queue.entries);
            if !sound {
                self.broken = true;
                return Err(Error::Completion);
            }
            queue.head = next(queue.head, queue.entries);
            if queue.head == 0 {
                queue.phase = !queue.phase;
            }
            host.write(bell.saturating_add(self.stride), u32::from(queue.head));
            // Bits 17 à 31 : quinze bits d'état.
            let status = u16::try_from(last >> 17).unwrap_or(u16::MAX);
            return if status == 0 {
                Ok(())
            } else {
                Err(Error::Status(status))
            };
        }
        self.broken = true;
        Err(Error::CommandTimeout)
    }

    fn transfer<H: Host>(
        &mut self,
        host: &mut H,
        opcode: u32,
        lba: u64,
        blocks: u32,
    ) -> Result<(), Error> {
        let end = lba.checked_add(u64::from(blocks)).ok_or(Error::Range)?;
        if blocks == 0 || blocks > self.info.max_blocks || end > self.info.blocks {
            return Err(Error::Range);
        }
        // `blocks` ≤ `max_blocks` : au plus DATA_PAGES pages.
        let bytes = usize::try_from(blocks).unwrap_or(usize::MAX) << self.shift;
        let pages = bytes.div_ceil(PAGE_BYTES).min(DATA_PAGES);
        let first = host.physical(PAGE_DATA);
        let second = match pages {
            1 => 0,
            2 => host.physical(PAGE_DATA.saturating_add(1)),
            _ => {
                // Au-delà de deux pages : la liste de celles qui suivent
                // la première.
                for page in 1..pages {
                    let (low, high) = split(host.physical(PAGE_DATA.saturating_add(page)));
                    let at = page.saturating_sub(1).saturating_mul(8);
                    host.store(PAGE_PRP_LIST, at, low);
                    host.store(PAGE_PRP_LIST, at.saturating_add(4), high);
                }
                host.physical(PAGE_PRP_LIST)
            }
        };
        let mut command = [0u32; 16];
        command[0] = opcode;
        command[1] = NAMESPACE;
        (command[6], command[7]) = split(first);
        (command[8], command[9]) = split(second);
        (command[10], command[11]) = split(lba);
        command[12] = blocks.saturating_sub(1);
        let mut queue = self.io;
        let result = self.submit(host, &mut queue, command);
        self.io = queue;
        result
    }

    /// Lit `blocks` blocs à partir de `lba` : à la réponse ils sont dans
    /// les pages de données, à partir de [`PAGE_DATA`].
    ///
    /// # Errors
    ///
    /// [`Error`] ; les pages de données sont alors quelconques.
    pub fn read<H: Host>(&mut self, host: &mut H, lba: u64, blocks: u32) -> Result<(), Error> {
        self.transfer(host, NVM_READ, lba, blocks)
    }

    /// Écrit `blocks` blocs à partir de `lba`, pris dans les pages de
    /// données.
    ///
    /// # Errors
    ///
    /// [`Error`] ; ce que le disque a écrit est alors inconnu.
    pub fn write<H: Host>(&mut self, host: &mut H, lba: u64, blocks: u32) -> Result<(), Error> {
        self.transfer(host, NVM_WRITE, lba, blocks)
    }

    /// Fait écrire au disque ce qu'il garde en cache.
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn flush<H: Host>(&mut self, host: &mut H) -> Result<(), Error> {
        let mut command = [0u32; 16];
        command[0] = NVM_FLUSH;
        command[1] = NAMESPACE;
        let mut queue = self.io;
        let result = self.submit(host, &mut queue, command);
        self.io = queue;
        result
    }
}
