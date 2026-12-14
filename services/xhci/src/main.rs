//! Pilote xHCI de Quartz, service de Basalte : claviers et souris USB du
//! protocole de démarrage, sur les ports racine.
//!
//! ```text
//! caps = [receive, acpi, device-root, dma, irq-root]
//! ```
//!
//! Il cherche les contrôleurs xHCI (classe `0c.03.30`) dans la fenêtre
//! ECAM de la MCFG, [`CONTROLLERS`] au plus, projette les registres de
//! chacun, lui donne [`PAGES`] pages de l'arène DMA et une interruption
//! (MSI-X, sinon MSI, sinon il le relit toutes les 8 ms ; une interruption
//! qui se tait alors que des événements attendent est abandonnée de même).
//! Toute la logique
//! est ailleurs : `quartz-xhci` (contrôleur, énumération), `quartz-usb`
//! (descripteurs, rapports) et `quartz-wire` (file des événements,
//! abonné). Les événements sortent par le protocole des entrées, comme
//! ceux du pilote PS/2.
//!
//! Le pilote n'attend jamais son client : pendant qu'il attend un
//! périphérique (mise en service d'un port), il sert les appels. Sans
//! contrôleur il reste en vie et annonce « rien de présent ». Un
//! contrôleur qui s'arrête sur une erreur finit le processus : son
//! superviseur le relance, et le contrôleur est remis à zéro.
//!
//! Sans IOMMU, le contrôleur peut lire et écrire toute la mémoire
//! physique : la sûreté tient à ce que `quartz-xhci` ne lui donne que des
//! adresses de ses propres pages (prouvé contre un contrôleur simulé qui
//! refuse toute autre adresse).
#![no_std]
#![no_main]

use core::cell::RefCell;

use basalte_manifest::Cap;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CACHE_UNCACHED, Error as SysError, INFO_NOTIFICATION, Rights,
    clock_now, handle_close, interrupt_ack, interrupt_bind, interrupt_create,
    interrupt_msi_message, memory_derive, memory_physical, message_info, notification_bind,
    notification_create, notify, process_exit, receive, reply,
};
use quartz_hid::Transition;
use quartz_pci::{Address, BarKind, ConfigAccess, Function, inspect, scan};
use quartz_rt::device::{Config, Functions, PAGE, Region, Tables, device, ecam};
use quartz_rt::{Buffer, Line, rights, say};
use quartz_wire::Call;
use quartz_wire::input::{self, Outbox, Presence, Served};
use quartz_xhci::{Controller, Error, Event, Host, Note, PAGES, Step};

/// Contrôleurs servis par ce processus, au plus.
const CONTROLLERS: usize = 4;

/// Adresses virtuelles : tables ACPI, page ECAM courante, puis, par
/// contrôleur, ses registres, sa table MSI-X et ses pages DMA.
const TABLES_VA: u64 = 360 << 30;
const CONFIG_VA: u64 = 361 << 30;
const UNIT_VA: u64 = 362 << 30;
const UNIT_STRIDE: u64 = 1 << 30;
const MSIX_AT: u64 = 256 << 20;
const DMA_AT: u64 = 512 << 20;
/// Registres projetés, au plus : 1 Mio.
const BAR_MAX: u64 = 1 << 20;

/// Relecture d'un contrôleur sans interruption.
const POLL_NS: u64 = 8_000_000;
/// Relecture de sûreté d'un contrôleur avec interruption.
const HEARTBEAT_NS: u64 = 500_000_000;
/// Relectures de suite qui trouvent des événements sans interruption
/// avant de ne plus s'y fier.
const SILENT_MAX: u8 = 3;
const MILLISECOND_NS: u64 = 1_000_000;

/// Code de sortie : contrôleur arrêté sur une erreur.
const EXIT_CONTROLLER: u64 = 2;
/// Code de sortie : appel au noyau refusé (pas le code définitif de
/// Basalte, 3 : le superviseur relance).
const EXIT_KERNEL: u64 = 4;

fn fail(why: &[u8], code: u64) -> ! {
    say(b"xhci: FAILED ");
    say(why);
    say(b"\n");
    process_exit(code)
}

fn kernel<T>(result: Result<T, SysError>, why: &[u8]) -> T {
    match result {
        Ok(value) => value,
        Err(_) => fail(why, EXIT_KERNEL),
    }
}

/// L'abonné : sa notification et les bits à y lever.
struct Subscriber {
    notification: u64,
    bits: u64,
}

