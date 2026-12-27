//! Ouvrir en écriture une carte Intel intégrée allumée, pour l'essai de
//! reprise de l'écran seulement : une construction livrée n'a pas ce module.
//!
//! Le gestionnaire ne fait que lire la carte. La table d'adresses confiée
//! peut viser toute la mémoire physique : la seule barrière est alors
//! l'IOMMU. Sans unité qui couvre cette carte dans la DMAR, rien n'est
//! ouvert. **Ce n'est pas la preuve que le noyau l'a mise en marche** : il ne
//! le dit à aucun service (demande à Basalte) ; son journal, si.

use basalte_acpi::dmar;
use basalte_sys::{
    ACCESS_READ, CACHE_UNCACHED, CACHE_WRITE_COMBINING, Rights, handle_close, memory_derive,
};
use quartz_igd::{Registers, Stolen, stolen};
use quartz_rt::device::{PAGE, Region, Tables};
use quartz_rt::{Line, Say, place, rights, say};
use quartz_wire::registry::{DISPLAY_PLANE, STOLEN_TABLE_BYTES, What};

use crate::Device;

/// Marque lue dans l'image de démarrage : cette construction n'est pas
/// livrable.
#[used]
static TEST_BUILD: [u8; 40] = *b"QUARTZ-TEST-BUILD: devmgr essai-reprise\n";

/// La page de registres lue, le temps d'une lecture.
const DISPLAY_VA: u64 = 348 << 30;

/// Les registres de la carte dont le BAR 0 commence à la page `first`, lus
/// par une page projetée sans droit d'écriture.
struct Card {
    root: u64,
    first: u64,
}

impl Registers for Card {
    fn read(&mut self, offset: u32) -> u32 {
        let wanted = rights(Rights::READ.union(Rights::MAP));
        let page = self.first.saturating_add(u64::from(offset >> 12));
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

/// Une unité de l'IOMMU couvre-t-elle la fonction à `address` ?
fn confined(tables: Option<&Tables>, address: u16) -> bool {
    let covered = || {
        let mut view = tables?.view()?;
        let table = view.find(b"DMAR")?;
        dmar::read(&mut view, table.addr, table.len)
            .ok()?
            .unit_for(0, address)
    };
    covered().is_some()
}

/// Où est la mémoire volée de `device`, si la carte peut être ouverte ;
/// sinon la raison au journal.
pub fn find(root: u64, device: &Device, tables: Option<&Tables>) -> Option<Stolen> {
    let closed = |why| {
        place(Line::new().text(b"devmgr: "), device.address)
            .text(b" not opened for writing (")
            .text(why)
            .text(b")")
            .say();
        None
    };
    if !confined(tables, device.address) {
        return closed(b"no IOMMU covers it, its address table would reach all memory");
    }
    let mut card = Card {
        root,
        first: device.registers.0,
    };
    match stolen(&mut card) {
        Ok(stolen) => {
            place(Line::new().text(b"devmgr: "), device.address)
                .text(b" OPENED FOR WRITING, trial build: plane page, address table, stolen memory")
                .say();
            Some(stolen)
        }
        Err(why) => closed(why.why()),
    }
}

/// Dérive ce que `what` désigne d'une carte ouverte : la poignée, les droits
/// que le pilote en garde et la taille. Le noyau juge la plage de la mémoire
/// volée ; il refuse tout ce qu'il n'a pas lui-même reconnu comme tel.
pub fn lend(root: u64, device: &Device, what: What, rank: u8) -> Option<(u64, Rights, u64)> {
    let stolen = device.stolen?;
    let (first, bytes, cache) = match what {
        What::DisplayPlane => {
            let page = u64::from(DISPLAY_PLANE).checked_add(u64::from(rank))?;
            let first = device.registers.0.checked_add(page)?;
            (first, PAGE, CACHE_UNCACHED)
        }
        What::StolenTable => (stolen.table / PAGE, STOLEN_TABLE_BYTES, CACHE_UNCACHED),
        What::StolenMemory => (stolen.data / PAGE, stolen.bytes, CACHE_WRITE_COMBINING),
        _ => return None,
    };
    let kept = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    let wanted = rights(kept.union(Rights::TRANSFER));
    let derived = memory_derive(root, first, bytes / PAGE, wanted, cache);
    if derived.is_err() {
        say(b"devmgr: display memory refused by the kernel\n");
    }
    derived.ok().map(|handle| (handle, kept, bytes))
}
