//! Ouvrir une carte Intel intégrée allumée, pour l'essai de reprise de
//! l'écran seulement : une construction livrée n'a pas ce module.
//!
//! **Tout ce qui décide de ce que l'écran lit reste ici** : la table
//! d'adresses et le registre de l'image. Le pilote ne reçoit que les pixels de
//! deux images, effacés, et demande laquelle montrer. Ce qui est permis et
//! l'ordre des écritures sont dans `quartz_igd` ([`Gate`], [`Tenure`]),
//! essayés sur l'hôte ; ce module n'y met que les appels au noyau.
//!
//! Le pilote réclame de nouveau, ou deux secondes passent sans nouvelle de lui :
//! ce gestionnaire commence à remontrer l'image du micrologiciel et à rendre la
//! table, sans lui ([`wake`]). Il ne regarde l'heure qu'entre deux demandes.
//!
//! Tout ce qu'il faut pour rendre reste projeté tant que l'écran est pris : le
//! noyau ne peut plus le refuser au moment de s'en servir.
//!
//! Tant que `quartz_igd::PAGES_PROVEN_FREE` est faux, seule la table
//! d'adresses est lue, par ce gestionnaire, et rien n'est écrit ni prêté.
//!
//! Pendant qu'il efface, pose ou rend, le gestionnaire ne répond à personne
//! d'autre : une fraction de seconde, bornée par `quartz_igd`.

use core::sync::atomic::AtomicU64;

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CACHE_UNCACHED, CACHE_WRITE_COMBINING, Rights, clock_now,
    handle_close, memory_derive,
};
use quartz_igd::takeover::{Entries, First, Kept, Memory, Stuck, Surface, Tenure, Undone};
use quartz_igd::{
    Abstain, Clock, Gate, Lent, Pipe, Registers, Stolen, TABLE_BYTES, register_page, regs, stolen,
};
use quartz_pci::Address;
use quartz_rt::device::{Functions, PAGE, Region, drain};
use quartz_rt::{Line, Say, pause, place, rights, say};
use quartz_wire::registry::{DISPLAY_PLANE, DISPLAY_RUNS};

use crate::Device;

/// Marque lue dans l'image de démarrage : cette construction n'est pas
/// livrable.
#[used]
static TEST_BUILD: [u8; 40] = *b"QUARTZ-TEST-BUILD: devmgr essai-reprise\n";

/// La page du plan, en écriture.
const PLANE_VA: u64 = 348 << 30;
/// Les registres lus, chaque suite à son décalage.
const REGISTERS_VA: u64 = 349 << 30;
const TABLE_VA: u64 = 350 << 30;
const IMAGES_VA: u64 = 351 << 30;

/// La table d'adresses d'avant.
static KEPT: Kept = [const { AtomicU64::new(0) }; size_of::<Kept>() / 8];

/// Une mémoire de la carte, dérivée et projetée ici.
struct Held {
    region: Region,
    handle: u64,
}

impl Held {
    fn map(root: u64, lent: Lent, va: u64, access: u64, cache: u64) -> Option<Self> {
        let read = Rights::READ.union(Rights::MAP);
        let wanted = rights(if access & ACCESS_WRITE != 0 {
            read.union(Rights::WRITE)
        } else {
            read
        });
        let pages = lent.bytes / PAGE;
        let handle = memory_derive(root, lent.base / PAGE, pages, wanted, cache).ok()?;
        match Region::map(handle, va, pages, access) {
            Ok(region) => Some(Self { region, handle }),
            Err(_) => {
                let _ = handle_close(handle);
                None
            }
        }
    }

    fn release(self) {
        self.region.release(self.handle);
    }
}

/// La carte vue du gestionnaire. Une mémoire qui n'est pas projetée se lit
/// tout à un, et rien ne s'y écrit.
struct Board {
    root: u64,
    runs: [Option<Held>; DISPLAY_RUNS.len()],
    table: Option<Held>,
    /// La page qui porte l'adresse de l'image, et son tuyau.
    plane: Option<(Held, Pipe)>,
    /// Les deux images, pour les effacer, et leur décalage dans la mémoire
    /// volée.
    images: Option<(Held, u64)>,
}

