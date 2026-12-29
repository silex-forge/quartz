//! Le fil de l'écran, et la porte où il répond.
//!
//! Prêter l'écran fait attendre : un rafraîchissement par demande, et la reprise
//! des images, dont le pilote choisit la durée dans son quota et qu'un autre fil
//! attend du noyau ([`super::recall`]). Un fil à part s'en
//! charge, à son propre point d'appel, pour qu'un pilote hostile n'occupe que lui :
//! les autres clients du gestionnaire n'attendent pas l'écran, mais seulement leur
//! part des processeurs.
//!
//! Il possède tout le prêt. Du fil principal, il ne reçoit que la carte, une fois,
//! puis le compte des réclamations ([`Desk::claimed`]). Seule la première est
//! servie, et sa poignée en porte le numéro : dès la suivante, l'écran est rendu et
//! plus rien n'est prêté jusqu'au redémarrage. Le fil principal n'attend jamais
//! celui-ci ; une faute ou une panique de l'un finit les deux.
//!
//! Le compte est relu avant de traiter une demande, puis avant d'y répondre
//! ([`withdrawn`]). Une demande envoyée après la réponse à la réclamation est donc
//! refusée ; une demande déjà engagée l'est aussi, sauf si sa dernière lecture précède
//! la réclamation : elle a alors réussi avant elle, même si sa réponse arrive après, et
//! ce qu'elle a prêté est repris au tour suivant.
//!
//! Il n'écrit au journal que des lignes entières ([`Say::alone`]) : l'autre fil peut
//! en avoir une en cours.

use core::sync::atomic::{AtomicU64, Ordering};

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, DUPLICATE_SET_TAG, Error, INFO_NOTIFICATION, INIT_SELF, Rights,
    SERVER_TAG, THREAD_SPEC_VERSION, ThreadSpec, endpoint_create, handle_close, handle_duplicate,
    memory_create, notification_bind, notification_create, notify, process_exit, receive,
    thread_create,
};
use quartz_pci::{Address, Ecam};
use quartz_rt::device::{Functions, PAGE, Region};
use quartz_rt::{Buffer, Line, Say, rights};
use quartz_wire::Call;
use quartz_wire::registry::{Asked, STATUS_DEVICE, STATUS_OK, asked, granted, status};

use super::Card;
#[cfg(feature = "essai-revocation")]
use super::revocation as lending;
#[cfg(not(feature = "essai-revocation"))]
use crate::opening as lending;

/// Où ce fil projette la page de configuration de la carte, sa page de messages
/// et sa pile.
const CONFIG_VA: u64 = 352 << 30;
const MESSAGES_VA: u64 = 353 << 30;
const STACK_VA: u64 = 354 << 30;
/// Treize fois la plus grande profondeur calculée sur le désassemblage de
/// `essai-reprise`, le prêt ouvert compris : 4 832 octets, dans `Tenure::begin`.
/// Rien n'est projeté juste au-dessous.
const STACK_PAGES: u64 = 16;

/// La réclamation servie.
const FIRST: u64 = 1;

/// Ce que le fil reçoit, écrit avant de le lancer : la racine des périphériques, le
/// point d'appel, la page de configuration de la carte, son adresse, la première
/// page et les pages de ses registres, les relances du gestionnaire.
static GIVEN: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
/// Les réclamations de la carte.
static CLAIMS: AtomicU64 = AtomicU64::new(0);

/// Le fil de l'écran, vu du fil principal.
pub struct Desk {
    slot: usize,
    endpoint: u64,
    bell: u64,
}

