//! Programme d'essai : le moteur de rendu que le manifeste nomme au
//! pilote virtio-gpu, client du protocole de l'accélération
//! (`quartz_wire::accel`).
//!
//! ```text
//! caps = [receive, endpoint:gpu]
//! ```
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
//! - que la projection gardée d'un blob détruit ne donne pas sur le blob
//!   créé ensuite ;
//! - qu'un nouveau « bonjour » rouvre la session.
//!
//! Puis il dort, vivant : son témoin de vie tient la session ouverte.
//! Avec `essai-mort` il meurt en tenant deux blobs ; avec `essai-lent` il
//! soumet les commandes que le pilote d'essai retient.
#![no_std]
#![no_main]

/// Marque lue dans l'image de démarrage : ce programme d'essai n'est pas
/// livrable.
#[used]
static TEST_BUILD: [u8; 26] = *b"QUARTZ-TEST-BUILD: render\n";

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, ObjectType, Rights, clock_now, handle_close, handle_duplicate,
    handle_info, memory_create, memory_derive, message_info, process_exit, receive, thread_yield,
};
use quartz_rt::device::Region;
use quartz_rt::{Buffer, Line, Say, rights, say};
use quartz_wire::Words;
use quartz_wire::accel::{
    FLAG_MAPPABLE, LABEL, OP_BLOB_CREATE, OP_BLOB_DESTROY, OP_HELLO, OP_RESULT, OP_SUBMIT,
    STATUS_BAD_REQUEST, STATUS_BUSY, STATUS_DEVICE, STATUS_NONE, STATUS_OK, STATUS_PENDING,
};
use quartz_wire::gpu;

/// Poignées du manifeste, dans l'ordre de `caps` (à partir de 2).
const ENDPOINT: u64 = 2;
const GPU: u64 = 3;

/// Où les blobs sont projetés : un gigaoctet chacun.
const BLOB_VA: u64 = 356 << 30;
const SPAN: u64 = 1 << 30;
/// Pages du premier blob : la taille de l'anneau d'un moteur de rendu.
const RING_PAGES: u64 = 32;
const PAGE: u64 = 4096;
/// Attente d'une issue, au plus : dix secondes.
const RESULT_NS: u64 = 10_000_000_000;

fn fail(why: &'static [u8]) -> ! {
    say(b"render: FAILED ");
    say(why);
    say(b"\n");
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

/// Un blob confié : sa ressource, le mode de cache que l'hôte dit, sa
/// poignée et sa projection.
struct Blob {
    resource: u64,
    cache: u64,
    handle: u64,
    region: Region,
}

/// Crée un blob de `pages` pages et le projette au rang `rank` ; sa
/// poignée est jugée : la taille exacte, les droits exacts.
fn create(buffer: &mut Buffer, pages: u64, rank: u64) -> Blob {
    let wanted = pages.saturating_mul(PAGE);
    let answer = request(
        buffer,
        [OP_BLOB_CREATE, wanted, 0, FLAG_MAPPABLE],
        &[],
        None,
    );
    let ([STATUS_OK, resource, bytes, cache], Some(handle)) = (answer.words, answer.handle) else {
        fail(b"blob create")
    };
    if bytes != wanted {
        fail(b"blob size");
    }
    let Ok(info) = handle_info(handle, 0) else {
        fail(b"blob handle unreadable")
    };
    let exact = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    if info.word & 0xFF != ObjectType::Memory as u64 || info.bytes != wanted {
        fail(b"blob handle wider than the blob");
    }
    if info.word >> 8 & 0x3FF != rights(exact) {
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
    let access = ACCESS_READ | ACCESS_WRITE;
    let va = BLOB_VA.saturating_add(rank.saturating_mul(SPAN));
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
    }
}

fn destroy(buffer: &mut Buffer, resource: u64) -> Words {
    request(buffer, [OP_BLOB_DESTROY, resource, 0, 0], &[], None).words
}

/// Soumet deux mots, le premier `first` : pas du Venus, l'hôte en juge.
fn submit(buffer: &mut Buffer, first: u32) -> u64 {
    let mut bytes = [0_u8; 8];
    if let Some(head) = bytes.first_chunk_mut::<4>() {
        *head = first.to_le_bytes();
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
    // Le noyau ne sait pas retirer une projection : celle du premier blob
    // est gardée exprès. Le blob créé ensuite ne doit pas s'y voir (le
    // pilote ne reprend aucune plage de la fenêtre pendant la session).
    let next = create(buffer, 1, 2);
    next.region.write32(0, 0x0C0C_0004);
    if ring.region.read32(0) == 0x0C0C_0004 || next.region.read32(0) != 0x0C0C_0004 {
        fail(b"a destroyed blob's mapping sees the next blob");
    }
    if next.resource == ring.resource || next.resource == other.resource {
        fail(b"resource number used twice");
    }
    say(b"render: blobs destroyed, a kept mapping does not see the next blob\n");
    // Une soumission, en dernier : relayée telle quelle, jugée par l'hôte.
    // Ces octets ne sont pas du Venus : le contexte de l'hôte, qui les
    // refuse, ne crée plus rien ensuite ; le pilote, lui, n'en sait rien.
    match submit(buffer, 0) {
        STATUS_OK => say(b"render: submission relayed, taken by the card\n"),
        STATUS_DEVICE => say(b"render: submission relayed, refused by the card\n"),
        _ => fail(b"submission"),
    }
    ring.region.unmap();
    other.region.unmap();
    next.region.unmap();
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
    if submit(buffer, NEVER) != STATUS_DEVICE {
        fail(b"an unanswered command did not close the session");
    }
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
    let _ = opened;
    // Vivant, sans rien faire : personne n'appelle ce point de réception.
    loop {
        buffer.accept(0);
        let _ = receive(ENDPOINT, u64::MAX);
    }
}