impl Board {
    fn new(root: u64, device: &Device) -> Self {
        let (first, pages) = device.registers;
        let runs = DISPLAY_RUNS.map(|(run, count)| {
            let offset = u32::from(run) << 12;
            let lent = Lent {
                base: register_page(first, pages, offset)?.checked_mul(PAGE)?,
                bytes: u64::from(count).saturating_mul(PAGE),
            };
            let va = REGISTERS_VA.saturating_add(u64::from(offset));
            Held::map(root, lent, va, ACCESS_READ, CACHE_UNCACHED)
        });
        Self {
            root,
            runs,
            table: None,
            plane: None,
            images: None,
        }
    }

    /// Projette la table d'adresses ; faux si le noyau refuse.
    fn map_table(&mut self, place: &Stolen, access: u64) -> bool {
        let lent = Lent {
            base: place.table,
            bytes: TABLE_BYTES,
        };
        self.table = Held::map(self.root, lent, TABLE_VA, access, CACHE_UNCACHED);
        self.table.is_some()
    }

    /// Projette de quoi écrire : la page du plan, la table, les images. Faux
    /// si le noyau en refuse une.
    fn map_writing(&mut self, device: &Device, gate: &Gate) -> bool {
        let access = ACCESS_READ | ACCESS_WRITE;
        let (place, images, pipe) = (gate.stolen(), gate.images(), gate.pipe());
        let (first, pages) = device.registers;
        let offset = (u32::from(DISPLAY_PLANE) << 12).saturating_add((pipe as u32) << 12);
        let plane = register_page(first, pages, offset)
            .and_then(|page| page.checked_mul(PAGE))
            .map(|base| Lent { base, bytes: PAGE });
        self.plane = plane
            .and_then(|plane| Held::map(self.root, plane, PLANE_VA, access, CACHE_UNCACHED))
            .map(|held| (held, pipe));
        let held = Held::map(self.root, images, IMAGES_VA, access, CACHE_WRITE_COMBINING);
        self.images = held.zip(images.base.checked_sub(place.data));
        self.plane.is_some() && self.images.is_some() && self.map_table(&place, access)
    }

    /// Retire toutes les projections. Ensuite, tout se lit tout à un et rien
    /// ne s'écrit.
    fn release(&mut self) {
        let images = self.images.take().map(|(held, _)| held);
        let plane = self.plane.take().map(|(held, _)| held);
        self.runs
            .iter_mut()
            .map(Option::take)
            .chain([self.table.take(), images, plane])
            .flatten()
            .for_each(Held::release);
    }
}

impl Registers for Board {
    fn read(&mut self, offset: u32) -> u32 {
        self.runs
            .iter()
            .zip(DISPLAY_RUNS)
            .find_map(|(held, (first, _))| {
                let region = &held.as_ref()?.region;
                let within = u64::from(offset).checked_sub(u64::from(first) << 12)?;
                (within < region.bytes()).then(|| region.read32(within))
            })
            .unwrap_or(u32::MAX)
    }
}

impl Clock for Board {
    fn now(&mut self) -> Option<u64> {
        clock_now(0).ok()
    }

    fn pause(&mut self, ns: u64) {
        let _ = pause(ns);
    }
}

impl Entries for Board {
    fn entry(&mut self, index: u32) -> u64 {
        let at = u64::from(index).saturating_mul(8);
        self.table
            .as_ref()
            .map_or(u64::MAX, |table| table.region.read64(at))
    }
}

impl Memory for Board {
    fn set_entry(&mut self, index: u32, value: u64) {
        if let Some(table) = &self.table {
            let at = u64::from(index).saturating_mul(8);
            table.region.write64(at, value);
        }
    }

