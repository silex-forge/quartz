// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
//! Pilote Wi-Fi de Quartz, service de Basalte : la carte PCIe RTL8851BE
//! (Realtek, famille `rtw89`), logique portée dans `quartz-rtw89`.
//!
//! ```text
//! caps = [receive, registry:0x01028000, log, boot-entry:rtw8851b_fw]
//! ```
//!
//! Il ne tient aucune racine du matériel. Il réclame au gestionnaire de
//! périphériques (`quartz_wire::registry`, le droit du manifeste est un
//! droit par puce : la classe `02.80.00`, celle des cartes Wi-Fi,
//! restreinte au couple `10ec:b851` de la table `chip_rights` ; une carte
//! Wi-Fi d'un autre fabricant ne lui est pas confiée, une carte filaire,
//! `02.00.00`, lui est refusée) les contrôleurs de sa puce, en reçoit les registres (le BAR 2
//! de la carte, 1 Mio) et une part de l'arène DMA, puis identifie la puce.
//!
//! Il trouve la carte, lit ses registres, écrit au journal la version de
//! la puce, allume la MAC, lit l'efuse (adresse MAC, type de façade radio,
//! réglage du quartz), démarre le micrologiciel lu dans son entrée de
//! l'image de démarrage, ouvre la radio (tables BB et RF, calibrations de
//! l'initialisation, canal 1) et déclare une station sans lien. Il sert
//! ensuite la carte à un seul client par le protocole des trames
//! (`quartz_wire::frames`, drapeau Wi-Fi) : balayage délégué au
//! micrologiciel, association (authentification ouverte puis demande
//! d'association, menées par `quartz_80211::sme`), clés CCMP posées dans
//! la carte, trames Ethernet converties en 802.11 et retour.
//!
//! Sans carte ou sans micrologiciel, il le dit et répond « en panne » à
//! tout appel. Avec `essai-arret` (image d'essai seulement), il arrête le
//! DMA et éteint la MAC au bout de [`TRIAL_MS`], puis répond « en panne » :
//! la carte prêtée à l'émulateur est rendue éteinte.
//!
//! Sans IOMMU, la carte peut lire et écrire toute la mémoire physique.
#![no_std]
#![no_main]

use basalte_manifest::Cap;
mod card;
mod journal;

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error as SysError, INFO_NOTIFICATION, ObjectType, clock_now,
    handle_close, handle_info, memory_physical, message_info, process_exit, receive, reply,
};
use card::{Card, News};
use quartz_80211::discreet::Seen;
use quartz_rt::device::{PAGE, Region, Sealed};
use quartz_rt::{Buffer, REGISTRY_TIMEOUT_NS, ScreenLink, unanswered};
use quartz_rtw89::firmware::{self, Image};
use quartz_rtw89::station::{self, Heard, Link};
use quartz_rtw89::tssi::Track;
use quartz_rtw89::txpwr::Power;
use quartz_rtw89::{Chip, Dma, Error, Host, efuse, fwdl, identify, pci, power, radio};
use quartz_wire::Call;
use quartz_wire::delay::Cadence;
use quartz_wire::frames::{
    self, Action, MAX_FRAME, RECEIVE_OFFSET, SEND_OFFSET, Sent, Server, WINDOW_BYTES,
};
use quartz_wire::registry::{self, Claim, What};
use quartz_wire::wifi::{self as wire, BSS_BYTES};

// Le pilote ne garde pas plus de réseaux que le protocole n'en annonce.
const _: () = assert!(quartz_80211::networks::NETWORKS_MAX <= quartz_wire::wifi::NETWORKS_MAX);

