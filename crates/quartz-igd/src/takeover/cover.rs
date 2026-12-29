//! Le compte des effacements d'un prêt, pour les constructions d'essai : chacun
//! a-t-il pris toute la mémoire, chaque mot une fois ? Vérifié à part de [`Loan`],
//! qui les ordonne : c'est lui que l'essai juge.
//!
//! [`Loan`]: super::Loan

use super::SLICE;

/// Les effacements, tranche après tranche. Une anomalie condamne toute la passe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cover {
    /// Mots de la mémoire prêtée.
    words: u64,
    /// Une passe est commencée, et n'est pas finie.
    open: bool,
    /// Le premier mot que la tranche suivante doit prendre.
    next: u64,
    /// Mots relus à zéro depuis le début de la passe.
    zeros: u64,
    /// Une tranche de cette passe n'était pas celle attendue.
    odd: bool,
    /// Passes sans anomalie.
    pub whole: u64,
    /// Celles de `whole` où un mot, et un seul, ne s'est pas relu à zéro.
    pub missed: u64,
    /// Passes finies avec une anomalie.
    pub irregular: u64,
}

impl Cover {
    /// Pour une mémoire de `words` mots ; rien n'est commencé.
    #[must_use]
    pub const fn new(words: u64) -> Self {
        Self {
            words,
            open: false,
            next: 0,
            zeros: 0,
            odd: false,
            whole: 0,
            missed: 0,
            irregular: 0,
        }
    }

    /// Une passe est-elle en cours ? Sinon, la tranche suivante en commence une.
    #[must_use]
    pub const fn open(&self) -> bool {
        self.open
    }

    /// `count` mots à partir de `from` ont été effacés, `zeros` relus à zéro. La
    /// passe finit avec la tranche qui atteint le dernier mot.
    pub fn slice(&mut self, from: u64, count: u64, zeros: u64) {
        if !self.open {
            (self.open, self.next, self.zeros, self.odd) = (true, 0, 0, false);
        }
        let expected = SLICE.min(self.words.saturating_sub(self.next));
        self.odd |= from != self.next || count == 0 || count != expected;
        self.next = from.saturating_add(count);
        self.zeros = self.zeros.saturating_add(zeros);
        if self.next < self.words {
            return;
        }
        self.open = false;
        if self.odd {
            self.irregular = self.irregular.saturating_add(1);
            return;
        }
        self.whole = self.whole.saturating_add(1);
        if self.zeros.checked_add(1) == Some(self.words) {
            self.missed = self.missed.saturating_add(1);
        }
    }
}
