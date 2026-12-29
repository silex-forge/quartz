//! L'heure d'une demande : manquée une fois, elle manque jusqu'à la fin.
//!
//! Attendre, regarder et juger la lisent chacun à son tour, et l'un d'eux peut
//! savoir s'en passer. Ici, une seule lecture perdue, où qu'elle tombe, les rend
//! toutes vides : personne ne l'absorbe, et la fin de la demande la voit.

use super::{Canvas, Doubt, Entries, Journal, Lender, Memory, Pixels, Report, Surface, Want};
use crate::{Clock, Pipe, Registers};

/// La carte `board`, le temps d'une demande.
pub(super) struct Hour<'b, B> {
    board: &'b mut B,
    missed: bool,
}

impl<'b, B> Hour<'b, B> {
    pub const fn new(board: &'b mut B) -> Self {
        Self {
            board,
            missed: false,
        }
    }

    /// L'heure de la carte, même après une heure manquée : pour un essai qui n'a pas
    /// eu lieu, d'où le suivant se compte.
    pub fn fresh(&mut self) -> Option<u64>
    where
        B: Clock,
    {
        self.board.now()
    }

    /// `done`, sauf si l'heure a manqué.
    pub fn judge<T>(&self, done: Result<T, Doubt>) -> Result<T, Doubt> {
        if self.missed {
            return Err(Doubt::Clock);
        }
        done
    }
}

impl<B: Clock> Clock for Hour<'_, B> {
    fn now(&mut self) -> Option<u64> {
        let now = self.board.now().filter(|_| !self.missed);
        self.missed = now.is_none();
        now
    }

    /// Attendre lit l'heure aussi.
    fn pause(&mut self, ns: u64) -> bool {
        let done = self.board.pause(ns);
        self.missed |= !done;
        done
    }
}

impl<B: Registers> Registers for Hour<'_, B> {
    fn read(&mut self, offset: u32) -> u32 {
        self.board.read(offset)
    }
}

impl<B: Entries> Entries for Hour<'_, B> {
    fn entry(&mut self, index: u32) -> u64 {
        self.board.entry(index)
    }
}

impl<B: Memory> Memory for Hour<'_, B> {
    fn set_entry(&mut self, index: u32, value: u64) {
        self.board.set_entry(index, value);
    }
}

impl<B: Pixels> Pixels for Hour<'_, B> {
    fn load(&mut self, offset: u64) -> u64 {
        self.board.load(offset)
    }

    fn store(&mut self, offset: u64, value: u64) {
        self.board.store(offset, value);
    }

    fn settle(&mut self) {
        self.board.settle();
    }

    fn revoke(&mut self, linger: bool) -> bool {
        self.board.revoke(linger)
    }
}

impl<B: Surface> Surface for Hour<'_, B> {
    fn show(&mut self, pipe: Pipe, address: u32) -> bool {
        self.board.show(pipe, address)
    }
}

impl<B: Journal> Journal for Hour<'_, B> {
    fn note(&mut self, report: Report) {
        self.board.note(report);
    }
}

impl<B: Lender> Lender for Hour<'_, B> {
    fn ask(&mut self, decision: u64, want: Want) -> bool {
        self.board.ask(decision, want)
    }
}

impl<B: Canvas> Canvas for Hour<'_, B> {
    fn copy(&mut self, to: u64, from: u64, bytes: usize) -> bool {
        self.board.copy(to, from, bytes)
    }

    fn flush(&mut self) {
        self.board.flush();
    }
}
