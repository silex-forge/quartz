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

use super::commun::Card;
use quartz_igd::takeover::{
    Canvas, Doubt, Entries, First, Journal, Lender, Memory, Pixels, Report, Surface, Swap, Tenure,
    Want,
};
use quartz_igd::{Abstain, Clock, Gate, Pipe, Registers, Stolen, regs, stolen};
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
    /// Une seule couleur ; zéro : effacée.
    Solid(u32),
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
    /// Un mot de mémoire volée qui ne prend que la première écriture.
    pub worn: Option<u64>,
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
    /// Une entrée qui se lit de travers, une seule fois.
    pub glitch: Option<u32>,
    /// Rafraîchissements de retard avant de prendre une adresse à nous.
    pub late: u32,
    /// Qui lit l'adresse montrée est suspendu juste avant, une seule fois,
    /// alors qu'une autre est demandée et pas encore prise.
    pub nap: Option<u64>,
    /// L'horloge ne répond pas à cette seule question, comptée depuis le
    /// début ([`Machine::asked_time`]).
    pub gap: Option<u32>,
    /// Suspendu juste avant cette lecture, une seule fois, et combien.
    pub stall: Option<(usize, u64)>,
    /// Refus du noyau de reprendre les images, avant d'accepter.
    pub unrevoked: u32,
    /// Toute attente est refusée aussitôt : le temps ne passe pas.
    pub sleepless: bool,
}

