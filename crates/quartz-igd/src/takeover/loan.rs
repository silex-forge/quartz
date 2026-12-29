//! Le prêt de l'écran : une seule machine à états, sans entrée ni sortie,
//! tenue par le gestionnaire. L'heure, ce que la carte montre et ce que donne
//! chaque écriture y entrent par [`Event`] ; ce qu'il faut faire ensuite en
//! sort par [`Order`]. [`super::Tenure`] ne fait que porter l'un vers l'autre.
//!
//! | État | Ce qui en sort |
//! |---|---|
//! | [`State::Free`] : rien n'est posé | table posée : `Posed` ; pose ratée : `Watching`, ou `Free` si aucune entrée n'a été touchée |
//! | [`State::Posed`] : table posée, écran du micrologiciel | demande admise : `Checking` ; refus : `Returning` ; silence ou retour : `Watching` |
//! | [`State::Shown`] : une des nôtres vue prise par la carte | de même |
//! | [`State::Checking`] : demande admise, carte à relire | conforme : `Asked`, ou l'état d'avant ; écart : `Returning` |
//! | [`State::Asked`] : image commandée, à voir prise | vue : `Shown` ; sinon : `Returning` |
//! | [`State::Returning`] : retour dû à cette heure | l'heure passée : `Watching` |
//! | [`State::Watching`] : balayage du micrologiciel à confirmer | confirmé ou non : `Revoking` d'abord ; reprises : `Erasing`, ou `Scanned` déjà effacées ; non confirmé : `Returning`, ou la fin au dernier essai |
//! | [`State::Revoking`] : images à reprendre au pilote | reprises : la suite de `Watching` ; refusé : `Returning`, ou `Owing` au dernier essai |
//! | [`State::Erasing`] : images reprises, à effacer par tranches | une tranche faite, il en reste : le même état, à reprendre aussitôt ; la dernière, écran revenu et chaque mot relu à zéro : `Scanned` ; sinon l'essai est manqué : `Returning`, ou `Lost` au dernier |
//! | [`State::Scanned`] : balayage confirmé, images effacées, table à rendre | rendue : `Returned` ; sinon `Returning`, ou la fin |
//! | [`State::Returned`] : balayage confirmé, images effacées, table rendue | rien |
//! | [`State::Owing`] : abandonné, images encore au pilote, à redemander à cette heure | l'heure passée : `Watching` si elles seules manquaient, sinon `Revoking` |
//! | [`State::Lost`] : abandonné, on ne sait pas ce que l'écran montre | rien |
//!
//! « La fin » : `Lost`, en passant par `Erasing` si les images sont reprises et
//! pas encore effacées. L'essai ne compte qu'ensuite : une heure manquée pendant
//! l'effacement, et il reste à refaire.
//!
//! **Les images ne survivent pas au prêt** ([`Pages`]) : reprises dès le premier
//! essai de retour, réussi ou non, effacées une fois reprises, et la table n'est
//! rendue qu'après, chaque mot relu. Un noyau qui ne les reprend pas en dix essais
//! mène à `Owing`, dit [`Report::Lost`] avec [`Pages::Lent`]. `Returned` peut encore
//! venir ensuite : les images enfin reprises, l'écran confirmé de nouveau, tout effacé.
//!
//! **L'effacement rend la main** entre deux tranches de [`SLICE`] mots : relire
//! deux images entières sans cache peut durer, et le gestionnaire sert d'autres
//! pilotes. Aucune tranche ne juge seule : c'est la somme des mots relus à zéro
//! qui doit être tous les mots.
//!
//! **Une demande n'est accordée que par l'état où elle finit** ([`granted`]) :
//! une restitution réussie en chemin n'en accorde aucune autre que « rendre ».
//!
//! **Sans heure, rien ne se prête** ([`Loan::on`], en tête) : le prêt finit, et
//! son retour s'essaie sans compter, faute de savoir espacer les essais. Une
//! heure manquée pendant une demande manque jusqu'à sa fin (`hour.rs`).
//!
//! Tout ce qui n'est pas dans cette table est un refus, et un refus finit le
//! prêt.

use super::{Doubt, Stuck, Want};
use crate::{Firmware, Plan, Stolen};

