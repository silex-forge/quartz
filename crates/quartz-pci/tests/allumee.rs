//! Une carte d'affichage allumée ne s'écrit jamais : ni mesure de BAR, ni
//! commande, ni interruption, quoi que dise une relecture.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(clippy::arithmetic_side_effects, clippy::panic, clippy::unwrap_used)]

use quartz_banc::pci::Sim;
use quartz_pci::{ADOPTED_BYTES, Address, Charge, Identity, Refusal, Segment, charge};

const BASE: u64 = 0x50_0000_0000;
const VGA: u32 = 0x03_00_00;

/// Un segment d'une carte. Un `Segment` ne sait que lire : ce que `charge`
/// reçoit ne lui permet aucune écriture.
struct Lit(Sim);

impl Segment for Lit {
    fn read(&mut self, _: Address, offset: u16) -> u32 {
        self.0.get32(usize::from(offset))
    }
}

fn identity(vendor: u16, device: u16, class: u32) -> Identity {
    Identity {
        vendor,
        device,
        class,
    }
}

/// La carte telle qu'elle se lit.
fn card(of: Identity) -> Lit {
    let mut sim = Sim::endpoint();
    sim.set16(0x00, of.vendor);
    sim.set16(0x02, of.device);
    sim.set32(0x08, of.class << 8);
    sim.memory64(0, BASE, 16 << 20);
    sim.set16(0x04, 0x0006);
    Lit(sim)
}

fn place() -> Address {
    Address::new(0, 2, 0).unwrap()
}

/// Une carte que l'inventaire et la relecture disent la même.
fn same(vendor: u16, device: u16, class: u32, named: bool) -> Charge {
    let of = identity(vendor, device, class);
    charge(&mut card(of), place(), of, named)
}

fn brought_up(charge: &Charge) -> bool {
    matches!(charge, Charge::BringUp(permit) if permit.address() == place())
}

#[test]
fn seules_les_deux_cartes_intel_s_adoptent() {
    for device in [0x7D51, 0x7D55] {
        assert_eq!(same(0x8086, device, VGA, true), Charge::Adopt(BASE));
        // Par la classe seule : non.
        assert_eq!(
            same(0x8086, device, VGA, false),
            Charge::Refuse(Refusal::Display)
        );
        // Une autre classe d'affichage que celle de ces cartes : non.
        assert_eq!(
            same(0x8086, device, 0x03_80_00, true),
            Charge::Refuse(Refusal::Display)
        );
    }
    // Un autre fabricant, une autre puce d'Intel, même nommés.
    for (vendor, device) in [(0x1234, 0x1111), (0x10DE, 0x7D55), (0x8086, 0x7D45)] {
        assert_eq!(
            same(vendor, device, VGA, true),
            Charge::Refuse(Refusal::Display)
        );
    }
}

#[test]
fn les_cartes_virtio_et_tout_le_reste_se_mettent_en_service() {
    assert!(brought_up(&same(0x1AF4, 0x1050, 0x03_80_00, false)));
    assert!(brought_up(&same(0x1AF4, 0x1050, VGA, false)));
    assert!(brought_up(&same(0x8086, 0x7E40, 0x02_80_00, true)));
    assert!(brought_up(&same(0x8086, 0x1234, 0x01_08_02, false)));
    // Une carte d'affichage du même fabricant qui n'est pas virtio-gpu.
    assert_eq!(
        same(0x1AF4, 0x1051, VGA, true),
        Charge::Refuse(Refusal::Display)
    );
}

