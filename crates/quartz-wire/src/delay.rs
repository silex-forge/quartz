//! Les attentes des pilotes (relecture de la 0.37.0, M1).
//!
//! `basalte_sys::spin_delay` est une attente active, refusée au-delà de
//! 2 ms sans attendre : un pilote qui l'appelait pour 25 ms et ignorait
//! l'erreur n'attendait rien. [`pause`] attend activement les durées
//! courtes (jusqu'à [`SLEEP_FROM_NS`]) et dort au-delà, à l'horloge du
//! noyau, jusqu'à l'échéance : le cœur est rendu ; un réveil tôt est
//! suivi d'un nouveau sommeil, ou de la fin en attente active quand il
//! reste moins que le seuil. Jamais plus de [`SPIN_MAX_NS`] d'attente
//! active d'un coup ; toute erreur de l'horloge est rendue.
//!
//! Un sommeil finit après son échéance : de peu si le noyau tient des
//! échéances fines, jusqu'à 10 ms sinon, et plus sur un cœur occupé.
//! [`pause`] rend donc la durée réellement attendue, pour qu'une boucle bornée en temps compte le
//! temps passé et non les attentes demandées.

/// Attente active d'un coup, au plus : celle de `spin_delay` (Basalte,
/// `MAX_SPIN_NS`).
pub const SPIN_MAX_NS: u64 = 2_000_000;
/// Au-delà de cette durée, l'attente dort au lieu de tourner : une
/// demi-période de l'horloge du noyau.
pub const SLEEP_FROM_NS: u64 = 500_000;
const _: () = assert!(SLEEP_FROM_NS <= SPIN_MAX_NS);
/// Attente la plus longue permise : une minute. Au-delà, la durée est
/// refusée : une durée proche de `u64::MAX` saturait l'échéance en
/// « aucune échéance ».
pub const PAUSE_MAX_NS: u64 = 60_000_000_000;

/// Réveils de suite sans que l'horloge avance, au plus : au-delà, elle est
/// tenue pour arrêtée.
pub const STALLED_WAKES: u32 = 16;

/// L'échéance d'une attente de `ns` à partir de `now`, pour un appel au noyau, à qui
/// `u64::MAX` veut dire « jamais » : elle ne vaut jamais cela. Sans heure, 0 : ne pas
/// attendre.
#[must_use]
pub const fn deadline(now: Option<u64>, ns: u64) -> u64 {
    match now {
        Some(now) => {
            let at = now.saturating_add(ns);
            if at == u64::MAX { u64::MAX - 1 } else { at }
        }
        None => 0,
    }
}

/// Pourquoi une attente n'a pas été faite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// Plus de [`PAUSE_MAX_NS`], ou une échéance que l'horloge ne sait pas
    /// dire : refusée sans attendre.
    TooLong,
    /// L'horloge répond, mais n'avance plus ([`STALLED_WAKES`]) : la durée
    /// n'est pas tenue.
    Frozen,
    /// L'horloge a refusé.
    Clock(E),
}

impl<E> From<E> for Error<E> {
    fn from(error: E) -> Self {
        Self::Clock(error)
    }
}

/// L'horloge du noyau, vue d'un pilote.
pub trait Clock {
    /// Ce que le noyau refuse.
    type Error;
    /// L'heure monotone, en ns.
    ///
    /// # Errors
    ///
    /// Une horloge refusée.
    fn now(&mut self) -> Result<u64, Self::Error>;
    /// Attend activement `ns` ns, au plus [`SPIN_MAX_NS`].
    ///
    /// # Errors
    ///
    /// Une attente refusée.
    fn spin(&mut self, ns: u64) -> Result<(), Self::Error>;
    /// Dort jusqu'à l'échéance `deadline` (ns monotones), ou moins.
    ///
    /// # Errors
    ///
    /// Un sommeil refusé.
    fn sleep_until(&mut self, deadline: u64) -> Result<(), Self::Error>;
}

