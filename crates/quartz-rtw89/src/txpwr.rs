// SPDX-License-Identifier: BSD-3-Clause
// Portage de rtw8851b_set_txpwr, rtw8851b_set_tx_shape,
// rtw8851b_bb_set_tx_shape_dfir, rtw8851b_set_txpwr_ctrl,
// rtw8851b_set_txpwr_ref, rtw8851b_bb_cal_txpwr_ref, rtw8851b_power_trim,
// rtw8851b_thermal_trim, rtw8851b_pa_bias_trim,
// rtw8851b_phycap_parsing_thermal_trim et
// rtw8851b_phycap_parsing_pa_bias_trim (rtw8851b.c) ; de
// rtw89_phy_set_txpwr_byrate_ax, rtw89_phy_set_txpwr_offset_ax,
// rtw89_phy_set_txpwr_limit_ax, rtw89_phy_set_txpwr_limit_ru_ax,
// rtw89_phy_read_txpwr_byrate, rtw89_phy_read_txpwr_limit,
// rtw89_phy_read_txpwr_limit_ru, rtw89_phy_fill_txpwr_limit_20m_ax,
// rtw89_phy_fill_txpwr_limit_ru_20m_ax, rtw89_channel_to_idx et
// rtw89_phy_validate_txpwr_limit_bw (phy.c) ; de
// rtw89_fw_recognize_txpwr_from_elm, rtw89_recognize_regd_from_elm,
// rtw89_regd_entcpy, rtw89_fw_load_txpwr_byrate,
// rtw89_fw_load_txpwr_lmt_2ghz, rtw89_fw_load_txpwr_lmt_5ghz,
// rtw89_fw_load_txpwr_lmt_ru_2ghz, rtw89_fw_load_txpwr_lmt_ru_5ghz,
// rtw89_fw_load_tx_shape_lmt et des *_entry_valid (fw.c) ; de
// rtw89_regd_get, rtw89_get_tx_shape_idx, rtw89_txpwr_entcpy et
// rtw89_phy_txpwr_rf_to_mac (core.h, phy.h) ; de
// rtw89_regd_find_reg_by_name et rtw89_regd_init_hint (regd.c), du pilote
// rtw89 de Linux, sous « GPL-2.0 OR BSD-3-Clause », pris ici sous
// BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! La puissance d'émission de la RTL8851B, comme Linux la règle : tables
//! par débit, limites réglementaires et forme du spectre tirées du fichier
//! du micrologiciel, puis écrites dans les registres de puissance de la
//! MAC (`0xD2C0` et suivants) et dans la bande de base.
//!
//! Les tables ne sont pas copiées : chaque valeur est relue dans le
//! fichier, la dernière entrée qui la donne l'emportant comme quand Linux
//! remplit ses tableaux dans l'ordre.
//!
//! Ordre de Linux :
//! - `rtw89_phy_dm_init` : [`ctrl_init`] (`set_txpwr_ctrl`) puis
//!   [`power_trim`], juste après les calibrations de l'initialisation ;
//! - `__rtw89_set_channel` : [`Power::set`] (`set_txpwr`), juste après
//!   `set_channel` et avant la sortie de `set_channel_help`.
//!
//! Réglementation : le domaine est celui du code de pays de l'efuse, cherché
//! dans l'élément REGD du fichier ([`Regd::find`]) ; un code inconnu (ou
//! `0xFFFF`) donne le domaine mondial `RTW89_WW`, celui que Linux applique
//! tant que cfg80211 lui annonce « 00 ».

use crate::channel::{Band, Channel};
use crate::io;
use crate::phy::{phy_write32_mask, txpwr_write32, write_rf};
use crate::{Error, Host};
use core::fmt;
use quartz_wire::discreet::Bytes;

/// `RTW89_FW_ELEMENT_ID_TXPWR_BYRATE` (fw.h:4468).
pub const ID_TXPWR_BYRATE: u32 = 9;
/// `RTW89_FW_ELEMENT_ID_TXPWR_LMT_2GHZ` (fw.h:4469).
pub const ID_TXPWR_LMT_2GHZ: u32 = 10;
/// `RTW89_FW_ELEMENT_ID_TXPWR_LMT_5GHZ` (fw.h:4470).
pub const ID_TXPWR_LMT_5GHZ: u32 = 11;
/// `RTW89_FW_ELEMENT_ID_TXPWR_LMT_RU_2GHZ` (fw.h:4472).
pub const ID_TXPWR_LMT_RU_2GHZ: u32 = 13;
/// `RTW89_FW_ELEMENT_ID_TXPWR_LMT_RU_5GHZ` (fw.h:4473).
pub const ID_TXPWR_LMT_RU_5GHZ: u32 = 14;
/// `RTW89_FW_ELEMENT_ID_TX_SHAPE_LMT` (fw.h:4475).
pub const ID_TX_SHAPE_LMT: u32 = 16;
/// `RTW89_FW_ELEMENT_ID_REGD` (fw.h:4479).
pub const ID_REGD: u32 = 20;

/// `RTW89_TXPWR_CONF_DFLT_RFE_TYPE` (core.h:5444).
const DFLT_RFE_TYPE: u8 = 0;
/// `RTW89_REGD_MAX_COUNTRY_NUM` (core.h:7101).
const REGD_MAX_COUNTRY_NUM: u32 = 255;

/// `enum rtw89_regulation_type` (core.h:776) : le domaine mondial.
pub const RTW89_WW: u8 = 0;
/// `RTW89_ETSI`.
pub const RTW89_ETSI: u8 = 1;
/// `RTW89_NA`, la règle d'une entrée REGD incomplète.
const RTW89_NA: u8 = 4;
/// `RTW89_UK`, que Linux ramène à l'ETSI (`txpwr_uk_follow_etsi`).
const RTW89_UK: u8 = 14;
/// `RTW89_REGD_NUM`.
const RTW89_REGD_NUM: u8 = 19;

