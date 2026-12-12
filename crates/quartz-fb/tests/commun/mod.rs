//! Écran et image source simulés, et modèle de référence de ce que l'écran
//! doit montrer.
#![allow(dead_code)]

use quartz_fb::{Fault, Format, Geometry, RawFormat, RawMode, Source, Target};

/// Octet des zones que le pilote ne doit jamais écrire (remplissage de fin
/// de ligne).
pub const UNTOUCHED: u8 = 0xA5;

/// Tampon d'écran simulé : il relève toute écriture hors de la partie
/// visible d'une ligne.
pub struct Screen {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub stores: usize,
    pub violations: usize,
    /// Refuse toute écriture à partir de la n-ième.
    pub fail_after: Option<usize>,
}

impl Screen {
    pub fn new(geometry: &Geometry) -> Self {
        let len = geometry.stride() as usize * geometry.height() as usize;
        Self {
            bytes: vec![UNTOUCHED; len],
            width: geometry.width(),
            height: geometry.height(),
            stride: geometry.stride(),
            stores: 0,
            violations: 0,
            fail_after: None,
        }
    }

    /// Pixel `(x, y)` tel qu'il est dans le tampon (mot petit-boutiste).
    pub fn pixel(&self, x: u32, y: u32) -> u32 {
        let at = (y * self.stride + x * 4) as usize;
        u32::from_le_bytes(self.bytes[at..at + 4].try_into().unwrap())
    }

    /// Le remplissage de fin de ligne est-il intact ?
    pub fn padding_untouched(&self) -> bool {
        (0..self.height).all(|y| {
            let row = (y * self.stride) as usize;
            self.bytes[row + (self.width * 4) as usize..row + self.stride as usize]
                .iter()
                .all(|&byte| byte == UNTOUCHED)
        })
    }
}

impl Target for Screen {
    fn store(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Fault> {
        if self.fail_after.is_some_and(|limit| self.stores >= limit) {
            return Err(Fault);
        }
        self.stores += 1;
        let start = offset as usize;
        let in_row = start % self.stride as usize;
        if start + bytes.len() > self.bytes.len()
            || in_row + bytes.len() > (self.width * 4) as usize
            || !bytes.len().is_multiple_of(4)
            || !in_row.is_multiple_of(4)
        {
            self.violations += 1;
            return Err(Fault);
        }
        self.bytes[start..start + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }
}

/// Image du compositeur : `0xFFRRGGBB`, pas = largeur × 4.
pub struct Frame {
    pub pixels: Vec<u32>,
    pub width: u32,
    pub height: u32,
    pub violations: std::cell::Cell<usize>,
    /// Plages lues, en pixels : (x, y, nombre).
    pub reads: std::cell::RefCell<Vec<(u32, u32, u32)>>,
    pub fail: bool,
}

impl Frame {
    pub fn new(width: u32, height: u32, mut pixel: impl FnMut(u32, u32) -> u32) -> Self {
        let pixels = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| pixel(x, y))
            .collect();
        Self {
            pixels,
            width,
            height,
            violations: std::cell::Cell::new(0),
            reads: std::cell::RefCell::new(Vec::new()),
            fail: false,
        }
    }

    pub fn at(&self, x: u32, y: u32) -> u32 {
        self.pixels[(y * self.width + x) as usize]
    }

    pub fn set(&mut self, x: u32, y: u32, pixel: u32) {
        self.pixels[(y * self.width + x) as usize] = pixel;
    }
}

impl Source for Frame {
    fn load(&self, offset: u32, bytes: &mut [u8]) -> Result<(), Fault> {
        if self.fail {
            return Err(Fault);
        }
        let first = offset as usize / 4;
        let count = bytes.len() / 4;
        if !offset.is_multiple_of(4)
            || !bytes.len().is_multiple_of(4)
            || first + count > self.pixels.len()
        {
            self.violations.set(self.violations.get() + 1);
            return Err(Fault);
        }
        self.reads.borrow_mut().push((
            first as u32 % self.width,
            first as u32 / self.width,
            count as u32,
        ));
        for (chunk, pixel) in bytes.chunks_mut(4).zip(&self.pixels[first..first + count]) {
            chunk.copy_from_slice(&pixel.to_le_bytes());
        }
        Ok(())
    }
}

/// Géométrie valide, sans remplissage, au format BGRX.
pub fn geometry(width: u32, height: u32) -> Geometry {
    padded(width, height, width * 4, RawFormat::Bgrx)
}

/// Géométrie valide de pas `stride`.
pub fn padded(width: u32, height: u32, stride: u32, format: RawFormat) -> Geometry {
    Geometry::new(&RawMode {
        width,
        height,
        stride,
        bytes: u64::from(stride) * u64::from(height),
        format,
    })
    .unwrap()
}

/// Référence : un canal de 8 bits posé dans un masque.
fn channel(value: u32, mask: u32) -> u32 {
    let bits = mask.count_ones();
    let shift = mask.trailing_zeros();
    let scaled = if bits >= 8 {
        // Réplication des bits de poids fort : 0xFF donne le canal plein.
        (value << (bits - 8)) | (value >> (16 - bits))
    } else {
        value >> (8 - bits)
    };
    scaled << shift
}

/// Référence : pixel `0xFFRRGGBB` au format de l'écran.
pub fn encode(format: RawFormat, argb: u32) -> u32 {
    let (r, g, b) = ((argb >> 16) & 0xFF, (argb >> 8) & 0xFF, argb & 0xFF);
    match format {
        RawFormat::Bgrx => r << 16 | g << 8 | b,
        RawFormat::Rgbx => b << 16 | g << 8 | r,
        RawFormat::Masks {
            red, green, blue, ..
        } => channel(r, red) | channel(g, green) | channel(b, blue),
        RawFormat::BltOnly => panic!("pas de tampon linéaire"),
    }
}

/// Référence : curseur prémultiplié posé sur un pixel opaque.
pub fn blend(cursor: u32, background: u32) -> u32 {
    let alpha = cursor >> 24;
    let mix = |shift: u32| {
        let over = (cursor >> shift) & 0xFF;
        let under = (background >> shift) & 0xFF;
        (over + (under * (255 - alpha) + 127) / 255).min(255) << shift
    };
    0xFF00_0000 | mix(16) | mix(8) | mix(0)
}

/// Le format (validé) d'une géométrie est-il celui de `raw` ?
pub fn same_format(format: Format, raw: RawFormat) -> bool {
    (0..=0xFF_u32)
        .flat_map(|v| [v << 16, v << 8, v, v * 0x01_0101])
        .all(|argb| format.encode(0xFF00_0000 | argb) == encode(raw, argb))
}

/// Forme de curseur des tests.
#[derive(Clone)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    pub hot_x: u32,
    pub hot_y: u32,
    pub pixels: Vec<u32>,
}

