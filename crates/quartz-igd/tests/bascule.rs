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
    CONFIRM_NS, Doubt, First, Kept, RENEW_NS, RETRY_NS, Report, State, Stuck, Swap, TENURE_NS,
    TRIES, Want,
};
use quartz_igd::{Clock, ENTRIES_MAX, regs, survey};

const FRAME: u64 = 16_000_000;

fn kept() -> Box<Kept> {
    let table: Vec<_> = (0..ENTRIES_MAX).map(|_| AtomicU64::new(0)).collect();
    table.try_into().unwrap()
}

/// Ouvre la carte, et confie le pilote et son gestionnaire à `play`.
fn opened<T>(machine: &mut Machine, play: impl FnOnce(&mut Rig<'_>, &mut Swap) -> T) -> T {
    let seen = machine.clone();
    split(seen, machine, play)
}

/// De même, mais le pilote a relevé `seen` et le gestionnaire jugé `machine` ;
/// le premier n'a présenté sa décision qu'après.
fn split<T>(
    mut seen: Machine,
    machine: &mut Machine,
    play: impl FnOnce(&mut Rig<'_>, &mut Swap) -> T,
) -> T {
    let survey = survey(&mut seen);
    let mut swap = Swap::new(&mut seen, &survey).unwrap();
    let gate = machine.gate(First::new(0)).unwrap();
    let kept = kept();
    let opened = gate.open(machine, gate.decision(), || true, &kept);
    let (tenure, ready) = opened.unwrap();
    assert_eq!(ready, Ok(()));
    let mut rig = Rig::new(machine, tenure, gate.decision());
    play(&mut rig, &mut swap)
}

/// Compose une couleur entière et la présente.
fn present(rig: &mut Rig<'_>, swap: &mut Swap, color: u32) -> Result<(u64, u64), Doubt> {
    rig.paint(|_, _| color);
    swap.add_all();
    swap.present(rig)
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
        swap.renew(rig).unwrap();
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
        assert_eq!(present(rig, swap, 11), Err(Doubt::Refused));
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
            assert_eq!(swap.renew(rig), Ok(()));
        }
        assert_eq!(rig.machine.writes, writes);
        assert_eq!(rig.machine.picture(), Picture::Firmware);
        present(rig, swap, 3).unwrap();
        let writes = rig.machine.writes;
        for _ in 0..20 {
            rig.wait(RENEW_NS);
            assert_eq!(swap.renew(rig), Ok(()));
        }
        assert_eq!(rig.machine.writes, writes);
        assert_eq!(rig.machine.picture(), Picture::Solid(3));
        // Le DMA n'est plus confiné : le signe de vie ne suffit plus.
        rig.machine.faults.unconfined = true;
        assert_eq!(swap.renew(rig), Err(Doubt::Refused));
    });
    machine.assert_given_back("DMA ouvert");
}

/// D12 : le gestionnaire mort ne peut plus rendre l'écran ; le pilote, au
/// premier signe, efface ses deux images. Aucune invite ne peut y rester.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn sans_gestionnaire_le_pilote_efface_ses_images() {
    for renewed in [false, true] {
        let mut machine = Machine::new();
        let returned = opened(&mut machine, |rig, swap| {
            present(rig, swap, 5).unwrap();
            present(rig, swap, 6).unwrap();
            rig.orphan = true;
            let end = if renewed {
                swap.renew(rig)
            } else {
                present(rig, swap, 7).map(|_| ())
            };
            assert_eq!(end, Err(Doubt::Refused));
            rig.wait(FRAME);
            // Noir, et non rendu : le compositeur doit le savoir.
            swap.ask_back(rig)
        });
        assert_eq!(machine.picture(), Picture::Solid(0));
        assert!(!returned, "{renewed}");
        let end = IMAGES_AT[1] + u64::from(PAGES) * 4096;
        for at in (IMAGES_AT[0]..end).step_by(8) {
            assert_eq!(machine.peek(at), 0);
        }
    }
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
/// encore eu le temps de rendre l'écran ; une horloge muette le fait rendre
/// aussitôt ; une première demande sans réponse fait déjà courir le délai.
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
        assert_eq!(rig.machine.reports, [Report::Silent, Report::Returned]);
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
        swap.renew(rig).unwrap();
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
        assert_eq!(rig.last(), Report::Lost(Stuck::Settings));
        assert_eq!(rig.machine.writes, writes);
    });
}

/// Le signe de vie d'avant la première image ne vaut que si l'écran est bien
/// celui du micrologiciel, sans faute, et rien demandé d'autre.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn le_premier_signe_de_vie_ne_cache_rien() {
    type Break = fn(&mut Rig<'_>);
    let cases: [Break; 9] = [
        // Demandée, puis l'écran d'avant remis par un autre.
        |rig| {
            assert!(rig.want(Want::Show(0)));
            rig.machine.card.set(regs::PLANE_SURF, HOME);
        },
        // Demandée, pas encore prise.
        |rig| assert!(rig.want(Want::Show(0))),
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
                assert_eq!(rig.last(), Report::Refused(Doubt::Table));
                assert_eq!(rig.machine.armed(), IMAGES[0]);
            });
        }
    }
}

