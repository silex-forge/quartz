//! Protocole de l'accélération graphique : ce que le pilote de la carte
//! (`quartz-gpud`) sert au moteur de rendu, et à lui seul.
//!
//! Le pilote ne comprend rien à ce qu'il transporte (Venus) : il crée un
//! contexte de rendu chez l'hôte, y soumet des octets, et confie au client
//! des **blobs**, morceaux de mémoire de l'hôte projetés dans la fenêtre de
//! la carte. Le client ne voit ni la carte, ni la fenêtre, ni un décalage,
//! ni une adresse : seulement une poignée de mémoire réduite à son blob.
//!
//! # Qui parle à qui
//!
//! Le moteur de rendu est **nommé par le manifeste** du pilote : son
//! étiquette (posée par `init`, qu'il ne peut pas changer) est connue au
//! départ, avant tout message ([`route`]). Lui seul parle ce protocole, et
//! il ne parle que celui-là : l'écran (image de balayage, curseur) lui est
//! refusé, comme l'accélération est refusée à tout autre appelant. Sans
//! moteur de rendu nommé, ou avec plusieurs, personne ne parle ce
//! protocole ([`sole_renderer`]), et aucun des nommés n'a l'écran. Un
//! service qui tient le point d'appel du pilote sans être nommé est, pour
//! lui, un client de l'écran : c'est au manifeste de ne le donner qu'au
//! compositeur et au moteur de rendu.
//!
//! # Demandes
//!
//! Étiquette de protocole [`LABEL`]. Aucune demande n'attend la carte : le
//! pilote répond aussitôt [`STATUS_PENDING`], fait le travail entre ses
//! autres appels, et le client vient chercher l'issue par
//! [`OP_RESULT`]. Une carte lente à répondre à ces commandes ne retient
//! donc ni le pilote, ni l'écran. Reste le cas où l'hôte retient la file
//! elle-même : plus bas.
//!
//! | Demande | Mots, joints | Issue, rendue par [`OP_RESULT`] |
//! |---|---|---|
//! | bonjour | [`OP_HELLO`], 0, 0, 0, et **une poignée** : le témoin de vie | état, octets du capset, octets de la fenêtre, 0, et **le capset** en octets joints |
//! | créer un blob | [`OP_BLOB_CREATE`], octets, identifiant, drapeaux | état, ressource, octets, mode de cache, et **une poignée** |
//! | détruire un blob | [`OP_BLOB_DESTROY`], ressource, 0, 0 | état |
//! | offrir un blob à l'écran | [`OP_BLOB_OFFER`], ressource, largeur et hauteur, octets par ligne | état, **aussitôt** |
//! | reprendre une image offerte | [`OP_BLOB_TAKE`], ressource, 0, 0 | état, **aussitôt** |
//! | soumettre | [`OP_SUBMIT`], 0, 0, 0, et les octets joints | état |
//! | au revoir | [`OP_BYE`], 0, 0, 0 | état : tout est rendu à la carte, contexte compris |
//! | l'issue | [`OP_RESULT`], 0, 0, 0 | [`STATUS_PENDING`] tant que la carte n'a pas fini |
//!
//! Une demande à la fois : tant que l'issue de la précédente n'est pas
//! venue chercher, les autres reçoivent [`STATUS_BUSY`], « bonjour »
//! compris.
//!
//! « Bonjour » ouvre une session : le pilote rend d'abord à la carte tout
//! ce que tenait la session d'avant, puis crée le contexte. Le **témoin de
//! vie** est une mémoire que le client dit payer : quand elle rend
//! `PeerClosed`, son payeur est mort, et le pilote ferme la session
//! ([`Server::client_gone`]). Cela ne prouve pas que le client le soit : il a
//! choisi cette mémoire. « Au revoir » ferme la session sans en ouvrir une
//! autre, pour un client qui n'a plus rien à rendre. Une soumission tient dans les octets d'un
//! message ([`MAX_SUBMIT_BYTES`]) : hors de son anneau, qui est dans un
//! blob, le moteur de rendu ne soumet que quelques dizaines d'octets.
//!
//! L'issue d'une soumission est celle de son **exécution** : le pilote y
//! joint une barrière sur la ligne de temps du contexte, et la carte ne
//! répond qu'une fois les octets exécutés. Une soumission qui prend plus
//! que le délai d'une commande (une attente, par exemple) condamne donc la
//! session : une attente se met dans l'anneau.
//!
//! # Une carte qui ne répond pas
//!
//! Le pilote donne à chaque commande un délai. Passé ce délai
//! ([`Server::expired`]), la **session** est condamnée, pas le pilote :
//! toute demande reçoit [`STATUS_DEVICE`], plus aucune commande ne part.
//! Si la réponse finit par venir, le pilote rend à la carte tout ce que la
//! session tenait, et un nouveau « bonjour » est permis.
//!
//! Une carte qui refuse de rendre un blob le garde : sa plage est condamnée
//! jusqu'à la relance du pilote, elle seule, et la demande qui l'a causé
//! reçoit [`STATUS_DEVICE`]. Une carte qui refuse de détruire le contexte, ou
//! dont la réponse n'est pas celle de la commande, laisse l'accélération
//! condamnée jusqu'à la relance : on ne sait plus ce que la fenêtre porte.
//!
//! **Reprendre une mémoire confiée ne dépend jamais de la carte** : c'est le
//! noyau qui le fait. Muette ou condamnée, elle ne reçoit plus rien, mais les
//! mémoires sont reprises, l'une après l'autre ([`Server::step`]).
//!
//! # Un hôte qui retient la file
//!
//! QEMU sert la file de contrôle en série, et créer un blob y attend le
//! contexte de rendu : un contexte occupé retiendrait la file entière,
//! l'écran avec. La barrière des soumissions l'évite : rien n'est demandé
//! à un contexte qui n'a pas fini. Si un lot de l'écran reste pourtant
//! sans réponse derrière une commande accélérée ([`silence`]), le pilote
//! ne se croit pas devant une carte morte : il attend plus longtemps, et
//! c'est la session qu'il condamne. Relancé, il ne rouvre l'accélération
//! qu'après un repos ([`opening`]) : quoi que fasse le moteur de rendu, il
//! ne peut pas épuiser les relances permises.
//!
//! # La fenêtre
//!
//! C'est le pilote qui range les blobs dans la fenêtre ([`Server`]) : l'un
//! après l'autre, jamais de recouvrement, au plus [`Limits::blobs`] blobs
//! et [`Limits::bytes`] octets en vie. **Une plage confiée ne ressert qu'une
//! fois reprise** : le client a pu garder la projection d'un blob détruit ou
//! d'une session fermée, et écrirait par elle dans le blob suivant. À la
//! destruction, au « bonjour » suivant, à l'« au revoir » et à la mort du
//! témoin, dans l'ordre :
//!
//! 1. le noyau reprend la mémoire confiée ([`Step::Revoke`]) : plus aucun
//!    processeur ne la voit, et un accès par une ancienne projection est une
//!    faute de page de son auteur ;
//! 2. la carte retire le blob de la fenêtre, le reprend au contexte et le
//!    libère, et le confirme : la reprise n'arrête que les processeurs ;
//! 3. la plage ressert.
//!
//! Un client projette sa poignée avec `ACCESS_REVOCABLE`, et retire ses
//! projections **avant** de détruire un blob ou de fermer sa session : après,
//! y toucher le tue, et sa poignée n'existe plus.
//!
//! La reprise peut être longue : c'est le client qui choisit combien de
//! projections il a faites. Le pilote ne l'attend pas, et passé le délai d'une
//! commande, la session est condamnée, même si la reprise a fini quand le
//! pilote s'en aperçoit. Refusée par le noyau, elle laisse la plage
//! **condamnée** jusqu'à la relance du pilote ([`Server::condemned`]), et la
//! demande qui l'a causée (destruction, « au revoir », « bonjour ») reçoit
//! [`STATUS_DEVICE`] : le client a peut-être encore ses projections ; ce qui manque alors à la fenêtre se dit
//! [`STATUS_WINDOW`]. Plus de [`MAX_BLOBS`] plages condamnées ferment
//! l'accélération. À la mort du pilote, le noyau reprend tout avant d'annoncer
//! sa fin.
//!
//! Les numéros de ressource partent de [`RESOURCE_FIRST`] (au-dessus de ceux
//! du 2D) et ne sont jamais repris.
//!
//! # Montrer un blob
//!
//! Le moteur de rendu n'a pas l'écran : il **offre** un blob (une image
//! `0xFFRRGGBB` qui commence au premier octet), et c'est le détenteur de
//! l'écran qui demande au pilote de le montrer (`gpu::OP_SHOW_BLOB`), par
//! le numéro que le moteur lui a dit. Une offre ne change rien à l'écran.
//! Elle ne se change pas, et finit avec son blob ou sa session
//! ([`Server::offered`]) ; l'écran passe alors à l'image neutre du pilote,
//! jusqu'à la prochaine présentation de son détenteur. Le blob n'est jamais
//! balayé lui-même : à chaque présentation, la carte en copie l'image dans
//! celle du pilote, et ce que le moteur y écrit ensuite ne se voit pas avant
//! la présentation suivante.
//!
//! **Remise et restitution.** [`OP_BLOB_OFFER`] remet l'image : le client
//! ne l'écrit plus, et elle se montre autant de fois que le détenteur de
//! l'écran le demande. [`OP_BLOB_TAKE`] la reprend : [`STATUS_OK`] dit
//! qu'aucune copie n'en est en cours, car le pilote ne sert une demande
//! qu'une fois finie, barrière reçue, la copie d'avant. Reprise, elle ne se
//! montre plus ([`Server::showable`]) avant d'être offerte de nouveau, à
//! l'identique ; l'écran garde la copie déjà faite. Le détenteur de l'écran
//! qui la demande reçoit `gpu::STATUS_BLOB_TAKEN`, et non
//! `gpu::STATUS_NO_BLOB`, qui dit l'offre finie. Un client qui suit ce
//! protocole n'est donc jamais copié pendant qu'il écrit.
//!
//! **Limite** : le pilote refuse de montrer, il ne peut pas empêcher
//! d'écrire. Un client qui écrit une image remise, par sa projection ou par
//! Vulkan, pendant la copie, mêle à l'écran deux de ses propres images. Il
//! n'y gagne aucun pixel d'un autre ; il y faudrait une mémoire que l'hôte
//! ou le noyau sache lui retirer.

