//! Transport virtio 1.x sur PCI (interface moderne) : où sont les
//! structures du périphérique, et l'initialisation dans l'ordre de la norme.
//!
//! Deux temps :
//!
//! 1. [`locate`] lit les capacités propres au fabricant d'une fonction PCI
//!    déjà analysée par `quartz-pci` et rend la place des structures
//!    (configuration commune, notifications, état d'interruption,
//!    configuration propre au type) dans les BAR. Tout est vérifié : BAR de
//!    mémoire existant, plage dans le BAR, longueur minimale, aucun
//!    recouvrement avec la table MSI-X.
//!    [`locate_shared`] y ajoute, pour les périphériques qui en ont, les
//!    régions de mémoire partagée (capacité de type 8, décalage et
//!    longueur sur 64 bits) : de la mémoire de l'hôte, refusée si elle
//!    sort de son BAR, n'est pas faite de pages entières, ou recouvre une
//!    structure, la table MSI-X ou une autre région.
//! 2. [`Transport`] conduit l'initialisation par les registres de la
//!    configuration commune, derrière le trait [`Registers`] : remise à
//!    zéro bornée, négociation ([`crate::features::negotiate`]), pose des
//!    files, vecteurs MSI-X, `DRIVER_OK`.
//!
//! Le périphérique est hostile : chaque registre est lu une fois, vérifié,
//! puis utilisé ; ce que le pilote a écrit est relu quand la norme dit que
//! le périphérique peut le refuser (statut, taille de file, vecteur). Au
//! premier mensonge le transport est en échec ([`Error::Failed`] ensuite) :
//! il écrit `FAILED` et ne fait plus rien d'autre qu'une remise à zéro.
//!
//! L'attente entre deux lectures du statut pendant la remise à zéro est
//! l'affaire du processus pilote ; le transport compte les essais.

use quartz_pci::{BarKind, ConfigAccess, Function};

use crate::MAX_QUEUE_SIZE;
use crate::features::{self, Features, NegotiationError};

/// Identifiant PCI d'une capacité propre au fabricant.
const CAPABILITY_VENDOR: u8 = 0x09;

const TYPE_COMMON: u8 = 1;
const TYPE_NOTIFY: u8 = 2;
const TYPE_ISR: u8 = 3;
const TYPE_DEVICE: u8 = 4;

/// Longueur de la configuration commune de virtio 1.0.
const COMMON_BYTES: u32 = 56;

/// Place d'une structure du périphérique dans un BAR de mémoire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// Numéro du BAR, de 0 à 5.
    pub bar: u8,
    /// Décalage dans le BAR.
    pub offset: u32,
    /// Longueur en octets ; `offset + length` tient dans le BAR.
    pub length: u32,
}

/// Structures d'un périphérique virtio sur PCI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Locations {
    /// Configuration commune (au moins 56 octets).
    pub common: Region,
    /// Zone des notifications.
    pub notify: Region,
    /// Multiplicateur du décalage de notification d'une file.
    pub notify_multiplier: u32,
    /// État d'interruption (un octet, effacé à la lecture).
    pub isr: Region,
    /// Configuration propre au type de périphérique, s'il en a une.
    pub device: Option<Region>,
}

/// Raison du refus des structures d'un périphérique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocateError {
    /// Configuration commune, notifications ou état d'interruption absent.
    Missing,
    /// Capacité trop courte, ou qui sort de l'espace de configuration.
    Capability,
    /// BAR hors de 0 à 5, absent, ou de ports.
    Bar,
    /// Plage qui sort de son BAR.
    Range,
    /// Structure plus courte que la norme, ou mal alignée.
    Layout,
    /// Structure qui recouvre la table MSI-X ou ses bits en attente : la
    /// laisser passer donnerait au périphérique le moyen de faire écrire
    /// le pilote dans la table.
    MsiX,
}

fn overlaps(a_offset: u64, a_length: u64, b_offset: u64, b_length: u64) -> bool {
    a_offset < b_offset.saturating_add(b_length) && b_offset < a_offset.saturating_add(a_length)
}

