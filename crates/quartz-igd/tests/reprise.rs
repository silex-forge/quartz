//! Un pilote peut mourir entre deux écritures quelconques : le suivant rend
//! l'écran et la table d'adresses tels que le micrologiciel les avait
//! laissés, ou dit qu'il ne le peut pas.
// Une machine entière simulée, dans une crate qui interdit `unsafe` : Miri n'y
// a rien à trouver et y passe plus de dix minutes.
#![cfg(not(miri))]
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use quartz_essai::campaign;
use quartz_fb::RawRect;
use quartz_igd::{
    Abstain, Entries as _, Judged, Memory as _, Next, PAGE, Record, Retired, Screen, Stolen, Stuck,
    TRIES, after_failure, give_back, judge, left, recover, regs,
};

mod commun;
use commun::{Board, HOME, SMALL};

fn judged(board: &mut Board) -> Judged {
    let stolen = board.stolen;
    judge(board, &stolen).unwrap()
}

fn taken(board: &mut Board) -> Screen {
    judged(board).take(board).unwrap()
}

fn undo(board: &mut Board) -> Result<bool, Stuck> {
    let stolen = board.stolen;
    recover(board, &stolen)
}

fn fiche(board: &mut Board) -> Option<Record> {
    let stolen = board.stolen;
    left(board, &stolen)
}

/// Tout est comme le micrologiciel l'a laissé, et rien ne reste à défaire.
fn assert_rendu(board: &mut Board, before: &Board, quand: &str) {
    assert_eq!(board.table, before.table, "table, {quand}");
    assert_eq!(board.card.live(), HOME, "écran, {quand}");
    assert_eq!(board.card.registers[&regs::PLANE_SURF], HOME, "{quand}");
    assert_eq!(undo(board), Ok(false), "{quand}");
}

#[test]
fn juger_n_ecrit_nulle_part() {
    let mut board = Board::new();
    let judged = judged(&mut board);
    assert_eq!(judged.bytes(), 2 * PAGE);
    assert_eq!(board.writes, 0);

    // Un écran figé, avec et sans horloge : l'attente finit.
    for clockless in [false, true] {
        let mut board = Board::new();
        (board.card.frozen, board.clockless) = (true, clockless);
        let stolen = board.stolen;
        assert_eq!(judge(&mut board, &stolen).unwrap_err(), Abstain::Still);
        assert!((90..=110).contains(&board.pauses));
        assert_eq!(board.writes, 0);
    }
}

#[test]
fn chaque_image_du_compositeur_arrive_entiere_a_l_ecran() {
    let mut board = Board::new();
    let before = board.clone();
    let mut screen = taken(&mut board);
    assert_eq!(screen.firmware().surface, HOME);
    assert_eq!(board.card.live(), HOME, "rien n'est encore montré");
    let all = u64::from(SMALL.0 * SMALL.1);
    let mut shown = Vec::new();
    for drawn in 1..=4 {
        board.drawn = drawn;
        screen.add_all();
        assert_eq!(screen.present(&mut board), Ok((1, all)));
        assert!(board.shows_the_client(), "image {drawn}");
        shown.push(board.card.live());
    }
    assert_eq!((shown[0], shown[1]), (shown[2], shown[3]));
    assert_ne!(shown[0], shown[1]);
    // Une petite zone : elle seule, et ce qui manquait à l'autre image.
    let corner = |x| RawRect {
        x0: x,
        y0: 3,
        x1: x + 5,
        y1: 5,
    };
    assert_eq!(screen.present(&mut board), Ok((1, all)));
    screen.add(corner(0));
    assert_eq!(screen.present(&mut board), Ok((1, 10)));
    screen.add(corner(20));
    assert_eq!(screen.present(&mut board), Ok((2, 20)));
    assert!(board.shows_the_client());
    // Le pilote meurt là : le suivant rend tout.
    assert_eq!(undo(&mut board), Ok(true));
    assert_rendu(&mut board, &before, "après sept images");
}

