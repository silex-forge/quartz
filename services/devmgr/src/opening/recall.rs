//! Le fil qui reprend au pilote la mémoire prêtée, et l'attente bornée de sa fin.
//!
//! `memory_revoke` ne s'abandonne pas : le noyau défait les projections du pilote
//! par passes, jusqu'à la dernière, et leur nombre est à la main du pilote. Un fil
//! ne fait donc que cet appel ; celui de l'écran en attend la fin [`RECALL_NS`] au
//! plus ([`recall`]). Passé ce temps, l'essai est manqué, comme si le noyau avait
//! refusé, et l'essai suivant attend **la même** reprise.
//!
//! Tant qu'elle est en cours, sa poignée ne se rend pas.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use basalte_sys::{
    Error, INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec, clock_now, futex_wait, futex_wake,
    thread_create,
};
// La première, par une poignée trop faible, dans l'essai `igd-refus`.
#[cfg(feature = "essai-refus")]
use super::revocation::memory_revoke;
#[cfg(not(feature = "essai-refus"))]
use basalte_sys::memory_revoke;
use quartz_rt::device::PAGE;
use quartz_wire::delay::deadline;

/// Ce que l'écran attend une reprise, au plus, par essai : 2 s. À 129 projections,
/// sous KVM, la plus longue mesurée prend 0,36 s ; en émulation pure sur deux cœurs,
/// plus de 10 s ont été vues (CHANGELOG, 0.49.0), et un essai ne suffit pas.
const RECALL_NS: u64 = 2_000_000_000;

/// La pile du fil : il n'appelle que le noyau.
const STACK_VA: u64 = 355 << 30;
const STACK_PAGES: u64 = 4;

/// La poignée à reprendre, écrite avant [`ASKED`].
static HANDLE: AtomicU64 = AtomicU64::new(0);
/// Où en est la reprise : un des quatre états ci-dessous.
static STATE: AtomicU32 = AtomicU32::new(IDLE);
/// Rien à reprendre, ou résultat déjà lu. Seul le fil de l'écran en sort et y revient.
const IDLE: u32 = 0;
/// Demandée, pas finie. Seul le fil de reprise en sort.
const ASKED: u32 = 1;
/// Finie : plus aucune projection.
const DONE: u32 = 2;
/// Refusée par le noyau.
const REFUSED: u32 = 3;

/// Lance le fil, une fois par processus. Faux : le noyau refuse, et rien ne doit
/// être prêté.
pub fn start() -> bool {
    let Ok((region, handle)) = super::desk::memory(STACK_VA, STACK_PAGES) else {
        return false;
    };
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: quartz_devmgr_recall_entry as *const () as u64,
        stack: STACK_VA + STACK_PAGES * PAGE,
        ..ThreadSpec::default()
    };
    let started = thread_create(u64::from(INIT_SELF), &spec).is_ok();
    if !started {
        region.release(handle);
    }
    started
}

/// Reprend `handle` à qui l'a reçue. Vrai si plus personne d'autre ne l'atteint ;
/// faux si le noyau a refusé, ou n'a pas fini en [`RECALL_NS`], aussitôt sans `linger` :
/// à redemander. Une seule poignée par processus.
pub fn recall(handle: u64, linger: bool) -> bool {
    if STATE.load(Ordering::Acquire) == IDLE {
        HANDLE.store(handle, Ordering::Relaxed);
        STATE.store(ASKED, Ordering::Release);
        let _ = futex_wake(&STATE, 1);
    }
    // Sans horloge, rien ne se mesure : on regarde, sans attendre.
    let end = if linger {
        deadline(clock_now(0).ok(), RECALL_NS)
    } else {
        0
    };
    loop {
        match STATE.load(Ordering::Acquire) {
            ASKED => match futex_wait(&STATE, ASKED, end) {
                Ok(()) => {}
                // Finie entre la lecture et l'attente, ou plus de temps.
                Err(_) if STATE.load(Ordering::Acquire) != ASKED => {}
                Err(_) => return false,
            },
            ended => {
                STATE.store(IDLE, Ordering::Relaxed);
                return ended == DONE;
            }
        }
    }
}

// SAFETY: l'entrée ne revient pas ; sa pile est projetée par `start` pour la vie du
// processus.
basalte_sys::thread_entry!(quartz_devmgr_recall_entry => recall_main);

extern "C" fn recall_main(_: u64) -> ! {
    loop {
        let state = STATE.load(Ordering::Acquire);
        if state != ASKED {
            let _ = futex_wait(&STATE, state, u64::MAX);
            continue;
        }
        #[cfg(feature = "essai-enlisement")]
        super::revocation::bogged();
        // « Poignée morte » veut dire « déjà repris » : c'est celle de l'auteur, que
        // lui seul tient.
        let ended = match memory_revoke(HANDLE.load(Ordering::Relaxed)) {
            Ok(()) | Err(Error::InvalidHandle) => DONE,
            Err(_) => REFUSED,
        };
        STATE.store(ended, Ordering::Release);
        let _ = futex_wake(&STATE, 1);
    }
}
