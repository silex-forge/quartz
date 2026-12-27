//! Reprendre l'écran, puis le rendre, quoi qu'il arrive en route. La
//! machine simulée refuse toute écriture que la phase ne permet pas, et
//! juge l'écran par ses pixels, à chaque rafraîchissement.
//!
//! Ce qu'elle ne prouve pas : ce que fait une vraie carte. Voir
//! `une_traduction_ancienne_ne_se_voit_pas`.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

mod commun;
#[path = "commun/machine.rs"]
mod machine;

use std::sync::atomic::AtomicU64;

use commun::{Card, DATA};
use machine::{COUNT, FIRST, Faults, IMAGES, Machine, PAGES, Picture};
use quartz_essai::campaign;
use quartz_igd::takeover::{
    Doubt, First, Judged, Kept, Layout, Outcome, Stuck, Undone, home, judge, pixel,
};
use quartz_igd::{Abstain, Clock, ENTRIES_MAX, Stolen, regs, survey};

/// L'image reste quatre cents millisecondes.
const HOLD: u64 = 400_000_000;
/// Rafraîchissements regardés après une mort.
const AFTER: usize = 60;
/// Les entrées écrites à l'aller, avec l'image.
const IMAGE_WORDS: u32 = PAGES * 512;

fn kept() -> Box<Kept> {
    let table: Vec<_> = (0..ENTRIES_MAX).map(|_| AtomicU64::new(0)).collect();
    table.try_into().unwrap()
}

/// Le passage à blanc, puis le jugement, comme le service.
fn judged(machine: &mut Machine) -> Result<Judged, Abstain> {
    let survey = survey(machine);
    judge(machine, &survey, &First::new(0).unwrap())
}

/// Joue l'essai entier ; `then` a de quoi réessayer.
fn show<T>(machine: &mut Machine, then: impl FnOnce(&mut Machine, Outcome<'_>) -> T) -> T {
    let kept = kept();
    let judged = judged(machine).unwrap();
    let outcome = judged.show(machine, &kept, HOLD);
    then(machine, outcome)
}

type Said = (Result<u32, Doubt>, Result<Undone, Stuck>);

fn said(machine: &mut Machine) -> Said {
    show(machine, |_, outcome| (outcome.shown, outcome.undone))
}

const GIVEN: Result<Undone, Stuck> = Ok(Undone::Everything);

#[test]
fn juger_n_ecrit_nulle_part() {
    let mut machine = Machine::new();
    assert!(judged(&mut machine).is_ok());
    assert_eq!(machine.writes, 0);
}

/// Les pixels font foi : l'image du micrologiciel, la nôtre entière, puis de
/// nouveau la sienne ; rien d'autre n'est jamais vu. Et pas une écriture de
/// trop.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn l_image_fixe_est_vue_entiere_puis_tout_est_rendu() {
    let mut machine = Machine::new();
    let (shown, undone) = said(&mut machine);
    assert!((23..=28).contains(&shown.unwrap()), "{shown:?}");
    assert_eq!(undone, GIVEN);
    assert_eq!(
        machine.seen,
        [Picture::Firmware, Picture::Bars, Picture::Firmware]
    );
    // L'image, les entrées, la bascule ; le retour, les entrées.
    assert_eq!(machine.writes, IMAGE_WORDS + COUNT + 1 + 1 + COUNT);
    machine.assert_given_back("fin");
}

#[test]
fn l_image_fixe_est_celle_annoncee() {
    let mut machine = Machine::new();
    let firmware = judged(&mut machine).unwrap().firmware;
    for y in 0..machine::HEIGHT {
        for x in 0..machine::WIDTH {
            assert_eq!(pixel(&firmware, x, y), machine::bars(x, y), "{x},{y}");
        }
    }
    assert_eq!(pixel(&firmware, machine::WIDTH, 0), 0);
    assert_eq!(pixel(&firmware, 0, machine::HEIGHT), 0);
}

