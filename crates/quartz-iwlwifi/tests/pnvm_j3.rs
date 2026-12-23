// SPDX-License-Identifier: BSD-3-Clause
//! Le PNVM donné à la carte (J3), contre l'AX211 simulée : elle lit
//! `iwl_prph_scratch.ctrl_cfg.pnvm_cfg` à la sonnette et, comme la vraie
//! carte au banc du 2026-12-24, s'arrête sur « PNVM data is missing »
//! après `NVM_ACCESS_COMPLETE` quand rien ne lui est donné.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

mod common;

use common::ax211::{
    Ax211, LMAC_LOG, Later, MAC, UMAC_LOG, boot_for_j3, booted, le64, left, pnvm, pnvm_file,
    pnvm_reserve, ready, versioned,
};
use common::fichier::{sample_pnvm, sample_unfragmented};
use common::{GF_A0, MA_B0};
use quartz_iwlwifi::Error;
use quartz_iwlwifi::boot::{self, Layout, PnvmPlan};
use quartz_iwlwifi::init::{self, Pnvm, Refusal, Step};
use quartz_iwlwifi::pnvm as file;
use quartz_iwlwifi::ucode::Ucode;

fn ucode() -> Ucode<'static> {
    Ucode::parse(versioned()).unwrap()
}

#[test]
fn the_sample_file_asks_for_its_pnvm_in_pieces() {
    assert!(ucode().fragmented_pnvm);
    let plain = sample_unfragmented().bytes;
    assert!(!Ucode::parse(&plain).unwrap().fragmented_pnvm);
    // Le tableau des adresses, puis 2 et 1 pages ; bout à bout, 2 pages.
    assert_eq!((pnvm_reserve(true), pnvm_reserve(false)), (4, 2));
}

#[test]
fn a_given_pnvm_lets_the_card_go_on() {
    let (card, outcome) = ready(Later::None);
    assert_eq!(card.refused, None);
    assert_eq!(card.pnvm_loaded, Some(true));
    let ready = outcome.unwrap();
    assert_eq!(ready.pnvm, Pnvm::Answered(0));
    assert_eq!(ready.masked, Some(0));
}

#[test]
fn after_a_good_j3_the_fields_the_firmware_chose_pass_the_filter() {
    // Relecture de b054d21, p5 : l'état du PNVM et les chaînes, choisis
    // par le micrologiciel, ne portent jamais l'adresse jusqu'au journal.
    let (_, outcome) = ready(Later::MacInReady);
    let ready = outcome.unwrap();
    assert_eq!(ready.masked, Some(2));
    assert_eq!(ready.pnvm, Pnvm::Answered(0));
    assert_eq!((ready.nvm.tx_chains, ready.nvm.rx_chains), (0, 3));
    assert_eq!(ready.nvm.version, 0x0A1D);
}

#[test]
fn the_bench_fault_comes_back_when_the_card_finds_no_pnvm() {
    // Le banc du 2026-12-24 : état 0x00050005, puis « PNVM data is
    // missing » (UMAC 0x2010070D, LMAC 0x71) à `NVM_ACCESS_COMPLETE`.
    let (card, outcome) = ready(Later::PnvmIgnored);
    let stopped = outcome.unwrap_err();
    assert_eq!(card.pnvm_loaded, Some(false));
    assert_eq!(stopped.pnvm, Some(0x0005_0005));
    assert_eq!(stopped.step, Step::NvmAccess);
    let Some(Refusal::Fault { lmac, umac, .. }) = stopped.refusal else {
        panic!("{:?}", stopped.refusal);
    };
    assert_eq!(lmac.unwrap().words, LMAC_LOG);
    let umac = umac.unwrap();
    assert_eq!(umac.words, UMAC_LOG);
    assert!(umac.pnvm_missing());
    assert!(left(&card));
}

#[test]
fn without_pnvm_nothing_of_j3_is_tried() {
    // Le SKU demande un PNVM et aucun n'est donné : ni sonnette ni
    // commande, la carte rendue (arrêt propre avant la faute du banc).
    let (mut card, alive) = booted(Later::None);
    let stopped = init::run(&mut card, &ucode(), &alive, None).unwrap_err();
    assert_eq!((stopped.step, stopped.cause), (Step::Pnvm, Error::Pnvm));
    assert!(!card.rung && card.commands.is_empty());
    assert_eq!(card.refused, None);
    assert!(left(&card));
}

