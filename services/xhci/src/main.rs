//! Pilote xHCI de Quartz, service de Basalte : claviers et souris USB du
//! protocole de démarrage, sur les ports racine.
//!
//! ```text
//! caps = [receive, registry:0x0c0330, log]
//! ```
//!
//! Il ne tient aucune racine du matériel. Il réclame au gestionnaire de
//! périphériques (`quartz_wire::registry`, le droit du manifeste est
//! cette classe exacte) les contrôleurs xHCI (classe `0c.03.30`),
//! [`CONTROLLERS`] au plus, et reçoit pour chacun la mémoire de ses
//! registres, [`PAGES`] pages de l'arène DMA et une interruption déjà
//! programmée (MSI-X, sinon MSI ; sans interruption il relit le contrôleur
//! toutes les 10 ms ; une interruption qui se tait alors que des événements
//! attendent est abandonnée de même). Il ne voit ni un espace de
//! configuration PCI, ni un autre contrôleur.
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
    ACCESS_READ, ACCESS_WRITE, Error as SysError, INFO_NOTIFICATION, clock_now, handle_close,
    interrupt_ack, interrupt_bind, memory_physical, message_info, notification_bind,
    notification_create, notify, process_exit, receive, reply, spin_delay,
};
use quartz_hid::Transition;
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{
    Buffer, Line, REGISTRY_TIMEOUT_NS, Say, ScreenLink, place, say, unanswered, unanswered_line,
};
use quartz_wire::Call;
use quartz_wire::input::{self, Outbox, Presence, Served};
use quartz_wire::inventory::{self, Catalog, Section};
use quartz_wire::registry::{self, Claim, Interrupt, What};
use quartz_xhci::roster::{Roster, State};
use quartz_xhci::{Controller, Error, Event, Host, Identity, Note, PAGES, Step};

/// Contrôleurs servis par ce processus, au plus.
const CONTROLLERS: usize = 4;

/// Classe PCI d'un contrôleur xHCI : bus série, USB, interface xHCI.
const CLASS_XHCI: u32 = 0x0C_03_30;

/// Adresses virtuelles, par contrôleur : ses registres, puis ses pages
/// DMA.
const UNIT_VA: u64 = 362 << 30;
const UNIT_STRIDE: u64 = 1 << 30;
const DMA_AT: u64 = 512 << 20;

/// Relecture d'un contrôleur sans interruption : ce que durait de fait celle
/// de 8 ms avant les échéances fines de Basalte 0.39.0.
const POLL_NS: u64 = 10_000_000;
/// Relecture de sûreté d'un contrôleur avec interruption.
const HEARTBEAT_NS: u64 = 500_000_000;
/// Délai après la mise en marche avant de dire ce qui est branché : un
/// port alimenté met jusqu'à 100 ms à voir un périphérique, et celui-ci
/// autant à être prêt.
const SETTLE_NS: u64 = 300_000_000;
/// Relectures de suite qui trouvent des événements sans interruption
/// avant de ne plus s'y fier.
const SILENT_MAX: u8 = 3;
const MILLISECOND_NS: u64 = 1_000_000;

/// Code de sortie : contrôleur arrêté sur une erreur.
const EXIT_CONTROLLER: u64 = 2;
/// Code de sortie : appel au noyau refusé (pas le code définitif de
/// Basalte, 3 : le superviseur relance).
const EXIT_KERNEL: u64 = 4;

fn fail(why: &'static [u8], code: u64) -> ! {
    say(b"xhci: FAILED ");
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
    /// Ce qui est branché, pour l'inventaire : refait à chaque changement.
    catalog: Catalog,
}

