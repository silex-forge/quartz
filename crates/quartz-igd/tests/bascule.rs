//! Les images du bureau, l'une après l'autre : ni déchirure, ni image
//! restée, quoi que devienne ou que veuille le pilote.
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

use machine::{Faults, HOME, IMAGES, IMAGES_AT, Machine, PAGES, Picture, Rig};
use quartz_essai::campaign;
use quartz_fb::RawRect;
use quartz_igd::takeover::{
    CONFIRM_NS, Doubt, First, Kept, Pages, RENEW_NS, RETRY_NS, Report, STILL_NS, State, Stuck,
    Swap, TENURE_NS, TRIES, Want,
};
use quartz_igd::{Clock, ENTRIES_MAX, regs, survey};
use quartz_wire::Call;
use quartz_wire::gpu::{self, Action, Server};

const FRAME: u64 = 16_000_000;

fn kept() -> Box<Kept> {
    let table: Vec<_> = (0..ENTRIES_MAX).map(|_| AtomicU64::new(0)).collect();
    table.try_into().unwrap()
}

/// Ouvre la carte, et confie le pilote et son gestionnaire à `play`.
fn opened<T>(machine: &mut Machine, play: impl FnOnce(&mut Rig<'_>, &mut Swap) -> T) -> T {
    let seen = machine.clone();
    split(seen, machine, play).unwrap()
}

/// De même, mais le pilote a relevé `seen` et le gestionnaire jugé `machine`.
/// Le pilote emprunte au titre de ce qu'il a compris ; `None` : refusé.
fn split<T>(
    mut seen: Machine,
    machine: &mut Machine,
    play: impl FnOnce(&mut Rig<'_>, &mut Swap) -> T,
) -> Option<T> {
    let survey = survey(&mut seen);
    let mut swap = Swap::new(&mut seen, &survey).unwrap();
    let gate = machine.gate(First::new(0)).unwrap();
    let kept = kept();
    let (tenure, ready) = gate.open(machine, swap.decision(), || true, &kept)?;
    assert_eq!(ready, Ok(()));
    assert!(matches!(tenure.state(), State::Posed { .. }));
    let mut rig = Rig::new(machine, tenure, swap.decision());
    Some(play(&mut rig, &mut swap))
}

/// Compose une couleur entière et la présente.
fn present(rig: &mut Rig<'_>, swap: &mut Swap, color: u32) -> Result<(u64, u64), Doubt> {
    rig.paint(|_, _| color);
    swap.add_all();
    let done = swap.present(rig);
    rig.settle(swap, done)
}

/// Donne signe de vie.
fn renew(rig: &mut Rig<'_>, swap: &mut Swap) -> Result<(), Doubt> {
    let done = swap.renew(rig);
    rig.settle(swap, done)
}

const fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> RawRect {
    RawRect { x0, y0, x1, y1 }
}

/// Vingt images : chacune vue entière, dans l'ordre, aucune à moitié ; puis
/// tout est rendu. La première attend sa confirmation ; les dix-neuf suivantes
/// tiennent ensemble en vingt rafraîchissements au plus.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn chaque_image_est_vue_entiere_et_dans_l_ordre() {
    let mut machine = Machine::new();
    let spent = opened(&mut machine, |rig, swap| {
        present(rig, swap, 1).unwrap();
        let start = rig.machine.now;
        for color in 2..=20 {
            present(rig, swap, color).unwrap();
            rig.assert_shown("présentée");
        }
        let spent = rig.machine.now - start;
        assert!(swap.leave(rig));
        spent
    });
    assert!(spent <= 20 * FRAME, "{spent}");
    let mut wanted = vec![Picture::Firmware];
    wanted.extend((1..=20).map(Picture::Solid));
    wanted.push(Picture::Firmware);
    assert_eq!(machine.seen, wanted);
    machine.assert_given_back("vingt images");
}

/// Seules les zones changées se copient, et chaque image rattrape ce que
/// l'autre a reçu.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn les_zones_changees_suffisent_aux_deux_images() {
    let mut machine = Machine::new();
    opened(&mut machine, |rig, swap| {
        let whole = u64::from(machine::WIDTH * machine::HEIGHT);
        assert_eq!(present(rig, swap, 7), Ok((1, whole)));
        // Rien de neuf pour le compositeur ; la seconde image a tout à
        // recevoir.
        assert_eq!(swap.present(rig), Ok((1, whole)));
        assert_eq!(swap.present(rig), Ok((0, 0)));
        for step in 0..6_u16 {
            let (x, y) = (3 + step * 5, 2 + step * 4);
            let at = usize::from(y) * machine::WIDTH as usize + usize::from(x);
            rig.canvas[at] = 0xAB_0000 + u32::from(step);
            let (x, y) = (i32::from(x), i32::from(y));
            swap.add(rect(x, y, x + 1, y + 1));
            let (_, pixels) = swap.present(rig).unwrap();
            assert!((1..100).contains(&pixels), "{pixels}");
            rig.assert_shown("zone");
        }
        // Une zone hors de l'écran ne sort pas de l'image.
        swap.add(rect(-10, -10, 5_000, 5_000));
        assert!(swap.present(rig).is_ok());
    });
}

/// D12 : la mémoire prêtée est effacée avant d'être confiée ; un démarrage
/// précédent n'y a rien laissé.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn rien_d_un_demarrage_precedent_ne_reste_dans_les_images() {
    let mut machine = Machine::new();
    let end = IMAGES_AT[1] + u64::from(PAGES) * 4096;
    assert!(
        (IMAGES_AT[0]..end)
            .step_by(8)
            .all(|at| machine.peek(at) != 0)
    );
    let before = machine.peek(IMAGES_AT[0] - 8);
    opened(&mut machine, |rig, _| {
        for at in (IMAGES_AT[0]..end).step_by(8) {
            assert_eq!(rig.machine.peek(at), 0, "{at:x}");
        }
        assert_eq!(rig.machine.peek(IMAGES_AT[0] - 8), before);
    });
}

/// D11 : le pilote meurt avant chacun de ses appels, au milieu de chaque ligne
/// copiée, ou sa demande acceptée mais la réponse perdue. Aucune image à
/// moitié n'est jamais vue ; le gestionnaire commence à tout rendre au bout de
/// deux secondes, et a fini une demi-seconde plus tard.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn mort_n_importe_ou_l_ecran_est_rendu() {
    fn life(rig: &mut Rig<'_>, swap: &mut Swap) {
        for color in 1..=4 {
            present(rig, swap, color).unwrap();
        }
        rig.pause(RENEW_NS);
        renew(rig, swap).unwrap();
    }
    let every = opened(&mut Machine::new(), |rig, swap| {
        life(rig, swap);
        rig.accesses
    });
    assert!(every > 200, "{every}");
    let mut ours = 0;
    for death in 0..every {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            rig.death = Some(death);
            assert!(
                rig.play(|rig| life(rig, swap)).is_none(),
                "en vie à {death}"
            );
            ours += u32::from(rig.machine.picture() != Picture::Firmware);
            rig.wait(TENURE_NS + 500_000_000);
        });
        assert!(!machine.seen.contains(&Picture::Other), "mort à {death}");
        machine.assert_given_back(&format!("mort à {death}"));
    }
    assert!(ours > 100, "{ours}");
}

/// Un pilote vivant mais muet perd l'écran aussi, à l'heure dite, et ne le
/// reprend pas.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_pilote_muet_perd_l_ecran_pour_de_bon() {
    let mut machine = Machine::new();
    opened(&mut machine, |rig, swap| {
        present(rig, swap, 9).unwrap();
        rig.wait(TENURE_NS - 100_000_000);
        assert_eq!(rig.machine.picture(), Picture::Solid(9));
        rig.wait(600_000_000);
        assert_eq!(rig.machine.picture(), Picture::Firmware);
        assert_eq!(rig.tenure.deadline(), None);
        let writes = rig.machine.writes;
        assert!(present(rig, swap, 10).is_err());
        assert_eq!(swap.present(rig), Err(Doubt::Refused));
        for want in [Want::Show(0), Want::Show(1), Want::Renew] {
            assert!(!rig.want(want));
        }
        assert_eq!(rig.machine.writes, writes);
    });
    machine.assert_given_back("muet");
    machine.assert_erased("muet");
}