/// Le parcours entier, avec une carte qui devient sourde puis se reprend.
fn parcours(board: &mut Board) {
    let Ok(mut screen) = judged(board).take(board) else {
        return;
    };
    for drawn in 1..=3 {
        board.drawn = drawn;
        screen.add_all();
        if screen.present(board).is_err() {
            return;
        }
    }
    // La mémoire du compositeur disparaît : l'écran est rendu.
    board.clientless = true;
    screen.add_all();
    let _ = screen.present(board);
}

#[test]
fn mort_n_importe_ou_tout_revient() {
    let before = Board::new();
    let mut whole = before.clone();
    parcours(&mut whole);
    assert_rendu(&mut whole, &before, "sans mort");
    let mut surfaces = 0;
    for death in 0..whole.writes {
        let mut board = before.clone();
        board.death = Some(death);
        parcours(&mut board);
        surfaces += u32::from(board.card.registers[&regs::PLANE_SURF] != HOME);
        board.death = None;
        assert!(undo(&mut board).is_ok(), "mort à l'écriture {death}");
        assert_rendu(&mut board, &before, &format!("mort à l'écriture {death}"));
    }
    // Des morts avec une de nos images à l'écran, il y en a eu.
    assert!(surfaces > 60, "{surfaces}");
}

#[test]
fn mort_en_defaisant_le_suivant_finit() {
    let before = Board::new();
    let mut dead = before.clone();
    let mut screen = taken(&mut dead);
    screen.present(&mut dead).unwrap();
    dead.writes = 0;
    let mut full = dead.clone();
    assert_eq!(undo(&mut full), Ok(true));
    for death in 0..full.writes {
        let mut board = dead.clone();
        board.death = Some(death);
        let _ = undo(&mut board);
        board.death = None;
        assert!(undo(&mut board).is_ok(), "mort au retour, {death}");
        assert_rendu(&mut board, &before, &format!("mort au retour, {death}"));
    }
}

#[test]
fn une_carte_sourde_rend_l_ecran_ou_dit_qu_elle_ne_repond_pas() {
    for clockless in [false, true] {
        let before = Board::new();
        // Sourde avant la première image : celle du micrologiciel n'a
        // jamais quitté l'écran.
        let mut board = before.clone();
        board.clockless = clockless;
        let mut screen = taken(&mut board);
        board.card.deaf = true;
        assert_eq!(screen.present(&mut board), Err(Retired::Restored));
        assert_rendu(&mut board, &before, "sourde d'emblée");

        // Sourde ensuite : notre image reste, et la table avec elle.
        let mut board = before.clone();
        board.clockless = clockless;
        let mut screen = taken(&mut board);
        screen.present(&mut board).unwrap();
        board.card.deaf = true;
        assert_eq!(screen.present(&mut board), Err(Retired::Lost));
        assert_ne!(board.table, before.table);
        // Quitté pour de bon.
        let writes = board.writes;
        assert_eq!(screen.present(&mut board), Err(Retired::Lost));
        assert_eq!(board.writes, writes);
        // Le suivant le dit aussi, puis y arrive quand elle répond.
        assert_eq!(undo(&mut board), Err(Stuck::Unconfirmed));
        assert_ne!(board.table, before.table);
        board.card.deaf = false;
        assert_eq!(undo(&mut board), Ok(true));
        assert_rendu(&mut board, &before, "sourde un temps");
    }
}

#[test]
fn un_balayage_fige_rend_l_ecran() {
    let before = Board::new();
    let mut board = before.clone();
    let mut screen = taken(&mut board);
    board.card.frozen = true;
    assert_eq!(screen.present(&mut board), Err(Retired::Restored));
    assert_rendu(&mut board, &before, "figé");
}

#[test]
fn sans_la_memoire_du_compositeur_l_ecran_est_rendu() {
    let before = Board::new();
    let mut board = before.clone();
    let mut screen = taken(&mut board);
    screen.present(&mut board).unwrap();
    board.clientless = true;
    screen.add_all();
    assert_eq!(screen.present(&mut board), Err(Retired::Restored));
    assert_rendu(&mut board, &before, "sans client");
}

