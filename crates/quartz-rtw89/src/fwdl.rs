// SPDX-License-Identifier: BSD-3-Clause
// Portage de fw.c, mac.c et core.c du pilote rtw89 de Linux
// (rtw89_fw_download, __rtw89_fw_download_hdr, __rtw89_fw_download_main,
// rtw89_fw_check_rdy, rtw89_mac_disable_cpu_ax, rtw89_mac_enable_cpu_ax,
// rtw89_h2c_pkt_set_hdr_fwdl, rtw89_core_fill_txdesc), sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Téléchargement du micrologiciel dans le processeur de la carte (WCPU),
//! par l'anneau des commandes : l'en-tête d'abord, en commande H2C, puis
//! les sections en paquets bruts ; le micrologiciel dit ensuite s'il est
//! prêt.

use crate::firmware::{Image, PART_SIZE};
use crate::io::{clear32, mask16, mask32, set32};
use crate::pci::{self, Commands};
use crate::{Dma, Error, Host, mac, read32};

const SYS_CLK_CTRL: u32 = 0x0008;
const PLATFORM_ENABLE: u32 = 0x0088;
const HALT_H2C_CTRL: u32 = 0x0160;
const HALT_C2H_CTRL: u32 = 0x0164;
const HALT_H2C: u32 = 0x0168;
const HALT_C2H: u32 = 0x016C;
const WCPU_FW_CTRL: u32 = 0x01E0;
const BOOT_REASON: u32 = 0x01E6;
const UDM1: u32 = 0x01F4;
const UDM2: u32 = 0x01F8;
const SEC_CTRL: u32 = 0x0C00;

const PLATFORM_EN: u32 = 0x1;
const WCPU_EN: u32 = 0x2;
const APB_WRAP_EN: u32 = 0x4;
const CPU_CLK_EN: u32 = 0x4000;
const WCPU_FWDL_EN: u32 = 0x1;
const H2C_PATH_RDY: u8 = 0x2;
const FWDL_PATH_RDY: u8 = 0x4;
/// `WCPU_FWDL_EN | H2C_PATH_RDY | FWDL_PATH_RDY`, et l'état (bits 5-7).
const FWDL_BITS: u32 = 0x7;
const FWDL_STATUS: u32 = 0xE0;
/// État « micrologiciel en marche » (`RTW89_FWDL_WCPU_FW_INIT_RDY`).
const INIT_RDY: u8 = 7;

/// Descripteur WD : canal DMA 12 (commandes), et paquet de
/// téléchargement.
const WD_CH12: u32 = 12 << 16;
const WD_FW_DL: u32 = 1 << 20;
pub(crate) const WD_BYTES: usize = 24;
/// En-tête H2C de l'en-tête du micrologiciel : catégorie MAC (1), classe
/// FWDL (3), fonction FWHDR_DL (0), séquence 0.
const H2C_FWHDR_DL: u32 = 1 | 3 << 2;
const H2C_BYTES: usize = 8;
/// Plus grand en-tête envoyé : huit mots et dix sections.
const HEADER_MAX: usize = 32 + 16 * 10;

/// Essais du téléchargement complet (comme Linux).
const TRIES: u32 = 5;
/// Attentes du processeur : 400 ms, par pas de 100 µs.
const READY_POLLS: u32 = 4000;
const READY_POLL_US: u32 = 100;
/// Pause avant de lire l'état final (`mdelay(5)`).
const SETTLE_US: u32 = 5000;

/// Le descripteur WD d'un paquet de `len` octets sur l'anneau des
/// commandes (`rtw89_core_fill_txdesc`).
pub(crate) fn wd(len: usize, download: bool) -> Result<[u8; WD_BYTES], Error> {
    let size = u32::try_from(len).map_err(|_| Error::Corrupt)?;
    let mut wd = [0u8; WD_BYTES];
    let dword0 = WD_CH12 | if download { WD_FW_DL } else { 0 };
    wd[..4].copy_from_slice(&dword0.to_le_bytes());
    wd[8..12].copy_from_slice(&(size & 0x3FFF).to_le_bytes());
    Ok(wd)
}

/// Arrête le processeur de la carte (`rtw89_mac_disable_cpu_ax`).
fn disable_cpu<H: Host>(host: &mut H) -> Result<(), Error> {
    clear32(host, PLATFORM_ENABLE, WCPU_EN)?;
    clear32(host, WCPU_FW_CTRL, FWDL_BITS)?;
    clear32(host, SYS_CLK_CTRL, CPU_CLK_EN)?;
    clear32(host, PLATFORM_ENABLE, APB_WRAP_EN)?;
    set32(host, PLATFORM_ENABLE, APB_WRAP_EN)?;
    clear32(host, PLATFORM_ENABLE, PLATFORM_EN)?;
    set32(host, PLATFORM_ENABLE, PLATFORM_EN)
}

