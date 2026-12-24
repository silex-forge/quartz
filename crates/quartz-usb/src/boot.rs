//! Rapports du protocole de démarrage (HID 1.11, annexe B).

use core::fmt;

/// Une touche qui change d'état.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    /// Usage de la page clavier (`0x04` à `0xDF`, modificateurs `0xE0` à
    /// `0xE7`).
    pub usage: u8,
    /// Enfoncée, ou relâchée.
    pub pressed: bool,
}

/// Cases de touches d'un rapport.
const SLOTS: usize = 6;
/// Usage « trop de touches » : le rapport ne dit rien.
const ROLLOVER: u8 = 1;
/// Premier modificateur : bit 0 de l'octet 0.
const FIRST_MODIFIER: u8 = 0xE0;

/// Une case porte-t-elle une touche ? Ni vide, ni erreur (1 à 3), ni
/// modificateur ou au-delà (ils n'ont rien à faire dans les cases).
const fn is_key(usage: u8) -> bool {
    matches!(usage, 0x04..=0xDF)
}

/// Clavier de démarrage : garde les touches tenues et rend les
/// changements d'un rapport à l'autre.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Keyboard {
    modifiers: u8,
    /// Touches tenues, sans double ; 0 pour une case vide.
    held: [u8; SLOTS],
}

impl fmt::Debug for Keyboard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keyboard").finish_non_exhaustive()
    }
}

impl Keyboard {
    /// Clavier sans touche tenue.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            modifiers: 0,
            held: [0; SLOTS],
        }
    }

    /// Prend un rapport (huit octets : modificateurs, réservé, six
    /// touches) et donne à `sink` les changements : modificateurs, puis
    /// relâchements, puis appuis. Un rapport trop court ou qui annonce
    /// trop de touches ne change rien ; un usage qui n'est pas une touche
    /// est ignoré.
    pub fn report(&mut self, bytes: &[u8], sink: &mut impl FnMut(Key)) {
        let [modifiers, _, slots @ ..] = bytes else {
            return;
        };
        let Some(slots) = slots.get(..SLOTS) else {
            return;
        };
        if slots.contains(&ROLLOVER) {
            return;
        }
        let changed = self.modifiers ^ modifiers;
        for bit in 0..8u8 {
            if changed >> bit & 1 != 0 {
                sink(Key {
                    usage: FIRST_MODIFIER | bit,
                    pressed: modifiers >> bit & 1 != 0,
                });
            }
        }
        self.modifiers = *modifiers;
        for held in &mut self.held {
            if *held != 0 && !slots.contains(held) {
                sink(Key {
                    usage: *held,
                    pressed: false,
                });
                *held = 0;
            }
        }
        for usage in slots {
            if is_key(*usage) && !self.held.contains(usage) {
                // Six cases tenues pour six cases reçues : une place
                // existe toujours.
                if let Some(free) = self.held.iter_mut().find(|held| **held == 0) {
                    *free = *usage;
                    sink(Key {
                        usage: *usage,
                        pressed: true,
                    });
                }
            }
        }
    }

    /// Relâche tout ce qui est tenu (périphérique retiré) : modificateurs,
    /// puis touches.
    pub fn release_all(&mut self, sink: &mut impl FnMut(Key)) {
        self.report(&[0; 8], sink);
    }
}

/// Un paquet de souris.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pointer {
    /// Déplacement vers la droite.
    pub dx: i16,
    /// Déplacement vers le haut (le rapport compte vers le bas).
    pub dy: i16,
    /// Molette, telle que le périphérique la compte (positif : vers
    /// l'avant).
    pub wheel: i8,
    /// Boutons tenus : bit 0 gauche, 1 droit, 2 milieu, 3 et 4 les
    /// suivants.
    pub buttons: u8,
}

/// Lit un rapport de souris : boutons, `dx`, `dy`, puis la molette si un
/// quatrième octet est là. `None` s'il a moins de trois octets.
#[must_use]
pub fn mouse(bytes: &[u8]) -> Option<Pointer> {
    let [buttons, dx, dy, rest @ ..] = bytes else {
        return None;
    };
    let wheel = rest.first().copied().unwrap_or(0);
    Some(Pointer {
        dx: i16::from(i8::from_le_bytes([*dx])),
        // De -127 à 128 : tient toujours.
        dy: i16::from(i8::from_le_bytes([*dy])).saturating_neg(),
        wheel: i8::from_le_bytes([wheel]),
        buttons: buttons & 0x1F,
    })
}
