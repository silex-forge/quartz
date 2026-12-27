//! Où iraient deux images : jamais sur les entrées de table que
//! l'affichage lit.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

mod commun;

use commun::{Card, HEIGHT, HOME, WIDTH};
use quartz_essai::campaign;
use quartz_igd::{
    Abstain, Firmware, GUARD_PAGES, PAGE, Plan, SAVED_PAGES, Stolen, examine, stolen,
};

fn read() -> (Firmware, Stolen) {
    let mut card = Card::new();
    (examine(&mut card).unwrap(), stolen(&mut card).unwrap())
}

fn check(plan: &Plan, firmware: &Firmware, stolen: &Stolen) {
    let pages = (u64::from(firmware.stride) * u64::from(firmware.height)).div_ceil(PAGE);
    assert_eq!(u64::from(plan.pages), pages);
    assert!((3 * pages + SAVED_PAGES + 1) * PAGE <= stolen.bytes);
    // Hors de l'image du micrologiciel et de sa garde, dans la table, et
    // sous le haut que le microcontrôleur de la carte se réserve.
    let theirs = u64::from(firmware.surface) / PAGE;
    let (start, end) = (
        u64::from(plan.first),
        u64::from(plan.first) + u64::from(plan.count),
    );
    assert!(end + GUARD_PAGES <= theirs || theirs + pages + GUARD_PAGES <= start);
    assert!(end <= 0xFEE0_0000 / PAGE);
    assert!(u64::from(plan.count) * 8 <= SAVED_PAGES * PAGE);
    let [one, two] = plan.images.map(u64::from);
    for image in [one, two] {
        assert_eq!(image % (256 << 10), 0);
        assert!(image / PAGE >= start + GUARD_PAGES);
        assert!(image / PAGE + pages + GUARD_PAGES <= end);
    }
    assert!(one / PAGE + pages + GUARD_PAGES <= two / PAGE);
}

#[test]
fn les_entrees_visees_sont_loin_de_celles_de_l_ecran() {
    let (mut firmware, stolen) = read();
    let plan = Plan::new(&firmware, &stolen).unwrap();
    check(&plan, &firmware, &stolen);
    assert_eq!(plan.first, 256);
    assert_eq!(plan.pages, (WIDTH * 4 * HEIGHT).div_ceil(4096));
    assert!(plan.first + plan.count < HOME / 4096);
    // L'image du micrologiciel en bas de la table : au-dessus d'elle.
    firmware.surface = 0;
    let plan = Plan::new(&firmware, &stolen).unwrap();
    check(&plan, &firmware, &stolen);
    assert!(plan.first > plan.pages);
}

#[test]
fn sans_place_pas_de_plan() {
    let (mut firmware, mut stolen) = read();
    let pages = u64::from(Plan::new(&firmware, &stolen).unwrap().pages);
    stolen.bytes = (3 * pages + SAVED_PAGES + 1) * PAGE;
    assert!(Plan::new(&firmware, &stolen).is_ok());
    stolen.bytes -= PAGE;
    assert_eq!(Plan::new(&firmware, &stolen), Err(Abstain::Room));
    // Plus d'entrées que la table gardée n'en tient.
    stolen.bytes = 512 << 20;
    firmware.height = 12_000;
    assert_eq!(Plan::new(&firmware, &stolen), Err(Abstain::Room));
}

#[test]
fn fuzz_un_plan_accepte_est_toujours_sain() {
    campaign("igd-plan", |source| {
        let (mut firmware, mut stolen) = read();
        firmware.width = 640 + source.below(3500) as u32;
        firmware.height = 400 + source.below(2100) as u32;
        firmware.stride = (firmware.width * 4).next_multiple_of(64);
        firmware.surface = (source.next_u32() / 4096) * 4096;
        stolen.bytes = source.below(256) << 20;
        if let Ok(plan) = Plan::new(&firmware, &stolen) {
            check(&plan, &firmware, &stolen);
        }
    });
}
