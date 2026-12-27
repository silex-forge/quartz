//! Pilote d'affichage des cartes Intel intégrées (8086:7d55 et 8086:7d51),
//! service de Basalte.
//!
//! ```text
//! caps = [receive, registry:0x02030000, log]
//! ```
//!
//! Il reprend l'écran que le micrologiciel UEFI a allumé, sans le
//! reprogrammer (`quartz_igd`), et sert au compositeur le protocole de la
//! carte graphique (`quartz_wire::gpu`), l'image de balayage seulement : le
//! compositeur compose dans une mémoire ordinaire, le pilote copie les
//! zones changées dans l'image que l'écran ne lit pas, puis bascule au
//! rafraîchissement. La réponse à « présenter » part quand l'image est à
//! l'écran : le compositeur suit la cadence de la dalle.
//!
//! **Au moindre doute, rien n'est touché** : le pilote dit pourquoi au
//! journal, n'offre pas d'écran, et le compositeur reste sur le tampon du
//! micrologiciel. Si le doute vient après une bascule, l'image du
//! micrologiciel, restée intacte, est remontrée, puis la table d'adresses
//! rendue telle qu'elle était. Le pilote ne réessaie pas : relancé après
//! une mort, il défait ce que le précédent a laissé et s'abstient.
//!
//! Il ne tient ni la racine des périphériques, ni part DMA, ni
//! interruption : le gestionnaire lui confie les registres, la table
//! d'adresses et la mémoire volée. Il ne projette que les deux premiers
//! mébioctets des registres, et n'en écrit qu'un, l'adresse de l'image. Il
//! ne demande jamais que sa maîtrise du bus soit coupée : l'écran
//! s'éteindrait.
#![no_std]
#![no_main]

use core::sync::atomic::{Ordering, fence};

use basalte_manifest::{Cap, StartWord};
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Rights, clock_now, handle_close, handle_duplicate, memory_create,
    message_info, process_exit, receive, reply,
};
use quartz_fb::{Damage, Geometry, RawFormat, RawMode};
use quartz_igd::{
    Abstain, Firmware, Flip, Memory as _, Pair, Plan, Recovery, Registers, Seen, Step, Stolen,
    Surface, examine, give_back, home, install, left, look, regs, stolen,
};
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{
    Buffer, Line, REGISTRY_TIMEOUT_NS, Say, ScreenLink, kernel_why, pause, place, rights, say,
};
use quartz_wire::gpu::{self, Action, CAP_SCANOUT, Server};
use quartz_wire::registry::{self, Claim, STOLEN_TABLE_BYTES, What};
use quartz_wire::{Call, Words};

/// Classe des cartes graphiques compatibles VGA.
const CLASS_VGA: u32 = 0x03_00_00;

/// Où tout est projeté.
const REGISTERS_VA: u64 = 376 << 30;
const TABLE_VA: u64 = 377 << 30;
const STOLEN_VA: u64 = 378 << 30;
const CLIENT_VA: u64 = 380 << 30;
/// Ce qui est projeté des registres : tous ceux de `quartz_igd::regs`, et
/// pas la seconde moitié du BAR, qui est la table d'adresses.
const REGISTERS_BYTES: u64 = 2 << 20;

/// Entre deux regards à la carte pendant une bascule.
const LOOK_NS: u64 = 1_000_000;
/// Un écran allumé rafraîchit au moins une fois dans ce temps.
const ALIVE_NS: u64 = 100_000_000;

/// Codes de sortie, comme les autres pilotes.
const EXIT_KERNEL: u64 = 4;

fn fail(why: &'static [u8]) -> ! {
    say(b"igd: FAILED ");
    say(why);
    say(b"\n");
    process_exit(EXIT_KERNEL)
}

fn now() -> u64 {
    clock_now(0).unwrap_or(0)
}

/// Les registres de la carte.
#[derive(Clone, Copy)]
struct Card(Region);