use crate::{Call, Words};

/// Étiquette du protocole (« QA », version 2).
pub const LABEL: u32 = 0x5141_0002;
/// Ouvrir une session. Le témoin de vie est une mémoire que le client paie et
/// que personne ne peut reprendre, avec les droits lire et projeter ; le
/// pilote refuse toute autre ([`STATUS_BAD_REQUEST`]).
pub const OP_HELLO: u64 = 1;
/// Créer un blob et le recevoir.
pub const OP_BLOB_CREATE: u64 = 2;
/// Détruire un blob.
pub const OP_BLOB_DESTROY: u64 = 3;
/// Soumettre des octets au contexte.
pub const OP_SUBMIT: u64 = 4;
/// Chercher l'issue de la demande en cours.
pub const OP_RESULT: u64 = 5;
/// Offrir un blob au détenteur de l'écran.
pub const OP_BLOB_OFFER: u64 = 6;
/// Reprendre une image remise, pour la réécrire.
pub const OP_BLOB_TAKE: u64 = 7;
/// Fermer la session, sans en ouvrir une autre.
pub const OP_BYE: u64 = 8;

/// Fait.
pub const STATUS_OK: u64 = 0;
/// Demande qui n'est pas du protocole, ou hors de propos.
pub const STATUS_BAD_REQUEST: u64 = 1;
/// Rien de tel : pas d'accélération, ressource inconnue.
pub const STATUS_NONE: u64 = 2;
/// L'appelant n'est pas le client de l'accélération.
pub const STATUS_DENIED: u64 = 3;
/// Budget épuisé, plus de place, issue précédente pas encore cherchée, ou
/// carte pas encore prête.
pub const STATUS_BUSY: u64 = 4;
/// La carte a refusé, ou la session est condamnée.
pub const STATUS_DEVICE: u64 = 5;
/// Demande acceptée, ou issue pas encore connue : revenir par
/// [`OP_RESULT`].
pub const STATUS_PENDING: u64 = 6;

/// Aucun trou de la fenêtre n'est assez grand : elle est morcelée, ou des
/// plages y sont condamnées jusqu'à la relance du pilote.
pub const STATUS_WINDOW: u64 = 7;

/// Drapeau d'un blob : le client le projette. Exigé.
pub const FLAG_MAPPABLE: u64 = 1;
/// Drapeau d'un blob : le client peut confier sa poignée à un autre, avec les
/// droits qu'elle porte ou moins. La destruction du blob reprend toute
/// projection qui en vient, qui que ce soit qui l'ait faite.
pub const FLAG_SHAREABLE: u64 = 2;
/// Octets d'une soumission, au plus : ceux qu'un message de Basalte
/// porte (`MESSAGE_MAX_BYTES`), des mots entiers.
pub const MAX_SUBMIT_BYTES: u16 = 256;
/// Octets d'un capset, au plus : il est joint à l'issue de « bonjour ».
pub const MAX_CAPSET_BYTES: u32 = 256;
/// Blobs d'une session, au plus, quelles que soient les [`Limits`].
pub const MAX_BLOBS: usize = 64;
/// Premier numéro de ressource d'un blob : le 2D tient les petits.
pub const RESOURCE_FIRST: u32 = 0x100;
/// Le capset de Venus chez virtio-gpu.
pub const CAPSET_VENUS: u32 = 4;
const PAGE: u64 = 4096;

/// Mots d'un refus.
#[must_use]
pub const fn status(status: u64) -> Words {
    [status, 0, 0, 0]
}

