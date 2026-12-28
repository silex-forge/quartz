//! Logique pure de l'espace de configuration PCI : en-têtes, BAR et leur
//! taille, capacités, MSI, MSI-X, adresses ECAM.
//!
//! Cette crate ne fait aucune entrée-sortie : le gestionnaire de
//! périphériques réalise [`ConfigAccess`] sur la page ECAM d'une fonction.
//!
//! Une fonction PCI est **hostile par défaut**. Garanties, vérifiées par les
//! campagnes de `tests/fuzz.rs`, quel que soit le contenu de l'espace de
//! configuration et même s'il change d'une lecture à l'autre :
//!
//! - aucune panique, et un nombre borné de lectures (la chaîne des
//!   capacités ne passe jamais deux fois par le même décalage, donc compte
//!   au plus [`MAX_CAPABILITIES`] entrées) ;
//! - chaque registre est lu une fois, puis sa copie est vérifiée et
//!   utilisée ;
//! - un BAR accepté a une taille puissance de deux, une adresse alignée sur
//!   elle et une fin qui ne déborde pas ; une table MSI-X acceptée tient
//!   dans un BAR mémoire accepté, sans recouvrir ses bits en attente ;
//! - la mesure des BAR coupe le décodage, puis rend à la commande et aux
//!   BAR leur valeur ; elle n'écrit jamais dans le registre de statut.
//!
//! [`scan`] parcourt les bus d'un segment en suivant les ponts, sans jamais
//! visiter un bus deux fois.
//!
//! Hors de cette crate pour l'instant : les capacités étendues (au-delà de
//! 256 octets) et les fenêtres des ponts.
#![no_std]
#![forbid(unsafe_code)]

/// Marque lue dans l'image de démarrage : `essai-leurre` prend la carte VGA de
/// QEMU pour une carte Intel, aucun binaire qui l'active n'est livrable.
#[cfg(feature = "essai-leurre")]
#[used]
static TEST_BUILD: [u8; 43] = *b"QUARTZ-TEST-BUILD: quartz-pci essai-leurre\n";

#[cfg(feature = "essai-leurre")]
pub mod decoy;

/// Accès à l'espace de configuration **d'une** fonction.
///
/// `offset` est un multiple de 4 inférieur à 256 : cette crate n'en demande
/// pas d'autre. La réalisation n'a pas à faire confiance à cette promesse.
pub trait ConfigAccess {
    /// Lit le registre de 32 bits à `offset`.
    fn read(&mut self, offset: u16) -> u32;
    /// Écrit le registre de 32 bits à `offset`.
    fn write(&mut self, offset: u16, value: u32);
}

/// Nombre maximal de capacités d'une fonction : une par mot de 32 bits
/// entre la fin de l'en-tête (`0x40`) et la fin de l'espace (`0x100`).
pub const MAX_CAPABILITIES: usize = 48;

const COMMAND: u16 = 0x04;
const BAR0: u16 = 0x10;
const CAPABILITIES_POINTER: u16 = 0x34;
/// Bit « liste de capacités » du registre de statut.
const STATUS_CAPABILITIES: u16 = 0x0010;
/// Bits de décodage des ports et de la mémoire du registre de commande.
const COMMAND_DECODE: u16 = 0x0003;
/// Le décodage de la mémoire seule, dans le mot de commande et de statut.
const COMMAND_MEMORY: u32 = 1 << 1;
const CAPABILITY_MSI: u8 = 0x05;
const CAPABILITY_MSIX: u8 = 0x11;
/// Taille de l'espace de configuration lu ici.
const SPACE: u16 = 0x100;

/// Raison de refuser une fonction ou une plage ECAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Aucune fonction à cette adresse (fabricant `FFFF` ou `0000`).
    Absent,
    /// Type d'en-tête inconnu (ni point final, ni pont PCI-PCI).
    HeaderType(u8),
    /// BAR mémoire de type réservé, à cet emplacement.
    BarType(u8),
    /// BAR dont les bits inscriptibles ne forment pas une taille puissance
    /// de deux.
    BarMask(u8),
    /// BAR de 64 bits dans le dernier emplacement.
    BarTruncated(u8),
    /// BAR dont l'adresse n'est pas alignée sur la taille, ou dont la fin
    /// déborde.
    BarRange(u8),
    /// Pointeur de capacité vers l'en-tête (avant `0x40`).
    CapabilityPointer(u8),
    /// Chaîne de capacités qui boucle.
    CapabilityLoop,
    /// La capacité donnée n'est pas celle que la fonction analyse.
    CapabilityKind,
    /// Capacité, à ce décalage, qui dépasse la fin de l'espace.
    CapabilityTruncated(u8),
    /// MSI qui annonce plus de 32 vecteurs.
    MsiVectors,
    /// Table MSI-X ou bits en attente dans un BAR absent ou de ports.
    MsiXBar,
    /// Table MSI-X ou bits en attente qui dépassent leur BAR.
    MsiXRange,
    /// Table MSI-X et bits en attente qui se recouvrent.
    MsiXOverlap,
    /// Plage ECAM incohérente.
    Ecam,
}