/// Une mort avant n'importe quel accès, lectures et attentes comprises :
/// personne ne rendra rien, et l'écran montre une image entière, celle du
/// micrologiciel ou la nôtre, tant que rien d'autre ne change la carte.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn mort_n_importe_ou_l_ecran_reste_entier() {
    let mut whole = Machine::new();
    assert_eq!(said(&mut whole).1, GIVEN);
    let (every, lanes) = (whole.accesses, 4);
    // Chaque accès, partagé entre quatre fils : le temps seul y gagne.
    let lane = |lane: usize| {
        let mut pictures = [0, 0];
        for death in (lane..every).step_by(lanes) {
            let mut machine = Machine::new();
            machine.death = Some(death);
            assert!(machine.play(said).is_none(), "encore en vie à {death}");
            for _ in 0..AFTER {
                machine.pause(16_000_000);
            }
            assert!(!machine.seen.contains(&Picture::Other), "mort à {death}");
            pictures[usize::from(machine.picture() == Picture::Bars)] += 1;
            assert_eq!(machine.home, Machine::new().home);
        }
        pictures
    };
    let pictures = std::thread::scope(|scope| {
        let lanes: Vec<_> = (0..lanes).map(|at| scope.spawn(move || lane(at))).collect();
        lanes.into_iter().fold([0, 0], |sum, lane| {
            let own = lane.join().unwrap();
            [sum[0] + own[0], sum[1] + own[1]]
        })
    });
    assert_eq!(pictures[0] + pictures[1], every);
    assert!(pictures.iter().all(|&seen| seen > 100));
}

/// Un pilote relancé n'a pas de quoi reprendre l'écran, ni rien pour rendre :
/// il ne sait pas ce que le précédent a fait, ni même si c'était à ce
/// démarrage.
#[test]
fn un_pilote_relance_ne_reprend_rien() {
    assert!(First::new(0).is_some());
    for restarts in [1, 2, u64::MAX] {
        assert!(First::new(restarts).is_none());
    }
}

/// Le verdict négatif du passage à blanc est le verdict, même si la carte
/// montre ensuite un écran sans défaut.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_passage_a_blanc_negatif_interdit_la_reprise() {
    let cases: [(Faults, Abstain); 5] = [
        (
            Faults {
                leap: true,
                ..Faults::default()
            },
            Abstain::Rate,
        ),
        (
            Faults {
                frozen: true,
                ..Faults::default()
            },
            Abstain::Still,
        ),
        (
            Faults {
                clockless: true,
                ..Faults::default()
            },
            Abstain::Clock,
        ),
        (
            Faults {
                stopped: true,
                ..Faults::default()
            },
            Abstain::Clock,
        ),
        (
            Faults {
                at_read: Some((3, regs::PLANE_STRIDE, 1)),
                ..Faults::default()
            },
            Abstain::Place,
        ),
    ];
    for (faults, why) in cases {
        let mut machine = Machine::with(faults);
        let survey = survey(&mut machine);
        assert_eq!(survey.verdict.err(), Some(why));
        machine.faults = Faults::default();
        machine.card.set(regs::PLANE_STRIDE, machine::STRIDE / 64);
        let judged = judge(&mut machine, &survey, &First::new(0).unwrap());
        assert_eq!(judged, Err(why));
    }
    // Un verdict favorable, et un écran qui n'est plus celui-là.
    let mut machine = Machine::new();
    let survey = survey(&mut machine);
    assert!(survey.verdict.is_ok());
    machine.card.set(regs::PLANE_STRIDE, 5);
    let judged = judge(&mut machine, &survey, &First::new(0).unwrap());
    assert_eq!(judged, Err(Abstain::Changed));
}

/// Une entrée refusée arrête la pose. Un autre qui en change une entre notre
/// écriture et sa relecture l'arrête aussi, et **garde la sienne** : rien ne
/// dit alors que la table est rendue.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_entree_refusee_ou_disputee_arrete_la_pose() {
    for rank in [0, 1, 100, COUNT - 1] {
        let mut machine = Machine::with(Faults {
            stuck: Some(rank),
            ..Faults::default()
        });
        assert_eq!(said(&mut machine), (Err(Doubt::Table), GIVEN));
        assert_eq!((machine.tried, machine.before_show), (rank + 1, None));
        machine.assert_given_back("refus");

        let mut machine = Machine::with(Faults {
            rival: Some(rank),
            ..Faults::default()
        });
        let kept = Err(Stuck::TableKept);
        assert_eq!(said(&mut machine), (Err(Doubt::Table), kept));
        assert_eq!((machine.tried, machine.before_show), (rank + 1, None));
        assert_eq!(machine.table[(FIRST + rank) as usize], machine::RIVAL);
        assert_eq!(machine.posed(), 0, "les nôtres sont rendues");
    }
}

