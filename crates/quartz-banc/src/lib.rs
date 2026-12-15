//! Banc de Quartz : ce que les tests de plusieurs crates partagent.
//!
//! - [`pci`] : une fonction PCI simulée (espace de configuration) ;
//! - [`virtio`] : la zone partagée d'une file virtio et un périphérique
//!   simulé, honnête ou adversaire ;
//! - [`norme`] : constantes et dispositions de structures de virtio tirées
//!   des en-têtes publiés de Linux, la source indépendante des tests.
//!
//! Dépendance de développement seulement : rien ici ne part dans un pilote.
//! C'est du code de test dans une crate à part pour qu'aucun test ne lise
//! un fichier hors de sa crate. Il échoue en paniquant, indexe sans
//! filet et n'est pas documenté membre par membre : les lints des
//! bibliothèques de logique sont levés ici, et ici seulement.
#![forbid(unsafe_code)]
#![allow(
    missing_docs,
    clippy::missing_docs_in_private_items,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::new_without_default
)]

pub mod norme;
pub mod nvme;
pub mod pci;
pub mod virtio;
pub mod xhci;
