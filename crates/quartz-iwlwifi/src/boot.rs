// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2003-2015, 2018-2026 Intel Corporation
// Copyright (C) 2013-2015 Intel Mobile Communications GmbH
// Copyright (C) 2015-2017 Intel Deutschland GmbH
// Porté de pcie/trans-gen2.c (iwl_trans_pcie_gen2_start_fw,
// iwl_pcie_gen2_nic_init, iwl_pcie_gen2_apm_init, iwl_pcie_set_ltr,
// iwl_pcie_spin_for_iml), de pcie/ctxt-info-v2.c
// (iwl_pcie_ctxt_info_v2_alloc, iwl_pcie_ctxt_info_v2_kick), de
// pcie/ctxt-info.c (iwl_pcie_init_fw_sec), de pcie/rx.c
// (iwl_pcie_gen2_rx_init, iwl_pcie_rxmq_restock, iwl_pcie_rxq_inc_wr_ptr,
// iwl_pcie_get_rxb, iwl_pcie_rx_handle_rb), de pcie/internal.h
// (iwl_disable_interrupts), de pcie/trans.c (iwl_pcie_apm_config), des
// en-têtes fw/api/ctxt-info-v2.h, fw/api/ctxt-info.h, fw/api/rx.h,
// fw/api/alive.h et iwl-trans.h, et de mvm/fw.c (délai d'ALIVE), Linux
// v7.4, sous « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
//! Démarrage du micrologiciel, jusqu'à son ALIVE (jalon J2) : contexte de
//! démarrage v2 des familles AX210 et après, chemin de la MAC « ma »
//! intégrée.
//!
//! Tout tient dans la part DMA du pilote, un bloc contigu, page par page
//! ([`Layout`]) :
//!
//! | pages | contenu |
//! |---|---|
//! | 0 | contexte de démarrage (`iwl_context_info_v2`) |
//! | 1 | réglages de la périphérie (`iwl_prph_scratch`), adresses des sections |
//! | 2 | état de la périphérie (`iwl_prph_info`), indices factices de queue |
//! | 3 | indice des tampons rendus par la carte (`rb_stts`) |
//! | 4 | anneau des tampons libres (64 descripteurs de 16 octets) |
//! | 5 | anneau des tampons rendus (64 descripteurs de 32 octets) |
//! | 6 à 13 | file de commandes (128 TFD de 256 octets), vide |
//! | 14… | IML, puis 32 tampons de réception de 4 Kio, puis chaque section à sa page |
//!
//! Écarts à Linux : le pilote n'a pas d'interruption, il **scrute** les
//! causes (`CSR_INT` et `CSR_MSIX_HW_INT_CAUSES_AD`), toutes masquées ;
//! l'anneau de réception a 64 places et 32 tampons (Linux : 4 096 et
//! plus) ; aucun micrologiciel de débogage, aucun PNVM (jalon J3) ; tout
//! échec rend la carte ([`crate::ident::leave`]).

use crate::csr::{
    AUTO_FUNC_BOOT_ENA, CSR_CTXT_INFO_ADDR, CSR_CTXT_INFO_BOOT_CTRL, CSR_DBG_HPET_MEM_REG,
    CSR_FH_INT_STATUS, CSR_GIO_CHICKEN_BITS, CSR_GIO_REG, CSR_HW_IF_CONFIG_REG, CSR_IML_DATA_ADDR,
    CSR_IML_SIZE_ADDR, CSR_INT, CSR_INT_COALESCING, CSR_INT_MASK, CSR_LTR_LAST_MSG,
    CSR_MAC_SHADOW_REG_CTRL, CSR_MSIX_FH_INT_MASK_AD, CSR_MSIX_HW_INT_CAUSES_AD,
    CSR_MSIX_HW_INT_MASK_AD, CSR_UCODE_DRV_GP1_CLR, DBG_HPET_MEM_REG_VAL,
    GIO_CHICKEN_BITS_L1A_NO_L0S_RX, GIO_REG_VAL_L0S_DISABLED, HOST_INT_TIMEOUT_DEF,
    HW_IF_CONFIG_HAP_WAKE, INT_BIT_ALIVE, MAC_SHADOW_REG_CTRL_ENABLE, MSIX_HW_INT_ALIVE,
    MSIX_HW_INT_IML, RFH_Q0_FRBDCB_WIDX_TRG, UCODE_DRV_GP1_BIT_CMD_BLOCKED, UCODE_SW_BIT_RFKILL,
    UMAC_PRPH_OFFSET, UREG_CPU_INIT_RUN,
};
use crate::ident::{self, POLL_INTERVAL_US};
use crate::ucode::{MAX_SECTIONS, Part, Ucode};
use crate::{Dma, Error, Host};

