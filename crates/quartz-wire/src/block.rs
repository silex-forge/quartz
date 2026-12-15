//! Protocole des blocs : lire et écrire un disque par blocs entiers.
//!
//! Le pilote sert un disque de [`Geometry::blocks`] blocs de
//! [`Geometry::block_bytes`] octets. Les données ne passent pas par les
//! messages : le client confie une fois au pilote une **fenêtre**, une
//! mémoire à lui (une poignée jointe à la demande, que le pilote projette),
//! puis chaque lecture remplit une partie de la fenêtre et chaque écriture
//! en part. Étiquette [`LABEL`], aucun octet joint :
//!
//! | Demande | Mots | Poignée | Réponse |
//! |---|---|---|---|
//! | décrire | [`OP_INFO`], 0, 0, 0 | — | état, taille du bloc et drapeaux, nombre de blocs, 0 |
//! | confier la fenêtre | [`OP_ATTACH`], 0, 0, 0 | la mémoire | état, octets de la fenêtre, 0, 0 |
//! | lire | [`OP_READ`], premier bloc, blocs, décalage dans la fenêtre | — | état, 0, 0, 0 |
//! | écrire | [`OP_WRITE`], premier bloc, blocs, décalage | — | état, 0, 0, 0 |
//! | vider les caches du disque | [`OP_FLUSH`], 0, 0, 0 | — | état, 0, 0, 0 |
//! | reprendre la fenêtre | [`OP_DETACH`], 0, 0, 0 | — | état, 0, 0, 0 |
//!
//! Une demande est servie en entier avant sa réponse : le client attend
//! son disque, le pilote n'attend jamais son client. Une lecture refusée
//! ou en échec laisse dans la fenêtre un contenu quelconque.
//!
//! # Lecture seule
//!
//! Écrire et vider sont refusés ([`STATUS_READ_ONLY`]) par un serveur qui
//! n'est pas ouvert en écriture, avant tout autre examen de la demande.
//! Le droit d'écrire n'est pas un mot du message, que le client pourrait
//! forger : c'est le point d'appel lui-même. Le pilote du disque sert la
//! lecture et l'écriture à qui tient son point d'appel ; un **relais**
//! ([`ReadOnly`]), processus à part, tient ce point d'appel et n'en
//! laisse passer que décrire, confier, lire et reprendre. Qui ne reçoit du
//! manifeste que le point d'appel du relais ne peut pas écrire : aucun
//! message ne franchit le relais vers l'écriture.
//!
//! Chaque côté tient l'autre pour hostile : le serveur ne rend une
//! [`Action`] de lecture ou d'écriture que pour des blocs du disque et des
//! octets de la fenêtre du demandeur ; le client refuse une réponse qui
//! n'est pas exactement celle du protocole.

use crate::{Call, Words};

/// Étiquette du protocole : « QB », version 1.
pub const LABEL: u32 = 0x5142_0001;
/// Demande : géométrie du disque.
pub const OP_INFO: u64 = 1;
/// Demande : confier la fenêtre (une poignée de mémoire jointe).
pub const OP_ATTACH: u64 = 2;
/// Demande : lire des blocs dans la fenêtre.
pub const OP_READ: u64 = 3;
/// Demande : écrire des blocs depuis la fenêtre.
pub const OP_WRITE: u64 = 4;
/// Demande : faire écrire au disque ce qu'il garde en cache.
pub const OP_FLUSH: u64 = 5;
/// Demande : reprendre la fenêtre.
pub const OP_DETACH: u64 = 6;

/// État : demande servie.
pub const STATUS_OK: u64 = 0;
/// État : demande qui n'est pas exactement du protocole.
pub const STATUS_BAD_REQUEST: u64 = 1;
/// État : blocs hors du disque, ou aucun bloc.
pub const STATUS_OUT_OF_RANGE: u64 = 2;
/// État : pas de fenêtre confiée, ou transfert qui n'y tient pas.
pub const STATUS_NO_WINDOW: u64 = 3;
/// État : ce point d'appel ne permet pas d'écrire.
pub const STATUS_READ_ONLY: u64 = 4;
/// État : le disque a refusé ou n'a pas répondu.
pub const STATUS_DEVICE: u64 = 5;
/// État : trop de clients, ou fenêtre déjà tenue par un autre.
pub const STATUS_BUSY: u64 = 6;

