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
//! moteur de rendu nommé, personne ne parle ce protocole.
//!
//! # Demandes
//!
//! Étiquette de protocole [`LABEL`]. Aucune demande n'attend la carte : le
//! pilote répond aussitôt [`STATUS_PENDING`], fait le travail entre ses
//! autres appels, et le client vient chercher l'issue par
//! [`OP_RESULT`]. Une carte lente ne retient donc jamais le pilote, ni
//! l'écran.
//!
//! | Demande | Mots, joints | Issue, rendue par [`OP_RESULT`] |
//! |---|---|---|
//! | bonjour | [`OP_HELLO`], 0, 0, 0, et **une poignée** : le témoin de vie | état, octets du capset, octets de la fenêtre, 0, et **le capset** en octets joints |
//! | créer un blob | [`OP_BLOB_CREATE`], octets, identifiant, drapeaux | état, ressource, octets, mode de cache, et **une poignée** |
//! | détruire un blob | [`OP_BLOB_DESTROY`], ressource, 0, 0 | état |
//! | soumettre | [`OP_SUBMIT`], 0, 0, 0, et les octets joints | état |
//! | l'issue | [`OP_RESULT`], 0, 0, 0 | [`STATUS_PENDING`] tant que la carte n'a pas fini |
//!
//! Une demande à la fois : tant que l'issue de la précédente n'est pas
//! venue chercher, les autres reçoivent [`STATUS_BUSY`].
//!
//! « Bonjour » ouvre une session : le pilote rend d'abord à la carte tout
//! ce que tenait la session d'avant, puis crée le contexte. Le **témoin de
//! vie** est une mémoire que le client paie : quand elle rend
//! `PeerClosed`, le client est mort, et le pilote ferme la session
//! ([`Server::client_gone`]). Une soumission tient dans les octets d'un
//! message ([`MAX_SUBMIT_BYTES`]) : hors de son anneau, qui est dans un
//! blob, le moteur de rendu ne soumet que quelques dizaines d'octets.
//!
//! # Une carte qui ne répond pas
//!
//! Le pilote donne à chaque commande un délai. Passé ce délai
//! ([`Server::expired`]), la **session** est condamnée, pas le pilote :
//! toute demande reçoit [`STATUS_DEVICE`], plus aucune commande ne part.
//! Si la réponse finit par venir, le pilote rend à la carte tout ce que la
//! session tenait, et un nouveau « bonjour » est permis. Une carte qui
//! refuse de rendre ce qu'elle tient laisse l'accélération condamnée
//! jusqu'à la relance du pilote : on ne sait plus ce que la fenêtre porte.
//!
//! # La fenêtre
//!
//! C'est le pilote qui range les blobs dans la fenêtre ([`Server`]) : l'un
//! après l'autre, jamais de recouvrement, au plus [`Limits::blobs`] blobs
//! et [`Limits::bytes`] octets en vie. **Une plage n'est pas reprise
//! pendant la session** : le client peut garder la projection d'un blob
//! détruit (le noyau ne sait pas la lui retirer), et elle ne doit jamais
//! donner sur un autre blob. Une session ne range donc, en tout, que la
//! taille de la fenêtre ; « bonjour » repart du début. Les numéros de
//! ressource partent de [`RESOURCE_FIRST`] (au-dessus de ceux du 2D) et ne
//! sont jamais repris.
//!
//! Le balayage d'un blob, la présentation et les barrières ne sont pas
//! encore du protocole.

use crate::{Call, Words};

/// Étiquette du protocole (« QA », version 2).
pub const LABEL: u32 = 0x5141_0002;
/// Ouvrir une session.
pub const OP_HELLO: u64 = 1;
/// Créer un blob et le recevoir.
pub const OP_BLOB_CREATE: u64 = 2;
/// Détruire un blob.
pub const OP_BLOB_DESTROY: u64 = 3;
/// Soumettre des octets au contexte.
pub const OP_SUBMIT: u64 = 4;
/// Chercher l'issue de la demande en cours.
pub const OP_RESULT: u64 = 5;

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

/// Drapeau d'un blob : le client le projette. Le seul servi.
pub const FLAG_MAPPABLE: u64 = 1;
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

/// Où va l'appel de l'appelant d'étiquette `caller` qui parle le protocole
/// `label`, quand le manifeste nomme `renderer` comme moteur de rendu
/// (`None` : aucun).
#[must_use]
pub const fn route(renderer: Option<u64>, caller: u64, label: u32) -> Route {
    let is_renderer = matches!(renderer, Some(named) if named == caller);
    match (label == LABEL, is_renderer) {
        (true, true) => Route::Accel,
        (false, false) => Route::Display,
        _ => Route::Denied,
    }
}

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

