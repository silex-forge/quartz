// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Porté de chan.c (rtw89_get_subband_type, rtw89_chan_create pour 20 MHz),
// de phy.h (rtw89_subband_to_bb_gain_band,
// rtw89_subband_to_gain_offset_band_of_ofdm), de phy.c
// (rtw89_encode_chan_idx), de util.h (s32_div_u32_round_down,
// s32_div_u32_round_closest), de mac.c (rtw89_mac_check_mac_en_ax,
// rtw89_mac_cfg_ppdu_status_ax), de rtw8851b.c (rtw8851b_set_channel_mac,
// rtw8851b_ctrl_sco_cck, rtw8851b_sco_mapping, rtw8851b_set_gain_error,
// rtw8851b_set_gain_offset, rtw8851b_set_rxsc_rpl_comp, rtw8851b_ctrl_ch,
// rtw8851b_bw_setting, rtw8851b_ctrl_bw, rtw8851b_ctrl_cck_en,
// rtw8851b_spur_freq, rtw8851b_set_csi_tone_idx, rtw8851b_set_nbi_tone_idx,
// rtw8851b_set_cfr, rtw8851b_5m_mask, rtw8851b_set_channel_bb,
// rtw8851b_set_channel, rtw8851b_tssi_cont_en, rtw8851b_adc_en,
// rtw8851b_set_channel_help) et de rtw8851b_rfk.c (_bw_setting, _ctrl_bw,
// _set_s0_arfc18, _lck_check, _set_ch, _ch_setting, _ctrl_ch, _set_rxbb_bw,
// _rxbb_bw, rtw8851b_ctrl_bw_ch, rtw8851b_set_channel_rf), cas 20 MHz.
//! Réglage d'un canal de 20 MHz, en 2,4 ou 5 GHz : MAC, bande de base
//! (gains tirés de la table BB_GAIN compris) et radio (avec la
//! vérification du verrouillage du synthétiseur).

use crate::gain::Gains;
use crate::phy::{
    bb_reset_all, bb_reset_en, phy_write32, phy_write32_mask, read_rf, s32_bits, write_rf,
};
use crate::phy_regs::*;
use crate::{Error, Host, io};

/// Bande de fréquences (`enum rtw89_band`, core.h:340) ; la RTL8851B n'a
/// pas de 6 GHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    /// 2,4 GHz (`RTW89_BAND_2G`).
    Band2G,
    /// 5 GHz (`RTW89_BAND_5G`).
    Band5G,
}

/// Sous-bande (`enum rtw89_subband`, core.h:108).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subband {
    /// `RTW89_CH_2G`.
    Ch2G = 0,
    /// `RTW89_CH_5G_BAND_1` : canaux 36 à 64.
    Ch5GBand1 = 1,
    /// `RTW89_CH_5G_BAND_3` : canaux 100 à 144.
    Ch5GBand3 = 3,
    /// `RTW89_CH_5G_BAND_4` : canaux 149 à 177.
    Ch5GBand4 = 4,
}

/// `RTW89_SUBBAND_NR` (core.h:124).
pub const RTW89_SUBBAND_NR: usize = 13;
/// `RTW89_GAIN_OFFSET_NR` (core.h:153).
pub const RTW89_GAIN_OFFSET_NR: usize = 13;
/// `RTW89_GAIN_OFFSET_2G_CCK` (core.h:139).
const RTW89_GAIN_OFFSET_2G_CCK: usize = 0;

impl Subband {
    /// `rtw89_subband_to_bb_gain_band` (phy.h:846).
    #[must_use]
    pub const fn bb_gain_band(self) -> usize {
        match self {
            Self::Ch2G => 0,      // RTW89_BB_GAIN_BAND_2G
            Self::Ch5GBand1 => 1, // RTW89_BB_GAIN_BAND_5G_L
            Self::Ch5GBand3 => 2, // RTW89_BB_GAIN_BAND_5G_M
            Self::Ch5GBand4 => 3, // RTW89_BB_GAIN_BAND_5G_H
        }
    }

    /// `rtw89_subband_to_gain_offset_band_of_ofdm` (phy.h:818).
    #[must_use]
    pub const fn gain_offset_band_of_ofdm(self) -> usize {
        match self {
            Self::Ch2G => 1,      // RTW89_GAIN_OFFSET_2G_OFDM
            Self::Ch5GBand1 => 2, // RTW89_GAIN_OFFSET_5G_LOW
            Self::Ch5GBand3 => 3, // RTW89_GAIN_OFFSET_5G_MID
            Self::Ch5GBand4 => 4, // RTW89_GAIN_OFFSET_5G_HIGH
        }
    }

    /// Rang dans les tableaux indexés par sous-bande.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Un canal de 20 MHz (`struct rtw89_chan` de `rtw89_chan_create`,
/// chan.c:131, avec canal primaire = canal central, `pri_ch_idx` =
/// `RTW89_SC_DONT_CARE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Channel {
    channel: u8,
    band: Band,
}

impl Channel {
    /// Le canal `channel` de `band`.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] hors des canaux 1 à 14 (2,4 GHz) ou 36 à 177
    /// (5 GHz).
    pub const fn new(channel: u8, band: Band) -> Result<Self, Error> {
        let ok = match band {
            Band::Band2G => matches!(channel, 1..=14),
            Band::Band5G => matches!(channel, 36..=177),
        };
        if ok {
            Ok(Self { channel, band })
        } else {
            Err(Error::Unsupported)
        }
    }

    /// Numéro du canal.
    #[must_use]
    pub const fn channel(&self) -> u8 {
        self.channel
    }

    /// Bande.
    #[must_use]
    pub const fn band(&self) -> Band {
        self.band
    }

