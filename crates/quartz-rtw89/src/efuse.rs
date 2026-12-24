// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Porté de efuse.c (rtw89_dump_physical_efuse_map_ddv,
// rtw89_enable_efuse_pwr_cut_ddv, rtw89_disable_efuse_pwr_cut_ddv,
// rtw89_dump_logical_efuse_map), de rtw8851b.c (rtw8851b_read_efuse) et
// de rtw8851b.h (struct rtw8851b_efuse).
//! L'efuse de la puce : la carte physique, lue octet par octet par les
//! registres (« DDV »), puis la carte logique qu'elle code, d'où viennent
//! l'adresse MAC, le type de façade radio (RFE) et le réglage du quartz.

use core::fmt;

use quartz_80211::discreet::Masked;
use quartz_wire::line::Line;

use crate::io::{clear32, set32};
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
#[derive(Clone, Copy, PartialEq, Eq)]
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

/// Ce qui peut s'écrire de l'efuse au journal : la moitié de l'adresse de
/// la carte, sa façade radio, le réglage de son quartz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Written {
    address: Masked,
    rfe_type: u8,
    crystal: u8,
}

impl Written {
    /// Ajoute à `line` `address aa:bb:cc:xx:xx:xx, RFE type 2, crystal 40`.
    #[must_use]
    pub fn write(&self, line: Line) -> Line {
        line.text(b"address ")
            .address(self.address)
            .text(b", RFE type ")
            .decimal(u64::from(self.rfe_type))
            .text(b", crystal ")
            .hex(self.crystal)
    }
}

impl Info {
    /// Ce qui peut s'en écrire au journal.
    #[must_use]
    pub const fn written(&self) -> Written {
        Written {
            address: Masked::of(self.mac),
            rfe_type: self.rfe_type,
            crystal: self.xtal_cap,
        }
    }
}

impl fmt::Debug for Info {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Info")
            .field("mac", &Masked::of(self.mac))
            .field("rfe_type", &self.rfe_type)
            .field("xtal_cap", &self.xtal_cap)
            .field("country", &self.country)
            .finish()
    }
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

// --- TSSI (rtw8851b_efuse_parsing_tssi, rtw8851b_phycap_parsing_tssi) -------

/// Début de la zone « phycap » de la carte physique (`phycap_addr`,
/// rtw8851b.c:2675) : le pilote la lit avec [`read`].
pub const PHYCAP_ADDR: u32 = 0x580;
/// Octets de la zone « phycap » (`phycap_size`, rtw8851b.c:2676).
pub const PHYCAP_SIZE: usize = 128;
/// `TSSI_CCK_CH_GROUP_NUM` (core.h:7039).
pub const TSSI_CCK_CH_GROUP_NUM: usize = 6;
/// `TSSI_MCS_2G_CH_GROUP_NUM` (core.h:7040).
pub const TSSI_MCS_2G_CH_GROUP_NUM: usize = 5;
/// `TSSI_MCS_5G_CH_GROUP_NUM` (core.h:7041).
pub const TSSI_MCS_5G_CH_GROUP_NUM: usize = 14;
/// `TSSI_MCS_CH_GROUP_NUM` (core.h:7043).
pub const TSSI_MCS_CH_GROUP_NUM: usize = TSSI_MCS_2G_CH_GROUP_NUM + TSSI_MCS_5G_CH_GROUP_NUM;
/// `TSSI_TRIM_CH_GROUP_NUM` (core.h:7036).
pub const TSSI_TRIM_CH_GROUP_NUM: usize = 8;