/// Le compteur s'arrête, les adresses suivent encore : vu avant la
/// cinquième image d'après, et vu aussi d'un bureau immobile.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_compteur_arrete_apres_des_bascules_se_voit() {
    for still in [false, true] {
        let mut machine = Machine::with(Faults {
            stops_after: Some(30),
            ..Faults::default()
        });
        opened(&mut machine, |rig, swap| {
            for color in 1..=5 {
                present(rig, swap, color).unwrap();
            }
            let end = (6..60).find_map(|color| {
                if still {
                    rig.pause(RENEW_NS);
                    swap.renew(rig).err()
                } else {
                    present(rig, swap, color).err()
                }
            });
            assert_eq!(end, Some(Doubt::Scan), "{still}");
        });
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
            // Effacée par le pilote : rien n'y trompe pendant ce temps.
            assert_eq!(rig.machine.picture(), Picture::Solid(0));
            rig.wait(1_000_000_000);
            rig.machine.faults.deaf = !heals;
            for _ in 0..TRIES {
                rig.machine.pause(500_000_000);
                rig.tenure.tick(rig.machine);
            }
            assert_eq!(rig.last() == Report::Returned, heals);
            assert_eq!(rig.tenure.deadline(), None);
        });
        if heals {
            machine.assert_given_back("carte revenue");
        }
        machine.assert_erased("fin des essais");
    }
}

/// La mémoire volée a changé de place : le pilote ne copie ni n'efface plus
/// rien dans des pages qui sont peut-être à un autre ; changée pendant l'attente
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
        assert_eq!(rig.last(), Report::Stuck(Stuck::Settings));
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

/// Le pilote est suspendu au milieu d'une copie, l'écran rendu sans lui ; il
/// reprend, finit sa ligne, comprend, et ne laisse rien derrière lui.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_copie_reprise_apres_le_retour_s_efface() {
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
    for at in start..end {
        let mut machine = Machine::new();
        opened(&mut machine, |rig, swap| {
            life(rig, swap);
            rig.asleep = Some((at, TENURE_NS + 500_000_000));
            // Suspendu tout à la fin, il ne l'apprend qu'au signe suivant.
            if present(rig, swap, 3).is_ok() {
                assert!(swap.renew(rig).is_err(), "{at}");
            }
            assert!(swap.returned(), "{at}");
        });
        machine.assert_given_back(&format!("suspendu à {at}"));
        machine.assert_erased(&format!("suspendu à {at}"));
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
                Report::Lost(stuck)
            };
            assert_eq!(rig.machine.reports, [Report::Stuck(stuck), end]);
        });
    }
}

/// Un pilote mort devant une carte sourde : le gestionnaire seul fait ses dix
/// essais. Il n'efface pas les images, où une copie pouvait être en cours.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn l_abandon_ne_touche_pas_aux_images() {
    let mut machine = Machine::new();
    opened(&mut machine, |rig, swap| {
        present(rig, swap, 8).unwrap();
        rig.machine.faults.deaf = true;
        let writes = rig.machine.writes;
        rig.wait(TENURE_NS + u64::from(TRIES) * (RETRY_NS + 2 * CONFIRM_NS));
        assert_eq!(rig.last(), Report::Lost(Stuck::Unconfirmed));
        assert_eq!(rig.tenure.deadline(), None);
        // Une adresse par essai, rien d'autre.
        assert_eq!(rig.machine.writes - writes, TRIES);
        assert_eq!(rig.machine.picture(), Picture::Solid(8));
    });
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
            // Le pilote et le gestionnaire comptent chacun de son côté.
            let paced = survey(&mut machine.clone()).verdict.is_ok() && {
                let mut twin = machine.clone();
                let gate = twin.gate(First::new(0)).unwrap();
                let kept = kept();
                let opened = gate.open(&mut twin, gate.decision(), || true, &kept);
                opened.unwrap().1.is_ok()
            };
            if !paced {
                assert!(period > 45, "{period} refusée");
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
/// micrologiciel ou celles qui lui sont prêtées, et tout finit rendu.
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
        let decision = gate.decision();
        let opened = gate.open(&mut machine, decision, || true, &kept);
        let (mut tenure, ready) = opened.unwrap();
        assert_eq!(ready, Ok(()));
        for _ in 0..source.below(40) {
            let want = match source.below(8) {
                0 => Want::Return,
                1 | 2 => Want::Renew,
                3 | 4 => Want::Show(0),
                5 | 6 => Want::Show(1),
                _ => Want::Show(source.index(1 << 16)),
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
        assert_eq!(tenure.deadline(), None);
        assert_eq!(machine.picture(), Picture::Firmware);
    });
}

/// G5 : le pilote a pris l'une des images prêtées pour celle du micrologiciel.
/// Sa décision n'est pas celle du gestionnaire : rien ne se montre, et l'écran
/// n'est dit rendu qu'une fois l'image du micrologiciel revenue.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn deux_releves_divergents_ne_montrent_ni_ne_rendent_rien_de_faux() {
    let mut seen = Machine::new();
    seen.card.set(regs::PLANE_SURF, IMAGES[0]);
    seen.card.set(regs::PLANE_SURFLIVE, IMAGES[0]);
    let mut machine = Machine::new();
    split(seen, &mut machine, |rig, swap| {
        assert_ne!(swap.decision(), rig.decision);
        assert!(swap.present(rig).is_err());
        rig.machine.pause(RETRY_NS);
        assert!(!swap.ask_back(rig));
        rig.wait(RETRY_NS);
        assert_eq!(rig.last(), Report::Returned);
    });
    assert_eq!(machine.seen, [Picture::Firmware]);
    machine.assert_given_back("relevés divergents");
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
        while swap.renew(rig).is_ok() {
            rig.pause(300_000_000);
        }
        assert!(!swap.ask_back(rig));
        assert!(!rig.machine.reports.contains(&Report::Returned));
        rig.wait(u64::from(TRIES) * (RETRY_NS + 2 * CONFIRM_NS));
        assert_eq!(rig.last(), Report::Lost(Stuck::Unconfirmed));
        assert_eq!(rig.tenure.state(), State::Lost);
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
            assert_eq!(rig.accesses, accesses);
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