    /// Fréquence centrale en MHz, selon IEEE 802.11 (2407 + 5 × canal,
    /// 2484 pour le canal 14, 5000 + 5 × canal) ; Linux la tient de
    /// `ieee80211_channel_to_frequency`, réécrite ici depuis la norme.
    #[must_use]
    pub const fn freq(&self) -> u32 {
        // Canal sur 8 bits : pas de débordement possible.
        let ch = self.channel as u32;
        match self.band {
            Band::Band2G if self.channel == 14 => 2484,
            Band::Band2G => ch.saturating_mul(5).saturating_add(2407),
            Band::Band5G => ch.saturating_mul(5).saturating_add(5000),
        }
    }

    /// Sous-bande (`rtw89_get_subband_type`, chan.c:19).
    #[must_use]
    pub const fn subband(&self) -> Subband {
        match self.band {
            Band::Band2G => Subband::Ch2G,
            Band::Band5G => match self.channel {
                100..=144 => Subband::Ch5GBand3,
                149..=177 => Subband::Ch5GBand4,
                _ => Subband::Ch5GBand1,
            },
        }
    }

    const fn is_2g(&self) -> bool {
        self.channel <= 14
    }
}

/// Ce que l'efuse et la bande de base disent des gains, chemin A
/// (`struct rtw89_phy_efuse_gain`, core.h:7406, et `efuse.adc_td`).
/// Par défaut : rien de valide, comme une efuse sans ces champs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Efuse {
    /// `offset_valid` : [`Efuse::offset`] est à appliquer.
    pub offset_valid: bool,
    /// `comp_valid` : [`Efuse::comp`] est à appliquer.
    pub comp_valid: bool,
    /// `offset[RF_PATH_A]`, par `enum rtw89_gain_offset`, S(8, 0).
    pub offset: [i8; RTW89_GAIN_OFFSET_NR],
    /// `comp[RF_PATH_A]`, par sous-bande, S(8, 0).
    pub comp: [i8; RTW89_SUBBAND_NR],
    /// `offset_base[RTW89_PHY_0]`, S(8, 4), lu par [`crate::phy::bb_sethw`].
    pub offset_base: i8,
    /// `rssi_base[RTW89_PHY_0]`, S(8, 4), lu par [`crate::phy::bb_sethw`].
    pub rssi_base: i8,
    /// `efuse.adc_td` (rtw8851b_phycap_parsing_adc_td).
    pub adc_td: u8,
}

/// `clamp_t(s32, v, lo, hi)` puis bits de C.
fn clamp_bits(v: i32, lo: i32, hi: i32) -> u32 {
    s32_bits(v.clamp(lo, hi))
}

/// Décalage arithmétique à droite d'un `s32` de C (gcc).
const fn asr(v: i32, n: u32) -> i32 {
    match v.checked_shr(n) {
        Some(v) => v,
        None => 0,
    }
}

/// Corrections de gain de l'efuse (`rtw8851b_set_gain_offset`,
/// rtw8851b.c:1088), PHY 0.
pub fn set_gain_offset<H: Host>(host: &mut H, efuse: &Efuse, subband: Subband) {
    if efuse.comp_valid {
        let tmp = efuse
            .comp
            .get(subband.index())
            .copied()
            .map_or(0, i32::from);
        let tmp = clamp_bits(tmp.saturating_mul(4), i8::MIN.into(), i8::MAX.into());
        phy_write32_mask(host, R_P0_AGC_RSVD, MASKBYTE0, tmp);
    }

    if !efuse.offset_valid {
        return;
    }
    let band = subband.gain_offset_band_of_ofdm();
    let base = i32::from(efuse.offset_base);
    let offset = |i: usize| {
        efuse
            .offset
            .get(i)
            .copied()
            .map_or(0, i32::from)
            .saturating_neg()
    };

    let offset_a = offset(band);
    let tmp = offset_a
        .saturating_mul(4)
        .saturating_add(asr(base, 2))
        .saturating_neg();
    let tmp = clamp_bits(tmp, i8::MIN.into(), i8::MAX.into());
    phy_write32_mask(
        host,
        R_PATH0_G_TIA1_LNA6_OP1DB_V1,
        B_PATH0_R_G_OFST_MASK,
        tmp,
    );

    let offset_ofdm = offset(band);
    let offset_cck = offset(RTW89_GAIN_OFFSET_2G_CCK);

    let tmp = offset_ofdm.saturating_mul(16).saturating_add(base);
    let tmp = clamp_bits(tmp, i8::MIN.into(), i8::MAX.into());
    phy_write32_mask(host, R_P0_RPL1, B_P0_RPL1_BIAS_MASK, tmp);

    let tmp = offset_ofdm
        .saturating_mul(16)
        .saturating_add(efuse.rssi_base.into());
    let tmp = clamp_bits(tmp, i8::MIN.into(), i8::MAX.into());
    phy_write32_mask(host, R_P1_RPL1, B_P0_RPL1_BIAS_MASK, tmp);

    if subband == Subband::Ch2G {
        let tmp = offset_cck.saturating_mul(8).saturating_add(asr(base, 1));
        let tmp = clamp_bits(tmp, asr(i8::MIN.into(), 1), asr(i8::MAX.into(), 1));
        phy_write32_mask(host, R_RX_RPL_OFST, B_RX_RPL_OFST_CCK_MASK, tmp);
    }
}

// --- MAC -------------------------------------------------------------------

/// `rtw89_mac_check_mac_en_ax` (mac.c:62), CMAC 0 : `Ok(false)` là où
/// Linux rend `-EFAULT`.
pub(crate) fn cmac_enabled<H: Host>(host: &mut H) -> Result<bool, Error> {
    let r_val = host.read32(R_AX_CMAC_FUNC_EN);
    match r_val {
        u32::MAX => Err(Error::Absent),
        0xeaea_eaea | 0xdead_beef => Ok(false), // RTW89_R32_EA, RTW89_R32_DEAD
        _ => Ok(r_val & B_AX_CMAC_EN == B_AX_CMAC_EN),
    }
}

