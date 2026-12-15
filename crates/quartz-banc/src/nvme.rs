//! Contrôleur NVMe simulé : registres, files de commandes et de réponses
//! lues et écrites dans les pages DMA du pilote, un disque en mémoire.
//!
//! Il est honnête par défaut et sévère : toute adresse que le pilote lui
//! donne doit être celle d'une de ses pages, alignée, sinon il panique
//! (c'est ce qu'une IOMMU refuserait), et l'ordre de mise en service de la
//! norme est exigé. Les champs publics de [`Faults`] le rendent défaillant
//! sur commande.

use quartz_nvme::{Host, PAGES};

/// Adresse physique de la première page DMA.
pub const DMA_BASE: u64 = 0x0900_0000;
/// Taille du BAR simulé.
pub const BAR: u32 = 0x2000;

const PAGE: usize = 4096;

/// Défaillances commandées.
#[derive(Debug, Clone, Default)]
pub struct Faults {
    /// Registres tout à un : rien derrière le BAR.
    pub absent: bool,
    /// Le contrôleur ne quitte jamais l'état prêt.
    pub never_stops: bool,
    /// Le contrôleur ne devient jamais prêt.
    pub never_starts: bool,
    /// État fatal levé à la mise en marche.
    pub fatal_on_enable: bool,
    /// État fatal levé à la commande de ce rang (à partir de 0), sans
    /// réponse.
    pub fatal_at: Option<usize>,
    /// La commande de ce rang reste sans réponse.
    pub silent_at: Option<usize>,
    /// La réponse à la commande de ce rang porte un autre identifiant.
    pub wrong_id_at: Option<usize>,
    /// La réponse à la commande de ce rang nomme une autre file.
    pub wrong_queue_at: Option<usize>,
    /// La réponse à la commande de ce rang annonce une tête hors file.
    pub wrong_head_at: Option<usize>,
    /// État (type et code, 15 bits) rendu à la commande de ce rang.
    pub status_at: Option<(usize, u16)>,
    /// État rendu à toute lecture ou écriture de ce bloc.
    pub bad_block: Option<(u64, u16)>,
}

/// Le contrôleur simulé et les pages DMA du pilote.
#[derive(Debug)]
pub struct Sim {
    /// Défaillances.
    pub faults: Faults,
    /// Le disque.
    pub disk: Vec<u8>,
    /// Décalage de la taille du bloc (9 : 512 octets).
    pub shift: u32,
    /// Octets de métadonnées annoncés par bloc.
    pub metadata: u16,
    /// Blocs annoncés ; `None` : ceux du disque.
    pub announced: Option<u64>,
    /// Format en service et dernier format annoncés.
    pub formats: (u8, u8),
    /// Transfert le plus long annoncé (puissance de deux de pages, 0 :
    /// sans limite).
    pub longest: u8,
    /// Champ MQES : entrées d'une file, moins une.
    pub max_entries: u16,
    /// Champ MPSMIN.
    pub page_min: u8,
    /// Champ CSS de CAP.
    pub sets: u8,
    /// Champ DSTRD.
    pub stride: u8,
    /// Unités de 500 ms annoncées pour l'arrêt et la mise en marche.
    pub timeout: u8,
    /// Lectures du registre d'état avant que « prêt » change.
    pub lag: u32,
    /// Modèle annoncé.
    pub model: [u8; 40],
    /// Commandes reçues : (file, code, bloc, nombre de blocs).
    pub commands: Vec<(u16, u8, u64, u32)>,
    /// Vidages reçus.
    pub flushes: usize,
    /// Pauses demandées par le pilote.
    pub pauses: u64,
    pages: Vec<[u32; PAGE / 4]>,
    cc: u32,
    ready: bool,
    fatal: bool,
    changing: u32,
    aqa: u32,
    asq: u64,
    acq: u64,
    /// Files d'entrées-sorties créées : (base, entrées).
    io_cq: Option<(u64, u16)>,
    io_sq: Option<(u64, u16)>,
    /// Par file (0 : administration) : tête des commandes, queue et phase
    /// des réponses.
    heads: [u16; 2],
    cq_tails: [u16; 2],
    phases: [bool; 2],
    features_set: bool,
    /// Commandes d'administration servies.
    admin_count: usize,
}

