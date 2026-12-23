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

// Registres et bits du démarrage du micrologiciel (jalon J2), d'iwl-csr.h,
// d'iwl-fh.h, d'iwl-prph.h et de fw/api/ctxt-info-v2.h.

/// Contrôle du démarrage par contexte (`CSR_CTXT_INFO_BOOT_CTRL`) : le
/// même registre que `CSR_HW_IF_CONFIG_REG`.
pub const CSR_CTXT_INFO_BOOT_CTRL: u32 = 0x000;
/// Démarrage autonome de la carte (`CSR_AUTO_FUNC_BOOT_ENA`).
pub const AUTO_FUNC_BOOT_ENA: u32 = 1 << 1;
/// Regroupement des interruptions, octet bas (`CSR_INT_COALESCING`).
pub const CSR_INT_COALESCING: u32 = 0x004;
/// Délai par défaut du regroupement (`IWL_HOST_INT_TIMEOUT_DEF`).
pub const HOST_INT_TIMEOUT_DEF: u32 = 0x40;
/// Causes d'interruption, acquittées en écrivant un (`CSR_INT`).
pub const CSR_INT: u32 = 0x008;
/// Interruptions permises (`CSR_INT_MASK`).
pub const CSR_INT_MASK: u32 = 0x00C;
/// Causes du moteur DMA (`CSR_FH_INT_STATUS`).
pub const CSR_FH_INT_STATUS: u32 = 0x010;
/// Le micrologiciel est en vie (`CSR_INT_BIT_ALIVE`).
pub const INT_BIT_ALIVE: u32 = 1 << 0;
/// Réglages du lien (`CSR_GIO_REG`).
pub const CSR_GIO_REG: u32 = 0x03C;
/// L0s coupé (`CSR_GIO_REG_VAL_L0S_DISABLED`).
pub const GIO_REG_VAL_L0S_DISABLED: u32 = 0x0000_0002;
/// Bits de l'échange avec le micrologiciel, effacés en écrivant un
/// (`CSR_UCODE_DRV_GP1_CLR`).
pub const CSR_UCODE_DRV_GP1_CLR: u32 = 0x05C;
/// Coupure radio logicielle (`CSR_UCODE_SW_BIT_RFKILL`).
pub const UCODE_SW_BIT_RFKILL: u32 = 0x0000_0002;
/// Commandes bloquées (`CSR_UCODE_DRV_GP1_BIT_CMD_BLOCKED`).
pub const UCODE_DRV_GP1_BIT_CMD_BLOCKED: u32 = 0x0000_0004;
/// Registres fantômes (`CSR_MAC_SHADOW_REG_CTRL`).
pub const CSR_MAC_SHADOW_REG_CTRL: u32 = 0x0A8;
/// Valeur qui ouvre les registres fantômes (`iwl_pcie_gen2_nic_init`).
pub const MAC_SHADOW_REG_CTRL_ENABLE: u32 = 0x800F_FFFF;
/// Dernier message de latence (`CSR_LTR_LAST_MSG`), lu pour tenir la
/// carte occupée pendant le chargeur d'image.
pub const CSR_LTR_LAST_MSG: u32 = 0x0DC;
/// Adresse du contexte de démarrage, 64 bits (`CSR_CTXT_INFO_ADDR`).
pub const CSR_CTXT_INFO_ADDR: u32 = 0x118;
/// Adresse de l'IML, 64 bits (`CSR_IML_DATA_ADDR`).
pub const CSR_IML_DATA_ADDR: u32 = 0x120;
/// Longueur de l'IML (`CSR_IML_SIZE_ADDR`).
pub const CSR_IML_SIZE_ADDR: u32 = 0x128;
/// Bits d'ajustement du lien (`CSR_GIO_CHICKEN_BITS`).
pub const CSR_GIO_CHICKEN_BITS: u32 = 0x100;
/// L1a sans L0s en réception (`CSR_GIO_CHICKEN_BITS_REG_BIT_L1A_NO_L0S_RX`).
pub const GIO_CHICKEN_BITS_L1A_NO_L0S_RX: u32 = 0x0080_0000;
/// Seuil d'attente du moteur DMA (`CSR_DBG_HPET_MEM_REG`).
pub const CSR_DBG_HPET_MEM_REG: u32 = 0x240;
/// Seuil au plus haut (`CSR_DBG_HPET_MEM_REG_VAL`).
pub const DBG_HPET_MEM_REG_VAL: u32 = 0xFFFF_0000;
/// Réveil du lien par le bus de gestion (`CSR_HW_IF_CONFIG_REG_HAP_WAKE`).
pub const HW_IF_CONFIG_HAP_WAKE: u32 = 0x0008_0000;
/// Causes MSI-X du moteur DMA (`CSR_MSIX_FH_INT_CAUSES_AD`).
pub const CSR_MSIX_FH_INT_CAUSES_AD: u32 = 0x2800;
/// Masque MSI-X du moteur DMA, un bit levé masque (`CSR_MSIX_FH_INT_MASK_AD`).
pub const CSR_MSIX_FH_INT_MASK_AD: u32 = 0x2804;
/// Causes MSI-X de la carte (`CSR_MSIX_HW_INT_CAUSES_AD`).
pub const CSR_MSIX_HW_INT_CAUSES_AD: u32 = 0x2808;
/// Masque MSI-X de la carte (`CSR_MSIX_HW_INT_MASK_AD`).
pub const CSR_MSIX_HW_INT_MASK_AD: u32 = 0x280C;
/// Cause MSI-X : le micrologiciel est en vie (`MSIX_HW_INT_CAUSES_REG_ALIVE`).
pub const MSIX_HW_INT_ALIVE: u32 = 1 << 0;
/// Cause MSI-X : le chargeur d'image a fini (`MSIX_HW_INT_CAUSES_REG_IML`).
pub const MSIX_HW_INT_IML: u32 = 1 << 1;
/// Indice d'écriture de la file de réception 0
/// (`RFH_Q0_FRBDCB_WIDX_TRG`, familles à files multiples avant BZ).
pub const RFH_Q0_FRBDCB_WIDX_TRG: u32 = 0x1C80;
/// Lancement du processeur, côté UMAC (`UREG_CPU_INIT_RUN`).
pub const UREG_CPU_INIT_RUN: u32 = 0x00A0_5C44;