/// Drapeau de la description : ce point d'appel permet d'écrire.
pub const FLAG_WRITABLE: u64 = 1;

/// Octets d'une fenêtre, au moins.
pub const WINDOW_MIN: u64 = 4096;
/// Octets d'une fenêtre, au plus : 1 Mio.
pub const WINDOW_MAX: u64 = 1 << 20;
/// Clients d'un serveur à la fois, au plus.
pub const CLIENTS: usize = 4;

const PAGE: u64 = 4096;
/// Grain du décalage d'un transfert dans la fenêtre.
const OFFSET_GRAIN: u64 = 512;

/// Un disque : des blocs de taille fixe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    block_bytes: u32,
    blocks: u64,
}

impl Geometry {
    /// Disque de `blocks` blocs de `block_bytes` octets ; `None` si la
    /// taille du bloc n'est pas 512, 1024, 2048 ou 4096, s'il n'y a aucun
    /// bloc, ou si le disque ne tient pas en octets dans 63 bits.
    #[must_use]
    pub fn new(block_bytes: u32, blocks: u64) -> Option<Self> {
        let sized = matches!(block_bytes, 512 | 1024 | 2048 | 4096);
        let fits = blocks != 0
            && blocks
                .checked_mul(u64::from(block_bytes))
                .is_some_and(|bytes| bytes <= u64::MAX >> 1);
        (sized && fits).then_some(Self {
            block_bytes,
            blocks,
        })
    }

    /// Octets d'un bloc.
    #[must_use]
    pub const fn block_bytes(&self) -> u32 {
        self.block_bytes
    }

    /// Nombre de blocs.
    #[must_use]
    pub const fn blocks(&self) -> u64 {
        self.blocks
    }

    /// Le transfert de `blocks` blocs à partir de `lba`, à `offset` dans
    /// une fenêtre de `window` octets ; sinon l'état du refus.
    fn transfer(&self, window: u64, lba: u64, blocks: u64, offset: u64) -> Result<Span, u64> {
        if window == 0 {
            return Err(STATUS_NO_WINDOW);
        }
        let end = lba.checked_add(blocks).ok_or(STATUS_OUT_OF_RANGE)?;
        if blocks == 0 || end > self.blocks {
            return Err(STATUS_OUT_OF_RANGE);
        }
        if !offset.is_multiple_of(OFFSET_GRAIN) {
            return Err(STATUS_BAD_REQUEST);
        }
        // `blocks` ≤ `self.blocks`, dont le produit tient dans 63 bits.
        let bytes = blocks.saturating_mul(u64::from(self.block_bytes));
        let fits = offset.checked_add(bytes).is_some_and(|end| end <= window);
        match (
            u32::try_from(blocks),
            u32::try_from(offset),
            u32::try_from(bytes),
        ) {
            (Ok(blocks), Ok(offset), Ok(bytes)) if fits => Ok(Span {
                lba,
                blocks,
                offset,
                bytes,
            }),
            _ => Err(STATUS_NO_WINDOW),
        }
    }
}

/// Des blocs du disque et les octets de la fenêtre qui leur répondent,
/// vérifiés : les blocs sont sur le disque, les octets dans la fenêtre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Premier bloc.
    pub lba: u64,
    /// Nombre de blocs, au moins un.
    pub blocks: u32,
    /// Premier octet dans la fenêtre.
    pub offset: u32,
    /// Octets : `blocks` fois la taille du bloc.
    pub bytes: u32,
}

