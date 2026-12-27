//! Reprendre l'écran le temps d'une image fixe, puis tout rendre.
//!
//! L'ordre est la sûreté. **Aller** : juger sans rien écrire ([`judge`]) ;
//! copier les entrées de table visées **dans la mémoire du pilote** ;
//! dessiner notre image dans de la mémoire volée loin de celle du
//! micrologiciel, et la relire ; poser nos entrées, chacune comparée à la
//! copie avant d'être écrite et relue avant la suivante ; montrer l'image,
//! et n'y croire que si la carte la balaie sans s'arrêter ni se plaindre.
//! **Retour** ([`Attempt::undo`]) : remontrer l'image du micrologiciel, la
//! voir balayée, et alors seulement remettre les entrées d'après la copie.
//!
//! **Une reprise par démarrage, et pas de restitution après une mort.** Rien
//! ne prouve à un pilote relancé que ce qu'il trouve vient de son
//! prédécesseur et non du démarrage d'avant : il n'écrit donc rien
//! ([`First`]). Si le pilote meurt image montrée, elle reste à l'écran,
//! entière, jusqu'au redémarrage de la machine.
//!
//! Un seul registre s'écrit, l'adresse du plan, et le trait qui l'écrit
//! ([`Surface`]) ne sait pas en nommer un autre.
//!
//! **Pas d'invalidation de la table.** Pour ces puces, i915
//! (`gen8_ggtt_invalidate`) n'écrit pas non plus `GFX_FLSH_CNTL` quand la
//! table est projetée sans cache, comme ici. Que la carte ne garde aucune
//! traduction ancienne de ces entrées n'est pas démontré : elles sont loin
//! de ce que l'affichage lit ([`crate::GUARD_PAGES`]), et une image fausse
//! se juge à l'œil, pas aux registres.

mod layout;

pub use layout::{Home, Layout, home};

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::screen::{Seen, look, observe};
use crate::survey::{FASTEST_NS, SLOWEST_NS};
use crate::{
    Abstain, Clock, Firmware, Outcome as Survey, PAGE, Pipe, Registers, SAVED_PAGES, examine,
};

/// Lire la table d'adresses.
pub trait Entries {
    /// L'entrée `index` de la table.
    fn entry(&mut self, index: u32) -> u64;
}

/// La table d'adresses et la mémoire volée, par mots de 64 bits.
pub trait Memory: Entries {
    /// Écrit l'entrée `index` de la table.
    fn set_entry(&mut self, index: u32, value: u64);
    /// Le mot à `offset` de la mémoire volée.
    fn load(&mut self, offset: u64) -> u64;
    /// Écrit le mot à `offset` de la mémoire volée.
    fn store(&mut self, offset: u64, value: u64);
    /// Ce qui est écrit avant est visible avant ce qui l'est après.
    fn settle(&mut self);
}

/// Écrire l'adresse du plan principal, et rien d'autre.
pub trait Surface {
    /// Demande l'image à l'adresse graphique `address` sur `pipe`. Faux : ce
    /// n'est pas confirmé, **la demande a pu passer quand même**.
    fn show(&mut self, pipe: Pipe, address: u32) -> bool;
}

/// Entre deux regards à la carte.
const LOOK_NS: u64 = 1_000_000;
/// Temps laissé à la carte pour prendre une adresse : 250 ms.
pub const CONFIRM_NS: u64 = 250_000_000;
/// Rafraîchissements entiers à regarder avant de croire une image montrée.
const CONFIRM_FRAMES: u32 = 2;

/// La table d'avant, dans la mémoire du pilote : personne d'autre ne peut la
/// changer. [`crate::Plan`] ne vise jamais plus d'entrées. Atomique pour
/// tenir dans une variable statique sans `unsafe` ; un seul fil y touche.
pub type Kept = [AtomicU64; 32_768];
const _: () = assert!(size_of::<Kept>() as u64 == SAVED_PAGES * PAGE);

/// Une attente. Le nombre de regards est borné aussi, même si l'horloge ne
/// répond pas, s'arrête ou rampe.
struct Watch {
    now: u64,
    end: u64,
}

impl Watch {
    fn new(clock: &mut impl Clock, ns: u64) -> Self {
        let now = clock.now().unwrap_or(0);
        Self {
            now,
            end: now.saturating_add(ns),
        }
    }

