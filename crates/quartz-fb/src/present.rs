//! Présentation de l'image du compositeur sur l'écran, et curseur logiciel.

use crate::geometry::PIXEL_BYTES;
use crate::{Damage, Geometry};

/// Un accès a été refusé (hors de la zone, fenêtre retirée).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fault;

/// Image du compositeur : pixels `0xAARRGGBB` petit-boutistes (l'alpha est
/// ignoré), `largeur × hauteur`, pas = largeur × 4, lus par copie.
///
/// Le compositeur peut y écrire à tout moment : rien ne dépend de ce qui y
/// est lu, les pixels sont seulement recopiés.
pub trait Source {
    /// Copie `bytes.len()` octets depuis le décalage `offset`.
    ///
    /// # Errors
    ///
    /// [`Fault`] si la plage sort de l'image.
    fn load(&self, offset: u32, bytes: &mut [u8]) -> Result<(), Fault>;
}

/// Tampon d'écran, écrit par copie. Les décalages viennent d'une
/// [`Geometry`] vérifiée : jamais au-delà de `Geometry::bytes()`, jamais
/// dans le remplissage de fin de ligne.
pub trait Target {
    /// Copie `bytes` vers le décalage `offset`.
    ///
    /// # Errors
    ///
    /// [`Fault`] si la plage sort du tampon.
    fn store(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Fault>;
}

/// Plus grande largeur ou hauteur d'un curseur, en pixels.
pub const CURSOR_MAX: u32 = 64;

/// Pixels d'un curseur de côté [`CURSOR_MAX`].
const CURSOR_PIXELS: usize = (CURSOR_MAX * CURSOR_MAX) as usize;

/// Pixels copiés par morceau (4 Kio sur la pile).
const CHUNK_PIXELS: u32 = 1024;
const CHUNK_BYTES: usize = (CHUNK_PIXELS * PIXEL_BYTES) as usize;

/// Raison d'un échec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// L'image du compositeur a refusé une lecture.
    Source,
    /// Le tampon d'écran a refusé une écriture.
    Target,
    /// Forme de curseur refusée : dimensions hors de 1 à [`CURSOR_MAX`],
    /// point actif hors de la forme, ou nombre de pixels différent de
    /// largeur × hauteur. Rien n'a changé.
    Cursor,
}

/// Forme de curseur demandée, non vérifiée.
#[derive(Debug, Clone, Copy)]
pub struct CursorShape<'a> {
    /// Largeur, de 1 à [`CURSOR_MAX`].
    pub width: u32,
    /// Hauteur, de 1 à [`CURSOR_MAX`].
    pub height: u32,
    /// Abscisse du point actif, dans la forme.
    pub hot_x: u32,
    /// Ordonnée du point actif, dans la forme.
    pub hot_y: u32,
    /// `width × height` pixels `0xAARRGGBB` **prémultipliés**, ligne par
    /// ligne. Un pixel qui ne l'est pas sature, sans déborder.
    pub pixels: &'a [u32],
}

/// Partie visible du curseur, en coordonnées d'écran, et place de son coin
/// dans la forme.
#[derive(Debug, Clone, Copy)]
struct Visible {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    /// Colonne de la forme qui tombe en `x0`.
    column: u32,
    /// Ligne de la forme qui tombe en `y0`.
    line: u32,
}

/// D'où viennent les pixels d'une ligne à écrire.
enum From<'a, S: Source> {
    /// De l'image ; le curseur est posé par-dessus s'il est dessiné.
    Frame(&'a S),
    /// Du fond sauvegardé sous le curseur.
    Saved,
}

// À la main : `derive` exigerait que la source elle-même soit copiable.
impl<S: Source> Clone for From<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: Source> Copy for From<'_, S> {}

/// Présentateur : recopie les zones abîmées de l'image vers l'écran, au
/// format de l'écran, et tient le curseur logiciel.
#[derive(Debug, Clone)]
pub struct Presenter {
    geometry: Geometry,
    /// Forme du curseur, `shape_width` pixels par ligne.
    shape: [u32; CURSOR_PIXELS],
    /// Fond `0xFFRRGGBB` sauvegardé sous chaque pixel de la forme.
    saved: [u32; CURSOR_PIXELS],
    shape_width: u32,
    shape_height: u32,
    hot_x: u32,
    hot_y: u32,
    /// Position du point actif, dans l'écran.
    x: u32,
    y: u32,
    /// Le curseur est-il demandé visible ?
    visible: bool,
    /// Le curseur est-il à l'écran (son fond est alors sauvegardé) ?
    drawn: bool,
}

impl Presenter {
    /// Présentateur d'un écran de géométrie `geometry`, sans curseur.
    #[must_use]
    pub const fn new(geometry: Geometry) -> Self {
        Self {
            geometry,
            shape: [0; CURSOR_PIXELS],
            saved: [0; CURSOR_PIXELS],
            shape_width: 0,
            shape_height: 0,
            hot_x: 0,
            hot_y: 0,
            x: 0,
            y: 0,
            visible: false,
            drawn: false,
        }
    }