impl Shared {
    /// Sert un appel : répond toujours, aussitôt.
    fn serve(&mut self, call: &Call) {
        // Une poignée au plus est acceptée par message.
        let received = (call.handles > 0).then(|| self.buffer.received());
        // Le même point d'appel sert l'inventaire de ce qui est branché.
        if call.label == inventory::LABEL {
            if let Some(handle) = received {
                let _ = handle_close(handle);
            }
            let _ = reply(
                message_info(0, 0, inventory::LABEL, false),
                self.catalog.serve(call),
            );
            return;
        }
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
        // Une milliseconde : d'abord les appels déjà en file, servis sans
        // attendre (un client n'attend jamais la mise en service d'un
        // port), puis une attente courte et juste. Attendre un message
        // jusqu'à une échéance d'une milliseconde en prenait près de dix,
        // et une souris mettait plus d'une seconde à paraître.
        while self.shared.borrow_mut().receive(0) {}
        kernel(spin_delay(MILLISECOND_NS), b"delay");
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
    /// Son adresse PCI, pour le journal et l'inventaire.
    address: u16,
    /// Ce qui est branché sur ses ports.
    roster: Roster,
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

fn hex16(line: Line, value: u16) -> Line {
    let [high, low] = value.to_be_bytes();
    line.hex(high).hex(low)
}

/// « vvvv:pppp class cc » : qui est un périphérique.
fn name(line: Line, identity: Identity) -> Line {
    hex16(hex16(line, identity.vendor).text(b":"), identity.product)
        .text(b" class ")
        .hex(identity.class)
}

/// Refait le catalogue de ce qui est branché : une ligne par périphérique,
/// « bb:dd.f port N » puis qui il est, ce qu'il sert et qui le sert.
fn list(catalog: &mut Catalog, units: &[Option<Unit>]) {
    catalog.clear();
    for unit in units.iter().flatten() {
        for entry in unit.roster.entries() {
            let label = place(Line::new(), unit.address)
                .text(b" port ")
                .decimal(u64::from(entry.port));
            let value = match entry.identity {
                Some(identity) => name(Line::new(), identity),
                None => Line::new().text(b"unknown"),
            };
            let value = value.text(match entry.state {
                State::Seen => b"" as &[u8],
                State::Served {
                    keyboard: true,
                    pointer: true,
                } => b", keyboard and mouse, driver quartz-xhcid",
                State::Served { keyboard: true, .. } => b", keyboard, driver quartz-xhcid",
                State::Served { .. } => b", mouse, driver quartz-xhcid",
                State::Ignored => b", no driver",
                State::Failed => b", given up",
            });
            // Un catalogue plein ne prend plus rien : la suite manque.
            let _ = catalog.push(Section::Usb, label.bytes(), value.bytes());
        }
    }
}

/// Écrit au journal ce qui arrive à un port du contrôleur à `address`.
fn note(address: u16, note: Note) {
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
        // Le seul message qui nomme le contrôleur : c'est lui qui dit, sur
        // une machine qui en a plusieurs, où est le périphérique.
        Note::Identified { port: at, identity } => place(
            name(port(at).text(b": device "), identity).text(b" at "),
            address,
        ),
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
        Note::Gone { port: at } => port(at).text(b": gone"),
    }
    .say();
}

/// L'événement du pilote, dans le vocabulaire du protocole.
fn wire(address: u16, event: Event) -> Option<input::Event> {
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
            note(address, what);
            None
        }
    }
}

/// Ce que le gestionnaire de périphériques a confié pour un contrôleur.
struct Given {
    claim: Claim,
    registers: u64,
    dma: u64,
    interrupt: Option<u64>,
}

