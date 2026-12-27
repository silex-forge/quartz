//! Reprendre l'écran le temps d'une image fixe, puis tout rendre : essai
//! seulement, une construction livrée n'a pas ce module.
//!
//! L'enchaînement entier, ses vérifications et ses replis sont dans
//! `quartz_igd::takeover`, où ils s'essaient ; ce module n'y met que les
//! appels au noyau et le journal. Aucun registre n'est écrit d'ici : le
//! gestionnaire écrit l'adresse de l'image, et elle seule.
//!
//! Une seule reprise par démarrage. Si ce pilote meurt image montrée, elle
//! reste à l'écran jusqu'au redémarrage de la machine : `init` ne le relance
//! pas, et un pilote relancé quand même n'écrit rien ([`First`]).

use core::sync::atomic::AtomicU64;

use basalte_sys::{ACCESS_READ, ACCESS_WRITE, handle_close, process_exit};
use quartz_igd::takeover::{
    Entries, First, Kept, Memory, Outcome, RETRY_NS, Surface, TRIES, Undone, judge,
};
use quartz_igd::{Clock, Outcome as Survey, Pipe, Registers, Stolen};
use quartz_rt::device::{PAGE, Region, drain};
use quartz_rt::{Line, Say, ScreenLink, pause, say};
use quartz_wire::registry::{self, Claim, STOLEN_TABLE_BYTES, What};

use crate::Card;

/// Marque lue dans l'image de démarrage : cette construction n'est pas
/// livrable.
#[used]
static TEST_BUILD: [u8; 37] = *b"QUARTZ-TEST-BUILD: igd essai-reprise\n";

const TABLE_VA: u64 = 377 << 30;
const STOLEN_VA: u64 = 378 << 30;
const ARMED_VA: u64 = 379 << 30;

/// Ce que l'image fixe reste à l'écran : le temps de la regarder.
const HOLD_NS: u64 = 10_000_000_000;

/// La table d'adresses d'avant. Ici, et nulle part où la carte ou un autre
/// service puisse écrire.
static KEPT: Kept = [const { AtomicU64::new(0) }; size_of::<Kept>() / 8];

/// Une mémoire tenue, projetée.
struct Held {
    region: Region,
    handle: u64,
}

impl Held {
    fn map(handle: u64, va: u64, bytes: u64, access: u64) -> Result<Self, &'static [u8]> {
        match Region::map(handle, va, bytes / PAGE, access) {
            Ok(region) => Ok(Self { region, handle }),
            Err(_) => {
                let _ = handle_close(handle);
                Err(b"memory not mapped (quota?)")
            }
        }
    }
}

/// Tout ce que `quartz_igd::takeover` demande.
struct Board<'l, 'b> {
    link: &'l mut ScreenLink<'b>,
    claim: Claim,
    card: Card,
    table: Held,
    /// Prise une fois tout jugé.
    data: Option<Held>,
}

impl Registers for Board<'_, '_> {
    fn read(&mut self, offset: u32) -> u32 {
        self.card.read(offset)
    }
}

impl Clock for Board<'_, '_> {
    fn now(&mut self) -> Option<u64> {
        self.card.now()
    }

    fn pause(&mut self, ns: u64) {
        self.card.pause(ns);
    }
}

impl Entries for Board<'_, '_> {
    fn entry(&mut self, index: u32) -> u64 {
        self.table.region.read64(u64::from(index).saturating_mul(8))
    }
}

impl Memory for Board<'_, '_> {
    fn set_entry(&mut self, index: u32, value: u64) {
        let at = u64::from(index).saturating_mul(8);
        self.table.region.write64(at, value);
    }

    fn load(&mut self, offset: u64) -> u64 {
        self.data
            .as_ref()
            .map_or(u64::MAX, |data| data.region.read64(offset))
    }

    fn store(&mut self, offset: u64, value: u64) {
        if let Some(data) = &self.data {
            data.region.write64(offset, value);
        }
    }

    fn settle(&mut self) {
        drain();
    }
}

impl Surface for Board<'_, '_> {
    fn show(&mut self, pipe: Pipe, address: u32) -> bool {
        // Les pixels et la table d'abord : l'écriture combinée est vidée
        // avant que la carte n'apprenne la nouvelle adresse.
        drain();
        registry::show(self.link, &self.claim, pipe as u8, address).is_ok()
    }
}

const REFUSED: &[u8] = b"display memory not lent by the device manager";
const LOCKED: &[u8] = b"writing refused by the device manager";
const WRITTEN: u64 = ACCESS_READ | ACCESS_WRITE;

