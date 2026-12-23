// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2005-2015, 2018-2026 Intel Corporation
// Copyright (C) 2013-2015 Intel Mobile Communications GmbH
// Copyright (C) 2015-2017 Intel Deutschland GmbH
// Porté de pcie/trans.c (iwl_pcie_set_hw_ready, iwl_pcie_prepare_card_hw,
// iwl_pcie_activate_nic, _iwl_trans_pcie_grab_nic_access,
// iwl_trans_pcie_release_nic_access, iwl_trans_pcie_read_prph,
// iwl_pcie_write_prph_no_grab, iwl_trans_pcie_poll_bits_mask, get_crf_id,
// map_crf_id, iwl_pci_gen1_2_probe, iwl_pcie_apm_stop_master,
// iwl_trans_pcie_sw_reset), de pcie/trans-gen2.c (iwl_pcie_gen2_apm_stop),
// d'iwl-drv.c (iwl_drv_get_fwname_pre)
// et de cfg/ax210.c (iwl_ma_mac_cfg), Linux v7.4, sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
//! Identification de la carte : la prendre à la plateforme, réveiller la
//! MAC, lire la MAC, la radio et le module radio compagnon (CRF), et
//! nommer le micrologiciel qui leur va.
//!
//! Seul le chemin de la MAC « ma » (famille AX210, intégrée, ni BZ ni
//! DR/SC) est porté. Écarts à Linux : une carte qui ne se laisse pas
//! prendre est refusée (Linux poursuit sans le CRF) ; le moteur de gestion
//! (CSME, `iwl_mei`) n'est pas interrogé ; l'espace de configuration PCI
//! (`PCI_CFG_RETRY_TIMEOUT`) n'est pas touché, le pilote ne le voit pas.

use crate::csr::{
    CNVI_AUX_MISC_CHIP, CSR_DBG_LINK_PWR_MGMT_REG, CSR_GP_CNTRL, CSR_HW_IF_CONFIG_REG, CSR_HW_REV,
    CSR_HW_RF_ID, CSR_MBOX_SET_REG, CSR_RESET, GP_CNTRL_GOING_TO_SLEEP, GP_CNTRL_INIT_DONE,
    GP_CNTRL_MAC_ACCESS_REQ, GP_CNTRL_MAC_CLOCK_READY, HBUS_TARG_PRPH_RADDR, HBUS_TARG_PRPH_RDAT,
    HBUS_TARG_PRPH_WADDR, HBUS_TARG_PRPH_WDAT, HW_IF_CONFIG_PCI_OWN_SET, HW_IF_CONFIG_WAKE_ME,
    HW_IF_CONFIG_WAKE_ME_PCIE_OWNER_EN, LINK_PWR_MGMT_DISABLED, MBOX_SET_OS_ALIVE, PRPH_DWORD,
    PRPH_MASK, RESET_MASTER_DISABLED, RESET_STOP_MASTER, RESET_SW_RESET, SD_REG_VER_GEN2,
    UMAC_PRPH_OFFSET, WFPM_AUX_CTL_AUX_IF_MAC_OWNER, WFPM_CTRL_REG, WFPM_OTP_CFG1_ADDR,
};
use crate::{Error, Host};

/// Pas d'une attente de registre (`IWL_POLL_INTERVAL`), en µs.
pub(crate) const POLL_INTERVAL_US: u32 = 10;
/// Attente de `PCI_OWN_SET` à chaque prise (`HW_READY_TIMEOUT`), en µs.
const HW_READY_TIMEOUT_US: u32 = 50;
/// Essais de reprise d'une carte qui ne se laisse pas prendre, chacun de
/// 150 ms, suivi de 25 ms (`iwl_pcie_prepare_card_hw`). Linux attend entre
/// deux prises `usleep_range(200, 1000)` : ici la borne haute, 1 ms, en
/// dormant ; le temps compté est celui réellement attendu.
const PREPARE_TRIES: u32 = 10;
const PREPARE_TRY_US: u32 = 150_000;
const PREPARE_STEP_US: u32 = 1000;
const PREPARE_REST_US: u32 = 25_000;
/// Attente de l'horloge de la MAC (`iwl_pcie_activate_nic`), en µs.
const CLOCK_TIMEOUT_US: u32 = 25_000;
/// Attente de l'accès à la MAC (`_iwl_trans_pcie_grab_nic_access`), en µs.
const ACCESS_TIMEOUT_US: u32 = 15_000;
/// Attente de l'arrêt de la maîtrise du bus (`iwl_pcie_apm_stop_master`).
const STOP_MASTER_TIMEOUT_US: u32 = 100;
/// Attentes du départ : moteur de gestion prévenu, puis remise à zéro
/// (`mdelay(1)`, `mdelay(5)`, `usleep_range(5000, 6000)`).
const LEAVE_WAKE_US: u32 = 1000;
const LEAVE_SETTLE_US: u32 = 5000;
const RESET_US: u32 = 5000;

