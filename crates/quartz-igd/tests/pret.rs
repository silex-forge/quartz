//! Le prêt de l'écran, sans carte : chaque état face à chaque événement, puis
//! des suites d'événements au hasard.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use quartz_essai::campaign;
use quartz_igd::takeover::{
    Debt, Doubt, Event, Kind, Loan, Order, Pages, RETRY_NS, Report, SLICE, State, Step, Stuck,
    TENURE_NS, TRIES, Want, Wipe, granted,
};

const MINE: u64 = 0xD0_1234;
/// Les deux images, en mots.
const WORDS: u64 = SLICE * 2 + 6;
/// Un effacement au début, puis après une et deux tranches : tout à zéro, ou un
/// mot manquant.
const WIPES: [Wipe; 5] = [
    wipe(0, 0),
    wipe(1, SLICE),
    wipe(1, SLICE - 1),
    wipe(2, SLICE * 2),
    wipe(2, SLICE * 2 - 1),
];

const fn wipe(slices: u64, zeros: u64) -> Wipe {
    let done = SLICE * slices;
    Wipe { done, zeros }
}

const NOW: u64 = 5_000_000_000;
const DOUBT: Doubt = Doubt::Table;
const STUCK: Stuck = Stuck::Foreign;

const fn ask(want: Want) -> Event {
    Event::Ask {
        decision: MINE,
        want,
    }
}

const fn stranger(want: Want) -> Event {
    Event::Ask {
        decision: MINE ^ 1,
        want,
    }
}

const EVENTS: [Event; 29] = [
    Event::Posed,
    Event::Unposed,
    Event::Untouched,
    ask(Want::Show(0)),
    ask(Want::Show(1)),
    ask(Want::Renew),
    ask(Want::Return),
    stranger(Want::Show(0)),
    stranger(Want::Show(1)),
    stranger(Want::Renew),
    stranger(Want::Return),
    Event::Tick,
    Event::Gone,
    Event::Checked(Ok(())),
    Event::Checked(Err(DOUBT)),
    Event::Taken(Ok(())),
    Event::Taken(Err(DOUBT)),
    Event::Unrested,
    Event::Scanned(Ok(())),
    Event::Scanned(Err(STUCK)),
    Event::Revoked(true),
    Event::Revoked(false),
    Event::Erased(SLICE),
    Event::Erased(6),
    Event::Erased(u64::MAX),
    Event::Erased(5),
    Event::Erased(0),
    Event::Restored(Ok(())),
    Event::Restored(Err(STUCK)),
];

type After = (State, Order, Option<Report>);

const DONE: Order = Order::Done;

const fn debt(shown: bool, tries: u32, told: bool) -> Debt {
    Debt {
        pages: Pages::Lent,
        shown,
        tries,
        untimed: false,
        told,
    }
}

const fn at(debt: Debt, pages: Pages) -> Debt {
    Debt { pages, ..debt }
}

const fn watching(debt: Debt, wait: bool, report: Option<Report>) -> After {
    let shown = debt.shown;
    (State::Watching(debt), Order::Home { shown, wait }, report)
}

const fn ended(shown: bool, doubt: Doubt, now: Option<u64>) -> After {
    let state = State::Returning {
        debt: debt(shown, 0, false),
        at: now,
    };
    (state, DONE, Some(Report::Ended(doubt)))
}

const fn kept(on: Option<usize>) -> State {
    let until = NOW + TENURE_NS;
    match on {
        Some(rank) => State::Shown { rank, until },
        None => State::Posed { until },
    }
}

fn failed(owed: Debt, why: Stuck, now: Option<u64>) -> After {
    let tries = owed.tries + u32::from(now.is_some() && !owed.untimed);
    if tries >= TRIES {
        let (state, order, report) = lost(why, owed.pages, now);
        // L'abandon ne se dit qu'une fois.
        let again = owed.pages == Pages::Lent && owed.tries == TRIES;
        return (state, order, report.filter(|_| !again));
    }
    let state = State::Returning {
        debt: at(debt(owed.shown, tries, true), owed.pages),
        at: now.map(|now| now + RETRY_NS),
    };
    (state, DONE, (!owed.told).then_some(Report::Stuck(why)))
}

