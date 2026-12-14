//! USB, logique pure : ce qu'un pilote de contrôleur hôte demande à un
//! périphérique et ce qu'il fait de ses réponses.
//!
//! - [`request`] : les paquets de contrôle (`SETUP`) dont le pilote a
//!   besoin ;
//! - [`descriptor`] : lecture bornée du descripteur de configuration, à la
//!   recherche des interfaces HID du protocole de démarrage ;
//! - [`boot`] : les rapports du protocole de démarrage (clavier de huit
//!   octets, souris de trois ou quatre).
//!
//! Un périphérique USB est **hostile** : tout octet reçu est vérifié avant
//! d'être cru, aucune longueur annoncée n'est suivie au-delà des octets
//! réellement reçus, et rien ici ne panique ni ne boucle (campagnes de
//! `tests/usb.rs`).
#![no_std]
#![forbid(unsafe_code)]

pub mod boot;
pub mod descriptor;
pub mod request;
