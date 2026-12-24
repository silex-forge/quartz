// SPDX-License-Identifier: BSD-3-Clause
//! Ce qu'un pilote Wi-Fi peut écrire d'un réseau, d'une adresse ou d'une
//! trame : le journal se lit dans le Terminal, et une sortie `Debug` finit
//! tôt ou tard au journal (essai sur matériel réel du 2026-12-24).
//!
//! La règle, pour tous les pilotes : d'un nom, sa **longueur** ; d'une
//! adresse, ses **trois premiers octets** ; d'une trame ou d'une clé, rien
//! de son contenu.
//!
//! Les lignes se composent en morceaux donnés à une fonction, sans
//! allocation ni `core::fmt` : les services les ajoutent à leur ligne, les
//! essais les lisent.

pub use quartz_wire::discreet::{Address, Bytes, masked};

use crate::networks::{Network, Security};

/// Écrit un nombre en décimal.
fn decimal(value: u64, out: &mut impl FnMut(&[u8])) {
    let mut digits = [b'0'; 20];
    let mut rest = value;
    let mut first = digits.len();
    for digit in digits.iter_mut().rev() {
        *digit = b'0'.saturating_add(u8::try_from(rest % 10).unwrap_or(0));
        rest /= 10;
        first = first.saturating_sub(1);
        if rest == 0 {
            break;
        }
    }
    out(digits.get(first..).unwrap_or(b"?"));
}

/// Écrit un réseau vu, au rang `rank` du balayage : longueur de son nom,
/// moitié de l'adresse de son point d'accès, canal, signal, sécurité.
pub fn network(rank: usize, network: &Network, out: &mut impl FnMut(&[u8])) {
    out(b"network ");
    decimal(rank as u64, out);
    out(b": name of ");
    decimal(network.ssid().len() as u64, out);
    out(b" bytes, ");
    out(&masked(network.bssid));
    out(b", channel ");
    decimal(u64::from(network.channel), out);
    match network.signal {
        Some(dbm) => {
            out(if dbm < 0 { b", -" } else { b", " });
            decimal(u64::from(dbm.unsigned_abs()), out);
            out(b" dBm, ");
        }
        None => out(b", signal unknown, "),
    }
    out(match network.security {
        Security::Open => b"open",
        Security::Legacy => b"wep-or-wpa1",
        Security::Rsn => b"rsn",
    });
}

/// Type EAPOL d'une trame de clé.
const EAPOL_KEY: u8 = 3;

/// Écrit une trame EAPOL (`frame` en 802.11, `eth` la même en Ethernet) :
/// numéro de séquence, répétition et, pour une trame de **clé** seulement,
/// informations de clé et compteur de rejeu. Les autres (une réponse
/// d'identité 802.1X porte un nom d'utilisateur) ne donnent que leur
/// longueur.
pub fn eapol(frame: &[u8], eth: &[u8], out: &mut impl FnMut(&[u8])) {
    let be = |from: usize, len: usize| {
        eth.get(from..from.saturating_add(len)).map_or(0, |bytes| {
            bytes
                .iter()
                .fold(0_u64, |value, byte| value << 8 | u64::from(*byte))
        })
    };
    let seq = match frame.get(22..24) {
        Some([low, high]) => u64::from(u16::from_le_bytes([*low, *high]) >> 4),
        _ => 0,
    };
    out(b" seq ");
    decimal(seq, out);
    out(b" retry ");
    decimal(
        frame.get(1).map_or(0, |flags| u64::from(flags >> 3 & 1)),
        out,
    );
    if eth.get(15) == Some(&EAPOL_KEY) {
        out(b" info ");
        decimal(be(19, 2), out);
        out(b" replay ");
        decimal(be(23, 8), out);
    } else {
        out(b" not a key");
    }
    out(b" len ");
    decimal(eth.len() as u64, out);
}
