// SPDX-License-Identifier: BSD-3-Clause
// Portage de pci.c et pci.h du pilote rtw89 de Linux
// (rtw89_pci_ops_mac_pre_init_ax et ses sous-fonctions pour RTL8851B,
// rtw89_pci_reset_trx_rings, rtw89_pci_fwcmd_submit,
// rtw89_pci_ops_deinit), sous « GPL-2.0 OR BSD-3-Clause », pris ici sous
// BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Le PCIe de la carte : réglages du lien, anneaux de descripteurs dans la
//! mémoire DMA, et l'anneau des commandes (CH12) par lequel passent le
//! micrologiciel et les commandes H2C.
//!
//! Disposition de la mémoire DMA (au plus [`DMA_BYTES`], sous 4 Gio, car
//! la carte n'adresse au-delà qu'avec un réglage de l'espace de
//! configuration que le pilote ne fait pas) :
//!
//! | décalage | contenu |
//! |---|---|
//! | `0x00000` | anneaux d'émission ACH0-3, CH8, CH9, CH12 (256 × 8 o chacun) |
//! | `0x04000` | anneaux de réception RXQ et RPQ |
//! | `0x05000` | tampons de l'anneau des commandes ([`COMMAND_BUFFERS`] × 2 Kio) |
//! | `0x15000` | tampons de réception, 12 Kio chacun |
//! | `0x75000` | tampons d'émission de [`crate::tx`] (ACH0 puis CH8) |
//!
//! Linux donne 256 tampons à chaque anneau de réception ; la part DMA d'une
//! carte (2 Mio au plus aujourd'hui) n'en permet que [`RX_DESCRIPTORS`].

use crate::io::{clear32, mask32, poll32, set32};
use crate::{Dma, Error, Host, read32};

/// Descripteurs par anneau d'émission.
pub(crate) const TX_DESCRIPTORS: u16 = 256;
/// Descripteurs par anneau de réception (Linux : 256).
pub const RX_DESCRIPTORS: u16 = 16;
/// Tampons de l'anneau des commandes, réutilisés tour à tour.
pub const COMMAND_BUFFERS: u16 = 32;
/// Descripteurs que la puce peut avoir lus sans en avoir fini les
/// données (`RTW89_PCI_MULTITAG`) : leurs tampons restent intouchés.
const MULTITAG: u16 = 8;
/// Taille d'un tampon de réception (`RTW89_PCI_RX_BUF_SIZE`).
pub const RX_BUFFER: u16 = 11_498;

pub(crate) const TX_RINGS: usize = 0x0;
pub(crate) const RING_BYTES: usize = 0x800;
const RX_RINGS: usize = 0x4000;
const COMMANDS: usize = 0x5000;
const COMMAND_BYTES: usize = 0x800;
const RX_BUFFERS: usize = 0x15000;
/// Place d'un tampon de réception dans la mémoire DMA.
pub const RX_BUFFER_BYTES: usize = 0x3000;
/// Début des tampons d'émission ([`crate::tx`]), après ceux de réception.
pub(crate) const TX_BUFFERS: usize = RX_BUFFERS + 2 * RX_DESCRIPTORS as usize * RX_BUFFER_BYTES;
/// Octets de mémoire DMA qu'il faut au pilote.
pub const DMA_BYTES: usize = TX_BUFFERS + crate::tx::DMA_BYTES;
/// Limite de ce que la carte adresse sans DAC.
const DMA_LIMIT: u64 = 1 << 32;

/// Un anneau d'émission : `NUM`, `BDRAM_CTRL`, `DESA_L`, place dans la
/// mémoire DMA, et sa part de la mémoire interne des descripteurs
/// (`rtw89_bd_ram_table_single`).
struct TxRing {
    num: u32,
    bdram: u32,
    desa: u32,
    ram: u32,
}