/// Ce que le service doit faire d'un appel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Répondre ces mots, sans rien faire d'autre. Une poignée jointe à
    /// l'appel est à fermer.
    Reply(Words),
    /// Prendre la poignée jointe pour fenêtre de la place `slot` : défaire
    /// la fenêtre que cette place tenait, projeter la nouvelle, puis
    /// répondre ce que rend [`Server::attached`].
    Attach {
        /// La place, inférieure à [`CLIENTS`].
        slot: usize,
        /// Le demandeur, à redonner à [`Server::attached`].
        caller: u64,
    },
    /// Lire ces blocs dans la fenêtre de la place `slot`, puis répondre
    /// [`done`].
    Read {
        /// La place dont la fenêtre reçoit les octets.
        slot: usize,
        /// Les blocs et les octets.
        span: Span,
    },
    /// Écrire ces blocs depuis la fenêtre de la place `slot`, puis
    /// répondre [`done`].
    Write {
        /// La place dont la fenêtre donne les octets.
        slot: usize,
        /// Les blocs et les octets.
        span: Span,
    },
    /// Faire vider ses caches au disque, puis répondre [`done`].
    Flush,
    /// Défaire la fenêtre de la place `slot`, puis répondre [`done`]
    /// (vrai).
    Detach {
        /// La place à libérer.
        slot: usize,
    },
}

/// Les mots d'une réponse qui ne porte qu'un état.
#[must_use]
pub const fn status(status: u64) -> Words {
    [status, 0, 0, 0]
}

/// La réponse à une action accomplie : servie, ou refusée par le disque.
#[must_use]
pub const fn done(served: bool) -> Words {
    status(if served { STATUS_OK } else { STATUS_DEVICE })
}

/// La fenêtre d'un client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Window {
    caller: u64,
    bytes: u64,
}

/// Le côté pilote : il décide de chaque appel, le service fait les
/// entrées-sorties et les appels au noyau.
#[derive(Debug)]
pub struct Server {
    geometry: Geometry,
    writable: bool,
    windows: [Option<Window>; CLIENTS],
}

impl Server {
    /// Serveur de ce disque ; `writable` faux : ni écriture ni vidage.
    #[must_use]
    pub const fn new(geometry: Geometry, writable: bool) -> Self {
        Self {
            geometry,
            writable,
            windows: [None; CLIENTS],
        }
    }

    fn slot_of(&self, caller: u64) -> Option<usize> {
        self.windows
            .iter()
            .position(|window| window.is_some_and(|window| window.caller == caller))
    }

    fn window_of(&self, caller: u64) -> Option<(usize, u64)> {
        let slot = self.slot_of(caller)?;
        let window = self.windows.get(slot).copied().flatten()?;
        Some((slot, window.bytes))
    }

    /// Ce qu'il faut faire de `call`.
    pub fn decide(&mut self, call: &Call) -> Action {
        if call.label != LABEL || call.bytes != 0 {
            return Action::Reply(status(STATUS_BAD_REQUEST));
        }
        // L'écriture d'abord : un serveur en lecture seule ne regarde
        // rien d'autre d'une demande d'écrire ou de vider.
        let [op, ..] = call.words;
        if !self.writable && (op == OP_WRITE || op == OP_FLUSH) {
            return Action::Reply(status(STATUS_READ_ONLY));
        }
        match (call.words, call.handles) {
            ([OP_INFO, 0, 0, 0], 0) => {
                let flags = if self.writable { FLAG_WRITABLE } else { 0 };
                Action::Reply([
                    STATUS_OK,
                    u64::from(self.geometry.block_bytes) | flags << 32,
                    self.geometry.blocks,
                    0,
                ])
            }
            ([OP_ATTACH, 0, 0, 0], 1) => {
                let slot = self
                    .slot_of(call.caller)
                    .or_else(|| self.windows.iter().position(Option::is_none));
                match slot {
                    Some(slot) => {
                        // La place est vide jusqu'à `attached` : une
                        // fenêtre refusée ne laisse pas l'ancienne.
                        if let Some(window) = self.windows.get_mut(slot) {
                            *window = None;
                        }
                        Action::Attach {
                            slot,
                            caller: call.caller,
                        }
                    }
                    None => Action::Reply(status(STATUS_BUSY)),
                }
            }
            ([op @ (OP_READ | OP_WRITE), lba, blocks, offset], 0) => {
                let Some((slot, window)) = self.window_of(call.caller) else {
                    return Action::Reply(status(STATUS_NO_WINDOW));
                };
                match self.geometry.transfer(window, lba, blocks, offset) {
                    Ok(span) if op == OP_READ => Action::Read { slot, span },
                    Ok(span) => Action::Write { slot, span },
                    Err(refusal) => Action::Reply(status(refusal)),
                }
            }
            ([OP_FLUSH, 0, 0, 0], 0) => Action::Flush,
            ([OP_DETACH, 0, 0, 0], 0) => match self.slot_of(call.caller) {
                Some(slot) => {
                    if let Some(window) = self.windows.get_mut(slot) {
                        *window = None;
                    }
                    Action::Detach { slot }
                }
                None => Action::Reply(status(STATUS_NO_WINDOW)),
            },
            _ => Action::Reply(status(STATUS_BAD_REQUEST)),
        }
    }