/// `RTW89_BAND_NUM` (bandes 2,4, 5 et 6 GHz).
const BAND_NUM: u8 = 3;
/// `RTW89_BYR_BW_NUM` (20 à 320 MHz).
const BYR_BW_NUM: u8 = 5;
/// `RTW89_2G_BW_NUM`, `RTW89_5G_BW_NUM`.
const BW_NUM_2G: u8 = 2;
const BW_NUM_5G: u8 = 4;
/// `RTW89_2G_CH_NUM`, `RTW89_5G_CH_NUM`.
const CH_NUM_2G: u8 = 14;
const CH_NUM_5G: u8 = 53;
/// `RTW89_NTX_NUM`, `RTW89_BF_NUM`, `RTW89_RU_NUM`, `RTW89_OFDMA_NUM`.
const NTX_NUM: u8 = 2;
const BF_NUM: u8 = 2;
const RU_NUM: u8 = 8;
const OFDMA_NUM: u8 = 2;
/// `RTW89_NSS_NUM`, `RTW89_NSS_HEDCM_NUM`.
const NSS_NUM: u8 = 4;
const NSS_HEDCM_NUM: u8 = 2;
/// `RTW89_RS_LMT_NUM`, `RTW89_RS_TX_SHAPE_NUM`.
const RS_LMT_NUM: u8 = 3;
const RS_TX_SHAPE_NUM: u8 = 2;
/// `NUM_OF_RTW89_REG_6GHZ_POWER`.
const REG_6GHZ_POWER_NUM: u8 = 3;

/// Sections de débit (`enum rtw89_rate_section`, core.h:712).
const RS_CCK: u8 = 0;
const RS_OFDM: u8 = 1;
const RS_MCS: u8 = 2;
const RS_HEDCM: u8 = 3;
const RS_OFFSET: u8 = 4;
/// Nombre de débits de chaque section (`enum rtw89_rate_num`) ;
/// `__RTW89_RATE_MCS_NUM` et `__RTW89_RATE_OFFSET_NUM` bornent les
/// entrées.
const RATE_CCK_NUM: u8 = 4;
const RATE_OFDM_NUM: u8 = 8;
const RATE_MCS_NUM_AX: u8 = 12;
const RATE_MCS_NUM_MAX: u8 = 16;
const RATE_HEDCM_NUM: u8 = 4;
const RATE_OFFSET_NUM_AX: u8 = 5;
const RATE_OFFSET_NUM_MAX: u8 = 8;

/// Taille d'une page de limites (`RTW89_TXPWR_LMT_PAGE_SIZE_AX`) et d'une
/// page de limites RU (`RTW89_TXPWR_LMT_RU_PAGE_SIZE_AX`).
const LMT_PAGE: usize = 40;
const LMT_RU_PAGE: usize = 24;
/// `RTW89_RU_SEC_NUM_AX` : une ligne de `struct rtw89_txpwr_limit_ru_ax`.
const RU_SEC_NUM: usize = 8;

/// `RTW89_SAR_TXPWR_MAC_MAX` (sar.h:10) : aucune source SAR.
const SAR_MAX: i8 = 63;
/// `rtw89_phy_txpwr_dbm_to_mac(S8_MAX)` : aucune contrainte TPE hors
/// 6 GHz.
const TPE_MAX: i8 = 63;

// --- Registres --------------------------------------------------------------

/// `R_AX_PWR_RATE_CTRL` (reg.h:3493), `B_AX_PWR_REF` (reg.h:3495).
const R_AX_PWR_RATE_CTRL: u32 = 0xD200;
const B_AX_PWR_REF: u32 = 0x0FFF_FC00;
/// `R_AX_PWR_RATE_OFST_CTRL` (reg.h:3499) et le champ des cinq décalages.
const R_AX_PWR_RATE_OFST_CTRL: u32 = 0xD204;
const OFST_MASK: u32 = 0x000F_FFFF;
/// `R_AX_PWR_BY_RATE` (reg.h:3547).
const R_AX_PWR_BY_RATE: u32 = 0xD2C0;
/// `R_AX_PWR_LMT` (reg.h:3553).
const R_AX_PWR_LMT: u32 = 0xD2EC;
/// `R_AX_PWR_RU_LMT` (reg.h:3559).
const R_AX_PWR_RU_LMT: u32 = 0xD33C;
/// `R_TXFIR0` (reg.h:9346).
const R_TXFIR0: u32 = 0x2300;
/// `R_DCFO_OPT` (reg.h:9535), `B_TXSHAPE_TRIANGULAR_CFG` (reg.h:9537).
const R_DCFO_OPT: u32 = 0x4494;
const B_TXSHAPE_TRIANGULAR_CFG: u32 = 0x0300_0000;
/// Registre de référence du chemin A (`addr[]` de
/// `rtw8851b_set_txpwr_ref`) et ses deux décalages OFDM et CCK.
const TXPWR_REF_A: u32 = 0x5800;
const OFST_OFDM: u32 = 0x4;
const OFST_CCK: u32 = 0x8;
/// `B_DPD_TSSI_CW`, `B_DPD_PWR_CW`, `B_DPD_REF` (reg.h:9892).
const B_DPD_TSSI_CW: u32 = 0x07FC_0000;
const B_DPD_PWR_CW: u32 = 0x0003_FE00;
const B_DPD_REF: u32 = 0x0000_01FF;
/// `RR_TM2`, `RR_TM2_OFF` (reg.h:8662).
const RR_TM2: u32 = 0x43;
const RR_TM2_OFF: u32 = 0x000F_0000;
/// `RR_BIASA`, `RR_BIASA_TXA`, `RR_BIASA_TXG` (reg.h:8693).
const RR_BIASA: u32 = 0x60;
const RR_BIASA_TXA: u32 = 0x000F_0000;
const RR_BIASA_TXG: u32 = 0x0000_F000;

