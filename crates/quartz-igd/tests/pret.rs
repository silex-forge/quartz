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
    Doubt, Event, Loan, Order, RETRY_NS, Report, State, Step, Stuck, TENURE_NS, TRIES, Want,
};

const MINE: u64 = 0xD0_1234;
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

const EVENTS: [Event; 21] = [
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
    Event::Written(true),
    Event::Written(false),
    Event::Scanned(Ok(())),
    Event::Scanned(Err(STUCK)),
    Event::Restored(Ok(())),
    Event::Restored(Err(STUCK)),
];

type After = (State, Order, Option<Report>);

const NO: Order = Order::Answer(false);
const YES: Order = Order::Answer(true);

const fn returning(shown: bool, at: u64, tries: u32) -> State {
    State::Returning { shown, at, tries }
}

const fn watching(shown: bool, tries: u32, report: Option<Report>) -> After {
    let state = State::Watching { shown, tries };
    (state, Order::Home { shown }, report)
}

const fn refused(shown: bool, doubt: Doubt) -> After {
    (returning(shown, NOW, 0), NO, Some(Report::Refused(doubt)))
}

const fn kept(on: Option<usize>) -> State {
    let until = NOW + TENURE_NS;
    match on {
        Some(rank) => State::Shown { rank, until },
        None => State::Posed { until },
    }
}

const fn failed(shown: bool, tries: u32, why: Stuck) -> After {
    if tries + 1 == TRIES {
        return (State::Lost, NO, Some(Report::Lost(why)));
    }
    let report = if tries == 0 {
        Some(Report::Stuck(why))
    } else {
        None
    };
    (returning(shown, NOW + RETRY_NS, tries + 1), NO, report)
}

/// Tous les états, avec ce qui les distingue pour les règles.
fn states() -> Vec<State> {
    let mut states = vec![State::Free, State::Returned, State::Lost];
    // Une nanoseconde avant l'échéance, à l'échéance, après.
    for due in [NOW + 1, NOW, NOW - 1] {
        states.push(State::Posed { until: due });
        states.extend([0, 1].map(|rank| State::Shown { rank, until: due }));
        for shown in [false, true] {
            states.extend([0, 3, TRIES - 1].map(|tries| returning(shown, due, tries)));
        }
    }
    for on in [None, Some(0), Some(1)] {
        let others = [None, Some(0), Some(1)].into_iter();
        let nexts = others.filter(|next| next.is_none() || *next != on);
        states.extend(nexts.map(|next| State::Checking { on, next }));
    }
    states.extend([0, 1].map(|rank| State::Asked { rank }));
    for shown in [false, true] {
        for tries in [0, 3, TRIES - 1] {
            states.push(State::Watching { shown, tries });
            states.push(State::Scanned { shown, tries });
        }
    }
    states
}

