//! Côté gestionnaire : la table et l'adresse montrée, tenues pour le pilote
//! et reprises dès qu'il se tait.

use super::{Attempt, Doubt, Judged, Kept, Memory, Stuck, Surface, Undone};
use crate::{Clock, Registers};

/// Sans nouvelle du pilote pendant ce temps, le gestionnaire commence à tout
/// rendre : 2 s.
pub const TENURE_NS: u64 = 2_000_000_000;
/// Essais de rendre l'écran et la table, au plus ; après quoi l'état laissé
/// se dit, et plus rien ne s'écrit de soi-même.
pub const TRIES: u32 = 10;
/// Entre deux essais : 200 ms.
pub const RETRY_NS: u64 = 200_000_000;

/// Ce que demande un pilote qui vit et n'a encore rien montré : la dernière
/// page des adresses graphiques, où [`super::home`] n'admet aucune image. Rien
/// n'est écrit.
pub const ALIVE: u32 = 0xFFFF_F000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Prêtes ; à rendre à cette heure.
    Held(u64),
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
    /// Ce qui a été dit de l'issue : une issue provisoire, ou la dernière.
    told: Option<bool>,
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
            // L'heure d'après l'effacement. Sans horloge : à rendre aussitôt.
            Ok(()) => Phase::Held(board.now().map_or(0, |now| now.saturating_add(TENURE_NS))),
            Err(_) => Phase::Leaving {
                at: board.now().unwrap_or(0),
                tries: 0,
            },
        };
        let tenure = Self {
            attempt,
            phase,
            given: None,
            told: None,
        };
        (tenure, ready)
    }

    /// L'heure où appeler [`Self::tick`] au plus tard ; `None` : rien à
    /// faire.
    #[must_use]
    pub const fn deadline(&self) -> Option<u64> {
        match self.phase {
            Phase::Held(until) => Some(until),
            Phase::Leaving { at, .. } => Some(at),
            Phase::Over => None,
        }
    }

    /// Ce que le dernier essai de rendre a donné.
    #[must_use]
    pub const fn given(&self) -> Option<Result<Undone, Stuck>> {
        self.given
    }

    /// Le pilote tient encore les images : personne n'a commencé à rendre.
    #[must_use]
    pub const fn held(&self) -> bool {
        matches!(self.phase, Phase::Held(_))
    }

    /// Ce que le journal n'a pas encore dit : la première issue, puis la
    /// dernière (vrai), chacune une fois, quel que soit l'appel qui l'a
    /// donnée. À demander après chaque appel.
    pub fn news(&mut self) -> Option<(Result<Undone, Stuck>, bool)> {
        let given = self.given?;
        let end = self.phase == Phase::Over;
        if self.told == Some(end) {
            return None;
        }
        self.told = Some(end);
        Some((given, end))
    }

    /// Le pilote demande l'image à `surface`. Celle du micrologiciel : tout
    /// est rendu, pour de bon ; vrai une fois ce retour **confirmé**, et alors
    /// seulement. Une des nôtres : montrée si le DMA est `confined` et la table
    /// intacte, ou, déjà à l'écran, gardée sans rien écrire. [`ALIVE`] : rien,
    /// avant la première. Accordées, elles valent signe de vie.
    ///
    /// **Un refus finit le prêt** : plus aucune image n'est accordée, et tout
    /// est à rendre aussitôt ([`Self::tick`]).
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
        let ours = pipe == firmware.pipe as u8;
        if ours && surface == firmware.surface {
            return self.leave(board).is_ok();
        }
        let Phase::Held(until) = self.phase else {
            return false;
        };
        let rank = layout.plan.images.iter().position(|&at| at == surface);
        let now = board.now();
        let granted = ours
            && now.is_some_and(|now| now < until)
            && confined()
            && match rank {
                Some(rank) => self.attempt.show(board, rank).is_ok(),
                None => surface == ALIVE && self.attempt.untouched(board),
            };
        let now = now.unwrap_or(0);
        self.phase = if granted {
            Phase::Held(now.saturating_add(TENURE_NS))
        } else {
            Phase::Leaving { at: now, tries: 0 }
        };
        granted
    }

    /// Rend tout maintenant, quoi que fasse le pilote. Entre deux essais et
    /// après le dernier, redit l'issue du dernier sans toucher à la carte.
    ///
    /// Les images ne sont pas effacées ici : le pilote, suspendu au milieu d'une
    /// copie, pourrait encore y écrire, et après un abandon rien ne dit plus à
    /// qui sont ces pages. C'est à lui de le faire ([`super::Swap::leave`]).
    ///
    /// # Errors
    ///
    /// [`Stuck`] ; [`Self::tick`] réessaie, [`TRIES`] fois en tout.
    pub fn leave(
        &mut self,
        board: &mut (impl Registers + Surface + Memory + Clock),
    ) -> Result<Undone, Stuck> {
        if let Some(given) = self.given
            && (self.phase == Phase::Over || self.early(board))
        {
            return given;
        }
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
        self.deadline()?;
        if self.early(board) {
            return None;
        }
        let given = self.leave(board);
        (self.phase == Phase::Over).then_some(given)
    }

    /// L'heure de [`Self::deadline`] n'est pas passée.
    fn early(&self, clock: &mut impl Clock) -> bool {
        self.deadline()
            .is_some_and(|due| clock.now().is_some_and(|now| now < due))
    }
}