#[test]
fn une_table_qui_n_ecoute_pas_se_voit() {
    let before = Board::new();
    let first = {
        let mut board = before.clone();
        taken(&mut board);
        fiche(&mut board).unwrap().first
    };
    // À la pose : rien n'est montré, tout est rendu.
    let mut board = before.clone();
    board.stuck = Some(first + 100);
    let unposed = judged(&mut board).take(&mut board).unwrap_err();
    assert!(unposed.restored);
    assert_rendu(&mut board, &before, "entrée sourde");
    // Nos écritures dérangent l'image du micrologiciel.
    let mut board = before.clone();
    board.shaken = Some(HOME / 4096 + 1);
    assert!(judged(&mut board).take(&mut board).is_err());
    // Au retour : la fiche reste, pour le pilote suivant.
    let mut board = before.clone();
    let mut screen = taken(&mut board);
    board.stuck = Some(first + 1);
    board.clientless = true;
    assert_eq!(screen.present(&mut board), Err(Retired::TableKept));
    assert_eq!(undo(&mut board), Err(Stuck::TableKept));
    board.stuck = None;
    assert_eq!(undo(&mut board), Ok(true));
    assert_rendu(&mut board, &before, "entrée sourde un temps");
}

/// Un réglage changé depuis fait s'abstenir de reprendre l'écran, pas de le
/// rendre.
#[test]
fn un_reglage_change_n_empeche_pas_de_rendre() {
    let before = Board::new();
    let changes = [
        (regs::PSR_CTL, 1 << 31),
        (regs::PLANE_STRIDE, 5),
        (regs::CURSOR_CTL, 0x27),
    ];
    for (register, value) in changes {
        let mut board = before.clone();
        taken(&mut board).present(&mut board).unwrap();
        board.card.set(register, value);
        assert_eq!(undo(&mut board), Ok(true), "{register:#x}");
        assert_rendu(&mut board, &before, "réglage changé");
    }
}

#[test]
fn sans_ecran_ni_image_ou_revenir_rien_n_est_ecrit() {
    let mut dead = Board::new();
    taken(&mut dead).present(&mut dead).unwrap();
    dead.writes = 0;
    let mut dark = dead.clone();
    dark.card.set(regs::TRANSCONF, 0);
    assert_eq!(undo(&mut dark), Err(Stuck::NoScreen(Abstain::NoPipe)));
    let mut homeless = dead.clone();
    homeless.table.insert(HOME / 4096, 0);
    assert_eq!(undo(&mut homeless), Err(Stuck::NoHome));
    // La table gardée est abîmée : l'écran est rendu, pas la table.
    let mut spoiled = dead.clone();
    let saved = spoiled.stolen.bytes - 65 * PAGE;
    *spoiled.data.get_mut(&(saved + 80)).unwrap() ^= 1;
    let table = spoiled.table.clone();
    assert_eq!(undo(&mut spoiled), Err(Stuck::TableKept));
    assert_eq!((spoiled.card.live(), &spoiled.table), (HOME, &table));
    assert_eq!((dark.writes, homeless.writes, spoiled.writes), (0, 0, 1));
}

/// Un pilote relancé qui n'atteint pas la carte n'attend pas en silence.
#[test]
fn un_pilote_relance_recommence_puis_sort() {
    assert_eq!(after_failure(false, 1), Next::Abstain);
    assert_eq!(after_failure(false, u32::MAX), Next::Abstain);
    for tries in 1..TRIES {
        assert_eq!(after_failure(true, tries), Next::Retry);
    }
    assert_eq!(after_failure(true, TRIES), Next::Exit);
    for why in [
        Stuck::NoScreen(Abstain::NoPipe),
        Stuck::NoHome,
        Stuck::Unconfirmed,
        Stuck::TableKept,
    ] {
        assert!(!why.why().is_empty());
    }
}

