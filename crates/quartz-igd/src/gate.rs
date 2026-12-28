//! Ce que le gestionnaire de périphériques accepte d'un pilote qui
//! reprendrait l'écran. **Les garanties sont ici, pas dans la conduite du
//! pilote** : le gestionnaire n'exécute que ce que cette porte rend, et la
//! carte simulée des essais emploie la même.

use crate::takeover::{
    Doubt, Entries, First, Journal, Judged, Kept, Memory, Surface, Tenure, decision, judge,
};
use crate::{Abstain, Clock, PAGE, Pipe, Plan, Registers, Stolen};

/// Les pages de mémoire volée où une image se dessinerait sont-elles
/// prouvées libres de tout autre usage ? Tant que non, la porte refuse toute
/// écriture : table d'adresses, mémoire volée, adresse montrée.
///
/// **Ne passer à vrai que dans un commit à part, relu pour lui seul**, après
/// le relevé de `MTL_GSCPSMI_BASEADDR` sur la machine et sa comparaison avec
/// la place des images (`docs/design/dettes.md`, D8).
pub const PAGES_PROVEN_FREE: bool = false;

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
    /// # Errors
    ///
    /// [`Abstain::Again`] ; ou l'écran, la mémoire volée, la table ou la place
    /// ne sont pas ce que l'on comprend.
    pub fn find(
        board: &mut (impl Registers + Entries),
        projected: &Stolen,
        first: Option<First>,
    ) -> Result<Self, Abstain> {
        Self::judged(board, projected, first, PAGES_PROVEN_FREE)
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
        Self::judged(board, projected, first, true)
    }

    fn judged(
        board: &mut (impl Registers + Entries),
        projected: &Stolen,
        first: Option<First>,
        writes: bool,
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
            .then_some(Self { judged, writes })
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
        decision(&self.judged.firmware, &self.stolen())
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
