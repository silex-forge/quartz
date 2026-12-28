//! L'examen entier : ce que la carte dit, et ce qu'une reprise en ferait.

use crate::{Abstain, Firmware, Pipe, Plan, Registers, Stolen, examine, regs, screen, stolen};

/// Combien de temps le balayage est regardé : une demi-seconde, comme le
/// relevé fait sous Linux.
pub const WATCH_NS: u64 = 500_000_000;
/// Au plus un rafraîchissement par milliseconde.
pub(crate) const FASTEST_NS: u64 = 1_000_000;
/// Au moins un toutes les 50 ms, **établi** par le comptage, à un
/// rafraîchissement près : plus lent, ou peut-être plus lent, l'écran n'est pas
/// repris. Une adresse et trois rafraîchissements de plus tiennent alors dans
/// [`crate::takeover::CONFIRM_NS`].
pub(crate) const SLOWEST_NS: u64 = 50_000_000;

/// L'horloge.
pub trait Clock {
    /// Nanosecondes ; `None` si elle ne répond pas.
    fn now(&mut self) -> Option<u64>;
    /// Attend `ns` nanosecondes. Faux : une heure a manqué à l'attente, qui a pu
    /// rendre la main plus tôt.
    fn pause(&mut self, ns: u64) -> bool;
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
    /// Les registres, lus d'un trait au début ([`dump`]).
    pub tape: Tape,
    /// Vrai si le relevé, repris à la fin, est le même, états volatils
    /// exceptés ([`regs::is_volatile`]). Sinon, il ne vaut rien.
    pub steady: bool,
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

/// Examine la carte. Rien n'y est écrit : `card` ne sait que lire. Les
/// registres sont lus d'un trait, et c'est **ce relevé** qui est jugé, celui
/// que le journal montre ; relu à la fin, il doit être le même, sinon c'est
/// une abstention.
pub fn survey(card: &mut (impl Registers + Clock)) -> Outcome {
    let tape = Tape::record(card);
    let mut told = Through(|offset| tape.value(offset));
    let firmware = examine(&mut told);
    // Une carte d'une autre version range autre chose à ces adresses.
    let stolen = match firmware {
        Err(why @ (Abstain::Unreachable | Abstain::Version)) => Err(why),
        _ => stolen(&mut told),
    };
    let watched = firmware
        .and_then(|firmware| watch(card, &firmware).map_or_else(|| Err(Abstain::Clock), Ok));
    let steady = tape.is_coherent() && tape.agrees(&Tape::record(card));
    let verdict = match (firmware, watched, stolen) {
        _ if !steady => Err(Abstain::Changed),
        (Err(why), ..) | (_, Err(why) | Ok((_, Err(why))), _) | (.., Err(why)) => Err(why),
        (Ok(firmware), Ok((_, Ok(()))), Ok(stolen)) => Plan::new(&firmware, &stolen),
    };
    Outcome {
        tape,
        steady,
        firmware,
        stolen,
        refreshed: watched.ok().map(|(refreshed, _)| refreshed),
        verdict,
    }
}

/// Regarde l'écran [`WATCH_NS`] : il doit avancer, à un rythme d'écran.
/// `None` sans horloge. Qu'il reste ce qu'il est, l'appelant le voit. Le
/// passage à blanc et le gestionnaire en jugent de la même façon.
pub(crate) fn watch(
    card: &mut (impl Registers + Clock),
    firmware: &Firmware,
) -> Option<(Refreshed, Result<(), Abstain>)> {
    let counter = firmware.pipe.at(regs::PIPE_FRMCOUNT);
    // L'heure de part et d'autre de chaque lecture : suspendu entre les deux,
    // on ne compte pas des rafraîchissements d'un autre temps.
    let (before, first, started) = (card.now()?, card.read(counter), card.now()?);
    if !card.pause(WATCH_NS) {
        return None;
    }
    let (ended, last, after) = (card.now()?, card.read(counter), card.now()?);
    let (least, ns) = (ended.checked_sub(started)?, after.checked_sub(before)?);
    // Un compteur qui recule fait ici un nombre immense, refusé plus bas ;
    // un saut qui tombe dans les bornes ne se distingue pas d'un balayage.
    let frames = last.wrapping_sub(first);
    let told = u64::from(frames);
    // `frames` limites vues : la durée entre les deux lectures vaut entre
    // `frames - 1` et `frames + 1` périodes.
    let state = if least < WATCH_NS {
        Err(Abstain::Clock)
    } else if frames == 0 {
        Err(Abstain::Still)
    } else if told.saturating_add(1).saturating_mul(FASTEST_NS) > least
        || told.saturating_sub(1).saturating_mul(SLOWEST_NS) < ns
    {
        Err(Abstain::Rate)
    } else {
        Ok(())
    };
    Some((Refreshed { frames, ns }, state))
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
    /// Les bits de sa valeur qui disent une adresse physique.
    pub hidden: u32,
}

impl Reading {
    /// Les huit chiffres hexadécimaux de sa valeur ; ceux d'une adresse
    /// physique (`hidden`) sont des étoiles, sauf si `bases`.
    #[must_use]
    pub fn digits(&self, bases: bool) -> [&'static [u8]; 8] {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        [28_u32, 24, 20, 16, 12, 8, 4, 0].map(|shift| {
            if !bases && self.hidden >> shift & 0xF != 0 {
                return &b"*"[..];
            }
            usize::try_from(self.value >> shift & 0xF)
                .ok()
                .and_then(|digit| DIGITS.get(digit..=digit))
                .unwrap_or(b"?")
        })
    }
}

