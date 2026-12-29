//! L'écran tel que le micrologiciel l'a laissé.

use crate::{Abstain, Registers, regs};

/// Un tuyau d'affichage, avec le transcodeur de même lettre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pipe {
    /// Tuyau A.
    A = 0,
    /// Tuyau B.
    B = 1,
    /// Tuyau C.
    C = 2,
    /// Tuyau D.
    D = 3,
}

impl Pipe {
    pub(crate) const ALL: [Self; 4] = [Self::A, Self::B, Self::C, Self::D];

    /// Le registre de ce tuyau, d'après celui du tuyau A.
    #[must_use]
    pub const fn at(self, register: u32) -> u32 {
        register.wrapping_add((self as u32).wrapping_mul(0x1000))
    }

    /// Bit d'état de son puits d'alimentation.
    pub(crate) const fn well(self) -> u32 {
        let index = regs::PWR_WELL_PIPE_A.wrapping_add(self as u32);
        1_u32.wrapping_shl(index.wrapping_mul(2))
    }

    /// L'état de ses interruptions.
    pub(crate) const fn faults(self) -> u32 {
        regs::DE_PIPE_ISR.wrapping_add((self as u32).wrapping_mul(0x10))
    }

    pub(crate) const fn joined(self) -> u32 {
        regs::DSS_CTL1.wrapping_add((self as u32).wrapping_mul(0x200))
    }
}

/// Les réglages qui ne doivent pas changer pendant l'examen.
pub(crate) const KEPT: [u32; 6] = [
    regs::PLANE_CTL,
    regs::PLANE_STRIDE,
    regs::PLANE_SIZE,
    regs::PLANE_POS,
    regs::PLANE_OFFSET,
    regs::TRANSCONF,
];

/// L'écran du micrologiciel : une image linéaire qui le couvre exactement, octets
/// bleu, vert, rouge, ignoré.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Firmware {
    /// Le tuyau qui l'affiche.
    pub pipe: Pipe,
    /// Largeur, en pixels.
    pub width: u32,
    /// Hauteur, en lignes.
    pub height: u32,
    /// Octets d'une ligne à la suivante.
    pub stride: u32,
    /// Adresse graphique de l'image du micrologiciel.
    pub surface: u32,
    /// Pas de fabrication de l'affichage (8 : C0, 12 : D0).
    pub step: u32,
    pub(crate) kept: [u32; KEPT.len()],
}

fn kept(card: &mut impl Registers, pipe: Pipe) -> [u32; KEPT.len()] {
    KEPT.map(|register| card.read(pipe.at(register)))
}

/// Lit l'état laissé par le micrologiciel. Rien n'est écrit. Un tuyau dont
/// l'alimentation est coupée n'est pas lu.
///
/// # Errors
///
/// La première raison de ne pas reprendre l'écran.
pub fn examine(card: &mut impl Registers) -> Result<Firmware, Abstain> {
    let (firmware, live) = observe(card)?;
    (live == firmware.surface)
        .then_some(firmware)
        .ok_or(Abstain::Moving)
}

/// Comme [`examine`], une bascule en cours admise : l'adresse demandée est
/// [`Firmware::surface`], celle que le balayage lit est rendue à côté.
pub(crate) fn observe(card: &mut impl Registers) -> Result<(Firmware, u32), Abstain> {
    let pipe = lit(card)?;
    modes(card, pipe)?;
    let step = card.read(regs::GMD_ID_DISPLAY) & 0x3F;
    plane(card, pipe, step)
}

/// Vrai pour l'affichage 14.00.
pub(crate) const fn is_known(version: u32) -> bool {
    version >> 22 == 14 && version >> 14 & 0xFF == 0
}

/// La carte répond, et son affichage est de la version que l'on connaît.
pub(crate) fn known(card: &mut impl Registers) -> Result<(), Abstain> {
    match card.read(regs::GMD_ID_DISPLAY) {
        u32::MAX => Err(Abstain::Unreachable),
        version if is_known(version) => Ok(()),
        _ => Err(Abstain::Version),
    }
}

/// Les puits d'alimentation d'un affichage connu : tout à un n'est pas un
/// état, et une carte qui peut s'endormir ne tient pas le sien.
pub(crate) fn wells(card: &mut impl Registers) -> Result<u32, Abstain> {
    let saving = card.read(regs::DC_STATE_EN);
    let wells = card.read(regs::PWR_WELL_CTL1);
    if saving == u32::MAX || wells == u32::MAX {
        Err(Abstain::Unreachable)
    } else if saving & regs::DC_STATE_ANY != 0 {
        Err(Abstain::PowerSaving)
    } else {
        Ok(wells)
    }
}