/// Ce que le service des appels partage avec l'attente du pilote.
struct Shared {
    endpoint: u64,
    buffer: Buffer,
    outbox: Outbox,
    subscriber: Option<Subscriber>,
    /// Bits d'interruption reçus pendant une attente, pas encore servis.
    pending: u64,
}

impl Shared {
    /// Sert un appel : répond toujours, aussitôt.
    fn serve(&mut self, call: &Call) {
        // Une poignée au plus est acceptée par message.
        let received = (call.handles > 0).then(|| self.buffer.received());
        let answer = |words| {
            // Un appelant mort entre-temps n'attend plus de réponse.
            let _ = reply(message_info(0, 0, input::LABEL, false), words);
        };
        match self.outbox.serve(call) {
            Served::Reply(words) => {
                if let Some(handle) = received {
                    let _ = handle_close(handle);
                }
                answer(words);
            }
            Served::Subscribed { reply: words, bits } => {
                if let Some(old) = self.subscriber.take() {
                    let _ = handle_close(old.notification);
                }
                answer(words);
                if let Some(notification) = received {
                    let _ = notify(notification, bits);
                    self.subscriber = Some(Subscriber { notification, bits });
                }
            }
        }
    }

    /// Attend un message jusqu'à `deadline` : sert un appel, retient les
    /// interruptions. Rend faux à l'échéance.
    fn receive(&mut self, deadline: u64) -> bool {
        self.buffer.accept(1);
        match receive(self.endpoint, deadline) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => self.pending |= message.label,
            Ok(message) => {
                let call = Call::from_info(message.label, message.info, message.words);
                self.serve(&call);
            }
            Err(SysError::TimedOut | SysError::WouldBlock) => return false,
            Err(_) => fail(b"receive", EXIT_KERNEL),
        }
        true
    }

    fn wake(&self) {
        if let Some(subscriber) = &self.subscriber {
            let _ = notify(subscriber.notification, subscriber.bits);
        }
    }
}

/// Un contrôleur : ses registres, ses pages DMA.
struct Hardware<'a> {
    registers: Region,
    memory: Region,
    /// Adresse physique de la première page DMA.
    physical: u64,
    shared: &'a RefCell<Shared>,
}

impl Host for Hardware<'_> {
    fn read(&mut self, offset: u32) -> u32 {
        self.registers.read32(u64::from(offset))
    }

    fn write(&mut self, offset: u32, value: u32) {
        self.registers.write32(u64::from(offset), value);
    }

    fn physical(&mut self, page: usize) -> u64 {
        // `quartz-xhci` ne demande que ses pages ; au-delà, l'adresse de la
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
        // Une milliseconde à servir les appels plutôt qu'à tourner à
        // vide : un client n'attend jamais la mise en service d'un port.
        let end = kernel(clock_now(0), b"clock").saturating_add(MILLISECOND_NS);
        loop {
            let more = self.shared.borrow_mut().receive(end);
            if !more || kernel(clock_now(0), b"clock") >= end {
                return;
            }
        }
    }
}

/// Un contrôleur en service.
struct Unit<'a> {
    controller: Controller,
    hardware: Hardware<'a>,
    /// Son interruption et son bit dans la notification, s'il en a une.
    interrupt: Option<(u64, u64)>,
    /// Tours de suite où des événements attendaient sans interruption.
    silent: u8,
}

fn place(line: Line, address: Address) -> Line {
    line.hex(address.bus())
        .text(b":")
        .hex(address.device())
        .text(b".")
        .decimal(u64::from(address.function()))
}

fn reason(error: Error) -> &'static [u8] {
    match error {
        Error::Registers => b"capability registers",
        Error::PageSize => b"no 4 KiB pages",
        Error::Halt => b"does not halt",
        Error::Reset => b"reset never ends",
        Error::Scratchpad(_) => b"too many scratchpad buffers",
        Error::Address => b"32-bit controller, DMA pages above 4 GiB",
        Error::Run => b"does not start",
        Error::Fatal => b"host system error",
    }
}

/// Écrit au journal ce qui arrive à un port.
fn note(note: Note) {
    let port = |port: u8| Line::new().text(b"xhci: port ").decimal(u64::from(port));
    match note {
        Note::Attached {
            port: at,
            keyboard,
            pointer,
        } => port(at).text(match (keyboard, pointer) {
            (true, true) => b": keyboard and mouse",
            (true, false) => b": keyboard",
            _ => b": mouse",
        }),
        Note::Ignored { port: at } => port(at).text(b": ignored, no boot HID interface"),
        Note::Failed { port: at, step } => port(at).text(match step {
            Step::Reset => b": given up (port reset)",
            Step::Room => b": given up (too many input devices)",
            Step::Slot => b": given up (no slot)",
            Step::Address => b": given up (address)",
            Step::Descriptor => b": given up (descriptor)",
            Step::Configuration => b": given up (configuration)",
            Step::Transfer => b": given up (transfer error)",
        }),
        Note::Detached { port: at } => port(at).text(b": detached"),
    }
    .say();
}

