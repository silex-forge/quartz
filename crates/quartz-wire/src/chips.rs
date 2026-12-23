//! Le droit sur une puce : la table que le gestionnaire de périphériques
//! lit à son démarrage, et qui restreint un droit du registre à une liste
//! de couples fabricant:périphérique (identifiants PCI).
//!
//! Le droit d'un pilote est l'étiquette de son point d'appel vers le
//! gestionnaire, `registry:<droit>` au manifeste, **un mot de 32 bits**
//! (`Cap::Registry(u8, u32)` de Basalte, posé tel quel par `init`). Une
//! classe y tient (24 bits), un couple aussi (32 bits), mais pas les deux,
//! ni une liste : le couple ne tient pas dans la capacité. D'où ce qui
//! suit, sans rien changer à Basalte :
//!
//! - un **droit par puce** est une étiquette `n << 24 | classe`, `n` de 1
//!   à 255 (le numéro de la puce, choisi par l'assemblage) et la classe
//!   exacte de 1 à `0xFF_FFFF`. Deux pilotes de même classe et de puces
//!   différentes ont donc deux étiquettes, et le registre ne les confond
//!   plus. Le droit de lister (`0x100_0000`, classe nulle) n'en est pas
//!   un ;
//! - la **liste** de chaque droit par puce est dans une entrée de données
//!   de l'image de démarrage, [`ENTRY`], que le manifeste donne au seul
//!   gestionnaire (`boot-entry:chip_rights`). Il la lit une fois, à son
//!   démarrage ;
//! - un droit par puce que la table ne nomme pas, ou une table absente,
//!   vide ou mal formée, **n'ouvre rien** : toute demande de ce droit est
//!   refusée. Une seule ligne fausse fait refuser la table entière.
//!
//! Forme texte, ASCII, [`TABLE_BYTES_MAX`] octets au plus :
//!
//! ```text
//! # commentaire jusqu'à la fin de la ligne
//! 0x01028000 = 10ec:b851               # RTL8851BE
//! 0x02028000 = 8086:2723, 8086:2725
//! ```
//!
//! Un droit : `0x` et un à huit chiffres hexadécimaux, celui d'une puce.
//! Une puce : quatre chiffres hexadécimaux, `:`, quatre chiffres ; un
//! fabricant `0000` ou `ffff` n'existe pas. Une à [`CHIPS_MAX`] puces par
//! droit, séparées par des virgules, chacune une fois ; [`RIGHTS_MAX`]
//! droits au plus, chacun une fois. Espaces et tabulations autour des
//! mots ; rien d'autre, pas même un retour chariot.

/// Nom de l'entrée de données de l'image qui porte la table.
pub const ENTRY: &str = "chip_rights";
/// Octets d'une table, au plus.
pub const TABLE_BYTES_MAX: usize = 4096;
/// Droits par puce d'une table, au plus.
pub const RIGHTS_MAX: usize = 16;
/// Puces d'un droit, au plus.
pub const CHIPS_MAX: usize = 8;

/// Une puce : ses identifiants PCI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chip {
    /// Identifiant du fabricant.
    pub vendor: u16,
    /// Identifiant du périphérique.
    pub device: u16,
}

/// Une table refusée : le numéro de la ligne fautive, à partir de 1 ; 0
/// pour une table trop longue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed {
    /// La ligne fautive.
    pub line: usize,
}

/// Un droit par puce et sa liste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    right: u32,
    chips: [Chip; CHIPS_MAX],
    count: usize,
}

const EMPTY: Entry = Entry {
    right: 0,
    chips: [Chip {
        vendor: 0,
        device: 0,
    }; CHIPS_MAX],
    count: 0,
};

/// La table des droits par puce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chips {
    entries: [Entry; RIGHTS_MAX],
    count: usize,
}

/// Vrai si `label` a la forme d'un droit par puce : un numéro de puce aux
/// bits 24 à 31, une classe non nulle aux bits 0 à 23.
#[must_use]
pub const fn is_chip_right(label: u32) -> bool {
    label >> 24 != 0 && label & 0xFF_FFFF != 0
}

/// La valeur de `digits`, chiffres hexadécimaux seulement, de 1 à 8.
fn hex(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() || digits.len() > 8 {
        return None;
    }
    digits.iter().try_fold(0u32, |value, digit| {
        let digit = char::from(*digit).to_digit(16)?;
        Some(value << 4 | digit)
    })
}

/// Une puce, `vvvv:dddd`.
fn chip(word: &[u8]) -> Option<Chip> {
    let [v0, v1, v2, v3, b':', d0, d1, d2, d3] = *word else {
        return None;
    };
    let vendor = u16::try_from(hex(&[v0, v1, v2, v3])?).ok()?;
    let device = u16::try_from(hex(&[d0, d1, d2, d3])?).ok()?;
    (vendor != 0 && vendor != 0xFFFF).then_some(Chip { vendor, device })
}

