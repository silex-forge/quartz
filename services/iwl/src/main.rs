// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2003-2015, 2018-2026 Intel Corporation
// Copyright (C) 2013-2015 Intel Mobile Communications GmbH
// Copyright (C) 2015-2017 Intel Deutschland GmbH
//! Service de Basalte : le pilote Wi-Fi de la carte Intel AX211 CNVi
//! (`8086:7e40`), porté d'`iwlwifi`. Jalons J1 (identification) et J2
//! (micrologiciel chargé jusqu'à ALIVE).
//!
//! Il lit d'abord le micrologiciel, s'il y en a un : la seule entrée
//! `iwl_ucode` de l'image (`boot-entry:`), une fenêtre en lecture seule de
//! sa longueur exacte, vérifiée comme un fichier hostile
//! (`quartz_iwlwifi::ucode`) ; il en tire le nombre de pages DMA qu'il
//! faut. Il réclame au gestionnaire de périphériques la carte de son droit
//! (`registry:0x03028000`, l'AX211 seule) avec cette part de l'arène DMA,
//! en projette le BAR 0, prend la carte, lit la MAC, la radio et le module
//! radio compagnon (`quartz_iwlwifi::ident`), et la rend. Si la carte est
//! la paire « ma » B0 / « gf » A0 et que le micrologiciel est là, il le
//! démarre (`quartz_iwlwifi::boot`) jusqu'à son ALIVE, l'écrit au journal,
//! puis rend la carte comme Linux quand son pilote s'en va
//! (`ident::leave`). Il répond ensuite « en panne » à tout appel.
#![no_std]
#![no_main]
// Un nom réemployé pour une autre valeur a donné à la part DMA la taille
// des registres (0.38.0) : interdit dans ce service.
#![deny(clippy::shadow_unrelated)]

use basalte_manifest::Cap;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, INFO_NOTIFICATION, handle_close, memory_physical, message_info,
    process_exit, receive, reply,
};
use quartz_iwlwifi::boot::{self, Alive, Layout};
use quartz_iwlwifi::ident::{self, Identity};
use quartz_iwlwifi::ucode::{self, Part, Ucode};
use quartz_iwlwifi::{Dma, Error, Host};
use quartz_rt::device::{PAGE, Region, Sealed};
use quartz_rt::{
    Buffer, Line, REGISTRY_TIMEOUT_NS, ScreenLink, place, say, unanswered, unanswered_line,
};
use quartz_wire::frames;
use quartz_wire::registry::{self, Claim, What};

/// Classe, sous-classe et interface d'un contrôleur réseau « autre ».
const CLASS_WIRELESS: u32 = 0x02_80_00;
/// Contrôleurs examinés, au plus.
const CARDS: u64 = 4;
/// Pages des registres projetées, au plus : le BAR 0 fait 16 Kio.
const REGISTER_PAGES: u64 = 4;
/// Adresse des registres projetés.
const REGISTERS_VA: u64 = 372 << 30;
/// Adresse de la part DMA projetée.
const DMA_VA: u64 = 376 << 30;
/// Adresse de la fenêtre sur le micrologiciel.
const IMAGE_VA: u64 = 380 << 30;
/// Entrée de l'image qui porte le micrologiciel
/// (`iwlwifi-ma-b0-gf-a0-89.ucode`), posée par l'assemblage, jamais par
/// le dépôt.
const FIRMWARE_ENTRY: &str = "iwl_ucode";
/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 4;

fn fail(why: &[u8], code: u64) -> ! {
    say(b"iwl: FAILED ");
    say(why);
    say(b"\n");
    process_exit(code)
}

/// Les registres de la carte, projetés.
struct Registers {
    registers: Region,
}

impl Host for Registers {
    fn read32(&mut self, offset: u32) -> u32 {
        self.registers.read32(u64::from(offset))
    }

    fn write32(&mut self, offset: u32, value: u32) {
        self.registers.write32(u64::from(offset), value);
    }

    fn pause(&mut self, microseconds: u32) -> Result<u32, Error> {
        // Activement jusqu'à 0,5 ms, en dormant au-delà : les repos de
        // 25 ms et les pas de 1 ms rendent le cœur (`quartz_rt::pause`).
        let waited = quartz_rt::pause(u64::from(microseconds).saturating_mul(1000))
            .map_err(|_| Error::Clock)?;
        Ok(u32::try_from(waited / 1000).unwrap_or(u32::MAX))
    }
}

