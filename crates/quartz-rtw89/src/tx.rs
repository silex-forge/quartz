// SPDX-License-Identifier: BSD-3-Clause
// Portage de pci.c, core.c, txrx.h et pci.h du pilote rtw89 de Linux
// (rtw89_pci_tx_write, rtw89_pci_txbd_submit, rtw89_pci_txwd_submit,
// rtw89_pci_fill_txaddr_info, __rtw89_pci_tx_kick_off,
// rtw89_pci_release_tx, rtw89_pci_release_tx_skbs, rtw89_pci_release_rpp,
// rtw89_pci_parse_rpp, rtw89_core_tx_update_desc_info,
// rtw89_core_tx_update_mgmt_info, rtw89_core_tx_update_data_info,
// rtw89_core_tx_update_sec_key, rtw89_core_get_mgmt_rate,
// rtw89_core_tx_update_llc_hdr, rtw89_core_get_ch_dma,
// rtw89_core_get_qsel, rtw89_core_get_qsel_mgmt,
// rtw89_core_get_tid_indicate, rtw89_core_fill_txdesc et les
// rtw89_build_txwd_*), sous « GPL-2.0 OR BSD-3-Clause », pris ici sous
// BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! L'émission par l'hôte : les trames de gestion sur l'anneau CH8 (file
//! `B0_MGMT`), les trames de données sur l'anneau ACH0 (file `BE_0`).
//!
//! Chaque trame occupe un tampon de la mémoire DMA : la page WD de Linux
//! (128 octets : corps et informations du descripteur WD, `wp_info`, une
//! `addr_info`) puis la trame. Le descripteur de l'anneau désigne la page
//! WD ; l'`addr_info` désigne la trame. La carte rend chaque tampon par un
//! rapport de libération sur la file RPQ ([`Transmitter::reclaim`]).
//!
//! Disposition, à partir de la fin des tampons de réception :
//!
//! | tampons | anneau |
//! |---|---|
//! | [`DATA_SLOTS`] × 2 Kio | ACH0 |
//! | [`MGMT_SLOTS`] × 2 Kio | CH8 |

use crate::channel::Band;
use crate::pci::{self, RING_BYTES, TX_BUFFERS, TX_DESCRIPTORS, TX_RINGS};
use crate::{Dma, Error, Host};

/// Tampons de l'anneau de données ACH0 (Linux : 512 pages WD par anneau).
pub const DATA_SLOTS: u8 = 16;
/// Tampons de l'anneau de gestion CH8.
pub const MGMT_SLOTS: u8 = 8;
/// Place d'un tampon : page WD puis trame.
const SLOT_BYTES: usize = 0x800;
/// `RTW89_PCI_TXWD_PAGE_SIZE`.
const WD_PAGE: usize = 128;
/// Plus longue trame émise : le reste du tampon.
pub const FRAME_MAX: usize = SLOT_BYTES - WD_PAGE;
/// Octets de mémoire DMA des tampons d'émission, comptés dans
/// [`pci::DMA_BYTES`].
pub const DMA_BYTES: usize = (DATA_SLOTS as usize + MGMT_SLOTS as usize) * SLOT_BYTES;

/// `sizeof(struct rtw89_txwd_body)` + `sizeof(struct rtw89_txwd_info)`.
const WD_BYTES: usize = 48;
/// WD, `rtw89_pci_tx_wp_info` (8 octets), `rtw89_pci_tx_addr_info_32`
/// (8 octets) : la longueur que donne le descripteur de l'anneau.
const WD_LEN: usize = WD_BYTES + 16;
/// `RTW89_PCI_TXWP_VALID`.
const TXWP_VALID: u16 = 1 << 15;
/// `RTW89_PCI_ADDR_MSDU_LS | RTW89_PCI_ADDR_NUM(1)`.
const ADDR_OPTION: u16 = 1 << 15 | 1;
/// `RTW89_PCI_TXBD_OPT_LS`.
const TXBD_LS: u16 = 1 << 14;

/// Champs du descripteur WD (`txrx.h`).
const BODY0_WD_INFO_EN: u32 = 1 << 22;
const BODY0_WD_PAGE: u32 = 1 << 7;
const BODY2_TID_INDICATE: u32 = 1 << 23;
const BODY3_BK: u32 = 1 << 13;
const INFO0_USE_RATE: u32 = 1 << 30;
const INFO0_DISDATAFB: u32 = 1 << 10;
const INFO2_SEC_HW_ENC: u32 = 1 << 8;
const INFO4_HW_RTS_EN: u32 = 1 << 31;
const INFO4_RTS_EN: u32 = 1 << 27;
/// `RTW89_MGMT_HW_SSN_SEL`, `RTW89_MGMT_HW_SEQ_MODE`.
const MGMT_HW_SSN_SEL: u32 = 1;
const MGMT_HW_SEQ_MODE: u32 = 1;

