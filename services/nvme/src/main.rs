//! Pilote NVMe de Quartz, service de Basalte : le disque d'un contrôleur
//! NVMe, servi par le protocole des blocs (`quartz_wire::block`).
//!
//! ```text
//! caps = [receive, registry:0x010802, log]
//! ```
//!
//! Il ne tient aucune racine du matériel. Il réclame au gestionnaire de
//! périphériques (`quartz_wire::registry`, le droit du manifeste est
//! cette classe exacte) le premier contrôleur NVMe (classe
//! `01.08.02`) et en reçoit la mémoire de ses registres et [`PAGES`] pages
//! de l'arène DMA. Il ne prend pas d'interruption : `quartz-nvme` attend
//! chaque commande en relisant la file des réponses.
//!
//! **Son point d'appel est le droit d'écrire.** Qui le tient peut écrire
//! le disque, si le pilote est construit avec `ecriture` ; un client
//! ordinaire ne le reçoit pas : il reçoit celui du relais de lecture
//! seule (`quartz-diskd`). Sans `ecriture`, ce que le pilote livré est par
//! défaut, il refuse d'écrire et de vider, et le code qui écrit n'est pas
//! dans le binaire.
//!
//! Au départ il écrit au journal ce qu'il a lu, sans rien du contenu : le
//! modèle, la taille, si le bloc 0 porte la signature d'amorce et si le
//! bloc 1 est un en-tête GPT. Sans contrôleur il reste en vie et répond
//! « disque en panne ». Un contrôleur cassé (réponse fausse, silence, état
//! fatal) finit le processus : son superviseur le relance, et le
//! contrôleur est remis à zéro.
//!
//! Sans IOMMU, le contrôleur peut lire et écrire toute la mémoire
//! physique : la sûreté tient à ce que `quartz-nvme` ne lui donne que des
//! adresses de ses propres pages (prouvé contre un contrôleur simulé qui
//! refuse toute autre adresse).
#![no_std]
#![no_main]

use basalte_manifest::Cap;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error as SysError, INFO_NOTIFICATION, handle_close, memory_physical,
    message_info, process_exit, receive, reply, spin_delay,
};
use quartz_nvme::{Controller, Error, Host, Info, PAGE_DATA, PAGES};
use quartz_rt::block::{Disk, Piece, Windows, copy, pieces};
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{
    Buffer, HardwareText, Line, REGISTRY_TIMEOUT_NS, Say, ScreenLink, place, say, unanswered,
    unanswered_line,
};
use quartz_wire::Call;
use quartz_wire::block::{self, Geometry, Server, Span};
use quartz_wire::inventory::{self, Catalog, Section};
use quartz_wire::registry::{self, Claim, What};

/// Classe, sous-classe et interface d'un contrôleur NVMe.
const CLASS_NVME: u32 = 0x01_08_02;
/// Vrai si ce pilote sait écrire.
const WRITABLE: bool = cfg!(feature = "ecriture");

/// Adresses des projections : registres, pages DMA, fenêtres des clients.
const REGISTERS_VA: u64 = 366 << 30;
const DMA_VA: u64 = REGISTERS_VA + (512 << 20);
const WINDOWS_VA: u64 = 367 << 30;
/// Pages des registres projetées, au plus : les sonnettes de deux files
/// tiennent dans les premières.
const REGISTER_PAGES: u64 = 16;
/// L'attente de `quartz-nvme` entre deux lectures de la file des réponses.
const PAUSE_NS: u64 = 100_000;

/// Code de sortie : contrôleur cassé (le superviseur relance).
const EXIT_CONTROLLER: u64 = 2;
/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 4;

fn fail(why: &'static [u8], code: u64) -> ! {
    say(b"nvme: FAILED ");
    say(why);
    say(b"\n");
    process_exit(code)
}

fn kernel<T>(result: Result<T, SysError>, why: &'static [u8]) -> T {
    match result {
        Ok(value) => value,
        Err(_) => fail(why, EXIT_KERNEL),
    }
}

/// Le contrôleur : ses registres, ses pages DMA.
struct Hardware {
    registers: Region,
    memory: Region,
    /// Adresse physique de la première page DMA.
    physical: u64,
}

impl Host for Hardware {
    fn read(&mut self, offset: u32) -> u32 {
        self.registers.read32(u64::from(offset))
    }

    fn write(&mut self, offset: u32, value: u32) {
        self.registers.write32(u64::from(offset), value);
    }

    fn physical(&mut self, page: usize) -> u64 {
        // `quartz-nvme` ne demande que ses pages ; au-delà, l'adresse de la
        // première : jamais une adresse hors du lot.
        let page = if page < PAGES { page as u64 } else { 0 };
        self.physical.saturating_add(page.saturating_mul(PAGE))
    }