/// Une page de la part DMA.
pub const PAGE: usize = 4096;
/// Places de l'anneau de réception (puissance de deux).
pub const RX_QUEUE_SIZE: usize = 64;
/// Tampons de réception donnés à la carte : un multiple de 8, l'indice
/// d'écriture n'avançant que par 8 (`iwl_pcie_rxq_inc_wr_ptr`).
pub const RX_BUFFERS: usize = 32;
/// TFD de la file de commandes (`max(IWL_CMD_QUEUE_SIZE, min_txq_size)`).
pub const CMD_QUEUE_SIZE: usize = 128;
/// Octets d'un TFD (`iwl_tfh_tfd`, format 256 bits).
const TFD_SIZE: usize = 256;
/// Octets d'un descripteur de tampon libre (`iwl_rx_transfer_desc`).
const FREE_RBD_SIZE: usize = 16;
/// Octets d'un descripteur de tampon rendu (`iwl_rx_completion_desc`).
const USED_RBD_SIZE: usize = 32;

const CTXT_PAGE: usize = 0;
const SCRATCH_PAGE: usize = 1;
const INFO_PAGE: usize = 2;
const STATUS_PAGE: usize = 3;
const FREE_RING_PAGE: usize = 4;
const USED_RING_PAGE: usize = 5;
const CMD_QUEUE_PAGE: usize = 6;
/// Première page après la file de commandes : l'IML.
const IML_PAGE: usize = CMD_QUEUE_PAGE + CMD_QUEUE_SIZE * TFD_SIZE / PAGE;

/// Octets de `iwl_context_info_v2`.
const CTXT_LEN: usize = 104;
/// Octets de `iwl_prph_scratch`, table `fseq_img` comprise.
const SCRATCH_LEN: usize = 1724;
/// Fin de `dram.common` dans `iwl_prph_scratch` : la longueur annoncée à
/// la carte sans `IWL_PRPH_SCRATCH_EXT_EXT_FSEQ`.
const SCRATCH_COMMON_END: usize = 1660;
/// Tables d'adresses des sections dans `iwl_prph_scratch`.
const DRAM_UMAC: usize = 124;
const DRAM_LMAC: usize = 636;
const DRAM_VIRTUAL: usize = 1148;
/// Réglages : tampons de 4 Kio, complétions au format 256 bits
/// (`IWL_PRPH_SCRATCH_RB_SIZE_4K | MTR_MODE | IWL_PRPH_MTR_FORMAT_256B`).
const CONTROL_FLAGS: u32 = 1 << 16 | 1 << 17 | 0x000C_0000;

/// Chargeur d'image : 100 ms au plus (`IML_WAIT_TIMEOUT`), en µs.
const IML_TIMEOUT_US: u32 = 100_000;
/// ALIVE : 2 s au plus (`MVM_UCODE_ALIVE_TIMEOUT`), pour la cause puis
/// pour la notification, scrutées toutes les millisecondes, en dormant.
const ALIVE_TIMEOUT_US: u32 = 2_000_000;
const ALIVE_STEP_US: u32 = 1000;

/// Trame invalide, fin des trames d'un tampon (`FH_RSCSR_FRAME_INVALID`).
const FRAME_INVALID: u32 = 0x5555_0000;
/// Longueur d'une trame (`FH_RSCSR_FRAME_SIZE_MSK`).
const FRAME_SIZE_MASK: u32 = 0x3FFF;
/// Notification ALIVE (`UCODE_ALIVE_NTFY`, groupe `LEGACY_GROUP`).
const UCODE_ALIVE_NTFY: u8 = 1;
/// Octets lus de la notification : état, drapeaux, version de la LMAC.
const ALIVE_READ: usize = 12;
/// Un micrologiciel en vie (`IWL_ALIVE_STATUS_OK`).
pub const ALIVE_STATUS_OK: u16 = 0xCAFE;

