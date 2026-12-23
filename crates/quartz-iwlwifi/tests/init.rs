// SPDX-License-Identifier: BSD-3-Clause
//! L'initialisation après ALIVE (J3), sur l'hôte, contre l'AX211 simulée
//! de `common::ax211` : elle relit chaque TFD comme la carte le lirait,
//! vérifie l'ordre de Linux (PNVM, `INIT_EXTENDED_CFG_CMD`,
//! `NVM_ACCESS_COMPLETE`, `NVM_GET_INFO`), et répond par l'anneau de
//! réception.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod common;

use common::MA_B0;
use common::ax211::{
    Ax211, BASE, Later, MAC, OTP_MAC, booted, initialize as run, left, pnvm, ready, stopped,
    versioned,
};
use common::fichier::sample;
use quartz_essai::campaign;
use quartz_iwlwifi::boot::{self, Layout, PAGE};
use quartz_iwlwifi::init::{self, Pnvm, Step};
use quartz_iwlwifi::ucode::Ucode;
use quartz_iwlwifi::{Dma, Error, Host};

/// Le fichier modèle versionné, lu.
fn versioned_ucode() -> Ucode<'static> {
    Ucode::parse(versioned()).unwrap()
}

/// Le seul essai qui démarre pour de bon avant d'initialiser, sans
/// `booted` : il garde la copie de la carte démarrée honnête.
#[test]
fn the_card_is_initialized_in_linux_order() {
    let (mut card, file) = Ax211::later(Later::None);
    let ready = run(&mut card, &file).unwrap();
    assert_eq!(card.refused, None);
    assert!(card.rung, "sonnette du PNVM");
    let order: Vec<(u8, u8)> = card.commands.iter().map(|(g, c, _, _)| (*g, *c)).collect();
    // Pas de `PHY_CONFIGURATION_CMD` : micrologiciel unifié, radio gf.
    assert_eq!(order, [(0x2, 0x3), (0xC, 0x0), (0xC, 0x2)]);
    let sequences: Vec<u16> = card.commands.iter().map(|(_, _, s, _)| *s).collect();
    assert_eq!(sequences, [0, 1, 2]);
    assert_eq!(ready.pnvm, Pnvm::Answered(0));
    assert_eq!(ready.mac.octets_for_mac_config(), MAC);
    let nvm = ready.nvm;
    assert_eq!(
        (nvm.version, nvm.addresses, nvm.empty_otp),
        (0x0A1D, 2, false)
    );
    assert!(nvm.band_2ghz() && nvm.band_5ghz() && nvm.ht() && nvm.vht() && nvm.he());
    assert_eq!((nvm.tx_chains, nvm.rx_chains, nvm.lar), (3, 3, true));
    assert_eq!(ready.ignored, 0);
    // Le micrologiciel tourne : la carte n'est pas rendue ici.
    assert!(!left(&card));
    // La copie de la carte démarrée une fois fait de même.
    let (copy, again) = common::ax211::ready(Later::None);
    assert_eq!(format!("{:?}", again.unwrap()), format!("{ready:?}"));
    assert_eq!(copy.commands, card.commands);
    assert_eq!(copy.card.now(), card.card.now());
}

#[test]
fn every_buffer_given_back_is_one_the_card_rendered() {
    // Plus de trames que de tampons : la carte ne tourne que si chacun
    // lui est redonné, une seule fois, par paquets de 8.
    let (card, ready) = ready(Later::Spam);
    assert_eq!(card.refused, None);
    let ready = ready.unwrap();
    assert_eq!(card.refused, None);
    assert_eq!(ready.ignored, 300);
    assert!(card.used > 2 * 64, "l'anneau a fait plus de deux tours");
}

#[test]
fn a_zero_sku_skips_the_pnvm_like_linux() {
    let (card, ready) = ready(Later::ZeroSku);
    let ready = ready.unwrap();
    assert_eq!(card.refused, None);
    assert!(!card.rung);
    assert_eq!(ready.pnvm, Pnvm::NotAsked);
}

#[test]
fn an_alive_too_short_for_the_sku_its_version_promises_is_refused() {
    let (card, stopped) = stopped(Later::NoSku);
    assert_eq!(
        (stopped.step, stopped.cause),
        (Step::Alive, Error::Firmware)
    );
    assert!(card.commands.is_empty());
    assert!(left(&card));
    assert!(stopped.left.is_ok());
}

#[test]
fn an_alive_without_sku_is_fine_when_its_version_does_not_promise_one() {
    // Le fichier modèle sans table des versions : l'ALIVE de 80 octets,
    // sans SKU, suffit, et le PNVM n'est pas demandé.
    let file = sample().bytes;
    let pages = Layout::of(&Ucode::parse(&file).unwrap()).unwrap().pages();
    let (mut card, _) = Ax211::later(Later::NoSku);
    card.memory = vec![0xA5; pages * PAGE];
    let ucode = Ucode::parse(&file).unwrap();
    let alive = boot::start(&mut card, &ucode, MA_B0).unwrap();
    assert_eq!(alive.sku_id, None);
    // Sans version, la réponse à `NVM_GET_INFO` attendue est la v3, de
    // 128 octets : la carte en rend 468, refusés.
    let stopped = init::run(&mut card, &ucode, &alive, Some(&pnvm())).unwrap_err();
    assert_eq!(
        (stopped.step, stopped.cause),
        (Step::NvmInfo, Error::Firmware)
    );
    assert!(!card.rung);
}

