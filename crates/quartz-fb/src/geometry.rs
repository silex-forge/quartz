//! Géométrie et format d'un tampon d'écran linéaire, 32 bits par pixel.

/// Plus grande largeur ou hauteur admise, en pixels (celle des surfaces de
/// Jaspe).
pub const MAX_DIMENSION: u32 = 16_384;

/// Plus grand pas admis, en octets : avec [`MAX_DIMENSION`] lignes, tout
/// décalage tient dans 32 bits.
pub const MAX_STRIDE: u32 = 131_072;

/// Octets par pixel : seuls les formats de 32 bits sont pris en charge.
pub(crate) const PIXEL_BYTES: u32 = 4;

/// Format annoncé par le micrologiciel, non vérifié.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawFormat {
    /// Octets rouge, vert, bleu, réservé.
    Rgbx,
    /// Octets bleu, vert, rouge, réservé.
    Bgrx,
    /// Un masque de bits par canal, dans un mot de 32 bits.
    Masks {
        /// Bits du rouge.
        red: u32,
        /// Bits du vert.
        green: u32,
        /// Bits du bleu.
        blue: u32,
        /// Bits réservés (ignorés : toujours écrits à zéro).
        reserved: u32,
    },
    /// Pas de tampon linéaire (`PixelBltOnly`).
    BltOnly,
}

/// Mode d'affichage tel qu'il est reçu, non vérifié.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawMode {
    /// Largeur visible, en pixels.
    pub width: u32,
    /// Hauteur, en lignes.
    pub height: u32,
    /// Pas : octets d'une ligne à la suivante.
    pub stride: u32,
    /// Taille de la mémoire projetée, en octets.
    pub bytes: u64,
    /// Format des pixels.
    pub format: RawFormat,
}

/// Raison du refus d'un mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeometryError {
    /// Largeur ou hauteur nulle, ou au-delà de [`MAX_DIMENSION`].
    Dimensions,
    /// Pas plus court qu'une ligne, non multiple de 4, ou au-delà de
    /// [`MAX_STRIDE`].
    Stride,
    /// La mémoire projetée est plus courte que le mode.
    Size,
    /// Pas de tampon linéaire, ou masques inutilisables (canal absent,
    /// troué, de plus de 16 bits, ou qui en recouvre un autre).
    Format,
}

/// Place d'un canal dans le mot d'un pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Channel {
    shift: u8,
    bits: u8,
}

impl Channel {
    /// Canal d'un masque contigu de 1 à 16 bits.
    fn new(mask: u32) -> Option<Self> {
        let shift = mask.trailing_zeros();
        let bits = mask.count_ones();
        // Contigu : une fois décalé, le masque plus un est une puissance
        // de deux.
        let low = mask.checked_shr(shift)?;
        if mask == 0 || bits > 16 || !low.wrapping_add(1).is_power_of_two() {
            return None;
        }
        Some(Self {
            shift: u8::try_from(shift).ok()?,
            bits: u8::try_from(bits).ok()?,
        })
    }

    /// Pose la valeur de 8 bits `value` dans le canal.
    const fn place(self, value: u32) -> u32 {
        let value = value & 0xFF;
        let scaled = if self.bits >= 8 {
            // Canal plus large : les bits de poids fort sont répétés en
            // bas, pour que 0xFF donne le canal plein.
            let up = self.bits.saturating_sub(8) as u32;
            let down = 16_u32.saturating_sub(self.bits as u32);
            (value << up) | (value >> down)
        } else {
            value >> 8_u32.saturating_sub(self.bits as u32)
        };
        scaled << self.shift
    }
}

/// Format vérifié des pixels de l'écran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Mot `0x00RRGGBB` (octets bleu, vert, rouge, zéro).
    Bgrx,
    /// Mot `0x00BBGGRR` (octets rouge, vert, bleu, zéro).
    Rgbx,
    /// Canaux placés par masques.
    Masks {
        /// Rouge.
        red: Channel,
        /// Vert.
        green: Channel,
        /// Bleu.
        blue: Channel,
    },
}

