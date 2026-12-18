// SPDX-License-Identifier: BSD-3-Clause
// Portage en Rust de parties du pilote rtw89 de Linux
// (drivers/net/wireless/realtek/rtw89), fichiers sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Logique pure du pilote Wi-Fi de la puce Realtek RTL8851B (carte
//! PCIe RTL8851BE), portée du pilote `rtw89` de Linux.
//!
//! La crate ne touche à rien : le pilote lui donne un [`Host`], qui lit et
//! écrit les registres de la carte (BAR 2) et attend. Elle se teste donc
//! sur l'hôte, contre une puce simulée.
//!
//! Ce qu'elle sait faire :
//! - [`identify`] : version de la puce (`rtw89_read_chip_ver`) ;
//! - [`xtal`] : le bus série du quartz (`rtw89_mac_{read,write}_xtal_si_ax`) ;
//! - [`power`] : état d'alimentation et extinction de la MAC
//!   (`rtw8851b_pwr_on_func`, `rtw8851b_pwr_off_func`) ;
//! - [`efuse`] : la carte physique de l'efuse, la carte logique qu'elle
//!   code, l'adresse MAC.
//!
//! La carte est tenue pour **hostile** : toute attente est bornée, et un
//! registre tout à un dit qu'il n'y a plus de carte.
#![no_std]
#![forbid(unsafe_code)]

pub mod efuse;
pub mod power;
pub mod regs;
pub mod xtal;

/// Ce que le pilote donne à la logique : les registres de la carte.
pub trait Host {
    /// Registre de 32 bits à `offset` (aligné sur 4) ; tout à un hors du BAR.
    fn read32(&mut self, offset: u32) -> u32;
    /// Écrit le registre de 32 bits à `offset` ; rien hors du BAR.
    fn write32(&mut self, offset: u32, value: u32);
    /// Octet à `offset` ; un hors du BAR.
    fn read8(&mut self, offset: u32) -> u8;
    /// Écrit l'octet à `offset` ; rien hors du BAR.
    fn write8(&mut self, offset: u32, value: u8);
    /// Attend `microseconds` microsecondes environ.
    fn pause(&mut self, microseconds: u32);
}

/// Pourquoi la carte ne sert pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Registres tout à un : pas de carte derrière ce BAR.
    Absent,
    /// La carte n'a pas répondu dans le temps permis.
    Timeout,
    /// Ce que la carte a donné est incohérent.
    Corrupt,
}

/// Version de la puce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chip {
    /// Version numérique (`CHIP_CAV` = 0, `CHIP_CBV` = 1…).
    pub cv: u8,
    /// Version de la partie analogique, lue sur le bus du quartz.
    pub acv: u8,
}

/// Lit `register` et dit si la carte est encore là.
///
/// # Errors
///
/// [`Error::Absent`] si le registre est tout à un.
pub fn read32<H: Host>(host: &mut H, register: u32) -> Result<u32, Error> {
    match host.read32(register) {
        u32::MAX => Err(Error::Absent),
        value => Ok(value),
    }
}

/// Lit la version de la puce (`rtw89_read_chip_ver`, cas RTL885xB).
///
/// # Errors
///
/// [`Error::Absent`] sans carte, [`Error::Timeout`] si le bus du quartz se
/// tait.
pub fn identify<H: Host>(host: &mut H) -> Result<Chip, Error> {
    let cfg = read32(host, regs::SYS_CFG1)?;
    let cv = field(cfg, regs::CHIP_VER_MASK);
    let acv = xtal::read(host, regs::XTAL_SI_CV)? & regs::XTAL_SI_ACV_MASK;
    Ok(Chip { cv, acv })
}

/// Le champ `mask` de `value`, ramené au bit 0 (un octet au plus).
#[must_use]
pub const fn field(value: u32, mask: u32) -> u8 {
    let shifted = match (value & mask).checked_shr(mask.trailing_zeros()) {
        Some(shifted) => shifted,
        None => 0,
    };
    shifted.to_le_bytes()[0]
}
