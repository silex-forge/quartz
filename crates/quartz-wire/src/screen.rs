//! Protocole de l'écran : le pilote tient le tampon d'écran cédé par le
//! noyau et le confie à un seul client, le compositeur.
//!
//! Une demande, étiquette de protocole [`LABEL`], ni octet ni poignée :
//!
//! | Demande | Mots | Réponse |
//! |---|---|---|
//! | prendre l'écran | [`OP_ACQUIRE`], 0, 0, 0 | état, largeur et hauteur, pas et format, 0 ; une poignée |
//!
//! La réponse qui confie l'écran porte un double de la mémoire du tampon,
//! réduit à lire, écrire et projeter : le client ne peut ni le redonner ni
//! le dupliquer. Le pilote ne le confie qu'au **premier** appelant, reconnu
//! par l'étiquette de sa poignée d'appel ; tout autre reçoit
//! [`STATUS_BUSY`]. Le même appelant, relancé, le reçoit de nouveau.
//!
//! Le client ne croit pas le mode annoncé : [`acquire`] le vérifie contre
//! la taille réelle de la mémoire reçue (`quartz_fb::Geometry::new`) et
//! rend la poignée si le mode est refusé.

use quartz_fb::{Geometry, GeometryError, RawFormat, RawMode};

use crate::{Call, Words};

/// Étiquette du protocole : « QS », version 1.
pub const LABEL: u32 = 0x5153_0001;
/// Demande : prendre l'écran.
pub const OP_ACQUIRE: u64 = 1;
/// État : l'écran est confié, la poignée est jointe.
pub const STATUS_OK: u64 = 0;
/// État : demande qui n'est pas exactement celle du protocole.
pub const STATUS_BAD_REQUEST: u64 = 1;
/// État : le pilote n'a pas d'écran.
pub const STATUS_NO_SCREEN: u64 = 2;
/// État : l'écran est confié à un autre.
pub const STATUS_BUSY: u64 = 3;

/// Format sur le fil : octets rouge, vert, bleu, réservé.
const FORMAT_RGBX: u32 = 0;
/// Format sur le fil : octets bleu, vert, rouge, réservé.
const FORMAT_BGRX: u32 = 1;

/// Mode de l'écran tel que le pilote l'annonce : 32 bits par pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    /// Largeur visible, en pixels.
    pub width: u32,
    /// Hauteur, en lignes.
    pub height: u32,
    /// Pas : octets d'une ligne à la suivante.
    pub stride: u32,
    /// Octets bleu, vert, rouge, réservé (sinon rouge, vert, bleu,
    /// réservé).
    pub bgr: bool,
}

/// Deux mots de 32 bits dans un mot de 64, le premier en bas.
const fn pack(low: u32, high: u32) -> u64 {
    let [a, b, c, d] = low.to_le_bytes();
    let [e, f, g, h] = high.to_le_bytes();
    u64::from_le_bytes([a, b, c, d, e, f, g, h])
}

const fn unpack(word: u64) -> (u32, u32) {
    let [a, b, c, d, e, f, g, h] = word.to_le_bytes();
    (
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
    )
}

/// Ce que le pilote fait d'un appel servi par [`Offer::serve`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Served {
    /// Répondre ces mots, sans poignée.
    Reply(Words),
    /// Répondre ces mots avec un double de la mémoire du tampon, réduit
    /// aux droits de lire, d'écrire et de projeter.
    Grant(Words),
}

/// Côté pilote : l'écran et celui à qui il est confié.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    mode: Option<Mode>,
    holder: Option<u64>,
}

impl Offer {
    /// Offre de l'écran de mode `mode` ; `None` : pas d'écran.
    #[must_use]
    pub const fn new(mode: Option<Mode>) -> Self {
        Self { mode, holder: None }
    }

    /// Étiquette de celui à qui l'écran est confié.
    #[must_use]
    pub const fn holder(&self) -> Option<u64> {
        self.holder
    }

