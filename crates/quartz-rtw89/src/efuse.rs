// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Porté de efuse.c (rtw89_dump_physical_efuse_map_ddv,
// rtw89_enable_efuse_pwr_cut_ddv, rtw89_disable_efuse_pwr_cut_ddv,
// rtw89_dump_logical_efuse_map), de rtw8851b.c (rtw8851b_read_efuse) et
// de rtw8851b.h (struct rtw8851b_efuse).
//! L'efuse de la puce : la carte physique, lue octet par octet par les
//! registres (« DDV »), puis la carte logique qu'elle code, d'où viennent
//! l'adresse MAC, le type de façade radio (RFE) et le réglage du quartz.

use crate::regs::{
    EF_ADDR_MASK, EF_RDY, EFUSE_CTRL, ISO_EB2CORE, PMC_DBG_CTRL2, PWC_EV2EF_B14, PWC_EV2EF_B15,
    SYS_ISO_CTRL, SYSON_DIS_PMCR_AX_WRMSK,
};
use crate::{Error, Host, read32};

/// Octets de la carte physique de la RTL8851B.
pub const PHYSICAL_SIZE: usize = 1216;
/// Octets de la carte logique.
pub const LOGICAL_SIZE: usize = 2048;
/// Octets de contrôle au début et à la fin de la carte physique.
pub const SEC_CTRL_SIZE: usize = 4;

/// Où sont les champs dans la carte logique (`struct rtw8851b_efuse`).
const MAC_ADDRESS: usize = 0x400;
const RFE_TYPE: usize = 0x2CA;
const XTAL_K: usize = 0x2B9;
const COUNTRY_CODE: usize = 0x2CB;

/// Lectures de l'état prêt permises par octet : une seconde.
const POLLS: u32 = 10_000;
const POLL_US: u32 = 100;

/// Ce que le pilote garde de l'efuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    /// Adresse MAC de la carte.
    pub mac: [u8; 6],
    /// Type de la façade radio.
    pub rfe_type: u8,
    /// Réglage du quartz.
    pub xtal_cap: u8,
    /// Code de pays, deux lettres ou 0xFF.
    pub country: [u8; 2],
}

fn set32<H: Host>(host: &mut H, register: u32, bits: u32) -> Result<(), Error> {
    let value = read32(host, register)?;
    host.write32(register, value | bits);
    Ok(())
}

fn clear32<H: Host>(host: &mut H, register: u32, bits: u32) -> Result<(), Error> {
    let value = read32(host, register)?;
    host.write32(register, value & !bits);
    Ok(())
}

/// Lit `bytes.len()` octets de la carte physique à partir de `start`,
/// sous l'alimentation de l'efuse, rendue ensuite dans tous les cas.
///
/// # Errors
///
/// [`Error::Timeout`] si un octet ne vient pas en une seconde,
/// [`Error::Absent`] sans carte.
pub fn read<H: Host>(host: &mut H, start: u32, bytes: &mut [u8]) -> Result<(), Error> {
    // rtw89_enable_efuse_pwr_cut_ddv
    set32(host, PMC_DBG_CTRL2, SYSON_DIS_PMCR_AX_WRMSK)?;
    set32(host, SYS_ISO_CTRL, PWC_EV2EF_B14)?;
    host.pause(1000);
    set32(host, SYS_ISO_CTRL, PWC_EV2EF_B15)?;
    clear32(host, SYS_ISO_CTRL, ISO_EB2CORE)?;
    let read = dump(host, start, bytes);
    // rtw89_disable_efuse_pwr_cut_ddv
    set32(host, SYS_ISO_CTRL, ISO_EB2CORE)?;
    clear32(host, SYS_ISO_CTRL, PWC_EV2EF_B15)?;
    host.pause(1000);
    clear32(host, SYS_ISO_CTRL, PWC_EV2EF_B14)?;
    clear32(host, PMC_DBG_CTRL2, SYSON_DIS_PMCR_AX_WRMSK)?;
    read
}

fn dump<H: Host>(host: &mut H, start: u32, bytes: &mut [u8]) -> Result<(), Error> {
    let mut address = start;
    for byte in bytes {
        host.write32(EFUSE_CTRL, (address << 16) & EF_ADDR_MASK & !EF_RDY);
        let mut done = None;
        for _ in 0..POLLS {
            let value = read32(host, EFUSE_CTRL)?;
            if value & EF_RDY != 0 {
                done = Some(value);
                break;
            }
            host.pause(POLL_US);
        }
        let Some(value) = done else {
            return Err(Error::Timeout);
        };
        *byte = value.to_le_bytes()[0];
        address = address.saturating_add(1);
    }
    Ok(())
}

/// Décode la carte physique `physical` en carte logique `logical`, qui
/// doit être remplie de un au départ pour que les mots absents le
/// restent. Chaque bloc : deux octets d'en-tête (bloc logique sur huit
/// bits, mots absents sur quatre), puis les mots présents.
///
/// # Errors
///
/// [`Error::Corrupt`] si un bloc dépasse l'une des deux cartes.
pub fn logical(physical: &[u8], logical: &mut [u8]) -> Result<(), Error> {
    let end = physical.len().saturating_sub(SEC_CTRL_SIZE);
    let mut at = SEC_CTRL_SIZE;
    while at < end {
        let (Some(&first), Some(&second)) = (physical.get(at), physical.get(at.saturating_add(1)))
        else {
            break;
        };
        if first == 0xFF || second == 0xFF {
            break;
        }
        let block = usize::from(second >> 4 | (first & 0x0F) << 4);
        let absent = second & 0x0F;
        at = at.saturating_add(2);
        for word in 0..4usize {
            if absent & (1 << word) != 0 {
                continue;
            }
            let target = block
                .saturating_mul(8)
                .saturating_add(word.saturating_mul(2));
            let source = physical
                .get(at..at.saturating_add(2))
                .filter(|_| at.saturating_add(2) <= end);
            let (Some(source), Some(target)) =
                (source, logical.get_mut(target..target.saturating_add(2)))
            else {
                return Err(Error::Corrupt);
            };
            target.copy_from_slice(source);
            at = at.saturating_add(2);
        }
    }
    Ok(())
}

/// Les champs de la carte logique que le pilote garde
/// (`rtw8851b_read_efuse`, carte PCIe).
#[must_use]
pub fn info(logical: &[u8]) -> Info {
    let byte = |at: usize| logical.get(at).copied().unwrap_or(0xFF);
    let mut mac = [0xFF; 6];
    if let Some(found) = logical.get(MAC_ADDRESS..MAC_ADDRESS.saturating_add(6)) {
        mac.copy_from_slice(found);
    }
    Info {
        mac,
        rfe_type: byte(RFE_TYPE),
        xtal_cap: byte(XTAL_K),
        country: [byte(COUNTRY_CODE), byte(COUNTRY_CODE.saturating_add(1))],
    }
}