    /// Attend un peu, et rend la durée passée ; `None` quand le temps est
    /// écoulé.
    fn tick(&mut self, clock: &mut impl Clock) -> Option<u64> {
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
struct Beat {
    frame: u32,
    /// Temps passé depuis le dernier rafraîchissement compté.
    still: u64,
}

impl Beat {
    /// Le compteur vaut `frame`, `passed` nanosecondes après le regard
    /// d'avant. Faux : il a reculé, bondi, ou n'avance plus.
    fn goes_on(&mut self, frame: u32, passed: u64) -> bool {
        // Un recul fait ici un nombre immense.
        let step = u64::from(frame.wrapping_sub(self.frame));
        self.still = self.still.saturating_add(passed);
        let sound = self.still <= SLOWEST_NS.saturating_mul(2)
            && step <= (passed / FASTEST_NS).saturating_add(1);
        if step != 0 {
            self.frame = frame;
            self.still = 0;
        }
        sound
    }
}

/// La preuve que ce processus est le premier de ce démarrage. Un pilote
/// relancé n'en a pas : il ne peut ni reprendre l'écran, ni savoir ce qui
/// reste à rendre.
#[derive(Debug)]
pub struct First(());

impl First {
    /// `restarts` : les relances que dit le mot de départ d'`init`.
    #[must_use]
    pub const fn new(restarts: u64) -> Option<Self> {
        if restarts == 0 { Some(Self(())) } else { None }
    }
}

/// Le tuyau allumé, une bascule en cours admise.
///
/// # Errors
///
/// L'écran n'est pas dans un état que l'on comprend.
pub fn lit_pipe(board: &mut impl Registers) -> Result<Pipe, Abstain> {
    observe(board).map(|(firmware, _)| firmware.pipe)
}

/// L'écran compris et la place de tout, avant la première écriture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Judged {
    /// L'écran du micrologiciel.
    pub firmware: Firmware,
    /// La place de ce que l'on écrirait.
    pub layout: Layout,
    /// Fautes de lecture que la carte disait déjà avant nous.
    pub trouble: u64,
}

/// Lit et juge tout ce que [`Judged::show`] suppose. Rien n'est écrit :
/// `board` ne le permet pas. **Un verdict négatif du passage à blanc est le
/// verdict** : `survey` dit ce que la carte montrait, elle doit le montrer
/// encore.
///
/// # Errors
///
/// La première raison de laisser l'écran au micrologiciel.
pub fn judge(
    board: &mut (impl Registers + Entries),
    survey: &Survey,
    _: &First,
) -> Result<Judged, Abstain> {
    survey.verdict?;
    let stolen = survey.stolen?;
    let firmware = examine(board)?;
    if survey.firmware != Ok(firmware) {
        return Err(Abstain::Changed);
    }
    let found = home(&firmware, &stolen, |index| board.entry(index))?;
    let judged = Judged {
        firmware,
        layout: Layout::new(&firmware, &stolen, &found)?,
        trouble: look(board, &firmware).trouble,
    };
    judged
        .holds(board)
        .then_some(judged)
        .ok_or(Abstain::Changed)
}

/// Pourquoi l'image n'est pas, ou plus, montrée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doubt {
    /// L'écran n'est plus celui qui a été jugé.
    Changed,
    /// La mémoire volée ne garde pas ce qu'on y écrit.
    Memory,
    /// La table d'adresses ne garde pas ce qu'on y écrit.
    Table,
    /// La demande de l'image n'est pas confirmée.
    Refused,
    /// La carte n'a pas pris l'adresse demandée, ou ne l'a pas balayée.
    NotTaken,
    /// Le balayage s'arrête, recule ou bondit.
    Scan,
    /// La carte dit ne pas pouvoir lire l'image.
    Fault,
}

impl Doubt {
    /// La raison, pour le journal.
    #[must_use]
    pub const fn why(self) -> &'static [u8] {
        match self {
            Self::Changed => b"screen no longer as judged",
            Self::Memory => b"stolen memory does not hold what is written",
            Self::Table => b"address table does not hold what is written",
            Self::Refused => b"image request not confirmed by the device manager",
            Self::NotTaken => b"image address not taken",
            Self::Scan => b"refresh counter stopped or jumped",
            Self::Fault => b"card reports faults reading the image",
        }
    }
}

