//! Protocole du registre des périphériques : ce qu'un pilote reçoit du
//! gestionnaire de périphériques, et rien de plus.
//!
//! Un pilote ne tient ni la racine des périphériques, ni celle des
//! interruptions, ni l'arène DMA : le gestionnaire (`devmgr`) les tient
//! seul et confie à chaque pilote, pour **son** contrôleur, la mémoire de
//! ses registres, son interruption et sa part de l'arène. Le pilote ne
//! voit jamais un espace de configuration PCI : le gestionnaire y valide
//! le décodage, la maîtrise du bus et l'interruption.
//!
//! Ce qu'un pilote a le droit de réclamer est écrit dans le manifeste :
//! `registry:<masque>` lui donne un point d'appel vers le gestionnaire
//! dont l'étiquette, posée par `init`, est ce masque. Le bit `n` du masque
//! permet les fonctions PCI de la classe de base `n`. Le pilote ne peut
//! pas changer son étiquette.
//!
//! Deux demandes, étiquette de protocole [`LABEL`], aucun octet ni
//! poignée joints :
//!
//! | Demande | Mots | Réponse |
//! |---|---|---|
//! | réclamer | [`OP_CLAIM`], classe, rang, pages DMA | état, adresse et interruption, octets des registres, pages DMA |
//! | prendre | [`OP_TAKE`], adresse, quoi, 0 | état, octets, 0, 0 et **une poignée** |
//! | décrire virtio | [`OP_VIRTIO`], adresse, partie, 0 | état, décalage, longueur, multiplicateur |
//!
//! « Réclamer » désigne la fonction de rang `rang` parmi celles de la
//! classe exacte (base, sous-classe, interface) ; le gestionnaire la met
//! en service et la réserve au masque du demandeur. « Prendre » rend, une
//! à la fois, la mémoire des registres ([`What::Registers`]), la part de
//! l'arène DMA ([`What::Dma`]) ou l'interruption ([`What::Interrupt`]).
//! Un pilote relancé réclame de nouveau : il retrouve la même part de
//! l'arène.
//!
//! Une fonction virtio moderne range ses structures (configuration
//! commune, notifications, état d'interruption, configuration propre)
//! où ses capacités PCI le disent, souvent hors du premier BAR. Le
//! gestionnaire les lit, exige qu'elles soient toutes dans un même BAR,
//! confie ce BAR pour registres et donne, partie par partie
//! ([`Part`]), leur place dans ces registres : le pilote n'a toujours pas
//! l'espace de configuration.
//!
//! Chaque côté tient l'autre pour hostile : le gestionnaire ne rend une
//! [`Action`] que pour une fonction que le masque permet et que le
//! demandeur tient ; le client refuse une réponse qui n'est pas
//! exactement celle du protocole et ferme une poignée qu'il n'attendait
//! pas.

pub use crate::screen::{Granted, Link};
use crate::{Call, Words};

/// Étiquette du protocole : « QR », version 1.
pub const LABEL: u32 = 0x5152_0001;
/// Demande : réclamer une fonction.
pub const OP_CLAIM: u64 = 1;
/// Demande : prendre une capacité d'une fonction réclamée.
pub const OP_TAKE: u64 = 2;
/// Demande : où sont, dans ses registres, les structures virtio d'une
/// fonction réclamée.
pub const OP_VIRTIO: u64 = 3;

/// État : demande servie.
pub const STATUS_OK: u64 = 0;
/// État : demande qui n'est pas exactement du protocole.
pub const STATUS_BAD_REQUEST: u64 = 1;
/// État : pas de fonction de cette classe à ce rang, ou rien de tel à
/// prendre.
pub const STATUS_NONE: u64 = 2;
/// État : le masque du demandeur ne permet pas cette classe, ou il ne
/// tient pas cette fonction.
pub const STATUS_DENIED: u64 = 3;
/// État : fonction tenue par un autre, ou arène DMA épuisée.
pub const STATUS_BUSY: u64 = 4;
/// État : la fonction n'a pas pu être mise en service.
pub const STATUS_DEVICE: u64 = 5;

/// Fonctions qu'un registre connaît, au plus.
pub const FUNCTIONS: usize = 64;
/// Pages DMA d'une fonction, au plus : 2 Mio.
pub const DMA_PAGES_MAX: u64 = 512;
/// Octets des registres d'une fonction, au plus : 16 Mio.
pub const REGISTERS_MAX: u64 = 1 << 24;

const PAGE: u64 = 4096;