/// Grave 1 de la relecture : la carte que l'inventaire a vue allumée ne
/// rejoint jamais la mise en service, quoi que la relecture rende.
#[test]
fn une_relecture_discordante_est_une_abstention() {
    let listed = identity(0x8086, 0x7D55, VGA);
    let refused = |change: &dyn Fn(&mut Sim)| {
        for named in [false, true] {
            let mut card = card(listed);
            change(&mut card.0);
            let outcome = charge(&mut card, place(), listed, named);
            assert!(matches!(outcome, Charge::Refuse(_)), "{outcome:?}");
        }
    };
    refused(&|sim| sim.set32(0x08, u32::MAX));
    refused(&|sim| sim.set32(0x08, 0));
    refused(&|sim| sim.set32(0x08, 0x02_80_00 << 8));
    refused(&|sim| sim.set32(0x00, u32::MAX));
    refused(&|sim| sim.set16(0x00, 0x1AF4));
    refused(&|sim| sim.set16(0x02, 0x7E40));
    refused(&|sim| sim.bytes.fill(0xFF));
    // Et dans l'autre sens : inventoriée autrement, relue allumée.
    let network = identity(0x8086, 0x7D55, 0x02_80_00);
    assert_eq!(
        charge(&mut card(listed), place(), network, true),
        Charge::Refuse(Refusal::Changed)
    );
    // Aussi pour une fonction qui n'affiche rien : elle a changé.
    let mut moved = card(identity(0x10EC, 0xB851, 0x02_80_00));
    assert_eq!(
        charge(&mut moved, place(), network, true),
        Charge::Refuse(Refusal::Changed)
    );
}

/// La même chose, au hasard et mot par mot : aucune valeur lue ne fait
/// mettre en service une carte inventoriée comme carte d'affichage.
#[test]
fn fuzz_aucune_lecture_ne_met_en_service_une_carte_d_affichage() {
    quartz_essai::campaign("pci-allumee", |source| {
        let class = 0x03_00_00 | source.next_u32() & 0xFFFF;
        let vendor =
            [0x8086, 0x1234, 0x10DE, 0x1002][usize::from(source.next_u32().to_le_bytes()[0] & 3)];
        let listed = identity(vendor, 0x7D55, class);
        let mut card = card(listed);
        for _ in 0..source.below(4) {
            let offset = usize::from(
                [0x00_u8, 0x04, 0x08, 0x0C, 0x10, 0x14]
                    [usize::from(source.next_u32().to_le_bytes()[0] % 6)],
            );
            card.0.set32(offset, source.next_u32());
        }
        let outcome = charge(&mut card, place(), listed, source.next_u32() & 1 == 0);
        assert!(!matches!(outcome, Charge::BringUp(_)), "{outcome:?}");
    });
}

#[test]
fn l_adresse_des_registres_se_lit_telle_qu_elle_est_posee() {
    let listed = identity(0x8086, 0x7D51, VGA);
    let mut narrow = card(listed);
    narrow.0.memory32(0, 0xFD00_0000, 16 << 20, true);
    assert_eq!(
        charge(&mut narrow, place(), listed, true),
        Charge::Adopt(0xFD00_0000)
    );
}

#[test]
fn une_carte_mal_posee_n_est_pas_adoptee() {
    let listed = identity(0x8086, 0x7D55, VGA);
    let refused = |change: &dyn Fn(&mut Sim)| {
        let mut card = card(listed);
        change(&mut card.0);
        assert_eq!(
            charge(&mut card, place(), listed, true),
            Charge::Refuse(Refusal::NotSetUp)
        );
    };
    // Décodage de la mémoire fermé (l'ouvrir serait écrire), ou commande
    // qui ne répond pas.
    refused(&|sim| sim.set16(0x04, 0x0005));
    refused(&|sim| sim.set32(0x04, u32::MAX));
    // Des ports, un genre inconnu, pas d'adresse, un BAR non aligné, une
    // fin qui déborde.
    refused(&|sim| sim.set32(0x10, 0xC001));
    refused(&|sim| sim.set32(0x10, 0x5000_0002));
    refused(&|sim| sim.memory64(0, 0, 16 << 20));
    refused(&|sim| sim.memory64(0, BASE + ADOPTED_BYTES / 2, 1 << 20));
    refused(&|sim| sim.memory64(0, 0u64.wrapping_sub(ADOPTED_BYTES), 1 << 20));
}