impl Registers for Card {
    fn read(&mut self, offset: u32) -> u32 {
        self.0.read32(u64::from(offset))
    }
}

impl Surface for Card {
    fn show(&mut self, offset: u32, address: u32) {
        // Les pixels et la table d'abord : l'écriture combinée est vidée
        // avant que la carte n'apprenne la nouvelle adresse.
        fence(Ordering::SeqCst);
        self.0.write32(u64::from(offset), address);
        // Relue : l'écriture est arrivée.
        let _ = self.0.read32(u64::from(offset));
    }
}

/// Pourquoi le pilote n'offre pas d'écran.
enum Reason {
    /// Ce que dit la logique.
    Doubt(Abstain),
    /// Le reste.
    Other(&'static [u8]),
}

impl From<Abstain> for Reason {
    fn from(why: Abstain) -> Self {
        Self::Doubt(why)
    }
}

impl Reason {
    const fn why(&self) -> &'static [u8] {
        match self {
            Self::Doubt(why) => why.why(),
            Self::Other(why) => why,
        }
    }
}

/// La table d'adresses et la mémoire volée, projetées.
struct Memory {
    table: Region,
    data: Region,
    place: Stolen,
}

impl quartz_igd::Memory for Memory {
    fn entry(&mut self, index: u32) -> u64 {
        self.table.read64(u64::from(index).saturating_mul(8))
    }

    fn set_entry(&mut self, index: u32, value: u64) {
        self.table
            .write64(u64::from(index).saturating_mul(8), value);
    }

    fn load(&mut self, offset: u64) -> u64 {
        self.data.read64(offset)
    }

    fn store(&mut self, offset: u64, value: u64) {
        self.data.write64(offset, value);
    }

    fn settle(&mut self) {
        // L'écriture combinée est vidée.
        fence(Ordering::SeqCst);
    }
}

impl Memory {
    /// Rend la table d'adresses comme la fiche le dit. Faux : elle n'est
    /// pas rendue, ou il n'y a pas de fiche.
    fn restore(&mut self) -> bool {
        let place = self.place;
        left(self, &place).is_some_and(|record| give_back(self, &place, &record))
    }
}

/// L'écran repris.
struct Driver {
    card: Card,
    memory: Memory,
    firmware: Firmware,
    plan: Plan,
    flip: Flip,
    pair: Pair,
    /// La mémoire où le compositeur compose, et sa projection.
    client: (u64, Region),
}

/// Réclame la carte. `None` : il n'y en a pas, ou pas pour ce pilote.
fn claim(link: &mut ScreenLink<'_>) -> Option<(Claim, Card)> {
    let claim = match registry::claim(link, CLASS_VGA, 0, 0) {
        Ok(Some(claim)) => claim,
        Ok(None) => {
            say(b"igd: no supported card\n");
            return None;
        }
        Err(registry::Error::Link(error)) => {
            Line::new()
                .text(b"igd: device manager does not answer (")
                .text(kernel_why(error))
                .text(b")")
                .say();
            return None;
        }
        Err(_) => {
            say(b"igd: card refused by the device manager\n");
            return None;
        }
    };
    if claim.registers < REGISTERS_BYTES {
        say(b"igd: registers too short\n");
        return None;
    }
    let Ok(handle) = registry::take(link, &claim, What::Registers) else {
        say(b"igd: registers refused by the device manager\n");
        return None;
    };
    let region = Region::map(
        handle,
        REGISTERS_VA,
        REGISTERS_BYTES / PAGE,
        ACCESS_READ | ACCESS_WRITE,
    );
    let Ok(region) = region else {
        fail(b"registers not mapped")
    };
    Some((claim, Card(region)))
}

