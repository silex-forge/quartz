//! La porte du gestionnaire : ce qu'elle refuse, quoi que le pilote demande.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used)]

mod commun;
#[path = "commun/machine.rs"]
mod machine;

use commun::DATA;
use machine::{HOME_AT, IMAGES, IMAGES_AT, Machine, PAGES};
use quartz_igd::takeover::{Doubt, First, Kept, Report, decision};
use quartz_igd::{
    Abstain, ENTRIES_MAX, Firmware, Gate, Measured, PAGES_PROVEN_FREE, Plan, Stolen, TABLE_BYTES,
    examine, register_page, regs, stolen,
};
use std::sync::atomic::AtomicU64;

fn kept() -> Box<Kept> {
    let table: Vec<_> = (0..ENTRIES_MAX).map(|_| AtomicU64::new(0)).collect();
    table.try_into().unwrap()
}

/// Une carte entièrement admissible, un DMA confiné, un écran sans défaut :
/// la porte livrée n'ouvre rien, et rien n'est écrit.
#[test]
fn tant_que_les_pages_ne_sont_pas_prouvees_libres_rien_ne_s_ecrit() {
    assert!(!std::hint::black_box(PAGES_PROVEN_FREE));
    let mut machine = Machine::new();
    let gate = machine.shipped_gate(First::new(0)).unwrap();
    assert!(!gate.writes());
    assert!(
        gate.open(&mut machine, gate.decision(), || true, &kept())
            .is_none()
    );
    assert_eq!(machine.writes, 0);
}

/// Une preuve ne vaut que pour la puce et la place où elle a été faite.
#[test]
fn seule_la_place_relevee_s_ouvre() {
    let mut machine = Machine::new();
    let there = Measured {
        device: 0x7D55,
        home: HOME_AT,
        pages: PAGES,
        stolen: machine.stolen.bytes,
    };
    let mut opens = |device, measured| {
        let projected = machine.stolen;
        Gate::supposing_measured(&mut machine, &projected, First::new(0), device, measured)
            .unwrap()
            .writes()
    };
    assert!(opens(0x7D55, there));
    assert!(!opens(0x7D51, there));
    let (home, stolen) = (there.home + 4096, there.stolen + 4096);
    for other in [
        Measured {
            device: 0x7D51,
            ..there
        },
        Measured { home, ..there },
        Measured {
            pages: PAGES + 1,
            ..there
        },
        Measured { stolen, ..there },
    ] {
        assert!(!opens(0x7D55, other), "{other:?}");
    }
}

/// La taille de la mémoire volée que la place annonce, et que le journal répète, est
/// celle que la carte décrit et où les images sont placées : 96 Mio, moins les 8 que la
/// carte se réserve et la marge de 16, sur une autre carte que celle des autres essais.
#[test]
fn la_place_annonce_la_memoire_volee_de_la_carte() {
    let mut machine = Machine::new();
    assert_eq!(gate_place(&mut machine).stolen, 104 << 20);
    machine.card.set(regs::GGC, 3 << 8 | 0xC0);
    machine
        .card
        .set(regs::STOLEN_RESERVED, 0x6600_0000 | 3 << 7 | 1);
    machine.stolen = stolen(&mut machine).unwrap();
    assert_eq!(gate_place(&mut machine).stolen, 72 << 20);
}

fn gate_place(machine: &mut Machine) -> Measured {
    let gate = machine.shipped_gate(First::new(0)).unwrap();
    let place = gate.place(0x7D55);
    assert_eq!(place.stolen, gate.stolen().bytes);
    place
}