/// La table, écrite à part du code : d'abord ce qui est admis, puis, pour
/// chaque état, le refus de tout le reste.
fn expected(state: State, event: Event) -> After {
    let mine = !matches!(event, Event::Ask { decision, .. } if decision != MINE);
    let wanted = match event {
        Event::Ask { want, .. } if mine => Some(want),
        _ => None,
    };
    match state {
        State::Free => match event {
            Event::Posed => (kept(None), YES, None),
            Event::Unposed => watching(false, 0, None),
            Event::Untouched => (state, NO, Some(Report::Untouched)),
            _ => (state, NO, None),
        },
        State::Posed { until } | State::Shown { until, .. } => {
            let on = match state {
                State::Shown { rank, .. } => Some(rank),
                _ => None,
            };
            let shown = on.is_some();
            let late = until <= NOW;
            match (event, wanted) {
                (Event::Tick, _) if late => watching(shown, 0, Some(Report::Silent)),
                (Event::Tick, _) => (state, NO, None),
                (Event::Gone, _) | (_, Some(Want::Return)) => watching(shown, 0, None),
                (_, Some(Want::Renew)) if !late => {
                    let next = None;
                    (
                        State::Checking { on, next },
                        Order::Check { on, next },
                        None,
                    )
                }
                (_, Some(Want::Show(rank))) if !late && on != Some(rank) => {
                    let next = Some(rank);
                    (
                        State::Checking { on, next },
                        Order::Check { on, next },
                        None,
                    )
                }
                _ => refused(shown, Doubt::Refused),
            }
        }
        State::Checking { on, next } => match (event, next) {
            (Event::Checked(Ok(())), None) => (kept(on), YES, None),
            (Event::Checked(Ok(())), Some(rank)) => {
                (State::Asked { rank }, Order::Show(rank), None)
            }
            (Event::Checked(Err(doubt)), _) => refused(on.is_some(), doubt),
            _ => refused(on.is_some(), Doubt::Refused),
        },
        State::Asked { rank } => match event {
            Event::Written(true) => (kept(Some(rank)), YES, None),
            _ => refused(true, Doubt::Refused),
        },
        State::Returning { shown, at, tries } => {
            let again = event == Event::Tick || wanted == Some(Want::Return);
            if again && at <= NOW {
                watching(shown, tries, None)
            } else {
                (state, NO, None)
            }
        }
        State::Watching { shown, tries } => match event {
            Event::Scanned(Ok(())) => (State::Scanned { shown, tries }, Order::Restore, None),
            Event::Scanned(Err(why)) => failed(shown, tries, why),
            _ => failed(shown, tries, Stuck::Unconfirmed),
        },
        State::Scanned { shown, tries } => match event {
            Event::Restored(Ok(())) => (State::Returned, YES, Some(Report::Returned)),
            Event::Restored(Err(why)) => failed(shown, tries, why),
            _ => failed(shown, tries, Stuck::TableKept),
        },
        State::Returned if wanted == Some(Want::Return) => (state, YES, None),
        State::Returned | State::Lost => (state, NO, None),
    }
}

#[test]
fn chaque_etat_face_a_chaque_evenement() {
    for state in states() {
        for event in EVENTS {
            let mut loan = Loan::in_state(MINE, state);
            let Step { order, report } = loan.on(event, Some(NOW));
            let after = (loan.state(), order, report);
            assert_eq!(after, expected(state, event), "{state:?} {event:?}");
        }
    }
}

/// Sans heure, rien ne se prête ni ne se garde, et rien n'attend.
#[test]
fn sans_heure_rien_ne_se_garde() {
    for state in states() {
        for event in EVENTS {
            let mut loan = Loan::in_state(MINE, state);
            let step = loan.on(event, None);
            let what = format!("{state:?} {event:?}");
            let after = loan.state();
            let held = matches!(after, State::Posed { .. } | State::Shown { .. });
            assert!(!held, "{what}");
            let asked = matches!(step.order, Order::Check { .. });
            assert!(!asked, "{what}");
            if event == Event::Tick && matches!(state, State::Returning { .. }) {
                assert!(matches!(after, State::Watching { .. }), "{what}");
            }
        }
    }
}

/// Seuls les états où il reste à faire donnent une heure.
#[test]
fn l_heure_de_revenir_suit_l_etat() {
    for state in states() {
        let due = match state {
            State::Posed { until } | State::Shown { until, .. } => Some(until),
            State::Returning { at, .. } => Some(at),
            _ => None,
        };
        assert_eq!(Loan::in_state(MINE, state).deadline(), due, "{state:?}");
    }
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
        State::Returning { .. } | State::Watching { .. } | State::Scanned { .. } => 2,
        State::Returned | State::Lost => 3,
    }
}