#[test]
fn a_part_for_another_sku_is_refused() {
    let (mut card, alive) = booted(Later::None);
    let other_file = sample_pnvm([7, 7, 7]);
    let card_id = file::Card {
        sku: [7, 7, 7],
        hw_rev: MA_B0,
        rf_id: GF_A0,
    };
    let other = file::Pnvm::parse(&other_file, &card_id).unwrap();
    let stopped = init::run(&mut card, &ucode(), &alive, Some(&other)).unwrap_err();
    assert_eq!((stopped.step, stopped.cause), (Step::Pnvm, Error::Pnvm));
    assert!(!card.rung);
}

#[test]
fn a_part_larger_than_its_reserve_is_refused() {
    // Démarrée sans réserve : la partie ne tient pas, rien n'est écrit.
    let (mut card, file) = Ax211::later(Later::None);
    let ucode = Ucode::parse(&file).unwrap();
    let alive = boot::start(&mut card, &ucode, MA_B0).unwrap();
    let stopped = init::run(&mut card, &ucode, &alive, Some(&pnvm())).unwrap_err();
    // Sa propre cause, pas « aucun PNVM pour son SKU » (relecture, q3).
    assert_eq!(
        (stopped.step, stopped.cause),
        (Step::Pnvm, Error::PnvmReserve)
    );
    assert!(!card.rung);
    // `pnvm_cfg` jamais écrit : les réglages ont été effacés au démarrage.
    let context = usize::try_from(card.reg64(0x118) - card.base).unwrap();
    let scratch = usize::try_from(le64(&card.memory, context + 88) - card.base).unwrap();
    assert!(
        card.memory[scratch + 16..scratch + 28]
            .iter()
            .all(|&b| b == 0)
    );
}

#[test]
fn without_the_capability_the_pnvm_goes_in_one_block() {
    let plain = sample_unfragmented().bytes;
    let ucode = Ucode::parse(&plain).unwrap();
    let pages = Layout::of(&ucode)
        .unwrap()
        .with_pnvm(pnvm_reserve(false))
        .unwrap()
        .pages();
    let mut card = Ax211::new(pages, common::ax211::Fault::LegacyOnly);
    card.set_later(Later::None);
    card.fragmented = false;
    let alive = boot_for_j3(&mut card, &ucode).unwrap();
    let ready = init::run(&mut card, &ucode, &alive, Some(&pnvm()));
    assert_eq!(card.refused, None);
    assert_eq!(card.pnvm_loaded, Some(true));
    assert!(ready.is_ok());
}

#[test]
fn one_block_takes_exactly_two_pieces() {
    // `UNFRAGMENTED_PNVM_PAYLOADS_NUMBER` : une seule donnée est refusée.
    let plain = sample_unfragmented().bytes;
    let ucode = Ucode::parse(&plain).unwrap();
    let pages = Layout::of(&ucode).unwrap().with_pnvm(4).unwrap().pages();
    let mut card = Ax211::new(pages, common::ax211::Fault::LegacyOnly);
    card.set_later(Later::None);
    let alive = boot::start_with(&mut card, &ucode, MA_B0, 4).unwrap();
    let mut one = Vec::new();
    let sku: Vec<u8> = common::ax211::SKU
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    for (kind, data) in [
        (64u32, sku),
        (58, vec![0x44, 0, 0x0D, 0x01]),
        (19, vec![1, 0, 0, 0, 9, 9, 9, 9]),
    ] {
        one.extend_from_slice(&kind.to_le_bytes());
        one.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
        one.extend_from_slice(&data);
    }
    let card_id = file::Card {
        sku: common::ax211::SKU,
        hw_rev: MA_B0,
        rf_id: GF_A0,
    };
    let single = file::Pnvm::parse(&one, &card_id).unwrap();
    let stopped = init::run(&mut card, &ucode, &alive, Some(&single)).unwrap_err();
    assert_eq!(
        (stopped.step, stopped.cause),
        (Step::Pnvm, Error::PnvmPieces)
    );
    assert!(!card.rung);
}