/// L'événement du pilote, dans le vocabulaire du protocole.
fn wire(event: Event) -> Option<input::Event> {
    match event {
        Event::Key(key) => Some(input::Event::Key {
            usage: key.usage,
            transition: if key.pressed {
                Transition::Pressed
            } else {
                Transition::Released
            },
        }),
        Event::Pointer(packet) => Some(input::Event::Pointer {
            dx: packet.dx,
            dy: packet.dy,
            // Un rapport HID compte la molette vers l'avant ; le protocole,
            // comme le pilote PS/2, vers l'utilisateur.
            wheel: packet.wheel.saturating_neg(),
            buttons: packet.buttons,
        }),
        Event::Note(what) => {
            note(what);
            None
        }
    }
}

/// Donne au contrôleur une interruption liée à la notification : MSI-X
/// d'abord, MSI sinon. `None` : il sera relu à échéance.
fn interrupt(
    irq_root: u64,
    device_root: u64,
    config: &mut Config,
    function: &Function,
    notification: u64,
    bit: u64,
    msix_va: u64,
) -> Option<(u64, &'static [u8])> {
    if function.msix.is_none() && function.msi.is_none() {
        return None;
    }
    let irq = interrupt_create(irq_root, 0).ok()?;
    let message = interrupt_bind(irq, notification, bit)
        .and_then(|()| interrupt_msi_message(irq))
        .ok();
    let Some((address, data)) = message else {
        let _ = handle_close(irq);
        return None;
    };
    let [a0, a1, a2, a3, a4, a5, a6, a7] = address.to_le_bytes();
    let (low, high) = (
        u32::from_le_bytes([a0, a1, a2, a3]),
        u32::from_le_bytes([a4, a5, a6, a7]),
    );
    let data = u32::try_from(data & 0xFFFF_FFFF).unwrap_or(0);
    if let Some(msix) = function.msix {
        let bar = function
            .bars
            .get(usize::from(msix.table.bar))
            .copied()
            .flatten()?;
        let table = bar.address.checked_add(u64::from(msix.table.offset))?;
        let (entries, at, _) = device(device_root, table, 16, msix_va).ok()?;
        entries.write32(at, low);
        entries.write32(at.saturating_add(4), high);
        entries.write32(at.saturating_add(8), data);
        entries.write32(at.saturating_add(12), 0);
        // Validation (bit 31 du mot de la capacité), masque de fonction
        // (bit 30) levé.
        let offset = u16::from(msix.offset);
        let control = config.read(offset);
        config.write(offset, (control | 1 << 31) & !(1 << 30));
        return Some((irq, b"msi-x"));
    }
    let msi = function.msi?;
    if high != 0 && !msi.address64 {
        let _ = handle_close(irq);
        return None;
    }
    let offset = u16::from(msi.offset);
    config.write(offset.saturating_add(4), low);
    let data_at = if msi.address64 {
        config.write(offset.saturating_add(8), high);
        offset.saturating_add(12)
    } else {
        offset.saturating_add(8)
    };
    // La donnée tient dans les 16 bits bas ; le reste du mot est gardé.
    let kept = config.read(data_at) & 0xFFFF_0000;
    config.write(data_at, kept | data & 0xFFFF);
    // Un seul vecteur (bits 20 à 22 à zéro), validation (bit 16).
    let control = config.read(offset);
    config.write(offset, control & !(7 << 20) | 1 << 16);
    Some((irq, b"msi"))
}