/// ACH0-3, CH8, CH9, CH12, dans l'ordre de Linux.
const TX: [TxRing; 7] = [
    TxRing {
        num: 0x1024,
        bdram: 0x1200,
        desa: 0x1110,
        ram: 0x0002_0500,
    },
    TxRing {
        num: 0x1026,
        bdram: 0x1204,
        desa: 0x1118,
        ram: 0x0002_0505,
    },
    TxRing {
        num: 0x1028,
        bdram: 0x1208,
        desa: 0x1120,
        ram: 0x0002_050A,
    },
    TxRing {
        num: 0x102A,
        bdram: 0x120C,
        desa: 0x1128,
        ram: 0x0002_050F,
    },
    TxRing {
        num: 0x1034,
        bdram: 0x1220,
        desa: 0x1150,
        ram: 0x0001_0414,
    },
    TxRing {
        num: 0x1036,
        bdram: 0x1224,
        desa: 0x1158,
        ram: 0x0001_0418,
    },
    TxRing {
        num: 0x1038,
        bdram: 0x1228,
        desa: 0x1160,
        ram: 0x0001_041C,
    },
];
/// L'anneau des commandes est le dernier.
const CH12_RING: usize = TX_RINGS + 6 * RING_BYTES;
/// RXQ puis RPQ : `NUM`, `DESA_L`.
const RX: [(u32, u32); 2] = [(0x1020, 0x1100), (0x1022, 0x1108)];
/// Index hôte (16 bits bas) et matériel (bits 16-27) de CH12.
const CH12_IDX: u32 = 0x1080;
const HW_IDX: u32 = 0x0FFF_0000;

const SYS_PW_CTRL: u32 = 0x0004;
const SYS_SDIO_CTRL: u32 = 0x0070;
const HCI_OPT_CTRL: u32 = 0x0074;
const INIT_CFG1: u32 = 0x1000;
const INIT_CFG2: u32 = 0x1004;
const PS_CTRL: u32 = 0x1008;
const DMA_STOP1: u32 = 0x1010;
const TXBD_RWPTR_CLR1: u32 = 0x1014;
const RXBD_RWPTR_CLR: u32 = 0x1018;
const DMA_BUSY1: u32 = 0x101C;
const MDIO_CFG: u32 = 0x10A0;
const MDIO_WDATA: u32 = 0x10A4;
const MDIO_RDATA: u32 = 0x10A6;
const DBG_CTRL: u32 = 0x11C0;
const LBC_WATCHDOG: u32 = 0x11D8;
const EXP_CTRL: u32 = 0x13F0;
const TX_ADDRESS_INFO_MODE: u32 = 0x8810;
const PKTIN_SETTING: u32 = 0x9A00;

const TXHCI_EN: u32 = 0x800;
const RXHCI_EN: u32 = 0x2000;
const STOP_PCIEIO: u32 = 0x0010_0000;
const STOP_WPDMA: u32 = 0x0008_0000;
/// ACH0-3, CH8, CH9, CH12.
const STOP_TX: u32 = 0x0007_0F00;
const STOP_CH12: u32 = 0x0004_0000;
const RX_BUSY: u32 = 0x3;
const WAKE_CTRL: u32 = 0x20;
const RST_BDRAM: u32 = 0x8;
const MDIO_RFLAG: u16 = 0x200;
const MDIO_WFLAG: u16 = 0x100;
/// Descripteur d'émission : dernier segment.
const TXBD_LS: u16 = 0x4000;

/// Attente d'un indicateur MDIO : 2 ms.
const MDIO_POLLS: u32 = 200;
/// Attente du DMA au repos : 100 µs.
const IDLE_POLLS: u32 = 10;
/// Attente de la puce sur l'anneau des commandes : 1 s.
const RING_POLLS: u32 = 10_000;
const RING_POLL_US: u32 = 100;

