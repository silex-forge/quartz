//! Reprendre l'écran, puis le rendre, quoi qu'il arrive en route. La
//! machine simulée refuse toute écriture que la phase ne permet pas, et
//! juge l'écran par ses pixels.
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

use commun::{Card, DATA};
use machine::{COUNT, Faults, HOME, IMAGES, Machine, PAGES, Picture, RECORD, SAVED};
use quartz_essai::campaign;
use quartz_igd::takeover::{
    Doubt, Layout, Next, Outcome, RESTARTS, Record, Restarted, Stuck, TRIES, Undone, after_failure,
    judge, pixel, recover,
};
use quartz_igd::{Abstain, Stolen, regs};

/// L'image reste cent millisecondes.
const HOLD: u64 = 100_000_000;
/// Sous Miri, une mort sur tant.
const STEP: usize = if cfg!(miri) { 1_100 } else { 1 };

fn show(machine: &mut Machine) -> Outcome {
    let stolen = machine.stolen;
    judge(machine, &stolen).unwrap().show(machine, HOLD)
}

fn undo(machine: &mut Machine) -> Result<Undone, Stuck> {
    let stolen = machine.stolen;
    recover(machine, &stolen, &Restarted::new(1).unwrap())
}

/// Une machine dont le pilote est mort à l'écriture `death`.
fn dead_at(faults: Faults, death: u32) -> Machine {
    let mut machine = Machine::new();
    machine.faults = faults;
    machine.death = Some(death);
    assert!(machine.play(show).is_none(), "encore en vie à {death}");
    machine
}

/// Une machine dont le pilote est mort image montrée.
fn dead_shown() -> Machine {
    let machine = dead_at(Faults::default(), writes().1);
    assert_eq!(machine.picture(), Picture::Bars);
    machine
}

/// Écritures d'un parcours entier, et rang de celle qui remontre l'image du
/// micrologiciel.
fn writes() -> (u32, u32) {
    // Image, fiche effacée, table gardée, fiche, entrées, bascule ; puis
    // retour, entrées, fiche effacée.
    let posed = PAGES * 512 + 9 + COUNT + 9 + COUNT + 1;
    (posed + 1 + COUNT + 9, posed)
}

#[test]
fn juger_n_ecrit_nulle_part() {
    let mut machine = Machine::new();
    machine.death = Some(0);
    let stolen = machine.stolen;
    assert!(machine.play(|m| judge(m, &stolen)).unwrap().is_ok());
    assert_eq!(machine.writes, 0);
}

/// Les pixels font foi : l'image du micrologiciel, la nôtre entière, puis de
/// nouveau la sienne ; rien d'autre n'est jamais vu. Et pas une écriture de
/// trop.
#[test]
fn l_image_fixe_est_vue_entiere_puis_tout_est_rendu() {
    let mut machine = Machine::new();
    let outcome = show(&mut machine);
    assert!(outcome.shown.unwrap() >= 5, "{outcome:?}");
    assert_eq!(outcome.undone, Ok(Undone::Everything));
    assert_eq!(
        machine.seen,
        [Picture::Firmware, Picture::Bars, Picture::Firmware]
    );
    assert_eq!(machine.writes, writes().0);
    machine.assert_given_back("fin");
}

#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn l_image_fixe_est_celle_annoncee() {
    let mut machine = Machine::new();
    let stolen = machine.stolen;
    let firmware = judge(&mut machine, &stolen).unwrap().firmware;
    for y in 0..machine::HEIGHT {
        for x in 0..machine::WIDTH {
            assert_eq!(pixel(&firmware, x, y), machine::bars(x, y), "{x},{y}");
        }
    }
    assert_eq!(pixel(&firmware, machine::WIDTH, 0), 0);
    assert_eq!(pixel(&firmware, 0, machine::HEIGHT), 0);
}

