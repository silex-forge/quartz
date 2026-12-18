//! Une puce RTL8851B simulée, juste assez pour les séquences de la crate :
//! des registres de 32 bits, le bus série du quartz (XTAL SI), l'efuse
//! lu octet par octet et les bits que la mise sous tension attend.
#![allow(
    dead_code,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation
)]

use std::collections::BTreeMap;

use quartz_rtw89::Host;

pub const SYS_PW_CTRL: u32 = 0x04;
pub const EFUSE_CTRL: u32 = 0x30;
pub const XTAL_SI_CTRL: u32 = 0x270;
pub const IC_PWR_STATE: u32 = 0x3F0;

/// Une écriture vue par la puce : adresse, valeur, largeur en octets.
pub type Write = (u32, u32, u8);

pub struct Sim {
    pub regs: BTreeMap<u32, u32>,
    pub xtal: [u8; 256],
    pub efuse: Vec<u8>,
    /// Le bus du quartz ne répond plus.
    pub si_stuck: bool,
    /// L'efuse ne se dit jamais prêt.
    pub efuse_stuck: bool,
    /// La puce ne s'allume pas (RDY_SYSPWR jamais levé).
    pub no_power: bool,
    /// La MAC refuse de s'éteindre (APFM_OFFMAC ne retombe pas).
    pub stuck_on: bool,
    /// Toutes les écritures, dans l'ordre.
    pub writes: Vec<Write>,
    /// Microsecondes d'attente demandées.
    pub waited: u64,
    /// Tout est à un : pas de puce derrière le BAR.
    pub dead: bool,
}

impl Sim {
    pub fn new() -> Self {
        let mut regs = BTreeMap::new();
        // Version CBV (1) aux bits 12 à 15 de SYS_CFG1.
        regs.insert(0xF0, 0x0000_1000);
        // Puce éteinte : RDY_SYSPWR présent, MAC éteint.
        regs.insert(SYS_PW_CTRL, 0x0002_0000);
        let mut xtal = [0u8; 256];
        xtal[0x41] = 0x30;
        Self {
            regs,
            xtal,
            efuse: vec![0xFF; 1536],
            si_stuck: false,
            efuse_stuck: false,
            no_power: false,
            stuck_on: false,
            writes: Vec::new(),
            waited: 0,
            dead: false,
        }
    }

    pub fn reg(&self, offset: u32) -> u32 {
        self.regs.get(&offset).copied().unwrap_or(0)
    }

    /// Les écritures à `offset`, dans l'ordre.
    pub fn writes_to(&self, offset: u32) -> Vec<u32> {
        self.writes
            .iter()
            .filter(|(at, _, _)| *at == offset)
            .map(|(_, value, _)| *value)
            .collect()
    }

    fn written(&mut self, offset: u32, value: u32) {
        match offset {
            XTAL_SI_CTRL => {
                if value & 0x8000_0000 == 0 || self.si_stuck {
                    self.regs.insert(offset, value);
                    return;
                }
                let address = (value & 0xFF) as usize;
                let data = ((value >> 8) & 0xFF) as u8;
                let mask = ((value >> 16) & 0xFF) as u8;
                let mode = (value >> 24) & 3;
                let shown = if mode == 1 {
                    self.xtal[address]
                } else {
                    self.xtal[address] = self.xtal[address] & !mask | data & mask;
                    data
                };
                // Le résultat garde l'adresse et la donnée, le bit de
                // demande retombe.
                let kept = (value & 0xFF) | u32::from(shown) << 8;
                self.regs.insert(offset, kept);
            }
            EFUSE_CTRL => {
                let address = ((value >> 16) & 0x7FF) as usize;
                let byte = self.efuse.get(address).copied().unwrap_or(0xFF);
                let ready = if self.efuse_stuck { 0 } else { 0x2000_0000 };
                self.regs
                    .insert(offset, value & !0x2000_00FF | ready | u32::from(byte));
            }
            SYS_PW_CTRL => {
                let mut value = value;
                // APFN_ONMAC (bit 8) : la puce s'allume et retombe le bit.
                if value & 0x100 != 0 {
                    value &= !0x100;
                    let state = self.reg(IC_PWR_STATE) & !0x300 | 0x100;
                    self.regs.insert(IC_PWR_STATE, state);
                }
                // APFM_OFFMAC (bit 9) : la puce s'éteint.
                if value & 0x200 != 0 && !self.stuck_on {
                    value &= !0x200;
                    let state = self.reg(IC_PWR_STATE) & !0x300;
                    self.regs.insert(IC_PWR_STATE, state);
                }
                if self.no_power {
                    value &= !0x0002_0000;
                } else {
                    value |= 0x0002_0000;
                }
                self.regs.insert(offset, value);
            }
            _ => {
                self.regs.insert(offset, value);
            }
        }
    }
}

impl Host for Sim {
    fn read32(&mut self, offset: u32) -> u32 {
        if self.dead {
            return u32::MAX;
        }
        assert!(
            offset.is_multiple_of(4),
            "lecture de 32 bits mal alignée : {offset:#x}"
        );
        self.reg(offset)
    }

    fn write32(&mut self, offset: u32, value: u32) {
        assert!(
            offset.is_multiple_of(4),
            "écriture de 32 bits mal alignée : {offset:#x}"
        );
        self.writes.push((offset, value, 4));
        self.written(offset, value);
    }

    fn read8(&mut self, offset: u32) -> u8 {
        if self.dead {
            return u8::MAX;
        }
        let word = self.reg(offset & !3);
        (word >> ((offset & 3) * 8)) as u8
    }

    fn write8(&mut self, offset: u32, value: u8) {
        self.writes.push((offset, u32::from(value), 1));
        let aligned = offset & !3;
        let shift = (offset & 3) * 8;
        let word = self.reg(aligned) & !(0xFF << shift) | u32::from(value) << shift;
        self.written(aligned, word);
    }

    fn pause(&mut self, microseconds: u32) {
        self.waited += u64::from(microseconds);
    }
}