/// Sans nouvelle du pilote pendant ce temps, le gestionnaire commence à tout
/// rendre : 2 s.
pub const TENURE_NS: u64 = 2_000_000_000;
/// Essais de rendre l'écran et la table, au plus, ceux que l'heure espace.
pub const TRIES: u32 = 10;
/// Entre deux essais : 200 ms.
pub const RETRY_NS: u64 = 200_000_000;

/// Mots de 64 bits effacés et relus d'une traite : 256 Kio.
pub const SLICE: u64 = 32 * 1024;

/// Où en est un effacement, tranche après tranche.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wipe {
    /// Mots passés, depuis le début des deux images.
    pub done: u64,
    /// Ceux d'entre eux qui se sont relus à zéro.
    pub zeros: u64,
}

/// Les pages des deux images, du prêt à leur effacement : on n'en revient pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pages {
    /// Le pilote les atteint peut-être encore.
    Lent,
    /// Plus aucun processeur ne les atteint pour lui ; leur contenu reste.
    Revoked,
    /// Reprises, puis effacées, chaque mot relu.
    Erased,
}

/// Ce qui reste dû quand le prêt finit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Debt {
    /// Où en sont les images.
    pub pages: Pages,
    /// Une des nôtres a pu être montrée.
    pub shown: bool,
    /// Essais manqués et comptés.
    pub tries: u32,
    /// L'heure a manqué à une étape de l'essai en cours : il ne comptera pas,
    /// même si elle est revenue.
    pub untimed: bool,
    /// Un premier échec est déjà dit.
    pub told: bool,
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
    /// Le gestionnaire a vu la carte prendre notre image de ce rang, et son
    /// compteur avancer ; à rendre à cette heure.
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
        /// L'échéance du prêt, qui court toujours.
        until: u64,
    },
    /// L'image de ce rang est commandée : elle a pu passer, rien ne le dit
    /// encore.
    Asked {
        /// Le rang.
        rank: usize,
        /// L'échéance du prêt, qui court toujours.
        until: u64,
    },
    /// À rendre à cette heure ; `None` : sans heure, dès que possible.
    Returning {
        /// Ce qui est dû.
        debt: Debt,
        /// L'heure de l'essai suivant.
        at: Option<u64>,
    },
    /// Le balayage de l'image du micrologiciel est à confirmer.
    Watching(Debt),
    /// Les images se reprennent au pilote, un essai de retour ayant donné
    /// `home`.
    Revoking {
        /// Ce qui est dû.
        debt: Debt,
        /// L'image du micrologiciel est-elle vue balayée ?
        home: Result<(), Stuck>,
    },
    /// Les images, reprises, s'effacent ; la tranche suivante est à faire
    /// aussitôt. Une erreur dans `home` : c'était le
    /// dernier essai, l'écran est perdu.
    Erasing {
        /// Ce qui est dû.
        debt: Debt,
        /// L'image du micrologiciel est-elle vue balayée ?
        home: Result<(), Stuck>,
        /// Ce qui est fait.
        wipe: Wipe,
    },
    /// Balayage confirmé, images effacées ; la table se rend.
    Scanned(Debt),
    /// Balayage confirmé, images reprises et effacées, table rendue.
    Returned,
    /// Abandonné, mais le pilote atteint peut-être encore les images : elles se
    /// redemandent à cette heure, sans fin, et s'effacent dès qu'elles sont reprises.
    /// Si rien d'autre ne manquait ([`Stuck::Lent`]), l'écran se relit à chaque fois, et
    /// la table se rend à la fin ; au premier doute, l'écran est perdu et rien d'autre
    /// ne sera écrit.
    Owing {
        /// Ce qui manquait au dernier essai.
        why: Stuck,
        /// L'heure de la demande suivante ; `None` : sans heure, après une attente.
        at: Option<u64>,
    },
    /// Abandonné : ce que l'écran montre n'est pas établi, pour toujours. Les
    /// images, que le pilote n'atteint plus, en sont restées là.
    Lost(Pages),
}