/// Comment le contrôleur prévient son pilote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interrupt {
    /// Aucune interruption : le pilote relit le contrôleur.
    Polled = 0,
    /// MSI.
    Msi = 1,
    /// MSI-X.
    MsiX = 2,
}

impl Interrupt {
    const fn from_word(word: u64) -> Option<Self> {
        Some(match word {
            0 => Self::Polled,
            1 => Self::Msi,
            2 => Self::MsiX,
            _ => return None,
        })
    }
}

/// Ce qu'un pilote prend d'une fonction réclamée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// La mémoire des registres (lecture, écriture, projection).
    Registers = 1,
    /// La part de l'arène DMA (lecture, écriture, projection, adresse
    /// physique).
    Dma = 2,
    /// L'interruption, à lier à une notification.
    Interrupt = 3,
}

impl What {
    const fn from_word(word: u64) -> Option<Self> {
        Some(match word {
            1 => Self::Registers,
            2 => Self::Dma,
            3 => Self::Interrupt,
            _ => return None,
        })
    }
}

/// Une structure virtio d'une fonction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// La configuration commune.
    Common = 1,
    /// Les notifications (le mot de multiplicateur suit).
    Notify = 2,
    /// L'état d'interruption.
    Isr = 3,
    /// La configuration propre au périphérique.
    Device = 4,
}

impl Part {
    const fn from_word(word: u64) -> Option<Self> {
        Some(match word {
            1 => Self::Common,
            2 => Self::Notify,
            3 => Self::Isr,
            4 => Self::Device,
            _ => return None,
        })
    }
}

/// Une plage des registres confiés.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// Premier octet, depuis le début des registres.
    pub offset: u32,
    /// Octets, au moins un.
    pub length: u32,
}

impl Region {
    fn within(self, registers: u64) -> bool {
        self.length != 0
            && u64::from(self.offset)
                .checked_add(u64::from(self.length))
                .is_some_and(|end| end <= registers)
    }
}

/// Où sont les structures virtio d'une fonction, dans ses registres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtioLayout {
    /// La configuration commune.
    pub common: Region,
    /// Les notifications.
    pub notify: Region,
    /// Multiplicateur du décalage de notification de chaque file.
    pub notify_multiplier: u32,
    /// L'état d'interruption.
    pub isr: Region,
    /// La configuration propre, si la fonction en a une.
    pub device: Option<Region>,
}

impl VirtioLayout {
    fn within(&self, registers: u64) -> bool {
        self.common.within(registers)
            && self.notify.within(registers)
            && self.isr.within(registers)
            && self.device.is_none_or(|device| device.within(registers))
    }

    fn part(&self, part: Part) -> Option<Words> {
        let (region, extra) = match part {
            Part::Common => (self.common, 0),
            Part::Notify => (self.notify, self.notify_multiplier),
            Part::Isr => (self.isr, 0),
            Part::Device => (self.device?, 0),
        };
        Some([
            STATUS_OK,
            u64::from(region.offset),
            u64::from(region.length),
            u64::from(extra),
        ])
    }
}

/// Les mots d'une réponse qui ne porte qu'un état.
#[must_use]
pub const fn status(status: u64) -> Words {
    [status, 0, 0, 0]
}

/// Les mots de la réponse à [`Action::Take`], à joindre à la poignée :
/// `bytes` est la taille de la mémoire confiée, 0 pour une interruption.
#[must_use]
pub const fn granted(bytes: u64) -> Words {
    [STATUS_OK, bytes, 0, 0]
}

/// Une fonction connue du registre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    address: u16,
    class: u32,
    owner: Option<u32>,
    first: u32,
    pages: u32,
    registers: u64,
    interrupt: Interrupt,
    ready: bool,
    layout: Option<VirtioLayout>,
}

/// Ce que le service doit faire d'un appel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Répondre ces mots, sans rien faire d'autre.
    Reply(Words),
    /// Mettre en service la fonction de la place `slot` (décodage,
    /// maîtrise du bus, interruption), puis répondre ce que rend
    /// [`Registry::claimed`], ou [`Registry::failed`].
    Claim {
        /// La place, inférieure à [`FUNCTIONS`].
        slot: usize,
        /// Adresse PCI de la fonction : bus aux bits 8 à 15, périphérique
        /// aux bits 3 à 7, fonction aux bits 0 à 2.
        address: u16,
    },
    /// Confier au demandeur cette capacité de la fonction de la place
    /// `slot` : répondre [`granted`] avec la poignée, ou [`status`]
    /// ([`STATUS_DEVICE`]) si elle ne peut pas être produite.
    Take {
        /// La place.
        slot: usize,
        /// Adresse PCI de la fonction.
        address: u16,
        /// Ce qu'il faut confier.
        what: What,
        /// Première page de sa part de l'arène DMA.
        first: u32,
        /// Pages de sa part de l'arène DMA.
        pages: u32,
    },
}

