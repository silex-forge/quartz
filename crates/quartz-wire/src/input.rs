//! Protocole des entrées : un pilote de clavier ou de pointeur, un abonné.
//!
//! Deux demandes, étiquette de protocole [`LABEL`], aucun octet joint :
//!
//! | Demande | Mots | Poignée jointe | Réponse |
//! |---|---|---|---|
//! | s'abonner | [`OP_SUBSCRIBE`], bits, 0, 0 | une notification (`SEND`) | état |
//! | lire | [`OP_READ`], 0, 0, 0 | aucune | état et nombre, puis trois événements au plus |
//!
//! Le pilote ne garde qu'**un** abonné, reconnu par l'étiquette de sa
//! poignée d'appel. Il range les événements dans une file bornée
//! ([`QUEUE_EVENTS`]) et lève les bits de la notification de l'abonné
//! quand il en range : il n'attend jamais. L'abonné lit alors jusqu'à une
//! réponse vide.
//!
//! [`Event::Lost`] dit à l'abonné que l'état est perdu (touches et boutons
//! à tenir pour relâchés) : c'est le premier événement d'un abonnement, ce
//! que devient une file qui déborde, et ce que le pilote envoie quand le
//! clavier lui-même perd son état.
//!
//! [`Event::Present`] dit ce que le pilote a trouvé (un clavier, un
//! pointeur) : il suit le « perdu » de tout abonnement et de tout
//! débordement, et revient à chaque changement. Un client sait ainsi dire
//! « sans souris » sans deviner.
//!
//! Un pilote relancé ne connaît plus son abonné et ne peut pas le
//! réveiller : l'abonné doit lire de temps en temps même sans réveil (une
//! attente à échéance). Sa lecture reçoit [`STATUS_NOT_SUBSCRIBED`] et
//! [`Client`] se réabonne seul.

use quartz_hid::Transition;

use crate::{Call, Words};

/// Étiquette du protocole : « QI », version 2 (la version 1 n'annonçait
/// pas la présence).
pub const LABEL: u32 = 0x5149_0002;
/// Demande : s'abonner.
pub const OP_SUBSCRIBE: u64 = 1;
/// Demande : lire les événements en file.
pub const OP_READ: u64 = 2;
/// État : demande servie.
pub const STATUS_OK: u64 = 0;
/// État : demande qui n'est pas exactement l'une des deux.
pub const STATUS_BAD_REQUEST: u64 = 1;
/// État : l'appelant n'est pas l'abonné.
pub const STATUS_NOT_SUBSCRIBED: u64 = 2;
/// Événements d'une réponse, au plus.
pub const REPLY_EVENTS: usize = 3;
/// Événements que le pilote garde pour un abonné lent, au plus.
pub const QUEUE_EVENTS: usize = 256;
/// Boutons transmis : les cinq premiers (gauche, droit, milieu, 4, 5).
pub const BUTTONS: u8 = 0x1F;

const KIND_KEY: u8 = 1;
const KIND_POINTER: u8 = 2;
const KIND_LOST: u8 = 3;
const KIND_PRESENT: u8 = 4;
const PRESENT_KEYBOARD: u8 = 1;
const PRESENT_POINTER: u8 = 2;

/// Ce qu'un pilote a trouvé et sert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Presence {
    /// Un clavier répond.
    pub keyboard: bool,
    /// Un pointeur répond.
    pub pointer: bool,
}

impl Presence {
    /// Rien : pas de contrôleur, ou aucun périphérique.
    pub const NONE: Self = Self {
        keyboard: false,
        pointer: false,
    };

    const fn bits(self) -> u8 {
        (if self.keyboard { PRESENT_KEYBOARD } else { 0 })
            | (if self.pointer { PRESENT_POINTER } else { 0 })
    }
}

/// Un événement d'entrée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Une touche change d'état.
    Key {
        /// Usage de la page clavier de l'USB HID (`quartz_hid::Key::usage`).
        usage: u8,
        /// Ce qui lui arrive.
        transition: Transition,
    },
    /// Un paquet du pointeur.
    Pointer {
        /// Déplacement vers la droite.
        dx: i16,
        /// Déplacement vers le haut (le sens du périphérique).
        dy: i16,
        /// Crans de molette.
        wheel: i8,
        /// Boutons tenus après ce paquet ([`BUTTONS`]) : bit 0 gauche,
        /// 1 droit, 2 milieu, 3 et 4 les suivants.
        buttons: u8,
    },
    /// L'état est perdu : touches et boutons à tenir pour relâchés.
    Lost,
    /// Ce que le pilote sert désormais.
    Present(Presence),
}