/// MAC « ma » (`IWL_CFG_MAC_TYPE_MA`).
pub const MAC_TYPE_MA: u32 = 0x44;
/// Radio « gf » (`IWL_CFG_RF_TYPE_GF`).
pub const RF_TYPE_GF: u32 = 0x10D;
/// Pas B du silicium (`SILICON_B_STEP`).
const STEP_B: u32 = 1;

/// Ce que la carte dit d'elle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// `CSR_HW_REV` : type de MAC aux bits 4 à 15, pas aux bits 0 à 3.
    pub hw_rev: u32,
    /// `CSR_HW_RF_ID`, ou ce qu'en dit le CRF quand l'OTP est vierge.
    pub hw_rf_id: u32,
    /// Version du CRF (`SD_REG_VER_GEN2`).
    pub crf_id: u32,
    /// Identité du CNVi (`CNVI_AUX_MISC_CHIP`).
    pub cnv_id: u32,
    /// Configuration OTP du WFPM (`WFPM_OTP_CFG1_ADDR`).
    pub wfpm_id: u32,
}

impl Identity {
    /// Type de MAC (`CSR_HW_REV_TYPE`, masque `0x000FFF0` : bits 4 à 15).
    #[must_use]
    pub const fn mac_type(&self) -> u32 {
        (self.hw_rev & 0x0000_FFF0) >> 4
    }

    /// Pas de la MAC : les bits 0 à 3 depuis la famille 8000
    /// (`hw_rev_step`).
    #[must_use]
    pub const fn mac_step(&self) -> u32 {
        self.hw_rev & 0xF
    }

    /// Type de radio (`CSR_HW_RFID_TYPE`, masque `0x0FFF000` : bits 12 à
    /// 23).
    #[must_use]
    pub const fn rf_type(&self) -> u32 {
        (self.hw_rf_id & 0x00FF_F000) >> 12
    }

    /// Pas de la radio (`CSR_HW_RFID_STEP`).
    #[must_use]
    pub const fn rf_step(&self) -> u32 {
        (self.hw_rf_id & 0x0000_0F00) >> 8
    }

    /// Deux bandes à la fois (`CSR_HW_RFID_IS_CDB`) : Linux nomme alors la
    /// radio « gf4 ».
    #[must_use]
    pub const fn cdb(&self) -> bool {
        self.hw_rf_id & 0x1000_0000 != 0
    }

    /// Préfixe du micrologiciel et du PNVM qui vont à cette carte, comme
    /// `iwl_drv_get_fwname_pre` le forme (`iwlwifi-<mac>-<pas>0-<rf>-<pas>0`) ;
    /// la radio « gf » prend toujours le pas « a ».
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] pour toute autre paire que MAC « ma » au pas B
    /// et radio « gf » sans CDB : le seul micrologiciel de ce pilote.
    pub const fn firmware(&self) -> Result<&'static str, Error> {
        if self.mac_type() == MAC_TYPE_MA
            && self.mac_step() == STEP_B
            && self.rf_type() == RF_TYPE_GF
            && !self.cdb()
        {
            Ok("iwlwifi-ma-b0-gf-a0")
        } else {
            Err(Error::Unsupported)
        }
    }
}

/// Attend que les bits `mask` de `offset` vaillent ceux de `bits`, au plus
/// `timeout` µs (`iwl_trans_pcie_poll_bits_mask`).
pub(crate) fn poll(
    host: &mut impl Host,
    offset: u32,
    bits: u32,
    mask: u32,
    timeout: u32,
) -> Result<bool, Error> {
    let mut waited = 0u32;
    loop {
        if host.read32(offset) & mask == bits & mask {
            return Ok(true);
        }
        waited = waited.saturating_add(host.pause(POLL_INTERVAL_US)?);
        if waited >= timeout {
            return Ok(false);
        }
    }
}

