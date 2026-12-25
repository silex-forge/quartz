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
//! Quand l'image du client n'est pas la seule à passer à l'écran
//! ([`crate::stage`]), copie et bascule sont deux lots : la copie d'abord,
//! des pages du client ([`Flip::copy_pages`]) ou d'un blob du moteur de
//! rendu ([`Flip::copy_blob`]), et la bascule ([`Flip::reveal`]) une fois
//! la copie confirmée par la carte.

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

    /// Les numéros des deux ressources.
    #[must_use]
    pub const fn resources(&self) -> [u32; 2] {
        let [a, b] = self.images;
        [a.id(), b.id()]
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
        let mut batch = Batch { out, count: 0 };
        self.settle(scanout, &mut batch);
        self.transfer(zones, &mut batch);
        for command in self.reveal(zones, scanout) {
            batch.put(command);
        }
        batch.count
    }

    /// La copie seule, des pages du client vers la cachée : ces zones et son
    /// retard. L'écran ne change pas, sauf pour redevenir sûr après un lot
    /// qui n'a pas abouti. Rend le nombre de commandes.
    pub fn copy_pages(
        &mut self,
        zones: &Damage,
        scanout: u32,
        out: &mut [Command; FLIP_COMMANDS],
    ) -> usize {
        let mut batch = Batch { out, count: 0 };
        self.settle(scanout, &mut batch);
        self.transfer(zones, &mut batch);
        batch.count
    }

    fn transfer(&mut self, zones: &Damage, batch: &mut Batch<'_>) {
        let (hidden, copies) = self.turn(zones);
        for zone in copies.rects() {
            batch.put(hidden.transfer(zone));
        }
    }

    /// La copie seule, du blob `blob` vers la cachée, par le contexte de
    /// copie `context` qui les tient tous deux, le blob déjà dit image
    /// ([`blit::typed`]). L'écran ne change pas. Rend la commande, et les
    /// octets écrits dans `payload` qu'elle soumet.
    pub fn copy_blob(
        &mut self,
        zones: &Damage,
        (blob, context): (u32, u32),
        payload: &mut [u8; COPIES_BYTES],
    ) -> (Command, usize) {
        let (hidden, copies) = self.turn(zones);
        let len = blit::copies(blob, hidden.id(), &copies, payload);
        let command = Command::Accel(accel::Command::Submit {
            context,
            bytes: u32::try_from(len).unwrap_or(0),
        });
        (command, len)
    }

    /// La cachée, et ce qu'il faut lui copier pour qu'elle soit l'image
    /// entière : son retard et ces zones, tout s'il le faut.
    fn turn(&mut self, zones: &Damage) -> (Scanout, Damage) {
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
    fn settle(&self, scanout: u32, batch: &mut Batch<'_>) {
        if self.unsure {
            batch.put(self.shown().show(scanout));
        }
    }

    /// La bascule et l'affichage, une fois `zones` copiées : la cachée
    /// devient la montrée, et l'autre prend ces zones pour retard.
    pub fn reveal(&mut self, zones: &Damage, scanout: u32) -> [Command; 2] {
        let hidden = self.image(self.hidden_rank());
        self.shown = self.hidden_rank();
        self.behind = *zones;
        self.unsure = false;
        [
            hidden.show(scanout),
            Command::Flush {
                id: hidden.id(),
                rect: hidden.full(),
            },
        ]
    }

    /// Les deux prochaines présentations recopient toute l'image, une fois
    /// dans chaque ressource : l'origine des pixels change, ou une copie a
    /// été refusée.
    pub const fn refresh(&mut self) {
        self.whole = 2;
    }

    /// Une autre image est à l'écran : aucune des deux n'est montrée, et
    /// aucune ne le sera sans être recopiée en entier.
    pub const fn offstage(&mut self) {
        self.refresh();
        self.unsure = false;
    }

    /// Vrai si la cachée peut porter autre chose que l'image du client : elle
    /// ne se bascule qu'une fois recopiée, et la copie confirmée.
    #[must_use]
    pub const fn stale(&self) -> bool {
        self.whole > 0
    }

    /// Vrai si l'on ne sait pas laquelle des deux l'hôte montre.
    #[must_use]
    pub const fn unsure(&self) -> bool {
        self.unsure
    }

    /// Le lot de la dernière présentation n'a pas abouti : on ne sait
    /// plus ce que tient la cachée, ni laquelle l'hôte montre. La bascule
    /// est défaite ; la présentation suivante remontre d'abord la montrée
    /// (elle tient l'image d'avant, entière), et les deux suivantes
    /// recopient toute l'image, une fois dans chacune. Aucune copie ne
    /// touche jamais la ressource que l'hôte montre.
    pub const fn forget(&mut self) {
        self.shown = self.hidden_rank();
        self.refresh();
        self.unsure = true;
    }
}
