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
//! table, sans lui ([`wake`]). Il ne regarde l'heure qu'entre deux demandes de ce
//! pilote.
//!
//! À la fin du prêt, les deux images sont reprises au pilote par le noyau, puis
//! effacées ici, avant que la table ne soit rendue.
//!
//! Tout ce qu'il faut pour rendre reste projeté tant que l'écran est pris : le
//! noyau ne peut plus le refuser au moment de s'en servir.
//!
//! Tant que `quartz_igd::PAGES_PROVEN_FREE` est faux, seule la table
//! d'adresses est lue, par ce gestionnaire, et rien n'est écrit ni prêté d'une
//! carte Intel. La construction `essai-revocation` prête et écrit, mais seulement
//! la mémoire de la carte VGA de QEMU ([`revocation`]).
//!
//! Tout cela fait attendre : 500 ms pour compter les rafraîchissements, puis
//! l'effacement et la pose ; un rafraîchissement par image montrée, un budget de
//! 250 ms sinon, et autant par essai de rendre ; puis la reprise des images, dont le
//! pilote choisit la durée dans son quota, attendue deux secondes au plus par essai
//! ([`recall`]). Un fil à part s'en charge ([`desk`]) : les
//! autres clients du gestionnaire sont servis pendant ce temps.
#![cfg_attr(feature = "essai-revocation", allow(dead_code))] // l'écran y est feint

// L'entrée du fil et sa page de messages.
#[allow(unsafe_code)]
mod desk;
// L'entrée du fil.
#[allow(unsafe_code)]
mod recall;
#[cfg(feature = "essai-revocation")]
mod revocation;

pub use desk::Desk;

use core::sync::atomic::AtomicU64;

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CACHE_UNCACHED, CACHE_WRITE_COMBINING, Rights, clock_now,
    handle_close, handle_duplicate, memory_derive, thread_yield,
};
use quartz_igd::takeover::{Entries, First, Journal, Kept, Memory, Report, State, Surface, Tenure};
use quartz_igd::{
    Abstain, Clock, Gate, Lent, Pipe, Registers, Stolen, TABLE_BYTES, register_page, regs, stolen,
};
use quartz_pci::Address;
use quartz_rt::device::{Functions, PAGE, Region, drain};
use quartz_rt::{Line, Say, pause, place, rights};
use quartz_wire::delay::REST_YIELDS;
use quartz_wire::registry::{DISPLAY_PLANE, DISPLAY_RUNS, STATUS_DEVICE, STATUS_OWED, Want};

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

/// La carte dont l'écran se prête.
#[derive(Debug, Clone, Copy)]
pub struct Card {
    /// Sa place sur le bus : bus, puis périphérique et fonction.
    pub address: u16,
    /// Première page et pages de la mémoire de ses registres.
    pub registers: (u64, u64),
}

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
    address: u16,
    runs: [Option<Held>; DISPLAY_RUNS.len()],
    table: Option<Held>,
    /// La page qui porte l'adresse de l'image, et son tuyau.
    plane: Option<(Held, Pipe)>,
    /// Les deux images, pour les effacer, et leur décalage dans la mémoire
    /// volée.
    images: Option<(Held, u64)>,
    /// Les mêmes pages, dérivées à part pour le pilote : la poignée de l'auteur,
    /// seule à pouvoir les reprendre. `None` : rien de prêté.
    lent: Option<u64>,
}

