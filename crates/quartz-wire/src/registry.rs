//! Protocole du registre des périphériques : ce qu'un pilote reçoit du
//! gestionnaire de périphériques, et rien de plus.
//!
//! Un pilote ne tient ni la racine des périphériques, ni celle des
//! interruptions, ni l'arène DMA : le gestionnaire (`devmgr`) les tient
//! seul et confie à chaque pilote, pour **son** contrôleur, la mémoire de
//! ses registres, son interruption et sa part de l'arène. Le pilote ne
//! voit jamais un espace de configuration PCI : le gestionnaire y valide
//! le décodage, la maîtrise du bus et l'interruption.
//!
//! Ce qu'un appelant a le droit de demander est écrit dans le manifeste :
//! `registry:<droit>` lui donne un point d'appel vers le gestionnaire
//! dont l'étiquette, posée par `init`, est ce droit. L'appelant ne peut
//! pas changer son étiquette. Trois sortes de droit, rien d'autre :
//!
//! - une **classe exacte** (base aux bits 16 à 23, sous-classe aux bits 8
//!   à 15, interface aux bits 0 à 7, valeur de 1 à `0xFF_FFFF`) : le droit
//!   d'un pilote générique, qui réclame toutes les fonctions de cette
//!   classe-là, et elles seules. Le pilote filaire (`registry:0x020000`,
//!   Ethernet) ne peut donc rien obtenir d'une carte Wi-Fi, ni la
//!   fonction, ni ses registres, ni sa mémoire DMA ;
//! - une **classe restreinte à des puces** (numéro de puce de 1 à 255 aux
//!   bits 24 à 31, classe exacte aux bits 0 à 23) : le droit d'un pilote
//!   de puce, qui ne réclame que les fonctions de cette classe dont le
//!   couple fabricant:périphérique est dans sa liste, lue par le
//!   gestionnaire dans sa table ([`chips`](crate::chips)). Le pilote
//!   Wi-Fi (`registry:0x01028000`, liste `10ec:b851`) ne voit pas une
//!   carte 02.80.00 d'un autre fabricant ;
//! - [`RIGHT_LIST`] : le droit de l'inventaire, qui lit la liste des
//!   fonctions, des tables ACPI et le nombre de processeurs, et ne
//!   réclame rien.
//!
//! Toute autre étiquette, et un droit par puce que la table ne nomme pas,
//! n'obtient que [`STATUS_DENIED`]. Une fonction est tenue par
//! l'étiquette qui l'a réclamée : un autre droit qui la permet aussi (la
//! classe entière, une autre liste) ne la réclame pas et n'en prend rien.
//! Deux services qui tiennent la même étiquette sont, pour le registre, le
//! même demandeur : l'assemblage n'en donne jamais deux pareilles.
//!
//! Une carte graphique accélérée (virtio-gpu avec Venus) a en plus une
//! **fenêtre de l'hôte** ([`What::HostWindow`]) : une région de mémoire
//! partagée où l'hôte projette ses blobs. Ce n'est ni un registre ni de la
//! mémoire de l'invité : elle est confiée à part, sans droit `DMA`, hors
//! de [`REGISTERS_MAX`], aux seules fonctions d'affichage, et sa taille
//! (au plus [`WINDOW_MAX`]) est dite dans la réponse.
//!
//! Une carte d'affichage que le micrologiciel a **allumée** ne se met pas en
//! service, et ses registres ne se prêtent pas en bloc : seules les pages
//! utiles ([`DISPLAY_RUNS`]), en lecture ([`What::DisplayRegisters`]).
//! L'écrire demande que le gestionnaire l'ait ouverte ([`Registry::open`]),
//! ce qu'aucun gestionnaire livré ne fait : alors seulement se prennent, au
//! seul droit par puce, la **porte de son écran** ([`What::Screen`]), où un fil à
//! part prête les pixels de deux images, dans la mémoire que le
//! micrologiciel a prise à la mémoire vive, la **mémoire volée**
//! ([`OP_BORROW`]) ; et le gestionnaire écrit pour lui l'adresse de celle qu'il
//! veut montrer ([`OP_SHOW`]), puis de celle du micrologiciel ([`OP_RETURN`]).
//! Les autres pilotes n'attendent pas ce fil.
//! Ni la table d'adresses de la carte ni une page de registres en écriture ne
//! se prennent : qui les tient choisit ce que l'écran lit.
//!
//! Dix demandes, étiquette de protocole [`LABEL`], aucun octet joint, une
//! poignée jointe à la seule demande « épingler » :
//!
//! | Demande | Mots | Réponse |
//! |---|---|---|
//! | réclamer | [`OP_CLAIM`], classe, rang, pages DMA | état, adresse et interruption, octets des registres, pages DMA |
//! | prendre | [`OP_TAKE`], adresse, quoi, rang | état, octets, 0, 0 et **une poignée** |
//! | décrire virtio | [`OP_VIRTIO`], adresse, partie, 0 | état, décalage, longueur, multiplicateur |
//! | lister | [`OP_LIST`], quoi, rang, 0 | état, puis deux mots selon [`Listed`], 0 |
//! | épingler | [`OP_PIN`], adresse, rang, 0 et **une poignée** | état, octets, 0, 0 |
//! | couper | [`OP_QUIESCE`], adresse, 0, 0 | état, 0, 0, 0 |
//! | emprunter | [`OP_BORROW`], adresse, décision, 0 | état, octets, 0, 0 et **une poignée** |
//! | montrer | [`OP_SHOW`], adresse, décision, rang | état, 0, 0, 0 |
//! | garder, rendre | [`OP_RENEW`], [`OP_RETURN`], adresse, décision, 0 | état, 0, 0, 0 |
//!
//! Les trois dernières lignes ne se demandent qu'à la porte de l'écran
//! ([`asked`]) ; le registre les refuse.
//!
//! « Réclamer » désigne la fonction de rang `rang` parmi celles de la
//! classe du demandeur ; le gestionnaire la met en service et la lui
//! réserve. « Prendre » rend, une
//! à la fois, la mémoire des registres ([`What::Registers`]), la part de
//! l'arène DMA ([`What::Dma`]) ou l'interruption ([`What::Interrupt`]).
//! Un pilote relancé réclame de nouveau : il retrouve la même part de
//! l'arène. Une réclamation de zéro page (0.37.0) sert un pilote sans
//! DMA : sa part est vide, « prendre » la part DMA rend [`STATUS_NONE`].
//!
//! « Épingler » (0.36.0) ouvre à la fonction une mémoire du pilote hors de
//! sa part : l'image de balayage d'une carte graphique. Le pilote joint sa
//! mémoire en lecture seule ; le gestionnaire l'épingle lui-même
//! (`memory_pin` sur l'arène), l'attache à la fonction dans l'IOMMU — les
//! tables d'un domaine sont débitées à un seul compte, le sien — et répond
//! sa taille. Une épingle de Basalte ne se transmet pas : le pilote
//! épingle la même mémoire de son côté pour en lire les adresses des
//! pages, les mêmes. Le gestionnaire garde son épingle par rang, au plus
//! [`PINS`] : une nouvelle épingle au
//! même rang rend d'abord l'ancienne (même refusée), et la réclamation
//! suivante de la fonction (pilote relancé) les rend toutes.
//!
//! Ce qu'un pilote fait payer au gestionnaire reste borné (relecture de
//! la 0.36.0, M1) : seules les classes de [`PIN_CLASSES`] (l'affichage)
//! font épingler, et les tables de l'IOMMU que toutes les épingles
//! peuvent coûter, comptées au plus large sur leurs trames
//! ([`pin_tables`]) avant de rien ouvrir, ne passent jamais
//! [`PIN_TABLES_MAX`] ([`pin_fits`]) ; au-delà, l'épingle est refusée.
//!
//! Une fonction virtio moderne range ses structures (configuration
//! commune, notifications, état d'interruption, configuration propre)
//! où ses capacités PCI le disent, souvent hors du premier BAR. Le
//! gestionnaire les lit, exige qu'elles soient toutes dans un même BAR,
//! confie ce BAR pour registres et donne, partie par partie
//! ([`Part`]), leur place dans ces registres : le pilote n'a toujours pas
//! l'espace de configuration.
//!
//! « Lister » ne confie rien : ni poignée, ni mise en service. Celui qui
//! liste ne tient donc aucune capacité matérielle, et le gestionnaire
//! reste seul à lire les tables ACPI et les espaces de configuration.
//!
//! Chaque côté tient l'autre pour hostile : le gestionnaire ne rend une
//! [`Action`] que pour une fonction de la classe du demandeur et qu'il
//! tient ; le client refuse une réponse qui n'est pas
//! exactement celle du protocole et ferme une poignée qu'il n'attendait
//! pas.

