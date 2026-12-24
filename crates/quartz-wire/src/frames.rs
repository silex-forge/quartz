//! Protocole des trames : une carte réseau Ethernet confiée à un seul
//! client.
//!
//! Les trames ne passent pas par les messages : le client confie une fois
//! au pilote une **fenêtre** de [`WINDOW_BYTES`] octets, une mémoire à lui
//! que le pilote projette. La trame à émettre est posée à
//! [`SEND_OFFSET`], la trame reçue est rendue à [`RECEIVE_OFFSET`].
//! Étiquette [`LABEL`], aucun octet joint :
//!
//! | Demande | Mots | Poignée | Réponse |
//! |---|---|---|---|
//! | décrire | [`OP_INFO`], 0, 0, 0 | — | état, adresse de la carte, drapeaux, 0 |
//! | confier la fenêtre | [`OP_ATTACH`], 0, 0, 0 | la mémoire | état, octets de la fenêtre, 0, 0 |
//! | émettre | [`OP_SEND`], octets, 0, 0 | — | état, 0, 0, 0 |
//! | recevoir | [`OP_RECEIVE`], 0, 0, 0 | — | état, octets (0 : rien), encore (0 ou 1), 0 |
//! | reprendre la fenêtre | [`OP_DETACH`], 0, 0, 0 | — | état, 0, 0, 0 |
//!
//! L'adresse tient dans les six octets bas du mot, petit-boutiste ; le
//! drapeau [`FLAG_LINK_UP`] dit le lien établi. Émettre n'attend pas la
//! carte : une file pleine répond [`STATUS_FULL`], et le client réessaie.
//! Recevoir rend au plus une trame et dit s'il en reste.
//!
//! Une carte Wi-Fi (drapeau [`FLAG_WIFI`]) sert aussi, au tenant de la
//! carte seulement :
//!
//! | Demande | Mots | Réponse |
//! |---|---|---|
//! | balayer | [`OP_SCAN`], 0, 0, 0 | état ([`STATUS_FULL`] : balayage en cours) |
//! | état du balayage | [`OP_SCAN_STATE`], 0, 0, 0 | état, fini (0 ou 1), réseaux, 0 |
//! | un réseau | [`OP_SCAN_RESULT`], indice, 0, 0 | état, octets rendus ([`crate::wifi::BSS_BYTES`] ou 0), 0, 0 |
//! | s'associer | [`OP_ASSOCIATE`], 0, 0, 0 | état ; le réseau est posé à [`SEND_OFFSET`] |
//! | état de l'association | [`OP_ASSOCIATION`], 0, 0, 0 | état, [`crate::wifi::Association`], 0, 0 |
//! | quitter | [`OP_DISASSOCIATE`], 0, 0, 0 | état |
//! | poser les clés | [`OP_KEYS`], 16, 16, indice du groupe (1 à 3) | état ; clé de la paire puis du groupe à [`SEND_OFFSET`] |
//! | éteindre la carte | [`OP_POWER_DOWN`], 0, 0, 0 | état, rendu une fois la carte éteinte |
//!
//! Éteindre la carte est permis à **tout** tenant du point d'appel, pas
//! seulement au client : le bureau la fait éteindre avant d'arrêter la
//! machine. Ensuite le pilote répond « en panne » à tout appel.
//!
//! Un réseau est rendu à [`RECEIVE_OFFSET`] sous la forme de
//! [`crate::wifi::Bss`]. Les trames d'une carte Wi-Fi restent des trames
//! Ethernet : le pilote les convertit, EAPOL compris.
//!
//! Le premier client qui confie une fenêtre tient la carte jusqu'à ce
//! qu'il la reprenne ou meure ([`Server::forget`]) ; tout autre est
//! refusé ([`STATUS_BUSY`]). Qui reçoit du manifeste le point d'appel du
//! pilote peut donc lire et écrire tout le trafic : le manifeste ne le
//! donne qu'au gestionnaire de réseau.
//!
//! Chaque côté tient l'autre pour hostile : le serveur ne rend une
//! [`Action`] d'émission ou de réception qu'au tenant de la carte et pour
//! une longueur possible ; le client refuse une réponse qui n'est pas
//! exactement celle du protocole.

