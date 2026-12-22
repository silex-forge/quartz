//! Contrôleur hôte xHCI, logique pure : mise en service, anneaux de
//! commandes, d'événements et de transferts, énumération des ports
//! racine, périphériques HID du protocole de démarrage (xHCI 1.2).
//!
//! Le pilote réalise [`Host`] : les registres du contrôleur, un lot fixe
//! de pages de mémoire DMA ([`PAGES`]) et une attente d'une milliseconde.
//! [`Controller::start`] met le contrôleur en marche, [`Controller::poll`]
//! sert ses événements : rapports des claviers et des souris rendus en
//! [`Event`], ports branchés ou débranchés.
//!
//! Le contrôleur et les périphériques sont **hostiles**. Garanties,
//! vérifiées par les campagnes de `tests/` :
//!
//! - aucune panique, et un travail borné par appel : chaque attente a un
//!   nombre fini de tours, un événement n'est lu qu'une fois ;
//! - toute adresse donnée au contrôleur est celle d'une des [`PAGES`]
//!   pages ; tout numéro de page ou décalage demandé à [`Host`] est dans
//!   le lot ;
//! - un numéro d'emplacement, de point de terminaison ou une longueur lus
//!   dans un événement sont vérifiés contre ce que le pilote a lui-même
//!   établi avant de servir.
//!
//! Limites : ports racine seulement (pas de concentrateur), protocole de
//! démarrage seulement, [`DEVICES`] périphériques d'entrée à la fois ;
//! un point de terminaison en erreur fait abandonner son périphérique
//! jusqu'à ce qu'il soit rebranché.
#![no_std]
#![forbid(unsafe_code)]

use quartz_usb::boot::{Key, Keyboard, Pointer, mouse};
use quartz_usb::descriptor::{
    BootInterface, BootKind, CONFIG_MAX, DEVICE_BYTES, INTERFACES, configuration, identity,
    max_packet0, total_length,
};

pub mod roster;

pub use quartz_usb::descriptor::Identity;
use quartz_usb::request::Setup;

/// Ce que le pilote donne à la logique.
pub trait Host {
    /// Registre de 32 bits à `offset` dans le BAR du contrôleur ; tout à
    /// un hors du BAR.
    fn read(&mut self, offset: u32) -> u32;
    /// Écrit le registre de 32 bits à `offset` ; rien hors du BAR.
    fn write(&mut self, offset: u32, value: u32);
    /// Adresse physique de la page DMA `page` (inférieure à [`PAGES`]).
    fn physical(&mut self, page: usize) -> u64;
    /// Mot de 32 bits à `offset` (multiple de 4, inférieur à 4096) de la
    /// page DMA `page`.
    fn load(&mut self, page: usize, offset: usize) -> u32;
    /// Écrit ce mot.
    fn store(&mut self, page: usize, offset: usize, value: u32);
    /// Attend une milliseconde environ.
    fn pause(&mut self);
}

/// Périphériques d'entrée servis à la fois, au plus.
pub const DEVICES: usize = 8;
/// Tampons de travail que le contrôleur peut exiger, au plus.
pub const SCRATCH_MAX: usize = 256;
/// Pages DMA du pilote.
pub const PAGES: usize = PAGE_SCRATCH + SCRATCH_MAX;

const PAGE_BYTES: usize = 4096;
const PAGE_DCBAA: usize = 0;
const PAGE_COMMANDS: usize = 1;
const PAGE_EVENTS: usize = 2;
const PAGE_ERST: usize = 3;
const PAGE_SCRATCH_ARRAY: usize = 4;
const PAGE_DEVICES: usize = 5;
/// Pages d'un périphérique : contexte d'entrée, contexte de sortie,
/// anneau de contrôle, un anneau par interface, données.
const DEVICE_PAGES: usize = 4 + INTERFACES;
const PAGE_SCRATCH: usize = PAGE_DEVICES + DEVICES * DEVICE_PAGES;
const SLOT_INPUT: usize = 0;
const SLOT_OUTPUT: usize = 1;
const SLOT_CONTROL: usize = 2;
const SLOT_RINGS: usize = 3;
const SLOT_DATA: usize = 3 + INTERFACES;
/// Où les rapports d'interruption arrivent dans la page de données.
const REPORT_AT: usize = 2048;
const REPORT_BYTES: usize = 64;

/// TRB par page d'anneau ; le dernier d'un anneau de commandes ou de
/// transferts est le lien vers le premier.
const TRBS: usize = PAGE_BYTES / 16;
const LINK: usize = TRBS - 1;
/// Taille du segment d'événements, telle qu'écrite dans sa table.
const EVENT_TRBS: u32 = 256;
const _: () = assert!(TRBS == 256);

const TRB_NORMAL: u32 = 1 << 10;
const TRB_SETUP: u32 = 2 << 10;
const TRB_DATA: u32 = 3 << 10;
const TRB_STATUS: u32 = 4 << 10;
const TRB_LINK: u32 = 6 << 10;
const TRB_ENABLE_SLOT: u32 = 9 << 10;
const TRB_DISABLE_SLOT: u32 = 10 << 10;
const TRB_ADDRESS_DEVICE: u32 = 11 << 10;
const TRB_CONFIGURE_ENDPOINT: u32 = 12 << 10;
const TRB_EVALUATE_CONTEXT: u32 = 13 << 10;
const EVENT_TRANSFER: u32 = 32;
const EVENT_COMMAND: u32 = 33;
const EVENT_PORT: u32 = 34;
const TRB_CYCLE: u32 = 1;
const TRB_TOGGLE: u32 = 1 << 1;
const TRB_ISP: u32 = 1 << 2;
const TRB_IOC: u32 = 1 << 5;
const TRB_IDT: u32 = 1 << 6;
const TRB_IN: u32 = 1 << 16;
const CODE_SUCCESS: u32 = 1;
const CODE_SHORT: u32 = 13;

