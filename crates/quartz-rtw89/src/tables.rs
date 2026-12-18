// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
// Porté de phy.c (rtw89_phy_sel_headline, rtw89_phy_init_reg) et de phy.h
// (get_phy_headline, get_phy_target, get_phy_compare, get_phy_cond…).
//! Le moteur conditionnel des tables BB et RF.
//!
//! Une table est une suite de paires `(addr, data)`. Elle commence par des
//! **en-têtes** (`addr[31:28] == 0xF`) qui nomment les variantes de carte
//! (`rfe`, `cv`) qu'elle connaît ; le moteur en choisit une. Le corps mêle
//! des lignes de registres et des lignes de condition (`IF`, `ELIF`,
//! `ELSE`, `END`, `CHECK`) ; seules les lignes des branches retenues vont à
//! la fonction de configuration.

use crate::Error;

/// `PHY_HEADLINE_VALID` (phy.h:14) : marque d'une ligne d'en-tête.
pub const PHY_HEADLINE_VALID: u32 = 0xf;
/// `PHY_COND_BRANCH_IF` (phy.h:24).
pub const PHY_COND_BRANCH_IF: u32 = 0x8;
/// `PHY_COND_BRANCH_ELIF` (phy.h:25).
pub const PHY_COND_BRANCH_ELIF: u32 = 0x9;
/// `PHY_COND_BRANCH_ELSE` (phy.h:26).
pub const PHY_COND_BRANCH_ELSE: u32 = 0xa;
/// `PHY_COND_BRANCH_END` (phy.h:27).
pub const PHY_COND_BRANCH_END: u32 = 0xb;
/// `PHY_COND_CHECK` (phy.h:28).
pub const PHY_COND_CHECK: u32 = 0x4;
/// `PHY_COND_DONT_CARE` (phy.h:29) : `rfe` ou `cv` indifférent.
pub const PHY_COND_DONT_CARE: u8 = 0xff;

/// `get_phy_headline` (phy.h:13) : bits 31 à 28.
#[must_use]
pub const fn get_phy_headline(addr: u32) -> u32 {
    addr >> 28
}

/// `get_phy_target` (phy.h:15) : bits 27 à 0.
#[must_use]
pub const fn get_phy_target(addr: u32) -> u32 {
    addr & 0x0fff_ffff
}

/// `get_phy_compare` (phy.h:16) : `rfe` aux bits 23 à 16, `cv` aux bits 7
/// à 0.
#[must_use]
pub const fn get_phy_compare(rfe: u8, cv: u8) -> u32 {
    // Conversions sans perte, écrites à la main : `From` n'est pas `const`.
    ((rfe as u32) << 16) | cv as u32
}

/// `get_phy_cond` (phy.h:19) : bits 31 à 28.
#[must_use]
pub const fn get_phy_cond(addr: u32) -> u32 {
    addr >> 28
}

/// `get_phy_cond_rfe` (phy.h:20) : bits 23 à 16.
#[must_use]
pub const fn get_phy_cond_rfe(addr: u32) -> u8 {
    addr.to_le_bytes()[2]
}

/// `get_phy_cond_cv` (phy.h:22) : bits 7 à 0.
#[must_use]
pub const fn get_phy_cond_cv(addr: u32) -> u8 {
    addr.to_le_bytes()[0]
}

/// L'en-tête retenu (`headline_size`, `headline_idx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Headline {
    /// Nombre de lignes d'en-tête en tête de table.
    pub size: usize,
    /// Rang de l'en-tête retenu (0 sans en-tête).
    pub index: usize,
}

