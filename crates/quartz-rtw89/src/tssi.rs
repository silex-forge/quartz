// SPDX-License-Identifier: BSD-3-Clause
// Portage de rtw8851b_rfk.c (rtw8851b_tssi, rtw8851b_tssi_scan,
// rtw8851b_tssi_default_txagc, rtw8851b_wifi_scan_notify, _tssi_set_sys,
// _tssi_ini_txpwr_ctrl_bb, _tssi_ini_txpwr_ctrl_bb_he_tb, _tssi_set_dck,
// _tssi_set_tmeter_tbl, _tssi_set_dac_gain_tbl, _tssi_slope_cal_org,
// _tssi_alignment_default, _tssi_set_tssi_slope, _tssi_set_tssi_track,
// _tssi_set_txagc_offset_mv_avg, _tssi_enable, _tssi_disable,
// _tssi_get_cck_group, _tssi_get_ofdm_group, _tssi_get_trim_group,
// _tssi_get_ofdm_de, _tssi_get_ofdm_trim_de, _tssi_set_efuse_to_de,
// _tssi_alimentk_done), de fw.c (rtw89_build_txpwr_trk_tbl_from_elm) et
// de rtw8851b_table.c (rtw89_8851b_trk_cfg) du pilote rtw89 de Linux, sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Contrôle de la puissance d'émission par la mesure du signal émis
//! (TSSI), chemin A : tables de la bande de base, table du thermomètre et
//! décalages de l'efuse. Rien n'y est attendu : la TSSI ne fait que
//! régler des registres, la puce suit seule la puissance ensuite.

use crate::channel::{Band, Channel, Subband};
use crate::efuse::Tssi;
use crate::elements;
use crate::phy::{phy_write32, phy_write32_mask, s32_bits, write_rf};
use crate::phy_regs::*;
use crate::rfk::{Def, parse};
use crate::rfk_regs::*;
use crate::rfk_tables::*;
use crate::{Error, Host};

/// `DELTA_SWINGIDX_SIZE` (core.h:63) : pas de la table thermique.
pub const DELTA_SWINGIDX_SIZE: usize = 30;
/// Une ligne de la table thermique (`s8 [DELTA_SWINGIDX_SIZE]`).
pub type Delta = [i8; DELTA_SWINGIDX_SIZE];

/// `RTW89_FW_ELEMENT_ID_TXPWR_TRK` (fw.h:4477).
pub const RTW89_FW_ELEMENT_ID_TXPWR_TRK: u32 = 18;
/// `RTW89_DEFAULT_NEEDED_FW_TXPWR_TRK_5GHZ | …_2GHZ` (fw.h:4607) : la
/// RTL8851B a les bandes 2,4 et 5 GHz.
const NEEDED_TYPES: u32 = 0x0000_fff0;
/// `RTW89_FW_TXPWR_TRK_TYPE_5GA_N` (fw.h:4580).
const TYPE_5GA_N: u32 = 6;
/// `RTW89_FW_TXPWR_TRK_TYPE_5GA_P` (fw.h:4581).
const TYPE_5GA_P: u32 = 7;
/// `RTW89_FW_TXPWR_TRK_TYPE_2GA_N` (fw.h:4587).
const TYPE_2GA_N: u32 = 10;
/// `RTW89_FW_TXPWR_TRK_TYPE_2GA_P` (fw.h:4588).
const TYPE_2GA_P: u32 = 11;

/// La table de suivi thermique du chemin A (`struct
/// rtw89_fw_txpwr_track_cfg`, fw.h:4598), réduite à ce que la TSSI lit :
/// écart de puissance par pas de température, au-dessus (`up`) et
/// au-dessous (`down`) de la température d'étalonnage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Track {
    /// `delta[RTW89_FW_TXPWR_TRK_TYPE_2GA_P][0]`.
    pub up_2g: Delta,
    /// `delta[RTW89_FW_TXPWR_TRK_TYPE_2GA_N][0]`.
    pub down_2g: Delta,
    /// `delta[RTW89_FW_TXPWR_TRK_TYPE_5GA_P]`, par sous-bande 5 GHz
    /// (canaux 36-64, 100-144, 149-177).
    pub up_5g: [Delta; 3],
    /// `delta[RTW89_FW_TXPWR_TRK_TYPE_5GA_N]`.
    pub down_5g: [Delta; 3],
}