/// Ce que la carte a dit en démarrant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Alive {
    /// État de la notification ; [`ALIVE_STATUS_OK`] si tout va bien.
    pub status: u16,
    /// Version de la LMAC (`ucode_major`, `ucode_minor`).
    pub major: u32,
    /// Voir `major`.
    pub minor: u32,
    /// Le chargeur d'image a signalé sa fin dans les 100 ms (Linux
    /// poursuit sans, comme ici).
    pub iml_done: bool,
}

/// Un démarrage manqué : sa cause, et ce qu'a donné le départ de la carte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed {
    /// Ce qui a arrêté le démarrage.
    pub cause: Error,
    /// `None` : la carte n'a pas été touchée (part DMA refusée d'abord) ;
    /// sinon ce qu'a rendu son départ, [`ident::leave`], ou [`ident::halt`]
    /// quand elle lisait tout à un : `Err` dit qu'elle n'est PAS rendue.
    pub left: Option<Result<(), Error>>,
}

impl Alive {
    /// Le micrologiciel se dit en vie.
    #[must_use]
    pub const fn ok(&self) -> bool {
        self.status == ALIVE_STATUS_OK
    }
}

/// Où chaque chose se place dans la part DMA, en pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    rx: usize,
    sections: usize,
    pages: usize,
}

impl Layout {
    /// Le plan pour `ucode` ; `None` si le compte déborde.
    #[must_use]
    pub fn of(ucode: &Ucode<'_>) -> Option<Self> {
        let rx = IML_PAGE.checked_add(ucode.iml.len().div_ceil(PAGE))?;
        let sections = rx.checked_add(RX_BUFFERS)?;
        let mut pages = sections;
        for part in [Part::Lmac, Part::Umac, Part::Paging] {
            for section in ucode.sections(part) {
                pages = pages.checked_add(section.data.len().div_ceil(PAGE))?;
            }
        }
        Some(Self {
            rx,
            sections,
            pages,
        })
    }

    /// Pages de la part DMA qu'il faut.
    #[must_use]
    pub const fn pages(&self) -> usize {
        self.pages
    }
}

fn offset(page: usize) -> Result<usize, Error> {
    page.checked_mul(PAGE).ok_or(Error::Memory)
}

fn bus(dma: &impl Dma, at: usize) -> Result<u64, Error> {
    let at = u64::try_from(at).map_err(|_| Error::Memory)?;
    dma.address().checked_add(at).ok_or(Error::Memory)
}

fn store(dma: &mut impl Dma, at: usize, bytes: &[u8]) -> Result<(), Error> {
    if dma.store(at, bytes) {
        Ok(())
    } else {
        Err(Error::Memory)
    }
}

fn load<const N: usize>(dma: &mut impl Dma, at: usize) -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    if dma.load(at, &mut bytes) {
        Ok(bytes)
    } else {
        Err(Error::Memory)
    }
}

/// Écrit `bytes` dans `buffer` à `at` ; faux hors du tampon.
fn put(buffer: &mut [u8], at: usize, bytes: &[u8]) -> Result<(), Error> {
    buffer
        .get_mut(at..)
        .and_then(|rest| rest.get_mut(..bytes.len()))
        .map(|slot| slot.copy_from_slice(bytes))
        .ok_or(Error::Memory)
}

/// Vérifie que la part tient le plan et ne franchit pas de frontière de
/// 4 Gio : Linux refait une allocation qui en franchit une
/// (`iwl_pcie_ctxt_info_dma_alloc_coherent`).
fn check(dma: &impl Dma, layout: &Layout) -> Result<(), Error> {
    let bytes = offset(layout.pages)?;
    if dma.size() < bytes {
        return Err(Error::Memory);
    }
    let last = bus(dma, bytes.saturating_sub(1))?;
    if dma.address() >> 32 != last >> 32 {
        return Err(Error::Memory);
    }
    Ok(())
}

