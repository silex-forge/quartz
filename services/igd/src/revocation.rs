//! Le pilote du scénario `igd-revocation`, hostile : il emprunte la mémoire de la
//! carte VGA de QEMU et la projette autant de fois qu'il peut, pour que la reprise
//! dure ; il demande sans pause à garder et à montrer ses images ; puis un de ses
//! fils y écrit sans cesse, et il ne parle plus au gestionnaire, qui la reprend à
//! l'échéance du prêt. La faute de page arrête ce fil ; l'autre demande alors à
//! garder l'écran. Le fil de l'écran ne répond pas entre la fin du prêt et la
//! reprise : refusé, le pilote sait qu'elle est faite. Il le dit, touche encore à la
//! mémoire, par une autre projection, et doit en mourir.
//!
//! Des variantes, chacune sa construction. `essai-reclamation` réclame la carte de
//! nouveau pendant le prêt, une demande engagée à l'ancienne porte ([`reclaim`]) ;
//! `essai-emprunt`, l'emprunt lui-même étant engagé.
//! `essai-relance` fait mourir le gestionnaire, la mémoire encore pleine ([`kill`]).
//! `essai-insistance` réclame la carte sans cesse et n'emprunte rien ([`insist`]) ;
//! `essai-projections` projette la mémoire bien plus de fois : la reprise dure plus que
//! le gestionnaire ne l'attend, et le refus ne dit alors plus qu'elle est faite ;
//! `essai-refus` redemande un premier emprunt refusé ; `essai-tache` ne change que le
//! nombre des projections, deux en tout, comme `essai-refus` : la reprise est courte ;
//! `essai-enlisement` attend, comme `essai-projections`, une reprise faite après un refus.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use basalte_sys::{
    ACCESS_READ, ACCESS_REVOCABLE, ACCESS_WRITE, INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec, call,
    clock_now, memory_create, message_info, notification_create, process_exit, thread_create,
    thread_exit, thread_set_fault_handler, wait,
};
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{Buffer, Line, Say, ScreenLink, pause, say};
use quartz_wire::registry::{
    self, Claim, DISPLAY_RUNS, LABEL, OP_BORROW, OP_SHOW, STATUS_BUSY, STATUS_DENIED,
    STATUS_DEVICE, Want, What,
};

/// Marque lue dans l'image de démarrage : cette construction n'est pas
/// livrable.
#[used]
static TEST_BUILD: [u8; 40] = *b"QUARTZ-TEST-BUILD: igd essai-revocation\n";

#[cfg(feature = "essai-reclamation")]
#[used]
static TEST_RECLAIM: [u8; 41] = *b"QUARTZ-TEST-BUILD: igd essai-reclamation\n";
#[cfg(feature = "essai-emprunt")]
#[used]
static TEST_BORROW: [u8; 37] = *b"QUARTZ-TEST-BUILD: igd essai-emprunt\n";
#[cfg(feature = "essai-relance")]
#[used]
static TEST_KILL: [u8; 37] = *b"QUARTZ-TEST-BUILD: igd essai-relance\n";
#[cfg(feature = "essai-insistance")]
#[used]
static TEST_INSIST: [u8; 40] = *b"QUARTZ-TEST-BUILD: igd essai-insistance\n";
#[cfg(feature = "essai-refus")]
#[used]
static TEST_REFUSED: [u8; 35] = *b"QUARTZ-TEST-BUILD: igd essai-refus\n";
#[cfg(feature = "essai-enlisement")]
#[used]
static TEST_BOGGED: [u8; 40] = *b"QUARTZ-TEST-BUILD: igd essai-enlisement\n";
#[cfg(feature = "essai-tache")]
#[used]
static TEST_STAIN: [u8; 35] = *b"QUARTZ-TEST-BUILD: igd essai-tache\n";
#[cfg(feature = "essai-projections")]
#[used]
static TEST_MAPPINGS: [u8; 41] = *b"QUARTZ-TEST-BUILD: igd essai-projections\n";

