//! L'enchaînement entier : juger, poser, montrer, rendre, et défaire ce
//! qu'un pilote mort a laissé. Le service n'y ajoute que les appels au
//! noyau ; tout le reste se joue sur une carte simulée.
//!
//! Juger ne peut rien écrire : [`judge`] ne reçoit que de quoi lire. Rien
//! n'est donc changé dans la carte tant qu'elle n'est pas comprise.

use quartz_fb::{Damage, Geometry, RawFormat, RawMode, RawRect};

use crate::screen::lit;
use crate::{
    Abstain, CONFIRM_NS, Entries, Firmware, Flip, Home, Memory, PAGE, Pair, Plan, Recovery,
    Registers, Step, Stolen, Surface, examine, give_back, home, install, left, look, regs,
};

/// Entre deux regards à la carte.
pub const LOOK_NS: u64 = 1_000_000;
/// Un écran allumé rafraîchit au moins une fois dans ce temps.
pub const ALIVE_NS: u64 = 100_000_000;

/// Le temps.
pub trait Clock {
    /// L'heure, en nanosecondes ; `None` : l'horloge ne répond pas.
    fn now(&mut self) -> Option<u64>;
    /// Attend à peu près `ns`.
    fn pause(&mut self, ns: u64);
}

/// La mémoire où le compositeur compose, à lignes serrées.
pub trait Canvas {
    /// Copie `bytes` octets, de `from` dans cette mémoire à `to` dans la
    /// mémoire volée. Faux : une plage sort de sa mémoire.
    fn copy(&mut self, to: u64, from: u64, bytes: usize) -> bool;
}

/// Une attente. Chaque regard la fait avancer, même si l'horloge ne répond
/// pas ou n'avance plus : aucune boucle ne peut durer sans fin.
struct Watch(u64);

impl Watch {
    fn start(clock: &mut impl Clock) -> Self {
        Self(clock.now().unwrap_or(0))
    }

    /// Attend un peu, puis rend l'heure.
    fn tick(&mut self, clock: &mut impl Clock) -> u64 {
        clock.pause(LOOK_NS);
        self.0 = clock
            .now()
            .filter(|&now| now > self.0)
            .unwrap_or_else(|| self.0.saturating_add(LOOK_NS));
        self.0
    }
}

/// L'écran compris et la place de tout, avant la première écriture.
#[derive(Debug, Clone, Copy)]
pub struct Judged {
    firmware: Firmware,
    stolen: Stolen,
    found: Home,
    plan: Plan,
    flip: Flip,
    geometry: Geometry,
    bytes: u64,
}

/// Lit et juge tout ce que [`Judged::take`] suppose. Rien n'est écrit :
/// `board` ne le permet pas.
///
/// # Errors
///
/// La première raison de laisser l'écran au micrologiciel.
pub fn judge(
    board: &mut (impl Registers + Entries + Clock),
    stolen: &Stolen,
) -> Result<Judged, Abstain> {
    let firmware = examine(board)?;
    let found = home(&firmware, stolen, |index| board.entry(index))?;
    let plan = Plan::new(&firmware, stolen, &found)?;
    let [one, two] = plan.images;
    let flip = Flip::new(firmware.surface, [one.surface, two.surface]).ok_or(Abstain::Room)?;
    let first = look(board, &firmware).frame;
    let mut watch = Watch::start(board);
    let end = watch.0.saturating_add(ALIVE_NS);
    while look(board, &firmware).frame == first {
        if watch.tick(board) >= end {
            return Err(Abstain::Still);
        }
    }
    let stride = firmware.width.saturating_mul(4);
    let bytes = u64::from(stride)
        .saturating_mul(u64::from(firmware.height))
        .next_multiple_of(PAGE);
    let geometry = Geometry::new(&RawMode {
        width: firmware.width,
        height: firmware.height,
        stride,
        bytes,
        format: RawFormat::Bgrx,
    })
    .map_err(|_| Abstain::Place)?;
    Ok(Judged {
        firmware,
        stolen: *stolen,
        found,
        plan,
        flip,
        geometry,
        bytes,
    })
}

/// La table d'adresses n'a pas pris nos entrées ; rien n'a été montré.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unposed {
    /// Elle est de nouveau telle que le micrologiciel l'avait laissée.
    pub restored: bool,
}