/// Filtre numérique CCK (`rtw8851b_bb_set_tx_shape_dfir`) : plat, raide,
/// et celui du canal 14.
const DFIR_FLAT: [u32; 8] = [
    0x023D_23FF,
    0x0029_B354,
    0x000F_C1C8,
    0x00FD_B053,
    0x00F8_6F9A,
    0x06FA_EF92,
    0x00FE_5FCC,
    0x00FF_DFF5,
];
const DFIR_SHARP: [u32; 8] = [
    0x023D_83FF,
    0x002C_636A,
    0x0013_F204,
    0x0000_8090,
    0x00F8_7FB0,
    0x06F9_9F83,
    0x00FD_BFBA,
    0x0000_3FF5,
];
const DFIR_SHARP_14: [u32; 8] = [
    0x023B_13FF,
    0x001C_42DE,
    0x00FD_B0AD,
    0x00F6_0F6E,
    0x00FD_8F92,
    0x0602_D011,
    0x0001_C02C,
    0x00FF_F00A,
];

// --- Éléments du fichier ------------------------------------------------------

/// Taille de l'en-tête d'un élément avant l'union (fw.h:4646) et décalage
/// de son contenu (en-tête et partie fixe de l'union).
const HDR_SIZE: usize = 24;
const CONTENT: usize = 32;
/// `RTW89_FW_ELEMENT_ALIGN`.
const ALIGN: usize = 16;

fn le32(bytes: &[u8], offset: usize) -> Option<u32> {
    let raw: [u8; 4] = bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(raw))
}

fn le16(bytes: &[u8], offset: usize) -> Option<u16> {
    let raw: [u8; 2] = bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_le_bytes(raw))
}

/// Un élément : identifiant, `aid`, les huit octets fixes de l'union et
/// le contenu qui les suit.
struct Element<'a> {
    id: u32,
    aid: u16,
    head: [u8; 8],
    content: &'a [u8],
}

/// L'élément à `at` et le début du suivant ; `None` au bout du fichier ou
/// sur un élément qui le dépasse (même parcours que [`crate::elements`]).
fn element_at(file: &[u8], at: usize) -> Option<(Element<'_>, Option<usize>)> {
    if at.checked_add(HDR_SIZE)? >= file.len() {
        return None;
    }
    let size = usize::try_from(le32(file, at.checked_add(4)?)?).ok()?;
    let content_at = at.checked_add(CONTENT)?;
    let end = content_at.checked_add(size)?;
    let head = file.get(at.checked_add(HDR_SIZE)?..content_at)?;
    let element = Element {
        id: le32(file, at)?,
        aid: le16(file, at.checked_add(12)?)?,
        head: head.try_into().ok()?,
        content: file.get(content_at..end)?,
    };
    Some((element, end.checked_next_multiple_of(ALIGN)))
}

/// Les éléments à partir de `start` (`__rtw89_fw_recognize_elements`).
fn elements(file: &[u8], start: usize) -> impl Iterator<Item = Element<'_>> {
    let mut next = Some(start);
    core::iter::from_fn(move || {
        let (element, after) = element_at(file, next?)?;
        next = after;
        Some(element)
    })
}

/// Une table de puissance du fichier (`struct rtw89_txpwr_conf`) : le
/// type de façade radio visé, la taille d'une entrée et les entrées.
#[derive(Clone, Copy)]
pub struct Conf<'a> {
    rfe_type: u8,
    ent_sz: usize,
    data: &'a [u8],
}

impl fmt::Debug for Conf<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Conf")
            .field("rfe_type", &self.rfe_type)
            .field("ent_sz", &self.ent_sz)
            .field("data", &Bytes(self.data.len()))
            .finish()
    }
}

impl<'a> Conf<'a> {
    /// `struct __rtw89_fw_txpwr_element` : `rsvd0`, `rsvd1`, `rfe_type`,
    /// `ent_sz`, `num_ents`. Plus strict que Linux, qui lit `num_ents`
    /// entrées même au-delà de l'élément : seules les entrées entières de
    /// l'élément sont gardées ; une taille d'entrée nulle (une boucle sans
    /// fin dans Linux) donne une table vide.
    fn parse(element: &Element<'a>) -> Self {
        let [_, _, rfe_type, ent_sz, n0, n1, n2, n3] = element.head;
        let num_ents = usize::try_from(u32::from_le_bytes([n0, n1, n2, n3])).unwrap_or(usize::MAX);
        let ent_sz = usize::from(ent_sz);
        let len = num_ents.saturating_mul(ent_sz).min(element.content.len());
        let len = len.checked_div(ent_sz).unwrap_or(0).saturating_mul(ent_sz);
        Self {
            rfe_type,
            ent_sz: ent_sz.max(1),
            data: element.content.get(..len).unwrap_or(&[]),
        }
    }

    /// Les entrées acceptées, copiées dans `N` octets complétés de zéros
    /// (`rtw89_txpwr_entcpy`) ; une entrée plus longue que `N` dont les
    /// octets de trop ne sont pas nuls est refusée
    /// (`__fw_txpwr_entry_acceptable`).
    fn entries<const N: usize>(&self) -> impl Iterator<Item = [u8; N]> + 'a {
        self.data.chunks_exact(self.ent_sz).filter_map(entry::<N>)
    }

    /// Le type de façade radio que vise la table.
    #[must_use]
    pub const fn rfe_type(&self) -> u8 {
        self.rfe_type
    }

    /// Nombre d'entrées.
    #[must_use]
    pub const fn len(&self) -> usize {
        match self.data.len().checked_div(self.ent_sz) {
            Some(count) => count,
            None => 0,
        }
    }

    /// Vrai sans entrée.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

