// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2005-2014, 2018-2026 Intel Corporation
// Copyright (C) 2013-2015 Intel Mobile Communications GmbH
// Copyright (C) 2016 Intel Deutschland GmbH
// Porté d'iwl-csr.h et d'iwl-prph.h (iwlwifi, Linux v7.4), sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
//! Registres de contrôle et d'état (CSR) du BAR 0, et adresses du bus
//! périphérique (PRPH) que l'identification lit.

/// Configuration de l'interface (`CSR_HW_IF_CONFIG_REG`).
pub const CSR_HW_IF_CONFIG_REG: u32 = 0x000;
/// Réinitialisation, NMI (`CSR_RESET`).
pub const CSR_RESET: u32 = 0x020;
/// Contrôle général : horloge, accès à la MAC (`CSR_GP_CNTRL`).
pub const CSR_GP_CNTRL: u32 = 0x024;
/// Révision de la MAC (`CSR_HW_REV`) : type aux bits 4 à 15, pas aux
/// bits 0 à 3.
pub const CSR_HW_REV: u32 = 0x028;
/// Boîte aux lettres vers la carte (`CSR_MBOX_SET_REG`).
pub const CSR_MBOX_SET_REG: u32 = 0x088;
/// Identifiant de la radio (`CSR_HW_RF_ID`) : type aux bits 12 à 23, pas
/// aux bits 8 à 11, CDB au bit 28.
pub const CSR_HW_RF_ID: u32 = 0x09C;
/// Gestion d'énergie du lien (`CSR_DBG_LINK_PWR_MGMT_REG`).
pub const CSR_DBG_LINK_PWR_MGMT_REG: u32 = 0x250;

/// La carte appartient au système (`CSR_HW_IF_CONFIG_REG_PCI_OWN_SET`).
pub const HW_IF_CONFIG_PCI_OWN_SET: u32 = 0x0040_0000;
/// Réveiller la carte pour la reprendre (`CSR_HW_IF_CONFIG_REG_WAKE_ME`).
pub const HW_IF_CONFIG_WAKE_ME: u32 = 0x0800_0000;
/// Le moteur de gestion peut reprendre la carte
/// (`CSR_HW_IF_CONFIG_REG_WAKE_ME_PCIE_OWNER_EN`).
pub const HW_IF_CONFIG_WAKE_ME_PCIE_OWNER_EN: u32 = 0x1000_0000;
/// Remise à zéro de la carte (`CSR_RESET_REG_FLAG_SW_RESET`).
pub const RESET_SW_RESET: u32 = 0x0000_0080;
/// Maîtrise du bus arrêtée (`CSR_RESET_REG_FLAG_MASTER_DISABLED`).
pub const RESET_MASTER_DISABLED: u32 = 0x0000_0100;
/// Arrêter la maîtrise du bus (`CSR_RESET_REG_FLAG_STOP_MASTER`).
pub const RESET_STOP_MASTER: u32 = 0x0000_0200;
/// Le système est là (`CSR_MBOX_SET_REG_OS_ALIVE`).
pub const MBOX_SET_OS_ALIVE: u32 = 1 << 5;
/// Gestion d'énergie du lien coupée (`CSR_RESET_LINK_PWR_MGMT_DISABLED`).
pub const LINK_PWR_MGMT_DISABLED: u32 = 0x8000_0000;

/// Horloge de la MAC prête (`CSR_GP_CNTRL_REG_FLAG_MAC_CLOCK_READY`) ;
/// le même bit dit l'accès donné (`CSR_GP_CNTRL_REG_VAL_MAC_ACCESS_EN`).
pub const GP_CNTRL_MAC_CLOCK_READY: u32 = 0x0000_0001;
/// Initialisation faite : D0U vers D0A (`CSR_GP_CNTRL_REG_FLAG_INIT_DONE`).
pub const GP_CNTRL_INIT_DONE: u32 = 0x0000_0004;
/// Demande d'accès à la MAC (`CSR_GP_CNTRL_REG_FLAG_MAC_ACCESS_REQ`).
pub const GP_CNTRL_MAC_ACCESS_REQ: u32 = 0x0000_0008;
/// La MAC s'endort (`CSR_GP_CNTRL_REG_FLAG_GOING_TO_SLEEP`).
pub const GP_CNTRL_GOING_TO_SLEEP: u32 = 0x0000_0010;

/// Bus périphérique : adresse d'écriture, de lecture, données
/// (`HBUS_TARG_PRPH_*`, à `HBUS_BASE` = 0x400).
pub const HBUS_TARG_PRPH_WADDR: u32 = 0x444;
/// Adresse de lecture sur le bus périphérique.
pub const HBUS_TARG_PRPH_RADDR: u32 = 0x448;
/// Donnée écrite sur le bus périphérique.
pub const HBUS_TARG_PRPH_WDAT: u32 = 0x44C;
/// Donnée lue sur le bus périphérique.
pub const HBUS_TARG_PRPH_RDAT: u32 = 0x450;
/// Adresses du bus périphérique sur 24 bits (familles AX210 et après,
/// `iwl_trans_pcie_prph_msk`).
pub const PRPH_MASK: u32 = 0x00FF_FFFF;
/// Accès de 32 bits (octets 0 à 3) : bits 24 et 25 de l'adresse.
pub const PRPH_DWORD: u32 = 3 << 24;
/// Décalage des registres UMAC de la MAC « ma » (`umac_prph_offset`).
pub const UMAC_PRPH_OFFSET: u32 = 0x30_0000;

/// Contrôle du WFPM (`WFPM_CTRL_REG`, côté UMAC).
pub const WFPM_CTRL_REG: u32 = 0x00A0_3030;
/// La MAC tient le bus auxiliaire (`WFPM_AUX_CTL_AUX_IF_MAC_OWNER_MSK`).
pub const WFPM_AUX_CTL_AUX_IF_MAC_OWNER: u32 = 0x8000_0000;
/// Configuration OTP du WFPM (`WFPM_OTP_CFG1_ADDR`, côté UMAC) ; CDB au
/// bit 4.
pub const WFPM_OTP_CFG1_ADDR: u32 = 0x00A0_3098;
/// Version du module radio compagnon, CRF (`SD_REG_VER_GEN2`).
pub const SD_REG_VER_GEN2: u32 = 0x00A2_B800;
/// Identité du CNVi (`CNVI_AUX_MISC_CHIP`).
pub const CNVI_AUX_MISC_CHIP: u32 = 0x00A2_00B0;
