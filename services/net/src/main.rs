//! Pilote virtio-net de Quartz, service de Basalte : une carte Ethernet
//! virtio moderne, confiée à un seul client par le protocole des trames
//! (`quartz_wire::frames`).
//!
//! ```text
//! caps = [receive, registry:0x4, log]
//! ```
//!
//! Il ne tient aucune racine du matériel. Il réclame au gestionnaire de
//! périphériques (`quartz_wire::registry`, classe de base `0x02` permise
//! par le masque du manifeste) les cartes Ethernet (classe `02.00.00`)
//! dans l'ordre, et garde la première qui est virtio moderne : le
//! gestionnaire lui donne alors le BAR de ses structures et leur place.
//! Il en reçoit aussi [`PAGES`] pages de l'arène DMA : les deux anneaux et
//! les cases des trames. Il ne prend pas d'interruption : chaque appel du
//! client relit les files.
//!
//! **Son point d'appel donne tout le trafic.** Le premier client qui
//! confie sa fenêtre tient la carte jusqu'à ce qu'il la rende ou meure ;
//! le manifeste ne donne ce point d'appel qu'au gestionnaire de réseau.
//!
//! Sans carte il reste en vie et répond « carte en panne ». Une carte
//! cassée (longueur impossible, anneau griffonné, demande de remise à
//! zéro) finit le processus : son superviseur le relance, et la carte est
//! remise à zéro.
//!
//! Sans IOMMU, la carte peut lire et écrire toute la mémoire physique :
//! la sûreté tient à ce que `quartz-virtio` et `quartz-virtio-net` ne lui
//! donnent que des adresses de ses propres pages.
#![no_std]
#![no_main]

use core::sync::atomic::{Ordering, fence};

use basalte_manifest::Cap;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error as SysError, INFO_NOTIFICATION, ObjectType, Rights, clock_now,
    handle_close, handle_duplicate, handle_info, memory_physical, message_info, process_exit,
    receive, reply, spin_delay,
};
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{Buffer, Line, ScreenLink, place, rights, say};
use quartz_virtio::features::EVENT_IDX;
use quartz_virtio::transport::{self, Locations, NO_VECTOR, QueueAddresses, Registers, Transport};
use quartz_virtio::{Fault, Layout, Queue, RingMemory};
use quartz_virtio_net::{CONFIG_BYTES, Config, MAX_FRAME, Receiver, Transmitter, WANTED};
use quartz_wire::Call;
use quartz_wire::frames::{self, Action, RECEIVE_OFFSET, SEND_OFFSET, Sent, Server, WINDOW_BYTES};
use quartz_wire::registry::{self, Claim, VirtioLayout, What};

/// Classe, sous-classe et interface d'une carte Ethernet.
const CLASS_ETHERNET: u32 = 0x02_00_00;
/// Cartes Ethernet examinées, au plus.
const CARDS: u64 = 8;
/// Tampons de réception, cases d'émission.
const RX: usize = 32;
const TX: usize = 16;
/// Pages DMA : un anneau par page, puis les cases de réception, puis
/// celles d'émission.
const RX_RING_PAGE: u64 = 0;
const TX_RING_PAGE: u64 = 1;
const RX_AREA_PAGE: u64 = 2;
const RX_AREA_PAGES: u64 = 12;
const TX_AREA_PAGE: u64 = RX_AREA_PAGE + RX_AREA_PAGES;
const TX_AREA_PAGES: u64 = 6;
/// Pages de l'arène DMA demandées.
const PAGES: u64 = TX_AREA_PAGE + TX_AREA_PAGES;
/// Adresses des projections : registres, pages DMA, fenêtre du client.
const REGISTERS_VA: u64 = 368 << 30;
const DMA_VA: u64 = REGISTERS_VA + (512 << 20);
const WINDOW_VA: u64 = 369 << 30;
/// Pages des registres projetées, au plus.
const REGISTER_PAGES: u64 = 16;
/// Attente entre deux lectures pendant la remise à zéro.
const PAUSE_NS: u64 = 100_000;
/// Intervalle de la vérification du client : une seconde.
const SWEEP_NS: u64 = 1_000_000_000;
/// Code de sortie : carte cassée (le superviseur relance).
const EXIT_CARD: u64 = 2;
/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 4;

fn fail(why: &[u8], code: u64) -> ! {
    say(b"net: FAILED ");
    say(why);
    say(b"\n");
    process_exit(code)
}

