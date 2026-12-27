//! Une machine simulée **stricte** : la carte, la table d'adresses, la
//! mémoire volée et l'horloge, et un gardien qui refuse toute écriture que
//! la phase ne permet pas : adresse, valeur, ordre, nombre, barrière et
//! relecture. Les places permises et la traduction des adresses sont écrites
//! ici en clair, jamais demandées au pilote.
//!
//! La carte y garde pour toujours les traductions qu'elle a lues, et lit en
//! avance : rien ne les invalide, comme rien ne le fait sur la vraie.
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

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use super::Card;
use quartz_igd::Gate;
use quartz_igd::takeover::{Entries, First, Memory, Surface};
use quartz_igd::{Clock, Pipe, Registers, Stolen, regs, stolen};
use quartz_wire::registry::DISPLAY_RUNS;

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
/// Pages que la carte lit en avance de part et d'autre d'une image.
const AHEAD: u32 = 168;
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
    /// L'horloge n'avance que d'une nanoseconde par attente.
    pub creep: bool,
    /// Le compteur d'images bondit à chaque rafraîchissement.
    pub leap: bool,
    /// Le compteur s'arrête après tant de rafraîchissements suivant la
    /// première bascule ; l'adresse montrée suit encore.
    pub stops_after: Option<u32>,
    /// Ce qui change à un rafraîchissement donné, compté de même.
    pub later: Vec<(u32, u32, u32)>,
    /// Ce qu'un autre change au premier rafraîchissement du retour.
    pub returning: Option<fn(&mut Machine)>,
    /// Une entrée qu'un autre change aussitôt notre valeur écrite.
    pub rival: Option<u32>,
    /// Le noyau ne dit plus le DMA de la carte confiné.
    pub unconfined: bool,
    /// Registre qui change juste avant cette lecture.
    pub at_read: Option<(usize, u32, u32)>,
    /// Les demandes d'image, dans l'ordre : passent-elles, et le
    /// dit-on ? Au-delà de la liste, oui et oui.
    pub requests: Vec<(bool, bool)>,
    /// Registre qui change une fois notre image montrée.
    pub shown: Option<(u32, u32)>,
    /// La carte garde une traduction ancienne des pages de notre image.
    pub stale: bool,
}

/// Ce qu'un autre écrit dans une entrée.
pub const RIVAL: u64 = 0xBAD_0001;

/// La mort du pilote : plus rien de lui ne s'exécute ensuite.
struct Dead;