// --- Adresses ------------------------------------------------------------

/// Adresse d'une fonction dans un segment : bus, périphérique, fonction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Address {
    bus: u8,
    device: u8,
    function: u8,
}

impl Address {
    /// Adresse, si `device < 32` et `function < 8`.
    #[must_use]
    pub const fn new(bus: u8, device: u8, function: u8) -> Option<Self> {
        if device < 32 && function < 8 {
            Some(Self {
                bus,
                device,
                function,
            })
        } else {
            None
        }
    }

    /// Bus.
    #[must_use]
    pub const fn bus(self) -> u8 {
        self.bus
    }

    /// Périphérique, de 0 à 31.
    #[must_use]
    pub const fn device(self) -> u8 {
        self.device
    }

    /// Fonction, de 0 à 7.
    #[must_use]
    pub const fn function(self) -> u8 {
        self.function
    }
}

/// Plage ECAM d'un segment, telle que la décrit une entrée du MCFG.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ecam {
    base: u64,
    segment: u16,
    first_bus: u8,
    last_bus: u8,
}

impl Ecam {
    /// Plage ECAM. `base` est l'adresse du bus 0 du segment, même quand
    /// `first_bus` n'est pas nul (c'est la convention du MCFG).
    ///
    /// # Errors
    ///
    /// [`Error::Ecam`] si les bus sont inversés, si `base` n'est pas alignée
    /// sur une page, ou si la plage déborde de l'espace d'adressage.
    pub const fn new(base: u64, segment: u16, first_bus: u8, last_bus: u8) -> Result<Self, Error> {
        // Fin de la plage : base + (dernier bus + 1) Mio.
        let end = ((last_bus as u64).saturating_add(1)) << 20;
        if first_bus > last_bus || base & 0xFFF != 0 || base.checked_add(end).is_none() {
            return Err(Error::Ecam);
        }
        Ok(Self {
            base,
            segment,
            first_bus,
            last_bus,
        })
    }

    /// Segment.
    #[must_use]
    pub const fn segment(self) -> u16 {
        self.segment
    }

    /// Adresse physique et longueur de la plage à projeter.
    #[must_use]
    pub const fn region(self) -> (u64, u64) {
        let start = self.base.saturating_add((self.first_bus as u64) << 20);
        let buses = (self.last_bus as u64)
            .saturating_sub(self.first_bus as u64)
            .saturating_add(1);
        (start, buses << 20)
    }

    /// Adresse physique de la page de configuration d'une fonction, si son
    /// bus est dans la plage.
    #[must_use]
    pub const fn function_base(self, address: Address) -> Option<u64> {
        if address.bus < self.first_bus || address.bus > self.last_bus {
            return None;
        }
        let offset = (address.bus as u64) << 20
            | (address.device as u64) << 15
            | (address.function as u64) << 12;
        self.base.checked_add(offset)
    }
}

// --- En-tête -------------------------------------------------------------

/// Classe d'une fonction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Class {
    /// Classe de base.
    pub base: u8,
    /// Sous-classe.
    pub sub: u8,
    /// Interface de programmation.
    pub interface: u8,
}

/// Ce qui dépend du type d'en-tête.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Point final (type 0).
    Endpoint {
        /// Fabricant du sous-système.
        subsystem_vendor: u16,
        /// Identifiant du sous-système.
        subsystem: u16,
    },
    /// Pont PCI-PCI (type 1). Les numéros de bus sont rendus tels quels :
    /// le parcours des bus les vérifiera.
    Bridge {
        /// Bus du côté amont.
        primary: u8,
        /// Bus du côté aval.
        secondary: u8,
        /// Dernier bus derrière le pont.
        subordinate: u8,
    },
}

impl Kind {
    /// Nombre d'emplacements de BAR de ce type d'en-tête.
    const fn bar_slots(self) -> u8 {
        match self {
            Self::Endpoint { .. } => 6,
            Self::Bridge { .. } => 2,
        }
    }
}