/// Lectures d'un relevé, au plus : 13 registres communs et leurs trois
/// contrôles, puis par tuyau 16 registres, son transcodeur, 5 plans de 7
/// registres et le contrôle de 4 d'entre eux.
const TAPE: usize = 16 + 4 * (16 + 1 + 5 * 7 + 4);

/// Les lectures d'un relevé, dans l'ordre où [`dump`] les fait : de quoi le
/// redire sans relire la carte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tape {
    /// Chaque lecture : le registre, sa valeur.
    reads: [Option<(u32, u32)>; TAPE],
}

impl Tape {
    fn record(card: &mut impl Registers) -> Self {
        let mut tape = Self {
            reads: [None; TAPE],
        };
        let mut slots = tape.reads.iter_mut();
        dump(
            &mut Through(|offset| {
                let value = card.read(offset);
                if let Some(slot) = slots.next() {
                    *slot = Some((offset, value));
                }
                value
            }),
            &mut |_| {},
        );
        tape
    }

    /// Redit le relevé à `out`, comme [`dump`].
    pub fn tell(&self, out: &mut impl FnMut(Reading)) {
        let mut reads = self.reads.iter().flatten();
        dump(
            &mut Through(|_| reads.next().map_or(u32::MAX, |&(_, value)| value)),
            out,
        );
    }

    /// Ce que le relevé dit du registre `offset` ; tout à un s'il n'a pas été
    /// lu.
    fn value(&self, offset: u32) -> u32 {
        let mut reads = self.reads.iter().flatten();
        reads
            .find(|&&(at, _)| at == offset)
            .map_or(u32::MAX, |&(_, value)| value)
    }

    /// Un registre lu deux fois l'a-t-il été pareil ?
    fn is_coherent(&self) -> bool {
        let mut reads = self.reads.iter().flatten();
        reads.all(|&(offset, value)| self.value(offset) == value)
    }

    /// Les deux relevés sont-ils les mêmes, états volatils exceptés ?
    fn agrees(&self, other: &Self) -> bool {
        let mut pairs = self.reads.iter().zip(&other.reads);
        pairs.all(|(one, two)| match (one, two) {
            (Some((one, _)), Some((two, _))) if one == two && regs::is_volatile(*one) => true,
            _ => one == two,
        })
    }
}

/// Des registres lus par une fonction.
struct Through<F>(F);

impl<F: FnMut(u32) -> u32> Registers for Through<F> {
    fn read(&mut self, offset: u32) -> u32 {
        (self.0)(offset)
    }
}

/// Énumère l'état brut à `out`, dans l'ordre du relevé fait sous Linux :
/// les registres communs, puis chaque tuyau alimenté, puis son plan 1 et
/// ses autres plans allumés. D'une carte muette ou d'une autre version,
/// seule la version est lue ; un tuyau sans courant ne l'est pas, ni aucun
/// si la carte peut s'endormir ou si ses puits d'alimentation sont muets.
pub fn dump(card: &mut impl Registers, out: &mut impl FnMut(Reading)) {
    let version = card.read(regs::GMD_ID_DISPLAY);
    let known = screen::is_known(version);
    let common = if known { regs::COMMON.len() } else { 1 };
    for (name, offset) in regs::COMMON.into_iter().take(common) {
        out(Reading {
            pipe: None,
            plane: 0,
            name,
            value: card.read(offset),
            hidden: regs::physical_bits(offset),
        });
    }
    if !known {
        return;
    }
    let Ok(wells) = screen::wells(card) else {
        return;
    };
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
                hidden: 0,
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
