//! Le témoin, client ordinaire d'un disque : il ne tient que le point
//! d'appel du relais de lecture seule.
//!
//! Il lit le disque d'un bout à l'autre et en écrit la somme au journal
//! (le scénario la compare à celle de l'image), y cherche la table GPT et
//! le système de fichiers de la première partition, puis vérifie que le
//! relais refuse d'écrire et de vider.
//!
//! Construit avec `ecriture`, pour le scénario qui éprouve l'écriture du
//! pilote, il tient à la place le point d'appel du pilote lui-même : il
//! écrit alors [`WRITTEN`] blocs à [`WRITE_AT`], fait vider, et les relit.

use basalte_sys::{ACCESS_READ, ACCESS_WRITE, memory_create};
use quartz_rt::block::BlockLink;
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{Buffer, Line, Say, say};
#[cfg(not(feature = "ecriture"))]
use quartz_wire::block::Link;
use quartz_wire::block::{self, Client, Error};

use crate::fail;

/// Pages de la fenêtre du témoin : 256 Kio, plus que ce que le pilote et
/// le relais passent en une commande, qui doivent donc découper.
const WINDOW_PAGES: u64 = 64;
const WINDOW_BYTES: u64 = WINDOW_PAGES * PAGE;
const WINDOW_VA: u64 = 345 << 30;
/// Où le témoin fait lire le superbloc dans sa fenêtre.
const SUPERBLOCK_AT: u64 = 8192;
/// Lit `blocks` blocs à partir de `lba`, à `offset` dans la fenêtre.
fn read(client: &mut Client, link: &mut BlockLink<'_>, lba: u64, blocks: u64, offset: u64) {
    if client.read(link, lba, blocks, offset).is_err() {
        fail(b"disk read");
    }
}

fn hex64(line: Line, value: u64) -> Line {
    value
        .to_be_bytes()
        .iter()
        .fold(line, |line, byte| line.hex(*byte))
}

/// Cherche la table GPT dans les premiers blocs, déjà dans la fenêtre :
/// rend le premier bloc de la première partition.
fn partition(window: &Region, block: u64) -> Option<u64> {
    let word = |at: u64| window.read32(at);
    let long = |at: u64| u64::from(word(at)) | u64::from(word(at.saturating_add(4))) << 32;
    if word(block) != u32::from_le_bytes(*b"EFI ")
        || word(block.saturating_add(4)) != u32::from_le_bytes(*b"PART")
    {
        return None;
    }
    // Octet 72 de l'en-tête : le bloc des entrées ; octet 32 d'une entrée :
    // son premier bloc.
    let entries = long(block.saturating_add(72)).checked_mul(block)?;
    let first = long(entries.checked_add(32)?);
    (entries < WINDOW_BYTES && first != 0 && first != u64::MAX).then_some(first)
}

/// Vrai si le témoin tient le point d'appel d'un pilote qui écrit.
const WRITES: bool = cfg!(feature = "ecriture");

/// Rien de ce qui écrit ne passe le relais, et un bloc hors du disque est
/// refusé.
#[cfg(not(feature = "ecriture"))]
fn writing(_: &mut Client, link: &mut BlockLink<'_>, _: &Region, blocks: u64) {
    let refused = |link: &mut BlockLink<'_>, words, status| {
        link.call(block::LABEL, words, None) == Ok(block::status(status))
    };
    if !refused(link, [block::OP_WRITE, 0, 1, 0], block::STATUS_READ_ONLY)
        || !refused(link, [block::OP_FLUSH, 0, 0, 0], block::STATUS_READ_ONLY)
    {
        fail(b"relay let a write through");
    }
    say(b"witness: disk write and flush refused by the relay\n");
    if !refused(
        link,
        [block::OP_READ, blocks, 1, 0],
        block::STATUS_OUT_OF_RANGE,
    ) {
        fail(b"relay read past the end of the disk");
    }
}

/// Premier bloc écrit par le témoin : après la partition du disque
/// d'essai, avant la copie de sa table.
#[cfg(feature = "ecriture")]
const WRITE_AT: u64 = 14400;
/// Blocs écrits.
#[cfg(feature = "ecriture")]
const WRITTEN: u64 = 16;

/// L'octet que le témoin écrit à ce rang : le scénario le recalcule.
#[cfg(feature = "ecriture")]
fn pattern(at: u64) -> u8 {
    at.wrapping_mul(7).wrapping_add(3).to_le_bytes()[0]
}

