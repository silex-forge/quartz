//! Où vont nos images : jamais sur celle du micrologiciel, ni dans la
//! mémoire volée, ni dans la table globale.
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

mod commun;

use commun::{Card, DATA, HOME, TABLE};
use quartz_essai::campaign;
use quartz_igd::{
    Abstain, Firmware, GUARD_PAGES, PAGE, Plan, SAVED_PAGES, Stolen, examine, home, regs, stolen,
};

fn read(card: &mut Card) -> (Firmware, Stolen) {
    (examine(card).unwrap(), stolen(card).unwrap())
}

#[test]
fn l_image_du_micrologiciel_se_suit_page_a_page() {
    let mut card = Card::new();
    let (firmware, stolen) = read(&mut card);
    let found = home(&firmware, &stolen, |index| card.entry(index)).unwrap();
    assert_eq!((found.offset, found.like), (0, DATA | 1));

    // La même, écrite en adresses locales, relatives à la table.
    let mut local = Card::new();
    local.like = (8 << 20) | 3 | 1 << 52;
    let found = home(&firmware, &stolen, |index| local.entry(index)).unwrap();
    assert_eq!(found.offset, 0);
    assert_eq!(
        stolen.entry(found.like, 5 * PAGE),
        Some(((8 << 20) + 5 * PAGE) | 3 | 1 << 52)
    );
}

#[test]
fn une_image_du_micrologiciel_que_l_on_ne_comprend_pas_est_refusee() {
    let card = Card::new();
    let (firmware, stolen) = read(&mut Card::new());
    let first = HOME / 4096;
    let cases: &[(u32, u64)] = &[
        (first, 0),                           // absente
        (first, DATA),                        // non présente
        (first, 0x1_0000_0000 | 1),           // hors de la mémoire volée
        (first, TABLE | 1),                   // dans la table
        (first + 10, DATA | 1),               // pas à la suite
        (first + 10, (DATA + 10 * PAGE) | 3), // d'une autre sorte
        (first + 6249, 0),                    // la dernière
    ];
    for &(index, value) in cases {
        let found = home(&firmware, &stolen, |at| {
            if at == index { value } else { card.entry(at) }
        });
        assert_eq!(found, Err(Abstain::HomeUnknown), "{index:#x} {value:#x}");
    }
}

fn check(plan: &Plan, firmware: &Firmware, stolen: &Stolen, home_offset: u64) {
    let bytes = u64::from(firmware.stride) * u64::from(firmware.height);
    let pages = bytes.div_ceil(PAGE);
    // En mémoire : l'image du micrologiciel, les deux nôtres, la table
    // gardée et la fiche ne se touchent pas et tiennent.
    let mut spans = vec![
        (home_offset, home_offset + pages * PAGE),
        (plan.images[0].offset, plan.images[0].offset + pages * PAGE),
        (plan.images[1].offset, plan.images[1].offset + pages * PAGE),
        (plan.saved, plan.saved + SAVED_PAGES * PAGE),
        (plan.record, plan.record + PAGE),
    ];
    spans.sort_unstable();
    for pair in spans.windows(2) {
        assert!(pair[0].1 <= pair[1].0, "{spans:?}");
    }
    assert!(spans[4].1 <= stolen.bytes);
    // Dans la table : hors de l'image du micrologiciel et de sa garde.
    let first = u64::from(firmware.surface) / PAGE;
    let (start, end) = (
        u64::from(plan.first),
        u64::from(plan.first) + u64::from(plan.count),
    );
    assert!(end + GUARD_PAGES <= first || first + pages + GUARD_PAGES <= start);
    assert!(end <= 0xFEE0_0000 / PAGE);
    assert!(u64::from(plan.count) * 8 <= SAVED_PAGES * PAGE);
    for image in plan.images {
        assert_eq!(image.surface % (256 << 10), 0);
        let at = image.surface / 4096;
        // Chaque page de l'image, puis une garde de part et d'autre.
        for page in [0, 1, pages - 1] {
            let rank = at + page as u32 - plan.first;
            let entry = plan.entry(stolen, rank).unwrap();
            assert_eq!(stolen.locate(entry), Some(image.offset + page * PAGE));
        }
        assert!(u64::from(at) >= start + GUARD_PAGES);
        assert!(u64::from(at) + pages + GUARD_PAGES <= end);
    }
}

#[test]
fn le_plan_tient_et_ne_touche_a_rien_d_autre() {
    let mut card = Card::new();
    let (firmware, stolen) = read(&mut card);
    let found = home(&firmware, &stolen, |index| card.entry(index)).unwrap();
    let plan = Plan::new(&firmware, &stolen, &found).unwrap();
    check(&plan, &firmware, &stolen, 0);
    // Toute entrée du plan, garde comprise, désigne une de nos images.
    for rank in 0..plan.count {
        let at = stolen.locate(plan.entry(&stolen, rank).unwrap()).unwrap();
        assert!(at >= plan.images[0].offset && at < plan.saved);
    }
    assert_eq!(plan.entry(&stolen, plan.count), None);
}

#[test]
fn sans_place_pas_de_plan() {
    let mut card = Card::new();
    let (firmware, mut stolen) = read(&mut card);
    let found = home(&firmware, &stolen, |index| card.entry(index)).unwrap();
    stolen.bytes = 70 << 20;
    assert_eq!(Plan::new(&firmware, &stolen, &found), Err(Abstain::Room));
}

#[test]
fn fuzz_un_plan_accepte_est_toujours_sain() {
    campaign("igd-plan", |source| {
        let (mut firmware, mut stolen) = read(&mut Card::new());
        firmware.width = 640 + source.below(3500) as u32;
        firmware.height = 400 + source.below(2100) as u32;
        firmware.stride = (firmware.width * 4).next_multiple_of(64);
        firmware.surface = (source.next_u32() / 4096) * 4096;
        stolen.bytes = source.below(256) << 20;
        let offset = source.below(4096) * PAGE;
        // Une entrée absolue ou locale, avec des drapeaux quelconques.
        let flags = source.next_u64() & !regs::PTE_ADDRESS | regs::PTE_PRESENT;
        let origin = if flags & regs::PTE_LOCAL != 0 {
            8 << 20
        } else {
            DATA
        };
        let found = quartz_igd::Home {
            offset,
            like: (origin + offset) | flags,
        };
        if let Ok(plan) = Plan::new(&firmware, &stolen, &found) {
            check(&plan, &firmware, &stolen, offset);
        }
    });
}

#[test]
fn une_entree_hors_de_la_memoire_utilisable_n_est_pas_a_nous() {
    let (_, stolen) = read(&mut Card::new());
    let entry = |offset| (stolen.data + offset) | 1;
    let last = stolen.bytes - PAGE;
    assert_eq!(stolen.locate(entry(last)), Some(last));
    // Le haut réservé à la carte, puis la table elle-même, juste avant.
    assert_eq!(stolen.locate(entry(stolen.bytes)), None);
    assert_eq!(stolen.locate(stolen.table | 1), None);
}