use core::fmt;

use crate::discreet::Masked;

use crate::{Call, Words};

/// Étiquette du protocole : « QN », version 1.
pub const LABEL: u32 = 0x514E_0001;
/// Demande : adresse de la carte et état du lien.
pub const OP_INFO: u64 = 1;
/// Demande : confier la fenêtre (une poignée de mémoire jointe).
pub const OP_ATTACH: u64 = 2;
/// Demande : émettre la trame posée dans la fenêtre.
pub const OP_SEND: u64 = 3;
/// Demande : recevoir une trame dans la fenêtre.
pub const OP_RECEIVE: u64 = 4;
/// Demande : reprendre la fenêtre et rendre la carte.
pub const OP_DETACH: u64 = 5;
/// Demande (Wi-Fi) : lancer un balayage.
pub const OP_SCAN: u64 = 6;
/// Demande (Wi-Fi) : le balayage est-il fini, combien de réseaux.
pub const OP_SCAN_STATE: u64 = 7;
/// Demande (Wi-Fi) : le réseau d'indice donné du dernier balayage.
pub const OP_SCAN_RESULT: u64 = 8;
/// Demande (Wi-Fi) : s'associer au réseau posé dans la fenêtre.
pub const OP_ASSOCIATE: u64 = 9;
/// Demande (Wi-Fi) : l'état de l'association.
pub const OP_ASSOCIATION: u64 = 10;
/// Demande (Wi-Fi) : quitter le point d'accès et oublier les clés.
pub const OP_DISASSOCIATE: u64 = 11;
/// Demande (Wi-Fi) : poser les clés posées dans la fenêtre.
pub const OP_KEYS: u64 = 12;
/// Demande (Wi-Fi) : arrêter le DMA et éteindre la carte, avant l'arrêt de
/// la machine ; permise à tout tenant du point d'appel.
pub const OP_POWER_DOWN: u64 = 13;

/// Les mots de la demande [`OP_POWER_DOWN`], pour qui ne tient pas la
/// carte (pas besoin d'un [`Client`] ouvert).
#[must_use]
pub const fn power_down_request() -> Words {
    [OP_POWER_DOWN, 0, 0, 0]
}

/// État : demande servie.
pub const STATUS_OK: u64 = 0;
/// État : demande qui n'est pas exactement du protocole.
pub const STATUS_BAD_REQUEST: u64 = 1;
/// État : pas de fenêtre confiée par ce demandeur.
pub const STATUS_NO_WINDOW: u64 = 2;
/// État : la carte est tenue par un autre client.
pub const STATUS_BUSY: u64 = 3;
/// État : la file d'émission est pleine ; réessayer.
pub const STATUS_FULL: u64 = 4;
/// État : la carte a refusé ou ne répond plus.
pub const STATUS_DEVICE: u64 = 5;

/// Drapeau de la description : le lien est établi.
pub const FLAG_LINK_UP: u64 = 1;
/// Drapeau de la description : la carte est une carte Wi-Fi.
pub const FLAG_WIFI: u64 = 2;

/// Octets de la fenêtre : une page.
pub const WINDOW_BYTES: u64 = 4096;
/// Où le client pose la trame à émettre.
pub const SEND_OFFSET: u64 = 0;
/// Où le pilote rend la trame reçue.
pub const RECEIVE_OFFSET: u64 = 2048;
/// Octets d'une trame au moins : l'en-tête Ethernet.
pub const MIN_FRAME: u32 = 14;
/// Octets d'une trame au plus, sans somme de contrôle finale.
pub const MAX_FRAME: u32 = 1514;

const MAC_MASK: u64 = (1 << 48) - 1;

