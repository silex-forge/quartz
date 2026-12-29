//! La reprise jouée **à blanc** sur une vraie carte : le vrai chemin, ce qu'il lit
//! lu sur la carte, et tout ce qu'il écrirait gardé dans une copie.
//!
//! [`Rehearsal`] ne tient la carte que par des traits qui lisent : ni l'adresse du
//! plan ([`Surface`]) ni la table ([`Memory`]) ne lui sont demandées. Les pixels vont
//! où [`Pixels`] les met, ce que l'appelant choisit : de la mémoire ordinaire.
//!
//! **Ce que cela ne dit pas** : que la carte suivrait la table écrite, ni que la
//! mémoire volée garde ce qu'on y écrit, ni à quelle vitesse.

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::{Entries, Journal, Memory, Pixels, Report, Surface};
use crate::{Clock, Gate, Pipe, Registers, regs};

/// La répétition ne se joue que sur cette carte, celle des séances d'essai : 8086:7d55.
#[must_use]
pub const fn rehearsable(vendor: u16, device: u16) -> bool {
    vendor == 0x8086 && device == 0x7D55
}

/// Une adresse demandée, jamais écrite.
#[derive(Debug, Clone, Copy)]
struct Asked {
    address: u32,
    /// Celle que la carte lirait encore, jusqu'à ce que son compteur quitte `frame`.
    before: u32,
    frame: u32,
}

/// Les deux registres de l'adresse montrée, tels qu'ils se liraient si nos demandes
/// étaient écrites. Tous les autres se lisent sur la carte.
#[derive(Debug, Clone, Copy)]
pub struct Shadow {
    pipe: Pipe,
    /// L'adresse que la carte montre pour de vrai, du début à la fin.
    home: u32,
    asked: Option<Asked>,
}

impl Shadow {
    /// Rien n'est demandé : `home` est à l'écran.
    #[must_use]
    pub const fn new(pipe: Pipe, home: u32) -> Self {
        Self {
            pipe,
            home,
            asked: None,
        }
    }

    /// Le registre à `offset`. Si la carte ne montre plus l'image du micrologiciel,
    /// c'est ce qu'elle dit qui est rendu.
    pub fn read(&self, card: &mut impl Registers, offset: u32) -> u32 {
        let real = card.read(offset);
        let Some(asked) = self.asked.filter(|_| real == self.home) else {
            return real;
        };
        if offset == self.pipe.at(regs::PLANE_SURF) {
            asked.address
        } else if offset == self.pipe.at(regs::PLANE_SURFLIVE) {
            if self.frame(card) == asked.frame {
                asked.before
            } else {
                asked.address
            }
        } else {
            real
        }
    }

    /// `address` est demandée : elle se lira balayée au rafraîchissement suivant de la
    /// carte.
    pub fn ask(&mut self, card: &mut impl Registers, address: u32) {
        let before = self.read(card, self.pipe.at(regs::PLANE_SURFLIVE));
        let frame = self.frame(card);
        self.asked = Some(Asked {
            address,
            before,
            frame,
        });
    }

    /// `address` a déjà été vue balayée, par un autre.
    pub const fn taken(&mut self, address: u32) {
        self.asked = Some(Asked {
            address,
            before: address,
            frame: 0,
        });
    }

    fn frame(&self, card: &mut impl Registers) -> u32 {
        card.read(self.pipe.at(regs::PIPE_FRMCOUNT))
    }
}

/// La carte `C`, et ce qui y serait écrit.
#[derive(Debug)]
pub struct Rehearsal<'t, C> {
    /// La carte, lue seulement, et la mémoire des images.
    pub card: C,
    shadow: Shadow,
    /// Première entrée de table visée.
    first: u32,
    /// Ce que chaque entrée visée aurait de changé, bit à bit : une entrée qu'un autre
    /// change sur la carte se voit encore.
    table: &'t [AtomicU64],
}

impl<'t, C> Rehearsal<'t, C> {
    /// `table` : autant de mots à zéro que d'entrées visées, au moins.
    pub const fn new(card: C, gate: &Gate, table: &'t [AtomicU64]) -> Self {
        let (pipe, home, first) = gate.stage();
        Self {
            card,
            shadow: Shadow::new(pipe, home),
            first,
            table,
        }
    }

    fn change(&self, index: u32) -> Option<&'t AtomicU64> {
        self.table
            .get(usize::try_from(index.checked_sub(self.first)?).ok()?)
    }
}

impl<C: Registers> Registers for Rehearsal<'_, C> {
    fn read(&mut self, offset: u32) -> u32 {
        self.shadow.read(&mut self.card, offset)
    }
}

impl<C: Registers> Surface for Rehearsal<'_, C> {
    fn show(&mut self, pipe: Pipe, address: u32) -> bool {
        let known = pipe == self.shadow.pipe;
        if known {
            self.shadow.ask(&mut self.card, address);
        }
        known
    }
}

impl<C: Entries> Entries for Rehearsal<'_, C> {
    fn entry(&mut self, index: u32) -> u64 {
        let change = self.change(index).map_or(0, |change| change.load(Relaxed));
        self.card.entry(index) ^ change
    }
}

impl<C: Entries + Pixels> Memory for Rehearsal<'_, C> {
    fn set_entry(&mut self, index: u32, value: u64) {
        let real = self.card.entry(index);
        if let Some(change) = self.change(index) {
            change.store(real ^ value, Relaxed);
        }
    }
}

impl<C: Pixels> Pixels for Rehearsal<'_, C> {
    fn load(&mut self, offset: u64) -> u64 {
        self.card.load(offset)
    }

    fn store(&mut self, offset: u64, value: u64) {
        self.card.store(offset, value);
    }

    fn settle(&mut self) {
        self.card.settle();
    }

    fn revoke(&mut self, linger: bool) -> bool {
        self.card.revoke(linger)
    }
}

impl<C: Clock> Clock for Rehearsal<'_, C> {
    fn now(&mut self) -> Option<u64> {
        self.card.now()
    }

    fn pause(&mut self, ns: u64) -> bool {
        self.card.pause(ns)
    }
}

impl<C: Journal> Journal for Rehearsal<'_, C> {
    fn note(&mut self, report: Report) {
        self.card.note(report);
    }
}
