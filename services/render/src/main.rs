//! Programme d'essai : le moteur de rendu que le manifeste nomme au
//! pilote virtio-gpu, client du protocole de l'accélération
//! (`quartz_wire::accel`).
//!
//! ```text
//! caps = [receive, endpoint:gpu, endpoint:shown]
//! ```
//!
//! Une seconde instance, qui ne tient que `receive`, est le destinataire
//! ([`shown`]) : le moteur lui confie un blob partageable, comme Opale au
//! bureau.
//!
//! Il tient la place qu'Opale tiendra, sans parler Venus. Il vérifie :
//!
//! - que l'écran lui est refusé (ni offre, ni image de balayage) ;
//! - qu'une session s'ouvre (contexte créé chez l'hôte, capset reçu) ;
//! - que chaque poignée de blob a **exactement** la taille du blob et les
//!   droits lire, écrire, projeter : pas un octet de la fenêtre au-delà,
//!   ni de quoi la dupliquer plus large ou la transmettre ;
//! - que deux blobs sont à part, s'écrivent et se relisent ;
//! - qu'une soumission est relayée à la carte (des octets qui ne sont pas
//!   du Venus : l'hôte les juge, pas le pilote) ;
//! - que la projection d'un blob exige d'accepter sa reprise, et que celle
//!   gardée d'un blob détruit est une faute de page, alors que sa plage sert
//!   déjà au blob suivant ;
//! - qu'un blob partageable, confié à un autre processus sans le droit de le
//!   transmettre, y arrive sans ce droit, et que **sa** projection à lui est
//!   une faute de page sitôt le blob détruit, avant que la plage resserve ;
//! - qu'un nouveau « bonjour » rouvre la session.
//!
//! Puis il dort, vivant : son témoin de vie tient la session ouverte.
//! Avec `essai-mort` il meurt en tenant deux blobs ; avec `essai-lent` il
//! soumet les commandes que le pilote d'essai retient ; avec `essai-reprise`
//! il garde ses projections partout où une plage change de main, puis meurt
//! d'y toucher ; avec `essai-temoin`, son témoin de vie disparaît sans lui.
#![no_std]
#![no_main]

/// Marque lue dans l'image de démarrage : ce programme d'essai n'est pas
/// livrable.
#[used]
static TEST_BUILD: [u8; 26] = *b"QUARTZ-TEST-BUILD: render\n";

use basalte_sys::{
    ACCESS_READ, ACCESS_REVOCABLE, ACCESS_WRITE, Error, ObjectType, Rights, clock_now,
    handle_close, handle_duplicate, handle_info, memory_create, memory_derive, memory_revoke,
    message_info, process_exit, receive, reply, thread_yield,
};
use quartz_rt::device::Region;
use quartz_rt::{Buffer, Line, Say, rights, say};
use quartz_wire::Words;
#[cfg(feature = "essai-reprise")]
use quartz_wire::accel::OP_BYE;
use quartz_wire::accel::{
    FLAG_MAPPABLE, FLAG_SHAREABLE, LABEL, OP_BLOB_CREATE, OP_BLOB_DESTROY, OP_HELLO, OP_RESULT,
    OP_SUBMIT, STATUS_BAD_REQUEST, STATUS_BUSY, STATUS_DEVICE, STATUS_NONE, STATUS_OK,
    STATUS_PENDING,
};
use quartz_wire::gpu;

/// Poignées du manifeste, dans l'ordre de `caps` (à partir de 2).
const ENDPOINT: u64 = 2;
const GPU: u64 = 3;
const SHOWN: u64 = 4;

/// Au destinataire : ce blob d'une page, joint ; le projeter et y écrire.
const GIVE: u64 = 1;
/// Au destinataire : ce que valent la projection et la poignée gardées.
const LOOK: u64 = 2;
/// Ce que le destinataire écrit dans le blob.
const MARK: u32 = 0x5A5A_0014;

/// Où les blobs sont projetés : un gigaoctet chacun.
const BLOB_VA: u64 = 356 << 30;
const SPAN: u64 = 1 << 30;
/// Pages du premier blob : la taille de l'anneau d'un moteur de rendu.
const RING_PAGES: u64 = 32;
const PAGE: u64 = 4096;
/// Attente d'une issue, au plus : dix secondes.
const RESULT_NS: u64 = 10_000_000_000;

/// Retire une projection ; un refus du noyau est un échec du service.
fn unmapped(region: Region) {
    if region.unmap().is_err() {
        fail(b"mapping not removed");
    }
}

fn fail(why: &'static [u8]) -> ! {
    // D'un seul coup : ce service n'a pas de journal à lui, et la ligne d'un
    // autre se glissait entre deux morceaux.
    Line::new().text(b"render: FAILED ").text(why).say();
    process_exit(1)
}

/// Ce que le pilote répond : les mots, la longueur des octets joints, la
/// poignée reçue s'il y en a une.
struct Answer {
    words: Words,
    joined: u64,
    handle: Option<u64>,
}

/// Un appel au pilote, sous l'étiquette `label`, avec des octets et une
/// poignée joints s'il y en a.
fn call(buffer: &mut Buffer, label: u32, words: Words, bytes: &[u8], given: Option<u64>) -> Answer {
    buffer.accept(1);
    if !bytes.is_empty() {
        buffer.set_data(bytes);
    }
    if let Some(given) = given {
        buffer.attach(
            given,
            Rights::READ.union(Rights::MAP).union(Rights::TRANSFER),
        );
    }
    let info = message_info(bytes.len() as u64, u64::from(given.is_some()), label, false);
    let answer = buffer.call(GPU, info, words, None);
    buffer.accept(0);
    let Ok(answer) = answer else {
        fail(b"call to the driver")
    };
    Answer {
        words: answer.words,
        joined: answer.info & 0x1FF,
        handle: (answer.info >> 9 & 7 == 1).then(|| buffer.received()),
    }
}