/// Classe, sous-classe et interface d'un contrôleur réseau « autre ».
const CLASS_WIRELESS: u32 = 0x02_80_00;
/// Contrôleurs examinés, au plus.
const CARDS: u64 = 4;
/// Pages de l'arène DMA demandées : anneaux, tampons des commandes, de la
/// réception et de l'émission (`quartz_rtw89::pci::DMA_BYTES`).
const DMA_PAGES: u64 = pci::DMA_BYTES.div_ceil(4096) as u64;
/// Adresse de la mémoire DMA projetée.
const DMA_VA: u64 = 376 << 30;
/// Pages des registres projetées, au plus : le BAR fait 1 Mio.
const REGISTER_PAGES: u64 = 256;
/// Adresse des registres projetés.
const REGISTERS_VA: u64 = 372 << 30;
/// Adresse de l'entrée du micrologiciel projetée.
const IMAGE_VA: u64 = 380 << 30;
/// Entrée de l'image qui porte le micrologiciel (`rtw8851b_fw-1.bin`) :
/// le nom que le manifeste donne à `boot-entry:`.
const FIRMWARE_ENTRY: &str = "rtw8851b_fw";
/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 4;
/// Adresse de la fenêtre du client.
const WINDOW_VA: u64 = 381 << 30;
/// Tour de la carte, qui n'a pas d'interruption : 2 ms tant qu'il passe des
/// trames ou qu'une association est en cours, puis de moins en moins souvent.
const SWEEP_NS: u64 = 2_000_000;
/// Tour d'une carte où rien ne passe : 10 ms, ce que durait de fait le
/// précédent avant les échéances fines de Basalte 0.39.0. Pas plus : la carte
/// n'a que 16 places (`pci::RX_DESCRIPTORS`), que les balises des voisins
/// prennent aussi.
const IDLE_NS: u64 = 10_000_000;
/// Avec `essai-arret`, la carte est éteinte au bout de 40 s.
#[cfg(feature = "essai-arret")]
const TRIAL_MS: u64 = 40_000;

fn fail(why: &'static [u8], code: u64) -> ! {
    journal::failed_service(why);
    process_exit(code)
}

/// La carte : ses registres et sa mémoire DMA, projetés.
struct Registers {
    registers: Region,
    memory: Region,
    /// Adresse physique de la mémoire DMA, celle que voit la carte.
    physical: u64,
    /// Dernier registre lu tout à un : de quoi dire où une carte a cessé
    /// de répondre.
    all_ones: Option<u32>,
    /// Dernier registre lu : celui qu'une attente trop longue guettait.
    last_read: u32,
}

impl Host for Registers {
    fn read32(&mut self, offset: u32) -> u32 {
        let value = self.registers.read32(u64::from(offset));
        self.last_read = offset;
        if value == u32::MAX {
            self.all_ones = Some(offset);
        }
        value
    }

    fn write32(&mut self, offset: u32, value: u32) {
        self.registers.write32(u64::from(offset), value);
    }

    fn read8(&mut self, offset: u32) -> u8 {
        self.registers.read8_exact(u64::from(offset))
    }

    fn write8(&mut self, offset: u32, value: u8) {
        self.registers.write8(u64::from(offset), value);
    }

    fn read16(&mut self, offset: u32) -> u16 {
        self.registers.read16(u64::from(offset))
    }

    fn write16(&mut self, offset: u32, value: u16) {
        self.registers.write16(u64::from(offset), value);
    }

    fn pause(&mut self, microseconds: u32) {
        // Les attentes de rtw89 vont jusqu'à 50 ms : en dormant au-delà
        // d'une demi-milliseconde (`quartz_rt::pause`) ; une attente refusée
        // n'est pas faite, la carte n'est plus pilotée.
        if quartz_rt::pause(u64::from(microseconds).saturating_mul(1000)).is_err() {
            fail(b"wait refused", EXIT_KERNEL);
        }
    }
}

impl Dma for Registers {
    fn address(&self) -> u64 {
        self.physical
    }

    fn size(&self) -> usize {
        usize::try_from(self.memory.bytes()).unwrap_or(0)
    }

    fn store(&mut self, offset: usize, bytes: &[u8]) -> bool {
        self.memory.store(offset as u64, bytes)
    }

    fn load(&mut self, offset: usize, bytes: &mut [u8]) -> bool {
        self.memory.load(offset as u64, bytes)
    }
}

/// Réclame la première carte Wi-Fi que le gestionnaire confie.
fn claim(link: &mut ScreenLink<'_>) -> Option<Claim> {
    for rank in 0..CARDS {
        match registry::claim(link, CLASS_WIRELESS, rank, DMA_PAGES) {
            Ok(Some(claim)) => return Some(claim),
            Ok(None) => break,
            Err(registry::Error::Link(error)) if unanswered(error) => {
                journal::manager_unanswered(error, link.buffer.waited_ms());
                return None;
            }
            Err(_) => {}
        }
    }
    journal::say(b"no wireless card, serving none");
    None
}