/// Un bureau immobile garde l'écran tant que le pilote donne signe de vie,
/// et cela n'écrit rien dans la carte.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_signe_de_vie_garde_l_ecran_sans_rien_ecrire() {
    let mut machine = Machine::new();
    opened(&mut machine, |rig, swap| {
        // Le compositeur tarde : rien n'est montré, le prêt tient quand même.
        let writes = rig.machine.writes;
        for _ in 0..20 {
            rig.wait(RENEW_NS);
            assert_eq!(renew(rig, swap), Ok(()));
        }
        assert_eq!(rig.machine.writes, writes);
        assert_eq!(rig.machine.picture(), Picture::Firmware);
        present(rig, swap, 3).unwrap();
        let writes = rig.machine.writes;
        for _ in 0..20 {
            rig.wait(RENEW_NS);
            assert_eq!(renew(rig, swap), Ok(()));
        }
        assert_eq!(rig.machine.writes, writes);
        assert_eq!(rig.machine.picture(), Picture::Solid(3));
        // Le DMA n'est plus confiné : le signe de vie ne suffit plus.
        rig.machine.faults.unconfined = true;
        assert_eq!(renew(rig, swap), Err(Doubt::Refused));
    });
    machine.assert_given_back("DMA ouvert");
}

/// Une carte qui ne prend plus les adresses, ou une faute au milieu des
/// bascules : l'écran est rendu.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_doute_au_milieu_des_bascules_rend_l_ecran() {
    type Break = fn(&mut Machine);
    let cases: [(Break, Doubt); 3] = [
        (|m| m.card.set(regs::DE_PIPE_ISR, 1 << 7), Doubt::Fault),
        (|m| m.faults.requests = vec![(false, true)], Doubt::NotTaken),
        (|m| m.faults.requests = vec![(true, false)], Doubt::Refused),
    ];
    for (rank, (change, doubt)) in cases.into_iter().enumerate() {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            for color in 1..=5 {
                present(rig, swap, color).unwrap();
            }
            change(rig.machine);
            assert_eq!(present(rig, swap, 6), Err(doubt), "cas {rank}");
            rig.wait(500_000_000);
        });
        machine.assert_given_back(&format!("cas {rank}"));
    }
}

/// Le gestionnaire regarde lui-même l'écran avant d'écrire comme avant de
/// croire un signe de vie, quoi que le pilote demande.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn le_gestionnaire_juge_l_ecran_sans_croire_le_pilote() {
    type Break = fn(&mut Machine);
    let foreign: Break = |m| {
        m.card.set(regs::PLANE_SURF, 0x50_0000);
        m.card.set(regs::PLANE_SURFLIVE, 0x50_0000);
    };
    let fault: Break = |m| m.card.set(regs::DE_PIPE_ISR, 1 << 7);
    for (change, want) in [
        (fault, Want::Renew),
        (fault, Want::Show(1)),
        (foreign, Want::Renew),
        (foreign, Want::Show(1)),
    ] {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            present(rig, swap, 1).unwrap();
            assert!(rig.want(Want::Renew));
            change(rig.machine);
            rig.machine.pause(FRAME);
            assert!(!rig.want(want));
            // Un refus finit le prêt : à rendre aussitôt.
            assert_eq!(rig.tenure.deadline(), Some(rig.machine.now));
            assert_ne!(rig.machine.armed(), IMAGES[1]);
        });
    }
}

/// L'heure passée, la demande est refusée même si le gestionnaire n'a pas
/// encore eu le temps de rendre l'écran ; une horloge muette finit le
/// prêt, rendu au passage suivant ; une première demande sans réponse fait déjà courir le délai.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn le_delai_ne_se_rattrape_pas() {
    for want in [Want::Renew, Want::Show(1)] {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            present(rig, swap, 1).unwrap();
            rig.machine.pause(TENURE_NS);
            assert!(!rig.want(want));
            rig.tenure.tick(rig.machine);
            assert_eq!(rig.last(), Report::Returned);
        });
        machine.assert_given_back("en retard");
    }

    let mut machine = Machine::new();
    opened(&mut machine, |rig, swap| {
        present(rig, swap, 1).unwrap();
        rig.tenure.tick(rig.machine);
        assert_eq!(rig.machine.reports, []);
        rig.machine.faults.clockless = true;
        rig.tenure.tick(rig.machine);
        assert_eq!(rig.machine.reports, [Report::Ended(Doubt::Clock)]);
        assert_eq!(rig.tenure.deadline(), Some(0));
        rig.tenure.tick(rig.machine);
        assert_eq!(rig.last(), Report::Returned);
    });
    machine.assert_given_back("sans heure");

    let mut machine = Machine::new();
    opened(&mut machine, |rig, _| {
        rig.machine.faults.requests = vec![(true, false)];
        assert!(!rig.want(Want::Show(0)));
        assert!(rig.tenure.deadline().is_some());
    });
}

/// L'horloge se tait, s'arrête ou rampe une fois les images prêtées, la carte
/// suivant ou non les adresses : toute attente finit, rien ne reste montré.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_horloge_qui_tombe_en_panne_rend_l_ecran() {
    for rank in 0..3 {
        for deaf in [false, true] {
            let mut machine = Machine::new();
            let what = format!("panne {rank}, sourde {deaf}");
            opened(&mut machine, |rig, swap| {
                present(rig, swap, 1).unwrap();
                rig.machine.faults = Faults {
                    clockless: rank == 0,
                    stopped: rank == 1,
                    creep: rank == 2,
                    deaf,
                    ..Faults::default()
                };
                let mut end = Ok(());
                for color in 1..100 {
                    end = end.and_then(|()| present(rig, swap, color).map(|_| ()));
                }
                assert!(end.is_err(), "{what}");
                swap.ask_back(rig);
                assert_eq!(swap.returned(), !deaf, "{what}");
            });
            assert_eq!(machine.armed(), HOME, "{what}");
        }
    }
}

/// L'image que le pilote croit cachée est revenue à l'écran : il n'y dessine
/// pas (la machine le refuse d'une panique).
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_image_revenue_a_l_ecran_n_est_pas_dessinee() {
    let mut machine = Machine::new();
    opened(&mut machine, |rig, swap| {
        present(rig, swap, 1).unwrap();
        present(rig, swap, 2).unwrap();
        rig.machine.card.set(regs::PLANE_SURF, IMAGES[0]);
        rig.machine.card.set(regs::PLANE_SURFLIVE, IMAGES[0]);
        assert_eq!(present(rig, swap, 3), Err(Doubt::Changed));
    });
}

/// Deux images, un signe de vie, le silence : le chemin entier, assez court
/// pour Miri.
#[test]
fn un_cycle_court_se_rend() {
    let mut machine = Machine::new();
    opened(&mut machine, |rig, swap| {
        present(rig, swap, 1).unwrap();
        present(rig, swap, 2).unwrap();
        rig.pause(RENEW_NS);
        renew(rig, swap).unwrap();
        rig.wait(TENURE_NS + FRAME);
    });
    machine.assert_given_back("cycle court");
}

/// Prêtées, jamais demandées : la table n'attend pas une première image pour
/// être rendue.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn des_images_jamais_montrees_se_rendent_aussi() {
    let mut machine = Machine::new();
    opened(&mut machine, |rig, _| rig.wait(TENURE_NS + FRAME));
    assert_eq!(machine.seen, [Picture::Firmware]);
    machine.assert_given_back("jamais montrées");
}

