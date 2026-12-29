//! La mémoire volée : ce que le micrologiciel prend à la mémoire vive pour
//! la carte, et où le processeur l'atteint directement.
//!
//! Depuis cette génération, sa place se lit dans les registres de la carte
//! et non plus dans l'espace de configuration. La table globale (8 Mio)
//! est juste avant. Passer par le BAR peut figer ces puces (contournement
//! 22018444074 de Linux) : on n'y va qu'en direct, et seulement si le
//! micrologiciel dit l'avoir permis.

use crate::{Abstain, Registers, regs};

const MIB: u64 = 1 << 20;
/// Octets de la table globale : 8 Mio, toujours.
pub const TABLE_BYTES: u64 = 8 * MIB;
/// Ce qu'on laisse sous la partie réservée que dit
/// [`regs::STOLEN_RESERVED`] : la carte peut y ranger d'autres données que
/// ses registres ne disent qu'une fois réveillée.
const MARGIN: u64 = 16 * MIB;

/// Où est la mémoire volée, en adresses physiques.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stolen {
    /// La table globale, 8 Mio.
    pub table: u64,
    /// La mémoire volée, juste après.
    pub data: u64,
    /// Octets utilisables depuis `data` : sans le haut réservé à la carte.
    pub bytes: u64,
}

/// Lit la place de la mémoire volée.
///
/// # Errors
///
/// [`Abstain::StolenClosed`], [`Abstain::StolenUnknown`].
pub fn stolen(card: &mut impl Registers) -> Result<Stolen, Abstain> {
    if card.read(regs::STOLEN_ACCESS) != 1 {
        return Err(Abstain::StolenClosed);
    }
    let sizes = card.read(regs::GGC);
    if sizes & 0xC0 != 0xC0 {
        return Err(Abstain::StolenUnknown);
    }
    let field = u64::from(sizes >> 8 & 0xFF);
    let size = match field {
        0..=4 => field.wrapping_mul(32 * MIB),
        0xF0..=0xFE => field.wrapping_sub(0xEF).wrapping_mul(4 * MIB),
        _ => return Err(Abstain::StolenUnknown),
    };
    let mut wide = |register: u32| {
        let low = u64::from(card.read(register));
        let high = u64::from(card.read(register.wrapping_add(4)));
        high << 32 | low
    };
    let below = !(MIB.wrapping_sub(1));
    let (table, data) = (wide(regs::GSMBASE) & below, wide(regs::DSMBASE) & below);
    // La carte dit où commence ce qu'elle se réserve, et combien : on ne la
    // croit que si c'est tout le haut de la mémoire volée, et rien d'autre.
    let reserved = wide(regs::STOLEN_RESERVED);
    let start = reserved & regs::STOLEN_RESERVED_BASE;
    let length = MIB << (reserved >> 7 & 3);
    let bytes = start.saturating_sub(data).saturating_sub(MARGIN);
    let sound = table != 0
        && bytes != 0
        && reserved & 1 != 0
        && start.checked_add(length) == data.checked_add(size)
        && table.checked_add(TABLE_BYTES) == Some(data)
        && data
            .checked_add(size)
            .is_some_and(|end| end <= regs::PTE_ADDRESS);
    sound
        .then_some(Stolen { table, data, bytes })
        .ok_or(Abstain::StolenUnknown)
}

/// [`stolen`], pour une carte dont rien n'est encore connu : d'une autre version que celle
/// que l'on comprend, rien de plus n'est lu.
///
/// # Errors
///
/// [`Abstain::Unreachable`], [`Abstain::Version`], et celles de [`stolen`].
pub fn situate(card: &mut impl Registers) -> Result<Stolen, Abstain> {
    crate::screen::known(card)?;
    stolen(card)
}

impl Stolen {
    /// Le décalage dans la mémoire volée utilisable que désigne une entrée
    /// de table ; `None` : absente, ou ailleurs.
    #[must_use]
    pub fn locate(&self, entry: u64) -> Option<u64> {
        if entry & regs::PTE_PRESENT == 0 {
            return None;
        }
        (entry & regs::PTE_ADDRESS)
            .checked_sub(self.origin(entry))
            .filter(|&offset| offset < self.bytes)
    }

    /// L'entrée de table de la page à `offset`, de la même sorte que
    /// `like` : on parle à la carte comme le micrologiciel l'a fait.
    #[must_use]
    pub fn entry(&self, like: u64, offset: u64) -> Option<u64> {
        let address = self.origin(like).checked_add(offset)?;
        (offset < self.bytes && address & !regs::PTE_ADDRESS == 0)
            .then_some(like & !regs::PTE_ADDRESS | address)
    }

    /// L'adresse de `data` telle qu'une entrée de cette sorte l'écrit.
    const fn origin(&self, entry: u64) -> u64 {
        if entry & regs::PTE_LOCAL != 0 {
            TABLE_BYTES
        } else {
            self.data
        }
    }
}