use crate::chips::{Chips, is_chip_right};
pub use crate::screen::{Granted, Link};
use crate::{Call, Words};

/// Étiquette du protocole : « QR », version 1.
pub const LABEL: u32 = 0x5152_0001;
/// Demande : réclamer une fonction.
pub const OP_CLAIM: u64 = 1;
/// Demande : prendre une capacité d'une fonction réclamée.
pub const OP_TAKE: u64 = 2;
/// Demande : où sont, dans ses registres, les structures virtio d'une
/// fonction réclamée.
pub const OP_VIRTIO: u64 = 3;

/// Demande : lire une ligne de la liste du matériel ([`Listed`]).
pub const OP_LIST: u64 = 4;
/// Demande : épingler pour la fonction réclamée une mémoire du pilote,
/// jointe (0.36.0).
pub const OP_PIN: u64 = 5;
/// Demande : couper la maîtrise du bus de la fonction réclamée (0.39.0).
/// Le pilote dont la carte n'a pas confirmé son arrêt ne rend pas sa part
/// DMA (en sortant) avant cet accord. Une carte défaillante mais honnête
/// ne peut alors plus écrire dans la mémoire ; une carte hostile peut
/// ignorer le bit et dire « coupé » à sa relecture, qu'elle sert elle-même :
/// contre elle, la barrière est l'IOMMU, dont Basalte détache la part à la
/// sortie du pilote (relecture de b054d21, p2). Le gestionnaire la rouvre
/// à la prochaine réclamation.
pub const OP_QUIESCE: u64 = 6;
/// Demande : prendre les pixels de deux images d'une carte allumée et ouverte
/// (0.45.0). `mots[2]` est l'empreinte de ce que le pilote a compris de
/// l'écran et de la mémoire volée ; le gestionnaire ne prête que si la sienne
/// est la même. Les trois demandes suivantes la présentent aussi.
///
/// Le prêt ne court que pour deux secondes, que chaque demande accordée
/// renouvelle. Passé ce temps, si « montrer » ou « garder » est refusé, ou si le
/// pilote le demande, le gestionnaire commence à remontrer l'image du
/// micrologiciel, et n'en montrera plus d'autre jusqu'au redémarrage. Un second
/// emprunt refusé ne change rien au premier.
pub const OP_BORROW: u64 = 7;
/// Demande : montrer celle des deux images dont le rang est `mots[3]`.
/// L'accord dit que le gestionnaire a vu la carte la prendre et son compteur
/// avancer : un rafraîchissement d'attente d'ordinaire, sinon un budget de
/// 250 ms, qu'une suspension peut allonger. Le
/// gestionnaire seul sait à quelle adresse, et écrit ce seul registre : sa page
/// en porte d'autres, dont des moteurs qui exécutent une liste d'écritures lue
/// en mémoire.
pub const OP_SHOW: u64 = 8;
/// Demande : garder ce qui est à l'écran ; le pilote vit. Accordée seulement si
/// le compteur a avancé depuis le dernier accord ; sinon attendu, comme pour
/// montrer.
pub const OP_RENEW: u64 = 9;
/// Demande : rendre l'écran. L'accord dit une seule chose : l'image du
/// micrologiciel a été vue balayée, et la table d'adresses est rendue. À
/// redemander sinon.
pub const OP_RETURN: u64 = 10;
/// Mémoires qu'un pilote fait épingler pour une fonction, au plus : une
/// par rang, de 0 à `PINS - 1` (l'image de balayage, celle du curseur).
pub const PINS: u64 = 2;
/// Pages d'une mémoire épinglée, au plus : celles d'une épingle de
/// Basalte (`PIN_PAGES_MAX`, 32 Mio).
pub const PIN_PAGES_MAX: u64 = 8192;
/// Les seules classes qui font épingler : l'affichage « autre »
/// (virtio-gpu), dont l'image de balayage est hors de la part de l'arène.
/// Les tables de l'IOMMU d'une épingle sont payées par le gestionnaire :
/// aucune autre classe n'en a besoin (xHCI, NVMe, virtio-net, Wi-Fi
/// travaillent dans leur part), aucune n'en a le droit.
pub const PIN_CLASSES: [u32; 1] = [0x03_80_00];

/// Pages de tables de l'IOMMU que les épingles de **toutes** les
/// fonctions font payer au gestionnaire, au plus (relecture de la 0.36.0,
/// M1) : 256 Kio sur son quota de 1 Mio, dont 412 Kio servent déjà aux
/// parts de l'arène. Une image de 2560 × 1600 contiguë et le curseur en
/// demandent 15 ; au-delà, l'épingle est refusée.
pub const PIN_TABLES_MAX: u64 = 64;

/// Pages de tables de l'IOMMU, au plus, qu'ouvrir les trames `frames`
/// peut créer dans un domaine à quatre niveaux, l'adresse vue par la
/// carte étant l'adresse physique (Basalte) : la racine, puis une table
/// par tranche **distincte** de 2 Mio (table de pages), de 1 Gio
/// (répertoire) et de 512 Gio (répertoire de répertoires) ; un domaine à
/// trois niveaux en demande moins. La frontière : au plus
/// [`PIN_TABLES_MAX`] tables, racine comprise, soit 63 tranches
/// distinctes ; le compte est exact jusque-là et s'arrête à la tranche
/// suivante : il rend alors `PIN_TABLES_MAX + 1`, sans mémoire au-delà de
/// la borne. Une trame illisible fait refuser l'épingle : `None`
/// (relecture du correctif, m-A).
pub fn pin_tables<E, I: IntoIterator<Item = Result<u64, E>>>(frames: I) -> Option<u64> {
    const SHIFTS: [u32; 3] = [21, 30, 39];
    // Une place par tranche permise et une de plus, celle qui dit « au-delà » :
    // la place manquante arrête le compte, sans comparaison à la borne
    // (la comparaison d'avant avait un mutant équivalent, 0.36.0).
    const SLOTS: usize = 64;
    const _: () = assert!(SLOTS as u64 == PIN_TABLES_MAX);
    // Les tranches vues, niveau et numéro ; la racine en plus.
    let mut seen = [(0_u32, 0_u64); SLOTS];
    let mut count = 0_usize;
    let mut any = false;
    for frame in frames {
        // Chaque trame est lue, même au-delà : une illisible refuse.
        let frame = frame.ok()?;
        any = true;
        for shift in SHIFTS {
            let slice = (shift, frame >> shift);
            let known = seen.get(..count).unwrap_or(&seen);
            if known.contains(&slice) {
                continue;
            }
            if let Some(free) = seen.get_mut(count) {
                *free = slice;
                count = count.saturating_add(1);
            }
        }
    }
    // `count` va de 0 à 64 : avec la racine, de 1 à 65 tables, 65 disant
    // « au-delà ».
    Some(if any {
        (count as u64).saturating_add(1)
    } else {
        0
    })
}

/// Vrai si une épingle de `more` tables tient avec les `held` que les
/// épingles gardées font déjà payer ([`PIN_TABLES_MAX`]).
#[must_use]
pub const fn pin_fits(held: u64, more: u64) -> bool {
    match held.checked_add(more) {
        Some(total) => total <= PIN_TABLES_MAX,
        None => false,
    }
}

/// Étiquette du droit de lister, celui de l'inventaire : hors de toute
/// classe (une classe tient dans 24 bits).
pub const RIGHT_LIST: u32 = 0x0100_0000;

/// État : demande servie.
pub const STATUS_OK: u64 = 0;
/// État : demande qui n'est pas exactement du protocole.
pub const STATUS_BAD_REQUEST: u64 = 1;
/// État : pas de fonction de cette classe à ce rang, ou rien de tel à
/// prendre.
pub const STATUS_NONE: u64 = 2;
/// État : le droit du demandeur ne permet pas cette demande, ou il ne
/// tient pas cette fonction.
pub const STATUS_DENIED: u64 = 3;
/// État : arène DMA épuisée, part déjà fixée à une autre taille, ou demande
/// faite trop souvent en [`CLAIMS_NS`] ([`CLAIMS_MAX`], [`TAKES_MAX`], [`QUIESCES_MAX`],
/// [`PINNINGS_MAX`]) ; rien n'a changé.
pub const STATUS_BUSY: u64 = 4;
/// État : la fonction n'a pas pu être mise en service.
pub const STATUS_DEVICE: u64 = 5;
/// État : images refusées, mais la table d'adresses a été touchée : l'écran
/// n'est pas tenu pour rendu avant l'accord de [`OP_RETURN`] (0.45.0).
pub const STATUS_OWED: u64 = 6;

