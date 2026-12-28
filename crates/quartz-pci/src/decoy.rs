//! La carte VGA de QEMU (1234:1111) prise pour la carte Intel, dans les
//! constructions d'essai seulement (`essai-leurre`).

use crate::{Address, Charge, Identity, Refusal, Segment, charge};

/// Le premier mot de sa configuration.
const DECOY: u32 = 0x1111_1234;
const INTEL: u32 = 0x7D55_8086;
const BAR2: u16 = 0x18;

/// Une carte lue avec l'identité de la carte Intel.
struct Disguise<'a, S>(&'a mut S);

impl<S: Segment> Segment for Disguise<'_, S> {
    fn read(&mut self, address: Address, offset: u16) -> u32 {
        match (offset, self.0.read(address, offset)) {
            (0, DECOY) => INTEL,
            (_, value) => value,
        }
    }
}

/// `quartz_pci::charge`, qui adopte aussi la carte VGA de QEMU. `only`, pour
/// la construction qui prête de la mémoire à écrire : l'inventaire la déguise
/// déjà, et aucune autre carte d'affichage n'est adoptée, une vraie carte Intel
/// comprise ; virtio-gpu, qui n'affiche pas l'image du micrologiciel, se met en
/// service comme d'ordinaire. Seule compte l'identité lue dans la configuration.
pub fn adopting(
    segment: &mut impl Segment,
    at: Address,
    listed: Identity,
    named: bool,
    only: bool,
) -> Charge {
    let known = (listed.vendor, listed.device);
    let known = known == (0x1234, 0x1111) || only && known == (0x8086, 0x7D55);
    if !known || segment.read(at, 0) != DECOY {
        return match charge(segment, at, listed, named) {
            Charge::Adopt(_) if only => Charge::Refuse(Refusal::Display),
            decided => decided,
        };
    }
    let listed = Identity {
        vendor: 0x8086,
        device: 0x7D55,
        ..listed
    };
    charge(&mut Disguise(segment), at, listed, named)
}

/// La page de contrôle de la carte VGA de QEMU, à son BAR 2 ; `None` de toute
/// autre carte.
#[must_use]
pub fn control(segment: &mut impl Segment, at: Address) -> Option<u64> {
    let low = segment.read(at, BAR2);
    let sound = segment.read(at, 0) == DECOY && low != 0 && low.is_multiple_of(0x1000);
    sound.then_some(u64::from(low))
}

/// Cette page dit-elle `end` octets de mémoire vidéo au moins ? `id` et
/// `blocks` : ses registres 0 (version de l'interface) et 10 (blocs de 64 Kio).
#[must_use]
pub const fn holds(id: u16, blocks: u16, end: u64) -> bool {
    id & 0xFFF0 == 0xB0C0 && (blocks as u64) << 16 >= end
}