/// Démarre le micrologiciel `ucode` sur la carte et attend son ALIVE
/// (`iwl_trans_pcie_gen2_start_fw`). La carte doit avoir été identifiée :
/// `hw_rev` est son `CSR_HW_REV`. En cas de succès, le micrologiciel
/// tourne et tient la part DMA. La part est d'abord effacée toute entière :
/// le gestionnaire la rend telle que l'instance précédente du pilote l'a
/// laissée. En cas d'échec, la carte est rendue ([`ident::leave`]), ou,
/// si elle lit tout à un, arrêtée à l'aveugle ([`ident::halt`]) : lancée,
/// elle peut encore écrire en mémoire ; [`Failed::left`] dit ce qu'il en
/// est.
///
/// # Errors
///
/// [`Failed::cause`] : [`Error::Memory`] si la part DMA ne tient pas le
/// plan (rien n'est alors écrit) ou refuse une écriture ; [`Error::Absent`] si les registres
/// passent à tout à un ; [`Error::Timeout`] si la carte ne se laisse pas
/// prendre, ou si ni la cause ni la notification d'ALIVE ne viennent en
/// 2 s chacune ; [`Error::Firmware`] si la carte rend un descripteur ou une
/// trame hors des bornes, ou autre chose qu'un ALIVE ; [`Error::Clock`] si
/// une attente est refusée.
pub fn start<C: Host + Dma>(card: &mut C, ucode: &Ucode<'_>, hw_rev: u32) -> Result<Alive, Failed> {
    let untouched = |cause| Failed { cause, left: None };
    let layout = Layout::of(ucode).ok_or(untouched(Error::Memory))?;
    check(card, &layout).map_err(untouched)?;
    wipe(card).map_err(untouched)?;
    run(card, ucode, &layout, hw_rev).map_err(|cause| {
        let left = if cause == Error::Absent {
            ident::halt(card)
        } else {
            ident::leave(card)
        };
        Failed {
            cause,
            left: Some(left),
        }
    })
}

/// Efface toute la part, page par page.
fn wipe(dma: &mut impl Dma) -> Result<(), Error> {
    const ZERO: [u8; PAGE] = [0; PAGE];
    let size = dma.size();
    for at in (0..size).step_by(PAGE) {
        let zero = ZERO
            .get(..PAGE.min(size.saturating_sub(at)))
            .ok_or(Error::Memory)?;
        if !dma.store(at, zero) {
            return Err(Error::Memory);
        }
    }
    Ok(())
}

fn run<C: Host + Dma>(
    card: &mut C,
    ucode: &Ucode<'_>,
    layout: &Layout,
    hw_rev: u32,
) -> Result<Alive, Error> {
    ident::prepare(card)?;
    card.write32(CSR_INT, u32::MAX);
    disable_interrupts(card);
    card.write32(CSR_UCODE_DRV_GP1_CLR, UCODE_SW_BIT_RFKILL);
    card.write32(CSR_UCODE_DRV_GP1_CLR, UCODE_DRV_GP1_BIT_CMD_BLOCKED);
    card.write32(CSR_INT, u32::MAX);
    nic_init(card)?;
    write_context(card, ucode, layout, hw_rev)?;
    kick(card, ucode)?;
    // AX210 intégrée : la ROM règle mal la latence, Linux tient la carte
    // occupée jusqu'à la fin du chargeur d'image (`iwl_pcie_set_ltr`).
    card.write32(CSR_MSIX_HW_INT_CAUSES_AD, MSIX_HW_INT_IML);
    ident::grab(card)?;
    ident::write_prph(card, UREG_CPU_INIT_RUN + UMAC_PRPH_OFFSET, 1);
    ident::release(card);
    let iml_done = spin_for_iml(card)?;
    wait_alive_cause(card)?;
    restock(card, layout)?;
    let (status, major, minor) = wait_alive(card, layout)?;
    Ok(Alive {
        status,
        major,
        minor,
        iml_done,
    })
}

/// Masque toutes les interruptions et efface les causes
/// (`iwl_disable_interrupts`, sans et avec MSI-X : le pilote n'en reçoit
/// aucune).
fn disable_interrupts(card: &mut impl Host) {
    card.write32(CSR_INT_MASK, 0);
    card.write32(CSR_INT, u32::MAX);
    card.write32(CSR_FH_INT_STATUS, u32::MAX);
    card.write32(CSR_MSIX_FH_INT_MASK_AD, u32::MAX);
    card.write32(CSR_MSIX_HW_INT_MASK_AD, u32::MAX);
}

