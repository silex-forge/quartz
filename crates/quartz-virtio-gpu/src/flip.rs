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
//!
//! Une image du moteur de rendu se présente de même ([`Flip::present_blob`]) :
//! les zones viennent de son blob, copiées par la carte (`blit`), au lieu
//! des pages du client. Au changement d'origine, dans un sens ou dans
//! l'autre, chaque ressource est recopiée en entier une fois.

use quartz_fb::{Damage, RawRect};

use crate::accel;
use crate::blit::{self, COPIES_BYTES};
use crate::command::{Command, Rect};
use crate::display::Mode;
use crate::scanout::Scanout;

/// Commandes d'une présentation, au plus : une copie par zone gardée,
/// la bascule et l'affichage (après un lot qui n'a pas abouti : une
/// bascule de plus, une seule copie).
pub const FLIP_COMMANDS: usize = Damage::MAX_RECTS + 2;

/// Les commandes d'une présentation, en cours d'écriture.
struct Batch<'a> {
    out: &'a mut [Command; FLIP_COMMANDS],
    count: usize,
}

impl Batch<'_> {
    fn put(&mut self, command: Command) {
        if let Some(slot) = self.out.get_mut(self.count) {
            *slot = command;
            self.count = self.count.saturating_add(1);
        }
    }
}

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
    /// D'où viennent les pixels : les pages du client, ou un blob.
    blob: bool,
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
            blob: false,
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
        let (hidden, copies) = self.turn(zones, false);
        let mut batch = Batch { out, count: 0 };
        self.settle(scanout, &mut batch);
        for zone in copies.rects() {
            batch.put(hidden.transfer(zone));
        }
        self.show(zones, scanout, &mut batch)
    }

    /// Présente de même `zones` de l'image du blob `blob`, déjà donné au
    /// contexte de copie `context` avec les deux ressources, et déjà dit
    /// image ([`blit::typed`]) : la copie est une soumission dont les octets
    /// sont écrits dans `payload`. Rend le nombre de commandes et les octets
    /// de la soumission.
    pub fn present_blob(
        &mut self,
        zones: &Damage,
        (blob, context): (u32, u32),
        scanout: u32,
        out: &mut [Command; FLIP_COMMANDS],
        payload: &mut [u8; COPIES_BYTES],
    ) -> (usize, usize) {
        if zones.is_empty() {
            return (0, 0);
        }
        let (hidden, copies) = self.turn(zones, true);
        let mut batch = Batch { out, count: 0 };
        self.settle(scanout, &mut batch);
        let len = blit::copies(blob, hidden.id(), &copies, payload);
        batch.put(Command::Accel(accel::Command::Submit {
            context,
            bytes: u32::try_from(len).unwrap_or(0),
        }));
        (self.show(zones, scanout, &mut batch), len)
    }

    /// La dernière image présentée vient-elle d'un blob ?
    #[must_use]
    pub const fn from_blob(&self) -> bool {
        self.blob
    }

    /// La cachée, et ce qu'il faut lui copier pour qu'elle soit l'image
    /// entière : son retard et ces zones, tout si l'origine a changé.
    fn turn(&mut self, zones: &Damage, blob: bool) -> (Scanout, Damage) {
        if self.blob != blob {
            self.blob = blob;
            self.whole = 2;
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
        (hidden, copies)
    }

    /// Ce que l'hôte montre redevient sûr avant toute copie : la montrée
    /// tient la dernière image entière qu'il a affichée.
    fn settle(&mut self, scanout: u32, batch: &mut Batch<'_>) {
        if core::mem::take(&mut self.unsure) {
            batch.put(self.shown().show(scanout));
        }
    }

    /// La bascule et l'affichage ; rend le nombre de commandes du lot.
    fn show(&mut self, zones: &Damage, scanout: u32, batch: &mut Batch<'_>) -> usize {
        let hidden = self.image(self.hidden_rank());
        batch.put(hidden.show(scanout));
        batch.put(Command::Flush {
            id: hidden.id(),
            rect: hidden.full(),
        });
        self.shown = self.hidden_rank();
        self.behind = *zones;
        batch.count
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