    /// La réponse à [`Action::Attach`] : la mémoire reçue fait `bytes`
    /// octets (0 : ce n'est pas une mémoire, ou elle ne se projette pas).
    /// Si l'état rendu n'est pas [`STATUS_OK`], le service défait ce qu'il
    /// a projeté et ferme la poignée.
    pub fn attached(&mut self, slot: usize, caller: u64, bytes: u64) -> Words {
        let sound = (WINDOW_MIN..=WINDOW_MAX).contains(&bytes) && bytes.is_multiple_of(PAGE);
        match self.windows.get_mut(slot) {
            Some(window @ None) if sound => {
                *window = Some(Window { caller, bytes });
                [STATUS_OK, bytes, 0, 0]
            }
            _ => status(STATUS_BAD_REQUEST),
        }
    }
}

/// Ce que le relais fait d'un appel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relayed {
    /// Répondre ces mots sans rien transmettre. Une poignée jointe à
    /// l'appel est à fermer.
    Reply(Words),
    /// Transmettre au pilote les mêmes mots, avec la poignée jointe s'il y
    /// en a une, puis répondre ce que rend [`ReadOnly::answer`].
    Forward,
}

/// Le relais de lecture seule : entre un client et le pilote du disque, il
/// ne transmet que décrire, confier, lire et reprendre.
///
/// Le pilote ne voit qu'un demandeur, le relais : il ne lui tient qu'une
/// fenêtre. Le relais ne sert donc qu'**un détenteur** à la fois, le
/// premier qui confie une fenêtre ; les autres peuvent décrire, rien de
/// plus, jusqu'à ce qu'il la reprenne. Un détenteur relancé garde son
/// étiquette : il confie de nouveau.
#[derive(Debug, Default)]
pub struct ReadOnly {
    holder: Option<u64>,
}

impl ReadOnly {
    /// Relais sans détenteur.
    #[must_use]
    pub const fn new() -> Self {
        Self { holder: None }
    }

    /// Ce qu'il faut faire de `call`.
    #[must_use]
    pub fn decide(&self, call: &Call) -> Relayed {
        if call.label != LABEL || call.bytes != 0 {
            return Relayed::Reply(status(STATUS_BAD_REQUEST));
        }
        let [op, ..] = call.words;
        // Avant tout autre examen : rien de ce qui écrit ne passe.
        if op == OP_WRITE || op == OP_FLUSH {
            return Relayed::Reply(status(STATUS_READ_ONLY));
        }
        let held = self.holder == Some(call.caller);
        match (call.words, call.handles) {
            ([OP_INFO, 0, 0, 0], 0) => Relayed::Forward,
            ([OP_ATTACH, 0, 0, 0], 1) if held || self.holder.is_none() => Relayed::Forward,
            ([OP_ATTACH, 0, 0, 0], 1) => Relayed::Reply(status(STATUS_BUSY)),
            ([OP_READ, _, _, _] | [OP_DETACH, 0, 0, 0], 0) if held => Relayed::Forward,
            ([OP_READ, _, _, _] | [OP_DETACH, 0, 0, 0], 0) => {
                Relayed::Reply(status(STATUS_NO_WINDOW))
            }
            _ => Relayed::Reply(status(STATUS_BAD_REQUEST)),
        }
    }

