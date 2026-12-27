//! Logique pure du pilote d'affichage des cartes Intel intégrées dont
//! l'affichage est en version 14.00 (8086:7d55 et 8086:7d51).
//!
//! Le micrologiciel UEFI a allumé l'écran. Le pilote le **reprend sans le
//! reprogrammer** : même mode, même format, même taille, même pas. Il ne
//! change qu'une chose, l'adresse de l'image, que la carte prend au
//! rafraîchissement suivant : une image entière succède à une image
//! entière, sans déchirure. Horloges, lien de la dalle, alimentation et
//! réserves de mémoire d'affichage restent ceux du micrologiciel.
//!
//! - [`examine`] lit l'état laissé par le micrologiciel et ne l'accepte que
//!   s'il est exactement celui que le pilote comprend ; tout le reste est
//!   une raison de s'abstenir ([`Abstain`]), et l'écran reste sur le tampon
//!   du micrologiciel ;
//! - [`stolen`] situe la mémoire volée, [`home`] y retrouve l'image du
//!   micrologiciel par la table d'adresses, [`Plan`] y place deux images à
//!   nous sans toucher à la sienne ;
//! - [`Flip`] arme une bascule, la confirme, et ramène l'image du
//!   micrologiciel si la carte ne confirme pas ;
//! - [`Record`] est la fiche qu'un pilote relancé relit pour défaire ce que
//!   le précédent a laissé ;
//! - [`Pair`] tient les deux images à jour par les seules zones changées ;
//! - [`judge`], [`Judged::take`], [`Screen::present`] et [`recover`]
//!   enchaînent le tout.
//!
//! [`install`] et [`give_back`] posent et rendent les entrées de table.
//! Des registres, la logique ne peut écrire, même fautive, que l'adresse
//! de l'image ([`Surface::show`]). Tout ce que la
//! carte dit est tenu pour hostile. Ni allocation, ni entrée-sortie, ni
//! `unsafe`.
#![no_std]
#![forbid(unsafe_code)]

mod drive;
mod flip;
mod ledger;
mod pair;
mod plan;
mod record;
pub mod regs;
mod screen;
mod stolen;

pub use drive::{
    ALIVE_NS, Canvas, Clock, Judged, LOOK_NS, Next, RETRY_NS, Retired, Screen, Stuck, TRIES,
    Unposed, after_failure, judge, recover,
};
pub use flip::{CONFIRM_FRAMES, CONFIRM_NS, Flip, Step};
pub use ledger::{Entries, Memory, give_back, install, left};
pub use pair::Pair;
pub use plan::{GUARD_PAGES, Home, Image, Plan, SAVED_PAGES, home};
pub use record::{Record, Recovery};
pub use screen::{Firmware, Pipe, Seen, examine, look};
pub use stolen::{Stolen, stolen};

/// Taille d'une page, de la mémoire comme de la table d'adresses.
pub const PAGE: u64 = 4096;

/// Lire les registres de la carte (32 bits, décalage dans le BAR 0).
pub trait Registers {
    /// Le registre à `offset`.
    fn read(&mut self, offset: u32) -> u32;
}

/// La seule écriture que le pilote sache faire dans les registres.
pub trait Surface {
    /// Écrit `address` au registre d'adresse d'image `offset`
    /// ([`regs::PLANE_SURF`] du tuyau) : la carte la prend au
    /// rafraîchissement suivant.
    fn show(&mut self, offset: u32, address: u32);
}

/// Pourquoi le pilote laisse l'écran au tampon du micrologiciel.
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
    /// L'image du micrologiciel ne se suit pas dans la table d'adresses.
    HomeUnknown,
    /// Pas la place de deux images.
    Room,
    /// Le balayage n'avance pas.
    Still,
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
            Self::HomeUnknown => b"firmware image not found in the table",
            Self::Room => b"no room for two images",
            Self::Still => b"screen does not refresh",
        }
    }
}