/// La carte et la part DMA, pour le démarrage.
struct Booting<'a> {
    registers: &'a mut Registers,
    memory: Region,
    physical: u64,
}

impl Host for Booting<'_> {
    fn read32(&mut self, offset: u32) -> u32 {
        self.registers.read32(offset)
    }

    fn write32(&mut self, offset: u32, value: u32) {
        self.registers.write32(offset, value);
    }

    fn pause(&mut self, microseconds: u32) -> Result<u32, Error> {
        self.registers.pause(microseconds)
    }
}

impl Dma for Booting<'_> {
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

/// Réclame la première carte que le droit ouvre, avec `pages` pages DMA ;
/// sans carte, le service s'arrête.
fn claim(link: &mut ScreenLink<'_>, pages: u64) -> Option<Claim> {
    for rank in 0..CARDS {
        match registry::claim(link, CLASS_WIRELESS, rank, pages) {
            Ok(Some(claim)) => return Some(claim),
            Ok(None) => break,
            Err(registry::Error::Link(error)) if unanswered(error) => {
                unanswered_line(b"iwl", b"device manager", error, link.buffer.waited_ms())
                    .text(b", serving none")
                    .say();
                return None;
            }
            Err(_) => {}
        }
    }
    // Rien à servir et rien de tenu : le service s'arrête (code 0, « init:
    // iwl ended ») au lieu d'attendre des appels.
    say(b"iwl: no AX211 card, stopping\n");
    process_exit(0)
}

/// Réclame la carte et en projette les registres, et la part DMA si
/// `pages` n'est pas nul.
fn bring_up(link: &mut ScreenLink<'_>, pages: u64) -> Option<(Registers, Option<(Region, u64)>)> {
    let claim = claim(link, pages)?;
    let address = claim.address;
    let Ok(handle) = registry::take(link, &claim, What::Registers) else {
        place(Line::new().text(b"iwl: card at "), address)
            .text(b" refused (registers not given)")
            .say();
        return None;
    };
    // Pages de registres, à part des pages DMA (`pages`) : sous un même
    // nom, elles remplaçaient la part DMA demandée par les 4 pages du BAR
    // (0.38.0, vu sur la vraie carte : « card at …, 4 DMA pages »).
    let register_pages = (claim.registers / PAGE).min(REGISTER_PAGES);
    let Ok(registers) = Region::map(
        handle,
        REGISTERS_VA,
        register_pages,
        ACCESS_READ | ACCESS_WRITE,
    ) else {
        place(Line::new().text(b"iwl: card at "), address)
            .text(b" refused (registers not mapped)")
            .say();
        let _ = handle_close(handle);
        return None;
    };
    place(Line::new().text(b"iwl: card at "), address)
        .text(b", ")
        .decimal(claim.registers / 1024)
        .text(b" KiB of registers")
        .say();
    // La part DMA : sans elle, la carte n'est qu'identifiée.
    let memory = (pages > 0).then(|| dma(link, &claim, pages)).flatten();
    if pages > 0 && memory.is_none() {
        say(b"iwl: DMA pages not given, identification only\n");
    }
    Some((Registers { registers }, memory))
}

/// Prend la part DMA de `claim`, en projette `pages` pages et donne son
/// adresse de bus.
fn dma(link: &mut ScreenLink<'_>, claim: &Claim, pages: u64) -> Option<(Region, u64)> {
    if claim.dma_pages < pages {
        return None;
    }
    let handle = registry::take(link, claim, What::Dma).ok()?;
    let mapped = memory_physical(handle).and_then(|physical| {
        Region::map(handle, DMA_VA, pages, ACCESS_READ | ACCESS_WRITE)
            .map(|memory| (memory, physical))
    });
    let Ok((memory, physical)) = mapped else {
        let _ = handle_close(handle);
        return None;
    };
    place(Line::new().text(b"iwl: card at "), claim.address)
        .text(b", ")
        .decimal(pages)
        .text(b" DMA pages")
        .say();
    Some((memory, physical))
}

