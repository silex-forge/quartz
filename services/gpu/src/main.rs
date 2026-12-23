//! Pilote virtio-gpu 2D de Quartz, service de Basalte : la carte montre
//! l'image que le compositeur compose, et tient le curseur
//! (`quartz_wire::gpu`).
//!
//! ```text
//! caps = [receive, registry:0x038000, log]
//! ```
//!
//! Il ne tient aucune racine du matériel. Il réclame au gestionnaire de
//! périphériques (le droit du manifeste est cette classe exacte) la
//! première fonction d'affichage `03.80.00` qui est virtio
//! moderne, en reçoit le BAR de ses structures et [`PAGES`] pages de
//! l'arène DMA : les deux anneaux, les cases des commandes, la liste des
//! pages des ressources. Il ne prend pas d'interruption : il attend la
//! réponse de chaque lot de commandes en relisant la file, borné.
//!
//! **L'image de balayage** est une mémoire anonyme du pilote (payée par
//! son quota), épinglée (`memory_pin`, Basalte 0.22.0) : la carte en
//! reçoit les pages, éparses, regroupées en suites. Le compositeur en
//! reçoit une poignée qui ne permet que lire, écrire et projeter ; il
//! compose, puis présente ses zones abîmées. Seules ces zones sont
//! transférées (une copie et un affichage par rectangle, seize au plus),
//! et la réponse attend la barrière de la carte. Le rendu reste sur
//! processeur : opaque, sans effet.
//!
//! **Le curseur** est une ressource de 64 × 64 pixels, son image une
//! seconde mémoire épinglée ; la file du curseur le forme et le déplace,
//! sans toucher l'image de balayage.
//!
//! **Changement de définition** : la carte lève un événement (fenêtre de
//! l'hôte redimensionnée) ; le pilote relit les définitions, fait une
//! nouvelle image, la montre, défait l'ancienne, et la génération avance :
//! le compositeur reprend l'image.
//!
//! Sans carte il reste en vie et répond « pas de carte ». Une carte qui
//! ment ou ne répond plus finit le processus : son superviseur le relance,
//! la carte est remise à zéro, le compositeur reprend l'image.
//!
//! Limite : l'image épinglée n'est pas attachée à la fonction dans
//! l'IOMMU (il y faudrait la page de configuration, que seul le
//! gestionnaire tient) ; la carte virtio de QEMU ne passe pas par l'IOMMU
//! sans `iommu_platform`.
#![no_std]
#![no_main]

use core::sync::atomic::{Ordering, fence};

use basalte_manifest::Cap;
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error as SysError, INFO_NOTIFICATION, Rights, clock_now,
    handle_close, handle_duplicate, memory_create, memory_physical, memory_pin, memory_pin_page,
    message_info, process_exit, receive, reply, spin_delay,
};
use quartz_fb::Damage;
use quartz_rt::device::{PAGE, Region};
use quartz_rt::virtio::{Dma, Mmio, enable, located, reset};
use quartz_rt::{
    Buffer, Line, REGISTRY_TIMEOUT_NS, ScreenLink, place, rights, say, unanswered, unanswered_line,
};
use quartz_virtio::RingMemory;
use quartz_virtio::features::EVENT_IDX;
use quartz_virtio::transport::{Registers, Transport};
use quartz_virtio_gpu::command::{self, Command, ENTRY_BYTES, Reply};
use quartz_virtio_gpu::control::{Control, Cursor};
use quartz_virtio_gpu::display::{CONFIG_BYTES, Config, EVENTS_CLEAR, Mode};
use quartz_virtio_gpu::scanout::{CURSOR_SIDE, Runs, Scanout};
use quartz_virtio_gpu::{FEATURE_EDID, WANTED};
use quartz_wire::gpu::{self, Action, CAP_CURSOR, CAP_SCANOUT, Server};
use quartz_wire::registry::{self, Claim, VirtioLayout, What};
use quartz_wire::{Call, Words};