/// Lit une capacité virtio à `offset` ; `None` si son type n'est pas
/// `wanted`.
fn read_region(
    config: &mut impl ConfigAccess,
    function: &Function,
    offset: u8,
    kind: u8,
) -> Result<(Region, u32), LocateError> {
    let offset = u16::from(offset);
    let [_, _, cap_len, _] = config.read(offset).to_le_bytes();
    let needed: u8 = if kind == TYPE_NOTIFY { 20 } else { 16 };
    if cap_len < needed || offset.saturating_add(u16::from(needed)) > 0x100 {
        return Err(LocateError::Capability);
    }
    let [bar, ..] = config.read(offset.saturating_add(4)).to_le_bytes();
    let start = config.read(offset.saturating_add(8));
    let length = config.read(offset.saturating_add(12));
    let multiplier = if kind == TYPE_NOTIFY {
        config.read(offset.saturating_add(16))
    } else {
        0
    };
    let size = match function.bars.get(usize::from(bar)) {
        Some(Some(found)) if found.kind != BarKind::Io => found.size,
        _ => return Err(LocateError::Bar),
    };
    if u64::from(start).saturating_add(u64::from(length)) > size {
        return Err(LocateError::Range);
    }
    let minimum = match kind {
        TYPE_COMMON => COMMON_BYTES,
        TYPE_NOTIFY => 2,
        _ => 1,
    };
    let aligned = kind != TYPE_COMMON || start.is_multiple_of(4);
    if length < minimum || !aligned {
        return Err(LocateError::Layout);
    }
    if let Some(msix) = function.msix {
        let entries = u64::from(msix.table_size);
        let table = (msix.table, entries.saturating_mul(16));
        let pending = (msix.pending, entries.div_ceil(64).saturating_mul(8));
        for (location, bytes) in [table, pending] {
            if location.bar == bar
                && overlaps(
                    u64::from(start),
                    u64::from(length),
                    u64::from(location.offset),
                    bytes,
                )
            {
                return Err(LocateError::MsiX);
            }
        }
    }
    Ok((
        Region {
            bar,
            offset: start,
            length,
        },
        multiplier,
    ))
}

/// Cherche les structures virtio d'une fonction PCI. La première capacité
/// de chaque type compte ; un type inconnu est ignoré ; une capacité d'un
/// type connu mais fausse fait refuser le périphérique.
///
/// # Errors
///
/// [`LocateError`] : le périphérique est refusé.
pub fn locate(
    config: &mut impl ConfigAccess,
    function: &Function,
) -> Result<Locations, LocateError> {
    let mut common = None;
    let mut notify = None;
    let mut isr = None;
    let mut device = None;
    for capability in function.capabilities.iter() {
        if capability.id != CAPABILITY_VENDOR {
            continue;
        }
        let [_, _, _, kind] = config.read(u16::from(capability.offset)).to_le_bytes();
        let slot = match kind {
            TYPE_COMMON => &mut common,
            TYPE_NOTIFY => &mut notify,
            TYPE_ISR => &mut isr,
            TYPE_DEVICE => &mut device,
            _ => continue,
        };
        if slot.is_none() {
            *slot = Some(read_region(config, function, capability.offset, kind)?);
        }
    }
    match (common, notify, isr) {
        (Some((common, _)), Some((notify, notify_multiplier)), Some((isr, _))) => Ok(Locations {
            common,
            notify,
            notify_multiplier,
            isr,
            device: device.map(|(region, _)| region),
        }),
        _ => Err(LocateError::Missing),
    }
}

/// Type de capacité : région de mémoire partagée (`virtio_pci_cap64`).
const TYPE_SHARED: u8 = 8;

/// Régions de mémoire partagée gardées par périphérique, au plus.
pub const MAX_SHARED: usize = 4;

/// Une région de mémoire partagée du périphérique : de la mémoire de
/// l'hôte, pas des registres, à une place du BAR que le périphérique dit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shared {
    /// Identifiant de la région, propre au type de périphérique.
    pub id: u8,
    /// Numéro du BAR, de 0 à 5.
    pub bar: u8,
    /// Décalage dans le BAR, multiple de 4 096.
    pub offset: u64,
    /// Longueur en octets, multiple de 4 096, non nulle ;
    /// `offset + length` tient dans le BAR.
    pub length: u64,
}

/// Bits d'une adresse physique, au plus (x86-64).
const PHYSICAL_BITS: u32 = 52;

impl Shared {
    /// Les trames de la machine que la région couvre : numéro de la
    /// première et nombre, d'après le BAR de `function` où elle est.
    /// `None` : BAR absent, de ports, que le micrologiciel n'a pas posé ou
    /// pas au début d'une page, région qui n'y tient pas, qui n'est pas
    /// faite de pages entières, ou dont la fin passe 52 bits.
    #[must_use]
    pub fn frames(&self, function: &Function) -> Option<(u64, u64)> {
        let bar = function
            .bars
            .get(usize::from(self.bar))
            .copied()
            .flatten()?;
        let inside = self.offset.checked_add(self.length)?;
        let start = bar.address.checked_add(self.offset)?;
        let end = start.checked_add(self.length)?;
        let sound = bar.kind != BarKind::Io
            && bar.address != 0
            && bar.address.is_multiple_of(PAGE)
            && self.offset.is_multiple_of(PAGE)
            && self.length != 0
            && self.length.is_multiple_of(PAGE)
            && inside <= bar.size
            && end <= 1 << PHYSICAL_BITS;
        sound.then_some((start / PAGE, self.length / PAGE))
    }
}