/// Ce que la carte a répondu à une [`Step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Fait, sans donnée.
    Done,
    /// Refusé.
    Refused,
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
    /// `bytes` octets à `offset`, la joindre à ces mots, puis dire
    /// [`Server::granted`].
    Grant {
        /// Case du blob.
        slot: usize,
        /// Décalage dans la fenêtre.
        offset: u64,
        /// Taille en octets.
        bytes: u64,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Blob {
    resource: u32,
    blob: u64,
    offset: u64,
    bytes: u64,
    state: State,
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
    /// Rendre le blob de cette case : étape 0 (retirer), 1 (reprendre),
    /// 2 (libérer).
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
    /// La carte a refusé de rendre : plus rien jusqu'à la relance.
    broken: bool,
    /// Tout rendre à la carte ; vrai : puis créer le contexte (bonjour).
    closing: Option<bool>,
    request: Option<Request>,
    outcome: Option<Outcome>,
    blobs: [Option<Blob>; MAX_BLOBS],
    /// Où ranger le prochain blob : jamais en arrière pendant la session.
    bump: u64,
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
            request: None,
            outcome: None,
            blobs: [None; MAX_BLOBS],
            bump: 0,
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

    fn create(&mut self, bytes: u64, blob: u64) -> Action {
        let refuse = |refusal| Action::Reply(status(refusal));
        let held = self.blobs.iter().flatten();
        let used: u64 = held.clone().map(|blob| blob.bytes).sum();
        let budget = self.limits.bytes.min(self.window);
        let within = used.checked_add(bytes).is_some_and(|total| total <= budget)
            && held.count() < self.limits.blobs.min(MAX_BLOBS);
        let free = self.blobs.iter().position(Option::is_none);
        // Après le dernier blob rangé, jamais dans la plage d'un ancien.
        let end = self
            .bump
            .checked_add(bytes)
            .filter(|end| *end <= self.window);
        let (true, Some(slot), Some(end), Some(next)) =
            (within, free, end, self.next.checked_add(1))
        else {
            return refuse(STATUS_BUSY);
        };
        let resource = self.next;
        self.next = next;
        if let Some(entry) = self.blobs.get_mut(slot) {
            *entry = Some(Blob {
                resource,
                blob,
                offset: self.bump,
                bytes,
                state: State::Making,
            });
        }
        self.bump = end;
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
                        state: State::Ready(info),
                        ..
                    }) => Action::Grant {
                        slot,
                        offset,
                        bytes,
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
            | ([OP_BLOB_DESTROY, _, 0, 0] | [OP_RESULT, 0, 0, 0], 0, 0) => true,
            ([OP_BLOB_CREATE, bytes, _, flags], 0, 0) => {
                flags == FLAG_MAPPABLE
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
                self.bump = 0;
                self.work = Work::Greeting;
            }
            return Action::Hello;
        }
        if !self.open {
            return refuse(STATUS_BAD_REQUEST);
        }
        match call.words {
            [OP_BLOB_CREATE, bytes, blob, _] => self.create(bytes, blob),
            [OP_BLOB_DESTROY, resource, ..] => {
                let found = self.blobs.iter().position(|blob| {
                    blob.is_some_and(|blob| {
                        blob.state == State::Live && u64::from(blob.resource) == resource
                    })
                });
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
        } else if self.work == Work::Idle && self.closing.is_none() {
            self.leave(slot);
        }
    }

    /// Le client est mort (son témoin de vie le dit) : tout ce que la
    /// session tient sera rendu à la carte.
    pub fn client_gone(&mut self) {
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
            self.request = None;
            self.outcome = None;
        }
    }

    /// Commence à rendre le blob de cette case : il n'est plus au client.
    fn leave(&mut self, slot: usize) {
        if let Some(Some(blob)) = self.blobs.get_mut(slot) {
            blob.state = State::Making;
        }
        self.work = Work::Destroy(slot, 0);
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
            self.bump = 0;
            if hello {
                self.work = Work::Greeting;
            }
        }
    }

    /// La prochaine commande à envoyer à la carte, si aucune n'est partie ;
    /// le pilote dira sa réponse par [`Server::answered`], ou son délai
    /// passé par [`Server::expired`].
    pub fn step(&mut self) -> Option<Step> {
        if self.flying || self.broken {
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
                    0 => Step::Unmap { resource },
                    1 => Step::Detach { resource },
                    _ => Step::Unref { resource },
                }
            }
        };
        self.flying = true;
        Some(step)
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

    /// La carte refuse de rendre : on ne sait plus ce qu'elle tient.
    fn condemn(&mut self) {
        self.broken = true;
        self.open = false;
        self.work = Work::Idle;
        self.closing = None;
        self.request = None;
        self.outcome = None;
    }

    fn free(&mut self, slot: usize) {
        if let Some(entry) = self.blobs.get_mut(slot) {
            *entry = None;
        }
    }

    /// La réponse de la carte à la commande partie.
    pub fn answered(&mut self, answer: Answer) {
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
            (Work::Destroy(slot, stage @ 0..=1), Answer::Done) => {
                self.work = Work::Destroy(slot, stage.saturating_add(1));
            }
            (Work::Destroy(slot, 2), Answer::Done) => {
                self.free(slot);
                self.finish(Request::Destroy, Outcome::Words(status(STATUS_OK)));
            }
            // Un refus de rendre, ou une réponse qui n'est pas celle de la
            // commande : l'état de la carte n'est plus connu.
            _ => self.condemn(),
        }
    }
}
