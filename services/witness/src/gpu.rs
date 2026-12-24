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
use quartz_rt::{Buffer, Line, Say, ScreenLink, say};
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
    /// Ce qui est composé, à recomposer dans une autre image.
    composition: Composition,
    /// Le pilote ne répond plus : l'image n'est plus tenue.
    lost: bool,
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

/// Ce que le témoin garde de sa composition d'une image à l'autre.
#[derive(Clone, Copy)]
struct Composition {
    /// Le bloc a-t-il été abîmé ?
    damaged: bool,
    /// Où est le curseur ; `None` : pas encore montré.
    pointer: Option<(i32, i32)>,
}

/// L'appel a-t-il trouvé le pilote mort (ou la carte en panne) ? Toute
/// autre erreur est un défaut du témoin ou du protocole.
fn lost<E>(error: &Error<E>) -> bool {
    matches!(error, Error::Link(_) | Error::Refused(gpu::STATUS_DEVICE))
}

impl Card {
    /// Ce que le pilote offre, puis l'image prise, peinte et présentée,
    /// puis le bloc abîmé et le curseur ; `None` sans carte.
    pub fn start(endpoint: u64, buffer: &mut Buffer, firmware: Option<Geometry>) -> Option<Self> {
        let mut link = ScreenLink {
            endpoint,
            buffer,
            timeout: None,
        };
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
        let first = Composition {
            damaged: false,
            pointer: None,
        };
        let Some(mut card) = Self::take(endpoint, link.buffer, b"painted", first) else {
            fail(b"gpu first image")
        };
        card.damage(link.buffer, firmware);
        if !card.lost {
            card.show_cursor(link.buffer);
        }
        Some(card)
    }

    /// Prend l'image, la projette, y compose tout (motif, bloc s'il a été
    /// abîmé) et présente tout ; `None` : le pilote ne la donne pas (mort, ou pas encore relancé).
    fn take(
        endpoint: u64,
        buffer: &mut Buffer,
        what: &'static [u8],
        kept: Composition,
    ) -> Option<Self> {
        let mut link = ScreenLink {
            endpoint,
            buffer,
            timeout: None,
        };
        let scanout = match gpu::acquire(&mut link) {
            Ok(scanout) => scanout,
            Err(error) if lost(&error) => return None,
            Err(_) => fail(b"gpu acquire"),
        };
        if map(scanout.handle, GPU_VA, scanout.bytes).is_err() {
            fail(b"gpu mapping");
        }
        paint(&scanout);
        if kept.damaged {
            fill(surface(&scanout), block(scanout.width), |_, _| BLOCK_COLOUR);
        }
        let card = Self {
            endpoint,
            generation: scanout.generation,
            scanout,
            composition: kept,
            lost: false,
        };
        let all = rect((0, 0, card.scanout.width, card.scanout.height));
        let done = match gpu::present(&mut link, &[all]) {
            Ok(done) => done,
            Err(error) if lost(&error) => {
                card.release();
                return None;
            }
            Err(_) => fail(b"gpu present"),
        };
        presented(
            Line::new()
                .text(b"witness: gpu ")
                .decimal(u64::from(card.scanout.width))
                .text(b"x")
                .decimal(u64::from(card.scanout.height))
                .text(b" ")
                .text(what),
            done,
        );
        Some(card)
    }

    /// Le pilote ne répond plus : le témoin compose sur l'écran du
    /// micrologiciel, déjà à jour (il y peint ce qu'il peint sur la carte),
    /// et reprendra la carte quand le pilote relancé la lui offrira.
    fn lose(&mut self) {
        if !self.lost {
            self.lost = true;
            self.release();
            say(b"witness: gpu lost, back to the firmware screen\n");
        }
    }

