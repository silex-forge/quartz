//! Les lignes qu'un service écrit au journal du noyau.
//!
//! Basalte donne à un service une capacité `log` : chaque appel écrit une
//! ligne, que le noyau signe du nom du service dans le manifeste
//! (`ps2: keyboard ready`). Les services de Quartz, eux, composent leurs
//! lignes par morceaux et les commencent par leur nom, comme ils le
//! faisaient pour l'appel de développement. [`Journal`] fait le lien :
//! il assemble les morceaux, coupe aux sauts de ligne, retire le nom du
//! début de la ligne et rend des lignes de [`LINE_MAX`] octets au plus,
//! sans saut. Une ligne plus longue est coupée en lignes pleines ; une
//! ligne vide n'est pas écrite.
//!
//! Aucun appel au noyau ici : l'écriture est une fonction donnée à
//! [`Journal::feed`].
// Indices bornés par `LINE_MAX` et par les longueurs vérifiées ; pas de
// panique possible, chaque accès passe par `get`.

use crate::discreet::Bytes;
use core::fmt;

/// Octets d'une ligne, au plus (`LOG_LINE_MAX` de Basalte).
pub const LINE_MAX: usize = 120;

/// Octets du nom d'un service au début d'une ligne, au plus.
const NAME_MAX: usize = 16;

/// Une ligne en cours d'assemblage.
#[derive(Clone)]
pub struct Journal {
    bytes: [u8; LINE_MAX],
    len: usize,
    continued: bool,
}

impl fmt::Debug for Journal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Journal")
            .field("bytes", &Bytes(self.bytes.len()))
            .field("len", &self.len)
            .field("continued", &self.continued)
            .finish()
    }
}

impl Default for Journal {
    fn default() -> Self {
        Self::new()
    }
}

impl Journal {
    /// Journal sans ligne commencée.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bytes: [0; LINE_MAX],
            len: 0,
            continued: false,
        }
    }

    /// Journal qui reprend une ligne commencée, rangée ailleurs entre
    /// deux appels ([`Journal::pending`], [`Journal::continued`]). Un
    /// état plus long que le tampon n'est pas repris.
    #[must_use]
    pub fn resume(pending: &[u8], continued: bool) -> Self {
        let mut journal = Self::new();
        if let Some(slot) = journal.bytes.get_mut(..pending.len()) {
            slot.copy_from_slice(pending);
            journal.len = pending.len();
        }
        journal.continued = continued;
        journal
    }

    /// Les octets reçus de la ligne en cours, pas encore écrits.
    #[must_use]
    pub fn pending(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or(&[])
    }

    /// Vrai si la ligne en cours est la suite d'une ligne coupée : son
    /// début n'est pas un nom.
    #[must_use]
    pub const fn continued(&self) -> bool {
        self.continued
    }

    /// Ajoute `text` ; chaque ligne finie est donnée à `write`.
    pub fn feed(&mut self, text: &[u8], write: &mut dyn FnMut(&[u8])) {
        for &byte in text {
            if byte == b'\n' {
                self.flush(write);
                self.continued = false;
                continue;
            }
            if self.len >= LINE_MAX {
                self.flush(write);
                self.continued = true;
            }
            if let Some(slot) = self.bytes.get_mut(self.len) {
                *slot = byte;
                self.len = self.len.saturating_add(1);
            }
        }
    }

    fn flush(&mut self, write: &mut dyn FnMut(&[u8])) {
        let line = self.bytes.get(..self.len).unwrap_or(&[]);
        let line = if self.continued { line } else { unnamed(line) };
        if !line.is_empty() {
            write(line);
        }
        self.len = 0;
    }
}

/// `line` sans le nom du service qui la commence : des minuscules, des
/// chiffres et des tirets, [`NAME_MAX`] octets au plus, puis « : ».
fn unnamed(line: &[u8]) -> &[u8] {
    let Some(colon) = line.iter().position(|&byte| byte == b':') else {
        return line;
    };
    let name = line.get(..colon).unwrap_or(&[]);
    let named = !name.is_empty()
        && name.len() <= NAME_MAX
        && name
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
        && line.get(colon.saturating_add(1)) == Some(&b' ');
    if named {
        line.get(colon.saturating_add(2)..).unwrap_or(&[])
    } else {
        line
    }
}