/// Les adresses de base des BAR de mémoire d'une fonction, telles que le
/// micrologiciel les a posées, lues par `read` (registre de l'espace de
/// configuration à ce décalage) **sans rien écrire** : aucune taille n'est
/// mesurée. `bars` : 6 pour un point final, 2 pour un pont. Un BAR de
/// ports, ou sans adresse, ne compte pas ; un BAR de 64 bits prend deux
/// emplacements.
pub fn memory_bases(mut read: impl FnMut(u16) -> u32, bars: usize) -> [Option<u64>; 6] {
    let mut bases = [None; 6];
    let mut index = 0_usize;
    while index < bars.min(6) {
        let register = |index: usize| {
            u16::try_from(index)
                .ok()
                .and_then(|index| index.checked_mul(4))
                .and_then(|offset| offset.checked_add(0x10))
        };
        let Some(low) = register(index).map(&mut read) else {
            break;
        };
        let wide = low & 0b111 == 0b100;
        let high = if wide {
            index
                .checked_add(1)
                .filter(|next| *next < bars.min(6))
                .and_then(register)
                .map(&mut read)
        } else {
            None
        };
        // Bit 0 : ports. Rien ne répond : tout à un, bit 0 compris.
        if low & 1 == 0 {
            let base = u64::from(low & !0xF) | u64::from(high.unwrap_or(0)) << 32;
            if let (true, Some(slot)) = (base != 0, bases.get_mut(index)) {
                *slot = Some(base);
            }
        }
        index = index.saturating_add(if wide { 2 } else { 1 });
    }
    bases
}

/// Un intervalle d'adresses physiques, non vide : `start` compris, `end`
/// exclu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// La première adresse.
    pub start: u64,
    /// La première adresse après.
    pub end: u64,
}

impl Span {
    /// Les `bytes` octets à partir de `start` ; `None` : aucun, ou une fin
    /// qui déborde de 64 bits.
    #[must_use]
    pub fn of_bytes(start: u64, bytes: u64) -> Option<Self> {
        let end = start.checked_add(bytes)?;
        (start < end).then_some(Self { start, end })
    }

    /// Ce qu'il faut juger d'une fenêtre de l'hôte (`frames` : première
    /// trame, nombre) dont le BAR commence à `base` : tout, de cette base
    /// à la fin de la fenêtre. La carte dit la taille de son BAR **et** la
    /// place de la fenêtre dedans : si l'une ment, la fenêtre peut
    /// commencer après la base du BAR qu'elle recouvre ; cette base est
    /// alors entre les deux. `None` : une fenêtre vide, ou sous son BAR, ou
    /// dont les adresses débordent.
    #[must_use]
    pub fn of_window(base: u64, frames: (u64, u64)) -> Option<Self> {
        let window = Self::of_bytes(frames.0.checked_mul(PAGE)?, frames.1.checked_mul(PAGE)?)?;
        (base <= window.start).then_some(Self {
            start: base,
            end: window.end,
        })
    }

    /// Les deux intervalles n'ont-ils aucune adresse en commun ?
    #[must_use]
    pub const fn apart(self, other: Self) -> bool {
        self.end <= other.start || other.end <= self.start
    }

    /// L'intervalle ne contient-il la base d'aucun de ces BAR
    /// ([`memory_bases`]) ? `own` : le numéro du BAR de la fenêtre, quand
    /// ce sont ceux de sa fonction ; lui seul ne compte pas. Le
    /// micrologiciel pose les BAR sans recouvrement d'après leur vraie
    /// taille : une base dedans vient d'une carte qui ment.
    #[must_use]
    pub fn clear_of_bases(self, bases: [Option<u64>; 6], own: Option<u8>) -> bool {
        bases.into_iter().zip(0_u8..).all(|(base, bar)| {
            own == Some(bar) || base.is_none_or(|base| base < self.start || base >= self.end)
        })
    }
}

/// Les régions de mémoire partagée d'un périphérique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SharedRegions {
    regions: [Option<Shared>; MAX_SHARED],
}

impl SharedRegions {
    /// La région de cet identifiant.
    #[must_use]
    pub fn get(&self, id: u8) -> Option<Shared> {
        self.iter().find(|region| region.id == id)
    }

    /// Les régions, dans l'ordre des capacités.
    pub fn iter(&self) -> impl Iterator<Item = Shared> + '_ {
        self.regions.iter().flatten().copied()
    }
}