/// À qui va un appel reçu par le pilote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Au protocole de l'accélération : c'est le moteur de rendu qui le
    /// parle.
    Accel,
    /// Au protocole de l'écran : ce n'est pas le moteur de rendu.
    Display,
    /// Refusé avant toute lecture : le moteur de rendu demande l'écran, ou
    /// un autre demande l'accélération.
    Denied,
}

/// Le moteur de rendu, quand le manifeste en nomme un et un seul.
#[must_use]
pub fn sole_renderer(named: impl IntoIterator<Item = u64>) -> Option<u64> {
    let mut named = named.into_iter();
    named.next().filter(|_| named.next().is_none())
}

/// Où va l'appel de l'appelant d'étiquette `caller` qui parle le protocole
/// `label`, quand le manifeste nomme `named` comme moteurs de rendu.
/// Plusieurs : aucun n'a l'accélération, et aucun n'a l'écran non plus.
#[must_use]
pub fn route(named: impl IntoIterator<Item = u64>, caller: u64, label: u32) -> Route {
    let (mut count, mut is_named) = (0_u32, false);
    for name in named {
        count = count.saturating_add(1);
        is_named |= name == caller;
    }
    match (label == LABEL, is_named) {
        (true, true) if count == 1 => Route::Accel,
        (false, false) => Route::Display,
        _ => Route::Denied,
    }
}

/// Attente d'un lot de l'écran, en nanosecondes : au-delà, sans commande
/// accélérée devant lui, la carte est tenue pour morte.
pub const BATCH_NS: u64 = 1_000_000_000;
/// La même quand une commande accélérée est dans la file : c'est peut-être
/// elle que l'hôte n'a pas finie.
pub const HELD_NS: u64 = 10_000_000_000;
/// Repos de l'accélération après une relance du pilote : deux fois la
/// fenêtre où son superviseur compte les relances (`restart = 5/30s`).
pub const REST_NS: u64 = 60_000_000_000;

/// Ce que vaut le silence de la carte pendant un lot de l'écran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Silence {
    /// Attendre encore, jusqu'à `until` après le début du lot.
    Wait {
        /// Nanosecondes depuis le début du lot.
        until: u64,
    },
    /// L'hôte retient peut-être la file : la session accélérée est
    /// condamnée ([`Server::expired`]), l'écran attend encore.
    Held {
        /// Nanosecondes depuis le début du lot.
        until: u64,
    },
    /// La carte est morte.
    Dead,
}

/// Juge un lot sans réponse depuis `waited` nanosecondes ; `accel` : une
/// commande accélérée était dans la file au début du lot.
#[must_use]
pub const fn silence(waited: u64, accel: bool) -> Silence {
    if waited <= BATCH_NS {
        Silence::Wait { until: BATCH_NS }
    } else if accel && waited <= HELD_NS {
        Silence::Held { until: HELD_NS }
    } else {
        Silence::Dead
    }
}

/// Calme demandé avant un pas de la première image d'un moteur : aucun appel
/// depuis ce temps. L'écran passe d'abord ; un appel n'attend jamais plus que
/// le pas déjà parti.
pub const QUIET_NS: u64 = 5_000_000;

/// Quand faire d'avance ce que demande la première image d'un moteur : au
/// calme, et jamais derrière une commande accélérée, qui retiendrait la file
/// de l'hôte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ahead(Option<u64>);

impl Ahead {
    /// Rien à préparer.
    pub const IDLE: Self = Self(None);

    /// Une séance s'ouvre : il y a à préparer.
    pub const fn begin(&mut self, now: u64) {
        self.0 = Some(now.saturating_add(QUIET_NS));
    }

    /// Un appel arrive : le calme recommence.
    pub const fn called(&mut self, now: u64) {
        if self.0.is_some() {
            self.begin(now);
        }
    }

    /// Un pas est à faire ; `flying` : une commande accélérée est partie.
    #[must_use]
    pub fn due(self, now: u64, flying: bool) -> bool {
        !flying && self.0.is_some_and(|at| now >= at)
    }

    /// Le pas est fait ; `more` : un autre le suit, sitôt vu que personne n'a
    /// appelé pendant celui-ci.
    pub fn done(&mut self, now: u64, more: bool) {
        self.0 = more.then_some(now);
    }

    /// Quand se réveiller pour le pas suivant. Derrière une commande partie,
    /// jamais : la réponse réveille, et une carte muette n'en a pas.
    #[must_use]
    pub fn wake(self, flying: bool) -> u64 {
        self.0.filter(|_| !flying).unwrap_or(u64::MAX)
    }
}

/// Quand un pilote parti à `now` ouvre l'accélération : aussitôt la
/// première fois, après [`REST_NS`] s'il a été relancé.
#[must_use]
pub const fn opening(restarts: u64, now: u64) -> u64 {
    if restarts == 0 {
        now
    } else {
        now.saturating_add(REST_NS)
    }
}

/// Ce que le pilote laisse à la session de son moteur de rendu.
///
/// Un écran de 3840 × 2160 y tient avec une surface partagée plein écran :
/// deux sorties (63,3 Mio), un tampon d'échange (31,6), les deux tampons de la
/// surface (63,3), soit un peu plus de 158 Mio. Reste une trentaine de Mio
/// pour des surfaces plus petites. Dans une fenêtre de 256 Mio, un quart
/// demeure libre, ce qui aide à trouver un trou mais n'en garantit pas : un
/// blob veut une plage d'un seul tenant, que le morcellement ou une plage
/// condamnée peuvent refuser. Le client reçoit alors [`STATUS_WINDOW`].
pub const SESSION: Limits = Limits {
    blobs: MAX_BLOBS,
    bytes: 192 << 20,
};

/// Ce qu'une session peut tenir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Blobs en vie, au plus (ramené à [`MAX_BLOBS`]).
    pub blobs: usize,
    /// Octets de blobs en vie, au plus (ramené à la fenêtre).
    pub bytes: u64,
}

/// Une commande que le pilote envoie à la carte pour le serveur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Demander quel capset est à ce rang.
    CapsetInfo {
        /// Rang du capset.
        index: u32,
    },
    /// Lire le capset de Venus.
    Capset {
        /// Sa version.
        version: u32,
        /// Sa taille.
        bytes: u32,
    },
    /// Créer le contexte de rendu.
    ContextCreate,
    /// Détruire le contexte de rendu.
    ContextDestroy,
    /// Créer un blob chez l'hôte.
    Create {
        /// Numéro de ressource, neuf.
        resource: u32,
        /// Identifiant du blob chez le contexte, tel que le client le dit.
        blob: u64,
        /// Taille en octets, des pages entières.
        bytes: u64,
    },
    /// Donner la ressource au contexte.
    Attach {
        /// La ressource.
        resource: u32,
    },
    /// Projeter le blob dans la fenêtre.
    Map {
        /// La ressource.
        resource: u32,
        /// Décalage dans la fenêtre, en octets, multiple d'une page.
        offset: u64,
    },
    /// Reprendre au client la mémoire confiée : `memory_revoke`, pas une
    /// commande de la carte. Réponse : [`Answer::Recalled`]. Peut
    /// partir alors qu'une commande est en vol, si la carte se tait.
    Revoke {
        /// La case dite par [`Action::Grant`].
        slot: usize,
        /// La ressource.
        resource: u32,
    },
    /// Retirer le blob de la fenêtre.
    Unmap {
        /// La ressource.
        resource: u32,
    },
    /// Reprendre la ressource au contexte.
    Detach {
        /// La ressource.
        resource: u32,
    },
    /// Libérer la ressource.
    Unref {
        /// La ressource.
        resource: u32,
    },
    /// Soumettre au contexte les octets que le pilote a gardés.
    Submit {
        /// Leur nombre : des mots entiers.
        bytes: u16,
    },
}