/// Pendant le retour, l'image du micrologiciel se défait : tout n'est pas
/// rendu, et chaque essai suivant le redit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_image_du_micrologiciel_defaite_au_retour_se_dit() {
    for change in [
        (|machine| machine.home[1] = 0) as fn(&mut Machine),
        |machine| machine.home[0] ^= 1 << 50,
    ] {
        let mut machine = Machine::with(Faults {
            returning: Some(change),
            ..Faults::default()
        });
        show(&mut machine, |machine, mut outcome| {
            assert!(outcome.shown.is_ok());
            assert_eq!(outcome.undone, Err(Stuck::Home));
            assert_eq!(outcome.attempt.undo(machine), Err(Stuck::Home));
        });
    }
}

/// Le compteur recule d'un coup à un regard, n'importe lequel : ou bien le
/// doute, ou bien (avant que notre image soit vue) un compte juste.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_recul_a_n_importe_quel_regard_ne_fausse_pas_le_compte() {
    let mut clean = Machine::new();
    assert!(said(&mut clean).0.is_ok());
    let first = clean.before_show.unwrap();
    let looks: Vec<usize> = (first..clean.reads.len())
        .filter(|&at| clean.reads[at] == regs::PIPE_FRMCOUNT)
        .collect();
    let mut doubts = 0;
    for &at in looks.iter().take(100) {
        let mut machine = Machine::with(Faults {
            at_read: Some((at, regs::PIPE_FRMCOUNT, 5)),
            ..Faults::default()
        });
        match said(&mut machine).0 {
            // Une fois l'image vue balayée, plus un regard n'est aveugle.
            Ok(frames) => assert!(frames <= 28 && doubts == 0, "{frames}, regard {at}"),
            Err(doubt) => {
                assert_eq!(doubt, Doubt::Scan);
                doubts += 1;
            }
        }
    }
    assert!(doubts > 50, "{doubts}");
}

/// Le gestionnaire refuse notre image si le DMA n'est plus confiné, jamais
/// le retour.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn sans_confinement_l_image_est_refusee_et_l_ecran_rendu() {
    let mut machine = Machine::with(Faults {
        unconfined: true,
        ..Faults::default()
    });
    assert_eq!(said(&mut machine), (Err(Doubt::Refused), GIVEN));
    assert_eq!(machine.seen, [Picture::Firmware]);
    machine.assert_given_back("refus du gestionnaire");
}

/// Une écriture qui en dérange une autre se voit avant que rien ne soit
/// montré. Ce qui n'est ni à nous ni d'avant reste, et c'est dit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_entree_derangee_n_est_pas_montree() {
    for (by, shaken, doubt) in [(0, 3, Doubt::Changed), (COUNT - 1, 3, Doubt::Table)] {
        let mut machine = Machine::with(Faults {
            shaken: Some((by, shaken)),
            ..Faults::default()
        });
        let (shown, undone) = said(&mut machine);
        assert_eq!(shown, Err(doubt), "par {by}");
        assert_eq!(machine.seen, [Picture::Firmware]);
        assert_eq!(machine.posed(), 0);
        // Pas encore visée, elle n'est pas l'affaire du retour.
        let left = if by == 0 {
            GIVEN
        } else {
            Err(Stuck::TableKept)
        };
        assert_eq!(undone, left);
        assert_eq!(machine.table[(FIRST + shaken) as usize], 7);
    }
}

