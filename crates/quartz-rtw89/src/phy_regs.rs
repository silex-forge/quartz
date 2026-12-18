// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Valeurs reprises de reg.h, mac.h, core.h et phy.h de rtw89 (génération
// « AX »), résolues par outils/consts.py ; chaque constante dit où Linux
// la définit.
//! Registres et champs de la MAC, de la bande de base (adresses BB, sans
//! la base `0x10000`) et de la radio (adresses RF), nommés comme les
//! macros de Linux.

// --- MAC, masques communs -------------------------------------------------

/// `R_AX_SYS_FUNC_EN` (reg.h:17).
pub const R_AX_SYS_FUNC_EN: u32 = 0x2;
/// `B_AX_FEN_BBRSTB` (reg.h:19).
pub const B_AX_FEN_BBRSTB: u8 = 0x1;
/// `B_AX_FEN_BB_GLB_RSTN` (reg.h:18).
pub const B_AX_FEN_BB_GLB_RSTN: u8 = 0x2;
/// `R_AX_WLRF_CTRL` (reg.h:322).
pub const R_AX_WLRF_CTRL: u32 = 0x2f0;
/// `B_AX_AFC_AFEDIG` (reg.h:323).
pub const B_AX_AFC_AFEDIG: u32 = 0x20000;
/// `FULL_BIT_MASK` (mac.h:1722).
pub const FULL_BIT_MASK: u8 = 0xff;
/// `R_AX_PHYREG_SET` (reg.h:521).
pub const R_AX_PHYREG_SET: u32 = 0x8040;
/// `PHYREG_SET_XYN_CYCLE` (reg.h:523).
pub const PHYREG_SET_XYN_CYCLE: u8 = 0xe;
/// `XTAL_SI_RF00S_EN` (mac.h:1706).
pub const XTAL_SI_RF00S_EN: u8 = 0x7;
/// `XTAL_SI_RF10S_EN` (mac.h:1709).
pub const XTAL_SI_RF10S_EN: u8 = 0x7;
/// `R_AX_GPIO16_23_FUNC_SEL` (reg.h:305).
pub const R_AX_GPIO16_23_FUNC_SEL: u32 = 0x2d8;
/// `B_AX_PINMUX_GPIO16_FUNC_SEL_MASK` (reg.h:307).
pub const B_AX_PINMUX_GPIO16_FUNC_SEL_MASK: u8 = 0xf;
/// `B_AX_PINMUX_GPIO17_FUNC_SEL_MASK` (reg.h:306).
pub const B_AX_PINMUX_GPIO17_FUNC_SEL_MASK: u8 = 0xf0;
/// `R_AX_TX_SUB_CARRIER_VALUE` (reg.h:2191).
pub const R_AX_TX_SUB_CARRIER_VALUE: u32 = 0xc088;
/// `R_AX_TXRATE_CHK` (reg.h:2590).
pub const R_AX_TXRATE_CHK: u32 = 0xc628;
/// `R_AX_WMAC_RFMOD` (reg.h:2170).
pub const R_AX_WMAC_RFMOD: u32 = 0xc010;
/// `B_AX_WMAC_RFMOD_MASK` (reg.h:2172).
pub const B_AX_WMAC_RFMOD_MASK: u8 = 0x3;
/// `B_AX_BAND_MODE` (reg.h:2593).
pub const B_AX_BAND_MODE: u8 = 0x10;
/// `B_AX_CHECK_CCK_EN` (reg.h:2596).
pub const B_AX_CHECK_CCK_EN: u8 = 0x1;
/// `B_AX_RTS_LIMIT_IN_OFDM6` (reg.h:2595).
pub const B_AX_RTS_LIMIT_IN_OFDM6: u8 = 0x2;
/// `R_AX_PWR_MACID_LMT_TABLE0` (reg.h:3562).
pub const R_AX_PWR_MACID_LMT_TABLE0: u32 = 0xd36c;
/// `R_AX_PWR_MACID_LMT_TABLE127` (reg.h:3563).
pub const R_AX_PWR_MACID_LMT_TABLE127: u32 = 0xd568;
/// `R_AX_PWR_NORM_FORCE1` (reg.h:3513).
pub const R_AX_PWR_NORM_FORCE1: u32 = 0xd260;
/// `B_AX_FORCE_NTX_VALUE` (reg.h:3530).
pub const B_AX_FORCE_NTX_VALUE: u32 = 0x20;
/// `B_AX_FORCE_NTX_EN` (reg.h:3529).
pub const B_AX_FORCE_NTX_EN: u32 = 0x40;
/// `R_AX_PWR_UL_CTRL2` (reg.h:3509).
pub const R_AX_PWR_UL_CTRL2: u32 = 0xd248;
/// `R_AX_PWR_COEXT_CTRL` (reg.h:3500).
pub const R_AX_PWR_COEXT_CTRL: u32 = 0xd220;
/// `R_AX_PWR_UL_CTRL0` (reg.h:3508).
pub const R_AX_PWR_UL_CTRL0: u32 = 0xd240;
/// `R_AX_PWR_UL_TB_CTRL` (reg.h:3534).
pub const R_AX_PWR_UL_TB_CTRL: u32 = 0xd288;
/// `B_AX_PWR_UL_TB_CTRL_EN` (reg.h:3535).
pub const B_AX_PWR_UL_TB_CTRL_EN: u32 = 0x80000000;
/// `R_AX_PWR_UL_TB_1T` (reg.h:3536).
pub const R_AX_PWR_UL_TB_1T: u32 = 0xd28c;
/// `B_AX_PWR_UL_TB_1T_MASK` (reg.h:3537).
pub const B_AX_PWR_UL_TB_1T_MASK: u32 = 0x1f;
/// `R_AX_PWR_UL_TB_2T` (reg.h:3540).
pub const R_AX_PWR_UL_TB_2T: u32 = 0xd290;
/// `B_AX_PWR_UL_TB_2T_MASK` (reg.h:3541).
pub const B_AX_PWR_UL_TB_2T_MASK: u32 = 0x1f;
/// `R_AX_PWR_RATE_CTRL` (reg.h:3493).
pub const R_AX_PWR_RATE_CTRL: u32 = 0xd200;
/// `CMAC1_START_ADDR_AX` (reg.h:3769).
pub const CMAC1_START_ADDR_AX: u32 = 0xe000;
/// `CMAC1_END_ADDR_AX` (reg.h:3770).
pub const CMAC1_END_ADDR_AX: u32 = 0xffff;
/// `R_AX_PPDU_STAT` (reg.h:3380).
pub const R_AX_PPDU_STAT: u32 = 0xce40;
/// `B_AX_PPDU_STAT_RPT_EN` (reg.h:3388).
pub const B_AX_PPDU_STAT_RPT_EN: u32 = 0x1;
/// `B_AX_APP_MAC_INFO_RPT` (reg.h:3387).
pub const B_AX_APP_MAC_INFO_RPT: u32 = 0x2;
/// `B_AX_APP_PLCP_HDR_RPT` (reg.h:3385).
pub const B_AX_APP_PLCP_HDR_RPT: u32 = 0x8;
/// `B_AX_PPDU_STAT_RPT_CRC32` (reg.h:3383).
pub const B_AX_PPDU_STAT_RPT_CRC32: u32 = 0x20;
/// `R_AX_HW_RPT_FWD` (reg.h:1832).
pub const R_AX_HW_RPT_FWD: u32 = 0x9c18;
/// `B_AX_FWD_PPDU_STAT_MASK` (reg.h:1833).
pub const B_AX_FWD_PPDU_STAT_MASK: u32 = 0x3;
/// `RTW89_PRPT_DEST_HOST` (reg.h:1834).
pub const RTW89_PRPT_DEST_HOST: u32 = 0x1;
/// `R_AX_CMAC_FUNC_EN` (reg.h:2145).
pub const R_AX_CMAC_FUNC_EN: u32 = 0xc000;
/// `B_AX_CMAC_EN` (reg.h:2148).
pub const B_AX_CMAC_EN: u32 = 0x40000000;
/// `MASKBYTE0` (core.h:40).
pub const MASKBYTE0: u32 = 0xff;
/// `MASKDWORD` (core.h:47).
pub const MASKDWORD: u32 = 0xffffffff;
/// `RFREG_MASK` (core.h:48).
pub const RFREG_MASK: u32 = 0xfffff;
/// `INV_RF_DATA` (core.h:49).
pub const INV_RF_DATA: u32 = 0xffffffff;
/// `BYPASS_CR_DATA` (core.h:50).
pub const BYPASS_CR_DATA: u32 = 0xbabecafe;
/// `RTW89_RF_ADDR_ADSEL_MASK` (phy.h:11).
pub const RTW89_RF_ADDR_ADSEL_MASK: u32 = 0x10000;
/// `XTAL_SI_WL_RFC_S0` (mac.h:1705).
pub const XTAL_SI_WL_RFC_S0: u8 = 0x80;
/// `XTAL_SI_WL_RFC_S1` (mac.h:1708).
pub const XTAL_SI_WL_RFC_S1: u8 = 0x81;

