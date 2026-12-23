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

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error as SysError, INFO_NOTIFICATION, ObjectType, Rights, clock_now,
    handle_close, handle_duplicate, handle_info, memory_physical, message_info, process_exit,
    receive, reply,
};
use card::{Card, News};
use quartz_80211::networks::{Network, Security};
use quartz_80211::sme::Why;
use quartz_rt::device::{PAGE, Region, Sealed};
use quartz_rt::{
    Buffer, Line, REGISTRY_TIMEOUT_NS, ScreenLink, entry_refused_line, kernel_why, place, rights,
    say, unanswered, unanswered_line,
};
use quartz_rtw89::firmware::{self, Image};
use quartz_rtw89::station::{self, Heard, Link};
use quartz_rtw89::tssi::Track;
use quartz_rtw89::txpwr::Power;
use quartz_rtw89::{Chip, Dma, Error, Host, efuse, fwdl, identify, pci, power, radio};
use quartz_wire::Call;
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
/// Tour de la carte quand un client la tient : 2 ms.
const SWEEP_NS: u64 = 2_000_000;
/// Avec `essai-arret`, la carte est éteinte au bout de 40 s.
#[cfg(feature = "essai-arret")]
const TRIAL_MS: u64 = 40_000;

fn fail(why: &[u8], code: u64) -> ! {
    say(b"wifi: FAILED ");
    say(why);
    say(b"\n");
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
                unanswered_line(b"wifi", b"device manager", error, link.buffer.waited_ms())
                    .text(b", serving none")
                    .say();
                return None;
            }
            Err(_) => {}
        }
    }
    say(b"wifi: no wireless card, serving none\n");
    None
}

/// Réclame la carte et en projette les registres.
fn bring_up(link: &mut ScreenLink<'_>) -> Option<(Registers, u16)> {
    let claim = claim(link)?;
    let address = claim.address;
    let refuse = |why: &[u8]| {
        place(Line::new().text(b"wifi: card at "), address)
            .text(b" refused (")
            .text(why)
            .text(b")")
            .say();
    };
    // Un refus du noyau (table des poignées pleine, quota) se dit avec sa
    // raison, jamais comme une part que le gestionnaire n'a pas donnée
    // (0.39.0, relecture).
    let kernel_refused = |what: &[u8], error| {
        place(Line::new().text(b"wifi: FAILED card at "), address)
            .text(b", ")
            .text(what)
            .text(b" (")
            .text(kernel_why(error))
            .text(b")")
            .say();
    };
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
    place(Line::new().text(b"wifi: card at "), address)
        .text(b", ")
        .decimal(claim.registers / 1024)
        .text(match claim.interrupt {
            registry::Interrupt::MsiX => b" KiB of registers, msi-x" as &[u8],
            registry::Interrupt::Msi => b" KiB of registers, msi",
            registry::Interrupt::Polled => b" KiB of registers, no interrupt",
        })
        .say();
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

/// Ajoute `value` en hexadécimal, sur `bytes` octets.
fn hex(line: Line, value: u64, bytes: usize) -> Line {
    let all = value.to_be_bytes();
    let start = all.len().saturating_sub(bytes);
    all.get(start..)
        .unwrap_or(&[])
        .iter()
        .fold(line.text(b"0x"), |line, byte| line.hex(*byte))
}

/// Écrit au journal ce que disent les premiers registres :
/// de quoi voir une carte qui ne répond pas.
fn report(registers: &mut Registers) {
    let mut line = Line::new().text(b"wifi: registers");
    for (name, offset) in [
        (b" ISO " as &[u8], 0x00),
        (b" PW " as &[u8], 0x04),
        (b" CFG1 ", 0xF0),
        (b" PWR ", 0x3F0),
    ] {
        line = hex(line.text(name), u64::from(registers.read32(offset)), 4);
    }
    line.say();
}

fn why(error: Error) -> &'static [u8] {
    match error {
        Error::Absent => b"registers all ones",
        Error::Timeout => b"chip silent",
        Error::Corrupt => b"inconsistent data",
        Error::Unsupported => b"unsupported",
        Error::Rejected(2) => b"checksum refused",
        Error::Rejected(3) => b"security refused",
        Error::Rejected(_) => b"version refused",
    }
}