// Registres d'exploitation, relatifs à leur base.
// `USBCMD` est le premier, au décalage 0.
const USBSTS: u32 = 0x04;
const PAGESIZE: u32 = 0x08;
const CRCR: u32 = 0x18;
const DCBAAP: u32 = 0x30;
const CONFIG: u32 = 0x38;
const PORTS: u32 = 0x400;
const CMD_RUN: u32 = 1;
const CMD_RESET: u32 = 1 << 1;
const CMD_INTE: u32 = 1 << 2;
const STS_HALTED: u32 = 1;
const STS_HSE: u32 = 1 << 2;
const STS_EINT: u32 = 1 << 3;
const STS_PCD: u32 = 1 << 4;
const STS_CNR: u32 = 1 << 11;
const STS_HCE: u32 = 1 << 12;
const PORT_CCS: u32 = 1;
const PORT_PED: u32 = 1 << 1;
const PORT_PR: u32 = 1 << 4;
const PORT_PP: u32 = 1 << 9;
const PORT_PRC: u32 = 1 << 21;
/// Bits d'état qu'une écriture doit rendre tels quels : alimentation,
/// témoins, réveils. Tout autre bit écrit à 1 agit (`PED` à 1 coupe le
/// port).
const PORT_KEEP: u32 = PORT_PP | 3 << 14 | 7 << 25;
/// Bits de changement, effacés en y écrivant 1.
const PORT_CHANGES: u32 = 0x7F << 17;
// Interrupteur 0, relatif à la base des registres d'exécution.
const IMAN: u32 = 0x20;
const IMOD: u32 = 0x24;
const ERSTSZ: u32 = 0x28;
const ERSTBA: u32 = 0x30;
const ERDP: u32 = 0x38;
const IMAN_PENDING: u32 = 1;
const IMAN_ENABLE: u32 = 1 << 1;
const ERDP_BUSY: u64 = 1 << 3;

/// Tours d'attente, d'une milliseconde chacun.
const WAIT_HALT: u32 = 50;
const WAIT_RESET: u32 = 1000;
const WAIT_FIRMWARE: u32 = 1000;
const WAIT_COMMAND: u32 = 1000;
const WAIT_PORT_RESET: u32 = 200;
/// Tours d'attente avant de toucher un port qui vient d'être branché.
const DEBOUNCE: u32 = 100;
const RECOVERY: u32 = 10;

/// Pourquoi le contrôleur est refusé : le pilote finit, son superviseur
/// le relance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Les registres de capacité ne décrivent pas un contrôleur.
    Registers,
    /// Il ne sait pas travailler en pages de 4 Kio.
    PageSize,
    /// Il ne s'arrête pas.
    Halt,
    /// Il ne finit pas sa remise à zéro.
    Reset,
    /// Il exige plus de tampons de travail que [`SCRATCH_MAX`].
    Scratchpad(u32),
    /// Il n'adresse que 32 bits et une page DMA est au-delà.
    Address,
    /// Il ne démarre pas.
    Run,
    /// Il annonce une erreur du système hôte ou une erreur interne.
    Fatal,
}

/// Étape de l'énumération où un périphérique a été abandonné.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Le port ne s'active pas après sa remise à zéro.
    Reset,
    /// Plus de place pour un périphérique de plus.
    Room,
    /// Pas d'emplacement donné par le contrôleur.
    Slot,
    /// Adresse refusée.
    Address,
    /// Descripteur illisible.
    Descriptor,
    /// Configuration refusée.
    Configuration,
    /// Un transfert a échoué en service.
    Transfer,
}

/// Ce qui arrive à un port, pour le journal du pilote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// Un périphérique d'entrée est en service.
    Attached {
        /// Port racine, à partir de 1.
        port: u8,
        /// Il a un clavier de démarrage.
        keyboard: bool,
        /// Il a une souris de démarrage.
        pointer: bool,
    },
    /// Qui est le périphérique branché : dit avant ce qu'il en advient,
    /// quand il le donne.
    Identified {
        /// Port racine.
        port: u8,
        /// Fabricant, produit, classe.
        identity: Identity,
    },
    /// Un périphérique sans interface de démarrage : laissé là.
    Ignored {
        /// Port racine.
        port: u8,
    },
    /// Un périphérique abandonné.
    Failed {
        /// Port racine.
        port: u8,
        /// Où.
        step: Step,
    },
    /// Un périphérique d'entrée retiré.
    Detached {
        /// Port racine.
        port: u8,
    },
    /// Un périphérique laissé là ou abandonné a quitté son port.
    Gone {
        /// Port racine.
        port: u8,
    },
}

/// Ce que le pilote reçoit de [`Controller::poll`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Une touche change d'état.
    Key(Key),
    /// Un paquet de souris.
    Pointer(Pointer),
    /// Un port a changé : à écrire au journal, la présence a pu changer.
    Note(Note),
}

/// Ce que le contrôleur sert en ce moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Presence {
    /// Au moins un clavier.
    pub keyboard: bool,
    /// Au moins une souris.
    pub pointer: bool,
}

type Trb = [u32; 4];

const fn split(value: u64) -> (u32, u32) {
    let [b0, b1, b2, b3, b4, b5, b6, b7] = value.to_le_bytes();
    (
        u32::from_le_bytes([b0, b1, b2, b3]),
        u32::from_le_bytes([b4, b5, b6, b7]),
    )
}

fn zero(host: &mut impl Host, page: usize) {
    for offset in (0..PAGE_BYTES).step_by(4) {
        host.store(page, offset, 0);
    }
}

fn store64(host: &mut impl Host, page: usize, offset: usize, value: u64) {
    let (low, high) = split(value);
    host.store(page, offset, low);
    host.store(page, offset.saturating_add(4), high);
}

fn write64(host: &mut impl Host, offset: u32, value: u64) {
    let (low, high) = split(value);
    host.write(offset, low);
    host.write(offset.saturating_add(4), high);
}

/// Anneau producteur (commandes, transferts) : une page, lien au bout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ring {
    page: usize,
    enqueue: usize,
    cycle: bool,
}

