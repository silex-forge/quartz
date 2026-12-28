//! Ce qu'un pilote qui basculerait ferait de la carte : où, dans la table
//! d'adresses, il rangerait deux images à lui. Un calcul, rien d'autre :
//! la table elle-même n'est ni lue ni écrite.
//!
//! Loin des entrées que l'affichage lit, avec de part et d'autre de chaque
//! image une garde, car il lit en avance.

use crate::{Abstain, Firmware, PAGE, Stolen};

/// Pages de garde de part et d'autre d'une image (`vtd_guard` d'i915 pour
/// cette génération).
pub const GUARD_PAGES: u64 = 168;
/// Entrées de table visées, au plus : ce que le pilote garde de la table
/// d'avant, dans sa propre mémoire.
pub const ENTRIES_MAX: u64 = 32_768;
/// Alignement d'une image dans la table, en pages : 256 Kio.
const ALIGN: u64 = 64;
/// Première page de table où l'on se placerait, si l'image du
/// micrologiciel n'est pas là.
const LOW: u64 = 256;

/// Les entrées de table visées, et l'adresse graphique des deux images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// Première entrée visée.
    pub first: u32,
    /// Nombre d'entrées, gardes comprises.
    pub count: u32,
    /// Adresse graphique des deux images.
    pub images: [u32; 2],
    /// Pages d'une image.
    pub pages: u32,
}

impl Plan {
    /// Place deux images de la taille de celle du micrologiciel.
    ///
    /// La place en mémoire volée est comptée au plus juste (l'image du
    /// micrologiciel et les deux autres) : où
    /// l'image du micrologiciel s'y trouve, seule la table d'adresses le
    /// dirait.
    ///
    /// # Errors
    ///
    /// [`Abstain::Room`].
    pub fn new(firmware: &Firmware, stolen: &Stolen) -> Result<Self, Abstain> {
        Self::place(firmware, stolen).ok_or(Abstain::Room)
    }

    fn place(firmware: &Firmware, stolen: &Stolen) -> Option<Self> {
        let pages = u64::from(firmware.stride)
            .checked_mul(u64::from(firmware.height))?
            .div_ceil(PAGE);
        let held = pages.checked_mul(3)?;
        if pages == 0 || held.checked_mul(PAGE)? > stolen.bytes {
            return None;
        }
        // Depuis le début de notre plage : garde, image, garde, image,
        // garde.
        let lead = GUARD_PAGES.checked_next_multiple_of(ALIGN)?;
        let next = lead
            .checked_add(pages)?
            .checked_add(GUARD_PAGES)?
            .checked_next_multiple_of(ALIGN)?;
        let count = next.checked_add(pages)?.checked_add(GUARD_PAGES)?;
        if count > ENTRIES_MAX {
            return None;
        }
        // Sous l'image du micrologiciel, sinon au-dessus : elle est alors
        // elle-même en bas, et avec 32 768 entrées au plus on finit toujours
        // très en dessous de 4 Gio (essai de `tests/plan.rs`).
        let theirs = u64::from(firmware.surface) / PAGE;
        let below = LOW.checked_add(count)?.checked_add(GUARD_PAGES)? <= theirs;
        let first = if below {
            LOW
        } else {
            theirs
                .checked_add(pages)?
                .checked_add(GUARD_PAGES)?
                .checked_next_multiple_of(ALIGN)?
        };
        let image = |lead: u64| u32::try_from(first.checked_add(lead)?.checked_mul(PAGE)?).ok();
        Some(Self {
            first: u32::try_from(first).ok()?,
            count: u32::try_from(count).ok()?,
            images: [image(lead)?, image(next)?],
            pages: u32::try_from(pages).ok()?,
        })
    }

    /// Octets des deux images, en pages entières.
    #[must_use]
    pub const fn lent(&self) -> u64 {
        (self.pages as u64).saturating_mul(2).saturating_mul(PAGE)
    }
}