pub(crate) fn set_bits(host: &mut impl Host, offset: u32, bits: u32) {
    let value = host.read32(offset);
    host.write32(offset, value | bits);
}

pub(crate) fn clear_bits(host: &mut impl Host, offset: u32, bits: u32) {
    let value = host.read32(offset);
    host.write32(offset, value & !bits);
}

/// Prend la carte : `PCI_OWN_SET`, puis « système présent »
/// (`iwl_pcie_set_hw_ready`).
fn set_hw_ready(host: &mut impl Host) -> Result<bool, Error> {
    set_bits(host, CSR_HW_IF_CONFIG_REG, HW_IF_CONFIG_PCI_OWN_SET);
    let ready = poll(
        host,
        CSR_HW_IF_CONFIG_REG,
        HW_IF_CONFIG_PCI_OWN_SET,
        HW_IF_CONFIG_PCI_OWN_SET,
        HW_READY_TIMEOUT_US,
    )?;
    if ready {
        set_bits(host, CSR_MBOX_SET_REG, MBOX_SET_OS_ALIVE);
    }
    Ok(ready)
}

/// Prend la carte, en la réveillant au besoin (`iwl_pcie_prepare_card_hw`).
pub(crate) fn prepare(host: &mut impl Host) -> Result<(), Error> {
    if set_hw_ready(host)? {
        return Ok(());
    }
    set_bits(host, CSR_DBG_LINK_PWR_MGMT_REG, LINK_PWR_MGMT_DISABLED);
    host.pause(1000)?;
    for _ in 0..PREPARE_TRIES {
        set_bits(host, CSR_HW_IF_CONFIG_REG, HW_IF_CONFIG_WAKE_ME);
        let mut waited = 0u32;
        while waited < PREPARE_TRY_US {
            if set_hw_ready(host)? {
                return Ok(());
            }
            waited = waited.saturating_add(host.pause(PREPARE_STEP_US)?);
        }
        host.pause(PREPARE_REST_US)?;
    }
    Err(Error::Timeout)
}

/// Fait passer la MAC de D0U à D0A et attend son horloge
/// (`iwl_pcie_activate_nic`, sans `bisr_workaround` pour « ma »).
pub(crate) fn activate(host: &mut impl Host) -> Result<(), Error> {
    set_bits(host, CSR_GP_CNTRL, GP_CNTRL_INIT_DONE);
    if poll(
        host,
        CSR_GP_CNTRL,
        GP_CNTRL_MAC_CLOCK_READY,
        GP_CNTRL_MAC_CLOCK_READY,
        CLOCK_TIMEOUT_US,
    )? {
        Ok(())
    } else {
        Err(Error::Timeout)
    }
}

/// Demande l'accès à la MAC (`_iwl_trans_pcie_grab_nic_access`) : la
/// demande est retirée si l'accès ne vient pas (Linux force alors une NMI
/// de la carte ; ici rien de plus n'est écrit).
pub(crate) fn grab(host: &mut impl Host) -> Result<(), Error> {
    set_bits(host, CSR_GP_CNTRL, GP_CNTRL_MAC_ACCESS_REQ);
    let granted = host.pause(2).and_then(|_| {
        poll(
            host,
            CSR_GP_CNTRL,
            GP_CNTRL_MAC_CLOCK_READY,
            GP_CNTRL_MAC_CLOCK_READY | GP_CNTRL_GOING_TO_SLEEP,
            ACCESS_TIMEOUT_US,
        )
    });
    match granted {
        Ok(true) => Ok(()),
        Ok(false) => {
            release(host);
            Err(Error::Timeout)
        }
        Err(error) => {
            release(host);
            Err(error)
        }
    }
}

/// Rend l'accès à la MAC (`iwl_trans_pcie_release_nic_access`).
pub(crate) fn release(host: &mut impl Host) {
    clear_bits(host, CSR_GP_CNTRL, GP_CNTRL_MAC_ACCESS_REQ);
}

/// Lit le registre `address` du bus périphérique, l'accès à la MAC tenu.
fn read_prph(host: &mut impl Host, address: u32) -> u32 {
    host.write32(HBUS_TARG_PRPH_RADDR, address & PRPH_MASK | PRPH_DWORD);
    host.read32(HBUS_TARG_PRPH_RDAT)
}