impl Ring {
    fn new(host: &mut impl Host, page: usize) -> Self {
        zero(host, page);
        Self {
            page,
            enqueue: 0,
            cycle: true,
        }
    }

    /// Range un TRB et rend son adresse. Le mot de contrôle, écrit en
    /// dernier, le donne au contrôleur.
    fn push(&mut self, host: &mut impl Host, [p0, p1, status, control]: Trb) -> u64 {
        let at = self.enqueue.saturating_mul(16);
        let cycle = u32::from(self.cycle);
        host.store(self.page, at, p0);
        host.store(self.page, at.saturating_add(4), p1);
        host.store(self.page, at.saturating_add(8), status);
        host.store(
            self.page,
            at.saturating_add(12),
            control & !TRB_CYCLE | cycle,
        );
        let base = host.physical(self.page);
        self.enqueue = self.enqueue.saturating_add(1);
        if self.enqueue >= LINK {
            let link = LINK.saturating_mul(16);
            store64(host, self.page, link, base);
            host.store(self.page, link.saturating_add(8), 0);
            host.store(
                self.page,
                link.saturating_add(12),
                TRB_LINK | TRB_TOGGLE | cycle,
            );
            self.cycle = !self.cycle;
            self.enqueue = 0;
        }
        base.saturating_add(at as u64)
    }
}

/// Un point de terminaison d'interruption en service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Endpoint {
    /// Indice de contexte : `2 × numéro + 1` pour un point entrant.
    dci: u32,
    kind: BootKind,
    ring: Ring,
    /// Octets demandés par transfert.
    length: u32,
    /// Boutons tenus au dernier paquet.
    buttons: u8,
}

/// Un périphérique d'entrée en service.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Device {
    slot: u32,
    port: u8,
    endpoints: [Option<Endpoint>; INTERFACES],
    keyboard: Keyboard,
    /// Un transfert a échoué : à retirer au prochain passage des ports.
    failed: bool,
}

/// Ce qu'une attente guette.
#[derive(Clone, Copy)]
enum Want {
    /// La fin de la commande rangée à cette adresse.
    Command(u64),
    /// La fin d'un transfert de contrôle de cet emplacement.
    Control(u32),
}

/// Le contrôleur en marche.
#[derive(Debug)]
pub struct Controller {
    operational: u32,
    runtime: u32,
    doorbells: u32,
    ports: u8,
    slots: u32,
    /// Taille d'un contexte : 32 ou 64 octets.
    context: usize,
    commands: Ring,
    dequeue: usize,
    cycle: bool,
    devices: [Option<Device>; DEVICES],
    /// Ports dont le périphérique est laissé ou abandonné jusqu'à son
    /// retrait : un bit par port.
    passed: [u64; 4],
    /// Les ports sont à relire.
    rescan: bool,
}

impl Controller {
    /// Met le contrôleur en marche : le reprend au micrologiciel, l'arrête,
    /// le remet à zéro, lui donne ses tables et ses anneaux dans les pages
    /// DMA, le démarre avec l'interrupteur 0 et alimente ses ports.
    ///
    /// # Errors
    ///
    /// [`Error`] : le contrôleur est laissé arrêté ou tel quel.
    pub fn start(host: &mut impl Host) -> Result<Self, Error> {
        let capability = host.read(0x00);
        let (hcs1, hcs2, hcc1) = (host.read(0x04), host.read(0x08), host.read(0x10));
        let length = capability & 0xFF;
        if capability == u32::MAX || length < 0x20 || length & 3 != 0 {
            return Err(Error::Registers);
        }
        let doorbells = host.read(0x14) & !3;
        let runtime = host.read(0x18) & !0x1F;
        let (slots, ports) = ((hcs1 & 0xFF).min(32), hcs1 >> 24);
        let ports = u8::try_from(ports).unwrap_or(0);
        if slots == 0 || ports == 0 || doorbells == 0 || runtime == 0 {
            return Err(Error::Registers);
        }
        firmware_handoff(host, (hcc1 >> 16) << 2);

        let operational = length;
        let status = operational.saturating_add(USBSTS);
        let command = host.read(operational);
        host.write(operational, command & !CMD_RUN);
        if !wait_for(host, WAIT_HALT, |host| host.read(status) & STS_HALTED != 0) {
            return Err(Error::Halt);
        }
        host.write(operational, CMD_RESET);
        host.pause();
        let done = |host: &mut _| {
            Host::read(host, operational) & CMD_RESET == 0
                && Host::read(host, status) & STS_CNR == 0
        };
        if !wait_for(host, WAIT_RESET, done) {
            return Err(Error::Reset);
        }
        if host.read(operational.saturating_add(PAGESIZE)) & 1 == 0 {
            return Err(Error::PageSize);
        }
        let scratch = (hcs2 >> 21 & 0x1F) << 5 | hcs2 >> 27;
        let buffers = usize::try_from(scratch).unwrap_or(usize::MAX);
        if buffers > SCRATCH_MAX {
            return Err(Error::Scratchpad(scratch));
        }
        if hcc1 & 1 == 0 && (0..PAGES).any(|page| host.physical(page) >> 32 != 0) {
            return Err(Error::Address);
        }

        for page in [PAGE_DCBAA, PAGE_EVENTS, PAGE_ERST, PAGE_SCRATCH_ARRAY] {
            zero(host, page);
        }
        for buffer in 0..buffers {
            let page = PAGE_SCRATCH.saturating_add(buffer);
            zero(host, page);
            let address = host.physical(page);
            store64(host, PAGE_SCRATCH_ARRAY, buffer.saturating_mul(8), address);
        }
        if buffers != 0 {
            let array = host.physical(PAGE_SCRATCH_ARRAY);
            store64(host, PAGE_DCBAA, 0, array);
        }
        let commands = Ring::new(host, PAGE_COMMANDS);
        host.write(operational.saturating_add(CONFIG), slots);
        let dcbaa = host.physical(PAGE_DCBAA);
        write64(host, operational.saturating_add(DCBAAP), dcbaa);
        let ring = host.physical(PAGE_COMMANDS);
        write64(host, operational.saturating_add(CRCR), ring | 1);

        // Interrupteur 0 : un segment d'événements d'une page.
        let events = host.physical(PAGE_EVENTS);
        store64(host, PAGE_ERST, 0, events);
        host.store(PAGE_ERST, 8, EVENT_TRBS);
        host.write(runtime.saturating_add(ERSTSZ), 1);
        write64(host, runtime.saturating_add(ERDP), events);
        let table = host.physical(PAGE_ERST);
        write64(host, runtime.saturating_add(ERSTBA), table);
        // Une interruption par milliseconde au plus (unités de 250 ns).
        host.write(runtime.saturating_add(IMOD), 4000);
        host.write(runtime.saturating_add(IMAN), IMAN_ENABLE | IMAN_PENDING);
        host.write(operational, CMD_RUN | CMD_INTE);
        if !wait_for(host, WAIT_HALT, |host| host.read(status) & STS_HALTED == 0) {
            return Err(Error::Run);
        }

        let controller = Self {
            operational,
            runtime,
            doorbells,
            ports,
            slots,
            context: if hcc1 & 4 == 0 { 32 } else { 64 },
            commands,
            dequeue: 0,
            cycle: true,
            devices: [const { None }; DEVICES],
            passed: [0; 4],
            rescan: true,
        };
        for port in 1..=ports {
            let at = controller.port(port);
            let state = host.read(at);
            if state & PORT_PP == 0 {
                host.write(at, state & PORT_KEEP | PORT_PP);
            }
        }
        Ok(controller)
    }

