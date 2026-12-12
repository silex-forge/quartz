//! Banc d'essai de Quartz : un générateur déterministe et des campagnes de
//! fuzzing sans dépendance tierce.
//!
//! Une campagne rejoue un corps de test sur des graines dérivées d'une
//! graine de base. Si le corps panique, la graine fautive est imprimée avec
//! la commande qui la rejoue.
//!
//! Variables d'environnement :
//! - `QUARTZ_FUZZ_CASES` : nombre de cas par campagne (20 000 par défaut,
//!   20 sous Miri, où chaque cas coûte mille fois plus) ;
//! - `QUARTZ_FUZZ_SEED` : rejoue cette seule graine (décimale ou `0x…`).
#![forbid(unsafe_code)]

/// Nombre de cas par défaut d'une campagne.
pub const DEFAULT_CASES: u64 = if cfg!(miri) { 20 } else { 20_000 };

/// Générateur xorshift64* : déterministe, sans état caché, non
/// cryptographique.
#[derive(Debug, Clone)]
pub struct XorShift(u64);

impl XorShift {
    /// Générateur de graine `seed` (une graine nulle est remplacée).
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    /// Mot suivant.
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Mot de 32 bits (moitié haute, la mieux mélangée).
    pub fn next_u32(&mut self) -> u32 {
        u32::try_from(self.next_u64() >> 32).unwrap_or(0)
    }

    /// Mot de 16 bits.
    pub fn next_u16(&mut self) -> u16 {
        u16::try_from(self.next_u64() >> 48).unwrap_or(0)
    }

    /// Octet.
    pub fn byte(&mut self) -> u8 {
        u8::try_from(self.next_u64() >> 56).unwrap_or(0)
    }

    /// Entier dans `0..bound` (`0` si `bound` est nul). Le biais du modulo
    /// est sans importance ici.
    pub fn below(&mut self, bound: u64) -> u64 {
        self.next_u64().checked_rem(bound).unwrap_or(0)
    }

    /// Indice dans `0..bound`.
    pub fn index(&mut self, bound: usize) -> usize {
        let bound = u64::try_from(bound).unwrap_or(u64::MAX);
        usize::try_from(self.below(bound)).unwrap_or(0)
    }

    /// Vrai `numerator` fois sur `denominator`.
    pub fn chance(&mut self, numerator: u64, denominator: u64) -> bool {
        self.below(denominator) < numerator
    }

    /// Remplit `bytes`.
    pub fn fill(&mut self, bytes: &mut [u8]) {
        for byte in bytes {
            *byte = self.byte();
        }
    }
}

/// Imprime la graine d'un cas qui panique.
struct Report<'a> {
    name: &'a str,
    seed: u64,
}

impl Drop for Report<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "{} : échec à la graine {:#x} ; pour rejouer : QUARTZ_FUZZ_SEED={:#x}",
                self.name, self.seed, self.seed
            );
        }
    }
}

fn number(name: &str) -> Option<u64> {
    let text = std::env::var(name).ok()?;
    let text = text.trim();
    let parsed = match text.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => text.parse(),
    };
    match parsed {
        Ok(value) => Some(value),
        // Une variable illisible ne doit pas donner une campagne vide ou
        // réduite en silence.
        Err(_) => {
            eprintln!("{name}={text:?} : nombre illisible");
            std::process::exit(2);
        }
    }
}

/// Graines d'une campagne : celle de `QUARTZ_FUZZ_SEED` seule, sinon
/// `QUARTZ_FUZZ_CASES` graines dérivées du nom de la campagne.
#[must_use]
pub fn seeds(name: &str) -> Vec<u64> {
    if let Some(seed) = number("QUARTZ_FUZZ_SEED") {
        return vec![seed];
    }
    let cases = number("QUARTZ_FUZZ_CASES").unwrap_or(DEFAULT_CASES);
    // FNV-1a du nom : deux campagnes ne rejouent pas les mêmes suites.
    let base = name.bytes().fold(0xCBF2_9CE4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3)
    });
    let mut derive = XorShift::new(base);
    (0..cases).map(|_| derive.next_u64() | 1).collect()
}

/// Rejoue `body` sur chaque graine de la campagne `name`.
///
/// # Panics
///
/// Si `body` panique : la graine fautive est imprimée avant.
pub fn campaign(name: &str, mut body: impl FnMut(&mut XorShift)) {
    let seeds = seeds(name);
    assert!(!seeds.is_empty(), "{name} : campagne vide");
    for seed in seeds {
        let _report = Report { name, seed };
        body(&mut XorShift::new(seed));
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_sequence() {
        let mut a = XorShift::new(42);
        let mut b = XorShift::new(42);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }

    #[test]
    fn zero_seed_is_replaced() {
        assert_ne!(XorShift::new(0).next_u64(), 0);
    }

    #[test]
    fn below_respects_its_bound() {
        let mut rng = XorShift::new(7);
        assert_eq!(rng.below(0), 0);
        for bound in 1..50 {
            assert!(rng.below(bound) < bound);
        }
    }

    #[test]
    fn every_byte_value_is_reached() {
        let mut rng = XorShift::new(1);
        let mut seen = [false; 256];
        for _ in 0..20_000 {
            seen[usize::from(rng.byte())] = true;
        }
        assert!(seen.iter().all(|&s| s));
    }

    #[test]
    fn campaign_runs_distinct_seeds() {
        let seeds = seeds("essai");
        let mut sorted = seeds.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), seeds.len());
        let mut runs = 0_usize;
        campaign("essai", |_| runs += 1);
        assert_eq!(runs, seeds.len());
    }
}