/// Prend la table d'adresses et la mémoire volée.
fn memory(link: &mut ScreenLink<'_>, claim: &Claim, card: &mut Card) -> Result<Memory, Reason> {
    let place = stolen(card)?;
    let refused = Reason::Other(b"stolen memory not lent");
    let Ok(table) = registry::take(link, claim, What::StolenTable) else {
        return Err(refused);
    };
    let Ok(data) = registry::take_stolen(link, claim) else {
        return Err(refused);
    };
    if data.bytes != place.bytes {
        return Err(Abstain::StolenUnknown.into());
    }
    let access = ACCESS_READ | ACCESS_WRITE;
    let table = Region::map(table, TABLE_VA, STOLEN_TABLE_BYTES / PAGE, access);
    let data = Region::map(data.handle, STOLEN_VA, data.bytes / PAGE, access);
    match (table, data) {
        (Ok(table), Ok(data)) => Ok(Memory { table, data, place }),
        _ => Err(Reason::Other(b"stolen memory not mapped (quota?)")),
    }
}

/// Défait ce qu'un pilote mort a laissé : rend l'écran au micrologiciel,
/// puis la table d'adresses.
fn undo(card: &mut Card, memory: &mut Memory) -> Result<(), Reason> {
    let place = memory.place;
    let Some(record) = left(memory, &place) else {
        return Ok(());
    };
    // Une bascule peut être en route : le temps qu'elle finisse.
    let started = now();
    let firmware = loop {
        match examine(card) {
            Err(Abstain::Moving) if now().saturating_sub(started) < ALIVE_NS => {
                let _ = pause(LOOK_NS);
            }
            other => break other?,
        }
    };
    let recovery = record.recovery(firmware.surface, memory.entry(record.first));
    if recovery == Recovery::Nothing {
        return Ok(());
    }
    if recovery == Recovery::Surface {
        let surface = firmware.pipe.at(regs::PLANE_SURF);
        card.show(surface, record.home);
        let started = now();
        loop {
            let Seen { armed, live, .. } = look(card, &firmware);
            if armed == record.home && live == record.home {
                break;
            }
            if now().saturating_sub(started) >= quartz_igd::CONFIRM_NS {
                // La table reste : la carte la lit peut-être encore.
                return Err(Reason::Other(
                    b"firmware image not confirmed after a restart",
                ));
            }
            let _ = pause(LOOK_NS);
        }
    }
    if !give_back(memory, &place, &record) {
        return Err(Reason::Other(
            b"firmware image shown, address table NOT restored",
        ));
    }
    say(b"igd: screen given back to the firmware image after a restart\n");
    Ok(())
}

/// Vrai si le compteur de rafraîchissements avance.
fn alive(card: &mut Card, firmware: &Firmware) -> bool {
    let first = look(card, firmware).frame;
    let started = now();
    while now().saturating_sub(started) < ALIVE_NS {
        let _ = pause(LOOK_NS);
        if look(card, firmware).frame != first {
            return true;
        }
    }
    false
}

/// Reprend l'écran : tout est lu et jugé avant la première écriture, et
/// rien n'est encore montré au retour.
fn take_over(mut card: Card, mut memory: Memory) -> Result<Driver, Reason> {
    let place = memory.place;
    let firmware = examine(&mut card)?;
    let found = home(&firmware, &place, |index| memory.entry(index))?;
    let plan = Plan::new(&firmware, &place, &found)?;
    let [one, two] = plan.images;
    let flip = Flip::new(firmware.surface, [one.surface, two.surface])
        .ok_or(Reason::Other(b"image addresses overlap"))?;
    if !alive(&mut card, &firmware) {
        return Err(Reason::Other(b"screen does not refresh"));
    }
    // Le compositeur compose à pas serré, dans une mémoire ordinaire.
    let stride = firmware.width.saturating_mul(4);
    let bytes = u64::from(stride)
        .saturating_mul(u64::from(firmware.height))
        .next_multiple_of(PAGE);
    let geometry = Geometry::new(&RawMode {
        width: firmware.width,
        height: firmware.height,
        stride,
        bytes,
        format: RawFormat::Bgrx,
    })
    .map_err(|_| Reason::Other(b"screen size"))?;
    let pages = bytes / PAGE;
    let client = memory_create(pages)
        .and_then(|handle| Region::map(handle, CLIENT_VA, pages, ACCESS_READ).map(|r| (handle, r)))
        .map_err(|_| Reason::Other(b"no memory for the image (quota?)"))?;

    let posed = install(&mut memory, &place, &plan, firmware.surface);
    // L'image du micrologiciel n'a pas bougé sous nos écritures.
    let kept = home(&firmware, &place, |index| memory.entry(index));
    if !posed || kept != Ok(found) {
        return Err(Reason::Other(if memory.restore() {
            b"address table does not hold what is written"
        } else {
            b"address table does not hold what is written, NOT restored"
        }));
    }
    Ok(Driver {
        card,
        memory,
        firmware,
        plan,
        flip,
        pair: Pair::new(&geometry),
        client,
    })
}

