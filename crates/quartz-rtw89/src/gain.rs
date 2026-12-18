// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Porté de phy.c (union rtw89_phy_bb_gain_arg, rtw89_phy_config_bb_gain_ax,
// rtw89_phy_cfg_bb_gain_error, rtw89_phy_cfg_bb_rpl_ofst,
// rtw89_phy_cfg_bb_gain_bypass, rtw89_phy_cfg_bb_gain_op1db) et de core.h
// (struct rtw89_phy_bb_gain_info, chemin A seul).
//! La table des gains (élément BB_GAIN) : rien n'est écrit dans la puce au
//! chargement ; les valeurs sont gardées dans [`Gains`] et appliquées au
//! réglage du canal.
//!
//! L'adresse d'une ligne se lit comme `union rtw89_phy_bb_gain_arg`
//! (petit-boutiste) : octet 0 = `type` (ou `rxsc_start` aux bits 3 à 0 et
//! `bw` aux bits 7 à 4), octet 1 = `path`, octet 2 = `gain_band`, octet 3 =
//! `cfg_type`.

/// `RTW89_BB_GAIN_BAND_NR` (core.h:7318).
pub const RTW89_BB_GAIN_BAND_NR: usize = 8;
/// `LNA_GAIN_NUM` (core.h:6940).
pub const LNA_GAIN_NUM: usize = 7;
/// `TIA_GAIN_NUM` (core.h:6941).
pub const TIA_GAIN_NUM: usize = 2;
/// `RTW89_BB_RXSC_NUM_40` (core.h:7364).
pub const RTW89_BB_RXSC_NUM_40: usize = 9;
/// `RTW89_BB_RXSC_NUM_80` (core.h:7365).
pub const RTW89_BB_RXSC_NUM_80: usize = 13;
/// `RTW89_BB_RXSC_NUM_160` (core.h:7366).
pub const RTW89_BB_RXSC_NUM_160: usize = 15;
/// `RTW89_BB_RXSC_START_IDX_FULL` (phy.c:1426).
pub const RTW89_BB_RXSC_START_IDX_FULL: u8 = 0;
/// `RTW89_BB_RXSC_START_IDX_20` (phy.c:1427).
pub const RTW89_BB_RXSC_START_IDX_20: u8 = 1;
/// `RTW89_BB_RXSC_START_IDX_20_1` (phy.c:1428).
pub const RTW89_BB_RXSC_START_IDX_20_1: u8 = 5;
/// `RTW89_BB_RXSC_START_IDX_40` (phy.c:1429).
pub const RTW89_BB_RXSC_START_IDX_40: u8 = 9;
/// `RTW89_BB_RXSC_START_IDX_80` (phy.c:1430).
pub const RTW89_BB_RXSC_START_IDX_80: u8 = 13;
/// `RTW89_CHANNEL_WIDTH_20` (core.h:955).
pub const RTW89_CHANNEL_WIDTH_20: u8 = 0;
/// `RTW89_CHANNEL_WIDTH_40` (core.h:956).
pub const RTW89_CHANNEL_WIDTH_40: u8 = 1;
/// `RTW89_CHANNEL_WIDTH_80` (core.h:957).
pub const RTW89_CHANNEL_WIDTH_80: u8 = 2;
/// `RTW89_CHANNEL_WIDTH_160` (core.h:958).
pub const RTW89_CHANNEL_WIDTH_160: u8 = 3;