    /// Ports racine du contrôleur.
    #[must_use]
    pub const fn ports(&self) -> u8 {
        self.ports
    }

    /// Arrête le contrôleur (`R/S` à zéro), attend qu'il se dise arrêté,
    /// puis le remet à zéro : plus d'anneau ni d'emplacement, rien qu'un
    /// périphérique réveillé puisse lui faire écrire en mémoire (un
    /// contrôleur seulement arrêté peut encore achever un transfert). À
    /// faire avant de rendre sa mémoire DMA, en mourant. Vrai s'il s'est
    /// arrêté et remis à zéro dans les délais.
    pub fn halt(&self, host: &mut impl Host) -> bool {
        let operational = self.operational;
        let status = operational.saturating_add(USBSTS);
        let command = host.read(operational);
        host.write(operational, command & !CMD_RUN);
        if !wait_for(host, WAIT_HALT, |host| host.read(status) & STS_HALTED != 0) {
            return false;
        }
        host.write(operational, CMD_RESET);
        host.pause();
        wait_for(host, WAIT_RESET, |host| {
            host.read(operational) & CMD_RESET == 0 && host.read(status) & STS_CNR == 0
        })
    }

    /// Ce que le contrôleur sert en ce moment.
    #[must_use]
    pub fn presence(&self) -> Presence {
        let mut presence = Presence::default();
        for endpoint in self
            .devices
            .iter()
            .flatten()
            .filter(|device| !device.failed)
            .flat_map(|device| device.endpoints.iter().flatten())
        {
            match endpoint.kind {
                BootKind::Keyboard => presence.keyboard = true,
                BootKind::Mouse => presence.pointer = true,
            }
        }
        presence
    }

    /// Sert le contrôleur : lit les événements en attente (rapports rendus
    /// à `sink`, transferts relancés), puis, si un port a changé, met en
    /// service ce qui a été branché et retire ce qui a été débranché. À
    /// appeler à chaque interruption, et de temps en temps sans elle.
    ///
    /// La mise en service d'un périphérique attend ses réponses ici même,
    /// par [`Host::pause`] : quelques dizaines de millisecondes par
    /// périphérique branché, bornées.
    ///
    /// # Errors
    ///
    /// [`Error::Fatal`] : le contrôleur s'est arrêté sur une erreur.
    pub fn poll(
        &mut self,
        host: &mut impl Host,
        sink: &mut impl FnMut(Event),
    ) -> Result<(), Error> {
        let at = self.operational.saturating_add(USBSTS);
        let status = host.read(at);
        if status == u32::MAX || status & (STS_HSE | STS_HCE) != 0 {
            return Err(Error::Fatal);
        }
        // Acquittement avant la lecture : un événement arrivé pendant
        // qu'on lit relève l'interruption.
        host.write(at, status & (STS_EINT | STS_PCD));
        host.write(
            self.runtime.saturating_add(IMAN),
            IMAN_ENABLE | IMAN_PENDING,
        );
        self.drain(host, sink, None);
        // Deux passages au plus : la mise en service d'un port lève elle-
        // même des changements de port.
        for _ in 0..2 {
            if !core::mem::take(&mut self.rescan) {
                break;
            }
            self.scan_ports(host, sink);
        }
        Ok(())
    }

    fn port(&self, port: u8) -> u32 {
        let index = u32::from(port).saturating_sub(1);
        self.operational
            .saturating_add(PORTS)
            .saturating_add(index.saturating_mul(0x10))
    }

    fn doorbell(&self, host: &mut impl Host, slot: u32, target: u32) {
        host.write(
            self.doorbells.saturating_add(slot.saturating_mul(4)),
            target,
        );
    }

    /// Lit un événement, s'il y en a un.
    fn take(&mut self, host: &mut impl Host) -> Option<Trb> {
        let at = self.dequeue.saturating_mul(16);
        let control = host.load(PAGE_EVENTS, at.saturating_add(12));
        if (control & TRB_CYCLE != 0) != self.cycle {
            return None;
        }
        let trb = [
            host.load(PAGE_EVENTS, at),
            host.load(PAGE_EVENTS, at.saturating_add(4)),
            host.load(PAGE_EVENTS, at.saturating_add(8)),
            control,
        ];
        self.dequeue = self.dequeue.saturating_add(1);
        if self.dequeue >= TRBS {
            self.dequeue = 0;
            self.cycle = !self.cycle;
        }
        Some(trb)
    }