/// Une structure virtio dans les registres projetés.
struct Mmio {
    region: Region,
    base: u64,
    length: u32,
}

impl Mmio {
    fn at(&self, offset: u32, len: u32) -> Option<u64> {
        let end = offset.checked_add(len)?;
        (end <= self.length).then(|| self.base.saturating_add(u64::from(offset)))
    }
}

impl Registers for Mmio {
    fn read8(&mut self, offset: u32) -> u8 {
        self.at(offset, 1)
            .map_or(u8::MAX, |at| self.region.read8_exact(at))
    }

    fn read16(&mut self, offset: u32) -> u16 {
        self.at(offset, 2)
            .map_or(u16::MAX, |at| self.region.read16(at))
    }

    fn read32(&mut self, offset: u32) -> u32 {
        self.at(offset, 4)
            .map_or(u32::MAX, |at| self.region.read32(at))
    }

    fn write8(&mut self, offset: u32, value: u8) {
        if let Some(at) = self.at(offset, 1) {
            self.region.write8(at, value);
        }
    }

    fn write16(&mut self, offset: u32, value: u16) {
        if let Some(at) = self.at(offset, 2) {
            self.region.write16(at, value);
        }
    }

    fn write32(&mut self, offset: u32, value: u32) {
        if let Some(at) = self.at(offset, 4) {
            self.region.write32(at, value);
        }
    }
}

/// Des pages DMA vues comme une zone partagée avec la carte.
struct Dma {
    region: Region,
    base: u64,
    bytes: u64,
}

impl Dma {
    fn new(region: Region, first_page: u64, pages: u64) -> Self {
        Self {
            region,
            base: first_page.saturating_mul(PAGE),
            bytes: pages.saturating_mul(PAGE),
        }
    }

    fn at(&self, offset: u32, len: usize) -> Result<u64, Fault> {
        let end = u64::from(offset).checked_add(len as u64).ok_or(Fault)?;
        if end > self.bytes {
            return Err(Fault);
        }
        Ok(self.base.saturating_add(u64::from(offset)))
    }
}

impl RingMemory for Dma {
    fn load(&self, offset: u32, bytes: &mut [u8]) -> Result<(), Fault> {
        let at = self.at(offset, bytes.len())?;
        if self.region.load(at, bytes) {
            Ok(())
        } else {
            Err(Fault)
        }
    }

    fn store(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Fault> {
        let at = self.at(offset, bytes.len())?;
        if self.region.store(at, bytes) {
            Ok(())
        } else {
            Err(Fault)
        }
    }
}

/// La carte en service.
struct Card {
    transport: Transport,
    common: Mmio,
    notify: Mmio,
    device: Mmio,
    receiver: Receiver<RX>,
    rx_ring: Dma,
    rx_area: Dma,
    rx_notify: u32,
    transmitter: Transmitter<TX>,
    tx_ring: Dma,
    tx_area: Dma,
    tx_notify: u32,
    config: Config,
}

impl Card {
    /// Prévient la carte de la file `queue`, à `offset` des notifications.
    fn notify(notify: &mut Mmio, offset: u32, queue: u16) {
        fence(Ordering::SeqCst);
        notify.write16(offset, queue);
    }

    /// Relit l'état du lien ; faux si la carte ne répond plus.
    fn refresh(&mut self) -> bool {
        let mut bytes = [0_u8; CONFIG_BYTES];
        let read =
            self.transport
                .read_device_config(&mut self.common, &mut self.device, 0, &mut bytes);
        match read
            .ok()
            .and_then(|()| Config::parse(&bytes, self.transport.features()).ok())
        {
            Some(config) => {
                self.config = config;
                true
            }
            None => false,
        }
    }

    fn send(&mut self, frame: &[u8]) -> Sent {
        match self
            .transmitter
            .send(&mut self.tx_ring, &mut self.tx_area, frame)
        {
            Ok(true) => {
                if self.transmitter.needs_notification(&mut self.tx_ring) == Ok(true) {
                    Self::notify(&mut self.notify, self.tx_notify, 1);
                }
                Sent::Queued
            }
            Ok(false) => Sent::Full,
            Err(_) => Sent::Failed,
        }
    }