/// Choisit l'en-tête (`rtw89_phy_sel_headline`, phy.c:1733), dans cet
/// ordre : `rfe` et `cv` égaux ; `rfe` égal et `cv` indifférent ; `rfe`
/// égal et le plus grand `cv` ; `rfe` indifférent et le plus grand `cv`.
/// Sans en-tête, le corps commence à la première ligne.
///
/// # Errors
///
/// [`Error::Unsupported`] si aucun en-tête ne convient (Linux : « invalid
/// PHY package »).
pub fn sel_headline<I>(regs: I, rfe: u8, cv: u8) -> Result<Headline, Error>
where
    I: Iterator<Item = (u32, u32)> + Clone,
{
    let size = regs
        .clone()
        .take_while(|&(addr, _)| get_phy_headline(addr) == PHY_HEADLINE_VALID)
        .count();
    if size == 0 {
        return Ok(Headline { size, index: 0 });
    }
    let headlines = || regs.clone().take(size).enumerate();

    // Cas 1 : rfe et cv égaux.
    let compare = get_phy_compare(rfe, cv);
    if let Some((index, _)) = headlines().find(|&(_, (addr, _))| get_phy_target(addr) == compare) {
        return Ok(Headline { size, index });
    }

    // Cas 2 : rfe égal, cv indifférent.
    let compare = get_phy_compare(rfe, PHY_COND_DONT_CARE);
    if let Some((index, _)) = headlines().find(|&(_, (addr, _))| get_phy_target(addr) == compare) {
        return Ok(Headline { size, index });
    }

    // Cas 3 puis 4 : le plus grand cv, rfe égal puis indifférent ; à cv
    // égal, le dernier l'emporte (`>=`). `cv_max` n'est pas remis à zéro
    // entre les deux, comme dans Linux (il vaut encore 0 si le cas 3 n'a
    // rien trouvé).
    let mut cv_max = 0u8;
    for wanted in [rfe, PHY_COND_DONT_CARE] {
        let mut chosen = None;
        for (index, (addr, _)) in headlines() {
            let cv_para = get_phy_cond_cv(addr);
            if get_phy_cond_rfe(addr) == wanted && cv_para >= cv_max {
                cv_max = cv_para;
                chosen = Some(index);
            }
        }
        if let Some(index) = chosen {
            return Ok(Headline { size, index });
        }
    }

    Err(Error::Unsupported)
}