    /// Lit les événements en attente, une page au plus, et dit au
    /// contrôleur jusqu'où. Sert ceux qui n'attendent personne ; rend
    /// celui que `want` guette, s'il vient.
    fn drain(
        &mut self,
        host: &mut impl Host,
        sink: &mut impl FnMut(Event),
        want: Option<Want>,
    ) -> Option<Trb> {
        let mut found = None;
        for _ in 0..TRBS {
            let Some(trb) = self.take(host) else {
                break;
            };
            let [p0, p1, _, control] = trb;
            let kind = control >> 10 & 0x3F;
            let (slot, endpoint) = (control >> 24, control >> 16 & 0x1F);
            let wanted = match want {
                Some(Want::Command(address)) => kind == EVENT_COMMAND && (p0, p1) == split(address),
                Some(Want::Control(of)) => kind == EVENT_TRANSFER && slot == of && endpoint == 1,
                None => false,
            };
            if wanted {
                found = Some(trb);
                break;
            }
            match kind {
                EVENT_PORT => self.rescan = true,
                EVENT_TRANSFER => self.report(host, sink, trb),
                _ => {}
            }
        }
        let at = host
            .physical(PAGE_EVENTS)
            .saturating_add(self.dequeue.saturating_mul(16) as u64);
        write64(host, self.runtime.saturating_add(ERDP), at | ERDP_BUSY);
        found
    }

    /// Attend l'événement que `want` guette : `WAIT_COMMAND` tours au
    /// plus, dont cinq au plus à lire des événements étrangers (un
    /// contrôleur qui en déverse sans fin ne retient pas le pilote).
    fn wait(
        &mut self,
        host: &mut impl Host,
        sink: &mut impl FnMut(Event),
        want: Want,
    ) -> Option<Trb> {
        // Tours qui ont lu des événements sans trouver le bon.
        let mut busy = 0u32;
        for _ in 0..WAIT_COMMAND {
            let before = (self.dequeue, self.cycle);
            if let Some(trb) = self.drain(host, sink, Some(want)) {
                return Some(trb);
            }
            if (self.dequeue, self.cycle) == before {
                host.pause();
            } else {
                busy = busy.saturating_add(1);
                if busy > 4 {
                    return None;
                }
            }
        }
        None
    }

    /// Lance une commande et attend sa fin ; rend l'emplacement que le
    /// contrôleur nomme, si elle a réussi.
    fn command(
        &mut self,
        host: &mut impl Host,
        sink: &mut impl FnMut(Event),
        trb: Trb,
    ) -> Option<u32> {
        let address = self.commands.push(host, trb);
        self.doorbell(host, 0, 0);
        let [_, _, status, control] = self.wait(host, sink, Want::Command(address))?;
        (status >> 24 == CODE_SUCCESS).then_some(control >> 24)
    }

    /// Un rapport est arrivé sur un point de terminaison d'interruption :
    /// le rend, et relance le transfert. Un emplacement ou un point de
    /// terminaison que le pilote n'a pas établi est ignoré.
    fn report(&mut self, host: &mut impl Host, sink: &mut impl FnMut(Event), trb: Trb) {
        let [_, _, status, control] = trb;
        let (slot, dci) = (control >> 24, control >> 16 & 0x1F);
        let bell = self.doorbells.saturating_add(slot.saturating_mul(4));
        let Some((index, device)) = self
            .devices
            .iter_mut()
            .enumerate()
            .filter_map(|(index, device)| Some((index, device.as_mut()?)))
            .find(|(_, device)| device.slot == slot && !device.failed)
        else {
            return;
        };
        let Device {
            endpoints,
            keyboard,
            failed,
            ..
        } = device;
        let Some((rank, endpoint)) = endpoints
            .iter_mut()
            .enumerate()
            .filter_map(|(rank, endpoint)| Some((rank, endpoint.as_mut()?)))
            .find(|(_, endpoint)| endpoint.dci == dci)
        else {
            return;
        };
        let code = status >> 24;
        if code != CODE_SUCCESS && code != CODE_SHORT {
            // Point de terminaison arrêté : le périphérique est retiré au
            // prochain passage des ports.
            *failed = true;
            self.rescan = true;
            return;
        }
        let left = status & 0x00FF_FFFF;
        let length = usize::try_from(endpoint.length.saturating_sub(left))
            .unwrap_or(0)
            .min(REPORT_BYTES);
        let data = device_page(index, SLOT_DATA);
        let at = REPORT_AT.saturating_add(rank.saturating_mul(REPORT_BYTES));
        let bytes: [u8; REPORT_BYTES] = load_bytes(host, data, at);
        let bytes = bytes.get(..length).unwrap_or(&[]);
        match endpoint.kind {
            BootKind::Keyboard => keyboard.report(bytes, &mut |key| sink(Event::Key(key))),
            BootKind::Mouse => {
                if let Some(packet) = mouse(bytes)
                    && (packet.dx != 0
                        || packet.dy != 0
                        || packet.wheel != 0
                        || packet.buttons != endpoint.buttons)
                {
                    endpoint.buttons = packet.buttons;
                    sink(Event::Pointer(packet));
                }
            }
        }
        arm(host, endpoint, data, at);
        host.write(bell, dci);
    }

    fn passed(&mut self, port: u8) -> Option<(&mut u64, u64)> {
        let word = self.passed.get_mut(usize::from(port >> 6))?;
        Some((word, 1 << (port & 63)))
    }