/// Réclame la carte et en projette les registres.
fn bring_up(link: &mut ScreenLink<'_>) -> Option<(Registers, u16)> {
    let claim = claim(link)?;
    let address = claim.address;
    let refuse = |why| journal::card_refused(address, why);
    let kernel_refused = |what, error| journal::kernel_refused(address, what, error);
    let handle = match registry::take(link, &claim, What::Registers) {
        Ok(handle) => handle,
        Err(registry::Error::Link(error)) => {
            kernel_refused(b"registers not taken", error);
            return None;
        }
        Err(_) => {
            refuse(b"registers not given");
            return None;
        }
    };
    let pages = (claim.registers / PAGE).min(REGISTER_PAGES);
    let region = match Region::map(handle, REGISTERS_VA, pages, ACCESS_READ | ACCESS_WRITE) {
        Ok(region) => region,
        Err(error) => {
            kernel_refused(b"registers not mapped", error);
            let _ = handle_close(handle);
            return None;
        }
    };
    let dma = match registry::take(link, &claim, What::Dma) {
        Ok(dma) => dma,
        Err(registry::Error::Link(error)) => {
            kernel_refused(b"DMA pages not taken", error);
            return None;
        }
        Err(_) => {
            refuse(b"DMA pages not given");
            return None;
        }
    };
    // Donnée mais non projetée (quota trop court, par exemple) : la raison
    // du noyau, jamais « pas donnée » (0.39.0).
    let memory = memory_physical(dma).and_then(|physical| {
        Ok((
            Region::map(dma, DMA_VA, DMA_PAGES, ACCESS_READ | ACCESS_WRITE)?,
            physical,
        ))
    });
    let (memory, physical) = match memory {
        Ok(memory) => memory,
        Err(error) => {
            kernel_refused(b"DMA pages not mapped", error);
            let _ = handle_close(dma);
            return None;
        }
    };
    journal::card(address, claim.registers, claim.interrupt);
    let mut registers = Registers {
        registers: region,
        memory,
        physical,
        all_ones: None,
        last_read: 0,
    };
    report(&mut registers);
    Some((registers, address))
}

/// Écrit au journal ce que disent les premiers registres :
/// de quoi voir une carte qui ne répond pas.
fn report(registers: &mut Registers) {
    journal::registers([
        (b" ISO ", registers.read32(0x00)),
        (b" PW ", registers.read32(0x04)),
        (b" CFG1 ", registers.read32(0xF0)),
        (b" PWR ", registers.read32(0x3F0)),
    ]);
}

/// Identifie la puce, l'allume, lit l'efuse, démarre le micrologiciel,
/// ouvre la radio et déclare la station ; rend la carte prête à servir.
/// En cas d'échec, la carte est laissée éteinte (DMA arrêté, MAC
/// éteinte) et `None` est rendu.
fn open(mut registers: Registers, file: Option<&[u8]>) -> Option<(Card<'_, Registers>, Chip)> {
    let chip = match identify(&mut registers) {
        Ok(chip) => {
            journal::chip(chip);
            chip
        }
        Err(error) => {
            journal::missed(b"chip not identified", error);
            // Version inconnue : rien n'est allumé, l'extinction prend le
            // chemin courant.
            shut(&mut registers, Chip { cv: 1, acv: 0 });
            return None;
        }
    };
    let chip = match power::on(&mut registers, chip) {
        Ok(chip) => {
            journal::powered(chip);
            chip
        }
        Err(error) => {
            journal::missed(b"power on failed", error);
            shut(&mut registers, chip);
            return None;
        }
    };
    let info = read_efuse(&mut registers);
    let Some((file, image)) =
        file.and_then(|file| recognize(file, chip).map(|image| (file, image)))
    else {
        shut(&mut registers, chip);
        return None;
    };
    journal::firmware(&image);
    // Le DMA sert dès que le téléchargement commence, réussi ou non.
    let opened = match fwdl::boot(&mut registers, &image) {
        Ok(commands) => {
            journal::say(b"firmware running");
            match info {
                Some((info, _)) => listen(&mut registers, Link::new(commands), file, &info, chip),
                None => None,
            }
        }
        Err(error) => {
            journal::missed(b"firmware not started", error);
            None
        }
    };
    // `listen` ne réussit qu'avec l'efuse lu.
    match opened.zip(info) {
        Some(((link, started, mac), (info, tssi))) => {
            let power = Power::new(file, info.rfe_type, info.country).ok();
            if power.is_none() {
                journal::say(b"no transmit power tables");
            }
            // La table thermique de l'élément du micrologiciel (`aid` 0 sur
            // les puces AX), sinon celle de Linux.
            let track = firmware::elements_start(file)
                .ok()
                .flatten()
                .and_then(|start| Track::from_firmware(file, start, 0).ok().flatten())
                .unwrap_or(Track::DEFAULT);
            let rf = card::Rf::new(tssi, track);
            Some((Card::new(registers, link, started, power, rf, mac), chip))
        }
        None => {
            stop_dma(&mut registers);
            shut(&mut registers, chip);
            None
        }
    }
}