impl Event {
    /// Le mot de l'événement : genre dans l'octet 0, puis, pour une touche,
    /// l'usage et la transition (0 relâchée, 1 enfoncée, 2 répétée) ; pour
    /// le pointeur, les boutons, `dx` et `dy` petit-boutistes, la molette ;
    /// pour la présence, bit 0 clavier et bit 1 pointeur dans l'octet 1.
    /// Les octets restants sont nuls.
    #[must_use]
    pub const fn encode(self) -> u64 {
        u64::from_le_bytes(match self {
            Self::Key { usage, transition } => {
                let transition = match transition {
                    Transition::Released => 0,
                    Transition::Pressed => 1,
                    Transition::Repeated => 2,
                };
                [KIND_KEY, usage, transition, 0, 0, 0, 0, 0]
            }
            Self::Pointer {
                dx,
                dy,
                wheel,
                buttons,
            } => {
                let [x0, x1] = dx.to_le_bytes();
                let [y0, y1] = dy.to_le_bytes();
                let [wheel] = wheel.to_le_bytes();
                [KIND_POINTER, buttons & BUTTONS, x0, x1, y0, y1, wheel, 0]
            }
            Self::Lost => [KIND_LOST, 0, 0, 0, 0, 0, 0, 0],
            Self::Present(presence) => [KIND_PRESENT, presence.bits(), 0, 0, 0, 0, 0, 0],
        })
    }

    /// L'événement d'un mot reçu ; `None` si le mot n'est pas exactement
    /// celui d'un événement.
    #[must_use]
    pub const fn decode(word: u64) -> Option<Self> {
        match word.to_le_bytes() {
            [KIND_KEY, usage, transition, 0, 0, 0, 0, 0] => {
                let transition = match transition {
                    0 => Transition::Released,
                    1 => Transition::Pressed,
                    2 => Transition::Repeated,
                    _ => return None,
                };
                Some(Self::Key { usage, transition })
            }
            [KIND_POINTER, buttons, x0, x1, y0, y1, wheel, 0] if buttons & !BUTTONS == 0 => {
                Some(Self::Pointer {
                    dx: i16::from_le_bytes([x0, x1]),
                    dy: i16::from_le_bytes([y0, y1]),
                    wheel: i8::from_le_bytes([wheel]),
                    buttons,
                })
            }
            [KIND_LOST, 0, 0, 0, 0, 0, 0, 0] => Some(Self::Lost),
            [KIND_PRESENT, bits, 0, 0, 0, 0, 0, 0]
                if bits & !(PRESENT_KEYBOARD | PRESENT_POINTER) == 0 =>
            {
                Some(Self::Present(Presence {
                    keyboard: bits & PRESENT_KEYBOARD != 0,
                    pointer: bits & PRESENT_POINTER != 0,
                }))
            }
            _ => None,
        }
    }
}

/// Ce que le pilote fait d'un appel servi par [`Outbox::serve`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Served {
    /// Répondre ces mots, et fermer toute poignée reçue avec l'appel.
    Reply(Words),
    /// Garder la poignée reçue : c'est la notification du nouvel abonné
    /// (fermer celle de l'ancien). Répondre, puis lever `bits`.
    Subscribed {
        /// Les mots de la réponse.
        reply: Words,
        /// Bits à lever dans la notification de l'abonné, jamais nuls.
        bits: u64,
    },
}

/// Côté pilote : la file bornée des événements et son abonné.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outbox {
    /// Événements en file, encodés.
    ring: [u64; QUEUE_EVENTS],
    /// Rang du plus ancien.
    head: usize,
    len: usize,
    subscriber: Option<u64>,
    /// Dernière présence annoncée par le pilote.
    presence: Option<Presence>,
}

impl Default for Outbox {
    fn default() -> Self {
        Self::new()
    }
}