    /// Relit chaque port : acquitte ses changements, retire le
    /// périphérique débranché, rebranché ou en erreur, met en service
    /// celui qui vient d'arriver.
    fn scan_ports(&mut self, host: &mut impl Host, sink: &mut impl FnMut(Event)) {
        const PORT_CSC: u32 = 1 << 17;
        for port in 1..=self.ports {
            let at = self.port(port);
            let state = host.read(at);
            if state == u32::MAX {
                continue;
            }
            if state & PORT_CHANGES != 0 {
                host.write(at, state & PORT_KEEP | state & PORT_CHANGES);
            }
            let connected = state & PORT_CCS != 0;
            let replugged = state & PORT_CSC != 0;
            let held = self
                .devices
                .iter()
                .position(|device| device.as_ref().is_some_and(|device| device.port == port));
            if let Some(index) = held {
                let failed = self
                    .devices
                    .get(index)
                    .and_then(Option::as_ref)
                    .is_some_and(|device| device.failed);
                if connected && !replugged && !failed {
                    continue;
                }
                self.detach(host, sink, index);
                if failed {
                    sink(Event::Note(Note::Failed {
                        port,
                        step: Step::Transfer,
                    }));
                    if let Some((word, bit)) = self.passed(port) {
                        *word |= bit;
                    }
                }
            }
            if (!connected || replugged)
                && let Some((word, bit)) = self.passed(port)
            {
                // Un périphérique laissé là ou abandonné s'en va aussi.
                let left = *word & bit != 0;
                *word &= !bit;
                if left {
                    sink(Event::Note(Note::Gone { port }));
                }
            }
            if !connected
                || self
                    .passed(port)
                    .is_some_and(|(word, bit)| *word & bit != 0)
            {
                continue;
            }
            let note = match self.attach(host, sink, port) {
                Ok(note) => note,
                Err(step) => Note::Failed { port, step },
            };
            if !matches!(note, Note::Attached { .. })
                && let Some((word, bit)) = self.passed(port)
            {
                *word |= bit;
            }
            sink(Event::Note(note));
        }
    }

    /// Retire un périphérique : relâche ce qu'il tenait, rend son
    /// emplacement.
    fn detach(&mut self, host: &mut impl Host, sink: &mut impl FnMut(Event), index: usize) {
        let Some(mut device) = self.devices.get_mut(index).and_then(Option::take) else {
            return;
        };
        device
            .keyboard
            .release_all(&mut |key| sink(Event::Key(key)));
        if device
            .endpoints
            .iter()
            .flatten()
            .any(|endpoint| endpoint.buttons != 0)
        {
            sink(Event::Pointer(Pointer {
                dx: 0,
                dy: 0,
                wheel: 0,
                buttons: 0,
            }));
        }
        self.release(host, sink, device.slot);
        sink(Event::Note(Note::Detached { port: device.port }));
    }

    /// Rend un emplacement au contrôleur.
    fn release(&mut self, host: &mut impl Host, sink: &mut impl FnMut(Event), slot: u32) {
        let _ = self.command(host, sink, [0, 0, 0, TRB_DISABLE_SLOT | slot << 24]);
        if let Ok(slot) = usize::try_from(slot)
            && slot <= 32
        {
            store64(host, PAGE_DCBAA, slot.saturating_mul(8), 0);
        }
    }

    /// Met en service le périphérique branché sur `port`.
    fn attach(
        &mut self,
        host: &mut impl Host,
        sink: &mut impl FnMut(Event),
        port: u8,
    ) -> Result<Note, Step> {
        let at = self.port(port);
        // Une prise qu'on enfonce rebondit : le port doit rester branché
        // 100 ms avant qu'on y touche (USB 2.0, 7.1.7.3).
        for _ in 0..DEBOUNCE {
            host.pause();
        }
        let mut state = host.read(at);
        if state == u32::MAX || state & PORT_CCS == 0 {
            return Err(Step::Reset);
        }
        if state & PORT_PED == 0 {
            // Port USB 2 : il ne s'active qu'après une remise à zéro.
            host.write(at, state & PORT_KEEP | PORT_PR);
            wait_for(host, WAIT_PORT_RESET, |host| host.read(at) & PORT_PRC != 0);
            state = host.read(at);
            host.write(at, state & PORT_KEEP | state & PORT_CHANGES);
            if state == u32::MAX || state & PORT_PED == 0 || state & PORT_CCS == 0 {
                return Err(Step::Reset);
            }
        }
        for _ in 0..RECOVERY {
            host.pause();
        }
        let speed = state >> 10 & 0xF;
        let index = self
            .devices
            .iter()
            .position(Option::is_none)
            .ok_or(Step::Room)?;
        let slots = self.slots;
        let slot = self
            .command(host, sink, [0, 0, 0, TRB_ENABLE_SLOT])
            .filter(|slot| (1..=slots).contains(slot))
            .ok_or(Step::Slot)?;
        match self.configure(host, sink, index, slot, port, speed) {
            Ok(Some(device)) => {
                let kinds = |kind| {
                    device
                        .endpoints
                        .iter()
                        .flatten()
                        .any(|endpoint| endpoint.kind == kind)
                };
                let note = Note::Attached {
                    port,
                    keyboard: kinds(BootKind::Keyboard),
                    pointer: kinds(BootKind::Mouse),
                };
                if let Some(place) = self.devices.get_mut(index) {
                    *place = Some(device);
                }
                Ok(note)
            }
            Ok(None) => {
                self.release(host, sink, slot);
                Ok(Note::Ignored { port })
            }
            Err(step) => {
                self.release(host, sink, slot);
                Err(step)
            }
        }
    }

    /// Écrit le contexte d'emplacement du contexte d'entrée.
    fn slot_context(&self, host: &mut impl Host, input: usize, speed: u32, port: u8, last: u32) {
        let at = self.context;
        host.store(input, at, speed << 20 | last << 27);
        host.store(input, at.saturating_add(4), u32::from(port) << 16);
    }

    /// Écrit le contexte du point de terminaison `dci` du contexte
    /// d'entrée.
    fn endpoint_context(
        &self,
        host: &mut impl Host,
        input: usize,
        dci: u32,
        [interval, kind, packet, average]: [u32; 4],
        ring: &Ring,
    ) {
        let index = usize::try_from(dci).unwrap_or(0).saturating_add(1);
        let at = self.context.saturating_mul(index);
        let dequeue = host.physical(ring.page);
        host.store(input, at, interval << 16);
        // Trois essais par transaction.
        host.store(
            input,
            at.saturating_add(4),
            3 << 1 | kind << 3 | packet << 16,
        );
        store64(host, input, at.saturating_add(8), dequeue | 1);
        host.store(input, at.saturating_add(16), average);
    }

