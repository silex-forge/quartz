//! Les attentes des pilotes : actives pour les microsecondes, en dormant
//! au-delà, jamais plus de 2 ms d'attente active d'un coup (relecture de
//! la 0.37.0, M1 : `spin_delay` refuse au-delà, sans attendre).
#![allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing
)]

use quartz_wire::delay::{
    Cadence, Clock, Error, Idle, PAUSE_MAX_NS, REST_NS, REST_YIELDS, Rested, SLEEP_FROM_NS,
    SPIN_MAX_NS, STALLED_WAKES, deadline, pause, rest,
};

#[test]
fn a_deadline_is_never_the_one_that_means_never() {
    const NEVER: u64 = u64::MAX;
    assert_eq!(deadline(Some(5), 7), 12);
    assert_eq!(deadline(None, 7), 0);
    assert_eq!(deadline(Some(NEVER - 8), 7), NEVER - 1);
    for now in [NEVER - 7, NEVER - 6, NEVER] {
        assert_eq!(deadline(Some(now), 7), NEVER - 1);
    }
}

/// L'horloge de Basalte, réduite à ce qui compte : `spin_delay` refuse
/// au-delà de 2 ms sans attendre, un sommeil peut finir tôt.
struct Basalte {
    now: u64,
    spun: u64,
    slept: u64,
    longest_spin: u64,
    /// Un sommeil sur deux finit à mi-chemin (réveil tôt).
    early: bool,
    turn: bool,
    broken: bool,
}

impl Basalte {
    fn new() -> Self {
        Self {
            now: 1_000,
            spun: 0,
            slept: 0,
            longest_spin: 0,
            early: false,
            turn: false,
            broken: false,
        }
    }
}

impl Clock for Basalte {
    type Error = &'static str;
    fn now(&mut self) -> Result<u64, Self::Error> {
        if self.broken {
            Err("horloge")
        } else {
            Ok(self.now)
        }
    }
    fn spin(&mut self, ns: u64) -> Result<(), Self::Error> {
        if ns > SPIN_MAX_NS {
            return Err("refusé sans attendre");
        }
        self.now += ns;
        self.spun += ns;
        self.longest_spin = self.longest_spin.max(ns);
        Ok(())
    }
    fn sleep_until(&mut self, deadline: u64) -> Result<(), Self::Error> {
        let target = if self.early && {
            self.turn = !self.turn;
            self.turn
        } {
            self.now + (deadline.saturating_sub(self.now)) / 2
        } else {
            deadline
        };
        self.slept += target.saturating_sub(self.now);
        self.now = self.now.max(target);
        Ok(())
    }
}

#[test]
fn a_short_pause_spins_for_its_whole_length() {
    let mut clock = Basalte::new();
    assert_eq!(pause(&mut clock, 10_000), Ok(10_000));
    assert_eq!((clock.spun, clock.slept, clock.now), (10_000, 0, 11_000));
}

#[test]
fn a_long_pause_lasts_its_length_and_sleeps_instead_of_spinning() {
    // Le repos de 25 ms entre deux réveils de la carte Intel.
    let mut clock = Basalte::new();
    assert_eq!(pause(&mut clock, 25_000_000), Ok(25_000_000));
    assert!(clock.now - 1_000 >= 25_000_000, "{} ns", clock.now - 1_000);
    assert_eq!(clock.spun, 0);
    assert!(clock.longest_spin <= SPIN_MAX_NS);
    // Les 50 ms d'une attente du pilote Realtek.
    let mut clock = Basalte::new();
    pause(&mut clock, 50_000_000).unwrap();
    assert!(clock.now - 1_000 >= 50_000_000);
    assert_eq!(clock.spun, 0);
}

#[test]
fn a_sleep_that_ends_early_is_finished_without_spinning_long() {
    let mut clock = Basalte::new();
    clock.early = true;
    pause(&mut clock, 25_000_000).unwrap();
    assert!(clock.now - 1_000 >= 25_000_000);
    // Le reste sous le seuil se finit en attente active, jamais au-delà.
    assert!(clock.spun <= SLEEP_FROM_NS, "{} ns actifs", clock.spun);
    assert!(clock.longest_spin <= SPIN_MAX_NS);
}

