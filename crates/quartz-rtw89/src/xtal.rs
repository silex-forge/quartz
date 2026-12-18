// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Porté de mac.c (rtw89_mac_write_xtal_si_ax, rtw89_mac_read_xtal_si_ax).
//! Le bus série du quartz (« XTAL SI ») : un registre de commande, une
//! demande au bit 31 que la puce fait retomber quand elle a fini.

use crate::regs::{
    WLAN_XTAL_SI_CTRL, XTAL_SI_ADDR_MASK, XTAL_SI_BITMASK_MASK, XTAL_SI_CMD_POLL,
    XTAL_SI_DATA_MASK, XTAL_SI_MODE_MASK, XTAL_SI_NORMAL_READ, XTAL_SI_NORMAL_WRITE,
};
use crate::{Error, Host, field};

/// Intervalle entre deux lectures de la demande, en microsecondes.
const POLL_US: u32 = 50;
/// Lectures permises : 50 ms en tout.
const POLLS: u32 = 1000;

fn command<H: Host>(
    host: &mut H,
    offset: u8,
    value: u8,
    mask: u8,
    mode: u32,
) -> Result<u32, Error> {
    let word = u32::from(offset) & XTAL_SI_ADDR_MASK
        | (u32::from(value) << 8) & XTAL_SI_DATA_MASK
        | (u32::from(mask) << 16) & XTAL_SI_BITMASK_MASK
        | (mode << 24) & XTAL_SI_MODE_MASK
        | XTAL_SI_CMD_POLL;
    host.write32(WLAN_XTAL_SI_CTRL, word);
    for _ in 0..POLLS {
        let now = host.read32(WLAN_XTAL_SI_CTRL);
        if now == u32::MAX {
            return Err(Error::Absent);
        }
        if now & XTAL_SI_CMD_POLL == 0 {
            return Ok(now);
        }
        host.pause(POLL_US);
    }
    Err(Error::Timeout)
}

/// Lit l'octet `offset` du bus du quartz.
///
/// # Errors
///
/// [`Error::Timeout`] si la demande ne retombe pas en 50 ms,
/// [`Error::Absent`] sans carte.
pub fn read<H: Host>(host: &mut H, offset: u8) -> Result<u8, Error> {
    let done = command(host, offset, 0, 0, XTAL_SI_NORMAL_READ)?;
    Ok(field(done, XTAL_SI_DATA_MASK))
}

/// Écrit les bits `mask` de `value` à l'octet `offset` du bus du quartz.
///
/// # Errors
///
/// Comme [`read`].
pub fn write<H: Host>(host: &mut H, offset: u8, value: u8, mask: u8) -> Result<(), Error> {
    command(host, offset, value, mask, XTAL_SI_NORMAL_WRITE).map(|_| ())
}
