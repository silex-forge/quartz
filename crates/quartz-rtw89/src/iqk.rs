// SPDX-License-Identifier: BSD-3-Clause
// Portage de rtw8851b_rfk.c (rtw8851b_iqk, _iqk_init, _iqk, _doiqk,
// _iqk_get_ch_info, _rfk_backup_bb_reg, _rfk_backup_rf_reg,
// _rfk_restore_bb_reg, _rfk_restore_rf_reg, _iqk_macbb_setting,
// _iqk_preset, _iqk_start_iqk, _iqk_by_path, _iqk_txk_setting,
// _iqk_2g_lok, _iqk_5g_lok, _txk_2g_group_sel, _txk_5g_group_sel,
// _iqk_rxclk_setting, _iqk_rxk_setting, _adc_fifo_rst, _rxk_2g_group_sel,
// _rxk_5g_group_sel, _iqk_one_shot, _iqk_check_cal, _iqk_sram,
// _iqk_restore, _iqk_afebb_restore, _txck_force, _rxck_force) du pilote
// rtw89 de Linux, sous « GPL-2.0 OR BSD-3-Clause », pris ici sous
// BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Calibration IQ de l'émetteur et du récepteur (IQK), chemin A, canal de
//! 20 MHz : fuite de l'oscillateur local (LOK), déséquilibre IQ de
//! l'émission (TXK) puis de la réception (RXK). Chaque mesure est lancée
//! au moteur de calibration de la puce (« NCTL ») puis attendue.
//!
//! `_iqk_init` ne pose que des drapeaux : IQK à large bande
//! (`is_nbiqk` faux), sans relevé de la SRAM (`iqk_sram_en` faux). Les
//! variantes à bande étroite (`_iqk_2g_nbtxk`, `_iqk_5g_nbrxk`…) ne sont
//! donc jamais appelées et ne sont pas portées.

use crate::channel::{Band, Channel};
use crate::phy::{phy_read32_mask, phy_write32_mask, read_rf, write_rf};
use crate::phy_regs::*;
use crate::rfk::{parse, poll, wait_rx_mode};
use crate::rfk_regs::*;
use crate::rfk_tables::*;
use crate::{Error, Host};

/// `ID_TXK`, `ID_RXAGC`, `ID_RXK`, `ID_NBTXK`, `ID_NBRXK`
/// (`enum rtw8851b_iqk_type`, rtw8851b_rfk.c:61).
#[derive(Clone, Copy)]
enum Kind {
    Txk,
    Rxagc,
    Rxk,
    NbTxk,
    NbRxk,
}

/// `DAC_960M` (`enum dac_ck`).
pub(crate) const DAC_960M: u32 = 7;
/// `ADC_960M` (`enum adc_ck`).
pub(crate) const ADC_960M: u32 = 2;
/// `ADC_1920M` (`enum adc_ck`).
pub(crate) const ADC_1920M: u32 = 3;

/// `rtw8851b_backup_bb_regs` (rtw8851b_rfk.c:131).
const BACKUP_BB_REGS: [u32; 7] = [0xc0d4, 0xc0d8, 0xc0c4, 0xc0ec, 0xc0e8, 0x12a0, 0xc0f0];
/// `rtw8851b_backup_rf_regs` (rtw8851b_rfk.c:133).
const BACKUP_RF_REGS: [u32; 8] = [0xef, 0xde, 0x0, 0x1e, 0x2, 0x85, 0x90, 0x5];

