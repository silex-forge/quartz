// SPDX-License-Identifier: BSD-3-Clause
// Portage de pci.c, core.c et mac.c du pilote rtw89 de Linux
// (rtw89_pci_rxbd_info, rtw89_core_query_rxdesc, rtw89_core_update_rx_status
// pour RX_FLAG_DECRYPTED, rtw89_mac_c2h_done_ack,
// rtw89_mac_c2h_scanofld_rsp, rtw89_core_rx_parse_phy_sts), sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Ce que la carte écrit dans un tampon de réception : le mot de tête de
//! l'anneau, le descripteur RX, puis une trame 802.11, un rapport de PPDU
//! ou un message du micrologiciel (C2H).
//!
//! La carte est tenue pour **hostile** : toute longueur est vérifiée contre
//! le tampon, et les octets rendus en sont des tranches.

use core::fmt;

use quartz_80211::discreet::Bytes;

use crate::Error;

/// Mot de tête de l'anneau (`rtw89_pci_rxbd_info`).
const RXBD_INFO: usize = 4;
const FS: u32 = 1 << 15;
const LS: u32 = 1 << 14;
/// Descripteur court et long.
const RXD_SHORT: usize = 16;
const RXD_LONG: usize = 32;
/// Types de paquet (`RTW89_CORE_RX_TYPE_*`).
const TYPE_WIFI: u8 = 0;
const TYPE_PPDU_STAT: u8 = 1;
const TYPE_C2H: u8 = 10;
/// Somme de contrôle laissée au bout des trames (`APPEND_FCS`).
const FCS: usize = 4;

/// Un paquet reçu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Packet<'a> {
    /// Une trame 802.11, sans sa somme de contrôle, avec le numéro de PPDU
    /// (0 à 7) que reprendra son rapport.
    Frame {
        /// La trame.
        frame: &'a [u8],
        /// Numéro de PPDU.
        ppdu: u8,
    },
    /// Le rapport d'un PPDU : de quoi lire le signal ([`signal`]).
    PpduStatus {
        /// Le rapport.
        report: &'a [u8],
        /// Numéro de PPDU.
        ppdu: u8,
        /// Le rapport commence par les informations MAC.
        mac_info: bool,
    },
    /// Un message du micrologiciel.
    C2h(C2h<'a>),
    /// Autre chose (rapport d'émission, trame en erreur…), ignoré.
    Other,
}

impl fmt::Debug for Packet<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Frame { frame, ppdu } => f
                .debug_struct("Frame")
                .field("frame", &Bytes(frame.len()))
                .field("ppdu", ppdu)
                .finish(),
            Self::PpduStatus {
                report,
                ppdu,
                mac_info,
            } => f
                .debug_struct("PpduStatus")
                .field("report", &Bytes(report.len()))
                .field("ppdu", ppdu)
                .field("mac_info", mac_info)
                .finish(),
            Self::C2h(message) => f.debug_tuple("C2h").field(message).finish(),
            Self::Other => f.write_str("Other"),
        }
    }
}

/// Un message du micrologiciel : catégorie, classe, fonction, contenu
/// (en-tête de 8 octets exclu).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct C2h<'a> {
    /// Catégorie (1 : MAC).
    pub cat: u8,
    /// Classe.
    pub class: u8,
    /// Fonction.
    pub func: u8,
    /// Le contenu, après l'en-tête.
    pub body: &'a [u8],
}

impl fmt::Debug for C2h<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("C2h")
            .field("cat", &self.cat)
            .field("class", &self.class)
            .field("func", &self.func)
            .field("body", &Bytes(self.body.len()))
            .finish()
    }
}

fn word(bytes: &[u8], at: usize) -> Result<u32, Error> {
    let end = at.checked_add(4).ok_or(Error::Corrupt)?;
    let raw: [u8; 4] = bytes
        .get(at..end)
        .and_then(|slice| slice.try_into().ok())
        .ok_or(Error::Corrupt)?;
    Ok(u32::from_le_bytes(raw))
}

/// Le champ `mask` de `value`, en octet.
fn bits(value: u32, mask: u32) -> u8 {
    let shifted = value.checked_shr(mask.trailing_zeros()).unwrap_or(0);
    let width = mask.checked_shr(mask.trailing_zeros()).unwrap_or(0);
    u8::try_from(shifted & width & 0xFF).unwrap_or(0)
}

/// Lit le tampon `buffer` tel que la carte l'a écrit
/// (`rtw89_pci_rxbd_info` puis `rtw89_core_query_rxdesc`).
///
/// # Errors
///
/// [`Error::Corrupt`] si les longueurs sortent du tampon ou si le paquet
/// tient sur plusieurs tampons (ce que la carte ne fait pas en mode
/// paquet).
pub fn parse(buffer: &[u8]) -> Result<Packet<'_>, Error> {
    let info = word(buffer, 0)?;
    if info & (FS | LS) != FS | LS {
        return Err(Error::Corrupt);
    }
    let dword0 = word(buffer, RXBD_INFO)?;
    let dword1 = word(buffer, RXBD_INFO.checked_add(4).ok_or(Error::Corrupt)?)?;
    let dword3 = word(buffer, RXBD_INFO.checked_add(12).ok_or(Error::Corrupt)?)?;
    let len = usize::try_from(dword0 & 0x3FFF).map_err(|_| Error::Corrupt)?;
    let kind = bits(dword0, 0x0F00_0000);
    let mac_info = dword0 & (1 << 23) != 0;
    let drv_info = usize::from(bits(dword0, 0x7000_0000));
    let rxd = if dword0 & (1 << 31) != 0 {
        RXD_LONG
    } else {
        RXD_SHORT
    };
    let start = drv_info
        .checked_mul(8)
        .and_then(|drv| drv.checked_add(RXBD_INFO))
        .and_then(|at| at.checked_add(rxd))
        .ok_or(Error::Corrupt)?;
    let end = start.checked_add(len).ok_or(Error::Corrupt)?;
    let data = buffer.get(start..end).ok_or(Error::Corrupt)?;
    let ppdu = bits(dword1, 0x70);
    Ok(match kind {
        TYPE_WIFI if dword3 & (1 << 9) == 0 => match len.checked_sub(FCS) {
            Some(useful) => Packet::Frame {
                frame: data.get(..useful).ok_or(Error::Corrupt)?,
                ppdu,
            },
            None => Packet::Other,
        },
        TYPE_PPDU_STAT => Packet::PpduStatus {
            report: data,
            ppdu,
            mac_info,
        },
        TYPE_C2H => Packet::C2h(c2h(data)?),
        _ => Packet::Other,
    })
}

