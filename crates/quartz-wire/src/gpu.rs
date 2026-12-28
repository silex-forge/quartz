//! Protocole de la carte graphique : le pilote montre l'image que le
//! compositeur compose et tient le curseur.
//!
//! Un seul client, le compositeur : le premier qui prend l'image de
//! balayage, reconnu par l'étiquette de sa poignée d'appel. Les messages
//! ont l'étiquette [`LABEL`], quatre mots, ni octet ni poignée à
//! l'aller :
//!
//! | Demande | Mots | Réponse |
//! |---|---|---|
//! | bonjour | [`OP_HELLO`], 0, 0, 0 | état, définition, capacités, génération |
//! | prendre l'image | [`OP_ACQUIRE`], 0, 0, 0 | état, définition, pas et format, génération ; **une poignée** |
//! | zones abîmées | [`OP_DAMAGE`], trois rectangles | état |
//! | présenter | [`OP_PRESENT`], trois rectangles | état, rectangles et pixels transférés, 0 |
//! | montrer un blob | [`OP_SHOW_BLOB`], ressource, deux rectangles | état, rectangles et pixels, 0 |
//! | image du curseur | [`OP_CURSOR_IMAGE`], 0, 0, 0 | état, côtés, pas, 0 ; **une poignée** |
//! | forme du curseur | [`OP_CURSOR_SET`], point actif, 0, 0 | état |
//! | place du curseur | [`OP_CURSOR_MOVE`], colonne et ligne, 0, 0 | état |
//! | cacher le curseur | [`OP_CURSOR_HIDE`], 0, 0, 0 | état |
//!
//! **L'image de balayage** est une mémoire du pilote, épinglée pour la
//! carte, de `largeur × hauteur × 4` octets au moins ; pas = largeur × 4,
//! pixels `0xFFRRGGBB` petit-boutistes : une surface de Jaspe. Le
//! compositeur reçoit une poignée réduite à lire, écrire et projeter ; il
//! n'en connaît jamais l'adresse physique. Il y compose puis présente les
//! zones qu'il a changées : au plus [`RECTS_PER_CALL`] par message, les
//! zones abîmées s'accumulent jusqu'à la présentation, que le pilote rend
//! une fois les pixels à l'écran (réponse de la carte vérifiée). Les zones
//! sont rognées à l'écran, fusionnées au-delà de seize : aucune n'est une
//! erreur. Seules ces zones sont transférées ; la réponse dit combien de
//! pixels.
//!
//! **Un blob du moteur de rendu** se montre à la place de l'image de
//! balayage ([`OP_SHOW_BLOB`]) : le moteur l'a offert
//! (`accel::OP_BLOB_OFFER`) et a dit son numéro au compositeur. L'image
//! offerte a la définition de l'écran, sinon [`STATUS_NO_BLOB`]. La carte la
//! copie dans l'image du pilote, sans qu'un pixel passe par le processeur :
//! l'écran ne change qu'à une présentation, quoi que le moteur écrive
//! ensuite dans son blob. Les rectangles disent ce qui a changé depuis
//! l'image montrée ; aucun : tout.
//!
//! **Deux refus, deux conduites.** [`STATUS_BLOB_TAKEN`] : le moteur a repris
//! cette image pour la réécrire. L'écran n'a pas changé et porte toujours sa
//! dernière image : le compositeur ne présente **pas** la sienne, il montre
//! l'image suivante du moteur. [`STATUS_NO_BLOB`] : l'offre est finie, l'écran
//! est noir ou va l'être : le compositeur revient à l'image de balayage.
//! **Avant d'y revenir, il la recompose en entier** : pendant que le moteur
//! dessinait, ses pages n'ont pas suivi, et peuvent dater d'avant un
//! verrouillage. Une image qu'il a rendue au moteur ne se redemande pas.
//!
//! **Le retour à l'image de balayage est toujours demandé** : une
//! présentation ordinaire ([`OP_PRESENT`], même sans zone) la ramène
//! entière. Quand l'offre finit d'elle-même (moteur mort, session fermée),
//! l'écran passe à une image **neutre**, noire, du pilote : lui ne sait pas
//! si les pages du compositeur sont à jour, et elles peuvent porter ce
//! qu'un écran verrouillé cachait. Le compositeur l'apprend par
//! [`STATUS_NO_BLOB`] à la présentation suivante, ou par le moteur qui ne
//! lui répond plus, recompose tout et présente.
//!
//! **Le curseur appartient au pilote** : une image de 64 × 64 pixels
//! `0xAARRGGBB` que le compositeur remplit, puis forme, place, cache. Le
//! déplacer ne compose rien et ne touche pas l'image de balayage.
//!
//! **La génération** change quand l'image change (nouvelle définition) :
//! le compositeur qui présente sur une image périmée reçoit
//! [`STATUS_STALE`] et reprend l'image. Un pilote relancé ne connaît plus
//! personne : [`STATUS_NOT_HELD`], le compositeur reprend l'image et
//! présente tout l'écran.
//!
//! Chaque côté tient l'autre pour hostile : le pilote n'accepte qu'une
//! demande exacte ; le client vérifie chaque mot et la taille réelle de la
//! mémoire reçue.

