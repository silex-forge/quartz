//! La fiche de reprise : ce qu'un pilote relancé doit savoir pour défaire
//! ce que le précédent a laissé.
//!
//! Écrite avant la première entrée de table changée, une fois la table
//! d'avant gardée. La mémoire volée survit à un redémarrage : une fiche
//! juste peut dater d'un autre démarrage. Elle ne vaut donc que si la table
//! porte encore ce que nous y avions écrit, et la table gardée que si sa
//! somme est celle de la fiche. Une fiche dont les places sont impossibles
//! n'en est pas une.

use crate::{GUARD_PAGES, PAGE, SAVED_PAGES};

/// Entrées de la table globale.
const ENTRIES: u64 = crate::stolen::TABLE_BYTES / 8;
/// Entrées que la table gardée peut tenir.
const SAVED: u64 = SAVED_PAGES.wrapping_mul(PAGE / 8);

/// La fiche.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record {
    /// Adresse graphique de l'image du micrologiciel.
    pub home: u32,
    /// Celles de nos images.
    pub images: [u32; 2],
    /// Première entrée de table changée.
    pub first: u32,
    /// Nombre d'entrées changées.
    pub count: u32,
    /// Ce que nous avons écrit dans la première.
    pub entry: u64,
    /// Somme de la table gardée, entrée après entrée.
    pub kept: u64,
}

/// Ce qu'il y a à défaire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// Rien : la fiche est d'un autre démarrage.
    Nothing,
    /// Rendre la table telle qu'elle était.
    Table,
    /// Montrer l'image du micrologiciel, puis rendre la table.
    Surface,
}

const MAGIC: u32 = u32::from_le_bytes(*b"QIGD");
const VERSION: u32 = 2;

impl Record {
    /// Mots d'une fiche.
    pub const WORDS: usize = 12;

    /// La fiche en mots, le dernier étant leur somme.
    #[must_use]
    pub fn encode(&self) -> [u32; Self::WORDS] {
        let [one, two] = self.images;
        let halves = |word: u64| {
            let [a, b, c, d, e, f, g, h] = word.to_le_bytes();
            [
                u32::from_le_bytes([a, b, c, d]),
                u32::from_le_bytes([e, f, g, h]),
            ]
        };
        let ([low, high], [kept_low, kept_high]) = (halves(self.entry), halves(self.kept));
        let words = [
            MAGIC, VERSION, self.home, one, two, self.first, self.count, low, high, kept_low,
            kept_high,
        ];
        let [w0, w1, w2, w3, w4, w5, w6, w7, w8, w9, w10] = words;
        [w0, w1, w2, w3, w4, w5, w6, w7, w8, w9, w10, sum(&words)]
    }

    /// Relit une fiche ; `None` : absente, abîmée, ou aux places
    /// impossibles.
    #[must_use]
    pub fn decode(words: &[u32; Self::WORDS]) -> Option<Self> {
        let [
            magic,
            version,
            home,
            one,
            two,
            first,
            count,
            low,
            high,
            kept_low,
            kept_high,
            check,
        ] = *words;
        let body = words.split_last()?.1;
        let record = Self {
            home,
            images: [one, two],
            first,
            count,
            entry: u64::from(high) << 32 | u64::from(low),
            kept: u64::from(kept_high) << 32 | u64::from(kept_low),
        };
        let sound =
            (magic, version) == (MAGIC, VERSION) && check == sum(body) && record.is_possible();
        sound.then_some(record)
    }

    /// Vrai si les places sont de celles qu'un [`crate::Plan`] choisit : nos
    /// entrées dans la table et dans la table gardée, nos images dedans,
    /// celle du micrologiciel, de la même taille, dehors.
    #[must_use]
    pub fn is_possible(&self) -> bool {
        let first = u64::from(self.first);
        let end = first.saturating_add(u64::from(self.count));
        let [one, two] = self.images.map(|image| u64::from(image) / PAGE);
        // Après la seconde image, il n'y a que sa garde.
        let pages = end.saturating_sub(GUARD_PAGES).saturating_sub(two);
        let home = u64::from(self.home) / PAGE;
        u64::from(self.count) <= SAVED
            && end <= ENTRIES
            && first < one
            && one < two
            && pages != 0
            && (home.saturating_add(pages) <= first || home >= end)
    }

    /// Ce qu'il y a à défaire, d'après l'adresse demandée et l'adresse
    /// montrée, et la première entrée de table telle qu'elle est.
    #[must_use]
    pub fn recovery(&self, (armed, live): (u32, u32), entry: u64) -> Recovery {
        if entry != self.entry {
            Recovery::Nothing
        } else if self.images.contains(&armed) || self.images.contains(&live) {
            // Une bascule peut être en route, dans un sens ou dans l'autre.
            Recovery::Surface
        } else if (armed, live) == (self.home, self.home) {
            Recovery::Table
        } else {
            Recovery::Nothing
        }
    }
}

/// Somme de la table gardée, entrée après entrée : FNV-1a, 64 bits.
pub fn table_sum(entries: impl Iterator<Item = u64>) -> u64 {
    entries.fold(0xCBF2_9CE4_8422_2325, |sum, entry| {
        (sum ^ entry).wrapping_mul(0x0100_0000_01B3)
    })
}

/// Somme FNV-1a sur les mots.
fn sum(words: &[u32]) -> u32 {
    words.iter().fold(0x811C_9DC5, |sum, word| {
        (sum ^ word).wrapping_mul(0x0100_0193)
    })
}
