//! Côté pilote : dessiner dans l'image que l'écran ne lit pas, demander
//! qu'elle soit montrée, et ne redessiner dans l'autre qu'une fois la
//! bascule vue.

use quartz_fb::{Damage, Geometry, RawFormat, RawMode, RawRect};

use super::eye::{CONFIRM_FRAMES, Eye};
use super::{Doubt, Surface};
use crate::screen::look;
use crate::{Abstain, Clock, Firmware, Outcome, PAGE, Plan, Registers, examine};

/// Au plus entre deux signes de vie du pilote : 500 ms, le quart de
/// [`super::TENURE_NS`].
pub const RENEW_NS: u64 = 500_000_000;

/// La mémoire où le compositeur compose, à lignes serrées, et celle de nos
/// deux images.
pub trait Canvas {
    /// Copie `bytes` octets, de `from` dans la première à `to` dans la
    /// seconde. Faux : une plage sort de sa mémoire.
    fn copy(&mut self, to: u64, from: u64, bytes: usize) -> bool;
    /// Met à zéro les deux images entières.
    fn wipe(&mut self);
    /// Ce qui est copié avant est visible de la carte avant ce qui suit.
    fn flush(&mut self);
}

/// L'enchaînement des images.
#[derive(Debug, Clone, Copy)]
pub struct Swap {
    eye: Eye,
    plan: Plan,
    /// Ce qui manque à chaque image pour être celle du compositeur.
    behind: [Damage; 2],
    /// L'image à l'écran ; `None` : celle du micrologiciel.
    on: Option<usize>,
    left: bool,
}

impl Swap {
    /// Part de l'écran que le passage à blanc `survey` a jugé, s'il est
    /// encore celui-là. **Un verdict négatif est le verdict.**
    ///
    /// # Errors
    ///
    /// La raison de laisser l'écran au micrologiciel.
    pub fn new(card: &mut impl Registers, survey: &Outcome) -> Result<Self, Abstain> {
        let plan = survey.verdict?;
        let firmware = examine(card)?;
        if survey.firmware != Ok(firmware) {
            return Err(Abstain::Changed);
        }
        let stride = firmware.width.saturating_mul(4);
        let geometry = Geometry::new(&RawMode {
            width: firmware.width,
            height: firmware.height,
            stride,
            bytes: canvas(&firmware),
            format: RawFormat::Bgrx,
        })
        .map_err(|_| Abstain::Place)?;
        let mut all = Damage::new(&geometry);
        all.add_all();
        Ok(Self {
            eye: Eye {
                firmware,
                trouble: look(card, &firmware).trouble,
            },
            plan,
            behind: [all; 2],
            on: None,
            left: false,
        })
    }

    /// L'écran repris.
    #[must_use]
    pub const fn firmware(&self) -> &Firmware {
        &self.eye.firmware
    }

    /// Des fautes que la carte disait déjà avant nous sont ignorées.
    #[must_use]
    pub const fn troubled(&self) -> bool {
        self.eye.trouble != 0
    }

    /// Octets de la mémoire où le compositeur compose, en pages entières.
    #[must_use]
    pub const fn canvas(&self) -> u64 {
        canvas(&self.eye.firmware)
    }

    /// Octets des deux images.
    #[must_use]
    pub const fn images(&self) -> u64 {
        self.plan.lent()
    }

    /// Le compositeur a changé cette zone.
    pub fn add(&mut self, rect: RawRect) {
        for behind in &mut self.behind {
            behind.add(rect);
        }
    }

    /// Le compositeur a pu tout changer.
    pub fn add_all(&mut self) {
        for behind in &mut self.behind {
            behind.add_all();
        }
    }

    /// Montre ce que le compositeur a composé, et revient quand la carte le
    /// lit : l'image d'avant est alors libre. Rend les rectangles et les
    /// pixels copiés.
    ///
    /// # Errors
    ///
    /// [`Doubt`] : l'écran est quitté pour de bon ([`Self::leave`]).
    pub fn present(
        &mut self,
        board: &mut (impl Registers + Surface + Canvas + Clock),
    ) -> Result<(u64, u64), Doubt> {
        self.flip(board).inspect_err(|_| {
            self.leave(board);
        })
    }

    fn flip(
        &mut self,
        board: &mut (impl Registers + Surface + Canvas + Clock),
    ) -> Result<(u64, u64), Doubt> {
        let rank = usize::from(self.on == Some(0));
        let (Some(&image), Some(&damage)) = (self.plan.images.get(rank), self.behind.get(rank))
        else {
            return Err(Doubt::Refused);
        };
        if self.left {
            return Err(Doubt::Refused);
        }
        self.at_rest(board)?;
        if !self.draw(board, rank, &damage) {
            return Err(Doubt::Memory);
        }
        board.flush();
        self.at_rest(board)?;
        if !board.show(self.eye.firmware.pipe, image) {
            return Err(Doubt::Refused);
        }
        // La première : deux balayages entiers avant d'y croire.
        let frames = if self.on.is_none() { CONFIRM_FRAMES } else { 0 };
        self.eye.confirm(board, image, true, frames)?;
        self.on = Some(rank);
        if let Some(behind) = self.behind.get_mut(rank) {
            behind.clear();
        }
        Ok((damage.rects().len() as u64, damage.pixels()))
    }