fn trim(bytes: &[u8]) -> &[u8] {
    let blank = |byte: &u8| *byte == b' ' || *byte == b'\t';
    let start = bytes
        .iter()
        .position(|byte| !blank(byte))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|byte| !blank(byte))
        .map_or(start, |end| end.saturating_add(1));
    bytes.get(start..end).unwrap_or(&[])
}

/// Le droit et la liste d'une ligne sans commentaire, non vide.
fn entry(line: &[u8]) -> Option<Entry> {
    let equal = line.iter().position(|byte| *byte == b'=')?;
    let (right, list) = (line.get(..equal)?, line.get(equal.saturating_add(1)..)?);
    let right = hex(trim(right).strip_prefix(b"0x")?)?;
    if !is_chip_right(right) {
        return None;
    }
    let mut entry = Entry { right, ..EMPTY };
    for word in list.split(|byte| *byte == b',') {
        let chip = chip(trim(word))?;
        let known = entry.chips.get(..entry.count)?;
        if known.contains(&chip) {
            return None;
        }
        *entry.chips.get_mut(entry.count)? = chip;
        entry.count = entry.count.saturating_add(1);
    }
    Some(entry)
}

impl Chips {
    /// La table vide : aucun droit par puce n'ouvre rien.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            entries: [EMPTY; RIGHTS_MAX],
            count: 0,
        }
    }

    /// Lit la table `text`.
    ///
    /// # Errors
    ///
    /// [`Malformed`], avec la ligne fautive, pour toute table qui n'est
    /// pas exactement de la forme décrite au module : rien n'en est gardé.
    pub fn parse(text: &[u8]) -> Result<Self, Malformed> {
        if text.len() > TABLE_BYTES_MAX {
            return Err(Malformed { line: 0 });
        }
        let mut chips = Self::none();
        for (index, line) in text.split(|byte| *byte == b'\n').enumerate() {
            let bad = Malformed {
                line: index.saturating_add(1),
            };
            // Imprimable, espace ou tabulation : rien d'autre.
            if !line
                .iter()
                .all(|byte| byte.is_ascii_graphic() || *byte == b' ' || *byte == b'\t')
            {
                return Err(bad);
            }
            let line = line.split(|byte| *byte == b'#').next().unwrap_or(&[]);
            let line = trim(line);
            if line.is_empty() {
                continue;
            }
            let entry = entry(line).ok_or(bad)?;
            if chips.holds(entry.right) {
                return Err(bad);
            }
            *chips.entries.get_mut(chips.count).ok_or(bad)? = entry;
            chips.count = chips.count.saturating_add(1);
        }
        Ok(chips)
    }

    /// Nombre de droits par puce de la table.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Vrai pour la table vide.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// La liste du droit `right`, dans l'ordre du texte ; `None` si la
    /// table ne le nomme pas.
    #[must_use]
    pub fn list(&self, right: u32) -> Option<&[Chip]> {
        let entries = self.entries.get(..self.count)?;
        let entry = entries.iter().find(|entry| entry.right == right)?;
        entry.chips.get(..entry.count)
    }

    /// Les droits par puce de la table, dans l'ordre du texte : avec
    /// [`Chips::list`], la table entière, pour qu'un essai la compare à
    /// ce qu'il attend.
    pub fn rights(&self) -> impl Iterator<Item = u32> + '_ {
        self.entries
            .get(..self.count)
            .unwrap_or(&[])
            .iter()
            .map(|entry| entry.right)
    }

    /// Vrai si la table donne une liste au droit `right`.
    #[must_use]
    pub fn holds(&self, right: u32) -> bool {
        self.list(right).is_some()
    }

    /// Vrai si un droit par puce de la classe `class` nomme la puce
    /// `vendor:device` : la carte lui est réservée, le droit de la classe
    /// nue ne la reçoit pas (relecture de la 0.37.0).
    #[must_use]
    pub fn reserves(&self, class: u32, vendor: u16, device: u16) -> bool {
        let chip = Chip { vendor, device };
        self.entries
            .get(..self.count)
            .unwrap_or(&[])
            .iter()
            .filter(|entry| entry.right & 0xFF_FFFF == class)
            .any(|entry| {
                entry
                    .chips
                    .get(..entry.count)
                    .is_some_and(|list| list.contains(&chip))
            })
    }

    /// Vrai si la liste du droit `right` nomme la puce `vendor:device`.
    #[must_use]
    pub fn allows(&self, right: u32, vendor: u16, device: u16) -> bool {
        self.list(right)
            .is_some_and(|list| list.contains(&Chip { vendor, device }))
    }
}
