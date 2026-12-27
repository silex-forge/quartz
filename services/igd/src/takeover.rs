//! Reprendre l'écran le temps d'une image fixe, puis tout rendre : essai
//! seulement, une construction livrée n'a pas ce module.
//!
//! L'enchaînement entier, ses vérifications et ses replis sont dans
//! `quartz_igd::takeover`, où ils s'essaient ; ce module n'y met que les
//! appels au noyau et le journal. Il n'écrit qu'un registre, l'adresse du
//! plan, par la seule page de registres qu'il projette en écriture.
//!
//! Tant que quelque chose reste à rendre, quelqu'un essaie : dix fois dans
//! ce processus, puis dans trois processus relancés par `init` ; après quoi
//! l'état laissé est dit, et plus rien n'est écrit.

use basalte_sys::{ACCESS_READ, ACCESS_WRITE, handle_close, process_exit};
use quartz_igd::takeover::{
    Entries, Memory, Next, Outcome, RETRY_NS, Restarted, Surface, Undone, after_failure, judge,
    lit_pipe, recover,
};
use quartz_igd::{Clock, Pipe, Registers, Stolen, regs, stolen};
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
const PLANE_VA: u64 = 379 << 30;

/// Ce que l'image fixe reste à l'écran : le temps de la regarder.
const HOLD_NS: u64 = 10_000_000_000;

/// L'écran ou la table ne sont pas rendus : `init` relance.
const EXIT_SCREEN: u64 = 5;

/// Une mémoire tenue, projetée en lecture et en écriture.
struct Held {
    region: Region,
    handle: u64,
}

impl Held {
    fn map(handle: u64, va: u64, bytes: u64) -> Result<Self, &'static [u8]> {
        match Region::map(handle, va, bytes / PAGE, ACCESS_READ | ACCESS_WRITE) {
            Ok(region) => Ok(Self { region, handle }),
            Err(_) => {
                let _ = handle_close(handle);
                Err(b"memory not mapped (quota?)")
            }
        }
    }

    fn release(self) {
        self.region.release(self.handle);
    }
}

/// Tout ce que `quartz_igd::takeover` demande.
struct Board {
    card: Card,
    table: Held,
    data: Held,
    /// La page de l'adresse du plan, et son tuyau.
    plane: Option<(Pipe, Held)>,
    place: Stolen,
}

impl Registers for Board {
    fn read(&mut self, offset: u32) -> u32 {
        self.card.read(offset)
    }
}

impl Clock for Board {
    fn now(&mut self) -> Option<u64> {
        self.card.now()
    }

    fn pause(&mut self, ns: u64) {
        self.card.pause(ns);
    }
}

impl Entries for Board {
    fn entry(&mut self, index: u32) -> u64 {
        self.table.region.read64(u64::from(index).saturating_mul(8))
    }
}

impl Memory for Board {
    fn set_entry(&mut self, index: u32, value: u64) {
        let at = u64::from(index).saturating_mul(8);
        self.table.region.write64(at, value);
    }

    fn load(&mut self, offset: u64) -> u64 {
        self.data.region.read64(offset)
    }

    fn store(&mut self, offset: u64, value: u64) {
        self.data.region.write64(offset, value);
    }

    fn settle(&mut self) {
        drain();
    }
}

impl Surface for Board {
    fn show(&mut self, pipe: Pipe, address: u32) -> bool {
        let Some((_, held)) = self.plane.as_ref().filter(|(lent, _)| *lent == pipe) else {
            return false;
        };
        let within = u64::from(regs::PLANE_SURF & 0xFFF);
        // Les pixels et la table d'abord : l'écriture combinée est vidée
        // avant que la carte n'apprenne la nouvelle adresse.
        drain();
        held.region.write32(within, address);
        // Relue : l'écriture est arrivée.
        let _ = held.region.read32(within);
        true
    }
}

