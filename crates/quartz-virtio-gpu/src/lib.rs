//! Logique pure de virtio-gpu 2D : commandes et réponses, files de
//! contrôle et du curseur, image de balayage et zones abîmées, face à un
//! périphérique hostile.
//!
//! Cette crate ne fait aucune entrée-sortie. Quatre pièces :
//!
//! - [`command`] encode les commandes 2D (ressource, pages, sortie,
//!   transfert, affichage, curseur) et décode les réponses ;
//! - [`display`] lit la configuration, les définitions offertes et
//!   l'EDID de l'écran ;
//! - [`control`] tient la file de contrôle ([`control::Control`], une
//!   case par commande en vol, réponse vérifiée contre ce qu'elle attend)
//!   et celle du curseur ([`control::Cursor`]) ;
//! - [`scanout`] décrit l'image de balayage au format de Jaspe
//!   (`0xFFRRGGBB`, ressource B8G8R8X8) : ce qu'une présentation envoie,
//!   les **seules zones abîmées** (au plus 16 rectangles, rognés par
//!   `quartz_fb::Damage`), et la liste de ses pages, éparses.
//!
//! Le rendu reste sur processeur : opaque, sans effet. La carte ne fait
//! que montrer l'image et le curseur.
//!
//! Aucune allocation.
#![no_std]
#![forbid(unsafe_code)]

pub mod accel;
pub mod blit;
pub mod command;
pub mod control;
pub mod display;
pub mod doorbell;
pub mod flip;
pub mod recall;
pub mod scanout;
pub mod stage;

/// Fonctionnalité : l'EDID de chaque sortie se lit.
pub const FEATURE_EDID: u64 = 1 << 1;
/// Fonctionnalités que ce pilote demande.
pub const WANTED: quartz_virtio::features::Features =
    quartz_virtio::features::Features::from_bits(FEATURE_EDID);
