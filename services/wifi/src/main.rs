// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
//! Pilote Wi-Fi de Quartz, service de Basalte : la carte PCIe RTL8851BE
//! (Realtek, famille `rtw89`), logique portée dans `quartz-rtw89`.
//!
//! ```text
//! caps = [receive, registry:0x4, log, boot-image]
//! ```
//!
//! Il ne tient aucune racine du matériel. Il réclame au gestionnaire de
//! périphériques (`quartz_wire::registry`, classe de base `0x02` permise
//! par le masque du manifeste) les contrôleurs réseau « autres » (classe
//! `02.80.00`, celle des cartes Wi-Fi), en reçoit les registres (le BAR 2
//! de la carte, 1 Mio) et une part de l'arène DMA, puis identifie la puce.
//!
//! Ce qu'il fait aujourd'hui : il trouve la carte, lit ses registres,
//! écrit au journal la version de la puce, allume la MAC, lit l'efuse
//! (adresse MAC, type de façade radio, réglage du quartz), démarre le
//! micrologiciel lu dans l'image de démarrage, ouvre la radio (tables BB
//! et RF, calibrations de l'initialisation, canal 1), déclare une station
//! sans lien, fait faire au micrologiciel un balayage passif des 38 canaux
//! et écrit au journal chaque réseau entendu (SSID, BSSID, canal, signal,
//! sécurité). Il arrête ensuite le DMA, laisse la MAC éteinte (séquence
//! d'extinction de `rtw89`) et s'arrête. Il n'a pas encore de protocole :
//! son point de réception ne sert pas.
//!
//! Sans IOMMU, la carte peut lire et écrire toute la mémoire physique.
#![no_std]
#![no_main]

use basalte_manifest::Cap;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, handle_close, memory_physical, process_exit, spin_delay,
};
use quartz_rt::device::{PAGE, Region, Sealed};
use quartz_rt::{Buffer, Line, ScreenLink, place, say};
use quartz_rtw89::firmware::{self, Image};
use quartz_rtw89::scan::{Network, Networks, Security};
use quartz_rtw89::station::{self, Heard, Link};
use quartz_rtw89::{Chip, Dma, Error, Host, efuse, fwdl, identify, pci, power, radio};
use quartz_wire::registry::{self, Claim, What};

/// Classe, sous-classe et interface d'un contrôleur réseau « autre ».
const CLASS_WIRELESS: u32 = 0x02_80_00;
/// Contrôleurs examinés, au plus.
const CARDS: u64 = 4;
/// Pages de l'arène DMA demandées : anneaux, tampons des commandes et de
/// la réception (`quartz_rtw89::pci::DMA_BYTES`).
const DMA_PAGES: u64 = 256;
/// Adresse de la mémoire DMA projetée.
const DMA_VA: u64 = 376 << 30;
/// Pages des registres projetées, au plus : le BAR fait 1 Mio.
const REGISTER_PAGES: u64 = 256;
/// Adresse des registres projetés.
const REGISTERS_VA: u64 = 372 << 30;
/// Adresse de l'image de démarrage projetée.
const IMAGE_VA: u64 = 380 << 30;
/// Entrée de l'image qui porte le micrologiciel (`rtw8851b_fw-1.bin`).
const FIRMWARE_ENTRY: &str = "rtw8851b_fw";
/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 4;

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
        let _ = spin_delay(u64::from(microseconds).saturating_mul(1000));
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
    let Ok(handle) = registry::take(link, &claim, What::Registers) else {
        refuse(b"registers not given");
        return None;
    };
    let pages = (claim.registers / PAGE).min(REGISTER_PAGES);
    let Ok(region) = Region::map(handle, REGISTERS_VA, pages, ACCESS_READ | ACCESS_WRITE) else {
        refuse(b"registers not mapped");
        let _ = handle_close(handle);
        return None;
    };
    let memory = registry::take(link, &claim, What::Dma)
        .ok()
        .and_then(|dma| {
            let physical = memory_physical(dma).ok()?;
            let memory = Region::map(dma, DMA_VA, DMA_PAGES, ACCESS_READ | ACCESS_WRITE).ok()?;
            Some((memory, physical))
        });
    let Some((memory, physical)) = memory else {
        refuse(b"DMA pages not given");
        return None;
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

/// Identifie la puce, l'allume, lit l'efuse, puis la laisse éteinte : la MAC est éteinte
/// comme Linux le fait en retirant la carte. Le pilote ne s'arrête
/// qu'après.
fn serve(registers: &mut Registers, file: Option<&[u8]>) {
    let chip = match identify(registers) {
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
            shut(registers, Chip { cv: 1, acv: 0 });
            return;
        }
    };
    let chip = match power::on(registers, chip) {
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
            shut(registers, chip);
            return;
        }
    };
    let info = read_efuse(registers);
    // Le DMA a servi dès que le téléchargement a commencé, réussi ou non.
    let dma_used = if let Some((file, image)) =
        file.and_then(|file| recognize(file, chip).map(|image| (file, image)))
    {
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
        match fwdl::boot(registers, &image) {
            Ok(commands) => {
                say(b"wifi: firmware running\n");
                if let Some(info) = info {
                    listen(registers, Link::new(commands), file, info, chip);
                }
            }
            Err(error) => Line::new()
                .text(b"wifi: firmware not started (")
                .text(why(error))
                .text(b")")
                .say(),
        }
        true
    } else {
        false
    };
    if dma_used {
        // Le DMA arrêté avant l'extinction : la carte ne touche plus à la
        // mémoire.
        if let Err(error) = pci::deinit(registers) {
            Line::new()
                .text(b"wifi: DMA not stopped (")
                .text(why(error))
                .text(b")")
                .say();
        }
    }
    shut(registers, chip);
}