impl Driver {
    /// Copie `damage` de la mémoire du compositeur dans l'image de rang
    /// `rank`, que l'écran ne lit pas.
    fn draw(&self, rank: usize, damage: &Damage) -> bool {
        let Some(image) = self.plan.images.get(rank) else {
            return false;
        };
        let (from, to) = (
            u64::from(self.firmware.width).saturating_mul(4),
            u64::from(self.firmware.stride),
        );
        damage.rects().iter().all(|rect| {
            let left = u64::from(rect.x0()).saturating_mul(4);
            let bytes = rect.x1().saturating_sub(rect.x0()).saturating_mul(4) as usize;
            (rect.y0()..rect.y1()).all(|line| {
                let at = |pitch: u64| u64::from(line).saturating_mul(pitch).saturating_add(left);
                self.memory.data.copy(
                    image.offset.saturating_add(at(to)),
                    &self.client.1,
                    at(from),
                    bytes,
                )
            })
        })
    }

    /// Montre ce que le compositeur a composé ; rend les rectangles et les
    /// pixels copiés une fois l'image à l'écran. `None` : l'écran est
    /// rendu au micrologiciel, ou la carte n'écoute plus.
    fn present(&mut self) -> Option<(u64, u64)> {
        let rank = self.flip.hidden()?;
        let damage = self.pair.missing(rank);
        let mut step = if self.draw(rank, &damage) {
            self.flip.arm(&look(&mut self.card, &self.firmware), now())
        } else {
            self.flip.leave(now())
        };
        let surface = self.firmware.pipe.at(regs::PLANE_SURF);
        loop {
            match step {
                Step::Shown => {
                    self.pair.shown(rank);
                    return Some((damage.rects().len() as u64, damage.pixels()));
                }
                Step::Show(address) => self.card.show(surface, address),
                Step::Home => {
                    self.retire(true);
                    return None;
                }
                Step::Lost => {
                    self.retire(false);
                    return None;
                }
                Step::Wait => {}
            }
            let _ = pause(LOOK_NS);
            let seen = look(&mut self.card, &self.firmware);
            step = self.flip.watch(&seen, now());
        }
    }

    /// L'écran est quitté pour de bon. La table n'est rendue que si la
    /// carte ne lit plus nos images.
    fn retire(&mut self, home: bool) {
        let restored = home && self.memory.restore();
        say(match (home, restored) {
            (true, true) => b"igd: flip not confirmed, back to the firmware image\n" as &[u8],
            (true, false) => {
                b"igd: flip not confirmed, back to the firmware image, address table NOT restored\n"
            }
            _ => b"igd: card does not answer, firmware image asked for but NOT confirmed\n",
        });
    }
}