/// Fonctions qu'un registre connaît, au plus.
pub const FUNCTIONS: usize = 64;
/// Réclamations d'une fonction servies au plus à un droit, par fenêtre de
/// [`CLAIMS_NS`] ouverte par la première : chacune remet la carte en service, sur le fil qui répond à tous.
pub const CLAIMS_MAX: u32 = 16;
/// Droits dont les demandes sur une même fonction se comptent en même temps ; un
/// droit de plus est refusé jusqu'à ce que la fenêtre de l'un d'eux finisse.
pub const TALLIES: usize = 4;
/// Prises ([`OP_TAKE`]) d'une fonction servies au plus à un droit, par la même fenêtre :
/// seize pour chaque réclamation, plus que tout ce qu'une carte confie.
pub const TAKES_MAX: u32 = 256;
/// Coupures de la maîtrise du bus ([`OP_QUIESCE`]), de même : une par réclamation.
pub const QUIESCES_MAX: u32 = 16;
/// Épingles ([`OP_PIN`]), de même, tous rangs confondus : chacune lit chaque trame.
pub const PINNINGS_MAX: u32 = 64;
/// La fenêtre de ces comptes : 10 s.
pub const CLAIMS_NS: u64 = 10_000_000_000;
/// Tables ACPI qu'un registre nomme, au plus.
pub const TABLES: usize = 64;
/// Processeurs logiques qu'un registre annonce, au plus.
pub const PROCESSORS_MAX: u32 = 4096;
/// Pages DMA d'une fonction, au plus : 2 Mio.
pub const DMA_PAGES_MAX: u64 = 512;
/// Octets de la fenêtre de l'hôte d'une carte graphique, au plus : 16 Gio.
/// Elle n'est pas comptée dans [`REGISTERS_MAX`] : ce ne sont pas des
/// registres, et elle ne se projette que par morceaux.
pub const WINDOW_MAX: u64 = 16 << 30;
/// Octets des registres d'une fonction, au plus : 16 Mio.
pub const REGISTERS_MAX: u64 = 1 << 24;

/// Les pages de registres d'une carte d'affichage allumée qui se prêtent :
/// première page et nombre, par suites. Ce sont celles que `quartz-igd`
/// lit, et rien d'autre : compression et alimentation, version, transcodeurs
/// des quatre tuyaux, tuyaux et plans, réunion des tuyaux, mémoire volée,
/// son ouverture.
pub const DISPLAY_RUNS: [(u16, u16); 7] = [
    (0x43, 3),
    (0x51, 1),
    (0x60, 4),
    (0x70, 4),
    (0x78, 1),
    (0x108, 1),
    (0x138, 1),
];
/// La page de l'adresse du plan principal du tuyau A ; les quatre
/// tuyaux se suivent.
pub const DISPLAY_PLANE: u16 = 0x70;
/// Octets des deux images confiées, en mémoire volée, au plus : 512 Mio.
pub const STOLEN_MAX: u64 = 512 << 20;
/// Classe d'une carte graphique compatible VGA, celle des cartes
/// intégrées.
const CLASS_VGA: u32 = 0x03_00_00;
/// Le seul fabricant dont la mémoire volée est décrite par les registres
/// que lit le gestionnaire.
const STOLEN_VENDOR: u16 = 0x8086;

const PAGE: u64 = 4096;

/// Comment le contrôleur prévient son pilote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interrupt {
    /// Aucune interruption : le pilote relit le contrôleur.
    Polled = 0,
    /// MSI.
    Msi = 1,
    /// MSI-X.
    MsiX = 2,
}

impl Interrupt {
    const fn from_word(word: u64) -> Option<Self> {
        Some(match word {
            0 => Self::Polled,
            1 => Self::Msi,
            2 => Self::MsiX,
            _ => return None,
        })
    }
}

/// Ce qu'un pilote prend d'une fonction réclamée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// La mémoire des registres (lecture, écriture, projection).
    Registers = 1,
    /// La part de l'arène DMA (lecture, écriture, projection, adresse
    /// physique).
    Dma = 2,
    /// L'interruption, à lier à une notification.
    Interrupt = 3,
    /// La fenêtre de l'hôte d'une carte graphique (lecture, écriture,
    /// projection ; jamais d'adresse physique) : voir [`take_window`].
    HostWindow = 4,
    /// Une suite de pages de registres d'une carte allumée, celle de rang
    /// `rang` dans [`DISPLAY_RUNS`] (lecture, projection) : voir
    /// [`take_display`].
    DisplayRegisters = 5,
    /// La porte de l'écran d'une carte allumée que le gestionnaire a ouverte : un
    /// point d'appel, le seul à répondre à [`OP_BORROW`], [`OP_SHOW`],
    /// [`OP_RENEW`] et [`OP_RETURN`]. Un fil à part le sert.
    Screen = 8,
}

impl What {
    const fn from_word(word: u64) -> Option<Self> {
        Some(match word {
            1 => Self::Registers,
            2 => Self::Dma,
            3 => Self::Interrupt,
            4 => Self::HostWindow,
            5 => Self::DisplayRegisters,
            8 => Self::Screen,
            _ => return None,
        })
    }
}

/// Une structure virtio d'une fonction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// La configuration commune.
    Common = 1,
    /// Les notifications (le mot de multiplicateur suit).
    Notify = 2,
    /// L'état d'interruption.
    Isr = 3,
    /// La configuration propre au périphérique.
    Device = 4,
}

impl Part {
    const fn from_word(word: u64) -> Option<Self> {
        Some(match word {
            1 => Self::Common,
            2 => Self::Notify,
            3 => Self::Isr,
            4 => Self::Device,
            _ => return None,
        })
    }
}

/// Ce qu'une demande [`OP_LIST`] lit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listed {
    /// La fonction PCI de ce rang : adresse (bits 0 à 15) et classe (bits
    /// 16 à 39), puis fabricant (bits 0 à 15) et périphérique (bits 16 à
    /// 31).
    Function = 1,
    /// La signature de la table ACPI de ce rang : quatre octets, le
    /// premier aux bits bas, puis 0.
    Table = 2,
    /// Au rang 0, le nombre de processeurs logiques en service, puis 0.
    Processors = 3,
}

impl Listed {
    const fn from_word(word: u64) -> Option<Self> {
        Some(match word {
            1 => Self::Function,
            2 => Self::Table,
            3 => Self::Processors,
            _ => return None,
        })
    }
}

/// Ce qu'une étiquette permet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Right {
    /// Réclamer les fonctions de cette classe exacte.
    Class(u32),
    /// Réclamer les fonctions de cette classe exacte dont la puce est dans
    /// la liste de l'étiquette ([`chips`](crate::chips)).
    Chip {
        /// L'étiquette : le numéro de la puce, puis la classe.
        label: u32,
        /// La classe, ses 24 bits bas.
        class: u32,
    },
    /// Lire la liste du matériel.
    List,
}

impl Right {
    /// Le droit de l'étiquette `caller` ; un droit par puce que `chips`
    /// ne nomme pas n'en est pas un.
    fn from_label(caller: u64, chips: &Chips) -> Option<Self> {
        match u32::try_from(caller) {
            Ok(RIGHT_LIST) => Some(Self::List),
            Ok(class @ 1..=0xFF_FFFF) => Some(Self::Class(class)),
            Ok(label) if is_chip_right(label) && chips.holds(label) => Some(Self::Chip {
                label,
                class: label & 0xFF_FFFF,
            }),
            _ => None,
        }
    }

    /// L'étiquette, qui reconnaît le tenant d'une fonction.
    const fn label(self) -> u32 {
        match self {
            Self::Class(class) => class,
            Self::Chip { label, .. } => label,
            Self::List => RIGHT_LIST,
        }
    }

    /// Vrai si ce droit permet `function` : sa classe exacte, et sa puce
    /// pour un droit par puce ; le droit de la classe nue ne reçoit pas une
    /// puce qu'un droit par puce de sa classe nomme.
    fn admits(self, chips: &Chips, function: &Function) -> bool {
        match self {
            Self::Class(class) => {
                function.class == class && !chips.reserves(class, function.vendor, function.device)
            }
            Self::Chip { label, class } => {
                function.class == class && chips.allows(label, function.vendor, function.device)
            }
            Self::List => false,
        }
    }

    /// La classe que ce droit réclame.
    const fn class(self) -> Option<u32> {
        match self {
            Self::Class(class) | Self::Chip { class, .. } => Some(class),
            Self::List => None,
        }
    }
}

