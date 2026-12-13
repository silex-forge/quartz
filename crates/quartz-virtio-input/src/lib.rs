//! Logique pure de virtio-input : événements d'entrée (clavier, souris,
//! tablette) reçus sur une file de [`quartz_virtio`], face à un
//! périphérique hostile.
//!
//! Cette crate ne fait aucune entrée-sortie. Deux étages :
//!
//! - [`EventQueue`] tient la file des événements : elle offre au
//!   périphérique des tampons de 8 octets, reprend ceux qu'il a remplis
//!   (longueur exacte exigée), en copie le contenu une fois et les lui
//!   rend ;
//! - [`Decoder`] traduit les événements (codes de Linux, que la norme
//!   reprend) en touches nommées par leur usage USB HID — les mêmes
//!   [`Key`] que `quartz-ps2` —, boutons et mouvements, et tient l'état :
//!   touches et boutons tenus.
//!
//! Tout événement est accepté : type, code ou valeur inconnus sont comptés
//! et ignorés. Un débordement annoncé par le périphérique
//! (`SYN_DROPPED`) relâche tout ([`Output::Lost`]) : l'état rendu est
//! toujours celui que décrivent les sorties. Les mouvements sont cumulés
//! sans déborder et rendus à la fin de chaque paquet (`SYN_REPORT`).
//!
//! Aucune allocation.
#![no_std]
#![forbid(unsafe_code)]

mod evdev;

pub use quartz_hid::{Key, Transition};
use quartz_virtio::{Buffer, Fault, Queue, RingMemory};

/// Octets d'un événement.
pub const EVENT_BYTES: u32 = 8;

/// Un événement tel que le périphérique l'a écrit, non vérifié.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawEvent {
    /// Type (`EV_KEY`, `EV_REL`…).
    pub kind: u16,
    /// Code dans ce type.
    pub code: u16,
    /// Valeur.
    pub value: u32,
}

impl RawEvent {
    /// Événement des 8 octets `bytes`, petit-boutistes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 8]) -> Self {
        let [k0, k1, c0, c1, v0, v1, v2, v3] = bytes;
        Self {
            kind: u16::from_le_bytes([k0, k1]),
            code: u16::from_le_bytes([c0, c1]),
            value: u32::from_le_bytes([v0, v1, v2, v3]),
        }
    }
}

/// Raison d'un échec de la file des événements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// La file ou la zone partagée a refusé : la file est cassée.
    Queue(quartz_virtio::Error),
    /// Le périphérique a rendu un tampon sans y écrire exactement un
    /// événement. La file est cassée.
    Device,
    /// La file est cassée : elle refuse tout jusqu'à sa reconstruction.
    Broken,
}

/// File des événements d'au plus `N` tampons.
#[derive(Debug, Clone)]
pub struct EventQueue<const N: usize> {
    queue: Queue<N>,
    /// Adresse, vue du périphérique, de la zone des tampons.
    area: u64,
    /// Pour chaque tête de la file, le tampon qu'elle porte, plus un ; zéro
    /// si la tête n'est pas en vol.
    slot_of_head: [u16; N],
    broken: bool,
}

impl<const N: usize> EventQueue<N> {
    /// File des événements sur `queue` (déjà initialisée), dont la zone
    /// des tampons est à l'adresse `area` pour le périphérique.
    #[must_use]
    pub const fn new(queue: Queue<N>, area: u64) -> Self {
        Self {
            queue,
            area,
            slot_of_head: [0; N],
            broken: false,
        }
    }

    /// Octets de la zone des tampons pour `N` événements.
    #[must_use]
    pub fn area_bytes() -> u32 {
        u32::try_from(N)
            .unwrap_or(u32::MAX)
            .saturating_mul(EVENT_BYTES)
    }

    /// La file est-elle cassée ?
    #[must_use]
    pub const fn is_broken(&self) -> bool {
        self.broken
    }

    /// Offre au périphérique tous les tampons de la file. À appeler une
    /// fois, avant la mise en service ; demander ensuite
    /// [`EventQueue::needs_notification`].
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : la file est cassée. [`Error::Broken`].
    pub fn fill(&mut self, ring: &mut impl RingMemory) -> Result<(), Error> {
        self.alive()?;
        for slot in 0..self.queue.size() {
            if self.queue.free() == 0 {
                break;
            }
            self.offer(ring, slot)?;
        }
        Ok(())
    }

