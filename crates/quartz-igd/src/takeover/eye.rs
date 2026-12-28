//! Regarder la carte : des attentes finies, un balayage suivi, et ce qui
//! suffit pour croire une adresse montrée. Rien ici ne sait écrire. Le
//! gestionnaire et le pilote s'en servent, chacun pour ce qu'il a demandé.

use super::Doubt;
use crate::screen::{Seen, look};
use crate::survey::{FASTEST_NS, SLOWEST_NS};
use crate::{Clock, Firmware, Registers};

/// Entre deux regards à la carte.
const LOOK_NS: u64 = 1_000_000;
/// Temps laissé à la carte pour prendre une adresse : 250 ms. Un budget
/// d'attente, pas un plafond : il se juge entre deux regards, et une suspension
/// ou des lectures lentes s'y ajoutent. Un dernier regard, même tardif, compte.
pub const CONFIRM_NS: u64 = 250_000_000;
/// Pas du compteur à voir avant de croire une image montrée, comptés d'un
/// regard fait **après** celui qui a vu l'adresse prise : le premier finit un
/// balayage déjà commencé, les deux suivants en sont des entiers.
pub(super) const CONFIRM_FRAMES: u32 = 3;

/// Un compteur immobile plus longtemps est arrêté : 100 ms, de la **fin** du
/// dernier regard qui l'a vu changer au début du suivant. Le changement lui-même
/// est plus ancien, de la durée de ce regard, suspension comprise.
pub const STILL_NS: u64 = 2 * SLOWEST_NS;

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

    /// L'heure, qui ne recule pas ; celle d'avant si l'horloge se tait.
    fn time(&mut self, clock: &mut impl Clock) -> u64 {
        self.now = clock.now().map_or(self.now, |now| now.max(self.now));
        self.now
    }

    /// Attend un peu ; faux quand le temps est écoulé.
    fn tick(&mut self, clock: &mut impl Clock) -> bool {
        if self.now >= self.end {
            return false;
        }
        // Une heure manquée se retrouve à la question suivante (`hour.rs`).
        clock.pause(LOOK_NS);
        // Une horloge arrêtée n'allonge pas l'attente.
        self.now = self.now.saturating_add(LOOK_NS);
        self.time(clock);
        true
    }
}

/// Le balayage, suivi d'un regard à l'autre par le compteur de la carte :
/// pendant une attente, ou d'une demande du pilote à l'autre.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pulse {
    /// Le compteur au premier regard.
    since: u32,
    frame: u32,
    /// L'heure juste avant et juste après le dernier regard : on a pu être
    /// suspendu au milieu.
    at: (u64, u64),
    /// L'heure, au plus tard, du regard qui a vu le compteur changer.
    moved: u64,
}

impl Pulse {
    /// Un regard a vu le compteur à `frame`, entre les deux heures `at`. Faux :
    /// depuis celui d'avant, il a reculé, bondi, ou n'a pas assez avancé.
    pub fn follow(last: &mut Option<Self>, frame: u32, at: (u64, u64)) -> bool {
        let Some(pulse) = last else {
            *last = Some(Self {
                since: frame,
                frame,
                at,
                moved: at.1,
            });
            return true;
        };
        let most = at.1.saturating_sub(pulse.at.0);
        // Un recul fait ici un nombre immense.
        let step = u64::from(frame.wrapping_sub(pulse.frame));
        // Compté depuis ce regard-là, demandes et vérifications comprises : un
        // compteur arrêté se voit au premier regard au-delà de deux des plus
        // longs rafraîchissements, si pressé que soit qui demande.
        let still = at.0.saturating_sub(pulse.moved);
        let sound = still <= STILL_NS.saturating_mul(step.max(1))
            && step <= (most / FASTEST_NS).saturating_add(1);
        if step != 0 {
            pulse.frame = frame;
            pulse.moved = at.1;
        }
        pulse.at = at;
        sound
    }