/// Rapports d'état PPDU de la MAC 0 (`rtw89_mac_cfg_ppdu_status_ax`,
/// mac.c:6301) ; rien si la CMAC n'est pas en marche, comme Linux.
///
/// # Errors
///
/// [`Error::Absent`] sans carte.
pub fn cfg_ppdu_status<H: Host>(host: &mut H, enable: bool) -> Result<(), Error> {
    if !cmac_enabled(host)? {
        return Ok(());
    }
    if !enable {
        return io::clear32(host, R_AX_PPDU_STAT, B_AX_PPDU_STAT_RPT_EN);
    }
    host.write32(
        R_AX_PPDU_STAT,
        B_AX_PPDU_STAT_RPT_EN
            | B_AX_APP_MAC_INFO_RPT
            | B_AX_APP_PLCP_HDR_RPT
            | B_AX_PPDU_STAT_RPT_CRC32,
    );
    io::mask32(
        host,
        R_AX_HW_RPT_FWD,
        B_AX_FWD_PPDU_STAT_MASK,
        RTW89_PRPT_DEST_HOST,
    )
}

/// `rtw8851b_set_channel_mac` (rtw8851b.c:928), 20 MHz, MAC 0.
fn set_channel_mac<H: Host>(host: &mut H, chan: &Channel) {
    io::clear8(host, R_AX_WMAC_RFMOD, B_AX_WMAC_RFMOD_MASK);
    host.write32(R_AX_TX_SUB_CARRIER_VALUE, 0);
    let bits = B_AX_CHECK_CCK_EN | B_AX_RTS_LIMIT_IN_OFDM6;
    if chan.channel > 14 {
        io::clear8(host, R_AX_TXRATE_CHK, B_AX_BAND_MODE);
        io::set8(host, R_AX_TXRATE_CHK, bits);
    } else {
        io::set8(host, R_AX_TXRATE_CHK, B_AX_BAND_MODE);
        io::clear8(host, R_AX_TXRATE_CHK, bits);
    }
}

// --- Bande de base ---------------------------------------------------------

/// `rtw8851b_sco_barker_threshold` (rtw8851b.c:976).
const SCO_BARKER_THRESHOLD: [u32; 14] = [
    0x1cfea, 0x1d0e1, 0x1d1d7, 0x1d2cd, 0x1d3c3, 0x1d4b9, 0x1d5b0, 0x1d6a6, 0x1d79c, 0x1d892,
    0x1d988, 0x1da7f, 0x1db75, 0x1ddc4,
];

/// `rtw8851b_sco_cck_threshold` (rtw8851b.c:981).
const SCO_CCK_THRESHOLD: [u32; 14] = [
    0x27de3, 0x27f35, 0x28088, 0x281da, 0x2832d, 0x2847f, 0x285d2, 0x28724, 0x28877, 0x289c9,
    0x28b1c, 0x28c6e, 0x28dc1, 0x290ed,
];

/// `rtw8851b_ctrl_sco_cck` (rtw8851b.c:986).
fn ctrl_sco_cck<H: Host>(host: &mut H, primary_ch: u8) {
    let ch_element = usize::from(primary_ch.saturating_sub(1));
    if let (Some(&barker), Some(&cck)) = (
        SCO_BARKER_THRESHOLD.get(ch_element),
        SCO_CCK_THRESHOLD.get(ch_element),
    ) {
        phy_write32_mask(host, R_RXSCOBC, B_RXSCOBC_TH, barker);
        phy_write32_mask(host, R_RXSCOCCK, B_RXSCOCCK_TH, cck);
    }
}

/// `rtw8851b_sco_mapping` (rtw8851b.c:996).
const fn sco_mapping(central_ch: u8) -> u32 {
    match central_ch {
        1 => 109,
        2..=6 => 108,
        7..=10 => 107,
        11..=14 => 106,
        36 | 38 => 51,
        40..=58 => 50,
        60..=64 => 49,
        100 | 102 => 48,
        104..=126 => 47,
        128..=151 => 46,
        153..=177 => 45,
        _ => 0,
    }
}

/// `{gain_g[A], gain_a[A], gain_mask}` de `bb_gain_lna` (rtw8851b.c:1030).
const BB_GAIN_LNA: [(u32, u32, u32); 7] = [
    (0x4678, 0x45dc, 0x00ff_0000),
    (0x4678, 0x45dc, 0xff00_0000),
    (0x467c, 0x4660, 0x0000_00ff),
    (0x467c, 0x4660, 0x0000_ff00),
    (0x467c, 0x4660, 0x00ff_0000),
    (0x467c, 0x4660, 0xff00_0000),
    (0x4680, 0x4664, 0x0000_00ff),
];

/// `{gain_g[A], gain_a[A], gain_mask}` de `bb_gain_tia` (rtw8851b.c:1047).
const BB_GAIN_TIA: [(u32, u32, u32); 2] =
    [(0x4680, 0x4664, 0x00ff_0000), (0x4680, 0x4664, 0xff00_0000)];

/// `rtw8851b_set_gain_error` (rtw8851b.c:1054), chemin A.
fn set_gain_error<H: Host>(host: &mut H, gains: &Gains, subband: Subband) {
    let band = subband.bb_gain_band();
    let is_2g = subband == Subband::Ch2G;
    let pick = |&(g, a, mask): &(u32, u32, u32)| (if is_2g { g } else { a }, mask);
    if let Some(lna) = gains.lna_gain.get(band) {
        for (def, &val) in BB_GAIN_LNA.iter().zip(lna.iter()) {
            let (reg, mask) = pick(def);
            phy_write32_mask(host, reg, mask, s32_bits(val.into()));
        }
    }
    if let Some(tia) = gains.tia_gain.get(band) {
        for (def, &val) in BB_GAIN_TIA.iter().zip(tia.iter()) {
            let (reg, mask) = pick(def);
            phy_write32_mask(host, reg, mask, s32_bits(val.into()));
        }
    }
}

