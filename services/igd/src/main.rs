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
//! une mort, il défait ce que le précédent a laissé et s'abstient. S'il n'y
//! arrive pas, il recommence dix fois, le dit et sort, pour qu'`init` le
//! relance.
//!
//! Il ne tient ni la racine des périphériques, ni part DMA, ni
//! interruption : le gestionnaire lui confie les registres, la table
//! d'adresses et la mémoire volée, sans rien écrire dans la carte
//! (`quartz_pci::adopt`). De ses registres il n'en écrit qu'un, l'adresse de
//! l'image. L'enchaînement entier est dans `quartz_igd`, où il s'essaie ; ce
//! service n'y met que les appels au noyau.
#![no_std]
#![no_main]

use basalte_manifest::{Cap, StartWord};
use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, Rights, clock_now, handle_close, handle_duplicate, memory_create,
    message_info, process_exit, receive, reply,
};
use quartz_igd::{
    Abstain, Canvas, Clock, Entries, Judged, Memory, Next, RETRY_NS, Registers, Retired, Screen,
    Stolen, Surface, after_failure, judge, recover, stolen,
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
/// Ce qui est projeté des registres : tous ceux de `quartz_igd::regs`. Le
/// gestionnaire ne prête pas plus d'une carte allumée.
const REGISTERS_BYTES: u64 = 2 << 20;

/// Codes de sortie, comme les autres pilotes.
const EXIT_KERNEL: u64 = 4;
/// L'écran d'un pilote mort n'a pas pu être rendu : `init` relance.
const EXIT_SCREEN: u64 = 5;

fn fail(why: &'static [u8]) -> ! {
    say(b"igd: FAILED ");
    say(why);
    say(b"\n");
    process_exit(EXIT_KERNEL)
}

/// Une mémoire tenue, et sa projection.
struct Held {
    handle: u64,
    region: Region,
}

impl Held {
    /// Projette `bytes` octets de `handle` ; la poignée est rendue si le
    /// noyau refuse.
    fn map(handle: u64, va: u64, bytes: u64, access: u64) -> Option<Self> {
        match Region::map(handle, va, bytes / PAGE, access) {
            Ok(region) => Some(Self { handle, region }),
            Err(_) => {
                let _ = handle_close(handle);
                None
            }
        }
    }

    /// Rend la projection puis la poignée.
    fn close(self) {
        self.region.unmap();
        let _ = handle_close(self.handle);
    }
}

/// Tout ce que `quartz_igd` demande : les registres, la table d'adresses,
/// la mémoire volée, celle du compositeur et l'horloge.
struct Board {
    card: Held,
    table: Held,
    data: Held,
    place: Stolen,
    client: Option<Held>,
}

impl Registers for Held {
    fn read(&mut self, offset: u32) -> u32 {
        self.region.read32(u64::from(offset))
    }
}

impl Registers for Board {
    fn read(&mut self, offset: u32) -> u32 {
        self.card.read(offset)
    }
}

impl Surface for Board {
    fn show(&mut self, offset: u32, address: u32) {
        // Les pixels et la table d'abord : l'écriture combinée est vidée
        // avant que la carte n'apprenne la nouvelle adresse.
        self.settle();
        self.card.region.write32(u64::from(offset), address);
        // Relue : l'écriture est arrivée.
        let _ = self.card.region.read32(u64::from(offset));
    }
}

impl Entries for Board {
    fn entry(&mut self, index: u32) -> u64 {
        self.table.region.read64(u64::from(index).saturating_mul(8))
    }
}

impl Memory for Board {
    fn set_entry(&mut self, index: u32, value: u64) {
        self.table
            .region
            .write64(u64::from(index).saturating_mul(8), value);
    }

    fn load(&mut self, offset: u64) -> u64 {
        self.data.region.read64(offset)
    }

    fn store(&mut self, offset: u64, value: u64) {
        self.data.region.write64(offset, value);
    }

    fn settle(&mut self) {
        quartz_rt::device::drain();
    }
}

impl Canvas for Board {
    fn copy(&mut self, to: u64, from: u64, bytes: usize) -> bool {
        self.client
            .as_ref()
            .is_some_and(|client| self.data.region.copy(to, &client.region, from, bytes))
    }
}

impl Clock for Board {
    fn now(&mut self) -> Option<u64> {
        clock_now(0).ok()
    }

    fn pause(&mut self, ns: u64) {
        // Une attente refusée ne fige rien : `quartz_igd` compte ses
        // regards.
        let _ = pause(ns);
    }
}

impl Board {
    fn close(self) {
        for held in [
            Some(self.card),
            Some(self.table),
            Some(self.data),
            self.client,
        ] {
            held.into_iter().for_each(Held::close);
        }
    }
}

/// L'écran repris, et de quoi le tenir.
struct Driver {
    board: Board,
    screen: Screen,
    /// La mémoire où le compositeur compose.
    client: u64,
}

/// Pourquoi il n'y a pas d'écran à offrir.
enum Reason {
    /// Aucune carte pour ce pilote : rien à reprendre, rien à défaire.
    NoCard,
    /// La carte n'est pas prise en main ; rien n'a été écrit.
    Unheld(&'static [u8]),
    /// La carte est laissée au micrologiciel : rien n'a été écrit, ou tout
    /// a été défait.
    Left(&'static [u8]),
    /// Ce qu'un pilote mort a laissé n'est pas défait.
    Stuck(&'static [u8]),
}

/// Réclame la carte. L'adresse de la carte est rendue pour le journal.
fn claim(link: &mut ScreenLink<'_>) -> Result<(Claim, Held), Reason> {
    let claim = match registry::claim(link, CLASS_VGA, 0, 0) {
        Ok(Some(claim)) => claim,
        Ok(None) => return Err(Reason::NoCard),
        Err(registry::Error::Link(error)) => {
            Line::new()
                .text(b"igd: device manager does not answer (")
                .text(kernel_why(error))
                .text(b")")
                .say();
            return Err(Reason::Unheld(b"device manager does not answer"));
        }
        Err(_) => return Err(Reason::Unheld(b"refused by the device manager")),
    };
    if claim.registers < REGISTERS_BYTES {
        return Err(Reason::Unheld(b"registers too short"));
    }
    let Ok(handle) = registry::take(link, &claim, What::Registers) else {
        return Err(Reason::Unheld(b"registers refused by the device manager"));
    };
    let access = ACCESS_READ | ACCESS_WRITE;
    Held::map(handle, REGISTERS_VA, REGISTERS_BYTES, access)
        .map(|card| (claim, card))
        .ok_or(Reason::Unheld(b"registers not mapped"))
}

/// Prend la table d'adresses et la mémoire volée ; `card` est rendue en cas
/// de refus.
fn memory(link: &mut ScreenLink<'_>, claim: &Claim, mut card: Held) -> Result<Board, Reason> {
    let held = lent(link, claim, &mut card);
    match held {
        Ok((place, table, data)) => Ok(Board {
            card,
            table,
            data,
            place,
            client: None,
        }),
        Err(why) => {
            card.close();
            Err(Reason::Unheld(why))
        }
    }
}

fn lent(
    link: &mut ScreenLink<'_>,
    claim: &Claim,
    card: &mut Held,
) -> Result<(Stolen, Held, Held), &'static [u8]> {
    let place = stolen(card).map_err(Abstain::why)?;
    let access = ACCESS_READ | ACCESS_WRITE;
    let refused: &[u8] = b"stolen memory not lent";
    let unmapped: &[u8] = b"stolen memory not mapped (quota?)";
    let table = registry::take(link, claim, What::StolenTable).map_err(|_| refused)?;
    let table = Held::map(table, TABLE_VA, STOLEN_TABLE_BYTES, access).ok_or(unmapped)?;
    let data = match registry::take_stolen(link, claim) {
        Ok(data) if data.bytes == place.bytes => {
            Held::map(data.handle, STOLEN_VA, data.bytes, access).ok_or(unmapped)
        }
        Ok(data) => {
            let _ = handle_close(data.handle);
            Err(Abstain::StolenUnknown.why())
        }
        Err(_) => Err(refused),
    };
    match data {
        Ok(data) => Ok((place, table, data)),
        Err(why) => {
            table.close();
            Err(why)
        }
    }
}

/// Défait ce qu'un pilote mort a laissé, puis reprend l'écran si ce pilote
/// n'est pas lui-même relancé.
fn take_over(mut board: Board, restarted: bool) -> Result<Driver, Reason> {
    match screen(&mut board, restarted) {
        Ok((screen, client)) => Ok(Driver {
            board,
            screen,
            client,
        }),
        Err(why) => {
            board.close();
            Err(why)
        }
    }
}

fn screen(board: &mut Board, restarted: bool) -> Result<(Screen, u64), Reason> {
    let place = board.place;
    if recover(board, &place).map_err(|stuck| Reason::Stuck(stuck.why()))? {
        say(b"igd: screen and address table given back after a restart\n");
    }
    if restarted {
        return Err(Reason::Left(b"started again after a death"));
    }
    let judged = judge(board, &place).map_err(|why| Reason::Left(why.why()))?;
    let client = composing(&judged).ok_or(Reason::Left(b"no memory for the image (quota?)"))?;
    let handle = client.handle;
    board.client = Some(client);
    // Les premières écritures.
    match judged.take(board) {
        Ok(screen) => Ok((screen, handle)),
        Err(unposed) if unposed.restored => Err(Reason::Left(
            b"address table does not hold what is written, restored",
        )),
        Err(_) => Err(Reason::Left(
            b"address table does not hold what is written, NOT restored",
        )),
    }
}

/// La mémoire où le compositeur compose, à lignes serrées ; le pilote ne la
/// projette qu'en lecture.
fn composing(judged: &Judged) -> Option<Held> {
    let handle = memory_create(judged.bytes() / PAGE).ok()?;
    Held::map(handle, CLIENT_VA, judged.bytes(), ACCESS_READ)
}

/// L'écran est quitté pour de bon : le dire. Tout est rendu au noyau.
fn retire(driver: Driver, how: Retired) {
    driver.board.close();
    say(match how {
        Retired::Restored => b"igd: flip not confirmed, back to the firmware image\n" as &[u8],
        Retired::TableKept => {
            b"igd: flip not confirmed, back to the firmware image, address table NOT restored\n"
        }
        Retired::Lost => b"igd: card does not answer, firmware image asked for but NOT confirmed\n",
    });
}

/// Réclame la carte et reprend son écran ; `None`, la raison au journal :
/// l'écran reste au tampon du micrologiciel. Un pilote relancé qui
/// n'atteint pas la carte recommence, puis sort en le disant : l'image de
/// son prédécesseur est peut-être encore à l'écran.
fn start(buffer: &mut Buffer, manager: u64, restarted: bool) -> Option<Driver> {
    let mut tries: u32 = 1;
    loop {
        let link = &mut ScreenLink {
            endpoint: manager,
            buffer: &mut *buffer,
            timeout: Some(REGISTRY_TIMEOUT_NS),
        };
        let mut address = None;
        let taken = claim(link)
            .and_then(|(claim, card)| {
                address = Some(claim.address);
                memory(link, &claim, card)
            })
            .and_then(|board| take_over(board, restarted));
        let line = || match address {
            Some(address) => place(Line::new().text(b"igd: card at "), address),
            None => Line::new().text(b"igd: card"),
        };
        let (Reason::Unheld(why) | Reason::Stuck(why)) = (match taken {
            Ok(driver) => {
                let firmware = driver.screen.firmware();
                line()
                    .text(b", display 14.00 step ")
                    .decimal(u64::from(firmware.step))
                    .text(b", ")
                    .decimal(u64::from(firmware.width))
                    .text(b"x")
                    .decimal(u64::from(firmware.height))
                    .text(b", firmware screen taken over, two images")
                    .say();
                return Some(driver);
            }
            Err(Reason::NoCard) => {
                say(b"igd: no supported card\n");
                return None;
            }
            Err(Reason::Left(why)) => {
                line()
                    .text(b" left to the firmware image (")
                    .text(why)
                    .text(b")")
                    .say();
                return None;
            }
            Err(why) => why,
        }) else {
            return None;
        };
        match after_failure(restarted, tries) {
            Next::Abstain => {
                line()
                    .text(b" left to the firmware image (")
                    .text(why)
                    .text(b")")
                    .say();
                return None;
            }
            Next::Retry => {
                let _ = pause(RETRY_NS);
                tries = tries.saturating_add(1);
            }
            Next::Exit => {
                line()
                    .text(b": FAILED, screen of a dead driver maybe NOT given back (")
                    .text(why)
                    .text(b")")
                    .say();
                process_exit(EXIT_SCREEN)
            }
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
        .map(|driver| driver.screen.firmware())
        .map(|firmware| (firmware.width, firmware.height));
    // Une génération tirée de l'horloge : le compositeur voit un pilote
    // relancé.
    let mut server = Server::new(mode, CAP_SCANOUT).starting_at(clock_now(0).unwrap_or(1).max(1));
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
                driver.screen.add_all();
                grant(&mut buffer, driver.client, words)
            }
            (Action::Damage(rects), Some(driver)) => {
                rects.iter().flatten().for_each(|r| driver.screen.add(*r));
                Some(Server::ok())
            }
            (Action::Present(rects), Some(Driver { board, screen, .. })) => {
                rects.iter().flatten().for_each(|r| screen.add(*r));
                Some(match screen.present(board) {
                    Ok((count, pixels)) => Server::presented(count, pixels),
                    Err(how) => {
                        // Plus d'écran à offrir, jusqu'à la fin.
                        driver.take().into_iter().for_each(|d| retire(d, how));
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