#[test]
fn sans_confinement_rien_ne_s_ouvre() {
    let mut machine = Machine::new();
    let gate = machine.gate(First::new(0)).unwrap();
    assert!(gate.writes());
    assert!(
        gate.open(&mut machine, gate.decision(), || false, &kept())
            .is_none()
    );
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

/// Un pilote qui a compris un autre écran, ou une autre mémoire volée de même
/// taille, ne présente pas la même décision : rien ne s'écrit, rien ne se
/// prête.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn deux_lectures_differentes_ne_font_pas_un_pret() {
    type Change = fn(&mut Machine);
    let mut machine = Machine::new();
    let gate = machine.gate(First::new(0)).unwrap();
    let cases: [Change; 5] = [
        |m| move_to(m, IMAGES[0]),
        |m| m.move_stolen(),
        |m| m.card.set(regs::PLANE_STRIDE, 5),
        |m| m.card.set(regs::PIPESRC, 47 << 16 | 30),
        |m| m.card.set(regs::GMD_ID_DISPLAY, 14 << 22 | 12),
    ];
    for (rank, change) in cases.into_iter().enumerate() {
        let mut seen = Machine::new();
        change(&mut seen);
        if rank == 3 {
            seen.card.set(regs::PLANE_SIZE, 30 << 16 | 47);
        }
        let (firmware, place) = (examine(&mut seen).unwrap(), stolen(&mut seen).unwrap());
        assert_ne!(mark(&firmware, &place), gate.decision(), "cas {rank}");
    }
    let (firmware, place) = (
        examine(&mut Machine::new()).unwrap(),
        stolen(&mut Machine::new()).unwrap(),
    );
    let same = mark(&firmware, &place);
    // Chaque réglage gardé, et chaque mot de la place, comptent.
    for register in [
        regs::PLANE_CTL,
        regs::PLANE_STRIDE,
        regs::PLANE_SIZE,
        regs::PLANE_POS,
        regs::PLANE_OFFSET,
        regs::TRANSCONF,
    ] {
        let mut seen = Machine::new();
        let value = seen.card.registers.get(&register).copied().unwrap_or(0);
        // Un bit que l'examen laisse passer, s'il y en a un.
        let accepted = (0..32).filter_map(|bit| {
            seen.card.set(register, value ^ 1 << bit);
            examine(&mut seen).ok()
        });
        for other in accepted {
            assert_ne!(mark(&other, &place), same, "{register:x}");
        }
    }
    for change in [
        |place: &mut Stolen| place.table ^= 4096,
        |place: &mut Stolen| place.data ^= 4096,
        |place: &mut Stolen| place.bytes ^= 4096,
    ] {
        let mut other = place;
        change(&mut other);
        assert_ne!(mark(&firmware, &other), same);
    }
    // La place qui s'en déduit compte aussi, au cas où les deux calculs
    // différeraient.
    let plan = Plan::new(&firmware, &place).unwrap();
    let moves: [fn(&mut Plan); 5] = [
        |plan| plan.first += 1,
        |plan| plan.count += 1,
        |plan| plan.images[0] += 1 << 12,
        |plan| plan.images[1] += 1 << 12,
        |plan| plan.pages += 1,
    ];
    for change in moves {
        let mut other = plan;
        change(&mut other);
        assert_ne!(decision(&firmware, &place, &other), same);
    }
    assert_eq!(same, gate.decision());
    let kept = kept();
    let other = gate.open(&mut machine, same ^ 1, || true, &kept);
    assert!(other.is_none());
    assert_eq!(machine.writes, 0);
}

/// Un écran trop lent est refusé par le gestionnaire, quoi que dise le pilote,
/// avant la première écriture.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn le_gestionnaire_juge_lui_meme_la_frequence() {
    for (period, fine) in [(16, true), (41, true), (51, false), (100, false)] {
        let mut machine = Machine::new();
        machine.period = period * 1_000_000;
        let gate = machine.gate(First::new(0)).unwrap();
        let kept = kept();
        let opened = gate.open(&mut machine, gate.decision(), || true, &kept);
        let ready = if fine { Ok(()) } else { Err(Doubt::Rate) };
        assert_eq!(opened.unwrap().1, ready, "{period} ms");
        if !fine {
            assert_eq!(machine.writes, 0);
            assert_eq!(machine.reports, [Report::Untouched]);
        }
    }
}

/// L'empreinte du pilote qui a relevé cet écran et cette mémoire.
fn mark(firmware: &Firmware, stolen: &Stolen) -> u64 {
    let plan = Plan::new(firmware, stolen).unwrap();
    decision(firmware, stolen, &plan)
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