    fn load(&mut self, offset: u64) -> u64 {
        self.images
            .as_ref()
            .zip(offset.checked_sub(self.images.as_ref().map_or(0, |(_, start)| *start)))
            .map_or(u64::MAX, |((images, _), at)| images.region.read64(at))
    }

    fn store(&mut self, offset: u64, value: u64) {
        if let Some((images, start)) = &self.images
            && let Some(at) = offset.checked_sub(*start)
        {
            images.region.write64(at, value);
        }
    }

    fn settle(&mut self) {
        drain();
    }
}

impl Surface for Board {
    /// Écrit l'adresse de l'image dans le plan du tuyau jugé, et la relit.
    fn show(&mut self, pipe: Pipe, address: u32) -> bool {
        drain();
        let Some((plane, _)) = self.plane.as_ref().filter(|(_, of)| *of == pipe) else {
            return false;
        };
        let within = u64::from(regs::PLANE_SURF & 0xFFF);
        plane.region.write32(within, address);
        plane.region.read32(within) == address
    }
}

/// Ce qu'une carte adoptée laisse demander.
#[derive(Debug, Clone, Copy)]
pub struct Opened {
    gate: Gate,
}

impl Opened {
    /// Octets des deux images.
    pub const fn bytes(&self) -> u64 {
        self.gate.images().bytes
    }
}

/// Un écran pris, et de quoi le rendre sans le pilote.
pub struct Screen {
    slot: usize,
    address: u16,
    board: Board,
    tenure: Tenure<'static>,
}

/// Le noyau dit-il, à cet instant, que toutes les requêtes DMA de la carte à
/// `address` sont traduites ?
fn confined(address: u16, functions: Option<&Functions>) -> bool {
    let [bus, low] = address.to_be_bytes();
    functions
        .zip(Address::new(bus, low >> 3, low & 7))
        .is_some_and(|(functions, at)| functions.confined(at))
}

/// La porte de `device`, si la carte peut être ouverte ; sinon la raison au
/// journal. Rien n'est écrit.
pub fn find(
    root: u64,
    device: &Device,
    functions: Option<&Functions>,
    first: Option<First>,
) -> Option<Opened> {
    let line = || place(Line::new().text(b"devmgr: "), device.address);
    let judged = if confined(device.address, functions) {
        let mut board = Board::new(root, device);
        let judged = stolen(&mut board).map_err(Abstain::why).and_then(|place| {
            if !board.map_table(&place, ACCESS_READ) {
                return Err(b"address table refused by the kernel" as &[u8]);
            }
            Gate::find(&mut board, &place, first)
                .map(|gate| Opened { gate })
                .map_err(Abstain::why)
        });
        board.release();
        judged
    } else {
        Err(b"its DMA is not confined" as &[u8])
    };
    match judged {
        Ok(opened) => {
            line()
                .text(if opened.gate.writes() {
                    b" OPENED FOR WRITING, trial build: two images lent, address table kept here"
                        as &[u8]
                } else {
                    b" judged, trial build: every write refused (stolen memory pages not proven free)"
                })
                .say();
            Some(opened)
        }
        Err(why) => {
            line()
                .text(b" not opened for writing (")
                .text(why)
                .text(b")")
                .say();
            None
        }
    }
}

/// Dit ce qui est rendu, ou ne l'est pas.
fn told(address: u16, given: Result<Undone, Stuck>, end: bool) {
    let line = place(Line::new().text(b"devmgr: "), address);
    match (given, end) {
        (Ok(Undone::Everything), _) => line
            .text(b" screen and address table given back, images erased")
            .say(),
        (Ok(Undone::Nothing), _) => line
            .text(b" screen and address table never taken, nothing to give back")
            .say(),
        (Err(stuck), false) => line
            .text(b" screen not given back yet (")
            .text(stuck.why())
            .text(b")")
            .say(),
        (Err(stuck), true) => line
            .text(b" screen NOT given back, GIVING UP, power the machine off (")
            .text(stuck.why())
            .text(b")")
            .say(),
    }
}