    /// Peint la flèche dans l'image du curseur et la montre : au centre la
    /// première fois, sinon là où elle était.
    fn show_cursor(&mut self, buffer: &mut Buffer) {
        let mut link = ScreenLink {
            endpoint: self.endpoint,
            buffer,
            timeout: None,
        };
        let image = match gpu::cursor_image(&mut link) {
            Ok(image) => image,
            Err(error) if lost(&error) => return self.lose(),
            Err(_) => fail(b"gpu cursor image"),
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
        // Le pilote copie l'image avant de répondre : plus besoin de la
        // tenir ensuite.
        let set = gpu::cursor_set(&mut link, 0, 0);
        unmap(CURSOR_VA, image.bytes);
        let _ = handle_close(image.handle);
        match set {
            Ok(()) => {}
            Err(error) if lost(&error) => return self.lose(),
            Err(_) => fail(b"gpu cursor set"),
        }
        match self.composition.pointer {
            Some(at) => self.place(link.buffer, at, b"witness: gpu cursor kept at "),
            None => {
                let centre = |value: u32| i32::try_from(value / 2).unwrap_or(0);
                let at = (centre(self.scanout.width), centre(self.scanout.height));
                self.place(link.buffer, at, b"witness: gpu cursor 64x64 shown at ");
            }
        }
    }

    /// Un mouvement de la souris (`dy` vers le haut, comme le protocole
    /// des entrées) : le curseur suit, gardé dans l'image.
    pub fn pointer(&mut self, buffer: &mut Buffer, dx: i16, dy: i16) {
        let Some((x, y)) = self.composition.pointer else {
            return;
        };
        if self.lost || (dx == 0 && dy == 0) {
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
    fn place(&mut self, buffer: &mut Buffer, (x, y): (i32, i32), what: &'static [u8]) {
        let fit = |value: i32, limit: u32| {
            value.clamp(
                0,
                i32::try_from(limit).unwrap_or(i32::MAX).saturating_sub(1),
            )
        };
        let at = (fit(x, self.scanout.width), fit(y, self.scanout.height));
        self.composition.pointer = Some(at);
        let mut link = ScreenLink {
            endpoint: self.endpoint,
            buffer,
            timeout: None,
        };
        match gpu::cursor_move(&mut link, at.0, at.1) {
            Ok(()) => {}
            Err(error) if lost(&error) => return self.lose(),
            Err(_) => fail(b"gpu cursor move"),
        }
        // Gardé dans l'image : jamais négatif.
        let place = |value: i32| u64::try_from(value).unwrap_or(0);
        Line::new()
            .text(what)
            .decimal(place(at.0))
            .text(b",")
            .decimal(place(at.1))
            .say();
    }

    /// Abîme le bloc, sur la carte et sur l'écran du micrologiciel, et
    /// ne présente que lui.
    fn damage(&mut self, buffer: &mut Buffer, firmware: Option<Geometry>) {
        let zone = block(self.scanout.width);
        fill(surface(&self.scanout), zone, |_, _| BLOCK_COLOUR);
        self.composition.damaged = true;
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
            timeout: None,
        };
        match gpu::present(&mut link, &[rect(zone)]) {
            Ok(done) => presented(Line::new().text(b"witness: gpu damage"), done),
            Err(error) if lost(&error) => self.lose(),
            Err(_) => fail(b"gpu damage present"),
        }
    }

    /// Rend l'image tenue : projection défaite, poignée fermée.
    fn release(&self) {
        unmap(GPU_VA, self.scanout.bytes);
        let _ = handle_close(self.scanout.handle);
    }

    /// Un battement : si la génération a changé (définition changée, ou
    /// pilote relancé, qui en tire une autre), l'image est reprise et
    /// recomposée, le curseur remontré à sa place.
    pub fn tick(&mut self, buffer: &mut Buffer) {
        let mut link = ScreenLink {
            endpoint: self.endpoint,
            buffer,
            timeout: None,
        };
        let stale = match gpu::hello(&mut link) {
            Ok(offer) => offer.caps != 0 && (self.lost || offer.generation != self.generation),
            Err(error) if lost(&error) => {
                self.lose();
                false
            }
            Err(_) => fail(b"gpu hello reply"),
        };
        if !stale {
            return;
        }
        if !self.lost {
            self.release();
        }
        match Self::take(self.endpoint, link.buffer, b"taken again", self.composition) {
            Some(card) => {
                *self = card;
                // Le curseur n'est pas dans l'image : un pilote relancé ne
                // le connaît plus, une autre définition le garde ; il est
                // remontré dans les deux cas, à sa place.
                self.show_cursor(link.buffer);
            }
            // Pas encore : le battement suivant réessaiera.
            None => {
                self.lost = true;
            }
        }
    }
}

/// Où un blob de l'accélération est projeté.
const ACCEL_VA: u64 = 354 << 30;
/// Pages du blob d'essai : la taille de l'anneau d'un moteur de rendu.
const ACCEL_PAGES: u64 = 32;

/// Un appel du protocole de l'accélération : mots et longueur des octets
/// joints à la réponse, et la poignée reçue s'il y en a une.
fn accel_call(endpoint: u64, buffer: &mut Buffer, words: [u64; 4]) -> ([u64; 4], u64, Option<u64>) {
    buffer.accept(1);
    let answer = buffer.call(
        endpoint,
        basalte_sys::message_info(0, 0, quartz_wire::accel::LABEL, false),
        words,
        None,
    );
    buffer.accept(0);
    let Ok(answer) = answer else {
        fail(b"accel call")
    };
    let handle = (answer.info >> 9 & 7 == 1).then(|| buffer.received());
    (answer.words, answer.info & 0x1FF, handle)
}

/// Le témoin à la place du moteur de rendu : il ouvre une session, reçoit
/// le capset, crée deux blobs, les projette, y écrit et les relit, les
/// détruit, et rouvre la session. Il ne soumet rien (il ne parle pas
/// Venus).
pub fn accel(endpoint: u64, buffer: &mut Buffer) {
    use quartz_rt::device::Region;
    use quartz_wire::accel::{
        FLAG_MAPPABLE, OP_BLOB_CREATE, OP_BLOB_DESTROY, OP_HELLO, STATUS_BAD_REQUEST, STATUS_NONE,
        STATUS_OK,
    };
    let (words, joined, _) = accel_call(endpoint, buffer, [OP_HELLO, 0, 0, 0]);
    if words == [STATUS_NONE, 0, 0, 0] {
        say(b"witness: no acceleration\n");
        return;
    }
    let [STATUS_OK, capset, window, 0] = words else {
        fail(b"accel hello")
    };
    if capset == 0 || capset != joined {
        fail(b"accel capset");
    }
    let [w0, w1, w2, w3, ..] = buffer.data();
    Line::new()
        .text(b"witness: accel hello, capset of ")
        .decimal(capset)
        .text(b" bytes, first word ")
        .decimal(u64::from(u32::from_le_bytes([w0, w1, w2, w3])))
        .text(b", window of ")
        .decimal(window / 4096)
        .text(b" pages")
        .say();
    // Une demande qui n'est pas du protocole : refusée, rien ne casse.
    let (words, _, handle) = accel_call(endpoint, buffer, [OP_BLOB_CREATE, 4097, 0, FLAG_MAPPABLE]);
    if words != [STATUS_BAD_REQUEST, 0, 0, 0] || handle.is_some() {
        fail(b"accel hostile request");
    }
    let access = basalte_sys::ACCESS_READ | basalte_sys::ACCESS_WRITE;
    let create = |buffer: &mut Buffer, pages: u64, va: u64| {
        let wanted = pages.saturating_mul(4096);
        let (words, _, handle) =
            accel_call(endpoint, buffer, [OP_BLOB_CREATE, wanted, 0, FLAG_MAPPABLE]);
        let ([STATUS_OK, resource, bytes, cache], Some(handle)) = (words, handle) else {
            fail(b"accel blob create")
        };
        if bytes != wanted {
            fail(b"accel blob size");
        }
        let Ok(region) = Region::map(handle, va, pages, access) else {
            fail(b"accel blob mapping")
        };
        (resource, cache, handle, region)
    };
    let (first, cache, first_handle, ring) = create(buffer, ACCEL_PAGES, ACCEL_VA);
    let (second, _, second_handle, other) = create(buffer, 1, ACCEL_VA + (1 << 30));
    // Le premier et le dernier mot du premier blob, le premier du second.
    let last = ACCEL_PAGES * 4096 - 4;
    ring.write32(0, 0x0A11_CE01);
    ring.write32(last, 0x0A11_CE02);
    other.write32(0, 0x0B0B_0003);
    if ring.read32(0) != 0x0A11_CE01
        || ring.read32(last) != 0x0A11_CE02
        || other.read32(0) != 0x0B0B_0003
    {
        fail(b"accel blob contents");
    }
    Line::new()
        .text(b"witness: accel blobs ")
        .decimal(first)
        .text(b" and ")
        .decimal(second)
        .text(b" mapped apart, cache mode ")
        .decimal(cache)
        .text(b", written and read back")
        .say();
    ring.unmap();
    other.unmap();
    let _ = handle_close(first_handle);
    let _ = handle_close(second_handle);
    for resource in [first, second] {
        let (words, _, _) = accel_call(endpoint, buffer, [OP_BLOB_DESTROY, resource, 0, 0]);
        if words != [STATUS_OK, 0, 0, 0] {
            fail(b"accel blob destroy");
        }
    }
    let (words, _, _) = accel_call(endpoint, buffer, [OP_BLOB_DESTROY, first, 0, 0]);
    if words != [STATUS_NONE, 0, 0, 0] {
        fail(b"accel blob destroyed twice");
    }
    // Un client relancé redit bonjour : la session repart.
    let (words, _, _) = accel_call(endpoint, buffer, [OP_HELLO, 0, 0, 0]);
    if words != [STATUS_OK, capset, window, 0] {
        fail(b"accel hello again");
    }
    say(b"witness: accel blobs destroyed, session reopened\n");
}
