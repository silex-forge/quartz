//! Protocoles de messages entre les pilotes de Quartz et leurs clients.
//!
//! Un pilote est un processus isolé ; son client aussi. Ils se parlent par
//! les messages de Basalte : le client appelle (`call`), le pilote répond
//! aussitôt (`reply`), quatre mots dans chaque sens, au plus une poignée.
//! Cette crate tient les deux côtés de chaque protocole, sans aucun appel
//! au noyau :
//!
//! - [`input`] : les événements du clavier et du pointeur
//!   ([`input::Outbox`] chez le pilote, [`input::Client`] chez le client) ;
//! - [`screen`] : le tampon d'écran confié à un seul client
//!   ([`screen::Offer`] chez le pilote, [`screen::acquire`] chez le client) ;
//! - [`inventory`] : ce que la machine contient, en lecture seule
//!   ([`inventory::Catalog`] chez le pilote, [`inventory::count`] et
//!   [`inventory::line`] chez le client) ;
//! - [`registry`] : ce qu'un pilote reçoit du gestionnaire de périphériques
//!   pour son contrôleur, et rien de plus ([`registry::Registry`] chez le
//!   gestionnaire, [`registry::claim`] et [`registry::take`] chez le pilote) ;
//! - [`chips`] : la table des droits par puce que le gestionnaire lit à son
//!   démarrage ([`chips::Chips::parse`]) ;
//! - [`block`] : un disque lu et écrit par blocs entiers, dans une fenêtre
//!   de mémoire du client ([`block::Server`] chez le pilote,
//!   [`block::Client`] chez le client ; un `Server` en lecture seule dans
//!   le relais, qui ne laisse passer aucune écriture) ;
//! - [`frames`] : une carte réseau Ethernet confiée à un seul client, les
//!   trames passant par une fenêtre de mémoire du client
//!   ([`frames::Server`] chez le pilote, [`frames::Client`] chez le
//!   client) ;
//! - [`gpu`] : la carte graphique confiée au compositeur seul, l'image
//!   de balayage qu'il compose, les zones qu'il présente et le curseur
//!   matériel ([`gpu::Server`] chez le pilote, [`gpu::acquire`] et
//!   [`gpu::present`] chez le client) ;
//! - [`journal`] : les lignes qu'un service écrit au journal du noyau
//!   ([`journal::Journal`]), le seul module qui ne parle pas à un autre
//!   processus.
//!
//! Chaque côté tient l'autre pour **hostile**. Le pilote n'accepte qu'une
//! demande exacte et ne retient rien d'une demande refusée ; ses files
//! sont bornées et il n'attend jamais son client. Le client vérifie chaque
//! mot d'une réponse avant d'en rendre quoi que ce soit.
//!
//! Les appels au noyau sont laissés au processus : il réalise un trait
//! `Link` de quelques lignes au-dessus de `basalte-sys`. La crate ne dépend
//! donc pas de Basalte et se teste sur l'hôte.
#![no_std]
#![forbid(unsafe_code)]

pub mod accel;
pub mod block;
pub mod chips;
pub mod delay;
pub mod discreet;
pub mod frames;
pub mod gpu;
pub mod input;
pub mod inventory;
pub mod journal;
pub mod line;
pub mod registry;
pub mod screen;
pub mod wifi;

/// Les quatre mots d'un message de Basalte.
pub type Words = [u64; 4];

/// Un appel reçu par un pilote, tel que le noyau le décrit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Call {
    /// Étiquette de la poignée de l'appelant. `init` la pose (le rang du
    /// service appelant dans le manifeste) ; l'appelant ne peut pas la
    /// changer.
    pub caller: u64,
    /// Étiquette du protocole, choisie par l'appelant.
    pub label: u32,
    /// Octets de données joints au message.
    pub bytes: u16,
    /// Poignées jointes au message.
    pub handles: u8,
    /// Les quatre mots.
    pub words: Words,
}

impl Call {
    /// L'appel décrit par l'étiquette de l'appelant, le mot `info` de
    /// Basalte (longueur aux bits 0 à 8, poignées aux bits 9 à 11,
    /// étiquette du protocole aux bits 16 à 47) et les mots reçus.
    #[must_use]
    pub fn from_info(caller: u64, info: u64, words: Words) -> Self {
        let [low, high, label @ ..] = info.to_le_bytes();
        let [l0, l1, l2, l3, ..] = label;
        Self {
            caller,
            label: u32::from_le_bytes([l0, l1, l2, l3]),
            bytes: u16::from_le_bytes([low, high & 1]),
            handles: high >> 1 & 7,
            words,
        }
    }
}