/// `u32_encode_bits(s8, mask)`.
fn enc(v: Option<&i8>, mask: u32) -> u32 {
    io::shifted(s32_bits(v.copied().map_or(0, i32::from)), mask)
}

/// `rtw8851b_set_rxsc_rpl_comp` (rtw8851b.c:1142).
fn set_rxsc_rpl_comp<H: Host>(host: &mut H, gains: &Gains, subband: Subband) {
    let band = subband.bb_gain_band();
    let r40 = gains.rpl_ofst_40.get(band);
    let r80 = gains.rpl_ofst_80.get(band);
    let at40 = |i: usize| r40.and_then(|r| r.get(i));
    let at80 = |i: usize| r80.and_then(|r| r.get(i));

    let val = enc(gains.rpl_ofst_20.get(band), B_P0_RPL1_20_MASK)
        | enc(at40(0), B_P0_RPL1_40_MASK)
        | enc(at40(1), B_P0_RPL1_41_MASK);
    let val = val >> B_P0_RPL1_SHIFT;
    phy_write32_mask(host, R_P0_RPL1, B_P0_RPL1_MASK, val);
    phy_write32_mask(host, R_P1_RPL1, B_P0_RPL1_MASK, val);

    let val = enc(at40(2), B_P0_RTL2_42_MASK)
        | enc(at80(0), B_P0_RTL2_80_MASK)
        | enc(at80(1), B_P0_RTL2_81_MASK)
        | enc(at80(10), B_P0_RTL2_8A_MASK);
    phy_write32(host, R_P0_RPL2, val);
    phy_write32(host, R_P1_RPL2, val);

    let val = enc(at80(2), B_P0_RTL3_82_MASK)
        | enc(at80(3), B_P0_RTL3_83_MASK)
        | enc(at80(4), B_P0_RTL3_84_MASK)
        | enc(at80(9), B_P0_RTL3_89_MASK);
    phy_write32(host, R_P0_RPL3, val);
    phy_write32(host, R_P1_RPL3, val);
}

/// Filtre d'émission CCK : `{registre, champ, canal 14, autres canaux}`
/// (rtw8851b.c:1193-1211).
const TXFIR: [(u32, u32, u32, u32); 8] = [
    (R_TXFIR0, B_TXFIR_C01, 0x3b13ff, 0x3d23ff),
    (R_TXFIR2, B_TXFIR_C23, 0x1c42de, 0x29b354),
    (R_TXFIR4, B_TXFIR_C45, 0xfdb0ad, 0xfc1c8),
    (R_TXFIR6, B_TXFIR_C67, 0xf60f6e, 0xfdb053),
    (R_TXFIR8, B_TXFIR_C89, 0xfd8f92, 0xf86f9a),
    (R_TXFIRA, B_TXFIR_CAB, 0x2d011, 0xfaef92),
    (R_TXFIRC, B_TXFIR_CCD, 0x1c02c, 0xfe5fcc),
    (R_TXFIRE, B_TXFIR_CEF, 0xfff00a, 0xffdff5),
];

/// `rtw8851b_ctrl_ch` (rtw8851b.c:1170), PHY 0.
fn ctrl_ch<H: Host>(host: &mut H, gains: &Gains, efuse: &Efuse, chan: &Channel) {
    let subband = chan.subband();
    phy_write32_mask(
        host,
        R_PATH0_BAND_SEL_V1,
        B_PATH0_BAND_SEL_MSK_V1,
        u32::from(chan.is_2g()),
    );
    // Compensation SCO de la fréquence centrale.
    phy_write32_mask(host, R_FC0_BW_V1, B_FC0_BW_INV, sco_mapping(chan.channel));
    // Paramètres CCK (pas de 6 GHz sur cette puce).
    for (reg, mask, ch14, other) in TXFIR {
        phy_write32_mask(
            host,
            reg,
            mask,
            if chan.channel == 14 { ch14 } else { other },
        );
    }
    set_gain_error(host, gains, subband);
    set_gain_offset(host, efuse, subband);
    set_rxsc_rpl_comp(host, gains, subband);
}

/// `rtw8851b_bw_setting` (rtw8851b.c:1218), 20 MHz.
fn bw_setting<H: Host>(host: &mut H, efuse: &Efuse) {
    let adc_bw_sel = match efuse.adc_td {
        0x11 => 0x5,
        0x9 => 0x3,
        _ => 0x4, // 0x19 et défaut
    };
    phy_write32_mask(host, R_P0_CFCH_BW1, B_P0_CFCH_BW1, adc_bw_sel);
    phy_write32_mask(host, R_DRCK, B_DRCK_MUL, 0xf);
    phy_write32_mask(host, R_ADCMOD, B_ADCMOD_LP, 0xa);
    phy_write32_mask(host, R_DCIM, B_DCIM_RC, 0x3);
    // RTW89_CHANNEL_WIDTH_20
    phy_write32_mask(host, R_P0_CFCH_BW0, B_P0_CFCH_CTL, 0x8);
    phy_write32_mask(host, R_P0_CFCH_BW0, B_P0_CFCH_EN, 0x2);
    phy_write32_mask(host, R_P0_CFCH_BW0, B_P0_CFCH_BW0, 0x2);
    phy_write32_mask(host, R_DCIM, B_DCIM_FR, 0x2);
    phy_write32_mask(host, R_WDADC, B_WDADC_SEL, 0x2);
    phy_write32_mask(host, R_ADDCK0D, B_ADDCK_DS, 0x0);
    phy_write32_mask(host, R_P0_RXCK, B_P0_RXCK_ADJ, 0x92);
}