use quartz_fb::RawRect;

pub use crate::screen::{Granted, Link};
use crate::{Call, Words};

/// Étiquette du protocole : « QG », version 1.
pub const LABEL: u32 = 0x5147_0001;
/// Demande : ce que le pilote offre.
pub const OP_HELLO: u64 = 1;
/// Demande : prendre l'image de balayage.
pub const OP_ACQUIRE: u64 = 2;
/// Demande : ajouter des zones abîmées.
pub const OP_DAMAGE: u64 = 3;
/// Demande : ajouter des zones et présenter.
pub const OP_PRESENT: u64 = 4;
/// Demande : prendre l'image du curseur.
pub const OP_CURSOR_IMAGE: u64 = 5;
/// Demande : prendre la forme du curseur et le montrer.
pub const OP_CURSOR_SET: u64 = 6;
/// Demande : placer le curseur.
pub const OP_CURSOR_MOVE: u64 = 7;
/// Demande : cacher le curseur.
pub const OP_CURSOR_HIDE: u64 = 8;
/// Demande : montrer un blob offert par le moteur de rendu.
pub const OP_SHOW_BLOB: u64 = 9;

/// Capacité : une image de balayage.
pub const CAP_SCANOUT: u64 = 1;
/// Capacité : un curseur matériel.
pub const CAP_CURSOR: u64 = 2;

/// État : demande servie.
pub const STATUS_OK: u64 = 0;
/// État : demande qui n'est pas exactement du protocole.
pub const STATUS_BAD_REQUEST: u64 = 1;
/// État : pas de carte, ou la carte a refusé.
pub const STATUS_DEVICE: u64 = 2;
/// État : l'image est confiée à un autre.
pub const STATUS_BUSY: u64 = 3;
/// État : l'image a changé, la reprendre.
pub const STATUS_STALE: u64 = 4;
/// État : l'appelant ne tient pas l'image (pilote relancé) : la prendre.
pub const STATUS_NOT_HELD: u64 = 5;
/// État : l'écran n'est pas à cet appelant (le moteur de rendu, à qui le
/// pilote ne sert que l'accélération).
pub const STATUS_DENIED: u64 = 6;
/// État : aucune image offerte de ce numéro et de cette définition ; l'écran
/// n'a pas changé.
pub const STATUS_NO_BLOB: u64 = 7;
/// Le moteur de rendu a repris cette image pour la réécrire : l'écran n'a pas
/// changé, montrer la suivante. Ne pas revenir à l'image de balayage.
pub const STATUS_BLOB_TAKEN: u64 = 8;
/// **Écran perdu** : le retour à l'écran du micrologiciel n'est pas confirmé.
/// La carte montre peut-être encore une image du pilote, et rien de ce que le
/// compositeur dessinerait ne se verrait : il verrouille et ne prend aucune
/// saisie. À redemander par [`OP_HELLO`] : une autre réponse dit que le retour
/// est confirmé. Le pilote ne prévient pas : seul qui l'interroge
/// régulièrement l'apprend, bureau immobile compris.
pub const STATUS_LOST: u64 = 9;

