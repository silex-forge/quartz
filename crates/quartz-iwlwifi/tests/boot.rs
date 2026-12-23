// SPDX-License-Identifier: BSD-3-Clause
//! Le démarrage du micrologiciel jusqu'à ALIVE, sur l'hôte, contre
//! l'AX211 simulée de `common::ax211`.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod common;

use common::MA_B0;
use common::ax211::{Ax211, BASE, Expected, Fault, attempt, left, start};
use common::fichier::sample;
use quartz_essai::campaign;
use quartz_iwlwifi::boot::{self, ALIVE_STATUS_OK, Failed, Layout, PAGE};
use quartz_iwlwifi::csr::{
    CSR_GP_CNTRL, CSR_RESET, GP_CNTRL_INIT_DONE, RESET_STOP_MASTER, RESET_SW_RESET,
};
use quartz_iwlwifi::ucode::Ucode;
use quartz_iwlwifi::{Dma, Error, Host};

#[test]
fn the_sample_firmware_boots_to_alive_like_linux() {
    let (mut card, file) = Ax211::sample(Fault::None);
    let alive = start(&mut card, &file).unwrap();
    assert_eq!(card.refused, None);
    assert!(card.started);
    assert_eq!(card.checked, 5, "deux LMAC, une UMAC, deux de pagination");
    assert!(alive.ok());
    assert_eq!(
        (alive.status, alive.major, alive.minor),
        (ALIVE_STATUS_OK, 89, 0x1234)
    );
    assert!(alive.iml_done);
    // Les causes ALIVE sont acquittées ; la carte reste en marche.
    assert_eq!(card.int & 1, 0);
    assert_eq!(card.msix & 1, 0);
    assert!(!left(&card));
}

#[test]
fn the_layout_counts_every_page() {
    let file = sample().bytes;
    let ucode = Ucode::parse(&file).unwrap();
    // 14 pages fixes, IML de 4 100 octets (2), 32 tampons, sections de
    // 5 000 (2), 4 096 (1), 13 (1), 4 097 (2), 8 192 (2) octets, puis
    // pour J3 les premiers tampons des 128 commandes (2) et la commande
    // en cours (1).
    assert_eq!(Layout::of(&ucode).unwrap().pages(), 14 + 2 + 32 + 8 + 3);
}

#[test]
fn the_alive_cause_is_seen_in_either_register() {
    for (fault, seen_in) in [
        (Fault::LegacyOnly, (true, false)),
        (Fault::MsixOnly, (false, true)),
        (Fault::None, (true, true)),
    ] {
        let (mut card, file) = Ax211::sample(fault);
        let alive = start(&mut card, &file).unwrap();
        assert!(alive.ok(), "{fault:?}");
        // Où la cause a été vue est dit (le banc réel l'écrit).
        assert_eq!(alive.seen_in, seen_in, "{fault:?}");
    }
}

#[test]
fn a_firmware_that_never_comes_alive_times_out_and_gives_the_card_back() {
    let (mut card, file) = Ax211::sample(Fault::NeverAlive);
    assert_eq!(start(&mut card, &file), Err(Error::Timeout));
    assert!(card.started);
    assert!(left(&card));
    // 100 ms d'IML au plus, puis 2 s d'attente de la cause, et le départ.
    let now = card.card.now();
    assert!((2_000_000..2_200_000).contains(&now), "{now} µs");
}

#[test]
fn an_alive_cause_without_notification_times_out() {
    let (mut card, file) = Ax211::sample(Fault::NoPacket);
    assert_eq!(start(&mut card, &file), Err(Error::Timeout));
    assert!(left(&card));
    assert!(card.card.now() < 4_300_000);
}

#[test]
fn an_image_loader_that_never_ends_is_waited_100_ms_awake_then_passed() {
    let (mut card, file) = Ax211::sample(Fault::NoIml);
    let alive = start(&mut card, &file).unwrap();
    assert!(!alive.iml_done);
    // Linux tient la carte occupée : des pas de 10 µs, sans dormir.
    assert!(
        card.card.time.spun >= 100_000_000,
        "{} ns",
        card.card.time.spun
    );
}

#[test]
fn a_bad_alive_status_is_reported_not_hidden() {
    let (mut card, file) = Ax211::sample(Fault::Status(0xDEAD));
    let alive = start(&mut card, &file).unwrap();
    assert!(!alive.ok());
    assert_eq!(alive.status, 0xDEAD);
}

#[test]
fn notifications_before_alive_are_skipped() {
    for fault in [
        Fault::OtherFirst,
        Fault::InvalidFirst,
        Fault::OtherGroupFirst,
    ] {
        let (mut card, file) = Ax211::sample(fault);
        assert!(start(&mut card, &file).unwrap().ok(), "{fault:?}");
    }
}