/// Arrête le DMA : la carte ne touche plus à la mémoire.
fn stop_dma(registers: &mut Registers) {
    if let Err(error) = pci::deinit(registers) {
        journal::missed(b"DMA not stopped", error);
    }
}

/// Ouvre la radio et déclare la station.
fn listen(
    registers: &mut Registers,
    mut link: Link,
    file: &[u8],
    info: &efuse::Info,
    chip: Chip,
) -> Option<(Link, radio::Started, [u8; 6])> {
    let mut buffer: station::Buffer = [0; pci::RX_BUFFER_BYTES];
    let started = match radio::start(registers, &mut link, &mut buffer, file, info, chip.cv) {
        Ok(started) => started,
        Err(failure) => {
            journal::radio_failed(registers.last_read, registers.all_ones, &failure);
            return None;
        }
    };
    if let Err(error) = started.calibration {
        journal::calibration_late(error);
    }
    journal::say(b"radio listening");
    if let Err(error) = link.open_station(registers, &mut buffer, info.mac) {
        journal::failed("station", error);
        return None;
    }
    Some((link, started, info.mac))
}

/// Balaye et écrit au journal ce qui a été entendu.
fn scan(card: &mut Card<'_, Registers>) -> bool {
    let mut heard = Heard::default();
    let scanned = card.scan(&mut heard);
    if scanned == Err(Error::Unsupported) {
        journal::say(b"no scan while associated");
        return false;
    }
    journal::heard(&heard);
    let count = card.found().unwrap_or(0);
    journal::scanned(scanned.is_ok(), count);
    for (rank, network) in (1..).zip(card.networks()) {
        journal::network(rank, Seen::of(network));
    }
    if let Err(error) = scanned {
        journal::failed("scan", error);
    }
    card.found().is_some()
}

/// Ce que le journal dit de l'association.
fn tell(card: &mut Card<'_, Registers>) {
    match card.news() {
        Some(News::Associated(aid)) => journal::associated(aid),
        Some(News::Failed(why)) => {
            let (data, released) = card.counters();
            journal::counters(data, released);
            journal::association_ended(why);
        }
        Some(News::Broken(what, error)) => journal::failed(what, error),
        None => {}
    }
}

/// La fenêtre que le client a confiée, projetée.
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
        quartz_rt::block::peer_gone(self.handle)
    }
}

/// Millisecondes de l'horloge monotone (jamais 0).
fn now_ms() -> u64 {
    clock_now(0).map_or(1, |ns| (ns / 1_000_000).max(1))
}