/// L'image est relue avant la première entrée : un mot perdu, et la table
/// n'est pas touchée.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_ecriture_perdue_se_voit_avant_la_premiere_entree() {
    for at in [0, 0x1FF8] {
        let at = machine::IMAGES_AT[0] + at;
        let mut machine = Machine::with(Faults {
            lost: Some((at, at + 8)),
            ..Faults::default()
        });
        // Ce qui s'y trouvait n'est pas ce qu'on y écrit.
        machine.poke(at, 0xDEAD);
        assert_eq!(
            said(&mut machine),
            (Err(Doubt::Memory), Ok(Undone::Nothing))
        );
        assert_eq!(machine.tried, 0);
        assert_eq!(machine.seen, [Picture::Firmware]);
    }
}

/// Une faute de la carte, notre image montrée, la fait rendre.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_faute_de_la_carte_rend_l_ecran() {
    let isr = |bits| Some((regs::DE_PIPE_ISR, bits));
    for shown in [
        isr(1 << 7),
        isr(1 << 18),
        isr(1 << 31),
        Some((regs::UNDERRUN_DBG1, 1 << 24)),
    ] {
        let mut machine = Machine::with(Faults {
            shown,
            ..Faults::default()
        });
        assert_eq!(said(&mut machine), (Err(Doubt::Fault), GIVEN), "{shown:x?}");
        machine.assert_given_back("faute");
    }
    // Brève, pendant la confirmation : l'état d'après ne la montre plus.
    for (register, bits, said_so) in [
        (regs::DE_PIPE_ISR, 1 << 7, (Err(Doubt::Fault), GIVEN)),
        (
            regs::TRANSCONF,
            1,
            (Err(Doubt::Changed), Err(Stuck::Settings)),
        ),
    ] {
        let mut machine = Machine::new();
        let before = quartz_igd::Registers::read(&mut machine.card, register);
        machine.faults.later = vec![(1, register, before ^ bits), (2, register, before)];
        assert_eq!(said(&mut machine), said_so, "{register:x}");
    }
    // Les rafraîchissements et les bascules y passent sans être des fautes.
    let mut machine = Machine::with(Faults {
        shown: isr(0b1001),
        ..Faults::default()
    });
    assert!(said(&mut machine).0.is_ok());
    // Ce que la carte disait avant nous n'est pas de nous, et se dit.
    let mut machine = Machine::new();
    machine.card.set(regs::UNDERRUN_DBG1, 1);
    assert_eq!(judged(&mut machine).unwrap().trouble, 1);
    assert!(said(&mut machine).0.is_ok());
}

/// Une adresse jamais prise ; une demande non confirmée, passée ou perdue.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_demande_sans_effet_ou_sans_reponse_rend_l_ecran() {
    let mut machine = Machine::with(Faults {
        deaf: true,
        ..Faults::default()
    });
    assert_eq!(said(&mut machine), (Err(Doubt::NotTaken), GIVEN));
    machine.assert_given_back("sourde");
    for passes in [false, true] {
        let mut machine = Machine::with(Faults {
            requests: vec![(passes, false)],
            ..Faults::default()
        });
        assert_eq!(said(&mut machine), (Err(Doubt::Refused), GIVEN));
        machine.assert_given_back("sans réponse");
    }
}

/// Le balayage doit continuer pendant toute la durée de l'image : ni
/// s'arrêter, ni reculer, ni bondir, ni quitter l'adresse.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_balayage_interrompu_n_est_pas_une_image_montree() {
    let cases = [
        (
            None,
            vec![(2, regs::PLANE_SURFLIVE, 0x50_0000)],
            Doubt::Changed,
        ),
        (
            None,
            vec![(8, regs::PLANE_SURFLIVE, 0x50_0000)],
            Doubt::Changed,
        ),
        (Some(4), vec![], Doubt::Scan),
        (None, vec![(2, regs::PIPE_FRMCOUNT, 50)], Doubt::Scan),
        (None, vec![(8, regs::PIPE_FRMCOUNT, 50)], Doubt::Scan),
        (None, vec![(2, regs::PIPE_FRMCOUNT, 90_000)], Doubt::Scan),
        (None, vec![(8, regs::PIPE_FRMCOUNT, 90_000)], Doubt::Scan),
    ];
    for (stops_after, later, doubt) in cases {
        let what = format!("{stops_after:?} {later:?}");
        let mut machine = Machine::with(Faults {
            stops_after,
            later,
            ..Faults::default()
        });
        let shown = show(&mut machine, |machine, mut outcome| {
            machine.faults = Faults::default();
            machine.pause(16_000_000);
            if outcome.undone.is_err() {
                assert_eq!(outcome.attempt.undo(machine), GIVEN, "{what}");
            }
            outcome.shown
        });
        assert_eq!(shown, Err(doubt), "{what}");
        machine.assert_given_back(&what);
    }
}