/// `iwl_pcie_gen2_nic_init` : APM, file de réception, file de commandes
/// (vides), registres fantômes.
fn nic_init<C: Host + Dma>(card: &mut C) -> Result<(), Error> {
    // `iwl_pcie_gen2_apm_init` et `iwl_pcie_apm_config`.
    ident::set_bits(card, CSR_GIO_CHICKEN_BITS, GIO_CHICKEN_BITS_L1A_NO_L0S_RX);
    ident::set_bits(card, CSR_DBG_HPET_MEM_REG, DBG_HPET_MEM_REG_VAL);
    ident::set_bits(card, CSR_HW_IF_CONFIG_REG, HW_IF_CONFIG_HAP_WAKE);
    ident::set_bits(card, CSR_GIO_REG, GIO_REG_VAL_L0S_DISABLED);
    ident::activate(card)?;
    // `iwl_pcie_gen2_rx_init` : l'octet bas seul (`iwl_trans_pcie_write8`).
    let coalescing = card.read32(CSR_INT_COALESCING);
    card.write32(
        CSR_INT_COALESCING,
        coalescing & !0xFF | HOST_INT_TIMEOUT_DEF,
    );
    // État, anneaux et file de commandes (`iwl_txq_gen2_init`) partent
    // vides : la part est effacée avant tout (`wipe`).
    ident::set_bits(card, CSR_MAC_SHADOW_REG_CTRL, MAC_SHADOW_REG_CTRL_ENABLE);
    Ok(())
}

/// `iwl_pcie_ctxt_info_v2_alloc` et `iwl_pcie_init_fw_sec` : sections,
/// réglages de la périphérie, état, contexte, IML.
fn write_context<C: Host + Dma>(
    card: &mut C,
    ucode: &Ucode<'_>,
    layout: &Layout,
    hw_rev: u32,
) -> Result<(), Error> {
    let mut scratch = [0u8; SCRATCH_LEN];
    let [rev0, rev1, _, _] = hw_rev.to_le_bytes();
    put(&mut scratch, 0, &[rev0, rev1])?;
    put(
        &mut scratch,
        4,
        &u16::try_from(SCRATCH_LEN / 4)
            .map_err(|_| Error::Memory)?
            .to_le_bytes(),
    )?;
    put(&mut scratch, 8, &CONTROL_FLAGS.to_le_bytes())?;
    let free_ring = bus(card, offset(FREE_RING_PAGE)?)?;
    put(&mut scratch, 48, &free_ring.to_le_bytes())?;
    // Chaque section à sa page, son adresse dans la table de sa part.
    let mut page = layout.sections;
    for (part, table) in [
        (Part::Lmac, DRAM_LMAC),
        (Part::Umac, DRAM_UMAC),
        (Part::Paging, DRAM_VIRTUAL),
    ] {
        for (index, section) in ucode.sections(part).take(MAX_SECTIONS).enumerate() {
            let at = offset(page)?;
            store(card, at, section.data)?;
            let slot = index
                .checked_mul(8)
                .and_then(|slot| slot.checked_add(table))
                .ok_or(Error::Memory)?;
            put(&mut scratch, slot, &bus(card, at)?.to_le_bytes())?;
            page = page
                .checked_add(section.data.len().div_ceil(PAGE))
                .ok_or(Error::Memory)?;
        }
    }
    store(card, offset(SCRATCH_PAGE)?, &scratch)?;
    // L'état, et les indices factices de queue dans sa seconde moitié
    // (page vide, effacée par `wipe`).
    let info = bus(card, offset(INFO_PAGE)?)?;
    let mut context = [0u8; CTXT_LEN];
    put(&mut context, 8, &info.to_le_bytes())?;
    put(
        &mut context,
        16,
        &bus(card, offset(STATUS_PAGE)?)?.to_le_bytes(),
    )?;
    let tr_tail = info.checked_add(2048).ok_or(Error::Memory)?;
    put(&mut context, 24, &tr_tail.to_le_bytes())?;
    let cr_tail = info.checked_add(3072).ok_or(Error::Memory)?;
    put(&mut context, 32, &cr_tail.to_le_bytes())?;
    put(
        &mut context,
        52,
        &bus(card, offset(CMD_QUEUE_PAGE)?)?.to_le_bytes(),
    )?;
    put(
        &mut context,
        60,
        &bus(card, offset(USED_RING_PAGE)?)?.to_le_bytes(),
    )?;
    // `TFD_QUEUE_CB_SIZE` = log2 - 3, `RX_QUEUE_CB_SIZE` = log2.
    let mtr_size = CMD_QUEUE_SIZE.ilog2().saturating_sub(3);
    put(
        &mut context,
        68,
        &u16::try_from(mtr_size)
            .map_err(|_| Error::Memory)?
            .to_le_bytes(),
    )?;
    let mcr_size = RX_QUEUE_SIZE.ilog2();
    put(
        &mut context,
        70,
        &u16::try_from(mcr_size)
            .map_err(|_| Error::Memory)?
            .to_le_bytes(),
    )?;
    put(
        &mut context,
        88,
        &bus(card, offset(SCRATCH_PAGE)?)?.to_le_bytes(),
    )?;
    let scratch_size = u32::try_from(SCRATCH_COMMON_END).map_err(|_| Error::Memory)?;
    put(&mut context, 96, &scratch_size.to_le_bytes())?;
    store(card, offset(CTXT_PAGE)?, &context)?;
    store(card, offset(IML_PAGE)?, ucode.iml)
}

