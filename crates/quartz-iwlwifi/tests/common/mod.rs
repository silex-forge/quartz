// SPDX-License-Identifier: BSD-3-Clause
//! La carte simulée commune aux essais : registres CSR et bus
//! périphérique comme les décrit `iwlwifi` (`iwl_pcie_prepare_card_hw`,
//! `iwl_pcie_activate_nic`, `_iwl_trans_pcie_grab_nic_access`,
//! `get_crf_id`, `map_crf_id`), sur l'horloge de Basalte.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

pub mod ax211;
pub mod fichier;

use std::collections::HashMap;

use quartz_iwlwifi::csr::{
    CSR_GP_CNTRL, CSR_HW_IF_CONFIG_REG, CSR_HW_REV, CSR_HW_RF_ID, CSR_RESET,
    GP_CNTRL_GOING_TO_SLEEP, GP_CNTRL_INIT_DONE, GP_CNTRL_MAC_ACCESS_REQ, GP_CNTRL_MAC_CLOCK_READY,
    HBUS_TARG_PRPH_RADDR, HBUS_TARG_PRPH_RDAT, HBUS_TARG_PRPH_WADDR, HBUS_TARG_PRPH_WDAT,
    HW_IF_CONFIG_PCI_OWN_SET, RESET_MASTER_DISABLED, RESET_STOP_MASTER,
};
use quartz_iwlwifi::{Error, Host};
use quartz_wire::delay::{self, Clock, SPIN_MAX_NS};

/// `CSR_HW_REV` d'une MAC « ma » au pas B : type 0x44 aux bits 4 à 15,
/// pas 1 aux bits 0 à 3.
pub const MA_B0: u32 = 0x44 << 4 | 1;
/// `CSR_HW_RF_ID` d'une radio « gf » au pas A : type 0x10D aux bits 12 à
/// 23, pas 0 aux bits 8 à 11.
pub const GF_A0: u32 = 0x10D << 12;
/// `SD_REG_VER_GEN2`, `CNVI_AUX_MISC_CHIP`, et ces deux-là côté UMAC.
pub const SD_REG_VER_GEN2: u32 = 0x00A2_B800;
pub const CNVI_AUX_MISC_CHIP: u32 = 0x00A2_00B0;
pub const UMAC: u32 = 0x30_0000;
pub const WFPM_CTRL_REG: u32 = 0x00A0_3030 + UMAC;
pub const WFPM_OTP_CFG1_ADDR: u32 = 0x00A0_3098 + UMAC;

/// L'horloge de Basalte vue du pilote : `spin_delay` refuse au-delà de
/// 2 ms sans attendre, un sommeil finit au top suivant de l'horloge à
/// 1 000 Hz. La carte reçoit le temps que [`delay::pause`] attend
/// réellement, pas celui que l'identification demande.
#[derive(Default, Clone)]
pub struct Basalte {
    /// Temps écoulé, en ns.
    pub now: u64,
    /// Temps passé en attente active, en ns.
    pub spun: u64,
    /// L'horloge refuse tout.
    pub broken: bool,
}

impl Clock for Basalte {
    type Error = ();
    fn now(&mut self) -> Result<u64, ()> {
        if self.broken { Err(()) } else { Ok(self.now) }
    }
    fn spin(&mut self, ns: u64) -> Result<(), ()> {
        if self.broken || ns > SPIN_MAX_NS {
            return Err(());
        }
        self.now += ns;
        self.spun += ns;
        Ok(())
    }
    fn sleep_until(&mut self, deadline: u64) -> Result<(), ()> {
        self.now = self.now.max(deadline.div_ceil(1_000_000) * 1_000_000);
        Ok(())
    }
}

/// Une carte simulée : registres CSR, bus périphérique, horloge.
#[derive(Clone)]
pub struct Card {
    pub csr: HashMap<u32, u32>,
    pub prph: HashMap<u32, u32>,
    pub time: Basalte,
    /// Toutes les écritures de registres CSR, même sans carte, dans
    /// l'ordre.
    pub csr_writes: Vec<(u32, u32)>,
    /// Écritures de `CSR_HW_IF_CONFIG_REG` avant que la carte prenne
    /// `PCI_OWN_SET` (`None` : jamais).
    pub owned_after: Option<u32>,
    pub owner_writes: u32,
    /// La carte donne l'horloge à `INIT_DONE`, l'accès à `MAC_ACCESS_REQ`.
    pub clock: bool,
    pub access: bool,
    /// Adresse du bus périphérique demandée par la dernière écriture.
    pub raddr: u32,
    pub waddr: u32,
    /// Écritures sur le bus périphérique, dans l'ordre.
    pub prph_writes: Vec<(u32, u32)>,
    /// Lectures du bus périphérique faites sans l'accès à la MAC.
    pub prph_without_access: u32,
    /// Registres tout à un : la carte n'est plus là.
    pub gone: bool,
    /// Le système refuse toute attente d'au moins cette durée, en µs.
    pub refused_from: Option<u32>,
    /// La carte ne dit jamais sa maîtrise du bus arrêtée
    /// (`MASTER_DISABLED`).
    pub master_stuck: bool,
}

