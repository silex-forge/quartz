//! La sonnette entre le fil des interruptions et le fil principal du
//! pilote (relecture de la 0.36.0, m1).
//!
//! Un seul vecteur MSI-X sert la file de contrôle et les changements de
//! configuration : le fil des interruptions ne sait pas lequel des deux a
//! sonné. Hors d'un lot, il réveille le fil principal (notification du
//! point d'appel), qui relit la configuration. Pendant un lot, le fil
//! principal attend lui-même les retours de la file : le réveiller encore
//! lui coûterait un réveil de plus (une réception, un passage d'un fil à
//! l'autre) par lot. La sonnette se lève donc toujours, mais ne réveille
//! que hors d'un lot ; le fil principal la relève après chaque appel
//! ([`Doorbell::take`]) et relit alors la configuration.
//!
//! Ce qui est évité, exactement : le réveil, pas la relecture. Les
//! retours d'un lot lèvent la sonnette comme un changement de
//! configuration (rien ne les distingue sans relire) : après un appel qui
//! a fait des lots, la configuration est relue une fois (quelques
//! lectures de registres), comme avant, mais sans réveil de plus
//! (relecture du correctif, m-C).
//!
//! Aucune interruption n'est perdue : la sonnette est levée **avant** que
//! le fil des interruptions ne regarde si un lot est en cours, et le fil
//! principal marque la fin du lot **avant** de la relever. En cohérence
//! séquentielle, l'un des deux voit toujours l'autre. Une interruption
//! qui sonne pendant les lots de la relecture elle-même est relue par
//! [`Doorbell::settle`] (relecture du correctif, D1).

use core::sync::atomic::{AtomicBool, Ordering};

/// La sonnette : « un lot est en cours » et « une interruption pas encore
/// vue par le fil principal ».
#[derive(Debug, Default)]
pub struct Doorbell {
    busy: AtomicBool,
    pending: AtomicBool,
}

impl Doorbell {
    /// Aucun lot, rien de levé.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            busy: AtomicBool::new(false),
            pending: AtomicBool::new(false),
        }
    }

    /// Fil des interruptions : une interruption est arrivée. Vrai s'il
    /// faut réveiller le fil principal (aucun lot en cours).
    pub fn rung(&self) -> bool {
        self.pending.store(true, Ordering::SeqCst);
        !self.busy.load(Ordering::SeqCst)
    }

    /// Fil principal : un lot commence.
    pub fn begin(&self) {
        self.busy.store(true, Ordering::SeqCst);
    }

    /// Fil principal : le lot est fini.
    pub fn end(&self) {
        self.busy.store(false, Ordering::SeqCst);
    }

    /// Fil principal : vrai si une interruption est arrivée depuis la
    /// dernière fois ; la sonnette est relevée.
    pub fn take(&self) -> bool {
        self.pending.swap(false, Ordering::SeqCst)
    }

    /// Fil principal : relit la configuration (`follow`), puis encore tant
    /// que la sonnette a sonné pendant la relecture d'avant (un second
    /// changement arrivé pendant ses lots), au plus `rounds` fois. Faux si
    /// la borne est atteinte : la sonnette reste levée, l'appel suivant
    /// relira.
    pub fn settle(&self, rounds: u32, mut follow: impl FnMut()) -> bool {
        for _ in 0..rounds {
            follow();
            if !self.take() {
                return true;
            }
        }
        self.pending.store(true, Ordering::SeqCst);
        false
    }

    /// Fil principal, avant de dormir : relit la configuration si une
    /// interruption a sonné pendant un lot fait hors d'un appel (elle n'a
    /// réveillé personne). Rien si rien n'a sonné : il peut dormir. Sinon ce
    /// que rend [`Doorbell::settle`], et il ne dort pas : les lots de la
    /// relecture ont pu prendre d'autres réponses de la carte.
    pub fn relieve(&self, rounds: u32, follow: impl FnMut()) -> Option<bool> {
        self.take().then(|| self.settle(rounds, follow))
    }
}