/// Ce que le service doit faire d'un appel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Répondre ces mots, sans rien faire d'autre. Une poignée jointe à
    /// l'appel est à fermer.
    Reply(Words),
    /// Prendre la poignée jointe pour fenêtre : défaire la fenêtre
    /// d'avant, projeter la nouvelle, puis répondre ce que rend
    /// [`Server::attached`].
    Attach {
        /// Le demandeur, à redonner à [`Server::attached`].
        caller: u64,
    },
    /// Émettre les `len` octets de la fenêtre à [`SEND_OFFSET`], puis
    /// répondre [`Server::sent`].
    Send {
        /// Octets de la trame, de [`MIN_FRAME`] à [`MAX_FRAME`].
        len: usize,
    },
    /// Copier la trame reçue suivante à [`RECEIVE_OFFSET`], s'il y en a
    /// une, puis répondre [`Server::received`].
    Receive,
    /// Défaire la fenêtre, puis répondre [`done`] (vrai).
    Detach,
    /// Lancer un balayage, puis répondre [`Server::scanning`].
    Scan,
    /// Répondre [`Server::scan_state`].
    ScanState,
    /// Copier le réseau `index` du dernier balayage à [`RECEIVE_OFFSET`],
    /// s'il existe, puis répondre [`Server::scan_result`].
    ScanResult {
        /// Indice du réseau.
        index: usize,
    },
    /// Lire le réseau à [`SEND_OFFSET`] ([`crate::wifi::Bss::decode`]),
    /// demander l'association, puis répondre [`done`] (faux : réseau mal
    /// formé ou demande impossible).
    Associate,
    /// Répondre [`Server::association`].
    Association,
    /// Quitter le point d'accès, oublier les clés, puis répondre [`done`].
    Disassociate,
    /// Lire à [`SEND_OFFSET`] la clé de la paire puis celle du groupe, les
    /// poser, puis répondre [`done`].
    Keys {
        /// Indice de la clé de groupe, de 1 à 3.
        group_index: u8,
    },
    /// Arrêter le DMA, éteindre la carte, puis répondre [`done`] ; ensuite
    /// « en panne » à tout appel.
    PowerDown,
}

/// Ce qu'est devenue une trame à émettre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    /// Confiée à la carte.
    Queued,
    /// File pleine : rien n'est parti.
    Full,
    /// La carte a refusé.
    Failed,
}

/// Les mots d'une réponse qui ne porte qu'un état.
#[must_use]
pub const fn status(status: u64) -> Words {
    [status, 0, 0, 0]
}

/// La réponse à une action accomplie : servie, ou refusée par la carte.
#[must_use]
pub const fn done(served: bool) -> Words {
    status(if served { STATUS_OK } else { STATUS_DEVICE })
}

fn frame_len(len: u64) -> Option<usize> {
    u32::try_from(len)
        .ok()
        .filter(|len| (MIN_FRAME..=MAX_FRAME).contains(len))
        .and_then(|len| usize::try_from(len).ok())
}

/// Le côté pilote : il décide de chaque appel, le service fait les
/// entrées-sorties et les appels au noyau.
pub struct Server {
    mac: [u8; 6],
    link_up: bool,
    wifi: bool,
    /// Le tenant de la carte, une fois sa fenêtre acceptée.
    owner: Option<u64>,
    /// Le demandeur d'une fenêtre en cours d'examen.
    pending: Option<u64>,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("mac", &Masked::of(self.mac))
            .field("link_up", &self.link_up)
            .field("wifi", &self.wifi)
            .field("owner", &self.owner)
            .field("pending", &self.pending)
            .finish()
    }
}

impl Server {
    /// Serveur de la carte d'adresse `mac`.
    #[must_use]
    pub const fn new(mac: [u8; 6], link_up: bool) -> Self {
        Self {
            mac,
            link_up,
            wifi: false,
            owner: None,
            pending: None,
        }
    }

    /// Serveur de la carte Wi-Fi d'adresse `mac`, lien tombé.
    #[must_use]
    pub const fn wifi(mac: [u8; 6]) -> Self {
        Self {
            mac,
            link_up: false,
            wifi: true,
            owner: None,
            pending: None,
        }
    }

    /// Le lien vient de s'établir ou de tomber.
    pub const fn set_link(&mut self, up: bool) {
        self.link_up = up;
    }

