//! Le prêt de l'écran : une seule machine à états, sans entrée ni sortie,
//! tenue par le gestionnaire. L'heure, ce que la carte montre et ce que donne
//! chaque écriture y entrent par [`Event`] ; ce qu'il faut faire ensuite en
//! sort par [`Order`]. [`super::Tenure`] ne fait que porter l'un vers l'autre.
//!
//! | État | Ce qui en sort |
//! |---|---|
//! | [`State::Free`] : rien n'est posé | table posée : `Posed` ; pose ratée : `Watching`, ou `Free` si rien n'a été touché |
//! | [`State::Posed`] : table posée, écran du micrologiciel | demande admise : `Checking` ; refus : `Returning` ; silence ou retour : `Watching` |
//! | [`State::Shown`] : une des nôtres montrée | de même |
//! | [`State::Checking`] : demande admise, carte à relire | conforme : `Asked`, ou l'état d'avant ; écart : `Returning` |
//! | [`State::Asked`] : adresse en cours d'écriture | relue : `Shown` ; sinon : `Returning` |
//! | [`State::Returning`] : retour dû à cette heure | l'heure passée : `Watching` |
//! | [`State::Watching`] : balayage du micrologiciel à confirmer | confirmé : `Scanned` ; sinon `Returning`, ou `Lost` au dernier essai |
//! | [`State::Scanned`] : balayage confirmé, table à rendre | rendue : `Returned` ; sinon `Returning`, ou `Lost` |
//! | [`State::Returned`] : balayage confirmé et table rendue | rien |
//! | [`State::Lost`] : abandonné, on ne sait pas ce que l'écran montre | rien |
//!
//! Tout ce qui n'est pas dans cette table est un refus, et un refus finit le
//! prêt.

use super::{Doubt, Stuck};
use crate::{Firmware, Stolen};

/// Sans nouvelle du pilote pendant ce temps, le gestionnaire commence à tout
/// rendre : 2 s.
pub const TENURE_NS: u64 = 2_000_000_000;
/// Essais de rendre l'écran et la table, au plus.
pub const TRIES: u32 = 10;
/// Entre deux essais : 200 ms.
pub const RETRY_NS: u64 = 200_000_000;

/// Ce qu'un pilote demande. Aucune adresse : où est chaque image, le
/// gestionnaire seul le dit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// Montrer l'autre image, celle de ce rang.
    Show(usize),
    /// Garder ce qui est à l'écran : le pilote vit.
    Renew,
    /// Rendre l'écran, ou savoir s'il l'est.
    Return,
}

/// Où en est le prêt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Rien n'est posé.
    Free,
    /// La table est posée, l'écran est celui du micrologiciel ; à rendre à
    /// cette heure.
    Posed {
        /// L'échéance.
        until: u64,
    },
    /// Notre image de ce rang est à l'écran ; à rendre à cette heure.
    Shown {
        /// Le rang.
        rank: usize,
        /// L'échéance.
        until: u64,
    },
    /// La carte est à relire avant d'accorder.
    Checking {
        /// Notre image à l'écran ; `None` : celle du micrologiciel.
        on: Option<usize>,
        /// L'image demandée ; `None` : garder celle-là.
        next: Option<usize>,
    },
    /// L'adresse de cette image s'écrit : elle a pu passer.
    Asked {
        /// Le rang.
        rank: usize,
    },
    /// À rendre à cette heure.
    Returning {
        /// Une des nôtres a pu être montrée.
        shown: bool,
        /// L'heure de l'essai suivant.
        at: u64,
        /// Essais manqués.
        tries: u32,
    },
    /// Le balayage de l'image du micrologiciel est à confirmer.
    Watching {
        /// Une des nôtres a pu être montrée.
        shown: bool,
        /// Essais manqués.
        tries: u32,
    },
    /// Balayage confirmé ; la table se rend.
    Scanned {
        /// Une des nôtres a pu être montrée.
        shown: bool,
        /// Essais manqués.
        tries: u32,
    },
    /// Balayage confirmé et table rendue.
    Returned,
    /// Abandonné : ce que l'écran montre n'est pas établi, pour toujours.
    Lost,
}

/// Ce qui arrive au prêt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Les images sont effacées et la table posée.
    Posed,
    /// La pose a échoué, des entrées ont pu être écrites.
    Unposed,
    /// La pose a échoué avant la première entrée.
    Untouched,
    /// Le pilote demande `want` au titre de la décision `decision`.
    Ask {
        /// L'empreinte de ce qu'il a compris de la carte ([`decision`]).
        decision: u64,
        /// Ce qu'il demande.
        want: Want,
    },
    /// Le gestionnaire passe par là.
    Tick,
    /// Le pilote n'est plus là, ou n'a pas reçu les images.
    Gone,
    /// Issue de [`Order::Check`].
    Checked(Result<(), Doubt>),
    /// Issue de [`Order::Show`] : l'adresse est relue telle qu'écrite.
    Written(bool),
    /// Issue de [`Order::Home`].
    Scanned(Result<(), Stuck>),
    /// Issue de [`Order::Restore`].
    Restored(Result<(), Stuck>),
}