/// L'adresse du retour est prise, mais rien ne dit que la carte balaie :
/// la table reste, à cet essai et à tous les suivants.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn sans_balayage_vu_la_table_reste_a_chaque_essai() {
    let mut machine = Machine::with(Faults {
        countless: true,
        ..Faults::default()
    });
    show(&mut machine, |machine, mut outcome| {
        assert_eq!(outcome.shown, Err(Doubt::Scan));
        assert_eq!(outcome.undone, Err(Stuck::Unconfirmed));
        for _ in 0..3 {
            assert_eq!(outcome.attempt.undo(machine), Err(Stuck::Unconfirmed));
            assert_eq!(machine.posed(), COUNT, "la table reste");
        }
        machine.faults.countless = false;
        assert_eq!(outcome.attempt.undo(machine), GIVEN);
        // Rendu, plus rien ne s'écrit.
        let writes = machine.writes;
        assert_eq!(outcome.attempt.undo(machine), Ok(Undone::Nothing));
        assert_eq!(machine.writes, writes);
    });
    machine.assert_given_back("compteur revenu");
}

/// Le retour n'est pas confirmé par le gestionnaire : demandé de nouveau,
/// même si l'adresse est déjà la bonne.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_retour_sans_reponse_se_redemande() {
    for passes in [false, true] {
        let mut machine = Machine::with(Faults {
            requests: vec![(true, true), (passes, false)],
            ..Faults::default()
        });
        show(&mut machine, |machine, mut outcome| {
            assert_eq!(outcome.undone, Err(Stuck::Unconfirmed));
            assert_eq!(machine.posed(), COUNT);
            assert_eq!(outcome.attempt.undo(machine), GIVEN);
        });
        machine.assert_given_back("redemandé");
    }
}

/// Pendant l'attente du retour, un autre change une de nos entrées : elle
/// n'est pas écrasée, les autres sont rendues, et rien n'est dit rendu.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_entree_changee_par_un_autre_n_est_pas_ecrasee() {
    let mut machine = Machine::with(Faults {
        returning: Some(|machine| machine.table[(FIRST + 10) as usize] = 9),
        ..Faults::default()
    });
    assert_eq!(said(&mut machine).1, Err(Stuck::TableKept));
    assert_eq!(machine.table[(FIRST + 10) as usize], 9);
    assert_eq!(machine.posed(), 0);
}

/// Rien de ce qui se rend ne vient de la mémoire volée : elle peut changer
/// tout entière, notre image et le reste, sans changer la table rendue.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn la_table_rendue_ne_vient_pas_de_la_memoire_volee() {
    let mut machine = Machine::with(Faults {
        returning: Some(|machine| {
            for at in (machine::IMAGES_AT[0]..0xA000).step_by(8) {
                machine.poke(at, 0x1234);
            }
        }),
        ..Faults::default()
    });
    assert_eq!(said(&mut machine).1, GIVEN);
    machine.assert_given_back("mémoire volée changée");
}

/// Une entrée qui résiste au retour se dit ; l'essai d'après finit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_retour_qui_resiste_se_dit_et_se_reprend() {
    for rank in [0, 7, COUNT - 1] {
        let mut machine = Machine::with(Faults {
            stuck_back: Some(rank),
            ..Faults::default()
        });
        show(&mut machine, |machine, mut outcome| {
            assert!(outcome.shown.is_ok());
            assert_eq!(outcome.undone, Err(Stuck::TableKept));
            assert_eq!(machine.picture(), Picture::Firmware);
            assert_eq!(machine.posed(), 1);
            machine.faults = Faults::default();
            assert_eq!(outcome.attempt.undo(machine), GIVEN);
        });
        machine.assert_given_back("entrée revenue");
    }
}