/// Ce qui arrive au prêt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Les images sont effacées et la table posée.
    Posed,
    /// La pose a échoué, des entrées ont pu être écrites.
    Unposed,
    /// La pose a échoué avant la première entrée ; la place des images, elle, a
    /// pu être écrite.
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
    /// Issue de [`Order::Show`] : la carte a pris l'image, et avance.
    Taken(Result<(), Doubt>),
    /// L'attente que l'ordre demandait d'abord n'a pas eu lieu : rien n'a été fait.
    Unrested,
    /// Issue de [`Order::Home`].
    Scanned(Result<(), Stuck>),
    /// Issue de [`Order::Revoke`] : le noyau l'a-t-il fait ?
    Revoked(bool),
    /// Issue de [`Order::Erase`] : combien de mots de la tranche se relisent à
    /// zéro.
    Erased(u64),
    /// Issue de [`Order::Restore`].
    Restored(Result<(), Stuck>),
}

/// Ce qu'il faut faire, et dont l'issue est l'événement suivant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Plus rien : l'état dit ce qui est accordé ([`granted`]).
    Done,
    /// Vérifier que l'écran montre `on` et avance, et que la table mène à
    /// l'image demandée.
    Check {
        /// Notre image à l'écran ; `None` : celle du micrologiciel.
        on: Option<usize>,
        /// L'image demandée ; `None` : garder celle-là.
        next: Option<usize>,
    },
    /// Écrire l'adresse de l'image de ce rang, et la voir prise.
    Show(usize),
    /// Remontrer l'image du micrologiciel si l'une des nôtres a pu l'être
    /// (`shown`), et la voir balayée dans tous les cas.
    Home {
        /// Une des nôtres a pu être montrée.
        shown: bool,
        /// Attendre [`RETRY_NS`] d'abord : l'heure n'a pas pu le faire. Si cette
        /// attente manque aussi, ne rien faire ([`Event::Unrested`]).
        wait: bool,
    },
    /// Reprendre au pilote tout accès aux deux images.
    Revoke {
        /// Comme celui de [`Self::Home`].
        wait: bool,
        /// Attendre un moment que la reprise finisse ; sinon, dire où elle en est.
        linger: bool,
    },
    /// Mettre à zéro `count` mots des deux images à partir du mot `from`, et
    /// relire chacun.
    Erase {
        /// Le premier.
        from: u64,
        /// Leur nombre, [`SLICE`] au plus.
        count: u64,
    },
    /// Rendre la table d'avant.
    Restore,
}

/// Ce qui est à dire au journal, une fois, quand cela arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    /// La pose n'a touché aucune entrée de table.
    Untouched,
    /// Le prêt finit, pour cette raison.
    Ended(Doubt),
    /// Un premier essai de rendre a échoué ; d'autres suivent.
    Stuck(Stuck),
    /// Tout est rendu.
    Returned,
    /// Le dernier essai a échoué ; les images en sont là. [`Pages::Lent`] : elles
    /// se redemandent encore, et ce rapport se refait, une fois, quand elles sont
    /// reprises.
    Lost(Stuck, Pages),
}

impl Report {
    /// La ligne du journal, et sa raison.
    #[must_use]
    pub const fn words(self) -> (&'static [u8], Option<&'static [u8]>) {
        match self {
            Self::Untouched => (b"address table never touched, nothing to give back", None),
            Self::Ended(doubt) => (b"loan ended, taking the screen back", Some(doubt.why())),
            Self::Stuck(stuck) => (b"screen not given back yet", Some(stuck.why())),
            Self::Returned => (
                b"screen and address table given back, images taken back and erased",
                None,
            ),
            Self::Lost(stuck @ Stuck::Lent, Pages::Lent) => (
                b"images NOT taken back YET, address table kept, asking again without end",
                Some(stuck.why()),
            ),
            Self::Lost(stuck, pages) => (
                match pages {
                    Pages::Lent => {
                        b"screen NOT given back, images NOT taken back YET, GIVING UP, power the machine off"
                    }
                    Pages::Revoked => {
                        b"screen NOT given back, images NOT erased, GIVING UP, power the machine off"
                    }
                    Pages::Erased => {
                        b"screen NOT given back, images erased, GIVING UP, power the machine off"
                    }
                },
                Some(stuck.why()),
            ),
        }
    }
}