/// Réclame au gestionnaire le contrôleur xHCI de rang `index` : ses
/// registres, sa part de l'arène DMA, son interruption. `Err(())` : il n'y
/// en a pas à ce rang ; `Ok(None)`, avec la raison au journal : il y en a
/// un, qui n'a pas été confié.
fn obtain(link: &mut ScreenLink<'_>, index: u64) -> Result<Option<Given>, ()> {
    let refuse = |why: &'static [u8]| {
        Line::new()
            .text(b"xhci: controller ")
            .decimal(index)
            .text(b" not given (")
            .text(why)
            .text(b")")
            .say();
    };
    let claim = match registry::claim(link, CLASS_XHCI, index, PAGES as u64) {
        Ok(Some(claim)) => claim,
        Ok(None) => return Err(()),
        // Plus personne à qui demander le suivant.
        Err(registry::Error::Link(error)) if unanswered(error) => {
            unanswered_line(b"xhci", b"device manager", error, link.buffer.waited_ms()).say();
            return Err(());
        }
        Err(_) => {
            refuse(b"claim");
            return Ok(None);
        }
    };
    let Ok(registers) = registry::take(link, &claim, What::Registers) else {
        refuse(b"registers");
        return Ok(None);
    };
    let Ok(dma) = registry::take(link, &claim, What::Dma) else {
        refuse(b"DMA pages");
        let _ = handle_close(registers);
        return Ok(None);
    };
    // Sans interruption confiée, le contrôleur est relu à échéance.
    let interrupt = match claim.interrupt {
        Interrupt::Polled => None,
        Interrupt::Msi | Interrupt::MsiX => registry::take(link, &claim, What::Interrupt).ok(),
    };
    Ok(Some(Given {
        claim,
        registers,
        dma,
        interrupt,
    }))
}