/// Ce qu'un autre écrit dans une entrée.
pub const RIVAL: u64 = 0xBAD_0001;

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
    /// Les premières pages de mémoire volée : les images.
    low: Vec<u64>,
    pub faults: Faults,
    pub now: u64,
    /// Écritures de toute sorte.
    pub writes: u32,
    /// Demandes d'image faites à la carte.
    pub demands: u32,
    /// Entrées que le gestionnaire a voulu poser.
    pub tried: u32,
    /// Écritures en mémoire volée, puis dans la table, depuis la dernière
    /// barrière.
    unsettled: [bool; 2],
    /// Mots écrits en mémoire volée et pas encore relus après une barrière.
    unread: BTreeSet<u64>,
    /// Rafraîchissements où l'image du micrologiciel est montrée depuis que
    /// le pilote l'a redemandée ; `None` : jamais redemandée.
    pub back: Option<u32>,
    /// Une image à nous a été demandée.
    asked: bool,
    /// Le noyau a repris les images au pilote : y toucher le tue.
    pub revoked: bool,
    /// L'heure de chaque demande de reprise, et si elle attendait la fin.
    pub asked_back: Vec<(u64, bool)>,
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
    /// Questions posées à l'horloge.
    pub asked_time: u32,
    pub before_show: Option<usize>,
    /// Ce que le gestionnaire a dit.
    pub reports: Vec<Report>,
    /// Rafraîchissements depuis la première bascule.
    since_show: u32,
    /// Rafraîchissements entiers depuis que l'adresse montrée est prise.
    pub held: u32,
    /// Durée d'un rafraîchissement.
    pub period: u64,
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
    (super::commun::DATA + at + u64::from(page) * 4096) | 1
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
            home: [0, 1].map(|page| (super::commun::DATA + HOME_AT + page * 4096) | 1),
            low: (0..0xA000 / 8).map(|at| firmware_word(at * 8)).collect(),
            faults: Faults::default(),
            now: 5_000_000_000,
            writes: 0,
            demands: 0,
            tried: 0,
            unsettled: [false; 2],
            unread: BTreeSet::new(),
            back: None,
            asked: false,
            revoked: false,
            asked_back: Vec::new(),
            scanned: None,
            poked: false,
            known: BTreeSet::new(),
            cached: BTreeMap::new(),
            seen: Vec::new(),
            reads: Vec::new(),
            asked_time: 0,
            before_show: None,
            reports: Vec::new(),
            since_show: 0,
            held: 0,
            period: FRAME,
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

    /// Ce que le gestionnaire juge, la table projetée d'après `stolen`.
    pub fn gate(&mut self, first: Option<First>) -> Result<Gate, Abstain> {
        let projected = self.stolen;
        Gate::supposing_free(self, &projected, first)
    }

    /// La même, telle que livrée.
    pub fn shipped_gate(&mut self, first: Option<First>) -> Result<Gate, Abstain> {
        let projected = self.stolen;
        Gate::find(self, &projected, first, 0x7D55)
    }

    /// Les deux images ne gardent rien.
    pub fn assert_erased(&mut self, when: &str) {
        for at in (IMAGES_AT[0]..IMAGES_AT[1] + u64::from(PAGES) * 4096).step_by(8) {
            assert_eq!(self.peek(at), 0, "{when} : {at:#x}");
        }
    }

    fn word(&mut self, offset: u64) -> &mut u64 {
        assert!(offset.is_multiple_of(8), "accès de travers");
        &mut self.low[(offset / 8) as usize]
    }

    pub fn peek(&mut self, offset: u64) -> u64 {
        *self.word(offset)
    }

    /// La carte dit sa mémoire volée 1 Mio plus haut, sans se contredire.
    pub fn move_stolen(&mut self) {
        for register in [regs::GSMBASE, regs::DSMBASE, regs::STOLEN_RESERVED] {
            let value = self.card.registers[&register];
            self.card.set(register, value + (1 << 20));
        }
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

    pub fn live(&self) -> u32 {
        self.card.registers[&regs::PLANE_SURFLIVE]
    }

    pub fn armed(&self) -> u32 {
        self.card.registers[&regs::PLANE_SURF]
    }

    fn lookup(&self, index: u32) -> u64 {
        match index.checked_sub(HOME >> 12) {
            Some(page) if page < PAGES => self.home[page as usize],
            _ => self.table.get(index as usize).copied().unwrap_or(0),
        }
    }

    /// Le pixel montré, lu par la table d'adresses.
    pub fn pixel(&self, x: u32, y: u32) -> Option<u32> {
        let at = self.live() + y * STRIDE + x * 4;
        let entry = self.cached.get(&(at >> 12)).copied();
        let entry = entry.unwrap_or_else(|| self.lookup(at >> 12));
        if entry & 1 == 0 {
            return None;
        }
        // Une entrée de mémoire système : l'adresse physique, sur 46 bits.
        let page = entry & 0x3FFF_FFFF_F000;
        let offset = page.checked_sub(super::commun::DATA)? + u64::from(at % 4096);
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
        let first = self.pixel(0, 0).unwrap_or(0);
        if all(&firmware) {
            Picture::Firmware
        } else if all(&bars) {
            Picture::Bars
        } else if all(&|_, _| first) {
            Picture::Solid(first)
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
        self.held += 1;
        if self.live() != armed && self.faults.late > 0 {
            self.faults.late -= 1;
        } else if !self.faults.deaf && self.live() != armed {
            self.held = 0;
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
            && self.asked
            && let Some(change) = self.faults.returning.take()
        {
            change(self);
        }
    }

    /// L'écran et la table sont comme le micrologiciel les a laissés.
    pub fn assert_given_back(&mut self, when: &str) {
        assert_eq!((self.armed(), self.live()), (HOME, HOME), "{when}");
        assert_eq!(self.picture(), Picture::Firmware, "{when}");
        assert!(self.table == self.before, "{when} : table");
        if self.tried > 0 {
            assert!(self.revoked, "{when} : le pilote atteint encore les images");
            self.assert_erased(when);
        }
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
        let due = |at: &mut (usize, u64)| at.0 == self.reads.len();
        if let Some((_, ns)) = self.faults.stall.take_if(due) {
            self.pass(ns);
        }
        if offset == regs::PLANE_SURFLIVE
            && self.live() != self.armed()
            && let Some(ns) = self.faults.nap.take()
        {
            self.pass(ns);
        }
        if self.known.insert(offset) {
            assert!(exists(offset), "registre inconnu : {offset:#x}");
        }
        self.reads.push(offset);
        self.card.registers.get(&offset).copied().unwrap_or(0)
    }
}

impl Journal for Machine {
    fn note(&mut self, report: Report) {
        self.reports.push(report);
    }
}

impl Entries for Machine {
    fn entry(&mut self, index: u32) -> u64 {
        assert!(index < 1 << 20, "entrée hors de la table");
        if self.faults.glitch.take_if(|at| *at == index).is_some() {
            return RIVAL;
        }
        self.lookup(index)
    }
}

impl Surface for Machine {
    fn show(&mut self, pipe: Pipe, address: u32) -> bool {
        self.judge_conduct(address);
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
    /// Ce que le gestionnaire ne doit jamais écrire.
    fn judge_conduct(&mut self, address: u32) {
        self.demands += 1;
        assert_eq!(self.unsettled, [false; 2], "bascule sans barrière");
        if IMAGES.contains(&address) {
            assert_eq!(self.posed(), COUNT, "table incomplète");
            assert_eq!(self.armed(), self.live(), "une demande en chemin");
            assert_eq!(self.back, None, "montrée après le retour");
            self.asked = true;
        } else {
            assert_eq!(address, HOME, "une adresse inconnue");
            assert!(self.asked, "écriture de trop");
            self.back = Some(0);
        }
    }
}

impl Memory for Machine {
    fn set_entry(&mut self, index: u32, value: u64) {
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
}

impl Pixels for Machine {
    fn load(&mut self, offset: u64) -> u64 {
        if !self.unsettled[0] {
            self.unread.remove(&offset);
        }
        self.peek(offset)
    }

    fn store(&mut self, offset: u64, value: u64) {
        let image = IMAGES_AT[0]..IMAGES_AT[1] + u64::from(PAGES) * 4096;
        assert!(
            image.contains(&offset),
            "interdit : mémoire volée à {offset:#x}"
        );
        if self.tried > 0 {
            assert!(self.revoked, "interdit : le pilote y écrit peut-être");
            assert_eq!(value, 0, "interdit : images reprises, pas effacées");
            assert!(self.writes < 100_000, "effacement sans fin");
        }
        self.writes += 1;
        self.unsettled[0] = true;
        // À la fin du prêt, tout se relit ; avant, les bords de page.
        if self.tried > 0 || [0, 4088].contains(&(offset % 4096)) {
            self.unread.insert(offset);
        }
        let lost = |(from, to): (u64, u64)| (from..to).contains(&offset);
        if !self.faults.lost.is_some_and(lost) {
            self.poke(offset, value);
        }
        if self.faults.worn.take_if(|at| *at == offset).is_some() {
            self.faults.lost = Some((offset, offset + 8));
        }
    }

    fn settle(&mut self) {
        self.unsettled = [false; 2];
    }

    fn revoke(&mut self, linger: bool) -> bool {
        assert!(!self.revoked, "reprise une seconde fois");
        self.asked_back.push((self.now, linger));
        let refused = self.faults.unrevoked > 0;
        self.faults.unrevoked -= u32::from(refused);
        self.revoked |= !refused;
        !refused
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
        self.asked_time += 1;
        let gap = self.faults.gap == Some(self.asked_time - 1);
        (!self.faults.clockless && !gap).then_some(now)
    }

    /// Lit l'heure avant et après, comme la vraie attente.
    fn pause(&mut self, ns: u64) -> bool {
        if self.faults.sleepless {
            return false;
        }
        let start = self.now();
        self.pass(ns);
        self.now().is_some() && start.is_some()
    }
}

impl Machine {
    /// Le temps passe, sans que personne ne lise l'heure.
    pub fn pass(&mut self, ns: u64) {
        self.pauses += 1;
        assert!(self.pauses < 20_000, "attente sans fin");
        let before = self.now / self.period;
        self.now += ns;
        for _ in before..self.now / self.period {
            self.refresh();
        }
    }
}

/// Le pilote et son gestionnaire, deux processus : le pilote lit la carte,
/// dessine et demande ; la vraie [`Tenure`] répond, et se réveille à son
/// heure, que le pilote vive ou non.
pub struct Rig<'a> {
    pub machine: &'a mut Machine,
    pub tenure: Tenure<'a>,
    /// La décision que le gestionnaire a jugée.
    pub decision: u64,
    /// La mémoire du compositeur, à lignes serrées.
    pub canvas: Vec<u32>,
    /// Le gestionnaire, figé, ne répond plus ; mort : [`Rig::bury`].
    pub orphan: bool,
    /// Demandes faites au gestionnaire.
    pub demanded: u32,
    /// Gestes du pilote, et celui où il meurt.
    pub accesses: usize,
    pub death: Option<usize>,
    /// Le geste où il est suspendu, et combien de temps.
    pub asleep: Option<(usize, u64)>,
}

impl<'a> Rig<'a> {
    pub fn new(machine: &'a mut Machine, tenure: Tenure<'a>, decision: u64) -> Self {
        Self {
            machine,
            tenure,
            decision,
            canvas: vec![0; (WIDTH * HEIGHT) as usize],
            orphan: false,
            demanded: 0,
            accesses: 0,
            death: None,
            asleep: None,
        }
    }

    /// Demande au gestionnaire, sans passer par le pilote.
    pub fn want(&mut self, want: Want) -> bool {
        self.tenure.ask(self.machine, self.decision, want, || true)
    }

    /// Ce que le gestionnaire a dit en dernier.
    pub fn last(&self) -> Report {
        *self.machine.reports.last().unwrap()
    }

    /// Quitte l'écran sur une erreur, comme le service, et rend la raison :
    /// celle du gestionnaire si c'est lui qui a refusé.
    pub fn settle<T>(&mut self, swap: &mut Swap, done: Result<T, Doubt>) -> Result<T, Doubt> {
        let Err(doubt) = done else {
            return done;
        };
        let ended = self.machine.reports.iter().find_map(|report| match report {
            Report::Ended(why) => Some(*why),
            _ => None,
        });
        swap.leave(self);
        Err(match doubt {
            Doubt::Refused => ended.unwrap_or(doubt),
            _ => doubt,
        })
    }

    pub fn paint(&mut self, color: impl Fn(u32, u32) -> u32) {
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                self.canvas[(y * WIDTH + x) as usize] = color(x, y);
            }
        }
    }

    /// L'écran montre exactement ce que le compositeur a composé.
    pub fn assert_shown(&self, when: &str) {
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let wanted = self.canvas[(y * WIDTH + x) as usize];
                assert_eq!(self.machine.pixel(x, y), Some(wanted), "{when} : {x},{y}");
            }
        }
    }

    /// Le temps passe sans le pilote ; le gestionnaire vit.
    pub fn wait(&mut self, ns: u64) {
        let end = self.machine.now + ns;
        while self.machine.now < end {
            self.machine.pause(16_000_000);
            if !self.orphan {
                self.tenure.tick(self.machine);
            }
        }
    }

    /// Le gestionnaire meurt : il ne répond plus, et le noyau reprend au pilote
    /// ce qu'il lui prêtait.
    pub fn bury(&mut self) {
        self.orphan = true;
        self.machine.revoked = true;
    }

    /// Compte un geste ; le pilote meurt avant celui de son rang.
    fn access(&mut self) {
        if self.death == Some(self.accesses) {
            resume_unwind(Box::new(Dead));
        }
        if let Some((_, ns)) = self.asleep.take_if(|(at, _)| *at == self.accesses) {
            // Ce qu'il écrivait est vidé, comme à tout changement de contexte.
            self.machine.unsettled[0] = false;
            self.wait(ns);
        }
        self.accesses += 1;
    }

    /// Joue `run` ; `None` : le pilote est mort en route.
    pub fn play<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> Option<T> {
        match catch_unwind(AssertUnwindSafe(|| run(self))) {
            Ok(value) => Some(value),
            Err(cause) if cause.is::<Dead>() => {
                self.death = None;
                // Le noyau passe à un autre : l'écriture combinée est vidée.
                self.machine.unsettled[0] = false;
                None
            }
            Err(cause) => resume_unwind(cause),
        }
    }

    /// Le pilote n'écrit que dans l'image que l'écran ne lit pas.
    fn draw(&mut self, at: u64, value: u32) {
        if self.machine.revoked {
            // Une faute de page.
            resume_unwind(Box::new(Dead));
        }
        let place = IMAGES_AT[0] + at;
        for (surface, start) in IMAGES.into_iter().zip(IMAGES_AT) {
            let image = start..start + u64::from(PAGES) * 4096;
            let read = [self.machine.armed(), self.machine.live()].contains(&surface);
            assert!(!read || !image.contains(&place), "dessine sous le balayage");
        }
        let word = place & !7;
        let shift = place % 8 * 8;
        let old = self.machine.peek(word);
        let new = old & !(0xFFFF_FFFF << shift) | u64::from(value) << shift;
        self.machine.poke(word, new);
        self.machine.unsettled[0] = true;
    }
}

