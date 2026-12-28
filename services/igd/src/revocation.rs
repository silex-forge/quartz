//! Le pilote du scénario `igd-revocation` : il emprunte la mémoire de la carte
//! VGA de QEMU, un de ses fils y écrit sans cesse, et il ne parle plus au
//! gestionnaire, qui la reprend à l'échéance du prêt. La faute de page arrête ce
//! fil ; l'autre demande alors à garder l'écran. Le gestionnaire ne sert personne
//! entre la fin du prêt et la reprise : refusé, le pilote sait qu'elle est faite. Il
//! le dit, touche encore à la mémoire, et doit en mourir.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_sys::{
    ACCESS_READ, ACCESS_REVOCABLE, ACCESS_WRITE, INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec,
    clock_now, memory_create, notification_create, process_exit, thread_create, thread_exit,
    thread_set_fault_handler, wait,
};
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{ScreenLink, say};
use quartz_wire::registry::{self, Claim, STATUS_DEVICE, Want};

/// Marque lue dans l'image de démarrage : cette construction n'est pas
/// livrable.
#[used]
static TEST_BUILD: [u8; 40] = *b"QUARTZ-TEST-BUILD: igd essai-revocation\n";

const IMAGES_VA: u64 = 377 << 30;
const STACK_VA: u64 = 379 << 30;
const FAULT_VA: u64 = STACK_VA + 8 * PAGE;
/// Pages de chaque pile du fil qui écrit.
const PAGES: u64 = 4;
/// Le vecteur de la faute de page.
const PAGE_FAULT: u64 = 14;
/// Sans reprise d'ici là, il n'y en aura pas.
const PATIENCE_NS: u64 = 60_000_000_000;

/// Octets prêtés, que le fil remplit.
static BYTES: AtomicU64 = AtomicU64::new(0);
/// Une faute de page dans la mémoire prêtée a arrêté le fil.
static STOPPED: AtomicBool = AtomicBool::new(false);

// SAFETY: les deux entrées ne reviennent pas ; chacune a sa pile, projetée par
// `start` pour la vie du processus.
basalte_sys::thread_entry!(quartz_igd_writer_entry => writer_main);
basalte_sys::thread_entry!(quartz_igd_stopped_entry => stopped_main);

extern "C" fn writer_main(_: u64) -> ! {
    let entry = quartz_igd_stopped_entry as *const () as u64;
    if thread_set_fault_handler(entry, FAULT_VA + PAGES * PAGE).is_ok() {
        let bytes = BYTES.load(Ordering::Relaxed);
        for turn in 2u64.. {
            for at in (0..bytes).step_by(8) {
                store(IMAGES_VA.saturating_add(at), turn << 32 | 1);
            }
        }
    }
    thread_exit()
}

/// Écrit un mot à `address`, peut-être d'une projection reprise. En assembleur :
/// pour Rust, écrire par un pointeur dans une page absente est un comportement
/// indéfini.
fn store(address: u64, value: u64) {
    // SAFETY: l'instruction ne touche ni à la pile ni aux drapeaux ; l'adresse est
    // dans la mémoire que `run` a projetée, où le compilateur ne range rien.
    // Absente, la page donne une faute, que reçoit le relais du fil ou qui tue le
    // processus.
    unsafe {
        core::arch::asm!("mov qword ptr [{0}], {1}", in(reg) address, in(reg) value,
            options(nostack, preserves_flags));
    }
}

extern "C" fn stopped_main(address: u64, _: u64, vector: u64) -> ! {
    let within = address.checked_sub(IMAGES_VA);
    if vector == PAGE_FAULT && within.is_some_and(|at| at < BYTES.load(Ordering::Relaxed)) {
        STOPPED.store(true, Ordering::Release);
    }
    thread_exit()
}

/// Lance le fil qui écrit ; rend la notification de sa fin.
fn start() -> Result<u64, basalte_sys::Error> {
    let access = ACCESS_READ | ACCESS_WRITE;
    Region::map(memory_create(PAGES)?, STACK_VA, PAGES, access)?;
    Region::map(memory_create(PAGES)?, FAULT_VA, PAGES, access)?;
    let ended = notification_create()?;
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: quartz_igd_writer_entry as *const () as u64,
        stack: STACK_VA + PAGES * PAGE,
        handles: ended << 32,
        end_bits: 1,
        ..ThreadSpec::default()
    };
    thread_create(u64::from(INIT_SELF), &spec)?;
    Ok(ended)
}

fn fail(why: &'static [u8]) -> ! {
    say(b"igd: FAILED revocation trial, ");
    say(why);
    say(b"\n");
    process_exit(super::EXIT_KERNEL)
}

/// Écrit jusqu'à en mourir.
pub fn run(link: &mut ScreenLink<'_>, claim: &Claim) -> ! {
    let access = ACCESS_READ | ACCESS_WRITE | ACCESS_REVOCABLE;
    let Some(images) = registry::borrow(link, claim, 1)
        .ok()
        .and_then(|lent| Region::map(lent.handle, IMAGES_VA, lent.bytes / PAGE, access).ok())
    else {
        // Refusé : une autre carte, trop peu de mémoire, ou un pilote relancé.
        say(b"igd: revocation trial: nothing lent\n");
        process_exit(super::EXIT_KERNEL)
    };
    for at in (0..images.bytes()).step_by(8) {
        // Jamais zéro.
        images.write64(at, 1 << 32 | 1);
    }
    BYTES.store(images.bytes(), Ordering::Relaxed);
    let Ok(ended) = start() else {
        fail(b"no writing thread")
    };
    say(b"igd: revocation trial: memory filled, writing on without a word\n");
    let end = clock_now(0).map_or(0, |now| now.saturating_add(PATIENCE_NS));
    if wait(ended, end).is_err() {
        fail(b"memory never taken back")
    }
    if !STOPPED.load(Ordering::Acquire) {
        fail(b"writing stopped without a page fault there")
    }
    match registry::ask(link, claim, 1, Want::Renew) {
        Err(registry::Error::Refused(STATUS_DEVICE)) => {}
        _ => fail(b"page fault before the end of the loan"),
    }
    say(b"igd: revocation trial: page fault there, loan over, touching it again\n");
    store(IMAGES_VA, 1);
    fail(b"memory still writable")
}