impl Desk {
    /// Lance le fil pour `card`, de la place `slot`. `None`, dit au journal : le
    /// noyau refuse, et ce qui avait été créé est rendu.
    pub fn start(
        root: u64,
        slot: usize,
        card: Card,
        functions: &Functions,
        restarts: u64,
    ) -> Option<Self> {
        let mut taken = Taken::default();
        let mut started = || -> Result<Self, Error> {
            let config = at(card.address)
                .and_then(|at| functions.config_base(at))
                .ok_or(Error::InvalidArgument)?;
            let endpoint = *taken.endpoint.insert(endpoint_create()?);
            let bell = *taken.bell.insert(notification_create()?);
            notification_bind(bell, endpoint)?;
            let (_, messages) = taken.messages.insert(memory(MESSAGES_VA, 1)?);
            taken.stack = Some(memory(STACK_VA, STACK_PAGES)?);
            #[cfg(feature = "essai-revocation")]
            taken.stack.iter().for_each(depth::fill);
            let (first, pages) = card.registers;
            let address = u64::from(card.address);
            let given = [root, endpoint, config, address, first, pages, restarts];
            for (kept, value) in GIVEN.iter().zip(given) {
                kept.store(value, Ordering::Relaxed);
            }
            CLAIMS.store(FIRST, Ordering::Release);
            let spec = ThreadSpec {
                version: THREAD_SPEC_VERSION,
                entry: quartz_devmgr_screen_entry as *const () as u64,
                stack: STACK_VA + STACK_PAGES * PAGE,
                handles: *messages,
                ..ThreadSpec::default()
            };
            thread_create(u64::from(INIT_SELF), &spec)?;
            Ok(Self {
                slot,
                endpoint,
                bell,
            })
        };
        let started = started().ok();
        if started.is_none() {
            taken.release();
            tell(b"devmgr: FAILED screen thread refused by the kernel, nothing lent");
        }
        started
    }

    /// La place `slot` est réclamée de nouveau. N'attend pas que l'écran soit rendu.
    pub fn claimed(&self, slot: usize) {
        if slot == self.slot {
            CLAIMS.fetch_add(1, Ordering::Release);
            let _ = notify(self.bell, 1);
        }
    }

    /// Une poignée de la porte, pour qui tient la place `slot`.
    pub fn door(&self, slot: usize) -> Option<u64> {
        let kept = rights(Rights::SEND.union(Rights::TRANSFER));
        let tag = SERVER_TAG | CLAIMS.load(Ordering::Relaxed);
        (slot == self.slot)
            .then(|| handle_duplicate(self.endpoint, kept, tag, DUPLICATE_SET_TAG).ok())?
    }
}

/// Ce que [`Desk::start`] a obtenu du noyau, à rendre s'il refuse la suite.
#[derive(Default)]
struct Taken {
    endpoint: Option<u64>,
    bell: Option<u64>,
    messages: Option<(Region, u64)>,
    stack: Option<(Region, u64)>,
}

impl Taken {
    fn release(self) {
        for (region, handle) in [self.messages, self.stack].into_iter().flatten() {
            region.release(handle);
        }
        for handle in [self.bell, self.endpoint].into_iter().flatten() {
            let _ = handle_close(handle);
        }
    }
}

/// La plus grande profondeur atteinte par la pile du fil, pour les essais : elle est
/// remplie d'un motif avant le lancement, et ce qui n'est plus le motif a servi.
#[cfg(feature = "essai-revocation")]
pub mod depth {
    use super::{ACCESS_READ, AtomicU64, Ordering, Region, STACK_PAGES};

    const PATTERN: u64 = 0x7069_6C65_2076_6965;
    /// Une seconde projection de la pile, en lecture.
    const VIEW_VA: u64 = 356 << 30;
    static HANDLE: AtomicU64 = AtomicU64::new(0);

    pub fn fill((region, handle): &(Region, u64)) {
        for at in (0..region.bytes()).step_by(8) {
            region.write64(at, PATTERN);
        }
        HANDLE.store(*handle, Ordering::Release);
    }

    /// Octets qui ont servi, du sommet au mot changé le plus profond ; `None` : le
    /// noyau refuse la projection.
    pub fn used() -> Option<u64> {
        let handle = HANDLE.load(Ordering::Acquire);
        let view = Region::map(handle, VIEW_VA, STACK_PAGES, ACCESS_READ).ok()?;
        let bytes = view.bytes();
        let untouched = (0..bytes)
            .step_by(8)
            .take_while(|at| view.read64(*at) == PATTERN)
            .count();
        let _ = view.unmap();
        let untouched = u64::try_from(untouched).ok()?.checked_mul(8)?;
        bytes.checked_sub(untouched)
    }
}

/// De la mémoire neuve, projetée à `va`, et sa poignée.
pub fn memory(va: u64, pages: u64) -> Result<(Region, u64), Error> {
    let handle = memory_create(pages)?;
    match Region::map(handle, va, pages, ACCESS_READ | ACCESS_WRITE) {
        Ok(region) => Ok((region, handle)),
        Err(error) => {
            let _ = handle_close(handle);
            Err(error)
        }
    }
}

