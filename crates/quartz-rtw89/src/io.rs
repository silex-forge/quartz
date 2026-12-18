// SPDX-License-Identifier: BSD-3-Clause
// Portage des accès de core.h du pilote rtw89 de Linux
// (rtw89_write32_set/clr/mask et leurs variantes de 8 et 16 bits,
// read_poll_timeout), sous « GPL-2.0 OR BSD-3-Clause », pris ici sous
// BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Accès aux registres partagés par les séquences : lire-modifier-écrire
//! et attentes bornées. Une lecture de 32 bits tout à un dit que la carte
//! n'est plus là.

use crate::{Error, Host, read32};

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
    host.write32(register, current & !mask | shifted(value, mask));
    Ok(())
}

/// `value` placé sous `mask` (`u32_encode_bits`).
pub(crate) const fn shifted(value: u32, mask: u32) -> u32 {
    match value.checked_shl(mask.trailing_zeros()) {
        Some(value) => value & mask,
        None => 0,
    }
}

/// `register |= bits`, sur un octet.
pub(crate) fn set8<H: Host>(host: &mut H, register: u32, bits: u8) {
    let value = host.read8(register);
    host.write8(register, value | bits);
}

/// `register &= !bits`, sur un octet.
pub(crate) fn clear8<H: Host>(host: &mut H, register: u32, bits: u8) {
    let value = host.read8(register);
    host.write8(register, value & !bits);
}

/// Le champ `mask` du mot de 16 bits `register` prend `value`.
pub(crate) fn mask16<H: Host>(host: &mut H, register: u32, mask: u16, value: u16) {
    let current = host.read16(register);
    let placed = match value.checked_shl(mask.trailing_zeros()) {
        Some(value) => value & mask,
        None => 0,
    };
    host.write16(register, current & !mask | placed);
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
