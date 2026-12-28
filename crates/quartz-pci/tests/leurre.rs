//! Les constructions d'essai du gestionnaire qui prennent la carte VGA de QEMU
//! pour la carte Intel : qui est adopté, et ce qui peut en être prêté.

#![allow(clippy::unwrap_used)] // code d'essai

use quartz_banc::pci::Sim;
use quartz_pci::decoy::{adopting, control, holds};
use quartz_pci::{Address, Charge, Identity, Refusal, Segment};

const BASE: u64 = 0xC000_0000;
const CONTROL: u32 = 0xFEBF_0000;
const VGA: u32 = 0x03_00_00;
const QEMU: (u16, u16) = (0x1234, 0x1111);
const INTEL: [(u16, u16); 2] = [(0x8086, 0x7D55), (0x8086, 0x7D51)];

struct Lit(Sim);

impl Segment for Lit {
    fn read(&mut self, _: Address, offset: u16) -> u32 {
        self.0.get32(usize::from(offset))
    }
}

/// Une carte allumée qui se lit ainsi, son BAR 2 posé.
fn card((vendor, device): (u16, u16)) -> Lit {
    let mut sim = Sim::endpoint();
    sim.set16(0x00, vendor);
    sim.set16(0x02, device);
    sim.set32(0x08, VGA << 8);
    sim.set32(0x10, u32::try_from(BASE).unwrap() | 8);
    sim.set32(0x18, CONTROL);
    sim.set16(0x04, 0x0006);
    Lit(sim)
}

fn place() -> Address {
    Address::new(0, 2, 0).unwrap()
}

/// La carte `real`, que l'inventaire dit être `listed`.
fn decided(real: (u16, u16), listed: (u16, u16), only: bool) -> Charge {
    let (vendor, device) = listed;
    let listed = Identity {
        vendor,
        device,
        class: VGA,
    };
    adopting(&mut card(real), place(), listed, true, only)
}

/// La construction qui prête de la mémoire à écrire n'adopte que la carte de
/// QEMU : une vraie carte Intel, la 8086:7D55 comprise, y est refusée.
#[test]
fn une_vraie_carte_intel_est_refusee_par_l_essai_de_revocation() {
    let refused = Charge::Refuse(Refusal::Display);
    for real in INTEL {
        assert_eq!(decided(real, real, true), refused, "{real:x?}");
        assert_eq!(control(&mut card(real), place()), None, "{real:x?}");
    }
    assert_eq!(decided(QEMU, INTEL[0], true), Charge::Adopt(BASE));
    assert_eq!(control(&mut card(QEMU), place()), Some(CONTROL.into()));
}

/// L'essai d'adoption garde le chemin livré pour une carte Intel ; ce que
/// l'inventaire a vu et ce qui se relit doivent rester la même carte.
#[test]
fn l_essai_d_adoption_ajoute_la_carte_de_qemu_et_rien_d_autre() {
    let changed = Charge::Refuse(Refusal::Changed);
    assert_eq!(decided(QEMU, QEMU, false), Charge::Adopt(BASE));
    for real in INTEL {
        assert_eq!(decided(real, real, false), Charge::Adopt(BASE));
        assert_eq!(decided(real, QEMU, false), changed);
        assert_eq!(decided(QEMU, real, false), changed);
    }
    let other = (0x10DE, 0x7D55);
    for only in [false, true] {
        let refused = Charge::Refuse(Refusal::Display);
        assert_eq!(decided(other, other, only), refused);
    }
}

/// Le BAR 2 doit être un BAR de mémoire de 32 bits, posé sur une page.
#[test]
fn la_page_de_controle_se_lit_au_bar_2() {
    for low in [0, 1, CONTROL | 1, CONTROL | 4, CONTROL | 0x800, u32::MAX] {
        let mut card = card(QEMU);
        card.0.set32(0x18, low);
        assert_eq!(control(&mut card, place()), None, "{low:x}");
    }
}

#[test]
fn la_memoire_annoncee_borne_ce_qui_se_prete() {
    let end = 128 << 20;
    assert!(holds(0xB0C5, 2048, end));
    assert!(holds(0xB0C0, 2049, end));
    for (id, blocks) in [
        (0xB0C5, 2047),
        (0xB0C5, 256),
        (0xB0C5, 0),
        (0xFFFF, 0xFFFF),
        (0, 2048),
    ] {
        assert!(!holds(id, blocks, end), "{id:x} {blocks}");
    }
}
