//! Le compte des effacements : une passe n'est entière que si chaque tranche est
//! celle attendue ; toute autre la condamne, quoi qu'il suive.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(clippy::arithmetic_side_effects)]

use quartz_igd::takeover::{Cover, SLICE};

/// Trois tranches, la dernière courte.
const WORDS: u64 = SLICE * 2 + 6;
const FIRST: (u64, u64) = (0, SLICE);
const SECOND: (u64, u64) = (SLICE, SLICE);
const LAST: (u64, u64) = (SLICE * 2, 6);

/// Ces tranches, tout relu à zéro ; puis entières, à un mot près, irrégulières.
fn counted(slices: &[(u64, u64)]) -> (u64, u64, u64) {
    let mut cover = Cover::new(WORDS);
    for &(from, count) in slices {
        cover.slice(from, count, count);
    }
    (cover.whole, cover.missed, cover.irregular)
}

#[test]
fn a_whole_pass_is_counted_once_and_the_next_one_starts_afresh() {
    assert_eq!(counted(&[FIRST, SECOND]), (0, 0, 0));
    assert_eq!(counted(&[FIRST, SECOND, LAST]), (1, 0, 0));
    assert_eq!(
        counted(&[FIRST, SECOND, LAST, FIRST, SECOND, LAST]),
        (2, 0, 0)
    );
    let mut cover = Cover::new(WORDS);
    assert!(!cover.open());
    cover.slice(0, SLICE, SLICE);
    assert!(cover.open());
    cover.slice(SLICE, SLICE, SLICE);
    cover.slice(SLICE * 2, 6, 6);
    assert!(!cover.open());
}

#[test]
fn only_a_pass_one_word_short_is_missed() {
    for (lacking, missed) in [(0, 0), (1, 1), (2, 0)] {
        let mut cover = Cover::new(WORDS);
        for _ in 0..2 {
            cover.slice(0, SLICE, SLICE);
            cover.slice(SLICE, SLICE, SLICE - lacking);
            cover.slice(SLICE * 2, 6, 6);
        }
        assert_eq!(
            (cover.whole, cover.missed, cover.irregular),
            (2, 2 * missed, 0)
        );
    }
}

#[test]
fn a_repeated_slice_condemns_the_pass() {
    assert_eq!(counted(&[FIRST, SECOND, SECOND, LAST]), (0, 0, 1));
    // La dernière, une fois la passe finie : une autre passe, qui n'en est pas une.
    assert_eq!(counted(&[FIRST, SECOND, LAST, LAST]), (1, 0, 1));
}

#[test]
fn a_hole_condemns_the_pass_even_when_filled_later() {
    assert_eq!(counted(&[FIRST, LAST]), (0, 0, 1));
    assert_eq!(counted(&[SECOND, LAST]), (0, 0, 1));
    assert_eq!(counted(&[SECOND, FIRST, SECOND, LAST]), (0, 0, 1));
}

#[test]
fn starting_again_at_zero_condemns_the_pass() {
    assert_eq!(counted(&[FIRST, FIRST, SECOND, LAST]), (0, 0, 1));
    assert_eq!(counted(&[FIRST, SECOND, FIRST, SECOND, LAST]), (0, 0, 1));
    // La passe d'après n'en porte rien.
    assert_eq!(
        counted(&[FIRST, FIRST, SECOND, LAST, FIRST, SECOND, LAST]),
        (1, 0, 1)
    );
}

#[test]
fn a_slice_of_the_wrong_length_condemns_the_pass() {
    // Vide, trop courte, trop longue, au-delà de la fin.
    assert_eq!(counted(&[(0, 0), FIRST, SECOND, LAST]), (0, 0, 1));
    assert_eq!(
        counted(&[(0, SLICE - 1), (SLICE - 1, SLICE), (SLICE * 2 - 1, 7)]),
        (0, 0, 1)
    );
    assert_eq!(counted(&[(0, WORDS)]), (0, 0, 1));
    assert_eq!(counted(&[FIRST, SECOND, (SLICE * 2, 7)]), (0, 0, 1));
    assert_eq!(counted(&[(0, u64::MAX)]), (0, 0, 1));
}

#[test]
fn nothing_to_wipe_is_not_a_whole_pass() {
    let mut cover = Cover::new(0);
    cover.slice(0, 0, 0);
    assert_eq!((cover.whole, cover.irregular), (0, 1));
}