const IMAGES_VA: u64 = 377 << 30;
const STACK_VA: u64 = 379 << 30;
const FAULT_VA: u64 = STACK_VA + 8 * PAGE;
const MESSAGES_VA: u64 = STACK_VA + 16 * PAGE;
/// Pages de chaque pile du fil qui écrit.
const PAGES: u64 = 4;
/// Le vecteur de la faute de page.
const PAGE_FAULT: u64 = 14;
/// Projections de plus, chacune à sa place ; son quota les paie. Une seule, celle que le
/// pilote touche après la reprise, où le scénario compte des essais : elle ne doit pas
/// en prendre.
const MORE: u64 = if cfg!(feature = "essai-projections") {
    1_600
} else if cfg!(any(feature = "essai-refus", feature = "essai-tache")) {
    1
} else {
    128
};
const MORE_VA: u64 = 380 << 30;
/// De l'une à la suivante : plus que les 63 Mio prêtés.
const STRIDE: u64 = 64 << 20;
/// Combien de temps il harcèle le gestionnaire.
const HARASSED_NS: u64 = 3_000_000_000;
/// Combien de temps il réclame la carte sans cesse : la fin de la fenêtre du compte
/// ouverte par sa réclamation de démarrage, une entière, et deux secondes d'une autre.
const INSISTED_NS: u64 = 2 * registry::CLAIMS_NS + 2_000_000_000;
/// Sans reprise d'ici là, il n'y en aura pas.
const PATIENCE_NS: u64 = 60_000_000_000;

/// Octets prêtés, que le fil remplit.
static BYTES: AtomicU64 = AtomicU64::new(0);
/// La porte et les mots de la demande engagée ; puis ce qui lui est répondu.
static DOOR: AtomicU64 = AtomicU64::new(0);
static ASKED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static ANSWER: AtomicU64 = AtomicU64::new(WAITING);
/// Pas encore de réponse ; [`BROKEN`] : le noyau a refusé l'appel.
const WAITING: u64 = u64::MAX;
const BROKEN: u64 = u64::MAX - 1;
/// Le témoin du gestionnaire : une demande est admise, et retenue ; la décision d'un
/// emprunt à retenir (`devmgr`, `opening/revocation.rs`).
const WITNESS: u64 = 0x656e_6761_6765_6421;
const HELD: u64 = 2;
const WITNESS_VA: u64 = 378 << 30;
/// La décision qui fait mourir le gestionnaire de cet essai
/// (`devmgr`, `opening/revocation.rs`).
const KILL: u64 = u64::MAX;
/// Une faute de page dans la mémoire prêtée a arrêté le fil.
static STOPPED: AtomicBool = AtomicBool::new(false);

// SAFETY: les trois entrées ne reviennent pas ; chacune a sa pile, projetée par
// `start` pour la vie du processus.
basalte_sys::thread_entry!(quartz_igd_writer_entry => writer_main);
basalte_sys::thread_entry!(quartz_igd_stopped_entry => stopped_main);
basalte_sys::thread_entry!(quartz_igd_asker_entry => asker_main);

/// Une seule demande, à la porte de la première réclamation.
extern "C" fn asker_main(_: u64) -> ! {
    let words = ASKED.each_ref().map(|word| word.load(Ordering::Relaxed));
    let info = message_info(0, 0, LABEL, false);
    // Un emprunt accordé vient avec une poignée : non acceptée, le noyau refuserait
    // la réponse, et le gestionnaire répondrait qu'il refuse.
    // SAFETY: `start` a projeté cette page pour la vie du processus et l'a donnée à
    // ce seul fil, qui ne construit que ce `Buffer`.
    unsafe { Buffer::on_page(MESSAGES_VA) }.accept(1);
    let answer = match call(DOOR.load(Ordering::Relaxed), info, words) {
        Ok(reply) => reply.words[0],
        Err(_) => BROKEN,
    };
    ANSWER.store(answer, Ordering::Release);
    thread_exit()
}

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