impl Format {
    /// Format vérifié de `raw`.
    fn new(raw: RawFormat) -> Result<Self, GeometryError> {
        match raw {
            RawFormat::Bgrx => Ok(Self::Bgrx),
            RawFormat::Rgbx => Ok(Self::Rgbx),
            RawFormat::BltOnly => Err(GeometryError::Format),
            RawFormat::Masks {
                red, green, blue, ..
            } => {
                if red & green != 0 || red & blue != 0 || green & blue != 0 {
                    return Err(GeometryError::Format);
                }
                match (red, green, blue) {
                    (0x00FF_0000, 0x0000_FF00, 0x0000_00FF) => Ok(Self::Bgrx),
                    (0x0000_00FF, 0x0000_FF00, 0x00FF_0000) => Ok(Self::Rgbx),
                    _ => match (Channel::new(red), Channel::new(green), Channel::new(blue)) {
                        (Some(red), Some(green), Some(blue)) => {
                            Ok(Self::Masks { red, green, blue })
                        }
                        _ => Err(GeometryError::Format),
                    },
                }
            }
        }
    }

    /// Mot de l'écran pour le pixel `0xAARRGGBB` ; l'alpha est ignoré, les
    /// bits réservés sont nuls.
    #[must_use]
    pub const fn encode(self, argb: u32) -> u32 {
        let (red, green, blue) = ((argb >> 16) & 0xFF, (argb >> 8) & 0xFF, argb & 0xFF);
        match self {
            Self::Bgrx => argb & 0x00FF_FFFF,
            Self::Rgbx => (blue << 16) | (green << 8) | red,
            Self::Masks {
                red: r,
                green: g,
                blue: b,
            } => r.place(red) | g.place(green) | b.place(blue),
        }
    }
}

/// Géométrie vérifiée d'un tampon d'écran.
///
/// Invariants : dimensions entre 1 et [`MAX_DIMENSION`] ; pas multiple de
/// 4, au moins une ligne, au plus [`MAX_STRIDE`] ; le dernier octet du
/// dernier pixel est dans la mémoire reçue ; tout décalage tient dans
/// 32 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    width: u32,
    height: u32,
    stride: u32,
    format: Format,
}

impl Geometry {
    /// Vérifie un mode reçu.
    ///
    /// # Errors
    ///
    /// [`GeometryError`] : le mode est refusé, rien n'est écrit.
    pub fn new(raw: &RawMode) -> Result<Self, GeometryError> {
        if raw.width == 0
            || raw.height == 0
            || raw.width > MAX_DIMENSION
            || raw.height > MAX_DIMENSION
        {
            return Err(GeometryError::Dimensions);
        }
        let row = raw.width.saturating_mul(PIXEL_BYTES);
        if raw.stride < row || !raw.stride.is_multiple_of(PIXEL_BYTES) || raw.stride > MAX_STRIDE {
            return Err(GeometryError::Stride);
        }
        let format = Format::new(raw.format)?;
        let geometry = Self {
            width: raw.width,
            height: raw.height,
            stride: raw.stride,
            format,
        };
        if u64::from(geometry.bytes()) > raw.bytes {
            return Err(GeometryError::Size);
        }
        Ok(geometry)
    }

    /// Largeur visible, en pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Hauteur, en lignes.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Pas, en octets.
    #[must_use]
    pub const fn stride(&self) -> u32 {
        self.stride
    }

    /// Format des pixels.
    #[must_use]
    pub const fn format(&self) -> Format {
        self.format
    }

    /// Octets du tampon jusqu'au dernier pixel compris : aucun accès ne va
    /// au-delà. Au plus 2³¹.
    #[must_use]
    pub const fn bytes(&self) -> u32 {
        self.stride
            .saturating_mul(self.height.saturating_sub(1))
            .saturating_add(self.width.saturating_mul(PIXEL_BYTES))
    }

    /// Décalage, dans le tampon d'écran, du pixel `(x, y)`.
    pub(crate) const fn target_offset(&self, x: u32, y: u32) -> u32 {
        self.stride
            .saturating_mul(y)
            .saturating_add(x.saturating_mul(PIXEL_BYTES))
    }

    /// Décalage, dans l'image du compositeur (pas = largeur × 4), du pixel
    /// `(x, y)`.
    pub(crate) const fn source_offset(&self, x: u32, y: u32) -> u32 {
        self.width
            .saturating_mul(y)
            .saturating_add(x)
            .saturating_mul(PIXEL_BYTES)
    }
}