#[test]
fn every_length_is_waited_at_least_and_never_spins_more_than_the_kernel_allows() {
    for ns in [
        0,
        1,
        999,
        SLEEP_FROM_NS - 1,
        SLEEP_FROM_NS,
        SLEEP_FROM_NS + 1,
        SPIN_MAX_NS,
        SPIN_MAX_NS + 1,
        3_000_000,
        150_000_000,
        2_200_000_000,
    ] {
        for early in [false, true] {
            let mut clock = Basalte::new();
            clock.early = early;
            let waited = pause(&mut clock, ns).unwrap();
            assert!(clock.now - 1_000 >= ns, "{ns} ns");
            assert_eq!(waited, clock.now - 1_000, "{ns} ns : durée rendue");
            assert!(clock.longest_spin <= SPIN_MAX_NS, "{ns} ns");
            assert!(
                clock.spun <= SLEEP_FROM_NS.max(ns.min(SLEEP_FROM_NS)),
                "{ns} ns : {} actifs",
                clock.spun
            );
        }
    }
}

#[test]
fn a_sleep_that_ends_late_says_how_long_it_really_took() {
    // L'horloge à 1 000 Hz : le sommeil finit à la milliseconde suivante.
    struct Ticks(u64);
    impl Clock for Ticks {
        type Error = ();
        fn now(&mut self) -> Result<u64, ()> {
            Ok(self.0)
        }
        fn spin(&mut self, ns: u64) -> Result<(), ()> {
            self.0 += ns;
            Ok(())
        }
        fn sleep_until(&mut self, deadline: u64) -> Result<(), ()> {
            self.0 = deadline.div_ceil(1_000_000) * 1_000_000 + 1_000_000;
            Ok(())
        }
    }
    let mut clock = Ticks(300_000);
    assert_eq!(pause(&mut clock, 1_000_000), Ok(2_700_000));
}

#[test]
fn a_clock_error_is_returned_not_swallowed() {
    let mut clock = Basalte::new();
    clock.broken = true;
    assert_eq!(pause(&mut clock, 25_000_000), Err(Error::Clock("horloge")));
}

#[test]
fn a_pause_beyond_a_minute_is_refused_without_waiting() {
    // Relecture du correctif : une durée proche de `u64::MAX` saturait
    // l'échéance en « aucune échéance ».
    for ns in [PAUSE_MAX_NS + 1, u64::MAX - 1, u64::MAX] {
        let mut clock = Basalte::new();
        assert_eq!(pause(&mut clock, ns), Err(Error::TooLong), "{ns} ns");
        assert_eq!(clock.now, 1_000, "{ns} ns : rien attendu");
    }
    let mut clock = Basalte::new();
    assert_eq!(pause(&mut clock, PAUSE_MAX_NS), Ok(PAUSE_MAX_NS));
    assert_eq!(PAUSE_MAX_NS, 60_000_000_000);
}

/// L'horloge d'un `park` d'iwl : sommeil, attente sans échéance, et cessions
/// du cœur comptées, chacune refusable.
struct Parked {
    clock: Basalte,
    forever_refused: bool,
    forever: u32,
    yields: u32,
}

impl Clock for Parked {
    type Error = &'static str;
    fn now(&mut self) -> Result<u64, Self::Error> {
        self.clock.now()
    }
    fn spin(&mut self, ns: u64) -> Result<(), Self::Error> {
        self.clock.spin(ns)
    }
    fn sleep_until(&mut self, deadline: u64) -> Result<(), Self::Error> {
        self.clock.sleep_until(deadline)
    }
}

impl Idle for Parked {
    fn sleep_forever(&mut self) -> Result<(), Self::Error> {
        self.forever += 1;
        if self.forever_refused {
            Err("attente refusée")
        } else {
            Ok(())
        }
    }
    fn yield_now(&mut self) {
        self.yields += 1;
    }
}

fn parked(clock_broken: bool, forever_refused: bool) -> Parked {
    let mut clock = Basalte::new();
    clock.broken = clock_broken;
    Parked {
        clock,
        forever_refused,
        forever: 0,
        yields: 0,
    }
}

#[test]
fn a_rest_sleeps_a_second_when_the_clock_works() {
    // Relecture de b054d21, p3 : `park` ne tient jamais un cœur à vide.
    let mut idle = parked(false, false);
    assert_eq!(rest(&mut idle), Rested::Slept);
    assert!(idle.clock.slept >= REST_NS - SLEEP_FROM_NS);
    assert_eq!((idle.forever, idle.yields), (0, 0));
}