/// Files (`enum rtw89_tx_qsel`).
const QSEL_BE_0: u8 = 0x00;
const QSEL_B0_MGMT: u8 = 0x12;
/// Canaux DMA (`enum rtw89_tx_channel`).
const TXCH_ACH0: u8 = 0;
const TXCH_CH8: u8 = 8;
/// `R_AX_ACH0_TXBD_IDX`, `R_AX_CH8_TXBD_IDX` (pci.h).
const ACH0_IDX: u32 = 0x1058;
const CH8_IDX: u32 = 0x1078;
/// L'anneau CH8 est le cinquième (ACH0-3, CH8…, voir [`pci`]).
const CH8_RING: usize = TX_RINGS + 4 * RING_BYTES;
/// Les tampons de CH8 suivent ceux d'ACH0.
const CH8_BUFFERS: usize = TX_BUFFERS + DATA_SLOTS as usize * SLOT_BYTES;
/// `RTW89_HW_RATE_CCK1`, `RTW89_HW_RATE_OFDM6`.
const RATE_CCK1: u32 = 0x0;
const RATE_OFDM6: u32 = 0x4;

/// Mot de tête d'un tampon reçu (`rtw89_pci_rxbd_info`).
const RXBD_INFO: usize = 4;
const RXBD_FS: u32 = 1 << 15;
const RXBD_LS: u32 = 1 << 14;
const RXBD_WRITE_SIZE: u32 = 0x3FFF;
/// Un rapport de libération (`struct rtw89_pci_rpp_fmt`).
const RPP_BYTES: usize = 4;
/// `RTW89_TX_DONE`.
const TX_DONE: u32 = 0;

/// Ce qu'est la trame à émettre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Trame de gestion : anneau CH8, débit fixe le plus bas de la bande,
    /// numéro de séquence mis par la carte.
    Mgmt,
    /// Trame de données de la classe `tid` (802.1D) : anneau ACH0, débit
    /// choisi par le micrologiciel. Seuls 0 et 3 (`BE`) y vont.
    Data {
        /// Classe de trafic.
        tid: u8,
    },
}

/// Chiffrement d'une clé (`enum rtw89_sec_key_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cipher {
    /// WEP 40 bits.
    Wep40 = 1,
    /// WEP 104 bits.
    Wep104 = 2,
    /// TKIP.
    Tkip = 3,
    /// CCMP 128 bits (WPA2).
    Ccmp128 = 6,
    /// CCMP 256 bits.
    Ccmp256 = 7,
    /// GCMP 128 bits.
    Gcmp128 = 8,
    /// GCMP 256 bits.
    Gcmp256 = 9,
}

/// La clé de la table de sécurité de la carte qui chiffre la trame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Security {
    /// Entrée de la table (`sec_cam_idx`).
    pub cam_idx: u8,
    /// Chiffrement de la clé.
    pub cipher: Cipher,
}

/// Ce que disent les rapports de libération lus.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Released {
    /// Trames acquittées (`RTW89_TX_DONE`).
    pub acked: u16,
    /// Trames perdues : essais épuisés, durée de vie, macid écarté.
    pub failed: u16,
}

/// Un anneau d'émission et ses tampons.
#[derive(Debug)]
struct Ring {
    /// Canal DMA.
    channel: u8,
    /// `R_AX_*_TXBD_IDX`.
    idx: u32,
    /// Place de l'anneau de descripteurs dans la mémoire DMA.
    ring: usize,
    /// Place du premier tampon.
    buffers: usize,
    /// Nombre de tampons.
    slots: u8,
    /// Index du prochain descripteur (`bd_ring->wp`).
    write: u16,
    /// Tampons posés que la carte n'a pas rendus, un bit chacun.
    busy: u32,
}

impl Ring {
    const fn new(channel: u8, idx: u32, ring: usize, buffers: usize, slots: u8) -> Self {
        Self {
            channel,
            idx,
            ring,
            buffers,
            slots,
            write: 0,
            busy: 0,
        }
    }

