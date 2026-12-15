//! Ce que partagent les services du protocole des blocs
//! (`quartz_wire::block`) : le client ([`BlockLink`]), et le côté service
//! ([`Windows`]), qui tient les fenêtres des clients et fait ce que
//! `block::Server` décide. Le pilote d'un disque et le relais de lecture
//! seule ne diffèrent que par leur [`Disk`].

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error, ObjectType, Rights, call, handle_close, handle_duplicate,
    handle_info, message_info,
};
use quartz_wire::block::{self, Action, CLIENTS, Server, Span, WINDOW_MAX, WINDOW_MIN};
use quartz_wire::{Call, Words};

use crate::device::{PAGE, Region};
use crate::{Buffer, rights};

/// Client du protocole des blocs.
#[derive(Debug)]
pub struct BlockLink<'a> {
    /// Poignée d'appel vers le service (`endpoint:<service>` du manifeste).
    pub endpoint: u64,
    /// Tampon de messages du fil.
    pub buffer: &'a mut Buffer,
}

impl block::Link for BlockLink<'_> {
    type Error = Error;

    fn call(&mut self, label: u32, words: Words, window: Option<u64>) -> Result<Words, Error> {
        let Some(window) = window else {
            return call(self.endpoint, message_info(0, 0, label, false), words)
                .map(|reply| reply.words);
        };
        // Un double à part : le message l'emporte, le client garde sa
        // fenêtre.
        let granted = Rights::READ
            .union(Rights::WRITE)
            .union(Rights::MAP)
            .union(Rights::TRANSFER);
        let double = handle_duplicate(window, rights(granted), 0, 0)?;
        self.buffer.attach(double, granted);
        let reply = call(self.endpoint, message_info(0, 1, label, false), words);
        if reply.is_err() {
            // Tout ou rien : le double n'est pas parti.
            let _ = handle_close(double);
        }
        reply.map(|reply| reply.words)
    }
}

/// Recopie `bytes` octets (multiple de 4) de `from` à `to`, mot par mot.
/// Hors d'une région, rien n'est lu ni écrit.
pub fn copy(from: &Region, from_at: u64, to: &Region, to_at: u64, bytes: u64) {
    let mut done = 0;
    while done < bytes {
        let word = from.read32(from_at.saturating_add(done));
        to.write32(to_at.saturating_add(done), word);
        done = done.saturating_add(4);
    }
}

/// Un morceau d'un transfert, qui tient dans une commande du disque.
#[derive(Debug, Clone, Copy)]
pub struct Piece {
    /// Premier bloc.
    pub lba: u64,
    /// Nombre de blocs, `step` au plus.
    pub blocks: u32,
    /// Premier octet dans la fenêtre du client.
    pub at: u64,
    /// Octets du morceau.
    pub bytes: u64,
}

/// Découpe `span` en morceaux de `step` blocs au plus, de `block_bytes`
/// octets chacun.
pub fn pieces(span: Span, block_bytes: u32, step: u32) -> impl Iterator<Item = Piece> {
    let step = step.max(1);
    let block = u64::from(block_bytes);
    (0..span.blocks)
        .step_by(usize::try_from(step).unwrap_or(usize::MAX))
        .map(move |done| {
            let blocks = span.blocks.saturating_sub(done).min(step);
            Piece {
                lba: span.lba.saturating_add(u64::from(done)),
                blocks,
                at: u64::from(span.offset).saturating_add(u64::from(done).saturating_mul(block)),
                bytes: u64::from(blocks).saturating_mul(block),
            }
        })
}

/// Le disque d'un service : les entrées-sorties que `block::Server` a
/// déjà vérifiées (blocs sur le disque, octets dans la fenêtre).
pub trait Disk {
    /// Lit `span.blocks` blocs à partir de `span.lba` vers `window`, à
    /// `span.offset`. Faux si le disque refuse.
    fn read(&mut self, span: Span, window: &Region) -> bool;
    /// Écrit ces blocs depuis `window`. Faux si le disque refuse.
    fn write(&mut self, span: Span, window: &Region) -> bool;
    /// Fait vider ses caches au disque. Faux s'il refuse.
    fn flush(&mut self) -> bool;
}