fn entry<const N: usize>(chunk: &[u8]) -> Option<[u8; N]> {
    let (head, extra) = chunk.split_at(chunk.len().min(N));
    if extra.iter().any(|byte| *byte != 0) {
        return None;
    }
    let mut out = [0; N];
    out.get_mut(..head.len())?.copy_from_slice(head);
    Some(out)
}

/// La table `id` retenue pour la façade `rfe_type`
/// (`rtw89_fw_recognize_txpwr_from_elm`, fw.c:1271) : un élément d'`aid`
/// étranger est sauté ; la dernière table de la façade l'emporte ; sans
/// elle, la dernière table par défaut (`rfe_type` 0).
fn find_conf(file: &[u8], start: usize, id: u32, aid: u16, rfe_type: u8) -> Option<Conf<'_>> {
    let mut chosen: Option<Conf<'_>> = None;
    for element in elements(file, start).filter(|element| element.id == id) {
        if element.aid != 0 && element.aid != aid {
            continue;
        }
        let conf = Conf::parse(&element);
        let default_ok = conf.rfe_type == DFLT_RFE_TYPE
            && chosen.is_none_or(|old| old.rfe_type == DFLT_RFE_TYPE);
        if conf.rfe_type == rfe_type || default_ok {
            chosen = Some(conf);
        }
    }
    chosen
}

/// Les tables de puissance de la RTL8851B tirées du fichier du
/// micrologiciel (`rtw89_load_rfe_data_from_fw`).
#[derive(Debug, Clone, Copy)]
pub struct Tables<'a> {
    byrate: Conf<'a>,
    lmt_2g: Conf<'a>,
    lmt_5g: Conf<'a>,
    lmt_ru_2g: Conf<'a>,
    lmt_ru_5g: Conf<'a>,
    tx_shape: Conf<'a>,
}

impl<'a> Tables<'a> {
    /// Cherche les tables de la façade `rfe_type` dans les éléments qui
    /// commencent à `start` ([`crate::firmware::elements_start`]), pour
    /// l'`aid` 0 comme [`crate::radio::start`].
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] s'il manque une table : Linux refuse alors le
    /// micrologiciel (`RTW89_AX_GEN_DEF_NEEDED_FW_ELEMENTS_RTL8851B`).
    pub fn find(file: &'a [u8], start: usize, rfe_type: u8) -> Result<Self, Error> {
        let find = |id| find_conf(file, start, id, 0, rfe_type).ok_or(Error::Unsupported);
        Ok(Self {
            byrate: find(ID_TXPWR_BYRATE)?,
            lmt_2g: find(ID_TXPWR_LMT_2GHZ)?,
            lmt_5g: find(ID_TXPWR_LMT_5GHZ)?,
            lmt_ru_2g: find(ID_TXPWR_LMT_RU_2GHZ)?,
            lmt_ru_5g: find(ID_TXPWR_LMT_RU_5GHZ)?,
            tx_shape: find(ID_TX_SHAPE_LMT)?,
        })
    }

    /// La table par débit retenue.
    #[must_use]
    pub const fn byrate(&self) -> Conf<'a> {
        self.byrate
    }

    /// `rtw89_phy_read_txpwr_byrate` (phy.c:2498) avant conversion, bande
    /// passante 0 : la valeur que `rtw89_fw_load_txpwr_byrate` laisse dans
    /// `byr[band][0]` pour ce débit.
    fn byrate_rf(&self, band: u8, rs: u8, nss: u8, idx: u8) -> i8 {
        let band = if rs == RS_CCK { 0 } else { band };
        let mut value = 0;
        for [e_band, e_nss, e_rs, shf, len, d0, d1, d2, d3, bw, ofdma] in self.byrate.entries() {
            if !byrate_valid(e_band, e_nss, e_rs, shf, len, bw, ofdma) {
                continue;
            }
            let same = match rs {
                RS_MCS | RS_HEDCM => e_nss == nss && ofdma == 0,
                _ => true,
            };
            if e_band != band || bw != 0 || e_rs != rs || !same {
                continue;
            }
            let Some(at) = idx.checked_sub(shf).filter(|at| *at < len) else {
                continue;
            };
            // `data >>= 8` à chaque débit : au-delà du quatrième, zéro.
            value = [d0, d1, d2, d3]
                .get(usize::from(at))
                .map_or(0, |byte| i8::from_le_bytes([*byte]));
        }
        value
    }

    /// `rtw89_phy_read_txpwr_limit` (phy.c:2573), sans gain d'antenne,
    /// SAR ni contrainte 6 GHz (la RTL8851B n'en a pas) : la limite de la
    /// réglementation, ou la mondiale si elle vaut 0.
    #[allow(clippy::too_many_arguments)] // les arguments de Linux
    fn limit(&self, band: Band, bw: u8, ntx: u8, rs: u8, bf: u8, regd: u8, ch: u8) -> i8 {
        let (conf, bw_num, ch_num) = match band {
            Band::Band2G => (self.lmt_2g, BW_NUM_2G, CH_NUM_2G),
            Band::Band5G => (self.lmt_5g, BW_NUM_5G, CH_NUM_5G),
        };
        if bw >= bw_num {
            return 0;
        }
        let ch_idx = channel_to_idx(band, ch);
        let lookup = |regd: u8| {
            let mut value = 0;
            for [e_bw, nt, e_rs, e_bf, e_regd, e_ch, v] in conf.entries() {
                let valid = e_bw < bw_num
                    && nt < NTX_NUM
                    && e_rs < RS_LMT_NUM
                    && e_bf < BF_NUM
                    && e_regd < RTW89_REGD_NUM
                    && e_ch < ch_num;
                if valid && (e_bw, nt, e_rs, e_bf, e_regd, e_ch) == (bw, ntx, rs, bf, regd, ch_idx)
                {
                    value = i8::from_le_bytes([v]);
                }
            }
            value
        };
        let lmt = match lookup(regd) {
            0 => lookup(RTW89_WW),
            lmt => lmt,
        };
        rf_to_mac(lmt).min(SAR_MAX).min(TPE_MAX)
    }

    /// `rtw89_phy_read_txpwr_limit_ru` (phy.c:2858), même réduction.
    fn limit_ru(&self, band: Band, ru: u8, ntx: u8, regd: u8, ch: u8) -> i8 {
        let (conf, ch_num) = match band {
            Band::Band2G => (self.lmt_ru_2g, CH_NUM_2G),
            Band::Band5G => (self.lmt_ru_5g, CH_NUM_5G),
        };
        let ch_idx = channel_to_idx(band, ch);
        let lookup = |regd: u8| {
            let mut value = 0;
            for [e_ru, nt, e_regd, e_ch, v] in conf.entries() {
                let valid =
                    e_ru < RU_NUM && nt < NTX_NUM && e_regd < RTW89_REGD_NUM && e_ch < ch_num;
                if valid && (e_ru, nt, e_regd, e_ch) == (ru, ntx, regd, ch_idx) {
                    value = i8::from_le_bytes([v]);
                }
            }
            value
        };
        let lmt = match lookup(regd) {
            0 => lookup(RTW89_WW),
            lmt => lmt,
        };
        rf_to_mac(lmt).min(SAR_MAX).min(TPE_MAX)
    }

    /// `rtw89_get_tx_shape_idx` (core.h:9122), table `lmt` (celle que le
    /// fichier fournit), puissance 6 GHz par défaut.
    fn tx_shape(&self, band: u8, rs: u8, regd: u8) -> u8 {
        let mut value = 0;
        for [e_band, e_rs, e_regd, v, reg6] in self.tx_shape.entries() {
            let valid = e_band < BAND_NUM
                && e_rs < RS_TX_SHAPE_NUM
                && e_regd < RTW89_REGD_NUM
                && reg6 < REG_6GHZ_POWER_NUM;
            if valid && (e_band, e_rs, e_regd, reg6) == (band, rs, regd, 0) {
                value = v;
            }
        }
        value
    }
}