/// Classe, sous-classe et interface d'un affichage « autre » : celle de
/// virtio-gpu.
const CLASS_DISPLAY_OTHER: u32 = 0x03_80_00;
/// Fonctions examinées, au plus.
const CARDS: u64 = 4;
/// Descripteurs de la file de contrôle, de celle du curseur.
const CONTROL: usize = 64;
const CURSOR: usize = 16;
/// Pages DMA : un anneau par page, les cases des commandes, celles du
/// curseur, la liste des pages d'une ressource.
const CONTROL_RING_PAGE: u64 = 0;
const CURSOR_RING_PAGE: u64 = 1;
const SLOTS_PAGE: u64 = 2;
const SLOTS_PAGES: u64 = 11;
const CURSOR_AREA_PAGE: u64 = SLOTS_PAGE + SLOTS_PAGES;
const ENTRIES_PAGE: u64 = CURSOR_AREA_PAGE + 1;
const ENTRIES_PAGES: u64 = 32;
/// Pages de l'arène DMA demandées.
const PAGES: u64 = ENTRIES_PAGE + ENTRIES_PAGES;
/// Entrées d'une liste de pages, au plus.
const MAX_ENTRIES: u64 = ENTRIES_PAGES * PAGE / ENTRY_BYTES as u64;
/// Octets d'une entrée, en `u32`.
const ENTRY_BYTES_U32: u32 = 16;
const _: () = assert!(ENTRY_BYTES_U32 as usize == ENTRY_BYTES);
/// Ressources : l'image de balayage, le curseur.
const SCANOUT_ID: u32 = 1;
const CURSOR_ID: u32 = 2;
/// La sortie montrée.
const SCANOUT: u32 = 0;
/// Adresses des projections : registres, pages DMA.
const REGISTERS_VA: u64 = 372 << 30;
const DMA_VA: u64 = REGISTERS_VA + (512 << 20);
/// Pages des registres projetées, au plus.
const REGISTER_PAGES: u64 = 16;
/// Borne de l'attente d'un lot de commandes : une seconde.
const BATCH_NS: u64 = 1_000_000_000;
/// Pause entre deux relectures de la file.
const POLL_NS: u64 = 20_000;
/// Intervalle de la relecture des événements de la carte.
const EVENTS_NS: u64 = 100_000_000;
/// Code de sortie : carte cassée (le superviseur relance).
const EXIT_CARD: u64 = 2;
/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 4;

fn fail(why: &[u8], code: u64) -> ! {
    say(b"gpu: FAILED ");
    say(why);
    say(b"\n");
    process_exit(code)
}

#[cfg(feature = "essai-mort")]
mod death {
    //! Mort sur commande, pour le scénario de relance.

    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[used]
    static TEST_BUILD: [u8; 34] = *b"QUARTZ-TEST-BUILD: gpu essai-mort\n";

    /// Code de sortie de la mort voulue.
    const EXIT_KILLED: u64 = 7;

    /// Au premier lancement, meurt à la deuxième présentation, sans
    /// répondre : le compositeur la voit échouer.
    pub struct Death {
        pub restarted: bool,
        pub presents: u32,
    }

    impl Death {
        pub fn check(&mut self, call: &quartz_wire::Call) {
            if call.words[0] != quartz_wire::gpu::OP_PRESENT {
                return;
            }
            self.presents = self.presents.saturating_add(1);
            if !self.restarted && self.presents == 2 {
                super::fail(b"killed by the scenario", EXIT_KILLED);
            }
        }
    }
}

/// Une mémoire anonyme épinglée pour la carte : l'image de balayage ou
/// celle du curseur.
struct Pinned {
    memory: u64,
    pin: u64,
}

impl Pinned {
    fn release(self) {
        let _ = handle_close(self.pin);
        let _ = handle_close(self.memory);
    }
}

/// L'image de balayage montrée.
struct Image {
    scanout: Scanout,
    pages: Pinned,
}

/// La carte en service.
struct Card {
    transport: Transport,
    common: Mmio,
    notify: Mmio,
    device: Mmio,
    control: Control<CONTROL>,
    control_ring: Dma,
    slots: Dma,
    control_notify: u32,
    cursor: Cursor<CURSOR>,
    cursor_ring: Dma,
    cursor_area: Dma,
    cursor_notify: u32,
    entries: Dma,
    entries_address: u64,
    /// La part de l'arène, autorité des épingles.
    dma: u64,
    fence: u64,
}

/// Pourquoi un lot n'est pas fait.
enum Fault {
    /// La carte a refusé une commande : elle reste saine.
    Refused,
    /// La carte ment ou ne répond plus.
    Broken,
}

