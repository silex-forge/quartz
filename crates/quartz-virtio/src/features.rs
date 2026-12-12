//! Fonctionnalités virtio et leur négociation.
//!
//! Le périphérique offre ; le pilote n'accepte que ce qu'il a écrit. Les
//! descripteurs indirects (`INDIRECT_DESC`) et la file compacte
//! (`RING_PACKED`) ne sont pas réalisés par cette crate : ils ne sont
//! **jamais acceptés**, et un pilote de périphérique ne peut pas les
//! demander (les bits du transport lui sont fermés). Un périphérique ne
//! peut donc pas attendre de la file ce qu'elle ne sait pas faire.

/// Descripteurs indirects : jamais acceptés.
pub const INDIRECT_DESC: u64 = 1 << 28;
/// Suppression des notifications par index (`used_event`, `avail_event`).
pub const EVENT_IDX: u64 = 1 << 29;
/// Périphérique conforme à virtio 1.x : exigé.
pub const VERSION_1: u64 = 1 << 32;
/// Les adresses passent par la traduction de la plate-forme (IOMMU).
pub const ACCESS_PLATFORM: u64 = 1 << 33;
/// File compacte : jamais acceptée.
pub const RING_PACKED: u64 = 1 << 34;

/// Bits du transport que cette crate sait honorer.
pub const SUPPORTED_TRANSPORT: u64 = VERSION_1 | EVENT_IDX | ACCESS_PLATFORM;

/// Bits propres à chaque type de périphérique : 0 à 23 et 50 à 63. Les
/// bits 24 à 49 appartiennent à la file et au transport.
pub const DEVICE_BITS: u64 = 0x00FF_FFFF | !((1 << 50) - 1);

/// Ensemble de fonctionnalités (64 bits : la norme n'en définit pas
/// au-delà).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Features(u64);

impl Features {
    /// Ensemble des bits de `bits`.
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// Ensemble lu en deux moitiés de 32 bits (sélecteurs 0 et 1 du
    /// transport).
    #[must_use]
    pub const fn from_halves(low: u32, high: u32) -> Self {
        Self((low as u64) | ((high as u64) << 32))
    }

    /// Les 64 bits.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// Moitié basse (sélecteur 0).
    #[must_use]
    pub const fn low(self) -> u32 {
        let [b0, b1, b2, b3, ..] = self.0.to_le_bytes();
        u32::from_le_bytes([b0, b1, b2, b3])
    }

    /// Moitié haute (sélecteur 1).
    #[must_use]
    pub const fn high(self) -> u32 {
        let [_, _, _, _, b4, b5, b6, b7] = self.0.to_le_bytes();
        u32::from_le_bytes([b4, b5, b6, b7])
    }

    /// Tous les bits de `mask` sont-ils présents ?
    #[must_use]
    pub const fn has(self, mask: u64) -> bool {
        self.0 & mask == mask
    }
}

/// Raison d'un refus de négociation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NegotiationError {
    /// Le périphérique n'offre pas `VERSION_1` : interface d'avant la
    /// norme, non prise en charge.
    Legacy,
    /// Le pilote de périphérique demande un bit du transport : erreur du
    /// pilote, pas du périphérique.
    Wanted,
}

/// Fonctionnalités à accepter : ce que le périphérique offre, parmi ce que
/// le pilote de périphérique veut (`wanted`, bits propres au type) et ce
/// que le transport sait honorer ([`SUPPORTED_TRANSPORT`]).
///
/// # Errors
///
/// [`NegotiationError::Legacy`] sans `VERSION_1` ;
/// [`NegotiationError::Wanted`] si `wanted` sort de [`DEVICE_BITS`].
pub const fn negotiate(offered: Features, wanted: Features) -> Result<Features, NegotiationError> {
    if wanted.0 & !DEVICE_BITS != 0 {
        return Err(NegotiationError::Wanted);
    }
    if offered.0 & VERSION_1 == 0 {
        return Err(NegotiationError::Legacy);
    }
    Ok(Features(offered.0 & (wanted.0 | SUPPORTED_TRANSPORT)))
}
