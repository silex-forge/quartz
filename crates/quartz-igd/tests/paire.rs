//! Deux images tenues à jour par les seules zones changées : après chaque
//! présentation, l'image montrée est exactement celle du client.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use quartz_essai::campaign;
use quartz_fb::{Damage, Geometry, RawFormat, RawMode, RawRect};
use quartz_igd::Pair;

const SIDE: u32 = 24;

fn geometry() -> Geometry {
    Geometry::new(&RawMode {
        width: SIDE,
        height: SIDE,
        stride: SIDE * 4,
        bytes: u64::from(SIDE * SIDE * 4),
        format: RawFormat::Bgrx,
    })
    .unwrap()
}

fn copy(damage: &Damage, from: &[u32], to: &mut [u32]) {
    for rect in damage.rects() {
        for y in rect.y0()..rect.y1() {
            for x in rect.x0()..rect.x1() {
                let at = (y * SIDE + x) as usize;
                to[at] = from[at];
            }
        }
    }
}

#[test]
fn fuzz_l_image_montree_est_celle_du_client() {
    campaign("igd-paire", |source| {
        let mut client = vec![1_u32; (SIDE * SIDE) as usize];
        // Des restes d'un autre démarrage, partout différents du client.
        let mut images = [vec![9_u32; client.len()], vec![8_u32; client.len()]];
        let mut pair = Pair::new(&geometry());
        let mut hidden = 0;
        for turn in 0..12_u32 {
            let (x0, y0) = (source.below(24) as i32, source.below(24) as i32);
            let rect = RawRect {
                x0,
                y0,
                x1: x0 + 1 + source.below(9) as i32,
                y1: y0 + 1 + source.below(9) as i32,
            };
            for y in rect.y0..rect.y1.min(SIDE as i32) {
                for x in rect.x0..rect.x1.min(SIDE as i32) {
                    client[(y as u32 * SIDE + x as u32) as usize] = 100 + turn;
                }
            }
            pair.add(rect);
            copy(&pair.missing(hidden), &client, &mut images[hidden]);
            // Une copie que la bascule n'a pas suivie ne compte pas.
            if source.chance(1, 5) {
                continue;
            }
            pair.shown(hidden);
            assert_eq!(images[hidden], client);
            hidden = 1 - hidden;
        }
    });
}

#[test]
fn rien_de_change_rien_a_copier() {
    let mut pair = Pair::new(&geometry());
    pair.shown(0);
    pair.shown(1);
    assert!(pair.missing(0).is_empty());
    assert!(pair.missing(1).is_empty());
    pair.add_all();
    assert_eq!(pair.missing(0).pixels(), u64::from(SIDE * SIDE));
}
