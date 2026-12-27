//! Reprendre l'écran le temps d'une image fixe, puis tout rendre.
//!
//! L'ordre est la sûreté. **Aller** : juger sans rien écrire ([`judge`]) ;
//! dessiner notre image dans de la mémoire volée que personne ne lit, et la
//! relire ; garder la table d'avant, écrire la fiche, **relire les deux** ;
//! poser nos entrées de la première à la dernière, chacune relue avant la
//! suivante ; montrer l'image, et n'y croire que si la carte la lit sans
//! faute. **Retour** ([`recover`] fait le même) : tout vérifier, remontrer
//! l'image du micrologiciel, rendre les entrées de la dernière à la
//! première, effacer la fiche.
//!
//! Nos entrées forment donc toujours un préfixe de la plage, le reste étant
//! la table d'avant : toute autre forme n'est pas de nous, et rien n'y est
//! écrit d'après une fiche relue.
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
mod record;

pub use layout::{Home, Layout, home};
pub use record::{Record, table_sum};

use crate::screen::{Seen, look, observe};
use crate::{Abstain, Clock, Firmware, Pipe, Registers, Stolen, examine};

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
    /// Demande l'image à l'adresse graphique `address` sur `pipe`. Faux,
    /// rien n'est écrit : ce tuyau n'est pas celui qui a été confié.
    fn show(&mut self, pipe: Pipe, address: u32) -> bool;
}

/// Entre deux regards à la carte.
const LOOK_NS: u64 = 1_000_000;
/// Un écran allumé rafraîchit au moins une fois dans ce temps.
const ALIVE_NS: u64 = 100_000_000;
/// Temps laissé à la carte pour prendre une adresse : 250 ms.
pub const CONFIRM_NS: u64 = 250_000_000;
/// Rafraîchissements entiers à regarder avant de croire une image montrée.
const CONFIRM_FRAMES: u32 = 2;

/// Une attente. Chaque regard la fait avancer, même si l'horloge ne répond
/// pas ou n'avance plus : aucune boucle ne dure sans fin.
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

    /// Attend un peu ; faux quand le temps est écoulé.
    fn tick(&mut self, clock: &mut impl Clock) -> bool {
        if self.now >= self.end {
            return false;
        }
        clock.pause(LOOK_NS);
        self.now = clock
            .now()
            .filter(|&now| now > self.now)
            .unwrap_or_else(|| self.now.saturating_add(LOOK_NS));
        true
    }
}

/// Le tuyau allumé, une bascule en cours admise : celui dont il faut
/// demander la page avant de reprendre ou de rendre l'écran.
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
    let layout = Layout::new(&firmware, stolen, &found)?;
    let first = look(board, &firmware);
    let mut watch = Watch::new(board, ALIVE_NS);
    let last = loop {
        let seen = look(board, &firmware);
        if seen.frame != first.frame {
            break seen;
        }
        if !watch.tick(board) {
            return Err(Abstain::Still);
        }
    };
    let judged = Judged {
        firmware,
        layout,
        trouble: first.trouble | last.trouble,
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
    /// La mémoire volée ne garde pas ce qu'on y écrit : image, table gardée
    /// ou fiche.
    Memory,
    /// La table d'adresses ne garde pas ce qu'on y écrit.
    Table,
    /// La page de l'adresse du plan n'est pas celle du tuyau.
    Page,
    /// La carte n'a pas pris l'adresse demandée.
    NotTaken,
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
            Self::Page => b"plane address page not lent for this pipe",
            Self::NotTaken => b"image address not taken",
            Self::Fault => b"card reports faults reading the image",
        }
    }
}

/// Ce qui a été rendu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undone {
    /// L'écran et la table étaient déjà ceux du micrologiciel.
    Nothing,
    /// L'image du micrologiciel est à l'écran, la table est celle d'avant.
    Everything,
}

/// Pourquoi l'écran ou la table ne sont pas rendus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stuck {
    /// Pas de fiche lisible. **Ce n'est pas « rien à rendre »** : elle a pu
    /// se perdre.
    NoRecord,
    /// La fiche est datée d'après maintenant : d'un autre démarrage.
    Stale,
    /// L'écran n'est pas dans un état que l'on comprend.
    Screen(Abstain),
    /// L'écran a d'autres réglages, ou un autre tuyau, que ceux de la fiche.
    Settings,
    /// L'image du micrologiciel n'est plus entière dans la table : la
    /// montrer donnerait un écran quelconque.
    Home,
    /// L'écran montre une adresse qui n'est ni la nôtre ni celle du
    /// micrologiciel, ou la table porte des entrées qui ne sont ni les
    /// nôtres ni celles d'avant.
    Foreign,
    /// La table gardée est abîmée.
    Ledger,
    /// L'image du micrologiciel est demandée, la carte ne confirme pas. La
    /// table est laissée : la carte la lit peut-être encore.
    Unconfirmed,
    /// L'image du micrologiciel est à l'écran, la table n'est pas rendue.
    TableKept,
    /// Tout est rendu, mais la fiche ne s'efface pas.
    RecordKept,
}