#[derive(Clone)]
pub struct Machine {
    pub card: Card,
    /// La porte du vrai gestionnaire, pages supposées libres.
    gate: Gate,
    pub stolen: Stolen,
    pub table: Vec<u64>,
    /// L'image du micrologiciel dans la table.
    pub home: [u64; PAGES as usize],
    /// La table d'avant.
    pub before: Vec<u64>,
    /// Les premières pages de mémoire volée : les images.
    low: Vec<u64>,
    pub faults: Faults,
    pub now: u64,
    /// Écritures de toute sorte.
    pub writes: u32,
    /// Accès de toute sorte, attentes comprises, et celui où le pilote
    /// meurt.
    pub accesses: usize,
    pub death: Option<usize>,
    /// Entrées que le pilote a voulu poser.
    pub tried: u32,
    /// Écritures en mémoire volée, puis dans la table, depuis la dernière
    /// barrière.
    unsettled: [bool; 2],
    /// Mots écrits en mémoire volée et pas encore relus après une barrière.
    unread: BTreeSet<u64>,
    /// Rafraîchissements où l'image du micrologiciel est montrée depuis que
    /// le pilote l'a redemandée ; `None` : jamais redemandée.
    back: Option<u32>,
    /// Notre image a été demandée.
    asked: bool,
    /// Ce dont dépendait le dernier balayage jugé.
    scanned: Option<(u32, u32, Vec<u64>, [u64; PAGES as usize])>,
    poked: bool,
    /// Les registres déjà lus, donc connus.
    known: BTreeSet<u32>,
    /// Les traductions que la carte a gardées.
    cached: BTreeMap<u32, u64>,
    /// Les images vues à l'écran, sans répétition.
    pub seen: Vec<Picture>,
    /// Les registres lus, dans l'ordre, et combien l'étaient à la première
    /// bascule.
    pub reads: Vec<u32>,
    pub before_show: Option<usize>,
    /// Rafraîchissements depuis la première bascule.
    since_show: u32,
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
        let gate = Gate::supposing_free(&mut card, First::new(0)).unwrap();
        let table: Vec<u64> = (0..2048).map(|at| 0xABC0_0000_0000 + at).collect();
        let mut machine = Self {
            card,
            gate,
            stolen,
            before: table.clone(),
            table,
            home: [0, 1].map(|page| (super::DATA + HOME_AT + page * 4096) | 1),
            low: (0..0xA000 / 8).map(|at| firmware_word(at * 8)).collect(),
            faults: Faults::default(),
            now: 5_000_000_000,
            writes: 0,
            accesses: 0,
            death: None,
            tried: 0,
            unsettled: [false; 2],
            unread: BTreeSet::new(),
            back: None,
            asked: false,
            scanned: None,
            poked: false,
            known: BTreeSet::new(),
            cached: BTreeMap::new(),
            seen: Vec::new(),
            reads: Vec::new(),
            before_show: None,
            since_show: 0,
            pauses: 0,
        };
        machine.scan();
        machine
    }

    /// La machine, avec ces défauts.
    pub fn with(faults: Faults) -> Self {
        let mut machine = Self::new();
        if faults.stale {
            let first = IMAGES[0] >> 12;
            let old = (first..first + PAGES).map(|index| (index, 0x7000_0001));
            machine.cached.extend(old);
        }
        machine.faults = faults;
        machine
    }

    fn word(&mut self, offset: u64) -> &mut u64 {
        assert!(offset.is_multiple_of(8), "accès de travers");
        &mut self.low[(offset / 8) as usize]
    }

    pub fn peek(&mut self, offset: u64) -> u64 {
        *self.word(offset)
    }

    /// Change la mémoire volée dans le dos du pilote.
    pub fn poke(&mut self, offset: u64, value: u64) {
        self.poked = true;
        *self.word(offset) = value;
    }

    /// Entrées à nous dans la table.
    pub fn posed(&self) -> u32 {
        (0..COUNT)
            .map(|rank| u32::from(self.table[(FIRST + rank) as usize] == ours(rank)))
            .sum()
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
        let entry = self.cached.get(&(at >> 12)).copied();
        let entry = entry.unwrap_or_else(|| self.lookup(at >> 12));
        if entry & 1 == 0 {
            return None;
        }
        // Une entrée de mémoire système : l'adresse physique, sur 46 bits.
        let page = entry & 0x3FFF_FFFF_F000;
        let offset = page.checked_sub(super::DATA)? + u64::from(at % 4096);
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

    /// Balaie une image : la carte garde les traductions qu'elle lit, et
    /// lit en avance. Chaque balayage est jugé, pas seulement les bascules.
    ///
    /// Rien n'a bougé depuis le dernier : il montre la même chose.
    fn scan(&mut self) {
        let shown = (self.live(), self.writes, self.table.clone(), self.home);
        if self.scanned.as_ref() == Some(&shown) && !self.poked {
            return;
        }
        self.scanned = Some(shown);
        self.poked = false;
        let first = self.live() >> 12;
        for index in first.saturating_sub(AHEAD)..first + PAGES + AHEAD {
            let entry = self.lookup(index);
            self.cached.entry(index).or_insert(entry);
        }
        let picture = self.picture();
        if self.seen.last() != Some(&picture) {
            self.seen.push(picture);
        }
    }

    fn refresh(&mut self) {
        if self.faults.frozen {
            return;
        }
        if self.before_show.is_some() {
            self.since_show += 1;
        }
        let stopped = self
            .faults
            .stops_after
            .is_some_and(|last| self.since_show > last);
        if !stopped && (!self.faults.countless || self.armed() == HOME && self.seen.len() == 1) {
            let step = if self.faults.leap { 1000 } else { 1 };
            let frame = self.card.registers[&regs::PIPE_FRMCOUNT].wrapping_add(step);
            self.card.set(regs::PIPE_FRMCOUNT, frame);
        }
        let armed = self.armed();
        if !self.faults.deaf && self.live() != armed {
            self.card.set(regs::PLANE_SURFLIVE, armed);
            if armed == IMAGES[0]
                && let Some((offset, value)) = self.faults.shown
            {
                self.card.set(offset, value);
            }
        }
        self.scan();
        if self.live() == HOME
            && let Some(back) = self.back.as_mut()
        {
            *back += 1;
        }
        for (rank, register, value) in self.faults.later.clone() {
            if rank == self.since_show {
                self.card.set(register, value);
            }
        }
        if self.armed() == HOME
            && self.seen.contains(&Picture::Bars)
            && let Some(change) = self.faults.returning.take()
        {
            change(self);
        }
    }

    /// Compte un accès ; le pilote meurt avant celui de son rang.
    fn access(&mut self) {
        if self.death == Some(self.accesses) {
            resume_unwind(Box::new(Dead));
        }
        self.accesses += 1;
    }

    /// Joue `run` ; `None` : le pilote est mort en route.
    pub fn play<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> Option<T> {
        match catch_unwind(AssertUnwindSafe(|| run(self))) {
            Ok(value) => Some(value),
            Err(cause) if cause.is::<Dead>() => {
                self.death = None;
                self.pauses = 0;
                None
            }
            Err(cause) => resume_unwind(cause),
        }
    }

    /// L'écran et la table sont comme le micrologiciel les a laissés.
    pub fn assert_given_back(&mut self, when: &str) {
        assert_eq!((self.armed(), self.live()), (HOME, HOME), "{when}");
        assert_eq!(self.picture(), Picture::Firmware, "{when}");
        assert!(self.table == self.before, "{when} : table");
        assert_eq!(self.unsettled, [false; 2], "{when} : barrière");
    }
}