/// Le côté gestionnaire : les fonctions, qui les tient, les parts de
/// l'arène DMA.
#[derive(Debug)]
pub struct Registry {
    entries: [Option<Entry>; FUNCTIONS],
    arena: u32,
    next: u32,
}

impl Registry {
    /// Registre vide, avec une arène DMA de `arena_pages` pages à
    /// partager.
    #[must_use]
    pub const fn new(arena_pages: u32) -> Self {
        Self {
            entries: [None; FUNCTIONS],
            arena: arena_pages,
            next: 0,
        }
    }

    /// Inscrit la fonction à `address`, de classe `class` (base aux bits
    /// 16 à 23, sous-classe aux bits 8 à 15, interface aux bits 0 à 7).
    /// Faux si le registre est plein ou l'adresse déjà inscrite.
    pub fn push(&mut self, address: u16, class: u32) -> bool {
        let known = self
            .entries
            .iter()
            .flatten()
            .any(|entry| entry.address == address);
        let free = self.entries.iter_mut().find(|entry| entry.is_none());
        match free {
            Some(slot) if !known && class <= 0xFF_FFFF => {
                *slot = Some(Entry {
                    address,
                    class,
                    owner: None,
                    first: 0,
                    pages: 0,
                    registers: 0,
                    interrupt: Interrupt::Polled,
                    ready: false,
                    layout: None,
                });
                true
            }
            _ => false,
        }
    }

    /// Le masque qui tient la fonction à `address`, s'il y en a un.
    #[must_use]
    pub fn owner(&self, address: u16) -> Option<u32> {
        self.entries
            .iter()
            .flatten()
            .find(|entry| entry.address == address)
            .and_then(|entry| entry.owner)
    }

    /// Ce qu'il faut faire de `call`.
    pub fn decide(&mut self, call: &Call) -> Action {
        let refuse = |refusal| Action::Reply(status(refusal));
        if call.label != LABEL || call.bytes != 0 || call.handles != 0 {
            return refuse(STATUS_BAD_REQUEST);
        }
        // L'étiquette est le masque du manifeste : 32 bits, jamais nul.
        let Ok(mask) = u32::try_from(call.caller) else {
            return refuse(STATUS_DENIED);
        };
        match call.words {
            [OP_CLAIM, class, index, pages] => self.claim(mask, class, index, pages),
            [OP_TAKE, address, what, 0] => {
                let Some(what) = What::from_word(what) else {
                    return refuse(STATUS_BAD_REQUEST);
                };
                match self.held(mask, address) {
                    None => refuse(STATUS_DENIED),
                    Some((_, entry))
                        if what == What::Interrupt && entry.interrupt == Interrupt::Polled =>
                    {
                        refuse(STATUS_NONE)
                    }
                    Some((slot, entry)) => Action::Take {
                        slot,
                        address: entry.address,
                        what,
                        first: entry.first,
                        pages: entry.pages,
                    },
                }
            }
            [OP_VIRTIO, address, part, 0] => {
                let Some(part) = Part::from_word(part) else {
                    return refuse(STATUS_BAD_REQUEST);
                };
                match self.held(mask, address) {
                    None => refuse(STATUS_DENIED),
                    Some((_, entry)) => entry
                        .layout
                        .and_then(|layout| layout.part(part))
                        .map_or_else(|| refuse(STATUS_NONE), Action::Reply),
                }
            }
            _ => refuse(STATUS_BAD_REQUEST),
        }
    }

    /// La fonction à `address`, si `mask` la tient et qu'elle est en
    /// service. Une fonction inconnue et une fonction d'un autre se
    /// refusent de la même façon : le registre ne renseigne pas.
    fn held(&self, mask: u32, address: u64) -> Option<(usize, Entry)> {
        self.entries.iter().enumerate().find_map(|(slot, entry)| {
            let entry = entry.as_ref()?;
            let mine = entry.owner == Some(mask) && entry.ready;
            (u64::from(entry.address) == address && mine).then_some((slot, *entry))
        })
    }