const fn file_why(error: ucode::Error) -> &'static [u8] {
    match error {
        ucode::Error::Short => b"shorter than its header",
        ucode::Error::Magic => b"not an iwlwifi TLV file",
        ucode::Error::Truncated => b"a TLV runs past the end",
        ucode::Error::Section => b"a malformed or misplaced section",
        ucode::Error::TooMany => b"more than 64 sections in a part",
        ucode::Error::Duplicate => b"a repeated IML or paging size",
        ucode::Error::Paging => b"a bad paging size",
        ucode::Error::Missing => b"no IML, LMAC or UMAC",
    }
}

/// Vérifie le micrologiciel et compte les pages DMA qu'il demande.
fn firmware(file: Option<&[u8]>) -> Option<(Ucode<'_>, u64)> {
    let Some(file) = file else {
        say(b"iwl: no firmware in the boot image\n");
        return None;
    };
    let line = Line::new()
        .text(b"iwl: firmware file, ")
        .decimal(file.len() as u64)
        .text(b" bytes");
    let ucode = match Ucode::parse(file) {
        Ok(ucode) => ucode,
        Err(error) => {
            line.text(b", refused (")
                .text(file_why(error))
                .text(b")")
                .say();
            return None;
        }
    };
    let pages = Layout::of(&ucode)
        .and_then(|layout| u64::try_from(layout.pages()).ok())
        .unwrap_or(u64::MAX);
    let line = line
        .text(b", version ")
        .decimal(u64::from(ucode.version))
        .text(b", IML ")
        .decimal(ucode.iml.len() as u64)
        .text(b" bytes, sections ")
        .decimal(ucode.count(Part::Lmac) as u64)
        .text(b"/")
        .decimal(ucode.count(Part::Umac) as u64)
        .text(b"/")
        .decimal(ucode.count(Part::Paging) as u64);
    if pages > registry::DMA_PAGES_MAX {
        // Deux lignes : à la suite de la première, le refus passait les
        // 120 octets d'une ligne et perdait sa fin (scripts/lignes-iwl.py).
        line.say();
        Line::new()
            .text(b"iwl: firmware needs more than ")
            .decimal(registry::DMA_PAGES_MAX)
            .text(b" DMA pages, not loaded")
            .say();
        return None;
    }
    line.text(b", ").decimal(pages).text(b" DMA pages").say();
    Some((ucode, pages))
}

/// Ajoute `value` en hexadécimal sur huit chiffres.
fn hex(line: Line, value: u32) -> Line {
    value
        .to_be_bytes()
        .iter()
        .fold(line.text(b"0x"), |line, byte| line.hex(*byte))
}

/// Écrit ce que la carte a dit d'elle.
fn report(identity: &Identity) {
    let line = hex(Line::new().text(b"iwl: hw rev "), identity.hw_rev);
    let line = hex(line.text(b", rf id "), identity.hw_rf_id);
    let line = hex(line.text(b", crf id "), identity.crf_id);
    let line = hex(line.text(b", cnv id "), identity.cnv_id);
    hex(line.text(b", wfpm "), identity.wfpm_id).say();
    match identity.firmware() {
        Ok(name) => Line::new()
            .text(b"iwl: MAC ma, radio gf, firmware ")
            .text(name.as_bytes())
            .say(),
        Err(_) => {
            let other = hex(Line::new().text(b"iwl: MAC type "), identity.mac_type());
            hex(other.text(b", radio type "), identity.rf_type())
                .text(b", not served by this driver")
                .say();
        }
    }
}

const fn why(error: Error) -> &'static [u8] {
    match error {
        Error::Absent => b"registers all ones, no card",
        Error::Timeout => b"the card did not answer in time",
        Error::Unsupported => b"unknown companion radio",
        Error::Clock => b"a wait was refused",
        Error::Memory => b"the DMA part does not hold the firmware",
        Error::Firmware => b"the card answered out of bounds",
    }
}