/// Ce qu'un événement donne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// À faire.
    pub order: Order,
    /// À dire.
    pub report: Option<Report>,
}

/// La nature d'une demande : ce qu'elle doit avoir obtenu pour être accordée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Emprunter les images.
    Borrow,
    /// Montrer l'image de ce rang.
    Show(usize),
    /// Garder à l'écran notre image de ce rang ; `None` : celle du
    /// micrologiciel.
    Keep(Option<usize>),
    /// Rendre l'écran, ou savoir s'il l'est.
    Return,
    /// Rien que l'on puisse accorder : pas une demande, une autre décision, ou
    /// rien à garder.
    Nothing,
}

/// Une demande de cette nature, finie dans cet état, est-elle accordée ? La
/// seule réponse à l'appelant : aucun chemin ne la donne autrement.
#[must_use]
pub const fn granted(kind: Kind, state: State) -> bool {
    match (kind, state) {
        (Kind::Borrow | Kind::Keep(None), State::Posed { .. })
        | (Kind::Return, State::Returned) => true,
        (Kind::Show(wanted) | Kind::Keep(Some(wanted)), State::Shown { rank, .. }) => {
            wanted == rank
        }
        _ => false,
    }
}

/// L'empreinte d'une décision : l'écran et la mémoire volée, tels que compris,
/// et la place des images qui s'en déduit. Le pilote et le gestionnaire la
/// calculent chacun de son côté ; égales, ils parlent du même écran, des mêmes
/// images et des mêmes pages. Elle évite une
/// confusion, pas un mensonge : un pilote hostile peut la recopier, et n'y
/// gagne que ce qui lui est prêté.
#[must_use]
pub fn decision(firmware: &Firmware, stolen: &Stolen, plan: &Plan) -> u64 {
    let Firmware {
        pipe,
        width,
        height,
        stride,
        surface,
        step,
        kept,
    } = *firmware;
    let Plan {
        first,
        count,
        images,
        pages,
    } = *plan;
    let screen = [pipe as u32, width, height, stride, surface, step];
    let place = [first, count, pages];
    let words = screen.into_iter().chain(kept).chain(place).chain(images);
    let words = words.map(u64::from);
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
    /// Mots de 64 bits des deux images.
    words: u64,
    /// Ceux d'une tranche : [`SLICE`].
    slice: u64,
    state: State,
}

impl Wipe {
    /// Rien n'est encore effacé.
    pub const START: Self = Self { done: 0, zeros: 0 };
}

impl Debt {
    /// Au premier essai.
    const fn new(shown: bool) -> Self {
        Self {
            pages: Pages::Lent,
            shown,
            tries: 0,
            untimed: false,
            told: false,
        }
    }
}

const fn done(report: Option<Report>) -> Step {
    Step {
        order: Order::Done,
        report,
    }
}

const fn order(order: Order) -> Step {
    Step {
        order,
        report: None,
    }
}

/// `due` est passée. Un prêt sans heure est déjà fini.
fn late(due: u64, now: Option<u64>) -> bool {
    now.is_none_or(|now| now >= due)
}

/// `ns` après `now` ; `None` : pas d'heure, ou plus d'heure à venir.
fn after(now: Option<u64>, ns: u64) -> Option<u64> {
    now?.checked_add(ns)
}

/// Ce qui est à refaire à `at` l'est-il ? Vrai dedans : après une attente, car sans
/// l'une des deux heures, rien ne dit que la fois d'avant est assez loin.
fn due(at: Option<u64>, now: Option<u64>) -> Option<bool> {
    match (at, now) {
        (Some(at), Some(now)) => (at <= now).then_some(false),
        _ => Some(true),
    }
}

/// Les essais manqués, celui-ci compris s'il compte : l'heure n'a manqué à
/// aucune de ses étapes, la première et la dernière comprises.
fn tried(debt: Debt) -> u32 {
    debt.tries.saturating_add(u32::from(!debt.untimed))
}

impl Loan {
    /// Rien n'est encore posé ; les deux images font `words` mots.
    #[must_use]
    pub const fn new(decision: u64, words: u64) -> Self {
        Self {
            decision,
            words,
            slice: SLICE,
            state: State::Free,
        }
    }