/// En-tête d'une fonction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Fabricant.
    pub vendor: u16,
    /// Identifiant du périphérique.
    pub device: u16,
    /// Registre de commande.
    pub command: u16,
    /// Registre de statut.
    pub status: u16,
    /// Révision.
    pub revision: u8,
    /// Classe.
    pub class: Class,
    /// Le périphérique a plusieurs fonctions.
    pub multifunction: bool,
    /// Champs propres au type d'en-tête.
    pub kind: Kind,
    /// Ligne d'interruption héritée (écrite par le micrologiciel).
    pub interrupt_line: u8,
    /// Broche d'interruption héritée (0 : aucune).
    pub interrupt_pin: u8,
}

/// Lit l'en-tête d'une fonction.
///
/// # Errors
///
/// [`Error::Absent`] sans fonction à cette adresse (après une seule
/// lecture) ; [`Error::HeaderType`] pour un type d'en-tête inconnu.
pub fn header(config: &mut impl ConfigAccess) -> Result<Header, Error> {
    let [vendor_low, vendor_high, device_low, device_high] = config.read(0x00).to_le_bytes();
    let vendor = u16::from_le_bytes([vendor_low, vendor_high]);
    if vendor == 0xFFFF || vendor == 0x0000 {
        return Err(Error::Absent);
    }
    let [command_low, command_high, status_low, status_high] = config.read(COMMAND).to_le_bytes();
    let [revision, interface, sub, base] = config.read(0x08).to_le_bytes();
    let [_, _, header_type, _] = config.read(0x0C).to_le_bytes();
    let kind = match header_type & 0x7F {
        0 => {
            let [vendor_low, vendor_high, id_low, id_high] = config.read(0x2C).to_le_bytes();
            Kind::Endpoint {
                subsystem_vendor: u16::from_le_bytes([vendor_low, vendor_high]),
                subsystem: u16::from_le_bytes([id_low, id_high]),
            }
        }
        1 => {
            let [primary, secondary, subordinate, _] = config.read(0x18).to_le_bytes();
            Kind::Bridge {
                primary,
                secondary,
                subordinate,
            }
        }
        other => return Err(Error::HeaderType(other)),
    };
    let [interrupt_line, interrupt_pin, _, _] = config.read(0x3C).to_le_bytes();
    Ok(Header {
        vendor,
        device: u16::from_le_bytes([device_low, device_high]),
        command: u16::from_le_bytes([command_low, command_high]),
        status: u16::from_le_bytes([status_low, status_high]),
        revision,
        class: Class {
            base,
            sub,
            interface,
        },
        multifunction: header_type & 0x80 != 0,
        kind,
        interrupt_line,
        interrupt_pin,
    })
}

// --- BAR -----------------------------------------------------------------

/// Nature d'un BAR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarKind {
    /// Ports d'entrée-sortie.
    Io,
    /// Mémoire, adresse de 32 bits.
    Memory32,
    /// Mémoire, adresse de 64 bits (deux emplacements).
    Memory64,
}

/// Un BAR accepté : taille puissance de deux, adresse alignée sur elle, fin
/// qui ne déborde pas (ni de 2³² pour les ports et la mémoire de 32 bits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    /// Nature.
    pub kind: BarKind,
    /// Adresse posée par le micrologiciel (0 : aucune).
    pub address: u64,
    /// Taille en octets.
    pub size: u64,
    /// Mémoire sans effet de bord à la lecture.
    pub prefetchable: bool,
}

/// Mesure les BAR d'une fonction.
///
/// Le décodage des ports et de la mémoire est coupé pendant la mesure, puis
/// la commande et chaque BAR retrouvent leur valeur, même en cas de refus.
/// L'appelant ne doit pas mesurer une fonction dont un pilote se sert.
///
/// # Errors
///
/// [`Error::BarType`], [`Error::BarMask`], [`Error::BarTruncated`] ou
/// [`Error::BarRange`], avec l'emplacement fautif.
pub fn bars(config: &mut impl ConfigAccess, header: &Header) -> Result<[Option<Bar>; 6], Error> {
    // La moitié haute du mot est le statut, effacé par l'écriture d'un un :
    // on n'y écrit que des zéros.
    config.write(COMMAND, u32::from(header.command & !COMMAND_DECODE));
    let outcome = measure(config, header.kind.bar_slots());
    config.write(COMMAND, u32::from(header.command));
    outcome
}

