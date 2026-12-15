//! Relais de lecture seule de Quartz, service de Basalte : entre les
//! clients d'un disque et son pilote.
//!
//! ```text
//! caps = [receive, endpoint:nvme, log]
//! ```
//!
//! Le point d'appel du pilote est le droit d'écrire le disque. Ce relais
//! le tient, et sert à ses propres clients le même protocole
//! (`quartz_wire::block`) **sans l'écriture** : c'est son point d'appel
//! qu'un client ordinaire reçoit. Il décide de chaque appel avec un
//! `block::Server` construit en lecture seule, qui refuse d'écrire et de
//! vider avant tout autre examen ; il n'envoie lui-même au pilote que
//! décrire, confier et lire : rien dans ce binaire n'envoie une écriture.
//!
//! Il sert `block::CLIENTS` clients à la fois, chacun avec sa fenêtre. Il
//! tient auprès du pilote une fenêtre à lui, de [`OWN_PAGES`] pages : une
//! lecture y passe, puis est recopiée dans la fenêtre du client. Un pilote
//! relancé a oublié cette fenêtre : le relais la confie de nouveau et
//! rejoue la lecture, une fois.
//!
//! Il transmet aussi au pilote, telles quelles, les demandes d'inventaire
//! (`quartz_wire::inventory`), qui ne font que lire.
#![no_std]
#![no_main]

use basalte_manifest::Cap;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error as SysError, INFO_NOTIFICATION, call, handle_close,
    memory_create, message_info, process_exit, receive, reply,
};
use quartz_rt::block::{BlockLink, Disk, Windows, copy, pieces};
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{Buffer, Line, say};
use quartz_wire::block::{self, CLIENTS, Client, Error, Geometry, Server, Span};
use quartz_wire::inventory::{self, Catalog};
use quartz_wire::{Call, Words};

/// Pages de la fenêtre du relais auprès du pilote : 128 Kio.
const OWN_PAGES: u64 = 32;
const OWN_BYTES: u64 = OWN_PAGES * PAGE;
/// Adresses des projections : la fenêtre du relais, celles des clients.
const OWN_VA: u64 = 368 << 30;
const WINDOWS_VA: u64 = 369 << 30;

/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 4;

fn fail(why: &[u8]) -> ! {
    say(b"disk: FAILED ");
    say(why);
    say(b"\n");
    process_exit(EXIT_KERNEL)
}

/// Le pilote, vu du relais.
struct Upstream {
    endpoint: u64,
    /// La fenêtre du relais : sa mémoire et sa projection.
    memory: u64,
    own: Region,
    /// Le client du pilote, quand la fenêtre lui est confiée.
    client: Option<Client>,
}

impl Upstream {
    /// Décrit le disque et confie la fenêtre du relais au pilote. `None` :
    /// pas de disque, ou le pilote refuse.
    fn connect(&mut self, buffer: &mut Buffer) -> Option<Geometry> {
        self.client = None;
        let mut link = BlockLink {
            endpoint: self.endpoint,
            buffer,
        };
        let mut client = Client::open(&mut link).ok()?;
        client.attach(&mut link, self.memory, OWN_BYTES).ok()?;
        let geometry = client.geometry();
        self.client = Some(client);
        Some(geometry)
    }
}

/// Le disque du relais : le pilote, par la fenêtre du relais.
struct Relay<'a> {
    upstream: &'a mut Upstream,
    buffer: &'a mut Buffer,
    /// Le disque décrit aux clients : un pilote relancé doit rendre le
    /// même.
    geometry: Geometry,
}

impl Relay<'_> {
    /// Fait lire au pilote `blocks` blocs à partir de `lba` dans la
    /// fenêtre du relais. Un pilote qui ne répond plus ou qui a oublié la
    /// fenêtre est retrouvé, et la lecture rejouée, une fois.
    fn fetch(&mut self, lba: u64, blocks: u32) -> bool {
        for _ in 0..2 {
            if let Some(client) = &mut self.upstream.client {
                let mut link = BlockLink {
                    endpoint: self.upstream.endpoint,
                    buffer: self.buffer,
                };
                match client.read(&mut link, lba, u64::from(blocks), 0) {
                    Ok(_) => return true,
                    Err(Error::Link(_) | Error::Refused(block::STATUS_NO_WINDOW)) => {}
                    Err(_) => return false,
                }
            }
            if self.upstream.connect(self.buffer) != Some(self.geometry) {
                self.upstream.client = None;
                return false;
            }
            say(b"disk: driver found again\n");
        }
        false
    }
}