impl Shape {
    pub fn as_cursor(&self) -> quartz_fb::CursorShape<'_> {
        quartz_fb::CursorShape {
            width: self.width,
            height: self.height,
            hot_x: self.hot_x,
            hot_y: self.hot_y,
            pixels: &self.pixels,
        }
    }
}

/// Rectangle demandé, rogné à l'écran par un calcul indépendant.
pub fn clip(raw: quartz_fb::RawRect, width: u32, height: u32) -> (u32, u32, u32, u32) {
    let fit = |value: i32, limit: u32| i64::from(value).clamp(0, i64::from(limit)) as u32;
    (
        fit(raw.x0, width),
        fit(raw.y0, height),
        fit(raw.x1, width),
        fit(raw.y1, height),
    )
}

/// Ce que l'écran doit montrer : le dernier fond présenté de chaque pixel,
/// et le curseur par-dessus.
pub struct Model {
    pub width: u32,
    pub height: u32,
    pub format: RawFormat,
    /// Fond `0xFFRRGGBB` de chaque pixel ; `None` tant qu'il n'a jamais
    /// été écrit.
    pub shown: Vec<Option<u32>>,
    pub shape: Option<Shape>,
    pub x: u32,
    pub y: u32,
    pub visible: bool,
}

impl Model {
    pub fn new(width: u32, height: u32, format: RawFormat) -> Self {
        Self {
            width,
            height,
            format,
            shown: vec![None; (width * height) as usize],
            shape: None,
            x: 0,
            y: 0,
            visible: false,
        }
    }

    /// Pixel du curseur qui couvre `(x, y)`, s'il est affiché.
    fn cursor_at(&self, x: u32, y: u32) -> Option<u32> {
        let shape = self.shape.as_ref().filter(|_| self.visible)?;
        let dx = i64::from(x) - (i64::from(self.x) - i64::from(shape.hot_x));
        let dy = i64::from(y) - (i64::from(self.y) - i64::from(shape.hot_y));
        if dx < 0 || dy < 0 || dx >= i64::from(shape.width) || dy >= i64::from(shape.height) {
            return None;
        }
        Some(shape.pixels[(dy * i64::from(shape.width) + dx) as usize])
    }

    /// Le curseur vient d'être dessiné : le fond sous lui est relu.
    fn refresh(&mut self, frame: &Frame) {
        for y in 0..self.height {
            for x in 0..self.width {
                if self.cursor_at(x, y).is_some() {
                    self.shown[(y * self.width + x) as usize] = Some(frame.at(x, y));
                }
            }
        }
    }

    pub fn present(&mut self, frame: &Frame, rects: &[quartz_fb::RawRect]) {
        for &raw in rects {
            let (x0, y0, x1, y1) = clip(raw, self.width, self.height);
            for y in y0..y1 {
                for x in x0..x1 {
                    self.shown[(y * self.width + x) as usize] = Some(frame.at(x, y));
                }
            }
        }
    }

    pub fn set_cursor(&mut self, frame: &Frame, shape: Shape) {
        self.shape = Some(shape);
        self.visible = true;
        self.refresh(frame);
    }

    pub fn move_cursor(&mut self, frame: &Frame, x: i32, y: i32) {
        self.x = i64::from(x).clamp(0, i64::from(self.width) - 1) as u32;
        self.y = i64::from(y).clamp(0, i64::from(self.height) - 1) as u32;
        self.refresh(frame);
    }

    pub fn hide(&mut self) {
        self.visible = false;
    }

    pub fn show(&mut self, frame: &Frame) {
        self.visible = self.shape.is_some();
        self.refresh(frame);
    }

    /// L'écran montre-t-il exactement ce que le modèle attend ?
    pub fn check(&self, screen: &Screen) {
        assert_eq!(screen.violations, 0, "écriture hors de l'écran");
        assert!(screen.padding_untouched(), "remplissage écrit");
        for y in 0..self.height {
            for x in 0..self.width {
                let expected = match self.shown[(y * self.width + x) as usize] {
                    None => u32::from_le_bytes([UNTOUCHED; 4]),
                    Some(background) => encode(
                        self.format,
                        self.cursor_at(x, y)
                            .map_or(background, |cursor| blend(cursor, background)),
                    ),
                };
                assert_eq!(screen.pixel(x, y), expected, "pixel ({x}, {y})");
            }
        }
    }
}
