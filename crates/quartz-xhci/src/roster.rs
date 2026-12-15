//! Ce qui est branché sur les ports racine d'un contrôleur, tenu à jour
//! d'après les notes du pilote : la matière de l'inventaire.

use crate::{Identity, Note};

/// Périphériques retenus par contrôleur, au plus ; au-delà, les suivants
/// ne paraissent pas à l'inventaire (ils sont servis quand même).
pub const ENTRIES: usize = 32;

/// Ce qu'il advient d'un périphérique branché.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Il a dit qui il est ; la suite n'est pas encore connue.
    Seen,
    /// Servi par le pilote.
    Served {
        /// Clavier de démarrage.
        keyboard: bool,
        /// Souris de démarrage.
        pointer: bool,
    },
    /// Sans interface de démarrage : aucun pilote.
    Ignored,
    /// Abandonné sur une erreur.
    Failed,
}

/// Un périphérique branché.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// Port racine, à partir de 1.
    pub port: u8,
    /// Qui il est, s'il l'a dit.
    pub identity: Option<Identity>,
    /// Ce qu'il en advient.
    pub state: State,
}

/// Les périphériques branchés d'un contrôleur, un par port au plus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Roster {
    entries: [Option<Entry>; ENTRIES],
}

impl Default for Roster {
    fn default() -> Self {
        Self::new()
    }
}

impl Roster {
    /// Rien de branché.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; ENTRIES],
        }
    }

    /// Les périphériques branchés, dans l'ordre où ils sont arrivés tant
    /// qu'aucun n'est parti.
    pub fn entries(&self) -> impl Iterator<Item = Entry> + '_ {
        self.entries.iter().flatten().copied()
    }

    /// Tient compte d'une note du pilote ; vrai si la liste a changé.
    pub fn apply(&mut self, note: Note) -> bool {
        let before = *self;
        match note {
            Note::Identified { port, identity } => {
                // Un port qui dit un nom porte un périphérique neuf : il
                // prend la place de l'ancien, à la même place de la liste
                // (le même nom redit ne change donc rien).
                let fresh = Entry {
                    port,
                    identity: Some(identity),
                    state: State::Seen,
                };
                match self.held(port) {
                    Some(entry) => *entry = fresh,
                    None => self.put(fresh),
                }
            }
            Note::Attached {
                port,
                keyboard,
                pointer,
            } => self.set(port, State::Served { keyboard, pointer }),
            Note::Ignored { port } => self.set(port, State::Ignored),
            Note::Failed { port, .. } => self.set(port, State::Failed),
            Note::Detached { port } | Note::Gone { port } => self.remove(port),
        }
        *self != before
    }

    fn remove(&mut self, port: u8) {
        for slot in &mut self.entries {
            if slot.is_some_and(|entry| entry.port == port) {
                *slot = None;
            }
        }
    }

    fn put(&mut self, entry: Entry) {
        if let Some(slot) = self.entries.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(entry);
        }
    }

    /// Pose l'état du périphérique du port ; un périphérique qui n'a pas
    /// dit son nom entre ici, sans identité.
    fn held(&mut self, port: u8) -> Option<&mut Entry> {
        self.entries
            .iter_mut()
            .flatten()
            .find(|entry| entry.port == port)
    }

    fn set(&mut self, port: u8, state: State) {
        match self.held(port) {
            Some(entry) => entry.state = state,
            None => self.put(Entry {
                port,
                identity: None,
                state,
            }),
        }
    }
}