/// En-tête d'un message du micrologiciel (`RTW89_C2H_HDR_*`).
fn c2h(data: &[u8]) -> Result<C2h<'_>, Error> {
    let w0 = word(data, 0)?;
    let w1 = word(data, 4)?;
    let len = usize::try_from(w1 & 0x3FFF).map_err(|_| Error::Corrupt)?;
    let body = data.get(8..len.max(8)).ok_or(Error::Corrupt)?;
    Ok(C2h {
        cat: bits(w0, 0x3),
        class: bits(w0, 0xFC),
        func: bits(w0, 0xFF00),
        body,
    })
}

/// Ce que dit un message du micrologiciel au pilote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Une commande H2C est faite (`DONE_ACK`) : sa classe, sa fonction,
    /// son code de retour, son numéro.
    Done {
        /// Classe de la commande.
        class: u8,
        /// Fonction de la commande.
        func: u8,
        /// Code de retour (0 : réussie).
        status: u8,
        /// Numéro de la commande.
        seq: u8,
    },
    /// Une commande H2C est reçue (`REC_ACK`).
    Received,
    /// Le balayage entre sur un canal.
    EnterChannel(u8),
    /// Le balayage a fini sa liste de canaux.
    ScanEnd,
    /// Autre chose.
    Other,
}

/// Lit un message du micrologiciel (`rtw89_mac_c2h_done_ack`,
/// `rtw89_mac_c2h_scanofld_rsp`).
///
/// # Errors
///
/// [`Error::Corrupt`] si un message connu est trop court.
pub fn event(c2h: &C2h<'_>) -> Result<Event, Error> {
    Ok(match (c2h.cat, c2h.class, c2h.func) {
        (1, 0, 0) => Event::Received,
        (1, 0, 1) => {
            let w2 = word(c2h.body, 0)?;
            Event::Done {
                class: bits(w2, 0xFC),
                func: bits(w2, 0xFF00),
                status: bits(w2, 0x00FF_0000),
                seq: bits(w2, 0xFF00_0000),
            }
        }
        (1, 1, 9) => {
            let w2 = word(c2h.body, 0)?;
            match bits(w2, 0x000F_0000) {
                3 => Event::EnterChannel(bits(w2, 0xFF)),
                5 => Event::ScanEnd,
                _ => Event::Other,
            }
        }
        _ => Event::Other,
    })
}

/// Le signal en dBm d'un rapport de PPDU (`rtw89_core_rx_parse_phy_sts`,
/// chemin A, `(RSSI >> 1) - 110`) ; `None` si le rapport n'en porte pas.
#[must_use]
pub fn signal(report: &[u8], mac_info: bool) -> Option<i8> {
    let offset = if mac_info {
        let w0 = word(report, 0).ok()?;
        let w1 = word(report, 4).ok()?;
        let users = usize::from(bits(w0, 0xF));
        let mut offset = users.checked_mul(4)?.checked_add(8)?;
        if !users.is_multiple_of(2) {
            offset = offset.checked_add(4)?;
        }
        if w0 & (1 << 29) != 0 {
            offset = offset.checked_add(96)?;
        }
        offset.checked_add(usize::from(bits(w1, 0x00FF_0000)).checked_mul(8)?)?
    } else {
        0
    };
    let w0 = word(report, offset).ok()?;
    if w0 & 0x80 == 0 {
        return None;
    }
    let rssi = bits(word(report, offset.checked_add(4)?).ok()?, 0xFF);
    i8::try_from(i16::from(rssi >> 1).checked_sub(110)?).ok()
}

/// La carte a-t-elle déchiffré la trame du tampon `buffer` ? Comme
/// `rtw89_core_update_rx_status` qui lève `RX_FLAG_DECRYPTED` : `HW_DEC`
/// levé, ni `SW_DEC` ni `ICV_ERR` (`rtw89_core_query_rxdesc`, dword3).
/// La trame garde alors son en-tête CCMP et son MIC : Linux ne lève ni
/// `RX_FLAG_IV_STRIPPED` ni `RX_FLAG_MIC_STRIPPED`, et mac80211 les
/// retire ([`quartz_80211::wlan::to_ethernet`]).
///
/// # Errors
///
/// [`Error::Corrupt`] si le tampon est trop court pour le descripteur.
pub fn decrypted(buffer: &[u8]) -> Result<bool, Error> {
    const SW_DEC: u32 = 1 << 1;
    const HW_DEC: u32 = 1 << 2;
    const ICV_ERR: u32 = 1 << 10;
    let dword3 = word(buffer, RXBD_INFO.checked_add(12).ok_or(Error::Corrupt)?)?;
    Ok(dword3 & HW_DEC != 0 && dword3 & (SW_DEC | ICV_ERR) == 0)
}