/// Une mort avant chacune des écritures, retour compris : le suivant rend
/// tout, ou il n'y avait rien à rendre.
#[test]
fn mort_n_importe_ou_le_suivant_rend_tout() {
    for death in (0..writes().0).step_by(STEP) {
        let mut machine = dead_at(Faults::default(), death);
        let when = format!("mort à {death}");
        let changed = machine.posed != 0 || machine.picture() != Picture::Firmware;
        match undo(&mut machine) {
            Ok(Undone::Everything) => assert!(changed, "{when}"),
            Ok(Undone::Nothing) | Err(Stuck::NoRecord) => assert!(!changed, "{when}"),
            other => panic!("{when} : {other:?}"),
        }
        assert!(!machine.seen.contains(&Picture::Other), "{when}");
        // Une fiche à moitié écrite ou effacée n'en est pas une.
        machine.assert_given_back(&when);
    }
}

/// Le suivant meurt aussi, à chacune de ses écritures : le troisième finit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn mort_en_rendant_le_suivant_finit() {
    let first = dead_shown();
    let mut whole = first.clone();
    assert_eq!(undo(&mut whole), Ok(Undone::Everything));
    for death in (first.writes..whole.writes).step_by(STEP) {
        let mut machine = first.clone();
        machine.death = Some(death);
        assert!(machine.play(undo).is_none());
        let when = format!("retour mort à {death}");
        assert!(
            matches!(undo(&mut machine), Ok(_) | Err(Stuck::NoRecord)),
            "{when}"
        );
        machine.assert_given_back(&when);
    }
}

/// Une entrée refusée arrête la pose : rien n'est posé après elle, et une
/// mort juste là ne laisse rien derrière.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_entree_refusee_arrete_la_pose() {
    let start = PAGES * 512 + 9 + COUNT + 9;
    for stuck in [0, 1, 100, COUNT - 1] {
        let faults = || Faults {
            stuck: Some(stuck),
            ..Faults::default()
        };
        let mut machine = Machine::new();
        machine.faults = faults();
        let outcome = show(&mut machine);
        assert_eq!(outcome.shown, Err(Doubt::Table));
        assert!(outcome.undone.is_ok());
        assert_eq!(machine.writes, start + stuck + 1 + stuck + 9);
        machine.assert_given_back("refus");
        // Mort dès la première écriture d'après le refus.
        let mut machine = dead_at(faults(), start + stuck + 1);
        assert_eq!(machine.posed, stuck);
        assert!(undo(&mut machine).is_ok());
        machine.assert_given_back("refus et mort");
    }
}

/// Une écriture qui en dérange une autre se voit avant que rien ne soit
/// montré. Ce qui n'est ni à nous ni d'avant reste, et c'est dit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_entree_derangee_n_est_pas_montree() {
    // Une entrée pas encore posée, puis, à la dernière écriture, une entrée
    // déjà posée et relue juste.
    for (by, shaken, doubt) in [(0, 3, Doubt::Changed), (COUNT - 1, 3, Doubt::Table)] {
        let mut machine = Machine::new();
        machine.faults.shaken = Some((by, shaken));
        let outcome = show(&mut machine);
        assert_eq!(outcome.shown, Err(doubt), "par {by}");
        assert_eq!(outcome.undone, Err(Stuck::TableKept));
        assert_eq!(machine.seen, [Picture::Firmware]);
    }
}

/// La fiche et la table gardée sont relues : si l'une se perd, aucune
/// entrée n'est écrite.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_ecriture_perdue_se_voit_avant_la_premiere_entree() {
    for lost in [
        (RECORD, RECORD + 8),
        (RECORD + 64, RECORD + 72),
        (SAVED, SAVED + 8),
        (SAVED + 8 * 553, SAVED + 8 * 554),
        (
            machine::IMAGES_AT[0] + 0x1FF8,
            machine::IMAGES_AT[0] + 0x2000,
        ),
    ] {
        let mut machine = Machine::new();
        // Ce qui s'y trouvait n'est pas ce qu'on y écrit.
        machine.poke(lost.0, 0xDEAD);
        machine.faults.lost = Some(lost);
        let outcome = show(&mut machine);
        assert_eq!(outcome.shown, Err(Doubt::Memory), "{lost:x?}");
        assert_eq!(outcome.undone, Ok(Undone::Nothing));
        assert!(machine.table == machine.before);
        assert_eq!(machine.seen, [Picture::Firmware]);
    }
}