// --- Bande de base ------------------------------------------------------

/// `rtw89_phy_gen_ax.cr_base` (phy.c:9061) : base MMIO des registres BB.
pub const PHY_CR_BASE: u32 = 0x10000;
/// `rtw8851b_chip_info.rf_base_addr[RF_PATH_A]` (rtw8851b.c:2618).
pub const RF_BASE_ADDR_A: u32 = 0xe000;
/// `R_SWSI_V1` (reg.h:9160).
pub const R_SWSI_V1: u32 = 0x174c;
/// `B_SWSI_W_BUSY_V1` (reg.h:9161).
pub const B_SWSI_W_BUSY_V1: u32 = 0x1000000;
/// `B_SWSI_R_BUSY_V1` (reg.h:9162).
pub const B_SWSI_R_BUSY_V1: u32 = 0x2000000;
/// `B_SWSI_R_DATA_DONE_V1` (reg.h:9163).
pub const B_SWSI_R_DATA_DONE_V1: u32 = 0x4000000;
/// `R_SWSI_READ_ADDR_V1` (reg.h:8887).
pub const R_SWSI_READ_ADDR_V1: u32 = 0x378;
/// `B_SWSI_READ_ADDR_V1` (reg.h:8890).
pub const B_SWSI_READ_ADDR_V1: u32 = 0x7ff;
/// `B_SWSI_READ_ADDR_PATH_V1` (reg.h:8889).
pub const B_SWSI_READ_ADDR_PATH_V1: u32 = 0x700;
/// `B_SWSI_READ_ADDR_ADDR_V1` (reg.h:8888).
pub const B_SWSI_READ_ADDR_ADDR_V1: u32 = 0xff;
/// `R_SWSI_BIT_MASK_V1` (reg.h:8885).
pub const R_SWSI_BIT_MASK_V1: u32 = 0x374;
/// `R_SWSI_DATA_V1` (reg.h:8880).
pub const R_SWSI_DATA_V1: u32 = 0x370;
/// `B_SWSI_DATA_BIT_MASK_EN_V1` (reg.h:8884).
pub const B_SWSI_DATA_BIT_MASK_EN_V1: u32 = 0x80000000;
/// `B_SWSI_DATA_PATH_V1` (reg.h:8883).
pub const B_SWSI_DATA_PATH_V1: u32 = 0x70000000;
/// `B_SWSI_DATA_ADDR_V1` (reg.h:8882).
pub const B_SWSI_DATA_ADDR_V1: u32 = 0xff00000;
/// `B_SWSI_DATA_VAL_V1` (reg.h:8881).
pub const B_SWSI_DATA_VAL_V1: u32 = 0xfffff;
/// `R_IOQ_IQK_DPK` (reg.h:9041).
pub const R_IOQ_IQK_DPK: u32 = 0xc60;
/// `R_GNT_BT_WGT_EN` (reg.h:9046).
pub const R_GNT_BT_WGT_EN: u32 = 0xc6c;
/// `B_GNT_BT_WGT_EN` (reg.h:9047).
pub const B_GNT_BT_WGT_EN: u32 = 0x200000;
/// `R_P0_PATH_RST` (reg.h:9954).
pub const R_P0_PATH_RST: u32 = 0x58ac;
/// `R_NCTL_CFG` (reg.h:10148).
pub const R_NCTL_CFG: u32 = 0x8000;
/// `R_RFE_SEL0_A2` (reg.h:8875).
pub const R_RFE_SEL0_A2: u32 = 0x33c;
/// `B_RFE_SEL0_MASK` (reg.h:8876).
pub const B_RFE_SEL0_MASK: u32 = 0x3;
/// `R_RFE_INV0` (reg.h:9948).
pub const R_RFE_INV0: u32 = 0x5890;
/// `R_RFE_SEL0_BASE` (reg.h:9944).
pub const R_RFE_SEL0_BASE: u32 = 0x5880;
/// `B_RFE_SEL0_SRC_MASK` (reg.h:9945).
pub const B_RFE_SEL0_SRC_MASK: u32 = 0xf;
/// `RFE_SEL0_SRC_ANTSEL_0` (reg.h:9947).
pub const RFE_SEL0_SRC_ANTSEL_0: u32 = 0x8;
/// `R_RXSCOBC` (reg.h:9386).
pub const R_RXSCOBC: u32 = 0x23b0;
/// `B_RXSCOBC_TH` (reg.h:9387).
pub const B_RXSCOBC_TH: u32 = 0x7ffff;
/// `R_RXSCOCCK` (reg.h:9388).
pub const R_RXSCOCCK: u32 = 0x23b4;
/// `B_RXSCOCCK_TH` (reg.h:9389).
pub const B_RXSCOCCK_TH: u32 = 0x7ffff;
/// `R_PATH0_G_TIA1_LNA6_OP1DB_V1` (reg.h:9644).
pub const R_PATH0_G_TIA1_LNA6_OP1DB_V1: u32 = 0x4694;
/// `R_P0_AGC_RSVD` (reg.h:9778).
pub const R_P0_AGC_RSVD: u32 = 0x4acc;
/// `B_PATH0_R_G_OFST_MASK` (reg.h:9645).
pub const B_PATH0_R_G_OFST_MASK: u32 = 0xff0000;
/// `R_P0_RPL1` (reg.h:9744).
pub const R_P0_RPL1: u32 = 0x49b0;
/// `B_P0_RPL1_BIAS_MASK` (reg.h:9750).
pub const B_P0_RPL1_BIAS_MASK: u32 = 0xff;
/// `R_P1_RPL1` (reg.h:9765).
pub const R_P1_RPL1: u32 = 0x4a00;
/// `R_RX_RPL_OFST` (reg.h:9384).
pub const R_RX_RPL_OFST: u32 = 0x23ac;
/// `B_RX_RPL_OFST_CCK_MASK` (reg.h:9385).
pub const B_RX_RPL_OFST_CCK_MASK: u32 = 0x7f;
/// `B_P0_RPL1_20_MASK` (reg.h:9747).
pub const B_P0_RPL1_20_MASK: u32 = 0xff00;
/// `B_P0_RPL1_40_MASK` (reg.h:9746).
pub const B_P0_RPL1_40_MASK: u32 = 0xff0000;
/// `B_P0_RPL1_41_MASK` (reg.h:9745).
pub const B_P0_RPL1_41_MASK: u32 = 0xff000000;
/// `B_P0_RPL1_SHIFT` (reg.h:9749).
pub const B_P0_RPL1_SHIFT: u32 = 0x8;
/// `B_P0_RPL1_MASK` (reg.h:9748).
pub const B_P0_RPL1_MASK: u32 = 0xffffff00;
/// `B_P0_RTL2_42_MASK` (reg.h:9755).
pub const B_P0_RTL2_42_MASK: u32 = 0xff;
/// `B_P0_RTL2_80_MASK` (reg.h:9754).
pub const B_P0_RTL2_80_MASK: u32 = 0xff00;
/// `B_P0_RTL2_81_MASK` (reg.h:9753).
pub const B_P0_RTL2_81_MASK: u32 = 0xff0000;
/// `B_P0_RTL2_8A_MASK` (reg.h:9752).
pub const B_P0_RTL2_8A_MASK: u32 = 0xff000000;
/// `R_P0_RPL2` (reg.h:9751).
pub const R_P0_RPL2: u32 = 0x49b4;
/// `R_P1_RPL2` (reg.h:9766).
pub const R_P1_RPL2: u32 = 0x4a04;
/// `B_P0_RTL3_82_MASK` (reg.h:9760).
pub const B_P0_RTL3_82_MASK: u32 = 0xff;
/// `B_P0_RTL3_83_MASK` (reg.h:9759).
pub const B_P0_RTL3_83_MASK: u32 = 0xff00;
/// `B_P0_RTL3_84_MASK` (reg.h:9758).
pub const B_P0_RTL3_84_MASK: u32 = 0xff0000;
/// `B_P0_RTL3_89_MASK` (reg.h:9757).
pub const B_P0_RTL3_89_MASK: u32 = 0xff000000;
/// `R_P0_RPL3` (reg.h:9756).
pub const R_P0_RPL3: u32 = 0x49b8;
/// `R_P1_RPL3` (reg.h:9767).
pub const R_P1_RPL3: u32 = 0x4a08;
/// `R_PATH0_BAND_SEL_V1` (reg.h:9649).
pub const R_PATH0_BAND_SEL_V1: u32 = 0x4738;
/// `B_PATH0_BAND_SEL_MSK_V1` (reg.h:9650).
pub const B_PATH0_BAND_SEL_MSK_V1: u32 = 0x20000;
/// `R_FC0_BW_V1` (reg.h:9724).
pub const R_FC0_BW_V1: u32 = 0x49c0;
/// `B_FC0_BW_INV` (reg.h:9729).
pub const B_FC0_BW_INV: u32 = 0x7f;
/// `R_TXFIR0` (reg.h:9346).
pub const R_TXFIR0: u32 = 0x2300;
/// `B_TXFIR_C01` (reg.h:9347).
pub const B_TXFIR_C01: u32 = 0xffffff;
/// `R_TXFIR2` (reg.h:9348).
pub const R_TXFIR2: u32 = 0x2304;
/// `B_TXFIR_C23` (reg.h:9349).
pub const B_TXFIR_C23: u32 = 0xffffff;
/// `R_TXFIR4` (reg.h:9350).
pub const R_TXFIR4: u32 = 0x2308;
/// `B_TXFIR_C45` (reg.h:9351).
pub const B_TXFIR_C45: u32 = 0xffffff;
/// `R_TXFIR6` (reg.h:9352).
pub const R_TXFIR6: u32 = 0x230c;
/// `B_TXFIR_C67` (reg.h:9353).
pub const B_TXFIR_C67: u32 = 0xffffff;
/// `R_TXFIR8` (reg.h:9354).
pub const R_TXFIR8: u32 = 0x2310;
/// `B_TXFIR_C89` (reg.h:9355).
pub const B_TXFIR_C89: u32 = 0xffffff;
/// `R_TXFIRA` (reg.h:9356).
pub const R_TXFIRA: u32 = 0x2314;
/// `B_TXFIR_CAB` (reg.h:9357).
pub const B_TXFIR_CAB: u32 = 0xffffff;
/// `R_TXFIRC` (reg.h:9358).
pub const R_TXFIRC: u32 = 0x2318;
/// `B_TXFIR_CCD` (reg.h:9359).
pub const B_TXFIR_CCD: u32 = 0xffffff;
/// `R_TXFIRE` (reg.h:9360).
pub const R_TXFIRE: u32 = 0x231c;
/// `B_TXFIR_CEF` (reg.h:9361).
pub const B_TXFIR_CEF: u32 = 0xffffff;
/// `R_P0_CFCH_BW1` (reg.h:10412).
pub const R_P0_CFCH_BW1: u32 = 0xc0d8;
/// `B_P0_CFCH_BW1` (reg.h:10414).
pub const B_P0_CFCH_BW1: u32 = 0x1e0;
/// `R_DRCK` (reg.h:10391).
pub const R_DRCK: u32 = 0xc0c4;
/// `B_DRCK_MUL` (reg.h:10392).
pub const B_DRCK_MUL: u32 = 0x3e0000;
/// `R_ADCMOD` (reg.h:10417).
pub const R_ADCMOD: u32 = 0xc0e8;
/// `B_ADCMOD_LP` (reg.h:10418).
pub const B_ADCMOD_LP: u32 = 0xffff0000;
/// `R_DCIM` (reg.h:10420).
pub const R_DCIM: u32 = 0xc0ec;
/// `B_DCIM_RC` (reg.h:10421).
pub const B_DCIM_RC: u32 = 0xff0000;
/// `R_P0_CFCH_BW0` (reg.h:10408).
pub const R_P0_CFCH_BW0: u32 = 0xc0d4;
/// `B_P0_CFCH_CTL` (reg.h:10411).
pub const B_P0_CFCH_CTL: u32 = 0x780;
/// `B_P0_CFCH_EN` (reg.h:10410).
pub const B_P0_CFCH_EN: u32 = 0x7800;
/// `B_P0_CFCH_BW0` (reg.h:10409).
pub const B_P0_CFCH_BW0: u32 = 0xc000000;
/// `B_DCIM_FR` (reg.h:10422).
pub const B_DCIM_FR: u32 = 0x6000;
/// `R_WDADC` (reg.h:10415).
pub const R_WDADC: u32 = 0xc0e4;
/// `B_WDADC_SEL` (reg.h:10416).
pub const B_WDADC_SEL: u32 = 0x30;
/// `R_ADDCK0D` (reg.h:10423).
pub const R_ADDCK0D: u32 = 0xc0f0;
/// `B_ADDCK_DS` (reg.h:10426).
pub const B_ADDCK_DS: u32 = 0x10000;
/// `R_P0_RXCK` (reg.h:9105).
pub const R_P0_RXCK: u32 = 0x12a0;
/// `B_P0_RXCK_ADJ` (reg.h:9106).
pub const B_P0_RXCK_ADJ: u32 = 0xff800000;
/// `B_FC0_BW_SET` (reg.h:9725).
pub const B_FC0_BW_SET: u32 = 0xc0000000;
/// `R_CHBW_MOD_V1` (reg.h:9734).
pub const R_CHBW_MOD_V1: u32 = 0x49c4;
/// `B_CHBW_MOD_SBW` (reg.h:9736).
pub const B_CHBW_MOD_SBW: u32 = 0x3000;
/// `B_CHBW_MOD_PRICH` (reg.h:9737).
pub const B_CHBW_MOD_PRICH: u32 = 0xf00;
/// `R_RXCCA` (reg.h:9366).
pub const R_RXCCA: u32 = 0x2344;
/// `B_RXCCA_DIS` (reg.h:9367).
pub const B_RXCCA_DIS: u32 = 0x80000000;
/// `R_PD_ARBITER_OFF` (reg.h:9062).
pub const R_PD_ARBITER_OFF: u32 = 0xc80;
/// `B_PD_ARBITER_OFF` (reg.h:9063).
pub const B_PD_ARBITER_OFF: u32 = 0x80000000;
/// `R_UPD_CLK_ADC` (reg.h:8908).
pub const R_UPD_CLK_ADC: u32 = 0x700;
/// `B_ENABLE_CCK` (reg.h:8912).
pub const B_ENABLE_CCK: u32 = 0x20;
/// `R_SEG0CSI_EN_V1` (reg.h:9510).
pub const R_SEG0CSI_EN_V1: u32 = 0x42c8;
/// `B_SEG0CSI_EN` (reg.h:9511).
pub const B_SEG0CSI_EN: u32 = 0x800000;
/// `R_SEG0CSI_V1` (reg.h:9507).
pub const R_SEG0CSI_V1: u32 = 0x42b0;
/// `B_SEG0CSI_IDX` (reg.h:9508).
pub const B_SEG0CSI_IDX: u32 = 0x7ff;
/// `R_PATH0_TX_CFR` (reg.h:9790).
pub const R_PATH0_TX_CFR: u32 = 0x4b30;
/// `B_PATH0_TX_CFR_LGC0` (reg.h:9792).
pub const B_PATH0_TX_CFR_LGC0: u32 = 0x3ff;
/// `B_PATH0_TX_CFR_LGC1` (reg.h:9791).
pub const B_PATH0_TX_CFR_LGC1: u32 = 0xffc00;
/// `R_PATH0_TX_POLAR_CLIPPING` (reg.h:9793).
pub const R_PATH0_TX_POLAR_CLIPPING: u32 = 0x4b3c;
/// `B_PATH0_TX_POLAR_CLIPPING_LGC0` (reg.h:9795).
pub const B_PATH0_TX_POLAR_CLIPPING_LGC0: u32 = 0xf000;
/// `B_PATH0_TX_POLAR_CLIPPING_LGC1` (reg.h:9794).
pub const B_PATH0_TX_POLAR_CLIPPING_LGC1: u32 = 0xf0000;
/// `R_PATH0_5MDET_V1` (reg.h:9805).
pub const R_PATH0_5MDET_V1: u32 = 0x46f8;
/// `B_PATH0_5MDET_EN` (reg.h:9806).
pub const B_PATH0_5MDET_EN: u32 = 0x1000;
/// `R_ASSIGN_SBD_OPT_V1` (reg.h:9526).
pub const R_ASSIGN_SBD_OPT_V1: u32 = 0x4440;
/// `B_ASSIGN_SBD_OPT_EN_V1` (reg.h:9527).
pub const B_ASSIGN_SBD_OPT_EN_V1: u32 = 0x80000000;
/// `R_S0_HW_SI_DIS` (reg.h:9103).
pub const R_S0_HW_SI_DIS: u32 = 0x1200;
/// `B_S0_HW_SI_DIS_W_R_TRIG` (reg.h:9104).
pub const B_S0_HW_SI_DIS_W_R_TRIG: u32 = 0x70000000;
/// `R_RSTB_ASYNC` (reg.h:8913).
pub const R_RSTB_ASYNC: u32 = 0x704;
/// `B_RSTB_ASYNC_ALL` (reg.h:8915).
pub const B_RSTB_ASYNC_ALL: u32 = 0x2;
/// `R_PD_CTRL` (reg.h:9039).
pub const R_PD_CTRL: u32 = 0xc3c;
/// `B_PD_HIT_DIS` (reg.h:9040).
pub const B_PD_HIT_DIS: u32 = 0x200;
/// `R_P0_TXPW_RSTB` (reg.h:9958).
pub const R_P0_TXPW_RSTB: u32 = 0x58dc;
/// `B_P0_TXPW_RSTB_MANON` (reg.h:9959).
pub const B_P0_TXPW_RSTB_MANON: u32 = 0x40000000;
/// `B_P0_TXPW_RSTB_TSSI` (reg.h:9960).
pub const B_P0_TXPW_RSTB_TSSI: u32 = 0x80000000;
/// `R_P0_TSSI_TRK` (reg.h:9909).
pub const R_P0_TSSI_TRK: u32 = 0x5818;
/// `B_P0_TSSI_TRK_EN` (reg.h:9910).
pub const B_P0_TSSI_TRK_EN: u32 = 0x40000000;
/// `R_P0_TRSW` (reg.h:9925).
pub const R_P0_TRSW: u32 = 0x5868;
/// `B_P0_TRSW_A` (reg.h:9928).
pub const B_P0_TRSW_A: u32 = 0x2;
/// `B_P0_TRSW_B` (reg.h:9930).
pub const B_P0_TRSW_B: u32 = 0x1;
/// `B_P0_TRSW_X` (reg.h:9927).
pub const B_P0_TRSW_X: u32 = 0x4;
/// `B_P0_TRSW_SO_A2` (reg.h:9932).
pub const B_P0_TRSW_SO_A2: u32 = 0xe0;
/// `R_RFE_SEL32_BASE` (reg.h:9946).
pub const R_RFE_SEL32_BASE: u32 = 0x5884;
/// `R_RFE_E_A2` (reg.h:8873).
pub const R_RFE_E_A2: u32 = 0x334;
/// `R_RFE_O_SEL_A2` (reg.h:8874).
pub const R_RFE_O_SEL_A2: u32 = 0x338;
/// `R_RFE_SEL32_A2` (reg.h:8877).
pub const R_RFE_SEL32_A2: u32 = 0x340;
/// `R_P0_EN_SOUND_WO_NDP` (reg.h:9079).
pub const R_P0_EN_SOUND_WO_NDP: u32 = 0xd7c;
/// `B_P0_EN_SOUND_WO_NDP` (reg.h:9080).
pub const B_P0_EN_SOUND_WO_NDP: u32 = 0x2;
/// `R_PATH0_BT_SHARE_V1` (reg.h:9652).
pub const R_PATH0_BT_SHARE_V1: u32 = 0x4738;
/// `B_PATH0_BT_SHARE_V1` (reg.h:9653).
pub const B_PATH0_BT_SHARE_V1: u32 = 0x80000;
/// `R_PATH0_BTG_PATH_V1` (reg.h:9654).
pub const R_PATH0_BTG_PATH_V1: u32 = 0x4738;
/// `B_PATH0_BTG_PATH_V1` (reg.h:9655).
pub const B_PATH0_BTG_PATH_V1: u32 = 0x400000;
/// `B_BT_SHARE` (reg.h:9735).
pub const B_BT_SHARE: u32 = 0x4000;
/// `B_ANT_RX_BT_SEG0` (reg.h:9726).
pub const B_ANT_RX_BT_SEG0: u32 = 0x3c00000;
/// `R_BT_DYN_DC_EST_EN_V1` (reg.h:9524).
pub const R_BT_DYN_DC_EST_EN_V1: u32 = 0x4420;
/// `B_BT_DYN_DC_EST_EN_MSK` (reg.h:9525).
pub const B_BT_DYN_DC_EST_EN_MSK: u32 = 0x80000000;
/// `R_MAC_PIN_SEL` (reg.h:8925).
pub const R_MAC_PIN_SEL: u32 = 0x734;
/// `B_CH_IDX_SEG0` (reg.h:8927).
pub const B_CH_IDX_SEG0: u32 = 0xff0000;
/// `R_ADC_FIFO` (reg.h:9339).
pub const R_ADC_FIFO: u32 = 0x20fc;
/// `B_ADC_FIFO_RST` (reg.h:9340).
pub const B_ADC_FIFO_RST: u32 = 0xff000000;
/// `B_ANT_RX_SEG0` (reg.h:9738).
pub const B_ANT_RX_SEG0: u32 = 0xf;
/// `B_ANT_RX_1RCCA_SEG0` (reg.h:9728).
pub const B_ANT_RX_1RCCA_SEG0: u32 = 0x3c000;
/// `B_ANT_RX_1RCCA_SEG1` (reg.h:9727).
pub const B_ANT_RX_1RCCA_SEG1: u32 = 0x3c0000;
/// `R_RXHT_MCS_LIMIT` (reg.h:9073).
pub const R_RXHT_MCS_LIMIT: u32 = 0xd18;
/// `B_RXHT_MCS_LIMIT` (reg.h:9074).
pub const B_RXHT_MCS_LIMIT: u32 = 0x300;
/// `R_RXVHT_MCS_LIMIT` (reg.h:9075).
pub const R_RXVHT_MCS_LIMIT: u32 = 0xd18;
/// `B_RXVHT_MCS_LIMIT` (reg.h:9076).
pub const B_RXVHT_MCS_LIMIT: u32 = 0x600000;
/// `R_RXHE` (reg.h:9081).
pub const R_RXHE: u32 = 0xd80;
/// `B_RXHE_USER_MAX` (reg.h:9084).
pub const B_RXHE_USER_MAX: u32 = 0x3fc0;
/// `B_RXHE_MAX_NSS` (reg.h:9083).
pub const B_RXHE_MAX_NSS: u32 = 0x1c000;
/// `B_RXHETB_MAX_NSS` (reg.h:9082).
pub const B_RXHETB_MAX_NSS: u32 = 0x3800000;
/// `R_MAC_SEL` (reg.h:8966).
pub const R_MAC_SEL: u32 = 0x9a4;
/// `B_MAC_SEL_MOD` (reg.h:8971).
pub const B_MAC_SEL_MOD: u32 = 0x1c;