impl Default for Sim {
    fn default() -> Self {
        Self::new(512, 2048)
    }
}

impl Sim {
    /// Contrôleur honnête, laissé en marche par le micrologiciel, avec un
    /// disque de `blocks` blocs de `block_bytes` octets au contenu
    /// reconnaissable.
    pub fn new(block_bytes: usize, blocks: usize) -> Self {
        let mut model = [b' '; 40];
        model[..11].copy_from_slice(b"QUARTZ DISK");
        Self {
            faults: Faults::default(),
            disk: (0..block_bytes * blocks)
                .map(|at| (at / block_bytes * 7 + at % 253) as u8)
                .collect(),
            shift: block_bytes.trailing_zeros(),
            metadata: 0,
            announced: None,
            formats: (0, 0),
            longest: 0,
            max_entries: 1023,
            page_min: 0,
            sets: 1,
            stride: 0,
            timeout: 2,
            lag: 3,
            model,
            commands: Vec::new(),
            admin_count: 0,
            flushes: 0,
            pauses: 0,
            pages: vec![[0xDEAD_BEEF; PAGE / 4]; PAGES],
            cc: 1,
            ready: true,
            fatal: false,
            changing: 0,
            aqa: 0,
            asq: 0,
            acq: 0,
            io_cq: None,
            io_sq: None,
            heads: [0; 2],
            cq_tails: [0; 2],
            phases: [true; 2],
            features_set: false,
        }
    }

    /// Vrai si le contrôleur est en marche.
    pub fn running(&self) -> bool {
        self.cc & 1 != 0 && self.ready
    }

    /// Les octets des pages de données du pilote, à partir de la première.
    pub fn data(&self, bytes: usize) -> Vec<u8> {
        self.pages[quartz_nvme::PAGE_DATA..]
            .iter()
            .flat_map(|page| page.iter().flat_map(|word| word.to_le_bytes()))
            .take(bytes)
            .collect()
    }