/// Les bases de la mémoire volée changent : ce qui est projeté n'est plus ce
/// qui a été jugé. Rien ne se pose, rien ne se montre.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn des_bases_deplacees_ferment_tout() {
    let mut machine = Machine::new();
    let gate = machine.gate(First::new(0)).unwrap();
    machine.move_stolen();
    let kept = kept();
    let (_, ready) = gate
        .open(&mut machine, gate.decision(), || true, &kept)
        .unwrap();
    assert_eq!(ready, Err(Doubt::Changed));
    assert_eq!(machine.writes, 0);

    let mut machine = Machine::new();
    opened(&mut machine, |rig, swap| {
        present(rig, swap, 1).unwrap();
        rig.machine.move_stolen();
        let writes = rig.machine.writes;
        for want in [Want::Show(1), Want::Show(0), Want::Renew] {
            assert!(!rig.want(want));
        }
        // La table et les images projetées ne sont peut-être plus celles de la
        // carte : ni le retour ni l'abandon n'y écrivent.
        assert!(!rig.want(Want::Return));
        assert_eq!(rig.last(), Report::Stuck(Stuck::Settings));
        rig.wait(u64::from(TRIES) * (RETRY_NS + FRAME));
        assert_eq!(rig.tenure.deadline(), None);
        assert_eq!(rig.last(), Report::Lost(Stuck::Settings, Pages::Revoked));
        assert_eq!(rig.machine.writes, writes);
    });
}

/// Le signe de vie d'avant la première image ne vaut que si l'écran est bien
/// celui du micrologiciel, sans faute, et rien demandé d'autre.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn le_premier_signe_de_vie_ne_cache_rien() {
    type Break = fn(&mut Rig<'_>);
    let cases: [Break; 8] = [
        // Demandée, puis l'écran d'avant remis par un autre.
        |rig| {
            assert!(rig.want(Want::Show(0)));
            rig.machine.card.set(regs::PLANE_SURF, HOME);
        },
        |rig| rig.machine.move_stolen(),
        |rig| rig.machine.table[(IMAGES[0] >> 12) as usize] = machine::RIVAL,
        |rig| rig.machine.table[(IMAGES[1] >> 12) as usize + 1] = machine::RIVAL,
        |rig| rig.machine.home[1] = machine::RIVAL,
        |rig| {
            rig.machine.faults.requests = vec![(false, false)];
            assert!(!rig.want(Want::Show(0)));
        },
        |rig| rig.machine.card.set(regs::DE_PIPE_ISR, 1 << 7),
        |rig| rig.machine.card.set(regs::PLANE_SURF, 0x50_0000),
    ];
    for change in cases {
        opened(&mut Machine::new(), |rig, _| {
            assert!(rig.want(Want::Renew));
            change(rig);
            assert!(!rig.want(Want::Renew));
        });
    }
    // Une autre décision, ou un DMA qui n'est plus confiné, à cet instant :
    // refusé, et la bonne demande d'après aussi.
    for (other, confined) in [(1, true), (0, false)] {
        opened(&mut Machine::new(), |rig, _| {
            let decision = rig.decision ^ other;
            let asked = rig
                .tenure
                .ask(rig.machine, decision, Want::Renew, || confined);
            assert!(!asked);
            assert!(!rig.want(Want::Renew));
            assert!(matches!(rig.tenure.state(), State::Returning { .. }));
        });
    }
}

/// Une entrée de l'image demandée ou de ses gardes, changée après la pose :
/// ni montrée, ni gardée à l'écran.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_entree_changee_pendant_le_pret_ferme_l_image() {
    for wanted in [0, 1] {
        for (below, above) in [(168, 0), (1, 0), (0, 0), (0, 1), (0, 2), (0, 169)] {
            let mut machine = Machine::new();
            opened(&mut machine, |rig, swap| {
                present(rig, swap, 1).unwrap();
                let index = (IMAGES[wanted] >> 12) + above - below;
                rig.machine.table[index as usize] = machine::RIVAL;
                let want = [Want::Renew, Want::Show(1)][wanted];
                assert!(!rig.want(want), "{wanted} -{below} +{above}");
                assert_eq!(rig.last(), Report::Ended(Doubt::Table));
                assert_eq!(rig.machine.armed(), IMAGES[0]);
            });
        }
    }
}

/// Le compteur s'arrête, les adresses suivent encore. La première demande
/// faite ensuite, image ou signe de vie, est refusée : par le pilote s'il a
/// regardé plus de [`STILL_NS`] après le dernier regard qui a vu un pas, sinon
/// par le gestionnaire, qui attend un pas de plus que son dernier accord.
/// Mesuré avant que l'écran ne soit quitté.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_compteur_arrete_apres_des_bascules_se_voit() {
    let mut told = [0; 2];
    for still in [false, true] {
        for stop in 20..30 {
            let mut machine = Machine::with(Faults {
                stops_after: Some(stop),
                ..Faults::default()
            });
            opened(&mut machine, |rig, swap| {
                let counter = regs::PIPE_FRMCOUNT;
                for turn in 0.. {
                    let before = rig.machine.card.registers[&counter];
                    let done = if still && turn > 5 {
                        rig.pause(RENEW_NS);
                        swap.renew(rig)
                    } else {
                        swap.add_all();
                        swap.present(rig).map(|_| ())
                    };
                    let stopped = before == rig.machine.card.registers[&counter];
                    let Err(doubt) = done else {
                        assert!(!stopped, "{still} {stop} : accordé sans un pas");
                        continue;
                    };
                    let reports = &rig.machine.reports;
                    match doubt {
                        Doubt::Scan => assert_eq!(*reports, [], "{still} {stop}"),
                        Doubt::Refused => {
                            assert_eq!(*reports, [Report::Ended(Doubt::Scan)], "{still} {stop}");
                        }
                        other => panic!("{still} {stop} : {other:?}"),
                    }
                    told[usize::from(doubt == Doubt::Scan)] += 1;
                    break;
                }
            });
        }
    }
    assert!(told.iter().all(|&count| count > 0), "{told:?}");
}

/// N2 : garder veut un pas du compteur depuis le dernier accord. Balayage
/// arrêté, la première demande est refusée, si tôt qu'elle vienne ; sinon, le
/// gestionnaire attend ce pas.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn garder_exige_un_pas_depuis_le_dernier_accord() {
    for shown in [false, true] {
        for wait in [0, 20_000_000, 50_000_000, STILL_NS - 1_000_000] {
            opened(&mut Machine::new(), |rig, swap| {
                if shown {
                    present(rig, swap, 1).unwrap();
                }
                let counter = regs::PIPE_FRMCOUNT;
                assert!(rig.want(Want::Renew));
                for _ in 0..3 {
                    let granted = rig.machine.card.registers[&counter];
                    assert!(rig.want(Want::Renew));
                    assert!(rig.machine.card.registers[&counter] > granted);
                }
                rig.machine.faults.frozen = true;
                rig.machine.pause(wait);
                assert!(!rig.want(Want::Renew), "{shown} {wait}");
                assert_eq!(rig.last(), Report::Ended(Doubt::Scan));
            });
        }
    }
}

/// N1, côté pilote : une heure manquée à n'importe quelle question d'une
/// présentation, la sienne ou celle du gestionnaire, lui fait perdre l'écran.
/// Seule autre issue : la question d'un passage du gestionnaire, une fois la
/// demande accordée ; il finit alors le prêt, et le pilote le voit ensuite.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_heure_manquee_ne_presente_rien() {
    let play = |gap: Option<u32>| {
        opened(&mut Machine::new(), |rig, swap| {
            let began = rig.machine.asked_time;
            rig.machine.faults.gap = gap.map(|gap| began + gap);
            swap.add_all();
            let done = swap.present(rig);
            let ended = matches!(rig.tenure.state(), State::Returning { .. });
            let kept = done.is_ok() && !(ended && swap.present(rig).is_err());
            (kept, rig.machine.asked_time - began)
        })
    };
    let (shown, questions) = play(None);
    assert!(shown);
    for gap in 0..questions {
        assert!(!play(Some(gap)).0, "question {gap}");
    }
}