/// Une demande de l'accélération et son issue : le pilote répond « en
/// cours », l'issue est redemandée jusqu'à ce qu'elle vienne.
fn request(buffer: &mut Buffer, words: Words, bytes: &[u8], given: Option<u64>) -> Answer {
    let mut answer = call(buffer, LABEL, words, bytes, given);
    let end = clock_now(0).map_or(0, |now| now.saturating_add(RESULT_NS));
    while answer.words == [STATUS_PENDING, 0, 0, 0] {
        if clock_now(0).map_or(true, |now| now > end) {
            fail(b"no outcome in ten seconds");
        }
        thread_yield();
        answer = call(buffer, LABEL, [OP_RESULT, 0, 0, 0], &[], None);
    }
    answer
}

/// « Bonjour », avec un double du témoin de vie ; redit tant que le
/// pilote dit « plus tard » ou que `retry` reconnaît sa réponse.
fn hello(buffer: &mut Buffer, lifeline: u64, retry: impl Fn(u64) -> bool) -> Answer {
    let end = clock_now(0).map_or(0, |now| now.saturating_add(RESULT_NS));
    loop {
        let wanted = Rights::READ.union(Rights::MAP).union(Rights::TRANSFER);
        let Ok(double) = handle_duplicate(lifeline, rights(wanted), 0, 0) else {
            fail(b"lifeline not duplicated")
        };
        let answer = request(buffer, [OP_HELLO, 0, 0, 0], &[], Some(double));
        let [state, ..] = answer.words;
        if state != STATUS_BUSY && !retry(state) {
            return answer;
        }
        if clock_now(0).map_or(true, |now| now > end) {
            fail(b"hello never accepted");
        }
        thread_yield();
    }
}

/// Lit une adresse sur un fil à part, dont la faute de page se rattrape :
/// c'est ainsi qu'une projection reprise se constate sans en mourir.
#[allow(unsafe_code)]
mod probe {
    use super::unmapped;
    use basalte_sys::{
        ACCESS_READ, ACCESS_WRITE, INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec, handle_close,
        memory_create, notification_create, thread_create, thread_entry, thread_exit,
        thread_set_fault_handler, wait,
    };
    use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    use quartz_rt::device::{PAGE, Region};

    /// La pile du fil, une garde, puis celle de sa faute.
    const STACK_VA: u64 = 380 << 30;
    const FAULT_VA: u64 = STACK_VA + 8 * PAGE;
    const PAGES: u64 = 4;
    /// Le vecteur d'une faute de page.
    const PAGE_FAULT: u64 = 14;

    static VALUE: AtomicU32 = AtomicU32::new(0);
    static FATE: AtomicU32 = AtomicU32::new(0);
    static ADDRESS: AtomicU64 = AtomicU64::new(0);
    const READ: u32 = 1;
    const FAULTED: u32 = 2;

    // SAFETY: les tremplins de Basalte ; aucune des deux fonctions ne rend la
    // main, et les symboles ne sont que donnés au noyau.
    thread_entry!(quartz_render_probe_entry => probe_main);
    thread_entry!(quartz_render_fault_entry => fault_main);

    /// Lit le mot à `address`, peut-être d'une projection reprise : le relais
    /// de faute du fil, ou la mort du processus, prend alors la suite.
    ///
    /// En assembleur : pour Rust, lire par un pointeur une page absente est
    /// un comportement indéfini, relais ou non.
    pub fn load(address: u64) -> u32 {
        let value;
        // SAFETY: l'instruction ne touche ni à la pile ni aux drapeaux, et ne
        // fait que lire ; l'adresse est celle d'une projection de ce
        // processus, où le compilateur ne range rien. Absente, la page donne
        // une faute, que le noyau remet au relais ou dont il tue le processus.
        unsafe {
            core::arch::asm!("mov {0:e}, dword ptr [{1}]", out(reg) value, in(reg) address,
                options(nostack, preserves_flags, readonly));
        }
        value
    }

    /// Écrit le mot à `address`, comme [`load`] le lit.
    #[cfg(feature = "essai-reprise")]
    fn store(address: u64, value: u32) {
        // SAFETY: comme `load` ; ce qui est écrit est à un blob confié, que
        // seuls des accès volatils ou en assembleur regardent.
        unsafe {
            core::arch::asm!("mov dword ptr [{0}], {1:e}", in(reg) address, in(reg) value,
                options(nostack, preserves_flags));
        }
    }

    extern "C" fn probe_main(address: u64) -> ! {
        let entry = quartz_render_fault_entry as *const () as u64;
        if thread_set_fault_handler(entry, FAULT_VA + PAGES * PAGE).is_ok() {
            VALUE.store(load(address), Ordering::Relaxed);
            FATE.store(READ, Ordering::Release);
        }
        thread_exit()
    }

    extern "C" fn fault_main(address: u64, _: u64, vector: u64) -> ! {
        if vector == PAGE_FAULT && address == ADDRESS.load(Ordering::Relaxed) {
            FATE.store(FAULTED, Ordering::Release);
        }
        thread_exit()
    }

    /// Le mot à `address` ; `Ok(None)` : une faute de page, à cette adresse.
    /// `Err` : l'essai n'a pas eu lieu.
    pub fn read(address: u64) -> Result<Option<u32>, ()> {
        let run = || -> Result<(), basalte_sys::Error> {
            let access = ACCESS_READ | ACCESS_WRITE;
            let stack = memory_create(PAGES)?;
            let fault = memory_create(PAGES)?;
            let stacks = [
                Region::map(stack, STACK_VA, PAGES, access)?,
                Region::map(fault, FAULT_VA, PAGES, access)?,
            ];
            ADDRESS.store(address, Ordering::Relaxed);
            FATE.store(0, Ordering::Release);
            let ended = notification_create()?;
            let thread = thread_create(
                u64::from(INIT_SELF),
                &ThreadSpec {
                    version: THREAD_SPEC_VERSION,
                    entry: quartz_render_probe_entry as *const () as u64,
                    stack: STACK_VA + PAGES * PAGE,
                    arg: address,
                    handles: ended << 32,
                    end_bits: 1,
                    ..ThreadSpec::default()
                },
            )?;
            // Fini, ses piles ne servent plus.
            wait(ended, u64::MAX)?;
            for region in stacks {
                unmapped(region);
            }
            for handle in [thread, ended, stack, fault] {
                let _ = handle_close(handle);
            }
            Ok(())
        };
        run().map_err(|_| ())?;
        match FATE.load(Ordering::Acquire) {
            READ => Ok(Some(VALUE.load(Ordering::Relaxed))),
            FAULTED => Ok(None),
            _ => Err(()),
        }
    }