impl Track {
    /// `rtw89_8851b_trk_cfg` (rtw8851b_table.c:14870) : la table que
    /// Linux prend quand le fichier du micrologiciel n'en porte pas.
    pub const DEFAULT: Self = Self {
        up_2g: [
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 3, 3, 3, 3, 4,
            4,
        ],
        down_2g: [
            0, 0, 0, 0, -1, -1, -1, -2, -2, -2, -2, -3, -3, -3, -3, -3, -4, -4, -4, -4, -4, -5, -5,
            -5, -5, -5, -5, -6, -6, -6,
        ],
        up_5g: [
            [0; DELTA_SWINGIDX_SIZE],
            [
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0,
            ],
            [
                0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
                2, 2,
            ],
        ],
        down_5g: [
            [
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0,
            ],
            [
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
                1, 1,
            ],
            [
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4,
                4, 4,
            ],
        ],
    };

    /// La table que porte le fichier du micrologiciel `file` (éléments à
    /// partir de `start`), comme `rtw89_build_txpwr_trk_tbl_from_elm`
    /// (fw.c:1324) : un élément dont `aid` n'est ni 0 ni `aid` est ignoré,
    /// le dernier retenu l'emporte. `None` sans élément : Linux prend
    /// alors [`Track::DEFAULT`].
    ///
    /// # Errors
    ///
    /// [`Error::Corrupt`] si un élément retenu n'a pas toutes les tables
    /// des bandes 2,4 et 5 GHz ou dépasse sa taille : Linux refuse alors
    /// le micrologiciel.
    pub fn from_firmware(file: &[u8], start: usize, aid: u16) -> Result<Option<Self>, Error> {
        let mut found = None;
        for element in elements::walk(file, start) {
            if element.id != RTW89_FW_ELEMENT_ID_TXPWR_TRK
                || (element.aid != 0 && element.aid != aid)
            {
                continue;
            }
            found = Some(parse_track(element.body)?);
        }
        Ok(found)
    }

    /// Lignes de la sous-bande : (au-dessus, au-dessous).
    const fn deltas(&self, subband: Subband) -> (&Delta, &Delta) {
        match subband {
            Subband::Ch2G => (&self.up_2g, &self.down_2g),
            Subband::Ch5GBand1 => (&self.up_5g[0], &self.down_5g[0]),
            Subband::Ch5GBand3 => (&self.up_5g[1], &self.down_5g[1]),
            Subband::Ch5GBand4 => (&self.up_5g[2], &self.down_5g[2]),
        }
    }
}

/// Une ligne de `contents` (rangs de 30 octets).
fn row(contents: &[u8], index: usize) -> Option<Delta> {
    let start = index.checked_mul(DELTA_SWINGIDX_SIZE)?;
    let bytes = contents.get(start..start.checked_add(DELTA_SWINGIDX_SIZE)?)?;
    let mut delta = [0; DELTA_SWINGIDX_SIZE];
    for (slot, byte) in delta.iter_mut().zip(bytes) {
        *slot = i8::from_ne_bytes([*byte]);
    }
    Some(delta)
}

/// Corps de l'élément (`u.txpwr_trk` : `bitmap`, `rsvd`, `contents`).
fn parse_track(body: &[u8]) -> Result<Track, Error> {
    let head: [u8; 4] = body
        .get(..4)
        .and_then(|b| b.try_into().ok())
        .ok_or(Error::Corrupt)?;
    let mut bitmap = u32::from_le_bytes(head);
    let contents = body.get(8..).ok_or(Error::Corrupt)?;
    if bitmap & NEEDED_TYPES != NEEDED_TYPES {
        // « needed txpwr trk bitmap %08x but %08x »
        return Err(Error::Corrupt);
    }
    let mut first = [0usize; 16];
    let mut offset = 0usize;
    let mut kind = 0u32;
    while bitmap != 0 {
        if bitmap & 1 != 0 {
            let rows = match kind {
                0..=3 => 4,
                4..=7 => 3,
                8..=15 => 1,
                _ => break,
            };
            if let Some(slot) = usize::try_from(kind).ok().and_then(|k| first.get_mut(k)) {
                *slot = offset;
            }
            offset = offset.saturating_add(rows);
            if offset.saturating_mul(DELTA_SWINGIDX_SIZE) > contents.len() {
                // « unexpected txpwr trk offset %d over size %d »
                return Err(Error::Corrupt);
            }
        }
        kind = kind.saturating_add(1);
        bitmap >>= 1;
    }
    let at = |kind: u32, sub: usize| -> Result<Delta, Error> {
        let base = usize::try_from(kind)
            .ok()
            .and_then(|k| first.get(k))
            .copied()
            .ok_or(Error::Corrupt)?;
        row(contents, base.saturating_add(sub)).ok_or(Error::Corrupt)
    };
    Ok(Track {
        up_2g: at(TYPE_2GA_P, 0)?,
        down_2g: at(TYPE_2GA_N, 0)?,
        up_5g: [at(TYPE_5GA_P, 0)?, at(TYPE_5GA_P, 1)?, at(TYPE_5GA_P, 2)?],
        down_5g: [at(TYPE_5GA_N, 0)?, at(TYPE_5GA_N, 1)?, at(TYPE_5GA_N, 2)?],
    })
}

