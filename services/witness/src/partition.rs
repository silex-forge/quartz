//! Le témoin, client du relais d'écriture borné à la partition d'essai.
//!
//! Le disque que le relais lui décrit **est** la partition. Le témoin y
//! écrit ses premiers blocs et ses derniers (ceux-ci en plus de blocs que
//! le relais n'en passe en une commande), fait vider, relit et compare ;
//! puis il vérifie que rien ne s'écrit ni ne se lit au-delà de la fin. Le
//! scénario contrôle ensuite l'image du disque : ce qui a été écrit y est,
//! là où la partition le place, et pas un octet n'a changé ailleurs.

use basalte_sys::{ACCESS_READ, ACCESS_WRITE, memory_create};
use quartz_rt::block::BlockLink;
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{Buffer, Line, Say, say};
use quartz_wire::block::{self, Client, Error, Link};

use crate::fail;

/// Pages de la fenêtre du témoin : 256 Kio.
const WINDOW_PAGES: u64 = 64;
const WINDOW_BYTES: u64 = WINDOW_PAGES * PAGE;
const WINDOW_VA: u64 = 346 << 30;
/// Blocs écrits au début de la partition.
const HEAD: u64 = 16;
/// Blocs écrits à la fin : plus de 128 Kio en blocs de 512 octets, que le
/// relais doit donc découper.
const TAIL: u64 = 300;

/// L'octet que le témoin écrit à ce rang de la partition : le scénario
/// le recalcule. Sans période d'une puissance de deux d'octets sous
/// 16 Mio : un morceau pris au mauvais endroit de la fenêtre se voit.
fn pattern(at: u64) -> u8 {
    let [low, middle, high, ..] = at.to_le_bytes();
    at.wrapping_mul(11).wrapping_add(5).to_le_bytes()[0] ^ middle ^ high.rotate_left(3) ^ (low >> 5)
}

fn word(at: u64) -> u32 {
    u32::from_le_bytes([
        pattern(at),
        pattern(at.saturating_add(1)),
        pattern(at.saturating_add(2)),
        pattern(at.saturating_add(3)),
    ])
}

/// Écrit `blocks` blocs à `lba`, efface la fenêtre, relit et compare.
fn write(client: &mut Client, link: &mut BlockLink<'_>, window: &Region, lba: u64, blocks: u64) {
    let block = u64::from(client.geometry().block_bytes());
    let (from, bytes) = (lba.saturating_mul(block), blocks.saturating_mul(block));
    for at in (0..bytes).step_by(4) {
        window.write32(at, word(from.saturating_add(at)));
    }
    if client.write(link, lba, blocks, 0).is_err() {
        fail(b"partition write");
    }
    if client.flush(link).is_err() {
        fail(b"partition flush");
    }
    for at in (0..bytes).step_by(4) {
        window.write32(at, 0);
    }
    if client.read(link, lba, blocks, 0).is_err() {
        fail(b"partition read");
    }
    if (0..bytes)
        .step_by(4)
        .any(|at| window.read32(at) != word(from.saturating_add(at)))
    {
        fail(b"partition read back differs from what was written");
    }
}

/// Les contrôles de la partition. Si le relais n'en accorde pas, une
/// ligne le dit et rien n'est écrit.
pub fn check(endpoint: u64, buffer: &mut Buffer) {
    let mut link = BlockLink {
        endpoint,
        buffer,
        timeout: None,
    };
    let mut client = match Client::open(&mut link) {
        Ok(client) => client,
        Err(Error::Refused(block::STATUS_DEVICE)) => {
            say(b"witness: no partition granted\n");
            return;
        }
        Err(_) => fail(b"partition description"),
    };
    if !client.writable() {
        fail(b"partition not writable");
    }
    let blocks = client.geometry().blocks();
    Line::new()
        .text(b"witness: partition of ")
        .decimal(blocks)
        .text(b" blocks, writable")
        .say();
    if blocks < HEAD.saturating_add(TAIL) {
        fail(b"partition too short");
    }
    let window = memory_create(WINDOW_PAGES).and_then(|memory| {
        let region = Region::map(memory, WINDOW_VA, WINDOW_PAGES, ACCESS_READ | ACCESS_WRITE)?;
        Ok((memory, region))
    });
    let Ok((memory, window)) = window else {
        fail(b"partition window")
    };
    if client.attach(&mut link, memory, WINDOW_BYTES).is_err() {
        fail(b"partition window refused");
    }

    // Les deux bords : le premier bloc et le dernier sont écrits.
    write(&mut client, &mut link, &window, 0, HEAD);
    write(
        &mut client,
        &mut link,
        &window,
        blocks.saturating_sub(TAIL),
        TAIL,
    );
    Line::new()
        .text(b"witness: partition written, ")
        .decimal(HEAD)
        .text(b" blocks at 0 and ")
        .decimal(TAIL)
        .text(b" up to its end, flushed and read back")
        .say();

    // Au-delà de la fin : le bloc qui suit, un transfert à cheval sur la
    // fin, et des adresses dont le calcul déborde. La fenêtre porte
    // encore de quoi écrire : un refus manqué se verrait dans l'image.
    let last = blocks.saturating_sub(1);
    let beyond = [
        (blocks, 1),
        (last, 2),
        (0, blocks.saturating_add(1)),
        (u64::MAX, 1),
        (u64::MAX, 2),
        (u64::MAX.saturating_sub(last), blocks),
    ];
    for (lba, count) in beyond {
        for operation in [block::OP_WRITE, block::OP_READ] {
            let answer = link.call(block::LABEL, [operation, lba, count, 0], None);
            if answer != Ok(block::status(block::STATUS_OUT_OF_RANGE)) {
                fail(b"partition relay served blocks past the end");
            }
        }
    }
    say(b"witness: partition writes and reads past its end refused\n");
    if client.detach(&mut link).is_err() {
        fail(b"partition window not given back");
    }
    say(b"witness: partition window given back\n");
}
