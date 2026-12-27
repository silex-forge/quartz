//! Une machine simulée **stricte** : la carte, la table d'adresses, la
//! mémoire volée et l'horloge, et un gardien qui refuse toute écriture que
//! la phase ne permet pas : adresse, valeur, ordre, nombre et barrière.
//! Les places permises sont écrites ici en clair, jamais demandées au
//! pilote.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    dead_code,
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use super::Card;
use quartz_igd::takeover::{Entries, Memory, Record, Surface, table_sum};
use quartz_igd::{Clock, Pipe, Registers, Stolen, regs, stolen};

/// Le petit écran : deux pages par image, des lignes plus longues que
/// l'image.
pub const WIDTH: u32 = 48;
pub const HEIGHT: u32 = 32;
pub const STRIDE: u32 = 256;
pub const PAGES: u32 = 2;
/// L'image du micrologiciel, dans la table et en mémoire volée.
pub const HOME: u32 = 0xF000_0000;
pub const HOME_AT: u64 = 0x4000;
/// Notre plage d'entrées : gardes, images, gardes.
pub const FIRST: u32 = 256;
pub const COUNT: u32 = 554;
/// Nos images, dans la table et en mémoire volée.
pub const IMAGES: [u32; 2] = [(FIRST + 192) << 12, (FIRST + 384) << 12];
pub const IMAGES_AT: [u64; 2] = [HOME_AT + 0x2000, HOME_AT + 0x4000];
/// Mémoire volée utilisable : 128 Mio, moins 8 réservés, moins 16 de marge.
pub const BYTES: u64 = 104 << 20;
pub const RECORD: u64 = BYTES - 4096;
pub const SAVED: u64 = RECORD - 64 * 4096;
const FRAME: u64 = 16_000_000;

/// Ce que l'écran montre, pixels lus comme la carte les lit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picture {
    Firmware,
    Bars,
    Other,
}

/// Ce que la carte ou la machine font de travers.
#[derive(Debug, Clone, Default)]
pub struct Faults {
    /// Une entrée de table qui n'accepte pas l'écriture.
    pub stuck: Option<u32>,
    /// Une entrée qui n'accepte pas de redevenir celle d'avant.
    pub stuck_back: Option<u32>,
    /// L'écriture d'une entrée (la première) en dérange une autre.
    pub shaken: Option<(u32, u32)>,
    /// La fiche ne s'efface plus, une fois notre image montrée.
    pub sticky: bool,
    /// Des décalages de mémoire volée où l'écriture se perd.
    pub lost: Option<(u64, u64)>,
    /// L'adresse demandée n'est jamais prise.
    pub deaf: bool,
    /// Le balayage n'avance plus.
    pub frozen: bool,
    /// Le compteur d'images s'arrête dès la première bascule, l'adresse
    /// montrée suit encore.
    pub countless: bool,
    pub clockless: bool,
    /// L'horloge répond toujours la même heure.
    pub stopped: bool,
    /// Registre qui change juste avant cette lecture.
    pub at_read: Option<(usize, u32, u32)>,
    /// La page prêtée est celle d'un autre tuyau.
    pub page: bool,
    /// Registre qui change une fois notre image montrée.
    pub shown: Option<(u32, u32)>,
    /// Registre qui change à cette écriture.
    pub at_write: Option<(u32, u32, u32)>,
}

/// La mort du pilote : plus rien de lui ne s'exécute ensuite.
struct Dead;

#[derive(Clone)]
pub struct Machine {
    pub card: Card,
    pub stolen: Stolen,
    pub table: Vec<u64>,
    /// L'image du micrologiciel dans la table.
    pub home: [u64; PAGES as usize],
    /// La table d'avant.
    pub before: Vec<u64>,
    /// Les pages de mémoire volée que l'on touche : images, haut.
    low: Vec<u64>,
    high: Vec<u64>,
    pub faults: Faults,
    pub now: u64,
    /// Écritures de toute sorte.
    pub writes: u32,
    /// L'écriture à laquelle le pilote meurt.
    pub death: Option<u32>,
    /// Entrées à nous posées.
    pub posed: u32,
    /// Écritures en mémoire volée depuis la dernière barrière.
    unsettled: bool,
    /// Les images vues à l'écran, sans répétition.
    pub seen: Vec<Picture>,
    /// Les registres lus, dans l'ordre, et combien l'étaient à la première
    /// bascule.
    pub reads: Vec<u32>,
    pub before_show: Option<usize>,
    pauses: u32,
}