/// Ce que la carte, ou le noyau pour [`Step::Revoke`], a répondu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Fait, sans donnée.
    Done,
    /// Refusé par la carte.
    Refused,
    /// L'issue de [`Step::Revoke`], du noyau et non de la carte : elles
    /// peuvent se croiser quand la carte se tait.
    Recalled {
        /// Reprise ; faux : le noyau a refusé.
        done: bool,
    },
    /// Un capset existe à ce rang.
    Info {
        /// Son identifiant.
        id: u32,
        /// Sa version la plus haute.
        version: u32,
        /// Sa taille.
        bytes: u32,
    },
    /// Un capset a été lu.
    Capset {
        /// Octets écrits.
        bytes: u32,
    },
    /// Un blob est projeté.
    Mapped {
        /// Ce que la carte dit de la projection (mode de cache).
        info: u32,
    },
}

/// Ce que le pilote doit faire d'une demande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Répondre ces mots, sans rien faire. Une poignée jointe à l'appel
    /// est fermée.
    Reply(Words),
    /// « Bonjour » accepté : garder la poignée jointe comme témoin de vie
    /// (à la place de l'ancienne), répondre [`STATUS_PENDING`].
    Hello,
    /// Demande acceptée : répondre [`STATUS_PENDING`].
    Started,
    /// Soumission acceptée : garder les `bytes` octets joints pour
    /// [`Step::Submit`], répondre [`STATUS_PENDING`].
    Submit {
        /// Octets joints : des mots entiers.
        bytes: u16,
    },
    /// Issue de « bonjour » : répondre ces mots, le capset en octets
    /// joints.
    Greet(Words),
    /// Issue d'une création : dériver de la fenêtre la poignée de
    /// `bytes` octets à `offset`, avec le droit de la reprendre ; en joindre
    /// une copie sans ce droit à ces mots, puis dire [`Server::granted`].
    Grant {
        /// Case du blob.
        slot: usize,
        /// Décalage dans la fenêtre.
        offset: u64,
        /// Taille en octets.
        bytes: u64,
        /// La copie porte aussi le droit d'être confiée à un autre.
        shareable: bool,
        /// Les mots de la réponse.
        words: Words,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Les commandes de la création, ou de la destruction, sont en cours.
    Making,
    /// Créé et projeté chez l'hôte ; le client n'a pas encore sa poignée.
    Ready(u32),
    /// Confié au client.
    Live,
}

/// Une image offerte au détenteur de l'écran, au début d'un blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer {
    /// La ressource du blob.
    pub resource: u32,
    /// Largeur, en pixels.
    pub width: u32,
    /// Hauteur, en pixels.
    pub height: u32,
    /// Octets d'une ligne à la suivante.
    pub stride: u32,
}

impl Offer {
    /// L'image que disent ces mots, si elle tient dans `bytes` octets.
    fn read(blob: &Blob, size: u64, stride: u64) -> Option<Self> {
        let (width, height) = crate::gpu::unpack(size);
        let stride = u32::try_from(stride).ok()?;
        let side = 1..=crate::gpu::MAX_DIM;
        let sound = side.contains(&width)
            && side.contains(&height)
            && stride.is_multiple_of(4)
            && width.checked_mul(4)? <= stride
            && u64::from(stride).checked_mul(u64::from(height))? <= blob.bytes;
        sound.then_some(Self {
            resource: blob.resource,
            width,
            height,
            stride,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Blob {
    resource: u32,
    blob: u64,
    offset: u64,
    bytes: u64,
    state: State,
    /// Son client peut en confier la poignée.
    shareable: bool,
    /// Sa poignée est partie chez le client, et n'est pas reprise.
    given: bool,
    /// Le noyau a refusé de la reprendre : elle n'est pas redemandée.
    denied: bool,
    /// L'image qu'il porte, offerte au détenteur de l'écran.
    offer: Option<Offer>,
    /// L'image est remise : le client ne l'a pas reprise.
    handed: bool,
}

impl Blob {
    /// Un autre que le pilote en tient la mémoire, et le noyau ne l'a pas
    /// encore refusée : à reprendre.
    const fn owed(&self) -> bool {
        self.given && !self.denied
    }

    /// Chez le client, sous ce numéro ?
    fn is(&self, resource: u64) -> bool {
        self.state == State::Live && u64::from(self.resource) == resource
    }
}

/// Ce que le pilote est en train de faire avec la carte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    Idle,
    /// Chercher le capset de Venus, à ce rang.
    Probe(u32),
    /// Lire le capset de Venus.
    ProbeRead {
        version: u32,
        bytes: u32,
    },
    /// Créer le contexte.
    Greeting,
    /// Détruire le contexte.
    Parting,
    /// Créer le blob de cette case : étape 0 (créer), 1 (donner), 2
    /// (projeter) ; après un refus, 10 (reprendre) puis 11 (libérer).
    Create(usize, u8),
    /// Rendre le blob de cette case : étape 0 (reprendre au client), 1
    /// (retirer de la fenêtre), 2 (reprendre au contexte), 3 (libérer).
    Destroy(usize, u8),
    /// Soumettre.
    Submit(u16),
}

/// La demande dont le client attend l'issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Request {
    Hello,
    Create,
    Destroy,
    Submit,
    Bye,
}

/// L'issue d'une demande, pas encore cherchée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Words(Words),
    Greet,
    Grant(usize),
}

/// Côté pilote : la session du client, ses blobs dans la fenêtre, et la
/// suite des commandes à envoyer à la carte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    client: Option<u64>,
    window: u64,
    capsets: u32,
    capset: Option<(u32, u32)>,
    limits: Limits,
    /// Une session est ouverte : le contexte existe, le client le sait.
    open: bool,
    /// Le contexte existe chez l'hôte.
    context: bool,
    work: Work,
    /// Une commande est partie, sa réponse n'est pas venue.
    flying: bool,
    /// La commande partie a passé son délai.
    stuck: bool,
    /// On ne sait plus ce que tient la carte : plus rien pour elle jusqu'à la
    /// relance.
    broken: bool,
    /// Tout rendre à la carte ; vrai : puis créer le contexte (bonjour).
    closing: Option<bool>,
    /// Un blob est resté au client ou à la carte depuis que la session se
    /// ferme.
    kept: bool,
    /// La case dont le noyau reprend la mémoire à part : la carte se tait, ou
    /// n'est plus servie, et une reprise ne dépend pas d'elle.
    aside: Option<usize>,
    request: Option<Request>,
    outcome: Option<Outcome>,
    blobs: [Option<Blob>; MAX_BLOBS],
    /// Plages que le noyau n'a pas reprises (décalage, octets) : à personne
    /// jusqu'à la relance.
    lost: [Option<(u64, u64)>; MAX_BLOBS],
    next: u32,
    refusals: u32,
}

