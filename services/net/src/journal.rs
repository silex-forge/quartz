//! Tout ce que le pilote virtio-net écrit au journal, et rien ailleurs
//! (`scripts/lignes-wifi.py` y veille) : le journal se lit dans le
//! Terminal. Une adresse n'y est jamais entière ; un texte libre est
//! `'static`, donc jamais venu de la carte ni du réseau.

use basalte_sys::Error as SysError;
use quartz_rt::{Line, Say, place, unanswered_line};
use quartz_wire::discreet::Masked;

/// Une phrase fixe.
pub fn say(text: &'static [u8]) {
    Line::new().text(b"net: ").text(text).say();
}

/// Le pilote s'arrête.
pub fn failed(why: &'static [u8]) {
    Line::new().text(b"net: FAILED ").text(why).say();
}

/// Le gestionnaire de périphériques n'a pas répondu.
pub fn manager_unanswered(error: SysError, waited_ms: u64) {
    unanswered_line(b"net", b"device manager", error, waited_ms)
        .text(b", serving none")
        .say();
}

/// Une carte réclamée puis refusée.
pub fn refused(at: u16, why: &'static [u8]) {
    place(Line::new().text(b"net: card at "), at)
        .text(b" refused (")
        .text(why)
        .text(b")")
        .say();
}

/// La carte en service : sa place, la moitié de son adresse, son lien.
pub fn card(at: u16, address: Masked, link_up: bool) {
    place(Line::new().text(b"net: virtio-net at "), at)
        .text(b", address ")
        .address(address)
        .text(if link_up {
            b", link up" as &[u8]
        } else {
            b", link down"
        })
        .say();
}
