//! Logique pure de l'examen des cartes Intel intégrées dont l'affichage est
//! en version 14.00 (8086:7d55 et 8086:7d51).
//!
//! Le micrologiciel UEFI a allumé l'écran. Cette crate **lit** l'état qu'il
//! a laissé et dit si un pilote saurait le reprendre, sans rien y changer :
//!
//! - [`survey`] enchaîne l'examen entier et rend un [`Outcome`] ;
//! - [`dump`] énumère les registres lus, sous les noms du relevé fait sous
//!   Linux, pour comparer les deux ;
//! - [`examine`] n'accepte l'état que s'il est exactement celui que l'on
//!   comprend ; tout le reste est une raison de s'abstenir ([`Abstain`]) ;
//! - [`stolen`] situe la mémoire volée d'après les registres ;
//! - [`Plan`] calcule les entrées de table qu'une reprise viserait.
//!
//! **L'examen ne sait pas écrire** : il ne voit la carte qu'à travers
//! [`Registers`], qui ne sait que lire. Reprendre l'écran ([`takeover`]) est
//! un module à part, qui demande en plus la table d'adresses, la mémoire
//! volée et l'adresse du plan : seul un service d'essai les lui donne. Tout
//! ce que la carte dit est tenu pour hostile. Ni allocation, ni
//! entrée-sortie, ni `unsafe`.
#![no_std]
#![forbid(unsafe_code)]

/// Marque lue dans l'image de démarrage : `simulation` ouvre la porte sans
/// preuve, aucun binaire qui l'active n'est livrable.
#[cfg(feature = "simulation")]
#[used]
static TEST_BUILD: [u8; 41] = *b"QUARTZ-TEST-BUILD: quartz-igd simulation\n";

/// La même, pour la répétition à blanc.
#[cfg(feature = "essai-repetition")]
#[used]
static TEST_REHEARSAL: [u8; 47] = *b"QUARTZ-TEST-BUILD: quartz-igd essai-repetition\n";

#[cfg(feature = "essai-carte-feinte")]
pub mod feigned;
mod gate;
mod plan;
pub mod regs;
mod screen;
mod stolen;
mod survey;
pub mod takeover;

pub use gate::{Gate, Lent, Measured, PAGES_PROVEN_FREE, register_page};
pub use plan::{ENTRIES_MAX, GUARD_PAGES, Plan};
pub use screen::{Firmware, Pipe, examine};
pub use stolen::{Stolen, TABLE_BYTES, situate, stolen};
pub use survey::{Clock, Outcome, Reading, Refreshed, Tape, WATCH_NS, dump, survey};

/// Taille d'une page, de la mémoire comme de la table d'adresses.
pub const PAGE: u64 = 4096;

/// Lire les registres de la carte (32 bits, décalage dans le BAR 0).
pub trait Registers {
    /// Le registre à `offset`.
    fn read(&mut self, offset: u32) -> u32;
}

/// Pourquoi l'écran ne serait pas repris.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Abstain {
    /// Les registres ne répondent pas.
    Unreachable,
    /// Un affichage d'une autre version.
    Version,
    /// Un état d'économie d'énergie est permis : des registres peuvent se
    /// perdre.
    PowerSaving,
    /// Aucun tuyau allumé.
    NoPipe,
    /// Plusieurs tuyaux allumés.
    SeveralPipes,
    /// Le plan principal est éteint.
    NoPlane,
    /// Un autre format que bleu, vert, rouge, 8 bits chacun.
    Format,
    /// Une image en tuiles, compressée, tournée ou à clé de couleur.
    Layout,
    /// Un autre plan ou un curseur est allumé.
    OtherPlane,
    /// Une image qui ne couvre pas exactement l'écran.
    Place,
    /// Une bascule est déjà en cours, ou l'adresse est étrange.
    Moving,
    /// La dalle se rafraîchit d'elle-même.
    SelfRefresh,
    /// La fréquence de rafraîchissement varie.
    VariableRate,
    /// L'image est compressée en mémoire.
    Compression,
    /// Deux tuyaux dessinent un seul écran.
    Joined,
    /// Le micrologiciel n'a pas ouvert la mémoire volée au processeur.
    StolenClosed,
    /// La mémoire volée n'est pas où elle doit être.
    StolenUnknown,
    /// Pas la place de deux images.
    Room,
    /// Le balayage n'avance pas.
    Still,
    /// Le compteur de rafraîchissements recule, bondit ou se traîne.
    Rate,
    /// L'horloge ne répond pas, ou l'attente a été écourtée.
    Clock,
    /// L'état a changé pendant l'examen.
    Changed,
    /// L'image du micrologiciel n'est pas d'un seul tenant en mémoire volée,
    /// d'après la table d'adresses.
    HomeUnknown,
    /// La carte a déjà été ouverte, ou le service a été relancé : l'image
    /// montrée n'est peut-être plus celle du micrologiciel.
    Again,
}

impl Abstain {
    /// La raison, pour le journal.
    #[must_use]
    pub const fn why(self) -> &'static [u8] {
        match self {
            Self::Unreachable => b"registers do not answer",
            Self::Version => b"display version not supported",
            Self::PowerSaving => b"display power saving allowed",
            Self::NoPipe => b"no pipe lit",
            Self::SeveralPipes => b"several pipes lit",
            Self::NoPlane => b"primary plane off",
            Self::Format => b"pixel format",
            Self::Layout => b"image layout",
            Self::OtherPlane => b"another plane or cursor on",
            Self::Place => b"image does not cover the screen",
            Self::Moving => b"image address not settled",
            Self::SelfRefresh => b"panel self refresh on",
            Self::VariableRate => b"variable refresh rate on",
            Self::Compression => b"frame buffer compression on",
            Self::Joined => b"joined pipes",
            Self::StolenClosed => b"stolen memory closed to the processor",
            Self::StolenUnknown => b"stolen memory not where expected",
            Self::Room => b"no room for two images",
            Self::Still => b"screen does not refresh",
            Self::Rate => b"refresh rate not believable",
            Self::Clock => b"clock does not tell the time",
            Self::Changed => b"screen changed while examined",
            Self::HomeUnknown => b"firmware image not found through the address table",
            Self::Again => b"opened before, or this service was started again",
        }
    }
}
