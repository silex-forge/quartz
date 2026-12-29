//! Le scénario `igd-revocation` : la fin d'un prêt jouée pour de bon sur la
//! mémoire d'une carte VGA de QEMU, prêtée à un pilote vivant qui y écrit sans
//! cesse et ne demande rien.
//!
//! **Vrai** : la mémoire dérivée et prêtée ([`Board::share`]), la machine du prêt
//! ([`Loan`]) et son échéance, la reprise par le noyau ([`Board::revoke`]),
//! l'effacement relu en entier ([`wipe`]). **Feint** : l'écran et la table
//! d'adresses, que cette carte n'a pas ; leurs étapes sont dites réussies.
//!
//! Ce chemin ne passe pas par `quartz_igd::Gate`. Il ne prête donc que la
//! mémoire d'une carte qui se lit 1234:1111 dans sa configuration, et que sa
//! page de contrôle dit assez grande ([`find`]) ; toute autre carte d'affichage,
//! une vraie carte Intel comprise, n'est pas même adoptée ([`decoy`]) ; virtio-gpu
//! se met en service comme d'ordinaire, sans rien pouvoir emprunter.

#[cfg(feature = "essai-refus")]
use core::sync::atomic::{AtomicBool, Ordering};

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CACHE_UNCACHED, CACHE_WRITE_COMBINING, Rights, clock_now,
    process_exit,
};
#[cfg(feature = "essai-refus")]
use basalte_sys::{Error, handle_close, handle_duplicate};
use quartz_igd::Clock;
use quartz_igd::takeover::{
    Cover, Doubt, Event, First, Loan, Order, Pages, Pixels, RETRY_NS, Report, State, Want, granted,
    wipe,
};
use quartz_pci::{Address, decoy};
use quartz_rt::device::{Functions, PAGE};
#[cfg(feature = "essai-refus")]
use quartz_rt::rights;
use quartz_rt::{Line, Say};
use quartz_wire::registry::{DISPLAY_RUNS, STATUS_BUSY, STATUS_DEVICE};

use super::desk::claimed_again;
use super::{Board, Card, Held, IMAGES_VA, Lent, TABLE_VA};

/// Marque lue dans l'image de démarrage : cette construction n'est pas
/// livrable.
#[used]
static TEST_BUILD: [u8; 43] = *b"QUARTZ-TEST-BUILD: devmgr essai-revocation\n";

/// Deux images de 3840 × 2160, prêtées et effacées.
const LENT: u64 = 2 * 3840 * 2160 * 4;
/// Deux images de 1920 × 1080 : le quart, dont la durée se dit aussi.
const QUARTER: u64 = LENT / 4;
/// Où elles sont dans la mémoire de la carte, que le scénario fait de 128 Mio :
/// loin de l'image que l'écran montre.
const PLACE: u64 = 64 << 20;

#[cfg(feature = "essai-relance")]
#[used]
static TEST_KILL: [u8; 40] = *b"QUARTZ-TEST-BUILD: devmgr essai-relance\n";
#[cfg(feature = "essai-engagement")]
#[used]
static TEST_HELD: [u8; 43] = *b"QUARTZ-TEST-BUILD: devmgr essai-engagement\n";
#[cfg(feature = "essai-tache")]
#[used]
static TEST_STAIN: [u8; 38] = *b"QUARTZ-TEST-BUILD: devmgr essai-tache\n";
#[cfg(feature = "essai-refus")]
#[used]
static TEST_REFUSED: [u8; 38] = *b"QUARTZ-TEST-BUILD: devmgr essai-refus\n";
#[cfg(feature = "essai-enlisement")]
#[used]
static TEST_BOGGED: [u8; 43] = *b"QUARTZ-TEST-BUILD: devmgr essai-enlisement\n";

/// La décision par laquelle le pilote du scénario `igd-relance` fait mourir ce
/// gestionnaire (`essai-relance`).
const KILL: u64 = u64::MAX;
/// La décision d'un emprunt à retenir (`essai-engagement`).
const HELD: u64 = 2;
/// Une demande retenue l'est au plus ce temps : le pilote n'a pas réclamé la carte.
const HELD_NS: u64 = 1_000_000_000;
/// Le témoin d'une demande retenue, au début de la dernière suite de pages que tout
/// pilote de la carte lit : l'heure, et la même brouillée par ce mot. La console
/// écrit au même endroit : il est réécrit sans cesse.
const WITNESS: u64 = 0x656e_6761_6765_6421;