/// Met en service le contrôleur confié ; `None`, avec la raison au
/// journal, s'il est refusé.
fn bring_up<'a>(
    rank: usize,
    given: &Given,
    notification: u64,
    shared: &'a RefCell<Shared>,
) -> Option<Unit<'a>> {
    let address = given.claim.address;
    let refuse = |why: &'static [u8]| {
        place(Line::new().text(b"xhci: controller at "), address)
            .text(b" refused (")
            .text(why)
            .text(b")")
            .say();
    };
    let base = UNIT_VA.saturating_add((rank as u64).saturating_mul(UNIT_STRIDE));
    let access = ACCESS_READ | ACCESS_WRITE;
    let Ok(registers) = Region::map(given.registers, base, given.claim.registers / PAGE, access)
    else {
        refuse(b"registers not mapped");
        return None;
    };
    let memory = memory_physical(given.dma).and_then(|physical| {
        let va = base.saturating_add(DMA_AT);
        Ok((Region::map(given.dma, va, PAGES as u64, access)?, physical))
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
    // L'interruption est déjà programmée par le gestionnaire : il reste à
    // la lier à la notification.
    let interrupt = given
        .interrupt
        .filter(|irq| interrupt_bind(*irq, notification, bit).is_ok());
    let kind: &[u8] = match (interrupt, given.claim.interrupt) {
        (Some(_), Interrupt::MsiX) => b"msi-x",
        (Some(_), Interrupt::Msi) => b"msi",
        _ => b"polled",
    };
    place(Line::new().text(b"xhci: controller at "), address)
        .text(b", ")
        .decimal(u64::from(controller.ports()))
        .text(b" ports, ")
        .text(kind)
        .say();
    Some(Unit {
        controller,
        hardware,
        interrupt: interrupt.map(|irq| (irq, bit)),
        silent: 0,
        address,
        roster: Roster::new(),
    })
}

/// Arrête et remet à zéro chaque contrôleur avant que le pilote ne
/// meure : sa mémoire DMA meurt avec lui, et Basalte (0.33.0) retire alors
/// la fonction de l'IOMMU ; un contrôleur encore en marche y lirait ses
/// anneaux, un contrôleur seulement arrêté pourrait y achever un
/// transfert, accès bloqués. Le pilote relancé le remet en marche.
fn halt_all(units: &mut [Option<Unit<'_>>]) {
    for unit in units.iter_mut().flatten() {
        if !unit.controller.halt(&mut unit.hardware) {
            say(b"xhci: controller did not halt or reset\n");
        }
    }
}

#[cfg(feature = "essai-mort")]
mod death {
    //! Pour le scénario de relance : le pilote meurt une fois, à la
    //! première touche F12 enfoncée.

    /// Marque lue par les contrôles d'une archive : ce binaire meurt sur
    /// commande, il n'est pas à livrer.
    #[used]
    static TEST_BUILD: [u8; 35] = *b"QUARTZ-TEST-BUILD: xhci essai-mort\n";

    /// Vrai si le pilote doit mourir maintenant.
    pub const fn check(event: &quartz_xhci::Event, restarts: u64) -> bool {
        matches!(event, quartz_xhci::Event::Key(key)
            if restarts == 0 && key.usage == 0x45 && key.pressed)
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
    #[cfg(feature = "essai-mort")]
    let restarts = basalte_manifest::StartWord::decode(word).restarts;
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

    // Les contrôleurs xHCI que le gestionnaire confie à ce pilote.
    let mut given: [Option<Given>; CONTROLLERS] = [const { None }; CONTROLLERS];
    {
        let mut link = ScreenLink {
            endpoint: manager,
            buffer: &mut buffer,
            timeout: Some(REGISTRY_TIMEOUT_NS),
        };
        for (index, slot) in (0u64..).zip(&mut given) {
            match obtain(&mut link, index) {
                Ok(found) => *slot = found,
                Err(()) => break,
            }
        }
    }

    let notification = kernel(notification_create(), b"notification");
    // Les interruptions arrivent par le point de réception, avant tout
    // appel en file.
    kernel(notification_bind(notification, endpoint), b"binding");
    // Aucune présence n'est annoncée avant la fin de la première passe :
    // un abonné qui n'a rien reçu sait qu'il ne sait pas encore.
    let outbox = Outbox::new();
    let shared = RefCell::new(Shared {
        endpoint,
        buffer,
        outbox,
        subscriber: None,
        pending: 0,
        catalog: Catalog::new(),
    });

    let mut units: [Option<Unit>; CONTROLLERS] = [const { None }; CONTROLLERS];
    for (rank, (given, unit)) in given.iter().zip(&mut units).enumerate() {
        if let Some(given) = given {
            *unit = bring_up(rank, given, notification, &shared);
        }
    }
    // La première passe est finie quand les ports déjà branchés ont été
    // mis en service : sans contrôleur, tout de suite.
    let mut settled = units.iter().all(Option::is_none);
    if settled {
        say(b"xhci: no controller, serving no device\n");
    }
    let started = kernel(clock_now(0), b"clock");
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
            let wait = if polled || !settled {
                POLL_NS
            } else {
                HEARTBEAT_NS
            };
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
        let mut busy = false;
        // Vrai quand la liste de ce qui est branché a changé.
        let mut listed = false;
        // La raison et le code d'une mort à venir : les contrôleurs sont
        // arrêtés avant (voir `halt_all`).
        let mut fatal: Option<(&[u8], u64)> = None;
        for unit in units.iter_mut().flatten() {
            let mut events = 0u32;
            let served = unit.controller.poll(&mut unit.hardware, &mut |event| {
                #[cfg(feature = "essai-mort")]
                if death::check(&event, restarts) {
                    fatal = Some((b"killed by the scenario", 7));
                }
                events = events.saturating_add(1);
                if let Event::Note(what) = event {
                    listed |= unit.roster.apply(what);
                }
                if let Some(event) = wire(unit.address, event) {
                    queued |= shared.borrow_mut().outbox.push(event);
                }
            });
            if let Err(error) = served {
                fatal = Some((reason(error), EXIT_CONTROLLER));
            }
            if fatal.is_some() {
                break;
            }
            busy |= events != 0;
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
        if let Some((why, code)) = fatal {
            halt_all(&mut units);
            fail(why, code);
        }
        if lines != 0 && !core::mem::replace(&mut interrupted, true) {
            say(b"xhci: interrupts delivered\n");
        }
        // Un tour sans événement, une fois passé le délai qu'un port met à
        // voir ce qui y est branché : la première passe est finie.
        if !settled && !busy && kernel(clock_now(0), b"clock") >= started.saturating_add(SETTLE_NS)
        {
            settled = true;
        }
        let mut state = shared.borrow_mut();
        if listed {
            list(&mut state.catalog, &units);
        }
        if settled {
            queued |= state.outbox.set_presence(presence);
        }
        if queued {
            state.wake();
        }
    }
}