/// Vérifie que la mémoire DMA suffit et que la carte l'atteint.
fn check_memory<D: Dma>(dev: &D) -> Result<(), Error> {
    let end = u64::try_from(DMA_BYTES)
        .ok()
        .and_then(|len| dev.address().checked_add(len));
    if dev.size() < DMA_BYTES || end.is_none_or(|end| end > DMA_LIMIT) {
        return Err(Error::Unsupported);
    }
    Ok(())
}

/// Adresse pour la carte de `offset` dans la mémoire DMA, en 32 bits.
pub(crate) fn bus<D: Dma>(dev: &D, offset: usize) -> Result<u32, Error> {
    u64::try_from(offset)
        .ok()
        .and_then(|offset| dev.address().checked_add(offset))
        .and_then(|address| u32::try_from(address).ok())
        .ok_or(Error::Unsupported)
}

pub(crate) fn store<D: Dma>(dev: &mut D, offset: usize, bytes: &[u8]) -> Result<(), Error> {
    if dev.store(offset, bytes) {
        Ok(())
    } else {
        Err(Error::Unsupported)
    }
}

/// Lit ou écrit un registre du PHY PCIe, page 0 (`rtw89_pci_check_mdio`).
fn mdio<H: Host>(host: &mut H, register: u8, flag: u16) -> Result<(), Error> {
    host.write8(MDIO_CFG, register & 0x1F);
    let config = host.read16(MDIO_CFG) & !0x3000;
    host.write16(MDIO_CFG, config);
    host.write16(MDIO_CFG, config | flag);
    for _ in 0..MDIO_POLLS {
        if host.read16(MDIO_CFG) & flag == 0 {
            return Ok(());
        }
        host.pause(10);
    }
    Err(Error::Timeout)
}

/// Le champ `mask` du registre MDIO `register` prend `value`.
fn mdio_mask<H: Host>(host: &mut H, register: u8, mask: u16, value: u16) -> Result<(), Error> {
    mdio(host, register, MDIO_RFLAG)?;
    let current = host.read16(MDIO_RDATA);
    let placed = value.checked_shl(mask.trailing_zeros()).unwrap_or(0) & mask;
    host.write16(MDIO_WDATA, current & !mask | placed);
    mdio(host, register, MDIO_WFLAG)
}