/// N4 : suspendu en attendant un appel, le pilote a pu perdre l'écran ou
/// l'heure : il ne décide de rien avant de l'avoir revu.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_appel_recu_apres_une_suspension_ne_promet_rien() {
    let hello = Call {
        caller: 1,
        label: gpu::LABEL,
        bytes: 0,
        handles: 0,
        words: [gpu::OP_HELLO, 0, 0, 0],
    };
    let sleep: fn(&mut Rig<'_>) = |rig| rig.wait(3 * TENURE_NS);
    let deaf: fn(&mut Rig<'_>) = |rig| rig.machine.faults.clockless = true;
    for (lose, why) in [(sleep, Doubt::Refused), (deaf, Doubt::Clock)] {
        opened(&mut Machine::new(), |rig, swap| {
            let mut server = Server::new(Some((1, 1)), 0);
            present(rig, swap, 1).unwrap();
            let said = swap.decide(rig, &mut server, &hello);
            assert!(matches!(said, Ok(Action::Reply([gpu::STATUS_OK, ..]))));
            swap.tend(rig).unwrap();
            lose(rig);
            let said = swap.decide(rig, &mut server, &hello);
            let doubt = said.expect_err("écran offert");
            assert!(doubt == why || doubt == Doubt::Changed, "{doubt:?}");
        });
    }
}

/// G2 : l'adresse est écrite et relue, mais la carte ne la prend pas : la
/// demande n'est pas accordée. Prise, elle l'est aussitôt.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn montree_veut_dire_prise_par_la_carte() {
    opened(&mut Machine::new(), |rig, _| {
        assert!(rig.want(Want::Show(0)));
        assert_eq!(rig.machine.live(), IMAGES[0]);
        rig.machine.faults.deaf = true;
        assert!(!rig.want(Want::Show(1)));
        assert_eq!(rig.machine.live(), IMAGES[0]);
        assert!(matches!(rig.last(), Report::Ended(_)));
        assert!(matches!(rig.tenure.state(), State::Returning { .. }));
    });
}

/// La carte balaie notre image, mais un autre en a déjà demandé une autre :
/// elle n'est pas dite montrée.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_image_prise_puis_remplacee_n_est_pas_montree() {
    let mut machine = Machine::with(Faults {
        later: vec![(1, regs::PLANE_SURF, 0x50_0000)],
        ..Faults::default()
    });
    opened(&mut machine, |rig, _| {
        assert!(!rig.want(Want::Show(0)));
        assert_eq!(rig.machine.live(), IMAGES[0]);
        assert_eq!(rig.last(), Report::Ended(Doubt::NotTaken));
    });
}

/// G1 : l'horloge se tait à une seule question, n'importe laquelle, pendant la
/// pose, puis pendant une demande. Ce que voit l'appelant suit l'état où tout a
/// fini ; aucune restitution réussie n'accorde autre chose qu'elle-même.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_heure_manquee_n_accorde_rien() {
    let all = [
        None,
        Some(Want::Renew),
        Some(Want::Show(0)),
        Some(Want::Return),
    ];
    for want in all {
        let kept = kept();
        let play = |machine: &mut Machine| {
            let gate = machine.gate(First::new(0)).unwrap();
            let opened = gate.open(machine, gate.decision(), || true, &kept);
            let (mut tenure, ready) = opened.unwrap();
            let Some(want) = want else {
                return (ready.is_ok(), tenure.state(), 0);
            };
            machine.pause(FRAME);
            let began = machine.asked_time;
            let granted = tenure.ask(machine, gate.decision(), want, || true);
            (granted, tenure.state(), began)
        };
        let mut clean = Machine::new();
        let (granted, _, began) = play(&mut clean);
        assert!(granted);
        let mut refused = 0;
        for gap in 0..clean.asked_time {
            let mut machine = Machine::with(Faults {
                gap: Some(gap),
                ..Faults::default()
            });
            let (granted, state, _) = play(&mut machine);
            let fits = match want {
                None | Some(Want::Renew) => matches!(state, State::Posed { .. }),
                Some(Want::Show(_)) => matches!(state, State::Shown { rank: 0, .. }),
                Some(Want::Return) => state == State::Returned,
            };
            assert_eq!(granted, fits, "{want:?}, question {gap} : {state:?}");
            // Pendant cette demande, aucun accord que « rendre » n'y survit.
            let during = gap >= began || want.is_none();
            assert!(
                !granted || !during || want == Some(Want::Return),
                "{want:?} {gap}"
            );
            if let State::Returning { debt, .. } = state {
                assert!(!during || debt.tries == 0, "{want:?} {gap} : {debt:?}");
            }
            refused += u32::from(!granted);
        }
        assert!(refused > 0, "{want:?}");
    }
}

/// I1 : admise avant l'échéance, la demande n'est satisfaite qu'après : refusée,
/// et aucune adresse n'est écrite.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn l_echeance_court_pendant_la_demande() {
    for want in [Want::Renew, Want::Show(0)] {
        opened(&mut Machine::new(), |rig, _| {
            rig.machine.pause(TENURE_NS - 100_000_000);
            let next = rig.machine.reads.len() + 2;
            rig.machine.faults.stall = Some((next, 3 * TENURE_NS));
            assert!(!rig.want(want), "{want:?}");
            assert_eq!(rig.last(), Report::Ended(Doubt::Late), "{want:?}");
            assert_eq!(rig.machine.demands, 0, "{want:?}");
        });
    }
}

/// I2 : tant que l'écran est celui du micrologiciel, montrer relit les deux
/// images et la sienne ; après, un retour impossible ne se verrait que trop
/// tard.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn la_premiere_image_relit_tout() {
    let cases: [fn(&mut Machine); 4] = [
        |m| m.table[(IMAGES[0] >> 12) as usize] = machine::RIVAL,
        |m| m.table[(IMAGES[1] >> 12) as usize] = machine::RIVAL,
        |m| m.home[0] = machine::RIVAL,
        |m| m.home[1] = machine::RIVAL,
    ];
    for change in cases {
        opened(&mut Machine::new(), |rig, _| {
            change(rig.machine);
            assert!(!rig.want(Want::Show(0)));
            assert_eq!(rig.last(), Report::Ended(Doubt::Table));
            assert_eq!(rig.machine.demands, 0);
        });
    }
}

/// I5 : sans heure, trente demandes de rendre devant une carte dérangée
/// n'usent aucun essai, et la première seule relit la carte : l'attente entre deux
/// ne peut pas se faire. L'heure et la carte revenues, tout se rend.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn sans_heure_les_essais_ne_s_usent_pas() {
    let mut machine = Machine::new();
    opened(&mut machine, |rig, _| {
        rig.machine.faults.clockless = true;
        let stride = rig.machine.card.registers[&regs::PLANE_STRIDE];
        rig.machine.card.set(regs::PLANE_STRIDE, 5);
        assert!(!rig.want(Want::Renew));
        assert!(!rig.want(Want::Return));
        let once = rig.machine.reads.len();
        for _ in 0..3 * TRIES {
            assert!(!rig.want(Want::Return));
        }
        assert_eq!(rig.machine.reads.len(), once);
        rig.machine.card.set(regs::PLANE_STRIDE, stride);
        rig.machine.faults.clockless = false;
        rig.wait(3 * RETRY_NS);
        let said = [
            Report::Ended(Doubt::Clock),
            Report::Stuck(Stuck::Settings),
            Report::Returned,
        ];
        assert_eq!(rig.machine.reports, said);
    });
    machine.assert_given_back("heure revenue");
}

/// I6 : le pilote sans heure ne sait plus s'il tient l'écran. Il le dit perdu,
/// au lieu d'attendre une échéance qui ne vient pas ; sinon, il donne signe de
/// vie à l'heure, et pas avant.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn le_pilote_sans_heure_perd_l_ecran() {
    opened(&mut Machine::new(), |rig, swap| {
        let first = swap.tend(rig).unwrap();
        assert_eq!(first, rig.machine.now + RENEW_NS);
        let asked = rig.machine.reads.len();
        assert_eq!(swap.tend(rig), Ok(first));
        assert_eq!(rig.machine.reads.len(), asked);
        rig.pause(RENEW_NS);
        assert_eq!(swap.tend(rig), Ok(first + RENEW_NS));
        // Une image montrée vaut un signe de vie.
        rig.pause(RENEW_NS - FRAME);
        present(rig, swap, 1).unwrap();
        rig.pause(2 * FRAME);
        rig.demanded = 0;
        assert!(swap.tend(rig).unwrap() > rig.machine.now);
        assert_eq!(rig.demanded, 0);
        rig.machine.faults.clockless = true;
        assert_eq!(swap.tend(rig), Err(Doubt::Clock));
        assert!(!swap.returned());
        rig.machine.faults.clockless = false;
        assert_eq!(swap.tend(rig), Err(Doubt::Refused));
        assert!(swap.leave(rig));
    });
}

