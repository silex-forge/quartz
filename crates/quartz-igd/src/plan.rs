//! Où ranger deux images à nous.
//!
//! En mémoire volée : juste après l'image du micrologiciel, qui reste
//! intacte et réaffichable. En haut, à une place qui ne dépend que de la
//! mémoire volée, la table telle qu'elle était et la fiche de reprise : un
//! pilote relancé les retrouve sans rien savoir.
//!
//! Dans la table globale : loin des entrées que l'affichage lit, avec de
//! part et d'autre de chaque image une garde, car il lit en avance.

use crate::{Abstain, Firmware, PAGE, Stolen};

/// Pages de garde de part et d'autre d'une image (`vtd_guard` d'i915 pour
/// cette génération).
pub const GUARD_PAGES: u64 = 168;
/// Pages où se garde la table d'avant : 32 768 entrées.
pub const SAVED_PAGES: u64 = 64;
/// Alignement d'une image dans la table, en pages : 256 Kio.
const ALIGN: u64 = 64;
/// Première page de table où l'on se place, si l'image du micrologiciel
/// n'est pas là.
const LOW: u64 = 256;

/// L'image du micrologiciel, retrouvée par la table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Home {
    /// Son décalage dans la mémoire volée.
    pub offset: u64,
    /// Sa première entrée de table, modèle des nôtres.
    pub like: u64,
}

/// Pages de l'image d'un écran.
fn pages(firmware: &Firmware) -> u64 {
    u64::from(firmware.stride)
        .saturating_mul(u64::from(firmware.height))
        .div_ceil(PAGE)
}

/// Retrouve l'image du micrologiciel : chaque entrée, lue par `read`, doit
/// suivre la précédente, dans la mémoire volée.
///
/// # Errors
///
/// [`Abstain::HomeUnknown`].
pub fn home(
    firmware: &Firmware,
    stolen: &Stolen,
    mut read: impl FnMut(u32) -> u64,
) -> Result<Home, Abstain> {
    let first = firmware.surface >> 12;
    let like = read(first);
    let offset = stolen.locate(like).ok_or(Abstain::HomeUnknown)?;
    for (page, index) in (0..pages(firmware)).zip(first..) {
        let expected = offset
            .checked_add(page.saturating_mul(PAGE))
            .and_then(|at| stolen.entry(like, at));
        if expected != Some(read(index)) {
            return Err(Abstain::HomeUnknown);
        }
    }
    Ok(Home { offset, like })
}

/// Une image à nous.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Image {
    /// Son adresse graphique, celle qu'on montre.
    pub surface: u32,
    /// Son décalage dans la mémoire volée.
    pub offset: u64,
}

/// La place de tout ce que le pilote pose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// Nos deux images.
    pub images: [Image; 2],
    /// Première entrée de table que l'on écrit.
    pub first: u32,
    /// Nombre d'entrées, gardes comprises.
    pub count: u32,
    /// Décalage de la table d'avant, gardée.
    pub saved: u64,
    /// Décalage de la fiche de reprise.
    pub record: u64,
    /// Pages d'une image.
    pages: u64,
    like: u64,
}

/// Décalages, dans la mémoire volée, de la table gardée et de la fiche.
pub(crate) fn top(stolen: &Stolen) -> Option<(u64, u64)> {
    let record = stolen.bytes.checked_sub(PAGE)?;
    Some((record.checked_sub(SAVED_PAGES.wrapping_mul(PAGE))?, record))
}

impl Plan {
    /// Place deux images de la taille de celle du micrologiciel.
    ///
    /// # Errors
    ///
    /// [`Abstain::Room`].
    pub fn new(firmware: &Firmware, stolen: &Stolen, home: &Home) -> Result<Self, Abstain> {
        Self::place(firmware, stolen, home).ok_or(Abstain::Room)
    }

    fn place(firmware: &Firmware, stolen: &Stolen, home: &Home) -> Option<Self> {
        let pages = pages(firmware);
        let bytes = pages.checked_mul(PAGE)?;
        let (saved, record) = top(stolen)?;
        let one = home.offset.checked_add(bytes)?;
        let two = one.checked_add(bytes)?;
        if pages == 0 || two.checked_add(bytes)? > saved {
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
        if count.checked_mul(8)? > SAVED_PAGES.checked_mul(PAGE)? {
            return None;
        }
        // Sous l'image du micrologiciel, sinon au-dessus : elle est alors
        // elle-même en bas, et avec 32 768 entrées au plus on finit toujours
        // très en dessous de 4 Gio et du haut de la table, que le
        // microcontrôleur de la carte se réserve (essai de `tests/plan.rs`).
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
        let image = |lead: u64, offset: u64| {
            let surface = first.checked_add(lead)?.checked_mul(PAGE)?;
            Some(Image {
                surface: u32::try_from(surface).ok()?,
                offset,
            })
        };
        Some(Self {
            images: [image(lead, one)?, image(next, two)?],
            first: u32::try_from(first).ok()?,
            count: u32::try_from(count).ok()?,
            saved,
            record,
            pages,
            like: home.like,
        })
    }

    /// L'entrée de rang `rank` de notre plage : la page de l'image qui est
    /// là, ou, dans une garde, la première ou la dernière d'une image
    /// voisine.
    #[must_use]
    pub fn entry(&self, stolen: &Stolen, rank: u32) -> Option<u64> {
        if rank >= self.count {
            return None;
        }
        let at = u64::from(self.first).checked_add(u64::from(rank))?;
        let [one, two] = self.images;
        let start = |image: Image| u64::from(image.surface) / PAGE;
        let image = if at < start(two) { one } else { two };
        let page = at
            .saturating_sub(start(image))
            .min(self.pages.saturating_sub(1));
        stolen.entry(
            self.like,
            image.offset.checked_add(page.checked_mul(PAGE)?)?,
        )
    }
}
