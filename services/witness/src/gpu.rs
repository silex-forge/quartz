//! Le témoin, client de la carte graphique : il tient le point d'appel du
//! pilote virtio-gpu (`quartz_wire::gpu`), comme le fera le compositeur.
//!
//! Il prend l'image de balayage, y peint le motif d'essai (le même que
//! sur l'écran du micrologiciel), présente tout, puis abîme un bloc de
//! 64 × 32 pixels, le peint aussi sur l'écran du micrologiciel, et ne
//! présente que lui : le scénario compare les deux écrans au pixel et lit
//! les compteurs que le pilote rend.
//!
//! Il montre ensuite un curseur matériel (une flèche de 64 × 64 pixels
//! dont la pointe est le point actif), au centre de l'écran, et le
//! déplace à chaque mouvement de la souris : l'image n'est jamais
//! repeinte pour lui.
//!
//! À chaque battement il redemande ce que le pilote offre : une nouvelle
//! génération (définition changée) ou un pilote relancé (image plus
//! tenue), et il reprend l'image et la repeint toute, à l'échelle de la
//! définition (× 2 à partir de 2560 pixels de large).

use basalte_sys::handle_close;
use quartz_fb::{Geometry, RawRect};
use quartz_rt::{Buffer, Line, ScreenLink};
use quartz_wire::gpu::{self, Error, Scanout};

use crate::{SCREEN_VA, Surface, fail, fill, map, pattern, unmap};

/// Où l'image de balayage est projetée.
const GPU_VA: u64 = 352 << 30;
/// Où l'image du curseur est projetée, le temps de la peindre.
const CURSOR_VA: u64 = 353 << 30;
/// Côté de l'image du curseur, en pixels.
const CURSOR_SIDE: u32 = 64;
/// Hauteur de la flèche du curseur, en pixels.
const ARROW: u32 = 24;
/// Le bloc abîmé : `[x0, x1) × [y0, y1)` en pixels logiques, et sa
/// couleur.
const BLOCK: (u32, u32, u32, u32) = (100, 50, 164, 82);
const BLOCK_COLOUR: u32 = 0xFFFF_8000;

/// Échelle du bureau pour une largeur : × 2 à partir de 2560 pixels.
#[must_use]
pub const fn scale(width: u32) -> u32 {
    if width >= 2560 { 2 } else { 1 }
}

/// Pixel `0xAARRGGBB` du curseur en `(x, y)` : une flèche blanche bordée
/// de noir, pointe en `(0, 0)`, transparente ailleurs. Le scénario QEMU
/// recalcule la même.
#[must_use]
pub const fn arrow(x: u32, y: u32) -> u32 {
    if y >= ARROW || x > y {
        0
    } else if x == 0 || x == y || y == ARROW - 1 {
        0xFF00_0000
    } else {
        0xFFFF_FFFF
    }
}

/// La carte tenue par le témoin.
pub struct Card {
    endpoint: u64,
    scanout: Scanout,
    generation: u64,
    /// Où est le curseur, en pixels de l'image ; `None` : pas montré.
    pointer: Option<(i32, i32)>,
}

fn rect((x0, y0, x1, y1): (u32, u32, u32, u32)) -> RawRect {
    let signed = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    RawRect {
        x0: signed(x0),
        y0: signed(y0),
        x1: signed(x1),
        y1: signed(y1),
    }
}

fn surface(scanout: &Scanout) -> Surface {
    Surface {
        va: GPU_VA,
        stride: scanout.stride,
        bytes: scanout.bytes,
    }
}

/// Le bloc abîmé, en pixels physiques de l'image.
fn block(width: u32) -> (u32, u32, u32, u32) {
    let factor = scale(width);
    let (x0, y0, x1, y1) = BLOCK;
    (
        x0.saturating_mul(factor),
        y0.saturating_mul(factor),
        x1.saturating_mul(factor),
        y1.saturating_mul(factor),
    )
}