impl Card {
    pub fn ax211() -> Self {
        let mut csr = HashMap::new();
        csr.insert(CSR_HW_REV, MA_B0);
        csr.insert(CSR_HW_RF_ID, GF_A0);
        let mut prph = HashMap::new();
        prph.insert(SD_REG_VER_GEN2, 0x0041_0410);
        prph.insert(CNVI_AUX_MISC_CHIP, 0x0000_0910);
        prph.insert(WFPM_CTRL_REG, 0x0000_0001);
        prph.insert(WFPM_OTP_CFG1_ADDR, 0);
        Self {
            csr,
            prph,
            time: Basalte::default(),
            csr_writes: Vec::new(),
            owned_after: Some(0),
            owner_writes: 0,
            clock: true,
            access: true,
            raddr: 0,
            waddr: 0,
            prph_writes: Vec::new(),
            prph_without_access: 0,
            gone: false,
            refused_from: None,
            master_stuck: false,
        }
    }

    pub fn reg(&self, offset: u32) -> u32 {
        self.csr.get(&offset).copied().unwrap_or(0)
    }

    /// Temps écoulé, en µs.
    pub fn now(&self) -> u64 {
        self.time.now / 1000
    }

    pub fn wrote(&self, offset: u32, bits: u32) -> bool {
        self.csr_writes
            .iter()
            .any(|(at, value)| *at == offset && value & bits == bits)
    }

    pub fn awake(&self) -> bool {
        self.reg(CSR_GP_CNTRL) & GP_CNTRL_MAC_ACCESS_REQ != 0 && self.access
    }
}

impl Host for Card {
    fn read32(&mut self, offset: u32) -> u32 {
        if self.gone {
            return u32::MAX;
        }
        match offset {
            HBUS_TARG_PRPH_RDAT => {
                if !self.awake() {
                    self.prph_without_access += 1;
                }
                self.prph.get(&self.raddr).copied().unwrap_or(0)
            }
            CSR_RESET => {
                let value = self.reg(CSR_RESET);
                if value & RESET_STOP_MASTER == 0 || self.master_stuck {
                    value
                } else {
                    value | RESET_MASTER_DISABLED
                }
            }
            CSR_GP_CNTRL => {
                let mut value = self.reg(CSR_GP_CNTRL);
                if value & GP_CNTRL_INIT_DONE != 0 && self.clock {
                    value |= GP_CNTRL_MAC_CLOCK_READY;
                }
                if value & GP_CNTRL_MAC_ACCESS_REQ != 0 && !self.access {
                    // Ni prête ni éveillée : l'accès ne vient pas.
                    value = value & !GP_CNTRL_MAC_CLOCK_READY | GP_CNTRL_GOING_TO_SLEEP;
                }
                value
            }
            _ => self.reg(offset),
        }
    }

    fn write32(&mut self, offset: u32, value: u32) {
        if !matches!(
            offset,
            HBUS_TARG_PRPH_RADDR | HBUS_TARG_PRPH_WADDR | HBUS_TARG_PRPH_WDAT
        ) {
            self.csr_writes.push((offset, value));
        }
        if self.gone {
            return;
        }
        match offset {
            HBUS_TARG_PRPH_RADDR => self.raddr = value & 0x00FF_FFFF,
            HBUS_TARG_PRPH_WADDR => self.waddr = value & 0x00FF_FFFF,
            HBUS_TARG_PRPH_WDAT => {
                self.prph_writes.push((self.waddr, value));
                self.prph.insert(self.waddr, value);
            }
            CSR_HW_IF_CONFIG_REG => {
                let mut value = value;
                if value & HW_IF_CONFIG_PCI_OWN_SET != 0 {
                    self.owner_writes += 1;
                    let owned = self.owned_after.is_some_and(|n| self.owner_writes > n);
                    if !owned {
                        value &= !HW_IF_CONFIG_PCI_OWN_SET;
                    }
                }
                self.csr.insert(offset, value);
            }
            _ => {
                self.csr.insert(offset, value);
            }
        }
    }

    fn pause(&mut self, microseconds: u32) -> Result<u32, Error> {
        if self.refused_from.is_some_and(|from| microseconds >= from) {
            return Err(Error::Clock);
        }
        let waited = delay::pause(&mut self.time, u64::from(microseconds) * 1000)
            .map_err(|_| Error::Clock)?;
        Ok(u32::try_from(waited / 1000).unwrap())
    }
}
