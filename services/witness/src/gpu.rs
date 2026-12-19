//! Le témoin, client de la carte graphique : il tient le point d'appel du
//! pilote virtio-gpu (`quartz_wire::gpu`), comme le fera le compositeur.
//!
//! Il prend l'image de balayage, y peint le motif d'essai (le même que
//! sur l'écran du micrologiciel), présente tout, puis abîme un bloc de
//! 64 × 32 pixels, le peint aussi sur l'écran du micrologiciel, et ne
//! présente que lui : le scénario compare les deux écrans au pixel et lit
//! les compteurs que le pilote rend.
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
/// Le bloc abîmé : `[x0, x1) × [y0, y1)` en pixels logiques, et sa
/// couleur.
const BLOCK: (u32, u32, u32, u32) = (100, 50, 164, 82);
const BLOCK_COLOUR: u32 = 0xFFFF_8000;

/// Échelle du bureau pour une largeur : × 2 à partir de 2560 pixels.
#[must_use]
pub const fn scale(width: u32) -> u32 {
    if width >= 2560 { 2 } else { 1 }
}

/// La carte tenue par le témoin.
pub struct Card {
    endpoint: u64,
    scanout: Scanout,
    generation: u64,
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
        }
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
            *self = Self::take(self.endpoint, link.buffer, b"taken again");
        }
    }
}