/// Une carte qui ne prend pas l'adresse, qui ne balaie plus, qui dit une
/// faute, dont un réglage bouge, ou dont on n'a pas la page.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_doute_rend_l_ecran() {
    let isr = |bits| Some((regs::DE_PIPE_ISR, bits));
    let cases = [
        (isr(1 << 7), Doubt::Fault),
        (isr(1 << 18), Doubt::Fault),
        (isr(1 << 31), Doubt::Fault),
        (Some((regs::UNDERRUN_DBG1, 1 << 24)), Doubt::Fault),
    ];
    for (shown, doubt) in cases {
        let mut machine = Machine::new();
        machine.faults.shown = shown;
        let outcome = show(&mut machine);
        assert_eq!(outcome.shown, Err(doubt), "{shown:x?}");
        assert_eq!(outcome.undone, Ok(Undone::Everything));
        machine.assert_given_back("faute");
    }
    // Les rafraîchissements et les bascules y passent sans être des fautes.
    let mut machine = Machine::new();
    machine.faults.shown = isr(0b1001);
    assert!(show(&mut machine).shown.is_ok());
    // Ce que la carte disait avant nous n'est pas de nous.
    let mut machine = Machine::new();
    machine.card.set(regs::UNDERRUN_DBG1, 1);
    assert!(show(&mut machine).shown.is_ok());

    let mut machine = Machine::new();
    machine.faults.deaf = true;
    let outcome = show(&mut machine);
    assert_eq!(outcome.shown, Err(Doubt::NotTaken));
    assert_eq!(outcome.undone, Ok(Undone::Everything));
    machine.assert_given_back("sourde");

    let mut machine = Machine::new();
    machine.faults.page = true;
    let outcome = show(&mut machine);
    assert_eq!(outcome.shown, Err(Doubt::Page));
    assert_eq!(outcome.undone, Ok(Undone::Everything));
    machine.assert_given_back("page");
}

/// Un réglage qui change image montrée : rien n'est écrit d'après des
/// réglages inconnus ; le réglage revenu, un nouvel essai rend tout.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_reglage_change_empeche_de_rendre_jusqu_a_son_retour() {
    let mut machine = Machine::new();
    machine.faults.shown = Some((regs::PLANE_STRIDE, 5));
    let outcome = show(&mut machine);
    assert_eq!(outcome.shown, Err(Doubt::Changed));
    assert_eq!(outcome.undone, Err(Stuck::Settings));
    let writes = machine.writes;
    let stolen = machine.stolen;
    assert_eq!(
        outcome.attempt.undo(&mut machine, &stolen),
        Err(Stuck::Settings)
    );
    assert_eq!(undo(&mut machine), Err(Stuck::Settings));
    assert_eq!(machine.writes, writes);
    machine.card.set(regs::PLANE_STRIDE, machine::STRIDE / 64);
    assert_eq!(
        outcome.attempt.undo(&mut machine, &stolen),
        Ok(Undone::Everything)
    );
    machine.assert_given_back("réglage revenu");
}

/// L'écran change entre le jugement et une écriture : jugé de nouveau avant
/// la première écriture et avant la première entrée.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_ecran_qui_change_avant_la_pose_n_est_pas_touche() {
    let mut machine = Machine::new();
    let stolen = machine.stolen;
    let judged = judge(&mut machine, &stolen).unwrap();
    machine.card.set(regs::PLANE_STRIDE, 5);
    let outcome = judged.show(&mut machine, HOLD);
    assert_eq!(outcome.shown, Err(Doubt::Changed));
    assert_eq!(outcome.undone, Ok(Undone::Nothing));
    assert_eq!(machine.writes, 0);

    let mut machine = Machine::new();
    machine.faults.at_write = Some((PAGES * 512 + 20, regs::VRR_CTL, regs::ENABLE));
    let outcome = show(&mut machine);
    assert_eq!(outcome.shown, Err(Doubt::Changed));
    assert_eq!(machine.posed, 0);
    assert!(machine.table == machine.before);
}