    /// L'écran montre bien ce que l'on y a laissé, et rien n'est en chemin.
    fn at_rest(&self, board: &mut impl Registers) -> Result<(), Doubt> {
        let seen = look(board, &self.eye.firmware);
        self.eye.trust(&seen)?;
        let expected = self.showing();
        ((seen.armed, seen.live) == (expected, expected))
            .then_some(())
            .ok_or(Doubt::Changed)
    }

    /// L'adresse à l'écran.
    fn showing(&self) -> u32 {
        self.on
            .and_then(|rank| self.plan.images.get(rank).copied())
            .unwrap_or(self.eye.firmware.surface)
    }

    /// Copie `damage` dans l'image de rang `rank`, que l'écran ne lit pas.
    fn draw(&self, board: &mut impl Canvas, rank: usize, damage: &Damage) -> bool {
        let firmware = self.eye.firmware;
        let start = (self.plan.lent() / 2).saturating_mul(rank as u64);
        let (from, to) = (
            u64::from(firmware.width).saturating_mul(4),
            u64::from(firmware.stride),
        );
        damage.rects().iter().all(|rect| {
            let left = u64::from(rect.x0()).saturating_mul(4);
            let bytes = rect.x1().saturating_sub(rect.x0()).saturating_mul(4) as usize;
            (rect.y0()..rect.y1()).all(|line| {
                let at = |pitch: u64| u64::from(line).saturating_mul(pitch).saturating_add(left);
                board.copy(start.saturating_add(at(to)), at(from), bytes)
            })
        })
    }

    /// Dit au gestionnaire que ce pilote vit et que son image est bien à
    /// l'écran. À appeler au moins toutes les [`RENEW_NS`]. Rien à dire tant
    /// qu'aucune image n'a été montrée.
    ///
    /// # Errors
    ///
    /// [`Doubt`] : l'écran est quitté pour de bon ([`Self::leave`]).
    pub fn renew(&mut self, board: &mut (impl Registers + Surface + Canvas)) -> Result<(), Doubt> {
        if self.on.is_none() || self.left {
            return Ok(());
        }
        let known = self.at_rest(board).and_then(|()| {
            board
                .show(self.eye.firmware.pipe, self.showing())
                .then_some(())
                .ok_or(Doubt::Refused)
        });
        known.inspect_err(|_| {
            self.leave(board);
        })
    }

    /// Rend l'écran, une fois pour toutes. Faux : le gestionnaire ne le
    /// confirme pas ; il réessaiera s'il vit, et s'il est mort, nos images,
    /// effacées, ne montrent plus rien qui trompe.
    pub fn leave(&mut self, board: &mut (impl Surface + Canvas)) -> bool {
        self.left = true;
        let Firmware { pipe, surface, .. } = self.eye.firmware;
        let given = board.show(pipe, surface);
        if !given {
            board.wipe();
            board.flush();
        }
        given
    }
}

/// Octets de la mémoire où le compositeur compose, à lignes serrées.
const fn canvas(firmware: &Firmware) -> u64 {
    (firmware.width as u64)
        .saturating_mul(4)
        .saturating_mul(firmware.height as u64)
        .div_ceil(PAGE)
        .saturating_mul(PAGE)
}

/// L'image fixe : huit bandes verticales, dans un cadre blanc de quatre
/// pixels. Rien n'y vient de l'écran d'avant : qui regarde sait que c'est
/// la nôtre, et une ligne décalée se voit.
#[must_use]
pub const fn pixel(firmware: &Firmware, x: u32, y: u32) -> u32 {
    const BARS: [u32; 8] = [
        0xFF_FFFF, 0xFF_FF00, 0x00_FFFF, 0x00_FF00, 0xFF_00FF, 0xFF_0000, 0x00_00FF, 0,
    ];
    let Firmware { width, height, .. } = *firmware;
    if x >= width || y >= height {
        return 0;
    }
    let edge = x < 4 || y < 4 || width.saturating_sub(x) <= 4 || height.saturating_sub(y) <= 4;
    let bar = match x.saturating_mul(8).checked_div(width) {
        Some(bar) => bar as usize,
        None => 0,
    };
    if edge || bar >= BARS.len() {
        0xFF_FFFF
    } else {
        #[allow(clippy::indexing_slicing)] // borné juste au-dessus
        BARS[bar]
    }
}