impl Card {
    fn notify(notify: &mut Mmio, offset: u32, queue: u16) {
        fence(Ordering::SeqCst);
        notify.write16(offset, queue);
    }

    fn kick(&mut self) -> Result<(), Fault> {
        match self.control.needs_notification(&mut self.control_ring) {
            Ok(true) => Self::notify(&mut self.notify, self.control_notify, 0),
            Ok(false) => {}
            Err(_) => return Err(Fault::Broken),
        }
        Ok(())
    }

    /// Attend toutes les commandes en vol ; rend la dernière réponse
    /// d'information rencontrée.
    fn drain(&mut self, info: &mut Option<Reply>) -> Result<(), Fault> {
        let end = clock_now(0).map_or(0, |now| now.saturating_add(BATCH_NS));
        let mut refused = false;
        while self.control.in_flight() > 0 {
            fence(Ordering::SeqCst);
            match self.control.complete(&mut self.control_ring, &self.slots) {
                Ok(Some(done)) => match done.outcome {
                    Ok(Reply::NoData) => {}
                    Ok(other) => *info = Some(other),
                    Err(_) => refused = true,
                },
                Ok(None) => {
                    if clock_now(0).map_or(true, |now| now > end) {
                        return Err(Fault::Broken);
                    }
                    let _ = spin_delay(POLL_NS);
                }
                Err(_) => return Err(Fault::Broken),
            }
        }
        if refused { Err(Fault::Refused) } else { Ok(()) }
    }

    /// Envoie `commands`, la dernière avec une barrière si `fenced`, et
    /// attend toutes les réponses.
    fn run(&mut self, commands: &[Command], fenced: bool) -> Result<Option<Reply>, Fault> {
        let mut info = None;
        let last = commands.len().saturating_sub(1);
        for (index, command) in commands.iter().enumerate() {
            let fence = (fenced && index == last).then(|| {
                self.fence = self.fence.wrapping_add(1);
                self.fence
            });
            let entries = match command {
                Command::Attach { entries, .. } => Some((
                    self.entries_address,
                    entries.saturating_mul(ENTRY_BYTES_U32),
                )),
                _ => None,
            };
            loop {
                match self.control.submit(
                    &mut self.control_ring,
                    &mut self.slots,
                    command,
                    fence,
                    entries,
                ) {
                    Ok(true) => break,
                    // Toutes les cases sont en vol : les vider d'abord.
                    Ok(false) => {
                        self.kick()?;
                        self.drain(&mut info)?;
                    }
                    Err(_) => return Err(Fault::Broken),
                }
            }
        }
        self.kick()?;
        self.drain(&mut info)?;
        Ok(info)
    }

    /// Une mémoire anonyme de `pages` pages, épinglée, et la liste de ses
    /// pages écrite dans la zone des entrées ; rend aussi le nombre
    /// d'entrées.
    fn pin(&mut self, pages: u64) -> Option<(Pinned, u32)> {
        let memory = memory_create(pages).ok()?;
        let Ok(pin) = memory_pin(self.dma, memory) else {
            let _ = handle_close(memory);
            return None;
        };
        let pinned = Pinned { memory, pin };
        let mut runs = Runs::new();
        let mut count = 0_u64;
        let mut fits = true;
        let mut write = |run: quartz_virtio_gpu::scanout::Run, entries: &mut Dma| {
            let at = count.saturating_mul(ENTRY_BYTES as u64);
            fits &= count < MAX_ENTRIES
                && u32::try_from(at).is_ok_and(|at| {
                    entries
                        .store(at, &command::entry(run.address, run.length))
                        .is_ok()
                });
            count = count.saturating_add(1);
        };
        for page in 0..pages {
            let Ok(address) = memory_pin_page(pin, page) else {
                pinned.release();
                return None;
            };
            if let Some(run) = runs.push(address) {
                write(run, &mut self.entries);
            }
        }
        if let Some(run) = runs.finish() {
            write(run, &mut self.entries);
        }
        match u32::try_from(count) {
            Ok(count) if fits && count > 0 => Some((pinned, count)),
            _ => {
                pinned.release();
                None
            }
        }
    }