/// Ce qui a été rendu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undone {
    /// Rien n'avait été pris.
    Nothing,
    /// L'image du micrologiciel est à l'écran, la table est celle d'avant.
    Everything,
}

/// Pourquoi l'écran ou la table ne sont pas rendus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stuck {
    /// L'écran n'est pas dans un état que l'on comprend.
    Screen(Abstain),
    /// L'écran a d'autres réglages, ou un autre tuyau.
    Settings,
    /// L'image du micrologiciel n'est plus entière dans la table : la
    /// montrer donnerait un écran quelconque.
    Home,
    /// L'écran montre une adresse qui n'est ni la nôtre ni celle du
    /// micrologiciel.
    Foreign,
    /// L'image du micrologiciel est demandée, son balayage n'est pas
    /// confirmé. La table est laissée : la carte la lit peut-être encore.
    Unconfirmed,
    /// L'image du micrologiciel est à l'écran, la table n'est pas rendue.
    TableKept,
}

impl Stuck {
    /// La raison et l'état laissé, pour le journal.
    #[must_use]
    pub const fn why(self) -> &'static [u8] {
        match self {
            Self::Screen(why) => why.why(),
            Self::Settings => b"screen settings changed since the takeover, nothing written",
            Self::Home => b"firmware image no longer in the address table, nothing written",
            Self::Foreign => b"screen address changed by another, nothing written",
            Self::Unconfirmed => b"firmware image asked for, NOT confirmed",
            Self::TableKept => b"firmware image shown, address table NOT restored",
        }
    }
}

/// Comment l'essai s'est passé.
#[derive(Debug)]
pub struct Outcome<'k> {
    /// Rafraîchissements où l'adresse de l'image a été lue, sans faute dite
    /// par la carte.
    pub shown: Result<u32, Doubt>,
    /// Ce qui a été rendu.
    pub undone: Result<Undone, Stuck>,
    /// De quoi réessayer de rendre ([`Attempt::undo`]).
    pub attempt: Attempt<'k>,
}

/// Ce que ce processus a pris, et pas encore rendu.
#[derive(Debug)]
pub struct Attempt<'k> {
    judged: Judged,
    kept: &'k Kept,
    /// Entrées écrites, ou peut-être écrites, depuis la première.
    posed: u32,
    /// Notre image a été demandée, et le retour n'est pas confirmé.
    asked: bool,
}

impl Judged {
    /// L'écran et l'image du micrologiciel sont-ils encore ceux qui ont été
    /// jugés ?
    fn holds(&self, board: &mut (impl Registers + Entries)) -> bool {
        examine(board) == Ok(self.firmware)
            && home(&self.firmware, &self.layout.stolen(), |index| {
                board.entry(index)
            }) == Ok(self.layout.home)
    }

