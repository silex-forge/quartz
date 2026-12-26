//! La reprise d'une mémoire confiée, entre le fil principal du pilote et
//! celui qui appelle `memory_revoke`.
//!
//! Le noyau reprend une mémoire en autant de passes que ses clients en ont
//! fait de projections : c'est un client qui choisit la durée de l'appel, qui
//! n'a pas d'échéance. Il se fait donc sur un fil à part ; le fil principal
//! demande ([`Recall::ask`]), sert l'écran, et vient chercher l'issue
//! ([`Recall::take`]). Une seule reprise à la fois.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Rien de demandé.
const IDLE: u32 = 0;
/// Une poignée attend d'être reprise.
const ASKED: u32 = 1;
/// Reprise : plus aucun processeur n'y accède.
const DONE: u32 = 2;
/// Le noyau a refusé.
const REFUSED: u32 = 3;

/// Une reprise demandée, et son issue.
#[derive(Debug, Default)]
pub struct Recall {
    handle: AtomicU64,
    state: AtomicU32,
}

impl Recall {
    /// Rien de demandé.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            handle: AtomicU64::new(0),
            state: AtomicU32::new(IDLE),
        }
    }

    /// Fil principal : demande la reprise de `handle`. Faux si l'issue de la
    /// précédente n'a pas été prise : rien n'est changé. L'autre fil est à
    /// réveiller sur [`Recall::word`].
    pub fn ask(&self, handle: u64) -> bool {
        if self.state.load(Ordering::Acquire) != IDLE {
            return false;
        }
        self.handle.store(handle, Ordering::Relaxed);
        self.state.store(ASKED, Ordering::Release);
        true
    }

    /// Fil principal : l'issue, une fois, si elle est venue ; vrai si tout est
    /// repris.
    pub fn take(&self) -> Option<bool> {
        let state = self.state.load(Ordering::Acquire);
        if state != DONE && state != REFUSED {
            return None;
        }
        self.state.store(IDLE, Ordering::Release);
        Some(state == DONE)
    }

    /// Autre fil : la poignée à reprendre ; sinon l'état lu, sur lequel
    /// dormir.
    ///
    /// # Errors
    ///
    /// Rien n'est demandé : la valeur de [`Recall::word`] à attendre voir
    /// changer.
    pub fn asked(&self) -> Result<u64, u32> {
        match self.state.load(Ordering::Acquire) {
            ASKED => Ok(self.handle.load(Ordering::Relaxed)),
            state => Err(state),
        }
    }

    /// Autre fil : l'issue de la reprise demandée. Ignorée si rien ne l'est.
    pub fn finish(&self, done: bool) {
        let state = if done { DONE } else { REFUSED };
        let _ = self
            .state
            .compare_exchange(ASKED, state, Ordering::Release, Ordering::Relaxed);
    }

    /// Le mot sur lequel l'autre fil dort.
    #[must_use]
    pub const fn word(&self) -> &AtomicU32 {
        &self.state
    }
}
