//! Côté gestionnaire : ce que le prêt ([`Loan`]) ordonne, fait sur la carte.
//! Rien ne se décide ici.

use super::hour::Hour;
use super::{
    Attempt, Doubt, Event, Journal, Judged, Kept, Loan, Memory, Order, Pixels, RETRY_NS, State,
    Surface, Want, granted,
};
use crate::survey::watch;
use crate::{Clock, Registers};

/// Deux images prêtées à un pilote, et tout ce qu'il faut pour les reprendre
/// sans lui.
#[derive(Debug)]
pub struct Tenure<'k> {
    attempt: Attempt<'k>,
    loan: Loan,
}

impl<'k> Tenure<'k> {
    /// Prend l'écran jugé, s'il se rafraîchit assez vite pour que son retour
    /// se confirme. Sur [`Doubt`], rien n'est à prêter, et le retour de ce qui
    /// a été touché est commencé.
    pub(crate) fn begin(
        judged: Judged,
        board: &mut (impl Registers + Surface + Memory + Clock + Journal),
        kept: &'k Kept,
    ) -> (Self, Result<(), Doubt>) {
        let board = &mut Hour::new(board);
        let paced = watch(board, &judged.firmware).is_some_and(|(_, pace)| pace.is_ok());
        let (attempt, ready) = judged.take(board, kept, paced);
        let ready = board.judge(ready);
        let event = match ready {
            Ok(()) => Event::Posed,
            Err(_) if attempt.posed == 0 => Event::Untouched,
            Err(_) => Event::Unposed,
        };
        let loan = Loan::new(judged.decision(), judged.layout.lent() / 8);
        let mut tenure = Self { attempt, loan };
        let held = tenure.run(board, || false, event);
        // Posée, mais sans heure : à rendre déjà.
        (tenure, ready.and(held.then_some(()).ok_or(Doubt::Clock)))
    }

    /// Où en est le prêt.
    #[must_use]
    pub const fn state(&self) -> State {
        self.loan.state()
    }

    /// [`Loan::sliced`], pour les essais.
    ///
    /// # Panics
    ///
    /// Si `words` est nul.
    #[cfg(feature = "simulation")]
    pub const fn sliced(&mut self, words: u64) {
        self.loan.sliced(words);
    }

    /// L'heure où appeler [`Self::tick`] au plus tard ; `None` : plus rien ne
    /// sera lu ni écrit.
    #[must_use]
    pub fn deadline(&self) -> Option<u64> {
        self.loan.deadline()
    }

    /// Le pilote demande `want` au titre de `decision`. `confined` : le noyau
    /// dit-il, à cet instant, que le DMA de la carte est traduit ?
    ///
    /// Vrai : accordé, au sens de [`granted`]. Pour [`Want::Return`], cela dit que l'image du
    /// micrologiciel a été vue balayée, que les images prêtées sont reprises au
    /// pilote et effacées, et que la table est rendue.
    pub fn ask(
        &mut self,
        board: &mut (impl Registers + Surface + Memory + Clock + Journal),
        decision: u64,
        want: Want,
        confined: impl Fn() -> bool,
    ) -> bool {
        self.run(board, confined, Event::Ask { decision, want })
    }

    /// Le pilote n'est plus là, ou n'a pas reçu les images : tout se rend.
    pub fn gone(&mut self, board: &mut (impl Registers + Surface + Memory + Clock + Journal)) {
        self.run(board, || false, Event::Gone);
    }

    /// Reprend l'écran d'un pilote qui se tait, ou réessaie de le rendre, si
    /// c'est l'heure.
    pub fn tick(&mut self, board: &mut (impl Registers + Surface + Memory + Clock + Journal)) {
        self.run(board, || false, Event::Tick);
    }

    fn run(
        &mut self,
        board: &mut (impl Registers + Surface + Memory + Clock + Journal),
        confined: impl Fn() -> bool,
        mut event: Event,
    ) -> bool {
        // Une heure manquée par une étape l'est pour toutes les suivantes, et
        // pour la machine : jamais un accord, ni un essai compté.
        let board = &mut Hour::new(board);
        let kind = self.loan.kind(event);
        loop {
            // Rien n'a été fait : l'attente refusée n'est pas une heure manquée.
            let now = if event == Event::Unrested {
                board.fresh()
            } else {
                board.now()
            };
            let step = self.loan.on(event, now);
            if let Some(report) = step.report {
                board.note(report);
            }
            event = match step.order {
                Order::Done => return granted(kind, self.loan.state()),
                Order::Check { .. } if !confined() => Event::Checked(Err(Doubt::Refused)),
                Order::Check { on, next } => Event::Checked(self.attempt.check(board, on, next)),
                Order::Show(rank) => Event::Taken(self.attempt.show(board, rank)),
                // Sans l'attente demandée, rien : la fois d'avant est peut-être trop près.
                Order::Home { wait: true, .. } | Order::Revoke { wait: true, .. }
                    if !board.pause(RETRY_NS) =>
                {
                    Event::Unrested
                }
                Order::Home { shown, .. } => Event::Scanned(self.attempt.home(board, shown)),
                Order::Revoke { linger, .. } => Event::Revoked(board.revoke(linger)),
                Order::Erase { from, count } => {
                    Event::Erased(self.attempt.erase(board, from, count))
                }
                Order::Restore => Event::Restored(self.attempt.restore(board)),
            };
        }
    }
}