    /// La réponse à rendre au client pour un appel transmis, d'après celle
    /// du pilote (`None` : l'appel vers le pilote a échoué).
    pub fn answer(&mut self, call: &Call, reply: Option<Words>) -> Words {
        let [op, ..] = call.words;
        if op == OP_DETACH {
            // Quoi que le pilote en dise, le détenteur a rendu sa place.
            self.holder = None;
        }
        let Some(reply) = reply else {
            return status(STATUS_DEVICE);
        };
        match (op, reply) {
            (OP_INFO, [STATUS_OK, described, blocks, 0]) => {
                [STATUS_OK, described & !(FLAG_WRITABLE << 32), blocks, 0]
            }
            (OP_ATTACH, [STATUS_OK, ..]) => {
                self.holder = Some(call.caller);
                reply
            }
            _ => reply,
        }
    }
}

/// Ce que le client sait faire de son point d'appel vers le pilote.
pub trait Link {
    /// Échec d'un appel au noyau.
    type Error;

    /// `call` vers le pilote avec l'étiquette de protocole `label` et ces
    /// mots, sans octet ; si `window` est donnée, un double de cette
    /// poignée de mémoire est joint (droits de lecture, d'écriture, de
    /// projection et de transfert), que le pilote garde. Rend les mots de
    /// la réponse.
    ///
    /// # Errors
    ///
    /// L'appel au noyau a échoué.
    fn call(&mut self, label: u32, words: Words, window: Option<u64>)
    -> Result<Words, Self::Error>;
}

/// Pourquoi le client n'a rien obtenu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// L'appel au noyau a échoué.
    Link(E),
    /// Le pilote refuse, avec cet état.
    Refused(u64),
    /// La réponse n'est pas du protocole : rien n'en a été gardé.
    Malformed,
    /// La demande est fausse et n'a pas été envoyée : même état que le
    /// pilote aurait rendu.
    Invalid(u64),
}

/// Une réponse refusée : l'état seul, ou n'importe quoi.
fn refusal<E>(reply: Words) -> Error<E> {
    match reply {
        [status @ 1..=0xFF, 0, 0, 0] => Error::Refused(status),
        _ => Error::Malformed,
    }
}

/// Le côté client : un disque décrit, une fenêtre confiée.
#[derive(Debug)]
pub struct Client {
    geometry: Geometry,
    writable: bool,
    window: u64,
}

impl Client {
    /// Demande au pilote de décrire son disque.
    ///
    /// # Errors
    ///
    /// [`Error`] ; une géométrie impossible est [`Error::Malformed`].
    pub fn open<L: Link>(link: &mut L) -> Result<Self, Error<L::Error>> {
        let reply = link
            .call(LABEL, [OP_INFO, 0, 0, 0], None)
            .map_err(Error::Link)?;
        let [STATUS_OK, described, blocks, 0] = reply else {
            return Err(refusal(reply));
        };
        let flags = described >> 32;
        let geometry = u32::try_from(described & 0xFFFF_FFFF)
            .ok()
            .filter(|_| flags & !FLAG_WRITABLE == 0)
            .and_then(|block_bytes| Geometry::new(block_bytes, blocks))
            .ok_or(Error::Malformed)?;
        Ok(Self {
            geometry,
            writable: flags & FLAG_WRITABLE != 0,
            window: 0,
        })
    }

    /// Le disque.
    #[must_use]
    pub const fn geometry(&self) -> Geometry {
        self.geometry
    }

    /// Vrai si ce point d'appel permet d'écrire.
    #[must_use]
    pub const fn writable(&self) -> bool {
        self.writable
    }

    /// Octets de la fenêtre confiée ; 0 sans fenêtre.
    #[must_use]
    pub const fn window(&self) -> u64 {
        self.window
    }