/// I4 : un doute se rend sans interroger de nouveau le gestionnaire :
/// le service répond d'abord. Si le gestionnaire est mort et non figé, seul le
/// signe de vie l'apprend au pilote : une image présentée avant lui le tue, et
/// personne ne dit l'écran perdu (dette D11).
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_doute_se_dit_avant_de_quitter() {
    for (renewed, dead) in [(false, false), (true, false), (false, true), (true, true)] {
        opened(&mut Machine::new(), |rig, swap| {
            present(rig, swap, 5).unwrap();
            if dead {
                rig.bury();
            }
            rig.orphan = true;
            rig.demanded = 0;
            swap.add_all();
            let failed = rig.play(|rig| {
                if renewed {
                    swap.renew(rig).is_err()
                } else {
                    swap.present(rig).is_err()
                }
            });
            // Sans gestionnaire, personne n'efface la dernière image.
            assert_eq!(rig.machine.picture(), Picture::Solid(5));
            if dead && !renewed {
                assert_eq!((failed, rig.demanded), (None, 0));
                return;
            }
            assert!(failed == Some(true) && !swap.returned());
            assert_eq!(rig.demanded, 1);
            assert!(!swap.leave(rig));
            assert_eq!(rig.demanded, 2);
            assert_eq!(rig.machine.picture(), Picture::Solid(5));
        });
    }
}

/// Le dixième essai de rendre, manqué par l'écran, par le noyau ou par une
/// mémoire qui ne s'efface pas : une heure manquée à n'importe quelle question,
/// attentes comprises, et il ne compte pas. L'heure revenue, il finit le prêt.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_heure_manquee_ne_compte_pas_l_essai() {
    let breaks: [fn(&mut Machine); 3] = [
        |machine| machine.card.set(regs::PLANE_STRIDE, 5),
        |machine| machine.faults.unrevoked = u32::MAX,
        |machine| machine.faults.lost = Some((IMAGES_AT[0] + 8, IMAGES_AT[0] + 16)),
    ];
    let over = |state| matches!(state, State::Lost(_) | State::Owing { .. });
    for (rank, change) in breaks.into_iter().enumerate() {
        let play = |gap: Option<u32>| {
            opened(&mut Machine::new(), |rig, swap| {
                present(rig, swap, 1).unwrap();
                change(rig.machine);
                for _ in 1..TRIES {
                    assert!(!rig.want(Want::Return));
                    rig.machine.pause(RETRY_NS);
                }
                let began = rig.machine.asked_time;
                rig.machine.faults.gap = gap.map(|gap| began + gap);
                assert!(!rig.want(Want::Return));
                let (state, asked) = (rig.tenure.state(), rig.machine.asked_time - began);
                rig.machine.pause(RETRY_NS);
                assert!(!rig.want(Want::Return));
                let end = rig.tenure.state();
                assert!(over(end), "{rank} {gap:?} : {end:?}");
                (state, asked)
            })
        };
        let (state, questions) = play(None);
        assert!(over(state), "{rank} : {state:?}");
        for gap in 0..questions {
            let (state, _) = play(Some(gap));
            let kept = matches!(state, State::Returning { debt, .. } if debt.tries == TRIES - 1);
            assert!(kept, "cas {rank}, question {gap} : {state:?}");
        }
    }
}

/// Dix essais de rendre l'écran, à 200 ms l'un de l'autre au moins, quoi que
/// le pilote redemande ; ensuite plus une écriture.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn redemander_ne_donne_pas_d_essai_de_plus() {
    let mut machine = Machine::new();
    opened(&mut machine, |rig, swap| {
        present(rig, swap, 1).unwrap();
        rig.machine.faults.deaf = true;
        let before = rig.machine.demands;
        let mut last = None;
        for _ in 0..2_000 {
            let made = rig.machine.demands;
            let now = rig.machine.now;
            assert!(!rig.want(Want::Return));
            if rig.machine.demands != made {
                assert!(last.is_none_or(|last| now - last >= RETRY_NS));
                last = Some(rig.machine.now);
            }
            rig.machine.pause(FRAME / 4);
        }
        assert_eq!(rig.machine.demands - before, TRIES);
        assert_eq!(rig.tenure.deadline(), None);
    });
}

/// Une carte qui ne rend pas l'écran : le gestionnaire réessaie seul, dix
/// fois, puis s'arrête et le dit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn le_gestionnaire_reessaie_puis_le_dit() {
    for heals in [true, false] {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            present(rig, swap, 8).unwrap();
            rig.machine.faults.deaf = true;
            assert!(!swap.leave(rig));
            assert!(rig.tenure.deadline().is_some());
            rig.wait(FRAME);
            // Reprise au pilote, mais encore balayée : pas effacée d'ici là.
            assert_eq!(rig.machine.picture(), Picture::Solid(8));
            assert!(rig.machine.revoked);
            rig.wait(1_000_000_000);
            rig.machine.faults.deaf = !heals;
            for _ in 0..TRIES {
                rig.machine.pause(500_000_000);
                rig.tenure.tick(rig.machine);
            }
            assert_eq!(rig.last() == Report::Returned, heals);
            assert_eq!(rig.tenure.deadline(), None);
            let left = [Picture::Solid(0), Picture::Firmware][usize::from(heals)];
            assert_eq!(rig.machine.picture(), left);
        });
        if heals {
            machine.assert_given_back("carte revenue");
        }
        machine.assert_erased("fin des essais");
    }
}

/// La mémoire volée a changé de place : ni le pilote ni le gestionnaire n'écrivent
/// plus rien dans des pages qui sont peut-être à un autre ; changée pendant l'attente
/// du retour, la table n'est pas rendue non plus.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn dans_une_memoire_deplacee_plus_rien_ne_s_ecrit() {
    let end = IMAGES_AT[1] + u64::from(PAGES) * 4096;
    let pixels = |machine: &mut Machine| -> Vec<_> {
        let words = (IMAGES_AT[0]..end).step_by(8);
        words.map(|at| machine.peek(at)).collect()
    };
    opened(&mut Machine::new(), |rig, swap| {
        present(rig, swap, 1).unwrap();
        present(rig, swap, 2).unwrap();
        rig.machine.move_stolen();
        let before = pixels(rig.machine);
        assert_eq!(present(rig, swap, 3), Err(Doubt::Changed));
        assert!(!swap.ask_back(rig));
        assert!(pixels(rig.machine) == before);
    });
    opened(&mut Machine::new(), |rig, swap| {
        present(rig, swap, 1).unwrap();
        rig.machine.faults.returning = Some(Machine::move_stolen);
        assert!(!swap.leave(rig));
        assert_eq!(rig.last(), Report::Stuck(Stuck::Dirty));
        assert_eq!(rig.machine.posed(), machine::COUNT);
    });
}

/// Une seule lecture de travers suffit, et ne s'oublie pas : la demande est
/// refusée, les suivantes aussi, et tout est rendu.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_lecture_defavorable_ne_s_oublie_pas() {
    for wanted in [0, 1] {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            present(rig, swap, 1).unwrap();
            rig.machine.faults.glitch = Some(IMAGES[wanted] >> 12);
            let writes = rig.machine.writes;
            assert!(!rig.want([Want::Renew, Want::Show(1)][wanted]));
            assert_eq!(rig.machine.faults.glitch, None, "jamais lue");
            for want in [Want::Show(1), Want::Renew] {
                assert!(!rig.want(want));
            }
            assert_eq!(rig.machine.writes, writes);
            // Rendu sans attendre l'échéance.
            rig.tenure.tick(rig.machine);
            assert_eq!(rig.last(), Report::Returned);
        });
        machine.assert_given_back("lecture de travers");
    }
}