/// `RTW8851B_RXK_GROUP_NR` groupes 2,4 GHz : `g_idxrxgain`,
/// `g_idxattc2`, `g_idxrxagc`.
const G_RXK: [(u32, u32, u32); 4] = [
    (0x10e, 0x0, 0x0),
    (0x116, 0xf, 0x1),
    (0x28e, 0x0, 0x2),
    (0x296, 0xf, 0x3),
];
/// Groupes 5 GHz : `a_idxrxgain`, `a_idxattc2`, `a_idxrxagc`.
const A_RXK: [(u32, u32, u32); 4] = [
    (0x10C, 0xf, 0x4),
    (0x112, 0xf, 0x5),
    (0x28c, 0xf, 0x6),
    (0x292, 0xf, 0x7),
];
/// Groupe TXK 2,4 GHz : `g_power_range`, `g_track_range`, `g_gain_bb`,
/// `g_itqt`.
const G_TXK: (u32, u32, u32, u32) = (0x0, 0x6, 0x10, 0x12);
/// Groupes TXK 5 GHz : `a_power_range`, `a_track_range`, `a_gain_bb`,
/// `a_itqt`, `a_att_smxr`, `a_idx`.
const A_TXK: [(u32, u32, u32, u32, u32, u32); 2] = [
    (0x0, 0x7, 0x08, 0x12, 0x0, 2),
    (0x0, 0x7, 0x0d, 0x12, 0x2, 3),
];
/// `RTW8851B_LOK_GRAM` pas du LOK 2,4 GHz : `g_txbb`, `g_itqt`, `g_wa`.
const G_LOK: [(u32, u32, u32); 10] = [
    (0x02, 0x09, 0x00),
    (0x06, 0x09, 0x04),
    (0x0a, 0x09, 0x08),
    (0x0c, 0x09, 0x0c),
    (0x0e, 0x09, 0x0e),
    (0x10, 0x09, 0x10),
    (0x12, 0x12, 0x12),
    (0x14, 0x12, 0x14),
    (0x16, 0x12, 0x16),
    (0x17, 0x1b, 0x17),
];
/// Pas du LOK 5 GHz : `a_txbb`, `a_itqt`, `a_wa`.
const A_LOK: [(u32, u32, u32); 10] = [
    (0x02, 0x09, 0x80),
    (0x06, 0x09, 0x84),
    (0x0a, 0x09, 0x88),
    (0x0c, 0x12, 0x8c),
    (0x0e, 0x12, 0x8e),
    (0x10, 0x12, 0x90),
    (0x12, 0x1b, 0x92),
    (0x14, 0x1b, 0x94),
    (0x16, 0x1b, 0x96),
    (0x17, 0x1b, 0x97),
];

/// Ce que l'IQK laisse savoir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Outcome {
    /// Une attente du moteur de calibration a échoué (« NCTL1/NCTL2 IQK
    /// timeout »), ou la radio ne quittait pas l'émission.
    pub late: bool,
    /// `iqk_tx_fail[0][RF_PATH_A]` : la correction d'émission à large
    /// bande est refusée, celle à bande étroite est gardée.
    pub tx_fail: bool,
    /// `iqk_rx_fail[0][RF_PATH_A]`.
    pub rx_fail: bool,
}

/// L'état d'une IQK en cours : la bande, et les attentes échues.
struct Iqk<'a, H> {
    host: &'a mut H,
    band: Band,
    late: bool,
}

/// `rtw8851b_iqk` (rtw8851b_rfk.c:3418), PHY 0, sans la coexistence ni
/// l'arrêt de l'émission (voir [`crate::rfk`]).
///
/// # Errors
///
/// Celles de [`write_rf`] et [`read_rf`] (bus SWSI occupé) : la suite est
/// abandonnée.
pub(crate) fn iqk<H: Host>(host: &mut H, channel: &Channel) -> Result<Outcome, Error> {
    let rx_mode = wait_rx_mode(host)?;
    // _iqk_init : drapeaux seuls. _iqk -> _doiqk, chemin A.
    let mut k = Iqk {
        host,
        band: channel.band(),
        late: !rx_mode,
    };
    // _iqk_get_ch_info : bande, largeur 20 MHz, canal.
    let mut bb = [0u32; BACKUP_BB_REGS.len()];
    for (value, addr) in bb.iter_mut().zip(BACKUP_BB_REGS) {
        *value = phy_read32_mask(k.host, addr, MASKDWORD);
    }
    let mut rf = [0u32; BACKUP_RF_REGS.len()];
    for (value, addr) in rf.iter_mut().zip(BACKUP_RF_REGS) {
        *value = read_rf(k.host, addr, RFREG_MASK)?;
    }
    k.macbb_setting()?;
    k.preset()?;
    let (tx_fail, rx_fail) = k.by_path()?;
    k.restore()?;
    parse(k.host, &IQK_AFEBB_RESTORE_DEFS)?;
    for (value, addr) in bb.into_iter().zip(BACKUP_BB_REGS) {
        phy_write32_mask(k.host, addr, MASKDWORD, value);
    }
    for (value, addr) in rf.into_iter().zip(BACKUP_RF_REGS) {
        write_rf(k.host, addr, RFREG_MASK, value)?;
    }
    Ok(Outcome {
        late: k.late,
        tx_fail,
        rx_fail,
    })
}