// --- Registres DE (rtw8851b_rfk.c:106) ---------------------------------------

/// `_TSSI_DE_MASK` (rtw8851b_rfk.c:27).
const TSSI_DE_MASK: u32 = 0x003f_f000;
/// `_tssi_de_cck_long`, `_tssi_de_cck_short`.
const TSSI_DE_CCK: [u32; 2] = [0x5858, 0x5860];
/// `_tssi_de_mcs_20m`, `_40m`, `_80m`, `_80m_80m`, `_5m`, `_10m`.
const TSSI_DE_MCS: [u32; 6] = [0x5838, 0x5840, 0x5848, 0x5850, 0x5828, 0x5830];

// --- Entrées ----------------------------------------------------------------

/// `rtw8851b_tssi` (rtw8851b_rfk.c:3474), PHY 0, sans la notification de
/// coexistence : la TSSI complète du canal, puis mise en marche.
///
/// # Errors
///
/// Celles de [`write_rf`] ; aucune attente.
pub(crate) fn tssi<H: Host>(
    host: &mut H,
    channel: &Channel,
    efuse: &Tssi,
    track: &Track,
) -> Result<(), Error> {
    disable(host);
    // Un seul chemin.
    set_sys(host, channel)?;
    parse(host, &TSSI_INIT_TXPWR_DEFS_A)?; // _tssi_ini_txpwr_ctrl_bb
    parse(host, &TSSI_INIT_TXPWR_HE_TB_DEFS_A)?; // _tssi_ini_txpwr_ctrl_bb_he_tb
    parse(host, &TSSI_DCK_DEFS_A)?; // _tssi_set_dck
    set_tmeter_tbl(host, channel, efuse.thermal, track);
    parse(host, &TSSI_DAC_GAIN_DEFS_A)?; // _tssi_set_dac_gain_tbl
    by_band(host, channel, &TSSI_SLOPE_A_DEFS_2G, &TSSI_SLOPE_A_DEFS_5G)?;
    by_band(host, channel, &TSSI_ALIGN_A_2G_DEFS, &TSSI_ALIGN_A_5G_DEFS)?;
    parse(host, &TSSI_SLOPE_DEFS_A)?; // _tssi_set_tssi_slope
    enable(host)?;
    set_efuse_to_de(host, channel, efuse);
    Ok(())
}

/// `rtw8851b_tssi_scan` (rtw8851b_rfk.c:3504), PHY 0 : la part de la TSSI
/// qui dépend de la bande, faite au changement de bande.
///
/// # Errors
///
/// Celles de [`write_rf`] ; aucune attente.
pub(crate) fn tssi_scan<H: Host>(
    host: &mut H,
    channel: &Channel,
    efuse: &Tssi,
    track: &Track,
) -> Result<(), Error> {
    disable(host);
    set_sys(host, channel)?;
    set_tmeter_tbl(host, channel, efuse.thermal, track);
    by_band(host, channel, &TSSI_SLOPE_A_DEFS_2G, &TSSI_SLOPE_A_DEFS_5G)?;
    by_band(host, channel, &TSSI_ALIGN_A_2G_DEFS, &TSSI_ALIGN_A_5G_DEFS)?;
    enable(host)?;
    set_efuse_to_de(host, channel, efuse);
    Ok(())
}

/// `rtw8851b_wifi_scan_notify` (rtw8851b_rfk.c:3559), soit
/// `rtw8851b_tssi_default_txagc` (3526), PHY 0 : rien au début d'un
/// balayage ; à la fin, décalage de puissance TSSI remis à sa valeur
/// d'origine. `_tssi_alimentk_done` n'écrit rien sur cette puce : aucun
/// alignement n'y est jamais mesuré (`alignment_done` toujours faux).
pub(crate) fn scan_notify<H: Host>(host: &mut H, start: bool) {
    if start {
        return;
    }
    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_OFT, 0xc0);
    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_OFT_EN, 0x0);
    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_OFT_EN, 0x1);
}

// --- Étapes -----------------------------------------------------------------