    /// Montre une image fixe pendant `hold_ns`, puis rend tout. `kept`
    /// reçoit la table d'avant.
    pub fn show<'k>(
        self,
        board: &mut (impl Registers + Surface + Memory + Clock),
        kept: &'k Kept,
        hold_ns: u64,
    ) -> Outcome<'k> {
        let ready = self.prepare(board, kept);
        let mut attempt = Attempt {
            judged: self,
            kept,
            posed: 0,
            asked: false,
        };
        let shown = ready
            .and_then(|()| attempt.pose(board))
            .and_then(|()| attempt.flip(board))
            .and_then(|start| self.hold(board, start, hold_ns));
        Outcome {
            shown,
            undone: attempt.undo(board),
            attempt,
        }
    }

    /// Garde la table, dessine notre image et la relit. Aucune entrée de
    /// table n'est encore touchée.
    fn prepare(&self, board: &mut (impl Registers + Memory), kept: &Kept) -> Result<(), Doubt> {
        let Self {
            firmware, layout, ..
        } = self;
        if !self.holds(board) {
            return Err(Doubt::Changed);
        }
        for (rank, kept) in (0..layout.plan.count).zip(kept) {
            kept.store(board.entry(layout.index(rank)), Relaxed);
        }
        let image = layout.image(0);
        let words = || (0..layout.bytes()).step_by(8);
        for at in words() {
            board.store(image.saturating_add(at), pattern(firmware, at));
        }
        board.settle();
        words()
            .all(|at| board.load(image.saturating_add(at)) == pattern(firmware, at))
            .then_some(())
            .ok_or(Doubt::Memory)
    }

    /// L'écran a-t-il ses réglages, sans faute de lecture nouvelle ?
    fn trust(&self, seen: &Seen) -> Result<(), Doubt> {
        if !seen.intact {
            Err(Doubt::Changed)
        } else if seen.trouble & !self.trouble != 0 {
            Err(Doubt::Fault)
        } else {
            Ok(())
        }
    }

    /// Attend de voir `address` balayée deux fois en entier, sans que
    /// l'adresse la quitte ni que le compteur s'arrête ou bondisse. Rend le
    /// compteur. À l'aller (`strict`), une faute de la carte suffit à douter.
    fn confirm(
        &self,
        board: &mut (impl Registers + Clock),
        address: u32,
        strict: bool,
    ) -> Result<u32, Doubt> {
        let mut taken: Option<(u32, Beat)> = None;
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
            match taken.as_mut() {
                None if seen.live == address => {
                    let beat = Beat {
                        frame: seen.frame,
                        still: 0,
                    };
                    taken = Some((seen.frame, beat));
                }
                None => {}
                Some(_) if seen.live != address => return Err(Doubt::Changed),
                Some((since, beat)) => {
                    if !beat.goes_on(seen.frame, passed) {
                        return Err(Doubt::Scan);
                    }
                    if seen.frame.wrapping_sub(*since) >= CONFIRM_FRAMES {
                        return Ok(*since);
                    }
                }
            }
            passed = watch.tick(board).ok_or(Doubt::NotTaken)?;
        }
    }

    /// Garde l'image pendant `ns`, sans cesser de regarder la carte.
    fn hold(
        &self,
        board: &mut (impl Registers + Clock),
        start: u32,
        ns: u64,
    ) -> Result<u32, Doubt> {
        let [image, _] = self.layout.plan.images;
        let mut beat = Beat {
            frame: look(board, &self.firmware).frame,
            still: 0,
        };
        let mut watch = Watch::new(board, ns);
        while let Some(passed) = watch.tick(board) {
            let seen = look(board, &self.firmware);
            self.trust(&seen)?;
            if (seen.armed, seen.live) != (image, image) {
                return Err(Doubt::Changed);
            }
            if !beat.goes_on(seen.frame, passed) {
                return Err(Doubt::Scan);
            }
        }
        Ok(beat.frame.wrapping_sub(start))
    }
}