// --- Radio (adresses RF du chemin A) ------------------------------------

/// `RR_CFGCH` (reg.h:8603).
pub const RR_CFGCH: u32 = 0x18;
/// `RR_CFGCH_V1` (reg.h:8604).
pub const RR_CFGCH_V1: u32 = 0x10018;
/// `RR_CFGCH_BW` (reg.h:8623).
pub const RR_CFGCH_BW: u32 = 0xc00;
/// `CFGCH_BW_20M` (reg.h:8625).
pub const CFGCH_BW_20M: u32 = 0x3;
/// `CFGCH_BW_40M` (reg.h:8626).
pub const CFGCH_BW_40M: u32 = 0x2;
/// `CFGCH_BW_80M` (reg.h:8627).
pub const CFGCH_BW_80M: u32 = 0x1;
/// `RR_CFGCH_POW_LCK` (reg.h:8609).
pub const RR_CFGCH_POW_LCK: u32 = 0x8000;
/// `RR_CFGCH_TRX_AH` (reg.h:8610).
pub const RR_CFGCH_TRX_AH: u32 = 0x4000;
/// `RR_CFGCH_BCN` (reg.h:8611).
pub const RR_CFGCH_BCN: u32 = 0x2000;
/// `RR_CFGCH_BW2` (reg.h:8612).
pub const RR_CFGCH_BW2: u32 = 0x1000;
/// `RR_CFGCH_BAND1` (reg.h:8605).
pub const RR_CFGCH_BAND1: u32 = 0x30000;
/// `RR_CFGCH_BAND0` (reg.h:8613).
pub const RR_CFGCH_BAND0: u32 = 0x300;
/// `RR_CFGCH_CH` (reg.h:8624).
pub const RR_CFGCH_CH: u32 = 0xff;
/// `CFGCH_BAND1_5G` (reg.h:8607).
pub const CFGCH_BAND1_5G: u32 = 0x1;
/// `CFGCH_BAND0_5G` (reg.h:8615).
pub const CFGCH_BAND0_5G: u32 = 0x1;
/// `RR_LDO` (reg.h:8789).
pub const RR_LDO: u32 = 0xb1;
/// `RR_LDO_SEL` (reg.h:8790).
pub const RR_LDO_SEL: u32 = 0x1c0;
/// `RR_LPF` (reg.h:8797).
pub const RR_LPF: u32 = 0xb7;
/// `RR_LPF_BUSY` (reg.h:8798).
pub const RR_LPF_BUSY: u32 = 0x100;
/// `RR_SYNFB` (reg.h:8801).
pub const RR_SYNFB: u32 = 0xc5;
/// `RR_SYNFB_LK` (reg.h:8802).
pub const RR_SYNFB_LK: u32 = 0x8000;
/// `RR_MMD` (reg.h:8809).
pub const RR_MMD: u32 = 0xd5;
/// `RR_MMD_RST_EN` (reg.h:8810).
pub const RR_MMD_RST_EN: u32 = 0x100;
/// `RR_MMD_RST_SYN` (reg.h:8811).
pub const RR_MMD_RST_SYN: u32 = 0x40;
/// `RR_LCK_TRG` (reg.h:8806).
pub const RR_LCK_TRG: u32 = 0xd3;
/// `RR_LCK_TRGSEL` (reg.h:8807).
pub const RR_LCK_TRGSEL: u32 = 0x100;
/// `RR_POW` (reg.h:8781).
pub const RR_POW: u32 = 0xa0;
/// `RR_SX` (reg.h:8786).
pub const RR_SX: u32 = 0xaf;
/// `RR_SYNLUT` (reg.h:8816).
pub const RR_SYNLUT: u32 = 0xdd;
/// `RR_SYNLUT_MOD` (reg.h:8817).
pub const RR_SYNLUT_MOD: u32 = 0x10;
/// `RR_POW_SYN` (reg.h:8782).
pub const RR_POW_SYN: u32 = 0xc;
/// `RR_VCO` (reg.h:8791).
pub const RR_VCO: u32 = 0xb2;
/// `RR_LCKST` (reg.h:8804).
pub const RR_LCKST: u32 = 0xcf;
/// `RR_LCKST_BIN` (reg.h:8805).
pub const RR_LCKST_BIN: u32 = 0x1;
/// `RR_LUTWE2` (reg.h:8827).
pub const RR_LUTWE2: u32 = 0xee;
/// `RR_LUTWE2_RTXBW` (reg.h:8828).
pub const RR_LUTWE2_RTXBW: u32 = 0x4;
/// `RR_LUTWA` (reg.h:8649).
pub const RR_LUTWA: u32 = 0x33;
/// `RR_LUTWA_M2` (reg.h:8652).
pub const RR_LUTWA_M2: u32 = 0x1f;
/// `RR_LUTWD0` (reg.h:8654).
pub const RR_LUTWD0: u32 = 0x3f;
/// `RR_LUTWD0_LB` (reg.h:8656).
pub const RR_LUTWD0_LB: u32 = 0x3f;