/// Ce qu'il faut faire, et dont l'issue est l'événement suivant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Fini : accordé, ou non.
    Answer(bool),
    /// Vérifier que l'écran montre `on` et que la table mène à l'image
    /// demandée.
    Check {
        /// Notre image à l'écran ; `None` : celle du micrologiciel.
        on: Option<usize>,
        /// L'image demandée ; `None` : garder celle-là.
        next: Option<usize>,
    },
    /// Écrire l'adresse de l'image de ce rang.
    Show(usize),
    /// Remontrer l'image du micrologiciel si l'une des nôtres a pu l'être
    /// (`shown`), et la voir balayée dans tous les cas.
    Home {
        /// Une des nôtres a pu être montrée.
        shown: bool,
    },
    /// Rendre la table d'avant.
    Restore,
}

/// Ce qui est à dire au journal, une fois, quand cela arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    /// La pose n'a rien touché.
    Untouched,
    /// Une demande refusée finit le prêt.
    Refused(Doubt),
    /// Le pilote s'est tu, ou l'heure manque : le prêt finit.
    Silent,
    /// Le premier essai de rendre a échoué ; d'autres suivent.
    Stuck(Stuck),
    /// Tout est rendu.
    Returned,
    /// Le dernier essai a échoué.
    Lost(Stuck),
}

/// Ce qu'un événement donne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// À faire.
    pub order: Order,
    /// À dire.
    pub report: Option<Report>,
}

/// L'empreinte d'une décision : l'écran et la mémoire volée, tels que compris.
/// Le pilote et le gestionnaire la calculent chacun de son côté ; égales, ils
/// parlent du même écran, des mêmes images et des mêmes pages. Elle évite une
/// confusion, pas un mensonge : un pilote hostile peut la recopier, et n'y
/// gagne que ce qui lui est prêté.
#[must_use]
pub fn decision(firmware: &Firmware, stolen: &Stolen) -> u64 {
    let Firmware {
        pipe,
        width,
        height,
        stride,
        surface,
        step,
        kept,
    } = *firmware;
    let screen = [pipe as u32, width, height, stride, surface, step];
    let words = screen.into_iter().chain(kept).map(u64::from);
    // FNV-1a, 64 bits.
    words
        .chain([stolen.table, stolen.data, stolen.bytes])
        .flat_map(u64::to_le_bytes)
        .fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
        })
}

/// Le prêt d'un écran jugé, sous une seule décision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loan {
    decision: u64,
    state: State,
}

const fn answer(granted: bool) -> Step {
    Step {
        order: Order::Answer(granted),
        report: None,
    }
}

const fn order(order: Order) -> Step {
    Step {
        order,
        report: None,
    }
}

/// `due` n'est pas passée. Une horloge muette ne fait gagner de temps à
/// personne.
fn early(due: u64, now: Option<u64>) -> bool {
    now.is_some_and(|now| now < due)
}

impl Loan {
    /// Rien n'est encore posé.
    #[must_use]
    pub const fn new(decision: u64) -> Self {
        Self {
            decision,
            state: State::Free,
        }
    }

    /// Un prêt dans cet état, pour les essais.
    #[cfg(feature = "simulation")]
    #[must_use]
    pub const fn in_state(decision: u64, state: State) -> Self {
        Self { decision, state }
    }

    /// Où il en est.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// L'heure de [`Event::Tick`] au plus tard ; `None` : plus rien à faire.
    #[must_use]
    pub const fn deadline(&self) -> Option<u64> {
        match self.state {
            State::Posed { until } | State::Shown { until, .. } => Some(until),
            State::Returning { at, .. } => Some(at),
            _ => None,
        }
    }

