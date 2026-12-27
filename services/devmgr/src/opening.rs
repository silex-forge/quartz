//! Ouvrir en écriture une carte Intel intégrée allumée, pour l'essai de
//! reprise de l'écran seulement : une construction livrée n'a pas ce module.
//!
//! Le gestionnaire lit la carte et n'y écrit, sur demande, que l'adresse de
//! l'image du tuyau allumé ([`show`]) : prêter la page donnerait aussi le
//! transcodeur et des moteurs qui écrivent d'autres registres. La table
//! d'adresses confiée peut viser toute la mémoire physique : la seule
//! barrière est alors l'IOMMU. Si le noyau ne dit pas, à cet instant, que toutes les requêtes de
//! la carte sont traduites, rien n'est ouvert.

use basalte_sys::{
    ACCESS_READ, ACCESS_WRITE, CACHE_UNCACHED, CACHE_WRITE_COMBINING, Rights, handle_close,
    memory_derive,
};
use quartz_igd::takeover::lit_pipe;
use quartz_igd::{Pipe, Registers, Stolen, regs, stolen};
use quartz_pci::Address;
use quartz_rt::device::{Functions, PAGE, Region};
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

/// Ce que le gestionnaire sait d'une carte ouverte en écriture.
#[derive(Clone, Copy)]
pub struct Opened {
    stolen: Stolen,
    /// Le tuyau allumé, seul dont l'image se demande.
    pipe: Pipe,
}

impl Opened {
    /// Octets de mémoire volée confiés.
    pub const fn bytes(&self) -> u64 {
        self.stolen.bytes
    }
}

/// Où est la mémoire volée de `device`, si la carte peut être ouverte ;
/// sinon la raison au journal.
pub fn find(root: u64, device: &Device, functions: Option<&Functions>) -> Option<Opened> {
    let closed = |why| {
        place(Line::new().text(b"devmgr: "), device.address)
            .text(b" not opened for writing (")
            .text(why)
            .text(b")")
            .say();
        None
    };
    // Sans IOMMU, la table d'adresses vise toute la mémoire physique.
    let [bus, low] = device.address.to_be_bytes();
    let at = Address::new(bus, low >> 3, low & 7);
    let confined = functions
        .zip(at)
        .is_some_and(|(functions, at)| functions.confined(at));
    if !confined {
        return closed(b"its DMA is not confined");
    }
    let mut card = Card {
        root,
        first: device.registers.0,
    };
    let opened = stolen(&mut card).and_then(|stolen| {
        let pipe = lit_pipe(&mut card)?;
        Ok(Opened { stolen, pipe })
    });
    match opened {
        Ok(opened) => {
            place(Line::new().text(b"devmgr: "), device.address)
                .text(b" OPENED FOR WRITING, trial build: address table, stolen memory, image address")
                .say();
            Some(opened)
        }
        Err(why) => closed(why.why()),
    }
}

/// Écrit l'adresse `surface` dans le plan principal du tuyau `pipe`, par une
/// page projetée le temps de cette écriture, et la relit. Faux, rien n'est
/// écrit : ce n'est pas le tuyau vu allumé, ou le noyau refuse la page.
pub fn show(root: u64, device: &Device, pipe: u8, surface: u32) -> bool {
    let write = || {
        let lit = device.opened?.pipe as u8;
        let page = u64::from(DISPLAY_PLANE).checked_add(u64::from(lit))?;
        let first = device.registers.0.checked_add(page)?;
        let kept = rights(Rights::READ.union(Rights::WRITE).union(Rights::MAP));
        if pipe != lit {
            return None;
        }
        let handle = memory_derive(root, first, 1, kept, CACHE_UNCACHED).ok()?;
        let Ok(region) = Region::map(handle, DISPLAY_VA, 1, ACCESS_READ | ACCESS_WRITE) else {
            let _ = handle_close(handle);
            return None;
        };
        let within = u64::from(regs::PLANE_SURF & 0xFFF);
        region.write32(within, surface);
        // Relue : l'écriture est arrivée.
        let armed = region.read32(within);
        region.release(handle);
        (armed == surface).then_some(())
    };
    write().is_some()
}

/// Dérive ce que `what` désigne d'une carte ouverte : la poignée, les droits
/// que le pilote en garde et la taille. Le noyau juge la plage de la mémoire
/// volée ; il refuse tout ce qu'il n'a pas lui-même reconnu comme tel.
pub fn lend(root: u64, device: &Device, what: What) -> Option<(u64, Rights, u64)> {
    let stolen = device.opened?.stolen;
    let (first, bytes, cache) = match what {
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