/// Rien n'a été fait, faute d'attente : à refaire, sans compter ni rien dire.
fn postponed(owed: Debt, why: Stuck, now: Option<u64>) -> After {
    let at = now.map(|now| now + RETRY_NS);
    if owed.tries == TRIES {
        return (State::Owing { why, at }, DONE, None);
    }
    let untimed = false;
    let debt = Debt { untimed, ..owed };
    (State::Returning { debt, at }, DONE, None)
}

/// Abandonné ; des images que le pilote tient encore se redemandent, sans fin.
fn lost(why: Stuck, pages: Pages, now: Option<u64>) -> After {
    let at = now.map(|now| now + RETRY_NS);
    let state = match pages {
        Pages::Lent => State::Owing { why, at },
        _ => State::Lost(pages),
    };
    (state, DONE, Some(Report::Lost(why, pages)))
}

/// Après l'abandon, au titre du dernier essai.
const fn overdue(pages: Pages) -> Debt {
    at(debt(false, TRIES, true), pages)
}

/// La première tranche s'efface.
const fn erasing(debt: Debt, home: Result<(), Stuck>) -> After {
    let [wipe, ..] = WIPES;
    let (from, count) = (0, SLICE);
    let state = State::Erasing { debt, home, wipe };
    (state, Order::Erase { from, count }, None)
}

/// Un essai de retour a donné `home`, les images en sont à `owed.pages` : ce
/// qui leur manque se fait dans l'ordre, et la table ne se rend qu'ensuite.
fn cleared(owed: Debt, home: Result<(), Stuck>, now: Option<u64>) -> After {
    let (debt, pages) = (owed, owed.pages);
    match (pages, home) {
        (Pages::Lent, _) => (
            State::Revoking { debt, home },
            Order::Revoke {
                wait: false,
                linger: owed.tries != TRIES,
            },
            None,
        ),
        // Le dernier essai, s'il compte, efface encore ce que l'écran garde.
        (Pages::Revoked, Err(_))
            if owed.tries == TRIES || owed.tries == TRIES - 1 && now.is_some() && !owed.untimed =>
        {
            erasing(debt, home)
        }
        (_, Err(why)) => failed(owed, why, now),
        (Pages::Revoked, _) => erasing(debt, home),
        (Pages::Erased, _) => (State::Scanned(debt), Order::Restore, None),
    }
}

/// Tous les états, avec ce qui les distingue pour les règles.
fn states() -> Vec<State> {
    let mut states = vec![State::Free, State::Returned];
    let pages = [Pages::Lent, Pages::Revoked, Pages::Erased];
    states.extend(pages.map(State::Lost));
    let ons = [None, Some(0), Some(1)];
    let debts: Vec<_> = [false, true]
        .into_iter()
        .flat_map(|shown| {
            [
                (0, false),
                (0, true),
                (1, false),
                (4, true),
                (TRIES - 1, true),
            ]
            .map(|(tries, told)| debt(shown, tries, told))
        })
        .flat_map(|debt| pages.map(|pages| at(debt, pages)))
        .collect();
    // Une nanoseconde avant l'échéance, à l'échéance, après.
    for until in [NOW + 1, NOW, NOW - 1] {
        states.push(State::Posed { until });
        for rank in [0, 1] {
            states.push(State::Shown { rank, until });
            states.push(State::Asked { rank, until });
        }
        for on in ons {
            let nexts = ons.into_iter().filter(|next| next.is_none() || *next != on);
            states.extend(nexts.map(|next| State::Checking { on, next, until }));
        }
        let at = Some(until);
        states.extend([STUCK, Stuck::Lent].map(|why| State::Owing { why, at }));
        states.extend(debts.iter().map(|&debt| State::Returning { debt, at }));
    }
    states.extend(
        debts
            .iter()
            .map(|&debt| State::Returning { debt, at: None }),
    );
    states.extend([STUCK, Stuck::Lent].map(|why| State::Owing { why, at: None }));
    for home in [Ok(()), Err(STUCK)] {
        let debt = overdue(Pages::Revoked);
        states.extend(WIPES.map(|wipe| State::Erasing { debt, home, wipe }));
        let debt = overdue(Pages::Lent);
        states.push(State::Revoking { debt, home });
    }
    states.push(State::Watching(overdue(Pages::Lent)));
    states.push(State::Scanned(overdue(Pages::Erased)));
    for debt in debts {
        states.push(State::Watching(debt));
        // Chacun de ceux-ci n'existe que pour une étape des images.
        let homes = [Ok(()), Err(STUCK)];
        match debt.pages {
            Pages::Lent => {
                states.extend(homes.map(|home| State::Revoking { debt, home }));
            }
            Pages::Revoked => {
                states.extend(
                    homes
                        .into_iter()
                        .flat_map(|home| WIPES.map(|wipe| State::Erasing { debt, home, wipe })),
                );
            }
            Pages::Erased => states.push(State::Scanned(debt)),
        }
        // L'heure a manqué à une étape de cet essai.
        let debt = Debt {
            untimed: true,
            ..debt
        };
        states.push(State::Watching(debt));
        match debt.pages {
            Pages::Lent => {
                states.extend(homes.map(|home| State::Revoking { debt, home }));
            }
            Pages::Revoked => {
                states.extend(
                    homes
                        .into_iter()
                        .flat_map(|home| WIPES.map(|wipe| State::Erasing { debt, home, wipe })),
                );
            }
            Pages::Erased => states.push(State::Scanned(debt)),
        }
    }
    states
}