/// Écrit [`WRITTEN`] blocs à [`WRITE_AT`], fait vider les caches, efface
/// la fenêtre et relit : les mêmes octets doivent revenir.
#[cfg(feature = "ecriture")]
fn writing(client: &mut Client, link: &mut BlockLink<'_>, window: &Region, blocks: u64) {
    let bytes = WRITTEN.saturating_mul(u64::from(client.geometry().block_bytes()));
    let word = |at: u64| {
        u32::from_le_bytes([
            pattern(at),
            pattern(at.saturating_add(1)),
            pattern(at.saturating_add(2)),
            pattern(at.saturating_add(3)),
        ])
    };
    if WRITE_AT.saturating_add(WRITTEN) > blocks {
        fail(b"disk too short to write");
    }
    for at in (0..bytes).step_by(4) {
        window.write32(at, word(at));
    }
    if client.write(link, WRITE_AT, WRITTEN, 0).is_err() {
        fail(b"disk write");
    }
    if client.flush(link).is_err() {
        fail(b"disk flush");
    }
    for at in (0..bytes).step_by(4) {
        window.write32(at, 0);
    }
    read(client, link, WRITE_AT, WRITTEN, 0);
    if (0..bytes)
        .step_by(4)
        .any(|at| window.read32(at) != word(at))
    {
        fail(b"disk read back differs from what was written");
    }
    Line::new()
        .text(b"witness: disk written at block ")
        .decimal(WRITE_AT)
        .text(b", flushed and read back")
        .say();
}

/// Les contrôles du disque. Sans disque, une ligne le dit et rien n'est
/// vérifié.
pub fn check(endpoint: u64, buffer: &mut Buffer) {
    let mut link = BlockLink {
        endpoint,
        buffer,
        timeout: None,
    };
    let mut client = match Client::open(&mut link) {
        Ok(client) => client,
        Err(Error::Refused(block::STATUS_DEVICE)) => {
            say(b"witness: no disk\n");
            return;
        }
        Err(_) => fail(b"disk description"),
    };
    // Le relais ne se dit jamais inscriptible ; le pilote construit pour
    // écrire le dit.
    if client.writable() != WRITES {
        fail(b"disk write flag");
    }
    let geometry = client.geometry();
    let (block, blocks) = (u64::from(geometry.block_bytes()), geometry.blocks());
    Line::new()
        .text(b"witness: disk of ")
        .decimal(blocks)
        .text(b" blocks of ")
        .decimal(block)
        .text(if WRITES {
            b" bytes, writable"
        } else {
            b" bytes, read-only"
        })
        .say();

    let window = memory_create(WINDOW_PAGES).and_then(|memory| {
        let region = Region::map(memory, WINDOW_VA, WINDOW_PAGES, ACCESS_READ | ACCESS_WRITE)?;
        Ok((memory, region))
    });
    let Ok((memory, window)) = window else {
        fail(b"disk window")
    };
    if client.attach(&mut link, memory, WINDOW_BYTES).is_err() {
        fail(b"disk window refused");
    }

    // D'un bout à l'autre : FNV-1a de tous les octets, dans l'ordre.
    let step = WINDOW_BYTES.checked_div(block).unwrap_or(1).max(1);
    let mut sum = 0xCBF2_9CE4_8422_2325_u64;
    let mut first = None;
    let mut lba = 0;
    while lba < blocks {
        let count = blocks.saturating_sub(lba).min(step);
        read(&mut client, &mut link, lba, count, 0);
        if lba == 0 {
            first = partition(&window, block);
        }
        let mut at = 0;
        while at < count.saturating_mul(block) {
            for byte in window.read32(at).to_le_bytes() {
                sum = (sum ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3);
            }
            at = at.saturating_add(4);
        }
        lba = lba.saturating_add(count);
    }
    hex64(Line::new().text(b"witness: disk read, checksum "), sum).say();

    if let Some(first) = first.filter(|first| *first < blocks) {
        Line::new()
            .text(b"witness: disk GPT, first partition at block ")
            .decimal(first)
            .say();
        // Le superbloc ext4 est à 1 024 octets du début de la partition,
        // son nombre magique à l'octet 56.
        let count = 2048u64.div_ceil(block).min(blocks.saturating_sub(first));
        // Lu ailleurs qu'au début de la fenêtre : le décalage compte.
        read(&mut client, &mut link, first, count, SUPERBLOCK_AT);
        if window.read32(SUPERBLOCK_AT + 1024 + 56) & 0xFFFF == 0xEF53 {
            say(b"witness: disk ext4 superblock in the first partition\n");
        }
    }

    writing(&mut client, &mut link, &window, blocks);
    if client.detach(&mut link).is_err() {
        fail(b"disk window not given back");
    }
    say(b"witness: disk window given back\n");
}
