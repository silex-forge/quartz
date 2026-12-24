//! Banc d'essai de Quartz : un générateur déterministe et des campagnes de
//! fuzzing sans dépendance tierce.
//!
//! Une campagne rejoue un corps de test sur des graines dérivées d'une
//! graine de base. Si le corps panique, la graine fautive est imprimée avec
//! la commande qui la rejoue.
//!
//! Une campagne **guidée** ([`guided`]) garde un corpus : une entrée qui
//! atteint une marque jamais vue y entre, et les suivantes en sont des
//! mutations. Les marques sont **déclarées à la main** par le corps
//! ([`Marks::mark`]) : ce n'est pas la couverture du code mesurée par le
//! compilateur. Celle-ci demanderait une instrumentation (`sancov`,
//! `-C instrument-coverage`) dont le support d'exécution est du C
//! (`compiler-rt`) ou des symboles exportés par du code `unsafe` : refusé
//! ici.
//!
//! Variables d'environnement :
//! - `QUARTZ_FUZZ_CASES` : nombre de cas par campagne (20 000 par défaut,
//!   20 sous Miri, où chaque cas coûte mille fois plus) ;
//! - `QUARTZ_FUZZ_SEED` : rejoue cette seule graine (décimale ou `0x…`) ;
//!   pour une campagne guidée, c'est la graine de toute la campagne ;
//! - `QUARTZ_FUZZ_INPUT` : rejoue cette seule entrée (hexadécimal) dans
//!   les campagnes guidées.
#![forbid(unsafe_code)]

use std::collections::BTreeSet;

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

/// Marques atteintes par une entrée d'une campagne guidée.
#[derive(Debug, Default)]
pub struct Marks {
    hit: BTreeSet<u64>,
}

impl Marks {
    /// Déclare la marque `value` atteinte : un état, une branche ou une
    /// sortie que le corps observe.
    pub fn mark(&mut self, value: u64) {
        // Borne : un corps qui marquerait une valeur par entrée ferait
        // grossir le relevé sans fin.
        if self.hit.len() < MAX_MARKS_PER_INPUT {
            self.hit.insert(value);
        }
    }
}

/// Plus grand nombre de marques relevées pour une entrée.
const MAX_MARKS_PER_INPUT: usize = 4096;
/// Plus grand nombre de marques distinctes d'une campagne.
const MAX_MARKS: usize = 1 << 20;
/// Plus grand corpus ; au-delà, une entrée nouvelle en remplace une autre.
const MAX_CORPUS: usize = 4096;

/// Bilan d'une campagne guidée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guided {
    /// Entrées jouées.
    pub cases: u64,
    /// Entrées gardées au corpus.
    pub corpus: usize,
    /// Marques distinctes atteintes.
    pub marks: usize,
}

/// Imprime l'entrée d'un cas guidé qui panique.
struct InputReport<'a> {
    name: &'a str,
    input: &'a [u8],
}

impl Drop for InputReport<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let hex: String = self
                .input
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            eprintln!(
                "{} : échec sur l'entrée {hex} ; pour rejouer : QUARTZ_FUZZ_INPUT={hex}",
                self.name
            );
        }
    }
}

fn hex_input() -> Option<Vec<u8>> {
    let text = std::env::var("QUARTZ_FUZZ_INPUT").ok()?;
    let text = text.trim();
    let digits: Vec<u32> = text.chars().map_while(|c| c.to_digit(16)).collect();
    if digits.len() != text.chars().count() || !digits.len().is_multiple_of(2) {
        eprintln!("QUARTZ_FUZZ_INPUT={text:?} : hexadécimal illisible");
        std::process::exit(2);
    }
    Some(
        digits
            .chunks(2)
            .map(|pair| {
                let value = pair.iter().fold(0_u32, |value, digit| {
                    value.wrapping_mul(16).wrapping_add(*digit)
                });
                u8::try_from(value).unwrap_or(0)
            })
            .collect(),
    )
}

/// Mute `input` : quelques retouches parmi inversion d'un bit, octet
/// remplacé (quelconque ou du dictionnaire), insertion, ajout en fin,
/// suppression,
/// répétition d'une plage, greffe d'une autre entrée du corpus.
fn mutate(
    rng: &mut XorShift,
    input: &mut Vec<u8>,
    corpus: &[Vec<u8>],
    dictionary: &[u8],
    max_len: usize,
) {
    let pick = |rng: &mut XorShift| {
        if !dictionary.is_empty() && rng.chance(1, 2) {
            dictionary
                .get(rng.index(dictionary.len()))
                .copied()
                .unwrap_or(0)
        } else {
            rng.byte()
        }
    };
    // Une seule retouche une fois sur deux : une entrée qui est allée loin
    // ne doit pas être défaite par la retouche suivante.
    let extra = if rng.chance(1, 2) { 0 } else { rng.below(3) };
    for _ in 0..=extra {
        let at = rng.index(input.len().max(1));
        match rng.below(8) {
            7 => {
                let value = pick(rng);
                input.push(value);
            }
            0 => {
                if let Some(byte) = input.get_mut(at) {
                    *byte ^= 1 << rng.below(8);
                }
            }
            1 | 2 => {
                let value = pick(rng);
                match input.get_mut(at) {
                    Some(byte) => *byte = value,
                    None => input.push(value),
                }
            }
            3 => {
                let value = pick(rng);
                let at = rng.index(input.len().saturating_add(1));
                input.insert(at, value);
            }
            4 => {
                if at < input.len() {
                    input.remove(at);
                }
            }
            5 => {
                let len = rng.index(input.len().saturating_sub(at).min(8).saturating_add(1));
                let range: Vec<u8> = input.iter().skip(at).take(len).copied().collect();
                input.splice(at..at, range);
            }
            _ => {
                if let Some(other) = corpus.get(rng.index(corpus.len())) {
                    let from = rng.index(other.len().max(1));
                    input.truncate(at);
                    input.extend(other.iter().skip(from));
                }
            }
        }
    }
    input.truncate(max_len);
}

