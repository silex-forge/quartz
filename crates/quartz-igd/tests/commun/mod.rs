//! Carte simulée des essais : des registres, la table globale en mémoire
//! volée, et un balayage qui ne prend une nouvelle adresse qu'au
//! rafraîchissement.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    dead_code,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::unwrap_used
)]

use std::collections::BTreeMap;

use quartz_igd::{Canvas, Clock, Entries, Memory, Registers, Stolen, Surface, regs, stolen};

/// Base de la table globale et de la mémoire volée de la carte simulée.
pub const TABLE: u64 = 0x6000_0000;
pub const DATA: u64 = TABLE + (8 << 20);
/// Adresse graphique de l'image du micrologiciel : haute, comme la pose le
/// micrologiciel de ces puces.
pub const HOME: u32 = 0xF000_0000;
pub const WIDTH: u32 = 3200;
pub const HEIGHT: u32 = 2000;

#[derive(Clone)]
pub struct Card {
    pub registers: BTreeMap<u32, u32>,
    /// Drapeaux et origine des entrées de l'image du micrologiciel.
    pub like: u64,
    /// Vrai : le balayage n'avance plus.
    pub frozen: bool,
    /// Vrai : l'adresse écrite n'est jamais prise.
    pub deaf: bool,
    pub writes: Vec<u32>,
}

impl Card {
    /// L'état que laisse le micrologiciel, sur le tuyau A.
    pub fn new() -> Self {
        let registers = BTreeMap::from([
            (regs::GMD_ID_DISPLAY, 14 << 22 | 8),
            (regs::PWR_WELL_CTL1, 1 | 1 << 10),
            (regs::TRANSCONF, 0xC000_0000),
            (regs::TRANS_DDI_FUNC_CTL, 0x8000_0000),
            (regs::PIPESRC, (WIDTH - 1) << 16 | (HEIGHT - 1)),
            (regs::PLANE_CTL, 0x8000_0000 | 4 << 24),
            (regs::PLANE_STRIDE, WIDTH * 4 / 64),
            (regs::PLANE_SIZE, (HEIGHT - 1) << 16 | (WIDTH - 1)),
            (regs::PLANE_SURF, HOME),
            (regs::PLANE_SURFLIVE, HOME),
            (regs::PIPE_FRMCOUNT, 100),
            (regs::GGC, 4 << 8 | 0xC0),
            (regs::GSMBASE, 0x6000_0000),
            (regs::DSMBASE, 0x6080_0000),
            (regs::STOLEN_ACCESS, 1),
            // Les 8 derniers des 128 Mio.
            (regs::STOLEN_RESERVED, 0x6800_0000 | 3 << 7 | 1),
        ]);
        Self {
            registers,
            like: DATA | 1,
            frozen: false,
            deaf: false,
            writes: Vec::new(),
        }
    }

    pub fn set(&mut self, offset: u32, value: u32) {
        self.registers.insert(offset, value);
    }

    pub fn entry(&self, index: u32) -> u64 {
        let pages = (WIDTH * 4 * HEIGHT).div_ceil(4096);
        match index.checked_sub(HOME / 4096) {
            Some(page) if page < pages => self.like + u64::from(page) * 4096,
            _ => 0,
        }
    }

    /// Un rafraîchissement : l'adresse écrite devient l'adresse montrée.
    pub fn refresh(&mut self) {
        if self.frozen {
            return;
        }
        let frame = self.read(regs::PIPE_FRMCOUNT).wrapping_add(1);
        self.set(regs::PIPE_FRMCOUNT, frame);
        if !self.deaf {
            let armed = self.read(regs::PLANE_SURF);
            self.set(regs::PLANE_SURFLIVE, armed);
        }
    }

    pub fn live(&self) -> u32 {
        self.registers[&regs::PLANE_SURFLIVE]
    }
}

impl Registers for Card {
    fn read(&mut self, offset: u32) -> u32 {
        self.registers.get(&offset).copied().unwrap_or(0)
    }
}

impl Surface for Card {
    fn show(&mut self, offset: u32, address: u32) {
        assert_eq!(offset, regs::PLANE_SURF, "seule l'adresse du plan s'écrit");
        self.writes.push(address);
        self.set(offset, address);
    }
}

/// Soixante rafraîchissements par seconde, ou presque.
const FRAME: u64 = 16_000_000;

/// La machine entière vue du pilote : la carte, la table globale, la
/// mémoire volée, celle du compositeur et l'horloge. Un accès hors de sa
/// place est une panique, comme une faute de page l'est sur la vraie.
#[derive(Clone)]
pub struct Board {
    pub card: Card,
    pub stolen: Stolen,
    pub table: BTreeMap<u32, u64>,
    pub data: BTreeMap<u64, u64>,
    /// Écritures restantes avant la mort du pilote ; `None` : immortel.
    pub death: Option<u32>,
    /// Écritures demandées, partout.
    pub writes: u32,
    /// Une entrée de table qui n'accepte pas l'écriture.
    pub stuck: Option<u32>,
    /// Une entrée de table que toute écriture dérange.
    pub shaken: Option<u32>,
    /// Vrai : l'horloge ne répond pas.
    pub clockless: bool,
    /// Vrai : la mémoire du compositeur n'est plus lisible.
    pub clientless: bool,
    /// Ce que le compositeur a dessiné : change à chaque image.
    pub drawn: u64,
    pub now: u64,
    pub pauses: u32,
}

