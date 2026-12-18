// SPDX-License-Identifier: BSD-3-Clause
// Portage de rtw89_fw_msg_reg, rtw89_fw_write_h2c_reg et
// rtw89_fw_read_c2h_reg (fw.c), de rtw89_hw_sch_tx_en_h2c,
// rtw89_set_hw_sch_tx_en, rtw89_mac_stop_sch_tx et rtw89_mac_resume_sch_tx
// (mac.c), et de l'arrêt et de la reprise de l'ordonnanceur dans
// rtw8851b_set_channel_help (rtw8851b.c) et __rtw89_set_channel (core.c),
// du pilote rtw89 de Linux, sous « GPL-2.0 OR BSD-3-Clause », pris ici
// sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! L'ordonnanceur d'émission de la MAC 0 (`R_AX_CTN_TXEN`, un bit par
//! file) : arrêté pendant un changement de canal, puis repris.
//!
//! Une fois le micrologiciel en marche, Linux ne touche plus le registre
//! lui-même (`RTW89_FLAG_FW_RDY`) : il le demande au micrologiciel par la
//! « boîte aux lettres » de registres (`R_AX_H2CREG_*`, réponse dans
//! `R_AX_C2HREG_*`), et non par l'anneau des commandes. Avant, il écrit
//! le registre.

use crate::channel::{self, Channel, Efuse};
use crate::gain::Gains;
use crate::io;
use crate::txpwr::Power;
use crate::{Error, Host};

/// `R_AX_H2CREG_DATA0` (reg.h:533), puis DATA1 à DATA3.
const R_AX_H2CREG_DATA0: u32 = 0x8140;
/// `R_AX_C2HREG_DATA0` (reg.h:537), puis DATA1 à DATA3.
const R_AX_C2HREG_DATA0: u32 = 0x8150;
/// `R_AX_H2CREG_CTRL` (reg.h:541) et `B_AX_H2CREG_TRIGGER`.
const R_AX_H2CREG_CTRL: u32 = 0x8160;
const B_AX_H2CREG_TRIGGER: u8 = 1;
/// `R_AX_C2HREG_CTRL` (reg.h:543).
const R_AX_C2HREG_CTRL: u32 = 0x8164;
/// Compteurs de la boîte : `R_AX_UDM1 + 1` (reg.h:244), champs
/// `B_AX_UDM1_HALMAC_H2C_DEQ_CNT_MASK >> 8` et
/// `B_AX_UDM1_HALMAC_C2H_ENQ_CNT_MASK >> 8` (rtw8851b.c:2706).
const UDM1_COUNTERS: u32 = 0x01F5;
const H2C_COUNTER_MASK: u8 = 0x0F;
const C2H_COUNTER_MASK: u8 = 0xF0;
/// `RTW89_H2CREG_HDR_FUNC_MASK`, `RTW89_H2CREG_HDR_LEN_MASK` (fw.h:101) ;
/// les mêmes champs pour la réponse (fw.h:25).
const HDR_FUNC_MASK: u32 = 0x7F;
const HDR_LEN_MASK: u32 = 0xF00;
/// `RTW89_H2CREG_HDR_LEN`, `RTW89_C2HREG_HDR_LEN` (fw.h:119).
const HDR_LEN: u8 = 2;
/// `RTW89_FWCMD_H2CREG_FUNC_SCH_TX_EN` (fw.h:151).
pub const H2CREG_FUNC_SCH_TX_EN: u8 = 5;
/// `RTW89_FWCMD_C2HREG_FUNC_TX_PAUSE_RPT` (fw.h:164).
pub const C2HREG_FUNC_TX_PAUSE_RPT: u8 = 4;
/// Attente de la boîte libre (`read_poll_timeout`, 1 ms, 5 ms) : six
/// lectures.
const H2C_POLLS: u32 = 6;
const H2C_POLL_US: u32 = 1000;
/// Attente de la réponse : 1 s (`RTW89_C2H_TIMEOUT`). Linux relit toutes
/// les microsecondes ; ici tous les 100 µs, la même seconde au total.
const C2H_POLLS: u32 = 10_000;
const C2H_POLL_US: u32 = 100;

/// `R_AX_CTN_TXEN` (reg.h:2289) et `B_AX_CTN_TXEN_ALL_MASK` (reg.h:2307).
const R_AX_CTN_TXEN: u32 = 0xC348;
/// Toutes les files de l'ordonnanceur.
pub const TXEN_ALL: u16 = 0xFFFF;