impl<'k> Attempt<'k> {
    /// Les entrées écrites, de la dernière à la première : leur indice, la
    /// valeur d'avant et la nôtre.
    fn touched(&self) -> impl Iterator<Item = (u32, u64, Option<u64>)> + use<'k> {
        let (layout, kept) = (self.judged.layout, self.kept);
        (0..self.posed)
            .zip(kept)
            .rev()
            .map(move |(rank, kept)| (layout.index(rank), kept.load(Relaxed), layout.entry(rank)))
    }

    /// Pose nos entrées, chacune comparée à la copie, puis relue avant la
    /// suivante : au premier écart, plus rien n'est posé.
    fn pose(&mut self, board: &mut (impl Registers + Memory)) -> Result<(), Doubt> {
        let layout = self.judged.layout;
        if !self.judged.holds(board) {
            return Err(Doubt::Changed);
        }
        for (rank, kept) in (0..layout.plan.count).zip(self.kept) {
            let kept = kept.load(Relaxed);
            let index = layout.index(rank);
            let value = layout.entry(rank).ok_or(Doubt::Table)?;
            if board.entry(index) != kept {
                return Err(Doubt::Changed);
            }
            self.posed = rank.saturating_add(1);
            board.set_entry(index, value);
            if board.entry(index) != value {
                // Ce qui est là vient de nous : cette écriture seule l'a
                // changé.
                board.set_entry(index, kept);
                return Err(Doubt::Table);
            }
        }
        board.settle();
        // Une écriture n'en a pas dérangé une autre.
        if !self
            .touched()
            .all(|(index, _, ours)| Some(board.entry(index)) == ours)
        {
            return Err(Doubt::Table);
        }
        self.judged.holds(board).then_some(()).ok_or(Doubt::Changed)
    }

    /// Demande notre image et attend de la voir balayée.
    fn flip(&mut self, board: &mut (impl Registers + Surface + Clock)) -> Result<u32, Doubt> {
        let Firmware { pipe, surface, .. } = self.judged.firmware;
        let [image, _] = self.judged.layout.plan.images;
        let seen = look(board, &self.judged.firmware);
        self.judged.trust(&seen)?;
        if (seen.armed, seen.live) != (surface, surface) {
            return Err(Doubt::Changed);
        }
        // Avant la demande : même refusée, elle a pu passer.
        self.asked = true;
        if !board.show(pipe, image) {
            return Err(Doubt::Refused);
        }
        self.judged.confirm(board, image, true)
    }

    /// Rend l'écran, puis la table. Tant que l'image du micrologiciel n'a
    /// pas été **vue balayée**, à cet essai ou à un autre, la table reste.
    ///
    /// # Errors
    ///
    /// [`Stuck`] ; à réessayer ([`TRIES`]).
    pub fn undo(
        &mut self,
        board: &mut (impl Registers + Surface + Memory + Clock),
    ) -> Result<Undone, Stuck> {
        if self.posed == 0 {
            return Ok(Undone::Nothing);
        }
        let Judged {
            firmware, layout, ..
        } = self.judged;
        let (now, live) = observe(board).map_err(Stuck::Screen)?;
        if now.pipe != firmware.pipe || now.kept != firmware.kept {
            return Err(Stuck::Settings);
        }
        let [image, _] = layout.plan.images;
        let known = |address| address == firmware.surface || self.asked && address == image;
        if !known(now.surface) || !known(live) {
            return Err(Stuck::Foreign);
        }
        if home(&firmware, &layout.stolen(), |index| board.entry(index)) != Ok(layout.home) {
            return Err(Stuck::Home);
        }
        if self.asked {
            // Même si l'adresse est déjà la bonne : une demande restée en
            // chemin passe avant celle-ci, jamais après.
            if !board.show(firmware.pipe, firmware.surface)
                || self.judged.confirm(board, firmware.surface, false).is_err()
            {
                return Err(Stuck::Unconfirmed);
            }
        }
        for (index, kept, ours) in self.touched() {
            // Ce qui n'est pas de nous ne s'écrase pas.
            if Some(board.entry(index)) == ours {
                board.set_entry(index, kept);
            }
        }
        board.settle();
        if !self
            .touched()
            .all(|(index, kept, _)| board.entry(index) == kept)
        {
            return Err(Stuck::TableKept);
        }
        self.posed = 0;
        Ok(Undone::Everything)
    }
}

/// L'image fixe : huit bandes verticales, dans un cadre blanc de quatre
/// pixels. Rien n'y vient de l'écran d'avant : qui regarde sait que c'est
/// la nôtre, et une ligne décalée se voit.
#[must_use]
pub const fn pixel(firmware: &Firmware, x: u32, y: u32) -> u32 {
    const BARS: [u32; 8] = [
        0xFF_FFFF, 0xFF_FF00, 0x00_FFFF, 0x00_FF00, 0xFF_00FF, 0xFF_0000, 0x00_00FF, 0,
    ];
    let Firmware { width, height, .. } = *firmware;
    if x >= width || y >= height {
        return 0;
    }
    let edge = x < 4 || y < 4 || width.saturating_sub(x) <= 4 || height.saturating_sub(y) <= 4;
    let bar = match x.saturating_mul(8).checked_div(width) {
        Some(bar) => bar as usize,
        None => 0,
    };
    if edge || bar >= BARS.len() {
        0xFF_FFFF
    } else {
        #[allow(clippy::indexing_slicing)] // borné juste au-dessus
        BARS[bar]
    }
}

/// Les deux pixels à l'octet `at` de l'image.
fn pattern(firmware: &Firmware, at: u64) -> u64 {
    let stride = u64::from(firmware.stride).max(1);
    let (Ok(y), Ok(x)) = (
        u32::try_from(at.checked_div(stride).unwrap_or(0)),
        u32::try_from(at.checked_rem(stride).unwrap_or(0) / 4),
    ) else {
        return 0;
    };
    let [one, two] = [x, x.saturating_add(1)].map(|x| u64::from(pixel(firmware, x, y)));
    two << 32 | one
}

/// Essais de rendre l'écran et la table, au plus ; après quoi l'état laissé
/// se dit, et plus rien ne s'écrit.
pub const TRIES: u32 = 10;
/// Entre deux essais : 200 ms.
pub const RETRY_NS: u64 = 200_000_000;