    /// Un fil qui écrit sans relâche à une adresse, jusqu'à la faute de page
    /// qui l'arrête.
    #[cfg(feature = "essai-reprise")]
    pub mod writer {
        use super::{
            ACCESS_READ, ACCESS_WRITE, AtomicU32, AtomicU64, INIT_SELF, Ordering, PAGE, PAGE_FAULT,
            PAGES, Region, THREAD_SPEC_VERSION, ThreadSpec, handle_close, memory_create,
            notification_create, store, thread_create, thread_entry, thread_exit,
            thread_set_fault_handler, unmapped, wait,
        };

        const STACK_VA: u64 = 381 << 30;
        const FAULT_VA: u64 = STACK_VA + 8 * PAGE;

        static AT: AtomicU64 = AtomicU64::new(0);
        static WRITTEN: AtomicU64 = AtomicU64::new(0);
        static STOPPED: AtomicU32 = AtomicU32::new(0);

        // SAFETY: comme ceux de la sonde.
        thread_entry!(quartz_render_writer_entry => writer_main);
        thread_entry!(quartz_render_stopped_entry => stopped_main);

        extern "C" fn writer_main(value: u64) -> ! {
            let entry = quartz_render_stopped_entry as *const () as u64;
            if thread_set_fault_handler(entry, FAULT_VA + PAGES * PAGE).is_ok() {
                let (at, value) = (
                    AT.load(Ordering::Relaxed),
                    u32::try_from(value).unwrap_or(0),
                );
                loop {
                    store(at, value);
                    WRITTEN.fetch_add(1, Ordering::Relaxed);
                }
            }
            thread_exit()
        }

        extern "C" fn stopped_main(address: u64, _: u64, vector: u64) -> ! {
            if vector == PAGE_FAULT && address == AT.load(Ordering::Relaxed) {
                STOPPED.store(1, Ordering::Release);
            }
            thread_exit()
        }

        /// Le fil lancé, et ce qu'il faut rendre après lui.
        pub struct Writer {
            ended: u64,
            handles: [u64; 3],
            stacks: [Region; 2],
        }

        /// Écrit `value` à `address`, encore et encore, sur un fil à part.
        pub fn start(address: u64, value: u32) -> Result<Writer, basalte_sys::Error> {
            let access = ACCESS_READ | ACCESS_WRITE;
            let (stack, fault) = (memory_create(PAGES)?, memory_create(PAGES)?);
            let stacks = [
                Region::map(stack, STACK_VA, PAGES, access)?,
                Region::map(fault, FAULT_VA, PAGES, access)?,
            ];
            AT.store(address, Ordering::Relaxed);
            WRITTEN.store(0, Ordering::Relaxed);
            STOPPED.store(0, Ordering::Relaxed);
            let ended = notification_create()?;
            let thread = thread_create(
                u64::from(INIT_SELF),
                &ThreadSpec {
                    version: THREAD_SPEC_VERSION,
                    entry: quartz_render_writer_entry as *const () as u64,
                    stack: STACK_VA + PAGES * PAGE,
                    arg: u64::from(value),
                    handles: ended << 32,
                    end_bits: 1,
                    ..ThreadSpec::default()
                },
            )?;
            Ok(Writer {
                ended,
                handles: [thread, stack, fault],
                stacks,
            })
        }

        /// Écritures faites.
        pub fn written() -> u64 {
            WRITTEN.load(Ordering::Relaxed)
        }

        impl Writer {
            /// Attend sa fin, une seconde au plus ; vrai si une faute de page à
            /// son adresse l'a arrêté.
            pub fn stopped(self) -> bool {
                let end =
                    basalte_sys::clock_now(0).map_or(0, |now| now.saturating_add(1_000_000_000));
                if wait(self.ended, end).is_err() {
                    return false;
                }
                for region in self.stacks {
                    unmapped(region);
                }
                for handle in self.handles.into_iter().chain([self.ended]) {
                    let _ = handle_close(handle);
                }
                STOPPED.load(Ordering::Acquire) == 1
            }
        }
    }
}

/// Une projection gardée d'un blob rendu : y toucher doit être une faute de
/// page. Lue, elle donne peut-être sur le blob d'un autre.
fn taken_back(address: u64) {
    match probe::read(address) {
        Ok(None) => {}
        Ok(Some(_)) => fail(b"a mapping kept past its blob is still readable"),
        Err(()) => fail(b"probe thread"),
    }
}

/// Un blob confié : sa ressource, le mode de cache que l'hôte dit, sa
/// poignée et sa projection.
struct Blob {
    resource: u64,
    cache: u64,
    handle: u64,
    region: Region,
    /// Où il est projeté.
    va: u64,
}

/// Demande un blob de `pages` pages : sa ressource, son mode de cache, sa
/// poignée.
fn ask_blob(buffer: &mut Buffer, pages: u64) -> (u64, u64, u64) {
    ask_blob_with(buffer, pages, FLAG_MAPPABLE)
}

/// Le même, avec ces drapeaux.
fn ask_blob_with(buffer: &mut Buffer, pages: u64, flags: u64) -> (u64, u64, u64) {
    let wanted = pages.saturating_mul(PAGE);
    let answer = request(buffer, [OP_BLOB_CREATE, wanted, 0, flags], &[], None);
    let ([STATUS_OK, resource, bytes, cache], Some(handle)) = (answer.words, answer.handle) else {
        fail(b"blob create")
    };
    if bytes != wanted {
        fail(b"blob size");
    }
    (resource, cache, handle)
}

