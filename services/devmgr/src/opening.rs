//! Ouvrir une carte Intel intégrée allumée, pour l'essai de reprise de
//! l'écran seulement : une construction livrée n'a pas ce module.
//!
//! Ce que la carte laisse demander est décidé par [`Gate`], essayée sur
//! l'hôte ; ce module n'exécute que ce qu'elle rend. Tant que
//! `quartz_igd::PAGES_PROVEN_FREE` est faux, elle ne rend que la table
//! d'adresses en lecture.
//!
//! Aucune page de registres ne se prête en écriture : celle de l'adresse
//! d'une image porte aussi le transcodeur et des moteurs qui écrivent
//! d'autres registres. Le gestionnaire écrit donc cette adresse lui-même
//! ([`show`]). La table d'adresses peut viser toute la mémoire physique : la
//! seule barrière est alors l'IOMMU, dont l'état est relu avant chaque prêt
//! en écriture et avant chaque image nouvelle.

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CACHE_UNCACHED, CACHE_WRITE_COMBINING, Rights, handle_close,
    memory_derive,
};
use quartz_igd::takeover::First;
use quartz_igd::{Gate, Part, Registers, register_page, regs};
use quartz_pci::Address;
use quartz_rt::device::{Functions, PAGE, Region};
use quartz_rt::{Line, Say, place, rights, say};
use quartz_wire::registry::{DISPLAY_PLANE, What};

use crate::Device;

/// Marque lue dans l'image de démarrage : cette construction n'est pas
/// livrable.
#[used]
static TEST_BUILD: [u8; 40] = *b"QUARTZ-TEST-BUILD: devmgr essai-reprise\n";

/// La page de registres lue, le temps d'une lecture.
const DISPLAY_VA: u64 = 348 << 30;

/// Les registres de la carte, `pages` pages depuis `first`, lus par une page
/// projetée sans droit d'écriture ; hors de là, rien ne répond.
struct Card {
    root: u64,
    first: u64,
    pages: u64,
}

impl Card {
    const fn of(root: u64, device: &Device) -> Self {
        let (first, pages) = device.registers;
        Self { root, first, pages }
    }
}

impl Registers for Card {
    fn read(&mut self, offset: u32) -> u32 {
        let wanted = rights(Rights::READ.union(Rights::MAP));
        let Some(page) = register_page(self.first, self.pages, offset) else {
            return u32::MAX;
        };
        let Ok(handle) = memory_derive(self.root, page, 1, wanted, CACHE_UNCACHED) else {
            return u32::MAX;
        };
        let Ok(region) = Region::map(handle, DISPLAY_VA, 1, ACCESS_READ) else {
            let _ = handle_close(handle);
            return u32::MAX;
        };
        let value = region.read32(u64::from(offset & 0xFFF));
        region.release(handle);
        value
    }
}

/// Le noyau dit-il, à cet instant, que toutes les requêtes DMA de `device`
/// sont traduites ?
fn confined(device: &Device, functions: Option<&Functions>) -> bool {
    let [bus, low] = device.address.to_be_bytes();
    functions
        .zip(Address::new(bus, low >> 3, low & 7))
        .is_some_and(|(functions, at)| functions.confined(at))
}

/// La porte de `device`, si la carte peut être ouverte ; sinon la raison au
/// journal.
pub fn find(
    root: u64,
    device: &Device,
    functions: Option<&Functions>,
    first: Option<First>,
) -> Option<Gate> {
    let line = || place(Line::new().text(b"devmgr: "), device.address);
    let closed = |why| {
        line()
            .text(b" not opened for writing (")
            .text(why)
            .text(b")")
            .say();
        None
    };
    if !confined(device, functions) {
        return closed(b"its DMA is not confined");
    }
    match Gate::find(&mut Card::of(root, device), first) {
        Ok(gate) => {
            let how: &[u8] = if gate.writes() {
                b" OPENED FOR WRITING, trial build: address table, stolen memory, image address"
            } else {
                b" opened, trial build: address table to read, every write refused (stolen memory pages not proven free)"
            };
            line().text(how).say();
            Some(gate)
        }
        Err(why) => closed(why.why()),
    }
}

/// Écrit l'adresse `surface` dans le plan principal du tuyau `pipe`, si la
/// porte l'admet, par une page projetée le temps de cette écriture, et la
/// relit. Faux : refusé ou non confirmé. **Après une relecture différente,
/// l'adresse a pu être écrite.**
pub fn show(
    root: u64,
    device: &Device,
    functions: Option<&Functions>,
    pipe: u8,
    surface: u32,
) -> bool {
    let write = || {
        let gate = device.opened?;
        let mut card = Card::of(root, device);
        if !gate.shows(pipe, surface, &mut card, || confined(device, functions)) {
            return None;
        }
        let page = u64::from(DISPLAY_PLANE).checked_add(u64::from(pipe))?;
        let first = device.registers.0.checked_add(page)?;
        let kept = rights(Rights::READ.union(Rights::WRITE).union(Rights::MAP));
        let handle = memory_derive(root, first, 1, kept, CACHE_UNCACHED).ok()?;
        let Ok(region) = Region::map(handle, DISPLAY_VA, 1, ACCESS_READ | ACCESS_WRITE) else {
            let _ = handle_close(handle);
            return None;
        };
        let within = u64::from(regs::PLANE_SURF & 0xFFF);
        region.write32(within, surface);
        let armed = region.read32(within);
        region.release(handle);
        (armed == surface).then_some(())
    };
    write().is_some()
}

/// Dérive ce que `what`, au rang `rank`, désigne d'une carte ouverte, si la
/// porte l'admet : la poignée, les droits que le pilote en garde et la
/// taille. Le noyau juge encore la plage : il refuse tout ce qu'il n'a pas
/// lui-même reconnu.
pub fn lend(
    root: u64,
    device: &Device,
    functions: Option<&Functions>,
    what: What,
    rank: u8,
) -> Option<(u64, Rights, u64)> {
    let (part, cache) = match (what, rank) {
        (What::StolenTable, 0) => (Part::TableToRead, CACHE_UNCACHED),
        (What::StolenTable, 1) => (Part::Table, CACHE_UNCACHED),
        (What::StolenMemory, 0) => (Part::Memory, CACHE_WRITE_COMBINING),
        _ => return None,
    };
    let Some(lent) = device.opened?.lend(part, &mut Card::of(root, device), || {
        confined(device, functions)
    }) else {
        say(b"devmgr: display memory not lent\n");
        return None;
    };
    let read = Rights::READ.union(Rights::MAP);
    let kept = if lent.writable {
        read.union(Rights::WRITE)
    } else {
        read
    };
    let wanted = rights(kept.union(Rights::TRANSFER));
    let derived = memory_derive(root, lent.base / PAGE, lent.bytes / PAGE, wanted, cache);
    if derived.is_err() {
        say(b"devmgr: display memory refused by the kernel\n");
    }
    derived.ok().map(|handle| (handle, kept, lent.bytes))
}
