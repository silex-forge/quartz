//! Une ligne du journal, dont le **type** refuse ce qui ne doit pas s'y
//! lire (0.39.2, relecture de c9dccd8, M2).
//!
//! Un texte y est `'static`, donc écrit dans le programme ; une adresse
//! n'entre que par [`Masked`], qui en a perdu la moitié ; un texte du
//! matériel, que par [`HardwareText`], dont chaque constructeur dit lequel. Des
//! octets reçus (un nom de réseau, une trame) ne compilent pas :
//!
//! ```compile_fail,E0597
//! let ssid = [b'x'; 6];
//! let line = quartz_wire::line::Line::new().text(&ssid[..]);
//! ```
//!
//! ```compile_fail,E0308
//! let line = quartz_wire::line::Line::new().address([2, 0, 0, 0, 0, 1]);
//! ```
//!
//! Le reste est fait de nombres. Un nombre peut encore porter un octet :
//! `scripts/lignes-wifi.py` cherche les lignes qui en écriraient.

use core::fmt;

use crate::discreet::{Bytes, Masked};
use crate::inventory;
use crate::journal::LINE_MAX;

/// Un texte que donne le matériel, permis au journal : ce qu'il est se lit
/// dans son constructeur, et sa taille n'est celle d'aucune adresse. Un
/// octet qui n'est pas imprimable s'écrit `?`.
#[derive(Debug, Clone, Copy)]
pub struct HardwareText<'a>(Kind<'a>);

#[derive(Clone, Copy)]
enum Kind<'a> {
    Text(&'a str),
    Model(&'a [u8; 40]),
    Signature([u8; 4]),
    Maker([u8; 3]),
}

impl fmt::Debug for Kind<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Bytes(self.bytes().len()).fmt(f)
    }
}

impl Kind<'_> {
    const fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Model(model) => model.as_slice().trim_ascii_end(),
            Self::Signature(signature) => signature,
            Self::Maker(maker) => maker,
        }
    }
}

impl<'a> HardwareText<'a> {
    /// Le modèle d'un disque NVMe (jamais son numéro de série), sans les
    /// espaces qui le complètent.
    #[must_use]
    pub const fn model(model: &'a [u8; 40]) -> Self {
        Self(Kind::Model(model))
    }

    /// La signature d'une table ACPI.
    #[must_use]
    pub const fn signature(signature: [u8; 4]) -> Self {
        Self(Kind::Signature(signature))
    }

    /// Les trois lettres du fabricant d'un écran (EDID).
    #[must_use]
    pub const fn maker(maker: [u8; 3]) -> Self {
        Self(Kind::Maker(maker))
    }

    /// Le nom d'une ligne de l'inventaire.
    #[must_use]
    pub fn label(line: &'a inventory::Line) -> Self {
        Self(Kind::Text(line.label()))
    }

    /// La valeur d'une ligne de l'inventaire.
    #[must_use]
    pub fn value(line: &'a inventory::Line) -> Self {
        Self(Kind::Text(line.value()))
    }
}

/// Une ligne, composée sans allocation, aussi longue qu'une ligne du
/// journal ; un morceau qui dépasse est laissé.
pub struct Line {
    bytes: [u8; LINE_MAX],
    len: usize,
}

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Line").field(&Bytes(self.len)).finish()
    }
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Line {
    /// Ligne vide.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: [0; LINE_MAX],
            len: 0,
        }
    }

    fn push(mut self, text: &[u8]) -> Self {
        let end = self.len.saturating_add(text.len());
        if let Some(slot) = self.bytes.get_mut(self.len..end) {
            slot.copy_from_slice(text);
            self.len = end;
        }
        self
    }

    /// Ajoute `text`, un texte du programme.
    #[must_use]
    pub fn text(self, text: &'static [u8]) -> Self {
        self.push(text)
    }

    /// Ajoute la moitié d'une adresse.
    #[must_use]
    pub fn address(self, address: Masked) -> Self {
        self.push(&address.text())
    }

    /// Ajoute un texte du matériel.
    #[must_use]
    pub fn hardware(self, text: HardwareText<'_>) -> Self {
        text.0.bytes().iter().fold(self, |line, byte| {
            let shown = if matches!(byte, 0x20..=0x7E) {
                *byte
            } else {
                b'?'
            };
            line.push(&[shown])
        })
    }

    /// Ajoute `value` en deux chiffres hexadécimaux.
    #[must_use]
    pub fn hex(self, value: u8) -> Self {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let digit = |nibble: u8| DIGITS.get(usize::from(nibble)).copied().unwrap_or(b'?');
        self.push(&[digit(value >> 4), digit(value & 15)])
    }

    /// Ajoute `value` en décimal.
    #[must_use]
    pub fn decimal(self, value: u64) -> Self {
        let mut digits = [b'0'; 20];
        let mut rest = value;
        let mut first = digits.len();
        for digit in digits.iter_mut().rev() {
            *digit = b'0'.saturating_add(u8::try_from(rest % 10).unwrap_or(0));
            rest /= 10;
            first = first.saturating_sub(1);
            if rest == 0 {
                break;
            }
        }
        let digits = digits.get(first..).unwrap_or(b"?");
        self.push(digits)
    }

    /// Ajoute `value` en décimal, avec son signe.
    #[must_use]
    pub fn signed(self, value: i64) -> Self {
        self.text(if value < 0 { b"-" } else { b"+" })
            .decimal(value.unsigned_abs())
    }

    /// Les octets de la ligne.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or(&[])
    }

    /// La ligne et son saut, toujours : une ligne pleine perd son dernier
    /// octet plutôt que son saut, sans quoi elle se collerait à la suivante
    /// (0.38.0 : la ligne du micrologiciel d'iwl, 96 octets sans son saut,
    /// dans un tampon de 96).
    #[must_use]
    pub fn ended(mut self) -> Self {
        let end = self.len.min(self.bytes.len().saturating_sub(1));
        if let Some(slot) = self.bytes.get_mut(end) {
            *slot = b'\n';
        }
        self.len = end.saturating_add(1);
        self
    }
}