/// Ce que dure une demande sur cet écran feint : un rafraîchissement qui tarde,
/// bien au-delà des 16 ms d'ordinaire et dans le budget de 250 ms du vrai.
const REFRESH_NS: u64 = 100_000_000;

/// Ce que l'effacement attend au plus un emprunt à refuser (`essai-enlisement`).
const REFUSED_NS: u64 = 30_000_000_000;

/// Les registres de la page de contrôle de la carte VGA de QEMU.
const DISPI_ID: u64 = 0x500;
const DISPI_BLOCKS: u64 = 0x514;

/// Ce que [`find`] rend.
pub use quartz_igd::Lent as Found;

/// Ce qui se prête de `card` ; rien si ce n'est pas la carte VGA de QEMU, si sa
/// mémoire ne va pas jusque-là, ou si ce gestionnaire a été relancé : le précédent a
/// pu mourir avant d'effacer ce qu'il prêtait, et rien ne l'efface avant un prêt.
pub fn find(root: u64, card: &Card, functions: &mut Functions, restarts: u64) -> Option<Lent> {
    if First::new(restarts).is_none() {
        tell(
            b"devmgr: revocation trial: REFUSED, device manager restarted, memory content unknown",
        );
        return None;
    }
    let found = room(root, card, functions);
    if found.is_none() {
        tell(b"devmgr: revocation trial: REFUSED, not enough memory of QEMU's VGA card");
    }
    found
}

fn room(root: u64, card: &Card, functions: &mut Functions) -> Option<Lent> {
    let [bus, low] = card.address.to_be_bytes();
    let control = decoy::control(functions, Address::new(bus, low >> 3, low & 7)?);
    functions.release();
    let page = Lent {
        base: control?,
        bytes: PAGE,
    };
    let page = Held::map(root, page, TABLE_VA, ACCESS_READ, CACHE_UNCACHED)?;
    let id = page.region.read16(DISPI_ID);
    let blocks = page.region.read16(DISPI_BLOCKS);
    page.release();
    let base = card.registers.0.checked_mul(PAGE)?.checked_add(PLACE)?;
    decoy::holds(id, blocks, PLACE + LENT).then_some(Lent { base, bytes: LENT })
}

/// Un prêt sans écran.
pub struct Screen {
    board: Board,
    loan: Loan,
    words: u64,
    wiping: Wiping,
    cover: Cover,
    /// `essai-enlisement` : les emprunts refusés, les images dues, puis en cours
    /// d'effacement ; et jusqu'à quand l'effacement attend le premier de ceux-ci.
    refused: (u64, u64),
    held: Option<u64>,
}

/// Un effacement en cours, tranche après tranche ; des microsecondes.
#[derive(Default)]
struct Wiping {
    zeros: u64,
    steps: u64,
    /// À effacer et relire.
    spent: u64,
    /// Les premiers mots, un quart au moins, et leur durée.
    quarter: Option<(u64, u64)>,
    /// L'heure de la première tranche et celle de la fin de la dernière.
    during: (u64, u64),
}

