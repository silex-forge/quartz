// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Valeurs reprises de reg.h et mac.h de rtw89 (génération « AX »).
//! Registres et champs de la puce, tels que `rtw89` les nomme (sans le
//! préfixe `R_AX_` ni `B_AX_`).

/// Isolation des domaines d'alimentation.
pub const SYS_ISO_CTRL: u32 = 0x0000;
/// Contrôle de l'alimentation.
pub const SYS_PW_CTRL: u32 = 0x0004;
/// Version de la puce, aux bits 12 à 15.
pub const SYS_CFG1: u32 = 0x00F0;
/// Champ de la version dans `SYS_CFG1`.
pub const CHIP_VER_MASK: u32 = 0xF000;

/// Commande du bus série du quartz.
pub const WLAN_XTAL_SI_CTRL: u32 = 0x0270;
/// Adresse de l'octet.
pub const XTAL_SI_ADDR_MASK: u32 = 0x0000_00FF;
/// Donnée écrite ou lue.
pub const XTAL_SI_DATA_MASK: u32 = 0x0000_FF00;
/// Bits de la donnée à écrire.
pub const XTAL_SI_BITMASK_MASK: u32 = 0x00FF_0000;
/// Mode : lecture ou écriture.
pub const XTAL_SI_MODE_MASK: u32 = 0x0300_0000;
/// Demande en cours ; la puce la fait retomber.
pub const XTAL_SI_CMD_POLL: u32 = 0x8000_0000;
/// Mode écriture.
pub const XTAL_SI_NORMAL_WRITE: u32 = 0;
/// Mode lecture.
pub const XTAL_SI_NORMAL_READ: u32 = 1;
/// Octet de la version analogique sur le bus du quartz.
pub const XTAL_SI_CV: u8 = 0x41;
/// Version analogique dans cet octet.
pub const XTAL_SI_ACV_MASK: u8 = 0x0F;

/// Coupe-circuits du domaine numérique (octet).
pub const SYS_FUNC_EN: u32 = 0x0002;
/// Remise à zéro globale de la bande de base.
pub const FEN_BB_GLB_RSTN: u8 = 0x02;
/// Remise à zéro de la bande de base.
pub const FEN_BBRSTB: u8 = 0x01;
/// Allumage de la partie Wi-Fi.
pub const EN_WLON: u32 = 0x0001_0000;
/// Demande d'allumage de la MAC ; retombe une fois fait.
pub const APFN_ONMAC: u32 = 0x0000_0100;
/// Demande d'extinction de la MAC ; retombe une fois fait.
pub const APFM_OFFMAC: u32 = 0x0000_0200;
/// Mise en sommeil logicielle.
pub const APFM_SWLPS: u32 = 0x0000_0400;
/// Régulateurs (première découpe seulement).
pub const SOP_PWMM_DSWR: u32 = 0x2000_0000;
/// Régulateurs (première découpe seulement).
pub const SOP_ASWRM: u32 = 0x8000_0000;
/// Mise en sommeil.
pub const WLLPS_CTRL: u32 = 0x0090;
/// Régulateurs en sommeil (première découpe seulement).
pub const LPSOP_DSWRM: u32 = 0x0000_0200;
/// Régulateurs en sommeil (première découpe seulement).
pub const LPSOP_ASWRM: u32 = 0x0002_0000;
/// Valeur de `WLLPS_CTRL` à l'extinction, carte PCIe.
pub const SW_LPS_OPTION: u32 = 0x0001_A0B2;
/// Tableau partagé avec le Bluetooth.
pub const SCOREBOARD: u32 = 0x00AC;
/// Valeur du tableau : alimentation coupée.
pub const MAC_AX_NOTIFY_PWR_MAJOR: u8 = 0x80;
/// Valeur du tableau : en marche.
pub const MAC_AX_NOTIFY_TP_MAJOR: u8 = 0x81;
/// Régulateur numérique.
pub const SPSLDO_ON_CTRL1: u32 = 0x0204;
/// Régulateur analogique.
pub const SPSANA_ON_CTRL1: u32 = 0x0224;
/// Délai de passage en PWM.
pub const FPWMDELAY: u32 = 0x08;
/// Configuration du bus du quartz.
pub const WLAN_XTAL_SI_CONFIG: u32 = 0x0274;
/// Adresses du bus non vérifiées.
pub const XTAL_SI_ADDR_NOT_CHK: u32 = 0x01;
/// Radio.
pub const WLRF_CTRL: u32 = 0x02F0;
/// Partie numérique du convertisseur.
pub const AFC_AFEDIG: u32 = 0x0002_0000;
/// État d'alimentation.
pub const IC_PWR_STATE: u32 = 0x03F0;
/// État de la MAC : 0 éteinte, 1 allumée.
pub const WLMAC_PWR_STE_MASK: u32 = 0x0300;

