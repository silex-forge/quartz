// SPDX-License-Identifier: BSD-3-Clause
// Portage de rtw8851b_rfk.c (rtw8851b_dpk, _dpk, _dpk_cal_select,
// _dpk_bkup_kip, _dpk_bkup_rf, _dpk_reload_kip, _dpk_reload_rf,
// _dpk_information, _dpk_init, _dpk_tssi_pause, _dpk_tssi_slope_k_onoff,
// _dpk_rxagc_onoff, _rfk_drf_direct_cntrl, _rfk_rf_direct_cntrl,
// _dpk_bb_afe_setting, _dpk_bb_afe_restore, _dpk_main, _dpk_rf_setting,
// _dpk_kip_pwr_clk_onoff, _dpk_kip_preset, _dpk_kip_control_rfc,
// _dpk_txpwr_bb_force, _dpk_kip_set_txagc, _dpk_kset_query, _dpk_tpg_sel,
// _dpk_agc, _dpk_kip_set_rxagc, _dpk_sync_check, _dpk_dgain_read,
// _dpk_bypass_rxiqc, _dpk_lbk_rxiqk, _dpk_gainloss, _dpk_gainloss_read,
// _dpk_pas_read, _dpk_idl_mpa, _dpk_set_mdpd_para, _dpk_para_query,
// _dpk_on, _dpk_order_convert, _dpk_gain_normalize, _dpk_onoff,
// _dpk_kip_restore, _dpk_one_shot) du pilote rtw89 de Linux, sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Prédistorsion numérique (DPK), chemin A, canal de 20 MHz : la puce
//! mesure la compression de son amplificateur sur une boucle interne,
//! puis corrige le signal avant l'amplificateur. Un échec laisse la
//! prédistorsion coupée sur ce canal, comme dans Linux.

use crate::channel::{Band, Channel};
use crate::iqk::{ADC_1920M, DAC_960M, rxck_force, txck_force};
use crate::phy::{phy_read32_mask, phy_write32_mask, read_rf, write_rf};
use crate::phy_regs::*;
use crate::rfk::{poll, set_rx_dck, wait_rx_mode};
use crate::rfk_regs::*;
use crate::{Error, Host};

/// `RF_RX`, `RF_DPK` (`enum rf_mode`, rtw8851b_rfk.c:76).
const RF_RX: u32 = 0x3;
const RF_DPK: u32 = 0x5;
/// `dpk_kip_reg` (rtw8851b_rfk.c:139), chemin A.
const DPK_KIP_REG: [u32; 8] = [
    0x813c, 0x8124, 0xc0ec, 0xc0e8, 0xc0c4, 0xc0d4, 0xc0d8, 0x12a0,
];
/// `dpk_rf_reg` (rtw8851b_rfk.c:141).
const DPK_RF_REG: [u32; 4] = [0xde, 0x8f, 0x5, 0x10005];
/// `reg[0]` de `_dpk_para_query` et `_dpk_gain_normalize` : `kidx` vaut
/// toujours 0 (`cur_idx` remis à zéro par `_dpk_cal_select`).
const KSET_REG: [u32; 4] = [0x8190, 0x8194, 0x8198, 0x81a4];
/// `DPK_KSET_NUM` (rtw8851b_rfk.c:19).
const DPK_KSET_NUM: u8 = 4;
/// Puissance de départ (`init_xdbm`, `_dpk_main`).
const INIT_XDBM: u8 = 17;

/// `enum dpk_id` (rtw8851b_rfk.c:29), mesures lancées par `_dpk_one_shot`.
#[derive(Clone, Copy)]
#[repr(u32)]
enum Id {
    LbkRxiqk = 0x06,
    KipPreset = 0x28,
    Txagc = 0x29,
    Rxagc = 0x2a,
    Sync = 0x2b,
    GainLoss = 0x2c,
    MdpkIdl = 0x2d,
    KipRestore = 0x31,
}

/// `enum dpk_agc_step` (rtw8851b_rfk.c:52).
#[derive(Clone, Copy)]
enum Step {
    SyncDgain,
    GainLossIdx,
    GlGtCriterion,
    GlLtCriterion,
    SetTxGain,
}