impl Server {
    /// Le serveur d'une carte dont la fenêtre fait `window` octets et qui
    /// annonce `capsets` capsets, pour le moteur de rendu d'étiquette
    /// `client` (`None` : le manifeste n'en nomme pas). Sans fenêtre, sans
    /// capset de Venus, ou avec un capset de plus de [`MAX_CAPSET_BYTES`]
    /// (aucun message ne le porterait) : pas d'accélération. Le capset est
    /// cherché par les premières [`Step`].
    #[must_use]
    pub const fn new(client: Option<u64>, window: u64, capsets: u32, limits: Limits) -> Self {
        Self {
            client,
            window,
            capsets,
            capset: None,
            limits,
            open: false,
            context: false,
            work: if window != 0 && capsets != 0 {
                Work::Probe(0)
            } else {
                Work::Idle
            },
            flying: false,
            stuck: false,
            broken: false,
            closing: None,
            kept: false,
            aside: None,
            request: None,
            outcome: None,
            blobs: [None; MAX_BLOBS],
            lost: [None; MAX_BLOBS],
            next: RESOURCE_FIRST,
            refusals: 0,
        }
    }

    /// Le capset de Venus trouvé : version et octets.
    #[must_use]
    pub const fn capset(&self) -> Option<(u32, u32)> {
        self.capset
    }

    /// Le capset est-il encore cherché ?
    #[must_use]
    pub const fn probing(&self) -> bool {
        matches!(self.work, Work::Probe(_) | Work::ProbeRead { .. })
    }

    /// Une commande est-elle partie sans réponse ?
    #[must_use]
    pub const fn flying(&self) -> bool {
        self.flying
    }

    /// La session est-elle condamnée par une commande sans réponse ?
    #[must_use]
    pub const fn stuck(&self) -> bool {
        self.stuck
    }

    /// L'accélération est-elle condamnée jusqu'à la relance du pilote ?
    #[must_use]
    pub const fn broken(&self) -> bool {
        self.broken
    }

    /// Une session est-elle ouverte, ou en train de se fermer ?
    #[must_use]
    pub fn held(&self) -> bool {
        self.open
            || self.context
            || self.closing.is_some()
            || self.blobs.iter().any(Option::is_some)
    }

    /// Le noyau est-il en train de reprendre une mémoire confiée ?
    #[must_use]
    pub const fn recalling(&self) -> bool {
        self.flying && matches!(self.work, Work::Destroy(_, 0))
    }

    /// Une reprise est-elle partie à part de la carte, muette ou plus servie ?
    #[must_use]
    pub const fn recalling_aside(&self) -> bool {
        self.aside.is_some()
    }

    /// Octets de la fenêtre condamnés jusqu'à la relance du pilote.
    #[must_use]
    pub fn condemned(&self) -> u64 {
        self.lost.iter().flatten().map(|(_, bytes)| bytes).sum()
    }

    /// Refus de la carte depuis le départ.
    #[must_use]
    pub const fn refusals(&self) -> u32 {
        self.refusals
    }

