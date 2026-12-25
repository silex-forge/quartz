//! Programme d'essai : un client des deux relais du disque qui meurt
//! pendant une écriture.
//!
//! ```text
//! caps = [endpoint:disk, endpoint:partition]
//! ```
//!
//! Il confie une fenêtre au relais de lecture seule et y lit un bloc, puis
//! une fenêtre de 1 Mio au relais d'écriture, qu'il remplit de
//! [`pattern`], et lui demande d'écrire [`BLOCKS`] blocs à [`AT`] dans la
//! partition d'essai. Pendant cet appel, un second fil termine le
//! processus : le client meurt sans reprendre ses fenêtres, l'appel en
//! cours chez le relais. Les deux relais doivent s'en apercevoir (la
//! mémoire d'un client mort rend `PeerClosed`), défaire ses fenêtres et
//! continuer de servir les autres. Le pilote NVMe du scénario est
//! construit avec `essai-lent` : chaque écriture attend avant sa commande,
//! de sorte que la mort tombe à coup sûr au milieu de l'écriture.
//!
//! La victime n'écrit qu'une fois le témoin passé : elle relit le dernier
//! bloc de la partition jusqu'à y trouver ce que le témoin y écrit, après
//! avoir lu tout le disque (dont il compare la somme à l'image).
#![no_std]
#![no_main]

/// Marque lue dans l'image de démarrage : ce programme d'essai n'est pas
/// livrable.
#[used]
static TEST_BUILD: [u8; 26] = *b"QUARTZ-TEST-BUILD: victim\n";

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, INIT_SELF, THREAD_SPEC_VERSION, ThreadSpec, clock_now,
    memory_create, notification_create, process_exit, thread_create, thread_yield, wait,
};
use quartz_rt::block::BlockLink;
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{Buffer, say};
use quartz_wire::block::Client;

/// Poignées du manifeste, dans l'ordre de `caps` (à partir de 2).
const DISK: u64 = 2;
const PARTITION: u64 = 3;

/// La fenêtre confiée au relais de lecture seule : 16 Kio.
const DISK_PAGES: u64 = 4;
const DISK_VA: u64 = 347 << 30;
/// La fenêtre confiée au relais d'écriture : 1 Mio, la plus grande permise.
const WINDOW_PAGES: u64 = 256;
const WINDOW_VA: u64 = 348 << 30;
/// La pile du fil qui termine le processus.
const STACK_PAGES: u64 = 4;
const STACK_VA: u64 = 349 << 30;

/// Premier bloc écrit, dans la partition, et nombre de blocs : 1 Mio en
/// blocs de 512 octets, loin des blocs qu'écrit le témoin (16 au début,
/// 300 à la fin).
const AT: u64 = 1024;
const BLOCKS: u64 = 2048;
/// Délai entre le début de l'écriture et la mort : 200 ms, quand le
/// pilote ralenti en met au moins 800 (huit morceaux de 128 Kio, 100 ms
/// chacun).
const DEATH_NS: u64 = 200_000_000;

/// Code de sortie du fil qui tue.
const EXIT_KILLED: u64 = 9;
/// Relectures du dernier bloc en attendant le témoin : une toutes les
/// 100 ms, dix minutes au plus (émulation pure comprise).
const POLLS: u32 = 6000;
const POLL_NS: u64 = 100_000_000;

fn fail(why: &'static [u8]) -> ! {
    say(b"victim: FAILED ");
    say(why);
    say(b"\n");
    process_exit(1)
}

/// L'octet que la victime écrit à ce rang de la partition : le scénario le
/// recalcule.
fn pattern(at: u64) -> u8 {
    let [_, middle, high, ..] = at.to_le_bytes();
    at.wrapping_mul(7).wrapping_add(3).to_le_bytes()[0] ^ 0x5A ^ middle.rotate_left(1) ^ high
}

/// L'octet que le témoin écrit à ce rang de la partition
/// (`services/witness/src/partition.rs`).
fn witness(at: u64) -> u8 {
    let [low, middle, high, ..] = at.to_le_bytes();
    at.wrapping_mul(11).wrapping_add(5).to_le_bytes()[0] ^ middle ^ high.rotate_left(3) ^ (low >> 5)
}

