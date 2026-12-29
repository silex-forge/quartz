//! Reprendre l'écran, y basculer deux images, et tout rendre.
//!
//! **Deux rôles, deux processus.** Le **gestionnaire** tient la table
//! d'adresses et le seul registre écrit, l'adresse du plan ; il n'en confie
//! rien ([`Tenure`]). Le **pilote** ne reçoit que les pixels de deux images
//! et demande laquelle montrer ([`Swap`]). Il ne peut donc faire lire à la
//! carte ni une autre mémoire, ni l'image du micrologiciel redessinée.
//!
//! **Aller** : juger sans rien écrire ([`judge`]) ; copier les entrées visées
//! dans la mémoire du gestionnaire ; **effacer les deux images**, qui peuvent
//! garder ce qu'un démarrage précédent montrait ; poser nos entrées, chacune
//! comparée à la copie avant d'être écrite et relue avant la suivante.
//! **Retour** : remontrer l'image du micrologiciel, la voir balayée ; reprendre
//! les deux images au pilote et les effacer ; alors seulement remettre les
//! entrées d'après la copie.
//!
//! **Un seul état du prêt** ([`Loan`]), tenu par le gestionnaire, et une seule
//! décision ([`decision`]) : le pilote la présente à chaque demande, avec ce
//! qu'il veut, jamais une adresse. Un pilote qui a compris un autre écran ou une
//! autre mémoire volée ne reçoit rien.
//!
//! **Le prêt court pour deux secondes** ([`TENURE_NS`]) dès la table posée, et
//! chaque demande accordée le renouvelle. Mort, figé ou muet, le pilote ne le
//! renouvelle plus : passé ce délai, le gestionnaire **commence** à rendre
//! l'écran, puis la table. Il lui faut pour cela vivre, avoir une horloge qui
//! avance, et finir ce qu'il fait. Le gestionnaire mort, l'écran est perdu, figé
//! sur la dernière image, jusqu'au redémarrage.
//!
//! **Rien des images ne survit au prêt** ([`Pages`]) : le noyau les reprend au
//! pilote, puis le gestionnaire les efface. Un pilote qui y touche ensuite meurt
//! d'une faute de page. « Rendu » le garantit ; « perdu » dit où cela s'est
//! arrêté.
//!
//! **Une reprise par démarrage.** Rien ne prouve à un gestionnaire relancé que
//! ce qu'il trouve à l'écran est l'image du micrologiciel : il n'écrit rien
//! ([`First`]).
//!
//! **Pas d'invalidation de la table.** Pour ces puces, i915
//! (`gen8_ggtt_invalidate`) n'écrit pas non plus `GFX_FLSH_CNTL` quand la
//! table est projetée sans cache, comme ici. Que la carte ne garde aucune
//! traduction ancienne de ces entrées n'est pas démontré : elles sont loin
//! de ce que l'affichage lit ([`crate::GUARD_PAGES`]), et une image fausse
//! se juge à l'œil, pas aux registres.

mod cover;
mod eye;
mod hour;
mod layout;
mod loan;
#[cfg(feature = "essai-repetition")]
mod rehearsal;
mod swap;
mod tenure;

pub use cover::Cover;
pub use eye::{CONFIRM_NS, STILL_NS};
pub use layout::{Home, Layout, home};
pub use loan::{
    Debt, Event, Kind, Loan, Order, Pages, RETRY_NS, Report, SLICE, State, Step, TENURE_NS, TRIES,
    Wipe, decision, granted,
};
pub use quartz_wire::registry::Want;
#[cfg(feature = "essai-repetition")]
pub use rehearsal::{Rehearsal, Shadow, rehearsable};
pub use swap::{Canvas, Lender, RENEW_NS, Swap, pixel};
pub use tenure::Tenure;

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::screen::{look, observe};
use crate::{
    Abstain, Clock, ENTRIES_MAX, Firmware, GUARD_PAGES, PAGE, Pipe, Registers, examine, stolen,
};
use eye::{CONFIRM_FRAMES, Eye, Pulse};

/// Lire la table d'adresses.
pub trait Entries {
    /// L'entrée `index` de la table.
    fn entry(&mut self, index: u32) -> u64;
}

