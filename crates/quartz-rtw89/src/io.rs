// SPDX-License-Identifier: BSD-3-Clause
// Portage des accès de core.h (rtw89_write{8,16,32}_{set,clr,mask},
// read_poll_timeout) et de pci.c (rtw89_pci_ops_read{8,16,32}, accès CMAC)
// du pilote rtw89 de Linux, sous « GPL-2.0 OR BSD-3-Clause », pris ici sous
// BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Accès aux registres partagés par les séquences : lire-modifier-écrire
//! et attentes bornées. Une lecture de 32 bits tout à un dit que la carte
//! n'est plus là.
//!
//! Toute lecture passe par [`mac_read32`], [`mac_read16`] ou [`mac_read8`],
//! qui reproduisent les lectures PCIe de Linux : dans la zone CMAC, une
//! valeur `0xDEADBEEF` réveille les horloges CMAC et relit, dix fois au
//! plus ; les lectures de 8 et 16 bits y passent par une lecture de 32 bits
//! alignée. Les écritures sont directes, comme dans Linux.

use crate::{Error, Host, read32};

/// `R_AX_CMAC_REG_START` (reg.h), début de la zone CMAC (`ACCESS_CMAC`,
/// mac.h:587).
const R_AX_CMAC_REG_START: u32 = 0xC000;
/// `R_AX_CMAC_REG_END` (reg.h), fin incluse de la zone CMAC.
const R_AX_CMAC_REG_END: u32 = 0xFFFF;
/// `R_AX_CK_EN` : horloges CMAC (pci.c:2010).
const R_AX_CK_EN: u32 = 0xC004;
/// `B_AX_CMAC_ALLCKEN` : toutes les horloges CMAC (pci.c:2010).
const B_AX_CMAC_ALLCKEN: u32 = 0xFFFF_FFFF;
/// `RTW89_R32_DEAD` : ce que rend un bloc CMAC sans horloge.
const RTW89_R32_DEAD: u32 = 0xDEAD_BEEF;
/// `MAC_REG_POOL_COUNT` (mac.h:586) : relectures CMAC au plus.
const MAC_REG_POOL_COUNT: u32 = 10;

/// `ACCESS_CMAC(addr)` (mac.h:587).
const fn access_cmac(register: u32) -> bool {
    register >= R_AX_CMAC_REG_START && register <= R_AX_CMAC_REG_END
}

/// `rtw89_pci_ops_read32_cmac` (pci.c:1998) : relit tant que le bloc CMAC
/// rend `0xDEADBEEF`, en rallumant ses horloges, dix fois au plus.
fn read32_cmac<H: Host>(host: &mut H, register: u32) -> u32 {
    let mut value = host.read32(register);
    let mut count = 0;
    loop {
        if value != RTW89_R32_DEAD {
            return value;
        }
        if count >= MAC_REG_POOL_COUNT {
            return RTW89_R32_DEAD;
        }
        host.write32(R_AX_CK_EN, B_AX_CMAC_ALLCKEN);
        value = host.read32(register);
        count = count.saturating_add(1);
    }
}

/// `rtw89_pci_ops_read32` (pci.c:2046).
pub(crate) fn mac_read32<H: Host>(host: &mut H, register: u32) -> u32 {
    if access_cmac(register) {
        read32_cmac(host, register)
    } else {
        host.read32(register)
    }
}

/// `rtw89_pci_ops_read16` (pci.c:2032) : dans la zone CMAC, lecture de 32
/// bits alignée puis décalage.
pub(crate) fn mac_read16<H: Host>(host: &mut H, register: u32) -> u16 {
    if !access_cmac(register) {
        return host.read16(register);
    }
    let [b0, b1, b2, b3] = read32_cmac(host, register & !0x3).to_le_bytes();
    match register & 0x3 {
        0 => u16::from_le_bytes([b0, b1]),
        1 => u16::from_le_bytes([b1, b2]),
        2 => u16::from_le_bytes([b2, b3]),
        _ => u16::from(b3),
    }
}

/// `rtw89_pci_ops_read8` (pci.c:2018) : dans la zone CMAC, lecture de 32
/// bits alignée puis décalage.
pub(crate) fn mac_read8<H: Host>(host: &mut H, register: u32) -> u8 {
    if !access_cmac(register) {
        return host.read8(register);
    }
    let [b0, b1, b2, b3] = read32_cmac(host, register & !0x3).to_le_bytes();
    match register & 0x3 {
        0 => b0,
        1 => b1,
        2 => b2,
        _ => b3,
    }
}

/// `register |= bits`.
pub(crate) fn set32<H: Host>(host: &mut H, register: u32, bits: u32) -> Result<(), Error> {
    let value = read32(host, register)?;
    host.write32(register, value | bits);
    Ok(())
}