/// Raison du refus des régions de mémoire partagée d'un périphérique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SharedError {
    /// Capacité trop courte, ou qui sort de l'espace de configuration.
    Capability,
    /// BAR hors de 0 à 5, absent, ou de ports.
    Bar,
    /// Région qui sort de son BAR.
    Range,
    /// Région de longueur nulle.
    Empty,
    /// Région qui n'est pas faite de pages entières.
    Alignment,
    /// Région qui recouvre une structure du périphérique ou une autre
    /// région.
    Overlap,
    /// Région qui recouvre la table MSI-X ou ses bits en attente.
    MsiX,
    /// Deux régions du même identifiant.
    Duplicate,
    /// Plus de [`MAX_SHARED`] régions.
    TooMany,
}

/// Cherche les régions de mémoire partagée d'une fonction PCI dont les
/// structures sont déjà trouvées.
///
/// # Errors
///
/// [`SharedError`] : la mémoire partagée du périphérique est refusée en
/// entier.
pub fn locate_shared(
    config: &mut impl ConfigAccess,
    function: &Function,
    locations: &Locations,
) -> Result<SharedRegions, SharedError> {
    let structures = [
        Some(locations.common),
        Some(locations.notify),
        Some(locations.isr),
        locations.device,
    ];
    let mut found = SharedRegions::default();
    let mut count = 0usize;
    for capability in function.capabilities.iter() {
        if capability.id != CAPABILITY_VENDOR {
            continue;
        }
        let [_, _, _, kind] = config.read(u16::from(capability.offset)).to_le_bytes();
        if kind != TYPE_SHARED {
            continue;
        }
        let region = read_shared(config, function, capability.offset)?;
        for structure in structures.into_iter().flatten() {
            if structure.bar == region.bar
                && overlaps(
                    region.offset,
                    region.length,
                    u64::from(structure.offset),
                    u64::from(structure.length),
                )
            {
                return Err(SharedError::Overlap);
            }
        }
        for other in found.iter() {
            if other.id == region.id {
                return Err(SharedError::Duplicate);
            }
            if other.bar == region.bar
                && overlaps(region.offset, region.length, other.offset, other.length)
            {
                return Err(SharedError::Overlap);
            }
        }
        let slot = found.regions.get_mut(count).ok_or(SharedError::TooMany)?;
        *slot = Some(region);
        count = count.saturating_add(1);
    }
    Ok(found)
}

/// Taille d'une page : une région partagée se projette par pages.
const PAGE: u64 = 4096;

/// Lit une capacité de mémoire partagée à `offset` : une capacité virtio
/// ordinaire, l'identifiant de la région dans son octet `id`, suivie des
/// moitiés hautes du décalage et de la longueur.
fn read_shared(
    config: &mut impl ConfigAccess,
    function: &Function,
    offset: u8,
) -> Result<Shared, SharedError> {
    const BYTES: u8 = 24;
    let offset = u16::from(offset);
    let [_, _, cap_len, _] = config.read(offset).to_le_bytes();
    if cap_len < BYTES || offset.saturating_add(u16::from(BYTES)) > 0x100 {
        return Err(SharedError::Capability);
    }
    let [bar, id, ..] = config.read(offset.saturating_add(4)).to_le_bytes();
    let wide = |low: u32, high: u32| u64::from(low) | (u64::from(high) << 32);
    let start_low = config.read(offset.saturating_add(8));
    let length_low = config.read(offset.saturating_add(12));
    let start = wide(start_low, config.read(offset.saturating_add(16)));
    let length = wide(length_low, config.read(offset.saturating_add(20)));
    let Some(Some(memory)) = function.bars.get(usize::from(bar)) else {
        return Err(SharedError::Bar);
    };
    if memory.kind == BarKind::Io {
        return Err(SharedError::Bar);
    }
    let size = memory.size;
    // Une somme qui déborde de 64 bits sort de tout BAR.
    match start.checked_add(length) {
        Some(end) if end <= size => {}
        _ => return Err(SharedError::Range),
    }
    if length == 0 {
        return Err(SharedError::Empty);
    }
    if !start.is_multiple_of(PAGE) || !length.is_multiple_of(PAGE) {
        return Err(SharedError::Alignment);
    }
    if let Some(msix) = function.msix {
        let entries = u64::from(msix.table_size);
        let table_bytes = entries.saturating_mul(16);
        let pending_bytes = entries.div_ceil(64).saturating_mul(8);
        for (place, bytes) in [(msix.table, table_bytes), (msix.pending, pending_bytes)] {
            if place.bar == bar && overlaps(start, length, u64::from(place.offset), bytes) {
                return Err(SharedError::MsiX);
            }
        }
    }
    Ok(Shared {
        id,
        bar,
        offset: start,
        length,
    })
}