    /// Les blobs confiés au client : ressource, décalage, octets.
    pub fn live(&self) -> impl Iterator<Item = (u32, u64, u64)> + '_ {
        self.blobs
            .iter()
            .flatten()
            .filter(|blob| blob.state == State::Live)
            .map(|blob| (blob.resource, blob.offset, blob.bytes))
    }

    /// L'image offerte de cette ressource : son blob est chez le client,
    /// dans une session ouverte.
    #[must_use]
    pub fn offered(&self, resource: u32) -> Option<Offer> {
        self.offering(resource).and_then(|blob| blob.offer)
    }

    /// Le blob offert de cette ressource.
    fn offering(&self, resource: u32) -> Option<&Blob> {
        self.blobs
            .iter()
            .flatten()
            .filter(|blob| self.open && blob.offer.is_some())
            .find(|blob| blob.is(u64::from(resource)))
    }

    /// L'image offerte de cette ressource, si elle se montre.
    ///
    /// # Errors
    ///
    /// Ce qu'on répond au détenteur de l'écran : `gpu::STATUS_BLOB_TAKEN`, le
    /// client l'a reprise ; `gpu::STATUS_NO_BLOB`, aucune offre.
    pub fn showable(&self, resource: u32) -> Result<Offer, u64> {
        match self.offering(resource) {
            Some(blob) if !blob.handed => Err(crate::gpu::STATUS_BLOB_TAKEN),
            found => found
                .and_then(|blob| blob.offer)
                .ok_or(crate::gpu::STATUS_NO_BLOB),
        }
    }

    /// Rien n'est tenu à la carte et personne n'attend d'issue : le témoin de
    /// vie ne sert plus.
    #[must_use]
    pub fn at_rest(&self) -> bool {
        !self.held() && self.request.is_none() && self.work == Work::Idle
    }

    /// Le client reprend l'image d'un de ses blobs, pour la réécrire. Rien à
    /// attendre : la copie d'une image se fait en entier entre deux demandes.
    fn take(&mut self, resource: u64) -> u64 {
        let mut blobs = self.blobs.iter_mut().flatten();
        match blobs.find(|blob| blob.is(resource)) {
            Some(blob) if blob.offer.is_some() => {
                blob.handed = false;
                STATUS_OK
            }
            Some(_) => STATUS_BAD_REQUEST,
            None => STATUS_NONE,
        }
    }

    /// Le client offre, ou remet, une image d'un de ses blobs.
    fn offer(&mut self, resource: u64, size: u64, stride: u64) -> u64 {
        let found = self
            .blobs
            .iter_mut()
            .flatten()
            .find(|blob| blob.is(resource));
        let Some(blob) = found else {
            return STATUS_NONE;
        };
        match Offer::read(blob, size, stride) {
            // L'hôte ne sait pas changer l'image que porte un blob.
            Some(offer) if blob.offer.is_none_or(|before| before == offer) => {
                blob.offer = Some(offer);
                blob.handed = true;
                STATUS_OK
            }
            _ => STATUS_BAD_REQUEST,
        }
    }

    /// Le premier trou de la fenêtre où tiennent `bytes` octets : au début, ou
    /// juste après une plage prise.
    fn hole(&self, bytes: u64) -> Option<u64> {
        let taken = || {
            let held = self.blobs.iter().flatten();
            held.map(|blob| (blob.offset, blob.bytes))
                .chain(self.lost.iter().flatten().copied())
        };
        let fits = |start: &u64| {
            let end = start.saturating_add(bytes);
            end <= self.window
                && taken().all(|(at, size)| end <= at || at.saturating_add(size) <= *start)
        };
        let after = taken().map(|(at, size)| at.saturating_add(size));
        core::iter::once(0).chain(after).filter(fits).min()
    }

    fn create(&mut self, bytes: u64, blob: u64, shareable: bool) -> Action {
        let refuse = |refusal| Action::Reply(status(refusal));
        let held = self.blobs.iter().flatten();
        let used: u64 = held.clone().map(|blob| blob.bytes).sum();
        let budget = self.limits.bytes.min(self.window);
        let within = used.checked_add(bytes).is_some_and(|total| total <= budget)
            && held.count() < self.limits.blobs.min(MAX_BLOBS);
        let free = self.blobs.iter().position(Option::is_none);
        let (true, Some(slot), Some(next)) = (within, free, self.next.checked_add(1)) else {
            return refuse(STATUS_BUSY);
        };
        let Some(offset) = self.hole(bytes) else {
            return refuse(STATUS_WINDOW);
        };
        let resource = self.next;
        self.next = next;
        if let Some(entry) = self.blobs.get_mut(slot) {
            *entry = Some(Blob {
                resource,
                blob,
                offset,
                bytes,
                state: State::Making,
                shareable,
                given: false,
                denied: false,
                offer: None,
                handed: false,
            });
        }
        self.work = Work::Create(slot, 0);
        self.request = Some(Request::Create);
        Action::Started
    }

    /// L'issue attendue, si elle est connue.
    fn result(&mut self) -> Action {
        match self.outcome.take() {
            Some(Outcome::Words(words)) => {
                self.request = None;
                Action::Reply(words)
            }
            Some(Outcome::Greet) => {
                self.request = None;
                let capset = self.capset.map_or(0, |(_, bytes)| u64::from(bytes));
                Action::Greet([STATUS_OK, capset, self.window, 0])
            }
            Some(Outcome::Grant(slot)) => {
                self.request = None;
                match self.blobs.get(slot).copied().flatten() {
                    Some(Blob {
                        resource,
                        offset,
                        bytes,
                        shareable,
                        state: State::Ready(info),
                        ..
                    }) => Action::Grant {
                        slot,
                        offset,
                        bytes,
                        shareable,
                        words: [STATUS_OK, u64::from(resource), bytes, u64::from(info)],
                    },
                    _ => Action::Reply(status(STATUS_DEVICE)),
                }
            }
            None if self.request.is_some() => Action::Reply(status(STATUS_PENDING)),
            None => Action::Reply(status(STATUS_BAD_REQUEST)),
        }
    }

    /// Ce que le pilote doit faire de `call`.
    pub fn decide(&mut self, call: &Call) -> Action {
        let refuse = |refusal| Action::Reply(status(refusal));
        if call.label != LABEL {
            return refuse(STATUS_BAD_REQUEST);
        }
        if self.client != Some(call.caller) {
            return refuse(STATUS_DENIED);
        }
        // La forme d'abord : une demande qui n'est pas du protocole.
        let sound = match (call.words, call.bytes, call.handles) {
            ([OP_HELLO, 0, 0, 0], 0, 1)
            | (
                [OP_BLOB_DESTROY | OP_BLOB_TAKE, _, 0, 0]
                | [OP_BLOB_OFFER, ..]
                | [OP_RESULT | OP_BYE, 0, 0, 0],
                0,
                0,
            ) => true,
            ([OP_BLOB_CREATE, bytes, _, flags], 0, 0) => {
                (flags == FLAG_MAPPABLE || flags == FLAG_MAPPABLE | FLAG_SHAREABLE)
                    && bytes != 0
                    && bytes.is_multiple_of(PAGE)
                    && (self.window == 0 || bytes <= self.window)
            }
            ([OP_SUBMIT, 0, 0, 0], bytes, 0) => {
                bytes != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)
            }
            _ => false,
        };
        if !sound {
            return refuse(STATUS_BAD_REQUEST);
        }
        // Le capset est encore cherché, même par une carte qui tarde :
        // « plus tard », pas « jamais ».
        if self.probing() {
            return refuse(STATUS_BUSY);
        }
        // Sans fenêtre, le capset n'est jamais cherché : il n'y en a pas.
        if self.capset.is_none() {
            return refuse(STATUS_NONE);
        }
        if self.broken || self.stuck {
            return refuse(STATUS_DEVICE);
        }
        if call.words[0] == OP_RESULT {
            return self.result();
        }
        if self.request.is_some() || self.work != Work::Idle {
            return refuse(STATUS_BUSY);
        }
        if call.words[0] == OP_HELLO {
            self.request = Some(Request::Hello);
            self.open = false;
            if self.held() {
                self.closing = Some(true);
            } else {
                self.work = Work::Greeting;
            }
            return Action::Hello;
        }
        if call.words[0] == OP_BYE {
            self.request = Some(Request::Bye);
            self.open = false;
            self.closing = Some(false);
            return Action::Started;
        }
        if !self.open {
            return refuse(STATUS_BAD_REQUEST);
        }
        match call.words {
            [OP_BLOB_CREATE, bytes, blob, flags] => {
                self.create(bytes, blob, flags & FLAG_SHAREABLE != 0)
            }
            [OP_BLOB_OFFER, resource, size, stride] => refuse(self.offer(resource, size, stride)),
            [OP_BLOB_TAKE, resource, ..] => refuse(self.take(resource)),
            [OP_BLOB_DESTROY, resource, ..] => {
                let found = self
                    .blobs
                    .iter()
                    .position(|blob| blob.is_some_and(|blob| blob.is(resource)));
                match found {
                    Some(slot) => {
                        self.leave(slot);
                        self.request = Some(Request::Destroy);
                        Action::Started
                    }
                    None => refuse(STATUS_NONE),
                }
            }
            _ => {
                self.work = Work::Submit(call.bytes);
                self.request = Some(Request::Submit);
                Action::Submit { bytes: call.bytes }
            }
        }
    }

    /// Après [`Action::Grant`] : `given`, la poignée est partie chez le
    /// client. Sinon (dérivation refusée par le noyau, réponse refusée) le
    /// blob est rendu à la carte.
    pub fn granted(&mut self, slot: usize, given: bool) {
        let Some(Some(blob)) = self.blobs.get_mut(slot) else {
            return;
        };
        if !matches!(blob.state, State::Ready(_)) {
            return;
        }
        if given {
            blob.state = State::Live;
            blob.given = true;
        } else if self.work == Work::Idle && self.closing.is_none() {
            self.leave(slot);
        }
    }

    /// Le témoin de vie du client est mort : tout ce que la session tient
    /// sera repris, puis rendu à la carte.
    pub fn client_gone(&mut self) {
        // Oublier la demande suffit, comme dans [`Server::expired`].
        self.request = None;
        self.outcome = None;
        self.open = false;
        // Un travail en cours finit d'abord : ce qu'il aura créé est rendu.
        if self.held() || self.work != Work::Idle {
            self.closing = Some(false);
        }
    }

    /// La commande partie a passé son délai : la session est condamnée
    /// tant que sa réponse n'est pas venue.
    pub fn expired(&mut self) {
        if self.flying && !self.stuck {
            self.stuck = true;
            self.open = false;
            // Oublier la demande suffit : la suite (`finish`, le contexte
            // enfin créé) ne donne d'issue qu'à une demande attendue.
            self.request = None;
            self.outcome = None;
        }
    }

    /// Commence à rendre le blob de cette case : il n'est plus au client.
    fn leave(&mut self, slot: usize) {
        let mut given = false;
        if let Some(Some(blob)) = self.blobs.get_mut(slot) {
            blob.state = State::Making;
            given = blob.owed();
            // Refusée à part, elle l'est aussi pour la fermeture.
            self.kept |= blob.denied;
        }
        // Que le client n'a jamais eu : rien à reprendre.
        self.work = Work::Destroy(slot, u8::from(!given));
    }

    fn resource(&self, slot: usize) -> Option<Blob> {
        self.blobs.get(slot).copied().flatten()
    }

    /// Quand rien n'est en cours : la suite de la fermeture, s'il y en a
    /// une.
    fn resume(&mut self) {
        let Some(hello) = self.closing else {
            return;
        };
        if self.work != Work::Idle {
            return;
        }
        if let Some(slot) = self.blobs.iter().position(Option::is_some) {
            self.leave(slot);
        } else if self.context {
            self.work = Work::Parting;
        } else {
            self.closing = None;
            let kept = core::mem::take(&mut self.kept);
            let ended = if hello { Request::Hello } else { Request::Bye };
            if kept {
                self.finish(ended, Outcome::Words(status(STATUS_DEVICE)));
            } else if hello {
                self.work = Work::Greeting;
            } else {
                self.finish(ended, Outcome::Words(status(STATUS_OK)));
            }
        }
    }

    /// La prochaine commande à envoyer à la carte, si aucune n'est partie ;
    /// le pilote dira sa réponse par [`Server::answered`], ou son délai
    /// passé par [`Server::expired`].
    ///
    /// Une carte muette, ou plus servie, ne reçoit rien ; mais les mémoires
    /// confiées sont reprises quand même, une à la fois : c'est l'affaire du
    /// noyau. Tant que l'une d'elles est en cours, la carte ne reçoit rien non
    /// plus : elle ne retire pas un blob que quelqu'un voit.
    pub fn step(&mut self) -> Option<Step> {
        if self.aside.is_some() || self.recalling() {
            return None;
        }
        if self.stuck || self.broken {
            return self.recall();
        }
        if self.flying {
            return None;
        }
        self.resume();
        let step = match self.work {
            Work::Idle => return None,
            Work::Probe(index) => Step::CapsetInfo { index },
            Work::ProbeRead { version, bytes } => Step::Capset { version, bytes },
            Work::Greeting => Step::ContextCreate,
            Work::Parting => Step::ContextDestroy,
            Work::Submit(bytes) => Step::Submit { bytes },
            Work::Create(slot, stage) => {
                let blob = self.resource(slot)?;
                let resource = blob.resource;
                match stage {
                    0 => Step::Create {
                        resource,
                        blob: blob.blob,
                        bytes: blob.bytes,
                    },
                    1 => Step::Attach { resource },
                    2 => Step::Map {
                        resource,
                        offset: blob.offset,
                    },
                    10 => Step::Detach { resource },
                    _ => Step::Unref { resource },
                }
            }
            Work::Destroy(slot, stage) => {
                let resource = self.resource(slot)?.resource;
                match stage {
                    0 => Step::Revoke { slot, resource },
                    1 => Step::Unmap { resource },
                    2 => Step::Detach { resource },
                    _ => Step::Unref { resource },
                }
            }
        };
        self.flying = true;
        Some(step)
    }

    /// La reprise suivante, à part de la carte.
    fn recall(&mut self) -> Option<Step> {
        let owed = |blob: &Option<Blob>| blob.as_ref().is_some_and(Blob::owed);
        let slot = self.blobs.iter().position(owed)?;
        let resource = self.resource(slot)?.resource;
        self.aside = Some(slot);
        Some(Step::Revoke { slot, resource })
    }

    /// Le noyau a repris la mémoire de cette case, ou l'a refusé.
    fn recalled(&mut self, slot: usize, done: bool) {
        if let Some(Some(blob)) = self.blobs.get_mut(slot) {
            blob.given = !done;
            blob.denied = !done;
        }
    }

    /// Le travail en cours est fini : l'issue pour le client, s'il en
    /// attend une de cette sorte.
    fn finish(&mut self, request: Request, outcome: Outcome) {
        self.work = Work::Idle;
        // Une demande oubliée (client mort, délai passé) n'a pas d'issue.
        if self.request == Some(request) {
            self.outcome = Some(outcome);
        }
    }

    /// On ne sait plus ce que tient la carte : elle ne reçoit plus rien. Ce qui
    /// est confié est repris quand même ([`Server::step`]).
    fn condemn(&mut self) {
        self.broken = true;
        self.open = false;
        self.work = Work::Idle;
        self.closing = None;
        self.request = None;
        self.outcome = None;
    }

    /// La carte ne tient plus ce blob : sa plage ressert, si le noyau l'a
    /// reprise ou si le client ne l'a jamais eue ; sinon elle est condamnée.
    fn free(&mut self, slot: usize) {
        let freed = self.blobs.get_mut(slot).and_then(Option::take);
        if let Some(blob) = freed.filter(|blob| blob.given) {
            self.lose(&blob);
        }
    }

    /// La carte refuse de rendre ce blob : elle le tient peut-être encore. Sa
    /// plage est condamnée, elle seule ; la suite continue.
    fn forsake(&mut self, slot: usize) {
        self.kept |= self.closing.is_some();
        if let Some(blob) = self.blobs.get_mut(slot).and_then(Option::take) {
            self.lose(&blob);
        }
    }

    /// Cette plage n'est plus à personne jusqu'à la relance ; sans place pour
    /// la retenir, tout ferme.
    fn lose(&mut self, blob: &Blob) {
        match self.lost.iter_mut().find(|range| range.is_none()) {
            Some(range) => *range = Some((blob.offset, blob.bytes)),
            None => self.condemn(),
        }
    }

    /// La réponse de la carte à la commande partie, ou l'issue du noyau à une
    /// reprise ([`Answer::Recalled`]).
    pub fn answered(&mut self, answer: Answer) {
        if let (Answer::Recalled { done }, Some(slot)) = (answer, self.aside) {
            self.aside = None;
            self.recalled(slot, done);
            return;
        }
        if !self.flying {
            return;
        }
        self.flying = false;
        if self.stuck {
            // Trop tard pour le client : ce que la session tient est rendu.
            self.stuck = false;
            if !self.probing() {
                self.closing = Some(false);
            }
        }
        if answer == Answer::Refused {
            self.refusals = self.refusals.saturating_add(1);
        }
        let failed = Outcome::Words(status(STATUS_DEVICE));
        match (self.work, answer) {
            (Work::Probe(_), Answer::Info { id, version, bytes }) if id == CAPSET_VENUS => {
                self.work = if bytes != 0 && bytes <= MAX_CAPSET_BYTES {
                    Work::ProbeRead { version, bytes }
                } else {
                    Work::Idle
                };
            }
            (Work::Probe(index), Answer::Info { .. }) => {
                self.work = match index.checked_add(1) {
                    Some(next) if next < self.capsets => Work::Probe(next),
                    _ => Work::Idle,
                };
            }
            (Work::ProbeRead { version, .. }, Answer::Capset { bytes }) => {
                if bytes != 0 && bytes <= MAX_CAPSET_BYTES {
                    self.capset = Some((version, bytes));
                }
                self.work = Work::Idle;
            }
            (Work::Probe(_) | Work::ProbeRead { .. }, _) => self.work = Work::Idle,
            (Work::Greeting, Answer::Done) => {
                self.context = true;
                self.work = Work::Idle;
                if self.request == Some(Request::Hello) {
                    self.open = true;
                    self.outcome = Some(Outcome::Greet);
                }
            }
            (Work::Greeting, Answer::Refused) => self.finish(Request::Hello, failed),
            (Work::Parting, Answer::Done) => {
                self.context = false;
                self.work = Work::Idle;
            }
            (Work::Submit(_), Answer::Done) => {
                self.finish(Request::Submit, Outcome::Words(status(STATUS_OK)));
            }
            (Work::Submit(_), Answer::Refused) => self.finish(Request::Submit, failed),
            (Work::Create(slot, 0), Answer::Done) => self.work = Work::Create(slot, 1),
            (Work::Create(slot, 0), Answer::Refused) => {
                self.free(slot);
                self.finish(Request::Create, failed);
            }
            (Work::Create(slot, 1), Answer::Done) => self.work = Work::Create(slot, 2),
            (Work::Create(slot, 1), Answer::Refused) => self.work = Work::Create(slot, 11),
            (Work::Create(slot, 2), Answer::Mapped { info }) => {
                if let Some(Some(blob)) = self.blobs.get_mut(slot) {
                    blob.state = State::Ready(info & 0x0F);
                }
                self.finish(Request::Create, Outcome::Grant(slot));
            }
            (Work::Create(slot, 2), Answer::Refused) => self.work = Work::Create(slot, 10),
            (Work::Create(slot, 10), Answer::Done) => self.work = Work::Create(slot, 11),
            (Work::Create(slot, 11), Answer::Done) => {
                self.free(slot);
                self.finish(Request::Create, failed);
            }
            // Refusée, la plage reste au client : `free` la condamnera. Le blob
            // quitte la fenêtre quand même.
            (Work::Destroy(slot, 0), Answer::Recalled { done }) => {
                self.recalled(slot, done);
                self.kept |= !done && self.closing.is_some();
                self.work = Work::Destroy(slot, 1);
            }
            (Work::Destroy(slot, stage @ 1..=2), Answer::Done) => {
                self.work = Work::Destroy(slot, stage.saturating_add(1));
            }
            (Work::Destroy(slot, 3), Answer::Done) => {
                let kept = self.resource(slot).is_some_and(|blob| blob.given);
                self.free(slot);
                let state = if kept { STATUS_DEVICE } else { STATUS_OK };
                self.finish(Request::Destroy, Outcome::Words(status(state)));
            }
            (Work::Create(slot, _), Answer::Refused) => {
                self.forsake(slot);
                self.finish(Request::Create, failed);
            }
            (Work::Destroy(slot, _), Answer::Refused) => {
                self.forsake(slot);
                self.finish(Request::Destroy, failed);
            }
            // Le contexte refusé, ou une réponse qui n'est pas celle de la
            // commande : l'état de la carte n'est plus connu.
            _ => self.condemn(),
        }
    }
}

