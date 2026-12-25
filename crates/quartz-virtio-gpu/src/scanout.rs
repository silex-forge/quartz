//! L'image de balayage : une ressource 2D au format de Jaspe
//! (`0xFFRRGGBB`, pas = largeur × 4), ses pages, et ce qu'une
//! présentation envoie au périphérique — les seules zones abîmées.

use quartz_fb::{Damage, Geometry, RawFormat, RawMode, Rect as Zone};

use crate::command::{Command, FORMAT_B8G8R8X8, Rect};
use crate::display::Mode;

/// Taille d'une page.
pub const PAGE: u64 = 4096;
/// [`PAGE`], en `u32`.
const PAGE_U32: u32 = 4096;
/// Côté du curseur : 64 pixels, la seule taille que le périphérique prend.
pub const CURSOR_SIDE: u32 = 64;

/// Une image de balayage : ressource `id`, définition `mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scanout {
    id: u32,
    mode: Mode,
}

impl Scanout {
    /// L'image de la ressource `id` (non nulle) en définition `mode`.
    #[must_use]
    pub const fn new(id: u32, mode: Mode) -> Option<Self> {
        if id == 0 {
            None
        } else {
            Some(Self { id, mode })
        }
    }

    /// Identifiant de la ressource.
    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }

    /// Définition.
    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// Pas : octets d'une ligne.
    #[must_use]
    pub const fn stride(&self) -> u32 {
        self.mode.width().saturating_mul(4)
    }

    /// Octets de l'image.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        (self.stride() as u64).saturating_mul(self.mode.height() as u64)
    }

    /// Pages de l'image.
    #[must_use]
    pub const fn pages(&self) -> u64 {
        self.bytes().div_ceil(PAGE)
    }

    /// Géométrie de l'image, vue comme un tampon d'écran BGRX : celle qui
    /// borne les zones abîmées.
    #[must_use]
    pub fn geometry(&self) -> Option<Geometry> {
        Geometry::new(&RawMode {
            width: self.mode.width(),
            height: self.mode.height(),
            stride: self.stride(),
            bytes: self.bytes(),
            format: RawFormat::Bgrx,
        })
        .ok()
    }

    /// Toute l'image.
    #[must_use]
    pub const fn full(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: self.mode.width(),
            height: self.mode.height(),
        }
    }

    /// La commande qui crée la ressource.
    #[must_use]
    pub const fn create(&self) -> Command {
        Command::Create {
            id: self.id,
            format: FORMAT_B8G8R8X8,
            width: self.mode.width(),
            height: self.mode.height(),
        }
    }

    /// La commande qui montre l'image sur la sortie `scanout`.
    #[must_use]
    pub const fn show(&self, scanout: u32) -> Command {
        Command::SetScanout {
            scanout,
            id: self.id,
            rect: self.full(),
        }
    }

    /// Les deux commandes qui présentent la zone `zone` (rognée par
    /// [`Damage`]) : copie des seules lignes de la zone, puis affichage.
    #[must_use]
    pub fn present(&self, zone: &Zone) -> [Command; 2] {
        [
            self.transfer(zone),
            Command::Flush {
                id: self.id,
                rect: card_rect(zone),
            },
        ]
    }

    /// La copie des seules lignes de la zone `zone` vers la ressource.
    #[must_use]
    pub fn transfer(&self, zone: &Zone) -> Command {
        let rect = card_rect(zone);
        let offset = u64::from(zone.y0())
            .saturating_mul(u64::from(self.stride()))
            .saturating_add(u64::from(zone.x0()).saturating_mul(4));
        Command::Transfer {
            id: self.id,
            rect,
            offset,
        }
    }

    /// Zones vides pour cette image.
    #[must_use]
    pub fn damage(&self) -> Option<Damage> {
        self.geometry().map(|geometry| Damage::new(&geometry))
    }
}

/// Le rectangle de la carte pour une zone.
#[must_use]
pub const fn card_rect(zone: &Zone) -> Rect {
    Rect {
        x: zone.x0(),
        y: zone.y0(),
        width: zone.x1().saturating_sub(zone.x0()),
        height: zone.y1().saturating_sub(zone.y0()),
    }
}

/// Une entrée de la liste des pages : adresse, octets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// Adresse physique du début.
    pub address: u64,
    /// Octets, multiple de [`PAGE`].
    pub length: u32,
}

/// Regroupe des pages données dans l'ordre en suites contiguës : une
/// entrée par suite, de 4 Gio moins une page au plus.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Runs {
    current: Option<Run>,
}

impl Runs {
    /// Rien encore.
    #[must_use]
    pub const fn new() -> Self {
        Self { current: None }
    }

    /// Ajoute la page d'adresse `page` (alignée) ; rend la suite qu'elle
    /// termine, s'il y en a une.
    #[must_use]
    pub fn push(&mut self, page: u64) -> Option<Run> {
        if let Some(run) = self.current.as_mut() {
            let end = run.address.checked_add(u64::from(run.length));
            let longer = run.length.checked_add(PAGE_U32);
            if let (Some(end), Some(longer)) = (end, longer)
                && end == page
            {
                run.length = longer;
                return None;
            }
        }
        self.current.replace(Run {
            address: page,
            length: PAGE_U32,
        })
    }

    /// La dernière suite.
    #[must_use]
    pub const fn finish(self) -> Option<Run> {
        self.current
    }
}