    /// Fait l'image de balayage de définition `mode` et la montre, toute
    /// noire.
    fn show(&mut self, mode: Mode) -> Result<Image, Fault> {
        let scanout = Scanout::new(SCANOUT_ID, mode).ok_or(Fault::Refused)?;
        let (pages, entries) = self.pin(scanout.pages()).ok_or(Fault::Refused)?;
        let full = scanout.full();
        let commands = [
            scanout.create(),
            Command::Attach {
                id: SCANOUT_ID,
                entries,
            },
            scanout.show(SCANOUT),
            Command::Transfer {
                id: SCANOUT_ID,
                rect: full,
                offset: 0,
            },
            Command::Flush {
                id: SCANOUT_ID,
                rect: full,
            },
        ];
        match self.run(&commands, true) {
            Ok(_) => Ok(Image { scanout, pages }),
            Err(fault) => {
                pages.release();
                Err(fault)
            }
        }
    }

    /// Éteint la sortie et défait l'image.
    fn drop_image(&mut self, image: Image) -> Result<(), Fault> {
        let off = Command::SetScanout {
            scanout: SCANOUT,
            id: 0,
            rect: command::Rect::default(),
        };
        let result = self.run(
            &[
                off,
                Command::Detach { id: SCANOUT_ID },
                Command::Unref { id: SCANOUT_ID },
            ],
            false,
        );
        image.pages.release();
        result.map(|_| ())
    }

    /// Les définitions offertes : celle de la sortie montrée.
    fn mode(&mut self) -> Result<Option<Mode>, Fault> {
        match self.run(&[Command::GetDisplayInfo], false)? {
            Some(Reply::DisplayInfo(info)) => Ok(info.mode(SCANOUT)),
            _ => Err(Fault::Broken),
        }
    }

    /// Relit la configuration : vrai si les définitions ont changé
    /// (l'événement est alors effacé).
    fn display_changed(&mut self) -> Result<bool, Fault> {
        let mut bytes = [0_u8; CONFIG_BYTES];
        self.transport
            .read_device_config(&mut self.common, &mut self.device, 0, &mut bytes)
            .map_err(|_| Fault::Broken)?;
        let config = Config::parse(&bytes).map_err(|_| Fault::Broken)?;
        if config.events() != 0 {
            self.device.write32(EVENTS_CLEAR, config.events());
        }
        Ok(config.display_changed())
    }

    fn cursor_command(&mut self, command: &Command) -> Result<(), Fault> {
        match self
            .cursor
            .submit(&mut self.cursor_ring, &mut self.cursor_area, command)
        {
            Ok(true) => {}
            // File pleine : la carte n'a pas lu les précédentes ; ce
            // mouvement est perdu, le suivant passera.
            Ok(false) => return Ok(()),
            Err(_) => return Err(Fault::Broken),
        }
        match self.cursor.needs_notification(&mut self.cursor_ring) {
            Ok(true) => Self::notify(&mut self.notify, self.cursor_notify, 1),
            Ok(false) => {}
            Err(_) => return Err(Fault::Broken),
        }
        Ok(())
    }

    fn broken(&mut self) -> bool {
        self.control.is_broken()
            || self.cursor.is_broken()
            || self.transport.check(&mut self.common).is_err()
    }
}

/// Réclame les fonctions d'affichage dans l'ordre et rend la première qui
/// est virtio moderne.
fn claim_virtio(link: &mut ScreenLink<'_>) -> Option<(Claim, VirtioLayout)> {
    for rank in 0..CARDS {
        let claim = match registry::claim(link, CLASS_DISPLAY_OTHER, rank, PAGES) {
            Ok(Some(claim)) => claim,
            Ok(None) => break,
            Err(registry::Error::Link(error)) if unanswered(error) => {
                unanswered_line(b"gpu", b"device manager", error, link.buffer.waited_ms())
                    .text(b", serving none")
                    .say();
                return None;
            }
            Err(_) => continue,
        };
        if let Ok(Some(layout)) = registry::virtio(link, &claim) {
            return Some((claim, layout));
        }
    }
    say(b"gpu: no virtio-gpu card, serving none\n");
    None
}

