//! Logique pure du tampon d'écran : la sortie d'affichage que le chargeur
//! tient du micrologiciel (GOP), présentée depuis l'image du compositeur.
//!
//! Cette crate ne fait aucune entrée-sortie. Le processus pilote réalise
//! [`Target`] sur le tampon d'écran projeté (écriture combinée) et
//! [`Source`] sur l'image partagée avec le compositeur, puis sert ses
//! demandes : présenter des zones ([`Presenter::present`]), poser, déplacer
//! et cacher le curseur.
//!
//! Tout ce qui est reçu est **hostile** :
//!
//! - la géométrie ([`RawMode`]) n'est acceptée que si chaque accès qu'elle
//!   permet tient dans la mémoire projetée ([`Geometry::new`]) ; ensuite
//!   aucun décalage ne sort de `Geometry::bytes()`, ni ne touche le
//!   remplissage de fin de ligne ;
//! - les rectangles d'une demande ([`RawRect`]) sont rognés à l'écran et
//!   bornés en nombre ([`Damage`]) : fusionnés au-delà, jamais perdus ;
//! - la forme et la position du curseur sont vérifiées et bornées
//!   ([`CursorShape`], [`CURSOR_MAX`]) ;
//! - les pixels de l'image ne pilotent rien : ils sont copiés.
//!
//! Aucune allocation : le présentateur tient dans des tableaux fixes. Le
//! curseur est **logiciel** : le fond qu'il recouvre est sauvegardé, puis
//! rendu quand il part ; le déplacer ne relit de l'image que ce qui est
//! sous sa nouvelle place, et ne demande aucune présentation.
//!
//! Le rendu reste opaque et sans animation : pas de transparence hors du
//! curseur, aucun effet.
#![no_std]
#![forbid(unsafe_code)]

mod damage;
mod geometry;
mod present;

pub use damage::{Damage, RawRect, Rect};
pub use geometry::{
    Format, Geometry, GeometryError, MAX_DIMENSION, MAX_STRIDE, RawFormat, RawMode,
};
pub use present::{CURSOR_MAX, CursorShape, Error, Fault, Presenter, Source, Target};