/// La mémoire des deux images, par mots de 64 bits, à leur décalage dans la mémoire
/// volée.
pub trait Pixels {
    /// Le mot à `offset` de la mémoire volée.
    fn load(&mut self, offset: u64) -> u64;
    /// Écrit le mot à `offset` de la mémoire volée.
    fn store(&mut self, offset: u64, value: u64);
    /// Ce qui est écrit avant est visible avant ce qui l'est après.
    fn settle(&mut self);
    /// Reprend au pilote les images prêtées. Vrai : plus aucun processeur ne
    /// les lit ni ne les écrit pour lui, et il ne peut plus les projeter ; ou
    /// rien ne lui est prêté. Se redemande sans dommage. `linger` : attendre un
    /// moment, borné, que la reprise finisse ; sinon, faux aussitôt si elle dure.
    fn revoke(&mut self, linger: bool) -> bool;
}

/// La table d'adresses et la mémoire volée.
pub trait Memory: Entries + Pixels {
    /// Écrit l'entrée `index` de la table.
    fn set_entry(&mut self, index: u32, value: u64);
}

/// Ce que le gestionnaire a à dire du prêt.
pub trait Journal {
    /// Dit `report`.
    fn note(&mut self, report: Report);
}

/// Écrire l'adresse du plan principal, et rien d'autre.
pub trait Surface {
    /// Demande l'image à l'adresse graphique `address` sur `pipe`. Faux : ce
    /// n'est pas confirmé, **la demande a pu passer quand même**.
    fn show(&mut self, pipe: Pipe, address: u32) -> bool;
}

/// La table d'avant, dans la mémoire du gestionnaire : personne d'autre ne
/// peut la changer. [`crate::Plan`] ne vise jamais plus d'entrées. Atomique pour
/// tenir dans une variable statique sans `unsafe` ; un seul fil y touche.
#[allow(clippy::cast_possible_truncation)] // 32 768
pub type Kept = [AtomicU64; ENTRIES_MAX as usize];

/// La preuve que ce processus du gestionnaire est le premier depuis le
/// démarrage. Relancé, il n'en a pas : l'image à l'écran n'est peut-être plus
/// celle du micrologiciel, et il ne peut pas le savoir.
#[derive(Debug)]
pub struct First(());

impl First {
    /// `restarts` : les relances que dit le mot de départ d'`init`.
    #[must_use]
    pub const fn new(restarts: u64) -> Option<Self> {
        if restarts == 0 { Some(Self(())) } else { None }
    }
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

/// Lit et juge tout ce que la prise de l'écran suppose. Rien n'est écrit :
/// `board` ne le permet pas.
///
/// # Errors
///
/// La première raison de laisser l'écran au micrologiciel.
pub fn judge(board: &mut (impl Registers + Entries)) -> Result<Judged, Abstain> {
    let stolen = stolen(board)?;
    let firmware = examine(board)?;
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

/// L'empreinte qui passe entre les deux services : la décision, et si celui qui la dit est
/// construit pour la répétition à blanc. Dépareillés, ils n'ont jamais la même.
#[must_use]
pub const fn paired(decision: u64, rehearsal: bool) -> u64 {
    // « blanc ».
    if rehearsal {
        decision ^ 0x62_6C61_6E63
    } else {
        decision
    }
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
    /// Rien n'établit que l'écran se rafraîchit assez vite.
    Rate,
    /// La carte dit ne pas pouvoir lire l'image.
    Fault,
    /// L'horloge ne répond pas : ni échéance ni balayage ne se jugent.
    Clock,
    /// Le prêt a pris fin avant que la demande soit satisfaite.
    Late,
    /// Aucune nouvelle du pilote jusqu'à l'échéance.
    Silent,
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
            Self::Rate => b"refresh rate too low, or not believable",
            Self::Fault => b"card reports faults reading the image",
            Self::Clock => b"no clock",
            Self::Late => b"loan expired before the request was done",
            Self::Silent => b"no sign from the display driver for 2 s",
        }
    }
}

/// Pourquoi l'écran ou la table ne sont pas rendus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stuck {
    /// L'écran n'est pas dans un état que l'on comprend.
    Screen(Abstain),
    /// L'écran a d'autres réglages, ou un autre tuyau, ou la mémoire volée une
    /// autre place.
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
    /// L'image du micrologiciel est à l'écran, le noyau n'a pas repris les
    /// nôtres au pilote.
    Lent,
    /// L'image du micrologiciel est à l'écran, les nôtres ne s'effacent pas,
    /// ou plus : la mémoire volée a pu changer de place.
    Dirty,
    /// L'image du micrologiciel est à l'écran, la table n'est pas rendue.
    TableKept,
}