#[test]
fn each_wait_ends_at_its_linux_deadline() {
    for (later, step, deadline_ms) in [
        (Later::NoPnvm, Step::Pnvm, 250),
        (Later::Mute(0x2, 0x3), Step::InitConfig, 2000),
        (Later::Mute(0xC, 0x0), Step::NvmAccess, 2000),
        (Later::NoInitComplete, Step::InitComplete, 2000),
        (Later::Mute(0xC, 0x2), Step::NvmInfo, 2000),
    ] {
        let (mut card, alive) = booted(later);
        let before = card.card.now();
        let stopped = init::run(&mut card, &versioned_ucode(), &alive, Some(&pnvm())).unwrap_err();
        let waited_ms = (card.card.now() - before) / 1000;
        assert_eq!(
            (stopped.step, stopped.cause),
            (step, Error::Timeout),
            "{later:?}"
        );
        assert!(
            waited_ms >= deadline_ms && waited_ms <= deadline_ms + deadline_ms / 10 + 20,
            "{later:?} : {waited_ms} ms"
        );
        assert!(left(&card), "{later:?}");
        assert_eq!(card.refused, None, "{later:?}");
    }
}

#[test]
fn init_complete_before_the_reply_is_kept() {
    assert!(ready(Later::InitFirst).1.is_ok());
}

#[test]
fn strays_and_lookalikes_are_not_taken_for_the_reply() {
    let ready = ready(Later::Strays).1.unwrap();
    assert_eq!(ready.ignored, 6);
    assert_eq!(ready.mac.octets_for_mac_config(), MAC);
}

#[test]
fn a_reply_of_the_wrong_size_is_refused() {
    for length in [0, 127, 128, 467, 469, 488, 4000] {
        let (card, stopped) = stopped(Later::NvmLength(length));
        assert_eq!(
            (stopped.step, stopped.cause),
            (Step::NvmInfo, Error::Firmware),
            "{length}"
        );
        assert!(left(&card));
    }
}

#[test]
fn a_frame_longer_than_its_buffer_is_refused() {
    let (_, stopped) = stopped(Later::LongReply);
    assert_eq!((stopped.step, stopped.cause), (Step::Pnvm, Error::Firmware));
}

#[test]
fn a_buffer_the_card_does_not_hold_is_refused() {
    let (_, stopped) = stopped(Later::StaleRbid);
    assert_eq!(stopped.cause, Error::Firmware);
}

#[test]
fn a_firmware_error_stops_at_once() {
    let (card, stopped) = stopped(Later::SwError);
    assert_eq!(
        (stopped.step, stopped.cause),
        (Step::InitConfig, Error::Firmware)
    );
    assert_eq!(card.commands.len(), 1);
    assert!(left(&card));
}

#[test]
fn a_card_that_vanishes_is_stopped_blind_and_said_not_given_back() {
    let (_, stopped) = stopped(Later::Vanish);
    assert_eq!(
        (stopped.step, stopped.cause),
        (Step::InitConfig, Error::Absent)
    );
    assert!(stopped.left.is_err());
}

#[test]
fn the_mac_comes_from_the_strap_else_the_otp_else_nowhere() {
    assert_eq!(
        ready(Later::OtpOnly).1.unwrap().mac.octets_for_mac_config(),
        OTP_MAC
    );
    let (card, stopped) = stopped(Later::NoMac);
    assert_eq!(
        (stopped.step, stopped.cause),
        (Step::Address, Error::Firmware)
    );
    assert!(left(&card));
}

#[test]
fn a_bad_alive_is_never_initialized() {
    let (mut card, mut alive) = booted(Later::None);
    alive.status = 0xDEAD;
    let stopped = init::run(&mut card, &versioned_ucode(), &alive, Some(&pnvm())).unwrap_err();
    assert_eq!(
        (stopped.step, stopped.cause),
        (Step::Alive, Error::Firmware)
    );
    assert!(card.commands.is_empty());
}

#[test]
fn fuzz_a_hostile_card_after_alive_never_panics_nor_waits_forever() {
    // Après un vrai ALIVE, des registres et une mémoire griffonnés :
    // l'initialisation finit, en un peu plus de la somme des délais.
    struct Hostile<'a> {
        inner: Ax211,
        rng: &'a mut quartz_essai::XorShift,
    }
    impl Host for Hostile<'_> {
        fn read32(&mut self, offset: u32) -> u32 {
            match self.rng.index(16) {
                0 => u32::MAX,
                1 => self.rng.next_u64() as u32,
                _ => self.inner.read32(offset),
            }
        }
        fn write32(&mut self, offset: u32, value: u32) {
            self.inner.write32(offset, value);
        }
        fn pause(&mut self, microseconds: u32) -> Result<u32, Error> {
            self.inner.pause(microseconds)
        }
    }
    impl Dma for Hostile<'_> {
        fn address(&self) -> u64 {
            BASE
        }
        fn size(&self) -> usize {
            self.inner.size()
        }
        fn store(&mut self, offset: usize, bytes: &[u8]) -> bool {
            self.inner.store(offset, bytes)
        }
        fn load(&mut self, offset: usize, bytes: &mut [u8]) -> bool {
            if !self.inner.load(offset, bytes) {
                return false;
            }
            if self.rng.chance(1, 4) {
                self.rng.fill(bytes);
            }
            true
        }
    }
    let ucode = versioned_ucode();
    campaign("iwl-init", |rng| {
        let (inner, alive) = booted(Later::None);
        let before = inner.card.now();
        let mut card = Hostile { inner, rng };
        let outcome = init::run(&mut card, &ucode, &alive, Some(&pnvm()));
        let waited = card.inner.card.now() - before;
        assert!(waited <= 9_000_000, "{waited} µs");
        // Tout échec rend la carte, ou l'arrête à l'aveugle : remise à zéro
        // écrite dans les deux cas.
        if outcome.is_err() {
            assert!(left(&card.inner), "carte non rendue");
        }
    });
}
