//! Relais d'écriture de Quartz, borné à **une** partition : service de
//! Basalte, entre ses clients et le pilote d'un disque.
//!
//! ```text
//! caps = [receive, endpoint:nvme, log]
//! ```
//!
//! Écrire sur le disque n'existe que par ce relais, et seulement dans la
//! partition d'essai de Silex. Il lit lui-même la table GPT par le pilote
//! (`gres_gpt`, de Grès, qui la tient pour hostile) et n'accorde rien si la
//! table est douteuse ou si la partition du type [`KIND`] **et** de
//! l'identifiant [`UNIQUE`] n'y est pas une fois exactement.
//!
//! Il sert alors à ses clients le protocole des blocs
//! (`quartz_wire::block`) pour un disque qui **est** la partition : le
//! bloc 0 d'un client est le premier bloc de la partition, et le nombre
//! de blocs décrit, celui de la partition. `block::Server` refuse tout
//! appel qui en sort ; chaque morceau envoyé au pilote est traduit par
//! `Partition::absolute`, qui le refuse de nouveau, débordement compris.
//! Le pilote ne reçoit donc jamais une adresse venue d'un client : il ne
//! reçoit que celles que ce relais a calculées dans la partition.
//!
//! Un pilote relancé a oublié la fenêtre du relais : le relais la confie
//! de nouveau, **relit la table**, exige la même partition, et rejoue
//! l'opération, une fois. Si le pilote n'est pas construit pour écrire,
//! la partition est servie en lecture seule.
#![no_std]
#![no_main]

use basalte_manifest::Cap;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error as SysError, INFO_NOTIFICATION, handle_close, memory_create,
    message_info, process_exit, receive, reply,
};
use gres_gpt::{
    self as gpt, Error as TableError, Guid, Partition, ReadError, SectorRead, TABLE_BYTES_MAX,
};
use quartz_rt::block::{BlockLink, DRIVER_TIMEOUT_NS, Disk, Upstream, Windows, copy, pieces};
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{Buffer, Line, Say, say};
use quartz_wire::Call;
use quartz_wire::block::{self, Geometry, Server, Span};

/// Le type « Silex — essai » : 8E0FB31F-03CD-42C8-B7E6-420B8F9DD880.
const KIND: Guid = Guid::from_fields(
    0x8E0F_B31F,
    0x03CD,
    0x42C8,
    [0xB7, 0xE6, 0x42, 0x0B, 0x8F, 0x9D, 0xD8, 0x80],
);
/// L'identifiant de la partition d'essai :
/// 270F876C-8DDC-4754-B653-9728C30EC9F6.
const UNIQUE: Guid = Guid::from_fields(
    0x270F_876C,
    0x8DDC,
    0x4754,
    [0xB6, 0x53, 0x97, 0x28, 0xC3, 0x0E, 0xC9, 0xF6],
);

/// Pages de la fenêtre du relais auprès du pilote : 128 Kio.
const OWN_PAGES: u64 = 32;
const OWN_BYTES: u64 = OWN_PAGES * PAGE;
/// Adresses des projections : la fenêtre du relais, celles des clients.
const OWN_VA: u64 = 372 << 30;
const WINDOWS_VA: u64 = 373 << 30;

/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 4;

fn fail(why: &'static [u8]) -> ! {
    say(b"partition: FAILED ");
    say(why);
    say(b"\n");
    process_exit(EXIT_KERNEL)
}

/// Pourquoi rien n'est accordé.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Refusal {
    /// Le pilote n'a pas de disque, ou ne répond pas.
    NoDisk,
    /// Des blocs que le relais ne lit pas, ou une lecture refusée.
    Unread,
    /// La table n'est pas crue, ou la partition n'y est pas.
    Table(TableError),
}

impl Refusal {
    const fn text(self) -> &'static [u8] {
        match self {
            Self::NoDisk => b"no disk yet",
            Self::Unread => b"table not read",
            Self::Table(TableError::Absent) => b"no test partition in the table",
            Self::Table(TableError::Ambiguous) => b"test partition found twice",
            Self::Table(TableError::Overlap) => b"partitions overlap",
            Self::Table(TableError::Entry) => b"malformed partition entry",
            Self::Table(TableError::Signature) => b"no partition table",
            Self::Table(
                TableError::SectorSize
                | TableError::Short
                | TableError::Header
                | TableError::Bounds
                | TableError::Layout
                | TableError::Table,
            ) => b"partition table not trusted",
        }
    }
}