/// `iwl_pcie_ctxt_info_v2_kick` : adresses du contexte et de l'IML, puis
/// démarrage autonome.
fn kick<C: Host + Dma>(card: &mut C, ucode: &Ucode<'_>) -> Result<(), Error> {
    let context = bus(card, offset(CTXT_PAGE)?)?;
    let iml = bus(card, offset(IML_PAGE)?)?;
    let iml_len = u32::try_from(ucode.iml.len()).map_err(|_| Error::Memory)?;
    // `iwl_pcie_write64` : le mot bas, puis le mot haut.
    for (low, high, value) in [
        (CSR_CTXT_INFO_ADDR, CSR_CTXT_INFO_ADDR + 4, context),
        (CSR_IML_DATA_ADDR, CSR_IML_DATA_ADDR + 4, iml),
    ] {
        let [a, b, c, d, e, f, g, h] = value.to_le_bytes();
        card.write32(low, u32::from_le_bytes([a, b, c, d]));
        card.write32(high, u32::from_le_bytes([e, f, g, h]));
    }
    card.write32(CSR_IML_SIZE_ADDR, iml_len);
    ident::set_bits(card, CSR_CTXT_INFO_BOOT_CTRL, AUTO_FUNC_BOOT_ENA);
    Ok(())
}

/// `iwl_pcie_spin_for_iml` : lit la carte sans dormir jusqu'à la fin du
/// chargeur d'image, 100 ms au plus ; poursuit même sans elle.
fn spin_for_iml(card: &mut impl Host) -> Result<bool, Error> {
    let mut waited = 0u32;
    while waited < IML_TIMEOUT_US {
        let causes = card.read32(CSR_MSIX_HW_INT_CAUSES_AD);
        if causes == u32::MAX {
            return Err(Error::Absent);
        }
        if causes & MSIX_HW_INT_IML != 0 {
            return Ok(true);
        }
        // Tenir la carte occupée.
        let _ = card.read32(CSR_LTR_LAST_MSG);
        waited = waited.saturating_add(card.pause(POLL_INTERVAL_US)?);
    }
    Ok(false)
}

/// Attend la cause ALIVE, dans `CSR_INT` ou dans les causes MSI-X, puis
/// l'acquitte.
fn wait_alive_cause(card: &mut impl Host) -> Result<(), Error> {
    let mut waited = 0u32;
    loop {
        let legacy = card.read32(CSR_INT);
        let msix = card.read32(CSR_MSIX_HW_INT_CAUSES_AD);
        if legacy == u32::MAX || msix == u32::MAX {
            return Err(Error::Absent);
        }
        if legacy & INT_BIT_ALIVE != 0 || msix & MSIX_HW_INT_ALIVE != 0 {
            card.write32(CSR_INT, INT_BIT_ALIVE);
            card.write32(CSR_MSIX_HW_INT_CAUSES_AD, MSIX_HW_INT_ALIVE);
            return Ok(());
        }
        if waited >= ALIVE_TIMEOUT_US {
            return Err(Error::Timeout);
        }
        waited = waited.saturating_add(card.pause(ALIVE_STEP_US)?);
    }
}

fn buffer_page(layout: &Layout, index: usize) -> Result<usize, Error> {
    layout.rx.checked_add(index).ok_or(Error::Memory)
}