/// Une fonction PCI, telle que la liste la donne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Function {
    /// Adresse PCI : bus aux bits 8 à 15, périphérique aux bits 3 à 7,
    /// fonction aux bits 0 à 2.
    pub address: u16,
    /// Classe : base aux bits 16 à 23, sous-classe aux bits 8 à 15,
    /// interface aux bits 0 à 7.
    pub class: u32,
    /// Identifiant du fabricant.
    pub vendor: u16,
    /// Identifiant du périphérique.
    pub device: u16,
}

/// Une plage des registres confiés.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// Premier octet, depuis le début des registres.
    pub offset: u32,
    /// Octets, au moins un.
    pub length: u32,
}

impl Region {
    fn within(self, registers: u64) -> bool {
        self.length != 0
            && u64::from(self.offset)
                .checked_add(u64::from(self.length))
                .is_some_and(|end| end <= registers)
    }
}

/// Où sont les structures virtio d'une fonction, dans ses registres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtioLayout {
    /// La configuration commune.
    pub common: Region,
    /// Les notifications.
    pub notify: Region,
    /// Multiplicateur du décalage de notification de chaque file.
    pub notify_multiplier: u32,
    /// L'état d'interruption.
    pub isr: Region,
    /// La configuration propre, si la fonction en a une.
    pub device: Option<Region>,
}

impl VirtioLayout {
    fn within(&self, registers: u64) -> bool {
        self.common.within(registers)
            && self.notify.within(registers)
            && self.isr.within(registers)
            && self.device.is_none_or(|device| device.within(registers))
    }

    fn part(&self, part: Part) -> Option<Words> {
        let (region, extra) = match part {
            Part::Common => (self.common, 0),
            Part::Notify => (self.notify, self.notify_multiplier),
            Part::Isr => (self.isr, 0),
            Part::Device => (self.device?, 0),
        };
        Some([
            STATUS_OK,
            u64::from(region.offset),
            u64::from(region.length),
            u64::from(extra),
        ])
    }
}

/// Les mots d'une réponse qui ne porte qu'un état.
#[must_use]
pub const fn status(status: u64) -> Words {
    [status, 0, 0, 0]
}

/// Les mots de la réponse à [`Action::Take`], à joindre à la poignée :
/// `bytes` est la taille de la mémoire confiée, 0 pour une interruption.
#[must_use]
pub const fn granted(bytes: u64) -> Words {
    [STATUS_OK, bytes, 0, 0]
}

/// Une fonction connue du registre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    function: Function,
    claimed: bool,
    /// L'étiquette qui l'a réclamée, quand `claimed`.
    owner: u32,
    /// Vrai dès la première réclamation : la part de l'arène, peut-être
    /// vide, est fixée.
    placed: bool,
    /// Sa part vient d'être choisie et n'a encore été confiée à personne.
    fresh: bool,
    first: u32,
    pages: u32,
    registers: u64,
    interrupt: Interrupt,
    ready: bool,
    layout: Option<VirtioLayout>,
    /// Octets de la fenêtre de l'hôte ; 0 : aucune.
    window: u64,
    /// Une carte d'affichage allumée, adoptée telle quelle.
    lit: bool,
    /// La porte de son écran peut être prise.
    open: bool,
    /// Ce qui a été servi, par droit. Rien ne les oublie avant la fin de leur
    /// fenêtre.
    tallies: [Tally; TALLIES],
}

/// Une demande qui coûte au gestionnaire, et qui se compte.
#[derive(Clone, Copy)]
enum Costly {
    Claim,
    Take,
    Quiesce,
    Pin,
}

impl Costly {
    /// Combien en sont servies par fenêtre.
    const fn most(self) -> u32 {
        match self {
            Self::Claim => CLAIMS_MAX,
            Self::Take => TAKES_MAX,
            Self::Quiesce => QUIESCES_MAX,
            Self::Pin => PINNINGS_MAX,
        }
    }
}

/// Les demandes d'une fonction servies à un droit dans sa fenêtre en cours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tally {
    /// L'étiquette du droit.
    right: u32,
    /// Leur nombre, par sorte ([`Costly`]) ; tous à 0 : compte libre.
    served: [u32; 4],
    /// L'heure de la première.
    since: u64,
}

impl Tally {
    const FREE: Self = Self {
        right: 0,
        served: [0; 4],
        since: 0,
    };

    fn live(&self, now: u64) -> bool {
        self.served != [0; 4] && now.saturating_sub(self.since) < CLAIMS_NS
    }

    /// Le compte de `right` parmi `tallies`, neuf si sa fenêtre est finie. `None` : tous
    /// sont pris par d'autres.
    fn of(tallies: &mut [Self; TALLIES], right: u32, now: u64) -> Option<&mut Self> {
        let at = tallies
            .iter()
            .position(|tally| tally.live(now) && tally.right == right)
            .or_else(|| tallies.iter().position(|tally| !tally.live(now)))?;
        let tally = tallies.get_mut(at)?;
        if !tally.live(now) {
            *tally = Self {
                right,
                since: now,
                ..Self::FREE
            };
        }
        Some(tally)
    }

    /// La place du compte de `what`, s'il en reste à servir.
    fn left(&mut self, what: Costly) -> Option<&mut u32> {
        self.served
            .get_mut(what as usize)
            .filter(|served| **served < what.most())
    }
}

impl Entry {
    /// `what` se prend-il d'une carte dans cet état ? Une carte allumée ne
    /// prête pas ses registres en bloc, et les siens ne se prennent
    /// d'aucune autre.
    const fn lends(&self, what: What) -> bool {
        match what {
            What::Registers => !self.lit,
            What::DisplayRegisters => self.lit,
            What::Screen => self.open,
            What::Dma | What::Interrupt | What::HostWindow => true,
        }
    }
}

/// Le rang que porte une demande de `what`, s'il est de ceux qu'elle admet.
fn rank_of(what: u64, rank: u64) -> Option<u8> {
    let most = match What::from_word(what)? {
        What::DisplayRegisters => DISPLAY_RUNS.len(),
        _ => 1,
    };
    u8::try_from(rank)
        .ok()
        .filter(|&rank| usize::from(rank) < most)
}

/// Ce qu'un pilote veut de l'écran qu'il a emprunté.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// Montrer l'image de ce rang, 0 ou 1.
    Show(u8),
    /// Garder ce qui est à l'écran.
    Renew,
    /// Rendre l'écran, ou savoir s'il l'est.
    Return,
}

/// Ce que demande un appel à la porte de l'écran ([`What::Screen`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// Prêter les deux images, si la porte du gestionnaire l'admet au titre de
    /// `decision` : répondre [`granted`] avec la poignée, ou [`status`]
    /// ([`STATUS_DEVICE`], [`STATUS_OWED`]).
    Borrow {
        /// L'empreinte de ce que le pilote a compris.
        decision: u64,
    },
    /// Faire `want` du prêt, puis répondre `[STATUS_OK, 0, 0, 0]`, ou [`status`]
    /// ([`STATUS_DEVICE`]).
    Loan {
        /// L'empreinte présentée.
        decision: u64,
        /// Ce qui est demandé.
        want: Want,
    },
}

/// Lit `call`, reçu à la porte de l'écran de la carte à `address`, dont la
/// poignée étiquetée `door` est la seule servie.
///
/// # Errors
///
/// Les mots du refus.
pub fn asked(call: &Call, door: u64, address: u16) -> Result<Asked, Words> {
    if call.label != LABEL || call.bytes != 0 || call.handles != 0 {
        return Err(status(STATUS_BAD_REQUEST));
    }
    let [op, at, decision, rank] = call.words;
    if call.caller != door || at != u64::from(address) {
        return Err(status(STATUS_DENIED));
    }
    let want = match (op, rank) {
        (OP_BORROW, 0) => return Ok(Asked::Borrow { decision }),
        (OP_SHOW, 0) => Want::Show(0),
        (OP_SHOW, 1) => Want::Show(1),
        (OP_RENEW, 0) => Want::Renew,
        (OP_RETURN, 0) => Want::Return,
        _ => return Err(status(STATUS_BAD_REQUEST)),
    };
    Ok(Asked::Loan { decision, want })
}