impl Board {
    fn new(root: u64, card: &Card) -> Self {
        let (first, pages) = card.registers;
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
            address: card.address,
            runs,
            table: None,
            plane: None,
            images: None,
            lent: None,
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
    fn map_writing(&mut self, card: &Card, gate: &Gate) -> bool {
        let access = ACCESS_READ | ACCESS_WRITE;
        let (place, images, pipe) = (gate.stolen(), gate.images(), gate.pipe());
        let (first, pages) = card.registers;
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

    /// La mémoire des deux images pour le pilote : une dérivée que ce
    /// gestionnaire peut reprendre, et dont il garde la poignée ; le pilote en
    /// reçoit un double, à `kept` seulement. `None` : le noyau refuse, et ce qui
    /// a été dérivé, que personne d'autre n'a reçu, est rendu.
    fn share(&mut self, images: Lent, kept: Rights) -> Option<u64> {
        let given = rights(kept.union(Rights::TRANSFER));
        let own = rights(Rights::DUPLICATE.union(Rights::REVOKE)) | given;
        let (at, pages) = (images.base / PAGE, images.bytes / PAGE);
        let lent = memory_derive(self.root, at, pages, own, CACHE_WRITE_COMBINING).ok()?;
        self.lent = Some(lent);
        #[cfg(feature = "essai-refus")]
        let given = given | revocation::too_much();
        match handle_duplicate(lent, given, 0, 0) {
            Ok(handle) => Some(handle),
            Err(error) => {
                self.lent = None;
                let closed = handle_close(lent);
                #[cfg(feature = "essai-refus")]
                revocation::given_back(error, closed);
                #[cfg(not(feature = "essai-refus"))]
                let _ = (error, closed);
                None
            }
        }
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

    fn pause(&mut self, ns: u64) -> bool {
        // Sans horloge, rien ne se mesure : au moins, les autres passent.
        let done = pause(ns).is_ok();
        if !done {
            for _ in 0..REST_YIELDS {
                thread_yield();
            }
        }
        done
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
            // Un mot qui ne garde pas le zéro, au milieu : il reçoit autre chose.
            #[cfg(feature = "essai-tache")]
            let value = if at == images.region.bytes() / 2 {
                1
            } else {
                value
            };
            images.region.write64(at, value);
        }
    }

    fn settle(&mut self) {
        drain();
    }

    /// La reprise dure ce que durent les projections du pilote, bornées par son
    /// quota seulement : faux si elle n'a pas fini à temps ([`recall`]).
    fn revoke(&mut self, linger: bool) -> bool {
        let done = self.lent.is_none_or(|lent| recall::recall(lent, linger));
        if done {
            self.lent = None;
        }
        done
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

/// Ce que [`find`] rend.
type Found = Opened;

/// Ce qu'une carte adoptée laisse demander.
#[derive(Debug, Clone, Copy)]
pub struct Opened {
    gate: Gate,
}

/// Un écran pris, et de quoi le rendre sans le pilote.
pub struct Screen {
    board: Board,
    tenure: Tenure<'static>,
}

/// Le noyau dit-il, à cet instant, que toutes les requêtes DMA de la carte à
/// `address` sont traduites ?
fn confined(address: u16, functions: &Functions) -> bool {
    let [bus, low] = address.to_be_bytes();
    Address::new(bus, low >> 3, low & 7).is_some_and(|at| functions.confined(at))
}

/// La porte de `device`, si la carte peut être ouverte ; sinon la raison au
/// journal. Rien n'est écrit.
pub fn find(root: u64, card: &Card, functions: &mut Functions, restarts: u64) -> Option<Opened> {
    let line = || place(Line::new().text(b"devmgr: "), card.address);
    let judged = if confined(card.address, functions) {
        let mut board = Board::new(root, card);
        let judged = stolen(&mut board).map_err(Abstain::why).and_then(|place| {
            if !board.map_table(&place, ACCESS_READ) {
                return Err(b"address table refused by the kernel" as &[u8]);
            }
            Gate::find(&mut board, &place, First::new(restarts))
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
                .alone();
            Some(opened)
        }
        Err(why) => {
            line()
                .text(b" not opened for writing (")
                .text(why)
                .text(b")")
                .alone();
            None
        }
    }
}

impl Journal for Board {
    fn note(&mut self, report: Report) {
        let (what, why) = report.words();
        let line = place(Line::new().text(b"devmgr: "), self.address)
            .text(b" ")
            .text(what);
        match why {
            Some(why) => line.text(b" (").text(why).text(b")").alone(),
            None => line.alone(),
        }
    }
}

/// Efface les deux images, pose leurs entrées de table et les prête : la
/// poignée, les droits que le pilote en garde et la taille. Une seule fois.
pub fn lend(
    root: u64,
    card: &Card,
    opened: Opened,
    decision: u64,
    functions: &Functions,
    screen: &mut Option<Screen>,
) -> Result<(u64, Rights, u64), u64> {
    let refused = |why: &'static [u8]| {
        place(Line::new().text(b"devmgr: "), card.address)
            .text(b" images not lent (")
            .text(why)
            .text(b")")
            .alone();
        Err(STATUS_DEVICE)
    };
    let allowed = || confined(card.address, functions);
    if screen.is_some() {
        return refused(b"lent before");
    }
    if !opened.gate.writes() {
        return refused(b"stolen memory pages not proven free");
    }
    if !allowed() {
        return refused(b"its DMA is not confined");
    }
    if decision != opened.gate.decision() {
        return refused(b"the driver did not understand the same screen or memory");
    }
    let mut board = Board::new(root, card);
    if !board.map_writing(card, &opened.gate) {
        board.release();
        return refused(b"display memory refused by the kernel");
    }
    let Some((tenure, ready)) = opened.gate.open(&mut board, decision, allowed, &KEPT) else {
        board.release();
        return refused(b"closed");
    };
    let images = opened.gate.images();
    let taken = screen.insert(Screen { board, tenure });
    if let Err(doubt) = ready {
        taken.settled();
        return refused(doubt.why()).or(Err(taken.refusal()));
    }
    let kept = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    let Some(handle) = taken.board.share(images, kept) else {
        taken.gone();
        return refused(b"refused by the kernel").or(Err(taken.refusal()));
    };
    Line::new().text(b"devmgr: two images lent, erased").alone();
    Ok((handle, kept, images.bytes))
}

impl Screen {
    /// Le pilote demande `want` au titre de `decision`.
    pub fn ask(&mut self, functions: &Functions, decision: u64, want: Want) -> bool {
        let address = self.board.address;
        let allowed = || confined(address, functions);
        let granted = self.tenure.ask(&mut self.board, decision, want, allowed);
        self.settled();
        granted
    }

    /// Le pilote n'est plus là : la carte est réclamée de nouveau, ou les images
    /// n'ont pas pu lui être remises.
    pub fn gone(&mut self) {
        self.tenure.gone(&mut self.board);
        self.settled();
    }

    /// Ce que dit un emprunt refusé alors que ce prêt existe.
    const fn refusal(&self) -> u64 {
        match self.tenure.state() {
            State::Free => STATUS_DEVICE,
            _ => STATUS_OWED,
        }
    }

    /// Tout est rendu, ou abandonné : plus rien ne sera lu ni écrit.
    fn settled(&mut self) {
        if self.tenure.deadline().is_none() {
            self.board.release();
        }
    }
}

/// Reprend l'écran d'un pilote qui se tait, ou réessaie de le rendre. Rend
/// l'heure où revenir au plus tard.
pub fn wake(screen: &mut Option<Screen>) -> Option<u64> {
    let screen = screen.as_mut()?;
    screen.tenure.tick(&mut screen.board);
    screen.settled();
    screen.tenure.deadline()
}