/// Fait de `call` ce que `server` décide, sur `card`.
fn serve(
    server: &mut Server,
    card: &mut Card<'_, Registers>,
    window: &mut Option<Window>,
    call: &Call,
    received: Option<u64>,
) -> Option<quartz_wire::Words> {
    let mut frame = [0_u8; MAX_FRAME as usize];
    let now = now_ms();
    let words = match server.decide(call) {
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
            card.poll(now);
            let (got, more) = card.receive(&mut frame);
            let copied = match (got, window.as_ref()) {
                (Some(len), Some(window)) => frame
                    .get(..len)
                    .is_some_and(|frame| window.region.store(RECEIVE_OFFSET, frame))
                    .then_some(len),
                _ => None,
            };
            Server::received(copied, more)
        }
        Action::Detach => {
            card.disassociate();
            if let Some(old) = window.take() {
                old.release();
            }
            frames::done(true)
        }
        // Le balayage tient la carte quelques secondes : le client attend
        // sa réponse, puis lit l'état, déjà fini.
        Action::Scan => Server::scanning(scan(card)),
        Action::ScanState => Server::scan_state(card.found()),
        Action::ScanResult { index } => {
            let copied = card
                .network(index)
                .zip(window.as_ref())
                .is_some_and(|(bss, window)| window.region.store(RECEIVE_OFFSET, &bss.encode()));
            Server::scan_result(copied)
        }
        Action::Associate => {
            let mut bytes = [0; BSS_BYTES];
            let wanted = window
                .as_ref()
                .filter(|window| window.region.load(SEND_OFFSET, &mut bytes))
                .and_then(|_| wire::Bss::decode(&bytes));
            let done = match wanted {
                Some(wanted) => match card.associate(&wanted, now) {
                    Ok(()) => true,
                    Err(error) => {
                        journal::failed("association", error);
                        false
                    }
                },
                None => false,
            };
            frames::done(done)
        }
        Action::Association => {
            card.poll(now);
            let state = card.association();
            server.set_link(state == wire::Association::Associated);
            Server::association(state)
        }
        Action::Disassociate => {
            card.disassociate();
            server.set_link(false);
            frames::done(true)
        }
        // Rien à répondre ici : l'appelant éteint la carte, puis répond.
        Action::PowerDown => return None,
        Action::Keys { group_index } => {
            let mut keys = [0; 32];
            let read = window
                .as_ref()
                .is_some_and(|window| window.region.load(SEND_OFFSET, &mut keys));
            let (pairwise, group) = keys.split_at(16);
            let installed = read
                && match (
                    <&[u8; 16]>::try_from(pairwise),
                    <&[u8; 16]>::try_from(group),
                ) {
                    (Ok(pairwise), Ok(group)) => {
                        match card.install_keys(pairwise, group, group_index) {
                            Ok(()) => {
                                journal::say(b"keys installed");
                                true
                            }
                            Err(error) => {
                                journal::failed("keys", error);
                                false
                            }
                        }
                    }
                    _ => false,
                };
            keys.fill(0);
            frames::done(installed)
        }
    };
    tell(card);
    Some(words)
}

/// Éteint la carte servie, s'il y en a une : départ du point d'accès, DMA
/// arrêté, MAC éteinte ; ensuite « en panne » à tout appel.
fn power_down(found: &mut Option<(Server, Card<'_, Registers>, Chip)>) {
    if let Some((_, card, chip)) = found.take() {
        let (data, released) = card.counters();
        journal::counters(data, released);
        let mut registers = card.stop();
        shut(&mut registers, chip);
    }
}

/// Le micrologiciel de cette puce dans le fichier de l'image de
/// démarrage ; `None`, avec la raison au journal, sinon.
fn recognize(file: &[u8], chip: Chip) -> Option<Image<'_>> {
    match firmware::select(file, chip.cv).and_then(Image::parse) {
        Ok(image) => Some(image),
        Err(error) => {
            journal::missed(b"firmware refused", error);
            None
        }
    }
}

/// Lit l'efuse et écrit la moitié de l'adresse MAC et le type de façade radio.
fn read_efuse(registers: &mut Registers) -> Option<(efuse::Info, efuse::Tssi)> {
    let mut physical = [0u8; efuse::PHYSICAL_SIZE];
    let mut logical = [0xFFu8; efuse::LOGICAL_SIZE];
    let decoded = efuse::read(registers, 0, &mut physical)
        .and_then(|()| efuse::logical(&physical, &mut logical));
    if let Err(error) = decoded {
        journal::missed(b"efuse not read", error);
        return None;
    }
    let info = efuse::info(&logical);
    // La zone phycap (ajustements d'usine de la TSSI), lue par le même
    // accès ; illisible, elle compte pour vierge.
    let mut phycap = [0xFFu8; efuse::PHYCAP_SIZE];
    if let Err(error) = efuse::read(registers, efuse::PHYCAP_ADDR, &mut phycap) {
        phycap.fill(0xFF);
        journal::missed(b"phycap not read", error);
    }
    let tssi = efuse::tssi(&logical, &phycap);
    journal::efuse(&info.written());
    Some((info, tssi))
}