/// Octet des alimentations analogiques, sur le bus du quartz.
pub const XTAL_SI_ANAPAR_WL: u8 = 0x90;
/// Isolation (écriture).
pub const XTAL_SI_OFF_WEI: u8 = 0x04;
/// Isolation.
pub const XTAL_SI_OFF_EI: u8 = 0x08;
/// Radio reliée.
pub const XTAL_SI_RFC2RF: u8 = 0x10;
/// Mise sous tension (écriture).
pub const XTAL_SI_PON_WEI: u8 = 0x01;
/// Mise sous tension.
pub const XTAL_SI_PON_EI: u8 = 0x02;
/// Mémoire vers radio.
pub const XTAL_SI_SRAM2RFC: u8 = 0x80;
/// Radio, chemin 0.
pub const XTAL_SI_WL_RFC_S0: u8 = 0x80;
/// Bit 0 de la radio, chemin 0.
pub const XTAL_SI_RF00: u8 = 0x01;

/// Suspensions automatiques (Wi-Fi).
pub const AFSM_WLSUS_EN: u32 = 0x0000_0800;
/// Suspensions automatiques (PCIe).
pub const AFSM_PCIE_SUS_EN: u32 = 0x0000_1000;
/// Pas de mise hors tension commune Wi-Fi et Bluetooth.
pub const DIS_WLBT_PDNSUSEN_SOPC: u32 = 0x0004_0000;
/// Pas de sommeil commun Wi-Fi et Bluetooth.
pub const DIS_WLBT_LPSEN_LOPC: u32 = 0x02;
/// Mise hors tension matérielle.
pub const APDM_HPDN: u32 = 0x0000_8000;
/// Alimentation du système prête.
pub const RDY_SYSPWR: u32 = 0x0002_0000;
/// Plateforme (octet).
pub const PLATFORM_ENABLE: u32 = 0x0088;
/// Plateforme en marche.
pub const PLATFORM_EN: u8 = 0x01;
/// Contrôle SDIO et PCIe.
pub const SYS_SDIO_CTRL: u32 = 0x0070;
/// Calibrage PCIe.
pub const PCIE_CALIB_EN_V1: u32 = 0x1000;
/// Masque d'écriture du PMC.
pub const PMC_DBG_CTRL2: u32 = 0x00CC;
/// Masque d'écriture du PMC levé.
pub const SYSON_DIS_PMCR_AX_WRMSK: u32 = 0x04;
/// Isolation efuse vers cœur.
pub const ISO_EB2CORE: u32 = 0x0100;
/// Alimentation de l'efuse, bit 15.
pub const PWC_EV2EF_B15: u32 = 0x8000;
/// Alimentation de l'efuse, bit 14.
pub const PWC_EV2EF_B14: u32 = 0x4000;
/// Tirages vers le bas des broches.
pub const GPIO0_16_EECS_EESK_LED1_PULL_LOW_EN: u32 = 0x02E4;
/// Broche 10 tirée vers le bas.
pub const GPIO10_PULL_LOW_EN: u32 = 0x0400;
/// Broche 16 tirée vers le bas.
pub const GPIO16_PULL_LOW_EN_V1: u32 = 0x0008_0000;
/// Fonctions de la DMAC.
pub const DMAC_FUNC_EN: u32 = 0x8400;
/// Toutes les fonctions de la DMAC que `rtw8851b_pwr_on_func` met en marche.
pub const DMAC_FUNCTIONS: u32 = 0x7FFF_8000;
/// Fonctions de la CMAC.
pub const CMAC_FUNC_EN: u32 = 0xC000;
/// Toutes les fonctions de la CMAC que `rtw8851b_pwr_on_func` met en marche.
pub const CMAC_FUNCTIONS: u32 = 0x7000_803F;
/// Fonction des broches EECS et EESK.
pub const EECS_EESK_FUNC_SEL: u32 = 0x02D8;
/// Fonction de la broche EESK.
pub const PINMUX_EESK_FUNC_SEL_MASK: u32 = 0xF0;
/// EESK : journal du Bluetooth.
pub const PINMUX_EESK_FUNC_SEL_BT_LOG: u32 = 0x01;
/// Mémoire du quartz.
pub const XTAL_SI_SRAM_CTRL: u8 = 0xA1;
/// Mémoire du quartz coupée.
pub const XTAL_SI_SRAM_DIS: u8 = 0x02;
/// Mode du quartz, octet 2.
pub const XTAL_SI_XTAL_XMD_2: u8 = 0x24;
/// LDO en sommeil.
pub const XTAL_SI_LDO_LPS: u8 = 0x70;
/// Mode du quartz, octet 4.
pub const XTAL_SI_XTAL_XMD_4: u8 = 0x26;
/// Capacité en sommeil.
pub const XTAL_SI_LPS_CAP: u8 = 0x0F;
/// Commande du quartz.
pub const XTAL_SI_XTAL_DRV: u8 = 0x15;
/// Verrou de la commande.
pub const XTAL_SI_DRV_LATCH: u8 = 0x10;

/// Lecture de l'efuse.
pub const EFUSE_CTRL: u32 = 0x0030;
/// Adresse de l'octet de l'efuse.
pub const EF_ADDR_MASK: u32 = 0x07FF_0000;
/// Octet de l'efuse prêt.
pub const EF_RDY: u32 = 0x2000_0000;