/// Rectangles d'un message, au plus.
pub const RECTS_PER_CALL: usize = 3;
/// Côté de l'image du curseur.
pub const CURSOR_SIDE: u32 = 64;
/// Largeur ou hauteur d'une définition, au plus.
pub const MAX_DIM: u32 = 16_384;
/// Format sur le fil : `0xFFRRGGBB` petit-boutiste (octets bleu, vert,
/// rouge, ignoré).
const FORMAT_XRGB: u32 = 0;

/// Deux mots de 32 bits dans un mot de 64, le premier en bas.
const fn pack(low: u32, high: u32) -> u64 {
    let [a, b, c, d] = low.to_le_bytes();
    let [e, f, g, h] = high.to_le_bytes();
    u64::from_le_bytes([a, b, c, d, e, f, g, h])
}

pub(crate) const fn unpack(word: u64) -> (u32, u32) {
    let [a, b, c, d, e, f, g, h] = word.to_le_bytes();
    (
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
    )
}

/// Un rectangle sur le fil : quatre coordonnées de 16 bits, ramenées à
/// `0..=MAX_DIM`. Un rectangle vide (ou inversé) devient 0 : aucun.
#[must_use]
pub fn pack_rect(rect: RawRect) -> u64 {
    let fit = |value: i32| u16::try_from(value.clamp(0, 16_384)).unwrap_or(0);
    let (x0, y0, x1, y1) = (fit(rect.x0), fit(rect.y0), fit(rect.x1), fit(rect.y1));
    if x0 >= x1 || y0 >= y1 {
        return 0;
    }
    let [a, b] = x0.to_le_bytes();
    let [c, d] = y0.to_le_bytes();
    let [e, f] = x1.to_le_bytes();
    let [g, h] = y1.to_le_bytes();
    u64::from_le_bytes([a, b, c, d, e, f, g, h])
}

/// Le rectangle d'un mot ; 0 : aucun.
#[must_use]
pub fn unpack_rect(word: u64) -> Option<RawRect> {
    if word == 0 {
        return None;
    }
    let [a, b, c, d, e, f, g, h] = word.to_le_bytes();
    Some(RawRect {
        x0: i32::from(u16::from_le_bytes([a, b])),
        y0: i32::from(u16::from_le_bytes([c, d])),
        x1: i32::from(u16::from_le_bytes([e, f])),
        y1: i32::from(u16::from_le_bytes([g, h])),
    })
}

/// Les rectangles d'un message : trois au plus, absents à `None`.
pub type Rects = [Option<RawRect>; RECTS_PER_CALL];

/// Ce que le pilote fait d'un appel décidé par [`Server::decide`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Répondre ces mots, sans poignée.
    Reply(Words),
    /// Répondre ces mots avec la mémoire de l'image de balayage, réduite à
    /// lire, écrire et projeter.
    GrantScanout(Words),
    /// Répondre ces mots avec la mémoire de l'image du curseur, réduite de
    /// même.
    GrantCursor(Words),
    /// Ajouter ces zones, puis répondre [`Server::ok`].
    Damage(Rects),
    /// Ajouter ces zones, présenter, puis répondre
    /// [`Server::presented`].
    Present(Rects),
    /// Montrer cette image offerte par le moteur de rendu, changée dans ces
    /// zones (aucune : partout), puis répondre [`Server::presented`].
    ShowBlob {
        /// La ressource, non nulle.
        resource: u32,
        /// Les zones.
        rects: Rects,
    },
    /// Prendre la forme de l'image du curseur, point actif `(hot_x,
    /// hot_y)` (chacun sous [`CURSOR_SIDE`]), et le montrer.
    CursorSet {
        /// Point actif, colonne.
        hot_x: u32,
        /// Point actif, ligne.
        hot_y: u32,
    },
    /// Placer le curseur (à ramener dans l'écran).
    CursorMove {
        /// Colonne.
        x: i32,
        /// Ligne.
        y: i32,
    },
    /// Cacher le curseur.
    CursorHide,
}

/// Côté pilote : la définition offerte et celui qui tient l'image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    mode: Option<(u32, u32)>,
    caps: u64,
    holder: Option<u64>,
    generation: u64,
    /// Génération de l'image que tient le détenteur.
    held: Option<u64>,
    lost: bool,
}

/// Mots d'un refus.
#[must_use]
pub const fn status(status: u64) -> Words {
    [status, 0, 0, 0]
}