    /// Adresse le périphérique, lit sa configuration, et, s'il a une
    /// interface de démarrage, la met en service. `Ok(None)` : rien pour
    /// ce pilote.
    fn configure(
        &mut self,
        host: &mut impl Host,
        sink: &mut impl FnMut(Event),
        index: usize,
        slot: u32,
        port: u8,
        speed: u32,
    ) -> Result<Option<Device>, Step> {
        const ENDPOINT_CONTROL: u32 = 4;
        const ENDPOINT_INTERRUPT_IN: u32 = 7;
        const SPEED_FULL: u32 = 1;
        let input = device_page(index, SLOT_INPUT);
        let output = device_page(index, SLOT_OUTPUT);
        let data = device_page(index, SLOT_DATA);
        for page in [input, output, data] {
            zero(host, page);
        }
        let mut control = Ring::new(host, device_page(index, SLOT_CONTROL));
        let contexts = host.physical(output);
        let entry = usize::try_from(slot).unwrap_or(0).saturating_mul(8);
        store64(host, PAGE_DCBAA, entry, contexts);
        let (input0, input1) = split(host.physical(input));

        // Paquets de contrôle : 8 octets en basse et pleine vitesse, 64 en
        // haute, 512 au-delà.
        let packet = match speed {
            1 | 2 => 8,
            3 => 64,
            _ => 512,
        };
        host.store(input, 4, 0b11);
        self.slot_context(host, input, speed, port, 1);
        self.endpoint_context(host, input, 1, [0, ENDPOINT_CONTROL, packet, 8], &control);
        self.command(
            host,
            sink,
            [input0, input1, 0, TRB_ADDRESS_DEVICE | slot << 24],
        )
        .ok_or(Step::Address)?;
        for _ in 0..2 {
            host.pause();
        }
        if speed == SPEED_FULL {
            // Un périphérique à pleine vitesse choisit sa taille de paquet.
            self.control(
                host,
                sink,
                slot,
                &mut control,
                data,
                Setup::get_device_descriptor(8),
            )
            .ok_or(Step::Descriptor)?;
            let head: [u8; 8] = load_bytes(host, data, 0);
            let real = u32::from(max_packet0(&head).ok_or(Step::Descriptor)?);
            if real != packet {
                host.store(input, 4, 0b10);
                self.endpoint_context(host, input, 1, [0, ENDPOINT_CONTROL, real, 8], &control);
                self.command(
                    host,
                    sink,
                    [input0, input1, 0, TRB_EVALUATE_CONTEXT | slot << 24],
                )
                .ok_or(Step::Address)?;
            }
        }

        // Qui il est, pour le journal et l'inventaire. La page de données
        // est vidée à la mise en service, et chaque transfert entrant vide
        // d'abord les octets qu'il demande : une réponse courte ne laisse
        // pas lire ceux d'un autre périphérique (deux gardes, dont chacune
        // suffit : un mutant de l'une seule ne se voit pas).
        self.control(
            host,
            sink,
            slot,
            &mut control,
            data,
            Setup::get_device_descriptor(18),
        )
        .ok_or(Step::Descriptor)?;
        let whole: [u8; DEVICE_BYTES] = load_bytes(host, data, 0);
        if let Some(identity) = identity(&whole) {
            sink(Event::Note(Note::Identified { port, identity }));
        }

        self.control(
            host,
            sink,
            slot,
            &mut control,
            data,
            Setup::get_configuration_descriptor(9),
        )
        .ok_or(Step::Descriptor)?;
        let head: [u8; 12] = load_bytes(host, data, 0);
        let total = total_length(&head).ok_or(Step::Descriptor)?;
        let length = total.min(u16::try_from(CONFIG_MAX).unwrap_or(u16::MAX));
        self.control(
            host,
            sink,
            slot,
            &mut control,
            data,
            Setup::get_configuration_descriptor(length),
        )
        .ok_or(Step::Descriptor)?;
        let bytes: [u8; CONFIG_MAX] = load_bytes(host, data, 0);
        let found = bytes
            .get(..usize::from(length))
            .and_then(|bytes| configuration(bytes).ok())
            .ok_or(Step::Descriptor)?;
        if found.interfaces().next().is_none() {
            return Ok(None);
        }
        self.control(
            host,
            sink,
            slot,
            &mut control,
            data,
            Setup::set_configuration(found.value),
        )
        .ok_or(Step::Configuration)?;

        let mut endpoints: [Option<Endpoint>; INTERFACES] = [None; INTERFACES];
        let (mut add, mut last) = (1u32, 1u32);
        for (rank, (interface, place)) in found.interfaces().zip(&mut endpoints).enumerate() {
            let dci = u32::from(interface.endpoint & 0x0F) << 1 | 1;
            if add >> dci & 1 != 0 {
                // Deux interfaces ne partagent pas un point de terminaison.
                continue;
            }
            let ring = Ring::new(host, device_page(index, SLOT_RINGS.saturating_add(rank)));
            let packet = u32::from(interface.max_packet);
            self.endpoint_context(
                host,
                input,
                dci,
                [
                    interval(speed, &interface),
                    ENDPOINT_INTERRUPT_IN,
                    packet,
                    packet | packet << 16,
                ],
                &ring,
            );
            add |= 1 << dci;
            last = last.max(dci);
            *place = Some(Endpoint {
                dci,
                kind: interface.kind,
                ring,
                length: packet,
                buttons: 0,
            });
        }
        host.store(input, 4, add);
        self.slot_context(host, input, speed, port, last);
        self.command(
            host,
            sink,
            [input0, input1, 0, TRB_CONFIGURE_ENDPOINT | slot << 24],
        )
        .ok_or(Step::Configuration)?;
        for interface in found.interfaces() {
            // Un périphérique qui refuse reste en protocole de rapport :
            // ses rapports sont vérifiés de toute façon.
            let _ = self.control(
                host,
                sink,
                slot,
                &mut control,
                data,
                Setup::set_boot_protocol(interface.number),
            );
        }
        for (rank, endpoint) in endpoints.iter_mut().enumerate() {
            if let Some(endpoint) = endpoint {
                let at = REPORT_AT.saturating_add(rank.saturating_mul(REPORT_BYTES));
                arm(host, endpoint, data, at);
                self.doorbell(host, slot, endpoint.dci);
            }
        }
        Ok(Some(Device {
            slot,
            port,
            endpoints,
            keyboard: Keyboard::new(),
            failed: false,
        }))
    }