/// Prend la table d'adresses, en lecture : juger ne demande rien de plus.
fn borrow_table(link: &mut ScreenLink<'_>, claim: &Claim) -> Result<Held, &'static [u8]> {
    let table = registry::take(link, claim, What::StolenTable).map_err(|_| REFUSED)?;
    Held::map(table, TABLE_VA, STOLEN_TABLE_BYTES, ACCESS_READ)
}

/// Échange la table tenue en lecture contre la même, en écriture.
fn arm_table(board: &mut Board<'_, '_>) -> Result<(), &'static [u8]> {
    let table = registry::take_table_to_write(board.link, &board.claim).map_err(|_| LOCKED)?;
    let armed = Held::map(table, ARMED_VA, STOLEN_TABLE_BYTES, WRITTEN)?;
    let read = core::mem::replace(&mut board.table, armed);
    read.region.release(read.handle);
    Ok(())
}

/// Prend la mémoire volée, là où l'examen l'a vue. **La projeter prend
/// l'écran au noyau** (Basalte 0.44.0) : en dernier, quand tout est jugé.
fn borrow_data(
    link: &mut ScreenLink<'_>,
    claim: &Claim,
    place: &Stolen,
) -> Result<Held, &'static [u8]> {
    let data = registry::take_stolen(link, claim).map_err(|_| LOCKED)?;
    if data.bytes != place.bytes {
        let _ = handle_close(data.handle);
        return Err(b"stolen memory not where expected");
    }
    Held::map(data.handle, STOLEN_VA, data.bytes, WRITTEN)
}

fn line(what: &'static [u8], why: &'static [u8]) {
    Line::new()
        .text(b"igd: takeover: ")
        .text(what)
        .text(b" (")
        .text(why)
        .text(b")")
        .say();
}

/// Rien n'a été écrit, et rien ne le sera.
fn abstain(why: &'static [u8]) -> ! {
    line(b"not tried, nothing written", why);
    process_exit(0)
}

/// Reprend l'écran le temps d'une image fixe, puis le rend. `survey` est le
/// passage à blanc qui vient d'être dit au journal ; `restarts`, les relances
/// de ce service.
pub fn run(
    link: &mut ScreenLink<'_>,
    claim: Claim,
    card: Card,
    survey: &Survey,
    restarts: u64,
) -> ! {
    let Some(first) = First::new(restarts) else {
        abstain(b"started again: screen and table NOT checked, power the machine off")
    };
    let place = match survey.verdict.and(survey.stolen) {
        Ok(place) => place,
        Err(why) => abstain(why.why()),
    };
    let table = match borrow_table(link, &claim) {
        Ok(table) => table,
        Err(why) => abstain(why),
    };
    let mut board = Board {
        link,
        claim,
        card,
        table,
        data: None,
    };
    let judged = match judge(&mut board, survey, &first) {
        Ok(judged) => judged,
        Err(why) => abstain(why.why()),
    };
    if judged.trouble != 0 {
        say(b"igd: takeover: the card already reported faults before us, these are ignored\n");
    }
    // Le jugement est favorable : le reste se demande maintenant, et le
    // gestionnaire le refuse tant que les pages ne sont pas prouvées libres.
    if let Err(why) = arm_table(&mut board) {
        abstain(why);
    }
    match borrow_data(board.link, &board.claim, &place) {
        Ok(data) => board.data = Some(data),
        Err(why) => abstain(why),
    }
    say(b"igd: takeover: trial, eight bars in a white frame for 10 s\n");
    let Outcome {
        shown,
        undone,
        mut attempt,
    } = judged.show(&mut board, &KEPT, HOLD_NS);
    match shown {
        Ok(frames) => Line::new()
            .text(b"igd: takeover: image address scanned for ")
            .decimal(u64::from(frames))
            .text(b" refreshes, no fault seen in the card's registers, pixels NOT checked")
            .say(),
        Err(doubt) => line(b"image not shown, or no longer", doubt.why()),
    }
    let mut given = undone;
    for _ in 1..TRIES {
        if given.is_ok() {
            break;
        }
        let _ = pause(RETRY_NS);
        given = attempt.undo(&mut board);
    }
    match given {
        Ok(Undone::Nothing) => say(b"igd: takeover: screen and table never taken\n"),
        Ok(Undone::Everything) => say(b"igd: takeover: screen and table given back\n"),
        Err(stuck) => line(
            b"NOT given back, GIVING UP, power the machine off",
            stuck.why(),
        ),
    }
    process_exit(0)
}