    fn claim(&mut self, mask: u32, class: u64, index: u64, pages: u64) -> Action {
        let refuse = |refusal| Action::Reply(status(refusal));
        let (Ok(class), Ok(pages)) = (u32::try_from(class), u32::try_from(pages)) else {
            return refuse(STATUS_BAD_REQUEST);
        };
        if class > 0xFF_FFFF || pages == 0 || u64::from(pages) > DMA_PAGES_MAX {
            return refuse(STATUS_BAD_REQUEST);
        }
        // Le bit de la classe de base dans le masque, ou rien.
        let base = class >> 16;
        if base >= 32 || mask & 1 << base == 0 {
            return refuse(STATUS_DENIED);
        }
        let found = self
            .entries
            .iter_mut()
            .enumerate()
            .filter_map(|(slot, entry)| Some((slot, entry.as_mut()?)))
            .filter(|(_, entry)| entry.class == class)
            .zip(0u64..)
            .find_map(|(found, rank)| (rank == index).then_some(found));
        let Some((slot, entry)) = found else {
            return refuse(STATUS_NONE);
        };
        if entry.owner.is_some_and(|owner| owner != mask) {
            return refuse(STATUS_BUSY);
        }
        if entry.pages == 0 {
            // Première réclamation : une part neuve de l'arène, qui reste
            // à cette fonction.
            let Some(end) = self
                .next
                .checked_add(pages)
                .filter(|end| *end <= self.arena)
            else {
                return refuse(STATUS_BUSY);
            };
            entry.first = self.next;
            entry.pages = pages;
            self.next = end;
        } else if entry.pages != pages {
            return refuse(STATUS_BUSY);
        }
        entry.owner = Some(mask);
        entry.ready = false;
        Action::Claim {
            slot,
            address: entry.address,
        }
    }

    /// La réponse à [`Action::Claim`] quand la fonction est en service :
    /// ses registres font `registers` octets (des pages entières,
    /// [`REGISTERS_MAX`] au plus), elle prévient par `interrupt`.
    pub fn claimed(&mut self, slot: usize, interrupt: Interrupt, registers: u64) -> Words {
        self.put_in_service(slot, interrupt, registers, None)
    }

    /// Comme [`Registry::claimed`], pour une fonction virtio moderne dont
    /// les structures sont dans les registres confiés, à `layout`. Une
    /// disposition qui sort des registres ne se garde pas : la mise en
    /// service échoue.
    pub fn claimed_virtio(
        &mut self,
        slot: usize,
        interrupt: Interrupt,
        registers: u64,
        layout: VirtioLayout,
    ) -> Words {
        if layout.within(registers) {
            self.put_in_service(slot, interrupt, registers, Some(layout))
        } else {
            self.failed(slot)
        }
    }

    fn put_in_service(
        &mut self,
        slot: usize,
        interrupt: Interrupt,
        registers: u64,
        layout: Option<VirtioLayout>,
    ) -> Words {
        let sound = registers != 0 && registers.is_multiple_of(PAGE) && registers <= REGISTERS_MAX;
        match self.entries.get_mut(slot) {
            Some(Some(entry)) if sound && entry.owner.is_some() && !entry.ready => {
                entry.ready = true;
                entry.interrupt = interrupt;
                entry.registers = registers;
                entry.layout = layout;
                [
                    STATUS_OK,
                    u64::from(entry.address) | (interrupt as u64) << 16,
                    registers,
                    u64::from(entry.pages),
                ]
            }
            _ => self.failed(slot),
        }
    }

    /// La réponse à [`Action::Claim`] quand la mise en service échoue :
    /// la fonction n'est tenue par personne.
    pub fn failed(&mut self, slot: usize) -> Words {
        if let Some(Some(entry)) = self.entries.get_mut(slot) {
            entry.owner = None;
            entry.ready = false;
        }
        status(STATUS_DEVICE)
    }
}

/// Pourquoi le client n'a rien obtenu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error<E> {
    /// L'appel au noyau a échoué.
    Link(E),
    /// Le gestionnaire refuse, avec cet état.
    Refused(u64),
    /// La réponse n'est pas du protocole : rien n'en a été gardé.
    Malformed,
}

/// Une fonction réclamée et mise en service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Claim {
    /// Adresse PCI : bus aux bits 8 à 15, périphérique aux bits 3 à 7,
    /// fonction aux bits 0 à 2.
    pub address: u16,
    /// Comment le contrôleur prévient.
    pub interrupt: Interrupt,
    /// Octets de la mémoire des registres.
    pub registers: u64,
    /// Pages de la part de l'arène DMA.
    pub dma_pages: u64,
}

fn refusal<E>(reply: Words) -> Error<E> {
    match reply {
        [status @ 1..=0xFF, 0, 0, 0] => Error::Refused(status),
        _ => Error::Malformed,
    }
}