    /// Faut-il prévenir le périphérique des tampons rendus depuis la
    /// dernière demande ? À appeler une fois par lot d'événements.
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : la file est cassée. [`Error::Broken`].
    pub fn needs_notification(&mut self, ring: &mut impl RingMemory) -> Result<bool, Error> {
        self.alive()?;
        match self.queue.needs_notification(ring) {
            Ok(needed) => Ok(needed),
            Err(error) => Err(self.fail(Error::Queue(error))),
        }
    }

    /// Demande ou suspend les interruptions de la file.
    ///
    /// # Errors
    ///
    /// [`Error::Queue`] : la file est cassée. [`Error::Broken`].
    pub fn set_interrupts(
        &mut self,
        ring: &mut impl RingMemory,
        enabled: bool,
    ) -> Result<(), Error> {
        self.alive()?;
        match self.queue.set_interrupts(ring, enabled) {
            Ok(()) => Ok(()),
            Err(error) => Err(self.fail(Error::Queue(error))),
        }
    }

    /// Reprend un événement, s'il y en a un : son contenu est copié une
    /// fois, puis son tampon est rendu au périphérique. À appeler en
    /// boucle jusqu'à `None`.
    ///
    /// # Errors
    ///
    /// [`Error::Queue`], [`Error::Device`] : la file est cassée.
    /// [`Error::Broken`].
    pub fn next(
        &mut self,
        ring: &mut impl RingMemory,
        area: &impl RingMemory,
    ) -> Result<Option<RawEvent>, Error> {
        self.alive()?;
        let completion = match self.queue.pop(ring) {
            Ok(Some(completion)) => completion,
            Ok(None) => return Ok(None),
            Err(error) => return Err(self.fail(Error::Queue(error))),
        };
        let head = usize::from(completion.head.index());
        let slot = match self.slot_of_head.get_mut(head) {
            Some(entry) if *entry != 0 => {
                let slot = entry.saturating_sub(1);
                *entry = 0;
                slot
            }
            // Inatteignable : la file ne rend que des têtes soumises.
            _ => return Err(self.fail(Error::Device)),
        };
        if completion.written != EVENT_BYTES {
            return Err(self.fail(Error::Device));
        }
        let mut bytes = [0_u8; 8];
        if area.load(u32::from(slot).saturating_mul(EVENT_BYTES), &mut bytes) == Err(Fault) {
            return Err(self.fail(Error::Queue(quartz_virtio::Error::Memory)));
        }
        self.offer(ring, slot)?;
        Ok(Some(RawEvent::from_bytes(bytes)))
    }

    /// Offre le tampon `slot` au périphérique.
    fn offer(&mut self, ring: &mut impl RingMemory, slot: u16) -> Result<(), Error> {
        let buffer = Buffer {
            address: self
                .area
                .saturating_add(u64::from(slot).saturating_mul(u64::from(EVENT_BYTES))),
            len: EVENT_BYTES,
            writable: true,
        };
        let head = match self.queue.add(ring, &[buffer]) {
            Ok(head) => head,
            Err(error) => return Err(self.fail(Error::Queue(error))),
        };
        if let Some(entry) = self.slot_of_head.get_mut(usize::from(head.index())) {
            *entry = slot.saturating_add(1);
        }
        Ok(())
    }

    fn alive(&self) -> Result<(), Error> {
        if self.broken {
            Err(Error::Broken)
        } else {
            Ok(())
        }
    }

    fn fail(&mut self, error: Error) -> Error {
        self.broken = true;
        error
    }
}

/// Bouton d'un pointeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Button {
    /// Gauche.
    Left,
    /// Droit.
    Right,
    /// Milieu.
    Middle,
    /// Latéral (précédent).
    Side,
    /// Latéral (suivant).
    Extra,
}

impl Button {
    const fn bit(self) -> u8 {
        match self {
            Self::Left => 1,
            Self::Right => 2,
            Self::Middle => 4,
            Self::Side => 8,
            Self::Extra => 16,
        }
    }
}

/// Étendue d'un axe absolu, lue dans la configuration du périphérique et
/// vérifiée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbsRange {
    min: i32,
    max: i32,
}