    fn load(&mut self, page: usize, offset: usize) -> u32 {
        if offset >= 4096 {
            return 0;
        }
        let at = (page as u64)
            .saturating_mul(PAGE)
            .saturating_add(offset as u64);
        // Hors de la région : tout à un, refusé par la logique.
        self.memory.read32(at)
    }

    fn store(&mut self, page: usize, offset: usize, value: u32) {
        if offset < 4096 {
            let at = (page as u64)
                .saturating_mul(PAGE)
                .saturating_add(offset as u64);
            self.memory.write32(at, value);
        }
    }

    fn pause(&mut self) {
        kernel(spin_delay(PAUSE_NS), b"delay");
    }
}

/// Premier octet des pages de données dans les pages DMA.
const DATA_AT: u64 = PAGE_DATA as u64 * PAGE;

/// Le disque en service.
struct Nvme {
    controller: Controller,
    hardware: Hardware,
    info: Info,
    /// Vrai une fois le pilote relancé : il ne meurt plus sur commande.
    #[cfg(feature = "essai-mort")]
    restarted: bool,
}

impl Nvme {
    /// Les morceaux d'un transfert : chacun tient dans une commande.
    fn pieces(&self, span: Span) -> impl Iterator<Item = Piece> + use<> {
        pieces(span, self.info.block_bytes, self.info.max_blocks)
    }
}

impl Disk for Nvme {
    fn read(&mut self, span: Span, window: &Region) -> bool {
        #[cfg(feature = "essai-mort")]
        death::check(self, span);
        for piece in self.pieces(span) {
            let read = self
                .controller
                .read(&mut self.hardware, piece.lba, piece.blocks);
            if read.is_err() {
                return false;
            }
            copy(
                &self.hardware.memory,
                DATA_AT,
                window,
                piece.at,
                piece.bytes,
            );
        }
        true
    }

    #[cfg(feature = "ecriture")]
    fn write(&mut self, span: Span, window: &Region) -> bool {
        #[cfg(feature = "essai-lent")]
        slow::pause();
        for piece in self.pieces(span) {
            copy(
                window,
                piece.at,
                &self.hardware.memory,
                DATA_AT,
                piece.bytes,
            );
            let written = self
                .controller
                .write(&mut self.hardware, piece.lba, piece.blocks);
            if written.is_err() {
                return false;
            }
        }
        true
    }

    #[cfg(feature = "ecriture")]
    fn flush(&mut self) -> bool {
        self.controller.flush(&mut self.hardware).is_ok()
    }

    // Sans `ecriture`, `block::Server` refuse avant d'arriver ici, et rien
    // dans ce binaire n'écrit.
    #[cfg(not(feature = "ecriture"))]
    fn write(&mut self, _: Span, _: &Region) -> bool {
        false
    }

    #[cfg(not(feature = "ecriture"))]
    fn flush(&mut self) -> bool {
        false
    }
}

fn reason(error: Error) -> &'static [u8] {
    match error {
        Error::Absent => b"no controller behind the registers",
        Error::PageSize => b"no 4 KiB pages",
        Error::CommandSet => b"no NVM command set",
        Error::QueueSize => b"queues too short",
        Error::ResetTimeout => b"does not stop",
        Error::EnableTimeout => b"does not start",
        Error::Fatal => b"fatal status",
        Error::CommandTimeout => b"command unanswered",
        Error::Completion => b"completion of another command",
        Error::Status(_) => b"command refused",
        Error::Namespace => b"no namespace 1",
        Error::Format => b"block format not served",
        Error::Range => b"blocks out of range",
        Error::Broken => b"controller broken",
    }
}