/// Met la carte en écoute, déclare la station, balaye une fois et écrit
/// au journal les réseaux entendus.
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

fn listen(registers: &mut Registers, mut link: Link, file: &[u8], info: efuse::Info, chip: Chip) {
    let mut buffer: station::Buffer = [0; pci::RX_BUFFER_BYTES];
    let step = |what: &[u8], result: Result<(), Error>| match result {
        Ok(()) => true,
        Err(error) => {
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
            false
        }
    };
    let started = radio::start(registers, &mut link, &mut buffer, file, &info, chip.cv);
    let started = match started {
        Ok(started) => started,
        Err(failed) => {
            radio_failed(registers, failed);
            return;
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
    match link.station(registers, &mut buffer, info.mac) {
        // Codes de retour que Linux ne lit pas : notés s'ils ne sont pas nuls.
        Ok(codes) if codes != [0; 3] => {
            let line = Line::new().text(b"wifi: station codes");
            codes
                .iter()
                .fold(line, |line, code| line.text(b" ").decimal(u64::from(*code)))
                .say();
        }
        Ok(_) => {}
        Err(error) => {
            step(b"station", Err(error));
            return;
        }
    }
    let mut networks = Networks::new();
    let mut heard = Heard::default();
    let scanned = link.scan(registers, &mut buffer, &mut heard, |network| {
        networks.add(network);
    });
    Line::new()
        .text(b"wifi: heard ")
        .decimal(u64::from(heard.frames))
        .text(b" frames, ")
        .decimal(u64::from(heard.reports))
        .text(b" reports, ")
        .decimal(u64::from(heard.messages))
        .text(b" messages, ")
        .decimal(u64::from(heard.channels))
        .text(b" channels, ")
        .decimal(u64::from(heard.others))
        .text(b" others")
        .say();
    for (cat, class, func, w2) in heard.first.iter().take(heard.messages as usize) {
        let line = Line::new()
            .text(b"wifi: message ")
            .decimal(u64::from(*cat))
            .text(b".")
            .decimal(u64::from(*class))
            .text(b".")
            .decimal(u64::from(*func));
        hex(line.text(b" "), u64::from(*w2), 4).say();
    }
    // Où en sont les anneaux de réception : paquets pris et index bruts.
    let [rxq, rpq] = link.taken();
    let line = Line::new()
        .text(b"wifi: rx taken ")
        .decimal(u64::from(rxq))
        .text(b" ")
        .decimal(u64::from(rpq));
    let line = hex(line.text(b", RXQ "), u64::from(registers.read32(0x1050)), 4);
    hex(line.text(b" RPQ "), u64::from(registers.read32(0x1054)), 4).say();
    Line::new()
        .text(b"wifi: scan ")
        .text(if scanned.is_ok() {
            b"done"
        } else {
            b"cut short"
        })
        .text(b", ")
        .decimal(networks.len() as u64)
        .text(b" networks")
        .say();
    for network in networks.iter() {
        print(network);
    }
    if networks.lost() > 0 {
        Line::new()
            .text(b"wifi: ")
            .decimal(u64::from(networks.lost()))
            .text(b" more access points not kept")
            .say();
    }
    step(b"scan", scanned);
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
fn read_efuse(registers: &mut Registers) -> Option<efuse::Info> {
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
    Some(info)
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
    // Le micrologiciel, lu dans l'image de démarrage : jamais copié.
    let image = block
        .handle(Cap::BootImage)
        .and_then(|handle| Sealed::map(u64::from(handle), IMAGE_VA));
    let file = image.as_ref().and_then(|image| {
        let parsed = basalte_bootimg::Image::parse(image.bytes()).ok()?;
        parsed
            .find(FIRMWARE_ENTRY)
            .map(|entry| parsed.bytes(&entry))
    });
    match file {
        Some(file) => Line::new()
            .text(b"wifi: firmware file, ")
            .decimal(file.len() as u64)
            .text(b" bytes")
            .say(),
        None => say(b"wifi: no firmware in the boot image\n"),
    }
    if let Some((mut registers, _)) = bring_up(&mut ScreenLink {
        endpoint: manager,
        buffer: &mut buffer,
    }) {
        serve(&mut registers, file);
    }
    say(b"wifi: driver stopped\n");
    process_exit(0)
}