#[test]
fn a_buffer_rendered_twice_before_alive_is_refused() {
    // `iwl_pcie_get_rxb` : un tampon déjà rendu n'est plus à la carte.
    let (mut card, file) = Ax211::sample(Fault::SameBufferTwice);
    let before = card.card.now();
    assert_eq!(start(&mut card, &file), Err(Error::Firmware));
    assert!(left(&card));
    // Refusé dès le doublon lu, pas au bout des 2 s d'ALIVE (une attente
    // qui finit sur des tampons sans ALIVE rend aussi `Firmware`).
    assert!(
        card.card.now() - before < 1_500_000,
        "{} µs",
        card.card.now() - before
    );
}

#[test]
fn the_sku_is_read_from_an_alive_long_enough_to_hold_it() {
    let (mut card, file) = Ax211::sample(Fault::None);
    assert_eq!(
        start(&mut card, &file).unwrap().sku_id,
        Some(common::ax211::SKU)
    );
    let (mut card, file) = Ax211::sample(Fault::None);
    card.later = common::ax211::Later::NoSku;
    assert_eq!(start(&mut card, &file).unwrap().sku_id, None);
}

#[test]
fn a_closed_count_is_read_modulo_the_ring_like_linux() {
    let (mut card, file) = Ax211::sample(Fault::Wrapped);
    assert_eq!(start(&mut card, &file), Err(Error::Timeout));
}

#[test]
fn a_descriptor_naming_no_given_buffer_is_refused() {
    for rbid in [0, 33, u16::MAX] {
        let (mut card, file) = Ax211::sample(Fault::Rbid(rbid));
        assert_eq!(start(&mut card, &file), Err(Error::Firmware), "{rbid}");
        assert!(left(&card));
    }
}

#[test]
fn a_frame_longer_than_its_buffer_or_a_short_alive_is_refused() {
    for fault in [
        Fault::Length(0x3FFF),
        Fault::Length(4093),
        Fault::Length(3),
        Fault::Length(0),
        Fault::ShortAlive,
    ] {
        let (mut card, file) = Ax211::sample(fault);
        assert_eq!(start(&mut card, &file), Err(Error::Firmware), "{fault:?}");
    }
    // Juste ce qui tient : 4 092 octets après le mot de longueur.
    let (mut card, file) = Ax211::sample(Fault::Length(4092));
    assert!(start(&mut card, &file).unwrap().ok());
}

#[test]
fn a_dma_part_too_small_is_refused_before_touching_the_card() {
    let file = sample().bytes;
    let pages = Layout::of(&Ucode::parse(&file).unwrap()).unwrap().pages();
    let mut card = Ax211::new(pages - 1, Fault::None);
    assert_eq!(start(&mut card, &file), Err(Error::Memory));
    assert!(card.card.csr_writes.is_empty());
}

#[test]
fn a_dma_part_across_4_gib_is_refused_before_touching_the_card() {
    let (mut card, file) = Ax211::sample(Fault::None);
    card.base = 0x1_0000_0000 - PAGE as u64;
    assert_eq!(start(&mut card, &file), Err(Error::Memory));
    assert!(card.card.csr_writes.is_empty());
    // Juste sous la frontière, elle sert.
    let (mut card, file) = Ax211::sample(Fault::None);
    card.base = 0x1_0000_0000 - card.memory.len() as u64;
    assert!(start(&mut card, &file).unwrap().ok());
}

#[test]
fn a_card_that_vanishes_after_its_launch_is_still_stopped_and_said_not_given_back() {
    // Elle peut encore écrire en mémoire : arrêt de la maîtrise du bus et
    // remise à zéro écrits à l'aveugle, sans lire-modifier-écrire.
    let (mut card, file) = Ax211::sample(Fault::Vanish);
    let writes = card.card.csr_writes.len();
    assert_eq!(
        attempt(&mut card, &file),
        Err(Failed {
            cause: Error::Absent,
            left: Some(Err(Error::Absent)),
        })
    );
    assert!(card.card.gone);
    let after: Vec<_> = card.card.csr_writes[writes..]
        .iter()
        .rev()
        .take(2)
        .copied()
        .collect();
    assert_eq!(
        after,
        [(CSR_RESET, RESET_SW_RESET), (CSR_RESET, RESET_STOP_MASTER)]
    );
}

#[test]
fn a_failed_boot_says_whether_the_card_was_given_back() {
    let (mut card, file) = Ax211::sample(Fault::NeverAlive);
    assert!(matches!(
        attempt(&mut card, &file),
        Err(Failed {
            cause: Error::Timeout,
            left: Some(Ok(_)),
        })
    ));
    // Le départ complet (`ident::leave`), pas l'arrêt à l'aveugle : la MAC
    // est rendue non initialisée.
    assert_eq!(card.card.reg(CSR_GP_CNTRL) & GP_CNTRL_INIT_DONE, 0);
    // Rien n'est touché quand la part DMA est refusée.
    let pages = Layout::of(&Ucode::parse(&file).unwrap()).unwrap().pages();
    let mut card = Ax211::new(pages - 1, Fault::None);
    assert_eq!(
        attempt(&mut card, &file),
        Err(Failed {
            cause: Error::Memory,
            left: None,
        })
    );
}