impl AbsRange {
    /// Étendue des 8 premiers octets d'une `virtio_input_absinfo`
    /// (minimum, maximum) ; `None` si elle est vide ou inversée.
    #[must_use]
    pub const fn parse(bytes: [u8; 8]) -> Option<Self> {
        let [a0, a1, a2, a3, b0, b1, b2, b3] = bytes;
        let min = i32::from_le_bytes([a0, a1, a2, a3]);
        let max = i32::from_le_bytes([b0, b1, b2, b3]);
        if min < max {
            Some(Self { min, max })
        } else {
            None
        }
    }

    /// Place de `value` dans l'étendue, de 0 à 65 535 ; une valeur hors de
    /// l'étendue est ramenée à son bord.
    fn scale(self, value: i32) -> u16 {
        // Tout tient dans 64 bits : l'écart est inférieur à 2³².
        let span = i64::from(self.max).saturating_sub(i64::from(self.min));
        let offset = i64::from(value)
            .saturating_sub(i64::from(self.min))
            .clamp(0, span);
        // `min < max` : l'écart n'est jamais nul ; le quotient est entre 0
        // et 65 535.
        let scaled = offset.saturating_mul(65_535).checked_div(span);
        match scaled {
            Some(scaled) => u16::try_from(scaled).unwrap_or(u16::MAX),
            None => 0,
        }
    }
}

/// Mouvement et position d'un pointeur, pour un paquet d'événements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pointer {
    /// Déplacement horizontal relatif.
    pub dx: i32,
    /// Déplacement vertical relatif.
    pub dy: i32,
    /// Molette verticale, en crans.
    pub wheel: i32,
    /// Molette horizontale, en crans.
    pub horizontal_wheel: i32,
    /// Position absolue (abscisse, ordonnée), chacune de 0 à 65 535 sur
    /// l'étendue de son axe, si le paquet en portait une.
    pub position: Option<(u16, u16)>,
}

/// Ce qu'un événement donne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// Rien encore.
    None,
    /// Une touche change d'état.
    Key {
        /// La touche.
        key: Key,
        /// Appui, répétition ou relâchement.
        transition: Transition,
    },
    /// Un bouton change d'état.
    Button {
        /// Le bouton.
        button: Button,
        /// Enfoncé (sinon relâché).
        pressed: bool,
    },
    /// Fin d'un paquet qui portait un mouvement ou une position.
    Pointer(Pointer),
    /// Le périphérique a perdu des événements : toutes les touches et tous
    /// les boutons sont relâchés, le mouvement en cours est abandonné.
    Lost,
}

