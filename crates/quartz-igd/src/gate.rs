//! Ce que le gestionnaire de périphériques accepte d'un pilote qui
//! reprendrait l'écran. **Les garanties sont ici, pas dans la conduite du
//! pilote** : le gestionnaire n'exécute que ce que cette porte rend, et la
//! carte simulée des essais emploie la même.

use crate::{Abstain, PAGE, Pipe, Plan, Registers, Stolen, examine, stolen};

/// Les pages de mémoire volée où une image se dessinerait sont-elles
/// prouvées libres de tout autre usage ? Tant que non, la porte refuse toute
/// écriture : table d'adresses, mémoire volée, adresse montrée.
///
/// **Ne passer à vrai que dans un commit à part, relu pour lui seul**, après
/// le relevé de `MTL_GSCPSMI_BASEADDR` sur la machine et sa comparaison avec
/// la place des images (`docs/design/dettes.md`, D8).
pub const PAGES_PROVEN_FREE: bool = false;

/// Octets de la table d'adresses.
const TABLE_BYTES: u64 = 8 << 20;

/// Ce qu'un pilote demande à tenir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// La table d'adresses, en lecture.
    TableToRead,
    /// La table d'adresses, en écriture.
    Table,
    /// La mémoire volée, en écriture.
    Memory,
}

/// Une plage physique à confier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lent {
    /// Son adresse.
    pub base: u64,
    /// Ses octets.
    pub bytes: u64,
    /// Confiée en écriture.
    pub writable: bool,
}

/// Une carte jugée à sa réclamation, et ce qu'elle laisse demander.
#[derive(Debug, Clone, Copy)]
pub struct Gate {
    stolen: Stolen,
    pipe: Pipe,
    /// L'image du micrologiciel.
    home: u32,
    /// La seule autre image qui se montre, calculée ici par [`Plan`].
    image: u32,
    writes: bool,
}

impl Gate {
    /// Juge la carte, écran du micrologiciel allumé.
    ///
    /// # Errors
    ///
    /// L'écran, la mémoire volée ou la place ne sont pas ce que l'on
    /// comprend.
    pub fn find(card: &mut impl Registers) -> Result<Self, Abstain> {
        Self::judged(card, PAGES_PROVEN_FREE)
    }

    /// La même, pages supposées libres : pour la carte simulée.
    ///
    /// # Errors
    ///
    /// Comme [`Self::find`].
    #[cfg(feature = "simulation")]
    pub fn supposing_free(card: &mut impl Registers) -> Result<Self, Abstain> {
        Self::judged(card, true)
    }

    fn judged(card: &mut impl Registers, writes: bool) -> Result<Self, Abstain> {
        let stolen = stolen(card)?;
        let firmware = examine(card)?;
        let plan = Plan::new(&firmware, &stolen)?;
        let [image, _] = plan.images;
        // Entières dans la table : la carte ne lit rien au-delà.
        let end = |surface: u32| (u64::from(surface) / PAGE).checked_add(plan.pages.into());
        let whole = |surface| end(surface).is_some_and(|end| end <= TABLE_BYTES / 8);
        if !whole(firmware.surface) || !whole(image) {
            return Err(Abstain::HomeUnknown);
        }
        Ok(Self {
            stolen,
            pipe: firmware.pipe,
            home: firmware.surface,
            image,
            writes,
        })
    }

    /// Octets de mémoire volée.
    #[must_use]
    pub const fn stolen_bytes(&self) -> u64 {
        self.stolen.bytes
    }

    /// Le tuyau allumé.
    #[must_use]
    pub const fn pipe(&self) -> Pipe {
        self.pipe
    }

    /// Des écritures sont-elles possibles ?
    #[must_use]
    pub const fn writes(&self) -> bool {
        self.writes
    }

    /// La plage à confier pour `part` ; `None` : refusé. `confined` relit
    /// l'état de l'IOMMU, au moment de confier.
    pub fn lend(&self, part: Part, confined: impl FnOnce() -> bool) -> Option<Lent> {
        let writable = part != Part::TableToRead;
        let (base, bytes) = match part {
            Part::TableToRead | Part::Table => (self.stolen.table, TABLE_BYTES),
            Part::Memory => (self.stolen.data, self.stolen.bytes),
        };
        (!writable || self.writes && confined()).then_some(Lent {
            base,
            bytes,
            writable,
        })
    }

    /// L'adresse `surface` peut-elle être écrite pour le tuyau `pipe` ? Le
    /// retour à l'image du micrologiciel ne dépend jamais de `confined`.
    pub fn shows(&self, pipe: u8, surface: u32, confined: impl FnOnce() -> bool) -> bool {
        self.writes
            && pipe == self.pipe as u8
            && (surface == self.home || surface == self.image && confined())
    }
}