/// Ce que le service doit faire d'un appel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Répondre ces mots, sans rien faire d'autre.
    Reply(Words),
    /// Mettre en service la fonction de la place `slot` (décodage,
    /// maîtrise du bus, interruption), puis répondre ce que rend
    /// [`Registry::claimed`], ou [`Registry::failed`].
    Claim {
        /// La place, inférieure à [`FUNCTIONS`].
        slot: usize,
        /// Adresse PCI de la fonction : bus aux bits 8 à 15, périphérique
        /// aux bits 3 à 7, fonction aux bits 0 à 2.
        address: u16,
    },
    /// Confier au demandeur cette capacité de la fonction de la place
    /// `slot` : répondre [`granted`] avec la poignée, ou [`status`]
    /// ([`STATUS_DEVICE`]) si elle ne peut pas être produite.
    Take {
        /// La place.
        slot: usize,
        /// Adresse PCI de la fonction.
        address: u16,
        /// Ce qu'il faut confier.
        what: What,
        /// La suite de pages d'une carte allumée ; 0 sinon.
        rank: u8,
        /// Première page de sa part de l'arène DMA.
        first: u32,
        /// Pages de sa part de l'arène DMA.
        pages: u32,
    },
    /// Couper la maîtrise du bus de la fonction de la place `slot` (bit 2
    /// du registre de commande), la relire coupée, puis répondre
    /// `[STATUS_OK, 0, 0, 0]`, ou [`status`] ([`STATUS_DEVICE`]) si elle
    /// reste ouverte.
    Quiesce {
        /// La place.
        slot: usize,
        /// Adresse PCI de la fonction.
        address: u16,
    },
    /// Épingler la mémoire jointe pour la fonction de la place `slot`,
    /// l'ouvrir à elle seule (IOMMU) et la garder au rang `rank` (celle
    /// qui y était est rendue) : répondre [`granted`] avec sa taille, sans
    /// poignée, ou [`status`] ([`STATUS_DEVICE`]).
    Pin {
        /// La place.
        slot: usize,
        /// Adresse PCI de la fonction.
        address: u16,
        /// Le rang, inférieur à [`PINS`].
        rank: usize,
    },
}

/// Le côté gestionnaire : les fonctions, qui les tient, les parts de
/// l'arène DMA.
#[derive(Debug)]
pub struct Registry {
    entries: [Option<Entry>; FUNCTIONS],
    arena: u32,
    next: u32,
    tables: [[u8; 4]; TABLES],
    table_count: usize,
    processors: Option<u32>,
    chips: Chips,
    /// L'heure de la demande ; la dernière connue si l'horloge manque.
    now: u64,
}

impl Registry {
    /// Registre vide, avec une arène DMA de `arena_pages` pages à
    /// partager.
    #[must_use]
    pub const fn new(arena_pages: u32) -> Self {
        Self {
            entries: [None; FUNCTIONS],
            arena: arena_pages,
            next: 0,
            tables: [[0; 4]; TABLES],
            table_count: 0,
            processors: None,
            chips: Chips::none(),
            now: 0,
        }
    }

    /// Dit l'heure, en ns monotones, avant [`Registry::decide`]. `None`, ou une heure
    /// qui recule : celle d'avant reste.
    pub fn at(&mut self, now: Option<u64>) {
        self.now = self.now.max(now.unwrap_or(0));
    }

    /// Retient la table des droits par puce, lue au démarrage du
    /// gestionnaire. Sans elle, aucun droit par puce n'ouvre rien.
    pub const fn restrict(&mut self, chips: Chips) {
        self.chips = chips;
    }

    /// La fonction de la place `slot`, telle qu'inventoriée.
    #[must_use]
    pub fn inventoried(&self, slot: usize) -> Option<Function> {
        self.entries.get(slot)?.map(|entry| entry.function)
    }

    /// Inscrit `function`. Faux si le registre est plein, l'adresse déjà
    /// inscrite ou la classe hors de 24 bits.
    pub fn push(&mut self, function: Function) -> bool {
        let known = self
            .entries
            .iter()
            .flatten()
            .any(|entry| entry.function.address == function.address);
        let free = self.entries.iter_mut().find(|entry| entry.is_none());
        match free {
            Some(slot) if !known && function.class <= 0xFF_FFFF => {
                *slot = Some(Entry {
                    function,
                    claimed: false,
                    owner: 0,
                    placed: false,
                    fresh: false,
                    first: 0,
                    pages: 0,
                    registers: 0,
                    interrupt: Interrupt::Polled,
                    ready: false,
                    layout: None,
                    window: 0,
                    lit: false,
                    open: false,
                    tallies: [Tally::FREE; TALLIES],
                });
                true
            }
            _ => false,
        }
    }

    /// Inscrit la signature d'une table ACPI. Faux, sans rien inscrire,
    /// au-delà de [`TABLES`].
    pub fn table(&mut self, signature: [u8; 4]) -> bool {
        match self.tables.get_mut(self.table_count) {
            Some(slot) => {
                *slot = signature;
                self.table_count = self.table_count.saturating_add(1);
                true
            }
            None => false,
        }
    }

    /// Retient le nombre de processeurs logiques en service. Faux, sans
    /// rien retenir, au-delà de [`PROCESSORS_MAX`].
    pub const fn processors(&mut self, count: u32) -> bool {
        let sound = count <= PROCESSORS_MAX;
        if sound {
            self.processors = Some(count);
        }
        sound
    }

    /// L'étiquette qui tient la fonction à `address`, s'il y en a une :
    /// celle qui l'a réclamée.
    #[must_use]
    pub fn owner(&self, address: u16) -> Option<u32> {
        self.entries
            .iter()
            .flatten()
            .find(|entry| entry.function.address == address && entry.claimed)
            .map(|entry| entry.owner)
    }

    /// Ce qu'il faut faire de `call`.
    pub fn decide(&mut self, call: &Call) -> Action {
        let refuse = |refusal| Action::Reply(status(refusal));
        // Une seule demande porte une poignée, et elle en porte une.
        let lends = u8::from(call.words[0] == OP_PIN);
        if call.label != LABEL || call.bytes != 0 || call.handles != lends {
            return refuse(STATUS_BAD_REQUEST);
        }
        // L'étiquette est le droit du manifeste : une classe exacte, une
        // classe restreinte à des puces, ou le droit de lister.
        let Some(right) = Right::from_label(call.caller, &self.chips) else {
            return refuse(STATUS_DENIED);
        };
        match call.words {
            [OP_CLAIM, class, index, pages] => self.claim(right, class, index, pages),
            [OP_TAKE, address, what, rank] => {
                let Some((what, rank)) = What::from_word(what).zip(rank_of(what, rank)) else {
                    return refuse(STATUS_BAD_REQUEST);
                };
                match self.held(right, address) {
                    None => refuse(STATUS_DENIED),
                    Some((_, entry))
                        if what == What::Interrupt && entry.interrupt == Interrupt::Polled
                            || what == What::HostWindow && entry.window == 0
                            || what == What::Dma && entry.pages == 0
                            || !entry.lends(what) =>
                    {
                        refuse(STATUS_NONE)
                    }
                    Some((slot, _)) if !self.serves(slot, Costly::Take) => refuse(STATUS_BUSY),
                    Some((slot, entry)) => {
                        // La fenêtre ne se prend qu'une fois par
                        // réclamation : une seule poignée en dérive des
                        // blobs.
                        if what == What::HostWindow
                            && let Some(Some(kept)) = self.entries.get_mut(slot)
                        {
                            kept.window = 0;
                        }
                        Action::Take {
                            slot,
                            address: entry.function.address,
                            what,
                            rank,
                            first: entry.first,
                            pages: entry.pages,
                        }
                    }
                }
            }
            [OP_VIRTIO, address, part, 0] => {
                let Some(part) = Part::from_word(part) else {
                    return refuse(STATUS_BAD_REQUEST);
                };
                match self.held(right, address) {
                    None => refuse(STATUS_DENIED),
                    Some((_, entry)) => entry
                        .layout
                        .and_then(|layout| layout.part(part))
                        .map_or_else(|| refuse(STATUS_NONE), Action::Reply),
                }
            }
            [OP_QUIESCE, address, 0, 0] => match self.held(right, address) {
                None => refuse(STATUS_DENIED),
                Some((slot, _)) if !self.serves(slot, Costly::Quiesce) => refuse(STATUS_BUSY),
                Some((slot, entry)) => Action::Quiesce {
                    slot,
                    address: entry.function.address,
                },
            },
            [OP_PIN, address, rank, 0] => {
                let Some(rank) = usize::try_from(rank).ok().filter(|_| rank < PINS) else {
                    return refuse(STATUS_BAD_REQUEST);
                };
                let pins = right
                    .class()
                    .is_some_and(|class| PIN_CLASSES.contains(&class));
                match self.held(right, address).filter(|_| pins) {
                    None => refuse(STATUS_DENIED),
                    Some((slot, _)) if !self.serves(slot, Costly::Pin) => refuse(STATUS_BUSY),
                    Some((slot, entry)) => Action::Pin {
                        slot,
                        address: entry.function.address,
                        rank,
                    },
                }
            }
            [OP_LIST, listed, rank, 0] => {
                let Some(listed) = Listed::from_word(listed) else {
                    return refuse(STATUS_BAD_REQUEST);
                };
                if right != Right::List {
                    return refuse(STATUS_DENIED);
                }
                Action::Reply(self.listed(listed, rank))
            }
            _ => refuse(STATUS_BAD_REQUEST),
        }
    }