/// `fw_txpwr_byrate_entry_valid` (fw.c:12628).
fn byrate_valid(band: u8, nss: u8, rs: u8, shf: u8, len: u8, bw: u8, ofdma: u8) -> bool {
    if band >= BAND_NUM || bw >= BYR_BW_NUM {
        return false;
    }
    let end = u16::from(shf).saturating_add(u16::from(len));
    match rs {
        RS_CCK => end <= u16::from(RATE_CCK_NUM),
        RS_OFDM => end <= u16::from(RATE_OFDM_NUM),
        RS_MCS => end <= u16::from(RATE_MCS_NUM_MAX) && nss < NSS_NUM && ofdma < OFDMA_NUM,
        RS_HEDCM => end <= u16::from(RATE_HEDCM_NUM) && nss < NSS_HEDCM_NUM && ofdma < OFDMA_NUM,
        RS_OFFSET => end <= u16::from(RATE_OFFSET_NUM_MAX),
        _ => false,
    }
}

/// `rtw89_channel_to_idx` (phy.c:2535), bandes 2,4 et 5 GHz ; un canal
/// inconnu donne 0 comme dans Linux.
fn channel_to_idx(band: Band, ch: u8) -> u8 {
    let idx = match (band, ch) {
        (_, 1..=14) => ch.checked_sub(1),
        (Band::Band5G, 36..=64) => ch.checked_sub(36).map(|d| d / 2),
        (Band::Band5G, 100..=144) => ch.checked_sub(100).and_then(|d| (d / 2).checked_add(15)),
        (Band::Band5G, 149..=177) => ch.checked_sub(149).and_then(|d| (d / 2).checked_add(38)),
        _ => None,
    };
    idx.unwrap_or(0)
}

/// `rtw89_phy_txpwr_rf_to_mac` : facteur RF 2, MAC 1 (rtw8851b.c:2630).
const fn rf_to_mac(value: i8) -> i8 {
    value.wrapping_shr(1)
}

/// Les quatre octets d'un mot de registre de puissance (`FIELD_PREP` de
/// chaque `s8` sur huit bits).
fn pack(bytes: [i8; 4]) -> u32 {
    u32::from_le_bytes(bytes.map(|byte| byte.to_le_bytes()[0]))
}

/// `enum rtw89_band` d'une bande.
const fn band_index(band: Band) -> u8 {
    match band {
        Band::Band2G => 0,
        Band::Band5G => 1,
    }
}

// --- Réglementation -----------------------------------------------------------

/// Le domaine réglementaire de la puissance, par bande
/// (`struct rtw89_regd`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Regd {
    /// Code de pays (« 00 » : mondial).
    pub alpha2: [u8; 2],
    /// Règle des limites en 2,4 GHz (`enum rtw89_regulation_type`).
    pub ghz2: u8,
    /// Règle des limites en 5 GHz.
    pub ghz5: u8,
}

impl Regd {
    /// Le domaine mondial (`rtw89_ww_regd`, regd.c:24).
    pub const WORLD: Self = Self {
        alpha2: *b"00",
        ghz2: RTW89_WW,
        ghz5: RTW89_WW,
    };