fn measure(config: &mut impl ConfigAccess, slots: u8) -> Result<[Option<Bar>; 6], Error> {
    let mut found = [None; 6];
    let mut slot = 0_u8;
    while slot < slots {
        let offset = BAR0.saturating_add(u16::from(slot).saturating_mul(4));
        let low = config.read(offset);
        let wide = low & 0b111 == 0b100;
        let bar = if wide {
            if slot.saturating_add(1) >= slots {
                return Err(Error::BarTruncated(slot));
            }
            let next = offset.saturating_add(4);
            let high = config.read(next);
            config.write(offset, u32::MAX);
            config.write(next, u32::MAX);
            let mask = u64::from(config.read(next)) << 32 | u64::from(config.read(offset));
            config.write(offset, low);
            config.write(next, high);
            decode(slot, u64::from(high) << 32 | u64::from(low), mask)?
        } else {
            config.write(offset, u32::MAX);
            let mask = config.read(offset);
            config.write(offset, low);
            decode(slot, u64::from(low), u64::from(mask))?
        };
        if let Some(entry) = found.get_mut(usize::from(slot)) {
            *entry = bar;
        }
        slot = slot.saturating_add(if wide { 2 } else { 1 });
    }
    Ok(found)
}

/// Interprète un BAR : `value` est sa valeur d'origine, `mask` ce qu'il
/// rend après l'écriture de uns (sur 64 bits pour un BAR large).
fn decode(slot: u8, value: u64, mask: u64) -> Result<Option<Bar>, Error> {
    const LIMIT_32: u64 = 1 << 32;
    let (kind, flags, limit) = if value & 1 == 1 {
        (BarKind::Io, 0b11_u64, LIMIT_32)
    } else {
        match (value >> 1) & 0b11 {
            0b00 => (BarKind::Memory32, 0b1111, LIMIT_32),
            0b10 => (BarKind::Memory64, 0b1111, u64::MAX),
            _ => return Err(Error::BarType(slot)),
        }
    };
    let mut writable = mask & !flags;
    if kind != BarKind::Memory64 {
        writable &= LIMIT_32.wrapping_sub(1);
    }
    if writable == 0 {
        // Emplacement non réalisé.
        return Ok(None);
    }
    // Hors d'un BAR large, les bits au-dessus du registre comptent comme
    // inscriptibles ; pour les ports, la norme permet aussi de câbler à zéro
    // les seize bits hauts.
    let mut extended = writable;
    if kind != BarKind::Memory64 {
        extended |= !LIMIT_32.wrapping_sub(1);
    }
    if kind == BarKind::Io && writable >> 16 == 0 {
        extended |= !0xFFFF;
    }
    // Taille : complément des bits inscriptibles, plus un. Des bits
    // inscriptibles contigus jusqu'en haut donnent une puissance de deux.
    let size = (!extended).wrapping_add(1);
    if !size.is_power_of_two() {
        return Err(Error::BarMask(slot));
    }
    let address = if kind == BarKind::Memory64 {
        value & !flags
    } else {
        value & !flags & LIMIT_32.wrapping_sub(1)
    };
    let aligned = address & size.wrapping_sub(1) == 0;
    match address.checked_add(size) {
        Some(end) if aligned && end <= limit => Ok(Some(Bar {
            kind,
            address,
            size,
            prefetchable: kind != BarKind::Io && value & 0b1000 != 0,
        })),
        _ => Err(Error::BarRange(slot)),
    }
}

// --- Capacités -----------------------------------------------------------

/// Une capacité : son identifiant et son décalage dans l'espace de
/// configuration (multiple de 4, au moins `0x40`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability {
    /// Identifiant (`0x05` MSI, `0x09` propre au fabricant, `0x11` MSI-X…).
    pub id: u8,
    /// Décalage.
    pub offset: u8,
}

/// Capacités d'une fonction, dans l'ordre de la chaîne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    items: [Capability; MAX_CAPABILITIES],
    len: usize,
}

impl Capabilities {
    /// Nombre de capacités.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Aucune capacité.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Les capacités, dans l'ordre de la chaîne.
    pub fn iter(&self) -> impl Iterator<Item = Capability> + '_ {
        self.items.iter().take(self.len).copied()
    }

    /// Première capacité d'identifiant `id`.
    #[must_use]
    pub fn find(&self, id: u8) -> Option<Capability> {
        self.iter().find(|capability| capability.id == id)
    }
}

