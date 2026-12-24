//! Protocole de l'accélération graphique : ce que le pilote de la carte
//! (`quartz-gpud`) sert au moteur de rendu, et à lui seul.
//!
//! Le pilote ne comprend rien à ce qu'il transporte (Venus) : il crée un
//! contexte de rendu chez l'hôte, y soumet des octets, et confie au client
//! des **blobs**, morceaux de mémoire de l'hôte projetés dans la fenêtre de
//! la carte. Le client ne voit ni la carte, ni la fenêtre, ni un décalage,
//! ni une adresse : seulement une poignée de mémoire réduite à son blob.
//!
//! Un seul client, reconnu par l'étiquette de sa poignée (posée par
//! `init`, qu'il ne peut pas changer) ; tout autre appelant est refusé.
//! Étiquette de protocole [`LABEL`]. Quatre demandes :
//!
//! | Demande | Mots, octets joints | Réponse |
//! |---|---|---|
//! | bonjour | [`OP_HELLO`], 0, 0, 0 | état, octets du capset, octets de la fenêtre, 0, et **le capset** en octets joints |
//! | créer un blob | [`OP_BLOB_CREATE`], octets, identifiant, drapeaux | état, ressource, octets, mode de cache, et **une poignée** |
//! | détruire un blob | [`OP_BLOB_DESTROY`], ressource, 0, 0 | état |
//! | soumettre | [`OP_SUBMIT`], 0, 0, 0, et les octets joints | état |
//!
//! « Bonjour » ouvre une session : le pilote crée le contexte. Redit (le
//! client a été relancé), il fait d'abord rendre au pilote tout ce que
//! tenait la session d'avant. Une soumission tient dans les octets d'un
//! message ([`MAX_SUBMIT_BYTES`]) : hors de son anneau, qui est dans un
//! blob, le moteur de rendu ne soumet que quelques dizaines d'octets.
//!
//! C'est le pilote qui range les blobs dans la fenêtre ([`Server`]) :
//! premier trou qui convient, jamais de recouvrement, au plus
//! [`Limits::blobs`] blobs et [`Limits::bytes`] octets. Les numéros de
//! ressource partent de [`RESOURCE_FIRST`] (au-dessus de ceux du 2D) et ne
//! sont jamais repris.
//!
//! Le balayage d'un blob, la présentation et les barrières ne sont pas
//! encore du protocole.

use crate::{Call, Words};

/// Étiquette du protocole (« QA », version 1).
pub const LABEL: u32 = 0x5141_0001;
/// Ouvrir une session.
pub const OP_HELLO: u64 = 1;
/// Créer un blob et le recevoir.
pub const OP_BLOB_CREATE: u64 = 2;
/// Détruire un blob.
pub const OP_BLOB_DESTROY: u64 = 3;
/// Soumettre des octets au contexte.
pub const OP_SUBMIT: u64 = 4;

/// Fait.
pub const STATUS_OK: u64 = 0;
/// Demande qui n'est pas du protocole, ou hors de propos.
pub const STATUS_BAD_REQUEST: u64 = 1;
/// Rien de tel : pas d'accélération, ressource inconnue.
pub const STATUS_NONE: u64 = 2;
/// L'appelant n'est pas le client de l'accélération.
pub const STATUS_DENIED: u64 = 3;
/// Budget épuisé, plus de place, ou demande précédente sans réponse.
pub const STATUS_BUSY: u64 = 4;
/// La carte a refusé.
pub const STATUS_DEVICE: u64 = 5;

/// Drapeau d'un blob : le client le projette. Le seul servi.
pub const FLAG_MAPPABLE: u64 = 1;
/// Octets d'une soumission, au plus : ceux qu'un message de Basalte
/// porte (`MESSAGE_MAX_BYTES`), des mots entiers.
pub const MAX_SUBMIT_BYTES: u16 = 256;
/// Octets d'un capset, au plus : il est joint à la réponse à « bonjour ».
pub const MAX_CAPSET_BYTES: u32 = 256;
/// Blobs d'une session, au plus, quelles que soient les [`Limits`].
pub const MAX_BLOBS: usize = 64;
/// Premier numéro de ressource d'un blob : le 2D tient les petits.
pub const RESOURCE_FIRST: u32 = 0x100;
const PAGE: u64 = 4096;

/// Mots d'un refus.
#[must_use]
pub const fn status(status: u64) -> Words {
    [status, 0, 0, 0]
}

/// Ce qu'une session peut tenir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Blobs en vie, au plus (ramené à [`MAX_BLOBS`]).
    pub blobs: usize,
    /// Octets de blobs en vie, au plus (ramené à la fenêtre).
    pub bytes: u64,
}

