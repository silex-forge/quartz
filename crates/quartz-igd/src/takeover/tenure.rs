//! Côté gestionnaire : la table et l'adresse montrée, tenues pour le pilote
//! et reprises dès qu'il se tait.

use super::{Attempt, Doubt, Judged, Kept, Memory, Stuck, Surface, Undone};
use crate::{Clock, Registers};

/// Ce qu'une image montrée tient sans nouvelle du pilote : 2 s.
pub const TENURE_NS: u64 = 2_000_000_000;
/// Essais de rendre l'écran et la table, au plus ; après quoi l'état laissé
/// se dit, et plus rien ne s'écrit de soi-même.
pub const TRIES: u32 = 10;
/// Entre deux essais : 200 ms.
pub const RETRY_NS: u64 = 200_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Prêtes ; à rendre à cette heure. `None` : aucune image à nous n'a été
    /// montrée, rien ne presse.
    Held(Option<u64>),
    /// À rendre : le prochain essai, et combien ont échoué.
    Leaving { at: u64, tries: u32 },
    /// Rendues, ou abandonnées.
    Over,
}

/// Deux images prêtées à un pilote, et tout ce qu'il faut pour les reprendre
/// sans lui.
#[derive(Debug)]
pub struct Tenure<'k> {
    attempt: Attempt<'k>,
    phase: Phase,
    given: Option<Result<Undone, Stuck>>,
}

impl<'k> Tenure<'k> {
    /// Prend l'écran jugé. Sur [`Doubt`], rien n'est à prêter, et ce qui a
    /// été touché se rend par [`Self::tick`].
    pub(crate) fn begin(
        judged: Judged,
        board: &mut (impl Registers + Memory + Clock),
        kept: &'k Kept,
    ) -> (Self, Result<(), Doubt>) {
        let (attempt, ready) = judged.take(board, kept);
        let phase = match ready {
            Ok(()) => Phase::Held(None),
            Err(_) => Phase::Leaving {
                at: board.now().unwrap_or(0),
                tries: 0,
            },
        };
        let tenure = Self {
            attempt,
            phase,
            given: None,
        };
        (tenure, ready)
    }

    /// L'heure où appeler [`Self::tick`] au plus tard ; `None` : rien à
    /// faire.
    #[must_use]
    pub const fn deadline(&self) -> Option<u64> {
        match self.phase {
            Phase::Held(until) => until,
            Phase::Leaving { at, .. } => Some(at),
            Phase::Over => None,
        }
    }

    /// Ce que le dernier essai de rendre a donné.
    #[must_use]
    pub const fn given(&self) -> Option<Result<Undone, Stuck>> {
        self.given
    }

    /// Le pilote demande l'image à `surface`. Celle du micrologiciel : tout
    /// est rendu, pour de bon. Une des nôtres : montrée si le DMA est
    /// `confined`, ou, déjà à l'écran, gardée sans rien écrire ; l'une et
    /// l'autre valent signe de vie. Tout le reste est refusé.
    pub fn show(
        &mut self,
        board: &mut (impl Registers + Surface + Memory + Clock),
        pipe: u8,
        surface: u32,
        confined: impl FnOnce() -> bool,
    ) -> bool {
        let Judged {
            firmware, layout, ..
        } = self.attempt.judged;
        if pipe != firmware.pipe as u8 {
            return false;
        }
        if surface == firmware.surface {
            return self.leave(board).is_ok();
        }
        let rank = layout.plan.images.iter().position(|&at| at == surface);
        let (Phase::Held(until), Some(rank), Some(now)) = (self.phase, rank, board.now()) else {
            return false;
        };
        if until.is_some_and(|until| now >= until) || !confined() {
            return false;
        }
        let kept = self.attempt.shows(board, rank);
        let passed = kept || self.attempt.show(board, rank).is_ok();
        // Même refusée, la demande a pu passer : le temps court.
        self.phase = Phase::Held(if passed || until.is_none() {
            Some(now.saturating_add(TENURE_NS))
        } else {
            until
        });
        passed
    }

    /// Rend tout maintenant, quoi que fasse le pilote.
    ///
    /// # Errors
    ///
    /// [`Stuck`] ; [`Self::tick`] réessaie, [`TRIES`] fois en tout.
    pub fn leave(
        &mut self,
        board: &mut (impl Registers + Surface + Memory + Clock),
    ) -> Result<Undone, Stuck> {
        let tries = match self.phase {
            Phase::Leaving { tries, .. } => tries.saturating_add(1),
            Phase::Held(_) => 1,
            Phase::Over => TRIES,
        };
        let given = self.attempt.undo(board);
        self.phase = if given.is_ok() || tries >= TRIES {
            Phase::Over
        } else {
            Phase::Leaving {
                at: board.now().unwrap_or(0).saturating_add(RETRY_NS),
                tries,
            }
        };
        self.given = Some(given);
        given
    }

    /// Rend l'écran si le pilote se tait depuis trop longtemps, ou réessaie.
    /// Une horloge qui ne répond pas ne fait gagner de temps à personne.
    /// Rend l'issue une fois qu'elle est définitive.
    pub fn tick(
        &mut self,
        board: &mut (impl Registers + Surface + Memory + Clock),
    ) -> Option<Result<Undone, Stuck>> {
        let due = self.deadline()?;
        if board.now().is_some_and(|now| now < due) {
            return None;
        }
        let given = self.leave(board);
        (self.phase == Phase::Over).then_some(given)
    }
}