/// Démarre le processeur en attente d'un micrologiciel
/// (`rtw89_mac_enable_cpu_ax`, raison 0, téléchargement).
fn enable_cpu<H: Host>(host: &mut H) -> Result<(), Error> {
    if read32(host, PLATFORM_ENABLE)? & WCPU_EN != 0 {
        return Err(Error::Corrupt);
    }
    for register in [UDM1, UDM2, HALT_H2C_CTRL, HALT_C2H_CTRL, HALT_H2C, HALT_C2H] {
        host.write32(register, 0);
    }
    set32(host, SYS_CLK_CTRL, CPU_CLK_EN)?;
    let control = read32(host, WCPU_FW_CTRL)?;
    host.write32(
        WCPU_FW_CTRL,
        control & !(FWDL_BITS | FWDL_STATUS) | WCPU_FWDL_EN,
    );
    mask32(host, SEC_CTRL, 0x0003_0000, 2)?;
    mask16(host, BOOT_REASON, 0x7, 0);
    set32(host, PLATFORM_ENABLE, WCPU_EN)
}

/// Attend que `bit` monte dans l'octet bas de `WCPU_FW_CTRL`.
fn wait_path<H: Host>(host: &mut H, bit: u8) -> Result<(), Error> {
    for _ in 0..READY_POLLS {
        if host.read8(WCPU_FW_CTRL) & bit != 0 {
            return Ok(());
        }
        host.pause(READY_POLL_US);
    }
    Err(Error::Timeout)
}

/// Attend l'état « prêt » (`rtw89_fw_check_rdy`) ; un état d'échec est
/// rendu dans [`Error::Rejected`].
fn wait_ready<H: Host>(host: &mut H) -> Result<(), Error> {
    let mut status = 0;
    for _ in 0..READY_POLLS {
        status = host.read8(WCPU_FW_CTRL) >> 5 & 0x7;
        if status == INIT_RDY {
            return Ok(());
        }
        host.pause(READY_POLL_US);
    }
    match status {
        2..=4 => Err(Error::Rejected(status)),
        _ => Err(Error::Timeout),
    }
}

/// Un essai de téléchargement (`__rtw89_fw_download`).
fn download<D: Host + Dma>(
    dev: &mut D,
    commands: &mut Commands,
    image: &Image<'_>,
) -> Result<(), Error> {
    disable_cpu(dev)?;
    enable_cpu(dev)?;
    wait_path(dev, H2C_PATH_RDY)?;

    let mut header = [0u8; HEADER_MAX];
    let len = image.header(&mut header)?;
    let header = header.get(..len).ok_or(Error::Corrupt)?;
    let total = len.checked_add(H2C_BYTES).ok_or(Error::Corrupt)?;
    let mut h2c = [0u8; H2C_BYTES];
    h2c[..4].copy_from_slice(&H2C_FWHDR_DL.to_le_bytes());
    let total32 = u32::try_from(total).map_err(|_| Error::Corrupt)?;
    h2c[4..].copy_from_slice(&(total32 & 0x3FFF).to_le_bytes());
    commands.send(dev, &[&wd(total, false)?, &h2c, header])?;
    commands.drain(dev)?;
    wait_path(dev, FWDL_PATH_RDY)?;
    dev.write32(HALT_H2C_CTRL, 0);
    dev.write32(HALT_C2H_CTRL, 0);

    for section in image.sections() {
        for part in image.data(section).chunks(PART_SIZE) {
            commands.send(dev, &[&wd(part.len(), true)?, part])?;
        }
    }
    commands.drain(dev)?;
    dev.pause(SETTLE_US);
    wait_ready(dev)
}

/// Prépare la MAC et le PCIe, puis télécharge le micrologiciel, jusqu'à
/// cinq fois (`rtw89_mac_partial_init`). La MAC doit être allumée
/// ([`crate::power::on`]). Rend l'anneau des commandes, où la suite
/// reprend.
///
/// # Errors
///
/// [`Error::Rejected`] si le micrologiciel est refusé, [`Error::Timeout`]
/// si la puce ne répond pas, [`Error::Unsupported`] si la mémoire DMA ne
/// convient pas, [`Error::Absent`] sans carte.
pub fn boot<D: Host + Dma>(dev: &mut D, image: &Image<'_>) -> Result<Commands, Error> {
    mac::pre_init(dev)?;
    pci::pre_init(dev)?;
    let mut commands = Commands::new();
    let mut result = Err(Error::Timeout);
    for _ in 0..TRIES {
        result = download(dev, &mut commands, image);
        if result.is_ok() || result == Err(Error::Absent) {
            break;
        }
    }
    result.map(|()| commands)
}