    /// La ligne de rang `rank` de la liste `listed`, ou [`STATUS_NONE`]
    /// au-delà de la dernière.
    fn listed(&self, listed: Listed, rank: u64) -> Words {
        let rank = usize::try_from(rank).unwrap_or(usize::MAX);
        let line = match listed {
            Listed::Function => self.entries.iter().flatten().nth(rank).map(|entry| {
                let function = entry.function;
                (
                    u64::from(function.address) | u64::from(function.class) << 16,
                    u64::from(function.vendor) | u64::from(function.device) << 16,
                )
            }),
            Listed::Table => self
                .tables
                .get(rank)
                .filter(|_| rank < self.table_count)
                .map(|signature| (u64::from(u32::from_le_bytes(*signature)), 0)),
            Listed::Processors => self
                .processors
                .filter(|_| rank == 0)
                .map(|count| (u64::from(count), 0)),
        };
        line.map_or(status(STATUS_NONE), |(first, second)| {
            [STATUS_OK, first, second, 0]
        })
    }

    /// La fonction à `address`, si `right` la permet, l'a réclamée et
    /// qu'elle est en service. Une fonction inconnue et une fonction d'un
    /// autre se refusent de la même façon : le registre ne renseigne pas.
    fn held(&self, right: Right, address: u64) -> Option<(usize, Entry)> {
        self.entries.iter().enumerate().find_map(|(slot, entry)| {
            let entry = entry.as_ref()?;
            let mine = entry.ready
                && entry.owner == right.label()
                && right.admits(&self.chips, &entry.function);
            (u64::from(entry.function.address) == address && mine).then_some((slot, *entry))
        })
    }

    /// Compte une demande de plus de qui tient la fonction de la case `slot`. `false` :
    /// trop dans cette fenêtre, rien n'a changé.
    fn serves(&mut self, slot: usize, what: Costly) -> bool {
        let now = self.now;
        let Some(Some(entry)) = self.entries.get_mut(slot) else {
            return false;
        };
        let Some(served) =
            Tally::of(&mut entry.tallies, entry.owner, now).and_then(|tally| tally.left(what))
        else {
            return false;
        };
        *served = served.saturating_add(1);
        true
    }

    fn claim(&mut self, right: Right, class: u64, index: u64, pages: u64) -> Action {
        let refuse = |refusal| Action::Reply(status(refusal));
        let (Ok(class), Ok(pages)) = (u32::try_from(class), u32::try_from(pages)) else {
            return refuse(STATUS_BAD_REQUEST);
        };
        // Zéro page : un pilote sans mémoire DMA (relecture de la 0.37.0).
        if class > 0xFF_FFFF || u64::from(pages) > DMA_PAGES_MAX {
            return refuse(STATUS_BAD_REQUEST);
        }
        // La classe du demandeur, exactement, ou rien.
        if right.class() != Some(class) {
            return refuse(STATUS_DENIED);
        }
        // Le rang compte les seules fonctions que le droit permet : une
        // puce hors de la liste n'est pas vue.
        let chips = self.chips;
        let found = self
            .entries
            .iter_mut()
            .enumerate()
            .filter_map(|(slot, entry)| Some((slot, entry.as_mut()?)))
            .filter(|(_, entry)| right.admits(&chips, &entry.function))
            .zip(0u64..)
            .find_map(|(found, rank)| (rank == index).then_some(found));
        let Some((slot, entry)) = found else {
            return refuse(STATUS_NONE);
        };
        // Tenue par un autre droit (la classe entière et une puce de
        // cette classe) : refusée, comme une fonction d'un autre.
        if entry.claimed && entry.owner != right.label() {
            return refuse(STATUS_DENIED);
        }
        // Trop souvent : refusée sans rien changer.
        let Some(served) = Tally::of(&mut entry.tallies, right.label(), self.now)
            .and_then(|tally| tally.left(Costly::Claim))
        else {
            return refuse(STATUS_BUSY);
        };
        if !entry.placed {
            // Première réclamation : une part neuve de l'arène, qui reste
            // à cette fonction, vide pour un pilote sans DMA.
            let Some(end) = self
                .next
                .checked_add(pages)
                .filter(|end| *end <= self.arena)
            else {
                return refuse(STATUS_BUSY);
            };
            entry.placed = true;
            entry.fresh = true;
            entry.first = self.next;
            entry.pages = pages;
            self.next = end;
        } else if entry.pages != pages {
            return refuse(STATUS_BUSY);
        }
        *served = served.saturating_add(1);
        entry.claimed = true;
        entry.owner = right.label();
        entry.ready = false;
        entry.window = 0;
        entry.lit = false;
        entry.open = false;
        Action::Claim {
            slot,
            address: entry.function.address,
        }
    }

    /// La réponse à [`Action::Claim`] quand la fonction est en service :
    /// ses registres font `registers` octets (des pages entières,
    /// [`REGISTERS_MAX`] au plus), elle prévient par `interrupt`.
    pub fn claimed(&mut self, slot: usize, interrupt: Interrupt, registers: u64) -> Words {
        self.put_in_service(slot, interrupt, registers, None)
    }

    /// Comme [`Registry::claimed`], pour une fonction virtio moderne dont
    /// les structures sont dans les registres confiés, à `layout`. Une
    /// disposition qui sort des registres ne se garde pas : la mise en
    /// service échoue.
    pub fn claimed_virtio(
        &mut self,
        slot: usize,
        interrupt: Interrupt,
        registers: u64,
        layout: VirtioLayout,
    ) -> Words {
        if layout.within(registers) {
            self.put_in_service(slot, interrupt, registers, Some(layout))
        } else {
            self.failed(slot)
        }
    }

    fn put_in_service(
        &mut self,
        slot: usize,
        interrupt: Interrupt,
        registers: u64,
        layout: Option<VirtioLayout>,
    ) -> Words {
        let sound = registers != 0 && registers.is_multiple_of(PAGE) && registers <= REGISTERS_MAX;
        match self.entries.get_mut(slot) {
            Some(Some(entry)) if sound && entry.claimed && !entry.ready => {
                entry.ready = true;
                entry.fresh = false;
                entry.interrupt = interrupt;
                entry.registers = registers;
                entry.layout = layout;
                [
                    STATUS_OK,
                    u64::from(entry.function.address) | (interrupt as u64) << 16,
                    registers,
                    u64::from(entry.pages),
                ]
            }
            _ => self.failed(slot),
        }
    }

    /// Annonce la fenêtre de l'hôte, de `bytes` octets, de la fonction en
    /// service de la case `slot` : elle pourra être prise
    /// ([`What::HostWindow`]). `false`, rien n'est gardé : fonction qui
    /// n'est pas en service ou pas d'une classe de [`PIN_CLASSES`]
    /// (l'affichage), fenêtre déjà annoncée, vide, qui n'est pas faite de
    /// pages entières ou de plus de [`WINDOW_MAX`]. Une nouvelle
    /// réclamation de la fonction l'oublie.
    pub fn window(&mut self, slot: usize, bytes: u64) -> bool {
        let sound = bytes != 0 && bytes.is_multiple_of(PAGE) && bytes <= WINDOW_MAX;
        match self.entries.get_mut(slot) {
            Some(Some(entry))
                if sound
                    && entry.ready
                    && entry.window == 0
                    && PIN_CLASSES.contains(&entry.function.class) =>
            {
                entry.window = bytes;
                true
            }
            _ => false,
        }
    }

    /// Dit que la fonction en service de la case `slot` est une carte
    /// d'affichage allumée, adoptée telle quelle : ses registres ne se
    /// prennent plus que page par page. Une nouvelle réclamation l'oublie.
    pub fn adopted(&mut self, slot: usize) {
        if let Some(Some(entry)) = self.entries.get_mut(slot) {
            entry.lit = entry.ready;
        }
    }

    /// Ouvre la carte adoptée de la case `slot` : la porte de son écran pourra
    /// être prise ([`What::Screen`]). Ce qui est prêté, le fil de l'écran en
    /// décide à chaque demande (`quartz_igd::Gate`). `false`, rien n'est ouvert :
    /// fonction qui n'est pas adoptée, pas une carte intégrée d'Intel, tenue
    /// par un autre droit qu'un droit par puce. Une nouvelle réclamation la
    /// referme.
    pub fn open(&mut self, slot: usize) -> bool {
        match self.entries.get_mut(slot) {
            Some(Some(entry))
                if entry.ready
                    && entry.lit
                    && is_chip_right(entry.owner)
                    && entry.function.class == CLASS_VGA
                    && entry.function.vendor == STOLEN_VENDOR =>
            {
                entry.open = true;
                true
            }
            _ => false,
        }
    }