impl Judged {
    /// Octets de la mémoire où le compositeur compose.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Pose nos entrées de table : la première écriture. Rien n'est encore
    /// montré au retour.
    ///
    /// # Errors
    ///
    /// [`Unposed`] : la table ne garde pas ce qu'on y écrit, ou l'image du
    /// micrologiciel a bougé.
    pub fn take(self, board: &mut impl Memory) -> Result<Screen, Unposed> {
        let Self {
            firmware,
            stolen,
            found,
            plan,
            ..
        } = self;
        let posed = install(board, &stolen, &plan, firmware.surface);
        let kept = home(&firmware, &stolen, |index| board.entry(index));
        if !posed || kept != Ok(found) {
            return Err(Unposed {
                restored: restore(board, &stolen),
            });
        }
        Ok(Screen {
            pair: Pair::new(&self.geometry),
            judged: self,
        })
    }
}

/// Rend la table d'adresses comme la fiche le dit. Faux : elle n'est pas
/// rendue, ou il n'y a pas de fiche.
fn restore(board: &mut impl Memory, stolen: &Stolen) -> bool {
    left(board, stolen).is_some_and(|record| give_back(board, stolen, &record))
}

/// Comment l'écran a été quitté, pour de bon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retired {
    /// L'image du micrologiciel est à l'écran, la table est rendue.
    Restored,
    /// L'image du micrologiciel est à l'écran, la table n'est pas rendue.
    TableKept,
    /// L'image du micrologiciel est demandée, rien ne dit qu'elle est
    /// montrée. La table est laissée : la carte la lit peut-être encore.
    Lost,
}

/// L'écran repris.
#[derive(Debug, Clone, Copy)]
pub struct Screen {
    judged: Judged,
    pair: Pair,
}

impl Screen {
    /// L'écran tel que le micrologiciel l'a laissé.
    #[must_use]
    pub const fn firmware(&self) -> &Firmware {
        &self.judged.firmware
    }

    /// Le compositeur a changé cette zone.
    pub fn add(&mut self, rect: RawRect) {
        self.pair.add(rect);
    }

    /// Le compositeur a pu tout changer.
    pub fn add_all(&mut self) {
        self.pair.add_all();
    }

    /// Copie `damage` dans l'image de rang `rank`, que l'écran ne lit pas.
    fn draw(&self, board: &mut impl Canvas, rank: usize, damage: &Damage) -> bool {
        let Judged { firmware, plan, .. } = &self.judged;
        let Some(image) = plan.images.get(rank) else {
            return false;
        };
        let (from, to) = (
            u64::from(firmware.width).saturating_mul(4),
            u64::from(firmware.stride),
        );
        damage.rects().iter().all(|rect| {
            let left = u64::from(rect.x0()).saturating_mul(4);
            let bytes = rect.x1().saturating_sub(rect.x0()).saturating_mul(4) as usize;
            (rect.y0()..rect.y1()).all(|line| {
                let at = |pitch: u64| u64::from(line).saturating_mul(pitch).saturating_add(left);
                board.copy(image.offset.saturating_add(at(to)), at(from), bytes)
            })
        })
    }

    /// Montre ce que le compositeur a composé ; rend les rectangles et les
    /// pixels copiés une fois l'image à l'écran.
    ///
    /// # Errors
    ///
    /// [`Retired`] : l'écran est quitté, il n'y a plus rien à montrer.
    pub fn present(
        &mut self,
        board: &mut (impl Registers + Surface + Memory + Canvas + Clock),
    ) -> Result<(u64, u64), Retired> {
        let firmware = self.judged.firmware;
        let surface = firmware.pipe.at(regs::PLANE_SURF);
        let mut watch = Watch::start(board);
        // Aucune image libre : l'écran a déjà été quitté.
        let rank = self.judged.flip.hidden().ok_or(Retired::Lost)?;
        let damage = self.pair.missing(rank);
        let mut step = if self.draw(board, rank, &damage) {
            let seen = look(board, &firmware);
            self.judged.flip.arm(&seen, watch.0)
        } else {
            self.judged.flip.leave(watch.0)
        };
        loop {
            match step {
                Step::Shown => {
                    self.pair.shown(rank);
                    return Ok((damage.rects().len() as u64, damage.pixels()));
                }
                Step::Show(address) => board.show(surface, address),
                Step::Home if restore(board, &self.judged.stolen) => {
                    return Err(Retired::Restored);
                }
                Step::Home => return Err(Retired::TableKept),
                Step::Lost => return Err(Retired::Lost),
                Step::Wait => {}
            }
            let now = watch.tick(board);
            let seen = look(board, &firmware);
            step = self.judged.flip.watch(&seen, now);
        }
    }
}