/// Le pilote est suspendu n'importe où, l'écran rendu sans lui, ses images
/// reprises et effacées. S'il reprend au milieu d'une copie, il meurt avant
/// d'écrire ; sinon il comprend. Rien ne reste derrière lui.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_copie_reprise_apres_le_retour_n_ecrit_rien() {
    fn life(rig: &mut Rig<'_>, swap: &mut Swap) {
        present(rig, swap, 1).unwrap();
        present(rig, swap, 2).unwrap();
    }
    let (start, end) = opened(&mut Machine::new(), |rig, swap| {
        life(rig, swap);
        let start = rig.accesses;
        present(rig, swap, 3).unwrap();
        (start, rig.accesses)
    });
    let (mut killed, mut told) = (0, 0);
    for at in start..end {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            life(rig, swap);
            rig.asleep = Some((at, TENURE_NS + 500_000_000));
            // Suspendu tout à la fin, il ne l'apprend qu'au signe suivant.
            let last = rig.play(|rig| present(rig, swap, 3).and_then(|_| renew(rig, swap)));
            match last {
                None => killed += 1,
                Some(end) => {
                    assert!(end.is_err() && swap.returned(), "{at}");
                    told += 1;
                }
            }
        });
        machine.assert_given_back(&format!("suspendu à {at}"));
        machine.assert_erased(&format!("suspendu à {at}"));
    }
    assert!(killed > 20 && told > 5, "{killed} {told}");
}

/// Un noyau qui refuse un temps de reprendre les images : la table attend, rien
/// n'est effacé ni dit rendu. S'il refuse dix fois, le prêt est abandonné, et le
/// journal le dit ; les images se redemandent quand même, sans plus attendre
/// qu'elles soient reprises, et s'effacent dès qu'elles le sont, une minute après
/// ici. L'écran revu entre-temps, la table se rend aussi ; perdu, rien d'autre n'est
/// écrit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn sans_reprise_rien_n_est_rendu_ni_efface() {
    for (refusals, deaf) in [(3, false), (u32::MAX, false), (u32::MAX, true)] {
        let mut machine = Machine::new();
        let what = format!("{refusals} refus, sourde {deaf}");
        opened(&mut machine, |rig, swap| {
            present(rig, swap, 8).unwrap();
            rig.machine.faults.unrevoked = refusals;
            rig.machine.faults.deaf = deaf;
            let stuck = [Stuck::Lent, Stuck::Unconfirmed][usize::from(deaf)];
            assert!(!swap.leave(rig));
            assert_eq!(rig.last(), Report::Stuck(stuck));
            let kept = rig.machine.peek(IMAGES_AT[0]);
            assert_eq!(kept, 0x8_0000_0008);
            // L'écran, lui, est rendu.
            assert_eq!(rig.machine.picture() == Picture::Firmware, !deaf);
            assert_eq!(rig.machine.posed(), machine::COUNT);
            rig.wait(u64::from(TRIES) * (RETRY_NS + 6 * CONFIRM_NS));
            if refusals == 3 {
                assert!(rig.tenure.deadline().is_none() && swap.ask_back(rig));
                return;
            }
            let lost = Report::Lost(stuck, Pages::Lent);
            assert_eq!(rig.last(), lost);
            assert!(!swap.ask_back(rig));
            let shown = rig.machine.armed();
            let before = rig.machine.asked_back.len();
            rig.wait(60_000_000_000);
            assert_eq!(rig.last(), lost);
            assert_eq!(rig.machine.peek(IMAGES_AT[0]), kept);
            assert_eq!(rig.machine.posed(), machine::COUNT);
            let asked = &rig.machine.asked_back;
            assert!(asked.len() > before + 100, "{}", asked.len());
            // Dix essais attendent la fin ; les demandes d'après, non.
            let lingers = asked.iter().filter(|(_, linger)| *linger).count();
            assert_eq!(lingers, TRIES as usize);
            assert!(asked.windows(2).all(|two| two[1].0 - two[0].0 >= RETRY_NS));
            rig.machine.faults.unrevoked = 0;
            rig.wait(2 * RETRY_NS + 6 * CONFIRM_NS);
            assert_eq!(rig.tenure.deadline(), None);
            assert_eq!(rig.machine.armed(), shown);
            if deaf {
                assert_eq!(rig.last(), Report::Lost(stuck, Pages::Erased));
                assert_eq!(rig.tenure.state(), State::Lost(Pages::Erased));
                assert_eq!(rig.machine.posed(), machine::COUNT);
            } else {
                assert_eq!(rig.last(), Report::Returned);
            }
            assert_eq!(swap.ask_back(rig), !deaf);
        });
        machine.assert_erased(&what);
        if !deaf {
            machine.assert_given_back(&what);
        }
    }
}

/// Ni horloge ni attente : un premier essai, puis plus une seule demande, car rien ne
/// dirait que la précédente est assez loin. L'heure revenue, elles reprennent, à
/// 200 ms au moins, même si toute attente est encore refusée : une reprise finie se
/// voit. L'écran, lui, ne se confirme qu'en attendant.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn sans_heure_ni_attente_rien_ne_se_redemande() {
    for (abandoned, sleepless) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut machine = Machine::new();
        let what = format!("abandonné {abandoned}, attente refusée {sleepless}");
        opened(&mut machine, |rig, swap| {
            present(rig, swap, 8).unwrap();
            rig.machine.faults.unrevoked = u32::MAX;
            if abandoned {
                swap.leave(rig);
                rig.wait(u64::from(TRIES) * (RETRY_NS + 2 * CONFIRM_NS));
                assert!(matches!(rig.tenure.state(), State::Owing { .. }));
            }
            let before = rig.machine.asked_back.len();
            rig.machine.faults.clockless = true;
            rig.machine.faults.sleepless = true;
            for _ in 0..1_000 {
                rig.tenure.tick(rig.machine);
            }
            let first = usize::from(!abandoned);
            assert_eq!(rig.machine.asked_back.len(), before + first, "{what}");
            assert!(rig.tenure.deadline().is_some());
            rig.machine.faults.clockless = false;
            rig.machine.faults.sleepless = sleepless;
            let wait = |rig: &mut machine::Rig<'_>, ns: u64| {
                for _ in 0..ns / FRAME {
                    rig.machine.pass(FRAME);
                    rig.tenure.tick(rig.machine);
                }
            };
            wait(rig, 5 * RETRY_NS);
            let asked = &rig.machine.asked_back;
            assert!(asked.len() > before + first + 1, "{what} : {asked:?}");
            assert!(asked.windows(2).all(|two| two[1].0 - two[0].0 >= RETRY_NS));
            rig.machine.faults.unrevoked = 0;
            wait(rig, u64::from(TRIES) * (RETRY_NS + 2 * CONFIRM_NS));
            assert!(rig.machine.revoked, "{what}");
            // Pas abandonné : ces essais ne comptent pas, et tout se rend dès qu'attendre
            // se peut. Abandonné : c'est la fin, images effacées, écran non confirmé.
            rig.machine.faults.sleepless = false;
            wait(rig, 2 * (RETRY_NS + 2 * CONFIRM_NS));
            assert_eq!(rig.tenure.deadline(), None, "{what}");
        });
        machine.assert_erased(&what);
        if !(abandoned && sleepless) {
            machine.assert_given_back(&what);
        }
    }
}

