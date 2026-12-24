// SPDX-License-Identifier: BSD-3-Clause
//! Tout ce que le pilote Wi-Fi écrit au journal, et rien ailleurs
//! (`scripts/lignes-wifi.py` y veille) : le journal se lit dans le
//! Terminal, et une capture se partage (essai sur matériel réel du
//! 2026-12-24).
//!
//! Jamais un nom de réseau (sa longueur), jamais une adresse entière,
//! jamais le contenu d'une trame ni d'une clé. Un texte libre est
//! `'static` : rien de ce que la carte entend ne peut s'y glisser.

use crate::card::Counters;
use basalte_sys::Error as SysError;
use quartz_80211::discreet;
use quartz_80211::networks::Network;
use quartz_80211::sme::Why;
use quartz_rt::device::EntryRefused;
use quartz_rt::{Line, entry_refused_line, kernel_why, place, unanswered_line};
use quartz_rtw89::station::Heard;
use quartz_rtw89::tx::Released;
use quartz_rtw89::{Chip, Error, efuse, radio};
use quartz_wire::discreet::masked;
use quartz_wire::registry::Interrupt;

fn line(text: &'static [u8]) -> Line {
    Line::new().text(b"wifi: ").text(text)
}

/// Une phrase fixe.
pub fn say(text: &'static [u8]) {
    line(text).say();
}

/// Le pilote s'arrête.
pub fn failed_service(why: &'static [u8]) {
    line(b"FAILED ").text(why).say();
}

const fn why(error: Error) -> &'static [u8] {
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

/// Une étape manquée et sa raison : `wifi: <what> (<why>)`.
pub fn missed(what: &'static [u8], error: Error) {
    line(what).text(b" (").text(why(error)).text(b")").say();
}

/// Un échec de la carte en service, avec le code d'un refus.
pub fn failed(what: &'static str, error: Error) {
    let line = line(what.as_bytes())
        .text(b" failed (")
        .text(why(error))
        .text(b")");
    match error {
        Error::Rejected(code) => line.text(b", code ").decimal(u64::from(code)),
        _ => line,
    }
    .say();
}

/// Le gestionnaire de périphériques n'a pas répondu.
pub fn manager_unanswered(error: SysError, waited_ms: u64) {
    unanswered_line(b"wifi", b"device manager", error, waited_ms)
        .text(b", serving none")
        .say();
}

/// L'entrée du micrologiciel est là, mais refusée.
pub fn entry_refused(name: &'static str, refused: EntryRefused, exit: u64) {
    entry_refused_line(b"wifi", name.as_bytes(), refused)
        .text(b", exit ")
        .decimal(exit)
        .say();
}

/// Longueur du fichier du micrologiciel.
pub fn firmware_file(bytes: usize) {
    line(b"firmware file, ")
        .decimal(bytes as u64)
        .text(b" bytes")
        .say();
}

/// Une part de la carte que le gestionnaire n'a pas donnée.
pub fn card_refused(at: u16, why: &'static [u8]) {
    place(line(b"card at "), at)
        .text(b" refused (")
        .text(why)
        .text(b")")
        .say();
}

/// Un refus du noyau (table des poignées pleine, quota) se dit avec sa
/// raison, jamais comme une part que le gestionnaire n'a pas donnée
/// (0.39.0, relecture).
pub fn kernel_refused(at: u16, what: &'static [u8], error: SysError) {
    place(line(b"FAILED card at "), at)
        .text(b", ")
        .text(what)
        .text(b" (")
        .text(kernel_why(error))
        .text(b")")
        .say();
}