    /// Rafraîchissements comptés depuis le premier regard.
    const fn count(&self) -> u32 {
        self.frame.wrapping_sub(self.since)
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

    /// Un regard : l'écran a ses réglages, sans faute nouvelle, et son compteur
    /// avance depuis le regard d'avant (`pulse`). Sans heure, rien de cela ne se
    /// juge.
    pub fn glance(
        &self,
        board: &mut (impl Registers + Clock),
        pulse: &mut Option<Pulse>,
    ) -> Result<Seen, Doubt> {
        let before = board.now();
        let seen = look(board, &self.firmware);
        let at = before.zip(board.now()).ok_or(Doubt::Clock)?;
        self.trust(&seen)?;
        Pulse::follow(pulse, seen.frame, at)
            .then_some(seen)
            .ok_or(Doubt::Scan)
    }

    /// Attend que la carte balaie `address`, et que son compteur ait dépassé celui
    /// du dernier regard (`pulse`). Après une adresse écrite, un rafraîchissement
    /// donne les deux : rien de plus à attendre.
    pub fn taken(
        &self,
        board: &mut (impl Registers + Clock),
        address: u32,
        pulse: &mut Option<Pulse>,
    ) -> Result<(), Doubt> {
        let start = pulse.map(|pulse| pulse.frame);
        let mut watch = Watch::new(board, CONFIRM_NS);
        loop {
            let seen = self.glance(board, pulse)?;
            if seen.armed != address {
                return Err(Doubt::NotTaken);
            }
            if seen.live == address && start.is_some_and(|start| start != seen.frame) {
                return Ok(());
            }
            if !watch.tick(board) {
                return Err(Doubt::NotTaken);
            }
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
        let mut taken = false;
        let mut pulse: Option<Pulse> = None;
        let mut watch = Watch::new(board, CONFIRM_NS);
        loop {
            let before = watch.time(board);
            let seen = look(board, &self.firmware);
            let at = (before, watch.time(board));
            if strict || !seen.intact {
                self.trust(&seen)?;
            }
            if seen.armed != address {
                return Err(Doubt::NotTaken);
            }
            if seen.live != address {
                if taken {
                    return Err(Doubt::Changed);
                }
            } else if !taken {
                // Le compteur de ce regard date d'avant l'adresse, de plusieurs
                // rafraîchissements si l'on a été suspendu entre les deux : lui
                // et son heure ne comptent pas.
                taken = true;
            } else if !Pulse::follow(&mut pulse, seen.frame, at) {
                return Err(Doubt::Scan);
            }
            if taken && pulse.map_or(0, |pulse| pulse.count()) >= frames {
                return Ok(());
            }
            if !watch.tick(board) {
                return Err(Doubt::NotTaken);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FASTEST_NS, Pulse, SLOWEST_NS, STILL_NS};

    /// Un balayage régulier l'est aussi longtemps qu'on le regarde ; arrêté,
    /// il ne l'est plus.
    #[test]
    fn seul_un_compteur_arrete_finit_par_douter() {
        let (mut pulse, mut now) = (None, 0);
        let mut look = |frame| {
            now += SLOWEST_NS;
            Pulse::follow(&mut pulse, frame, (now, now))
        };
        assert!(look(u32::MAX));
        assert!((0..100).all(&mut look));
        assert!(look(99));
        assert!(look(99));
        assert!(!look(99));
    }

    /// Des regards longs et serrés : le temps qu'ils prennent compte aussi.
    #[test]
    fn regarder_sans_cesse_ne_cache_pas_un_compteur_arrete() {
        let (mut pulse, mut now) = (None, 0);
        let mut look = || {
            let at = (now, now + 1_000);
            now = at.1;
            Pulse::follow(&mut pulse, 7, at)
        };
        let seen = (0..).take_while(|_| look()).count();
        assert_eq!(seen as u64, STILL_NS / 1_000 + 2);
    }

    /// Entre deux regards éloignés, le compteur avance d'autant, ni moins ni
    /// plus ; suspendu entre l'heure et le regard, on ne s'y trompe pas.
    #[test]
    fn des_regards_espaces_comptent_les_rafraichissements() {
        let from = |frame, now| {
            let mut pulse = None;
            assert!(Pulse::follow(&mut pulse, frame, (now, now)));
            pulse
        };
        let ten = 10 * SLOWEST_NS;
        assert!(Pulse::follow(&mut from(0, 0), 5, (ten, ten)));
        assert!(!Pulse::follow(&mut from(0, 0), 4, (ten, ten)));
        let late = (FASTEST_NS, 30 * FASTEST_NS);
        assert!(Pulse::follow(&mut from(9, 0), 40, late));
        assert!(!Pulse::follow(&mut from(9, 0), 41, late));
        // Suspendu après le regard : le compteur a le droit de n'avoir pas bougé.
        let after = (1, 5 * SLOWEST_NS);
        assert!(Pulse::follow(&mut from(9, 0), 9, after));
    }
}