/// La carte est-elle réclamée de nouveau ?
pub fn claimed_again() -> bool {
    CLAIMS.load(Ordering::Acquire) != FIRST
}

/// Reprend tout si la carte est réclamée de nouveau. Vrai si rien n'est à prêter.
fn withdrawn(found: &mut Option<lending::Found>, screen: &mut Option<lending::Screen>) -> bool {
    if claimed_again() && found.take().is_some() {
        screen.iter_mut().for_each(lending::Screen::gone);
    }
    found.is_none()
}

fn at(address: u16) -> Option<Address> {
    let [bus, low] = address.to_be_bytes();
    Address::new(bus, low >> 3, low & 7)
}

fn tell(text: &'static [u8]) {
    Line::new().text(text).alone();
}

fn fail(why: &'static [u8]) -> ! {
    Line::new().text(b"devmgr: FAILED ").text(why).alone();
    process_exit(crate::EXIT_KERNEL)
}

// SAFETY: l'entrée ne revient pas ; sa pile est projetée par `Desk::start` pour la
// vie du processus.
basalte_sys::thread_entry!(quartz_devmgr_screen_entry => screen_main);

extern "C" fn screen_main(_: u64) -> ! {
    // SAFETY: `Desk::start` a projeté cette page pour la vie du processus et l'a
    // donnée à ce seul fil, qui ne construit que ce `Buffer`.
    let mut buffer = unsafe { Buffer::on_page(MESSAGES_VA) };
    let [root, endpoint, config, address, first, pages, restarts] =
        GIVEN.each_ref().map(|kept| kept.load(Ordering::Relaxed));
    let card = Card {
        address: u16::try_from(address).unwrap_or(u16::MAX),
        registers: (first, pages),
    };
    let [bus, _] = card.address.to_be_bytes();
    // Le seul bus de la carte.
    let Some(ecam) = config
        .checked_sub(address << 12)
        .and_then(|base| Ecam::new(base, 0, bus, bus).ok())
    else {
        fail(b"screen thread, no configuration page")
    };
    let mut functions = Functions::new(root, ecam, CONFIG_VA);
    let mut found = if super::recall::start() {
        lending::find(root, &card, &mut functions, restarts)
    } else {
        tell(b"devmgr: FAILED recall thread refused by the kernel, nothing lent");
        None
    };
    functions.release();
    let mut screen = None;
    loop {
        // Aucune poignée n'est acceptée ici.
        buffer.accept(0);
        // Un écran pris se rend à son heure, que son pilote vive ou non. Pour le
        // noyau, `u64::MAX` veut dire « jamais ».
        let deadline = lending::wake(&mut screen).map_or(u64::MAX, |at| at.min(u64::MAX - 1));
        let message = match receive(endpoint, deadline) {
            Ok(message) => Some(message),
            Err(Error::TimedOut | Error::WouldBlock) => None,
            Err(_) => fail(b"screen thread, receive"),
        };
        withdrawn(&mut found, &mut screen);
        let Some(message) = message.filter(|message| message.info & INFO_NOTIFICATION == 0) else {
            continue;
        };
        let call = Call::from_info(message.label, message.info, message.words);
        let words = match asked(&call, SERVER_TAG | FIRST, card.address) {
            Err(refused) => refused,
            Ok(Asked::Borrow { decision }) => {
                let lent = found.ok_or(STATUS_DEVICE).and_then(|it| {
                    lending::lend(root, &card, it, decision, &functions, &mut screen)
                });
                match lent {
                    Ok((handle, ..)) if withdrawn(&mut found, &mut screen) => {
                        let _ = handle_close(handle);
                        status(STATUS_DEVICE)
                    }
                    // La table est déjà posée : si personne ne s'en servira, rendue
                    // sans attendre l'échéance.
                    Ok((handle, kept, bytes)) => {
                        if !crate::give(&mut buffer, handle, kept, granted(bytes)) {
                            screen.iter_mut().for_each(lending::Screen::gone);
                        }
                        continue;
                    }
                    Err(refused) => status(refused),
                }
            }
            Ok(Asked::Loan { decision, want }) => {
                let granted = found.is_some()
                    && screen
                        .as_mut()
                        .is_some_and(|screen| screen.ask(&functions, decision, want))
                    && !withdrawn(&mut found, &mut screen);
                status(if granted { STATUS_OK } else { STATUS_DEVICE })
            }
        };
        let _ = crate::answer(0, words);
    }
}
