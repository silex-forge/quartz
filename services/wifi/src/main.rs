// SPDX-License-Identifier: BSD-3-Clause
// Copyright(c) 2019-2026 Realtek Corporation
//! Pilote Wi-Fi de Quartz, service de Basalte : la carte PCIe RTL8851BE
//! (Realtek, famille `rtw89`), logique portée dans `quartz-rtw89`.
//!
//! ```text
//! caps = [receive, registry:0x4, log]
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
//! (adresse MAC, type de façade radio), puis laisse la MAC éteinte
//! (séquence d'extinction de `rtw89`) et s'arrête. Il n'a pas encore de
//! protocole : son point de réception ne sert pas.
//!
//! Sans IOMMU, la carte peut lire et écrire toute la mémoire physique.
#![no_std]
#![no_main]

use basalte_manifest::Cap;
use basalte_sys::{ACCESS_READ, ACCESS_WRITE, handle_close, process_exit, spin_delay};
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{Buffer, Line, ScreenLink, place, say};
use quartz_rtw89::{Chip, Error, Host, efuse, identify, power};
use quartz_wire::registry::{self, Claim, What};

/// Classe, sous-classe et interface d'un contrôleur réseau « autre ».
const CLASS_WIRELESS: u32 = 0x02_80_00;
/// Contrôleurs examinés, au plus.
const CARDS: u64 = 4;
/// Pages de l'arène DMA demandées : les anneaux et le micrologiciel en
/// morceaux, plus tard.
const DMA_PAGES: u64 = 256;
/// Pages des registres projetées, au plus : le BAR fait 1 Mio.
const REGISTER_PAGES: u64 = 256;
/// Adresse des registres projetés.
const REGISTERS_VA: u64 = 372 << 30;
/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 4;

fn fail(why: &[u8], code: u64) -> ! {
    say(b"wifi: FAILED ");
    say(why);
    say(b"\n");
    process_exit(code)
}

/// Les registres de la carte, projetés.
struct Registers(Region);

impl Host for Registers {
    fn read32(&mut self, offset: u32) -> u32 {
        self.0.read32(u64::from(offset))
    }

    fn write32(&mut self, offset: u32, value: u32) {
        self.0.write32(u64::from(offset), value);
    }

    fn read8(&mut self, offset: u32) -> u8 {
        self.0.read8_exact(u64::from(offset))
    }

    fn write8(&mut self, offset: u32, value: u8) {
        self.0.write8(u64::from(offset), value);
    }

    fn pause(&mut self, microseconds: u32) {
        let _ = spin_delay(u64::from(microseconds).saturating_mul(1000));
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
    place(Line::new().text(b"wifi: card at "), address)
        .text(b", ")
        .decimal(claim.registers / 1024)
        .text(match claim.interrupt {
            registry::Interrupt::MsiX => b" KiB of registers, msi-x" as &[u8],
            registry::Interrupt::Msi => b" KiB of registers, msi",
            registry::Interrupt::Polled => b" KiB of registers, no interrupt",
        })
        .say();
    let mut registers = Registers(region);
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
    }
}

/// Identifie la puce, l'allume, lit l'efuse, puis la laisse éteinte : la MAC est éteinte
/// comme Linux le fait en retirant la carte. Le pilote ne s'arrête
/// qu'après.
fn serve(registers: &mut Registers) {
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
            chip
        }
    };
    read_efuse(registers);
    shut(registers, chip);
}

/// Lit l'efuse et écrit l'adresse MAC et le type de façade radio.
fn read_efuse(registers: &mut Registers) {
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
        return;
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
        .say();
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
    if let Some((mut registers, _)) = bring_up(&mut ScreenLink {
        endpoint: manager,
        buffer: &mut buffer,
    }) {
        serve(&mut registers);
    }
    say(b"wifi: driver stopped\n");
    process_exit(0)
}