    /// Un prêt dans cet état, pour les essais.
    #[cfg(feature = "simulation")]
    #[must_use]
    pub const fn in_state(decision: u64, words: u64, state: State) -> Self {
        Self {
            decision,
            words,
            slice: SLICE,
            state,
        }
    }

    /// Des tranches de `words` mots, pour les essais : la carte simulée n'a que
    /// de petites images.
    ///
    /// # Panics
    ///
    /// Si `words` est nul : l'effacement n'avancerait jamais.
    #[cfg(feature = "simulation")]
    pub const fn sliced(&mut self, words: u64) {
        assert!(words != 0, "tranche vide");
        self.slice = words;
    }

    /// Où il en est.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// L'heure de [`Event::Tick`] au plus tard ; `None` : plus rien à faire.
    #[must_use]
    pub fn deadline(&self) -> Option<u64> {
        match self.state {
            State::Posed { until } | State::Shown { until, .. } => Some(until),
            State::Returning { at, .. } | State::Owing { at, .. } => Some(at.unwrap_or(0)),
            State::Erasing { .. } => Some(0),
            _ => None,
        }
    }

    /// Ce que `event` demande, à juger dans l'état où il finira ([`granted`]).
    #[must_use]
    pub const fn kind(&self, event: Event) -> Kind {
        match event {
            Event::Posed => Kind::Borrow,
            Event::Ask { decision, want } if decision == self.decision => match want {
                Want::Show(rank) => Kind::Show(rank as usize),
                Want::Return => Kind::Return,
                Want::Renew => match self.state {
                    State::Posed { .. } => Kind::Keep(None),
                    State::Shown { rank, .. } => Kind::Keep(Some(rank)),
                    _ => Kind::Nothing,
                },
            },
            _ => Kind::Nothing,
        }
    }