/// Écrit `value` au registre `address` du bus périphérique.
pub(crate) fn write_prph(host: &mut impl Host, address: u32, value: u32) {
    host.write32(HBUS_TARG_PRPH_WADDR, address & PRPH_MASK | PRPH_DWORD);
    host.write32(HBUS_TARG_PRPH_WDAT, value);
}

/// Lit le CRF, le CNVi et le WFPM (`get_crf_id`, MAC « ma ») : rend
/// `(crf_id, cnv_id, wfpm_id)`.
fn crf(host: &mut impl Host) -> (u32, u32, u32) {
    let control = read_prph(host, WFPM_CTRL_REG + UMAC_PRPH_OFFSET);
    write_prph(
        host,
        WFPM_CTRL_REG + UMAC_PRPH_OFFSET,
        control | WFPM_AUX_CTL_AUX_IF_MAC_OWNER,
    );
    let crf_id = read_prph(host, SD_REG_VER_GEN2);
    let cnv_id = read_prph(host, CNVI_AUX_MISC_CHIP);
    let wfpm_id = read_prph(host, WFPM_OTP_CFG1_ADDR + UMAC_PRPH_OFFSET);
    (crf_id, cnv_id, wfpm_id)
}

/// L'identifiant de radio que dit le CRF quand l'OTP est vierge
/// (`map_crf_id`).
fn rf_from_crf(crf_id: u32, wfpm_id: u32) -> Result<u32, Error> {
    let rf_type = match crf_id & 0xFFF {
        0x201 => 0x108,         // JF_1 → JF1
        0x202 => 0x105,         // JF_2 → JF2
        0x501 => 0x10C,         // HR_NONE_CDB_1X1 → HR1
        0x503 | 0x504 => 0x10A, // HR_CDB, HR_NONE_CDB → HR2
        0x410 => RF_TYPE_GF,    // GF
        0x910 => 0x112,         // FM
        0xA10 => 0x113,         // WHP → WH
        0xA30 => 0x114,         // PE
        _ => return Err(Error::Unsupported),
    };
    let step = (crf_id & 0x0F00_0000) >> 24;
    let slave = crf_id & 0x0008_0000 != 0;
    let cdb = wfpm_id & 0x10 != 0;
    let mut rf_id = rf_type << 12 | step << 8;
    if cdb || slave {
        rf_id |= 1 << 28;
    }
    Ok(rf_id)
}

/// Prend la carte, réveille la MAC, lit son identité, puis rend l'accès à
/// la MAC ; la carte reste prise et éveillée, sans micrologiciel, jusqu'à
/// [`leave`]. Tout échec, celui de la prise compris, rend la carte
/// ([`leave`]) avant de le dire ; une carte absente n'est pas écrite.
///
/// # Errors
///
/// [`Error::Absent`] si `CSR_HW_REV` est tout à un (rien n'est alors
/// écrit) ; [`Error::Timeout`] si la carte ne se laisse pas prendre, si
/// son horloge ou l'accès à la MAC ne viennent pas (2,2 s au plus en
/// tout) ; [`Error::Unsupported`] si l'OTP est vierge et que le CRF est
/// inconnu ; [`Error::Clock`] si une attente est refusée.
pub fn identify(host: &mut impl Host) -> Result<Identity, Error> {
    let hw_rev = host.read32(CSR_HW_REV);
    if hw_rev == u32::MAX {
        return Err(Error::Absent);
    }
    // Tout échec rend la carte avant de le dire, celui de la prise aussi :
    // la réveiller a levé `WAKE_ME` et `LINK_PWR_MGMT_DISABLED`.
    let identity = prepare(host).and_then(|()| read_identity(host, hw_rev));
    if identity.is_err() {
        // L'erreur de l'identification compte plus que celle du départ.
        let _left = leave(host);
    }
    identity
}

fn read_identity(host: &mut impl Host, hw_rev: u32) -> Result<Identity, Error> {
    activate(host)?;
    grab(host)?;
    let (crf_id, cnv_id, wfpm_id) = crf(host);
    release(host);
    let mut hw_rf_id = host.read32(CSR_HW_RF_ID);
    if hw_rf_id == u32::MAX {
        return Err(Error::Absent);
    }
    if (hw_rf_id & 0x00FF_F000) >> 12 == 0 {
        hw_rf_id = rf_from_crf(crf_id, wfpm_id)?;
    }
    Ok(Identity {
        hw_rev,
        hw_rf_id,
        crf_id,
        cnv_id,
        wfpm_id,
    })
}

