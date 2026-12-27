//! La bascule : armer, confirmer, ou revenir à l'image du micrologiciel.

use crate::Seen;

/// Rafraîchissements laissés à la carte pour prendre une adresse.
pub const CONFIRM_FRAMES: u32 = 8;
/// Temps laissé à la carte, si elle ne rafraîchit plus : 250 ms.
pub const CONFIRM_NS: u64 = 250_000_000;

/// Ce que le service doit faire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Rien pour l'instant : regarder encore.
    Wait,
    /// Écrire cette adresse, puis regarder.
    Show(u32),
    /// L'image armée est à l'écran ; l'autre est libre.
    Shown,
    /// L'écran est sur l'image du micrologiciel et y reste.
    Home,
    /// La carte n'écoute plus : l'image du micrologiciel est redemandée,
    /// rien ne dit qu'elle est montrée.
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Rien n'a encore été écrit.
    Fresh,
    /// L'image `target` est demandée.
    Armed {
        target: usize,
        frame: u32,
        since: u64,
    },
    /// L'image de ce rang est à l'écran.
    Steady(usize),
    /// L'image du micrologiciel est redemandée.
    Leaving { since: u64, retried: bool },
    /// C'est fini : l'écran est au micrologiciel.
    Done,
}

/// L'enchaînement des images. Deux à nous, plus celle du micrologiciel, où
/// tout doute ramène, sans retour possible ensuite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flip {
    home: u32,
    images: [u32; 2],
    phase: Phase,
}

impl Flip {
    /// Part de l'image du micrologiciel, `home` ; `None` si deux adresses
    /// se confondent.
    #[must_use]
    pub fn new(home: u32, images: [u32; 2]) -> Option<Self> {
        let [one, two] = images;
        (one != two && !images.contains(&home)).then_some(Self {
            home,
            images,
            phase: Phase::Fresh,
        })
    }

    /// Le rang de l'image où dessiner : celle que le balayage ne lit pas.
    /// `None` : aucune n'est libre.
    #[must_use]
    pub const fn hidden(&self) -> Option<usize> {
        match self.phase {
            Phase::Fresh | Phase::Steady(1) => Some(0),
            Phase::Steady(_) => Some(1),
            _ => None,
        }
    }

    fn address(&self, rank: usize) -> u32 {
        self.images.get(rank).copied().unwrap_or(self.home)
    }

    /// Demande à montrer l'image cachée, qui vient d'être dessinée. `seen`
    /// est un regard pris à l'instant.
    pub fn arm(&mut self, seen: &Seen, now: u64) -> Step {
        let Some(target) = self.hidden() else {
            return if self.phase == Phase::Done {
                Step::Home
            } else {
                Step::Wait
            };
        };
        let expected = match self.phase {
            Phase::Steady(rank) => self.address(rank),
            _ => self.home,
        };
        if !seen.intact || seen.armed != expected || seen.live != expected {
            return self.leave(now);
        }
        self.phase = Phase::Armed {
            target,
            frame: seen.frame,
            since: now,
        };
        Step::Show(self.address(target))
    }

    /// Suit une demande en cours.
    pub fn watch(&mut self, seen: &Seen, now: u64) -> Step {
        match self.phase {
            Phase::Armed {
                target,
                frame,
                since,
            } => {
                let address = self.address(target);
                let frames = seen.frame.wrapping_sub(frame);
                if !seen.intact || seen.armed != address {
                    self.leave(now)
                } else if seen.live == address && frames != 0 {
                    self.phase = Phase::Steady(target);
                    Step::Shown
                } else if frames >= CONFIRM_FRAMES || now.saturating_sub(since) >= CONFIRM_NS {
                    self.leave(now)
                } else {
                    Step::Wait
                }
            }
            Phase::Leaving { since, retried } => {
                if seen.armed == self.home && seen.live == self.home {
                    self.phase = Phase::Done;
                    Step::Home
                } else if now.saturating_sub(since) < CONFIRM_NS {
                    Step::Wait
                } else if retried {
                    Step::Lost
                } else {
                    self.phase = Phase::Leaving {
                        since: now,
                        retried: true,
                    };
                    Step::Show(self.home)
                }
            }
            Phase::Done => Step::Home,
            Phase::Fresh | Phase::Steady(_) => Step::Wait,
        }
    }

    /// Rend l'écran à l'image du micrologiciel.
    pub const fn leave(&mut self, now: u64) -> Step {
        match self.phase {
            Phase::Fresh | Phase::Done => {
                self.phase = Phase::Done;
                Step::Home
            }
            _ => {
                self.phase = Phase::Leaving {
                    since: now,
                    retried: false,
                };
                Step::Show(self.home)
            }
        }
    }
}
