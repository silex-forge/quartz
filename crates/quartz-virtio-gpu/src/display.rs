//! Ce que le périphérique dit de ses sorties : sa configuration, les
//! définitions offertes et l'EDID de l'écran. Tout est hostile.

/// Octets de la configuration lus par [`Config::parse`].
pub const CONFIG_BYTES: usize = 16;
/// Décalage de `events_clear` dans la configuration.
pub const EVENTS_CLEAR: u32 = 4;
/// Événement : les définitions des sorties ont changé.
pub const EVENT_DISPLAY: u32 = 1;
/// Sorties d'un périphérique, au plus.
pub const MAX_SCANOUTS: usize = 16;
/// Capsets demandés au périphérique, au plus : il en annonce une poignée
/// (virgl, virgl2, Venus, contextes natifs…).
pub const MAX_CAPSETS: u32 = 16;
/// Largeur ou hauteur d'une définition, au plus (celle des surfaces de
/// Jaspe).
pub const MAX_DIM: u32 = 16_384;

/// Configuration refusée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigError;

/// La configuration du périphérique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    events: u32,
    scanouts: u32,
    capsets: u32,
}

impl Config {
    /// Lit les [`CONFIG_BYTES`] premiers octets.
    ///
    /// # Errors
    ///
    /// [`ConfigError`] : aucune sortie, ou plus de [`MAX_SCANOUTS`].
    pub fn parse(bytes: &[u8; CONFIG_BYTES]) -> Result<Self, ConfigError> {
        let [e0, e1, e2, e3, _, _, _, _, s0, s1, s2, s3, c0, c1, c2, c3] = *bytes;
        let scanouts = u32::from_le_bytes([s0, s1, s2, s3]);
        if scanouts == 0 || usize::try_from(scanouts).map_or(true, |count| count > MAX_SCANOUTS) {
            return Err(ConfigError);
        }
        Ok(Self {
            events: u32::from_le_bytes([e0, e1, e2, e3]),
            scanouts,
            capsets: u32::from_le_bytes([c0, c1, c2, c3]),
        })
    }

    /// Les définitions ont-elles changé ?
    #[must_use]
    pub const fn display_changed(&self) -> bool {
        self.events & EVENT_DISPLAY != 0
    }

    /// Événements levés, à effacer en les écrivant à [`EVENTS_CLEAR`].
    #[must_use]
    pub const fn events(&self) -> u32 {
        self.events
    }

    /// Nombre de capsets à demander : celui que la carte annonce, borné
    /// par [`MAX_CAPSETS`] (une carte hostile n'en fait pas demander des
    /// milliards).
    #[must_use]
    pub const fn capsets(&self) -> u32 {
        if self.capsets > MAX_CAPSETS {
            MAX_CAPSETS
        } else {
            self.capsets
        }
    }

    /// Nombre de sorties.
    #[must_use]
    pub const fn scanouts(&self) -> u32 {
        self.scanouts
    }
}

/// Une définition : largeur et hauteur, chacune de 1 à [`MAX_DIM`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    width: u32,
    height: u32,
}

impl Mode {
    /// La définition `width` × `height`, si elle est permise.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 || width > MAX_DIM || height > MAX_DIM {
            None
        } else {
            Some(Self { width, height })
        }
    }

    /// Largeur.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Hauteur.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }
}

/// Les définitions des sorties allumées.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayInfo {
    modes: [Option<Mode>; MAX_SCANOUTS],
}

impl DisplayInfo {
    /// Lit les seize entrées qui suivent l'en-tête ; une entrée éteinte ou
    /// de définition impossible est tenue pour absente.
    #[must_use]
    pub fn parse(body: &[u8]) -> Self {
        let mut modes = [None; MAX_SCANOUTS];
        for (mode, entry) in modes.iter_mut().zip(body.chunks_exact(24)) {
            let word = |at: usize| {
                entry.get(at..at.saturating_add(4)).map_or(0, |bytes| {
                    let mut word = [0; 4];
                    word.copy_from_slice(bytes);
                    u32::from_le_bytes(word)
                })
            };
            if word(16) != 0 {
                *mode = Mode::new(word(8), word(12));
            }
        }
        Self { modes }
    }

    /// La définition de la sortie `scanout`, si elle est allumée.
    #[must_use]
    pub fn mode(&self, scanout: u32) -> Option<Mode> {
        usize::try_from(scanout)
            .ok()
            .and_then(|index| self.modes.get(index).copied().flatten())
    }
}

/// Ce que l'EDID d'un écran dit, une fois vérifié.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edid {
    maker: [u8; 3],
    preferred: Option<Mode>,
}

/// En-tête fixe d'un EDID.
const EDID_MAGIC: [u8; 8] = [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0];

impl Edid {
    /// Lit le bloc de base d'un EDID (128 octets, en-tête et somme
    /// vérifiés) ; `None` s'il est faux.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let base = bytes.get(..128)?;
        if base.get(..8)? != EDID_MAGIC {
            return None;
        }
        if base.iter().fold(0_u8, |sum, byte| sum.wrapping_add(*byte)) != 0 {
            return None;
        }
        // Trois lettres de cinq bits, 'A' = 1.
        let id = u16::from_be_bytes([*base.get(8)?, *base.get(9)?]);
        let letter = |shift: u16| {
            let code = (id >> shift) & 0x1F;
            if (1..=26).contains(&code) {
                b'@'.saturating_add(u8::try_from(code).unwrap_or(0))
            } else {
                b'?'
            }
        };
        // Premier descripteur : la définition préférée, si c'en est une
        // (horloge non nulle).
        let timing = base.get(54..72)?;
        let preferred = match timing {
            [c0, c1, h_lo, _, h_hi, v_lo, _, v_hi, ..] if (*c0, *c1) != (0, 0) => Mode::new(
                u32::from(*h_lo) | (u32::from(*h_hi >> 4) << 8),
                u32::from(*v_lo) | (u32::from(*v_hi >> 4) << 8),
            ),
            _ => None,
        };
        Some(Self {
            maker: [letter(10), letter(5), letter(0)],
            preferred,
        })
    }

    /// Les trois lettres du fabricant (`?` pour une lettre impossible).
    #[must_use]
    pub const fn maker(&self) -> [u8; 3] {
        self.maker
    }

    /// La définition préférée de l'écran.
    #[must_use]
    pub const fn preferred(&self) -> Option<Mode> {
        self.preferred
    }
}