    fn owns(&self, caller: u64) -> bool {
        self.owner == Some(caller)
    }

    /// Ce qu'il faut faire de `call`.
    pub fn decide(&mut self, call: &Call) -> Action {
        if call.label != LABEL || call.bytes != 0 {
            return Action::Reply(status(STATUS_BAD_REQUEST));
        }
        match (call.words, call.handles) {
            ([OP_INFO, 0, 0, 0], 0) => {
                let [a, b, c, d, e, f] = self.mac;
                let mac = u64::from_le_bytes([a, b, c, d, e, f, 0, 0]);
                let link = if self.link_up { FLAG_LINK_UP } else { 0 };
                let flags = link | if self.wifi { FLAG_WIFI } else { 0 };
                Action::Reply([STATUS_OK, mac, flags, 0])
            }
            ([OP_ATTACH, 0, 0, 0], 1) => match self.owner {
                Some(owner) if owner != call.caller => Action::Reply(status(STATUS_BUSY)),
                _ => {
                    // Libre jusqu'à `attached` : une fenêtre refusée ne
                    // laisse pas l'ancienne.
                    self.owner = None;
                    self.pending = Some(call.caller);
                    Action::Attach {
                        caller: call.caller,
                    }
                }
            },
            ([OP_SCAN..=OP_POWER_DOWN, ..], 0) if !self.wifi => {
                Action::Reply(status(STATUS_BAD_REQUEST))
            }
            ([OP_POWER_DOWN, 0, 0, 0], 0) => Action::PowerDown,
            ([OP_SEND | OP_RECEIVE | OP_DETACH | OP_SCAN..=OP_KEYS, ..], 0)
                if !self.owns(call.caller) =>
            {
                Action::Reply(status(STATUS_NO_WINDOW))
            }
            ([OP_SCAN, 0, 0, 0], 0) => Action::Scan,
            ([OP_SCAN_STATE, 0, 0, 0], 0) => Action::ScanState,
            ([OP_SCAN_RESULT, index, 0, 0], 0) => match usize::try_from(index) {
                Ok(index) => Action::ScanResult { index },
                Err(_) => Action::Reply(status(STATUS_BAD_REQUEST)),
            },
            ([OP_ASSOCIATE, 0, 0, 0], 0) => Action::Associate,
            ([OP_ASSOCIATION, 0, 0, 0], 0) => Action::Association,
            ([OP_DISASSOCIATE, 0, 0, 0], 0) => Action::Disassociate,
            (
                [
                    OP_KEYS,
                    crate::wifi::CCMP_KEY_BYTES,
                    crate::wifi::CCMP_KEY_BYTES,
                    index @ 1..=3,
                ],
                0,
            ) => Action::Keys {
                group_index: u8::try_from(index).unwrap_or(1),
            },
            ([OP_SEND, len, 0, 0], 0) => match frame_len(len) {
                Some(len) => Action::Send { len },
                None => Action::Reply(status(STATUS_BAD_REQUEST)),
            },
            ([OP_RECEIVE, 0, 0, 0], 0) => Action::Receive,
            ([OP_DETACH, 0, 0, 0], 0) => {
                self.owner = None;
                Action::Detach
            }
            _ => Action::Reply(status(STATUS_BAD_REQUEST)),
        }
    }

    /// Le tenant de la carte est mort sans la rendre : elle est libre. Le
    /// service a déjà défait la projection et fermé la poignée.
    pub const fn forget(&mut self) {
        self.owner = None;
        self.pending = None;
    }

    /// La réponse à [`Action::Attach`] : la mémoire reçue fait `bytes`
    /// octets (0 : ce n'est pas une mémoire, ou elle ne se projette pas).
    /// Si l'état rendu n'est pas [`STATUS_OK`], le service défait ce qu'il
    /// a projeté et ferme la poignée.
    pub fn attached(&mut self, caller: u64, bytes: u64) -> Words {
        let asked = self.pending.take() == Some(caller);
        if bytes == WINDOW_BYTES && asked {
            self.owner = Some(caller);
            [STATUS_OK, bytes, 0, 0]
        } else {
            status(STATUS_BAD_REQUEST)
        }
    }