/// Le seul tuyau allumé, d'un affichage que l'on connaît et qui répond.
fn lit(card: &mut impl Registers) -> Result<Pipe, Abstain> {
    known(card)?;
    let wells = wells(card)?;
    if wells & regs::PWR_WELL_COMMON == 0 {
        return Err(Abstain::NoPipe);
    }
    let mut lit = None;
    for pipe in Pipe::ALL {
        if wells & pipe.well() != 0
            && card.read(pipe.at(regs::TRANSCONF)) & regs::TRANSCONF_ON == regs::TRANSCONF_ON
            && card.read(pipe.at(regs::TRANS_DDI_FUNC_CTL)) & regs::ENABLE != 0
            && lit.replace(pipe).is_some()
        {
            return Err(Abstain::SeveralPipes);
        }
    }
    lit.ok_or(Abstain::NoPipe)
}

/// Aucun mode où l'image partirait autrement qu'une fois par
/// rafraîchissement, telle quelle.
fn modes(card: &mut impl Registers, pipe: Pipe) -> Result<(), Abstain> {
    let on = |value: u32| value & regs::ENABLE != 0;
    if card.read(pipe.joined()) & regs::DSS_JOINED != 0 {
        return Err(Abstain::Joined);
    }
    if on(card.read(pipe.at(regs::PSR_CTL)))
        || on(card.read(pipe.at(regs::PSR2_CTL)))
        || card.read(pipe.at(regs::TRANS_DP2_CTL)) & regs::TRANS_DP2_PANEL_REPLAY != 0
    {
        return Err(Abstain::SelfRefresh);
    }
    if on(card.read(pipe.at(regs::VRR_CTL))) {
        return Err(Abstain::VariableRate);
    }
    if on(card.read(regs::FBC_CTL_A)) || on(card.read(regs::FBC_CTL_B)) {
        return Err(Abstain::Compression);
    }
    Ok(())
}

fn plane(card: &mut impl Registers, pipe: Pipe, step: u32) -> Result<(Firmware, u32), Abstain> {
    let kept = kept(card, pipe);
    let [control, stride, size, place, offset, _] = kept;
    if control & regs::ENABLE == 0 {
        return Err(Abstain::NoPlane);
    }
    if control & regs::FORMAT_MASK != regs::FORMAT_XRGB_8888 || control & regs::ORDER_RGBX != 0 {
        return Err(Abstain::Format);
    }
    if control & regs::LAYOUT_MASK != 0 {
        return Err(Abstain::Layout);
    }
    for rank in 1..regs::PLANES {
        let other = regs::PLANE_CTL.wrapping_add(rank.wrapping_mul(regs::PLANE_STEP));
        if card.read(pipe.at(other)) & regs::ENABLE != 0 {
            return Err(Abstain::OtherPlane);
        }
    }
    if card.read(pipe.at(regs::CURSOR_CTL)) & regs::CURSOR_MODE != 0 {
        return Err(Abstain::OtherPlane);
    }
    let source = card.read(pipe.at(regs::PIPESRC));
    let (width, height) = (
        (source >> 16).wrapping_add(1),
        (source & 0xFFFF).wrapping_add(1),
    );
    let stride = (stride & regs::STRIDE_MASK).wrapping_mul(regs::STRIDE_UNIT);
    let (rows, columns) = (
        (size >> 16).wrapping_add(1),
        (size & 0xFFFF).wrapping_add(1),
    );
    if (columns, rows) != (width, height)
        || place != 0
        || offset != 0
        || stride < width.saturating_mul(4)
    {
        return Err(Abstain::Place);
    }
    let surface = card.read(pipe.at(regs::PLANE_SURF));
    if surface & 0xFFF != 0 {
        return Err(Abstain::Moving);
    }
    let live = card.read(pipe.at(regs::PLANE_SURFLIVE));
    let firmware = Firmware {
        pipe,
        width,
        height,
        stride,
        surface,
        step,
        kept,
    };
    Ok((firmware, live))
}

/// Un coup d'œil à la carte, avant et après une bascule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    /// L'adresse demandée, que la carte prendra ou a prise.
    pub armed: u32,
    /// L'adresse que le balayage lit.
    pub live: u32,
    /// Le compteur de rafraîchissements.
    pub frame: u32,
    /// Les réglages du micrologiciel sont tels que relevés.
    pub intact: bool,
    /// Lectures de mémoire refusées ou en retard, telles que la carte les
    /// dit ([`regs::PIPE_FAULTS`], [`regs::UNDERRUN_ANY`]).
    pub trouble: u64,
}

/// Regarde la carte.
pub(crate) fn look(card: &mut impl Registers, firmware: &Firmware) -> Seen {
    let pipe = firmware.pipe;
    // Le compteur d'abord : une adresse lue ensuite ne peut pas dater
    // d'avant lui.
    let frame = card.read(pipe.at(regs::PIPE_FRMCOUNT));
    let faults = card.read(pipe.faults()) & regs::PIPE_FAULTS;
    let underrun = card.read(pipe.at(regs::UNDERRUN_DBG1)) & regs::UNDERRUN_ANY;
    let intact = kept(card, pipe) == firmware.kept;
    // Les adresses en dernier, au plus près de ce qui s'en déduit.
    Seen {
        armed: card.read(pipe.at(regs::PLANE_SURF)),
        live: card.read(pipe.at(regs::PLANE_SURFLIVE)),
        frame,
        intact,
        trouble: u64::from(faults) << 32 | u64::from(underrun),
    }
}