/// `rtw89_rfk_parser_by_cond(…, band == RTW89_BAND_2G, …)`.
fn by_band<H: Host>(
    host: &mut H,
    channel: &Channel,
    band_2g: &[Def],
    band_5g: &[Def],
) -> Result<(), Error> {
    match channel.band() {
        Band::Band2G => parse(host, band_2g),
        Band::Band5G => parse(host, band_5g),
    }
}

/// `_tssi_set_sys` (rtw8851b_rfk.c:2780).
fn set_sys<H: Host>(host: &mut H, channel: &Channel) -> Result<(), Error> {
    parse(host, &TSSI_SYS_DEFS)?;
    by_band(host, channel, &TSSI_SYS_A_DEFS_2G, &TSSI_SYS_A_DEFS_5G)
}

/// `_tssi_set_tssi_track` puis `_tssi_set_txagc_offset_mv_avg`, et
/// `_tssi_enable` (rtw8851b_rfk.c:2960).
fn enable<H: Host>(host: &mut H) -> Result<(), Error> {
    parse(host, &TSSI_TRACK_DEFS_A)?;
    parse(host, &TSSI_MV_AVG_DEFS_A)?;
    phy_write32_mask(host, R_P0_TSSI_MV_AVG, B_P0_TSSI_MV_CLR, 0x0);
    phy_write32_mask(host, R_P0_TSSI_AVG, B_P0_TSSI_EN, 0x0);
    phy_write32_mask(host, R_P0_TSSI_AVG, B_P0_TSSI_EN, 0x1);
    write_rf(host, RR_TXGA_V1, RR_TXGA_V1_TRK_EN, 0x1)?;

    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_OFT_EN, 0x0);
    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_RFC, 0x3);
    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_OFT, 0xc0);
    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_OFT_EN, 0x0);
    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_OFT_EN, 0x1);
    Ok(())
}

/// `_tssi_disable` (rtw8851b_rfk.c:2979).
fn disable<H: Host>(host: &mut H) {
    phy_write32_mask(host, R_P0_TSSI_AVG, B_P0_TSSI_EN, 0x0);
    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_OFT_EN, 0x0);
    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_OFT_EN, 0x1);
    phy_write32_mask(host, R_P0_TSSI_TRK, B_P0_TSSI_OFT_EN, 0x0);
    phy_write32_mask(host, R_P0_TSSI_MV_AVG, B_P0_TSSI_MV_CLR, 0x1);
}

/// `thm_ofst` de `_tssi_set_tmeter_tbl` : 32 pas au-dessous (`-down`),
/// puis 32 au-dessus (`up`) rangés de 63 à 32, la dernière valeur de
/// chaque ligne répétée au-delà de la table.
fn thermal_offsets(up: &Delta, down: &Delta) -> [i8; 64] {
    let last = DELTA_SWINGIDX_SIZE.saturating_sub(1);
    let at = |delta: &Delta, i: usize| delta.get(i.min(last)).copied().unwrap_or(0);
    let mut ofst = [0i8; 64];
    let (low, high) = ofst.split_at_mut(32);
    for (j, slot) in low.iter_mut().enumerate() {
        *slot = at(down, j).wrapping_neg();
    }
    // j de 63 à 32 prend up[1], up[2]…
    for (k, slot) in high.iter_mut().rev().enumerate() {
        *slot = at(up, k.saturating_add(1));
    }
    ofst
}

/// `_tssi_set_tmeter_tbl` (rtw8851b_rfk.c:2812), chemin A.
fn set_tmeter_tbl<H: Host>(host: &mut H, channel: &Channel, thermal: u8, track: &Track) {
    phy_write32_mask(host, R_P0_TMETER, B_P0_TMETER_DIS, 0x0);
    phy_write32_mask(host, R_P0_TMETER, B_P0_TMETER_TRK, 0x1);

    let words: [u32; 16] = if thermal == 0xff {
        phy_write32_mask(host, R_P0_TMETER, B_P0_TMETER, 32);
        phy_write32_mask(host, R_P0_RFCTM, B_P0_RFCTM_VAL, 32);
        [0; 16]
    } else {
        phy_write32_mask(host, R_P0_TMETER, B_P0_TMETER, u32::from(thermal));
        phy_write32_mask(host, R_P0_RFCTM, B_P0_RFCTM_VAL, u32::from(thermal));
        let (up, down) = track.deltas(channel.subband());
        let ofst = thermal_offsets(up, down);
        let mut words = [0u32; 16];
        // RTW8851B_TSSI_GET_VAL : quatre s8, le premier en poids faible.
        for (word, bytes) in words.iter_mut().zip(ofst.chunks_exact(4)) {
            let mut le = [0u8; 4];
            for (byte, value) in le.iter_mut().zip(bytes) {
                *byte = value.to_ne_bytes()[0];
            }
            *word = u32::from_le_bytes(le);
        }
        words
    };
    for (addr, word) in (R_P0_TSSI_BASE..).step_by(4).zip(words) {
        phy_write32(host, addr, word);
    }
    phy_write32_mask(host, R_P0_RFCTM, R_P0_RFCTM_RDY, 0x1);
    phy_write32_mask(host, R_P0_RFCTM, R_P0_RFCTM_RDY, 0x0);
}