/// Met en service le contrôleur à `address` ; `None`, avec la raison au
/// journal, s'il est refusé.
#[allow(clippy::too_many_arguments)]
fn bring_up<'a>(
    rank: usize,
    address: Address,
    functions: &mut Functions,
    device_root: u64,
    arena: u64,
    irq_root: u64,
    notification: u64,
    shared: &'a RefCell<Shared>,
) -> Option<Unit<'a>> {
    let refuse = |why: &[u8]| {
        place(Line::new().text(b"xhci: controller at "), address)
            .text(b" refused (")
            .text(why)
            .text(b")")
            .say();
    };
    let base = UNIT_VA.saturating_add((rank as u64).saturating_mul(UNIT_STRIDE));
    let mut config = Config(functions.page(address)?);
    let Ok(function) = inspect(&mut config) else {
        refuse(b"configuration space");
        return None;
    };
    let Some(bar) = function
        .bars
        .first()
        .copied()
        .flatten()
        .filter(|bar| bar.kind != BarKind::Io && bar.address != 0)
    else {
        refuse(b"no memory BAR");
        return None;
    };
    // Décodage de la mémoire et maîtrise du bus (bits 1 et 2), ligne
    // d'interruption héritée coupée (bit 10) ; le statut (16 bits hauts,
    // effacés en y écrivant 1) est écrit à zéro.
    let command = config.read(0x04) & 0xFFFF;
    config.write(0x04, command | 0x406);
    let Ok((registers, 0, _)) = device(device_root, bar.address, bar.size.min(BAR_MAX), base)
    else {
        refuse(b"registers not derivable");
        return None;
    };
    let dma = rights(
        Rights::READ
            .union(Rights::WRITE)
            .union(Rights::MAP)
            .union(Rights::DMA),
    );
    let first = (rank as u64).saturating_mul(PAGES as u64);
    let memory = memory_derive(arena, first, PAGES as u64, dma, CACHE_UNCACHED)
        .and_then(|handle| Ok((memory_physical(handle)?, handle)))
        .and_then(|(physical, handle)| {
            let va = base.saturating_add(DMA_AT);
            let region = Region::map(handle, va, PAGES as u64, ACCESS_READ | ACCESS_WRITE)?;
            Ok((region, physical))
        });
    let Ok((memory, physical)) = memory else {
        refuse(b"DMA pages");
        return None;
    };
    let mut hardware = Hardware {
        registers,
        memory,
        physical,
        shared,
    };
    let controller = match Controller::start(&mut hardware) {
        Ok(controller) => controller,
        Err(error) => {
            refuse(reason(error));
            return None;
        }
    };
    let bit = 1 << rank;
    let interrupt = interrupt(
        irq_root,
        device_root,
        &mut config,
        &function,
        notification,
        bit,
        base.saturating_add(MSIX_AT),
    );
    place(Line::new().text(b"xhci: controller at "), address)
        .text(b", ")
        .decimal(u64::from(controller.ports()))
        .text(b" ports, ")
        .text(interrupt.map_or(b"polled" as &[u8], |(_, kind)| kind))
        .say();
    Some(Unit {
        controller,
        hardware,
        interrupt: interrupt.map(|(irq, _)| (irq, bit)),
        silent: 0,
    })
}

#[cfg(feature = "essai-mort")]
mod death {
    //! Pour le scénario de relance : le pilote meurt une fois, à la
    //! première touche F12 enfoncée.

    /// Marque lue par les contrôles d'une archive : ce binaire meurt sur
    /// commande, il n'est pas à livrer.
    #[used]
    static TEST_BUILD: [u8; 35] = *b"QUARTZ-TEST-BUILD: xhci essai-mort\n";