/// Un état que l'aller ne produit pas, ou des réglages qui ne sont plus
/// ceux de l'écran repris : rien n'est écrit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_etat_inconnu_au_retour_n_ecrit_rien() {
    type Change = fn(&mut Machine);
    let cases: [(Change, Stuck); 9] = [
        // Notre seconde image n'est jamais demandée.
        (|m| m.card.set(regs::PLANE_SURF, IMAGES[1]), Stuck::Foreign),
        (
            |m| m.card.set(regs::PLANE_SURFLIVE, IMAGES[1]),
            Stuck::Foreign,
        ),
        (|m| m.card.set(regs::PLANE_SURF, 0x50_0000), Stuck::Foreign),
        (
            |m| m.card.set(regs::PLANE_SURFLIVE, 0x50_0000),
            Stuck::Foreign,
        ),
        (|m| m.card.set(regs::PLANE_STRIDE, 5), Stuck::Settings),
        // Une seule page de l'image du micrologiciel, la dernière.
        (|m| m.home[1] = 0, Stuck::Home),
        (|m| m.home[0] ^= 1 << 50, Stuck::Home),
        (|m| move_pipe(m), Stuck::Settings),
        (
            |m| m.card.set(regs::DC_STATE_EN, 1),
            Stuck::Screen(Abstain::PowerSaving),
        ),
    ];
    for (rank, (change, stuck)) in cases.into_iter().enumerate() {
        // Une première fois sans balayage : tout reste pris.
        let mut machine = Machine::with(Faults {
            countless: true,
            ..Faults::default()
        });
        show(&mut machine, |machine, mut outcome| {
            assert_eq!(outcome.undone, Err(Stuck::Unconfirmed));
            machine.faults = Faults::default();
            change(machine);
            let writes = machine.writes;
            assert_eq!(outcome.attempt.undo(machine), Err(stuck), "cas {rank}");
            assert_eq!(machine.writes, writes, "cas {rank}");
        });
    }
    // Notre image à l'écran sans que ce pilote l'ait demandée.
    let mut machine = Machine::with(Faults {
        stuck: Some(3),
        at_read: None,
        ..Faults::default()
    });
    let count = {
        let mut clean = Machine::with(machine.faults.clone());
        let _ = said(&mut clean);
        clean
            .reads
            .iter()
            .enumerate()
            .rev()
            // Le dernier regard finit le retour ; celui d'avant l'ouvre.
            .filter(|(_, register)| **register == regs::PLANE_SURF)
            .nth(1)
            .unwrap()
            .0
    };
    machine.faults.at_read = Some((count, regs::PLANE_SURF, IMAGES[0]));
    assert_eq!(said(&mut machine).1, Err(Stuck::Foreign));
}

/// L'écran change au tout dernier regard du retour : pas tout rendu.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_ecran_change_a_la_fin_du_retour_se_dit() {
    let mut clean = Machine::new();
    assert_eq!(said(&mut clean).1, GIVEN);
    for (register, value) in [
        (regs::TRANSCONF, 1),
        (regs::PLANE_SURF, 0x50_0000),
        (regs::PLANE_SURFLIVE, 0x50_0000),
    ] {
        let last = clean.reads.iter().rposition(|&read| read == register);
        let mut machine = Machine::with(Faults {
            at_read: Some((last.unwrap(), register, value)),
            ..Faults::default()
        });
        assert_eq!(said(&mut machine).1, Err(Stuck::Foreign), "{register:x}");
    }
}

/// L'écran passe au tuyau B, mêmes réglages.
fn move_pipe(machine: &mut Machine) {
    for (offset, value) in machine.card.registers.clone() {
        if (0x6_0000..0x6_1000).contains(&offset) || (0x7_0000..0x7_1000).contains(&offset) {
            machine.card.set(offset + 0x1000, value);
        }
    }
    machine.card.set(regs::TRANSCONF, 0);
    machine.card.set(regs::PWR_WELL_CTL1, 1 | 1 << 12);
}