impl Server {
    /// Le pilote d'une carte de définition `mode` et de capacités `caps` ;
    /// `None` : pas de carte.
    #[must_use]
    pub const fn new(mode: Option<(u32, u32)>, caps: u64) -> Self {
        Self {
            mode,
            caps,
            holder: None,
            generation: 1,
            held: None,
            lost: false,
        }
    }

    /// Le même, dont la génération part de `generation` : un pilote
    /// relancé en tire une neuve (son horloge), et le compositeur voit
    /// qu'il doit reprendre l'image.
    #[must_use]
    pub const fn starting_at(mut self, generation: u64) -> Self {
        self.generation = generation;
        self
    }

    /// Étiquette de celui qui tient l'image.
    #[must_use]
    pub const fn holder(&self) -> Option<u64> {
        self.holder
    }

    /// Génération de l'image.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// L'image change de définition (ou disparaît) : la génération avance,
    /// l'image tenue est périmée.
    pub const fn set_mode(&mut self, mode: Option<(u32, u32)>) {
        self.mode = mode;
        self.generation = self.generation.wrapping_add(1);
    }

    /// L'écran est perdu, ou ne l'est plus : perdu, toute demande bien formée
    /// ou non reçoit [`STATUS_LOST`].
    pub const fn set_lost(&mut self, lost: bool) {
        self.lost = lost;
    }

    /// Le détenteur est mort : la place est libre.
    pub const fn forget(&mut self) {
        self.holder = None;
        self.held = None;
    }

    /// Mots d'une demande servie, sans donnée.
    #[must_use]
    pub const fn ok() -> Words {
        status(STATUS_OK)
    }

    /// Mots d'une présentation faite : `rects` rectangles, `pixels` pixels
    /// transférés.
    #[must_use]
    pub const fn presented(rects: u64, pixels: u64) -> Words {
        [STATUS_OK, rects, pixels, 0]
    }

    /// Décide d'un appel.
    pub fn decide(&mut self, call: &Call) -> Action {
        let refuse = |code| Action::Reply(status(code));
        if self.lost {
            return refuse(STATUS_LOST);
        }
        if call.label != LABEL || call.bytes != 0 || call.handles != 0 {
            return refuse(STATUS_BAD_REQUEST);
        }
        let [op, a, b, c] = call.words;
        let empty = a == 0 && b == 0 && c == 0;
        match op {
            OP_HELLO if empty => {
                let size = self.mode.map_or(0, |(width, height)| pack(width, height));
                let caps = if self.mode.is_some() { self.caps } else { 0 };
                Action::Reply([STATUS_OK, size, caps, self.generation])
            }
            OP_ACQUIRE if empty => {
                let Some((width, height)) = self.mode else {
                    return refuse(STATUS_DEVICE);
                };
                if *self.holder.get_or_insert(call.caller) != call.caller {
                    return refuse(STATUS_BUSY);
                }
                self.held = Some(self.generation);
                Action::GrantScanout([
                    STATUS_OK,
                    pack(width, height),
                    pack(width.saturating_mul(4), FORMAT_XRGB),
                    self.generation,
                ])
            }
            OP_DAMAGE | OP_PRESENT | OP_SHOW_BLOB | OP_CURSOR_IMAGE | OP_CURSOR_SET
            | OP_CURSOR_MOVE | OP_CURSOR_HIDE => self.held_call(call),
            _ => refuse(STATUS_BAD_REQUEST),
        }
    }