/// Peint tout le motif, à l'échelle de la définition.
fn paint(scanout: &Scanout) {
    let (width, height) = (scanout.width, scanout.height);
    let factor = scale(width);
    let logical = |value: u32| value.checked_div(factor).unwrap_or(value);
    let (logical_w, logical_h) = (logical(width), logical(height));
    fill(surface(scanout), (0, 0, width, height), |x, y| {
        pattern(logical(x), logical(y), logical_w, logical_h)
    });
}

fn presented(line: Line, done: gpu::Presented) {
    line.text(b", presented ")
        .decimal(done.rects)
        .text(b" rects ")
        .decimal(done.pixels)
        .text(b" pixels")
        .say();
}

impl Card {
    /// Ce que le pilote offre, puis l'image prise, peinte et présentée,
    /// puis le bloc abîmé ; `None` sans carte.
    pub fn start(endpoint: u64, buffer: &mut Buffer, firmware: Option<Geometry>) -> Option<Self> {
        let mut link = ScreenLink { endpoint, buffer };
        let Ok(offer) = gpu::hello(&mut link) else {
            fail(b"gpu hello")
        };
        Line::new()
            .text(b"witness: gpu offers ")
            .decimal(u64::from(offer.width))
            .text(b"x")
            .decimal(u64::from(offer.height))
            .text(b" caps ")
            .decimal(offer.caps)
            .say();
        if offer.caps == 0 {
            return None;
        }
        let mut card = Self::take(endpoint, link.buffer, b"painted");
        card.damage(link.buffer, firmware);
        if offer.caps & gpu::CAP_CURSOR != 0 {
            card.show_cursor(link.buffer);
        }
        Some(card)
    }

    /// Prend l'image, la projette, peint tout le motif et présente tout.
    fn take(endpoint: u64, buffer: &mut Buffer, what: &[u8]) -> Self {
        let mut link = ScreenLink { endpoint, buffer };
        let scanout = match gpu::acquire(&mut link) {
            Ok(scanout) => scanout,
            Err(_) => fail(b"gpu acquire"),
        };
        if map(scanout.handle, GPU_VA, scanout.bytes).is_err() {
            fail(b"gpu mapping");
        }
        paint(&scanout);
        let all = rect((0, 0, scanout.width, scanout.height));
        let Ok(done) = gpu::present(&mut link, &[all]) else {
            fail(b"gpu present")
        };
        presented(
            Line::new()
                .text(b"witness: gpu ")
                .decimal(u64::from(scanout.width))
                .text(b"x")
                .decimal(u64::from(scanout.height))
                .text(b" ")
                .text(what),
            done,
        );
        Self {
            endpoint,
            generation: scanout.generation,
            scanout,
            pointer: None,
        }
    }

    /// Peint la flèche dans l'image du curseur, la montre au centre.
    fn show_cursor(&mut self, buffer: &mut Buffer) {
        let mut link = ScreenLink {
            endpoint: self.endpoint,
            buffer,
        };
        let Ok(image) = gpu::cursor_image(&mut link) else {
            fail(b"gpu cursor image")
        };
        if map(image.handle, CURSOR_VA, image.bytes).is_err() {
            fail(b"gpu cursor mapping");
        }
        let side = Surface {
            va: CURSOR_VA,
            stride: CURSOR_SIDE.saturating_mul(4),
            bytes: image.bytes,
        };
        fill(side, (0, 0, CURSOR_SIDE, CURSOR_SIDE), arrow);
        // Le pilote a copié l'image à la réponse : plus besoin de la tenir.
        if gpu::cursor_set(&mut link, 0, 0).is_err() {
            fail(b"gpu cursor set");
        }
        unmap(CURSOR_VA, image.bytes);
        let _ = handle_close(image.handle);
        let centre = |value: u32| i32::try_from(value / 2).unwrap_or(0);
        let at = (centre(self.scanout.width), centre(self.scanout.height));
        self.place(link.buffer, at, b"witness: gpu cursor 64x64 shown at ");
    }

