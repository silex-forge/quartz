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

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CACHE_UNCACHED, CACHE_WRITE_COMBINING, Rights, clock_now,
};
use quartz_igd::Clock;
use quartz_igd::takeover::{
    Doubt, Event, Loan, Memory, Order, RETRY_NS, State, Want, granted, wipe,
};
use quartz_pci::{Address, decoy};
use quartz_rt::device::{Functions, PAGE};
use quartz_rt::{Line, Say, say};
use quartz_wire::registry::STATUS_DEVICE;

use super::{Board, Held, IMAGES_VA, Lent, TABLE_VA};
use crate::Device;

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

/// Les registres de la page de contrôle de la carte VGA de QEMU.
const DISPI_ID: u64 = 0x500;
const DISPI_BLOCKS: u64 = 0x514;

/// Ce qui se prête de `device` ; rien si ce n'est pas la carte VGA de QEMU, ou
/// si sa mémoire ne va pas jusque-là.
pub fn find(root: u64, device: &Device, functions: &mut Functions) -> Option<Lent> {
    let found = room(root, device, functions);
    if found.is_none() {
        say(b"devmgr: revocation trial: REFUSED, not enough memory of QEMU's VGA card\n");
    }
    found
}

fn room(root: u64, device: &Device, functions: &mut Functions) -> Option<Lent> {
    let [bus, low] = device.address.to_be_bytes();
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
    let base = device.registers.0.checked_mul(PAGE)?.checked_add(PLACE)?;
    decoy::holds(id, blocks, PLACE + LENT).then_some(Lent { base, bytes: LENT })
}

/// Un prêt sans écran.
pub struct Screen {
    slot: usize,
    board: Board,
    loan: Loan,
    words: u64,
    wiping: Wiping,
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
    /// La plus longue absence du gestionnaire, du début d'un passage à sa fin :
    /// la reprise des images et les lignes du journal y comptent, sauf celle qui
    /// la dit.
    longest: u64,
    /// L'heure de la première tranche et celle de la fin de la dernière.
    during: (u64, u64),
}

/// Prête la mémoire de `device` : la poignée, ses droits et sa taille.
pub fn lend(
    root: u64,
    slot: usize,
    device: &Device,
    decision: u64,
    _: Option<&Functions>,
    screen: &mut Option<Screen>,
) -> Result<(u64, Rights, u64), u64> {
    let images = device.lent.ok_or(STATUS_DEVICE)?;
    if screen.is_some() {
        return Err(STATUS_DEVICE);
    }
    let mut board = Board::new(root, device);
    let access = ACCESS_READ | ACCESS_WRITE;
    board.images =
        Held::map(root, images, IMAGES_VA, access, CACHE_WRITE_COMBINING).map(|held| (held, 0));
    let kept = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    let shared = board.images.is_some().then(|| board.share(images, kept));
    say(b"devmgr: revocation trial, screen and address table feigned\n");
    let Some(handle) = shared.flatten() else {
        say(b"devmgr: FAILED revocation trial, memory refused by the kernel\n");
        return Err(STATUS_DEVICE);
    };
    let words = images.bytes / 8;
    let taken = screen.insert(Screen {
        slot,
        board,
        loan: Loan::new(decision, words),
        words,
        wiping: Wiping::default(),
    });
    taken.run(Event::Posed);
    Ok((handle, kept, images.bytes))
}

impl Screen {
    /// Le pilote de la place `slot` demande `want`.
    pub fn ask(&mut self, slot: usize, _: Option<&Functions>, decision: u64, want: Want) -> bool {
        slot == self.slot && self.run(Event::Ask { decision, want })
    }

    /// Le pilote de la place `slot` n'est plus là.
    pub fn gone(&mut self, slot: usize) {
        if slot == self.slot {
            self.run(Event::Gone);
        }
    }