/// La table, écrite à part du code : d'abord ce qui est admis, puis, pour
/// chaque état, le refus de tout le reste. `now` : `NOW`, ou pas d'heure.
fn expected(state: State, event: Event, now: Option<u64>) -> After {
    let mine = !matches!(event, Event::Ask { decision, .. } if decision != MINE);
    let wanted = match event {
        Event::Ask { want, .. } if mine => Some(want),
        _ => None,
    };
    let held = match state {
        State::Free if event == Event::Posed => Some(false),
        State::Posed { .. } => Some(false),
        State::Shown { .. } | State::Asked { .. } => Some(true),
        State::Checking { on, .. } => Some(on.is_some()),
        _ => None,
    };
    if let (Some(shown), None) = (held, now) {
        return ended(shown, Doubt::Clock, None);
    }
    // Une heure manquée à une étape d'un essai de rendre : il ne comptera pas.
    let blind = |owed: Debt| Debt {
        untimed: owed.untimed || now.is_none(),
        ..owed
    };
    match state {
        State::Free => match event {
            Event::Posed => (kept(None), DONE, None),
            Event::Unposed => watching(blind(debt(false, 0, false)), false, None),
            Event::Untouched => (state, DONE, Some(Report::Untouched)),
            _ => (state, DONE, None),
        },
        State::Posed { until } | State::Shown { until, .. } => {
            let on = match state {
                State::Shown { rank, .. } => Some(rank),
                _ => None,
            };
            let shown = on.is_some();
            let first = debt(shown, 0, false);
            let next = match (event, wanted) {
                (Event::Tick, _) if until <= NOW => {
                    return watching(first, false, Some(Report::Ended(Doubt::Silent)));
                }
                (Event::Tick, _) => return (state, DONE, None),
                (Event::Gone, _) | (_, Some(Want::Return)) => return watching(first, false, None),
                (_, Some(Want::Renew)) => None,
                (_, Some(Want::Show(rank))) if on != Some(rank.into()) => Some(rank.into()),
                _ => return ended(shown, Doubt::Refused, now),
            };
            if until <= NOW {
                return ended(shown, Doubt::Late, now);
            }
            let after = State::Checking { on, next, until };
            (after, Order::Check { on, next }, None)
        }
        State::Checking { on, next, until } => match (event, next) {
            (Event::Checked(Err(doubt)), _) => ended(on.is_some(), doubt, now),
            _ if until <= NOW => ended(on.is_some(), Doubt::Late, now),
            (Event::Checked(Ok(())), None) => (kept(on), DONE, None),
            (Event::Checked(Ok(())), Some(rank)) => {
                (State::Asked { rank, until }, Order::Show(rank), None)
            }
            _ => ended(on.is_some(), Doubt::Refused, now),
        },
        State::Asked { rank, until } => match event {
            Event::Taken(Err(doubt)) => ended(true, doubt, now),
            _ if until <= NOW => ended(true, Doubt::Late, now),
            Event::Taken(Ok(())) => (kept(Some(rank)), DONE, None),
            _ => ended(true, Doubt::Refused, now),
        },
        State::Returning { debt: owed, at } => {
            let again = event == Event::Tick || wanted == Some(Want::Return);
            match (again, at, now) {
                (true, Some(at), Some(now)) if at <= now => watching(owed, false, None),
                (true, None, _) | (true, _, None) => {
                    // Seul un premier essai n'en suit aucun.
                    watching(blind(owed), owed.told, None)
                }
                _ => (state, DONE, None),
            }
        }
        State::Watching(owed) => match event {
            Event::Scanned(home) => cleared(blind(owed), home, now),
            Event::Unrested => postponed(owed, Stuck::Lent, now),
            _ => cleared(blind(owed), Err(Stuck::Unconfirmed), now),
        },
        State::Revoking { debt: owed, home } => match event {
            Event::Revoked(true) => cleared(blind(at(owed, Pages::Revoked)), home, now),
            Event::Unrested => postponed(owed, home.err().unwrap_or(Stuck::Lent), now),
            _ => failed(blind(owed), home.err().unwrap_or(Stuck::Lent), now),
        },
        State::Erasing {
            debt: owed,
            home,
            wipe,
        } => {
            // Deux tranches pleines, puis les six derniers mots.
            let count = if wipe.done == SLICE * 2 { 6 } else { SLICE };
            let from = wipe.done;
            let debt = blind(owed);
            let state = State::Erasing { debt, home, wipe };
            let zeros = match event {
                Event::Tick => return (state, Order::Erase { from, count }, None),
                _ if wanted == Some(Want::Return) => {
                    return (state, Order::Erase { from, count }, None);
                }
                Event::Ask { .. } | Event::Gone => return (state, DONE, None),
                Event::Erased(zeros) => zeros.min(count),
                _ => 0,
            };
            let owed = debt;
            let zeros = wipe.zeros + zeros;
            if count == SLICE {
                let wipe = Wipe {
                    done: from + SLICE,
                    zeros,
                };
                return (State::Erasing { debt, home, wipe }, DONE, None);
            }
            match (zeros == WORDS, home) {
                (true, Ok(())) => cleared(at(owed, Pages::Erased), home, now),
                (true, Err(why)) => failed(at(owed, Pages::Erased), why, now),
                (false, Ok(())) => failed(owed, Stuck::Dirty, now),
                (false, Err(why)) => failed(owed, why, now),
            }
        }
        State::Scanned(owed) => match event {
            Event::Restored(Ok(())) => (State::Returned, DONE, Some(Report::Returned)),
            Event::Restored(Err(why)) => failed(owed, why, now),
            _ => failed(owed, Stuck::TableKept, now),
        },
        State::Owing { why, at } => {
            let wait = match (event, at, now) {
                (Event::Tick, Some(at), Some(now)) if at <= now => false,
                (Event::Tick, None, _) | (Event::Tick, _, None) => true,
                _ => return (state, DONE, None),
            };
            let (debt, home) = (overdue(Pages::Lent), Err(why));
            if why == Stuck::Lent {
                return watching(blind(debt), wait, None);
            }
            let linger = false;
            (
                State::Revoking { debt, home },
                Order::Revoke { wait, linger },
                None,
            )
        }
        State::Returned | State::Lost(_) => (state, DONE, None),
    }
}