/// La fenêtre d'un client : sa poignée et sa projection.
#[derive(Debug)]
struct Window {
    handle: u64,
    region: Region,
}

/// Les fenêtres des clients d'un service de blocs.
#[derive(Debug)]
pub struct Windows {
    /// Adresse de la première : chacune a [`WINDOW_MAX`] octets de place.
    base: u64,
    slots: [Option<Window>; CLIENTS],
}

impl Windows {
    /// Fenêtres projetées à partir de `base`, plage que l'appelant ne
    /// donne à rien d'autre : [`CLIENTS`] fois [`WINDOW_MAX`] octets.
    #[must_use]
    pub const fn new(base: u64) -> Self {
        Self {
            base,
            slots: [const { None }; CLIENTS],
        }
    }

    fn release(&mut self, slot: usize) {
        if let Some(window) = self.slots.get_mut(slot).and_then(Option::take) {
            window.region.unmap();
            let _ = handle_close(window.handle);
        }
    }

    /// Projette la mémoire `handle` à la place `slot` ; rend ses octets,
    /// 0 si ce n'est pas une mémoire de taille permise ou si le noyau
    /// refuse (la poignée est alors fermée).
    fn attach(&mut self, slot: usize, handle: u64) -> u64 {
        let bytes = match handle_info(handle, 0) {
            Ok(info) if info.word & 0xFF == ObjectType::Memory as u64 => info.bytes,
            _ => 0,
        };
        let sound = (WINDOW_MIN..=WINDOW_MAX).contains(&bytes) && bytes.is_multiple_of(PAGE);
        let va = self
            .base
            .saturating_add((slot as u64).saturating_mul(WINDOW_MAX));
        let region = sound
            .then(|| Region::map(handle, va, bytes / PAGE, ACCESS_READ | ACCESS_WRITE).ok())
            .flatten();
        match (region, self.slots.get_mut(slot)) {
            (Some(region), Some(place)) => {
                *place = Some(Window { handle, region });
                bytes
            }
            (region, _) => {
                if let Some(region) = region {
                    region.unmap();
                }
                let _ = handle_close(handle);
                0
            }
        }
    }

    /// Fait de `call` ce que `server` en décide, sur `disk` ; `received`
    /// est la poignée jointe à l'appel. Rend les mots de la réponse.
    pub fn serve<D: Disk>(
        &mut self,
        server: &mut Server,
        disk: &mut D,
        call: &Call,
        received: Option<u64>,
    ) -> Words {
        let action = server.decide(call);
        let region = |slots: &[Option<Window>; CLIENTS], slot: usize| {
            slots
                .get(slot)
                .and_then(Option::as_ref)
                .map(|window| window.region)
        };
        match action {
            Action::Attach { slot, caller } => {
                self.release(slot);
                let bytes = received.map_or(0, |handle| self.attach(slot, handle));
                let words = server.attached(slot, caller, bytes);
                if words != [block::STATUS_OK, bytes, 0, 0] {
                    self.release(slot);
                }
                words
            }
            Action::Reply(words) => {
                if let Some(handle) = received {
                    let _ = handle_close(handle);
                }
                words
            }
            Action::Read { slot, span } => block::done(
                region(&self.slots, slot).is_some_and(|window| disk.read(span, &window)),
            ),
            Action::Write { slot, span } => block::done(
                region(&self.slots, slot).is_some_and(|window| disk.write(span, &window)),
            ),
            Action::Flush => block::done(disk.flush()),
            Action::Detach { slot } => {
                self.release(slot);
                block::done(true)
            }
        }
    }
}