    /// [`Self::pass`], chronométré : personne d'autre n'est servi pendant ce
    /// temps.
    fn run(&mut self, event: Event) -> bool {
        let steps = self.wiping.steps;
        let ((granted, over), spent) = timed(|| {
            let granted = self.pass(event);
            let over = self.loan.deadline().is_none() && self.board.images.is_some();
            if over {
                self.tell();
                self.board.release();
            }
            (granted, over)
        });
        if self.wiping.steps != steps {
            self.wiping.longest = self.wiping.longest.max(spent);
        }
        if over {
            Line::new()
                .text(b"devmgr: revocation trial: away ")
                .decimal(self.wiping.longest)
                .text(b" us at most")
                .say();
        }
        granted
    }

    fn pass(&mut self, mut event: Event) -> bool {
        let kind = self.loan.kind(event);
        loop {
            let step = self.loan.on(event, self.board.now());
            event = match step.order {
                Order::Done => break,
                Order::Check { .. } => Event::Checked(Err(Doubt::Refused)),
                Order::Show(_) => Event::Taken(Err(Doubt::Refused)),
                Order::Home { wait, .. } => {
                    if wait {
                        self.board.pause(RETRY_NS);
                    }
                    Event::Scanned(Ok(()))
                }
                Order::Revoke => {
                    let (done, spent) = timed(|| self.board.revoke());
                    say(if done {
                        b"devmgr: revocation trial: memory taken back in " as &[u8]
                    } else {
                        b"devmgr: revocation trial: FAILED, memory NOT taken back in "
                    });
                    Line::new().decimal(spent).text(b" us").say();
                    Event::Revoked(done)
                }
                Order::Erase { from, count } => {
                    if from == 0 {
                        self.wiping = Wiping::default();
                    }
                    Event::Erased(self.erase(from, count))
                }
                Order::Restore => Event::Restored(Ok(())),
            };
        }
        granted(kind, self.loan.state())
    }

    /// Efface et relit `count` mots à partir du mot `from`. Rend combien sont à
    /// zéro.
    fn erase(&mut self, from: u64, count: u64) -> u64 {
        let (board, wiping) = (&mut self.board, &mut self.wiping);
        let began = clock_now(0).unwrap_or(0);
        let (zeros, spent) = timed(|| wipe(board, from.saturating_mul(8), count));
        if from == 0 {
            wiping.during.0 = began;
        }
        wiping.during.1 = clock_now(0).unwrap_or(0);
        wiping.zeros = wiping.zeros.saturating_add(zeros);
        wiping.steps = wiping.steps.saturating_add(1);
        wiping.spent = wiping.spent.saturating_add(spent);
        let done = from.saturating_add(count);
        if done >= QUARTER / 8 && wiping.quarter.is_none() {
            wiping.quarter = Some((done, wiping.spent));
        }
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
            .say();
        Line::new()
            .text(b"devmgr: revocation trial: steps ")
            .decimal(wiping.steps)
            .text(b", from ")
            .decimal(wiping.during.0 / 1_000)
            .text(b" to ")
            .decimal(wiping.during.1 / 1_000)
            .text(b" us")
            .say();
        say(if self.loan.state() == State::Returned {
            b"devmgr: revocation trial: loan over, memory taken back and erased\n" as &[u8]
        } else {
            b"devmgr: revocation trial: FAILED, loan abandoned\n"
        });
    }
}

/// Ce que rend `work`, et sa durée en microsecondes.
fn timed<T>(work: impl FnOnce() -> T) -> (T, u64) {
    let start = clock_now(0).unwrap_or(0);
    let done = work();
    let end = clock_now(0).unwrap_or(0);
    (done, end.saturating_sub(start) / 1_000)
}

/// Finit le prêt à son heure. Rend celle où revenir au plus tard.
pub fn wake(screen: &mut Option<Screen>) -> Option<u64> {
    let screen = screen.as_mut()?;
    screen.loan.deadline()?;
    screen.run(Event::Tick);
    screen.loan.deadline()
}
