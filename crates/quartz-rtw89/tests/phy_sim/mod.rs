//! Une RTL8851B simulée pour la bande de base et la radio : registres de
//! 32 bits, bus série du quartz, bus SWSI et fenêtre directe de la radio A
//! sur une même mémoire de registres RF de 20 bits.
#![allow(
    dead_code,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation
)]

use std::collections::BTreeMap;

use quartz_rtw89::Host;

pub const XTAL_SI_CTRL: u32 = 0x270;
pub const CMAC_FUNC_EN: u32 = 0xc000;
pub const BB: u32 = 0x10000;
pub const SWSI_DATA: u32 = BB + 0x370;
pub const SWSI_BIT_MASK: u32 = BB + 0x374;
pub const SWSI_READ_ADDR: u32 = BB + 0x378;
pub const SWSI: u32 = BB + 0x174c;
pub const RF_DIRECT: u32 = BB + 0xe000;

pub struct Sim {
    pub regs: BTreeMap<u32, u32>,
    pub xtal: [u8; 256],
    /// Registres RF du chemin A (8 bits d'adresse, 20 bits de donnée).
    pub rf: [u32; 256],
    /// Registre RF dont la lecture SWSI est en cours.
    pub rf_read: u8,
    /// Le bus SWSI reste occupé.
    pub swsi_stuck: bool,
    /// Le synthétiseur se verrouille (RF 0xc5 bit 15).
    pub lock: bool,
    /// Bits d'état RF ajoutés à chaque lecture (fins de calibration,
    /// résultats mesurés), jamais écrits.
    pub rf_or: [u32; 256],
    /// Toutes les écritures de 32 bits, dans l'ordre.
    pub writes: Vec<(u32, u32)>,
    /// Écritures RF (adresse, valeur) par SWSI ou fenêtre directe.
    pub rf_writes: Vec<(u8, u32)>,
    /// Microsecondes attendues.
    pub waited: u64,
    /// Réponse du micrologiciel aux commandes par registres : numéro de
    /// la réponse, ou `None` pour un micrologiciel muet.
    pub fw_reply: Option<u8>,
    /// Commandes reçues par registres (`R_AX_H2CREG_DATA0..3`).
    pub h2c_regs: Vec<[u32; 4]>,
    /// Lecture d'un registre de 32 bits calculée par l'essai (rapports
    /// du moteur de calibration selon la sélection écrite) ; `None` : la
    /// valeur rangée.
    pub hook: Option<fn(&Sim, u32) -> Option<u32>>,
}

/// `R_AX_H2CREG_DATA0`, `R_AX_H2CREG_CTRL`, `R_AX_C2HREG_DATA0`,
/// `R_AX_C2HREG_CTRL`.
pub const H2CREG_DATA0: u32 = 0x8140;
pub const H2CREG_CTRL: u32 = 0x8160;
pub const C2HREG_DATA0: u32 = 0x8150;
pub const C2HREG_CTRL: u32 = 0x8164;

impl Sim {
    pub fn new() -> Self {
        let mut regs = BTreeMap::new();
        regs.insert(CMAC_FUNC_EN, 0x4000_0000);
        Self {
            regs,
            xtal: [0; 256],
            rf: [0; 256],
            rf_read: 0,
            swsi_stuck: false,
            lock: true,
            rf_or: [0; 256],
            writes: Vec::new(),
            rf_writes: Vec::new(),
            waited: 0,
            fw_reply: Some(4),
            h2c_regs: Vec::new(),
            hook: None,
        }
    }

    /// Le micrologiciel lit une commande déposée dans les registres : il
    /// la note, libère la boîte et répond (en-tête seul, longueur 1 mot).
    fn h2c_reg(&mut self) {
        let words = [0, 4, 8, 12].map(|at| self.reg(H2CREG_DATA0 + at));
        self.h2c_regs.push(words);
        let ctrl = self.reg(H2CREG_CTRL) & !0xff;
        self.regs.insert(H2CREG_CTRL, ctrl);
        if let Some(id) = self.fw_reply {
            self.regs.insert(C2HREG_DATA0, u32::from(id) | 1 << 8);
            let ctrl = self.reg(C2HREG_CTRL) & !0xff | 1;
            self.regs.insert(C2HREG_CTRL, ctrl);
        }
    }