/// Groupe de canaux : un seul, ou la moyenne de deux voisins
/// (`TSSI_EXTRA_GROUP`).
#[derive(Clone, Copy)]
enum Group {
    One(usize),
    Extra(usize),
}

/// `_tssi_get_cck_group` (rtw8851b_rfk.c:2990).
const fn cck_group(ch: u8) -> usize {
    match ch {
        3..=5 => 1,
        6..=8 => 2,
        9..=11 => 3,
        12..=13 => 4,
        14 => 5,
        _ => 0,
    }
}

/// `_tssi_get_ofdm_group` (rtw8851b_rfk.c:3016).
const fn ofdm_group(ch: u8) -> Group {
    match ch {
        3..=5 => Group::One(1),
        6..=8 => Group::One(2),
        9..=11 => Group::One(3),
        12..=14 => Group::One(4),
        36..=40 => Group::One(5),
        41..=43 => Group::Extra(5),
        44..=48 => Group::One(6),
        49..=51 => Group::Extra(6),
        52..=56 => Group::One(7),
        57..=59 => Group::Extra(7),
        60..=64 => Group::One(8),
        100..=104 => Group::One(9),
        105..=107 => Group::Extra(9),
        108..=112 => Group::One(10),
        113..=115 => Group::Extra(10),
        116..=120 => Group::One(11),
        121..=123 => Group::Extra(11),
        124..=128 => Group::One(12),
        129..=131 => Group::Extra(12),
        132..=136 => Group::One(13),
        137..=139 => Group::Extra(13),
        140..=144 => Group::One(14),
        149..=153 => Group::One(15),
        154..=156 => Group::Extra(15),
        157..=161 => Group::One(16),
        162..=164 => Group::Extra(16),
        165..=169 => Group::One(17),
        170..=172 => Group::Extra(17),
        173..=177 => Group::One(18),
        _ => Group::One(0),
    }
}

/// `_tssi_get_trim_group` (rtw8851b_rfk.c:3084) : jamais un groupe
/// double.
const fn trim_group(ch: u8) -> usize {
    match ch {
        9..=14 => 1,
        36..=48 => 2,
        52..=64 => 3,
        100..=112 => 4,
        116..=128 => 5,
        132..=144 => 6,
        149..=177 => 7,
        _ => 0,
    }
}

/// La valeur d'un groupe : seule, ou `(de_1st + de_2nd) / 2` (division
/// de C, vers zéro).
fn de_of(table: &[i8], group: Group) -> i8 {
    let at = |i: usize| i32::from(table.get(i).copied().unwrap_or(0));
    let val = match group {
        Group::One(i) => at(i),
        Group::Extra(i) => at(i).wrapping_add(at(i.saturating_add(1))).wrapping_div(2),
    };
    // La moyenne de deux s8 tient dans un s8.
    i8::try_from(val).unwrap_or(0)
}

/// `_tssi_set_efuse_to_de` (rtw8851b_rfk.c:3180), chemin A.
fn set_efuse_to_de<H: Host>(host: &mut H, channel: &Channel, efuse: &Tssi) {
    let ch = channel.channel();
    // _tssi_get_ofdm_trim_de
    let trim_de = i32::from(de_of(&efuse.trim, Group::One(trim_group(ch))));

    let cck = efuse.cck.get(cck_group(ch)).copied().unwrap_or(0);
    let val = s32_bits(i32::from(cck).wrapping_add(trim_de));
    for addr in TSSI_DE_CCK {
        phy_write32_mask(host, addr, TSSI_DE_MASK, val);
    }

    // _tssi_get_ofdm_de
    let ofdm_de = i32::from(de_of(&efuse.mcs, ofdm_group(ch)));
    let val = s32_bits(ofdm_de.wrapping_add(trim_de));
    for addr in TSSI_DE_MCS {
        phy_write32_mask(host, addr, TSSI_DE_MASK, val);
    }
}