/// Lance un fil à `entry` ; rend la notification de sa fin.
fn start(entry: unsafe extern "C" fn()) -> Result<u64, basalte_sys::Error> {
    let access = ACCESS_READ | ACCESS_WRITE;
    Region::map(memory_create(PAGES)?, STACK_VA, PAGES, access)?;
    Region::map(memory_create(PAGES)?, FAULT_VA, PAGES, access)?;
    let messages = memory_create(1)?;
    Region::map(messages, MESSAGES_VA, 1, access)?;
    let ended = notification_create()?;
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: entry as *const () as u64,
        stack: STACK_VA + PAGES * PAGE,
        // Sans page de messages, le noyau refuse un appel.
        handles: ended << 32 | messages,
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

/// Où est la projection de plus de ce rang.
fn more(rank: u64) -> u64 {
    MORE_VA.saturating_add(rank.saturating_mul(STRIDE))
}

fn now() -> u64 {
    clock_now(0).unwrap_or_else(|_| fail(b"clock"))
}

/// Projette encore et encore la mémoire prêtée, `handle`, en gardant le prêt.
fn pile_up(link: &mut ScreenLink<'_>, claim: &Claim, handle: u64, bytes: u64, access: u64) {
    for rank in 0..MORE {
        if Region::map(handle, more(rank), bytes / PAGE, access).is_err() {
            fail(b"projection refused")
        }
        if rank % 16 == 0 && registry::ask(link, claim, 1, Want::Renew).is_err() {
            fail(b"not renewed")
        }
    }
}

/// Une demande après l'autre, sans pause, toutes accordées.
fn harass(link: &mut ScreenLink<'_>, claim: &Claim) {
    let start = now();
    let (mut asked, mut end) = (0u64, start);
    while end.saturating_sub(start) < HARASSED_NS {
        for want in [Want::Renew, Want::Show(0), Want::Show(1)] {
            if registry::ask(link, claim, 1, want).is_err() {
                fail(b"request refused")
            }
            asked = asked.saturating_add(1);
        }
        end = now();
    }
    Line::new()
        .text(b"igd: revocation trial: ")
        .decimal(asked)
        .text(b" requests without a pause from ")
        .decimal(start / 1_000)
        .text(b" to ")
        .decimal(end / 1_000)
        .text(b" us")
        .say();
}

/// Le gestionnaire dit-il une demande admise et retenue ?
fn engaged(page: &Region) -> bool {
    let since = page.read64(0);
    since != 0 && page.read64(8) == since ^ WITNESS
}

/// Réclame la carte de nouveau pendant qu'une demande à l'ancienne porte, `asked`, est
/// engagée ; celle-ci, puis toute demande à l'une ou l'autre porte, doit être refusée.
fn reclaim(link: &mut ScreenLink<'_>, manager: u64, claim: &Claim, asked: [u64; 3]) {
    let old = link.endpoint;
    let [op, decision, rank] = asked;
    DOOR.store(old, Ordering::Relaxed);
    let words = [op, u64::from(claim.address), decision, rank];
    for (kept, word) in ASKED.iter().zip(words) {
        kept.store(word, Ordering::Relaxed);
    }
    // Les registres se prennent au registre des cartes, pas à la porte.
    link.endpoint = manager;
    let last = u8::try_from(DISPLAY_RUNS.len().saturating_sub(1)).unwrap_or(u8::MAX);
    let page = registry::take_display(link, claim, last)
        .ok()
        .and_then(|handle| Region::map(handle, WITNESS_VA, 1, ACCESS_READ).ok());
    let Some(page) = page.filter(|page| !engaged(page)) else {
        fail(b"no witness page, or already written")
    };
    let Ok(ended) = start(quartz_igd_asker_entry) else {
        fail(b"no asking thread")
    };
    let limit = now().saturating_add(PATIENCE_NS);
    while !engaged(&page) {
        if now() > limit || ANSWER.load(Ordering::Acquire) != WAITING {
            fail(b"request never held by the device manager")
        }
        let _ = pause(1_000_000);
    }
    let began = now();
    let claimed = registry::claim(link, 0x03_00_00, 0, 0);
    let ended_at = now();
    if !matches!(claimed, Ok(Some(_))) {
        fail(b"card not given again")
    }
    let Ok(new) = registry::take(link, claim, What::Screen) else {
        fail(b"no door for the second claim")
    };
    if wait(ended, now().saturating_add(PATIENCE_NS)).is_err() {
        fail(b"request never answered")
    }
    if ANSWER.load(Ordering::Acquire) != STATUS_DEVICE {
        fail(b"held request granted after the second claim")
    }
    // L'ancienne porte ne prête plus rien ; la neuve n'est pas servie.
    for (door, refusal) in [(old, STATUS_DEVICE), (new, STATUS_DENIED)] {
        link.endpoint = door;
        let refused = registry::Error::Refused(refusal);
        for want in [Want::Renew, Want::Show(0), Want::Return] {
            if registry::ask(link, claim, 1, want).err() != Some(refused) {
                fail(b"a door still serves")
            }
        }
        if registry::borrow(link, claim, 1).err() != Some(refused) {
            fail(b"a door still lends")
        }
    }
    Line::new()
        .text(b"igd: revocation trial: card claimed again from ")
        .decimal(began / 1_000)
        .text(b" to ")
        .decimal(ended_at / 1_000)
        .text(b" us, held request and both doors refused")
        .say();
}

/// L'heure d'avant la réclamation du démarrage, qui ouvre la première fenêtre.
#[cfg(feature = "essai-insistance")]
static CLAIMING: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "essai-insistance")]
pub fn claiming() {
    CLAIMING.store(now(), Ordering::Relaxed);
}

