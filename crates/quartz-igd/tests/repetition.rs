//! La reprise jouée à blanc : le chemin entier, et une carte où rien ne s'écrit.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::unwrap_used
)]

mod commun;
#[path = "commun/machine.rs"]
mod machine;

use machine::{HOME, HOME_AT, IMAGES, IMAGES_AT, Machine, PAGES};
use quartz_igd::feigned::Feigned;
use quartz_igd::takeover::{
    Canvas, Doubt, Entries, First, Journal, Kept, Lender, Pixels, Rehearsal, Report, Shadow, State,
    Surface, Swap, Tenure, Want, paired, rehearsable,
};
use quartz_igd::{Clock, ENTRIES_MAX, Gate, Pipe, Registers, regs, survey};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const PAINTED: u8 = 0xC3;

fn kept() -> Box<Kept> {
    let table: Vec<_> = (0..ENTRIES_MAX).map(|_| AtomicU64::new(0)).collect();
    table.try_into().unwrap()
}

/// La carte stricte, lue seulement, et les pixels à part.
struct Paper {
    machine: Machine,
    pixels: Vec<u64>,
    revoked: bool,
}

impl Paper {
    fn new(machine: Machine) -> Self {
        let words = (IMAGES_AT[1] - IMAGES_AT[0] + u64::from(PAGES) * 4096) / 8;
        Self {
            machine,
            pixels: vec![u64::MAX; words as usize],
            revoked: false,
        }
    }

    fn word(&mut self, offset: u64) -> &mut u64 {
        &mut self.pixels[((offset - IMAGES_AT[0]) / 8) as usize]
    }
}

impl Registers for Paper {
    fn read(&mut self, offset: u32) -> u32 {
        self.machine.read(offset)
    }
}

impl Entries for Paper {
    fn entry(&mut self, index: u32) -> u64 {
        self.machine.entry(index)
    }
}

impl Clock for Paper {
    fn now(&mut self) -> Option<u64> {
        self.machine.now()
    }

    fn pause(&mut self, ns: u64) -> bool {
        self.machine.pause(ns)
    }
}

impl Journal for Paper {
    fn note(&mut self, report: Report) {
        self.machine.note(report);
    }
}

impl Pixels for Paper {
    fn load(&mut self, offset: u64) -> u64 {
        *self.word(offset)
    }

    fn store(&mut self, offset: u64, value: u64) {
        *self.word(offset) = value;
    }

    fn settle(&mut self) {}

    fn revoke(&mut self, _: bool) -> bool {
        self.revoked = true;
        true
    }
}

/// Le pilote et le gestionnaire, chacun avec ce qu'il croit de l'adresse montrée.
struct Play<'k> {
    stage: Rehearsal<'k, Paper>,
    tenure: Tenure<'k>,
    shadow: Shadow,
}

impl Registers for Play<'_> {
    fn read(&mut self, offset: u32) -> u32 {
        self.shadow.read(&mut self.stage.card, offset)
    }
}

impl Clock for Play<'_> {
    fn now(&mut self) -> Option<u64> {
        self.stage.now()
    }

    fn pause(&mut self, ns: u64) -> bool {
        self.stage.pause(ns)
    }
}

impl Lender for Play<'_> {
    fn ask(&mut self, decision: u64, want: Want) -> bool {
        let granted = self.tenure.ask(&mut self.stage, decision, want, || true);
        if let (true, Want::Show(rank)) = (granted, want) {
            self.shadow.taken(IMAGES[usize::from(rank)]);
        } else if granted && want == Want::Return {
            self.shadow.taken(HOME);
        }
        granted
    }
}

impl Canvas for Play<'_> {
    fn copy(&mut self, to: u64, _: u64, bytes: usize) -> bool {
        assert!(!self.stage.card.revoked);
        let start = (to / 8) as usize;
        self.stage.card.pixels[start..start + bytes / 8].fill(u64::from_ne_bytes([PAINTED; 8]));
        true
    }

    fn flush(&mut self) {}
}