    /// Le domaine du code de pays `country` de l'efuse
    /// (`rtw89_regd_init_hint`, regd.c:738) : cherché dans le dernier
    /// élément REGD du fichier (`rtw89_recognize_regd_from_elm`), le
    /// premier pays qui correspond l'emportant
    /// (`rtw89_regd_find_reg_by_name`) ; sinon [`Regd::WORLD`].
    ///
    /// Écart : sans élément REGD, Linux prend sa table `rtw89_regd_map` ;
    /// elle n'est pas portée, et le domaine est alors mondial.
    #[must_use]
    pub fn find(file: &[u8], start: usize, country: [u8; 2]) -> Self {
        let map = elements(file, start)
            .filter(|element| element.id == ID_REGD)
            .filter_map(|element| regd_map(&element))
            .last();
        map.and_then(|(ent_sz, content)| {
            content
                .chunks_exact(ent_sz)
                .map(regd_entry)
                .find(|regd| regd.alpha2 == country)
        })
        .unwrap_or(Self::WORLD)
    }

    /// `rtw89_regd_get` (core.h:9110) : le Royaume-Uni suit l'ETSI, comme
    /// Linux sans réglage ACPI contraire.
    #[must_use]
    pub const fn get(&self, band: Band) -> u8 {
        let regd = match band {
            Band::Band2G => self.ghz2,
            Band::Band5G => self.ghz5,
        };
        if regd == RTW89_UK { RTW89_ETSI } else { regd }
    }
}

/// La table d'un élément REGD (`struct __rtw89_fw_regd_element`) : taille
/// d'une entrée et entrées entières ; `None` si Linux l'ignore (plus de
/// 255 pays) ou si l'entrée est vide.
fn regd_map<'a>(element: &Element<'a>) -> Option<(usize, &'a [u8])> {
    let [_, _, _, ent_sz, n0, n1, n2, n3] = element.head;
    let num_ents = u32::from_le_bytes([n0, n1, n2, n3]);
    if num_ents > REGD_MAX_COUNTRY_NUM || ent_sz == 0 {
        return None;
    }
    let ent_sz = usize::from(ent_sz);
    let len = usize::try_from(num_ents).ok()?.checked_mul(ent_sz)?;
    Some((ent_sz, element.content.get(..len)?))
}

/// `rtw89_regd_entcpy` (fw.c:1422) : règles absentes ou inconnues =
/// `RTW89_NA`.
fn regd_entry(chunk: &[u8]) -> Regd {
    let byte = |at: usize, default: u8| chunk.get(at).copied().unwrap_or(default);
    let rule = |at: usize| match byte(at, RTW89_NA) {
        rule if rule < RTW89_REGD_NUM => rule,
        _ => RTW89_NA,
    };
    Regd {
        alpha2: [byte(0, 0), byte(1, 0)],
        ghz2: rule(2),
        ghz5: rule(3),
    }
}

// --- Écriture ---------------------------------------------------------------

/// Ce qu'il faut pour régler la puissance d'un canal : les tables et le
/// domaine réglementaire.
#[derive(Debug, Clone, Copy)]
pub struct Power<'a> {
    /// Les tables du fichier.
    pub tables: Tables<'a>,
    /// Le domaine réglementaire.
    pub regd: Regd,
}

impl<'a> Power<'a> {
    /// Les tables de la façade `rfe_type` et le domaine du code de pays
    /// `country`, tirés du fichier entier du micrologiciel.
    ///
    /// # Errors
    ///
    /// Celles de [`crate::firmware::elements_start`] ;
    /// [`Error::Unsupported`] sans éléments ou s'il manque une table.
    pub fn new(file: &'a [u8], rfe_type: u8, country: [u8; 2]) -> Result<Self, Error> {
        let start = crate::firmware::elements_start(file)?.ok_or(Error::Unsupported)?;
        Ok(Self {
            tables: Tables::find(file, start, rfe_type)?,
            regd: Regd::find(file, start, country),
        })
    }

    /// Règle la puissance d'émission pour `chan` (`rtw8851b_set_txpwr`,
    /// rtw8851b.c:1932, PHY 0) : par débit, décalages, forme du spectre,
    /// limites, limites RU.
    ///
    /// # Errors
    ///
    /// [`Error::Absent`] sans carte.
    pub fn set<H: Host>(&self, host: &mut H, chan: &Channel) -> Result<(), Error> {
        self.set_byrate(host, chan)?;
        self.set_offset(host, chan)?;
        self.set_tx_shape(host, chan);
        self.set_limit(host, chan)?;
        self.set_limit_ru(host, chan)
    }

    /// `rtw89_phy_set_txpwr_byrate_ax` (phy.c:3072), une chaîne : CCK,
    /// OFDM, MCS et HE DCM du 1SS, quatre débits par mot.
    fn set_byrate<H: Host>(&self, host: &mut H, chan: &Channel) -> Result<(), Error> {
        let band = band_index(chan.band());
        let sections = [
            (RS_CCK, RATE_CCK_NUM),
            (RS_OFDM, RATE_OFDM_NUM),
            (RS_MCS, RATE_MCS_NUM_AX),
            (RS_HEDCM, RATE_HEDCM_NUM),
        ];
        let mut addr = R_AX_PWR_BY_RATE;
        for (rs, num) in sections {
            for first in (0..num).step_by(4) {
                let mut word = [0i8; 4];
                for (slot, idx) in word.iter_mut().zip(first..) {
                    *slot = rf_to_mac(self.tables.byrate_rf(band, rs, 0, idx));
                }
                txpwr_write32(host, addr, pack(word))?;
                addr = addr.saturating_add(4);
            }
        }
        Ok(())
    }