/// Registres projetés d'une structure du périphérique (une [`Region`]).
/// Les décalages viennent du pilote seul et tiennent dans la longueur de la
/// région ; les entiers sont petit-boutistes. Une lecture peut avoir un
/// effet (l'état d'interruption s'efface) : d'où `&mut`.
pub trait Registers {
    /// Lit un octet.
    fn read8(&mut self, offset: u32) -> u8;
    /// Lit 16 bits.
    fn read16(&mut self, offset: u32) -> u16;
    /// Lit 32 bits.
    fn read32(&mut self, offset: u32) -> u32;
    /// Écrit un octet.
    fn write8(&mut self, offset: u32, value: u8);
    /// Écrit 16 bits.
    fn write16(&mut self, offset: u32, value: u16);
    /// Écrit 32 bits.
    fn write32(&mut self, offset: u32, value: u32);
}

// Registres de la configuration commune.
const DEVICE_FEATURE_SELECT: u32 = 0;
const DEVICE_FEATURE: u32 = 4;
const DRIVER_FEATURE_SELECT: u32 = 8;
const DRIVER_FEATURE: u32 = 12;
const MSIX_CONFIG: u32 = 16;
const NUM_QUEUES: u32 = 18;
const DEVICE_STATUS: u32 = 20;
const CONFIG_GENERATION: u32 = 21;
const QUEUE_SELECT: u32 = 22;
const QUEUE_SIZE: u32 = 24;
const QUEUE_MSIX_VECTOR: u32 = 26;
const QUEUE_ENABLE: u32 = 28;
const QUEUE_NOTIFY_OFF: u32 = 30;
const QUEUE_DESC: u32 = 32;
const QUEUE_DRIVER: u32 = 40;
const QUEUE_DEVICE: u32 = 48;

/// Statut : le pilote a vu le périphérique.
pub const STATUS_ACKNOWLEDGE: u8 = 1;
/// Statut : le pilote sait le conduire.
pub const STATUS_DRIVER: u8 = 2;
/// Statut : le pilote est prêt.
pub const STATUS_DRIVER_OK: u8 = 4;
/// Statut : fonctionnalités arrêtées.
pub const STATUS_FEATURES_OK: u8 = 8;
/// Statut : le périphérique demande une remise à zéro.
pub const STATUS_NEEDS_RESET: u8 = 0x40;
/// Statut : le pilote abandonne.
pub const STATUS_FAILED: u8 = 0x80;

/// Aucun vecteur MSI-X.
pub const NO_VECTOR: u16 = 0xFFFF;

/// Lectures du statut au plus pendant une remise à zéro.
pub const MAX_RESET_POLLS: u32 = 100;

/// Relectures au plus d'une configuration dont la génération bouge.
pub const MAX_CONFIG_RETRIES: u32 = 8;

/// Raison d'un échec du transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Appel hors de l'ordre de l'initialisation, file hors du nombre
    /// annoncé, taille demandée qui n'est pas une taille de file, plage
    /// hors de la configuration : erreur du pilote. Rien n'est écrit.
    Order,
    /// Le statut n'est pas revenu à zéro après [`MAX_RESET_POLLS`]
    /// lectures.
    ResetTimeout,
    /// Fonctionnalités refusées par le pilote.
    Negotiation(NegotiationError),
    /// Le statut relu n'est pas celui que le pilote a écrit (le
    /// périphérique refuse les fonctionnalités, ou ne suit pas).
    Status,
    /// Le périphérique demande une remise à zéro.
    NeedsReset,
    /// La file n'existe pas (taille nulle).
    QueueUnavailable,
    /// Taille de file annoncée qui n'est pas une puissance de deux d'au
    /// plus 32 768, plus petite que la taille demandée, ou taille écrite
    /// non gardée.
    QueueSize,
    /// La file est déjà en service après une remise à zéro.
    QueueBusy,
    /// Décalage de notification hors de la zone des notifications.
    QueueNotify,
    /// Le périphérique n'a pas gardé le vecteur MSI-X.
    Vector,
    /// La file n'est pas en service après l'avoir demandé.
    QueueEnable,
    /// La génération de la configuration a bougé à chaque lecture.
    ConfigUnstable,
    /// Le transport est en échec : seule une remise à zéro en sort.
    Failed,
}

/// Adresses des trois parties d'une file, vues du périphérique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueAddresses {
    /// Table des descripteurs.
    pub descriptors: u64,
    /// Anneau des tampons disponibles (écrit par le pilote).
    pub driver: u64,
    /// Anneau des tampons utilisés (écrit par le périphérique).
    pub device: u64,
}

