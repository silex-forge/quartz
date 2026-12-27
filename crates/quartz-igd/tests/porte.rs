//! La porte du gestionnaire : ce qu'elle refuse, quoi que le pilote demande.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(clippy::unwrap_used)]

mod commun;

use commun::Card;
use quartz_igd::takeover::First;
use quartz_igd::{Abstain, Gate, Part, Plan, examine, register_page, regs, stolen};

const YES: fn() -> bool = || true;
const NO: fn() -> bool = || false;
const WRITTEN: [Part; 2] = [Part::Table, Part::Memory];

fn plan(card: &mut Card) -> (u32, Plan) {
    let firmware = examine(card).unwrap();
    let stolen = stolen(card).unwrap();
    (firmware.surface, Plan::new(&firmware, &stolen).unwrap())
}

/// Une carte entièrement admissible, un DMA confiné, un écran sans défaut :
/// la porte livrée n'ouvre aucune écriture, pas même le retour.
#[test]
fn tant_que_les_pages_ne_sont_pas_prouvees_libres_rien_ne_s_ecrit() {
    let mut card = Card::new();
    let gate = Gate::find(&mut card, First::new(0)).unwrap();
    assert!(!gate.writes());
    for part in WRITTEN {
        assert_eq!(gate.lend(part, &mut card, YES), None, "{part:?}");
    }
    let (home, plan) = plan(&mut card);
    for surface in [home, plan.images[0], plan.images[1], 0] {
        assert!(
            !gate.shows(gate.pipe() as u8, surface, &mut card, YES),
            "{surface:x}"
        );
    }
    // Juger demande de lire la table : cela seul, et DMA confiné, comme
    // l'ouverture elle-même.
    assert_eq!(gate.lend(Part::TableToRead, &mut card, NO), None);
    let table = gate.lend(Part::TableToRead, &mut card, YES).unwrap();
    assert!(!table.writable);
    assert_eq!(table.base, stolen(&mut card).unwrap().table);
    assert_eq!(table.bytes, 8 << 20);
}

#[test]
fn seules_deux_images_se_montrent() {
    let mut card = Card::new();
    let gate = Gate::supposing_free(&mut card, First::new(0)).unwrap();
    let (home, plan) = plan(&mut card);
    let pipe = gate.pipe() as u8;
    let [ours, second] = plan.images;
    assert!(gate.shows(pipe, home, &mut card, YES));
    assert!(gate.shows(pipe, ours, &mut card, YES));
    let strangers = [
        second,
        0,
        ours + 1,
        ours + 0x1000,
        ours - 0x1000,
        home + 0x1000,
        0xFFFF_F000,
    ];
    for surface in strangers {
        assert!(!gate.shows(pipe, surface, &mut card, YES), "{surface:x}");
    }
    for other in (0..=u8::MAX).filter(|&other| other != pipe) {
        assert!(!gate.shows(other, home, &mut card, YES));
        assert!(!gate.shows(other, ours, &mut card, YES));
    }
}

/// Le confinement est relu à chaque prêt et à chaque image nouvelle ; il
/// n'empêche jamais de revenir à l'image du micrologiciel.
#[test]
fn sans_confinement_seul_le_retour_passe() {
    let mut card = Card::new();
    let gate = Gate::supposing_free(&mut card, First::new(0)).unwrap();
    let (home, plan) = plan(&mut card);
    let known = stolen(&mut card).unwrap();
    for (part, base, bytes) in [
        (Part::Table, known.table, 8 << 20),
        (Part::Memory, known.data, known.bytes),
    ] {
        assert_eq!(gate.lend(part, &mut card, NO), None);
        let lent = gate.lend(part, &mut card, YES).unwrap();
        assert_eq!((lent.base, lent.bytes, lent.writable), (base, bytes, true));
    }
    let pipe = gate.pipe() as u8;
    assert!(!gate.shows(pipe, plan.images[0], &mut card, NO));
    assert!(gate.shows(pipe, home, &mut card, || panic!("le retour n'attend rien")));
}

/// Une image du micrologiciel qui sort de la table d'adresses : la carte
/// n'est pas ouverte. La dernière page, elle, y est encore.
#[test]
fn une_image_qui_sort_de_la_table_ferme_la_porte() {
    let mut card = Card::new();
    let firmware = examine(&mut card).unwrap();
    let pages = (firmware.stride * firmware.height).div_ceil(4096);
    let last = (1_u64 << 32) - u64::from(pages) * 4096;
    let last = u32::try_from(last).unwrap();
    for (surface, opens) in [(last, true), (last + 0x1000, false), (0xFFFF_F000, false)] {
        for register in [regs::PLANE_SURF, regs::PLANE_SURFLIVE] {
            card.set(register, surface);
        }
        let found = Gate::supposing_free(&mut card, First::new(0));
        if opens {
            assert!(found.is_ok(), "{surface:x}");
        } else {
            assert_eq!(found.err(), Some(Abstain::HomeUnknown), "{surface:x}");
        }
    }
}

fn move_to(card: &mut Card, surface: u32) {
    for register in [regs::PLANE_SURF, regs::PLANE_SURFLIVE] {
        card.set(register, surface);
    }
}

/// L'écran change après la réclamation, avant que le pilote ne juge : la
/// place de notre image est la même, mais le retour demandé ne serait pas
/// celui que la porte admet. Rien ne se confie donc en écriture, et notre
/// image ne se montre pas ; l'écran revenu, si.
#[test]
fn un_ecran_change_depuis_la_reclamation_ferme_les_ecritures() {
    let mut card = Card::new();
    let (home, before) = plan(&mut card);
    let gate = Gate::supposing_free(&mut card, First::new(0)).unwrap();
    let pipe = gate.pipe() as u8;
    move_to(&mut card, home - 0x1000_0000);
    let (_, after) = plan(&mut card);
    assert_eq!(after.images, before.images);
    for part in WRITTEN {
        assert_eq!(gate.lend(part, &mut card, YES), None, "{part:?}");
    }
    assert!(!gate.shows(pipe, before.images[0], &mut card, YES));
    // Revenir reste toujours permis.
    assert!(gate.shows(pipe, home, &mut card, YES));
    move_to(&mut card, home);
    for part in WRITTEN {
        assert!(gate.lend(part, &mut card, YES).is_some(), "{part:?}");
    }
    assert!(gate.shows(pipe, before.images[0], &mut card, YES));
}

/// Un gestionnaire relancé trouve notre image à l'écran, sans défaut : il ne
/// la prend pas pour celle du micrologiciel, il n'ouvre pas.
#[test]
fn un_gestionnaire_relance_n_ouvre_pas() {
    let mut card = Card::new();
    let (_, plan) = plan(&mut card);
    move_to(&mut card, plan.images[0]);
    assert!(examine(&mut card).is_ok());
    for restarts in [1, 5, 0xFFFF] {
        let found = Gate::supposing_free(&mut card, First::new(restarts));
        assert_eq!(found, Err(Abstain::Again));
        let found = Gate::find(&mut card, First::new(restarts));
        assert_eq!(found, Err(Abstain::Again));
    }
}

#[test]
fn un_registre_hors_de_la_carte_n_a_pas_de_page() {
    assert_eq!(register_page(0x8_0000, 512, 0), Some(0x8_0000));
    assert_eq!(register_page(0x8_0000, 512, 0x1F_FFFC), Some(0x8_01FF));
    assert_eq!(register_page(0x8_0000, 512, 0x20_0000), None);
    assert_eq!(register_page(0x8_0000, 0, 0), None);
    assert_eq!(register_page(u64::MAX, 512, 0x1000), None);
}