    /// `rtw89_phy_set_txpwr_offset_ax` (phy.c:3129) : cinq décalages de
    /// quatre bits.
    fn set_offset<H: Host>(&self, host: &mut H, chan: &Channel) -> Result<(), Error> {
        let band = band_index(chan.band());
        let mut value = 0u32;
        for idx in 0..RATE_OFFSET_NUM_AX {
            let v = rf_to_mac(self.tables.byrate_rf(band, RS_OFFSET, 0, idx));
            let nibble = u32::from(v.to_le_bytes()[0] & 0xF);
            value |= nibble
                .checked_shl(u32::from(idx).saturating_mul(4))
                .unwrap_or(0);
        }
        io::mask32(host, R_AX_PWR_RATE_OFST_CTRL, OFST_MASK, value)
    }

    /// `rtw8851b_set_tx_shape` (rtw8851b.c:1917).
    fn set_tx_shape<H: Host>(&self, host: &mut H, chan: &Channel) {
        let band = band_index(chan.band());
        let regd = self.regd.get(chan.band());
        let cck = self.tables.tx_shape(band, RS_CCK, regd);
        let ofdm = self.tables.tx_shape(band, RS_OFDM, regd);
        if chan.band() == Band::Band2G {
            set_tx_shape_dfir(host, chan.channel(), cck);
        }
        phy_write32_mask(host, R_DCFO_OPT, B_TXSHAPE_TRIANGULAR_CFG, u32::from(ofdm));
    }

    /// `rtw89_phy_set_txpwr_limit_ax` (phy.c:3157), une chaîne, 20 MHz :
    /// la page `struct rtw89_txpwr_limit_ax` de
    /// `rtw89_phy_fill_txpwr_limit_20m_ax`, le reste à zéro.
    fn set_limit<H: Host>(&self, host: &mut H, chan: &Channel) -> Result<(), Error> {
        let regd = self.regd.get(chan.band());
        let (band, ch) = (chan.band(), chan.channel());
        let mut page = [0i8; LMT_PAGE];
        // cck_20m, cck_40m, ofdm, mcs_20m[0] : (bw, rs), puis non-BF et BF.
        let fields = [(0, RS_CCK), (1, RS_CCK), (0, RS_OFDM), (0, RS_MCS)];
        for (pair, (bw, rs)) in page.chunks_exact_mut(2).zip(fields) {
            for (slot, bf) in pair.iter_mut().zip(0..BF_NUM) {
                *slot = self.tables.limit(band, bw, 0, rs, bf, regd, ch);
            }
        }
        write_page(host, R_AX_PWR_LMT, &page)
    }

    /// `rtw89_phy_set_txpwr_limit_ru_ax` (phy.c:3192), une chaîne, 20 MHz
    /// (`rtw89_phy_fill_txpwr_limit_ru_20m_ax`) : `ru26[0]`, `ru52[0]`,
    /// `ru106[0]`.
    fn set_limit_ru<H: Host>(&self, host: &mut H, chan: &Channel) -> Result<(), Error> {
        let regd = self.regd.get(chan.band());
        let mut page = [0i8; LMT_RU_PAGE];
        for (row, ru) in page.chunks_exact_mut(RU_SEC_NUM).zip(0u8..) {
            if let Some(first) = row.first_mut() {
                *first = self
                    .tables
                    .limit_ru(chan.band(), ru, 0, regd, chan.channel());
            }
        }
        write_page(host, R_AX_PWR_RU_LMT, &page)
    }
}

/// Écrit une page de limites, quatre octets par registre.
fn write_page<H: Host>(host: &mut H, base: u32, page: &[i8]) -> Result<(), Error> {
    let mut addr = base;
    for chunk in page.chunks_exact(4) {
        let word: [i8; 4] = chunk.try_into().map_err(|_| Error::Corrupt)?;
        txpwr_write32(host, addr, pack(word))?;
        addr = addr.saturating_add(4);
    }
    Ok(())
}

/// `rtw8851b_bb_set_tx_shape_dfir` (rtw8851b.c:1866), PHY 0, 2,4 GHz.
fn set_tx_shape_dfir<H: Host>(host: &mut H, ch: u8, shape: u8) {
    let param = match (ch, shape) {
        (14, _) => &DFIR_SHARP_14,
        (_, 0) => &DFIR_FLAT,
        _ => &DFIR_SHARP,
    };
    let mut addr = R_TXFIR0;
    for value in param {
        phy_write32_mask(host, addr, u32::MAX, *value);
        addr = addr.saturating_add(4);
    }
}

/// `rtw8851b_bb_cal_txpwr_ref` (rtw8851b.c:1806) pour la référence `reference`
/// (pas de 0,25 dB).
#[must_use]
pub fn cal_txpwr_ref(reference: i16) -> u32 {
    const TSSI_16DBM_CW: i32 = 0x12c;
    const BASE_CW_0DB: i32 = 0x27;
    let twice = i32::from(reference).saturating_mul(2);
    let pwr_s10_3 = twice.saturating_add(BASE_CW_0DB.saturating_mul(8));
    // u16_get_bits sur la valeur tronquée à 16 bits.
    let raw = u32::from_le_bytes(pwr_s10_3.to_le_bytes()) & 0xFFFF;
    let bb_pwr_cw = raw & 0x7;
    let rf_pwr_cw = ((raw >> 3) & 0x3F).clamp(15, 63);
    let pwr_cw = rf_pwr_cw << 3 | bb_pwr_cw;
    let tssi = TSSI_16DBM_CW.saturating_add(twice).saturating_sub(16 * 8);
    let tssi_ofst_cw = u32::from_le_bytes(tssi.to_le_bytes());
    let reference = u32::from_le_bytes(i32::from(reference).to_le_bytes());
    io::shifted(tssi_ofst_cw, B_DPD_TSSI_CW)
        | io::shifted(pwr_cw, B_DPD_PWR_CW)
        | io::shifted(reference, B_DPD_REF)
}