/// Ce que la DPK laisse savoir (`struct rtw89_dpk_bkup_para`, kidx 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Outcome {
    /// Une attente du moteur de calibration a échoué (« one-shot 1/2
    /// timeout »), ou celle du DCK RX, ou la radio ne quittait pas
    /// l'émission.
    pub late: bool,
    /// `_dpk_main` a échoué : la prédistorsion reste coupée.
    pub fail: bool,
    /// `path_ok` : jeux de coefficients valides.
    pub path_ok: u8,
    /// `txagc_dpk`, `ther_dpk` et `gs` : relevés pour le suivi
    /// thermique (`_dpk_track`, non porté).
    pub txagc: u8,
    /// Voir `txagc`.
    pub ther: u8,
    /// Voir `txagc`.
    pub gs: u8,
}

/// Une DPK en cours.
struct Dpk<'a, H> {
    host: &'a mut H,
    band: Band,
    out: Outcome,
    /// `dpk->cur_k_set`, tel que lu moins un (`u8` de C).
    cur_k_set: u8,
}

/// `sign_extend32(value, 11)` puis `abs`.
fn abs12(value: u32) -> u32 {
    let signed = i32::from_ne_bytes(value.wrapping_shl(20).to_ne_bytes()).wrapping_shr(20);
    signed.unsigned_abs()
}

/// `rtw8851b_dpk` (rtw8851b_rfk.c:3451), PHY 0, sans la coexistence ni
/// l'arrêt de l'émission (voir [`crate::rfk`]). `tssi_mode` :
/// `rtwdev->is_tssi_mode[RF_PATH_A]`.
///
/// # Errors
///
/// Celles de [`write_rf`] et [`read_rf`] (bus SWSI occupé) : la suite est
/// abandonnée.
pub(crate) fn dpk<H: Host>(
    host: &mut H,
    channel: &Channel,
    tssi_mode: bool,
) -> Result<Outcome, Error> {
    let rx_mode = wait_rx_mode(host)?;
    // is_dpk_enable = true, is_dpk_reload_en = false ; _dpk ->
    // _dpk_cal_select, chemin A seul (_kpath = RF_A).
    let mut k = Dpk {
        host,
        band: channel.band(),
        out: Outcome {
            late: !rx_mode,
            ..Outcome::default()
        },
        cur_k_set: 0,
    };
    let mut kip = [0u32; DPK_KIP_REG.len()];
    for (value, addr) in kip.iter_mut().zip(DPK_KIP_REG) {
        *value = phy_read32_mask(k.host, addr, MASKDWORD);
    }
    let mut rf = [0u32; DPK_RF_REG.len()];
    for (value, addr) in rf.iter_mut().zip(DPK_RF_REG) {
        *value = read_rf(k.host, addr, RFREG_MASK)?;
    }
    // _dpk_information : bande, canal, 20 MHz ; _dpk_init : path_ok = 0.
    if tssi_mode {
        k.bb(R_P0_TSSI_TRK, B_P0_TSSI_TRK_EN, 0x1); // _dpk_tssi_pause
    }

    k.bb(R_P0_TSSI_SLOPE_CAL, B_P0_TSSI_SLOPE_CAL_EN, 0x0);
    k.bb(R_P0_AGC_CTL, B_P0_AGC_EN, 0x0); // _dpk_rxagc_onoff
    write_rf(k.host, RR_BBDC, RR_BBDC_SEL, 0x0)?; // _rfk_drf_direct_cntrl
    k.bb_afe_setting();
    let fail = k.main()?;
    k.out.fail = fail;
    // _dpk_onoff : is_dpk_enable × !off × path_ok.
    let val = if fail { 0 } else { k.out.path_ok };
    k.bb(R_DPD_CH0A, 0xf000_0000, u32::from(val));

    // _dpk_kip_restore
    k.one_shot(Id::KipRestore);
    k.control_rfc(false);
    k.txpwr_bb_force(false);
    for (value, addr) in kip.into_iter().zip(DPK_KIP_REG) {
        phy_write32_mask(k.host, addr, MASKDWORD, value);
    }
    for (value, addr) in rf.into_iter().zip(DPK_RF_REG) {
        write_rf(k.host, addr, RFREG_MASK, value)?;
    }
    k.bb_afe_restore();
    k.bb(R_P0_AGC_CTL, B_P0_AGC_EN, 0x1);
    k.bb(R_P0_TSSI_SLOPE_CAL, B_P0_TSSI_SLOPE_CAL_EN, 0x1);
    if tssi_mode {
        k.bb(R_P0_TSSI_TRK, B_P0_TSSI_TRK_EN, 0x0);
    }
    // _dpk_kip_pwr_clk_onoff(false)
    k.bb(R_NCTL_RPT, MASKDWORD, 0x0000_0000);
    k.bb(R_KIP_SYSCFG, MASKDWORD, 0x8000_0000);
    k.bb(R_DPK_WR, 1 << 18, 0x1);
    Ok(k.out)
}