/// Règle le lien et met les anneaux en place, seul l'anneau des commandes
/// ouvert (`rtw89_pci_ops_mac_pre_init_ax`).
///
/// Les accès à l'espace de configuration de Linux
/// (`rtw89_pci_auto_refclk_cal`, qui n'efface ici qu'un bit déjà effacé)
/// ne sont pas faits : le pilote n'a que les registres. La carte n'a pas
/// été remise à zéro depuis que Linux l'a réglée.
///
/// # Errors
///
/// [`Error::Unsupported`] si la mémoire DMA est trop petite ou hors de
/// portée de la carte (rien n'est écrit alors) ; [`Error::Timeout`] si le
/// PHY ou le DMA ne répondent pas ; [`Error::Absent`] sans carte.
pub fn pre_init<D: Host + Dma>(dev: &mut D) -> Result<(), Error> {
    check_memory(dev)?;
    clear32(dev, PS_CTRL, 0x20)?;
    clear32(dev, SYS_PW_CTRL, 0x4000)?;
    set32(dev, SYS_SDIO_CTRL, 0x8000)?;
    clear32(dev, SYS_SDIO_CTRL, 0x4000)?;
    mdio_mask(dev, 0x1B, 0xF000, 1)?;
    mdio_mask(dev, 0x1D, 0x000C, 3)?;
    set32(dev, HCI_OPT_CTRL, WAKE_CTRL)?;
    clear32(dev, EXP_CTRL, 0x10)?;
    let lbc = read32(dev, LBC_WATCHDOG)? & !0xF0 | 0x80 | 0x3;
    dev.write32(LBC_WATCHDOG, lbc);
    set32(dev, LBC_WATCHDOG, lbc)?;
    set32(dev, DBG_CTRL, 0x3)?;
    mask32(dev, EXP_CTRL, 0x3, 1)?;
    set32(dev, INIT_CFG1, 0x00C0_0000)?;
    set32(dev, DMA_STOP1, STOP_WPDMA)?;

    // Arrêt du DMA, index remis à zéro.
    stop_dma(dev)?;
    poll32(dev, DMA_BUSY1, STOP_TX, 0, IDLE_POLLS, 10)?;
    poll32(dev, DMA_BUSY1, RX_BUSY, 0, IDLE_POLLS, 10)?;
    clear_indexes(dev)?;

    // rtw89_pci_mode_op
    clear32(dev, INIT_CFG1, 0x0004_0000)?;
    mask32(dev, INIT_CFG1, 0x0000_0700, 7)?;
    mask32(dev, INIT_CFG1, 0x0001_C000, 3)?;
    set32(dev, INIT_CFG1, 0x1000)?;
    mask32(dev, EXP_CTRL, 0x0007_0000, 7)?;
    mask32(dev, INIT_CFG2, 0x0F00_0000, 1)?;
    mask32(dev, INIT_CFG2, 0x000F_0000, 1)?;
    set32(dev, TX_ADDRESS_INFO_MODE, 0x1)?;
    clear32(dev, PKTIN_SETTING, 0x2)?;

    rings(dev)?;
    set32(dev, INIT_CFG1, RST_BDRAM)?;
    poll32(dev, INIT_CFG1, RST_BDRAM, 0, 100, 1)?;
    set32(dev, DMA_STOP1, STOP_TX)?;
    clear32(dev, DMA_STOP1, STOP_CH12)?;
    clear32(dev, DMA_STOP1, STOP_PCIEIO)?;
    set32(dev, INIT_CFG1, TXHCI_EN | RXHCI_EN)
}

/// `rtw89_pci_ctrl_dma_all(false)`.
fn stop_dma<H: Host>(host: &mut H) -> Result<(), Error> {
    set32(host, DMA_STOP1, STOP_PCIEIO)?;
    clear32(host, INIT_CFG1, TXHCI_EN | RXHCI_EN)
}

/// `rtw89_pci_clr_idx_all_ax`.
fn clear_indexes<H: Host>(host: &mut H) -> Result<(), Error> {
    set32(host, TXBD_RWPTR_CLR1, 0x070F)?;
    set32(host, RXBD_RWPTR_CLR, 0x3)
}

/// Anneaux vides, tampons de réception donnés à la carte
/// (`rtw89_pci_reset_trx_rings`).
fn rings<D: Host + Dma>(dev: &mut D) -> Result<(), Error> {
    store(dev, TX_RINGS, &[0; RX_RINGS])?;
    for (index, ring) in TX.iter().enumerate() {
        let offset = index
            .checked_mul(RING_BYTES)
            .and_then(|at| at.checked_add(TX_RINGS))
            .ok_or(Error::Corrupt)?;
        dev.write16(ring.num, TX_DESCRIPTORS);
        dev.write32(ring.bdram, ring.ram);
        let desa = bus(dev, offset)?;
        dev.write32(ring.desa, desa);
        dev.write32(ring.desa.saturating_add(4), 0);
    }
    for (queue, (num, desa)) in RX.into_iter().enumerate() {
        let ring = queue
            .checked_mul(RING_BYTES)
            .and_then(|at| at.checked_add(RX_RINGS))
            .ok_or(Error::Corrupt)?;
        for slot in 0..usize::from(RX_DESCRIPTORS) {
            let buffer = queue
                .checked_mul(usize::from(RX_DESCRIPTORS))
                .and_then(|first| first.checked_add(slot))
                .and_then(|index| index.checked_mul(RX_BUFFER_BYTES))
                .and_then(|at| at.checked_add(RX_BUFFERS))
                .ok_or(Error::Corrupt)?;
            let mut bd = [0u8; 8];
            bd[..2].copy_from_slice(&RX_BUFFER.to_le_bytes());
            bd[4..].copy_from_slice(&bus(dev, buffer)?.to_le_bytes());
            let at = slot
                .checked_mul(8)
                .and_then(|at| at.checked_add(ring))
                .ok_or(Error::Corrupt)?;
            store(dev, at, &bd)?;
        }
        dev.write16(num, RX_DESCRIPTORS);
        let address = bus(dev, ring)?;
        dev.write32(desa, address);
        dev.write32(desa.saturating_add(4), 0);
    }
    Ok(())
}