impl Disk for Relay<'_> {
    fn read(&mut self, span: Span, window: &Region) -> bool {
        let block = self.geometry.block_bytes();
        let step = OWN_BYTES
            .checked_div(u64::from(block))
            .and_then(|step| u32::try_from(step).ok())
            .unwrap_or(1);
        for piece in pieces(span, block, step) {
            if !self.fetch(piece.lba, piece.blocks) {
                return false;
            }
            copy(&self.upstream.own, 0, window, piece.at, piece.bytes);
        }
        true
    }

    // Le serveur du relais est en lecture seule : il refuse avant
    // d'arriver ici, et rien dans ce binaire n'envoie une écriture.
    fn write(&mut self, _: Span, _: &Region) -> bool {
        false
    }

    fn flush(&mut self) -> bool {
        false
    }
}

/// Transmet au pilote une demande d'inventaire ; une demande mal faite ou
/// un pilote muet : la réponse d'un catalogue vide.
fn inventory(endpoint: u64, request: &Call) -> Words {
    let empty = Catalog::new().serve(request);
    if request.handles != 0 || request.bytes != 0 {
        return empty;
    }
    call(
        endpoint,
        message_info(0, 0, inventory::LABEL, false),
        request.words,
    )
    .map_or(empty, |answer| answer.words)
}

/// Demande au pilote s'il a un disque : si oui, le serveur du relais naît,
/// en lecture seule.
fn find(server: &mut Option<(Server, Geometry)>, upstream: &mut Upstream, buffer: &mut Buffer) {
    if let Some(geometry) = upstream.connect(buffer) {
        Line::new()
            .text(b"disk: ")
            .decimal(geometry.blocks())
            .text(b" blocks of ")
            .decimal(u64::from(geometry.block_bytes()))
            .text(b" bytes, read-only, ")
            .decimal(CLIENTS as u64)
            .text(b" clients at most")
            .say();
        *server = Some((Server::new(geometry, false), geometry));
    }
}

// Le point d'entrée que `basalte-sys` appelle doit garder son nom, et le
// tampon de messages se prend au mot de départ : ce sont les deux seuls
// `unsafe` du service.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64, _: u64) -> ! {
    // SAFETY: `word` est le mot de départ donné par `init` à ce fil, le
    // fil initial ; aucun autre `Buffer` n'est construit.
    let Some(mut buffer) = (unsafe { Buffer::new(word) }) else {
        fail(b"no message buffer")
    };
    buffer.open_log();
    let Some(start) = buffer.start_block() else {
        fail(b"start block")
    };
    let Some(endpoint) = start.handle(Cap::Receive).map(u64::from) else {
        fail(b"no receive capability")
    };
    // Le point d'appel du pilote : le seul du manifeste.
    let driver = start
        .find(|cap| matches!(cap, Cap::Endpoint(..)))
        .and_then(|grant| grant.handle)
        .map(u64::from);
    let Some(driver) = driver else {
        fail(b"no driver endpoint")
    };
    let Ok(memory) = memory_create(OWN_PAGES) else {
        fail(b"window memory")
    };
    let Ok(own) = Region::map(memory, OWN_VA, OWN_PAGES, ACCESS_READ | ACCESS_WRITE) else {
        fail(b"window mapping")
    };
    let mut upstream = Upstream {
        endpoint: driver,
        memory,
        own,
        client: None,
    };
    let mut windows = Windows::new(WINDOWS_VA);
    // Le serveur naît quand le pilote décrit un disque : au départ, sinon
    // à l'appel d'un client qui le trouve.
    let mut server: Option<(Server, Geometry)> = None;

    find(&mut server, &mut upstream, &mut buffer);
    if server.is_none() {
        say(b"disk: no disk yet\n");
    }
    loop {
        // Une poignée au plus est acceptée par message : la fenêtre.
        buffer.accept(1);
        let message = match receive(endpoint, u64::MAX) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => continue,
            Ok(message) => message,
            Err(SysError::TimedOut | SysError::WouldBlock) => continue,
            Err(_) => fail(b"receive"),
        };
        let request = Call::from_info(message.label, message.info, message.words);
        let received = (request.handles > 0).then(|| buffer.received());
        if server.is_none() && request.label != inventory::LABEL {
            find(&mut server, &mut upstream, &mut buffer);
        }
        let (label, words) = match &mut server {
            _ if request.label == inventory::LABEL => {
                if let Some(handle) = received {
                    let _ = handle_close(handle);
                }
                (inventory::LABEL, inventory(driver, &request))
            }
            Some((server, geometry)) => {
                let mut relay = Relay {
                    upstream: &mut upstream,
                    buffer: &mut buffer,
                    geometry: *geometry,
                };
                (
                    block::LABEL,
                    windows.serve(server, &mut relay, &request, received),
                )
            }
            None => {
                if let Some(handle) = received {
                    let _ = handle_close(handle);
                }
                (block::LABEL, block::status(block::STATUS_DEVICE))
            }
        };
        // Un appelant mort entre-temps n'attend plus de réponse.
        let _ = reply(message_info(0, 0, label, false), words);
    }
}