#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_balayage_fige_ou_une_image_eparse_ne_sont_pas_repris() {
    let mut machine = Machine::new();
    let stolen = machine.stolen;
    machine.faults.frozen = true;
    assert_eq!(judge(&mut machine, &stolen), Err(Abstain::Still));
    // Figé après la bascule : l'écran n'est pas rendu tant qu'il l'est.
    let mut machine = dead_shown();
    machine.faults.frozen = true;
    assert_eq!(undo(&mut machine), Err(Stuck::Unconfirmed));
    assert_eq!(machine.posed, COUNT, "la table reste, l'écran la lit");
    machine.faults.frozen = false;
    assert_eq!(undo(&mut machine), Ok(Undone::Everything));
    machine.assert_given_back("dégelé");

    for page in 0..PAGES as usize {
        for entry in [0, DATA | 1, 0x1234_5001] {
            let mut machine = Machine::new();
            machine.home[page] = entry;
            assert_eq!(judge(&mut machine, &stolen), Err(Abstain::HomeUnknown));
        }
    }
}

/// L'adresse est prise, mais plus rien ne dit que la carte balaie : à
/// l'aller, l'image n'est pas tenue pour montrée ; au retour, la table reste.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_adresse_prise_sans_balayage_n_est_pas_crue() {
    let mut machine = Machine::new();
    machine.faults.countless = true;
    let outcome = show(&mut machine);
    assert_eq!(outcome.shown, Err(Doubt::NotTaken));
    assert_eq!(outcome.undone, Err(Stuck::Unconfirmed));
    assert_eq!(machine.posed, COUNT, "la table reste");
    machine.faults.countless = false;
    let stolen = machine.stolen;
    let undone = outcome.attempt.undo(&mut machine, &stolen);
    assert_eq!(undone, Ok(Undone::Everything));
    machine.assert_given_back("compteur revenu");
}

/// Un autre change l'adresse montrée au tout dernier regard d'avant la
/// bascule : rien n'est demandé à la carte.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_ecran_pris_par_un_autre_au_dernier_regard_est_laisse() {
    let mut clean = Machine::new();
    assert!(show(&mut clean).shown.is_ok());
    let last = clean.reads[..clean.before_show.unwrap()]
        .iter()
        .rposition(|&register| register == regs::PLANE_SURFLIVE)
        .unwrap();
    let mut machine = Machine::new();
    machine.faults.at_read = Some((last, regs::PLANE_SURFLIVE, 0x50_0000));
    let outcome = show(&mut machine);
    assert_eq!(outcome.shown, Err(Doubt::Changed));
    assert_eq!(outcome.undone, Err(Stuck::Foreign));
    assert_eq!(machine.before_show, None);
}

/// Au retour, une entrée qui résiste arrête tout ; une fiche qui ne
/// s'efface pas se dit. L'essai d'après finit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn un_retour_qui_resiste_se_dit_et_se_reprend() {
    let resist = |faults: Faults, stuck: Stuck, posed: u32| {
        let mut machine = Machine::new();
        machine.faults = faults;
        let outcome = show(&mut machine);
        assert!(outcome.shown.is_ok());
        assert_eq!(outcome.undone, Err(stuck));
        assert_eq!(machine.picture(), Picture::Firmware);
        assert_eq!(machine.posed, posed);
        machine.faults = Faults::default();
        let mut next = machine.clone();
        let stolen = machine.stolen;
        assert!(outcome.attempt.undo(&mut machine, &stolen).is_ok());
        machine.assert_given_back("même processus");
        assert!(undo(&mut next).is_ok());
        next.assert_given_back("processus suivant");
    };
    for rank in [0, 7, COUNT - 1] {
        let faults = Faults {
            stuck_back: Some(rank),
            ..Faults::default()
        };
        resist(faults, Stuck::TableKept, rank + 1);
    }
    let faults = Faults {
        sticky: true,
        ..Faults::default()
    };
    resist(faults, Stuck::RecordKept, 0);
}

/// Les images et ce qui est gardé en haut ne se touchent jamais : la
/// mémoire volée juste assez grande, puis d'une page trop courte.
#[test]
fn les_images_et_la_table_gardee_ne_se_touchent_pas() {
    let mut machine = Machine::new();
    let stolen = machine.stolen;
    let judged = judge(&mut machine, &stolen).unwrap();
    let place = |pages: u64| {
        let stolen = Stolen {
            bytes: pages * 4096,
            ..stolen
        };
        Layout::new(&judged.firmware, &stolen, &judged.layout.home)
    };
    // Quatre pages avant l'image du micrologiciel, elle et les deux nôtres,
    // la table gardée, la fiche.
    let pages = 4 + 3 * 2 + 64 + 1;
    assert_eq!(place(pages).unwrap().saved, 10 * 4096);
    assert_eq!(place(pages - 1), Err(Abstain::Room));
}