/// Un blob demandé partageable : un droit de plus, celui d'être confié, et
/// ni celui de le reprendre ni celui d'en faire un double. Confié pour de bon
/// au destinataire, réduit, puis détruit : le destinataire l'a perdu avant que
/// la plage resserve.
fn shareable(buffer: &mut Buffer) {
    let (resource, _, handle) = ask_blob_with(buffer, 1, FLAG_MAPPABLE | FLAG_SHAREABLE);
    let exact = Rights::READ
        .union(Rights::WRITE)
        .union(Rights::MAP)
        .union(Rights::TRANSFER);
    if handle_info(handle, 0).map(|info| info.word >> 8 & 0x7FF) != Ok(rights(exact)) {
        fail(b"shareable blob with other rights than read, write, map, transfer");
    }
    say(b"render: shareable blob, the right to hand it over and no other\n");
    let access = ACCESS_READ | ACCESS_WRITE | ACCESS_REVOCABLE;
    let Ok(region) = Region::map(handle, place(4), 1, access) else {
        fail(b"shareable blob mapping")
    };
    region.write32(0, 0);
    if tell(buffer, GIVE, Some(handle)) != [STATUS_OK, 0, 0, 0] || region.read32(0) != MARK {
        fail(b"blob not received");
    }
    if tell(buffer, LOOK, None) != [STATUS_OK, 1, u64::from(MARK), 0] {
        fail(b"blob lost by its receiver before its end");
    }
    unmapped(region);
    if destroy(buffer, resource) != [STATUS_OK, 0, 0, 0] {
        fail(b"shareable blob destroy");
    }
    let _ = handle_close(handle);
    // Avant que la plage resserve, puis une fois qu'elle sert à un autre.
    if tell(buffer, LOOK, None) != [STATUS_OK, 0, 0, 0] {
        fail(b"a receiver still holds a destroyed blob");
    }
    let next = create(buffer, 1, 4);
    next.region.write32(0, 0x0D0D_0005);
    if tell(buffer, LOOK, None) != [STATUS_OK, 0, 0, 0] || next.region.read32(0) != 0x0D0D_0005 {
        fail(b"a receiver sees the next blob");
    }
    unmapped(next.region);
    if destroy(buffer, next.resource) != [STATUS_OK, 0, 0, 0] {
        fail(b"next blob destroy");
    }
    let _ = handle_close(next.handle);
    say(b"render: blob taken back from its receiver before its range serves again\n");
}

/// Un appel au destinataire ; un blob joint lui arrive sans le droit de le
/// transmettre, comme Opale le confie au bureau.
fn tell(buffer: &mut Buffer, what: u64, given: Option<u64>) -> Words {
    // Une poignée serait prise : si aucune ne vient, le noyau l'a refusée.
    buffer.accept(1);
    if let Some(given) = given {
        buffer.attach(given, Rights::READ.union(Rights::WRITE).union(Rights::MAP));
    }
    let info = message_info(0, u64::from(given.is_some()), LABEL, false);
    match buffer.call(SHOWN, info, [what, 0, 0, 0], Some(RESULT_NS)) {
        Ok(answer) if answer.info >> 9 & 7 == 0 => answer.words,
        Ok(_) => fail(b"receiver handed a blob over"),
        Err(_) => fail(b"call to the receiver"),
    }
}

/// Le destinataire d'un blob, à la place du bureau.
fn shown(buffer: &mut Buffer) -> ! {
    let mut held = 0;
    loop {
        buffer.accept(1);
        let Ok(message) = receive(ENDPOINT, u64::MAX) else {
            fail(b"receiver: receive")
        };
        let given = (message.info >> 9 & 7 == 1).then(|| buffer.received());
        let words = match (message.words, given) {
            ([GIVE, 0, 0, 0], Some(handle)) => {
                keep(buffer, handle);
                held = handle;
                [STATUS_OK, 0, 0, 0]
            }
            ([LOOK, 0, 0, 0], None) => match (probe::read(place(0)), handle_info(held, 0)) {
                (Ok(Some(value)), Ok(_)) => [STATUS_OK, 1, u64::from(value), 0],
                (Ok(None), Err(_)) => [STATUS_OK, 0, 0, 0],
                _ => [STATUS_DEVICE, 0, 0, 0],
            },
            _ => [STATUS_BAD_REQUEST, 0, 0, 0],
        };
        let _ = reply(message_info(0, 0, LABEL, false), words);
    }
}

/// Juge le blob reçu, le projette et y écrit ; la projection est gardée.
fn keep(buffer: &mut Buffer, handle: u64) {
    let exact = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    let info = handle_info(handle, 0);
    if info.map(|info| (info.word >> 8 & 0x7FF, info.bytes)) != Ok((rights(exact), PAGE)) {
        fail(b"receiver: other rights than read, write, map, or another size");
    }
    if memory_revoke(handle).is_ok() || handle_duplicate(handle, rights(exact), 0, 0).is_ok() {
        fail(b"receiver: blob taken back or duplicated");
    }
    // Le transmettre plus loin, dans la réponse que l'appelant est prêt à
    // recevoir avec une poignée : refusé, et l'appel attend toujours la sienne.
    buffer.attach(handle, exact);
    let sent = reply(message_info(0, 1, LABEL, false), [STATUS_OK, 0, 0, 0]);
    if sent != Err(Error::AccessDenied) {
        fail(b"receiver: blob handed over");
    }
    let access = ACCESS_READ | ACCESS_WRITE;
    if Region::map(handle, place(0), 1, access).is_ok() {
        fail(b"receiver: blob mapped without accepting to lose it");
    }
    match Region::map(handle, place(0), 1, access | ACCESS_REVOCABLE) {
        Ok(region) => region.write32(0, MARK),
        Err(_) => fail(b"receiver: blob mapping"),
    }
}

/// Où le blob de rang `rank` est projeté.
const fn place(rank: u64) -> u64 {
    BLOB_VA.saturating_add(rank.saturating_mul(SPAN))
}

