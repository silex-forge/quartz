//! La fiche de reprise : ce qu'un pilote relancé ne peut pas relire de la
//! carte.
//!
//! La mémoire volée peut survivre à un redémarrage : une fiche entière peut
//! dater d'un autre démarrage. Elle ne prouve donc rien seule. Elle dit
//! quand, sur quel tuyau et avec quels réglages l'écran a été repris ; le
//! pilote relancé vérifie que la carte et la table disent la même chose
//! avant d'écrire quoi que ce soit.

use crate::screen::KEPT;

/// La fiche.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record {
    /// L'heure de la reprise, comptée depuis le démarrage.
    pub stamp: u64,
    /// Rang du tuyau.
    pub pipe: u32,
    /// Adresse graphique de l'image du micrologiciel.
    pub home: u32,
    /// La première entrée de table de cette image.
    pub like: u64,
    /// Les réglages sous lesquels cette image se lit.
    pub kept: [u32; KEPT.len()],
    /// Somme de la table gardée, entrée après entrée ([`table_sum`]).
    pub sum: u64,
}

const MAGIC: u32 = u32::from_le_bytes(*b"QIGD");
const VERSION: u32 = 3;

const fn halves(word: u64) -> [u32; 2] {
    let [a, b, c, d, e, f, g, h] = word.to_le_bytes();
    [
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
    ]
}

const fn whole(low: u32, high: u32) -> u64 {
    (high as u64) << 32 | low as u64
}

impl Record {
    /// Mots de 64 bits d'une fiche.
    pub const WORDS: usize = 9;

    /// La fiche en mots, le dernier étant leur somme.
    #[must_use]
    pub fn encode(&self) -> [u64; Self::WORDS] {
        let [k0, k1, k2, k3, k4, k5] = self.kept;
        let body = [
            whole(MAGIC, VERSION),
            self.stamp,
            whole(self.pipe, self.home),
            self.like,
            whole(k0, k1),
            whole(k2, k3),
            whole(k4, k5),
            self.sum,
        ];
        let [w0, w1, w2, w3, w4, w5, w6, w7] = body;
        [w0, w1, w2, w3, w4, w5, w6, w7, table_sum(body)]
    }

    /// Relit une fiche ; `None` : absente ou abîmée.
    #[must_use]
    pub fn decode(words: &[u64; Self::WORDS]) -> Option<Self> {
        let [magic, stamp, place, like, k01, k23, k45, sum, check] = *words;
        let [pipe, home] = halves(place);
        let ([k0, k1], [k2, k3], [k4, k5]) = (halves(k01), halves(k23), halves(k45));
        let sound = magic == whole(MAGIC, VERSION)
            && check == table_sum([magic, stamp, place, like, k01, k23, k45, sum]);
        sound.then_some(Self {
            stamp,
            pipe,
            home,
            like,
            kept: [k0, k1, k2, k3, k4, k5],
            sum,
        })
    }
}

/// Somme de mots de 64 bits, l'un après l'autre : FNV-1a.
#[must_use]
pub fn table_sum(words: impl IntoIterator<Item = u64>) -> u64 {
    words.into_iter().fold(0xCBF2_9CE4_8422_2325, |sum, word| {
        (sum ^ word).wrapping_mul(0x0100_0000_01B3)
    })
}
