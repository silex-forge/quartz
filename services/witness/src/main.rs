//! Témoin des pilotes de Quartz : un programme d'essai, jamais livré.
//!
//! Il tient la place du compositeur dans les scénarios. Le manifeste lui
//! donne le droit d'appeler les pilotes, dans cet ordre :
//!
//! ```text
//! caps = [endpoint:ps2, endpoint:fb, endpoint:inventory, endpoint:xhci, registry:0x8, endpoint:disk]
//! ```
//!
//! Le dernier est un point d'appel vers le gestionnaire de périphériques
//! dont le masque ne permet que l'affichage : le témoin vérifie qu'il n'en
//! obtient ni un contrôleur USB, ni rien d'une fonction qu'il ne tient pas.
//! Du disque il ne tient que le relais de lecture seule ([`disk`]).
//! Construit avec `reseau`, il tient aussi le point d'appel du pilote de
//! la carte réseau et y fait passer une requête ARP (`net`).
//!
//! Il s'abonne aux deux sources d'entrées, PS/2 et USB, avec la même
//! notification et un bit par source, comme le fera le bureau.
//!
//! Il prend l'écran, le peint en quatre quarts (rouge, vert, bleu, blanc),
//! puis écrit au journal chaque événement d'entrée reçu. Il lit aussi sans
//! réveil, à échéance : c'est ainsi qu'il remarque un pilote relancé. Il
//! échoue s'il trouve ainsi des événements que le pilote n'a pas annoncés.
#![no_std]
#![no_main]

mod disk;
#[cfg(feature = "reseau")]
mod net;
#[cfg(feature = "partition")]
mod partition;

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Error as SysError, INIT_SELF, MAX_MAP_PAGES, clock_now, memory_map,
    notification_create, process_exit, wait,
};
use quartz_fb::Geometry;
use quartz_hid::Transition;
use quartz_rt::{Buffer, InputLink, InventoryLink, Line, ScreenLink, say};
use quartz_wire::input::{Client, Error, Event};
use quartz_wire::registry::{self, Claim, Interrupt, What};
use quartz_wire::{inventory, screen};

/// Marque lue par les contrôles d'une archive : ce binaire journalise les
/// frappes, il n'est pas à livrer.
#[used]
static TEST_BUILD: [u8; 27] = *b"QUARTZ-TEST-BUILD: witness\n";

/// Poignées de départ, dans l'ordre du manifeste.
const INPUT: u64 = 2;
const SCREEN: u64 = 3;
const INVENTORY: u64 = 4;
const USB: u64 = 5;
const REGISTRY: u64 = 6;
const DISK: u64 = 7;
#[cfg(feature = "partition")]
const PARTITION: u64 = 8;
#[cfg(feature = "reseau")]
const NETWORK: u64 = 8;

/// Les sources d'entrées : poignée, bit levé par le pilote, nom au
/// journal.
const SOURCES: [(u64, u64, &[u8]); 2] = [(INPUT, 1, b""), (USB, 2, b"usb ")];
/// Lecture sans réveil : délai après lequel un pilote relancé est vu.
const HEARTBEAT_NS: u64 = 200_000_000;
/// Où le tampon d'écran est projeté.
const SCREEN_VA: u64 = 344 << 30;
const PAGE: u64 = 4096;

fn fail(why: &[u8]) -> ! {
    say(b"witness: FAILED ");
    say(why);
    say(b"\n");
    process_exit(1)
}

/// Projette tout le tampon, par tranches bornées.
fn map(handle: u64, bytes: u64) -> Result<(), SysError> {
    let pages = bytes.div_ceil(PAGE);
    let mut done = 0;
    while done < pages {
        let count = pages.saturating_sub(done).min(MAX_MAP_PAGES);
        memory_map(
            u64::from(INIT_SELF),
            handle,
            SCREEN_VA.saturating_add(done.saturating_mul(PAGE)),
            done,
            count,
            ACCESS_READ | ACCESS_WRITE,
        )?;
        done = done.saturating_add(count);
    }
    Ok(())
}