    /// Une demande réservée au détenteur d'une image à jour.
    fn held_call(&self, call: &Call) -> Action {
        let refuse = |code| Action::Reply(status(code));
        let [op, a, b, c] = call.words;
        if self.mode.is_none() {
            return refuse(STATUS_DEVICE);
        }
        if self.holder != Some(call.caller) || self.held.is_none() {
            return refuse(STATUS_NOT_HELD);
        }
        if self.held != Some(self.generation) {
            return refuse(STATUS_STALE);
        }
        let curs = self.caps & CAP_CURSOR != 0;
        let sound = |rects: &Rects| {
            rects
                .iter()
                .flatten()
                .all(|rect| rect.x0 < rect.x1 && rect.y0 < rect.y1)
        };
        match op {
            OP_SHOW_BLOB => {
                let rects = [unpack_rect(b), unpack_rect(c), None];
                match u32::try_from(a) {
                    Ok(resource) if resource != 0 && sound(&rects) => {
                        Action::ShowBlob { resource, rects }
                    }
                    _ => refuse(STATUS_BAD_REQUEST),
                }
            }
            OP_DAMAGE | OP_PRESENT => {
                let rects = [unpack_rect(a), unpack_rect(b), unpack_rect(c)];
                if !sound(&rects) {
                    return refuse(STATUS_BAD_REQUEST);
                }
                if op == OP_DAMAGE {
                    Action::Damage(rects)
                } else {
                    Action::Present(rects)
                }
            }
            OP_CURSOR_IMAGE if curs && a == 0 && b == 0 && c == 0 => Action::GrantCursor([
                STATUS_OK,
                pack(CURSOR_SIDE, CURSOR_SIDE),
                pack(CURSOR_SIDE.saturating_mul(4), FORMAT_XRGB),
                0,
            ]),
            OP_CURSOR_SET if curs && b == 0 && c == 0 => {
                let (hot_x, hot_y) = unpack(a);
                if hot_x >= CURSOR_SIDE || hot_y >= CURSOR_SIDE {
                    return refuse(STATUS_BAD_REQUEST);
                }
                Action::CursorSet { hot_x, hot_y }
            }
            OP_CURSOR_MOVE if curs && b == 0 && c == 0 => {
                let (x, y) = unpack(a);
                Action::CursorMove {
                    x: i32::from_le_bytes(x.to_le_bytes()),
                    y: i32::from_le_bytes(y.to_le_bytes()),
                }
            }
            OP_CURSOR_HIDE if curs && a == 0 && b == 0 && c == 0 => Action::CursorHide,
            _ => refuse(STATUS_BAD_REQUEST),
        }
    }
}

/// Pourquoi le client n'a pas ce qu'il demande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// L'appel au noyau a échoué.
    Link(E),
    /// Le pilote refuse, avec cet état.
    Refused(u64),
    /// La réponse n'est pas du protocole, ou la mémoire reçue ne tient pas
    /// ce qu'elle annonce.
    Malformed,
}

/// Ce que le pilote offre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hello {
    /// Largeur, 0 sans carte.
    pub width: u32,
    /// Hauteur, 0 sans carte.
    pub height: u32,
    /// Capacités ([`CAP_SCANOUT`], [`CAP_CURSOR`]).
    pub caps: u64,
    /// Génération de l'image.
    pub generation: u64,
}

/// L'image de balayage confiée au client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scanout {
    /// Largeur.
    pub width: u32,
    /// Hauteur.
    pub height: u32,
    /// Pas, largeur × 4.
    pub stride: u32,
    /// Génération.
    pub generation: u64,
    /// Poignée de la mémoire, à projeter.
    pub handle: u64,
    /// Octets de la mémoire, lus au noyau : au moins pas × hauteur.
    pub bytes: u64,
}

/// L'image du curseur confiée au client : 64 × 64 pixels `0xAARRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorImage {
    /// Poignée de la mémoire, à projeter.
    pub handle: u64,
    /// Octets de la mémoire, au moins 64 × 64 × 4.
    pub bytes: u64,
}

/// Une présentation faite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Presented {
    /// Rectangles transférés.
    pub rects: u64,
    /// Pixels transférés.
    pub pixels: u64,
}

/// Un appel sans poignée attendue : une poignée reçue quand même est
/// rendue et la réponse refusée.
fn plain<L: Link>(link: &mut L, words: Words) -> Result<Words, Error<L::Error>> {
    let (reply, granted) = link.call_for_handle(LABEL, words).map_err(Error::Link)?;
    if let Some(granted) = granted {
        link.discard(granted.handle);
        return Err(Error::Malformed);
    }
    let [state, a, b, c] = reply;
    if state != STATUS_OK {
        return Err(if a | b | c == 0 {
            Error::Refused(state)
        } else {
            Error::Malformed
        });
    }
    Ok(reply)
}