const BAD_REQUEST: Served = Served::Reply([STATUS_BAD_REQUEST, 0, 0, 0]);

impl Outbox {
    /// File vide, sans abonné.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            ring: [0; QUEUE_EVENTS],
            head: 0,
            len: 0,
            subscriber: None,
            presence: None,
        }
    }

    /// Événements en file.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// La file est-elle vide ?
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Étiquette de l'abonné.
    #[must_use]
    pub const fn subscriber(&self) -> Option<u64> {
        self.subscriber
    }

    /// Dernière présence annoncée par [`Outbox::set_presence`].
    #[must_use]
    pub const fn presence(&self) -> Option<Presence> {
        self.presence
    }

    /// Annonce ce que le pilote sert. Un pilote l'appelle avant de servir
    /// son premier appel, puis à chaque changement. Rend vrai si un
    /// événement a été rangé pour l'abonné (le pilote lève alors ses
    /// bits) : la présence a changé et quelqu'un écoute.
    pub fn set_presence(&mut self, presence: Presence) -> bool {
        if self.presence == Some(presence) {
            return false;
        }
        self.presence = Some(presence);
        if self.subscriber.is_none() {
            return false;
        }
        if self.len >= QUEUE_EVENTS {
            // Le « perdu » d'un débordement porte déjà la présence.
            self.reset();
        } else {
            self.put(Event::Present(presence));
        }
        true
    }

    /// Range un événement pour l'abonné. Rend vrai s'il a été rangé : le
    /// pilote lève alors les bits de l'abonné. Sans abonné, rien n'est
    /// gardé. Une file pleine est vidée : l'abonné apprend par
    /// [`Event::Lost`] qu'il a manqué des événements, puis reçoit la
    /// présence et celui-ci.
    pub fn push(&mut self, event: Event) -> bool {
        if self.subscriber.is_none() {
            return false;
        }
        if self.len >= QUEUE_EVENTS {
            self.reset();
        }
        self.put(event);
        true
    }

    /// Sert un appel : la réponse, et ce que devient la poignée jointe.
    /// Une demande qui n'est pas exactement l'une des deux est refusée et
    /// ne change rien.
    pub fn serve(&mut self, call: &Call) -> Served {
        if call.label != LABEL || call.bytes != 0 {
            return BAD_REQUEST;
        }
        match (call.words, call.handles) {
            ([OP_SUBSCRIBE, bits, 0, 0], 1) if bits != 0 => {
                self.subscriber = Some(call.caller);
                self.reset();
                Served::Subscribed {
                    reply: [STATUS_OK, 0, 0, 0],
                    bits,
                }
            }
            ([OP_READ, 0, 0, 0], 0) => Served::Reply(self.read(call.caller)),
            _ => BAD_REQUEST,
        }
    }

    fn read(&mut self, caller: u64) -> Words {
        if self.subscriber != Some(caller) {
            return [STATUS_NOT_SUBSCRIBED, 0, 0, 0];
        }
        let mut reply = [STATUS_OK, 0, 0, 0];
        let mut count: u64 = 0;
        for slot in reply.iter_mut().skip(1) {
            let Some(word) = self.take() else {
                break;
            };
            *slot = word;
            count = count.saturating_add(1);
        }
        if let Some(header) = reply.first_mut() {
            *header = STATUS_OK | count << 8;
        }
        reply
    }

    /// Vide la file et y range [`Event::Lost`], suivi de la présence
    /// annoncée.
    fn reset(&mut self) {
        self.head = 0;
        self.len = 0;
        self.put(Event::Lost);
        if let Some(presence) = self.presence {
            self.put(Event::Present(presence));
        }
    }

    /// Range à la fin ; l'appelant a vérifié qu'il reste une place.
    fn put(&mut self, event: Event) {
        let at = self.head.wrapping_add(self.len) % QUEUE_EVENTS;
        if let Some(slot) = self.ring.get_mut(at) {
            *slot = event.encode();
            self.len = self.len.saturating_add(1);
        }
    }

    fn take(&mut self) -> Option<u64> {
        if self.len == 0 {
            return None;
        }
        let word = *self.ring.get(self.head)?;
        self.head = self.head.wrapping_add(1) % QUEUE_EVENTS;
        self.len = self.len.saturating_sub(1);
        Some(word)
    }
}