// --- Calibrations RF (rtw8851b_rfk.c) ----------------------------------

/// `R_AX_PWR_SWING_OTHER_CTRL0` (reg.h:3504).
pub const R_AX_PWR_SWING_OTHER_CTRL0: u32 = 0xd230;
/// `B_AX_CFIR_BY_RATE_OFF_MASK` (reg.h:3506).
pub const B_AX_CFIR_BY_RATE_OFF_MASK: u32 = 0x0003_ffff;
/// `RR_MOD` (reg.h:8555).
pub const RR_MOD: u32 = 0x0;
/// `RR_MOD_MASK` (reg.h:8559).
pub const RR_MOD_MASK: u32 = 0x000f_0000;
/// `RR_MOD_V_RX` (reg.h:8567).
pub const RR_MOD_V_RX: u32 = 0x3;
/// `RR_RSV1` (reg.h:8587).
pub const RR_RSV1: u32 = 0x5;
/// `RR_RSV1_RST` (reg.h:8588).
pub const RR_RSV1_RST: u32 = 0x1;
/// `RR_LCK_ST` (reg.h:8808).
pub const RR_LCK_ST: u32 = 0x10;
/// `RR_AACK` (reg.h:8803).
pub const RR_AACK: u32 = 0xca;
/// `RR_VCI` (reg.h:8795).
pub const RR_VCI: u32 = 0xb3;
/// `RR_VCI_ON` (reg.h:8796).
pub const RR_VCI_ON: u32 = 0x80;
/// `RR_VCO_SEL` (reg.h:8793).
pub const RR_VCO_SEL: u32 = 0x300;
/// `RR_IBD` (reg.h:8787).
pub const RR_IBD: u32 = 0xc9;
/// `RR_IBD_VAL` (reg.h:8788).
pub const RR_IBD_VAL: u32 = 0x1f;
/// `RR_RCKC` (reg.h:8634).
pub const RR_RCKC: u32 = 0x1b;
/// `RR_RCKC_CA` (reg.h:8635).
pub const RR_RCKC_CA: u32 = 0x7c00;
/// `RR_RCKS` (reg.h:8636).
pub const RR_RCKS: u32 = 0x1c;
/// `RR_DCK` (reg.h:8756).
pub const RR_DCK: u32 = 0x92;
/// `RR_DCK_LV` (reg.h:8761).
pub const RR_DCK_LV: u32 = 0x1;
/// `RR_DCK_S1` (reg.h:8757).
pub const RR_DCK_S1: u32 = 0x000f_0000;
/// `RR_DCK1` (reg.h:8762).
pub const RR_DCK1: u32 = 0x93;
/// `RR_DCK1_S1` (reg.h:8763).
pub const RR_DCK1_S1: u32 = 0x000f_0000;
/// `RR_LUTWE2_DIS` (reg.h:8829).
pub const RR_LUTWE2_DIS: u32 = 0x40;
/// `R_P0_NRBW` (reg.h:9120).
pub const R_P0_NRBW: u32 = 0x12b8;
/// `B_P0_NRBW_DBG` (reg.h:9121).
pub const B_P0_NRBW_DBG: u32 = 0x4000_0000;
/// `R_DCOF0` (reg.h:10359).
pub const R_DCOF0: u32 = 0xc000;
/// `B_DCOF0_RST` (reg.h:10360).
pub const B_DCOF0_RST: u32 = 0x0002_0000;
/// `B_DCOF0_V` (reg.h:10361).
pub const B_DCOF0_V: u32 = 0x1e;
/// `R_DCOF1` (reg.h:10362).
pub const R_DCOF1: u32 = 0xc004;
/// `B_DCOF1_RST` (reg.h:10364).
pub const B_DCOF1_RST: u32 = 0x0002_0000;
/// `B_DCOF1_S` (reg.h:10365).
pub const B_DCOF1_S: u32 = 0x1;
/// `R_DCOF8` (reg.h:10366).
pub const R_DCOF8: u32 = 0xc020;
/// `B_DCOF8_V` (reg.h:10367).
pub const B_DCOF8_V: u32 = 0x1e;
/// `R_DCOF9` (reg.h:10368).
pub const R_DCOF9: u32 = 0xc024;
/// `B_DCOF9_RST` (reg.h:10370).
pub const B_DCOF9_RST: u32 = 0x0002_0000;
/// `R_DACK_S0P0` (reg.h:10371).
pub const R_DACK_S0P0: u32 = 0xc040;
/// `B_DACK_S0P0_OK` (reg.h:10372).
pub const B_DACK_S0P0_OK: u32 = 0x8000_0000;
/// `R_DACK_BIAS00` (reg.h:10373).
pub const R_DACK_BIAS00: u32 = 0xc048;
/// `B_DACK_BIAS00` (reg.h:10374).
pub const B_DACK_BIAS00: u32 = 0xffc;
/// `R_DACK_S0P2` (reg.h:10375).
pub const R_DACK_S0P2: u32 = 0xc05c;
/// `B_DACK_S0M0` (reg.h:10376).
pub const B_DACK_S0M0: u32 = 0xff00_0000;
/// `B_DACK_S0P2_OK` (reg.h:10377).
pub const B_DACK_S0P2_OK: u32 = 0x4;
/// `R_DACK_DADCK00` (reg.h:10378).
pub const R_DACK_DADCK00: u32 = 0xc060;
/// `B_DACK_DADCK00` (reg.h:10379).
pub const B_DACK_DADCK00: u32 = 0xff00_0000;
/// `R_DACK_S0P1` (reg.h:10380).
pub const R_DACK_S0P1: u32 = 0xc064;
/// `B_DACK_S0P1_OK` (reg.h:10381).
pub const B_DACK_S0P1_OK: u32 = 0x8000_0000;
/// `R_DACK_BIAS01` (reg.h:10382).
pub const R_DACK_BIAS01: u32 = 0xc06c;
/// `B_DACK_BIAS01` (reg.h:10383).
pub const B_DACK_BIAS01: u32 = 0xffc;
/// `R_DACK_S0P3` (reg.h:10384).
pub const R_DACK_S0P3: u32 = 0xc080;
/// `B_DACK_S0M1` (reg.h:10385).
pub const B_DACK_S0M1: u32 = 0xff00_0000;
/// `B_DACK_S0P3_OK` (reg.h:10386).
pub const B_DACK_S0P3_OK: u32 = 0x4;
/// `R_DACK_DADCK01` (reg.h:10387).
pub const R_DACK_DADCK01: u32 = 0xc084;
/// `B_DACK_DADCK01` (reg.h:10388).
pub const B_DACK_DADCK01: u32 = 0xff00_0000;
/// `R_DRCK_FH` (reg.h:10389).
pub const R_DRCK_FH: u32 = 0xc094;
/// `B_DRCK_LAT` (reg.h:10390).
pub const B_DRCK_LAT: u32 = 0x200;
/// `B_DRCK_IDLE` (reg.h:10393).
pub const B_DRCK_IDLE: u32 = 0x200;
/// `B_DRCK_EN` (reg.h:10394).
pub const B_DRCK_EN: u32 = 0x40;
/// `B_DRCK_VAL` (reg.h:10395).
pub const B_DRCK_VAL: u32 = 0x1f;
/// `R_DRCK_RES` (reg.h:10396).
pub const R_DRCK_RES: u32 = 0xc0c8;
/// `B_DRCK_POL` (reg.h:10398).
pub const B_DRCK_POL: u32 = 0x8;
/// `R_ADDCK0` (reg.h:10427).
pub const R_ADDCK0: u32 = 0xc0f4;
/// `B_ADDCK0_IQ` (reg.h:10429).
pub const B_ADDCK0_IQ: u32 = 0x400;
/// `B_ADDCK0` (reg.h:10430).
pub const B_ADDCK0: u32 = 0x300;
/// `B_ADDCK0_EN` (reg.h:10432).
pub const B_ADDCK0_EN: u32 = 0x10;
/// `B_ADDCK0_RST` (reg.h:10434).
pub const B_ADDCK0_RST: u32 = 0x4;
/// `R_ADDCK0_RL` (reg.h:10435).
pub const R_ADDCK0_RL: u32 = 0xc0f8;
/// `B_ADDCK0_RLS` (reg.h:10436).
pub const B_ADDCK0_RLS: u32 = 0x3000_0000;
/// `B_ADDCK0_RL1` (reg.h:10437).
pub const B_ADDCK0_RL1: u32 = 0x0ffc_0000;
/// `B_ADDCK0_RL0` (reg.h:10438).
pub const B_ADDCK0_RL0: u32 = 0x0003_ff00;
/// `R_ADDCKR0` (reg.h:10439).
pub const R_ADDCKR0: u32 = 0xc0fc;
/// `B_ADDCKR0_A0` (reg.h:10440).
pub const B_ADDCKR0_A0: u32 = 0x000f_fc00;
/// `B_ADDCKR0_DC` (reg.h:10441).
pub const B_ADDCKR0_DC: u32 = 0xfff0;
/// `B_ADDCKR0_A1` (reg.h:10442).
pub const B_ADDCKR0_A1: u32 = 0x3ff;
/// `R_DACKN0_CTL` (reg.h:10499).
pub const R_DACKN0_CTL: u32 = 0xc210;
/// `B_DACKN0_EN` (reg.h:10500).
pub const B_DACKN0_EN: u32 = 0x1;
/// `B_DACKN0_V` (reg.h:10501).
pub const B_DACKN0_V: u32 = 0x003f_c000;
/// `R_DACKN1_CTL` (reg.h:10502).
pub const R_DACKN1_CTL: u32 = 0xc224;
/// `B_DACKN1_V` (reg.h:10503).
pub const B_DACKN1_V: u32 = 0x003f_c000;
