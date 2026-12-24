//! Protocole de l'inventaire : ce que la machine contient, en lecture
//! seule.
//!
//! Le pilote dresse une fois un catalogue de lignes de texte, chacune dans
//! une [`Section`] : un libellé, une tabulation, une valeur, en ASCII
//! imprimable, [`LINE_BYTES`] octets au plus. Deux demandes, étiquette
//! [`LABEL`], aucun octet ni poignée joints :
//!
//! | Demande | Mots | Réponse |
//! |---|---|---|
//! | compter | [`OP_COUNT`], 0, 0, 0 | état, nombre de lignes, 0, 0 |
//! | lire | [`OP_LINE`], rang, morceau, 0 | état, longueur et section, puis 24 octets |
//!
//! Une ligne se lit par morceaux de [`CHUNK_BYTES`] octets (quatre au
//! plus). Le catalogue ne change pas pendant la vie du pilote : toute
//! lecture est cohérente, et le pilote ne retient rien de ses appelants.
//! Le client vérifie tout ce qu'il reçoit avant d'en rendre une ligne.

use crate::discreet::Bytes;
use crate::{Call, Words};
use core::fmt;

/// Étiquette du protocole : « QV », version 1.
pub const LABEL: u32 = 0x5156_0001;
/// Demande : nombre de lignes.
pub const OP_COUNT: u64 = 1;
/// Demande : un morceau d'une ligne.
pub const OP_LINE: u64 = 2;
/// État : demande servie.
pub const STATUS_OK: u64 = 0;
/// État : demande qui n'est pas exactement l'une des deux.
pub const STATUS_BAD_REQUEST: u64 = 1;
/// État : pas de ligne à ce rang.
pub const STATUS_NO_LINE: u64 = 2;
/// Octets d'une ligne, au plus : libellé, tabulation, valeur.
pub const LINE_BYTES: usize = 96;
/// Octets d'une réponse.
pub const CHUNK_BYTES: usize = 24;
/// Lignes d'un catalogue, au plus.
pub const LINES: usize = 96;

const CHUNKS: u64 = (LINE_BYTES / CHUNK_BYTES) as u64;
const TAB: u8 = b'\t';

/// De quoi parle une ligne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    /// Le processeur.
    Processor = 1,
    /// La mémoire.
    Memory = 2,
    /// L'écran et son mode.
    Screen = 3,
    /// Une fonction PCI.
    Pci = 4,
    /// Les tables ACPI.
    Acpi = 5,
    /// Un contrôleur ou un périphérique USB.
    Usb = 6,
    /// Un disque.
    Storage = 7,
    /// Un périphérique d'entrée.
    Input = 8,
}

impl Section {
    const fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            1 => Self::Processor,
            2 => Self::Memory,
            3 => Self::Screen,
            4 => Self::Pci,
            5 => Self::Acpi,
            6 => Self::Usb,
            7 => Self::Storage,
            8 => Self::Input,
            _ => return None,
        })
    }
}

/// Une ligne de l'inventaire.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Line {
    /// Sa section.
    pub section: Section,
    bytes: [u8; LINE_BYTES],
    len: u8,
    /// Rang de la tabulation.
    tab: u8,
}

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Line")
            .field("section", &self.section)
            .field("bytes", &Bytes(self.bytes.len()))
            .field("len", &self.len)
            .field("tab", &self.tab)
            .finish()
    }
}

impl Line {
    fn part(&self, from: usize, to: usize) -> &str {
        // Les octets sont de l'ASCII imprimable, vérifié à la construction.
        self.bytes
            .get(from..to)
            .and_then(|bytes| core::str::from_utf8(bytes).ok())
            .unwrap_or("")
    }

    /// Le libellé.
    #[must_use]
    pub fn label(&self) -> &str {
        self.part(0, usize::from(self.tab))
    }

    /// La valeur.
    #[must_use]
    pub fn value(&self) -> &str {
        self.part(
            usize::from(self.tab).saturating_add(1),
            usize::from(self.len),
        )
    }

    fn header(&self) -> u64 {
        u64::from_le_bytes([0, self.len, self.section as u8, 0, 0, 0, 0, 0])
    }
}

const fn printable(byte: u8) -> bool {
    matches!(byte, 0x20..=0x7E)
}

const EMPTY: Line = Line {
    section: Section::Processor,
    bytes: [0; LINE_BYTES],
    len: 0,
    tab: 0,
};

/// Côté pilote : le catalogue, dressé une fois.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    lines: [Line; LINES],
    count: usize,
}

impl Default for Catalog {
    fn default() -> Self {
        Self::new()
    }
}