// Jalon J3 : adresse MAC (`iwl_set_hw_address_from_csr`), registres de
// la famille AX210 (`mac_addr_from_csr = 0x380`, cfg/ax210.c).

/// Adresse MAC de l'OTP, premier mot (`CSR_MAC_ADDR0_OTP`).
pub const CSR_MAC_ADDR0_OTP: u32 = 0x380;
/// Adresse MAC de l'OTP, second mot (`CSR_MAC_ADDR1_OTP`).
pub const CSR_MAC_ADDR1_OTP: u32 = 0x384;
/// Adresse MAC fusée par le fabricant, premier mot (`CSR_MAC_ADDR0_STRAP`).
pub const CSR_MAC_ADDR0_STRAP: u32 = 0x388;
/// Adresse MAC fusée par le fabricant, second mot (`CSR_MAC_ADDR1_STRAP`).
pub const CSR_MAC_ADDR1_STRAP: u32 = 0x38C;
/// Indice d'écriture d'une file de transmission, file aux bits 16 et plus
/// (`HBUS_TARG_WRPTR`).
pub const HBUS_TARG_WRPTR: u32 = 0x460;
/// Fenêtre de lecture de la mémoire de la carte, l'adresse s'avançant à
/// chaque mot lu (`HBUS_TARG_MEM_RADDR`, `HBUS_TARG_MEM_RDAT`).
pub const HBUS_TARG_MEM_RADDR: u32 = 0x40C;
/// Voir [`HBUS_TARG_MEM_RADDR`].
pub const HBUS_TARG_MEM_RDAT: u32 = 0x41C;
/// Le micrologiciel a fauté (`CSR_INT_BIT_SW_ERR`, et la même cause MSI-X).
pub const INT_BIT_SW_ERR: u32 = 1 << 25;
/// Faute du DMA de la carte (`CSR_INT_BIT_HW_ERR`, et la même cause MSI-X).
pub const INT_BIT_HW_ERR: u32 = 1 << 29;
/// Sonnette vers le micrologiciel, côté UMAC (`UREG_DOORBELL_TO_ISR6`).
pub const UREG_DOORBELL_TO_ISR6: u32 = 0x00A0_5C04;
/// La sonnette du PNVM (`UREG_DOORBELL_TO_ISR6_PNVM`).
pub const DOORBELL_PNVM: u32 = 1 << 20;
