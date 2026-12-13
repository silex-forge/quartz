//! Logique pure du clavier et de la souris PS/2.
//!
//! Cette crate ne fait aucune entrée-sortie : le processus pilote lit les
//! octets du contrôleur i8042 et les donne, un par un, à [`keyboard::Keyboard`]
//! ou à [`mouse::Decoder`]. Tout octet est accepté : le flux est traité comme
//! hostile, aucune suite d'octets ne fait paniquer ni ne laisse un état
//! incohérent.
//!
//! Les touches sont nommées par leur usage du clavier USB HID (page `0x07`),
//! indépendant de la disposition : voir [`Key`].
#![no_std]
#![forbid(unsafe_code)]

pub mod controller;
pub mod driver;
pub mod keyboard;
pub mod mouse;
mod set2;

pub use quartz_hid::Key;