/// Une entrée absente ou hors de la mémoire volée ne désigne rien.
#[test]
fn une_entree_absente_ou_ailleurs_n_est_pas_l_image() {
    let mut machine = Machine::new();
    let stolen = machine.stolen;
    machine.home = machine.home.map(|entry| entry & !1);
    assert_eq!(judge(&mut machine, &stolen), Err(Abstain::HomeUnknown));
    let end = DATA + stolen.bytes;
    assert_eq!(stolen.locate(DATA), None);
    assert_eq!(stolen.locate(DATA | 1), Some(0));
    assert_eq!(stolen.locate((end - 4096) | 1), Some(stolen.bytes - 4096));
    assert_eq!(stolen.locate(end | 1), None);
}

/// Une horloge muette : toute attente finit ; un pilote relancé ne date pas
/// la fiche, donc n'écrit rien.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn sans_horloge_rien_ne_dure_sans_fin() {
    let mut machine = Machine::new();
    machine.faults.clockless = true;
    let outcome = show(&mut machine);
    assert!(outcome.shown.is_ok());
    machine.assert_given_back("sans horloge");
    // Ou qui répond toujours la même heure.
    let mut machine = Machine::new();
    machine.faults.stopped = true;
    assert!(show(&mut machine).shown.is_ok());
    machine.assert_given_back("horloge arrêtée");
    let mut machine = dead_shown();
    machine.faults.clockless = true;
    let writes = machine.writes;
    assert_eq!(undo(&mut machine), Err(Stuck::Stale));
    assert_eq!(machine.writes, writes);
}

/// Au premier lancement, une fiche même parfaite ne permet rien : la preuve
/// d'une relance ne se fabrique pas.
#[test]
fn au_premier_lancement_rien_ne_se_rend() {
    assert!(Restarted::new(0).is_none());
    assert!(Restarted::new(1).is_some());
}

/// Ce qui ne concorde pas avec la fiche : rien n'est écrit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_fiche_qui_ne_concorde_pas_n_ecrit_rien() {
    type Change = fn(&mut Machine);
    let cases: [(Change, Stuck); 13] = [
        (|m| m.poke(RECORD, 0), Stuck::NoRecord),
        (|m| m.now = 1, Stuck::Stale),
        (|m| edit(m, |r| r.pipe = 1), Stuck::Settings),
        (|m| edit(m, |r| r.kept[1] = 5), Stuck::Settings),
        (|m| edit(m, |r| r.home += 0x1000), Stuck::Home),
        (|m| edit(m, |r| r.home += 5), Stuck::Home),
        (|m| edit(m, |r| r.like ^= 1 << 50), Stuck::Home),
        // Une seule page de l'image du micrologiciel, la dernière.
        (|m| m.home[1] = 0, Stuck::Home),
        (|m| m.poke(SAVED + 80, 1), Stuck::Ledger),
        (|m| m.table[300] = 9, Stuck::Foreign),
        (|m| m.card.set(regs::PLANE_SURF, 0x50_0000), Stuck::Foreign),
        (
            |m| m.card.set(regs::PLANE_SURFLIVE, 0x50_0000),
            Stuck::Foreign,
        ),
        (
            |m| m.card.set(regs::DC_STATE_EN, 1),
            Stuck::Screen(Abstain::PowerSaving),
        ),
    ];
    for (rank, (change, stuck)) in cases.into_iter().enumerate() {
        let mut machine = dead_shown();
        change(&mut machine);
        let (writes, table) = (machine.writes, machine.table.clone());
        assert_eq!(undo(&mut machine), Err(stuck), "cas {rank}");
        assert_eq!(machine.writes, writes, "cas {rank}");
        assert!(machine.table == table, "cas {rank}");
    }
}

fn edit(machine: &mut Machine, change: impl FnOnce(&mut Record)) {
    let mut record = machine.record().unwrap();
    change(&mut record);
    machine.write_record(record.encode());
}