/// Peint quatre quarts : rouge et vert en haut, bleu et blanc en bas.
#[allow(unsafe_code)]
fn paint(geometry: &Geometry) {
    let (width, height) = (geometry.width(), geometry.height());
    let format = geometry.format();
    for y in 0..height {
        for x in 0..width {
            let argb = match (x < width / 2, y < height / 2) {
                (true, true) => 0xFFFF_0000,
                (false, true) => 0xFF00_FF00,
                (true, false) => 0xFF00_00FF,
                (false, false) => 0xFFFF_FFFF,
            };
            let offset = u64::from(y)
                .saturating_mul(u64::from(geometry.stride()))
                .saturating_add(u64::from(x).saturating_mul(4));
            // Jamais au-delà de ce que la géométrie vérifiée couvre.
            if offset.saturating_add(4) > u64::from(geometry.bytes()) {
                continue;
            }
            let Ok(address) = usize::try_from(SCREEN_VA.saturating_add(offset)) else {
                continue;
            };
            let pixel: *mut u32 = core::ptr::with_exposed_provenance_mut(address);
            // SAFETY: `map` a projeté en écriture `geometry.bytes()` octets
            // à `SCREEN_VA`, et `offset + 4` ne les dépasse pas ; l'adresse
            // est alignée sur 4 (base alignée sur une page, pas et
            // décalage multiples de 4).
            unsafe { pixel.write_volatile(format.encode(argb)) };
        }
    }
}

fn screen(buffer: &mut Buffer) {
    let mut link = ScreenLink {
        endpoint: SCREEN,
        buffer,
    };
    match screen::acquire(&mut link) {
        Ok(screen) => {
            if map(screen.handle, u64::from(screen.geometry.bytes())).is_err() {
                fail(b"screen mapping");
            }
            paint(&screen.geometry);
            Line::new()
                .text(b"witness: screen ")
                .decimal(u64::from(screen.geometry.width()))
                .text(b"x")
                .decimal(u64::from(screen.geometry.height()))
                .text(b" painted")
                .say();
            // Une seconde demande du même client est servie : c'est ce
            // que fait un compositeur relancé.
            match screen::acquire(&mut link) {
                Ok(again) => {
                    screen::Link::discard(&mut link, again.handle);
                    say(b"witness: screen granted again to its holder\n");
                }
                Err(_) => fail(b"second screen request"),
            }
        }
        Err(screen::Error::Refused(status)) => Line::new()
            .text(b"witness: screen refused ")
            .decimal(status)
            .say(),
        Err(screen::Error::Link(_)) => fail(b"screen link"),
        Err(screen::Error::Malformed | screen::Error::Geometry(_)) => fail(b"screen reply"),
    }
}

fn trace(source: &[u8], event: Event) {
    let line = Line::new().text(b"witness: ").text(source);
    match event {
        Event::Key { usage, transition } => line.text(b"key ").hex(usage).text(match transition {
            Transition::Pressed => b" pressed",
            Transition::Repeated => b" repeated",
            Transition::Released => b" released",
        }),
        Event::Pointer {
            dx,
            dy,
            wheel,
            buttons,
        } => line
            .text(b"pointer dx ")
            .signed(i64::from(dx))
            .text(b" dy ")
            .signed(i64::from(dy))
            .text(b" wheel ")
            .signed(i64::from(wheel))
            .text(b" buttons ")
            .hex(buttons),
        Event::Lost => line.text(b"state lost"),
        Event::Present(presence) => line
            .text(b"present")
            .text(if presence.keyboard { b" keyboard" } else { b"" })
            .text(if presence.pointer { b" pointer" } else { b"" })
            .text(if presence.keyboard || presence.pointer {
                b""
            } else {
                b" nothing"
            }),
    }
    .say();
}

/// Écrit au journal, ligne par ligne, l'inventaire que sert `endpoint` :
/// celui du service d'inventaire (`name` vide) ou celui d'un pilote, dont
/// la liste peut changer entre deux lectures (une ligne qui manque finit
/// la lecture sans faute).
fn list_inventory(endpoint: u64, name: &[u8]) {
    let mut link = InventoryLink { endpoint };
    let Ok(count) = inventory::count(&mut link) else {
        fail(b"inventory count")
    };
    for index in 0..count {
        let line = match inventory::line(&mut link, index) {
            Ok(line) => line,
            Err(inventory::Error::Refused(inventory::STATUS_NO_LINE)) if !name.is_empty() => break,
            Err(_) => fail(b"inventory line"),
        };
        Line::new()
            .text(b"witness: ")
            .text(name)
            .text(b"inventory ")
            .decimal(line.section as u64)
            .text(b" ")
            .text(line.label().as_bytes())
            .text(b" = ")
            .text(line.value().as_bytes())
            .say();
    }
    Line::new()
        .text(b"witness: ")
        .text(name)
        .text(b"inventory read, ")
        .decimal(count as u64)
        .text(b" lines")
        .say();
}