/// Campagne guidée de `cases` entrées, de graine `seed`.
fn guided_with(
    name: &str,
    cases: u64,
    seed: u64,
    dictionary: &[u8],
    max_len: usize,
    mut body: impl FnMut(&[u8], &mut Marks),
) -> Guided {
    let mut rng = XorShift::new(seed);
    let mut corpus: Vec<Vec<u8>> = vec![Vec::new()];
    let mut known: BTreeSet<u64> = BTreeSet::new();
    for _ in 0..cases {
        // Une fois sur deux la dernière entrée gardée : c'est elle qui est
        // allée le plus loin.
        let chosen = if rng.chance(1, 2) {
            corpus.len().saturating_sub(1)
        } else {
            rng.index(corpus.len())
        };
        let mut input = corpus.get(chosen).cloned().unwrap_or_default();
        mutate(&mut rng, &mut input, &corpus, dictionary, max_len);
        let mut marks = Marks::default();
        {
            let _report = InputReport {
                name,
                input: &input,
            };
            body(&input, &mut marks);
        }
        let before = known.len();
        if known.len() < MAX_MARKS {
            known.extend(marks.hit);
        }
        if known.len() > before {
            if corpus.len() < MAX_CORPUS {
                corpus.push(input);
            } else if let Some(slot) = corpus.get_mut(rng.index(MAX_CORPUS)) {
                *slot = input;
            }
        }
    }
    Guided {
        cases,
        corpus: corpus.len(),
        marks: known.len(),
    }
}

/// Campagne guidée par des marques déclarées : `body` reçoit une entrée
/// d'au plus `max_len` octets et déclare ce qu'elle atteint ; une entrée
/// qui atteint une marque nouvelle entre au corpus, dont les suivantes
/// sont des mutations. `dictionary` : octets qui comptent pour le
/// protocole, tirés une fois sur deux.
///
/// Avec `QUARTZ_FUZZ_INPUT`, seule cette entrée est jouée.
///
/// # Panics
///
/// Si `body` panique : l'entrée fautive est imprimée avant.
pub fn guided(
    name: &str,
    dictionary: &[u8],
    max_len: usize,
    mut body: impl FnMut(&[u8], &mut Marks),
) -> Guided {
    if let Some(input) = hex_input() {
        let mut marks = Marks::default();
        let _report = InputReport {
            name,
            input: &input,
        };
        body(&input, &mut marks);
        return Guided {
            cases: 1,
            corpus: 1,
            marks: marks.hit.len(),
        };
    }
    let cases = number("QUARTZ_FUZZ_CASES").unwrap_or(DEFAULT_CASES);
    let seed = number("QUARTZ_FUZZ_SEED").unwrap_or_else(|| {
        name.bytes().fold(0xCBF2_9CE4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3)
        })
    });
    guided_with(name, cases, seed, dictionary, max_len, body)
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

    /// Cible jouet : un mot de six octets, reconnu préfixe par préfixe.
    fn depth(input: &[u8]) -> usize {
        input
            .iter()
            .zip(b"QUARTZ")
            .take_while(|(a, b)| a == b)
            .count()
    }

    #[test]
    #[cfg_attr(miri, ignore = "campagne trop longue sous Miri")]
    fn guided_campaign_reaches_what_chance_cannot() {
        // Au hasard : une chance sur 2⁴⁸ par entrée. Guidée par la
        // profondeur atteinte : quelques dizaines de milliers d'entrées.
        let mut found = false;
        let run = guided_with("jouet", 400_000, 1, &[], 16, |input, marks| {
            let depth = depth(input);
            marks.mark(depth as u64);
            found |= depth == 6;
        });
        assert!(found, "mot jamais atteint : {run:?}");
        assert_eq!(run.marks, 7);
        assert!(run.corpus >= 7);
    }

    #[test]
    #[cfg_attr(miri, ignore = "campagne trop longue sous Miri")]
    fn without_marks_the_same_campaign_finds_nothing() {
        let mut found = false;
        let run = guided_with("jouet", 400_000, 1, &[], 16, |input, _| {
            found |= depth(input) == 6;
        });
        assert!(!found);
        assert_eq!(run.corpus, 1);
        assert_eq!(run.marks, 0);
    }

    #[test]
    fn guided_inputs_respect_the_length_bound() {
        let run = guided_with("borne", 2_000, 3, b"ab", 5, |input, marks| {
            assert!(input.len() <= 5);
            marks.mark(input.len() as u64);
        });
        assert_eq!(run.cases, 2_000);
        assert!(run.marks <= 6);
    }

    #[test]
    fn guided_campaign_is_deterministic() {
        let trace = |seed| {
            let mut all = Vec::new();
            guided_with("trace", 300, seed, b"x", 8, |input, marks| {
                marks.mark(input.len() as u64);
                all.push(input.to_vec());
            });
            all
        };
        assert_eq!(trace(5), trace(5));
        assert_ne!(trace(5), trace(6));
    }
}