/// Joue `run` après l'emprunt, la porte telle que livrée, puis rend la carte, où rien
/// n'a été écrit.
fn rehearse(run: impl FnOnce(&mut Play<'_>, &mut Swap)) -> Machine {
    let (kept, table) = (kept(), kept());
    let mut machine = Machine::new();
    let outcome = survey(&mut machine);
    let mut swap = Swap::new(&mut machine, &outcome).unwrap();
    let gate = machine.shipped_gate(First::new(0)).unwrap();
    assert!(
        !gate.writes(),
        "aucune place de la carte simulée n'est relevée"
    );
    let place = gate.place(0x7D51);
    assert_eq!(
        (place.device, place.home, place.pages),
        (0x7D51, HOME_AT, PAGES)
    );
    let (table_before, home_before) = (machine.table.clone(), machine.home);
    let mut stage = Rehearsal::new(Paper::new(machine), &gate, &table[..]);
    assert!(
        gate.rehearse(&mut stage, swap.decision() ^ 1, || true, &kept)
            .is_none()
    );
    assert!(
        gate.rehearse(&mut stage, swap.decision(), || false, &kept)
            .is_none()
    );
    let (tenure, ready) = gate
        .rehearse(&mut stage, swap.decision(), || true, &kept)
        .unwrap();
    assert_eq!(ready, Ok(()));
    assert!(
        stage.card.pixels.iter().all(|&word| word == 0),
        "pas effacées"
    );
    let mut play = Play {
        stage,
        tenure,
        shadow: Shadow::new(Pipe::A, HOME),
    };
    run(&mut play, &mut swap);
    let paper = play.stage.card;
    assert!(paper.revoked);
    assert!(paper.pixels.iter().all(|&word| word == 0), "pixels gardés");
    let changed = table
        .iter()
        .filter(|change| change.load(Relaxed) != 0)
        .count();
    assert_eq!(changed, 0, "la table d'avant n'est pas revenue");
    let machine = paper.machine;
    assert_eq!((machine.writes, machine.demands), (0, 0));
    assert_eq!((&machine.table, machine.home), (&table_before, home_before));
    assert_eq!((machine.armed(), machine.live()), (HOME, HOME));
    machine
}

/// Le verrou fermé, tout se joue jusqu'au retour, et la carte ne reçoit rien.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn le_chemin_entier_se_joue_sans_rien_ecrire() {
    let machine = rehearse(|play, swap| {
        for rank in [0, 1, 0, 1, 0] {
            swap.add_all();
            swap.present(play).unwrap();
            assert_eq!(play.read(regs::PLANE_SURFLIVE), IMAGES[rank]);
            assert_eq!(play.stage.read(regs::PLANE_SURFLIVE), IMAGES[rank]);
        }
        assert!(swap.leave(play));
        assert_eq!(play.tenure.state(), State::Returned);
        assert_eq!(play.stage.read(regs::PLANE_SURFLIVE), HOME);
        assert_eq!(play.read(regs::PLANE_SURFLIVE), HOME);
    });
    assert!(
        machine.reports.contains(&Report::Returned),
        "{:?}",
        machine.reports
    );
}

/// Une image demandée est prise au rafraîchissement suivant de la vraie carte, pas
/// avant : les durées mesurées sont celles de son écran.
#[test]
fn une_demande_attend_le_balayage_de_la_carte() {
    let mut machine = Machine::new();
    let mut shadow = Shadow::new(Pipe::A, HOME);
    shadow.ask(&mut machine, IMAGES[0]);
    assert_eq!(shadow.read(&mut machine, regs::PLANE_SURF), IMAGES[0]);
    assert_eq!(shadow.read(&mut machine, regs::PLANE_SURFLIVE), HOME);
    machine.pass(16_000_000);
    assert_eq!(shadow.read(&mut machine, regs::PLANE_SURFLIVE), IMAGES[0]);
    shadow.ask(&mut machine, IMAGES[1]);
    assert_eq!(shadow.read(&mut machine, regs::PLANE_SURFLIVE), IMAGES[0]);
    assert_eq!(
        shadow.read(&mut machine, regs::PLANE_CTL),
        machine.read(regs::PLANE_CTL)
    );
}

