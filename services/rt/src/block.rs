//! Ce que partagent les services du protocole des blocs
//! (`quartz_wire::block`) : le client ([`BlockLink`]), et le côté service
//! ([`Windows`]), qui tient les fenêtres des clients et fait ce que
//! `block::Server` décide. Le pilote d'un disque et le relais de lecture
//! seule ne diffèrent que par leur [`Disk`].

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error, ObjectType, Rights, clock_now, handle_close,
    handle_duplicate, handle_info, message_info,
};
use quartz_wire::block::{
    self, Action, CLIENTS, Client, Geometry, Server, Span, WINDOW_MAX, WINDOW_MIN,
};
use quartz_wire::{Call, Words};

use crate::device::{PAGE, Region};
use crate::{Buffer, Line, Say as _, rights, unanswered, unanswered_line};

/// Délai d'un appel d'un relais à son pilote de disque : dix secondes.
///
/// Le pilote NVMe attend une commande cinq secondes au plus
/// (`quartz_nvme`, 50 000 pauses de 100 µs) puis tient le contrôleur pour
/// cassé et refuse vite la suite ; un appel du relais, une fenêtre de
/// 128 Kio, tient en une ou deux commandes. Le pilote qui démarre attend
/// le gestionnaire cinq secondes au plus (`REGISTRY_TIMEOUT_NS`). Dix
/// secondes laissent donc répondre un pilote lent ou un disque malade, et
/// bornent l'attente d'un pilote muet.
pub const DRIVER_TIMEOUT_NS: u64 = 10_000_000_000;

/// Client du protocole des blocs.
#[derive(Debug)]
pub struct BlockLink<'a> {
    /// Poignée d'appel vers le service (`endpoint:<service>` du manifeste).
    pub endpoint: u64,
    /// Tampon de messages du fil.
    pub buffer: &'a mut Buffer,
    /// Délai de chaque appel, en ns ([`Buffer::call`]) ; `None` : aucun.
    /// Un service de Quartz en donne toujours un.
    pub timeout: Option<u64>,
}

impl block::Link for BlockLink<'_> {
    type Error = Error;

    fn call(&mut self, label: u32, words: Words, window: Option<u64>) -> Result<Words, Error> {
        let Some(window) = window else {
            return self
                .buffer
                .call(
                    self.endpoint,
                    message_info(0, 0, label, false),
                    words,
                    self.timeout,
                )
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
        let reply = self.buffer.call(
            self.endpoint,
            message_info(0, 1, label, false),
            words,
            self.timeout,
        );
        if reply.is_err() {
            // Tout ou rien : le double n'est pas parti (un appel livré puis
            // échu l'a emporté ; la poignée n'est alors plus à ce
            // processus, et la fermer ne fait rien).
            let _ = handle_close(double);
        }
        reply.map(|reply| reply.words)
    }
}

/// Le protocole des trames confie sa fenêtre de la même façon : le même
/// lien sert.
impl quartz_wire::frames::Link for BlockLink<'_> {
    type Error = Error;

    fn call(&mut self, label: u32, words: Words, window: Option<u64>) -> Result<Words, Error> {
        block::Link::call(self, label, words, window)
    }
}

/// Le pilote d'un disque, vu d'un relais : son point d'appel, et la
/// fenêtre que le relais lui confie. Chaque appel au pilote est à
/// échéance ([`DRIVER_TIMEOUT_NS`]).
#[derive(Debug)]
pub struct Upstream {
    /// Le relais, qui signe ses lignes du journal.
    pub who: &'static [u8],
    /// Poignée d'appel vers le pilote.
    pub endpoint: u64,
    /// La fenêtre du relais : sa mémoire…
    pub memory: u64,
    /// … et sa projection.
    pub own: Region,
    /// Le client du pilote, quand la fenêtre lui est confiée.
    pub client: Option<Client>,
    /// Le silence du pilote est déjà au journal : il n'y est dit qu'une
    /// fois, jusqu'à ce que le pilote réponde de nouveau.
    pub silence_said: bool,
}

impl Upstream {
    /// Décrit le disque et confie la fenêtre du relais au pilote. `None` :
    /// pas de disque, ou le pilote refuse.
    ///
    /// Un pilote muet jusqu'à l'échéance, ou parti pour de bon, est dit au
    /// journal ([`crate::unanswered_line`] : `disk: driver does not answer
    /// after <n> ms`, `disk: driver is gone`), une fois : le relais le
    /// cherche de nouveau à chaque demande de ses clients (un pilote relancé
    /// est retrouvé), mais ne le redit qu'après une réponse.
    pub fn connect(&mut self, buffer: &mut Buffer) -> Option<Geometry> {
        self.client = None;
        let mut link = BlockLink {
            endpoint: self.endpoint,
            buffer,
            timeout: Some(DRIVER_TIMEOUT_NS),
        };
        let (who, said) = (self.who, &mut self.silence_said);
        let mut silent = |error: block::Error<Error>, waited_ms: u64| {
            if let block::Error::Link(error) = error
                && unanswered(error)
                && !*said
            {
                *said = true;
                unanswered_line(who, b"driver", error, waited_ms).say();
            }
        };
        let mut client = match Client::open(&mut link) {
            Ok(client) => client,
            Err(error) => {
                silent(error, link.buffer.waited_ms());
                return None;
            }
        };
        if let Err(error) = client.attach(&mut link, self.memory, self.own.bytes()) {
            silent(error, link.buffer.waited_ms());
            return None;
        }
        *said = false;
        let geometry = client.geometry();
        self.client = Some(client);
        Some(geometry)
    }