/// Réclame la carte, la remet à zéro et la met en service. `None`, avec
/// la raison au journal : pas de carte.
fn bring_up(link: &mut ScreenLink<'_>) -> Option<(Card, u16, bool)> {
    let (claim, layout) = claim_virtio(link)?;
    let address = claim.address;
    let refuse = |why: &[u8]| {
        place(Line::new().text(b"gpu: card at "), address)
            .text(b" refused (")
            .text(why)
            .text(b")")
            .say();
    };
    let Ok(registers) = registry::take(link, &claim, What::Registers) else {
        refuse(b"registers not given");
        return None;
    };
    let Ok(dma) = registry::take(link, &claim, What::Dma) else {
        refuse(b"DMA pages not given");
        let _ = handle_close(registers);
        return None;
    };
    let access = ACCESS_READ | ACCESS_WRITE;
    let pages = (claim.registers / PAGE).min(REGISTER_PAGES);
    let Ok(registers) = Region::map(registers, REGISTERS_VA, pages, access) else {
        refuse(b"registers not mapped");
        return None;
    };
    let memory = memory_physical(dma)
        .and_then(|physical| Ok((Region::map(dma, DMA_VA, PAGES, access)?, physical)));
    let Ok((memory, physical)) = memory else {
        refuse(b"DMA pages not mapped");
        return None;
    };
    let mut common = Mmio::new(registers, layout.common);
    let Some(device) = layout.device.map(|region| Mmio::new(registers, region)) else {
        refuse(b"no device configuration");
        return None;
    };
    let mut transport = Transport::new(&located(&layout));
    if !reset(&mut transport, &mut common) {
        refuse(b"does not reset");
        return None;
    }
    let Ok(features) = transport.negotiate(&mut common, WANTED) else {
        refuse(b"features");
        return None;
    };
    let event_index = features.bits() & EVENT_IDX != 0;
    let mut control_ring = Dma::new(memory, CONTROL_RING_PAGE, 1);
    let mut cursor_ring = Dma::new(memory, CURSOR_RING_PAGE, 1);
    let area = |page: u64| physical.saturating_add(page.saturating_mul(PAGE));
    let queues = transport.queue_count();
    let control = (queues >= 2)
        .then(|| {
            enable::<CONTROL>(
                &mut transport,
                &mut common,
                &mut control_ring,
                physical,
                CONTROL_RING_PAGE,
                0,
                event_index,
            )
        })
        .flatten();
    let cursor = control
        .is_some()
        .then(|| {
            enable::<CURSOR>(
                &mut transport,
                &mut common,
                &mut cursor_ring,
                physical,
                CURSOR_RING_PAGE,
                1,
                event_index,
            )
        })
        .flatten();
    let (Some((control_queue, control_notify)), Some((cursor_queue, cursor_notify))) =
        (control, cursor)
    else {
        refuse(b"queues");
        transport.give_up(&mut common);
        return None;
    };
    let control = Control::new(control_queue, area(SLOTS_PAGE));
    let cursor = Cursor::new(cursor_queue, area(CURSOR_AREA_PAGE));
    if u64::from(control.area_bytes()) > SLOTS_PAGES * PAGE || u64::from(cursor.area_bytes()) > PAGE
    {
        refuse(b"command areas");
        transport.give_up(&mut common);
        return None;
    }
    let mut card = Card {
        transport,
        common,
        notify: Mmio::new(registers, layout.notify),
        device,
        control,
        control_ring,
        slots: Dma::new(memory, SLOTS_PAGE, SLOTS_PAGES),
        control_notify,
        cursor,
        cursor_ring,
        cursor_area: Dma::new(memory, CURSOR_AREA_PAGE, 1),
        cursor_notify,
        entries: Dma::new(memory, ENTRIES_PAGE, ENTRIES_PAGES),
        entries_address: area(ENTRIES_PAGE),
        dma,
        fence: 0,
    };
    if card.transport.driver_ok(&mut card.common).is_err() {
        refuse(b"does not start");
        return None;
    }
    Some((card, address, features.bits() & FEATURE_EDID != 0))
}

/// Le pilote en service : la carte, l'image montrée, le curseur.
struct Driver {
    card: Card,
    image: Option<Image>,
    cursor: Option<Pinned>,
    /// Place du curseur, ramenée dans l'écran ; vrai s'il est montré.
    pointer: (u32, u32),
    shown: bool,
    /// Point actif de la forme.
    hot: (u32, u32),
    damage: Option<Damage>,
}

impl Driver {
    fn mode(&self) -> Option<(u32, u32)> {
        self.image.as_ref().map(|image| {
            let mode = image.scanout.mode();
            (mode.width(), mode.height())
        })
    }

