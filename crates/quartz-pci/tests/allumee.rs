//! Une carte d'affichage allumée se prend en main sans rien écrire : ni
//! mesure de BAR, ni commande, ni interruption.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(clippy::arithmetic_side_effects, clippy::panic, clippy::unwrap_used)]

use quartz_banc::pci::Sim;
use quartz_pci::{ADOPTED_BYTES, Address, Charge, Segment, adopt, look};

const BASE: u64 = 0x50_0000_0000;

/// Un segment d'une carte. Un `Segment` ne sait que lire : ce que `adopt`
/// et `look` reçoivent ne leur permet aucune écriture.
struct Lit(Sim);

impl Segment for Lit {
    fn read(&mut self, _: Address, offset: u16) -> u32 {
        self.0.get32(usize::from(offset))
    }
}

fn card(vendor: u16, base: u8, sub: u8) -> Lit {
    let mut sim = Sim::endpoint();
    sim.set16(0x00, vendor);
    sim.set32(0x08, u32::from(base) << 24 | u32::from(sub) << 16);
    sim.memory64(0, BASE, 16 << 20);
    sim.set16(0x04, 0x0006);
    Lit(sim)
}

fn place() -> Address {
    Address::new(0, 2, 0).unwrap()
}

#[test]
fn une_carte_d_affichage_ne_se_met_jamais_en_service() {
    let charge = |vendor, base, sub, named| {
        look(&mut card(vendor, base, sub), place())
            .unwrap()
            .charge(named)
    };
    // Affichage : adoptée par qui nomme la puce, refusée aux autres.
    assert_eq!(charge(0x8086, 3, 0, true), Charge::Adopt);
    assert_eq!(charge(0x8086, 3, 0, false), Charge::Refuse);
    assert_eq!(charge(0x1234, 3, 0, true), Charge::Adopt);
    assert_eq!(charge(0x8086, 3, 0x80, false), Charge::Refuse);
    // Les cartes virtio et tout le reste : comme avant.
    assert_eq!(charge(0x1AF4, 3, 0x80, false), Charge::BringUp);
    assert_eq!(charge(0x8086, 2, 0x80, true), Charge::BringUp);
    assert_eq!(charge(0x8086, 1, 8, false), Charge::BringUp);
}

#[test]
fn l_adresse_des_registres_se_lit_telle_qu_elle_est_posee() {
    assert_eq!(adopt(&mut card(0x8086, 3, 0), place()), Some(BASE));
    let mut narrow = card(0x1234, 3, 0);
    narrow.0.memory32(0, 0xFD00_0000, 16 << 20, true);
    assert_eq!(adopt(&mut narrow, place()), Some(0xFD00_0000));
}

#[test]
fn une_carte_mal_posee_n_est_pas_adoptee() {
    let refused = |change: &dyn Fn(&mut Sim)| {
        let mut card = card(0x8086, 3, 0);
        change(&mut card.0);
        assert_eq!(adopt(&mut card, place()), None);
    };
    // Décodage de la mémoire fermé : l'ouvrir serait écrire.
    refused(&|sim| sim.set16(0x04, 0x0005));
    // Des ports, un genre inconnu, pas d'adresse, un BAR non aligné, une
    // fin qui déborde.
    refused(&|sim| sim.set32(0x10, 0xC001));
    refused(&|sim| sim.set32(0x10, 0x5000_0002));
    refused(&|sim| sim.memory64(0, 0, 16 << 20));
    refused(&|sim| sim.memory64(0, BASE + ADOPTED_BYTES / 2, 1 << 20));
    refused(&|sim| sim.memory64(0, 0u64.wrapping_sub(ADOPTED_BYTES), 1 << 20));
    refused(&|sim| sim.bytes.fill(0xFF));
}