/// Réclame la fonction de rang `index` de la classe `class`, avec
/// `dma_pages` pages de l'arène. `Ok(None)` : pas de fonction à ce rang.
///
/// # Errors
///
/// [`Error`] ; une poignée jointe à la réponse est fermée.
pub fn claim<L: Link>(
    link: &mut L,
    class: u32,
    index: u64,
    dma_pages: u64,
) -> Result<Option<Claim>, Error<L::Error>> {
    let (reply, handle) = link
        .call_for_handle(LABEL, [OP_CLAIM, u64::from(class), index, dma_pages])
        .map_err(Error::Link)?;
    if let Some(granted) = handle {
        link.discard(granted.handle);
        return Err(Error::Malformed);
    }
    match reply {
        [STATUS_OK, placed, registers, pages] => {
            let sound = registers != 0
                && registers.is_multiple_of(PAGE)
                && registers <= REGISTERS_MAX
                && pages == dma_pages;
            let address = u16::try_from(placed & 0xFFFF).ok();
            match (address, Interrupt::from_word(placed >> 16)) {
                (Some(address), Some(interrupt)) if sound => Ok(Some(Claim {
                    address,
                    interrupt,
                    registers,
                    dma_pages,
                })),
                _ => Err(Error::Malformed),
            }
        }
        [STATUS_NONE, 0, 0, 0] => Ok(None),
        _ => Err(refusal(reply)),
    }
}

/// Prend `what` de la fonction réclamée : la poignée, dans la table du
/// client. La taille d'une mémoire est vérifiée contre ce que le
/// gestionnaire a annoncé et contre ce que le noyau en dit.
///
/// # Errors
///
/// [`Error`] ; une poignée qui n'est pas celle attendue est fermée.
pub fn take<L: Link>(link: &mut L, claim: &Claim, what: What) -> Result<u64, Error<L::Error>> {
    let (reply, handle) = link
        .call_for_handle(LABEL, [OP_TAKE, u64::from(claim.address), what as u64, 0])
        .map_err(Error::Link)?;
    let expected = match what {
        What::Registers => claim.registers,
        What::Dma => claim.dma_pages.saturating_mul(PAGE),
        What::Interrupt => 0,
    };
    match (reply, handle) {
        ([STATUS_OK, bytes, 0, 0], Some(granted))
            if bytes == expected && granted.bytes == expected =>
        {
            Ok(granted.handle)
        }
        (_, Some(granted)) => {
            link.discard(granted.handle);
            Err(Error::Malformed)
        }
        ([STATUS_OK, ..], None) => Err(Error::Malformed),
        (_, None) => Err(refusal(reply)),
    }
}

/// Où sont les structures virtio de la fonction réclamée ; `Ok(None)` :
/// ce n'est pas une fonction virtio moderne. Chaque plage est vérifiée
/// contre les registres annoncés.
///
/// # Errors
///
/// [`Error`] ; une poignée jointe à une réponse est fermée.
pub fn virtio<L: Link>(
    link: &mut L,
    claim: &Claim,
) -> Result<Option<VirtioLayout>, Error<L::Error>> {
    let mut ask = |part: Part| -> Result<Option<(Region, u32)>, Error<L::Error>> {
        let (reply, handle) = link
            .call_for_handle(LABEL, [OP_VIRTIO, u64::from(claim.address), part as u64, 0])
            .map_err(Error::Link)?;
        if let Some(granted) = handle {
            link.discard(granted.handle);
            return Err(Error::Malformed);
        }
        match reply {
            [STATUS_OK, offset, length, extra] => {
                let region = match (u32::try_from(offset), u32::try_from(length)) {
                    (Ok(offset), Ok(length)) => Region { offset, length },
                    _ => return Err(Error::Malformed),
                };
                let extra = u32::try_from(extra).map_err(|_| Error::Malformed)?;
                if !region.within(claim.registers) || (part != Part::Notify && extra != 0) {
                    return Err(Error::Malformed);
                }
                Ok(Some((region, extra)))
            }
            [STATUS_NONE, 0, 0, 0] => Ok(None),
            _ => Err(refusal(reply)),
        }
    };
    let Some((common, _)) = ask(Part::Common)? else {
        return Ok(None);
    };
    let (Some((notify, notify_multiplier)), Some((isr, _))) = (ask(Part::Notify)?, ask(Part::Isr)?)
    else {
        return Err(Error::Malformed);
    };
    let device = ask(Part::Device)?.map(|(region, _)| region);
    Ok(Some(VirtioLayout {
        common,
        notify,
        notify_multiplier,
        isr,
        device,
    }))
}
