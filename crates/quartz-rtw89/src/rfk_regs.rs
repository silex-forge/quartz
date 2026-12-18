// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Valeurs reprises de reg.h et core.h de rtw89, résolues par
// outils/gen_regs.py ; chaque constante dit où Linux la définit.
//! Registres et champs des calibrations RF de chaque canal (IQK, DPK,
//! TSSI), nommés comme les macros de Linux ; ceux qu'elles partagent
//! avec l'initialisation sont dans [`crate::phy_regs`].

/// `B_ADCMOD_AUTO_RST` (reg.h:10419).
pub const B_ADCMOD_AUTO_RST: u32 = 0x40;
/// `B_ADC_FIFO_RXK` (reg.h:9341).
pub const B_ADC_FIFO_RXK: u32 = 0xffff_0000;
/// `B_ANAPAR_15` (reg.h:8866).
pub const B_ANAPAR_15: u32 = 0xffff_0000;
/// `B_ANAPAR_PW15` (reg.h:8862).
pub const B_ANAPAR_PW15: u32 = 0xff00_0000;
/// `B_CFIR_LUT_G2` (reg.h:10270).
pub const B_CFIR_LUT_G2: u32 = 0x4;
/// `B_CFIR_LUT_G3` (reg.h:10269).
pub const B_CFIR_LUT_G3: u32 = 0x8;
/// `B_CFIR_LUT_GP` (reg.h:10272).
pub const B_CFIR_LUT_GP: u32 = 0x3;
/// `B_CFIR_LUT_GP_V1` (reg.h:10271).
pub const B_CFIR_LUT_GP_V1: u32 = 0x7;
/// `B_CFIR_LUT_SEL` (reg.h:10266).
pub const B_CFIR_LUT_SEL: u32 = 0x100;
/// `B_DPD_GDIS` (reg.h:9883).
pub const B_DPD_GDIS: u32 = 0x2000;
/// `B_DPD_LBK` (reg.h:10277).
pub const B_DPD_LBK: u32 = 0x80;
/// `B_DPD_MEN` (reg.h:10283).
pub const B_DPD_MEN: u32 = 0xf000_0000;
/// `B_DPD_ORDER` (reg.h:10284).
pub const B_DPD_ORDER: u32 = 0x0700_0000;
/// `B_DPD_SEL` (reg.h:10287).
pub const B_DPD_SEL: u32 = 0x3f00;
/// `B_DPK_CFG2_ST` (reg.h:10201).
pub const B_DPK_CFG2_ST: u32 = 0x4000;
/// `B_DPK_GL_A0` (reg.h:10304).
pub const B_DPK_GL_A0: u32 = 0xf000_0000;
/// `B_DPK_GL_A1` (reg.h:10305).
pub const B_DPK_GL_A1: u32 = 0x0003_ffff;
/// `B_DPK_GN_AG` (reg.h:10275).
pub const B_DPK_GN_AG: u32 = 0x3ff;
/// `B_DPK_GN_EN` (reg.h:10274).
pub const B_DPK_GN_EN: u32 = 0x0003_0000;
/// `B_DPK_IDL` (reg.h:10191).
pub const B_DPK_IDL: u32 = 0x100;
/// `B_DPK_IDL_SEL` (reg.h:10190).
pub const B_DPK_IDL_SEL: u32 = 0x600;
/// `B_IDL_MD500` (reg.h:10212).
pub const B_IDL_MD500: u32 = 0x1;
/// `B_IDL_MD530` (reg.h:10211).
pub const B_IDL_MD530: u32 = 0x2;
/// `B_IQK_DIF2_RXPI` (reg.h:10164).
pub const B_IQK_DIF2_RXPI: u32 = 0x000f_ffff;
/// `B_IQK_DIF4_RXT` (reg.h:10166).
pub const B_IQK_DIF4_RXT: u32 = 0x0fff_0000;
/// `B_IQK_DIF4_TXT` (reg.h:10167).
pub const B_IQK_DIF4_TXT: u32 = 0xfff;
/// `B_IQK_RES_RXCFIR` (reg.h:10248).
pub const B_IQK_RES_RXCFIR: u32 = 0xf;
/// `B_IQK_RFC_ON` (reg.h:9884).
pub const B_IQK_RFC_ON: u32 = 0x2;
/// `B_IQK_RXAGC` (reg.h:10172).
pub const B_IQK_RXAGC: u32 = 0xe000;
/// `B_KIP_IQP_IQSW` (reg.h:10294).
pub const B_KIP_IQP_IQSW: u32 = 0x3f;
/// `B_KIP_IQP_SW` (reg.h:10293).
pub const B_KIP_IQP_SW: u32 = 0x3000;
/// `B_KIP_MOD` (reg.h:10183).
pub const B_KIP_MOD: u32 = 0x000f_ffff;
/// `B_KIP_RPT1_SEL` (reg.h:10206).
pub const B_KIP_RPT1_SEL: u32 = 0x003f_0000;
/// `B_KIP_RPT_SEL` (reg.h:10296).
pub const B_KIP_RPT_SEL: u32 = 0x003f_0000;
/// `B_KPATH_CFG_ED` (reg.h:10204).
pub const B_KPATH_CFG_ED: u32 = 0x0030_0000;
/// `B_LDL_NORM_OP` (reg.h:10195).
pub const B_LDL_NORM_OP: u32 = 0x3;
/// `B_LDL_NORM_PN` (reg.h:10194).
pub const B_LDL_NORM_PN: u32 = 0x1f00;
/// `B_LOAD_COEF_DI` (reg.h:10301).
pub const B_LOAD_COEF_DI: u32 = 0x2;
/// `B_LOAD_COEF_MDPD` (reg.h:10299).
pub const B_LOAD_COEF_MDPD: u32 = 0x0001_0000;
/// `B_MDPK_RX_DCK_EN` (reg.h:10181).
pub const B_MDPK_RX_DCK_EN: u32 = 0x8000_0000;
/// `B_MDPK_SYNC_DMAN` (reg.h:10179).
pub const B_MDPK_SYNC_DMAN: u32 = 0x7000_0000;
/// `B_NCTL_N1_CIP` (reg.h:10156).
pub const B_NCTL_N1_CIP: u32 = 0xff;
/// `B_NCTL_RPT_FLG` (reg.h:10154).
pub const B_NCTL_RPT_FLG: u32 = 0x0400_0000;
/// `B_P0_AGC_EN` (reg.h:9665).
pub const B_P0_AGC_EN: u32 = 0x8000_0000;
/// `B_P0_RFCTM_VAL` (reg.h:9923).
pub const B_P0_RFCTM_VAL: u32 = 0x03f0_0000;
/// `B_P0_RXCK_ON` (reg.h:9109).
pub const B_P0_RXCK_ON: u32 = 0x0008_0000;
/// `B_P0_RXCK_VAL` (reg.h:9110).
pub const B_P0_RXCK_VAL: u32 = 0x0007_0000;
/// `B_P0_TMETER` (reg.h:9902).
pub const B_P0_TMETER: u32 = 0xfc00;
/// `B_P0_TMETER_DIS` (reg.h:9903).
pub const B_P0_TMETER_DIS: u32 = 0x0001_0000;
/// `B_P0_TMETER_TRK` (reg.h:9904).
pub const B_P0_TMETER_TRK: u32 = 0x0100_0000;
/// `B_P0_TSSI_EN` (reg.h:9917).
pub const B_P0_TSSI_EN: u32 = 0x8000_0000;
/// `B_P0_TSSI_MV_CLR` (reg.h:9965).
pub const B_P0_TSSI_MV_CLR: u32 = 0x4000;
/// `B_P0_TSSI_OFT` (reg.h:9913).
pub const B_P0_TSSI_OFT: u32 = 0xff;
/// `B_P0_TSSI_OFT_EN` (reg.h:9912).
pub const B_P0_TSSI_OFT_EN: u32 = 0x1000_0000;
/// `B_P0_TSSI_RFC` (reg.h:9911).
pub const B_P0_TSSI_RFC: u32 = 0x1800_0000;
/// `B_P0_TSSI_SLOPE_CAL_EN` (reg.h:9915).
pub const B_P0_TSSI_SLOPE_CAL_EN: u32 = 0x0010_0000;
/// `B_P0_TXCK_ALL` (reg.h:9108).
pub const B_P0_TXCK_ALL: u32 = 0x000f_f000;
/// `B_P0_TXCK_ON` (reg.h:9111).
pub const B_P0_TXCK_ON: u32 = 0x8000;
/// `B_P0_TXCK_VAL` (reg.h:9112).
pub const B_P0_TXCK_VAL: u32 = 0x7000;
/// `B_PRT_COM_CORI` (reg.h:10232).
pub const B_PRT_COM_CORI: u32 = 0xff;
/// `B_PRT_COM_CORV` (reg.h:10227).
pub const B_PRT_COM_CORV: u32 = 0xff00;
/// `B_PRT_COM_DCI` (reg.h:10226).
pub const B_PRT_COM_DCI: u32 = 0x0fff_0000;
/// `B_PRT_COM_DCQ` (reg.h:10229).
pub const B_PRT_COM_DCQ: u32 = 0xfff;
/// `B_PRT_COM_GL` (reg.h:10231).
pub const B_PRT_COM_GL: u32 = 0xf0;
/// `B_RPT_COM_RDY` (reg.h:10228).
pub const B_RPT_COM_RDY: u32 = 0xffff;
/// `B_RPT_PER_KSET` (reg.h:10307).
pub const B_RPT_PER_KSET: u32 = 0xe000_0000;
/// `B_TPG_MOD_F` (reg.h:10175).
pub const B_TPG_MOD_F: u32 = 0x6;
/// `B_TXPWRB_ON` (reg.h:9887).
pub const B_TXPWRB_ON: u32 = 0x1000_0000;
/// `B_TXPWRB_RDY` (reg.h:9900).
pub const B_TXPWRB_RDY: u32 = 0x8000;
/// `B_TXPWRB_VAL` (reg.h:9888).
pub const B_TXPWRB_VAL: u32 = 0x0ff8_0000;
/// `MASKBYTE2` (core.h:42).
pub const MASKBYTE2: u32 = 0x00ff_0000;
/// `MASKBYTE3` (core.h:43).
pub const MASKBYTE3: u32 = 0xff00_0000;
/// `MASKHWORD` (core.h:45).
pub const MASKHWORD: u32 = 0xffff_0000;
/// `MASKLWORD` (core.h:46).
pub const MASKLWORD: u32 = 0xffff;
/// `RR_BBDC` (reg.h:8589).
pub const RR_BBDC: u32 = 0x0001_0005;
/// `RR_BBDC_SEL` (reg.h:8590).
pub const RR_BBDC_SEL: u32 = 0x1;
/// `RR_BIASA` (reg.h:8693).
pub const RR_BIASA: u32 = 0x60;
/// `RR_BIASA_A` (reg.h:8700).
pub const RR_BIASA_A: u32 = 0x7;
/// `RR_BTC` (reg.h:8631).
pub const RR_BTC: u32 = 0x1a;
/// `RR_BTC_RXBB` (reg.h:8633).
pub const RR_BTC_RXBB: u32 = 0xc00;
/// `RR_BTC_TXBB` (reg.h:8632).
pub const RR_BTC_TXBB: u32 = 0x7000;
/// `RR_LUTDBG` (reg.h:8822).
pub const RR_LUTDBG: u32 = 0xdf;
/// `RR_LUTDBG_LOK` (reg.h:8824).
pub const RR_LUTDBG_LOK: u32 = 0x4;
/// `RR_LUTDBG_TIA` (reg.h:8823).
pub const RR_LUTDBG_TIA: u32 = 0x1000;
/// `RR_LUTWA_M1` (reg.h:8651).
pub const RR_LUTWA_M1: u32 = 0xff;
/// `RR_LUTWE` (reg.h:8830).
pub const RR_LUTWE: u32 = 0xef;
/// `RR_LUTWE_LOK` (reg.h:8831).
pub const RR_LUTWE_LOK: u32 = 0x4;
/// `RR_MOD_RGM` (reg.h:8561).
pub const RR_MOD_RGM: u32 = 0x3ff0;
/// `RR_MOD_RXB` (reg.h:8562).
pub const RR_MOD_RXB: u32 = 0x3e0;
/// `RR_MOD_V1` (reg.h:8556).
pub const RR_MOD_V1: u32 = 0x0001_0000;
/// `RR_RAA2_SATT` (reg.h:8736).
pub const RR_RAA2_SATT: u32 = 0xe000;
/// `RR_RCKD` (reg.h:8818).
pub const RR_RCKD: u32 = 0xde;
/// `RR_RCKD_BW` (reg.h:8820).
pub const RR_RCKD_BW: u32 = 0x4;
/// `RR_RXA2` (reg.h:8735).
pub const RR_RXA2: u32 = 0x8c;
/// `RR_RXA2_ATT` (reg.h:8743).
pub const RR_RXA2_ATT: u32 = 0xf;
/// `RR_RXBB` (reg.h:8718).
pub const RR_RXBB: u32 = 0x83;
/// `RR_RXBB2` (reg.h:8747).
pub const RR_RXBB2: u32 = 0x8f;
/// `RR_RXBB2_CKT` (reg.h:8749).
pub const RR_RXBB2_CKT: u32 = 0x1000;
/// `RR_RXBB2_EBW` (reg.h:8752).
pub const RR_RXBB2_EBW: u32 = 0x60;
/// `RR_RXBB_ATTC` (reg.h:8725).
pub const RR_RXBB_ATTC: u32 = 0x7;
/// `RR_RXBB_ATTR` (reg.h:8724).
pub const RR_RXBB_ATTR: u32 = 0xf0;
/// `RR_RXBB_C2` (reg.h:8721).
pub const RR_RXBB_C2: u32 = 0xf00;
/// `RR_RXKPLL` (reg.h:8639).
pub const RR_RXKPLL: u32 = 0x1e;
/// `RR_RXKPLL_OFF` (reg.h:8640).
pub const RR_RXKPLL_OFF: u32 = 0x3f;
/// `RR_RXKPLL_POW` (reg.h:8641).
pub const RR_RXKPLL_POW: u32 = 0x0008_0000;
/// `RR_TXGA_V1` (reg.h:8674).
pub const RR_TXGA_V1: u32 = 0x0001_0055;
/// `RR_TXGA_V1_TRK_EN` (reg.h:8675).
pub const RR_TXGA_V1_TRK_EN: u32 = 0x80;
/// `RR_TXIG` (reg.h:8596).
pub const RR_TXIG: u32 = 0x11;
/// `RR_TXIG_GR0` (reg.h:8599).
pub const RR_TXIG_GR0: u32 = 0x3;
/// `RR_TXIG_GR1` (reg.h:8598).
pub const RR_TXIG_GR1: u32 = 0x70;
/// `RR_TXIG_TG` (reg.h:8597).
pub const RR_TXIG_TG: u32 = 0x0001_f000;
/// `R_ANAPAR` (reg.h:8865).
pub const R_ANAPAR: u32 = 0x32c;
/// `R_ANAPAR_PW15` (reg.h:8861).
pub const R_ANAPAR_PW15: u32 = 0x30c;
/// `R_CFIR_COEF` (reg.h:10243).
pub const R_CFIR_COEF: u32 = 0x810c;
/// `R_CFIR_LUT` (reg.h:10264).
pub const R_CFIR_LUT: u32 = 0x8154;
/// `R_DPD_CH0A` (reg.h:10282).
pub const R_DPD_CH0A: u32 = 0x81bc;
/// `R_DPD_V1` (reg.h:10276).
pub const R_DPD_V1: u32 = 0x81a0;
/// `R_DPK_CFG2` (reg.h:10200).
pub const R_DPK_CFG2: u32 = 0x80bc;
/// `R_DPK_CFG3` (reg.h:10202).
pub const R_DPK_CFG3: u32 = 0x80c0;
/// `R_DPK_GL` (reg.h:10303).
pub const R_DPK_GL: u32 = 0x81f0;
/// `R_DPK_GN` (reg.h:10273).
pub const R_DPK_GN: u32 = 0x819c;
/// `R_DPK_IDL` (reg.h:10189).
pub const R_DPK_IDL: u32 = 0x809c;
/// `R_DPK_WR` (reg.h:10220).
pub const R_DPK_WR: u32 = 0x80f4;
/// `R_IDL_MPA` (reg.h:10209).
pub const R_IDL_MPA: u32 = 0x80dc;
/// `R_IQK_DIF2` (reg.h:10163).
pub const R_IQK_DIF2: u32 = 0x8024;
/// `R_IQK_DIF4` (reg.h:10165).
pub const R_IQK_DIF4: u32 = 0x802c;
/// `R_IQK_RES` (reg.h:10245).
pub const R_IQK_RES: u32 = 0x8124;
/// `R_IQK_RXA` (reg.h:10171).
pub const R_IQK_RXA: u32 = 0x8044;
/// `R_KIP_IQP` (reg.h:10292).
pub const R_KIP_IQP: u32 = 0x81cc;
/// `R_KIP_MOD` (reg.h:10182).
pub const R_KIP_MOD: u32 = 0x8078;
/// `R_KIP_RPT` (reg.h:10295).
pub const R_KIP_RPT: u32 = 0x81d4;
/// `R_KIP_RPT1` (reg.h:10205).
pub const R_KIP_RPT1: u32 = 0x80d4;
/// `R_KIP_SYSCFG` (reg.h:10187).
pub const R_KIP_SYSCFG: u32 = 0x8088;
/// `R_KPATH_CFG` (reg.h:10203).
pub const R_KPATH_CFG: u32 = 0x80d0;
/// `R_LDL_NORM` (reg.h:10192).
pub const R_LDL_NORM: u32 = 0x80a0;
/// `R_LOAD_COEF` (reg.h:10298).
pub const R_LOAD_COEF: u32 = 0x81dc;
/// `R_MDPK_RX_DCK` (reg.h:10180).
pub const R_MDPK_RX_DCK: u32 = 0x8074;
/// `R_MDPK_SYNC` (reg.h:10176).
pub const R_MDPK_SYNC: u32 = 0x8070;
/// `R_NCTL_N1` (reg.h:10155).
pub const R_NCTL_N1: u32 = 0x8010;
/// `R_NCTL_RPT` (reg.h:10153).
pub const R_NCTL_RPT: u32 = 0x8008;
/// `R_P0_AGC_CTL` (reg.h:9664).
pub const R_P0_AGC_CTL: u32 = 0x4730;
/// `R_P0_RFCTM` (reg.h:9919).
pub const R_P0_RFCTM: u32 = 0x5864;
/// `R_P0_RFCTM_RDY` (reg.h:9924).
pub const R_P0_RFCTM_RDY: u32 = 0x0400_0000;
/// `R_P0_TMETER` (reg.h:9901).
pub const R_P0_TMETER: u32 = 0x5810;
/// `R_P0_TSSI_AVG` (reg.h:9916).
pub const R_P0_TSSI_AVG: u32 = 0x5820;
/// `R_P0_TSSI_BASE` (reg.h:9971).
pub const R_P0_TSSI_BASE: u32 = 0x5c00;
/// `R_P0_TSSI_MV_AVG` (reg.h:9961).
pub const R_P0_TSSI_MV_AVG: u32 = 0x58e4;
/// `R_P0_TSSI_SLOPE_CAL` (reg.h:9914).
pub const R_P0_TSSI_SLOPE_CAL: u32 = 0x581c;
/// `R_RPT_COM` (reg.h:10224).
pub const R_RPT_COM: u32 = 0x80fc;
/// `R_RPT_PER` (reg.h:10306).
pub const R_RPT_PER: u32 = 0x81fc;
/// `R_RXIQC` (reg.h:10250).
pub const R_RXIQC: u32 = 0x813c;
/// `R_SRAM_IQRX` (reg.h:10208).
pub const R_SRAM_IQRX: u32 = 0x80d8;
/// `R_SRAM_IQRX2` (reg.h:10215).
pub const R_SRAM_IQRX2: u32 = 0x80e8;
/// `R_TPG_MOD` (reg.h:10174).
pub const R_TPG_MOD: u32 = 0x806c;
/// `R_TPG_SEL` (reg.h:10173).
pub const R_TPG_SEL: u32 = 0x8068;
/// `R_TXIQC` (reg.h:10249).
pub const R_TXIQC: u32 = 0x8138;
/// `R_TXPWRB` (reg.h:9885).
pub const R_TXPWRB: u32 = 0x56cc;
/// `R_TXPWRB_H` (reg.h:9899).
pub const R_TXPWRB_H: u32 = 0x580c;
/// `R_UPD_CLK` (reg.h:9879).
pub const R_UPD_CLK: u32 = 0x5670;