#[test]
fn chaque_etat_face_a_chaque_evenement() {
    for state in states() {
        for event in EVENTS {
            for now in [Some(NOW), None] {
                let mut loan = Loan::in_state(MINE, WORDS, state);
                let Step { order, report } = loan.on(event, now);
                let after = (loan.state(), order, report);
                let wanted = expected(state, event, now);
                assert_eq!(after, wanted, "{state:?} {event:?} {now:?}");
            }
        }
    }
}

/// Une tranche vide n'avancerait jamais.
#[test]
#[should_panic(expected = "tranche vide")]
fn une_tranche_vide_est_refusee() {
    Loan::new(MINE, WORDS).sliced(0);
}

/// Chaque demande n'est accordée que dans un état, le sien.
#[test]
fn chaque_demande_a_un_seul_etat_ou_etre_accordee() {
    for state in states() {
        let on = match state {
            State::Shown { rank, .. } => Some(rank),
            _ => None,
        };
        let posed = matches!(state, State::Posed { .. });
        let fits = [
            (Kind::Borrow, posed),
            (Kind::Keep(None), posed),
            (Kind::Keep(Some(0)), on == Some(0)),
            (Kind::Keep(Some(1)), on == Some(1)),
            (Kind::Show(0), on == Some(0)),
            (Kind::Show(1), on == Some(1)),
            (Kind::Return, state == State::Returned),
            (Kind::Nothing, false),
        ];
        for (kind, fits) in fits {
            assert_eq!(granted(kind, state), fits, "{kind:?} {state:?}");
        }
        let loan = Loan::in_state(MINE, WORDS, state);
        assert_eq!(loan.kind(Event::Posed), Kind::Borrow);
        assert_eq!(loan.kind(ask(Want::Show(1))), Kind::Show(1));
        assert_eq!(loan.kind(ask(Want::Return)), Kind::Return);
        let keep = (posed || on.is_some()).then_some(Kind::Keep(on));
        assert_eq!(loan.kind(ask(Want::Renew)), keep.unwrap_or(Kind::Nothing));
        for want in [Want::Show(0), Want::Renew, Want::Return] {
            assert_eq!(loan.kind(stranger(want)), Kind::Nothing);
        }
        assert_eq!(loan.kind(Event::Tick), Kind::Nothing);
    }
}