    /// Montre une image de définition `mode`, à la place de l'ancienne.
    fn replace(&mut self, mode: Mode) -> Result<(), Fault> {
        if let Some(old) = self.image.take() {
            self.card.drop_image(old)?;
        }
        let image = self.card.show(mode)?;
        self.damage = image.scanout.damage();
        Line::new()
            .text(b"gpu: scanout ")
            .decimal(u64::from(mode.width()))
            .text(b"x")
            .decimal(u64::from(mode.height()))
            .text(b" shown, ")
            .decimal(image.scanout.pages())
            .text(b" pages pinned")
            .say();
        self.image = Some(image);
        if self.shown {
            self.update_cursor(true)?;
        }
        Ok(())
    }

    fn add(&mut self, rects: &gpu::Rects) {
        if let Some(damage) = self.damage.as_mut() {
            for rect in rects.iter().flatten() {
                damage.add(*rect);
            }
        }
    }

    /// Présente les zones abîmées : rend rectangles et pixels transférés.
    fn present(&mut self) -> Result<(u64, u64), Fault> {
        let (Some(image), Some(damage)) = (self.image.as_ref(), self.damage.as_mut()) else {
            return Err(Fault::Refused);
        };
        let scanout = image.scanout;
        let zones = *damage;
        if let Some(fresh) = scanout.damage() {
            *damage = fresh;
        }
        let mut commands = [Command::GetDisplayInfo; 2 * 16];
        let mut count = 0_usize;
        for zone in zones.rects() {
            for command in scanout.present(zone) {
                if let Some(slot) = commands.get_mut(count) {
                    *slot = command;
                    count = count.saturating_add(1);
                }
            }
        }
        if count > 0 {
            self.card.run(commands.get(..count).unwrap_or(&[]), true)?;
        }
        Ok((zones.rects().len() as u64, zones.pixels()))
    }

    fn ensure_cursor(&mut self) -> Option<u64> {
        if self.cursor.is_none() {
            let pages = u64::from(CURSOR_SIDE)
                .saturating_mul(u64::from(CURSOR_SIDE))
                .saturating_mul(4)
                / PAGE;
            let (pinned, entries) = self.card.pin(pages)?;
            let commands = [
                Command::Create {
                    id: CURSOR_ID,
                    format: command::FORMAT_B8G8R8A8,
                    width: CURSOR_SIDE,
                    height: CURSOR_SIDE,
                },
                Command::Attach {
                    id: CURSOR_ID,
                    entries,
                },
            ];
            if self.card.run(&commands, false).is_err() {
                pinned.release();
                return None;
            }
            self.cursor = Some(pinned);
        }
        self.cursor.as_ref().map(|pinned| pinned.memory)
    }

    /// Prend la forme de l'image du curseur et le montre (`show`) ou le
    /// cache.
    fn update_cursor(&mut self, show: bool) -> Result<(), Fault> {
        let (x, y) = self.pointer;
        let (hot_x, hot_y) = self.hot;
        self.shown = show;
        let id = if show && self.cursor.is_some() {
            CURSOR_ID
        } else {
            0
        };
        self.card.cursor_command(&Command::UpdateCursor {
            scanout: SCANOUT,
            x,
            y,
            id,
            hot_x,
            hot_y,
        })
    }

    fn cursor_set(&mut self, hot_x: u32, hot_y: u32) -> Result<(), Fault> {
        if self.cursor.is_none() {
            return Err(Fault::Refused);
        }
        let side = command::Rect {
            x: 0,
            y: 0,
            width: CURSOR_SIDE,
            height: CURSOR_SIDE,
        };
        self.card.run(
            &[Command::Transfer {
                id: CURSOR_ID,
                rect: side,
                offset: 0,
            }],
            false,
        )?;
        self.hot = (hot_x, hot_y);
        self.update_cursor(true)?;
        Line::new()
            .text(b"gpu: cursor 64x64 shown, hot ")
            .decimal(u64::from(hot_x))
            .text(b",")
            .decimal(u64::from(hot_y))
            .say();
        Ok(())
    }

    fn cursor_move(&mut self, x: i32, y: i32) -> Result<(), Fault> {
        let (width, height) = self.mode().unwrap_or((1, 1));
        let fit = |value: i32, limit: u32| {
            u32::try_from(value).map_or(0, |value| value.min(limit.saturating_sub(1)))
        };
        self.pointer = (fit(x, width), fit(y, height));
        if !self.shown {
            return Ok(());
        }
        let (x, y) = self.pointer;
        self.card.cursor_command(&Command::MoveCursor {
            scanout: SCANOUT,
            x,
            y,
        })
    }