    /// Fait faire `operation` au pilote, avec la fenêtre du relais : ce
    /// qu'elle y pose pour le pilote, elle le pose à chaque fois, car
    /// retrouver le pilote peut s'être servi de la fenêtre. Un pilote qui ne répond plus ou
    /// qui a oublié la fenêtre (il a été relancé) est retrouvé par
    /// `recover`, qui dit s'il sert toujours le même disque, et
    /// l'opération est rejouée, une fois.
    pub fn run(
        &mut self,
        buffer: &mut Buffer,
        mut operation: impl FnMut(
            &mut Client,
            &mut BlockLink<'_>,
            &Region,
        ) -> Result<(), block::Error<Error>>,
        mut recover: impl FnMut(&mut Self, &mut Buffer) -> bool,
    ) -> bool {
        for _ in 0..2 {
            if let Some(client) = &mut self.client {
                let mut link = BlockLink {
                    endpoint: self.endpoint,
                    buffer,
                    timeout: Some(DRIVER_TIMEOUT_NS),
                };
                match operation(client, &mut link, &self.own) {
                    Ok(()) => return true,
                    Err(block::Error::Link(_) | block::Error::Refused(block::STATUS_NO_WINDOW)) => {
                    }
                    Err(_) => return false,
                }
            }
            if !recover(self, buffer) {
                self.client = None;
                return false;
            }
        }
        false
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

/// Intervalle des vérifications d'un service qui tient des fenêtres :
/// une seconde.
const SWEEP_NS: u64 = 1_000_000_000;

/// Vrai sauf si le noyau dit vivant le payeur de la mémoire `handle`.
///
/// Il juge la poignée, puis son payeur, avant le droit de la copier et la place
/// d'une copie : ces refus-là disent qu'il vit. Toute autre erreur vaut sa
/// mort : `PeerClosed`, mais aussi `InvalidHandle`, quand l'auteur d'une mémoire
/// dérivée l'a reprise (`memory_revoke`) et que plus rien ne dira la sienne.
/// Le double qui le vérifie est refermé aussitôt.
#[must_use]
pub fn peer_gone(handle: u64) -> bool {
    match handle_duplicate(handle, rights(Rights::READ), 0, 0) {
        Ok(double) => {
            let _ = handle_close(double);
            false
        }
        Err(Error::AccessDenied | Error::TableFull | Error::QuotaExceeded) => false,
        Err(_) => true,
    }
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
            // Un refus du noyau n'est pas traité ici : dette D2
            // (docs/design/dettes.md).
            let _ = window.region.unmap();
            let _ = handle_close(window.handle);
        }
    }

    /// Échéance de l'attente du service : une seconde quand une fenêtre
    /// est tenue, pour s'apercevoir qu'un client est parti sans appeler
    /// ([`Self::sweep`]) ; sinon aucune.
    #[must_use]
    pub fn deadline(&self) -> u64 {
        if self.slots.iter().all(Option::is_none) {
            return u64::MAX;
        }
        clock_now(0).map_or(u64::MAX, |now| now.saturating_add(SWEEP_NS))
    }

    /// Défait la fenêtre de chaque client parti et libère sa place chez
    /// `server`. Un client est parti quand [`peer_gone`] le dit de sa mémoire :
    /// son payeur, le client, est mort (Basalte 0.10.2) ; la projection
    /// faite garde ses pages, mais rien de neuf ne les atteint. Chaque
    /// départ est dit au journal, signé `who`. Rend le nombre de places
    /// libérées.
    pub fn sweep(&mut self, server: &mut Server, who: &'static [u8]) -> usize {
        let mut gone = 0usize;
        for slot in 0..CLIENTS {
            let dead = self
                .slots
                .get(slot)
                .and_then(Option::as_ref)
                .is_some_and(|window| peer_gone(window.handle));
            if dead {
                self.release(slot);
                server.forget(slot);
                gone = gone.saturating_add(1);
                Line::new()
                    .text(who)
                    .text(b": client gone, its window released")
                    .say();
            }
        }
        gone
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
                    let _ = region.unmap();
                }
                let _ = handle_close(handle);
                0
            }
        }
    }

    /// Fait de `call` ce que `server` en décide, sur `disk` ; `received`
    /// est la poignée jointe à l'appel, `who` signe les lignes du journal.
    /// Rend les mots de la réponse.
    pub fn serve<D: Disk>(
        &mut self,
        server: &mut Server,
        disk: &mut D,
        call: &Call,
        received: Option<u64>,
        who: &'static [u8],
    ) -> Words {
        // Une place prise par un client parti n'est pas refusée au
        // suivant.
        if call.label == block::LABEL && call.words.first() == Some(&block::OP_ATTACH) {
            self.sweep(server, who);
        }
        let action = server.decide(call);
        fn region(slots: &[Option<Window>; CLIENTS], slot: usize) -> Option<&Region> {
            slots.get(slot)?.as_ref().map(|window| &window.region)
        }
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
            Action::Read { slot, span } => {
                block::done(region(&self.slots, slot).is_some_and(|window| disk.read(span, window)))
            }
            Action::Write { slot, span } => block::done(
                region(&self.slots, slot).is_some_and(|window| disk.write(span, window)),
            ),
            Action::Flush => block::done(disk.flush()),
            Action::Detach { slot } => {
                self.release(slot);
                block::done(true)
            }
        }
    }
}