/// Parcourt la chaîne des capacités.
///
/// # Errors
///
/// [`Error::CapabilityPointer`] si un pointeur vise l'en-tête,
/// [`Error::CapabilityLoop`] si la chaîne repasse par une capacité.
pub fn capabilities(
    config: &mut impl ConfigAccess,
    header: &Header,
) -> Result<Capabilities, Error> {
    let mut list = Capabilities {
        items: [Capability { id: 0, offset: 0 }; MAX_CAPABILITIES],
        len: 0,
    };
    if header.status & STATUS_CAPABILITIES == 0 {
        return Ok(list);
    }
    // Une capacité par mot de 32 bits : un bit par mot déjà vu. Le plafond
    // du tableau ne suffit pas : une fonction dont les réponses changent
    // peut repasser par une capacité puis finir la chaîne.
    let mut seen = 0_u64;
    let [first, ..] = config.read(CAPABILITIES_POINTER).to_le_bytes();
    let mut pointer = first & 0xFC;
    while pointer != 0 {
        if pointer < 0x40 {
            return Err(Error::CapabilityPointer(pointer));
        }
        let bit = 1_u64.rotate_left(u32::from(pointer >> 2));
        let (Some(entry), true) = (list.items.get_mut(list.len), seen & bit == 0) else {
            return Err(Error::CapabilityLoop);
        };
        seen |= bit;
        let [id, next, ..] = config.read(u16::from(pointer)).to_le_bytes();
        *entry = Capability {
            id,
            offset: pointer,
        };
        list.len = list.len.saturating_add(1);
        pointer = next & 0xFC;
    }
    Ok(list)
}

/// Vérifie qu'une capacité de `len` octets tient dans l'espace.
fn fits(capability: Capability, len: u16) -> Result<(), Error> {
    if u16::from(capability.offset).saturating_add(len) > SPACE {
        return Err(Error::CapabilityTruncated(capability.offset));
    }
    Ok(())
}

/// Mot de contrôle d'une capacité (ses octets 2 et 3).
fn control(config: &mut impl ConfigAccess, capability: Capability) -> u16 {
    let [_, _, low, high] = config.read(u16::from(capability.offset)).to_le_bytes();
    u16::from_le_bytes([low, high])
}

// --- MSI -----------------------------------------------------------------

/// Capacité MSI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Msi {
    /// Décalage de la capacité.
    pub offset: u8,
    /// Nombre de vecteurs que la fonction peut demander : 1, 2, 4, 8, 16
    /// ou 32.
    pub max_vectors: u8,
    /// Adresse de message sur 64 bits.
    pub address64: bool,
    /// Masquage par vecteur.
    pub maskable: bool,
}

/// Lit une capacité MSI.
///
/// # Errors
///
/// [`Error::CapabilityKind`] si ce n'est pas une capacité MSI,
/// [`Error::MsiVectors`] si elle annonce plus de 32 vecteurs,
/// [`Error::CapabilityTruncated`] si elle dépasse la fin de l'espace.
pub fn msi(config: &mut impl ConfigAccess, capability: Capability) -> Result<Msi, Error> {
    if capability.id != CAPABILITY_MSI {
        return Err(Error::CapabilityKind);
    }
    fits(capability, 10)?;
    let control = control(config, capability);
    let address64 = control & 0x0080 != 0;
    let maskable = control & 0x0100 != 0;
    fits(
        capability,
        match (address64, maskable) {
            (false, false) => 10,
            (true, false) => 14,
            (false, true) => 20,
            (true, true) => 24,
        },
    )?;
    let max_vectors = match (control >> 1) & 0b111 {
        0 => 1,
        1 => 2,
        2 => 4,
        3 => 8,
        4 => 16,
        5 => 32,
        _ => return Err(Error::MsiVectors),
    };
    Ok(Msi {
        offset: capability.offset,
        max_vectors,
        address64,
        maskable,
    })
}

// --- MSI-X ---------------------------------------------------------------

/// Emplacement d'une structure MSI-X : un BAR et un décalage dans ce BAR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    /// Emplacement du BAR, de 0 à 5.
    pub bar: u8,
    /// Décalage dans le BAR, multiple de 8.
    pub offset: u32,
}

/// Capacité MSI-X acceptée : la table et les bits en attente tiennent dans
/// des BAR mémoire acceptés et ne se recouvrent pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MsiX {
    /// Décalage de la capacité.
    pub offset: u8,
    /// Nombre d'entrées de la table, de 1 à 2 048.
    pub table_size: u16,
    /// Table des vecteurs (16 octets par entrée).
    pub table: Location,
    /// Bits en attente (un mot de 64 bits par 64 entrées).
    pub pending: Location,
}