/// Ce que `text` laisse voir de `secret` (nom de réseau, clé, trame) : tel
/// quel, échappé comme `Debug` le fait, en liste décimale ou hexadécimale,
/// en hexadécimal collé ou séparé. Faux pour un secret vide.
///
/// Une fuite partielle compte : quatre octets qui se suivent
/// suffisent (un bout de nom, quatre octets d'une adresse). Les trois
/// premiers octets d'une adresse (le constructeur) peuvent s'écrire ; pour
/// juger ses trois derniers seuls, les donner à part.
#[must_use]
pub fn leaks(text: &[u8], secret: &[u8]) -> bool {
    if secret.is_empty() {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    // Les listes de `Debug`, d'un seul tenant ou une valeur par ligne.
    let tight: Vec<u8> = lower
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    secret
        .windows(secret.len().min(FRAGMENT))
        .any(|part| shows(&lower, &tight, part))
}

/// Octets de suite d'un secret qui font une fuite.
const FRAGMENT: usize = 4;

/// `text` porte-t-il `needle` ? Le premier octet d'abord : sous Miri, c'est
/// ce qui coûte.
fn holds(text: &[u8], needle: &[u8]) -> bool {
    let Some((first, rest)) = needle.split_first() else {
        return true;
    };
    text.iter().enumerate().any(|(at, byte)| {
        byte == first
            && text
                .get(at.saturating_add(1)..)
                .is_some_and(|after| after.starts_with(rest))
    })
}

/// Le texte en minuscules `lower`, et sans blancs `tight`, porte-t-il
/// `part`, sous une de ses écritures ?
fn shows(lower: &[u8], tight: &[u8], part: &[u8]) -> bool {
    let join = |separator: &str, one: fn(&u8) -> String| {
        part.iter().map(one).collect::<Vec<_>>().join(separator)
    };
    let lists: [fn(&u8) -> String; 5] = [
        |byte| byte.to_string(),
        |byte| format!("{byte:x}"),
        |byte| format!("{byte:02x}"),
        |byte| format!("{byte:#x}"),
        |byte| format!("{byte:#04x}"),
    ];
    holds(lower, &part.to_ascii_lowercase())
        || holds(
            lower,
            part.escape_ascii()
                .to_string()
                .to_ascii_lowercase()
                .as_bytes(),
        )
        || lists
            .iter()
            .any(|one| holds(tight, join(",", *one).as_bytes()))
        || [":", "-", "", " "].iter().any(|separator| {
            holds(
                lower,
                join(separator, |byte| format!("{byte:02x}")).as_bytes(),
            )
        })
}

#[cfg(test)]
mod leaks_tests {
    use super::leaks;

    #[test]
    fn every_way_to_write_a_secret_is_seen() {
        let secret = [0x0A, 0xBC, 0x7F];
        for text in [
            "x 0a:bc:7f".to_owned(),
            "0A-BC-7F".to_owned(),
            "0abc7f".to_owned(),
            format!("{secret:?}"),
            format!("{secret:x?}"),
            format!("{secret:#x?}"),
            format!("{secret:#?}"),
        ] {
            assert!(leaks(text.as_bytes(), &secret), "{text}");
        }
        assert!(leaks(b"network \"maison\"", b"maison"));
        assert!(leaks(b"a\\x1b[2Jb", b"a\x1b[2Jb"));
        assert!(!leaks(b"aa:bb:cc:xx:xx:xx, name of 6 bytes", b"maison"));
        assert!(!leaks(b"rien", b""));
    }

    /// Une fuite partielle : quatre octets d'une adresse, un fragment de
    /// nom. Les trois octets du fabricant, seuls permis, n'en sont pas une.
    #[test]
    fn a_part_of_a_secret_is_seen() {
        let address = [0x02, 0xA1, 0xB2, 0xC3, 0xD4, 0xE5];
        for text in [
            "02:a1:b2:c3:xx:xx",
            "xx:xx:b2:c3:d4:e5",
            "a1b2c3d4",
            "[161, 178, 195, 212, 0]",
        ] {
            assert!(leaks(text.as_bytes(), &address), "{text}");
        }
        assert!(!leaks(b"02:a1:b2:xx:xx:xx", &address));
        assert!(leaks(b"network \"mais...\"", b"maison"));
        assert!(leaks(b"...ison", b"maison"));
        assert!(!leaks(b"son", b"maison"));
    }
}
