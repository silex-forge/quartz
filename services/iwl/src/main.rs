// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2005-2015, 2018-2026 Intel Corporation
// Copyright (C) 2013-2015 Intel Mobile Communications GmbH
// Copyright (C) 2015-2017 Intel Deutschland GmbH
//! Service de Basalte : le pilote Wi-Fi de la carte Intel AX211 CNVi
//! (`8086:7e40`), porté d'`iwlwifi`. Jalon J1 : identification.
//!
//! Il réclame au gestionnaire de périphériques la carte de son droit
//! (`registry:0x03028000`, l'AX211 seule), en projette le BAR 0, prend la
//! carte à la plateforme, réveille la MAC, lit la MAC, la radio et le
//! module radio compagnon (`quartz_iwlwifi::ident`), et écrit au journal
//! ce qu'il a lu et le micrologiciel qui irait à la carte, puis la rend
//! comme Linux quand son pilote s'en va (`ident::leave`). Il ne charge
//! encore aucun micrologiciel et ne réclame aucune page DMA : il répond
//! ensuite « en panne » à tout appel.
#![no_std]
#![no_main]

use basalte_manifest::Cap;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, INFO_NOTIFICATION, handle_close, message_info, process_exit,
    receive, reply,
};
use quartz_iwlwifi::ident::{self, Identity};
use quartz_iwlwifi::{Error, Host};
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{
    Buffer, Line, REGISTRY_TIMEOUT_NS, ScreenLink, place, say, unanswered, unanswered_line,
};
use quartz_wire::frames;
use quartz_wire::registry::{self, Claim, What};

/// Classe, sous-classe et interface d'un contrôleur réseau « autre ».
const CLASS_WIRELESS: u32 = 0x02_80_00;
/// Contrôleurs examinés, au plus.
const CARDS: u64 = 4;
/// Pages de l'arène DMA demandées : aucune au jalon J1, qui ne charge pas
/// de micrologiciel.
const DMA_PAGES: u64 = 0;
/// Pages des registres projetées, au plus : le BAR 0 fait 16 Kio.
const REGISTER_PAGES: u64 = 4;
/// Adresse des registres projetés.
const REGISTERS_VA: u64 = 372 << 30;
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

/// Réclame la première carte que le droit ouvre.
fn claim(link: &mut ScreenLink<'_>) -> Option<Claim> {
    for rank in 0..CARDS {
        match registry::claim(link, CLASS_WIRELESS, rank, DMA_PAGES) {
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
    say(b"iwl: no AX211 card, serving none\n");
    None
}

/// Réclame la carte et en projette les registres.
fn bring_up(link: &mut ScreenLink<'_>) -> Option<(Registers, u16)> {
    let claim = claim(link)?;
    let address = claim.address;
    let Ok(handle) = registry::take(link, &claim, What::Registers) else {
        place(Line::new().text(b"iwl: card at "), address)
            .text(b" refused (registers not given)")
            .say();
        return None;
    };
    let pages = (claim.registers / PAGE).min(REGISTER_PAGES);
    let Ok(registers) = Region::map(handle, REGISTERS_VA, pages, ACCESS_READ | ACCESS_WRITE) else {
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
    Some((Registers { registers }, address))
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
            let line = hex(Line::new().text(b"iwl: MAC type "), identity.mac_type());
            hex(line.text(b", radio type "), identity.rf_type())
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
    let Some(endpoint) = block.handle(Cap::Receive).map(u64::from) else {
        fail(b"no receive capability", EXIT_KERNEL)
    };
    let card = bring_up(&mut ScreenLink {
        endpoint: manager,
        buffer: &mut buffer,
        timeout: Some(REGISTRY_TIMEOUT_NS),
    });
    if let Some((mut registers, _)) = card {
        match ident::identify(&mut registers) {
            Ok(identity) => {
                report(&identity);
                // Rien d'autre à faire au jalon J1 : la carte est rendue.
                match ident::leave(&mut registers) {
                    Ok(()) => say(b"iwl: card given back (reset, MAC uninitialized)\n"),
                    Err(error) => Line::new()
                        .text(b"iwl: card not given back, ")
                        .text(why(error))
                        .say(),
                }
            }
            Err(error) => Line::new()
                .text(b"iwl: card not identified, ")
                .text(why(error))
                .say(),
        }
        say(b"iwl: identification only (J1), no firmware loaded, serving none\n");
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