/// Prête la mémoire de `device` : la poignée, ses droits et sa taille.
pub fn lend(
    root: u64,
    card: &Card,
    images: Lent,
    decision: u64,
    _: &Functions,
    screen: &mut Option<Screen>,
) -> Result<(u64, Rights, u64), u64> {
    if let Some(lent) = screen {
        return Err(lent.refuse());
    }
    let mut board = Board::new(root, card);
    let access = ACCESS_READ | ACCESS_WRITE;
    board.images =
        Held::map(root, images, IMAGES_VA, access, CACHE_WRITE_COMBINING).map(|held| (held, 0));
    let kept = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    let shared = board.images.is_some().then(|| board.share(images, kept));
    tell(b"devmgr: revocation trial, screen and address table feigned");
    let Some(handle) = shared.flatten() else {
        tell(b"devmgr: revocation trial: memory refused by the kernel");
        board.release();
        return Err(STATUS_DEVICE);
    };
    let words = images.bytes / 8;
    let taken = screen.insert(Screen {
        board,
        loan: Loan::new(decision, words),
        words,
        wiping: Wiping::default(),
        cover: Cover::new(words),
        refused: (0, 0),
        held: None,
    });
    taken.run(Event::Posed);
    if cfg!(feature = "essai-engagement") {
        // La place de la table, que cette carte n'a pas.
        let page = DISPLAY_RUNS
            .last()
            .and_then(|&(run, _)| card.registers.0.checked_add(u64::from(run)))
            .and_then(|page| page.checked_mul(PAGE))
            .map(|base| Lent { base, bytes: PAGE });
        taken.board.table =
            page.and_then(|page| Held::map(root, page, TABLE_VA, access, CACHE_UNCACHED));
        if decision == HELD {
            taken.hold();
        }
    }
    Ok((handle, kept, images.bytes))
}

impl Screen {
    /// Le pilote demande `want`.
    pub fn ask(&mut self, _: &Functions, decision: u64, want: Want) -> bool {
        let lent = matches!(self.loan.state(), State::Posed { .. } | State::Shown { .. });
        if cfg!(feature = "essai-relance") && decision == KILL && lent {
            tell(b"devmgr: revocation trial: killed by the scenario, memory still lent");
            process_exit(crate::EXIT_KERNEL)
        }
        let granted = self.run(Event::Ask { decision, want });
        if cfg!(feature = "essai-engagement") && granted && want == Want::Show(1) {
            self.hold();
        }
        granted
    }

    /// Retient la demande admise, pas encore jugée une dernière fois, jusqu'à ce que
    /// la carte soit réclamée de nouveau, et [`REFRESH_NS`] de plus : la réponse à la
    /// réclamation doit arriver avant. Le témoin le dit au pilote.
    fn hold(&mut self) {
        let now = || clock_now(0).unwrap_or(0);
        let (start, mut end) = (now(), 0);
        while !claimed_again() && end < start.saturating_add(HELD_NS) {
            if let Some(page) = &self.board.table {
                page.region.write64(0, start);
                page.region.write64(8, start ^ WITNESS);
            }
            self.board.pause(1_000_000);
            end = now();
        }
        self.board.pause(REFRESH_NS);
        Line::new()
            .text(if claimed_again() {
                b"devmgr: revocation trial: request held from " as &[u8]
            } else {
                b"devmgr: revocation trial: FAILED, card not claimed again, request held from "
            })
            .decimal(start / 1_000)
            .text(b" to ")
            .decimal(now() / 1_000)
            .text(b" us")
            .alone();
    }

    /// Un emprunt de plus, la mémoire déjà prêtée : refusé, et compté selon où en est le
    /// prêt. Pendant l'effacement, [`STATUS_BUSY`] : le pilote sait qu'il peut s'arrêter.
    fn refuse(&mut self) -> u64 {
        if cfg!(feature = "essai-enlisement") {
            match self.loan.state() {
                State::Owing { .. } => self.refused.0 = self.refused.0.saturating_add(1),
                State::Erasing { .. } => {
                    self.refused.1 = self.refused.1.saturating_add(1);
                    return STATUS_BUSY;
                }
                _ => {}
            }
        }
        STATUS_DEVICE
    }

    /// `essai-enlisement` : l'effacement commencé attend, entre deux tranches, qu'un
    /// emprunt soit refusé, [`REFUSED_NS`] au plus. Rend quand y revenir.
    fn suspended(&mut self) -> Option<u64> {
        let erasing = matches!(self.loan.state(), State::Erasing { .. });
        if !cfg!(feature = "essai-enlisement") || !erasing || self.refused.1 > 0 {
            return None;
        }
        let now = self.board.now()?;
        let end = *self.held.get_or_insert(now.saturating_add(REFUSED_NS));
        (now < end).then(|| now.saturating_add(1_000_000))
    }

    /// Le pilote n'est plus là.
    pub fn gone(&mut self) {
        self.run(Event::Gone);
    }