/// Le pixel que le micrologiciel a laissé.
const fn firmware_word(at: u64) -> u64 {
    0x5A00_0000_5A00_0000 | at
}

/// Notre entrée de rang `rank` : la page de l'image, ou la plus proche.
pub fn ours(rank: u32) -> u64 {
    let (start, at) = if rank < 384 {
        (192, IMAGES_AT[0])
    } else {
        (384, IMAGES_AT[1])
    };
    let page = rank.saturating_sub(start).min(PAGES - 1);
    (super::DATA + at + u64::from(page) * 4096) | 1
}

impl Machine {
    pub fn new() -> Self {
        let mut card = Card::new();
        card.set(regs::PIPESRC, (WIDTH - 1) << 16 | (HEIGHT - 1));
        card.set(regs::PLANE_SIZE, (HEIGHT - 1) << 16 | (WIDTH - 1));
        card.set(regs::PLANE_STRIDE, STRIDE / 64);
        let stolen = stolen(&mut card).unwrap();
        assert_eq!(stolen.bytes, BYTES);
        let table: Vec<u64> = (0..2048).map(|at| 0xABC0_0000_0000 + at).collect();
        let mut machine = Self {
            card,
            stolen,
            before: table.clone(),
            table,
            home: [0, 1].map(|page| (super::DATA + HOME_AT + page * 4096) | 1),
            low: (0..0xA000 / 8).map(|at| firmware_word(at * 8)).collect(),
            high: vec![0; 65 * 512],
            faults: Faults::default(),
            now: 5_000_000_000,
            writes: 0,
            death: None,
            posed: 0,
            unsettled: false,
            seen: Vec::new(),
            reads: Vec::new(),
            before_show: None,
            pauses: 0,
        };
        machine.watch();
        machine
    }

    fn word(&mut self, offset: u64) -> &mut u64 {
        assert!(offset.is_multiple_of(8), "accès de travers");
        match offset.checked_sub(SAVED) {
            Some(high) => &mut self.high[(high / 8) as usize],
            None => &mut self.low[(offset / 8) as usize],
        }
    }

    pub fn peek(&mut self, offset: u64) -> u64 {
        *self.word(offset)
    }

    /// Change la mémoire volée dans le dos du pilote.
    pub fn poke(&mut self, offset: u64, value: u64) {
        *self.word(offset) = value;
    }

    pub fn record(&mut self) -> Option<Record> {
        let words: [u64; Record::WORDS] =
            std::array::from_fn(|at| self.peek(RECORD + at as u64 * 8));
        Record::decode(&words)
    }

    pub fn write_record(&mut self, words: [u64; Record::WORDS]) {
        for (at, word) in words.into_iter().enumerate() {
            self.poke(RECORD + at as u64 * 8, word);
        }
    }

    fn live(&self) -> u32 {
        self.card.registers[&regs::PLANE_SURFLIVE]
    }

    fn armed(&self) -> u32 {
        self.card.registers[&regs::PLANE_SURF]
    }

    fn lookup(&self, index: u32) -> u64 {
        match index.checked_sub(HOME >> 12) {
            Some(page) if page < PAGES => self.home[page as usize],
            _ => self.table.get(index as usize).copied().unwrap_or(0),
        }
    }

    /// Le pixel montré, lu par la table d'adresses.
    fn pixel(&self, x: u32, y: u32) -> Option<u32> {
        let at = self.live() + y * STRIDE + x * 4;
        let offset = self.stolen.locate(self.lookup(at >> 12))? + u64::from(at % 4096);
        let word = *self.low.get((offset / 8) as usize)?;
        Some((word >> (offset % 8 * 8)) as u32)
    }