    /// La réponse à [`Action::Send`].
    #[must_use]
    pub const fn sent(sent: Sent) -> Words {
        status(match sent {
            Sent::Queued => STATUS_OK,
            Sent::Full => STATUS_FULL,
            Sent::Failed => STATUS_DEVICE,
        })
    }

    /// La réponse à [`Action::Scan`] : lancé, ou un balayage déjà en
    /// cours ([`STATUS_FULL`]).
    #[must_use]
    pub const fn scanning(started: bool) -> Words {
        status(if started { STATUS_OK } else { STATUS_FULL })
    }

    /// La réponse à [`Action::ScanState`] : le nombre de réseaux du
    /// dernier balayage fini ([`crate::wifi::NETWORKS_MAX`] au plus, le
    /// reste n'est pas annoncé), `None` tant qu'aucun n'est fini.
    #[must_use]
    pub fn scan_state(found: Option<usize>) -> Words {
        let found = found.map(|found| found.min(crate::wifi::NETWORKS_MAX));
        match found.and_then(|found| u64::try_from(found).ok()) {
            Some(found) => [STATUS_OK, 1, found, 0],
            None => status(STATUS_OK),
        }
    }

    /// La réponse à [`Action::ScanResult`] : un réseau copié ou non.
    #[must_use]
    pub const fn scan_result(copied: bool) -> Words {
        if copied {
            [STATUS_OK, crate::wifi::BSS_BYTES as u64, 0, 0]
        } else {
            status(STATUS_OK)
        }
    }

    /// La réponse à [`Action::Association`].
    #[must_use]
    pub const fn association(state: crate::wifi::Association) -> Words {
        [STATUS_OK, state as u64, 0, 0]
    }

    /// La réponse à [`Action::Receive`] : la longueur de la trame copiée
    /// (aucune : `None`) et s'il en reste.
    #[must_use]
    pub fn received(len: Option<usize>, more: bool) -> Words {
        match len.and_then(|len| u64::try_from(len).ok()) {
            Some(len) => [STATUS_OK, len, u64::from(more), 0],
            None => status(STATUS_OK),
        }
    }
}

/// Ce que le client sait faire de son point d'appel vers le pilote.
pub trait Link {
    /// Échec d'un appel au noyau.
    type Error;

    /// `call` vers le pilote avec l'étiquette de protocole `label` et ces
    /// mots, sans octet ; si `window` est donnée, un double de cette
    /// poignée de mémoire est joint (droits de lecture, d'écriture et de
    /// projection), que le pilote garde. Rend les mots de la réponse.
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

fn refusal<E>(reply: Words) -> Error<E> {
    match reply {
        [status @ 1..=0xFF, 0, 0, 0] => Error::Refused(status),
        _ => Error::Malformed,
    }
}

/// Le côté client : une carte décrite, une fenêtre confiée.
pub struct Client {
    mac: [u8; 6],
    link_up: bool,
    wifi: bool,
    attached: bool,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("mac", &Masked::of(self.mac))
            .field("link_up", &self.link_up)
            .field("wifi", &self.wifi)
            .field("attached", &self.attached)
            .finish()
    }
}

impl Client {
    /// Demande au pilote de décrire sa carte.
    ///
    /// # Errors
    ///
    /// [`Error`] ; une description impossible est [`Error::Malformed`].
    pub fn open<L: Link>(link: &mut L) -> Result<Self, Error<L::Error>> {
        let reply = link
            .call(LABEL, [OP_INFO, 0, 0, 0], None)
            .map_err(Error::Link)?;
        let [STATUS_OK, mac, flags, 0] = reply else {
            return Err(refusal(reply));
        };
        if mac & !MAC_MASK != 0 || flags & !(FLAG_LINK_UP | FLAG_WIFI) != 0 {
            return Err(Error::Malformed);
        }
        let [a, b, c, d, e, f, ..] = mac.to_le_bytes();
        Ok(Self {
            mac: [a, b, c, d, e, f],
            link_up: flags & FLAG_LINK_UP != 0,
            wifi: flags & FLAG_WIFI != 0,
            attached: false,
        })
    }