    /// Sert un appel. L'écran va au premier appelant qui le demande
    /// exactement, et à lui seul ensuite.
    pub fn serve(&mut self, call: &Call) -> Served {
        let refuse = |status| Served::Reply([status, 0, 0, 0]);
        if call.label != LABEL
            || call.bytes != 0
            || call.handles != 0
            || call.words != [OP_ACQUIRE, 0, 0, 0]
        {
            return refuse(STATUS_BAD_REQUEST);
        }
        let Some(mode) = self.mode else {
            return refuse(STATUS_NO_SCREEN);
        };
        if *self.holder.get_or_insert(call.caller) != call.caller {
            return refuse(STATUS_BUSY);
        }
        let format = if mode.bgr { FORMAT_BGRX } else { FORMAT_RGBX };
        Served::Grant([
            STATUS_OK,
            pack(mode.width, mode.height),
            pack(mode.stride, format),
            0,
        ])
    }
}

/// Une poignée reçue avec une réponse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Granted {
    /// La poignée, dans la table du client.
    pub handle: u64,
    /// Taille en octets de la mémoire qu'elle désigne, lue au noyau
    /// (`handle_info`) ; 0 si ce n'est pas une mémoire.
    pub bytes: u64,
}

/// Ce que le client sait faire de son point d'appel vers le pilote.
pub trait Link {
    /// Échec d'un appel au noyau.
    type Error;

    /// `call` vers le pilote avec l'étiquette de protocole `label` et ces
    /// mots, sans octet ni poignée, en acceptant **une** poignée dans la
    /// réponse ; rend les mots de la réponse et la poignée reçue.
    ///
    /// # Errors
    ///
    /// L'appel au noyau a échoué.
    fn call_for_handle(
        &mut self,
        label: u32,
        words: Words,
    ) -> Result<(Words, Option<Granted>), Self::Error>;

    /// Ferme une poignée reçue dont le client ne veut pas.
    fn discard(&mut self, handle: u64);
}

/// L'écran confié au client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    /// Géométrie vérifiée : aucun accès qu'elle permet ne sort de la
    /// mémoire reçue.
    pub geometry: Geometry,
    /// Poignée de la mémoire du tampon, à projeter.
    pub handle: u64,
}

/// Pourquoi le client n'a pas l'écran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// L'appel au noyau a échoué.
    Link(E),
    /// Le pilote refuse, avec cet état.
    Refused(u64),
    /// La réponse n'est pas du protocole.
    Malformed,
    /// Le mode annoncé ne tient pas dans la mémoire reçue, ou n'est pas
    /// un mode.
    Geometry(GeometryError),
}

/// Demande l'écran au pilote. Une poignée reçue avec une réponse refusée
/// est rendue ([`Link::discard`]).
///
/// # Errors
///
/// [`Error`] : le client ne tient aucune poignée.
pub fn acquire<L: Link>(link: &mut L) -> Result<Screen, Error<L::Error>> {
    let (words, granted) = link
        .call_for_handle(LABEL, [OP_ACQUIRE, 0, 0, 0])
        .map_err(Error::Link)?;
    let checked = match granted {
        Some(granted) => check(words, granted),
        None => match check(
            words,
            Granted {
                handle: 0,
                bytes: 0,
            },
        ) {
            Ok(_) | Err(Refusal::Geometry(_)) => Err(Refusal::Malformed),
            refused => refused,
        },
    };
    checked.map_err(|refusal| {
        if let Some(granted) = granted {
            link.discard(granted.handle);
        }
        match refusal {
            Refusal::Refused(status) => Error::Refused(status),
            Refusal::Malformed => Error::Malformed,
            Refusal::Geometry(error) => Error::Geometry(error),
        }
    })
}

/// Refus d'une réponse, avant de savoir quoi faire de sa poignée.
enum Refusal {
    Refused(u64),
    Malformed,
    Geometry(GeometryError),
}

fn check(words: Words, granted: Granted) -> Result<Screen, Refusal> {
    let [status, size, layout, last] = words;
    if last != 0 {
        return Err(Refusal::Malformed);
    }
    if status != STATUS_OK {
        return Err(if size == 0 && layout == 0 {
            Refusal::Refused(status)
        } else {
            Refusal::Malformed
        });
    }
    let (width, height) = unpack(size);
    let (stride, format) = unpack(layout);
    let format = match format {
        FORMAT_RGBX => RawFormat::Rgbx,
        FORMAT_BGRX => RawFormat::Bgrx,
        _ => return Err(Refusal::Malformed),
    };
    let geometry = Geometry::new(&RawMode {
        width,
        height,
        stride,
        bytes: granted.bytes,
        format,
    })
    .map_err(Refusal::Geometry)?;
    Ok(Screen {
        geometry,
        handle: granted.handle,
    })
}
