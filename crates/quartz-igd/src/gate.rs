//! Ce que le gestionnaire de périphériques accepte d'un pilote qui
//! reprendrait l'écran. **Les garanties sont ici, pas dans la conduite du
//! pilote** : le gestionnaire n'exécute que ce que cette porte rend, et la
//! carte simulée des essais emploie la même.

use crate::takeover::{
    Doubt, Entries, First, Journal, Judged, Kept, Memory, Surface, Tenure, judge,
};
#[cfg(feature = "essai-repetition")]
use crate::takeover::{Pixels, Rehearsal};
use crate::{Abstain, Clock, PAGE, Pipe, Plan, Registers, Stolen};

/// Les pages de mémoire volée où une image se dessinerait sont-elles
/// prouvées libres de tout autre usage ? Tant que non, la porte refuse toute
/// écriture : table d'adresses, mémoire volée, adresse montrée.
///
/// **Ne passer à vrai que dans un commit à part, relu pour lui seul**, après
/// le relevé de `MTL_GSCPSMI_BASEADDR` sur la machine et sa comparaison avec
/// la place des images (`docs/design/dettes.md`, D8).
pub const PAGES_PROVEN_FREE: bool = false;

/// Une place relevée sur une vraie carte, écran allumé, et prouvée libre. La preuve ne
/// vaut que là : autre puce, autre mémoire volée ou image du micrologiciel ailleurs,
/// et rien ne s'ouvre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measured {
    /// La puce, d'après sa configuration.
    pub device: u16,
    /// Le décalage de l'image du micrologiciel dans la mémoire volée ; les nôtres la
    /// suivent.
    pub home: u64,
    /// Pages d'une image.
    pub pages: u32,
    /// Octets utilisables de la mémoire volée ([`Stolen::bytes`]).
    pub stolen: u64,
}

/// Les places relevées. Une ligne ne s'ajoute que dans le commit relu à part que
/// demande [`PAGES_PROVEN_FREE`].
const MEASURED: &[Measured] = &[];

impl Measured {
    const fn of(device: u16, judged: &Judged) -> Self {
        let layout = &judged.layout;
        Self {
            device,
            home: layout.home.offset,
            pages: layout.plan.pages,
            stolen: layout.stolen().bytes,
        }
    }
}

/// Entrées de la table d'adresses.
const ENTRIES: u64 = 1 << 20;

/// Une plage physique à confier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lent {
    /// Son adresse.
    pub base: u64,
    /// Ses octets.
    pub bytes: u64,
}

/// La page physique du registre à `offset` d'une carte dont les registres
/// commencent à la page `first` et en comptent `pages`.
#[must_use]
pub fn register_page(first: u64, pages: u64, offset: u32) -> Option<u64> {
    let page = u64::from(offset >> 12);
    if page < pages {
        first.checked_add(page)
    } else {
        None
    }
}

/// Une carte jugée à sa réclamation, et ce qu'elle laisse demander.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gate {
    judged: Judged,
    writes: bool,
}

impl Gate {
    /// Juge la carte, écran du micrologiciel allumé, sans rien écrire.
    /// `projected` : la mémoire volée d'après laquelle `board` lit la table.
    /// Si la carte en dit une autre au moment de juger, rien ne s'ouvre.
    ///
    /// `first` : ce que le premier processus du gestionnaire a, et une seule
    /// fois. Relancé, ou à une seconde réclamation, il prendrait notre image
    /// pour celle du micrologiciel.
    ///
    /// `device` : la puce. Les écritures ne s'ouvrent que sur une place relevée pour
    /// elle ([`Measured`]).
    ///
    /// # Errors
    ///
    /// [`Abstain::Again`] ; ou l'écran, la mémoire volée, la table ou la place
    /// ne sont pas ce que l'on comprend.
    pub fn find(
        board: &mut (impl Registers + Entries),
        projected: &Stolen,
        first: Option<First>,
        device: u16,
    ) -> Result<Self, Abstain> {
        let places = if PAGES_PROVEN_FREE { MEASURED } else { &[] };
        Self::judged(board, projected, first, |judged| {
            places.contains(&Measured::of(device, judged))
        })
    }

    /// La même, pour la carte simulée : seule la place `measured` y est libre.
    ///
    /// # Errors
    ///
    /// Comme [`Self::find`].
    #[cfg(feature = "simulation")]
    pub fn supposing_measured(
        board: &mut (impl Registers + Entries),
        projected: &Stolen,
        first: Option<First>,
        device: u16,
        measured: Measured,
    ) -> Result<Self, Abstain> {
        Self::judged(board, projected, first, |judged| {
            measured == Measured::of(device, judged)
        })
    }