/// Les gains de la bande de base, chemin A (`rtw89_phy_bb_gain_info`,
/// core.h:7369), indexés par bande de gain
/// (`enum rtw89_phy_bb_gain_band`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gains {
    /// Gain des étages LNA.
    pub lna_gain: [[i8; LNA_GAIN_NUM]; RTW89_BB_GAIN_BAND_NR],
    /// Gain des étages TIA.
    pub tia_gain: [[i8; TIA_GAIN_NUM]; RTW89_BB_GAIN_BAND_NR],
    /// Gain des LNA contournés.
    pub lna_gain_bypass: [[i8; LNA_GAIN_NUM]; RTW89_BB_GAIN_BAND_NR],
    /// Point de compression des LNA.
    pub lna_op1db: [[i8; LNA_GAIN_NUM]; RTW89_BB_GAIN_BAND_NR],
    /// Point de compression TIA0_LNA0 à 6, puis TIA1_LNA6.
    pub tia_lna_op1db: [[i8; LNA_GAIN_NUM + 1]; RTW89_BB_GAIN_BAND_NR],
    /// Décalage RPL en 20 MHz.
    pub rpl_ofst_20: [i8; RTW89_BB_GAIN_BAND_NR],
    /// Décalages RPL en 40 MHz, par sous-canal.
    pub rpl_ofst_40: [[i8; RTW89_BB_RXSC_NUM_40]; RTW89_BB_GAIN_BAND_NR],
    /// Décalages RPL en 80 MHz, par sous-canal.
    pub rpl_ofst_80: [[i8; RTW89_BB_RXSC_NUM_80]; RTW89_BB_GAIN_BAND_NR],
    /// Décalages RPL en 160 MHz, par sous-canal.
    pub rpl_ofst_160: [[i8; RTW89_BB_RXSC_NUM_160]; RTW89_BB_GAIN_BAND_NR],
    /// Lignes que Linux signale (« unknown type », « flow ctrl »…) et
    /// ignore.
    pub ignored: u32,
}

impl Default for Gains {
    fn default() -> Self {
        Self::new()
    }
}

/// L'octet `i` de `data` (`data >>= 8` à chaque tour dans Linux), en s8.
const fn byte(data: u32, i: usize) -> i8 {
    let bytes = data.to_le_bytes();
    let b = match i {
        0 => bytes[0],
        1 => bytes[1],
        2 => bytes[2],
        _ => bytes[3],
    };
    i8::from_ne_bytes([b])
}

/// `slots[first..first + count] = octets de data`, sans sortir du tableau.
fn spread(slots: &mut [i8], first: usize, count: usize, data: u32) {
    for i in 0..count {
        if let Some(slot) = first.checked_add(i).and_then(|at| slots.get_mut(at)) {
            *slot = byte(data, i);
        }
    }
}