/// Parcourt la table (`rtw89_phy_init_reg`, phy.c:1815) et donne à
/// `config` chaque ligne de registre des branches retenues pour `rfe` et
/// `cv`.
///
/// Les règles de Linux, à la lettre :
/// - `IF` et `ELIF` notent leur cible, sans rien ouvrir ni fermer ;
/// - `CHECK` ouvre le bloc si la dernière cible notée est celle de
///   l'en-tête retenu et qu'aucune branche n'a encore été prise ; si une
///   branche a été prise, il ferme le bloc ;
/// - `ELSE` ferme le bloc ; si aucune branche n'a été prise, la table est
///   **abandonnée** (Linux : « failed to load CR ») ;
/// - `END` rouvre le bloc et oublie la branche prise ;
/// - toute autre ligne (en-tête compris) va à `config` si le bloc est
///   ouvert. Le bloc est ouvert au départ.
///
/// # Errors
///
/// [`Error::Unsupported`] sans en-tête qui convienne ([`sel_headline`]),
/// [`Error::Corrupt`] à l'abandon sur `ELSE` (les lignes d'avant ont été
/// données à `config`, comme dans Linux), ou la première erreur de
/// `config`, qui arrête le parcours.
pub fn init_reg<I, F>(regs: I, rfe: u8, cv: u8, mut config: F) -> Result<(), Error>
where
    I: Iterator<Item = (u32, u32)> + Clone,
    F: FnMut(u32, u32) -> Result<(), Error>,
{
    let headline = sel_headline(regs.clone(), rfe, cv)?;
    // Linux lit `regs[headline_idx]` sans vérifier ; une table vide n'a
    // rien à configurer.
    let Some((first, _)) = regs.clone().nth(headline.index) else {
        return Ok(());
    };
    let cfg_target = get_phy_target(first);

    let mut target = 0;
    let mut is_matched = true;
    let mut target_found = false;
    for (addr, data) in regs.skip(headline.size) {
        match get_phy_cond(addr) {
            PHY_COND_BRANCH_IF | PHY_COND_BRANCH_ELIF => target = get_phy_target(addr),
            PHY_COND_BRANCH_ELSE => {
                is_matched = false;
                if !target_found {
                    return Err(Error::Corrupt);
                }
            }
            PHY_COND_BRANCH_END => {
                is_matched = true;
                target_found = false;
            }
            PHY_COND_CHECK => {
                if target_found {
                    is_matched = false;
                } else if target == cfg_target {
                    is_matched = true;
                    target_found = true;
                } else {
                    is_matched = false;
                    target_found = false;
                }
            }
            _ => {
                if is_matched {
                    config(addr, data)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    const fn head(rfe: u8, cv: u8) -> u32 {
        0xf000_0000 | get_phy_compare(rfe, cv)
    }
    const fn cond(kind: u32, rfe: u8, cv: u8) -> u32 {
        (kind << 28) | get_phy_compare(rfe, cv)
    }
    const CHECK: (u32, u32) = (PHY_COND_CHECK << 28, 0);
    const ELSE: (u32, u32) = (PHY_COND_BRANCH_ELSE << 28, 0);
    const END: (u32, u32) = (PHY_COND_BRANCH_END << 28, 0);

    fn run(table: &[(u32, u32)], rfe: u8, cv: u8) -> Result<Vec<(u32, u32)>, Error> {
        let mut out = Vec::new();
        init_reg(table.iter().copied(), rfe, cv, |a, d| {
            out.push((a, d));
            Ok(())
        })?;
        Ok(out)
    }

    #[test]
    fn helpers_split_the_address() {
        assert_eq!(get_phy_headline(0xf002_0001), 0xf);
        assert_eq!(get_phy_target(0xf002_0001), 0x0002_0001);
        assert_eq!(get_phy_compare(2, 1), 0x0002_0001);
        assert_eq!(get_phy_cond(0x9003_00ff), 9);
        assert_eq!(get_phy_cond_rfe(0x9003_00ff), 3);
        assert_eq!(get_phy_cond_cv(0x9003_00ff), 0xff);
    }

    #[test]
    fn headline_case_1_rfe_and_cv() {
        let t = [
            (head(2, 0xff), 0),
            (head(2, 1), 0),
            (head(2, 3), 0),
            (0x704, 1),
        ];
        assert_eq!(
            sel_headline(t.iter().copied(), 2, 1),
            Ok(Headline { size: 3, index: 1 })
        );
    }

    #[test]
    fn headline_case_2_cv_dont_care() {
        let t = [(head(1, 1), 0), (head(2, 0xff), 0), (head(2, 3), 0)];
        assert_eq!(
            sel_headline(t.iter().copied(), 2, 1),
            Ok(Headline { size: 3, index: 1 })
        );
    }

    #[test]
    fn headline_case_3_highest_cv_last_on_tie() {
        let t = [
            (head(2, 0), 0),
            (head(2, 3), 0),
            (head(0xff, 9), 0),
            (head(2, 3), 0),
            (head(2, 2), 0),
        ];
        assert_eq!(
            sel_headline(t.iter().copied(), 2, 1),
            Ok(Headline { size: 5, index: 3 })
        );
    }

    #[test]
    fn headline_case_4_rfe_dont_care() {
        let t = [
            (head(1, 1), 0),
            (head(0xff, 0), 0),
            (head(0xff, 4), 0),
            (head(3, 9), 0),
        ];
        assert_eq!(
            sel_headline(t.iter().copied(), 2, 1),
            Ok(Headline { size: 4, index: 2 })
        );
    }

    #[test]
    fn headline_none_is_unsupported() {
        let t = [(head(1, 1), 0), (head(3, 0xff), 0)];
        assert_eq!(
            sel_headline(t.iter().copied(), 2, 1),
            Err(Error::Unsupported)
        );
        assert_eq!(run(&t, 2, 1), Err(Error::Unsupported));
    }

    #[test]
    fn no_headline_applies_everything() {
        let t = [(0x704, 1), (0x708, 2)];
        assert_eq!(
            sel_headline(t.iter().copied(), 2, 1),
            Ok(Headline { size: 0, index: 0 })
        );
        assert_eq!(run(&t, 2, 1), Ok(t.to_vec()));
        assert_eq!(run(&[], 2, 1), Ok(Vec::new()));
    }

    #[test]
    fn headlines_only_configures_nothing() {
        let t = [(head(2, 1), 0)];
        assert_eq!(run(&t, 2, 1), Ok(Vec::new()));
    }

    #[test]
    fn if_branch_taken() {
        let t = [
            (head(1, 0xff), 0),
            (head(2, 0xff), 0),
            (0x10, 0),
            (cond(PHY_COND_BRANCH_IF, 2, 0xff), 0),
            CHECK,
            (0x20, 2),
            (cond(PHY_COND_BRANCH_ELIF, 1, 0xff), 0),
            CHECK,
            (0x30, 1),
            ELSE,
            (0x40, 0),
            END,
            (0x50, 5),
        ];
        assert_eq!(
            run(&t, 2, 1),
            Ok([(0x10, 0), (0x20, 2), (0x50, 5)].to_vec())
        );
    }

    #[test]
    fn elif_branch_taken() {
        let t = [
            (head(1, 0xff), 0),
            (head(2, 0xff), 0),
            (cond(PHY_COND_BRANCH_IF, 1, 0xff), 0),
            CHECK,
            (0x20, 1),
            (cond(PHY_COND_BRANCH_ELIF, 2, 0xff), 0),
            CHECK,
            (0x30, 2),
            ELSE,
            (0x40, 0),
            END,
        ];
        assert_eq!(run(&t, 2, 1), Ok([(0x30, 2)].to_vec()));
    }

    #[test]
    fn else_without_match_abandons_the_table() {
        let t = [
            (head(1, 0xff), 0),
            (head(2, 0xff), 0),
            (0x10, 0),
            (cond(PHY_COND_BRANCH_IF, 1, 0xff), 0),
            CHECK,
            (0x20, 1),
            ELSE,
            (0x40, 0),
            END,
            (0x50, 0),
        ];
        let mut out = Vec::new();
        let r = init_reg(t.iter().copied(), 2, 1, |a, d| {
            out.push((a, d));
            Ok(())
        });
        assert_eq!(r, Err(Error::Corrupt));
        // Ce qui précède l'abandon a été écrit, comme dans Linux.
        assert_eq!(out, [(0x10, 0)].to_vec());
    }

    #[test]
    fn check_after_taken_branch_closes() {
        // Deux CHECK de suite pour la même cible : le second ferme le bloc.
        let t = [
            (head(2, 0xff), 0),
            (cond(PHY_COND_BRANCH_IF, 2, 0xff), 0),
            CHECK,
            (0x20, 0),
            CHECK,
            (0x30, 0),
            END,
            (0x40, 0),
        ];
        assert_eq!(run(&t, 2, 1), Ok([(0x20, 0), (0x40, 0)].to_vec()));
    }

    #[test]
    fn check_without_condition_compares_target_zero() {
        // Sans IF, la cible notée vaut 0 : elle ne correspond pas.
        let t = [(head(2, 0xff), 0), CHECK, (0x20, 0), END, (0x30, 0)];
        assert_eq!(run(&t, 2, 1), Ok([(0x30, 0)].to_vec()));
    }

    #[test]
    fn config_error_stops() {
        let t = [(0x10, 0), (0x20, 0), (0x30, 0)];
        let mut seen = 0;
        let r = init_reg(t.iter().copied(), 2, 1, |a, _| {
            seen += 1;
            if a == 0x20 {
                Err(Error::Timeout)
            } else {
                Ok(())
            }
        });
        assert_eq!(r, Err(Error::Timeout));
        assert_eq!(seen, 2);
    }

    #[test]
    fn headline_cv_selects_the_target() {
        // La cible comparée est celle de l'en-tête retenu, cv compris.
        let t = [
            (head(2, 0), 0),
            (head(2, 1), 0),
            (cond(PHY_COND_BRANCH_IF, 2, 0), 0),
            CHECK,
            (0x20, 0),
            (cond(PHY_COND_BRANCH_ELIF, 2, 1), 0),
            CHECK,
            (0x30, 1),
            END,
        ];
        assert_eq!(run(&t, 2, 1), Ok([(0x30, 1)].to_vec()));
        assert_eq!(run(&t, 2, 0), Ok([(0x20, 0)].to_vec()));
    }
}