    fn move_cursor(&mut self, buffer: &mut Buffer, (x, y): (i32, i32), what: &[u8]) {
        let mut link = ScreenLink {
            endpoint: self.endpoint,
            buffer,
        };
        if gpu::cursor_move(&mut link, x, y).is_err() {
            fail(b"gpu cursor move");
        }
        // Gardé dans l'image : jamais négatif.
        let place = |value: i32| u64::try_from(value).unwrap_or(0);
        Line::new()
            .text(what)
            .decimal(place(x))
            .text(b",")
            .decimal(place(y))
            .say();
    }

    /// Un mouvement de la souris (`dy` vers le haut, comme le protocole
    /// des entrées) : le curseur suit, gardé dans l'image.
    pub fn pointer(&mut self, buffer: &mut Buffer, dx: i16, dy: i16) {
        let Some((x, y)) = self.pointer else {
            return;
        };
        if dx == 0 && dy == 0 {
            return;
        }
        // `dy` compte vers le haut, les lignes de l'image vers le bas.
        let at = (
            x.saturating_add(i32::from(dx)),
            y.saturating_sub(i32::from(dy)),
        );
        self.place(buffer, at, b"witness: gpu cursor at ");
    }

    /// Met le curseur en `(x, y)`, gardé dans l'image.
    fn place(&mut self, buffer: &mut Buffer, (x, y): (i32, i32), what: &[u8]) {
        let fit = |value: i32, limit: u32| {
            value.clamp(
                0,
                i32::try_from(limit).unwrap_or(i32::MAX).saturating_sub(1),
            )
        };
        let at = (fit(x, self.scanout.width), fit(y, self.scanout.height));
        self.pointer = Some(at);
        self.move_cursor(buffer, at, what);
    }

    /// Abîme le bloc, sur la carte et sur l'écran du micrologiciel, et
    /// ne présente que lui.
    fn damage(&mut self, buffer: &mut Buffer, firmware: Option<Geometry>) {
        let zone = block(self.scanout.width);
        fill(surface(&self.scanout), zone, |_, _| BLOCK_COLOUR);
        if let Some(geometry) = firmware {
            let format = geometry.format();
            let screen = Surface {
                va: SCREEN_VA,
                stride: geometry.stride(),
                bytes: u64::from(geometry.bytes()),
            };
            fill(screen, BLOCK, |_, _| format.encode(BLOCK_COLOUR));
        }
        let mut link = ScreenLink {
            endpoint: self.endpoint,
            buffer,
        };
        let Ok(done) = gpu::present(&mut link, &[rect(zone)]) else {
            fail(b"gpu damage present")
        };
        presented(Line::new().text(b"witness: gpu damage"), done);
    }

    /// Rend l'image tenue : projection défaite, poignée fermée.
    fn release(&self) {
        unmap(GPU_VA, self.scanout.bytes);
        let _ = handle_close(self.scanout.handle);
    }

    /// Un battement : si la génération a changé (définition changée, ou
    /// pilote relancé, qui en tire une autre), l'image est reprise et
    /// repeinte.
    pub fn tick(&mut self, buffer: &mut Buffer) {
        let mut link = ScreenLink {
            endpoint: self.endpoint,
            buffer,
        };
        let stale = match gpu::hello(&mut link) {
            Ok(offer) => offer.caps != 0 && offer.generation != self.generation,
            // Pilote en train de mourir : le battement suivant verra.
            Err(Error::Link(_) | Error::Refused(_)) => false,
            Err(Error::Malformed) => fail(b"gpu hello reply"),
        };
        if stale {
            self.release();
            let pointer = self.pointer;
            *self = Self::take(self.endpoint, link.buffer, b"taken again");
            // Le curseur reste tel que le pilote le tient : seule sa
            // place est gardée dans la nouvelle image.
            if let Some(at) = pointer {
                self.place(link.buffer, at, b"witness: gpu cursor kept at ");
            }
        }
    }
}
