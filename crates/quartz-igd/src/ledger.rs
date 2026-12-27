//! Poser nos entrées de table et les défaire, de façon qu'un pilote mort
//! n'importe où laisse de quoi tout rendre.
//!
//! À la pose : la table d'avant est gardée, puis la fiche écrite, puis nos
//! entrées, de la première à la dernière. Au retour : de la dernière à la
//! première, puis la fiche effacée. La première entrée est donc la nôtre
//! tant qu'il reste une chose à défaire, et c'est elle que
//! [`Record::recovery`] regarde.
//!
//! **Pas d'invalidation.** Aucun registre ne demande à la carte d'oublier
//! d'anciennes entrées. Pour ces puces, i915 (`gen8_ggtt_invalidate`) n'écrit
//! pas non plus `GFX_FLSH_CNTL` quand la table est projetée sans cache,
//! comme ici : la seule invalidation qu'il fasse s'adresse au
//! microcontrôleur, que nous ne chargeons pas. Écrire de plus dans une carte
//! allumée, là où son propre pilote ne le fait pas, serait un risque et non
//! une prudence. Nos entrées sont loin de ce que l'affichage lit
//! ([`crate::GUARD_PAGES`]), et ne sont posées qu'une fois par démarrage du
//! pilote.

use crate::{Plan, Record, Stolen, plan::top, record::table_sum};

/// Lire la table d'adresses.
pub trait Entries {
    /// L'entrée `index` de la table.
    fn entry(&mut self, index: u32) -> u64;
}

/// La table d'adresses et la mémoire volée, par mots de 64 bits.
pub trait Memory: Entries {
    /// Écrit l'entrée `index` de la table.
    fn set_entry(&mut self, index: u32, value: u64);
    /// Le mot à `offset` de la mémoire volée.
    fn load(&mut self, offset: u64) -> u64;
    /// Écrit le mot à `offset` de la mémoire volée.
    fn store(&mut self, offset: u64, value: u64);
    /// Ce qui est écrit avant est visible avant ce qui l'est après.
    fn settle(&mut self);
}

/// La fiche laissée par un pilote d'avant, si elle est entière.
pub fn left(memory: &mut impl Memory, stolen: &Stolen) -> Option<Record> {
    let (_, at) = top(stolen)?;
    let mut words = [0; Record::WORDS];
    for (pair, offset) in words.chunks_mut(2).zip((at..).step_by(8)) {
        let word = memory.load(offset).to_le_bytes();
        for (half, bytes) in pair.iter_mut().zip(word.as_chunks::<4>().0) {
            *half = u32::from_le_bytes(*bytes);
        }
    }
    Record::decode(&words)
}

fn write(memory: &mut impl Memory, at: u64, words: [u32; Record::WORDS]) {
    for (pair, offset) in words.as_chunks::<2>().0.iter().zip((at..).step_by(8)) {
        let [low, high] = *pair;
        memory.store(offset, u64::from(high) << 32 | u64::from(low));
    }
    memory.settle();
}

/// Pose les entrées de `plan` ; `home` est l'adresse graphique de l'image
/// du micrologiciel. Faux : une entrée ne se relit pas comme elle a été
/// écrite, à défaire par [`give_back`].
pub fn install(memory: &mut impl Memory, stolen: &Stolen, plan: &Plan, home: u32) -> bool {
    let [one, two] = plan.images;
    let Some(entry) = plan.entry(stolen, 0) else {
        return false;
    };
    // Une fiche d'avant ne vaut plus rien dès que la table gardée change.
    write(memory, plan.record, [0; Record::WORDS]);
    let entries = || (0..plan.count).zip(plan.first..);
    let kept = table_sum(
        entries()
            .zip((plan.saved..).step_by(8))
            .map(|((_, index), at)| {
                let kept = memory.entry(index);
                memory.store(at, kept);
                kept
            }),
    );
    memory.settle();
    let record = Record {
        home,
        images: [one.surface, two.surface],
        first: plan.first,
        count: plan.count,
        entry,
        kept,
    };
    write(memory, plan.record, record.encode());
    let mut sound = true;
    for (rank, index) in entries() {
        let Some(value) = plan.entry(stolen, rank) else {
            sound = false;
            break;
        };
        memory.set_entry(index, value);
        sound &= memory.entry(index) == value;
    }
    memory.settle();
    sound
}

/// Rend les entrées que dit `record` telles qu'elles étaient, puis efface
/// la fiche. L'écran ne doit plus lire nos images. Faux : la table n'est
/// pas celle d'avant, et la fiche reste ; si la fiche est impossible ou la
/// table gardée abîmée, rien n'est écrit.
pub fn give_back(memory: &mut impl Memory, stolen: &Stolen, record: &Record) -> bool {
    let Some((saved, at)) = top(stolen) else {
        return false;
    };
    if !record.is_possible() {
        return false;
    }
    let at_rank = |rank: u32| saved.saturating_add(u64::from(rank).saturating_mul(8));
    let ranks = 0..record.count;
    if table_sum(ranks.clone().map(|rank| memory.load(at_rank(rank)))) != record.kept {
        return false;
    }
    let sound = ranks.rev().all(|rank| {
        let kept = memory.load(at_rank(rank));
        // Sans débordement : `is_possible`.
        let index = record.first.saturating_add(rank);
        memory.set_entry(index, kept);
        // Une entrée qui résiste arrête tout : la première reste la nôtre,
        // et le pilote suivant sait qu'il reste à défaire.
        memory.entry(index) == kept
    });
    memory.settle();
    if sound {
        write(memory, at, [0; Record::WORDS]);
    }
    sound
}