/// Des suites d'événements quelconques, plausibles ou non. À chaque pas :
/// montrée, seulement si la bonne décision vient de la demander et que la carte
/// vient d'être relue ; rendu, seulement si le balayage vient d'être confirmé
/// et la table rendue ; perdu ou quitté, on n'y revient pas ; au plus dix
/// essais, et une seule fin.
#[test]
#[cfg_attr(miri, ignore = "trop long, et la crate interdit `unsafe`")]
fn fuzz_les_invariants_tiennent_sur_toute_suite() {
    let (mut shown, mut returned, mut lost) = (0_u32, 0_u32, 0_u32);
    campaign("igd-pret", |source| {
        let mut loan = Loan::new(MINE);
        let mut now = 0;
        let (mut homes, mut ends) = (0, 0);
        // Les trois derniers événements, le plus récent d'abord.
        let mut past = [Event::Tick; 3];
        let mut order = NO;
        for _ in 0..source.below(120) {
            // Le plus souvent, l'issue que l'ordre attend.
            let good = source.below(6) != 0;
            let event = match order {
                _ if source.below(12) == 0 => EVENTS[source.index(EVENTS.len())],
                Order::Check { .. } if good => Event::Checked(Ok(())),
                Order::Check { .. } => Event::Checked(Err(DOUBT)),
                Order::Show(_) => Event::Written(good),
                Order::Home { .. } if source.below(3) == 0 => Event::Scanned(Ok(())),
                Order::Home { .. } => Event::Scanned(Err(STUCK)),
                Order::Restore if good => Event::Restored(Ok(())),
                Order::Restore => Event::Restored(Err(STUCK)),
                Order::Answer(_) if loan.state() == State::Free => Event::Posed,
                Order::Answer(_) => match source.below(12) {
                    0 => ask(Want::Return),
                    1 => stranger([Want::Renew, Want::Return][source.index(2)]),
                    2..=4 => Event::Tick,
                    5 | 6 => ask(Want::Renew),
                    _ => ask(Want::Show(source.index(2))),
                },
            };
            now += [0, 16_000_000, RETRY_NS, TENURE_NS][source.index(4)] * source.below(2);
            let clock = (source.below(100) != 0).then_some(now);
            let before = loan.state();
            let step = loan.on(event, clock);
            let after = loan.state();
            past = [event, past[0], past[1]];
            order = step.order;
            let what = format!("{before:?} {past:?} {after:?}");

            assert!(age(after) >= age(before), "{what}");
            if age(before) == 3 {
                assert_eq!(after, before, "{what}");
            }
            if let Order::Show(rank) = order {
                let asked = [Event::Checked(Ok(())), ask(Want::Show(rank))];
                assert_eq!(past[..2], asked, "{what}");
            }
            if let State::Shown { rank, .. } = after
                && !matches!(before, State::Shown { rank: old, .. } if old == rank)
                && !matches!(before, State::Checking { on: Some(old), .. } if old == rank)
            {
                shown += 1;
                let written = [
                    Event::Written(true),
                    Event::Checked(Ok(())),
                    ask(Want::Show(rank)),
                ];
                assert_eq!(past, written, "{what}");
            }
            if after == State::Returned && before != after {
                returned += 1;
                let confirmed = [Event::Restored(Ok(())), Event::Scanned(Ok(()))];
                assert_eq!(past[..2], confirmed, "{what}");
            }
            // « Rendu » ne se répond que rendu, et au pilote de ce prêt.
            if event == ask(Want::Return) || event == stranger(Want::Return) {
                let known = event == ask(Want::Return);
                let said = order == YES;
                assert_eq!(said, known && after == State::Returned, "{what}");
            }
            lost += u32::from(after == State::Lost && before != after);
            homes += u32::from(matches!(order, Order::Home { .. }));
            ends += u32::from(matches!(
                step.report,
                Some(Report::Returned | Report::Lost(_))
            ));
            assert!(homes <= TRIES && ends <= 1, "{what}");
            assert_eq!(ends == 1, age(after) == 3, "{what}");
        }
    });
    assert!(
        shown > 0 && returned > 0 && lost > 0,
        "{shown} {returned} {lost}"
    );
}