/// Crée un blob de `pages` pages et le projette au rang `rank` ; sa
/// poignée est jugée : la taille exacte, les droits exacts.
fn create(buffer: &mut Buffer, pages: u64, rank: u64) -> Blob {
    let wanted = pages.saturating_mul(PAGE);
    let (resource, cache, handle) = ask_blob(buffer, pages);
    let Ok(info) = handle_info(handle, 0) else {
        fail(b"blob handle unreadable")
    };
    let exact = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    if info.word & 0xFF != ObjectType::Memory as u64 || info.bytes != wanted {
        fail(b"blob handle wider than the blob");
    }
    // Les onze droits de Basalte : ni celui de reprendre, ni un autre.
    if info.word >> 8 & 0x7FF != rights(exact) {
        fail(b"blob handle with other rights than read, write, map");
    }
    // Ni un double, ni un morceau plus grand, ni une page de plus.
    if let Ok(double) = handle_duplicate(handle, rights(exact), 0, 0) {
        let _ = handle_close(double);
        fail(b"blob handle duplicated");
    }
    if memory_derive(handle, 0, pages.saturating_add(1), rights(exact), 0).is_ok() {
        fail(b"blob handle derived past the blob");
    }
    let va = place(rank);
    if Region::map(handle, va, pages, ACCESS_READ | ACCESS_WRITE).is_ok() {
        fail(b"blob mapped without accepting to lose it");
    }
    let access = ACCESS_READ | ACCESS_WRITE | ACCESS_REVOCABLE;
    if Region::map(
        handle,
        va.saturating_add(SPAN / 2),
        pages.saturating_add(1),
        access,
    )
    .is_ok()
    {
        fail(b"blob mapped past its end");
    }
    let Ok(region) = Region::map(handle, va, pages, access) else {
        fail(b"blob mapping")
    };
    Blob {
        resource,
        cache,
        handle,
        region,
        va,
    }
}

fn destroy(buffer: &mut Buffer, resource: u64) -> Words {
    request(buffer, [OP_BLOB_DESTROY, resource, 0, 0], &[], None).words
}

/// Soumet une commande de Venus que l'hôte accepte toujours, sans réponse ni
/// effet : `vkEnumerateInstanceVersion` (son numéro, ses drapeaux, un pointeur
/// présent sur 64 bits). `mark` va dans les drapeaux, dont l'hôte ne regarde
/// que le bit 0 : elle doit être paire.
///
/// Jamais des octets invalides : le processus de rendu de l'hôte
/// (virglrenderer) en meurt, et la barrière qui les suit reste parfois sans
/// réponse.
fn submit(buffer: &mut Buffer, mark: u32) -> u64 {
    /// `VK_COMMAND_TYPE_vkEnumerateInstanceVersion_EXT`.
    const VERSION: u32 = 137;
    let mut bytes = [0_u8; 16];
    for (place, word) in bytes.chunks_exact_mut(4).zip([VERSION, mark, 1, 0]) {
        place.copy_from_slice(&word.to_le_bytes());
    }
    let [state, ..] = request(buffer, [OP_SUBMIT, 0, 0, 0], &bytes, None).words;
    state
}

/// L'écran n'est pas au moteur de rendu : ni l'offre, ni l'image.
fn screen_denied(buffer: &mut Buffer) {
    let denied = gpu::status(gpu::STATUS_DENIED);
    for op in [
        gpu::OP_HELLO,
        gpu::OP_ACQUIRE,
        gpu::OP_PRESENT,
        gpu::OP_CURSOR_IMAGE,
        gpu::OP_CURSOR_HIDE,
    ] {
        let answer = call(buffer, gpu::LABEL, [op, 0, 0, 0], &[], None);
        if answer.words != denied || answer.handle.is_some() {
            fail(b"the screen is open to the renderer");
        }
    }
    say(b"render: screen denied to the renderer\n");
}

/// La session entière ; rend le capset et la fenêtre que le pilote dit.
fn session(buffer: &mut Buffer, lifeline: u64) -> Option<(u64, u64)> {
    let answer = hello(buffer, lifeline, |_| false);
    if answer.words == [STATUS_NONE, 0, 0, 0] {
        say(b"render: no acceleration\n");
        return None;
    }
    let [STATUS_OK, capset, window, 0] = answer.words else {
        fail(b"hello")
    };
    if capset == 0 || capset != answer.joined {
        fail(b"capset");
    }
    let [w0, w1, w2, w3, ..] = buffer.data();
    Line::new()
        .text(b"render: hello, capset of ")
        .decimal(capset)
        .text(b" bytes, first word ")
        .decimal(u64::from(u32::from_le_bytes([w0, w1, w2, w3])))
        .text(b", window of ")
        .decimal(window / PAGE)
        .text(b" pages")
        .say();
    // Des demandes qui ne sont pas du protocole : refusées, rien ne casse.
    for words in [
        [OP_BLOB_CREATE, PAGE + 1, 0, FLAG_MAPPABLE],
        [OP_BLOB_CREATE, 0, 0, FLAG_MAPPABLE],
        [OP_BLOB_CREATE, PAGE, 0, 0],
        [
            OP_BLOB_CREATE,
            window.saturating_add(PAGE),
            0,
            FLAG_MAPPABLE,
        ],
        [OP_SUBMIT, 0, 0, 0],
        [99, 0, 0, 0],
    ] {
        let answer = call(buffer, LABEL, words, &[], None);
        if answer.words != [STATUS_BAD_REQUEST, 0, 0, 0] || answer.handle.is_some() {
            fail(b"hostile request not refused");
        }
    }
    let ring = create(buffer, RING_PAGES, 0);
    let other = create(buffer, 1, 1);
    say(b"render: blob handles of the exact size, rights read, write, map\n");
    // Le premier et le dernier mot du premier blob, le premier du second.
    let last = RING_PAGES * PAGE - 4;
    ring.region.write32(0, 0x0A11_CE01);
    ring.region.write32(last, 0x0A11_CE02);
    other.region.write32(0, 0x0B0B_0003);
    if ring.region.read32(0) != 0x0A11_CE01
        || ring.region.read32(last) != 0x0A11_CE02
        || other.region.read32(0) != 0x0B0B_0003
    {
        fail(b"blob contents");
    }
    Line::new()
        .text(b"render: blobs ")
        .decimal(ring.resource)
        .text(b" and ")
        .decimal(other.resource)
        .text(b" mapped apart, cache mode ")
        .decimal(ring.cache)
        .text(b", written and read back")
        .say();
    if cfg!(feature = "essai-mort") {
        say(b"render: dying with two blobs held\n");
        process_exit(9);
    }
    if destroy(buffer, ring.resource) != [STATUS_OK, 0, 0, 0]
        || destroy(buffer, other.resource) != [STATUS_OK, 0, 0, 0]
    {
        fail(b"blob destroy");
    }
    if destroy(buffer, ring.resource) != [STATUS_NONE, 0, 0, 0] {
        fail(b"blob destroyed twice");
    }
    // La projection du premier blob est gardée exprès : le noyau l'a reprise,
    // et sa plage sert au blob créé ensuite.
    let next = create(buffer, 1, 2);
    next.region.write32(0, 0x0C0C_0004);
    taken_back(ring.va);
    taken_back(ring.va.saturating_add(last));
    taken_back(other.va);
    if next.region.read32(0) != 0x0C0C_0004 {
        fail(b"blob contents after a kept mapping was touched");
    }
    if next.resource == ring.resource || next.resource == other.resource {
        fail(b"resource number used twice");
    }
    say(b"render: blobs destroyed, a kept mapping is a page fault\n");
    shareable(buffer);
    // Une soumission, en dernier : relayée telle quelle, jouée par l'hôte.
    if submit(buffer, 0) != STATUS_OK {
        fail(b"submission");
    }
    say(b"render: submission relayed, taken by the card\n");
    unmapped(ring.region);
    unmapped(other.region);
    unmapped(next.region);
    for handle in [ring.handle, other.handle, next.handle] {
        let _ = handle_close(handle);
    }
    // Un nouveau bonjour : ce que la session tenait (le dernier blob) est
    // rendu à la carte, la session repart.
    let again = hello(buffer, lifeline, |_| false);
    if again.words != [STATUS_OK, capset, window, 0] {
        fail(b"hello again");
    }
    say(b"render: session reopened\n");
    Some((capset, window))
}

