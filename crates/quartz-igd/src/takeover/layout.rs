//! La place de tout ce qu'une reprise écrit.
//!
//! En mémoire volée : nos images juste après celle du micrologiciel, qui
//! reste intacte ; en haut, à une place qui ne dépend que de la mémoire
//! volée, la table telle qu'elle était et la fiche. Dans la table globale :
//! les entrées de [`Plan`].

use crate::{Abstain, Firmware, PAGE, Plan, SAVED_PAGES, Stolen};

/// L'image du micrologiciel, retrouvée par la table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Home {
    /// Son décalage dans la mémoire volée.
    pub offset: u64,
    /// Sa première entrée de table, modèle des nôtres.
    pub like: u64,
}

/// Retrouve l'image du micrologiciel : **chaque** entrée, lue par `read`,
/// doit suivre la précédente, dans la mémoire volée.
///
/// # Errors
///
/// [`Abstain::HomeUnknown`].
pub fn home(
    firmware: &Firmware,
    stolen: &Stolen,
    mut read: impl FnMut(u32) -> u64,
) -> Result<Home, Abstain> {
    let pages = u64::from(firmware.stride)
        .saturating_mul(u64::from(firmware.height))
        .div_ceil(PAGE);
    let first = firmware.surface >> 12;
    let like = read(first);
    let offset = stolen.locate(like).ok_or(Abstain::HomeUnknown)?;
    for (page, index) in (0..pages).zip(first..) {
        let expected = offset
            .checked_add(page.saturating_mul(PAGE))
            .and_then(|at| stolen.entry(like, at));
        if expected != Some(read(index)) {
            return Err(Abstain::HomeUnknown);
        }
    }
    Ok(Home { offset, like })
}

/// La place de tout. Elle se recalcule des seuls registres, de la table et
/// de l'adresse de l'image du micrologiciel : la fiche n'en dit rien, elle
/// ne peut donc pas mentir dessus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// Les entrées de table et l'adresse graphique de nos images.
    pub plan: Plan,
    /// L'image du micrologiciel.
    pub home: Home,
    /// Décalage de la table d'avant, gardée.
    pub saved: u64,
    /// Décalage de la fiche.
    pub record: u64,
    stolen: Stolen,
}

/// Décalage de la fiche dans la mémoire volée : sa dernière page utilisable.
pub(super) fn record_at(stolen: &Stolen) -> Option<u64> {
    stolen.bytes.checked_sub(PAGE)
}

impl Layout {
    /// Place deux images de la taille de celle du micrologiciel.
    ///
    /// # Errors
    ///
    /// [`Abstain::Room`].
    pub fn new(firmware: &Firmware, stolen: &Stolen, home: &Home) -> Result<Self, Abstain> {
        let plan = Plan::new(firmware, stolen)?;
        let place = || {
            let record = record_at(stolen)?;
            let saved = record.checked_sub(SAVED_PAGES.checked_mul(PAGE)?)?;
            let held = u64::from(plan.pages).checked_mul(PAGE)?.checked_mul(3)?;
            (home.offset.checked_add(held)? <= saved).then_some((saved, record))
        };
        let (saved, record) = place().ok_or(Abstain::Room)?;
        Ok(Self {
            plan,
            home: *home,
            saved,
            record,
            stolen: *stolen,
        })
    }

    /// La mémoire volée où tout est rangé.
    pub(super) const fn stolen(&self) -> Stolen {
        self.stolen
    }

    /// Octets d'une image, en pages entières.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        (self.plan.pages as u64).saturating_mul(PAGE)
    }

    /// Décalage, dans la mémoire volée, de notre image de rang `rank`.
    #[must_use]
    pub const fn image(&self, rank: u32) -> u64 {
        self.home
            .offset
            .saturating_add(self.bytes().saturating_mul((rank as u64).saturating_add(1)))
    }

    /// Décalage de l'entrée gardée de rang `rank`.
    #[must_use]
    pub const fn kept(&self, rank: u32) -> u64 {
        self.saved.saturating_add((rank as u64).saturating_mul(8))
    }

    /// Indice, dans la table, de l'entrée de rang `rank`.
    #[must_use]
    pub const fn index(&self, rank: u32) -> u32 {
        self.plan.first.saturating_add(rank)
    }

    /// Ce que notre entrée de rang `rank` doit dire : la page de l'image
    /// qui est là, ou, dans une garde, la première ou la dernière d'une
    /// image voisine. `None` : hors de notre plage.
    #[must_use]
    pub fn entry(&self, rank: u32) -> Option<u64> {
        if rank >= self.plan.count {
            return None;
        }
        let at = self.index(rank);
        let [one, two] = self.plan.images.map(|surface| surface >> 12);
        let (start, image) = if at < two { (one, 0) } else { (two, 1) };
        let page = at
            .saturating_sub(start)
            .min(self.plan.pages.saturating_sub(1));
        let offset = self
            .image(image)
            .checked_add(u64::from(page).checked_mul(PAGE)?)?;
        self.stolen.entry(self.home.like, offset)
    }
}