/// Dit entre quelles heures la réclamation du démarrage a été servie.
#[cfg(feature = "essai-insistance")]
pub fn claimed() {
    Line::new()
        .text(b"igd: revocation trial: first claimed from ")
        .decimal(CLAIMING.load(Ordering::Relaxed) / 1_000)
        .text(b" to ")
        .decimal(now() / 1_000)
        .text(b" us")
        .say();
}

/// Une fenêtre du compte, pleine : combien de réclamations y ont été servies, l'heure du
/// dernier refus d'avant et celle du premier d'après.
fn window(claims: u64, before: u64, full: u64) {
    Line::new()
        .text(b"igd: revocation trial: window of ")
        .decimal(claims)
        .text(b" claims, open after ")
        .decimal(before / 1_000)
        .text(b" us, full at ")
        .decimal(full / 1_000)
        .text(b" us")
        .say();
}

/// Réclame la carte sans cesse, puis vérifie qu'il la tient toujours.
fn insist(link: &mut ScreenLink<'_>, manager: u64, claim: &Claim) -> ! {
    link.endpoint = manager;
    let start = now();
    let (mut served, mut refused, mut end) = (0u64, 0u64, start);
    // Servies depuis le dernier refus, dont l'heure encadre celle où une fenêtre s'ouvre.
    let mut row = 0u64;
    let mut opened = start;
    while end.saturating_sub(start) < INSISTED_NS {
        match registry::claim(link, 0x03_00_00, 0, 0) {
            Ok(Some(_)) => {
                served = served.saturating_add(1);
                row = row.saturating_add(1);
            }
            Err(registry::Error::Refused(STATUS_BUSY)) => {
                refused = refused.saturating_add(1);
                if row != 0 {
                    window(row, opened, now());
                }
                (row, opened) = (0, now());
            }
            _ => fail(b"claim neither served nor refused as too many"),
        }
        end = now();
    }
    if registry::take_display(link, claim, 0).is_err() {
        fail(b"card no longer held after a claim refused")
    }
    Line::new()
        .text(b"igd: revocation trial: card claimed without a pause from ")
        .decimal(start / 1_000)
        .text(b" to ")
        .decimal(end / 1_000)
        .text(b" us, ")
        .decimal(served)
        .text(b" served, ")
        .decimal(refused)
        .text(b" refused, still held")
        .say();
    process_exit(0)
}

/// Redemande la mémoire tant que `going`, toutes les `pace` ns : toujours refusée, sans
/// poignée. S'arrête, vrai, au premier refus pendant l'effacement ([`STATUS_BUSY`]).
fn beg(link: &mut ScreenLink<'_>, claim: &Claim, going: impl Fn() -> bool, pace: u64) -> bool {
    while going() {
        match registry::borrow(link, claim, 1) {
            Err(registry::Error::Refused(STATUS_DEVICE)) => {}
            Err(registry::Error::Refused(STATUS_BUSY)) => return true,
            _ => fail(b"memory lent twice, or no answer"),
        }
        let _ = pause(pace);
    }
    false
}

