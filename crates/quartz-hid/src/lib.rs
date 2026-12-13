//! Vocabulaire commun des pilotes d'entrée de Quartz.
//!
//! Un clavier PS/2, un clavier virtio et, plus tard, un clavier USB rendent
//! les mêmes [`Key`] : la position d'une touche, nommée par son usage dans
//! la page clavier de l'USB HID, indépendante de la disposition. Ce qui
//! arrive à une touche est une [`Transition`].
#![no_std]
#![forbid(unsafe_code)]

mod key;

pub use key::Key;

/// Ce qui arrive à une touche.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    /// La touche vient d'être enfoncée.
    Pressed,
    /// La touche, tenue, est répétée par le clavier.
    Repeated,
    /// La touche vient d'être relâchée.
    Released,
}