    /// Géométrie de l'écran.
    #[must_use]
    pub const fn geometry(&self) -> Geometry {
        self.geometry
    }

    /// Position du point actif du curseur, dans l'écran.
    #[must_use]
    pub const fn cursor_position(&self) -> (u32, u32) {
        (self.x, self.y)
    }

    /// Recopie les zones de `damage` de l'image vers l'écran ; le curseur
    /// reste par-dessus.
    ///
    /// # Errors
    ///
    /// [`Error::Source`] ou [`Error::Target`] : la présentation est
    /// interrompue.
    pub fn present<S: Source>(
        &mut self,
        source: &S,
        target: &mut impl Target,
        damage: &Damage,
    ) -> Result<(), Error> {
        for rect in damage.rects() {
            for y in rect.y0()..rect.y1() {
                self.row(From::Frame(source), target, y, rect.x0(), rect.x1())?;
            }
        }
        Ok(())
    }

    /// Change la forme du curseur et le montre.
    ///
    /// # Errors
    ///
    /// [`Error::Cursor`] : forme refusée, rien n'a changé.
    /// [`Error::Source`], [`Error::Target`].
    pub fn set_cursor<S: Source>(
        &mut self,
        source: &S,
        target: &mut impl Target,
        shape: &CursorShape<'_>,
    ) -> Result<(), Error> {
        let valid = (1..=CURSOR_MAX).contains(&shape.width)
            && (1..=CURSOR_MAX).contains(&shape.height)
            && shape.hot_x < shape.width
            && shape.hot_y < shape.height;
        let count = usize::try_from(shape.width.saturating_mul(shape.height)).ok();
        if !valid || count != Some(shape.pixels.len()) {
            return Err(Error::Cursor);
        }
        self.erase(target)?;
        for (kept, &pixel) in self.shape.iter_mut().zip(shape.pixels) {
            *kept = pixel;
        }
        self.shape_width = shape.width;
        self.shape_height = shape.height;
        self.hot_x = shape.hot_x;
        self.hot_y = shape.hot_y;
        self.visible = true;
        self.draw(source, target)
    }

    /// Déplace le point actif du curseur en `(x, y)`, ramené dans l'écran.
    /// Le fond de l'ancienne place est rendu ; de l'image, seul ce qui est
    /// sous la nouvelle place est lu.
    ///
    /// # Errors
    ///
    /// [`Error::Source`], [`Error::Target`].
    pub fn move_cursor<S: Source>(
        &mut self,
        source: &S,
        target: &mut impl Target,
        x: i32,
        y: i32,
    ) -> Result<(), Error> {
        self.erase(target)?;
        let clamp = |value: i32, size: u32| {
            u32::try_from(value).map_or(0, |value| value.min(size.saturating_sub(1)))
        };
        self.x = clamp(x, self.geometry.width());
        self.y = clamp(y, self.geometry.height());
        self.draw(source, target)
    }

    /// Cache le curseur : le fond est rendu.
    ///
    /// # Errors
    ///
    /// [`Error::Target`].
    pub fn hide_cursor(&mut self, target: &mut impl Target) -> Result<(), Error> {
        self.visible = false;
        self.erase(target)
    }

    /// Montre le curseur, s'il a une forme.
    ///
    /// # Errors
    ///
    /// [`Error::Source`], [`Error::Target`].
    pub fn show_cursor<S: Source>(
        &mut self,
        source: &S,
        target: &mut impl Target,
    ) -> Result<(), Error> {
        self.erase(target)?;
        self.visible = self.shape_width != 0;
        self.draw(source, target)
    }

    /// Partie de la forme qui tombe dans l'écran, à la position courante.
    fn visible_part(&self) -> Option<Visible> {
        // Position et point actif sont bornés (16 384 et 64) : aucun de
        // ces calculs ne déborde.
        let left = i64::from(self.x).saturating_sub(i64::from(self.hot_x));
        let top = i64::from(self.y).saturating_sub(i64::from(self.hot_y));
        let right = left.saturating_add(i64::from(self.shape_width));
        let bottom = top.saturating_add(i64::from(self.shape_height));
        let fit = |value: i64, limit: u32| {
            u32::try_from(value.clamp(0, i64::from(limit))).unwrap_or(limit)
        };
        let part = Visible {
            x0: fit(left, self.geometry.width()),
            y0: fit(top, self.geometry.height()),
            x1: fit(right, self.geometry.width()),
            y1: fit(bottom, self.geometry.height()),
            column: u32::try_from(left.saturating_neg().max(0)).unwrap_or(0),
            line: u32::try_from(top.saturating_neg().max(0)).unwrap_or(0),
        };
        (part.x0 < part.x1 && part.y0 < part.y1).then_some(part)
    }