/// Les registres que ces cartes ont, aux pages prêtées : une lecture
/// ailleurs est un défaut du pilote, pas un zéro.
fn exists(offset: u32) -> bool {
    let common = regs::COMMON.iter().map(|(_, offset)| *offset);
    let plane = (0..5).flat_map(|rank| {
        let of_plane = |(_, offset): &(_, u32)| offset + rank * 0x100;
        regs::PLANE.iter().map(of_plane).collect::<Vec<_>>()
    });
    let of_pipe = regs::PIPE.iter().map(|(_, offset)| *offset);
    let joined = |pipe: u32| regs::DSS_CTL1 + pipe * 0x200;
    let lent = DISPLAY_RUNS
        .iter()
        .any(|&(first, pages)| (first..first + pages).contains(&((offset >> 12) as u16)));
    let mut own = common.chain((0..4).map(|pipe| 0x4_4400 + pipe * 0x10));
    let mut own_pipe = plane.chain(of_pipe).chain([regs::PIPE_FRMCOUNT]);
    lent && (own.any(|at| at == offset)
        || own_pipe.any(|at| (0..4).any(|pipe| at + pipe * 0x1000 == offset))
        || (0..4).any(|pipe| joined(pipe) == offset))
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
        self.access();
        if self.known.insert(offset) {
            assert!(exists(offset), "registre inconnu : {offset:#x}");
        }
        self.reads.push(offset);
        self.card.registers.get(&offset).copied().unwrap_or(0)
    }
}

impl Entries for Machine {
    fn entry(&mut self, index: u32) -> u64 {
        self.access();
        assert!(index < 1 << 20, "entrée hors de la table");
        self.lookup(index)
    }
}

impl Surface for Machine {
    fn show(&mut self, pipe: Pipe, address: u32) -> bool {
        self.access();
        self.judge_conduct(address);
        // Le gestionnaire : ses refus, et rien de plus.
        let confined = !self.faults.unconfined;
        let gate = self.gate;
        if !gate.shows(pipe as u8, address, &mut self.card, || confined) {
            return false;
        }
        self.writes += 1;
        self.before_show.get_or_insert(self.reads.len());
        let (passes, told) = if self.faults.requests.is_empty() {
            (true, true)
        } else {
            self.faults.requests.remove(0)
        };
        if passes {
            self.card.set(pipe.at(regs::PLANE_SURF), address);
        }
        told
    }
}

