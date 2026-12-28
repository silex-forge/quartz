//! Regarder la carte : des attentes finies, un balayage suivi, et ce qui
//! suffit pour croire une adresse montrée. Rien ici ne sait écrire. Le
//! gestionnaire et le pilote s'en servent, chacun pour ce qu'il a demandé.

use super::Doubt;
use crate::screen::{Seen, look};
use crate::survey::{FASTEST_NS, SLOWEST_NS};
use crate::{Clock, Firmware, Registers, regs};

/// Entre deux regards à la carte.
const LOOK_NS: u64 = 1_000_000;
/// Temps laissé à la carte pour prendre une adresse : 250 ms.
pub const CONFIRM_NS: u64 = 250_000_000;
/// Pas du compteur à voir avant de croire une image montrée, comptés d'une
/// lecture faite **après** avoir vu l'adresse prise : le premier finit un
/// balayage déjà commencé, les deux suivants en sont des entiers.
pub(super) const CONFIRM_FRAMES: u32 = 3;

/// Une attente, finie même si l'horloge ne répond pas, s'arrête ou rampe.
pub(super) struct Watch {
    now: u64,
    end: u64,
}

impl Watch {
    pub fn new(clock: &mut impl Clock, ns: u64) -> Self {
        let now = clock.now().unwrap_or(0);
        Self {
            now,
            end: now.saturating_add(ns),
        }
    }

    /// Attend un peu, et rend la durée passée ; `None` quand le temps est
    /// écoulé.
    pub fn tick(&mut self, clock: &mut impl Clock) -> Option<u64> {
        if self.now >= self.end {
            return None;
        }
        clock.pause(LOOK_NS);
        // Une horloge arrêtée n'allonge pas l'attente.
        let least = self.now.saturating_add(LOOK_NS);
        let now = clock.now().map_or(least, |now| now.max(least));
        let passed = now.saturating_sub(self.now);
        self.now = now;
        Some(passed)
    }
}

/// Le balayage, suivi d'un regard à l'autre par le compteur de la carte.
#[derive(Debug, Clone, Copy)]
pub(super) struct Beat {
    /// Le compteur au premier regard où l'image était balayée.
    since: u32,
    frame: u32,
    /// Temps passé depuis le dernier rafraîchissement compté.
    still: u64,
}

impl Beat {
    const fn new(frame: u32) -> Self {
        Self {
            since: frame,
            frame,
            still: 0,
        }
    }

    /// Rafraîchissements comptés depuis le premier regard.
    const fn count(&self) -> u32 {
        self.frame.wrapping_sub(self.since)
    }

    /// Le compteur vaut `frame`, entre `least` et `most` nanosecondes après
    /// le regard d'avant. Faux : il a reculé, bondi, ou n'avance pas assez.
    fn goes_on(&mut self, frame: u32, least: u64, most: u64) -> bool {
        // Un recul fait ici un nombre immense.
        let step = u64::from(frame.wrapping_sub(self.frame));
        self.still = self.still.saturating_add(least);
        let sound = self.still <= SLOWEST_NS.saturating_mul(2).saturating_mul(step.max(1))
            && step <= (most / FASTEST_NS).saturating_add(1);
        if step != 0 {
            self.frame = frame;
            self.still = 0;
        }
        sound
    }
}

/// Le même suivi, d'une demande du pilote à l'autre, aussi longtemps qu'il
/// tient l'écran.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pulse {
    beat: Beat,
    /// L'heure juste avant et juste après le dernier regard : entre deux
    /// regards, le pilote a pu être suspendu.
    looked: (u64, u64),
}

impl Pulse {
    /// Regarde l'écran, et dit si le compteur a avancé comme le temps passé
    /// depuis `last`. Sans horloge, rien ne se suit : faux.
    pub fn look(
        last: &mut Option<Self>,
        board: &mut (impl Registers + Clock),
        firmware: &Firmware,
    ) -> (Seen, bool) {
        let before = board.now();
        let seen = look(board, firmware);
        let Some(looked) = before.zip(board.now()) else {
            return (seen, false);
        };
        let mut sound = true;
        let mut beat = Beat::new(seen.frame);
        if let Some(last) = last {
            let least = looked.0.saturating_sub(last.looked.1);
            let most = looked.1.saturating_sub(last.looked.0);
            sound = last.beat.goes_on(seen.frame, least, most);
            beat = last.beat;
        }
        *last = Some(Self { beat, looked });
        (seen, sound)
    }
}