    fn run(&mut self, event: Event) -> bool {
        let granted = self.pass(event);
        if self.loan.deadline().is_none() && self.board.images.is_some() {
            self.tell();
            self.board.release();
        }
        granted
    }

    fn pass(&mut self, mut event: Event) -> bool {
        let kind = self.loan.kind(event);
        loop {
            let step = self.loan.on(event, self.board.now());
            if let Some(Report::Lost(_, Pages::Lent)) = step.report {
                tell(b"devmgr: revocation trial: loan ABANDONED, images owed, asked for again");
            }
            event = match step.order {
                Order::Done => break,
                Order::Check { next: None, .. } => Event::Checked(self.refreshed()),
                Order::Check { .. } => Event::Checked(Ok(())),
                Order::Show(_) => Event::Taken(self.refreshed()),
                Order::Home { wait: true, .. } | Order::Revoke { wait: true, .. }
                    if !self.board.pause(RETRY_NS) =>
                {
                    Event::Unrested
                }
                Order::Home { .. } => Event::Scanned(Ok(())),
                Order::Revoke { linger, .. } => {
                    let (done, (began, end)) = timed(|| self.board.revoke(linger));
                    Line::new()
                        .text(if done {
                            b"devmgr: revocation trial: memory taken back in " as &[u8]
                        } else {
                            b"devmgr: revocation trial: memory NOT taken back after "
                        })
                        .decimal(end.saturating_sub(began))
                        .text(b" us, from ")
                        .decimal(began)
                        .text(b" to ")
                        .decimal(end)
                        .text(b" us")
                        .alone();
                    Event::Revoked(done)
                }
                Order::Erase { from, count } => {
                    if !self.cover.open() {
                        self.wiping = Wiping::default();
                    }
                    Event::Erased(self.erase(from, count))
                }
                Order::Restore => Event::Restored(Ok(())),
            };
        }
        granted(kind, self.loan.state())
    }

    /// L'attente d'un rafraîchissement, feinte.
    fn refreshed(&mut self) -> Result<(), Doubt> {
        let waited = self.board.pause(REFRESH_NS);
        if waited { Ok(()) } else { Err(Doubt::Clock) }
    }

    /// Efface et relit `count` mots à partir du mot `from`. Rend combien sont à
    /// zéro.
    fn erase(&mut self, from: u64, count: u64) -> u64 {
        let (board, wiping) = (&mut self.board, &mut self.wiping);
        let (zeros, (began, end)) = timed(|| wipe(board, from.saturating_mul(8), count));
        let done = from.saturating_add(count);
        if wiping.steps == 0 {
            wiping.during.0 = began;
        }
        wiping.during.1 = end;
        wiping.zeros = wiping.zeros.saturating_add(zeros);
        wiping.steps = wiping.steps.saturating_add(1);
        wiping.spent = wiping.spent.saturating_add(end.saturating_sub(began));
        if done >= QUARTER / 8 && wiping.quarter.is_none() {
            wiping.quarter = Some((done, wiping.spent));
        }
        self.cover.slice(from, count, zeros);
        zeros
    }