/// Lit une capacité MSI-X et la vérifie contre les BAR de la fonction.
///
/// # Errors
///
/// [`Error::CapabilityKind`], [`Error::CapabilityTruncated`],
/// [`Error::MsiXBar`], [`Error::MsiXRange`] ou [`Error::MsiXOverlap`].
pub fn msix(
    config: &mut impl ConfigAccess,
    capability: Capability,
    bars: &[Option<Bar>; 6],
) -> Result<MsiX, Error> {
    if capability.id != CAPABILITY_MSIX {
        return Err(Error::CapabilityKind);
    }
    fits(capability, 12)?;
    let base = u16::from(capability.offset);
    // Onze bits : de 1 à 2 048 entrées.
    let table_size = (control(config, capability) & 0x07FF).saturating_add(1);
    let entries = u64::from(table_size);
    let table = locate(config.read(base.saturating_add(4)));
    let pending = locate(config.read(base.saturating_add(8)));
    let table_end = end_in_bar(bars, table, entries.saturating_mul(16))?;
    let pending_end = end_in_bar(bars, pending, entries.div_ceil(64).saturating_mul(8))?;
    if table.bar == pending.bar
        && u64::from(table.offset) < pending_end
        && u64::from(pending.offset) < table_end
    {
        return Err(Error::MsiXOverlap);
    }
    Ok(MsiX {
        offset: capability.offset,
        table_size,
        table,
        pending,
    })
}

/// Sépare un registre « décalage et BAR » : trois bits de BAR, le reste de
/// décalage.
fn locate(register: u32) -> Location {
    let [low, ..] = register.to_le_bytes();
    Location {
        bar: low & 0b111,
        offset: register & !0b111,
    }
}

/// Fin, dans son BAR, d'une structure de `len` octets ; refusée si le BAR
/// manque, s'il est de ports, ou si elle en dépasse.
fn end_in_bar(bars: &[Option<Bar>; 6], location: Location, len: u64) -> Result<u64, Error> {
    let bar = match bars.get(usize::from(location.bar)) {
        Some(Some(bar)) if bar.kind != BarKind::Io => bar,
        _ => return Err(Error::MsiXBar),
    };
    let end = u64::from(location.offset).saturating_add(len);
    if end > bar.size {
        return Err(Error::MsiXRange);
    }
    Ok(end)
}

// --- Vue d'ensemble ------------------------------------------------------

/// Tout ce que l'espace de configuration dit d'une fonction acceptée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Function {
    /// En-tête.
    pub header: Header,
    /// BAR, par emplacement.
    pub bars: [Option<Bar>; 6],
    /// Capacités.
    pub capabilities: Capabilities,
    /// Première capacité MSI.
    pub msi: Option<Msi>,
    /// Première capacité MSI-X.
    pub msix: Option<MsiX>,
}

/// Analyse une fonction entière : en-tête, BAR, capacités, MSI, MSI-X.
///
/// # Errors
///
/// La première incohérence rencontrée : une fonction qui ment sur un point
/// est refusée en entier.
pub fn inspect(config: &mut impl ConfigAccess) -> Result<Function, Error> {
    let header = header(config)?;
    let bars = bars(config, &header)?;
    let capabilities = capabilities(config, &header)?;
    let msi = capabilities
        .find(CAPABILITY_MSI)
        .map(|capability| msi(config, capability))
        .transpose()?;
    let msix = capabilities
        .find(CAPABILITY_MSIX)
        .map(|capability| msix(config, capability, &bars))
        .transpose()?;
    Ok(Function {
        header,
        bars,
        capabilities,
        msi,
        msix,
    })
}

// --- Parcours des bus ------------------------------------------------------

/// Accès aux espaces de configuration des fonctions d'un segment.
pub trait Segment {
    /// Registre de 32 bits à `offset` (multiple de 4 inférieur à 256) de la
    /// fonction `address` ; tout à un si rien ne répond.
    fn read(&mut self, address: Address, offset: u16) -> u32;
}

/// Une fonction trouvée par [`scan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    /// Où elle est.
    pub address: Address,
    /// Son en-tête, lu une fois.
    pub header: Header,
}

/// L'espace de configuration d'une fonction d'un segment, en lecture : le
/// parcours n'écrit rien.
struct ReadOnly<'a, S> {
    segment: &'a mut S,
    address: Address,
}

impl<S: Segment> ConfigAccess for ReadOnly<'_, S> {
    fn read(&mut self, offset: u16) -> u32 {
        self.segment.read(self.address, offset)
    }

    fn write(&mut self, _: u16, _: u32) {}
}

// --- Carte d'affichage allumée ---------------------------------------------