/// Arrête le DMA avant l'extinction (`rtw89_pci_ops_deinit`, avec
/// `rtw89_pci_ops_mac_pre_deinit_ax`), puis attend qu'il soit au repos :
/// la mémoire DMA n'est plus lue ni écrite par la carte.
///
/// # Errors
///
/// [`Error::Absent`] sans carte ; [`Error::Timeout`] si le DMA reste
/// occupé.
pub fn deinit<H: Host>(host: &mut H) -> Result<(), Error> {
    clear32(host, HCI_OPT_CTRL, WAKE_CTRL)?;
    stop_dma(host)?;
    clear_indexes(host)?;
    poll32(host, DMA_BUSY1, STOP_TX | RX_BUSY, 0, IDLE_POLLS, 10)
}

/// L'anneau des commandes (CH12), vu du pilote : où écrire le prochain
/// descripteur, et dans quel tampon.
#[derive(Debug, Default)]
pub struct Commands {
    /// Index du prochain descripteur.
    write: u16,
}

impl Commands {
    /// Un anneau vide, juste remis à zéro par [`pre_init`].
    #[must_use]
    pub const fn new() -> Self {
        Self { write: 0 }
    }

    /// Descripteurs envoyés que la puce n'a pas encore lus.
    fn in_flight<H: Host>(&self, host: &mut H) -> Result<u16, Error> {
        let read =
            u16::try_from((read32(host, CH12_IDX)? & HW_IDX) >> 16).map_err(|_| Error::Corrupt)?;
        if read >= TX_DESCRIPTORS {
            return Err(Error::Corrupt);
        }
        Ok(self.write.wrapping_sub(read).wrapping_add(TX_DESCRIPTORS) % TX_DESCRIPTORS)
    }

    /// Attend que la puce n'ait pas plus de `most` descripteurs en vol.
    fn wait<H: Host>(&self, host: &mut H, most: u16) -> Result<(), Error> {
        for _ in 0..RING_POLLS {
            if self.in_flight(host)? <= most {
                return Ok(());
            }
            host.pause(RING_POLL_US);
        }
        Err(Error::Timeout)
    }

    /// Envoie un paquet fait des morceaux `parts` mis bout à bout
    /// (`rtw89_pci_fwcmd_submit`) : un tampon n'est réécrit que quand la
    /// puce l'a lu.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] si la puce ne lit plus l'anneau ;
    /// [`Error::Unsupported`] pour un paquet de plus de 2 Kio.
    pub fn send<D: Host + Dma>(&mut self, dev: &mut D, parts: &[&[u8]]) -> Result<(), Error> {
        let len = parts.iter().map(|part| part.len()).sum::<usize>();
        if len > COMMAND_BYTES {
            return Err(Error::Unsupported);
        }
        self.wait(
            dev,
            COMMAND_BUFFERS.saturating_sub(MULTITAG).saturating_sub(1),
        )?;
        let slot = usize::from(self.write % COMMAND_BUFFERS);
        let buffer = slot
            .checked_mul(COMMAND_BYTES)
            .and_then(|at| at.checked_add(COMMANDS))
            .ok_or(Error::Corrupt)?;
        let mut at = buffer;
        for part in parts {
            store(dev, at, part)?;
            at = at.checked_add(part.len()).ok_or(Error::Corrupt)?;
        }
        let mut bd = [0u8; 8];
        bd[..2].copy_from_slice(
            &u16::try_from(len)
                .map_err(|_| Error::Corrupt)?
                .to_le_bytes(),
        );
        bd[2..4].copy_from_slice(&TXBD_LS.to_le_bytes());
        bd[4..].copy_from_slice(&bus(dev, buffer)?.to_le_bytes());
        let descriptor = usize::from(self.write)
            .checked_mul(8)
            .and_then(|at| at.checked_add(CH12_RING))
            .ok_or(Error::Corrupt)?;
        store(dev, descriptor, &bd)?;
        self.write = self.write.wrapping_add(1) % TX_DESCRIPTORS;
        dev.write16(CH12_IDX, self.write);
        Ok(())
    }