    /// Un transfert de contrôle, attendu jusqu'à sa fin. Les données
    /// reçues sont au début de la page `data`, précédées de zéros : une
    /// réponse courte se lit comme des zéros.
    fn control(
        &mut self,
        host: &mut impl Host,
        sink: &mut impl FnMut(Event),
        slot: u32,
        ring: &mut Ring,
        data: usize,
        setup: Setup,
    ) -> Option<()> {
        const TRANSFER_IN: u32 = 3 << 16;
        let [b0, b1, b2, b3, b4, b5, b6, b7] = setup.bytes();
        let length = usize::from(setup.length).min(CONFIG_MAX);
        let incoming = length != 0 && setup.device_to_host();
        for offset in (0..length).step_by(4) {
            host.store(data, offset, 0);
        }
        ring.push(
            host,
            [
                u32::from_le_bytes([b0, b1, b2, b3]),
                u32::from_le_bytes([b4, b5, b6, b7]),
                8,
                TRB_SETUP | TRB_IDT | if incoming { TRANSFER_IN } else { 0 },
            ],
        );
        if incoming {
            let (d0, d1) = split(host.physical(data));
            ring.push(host, [d0, d1, u32::from(setup.length), TRB_DATA | TRB_IN]);
        }
        let status = TRB_STATUS | TRB_IOC | if incoming { 0 } else { TRB_IN };
        ring.push(host, [0, 0, 0, status]);
        self.doorbell(host, slot, 1);
        let [_, _, status, _] = self.wait(host, sink, Want::Control(slot))?;
        (status >> 24 == CODE_SUCCESS).then_some(())
    }
}

/// Page `which` du périphérique de rang `index`.
const fn device_page(index: usize, which: usize) -> usize {
    PAGE_DEVICES
        .saturating_add(index.saturating_mul(DEVICE_PAGES))
        .saturating_add(which)
}

/// Lit `N` octets d'une page DMA à partir de `at` (multiple de 4).
fn load_bytes<const N: usize>(host: &mut impl Host, page: usize, at: usize) -> [u8; N] {
    let mut bytes = [0; N];
    for (word, four) in bytes.chunks_mut(4).enumerate() {
        let read = host
            .load(page, at.saturating_add(word.saturating_mul(4)))
            .to_le_bytes();
        for (slot, byte) in four.iter_mut().zip(read) {
            *slot = byte;
        }
    }
    bytes
}

/// Range un transfert d'interruption : le prochain rapport arrivera à
/// `at` dans la page `data`.
fn arm(host: &mut impl Host, endpoint: &mut Endpoint, data: usize, at: usize) {
    let (b0, b1) = split(host.physical(data).saturating_add(at as u64));
    endpoint.ring.push(
        host,
        [b0, b1, endpoint.length, TRB_NORMAL | TRB_IOC | TRB_ISP],
    );
}

/// Champ « intervalle » d'un point de terminaison d'interruption (xHCI
/// 1.2, 6.2.3.6) : un exposant de 125 µs. En basse et pleine vitesse
/// `bInterval` compte des millisecondes ; au-delà c'est déjà un exposant,
/// à partir de 1.
fn interval(speed: u32, interface: &BootInterface) -> u32 {
    let written = u32::from(interface.interval.max(1));
    if speed <= 2 {
        // 3 + ⌊log2(ms)⌋, de 3 à 10.
        31u32
            .saturating_sub(written.leading_zeros())
            .saturating_add(3)
            .min(10)
    } else {
        written.saturating_sub(1).min(15)
    }
}

/// Attend que `done` soit vrai, `turns` tours au plus.
fn wait_for<H: Host>(host: &mut H, turns: u32, done: impl Fn(&mut H) -> bool) -> bool {
    for _ in 0..turns {
        if done(host) {
            return true;
        }
        host.pause();
    }
    done(host)
}

/// Reprend le contrôleur au micrologiciel (xHCI 1.2, 7.1) : parcourt les
/// capacités étendues à partir de `at`, demande la propriété à la
/// capacité « USB Legacy Support », attend que le micrologiciel la rende,
/// puis coupe ses interruptions de gestion. Un micrologiciel qui ne rend
/// rien n'arrête pas le pilote : la remise à zéro suit de toute façon.
fn firmware_handoff(host: &mut impl Host, mut at: u32) {
    const BIOS_OWNED: u32 = 1 << 16;
    const OS_OWNED: u32 = 1 << 24;
    // Bits à préserver du registre de contrôle ; les autres sont les
    // validations d'interruption de gestion (remises à 0) et leurs
    // états (effacés en y écrivant 1).
    const CONTROL_KEEP: u32 = 7 << 1 | 0xFF << 5 | 7 << 17;
    const CONTROL_EVENTS: u32 = 7 << 29;
    if at == 0 {
        return;
    }
    // La liste tient dans le BAR : 64 capacités au plus.
    for _ in 0..64 {
        let value = host.read(at);
        if value == u32::MAX {
            return;
        }
        if value & 0xFF == 1 {
            host.write(at, value | OS_OWNED);
            wait_for(host, WAIT_FIRMWARE, |host| host.read(at) & BIOS_OWNED == 0);
            let control = at.saturating_add(4);
            let smi = host.read(control);
            host.write(control, smi & CONTROL_KEEP | CONTROL_EVENTS);
        }
        let next = value >> 8 & 0xFF;
        if next == 0 {
            return;
        }
        at = at.saturating_add(next << 2);
    }
}