/// Partout où une plage change de main, l'ancienne projection gardée est une
/// faute de page, et la plage ressert.
#[cfg(feature = "essai-reprise")]
fn recalled(buffer: &mut Buffer, lifeline: u64, opened: (u64, u64)) -> ! {
    /// Un quart de la fenêtre par blob : cinq de suite n'y tiennent que si
    /// leurs plages resservent.
    const TURNS: u64 = 12;
    /// Projections d'un même blob : presque les 4 096 que le noyau permet à un
    /// processus, donc des centaines de passes.
    const MANY: u64 = 4000;
    witness_refused(buffer);
    let (capset, window) = opened;
    let access = ACCESS_READ | ACCESS_WRITE | ACCESS_REVOCABLE;
    let pages = window / 4 / PAGE;
    let mut kept = None;
    for turn in 0..TURNS {
        let (resource, _, handle) = ask_blob(buffer, pages);
        let va = place(turn.saturating_add(8));
        let Ok(region) = Region::map(handle, va, 1, access) else {
            fail(b"blob mapping")
        };
        let secret = 0x5EC0_0000 | u32::try_from(turn).unwrap_or(0);
        region.write32(0, secret);
        if let Some(kept) = kept.replace(va) {
            taken_back(kept);
        }
        if region.read32(0) != secret {
            fail(b"blob contents after a kept mapping was touched");
        }
        if destroy(buffer, resource) != [STATUS_OK, 0, 0, 0] {
            fail(b"blob destroy");
        }
        if handle_info(handle, 0).is_ok() {
            fail(b"handle of a destroyed blob still alive");
        }
    }
    if let Some(kept) = kept {
        taken_back(kept);
    }
    Line::new()
        .text(b"render: ")
        .decimal(TURNS)
        .text(b" blobs of a quarter window in turn, each kept mapping a page fault")
        .say();
    // Projeté des centaines de fois : la reprise prend plusieurs passes, et
    // n'en oublie aucune.
    let (resource, _, handle) = ask_blob(buffer, 1);
    let many = place(30);
    for rank in 0..MANY {
        let va = many.saturating_add(rank.saturating_mul(PAGE));
        if Region::map(handle, va, 1, access).is_err() {
            fail(b"blob mapped many times");
        }
    }
    let asked = clock_now(0);
    if destroy(buffer, resource) != [STATUS_OK, 0, 0, 0] {
        fail(b"destroy of a blob mapped many times");
    }
    // De la demande à l'issue lue : la reprise, et ce que la carte rend.
    let (Ok(asked), Ok(done)) = (asked, clock_now(0)) else {
        fail(b"clock")
    };
    Line::new()
        .text(b"render: blob mapped ")
        .decimal(MANY)
        .text(b" times taken back in ")
        .decimal(done.saturating_sub(asked) / 1000)
        .text(b" us, card included")
        .say();
    for rank in 0..MANY {
        taken_back(many.saturating_add(rank.saturating_mul(PAGE)));
    }
    Line::new()
        .text(b"render: blob mapped ")
        .decimal(MANY)
        .text(b" times, every mapping a page fault")
        .say();
    raced(buffer, pages);
    // La session fermée, puis une autre : de même.
    let (_, _, handle) = ask_blob(buffer, pages);
    let before = place(31);
    let Ok(_) = Region::map(handle, before, 1, access) else {
        fail(b"blob mapping")
    };
    if hello(buffer, lifeline, |_| false).words != [STATUS_OK, capset, window, 0] {
        fail(b"hello again");
    }
    let (_, _, handle) = ask_blob(buffer, pages);
    let Ok(after) = Region::map(handle, place(32), 1, access) else {
        fail(b"blob mapping")
    };
    after.write32(0, 0x5EC0_0100);
    taken_back(before);
    if after.read32(0) != 0x5EC0_0100 {
        fail(b"blob contents after a kept mapping was touched");
    }
    say(b"render: session closed and reopened, the kept mapping is a page fault\n");
    sessions(buffer, lifeline, opened);
    let (_, _, handle) = ask_blob(buffer, 1);
    // Sans relais : le processus en meurt, le pilote non.
    say(b"render: touching a kept mapping without a net\n");
    if Region::map(handle, place(33), 1, access).is_err() {
        fail(b"blob mapping");
    }
    if request(buffer, [OP_BYE, 0, 0, 0], &[], None).words != [STATUS_OK, 0, 0, 0] {
        fail(b"farewell");
    }
    let _ = probe::load(place(33));
    fail(b"alive after touching a mapping taken back")
}