/// Seuls les états où il reste à faire donnent une heure ; à la fin des temps,
/// la dernière en est une comme une autre, et au-delà il n'y en a plus.
#[test]
fn l_heure_de_revenir_suit_l_etat() {
    for state in states() {
        let due = match state {
            State::Posed { until } | State::Shown { until, .. } => Some(until),
            State::Returning { at, .. } | State::Owing { at, .. } => Some(at.unwrap_or(0)),
            State::Erasing { .. } => Some(0),
            _ => None,
        };
        assert_eq!(
            Loan::in_state(MINE, WORDS, state).deadline(),
            due,
            "{state:?}"
        );
    }
    let posed = |now| {
        let mut loan = Loan::new(MINE, WORDS);
        loan.on(Event::Posed, Some(now));
        loan
    };
    let last = posed(u64::MAX - TENURE_NS);
    assert_eq!(last.state(), State::Posed { until: u64::MAX });
    assert_eq!(last.deadline(), Some(u64::MAX));
    let mut over = posed(u64::MAX);
    assert_eq!(over.deadline(), Some(u64::MAX));
    assert!(matches!(over.state(), State::Returning { .. }));
    over.on(Event::Tick, Some(u64::MAX));
    over.on(Event::Scanned(Err(STUCK)), Some(u64::MAX));
    over.on(Event::Revoked(true), Some(u64::MAX));
    assert_eq!(over.deadline(), Some(0));
}

/// L'état tient-il encore les images du pilote, dans l'ordre où l'on passe de
/// l'un à l'autre ? On n'en revient jamais.
const fn age(state: State) -> u8 {
    match state {
        State::Free => 0,
        State::Posed { .. }
        | State::Shown { .. }
        | State::Checking { .. }
        | State::Asked { .. } => 1,
        State::Watching(debt) | State::Revoking { debt, .. } if debt.tries >= TRIES => 3,
        State::Erasing { debt, .. } | State::Scanned(debt) if debt.tries >= TRIES => 4,
        State::Returning { .. }
        | State::Watching(_)
        | State::Revoking { .. }
        | State::Erasing { .. }
        | State::Scanned(_) => 2,
        State::Owing { .. } => 3,
        State::Returned | State::Lost(_) => 5,
    }
}

/// Les essais de rendre manqués, et comptés.
const fn tries_of(state: State) -> u32 {
    match state {
        State::Returning { debt, .. }
        | State::Watching(debt)
        | State::Revoking { debt, .. }
        | State::Erasing { debt, .. }
        | State::Scanned(debt) => debt.tries,
        State::Owing { .. } => TRIES,
        _ => 0,
    }
}