    /// Pose la trame et son descripteur WD dans un tampon libre, puis
    /// pousse l'index d'écriture (`rtw89_pci_txwd_submit`,
    /// `rtw89_pci_txbd_submit`, `__rtw89_pci_tx_kick_off`).
    fn submit<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        wd: &[u8; WD_BYTES],
        frame: &[u8],
    ) -> Result<(), Error> {
        let slot = (0..self.slots)
            .find(|slot| self.busy & bit(*slot) == 0)
            .ok_or(Error::Timeout)?;
        let page = usize::from(slot)
            .checked_mul(SLOT_BYTES)
            .and_then(|at| at.checked_add(self.buffers))
            .ok_or(Error::Corrupt)?;
        let data = page.checked_add(WD_PAGE).ok_or(Error::Corrupt)?;
        let len = u16::try_from(frame.len()).map_err(|_| Error::Unsupported)?;

        let mut page_bytes = [0u8; WD_LEN];
        page_bytes[..WD_BYTES].copy_from_slice(wd);
        // rtw89_pci_tx_wp_info : seq0 = numéro du tampon, valide.
        page_bytes[WD_BYTES..WD_BYTES + 2]
            .copy_from_slice(&(u16::from(slot) | TXWP_VALID).to_le_bytes());
        // rtw89_pci_fill_txaddr_info : une adresse, sous 4 Gio.
        page_bytes[WD_BYTES + 8..WD_BYTES + 10].copy_from_slice(&len.to_le_bytes());
        page_bytes[WD_BYTES + 10..WD_BYTES + 12].copy_from_slice(&ADDR_OPTION.to_le_bytes());
        page_bytes[WD_BYTES + 12..].copy_from_slice(&pci::bus(dev, data)?.to_le_bytes());

        let mut bd = [0u8; 8];
        bd[..2].copy_from_slice(&u16::try_from(WD_LEN).unwrap_or(0).to_le_bytes());
        bd[2..4].copy_from_slice(&TXBD_LS.to_le_bytes());
        bd[4..].copy_from_slice(&pci::bus(dev, page)?.to_le_bytes());
        let descriptor = usize::from(self.write)
            .checked_mul(8)
            .and_then(|at| at.checked_add(self.ring))
            .ok_or(Error::Corrupt)?;

        pci::store(dev, data, frame)?;
        pci::store(dev, page, &page_bytes)?;
        pci::store(dev, descriptor, &bd)?;
        self.busy |= bit(slot);
        self.write = self.write.wrapping_add(1) % TX_DESCRIPTORS;
        dev.write16(self.idx, self.write);
        Ok(())
    }

    /// Rend le tampon `seq` (`rtw89_pci_release_txwd_skb`) ; faux s'il
    /// n'était pas posé.
    fn release(&mut self, seq: u16) -> bool {
        let Ok(slot) = u8::try_from(seq) else {
            return false;
        };
        if slot >= self.slots || self.busy & bit(slot) == 0 {
            return false;
        }
        self.busy &= !bit(slot);
        true
    }

    const fn in_flight(&self) -> u8 {
        // Au plus 32 bits levés : tient dans un octet.
        self.busy.count_ones().to_le_bytes()[0]
    }
}

const fn bit(slot: u8) -> u32 {
    match 1u32.checked_shl(slot as u32) {
        Some(bit) => bit,
        None => 0,
    }
}

/// L'émission vue du pilote : les anneaux ACH0 et CH8 et leurs tampons.
#[derive(Debug)]
pub struct Transmitter {
    band: Band,
    macid: u8,
    /// ACH0 puis CH8.
    rings: [Ring; 2],
}

impl Transmitter {
    /// Anneaux vides, juste remis à zéro par [`pci::pre_init`] ; `band`
    /// est la bande du canal courant, `macid` l'entrée de la station
    /// (`rtwvif_link->mac_id`, 0 pour le port 0).
    #[must_use]
    pub const fn new(band: Band, macid: u8) -> Self {
        Self {
            band,
            macid,
            rings: [
                Ring::new(TXCH_ACH0, ACH0_IDX, TX_RINGS, TX_BUFFERS, DATA_SLOTS),
                Ring::new(TXCH_CH8, CH8_IDX, CH8_RING, CH8_BUFFERS, MGMT_SLOTS),
            ],
        }
    }

    /// Change de bande, après un changement de canal.
    pub const fn set_band(&mut self, band: Band) {
        self.band = band;
    }

    /// Tampons posés pas encore rendus : (ACH0, CH8).
    #[must_use]
    pub const fn in_flight(&self) -> (u8, u8) {
        (self.rings[0].in_flight(), self.rings[1].in_flight())
    }