    /// Ce que l'écran montre, tout entier.
    pub fn picture(&self) -> Picture {
        let all = |expected: &dyn Fn(u32, u32) -> u32| {
            (0..HEIGHT).all(|y| (0..WIDTH).all(|x| self.pixel(x, y) == Some(expected(x, y))))
        };
        let firmware = |x: u32, y: u32| {
            let at = HOME_AT + u64::from(y * STRIDE + x * 4);
            (firmware_word(at & !7) >> (at % 8 * 8)) as u32
        };
        if all(&firmware) {
            Picture::Firmware
        } else if all(&bars) {
            Picture::Bars
        } else {
            Picture::Other
        }
    }

    fn watch(&mut self) {
        let picture = self.picture();
        if self.seen.last() != Some(&picture) {
            self.seen.push(picture);
        }
    }

    fn refresh(&mut self) {
        if self.faults.frozen {
            return;
        }
        if !self.faults.countless || self.armed() == HOME && self.seen.len() == 1 {
            let frame = self.card.registers[&regs::PIPE_FRMCOUNT].wrapping_add(1);
            self.card.set(regs::PIPE_FRMCOUNT, frame);
        }
        if !self.faults.deaf && self.live() != self.armed() {
            let armed = self.armed();
            self.card.set(regs::PLANE_SURFLIVE, armed);
            if armed == IMAGES[0]
                && let Some((offset, value)) = self.faults.shown
            {
                self.card.set(offset, value);
            }
            self.watch();
        }
    }

    /// Compte une écriture ; le pilote meurt avant celle de son rang.
    fn write(&mut self) {
        if self.death == Some(self.writes) {
            resume_unwind(Box::new(Dead));
        }
        if let Some((at, offset, value)) = self.faults.at_write
            && at == self.writes
        {
            self.card.set(offset, value);
        }
        self.writes += 1;
    }

    /// Joue `run` ; `None` : le pilote est mort en route.
    pub fn play<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> Option<T> {
        match catch_unwind(AssertUnwindSafe(|| run(self))) {
            Ok(value) => Some(value),
            Err(cause) if cause.is::<Dead>() => {
                self.death = None;
                // Le tampon d'écriture se vide quand le processus s'arrête.
                self.unsettled = false;
                self.pauses = 0;
                None
            }
            Err(cause) => resume_unwind(cause),
        }
    }

    /// Tout est comme le micrologiciel l'a laissé, sans rien à rendre.
    pub fn assert_given_back(&mut self, when: &str) {
        assert_eq!((self.armed(), self.live()), (HOME, HOME), "{when}");
        assert_eq!(self.picture(), Picture::Firmware, "{when}");
        assert!(self.table == self.before, "{when} : table");
        assert_eq!(self.posed, 0, "{when}");
        assert_eq!(self.record(), None, "{when} : fiche");
    }
}

/// L'image fixe, redite ici : un cadre blanc de 4 pixels, huit bandes de 6.
pub fn bars(x: u32, y: u32) -> u32 {
    if !(4..WIDTH - 4).contains(&x) || !(4..HEIGHT - 4).contains(&y) {
        return 0xFF_FFFF;
    }
    [
        0xFF_FFFF, 0xFF_FF00, 0x00_FFFF, 0x00_FF00, 0xFF_00FF, 0xFF_0000, 0x00_00FF, 0,
    ][(x / 6) as usize]
}

impl Registers for Machine {
    fn read(&mut self, offset: u32) -> u32 {
        if let Some((at, register, value)) = self.faults.at_read
            && at == self.reads.len()
        {
            self.card.set(register, value);
        }
        self.reads.push(offset);
        self.card.registers.get(&offset).copied().unwrap_or(0)
    }
}

impl Entries for Machine {
    fn entry(&mut self, index: u32) -> u64 {
        assert!(index < 1 << 20, "entrée hors de la table");
        self.lookup(index)
    }
}

