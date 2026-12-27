//! Une carte d'affichage allumée : ses registres, page par page et en
//! lecture ; puis, si le gestionnaire l'ouvre, la table d'adresses, la
//! mémoire volée et l'image montrée, au seul pilote que la table des puces
//! nomme.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use quartz_wire::chips::Chips;
use quartz_wire::registry::{
    Action, Claim, DISPLAY_PIPES, DISPLAY_PLANE, DISPLAY_RUNS, Error, Function, Granted, Interrupt,
    LABEL, Link, OP_CLAIM, OP_SHOW, OP_TAKE, Registry, STATUS_BAD_REQUEST, STATUS_DENIED,
    STATUS_NONE, STATUS_OK, STOLEN_MAX, STOLEN_TABLE_BYTES, What, granted, show, status, take,
    take_display, take_stolen, take_table_to_write,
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
const WRITTEN: [What; 2] = [What::StolenTable, What::StolenMemory];

/// Une carte d'Intel adoptée, tenue par le droit de sa puce.
fn adopted() -> Registry {
    let mut registry = machine(0x8086, VGA, true);
    in_service(&mut registry, CHIP);
    registry.adopted(0);
    registry
}

#[test]
fn les_registres_d_une_carte_allumee_se_prennent_page_par_page() {
    let words = [
        What::DisplayRegisters,
        What::StolenTable,
        What::StolenMemory,
    ];
    assert_eq!(words.map(|what| what as u64), [5, 6, 7]);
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
    // Rien ne s'écrit tant que le gestionnaire n'a pas ouvert la carte.
    for what in WRITTEN {
        assert_eq!(take_of(&mut registry, CHIP, what, 0), NONE);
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
    assert!(DISPLAY_RUNS.contains(&(DISPLAY_PLANE, u16::from(DISPLAY_PIPES))));
}

fn show_of(registry: &mut Registry, caller: u64, pipe: u64, surface: u64) -> Action {
    registry.decide(&call(caller, [OP_SHOW, CARD, pipe, surface]))
}

#[test]
fn une_carte_ouverte_prete_la_table_et_la_memoire_et_montre_une_image() {
    const DENIED: Action = Action::Reply(status(STATUS_DENIED));
    let mut registry = adopted();
    assert_eq!(show_of(&mut registry, CHIP, 0, 0x1000), NONE);
    assert!(registry.open(0, 104 * MIB));
    for what in WRITTEN {
        assert_eq!(take_of(&mut registry, CHIP, what, 0), given(what, 0));
    }
    // La table seule se prend aussi en écriture, au rang 1.
    let table = What::StolenTable;
    assert_eq!(take_of(&mut registry, CHIP, table, 1), given(table, 1));
    assert_eq!(take_of(&mut registry, CHIP, table, 2), BAD);
    assert_eq!(take_of(&mut registry, CHIP, What::StolenMemory, 1), BAD);
    // Où une image se montre, c'est la porte du gestionnaire qui le juge
    // (`quartz_igd::Gate`) ; ici, la forme de la demande.
    for (pipe, surface) in [(0_u8, 0_u32), (3, 0xFFFF_F000)] {
        let shown = Action::Show {
            slot: 0,
            pipe,
            surface,
        };
        let action = show_of(&mut registry, CHIP, pipe.into(), surface.into());
        assert_eq!(action, shown);
    }
    // Un tuyau de trop, une adresse de travers ou trop haute.
    for (pipe, surface) in [
        (4, 0x1000),
        (256, 0x1000),
        (0, 0x1001),
        (0, 0x1800),
        (0, 1 << 32),
    ] {
        assert_eq!(show_of(&mut registry, CHIP, pipe, surface), BAD);
    }
    // Un autre droit n'en voit rien.
    for other in [CLASS, 0x03_80_00] {
        for what in WRITTEN {
            assert_eq!(take_of(&mut registry, other, what, 0), DENIED);
        }
        assert_eq!(show_of(&mut registry, other, 0, 0x1000), DENIED);
    }
    // Une nouvelle réclamation la referme.
    in_service(&mut registry, CHIP);
    for what in WRITTEN {
        assert_eq!(take_of(&mut registry, CHIP, what, 0), NONE);
    }
    assert_eq!(show_of(&mut registry, CHIP, 0, 0x1000), NONE);
}

#[test]
fn le_client_ne_croit_montree_qu_une_image_confirmee() {
    let mut link = Manager::new([STATUS_OK, 0, 0, 0], None);
    assert_eq!(show(&mut link, &CLAIM, 2, 0x5000), Ok(()));
    assert_eq!(link.asked, [[OP_SHOW, CARD, 2, 0x5000]]);
    for reply in [status(STATUS_NONE), [STATUS_OK, 1, 0, 0], [9, 0, 0, 0]] {
        let mut link = Manager::new(reply, None);
        assert!(show(&mut link, &CLAIM, 2, 0x5000).is_err());
    }
    let mut link = Manager::new([STATUS_OK, 0, 0, 0], Some(4096));
    assert_eq!(show(&mut link, &CLAIM, 2, 0x5000), Err(Error::Malformed));
    assert_eq!(link.closed, [9]);
}

#[test]
fn une_carte_n_est_ouverte_que_pour_qui_peut_la_tenir() {
    // La classe entière, sans nommer la puce : non.
    let mut registry = machine(0x8086, VGA, false);
    in_service(&mut registry, CLASS);
    registry.adopted(0);
    assert!(!registry.open(0, 104 * MIB));
    // Un autre fabricant, une autre classe d'affichage : non.
    for (vendor, class, caller) in [(0x1234, VGA, CHIP), (0x8086, 0x03_80_00, 0x0203_8000)] {
        let mut registry = machine(vendor, class, true);
        in_service(&mut registry, caller);
        registry.adopted(0);
        assert!(!registry.open(0, 104 * MIB), "{vendor:x} {class:x}");
    }
    // Pas adoptée, pas en service, une case qui n'existe pas : non.
    let mut registry = machine(0x8086, VGA, true);
    registry.adopted(0);
    assert!(!registry.open(0, 104 * MIB));
    in_service(&mut registry, CHIP);
    assert!(!registry.open(0, 104 * MIB));
    registry.adopted(0);
    assert!(!registry.open(1, 104 * MIB));
    for bytes in [0, 4095, STOLEN_MAX + 4096] {
        assert!(!registry.open(0, bytes), "{bytes}");
    }
    assert!(registry.open(0, STOLEN_MAX));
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
    let cases: [(Take, u64, [u64; 2]); 5] = [
        (|m| take_display(m, &CLAIM, 0), 3 * 4096, [5, 0]),
        (|m| take_display(m, &CLAIM, 3), 4 * 4096, [5, 3]),
        (
            |m| take_table_to_write(m, &CLAIM),
            STOLEN_TABLE_BYTES,
            [6, 1],
        ),
        (
            |m| take(m, &CLAIM, What::StolenTable),
            STOLEN_TABLE_BYTES,
            [6, 0],
        ),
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
        for (said, held) in [(bytes, 2 * bytes), (2 * bytes, bytes), (0, 0)] {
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
        take_stolen(&mut link, &CLAIM),
        Ok(Granted { handle: 9, bytes })
    );
    assert_eq!(link.asked, [[OP_TAKE, CARD, 7, 0]]);
    for bytes in [0, 4097, STOLEN_MAX + 4096] {
        let mut link = Manager::new(granted(bytes), Some(bytes));
        assert_eq!(take_stolen(&mut link, &CLAIM), Err(Error::Malformed));
        assert_eq!(link.closed, [9]);
    }
}

/// Aucune demande ne rend une page de registres inscriptible : la page du
/// plan porte aussi le transcodeur et des moteurs qui écrivent d'autres
/// registres d'après une liste en mémoire.
#[test]
fn aucune_page_de_registres_ne_se_prend_en_ecriture() {
    let mut registry = adopted();
    assert!(registry.open(0, 104 * MIB));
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
                        | What::StolenTable
                        | What::StolenMemory
                ),
                "{what:?}"
            );
        }
    }
}