/// Ce que le pilote doit faire d'une demande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Répondre ces mots, sans rien faire.
    Reply(Words),
    /// Ouvrir une session : créer le contexte, après avoir rendu, si
    /// `again`, les blobs ([`Server::live`]) et le contexte de la session
    /// d'avant ; puis [`Server::greeted`].
    Hello {
        /// Une session était ouverte.
        again: bool,
    },
    /// Créer le blob, le projeter à `offset` de la fenêtre, en dériver la
    /// poignée du client ; puis [`Server::created`].
    Create {
        /// Case du blob.
        slot: usize,
        /// Numéro de ressource, neuf.
        resource: u32,
        /// Identifiant du blob chez le contexte, tel que le client le dit.
        blob: u64,
        /// Décalage dans la fenêtre, en octets, multiple d'une page.
        offset: u64,
        /// Taille en octets, des pages entières.
        bytes: u64,
    },
    /// Retirer le blob de la fenêtre et le libérer ; puis
    /// [`Server::destroyed`].
    Destroy {
        /// Case du blob.
        slot: usize,
        /// Sa ressource.
        resource: u32,
    },
    /// Soumettre au contexte les `bytes` octets joints, puis répondre
    /// l'état.
    Submit {
        /// Octets joints : des mots entiers.
        bytes: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Blob {
    resource: u32,
    offset: u64,
    bytes: u64,
    /// Faux tant que le pilote n'a pas dit la création faite.
    live: bool,
}

/// La demande dont le pilote n'a pas encore dit l'issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Hello,
    Create(usize),
    Destroy(usize),
}

/// Côté pilote : la session du client et ses blobs dans la fenêtre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    client: u64,
    window: u64,
    capset: u32,
    limits: Limits,
    open: bool,
    pending: Option<Pending>,
    blobs: [Option<Blob>; MAX_BLOBS],
    next: u32,
}

impl Server {
    /// Le serveur d'une carte dont la fenêtre fait `window` octets et le
    /// capset `capset` octets, pour le client d'étiquette `client`. Sans
    /// fenêtre, sans capset, ou avec un capset de plus de
    /// [`MAX_CAPSET_BYTES`] (aucun message ne le porterait) : pas
    /// d'accélération.
    #[must_use]
    pub const fn new(client: u64, window: u64, capset: u32, limits: Limits) -> Self {
        Self {
            client,
            window,
            capset,
            limits,
            open: false,
            pending: None,
            blobs: [None; MAX_BLOBS],
            next: RESOURCE_FIRST,
        }
    }

