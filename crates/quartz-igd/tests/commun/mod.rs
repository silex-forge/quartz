//! Carte simulée des essais : des registres qui ne se lisent que, un
//! balayage et une horloge.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    dead_code,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::unwrap_used
)]

use std::collections::BTreeMap;

use quartz_igd::{Clock, Registers, regs};

/// Base de la table globale et de la mémoire volée de la carte simulée.
pub const TABLE: u64 = 0x6000_0000;
pub const DATA: u64 = TABLE + (8 << 20);
/// Adresse graphique de l'image du micrologiciel : haute, comme la pose le
/// micrologiciel de ces puces.
pub const HOME: u32 = 0xF000_0000;
pub const WIDTH: u32 = 1920;
pub const HEIGHT: u32 = 1200;

/// Soixante rafraîchissements par seconde, ou presque.
const FRAME: u64 = 16_000_000;

#[derive(Clone)]
pub struct Card {
    pub registers: BTreeMap<u32, u32>,
    /// Vrai : le balayage n'avance plus.
    pub frozen: bool,
    /// Vrai : l'horloge ne répond pas.
    pub timeless: bool,
    /// L'attente dit avoir manqué l'heure ; l'horloge répond de nouveau après.
    pub refused: bool,
    /// Vrai : l'attente rend la main au dixième de sa durée.
    pub hasty: bool,
    /// Ce qui change pendant l'attente.
    pub later: Option<(u32, u32)>,
    /// Des lectures qui mentent : leur rang, et ce qu'elles rendent.
    pub glitches: Vec<(usize, u32)>,
    /// Ce que l'attente dure en plus, en nanosecondes.
    pub late: u64,
    now: u64,
    /// Les registres lus, dans l'ordre.
    pub reads: Vec<u32>,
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
            frozen: false,
            timeless: false,
            refused: false,
            hasty: false,
            later: None,
            glitches: Vec::new(),
            late: 0,
            now: 1_000,
            reads: Vec::new(),
        }
    }

    pub fn set(&mut self, offset: u32, value: u32) {
        self.registers.insert(offset, value);
    }
}

impl Registers for Card {
    fn read(&mut self, offset: u32) -> u32 {
        let rank = self.reads.len();
        self.reads.push(offset);
        if let Some(&(_, value)) = self.glitches.iter().find(|(at, _)| *at == rank) {
            return value;
        }
        self.registers.get(&offset).copied().unwrap_or(0)
    }
}

impl Clock for Card {
    fn now(&mut self) -> Option<u64> {
        (!self.timeless).then_some(self.now)
    }

    fn pause(&mut self, ns: u64) -> bool {
        let ns = if self.hasty { ns / 10 } else { ns };
        self.now += ns + self.late;
        if !self.frozen {
            let frame = self.registers[&regs::PIPE_FRMCOUNT];
            let passed = (ns / FRAME) as u32;
            self.set(regs::PIPE_FRMCOUNT, frame.wrapping_add(passed));
        }
        if let Some((offset, value)) = self.later {
            self.set(offset, value);
        }
        !self.timeless && !self.refused
    }
}