/// Fait mourir le gestionnaire pendant le prêt, la mémoire pleine.
fn kill(link: &mut ScreenLink<'_>, claim: &Claim) -> ! {
    say(b"igd: revocation trial: memory filled, killing the device manager\n");
    match registry::ask(link, claim, KILL, Want::Return) {
        Err(registry::Error::Link(_)) => process_exit(super::EXIT_KERNEL),
        _ => fail(b"device manager still alive"),
    }
}

/// Écrit jusqu'à en mourir.
pub fn run(link: &mut ScreenLink<'_>, manager: u64, claim: &Claim) -> ! {
    if cfg!(feature = "essai-insistance") {
        insist(link, manager, claim)
    }
    if cfg!(feature = "essai-emprunt") {
        reclaim(link, manager, claim, [OP_BORROW, HELD, 0]);
        // Rien à toucher : la poignée n'est jamais arrivée.
        process_exit(0)
    }
    let access = ACCESS_READ | ACCESS_WRITE | ACCESS_REVOCABLE;
    if cfg!(feature = "essai-refus") {
        match registry::borrow(link, claim, 1) {
            Err(registry::Error::Refused(STATUS_DEVICE)) => {
                say(b"igd: revocation trial: first loan refused, asking again\n");
            }
            // Relancé : plus rien ne se prête, ce qui se dit plus bas.
            Err(registry::Error::Refused(_)) => {}
            _ => fail(b"first loan not refused"),
        }
    }
    let lent = match registry::borrow(link, claim, 1) {
        Ok(lent) => lent,
        // Une autre carte, trop peu de mémoire, un pilote ou un gestionnaire relancé.
        Err(registry::Error::Refused(status)) => {
            Line::new()
                .text(b"igd: revocation trial: nothing lent, refused with status ")
                .decimal(status)
                .say();
            process_exit(super::EXIT_KERNEL)
        }
        Err(_) => fail(b"no believable answer to the loan request"),
    };
    let handle = lent.handle;
    let Ok(images) = Region::map(handle, IMAGES_VA, lent.bytes / PAGE, access) else {
        fail(b"memory lent, but not mapped")
    };
    for at in (0..images.bytes()).step_by(8) {
        // Jamais zéro.
        images.write64(at, 1 << 32 | 1);
    }
    BYTES.store(images.bytes(), Ordering::Relaxed);
    if cfg!(feature = "essai-relance") {
        kill(link, claim)
    }
    pile_up(link, claim, handle, images.bytes(), access);
    if cfg!(feature = "essai-reclamation") {
        say(b"igd: revocation trial: memory filled, claiming the card again\n");
        reclaim(link, manager, claim, [OP_SHOW, 1, 1]);
        store(more(MORE - 1), 1);
        fail(b"memory still writable")
    }
    harass(link, claim);
    let Ok(ended) = start(quartz_igd_writer_entry) else {
        fail(b"no writing thread")
    };
    say(b"igd: revocation trial: memory filled, writing on without a word\n");
    let end = now().saturating_add(PATIENCE_NS);
    // La même porte, la même décision : la mémoire est déjà prêtée, puis due.
    let writing = || !STOPPED.load(Ordering::Acquire) && now() < end;
    let bogged = cfg!(feature = "essai-enlisement");
    let erasing = bogged && beg(link, claim, writing, 100_000_000);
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
    if bogged && !erasing {
        // Jusqu'à l'effacement, qui attend ce refus.
        beg(link, claim, || now() < end, 1_000_000);
    }
    // Par une autre projection que le fil arrêté : elles sont toutes défaites. Si la
    // reprise dure plus que le gestionnaire ne l'attend, elles le seront.
    let late = cfg!(any(
        feature = "essai-projections",
        feature = "essai-refus",
        feature = "essai-enlisement"
    ));
    while late && now() < end {
        store(more(MORE - 1), 1);
    }
    store(more(MORE - 1), 1);
    fail(b"memory still writable")
}