/// Efface les deux images, pose leurs entrées de table et les prête : la
/// poignée, les droits que le pilote en garde et la taille. Une seule fois.
pub fn lend(
    root: u64,
    slot: usize,
    device: &Device,
    functions: Option<&Functions>,
    screen: &mut Option<Screen>,
) -> Option<(u64, Rights, u64)> {
    let refused = |why: &'static [u8]| {
        place(Line::new().text(b"devmgr: "), device.address)
            .text(b" images not lent (")
            .text(why)
            .text(b")")
            .say();
        None
    };
    let opened = device.opened?;
    let allowed = || confined(device.address, functions);
    if screen.is_some() {
        return refused(b"lent before");
    }
    if !opened.gate.writes() {
        return refused(b"stolen memory pages not proven free");
    }
    if !allowed() {
        return refused(b"its DMA is not confined");
    }
    let mut board = Board::new(root, device);
    if !board.map_writing(device, &opened.gate) {
        board.release();
        return refused(b"display memory refused by the kernel");
    }
    let Some((tenure, ready)) = opened.gate.open(&mut board, allowed, &KEPT) else {
        board.release();
        return refused(b"closed");
    };
    let images = opened.gate.images();
    let taken = screen.insert(Screen {
        slot,
        address: device.address,
        board,
        tenure,
    });
    if let Err(doubt) = ready {
        taken.leave();
        return refused(doubt.why());
    }
    let kept = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    let derived = memory_derive(
        root,
        images.base / PAGE,
        images.bytes / PAGE,
        rights(kept.union(Rights::TRANSFER)),
        CACHE_WRITE_COMBINING,
    );
    let Ok(handle) = derived else {
        taken.leave();
        return refused(b"refused by the kernel");
    };
    say(b"devmgr: two images lent, erased\n");
    Some((handle, kept, images.bytes))
}

impl Screen {
    /// Le pilote de la place `slot` demande l'image à `surface`.
    pub fn show(
        &mut self,
        slot: usize,
        functions: Option<&Functions>,
        pipe: u8,
        surface: u32,
    ) -> bool {
        let address = self.address;
        let before = self.tenure.given();
        let shown = slot == self.slot
            && self.tenure.show(&mut self.board, pipe, surface, || {
                confined(address, functions)
            });
        if let Some(given) = self.tenure.given().filter(|_| before.is_none()) {
            told(address, given, false);
            self.settled();
        }
        shown
    }

    /// Rend l'écran maintenant ; [`wake`] réessaie s'il le faut. Aussi quand
    /// les images n'ont pas pu être remises au pilote.
    pub fn leave(&mut self) {
        let given = self.tenure.leave(&mut self.board);
        told(self.address, given, false);
        self.settled();
    }

    /// Tout est rendu, ou abandonné : plus rien ne sera lu ni écrit.
    fn settled(&mut self) {
        if self.tenure.deadline().is_none() {
            self.board.release();
        }
    }

    /// La carte de la place `slot` est réclamée de nouveau : son pilote
    /// d'avant n'est plus là.
    pub fn claimed(&mut self, slot: usize) {
        if slot == self.slot && self.tenure.given().is_none() {
            self.leave();
        }
    }
}

/// Reprend l'écran d'un pilote qui se tait, ou réessaie de le rendre. Rend
/// l'heure où revenir au plus tard.
pub fn wake(screen: &mut Option<Screen>) -> u64 {
    let Some(screen) = screen else {
        return u64::MAX;
    };
    let before = screen.tenure.given();
    let ended = screen.tenure.tick(&mut screen.board);
    let given = screen.tenure.given();
    if before.is_none() && given.is_some() {
        say(b"devmgr: no sign from the display driver for 2 s, taking the screen back\n");
    }
    match (ended, given) {
        (Some(given), _) => told(screen.address, given, true),
        (None, Some(given)) if before.is_none() => told(screen.address, given, false),
        _ => {}
    }
    screen.settled();
    screen.tenure.deadline().unwrap_or(u64::MAX)
}