    /// Remplit les pages de données du pilote.
    pub fn fill_data(&mut self, bytes: &[u8]) {
        for (at, chunk) in bytes.chunks(4).enumerate() {
            let mut word = [0u8; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            self.pages[quartz_nvme::PAGE_DATA + at / (PAGE / 4)][at % (PAGE / 4)] =
                u32::from_le_bytes(word);
        }
    }

    /// La page du pilote à cette adresse physique, qui doit être alignée.
    fn page_at(&self, address: u64) -> usize {
        assert!(
            address >= DMA_BASE && address.is_multiple_of(PAGE as u64),
            "adresse {address:#x} hors des pages DMA du pilote ou mal alignée"
        );
        let page = ((address - DMA_BASE) / PAGE as u64) as usize;
        assert!(
            page < PAGES,
            "adresse {address:#x} au-delà des pages DMA du pilote"
        );
        page
    }

    fn complete(&mut self, queue: usize, id: u16, status: u16, rank: usize) {
        let (base, entries) = if queue == 0 {
            (self.acq, (self.aqa >> 16 & 0xFFF) as u16 + 1)
        } else {
            self.io_cq.expect("file de réponses créée")
        };
        let page = self.page_at(base);
        let at = usize::from(self.cq_tails[queue]) * 4;
        let id = if self.faults.wrong_id_at == Some(rank) {
            id ^ 0x55
        } else {
            id
        };
        let named = if self.faults.wrong_queue_at == Some(rank) {
            queue as u32 + 1
        } else {
            queue as u32
        };
        let head = if self.faults.wrong_head_at == Some(rank) {
            0xFFFF
        } else {
            u32::from(self.heads[queue])
        };
        self.pages[page][at] = 0;
        self.pages[page][at + 1] = 0;
        self.pages[page][at + 2] = named << 16 | head;
        self.pages[page][at + 3] =
            u32::from(status) << 17 | u32::from(self.phases[queue]) << 16 | u32::from(id);
        self.cq_tails[queue] = (self.cq_tails[queue] + 1) % entries;
        if self.cq_tails[queue] == 0 {
            self.phases[queue] = !self.phases[queue];
        }
    }

    /// Les pages de données d'une commande, d'après ses deux pointeurs.
    fn data_pages(&self, command: &[u32; 16], bytes: usize) -> Vec<usize> {
        let first = u64::from(command[6]) | u64::from(command[7]) << 32;
        let second = u64::from(command[8]) | u64::from(command[9]) << 32;
        let count = bytes.div_ceil(PAGE);
        let mut pages = vec![self.page_at(first)];
        match count {
            1 => assert_eq!(second, 0, "second pointeur sans seconde page"),
            2 => pages.push(self.page_at(second)),
            _ => {
                let list = self.page_at(second);
                for rank in 0..count - 1 {
                    let entry = u64::from(self.pages[list][rank * 2])
                        | u64::from(self.pages[list][rank * 2 + 1]) << 32;
                    pages.push(self.page_at(entry));
                }
            }
        }
        pages
    }

    fn admin(&mut self, command: &[u32; 16]) -> u16 {
        let prp = u64::from(command[6]) | u64::from(command[7]) << 32;
        match command[0] & 0xFF {
            0x06 => {
                let page = self.page_at(prp);
                let mut bytes = [0u8; PAGE];
                match (command[10] & 0xFF, command[1]) {
                    (1, 0) => {
                        bytes[24..64].copy_from_slice(&self.model);
                        bytes[77] = self.longest;
                        bytes[516] = 1;
                    }
                    (0, 1) => {
                        let blocks = self
                            .announced
                            .unwrap_or((self.disk.len() >> self.shift) as u64);
                        bytes[..8].copy_from_slice(&blocks.to_le_bytes());
                        bytes[25] = self.formats.1;
                        bytes[26] = self.formats.0;
                        let at = 128 + usize::from(self.formats.0 & 0xF) * 4;
                        bytes[at..at + 2].copy_from_slice(&self.metadata.to_le_bytes());
                        bytes[at + 2] = self.shift as u8;
                    }
                    // Un espace de noms qui n'existe pas : des zéros.
                    (0, _) => {}
                    other => panic!("identification inattendue {other:?}"),
                }
                for (word, chunk) in self.pages[page].iter_mut().zip(bytes.chunks_exact(4)) {
                    *word = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                }
                0
            }
            0x09 => {
                assert_eq!(command[10] & 0xFF, 7, "seul le nombre de files est réglé");
                assert_eq!(command[11], 0, "une file de chaque sorte");
                self.features_set = true;
                0
            }
            0x05 => {
                assert!(
                    self.features_set,
                    "files créées avant d'en régler le nombre"
                );
                assert_eq!(command[10] & 0xFFFF, 1, "file de réponses 1");
                assert_eq!(command[11], 1, "contiguë, sans interruption");
                let entries = (command[10] >> 16) as u16 + 1;
                assert!(entries >= 2 && u32::from(entries) <= u32::from(self.max_entries) + 1);
                self.page_at(prp);
                self.io_cq = Some((prp, entries));
                0
            }
            0x01 => {
                assert!(
                    self.io_cq.is_some(),
                    "file de commandes avant celle des réponses"
                );
                assert_eq!(command[10] & 0xFFFF, 1, "file de commandes 1");
                assert_eq!(command[11], 1 << 16 | 1, "contiguë, réponses en file 1");
                let entries = (command[10] >> 16) as u16 + 1;
                assert!(entries >= 2 && u32::from(entries) <= u32::from(self.max_entries) + 1);
                self.page_at(prp);
                self.io_sq = Some((prp, entries));
                0
            }
            other => panic!("commande d'administration inattendue {other:#x}"),
        }
    }

    fn io(&mut self, command: &[u32; 16]) -> u16 {
        let opcode = (command[0] & 0xFF) as u8;
        assert_eq!(command[1], 1, "espace de noms 1");
        if opcode == 0 {
            self.flushes += 1;
            self.commands.push((1, 0, 0, 0));
            return 0;
        }
        assert!(
            opcode == 1 || opcode == 2,
            "commande {opcode:#x} inattendue"
        );
        let lba = u64::from(command[10]) | u64::from(command[11]) << 32;
        let blocks = (command[12] & 0xFFFF) + 1;
        assert_eq!(
            command[12] >> 16,
            0,
            "aucune option de lecture ou d'écriture"
        );
        self.commands.push((1, opcode, lba, blocks));
        let bytes = (blocks as usize) << self.shift;
        if self.longest != 0 {
            assert!(
                bytes <= PAGE << self.longest,
                "transfert plus long que permis"
            );
        }
        let from = (lba as usize) << self.shift;
        // Hors du disque : « LBA Out of Range ».
        if from + bytes > self.disk.len() {
            return 0x80;
        }
        if let Some((bad, status)) = self.faults.bad_block
            && (lba..lba + u64::from(blocks)).contains(&bad)
        {
            return status;
        }
        let pages = self.data_pages(command, bytes);
        for (rank, page) in pages.into_iter().enumerate() {
            let start = rank * PAGE;
            let len = (bytes - start).min(PAGE);
            for at in 0..len {
                let (word, byte) = (at / 4, at % 4);
                if opcode == 2 {
                    let mut value = self.pages[page][word].to_le_bytes();
                    value[byte] = self.disk[from + start + at];
                    self.pages[page][word] = u32::from_le_bytes(value);
                } else {
                    self.disk[from + start + at] = self.pages[page][word].to_le_bytes()[byte];
                }
            }
        }
        0
    }

    /// Sert les commandes posées dans la file `queue` jusqu'à `tail`.
    fn ring(&mut self, queue: usize, tail: u16) {
        assert!(self.running(), "sonnette d'un contrôleur arrêté");
        let (base, entries) = if queue == 0 {
            (self.asq, (self.aqa & 0xFFF) as u16 + 1)
        } else {
            self.io_sq.expect("sonnette d'une file qui n'existe pas")
        };
        assert!(tail < entries, "queue {tail} hors de la file");
        let page = self.page_at(base);
        while self.heads[queue] != tail {
            let at = usize::from(self.heads[queue]) * 16;
            let mut command = [0u32; 16];
            command.copy_from_slice(&self.pages[page][at..at + 16]);
            self.heads[queue] = (self.heads[queue] + 1) % entries;
            let rank = self.commands.len() + self.admin_count;
            let id = (command[0] >> 16) as u16;
            if self.faults.fatal_at == Some(rank) {
                self.fatal = true;
                self.count(queue, &command);
                continue;
            }
            if self.faults.silent_at == Some(rank) {
                self.count(queue, &command);
                continue;
            }
            let before = self.commands.len();
            let mut status = if queue == 0 {
                self.admin_count += 1;
                self.admin(&command)
            } else {
                self.io(&command)
            };
            debug_assert!(queue == 0 || self.commands.len() == before + 1);
            if let Some((at, forced)) = self.faults.status_at
                && at == rank
            {
                status = forced;
            }
            self.complete(queue, id, status, rank);
        }
    }

    /// Compte une commande laissée sans réponse.
    fn count(&mut self, queue: usize, command: &[u32; 16]) {
        if queue == 0 {
            self.admin_count += 1;
        } else {
            self.commands.push((1, (command[0] & 0xFF) as u8, 0, 0));
        }
    }
}

impl Host for Sim {
    fn read(&mut self, offset: u32) -> u32 {
        if self.faults.absent || offset >= BAR {
            return u32::MAX;
        }
        match offset {
            0x00 => u32::from(self.max_entries) | u32::from(self.timeout) << 24,
            0x04 => {
                u32::from(self.stride) | u32::from(self.sets) << 5 | u32::from(self.page_min) << 16
            }
            0x08 => 0x0001_0400,
            0x14 => self.cc,
            0x1C => {
                // « Prêt » suit la marche avec retard.
                let wanted = self.cc & 1 != 0;
                if self.ready != wanted {
                    let stuck = if wanted {
                        self.faults.never_starts
                    } else {
                        self.faults.never_stops
                    };
                    if wanted && self.faults.fatal_on_enable {
                        self.fatal = true;
                    } else if !stuck {
                        self.changing += 1;
                        if self.changing > self.lag {
                            self.ready = wanted;
                            self.changing = 0;
                        }
                    }
                }
                u32::from(self.ready) | u32::from(self.fatal) << 1
            }
            0x24 => self.aqa,
            _ => 0,
        }
    }