/// `rtw8851b_ctrl_bw` (rtw8851b.c:1292), 20 MHz, PHY 0.
fn ctrl_bw<H: Host>(host: &mut H, efuse: &Efuse) {
    phy_write32_mask(host, R_FC0_BW_V1, B_FC0_BW_SET, 0x0);
    phy_write32_mask(host, R_CHBW_MOD_V1, B_CHBW_MOD_SBW, 0x0);
    phy_write32_mask(host, R_CHBW_MOD_V1, B_CHBW_MOD_PRICH, 0x0);
    bw_setting(host, efuse);
}

/// `rtw8851b_ctrl_cck_en` (rtw8851b.c:1337).
fn ctrl_cck_en<H: Host>(host: &mut H, cck_en: bool) {
    let off = u32::from(!cck_en);
    phy_write32_mask(host, R_RXCCA, B_RXCCA_DIS, off);
    phy_write32_mask(host, R_PD_ARBITER_OFF, B_PD_ARBITER_OFF, off);
    phy_write32_mask(host, R_UPD_CLK_ADC, B_ENABLE_CCK, u32::from(cck_en));
}

/// `rtw8851b_spur_freq` (rtw8851b.c:1352).
const fn spur_freq(chan: &Channel) -> u32 {
    match (chan.band, chan.channel) {
        (Band::Band5G, 151 | 153 | 155 | 163) => 5760,
        (Band::Band5G, 54 | 58) => 5280,
        _ => 0,
    }
}

/// `CARRIER_SPACING_312_5` (rtw8851b.c:1372).
const CARRIER_SPACING_312_5: u32 = 312_500;
/// `CARRIER_SPACING_78_125` (rtw8851b.c:1373).
const CARRIER_SPACING_78_125: u32 = 78_125;
/// `MAX_TONE_NUM` (rtw8851b.c:1374).
const MAX_TONE_NUM: u32 = 2048;

/// `s32_div_u32_round_down` (util.h:52) : quotient et reste, arrondi vers
/// le bas, reste positif.
fn s32_div_u32_round_down(dividend: i32, divisor: u32) -> (i32, i32) {
    let Ok(d) = i32::try_from(divisor) else {
        return (0, dividend);
    };
    match (
        dividend.checked_div_euclid(d),
        dividend.checked_rem_euclid(d),
    ) {
        (Some(q), Some(r)) => (q, r),
        _ => (0, dividend),
    }
}

/// `s32_div_u32_round_closest` (util.h:71) ; `dividend + divisor / 2` se
/// fait en u32 dans C, d'où l'addition modulaire.
fn s32_div_u32_round_closest(dividend: i32, divisor: u32) -> i32 {
    let half = i32::try_from(divisor >> 1).unwrap_or(i32::MAX);
    s32_div_u32_round_down(dividend.wrapping_add(half), divisor).0
}

/// `(spur - fc) * 1000000` en arithmétique u32 de C, relue en s32.
fn freq_diff(spur: u32, fc: u32) -> i32 {
    let diff = spur.wrapping_sub(fc).wrapping_mul(1_000_000);
    i32::from_ne_bytes(diff.to_ne_bytes())
}

/// `rtw8851b_nbi_reg_def` (rtw8851b.c:1399) : `{adresse, masque}`.
const NOTCH1_IDX: (u32, u32) = (0x46e4, 0xff);
const NOTCH1_FRAC_IDX: (u32, u32) = (0x46e4, 0xc00);
const NOTCH1_EN: (u32, u32) = (0x46e4, 0x1000);
const NOTCH2_EN: (u32, u32) = (0x47a4, 0x1000);

/// `rtw8851b_set_nbi_tone_idx` (rtw8851b.c:1408), 20 MHz.
fn set_nbi_tone_idx<H: Host>(host: &mut H, chan: &Channel) {
    let spur = spur_freq(chan);
    if spur == 0 {
        phy_write32_mask(host, NOTCH1_EN.0, NOTCH1_EN.1, 0);
        phy_write32_mask(host, NOTCH2_EN.0, NOTCH2_EN.1, 0);
        return;
    }
    let (nbi_idx, nbi_frac_idx) =
        s32_div_u32_round_down(freq_diff(spur, chan.freq()), CARRIER_SPACING_312_5);
    let (_, nbi_tone_idx) = s32_div_u32_round_down(nbi_idx.wrapping_add(32), 64);
    let nbi_frac_tone_idx = s32_div_u32_round_closest(nbi_frac_idx, CARRIER_SPACING_78_125);
    phy_write32_mask(host, NOTCH1_IDX.0, NOTCH1_IDX.1, s32_bits(nbi_tone_idx));
    phy_write32_mask(
        host,
        NOTCH1_FRAC_IDX.0,
        NOTCH1_FRAC_IDX.1,
        s32_bits(nbi_frac_tone_idx),
    );
    phy_write32_mask(host, NOTCH1_EN.0, NOTCH1_EN.1, 0);
    phy_write32_mask(host, NOTCH1_EN.0, NOTCH1_EN.1, 1);
    phy_write32_mask(host, NOTCH2_EN.0, NOTCH2_EN.1, 0);
}

/// `rtw8851b_set_csi_tone_idx` (rtw8851b.c:1376), PHY 0.
fn set_csi_tone_idx<H: Host>(host: &mut H, chan: &Channel) {
    let spur = spur_freq(chan);
    if spur == 0 {
        phy_write32_mask(host, R_SEG0CSI_EN_V1, B_SEG0CSI_EN, 0);
        return;
    }
    let csi_idx = s32_div_u32_round_closest(freq_diff(spur, chan.freq()), CARRIER_SPACING_78_125);
    let (_, csi_tone_idx) = s32_div_u32_round_down(csi_idx, MAX_TONE_NUM);
    phy_write32_mask(host, R_SEG0CSI_V1, B_SEG0CSI_IDX, s32_bits(csi_tone_idx));
    phy_write32_mask(host, R_SEG0CSI_EN_V1, B_SEG0CSI_EN, 1);
}

