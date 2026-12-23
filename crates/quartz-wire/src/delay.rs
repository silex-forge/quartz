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
//! Le noyau compte le temps à 1 000 Hz : un sommeil finit jusqu'à une
//! milliseconde après son échéance. [`pause`] rend donc la durée
//! réellement attendue, pour qu'une boucle bornée en temps compte le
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

/// Pourquoi une attente n'a pas été faite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// Plus de [`PAUSE_MAX_NS`] : refusée sans attendre.
    TooLong,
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
/// [`Error::TooLong`] au-delà de [`PAUSE_MAX_NS`], sans attendre ; sinon
/// la première erreur de l'horloge : l'attente n'est alors pas faite.
pub fn pause<C: Clock>(clock: &mut C, ns: u64) -> Result<u64, Error<C::Error>> {
    if ns > PAUSE_MAX_NS {
        return Err(Error::TooLong);
    }
    if ns <= SLEEP_FROM_NS {
        return Ok(clock.spin(ns).map(|()| ns)?);
    }
    let start = clock.now()?;
    let deadline = start.saturating_add(ns);
    loop {
        let now = clock.now()?;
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