#[test]
fn without_clock_a_rest_waits_without_end() {
    let mut idle = parked(true, false);
    assert_eq!(rest(&mut idle), Rested::Forever);
    assert_eq!((idle.forever, idle.yields), (1, 0));
}

#[test]
fn with_nothing_left_a_rest_still_gives_the_core_away_a_bounded_number_of_times() {
    let mut idle = parked(true, true);
    assert_eq!(rest(&mut idle), Rested::Yielded);
    assert_eq!((idle.forever, idle.yields), (1, REST_YIELDS));
    const { assert!(REST_YIELDS > 0) };
}

#[test]
fn a_quiet_card_is_read_less_and_less_and_a_busy_one_at_once() {
    let mut cadence = Cadence::new(2, 10);
    // Rien n'arrive : l'attente double, bornée.
    let quiet: Vec<u64> = (0..5).map(|_| cadence.next(false)).collect();
    assert_eq!(quiet, [2, 4, 8, 10, 10]);
    // Une trame : la relecture courte, aussitôt et tant que ça dure.
    assert_eq!([cadence.next(true), cadence.next(true)], [2, 2]);
    assert_eq!([cadence.next(false), cadence.next(false)], [4, 8]);
}

#[test]
fn a_cadence_never_overflows_nor_goes_past_its_slowest() {
    let mut cadence = Cadence::new(u64::MAX / 2 + 1, u64::MAX);
    assert_eq!(cadence.next(false), u64::MAX / 2 + 1);
    assert_eq!(cadence.next(false), u64::MAX);
    assert_eq!(cadence.next(false), u64::MAX);
    // Bornes à l'envers : la plus lente gagne.
    let mut cadence = Cadence::new(5, 3);
    assert_eq!([cadence.next(true), cadence.next(false)], [3, 3]);
}

/// Une horloge qui répond sans avancer, ou qui recule ; ses sommeils
/// rendent la main aussitôt.
struct Stopped {
    /// Les heures rendues, la dernière sans fin.
    hours: Vec<u64>,
    sleeps: u32,
}

impl Clock for Stopped {
    type Error = &'static str;
    fn now(&mut self) -> Result<u64, Self::Error> {
        Ok(if self.hours.len() > 1 {
            self.hours.remove(0)
        } else {
            self.hours[0]
        })
    }
    fn spin(&mut self, _: u64) -> Result<(), Self::Error> {
        Ok(())
    }
    fn sleep_until(&mut self, _: u64) -> Result<(), Self::Error> {
        self.sleeps += 1;
        assert!(self.sleeps < 10_000, "l'attente ne finit pas");
        Ok(())
    }
}

#[test]
fn a_clock_that_answers_but_does_not_advance_ends_the_pause() {
    let end = 1_000 + 25_000_000;
    for hours in [
        vec![1_000],
        vec![5_000, 4_000, 3_000],
        vec![1_000, 9_000, 2_000],
    ] {
        let mut clock = Stopped { hours, sleeps: 0 };
        assert_eq!(pause(&mut clock, 25_000_000), Err(Error::Frozen));
        // Un réveil de plus : celui de la seule avancée.
        assert!(clock.sleeps <= STALLED_WAKES + 1, "{}", clock.sleeps);
    }
    // Lente mais vivante : attendue jusqu'au bout, autant de réveils qu'il
    // en faut.
    let hours: Vec<u64> = (0..=1_000).map(|step| 1_000 + step * 25_000).collect();
    assert_eq!(hours.last(), Some(&end));
    let mut clock = Stopped { hours, sleeps: 0 };
    assert!(pause(&mut clock, 25_000_000).is_ok());
    assert!(clock.sleeps > STALLED_WAKES);
    // Un réveil sur deux sans avancée : lente, pas arrêtée.
    let hours = (0..=2_001).map(|step| 1_000 + step / 2 * 25_000).collect();
    let mut clock = Stopped { hours, sleeps: 0 };
    assert!(pause(&mut clock, 25_000_000).is_ok());
}

/// Une échéance saturée voudrait dire « aucune échéance » au noyau.
#[test]
fn a_deadline_past_the_end_of_time_is_refused() {
    let mut clock = Stopped {
        hours: vec![u64::MAX - 1_000],
        sleeps: 0,
    };
    assert_eq!(pause(&mut clock, 25_000_000), Err(Error::TooLong));
    assert_eq!(clock.sleeps, 0);
}
