//! Logique pure de virtio : la file partagée (split virtqueue) de la norme
//! virtio 1.2, côté pilote.
//!
//! Cette crate ne fait aucune entrée-sortie : le processus pilote réalise
//! [`RingMemory`] sur la zone DMA de la file, donne au périphérique les
//! adresses des trois parties ([`Layout`]) et le prévient par son registre
//! de notification quand [`Queue::needs_notification`] le demande.
//!
//! Le périphérique est **hostile par défaut** : il peut écrire n'importe
//! quoi, n'importe quand, dans toute la zone partagée. Garanties, vérifiées
//! par les campagnes de `tests/fuzz.rs` :
//!
//! - aucune panique et **aucune allocation** : la file tient dans des
//!   tableaux dont la taille est choisie par le pilote à la compilation ;
//! - la liste libre, les chaînes et les index du pilote sont **privés** :
//!   rien n'est jamais relu de la table des descripteurs ni de l'anneau des
//!   tampons disponibles, que le périphérique peut écraser ;
//! - chaque valeur écrite par le périphérique est lue une fois, vérifiée,
//!   puis utilisée : l'index des tampons utilisés ne peut pas avancer plus
//!   que le nombre de chaînes en vol, un identifiant doit être la tête d'une
//!   chaîne en vol, une longueur ne peut pas dépasser les tampons
//!   inscriptibles de cette chaîne ;
//! - une tête n'est rendue qu'une fois ; au premier mensonge la file est
//!   **cassée** ([`Error::Broken`]) : elle refuse tout et n'écrit plus rien.
//!   Le pilote remet alors le périphérique à zéro, ou sort en échec.
//!
//! Les descripteurs indirects et la file compacte (packed virtqueue) sont
//! **refusés à la négociation** : [`features::negotiate`] ne les accepte
//! jamais, quoi qu'offre le périphérique. Le transport sur PCI (interface
//! moderne) est dans [`transport`] : place des structures du périphérique,
//! initialisation dans l'ordre de la norme. L'ordre des accès vu par le
//! périphérique (barrières mémoire) est l'affaire de la réalisation de
//! [`RingMemory`] et de [`transport::Registers`].
#![no_std]
#![forbid(unsafe_code)]

pub mod features;
mod queue;
pub mod transport;

pub use queue::{
    Buffer, Completion, Error, Fault, Head, Layout, MAX_QUEUE_SIZE, Queue, RingMemory,
};