/// Réclame au gestionnaire le premier contrôleur NVMe, ses registres et sa
/// part de l'arène DMA, et le met en service. `None`, avec la raison au
/// journal : pas de disque.
fn bring_up(link: &mut ScreenLink<'_>) -> Option<(Nvme, u16)> {
    let claim: Claim = match registry::claim(link, CLASS_NVME, 0, PAGES as u64) {
        Ok(Some(claim)) => claim,
        Ok(None) => {
            say(b"nvme: no controller, serving no disk\n");
            return None;
        }
        Err(registry::Error::Link(error)) if unanswered(error) => {
            unanswered_line(b"nvme", b"device manager", error, link.buffer.waited_ms())
                .text(b", serving no disk")
                .say();
            return None;
        }
        Err(_) => {
            say(b"nvme: controller not given (claim)\n");
            return None;
        }
    };
    let address = claim.address;
    let refuse = |why: &'static [u8]| {
        place(Line::new().text(b"nvme: controller at "), address)
            .text(b" refused (")
            .text(why)
            .text(b")")
            .say();
    };
    let Ok(registers) = registry::take(link, &claim, What::Registers) else {
        refuse(b"registers not given");
        return None;
    };
    let Ok(dma) = registry::take(link, &claim, What::Dma) else {
        refuse(b"DMA pages not given");
        let _ = handle_close(registers);
        return None;
    };
    let access = ACCESS_READ | ACCESS_WRITE;
    let pages = (claim.registers / PAGE).min(REGISTER_PAGES);
    let registers_handle = registers;
    let Ok(registers) = Region::map(registers, REGISTERS_VA, pages, access) else {
        refuse(b"registers not mapped");
        let _ = handle_close(registers_handle);
        let _ = handle_close(dma);
        return None;
    };
    let memory = memory_physical(dma)
        .and_then(|physical| Ok((Region::map(dma, DMA_VA, PAGES as u64, access)?, physical)));
    let Ok((memory, physical)) = memory else {
        refuse(b"DMA pages not mapped");
        registers.release(registers_handle);
        let _ = handle_close(dma);
        return None;
    };
    let mut hardware = Hardware {
        registers,
        memory,
        physical,
    };
    match Controller::start(&mut hardware) {
        Ok(controller) => {
            let info = *controller.info();
            Some((
                Nvme {
                    controller,
                    hardware,
                    info,
                    #[cfg(feature = "essai-mort")]
                    restarted: false,
                },
                address,
            ))
        }
        Err(error) => {
            refuse(reason(error));
            // Arrêté pour de bon, il ne vise plus ses pages : elles se
            // rendent. Sinon, tout reste au pilote.
            if Controller::stop(&mut hardware) {
                hardware.memory.release(dma);
                hardware.registers.release(registers_handle);
            } else {
                say(b"nvme: refused controller not stopped, its memory kept\n");
            }
            None
        }
    }
}

/// Taille du disque en mébioctets.
fn mebibytes(info: &Info) -> u64 {
    info.blocks.saturating_mul(u64::from(info.block_bytes)) >> 20
}

const ACCESS: &[u8] = if WRITABLE { b"writable" } else { b"read-only" };

/// Écrit au journal ce que le disque est, et ce que ses deux premiers
/// blocs sont, sans rien de leur contenu.
fn describe(nvme: &mut Nvme, address: u16) {
    let info = nvme.info;
    place(Line::new().text(b"nvme: controller at "), address)
        .text(b", ")
        .hardware(HardwareText::model(&info.model))
        .say();
    Line::new()
        .text(b"nvme: ")
        .decimal(info.blocks)
        .text(b" blocks of ")
        .decimal(u64::from(info.block_bytes))
        .text(b" bytes, ")
        .decimal(mebibytes(&info))
        .text(b" MiB, ")
        .text(ACCESS)
        .say();
    let blocks = if info.blocks >= 2 && info.max_blocks >= 2 {
        2
    } else {
        1
    };
    if let Err(error) = nvme.controller.read(&mut nvme.hardware, 0, blocks) {
        Line::new()
            .text(b"nvme: block 0 not read (")
            .text(reason(error))
            .text(b")")
            .say();
        return;
    }
    let word = |at: u64| nvme.hardware.memory.read32(DATA_AT.saturating_add(at));
    // Octets 510 et 511 du bloc 0 : 55 AA.
    let signed = word(508) >> 16 == 0xAA55;
    say(if signed {
        b"nvme: block 0 read, boot signature present\n"
    } else {
        b"nvme: block 0 read, boot signature absent\n"
    });
    // Début du bloc 1 : « EFI PART ».
    let second = u64::from(info.block_bytes);
    let gpt = blocks == 2
        && word(second) == u32::from_le_bytes(*b"EFI ")
        && word(second.saturating_add(4)) == u32::from_le_bytes(*b"PART");
    say(if gpt {
        b"nvme: GPT header present\n"
    } else {
        b"nvme: GPT header absent\n"
    });
}

#[cfg(feature = "essai-mort")]
mod death {
    //! Mort sur commande, pour le scénario de relance.

    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[used]
    static TEST_BUILD: [u8; 35] = *b"QUARTZ-TEST-BUILD: nvme essai-mort\n";

    pub fn check(nvme: &super::Nvme, span: quartz_wire::block::Span) {
        let end = span.lba.saturating_add(u64::from(span.blocks));
        if !nvme.restarted && end == nvme.info.blocks {
            super::fail(b"killed by the scenario", 7);
        }
    }
}

#[cfg(feature = "essai-muet")]
mod silence {
    //! Un pilote muet, pour le scénario de ses relais.

    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[used]
    static TEST_BUILD: [u8; 35] = *b"QUARTZ-TEST-BUILD: nvme essai-muet\n";