impl Machine {
    /// Ce que ce pilote ne doit jamais demander, que le gestionnaire le
    /// refuse ou non : lui ne voit ni les barrières ni la table.
    fn judge_conduct(&mut self, address: u32) {
        assert_eq!(self.unsettled, [false; 2], "bascule sans barrière");
        if address == IMAGES[0] {
            assert_eq!(self.posed(), COUNT, "table incomplète");
            assert_eq!((self.armed(), self.live()), (HOME, HOME));
            assert!(!self.asked, "demandée deux fois");
            self.asked = true;
        } else {
            assert_eq!(address, HOME, "une adresse inconnue");
            assert!(self.asked, "retour de trop");
            self.back = Some(0);
        }
    }
}

impl Memory for Machine {
    fn set_entry(&mut self, index: u32, value: u64) {
        self.access();
        assert!(!self.unsettled[0], "interdit : table sans barrière");
        assert!(self.unread.is_empty(), "interdit : image pas relue");
        let rank = index.checked_sub(FIRST).filter(|rank| *rank < COUNT);
        let rank = rank.expect("interdit : entrée hors de notre plage");
        assert_eq!((self.armed(), self.live()), (HOME, HOME), "interdit : lue");
        let there = self.table[index as usize];
        let posing = rank == self.tried;
        if posing {
            assert_eq!(value, ours(rank), "interdit : valeur posée");
            assert_eq!(there, self.before[index as usize], "interdit : écrasée");
            assert_eq!(self.before_show, None, "interdit : pose tardive");
            self.tried += 1;
        } else {
            assert!(rank < self.tried, "interdit : ordre de la pose");
            let original = self.before[index as usize];
            assert_eq!(value, original, "interdit : valeur de l'entrée {rank}");
            assert_eq!(
                there,
                ours(rank),
                "interdit : écrase ce qui n'est pas de nous"
            );
            assert!(
                self.before_show.is_none() || self.back.is_some_and(|frames| frames >= 2),
                "interdit : table rendue sans avoir vu l'écran balayé"
            );
        }
        self.writes += 1;
        self.unsettled[1] = true;
        if self.faults.stuck == Some(rank) || !posing && self.faults.stuck_back == Some(rank) {
            return;
        }
        self.table[index as usize] = value;
        if posing && self.faults.rival == Some(rank) {
            self.table[index as usize] = RIVAL;
        }
        if let Some((by, shaken)) = self.faults.shaken
            && by == rank
            && posing
        {
            self.table[(FIRST + shaken) as usize] = 7;
        }
    }

    fn load(&mut self, offset: u64) -> u64 {
        self.access();
        if !self.unsettled[0] {
            self.unread.remove(&offset);
        }
        self.peek(offset)
    }

    fn store(&mut self, offset: u64, value: u64) {
        let image = IMAGES_AT[0]..IMAGES_AT[0] + u64::from(PAGES) * 4096;
        self.access();
        assert!(
            image.contains(&offset),
            "interdit : mémoire volée à {offset:#x}"
        );
        assert_eq!(self.tried, 0, "interdit : table déjà touchée");
        self.writes += 1;
        self.unsettled[0] = true;
        self.unread.insert(offset);
        let lost = |(from, to): (u64, u64)| (from..to).contains(&offset);
        if !self.faults.lost.is_some_and(lost) {
            self.poke(offset, value);
        }
    }

    fn settle(&mut self) {
        self.unsettled = [false; 2];
    }
}

impl Clock for Machine {
    fn now(&mut self) -> Option<u64> {
        let now = if self.faults.stopped {
            5_000_000_000
        } else if self.faults.creep {
            5_000_000_000 + u64::from(self.pauses)
        } else {
            self.now
        };
        (!self.faults.clockless).then_some(now)
    }

    fn pause(&mut self, ns: u64) {
        self.access();
        self.pauses += 1;
        assert!(self.pauses < 20_000, "attente sans fin");
        let before = self.now / FRAME;
        self.now += ns;
        for _ in before..self.now / FRAME {
            self.refresh();
        }
    }
}