/// Décodeur des événements et état des touches et des boutons.
#[derive(Debug, Clone)]
pub struct Decoder {
    /// Une touche tenue par bit, rangée par usage.
    held: [u64; 4],
    buttons: u8,
    pending: Pointer,
    /// Le paquet en cours porte-t-il un mouvement ou une position ?
    moved: bool,
    /// Dernière position absolue connue, par axe.
    absolute: (u16, u16),
    x_range: Option<AbsRange>,
    y_range: Option<AbsRange>,
    anomalies: u32,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    /// Décodeur au repos, sans axe absolu.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            held: [0; 4],
            buttons: 0,
            pending: Pointer {
                dx: 0,
                dy: 0,
                wheel: 0,
                horizontal_wheel: 0,
                position: None,
            },
            moved: false,
            absolute: (0, 0),
            x_range: None,
            y_range: None,
            anomalies: 0,
        }
    }

    /// Déclare les étendues des axes absolus (une tablette). Sans elles,
    /// les événements absolus sont ignorés et comptés.
    pub const fn set_absolute_ranges(&mut self, x: AbsRange, y: AbsRange) {
        self.x_range = Some(x);
        self.y_range = Some(y);
    }

    /// La touche est-elle tenue ?
    #[must_use]
    pub fn is_pressed(&self, key: Key) -> bool {
        let (word, bit) = position(key);
        self.held.get(word).is_some_and(|held| held & bit != 0)
    }

    /// Touches tenues, par usage croissant.
    pub fn pressed(&self) -> impl Iterator<Item = Key> + '_ {
        (0..=u8::MAX)
            .map(Key::from_usage)
            .filter(|&key| self.is_pressed(key))
    }

    /// Le bouton est-il tenu ?
    #[must_use]
    pub const fn is_button_pressed(&self, button: Button) -> bool {
        self.buttons & button.bit() != 0
    }

    /// Nombre d'anomalies vues (type, code ou valeur inconnus, relâchement
    /// de ce qui n'est pas tenu) ; plafonné, jamais remis à zéro.
    #[must_use]
    pub const fn anomalies(&self) -> u32 {
        self.anomalies
    }

    /// Oublie les touches et boutons tenus et le paquet en cours. À
    /// appeler quand le pilote remet le périphérique à zéro.
    pub const fn reset(&mut self) {
        self.held = [0; 4];
        self.buttons = 0;
        self.drop_packet();
    }

    /// Donne un événement reçu du périphérique.
    pub fn feed(&mut self, event: RawEvent) -> Output {
        match event.kind {
            evdev::EV_SYN => self.sync(event.code),
            evdev::EV_KEY => self.key(event.code, event.value),
            evdev::EV_REL => self.relative(event.code, event.value),
            evdev::EV_ABS => self.absolute(event.code, event.value),
            _ => self.anomaly(),
        }
    }

    fn anomaly(&mut self) -> Output {
        self.anomalies = self.anomalies.saturating_add(1);
        Output::None
    }

    const fn drop_packet(&mut self) {
        self.pending = Pointer {
            dx: 0,
            dy: 0,
            wheel: 0,
            horizontal_wheel: 0,
            position: None,
        };
        self.moved = false;
    }

    fn sync(&mut self, code: u16) -> Output {
        match code {
            evdev::SYN_REPORT => {
                if !self.moved {
                    return Output::None;
                }
                let pointer = self.pending;
                self.drop_packet();
                Output::Pointer(pointer)
            }
            evdev::SYN_DROPPED => {
                self.reset();
                Output::Lost
            }
            _ => self.anomaly(),
        }
    }

    fn key(&mut self, code: u16, value: u32) -> Output {
        if let Some(button) = evdev::button(code) {
            let held = self.buttons & button.bit() != 0;
            return match (value, held) {
                (1, false) => {
                    self.buttons |= button.bit();
                    Output::Button {
                        button,
                        pressed: true,
                    }
                }
                (0, true) => {
                    self.buttons &= !button.bit();
                    Output::Button {
                        button,
                        pressed: false,
                    }
                }
                // Répétition d'un bouton tenu : rien à dire.
                (1 | 2, true) => Output::None,
                _ => self.anomaly(),
            };
        }
        let Some(key) = evdev::key(code) else {
            return self.anomaly();
        };
        let (word, bit) = position(key);
        let Some(held) = self.held.get_mut(word) else {
            return self.anomaly();
        };
        let transition = match (value, *held & bit != 0) {
            (1 | 2, false) => {
                *held |= bit;
                Transition::Pressed
            }
            (1 | 2, true) => Transition::Repeated,
            (0, true) => {
                *held &= !bit;
                Transition::Released
            }
            _ => return self.anomaly(),
        };
        Output::Key { key, transition }
    }

    fn relative(&mut self, code: u16, value: u32) -> Output {
        // La valeur est un entier signé de 32 bits.
        let delta = i32::from_le_bytes(value.to_le_bytes());
        let axis = match code {
            evdev::REL_X => &mut self.pending.dx,
            evdev::REL_Y => &mut self.pending.dy,
            evdev::REL_WHEEL => &mut self.pending.wheel,
            evdev::REL_HWHEEL => &mut self.pending.horizontal_wheel,
            _ => return self.anomaly(),
        };
        *axis = axis.saturating_add(delta);
        self.moved = true;
        Output::None
    }

    fn absolute(&mut self, code: u16, value: u32) -> Output {
        let value = i32::from_le_bytes(value.to_le_bytes());
        let (Some(x_range), Some(y_range)) = (self.x_range, self.y_range) else {
            return self.anomaly();
        };
        match code {
            evdev::ABS_X => self.absolute.0 = x_range.scale(value),
            evdev::ABS_Y => self.absolute.1 = y_range.scale(value),
            _ => return self.anomaly(),
        }
        self.pending.position = Some(self.absolute);
        self.moved = true;
        Output::None
    }
}

/// Mot et bit d'une touche dans l'ensemble des touches tenues.
fn position(key: Key) -> (usize, u64) {
    let usage = key.usage();
    (usize::from(usage >> 6), 1_u64 << (usage & 63))
}