    /// Ce qui s'est passé, une fois le prêt fini.
    fn tell(&self) {
        let wiping = &self.wiping;
        let (quarter, spent) = wiping.quarter.unwrap_or_default();
        Line::new()
            .text(b"devmgr: revocation trial: ")
            .decimal(wiping.zeros)
            .text(b" words of ")
            .decimal(self.words)
            .text(b" erased and read back in ")
            .decimal(wiping.spent)
            .text(b" us, the first ")
            .decimal(quarter)
            .text(b" in ")
            .decimal(spent)
            .text(b" us")
            .alone();
        Line::new()
            .text(b"devmgr: revocation trial: steps ")
            .decimal(wiping.steps)
            .text(b", from ")
            .decimal(wiping.during.0)
            .text(b" to ")
            .decimal(wiping.during.1)
            .text(b" us")
            .alone();
        Line::new()
            .text(b"devmgr: revocation trial: ")
            .decimal(self.cover.whole)
            .text(b" whole wipes, ")
            .decimal(self.cover.missed)
            .text(b" with one word not at zero, ")
            .decimal(self.cover.irregular)
            .text(b" irregular")
            .alone();
        Line::new()
            .text(b"devmgr: revocation trial: screen thread stack, ")
            .decimal(super::desk::depth::used().unwrap_or(u64::MAX))
            .text(b" bytes used")
            .alone();
        if cfg!(feature = "essai-enlisement") {
            Line::new()
                .text(b"devmgr: revocation trial: loan asked again and refused, ")
                .decimal(self.refused.0)
                .text(b" times owed, ")
                .decimal(self.refused.1)
                .text(b" times being erased")
                .alone();
        }
        tell(match self.loan.state() {
            State::Returned => {
                b"devmgr: revocation trial: loan over, memory taken back and erased" as &[u8]
            }
            State::Lost(Pages::Erased) => {
                b"devmgr: revocation trial: memory taken back and erased after the loan was abandoned"
            }
            _ => b"devmgr: revocation trial: loan ABANDONED, images owed",
        });
    }
}

fn tell(text: &'static [u8]) {
    Line::new().text(text).alone();
}

/// Ce que rend `work`, et les heures, en microsecondes, d'avant et d'après.
fn timed<T>(work: impl FnOnce() -> T) -> (T, (u64, u64)) {
    let start = clock_now(0).unwrap_or(0);
    let done = work();
    let end = clock_now(0).unwrap_or(0);
    (done, (start / 1_000, end / 1_000))
}

/// Ce que dure la reprise de plus : le prêt est abandonné après 22 s.
#[cfg(feature = "essai-enlisement")]
const BOGGED_NS: u64 = 32_000_000_000;

/// Une reprise qui finit après l'abandon (`essai-enlisement`) : le noyau n'est appelé
/// que [`BOGGED_NS`] plus tard, et d'ici là la mémoire reste au pilote.
#[cfg(feature = "essai-enlisement")]
pub fn bogged() {
    tell(b"devmgr: revocation trial: recall bogged down");
    let _ = quartz_rt::pause(BOGGED_NS);
    tell(b"devmgr: revocation trial: recall under way at last");
}

/// Au premier partage, un droit que la dérivée n'a pas : le noyau refuse le double.
#[cfg(feature = "essai-refus")]
pub fn too_much() -> u64 {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if ASKED.swap(true, Ordering::Relaxed) {
        0
    } else {
        rights(Rights::DMA)
    }
}

/// Ce double a été refusé : pour ses droits, et la dérivée est fermée ?
#[cfg(feature = "essai-refus")]
pub fn given_back(error: Error, closed: Result<(), Error>) {
    tell(if error == Error::AccessDenied && closed.is_ok() {
        b"devmgr: revocation trial: duplicate refused for its rights, derived handle closed"
            as &[u8]
    } else {
        b"devmgr: FAILED revocation trial, duplicate not refused for its rights, or handle kept"
    });
}

/// L'appel du noyau ; le premier, par un double sans le droit de reprendre, fermé
/// ensuite. Ce que le noyau répond est rendu tel quel.
#[cfg(feature = "essai-refus")]
pub fn memory_revoke(lent: u64) -> Result<(), Error> {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if ASKED.swap(true, Ordering::Relaxed) {
        return basalte_sys::memory_revoke(lent);
    }
    let weak = handle_duplicate(lent, rights(Rights::READ), 0, 0)?;
    let answer = basalte_sys::memory_revoke(weak);
    let closed = handle_close(weak);
    tell(if answer == Err(Error::AccessDenied) && closed.is_ok() {
        b"devmgr: revocation trial: recall refused by the kernel" as &[u8]
    } else {
        b"devmgr: FAILED revocation trial, recall not refused, or handle kept"
    });
    answer
}

/// Finit le prêt à son heure. Rend celle où revenir au plus tard.
pub fn wake(screen: &mut Option<Screen>) -> Option<u64> {
    let screen = screen.as_mut()?;
    screen.loan.deadline()?;
    if let Some(later) = screen.suspended() {
        return Some(later);
    }
    screen.run(Event::Tick);
    screen.loan.deadline()
}