/// `_txck_force` (rtw8851b_rfk.c:176), chemin A, forcé.
pub(crate) fn txck_force<H: Host>(host: &mut H, ck: u32) {
    phy_write32_mask(host, R_P0_RXCK, B_P0_TXCK_ON, 0x0);
    phy_write32_mask(host, R_P0_RXCK, B_P0_TXCK_VAL, ck);
    phy_write32_mask(host, R_P0_RXCK, B_P0_TXCK_ON, 0x1);
}

/// `_rxck_force` (rtw8851b_rfk.c:188), chemin A, forcé.
pub(crate) fn rxck_force<H: Host>(host: &mut H, ck: u32) {
    // ck960_8851b, ck1920_8851b
    let data: [u32; 7] = if ck == ADC_960M {
        [0x8, 0x2, 0x2, 0x4, 0xf, 0xa, 0x92]
    } else {
        [0x9, 0x0, 0x0, 0x3, 0xf, 0xa, 0x49]
    };
    phy_write32_mask(host, R_P0_RXCK, B_P0_RXCK_ON, 0x0);
    phy_write32_mask(host, R_P0_RXCK, B_P0_RXCK_VAL, ck);
    phy_write32_mask(host, R_P0_RXCK, B_P0_RXCK_ON, 0x1);
    let [d0, d1, d2, d3, d4, d5, d6] = data;
    phy_write32_mask(host, R_P0_CFCH_BW0, B_P0_CFCH_CTL, d0);
    phy_write32_mask(host, R_P0_CFCH_BW0, B_P0_CFCH_EN, d1);
    phy_write32_mask(host, R_P0_CFCH_BW0, B_P0_CFCH_BW0, d2);
    phy_write32_mask(host, R_P0_CFCH_BW1, B_P0_CFCH_BW1, d3);
    phy_write32_mask(host, R_DRCK, B_DRCK_MUL, d4);
    phy_write32_mask(host, R_ADCMOD, B_ADCMOD_LP, d5);
    phy_write32_mask(host, R_P0_RXCK, B_P0_RXCK_ADJ, d6);
}