/// Recopie le début de la fenêtre du relais dans `into`.
fn load(own: &Region, into: &mut [u8]) {
    let mut at = 0u64;
    for chunk in into.chunks_mut(4) {
        let word = own.read32(at).to_le_bytes();
        for (byte, value) in chunk.iter_mut().zip(word) {
            *byte = value;
        }
        at = at.saturating_add(4);
    }
}

/// Ce que le relais a accordé : la partition, sur le disque où il l'a
/// trouvée.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Grant {
    /// Le disque du pilote.
    disk: Geometry,
    partition: Partition,
    /// Vrai si le pilote écrit.
    writable: bool,
}

/// Le disque du pilote, lu secteur par secteur pour `gres_gpt` : un bloc
/// du pilote est un secteur. Chaque lecture passe par la fenêtre du
/// relais, puis est recopiée dans le tampon de la table.
struct Sectors<'a, 'b> {
    disk: Geometry,
    client: &'a mut block::Client,
    link: BlockLink<'b>,
    own: &'a Region,
}

impl SectorRead for Sectors<'_, '_> {
    type Error = ();

    fn sector_size(&self) -> usize {
        usize::try_from(self.disk.block_bytes()).unwrap_or(0)
    }

    fn sector_count(&self) -> u64 {
        self.disk.blocks()
    }

    fn read_sectors(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), ()> {
        // `gres_gpt::read` ne demande que des secteurs entiers, 64 Kio au
        // plus : moins que la fenêtre du relais.
        let sectors = buf.len().checked_div(self.sector_size()).ok_or(())?;
        let sectors = u64::try_from(sectors).map_err(|_| ())?;
        self.client
            .read(&mut self.link, lba, sectors, 0)
            .map_err(|_| ())?;
        load(self.own, buf);
        Ok(())
    }
}

/// Retrouve le pilote, lit la table par lui et y cherche la partition
/// d'essai.
fn locate(upstream: &mut Upstream, buffer: &mut Buffer) -> Result<Grant, Refusal> {
    let disk = upstream.connect(buffer).ok_or(Refusal::NoDisk)?;
    let Upstream {
        endpoint,
        own,
        client: Some(client),
        ..
    } = upstream
    else {
        return Err(Refusal::NoDisk);
    };
    let writable = client.writable();
    let mut sectors = Sectors {
        disk,
        client,
        link: BlockLink {
            endpoint: *endpoint,
            buffer,
            timeout: Some(DRIVER_TIMEOUT_NS),
        },
        own,
    };
    // Toute table que `gres_gpt` lit tient dans ce tampon.
    let mut table = [0u8; TABLE_BYTES_MAX];
    let partition = gpt::read(&mut sectors, &mut table)
        .map_err(|error| match error {
            ReadError::Device(()) => Refusal::Unread,
            ReadError::Gpt(error) => Refusal::Table(error),
        })?
        .find(KIND, UNIQUE)
        .map_err(Refusal::Table)?;
    Ok(Grant {
        disk,
        partition,
        writable,
    })
}

/// Le disque du relais : la partition, par le pilote.
struct Relay<'a> {
    upstream: &'a mut Upstream,
    buffer: &'a mut Buffer,
    grant: Grant,
}

impl Relay<'_> {
    /// Fait faire `operation` au pilote. Un pilote relancé doit rendre le
    /// même disque et la même partition.
    fn pass(
        &mut self,
        operation: impl FnMut(
            &mut block::Client,
            &mut BlockLink<'_>,
            &Region,
        ) -> Result<(), block::Error<SysError>>,
    ) -> bool {
        let grant = self.grant;
        self.upstream
            .run(self.buffer, operation, |upstream, buffer| {
                if locate(upstream, buffer).ok() != Some(grant) {
                    return false;
                }
                say(b"partition: driver found again\n");
                true
            })
    }

    /// Lit ou écrit les blocs de `span`, blocs de la partition, par la
    /// fenêtre du relais.
    fn transfer(&mut self, span: Span, window: &Region, write: bool) -> bool {
        let block = self.grant.disk.block_bytes();
        let step = OWN_BYTES
            .checked_div(u64::from(block))
            .and_then(|step| u32::try_from(step).ok())
            .unwrap_or(1);
        for piece in pieces(span, block, step) {
            let blocks = u64::from(piece.blocks);
            // La seule adresse que le pilote reçoit : calculée ici, dans
            // la partition, ou rien n'est envoyé.
            let Some(lba) = self.grant.partition.absolute(piece.lba, blocks) else {
                return false;
            };
            let sent = self.pass(|client, link, own| {
                if write {
                    // Retrouver le pilote relit la table dans la fenêtre
                    // du relais : les octets à écrire y sont posés à
                    // chaque envoi.
                    copy(window, piece.at, own, 0, piece.bytes);
                    client.write(link, lba, blocks, 0).map(|_| ())
                } else {
                    client.read(link, lba, blocks, 0)?;
                    copy(own, 0, window, piece.at, piece.bytes);
                    Ok(())
                }
            });
            if !sent {
                return false;
            }
        }
        true
    }
}