/// Un appel qui rend une mémoire : la poignée est rendue si la réponse ou
/// la mémoire est refusée.
fn granted<L: Link>(
    link: &mut L,
    op: u64,
    check: impl FnOnce(Words, Granted) -> Option<()>,
) -> Result<(Words, Granted), Error<L::Error>> {
    let (reply, granted) = link
        .call_for_handle(LABEL, [op, 0, 0, 0])
        .map_err(Error::Link)?;
    let [state, a, b, c] = reply;
    let outcome = match granted {
        None if state != STATUS_OK && a | b | c == 0 => Err(Error::Refused(state)),
        None => Err(Error::Malformed),
        Some(granted) if state == STATUS_OK && check(reply, granted).is_some() => Ok(granted),
        Some(_) => Err(Error::Malformed),
    };
    match outcome {
        Ok(granted) => Ok((reply, granted)),
        Err(error) => {
            if let Some(granted) = granted {
                link.discard(granted.handle);
            }
            Err(error)
        }
    }
}

/// Ce que le pilote offre.
///
/// # Errors
///
/// [`Error`].
pub fn hello<L: Link>(link: &mut L) -> Result<Hello, Error<L::Error>> {
    let [_, size, caps, generation] = plain(link, [OP_HELLO, 0, 0, 0])?;
    let (width, height) = unpack(size);
    let sound = if caps == 0 {
        size == 0
    } else {
        caps & !(CAP_SCANOUT | CAP_CURSOR) == 0
            && (1..=MAX_DIM).contains(&width)
            && (1..=MAX_DIM).contains(&height)
    };
    if !sound {
        return Err(Error::Malformed);
    }
    Ok(Hello {
        width,
        height,
        caps,
        generation,
    })
}

/// Prend l'image de balayage.
///
/// # Errors
///
/// [`Error`] : le client ne tient aucune poignée.
pub fn acquire<L: Link>(link: &mut L) -> Result<Scanout, Error<L::Error>> {
    let mut scanout = None;
    granted(link, OP_ACQUIRE, |words, granted| {
        let [_, size, layout, generation] = words;
        let (width, height) = unpack(size);
        let (stride, format) = unpack(layout);
        let sound = (1..=MAX_DIM).contains(&width)
            && (1..=MAX_DIM).contains(&height)
            && Some(stride) == width.checked_mul(4)
            && format == FORMAT_XRGB
            && granted.bytes >= u64::from(stride).saturating_mul(u64::from(height));
        scanout = sound.then_some(Scanout {
            width,
            height,
            stride,
            generation,
            handle: granted.handle,
            bytes: granted.bytes,
        });
        scanout.map(|_| ())
    })?;
    scanout.ok_or(Error::Malformed)
}

/// Prend l'image du curseur.
///
/// # Errors
///
/// [`Error`] : le client ne tient aucune poignée.
pub fn cursor_image<L: Link>(link: &mut L) -> Result<CursorImage, Error<L::Error>> {
    let (_, granted) = granted(link, OP_CURSOR_IMAGE, |words, granted| {
        let side = u64::from(CURSOR_SIDE);
        (words
            == [
                STATUS_OK,
                pack(CURSOR_SIDE, CURSOR_SIDE),
                pack(CURSOR_SIDE.saturating_mul(4), FORMAT_XRGB),
                0,
            ]
            && granted.bytes >= side.saturating_mul(side).saturating_mul(4))
        .then_some(())
    })?;
    Ok(CursorImage {
        handle: granted.handle,
        bytes: granted.bytes,
    })
}

/// Présente `rects` : tous sont envoyés, trois par message, le dernier
/// message présente. Les rectangles vides sont omis ; aucun : rien n'est
/// envoyé.
///
/// # Errors
///
/// [`Error`] ; [`Error::Refused`] avec [`STATUS_STALE`] ou
/// [`STATUS_NOT_HELD`] : reprendre l'image et tout présenter.
pub fn present<L: Link>(link: &mut L, rects: &[RawRect]) -> Result<Presented, Error<L::Error>> {
    let mut words = [0_u64; RECTS_PER_CALL];
    let mut filled = 0_usize;
    let mut packed = rects
        .iter()
        .map(|rect| pack_rect(*rect))
        .filter(|word| *word != 0);
    let mut next = packed.next();
    if next.is_none() {
        return Ok(Presented {
            rects: 0,
            pixels: 0,
        });
    }
    while let Some(word) = next {
        if let Some(slot) = words.get_mut(filled) {
            *slot = word;
            filled = filled.saturating_add(1);
        }
        next = packed.next();
        let last = next.is_none();
        if filled == RECTS_PER_CALL || last {
            let [a, b, c] = words;
            let op = if last { OP_PRESENT } else { OP_DAMAGE };
            let reply = plain(link, [op, a, b, c])?;
            if last {
                let [_, rects, pixels, tail] = reply;
                if tail != 0 {
                    return Err(Error::Malformed);
                }
                return Ok(Presented { rects, pixels });
            }
            if reply != [STATUS_OK, 0, 0, 0] {
                return Err(Error::Malformed);
            }
            words = [0; RECTS_PER_CALL];
            filled = 0;
        }
    }
    Ok(Presented {
        rects: 0,
        pixels: 0,
    })
}