    /// Ne reçoit plus aucun appel : ses relais attendent l'échéance. Ne
    /// rend jamais la main ; le type `()` laisse le code d'après se
    /// compiler sans avertissement.
    pub fn mute() {
        quartz_rt::say(b"nvme: mute, by the scenario\n");
        quartz_rt::mute(super::EXIT_KERNEL)
    }
}

#[cfg(feature = "essai-lent")]
mod slow {
    //! Écritures ralenties, pour le scénario du client mort pendant une
    //! écriture.

    use basalte_sys::{clock_now, handle_close, notification_create, wait};

    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[used]
    static TEST_BUILD: [u8; 35] = *b"QUARTZ-TEST-BUILD: nvme essai-lent\n";

    /// Attente avant chaque écriture : 100 ms.
    const PAUSE_NS: u64 = 100_000_000;

    /// Attend [`PAUSE_NS`] sur une notification que rien ne signale.
    pub fn pause() {
        let Ok(notification) = notification_create() else {
            return;
        };
        if let Ok(now) = clock_now(0) {
            let _ = wait(notification, now.saturating_add(PAUSE_NS));
        }
        let _ = handle_close(notification);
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
        fail(b"no message buffer", EXIT_KERNEL)
    };
    buffer.open_log();
    let Some(block) = buffer.start_block() else {
        fail(b"start block", EXIT_KERNEL)
    };
    let Some(endpoint) = block.handle(Cap::Receive).map(u64::from) else {
        fail(b"no receive capability", EXIT_KERNEL)
    };
    // Le point d'appel vers le gestionnaire de périphériques : la seule
    // voie de ce pilote vers le matériel.
    let manager = block
        .find(|cap| matches!(cap, Cap::Registry(..)))
        .and_then(|grant| grant.handle)
        .map(u64::from);
    let Some(manager) = manager else {
        fail(b"no registry capability", EXIT_KERNEL)
    };

    let found = bring_up(&mut ScreenLink {
        endpoint: manager,
        buffer: &mut buffer,
        timeout: Some(REGISTRY_TIMEOUT_NS),
    });
    let mut catalog = Catalog::new();
    let mut disk = found.and_then(|(mut nvme, address)| {
        #[cfg(feature = "essai-mort")]
        {
            nvme.restarted = basalte_manifest::StartWord::decode(word).restarts != 0;
        }
        describe(&mut nvme, address);
        if nvme.controller.broken() {
            fail(b"controller broken", EXIT_CONTROLLER);
        }
        let info = nvme.info;
        let Some(geometry) = Geometry::new(info.block_bytes, info.blocks) else {
            say(b"nvme: disk refused (geometry)\n");
            return None;
        };
        let value = Line::new()
            .hardware(HardwareText::model(&info.model))
            .text(b", ")
            .decimal(mebibytes(&info))
            .text(b" MiB, ")
            .text(ACCESS)
            .text(b", driver quartz-nvmed");
        let _ = catalog.push(
            Section::Storage,
            place(Line::new(), address).bytes(),
            value.bytes(),
        );
        Some((Server::new(geometry, WRITABLE), nvme))
    });
    let mut windows = Windows::new(WINDOWS_VA);
    #[cfg(feature = "essai-muet")]
    silence::mute();

    loop {
        // Une poignée au plus est acceptée par message : la fenêtre.
        buffer.accept(1);
        let message = match receive(endpoint, u64::MAX) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => continue,
            Ok(message) => message,
            Err(SysError::TimedOut | SysError::WouldBlock) => continue,
            Err(_) => fail(b"receive", EXIT_KERNEL),
        };
        let call = Call::from_info(message.label, message.info, message.words);
        let received = (call.handles > 0).then(|| buffer.received());
        // Le même point d'appel sert la ligne du disque à l'inventaire.
        let (label, words) = match &mut disk {
            _ if call.label == inventory::LABEL => {
                if let Some(handle) = received {
                    let _ = handle_close(handle);
                }
                (inventory::LABEL, catalog.serve(&call))
            }
            Some((server, nvme)) => (
                block::LABEL,
                windows.serve(server, nvme, &call, received, b"nvme"),
            ),
            None => {
                if let Some(handle) = received {
                    let _ = handle_close(handle);
                }
                (block::LABEL, block::status(block::STATUS_DEVICE))
            }
        };
        // Un appelant mort entre-temps n'attend plus de réponse.
        let _ = reply(message_info(0, 0, label, false), words);
        if disk
            .as_ref()
            .is_some_and(|(_, nvme)| nvme.controller.broken())
        {
            fail(b"controller broken", EXIT_CONTROLLER);
        }
    }
}