impl Disk for Relay<'_> {
    fn read(&mut self, span: Span, window: &Region) -> bool {
        self.transfer(span, window, false)
    }

    fn write(&mut self, span: Span, window: &Region) -> bool {
        self.transfer(span, window, true)
    }

    fn flush(&mut self) -> bool {
        self.pass(|client, link, _| client.flush(link))
    }
}

/// Cherche la partition : si elle est accordée, le serveur du relais
/// naît, pour un disque qui est la partition. Un refus est dit une fois.
fn find(
    server: &mut Option<(Server, Grant)>,
    said: &mut Option<Refusal>,
    upstream: &mut Upstream,
    buffer: &mut Buffer,
) {
    let grant = match locate(upstream, buffer) {
        Ok(grant) => grant,
        Err(refusal) => {
            if *said != Some(refusal) {
                Line::new()
                    .text(b"partition: nothing granted, ")
                    .text(refusal.text())
                    .say();
                *said = Some(refusal);
            }
            return;
        }
    };
    let Some(geometry) = Geometry::new(grant.disk.block_bytes(), grant.partition.sectors) else {
        return;
    };
    Line::new()
        .text(b"partition: ")
        .decimal(grant.partition.sectors)
        .text(b" blocks of ")
        .decimal(u64::from(grant.disk.block_bytes()))
        .text(b" bytes from block ")
        .decimal(grant.partition.first)
        .text(if grant.writable {
            b", granted for writing"
        } else {
            b", read-only driver"
        })
        .say();
    *server = Some((Server::new(geometry, grant.writable), grant));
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
        who: b"partition",
        endpoint: driver,
        memory,
        own,
        client: None,
        silence_said: false,
    };
    let mut windows = Windows::new(WINDOWS_VA);
    // Le serveur naît quand la partition est accordée : au départ, sinon
    // à l'appel d'un client qui la trouve.
    let mut server: Option<(Server, Grant)> = None;
    let mut said = None;

    find(&mut server, &mut said, &mut upstream, &mut buffer);
    loop {
        // Une poignée au plus est acceptée par message : la fenêtre.
        buffer.accept(1);
        let message = match receive(endpoint, windows.deadline()) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => continue,
            Ok(message) => message,
            Err(SysError::TimedOut | SysError::WouldBlock) => {
                // Rien depuis une seconde : un client est peut-être parti.
                if let Some((server, _)) = &mut server {
                    windows.sweep(server, b"partition");
                }
                continue;
            }
            Err(_) => fail(b"receive"),
        };
        let request = Call::from_info(message.label, message.info, message.words);
        let received = (request.handles > 0).then(|| buffer.received());
        if server.is_none() {
            find(&mut server, &mut said, &mut upstream, &mut buffer);
        }
        let words = if let Some((server, grant)) = &mut server {
            let mut relay = Relay {
                upstream: &mut upstream,
                buffer: &mut buffer,
                grant: *grant,
            };
            windows.serve(server, &mut relay, &request, received, b"partition")
        } else {
            if let Some(handle) = received {
                let _ = handle_close(handle);
            }
            block::status(block::STATUS_DEVICE)
        };
        // Un appelant mort entre-temps n'attend plus de réponse : sa
        // fenêtre est défaite.
        if reply(message_info(0, 0, block::LABEL, false), words).is_err() {
            say(b"partition: caller gone before its answer\n");
            if let Some((server, _)) = &mut server {
                windows.sweep(server, b"partition");
            }
        }
    }
}