/// Pourquoi ce qu'un pilote mort a laissé n'est pas défait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stuck {
    /// Aucun tuyau où remontrer l'image du micrologiciel.
    NoScreen(Abstain),
    /// L'image du micrologiciel n'est plus dans la table d'adresses : la
    /// montrer donnerait un écran quelconque. Rien n'est écrit.
    NoHome,
    /// L'image du micrologiciel est demandée, la carte ne confirme pas. La
    /// table est laissée : la carte la lit peut-être encore.
    Unconfirmed,
    /// L'image du micrologiciel est à l'écran, la table n'est pas rendue.
    TableKept,
}

impl Stuck {
    /// La raison, pour le journal.
    #[must_use]
    pub const fn why(self) -> &'static [u8] {
        match self {
            Self::NoScreen(why) => why.why(),
            Self::NoHome => b"firmware image no longer in the address table",
            Self::Unconfirmed => b"firmware image asked for, NOT confirmed",
            Self::TableKept => b"firmware image shown, address table NOT restored",
        }
    }
}

/// Défait ce qu'un pilote mort a laissé : rend l'écran au micrologiciel,
/// puis la table d'adresses. Vrai s'il y avait quelque chose à défaire.
///
/// Il ne demande à la carte que ce qu'il faut pour cela, un tuyau allumé :
/// un réglage changé depuis fait s'abstenir de reprendre l'écran, pas de le
/// rendre.
///
/// # Errors
///
/// [`Stuck`] ; l'appelant peut réessayer.
pub fn recover(
    board: &mut (impl Registers + Surface + Memory + Clock),
    stolen: &Stolen,
) -> Result<bool, Stuck> {
    let Some(record) = left(board, stolen) else {
        return Ok(false);
    };
    let first = board.entry(record.first);
    if first != record.entry {
        // Une fiche d'un autre démarrage.
        return Ok(false);
    }
    let surface = lit(board).map_err(Stuck::NoScreen)?.at(regs::PLANE_SURF);
    let live = surface.wrapping_add(regs::PLANE_SURFLIVE.wrapping_sub(regs::PLANE_SURF));
    let seen = (board.read(surface), board.read(live));
    match record.recovery(seen, first) {
        Recovery::Nothing => return Ok(false),
        Recovery::Table => {}
        Recovery::Surface => {
            let there = board.entry(record.home >> 12);
            if stolen.locate(there).is_none() {
                return Err(Stuck::NoHome);
            }
            board.show(surface, record.home);
            let mut watch = Watch::start(board);
            let end = watch.0.saturating_add(CONFIRM_NS);
            while (board.read(surface), board.read(live)) != (record.home, record.home) {
                if watch.tick(board) >= end {
                    return Err(Stuck::Unconfirmed);
                }
            }
        }
    }
    if give_back(board, stolen, &record) {
        Ok(true)
    } else {
        Err(Stuck::TableKept)
    }
}

/// Essais d'un pilote relancé avant de s'avouer battu.
pub const TRIES: u32 = 10;
/// Entre deux de ces essais.
pub const RETRY_NS: u64 = 200_000_000;

/// Que faire quand la carte n'a pas pu être prise en main, ou l'écran
/// rendu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// S'abstenir et rester : rien n'a été écrit, l'écran est au
    /// micrologiciel.
    Abstain,
    /// Recommencer dans [`RETRY_NS`].
    Retry,
    /// Dire que l'écran n'est pas rendu, et sortir : `init` relance.
    Exit,
}

/// La suite du `tries`-ième essai manqué. Un pilote relancé ne peut pas
/// s'abstenir en silence : l'image de son prédécesseur est peut-être encore
/// à l'écran, et lui seul sait la retirer.
#[must_use]
pub const fn after_failure(restarted: bool, tries: u32) -> Next {
    if !restarted {
        Next::Abstain
    } else if tries < TRIES {
        Next::Retry
    } else {
        Next::Exit
    }
}
