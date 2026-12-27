//! L'examen entier : ce que la carte dit, et ce qu'une reprise en ferait.

use crate::{Abstain, Firmware, Pipe, Plan, Registers, Stolen, examine, look, regs, stolen};

/// Combien de temps le balayage est regardé : une demi-seconde, comme le
/// relevé fait sous Linux.
pub const WATCH_NS: u64 = 500_000_000;

/// L'horloge.
pub trait Clock {
    /// Nanosecondes ; `None` si elle ne répond pas.
    fn now(&mut self) -> Option<u64>;
    /// Attend `ns` nanosecondes, ou rend la main plus tôt.
    fn pause(&mut self, ns: u64);
}

/// Ce que le balayage a avancé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refreshed {
    /// Rafraîchissements comptés par la carte.
    pub frames: u32,
    /// Durée du comptage, en nanosecondes.
    pub ns: u64,
}

/// Le résultat de l'examen. Chaque part est dite, même si une autre suffit
/// à s'abstenir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    /// L'écran du micrologiciel.
    pub firmware: Result<Firmware, Abstain>,
    /// La mémoire volée.
    pub stolen: Result<Stolen, Abstain>,
    /// L'avancée du balayage ; `None` : pas d'écran compris, ou pas
    /// d'horloge.
    pub refreshed: Option<Refreshed>,
    /// Ce qu'une reprise viserait ; ou la première raison de s'abstenir.
    pub verdict: Result<Plan, Abstain>,
}

/// Examine la carte. Rien n'est écrit : `card` ne sait que lire.
pub fn survey(card: &mut (impl Registers + Clock)) -> Outcome {
    let firmware = examine(card);
    // Une carte d'une autre version range autre chose à ces adresses.
    let stolen = match firmware {
        Err(why @ (Abstain::Unreachable | Abstain::Version)) => Err(why),
        _ => stolen(card),
    };
    let watched = firmware.map(|firmware| watch(card, &firmware));
    let verdict = match (firmware, watched, stolen) {
        (Err(why), ..) | (_, Err(why) | Ok((_, Err(why))), _) | (.., Err(why)) => Err(why),
        (Ok(firmware), Ok((_, Ok(()))), Ok(stolen)) => Plan::new(&firmware, &stolen),
    };
    Outcome {
        firmware,
        stolen,
        refreshed: watched.ok().and_then(|(refreshed, _)| refreshed),
        verdict,
    }
}

/// Regarde l'écran [`WATCH_NS`] : il doit avancer, et rester ce qu'il est.
fn watch(
    card: &mut (impl Registers + Clock),
    firmware: &Firmware,
) -> (Option<Refreshed>, Result<(), Abstain>) {
    let (first, started) = (look(card, firmware), card.now());
    card.pause(WATCH_NS);
    let (last, ended) = (look(card, firmware), card.now());
    let refreshed = started
        .zip(ended)
        .and_then(|(started, ended)| ended.checked_sub(started))
        .map(|ns| Refreshed {
            frames: last.frame.wrapping_sub(first.frame),
            ns,
        });
    let settled = [first, last]
        .iter()
        .all(|seen| seen.intact && seen.armed == firmware.surface && seen.live == firmware.surface);
    let state = match refreshed {
        _ if !settled => Err(Abstain::Changed),
        Some(Refreshed { frames, ns }) if frames != 0 && ns != 0 => Ok(()),
        _ => Err(Abstain::Still),
    };
    (refreshed, state)
}

/// Un registre lu, pour le journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    /// Son tuyau ; `None` : commun.
    pub pipe: Option<Pipe>,
    /// Son plan, depuis 1 ; 0 : le tuyau lui-même.
    pub plane: u32,
    /// Son nom, celui du relevé fait sous Linux.
    pub name: &'static [u8],
    /// Sa valeur.
    pub value: u32,
}

/// Énumère l'état brut à `out`, dans l'ordre du relevé fait sous Linux :
/// les registres communs, puis chaque tuyau alimenté, puis son plan 1 et
/// ses autres plans allumés. D'une carte muette ou d'une autre version,
/// seule la version est lue ; un tuyau sans courant ne l'est pas.
pub fn dump(card: &mut impl Registers, out: &mut impl FnMut(Reading)) {
    let version = card.read(regs::GMD_ID_DISPLAY);
    let known = crate::screen::is_known(version);
    let common = if known { regs::COMMON.len() } else { 1 };
    for (name, offset) in regs::COMMON.into_iter().take(common) {
        out(Reading {
            pipe: None,
            plane: 0,
            name,
            value: card.read(offset),
        });
    }
    if !known {
        return;
    }
    let wells = card.read(regs::PWR_WELL_CTL1);
    for pipe in Pipe::ALL {
        if wells & regs::PWR_WELL_COMMON == 0 || wells & pipe.well() == 0 {
            continue;
        }
        let mut say = |plane, name, value| {
            out(Reading {
                pipe: Some(pipe),
                plane,
                name,
                value,
            });
        };
        for (name, offset) in regs::PIPE {
            say(0, name, card.read(pipe.at(offset)));
        }
        say(0, b"DSS_CTL1", card.read(pipe.joined()));
        if card.read(pipe.at(regs::TRANSCONF)) & regs::ENABLE == 0 {
            continue;
        }
        for rank in 0..regs::PLANES {
            let at =
                |offset: u32| pipe.at(offset.wrapping_add(rank.wrapping_mul(regs::PLANE_STEP)));
            if rank != 0 && card.read(at(regs::PLANE_CTL)) & regs::ENABLE == 0 {
                continue;
            }
            for (name, offset) in regs::PLANE {
                say(rank.wrapping_add(1), name, card.read(at(offset)));
            }
        }
    }
}