/// La carte et l'écran, vus d'un tour de l'accélération ([`pump`]).
pub trait Duty {
    /// La carte est en faute.
    type Error;
    /// La réponse de la commande partie, si elle est venue ; n'attend pas.
    ///
    /// # Errors
    ///
    /// La carte est en faute.
    fn hear(&mut self) -> Result<Option<Answer>, Self::Error>;
    /// Un lot de l'écran a trop attendu derrière la commande partie, depuis
    /// la dernière fois.
    fn overran(&mut self) -> bool;
    /// La commande partie a passé son délai.
    fn late(&self) -> bool;
    /// Retire de l'écran l'image dont l'offre a fini.
    ///
    /// # Errors
    ///
    /// La carte est en faute.
    fn retire(&mut self, server: &Server) -> Result<(), Self::Error>;
    /// Envoie cette commande, sans l'attendre. Son délai part d'ici, d'une
    /// heure lue ici : le début du tour peut être loin ([`Duty::retire`]).
    ///
    /// # Errors
    ///
    /// La carte est en faute.
    fn send(&mut self, step: Step) -> Result<(), Self::Error>;
}

/// Prend la réponse de la commande partie, ou constate son délai passé ; vrai
/// si une réponse est venue.
///
/// Une reprise dont le délai est passé condamne la session même finie : sa
/// durée est au client, et c'est la seule borne qu'il ait. L'heure se juge
/// l'issue **en main**, avant de l'accepter : jugée avant de la chercher, une
/// reprise finie trop tard entre les deux passerait.
fn listen<D: Duty>(server: &mut Server, duty: &mut D) -> Result<bool, D::Error> {
    let recalling = server.recalling();
    let answer = duty.hear()?;
    if (recalling || answer.is_none()) && server.flying() && duty.late() {
        server.expired();
    }
    if let Some(answer) = answer {
        server.answered(answer);
    }
    Ok(answer.is_some())
}

/// Fait avancer la session sans jamais attendre la carte : prend la réponse
/// de la commande partie, constate son délai passé, envoie la suivante.
///
/// L'image dont l'offre finit quitte l'écran **dans le même tour**, après
/// tout ce qui peut fermer la session et avant toute commande qui rendrait
/// son blob à la carte. Ce qui est arrivé pendant ce retrait est pris avant
/// de rendre la main : plus rien ne réveillerait le pilote pour lui.
///
/// # Errors
///
/// La carte est en faute.
pub fn pump<D: Duty>(server: &mut Server, duty: &mut D) -> Result<(), D::Error> {
    loop {
        // Un lot de l'écran a trop attendu : la session est condamnée, même
        // si la réponse est venue depuis.
        if duty.overran() {
            server.expired();
        }
        listen(server, duty)?;
        duty.retire(server)?;
        if server.flying() {
            // Les lots du retrait ont pu prendre la réponse de la carte.
            if duty.overran() {
                server.expired();
            }
            if listen(server, duty)? {
                continue;
            }
        }
        // Une carte qui répond encore n'a qu'une commande à la fois ; muette,
        // elle laisse passer les reprises.
        match server.step() {
            Some(step) => duty.send(step)?,
            None => return Ok(()),
        }
    }
}