/// La carte confiée.
pub fn card(at: u16, register_bytes: u64, interrupt: Interrupt) {
    place(line(b"card at "), at)
        .text(b", ")
        .decimal(register_bytes / 1024)
        .text(match interrupt {
            Interrupt::MsiX => b" KiB of registers, msi-x" as &[u8],
            Interrupt::Msi => b" KiB of registers, msi",
            Interrupt::Polled => b" KiB of registers, no interrupt",
        })
        .say();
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

/// Les premiers registres : de quoi voir une carte qui ne répond pas.
pub fn registers(values: [(&'static [u8], u32); 4]) {
    values
        .iter()
        .fold(line(b"registers"), |line, (name, value)| {
            hex(line.text(name), u64::from(*value), 4)
        })
        .say();
}

/// La puce reconnue.
pub fn chip(chip: Chip) {
    line(b"RTL8851B, chip version ")
        .decimal(u64::from(chip.cv))
        .text(b", analog version ")
        .decimal(u64::from(chip.acv))
        .say();
}

/// La MAC allumée.
pub fn powered(chip: Chip) {
    line(b"MAC powered on, chip version ")
        .decimal(u64::from(chip.cv))
        .say();
}

/// Le micrologiciel choisi dans son fichier.
pub fn firmware(version: [u8; 4], sections: usize) {
    let [a, b, c, d] = version;
    line(b"firmware ")
        .decimal(u64::from(a))
        .text(b".")
        .decimal(u64::from(b))
        .text(b".")
        .decimal(u64::from(c))
        .text(b".")
        .decimal(u64::from(d))
        .text(b", ")
        .decimal(sections as u64)
        .text(b" sections")
        .say();
}

/// Ce que l'efuse dit de la carte : la moitié de son adresse seulement.
pub fn efuse(info: &efuse::Info) {
    line(b"address ")
        .text(&masked(info.mac))
        .text(b", RFE type ")
        .decimal(u64::from(info.rfe_type))
        .text(b", crystal ")
        .hex(info.xtal_cap)
        .say();
}

/// L'étape où l'ouverture de la radio a échoué, et le dernier registre lu.
pub fn radio_failed(last_read: u32, all_ones: Option<u32>, failed: &radio::Failed) {
    let line = line(b"radio start failed at ")
        .text(failed.step.as_bytes())
        .text(b" (")
        .text(why(failed.error))
        .text(b")");
    let line = hex(line.text(b", last register read "), u64::from(last_read), 4);
    match all_ones {
        Some(offset) => hex(line.text(b", last all-ones "), u64::from(offset), 4),
        None => line,
    }
    .say();
}

/// Une calibration que la carte n'a pas finie à temps.
pub fn calibration_late(error: Error) {
    line(b"rf calibration late (")
        .text(why(error))
        .text(b"), going on like Linux")
        .say();
}

/// Ce que le balayage a entendu, en nombres.
pub fn heard(heard: &Heard) {
    line(b"heard ")
        .decimal(u64::from(heard.frames))
        .text(b" frames, ")
        .decimal(u64::from(heard.reports))
        .text(b" reports, ")
        .decimal(u64::from(heard.channels))
        .text(b" channels")
        .say();
}

/// La fin du balayage et le nombre de réseaux.
pub fn scanned(done: bool, networks: usize) {
    line(b"scan ")
        .text(if done { b"done" } else { b"cut short" })
        .text(b", ")
        .decimal(networks as u64)
        .text(b" networks")
        .say();
}

/// Ajoute à `line` ce qu'écrit une fonction de [`discreet`].
fn with(mut line: Line, write: impl FnOnce(&mut dyn FnMut(&[u8]))) -> Line {
    write(&mut |piece| line = core::mem::take(&mut line).text(piece));
    line
}

/// Un réseau du balayage, au rang `rank` : la longueur de son nom, la
/// moitié de l'adresse de son point d'accès.
pub fn network(rank: usize, seen: &Network) {
    with(line(b""), |mut out| discreet::network(rank, seen, &mut out)).say();
}

/// Une trame EAPOL, sans rien de secret ([`discreet::eapol`]).
pub fn eapol(what: &'static [u8], frame: &[u8], eth: &[u8]) {
    with(line(what), |mut out| discreet::eapol(frame, eth, &mut out)).say();
}

/// Associé, sous ce numéro.
pub fn associated(aid: u16) {
    line(b"associated, aid ").decimal(u64::from(aid)).say();
}

/// L'association est finie.
pub fn association_ended(why: Why) {
    let line = line(b"association ended (");
    match why {
        Why::AuthTimeout => line.text(b"no authentication answer"),
        Why::AssocTimeout => line.text(b"no association answer"),
        Why::AuthRefused(code) => line
            .text(b"authentication refused ")
            .decimal(u64::from(code)),
        Why::AssocRefused(code) => line.text(b"association refused ").decimal(u64::from(code)),
        Why::BadAid => line.text(b"impossible aid"),
        Why::SentAway(code) => line.text(b"sent away, reason ").decimal(u64::from(code)),
    }
    .text(b")")
    .say();
}

/// Les compteurs des trames de données.
pub fn counters(data: Counters, released: Released) {
    line(b"data heard ")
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