impl Stuck {
    /// La raison et l'état laissé, pour le journal.
    #[must_use]
    pub const fn why(self) -> &'static [u8] {
        match self {
            Self::NoRecord => b"no takeover record: screen and table NOT checked",
            Self::Stale => b"takeover record of another boot, nothing written",
            Self::Screen(why) => why.why(),
            Self::Settings => b"screen settings changed since the takeover, nothing written",
            Self::Home => b"firmware image no longer in the address table, nothing written",
            Self::Foreign => b"screen or address table changed by another, nothing written",
            Self::Ledger => b"saved address table damaged, nothing written",
            Self::Unconfirmed => b"firmware image asked for, NOT confirmed",
            Self::TableKept => b"firmware image shown, address table NOT restored",
            Self::RecordKept => b"screen and table restored, record NOT erased",
        }
    }
}

/// Comment l'essai s'est passé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    /// Rafraîchissements où l'image a été vue à l'écran, sans faute dite par
    /// la carte.
    pub shown: Result<u32, Doubt>,
    /// Ce qui a été rendu.
    pub undone: Result<Undone, Stuck>,
    /// La fiche, pour réessayer de rendre ([`Attempt::undo`]).
    pub attempt: Attempt,
}

/// La reprise que ce processus a lui-même faite : sa fiche n'a pas à être
/// relue de la mémoire volée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attempt {
    record: Record,
}

impl Attempt {
    /// Réessaie de rendre l'écran et la table.
    ///
    /// # Errors
    ///
    /// [`Stuck`] ; à réessayer ([`after_failure`]).
    pub fn undo(
        &self,
        board: &mut (impl Registers + Surface + Memory + Clock),
        stolen: &Stolen,
    ) -> Result<Undone, Stuck> {
        undo(board, stolen, &self.record, Proof::Ours)
    }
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

    /// Montre une image fixe pendant `hold_ns`, puis rend tout. Le même
    /// retour sert à la fin normale, au doute, et après une mort.
    pub fn show(
        self,
        board: &mut (impl Registers + Surface + Memory + Clock),
        hold_ns: u64,
    ) -> Outcome {
        let mut record = Record {
            stamp: board.now().unwrap_or(0),
            pipe: self.firmware.pipe as u32,
            home: self.firmware.surface,
            like: self.layout.home.like,
            kept: self.firmware.kept,
            sum: 0,
        };
        let judged = self.holds(board);
        let ready = if judged {
            self.prepare(board, &mut record)
        } else {
            Err(Doubt::Changed)
        };
        let (shown, undone) = match ready {
            // Rien n'est encore écrit.
            Err(doubt) if !judged => (Err(doubt), Ok(Undone::Nothing)),
            // Aucune entrée n'est posée : rien à rendre, sauf la fiche.
            Err(doubt) => {
                write(board, self.layout.record, [0; Record::WORDS]);
                (Err(doubt), Ok(Undone::Nothing))
            }
            Ok(()) => {
                let shown = self
                    .pose(board)
                    .and_then(|()| self.flip(board))
                    .and_then(|start| self.hold(board, start, hold_ns));
                let undone = undo(board, &self.layout.stolen(), &record, Proof::Ours);
                (shown, undone)
            }
        };
        Outcome {
            shown,
            undone,
            attempt: Attempt { record },
        }
    }

    /// Dessine notre image, garde la table et écrit la fiche ; tout est
    /// relu. Aucune entrée de table n'est encore touchée.
    fn prepare(&self, board: &mut impl Memory, record: &mut Record) -> Result<(), Doubt> {
        let Self {
            firmware, layout, ..
        } = self;
        let image = layout.image(0);
        let words = || (0..layout.bytes()).step_by(8);
        for at in words() {
            board.store(image.saturating_add(at), pattern(firmware, at));
        }
        // Une fiche d'avant ne vaut plus rien dès que la table gardée change.
        write(board, layout.record, [0; Record::WORDS]);
        record.sum = table_sum((0..layout.plan.count).map(|rank| {
            let entry = board.entry(layout.index(rank));
            board.store(layout.kept(rank), entry);
            entry
        }));
        write(board, layout.record, record.encode());
        let sound = words().all(|at| board.load(image.saturating_add(at)) == pattern(firmware, at))
            && left(board, layout.record) == Some(*record)
            && sum(board, layout) == record.sum;
        sound.then_some(()).ok_or(Doubt::Memory)
    }