/// Une fiche d'un autre démarrage, dont la table n'a pas survécu : rien
/// n'est écrit dans la table, la fiche seule s'efface.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_fiche_sans_ses_entrees_ne_change_pas_la_table() {
    let mut machine = dead_shown();
    let fresh = Machine::new();
    machine.table = fresh.table;
    machine.card = fresh.card;
    machine.posed = 0;
    let writes = machine.writes;
    assert_eq!(undo(&mut machine), Ok(Undone::Nothing));
    assert_eq!(machine.writes, writes + Record::WORDS as u32);
    machine.assert_given_back("autre démarrage");
    // Et des entrées d'avant qui ne sont plus celles gardées : rien du tout.
    let mut machine = dead_shown();
    machine.table = vec![3; 2048];
    machine.card = Machine::new().card;
    assert_eq!(undo(&mut machine), Err(Stuck::Foreign));
}

/// Le pilote encore en vie n'a pas besoin de relire sa fiche : si la table
/// gardée s'abîme, il remontre l'image du micrologiciel et garde la table.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn sa_propre_fiche_suffit_a_remontrer_l_ecran() {
    let mut machine = Machine::new();
    machine.faults.shown = Some((regs::PLANE_STRIDE, 5));
    let outcome = show(&mut machine);
    machine.card.set(regs::PLANE_STRIDE, machine::STRIDE / 64);
    machine.poke(SAVED + 80, 1);
    let stolen = machine.stolen;
    assert_eq!(
        outcome.attempt.undo(&mut machine, &stolen),
        Err(Stuck::TableKept)
    );
    assert_eq!(machine.picture(), Picture::Firmware);
    assert_eq!(machine.posed, COUNT);
    assert!(!IMAGES.contains(&machine.card.registers[&regs::PLANE_SURFLIVE]));
}

/// Des essais bornés, que la panne soit rapide ou lente : dix par processus,
/// trois relances, puis plus rien.
#[test]
fn les_essais_ont_une_fin() {
    for restarts in 0..=RESTARTS + 2 {
        for tries in 1..TRIES {
            assert_eq!(after_failure(restarts, tries), Next::Retry);
        }
        let last = if restarts < RESTARTS {
            Next::Exit
        } else {
            Next::GiveUp
        };
        assert_eq!(after_failure(restarts, TRIES), last);
        assert_eq!(after_failure(restarts, u32::MAX), last);
    }
}

/// Une fiche se relit telle quelle, et un seul bit changé n'en est plus une.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn une_fiche_abimee_n_en_est_pas_une() {
    let mut machine = dead_shown();
    let record = machine.record().unwrap();
    assert_eq!((record.home, record.pipe), (HOME, 0));
    let words = record.encode();
    assert_eq!(Record::decode(&words), Some(record));
    for bit in 0..Record::WORDS * 64 {
        let mut words = words;
        words[bit / 64] ^= 1 << (bit % 64);
        assert_eq!(Record::decode(&words), None, "bit {bit}");
    }
}

/// Des fiches entières mais hostiles, des registres et des entrées au
/// hasard : la machine refuse toute écriture hors de sa place, et toute
/// attente finit.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn fuzz_une_fiche_hostile_reste_dans_ses_bornes() {
    let shown = dead_shown();
    campaign("igd-reprise", |source| {
        let mut machine = shown.clone();
        for _ in 0..=source.below(2) {
            let value = source.next_u32();
            edit(&mut machine, |record| match source.below(6) {
                0 => record.home = value & !0xFFF,
                1 => record.like ^= 1 << (value % 64),
                2 => record.kept[value as usize % 6] ^= 1 << (value >> 27),
                3 => record.sum = u64::from(value),
                4 => record.pipe = value % 5,
                _ => {}
            });
        }
        if source.below(3) == 0 {
            let index = source.below(2048) as usize;
            machine.table[index] = u64::from(source.next_u32());
        }
        if source.below(3) == 0 {
            let registers: Vec<u32> = Card::new().registers.keys().copied().collect();
            let register = registers[source.below(registers.len() as u64) as usize];
            machine.card.set(register, source.next_u32());
        }
        let _ = undo(&mut machine);
        assert!(!machine.seen.contains(&Picture::Other));
    });
}