    /// Adresse de la carte.
    #[must_use]
    pub const fn mac(&self) -> [u8; 6] {
        self.mac
    }

    /// La carte est-elle une carte Wi-Fi ?
    #[must_use]
    pub const fn is_wifi(&self) -> bool {
        self.wifi
    }

    /// Le lien était-il établi à la description ?
    #[must_use]
    pub const fn link_up(&self) -> bool {
        self.link_up
    }

    /// Confie au pilote la mémoire `handle`, de `bytes` octets
    /// ([`WINDOW_BYTES`]).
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
        self.attached = false;
        if bytes != WINDOW_BYTES {
            return Err(Error::Invalid(STATUS_BAD_REQUEST));
        }
        let reply = link
            .call(LABEL, [OP_ATTACH, 0, 0, 0], Some(handle))
            .map_err(Error::Link)?;
        match reply {
            [STATUS_OK, WINDOW_BYTES, 0, 0] => {
                self.attached = true;
                Ok(())
            }
            [STATUS_OK, ..] => Err(Error::Malformed),
            _ => Err(refusal(reply)),
        }
    }

    fn window<E>(&self) -> Result<(), Error<E>> {
        if self.attached {
            Ok(())
        } else {
            Err(Error::Invalid(STATUS_NO_WINDOW))
        }
    }

    /// Émet les `len` octets posés à [`SEND_OFFSET`] de la fenêtre. `false`
    /// : file pleine, rien n'est parti.
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn send<L: Link>(&mut self, link: &mut L, len: u64) -> Result<bool, Error<L::Error>> {
        self.window()?;
        if frame_len(len).is_none() {
            return Err(Error::Invalid(STATUS_BAD_REQUEST));
        }
        let reply = link
            .call(LABEL, [OP_SEND, len, 0, 0], None)
            .map_err(Error::Link)?;
        match reply {
            [STATUS_OK, 0, 0, 0] => Ok(true),
            [STATUS_FULL, 0, 0, 0] => Ok(false),
            _ => Err(refusal(reply)),
        }
    }

    /// Reçoit une trame à [`RECEIVE_OFFSET`] de la fenêtre : sa longueur
    /// et s'il en reste ; `None` s'il n'y avait rien.
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn receive<L: Link>(
        &mut self,
        link: &mut L,
    ) -> Result<Option<(usize, bool)>, Error<L::Error>> {
        self.window()?;
        let reply = link
            .call(LABEL, [OP_RECEIVE, 0, 0, 0], None)
            .map_err(Error::Link)?;
        match reply {
            [STATUS_OK, 0, 0, 0] => Ok(None),
            [STATUS_OK, len, more @ (0 | 1), 0] => match frame_len(len) {
                Some(len) => Ok(Some((len, more == 1))),
                None => Err(Error::Malformed),
            },
            _ => Err(refusal(reply)),
        }
    }

    /// Reprend la fenêtre et rend la carte.
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn detach<L: Link>(&mut self, link: &mut L) -> Result<(), Error<L::Error>> {
        self.window()?;
        self.attached = false;
        let reply = link
            .call(LABEL, [OP_DETACH, 0, 0, 0], None)
            .map_err(Error::Link)?;
        match reply {
            [STATUS_OK, 0, 0, 0] => Ok(()),
            _ => Err(refusal(reply)),
        }
    }

    fn wifi_window<E>(&self) -> Result<(), Error<E>> {
        self.window()?;
        if self.wifi {
            Ok(())
        } else {
            Err(Error::Invalid(STATUS_BAD_REQUEST))
        }
    }

    fn wifi_call<L: Link>(&mut self, link: &mut L, words: Words) -> Result<Words, Error<L::Error>> {
        self.wifi_window()?;
        link.call(LABEL, words, None).map_err(Error::Link)
    }

    /// Lance un balayage ; `false` : un balayage est déjà en cours.
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn scan<L: Link>(&mut self, link: &mut L) -> Result<bool, Error<L::Error>> {
        match self.wifi_call(link, [OP_SCAN, 0, 0, 0])? {
            [STATUS_OK, 0, 0, 0] => Ok(true),
            [STATUS_FULL, 0, 0, 0] => Ok(false),
            reply => Err(refusal(reply)),
        }
    }

    /// Le nombre de réseaux du dernier balayage fini,
    /// [`crate::wifi::NETWORKS_MAX`] au plus ; `None` tant qu'aucun n'est
    /// fini.
    ///
    /// # Errors
    ///
    /// [`Error`] ; un nombre au-delà de la borne est [`Error::Malformed`].
    pub fn scan_state<L: Link>(&mut self, link: &mut L) -> Result<Option<usize>, Error<L::Error>> {
        match self.wifi_call(link, [OP_SCAN_STATE, 0, 0, 0])? {
            [STATUS_OK, 0, 0, 0] => Ok(None),
            [STATUS_OK, 1, found, 0] => usize::try_from(found)
                .ok()
                .filter(|found| *found <= crate::wifi::NETWORKS_MAX)
                .map(Some)
                .ok_or(Error::Malformed),
            reply => Err(refusal(reply)),
        }
    }

    /// Fait copier le réseau `index` (moins de
    /// [`crate::wifi::NETWORKS_MAX`]) à [`RECEIVE_OFFSET`] ; `false` s'il
    /// n'existe pas.
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn scan_result<L: Link>(
        &mut self,
        link: &mut L,
        index: usize,
    ) -> Result<bool, Error<L::Error>> {
        let index = u64::try_from(index)
            .ok()
            .filter(|_| index < crate::wifi::NETWORKS_MAX)
            .ok_or(Error::Invalid(STATUS_BAD_REQUEST))?;
        match self.wifi_call(link, [OP_SCAN_RESULT, index, 0, 0])? {
            [STATUS_OK, 0, 0, 0] => Ok(false),
            [STATUS_OK, bytes, 0, 0] if bytes == crate::wifi::BSS_BYTES as u64 => Ok(true),
            reply => Err(refusal(reply)),
        }
    }

    /// Demande l'association au réseau posé à [`SEND_OFFSET`].
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn associate<L: Link>(&mut self, link: &mut L) -> Result<(), Error<L::Error>> {
        match self.wifi_call(link, [OP_ASSOCIATE, 0, 0, 0])? {
            [STATUS_OK, 0, 0, 0] => Ok(()),
            reply => Err(refusal(reply)),
        }
    }

    /// L'état de l'association.
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn association<L: Link>(
        &mut self,
        link: &mut L,
    ) -> Result<crate::wifi::Association, Error<L::Error>> {
        match self.wifi_call(link, [OP_ASSOCIATION, 0, 0, 0])? {
            [STATUS_OK, state, 0, 0] => {
                crate::wifi::Association::from_code(state).ok_or(Error::Malformed)
            }
            reply => Err(refusal(reply)),
        }
    }

    /// Quitte le point d'accès.
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn disassociate<L: Link>(&mut self, link: &mut L) -> Result<(), Error<L::Error>> {
        match self.wifi_call(link, [OP_DISASSOCIATE, 0, 0, 0])? {
            [STATUS_OK, 0, 0, 0] => Ok(()),
            reply => Err(refusal(reply)),
        }
    }

    /// Pose les clés CCMP posées à [`SEND_OFFSET`] : la clé de la paire
    /// puis celle du groupe d'indice `group_index` (1 à 3).
    ///
    /// # Errors
    ///
    /// [`Error`].
    pub fn install_keys<L: Link>(
        &mut self,
        link: &mut L,
        group_index: u8,
    ) -> Result<(), Error<L::Error>> {
        if !(1..=3).contains(&group_index) {
            return Err(Error::Invalid(STATUS_BAD_REQUEST));
        }
        let key = crate::wifi::CCMP_KEY_BYTES;
        match self.wifi_call(link, [OP_KEYS, key, key, u64::from(group_index)])? {
            [STATUS_OK, 0, 0, 0] => Ok(()),
            reply => Err(refusal(reply)),
        }
    }
}