/// Le petit écran des essais entiers : deux pages par image, et des lignes
/// plus longues que l'image.
pub const SMALL: (u32, u32, u32) = (48, 32, 256);

impl Board {
    pub fn new() -> Self {
        let (width, height, stride) = SMALL;
        let mut card = Card::new();
        card.set(regs::PIPESRC, (width - 1) << 16 | (height - 1));
        card.set(regs::PLANE_SIZE, (height - 1) << 16 | (width - 1));
        card.set(regs::PLANE_STRIDE, stride / 64);
        let stolen = stolen(&mut card).unwrap();
        // Ce que le micrologiciel a laissé, partout différent.
        let mut table: BTreeMap<u32, u64> = (0..2048)
            .map(|index| (index, 0xABC0_0000_0000 + u64::from(index)))
            .collect();
        table.extend((0..2).map(|page| (HOME / 4096 + page, card.entry(HOME / 4096 + page))));
        Self {
            card,
            stolen,
            table,
            data: BTreeMap::new(),
            death: None,
            writes: 0,
            stuck: None,
            shaken: None,
            clockless: false,
            clientless: false,
            drawn: 1,
            now: 5_000_000_000,
            pauses: 0,
        }
    }

    fn may_write(&mut self) -> bool {
        self.writes += 1;
        match &mut self.death {
            Some(0) => false,
            Some(left) => {
                *left -= 1;
                true
            }
            None => true,
        }
    }

    /// Le mot que le compositeur a mis à `from`.
    pub fn client(&self, from: u64) -> u32 {
        (self.drawn << 24 | from) as u32
    }

    /// Le pixel que l'écran montre, lu comme la carte le lit : par la
    /// table d'adresses.
    pub fn pixel(&self, x: u32, y: u32) -> u32 {
        let at = self.card.live() + y * SMALL.2 + x * 4;
        let entry = self.table[&(at / 4096)];
        let offset = self.stolen.locate(entry).unwrap() + u64::from(at % 4096);
        let word = self.data.get(&(offset & !7)).copied().unwrap_or(0);
        (word >> (offset % 8 * 8)) as u32
    }

    /// Vrai si l'écran montre exactement ce que le compositeur a dessiné.
    pub fn shows_the_client(&self) -> bool {
        (0..SMALL.1).all(|y| {
            (0..SMALL.0).all(|x| self.pixel(x, y) == self.client(u64::from((y * SMALL.0 + x) * 4)))
        })
    }
}

impl Registers for Board {
    fn read(&mut self, offset: u32) -> u32 {
        self.card.read(offset)
    }
}

impl Surface for Board {
    fn show(&mut self, offset: u32, address: u32) {
        if self.may_write() {
            self.card.show(offset, address);
        }
    }
}

impl Entries for Board {
    fn entry(&mut self, index: u32) -> u64 {
        assert!(index < 1 << 20, "entrée hors de la table");
        self.table.get(&index).copied().unwrap_or(0)
    }
}

impl Memory for Board {
    fn set_entry(&mut self, index: u32, value: u64) {
        assert!(index < 1 << 20, "entrée hors de la table");
        assert!(
            ![HOME / 4096, HOME / 4096 + 1].contains(&index),
            "l'image du micrologiciel"
        );
        if self.may_write() && self.stuck != Some(index) {
            self.table.insert(index, value);
            if let Some(shaken) = self.shaken {
                self.table.insert(shaken, 0);
            }
        }
    }

    fn load(&mut self, offset: u64) -> u64 {
        assert!(offset.is_multiple_of(8) && offset < self.stolen.bytes);
        self.data.get(&offset).copied().unwrap_or(0)
    }

    fn store(&mut self, offset: u64, value: u64) {
        assert!(offset.is_multiple_of(8) && offset < self.stolen.bytes);
        assert!(offset >= 2 * 4096, "l'image du micrologiciel");
        if self.may_write() {
            self.data.insert(offset, value);
        }
    }

    fn settle(&mut self) {}
}

impl Canvas for Board {
    fn copy(&mut self, to: u64, from: u64, bytes: usize) -> bool {
        if self.clientless {
            return false;
        }
        assert!(from + bytes as u64 <= u64::from(SMALL.0 * 4 * SMALL.1));
        // Jamais dans l'image que le balayage lit.
        let live = self.table[&(self.card.live() / 4096)];
        let shown = self.stolen.locate(live).unwrap();
        assert!(!(shown..shown + 2 * 4096).contains(&to), "déchirure");
        if self.may_write() {
            for at in (0..bytes as u64).step_by(4) {
                let shift = (to + at) % 8 * 8;
                let pixel = u64::from(self.client(from + at)) << shift;
                let word = self.data.entry((to + at) & !7).or_insert(0);
                *word = *word & !(0xFFFF_FFFF << shift) | pixel;
            }
        }
        true
    }
}

impl Clock for Board {
    fn now(&mut self) -> Option<u64> {
        (!self.clockless).then_some(self.now)
    }

    fn pause(&mut self, ns: u64) {
        self.pauses += 1;
        assert!(self.pauses < 100_000, "attente sans fin");
        let before = self.now / FRAME;
        self.now += ns;
        if self.now / FRAME != before {
            self.card.refresh();
        }
    }
}