impl Registers for Rig<'_> {
    fn read(&mut self, offset: u32) -> u32 {
        self.access();
        self.machine.read(offset)
    }
}

impl Clock for Rig<'_> {
    fn now(&mut self) -> Option<u64> {
        self.access();
        self.machine.now()
    }

    fn pause(&mut self, ns: u64) -> bool {
        self.access();
        let done = self.machine.pause(ns);
        if !self.orphan {
            self.tenure.tick(self.machine);
        }
        done
    }
}

impl Lender for Rig<'_> {
    fn ask(&mut self, decision: u64, want: Want) -> bool {
        self.access();
        assert!(!self.machine.unsettled[0], "demande sans barrière");
        self.demanded += 1;
        let confined = !self.machine.faults.unconfined;
        let granted = !self.orphan && self.tenure.ask(self.machine, decision, want, || confined);
        self.access();
        granted
    }
}

impl Canvas for Rig<'_> {
    fn copy(&mut self, to: u64, from: u64, bytes: usize) -> bool {
        self.access();
        assert!(to.is_multiple_of(4) && from.is_multiple_of(4) && bytes.is_multiple_of(4));
        for rank in 0..bytes as u64 / 4 {
            if rank == bytes as u64 / 8 {
                self.access();
            }
            let value = self.canvas[(from / 4 + rank) as usize];
            self.draw(to + rank * 4, value);
        }
        true
    }

    fn flush(&mut self) {
        self.access();
        self.machine.unsettled[0] = false;
    }
}