impl Stuck {
    /// La raison et l'état laissé, pour le journal.
    #[must_use]
    pub const fn why(self) -> &'static [u8] {
        match self {
            Self::Screen(why) => why.why(),
            Self::Settings => {
                b"screen or stolen memory settings changed since the takeover, left as they are"
            }
            Self::Home => b"firmware image no longer whole in the address table",
            Self::Foreign => b"screen changed by another",
            Self::Unconfirmed => b"firmware image asked for, NOT confirmed",
            Self::Lent => b"firmware image shown, driver images NOT taken back by the kernel",
            Self::Dirty => b"firmware image shown, driver images NOT erased",
            Self::TableKept => b"firmware image shown, address table NOT restored",
        }
    }
}

/// Les décalages de `words` mots à partir de `start`.
fn words(start: u64, words: u64) -> impl Iterator<Item = u64> {
    (0..words).map(move |word| start.saturating_add(word.saturating_mul(8)))
}

/// Met à zéro `count` mots à partir de `start`.
fn clear(board: &mut impl Pixels, start: u64, count: u64) {
    for at in words(start, count) {
        board.store(at, 0);
    }
    board.settle();
}

/// Met à zéro `count` mots de la mémoire volée à partir de `start`, puis les
/// relit tous : combien sont à zéro.
pub fn wipe(board: &mut impl Pixels, start: u64, count: u64) -> u64 {
    clear(board, start, count);
    words(start, count)
        .map(|at| u64::from(board.load(at) == 0))
        .sum()
}

/// Ce que le gestionnaire a pris, et pas encore rendu.
#[derive(Debug)]
struct Attempt<'k> {
    judged: Judged,
    kept: &'k Kept,
    /// Entrées écrites, ou peut-être écrites, depuis la première.
    posed: u32,
    /// Le balayage, suivi depuis la pose.
    pulse: Option<Pulse>,
}

impl Judged {
    /// L'écran, la place de la mémoire volée et l'image du micrologiciel
    /// sont-ils encore ceux qui ont été jugés ?
    pub(crate) fn holds(&self, board: &mut (impl Registers + Entries)) -> bool {
        // L'écran après la place : ses adresses sont les derniers registres lus
        // avant ce qui s'écrirait.
        self.stays(board)
            && examine(board) == Ok(self.firmware)
            && home(&self.firmware, &self.layout.stolen(), |index| {
                board.entry(index)
            }) == Ok(self.layout.home)
    }

    /// La carte dit-elle toujours la mémoire volée au même endroit ? Sinon la
    /// table projetée n'est peut-être plus la sienne.
    fn stays(&self, board: &mut impl Registers) -> bool {
        stolen(board) == Ok(self.layout.stolen())
    }

    /// Le premier et le dernier mot de chaque page des deux images.
    fn edges(&self) -> impl Iterator<Item = u64> + use<> {
        const STEP: usize = 4096;
        const LAST: u64 = PAGE - 8;
        let start = self.layout.image(0);
        let end = start.saturating_add(self.layout.lent());
        (start..end)
            .step_by(STEP)
            .flat_map(|page| [page, page.saturating_add(LAST)])
    }

    /// L'empreinte de ce qui a été jugé ([`decision`]).
    pub(crate) fn decision(&self) -> u64 {
        let layout = &self.layout;
        decision(&self.firmware, &layout.stolen(), &layout.plan)
    }

    const fn eye(&self) -> Eye {
        Eye {
            firmware: self.firmware,
            trouble: self.trouble,
        }
    }