/// L'effacement rend la main après chaque tranche, sans rien accorder ni rendre
/// la table ; le pilote demande encore, ou se tait, et tout finit rendu.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn l_effacement_rend_la_main_entre_deux_tranches() {
    const WORDS: u64 = PAGES as u64 * 2 * 512;
    for (slice, asking) in [(512, true), (512, false), (700, true), (WORDS, true)] {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            present(rig, swap, 8).unwrap();
            rig.tenure.sliced(slice);
            let turns = WORDS.div_ceil(slice);
            for turn in 1..=turns {
                let before = rig.machine.writes;
                let done = if asking || turn == 1 {
                    rig.want(Want::Return)
                } else {
                    // Un autre que « rendre » n'obtient rien, et n'avance rien.
                    assert!(!rig.want(Want::Renew));
                    assert_eq!(rig.machine.writes, before);
                    rig.tenure.tick(rig.machine);
                    rig.tenure.state() == State::Returned
                };
                assert_eq!(done, turn == turns, "tranche {turn} de {turns}");
                if !done {
                    let wrote = u64::from(rig.machine.writes - before);
                    // Plus l'adresse de l'image du micrologiciel.
                    assert!(wrote <= slice + 1, "{wrote}");
                    assert_eq!(rig.tenure.deadline(), Some(0));
                    assert_eq!(rig.machine.posed(), machine::COUNT);
                    assert_eq!(rig.machine.picture(), Picture::Firmware);
                }
            }
            assert!(swap.leave(rig));
        });
        machine.assert_given_back("tranches");
    }
}

/// La mémoire volée change de place entre deux tranches : plus rien ne s'y
/// écrit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn la_memoire_deplacee_entre_deux_tranches_ne_s_ecrit_plus() {
    opened(&mut Machine::new(), |rig, swap| {
        present(rig, swap, 8).unwrap();
        rig.tenure.sliced(1024);
        assert!(!rig.want(Want::Return));
        rig.machine.move_stolen();
        let before = rig.machine.writes;
        rig.tenure.tick(rig.machine);
        assert_eq!(rig.machine.writes, before);
        assert!(matches!(rig.tenure.state(), State::Returning { .. }));
        assert_eq!(rig.last(), Report::Stuck(Stuck::Dirty));
    });
}

/// Un seul mot qui ne s'efface pas, où qu'il soit : l'écran est rendu, pas la
/// table, et la fin dit ce qui reste.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn des_images_qui_ne_s_effacent_pas_se_disent() {
    let words = [0, 8, 2048, 3840, 0x1008].map(|at| IMAGES_AT[0] + at);
    for at in words {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            present(rig, swap, 8).unwrap();
            rig.machine.faults.lost = Some((at, at + 8));
            assert!(!swap.leave(rig), "{at:#x}");
            assert_eq!(rig.last(), Report::Stuck(Stuck::Dirty));
            rig.wait(u64::from(TRIES) * (RETRY_NS + 2 * CONFIRM_NS));
            assert_eq!(rig.last(), Report::Lost(Stuck::Dirty, Pages::Revoked));
            assert_eq!(rig.machine.picture(), Picture::Firmware);
            assert_eq!(rig.machine.posed(), machine::COUNT);
        });
    }
}

/// L'adresse est revenue, le balayage n'est pas vu : l'écran reste perdu pour
/// le compositeur, jusqu'à ce que le gestionnaire le confirme.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_ecran_non_confirme_reste_perdu() {
    for heals in [true, false] {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            present(rig, swap, 1).unwrap();
            rig.machine.faults.countless = true;
            assert!(!swap.leave(rig));
            assert_eq!((rig.machine.armed(), rig.machine.live()), (HOME, HOME));
            for _ in 0..3 {
                assert!(!swap.ask_back(rig));
                rig.wait(RETRY_NS);
            }
            rig.machine.faults.countless = !heals;
            rig.wait(u64::from(TRIES) * (RETRY_NS + 2 * CONFIRM_NS));
            assert_eq!(rig.tenure.deadline(), None);
            // Le compteur revenu après l'abandon ne prouve plus rien.
            rig.machine.faults.countless = false;
            rig.wait(FRAME * 10);
            assert_eq!(swap.ask_back(rig), heals);
            assert_eq!(swap.returned(), heals);
        });
    }
}

/// Le dernier essai se dit, et une seule fois, même joué par une demande du
/// pilote et non par l'échéance.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn la_fin_se_dit_quel_que_soit_le_dernier_essai() {
    for heals in [false, true] {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            present(rig, swap, 1).unwrap();
            rig.machine.faults.deaf = true;
            for rank in 0..2 * TRIES {
                rig.machine.faults.deaf = !(heals && rank == 4);
                rig.want(Want::Return);
                rig.machine.pause(RETRY_NS);
            }
            let stuck = Stuck::Unconfirmed;
            let end = if heals {
                Report::Returned
            } else {
                Report::Lost(stuck, Pages::Erased)
            };
            assert_eq!(rig.machine.reports, [Report::Stuck(stuck), end]);
        });
    }
}

/// Un pilote mort devant une carte sourde : le gestionnaire seul fait ses dix
/// essais, puis efface les images qu'il a reprises : l'écran est perdu, son
/// contenu n'y reste pas.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn l_abandon_efface_les_images_reprises() {
    let mut machine = Machine::new();
    opened(&mut machine, |rig, swap| {
        present(rig, swap, 8).unwrap();
        rig.machine.faults.deaf = true;
        let writes = rig.machine.writes;
        rig.wait(TENURE_NS + u64::from(TRIES) * (RETRY_NS + 2 * CONFIRM_NS));
        let end = Report::Lost(Stuck::Unconfirmed, Pages::Erased);
        assert_eq!(rig.last(), end);
        assert_eq!(rig.tenure.deadline(), None);
        // Une adresse par essai et un seul effacement, rien d'autre.
        let words = 2 * PAGES * 4096 / 8;
        assert_eq!(rig.machine.writes - writes, TRIES + words);
        assert_eq!(rig.machine.picture(), Picture::Solid(0));
    });
    machine.assert_erased("abandon");
}

/// Suspendu entre le compteur et l'adresse pendant plusieurs
/// rafraîchissements, le pilote ne compte pas ceux d'avant la prise.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn les_rafraichissements_d_avant_l_adresse_ne_comptent_pas() {
    for late in 0..9 {
        let mut machine = Machine::with(Faults {
            late,
            nap: Some(u64::from(late + 1) * FRAME),
            ..Faults::default()
        });
        opened(&mut machine, |rig, swap| {
            present(rig, swap, 1).unwrap();
            assert_eq!(rig.machine.faults.nap, None);
            assert!(rig.machine.held >= 2, "{late} : {}", rig.machine.held);
        });
    }
}

/// De même au retour : un rafraîchissement prend l'image du micrologiciel, et
/// trois autres sont comptés avant de la croire.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn le_retour_ne_compte_pas_les_rafraichissements_d_avant() {
    for frames in 1..6 {
        opened(&mut Machine::new(), |rig, swap| {
            present(rig, swap, 1).unwrap();
            rig.machine.faults.nap = Some(frames * FRAME);
            assert!(rig.want(Want::Return));
            assert_eq!(rig.machine.faults.nap, None);
            assert!(rig.machine.back >= Some(4), "{:?}", rig.machine.back);
        });
    }
}

/// La carte prend la première image, puis dit ne pas pouvoir la lire : le
/// pilote la quitte sans attendre l'image suivante.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_faute_apres_la_premiere_image_se_voit_aussitot() {
    let mut machine = Machine::with(Faults {
        later: vec![(2, regs::DE_PIPE_ISR, 1 << 7)],
        ..Faults::default()
    });
    opened(&mut machine, |rig, swap| {
        swap.add_all();
        assert_eq!(swap.present(rig), Err(Doubt::Fault));
    });
}

/// À toute fréquence acceptée, l'image et le retour se confirment, où que
/// commence l'attente ; les autres sont refusées avant toute écriture.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn toute_frequence_acceptee_se_confirme() {
    let mut accepted = 0;
    for period in (4..=110).step_by(3).chain([50, 55, 62, 66, 83, 100]) {
        for phase in 0..8 {
            let mut machine = Machine::new();
            machine.period = period * 1_000_000;
            machine.now += machine.period * phase / 8;
            // Le pilote et le gestionnaire comptent chacun de son côté, et
            // chacun refuse sans rien écrire.
            let mut twin = machine.clone();
            let gate = twin.gate(First::new(0)).unwrap();
            let kept = kept();
            let opened_twin = gate.open(&mut twin, gate.decision(), || true, &kept);
            let lent = opened_twin.unwrap().1;
            if lent.is_err() {
                assert_eq!((lent, twin.writes), (Err(Doubt::Rate), 0), "{period}");
            }
            if period > 50 {
                assert!(lent.is_err(), "{period} prêtée");
            }
            if survey(&mut machine.clone()).verdict.is_err() || lent.is_err() {
                assert!(period > 41, "{period} refusée");
                continue;
            }
            assert!(period <= 50, "{period} acceptée");
            accepted += 1;
            let what = format!("{period} ms, phase {phase}");
            opened(&mut machine, |rig, swap| {
                for color in 1..=3 {
                    assert!(present(rig, swap, color).is_ok(), "{what}");
                }
                assert!(swap.leave(rig), "{what}");
            });
            machine.assert_given_back(&what);
        }
    }
    assert!(accepted > 100, "{accepted}");
}