/// Identifie la puce, l'allume, lit l'efuse, démarre le micrologiciel,
/// ouvre la radio et déclare la station ; rend la carte prête à servir.
/// En cas d'échec, la carte est laissée éteinte (DMA arrêté, MAC
/// éteinte) et `None` est rendu.
fn open(mut registers: Registers, file: Option<&[u8]>) -> Option<(Card<'_, Registers>, Chip)> {
    let chip = match identify(&mut registers) {
        Ok(chip) => {
            Line::new()
                .text(b"wifi: RTL8851B, chip version ")
                .decimal(u64::from(chip.cv))
                .text(b", analog version ")
                .decimal(u64::from(chip.acv))
                .say();
            chip
        }
        Err(error) => {
            Line::new()
                .text(b"wifi: chip not identified (")
                .text(why(error))
                .text(b")")
                .say();
            // Version inconnue : rien n'est allumé, l'extinction prend le
            // chemin courant.
            shut(&mut registers, Chip { cv: 1, acv: 0 });
            return None;
        }
    };
    let chip = match power::on(&mut registers, chip) {
        Ok(chip) => {
            Line::new()
                .text(b"wifi: MAC powered on, chip version ")
                .decimal(u64::from(chip.cv))
                .say();
            chip
        }
        Err(error) => {
            Line::new()
                .text(b"wifi: power on failed (")
                .text(why(error))
                .text(b")")
                .say();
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
    Line::new()
        .text(b"wifi: firmware ")
        .decimal(u64::from(image.version()[0]))
        .text(b".")
        .decimal(u64::from(image.version()[1]))
        .text(b".")
        .decimal(u64::from(image.version()[2]))
        .text(b".")
        .decimal(u64::from(image.version()[3]))
        .text(b", ")
        .decimal(image.sections().len() as u64)
        .text(b" sections")
        .say();
    // Le DMA sert dès que le téléchargement commence, réussi ou non.
    let opened = match fwdl::boot(&mut registers, &image) {
        Ok(commands) => {
            say(b"wifi: firmware running\n");
            match info {
                Some((info, _)) => listen(&mut registers, Link::new(commands), file, &info, chip),
                None => None,
            }
        }
        Err(error) => {
            Line::new()
                .text(b"wifi: firmware not started (")
                .text(why(error))
                .text(b")")
                .say();
            None
        }
    };
    // `listen` ne réussit qu'avec l'efuse lu.
    match opened.zip(info) {
        Some(((link, started, mac), (info, tssi))) => {
            let power = Power::new(file, info.rfe_type, info.country).ok();
            if power.is_none() {
                say(b"wifi: no transmit power tables\n");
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
        Line::new()
            .text(b"wifi: DMA not stopped (")
            .text(why(error))
            .text(b")")
            .say();
    }
}

/// Dit au journal à quelle étape l'ouverture de la radio a échoué, et le
/// dernier registre lu.
fn radio_failed(registers: &Registers, failed: radio::Failed) {
    let line = Line::new()
        .text(b"wifi: radio start failed at ")
        .text(failed.step.as_bytes())
        .text(b" (")
        .text(why(failed.error))
        .text(b")");
    let line = hex(
        line.text(b", last register read "),
        u64::from(registers.last_read),
        4,
    );
    match registers.all_ones {
        Some(offset) => hex(line.text(b", last all-ones "), u64::from(offset), 4),
        None => line,
    }
    .say();
}

/// Écrit au journal un échec, avec le code d'un refus.
fn failed(what: &[u8], error: Error) {
    let line = Line::new()
        .text(b"wifi: ")
        .text(what)
        .text(b" failed (")
        .text(why(error))
        .text(b")");
    match error {
        Error::Rejected(code) => line.text(b", code ").decimal(u64::from(code)),
        _ => line,
    }
    .say();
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
            radio_failed(registers, failure);
            return None;
        }
    };
    if let Err(error) = started.calibration {
        Line::new()
            .text(b"wifi: rf calibration late (")
            .text(why(error))
            .text(b"), going on like Linux")
            .say();
    }
    say(b"wifi: radio listening\n");
    if let Err(error) = link.open_station(registers, &mut buffer, info.mac) {
        failed(b"station", error);
        return None;
    }
    Some((link, started, info.mac))
}

/// Balaye et écrit au journal ce qui a été entendu.
fn scan(card: &mut Card<'_, Registers>) -> bool {
    let mut heard = Heard::default();
    let scanned = card.scan(&mut heard);
    if scanned == Err(Error::Unsupported) {
        say(b"wifi: no scan while associated\n");
        return false;
    }
    Line::new()
        .text(b"wifi: heard ")
        .decimal(u64::from(heard.frames))
        .text(b" frames, ")
        .decimal(u64::from(heard.reports))
        .text(b" reports, ")
        .decimal(u64::from(heard.channels))
        .text(b" channels")
        .say();
    let count = card.found().unwrap_or(0);
    Line::new()
        .text(b"wifi: scan ")
        .text(if scanned.is_ok() {
            b"done"
        } else {
            b"cut short"
        })
        .text(b", ")
        .decimal(count as u64)
        .text(b" networks")
        .say();
    for network in card.networks() {
        print(network);
    }
    if let Err(error) = scanned {
        failed(b"scan", error);
    }
    card.found().is_some()
}

/// Les compteurs des trames de données, au journal.
fn counters(card: &Card<'_, Registers>) {
    let (data, released) = card.counters();
    Line::new()
        .text(b"wifi: data heard ")
        .decimal(u64::from(data.heard))
        .text(b", in ")
        .decimal(u64::from(data.received))
        .text(b" (eapol ")
        .decimal(u64::from(data.received_eapol))
        .text(b", bad ")
        .decimal(u64::from(data.refused))
        .text(b"), out ")
        .decimal(u64::from(data.sent))
        .text(b" (eapol ")
        .decimal(u64::from(data.sent_eapol))
        .text(b", bad ")
        .decimal(u64::from(data.not_sent))
        .text(b"), acked ")
        .decimal(u64::from(released.acked))
        .text(b", lost ")
        .decimal(u64::from(released.failed))
        .say();
}

/// Ce que le journal dit de l'association.
fn tell(card: &mut Card<'_, Registers>) {
    match card.news() {
        Some(News::Associated(aid)) => Line::new()
            .text(b"wifi: associated, aid ")
            .decimal(u64::from(aid))
            .say(),
        Some(News::Failed(why)) => {
            counters(card);
            let line = Line::new().text(b"wifi: association ended (");
            match why {
                Why::AuthTimeout => line.text(b"no authentication answer"),
                Why::AssocTimeout => line.text(b"no association answer"),
                Why::AuthRefused(code) => line
                    .text(b"authentication refused ")
                    .decimal(u64::from(code)),
                Why::AssocRefused(code) => {
                    line.text(b"association refused ").decimal(u64::from(code))
                }
                Why::BadAid => line.text(b"impossible aid"),
                Why::SentAway(code) => line.text(b"sent away, reason ").decimal(u64::from(code)),
            }
            .text(b")")
            .say();
        }
        Some(News::Broken(what, error)) => failed(what.as_bytes(), error),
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
        match handle_duplicate(self.handle, rights(Rights::READ), 0, 0) {
            Ok(double) => {
                let _ = handle_close(double);
                false
            }
            Err(error) => error == SysError::PeerClosed,
        }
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
                        failed(b"association", error);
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
                                say(b"wifi: keys installed\n");
                                true
                            }
                            Err(error) => {
                                failed(b"keys", error);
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
        counters(&card);
        let mut registers = card.stop();
        shut(&mut registers, chip);
    }
}

/// Une ligne du journal par réseau : nom (octets non imprimables
/// remplacés), point d'accès, canal, signal, sécurité.
fn print(network: &Network) {
    let mut line = Line::new().text(b"wifi: network \"");
    for byte in network.ssid() {
        let shown = if (0x20..0x7F).contains(byte) && *byte != b'"' {
            *byte
        } else {
            b'?'
        };
        line = line.text(&[shown]);
    }
    line = line.text(b"\" ");
    for (index, byte) in network.bssid.iter().enumerate() {
        if index > 0 {
            line = line.text(b":");
        }
        line = line.hex(*byte);
    }
    line = line.text(b" channel ").decimal(u64::from(network.channel));
    line = match network.signal {
        Some(dbm) => line.text(b" ").signed(i64::from(dbm)).text(b" dBm"),
        None => line.text(b" signal unknown"),
    };
    line.text(match network.security {
        Security::Open => b" open" as &[u8],
        Security::Legacy => b" wep-or-wpa1",
        Security::Rsn => b" rsn",
    })
    .say();
}

/// Le micrologiciel de cette puce dans le fichier de l'image de
/// démarrage ; `None`, avec la raison au journal, sinon.
fn recognize(file: &[u8], chip: Chip) -> Option<Image<'_>> {
    match firmware::select(file, chip.cv).and_then(Image::parse) {
        Ok(image) => Some(image),
        Err(error) => {
            Line::new()
                .text(b"wifi: firmware refused (")
                .text(why(error))
                .text(b")")
                .say();
            None
        }
    }
}

/// Lit l'efuse et écrit l'adresse MAC et le type de façade radio.
fn read_efuse(registers: &mut Registers) -> Option<(efuse::Info, efuse::Tssi)> {
    let mut physical = [0u8; efuse::PHYSICAL_SIZE];
    let mut logical = [0xFFu8; efuse::LOGICAL_SIZE];
    let decoded = efuse::read(registers, 0, &mut physical)
        .and_then(|()| efuse::logical(&physical, &mut logical));
    if let Err(error) = decoded {
        Line::new()
            .text(b"wifi: efuse not read (")
            .text(why(error))
            .text(b")")
            .say();
        return None;
    }
    let info = efuse::info(&logical);
    // La zone phycap (ajustements d'usine de la TSSI), lue par le même
    // accès ; illisible, elle compte pour vierge.
    let mut phycap = [0xFFu8; efuse::PHYCAP_SIZE];
    if let Err(error) = efuse::read(registers, efuse::PHYCAP_ADDR, &mut phycap) {
        phycap.fill(0xFF);
        Line::new()
            .text(b"wifi: phycap not read (")
            .text(why(error))
            .text(b")")
            .say();
    }
    let tssi = efuse::tssi(&logical, &phycap);
    let mut line = Line::new().text(b"wifi: address ");
    for (index, byte) in info.mac.iter().enumerate() {
        if index > 0 {
            line = line.text(b":");
        }
        line = line.hex(*byte);
    }
    line.text(b", RFE type ")
        .decimal(u64::from(info.rfe_type))
        .text(b", crystal ")
        .hex(info.xtal_cap)
        .say();
    Some((info, tssi))
}

/// Laisse la MAC éteinte, toujours, avant l'arrêt du pilote.
fn shut(registers: &mut Registers, chip: Chip) {
    match power::shutdown(registers, chip) {
        Ok(true) => say(b"wifi: MAC was on, switched off\n"),
        Ok(false) => say(b"wifi: MAC already off\n"),
        Err(error) => Line::new()
            .text(b"wifi: switch off failed (")
            .text(why(error))
            .text(b")")
            .say(),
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
            entry_refused_line(b"wifi", FIRMWARE_ENTRY.as_bytes(), refused)
                .text(b", exit ")
                .decimal(EXIT_KERNEL)
                .say();
            process_exit(EXIT_KERNEL)
        }
    };
    let file = image.as_ref().map(Sealed::bytes);
    match file {
        Some(file) => Line::new()
            .text(b"wifi: firmware file, ")
            .decimal(file.len() as u64)
            .text(b" bytes")
            .say(),
        None => say(b"wifi: no firmware in the boot image\n"),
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
            say(b"wifi: serving the card\n");
            Some((Server::wifi(card.mac()), card, chip))
        }
        // La carte est là mais éteinte : « en panne » à tout appel.
        Some(None) => {
            say(b"wifi: card left switched off, serving none\n");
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
    loop {
        #[cfg(feature = "essai-arret")]
        if now_ms() > trial_end && found.is_some() {
            say(b"wifi: trial over, card switched off\n");
            power_down(&mut found);
        }
        // Une poignée au plus est acceptée par message : la fenêtre.
        buffer.accept(1);
        let deadline = if found.is_some() {
            clock_now(0).map_or(u64::MAX, |now| now.saturating_add(SWEEP_NS))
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
                        say(b"wifi: client gone, its window released\n");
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
                    say(b"wifi: power down asked, card switched off\n");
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