    /// Confie au pilote la mémoire `handle`, de `bytes` octets (des pages
    /// entières, de [`WINDOW_MIN`] à [`WINDOW_MAX`]) : elle remplace la
    /// fenêtre d'avant.
    ///
    /// # Errors
    ///
    /// [`Error`] ; après une erreur le client n'a plus de fenêtre.
    pub fn attach<L: Link>(
        &mut self,
        link: &mut L,
        handle: u64,
        bytes: u64,
    ) -> Result<(), Error<L::Error>> {
        self.window = 0;
        if !(WINDOW_MIN..=WINDOW_MAX).contains(&bytes) || !bytes.is_multiple_of(PAGE) {
            return Err(Error::Invalid(STATUS_BAD_REQUEST));
        }
        let reply = link
            .call(LABEL, [OP_ATTACH, 0, 0, 0], Some(handle))
            .map_err(Error::Link)?;
        match reply {
            [STATUS_OK, accepted, 0, 0] if accepted == bytes => {
                self.window = bytes;
                Ok(())
            }
            [STATUS_OK, ..] => Err(Error::Malformed),
            _ => Err(refusal(reply)),
        }
    }

    fn transfer<L: Link>(
        &self,
        link: &mut L,
        op: u64,
        lba: u64,
        blocks: u64,
        offset: u64,
    ) -> Result<Span, Error<L::Error>> {
        let span = self
            .geometry
            .transfer(self.window, lba, blocks, offset)
            .map_err(Error::Invalid)?;
        let reply = link
            .call(LABEL, [op, lba, blocks, offset], None)
            .map_err(Error::Link)?;
        match reply {
            [STATUS_OK, 0, 0, 0] => Ok(span),
            _ => Err(refusal(reply)),
        }
    }

    /// Lit `blocks` blocs à partir de `lba` : à la réponse, ils sont à
    /// `offset` dans la fenêtre, sur les octets du [`Span`] rendu. Ces
    /// octets viennent d'un disque : à tenir pour hostiles.
    ///
    /// # Errors
    ///
    /// [`Error`] ; le contenu de la fenêtre est alors quelconque.
    pub fn read<L: Link>(
        &mut self,
        link: &mut L,
        lba: u64,
        blocks: u64,
        offset: u64,
    ) -> Result<Span, Error<L::Error>> {
        self.transfer(link, OP_READ, lba, blocks, offset)
    }

    /// Écrit `blocks` blocs à partir de `lba`, pris à `offset` dans la
    /// fenêtre. Refusé ici, sans appel, si le point d'appel ne permet pas
    /// d'écrire.
    ///
    /// # Errors
    ///
    /// [`Error`] ; ce que le disque a écrit est alors inconnu.
    pub fn write<L: Link>(
        &mut self,
        link: &mut L,
        lba: u64,
        blocks: u64,
        offset: u64,
    ) -> Result<Span, Error<L::Error>> {
        if !self.writable {
            return Err(Error::Invalid(STATUS_READ_ONLY));
        }
        self.transfer(link, OP_WRITE, lba, blocks, offset)
    }

    /// Fait écrire au disque ce qu'il garde en cache.
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn flush<L: Link>(&mut self, link: &mut L) -> Result<(), Error<L::Error>> {
        if !self.writable {
            return Err(Error::Invalid(STATUS_READ_ONLY));
        }
        let reply = link
            .call(LABEL, [OP_FLUSH, 0, 0, 0], None)
            .map_err(Error::Link)?;
        match reply {
            [STATUS_OK, 0, 0, 0] => Ok(()),
            _ => Err(refusal(reply)),
        }
    }

    /// Reprend la fenêtre : le pilote la défait. Le client n'a plus de
    /// fenêtre, quoi que le pilote réponde.
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn detach<L: Link>(&mut self, link: &mut L) -> Result<(), Error<L::Error>> {
        self.window = 0;
        let reply = link
            .call(LABEL, [OP_DETACH, 0, 0, 0], None)
            .map_err(Error::Link)?;
        match reply {
            [STATUS_OK, 0, 0, 0] => Ok(()),
            _ => Err(refusal(reply)),
        }
    }
}