impl Gains {
    /// Des gains tous nuls (`kzalloc`).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            lna_gain: [[0; LNA_GAIN_NUM]; RTW89_BB_GAIN_BAND_NR],
            tia_gain: [[0; TIA_GAIN_NUM]; RTW89_BB_GAIN_BAND_NR],
            lna_gain_bypass: [[0; LNA_GAIN_NUM]; RTW89_BB_GAIN_BAND_NR],
            lna_op1db: [[0; LNA_GAIN_NUM]; RTW89_BB_GAIN_BAND_NR],
            tia_lna_op1db: [[0; LNA_GAIN_NUM + 1]; RTW89_BB_GAIN_BAND_NR],
            rpl_ofst_20: [0; RTW89_BB_GAIN_BAND_NR],
            rpl_ofst_40: [[0; RTW89_BB_RXSC_NUM_40]; RTW89_BB_GAIN_BAND_NR],
            rpl_ofst_80: [[0; RTW89_BB_RXSC_NUM_80]; RTW89_BB_GAIN_BAND_NR],
            rpl_ofst_160: [[0; RTW89_BB_RXSC_NUM_160]; RTW89_BB_GAIN_BAND_NR],
            ignored: 0,
        }
    }

    fn ignore(&mut self) {
        self.ignored = self.ignored.saturating_add(1);
    }

    /// Une ligne de la table (`rtw89_phy_config_bb_gain_ax`, phy.c:1577),
    /// pour une puce à un chemin et un type de carte `rfe`.
    pub fn config(&mut self, addr: u32, data: u32, rfe: u8) {
        let [kind, path, gain_band, cfg_type] = addr.to_le_bytes();
        let band = usize::from(gain_band);
        if band >= RTW89_BB_GAIN_BAND_NR {
            return;
        }
        // rf_path_num vaut 1 : seul le chemin A est gardé.
        if path >= 1 {
            return;
        }
        if (0xf9..=0xfe).contains(&addr) {
            self.ignore(); // « bb gain table with flow ctrl »
            return;
        }
        match cfg_type {
            0 => self.cfg_bb_gain_error(kind, band, data),
            1 => self.cfg_bb_rpl_ofst(kind, band, data),
            2 => self.cfg_bb_gain_bypass(kind, band, data),
            3 => self.cfg_bb_gain_op1db(kind, band, data),
            // Type 4 : seulement les cartes rfe >= 50 (eFEM) ; ignoré
            // sans bruit en dessous, signalé au-dessus comme inconnu.
            4 if rfe < 50 => {}
            _ => self.ignore(),
        }
    }

    /// `rtw89_phy_cfg_bb_gain_error` (phy.c:1395).
    fn cfg_bb_gain_error(&mut self, kind: u8, band: usize, data: u32) {
        let (lna, tia) = match (self.lna_gain.get_mut(band), self.tia_gain.get_mut(band)) {
            (Some(lna), Some(tia)) => (lna, tia),
            _ => return,
        };
        match kind {
            0 => spread(lna, 0, 4, data),
            1 => spread(lna, 4, 3, data),
            2 => spread(tia, 0, 2, data),
            _ => self.ignore(),
        }
    }

    /// `rtw89_phy_cfg_bb_rpl_ofst` (phy.c:1434).
    fn cfg_bb_rpl_ofst(&mut self, kind: u8, band: usize, data: u32) {
        let rxsc_start = kind & 0x0f;
        let bw = kind >> 4;
        let full = byte(data, 0);
        match bw {
            RTW89_CHANNEL_WIDTH_20 => {
                if let Some(slot) = self.rpl_ofst_20.get_mut(band) {
                    *slot = full;
                }
            }
            RTW89_CHANNEL_WIDTH_40 => {
                let Some(slots) = self.rpl_ofst_40.get_mut(band) else {
                    return;
                };
                match rxsc_start {
                    RTW89_BB_RXSC_START_IDX_FULL => spread(slots, 0, 1, data),
                    RTW89_BB_RXSC_START_IDX_20 => spread(slots, 1, 2, data),
                    _ => {}
                }
            }
            RTW89_CHANNEL_WIDTH_80 => {
                let Some(slots) = self.rpl_ofst_80.get_mut(band) else {
                    return;
                };
                match rxsc_start {
                    RTW89_BB_RXSC_START_IDX_FULL => spread(slots, 0, 1, data),
                    RTW89_BB_RXSC_START_IDX_20 => spread(slots, 1, 4, data),
                    RTW89_BB_RXSC_START_IDX_40 => spread(slots, 9, 2, data),
                    _ => {}
                }
            }
            RTW89_CHANNEL_WIDTH_160 => {
                let Some(slots) = self.rpl_ofst_160.get_mut(band) else {
                    return;
                };
                match rxsc_start {
                    RTW89_BB_RXSC_START_IDX_FULL => spread(slots, 0, 1, data),
                    RTW89_BB_RXSC_START_IDX_20 => spread(slots, 1, 4, data),
                    RTW89_BB_RXSC_START_IDX_20_1 => spread(slots, 5, 4, data),
                    RTW89_BB_RXSC_START_IDX_40 => spread(slots, 9, 4, data),
                    RTW89_BB_RXSC_START_IDX_80 => spread(slots, 13, 2, data),
                    _ => {}
                }
            }
            _ => self.ignore(),
        }
    }

    /// `rtw89_phy_cfg_bb_gain_bypass` (phy.c:1516).
    fn cfg_bb_gain_bypass(&mut self, kind: u8, band: usize, data: u32) {
        let Some(lna) = self.lna_gain_bypass.get_mut(band) else {
            return;
        };
        match kind {
            0 => spread(lna, 0, 4, data),
            1 => spread(lna, 4, 3, data),
            _ => self.ignore(),
        }
    }

    /// `rtw89_phy_cfg_bb_gain_op1db` (phy.c:1543).
    fn cfg_bb_gain_op1db(&mut self, kind: u8, band: usize, data: u32) {
        let (lna, tia) = match (
            self.lna_op1db.get_mut(band),
            self.tia_lna_op1db.get_mut(band),
        ) {
            (Some(lna), Some(tia)) => (lna, tia),
            _ => return,
        };
        match kind {
            0 => spread(lna, 0, 4, data),
            1 => spread(lna, 4, 3, data),
            2 => spread(tia, 0, 4, data),
            3 => spread(tia, 4, 4, data),
            _ => self.ignore(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn arg(cfg_type: u8, band: u8, path: u8, kind: u8) -> u32 {
        u32::from_le_bytes([kind, path, band, cfg_type])
    }

    #[test]
    fn gain_error_lna_and_tia() {
        let mut g = Gains::new();
        g.config(arg(0, 1, 0, 0), 0x0403_02ff, 2);
        g.config(arg(0, 1, 0, 1), 0xaa07_0605, 2);
        g.config(arg(0, 1, 0, 2), 0x0000_fe09, 2);
        assert_eq!(g.lna_gain[1], [-1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(g.tia_gain[1], [9, -2]);
        assert_eq!(g.ignored, 0);
    }

    #[test]
    fn rpl_offsets_by_width() {
        let mut g = Gains::new();
        g.config(arg(1, 0, 0, 0x00), 0x0000_00f0, 2); // 20 MHz
        g.config(arg(1, 0, 0, 0x10), 0x0000_0011, 2); // 40, plein
        g.config(arg(1, 0, 0, 0x11), 0x0000_2221, 2); // 40, 20 MHz
        g.config(arg(1, 0, 0, 0x29), 0x0000_3231, 2); // 80, 40 MHz
        g.config(arg(1, 0, 0, 0x21), 0x4443_4241, 2); // 80, 20 MHz
        g.config(arg(1, 0, 0, 0x3d), 0x0000_5251, 2); // 160, 80 MHz
        g.config(arg(1, 0, 0, 0x35), 0x6463_6261, 2); // 160, 20 MHz 1
        assert_eq!(g.rpl_ofst_20[0], -16);
        assert_eq!(&g.rpl_ofst_40[0][..3], &[0x11, 0x21, 0x22]);
        assert_eq!(&g.rpl_ofst_80[0][..5], &[0, 0x41, 0x42, 0x43, 0x44]);
        assert_eq!(&g.rpl_ofst_80[0][9..11], &[0x31, 0x32]);
        assert_eq!(&g.rpl_ofst_160[0][13..15], &[0x51, 0x52]);
        assert_eq!(&g.rpl_ofst_160[0][5..9], &[0x61, 0x62, 0x63, 0x64]);
    }

    #[test]
    fn bypass_and_op1db() {
        let mut g = Gains::new();
        g.config(arg(2, 3, 0, 0), 0x0403_0201, 2);
        g.config(arg(2, 3, 0, 1), 0x0007_0605, 2);
        g.config(arg(3, 3, 0, 2), 0x1413_1211, 2);
        g.config(arg(3, 3, 0, 3), 0x1817_1615, 2);
        g.config(arg(3, 3, 0, 1), 0x0027_2625, 2);
        assert_eq!(g.lna_gain_bypass[3], [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(
            g.tia_lna_op1db[3],
            [0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18]
        );
        assert_eq!(&g.lna_op1db[3][4..], &[0x25, 0x26, 0x27]);
    }

    #[test]
    fn skipped_lines() {
        let mut g = Gains::new();
        g.config(arg(0, 8, 0, 0), 0x0101_0101, 2); // bande hors table
        g.config(arg(0, 0, 1, 0), 0x0101_0101, 2); // chemin B
        assert_eq!(g, Gains::new());
        g.config(0xfe, 0, 2); // attente : signalée
        g.config(arg(4, 0, 0, 0), 1, 2); // eFEM, rfe < 50 : muet
        assert_eq!(g.ignored, 1);
        g.config(arg(4, 0, 0, 0), 1, 51); // eFEM, rfe >= 50 : inconnu
        g.config(arg(5, 0, 0, 0), 1, 2);
        g.config(arg(0, 0, 0, 3), 1, 2);
        g.config(arg(1, 0, 0, 0x40), 1, 2);
        assert_eq!(g.ignored, 5);
        assert_eq!(g.lna_gain, Gains::new().lna_gain);
    }
}