/// `rtw89_ch_base_table` (phy.c:8589).
const CH_BASE_TABLE: [u8; 16] = [
    1, 0xff, 36, 100, 132, 149, 0xff, 1, 33, 65, 97, 129, 161, 193, 225, 0xff,
];

/// `rtw89_encode_chan_idx` (phy.c:8601), 2,4 et 5 GHz.
fn encode_chan_idx(central_ch: u8, band: Band) -> u32 {
    match band {
        // FIELD_PREP(GENMASK(7, 4), 0) | FIELD_PREP(GENMASK(3, 0), ch)
        Band::Band2G => u32::from(central_ch & 0xf),
        Band::Band5G => {
            // RTW89_CH_BASE_IDX_5G_LAST (5) à RTW89_CH_BASE_IDX_5G_FIRST (2).
            for idx in (2u8..=5).rev() {
                if let Some(&base) = CH_BASE_TABLE.get(usize::from(idx))
                    && central_ch >= base
                {
                    let offset = central_ch.saturating_sub(base) >> 1;
                    return u32::from(idx) << 4 | u32::from(offset & 0xf);
                }
            }
            0 // « Unknown band »
        }
    }
}

/// `rtw8851b_5m_mask` (rtw8851b.c:1502), 20 MHz : masque coupé.
fn mask_5m<H: Host>(host: &mut H) {
    phy_write32_mask(host, R_PATH0_5MDET_V1, B_PATH0_5MDET_EN, 0x0);
    phy_write32_mask(host, R_ASSIGN_SBD_OPT_V1, B_ASSIGN_SBD_OPT_EN_V1, 0x0);
}

/// `rtw8851b_set_cfr` (rtw8851b.c:1477), 20 MHz.
fn set_cfr<H: Host>(host: &mut H, chan: &Channel) {
    let edge = chan.band == Band::Band2G && (chan.channel == 1 || chan.channel == 13);
    let (lgc0, lgc1, clip0, clip1) = if edge {
        (0xf8, 0x120, 0x0, 0x3)
    } else {
        (0x120, 0x3ff, 0x3, 0x7)
    };
    phy_write32_mask(host, R_PATH0_TX_CFR, B_PATH0_TX_CFR_LGC0, lgc0);
    phy_write32_mask(host, R_PATH0_TX_CFR, B_PATH0_TX_CFR_LGC1, lgc1);
    phy_write32_mask(
        host,
        R_PATH0_TX_POLAR_CLIPPING,
        B_PATH0_TX_POLAR_CLIPPING_LGC0,
        clip0,
    );
    phy_write32_mask(
        host,
        R_PATH0_TX_POLAR_CLIPPING,
        B_PATH0_TX_POLAR_CLIPPING_LGC1,
        clip1,
    );
}

/// `rtw8851b_set_channel_bb` (rtw8851b.c:1661), 20 MHz, PHY 0.
fn set_channel_bb<H: Host>(host: &mut H, gains: &Gains, efuse: &Efuse, chan: &Channel) {
    let cck_en = chan.channel <= 14;
    if cck_en {
        ctrl_sco_cck(host, chan.channel);
    }
    ctrl_ch(host, gains, efuse, chan);
    ctrl_bw(host, efuse);
    ctrl_cck_en(host, cck_en);
    set_nbi_tone_idx(host, chan);
    set_csi_tone_idx(host, chan);

    if chan.band == Band::Band5G {
        phy_write32_mask(host, R_PATH0_BT_SHARE_V1, B_PATH0_BT_SHARE_V1, 0x0);
        phy_write32_mask(host, R_PATH0_BTG_PATH_V1, B_PATH0_BTG_PATH_V1, 0x0);
        phy_write32_mask(host, R_CHBW_MOD_V1, B_BT_SHARE, 0x0);
        phy_write32_mask(host, R_FC0_BW_V1, B_ANT_RX_BT_SEG0, 0x0);
        phy_write32_mask(host, R_BT_DYN_DC_EST_EN_V1, B_BT_DYN_DC_EST_EN_MSK, 0x0);
        phy_write32_mask(host, R_GNT_BT_WGT_EN, B_GNT_BT_WGT_EN, 0x0);
    }

    let chan_idx = encode_chan_idx(chan.channel, chan.band);
    phy_write32_mask(host, R_MAC_PIN_SEL, B_CH_IDX_SEG0, chan_idx);
    mask_5m(host);
    set_cfr(host, chan);
    bb_reset_all(host);
}

// --- Radio (rtw8851b_rfk.c) -------------------------------------------------

/// `_bw_setting` (rtw8851b_rfk.c:3569), 20 MHz, chemin A.
fn rf_bw_setting<H: Host>(host: &mut H, dav: bool) -> Result<(), Error> {
    let reg18_addr = if dav { RR_CFGCH } else { RR_CFGCH_V1 };
    let mut rf_reg18 = read_rf(host, reg18_addr, RFREG_MASK)?;
    rf_reg18 &= !RR_CFGCH_BW;
    rf_reg18 |= io::shifted(CFGCH_BW_20M, RR_CFGCH_BW);
    rf_reg18 &= !(RR_CFGCH_POW_LCK | RR_CFGCH_TRX_AH | RR_CFGCH_BCN | RR_CFGCH_BW2) & RFREG_MASK;
    rf_reg18 |= RR_CFGCH_BW2;
    write_rf(host, reg18_addr, RFREG_MASK, rf_reg18)
}