    /// La carte a-t-elle changé de définition ? Rend la nouvelle, une fois
    /// montrée.
    fn follow(&mut self) -> Result<Option<(u32, u32)>, Fault> {
        if !self.card.display_changed()? {
            return Ok(None);
        }
        let Some(mode) = self.card.mode()? else {
            return Ok(None);
        };
        if Some((mode.width(), mode.height())) == self.mode() {
            return Ok(None);
        }
        say(b"gpu: display changed\n");
        self.replace(mode)?;
        Ok(self.mode())
    }
}

/// Répond `words` avec un double de `memory` réduit à lire, écrire et
/// projeter.
fn grant(buffer: &mut Buffer, memory: u64, words: Words) -> Words {
    let granted = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    let Ok(double) = handle_duplicate(memory, rights(granted.union(Rights::TRANSFER)), 0, 0) else {
        return gpu::status(gpu::STATUS_DEVICE);
    };
    buffer.attach(double, granted);
    if reply(message_info(0, 1, gpu::LABEL, false), words).is_err() {
        // Tout ou rien : le double n'est pas parti.
        let _ = handle_close(double);
        return gpu::status(gpu::STATUS_BAD_REQUEST);
    }
    // Réponse déjà faite.
    [u64::MAX; 4]
}

/// Sert `call` ; rend la réponse à faire (`[u64::MAX; 4]` : déjà faite),
/// ou la carte en faute.
fn serve(
    server: &mut Server,
    driver: &mut Driver,
    buffer: &mut Buffer,
    call: &Call,
) -> Result<Words, Fault> {
    let refused = |fault| match fault {
        Fault::Refused => Ok(gpu::status(gpu::STATUS_DEVICE)),
        Fault::Broken => Err(Fault::Broken),
    };
    match server.decide(call) {
        Action::Reply(words) => Ok(words),
        Action::GrantScanout(words) => match driver.image.as_ref() {
            Some(image) => {
                // Une image prise : tout est à présenter.
                if let Some(damage) = driver.damage.as_mut() {
                    damage.add_all();
                }
                Ok(grant(buffer, image.pages.memory, words))
            }
            None => Ok(gpu::status(gpu::STATUS_DEVICE)),
        },
        Action::GrantCursor(words) => match driver.ensure_cursor() {
            Some(memory) => Ok(grant(buffer, memory, words)),
            None => Ok(gpu::status(gpu::STATUS_DEVICE)),
        },
        Action::Damage(rects) => {
            driver.add(&rects);
            Ok(Server::ok())
        }
        Action::Present(rects) => {
            driver.add(&rects);
            match driver.present() {
                Ok((count, pixels)) => Ok(Server::presented(count, pixels)),
                Err(fault) => refused(fault),
            }
        }
        Action::CursorSet { hot_x, hot_y } => match driver.cursor_set(hot_x, hot_y) {
            Ok(()) => Ok(Server::ok()),
            Err(fault) => refused(fault),
        },
        Action::CursorMove { x, y } => match driver.cursor_move(x, y) {
            Ok(()) => Ok(Server::ok()),
            Err(fault) => refused(fault),
        },
        Action::CursorHide => match driver.update_cursor(false) {
            Ok(()) => Ok(Server::ok()),
            Err(fault) => refused(fault),
        },
    }
}

/// Réclame la carte et montre sa première image ; `None` : pas de carte.
fn start(buffer: &mut Buffer, manager: u64) -> Option<Driver> {
    let (mut card, address, edid) = bring_up(&mut ScreenLink {
        endpoint: manager,
        buffer,
        timeout: Some(REGISTRY_TIMEOUT_NS),
    })?;
    let line = place(Line::new().text(b"gpu: virtio-gpu at "), address);
    let mode = match card.mode() {
        Ok(Some(mode)) => mode,
        Ok(None) => {
            line.text(b", no display enabled").say();
            return None;
        }
        Err(_) => fail(b"display info", EXIT_CARD),
    };
    let mut line = line
        .text(b", display ")
        .decimal(u64::from(mode.width()))
        .text(b"x")
        .decimal(u64::from(mode.height()));
    if edid {
        match card.run(&[Command::GetEdid { scanout: SCANOUT }], false) {
            Ok(Some(Reply::Edid(Some(read)))) => {
                line = line.text(b", screen ").text(&read.maker());
            }
            Ok(_) | Err(Fault::Refused) => line = line.text(b", screen unreadable"),
            Err(Fault::Broken) => fail(b"edid", EXIT_CARD),
        }
    }
    line.say();
    let mut driver = Driver {
        card,
        image: None,
        cursor: None,
        pointer: (0, 0),
        shown: false,
        hot: (0, 0),
        damage: None,
    };
    if driver.replace(mode).is_err() {
        fail(b"first scanout", EXIT_CARD);
    }
    Some(driver)
}

