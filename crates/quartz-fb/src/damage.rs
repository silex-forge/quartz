//! Zones abîmées : les rectangles à présenter, rognés à l'écran et bornés
//! en nombre.

use crate::Geometry;

/// Rectangle demandé `[x0, x1) × [y0, y1)`, non vérifié : il vient d'un
/// client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawRect {
    /// Bord gauche, compris.
    pub x0: i32,
    /// Bord haut, compris.
    pub y0: i32,
    /// Bord droit, exclu.
    pub x1: i32,
    /// Bord bas, exclu.
    pub y1: i32,
}

/// Rectangle vérifié : non vide, tout entier dans l'écran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl Rect {
    const EMPTY: Self = Self {
        x0: 0,
        y0: 0,
        x1: 0,
        y1: 0,
    };

    /// Bord gauche, compris.
    #[must_use]
    pub const fn x0(&self) -> u32 {
        self.x0
    }

    /// Bord haut, compris.
    #[must_use]
    pub const fn y0(&self) -> u32 {
        self.y0
    }

    /// Bord droit, exclu.
    #[must_use]
    pub const fn x1(&self) -> u32 {
        self.x1
    }

    /// Bord bas, exclu.
    #[must_use]
    pub const fn y1(&self) -> u32 {
        self.y1
    }

    /// Nombre de pixels.
    const fn area(&self) -> u64 {
        (self.x1.saturating_sub(self.x0) as u64)
            .saturating_mul(self.y1.saturating_sub(self.y0) as u64)
    }

    /// `self` couvre-t-il `other` ?
    const fn covers(&self, other: &Self) -> bool {
        self.x0 <= other.x0 && self.y0 <= other.y0 && other.x1 <= self.x1 && other.y1 <= self.y1
    }

    /// Plus petit rectangle qui couvre les deux.
    fn union(&self, other: &Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    /// Pixels que la fusion avec `other` ferait présenter en trop.
    fn waste(&self, other: &Self) -> u64 {
        self.union(other)
            .area()
            .saturating_sub(self.area())
            .saturating_sub(other.area())
    }
}

/// Borne une coordonnée demandée à `0..=limit`.
fn fit(value: i32, limit: u32) -> u32 {
    u32::try_from(value).map_or(0, |value| value.min(limit))
}

/// Zones à présenter : au plus [`Damage::MAX_RECTS`] rectangles.
///
/// Garanties : tout pixel de l'écran demandé reste couvert ; chaque
/// rectangle gardé est non vide et dans l'écran ; la fusion ne sort pas de
/// l'enveloppe des demandes. La couverture peut être plus large que la
/// demande : on présente alors un peu trop, jamais trop peu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damage {
    rects: [Rect; Self::MAX_RECTS],
    len: usize,
    width: u32,
    height: u32,
}

impl Damage {
    /// Plus grand nombre de rectangles gardés (celui des régions de
    /// Jaspe).
    pub const MAX_RECTS: usize = 16;

    /// Aucune zone, pour un écran de géométrie `geometry`.
    #[must_use]
    pub const fn new(geometry: &Geometry) -> Self {
        Self {
            rects: [Rect::EMPTY; Self::MAX_RECTS],
            len: 0,
            width: geometry.width(),
            height: geometry.height(),
        }
    }

    /// Rectangles gardés.
    #[must_use]
    pub fn rects(&self) -> &[Rect] {
        self.rects.get(..self.len).unwrap_or(&[])
    }

    /// Aucune zone ?
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Somme des aires gardées (les recouvrements comptent deux fois).
    #[must_use]
    pub fn pixels(&self) -> u64 {
        self.rects()
            .iter()
            .fold(0, |sum, rect| sum.saturating_add(rect.area()))
    }

    /// Oublie toutes les zones.
    pub const fn clear(&mut self) {
        self.len = 0;
    }

    /// L'écran entier.
    pub fn add_all(&mut self) {
        self.len = 0;
        self.push(Rect {
            x0: 0,
            y0: 0,
            x1: self.width,
            y1: self.height,
        });
    }

    /// Ajoute un rectangle demandé : rogné à l'écran, ignoré s'il est vide
    /// ou déjà couvert, fusionné si la place manque.
    pub fn add(&mut self, raw: RawRect) {
        let rect = Rect {
            x0: fit(raw.x0, self.width),
            y0: fit(raw.y0, self.height),
            x1: fit(raw.x1, self.width),
            y1: fit(raw.y1, self.height),
        };
        if rect.x0 >= rect.x1 || rect.y0 >= rect.y1 {
            return;
        }
        if self.rects().iter().any(|kept| kept.covers(&rect)) {
            return;
        }
        // Les rectangles que le nouveau couvre n'ont plus lieu d'être.
        let mut kept = 0;
        for index in 0..self.len {
            let Some(&current) = self.rects.get(index) else {
                break;
            };
            if !rect.covers(&current) {
                if let Some(slot) = self.rects.get_mut(kept) {
                    *slot = current;
                }
                kept = kept.saturating_add(1);
            }
        }
        self.len = kept;
        self.push(rect);
    }

    /// Garde `rect` ; s'il n'y a plus de place, le fusionne avec le
    /// rectangle qui fait présenter le moins de pixels en trop.
    fn push(&mut self, rect: Rect) {
        if let Some(slot) = self.rects.get_mut(self.len) {
            *slot = rect;
            self.len = self.len.saturating_add(1);
            return;
        }
        let mut best: Option<&mut Rect> = None;
        let mut least = u64::MAX;
        for kept in &mut self.rects {
            let waste = kept.waste(&rect);
            if best.is_none() || waste < least {
                least = waste;
                best = Some(kept);
            }
        }
        if let Some(kept) = best {
            *kept = kept.union(&rect);
        }
    }
}