/// La boîte aux lettres de registres du micrologiciel et ses deux
/// compteurs (`fw_info->h2c_counter`, `c2h_counter`), remis à zéro par
/// Linux à chaque téléchargement du micrologiciel : un [`Mailbox`] neuf
/// par [`crate::fwdl::boot`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Mailbox {
    h2c: u8,
    c2h: u8,
}

/// Une réponse du micrologiciel par registres (`struct rtw89_mac_c2h_info`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reply {
    /// Numéro de la réponse (`RTW89_FWCMD_C2HREG_FUNC_*`).
    pub id: u8,
    /// Octets utiles après l'en-tête de deux octets.
    pub len: u8,
    /// Les quatre mots lus.
    pub words: [u32; 4],
}

impl Mailbox {
    /// Une boîte dont les compteurs partent de zéro.
    #[must_use]
    pub const fn new() -> Self {
        Self { h2c: 0, c2h: 0 }
    }

    /// Dépose une commande (`rtw89_fw_write_h2c_reg`, fw.c:9741) : attend
    /// la boîte libre, écrit les quatre mots avec l'en-tête (`id`, longueur
    /// en mots de `content_len` + 2 octets), compte, puis déclenche.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] si la boîte reste occupée.
    pub fn write<H: Host>(
        &mut self,
        host: &mut H,
        id: u8,
        content_len: u8,
        words: [u32; 4],
    ) -> Result<(), Error> {
        io::poll8(host, R_AX_H2CREG_CTRL, 0xFF, 0, H2C_POLLS, H2C_POLL_US)?;
        let len = u32::from(content_len.saturating_add(HDR_LEN)).div_ceil(4);
        let [w0, w1, w2, w3] = words;
        let w0 = io::replace(
            io::replace(w0, HDR_FUNC_MASK, u32::from(id)),
            HDR_LEN_MASK,
            len,
        );
        let mut at = R_AX_H2CREG_DATA0;
        for word in [w0, w1, w2, w3] {
            host.write32(at, word);
            at = at.saturating_add(4);
        }
        self.h2c = self.h2c.wrapping_add(1);
        io::mask8(host, UDM1_COUNTERS, H2C_COUNTER_MASK, self.h2c);
        host.write8(R_AX_H2CREG_CTRL, B_AX_H2CREG_TRIGGER);
        Ok(())
    }

    /// Lit la réponse (`rtw89_fw_read_c2h_reg`, fw.c:9774) : attend qu'elle
    /// soit là, lit les quatre mots, rend la boîte, compte.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] sans réponse en une seconde.
    pub fn read<H: Host>(&mut self, host: &mut H) -> Result<Reply, Error> {
        let mut ready = false;
        for _ in 0..C2H_POLLS {
            if io::mac_read8(host, R_AX_C2HREG_CTRL) != 0 {
                ready = true;
                break;
            }
            host.pause(C2H_POLL_US);
        }
        if !ready {
            return Err(Error::Timeout);
        }
        let mut words = [0; 4];
        let mut at = R_AX_C2HREG_DATA0;
        for word in &mut words {
            *word = io::mac_read32(host, at);
            at = at.saturating_add(4);
        }
        host.write8(R_AX_C2HREG_CTRL, 0);
        let [w0, ..] = words;
        let id = io::field(w0, HDR_FUNC_MASK);
        let len = io::field(w0, HDR_LEN_MASK)
            .saturating_mul(4)
            .saturating_sub(u32::from(HDR_LEN));
        self.c2h = self.c2h.wrapping_add(1);
        io::mask8(host, UDM1_COUNTERS, C2H_COUNTER_MASK, self.c2h);
        Ok(Reply {
            id: u8::try_from(id).unwrap_or(u8::MAX),
            len: u8::try_from(len).unwrap_or(u8::MAX),
            words,
        })
    }

    /// Une commande puis sa réponse (`rtw89_fw_msg_reg`, fw.c:9819).
    ///
    /// # Errors
    ///
    /// Celles de [`Mailbox::write`] et [`Mailbox::read`].
    pub fn exchange<H: Host>(
        &mut self,
        host: &mut H,
        id: u8,
        content_len: u8,
        words: [u32; 4],
    ) -> Result<Reply, Error> {
        self.write(host, id, content_len, words)?;
        self.read(host)
    }
}

