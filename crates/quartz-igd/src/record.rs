//! La fiche de reprise : ce qu'un pilote relancé doit savoir pour défaire
//! ce que le précédent a laissé.
//!
//! Écrite avant la première entrée de table changée, une fois la table
//! d'avant gardée. La mémoire volée survit à un redémarrage : une fiche
//! juste peut dater d'un autre démarrage. Elle ne vaut donc que si la table
//! porte encore ce que nous y avions écrit.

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
const VERSION: u32 = 1;

impl Record {
    /// Mots d'une fiche.
    pub const WORDS: usize = 10;

    /// La fiche en mots, le dernier étant leur somme.
    #[must_use]
    pub fn encode(&self) -> [u32; Self::WORDS] {
        let [one, two] = self.images;
        let [a, b, c, d, e, f, g, h] = self.entry.to_le_bytes();
        let words = [
            MAGIC,
            VERSION,
            self.home,
            one,
            two,
            self.first,
            self.count,
            u32::from_le_bytes([a, b, c, d]),
            u32::from_le_bytes([e, f, g, h]),
        ];
        let [w0, w1, w2, w3, w4, w5, w6, w7, w8] = words;
        [w0, w1, w2, w3, w4, w5, w6, w7, w8, sum(&words)]
    }

    /// Relit une fiche ; `None` : absente ou abîmée.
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
            check,
        ] = *words;
        let body = words.split_last()?.1;
        ((magic, version) == (MAGIC, VERSION) && check == sum(body)).then_some(Self {
            home,
            images: [one, two],
            first,
            count,
            entry: u64::from(high) << 32 | u64::from(low),
        })
    }

    /// Ce qu'il y a à défaire, d'après l'adresse montrée et la première
    /// entrée de table telle qu'elle est.
    #[must_use]
    pub fn recovery(&self, surface: u32, entry: u64) -> Recovery {
        if entry != self.entry {
            Recovery::Nothing
        } else if self.images.contains(&surface) {
            Recovery::Surface
        } else if surface == self.home {
            Recovery::Table
        } else {
            Recovery::Nothing
        }
    }
}

/// Somme FNV-1a sur les mots.
fn sum(words: &[u32]) -> u32 {
    words.iter().fold(0x811C_9DC5, |sum, word| {
        (sum ^ word).wrapping_mul(0x0100_0193)
    })
}
