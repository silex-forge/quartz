//! Double tampon de l'image de balayage : deux ressources de l'hôte sur
//! les **mêmes pages** du client, l'une montrée, l'autre cachée.
//!
//! Une présentation copie les zones abîmées dans la ressource **cachée**
//! seulement, puis la montre (`SET_SCANOUT`) et l'affiche en entier ; le
//! lot finit sur une barrière, et le pilote ne répond qu'une fois la
//! barrière passée. La ressource montrée ne reçoit jamais de copie : la
//! sortie passe d'une image entière à la suivante, sans déchirure (avec
//! une seule ressource, chaque zone était copiée puis affichée tour à
//! tour, et l'hôte pouvait montrer une image à moitié refaite).
//!
//! La cachée a manqué la présentation précédente, faite dans l'autre :
//! ses zones lui sont copiées d'abord (le **retard**). Les pages étant
//! communes, aucune copie n'est faite par le processeur ; l'hôte tient
//! deux images.

use quartz_fb::{Damage, RawRect};

use crate::command::{Command, Rect};
use crate::display::Mode;
use crate::scanout::Scanout;

/// Commandes d'une présentation, au plus : une copie par zone gardée,
/// la bascule et l'affichage (après un lot qui n'a pas abouti : une
/// bascule de plus, une seule copie).
pub const FLIP_COMMANDS: usize = Damage::MAX_RECTS + 2;

/// L'image de balayage en deux ressources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flip {
    images: [Scanout; 2],
    /// Rang de la montrée dans `images`.
    shown: usize,
    /// Les zones que la cachée n'a pas reçues.
    behind: Damage,
    /// Présentations qui recopient encore toute l'image, après un lot
    /// qui n'a pas abouti.
    whole: u8,
    /// Vrai après un lot qui n'a pas abouti : on ne sait pas laquelle
    /// l'hôte montre, la présentation suivante remontre d'abord `shown`.
    unsure: bool,
}

impl Flip {
    /// L'image en définition `mode`, sur les ressources `first` (montrée
    /// d'abord) et `second`, distinctes et non nulles.
    #[must_use]
    pub fn new(first: u32, second: u32, mode: Mode) -> Option<Self> {
        if first == second {
            return None;
        }
        let (a, b) = (Scanout::new(first, mode)?, Scanout::new(second, mode)?);
        Some(Self {
            images: [a, b],
            shown: 0,
            behind: a.damage()?,
            whole: 0,
            unsure: false,
        })
    }

    /// L'image montrée.
    #[must_use]
    pub fn shown(&self) -> Scanout {
        self.image(self.shown)
    }

    fn image(&self, rank: usize) -> Scanout {
        let [a, b] = self.images;
        if rank == 0 { a } else { b }
    }

    const fn hidden_rank(&self) -> usize {
        if self.shown == 0 { 1 } else { 0 }
    }

    /// Pages des ressources (les mêmes pour les deux).
    #[must_use]
    pub fn pages(&self) -> u64 {
        self.shown().pages()
    }

    /// Zones vides pour cette image.
    #[must_use]
    pub fn damage(&self) -> Option<Damage> {
        self.shown().damage()
    }

    /// La mise en place, pages en `entries` entrées : créer les deux
    /// ressources, leur donner les mêmes pages, copier toute l'image dans
    /// les deux, montrer la première (aucune copie après), l'afficher.
    #[must_use]
    pub fn setup(&self, scanout: u32, entries: u32) -> [Command; 8] {
        let [a, b] = self.images;
        let full = a.full();
        [
            a.create(),
            Command::Attach {
                id: a.id(),
                entries,
            },
            b.create(),
            Command::Attach {
                id: b.id(),
                entries,
            },
            Command::Transfer {
                id: a.id(),
                rect: full,
                offset: 0,
            },
            Command::Transfer {
                id: b.id(),
                rect: full,
                offset: 0,
            },
            a.show(scanout),
            Command::Flush {
                id: a.id(),
                rect: full,
            },
        ]
    }

    /// Ce qui défait l'image : éteindre la sortie, reprendre les pages et
    /// détruire les deux ressources.
    #[must_use]
    pub fn teardown(&self, scanout: u32) -> [Command; 5] {
        let [a, b] = self.images;
        [
            Command::SetScanout {
                scanout,
                id: 0,
                rect: Rect::default(),
            },
            Command::Detach { id: a.id() },
            Command::Unref { id: a.id() },
            Command::Detach { id: b.id() },
            Command::Unref { id: b.id() },
        ]
    }

    /// Présente `zones` sur la sortie `scanout` : écrit dans `out` les
    /// copies vers la cachée (son retard et ces zones, fusionnés au-delà de
    /// seize), la bascule et l'affichage ; rend leur nombre. La cachée
    /// devient la montrée, et l'autre prend ces zones pour retard. Sans
    /// zone, rien n'est écrit ni basculé.
    pub fn present(
        &mut self,
        zones: &Damage,
        scanout: u32,
        out: &mut [Command; FLIP_COMMANDS],
    ) -> usize {
        if zones.is_empty() {
            return 0;
        }
        let hidden = self.image(self.hidden_rank());
        let mut copies = self.behind;
        if self.whole > 0 {
            self.whole = self.whole.saturating_sub(1);
            copies.add_all();
        }
        for zone in zones.rects() {
            copies.add(RawRect {
                x0: i32::try_from(zone.x0()).unwrap_or(i32::MAX),
                y0: i32::try_from(zone.y0()).unwrap_or(i32::MAX),
                x1: i32::try_from(zone.x1()).unwrap_or(i32::MAX),
                y1: i32::try_from(zone.y1()).unwrap_or(i32::MAX),
            });
        }
        let mut count = 0_usize;
        let mut put = |command: Command| {
            if let Some(slot) = out.get_mut(count) {
                *slot = command;
                count = count.saturating_add(1);
            }
        };
        if self.unsure {
            // Ce que l'hôte montre redevient sûr avant toute copie : la
            // montrée tient la dernière image entière qu'il a affichée.
            self.unsure = false;
            put(self.shown().show(scanout));
        }
        for zone in copies.rects() {
            put(hidden.transfer(zone));
        }
        put(hidden.show(scanout));
        put(Command::Flush {
            id: hidden.id(),
            rect: hidden.full(),
        });
        self.shown = self.hidden_rank();
        self.behind = *zones;
        count
    }

    /// Le lot de la dernière présentation n'a pas abouti : on ne sait
    /// plus ce que tient la cachée, ni laquelle l'hôte montre. La bascule
    /// est défaite ; la présentation suivante remontre d'abord la montrée
    /// (elle tient l'image d'avant, entière), et les deux suivantes
    /// recopient toute l'image, une fois dans chacune. Aucune copie ne
    /// touche jamais la ressource que l'hôte montre.
    pub const fn forget(&mut self) {
        self.shown = self.hidden_rank();
        self.whole = 2;
        self.unsure = true;
    }
}
