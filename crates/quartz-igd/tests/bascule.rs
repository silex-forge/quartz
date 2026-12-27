//! La bascule et son repli : quoi que fasse la carte, l'écran montre une
//! image entière, et tout doute ramène à celle du micrologiciel.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

mod commun;

use commun::{Card, HOME};
use quartz_essai::campaign;
use quartz_igd::{
    CONFIRM_FRAMES, CONFIRM_NS, Flip, Record, Recovery, Seen, Step, Surface, examine, look, regs,
};

const A: u32 = 0x0010_0000;
const B: u32 = 0x0200_0000;
const FRAME_NS: u64 = 8_333_333;

fn flip() -> Flip {
    Flip::new(HOME, [A, B]).unwrap()
}

fn seen(armed: u32, live: u32, frame: u32) -> Seen {
    Seen {
        armed,
        live,
        frame,
        intact: true,
    }
}

#[test]
fn des_adresses_confondues_sont_refusees() {
    assert!(Flip::new(HOME, [A, A]).is_none());
    assert!(Flip::new(HOME, [HOME, B]).is_none());
    assert!(Flip::new(HOME, [A, HOME]).is_none());
}

#[test]
fn une_image_n_est_montree_qu_au_rafraichissement() {
    let mut flip = flip();
    assert_eq!(flip.hidden(), Some(0));
    assert_eq!(flip.arm(&seen(HOME, HOME, 7), 0), Step::Show(A));
    // Armée : aucune image n'est libre, l'ancienne est encore lue.
    assert_eq!(flip.hidden(), None);
    assert_eq!(flip.watch(&seen(A, HOME, 7), 100), Step::Wait);
    // L'adresse est prise mais l'image n'a pas encore avancé.
    assert_eq!(flip.watch(&seen(A, A, 7), 200), Step::Wait);
    assert_eq!(flip.watch(&seen(A, A, 8), 300), Step::Shown);
    assert_eq!(flip.hidden(), Some(1));
    assert_eq!(flip.arm(&seen(A, A, 8), 400), Step::Show(B));
    assert_eq!(flip.watch(&seen(B, B, 9), 500), Step::Shown);
    assert_eq!(flip.hidden(), Some(0));
}

#[test]
fn le_compteur_d_images_peut_repasser_par_zero() {
    let mut flip = flip();
    assert_eq!(flip.arm(&seen(HOME, HOME, u32::MAX), 0), Step::Show(A));
    assert_eq!(flip.watch(&seen(A, A, 0), 1), Step::Shown);
}

#[test]
fn sans_confirmation_le_micrologiciel_revient() {
    // Trop de rafraîchissements sans que l'adresse soit prise.
    let mut late = flip();
    late.arm(&seen(HOME, HOME, 0), 0);
    assert_eq!(
        late.watch(&seen(A, HOME, CONFIRM_FRAMES - 1), 1),
        Step::Wait
    );
    assert_eq!(
        late.watch(&seen(A, HOME, CONFIRM_FRAMES), 2),
        Step::Show(HOME)
    );
    // Trop de temps : le balayage n'avance plus.
    let mut stuck = flip();
    stuck.arm(&seen(HOME, HOME, 0), 10);
    assert_eq!(stuck.watch(&seen(A, HOME, 0), 9 + CONFIRM_NS), Step::Wait);
    assert_eq!(
        stuck.watch(&seen(A, HOME, 0), 10 + CONFIRM_NS),
        Step::Show(HOME)
    );
    assert_eq!(
        stuck.watch(&seen(HOME, HOME, 1), 11 + CONFIRM_NS),
        Step::Home
    );
    // Rien ne repart ensuite.
    assert_eq!(stuck.hidden(), None);
    assert_eq!(stuck.arm(&seen(HOME, HOME, 2), 12 + CONFIRM_NS), Step::Home);
}

#[test]
fn un_reglage_change_par_un_autre_fait_renoncer() {
    let changed = Seen {
        intact: false,
        ..seen(HOME, HOME, 0)
    };
    // Avant la première bascule : rien n'a été écrit, rien ne s'écrit.
    assert_eq!(flip().arm(&changed, 0), Step::Home);
    // Une adresse que nous n'avons pas écrite, avant la première bascule.
    assert_eq!(flip().arm(&seen(0x5000, 0x5000, 0), 0), Step::Home);
    let mut flip = flip();
    flip.arm(&seen(HOME, HOME, 0), 0);
    flip.watch(&seen(A, A, 1), 1);
    let changed = Seen {
        intact: false,
        ..seen(A, A, 2)
    };
    assert_eq!(flip.arm(&changed, 2), Step::Show(HOME));
}

#[test]
fn un_reglage_change_pendant_l_attente_fait_revenir() {
    let mut flip = flip();
    flip.arm(&seen(HOME, HOME, 0), 0);
    let changed = Seen {
        intact: false,
        ..seen(A, A, 1)
    };
    assert_eq!(flip.watch(&changed, 1), Step::Show(HOME));
}