/// Le gestionnaire de périphériques ne confie rien hors du masque du
/// manifeste : ici l'affichage seul, et le témoin demande de l'USB.
fn registry_bounds(buffer: &mut Buffer) {
    let mut link = ScreenLink {
        endpoint: REGISTRY,
        buffer,
    };
    let denied = registry::Error::Refused(registry::STATUS_DENIED);
    // Un contrôleur xHCI, que le pilote tient déjà quand il y en a un, et
    // le pont hôte, que personne ne tient : ni l'un ni l'autre n'est de
    // l'affichage.
    for class in [0x0C_03_30, 0x06_00_00] {
        if registry::claim(&mut link, class, 0, 1) != Err(denied) {
            fail(b"registry gave a class outside the mask");
        }
    }
    // Une fonction qu'il n'a pas réclamée, à l'adresse où les scénarios
    // posent le contrôleur xHCI (00:03.0) : rien à prendre.
    let forged = Claim {
        address: 0x0018,
        interrupt: Interrupt::MsiX,
        registers: 0x4000,
        dma_pages: 1,
    };
    for what in [What::Registers, What::Dma, What::Interrupt] {
        if registry::take(&mut link, &forged, what) != Err(denied) {
            fail(b"registry gave a function to one who does not hold it");
        }
    }
    say(b"witness: registry denies what the mask does not allow\n");
}

// Le point d'entrée que `basalte-sys` appelle doit garder son nom, et le
// tampon de messages se prend au mot de départ.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64, _: u64) -> ! {
    // SAFETY: `word` est le mot de départ donné par `init` à ce fil, le
    // fil initial ; aucun autre `Buffer` n'est construit.
    let Some(mut buffer) = (unsafe { Buffer::new(word) }) else {
        fail(b"no message buffer")
    };
    screen(&mut buffer);
    list_inventory(INVENTORY, b"");
    registry_bounds(&mut buffer);
    disk::check(DISK, &mut buffer);
    #[cfg(feature = "partition")]
    partition::check(PARTITION, &mut buffer);
    #[cfg(feature = "reseau")]
    net::check(NETWORK, &mut buffer);
    list_inventory(DISK, b"disk ");

    let Ok(notification) = notification_create() else {
        fail(b"notification")
    };
    let mut clients = SOURCES.map(|(_, bit, _)| Client::new(bit));
    // Faux quand le témoin lit sans avoir été réveillé.
    let mut woken = true;
    loop {
        let mut events = false;
        for ((endpoint, _, name), client) in SOURCES.iter().zip(&mut clients) {
            let mut link = InputLink {
                endpoint: *endpoint,
                notification,
                buffer: &mut buffer,
            };
            // Vrai quand la source a dit ce qui est présent : le pilote
            // USB sert alors la liste de ce qui est branché.
            let mut changed = false;
            loop {
                match client.next(&mut link) {
                    Ok(Some(event)) => {
                        events = true;
                        trace(name, event);
                        changed |= matches!(event, Event::Present(_));
                    }
                    Ok(None) => break,
                    Err(Error::Link(_)) => fail(b"input link"),
                    Err(Error::Refused(_)) => fail(b"input refused"),
                    Err(Error::Malformed) => fail(b"input reply"),
                }
            }
            if changed && *endpoint == USB {
                list_inventory(USB, name);
            }
        }
        // Un pilote lève la notification avant de servir la lecture qui
        // rend l'événement : des événements trouvés sans réveil et sans
        // bits levés trahissent un pilote qui ne réveille pas.
        if events && !woken && wait(notification, 0).is_err() {
            fail(b"events without notification");
        }
        let Ok(now) = clock_now(0) else {
            fail(b"clock")
        };
        woken = match wait(notification, now.saturating_add(HEARTBEAT_NS)) {
            Ok(_) => true,
            Err(SysError::TimedOut) => false,
            Err(_) => fail(b"wait"),
        };
    }
}
