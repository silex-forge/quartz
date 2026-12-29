//! Une carte Intel **feinte**, pour jouer la répétition à blanc sous QEMU, qui n'en a
//! pas : registres et table calculés, d'après l'heure. Jamais livré.

use crate::{Registers, regs, takeover::Entries};

/// Marque lue dans l'image de démarrage : cette construction n'est pas livrable.
#[used]
static TEST_BUILD: [u8; 49] = *b"QUARTZ-TEST-BUILD: quartz-igd essai-carte-feinte\n";

/// L'écran : 1920 × 1200, soixante images par seconde ou presque.
const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1200;
const FRAME_NS: u64 = 16_666_667;
/// L'image du micrologiciel dans la table, et la mémoire volée : des adresses qui ne
/// mènent nulle part.
const SURFACE: u32 = 0xF000_0000;
const TABLE: u32 = 0x6000_0000;
const DATA: u32 = 0x6080_0000;

/// La carte à l'heure `now`, en nanosecondes.
#[derive(Debug, Clone, Copy)]
pub struct Feigned(pub u64);

impl Registers for Feigned {
    #[allow(clippy::cast_possible_truncation)] // le compteur de la carte a 32 bits
    fn read(&mut self, offset: u32) -> u32 {
        match offset {
            regs::GMD_ID_DISPLAY => 14 << 22 | 8,
            regs::PWR_WELL_CTL1 => 1 | 1 << 10,
            regs::TRANSCONF => 0xC000_0000,
            regs::TRANS_DDI_FUNC_CTL => regs::ENABLE,
            regs::PIPESRC => (WIDTH - 1) << 16 | (HEIGHT - 1),
            regs::PLANE_CTL => regs::ENABLE | regs::FORMAT_XRGB_8888,
            regs::PLANE_STRIDE => WIDTH * 4 / 64,
            regs::PLANE_SIZE => (HEIGHT - 1) << 16 | (WIDTH - 1),
            regs::PLANE_SURF | regs::PLANE_SURFLIVE => SURFACE,
            regs::PIPE_FRMCOUNT => (self.0 / FRAME_NS) as u32,
            regs::GGC => 4 << 8 | 0xC0,
            regs::GSMBASE => TABLE,
            regs::DSMBASE => DATA,
            regs::STOLEN_ACCESS => 1,
            regs::STOLEN_RESERVED => 0x6800_0000 | 3 << 7 | 1,
            _ => 0,
        }
    }
}

impl Entries for Feigned {
    /// L'image du micrologiciel au début de la mémoire volée ; rien ailleurs.
    fn entry(&mut self, index: u32) -> u64 {
        index.checked_sub(SURFACE >> 12).map_or(0, |page| {
            u64::from(DATA).saturating_add(u64::from(page) << 12) | regs::PTE_PRESENT
        })
    }
}