    /// Prend de quoi montrer nos images : les efface et pose leurs entrées de
    /// table, si l'écran est `paced`, assez rapide. `kept` reçoit la table
    /// d'avant. Même sur une erreur, ce qui a été posé est à rendre.
    fn take<'k>(
        self,
        board: &mut (impl Registers + Memory + Clock),
        kept: &'k Kept,
        paced: bool,
    ) -> (Attempt<'k>, Result<(), Doubt>) {
        let mut attempt = Attempt {
            judged: self,
            kept,
            posed: 0,
            pulse: None,
        };
        let ready = paced
            .then_some(())
            .ok_or(Doubt::Rate)
            .and_then(|()| self.prepare(board, kept))
            .and_then(|()| attempt.pose(board));
        (attempt, ready)
    }

    /// Garde la table et efface les deux images. Aucune entrée de table n'est
    /// encore touchée.
    ///
    /// Les bords de chaque page sont d'abord marqués et relus, pour savoir que
    /// la mémoire est là ; tout relire sans cache prendrait des secondes.
    fn prepare(&self, board: &mut (impl Registers + Memory), kept: &Kept) -> Result<(), Doubt> {
        let layout = self.layout;
        if !self.holds(board) {
            return Err(Doubt::Changed);
        }
        for (rank, kept) in (0..layout.plan.count).zip(kept) {
            kept.store(board.entry(layout.index(rank)), Relaxed);
        }
        for at in self.edges() {
            board.store(at, !at);
        }
        board.settle();
        if !self.edges().all(|at| board.load(at) == !at) {
            return Err(Doubt::Memory);
        }
        clear(board, layout.image(0), layout.lent() / 8);
        self.edges()
            .all(|at| board.load(at) == 0)
            .then_some(())
            .ok_or(Doubt::Memory)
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
    fn pose(&mut self, board: &mut (impl Registers + Memory + Clock)) -> Result<(), Doubt> {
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
                // Ce qui est là peut être d'un autre : laissé, et le retour
                // dira que la table n'est pas celle d'avant.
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
        if !self.judged.holds(board) {
            return Err(Doubt::Changed);
        }
        // De là se compte l'avance du compteur que garder le prêt exige.
        let eye = self.judged.eye();
        eye.glance(board, &mut self.pulse).map(|_| ())
    }

    /// L'adresse graphique de `on` ; `None` : l'image du micrologiciel.
    fn address(&self, on: Option<usize>) -> Option<u32> {
        let Judged {
            firmware, layout, ..
        } = self.judged;
        match on {
            Some(rank) => layout.plan.images.get(rank).copied(),
            None => Some(firmware.surface),
        }
    }

    /// La table mène-t-elle toujours notre image de rang `rank`, et ses
    /// gardes, aux pages prêtées ? Ce que la carte garderait de traductions
    /// anciennes ne se lit pas ici.
    #[allow(clippy::cast_possible_truncation)] // 168
    fn mapped(&self, board: &mut (impl Registers + Entries), rank: usize) -> bool {
        let layout = self.judged.layout;
        let Some(&image) = layout.plan.images.get(rank) else {
            return false;
        };
        let around = GUARD_PAGES as u32;
        let start = (image >> 12).saturating_sub(layout.plan.first);
        let end = start.saturating_add(layout.plan.pages);
        let mut ranks = start.saturating_sub(around)..end.saturating_add(around);
        self.judged.stays(board)
            && ranks.all(|rank| layout.entry(rank) == Some(board.entry(layout.index(rank))))
    }

    /// L'écran montre-t-il `on`, sans faute ni demande en chemin, et avance-t-il
    /// ? La table mène-t-elle à `next`, ou à `on` s'il n'y en a pas ? Tant que
    /// l'écran est celui du micrologiciel, tout est relu : les deux images et la
    /// sienne, sans laquelle rien ne se rendrait.
    fn check(
        &mut self,
        board: &mut (impl Registers + Entries + Clock),
        on: Option<usize>,
        next: Option<usize>,
    ) -> Result<(), Doubt> {
        // Un rang inconnu, avant toute écriture.
        self.address(next).ok_or(Doubt::Refused)?;
        let sound = match on {
            Some(on) => self.mapped(board, next.unwrap_or(on)),
            None => (0..2).all(|rank| self.mapped(board, rank)) && self.judged.holds(board),
        };
        if !sound {
            return Err(Doubt::Table);
        }
        // L'écran en dernier, au plus près de ce qui s'en déduit.
        let eye = self.judged.eye();
        if next.is_none() {
            // Garder : le compteur a passé celui du dernier accord, ou on
            // l'attend. Ce que la carte montrait alors n'y suffit pas.
            let address = self.address(on).ok_or(Doubt::Refused)?;
            return eye.taken(board, address, &mut self.pulse);
        }
        let seen = eye.glance(board, &mut self.pulse)?;
        if seen.armed != seen.live {
            return Err(Doubt::NotTaken);
        }
        (Some(seen.armed) == self.address(on))
            .then_some(())
            .ok_or(Doubt::Changed)
    }

    /// Demande notre image de rang `rank`, et la voit prise par la carte, dont
    /// le compteur avance : un rafraîchissement d'ordinaire ; sinon le budget
    /// d'attente [`CONFIRM_NS`].
    fn show(
        &mut self,
        board: &mut (impl Registers + Surface + Clock),
        rank: usize,
    ) -> Result<(), Doubt> {
        let address = self.address(Some(rank)).ok_or(Doubt::Refused)?;
        if !board.show(self.judged.firmware.pipe, address) {
            return Err(Doubt::Refused);
        }
        let eye = self.judged.eye();
        eye.taken(board, address, &mut self.pulse)
    }

    /// Remontre l'image du micrologiciel si l'une des nôtres a pu l'être
    /// (`shown`), et la voit balayée dans tous les cas : c'est la seule preuve
    /// que l'écran est revenu. La table n'est pas touchée.
    fn home(
        &self,
        board: &mut (impl Registers + Surface + Entries + Clock),
        shown: bool,
    ) -> Result<(), Stuck> {
        let Judged {
            firmware, layout, ..
        } = self.judged;
        // Avant l'écran, dont les adresses doivent être lues en dernier.
        let stays = self.judged.stays(board);
        let (now, live) = observe(board).map_err(Stuck::Screen)?;
        if now.pipe != firmware.pipe || now.kept != firmware.kept || !stays {
            return Err(Stuck::Settings);
        }
        let known =
            |address| address == firmware.surface || shown && layout.plan.images.contains(&address);
        if !known(now.surface) || !known(live) {
            return Err(Stuck::Foreign);
        }
        if !self.whole(board) {
            return Err(Stuck::Home);
        }
        // Même si l'adresse est déjà la bonne : une demande restée en chemin
        // passe avant celle-ci, jamais après.
        if shown && !board.show(firmware.pipe, firmware.surface) {
            return Err(Stuck::Unconfirmed);
        }
        self.judged
            .eye()
            .confirm(board, firmware.surface, false, CONFIRM_FRAMES)
            .map_err(|_| Stuck::Unconfirmed)
    }

    /// L'image du micrologiciel est-elle toujours entière dans la table ?
    fn whole(&self, board: &mut impl Entries) -> bool {
        let Judged {
            firmware, layout, ..
        } = self.judged;
        home(&firmware, &layout.stolen(), |index| board.entry(index)) == Ok(layout.home)
    }

    /// Efface `count` mots des deux images à partir du mot `from`, une fois
    /// reprises au pilote, si la mémoire volée
    /// est toujours au même endroit : sinon ces pages sont peut-être à un autre.
    /// Rend combien de mots se relisent à zéro : tous se relisent, sans cache.
    /// Lire la carte pour le savoir fait aussi arriver ce que le pilote avait
    /// écrit ; rien de lui ne passe après les zéros.
    fn erase(&self, board: &mut (impl Registers + Memory), from: u64, count: u64) -> u64 {
        if !self.judged.stays(board) {
            return 0;
        }
        let start = self.judged.layout.image(0);
        wipe(board, start.saturating_add(from.saturating_mul(8)), count)
    }

    /// Rend la table, une fois l'image du micrologiciel vue balayée et les
    /// nôtres effacées.
    fn restore(&self, board: &mut (impl Registers + Memory)) -> Result<(), Stuck> {
        let firmware = self.judged.firmware;
        // L'attente a pu durer : la table projetée est-elle encore celle de la
        // carte ?
        if !self.judged.stays(board) {
            return Err(Stuck::Settings);
        }
        for (index, kept, ours) in self.touched() {
            // Ce qui n'est pas de nous ne s'écrase pas. Entre cette lecture
            // et l'écriture, un autre peut encore passer : la table n'a pas
            // d'échange indivisible (dette D13).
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
        // L'image du micrologiciel a pu se défaire pendant l'attente.
        if !self.whole(board) {
            return Err(Stuck::Home);
        }
        let seen = look(board, &firmware);
        if !seen.intact || (seen.armed, seen.live) != (firmware.surface, firmware.surface) {
            return Err(Stuck::Foreign);
        }
        Ok(())
    }
}
