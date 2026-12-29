//! La répétition à blanc : ce qui la distingue de la reprise.
//!
//! La carte n'est projetée qu'en lecture, registres, table et mémoire volée. Les deux
//! images sont de la mémoire ordinaire de ce gestionnaire, prêtée au pilote à leur
//! place ; la table et l'adresse montrée, une copie ([`Rehearsal`]). [`Board`] n'a
//! ici ni `Memory` ni `Surface` : aucun code de cette construction ne sait écrire dans
//! la carte.
//!
//! Avant le prêt, dit où iraient les images, à comparer au relevé de
//! `MTL_GSCPSMI_BASEADDR`, et ce que durent le jugement et la lecture de la mémoire
//! volée, dans l'image du micrologiciel seulement : elle est à l'écran, donc à personne
//! d'autre.

use core::sync::atomic::AtomicU64;

use basalte_sys::{ACCESS_READ, CACHE_WRITE_COMBINING};
use quartz_igd::takeover::{Kept, Rehearsal};
use quartz_igd::{Gate, Lent, Measured};
use quartz_rt::device::PAGE;
use quartz_rt::{Line, Say};

use super::{Board, Held, IMAGES_VA, desk, micros};

/// Marque lue dans l'image de démarrage : cette construction n'est pas livrable.
#[used]
static TEST_BUILD: [u8; 43] = *b"QUARTZ-TEST-BUILD: devmgr essai-repetition\n";
/// La même, pour la carte feinte.
#[cfg(feature = "essai-carte-feinte")]
#[used]
static TEST_FEIGNED: [u8; 45] = *b"QUARTZ-TEST-BUILD: devmgr essai-carte-feinte\n";

/// Ce que la table aurait de changé.
static CHANGED: Kept = [const { AtomicU64::new(0) }; size_of::<Kept>() / 8];

/// Octets de l'image du micrologiciel lus pour la mesure, au plus.
const SAMPLE: u64 = 1 << 20;

/// La carte lue, et la copie de ce qui s'y écrirait.
pub fn stage(board: Board, gate: &Gate) -> Rehearsal<'static, Board> {
    Rehearsal::new(board, gate, &CHANGED)
}

impl Board {
    /// La table en lecture, et de la mémoire ordinaire pour les images. Faux : le noyau
    /// refuse, quota compris.
    pub fn map_rehearsal(&mut self, gate: &Gate) -> bool {
        let (place, images) = (gate.stolen(), gate.images());
        self.images = desk::memory(IMAGES_VA, images.bytes / PAGE)
            .ok()
            .map(|(region, handle)| Held { region, handle })
            .zip(images.base.checked_sub(place.data));
        self.images.is_some() && self.map_table(&place, ACCESS_READ)
    }
}

/// Dit la place des images et les durées ; `judged` : microsecondes du jugement.
pub fn measure(board: &Board, gate: &Gate, device: u16, judged: u64) {
    let line = || Line::new().text(b"devmgr: rehearsal: ");
    let Measured {
        home: offset,
        pages,
        stolen,
        ..
    } = gate.place(device);
    let [high, low] = device.to_be_bytes();
    line()
        .text(b"place to prove: chip 0x")
        .hex(high)
        .hex(low)
        .text(b", ")
        .decimal(stolen)
        .text(b" usable bytes of stolen memory")
        .alone();
    line()
        .text(b"firmware image at ")
        .decimal(offset)
        .text(b" in stolen memory, ")
        .decimal(pages.into())
        .text(b" pages; judged in ")
        .decimal(judged)
        .text(b" us")
        .alone();
    // Ses adresses ne mènent nulle part.
    if cfg!(feature = "essai-carte-feinte") {
        line().text(b"stolen memory not read, feigned card").alone();
        return;
    }
    let image = Lent {
        base: gate.stolen().data.saturating_add(offset),
        bytes: u64::from(pages).saturating_mul(PAGE).min(SAMPLE),
    };
    let Some(held) = Held::map(
        board.root,
        image,
        IMAGES_VA,
        ACCESS_READ,
        CACHE_WRITE_COMBINING,
    ) else {
        line()
            .text(b"stolen memory NOT read, refused by the kernel")
            .alone();
        return;
    };
    let begun = micros();
    let silent = (0..image.bytes)
        .step_by(8)
        .filter(|&at| held.region.read64(at) == u64::MAX)
        .count();
    let spent = micros().saturating_sub(begun);
    held.release();
    line()
        .text(b"stolen memory read, ")
        .decimal(image.bytes / 1024)
        .text(b" KiB in ")
        .decimal(spent)
        .text(b" us, ")
        .decimal(silent as u64)
        .text(b" words all ones")
        .alone();
}