    /// Ce que `event` fait à l'heure `now`.
    pub fn on(&mut self, event: Event, now: Option<u64>) -> Step {
        // La règle de l'horloge absente, ici et nulle part ailleurs : un prêt
        // qui tient encore finit, quoi qu'il arrive.
        if let (None, Some(shown)) = (now, self.holds(event)) {
            return self.end(shown, Doubt::Clock, now);
        }
        // Pendant un essai de rendre, une heure manquée se retient.
        if let State::Watching(debt)
        | State::Revoking { debt, .. }
        | State::Erasing { debt, .. }
        | State::Scanned(debt) = &mut self.state
        {
            debt.untimed |= now.is_none();
        }
        let kind = self.kind(event);
        match self.state {
            State::Free => match event {
                Event::Posed => self.hold(None, now),
                Event::Unposed => self.home(false, None, now),
                Event::Untouched => done(Some(Report::Untouched)),
                _ => done(None),
            },
            State::Posed { until } => self.held(None, until, event, kind, now),
            State::Shown { rank, until } => self.held(Some(rank), until, event, kind, now),
            State::Checking { on, next, until } => match (event, next) {
                (Event::Checked(Err(doubt)), _) => self.end(on.is_some(), doubt, now),
                _ if late(until, now) => self.end(on.is_some(), Doubt::Late, now),
                (Event::Checked(Ok(())), None) => self.hold(on, now),
                (Event::Checked(Ok(())), Some(rank)) => {
                    // Avant d'écrire : même refusée, l'adresse a pu passer.
                    self.state = State::Asked { rank, until };
                    order(Order::Show(rank))
                }
                _ => self.end(on.is_some(), Doubt::Refused, now),
            },
            State::Asked { rank, until } => match event {
                Event::Taken(Err(doubt)) => self.end(true, doubt, now),
                _ if late(until, now) => self.end(true, Doubt::Late, now),
                Event::Taken(Ok(())) => self.hold(Some(rank), now),
                _ => self.end(true, Doubt::Refused, now),
            },
            State::Returning { debt, at } => {
                let again = event == Event::Tick || kind == Kind::Return;
                match due(at, now) {
                    // Le premier essai ne suit rien : il n'attend pas.
                    Some(wait) if again => self.watch(debt, wait && debt.told, now),
                    _ => done(None),
                }
            }
            State::Owing { why, at } => match (event, due(at, now)) {
                (Event::Tick, Some(wait)) => {
                    // Au titre du dernier essai : aucun autre ne suivra.
                    let debt = Debt {
                        tries: TRIES,
                        told: true,
                        ..Debt::new(false)
                    };
                    if why == Stuck::Lent {
                        return self.watch(debt, wait, now);
                    }
                    let (home, linger) = (Err(why), false);
                    self.state = State::Revoking { debt, home };
                    order(Order::Revoke { wait, linger })
                }
                _ => done(None),
            },
            State::Watching(debt) => match event {
                Event::Scanned(home) => self.clear(debt, home, now),
                Event::Unrested => self.postpone(debt, Stuck::Lent, now),
                _ => self.clear(debt, Err(Stuck::Unconfirmed), now),
            },
            State::Revoking { debt, home } => {
                if event == Event::Revoked(true) {
                    let pages = Pages::Revoked;
                    return self.clear(Debt { pages, ..debt }, home, now);
                }
                let why = home.err().unwrap_or(Stuck::Lent);
                if event == Event::Unrested {
                    return self.postpone(debt, why, now);
                }
                self.fail(debt, why, now)
            }
            State::Erasing { debt, home, wipe } => {
                let count = self.slice(wipe.done);
                let zeros = match event {
                    // Entre deux tranches, on repasse, ou quelqu'un demande.
                    Event::Tick => return self.erase(debt, home, wipe),
                    _ if kind == Kind::Return => return self.erase(debt, home, wipe),
                    Event::Ask { .. } | Event::Gone => return done(None),
                    Event::Erased(zeros) => zeros.min(count),
                    _ => 0,
                };
                let wipe = Wipe {
                    done: wipe.done.saturating_add(count),
                    zeros: wipe.zeros.saturating_add(zeros),
                };
                if wipe.done < self.words {
                    self.state = State::Erasing { debt, home, wipe };
                    return done(None);
                }
                let pages = if wipe.zeros == self.words {
                    Pages::Erased
                } else {
                    debt.pages
                };
                let debt = Debt { pages, ..debt };
                match home {
                    Err(why) => self.retry(debt, why, now),
                    Ok(()) if pages == Pages::Erased => self.clear(debt, home, now),
                    Ok(()) => self.retry(debt, Stuck::Dirty, now),
                }
            }
            State::Scanned(debt) => match event {
                Event::Restored(Ok(())) => {
                    self.state = State::Returned;
                    done(Some(Report::Returned))
                }
                Event::Restored(Err(why)) => self.fail(debt, why, now),
                _ => self.fail(debt, Stuck::TableKept, now),
            },
            State::Returned | State::Lost(_) => done(None),
        }
    }

    /// Le prêt tient-il, ou commencerait-il avec `event` ? Et l'une des nôtres
    /// a-t-elle alors pu être montrée ?
    const fn holds(&self, event: Event) -> Option<bool> {
        match self.state {
            State::Free if matches!(event, Event::Posed) => Some(false),
            State::Posed { .. } => Some(false),
            State::Checking { on, .. } => Some(on.is_some()),
            State::Shown { .. } | State::Asked { .. } => Some(true),
            _ => None,
        }
    }

    /// Le pilote tient les images, `on` à l'écran.
    fn held(
        &mut self,
        on: Option<usize>,
        until: u64,
        event: Event,
        kind: Kind,
        now: Option<u64>,
    ) -> Step {
        let shown = on.is_some();
        let late = late(until, now);
        let next = match (kind, event) {
            (_, Event::Tick) if !late => return done(None),
            (_, Event::Tick) => return self.home(shown, Some(Report::Ended(Doubt::Silent)), now),
            (_, Event::Gone) | (Kind::Return, _) => return self.home(shown, None, now),
            (Kind::Keep(_), _) => None,
            (Kind::Show(rank), _) if on != Some(rank) => Some(rank),
            _ => return self.end(shown, Doubt::Refused, now),
        };
        if late {
            return self.end(shown, Doubt::Late, now);
        }
        self.state = State::Checking { on, next, until };
        order(Order::Check { on, next })
    }