    pub fn reg(&self, offset: u32) -> u32 {
        self.regs.get(&offset).copied().unwrap_or(0)
    }

    pub fn bb(&self, addr: u32) -> u32 {
        self.reg(BB + addr)
    }

    fn rf_store(&mut self, addr: u8, value: u32) {
        let value = value & 0xfffff;
        self.rf[usize::from(addr)] = value;
        self.rf_writes.push((addr, value));
    }

    fn rf_load(&self, addr: u8) -> u32 {
        if addr == 0xc5 && self.lock {
            return self.rf[0xc5] | 0x8000;
        }
        self.rf[usize::from(addr)] | self.rf_or[usize::from(addr)]
    }
}

impl Host for Sim {
    fn read32(&mut self, offset: u32) -> u32 {
        match offset {
            SWSI => {
                let busy = if self.swsi_stuck { 0x0300_0000 } else { 0 };
                busy | 0x0400_0000 | self.rf_load(self.rf_read)
            }
            o if (RF_DIRECT..RF_DIRECT + 0x400).contains(&o) => {
                self.rf_load(((o - RF_DIRECT) >> 2) as u8)
            }
            _ => match self.hook.and_then(|hook| hook(self, offset)) {
                Some(value) => value,
                None => self.reg(offset),
            },
        }
    }

    fn write32(&mut self, offset: u32, value: u32) {
        self.writes.push((offset, value));
        match offset {
            XTAL_SI_CTRL => {
                let addr = value as u8;
                let data = (value >> 8) as u8;
                let mask = (value >> 16) as u8;
                if (value >> 24) & 0x3 == 0 {
                    let old = self.xtal[usize::from(addr)];
                    self.xtal[usize::from(addr)] = old & !mask | data & mask;
                    self.regs.insert(offset, value & 0x7fff_ffff);
                } else {
                    let data = self.xtal[usize::from(addr)];
                    self.regs
                        .insert(offset, (value & 0x7fff_00ff) | u32::from(data) << 8);
                }
            }
            SWSI_DATA => {
                let addr = ((value >> 20) & 0xff) as u8;
                let data = value & 0xfffff;
                if value & 0x8000_0000 != 0 {
                    let mask = self.reg(SWSI_BIT_MASK) & 0xfffff;
                    let old = self.rf[usize::from(addr)];
                    self.rf_store(addr, old & !mask | data & mask);
                } else {
                    self.rf_store(addr, data);
                }
                self.regs.insert(offset, value);
            }
            SWSI_READ_ADDR => {
                self.rf_read = value as u8;
                self.regs.insert(offset, value);
            }
            o if (RF_DIRECT..RF_DIRECT + 0x400).contains(&o) => {
                self.rf_store(((o - RF_DIRECT) >> 2) as u8, value);
            }
            _ => {
                self.regs.insert(offset, value);
            }
        }
    }

    fn read8(&mut self, offset: u32) -> u8 {
        (self.reg(offset & !3) >> ((offset & 3) * 8)) as u8
    }

    fn write8(&mut self, offset: u32, value: u8) {
        let base = offset & !3;
        let shift = (offset & 3) * 8;
        let old = self.reg(base);
        self.regs
            .insert(base, old & !(0xff << shift) | u32::from(value) << shift);
        if offset == H2CREG_CTRL && value & 1 != 0 {
            self.h2c_reg();
        }
    }

    fn read16(&mut self, offset: u32) -> u16 {
        (self.reg(offset & !3) >> ((offset & 2) * 8)) as u16
    }

    fn write16(&mut self, offset: u32, value: u16) {
        let base = offset & !3;
        let shift = (offset & 2) * 8;
        let old = self.reg(base);
        self.regs
            .insert(base, old & !(0xffff << shift) | u32::from(value) << shift);
    }

    fn pause(&mut self, microseconds: u32) {
        self.waited += u64::from(microseconds);
    }
}