    fn write(&mut self, offset: u32, value: u32) {
        if self.faults.absent || offset >= BAR {
            return;
        }
        match offset {
            0x14 => {
                if value & 1 != 0 && self.cc & 1 == 0 {
                    assert!(!self.ready, "mise en marche avant la fin de l'arrêt");
                    assert_eq!(value >> 7 & 0xF, 0, "pages de 4 Kio");
                    assert_eq!(value >> 16 & 0xF, 6, "commandes de 64 octets");
                    assert_eq!(value >> 20 & 0xF, 4, "réponses de 16 octets");
                    let set = value >> 4 & 7;
                    assert!(
                        (set == 0 && self.sets & 1 != 0) || (set == 6 && self.sets & 1 << 6 != 0),
                        "jeu de commandes {set} non offert"
                    );
                    assert_eq!(
                        self.aqa,
                        15 << 16 | 15,
                        "files d'administration de 16 entrées"
                    );
                    for base in [self.asq, self.acq] {
                        let page = self.page_at(base);
                        assert!(
                            self.pages[page].iter().all(|word| *word == 0),
                            "file d'administration non effacée"
                        );
                    }
                    self.heads = [0; 2];
                    self.cq_tails = [0; 2];
                    self.phases = [true; 2];
                    self.io_cq = None;
                    self.io_sq = None;
                    self.features_set = false;
                }
                self.cc = value;
            }
            0x24 => {
                assert_eq!(self.cc & 1, 0, "files réglées en marche");
                self.aqa = value;
            }
            0x28 => self.asq = self.asq & !0xFFFF_FFFF | u64::from(value),
            0x2C => self.asq = self.asq & 0xFFFF_FFFF | u64::from(value) << 32,
            0x30 => self.acq = self.acq & !0xFFFF_FFFF | u64::from(value),
            0x34 => self.acq = self.acq & 0xFFFF_FFFF | u64::from(value) << 32,
            bell if bell >= 0x1000 => {
                let step = 4u32 << self.stride;
                let rank = (bell - 0x1000) / step;
                assert_eq!((bell - 0x1000) % step, 0, "sonnette mal placée");
                assert!(rank < 4, "sonnette d'une file inconnue");
                let queue = (rank / 2) as usize;
                if rank.is_multiple_of(2) {
                    self.ring(queue, value as u16);
                }
            }
            other => panic!("écriture inattendue du registre {other:#x}"),
        }
    }

    fn physical(&mut self, page: usize) -> u64 {
        assert!(page < PAGES, "page {page} hors du lot");
        DMA_BASE + (page * PAGE) as u64
    }

    fn load(&mut self, page: usize, offset: usize) -> u32 {
        assert!(
            page < PAGES && offset < PAGE && offset.is_multiple_of(4),
            "lecture hors des pages"
        );
        self.pages[page][offset / 4]
    }

    fn store(&mut self, page: usize, offset: usize, value: u32) {
        assert!(
            page < PAGES && offset < PAGE && offset.is_multiple_of(4),
            "écriture hors des pages"
        );
        self.pages[page][offset / 4] = value;
    }

    fn pause(&mut self) {
        self.pauses += 1;
    }
}