#[test]
fn une_adresse_etrangere_pendant_l_attente_fait_revenir() {
    let mut flip = flip();
    flip.arm(&seen(HOME, HOME, 0), 0);
    assert_eq!(flip.watch(&seen(0x5000, HOME, 0), 1), Step::Show(HOME));
}

#[test]
fn le_retour_se_retente_puis_se_dit_perdu() {
    let mut flip = flip();
    flip.arm(&seen(HOME, HOME, 0), 0);
    assert_eq!(flip.leave(5), Step::Show(HOME));
    assert_eq!(flip.watch(&seen(HOME, A, 0), 6), Step::Wait);
    assert_eq!(
        flip.watch(&seen(HOME, A, 0), 5 + CONFIRM_NS),
        Step::Show(HOME)
    );
    assert_eq!(
        flip.watch(&seen(HOME, A, 0), 5 + 2 * CONFIRM_NS),
        Step::Lost
    );
    assert_eq!(
        flip.watch(&seen(HOME, HOME, 3), 6 + 2 * CONFIRM_NS),
        Step::Home
    );
}

#[test]
fn partir_sans_avoir_bascule_n_ecrit_rien() {
    let mut flip = flip();
    assert_eq!(flip.leave(0), Step::Home);
}

#[test]
fn la_fiche_se_relit_et_une_fiche_abimee_est_ignoree() {
    let record = Record {
        home: HOME,
        images: [A, B],
        first: 0x58,
        count: 13_004,
        entry: 0x6300_0001,
        kept: 0,
    };
    let words = record.encode();
    assert_eq!(Record::decode(&words), Some(record));
    for rank in 0..words.len() {
        let mut torn = words;
        torn[rank] ^= 0x10;
        assert_eq!(Record::decode(&torn), None, "mot {rank}");
    }
    assert_eq!(Record::decode(&[0; Record::WORDS]), None);
    assert_eq!(Record::decode(&[u32::MAX; Record::WORDS]), None);
}

#[test]
fn un_pilote_relance_sait_quoi_defaire() {
    let record = Record {
        home: HOME,
        images: [A, B],
        first: 0x58,
        count: 10,
        entry: 0x6300_0001,
        kept: 0,
    };
    let defaire = |armed, live| record.recovery((armed, live), record.entry);
    // Mort pendant qu'une de nos images est à l'écran.
    assert_eq!(defaire(A, A), Recovery::Surface);
    assert_eq!(defaire(B, B), Recovery::Surface);
    // Mort au milieu d'une bascule, à l'aller ou au retour.
    assert_eq!(defaire(A, HOME), Recovery::Surface);
    assert_eq!(defaire(HOME, B), Recovery::Surface);
    // Mort après le retour, avant d'avoir rendu la table.
    assert_eq!(defaire(HOME, HOME), Recovery::Table);
    // Fiche d'un démarrage d'avant : la table n'est plus la nôtre.
    assert_eq!(record.recovery((HOME, HOME), 0), Recovery::Nothing);
    assert_eq!(record.recovery((A, A), 0), Recovery::Nothing);
    // Un écran que quelqu'un d'autre a repris.
    assert_eq!(defaire(0x5000, 0x5000), Recovery::Nothing);
    assert_eq!(defaire(HOME, 0x5000), Recovery::Nothing);
}

/// La carte simulée, sourde, figée ou dérangée au hasard : le pilote ne
/// dessine jamais dans une image que le balayage lit, et finit toujours par
/// rendre l'écran si la carte écoute de nouveau.
#[test]
fn fuzz_jamais_de_dechirure_et_toujours_un_retour() {
    campaign("igd-bascule", |source| {
        let mut card = Card::new();
        let firmware = examine(&mut card).unwrap();
        let mut flip = flip();
        let mut now = 0;
        for _ in 0..40 {
            if source.chance(1, 20) {
                card.deaf = !card.deaf;
            }
            if source.chance(1, 30) {
                card.frozen = !card.frozen;
            }
            if source.chance(1, 60) {
                card.set(regs::PLANE_STRIDE, 1);
            }
            let step = if let Some(hidden) = flip.hidden() {
                assert_ne!(
                    card.live(),
                    [A, B][hidden],
                    "image dessinée sous le balayage"
                );
                flip.arm(&look(&mut card, &firmware), now)
            } else {
                flip.watch(&look(&mut card, &firmware), now)
            };
            if let Step::Show(address) = step {
                assert!([HOME, A, B].contains(&address));
                card.show(regs::PLANE_SURF, address);
            }
            now += FRAME_NS;
            card.refresh();
        }
        // La carte écoute de nouveau : on la quitte, elle rend l'écran.
        (card.deaf, card.frozen) = (false, false);
        let mut step = flip.leave(now);
        for _ in 0..200 {
            match step {
                Step::Show(address) => card.show(regs::PLANE_SURF, address),
                Step::Home => break,
                _ => {}
            }
            now += FRAME_NS;
            card.refresh();
            step = flip.watch(&look(&mut card, &firmware), now);
        }
        assert_eq!(step, Step::Home);
        assert_eq!(card.live(), HOME);
    });
}