/// Le mot de quatre octets de `byte` à partir de `at`.
fn word(byte: fn(u64) -> u8, at: u64) -> u32 {
    u32::from_le_bytes([
        byte(at),
        byte(at.saturating_add(1)),
        byte(at.saturating_add(2)),
        byte(at.saturating_add(3)),
    ])
}

/// Une mémoire neuve de `pages` pages, projetée à `va`.
fn window(pages: u64, va: u64) -> (u64, Region) {
    let made = memory_create(pages).and_then(|memory| {
        let region = Region::map(memory, va, pages, ACCESS_READ | ACCESS_WRITE)?;
        Ok((memory, region))
    });
    let Ok(made) = made else {
        fail(b"window memory")
    };
    made
}

/// Le second fil : attend l'échéance `arg`, puis termine le processus,
/// pendant que le premier attend la réponse du relais.
extern "C" fn killer(arg: u64) -> ! {
    while clock_now(0).is_ok_and(|now| now < arg) {
        thread_yield();
    }
    process_exit(EXIT_KILLED)
}

// Le point d'entrée que `basalte-sys` appelle doit garder son nom, et le
// tampon de messages se prend au mot de départ : ce sont les deux seuls
// `unsafe` du programme.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn basalte_main(start: u64, _: u64) -> ! {
    // SAFETY: `start` est le mot de départ donné par `init` à ce fil, le
    // fil initial ; aucun autre `Buffer` n'est construit.
    let Some(mut buffer) = (unsafe { Buffer::new(start) }) else {
        fail(b"no message buffer")
    };

    // Une fenêtre chez le relais de lecture seule, qui sert.
    let (memory, _) = window(DISK_PAGES, DISK_VA);
    {
        let mut link = BlockLink {
            endpoint: DISK,
            buffer: &mut buffer,
            timeout: None,
        };
        let mut client = Client::open(&mut link).unwrap_or_else(|_| fail(b"disk description"));
        if client
            .attach(&mut link, memory, DISK_PAGES * PAGE)
            .and_then(|_| client.read(&mut link, 0, 1, 0))
            .is_err()
        {
            fail(b"disk window");
        }
    }

    // La fenêtre d'écriture, pleine de ce qu'il faut écrire.
    let (memory, region) = window(WINDOW_PAGES, WINDOW_VA);
    let mut link = BlockLink {
        endpoint: PARTITION,
        buffer: &mut buffer,
        timeout: None,
    };
    let mut client = Client::open(&mut link).unwrap_or_else(|_| fail(b"partition description"));
    if client
        .attach(&mut link, memory, WINDOW_PAGES * PAGE)
        .is_err()
    {
        fail(b"partition window");
    }
    let block = u64::from(client.geometry().block_bytes());

    // Le témoin d'abord : son dernier bloc écrit.
    let last = client.geometry().blocks().saturating_sub(1);
    let mark = word(witness, last.saturating_mul(block));
    let Ok(notification) = notification_create() else {
        fail(b"notification")
    };
    let mut polls = 0u32;
    loop {
        if client.read(&mut link, last, 1, 0).is_err() {
            fail(b"partition read");
        }
        if region.read32(0) == mark {
            break;
        }
        polls = polls.saturating_add(1);
        if polls > POLLS {
            fail(b"witness never wrote the partition");
        }
        let _ = clock_now(0).map(|now| wait(notification, now.saturating_add(POLL_NS)));
    }

    let from = AT.saturating_mul(block);
    for at in (0..BLOCKS.saturating_mul(block)).step_by(4) {
        region.write32(at, word(pattern, from.saturating_add(at)));
    }

    // Le fil qui tue, lancé avant l'appel, pour une échéance tenue de
    // près : l'écriture commence aussitôt.
    let _stack = window(STACK_PAGES, STACK_VA);
    let Ok(now) = clock_now(0) else {
        fail(b"clock")
    };
    let spec = ThreadSpec {
        version: THREAD_SPEC_VERSION,
        entry: killer as *const () as u64,
        stack: STACK_VA + STACK_PAGES * PAGE,
        arg: now.saturating_add(DEATH_NS),
        ..ThreadSpec::default()
    };
    if thread_create(u64::from(INIT_SELF), &spec).is_err() {
        fail(b"killer thread");
    }
    say(b"victim: writing, to die meanwhile\n");
    let _ = client.write(&mut link, AT, BLOCKS, 0);
    // L'écriture a fini avant la mort : le scénario n'a rien éprouvé.
    fail(b"write answered before death")
}