/// L'écran change entre le jugement et la première écriture, puis entre
/// l'image et la première entrée.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_ecran_qui_change_avant_la_pose_n_est_pas_touche() {
    let mut machine = Machine::new();
    let judged = judged(&mut machine).unwrap();
    machine.card.set(regs::PLANE_STRIDE, 5);
    let table = kept();
    let outcome = judged.show(&mut machine, &table, HOLD);
    assert_eq!(outcome.shown, Err(Doubt::Changed));
    assert_eq!(outcome.undone, Ok(Undone::Nothing));
    assert_eq!(machine.writes, 0);

    let mut clean = Machine::new();
    let prepared = |machine: &mut Machine| {
        let judged = self::judged(machine).unwrap();
        let first = machine.reads.len();
        let _ = judged.show(machine, &kept(), HOLD);
        first
    };
    let first = prepared(&mut clean);
    // Le premier examen d'avant l'image, puis celui d'avant la pose.
    let version =
        |&(rank, &register): &(usize, &u32)| rank >= first && register == regs::GMD_ID_DISPLAY;
    let second = clean.reads.iter().enumerate().filter(version).nth(1);
    let mut machine = Machine::with(Faults {
        at_read: Some((second.unwrap().0, regs::VRR_CTL, regs::ENABLE)),
        ..Faults::default()
    });
    assert_eq!(
        said(&mut machine),
        (Err(Doubt::Changed), Ok(Undone::Nothing))
    );
    assert_eq!((machine.writes, machine.tried), (IMAGE_WORDS, 0));
}

/// Un autre change l'adresse montrée au tout dernier regard d'avant la
/// bascule : rien n'est demandé à la carte.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_ecran_pris_par_un_autre_au_dernier_regard_est_laisse() {
    let mut clean = Machine::new();
    assert!(said(&mut clean).0.is_ok());
    let last = clean.reads[..clean.before_show.unwrap()]
        .iter()
        .rposition(|&register| register == regs::PLANE_SURFLIVE)
        .unwrap();
    let mut machine = Machine::with(Faults {
        at_read: Some((last, regs::PLANE_SURFLIVE, 0x50_0000)),
        ..Faults::default()
    });
    assert_eq!(
        said(&mut machine),
        (Err(Doubt::Changed), Err(Stuck::Foreign))
    );
    assert_eq!(machine.before_show, None);
}

/// Une horloge qui se tait, s'arrête ou rampe après le passage à blanc :
/// toute attente finit, et tout est rendu.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_horloge_en_panne_ne_dure_pas_sans_fin() {
    for rank in 0..3 {
        let mut machine = Machine::new();
        let judged = judged(&mut machine).unwrap();
        machine.faults = Faults {
            clockless: rank == 0,
            stopped: rank == 1,
            creep: rank == 2,
            ..Faults::default()
        };
        let table = kept();
        let outcome = judged.show(&mut machine, &table, HOLD);
        assert!(outcome.shown.is_ok(), "panne {rank}");
        assert_eq!(outcome.undone, GIVEN);
        machine.assert_given_back("horloge en panne");
    }
}

/// **Limite, pas une garantie** : si la carte gardait une traduction
/// ancienne de nos entrées, l'écran montrerait autre chose, et aucun
/// registre lu ne le dirait. Le pilote croit alors l'image montrée ; seul
/// l'œil juge. Le retour, lui, ne dépend que d'entrées jamais changées.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_traduction_ancienne_ne_se_voit_pas() {
    let mut machine = Machine::with(Faults {
        stale: true,
        ..Faults::default()
    });
    let (shown, undone) = said(&mut machine);
    assert!(shown.is_ok());
    assert_eq!(undone, GIVEN);
    assert_eq!(
        machine.seen,
        [Picture::Firmware, Picture::Other, Picture::Firmware]
    );
    machine.assert_given_back("traduction ancienne");
}