/// Un tuyau qui n'est pas celui jugé : refusé, et rien ne se lit autrement. Une carte
/// qui balaie d'elle-même une autre image : c'est elle qui se lit.
#[test]
fn seul_le_tuyau_juge_se_demande_et_la_carte_garde_le_dernier_mot() {
    let (table, mut machine) = (kept(), Machine::new());
    let gate = machine.shipped_gate(First::new(0)).unwrap();
    let mut stage = Rehearsal::new(Paper::new(machine), &gate, &table[..]);
    assert!(!stage.show(Pipe::B, IMAGES[0]));
    assert_eq!(stage.read(regs::PLANE_SURF), HOME);
    assert!(stage.show(Pipe::A, IMAGES[0]));
    // Le compteur de la carte n'a pas bougé : l'image n'est pas encore prise.
    assert_eq!(stage.read(regs::PLANE_SURF), IMAGES[0]);
    assert_eq!(stage.read(regs::PLANE_SURFLIVE), HOME);
    stage.card.machine.pass(16_000_000);
    assert_eq!(stage.read(regs::PLANE_SURFLIVE), IMAGES[0]);
    stage.card.machine.card.set(regs::PLANE_SURFLIVE, 0x7000);
    assert_eq!(stage.read(regs::PLANE_SURF), IMAGES[0]);
    assert_eq!(stage.read(regs::PLANE_SURFLIVE), 0x7000);
}

/// La répétition ne se joue que sur la carte des séances, jamais sur celle du portable.
#[test]
fn une_seule_puce_se_repete() {
    assert!(rehearsable(0x8086, 0x7D55));
    for (vendor, device) in [(0x8086, 0x7D51), (0x1234, 0x1111), (0x1234, 0x7D55)] {
        assert!(!rehearsable(vendor, device), "{vendor:04x}:{device:04x}");
    }
}

/// Un pilote de répétition et un gestionnaire de reprise, ou l'inverse, ne tombent pas
/// d'accord.
#[test]
fn des_constructions_depareillees_ne_s_accordent_pas() {
    for decision in [0, 1, u64::MAX] {
        assert_eq!(paired(decision, false), decision);
        assert_ne!(paired(decision, true), decision);
        assert_ne!(paired(decision, true), paired(decision ^ 1, true));
    }
}

/// Un autre change l'écran ou la table pendant la répétition : cela se voit, comme
/// pendant une vraie reprise.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn ce_qu_un_autre_change_sur_la_carte_se_voit() {
    let machine = rehearse(|play, swap| {
        swap.present(play).unwrap();
        play.stage.card.machine.card.set(regs::PLANE_SURF, 0x1000);
        assert_eq!(swap.present(play), Err(Doubt::Changed));
        play.stage.card.machine.card.set(regs::PLANE_SURF, HOME);
        assert!(swap.leave(play));
    });
    assert_eq!(machine.demands, 0);

    let (table, mut machine) = (kept(), Machine::new());
    let gate = machine.shipped_gate(First::new(0)).unwrap();
    let index = IMAGES[0] >> 12;
    let mut stage = Rehearsal::new(Paper::new(machine), &gate, &table[..]);
    quartz_igd::takeover::Memory::set_entry(&mut stage, index, 0x1234_5001);
    assert_eq!(stage.entry(index), 0x1234_5001);
    stage.card.machine.table[index as usize] ^= 1 << 20;
    assert_ne!(stage.entry(index), 0x1234_5001);
}

/// La carte feinte du scénario QEMU est de celles que l'examen comprend.
#[test]
fn la_carte_feinte_est_comprise() {
    struct Board(u64);
    impl Registers for Board {
        fn read(&mut self, offset: u32) -> u32 {
            Feigned(self.0).read(offset)
        }
    }
    impl Entries for Board {
        fn entry(&mut self, index: u32) -> u64 {
            Feigned(self.0).entry(index)
        }
    }
    impl Clock for Board {
        fn now(&mut self) -> Option<u64> {
            Some(self.0)
        }
        fn pause(&mut self, ns: u64) -> bool {
            self.0 += ns;
            true
        }
    }
    let mut board = Board(1_000_000_000);
    let outcome = survey(&mut board);
    assert!(outcome.verdict.is_ok(), "{:?}", outcome.verdict);
    let place = quartz_igd::stolen(&mut board).unwrap();
    let gate = Gate::find(&mut board, &place, First::new(0), 0x7D55).unwrap();
    let place = gate.place(0x7D55);
    assert_eq!((place.home, place.pages), (0, 1920 * 1200 * 4 / 4096));
}