/// Rend la carte prise : prévient le moteur de gestion du départ, arrête
/// la maîtrise du bus, remet la carte à zéro et ramène la MAC de D0A à
/// D0U (`iwl_pcie_gen2_apm_stop(trans, true)`, comme Linux quand le pilote
/// s'en va). Les interruptions de la carte ne sont pas coupées : ce
/// pilote ne les a jamais ouvertes.
///
/// Restent, comme sous Linux : `PCI_OWN_SET` et `WAKE_ME` dans
/// `CSR_HW_IF_CONFIG_REG`, `OS_ALIVE` dans la boîte aux lettres ; ce que
/// la remise à zéro rend du reste (bit `AUX_IF_MAC_OWNER` du WFPM) n'est
/// pas relu.
///
/// # Errors
///
/// [`Error::Clock`] si une attente est refusée : le départ s'arrête là ;
/// [`Error::Master`] si la carte n'a pas dit sa maîtrise du bus arrêtée
/// (`MASTER_DISABLED` en 100 µs) : comme Linux, elle est quand même remise
/// à zéro, mais le départ n'est pas confirmé (0.39.0, relecture du
/// correctif, n3) ; le pilote garde sa part DMA.
pub fn leave(host: &mut impl Host) -> Result<Quiet, Error> {
    set_bits(host, CSR_DBG_LINK_PWR_MGMT_REG, LINK_PWR_MGMT_DISABLED);
    set_bits(
        host,
        CSR_HW_IF_CONFIG_REG,
        HW_IF_CONFIG_WAKE_ME | HW_IF_CONFIG_WAKE_ME_PCIE_OWNER_EN,
    );
    host.pause(LEAVE_WAKE_US)?;
    clear_bits(host, CSR_DBG_LINK_PWR_MGMT_REG, LINK_PWR_MGMT_DISABLED);
    host.pause(LEAVE_SETTLE_US)?;
    // Linux ne fait que l'écrire au journal si l'arrêt ne vient pas, et
    // continue : ici aussi, mais le départ ne se dit pas confirmé.
    set_bits(host, CSR_RESET, RESET_STOP_MASTER);
    let stopped = poll(
        host,
        CSR_RESET,
        RESET_MASTER_DISABLED,
        RESET_MASTER_DISABLED,
        STOP_MASTER_TIMEOUT_US,
    )?;
    set_bits(host, CSR_RESET, RESET_SW_RESET);
    host.pause(RESET_US)?;
    clear_bits(host, CSR_GP_CNTRL, GP_CNTRL_INIT_DONE);
    if stopped {
        Ok(Quiet(()))
    } else {
        Err(Error::Master)
    }
}

/// La preuve d'un départ confirmé : la carte a dit sa maîtrise du bus
/// arrêtée, puis a été remise à zéro ([`leave`]). Seul [`leave`] la
/// fabrique ; sans elle, le pilote ne rend pas la mémoire DMA qu'il a
/// montrée à la carte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quiet(());

/// Arrête à l'aveugle une carte qui lit tout à un : lancée, elle peut
/// encore écrire en mémoire. Arrêt de la maîtrise du bus puis remise à
/// zéro, écrits sans lire (un lire-modifier-écrire poserait tous les bits) ;
/// rien d'autre n'est sûr sur une carte qu'on ne lit plus.
///
/// # Errors
///
/// [`Error::Absent`] si elle lit encore tout à un ensuite : rien ne dit
/// qu'elle s'est arrêtée, elle n'est pas rendue. [`Error::Clock`] si une
/// attente est refusée.
pub fn halt(host: &mut impl Host) -> Result<(), Error> {
    host.write32(CSR_RESET, RESET_STOP_MASTER);
    host.pause(STOP_MASTER_TIMEOUT_US)?;
    host.write32(CSR_RESET, RESET_SW_RESET);
    host.pause(RESET_US)?;
    if host.read32(CSR_RESET) == u32::MAX {
        return Err(Error::Absent);
    }
    Ok(())
}