/// Les deux images tiennent dans la mémoire volée, puis d'une page trop
/// courte.
#[test]
fn les_images_tiennent_dans_la_memoire_volee() {
    let mut machine = Machine::new();
    let stolen = machine.stolen;
    let judged = judged(&mut machine).unwrap();
    let place = |pages: u64, offset: u64| {
        let stolen = Stolen {
            bytes: pages * 4096,
            ..stolen
        };
        let home = quartz_igd::takeover::Home {
            offset: offset * 4096,
            ..judged.layout.home
        };
        Layout::new(&judged.firmware, &stolen, &home)
    };
    // Celle du micrologiciel et les deux nôtres finissent la mémoire.
    assert!(place(100, 94).is_ok());
    assert_eq!(place(100, 95), Err(Abstain::Room));
}

/// Une entrée absente, ailleurs ou hors de la table n'est pas l'image.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_image_eparse_ou_hors_de_la_table_n_est_pas_reprise() {
    let whole = Machine::new();
    let stolen = whole.stolen;
    for page in 0..PAGES as usize {
        for entry in [0, DATA | 1, 0x1234_5001] {
            let mut machine = Machine::new();
            machine.home[page] = entry;
            assert_eq!(judged(&mut machine), Err(Abstain::HomeUnknown));
        }
    }
    let mut machine = Machine::new();
    machine.home = machine.home.map(|entry| entry & !1);
    assert_eq!(judged(&mut machine), Err(Abstain::HomeUnknown));
    let end = DATA + stolen.bytes;
    assert_eq!(stolen.locate(DATA), None);
    assert_eq!(stolen.locate(DATA | 1), Some(0));
    assert_eq!(stolen.locate((end - 4096) | 1), Some(stolen.bytes - 4096));
    assert_eq!(stolen.locate(end | 1), None);

    // La dernière page de la table, puis une de trop : refusée sans une
    // lecture.
    let mut firmware = judged(&mut Machine::new()).unwrap().firmware;
    firmware.surface = 0xFFFF_E000;
    let found = home(&firmware, &stolen, |index| {
        whole.home[index as usize - 0xF_FFFE]
    });
    assert!(found.is_ok());
    firmware.surface = 0xFFFF_F000;
    let found = home(&firmware, &stolen, |_| panic!("lu avant d'être borné"));
    assert_eq!(found, Err(Abstain::HomeUnknown));
}

/// Des registres, des entrées et un balayage au hasard, à n'importe quel
/// moment : la machine refuse toute écriture hors de sa place, et toute
/// attente finit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn fuzz_une_carte_hostile_ne_fait_rien_ecrire_de_travers() {
    let registers: Vec<u32> = Card::new().registers.keys().copied().collect();
    // Entre le dernier regard et la demande, il reste une lecture : un autre
    // qui change l'adresse demandée juste là ne se voit pas.
    let quiet = |register: &u32| *register != regs::PLANE_SURF;
    let others: Vec<u32> = registers.iter().copied().filter(quiet).collect();
    let table = kept();
    let mut start = Machine::new();
    let judged = judged(&mut start).unwrap();
    campaign("igd-reprise", |source| {
        // Un parcours entier coûte des millisecondes : un cas sur huit.
        if source.below(8) != 0 {
            return;
        }
        let mut machine = start.clone();
        if source.below(2) == 0 {
            let later = machine.reads.len() + source.below(2_000) as usize;
            machine.faults.at_read = Some((
                later,
                others[source.below(others.len() as u64) as usize],
                source.next_u32(),
            ));
        }
        for _ in 0..source.below(3) {
            let rank = source.below(10) as u32;
            let register = registers[source.below(registers.len() as u64) as usize];
            machine
                .faults
                .later
                .push((rank, register, source.next_u32()));
        }
        machine.faults.stuck = Some(source.below(3_000) as u32);
        machine.faults.stuck_back = Some(source.below(3_000) as u32);
        machine.faults.countless = source.below(8) == 0;
        let mut outcome = judged.show(&mut machine, &table, 50_000_000);
        let _ = outcome.attempt.undo(&mut machine);
        assert_eq!(machine.home, Machine::new().home);
    });
}