/// Réclame la carte et reprend son écran ; `None`, la raison au journal :
/// l'écran reste au tampon du micrologiciel.
fn start(buffer: &mut Buffer, manager: u64, restarted: bool) -> Option<Driver> {
    let link = &mut ScreenLink {
        endpoint: manager,
        buffer,
        timeout: Some(REGISTRY_TIMEOUT_NS),
    };
    let (claim, mut card) = claim(link)?;
    let taken = memory(link, &claim, &mut card).and_then(|mut memory| {
        undo(&mut card, &mut memory)?;
        if restarted {
            return Err(Reason::Other(b"started again after a death"));
        }
        take_over(card, memory)
    });
    let line = place(Line::new().text(b"igd: card at "), claim.address);
    match taken {
        Ok(driver) => {
            let step = driver.firmware.step;
            line.text(b", display 14.00 step ")
                .decimal(u64::from(step))
                .text(b", ")
                .decimal(u64::from(driver.firmware.width))
                .text(b"x")
                .decimal(u64::from(driver.firmware.height))
                .text(b", firmware screen taken over, two images")
                .say();
            Some(driver)
        }
        Err(why) => {
            line.text(b" left to the firmware image (")
                .text(why.why())
                .text(b")")
                .say();
            None
        }
    }
}

/// Répond avec un double de la mémoire de l'image, réduit à lire, écrire
/// et projeter ; rend la réponse à faire si elle n'est pas partie.
fn grant(buffer: &mut Buffer, memory: u64, words: Words) -> Option<Words> {
    let granted = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    let Ok(double) = handle_duplicate(memory, rights(granted.union(Rights::TRANSFER)), 0, 0) else {
        return Some(gpu::status(gpu::STATUS_DEVICE));
    };
    buffer.attach(double, granted);
    if reply(message_info(0, 1, gpu::LABEL, false), words).is_ok() {
        return None;
    }
    // Tout ou rien : le double n'est pas parti.
    let _ = handle_close(double);
    Some(gpu::status(gpu::STATUS_BAD_REQUEST))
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
        fail(b"no message buffer")
    };
    buffer.open_log();
    let Some(block) = buffer.start_block() else {
        fail(b"start block")
    };
    let Some(endpoint) = block.handle(Cap::Receive).map(u64::from) else {
        fail(b"no receive capability")
    };
    let manager = block
        .find(|cap| matches!(cap, Cap::Registry(..)))
        .and_then(|grant| grant.handle)
        .map(u64::from);
    let Some(manager) = manager else {
        fail(b"no registry capability")
    };
    let restarted = StartWord::decode(word).restarts != 0;
    let mut driver = start(&mut buffer, manager, restarted);
    let mode = driver
        .as_ref()
        .map(|driver| (driver.firmware.width, driver.firmware.height));
    // Une génération tirée de l'horloge : le compositeur voit un pilote
    // relancé.
    let mut server = Server::new(mode, CAP_SCANOUT).starting_at(now().max(1));
    loop {
        // Aucune poignée n'est attendue d'un appelant.
        buffer.accept(0);
        let Ok(message) = receive(endpoint, u64::MAX) else {
            fail(b"receive")
        };
        let call = Call::from_info(message.label, message.info, message.words);
        let words = match (server.decide(&call), driver.as_mut()) {
            (Action::Reply(words), _) => Some(words),
            (Action::GrantScanout(words), Some(driver)) => {
                driver.pair.add_all();
                grant(&mut buffer, driver.client.0, words)
            }
            (Action::Damage(rects), Some(driver)) => {
                rects.iter().flatten().for_each(|r| driver.pair.add(*r));
                Some(Server::ok())
            }
            (Action::Present(rects), Some(running)) => {
                rects.iter().flatten().for_each(|r| running.pair.add(*r));
                Some(match running.present() {
                    Some((count, pixels)) => Server::presented(count, pixels),
                    None => {
                        // Plus d'écran à offrir, jusqu'à la fin.
                        driver = None;
                        server.set_mode(None);
                        gpu::status(gpu::STATUS_DEVICE)
                    }
                })
            }
            // Ni curseur matériel ni image d'un moteur de rendu.
            _ => Some(gpu::status(gpu::STATUS_DEVICE)),
        };
        if let Some(words) = words {
            // Un appelant mort entre-temps n'attend plus de réponse.
            let _ = reply(message_info(0, 0, gpu::LABEL, false), words);
        }
    }
}