/// `register &= !bits`.
pub(crate) fn clear32<H: Host>(host: &mut H, register: u32, bits: u32) -> Result<(), Error> {
    let value = read32(host, register)?;
    host.write32(register, value & !bits);
    Ok(())
}

/// Le champ `mask` de `register` prend `value` (`rtw89_write32_mask`).
pub(crate) fn mask32<H: Host>(
    host: &mut H,
    register: u32,
    mask: u32,
    value: u32,
) -> Result<(), Error> {
    let current = read32(host, register)?;
    host.write32(register, replace(current, mask, value));
    Ok(())
}

/// `value` placé sous `mask` (`u32_encode_bits`).
pub(crate) const fn shifted(value: u32, mask: u32) -> u32 {
    match value.checked_shl(mask.trailing_zeros()) {
        Some(value) => value & mask,
        None => 0,
    }
}

/// Le champ `mask` de `value`, ramené au bit 0 (`u32_get_bits`).
pub(crate) const fn field(value: u32, mask: u32) -> u32 {
    match (value & mask).checked_shr(mask.trailing_zeros()) {
        Some(value) => value,
        None => 0,
    }
}

/// Le champ `mask` de `current` prend `value` (`u32_replace_bits`).
pub(crate) const fn replace(current: u32, mask: u32, value: u32) -> u32 {
    current & !mask | shifted(value, mask)
}

/// `value` placé sous `mask`, sur 16 bits.
const fn shifted16(value: u16, mask: u16) -> u16 {
    match value.checked_shl(mask.trailing_zeros()) {
        Some(value) => value & mask,
        None => 0,
    }
}

/// `value` placé sous `mask`, sur 8 bits.
const fn shifted8(value: u8, mask: u8) -> u8 {
    match value.checked_shl(mask.trailing_zeros()) {
        Some(value) => value & mask,
        None => 0,
    }
}

/// Le champ `mask` de `current` prend `value` (`u16_replace_bits`).
pub(crate) const fn replace16(current: u16, mask: u16, value: u16) -> u16 {
    current & !mask | shifted16(value, mask)
}

/// `register |= bits`, sur un octet (`rtw89_write8_set`).
pub(crate) fn set8<H: Host>(host: &mut H, register: u32, bits: u8) {
    let value = mac_read8(host, register);
    host.write8(register, value | bits);
}

/// `register &= !bits`, sur un octet (`rtw89_write8_clr`).
pub(crate) fn clear8<H: Host>(host: &mut H, register: u32, bits: u8) {
    let value = mac_read8(host, register);
    host.write8(register, value & !bits);
}

/// Le champ `mask` de l'octet `register` prend `value`
/// (`rtw89_write8_mask`).
pub(crate) fn mask8<H: Host>(host: &mut H, register: u32, mask: u8, value: u8) {
    let current = mac_read8(host, register);
    host.write8(register, current & !mask | shifted8(value, mask));
}

/// Le champ `mask` du mot de 16 bits `register` prend `value`
/// (`rtw89_write16_mask`).
pub(crate) fn mask16<H: Host>(host: &mut H, register: u32, mask: u16, value: u16) {
    let current = mac_read16(host, register);
    host.write16(register, replace16(current, mask, value));
}

/// Attend, au plus `tries` lectures espacées de `interval` µs, que
/// `register & mask == wanted`.
pub(crate) fn poll32<H: Host>(
    host: &mut H,
    register: u32,
    mask: u32,
    wanted: u32,
    tries: u32,
    interval: u32,
) -> Result<(), Error> {
    for _ in 0..tries {
        if read32(host, register)? & mask == wanted {
            return Ok(());
        }
        host.pause(interval);
    }
    Err(Error::Timeout)
}

/// Comme [`poll32`], sur un mot de 16 bits.
pub(crate) fn poll16<H: Host>(
    host: &mut H,
    register: u32,
    mask: u16,
    wanted: u16,
    tries: u32,
    interval: u32,
) -> Result<(), Error> {
    for _ in 0..tries {
        if mac_read16(host, register) & mask == wanted {
            return Ok(());
        }
        host.pause(interval);
    }
    Err(Error::Timeout)
}

/// Comme [`poll32`], sur un octet.
pub(crate) fn poll8<H: Host>(
    host: &mut H,
    register: u32,
    mask: u8,
    wanted: u8,
    tries: u32,
    interval: u32,
) -> Result<(), Error> {
    for _ in 0..tries {
        if mac_read8(host, register) & mask == wanted {
            return Ok(());
        }
        host.pause(interval);
    }
    Err(Error::Timeout)
}
