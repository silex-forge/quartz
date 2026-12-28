//! La porte du gestionnaire : ce qu'elle refuse, quoi que le pilote demande.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used)]

mod commun;
#[path = "commun/machine.rs"]
mod machine;

use commun::DATA;
use machine::{HOME_AT, IMAGES, IMAGES_AT, Machine, PAGES};
use quartz_igd::takeover::{ALIVE, First, Kept, home};
use quartz_igd::{Abstain, ENTRIES_MAX, TABLE_BYTES, examine, register_page, regs};
use std::sync::atomic::AtomicU64;

fn kept() -> Box<Kept> {
    let table: Vec<_> = (0..ENTRIES_MAX).map(|_| AtomicU64::new(0)).collect();
    table.try_into().unwrap()
}

/// Une carte entièrement admissible, un DMA confiné, un écran sans défaut :
/// la porte livrée n'ouvre rien, et rien n'est écrit.
#[test]
fn tant_que_les_pages_ne_sont_pas_prouvees_libres_rien_ne_s_ecrit() {
    let mut machine = Machine::new();
    let gate = machine.shipped_gate(First::new(0)).unwrap();
    assert!(!gate.writes());
    assert!(gate.open(&mut machine, || true, &kept()).is_none());
    assert_eq!(machine.writes, 0);
}

#[test]
fn sans_confinement_rien_ne_s_ouvre() {
    let mut machine = Machine::new();
    let gate = machine.gate(First::new(0)).unwrap();
    assert!(gate.writes());
    assert!(gate.open(&mut machine, || false, &kept()).is_none());
    assert_eq!(machine.writes, 0);
}

/// La table est projetée d'après une première lecture ; si la carte en dit une
/// autre au moment de juger, ce qui serait jugé n'est pas ce qui est projeté.
/// Des entrées en mémoire de la carte ne disent rien de cet écart.
#[test]
fn une_table_projetee_d_apres_une_autre_place_ferme_la_porte() {
    let mut machine = Machine::new();
    machine.home = [0, 1].map(|page| {
        let at = TABLE_BYTES + HOME_AT + page * 4096;
        at | regs::PTE_LOCAL | regs::PTE_PRESENT
    });
    assert!(machine.gate(First::new(0)).is_ok());
    machine.move_stolen();
    assert_eq!(machine.gate(First::new(0)), Err(Abstain::Changed));
}

/// Le pilote ne reçoit que les pixels de ses deux images : ni celle du
/// micrologiciel juste avant, ni un octet de plus.
#[test]
fn seules_les_deux_images_se_pretent() {
    let mut machine = Machine::new();
    let lent = machine.gate(First::new(0)).unwrap().images();
    assert_eq!(lent.base, DATA + IMAGES_AT[0]);
    assert_eq!(lent.bytes, 2 * u64::from(PAGES) * 4096);
    assert_eq!(lent.base, DATA + HOME_AT + u64::from(PAGES) * 4096);
}

/// Une image du micrologiciel qui sort de la table d'adresses : la carte
/// n'est pas ouverte.
#[test]
fn une_image_qui_sort_de_la_table_ferme_la_porte() {
    let mut machine = Machine::new();
    move_to(&mut machine, 0xFFFF_F000);
    let found = machine.gate(First::new(0));
    assert_eq!(found.err(), Some(Abstain::HomeUnknown));
}

/// La dernière page des adresses graphiques est celle du signe de vie : une
/// image d'une seule page n'y est pas admise, la page d'avant l'est.
#[test]
fn le_signe_de_vie_n_est_l_adresse_d_aucune_image() {
    let mut firmware = examine(&mut Machine::new()).unwrap();
    let stolen = Machine::new().stolen;
    firmware.height = 4096 / firmware.stride;
    for (surface, fits) in [(ALIVE, false), (ALIVE - 4096, true)] {
        firmware.surface = surface;
        let found = home(&firmware, &stolen, |_| (DATA + HOME_AT) | 1);
        assert_eq!(found.is_ok(), fits, "{surface:x}");
    }
}

fn move_to(machine: &mut Machine, surface: u32) {
    for register in [regs::PLANE_SURF, regs::PLANE_SURFLIVE] {
        machine.card.set(register, surface);
    }
}

/// Un gestionnaire relancé trouve notre image à l'écran, sans défaut : il ne
/// la prend pas pour celle du micrologiciel, il n'ouvre pas.
#[test]
fn un_gestionnaire_relance_n_ouvre_pas() {
    let mut machine = Machine::new();
    move_to(&mut machine, IMAGES[0]);
    assert!(examine(&mut machine).is_ok());
    assert!(First::new(0).is_some());
    for restarts in [1, 5, 0xFFFF, u64::MAX] {
        let found = machine.gate(First::new(restarts));
        assert_eq!(found, Err(Abstain::Again));
        let found = machine.shipped_gate(First::new(restarts));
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