/// Une fiche d'un autre démarrage : la table ne porte plus nos entrées.
#[test]
fn une_fiche_d_un_autre_demarrage_ne_defait_rien() {
    let mut board = Board::new();
    taken(&mut board);
    let mut next = Board::new();
    next.data = board.data;
    let table = next.table.clone();
    assert_eq!(undo(&mut next), Ok(false));
    assert_eq!((next.writes, &next.table), (0, &table));
    // Même sans écran : il n'y a rien à rendre, donc rien à signaler.
    next.card.set(regs::TRANSCONF, 0);
    assert_eq!(undo(&mut next), Ok(false));
}

fn write_record(board: &mut Board, record: &Record) {
    let at = board.stolen.bytes - PAGE;
    for (rank, pair) in record.encode().chunks(2).enumerate() {
        let word = u64::from(pair[1]) << 32 | u64::from(pair[0]);
        board.store(at + rank as u64 * 8, word);
    }
}

#[test]
fn une_fiche_impossible_n_ecrit_rien() {
    let mut board = Board::new();
    taken(&mut board).present(&mut board).unwrap();
    let good = fiche(&mut board).unwrap();
    assert!(good.is_possible());
    let end = good.first + good.count;
    let [one, two] = good.images;
    let bad = [
        Record {
            count: u32::MAX,
            ..good
        },
        Record {
            first: u32::MAX - 3,
            ..good
        },
        // La dernière entrée sort de la table, d'une seule.
        Record {
            home: 0,
            first: (1 << 20) - good.count + 1,
            images: [one, two].map(|i| i + ((1 << 20) + 1 - end) * 4096),
            ..good
        },
        Record { count: 1, ..good },
        Record {
            images: [two, one],
            ..good
        },
        Record {
            images: [good.first * 4096, two],
            ..good
        },
        // Sur l'image du micrologiciel, ou à cheval sur elle.
        Record {
            home: good.first * 4096,
            ..good
        },
        Record {
            home: (end - 1) * 4096,
            ..good
        },
        Record {
            home: (good.first - 1) * 4096,
            ..good
        },
    ];
    let stolen = board.stolen;
    for record in bad {
        let mut board = board.clone();
        assert!(!record.is_possible(), "{record:?}");
        assert!(!give_back(&mut board, &stolen, &record));
        write_record(&mut board, &record);
        board.writes = 0;
        assert_eq!(fiche(&mut board), None);
        assert_eq!(undo(&mut board), Ok(false));
        assert_eq!(board.writes, 0);
    }
    // Juste avant et juste après l'image du micrologiciel : possible.
    for home in [end, good.first - 2] {
        let near = Record {
            home: home * 4096,
            ..good
        };
        assert!(near.is_possible());
    }
    // Pas de place pour une fiche.
    let small = Stolen {
        bytes: PAGE,
        ..stolen
    };
    assert!(!give_back(&mut board, &small, &good));
    assert!(left(&mut board, &small).is_none());
}

/// Des fiches et des registres au hasard : aucun accès hors de la table, de
/// la mémoire volée ou sur l'image du micrologiciel (la carte simulée
/// panique), et toute attente finit.
#[test]
fn fuzz_une_fiche_hostile_reste_dans_ses_bornes() {
    let mut dead = Board::new();
    taken(&mut dead).present(&mut dead).unwrap();
    let good = fiche(&mut dead).unwrap();
    campaign("igd-fiche", |source| {
        let mut board = dead.clone();
        let mut record = good;
        for _ in 0..=source.below(2) {
            let value = source.next_u32() >> source.below(32);
            match source.below(6) {
                0 => record.home = value,
                1 => record.images[0] = value,
                2 => record.images[1] = value,
                3 => record.first = value,
                4 => record.count = value,
                _ => record.kept ^= u64::from(value),
            }
        }
        if source.chance(1, 2) {
            // Une entrée qui se relit comme la fiche le dit.
            let index = record.first.min((1 << 20) - 1);
            record.entry = board.entry(index);
        }
        write_record(&mut board, &record);
        board.card.deaf = source.chance(1, 4);
        board.clockless = source.chance(1, 4);
        let _ = undo(&mut board);
    });
}
