//! Une carte d'affichage allumée : ses registres, page par page et en
//! lecture ; puis, si le gestionnaire l'ouvre, les pixels de deux images et
//! celle qui est montrée, au seul pilote que la table des puces nomme. Jamais
//! la table d'adresses de la carte.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use quartz_wire::chips::Chips;
use quartz_wire::registry::{
    Action, Asked, Claim, DISPLAY_PLANE, DISPLAY_RUNS, Error, Function, Granted, Interrupt, LABEL,
    Link, OP_BORROW, OP_CLAIM, OP_RENEW, OP_RETURN, OP_SHOW, OP_TAKE, Registry, STATUS_BAD_REQUEST,
    STATUS_DENIED, STATUS_NONE, STATUS_OK, STOLEN_MAX, Want, What, ask, asked, borrow, granted,
    status, take, take_display,
};
use quartz_wire::{Call, Words};

const VGA: u32 = 0x03_00_00;
/// Droit par puce du pilote, et droit de la classe entière.
const CHIP: u64 = 0x0203_0000;
const CLASS: u64 = VGA as u64;
const CARD: u64 = 0x0010;
const MIB: u64 = 1 << 20;

fn call(caller: u64, words: Words) -> Call {
    Call {
        caller,
        label: LABEL,
        bytes: 0,
        handles: 0,
        words,
    }
}

fn machine(vendor: u16, class: u32, chips: bool) -> Registry {
    let mut registry = Registry::new(0);
    assert!(registry.push(Function {
        address: 0x0010,
        class,
        vendor,
        device: 0x7D55,
    }));
    if chips {
        let table = format!("0x02{class:06x} = {vendor:04x}:7d55\n");
        registry.restrict(Chips::parse(table.as_bytes()).unwrap());
    }
    registry
}

fn in_service(registry: &mut Registry, caller: u64) {
    let claim = registry.decide(&call(caller, [OP_CLAIM, caller & 0xFF_FFFF, 0, 0]));
    assert!(matches!(claim, Action::Claim { slot: 0, .. }), "{claim:?}");
    let words = registry.claimed(0, Interrupt::Polled, 2 * MIB);
    assert_eq!(words[0], STATUS_OK);
}

fn take_of(registry: &mut Registry, caller: u64, what: What, rank: u64) -> Action {
    registry.decide(&call(caller, [OP_TAKE, CARD, what as u64, rank]))
}

fn given(what: What, rank: u8) -> Action {
    Action::Take {
        slot: 0,
        address: 0x0010,
        what,
        rank,
        first: 0,
        pages: 0,
    }
}

const NONE: Action = Action::Reply(status(STATUS_NONE));
const BAD: Action = Action::Reply(status(STATUS_BAD_REQUEST));
const DECISION: u64 = 0xD0_1234_5678_9ABC;

/// Une carte d'Intel adoptée, tenue par le droit de sa puce.
fn adopted() -> Registry {
    let mut registry = machine(0x8086, VGA, true);
    in_service(&mut registry, CHIP);
    registry.adopted(0);
    registry
}

#[test]
fn les_registres_d_une_carte_allumee_se_prennent_page_par_page() {
    assert_eq!(What::DisplayRegisters as u64, 5);
    let mut registry = machine(0x8086, VGA, true);
    in_service(&mut registry, CHIP);
    // Avant l'adoption, l'inverse.
    assert_eq!(
        take_of(&mut registry, CHIP, What::DisplayRegisters, 0),
        NONE
    );
    assert_eq!(
        take_of(&mut registry, CHIP, What::Registers, 0),
        given(What::Registers, 0)
    );
    registry.adopted(0);
    assert_eq!(take_of(&mut registry, CHIP, What::Registers, 0), NONE);
    for run in 0..7 {
        assert_eq!(
            take_of(&mut registry, CHIP, What::DisplayRegisters, u64::from(run)),
            given(What::DisplayRegisters, run)
        );
    }
    for run in [7, 256, u64::MAX] {
        assert_eq!(
            take_of(&mut registry, CHIP, What::DisplayRegisters, run),
            BAD
        );
    }
    // Une nouvelle réclamation l'oublie.
    in_service(&mut registry, CHIP);
    assert_eq!(
        take_of(&mut registry, CHIP, What::DisplayRegisters, 0),
        NONE
    );
}

/// Les suites ne se touchent pas, et la page du plan est dans l'une d'elles.
#[test]
fn les_suites_de_pages_sont_courtes_et_disjointes() {
    let total: u16 = DISPLAY_RUNS.iter().map(|(_, pages)| pages).sum();
    assert_eq!(total, 15);
    for pair in DISPLAY_RUNS.windows(2) {
        assert!(pair[0].0 + pair[0].1 < pair[1].0);
    }
    // La seconde moitié du BAR 0 mène à la table d'adresses.
    assert!(
        DISPLAY_RUNS
            .iter()
            .all(|(first, pages)| first + pages <= 0x800)
    );
    assert!(DISPLAY_RUNS.contains(&(DISPLAY_PLANE, 4)));
}

const DOOR: u64 = 1 << 63 | 1;