/// Laisse la MAC éteinte, toujours, avant l'arrêt du pilote.
fn shut(registers: &mut Registers, chip: Chip) {
    match power::shutdown(registers, chip) {
        Ok(true) => journal::say(b"MAC was on, switched off"),
        Ok(false) => journal::say(b"MAC already off"),
        Err(error) => journal::missed(b"switch off failed", error),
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
    let manager = block
        .find(|cap| matches!(cap, Cap::Registry(..)))
        .and_then(|grant| grant.handle)
        .map(u64::from);
    let Some(manager) = manager else {
        fail(b"no registry capability", EXIT_KERNEL)
    };
    // Le micrologiciel, par la seule entrée que le manifeste donne
    // (`boot-entry:`) : une fenêtre en lecture seule sur ses pages, de sa
    // longueur exacte, jamais copiée. Aucune autre partie de l'image n'est
    // demandée ni lue. Entrée absente ou vide : pas de micrologiciel.
    // Présente mais non projetée (quota trop court, par exemple) : un
    // échec, dit, et une sortie non nulle, jamais « pas de micrologiciel ».
    let image = match Sealed::map_entry(block.entry(FIRMWARE_ENTRY), IMAGE_VA) {
        Ok(image) => image,
        Err(refused) => {
            journal::entry_refused(FIRMWARE_ENTRY, refused, EXIT_KERNEL);
            process_exit(EXIT_KERNEL)
        }
    };
    let file = image.as_ref().map(Sealed::bytes);
    match file {
        Some(file) => journal::firmware_file(file.len()),
        None => journal::say(b"no firmware in the boot image"),
    }
    let Some(endpoint) = block.handle(Cap::Receive).map(u64::from) else {
        fail(b"no receive capability", EXIT_KERNEL)
    };
    let opened = bring_up(&mut ScreenLink {
        endpoint: manager,
        buffer: &mut buffer,
        timeout: Some(REGISTRY_TIMEOUT_NS),
    })
    .map(|(registers, _)| open(registers, file));
    let mut found = match opened {
        Some(Some((card, chip))) => {
            journal::say(b"serving the card");
            Some((Server::wifi(card.mac()), card, chip))
        }
        // La carte est là mais éteinte : « en panne » à tout appel.
        Some(None) => {
            journal::say(b"card left switched off, serving none");
            None
        }
        None => None,
    };
    // Image d'essai : un balayage tout de suite, pour le journal, même
    // sans client.
    #[cfg(feature = "essai-arret")]
    if let Some((_, card, _)) = found.as_mut() {
        scan(card);
    }
    #[cfg(feature = "essai-arret")]
    let trial_end = now_ms().saturating_add(TRIAL_MS);
    let mut window: Option<Window> = None;
    let mut cadence = Cadence::new(SWEEP_NS, IDLE_NS);
    let mut passed = 0;
    loop {
        #[cfg(feature = "essai-arret")]
        if now_ms() > trial_end && found.is_some() {
            journal::say(b"trial over, card switched off");
            power_down(&mut found);
        }
        // Une poignée au plus est acceptée par message : la fenêtre.
        buffer.accept(1);
        let deadline = if let Some((_, card, _)) = found.as_ref() {
            let traffic = card.traffic();
            let busy = traffic != passed || card.association() == wire::Association::Pending;
            passed = traffic;
            let wait = cadence.next(busy);
            clock_now(0).map_or(u64::MAX, |now| now.saturating_add(wait))
        } else {
            u64::MAX
        };
        let message = match receive(endpoint, deadline) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => continue,
            Ok(message) => message,
            Err(SysError::TimedOut | SysError::WouldBlock) => {
                if let Some((server, card, _)) = found.as_mut() {
                    card.poll(now_ms());
                    tell(card);
                    if window.as_ref().is_some_and(Window::gone) {
                        if let Some(gone) = window.take() {
                            gone.release();
                        }
                        card.disassociate();
                        server.forget();
                        journal::say(b"client gone, its window released");
                    }
                }
                continue;
            }
            Err(_) => fail(b"receive", EXIT_KERNEL),
        };
        let call = Call::from_info(message.label, message.info, message.words);
        let received = (call.handles > 0).then(|| buffer.received());
        let words = match found.as_mut() {
            Some((server, card, _)) => match serve(server, card, &mut window, &call, received) {
                Some(words) => words,
                // Le pilote ne répond qu'une fois la carte éteinte.
                None => {
                    journal::say(b"power down asked, card switched off");
                    power_down(&mut found);
                    frames::done(true)
                }
            },
            None => {
                if let Some(handle) = received {
                    let _ = handle_close(handle);
                }
                frames::status(frames::STATUS_DEVICE)
            }
        };
        // Un appelant mort entre-temps n'attend plus de réponse.
        let _ = reply(message_info(0, 0, frames::LABEL, false), words);
    }
}