/// Octets de registres prêtés d'une carte adoptée, au début de son BAR 0.
/// La taille du BAR n'est pas mesurée (la mesure éteint l'écran) : c'est
/// la liste des cartes adoptables qui répond de ce que ces octets sont bien des registres.
pub const ADOPTED_BYTES: u64 = 2 << 20;

/// Les seules cartes qui s'adoptent (fabricant, puce) : les cartes Intel
/// intégrées dont `quartz-igd` sait lire les registres.
const ADOPTABLE: [(u16, u16); 2] = [(0x8086, 0x7D51), (0x8086, 0x7D55)];
/// Leur classe : compatible VGA.
const CLASS_VGA: u32 = 0x03_00_00;
/// La seule carte d'affichage qui se met en service : virtio-gpu, que son
/// pilote remet à zéro lui-même (virtio 1.3, 5.7 : 0x1040 + 16).
const VIRTIO_GPU: (u16, u16) = (0x1AF4, 0x1050);
/// Classe de base des cartes d'affichage.
const CLASS_DISPLAY: u32 = 3;

/// Ce qui dit de quelle fonction il s'agit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// Fabricant.
    pub vendor: u16,
    /// Puce.
    pub device: u16,
    /// Classe, sous-classe et interface, sur 24 bits.
    pub class: u32,
}

impl Identity {
    /// Vrai si la fonction peut être en train d'afficher l'image du
    /// micrologiciel : une carte d'affichage, hors virtio-gpu.
    const fn may_be_lit(self) -> bool {
        self.class >> 16 == CLASS_DISPLAY
            && !(self.vendor == VIRTIO_GPU.0 && self.device == VIRTIO_GPU.1)
    }
}

impl Header {
    const fn identity(&self) -> Identity {
        let Class {
            base,
            sub,
            interface,
        } = self.class;
        Identity {
            vendor: self.vendor,
            device: self.device,
            class: u32::from_be_bytes([0, base, sub, interface]),
        }
    }
}

/// Le droit d'écrire dans l'espace de configuration d'une fonction. Seul
/// [`charge`] en fait un, et jamais pour une carte d'affichage peut-être
/// allumée.
///
/// **Ce qu'il prouve, et rien de plus** : au moment de [`charge`], le
/// [`Segment`] fourni a rendu pour cette adresse l'identité de l'inventaire,
/// et ce n'est pas celle d'une carte d'affichage à laisser. Il ne dit rien
/// d'un segment qui mentirait, ni d'une fonction remplacée depuis (Quartz ne
/// connaît pas le branchement à chaud), et il n'expire pas : c'est au
/// gestionnaire, seul à tenir la racine des périphériques, de le garder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permit(Address);

impl Permit {
    /// La seule fonction qu'il ouvre.
    #[must_use]
    pub const fn address(&self) -> Address {
        self.0
    }
}

/// Comment prendre une fonction en main.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charge {
    /// La mettre en service : mesurer ses BAR, ouvrir le décodage et la
    /// maîtrise du bus, programmer une interruption.
    BringUp(Permit),
    /// L'adopter telle quelle, sans rien écrire : ses registres sont à
    /// cette adresse, sur [`ADOPTED_BYTES`] octets.
    Adopt(u64),
    /// Ne pas y toucher.
    Refuse(Refusal),
}

/// Pourquoi une fonction n'est pas prise en main.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Son en-tête ne se lit pas.
    Unreadable,
    /// Elle ne se relit pas telle que l'inventaire l'a vue.
    Changed,
    /// Une carte d'affichage peut-être allumée, qui n'est pas de celles
    /// qui s'adoptent, ou que le droit de qui la demande ne nomme pas.
    Display,
    /// Le micrologiciel n'a pas ouvert ses registres.
    NotSetUp,
}

impl Refusal {
    /// La raison, pour le journal.
    #[must_use]
    pub const fn why(self) -> &'static [u8] {
        match self {
            Self::Unreadable => b"configuration space",
            Self::Changed => b"not the function seen at start",
            Self::Display => b"display card not supported, left as it is",
            Self::NotSetUp => b"display card not set up by the firmware",
        }
    }
}