fn loan_of(caller: u64, words: Words) -> Result<Asked, Words> {
    asked(&call(caller, words), DOOR, 0x0010)
}

/// Emprunter, montrer, garder et rendre sont quatre demandes : aucune ne peut
/// se lire comme une autre, et aucune ne porte d'adresse graphique.
#[test]
fn l_ecran_prete_deux_images_et_en_montre_une() {
    let decision = DECISION;
    let loan = |want| Asked::Loan { decision, want };
    let good = [
        (OP_BORROW, 0, Asked::Borrow { decision }),
        (OP_SHOW, 0, loan(Want::Show(0))),
        (OP_SHOW, 1, loan(Want::Show(1))),
        (OP_RENEW, 0, loan(Want::Renew)),
        (OP_RETURN, 0, loan(Want::Return)),
    ];
    for (op, rank, action) in good {
        let words = [op, CARD, DECISION, rank];
        assert_eq!(loan_of(DOOR, words), Ok(action));
        // Une réclamation d'avant ou d'après, un droit du manifeste, une autre
        // carte : non.
        for other in [DOOR + 1, DOOR - 1, 1, CHIP, CLASS] {
            assert_eq!(loan_of(other, words), Err(status(STATUS_DENIED)));
        }
        let elsewhere = [op, CARD + 1, DECISION, rank];
        assert_eq!(loan_of(DOOR, elsewhere), Err(status(STATUS_DENIED)));
        // Ni octets, ni poignée, ni un autre protocole.
        let sound = call(DOOR, words);
        for wrong in [
            Call { bytes: 1, ..sound },
            Call {
                handles: 1,
                ..sound
            },
            Call { label: 0, ..sound },
        ] {
            assert_eq!(asked(&wrong, DOOR, 0x0010), Err(status(STATUS_BAD_REQUEST)));
        }
        // Le registre des cartes ne les connaît plus.
        let mut registry = adopted();
        assert!(registry.open(0));
        assert_eq!(registry.decide(&call(CHIP, words)), BAD);
    }
    for (op, rank) in [
        (OP_BORROW, 1),
        (OP_SHOW, 2),
        (OP_SHOW, 256),
        (OP_SHOW, 0xFFFF_F000),
        (OP_RENEW, 1),
        (OP_RETURN, 1),
        (OP_RETURN, u64::MAX),
        (OP_TAKE, 0),
    ] {
        let refused = loan_of(DOOR, [op, CARD, DECISION, rank]);
        assert_eq!(refused, Err(status(STATUS_BAD_REQUEST)), "{op} {rank}");
    }
}

/// La porte de l'écran ne se prend que d'une carte ouverte, par qui la tient.
#[test]
fn la_porte_de_l_ecran_se_prend_d_une_carte_ouverte() {
    const DENIED: Action = Action::Reply(status(STATUS_DENIED));
    assert_eq!(What::Screen as u64, 8);
    let mut registry = adopted();
    assert_eq!(take_of(&mut registry, CHIP, What::Screen, 0), NONE);
    assert!(registry.open(0));
    let taken = take_of(&mut registry, CHIP, What::Screen, 0);
    assert_eq!(taken, given(What::Screen, 0));
    assert_eq!(take_of(&mut registry, CHIP, What::Screen, 1), BAD);
    for other in [CLASS, 0x03_80_00] {
        assert_eq!(take_of(&mut registry, other, What::Screen, 0), DENIED);
    }
    // La table d'adresses, 6 jusqu'à la 0.44, et les images, 7, ne se prennent
    // pas.
    for (what, rank) in [(6, 0), (6, 1), (7, 0), (7, 1)] {
        let taken = registry.decide(&call(CHIP, [OP_TAKE, CARD, what, rank]));
        assert_eq!(taken, BAD);
    }
    // Une nouvelle réclamation la referme.
    in_service(&mut registry, CHIP);
    assert_eq!(take_of(&mut registry, CHIP, What::Screen, 0), NONE);
    registry.adopted(0);
    assert_eq!(take_of(&mut registry, CHIP, What::Screen, 0), NONE);
}

#[test]
fn le_client_ne_croit_que_l_accord_exact() {
    for (want, op, rank) in [
        (Want::Show(0), OP_SHOW, 0),
        (Want::Show(1), OP_SHOW, 1),
        (Want::Renew, OP_RENEW, 0),
        (Want::Return, OP_RETURN, 0),
    ] {
        let mut link = Manager::new([STATUS_OK, 0, 0, 0], None);
        assert_eq!(ask(&mut link, &CLAIM, DECISION, want), Ok(()));
        assert_eq!(link.asked, [[op, CARD, DECISION, rank]]);
        for reply in [status(STATUS_NONE), [STATUS_OK, 1, 0, 0], [9, 0, 0, 0]] {
            let mut link = Manager::new(reply, None);
            assert!(ask(&mut link, &CLAIM, DECISION, want).is_err());
        }
        let mut link = Manager::new([STATUS_OK, 0, 0, 0], Some(4096));
        let refused = ask(&mut link, &CLAIM, DECISION, want);
        assert_eq!(refused, Err(Error::Malformed));
        assert_eq!(link.closed, [9]);
    }
}