/// Un fil écrit sans relâche dans un blob que le pilote reprend, pour ranger
/// le suivant à la même place. Il doit s'arrêter d'une faute de page, et rien
/// de lui ne doit atteindre le suivant.
///
/// Son compteur, lu juste avant la demande puis une fois le fil arrêté, dit
/// s'il a encore écrit entre les deux. Qu'une écriture tombe à l'instant même
/// de la reprise ne se voit pas d'ici.
#[cfg(feature = "essai-reprise")]
fn raced(buffer: &mut Buffer, pages: u64) {
    const TURNS: u64 = 20;
    const STRAY: u32 = 0x0BAD_0BAD;
    let access = ACCESS_READ | ACCESS_WRITE | ACCESS_REVOCABLE;
    let mut racing = 0_u64;
    for turn in 0..TURNS {
        let slot = (turn % 2).saturating_mul(2).saturating_add(42);
        let (resource, _, handle) = ask_blob(buffer, pages);
        let Ok(before) = Region::map(handle, place(slot), 1, access) else {
            fail(b"blob mapping")
        };
        let Ok(writer) = probe::writer::start(place(slot), STRAY) else {
            fail(b"writer thread")
        };
        let end = clock_now(0).map_or(0, |now| now.saturating_add(RESULT_NS));
        while probe::writer::written() < 1000 {
            if clock_now(0).map_or(true, |now| now > end) {
                fail(b"writer thread never wrote");
            }
            thread_yield();
        }
        let asked = probe::writer::written();
        if destroy(buffer, resource) != [STATUS_OK, 0, 0, 0] {
            fail(b"destroy of a blob being written");
        }
        let (resource, _, handle) = ask_blob(buffer, pages);
        let Ok(after) = Region::map(handle, place(slot.saturating_add(1)), 1, access) else {
            fail(b"blob mapping")
        };
        let secret = 0x5EC1_0000 | u32::try_from(turn).unwrap_or(0);
        after.write32(0, secret);
        if !writer.stopped() {
            fail(b"a thread still writes in a blob taken back");
        }
        if probe::writer::written() > asked {
            racing = racing.saturating_add(1);
        }
        for _ in 0..1000 {
            if after.read32(0) != secret {
                fail(b"blob written through a mapping taken back");
            }
        }
        if destroy(buffer, resource) != [STATUS_OK, 0, 0, 0] {
            fail(b"blob destroy");
        }
        unmapped(before);
        unmapped(after);
    }
    if racing == 0 {
        fail(b"the thread never wrote after a request");
    }
    Line::new()
        .text(b"render: ")
        .decimal(TURNS)
        .text(b" blobs taken back from a writing thread, each stopped by a page fault, ")
        .decimal(racing)
        .text(b" seen writing after the request")
        .say();
}

/// Une mémoire dérivée que ce programme peut reprendre, et le double d'elle
/// qui se joint à un « bonjour ».
#[cfg(any(feature = "essai-reprise", feature = "essai-temoin"))]
fn revocable_witness() -> u64 {
    let wanted = Rights::READ
        .union(Rights::MAP)
        .union(Rights::TRANSFER)
        .union(Rights::DUPLICATE)
        .union(Rights::REVOKE);
    let derived =
        memory_create(1).and_then(|source| memory_derive(source, 0, 1, rights(wanted), 0));
    let Ok(derived) = derived else {
        fail(b"witness not derived")
    };
    derived
}

/// Un témoin de vie que son auteur peut reprendre ne dirait pas sa mort : le
/// bonjour est refusé, et la session ouverte reste.
#[cfg(feature = "essai-reprise")]
fn witness_refused(buffer: &mut Buffer) {
    if hello(buffer, revocable_witness(), |_| false).words != [STATUS_BAD_REQUEST, 0, 0, 0] {
        fail(b"a witness that can be taken back was accepted");
    }
    let (resource, _, handle) = ask_blob(buffer, 1);
    if destroy(buffer, resource) != [STATUS_OK, 0, 0, 0] {
        fail(b"blob destroy");
    }
    let _ = handle_close(handle);
    say(b"render: a witness that can be taken back is refused\n");
}

/// Avec un pilote qui accepte un tel témoin : il disparaît, une création
/// demandée et jamais relevée. Le pilote doit tout reprendre ; sinon plus aucun
/// bonjour ne passe.
#[cfg(feature = "essai-temoin")]
fn witness_lost(buffer: &mut Buffer, lifeline: u64, opened: (u64, u64)) {
    let (capset, window) = opened;
    let witness = revocable_witness();
    if hello(buffer, witness, |_| false).words != [STATUS_OK, capset, window, 0] {
        fail(b"hello with a witness that can be taken back");
    }
    let _ = ask_blob(buffer, 1);
    let words = [OP_BLOB_CREATE, PAGE, 0, FLAG_MAPPABLE];
    if call(buffer, LABEL, words, &[], None).words != [STATUS_PENDING, 0, 0, 0] {
        fail(b"blob create");
    }
    if basalte_sys::memory_revoke(witness).is_err() {
        fail(b"witness not taken back");
    }
    say(b"render: witness taken back, one request left behind\n");
    if hello(buffer, lifeline, |_| false).words != [STATUS_OK, capset, window, 0] {
        fail(b"hello after a lost witness");
    }
    say(b"render: hello accepted after a lost witness\n");
}