// Le point d'entrée que `basalte-sys` appelle doit garder son nom, et le
// tampon de messages se prend au mot de départ : ce sont les deux seuls
// `unsafe` du service.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64, _: u64) -> ! {
    // SAFETY: `word` est le mot de départ donné par `init` à ce fil, le
    // fil initial ; aucun autre `Buffer` n'est construit.
    let Some(mut buffer) = (unsafe { Buffer::new(word) }) else {
        fail(b"no message buffer", EXIT_KERNEL)
    };
    buffer.open_log();
    let Some(block) = buffer.start_block() else {
        fail(b"start block", EXIT_KERNEL)
    };
    let Some(endpoint) = block.handle(Cap::Receive).map(u64::from) else {
        fail(b"no receive capability", EXIT_KERNEL)
    };
    let manager = block
        .find(|cap| matches!(cap, Cap::Registry(..)))
        .and_then(|grant| grant.handle)
        .map(u64::from);
    let Some(manager) = manager else {
        fail(b"no registry capability", EXIT_KERNEL)
    };

    let mut driver = start(&mut buffer, manager);
    // Une génération tirée de l'horloge : relancé, le pilote en a une
    // autre, et le compositeur reprend l'image.
    let mut server = Server::new(
        driver.as_ref().and_then(Driver::mode),
        CAP_SCANOUT | CAP_CURSOR,
    )
    .starting_at(clock_now(0).unwrap_or(1));
    let mut next_check = 0_u64;
    #[cfg(feature = "essai-mort")]
    let mut death = death::Death {
        restarted: basalte_manifest::StartWord::decode(word).restarts != 0,
        presents: 0,
    };

    loop {
        // Aucune poignée n'est acceptée.
        buffer.accept(0);
        let now = clock_now(0).unwrap_or(0);
        if now >= next_check {
            next_check = now.saturating_add(EVENTS_NS);
            if let Some(driver) = driver.as_mut() {
                match driver.follow() {
                    Ok(Some(mode)) => server.set_mode(Some(mode)),
                    Ok(None) => {}
                    Err(Fault::Refused) => server.set_mode(None),
                    Err(Fault::Broken) => fail(b"card broken", EXIT_CARD),
                }
            }
        }
        let deadline = if driver.is_some() {
            next_check
        } else {
            u64::MAX
        };
        let message = match receive(endpoint, deadline) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => continue,
            Ok(message) => message,
            Err(SysError::TimedOut | SysError::WouldBlock) => continue,
            Err(_) => fail(b"receive", EXIT_KERNEL),
        };
        let call = Call::from_info(message.label, message.info, message.words);
        #[cfg(feature = "essai-mort")]
        death.check(&call);
        let words = match driver.as_mut() {
            Some(driver) => match serve(&mut server, driver, &mut buffer, &call) {
                Ok(words) => words,
                Err(_) => {
                    let _ = reply(
                        message_info(0, 0, gpu::LABEL, false),
                        gpu::status(gpu::STATUS_DEVICE),
                    );
                    fail(b"card broken", EXIT_CARD)
                }
            },
            None => match server.decide(&call) {
                Action::Reply(words) => words,
                _ => gpu::status(gpu::STATUS_DEVICE),
            },
        };
        if words != [u64::MAX; 4] {
            // Un appelant mort entre-temps n'attend plus de réponse.
            let _ = reply(message_info(0, 0, gpu::LABEL, false), words);
        }
        if driver.as_mut().is_some_and(|driver| driver.card.broken()) {
            fail(b"card broken", EXIT_CARD);
        }
    }
}