impl Board {
    /// Prend la table d'adresses, la mémoire volée et la page du plan du
    /// tuyau allumé. Rien n'y est écrit ; tout est rendu en cas de refus.
    fn new(
        link: &mut ScreenLink<'_>,
        claim: &Claim,
        mut card: Card,
    ) -> Result<Self, &'static [u8]> {
        let lent = Self::memory(link, claim, &mut card);
        let (place, table, data) = match lent {
            Ok(lent) => lent,
            Err(why) => {
                card.release();
                return Err(why);
            }
        };
        let mut board = Self {
            card,
            table,
            data,
            plane: None,
            place,
        };
        match board.plane(link, claim) {
            Ok(plane) => {
                board.plane = Some(plane);
                Ok(board)
            }
            Err(why) => {
                board.release();
                Err(why)
            }
        }
    }

    fn memory(
        link: &mut ScreenLink<'_>,
        claim: &Claim,
        card: &mut Card,
    ) -> Result<(Stolen, Held, Held), &'static [u8]> {
        let refused: &[u8] = b"stolen memory not lent";
        let place = stolen(card).map_err(quartz_igd::Abstain::why)?;
        let table = registry::take(link, claim, What::StolenTable).map_err(|_| refused)?;
        let table = Held::map(table, TABLE_VA, STOLEN_TABLE_BYTES)?;
        let data = match registry::take_stolen(link, claim) {
            Ok(data) if data.bytes == place.bytes => Held::map(data.handle, STOLEN_VA, data.bytes),
            Ok(data) => {
                let _ = handle_close(data.handle);
                Err(b"stolen memory not where expected" as &[u8])
            }
            Err(_) => Err(refused),
        };
        match data {
            Ok(data) => Ok((place, table, data)),
            Err(why) => {
                table.release();
                Err(why)
            }
        }
    }

    fn plane(
        &mut self,
        link: &mut ScreenLink<'_>,
        claim: &Claim,
    ) -> Result<(Pipe, Held), &'static [u8]> {
        let pipe = lit_pipe(self).map_err(quartz_igd::Abstain::why)?;
        let handle = registry::take_plane(link, claim, pipe as u8)
            .map_err(|_| b"plane page not lent" as &[u8])?;
        Ok((pipe, Held::map(handle, PLANE_VA, PAGE)?))
    }

    /// Rend tout au noyau.
    fn release(self) {
        self.card.release();
        for held in [
            Some(self.table),
            Some(self.data),
            self.plane.map(|(_, held)| held),
        ] {
            held.into_iter().for_each(Held::release);
        }
    }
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

/// Après le `tries`-ième essai manqué : attend avant le suivant, ou finit ce
/// processus en disant l'état laissé.
fn failed(restarts: u64, tries: &mut u32, why: &'static [u8]) {
    match after_failure(restarts, *tries) {
        Next::Retry => {
            let _ = pause(RETRY_NS);
            *tries = tries.saturating_add(1);
        }
        Next::Exit => {
            line(b"NOT given back, another process will try", why);
            process_exit(EXIT_SCREEN)
        }
        Next::GiveUp => {
            line(b"NOT given back, GIVING UP, power the machine off", why);
            process_exit(0)
        }
    }
}

/// Un processus relancé rend ce que le précédent a pris, puis finit : il ne
/// reprend jamais l'écran. Revient si ce processus est le premier.
pub fn after_death(link: &mut ScreenLink<'_>, restarts: u64) {
    let Some(proof) = Restarted::new(restarts) else {
        return;
    };
    say(b"igd: takeover: started again after a death, giving the screen back\n");
    let mut tries = 1;
    loop {
        // Une carte introuvable n'est pas « rien à rendre ».
        let why = match crate::claim(link)
            .ok_or(b"card not reached: screen and table NOT checked" as &[u8])
            .and_then(|(claim, card)| Board::new(link, &claim, card))
        {
            Ok(mut board) => {
                let place = board.place;
                let given = recover(&mut board, &place, &proof);
                board.release();
                match given {
                    Ok(done) => given_back(done),
                    Err(stuck) => stuck.why(),
                }
            }
            Err(why) => why,
        };
        failed(restarts, &mut tries, why);
    }
}

fn given_back(done: Undone) -> ! {
    say(match done {
        Undone::Nothing => b"igd: takeover: screen and table already the firmware's\n" as &[u8],
        Undone::Everything => b"igd: takeover: screen and table given back\n",
    });
    process_exit(0)
}

/// Reprend l'écran le temps d'une image fixe, puis le rend.
pub fn run(link: &mut ScreenLink<'_>, claim: &Claim, card: Card) -> ! {
    let mut board = match Board::new(link, claim, card) {
        Ok(board) => board,
        Err(why) => {
            line(b"not tried, nothing written", why);
            process_exit(0)
        }
    };
    let place = board.place;
    let judged = match judge(&mut board, &place) {
        Ok(judged) => judged,
        Err(why) => {
            line(b"not tried, nothing written", why.why());
            process_exit(0)
        }
    };
    say(b"igd: takeover: trial, eight bars in a white frame for 10 s\n");
    let Outcome {
        shown,
        undone,
        attempt,
    } = judged.show(&mut board, HOLD_NS);
    match shown {
        Ok(frames) => Line::new()
            .text(b"igd: takeover: image scanned out for ")
            .decimal(u64::from(frames))
            .text(b" refreshes, no fault reported by the card")
            .say(),
        Err(doubt) => line(b"image not shown, or no longer", doubt.why()),
    }
    let mut tries = 1;
    let mut given = undone;
    loop {
        match given {
            Ok(done) => given_back(done),
            Err(stuck) => failed(0, &mut tries, stuck.why()),
        }
        given = attempt.undo(&mut board, &place);
    }
}
