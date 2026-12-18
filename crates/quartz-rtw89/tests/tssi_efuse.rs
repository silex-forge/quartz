//! Données de la TSSI : champs de l'efuse (`rtw8851b_efuse_parsing_tssi`,
//! `rtw8851b_phycap_parsing_tssi`) et table de suivi thermique du
//! fichier du micrologiciel (`rtw89_build_txpwr_trk_tbl_from_elm`).
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use quartz_rtw89::Error;
use quartz_rtw89::efuse::{self, LOGICAL_SIZE, PHYCAP_SIZE};
use quartz_rtw89::tssi::{RTW89_FW_ELEMENT_ID_TXPWR_TRK, Track};

#[test]
fn tssi_fields_come_from_logical_map_and_phycap() {
    let mut logical = vec![0xFF; LOGICAL_SIZE];
    // cck_tssi à 0x210, bw40_tssi à 0x216, bw40_1s_tssi_5g à 0x222.
    logical[0x210..0x216].copy_from_slice(&[1, 2, 3, 4, 5, 0xfe]);
    logical[0x216..0x21b].copy_from_slice(&[10, 11, 12, 13, 14]);
    for i in 0..14 {
        logical[0x222 + i] = 20 + i as u8;
    }
    // rsvd[7] entre les deux : jamais lu.
    logical[0x21b..0x222].fill(0x77);
    logical[0x2d0] = 0x1c;
    let mut phycap = vec![0xFF; PHYCAP_SIZE];
    // 0x5D6 et en descendant : zone phycap à partir de 0x580.
    phycap[0x56] = 0x01;
    phycap[0x55] = 0xff;
    phycap[0x4f] = 0xfd;

    let t = efuse::tssi(&logical, &phycap);
    assert_eq!(t.thermal, 0x1c);
    assert_eq!(t.cck, [1, 2, 3, 4, 5, -2]);
    assert_eq!(t.mcs[..5], [10, 11, 12, 13, 14]);
    assert_eq!(t.mcs[5], 20);
    assert_eq!(t.mcs[18], 33);
    // Programmée : les 0xFF restent -1.
    assert_eq!(t.trim, [1, -1, -1, -1, -1, -1, -1, -3]);
}

#[test]
fn unprogrammed_trim_is_zero() {
    let logical = vec![0xFF; LOGICAL_SIZE];
    let t = efuse::tssi(&logical, &[0xFF; PHYCAP_SIZE]);
    assert_eq!(t.trim, [0; 8]);
    assert_eq!(t.thermal, 0xff);
    assert_eq!(t.cck, [-1; 6]);
    // Cartes trop courtes : comme vierges.
    let t = efuse::tssi(&[], &[]);
    assert_eq!(t.trim, [0; 8]);
    assert_eq!(t.mcs, [-1; 19]);
}

/// Un élément du fichier : en-tête de 24 octets, `bitmap`, `rsvd`,
/// lignes de 30 octets ; aligné sur 16.
fn element(id: u32, aid: u16, bitmap: u32, rows: &[[i8; 30]], size: Option<u32>) -> Vec<u8> {
    let contents: Vec<u8> = rows.iter().flatten().map(|v| *v as u8).collect();
    let size = size.unwrap_or(contents.len() as u32);
    let mut e = Vec::new();
    e.extend(id.to_le_bytes());
    e.extend(size.to_le_bytes());
    e.extend([0; 4]);
    e.extend(aid.to_le_bytes());
    e.extend([0; 10]);
    e.extend(bitmap.to_le_bytes());
    e.extend([0; 4]);
    e.extend(contents);
    while e.len() % 16 != 0 {
        e.push(0);
    }
    e
}

/// Bandes 2,4 et 5 GHz : types 4 à 15, 3 lignes en 5 GHz, 1 en 2,4 GHz.
const BITMAP: u32 = 0xfff0;

/// 20 lignes, la ligne `r` remplie de `r + base` (signé).
fn rows(base: i8) -> Vec<[i8; 30]> {
    (0..20).map(|r| [base + r as i8; 30]).collect()
}

#[test]
fn track_from_firmware_reads_path_a_rows() {
    let file = element(RTW89_FW_ELEMENT_ID_TXPWR_TRK, 0, BITMAP, &rows(-10), None);
    let t = Track::from_firmware(&file, 0, 0).unwrap().unwrap();
    // 5GB_N (3), 5GB_P (3), puis 5GA_N aux lignes 6 à 8, 5GA_P 9 à 11,
    // 2GB_N 12, 2GB_P 13, 2GA_N 14, 2GA_P 15.
    assert_eq!(t.down_5g, [[-4; 30], [-3; 30], [-2; 30]]);
    assert_eq!(t.up_5g, [[-1; 30], [0; 30], [1; 30]]);
    assert_eq!(t.down_2g, [4; 30]);
    assert_eq!(t.up_2g, [5; 30]);
}

#[test]
fn track_absent_or_foreign_aid_is_none() {
    let other = element(3, 0, 0, &[], Some(0));
    assert_eq!(Track::from_firmware(&other, 0, 0), Ok(None));
    let foreign = element(RTW89_FW_ELEMENT_ID_TXPWR_TRK, 7, BITMAP, &rows(0), None);
    assert_eq!(Track::from_firmware(&foreign, 0, 1), Ok(None));
    assert!(Track::from_firmware(&foreign, 0, 7).unwrap().is_some());
}

#[test]
fn track_last_element_wins() {
    let mut file = element(2, 0, 0, &[], Some(0));
    file.extend(element(
        RTW89_FW_ELEMENT_ID_TXPWR_TRK,
        0,
        BITMAP,
        &rows(0),
        None,
    ));
    file.extend(element(
        RTW89_FW_ELEMENT_ID_TXPWR_TRK,
        0,
        BITMAP,
        &rows(50),
        None,
    ));
    let t = Track::from_firmware(&file, 0, 0).unwrap().unwrap();
    assert_eq!(t.up_2g, [65; 30]);
}

#[test]
fn track_missing_band_or_short_is_corrupt() {
    // Sans les types 2,4 GHz de la chaîne B.
    let file = element(RTW89_FW_ELEMENT_ID_TXPWR_TRK, 0, 0x0cf0, &rows(0), None);
    assert_eq!(Track::from_firmware(&file, 0, 0), Err(Error::Corrupt));
    // Une ligne de moins que ce que dit la carte des types.
    let short = rows(0)[..19].to_vec();
    let file = element(RTW89_FW_ELEMENT_ID_TXPWR_TRK, 0, BITMAP, &short, None);
    assert_eq!(Track::from_firmware(&file, 0, 0), Err(Error::Corrupt));
}

#[test]
fn default_track_matches_linux_table() {
    let t = Track::DEFAULT;
    // _txpwr_track_delta_swingidx_2ga_n : …, -5 ×6, -6 ×3.
    assert_eq!(t.down_2g[..8], [0, 0, 0, 0, -1, -1, -1, -2]);
    assert_eq!(t.down_2g[29], -6);
    assert_eq!(t.up_2g.iter().filter(|v| **v == 0).count(), 17);
    assert_eq!(t.up_5g[2].iter().filter(|v| **v == 2).count(), 20);
    assert_eq!(t.down_5g[2][29], 4);
}