    pub fn check(event: &quartz_xhci::Event, restarts: u64) {
        if let quartz_xhci::Event::Key(key) = event
            && restarts == 0
            && key.usage == 0x45
            && key.pressed
        {
            super::fail(b"killed by the scenario", 7);
        }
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
    let Some(buffer) = (unsafe { Buffer::new(word) }) else {
        fail(b"no message buffer", EXIT_KERNEL)
    };
    buffer.open_log();
    #[cfg(feature = "essai-mort")]
    let restarts = basalte_manifest::StartWord::decode(word).restarts;
    let Some(block) = buffer.start_block() else {
        fail(b"start block", EXIT_KERNEL)
    };
    let handle = |cap, why: &[u8]| match block.handle(cap) {
        Some(handle) => u64::from(handle),
        None => fail(why, EXIT_KERNEL),
    };
    let endpoint = handle(Cap::Receive, b"no receive capability");
    let device_root = handle(Cap::DeviceRoot, b"no device-root capability");
    let arena = handle(Cap::Dma, b"no dma capability");
    let irq_root = handle(Cap::IrqRoot, b"no irq-root capability");
    let acpi = handle(Cap::Acpi, b"no acpi capability");

    let notification = kernel(notification_create(), b"notification");
    // Les interruptions arrivent par le point de réception, avant tout
    // appel en file.
    kernel(notification_bind(notification, endpoint), b"binding");
    let mut outbox = Outbox::new();
    outbox.set_presence(Presence::NONE);
    let shared = RefCell::new(Shared {
        endpoint,
        buffer,
        outbox,
        subscriber: None,
        pending: 0,
    });

    // Les contrôleurs xHCI de la fenêtre ECAM.
    let mut found: [Option<Address>; CONTROLLERS] = [None; CONTROLLERS];
    let mut units: [Option<Unit>; CONTROLLERS] = [const { None }; CONTROLLERS];
    let window = Tables::map(acpi, TABLES_VA)
        .as_ref()
        .and_then(Tables::view)
        .and_then(|mut view| ecam(&mut view));
    match window {
        Some((ecam, first, last)) => {
            let mut functions = Functions::new(device_root, ecam, CONFIG_VA);
            let mut count = 0;
            scan(&mut functions, first, last, &mut |function| {
                let class = function.header.class;
                if (class.base, class.sub, class.interface) == (0x0C, 0x03, 0x30)
                    && let Some(slot) = found.get_mut(count)
                {
                    *slot = Some(function.address);
                    count = count.saturating_add(1);
                }
            });
            for (rank, (address, unit)) in found.iter().zip(&mut units).enumerate() {
                if let Some(address) = address {
                    *unit = bring_up(
                        rank,
                        *address,
                        &mut functions,
                        device_root,
                        arena,
                        irq_root,
                        notification,
                        &shared,
                    );
                }
            }
            functions.release();
        }
        None => say(b"xhci: no PCI configuration window\n"),
    }
    if units.iter().all(Option::is_none) {
        say(b"xhci: no controller, serving no device\n");
    }
    // Vrai d'abord : les ports déjà branchés n'ont levé aucune
    // interruption.
    let mut first = true;
    // Dit une fois au journal : la preuve qu'une interruption arrive, et
    // que ce n'est pas la relecture de sûreté qui sert les événements.
    let mut interrupted = false;
    loop {
        if !core::mem::take(&mut first) {
            let now = kernel(clock_now(0), b"clock");
            let polled = units.iter().flatten().any(|unit| unit.interrupt.is_none());
            let wait = if polled { POLL_NS } else { HEARTBEAT_NS };
            let deadline = if units.iter().any(Option::is_some) {
                now.saturating_add(wait)
            } else {
                u64::MAX
            };
            // À l'échéance comme sur un message, les contrôleurs sont relus.
            let _ = shared.borrow_mut().receive(deadline);
        }
        let mut lines = core::mem::take(&mut shared.borrow_mut().pending);
        let mut queued = false;
        let mut presence = Presence::NONE;
        for unit in units.iter_mut().flatten() {
            let mut events = 0u32;
            let served = unit.controller.poll(&mut unit.hardware, &mut |event| {
                #[cfg(feature = "essai-mort")]
                death::check(&event, restarts);
                events = events.saturating_add(1);
                if let Some(event) = wire(event) {
                    queued |= shared.borrow_mut().outbox.push(event);
                }
            });
            if let Err(error) = served {
                fail(reason(error), EXIT_CONTROLLER);
            }
            let found = unit.controller.presence();
            presence.keyboard |= found.keyboard;
            presence.pointer |= found.pointer;
            // Les bits arrivés pendant la mise en service d'un port sont
            // acquittés avec les autres : le contrôleur vient d'être lu.
            lines |= core::mem::take(&mut shared.borrow_mut().pending);
            let Some((irq, bit)) = unit.interrupt else {
                continue;
            };
            if lines & bit != 0 {
                unit.silent = 0;
                kernel(interrupt_ack(irq), b"interrupt acknowledgement");
            } else if events != 0 {
                // Des événements que nulle interruption n'a annoncés,
                // trouvés à l'échéance ou parce qu'un appel du client a
                // fait relire le contrôleur (un client qui relit souvent
                // ne doit pas cacher une interruption perdue). Une fois
                // peut être une course ; à la troisième de suite,
                // l'interruption de ce contrôleur n'arrive pas : il est
                // relu à échéance.
                unit.silent = unit.silent.saturating_add(1);
                if unit.silent >= SILENT_MAX {
                    say(b"xhci: interrupt silent, polling instead\n");
                    unit.interrupt = None;
                }
            }
        }
        if lines != 0 && !core::mem::replace(&mut interrupted, true) {
            say(b"xhci: interrupts delivered\n");
        }
        let mut state = shared.borrow_mut();
        queued |= state.outbox.set_presence(presence);
        if queued {
            state.wake();
        }
    }
}