/// Ce que le client sait faire de son point d'appel vers le pilote : les
/// deux appels au noyau du protocole.
pub trait Link {
    /// Échec d'un appel au noyau (pilote abandonné, poignée refusée…).
    type Error;

    /// `call` vers le pilote avec l'étiquette de protocole `label` et ces
    /// mots, sans octet ni poignée ; rend les mots de la réponse.
    ///
    /// # Errors
    ///
    /// L'appel au noyau a échoué.
    fn call(&mut self, label: u32, words: Words) -> Result<Words, Self::Error>;

    /// Le même appel, avec un double de la notification du client jointe
    /// au message, réduit au droit `SEND`.
    ///
    /// # Errors
    ///
    /// L'appel au noyau a échoué.
    fn call_with_notification(&mut self, label: u32, words: Words) -> Result<Words, Self::Error>;
}

/// Pourquoi le client n'a pas d'événement à rendre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// L'appel au noyau a échoué.
    Link(E),
    /// Le pilote refuse, avec cet état.
    Refused(u64),
    /// La réponse n'est pas du protocole : rien n'en a été gardé.
    Malformed,
}

/// Côté client : l'abonnement et les événements d'une réponse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    bits: u64,
    /// Événements de la dernière réponse, pas encore rendus.
    held: [Option<Event>; REPLY_EVENTS],
}

impl Client {
    /// Client qui demandera au pilote de lever `bits` (non nuls) dans sa
    /// notification.
    #[must_use]
    pub const fn new(bits: u64) -> Self {
        Self {
            bits,
            held: [None; REPLY_EVENTS],
        }
    }

    /// Prochain événement, sans attendre ; `None` quand le pilote n'en a
    /// plus. Fait au plus trois appels : une lecture, et, si le pilote ne
    /// connaît pas ce client (premier appel, pilote relancé, abonné
    /// remplacé), un abonnement et une seconde lecture.
    ///
    /// # Errors
    ///
    /// [`Error`] : aucun événement n'est rendu ni gardé.
    pub fn next<L: Link>(&mut self, link: &mut L) -> Result<Option<Event>, Error<L::Error>> {
        if let Some(event) = self.take() {
            return Ok(Some(event));
        }
        let read = [OP_READ, 0, 0, 0];
        let mut reply = link.call(LABEL, read).map_err(Error::Link)?;
        if reply == [STATUS_NOT_SUBSCRIBED, 0, 0, 0] {
            let subscribe = [OP_SUBSCRIBE, self.bits, 0, 0];
            let answer = link
                .call_with_notification(LABEL, subscribe)
                .map_err(Error::Link)?;
            Self::events(answer)?;
            if answer != [STATUS_OK, 0, 0, 0] {
                return Err(Error::Malformed);
            }
            reply = link.call(LABEL, read).map_err(Error::Link)?;
        }
        self.held = Self::events(reply)?;
        Ok(self.take())
    }

    fn take(&mut self) -> Option<Event> {
        self.held.iter_mut().find_map(Option::take)
    }

    /// Les événements d'une réponse, tous vérifiés avant d'en rendre un.
    fn events<E>(reply: Words) -> Result<[Option<Event>; REPLY_EVENTS], Error<E>> {
        let [header, words @ ..] = reply;
        let [status, count, 0, 0, 0, 0, 0, 0] = header.to_le_bytes() else {
            return Err(Error::Malformed);
        };
        if u64::from(status) != STATUS_OK {
            return Err(if count == 0 && words == [0; REPLY_EVENTS] {
                Error::Refused(u64::from(status))
            } else {
                Error::Malformed
            });
        }
        let mut events = [None; REPLY_EVENTS];
        for (rank, (slot, word)) in events.iter_mut().zip(words).enumerate() {
            if rank < usize::from(count) {
                *slot = Some(Event::decode(word).ok_or(Error::Malformed)?);
            } else if word != 0 {
                return Err(Error::Malformed);
            }
        }
        if usize::from(count) > REPLY_EVENTS {
            return Err(Error::Malformed);
        }
        Ok(events)
    }
}