impl<H: Host> Dpk<'_, H> {
    fn bb(&mut self, addr: u32, mask: u32, data: u32) {
        phy_write32_mask(self.host, addr, mask, data);
    }

    fn read(&mut self, addr: u32, mask: u32) -> u32 {
        phy_read32_mask(self.host, addr, mask)
    }

    /// `_dpk_one_shot` (rtw8851b_rfk.c:1823), chemin A.
    fn one_shot(&mut self, id: Id) {
        let cmd = (id as u32) << 8 | 0x19;
        self.bb(R_NCTL_CFG, MASKDWORD, cmd);
        // « [DPK] one-shot 1 timeout »
        let done = poll(self.host, 10, 20_000, |host| {
            Ok(phy_read32_mask(host, 0xbff8, MASKBYTE0) == 0x55)
        });
        self.host.pause(1);
        // « [DPK] one-shot 2 timeout »
        let ready = poll(self.host, 1, 2000, |host| {
            Ok(phy_read32_mask(host, R_RPT_COM, MASKLWORD) == 0x8000)
        });
        self.bb(R_NCTL_N1, MASKBYTE0, 0x0);
        // Les lectures BB ne rendent pas d'erreur.
        self.out.late |= !done.unwrap_or(false) || !ready.unwrap_or(false);
    }

    /// `_dpk_kip_control_rfc` (rtw8851b_rfk.c:2034).
    fn control_rfc(&mut self, by_kip: bool) {
        self.bb(R_UPD_CLK, B_IQK_RFC_ON, u32::from(by_kip));
    }

    /// `_dpk_txpwr_bb_force` (rtw8851b_rfk.c:2012).
    fn txpwr_bb_force(&mut self, force: bool) {
        self.bb(R_TXPWRB, B_TXPWRB_ON, u32::from(force));
        self.bb(R_TXPWRB_H, B_TXPWRB_RDY, u32::from(force));
    }

    /// `_dpk_bb_afe_setting` (rtw8851b_rfk.c:1926), chemin A.
    fn bb_afe_setting(&mut self) {
        self.bb(R_ADC_FIFO, 1 << 16, 0x1);
        self.bb(R_ADC_FIFO, 1 << 20, 0x0);
        self.bb(R_ADC_FIFO, 1 << 24, 0x1);
        self.bb(R_ADC_FIFO, 1 << 28, 0x0);
        self.bb(R_UPD_CLK, MASKDWORD, 0xd801_dffd);
        txck_force(self.host, DAC_960M);
        rxck_force(self.host, ADC_1920M);
        self.bb(R_DCIM, B_DCIM_FR, 0x0);
        self.bb(R_ADCMOD, B_ADCMOD_AUTO_RST, 0x1);
        self.bb(R_P0_NRBW, B_P0_NRBW_DBG, 0x1);
        self.host.pause(1);
        self.bb(R_ANAPAR_PW15, B_ANAPAR_PW15, 0x1f);
        self.host.pause(10);
        self.bb(R_ANAPAR_PW15, B_ANAPAR_PW15, 0x13);
        self.host.pause(2);
        self.bb(R_ANAPAR, B_ANAPAR_15, 0x0001);
        self.host.pause(2);
        self.bb(R_ANAPAR, B_ANAPAR_15, 0x0041);
        self.host.pause(10);
        self.bb(R_ADC_FIFO, 1 << 20, 0x1);
        self.bb(R_ADC_FIFO, 1 << 28, 0x1);
    }

    /// `_dpk_bb_afe_restore` (rtw8851b_rfk.c:1956), chemin A.
    fn bb_afe_restore(&mut self) {
        self.bb(R_P0_NRBW, B_P0_NRBW_DBG, 0x0);
        self.bb(R_ADC_FIFO, 1 << 16, 0x1);
        self.bb(R_ADC_FIFO, 1 << 20, 0x0);
        self.bb(R_ADC_FIFO, 1 << 24, 0x1);
        self.bb(R_ADC_FIFO, 1 << 28, 0x0);
        self.bb(R_UPD_CLK, MASKDWORD, 0x0000_0000);
        self.bb(R_P0_RXCK, B_P0_TXCK_ALL, 0x00);
        self.bb(R_ADC_FIFO, 1 << 16, 0x0);
        self.bb(R_ADC_FIFO, 1 << 24, 0x0);
    }

    /// `_dpk_main` (rtw8851b_rfk.c:2571) : vrai si la DPK a échoué.
    fn main(&mut self) -> Result<bool, Error> {
        self.control_rfc(false);
        write_rf(self.host, RR_RSV1, RR_RSV1_RST, 0x0)?; // _rfk_rf_direct_cntrl
        write_rf(self.host, RR_BBDC, RFREG_MASK, 0x03ffd)?;
        self.rf_setting()?;
        let dck = set_rx_dck(self.host, RF_DPK)?;
        self.out.late |= !dck;

        // _dpk_kip_pwr_clk_onoff(true)
        self.bb(R_NCTL_RPT, MASKDWORD, 0x0000_0080);
        self.bb(R_KIP_SYSCFG, MASKDWORD, 0x807f_030a);
        // _dpk_kip_preset
        let rf_mod = read_rf(self.host, RR_MOD, RFREG_MASK)?;
        self.bb(R_KIP_MOD, B_KIP_MOD, rf_mod);
        self.bb(R_DPD_CH0A, B_DPD_SEL, 0x01);
        self.control_rfc(true);
        self.one_shot(Id::KipPreset);

        self.txpwr_bb_force(true);
        self.set_txagc(Some(INIT_XDBM));
        // _dpk_tpg_sel, 20 MHz
        self.bb(R_TPG_MOD, B_TPG_MOD_F, 0x1);
        self.bb(R_TPG_SEL, MASKDWORD, 0xf9f0_07d0);
        let fail = self.agc(INIT_XDBM)?;
        if !fail {
            self.idl_mpa();
            self.para_query();
            self.on();
        }
        // _error:
        self.control_rfc(false);
        write_rf(self.host, RR_MOD, RR_MOD_MASK, RF_RX)?;
        Ok(fail)
    }

    /// `_dpk_rf_setting` (rtw8851b_rfk.c:2222), 20 MHz, sans DBCC.
    fn rf_setting(&mut self) -> Result<(), Error> {
        let host = &mut *self.host;
        match self.band {
            Band::Band2G => {
                write_rf(host, RR_MOD, RFREG_MASK, 0x50521)?;
                write_rf(host, RR_MOD_V1, RR_MOD_MASK, RF_DPK)?;
                write_rf(host, RR_RXBB, RR_RXBB_ATTC, 0x0)?;
                write_rf(host, RR_RXBB, RR_RXBB_ATTR, 0x7)?;
            }
            Band::Band5G => {
                // 0x50521 | BIT(dbcc_en), dbcc_en = 0.
                write_rf(host, RR_MOD, RFREG_MASK, 0x50521 | 0x1)?;
                write_rf(host, RR_MOD_V1, RR_MOD_MASK, RF_DPK)?;
                write_rf(host, RR_RXA2, RR_RAA2_SATT, 0x3)?;
            }
        }
        write_rf(host, RR_RCKD, RR_RCKD_BW, 0x1)?;
        // bw + 1, bw = RTW89_CHANNEL_WIDTH_20 (0).
        write_rf(host, RR_BTC, RR_BTC_TXBB, 0x1)?;
        write_rf(host, RR_BTC, RR_BTC_RXBB, 0x0)?;
        write_rf(host, RR_RXBB2, RR_RXBB2_EBW, 0x0)
    }

    /// `_dpk_kip_set_txagc` (rtw8851b_rfk.c:2147) : `dbm` posé par la bande
    /// de base si donné (`set_from_bb`), puis `_dpk_kset_query`.
    fn set_txagc(&mut self, dbm: Option<u8>) {
        if let Some(dbm) = dbm {
            let dbm = dbm.clamp(7, 24);
            self.bb(R_TXPWRB, B_TXPWRB_VAL, u32::from(dbm) << 2);
        }
        self.one_shot(Id::Txagc);
        // _dpk_kset_query
        self.bb(R_KIP_RPT, B_KIP_RPT_SEL, 0x10);
        let kset = self.read(R_RPT_PER, B_RPT_PER_KSET);
        self.cur_k_set = crate::field(kset, 0xff).wrapping_sub(1);
    }

    /// `_dpk_kip_set_rxagc` (rtw8851b_rfk.c:2164) : vrai si la
    /// synchronisation a échoué.
    fn set_rxagc(&mut self) -> Result<bool, Error> {
        self.control_rfc(false);
        let rf_mod = read_rf(self.host, RR_MOD, RFREG_MASK)?;
        self.bb(R_KIP_MOD, B_KIP_MOD, rf_mod);
        self.control_rfc(true);
        self.one_shot(Id::Rxagc);
        Ok(self.sync_check())
    }

    /// `_dpk_sync_check` (rtw8851b_rfk.c:2100) ; les lectures du journal
    /// (RXBB, dépassement) ne sont pas faites, leurs sélections si.
    fn sync_check(&mut self) -> bool {
        self.bb(R_KIP_RPT1, B_KIP_RPT1_SEL, 0x0);
        let corr_val = self.read(R_RPT_COM, B_PRT_COM_CORV);
        self.bb(R_KIP_RPT1, B_KIP_RPT1_SEL, 0x9);
        let dc_i = abs12(self.read(R_RPT_COM, B_PRT_COM_DCI));
        let dc_q = abs12(self.read(R_RPT_COM, B_PRT_COM_DCQ));
        self.bb(R_KIP_RPT1, B_KIP_RPT1_SEL, 0x8);
        self.bb(R_KIP_RPT1, B_KIP_RPT1_SEL, 0x31);
        dc_i > 200 || dc_q > 200 || corr_val < 170
    }

    /// `_dpk_dgain_read` (rtw8851b_rfk.c:2252).
    fn dgain_read(&mut self) -> u32 {
        self.bb(R_KIP_RPT1, B_KIP_RPT1_SEL, 0x0);
        self.read(R_RPT_COM, B_PRT_COM_DCI)
    }

    /// `_dpk_lbk_rxiqk` (rtw8851b_rfk.c:2176) : IQK de la boucle interne,
    /// 5 GHz.
    fn lbk_rxiqk(&mut self) -> Result<(), Error> {
        self.bb(R_DPD_V1, B_DPD_LBK, 0x1);
        self.bb(R_MDPK_RX_DCK, B_MDPK_RX_DCK_EN, 0x1);
        self.control_rfc(false);
        let cur_rxbb = read_rf(self.host, RR_MOD, RR_MOD_RXB)?;
        let rf_11 = read_rf(self.host, RR_TXIG, RFREG_MASK)?;
        let reg_81cc = self.read(R_KIP_IQP, B_KIP_IQP_SW);

        write_rf(self.host, RR_TXIG, RR_TXIG_GR0, 0x0)?;
        write_rf(self.host, RR_TXIG, RR_TXIG_GR1, 0x3)?;
        write_rf(self.host, RR_TXIG, RR_TXIG_TG, 0xd)?;
        write_rf(self.host, RR_MOD, RR_MOD_RXB, 0x1f)?;
        self.bb(R_KIP_IQP, B_KIP_IQP_IQSW, 0x12);
        self.bb(R_KIP_IQP, B_KIP_IQP_SW, 0x3);
        self.control_rfc(true);
        self.bb(R_IQK_DIF4, MASKDWORD, 0x0025_0025);
        self.one_shot(Id::LbkRxiqk);
        self.control_rfc(false);

        write_rf(self.host, RR_TXIG, RFREG_MASK, rf_11)?;
        write_rf(self.host, RR_MOD, RR_MOD_RXB, cur_rxbb)?;
        self.bb(R_KIP_IQP, B_KIP_IQP_SW, reg_81cc);
        self.bb(R_MDPK_RX_DCK, B_MDPK_RX_DCK_EN, 0x0);
        self.bb(R_KPATH_CFG, B_KPATH_CFG_ED, 0x0);
        self.bb(R_LOAD_COEF, B_LOAD_COEF_DI, 0x1);
        self.control_rfc(true);
        Ok(())
    }

    /// `_dpk_gainloss` (rtw8851b_rfk.c:2277) puis `_dpk_gainloss_read`.
    fn gainloss(&mut self) -> u32 {
        self.one_shot(Id::GainLoss);
        self.set_txagc(None);
        self.bb(R_DPK_GL, B_DPK_GL_A1, 0xf078);
        self.bb(R_DPK_GL, B_DPK_GL_A0, 0x0);
        self.bb(R_KIP_RPT1, B_KIP_RPT1_SEL, 0x6);
        self.bb(R_DPK_CFG2, B_DPK_CFG2_ST, 0x1);
        self.read(R_RPT_COM, B_PRT_COM_GL)
    }

    /// `_dpk_pas_read(rtwdev, true)` (rtw8851b_rfk.c:2289) : 2 si la
    /// première mesure est la plus faible, 1 si elle dépasse la seconde
    /// de 8/5, 0 sinon.
    fn pas_read(&mut self) -> u8 {
        self.bb(R_KIP_RPT1, MASKBYTE2, 0x06);
        self.bb(R_DPK_CFG2, B_DPK_CFG2_ST, 0x0);
        self.bb(R_DPK_CFG3, MASKBYTE2, 0x08);
        let mut power = [0u32; 2];
        for (sum, sel) in power.iter_mut().zip([0x00, 0x1f]) {
            self.bb(R_DPK_CFG3, MASKBYTE3, sel);
            let i = abs12(self.read(R_RPT_COM, MASKHWORD));
            let q = abs12(self.read(R_RPT_COM, MASKLWORD));
            // |x| <= 2048 : les carrés tiennent sur 32 bits.
            *sum = i.saturating_mul(i).saturating_add(q.saturating_mul(q));
        }
        let [val1, val2] = power;
        if val1 < val2 {
            2
        } else if val1 >= val2.saturating_mul(8) / 5 {
            1
        } else {
            0
        }
    }

    /// `_dpk_agc` (rtw8851b_rfk.c:2335) : réglage du gain de la boucle ;
    /// vrai si la synchronisation a échoué.
    fn agc(&mut self, init_xdbm: u8) -> Result<bool, Error> {
        let mut tmp_dbm = init_xdbm;
        let mut tmp_gl_idx = 0u32;
        let mut step = Step::SyncDgain;
        let mut agc_cnt = 0u8;
        let mut is_fail = false;
        // do { … } while (!goout && agc_cnt < 6 && limit-- > 0), limit 200.
        for _ in 0..=200 {
            let mut goout = false;
            match step {
                Step::SyncDgain => {
                    is_fail = self.set_rxagc()?;
                    if is_fail {
                        goout = true;
                    } else {
                        let dgain = self.dgain_read();
                        if !(0x556..=0x5fc).contains(&dgain) {
                            self.one_shot(Id::Sync);
                            self.dgain_read();
                        }
                        if agc_cnt == 0 {
                            match self.band {
                                Band::Band2G => {
                                    // _dpk_bypass_rxiqc
                                    self.bb(R_DPD_V1, B_DPD_LBK, 0x1);
                                    self.bb(R_RXIQC, MASKDWORD, 0x4000_0002);
                                }
                                Band::Band5G => self.lbk_rxiqk()?,
                            }
                        }
                        step = Step::GainLossIdx;
                    }
                }
                Step::GainLossIdx => {
                    tmp_gl_idx = self.gainloss();
                    step = if self.pas_read() == 2 && tmp_gl_idx > 0 {
                        Step::GlLtCriterion
                    } else if (tmp_gl_idx == 0 && self.pas_read() == 1) || tmp_gl_idx >= 7 {
                        Step::GlGtCriterion
                    } else if tmp_gl_idx == 0 {
                        Step::GlLtCriterion
                    } else {
                        Step::SetTxGain
                    };
                }
                Step::GlGtCriterion => {
                    if tmp_dbm <= 7 {
                        // « Txagc@lower bound!! »
                        goout = true;
                    } else {
                        tmp_dbm = tmp_dbm.saturating_sub(3).max(7);
                        self.set_txagc(Some(tmp_dbm));
                    }
                    step = Step::SyncDgain;
                    agc_cnt = agc_cnt.saturating_add(1);
                }
                Step::GlLtCriterion => {
                    if tmp_dbm >= 24 {
                        // « Txagc@upper bound!! »
                        goout = true;
                    } else {
                        tmp_dbm = tmp_dbm.saturating_add(2).min(24);
                        self.set_txagc(Some(tmp_dbm));
                    }
                    step = Step::SyncDgain;
                    agc_cnt = agc_cnt.saturating_add(1);
                }
                Step::SetTxGain => {
                    self.control_rfc(false);
                    let rxbb = read_rf(self.host, RR_MOD, RR_MOD_RXB)?;
                    let rxbb = rxbb.saturating_add(tmp_gl_idx).min(0x1f);
                    write_rf(self.host, RR_MOD, RR_MOD_RXB, rxbb)?;
                    self.control_rfc(true);
                    goout = true;
                }
            }
            if goout || agc_cnt >= 6 {
                break;
            }
        }
        Ok(is_fail)
    }

    /// `_dpk_set_mdpd_para` (rtw8851b_rfk.c:2435) : (opération, IDL,
    /// PN, DMAN) de l'ordre du modèle.
    fn set_mdpd_para(&mut self, order: u8) {
        let (op, idl, pn, dman) = match order {
            0 => (0x0, 0x2, 0x3, 0x1), // (5,3,1)
            1 => (0x1, 0x1, 0x0, 0x0), // (5,3,0)
            2 => (0x2, 0x0, 0x0, 0x0), // (5,0,0)
            _ => (0x3, 0x3, 0x4, 0x1), // (7,3,1)
        };
        self.bb(R_LDL_NORM, B_LDL_NORM_OP, op);
        self.bb(R_DPK_IDL, B_DPK_IDL_SEL, idl);
        self.bb(R_LDL_NORM, B_LDL_NORM_PN, pn);
        self.bb(R_MDPK_SYNC, B_MDPK_SYNC_DMAN, dman);
    }

    /// `_dpk_idl_mpa` (rtw8851b_rfk.c:2474).
    fn idl_mpa(&mut self) {
        let order = if self.read(R_IDL_MPA, B_IDL_MD500) == 0x1 {
            2
        } else if self.read(R_IDL_MPA, B_IDL_MD530) == 0x1 {
            1
        } else {
            0
        };
        self.set_mdpd_para(order);
        self.bb(R_DPK_IDL, B_DPK_IDL, 0x0);
        self.host.pause(1000);
        self.one_shot(Id::MdpkIdl);
    }

    /// Registre du jeu courant (`reg[kidx][cur_k_set]`) : « DPK
    /// cur_k_set = %d », ramené à 2 hors des bornes.
    fn kset_reg(&self) -> u32 {
        let k = if self.cur_k_set >= DPK_KSET_NUM {
            2
        } else {
            self.cur_k_set
        };
        KSET_REG.get(usize::from(k)).copied().unwrap_or(0x8198)
    }

    /// `_dpk_para_query` (rtw8851b_rfk.c:2073).
    fn para_query(&mut self) {
        let addr = self.kset_reg();
        let para = self.read(addr, MASKDWORD);
        self.out.txagc = crate::field(para >> 10, 0x3f);
        self.out.ther = crate::field(para >> 26, 0x3f);
    }

    /// `_dpk_order_convert` (rtw8851b_rfk.c:2490).
    fn order_convert(&mut self) -> u32 {
        match self.read(R_LDL_NORM, B_LDL_NORM_OP) {
            0 => 0x6,
            1 => 0x2,
            2 => 0x0,
            _ => 0xff,
        }
    }

    /// `_dpk_on` (rtw8851b_rfk.c:2549) puis `_dpk_gain_normalize(…,
    /// false)` (2517) ; la branche `is_execute` (`D_GAIN_NORM`) n'est
    /// jamais prise sur cette puce.
    fn on(&mut self) {
        self.bb(R_LOAD_COEF, B_LOAD_COEF_MDPD, 0x1);
        self.bb(R_LOAD_COEF, B_LOAD_COEF_MDPD, 0x0);
        let order = self.order_convert();
        self.bb(R_DPD_CH0A, B_DPD_ORDER, order);
        // BIT(cur_k_set) rangé dans un u8 : rien au-delà du bit 7.
        let bit = 1u32.checked_shl(u32::from(self.cur_k_set)).unwrap_or(0);
        self.out.path_ok |= crate::field(bit, 0xff);
        self.bb(R_DPD_CH0A, B_DPD_MEN, u32::from(self.out.path_ok));

        let addr = self.kset_reg();
        self.bb(addr, 0x0000_007f, 0x5b);
        self.out.gs = crate::field(self.read(addr, 0x0000_007f), 0xff);
    }
}