/// Attend au moins `ns` nanosecondes, et rend la durée attendue : `ns`
/// pour une attente active, la durée mesurée pour un sommeil.
///
/// # Errors
///
/// [`Error::TooLong`] au-delà de [`PAUSE_MAX_NS`], sans attendre ;
/// [`Error::Frozen`] si l'horloge n'avance plus ; sinon la première erreur
/// de l'horloge : l'attente n'est alors pas faite. Un noyau dont le sommeil
/// ne rendrait jamais la main n'est pas couvert : rien ici ne tourne plus.
pub fn pause<C: Clock>(clock: &mut C, ns: u64) -> Result<u64, Error<C::Error>> {
    if ns > PAUSE_MAX_NS {
        return Err(Error::TooLong);
    }
    if ns <= SLEEP_FROM_NS {
        return Ok(clock.spin(ns).map(|()| ns)?);
    }
    let start = clock.now()?;
    let deadline = start
        .checked_add(ns)
        .filter(|&deadline| deadline != u64::MAX)
        .ok_or(Error::TooLong)?;
    let (mut latest, mut stalled) = (start, 0_u32);
    loop {
        let now = clock.now()?;
        if now > latest {
            (latest, stalled) = (now, 0);
        } else if stalled >= STALLED_WAKES {
            return Err(Error::Frozen);
        } else {
            stalled = stalled.saturating_add(1);
        }
        match deadline.checked_sub(now) {
            Some(left) if left > SLEEP_FROM_NS => clock.sleep_until(deadline)?,
            Some(left) if left > 0 => {
                clock.spin(left)?;
                return Ok(deadline.saturating_sub(start));
            }
            _ => return Ok(now.saturating_sub(start)),
        }
    }
}

/// Le repos d'une boucle qui ne peut que recommencer : une seconde.
pub const REST_NS: u64 = 1_000_000_000;
/// Cessions du cœur d'un repos sans horloge ni attente possible.
pub const REST_YIELDS: u32 = 1_000;

/// L'attente sans horloge d'un pilote qui n'a plus rien à faire.
pub trait Idle: Clock {
    /// Attend sans échéance (rien ne réveille ; un réveil rend `Ok`).
    ///
    /// # Errors
    ///
    /// Une attente refusée.
    fn sleep_forever(&mut self) -> Result<(), Self::Error>;
    /// Cède le cœur, une fois.
    fn yield_now(&mut self);
}

/// Ce qu'a été un repos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rested {
    /// [`REST_NS`] dormies.
    Slept,
    /// L'horloge refusée : une attente sans échéance, finie par un réveil.
    Forever,
    /// L'horloge et l'attente refusées : [`REST_YIELDS`] cessions du cœur.
    Yielded,
}

/// Un repos entre deux essais d'une boucle sans fin (`park` d'`iwl`,
/// relecture de b054d21, p3) : [`REST_NS`] de sommeil ; l'horloge refusée,
/// une attente sans échéance, qui ne demande pas d'horloge ; elle aussi
/// refusée, [`REST_YIELDS`] cessions du cœur : jamais une boucle qui
/// tourne sans rendre le processeur.
pub fn rest<C: Idle>(clock: &mut C) -> Rested {
    if pause(clock, REST_NS).is_ok() {
        return Rested::Slept;
    }
    if clock.sleep_forever().is_ok() {
        return Rested::Forever;
    }
    for _ in 0..REST_YIELDS {
        clock.yield_now();
    }
    Rested::Yielded
}

/// Le rythme de relecture d'une carte sans interruption : courte tant que
/// quelque chose arrive, elle double à chaque relecture vide, bornée. Le
/// noyau n'arrondit plus une échéance à son battement de 10 ms : 2 ms
/// demandées sans fin seraient 500 réveils par seconde pour rien.
#[derive(Debug, Clone, Copy)]
pub struct Cadence {
    quick: u64,
    slow: u64,
    next: u64,
}

impl Cadence {
    /// De `quick` à `slow` nanosecondes ; `slow` l'emporte s'il est plus court.
    #[must_use]
    pub const fn new(quick: u64, slow: u64) -> Self {
        let quick = if quick < slow { quick } else { slow };
        Self {
            quick,
            slow,
            next: quick,
        }
    }

    /// L'attente avant la prochaine relecture ; `busy` : il est arrivé ou parti
    /// quelque chose depuis la dernière question, ou une réponse est attendue.
    pub fn next(&mut self, busy: bool) -> u64 {
        let wait = if busy { self.quick } else { self.next };
        self.next = wait.saturating_mul(2).min(self.slow);
        wait
    }
}
