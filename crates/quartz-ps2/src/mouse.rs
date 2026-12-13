//! Souris PS/2 : paquets de trois octets, de quatre avec molette, de quatre
//! avec molette et cinq boutons.
//!
//! Le flux est hostile par défaut : tout octet est accepté, et un mouvement
//! rendu reste dans la plage de neuf bits du protocole.
//!
//! Resynchronisation, et sa limite : le premier octet d'un paquet a toujours
//! son bit 3 à un ; un premier octet qui ne l'a pas est sauté. Cela ne
//! suffit pas à retrouver le début d'un paquet quand les octets de mouvement
//! ont eux aussi ce bit : le pilote appelle [`Decoder::reset`] après un
//! silence entre deux octets d'un même paquet, ce qui borne le décalage.

/// Protocole parlé par la souris, d'après son identifiant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// Trois octets, trois boutons (identifiant 0).
    Standard,
    /// Quatre octets, molette (identifiant 3).
    Wheel,
    /// Quatre octets, molette sur quatre bits et cinq boutons
    /// (identifiant 4).
    FiveButton,
}

impl Protocol {
    /// Longueur d'un paquet, en octets.
    #[must_use]
    pub const fn packet_len(self) -> u8 {
        match self {
            Self::Standard => 3,
            Self::Wheel | Self::FiveButton => 4,
        }
    }
}

/// Boutons tenus : bit 0 gauche, 1 droit, 2 milieu, 3 quatrième,
/// 4 cinquième.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Buttons(u8);

impl Buttons {
    /// Les cinq bits.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Bouton gauche.
    #[must_use]
    pub const fn left(self) -> bool {
        self.0 & 1 != 0
    }

    /// Bouton droit.
    #[must_use]
    pub const fn right(self) -> bool {
        self.0 & 2 != 0
    }

    /// Bouton du milieu.
    #[must_use]
    pub const fn middle(self) -> bool {
        self.0 & 4 != 0
    }

    /// Quatrième bouton.
    #[must_use]
    pub const fn fourth(self) -> bool {
        self.0 & 8 != 0
    }

    /// Cinquième bouton.
    #[must_use]
    pub const fn fifth(self) -> bool {
        self.0 & 16 != 0
    }
}

/// Un paquet décodé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Motion {
    /// Déplacement horizontal, de −256 à 255, positif vers la droite.
    pub dx: i16,
    /// Déplacement vertical, de −256 à 255, positif **vers le haut** (le
    /// sens du protocole ; l'écran compte dans l'autre sens).
    pub dy: i16,
    /// Molette : crans, positif quand elle tourne vers l'utilisateur.
    pub wheel: i8,
    /// Boutons tenus.
    pub buttons: Buttons,
    /// La souris a signalé un débordement : `dx` et `dy` sont nuls.
    pub overflowed: bool,
}

/// Décodeur des paquets d'une souris.
#[derive(Debug, Clone)]
pub struct Decoder {
    protocol: Protocol,
    packet: [u8; 4],
    filled: u8,
    anomalies: u32,
}

impl Decoder {
    /// Décodeur au début d'un paquet.
    #[must_use]
    pub const fn new(protocol: Protocol) -> Self {
        Self {
            protocol,
            packet: [0; 4],
            filled: 0,
            anomalies: 0,
        }
    }

    /// Protocole courant.
    #[must_use]
    pub const fn protocol(&self) -> Protocol {
        self.protocol
    }

    /// Change de protocole (après la détection de la molette) ; le paquet
    /// en cours est abandonné.
    pub fn set_protocol(&mut self, protocol: Protocol) {
        self.protocol = protocol;
        self.filled = 0;
    }

    /// Abandonne le paquet en cours. À appeler après un silence entre deux
    /// octets d'un même paquet.
    pub fn reset(&mut self) {
        self.filled = 0;
    }

    /// Nombre d'anomalies vues (premier octet sans son bit de
    /// synchronisation, débordement, bits réservés) ; plafonné.
    #[must_use]
    pub const fn anomalies(&self) -> u32 {
        self.anomalies
    }

    /// Un paquet est-il commencé et pas fini ? Le pilote s'en sert pour
    /// appeler [`Decoder::reset`] après un silence.
    #[must_use]
    pub const fn in_packet(&self) -> bool {
        self.filled != 0
    }

    /// Donne un octet reçu de la souris ; rend le paquet qu'il termine.
    pub fn feed(&mut self, byte: u8) -> Option<Motion> {
        if self.filled == 0 && byte & 0x08 == 0 {
            self.anomaly();
            return None;
        }
        if let Some(slot) = self.packet.get_mut(usize::from(self.filled)) {
            *slot = byte;
        }
        self.filled = self.filled.saturating_add(1);
        if self.filled < self.protocol.packet_len() {
            return None;
        }
        self.filled = 0;
        self.decode()
    }

    fn anomaly(&mut self) {
        self.anomalies = self.anomalies.saturating_add(1);
    }

    fn decode(&mut self) -> Option<Motion> {
        let [first, x, y, extra] = self.packet;
        let mut buttons = first & 0b111;
        let wheel = match self.protocol {
            Protocol::Standard => 0,
            Protocol::Wheel => i8::from_le_bytes([extra]),
            Protocol::FiveButton => {
                if extra & 0b1100_0000 != 0 {
                    self.anomaly();
                    return None;
                }
                buttons |= (extra & 0b0011_0000) >> 1;
                // Quatre bits en complément à deux : le bit 3 est le signe.
                let nibble = extra & 0x0F;
                i8::from_le_bytes([if nibble & 0x08 == 0 {
                    nibble
                } else {
                    nibble | 0xF0
                }])
            }
        };
        let overflowed = first & 0b1100_0000 != 0;
        if overflowed {
            self.anomaly();
        }
        let (dx, dy) = if overflowed {
            (0, 0)
        } else {
            (
                nine_bits(first & 0x10 != 0, x),
                nine_bits(first & 0x20 != 0, y),
            )
        };
        Some(Motion {
            dx,
            dy,
            wheel,
            buttons: Buttons(buttons),
            overflowed,
        })
    }
}

/// Entier de neuf bits en complément à deux : `negative` est le bit de
/// signe, `low` les huit bits de poids faible.
fn nine_bits(negative: bool, low: u8) -> i16 {
    i16::from_le_bytes([low, if negative { 0xFF } else { 0x00 }])
}