#[test]
fn the_sample_pnvm_is_parsed_like_the_real_one() {
    let pnvm = pnvm();
    assert_eq!(pnvm.version, Some(0x9B0C_876B));
    assert_eq!(pnvm.chunks().len(), 2);
    assert!(!pnvm_file().is_empty());
}

/// Un PNVM d'une seule partie, celle de la carte simulée, de `count`
/// morceaux de `len` octets.
fn pieces(count: usize, len: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    let sku: Vec<u8> = common::ax211::SKU
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let mut tlv = |kind: u32, data: &[u8]| {
        bytes.extend_from_slice(&kind.to_le_bytes());
        bytes.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
        bytes.extend_from_slice(data);
        while bytes.len() % 4 != 0 {
            bytes.push(0);
        }
    };
    tlv(64, &sku);
    tlv(58, &[0x44, 0, 0x0D, 0x01]);
    for index in 0..count {
        let mut data = u32::try_from(index).unwrap().to_le_bytes().to_vec();
        data.resize(4 + len, 0x5A);
        tlv(19, &data);
    }
    bytes
}

#[test]
fn a_refused_pnvm_keeps_its_reason() {
    // q2 (relecture de f4da7ed) : un PNVM mal formé n'est pas « absent ».
    let ucode = ucode();
    let mut broken = pnvm_file().to_vec();
    broken.pop();
    let alone = u64::try_from(Layout::of(&ucode).unwrap().pages()).unwrap();
    assert_eq!(
        boot::plan(&ucode, Some(&broken), 512),
        (PnvmPlan::Refused(file::Error::Truncated), Some(alone))
    );
    assert_eq!(
        boot::plan(&ucode, None, 512),
        (PnvmPlan::Absent, Some(alone))
    );
    let (kept, pages) = boot::plan(&ucode, Some(pnvm_file()), 512);
    assert_eq!(kept, PnvmPlan::Kept(pnvm_file(), pnvm_reserve(true)));
    assert_eq!(pages, Some(alone + pnvm_reserve(true) as u64));
}

#[test]
fn a_pnvm_that_would_pass_the_bound_is_set_aside_not_the_firmware() {
    // q4 : 64 morceaux de 2 Kio, 65 pages (le tableau, puis une page par
    // morceau) ; la part passerait la borne avec eux, pas sans eux.
    let ucode = ucode();
    let hostile = pieces(64, 2048);
    assert_eq!(file::Pnvm::largest(&hostile, true).unwrap(), 65);
    let alone = u64::try_from(Layout::of(&ucode).unwrap().pages()).unwrap();
    assert_eq!(
        boot::plan(&ucode, Some(&hostile), alone + 64),
        (PnvmPlan::SetAside(65), Some(alone))
    );
    // À la borne exacte, il est gardé.
    assert_eq!(
        boot::plan(&ucode, Some(&hostile), alone + 65),
        (PnvmPlan::Kept(&hostile, 65), Some(alone + 65))
    );
    // Le micrologiciel seul au-delà de la borne : rien n'est écarté, la
    // part reste trop grande et le service refuse le micrologiciel.
    let (kept, pages) = boot::plan(&ucode, Some(&hostile), alone - 1);
    assert_eq!(kept, PnvmPlan::SetAside(65));
    assert_eq!(pages, Some(alone));
}

#[test]
fn the_sku_written_is_filtered_against_the_address() {
    // q1 : un mot du SKU qui porte la fin de l'adresse ne sort pas.
    let (mut card, _) = booted(Later::None);
    let word = u32::from_be_bytes([0, MAC[3], MAC[4], MAC[5]]);
    assert_eq!(
        init::said_sku(&mut card, [word, 2, 3]),
        ([0, 2, 3], Some(1))
    );
    assert_eq!(init::said_sku(&mut card, [1, 2, 3]), ([1, 2, 3], Some(0)));
    // Aucune adresse lisible : rien n'est vérifié, et c'est dit.
    card.set_later(Later::NoMac);
    assert_eq!(init::said_sku(&mut card, [1, 2, 3]), ([1, 2, 3], None));
}