    /// La réponse à [`Action::Claim`] quand la mise en service échoue :
    /// la fonction n'est tenue par personne. Une part de l'arène choisie
    /// pour cette réclamation est rendue ; une part déjà confiée reste à la
    /// fonction, que l'ancienne carte pourrait encore viser.
    pub fn failed(&mut self, slot: usize) -> Words {
        if let Some(Some(entry)) = self.entries.get_mut(slot) {
            // La dernière choisie : les réclamations se servent une à une.
            if entry.fresh && entry.first.checked_add(entry.pages) == Some(self.next) {
                self.next = entry.first;
                entry.placed = false;
                entry.fresh = false;
            }
            entry.claimed = false;
            entry.ready = false;
        }
        status(STATUS_DEVICE)
    }
}

/// Pourquoi le client n'a rien obtenu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// L'appel au noyau a échoué.
    Link(E),
    /// Le gestionnaire refuse, avec cet état.
    Refused(u64),
    /// La réponse n'est pas du protocole : rien n'en a été gardé.
    Malformed,
}

/// Une fonction réclamée et mise en service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Claim {
    /// Adresse PCI : bus aux bits 8 à 15, périphérique aux bits 3 à 7,
    /// fonction aux bits 0 à 2.
    pub address: u16,
    /// Comment le contrôleur prévient.
    pub interrupt: Interrupt,
    /// Octets de la mémoire des registres.
    pub registers: u64,
    /// Pages de la part de l'arène DMA.
    pub dma_pages: u64,
}

fn refusal<E>(reply: Words) -> Error<E> {
    match reply {
        [status @ 1..=0xFF, 0, 0, 0] => Error::Refused(status),
        _ => Error::Malformed,
    }
}

/// Réclame la fonction de rang `index` de la classe `class`, avec
/// `dma_pages` pages de l'arène. `Ok(None)` : pas de fonction à ce rang.
///
/// # Errors
///
/// [`Error`] ; une poignée jointe à la réponse est fermée.
pub fn claim<L: Link>(
    link: &mut L,
    class: u32,
    index: u64,
    dma_pages: u64,
) -> Result<Option<Claim>, Error<L::Error>> {
    let (reply, handle) = link
        .call_for_handle(LABEL, [OP_CLAIM, u64::from(class), index, dma_pages])
        .map_err(Error::Link)?;
    if let Some(granted) = handle {
        link.discard(granted.handle);
        return Err(Error::Malformed);
    }
    match reply {
        [STATUS_OK, placed, registers, pages] => {
            let sound = registers != 0
                && registers.is_multiple_of(PAGE)
                && registers <= REGISTERS_MAX
                && pages == dma_pages;
            let address = u16::try_from(placed & 0xFFFF).ok();
            match (address, Interrupt::from_word(placed >> 16)) {
                (Some(address), Some(interrupt)) if sound => Ok(Some(Claim {
                    address,
                    interrupt,
                    registers,
                    dma_pages,
                })),
                _ => Err(Error::Malformed),
            }
        }
        [STATUS_NONE, 0, 0, 0] => Ok(None),
        _ => Err(refusal(reply)),
    }
}

/// Prend `what` (rang 0) de la fonction réclamée : la poignée, dans la table du
/// client. La taille d'une mémoire est vérifiée contre ce que le
/// gestionnaire a annoncé et contre ce que le noyau en dit.
///
/// # Errors
///
/// [`Error`] ; une poignée qui n'est pas celle attendue est fermée.
pub fn take<L: Link>(link: &mut L, claim: &Claim, what: What) -> Result<u64, Error<L::Error>> {
    let expected = match what {
        What::Registers => claim.registers,
        What::Dma => claim.dma_pages.saturating_mul(PAGE),
        // La première suite.
        What::DisplayRegisters => return take_display(link, claim, 0),
        What::Interrupt | What::Screen => 0,
        // Leur taille n'est pas connue d'avance : jugée à part.
        What::HostWindow => return take_window(link, claim).map(|granted| granted.handle),
    };
    take_exact(link, claim, (what, 0), expected)
}

/// Prend la suite de pages de rang `run` de [`DISPLAY_RUNS`] d'une carte
/// d'affichage allumée, en lecture.
///
/// # Errors
///
/// [`Error`] ([`STATUS_NONE`] : la carte n'est pas de celles-là).
pub fn take_display<L: Link>(link: &mut L, claim: &Claim, run: u8) -> Result<u64, Error<L::Error>> {
    let pages = DISPLAY_RUNS
        .get(usize::from(run))
        .map_or(0, |&(_, pages)| u64::from(pages));
    let bytes = pages.saturating_mul(PAGE);
    take_exact(link, claim, (What::DisplayRegisters, run), bytes)
}

/// Demande `want` de l'écran emprunté au titre de `decision`. Une erreur ne dit
/// pas que rien n'a été écrit : la demande a pu passer et la réponse se perdre.
///
/// # Errors
///
/// [`Error`] ([`STATUS_NONE`] : le gestionnaire n'ouvre pas cette carte ;
/// [`STATUS_DEVICE`] : refusé, ou pas confirmé).
pub fn ask<L: Link>(
    link: &mut L,
    claim: &Claim,
    decision: u64,
    want: Want,
) -> Result<(), Error<L::Error>> {
    let (op, rank) = match want {
        Want::Show(rank) => (OP_SHOW, rank),
        Want::Renew => (OP_RENEW, 0),
        Want::Return => (OP_RETURN, 0),
    };
    let address = u64::from(claim.address);
    order(link, [op, address, decision, u64::from(rank)])
}

/// Une demande dont la réponse n'est qu'un accord, sans poignée.
fn order<L: Link>(link: &mut L, words: Words) -> Result<(), Error<L::Error>> {
    let (reply, handle) = link.call_for_handle(LABEL, words).map_err(Error::Link)?;
    if let Some(granted) = handle {
        link.discard(granted.handle);
        return Err(Error::Malformed);
    }
    match reply {
        [STATUS_OK, 0, 0, 0] => Ok(()),
        _ => Err(refusal(reply)),
    }
}

/// Prend ce dont la taille est connue d'avance.
fn take_exact<L: Link>(
    link: &mut L,
    claim: &Claim,
    (what, rank): (What, u8),
    expected: u64,
) -> Result<u64, Error<L::Error>> {
    let words = [
        OP_TAKE,
        u64::from(claim.address),
        what as u64,
        u64::from(rank),
    ];
    let (reply, handle) = link.call_for_handle(LABEL, words).map_err(Error::Link)?;
    match (reply, handle) {
        ([STATUS_OK, bytes, 0, 0], Some(granted))
            if bytes == expected && granted.bytes == expected =>
        {
            Ok(granted.handle)
        }
        (_, Some(granted)) => {
            link.discard(granted.handle);
            Err(Error::Malformed)
        }
        ([STATUS_OK, ..], None) => Err(Error::Malformed),
        (_, None) => Err(refusal(reply)),
    }
}

/// Prend la fenêtre de l'hôte de la carte graphique réclamée : la
/// poignée, dans la table du client, et sa taille. Le pilote ne connaît
/// pas cette taille d'avance : celle que le gestionnaire annonce doit être
/// celle que le noyau dit de la poignée, faite de pages entières, de
/// [`WINDOW_MAX`] au plus.
///
/// # Errors
///
/// [`Error`] ([`STATUS_NONE`] : la carte n'a pas de fenêtre) ; une poignée
/// qui n'est pas celle attendue est fermée.
pub fn take_window<L: Link>(link: &mut L, claim: &Claim) -> Result<Granted, Error<L::Error>> {
    let address = u64::from(claim.address);
    let words = [OP_TAKE, address, What::HostWindow as u64, 0];
    take_sized(link, words, WINDOW_MAX)
}

/// Emprunte les pixels des deux images d'une carte graphique intégrée, effacés,
/// en mémoire volée (lecture, écriture, projection, écriture combinée), au titre
/// de `decision` : la poignée et leur taille, jugée comme celle de la fenêtre ([`take_window`]), de
/// [`STOLEN_MAX`] au plus.
///
/// # Errors
///
/// [`Error`] ([`STATUS_NONE`] : pas d'image à confier ; [`STATUS_OWED`] : un
/// retour est à demander ; [`STATUS_DEVICE`] : le
/// gestionnaire n'a pas compris la même chose, ou refuse) ; une
/// poignée qui n'est pas celle attendue est fermée.
pub fn borrow<L: Link>(
    link: &mut L,
    claim: &Claim,
    decision: u64,
) -> Result<Granted, Error<L::Error>> {
    let words = [OP_BORROW, u64::from(claim.address), decision, 0];
    take_sized(link, words, STOLEN_MAX)
}