/// Un pilote hostile demande n'importe quoi, n'importe quand : la machine
/// refuse toute écriture déplacée, l'écran ne montre que l'image du
/// micrologiciel ou celles qui lui sont prêtées, et tout finit rendu. Une fois
/// sur trois, un mot de ses images ne s'efface plus : jamais « rendu » alors.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn fuzz_un_pilote_hostile_n_obtient_que_ses_images() {
    let mut start = Machine::new();
    let gate = start.gate(First::new(0)).unwrap();
    let kept = kept();
    campaign("igd-pilote-hostile", |source| {
        if source.below(8) != 0 {
            return;
        }
        let mut machine = start.clone();
        let broken = source.below(3) == 0;
        let words = u64::from(PAGES) * 2 * 512;
        let word = IMAGES_AT[0] + 8 * source.below(words);
        let decision = gate.decision();
        let opened = gate.open(&mut machine, decision, || true, &kept);
        let (mut tenure, ready) = opened.unwrap();
        assert_eq!(ready, Ok(()));
        // Ce que le pilote y a dessiné.
        machine.poke(word, 5);
        machine.faults.lost = broken.then_some((word, word + 8));
        for _ in 0..source.below(40) {
            let want = match source.below(8) {
                0 => Want::Return,
                1 | 2 => Want::Renew,
                3 | 4 => Want::Show(0),
                5 | 6 => Want::Show(1),
                _ => Want::Show(source.byte()),
            };
            let other = u64::from(source.below(20) == 0);
            let confined = source.below(10) != 0;
            let granted = tenure.ask(&mut machine, decision ^ other, want, || confined);
            assert!(!granted || other == 0, "{want:?}");
            assert!(!granted || !matches!(want, Want::Show(2..)), "{want:?}");
            machine.pause(source.below(3) * FRAME * 40 + source.below(2) * FRAME);
            tenure.tick(&mut machine);
            let live = machine.card.registers[&regs::PLANE_SURFLIVE];
            assert!(live == HOME || IMAGES.contains(&live));
        }
        machine.pause(TENURE_NS);
        tenure.tick(&mut machine);
        assert_eq!(tenure.state() == State::Returned, !broken);
        assert_eq!(machine.picture(), Picture::Firmware);
        if !broken {
            machine.assert_given_back("pilote hostile");
        }
    });
}

/// G5, G7 : le pilote a pris l'une de nos places pour l'image du micrologiciel,
/// ou lu la mémoire volée ailleurs. Il emprunte avec sa décision : rien ne lui
/// est prêté, rien n'est écrit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn deux_releves_divergents_ne_font_pas_d_emprunt() {
    let theirs: fn(&mut Machine) = |seen| {
        seen.card.set(regs::PLANE_SURF, IMAGES[0]);
        seen.card.set(regs::PLANE_SURFLIVE, IMAGES[0]);
    };
    for change in [theirs, Machine::move_stolen] {
        let mut seen = Machine::new();
        change(&mut seen);
        let mut machine = Machine::new();
        assert!(split(seen, &mut machine, |_, _| ()).is_none());
        assert_eq!(machine.writes, 0);
        assert_eq!(machine.seen, [Picture::Firmware]);
    }
}

/// G6 : rien n'a jamais été montré, et le balayage s'arrête après la pose.
/// L'image du micrologiciel a beau être la seule demandée, personne ne l'a vue
/// revenir : l'écran n'est pas dit rendu.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn sans_image_montree_le_balayage_se_confirme_aussi() {
    let mut machine = Machine::new();
    opened(&mut machine, |rig, swap| {
        rig.machine.faults.frozen = true;
        rig.pause(300_000_000);
        while renew(rig, swap).is_ok() {
            rig.pause(300_000_000);
        }
        assert!(!swap.ask_back(rig));
        assert!(!rig.machine.reports.contains(&Report::Returned));
        rig.wait(u64::from(TRIES) * (RETRY_NS + 2 * CONFIRM_NS));
        let end = Report::Lost(Stuck::Unconfirmed, Pages::Erased);
        assert_eq!(rig.last(), end);
        assert_eq!(rig.tenure.state(), State::Lost(Pages::Erased));
        assert_eq!(rig.machine.posed(), machine::COUNT);
    });
}

/// I14 : l'écran change pendant la toute dernière lecture d'un signe de vie.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn le_dernier_regard_compte_aussi() {
    for shown in [false, true] {
        opened(&mut Machine::new(), |rig, swap| {
            if shown {
                present(rig, swap, 1).unwrap();
            }
            let mut probe = rig.machine.clone();
            assert!(rig.want(Want::Renew));
            let last = |wanted: u32| {
                let mut reads = rig.machine.reads.iter();
                reads.rposition(|&at| at == wanted).unwrap()
            };
            let at = last(regs::PLANE_SURF).min(last(regs::PLANE_SURFLIVE));
            probe.faults.at_read = Some((at, regs::PLANE_SURF, 0x50_0000));
            *rig.machine = probe;
            assert!(!rig.want(Want::Renew), "{shown}");
        });
    }
}

/// Une de nos images à l'écran sans que personne ne l'ait demandée : un autre
/// tient l'écran, et rien n'est dit rendu.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_image_montree_par_un_autre_n_est_pas_a_nous() {
    opened(&mut Machine::new(), |rig, _| {
        rig.machine.card.set(regs::PLANE_SURF, IMAGES[0]);
        rig.machine.card.set(regs::PLANE_SURFLIVE, IMAGES[0]);
        assert!(!rig.want(Want::Return));
        assert_eq!(rig.last(), Report::Stuck(Stuck::Foreign));
    });
}

/// L'écran quitté, le pilote ne regarde plus la carte et ne demande plus rien.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn l_ecran_quitte_ne_se_reprend_pas() {
    for deaf in [false, true] {
        opened(&mut Machine::new(), |rig, swap| {
            present(rig, swap, 1).unwrap();
            rig.machine.faults.deaf = deaf;
            assert_eq!(swap.leave(rig), !deaf);
            let accesses = rig.accesses;
            assert_eq!(swap.renew(rig), Err(Doubt::Refused));
            assert_eq!(swap.present(rig), Err(Doubt::Refused));
            assert_eq!(swap.tend(rig), Err(Doubt::Refused));
            assert_eq!(rig.accesses, accesses);
            // Quitter encore n'efface pas une seconde fois : ces pages sont
            // peut-être déjà à un autre.
            rig.machine.poke(IMAGES_AT[0], 5);
            assert_eq!(swap.leave(rig), !deaf);
            assert_eq!(rig.machine.peek(IMAGES_AT[0]), 5);
        });
    }
}

/// I17 : une confirmation reçue reste acquise, le gestionnaire mort ensuite.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_confirmation_recue_ne_se_perd_pas() {
    opened(&mut Machine::new(), |rig, swap| {
        present(rig, swap, 1).unwrap();
        assert!(swap.leave(rig));
        rig.orphan = true;
        assert!(swap.returned() && swap.ask_back(rig) && swap.leave(rig));
    });
}

/// Une carte simulée sans défaut, pour comparer.
#[test]
fn la_machine_part_de_l_image_du_micrologiciel() {
    let machine = Machine::with(Faults::default());
    assert_eq!(machine.seen, [Picture::Firmware]);
}