/// `_set_s0_arfc18` (rtw8851b_rfk.c:3618) : écrit RF 0x18 et attend la fin
/// de la calibration du synthétiseur ; rend vrai si l'attente a échoué.
fn set_s0_arfc18<H: Host>(host: &mut H, val: u32) -> Result<bool, Error> {
    let bak = read_rf(host, RR_LDO, RFREG_MASK)?;
    write_rf(host, RR_LDO, RR_LDO_SEL, 0x1)?;
    write_rf(host, RR_CFGCH, RFREG_MASK, val)?;
    // read_poll_timeout_atomic(…, tmp == 0, 1, 1000, …)
    let mut timeout = true;
    for _ in 0..1001 {
        if read_rf(host, RR_LPF, RR_LPF_BUSY)? == 0 {
            timeout = false;
            break;
        }
        host.pause(1);
    }
    write_rf(host, RR_LDO, RFREG_MASK, bak)?;
    Ok(timeout)
}

/// Relance RF 0x18 avec sa propre valeur, sélection LCK forcée.
fn retrigger_lck<H: Host>(host: &mut H) -> Result<(), Error> {
    write_rf(host, RR_LCK_TRG, RR_LCK_TRGSEL, 0x1)?;
    let tmp = read_rf(host, RR_CFGCH, RFREG_MASK)?;
    set_s0_arfc18(host, tmp)?;
    write_rf(host, RR_LCK_TRG, RR_LCK_TRGSEL, 0x0)
}

/// `_lck_check` (rtw8851b_rfk.c:3638) : si le synthétiseur ne s'est pas
/// verrouillé, remise à zéro MMD, puis relance de RF 0x18, puis arrêt et
/// remise en marche du synthétiseur.
fn lck_check<H: Host>(host: &mut H) -> Result<(), Error> {
    if read_rf(host, RR_SYNFB, RR_SYNFB_LK)? == 0 {
        // « SYN MMD reset »
        write_rf(host, RR_MMD, RR_MMD_RST_EN, 0x1)?;
        write_rf(host, RR_MMD, RR_MMD_RST_SYN, 0x0)?;
        write_rf(host, RR_MMD, RR_MMD_RST_SYN, 0x1)?;
        write_rf(host, RR_MMD, RR_MMD_RST_EN, 0x0)?;
    }

    host.pause(10);

    if read_rf(host, RR_SYNFB, RR_SYNFB_LK)? == 0 {
        // « re-set RF 0x18 »
        retrigger_lck(host)?;
    }

    if read_rf(host, RR_SYNFB, RR_SYNFB_LK)? == 0 {
        // « SYN off/on »
        let tmp = read_rf(host, RR_POW, RFREG_MASK)?;
        write_rf(host, RR_POW, RFREG_MASK, tmp)?;
        let tmp = read_rf(host, RR_SX, RFREG_MASK)?;
        write_rf(host, RR_SX, RFREG_MASK, tmp)?;

        write_rf(host, RR_SYNLUT, RR_SYNLUT_MOD, 0x1)?;
        write_rf(host, RR_POW, RR_POW_SYN, 0x0)?;
        write_rf(host, RR_POW, RR_POW_SYN, 0x3)?;
        write_rf(host, RR_SYNLUT, RR_SYNLUT_MOD, 0x0)?;

        retrigger_lck(host)?;
    }
    Ok(())
}

/// `_set_ch` (rtw8851b_rfk.c:3686).
fn set_ch<H: Host>(host: &mut H, val: u32) -> Result<(), Error> {
    if !set_s0_arfc18(host, val)? {
        lck_check(host)?;
    }
    Ok(())
}

/// `_ch_setting` (rtw8851b_rfk.c:3695), chemin A.
fn rf_ch_setting<H: Host>(host: &mut H, central_ch: u8, dav: bool) -> Result<(), Error> {
    let reg18_addr = if dav { RR_CFGCH } else { RR_CFGCH_V1 };
    let mut rf_reg18 = read_rf(host, reg18_addr, RFREG_MASK)?;
    rf_reg18 &= !(RR_CFGCH_BAND1
        | RR_CFGCH_POW_LCK
        | RR_CFGCH_TRX_AH
        | RR_CFGCH_BCN
        | RR_CFGCH_BAND0
        | RR_CFGCH_CH);
    rf_reg18 |= io::shifted(central_ch.into(), RR_CFGCH_CH);
    if central_ch > 14 {
        rf_reg18 |= io::shifted(CFGCH_BAND1_5G, RR_CFGCH_BAND1)
            | io::shifted(CFGCH_BAND0_5G, RR_CFGCH_BAND0);
    }
    rf_reg18 &= !(RR_CFGCH_POW_LCK | RR_CFGCH_TRX_AH | RR_CFGCH_BCN | RR_CFGCH_BW2) & RFREG_MASK;
    rf_reg18 |= RR_CFGCH_BW2;

    if dav {
        set_ch(host, rf_reg18)?;
    } else {
        write_rf(host, reg18_addr, RFREG_MASK, rf_reg18)?;
    }
    write_rf(host, RR_LCKST, RR_LCKST_BIN, 0)?;
    write_rf(host, RR_LCKST, RR_LCKST_BIN, 1)
}

/// `_set_rxbb_bw` (rtw8851b_rfk.c:3737), 20 MHz, chemin A (`_rxbb_bw` :
/// `_kpath` vaut `RF_A`).
fn set_rxbb_bw<H: Host>(host: &mut H) -> Result<(), Error> {
    write_rf(host, RR_LUTWE2, RR_LUTWE2_RTXBW, 0x1)?;
    write_rf(host, RR_LUTWA, RR_LUTWA_M2, 0x12)?;
    write_rf(host, RR_LUTWD0, RR_LUTWD0_LB, 0x1b)?;
    write_rf(host, RR_LUTWE2, RR_LUTWE2_RTXBW, 0x0)
}

/// `rtw8851b_set_channel_rf` (rtw8851b_rfk.c:3782) par
/// `rtw8851b_ctrl_bw_ch` : canal (`_ctrl_ch`), largeur (`_ctrl_bw`), filtre
/// de réception (`_rxbb_bw`).
fn set_channel_rf<H: Host>(host: &mut H, chan: &Channel) -> Result<(), Error> {
    rf_ch_setting(host, chan.channel, true)?;
    rf_ch_setting(host, chan.channel, false)?;
    rf_bw_setting(host, true)?;
    rf_bw_setting(host, false)?;
    set_rxbb_bw(host)
}