    /// Attend que la puce ait lu tout ce qui a été envoyé.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] si elle ne lit plus l'anneau.
    pub fn drain<H: Host>(&self, host: &mut H) -> Result<(), Error> {
        self.wait(host, 0)
    }
}

/// Index de RXQ et RPQ : hôte (bits 0-11), matériel (bits 16-27).
const RX_IDX: [u32; 2] = [0x1050, 0x1054];

/// Les deux anneaux de réception, vus du pilote : le prochain tampon à
/// lire de chacun (`bd_ring.wp`, qui part de 0 sur cette puce :
/// `rx_ring_eq_is_full` faux).
#[derive(Debug, Default)]
pub struct Receiver {
    next: [u16; 2],
    taken: [u32; 2],
}

/// File de réception.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Queue {
    /// Trames, rapports de PPDU et messages du micrologiciel.
    Rxq = 0,
    /// Rapports de libération des émissions.
    Rpq = 1,
}

impl Receiver {
    /// Anneaux vides, juste remis à zéro par [`pre_init`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            next: [0; 2],
            taken: [0; 2],
        }
    }

    /// Nombre de tampons rendus à la carte, par file (RXQ, RPQ).
    #[must_use]
    pub const fn taken(&self) -> [u32; 2] {
        self.taken
    }

    /// Copie dans `out` le prochain tampon rempli de `queue` et le rend à
    /// la carte (`rtw89_pci_rxbd_deliver`, puis l'écriture de l'index
    /// hôte) ; `false` si la file est vide.
    ///
    /// # Errors
    ///
    /// [`Error::Corrupt`] si la carte donne un index hors de l'anneau ;
    /// [`Error::Unsupported`] si la mémoire DMA ne se lit pas.
    pub fn take<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        queue: Queue,
        out: &mut [u8; RX_BUFFER_BYTES],
    ) -> Result<bool, Error> {
        let index = queue as usize;
        let register = *RX_IDX.get(index).ok_or(Error::Corrupt)?;
        let next = self.next.get_mut(index).ok_or(Error::Corrupt)?;
        let hardware =
            u16::try_from((read32(dev, register)? & HW_IDX) >> 16).map_err(|_| Error::Corrupt)?;
        if hardware >= RX_DESCRIPTORS {
            return Err(Error::Corrupt);
        }
        if hardware == *next {
            return Ok(false);
        }
        let buffer = index
            .checked_mul(usize::from(RX_DESCRIPTORS))
            .and_then(|first| first.checked_add(usize::from(*next)))
            .and_then(|slot| slot.checked_mul(RX_BUFFER_BYTES))
            .and_then(|at| at.checked_add(RX_BUFFERS))
            .ok_or(Error::Corrupt)?;
        if !dev.load(buffer, out) {
            return Err(Error::Unsupported);
        }
        *next = next.wrapping_add(1) % RX_DESCRIPTORS;
        dev.write16(register, *next);
        if let Some(taken) = self.taken.get_mut(index) {
            *taken = taken.saturating_add(1);
        }
        Ok(true)
    }
}