/// L'écran tel qu'il a été jugé, à quoi chaque regard se compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Eye {
    pub firmware: Firmware,
    /// Fautes de lecture que la carte disait déjà avant nous.
    pub trouble: u64,
}

impl Eye {
    /// L'écran a-t-il ses réglages, sans faute de lecture nouvelle ?
    pub fn trust(&self, seen: &Seen) -> Result<(), Doubt> {
        if !seen.intact {
            Err(Doubt::Changed)
        } else if seen.trouble & !self.trouble != 0 {
            Err(Doubt::Fault)
        } else {
            Ok(())
        }
    }

    /// Attend de voir `address` balayée, puis `frames` rafraîchissements de
    /// plus, sans que l'adresse la quitte ni que le compteur s'arrête ou
    /// bondisse. À l'aller (`strict`), une faute de la carte suffit à douter.
    ///
    /// Avec zéro : au retour, la carte lit déjà `address`, et l'image d'avant
    /// est libre.
    pub fn confirm(
        &self,
        board: &mut (impl Registers + Clock),
        address: u32,
        strict: bool,
        frames: u32,
    ) -> Result<(), Doubt> {
        let counter = self.firmware.pipe.at(regs::PIPE_FRMCOUNT);
        let mut taken: Option<Beat> = None;
        let mut passed = 0;
        let mut watch = Watch::new(board, CONFIRM_NS);
        loop {
            let seen = look(board, &self.firmware);
            if strict || !seen.intact {
                self.trust(&seen)?;
            }
            if seen.armed != address {
                return Err(Doubt::NotTaken);
            }
            taken = match taken {
                // Relu : `seen.frame` date d'avant l'adresse, de plusieurs
                // rafraîchissements si l'on a été suspendu entre les deux.
                None => (seen.live == address).then(|| Beat::new(board.read(counter))),
                Some(_) if seen.live != address => return Err(Doubt::Changed),
                Some(mut beat) => {
                    if !beat.goes_on(seen.frame, passed, passed) {
                        return Err(Doubt::Scan);
                    }
                    Some(beat)
                }
            };
            if taken.as_ref().is_some_and(|beat| beat.count() >= frames) {
                return Ok(());
            }
            passed = watch.tick(board).ok_or(Doubt::NotTaken)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Beat, FASTEST_NS, SLOWEST_NS};

    /// Un balayage régulier l'est aussi longtemps qu'on le regarde ; arrêté,
    /// il ne l'est plus.
    #[test]
    fn seul_un_compteur_arrete_finit_par_douter() {
        let mut beat = Beat::new(u32::MAX);
        let mut look = |frame, ns| beat.goes_on(frame, ns, ns);
        assert!((0..100).all(|frame| look(frame, SLOWEST_NS)));
        assert!(look(99, SLOWEST_NS));
        assert!(look(99, SLOWEST_NS));
        assert!(!look(99, SLOWEST_NS));
    }

    /// Entre deux regards éloignés, le compteur avance d'autant, ni moins ni
    /// plus ; un pilote suspendu entre l'heure et le regard ne s'y trompe pas.
    #[test]
    fn des_regards_espaces_comptent_les_rafraichissements() {
        let mut beat = Beat::new(0);
        assert!(beat.goes_on(5, 10 * SLOWEST_NS, 10 * SLOWEST_NS));
        assert!(!beat.goes_on(9, 10 * SLOWEST_NS, 10 * SLOWEST_NS));
        assert!(beat.goes_on(39, FASTEST_NS, 30 * FASTEST_NS));
        assert!(!beat.goes_on(71, FASTEST_NS, 30 * FASTEST_NS));
    }
}