/// Décide comment prendre en main la fonction à `address`, que l'inventaire
/// a vue comme `listed` ; `named` : le droit de qui la demande nomme la
/// puce, et non sa seule classe. Rien n'est écrit : un [`Segment`] ne sait
/// que lire.
///
/// La relecture ne peut que restreindre : une fonction qui ne se relit pas
/// telle qu'inventoriée est refusée.
pub fn charge(
    segment: &mut impl Segment,
    address: Address,
    listed: Identity,
    named: bool,
) -> Charge {
    let Ok(header) = header(&mut ReadOnly { segment, address }) else {
        return Charge::Refuse(Refusal::Unreadable);
    };
    if header.identity() != listed {
        return Charge::Refuse(Refusal::Changed);
    }
    if !listed.may_be_lit() {
        return Charge::BringUp(Permit(address));
    }
    let known = listed.class == CLASS_VGA && ADOPTABLE.contains(&(listed.vendor, listed.device));
    if !known || !named {
        return Charge::Refuse(Refusal::Display);
    }
    adopt(segment, address).map_or(Charge::Refuse(Refusal::NotSetUp), Charge::Adopt)
}

/// L'adresse des registres d'une carte allumée, au BAR 0. `None` : le
/// micrologiciel n'a pas ouvert le décodage de la mémoire, ou le BAR n'est
/// pas un BAR de mémoire posé et aligné sur [`ADOPTED_BYTES`].
fn adopt(segment: &mut impl Segment, address: Address) -> Option<u64> {
    let command = segment.read(address, COMMAND);
    if command == u32::MAX || command & COMMAND_MEMORY == 0 {
        return None;
    }
    let low = segment.read(address, BAR0);
    let high = match low & 0b111 {
        0b000 => 0,
        0b100 => segment.read(address, BAR0.wrapping_add(4)),
        _ => return None,
    };
    let base = u64::from(high) << 32 | u64::from(low & !0xF);
    let sound = base != 0
        && base.is_multiple_of(ADOPTED_BYTES)
        && base.checked_add(ADOPTED_BYTES).is_some();
    sound.then_some(base)
}

/// Ensemble de bus : un bit par numéro.
#[derive(Clone, Copy)]
struct Buses([u64; 4]);

impl Buses {
    fn slot(&mut self, bus: u8) -> Option<(&mut u64, u64)> {
        let word = self.0.get_mut(usize::from(bus >> 6))?;
        Some((word, 1 << (bus & 63)))
    }

    fn contains(&mut self, bus: u8) -> bool {
        self.slot(bus).is_some_and(|(word, bit)| *word & bit != 0)
    }

    fn insert(&mut self, bus: u8) {
        if let Some((word, bit)) = self.slot(bus) {
            *word |= bit;
        }
    }
}

/// Parcourt les bus `first_bus..=last_bus` d'un segment depuis `first_bus`
/// et donne à `sink` chaque fonction présente, une fois, dans l'ordre des
/// adresses de chaque bus. Un pont mène à son bus secondaire s'il est dans
/// la fenêtre et pas encore visité : au plus 256 bus sont lus, quoi que
/// répondent les fonctions. Les fonctions 1 à 7 ne sont lues que si la
/// fonction 0 se dit multifonction. Une fonction dont l'en-tête est
/// inconnu est passée. Rien n'est écrit.
///
/// Limite : les bus que seul un second pont hôte atteint (aucun pont PCI
/// n'y mène depuis `first_bus`) ne sont pas vus.
pub fn scan(segment: &mut impl Segment, first_bus: u8, last_bus: u8, sink: &mut impl FnMut(Found)) {
    if first_bus > last_bus {
        return;
    }
    let mut pending = Buses([0; 4]);
    let mut visited = Buses([0; 4]);
    pending.insert(first_bus);
    // Un tour par bus visité, donc au plus un par bus de la fenêtre.
    for _ in first_bus..=last_bus {
        let Some(next) =
            (first_bus..=last_bus).find(|b| pending.contains(*b) && !visited.contains(*b))
        else {
            return;
        };
        visited.insert(next);
        for device in 0..32 {
            for function in 0..8 {
                let Some(address) = Address::new(next, device, function) else {
                    break;
                };
                let found = header(&mut ReadOnly {
                    segment: &mut *segment,
                    address,
                });
                let multifunction = match found {
                    Ok(header) => {
                        // Un bus hors de la fenêtre reste en attente sans
                        // jamais être choisi.
                        if let Kind::Bridge { secondary, .. } = header.kind {
                            pending.insert(secondary);
                        }
                        sink(Found { address, header });
                        header.multifunction
                    }
                    // Sans fonction 0, pas de périphérique ; une fonction
                    // suivante absente ou inconnue n'arrête pas les autres
                    // (seule la fonction 0 décide, ci-dessous).
                    Err(_) => false,
                };
                if function == 0 && !multifunction {
                    break;
                }
            }
        }
    }
}
