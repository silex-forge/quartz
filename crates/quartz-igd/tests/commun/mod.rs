//! Carte simulée des essais : des registres, la table globale en mémoire
//! volée, et un balayage qui ne prend une nouvelle adresse qu'au
//! rafraîchissement.
#![allow(dead_code)]

use std::collections::BTreeMap;

use quartz_igd::regs;
use quartz_igd::{Registers, Surface};

/// Base de la table globale et de la mémoire volée de la carte simulée.
pub const TABLE: u64 = 0x6000_0000;
pub const DATA: u64 = TABLE + (8 << 20);
/// Adresse graphique de l'image du micrologiciel : haute, comme la pose le
/// micrologiciel de ces puces.
pub const HOME: u32 = 0xF000_0000;
pub const WIDTH: u32 = 3200;
pub const HEIGHT: u32 = 2000;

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
            (regs::STOLEN_RESERVED, 3 << 7),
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