    /// Indice, dans la forme, du pixel d'écran `(x, y)` ; `None` hors de la
    /// partie visible du curseur.
    fn shape_index(&self, part: &Visible, x: u32, y: u32) -> Option<usize> {
        if x < part.x0 || x >= part.x1 || y < part.y0 || y >= part.y1 {
            return None;
        }
        let column = x.saturating_sub(part.x0).saturating_add(part.column);
        let line = y.saturating_sub(part.y0).saturating_add(part.line);
        usize::try_from(line.saturating_mul(self.shape_width).saturating_add(column)).ok()
    }

    /// Retire le curseur de l'écran en rendant le fond sauvegardé.
    fn erase(&mut self, target: &mut impl Target) -> Result<(), Error> {
        if !self.drawn {
            return Ok(());
        }
        if let Some(part) = self.visible_part() {
            for y in part.y0..part.y1 {
                self.row(From::<Never>::Saved, target, y, part.x0, part.x1)?;
            }
        }
        self.drawn = false;
        Ok(())
    }

    /// Pose le curseur à l'écran, s'il est demandé visible : le fond est
    /// relu de l'image, sauvegardé, puis recouvert.
    fn draw<S: Source>(&mut self, source: &S, target: &mut impl Target) -> Result<(), Error> {
        if !self.visible {
            return Ok(());
        }
        self.drawn = true;
        if let Some(part) = self.visible_part() {
            for y in part.y0..part.y1 {
                self.row(From::Frame(source), target, y, part.x0, part.x1)?;
            }
        }
        Ok(())
    }

    /// Écrit les pixels `[x0, x1)` de la ligne `y`. Les bornes viennent
    /// d'un [`crate::Rect`] ou de la partie visible du curseur : toujours
    /// dans l'écran.
    fn row<S: Source>(
        &mut self,
        from: From<'_, S>,
        target: &mut impl Target,
        y: u32,
        x0: u32,
        x1: u32,
    ) -> Result<(), Error> {
        let part = if self.drawn {
            self.visible_part()
        } else {
            None
        };
        let format = self.geometry.format();
        let mut buffer = [0_u8; CHUNK_BYTES];
        let mut x = x0;
        while x < x1 {
            let count = x1.saturating_sub(x).min(CHUNK_PIXELS);
            let len = usize::try_from(count.saturating_mul(PIXEL_BYTES)).unwrap_or(0);
            let Some(bytes) = buffer.get_mut(..len) else {
                // Inatteignable : `count` ne dépasse pas le morceau.
                return Err(Error::Target);
            };
            if let From::Frame(source) = from {
                source
                    .load(self.geometry.source_offset(x, y), bytes)
                    .map_err(|Fault| Error::Source)?;
            }
            for (column, pixel) in (x..).zip(bytes.chunks_exact_mut(4)) {
                let index = part
                    .as_ref()
                    .and_then(|part| self.shape_index(part, column, y));
                let argb = match (from, index) {
                    (From::Frame(_), index) => {
                        let mut word = [0_u8; 4];
                        word.copy_from_slice(pixel);
                        let background = u32::from_le_bytes(word) | 0xFF00_0000;
                        match index {
                            Some(index) => {
                                if let Some(saved) = self.saved.get_mut(index) {
                                    *saved = background;
                                }
                                blend(self.shape.get(index).copied().unwrap_or(0), background)
                            }
                            None => background,
                        }
                    }
                    (From::Saved, Some(index)) => self.saved.get(index).copied().unwrap_or(0),
                    // Inatteignable : le fond n'est rendu que sous le
                    // curseur.
                    (From::Saved, None) => 0,
                };
                pixel.copy_from_slice(&format.encode(argb).to_le_bytes());
            }
            target
                .store(self.geometry.target_offset(x, y), bytes)
                .map_err(|Fault| Error::Target)?;
            x = x.saturating_add(count);
        }
        Ok(())
    }
}

/// Source qui n'existe pas : type de [`From::Saved`].
#[derive(Clone, Copy)]
enum Never {}

impl Source for Never {
    fn load(&self, _offset: u32, _bytes: &mut [u8]) -> Result<(), Fault> {
        match *self {}
    }
}

/// Pose le pixel prémultiplié `cursor` sur le fond opaque `background`.
const fn blend(cursor: u32, background: u32) -> u32 {
    let rest = 255_u32.saturating_sub(cursor >> 24);
    0xFF00_0000
        | (mix(cursor >> 16, background >> 16, rest) << 16)
        | (mix(cursor >> 8, background >> 8, rest) << 8)
        | mix(cursor, background, rest)
}

/// Un canal : `over + under × rest / 255`, arrondi, saturé à 255.
const fn mix(over: u32, under: u32, rest: u32) -> u32 {
    let under = (under & 0xFF).saturating_mul(rest).saturating_add(127) / 255;
    let sum = (over & 0xFF).saturating_add(under);
    if sum > 255 { 255 } else { sum }
}