    /// La trame reçue suivante, copiée dans `out`.
    fn receive(&mut self, out: &mut [u8]) -> Option<usize> {
        fence(Ordering::SeqCst);
        let got = self
            .receiver
            .next(&mut self.rx_ring, &self.rx_area, out)
            .ok()
            .flatten();
        if got.is_some() && self.receiver.needs_notification(&mut self.rx_ring) == Ok(true) {
            Self::notify(&mut self.notify, self.rx_notify, 0);
        }
        got
    }

    fn broken(&mut self) -> bool {
        self.receiver.is_broken()
            || self.transmitter.is_broken()
            || self.transport.check(&mut self.common).is_err()
    }
}

/// Réclame les cartes Ethernet dans l'ordre et rend la première qui est
/// virtio moderne, avec ses registres et ses pages DMA.
fn claim_virtio(link: &mut ScreenLink<'_>) -> Option<(Claim, VirtioLayout)> {
    for rank in 0..CARDS {
        let claim = match registry::claim(link, CLASS_ETHERNET, rank, PAGES) {
            Ok(Some(claim)) => claim,
            Ok(None) => break,
            Err(_) => continue,
        };
        if let Ok(Some(layout)) = registry::virtio(link, &claim) {
            return Some((claim, layout));
        }
    }
    say(b"net: no virtio-net card, serving none\n");
    None
}

fn mmio(registers: Region, region: registry::Region) -> Mmio {
    Mmio {
        region: registers,
        base: u64::from(region.offset),
        length: region.length,
    }
}

fn located(layout: &VirtioLayout) -> Locations {
    let region = |region: registry::Region| transport::Region {
        bar: 0,
        offset: region.offset,
        length: region.length,
    };
    Locations {
        common: region(layout.common),
        notify: region(layout.notify),
        notify_multiplier: layout.notify_multiplier,
        isr: region(layout.isr),
        device: layout.device.map(region),
    }
}

/// La plus grande puissance de deux d'au plus `wanted` et `max`.
fn queue_size(wanted: usize, max: u16) -> Option<u16> {
    let limit = u16::try_from(wanted).unwrap_or(u16::MAX).min(max);
    (limit != 0).then(|| 1_u16 << (15_u32.saturating_sub(limit.leading_zeros())))
}

/// Met en service une file : anneau dans `ring_page`, rend la file
/// initialisée et son décalage de notification.
fn enable<const N: usize>(
    transport: &mut Transport,
    common: &mut Mmio,
    ring: &mut Dma,
    physical: u64,
    ring_page: u64,
    index: u16,
    event_index: bool,
) -> Option<(Queue<N>, u32)> {
    let max = transport.queue_max_size(common, index).ok()?;
    let size = queue_size(N, max)?;
    let layout = Layout::new(size).ok()?;
    let mut queue = Queue::<N>::new(size, event_index).ok()?;
    queue.initialize(ring).ok()?;
    let base = physical.saturating_add(ring_page.saturating_mul(PAGE));
    let addresses = QueueAddresses {
        descriptors: base.saturating_add(u64::from(layout.descriptors())),
        driver: base.saturating_add(u64::from(layout.available())),
        device: base.saturating_add(u64::from(layout.used())),
    };
    let notify = transport
        .enable_queue(common, index, size, addresses, NO_VECTOR)
        .ok()?;
    Some((queue, notify))
}

/// Réclame la carte, la remet à zéro et la met en service. `None`, avec
/// la raison au journal : pas de carte.
fn bring_up(link: &mut ScreenLink<'_>) -> Option<(Card, u16)> {
    let (claim, layout) = claim_virtio(link)?;
    let address = claim.address;
    let refuse = |why: &[u8]| {
        place(Line::new().text(b"net: card at "), address)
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
    let Ok(registers) = Region::map(registers, REGISTERS_VA, pages, access) else {
        refuse(b"registers not mapped");
        return None;
    };
    let memory = memory_physical(dma)
        .and_then(|physical| Ok((Region::map(dma, DMA_VA, PAGES, access)?, physical)));
    let Ok((memory, physical)) = memory else {
        refuse(b"DMA pages not mapped");
        return None;
    };
    // Les plages viennent du gestionnaire, vérifiées contre les registres
    // annoncés ; la projection en garde au plus `REGISTER_PAGES`.
    let mut common = mmio(registers, layout.common);
    let Some(mut device) = layout.device.map(|region| mmio(registers, region)) else {
        refuse(b"no device configuration");
        return None;
    };
    let mut transport = Transport::new(&located(&layout));
    transport.begin_reset(&mut common);
    let mut reset = false;
    for _ in 0..transport::MAX_RESET_POLLS {
        match transport.poll_reset(&mut common) {
            Ok(true) => {
                reset = true;
                break;
            }
            Ok(false) => {
                let _ = spin_delay(PAUSE_NS);
            }
            Err(_) => break,
        }
    }
    if !reset {
        refuse(b"does not reset");
        return None;
    }
    let Ok(features) = transport.negotiate(&mut common, WANTED) else {
        refuse(b"features");
        return None;
    };
    let mut bytes = [0_u8; CONFIG_BYTES];
    let config = transport
        .read_device_config(&mut common, &mut device, 0, &mut bytes)
        .ok()
        .and_then(|()| Config::parse(&bytes, features).ok());
    let Some(config) = config else {
        refuse(b"no usable address");
        transport.give_up(&mut common);
        return None;
    };
    let event_index = features.bits() & EVENT_IDX != 0;
    let mut rx_ring = Dma::new(memory, RX_RING_PAGE, 1);
    let mut tx_ring = Dma::new(memory, TX_RING_PAGE, 1);
    let rx_area = Dma::new(memory, RX_AREA_PAGE, RX_AREA_PAGES);
    let tx_area = Dma::new(memory, TX_AREA_PAGE, TX_AREA_PAGES);
    let area = |page: u64| physical.saturating_add(page.saturating_mul(PAGE));
    let queues = transport.queue_count();
    let rx = (queues >= 2)
        .then(|| {
            enable::<RX>(
                &mut transport,
                &mut common,
                &mut rx_ring,
                physical,
                RX_RING_PAGE,
                0,
                event_index,
            )
        })
        .flatten();
    let tx = rx
        .is_some()
        .then(|| {
            enable::<TX>(
                &mut transport,
                &mut common,
                &mut tx_ring,
                physical,
                TX_RING_PAGE,
                1,
                event_index,
            )
        })
        .flatten();
    let (Some((rx_queue, rx_notify)), Some((tx_queue, tx_notify))) = (rx, tx) else {
        refuse(b"queues");
        transport.give_up(&mut common);
        return None;
    };
    let mut receiver = Receiver::new(rx_queue, area(RX_AREA_PAGE));
    if receiver.fill(&mut rx_ring).is_err() {
        refuse(b"receive buffers");
        transport.give_up(&mut common);
        return None;
    }
    let mut card = Card {
        transport,
        common,
        notify: mmio(registers, layout.notify),
        device,
        receiver,
        rx_ring,
        rx_area,
        rx_notify,
        transmitter: Transmitter::new(tx_queue, area(TX_AREA_PAGE)),
        tx_ring,
        tx_area,
        tx_notify,
        config,
    };
    if card.transport.driver_ok(&mut card.common).is_err() || !card.refresh() {
        refuse(b"does not start");
        return None;
    }
    Card::notify(&mut card.notify, card.rx_notify, 0);
    Some((card, address))
}

/// La fenêtre du client : sa poignée et sa projection.
struct Window {
    handle: u64,
    region: Region,
}

impl Window {
    fn release(self) {
        self.region.unmap();
        let _ = handle_close(self.handle);
    }

    /// Projette la mémoire `handle` ; `None` (poignée fermée) si ce n'est
    /// pas une mémoire d'exactement [`WINDOW_BYTES`] octets.
    fn map(handle: u64) -> Option<Self> {
        let sound = matches!(
            handle_info(handle, 0),
            Ok(info) if info.word & 0xFF == ObjectType::Memory as u64 && info.bytes == WINDOW_BYTES
        );
        let region = sound
            .then(|| {
                Region::map(
                    handle,
                    WINDOW_VA,
                    WINDOW_BYTES / PAGE,
                    ACCESS_READ | ACCESS_WRITE,
                )
                .ok()
            })
            .flatten();
        match region {
            Some(region) => Some(Self { handle, region }),
            None => {
                let _ = handle_close(handle);
                None
            }
        }
    }

    /// Vrai si le payeur de la fenêtre, le client, est mort.
    fn gone(&self) -> bool {
        match handle_duplicate(self.handle, rights(Rights::READ), 0, 0) {
            Ok(double) => {
                let _ = handle_close(double);
                false
            }
            Err(error) => error == SysError::PeerClosed,
        }
    }
}

/// Fait de `call` ce que `server` décide, sur `card`.
fn serve(
    server: &mut Server,
    card: &mut Card,
    window: &mut Option<Window>,
    call: &Call,
    received: Option<u64>,
) -> quartz_wire::Words {
    if call.label == frames::LABEL && call.words.first() == Some(&frames::OP_INFO) {
        let up = card.refresh() && card.config.link_up();
        server.set_link(up);
    }
    let mut frame = [0_u8; MAX_FRAME as usize];
    match server.decide(call) {
        Action::Reply(words) => {
            if let Some(handle) = received {
                let _ = handle_close(handle);
            }
            words
        }
        Action::Attach { caller } => {
            if let Some(old) = window.take() {
                old.release();
            }
            *window = received.and_then(Window::map);
            let bytes = if window.is_some() { WINDOW_BYTES } else { 0 };
            let words = server.attached(caller, bytes);
            if words[0] != frames::STATUS_OK
                && let Some(refused) = window.take()
            {
                refused.release();
            }
            words
        }
        Action::Send { len } => {
            let read = frame
                .get_mut(..len)
                .zip(window.as_ref())
                .is_some_and(|(frame, window)| window.region.load(SEND_OFFSET, frame));
            let sent = match frame.get(..len) {
                Some(frame) if read => card.send(frame),
                _ => Sent::Failed,
            };
            Server::sent(sent)
        }
        Action::Receive => {
            let got = card.receive(&mut frame);
            let copied = match (got, window.as_ref()) {
                (Some(len), Some(window)) => frame
                    .get(..len)
                    .is_some_and(|frame| window.region.store(RECEIVE_OFFSET, frame))
                    .then_some(len),
                _ => None,
            };
            Server::received(copied, copied.is_some())
        }
        Action::Detach => {
            if let Some(old) = window.take() {
                old.release();
            }
            frames::done(true)
        }
        // Une carte Ethernet : le serveur ne rend jamais une action Wi-Fi.
        _ => frames::status(frames::STATUS_BAD_REQUEST),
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
    let manager = block
        .find(|cap| matches!(cap, Cap::Registry(..)))
        .and_then(|grant| grant.handle)
        .map(u64::from);
    let Some(manager) = manager else {
        fail(b"no registry capability", EXIT_KERNEL)
    };

    let mut found = bring_up(&mut ScreenLink {
        endpoint: manager,
        buffer: &mut buffer,
    })
    .map(|(card, address)| {
        let mac = card.config.mac();
        let mut line = place(Line::new().text(b"net: virtio-net at "), address).text(b", address ");
        for (index, byte) in mac.iter().enumerate() {
            if index > 0 {
                line = line.text(b":");
            }
            line = line.hex(*byte);
        }
        line.text(if card.config.link_up() {
            b", link up" as &[u8]
        } else {
            b", link down"
        })
        .say();
        (Server::new(mac, card.config.link_up()), card)
    });
    let mut window: Option<Window> = None;

    loop {
        // Une poignée au plus est acceptée par message : la fenêtre.
        buffer.accept(1);
        let deadline = if window.is_some() {
            clock_now(0).map_or(u64::MAX, |now| now.saturating_add(SWEEP_NS))
        } else {
            u64::MAX
        };
        let message = match receive(endpoint, deadline) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => continue,
            Ok(message) => message,
            Err(SysError::TimedOut | SysError::WouldBlock) => {
                if window.as_ref().is_some_and(Window::gone) {
                    if let Some(gone) = window.take() {
                        gone.release();
                    }
                    if let Some((server, _)) = found.as_mut() {
                        server.forget();
                    }
                    say(b"net: client gone, its window released\n");
                }
                continue;
            }
            Err(_) => fail(b"receive", EXIT_KERNEL),
        };
        let call = Call::from_info(message.label, message.info, message.words);
        let received = (call.handles > 0).then(|| buffer.received());
        let words = match found.as_mut() {
            Some((server, card)) => serve(server, card, &mut window, &call, received),
            None => {
                if let Some(handle) = received {
                    let _ = handle_close(handle);
                }
                frames::status(frames::STATUS_DEVICE)
            }
        };
        // Un appelant mort entre-temps n'attend plus de réponse.
        let _ = reply(message_info(0, 0, frames::LABEL, false), words);
        if found.as_mut().is_some_and(|(_, card)| card.broken()) {
            fail(b"card broken", EXIT_CARD);
        }
    }
}