/// Des suites de demandes entières, chacune jouée jusqu'à sa réponse comme le
/// fait `Tenure::run`, l'horloge se taisant n'importe quand. Ce que voit
/// l'appelant est comparé à ce que la carte vient de prouver **pour cette
/// demande**, pas à l'état : emprunté, si la pose tient ; montré ou gardé, si la
/// carte l'a confirmé avant l'échéance et à une heure connue ; rendu, si le
/// balayage puis la table l'ont été. L'heure manquée une fois manque jusqu'à la
/// fin de la demande, comme dans `Tenure::run` : rien n'est accordé que « rendre »,
/// et aucun essai n'est compté. Perdu ou quitté, on n'y revient pas ; les
/// essais comptés sont au plus dix, espacés de 200 ms, et la fin est unique.
///
/// Et les images : reprises au pilote dès le premier essai de retour, effacées
/// une fois reprises et jamais avant, la table rendue ensuite seulement. Un
/// prêt abandonné ne les laisse accessibles que tant que le noyau refuse ; il les
/// redemande à la même cadence, et les efface dès qu'il les a, l'écran perdu.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn fuzz_une_reponse_favorable_dit_ce_qui_vient_d_etre_prouve() {
    let mut told = [0_u32; 11];
    campaign("igd-pret", |source| {
        let mut loan = Loan::new(MINE, WORDS);
        let mut now = 0;
        let (mut counted, mut ends, mut stuck) = (Vec::new(), 0, 0);
        let mut confirmed = false;
        let mut pages = Pages::Lent;
        // Ce que le pilote a dessiné, et qui reste.
        // Une tranche garde un mot du pilote, ou n'en garde plus.
        let mut kept = [true; 3];
        let (mut began, mut home, mut untimed) = (0, false, false);
        // Un noyau qui refuse longtemps ou toujours, un mot qui ne s'efface jamais.
        let mut deaf = [0, 0, TRIES + source.below(3) as u32, u32::MAX][source.index(4)];
        // Un écran qui revient rarement, ou toujours.
        let foreign = [8, 8, 8, 1][source.index(4)];
        let (mut owing, mut asked_at) = (false, None);
        let broken = (source.below(4) == 0).then(|| source.index(kept.len()));
        for turn in 0..source.below(120) {
            let first = if turn == 0 {
                [Event::Posed, Event::Posed, Event::Posed, Event::Unposed][source.index(4)]
            } else {
                match source.below(12) {
                    0 => ask(Want::Return),
                    1 => stranger([Want::Renew, Want::Return, Want::Show(0)][source.index(3)]),
                    2..=4 => Event::Tick,
                    5 | 6 => ask(Want::Renew),
                    7 if source.below(4) == 0 && !matches!(loan.state(), State::Erasing { .. }) => {
                        EVENTS[source.index(EVENTS.len())]
                    }
                    _ => ask(Want::Show(source.index(2) as u8)),
                }
            };
            let start = loan.state();
            let kind = loan.kind(first);
            let (mut event, mut proof) = (first, vec![first]);
            let mut blind = false;
            loop {
                now += [1, 16_000_000, RETRY_NS, TENURE_NS][source.index(4)] * source.below(2);
                // Elle manque à une lecture, et peut revenir à la suivante.
                let absent = source.below(12) == 0;
                blind |= absent;
                let clock = (!absent).then_some(now);
                let before = loan.state();
                untimed |= absent;
                let Step { order, report } = loan.on(event, clock);
                let after = loan.state();
                let what = format!("{before:?} {event:?} {clock:?} {after:?}");
                // Un essai de plus de compté : il a commencé et fini à l'heure,
                // effacement compris.
                let lost = age(before) == 2 && matches!(after, State::Lost(_));
                if tries_of(after) > tries_of(before) || lost {
                    assert!(clock.is_some() && !untimed, "{what}");
                    counted.push(began);
                }
                assert!(age(after) >= age(before), "{what}");
                assert!(age(before) != 5 || after == before, "{what}");
                owing |= age(after) == 3;
                let over = matches!(report, Some(Report::Returned | Report::Lost(..)));
                ends += u32::from(over);
                stuck += u32::from(matches!(report, Some(Report::Stuck(_))));
                // Un abandon se dit, puis ce que les images sont devenues.
                let told = u32::from(age(after) >= 3) + u32::from(owing && age(after) == 5);
                assert!(stuck <= 1 && ends == told, "{what}");
                let good = source.below(6) != 0;
                event = match order {
                    Order::Done => break,
                    Order::Check { .. } => Event::Checked(good.then_some(()).ok_or(DOUBT)),
                    Order::Show(rank) => {
                        assert_eq!(first, ask(Want::Show(rank as u8)), "{what}");
                        assert_eq!(event, Event::Checked(Ok(())), "{what}");
                        Event::Taken(good.then_some(()).ok_or(DOUBT))
                    }
                    // L'attente manque quelquefois : l'essai n'a pas lieu.
                    Order::Home { wait: true, .. } | Order::Revoke { wait: true, .. }
                        if source.below(4) == 0 =>
                    {
                        Event::Unrested
                    }
                    Order::Home { wait, shown } => {
                        if wait {
                            now += RETRY_NS;
                        }
                        // Abandonné, l'écran ne s'écrit plus.
                        assert!(age(before) != 3 || !shown, "{what}");
                        (began, untimed) = (now, absent);
                        home = source.below(foreign) == 0;
                        Event::Scanned(home.then_some(()).ok_or(STUCK))
                    }
                    Order::Revoke { wait, linger } => {
                        assert_eq!(linger, age(before) != 3, "{what}");
                        assert_eq!(pages, Pages::Lent, "{what}");
                        let again = age(before) == 3 && event == Event::Tick;
                        assert!(again || matches!(event, Event::Scanned(_)), "{what}");
                        if wait {
                            assert!(again, "{what}");
                            now += RETRY_NS;
                        }
                        if age(before) == 3 {
                            let apart = asked_at.is_none_or(|asked| now - asked >= RETRY_NS);
                            assert!(apart, "{what}");
                        }
                        asked_at = Some(now);
                        let done = deaf == 0 && good;
                        deaf -= u32::from(deaf != 0);
                        if done {
                            pages = Pages::Revoked;
                        }
                        Event::Revoked(done)
                    }
                    Order::Erase { from, count } => {
                        assert_eq!(pages, Pages::Revoked, "{what}");
                        assert!(count <= SLICE && from + count <= WORDS, "{what}");
                        // Un seul mot, dans n'importe quelle tranche, peut résister.
                        let at = (from / SLICE) as usize;
                        kept[at] &= broken == Some(at) || !good;
                        if from + count == WORDS && kept == [false; 3] {
                            pages = Pages::Erased;
                        }
                        Event::Erased(count - u64::from(kept[at]))
                    }
                    Order::Restore => {
                        assert_eq!(pages, Pages::Erased, "{what}");
                        assert!(home, "{what}");
                        Event::Restored(good.then_some(()).ok_or(STUCK))
                    }
                };
                proof.push(event);
            }
            let end = loan.state();
            confirmed |= proof[1..].ends_with(&[Event::Restored(Ok(()))]);
            // Un essai de retour ne finit pas sans avoir demandé les images.
            let tried = proof[1..]
                .iter()
                .any(|event| matches!(event, Event::Scanned(_)));
            let asked = proof[1..]
                .iter()
                .any(|event| matches!(event, Event::Revoked(_)));
            assert!(!tried || asked || pages != Pages::Lent, "{proof:?}");
            match end {
                State::Returned => assert_eq!(kept, [false; 3], "{proof:?}"),
                State::Lost(left) => assert_eq!(pages, left, "{proof:?}"),
                _ => {}
            }
            let checked = Event::Checked(Ok(()));
            let timely = !blind
                && match start {
                    State::Posed { until } | State::Shown { until, .. } => now < until,
                    _ => false,
                };
            let proven = match first {
                Event::Posed => turn == 0 && !blind,
                Event::Ask { decision, .. } if decision != MINE => false,
                Event::Ask { want, .. } => match want {
                    Want::Show(_) => timely && proof[1..] == [checked, Event::Taken(Ok(()))],
                    Want::Renew => timely && proof[1..] == [checked],
                    Want::Return => confirmed,
                },
                _ => false,
            };
            let said = granted(kind, end);
            assert_eq!(said, proven, "{start:?} {proof:?} {end:?}");
            let rank = match first {
                Event::Posed => 0,
                Event::Ask {
                    want: Want::Show(_),
                    ..
                } => 1,
                Event::Ask {
                    want: Want::Renew, ..
                } => 2,
                _ => 3,
            };
            told[rank] += u32::from(said);
        }
        assert!(counted.len() <= TRIES as usize, "{counted:?}");
        let apart = counted.windows(2).all(|two| two[1] - two[0] >= RETRY_NS);
        assert!(apart, "{counted:?}");
        told[4] += u32::from(loan.state() == State::Lost(Pages::Erased));
        told[5] += u32::from(stuck > 0);
        told[6] += u32::from(loan.state() == State::Lost(Pages::Revoked));
        told[7] += u32::from(matches!(loan.state(), State::Owing { .. }));
        told[9] += u32::from(owing && loan.state() == State::Lost(Pages::Erased));
        told[8] += u32::from(loan.state() == State::Returned);
        told[10] += u32::from(owing && loan.state() == State::Returned);
    });
    assert!(told.iter().all(|&count| count > 0), "{told:?}");
}