/// Causes d'une interruption, lues (et effacées) dans l'état
/// d'interruption.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Isr {
    /// Une file a des tampons utilisés.
    pub queue: bool,
    /// La configuration du périphérique a changé.
    pub config: bool,
}

/// Lit l'état d'interruption (sans MSI-X) ; la lecture l'efface.
pub fn read_isr(isr: &mut impl Registers) -> Isr {
    let bits = isr.read8(0);
    Isr {
        queue: bits & 1 != 0,
        config: bits & 2 != 0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Avant toute remise à zéro.
    Start,
    /// Remise à zéro demandée ; `polls` lectures du statut faites.
    Resetting { polls: u32 },
    /// Statut nul : prêt à négocier.
    Reset,
    /// Fonctionnalités arrêtées : les files se posent.
    Negotiated,
    /// `DRIVER_OK` posé.
    Live,
    /// En échec.
    Failed,
}

/// Initialisation et conduite d'un périphérique virtio par sa
/// configuration commune.
#[derive(Debug, Clone)]
pub struct Transport {
    stage: Stage,
    /// Statut tel que le pilote l'a écrit : jamais relu pour être modifié.
    status: u8,
    features: Features,
    queues: u16,
    notify_multiplier: u32,
    notify_length: u32,
    device_length: u32,
}

impl Transport {
    /// Transport d'un périphérique dont les structures sont `locations`.
    #[must_use]
    pub const fn new(locations: &Locations) -> Self {
        Self {
            stage: Stage::Start,
            status: 0,
            features: Features::from_bits(0),
            queues: 0,
            notify_multiplier: locations.notify_multiplier,
            notify_length: locations.notify.length,
            device_length: match locations.device {
                Some(region) => region.length,
                None => 0,
            },
        }
    }

    /// Fonctionnalités acceptées (vides avant la négociation).
    #[must_use]
    pub const fn features(&self) -> Features {
        self.features
    }

    /// Nombre de files annoncé par le périphérique (nul avant la
    /// négociation).
    #[must_use]
    pub const fn queue_count(&self) -> u16 {
        self.queues
    }

    /// Le périphérique est-il en service ?
    #[must_use]
    pub const fn is_live(&self) -> bool {
        matches!(self.stage, Stage::Live)
    }

    /// Le transport est-il en échec ?
    #[must_use]
    pub const fn is_failed(&self) -> bool {
        matches!(self.stage, Stage::Failed)
    }

    /// Demande la remise à zéro du périphérique. Permise à toute étape :
    /// c'est la seule sortie d'un échec. Appeler ensuite
    /// [`Transport::poll_reset`] jusqu'à `true`, en attendant entre deux.
    pub fn begin_reset(&mut self, common: &mut impl Registers) {
        common.write8(DEVICE_STATUS, 0);
        self.status = 0;
        self.features = Features::from_bits(0);
        self.queues = 0;
        self.stage = Stage::Resetting { polls: 0 };
    }

    /// La remise à zéro est-elle finie (statut relu nul) ?
    ///
    /// # Errors
    ///
    /// [`Error::ResetTimeout`] après [`MAX_RESET_POLLS`] lectures : échec.
    /// [`Error::Order`], [`Error::Failed`].
    pub fn poll_reset(&mut self, common: &mut impl Registers) -> Result<bool, Error> {
        let polls = match self.stage {
            Stage::Resetting { polls } => polls,
            Stage::Failed => return Err(Error::Failed),
            _ => return Err(Error::Order),
        };
        if common.read8(DEVICE_STATUS) == 0 {
            self.stage = Stage::Reset;
            return Ok(true);
        }
        let polls = polls.saturating_add(1);
        if polls >= MAX_RESET_POLLS {
            // Pas d'écriture : un périphérique qui ne revient pas à zéro
            // n'est plus conduit du tout.
            self.stage = Stage::Failed;
            return Err(Error::ResetTimeout);
        }
        self.stage = Stage::Resetting { polls };
        Ok(false)
    }

    /// Annonce le pilote, négocie les fonctionnalités et les arrête.
    /// `wanted` : bits propres au type que le pilote de périphérique sait
    /// honorer.
    ///
    /// # Errors
    ///
    /// [`Error::Negotiation`], [`Error::Status`], [`Error::NeedsReset`] :
    /// échec. [`Error::Order`], [`Error::Failed`].
    pub fn negotiate(
        &mut self,
        common: &mut impl Registers,
        wanted: Features,
    ) -> Result<Features, Error> {
        self.expect(Stage::Reset)?;
        self.set_status(common, STATUS_ACKNOWLEDGE);
        self.set_status(common, STATUS_DRIVER);
        common.write32(DEVICE_FEATURE_SELECT, 0);
        let low = common.read32(DEVICE_FEATURE);
        common.write32(DEVICE_FEATURE_SELECT, 1);
        let high = common.read32(DEVICE_FEATURE);
        let accepted = match features::negotiate(Features::from_halves(low, high), wanted) {
            Ok(accepted) => accepted,
            Err(error) => return Err(self.fail(common, Error::Negotiation(error))),
        };
        common.write32(DRIVER_FEATURE_SELECT, 0);
        common.write32(DRIVER_FEATURE, accepted.low());
        common.write32(DRIVER_FEATURE_SELECT, 1);
        common.write32(DRIVER_FEATURE, accepted.high());
        self.set_status(common, STATUS_FEATURES_OK);
        self.check_status(common)?;
        self.features = accepted;
        self.queues = common.read16(NUM_QUEUES);
        self.stage = Stage::Negotiated;
        Ok(accepted)
    }

    /// Plus grande taille de la file `index`, d'après le périphérique.
    ///
    /// # Errors
    ///
    /// [`Error::QueueUnavailable`], [`Error::QueueSize`],
    /// [`Error::QueueBusy`] : échec. [`Error::Order`] (étape, ou `index`
    /// hors du nombre de files), [`Error::Failed`].
    pub fn queue_max_size(
        &mut self,
        common: &mut impl Registers,
        index: u16,
    ) -> Result<u16, Error> {
        self.expect(Stage::Negotiated)?;
        if index >= self.queues {
            return Err(Error::Order);
        }
        common.write16(QUEUE_SELECT, index);
        let size = common.read16(QUEUE_SIZE);
        if size == 0 {
            return Err(self.fail(common, Error::QueueUnavailable));
        }
        if !size.is_power_of_two() || size > MAX_QUEUE_SIZE {
            return Err(self.fail(common, Error::QueueSize));
        }
        if common.read16(QUEUE_ENABLE) != 0 {
            return Err(self.fail(common, Error::QueueBusy));
        }
        Ok(size)
    }

    /// Pose la file `index` : taille, vecteur MSI-X ([`NO_VECTOR`] pour
    /// aucun), adresses, mise en service. Rend le décalage, dans la zone
    /// des notifications, du registre de 16 bits où écrire `index` pour
    /// prévenir le périphérique.
    ///
    /// # Errors
    ///
    /// [`Error::QueueUnavailable`], [`Error::QueueSize`],
    /// [`Error::QueueBusy`], [`Error::Vector`], [`Error::QueueNotify`],
    /// [`Error::QueueEnable`] : échec. [`Error::Order`] (étape, `index`, ou
    /// `size` qui n'est pas une taille de file), [`Error::Failed`].
    pub fn enable_queue(
        &mut self,
        common: &mut impl Registers,
        index: u16,
        size: u16,
        addresses: QueueAddresses,
        vector: u16,
    ) -> Result<u32, Error> {
        if !size.is_power_of_two() || size > MAX_QUEUE_SIZE {
            return match self.stage {
                Stage::Failed => Err(Error::Failed),
                _ => Err(Error::Order),
            };
        }
        // La taille maximale est relue : le périphérique a pu la changer
        // depuis la question.
        let max = self.queue_max_size(common, index)?;
        if size > max {
            return Err(self.fail(common, Error::QueueSize));
        }
        common.write16(QUEUE_SIZE, size);
        if common.read16(QUEUE_SIZE) != size {
            return Err(self.fail(common, Error::QueueSize));
        }
        common.write16(QUEUE_MSIX_VECTOR, vector);
        if common.read16(QUEUE_MSIX_VECTOR) != vector {
            return Err(self.fail(common, Error::Vector));
        }
        let notify = u64::from(common.read16(QUEUE_NOTIFY_OFF))
            .saturating_mul(u64::from(self.notify_multiplier));
        let notify = match u32::try_from(notify) {
            Ok(offset) if u64::from(offset).saturating_add(2) <= u64::from(self.notify_length) => {
                offset
            }
            _ => return Err(self.fail(common, Error::QueueNotify)),
        };
        write64(common, QUEUE_DESC, addresses.descriptors);
        write64(common, QUEUE_DRIVER, addresses.driver);
        write64(common, QUEUE_DEVICE, addresses.device);
        common.write16(QUEUE_ENABLE, 1);
        if common.read16(QUEUE_ENABLE) != 1 {
            return Err(self.fail(common, Error::QueueEnable));
        }
        Ok(notify)
    }

    /// Pose le vecteur MSI-X des changements de configuration.
    ///
    /// # Errors
    ///
    /// [`Error::Vector`] : échec. [`Error::Order`], [`Error::Failed`].
    pub fn set_config_vector(
        &mut self,
        common: &mut impl Registers,
        vector: u16,
    ) -> Result<(), Error> {
        self.expect(Stage::Negotiated)?;
        common.write16(MSIX_CONFIG, vector);
        if common.read16(MSIX_CONFIG) != vector {
            return Err(self.fail(common, Error::Vector));
        }
        Ok(())
    }

    /// Met le périphérique en service.
    ///
    /// # Errors
    ///
    /// [`Error::Status`], [`Error::NeedsReset`] : échec. [`Error::Order`],
    /// [`Error::Failed`].
    pub fn driver_ok(&mut self, common: &mut impl Registers) -> Result<(), Error> {
        self.expect(Stage::Negotiated)?;
        self.set_status(common, STATUS_DRIVER_OK);
        self.check_status(common)?;
        self.stage = Stage::Live;
        Ok(())
    }

    /// Vérifie, en service, que le périphérique ne demande pas de remise à
    /// zéro et que le statut est toujours celui du pilote.
    ///
    /// # Errors
    ///
    /// [`Error::NeedsReset`], [`Error::Status`] : échec. [`Error::Order`],
    /// [`Error::Failed`].
    pub fn check(&mut self, common: &mut impl Registers) -> Result<(), Error> {
        self.expect(Stage::Live)?;
        self.check_status(common)
    }

    /// Lit `bytes.len()` octets de la configuration propre au type, à
    /// `offset`, octet par octet (`device` : ses registres), et vérifie que
    /// la génération n'a pas bougé pendant la lecture.
    ///
    /// # Errors
    ///
    /// [`Error::ConfigUnstable`] après [`MAX_CONFIG_RETRIES`] relectures :
    /// échec. [`Error::Order`] (avant la négociation, ou plage hors de la
    /// configuration), [`Error::Failed`].
    pub fn read_device_config(
        &mut self,
        common: &mut impl Registers,
        device: &mut impl Registers,
        offset: u32,
        bytes: &mut [u8],
    ) -> Result<(), Error> {
        match self.stage {
            Stage::Negotiated | Stage::Live => {}
            Stage::Failed => return Err(Error::Failed),
            _ => return Err(Error::Order),
        }
        let len = u32::try_from(bytes.len()).map_err(|_| Error::Order)?;
        if u64::from(offset).saturating_add(u64::from(len)) > u64::from(self.device_length) {
            return Err(Error::Order);
        }
        for _ in 0..MAX_CONFIG_RETRIES {
            let before = common.read8(CONFIG_GENERATION);
            for (at, byte) in (offset..).zip(bytes.iter_mut()) {
                *byte = device.read8(at);
            }
            if common.read8(CONFIG_GENERATION) == before {
                return Ok(());
            }
        }
        Err(self.fail(common, Error::ConfigUnstable))
    }

    /// Le pilote abandonne : `FAILED` est écrit, le transport est en échec.
    pub fn give_up(&mut self, common: &mut impl Registers) {
        let _ = self.fail(common, Error::Failed);
    }

    fn expect(&self, stage: Stage) -> Result<(), Error> {
        if self.stage == stage {
            Ok(())
        } else if self.stage == Stage::Failed {
            Err(Error::Failed)
        } else {
            Err(Error::Order)
        }
    }

    /// Ajoute `bit` au statut tenu par le pilote et l'écrit.
    fn set_status(&mut self, common: &mut impl Registers, bit: u8) {
        self.status |= bit;
        common.write8(DEVICE_STATUS, self.status);
    }

    /// Le statut relu doit être exactement celui du pilote.
    fn check_status(&mut self, common: &mut impl Registers) -> Result<(), Error> {
        let status = common.read8(DEVICE_STATUS);
        if status & STATUS_NEEDS_RESET != 0 {
            return Err(self.fail(common, Error::NeedsReset));
        }
        if status != self.status {
            return Err(self.fail(common, Error::Status));
        }
        Ok(())
    }

    /// Met le transport en échec, le dit au périphérique, rend `error`.
    fn fail(&mut self, common: &mut impl Registers, error: Error) -> Error {
        if self.stage != Stage::Failed {
            self.set_status(common, STATUS_FAILED);
            self.stage = Stage::Failed;
        }
        error
    }
}

fn write64(common: &mut impl Registers, offset: u32, value: u64) {
    let [b0, b1, b2, b3, b4, b5, b6, b7] = value.to_le_bytes();
    common.write32(offset, u32::from_le_bytes([b0, b1, b2, b3]));
    common.write32(
        offset.saturating_add(4),
        u32::from_le_bytes([b4, b5, b6, b7]),
    );
}