/// Donne les tampons de réception à la carte, une fois la file réglée par
/// le micrologiciel (`iwl_pcie_rxmq_restock` à la cause ALIVE).
fn restock<C: Host + Dma>(card: &mut C, layout: &Layout) -> Result<(), Error> {
    for index in 0..RX_BUFFERS {
        let mut descriptor = [0u8; FREE_RBD_SIZE];
        let rbid = u16::try_from(index.saturating_add(1)).map_err(|_| Error::Memory)?;
        put(&mut descriptor, 0, &rbid.to_le_bytes())?;
        let address = bus(card, offset(buffer_page(layout, index)?)?)?;
        put(&mut descriptor, 8, &address.to_le_bytes())?;
        let at = offset(FREE_RING_PAGE)?
            .checked_add(index.saturating_mul(FREE_RBD_SIZE))
            .ok_or(Error::Memory)?;
        store(card, at, &descriptor)?;
    }
    let write = u32::try_from(RX_BUFFERS & !7).map_err(|_| Error::Memory)?;
    card.write32(RFH_Q0_FRBDCB_WIDX_TRG, write);
    Ok(())
}

/// Ce que dit le descripteur rendu `index` : `None` si sa trame est
/// invalide ou n'est pas un ALIVE, l'état et la version sinon.
fn rendered<C: Host + Dma>(
    card: &mut C,
    layout: &Layout,
    index: usize,
) -> Result<Option<(u16, u32, u32)>, Error> {
    let at = offset(USED_RING_PAGE)?
        .checked_add(index.saturating_mul(USED_RBD_SIZE))
        .ok_or(Error::Memory)?;
    let [_, _, _, _, rbid0, rbid1, ..] = load::<USED_RBD_SIZE>(card, at)?;
    // `iwl_pcie_get_rxb` : un identifiant donné, de 1 au nombre de tampons.
    let rbid = usize::from(u16::from_le_bytes([rbid0, rbid1]));
    if rbid == 0 || rbid > RX_BUFFERS {
        return Err(Error::Firmware);
    }
    let buffer = offset(buffer_page(layout, rbid.saturating_sub(1))?)?;
    let [l0, l1, l2, l3, command, group, ..] = load::<8>(card, buffer)?;
    let len_n_flags = u32::from_le_bytes([l0, l1, l2, l3]);
    if len_n_flags == FRAME_INVALID {
        return Ok(None);
    }
    // La longueur compte l'en-tête de commande (4 octets), pas son mot.
    let length = usize::try_from(len_n_flags & FRAME_SIZE_MASK).map_err(|_| Error::Firmware)?;
    if length < 4 || length.saturating_add(4) > PAGE {
        return Err(Error::Firmware);
    }
    if command != UCODE_ALIVE_NTFY || group != 0 {
        return Ok(None);
    }
    if length.saturating_sub(4) < ALIVE_READ {
        return Err(Error::Firmware);
    }
    let payload = buffer.checked_add(8).ok_or(Error::Memory)?;
    let [s0, s1, _, _, a0, a1, a2, a3, b0, b1, b2, b3] = load::<ALIVE_READ>(card, payload)?;
    Ok(Some((
        u16::from_le_bytes([s0, s1]),
        u32::from_le_bytes([a0, a1, a2, a3]),
        u32::from_le_bytes([b0, b1, b2, b3]),
    )))
}

/// Attend la notification ALIVE dans les tampons rendus
/// (`iwl_pcie_rx_handle`, AX210 : une trame par tampon).
fn wait_alive<C: Host + Dma>(card: &mut C, layout: &Layout) -> Result<(u16, u32, u32), Error> {
    let mut waited = 0u32;
    loop {
        if card.read32(CSR_INT) == u32::MAX {
            return Err(Error::Absent);
        }
        let [c0, c1] = load::<2>(card, offset(STATUS_PAGE)?)?;
        let closed = usize::from(u16::from_le_bytes([c0, c1])) & (RX_QUEUE_SIZE - 1);
        for index in 0..closed {
            if let Some(alive) = rendered(card, layout, index)? {
                return Ok(alive);
            }
        }
        if waited >= ALIVE_TIMEOUT_US {
            return Err(if closed == 0 {
                Error::Timeout
            } else {
                Error::Firmware
            });
        }
        waited = waited.saturating_add(card.pause(ALIVE_STEP_US)?);
    }
}
