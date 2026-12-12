//! Zones abîmées : rognées à l'écran, bornées en nombre, jamais moins que
//! ce qui a été demandé.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

mod commun;

use quartz_fb::{Damage, RawRect};

fn raw(x0: i32, y0: i32, x1: i32, y1: i32) -> RawRect {
    RawRect { x0, y0, x1, y1 }
}

fn listed(damage: &Damage) -> Vec<(u32, u32, u32, u32)> {
    damage
        .rects()
        .iter()
        .map(|r| (r.x0(), r.y0(), r.x1(), r.y1()))
        .collect()
}

#[test]
fn a_rectangle_is_clipped_to_the_screen() {
    let mut damage = Damage::new(&commun::geometry(100, 50));
    damage.add(raw(-10, -10, 20, 20));
    damage.add(raw(90, 40, 1000, 1000));
    assert_eq!(listed(&damage), [(0, 0, 20, 20), (90, 40, 100, 50)]);
    assert_eq!(damage.pixels(), 400 + 100);
}

#[test]
fn empty_inverted_and_outside_rectangles_are_dropped() {
    let mut damage = Damage::new(&commun::geometry(100, 50));
    damage.add(raw(10, 10, 10, 20));
    damage.add(raw(20, 20, 10, 10));
    damage.add(raw(100, 0, 200, 50));
    damage.add(raw(-50, -50, 0, 0));
    damage.add(raw(i32::MIN, i32::MIN, i32::MIN + 1, i32::MAX));
    assert!(damage.is_empty());
    damage.add(raw(i32::MIN, i32::MIN, i32::MAX, i32::MAX));
    assert_eq!(listed(&damage), [(0, 0, 100, 50)]);
}

#[test]
fn a_covered_rectangle_is_not_added_and_a_covering_one_replaces() {
    let mut damage = Damage::new(&commun::geometry(100, 50));
    damage.add(raw(10, 10, 30, 30));
    damage.add(raw(15, 15, 20, 20));
    assert_eq!(listed(&damage), [(10, 10, 30, 30)]);
    damage.add(raw(60, 10, 70, 20));
    damage.add(raw(0, 0, 80, 40));
    assert_eq!(listed(&damage), [(0, 0, 80, 40)]);
}

#[test]
fn beyond_the_bound_rectangles_are_merged_not_lost() {
    let mut damage = Damage::new(&commun::geometry(400, 400));
    // Dix-sept rectangles disjoints en diagonale.
    for i in 0..17 {
        damage.add(raw(i * 20, i * 20, i * 20 + 5, i * 20 + 5));
    }
    assert_eq!(damage.rects().len(), Damage::MAX_RECTS);
    for i in 0..17_u32 {
        let (x, y) = (i * 20, i * 20);
        assert!(
            damage
                .rects()
                .iter()
                .any(|r| r.x0() <= x && x + 5 <= r.x1() && r.y0() <= y && y + 5 <= r.y1()),
            "rectangle {i} perdu"
        );
    }
}

#[test]
fn whole_screen_and_clear() {
    let mut damage = Damage::new(&commun::geometry(100, 50));
    damage.add(raw(1, 1, 2, 2));
    damage.add_all();
    assert_eq!(listed(&damage), [(0, 0, 100, 50)]);
    damage.clear();
    assert!(damage.is_empty());
    assert_eq!(damage.pixels(), 0);
}