#[test]
fn une_carte_n_est_ouverte_que_pour_qui_peut_la_tenir() {
    // La classe entière, sans nommer la puce : non.
    let mut registry = machine(0x8086, VGA, false);
    in_service(&mut registry, CLASS);
    registry.adopted(0);
    assert!(!registry.open(0));
    // Un autre fabricant, une autre classe d'affichage : non.
    for (vendor, class, caller) in [(0x1234, VGA, CHIP), (0x8086, 0x03_80_00, 0x0203_8000)] {
        let mut registry = machine(vendor, class, true);
        in_service(&mut registry, caller);
        registry.adopted(0);
        assert!(!registry.open(0), "{vendor:x} {class:x}");
    }
    // Pas adoptée, pas en service, une case qui n'existe pas : non.
    let mut registry = machine(0x8086, VGA, true);
    registry.adopted(0);
    assert!(!registry.open(0));
    in_service(&mut registry, CHIP);
    assert!(!registry.open(0));
    registry.adopted(0);
    assert!(!registry.open(1));
    assert!(registry.open(0));
}

const CLAIM: Claim = Claim {
    address: 0x0010,
    interrupt: Interrupt::Polled,
    registers: 2 * MIB,
    dma_pages: 0,
};

/// Un gestionnaire qui répond `reply` avec une mémoire de `bytes` octets.
struct Manager {
    reply: Words,
    handle: Option<u64>,
    asked: Vec<Words>,
    closed: Vec<u64>,
}

impl Manager {
    fn new(reply: Words, handle: Option<u64>) -> Self {
        Self {
            reply,
            handle,
            asked: Vec::new(),
            closed: Vec::new(),
        }
    }
}

impl Link for Manager {
    type Error = ();

    fn call_for_handle(&mut self, _: u32, words: Words) -> Result<(Words, Option<Granted>), ()> {
        self.asked.push(words);
        let granted = self.handle.map(|bytes| Granted { handle: 9, bytes });
        Ok((self.reply, granted))
    }

    fn discard(&mut self, handle: u64) {
        self.closed.push(handle);
    }
}

#[test]
fn le_client_ne_croit_que_la_taille_attendue() {
    type Take = fn(&mut Manager) -> Result<u64, Error<()>>;
    let cases: [(Take, u64, [u64; 2]); 4] = [
        // Un point d'appel n'a pas de taille.
        (|m| take(m, &CLAIM, What::Screen), 0, [8, 0]),
        (|m| take_display(m, &CLAIM, 0), 3 * 4096, [5, 0]),
        (|m| take_display(m, &CLAIM, 3), 4 * 4096, [5, 3]),
        (
            |m| take(m, &CLAIM, What::DisplayRegisters),
            3 * 4096,
            [5, 0],
        ),
    ];
    for (take, bytes, [what, rank]) in cases {
        let mut link = Manager::new(granted(bytes), Some(bytes));
        assert_eq!(take(&mut link), Ok(9));
        assert_eq!(link.asked, [[OP_TAKE, CARD, what, rank]]);
        // Le gestionnaire ou le noyau disent autre chose : fermée.
        let more = bytes + 4096;
        for (said, held) in [(bytes, more), (more, bytes), (more, more)] {
            let mut link = Manager::new(granted(said), Some(held));
            assert_eq!(take(&mut link), Err(Error::Malformed));
            assert_eq!(link.closed, [9]);
        }
        let mut link = Manager::new(status(STATUS_NONE), None);
        assert!(take(&mut link).is_err());
    }
    // La mémoire volée : la taille est dite, bornée et entière.
    let bytes = 104 * MIB;
    let mut link = Manager::new(granted(bytes), Some(bytes));
    assert_eq!(
        borrow(&mut link, &CLAIM, DECISION),
        Ok(Granted { handle: 9, bytes })
    );
    assert_eq!(link.asked, [[OP_BORROW, CARD, DECISION, 0]]);
    for bytes in [0, 4097, STOLEN_MAX + 4096] {
        let mut link = Manager::new(granted(bytes), Some(bytes));
        assert_eq!(borrow(&mut link, &CLAIM, DECISION), Err(Error::Malformed));
        assert_eq!(link.closed, [9]);
    }
}

/// Aucune demande ne rend une page de registres inscriptible : la page du
/// plan porte aussi le transcodeur et des moteurs qui écrivent d'autres
/// registres d'après une liste en mémoire.
#[test]
fn aucune_page_de_registres_ne_se_prend_en_ecriture() {
    let mut registry = adopted();
    assert!(registry.open(0));
    for what in 0..32 {
        for rank in 0..8 {
            let action = registry.decide(&call(CHIP, [OP_TAKE, CARD, what, rank]));
            let Action::Take { what, .. } = action else {
                continue;
            };
            assert!(
                matches!(
                    what,
                    What::Dma
                        | What::Interrupt
                        | What::HostWindow
                        | What::DisplayRegisters
                        | What::Screen
                ),
                "{what:?}"
            );
        }
    }
}