#[test]
fn a_refused_wait_stops_the_boot_and_the_failed_give_back_is_told() {
    let (mut card, file) = Ax211::sample(Fault::None);
    card.card.refused_from = Some(1000);
    assert_eq!(start(&mut card, &file), Err(Error::Clock));
    // Toute attente refusée : le départ échoue aussi, et le dit.
    let (mut card, file) = Ax211::sample(Fault::None);
    card.card.refused_from = Some(0);
    assert_eq!(
        attempt(&mut card, &file),
        Err(Failed {
            cause: Error::Clock,
            left: Some(Err(Error::Clock)),
        })
    );
}

#[test]
fn the_dma_part_is_wiped_before_anything_is_placed() {
    // Une part reprise par le même pilote relancé garde ce qu'il y avait
    // laissé : le démarrage l'efface d'abord, toute entière.
    // Une page et demie de plus que le plan, que rien d'autre n'écrit.
    let file = sample().bytes;
    let pages = Layout::of(&Ucode::parse(&file).unwrap()).unwrap().pages();
    let mut card = Ax211::new(pages + 2, Fault::None);
    card.memory.truncate((pages + 1) * PAGE + PAGE / 2);
    assert!(start(&mut card, &file).unwrap().ok());
    assert!(card.memory[pages * PAGE..].iter().all(|byte| *byte == 0));
}

#[test]
fn fuzz_a_hostile_card_never_panics_and_never_waits_forever() {
    // Registres tirés au hasard, disparition possible, et une mémoire DMA
    // que la carte griffonne : le démarrage finit, en 6 s au plus.
    struct Hostile<'a> {
        rng: &'a mut quartz_essai::XorShift,
        now: u64,
        memory: Vec<u8>,
    }
    impl Host for Hostile<'_> {
        fn read32(&mut self, _: u32) -> u32 {
            match self.rng.index(8) {
                0 => u32::MAX,
                1 => 0,
                _ => self.rng.next_u64() as u32,
            }
        }
        fn write32(&mut self, _: u32, _: u32) {}
        fn pause(&mut self, microseconds: u32) -> Result<u32, Error> {
            self.now += u64::from(microseconds);
            Ok(microseconds)
        }
    }
    impl Dma for Hostile<'_> {
        fn address(&self) -> u64 {
            BASE
        }
        fn size(&self) -> usize {
            self.memory.len()
        }
        fn store(&mut self, offset: usize, bytes: &[u8]) -> bool {
            self.memory
                .get_mut(offset..offset + bytes.len())
                .map(|slot| slot.copy_from_slice(bytes))
                .is_some()
        }
        fn load(&mut self, offset: usize, bytes: &mut [u8]) -> bool {
            if self.memory.get(offset..offset + bytes.len()).is_none() {
                return false;
            }
            if self.rng.chance(1, 2) {
                self.rng.fill(bytes);
            } else {
                bytes.copy_from_slice(&self.memory[offset..offset + bytes.len()]);
            }
            true
        }
    }
    let file = sample().bytes;
    let ucode = Ucode::parse(&file).unwrap();
    let pages = Layout::of(&ucode).unwrap().pages();
    campaign("iwl-boot", |rng| {
        let mut card = Hostile {
            rng,
            now: 0,
            memory: vec![0; pages * PAGE],
        };
        let _ = boot::start(&mut card, &ucode, MA_B0);
        assert!(card.now <= 6_000_000, "{} µs", card.now);
    });
}

/// Le vrai fichier, s'il est donné (`QUARTZ_IWL_UCODE=<chemin>`) : la
/// carte simulée relit ses 58 sections en place.
#[test]
fn the_real_file_boots_on_the_simulated_card_when_given() {
    let Ok(path) = std::env::var("QUARTZ_IWL_UCODE") else {
        eprintln!("QUARTZ_IWL_UCODE absent : essai sur le vrai fichier sauté");
        return;
    };
    let file = std::fs::read(path).unwrap();
    let ucode = Ucode::parse(&file).unwrap();
    let sections = [
        quartz_iwlwifi::ucode::Part::Lmac,
        quartz_iwlwifi::ucode::Part::Umac,
        quartz_iwlwifi::ucode::Part::Paging,
    ]
    .map(|part| {
        ucode
            .sections(part)
            .map(|section| (section.offset, section.data.to_vec()))
            .collect::<Vec<_>>()
    });
    let total: usize = sections.iter().map(Vec::len).sum();
    let pages = Layout::of(&ucode).unwrap().pages();
    let expected = Expected {
        iml: ucode.iml.to_vec(),
        sections,
    };
    let mut card = Ax211::loading(pages, Fault::None, expected);
    let alive = boot::start(&mut card, &ucode, MA_B0);
    assert_eq!(card.refused, None);
    assert!(alive.unwrap().ok());
    assert_eq!(card.checked, total);
    eprintln!("{total} sections relues, {pages} pages DMA");
}
