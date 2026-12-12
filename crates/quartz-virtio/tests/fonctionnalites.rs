//! Négociation des fonctionnalités : ce que le pilote n'a pas écrit n'est
//! jamais accepté, quoi qu'offre le périphérique.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use quartz_essai::campaign;
use quartz_virtio::features::{self, Features, NegotiationError};

#[test]
fn modern_device_is_accepted_with_what_the_driver_supports() {
    let offered = Features::from_bits(
        features::VERSION_1 | features::EVENT_IDX | features::INDIRECT_DESC | 0b101,
    );
    let accepted = features::negotiate(offered, Features::from_bits(0b001)).unwrap();
    assert_eq!(
        accepted.bits(),
        features::VERSION_1 | features::EVENT_IDX | 0b001
    );
    assert!(accepted.has(features::EVENT_IDX));
    assert!(!accepted.has(features::INDIRECT_DESC));
}

#[test]
fn indirect_descriptors_and_packed_ring_are_never_accepted() {
    let accepted =
        features::negotiate(Features::from_bits(u64::MAX), Features::from_bits(0)).unwrap();
    assert!(!accepted.has(features::INDIRECT_DESC));
    assert!(!accepted.has(features::RING_PACKED));
    assert_eq!(accepted.bits(), features::SUPPORTED_TRANSPORT);
}

#[test]
fn legacy_device_is_refused() {
    let offered = Features::from_bits(features::EVENT_IDX | 0b11);
    assert_eq!(
        features::negotiate(offered, Features::from_bits(0b11)),
        Err(NegotiationError::Legacy)
    );
}

#[test]
fn a_driver_cannot_want_a_transport_bit() {
    // Les bits 24 à 49 appartiennent au transport : un pilote de
    // périphérique ne peut pas demander par là ce que la file ne sait pas
    // faire.
    for bit in 24..50 {
        assert_eq!(
            features::negotiate(Features::from_bits(u64::MAX), Features::from_bits(1 << bit)),
            Err(NegotiationError::Wanted),
            "bit {bit}"
        );
    }
    for bit in (0..24).chain(50..64) {
        let accepted =
            features::negotiate(Features::from_bits(u64::MAX), Features::from_bits(1 << bit))
                .unwrap();
        assert!(accepted.has(1 << bit), "bit {bit}");
    }
}

#[test]
fn access_platform_is_accepted_when_offered() {
    // Le périphérique derrière une IOMMU l'exige : le refuser serait
    // contourner la traduction.
    let offered = Features::from_bits(features::VERSION_1 | features::ACCESS_PLATFORM);
    let accepted = features::negotiate(offered, Features::from_bits(0)).unwrap();
    assert!(accepted.has(features::ACCESS_PLATFORM));
}

#[test]
fn halves_round_trip() {
    let all = Features::from_halves(0x89AB_CDEF, 0x0123_4567);
    assert_eq!(all.bits(), 0x0123_4567_89AB_CDEF);
    assert_eq!(all.low(), 0x89AB_CDEF);
    assert_eq!(all.high(), 0x0123_4567);
}

#[test]
fn fuzz_negotiation_never_accepts_more_than_offered_and_supported() {
    campaign("fuzz_negotiation", |rng| {
        let offered = rng.next_u64()
            | if rng.chance(3, 4) {
                features::VERSION_1
            } else {
                0
            };
        let wanted = rng.next_u64() & features::DEVICE_BITS;
        match features::negotiate(Features::from_bits(offered), Features::from_bits(wanted)) {
            Ok(accepted) => {
                let bits = accepted.bits();
                assert_eq!(bits & !offered, 0);
                assert_eq!(bits & !(wanted | features::SUPPORTED_TRANSPORT), 0);
                assert_ne!(bits & features::VERSION_1, 0);
                assert_eq!(bits & (features::INDIRECT_DESC | features::RING_PACKED), 0);
                // Tout ce qui est offert, voulu et connu est pris.
                assert_eq!(bits, offered & (wanted | features::SUPPORTED_TRANSPORT));
            }
            Err(error) => {
                assert_eq!(error, NegotiationError::Legacy);
                assert_eq!(offered & features::VERSION_1, 0);
            }
        }
    });
}