impl Surface for Machine {
    fn show(&mut self, pipe: Pipe, address: u32) -> bool {
        assert_eq!(pipe, Pipe::A, "interdit : un autre tuyau");
        if self.faults.page {
            return false;
        }
        assert!(!self.unsettled, "interdit : bascule sans barrière");
        if address == IMAGES[0] {
            assert_eq!(self.posed, COUNT, "interdit : table incomplète");
            assert_eq!((self.armed(), self.live()), (HOME, HOME), "interdit");
        } else {
            assert_eq!(address, HOME, "interdit : une adresse inconnue");
            assert!(
                IMAGES.contains(&self.armed()) || IMAGES.contains(&self.live()),
                "interdit : retour de trop"
            );
        }
        self.write();
        self.before_show.get_or_insert(self.reads.len());
        self.card.set(regs::PLANE_SURF, address);
        true
    }
}

impl Memory for Machine {
    fn set_entry(&mut self, index: u32, value: u64) {
        assert!(!self.unsettled, "interdit : table sans barrière");
        let rank = index.checked_sub(FIRST).filter(|rank| *rank < COUNT);
        let rank = rank.expect("interdit : entrée hors de notre plage");
        assert_eq!((self.armed(), self.live()), (HOME, HOME), "interdit : lue");
        let posing = rank == self.posed && value == ours(rank);
        if posing {
            // La fiche et la table gardée d'abord, et justes.
            let record = self.record().expect("interdit : pas de fiche");
            if rank == 0 {
                let kept: Vec<u64> = (0..COUNT)
                    .map(|rank| self.peek(SAVED + u64::from(rank) * 8))
                    .collect();
                assert!(kept[..] == self.before[FIRST as usize..][..COUNT as usize]);
                assert_eq!(table_sum(kept), record.sum, "interdit : somme");
                assert_eq!(record.home, HOME);
            }
        } else {
            let original = self.before[index as usize];
            assert_eq!(value, original, "interdit : valeur de l'entrée {rank}");
            assert_eq!(rank + 1, self.posed, "interdit : ordre du retour");
        }
        self.write();
        if self.faults.stuck == Some(rank) || !posing && self.faults.stuck_back == Some(rank) {
            return;
        }
        self.table[index as usize] = value;
        self.posed = if posing { rank + 1 } else { rank };
        if let Some((by, shaken)) = self.faults.shaken
            && by == rank
            && posing
        {
            self.table[(FIRST + shaken) as usize] = 7;
            self.posed = self.posed.min(shaken);
        }
    }

    fn load(&mut self, offset: u64) -> u64 {
        self.peek(offset)
    }

    fn store(&mut self, offset: u64, value: u64) {
        let image = IMAGES_AT[0]..IMAGES_AT[0] + u64::from(PAGES) * 4096;
        let saved = SAVED..SAVED + u64::from(COUNT) * 8;
        let record = RECORD..RECORD + Record::WORDS as u64 * 8;
        assert!(
            image.contains(&offset) || saved.contains(&offset) || record.contains(&offset),
            "interdit : mémoire volée à {offset:#x}"
        );
        assert_eq!(self.posed, 0, "interdit : table encore à nous");
        assert_eq!((self.armed(), self.live()), (HOME, HOME), "interdit");
        self.write();
        self.unsettled = true;
        let sticky = self.faults.sticky && self.seen.len() > 1 && offset >= RECORD;
        let lost = |(from, to): (u64, u64)| (from..to).contains(&offset);
        if !sticky && !self.faults.lost.is_some_and(lost) {
            self.poke(offset, value);
        }
    }

    fn settle(&mut self) {
        self.unsettled = false;
    }
}

impl Clock for Machine {
    fn now(&mut self) -> Option<u64> {
        let now = if self.faults.stopped {
            5_000_000_000
        } else {
            self.now
        };
        (!self.faults.clockless).then_some(now)
    }

    fn pause(&mut self, ns: u64) {
        self.pauses += 1;
        assert!(self.pauses < 20_000, "attente sans fin");
        let before = self.now / FRAME;
        self.now += ns;
        if self.now / FRAME != before {
            self.refresh();
        }
    }
}