    /// La même, pages supposées libres : pour la carte simulée.
    ///
    /// # Errors
    ///
    /// Comme [`Self::find`].
    #[cfg(feature = "simulation")]
    pub fn supposing_free(
        board: &mut (impl Registers + Entries),
        projected: &Stolen,
        first: Option<First>,
    ) -> Result<Self, Abstain> {
        Self::judged(board, projected, first, |_| true)
    }

    fn judged(
        board: &mut (impl Registers + Entries),
        projected: &Stolen,
        first: Option<First>,
        writes: impl FnOnce(&Judged) -> bool,
    ) -> Result<Self, Abstain> {
        let First { .. } = first.ok_or(Abstain::Again)?;
        let judged = judge(board)?;
        if judged.layout.stolen() != *projected {
            return Err(Abstain::Changed);
        }
        // Entières dans la table : la carte ne lit rien au-delà.
        let Plan { images, pages, .. } = judged.layout.plan;
        let whole = |surface: u32| {
            (u64::from(surface) / PAGE)
                .checked_add(pages.into())
                .is_some_and(|end| end <= ENTRIES)
        };
        images
            .into_iter()
            .all(whole)
            .then(|| Self {
                writes: writes(&judged),
                judged,
            })
            .ok_or(Abstain::Room)
    }

    /// Des écritures sont-elles possibles ?
    #[must_use]
    pub const fn writes(&self) -> bool {
        self.writes
    }

    /// La mémoire volée jugée : la seule à projeter pour [`Self::open`].
    #[must_use]
    pub const fn stolen(&self) -> Stolen {
        self.judged.layout.stolen()
    }

    /// L'empreinte de ce qui a été jugé : seul le pilote qui a compris la même
    /// chose peut recevoir les images.
    #[must_use]
    pub fn decision(&self) -> u64 {
        self.judged.decision()
    }

    /// Le tuyau dont l'adresse s'écrirait.
    #[must_use]
    pub const fn pipe(&self) -> Pipe {
        self.judged.firmware.pipe
    }

    /// Les deux images : la seule mémoire qu'un pilote reçoive. Ni la table,
    /// ni l'image du micrologiciel n'y sont.
    #[must_use]
    pub const fn images(&self) -> Lent {
        let layout = &self.judged.layout;
        Lent {
            base: layout.stolen().data.saturating_add(layout.image(0)),
            bytes: layout.lent(),
        }
    }

    /// La place à prouver libre pour que les écritures s'ouvrent.
    #[cfg(feature = "essai-repetition")]
    #[must_use]
    pub const fn place(&self, device: u16) -> Measured {
        Measured::of(device, &self.judged)
    }

    /// L'adresse graphique de l'image du micrologiciel, et la première entrée de table
    /// visée.
    #[cfg(feature = "essai-repetition")]
    pub(crate) const fn stage(&self) -> (Pipe, u32, u32) {
        let judged = &self.judged;
        (
            judged.firmware.pipe,
            judged.firmware.surface,
            judged.layout.plan.first,
        )
    }

    /// [`Self::open`] à blanc : pages pas prouvées libres comprises, puisque `board`
    /// n'écrit rien de la carte, et que son type ne le permet pas.
    #[cfg(feature = "essai-repetition")]
    pub fn rehearse<'k, C: Registers + Entries + Pixels + Clock + Journal>(
        &self,
        board: &mut Rehearsal<'_, C>,
        decision: u64,
        confined: impl FnOnce() -> bool,
        kept: &'k Kept,
    ) -> Option<(Tenure<'k>, Result<(), Doubt>)> {
        (decision == self.decision() && confined()).then(|| Tenure::begin(self.judged, board, kept))
    }

    /// Efface les deux images et pose leurs entrées de table, avant de prêter
    /// [`Self::images`] au pilote qui présente `decision`. `None`, rien n'est
    /// écrit : autre décision, pages pas prouvées libres, ou DMA pas confiné à
    /// cet instant. Avec un [`Doubt`], rien n'est à prêter, mais
    /// [`Tenure::tick`] a peut-être à rendre.
    pub fn open<'k>(
        &self,
        board: &mut (impl Registers + Surface + Memory + Clock + Journal),
        decision: u64,
        confined: impl FnOnce() -> bool,
        kept: &'k Kept,
    ) -> Option<(Tenure<'k>, Result<(), Doubt>)> {
        (self.writes && decision == self.decision() && confined())
            .then(|| Tenure::begin(self.judged, board, kept))
    }
}