impl Catalog {
    /// Catalogue vide.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            lines: [EMPTY; LINES],
            count: 0,
        }
    }

    /// Lignes rangées.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Le catalogue est-il vide ?
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Vide le catalogue : pour un pilote dont la liste change.
    pub const fn clear(&mut self) {
        self.count = 0;
    }

    /// Range une ligne. Tout octet qui n'est pas de l'ASCII imprimable
    /// devient `?` ; la valeur est coupée à ce qui tient. Rend faux, sans
    /// rien ranger, si le catalogue est plein ou si le libellé ne laisse
    /// pas de place à la tabulation.
    pub fn push(&mut self, section: Section, label: &[u8], value: &[u8]) -> bool {
        let Ok(tab) = u8::try_from(label.len()) else {
            return false;
        };
        if usize::from(tab) >= LINE_BYTES {
            return false;
        }
        let Some(line) = self.lines.get_mut(self.count) else {
            return false;
        };
        let text = label.iter().chain(&[TAB]).chain(value);
        let mut len: u8 = 0;
        for (slot, byte) in line.bytes.iter_mut().zip(text) {
            let separator = len == tab;
            *slot = if separator || printable(*byte) {
                *byte
            } else {
                b'?'
            };
            len = len.saturating_add(1);
        }
        line.section = section;
        line.len = len;
        line.tab = tab;
        self.count = self.count.saturating_add(1);
        true
    }

    /// Sert un appel : les mots de la réponse. Une demande qui n'est pas
    /// exactement l'une des deux est refusée. Le catalogue ne change pas.
    #[must_use]
    pub fn serve(&self, call: &Call) -> Words {
        if call.label != LABEL || call.bytes != 0 || call.handles != 0 {
            return [STATUS_BAD_REQUEST, 0, 0, 0];
        }
        match call.words {
            [OP_COUNT, 0, 0, 0] => [STATUS_OK, self.count as u64, 0, 0],
            [OP_LINE, index, chunk, 0] if chunk < CHUNKS => {
                let line = usize::try_from(index)
                    .ok()
                    .filter(|index| *index < self.count)
                    .and_then(|index| self.lines.get(index));
                let Some(line) = line else {
                    return [STATUS_NO_LINE, 0, 0, 0];
                };
                let mut reply = [line.header(), 0, 0, 0];
                let start = usize::try_from(chunk)
                    .unwrap_or(0)
                    .saturating_mul(CHUNK_BYTES);
                let bytes = line.bytes.get(start..).unwrap_or(&[]);
                for (word, eight) in reply.iter_mut().skip(1).zip(bytes.chunks_exact(8)) {
                    *word = u64::from_le_bytes(eight.try_into().unwrap_or([0; 8]));
                }
                reply
            }
            _ => [STATUS_BAD_REQUEST, 0, 0, 0],
        }
    }
}

/// Ce que le client sait faire de son point d'appel vers le pilote.
pub trait Link {
    /// Échec d'un appel au noyau.
    type Error;

    /// `call` vers le pilote avec l'étiquette de protocole `label` et ces
    /// mots, sans octet ni poignée ; rend les mots de la réponse.
    ///
    /// # Errors
    ///
    /// L'appel au noyau a échoué.
    fn call(&mut self, label: u32, words: Words) -> Result<Words, Self::Error>;
}

/// Pourquoi le client n'a rien à rendre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// L'appel au noyau a échoué.
    Link(E),
    /// Le pilote refuse, avec cet état.
    Refused(u64),
    /// La réponse n'est pas du protocole : rien n'en a été gardé.
    Malformed,
}

/// Une réponse refusée : l'état seul, ou n'importe quoi.
fn refusal<E>(reply: Words) -> Error<E> {
    match reply {
        [status @ 1..=0xFF, 0, 0, 0] => Error::Refused(status),
        _ => Error::Malformed,
    }
}

/// Nombre de lignes du catalogue.
///
/// # Errors
///
/// [`Error`].
pub fn count<L: Link>(link: &mut L) -> Result<usize, Error<L::Error>> {
    let reply = link.call(LABEL, [OP_COUNT, 0, 0, 0]).map_err(Error::Link)?;
    match reply {
        [STATUS_OK, count, 0, 0] => usize::try_from(count)
            .ok()
            .filter(|count| *count <= LINES)
            .ok_or(Error::Malformed),
        _ => Err(refusal(reply)),
    }
}

/// La ligne de rang `index`, lue en quatre appels au plus et vérifiée en
/// entier : morceaux d'accord entre eux, section connue, un libellé, une
/// tabulation et une valeur en ASCII imprimable, rien au-delà de la
/// longueur.
///
/// # Errors
///
/// [`Error`] ; `Refused(STATUS_NO_LINE)` au-delà de la dernière ligne.
pub fn line<L: Link>(link: &mut L, index: usize) -> Result<Line, Error<L::Error>> {
    let mut line = EMPTY;
    let mut header = None;
    let mut chunks = line.bytes.chunks_exact_mut(CHUNK_BYTES);
    for chunk in 0..CHUNKS {
        let reply = link
            .call(LABEL, [OP_LINE, index as u64, chunk, 0])
            .map_err(Error::Link)?;
        let [head, words @ ..] = reply;
        let [0, len, section, 0, 0, 0, 0, 0] = head.to_le_bytes() else {
            return Err(refusal(reply));
        };
        if header.is_some_and(|first| first != head) || usize::from(len) > LINE_BYTES {
            return Err(Error::Malformed);
        }
        header = Some(head);
        line.len = len;
        line.section = Section::from_byte(section).ok_or(Error::Malformed)?;
        let Some(slot) = chunks.next() else {
            break;
        };
        for (eight, word) in slot.chunks_exact_mut(8).zip(words) {
            eight.copy_from_slice(&word.to_le_bytes());
        }
        let read = usize::try_from(chunk)
            .unwrap_or(0)
            .saturating_add(1)
            .saturating_mul(CHUNK_BYTES);
        if read >= usize::from(len) {
            break;
        }
    }
    let mut tab = None;
    for (rank, byte) in line.bytes.iter().enumerate() {
        let inside = rank < usize::from(line.len);
        let ok = match (inside, *byte) {
            (false, byte) => byte == 0,
            (true, TAB) if tab.is_none() => {
                tab = u8::try_from(rank).ok();
                true
            }
            (true, byte) => printable(byte),
        };
        if !ok {
            return Err(Error::Malformed);
        }
    }
    line.tab = tab.ok_or(Error::Malformed)?;
    Ok(line)
}