/// Montre l'image offerte `resource`, changée dans `rects` depuis la
/// dernière image montrée (aucun : partout ; tous vides : rien n'a changé,
/// rien n'est envoyé). Un message porte deux zones : au-delà, la seconde
/// englobe toutes les suivantes.
///
/// Le blob est à l'écran jusqu'au retour de cet appel, fait une fois la
/// copie finie. Un moteur de rendu ne le réécrit qu'après l'avoir repris
/// (`accel::OP_BLOB_TAKE`), ce que le pilote n'accorde pas pendant la copie.
///
/// # Errors
///
/// [`Error`] ; [`Error::Refused`] avec [`STATUS_BLOB_TAKEN`] : reprise par le
/// moteur, garder l'écran et montrer la suivante ; [`STATUS_NO_BLOB`] : l'offre
/// n'est plus, recomposer l'image de balayage en entier, puis la présenter ;
/// [`STATUS_DEVICE`] : la carte
/// refuse, l'écran garde son image ou passe à la neutre.
pub fn show_blob<L: Link>(
    link: &mut L,
    resource: u32,
    rects: &[RawRect],
) -> Result<Presented, Error<L::Error>> {
    let mut zones = rects.iter().filter(|rect| pack_rect(**rect) != 0);
    let first = zones.next().map_or(0, |rect| pack_rect(*rect));
    if first == 0 && !rects.is_empty() {
        return Ok(Presented {
            rects: 0,
            pixels: 0,
        });
    }
    let rest = zones.copied().reduce(|all, rect| RawRect {
        x0: all.x0.min(rect.x0),
        y0: all.y0.min(rect.y0),
        x1: all.x1.max(rect.x1),
        y1: all.y1.max(rect.y1),
    });
    let rest = rest.map_or(0, pack_rect);
    let reply = plain(link, [OP_SHOW_BLOB, u64::from(resource), first, rest])?;
    match reply {
        [_, rects, pixels, 0] => Ok(Presented { rects, pixels }),
        _ => Err(Error::Malformed),
    }
}

fn done<E>(reply: Words) -> Result<(), Error<E>> {
    if reply == [STATUS_OK, 0, 0, 0] {
        Ok(())
    } else {
        Err(Error::Malformed)
    }
}

/// Prend la forme de l'image du curseur, point actif `(hot_x, hot_y)`, et
/// le montre.
///
/// # Errors
///
/// [`Error`].
pub fn cursor_set<L: Link>(link: &mut L, hot_x: u32, hot_y: u32) -> Result<(), Error<L::Error>> {
    done(plain(link, [OP_CURSOR_SET, pack(hot_x, hot_y), 0, 0])?)
}

/// Place le curseur.
///
/// # Errors
///
/// [`Error`].
pub fn cursor_move<L: Link>(link: &mut L, x: i32, y: i32) -> Result<(), Error<L::Error>> {
    let word = pack(
        u32::from_le_bytes(x.to_le_bytes()),
        u32::from_le_bytes(y.to_le_bytes()),
    );
    done(plain(link, [OP_CURSOR_MOVE, word, 0, 0])?)
}

/// Cache le curseur.
///
/// # Errors
///
/// [`Error`].
pub fn cursor_hide<L: Link>(link: &mut L) -> Result<(), Error<L::Error>> {
    done(plain(link, [OP_CURSOR_HIDE, 0, 0, 0])?)
}