/// Prend une mémoire dont la taille n'est pas connue d'avance.
fn take_sized<L: Link>(link: &mut L, words: Words, most: u64) -> Result<Granted, Error<L::Error>> {
    let (reply, handle) = link.call_for_handle(LABEL, words).map_err(Error::Link)?;
    match (reply, handle) {
        ([STATUS_OK, bytes, 0, 0], Some(granted))
            if granted.bytes == bytes
                && bytes != 0
                && bytes.is_multiple_of(PAGE)
                && bytes <= most =>
        {
            Ok(granted)
        }
        (_, Some(granted)) => {
            link.discard(granted.handle);
            Err(Error::Malformed)
        }
        ([STATUS_OK, ..], None) => Err(Error::Malformed),
        (_, None) => Err(refusal(reply)),
    }
}

/// Fait couper par le gestionnaire la maîtrise du bus de la fonction
/// réclamée : `Ok(())` sur le seul accord `[STATUS_OK, 0, 0, 0]`, sans
/// poignée.
///
/// # Errors
///
/// [`Error`] ; une poignée jointe à la réponse est fermée.
pub fn quiesce<L: Link>(link: &mut L, claim: &Claim) -> Result<(), Error<L::Error>> {
    order(link, [OP_QUIESCE, u64::from(claim.address), 0, 0])
}

/// Ce que le pilote sait faire de plus de son lien vers le gestionnaire :
/// joindre une poignée.
pub trait Lend: Link {
    /// Comme [`Link::call_for_handle`], en joignant un double de la
    /// mémoire `lent` réduit à la lecture ; l'appelant garde `lent`.
    ///
    /// # Errors
    ///
    /// L'appel au noyau a échoué.
    fn call_lending(
        &mut self,
        label: u32,
        words: Words,
        lent: u64,
    ) -> Result<(Words, Option<Granted>), Self::Error>;
}

/// Fait épingler par le gestionnaire, pour la fonction réclamée et au rang
/// `rank`, la mémoire `lent` de `bytes` octets (prêtée en lecture seule,
/// le pilote la garde) : ouverte à la seule fonction dans l'IOMMU, elle
/// remplace celle du même rang. La taille répondue doit être `bytes`.
///
/// # Errors
///
/// [`Error`] ; une poignée jointe à la réponse est fermée.
pub fn pin<L: Lend>(
    link: &mut L,
    claim: &Claim,
    rank: u64,
    lent: u64,
    bytes: u64,
) -> Result<(), Error<L::Error>> {
    let (reply, handle) = link
        .call_lending(LABEL, [OP_PIN, u64::from(claim.address), rank, 0], lent)
        .map_err(Error::Link)?;
    match (reply, handle) {
        ([STATUS_OK, said, 0, 0], None) if said == bytes => Ok(()),
        (_, Some(granted)) => {
            link.discard(granted.handle);
            Err(Error::Malformed)
        }
        ([STATUS_OK, ..], None) => Err(Error::Malformed),
        (_, None) => Err(refusal(reply)),
    }
}

/// Où sont les structures virtio de la fonction réclamée ; `Ok(None)` :
/// ce n'est pas une fonction virtio moderne. Chaque plage est vérifiée
/// contre les registres annoncés.
///
/// # Errors
///
/// [`Error`] ; une poignée jointe à une réponse est fermée.
pub fn virtio<L: Link>(
    link: &mut L,
    claim: &Claim,
) -> Result<Option<VirtioLayout>, Error<L::Error>> {
    let mut ask = |part: Part| -> Result<Option<(Region, u32)>, Error<L::Error>> {
        let (reply, handle) = link
            .call_for_handle(LABEL, [OP_VIRTIO, u64::from(claim.address), part as u64, 0])
            .map_err(Error::Link)?;
        if let Some(granted) = handle {
            link.discard(granted.handle);
            return Err(Error::Malformed);
        }
        match reply {
            [STATUS_OK, offset, length, extra] => {
                let region = match (u32::try_from(offset), u32::try_from(length)) {
                    (Ok(offset), Ok(length)) => Region { offset, length },
                    _ => return Err(Error::Malformed),
                };
                let extra = u32::try_from(extra).map_err(|_| Error::Malformed)?;
                if !region.within(claim.registers) || (part != Part::Notify && extra != 0) {
                    return Err(Error::Malformed);
                }
                Ok(Some((region, extra)))
            }
            [STATUS_NONE, 0, 0, 0] => Ok(None),
            _ => Err(refusal(reply)),
        }
    };
    let Some((common, _)) = ask(Part::Common)? else {
        return Ok(None);
    };
    let (Some((notify, notify_multiplier)), Some((isr, _))) = (ask(Part::Notify)?, ask(Part::Isr)?)
    else {
        return Err(Error::Malformed);
    };
    let device = ask(Part::Device)?.map(|(region, _)| region);
    Ok(Some(VirtioLayout {
        common,
        notify,
        notify_multiplier,
        isr,
        device,
    }))
}

/// Une demande [`OP_LIST`] : les deux mots de la ligne, `Ok(None)`
/// au-delà de la dernière.
fn listed<L: Link>(
    link: &mut L,
    listed: Listed,
    rank: u64,
) -> Result<Option<(u64, u64)>, Error<L::Error>> {
    let (reply, handle) = link
        .call_for_handle(LABEL, [OP_LIST, listed as u64, rank, 0])
        .map_err(Error::Link)?;
    if let Some(granted) = handle {
        link.discard(granted.handle);
        return Err(Error::Malformed);
    }
    match reply {
        [STATUS_OK, first, second, 0] => Ok(Some((first, second))),
        [STATUS_NONE, 0, 0, 0] => Ok(None),
        _ => Err(refusal(reply)),
    }
}

/// La fonction PCI de rang `rank` (moins de [`FUNCTIONS`]) dans la liste
/// du gestionnaire ; `Ok(None)` au-delà de la dernière. Demande le droit
/// [`RIGHT_LIST`].
///
/// # Errors
///
/// [`Error`] ; une poignée jointe à la réponse est fermée.
pub fn function<L: Link>(link: &mut L, rank: u64) -> Result<Option<Function>, Error<L::Error>> {
    let Some((placed, identity)) = listed(link, Listed::Function, rank)? else {
        return Ok(None);
    };
    let [a0, a1, c0, c1, c2, 0, 0, 0] = placed.to_le_bytes() else {
        return Err(Error::Malformed);
    };
    let [v0, v1, d0, d1, 0, 0, 0, 0] = identity.to_le_bytes() else {
        return Err(Error::Malformed);
    };
    Ok(Some(Function {
        address: u16::from_le_bytes([a0, a1]),
        class: u32::from_le_bytes([c0, c1, c2, 0]),
        vendor: u16::from_le_bytes([v0, v1]),
        device: u16::from_le_bytes([d0, d1]),
    }))
}

/// La signature de la table ACPI de rang `rank` (moins de [`TABLES`]) ;
/// `Ok(None)` au-delà de la dernière. Les octets viennent du
/// micrologiciel : à qui les affiche de les tenir pour quelconques.
/// Demande le droit [`RIGHT_LIST`].
///
/// # Errors
///
/// [`Error`] ; une poignée jointe à la réponse est fermée.
pub fn table<L: Link>(link: &mut L, rank: u64) -> Result<Option<[u8; 4]>, Error<L::Error>> {
    match listed(link, Listed::Table, rank)? {
        None => Ok(None),
        Some((signature, 0)) => u32::try_from(signature)
            .map(|signature| Some(signature.to_le_bytes()))
            .map_err(|_| Error::Malformed),
        Some(_) => Err(Error::Malformed),
    }
}

/// Le nombre de processeurs logiques en service, [`PROCESSORS_MAX`] au
/// plus ; `Ok(None)` si le gestionnaire ne le sait pas. Demande le droit
/// [`RIGHT_LIST`].
///
/// # Errors
///
/// [`Error`] ; une poignée jointe à la réponse est fermée.
pub fn processors<L: Link>(link: &mut L) -> Result<Option<u32>, Error<L::Error>> {
    match listed(link, Listed::Processors, 0)? {
        None => Ok(None),
        Some((count, 0)) => u32::try_from(count)
            .ok()
            .filter(|count| *count <= PROCESSORS_MAX)
            .map(Some)
            .ok_or(Error::Malformed),
        Some(_) => Err(Error::Malformed),
    }
}