    /// Émet `frame`, trame 802.11 complète sans somme de contrôle
    /// (`rtw89_core_tx_write` puis `rtw89_pci_tx_write` et la poussée de
    /// l'index). Avec `security`, la carte chiffre la trame avec la clé
    /// désignée : l'en-tête CCMP doit déjà être dans la trame (la puce ne
    /// le met pas, `hw_sec_hdr` faux), la carte ajoute le MIC.
    ///
    /// # Errors
    ///
    /// [`Error::Corrupt`] pour une trame de moins de 24 octets ;
    /// [`Error::Unsupported`] pour une trame trop longue
    /// ([`FRAME_MAX`]), d'un autre type que `kind`, une classe hors de
    /// `BE`, une trame de gestion à chiffrer, ou un macid hors de la
    /// table ; [`Error::Timeout`] si tous les tampons de l'anneau attendent
    /// leur rapport de libération. Rien n'est écrit alors.
    pub fn send<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        frame: &[u8],
        kind: Kind,
        security: Option<Security>,
    ) -> Result<(), Error> {
        let wd = self.descriptor(frame, kind, security)?;
        let ring = match kind {
            Kind::Mgmt => &mut self.rings[1],
            Kind::Data { .. } => &mut self.rings[0],
        };
        ring.submit(dev, &wd, frame)
    }

    /// Le plus bas débit de la bande (`rtw89_core_get_mgmt_rate`, sans
    /// débits de base connus).
    const fn lowest_rate(&self) -> u32 {
        match self.band {
            Band::Band2G => RATE_CCK1,
            Band::Band5G => RATE_OFDM6,
        }
    }

    /// Le descripteur WD de la trame (`rtw89_core_tx_update_desc_info`
    /// puis `rtw89_core_fill_txdesc`).
    fn descriptor(
        &self,
        frame: &[u8],
        kind: Kind,
        security: Option<Security>,
    ) -> Result<[u8; WD_BYTES], Error> {
        let header: &[u8; 24] = frame
            .get(..24)
            .and_then(|header| header.try_into().ok())
            .ok_or(Error::Corrupt)?;
        if frame.len() > FRAME_MAX || self.macid > 0x7F {
            return Err(Error::Unsupported);
        }
        let fc = u16::from_le_bytes([header[0], header[1]]);
        let seq = u32::from(u16::from_le_bytes([header[22], header[23]]) >> 4);
        let is_bmc = header[4] & 1 != 0;
        let size = u32::try_from(frame.len()).map_err(|_| Error::Unsupported)?;

        let mut body0 = BODY0_WD_INFO_EN | BODY0_WD_PAGE;
        let mut body2 = u32::from(self.macid) << 24 | size;
        let mut body3 = seq & 0xFFF;
        let mut info0 = 0;
        let mut info1 = 0;
        let mut info2 = 0;
        match kind {
            Kind::Mgmt => {
                if fc & 0xC != 0 || security.is_some() {
                    return Err(Error::Unsupported);
                }
                body0 |= u32::from(TXCH_CH8) << 16 | MGMT_HW_SSN_SEL << 2 | MGMT_HW_SEQ_MODE;
                body2 |= u32::from(QSEL_B0_MGMT) << 17;
                info0 = INFO0_USE_RATE | self.lowest_rate() << 16 | INFO0_DISDATAFB;
            }
            Kind::Data { tid } => {
                if fc & 0xC != 0x8 {
                    return Err(Error::Unsupported);
                }
                // rtw89_core_get_qsel : 0 et 3 vont en BE_0, donc ACH0 ;
                // rtw89_core_get_tid_indicate : 3 est indiqué.
                let indicate = match tid {
                    0 => 0,
                    3 => BODY2_TID_INDICATE,
                    _ => return Err(Error::Unsupported),
                };
                let hdr_len = header_len(fc);
                body0 |=
                    u32::from(TXCH_ACH0) << 16 | u32::try_from(hdr_len >> 1).unwrap_or(0) << 11;
                body2 |= indicate | u32::from(QSEL_BE_0) << 17;
                info1 = self.lowest_rate() << 16;
                if let Some(key) = security {
                    info2 = (key.cipher as u32) << 9 | INFO2_SEC_HW_ENC | u32::from(key.cam_idx);
                }
                let llc = hdr_len
                    .checked_add(if fc & 0x4000 != 0 { 8 } else { 0 })
                    .and_then(|at| frame.get(at..at.checked_add(8)?));
                if llc == Some(&[0xAA, 0xAA, 3, 0, 0, 0, 0x88, 0x8E][..]) {
                    body3 |= BODY3_BK;
                }
            }
        }
        let info4 = INFO4_HW_RTS_EN | if is_bmc { 0 } else { INFO4_RTS_EN };

        // Corps 0-5 puis informations 0-5 ; les mots que
        // rtw89_core_fill_txdesc n'écrit pas restent nuls.
        let words = [
            body0, 0, body2, body3, 0, 0, info0, info1, info2, 0, info4, 0,
        ];
        let mut wd = [0u8; WD_BYTES];
        for (place, word) in wd.chunks_exact_mut(4).zip(words) {
            place.copy_from_slice(&word.to_le_bytes());
        }
        Ok(wd)
    }

    /// Lit un tampon de la file RPQ, tel que [`pci::Receiver::take`] le
    /// donne, et rend les tampons qu'il libère
    /// (`rtw89_pci_release_tx_skbs`, `rtw89_pci_release_rpp`). Un rapport
    /// d'un anneau sans tampons ou d'un tampon libre est ignoré, comme
    /// Linux qui l'avertit.
    ///
    /// # Errors
    ///
    /// [`Error::Corrupt`] si le tampon n'est pas un paquet entier ou si ses
    /// longueurs en sortent.
    pub fn reclaim(&mut self, buffer: &[u8]) -> Result<Released, Error> {
        let info = word(buffer, 0)?;
        if info & (RXBD_FS | RXBD_LS) != RXBD_FS | RXBD_LS {
            return Err(Error::Corrupt);
        }
        let end = usize::try_from(info & RXBD_WRITE_SIZE).map_err(|_| Error::Corrupt)?;
        if end > buffer.len() {
            return Err(Error::Corrupt);
        }
        // rtw89_core_query_rxdesc : descripteur court ou long, après les
        // informations du pilote.
        let dword0 = word(buffer, RXBD_INFO)?;
        let drv_info = usize::try_from(dword0 >> 28 & 0x7).map_err(|_| Error::Corrupt)?;
        let rxd = if dword0 & 1 << 31 != 0 { 32 } else { 16 };
        let mut at = drv_info
            .checked_mul(8)
            .and_then(|drv| drv.checked_add(RXBD_INFO))
            .and_then(|at| at.checked_add(rxd))
            .ok_or(Error::Corrupt)?;
        let mut released = Released::default();
        while let Some(next) = at.checked_add(RPP_BYTES).filter(|next| *next <= end) {
            let rpp = word(buffer, at)?;
            at = next;
            // rtw89_pci_parse_rpp.
            let seq = u16::try_from(rpp >> 16 & 0x7FFF).map_err(|_| Error::Corrupt)?;
            let status = rpp >> 13 & 0x7;
            let qsel = u8::try_from(rpp >> 8 & 0x1F).map_err(|_| Error::Corrupt)?;
            let channel = ch_dma(qsel);
            let Some(ring) = self.rings.iter_mut().find(|ring| ring.channel == channel) else {
                continue;
            };
            if !ring.release(seq) {
                continue;
            }
            if status == TX_DONE {
                released.acked = released.acked.saturating_add(1);
            } else {
                released.failed = released.failed.saturating_add(1);
            }
        }
        Ok(released)
    }
}

/// Longueur de l'en-tête 802.11 d'une trame de données
/// (`ieee80211_hdrlen`) : 24 octets, 30 à quatre adresses, plus le
/// contrôle QoS et, s'il y a l'ordre, le contrôle HT.
#[must_use]
pub(crate) const fn header_len(fc: u16) -> usize {
    let a4 = fc & 0x0300 == 0x0300;
    let qos = fc & 0x0080 != 0;
    let order = fc & 0x8000 != 0;
    match (a4, qos, order) {
        (false, false, _) => 24,
        (true, false, _) => 30,
        (false, true, false) => 26,
        (false, true, true) => 30,
        (true, true, false) => 32,
        (true, true, true) => 36,
    }
}

/// Canal DMA d'une file (`rtw89_core_get_ch_dma`) ; une file inconnue va,
/// comme dans Linux, sur ACH0.
const fn ch_dma(qsel: u8) -> u8 {
    match qsel {
        0x01 | 0x05 | 0x09 | 0x0D => 1,
        0x02 | 0x06 | 0x0A | 0x0E => 2,
        0x03 | 0x07 | 0x0B | 0x0F => 3,
        0x12 => 8,
        0x11 => 9,
        0x1A => 10,
        0x19 => 11,
        _ => 0,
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