/// `rtw89_hw_sch_tx_en_h2c` (mac.c:3343), bande 0 : `struct
/// rtw89_h2creg_sch_tx_en` (EN aux bits 31..16 du premier mot, masque et
/// bande dans le second), réponse `TX_PAUSE_RPT` attendue.
fn sch_tx_en_h2c<H: Host>(
    host: &mut H,
    mailbox: &mut Mailbox,
    tx_en: u16,
    mask: u16,
) -> Result<(), Error> {
    let w0 = u32::from(tx_en) << 16;
    let w1 = u32::from(mask);
    // sizeof(struct rtw89_h2creg_sch_tx_en) - RTW89_H2CREG_HDR_LEN.
    let content_len = 8u8.saturating_sub(HDR_LEN);
    let reply = mailbox.exchange(host, H2CREG_FUNC_SCH_TX_EN, content_len, [w0, w1, 0, 0])?;
    if reply.id == C2HREG_FUNC_TX_PAUSE_RPT {
        Ok(())
    } else {
        Err(Error::Corrupt)
    }
}

/// `rtw89_set_hw_sch_tx_en` (mac.c:3368), MAC 0 : par le micrologiciel
/// s'il tourne (`mailbox`), sinon dans `R_AX_CTN_TXEN`.
///
/// # Errors
///
/// [`Error::Corrupt`] si la CMAC n'est pas en marche (Linux : `-EFAULT`)
/// ou si la réponse n'est pas `TX_PAUSE_RPT` ; celles de [`Mailbox`].
pub fn set_hw_sch_tx_en<H: Host>(
    host: &mut H,
    mailbox: Option<&mut Mailbox>,
    tx_en: u16,
    mask: u16,
) -> Result<(), Error> {
    if !channel::cmac_enabled(host)? {
        return Err(Error::Corrupt);
    }
    if let Some(mailbox) = mailbox {
        return sch_tx_en_h2c(host, mailbox, tx_en, mask);
    }
    let value = io::mac_read16(host, R_AX_CTN_TXEN);
    host.write16(R_AX_CTN_TXEN, value & !mask | tx_en & mask);
    Ok(())
}

/// Les files de l'ordonnanceur ouvertes (`R_AX_CTN_TXEN`).
pub fn tx_en<H: Host>(host: &mut H) -> u16 {
    io::mac_read16(host, R_AX_CTN_TXEN)
}

/// Arrête toutes les files (`rtw89_mac_stop_sch_tx`, mac.c:3408,
/// `RTW89_SCH_TX_SEL_ALL`) ; rend les files qui étaient ouvertes.
///
/// # Errors
///
/// Celles de [`set_hw_sch_tx_en`].
pub fn stop_sch_tx<H: Host>(host: &mut H, mailbox: Option<&mut Mailbox>) -> Result<u16, Error> {
    let before = tx_en(host);
    set_hw_sch_tx_en(host, mailbox, 0, TXEN_ALL)?;
    Ok(before)
}

/// Rouvre les files `tx_en` (`rtw89_mac_resume_sch_tx`, mac.c:3490).
///
/// # Errors
///
/// Celles de [`set_hw_sch_tx_en`].
pub fn resume_sch_tx<H: Host>(
    host: &mut H,
    mailbox: Option<&mut Mailbox>,
    tx_en: u16,
) -> Result<(), Error> {
    set_hw_sch_tx_en(host, mailbox, tx_en, TXEN_ALL)
}

/// Règle le canal `chan` comme `__rtw89_set_channel` (core.c:576) pour ce
/// qui est porté : ordonnanceur arrêté, [`channel::set_channel`], puissance
/// d'émission ([`Power::set`], si `power` est donné), ordonnanceur repris
/// avec les files lues avant l'arrêt.
///
/// Comme Linux, qui ne lit pas leur code de retour, un arrêt ou une reprise
/// manqués n'empêchent pas le reste ; l'erreur est rendue à la fin, après
/// celles du canal et de la puissance.
///
/// Écart d'ordre : Linux écrit la puissance avant la sortie de
/// `set_channel_help` (rapports PPDU, ADC, TSSI, remise à zéro BB), ici
/// juste après ; ce sont des registres de la MAC sans lien avec elle.
///
/// # Errors
///
/// Celles de [`channel::set_channel`], de [`Power::set`], puis de
/// [`set_hw_sch_tx_en`].
pub fn set_channel<H: Host>(
    host: &mut H,
    mut mailbox: Option<&mut Mailbox>,
    gains: &Gains,
    efuse: &Efuse,
    power: Option<&Power<'_>>,
    chan: &Channel,
) -> Result<(), Error> {
    let before = tx_en(host);
    let stopped = set_hw_sch_tx_en(host, mailbox.as_deref_mut(), 0, TXEN_ALL);
    let set = channel::set_channel(host, gains, efuse, chan);
    let powered = power.map_or(Ok(()), |power| power.set(host, chan));
    let resumed = resume_sch_tx(host, mailbox, before);
    set.and(powered).and(stopped).and(resumed)
}