/// `path_a_tssi.cck_tssi` dans la carte logique (`struct rtw8851b_efuse`,
/// rtw8851b.h:29 : `rsvd[0x210]` puis `struct rtw8851b_tssi_offset`).
const TSSI_CCK: usize = 0x210;
/// `path_a_tssi.bw40_tssi`.
const TSSI_BW40_2G: usize = TSSI_CCK + TSSI_CCK_CH_GROUP_NUM;
/// `path_a_tssi.bw40_1s_tssi_5g`, après `rsvd[7]`.
const TSSI_BW40_5G: usize = TSSI_BW40_2G + TSSI_MCS_2G_CH_GROUP_NUM + 7;
/// `path_a_therm`.
const PATH_A_THERM: usize = 0x2D0;
/// `tssi_trim_addr[RF_PATH_A] - phycap_addr` (rtw8851b.c:690, 0x5D6) :
/// place du premier groupe dans la zone phycap, les suivants en
/// descendant.
const TSSI_TRIM: usize = 0x5D6 - 0x580;

/// Ce que l'efuse dit de la TSSI, chemin A (`struct rtw89_tssi_info`,
/// core.h:7048).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tssi {
    /// `thermal[RF_PATH_A]` : valeur du thermomètre à l'étalonnage en
    /// usine, 0xFF si l'efuse ne la porte pas.
    pub thermal: u8,
    /// `tssi_cck[RF_PATH_A]` : décalage DE de la CCK, par groupe de
    /// canaux.
    pub cck: [i8; TSSI_CCK_CH_GROUP_NUM],
    /// `tssi_mcs[RF_PATH_A]` : décalage DE de l'OFDM, 2,4 GHz puis 5 GHz.
    pub mcs: [i8; TSSI_MCS_CH_GROUP_NUM],
    /// `tssi_trim[RF_PATH_A]` : correction par groupe de canaux, zéro si
    /// la zone phycap n'est pas programmée.
    pub trim: [i8; TSSI_TRIM_CH_GROUP_NUM],
}

/// Un octet de l'efuse rangé dans le `s8` de Linux.
const fn signed(byte: u8) -> i8 {
    i8::from_ne_bytes([byte])
}

/// Copie `out.len()` octets de `map` à partir de `at` (0xFF hors de la
/// carte, comme une efuse vierge).
fn copy_signed(map: &[u8], at: usize, out: &mut [i8]) {
    for (i, slot) in out.iter_mut().enumerate() {
        let byte = map.get(at.saturating_add(i)).copied().unwrap_or(0xFF);
        *slot = signed(byte);
    }
}

/// Les valeurs TSSI de l'efuse : `rtw8851b_efuse_parsing_tssi`
/// (rtw8851b.c:592) sur la carte logique `logical`, et
/// `rtw8851b_phycap_parsing_tssi` (rtw8851b.c:687) sur la zone phycap
/// `phycap` ([`PHYCAP_SIZE`] octets lus à [`PHYCAP_ADDR`]).
#[must_use]
pub fn tssi(logical: &[u8], phycap: &[u8]) -> Tssi {
    let mut tssi = Tssi {
        thermal: logical.get(PATH_A_THERM).copied().unwrap_or(0xFF),
        cck: [0; TSSI_CCK_CH_GROUP_NUM],
        mcs: [0; TSSI_MCS_CH_GROUP_NUM],
        trim: [0; TSSI_TRIM_CH_GROUP_NUM],
    };
    copy_signed(logical, TSSI_CCK, &mut tssi.cck);
    let (mcs_2g, mcs_5g) = tssi.mcs.split_at_mut(TSSI_MCS_2G_CH_GROUP_NUM);
    copy_signed(logical, TSSI_BW40_2G, mcs_2g);
    copy_signed(logical, TSSI_BW40_5G, mcs_5g);

    // « addrs are in decreasing order »
    let base = TSSI_TRIM;
    let mut pg = false;
    for (j, slot) in tssi.trim.iter_mut().enumerate() {
        let byte = base
            .checked_sub(j)
            .and_then(|at| phycap.get(at))
            .copied()
            .unwrap_or(0xFF);
        *slot = signed(byte);
        pg |= byte != 0xFF;
    }
    if !pg {
        tssi.trim = [0; TSSI_TRIM_CH_GROUP_NUM];
    }
    tssi
}