    /// Pose nos entrées, chacune relue avant la suivante : au premier
    /// écart, plus rien n'est posé.
    fn pose(&self, board: &mut (impl Registers + Memory)) -> Result<(), Doubt> {
        let layout = &self.layout;
        if !self.holds(board) {
            return Err(Doubt::Changed);
        }
        for rank in 0..layout.plan.count {
            let index = layout.index(rank);
            let value = layout.entry(rank).ok_or(Doubt::Table)?;
            if board.entry(index) != board.load(layout.kept(rank)) {
                return Err(Doubt::Changed);
            }
            board.set_entry(index, value);
            if board.entry(index) != value {
                return Err(Doubt::Table);
            }
        }
        board.settle();
        // Une écriture n'en a pas dérangé une autre.
        if !(0..layout.plan.count)
            .all(|rank| Some(board.entry(layout.index(rank))) == layout.entry(rank))
        {
            return Err(Doubt::Table);
        }
        self.holds(board).then_some(()).ok_or(Doubt::Changed)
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

    /// Demande notre image et attend de la voir balayée deux fois en
    /// entier ; rend le compteur de rafraîchissements.
    fn flip(&self, board: &mut (impl Registers + Surface + Clock)) -> Result<u32, Doubt> {
        let Firmware { pipe, surface, .. } = self.firmware;
        let [image, _] = self.layout.plan.images;
        let seen = look(board, &self.firmware);
        self.trust(&seen)?;
        if (seen.armed, seen.live) != (surface, surface) {
            return Err(Doubt::Changed);
        }
        if !board.show(pipe, image) {
            return Err(Doubt::Page);
        }
        let mut taken = None;
        let mut watch = Watch::new(board, CONFIRM_NS);
        loop {
            let seen = look(board, &self.firmware);
            self.trust(&seen)?;
            if seen.armed != image {
                return Err(Doubt::NotTaken);
            }
            if seen.live == image {
                let since = *taken.get_or_insert(seen.frame);
                if seen.frame.wrapping_sub(since) >= CONFIRM_FRAMES {
                    return Ok(since);
                }
            }
            if !watch.tick(board) {
                return Err(Doubt::NotTaken);
            }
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
        let mut watch = Watch::new(board, ns);
        loop {
            let seen = look(board, &self.firmware);
            self.trust(&seen)?;
            if (seen.armed, seen.live) != (image, image) {
                return Err(Doubt::Changed);
            }
            if !watch.tick(board) {
                return Ok(seen.frame.wrapping_sub(start));
            }
        }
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

/// Somme de la table gardée, relue.
fn sum(board: &mut impl Memory, layout: &Layout) -> u64 {
    table_sum((0..layout.plan.count).map(|rank| board.load(layout.kept(rank))))
}

fn offsets(at: u64) -> impl Iterator<Item = u64> {
    (at..).step_by(8)
}

/// La fiche à `at`, si elle est entière.
fn left(board: &mut impl Memory, at: u64) -> Option<Record> {
    let mut words = [0; Record::WORDS];
    for (word, offset) in words.iter_mut().zip(offsets(at)) {
        *word = board.load(offset);
    }
    Record::decode(&words)
}

fn write(board: &mut impl Memory, at: u64, words: [u64; Record::WORDS]) {
    // Ce que la fiche décrit d'abord, elle ensuite.
    board.settle();
    for (word, offset) in words.into_iter().zip(offsets(at)) {
        board.store(offset, word);
    }
    board.settle();
}

/// La preuve que ce processus en remplace un autre du même démarrage. Sans
/// elle, une fiche trouvée n'est qu'un reste en mémoire, et rien ne s'écrit
/// d'après elle.
#[derive(Debug)]
pub struct Restarted(());

impl Restarted {
    /// `restarts` : les relances que dit le mot de départ d'`init`.
    #[must_use]
    pub const fn new(restarts: u64) -> Option<Self> {
        if restarts == 0 { None } else { Some(Self(())) }
    }
}

/// Rend ce qu'un pilote mort a laissé, d'après sa fiche. Rien n'est écrit
/// avant que la carte, la table et la fiche ne disent la même chose.
///
/// # Errors
///
/// [`Stuck`] ; à réessayer ([`after_failure`]).
pub fn recover(
    board: &mut (impl Registers + Surface + Memory + Clock),
    stolen: &Stolen,
    _: &Restarted,
) -> Result<Undone, Stuck> {
    let record = layout::record_at(stolen)
        .and_then(|at| left(board, at))
        .ok_or(Stuck::NoRecord)?;
    // Une horloge muette ne date rien.
    if board.now().is_none_or(|now| now < record.stamp) {
        return Err(Stuck::Stale);
    }
    undo(board, stolen, &record, Proof::Read)
}

/// D'où vient la fiche.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Proof {
    /// Ce processus l'a faite : si la table gardée s'abîme ensuite, l'image
    /// du micrologiciel peut encore être remontrée.
    Ours,
    /// Relue de la mémoire volée : tout doit concorder.
    Read,
}

/// Combien de nos entrées sont posées, et si tout le reste est la table
/// d'avant.
fn posed(board: &mut impl Memory, layout: &Layout) -> (u32, bool) {
    let mut ours = 0;
    let mut clean = true;
    for rank in 0..layout.plan.count {
        let entry = board.entry(layout.index(rank));
        if ours == rank && Some(entry) == layout.entry(rank) {
            ours = ours.saturating_add(1);
        } else {
            clean &= entry == board.load(layout.kept(rank));
        }
    }
    (ours, clean)
}

fn undo(
    board: &mut (impl Registers + Surface + Memory + Clock),
    stolen: &Stolen,
    record: &Record,
    proof: Proof,
) -> Result<Undone, Stuck> {
    // Tout lire et tout juger d'abord.
    let (now, live) = observe(board).map_err(Stuck::Screen)?;
    if now.pipe as u32 != record.pipe || now.kept != record.kept {
        return Err(Stuck::Settings);
    }
    if record.home & 0xFFF != 0 {
        return Err(Stuck::Home);
    }
    let firmware = Firmware {
        surface: record.home,
        ..now
    };
    let found = home(&firmware, stolen, |index| board.entry(index))
        .ok()
        .filter(|found| found.like == record.like)
        .ok_or(Stuck::Home)?;
    let layout = Layout::new(&firmware, stolen, &found).map_err(|_| Stuck::Home)?;
    let known = |surface| surface == record.home || layout.plan.images.contains(&surface);
    if !known(now.surface) || !known(live) {
        return Err(Stuck::Foreign);
    }
    let saved = sum(board, &layout) == record.sum;
    let (ours, clean) = posed(board, &layout);
    if proof == Proof::Read && !(saved && clean) {
        return Err(if saved { Stuck::Foreign } else { Stuck::Ledger });
    }
    let away = (now.surface, live) != (record.home, record.home);
    // L'écran d'abord : tant qu'il lit nos images, la table reste.
    if away {
        go_home(board, &firmware)?;
    }
    if !saved {
        return Err(Stuck::TableKept);
    }
    for rank in (0..ours).rev() {
        let kept = board.load(layout.kept(rank));
        board.set_entry(layout.index(rank), kept);
        // Une entrée qui résiste arrête tout : la suite reste un préfixe.
        if board.entry(layout.index(rank)) != kept {
            return Err(Stuck::TableKept);
        }
    }
    board.settle();
    if !(0..layout.plan.count)
        .all(|rank| board.entry(layout.index(rank)) == board.load(layout.kept(rank)))
    {
        return Err(Stuck::TableKept);
    }
    write(board, layout.record, [0; Record::WORDS]);
    if left(board, layout.record).is_some() {
        return Err(Stuck::RecordKept);
    }
    Ok(if away || ours != 0 {
        Undone::Everything
    } else {
        Undone::Nothing
    })
}

/// Remontre l'image du micrologiciel et attend que la carte la lise.
fn go_home(
    board: &mut (impl Registers + Surface + Clock),
    firmware: &Firmware,
) -> Result<(), Stuck> {
    let first = look(board, firmware).frame;
    if !board.show(firmware.pipe, firmware.surface) {
        return Err(Stuck::Settings);
    }
    let mut watch = Watch::new(board, CONFIRM_NS);
    loop {
        let seen = look(board, firmware);
        if (seen.armed, seen.live) == (firmware.surface, firmware.surface) && seen.frame != first {
            return Ok(());
        }
        if !watch.tick(board) {
            return Err(Stuck::Unconfirmed);
        }
    }
}

/// Essais d'un processus avant de laisser la place au suivant.
pub const TRIES: u32 = 10;
/// Entre deux de ces essais.
pub const RETRY_NS: u64 = 200_000_000;
/// Relances après lesquelles plus personne n'essaie.
pub const RESTARTS: u64 = 3;

/// Que faire quand l'écran ou la table n'ont pas pu être rendus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Recommencer dans [`RETRY_NS`].
    Retry,
    /// Le dire et sortir en échec : `init` relance, un processus neuf
    /// réessaie.
    Exit,
    /// Dire l'état laissé et finir : au plus [`TRIES`] essais par
    /// processus, [`RESTARTS`] relances, que la panne soit rapide ou lente.
    GiveUp,
}

/// La suite du `tries`-ième essai manqué d'un processus relancé `restarts`
/// fois. Ne vaut que pour qui a, ou peut avoir, quelque chose à rendre :
/// un processus relancé qui n'atteint pas la carte en est un.
#[must_use]
pub const fn after_failure(restarts: u64, tries: u32) -> Next {
    if tries < TRIES {
        Next::Retry
    } else if restarts < RESTARTS {
        Next::Exit
    } else {
        Next::GiveUp
    }
}