/// Vingt séances de suite, chacune avec la mémoire d'un écran de
/// 3840 × 2160 : un bureau verrouillé et déverrouillé vingt fois. Une séance
/// sur deux finit par un « au revoir », les autres par le bonjour suivant.
#[cfg(feature = "essai-reprise")]
fn sessions(buffer: &mut Buffer, lifeline: u64, opened: (u64, u64)) {
    const SESSIONS: u64 = 20;
    /// Trois images de l'écran : deux sorties, et l'échange avec la carte.
    const IMAGES: u64 = 3;
    const IMAGE_PAGES: u64 = 3840 * 2160 * 4 / PAGE;
    let (capset, window) = opened;
    let access = ACCESS_READ | ACCESS_WRITE | ACCESS_REVOCABLE;
    let sizes = [RING_PAGES, IMAGE_PAGES, IMAGE_PAGES, IMAGE_PAGES];
    let mut kept: Option<[(u64, Region); 4]> = None;
    for session in 0..SESSIONS {
        if hello(buffer, lifeline, |_| false).words != [STATUS_OK, capset, window, 0] {
            fail(b"hello of a new session");
        }
        // Chaque mémoire projetée entière, chaque page écrite d'un mot à elle.
        let mark = |rank: u64, page: u64| {
            let tag = session
                .saturating_mul(4)
                .saturating_add(rank)
                .saturating_add(1);
            u32::try_from(tag << 16 | page).unwrap_or(0)
        };
        let first = (session % 2).saturating_mul(4).saturating_add(34);
        let ranked = [(0, sizes[0]), (1, sizes[1]), (2, sizes[2]), (3, sizes[3])];
        let given = ranked.map(|(rank, pages): (u64, u64)| {
            let (_, _, handle) = ask_blob(buffer, pages);
            let va = place(first.saturating_add(rank));
            let Ok(region) = Region::map(handle, va, pages, access) else {
                fail(b"blob mapping")
            };
            for page in 0..pages {
                region.write32(page.saturating_mul(PAGE), mark(rank, page));
            }
            (va, region)
        });
        // Les quatre de la séance d'avant, à leur première et à leur dernière
        // page ; puis leurs adresses se rendent.
        for ((va, region), pages) in kept.replace(given).into_iter().flatten().zip(sizes) {
            taken_back(va);
            taken_back(va.saturating_add(pages.saturating_sub(1).saturating_mul(PAGE)));
            unmapped(region);
        }
        for (rank, ((_, region), pages)) in (0..).zip(kept.iter().flatten().zip(sizes)) {
            for page in 0..pages {
                if region.read32(page.saturating_mul(PAGE)) != mark(rank, page) {
                    fail(b"blob contents after a kept mapping was touched");
                }
            }
        }
        if session.is_multiple_of(2)
            && request(buffer, [OP_BYE, 0, 0, 0], &[], None).words != [STATUS_OK, 0, 0, 0]
        {
            fail(b"farewell");
        }
    }
    Line::new()
        .text(b"render: ")
        .decimal(SESSIONS)
        .text(b" sessions in turn, each given and writing ")
        .decimal(
            IMAGE_PAGES
                .saturating_mul(IMAGES)
                .saturating_add(RING_PAGES),
        )
        .text(b" pages")
        .say();
}

/// Avec le pilote d'essai : une commande dont la réponse tarde, puis une
/// qui ne vient jamais.
#[cfg(feature = "essai-lent")]
fn slow(buffer: &mut Buffer, lifeline: u64, opened: (u64, u64)) {
    /// « LATE », « NEVR » : les marques que le pilote d'essai reconnaît.
    const LATE: u32 = 0x4554_414C;
    const NEVER: u32 = 0x5256_454E;
    let (capset, window) = opened;
    let kept = create(buffer, 1, 3);
    if submit(buffer, LATE) != STATUS_DEVICE {
        fail(b"a late command did not close the session");
    }
    // La session est fermée pour toute demande.
    if destroy(buffer, kept.resource) != [STATUS_DEVICE, 0, 0, 0] {
        fail(b"closed session still serves");
    }
    say(b"render: command unanswered, session closed\n");
    // La réponse tardive venue, le pilote rend tout et un bonjour repasse.
    let again = hello(buffer, lifeline, |state| state == STATUS_DEVICE);
    if again.words != [STATUS_OK, capset, window, 0] {
        fail(b"hello after a late answer");
    }
    if destroy(buffer, kept.resource) != [STATUS_NONE, 0, 0, 0] {
        fail(b"blob of the closed session still there");
    }
    say(b"render: late answer taken, session reopened\n");
    let held = create(buffer, 1, 5);
    held.region.write32(0, 1);
    if submit(buffer, NEVER) != STATUS_DEVICE {
        fail(b"an unanswered command did not close the session");
    }
    // La carte se tait ; le noyau, lui, reprend ce qui est confié.
    let end = clock_now(0).map_or(0, |now| now.saturating_add(2_000_000_000));
    while probe::read(held.va) != Ok(None) {
        if clock_now(0).map_or(true, |now| now > end) {
            fail(b"blob kept behind a silent card");
        }
        thread_yield();
    }
    say(b"render: blob taken back behind a silent card\n");
    let end = clock_now(0).map_or(0, |now| now.saturating_add(4_000_000_000));
    while clock_now(0).is_ok_and(|now| now < end) {
        let double = handle_duplicate(
            lifeline,
            rights(Rights::READ.union(Rights::MAP).union(Rights::TRANSFER)),
            0,
            0,
        )
        .ok();
        let answer = call(buffer, LABEL, [OP_HELLO, 0, 0, 0], &[], double);
        if answer.words != [STATUS_DEVICE, 0, 0, 0] {
            fail(b"session reopened without the card's answer");
        }
        thread_yield();
    }
    say(b"render: command never answered, acceleration stays closed\n");
}

// Le point d'entrée que `basalte-sys` appelle doit garder son nom, et le
// tampon de messages se prend au mot de départ.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64, _: u64) -> ! {
    // SAFETY: `word` est le mot de départ donné par `init` à ce fil, le
    // fil initial ; aucun autre `Buffer` n'est construit.
    let Some(mut buffer) = (unsafe { Buffer::new(word) }) else {
        fail(b"no message buffer")
    };
    if handle_info(GPU, 0).is_err() {
        shown(&mut buffer);
    }
    screen_denied(&mut buffer);
    // Le témoin de vie : une page que ce processus paie.
    let Ok(lifeline) = memory_create(1) else {
        fail(b"lifeline")
    };
    let opened = session(&mut buffer, lifeline);
    #[cfg(feature = "essai-lent")]
    if let Some(opened) = opened {
        slow(&mut buffer, lifeline, opened);
    }
    #[cfg(feature = "essai-temoin")]
    if let Some(opened) = opened {
        witness_lost(&mut buffer, lifeline, opened);
    }
    #[cfg(feature = "essai-reprise")]
    if let Some(opened) = opened {
        recalled(&mut buffer, lifeline, opened);
    }
    let _ = opened;
    // Vivant, sans rien faire : personne n'appelle ce point de réception.
    loop {
        buffer.accept(0);
        let _ = receive(ENDPOINT, u64::MAX);
    }
}