/// Règle la référence de puissance (`rtw8851b_set_txpwr_ctrl` puis
/// `rtw8851b_set_txpwr_ref`, rtw8851b.c:1834), PHY 0 : `B_AX_PWR_REF` à 0,
/// puis les mots OFDM et CCK du chemin A pour une référence de 0.
///
/// # Errors
///
/// [`Error::Absent`] sans carte.
pub fn ctrl_init<H: Host>(host: &mut H) -> Result<(), Error> {
    io::mask32(host, R_AX_PWR_RATE_CTRL, B_AX_PWR_REF, 0)?;
    let mask = B_DPD_TSSI_CW | B_DPD_PWR_CW | B_DPD_REF;
    let ofdm = cal_txpwr_ref(0);
    phy_write32_mask(host, TXPWR_REF_A.saturating_add(OFST_OFDM), mask, ofdm);
    let cck = cal_txpwr_ref(0);
    phy_write32_mask(host, TXPWR_REF_A.saturating_add(OFST_CCK), mask, cck);
    Ok(())
}

// --- Ajustements de l'efuse ---------------------------------------------------

/// Début de la zone des capacités physiques dans l'efuse
/// (`phycap_addr`, rtw8851b.c:2675).
pub const PHYCAP_ADDR: u32 = 0x580;
/// Octets de cette zone (`phycap_size`).
pub const PHYCAP_SIZE: usize = 128;
/// Octets de l'ajustement thermique et de la polarisation de
/// l'amplificateur (`thm_trim_addr`, `pabias_trim_addr`).
const THERMAL_TRIM: usize = 0x5DF - 0x580;
const PA_BIAS_TRIM: usize = 0x5DE - 0x580;

/// Les ajustements de l'émetteur programmés en usine, chemin A
/// (`struct rtw89_power_trim_info`) ; `0xFF` : non programmé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trim {
    /// Ajustement thermique.
    pub thermal: u8,
    /// Polarisation de l'amplificateur : 2,4 GHz en bas, 5 GHz en haut.
    pub pa_bias: u8,
}

impl Trim {
    /// Rien de programmé.
    pub const NONE: Self = Self {
        thermal: 0xFF,
        pa_bias: 0xFF,
    };

    /// Lit les ajustements dans la zone `phycap`
    /// (`rtw8851b_phycap_parsing_thermal_trim`,
    /// `rtw8851b_phycap_parsing_pa_bias_trim`).
    #[must_use]
    pub fn parse(phycap: &[u8]) -> Self {
        let byte = |at: usize| phycap.get(at).copied().unwrap_or(0xFF);
        Self {
            thermal: byte(THERMAL_TRIM),
            pa_bias: byte(PA_BIAS_TRIM),
        }
    }

    /// Lit la zone des capacités physiques de l'efuse
    /// (`rtw89_read_phycap` par `rtw89_dump_physical_efuse_map`) puis ses
    /// ajustements.
    ///
    /// # Errors
    ///
    /// Celles de [`crate::efuse::read`].
    pub fn read<H: Host>(host: &mut H) -> Result<Self, Error> {
        let mut phycap = [0xFF; PHYCAP_SIZE];
        crate::efuse::read(host, PHYCAP_ADDR, &mut phycap)?;
        Ok(Self::parse(&phycap))
    }
}

/// Applique les ajustements d'usine (`rtw8851b_power_trim`,
/// rtw8851b.c:922) : seuil thermique (`rtw8851b_thermal_trim`) et
/// polarisation de l'amplificateur d'émission (`rtw8851b_pa_bias_trim`),
/// chacun seulement s'il est programmé.
///
/// # Errors
///
/// Celles de [`write_rf`].
pub fn power_trim<H: Host>(host: &mut H, trim: &Trim) -> Result<(), Error> {
    if trim.thermal != 0xFF {
        let raw = trim.thermal;
        let val = (raw & 0x1) << 3 | (raw & 0x1F) >> 1;
        write_rf(host, RR_TM2, RR_TM2_OFF, u32::from(val))?;
    }
    if trim.pa_bias != 0xFF {
        write_rf(host, RR_BIASA, RR_BIASA_TXG, u32::from(trim.pa_bias & 0xF))?;
        write_rf(host, RR_BIASA, RR_BIASA_TXA, u32::from(trim.pa_bias >> 4))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_indexes_like_linux() {
        assert_eq!(channel_to_idx(Band::Band2G, 1), 0);
        assert_eq!(channel_to_idx(Band::Band2G, 14), 13);
        assert_eq!(channel_to_idx(Band::Band5G, 36), 0);
        assert_eq!(channel_to_idx(Band::Band5G, 64), 14);
        assert_eq!(channel_to_idx(Band::Band5G, 100), 15);
        assert_eq!(channel_to_idx(Band::Band5G, 144), 37);
        assert_eq!(channel_to_idx(Band::Band5G, 149), 38);
        assert_eq!(channel_to_idx(Band::Band5G, 165), 46);
        assert_eq!(channel_to_idx(Band::Band5G, 177), 52);
        assert_eq!(channel_to_idx(Band::Band5G, 80), 0);
    }

    #[test]
    fn reference_word_for_zero() {
        // 0x27 << 3 = 0x138 ; TSSI 0x12c - 0x80 = 0xac.
        assert_eq!(cal_txpwr_ref(0), 0xac << 18 | 0x138 << 9);
        assert_eq!(rf_to_mac(-3), -2);
        assert_eq!(rf_to_mac(5), 2);
    }

    #[test]
    fn entries_are_padded_or_refused() {
        assert_eq!(entry::<4>(&[1, 2]), Some([1, 2, 0, 0]));
        assert_eq!(entry::<2>(&[1, 2, 0, 0]), Some([1, 2]));
        assert_eq!(entry::<2>(&[1, 2, 0, 3]), None);
    }
}