impl<H: Host> Iqk<'_, H> {
    fn bb(&mut self, addr: u32, mask: u32, data: u32) {
        phy_write32_mask(self.host, addr, mask, data);
    }

    fn rf(&mut self, addr: u32, mask: u32, data: u32) -> Result<(), Error> {
        write_rf(self.host, addr, mask, data)
    }

    /// `_iqk_macbb_setting` (rtw8851b_rfk.c:1681).
    fn macbb_setting(&mut self) -> Result<(), Error> {
        parse(self.host, &IQK_MACBB_DEFS)?;
        txck_force(self.host, DAC_960M);
        self.bb(R_UPD_CLK, B_DPD_GDIS, 0x1);
        rxck_force(self.host, ADC_1920M);
        parse(self.host, &IQK_MACBB_BH_DEFS)
    }

    /// `_iqk_preset` (rtw8851b_rfk.c:1672).
    fn preset(&mut self) -> Result<(), Error> {
        self.rf(RR_RSV1, RR_RSV1_RST, 0x0)?;
        self.bb(R_NCTL_RPT, MASKDWORD, 0x0000_0080);
        self.bb(R_KIP_SYSCFG, MASKDWORD, 0x81ff_010a);
        Ok(())
    }

    /// `_iqk_by_path` (rtw8851b_rfk.c:1500), large bande, un essai de LOK
    /// (`IQK_LOK_RETRY`) : (échec TXK, échec RXK).
    fn by_path(&mut self) -> Result<(bool, bool), Error> {
        // _iqk_txk_setting
        match self.band {
            Band::Band2G => parse(self.host, &IQK_TXK_2GHZ_DEFS)?,
            Band::Band5G => parse(self.host, &IQK_TXK_5GHZ_DEFS)?,
        }
        // Le résultat du LOK ne décide que d'un nouvel essai, et il n'y en
        // a qu'un.
        let (lok, txk): (&[(u32, u32, u32)], _) = match self.band {
            Band::Band2G => (&G_LOK, 0x6),
            Band::Band5G => (&A_LOK, 0x7),
        };
        self.lok(lok, txk)?;
        let tx_fail = match self.band {
            Band::Band2G => self.txk_2g_group_sel()?,
            Band::Band5G => self.txk_5g_group_sel()?,
        };
        self.rxclk_setting()?;
        // _iqk_rxk_setting
        self.rf(RR_MOD, RR_MOD_MASK, 0xc)?;
        self.rf(RR_RXKPLL, RR_RXKPLL_POW, 0x0)?;
        self.rf(RR_RXKPLL, RR_RXKPLL_POW, 0x1)?;
        // _adc_fifo_rst
        self.bb(R_ADC_FIFO, B_ADC_FIFO_RXK, 0x0101);
        self.host.pause(10);
        self.bb(R_ADC_FIFO, B_ADC_FIFO_RXK, 0x1111);
        let rx_fail = match self.band {
            Band::Band2G => self.rxk_2g_group_sel()?,
            Band::Band5G => self.rxk_5g_group_sel()?,
        };
        Ok((tx_fail, rx_fail))
    }

    /// `_iqk_check_cal` (rtw8851b_rfk.c:702) : vrai si le moteur n'a pas
    /// fini à temps (`notready`).
    fn check_cal(&mut self) -> Result<bool, Error> {
        let done = poll(self.host, 10, 8200, |host| {
            Ok(phy_read32_mask(host, 0xbff8, MASKBYTE0) == 0x55)
        })?;
        self.host.pause(10);
        let ready = poll(self.host, 10, 200, |host| {
            Ok(phy_read32_mask(host, R_RPT_COM, B_RPT_COM_RDY) == 0x8000)
        })?;
        self.host.pause(10);
        self.bb(R_NCTL_N1, MASKBYTE0, 0x0);
        let notready = !done || !ready;
        self.late |= notready;
        Ok(notready)
    }

    /// `_iqk_one_shot` (rtw8851b_rfk.c:738), chemin A, 20 MHz.
    fn one_shot(&mut self, kind: Kind) -> Result<bool, Error> {
        // 1 << (4 + path), iqk_bw = RTW89_CHANNEL_WIDTH_20 (0).
        let cmd: u32 = match kind {
            Kind::Txk => {
                self.bb(R_UPD_CLK, B_IQK_RFC_ON, 0x0);
                0x008 | 0x10 | (0x8 << 8)
            }
            Kind::Rxagc => {
                self.bb(R_UPD_CLK, B_IQK_RFC_ON, 0x1);
                0x708 | 0x10
            }
            Kind::Rxk => {
                self.bb(R_UPD_CLK, B_IQK_RFC_ON, 0x1);
                0x008 | 0x10 | (0xc << 8)
            }
            Kind::NbTxk => {
                self.bb(R_UPD_CLK, B_IQK_RFC_ON, 0x0);
                self.bb(R_IQK_DIF4, B_IQK_DIF4_TXT, 0x11);
                0x408 | 0x10
            }
            Kind::NbRxk => {
                self.bb(R_UPD_CLK, B_IQK_RFC_ON, 0x1);
                self.bb(R_IQK_DIF4, B_IQK_DIF4_RXT, 0x011);
                0x608 | 0x10
            }
        };
        self.bb(R_NCTL_CFG, MASKDWORD, cmd | 0x1);
        let notready = self.check_cal()?;
        // iqk_sram_en faux : pas de relevé.
        self.bb(R_UPD_CLK, B_IQK_RFC_ON, 0x0);
        Ok(notready)
    }

    /// `_iqk_sram` (rtw8851b_rfk.c:665) : les lectures, qui ne servent
    /// qu'au journal, ne sont pas faites.
    fn sram(&mut self) {
        self.bb(R_KIP_RPT1, MASKDWORD, 0x0002_0000);
        self.bb(R_MDPK_RX_DCK, MASKDWORD, 0x8000_0000);
        self.bb(R_SRAM_IQRX2, MASKDWORD, 0x0000_0080);
        self.bb(R_SRAM_IQRX, MASKDWORD, 0x0001_0000);
        self.bb(R_IQK_DIF4, B_IQK_DIF4_TXT, 0x009);
        for _ in 0..2 {
            for i in 0..=0x9f_u32 {
                self.bb(R_SRAM_IQRX, MASKDWORD, 0x0001_0000 | i);
            }
        }
        self.bb(R_SRAM_IQRX2, MASKDWORD, 0x0000_0000);
        self.bb(R_SRAM_IQRX, MASKDWORD, 0x0000_0000);
    }

    /// `kfail` des groupes : le rapport du moteur, lu si la dernière
    /// mesure a fini.
    fn kfail(&mut self, notready: bool) -> bool {
        !notready && phy_read32_mask(self.host, R_NCTL_RPT, B_NCTL_RPT_FLG) != 0
    }

    /// `_iqk_2g_lok` (rtw8851b_rfk.c:1373) et `_iqk_5g_lok` (1426) :
    /// `gr1` vaut 6 en 2,4 GHz, 7 en 5 GHz ; la 5 GHz réécrit
    /// `B_IQK_DIF4_TXT` avant la mesure fine.
    fn lok(&mut self, steps: &[(u32, u32, u32)], gr1: u32) -> Result<bool, Error> {
        let mut fail = false;
        self.rf(RR_LUTDBG, RR_LUTDBG_LOK, 0x0)?;
        self.rf(RR_TXIG, RR_TXIG_GR0, 0x0)?;
        self.rf(RR_TXIG, RR_TXIG_GR1, gr1)?;
        for &(txbb, itqt, wa) in steps {
            self.rf(RR_TXIG, RR_TXIG_TG, txbb)?;
            self.rf(RR_LUTWA, RR_LUTWA_M1, wa)?;
            self.bb(R_UPD_CLK, B_IQK_RFC_ON, 0x1);
            self.bb(R_KIP_IQP, B_KIP_IQP_IQSW, itqt);
            self.bb(R_IQK_DIF4, B_IQK_DIF4_TXT, 0x021);
            self.bb(R_NCTL_CFG, MASKDWORD, 0x0000_0109 | 0x10);
            fail |= self.check_cal()?;

            self.bb(R_NCTL_N1, B_NCTL_N1_CIP, 0x00);
            self.bb(R_KIP_IQP, B_KIP_IQP_IQSW, itqt);
            if self.band == Band::Band5G {
                self.bb(R_IQK_DIF4, B_IQK_DIF4_TXT, 0x021);
            }
            self.bb(R_NCTL_CFG, MASKDWORD, 0x0000_0309 | 0x10);
            fail |= self.check_cal()?;

            self.bb(R_NCTL_N1, B_NCTL_N1_CIP, 0x00);
            self.bb(R_UPD_CLK, B_IQK_RFC_ON, 0x0);
            // Lectures RF du journal (RR_DTXLOK, RR_RSV2, RR_TXMO) non
            // faites.
        }
        Ok(fail)
    }

    /// Fin commune des groupes TXK : correction à bande étroite gardée
    /// si la large bande a échoué.
    fn txk_result(&mut self, notready: bool, nb_txcfir: u32) -> bool {
        let kfail = self.kfail(notready);
        let value = if kfail { nb_txcfir | 0x2 } else { 0x4000_0000 };
        self.bb(R_TXIQC, MASKDWORD, value);
        kfail
    }

    /// `_txk_2g_group_sel` (rtw8851b_rfk.c:1232), un groupe.
    fn txk_2g_group_sel(&mut self) -> Result<bool, Error> {
        let (power_range, track_range, gain_bb, itqt) = G_TXK;
        self.bb(R_CFIR_COEF, MASKDWORD, 0x0);
        self.rf(RR_TXIG, RR_TXIG_GR0, power_range)?;
        self.rf(RR_TXIG, RR_TXIG_GR1, track_range)?;
        self.rf(RR_TXIG, RR_TXIG_TG, gain_bb)?;
        self.bb(R_KIP_IQP, MASKDWORD, itqt);
        self.bb(R_CFIR_LUT, B_CFIR_LUT_SEL, 0x1);
        self.bb(R_CFIR_LUT, B_CFIR_LUT_G3, 0x1);
        self.bb(R_CFIR_LUT, B_CFIR_LUT_G2, 0x0);
        self.bb(R_CFIR_LUT, B_CFIR_LUT_GP, 0x0);
        self.bb(R_NCTL_N1, B_NCTL_N1_CIP, 0x00);
        self.one_shot(Kind::NbTxk)?;
        let nb_txcfir = phy_read32_mask(self.host, R_TXIQC, MASKDWORD) | 0x2;
        self.bb(R_KIP_IQP, MASKDWORD, itqt);
        let notready = self.one_shot(Kind::Txk)?;
        Ok(self.txk_result(notready, nb_txcfir))
    }

    /// `_txk_5g_group_sel` (rtw8851b_rfk.c:1177), deux groupes.
    fn txk_5g_group_sel(&mut self) -> Result<bool, Error> {
        self.bb(R_CFIR_COEF, MASKDWORD, 0x3333_2222);
        let mut notready = false;
        let mut nb_txcfir = 0;
        for (power_range, track_range, gain_bb, itqt, att_smxr, idx) in A_TXK {
            self.rf(RR_TXIG, RR_TXIG_GR0, power_range)?;
            self.rf(RR_TXIG, RR_TXIG_GR1, track_range)?;
            self.rf(RR_TXIG, RR_TXIG_TG, gain_bb)?;
            self.rf(RR_BIASA, RR_BIASA_A, att_smxr)?;
            self.bb(R_CFIR_LUT, B_CFIR_LUT_SEL, 0x1);
            self.bb(R_CFIR_LUT, B_CFIR_LUT_G3, 0x1);
            self.bb(R_CFIR_LUT, B_CFIR_LUT_G2, 0x0);
            self.bb(R_CFIR_LUT, B_CFIR_LUT_GP, idx);
            self.bb(R_NCTL_N1, B_NCTL_N1_CIP, 0x00);
            self.bb(R_IQK_DIF4, B_IQK_DIF4_TXT, 0x11);
            self.bb(R_KIP_IQP, MASKDWORD, itqt);
            self.one_shot(Kind::NbTxk)?;
            nb_txcfir = phy_read32_mask(self.host, R_TXIQC, MASKDWORD) | 0x2;
            self.bb(R_KIP_IQP, MASKDWORD, itqt);
            notready = self.one_shot(Kind::Txk)?;
        }
        Ok(self.txk_result(notready, nb_txcfir))
    }

    /// `_iqk_rxclk_setting` (rtw8851b_rfk.c:1132), 20 MHz ; lectures du
    /// journal non faites.
    fn rxclk_setting(&mut self) -> Result<(), Error> {
        self.rf(RR_RXBB2, RR_RXBB2_CKT, 0x1)?;
        self.bb(R_ADC_FIFO, B_ADC_FIFO_RXK, 0x0101);
        self.bb(R_UPD_CLK, B_DPD_GDIS, 0x1);
        rxck_force(self.host, ADC_960M);
        parse(self.host, &IQK_RXCLK_OTHERS_DEFS)
    }

    /// Une mesure RXK d'un groupe (le cœur commun de `_rxk_2g_group_sel`
    /// et `_rxk_5g_group_sel`) : rend `notready` de la RXK et
    /// `nb_rxcfir`.
    fn rxk_group(&mut self, gp: u32, rxagc: u32, settle: u32) -> Result<(bool, u32), Error> {
        self.bb(R_CFIR_LUT, B_CFIR_LUT_SEL, 0x1);
        self.bb(R_CFIR_LUT, B_CFIR_LUT_G3, 0x0);
        self.bb(R_CFIR_LUT, B_CFIR_LUT_GP_V1, gp);
        self.rf(RR_RXKPLL, RFREG_MASK, 0x80013)?;
        self.host.pause(settle);
        let rf_0 = read_rf(self.host, RR_MOD, RFREG_MASK)?;
        self.bb(R_IQK_DIF2, B_IQK_DIF2_RXPI, rf_0);
        self.bb(R_IQK_RXA, B_IQK_RXAGC, rxagc);
        self.bb(R_IQK_DIF4, B_IQK_DIF4_RXT, 0x11);
        self.one_shot(Kind::Rxagc)?;
        self.rf(RR_RXKPLL, RR_RXKPLL_OFF, 0x13)?;
        self.bb(R_IQK_DIF4, B_IQK_DIF4_RXT, 0x011);
        self.one_shot(Kind::NbRxk)?;
        let nb_rxcfir = phy_read32_mask(self.host, R_RXIQC, MASKDWORD) | 0x2;
        let notready = self.one_shot(Kind::Rxk)?;
        Ok((notready, nb_rxcfir))
    }

    /// `_rxk_2g_group_sel` (rtw8851b_rfk.c:824).
    fn rxk_2g_group_sel(&mut self) -> Result<bool, Error> {
        let mut notready = false;
        let mut nb_rxcfir = 0;
        for (gp, (rxgain, attc2, rxagc)) in (0u32..).zip(G_RXK) {
            self.rf(RR_MOD, RR_MOD_RGM, rxgain)?;
            self.rf(RR_RXBB, RR_RXBB_C2, attc2)?;
            (notready, nb_rxcfir) = self.rxk_group(gp, rxagc, 10)?;
        }
        Ok(self.rxk_result(notready, nb_rxcfir, false))
    }

    /// Fin commune des groupes RXK.
    fn rxk_result(&mut self, notready: bool, nb_rxcfir: u32, band_5g: bool) -> bool {
        let kfail = self.kfail(notready);
        if kfail {
            self.sram();
            if band_5g {
                self.bb(R_IQK_RES, B_IQK_RES_RXCFIR, 0x0);
            }
            self.bb(R_RXIQC, MASKDWORD, nb_rxcfir | 0x2);
        } else {
            self.bb(R_RXIQC, MASKDWORD, 0x4000_0000);
        }
        kfail
    }

    /// Table de correspondance de l'atténuateur 5 GHz, écrite avant et
    /// après la RXK (`_rxk_5g_group_sel`) ; `lut4` vaut 0x17 avant, 0x37
    /// après.
    fn rxk_5g_lut(&mut self, lut4: u32) -> Result<(), Error> {
        self.rf(RR_LUTWE, RFREG_MASK, 0x1000)?;
        self.rf(RR_LUTWA, RFREG_MASK, 0x4)?;
        self.rf(RR_LUTWD0, RFREG_MASK, lut4)?;
        self.rf(RR_LUTWA, RFREG_MASK, 0x5)?;
        self.rf(RR_LUTWD0, RFREG_MASK, 0x27)?;
        self.rf(RR_LUTWE, RFREG_MASK, 0x0)
    }

    /// `_rxk_5g_group_sel` (rtw8851b_rfk.c:893).
    fn rxk_5g_group_sel(&mut self) -> Result<bool, Error> {
        self.rxk_5g_lut(0x17)?;
        let val = read_rf(self.host, RR_RXA2, 0x20)?;
        self.rf(RR_MOD, RR_MOD_MASK, 0xc)?;
        let mut notready = false;
        let mut nb_rxcfir = 0;
        for (gp, (rxgain, attc2, rxagc)) in (0u32..).zip(A_RXK) {
            self.rf(RR_MOD, RR_MOD_RGM, rxgain)?;
            self.rf(RR_RXA2, RR_RXA2_ATT, attc2)?;
            self.rf(RR_RXA2, 0x20, 0x1)?;
            (notready, nb_rxcfir) = self.rxk_group(gp, rxagc, 100)?;
        }
        let kfail = self.rxk_result(notready, nb_rxcfir, true);
        self.rf(RR_RXA2, 0x20, val)?;
        self.rxk_5g_lut(0x37)?;
        Ok(kfail)
    }

    /// `_iqk_restore` (rtw8851b_rfk.c:1647).
    fn restore(&mut self) -> Result<(), Error> {
        self.bb(R_NCTL_CFG, MASKDWORD, 0x0000_1219);
        self.host.pause(10);
        // « [IQK] restore fail=%d » : journal seul, l'attente compte.
        self.check_cal()?;
        self.rf(RR_LUTWE, RR_LUTWE_LOK, 0x0)?;
        self.rf(RR_LUTDBG, RR_LUTDBG_TIA, 0x0)?;
        self.bb(R_NCTL_N1, B_NCTL_N1_CIP, 0x00);
        self.bb(R_NCTL_RPT, MASKDWORD, 0x0000_0000);
        self.bb(R_KIP_SYSCFG, MASKDWORD, 0x8000_0000);
        Ok(())
    }
}