    /// Accorde deux secondes de plus.
    fn hold(&mut self, on: Option<usize>, now: Option<u64>) -> Step {
        let Some(until) = after(now, TENURE_NS) else {
            return self.end(on.is_some(), Doubt::Clock, now);
        };
        self.state = match on {
            Some(rank) => State::Shown { rank, until },
            None => State::Posed { until },
        };
        done(None)
    }

    /// Finit le prêt ; tout est à rendre aussitôt.
    fn end(&mut self, shown: bool, doubt: Doubt, now: Option<u64>) -> Step {
        let debt = Debt::new(shown);
        self.state = State::Returning { debt, at: now };
        done(Some(Report::Ended(doubt)))
    }

    /// Rend l'écran sur-le-champ : le premier essai.
    fn home(&mut self, shown: bool, report: Option<Report>, now: Option<u64>) -> Step {
        let step = self.watch(Debt::new(shown), false, now);
        Step { report, ..step }
    }

    fn watch(&mut self, debt: Debt, wait: bool, now: Option<u64>) -> Step {
        let (shown, untimed) = (debt.shown, now.is_none());
        self.state = State::Watching(Debt { untimed, ..debt });
        order(Order::Home { shown, wait })
    }

    /// Un essai de retour a donné `home` : ce qui manque aux images, dans
    /// l'ordre. Elles se reprennent même si l'écran n'est pas revenu ; elles ne
    /// s'effacent que s'il l'est, et la table ne se rend qu'ensuite.
    fn clear(&mut self, debt: Debt, home: Result<(), Stuck>, now: Option<u64>) -> Step {
        let (state, next) = match (debt.pages, home) {
            (Pages::Lent, _) => {
                let (wait, linger) = (false, debt.tries < TRIES);
                (
                    State::Revoking { debt, home },
                    Order::Revoke { wait, linger },
                )
            }
            (_, Err(why)) => return self.fail(debt, why, now),
            (Pages::Revoked, Ok(())) => return self.erase(debt, home, Wipe::START),
            (Pages::Erased, Ok(())) => (State::Scanned(debt), Order::Restore),
        };
        self.state = state;
        order(next)
    }

    /// Un essai de rendre a échoué. S'il compte et que c'est le dernier, il
    /// efface encore des images reprises : l'écran est perdu, ce qu'il montrait
    /// ne doit pas y rester.
    fn fail(&mut self, debt: Debt, why: Stuck, now: Option<u64>) -> Step {
        if debt.pages != Pages::Revoked || tried(debt) < TRIES {
            return self.retry(debt, why, now);
        }
        self.erase(debt, Err(why), Wipe::START)
    }

    /// Efface la tranche suivante.
    fn erase(&mut self, debt: Debt, home: Result<(), Stuck>, wipe: Wipe) -> Step {
        self.state = State::Erasing { debt, home, wipe };
        let (from, count) = (wipe.done, self.slice(wipe.done));
        order(Order::Erase { from, count })
    }

    /// Mots de la tranche qui commence au mot `from`.
    fn slice(&self, from: u64) -> u64 {
        self.words.saturating_sub(from).min(self.slice)
    }

    /// Le retour s'essaiera de nouveau, ou c'est la fin.
    fn retry(&mut self, debt: Debt, why: Stuck, now: Option<u64>) -> Step {
        let tries = tried(debt);
        let lost = tries >= TRIES;
        if lost && debt.pages != Pages::Lent {
            self.state = State::Lost(debt.pages);
            return done(Some(Report::Lost(why, debt.pages)));
        }
        let told = true;
        self.postpone(
            Debt {
                tries,
                told,
                ..debt
            },
            why,
            now,
        );
        done(if lost {
            // L'abandon est déjà dit si les images se redemandaient.
            (debt.tries < TRIES).then_some(Report::Lost(why, Pages::Lent))
        } else {
            (!debt.told).then_some(Report::Stuck(why))
        })
    }

    /// Ce qui est dû se redemandera, pas avant [`RETRY_NS`].
    fn postpone(&mut self, debt: Debt, why: Stuck, now: Option<u64>) -> Step {
        let at = after(now, RETRY_NS);
        let untimed = false;
        self.state = if debt.tries >= TRIES {
            State::Owing { why, at }
        } else {
            let debt = Debt { untimed, ..debt };
            State::Returning { debt, at }
        };
        done(None)
    }
}