    /// Les blobs en vie : ressource, décalage, octets.
    pub fn live(&self) -> impl Iterator<Item = (u32, u64, u64)> + '_ {
        self.blobs
            .iter()
            .flatten()
            .filter(|blob| blob.live)
            .map(|blob| (blob.resource, blob.offset, blob.bytes))
    }

    /// Le premier décalage de la fenêtre où `bytes` octets tiennent sans
    /// toucher un blob : le début, ou la fin d'un blob.
    fn place(&self, bytes: u64) -> Option<u64> {
        let fits = |offset: u64| {
            let Some(end) = offset.checked_add(bytes) else {
                return false;
            };
            end <= self.window
                && self.blobs.iter().flatten().all(|blob| {
                    end <= blob.offset || blob.offset.saturating_add(blob.bytes) <= offset
                })
        };
        core::iter::once(0)
            .chain(
                self.blobs
                    .iter()
                    .flatten()
                    .map(|blob| blob.offset.saturating_add(blob.bytes)),
            )
            .filter(|offset| fits(*offset))
            .min()
    }

    fn create(&mut self, bytes: u64, blob: u64) -> Action {
        let refuse = |refusal| Action::Reply(status(refusal));
        let held = self.blobs.iter().flatten();
        let used: u64 = held.clone().map(|blob| blob.bytes).sum();
        let budget = self.limits.bytes.min(self.window);
        let within = used.checked_add(bytes).is_some_and(|total| total <= budget)
            && held.count() < self.limits.blobs.min(MAX_BLOBS);
        let free = self.blobs.iter().position(Option::is_none);
        let (true, Some(slot), Some(offset), Some(next)) =
            (within, free, self.place(bytes), self.next.checked_add(1))
        else {
            return refuse(STATUS_BUSY);
        };
        let resource = self.next;
        self.next = next;
        if let Some(entry) = self.blobs.get_mut(slot) {
            *entry = Some(Blob {
                resource,
                offset,
                bytes,
                live: false,
            });
        }
        self.pending = Some(Pending::Create(slot));
        Action::Create {
            slot,
            resource,
            blob,
            offset,
            bytes,
        }
    }

    /// Ce que le pilote doit faire de `call`. Après une [`Action`] autre
    /// que [`Action::Reply`] et [`Action::Submit`], le pilote dit l'issue
    /// ([`Server::greeted`], [`Server::created`], [`Server::destroyed`])
    /// avant la demande suivante : sinon elle est refusée
    /// ([`STATUS_BUSY`]).
    pub fn decide(&mut self, call: &Call) -> Action {
        let refuse = |refusal| Action::Reply(status(refusal));
        if call.label != LABEL || call.handles != 0 {
            return refuse(STATUS_BAD_REQUEST);
        }
        if call.caller != self.client {
            return refuse(STATUS_DENIED);
        }
        // La forme d'abord : une demande qui n'est pas du protocole.
        let sound = match (call.words, call.bytes) {
            ([OP_HELLO, 0, 0, 0], 0) | ([OP_BLOB_DESTROY, _, 0, 0], 0) => true,
            ([OP_BLOB_CREATE, bytes, _, flags], 0) => {
                flags == FLAG_MAPPABLE
                    && bytes != 0
                    && bytes.is_multiple_of(PAGE)
                    && (self.window == 0 || bytes <= self.window)
            }
            ([OP_SUBMIT, 0, 0, 0], bytes) => {
                bytes != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)
            }
            _ => false,
        };
        if !sound {
            return refuse(STATUS_BAD_REQUEST);
        }
        if self.window == 0 || self.capset == 0 || self.capset > MAX_CAPSET_BYTES {
            return refuse(STATUS_NONE);
        }
        let hello = call.words[0] == OP_HELLO;
        if !hello && !self.open {
            return refuse(STATUS_BAD_REQUEST);
        }
        if self.pending.is_some() {
            return refuse(STATUS_BUSY);
        }
        match call.words {
            [OP_HELLO, ..] => {
                self.pending = Some(Pending::Hello);
                Action::Hello { again: self.open }
            }
            [OP_BLOB_CREATE, bytes, blob, _] => self.create(bytes, blob),
            [OP_BLOB_DESTROY, resource, ..] => {
                let found = self.blobs.iter().enumerate().find_map(|(slot, blob)| {
                    blob.filter(|blob| blob.live && u64::from(blob.resource) == resource)
                        .map(|blob| (slot, blob.resource))
                });
                match found {
                    Some((slot, resource)) => {
                        self.pending = Some(Pending::Destroy(slot));
                        Action::Destroy { slot, resource }
                    }
                    None => refuse(STATUS_NONE),
                }
            }
            _ => Action::Submit { bytes: call.bytes },
        }
    }

    /// La réponse à [`Action::Hello`] : `done`, le contexte est créé. Dans
    /// les deux cas la session d'avant est oubliée : le pilote a rendu ce
    /// qu'elle tenait.
    pub fn greeted(&mut self, done: bool) -> Words {
        if self.pending != Some(Pending::Hello) {
            return status(STATUS_BAD_REQUEST);
        }
        self.pending = None;
        self.blobs = [None; MAX_BLOBS];
        self.open = done;
        if done {
            [STATUS_OK, u64::from(self.capset), self.window, 0]
        } else {
            status(STATUS_DEVICE)
        }
    }

    /// La réponse à [`Action::Create`] : `map`, le mode de cache que la
    /// carte dit de la projection, ou `None` si elle a refusé (la place et
    /// le budget sont rendus, pas le numéro de ressource).
    pub fn created(&mut self, slot: usize, map: Option<u32>) -> Words {
        if self.pending != Some(Pending::Create(slot)) {
            return status(STATUS_BAD_REQUEST);
        }
        self.pending = None;
        let Some(entry) = self.blobs.get_mut(slot) else {
            return status(STATUS_BAD_REQUEST);
        };
        match (entry.as_mut(), map) {
            (Some(blob), Some(map)) => {
                blob.live = true;
                [
                    STATUS_OK,
                    u64::from(blob.resource),
                    blob.bytes,
                    u64::from(map),
                ]
            }
            _ => {
                *entry = None;
                status(STATUS_DEVICE)
            }
        }
    }

    /// La réponse à [`Action::Destroy`] : le blob n'est plus.
    pub fn destroyed(&mut self, slot: usize) -> Words {
        if self.pending != Some(Pending::Destroy(slot)) {
            return status(STATUS_BAD_REQUEST);
        }
        self.pending = None;
        if let Some(entry) = self.blobs.get_mut(slot) {
            *entry = None;
        }
        status(STATUS_OK)
    }
}