    /// Ce que `event` fait à l'heure `now`.
    pub fn on(&mut self, event: Event, now: Option<u64>) -> Step {
        let known = !matches!(event, Event::Ask { decision, .. } if decision != self.decision);
        match self.state {
            State::Free => match event {
                Event::Posed => self.hold(None, now),
                Event::Unposed => self.home(false, 0, None),
                Event::Untouched => Step {
                    order: Order::Answer(false),
                    report: Some(Report::Untouched),
                },
                _ => answer(false),
            },
            State::Posed { until } => self.held(None, until, event, known, now),
            State::Shown { rank, until } => self.held(Some(rank), until, event, known, now),
            State::Checking { on, next } => match (event, next) {
                (Event::Checked(Ok(())), None) => self.hold(on, now),
                (Event::Checked(Ok(())), Some(rank)) => {
                    // Avant d'écrire : même refusée, l'adresse a pu passer.
                    self.state = State::Asked { rank };
                    order(Order::Show(rank))
                }
                (Event::Checked(Err(doubt)), _) => self.refuse(on.is_some(), doubt, now),
                _ => self.refuse(on.is_some(), Doubt::Refused, now),
            },
            State::Asked { rank } => match event {
                Event::Written(true) => self.hold(Some(rank), now),
                _ => self.refuse(true, Doubt::Refused, now),
            },
            State::Returning { shown, at, tries } => match event {
                Event::Tick
                | Event::Ask {
                    want: Want::Return, ..
                } if known && !early(at, now) => self.home(shown, tries, None),
                _ => answer(false),
            },
            State::Watching { shown, tries } => match event {
                Event::Scanned(Ok(())) => {
                    self.state = State::Scanned { shown, tries };
                    order(Order::Restore)
                }
                Event::Scanned(Err(why)) => self.fail(shown, tries, why, now),
                _ => self.fail(shown, tries, Stuck::Unconfirmed, now),
            },
            State::Scanned { shown, tries } => match event {
                Event::Restored(Ok(())) => {
                    self.state = State::Returned;
                    Step {
                        order: Order::Answer(true),
                        report: Some(Report::Returned),
                    }
                }
                Event::Restored(Err(why)) => self.fail(shown, tries, why, now),
                _ => self.fail(shown, tries, Stuck::TableKept, now),
            },
            State::Returned => answer(
                known
                    && matches!(
                        event,
                        Event::Ask {
                            want: Want::Return,
                            ..
                        }
                    ),
            ),
            State::Lost => answer(false),
        }
    }

    /// Le pilote tient les images, `on` à l'écran.
    fn held(
        &mut self,
        on: Option<usize>,
        until: u64,
        event: Event,
        known: bool,
        now: Option<u64>,
    ) -> Step {
        let shown = on.is_some();
        let next = match event {
            Event::Tick if early(until, now) => return answer(false),
            Event::Tick => return self.home(shown, 0, Some(Report::Silent)),
            Event::Gone => return self.home(shown, 0, None),
            Event::Ask { want, .. } if known => match want {
                Want::Return => return self.home(shown, 0, None),
                Want::Renew => None,
                Want::Show(rank) if on != Some(rank) => Some(rank),
                Want::Show(_) => return self.refuse(shown, Doubt::Refused, now),
            },
            _ => return self.refuse(shown, Doubt::Refused, now),
        };
        if !early(until, now) {
            return self.refuse(shown, Doubt::Refused, now);
        }
        self.state = State::Checking { on, next };
        order(Order::Check { on, next })
    }

    /// Accorde deux secondes de plus. Sans heure, rien ne se prête.
    fn hold(&mut self, on: Option<usize>, now: Option<u64>) -> Step {
        let Some(until) = now.map(|now| now.saturating_add(TENURE_NS)) else {
            return self.home(on.is_some(), 0, Some(Report::Silent));
        };
        self.state = match on {
            Some(rank) => State::Shown { rank, until },
            None => State::Posed { until },
        };
        answer(true)
    }

    /// Finit le prêt ; tout est à rendre aussitôt.
    fn refuse(&mut self, shown: bool, doubt: Doubt, now: Option<u64>) -> Step {
        let at = now.unwrap_or(0);
        self.state = State::Returning {
            shown,
            at,
            tries: 0,
        };
        Step {
            order: Order::Answer(false),
            report: Some(Report::Refused(doubt)),
        }
    }

    fn home(&mut self, shown: bool, tries: u32, report: Option<Report>) -> Step {
        self.state = State::Watching { shown, tries };
        Step {
            order: Order::Home { shown },
            report,
        }
    }

    /// Un essai de rendre a échoué.
    fn fail(&mut self, shown: bool, tries: u32, why: Stuck, now: Option<u64>) -> Step {
        let failed = tries.saturating_add(1);
        let report = if failed >= TRIES {
            self.state = State::Lost;
            Some(Report::Lost(why))
        } else {
            let at = now.unwrap_or(0).saturating_add(RETRY_NS);
            self.state = State::Returning {
                shown,
                at,
                tries: failed,
            };
            (tries == 0).then_some(Report::Stuck(why))
        };
        Step {
            order: Order::Answer(false),
            report,
        }
    }
}