/// Écrit ce que le micrologiciel a dit en démarrant.
fn report_alive(alive: &Alive) {
    let line = if alive.ok() {
        Line::new().text(b"iwl: firmware ALIVE, LMAC ")
    } else {
        hex(
            Line::new().text(b"iwl: firmware answered status "),
            u32::from(alive.status),
        )
        .text(b", not alive, LMAC ")
    };
    line.decimal(u64::from(alive.major))
        .text(b".")
        .decimal(u64::from(alive.minor))
        .text(if alive.iml_done {
            b", image loader done" as &[u8]
        } else {
            b", image loader not seen"
        })
        .say();
}

/// Rend la carte et le dit.
fn give_back(registers: &mut Registers) {
    said_left(ident::leave(registers));
}

/// Dit ce qu'a donné le départ de la carte : « NOT given back » en
/// capitales, que le banc cherche.
fn said_left(left: Result<(), Error>) {
    match left {
        Ok(()) => say(b"iwl: card given back (reset, MAC uninitialized)\n"),
        Err(error) => Line::new()
            .text(b"iwl: card NOT given back, ")
            .text(why(error))
            .say(),
    }
}

/// Démarre le micrologiciel jusqu'à ALIVE, puis rend la carte.
/// Vrai si le micrologiciel s'est dit en vie (ALIVE, état bon).
fn load(registers: &mut Registers, memory: (Region, u64), ucode: &Ucode<'_>, hw_rev: u32) -> bool {
    let (memory, physical) = memory;
    let mut booting = Booting {
        registers,
        memory,
        physical,
    };
    match boot::start(&mut booting, ucode, hw_rev) {
        Ok(alive) => {
            report_alive(&alive);
            give_back(booting.registers);
            alive.ok()
        }
        // Le départ est déjà tenté ; il reste à le dire.
        Err(failed) => {
            Line::new()
                .text(b"iwl: firmware not started, ")
                .text(why(failed.cause))
                .say();
            if let Some(left) = failed.left {
                said_left(left);
            }
            false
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
    // Le micrologiciel, par la seule entrée que le manifeste donne : une
    // fenêtre en lecture seule sur ses pages, de sa longueur exacte, jamais
    // copiée. Entrée absente ou vide : pas de micrologiciel.
    let image = block
        .entry(FIRMWARE_ENTRY)
        .and_then(|grant| Sealed::map_entry(u64::from(grant.handle?), IMAGE_VA, grant.bytes));
    let loaded = firmware(image.as_ref().map(Sealed::bytes));
    let Some(endpoint) = block.handle(Cap::Receive).map(u64::from) else {
        fail(b"no receive capability", EXIT_KERNEL)
    };
    let pages = loaded.as_ref().map_or(0, |(_, pages)| *pages);
    let card = bring_up(
        &mut ScreenLink {
            endpoint: manager,
            buffer: &mut buffer,
            timeout: Some(REGISTRY_TIMEOUT_NS),
        },
        pages,
    );
    if let Some((mut registers, memory)) = card {
        match ident::identify(&mut registers) {
            Ok(identity) => {
                report(&identity);
                // La carte est rendue, puis reprise par le démarrage.
                give_back(&mut registers);
                match (identity.firmware(), loaded, memory) {
                    (Ok(_), Some((ucode, _)), Some(memory)) => {
                        // 0.38.0 l'écrivait même sans ALIVE (vu sur la vraie
                        // carte) : la ligne suit ce que `load` a vu.
                        if load(&mut registers, memory, &ucode, identity.hw_rev) {
                            say(b"iwl: firmware loaded up to ALIVE (J2), serving none\n");
                        } else {
                            say(b"iwl: firmware NOT loaded (J2 failed), serving none\n");
                        }
                    }
                    _ => say(b"iwl: identification only, no firmware loaded, serving none\n"),
                }
            }
            Err(error) => Line::new()
                .text(b"iwl: card not identified, ")
                .text(why(error))
                .text(b", serving none")
                .say(),
        }
    }
    loop {
        // Aucune poignée n'est acceptée : rien n'est encore servi.
        buffer.accept(0);
        let message = match receive(endpoint, u64::MAX) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => continue,
            Ok(message) => message,
            Err(_) => fail(b"receive", EXIT_KERNEL),
        };
        let _ = message.label;
        // Un appelant mort entre-temps n'attend plus de réponse.
        let _ = reply(
            message_info(0, 0, frames::LABEL, false),
            frames::status(frames::STATUS_DEVICE),
        );
    }
}