// --- Ensemble ----------------------------------------------------------------

/// `rtw8851b_tssi_cont_en` (rtw8851b.c:1706), chemin A.
fn tssi_cont_en<H: Host>(host: &mut H, en: bool) {
    let v = u32::from(!en);
    phy_write32_mask(host, R_P0_TXPW_RSTB, B_P0_TXPW_RSTB_MANON, v);
    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_TRK_EN, v);
}

/// `rtw8851b_adc_en` (rtw8851b.c:1724).
fn adc_en<H: Host>(host: &mut H, en: bool) {
    phy_write32_mask(host, R_ADC_FIFO, B_ADC_FIFO_RST, if en { 0x0 } else { 0xf });
}

/// `rtw8851b_set_channel_help` (rtw8851b.c:1732), entrée ou sortie.
fn set_channel_help<H: Host>(host: &mut H, enter: bool, chan: &Channel) -> Result<(), Error> {
    if enter {
        cfg_ppdu_status(host, false)?;
        tssi_cont_en(host, false);
        adc_en(host, false);
        host.pause(40);
        bb_reset_en(host, chan.band == Band::Band2G, false);
    } else {
        cfg_ppdu_status(host, true)?;
        adc_en(host, true);
        tssi_cont_en(host, true);
        bb_reset_en(host, chan.band == Band::Band2G, true);
    }
    Ok(())
}

/// Règle le canal `chan`, 20 MHz, MAC 0 et PHY 0 (`rtw8851b_set_channel`,
/// rtw8851b.c:1696, encadré par `set_channel_help` comme dans
/// `__rtw89_set_channel`, core.c:576). `gains` vient de
/// [`crate::phy::init_bb`], `efuse` de l'efuse et de
/// [`crate::phy::bb_sethw`].
///
/// Non porté : l'arrêt et la reprise de l'ordonnanceur d'émission (H2C
/// par registres), la puissance d'émission (`set_txpwr`) et les
/// calibrations de changement de bande ; voir NOTES.md.
///
/// # Errors
///
/// [`Error::Absent`] sans carte, [`Error::Timeout`] si le bus SWSI de la
/// radio reste occupé. Une erreur de la radio laisse quand même la sortie
/// de `set_channel_help` se faire.
pub fn set_channel<H: Host>(
    host: &mut H,
    gains: &Gains,
    efuse: &Efuse,
    chan: &Channel,
) -> Result<(), Error> {
    set_channel_help(host, true, chan)?;
    set_channel_mac(host, chan);
    set_channel_bb(host, gains, efuse, chan);
    let rf = set_channel_rf(host, chan);
    set_channel_help(host, false, chan)?;
    rf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_basics() {
        let c = Channel::new(6, Band::Band2G).unwrap();
        assert_eq!((c.freq(), c.subband()), (2437, Subband::Ch2G));
        assert_eq!(Channel::new(14, Band::Band2G).unwrap().freq(), 2484);
        let c = Channel::new(36, Band::Band5G).unwrap();
        assert_eq!((c.freq(), c.subband()), (5180, Subband::Ch5GBand1));
        assert_eq!(
            Channel::new(100, Band::Band5G).unwrap().subband(),
            Subband::Ch5GBand3
        );
        assert_eq!(
            Channel::new(165, Band::Band5G).unwrap().subband(),
            Subband::Ch5GBand4
        );
        assert_eq!(Channel::new(0, Band::Band2G), Err(Error::Unsupported));
        assert_eq!(Channel::new(15, Band::Band2G), Err(Error::Unsupported));
        assert_eq!(Channel::new(14, Band::Band5G), Err(Error::Unsupported));
    }

    #[test]
    fn chan_idx_and_sco() {
        assert_eq!(encode_chan_idx(6, Band::Band2G), 0x06);
        assert_eq!(encode_chan_idx(36, Band::Band5G), 0x20);
        assert_eq!(encode_chan_idx(64, Band::Band5G), 0x2e);
        assert_eq!(encode_chan_idx(100, Band::Band5G), 0x30);
        assert_eq!(encode_chan_idx(140, Band::Band5G), 0x44);
        assert_eq!(encode_chan_idx(165, Band::Band5G), 0x58);
        assert_eq!(sco_mapping(1), 109);
        assert_eq!(sco_mapping(36), 51);
        assert_eq!(sco_mapping(165), 45);
        assert_eq!(sco_mapping(200), 0);
    }

    #[test]
    fn rounding_like_util_h() {
        assert_eq!(s32_div_u32_round_down(-5, 4), (-2, 3));
        assert_eq!(s32_div_u32_round_down(7, 4), (1, 3));
        assert_eq!(s32_div_u32_round_closest(-5, 4), -1);
        assert_eq!(s32_div_u32_round_closest(6, 4), 2);
        // Canal 153 : spur 5760, fc 5765.
        assert_eq!(freq_diff(5760, 5765), -5_000_000);
        let (idx, frac) = s32_div_u32_round_down(-5_000_000, CARRIER_SPACING_312_5);
        assert_eq!((idx, frac), (-16, 0));
        assert_eq!(s32_div_u32_round_down(16, 64), (0, 16));
        let csi = s32_div_u32_round_closest(-5_000_000, CARRIER_SPACING_78_125);
        assert_eq!(csi, -64);
        assert_eq!(s32_div_u32_round_down(csi, MAX_TONE_NUM).1, 1984);
    }

    #[test]
    fn gain_offset_band_maps() {
        assert_eq!(Subband::Ch2G.gain_offset_band_of_ofdm(), 1);
        assert_eq!(Subband::Ch5GBand4.bb_gain_band(), 3);
        assert_eq!(Subband::Ch5GBand3.index(), 3);
    }
}
