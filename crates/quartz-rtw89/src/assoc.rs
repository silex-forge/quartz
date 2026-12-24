// SPDX-License-Identifier: BSD-3-Clause
// Portage de rtw89_mac_vif_init, rtw89_mac_dmac_tbl_init,
// rtw89_mac_cmac_tbl_init et rtw89_mac_bf_disassoc (mac.c),
// rtw89_fw_h2c_default_cmac_tbl, rtw89_fw_h2c_assoc_cmac_tbl,
// rtw89_fw_h2c_join_info, rtw89_fw_h2c_cam et rtw89_fw_h2c_ra (fw.c),
// rtw89_cam_fill_addr_cam_info, rtw89_cam_fill_bssid_cam_info,
// rtw89_cam_sec_key_add, rtw89_cam_send_sec_key_cmd et
// rtw89_cam_attach_sec_cam / detach (cam.c), rtw89_core_sta_link_assoc et
// rtw89_core_sta_link_disconnect (core.c), rtw89_phy_ra_sta_update et
// rtw89_phy_ra_assoc (phy.c), rtw89_ops_link_info_changed,
// rtw89_ops_vif_cfg_changed et rtw89_ops_set_key (mac80211.c), sous
// « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Rejoindre un BSS comme station, puis chiffrer en CCMP par la carte.
//!
//! Ce module ne fait que le côté micrologiciel et MAC : tables d'adresses
//! et de BSSID, tables CMAC du macid 0, `join_info`, adaptation de débit,
//! port 0 en INFRA, table des clés. Les trames (authentification,
//! association, EAPOL) et leur émission sont ailleurs.
//!
//! L'ordre est celui de Linux pour une station (macid 0, port 0,
//! bande 0) :
//! 1. [`Link::open_station`] : `rtw89_mac_vif_init` à la création du rôle ;
//! 2. [`Link::join`] : `BSS_CHANGED_BSSID` avant l'authentification ;
//! 3. [`Link::associated`] : `BSS_CHANGED_ASSOC`, après la réponse
//!    d'association ;
//! 4. [`Link::install_pairwise`] puis [`Link::install_group`] : les
//!    `SET_KEY` de mac80211 après la poignée de main en quatre temps ;
//! 5. [`Link::leave`] : clés, déconnexion, BSSID remis à zéro.
//!
//! La RTL8851B chiffre et déchiffre CCMP-128 elle-même, mais
//! (`hw_sec_hdr` faux) l'en-tête CCMP de 8 octets, numéro de paquet
//! compris, est écrit par l'hôte dans la trame, et (`hw_mgmt_tx_encrypt`
//! faux) les trames de gestion protégées sont chiffrées par l'hôte.

use core::fmt;

use quartz_80211::discreet::Masked;

use crate::channel::Band;
use crate::h2c;
use crate::io::clear32;
use crate::port::{self, NetType};
use crate::station::{self, Buffer, Link};
use crate::{Dma, Error, Host};

/// Capacités HT d'une station 1x1 en 20 MHz : `rtw89_init_ht_cap` pour
/// un flux (LDPC, SGI 20, STBC en émission et sur un flux en réception,
/// A-MSDU de 7935 octets, DSSS/CCK 40, A-MPDU de 64 Kio sans densité,
/// MCS 0-7 et 32, 150 Mbit/s), que mac80211 réduit à 20 MHz (sans
/// `SUP_WIDTH_20_40` ni `SGI_40`) avec le SMPS désactivé
/// (`ieee80211_add_ht_ie`). Donné à [`quartz_80211::wlan::assoc_request`].
pub const HT_CAP: [u8; 28] = [
    45, 26, // élément 45, 26 octets
    0xAD, 0x19, // capacités 0x19AD
    0x03, // facteur A-MPDU 3 (64 Kio), densité 0
    0xFF, 0, 0, 0, 0x01, 0, 0, 0, 0, 0, // masque MCS en réception
    150, 0, // 150 Mbit/s au plus
    0x01, 0, 0, 0, // MCS d'émission définis
    0, 0, // capacités étendues
    0, 0, 0, 0, // formation de faisceau
    0, // sélection d'antenne
];

/// Le macid de la station, le seul de ce pilote.
pub const MACID: u8 = 0;
/// `RTW89_SEC_KEY_TYPE_CCMP128`, à mettre dans `SEC_TYPE` du descripteur
/// d'émission.
pub const SEC_TYPE_CCMP128: u8 = 6;

/// `R_AX_FILTER_MODEL_ADDR` : adresse de l'accès indirect.
const FILTER_MODEL_ADDR: u32 = 0x0C04;
/// `R_AX_INDIR_ACCESS_ENTRY` : fenêtre de l'accès indirect.
const INDIR_ACCESS_ENTRY: u32 = 0x40000;
/// `DMAC_TBL_BASE_ADDR`.
const DMAC_TBL_BASE_ADDR: u32 = 0x1880_0000;
/// `CMAC_TBL_BASE_ADDR`.
const CMAC_TBL_BASE_ADDR: u32 = 0x1884_0000;
/// Ce que `rtw89_mac_cmac_tbl_init` écrit dans la fenêtre.
const CMAC_TBL_INIT: [u32; 8] = [0x4, 0x400A_0004, 0, 0, 0, 0xE43_000B, 0, 0xB_8109];
/// `R_AX_BFMEE_RESP_OPTION`, `B_AX_BFMEE_{HT,VHT,HE}_NDPA_EN`.
const BFMEE_RESP_OPTION: u32 = 0xCD80;
const BFMEE_NDPA_EN: u32 = 0b111;

/// `H2C_CMC_TBL_LEN` : mot de contrôle, 8 mots de valeurs, 8 de masques.
const CMC_TBL_LEN: usize = 68;
/// `H2C_SEC_CAM_LEN`.
const SEC_CAM_CMD_LEN: usize = 24;
/// `RTW89_SEC_CAM_LEN` : longueur d'une entrée de la table des clés.
const SEC_CAM_LEN: u32 = 20;
/// `chip->scam_num` de la RTL8851B.
const SEC_CAM_NUM: u32 = 128;
/// `RTW89_SEC_CAM_IN_ADDR_CAM`.
const SLOTS: usize = 7;
/// `RTW89_ADDR_CAM_SEC_NORMAL` : 0–1 paires, 2–4 groupes, 5–6 BIP.
const SEC_ENT_MODE_NORMAL: u32 = 2;
/// `RTW89_WIFI_ROLE_STATION`.
const WIFI_ROLE_STATION: u32 = 1;

/// `RTW89_RA_MODE_CCK`, `_OFDM`, `_HT`.
const RA_MODE_CCK: u32 = 1 << 0;
const RA_MODE_OFDM: u32 = 1 << 1;
const RA_MODE_HT: u32 = 1 << 2;
/// `RA_MASK_*` (phy.h).
const RA_MASK_CCK_RATES: u64 = 0xF;
const RA_MASK_OFDM_RATES: u64 = 0xFF0;
const RA_MASK_SUBCCK_RATES: u64 = 0x5;
const RA_MASK_SUBOFDM_RATES: u64 = 0x10;
const RA_MASK_HT_1SS_RATES: u64 = 0xF_F000;

/// Le BSS à rejoindre, tel que la balise ou la réponse de sonde le
/// décrit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Bss {
    /// Adresse du point d'accès.
    pub bssid: [u8; 6],
    /// Bande du canal, que l'appelant a déjà réglé
    /// ([`crate::channel::set_channel`]).
    pub band: Band,
    /// Intervalle des balises, en TU.
    pub beacon_int: u16,
    /// Période DTIM.
    pub dtim_period: u8,
}

impl fmt::Debug for Bss {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bss")
            .field("bssid", &Masked::of(self.bssid))
            .field("band", &self.band)
            .field("beacon_int", &self.beacon_int)
            .field("dtim_period", &self.dtim_period)
            .finish()
    }
}

/// Les capacités HT du point d'accès, déjà croisées avec les nôtres (ce
/// que mac80211 met dans `link_sta->ht_cap`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ht {
    /// `rx_mask[0]` : MCS 0 à 7 qu'il reçoit.
    pub mcs: u8,
    /// `IEEE80211_HT_CAP_SGI_20`.
    pub sgi20: bool,
    /// `IEEE80211_HT_CAP_LDPC_CODING`.
    pub ldpc: bool,
    /// `IEEE80211_HT_CAP_RX_STBC` non nul.
    pub rx_stbc: bool,
}

/// Le point d'accès, vu de la réponse d'association.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    /// Identifiant d'association donné par le point d'accès (12 bits).
    pub aid: u16,
    /// Débits de base et étendus qu'il accepte, en bits dans l'ordre de
    /// `rtw89_bitrates` : sur 2,4 GHz 1, 2, 5,5, 11, 6, 9, 12, 18, 24,
    /// 36, 48 et 54 Mbit/s (bits 0 à 11) ; sur 5 GHz les huit débits OFDM
    /// de 6 à 54 Mbit/s (bits 0 à 7).
    pub rates: u16,
    /// Ses capacités HT, s'il est HT et que nous l'annonçons aussi.
    pub ht: Option<Ht>,
    /// Signal moyen reçu de lui, en unités du rapport PPDU
    /// (2 × (dBm + 110)), 0 s'il est inconnu (`avg_rssi`).
    pub rssi: u8,
}

/// Ce que le descripteur d'émission d'une trame chiffrée par la carte
/// doit porter (`rtw89_core_tx_update_sec_key`) : `SEC_CAM_IDX` (bits
/// 7:0), `SEC_HW_ENC` (bit 8) et `SEC_TYPE` (bits 12:9) du mot 2 de
/// `txwd_info`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxKey {
    /// Entrée de la table des clés (`hw_key_idx`).
    pub sec_cam_idx: u8,
    /// [`SEC_TYPE_CCMP128`].
    pub sec_type: u8,
    /// Identifiant de clé à écrire dans l'en-tête CCMP (0 pour la clé de
    /// paire).
    pub key_id: u8,
}

/// Une entrée de clé de la table d'adresses (`sec_ent`,
/// `sec_ent_keyid`, et son bit de `sec_cam_map`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Slot {
    valid: bool,
    key_id: u8,
    cam: u8,
}

/// L'état d'un lien avec un BSS : ce que Linux garde dans
/// `rtw89_vif_link` et ses tables d'adresses et de clés.
#[derive(Clone, PartialEq, Eq)]
pub struct Session {
    mac: [u8; 6],
    bss: Bss,
    net_type: NetType,
    aid: u16,
    slots: [Slot; SLOTS],
    /// `cam_info->sec_cam_map`.
    used: u128,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("mac", &Masked::of(self.mac))
            .field("bss", &self.bss)
            .field("net_type", &self.net_type)
            .field("aid", &self.aid)
            .field("slots", &self.slots)
            .field("used", &self.used)
            .finish()
    }
}

impl Session {
    fn new(mac: [u8; 6], bss: Bss) -> Self {
        Self {
            mac,
            bss,
            net_type: NetType::NoLink,
            aid: 0,
            slots: [Slot::default(); SLOTS],
            used: 0,
        }
    }

    /// Le BSS de ce lien.
    #[must_use]
    pub const fn bss(&self) -> &Bss {
        &self.bss
    }

    /// La table d'adresses de ce lien (`rtw89_fw_h2c_cam`).
    fn addr_cam(&self) -> [u8; 60] {
        addr_cam(
            &self.mac,
            &self.bss.bssid,
            self.net_type,
            self.aid,
            &self.slots,
        )
    }

    /// La première entrée libre de la table des clés
    /// (`rtw89_cam_get_avail_sec_cam`, clé de 128 bits).
    fn free_sec_cam(&self) -> Option<u8> {
        let index = (!self.used).trailing_zeros();
        if index >= SEC_CAM_NUM {
            return None;
        }
        u8::try_from(index).ok()
    }
}

/// `le32_encode_bits` : `value` dans le champ `mask`.
const fn bits(value: u32, mask: u32) -> u32 {
    match value.checked_shl(mask.trailing_zeros()) {
        Some(shifted) => shifted & mask,
        None => 0,
    }
}

/// Le bit de l'entrée `cam` de la table des clés.
fn bit(cam: u8) -> u128 {
    1u128.checked_shl(u32::from(cam)).unwrap_or(0)
}

/// Mots de 32 bits en octets, petit-boutiste.
fn to_bytes<const W: usize, const B: usize>(words: [u32; W]) -> [u8; B] {
    let mut out = [0u8; B];
    for (chunk, word) in out.chunks_exact_mut(4).zip(words) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// `rtw89_cam_addr_hash` depuis l'octet 0.
fn hash(address: &[u8; 6]) -> u32 {
    u32::from(address.iter().fold(0, |hash, byte| hash ^ byte))
}

/// La table d'adresses d'une station (`struct rtw89_h2c_addr_cam_v0`,
/// `rtw89_cam_fill_addr_cam_info` et `rtw89_cam_fill_bssid_cam_info`) :
/// entrée 0 de `ADDR_CAM_ENT_SIZE`, sans masque, adresse propre `mac`,
/// adresse visée et BSSID `bssid`, macid 0, port 0, AID en INFRA, mode
/// des clés `RTW89_ADDR_CAM_SEC_NORMAL` et ses sept entrées de clés.
fn addr_cam(
    mac: &[u8; 6],
    bssid: &[u8; 6],
    net_type: NetType,
    aid: u16,
    slots: &[Slot; SLOTS],
) -> [u8; 60] {
    let [s0, s1, s2, s3, s4, s5] = mac.map(u32::from);
    let [t0, t1, t2, t3, t4, t5] = bssid.map(u32::from);
    let mut words = [0u32; 15];
    // w1 : index 0, décalage 0, ADDR_CAM_ENT_SIZE.
    words[1] = 0x40 << 16;
    words[2] = 1 | bits(net_type as u32, 0b110) | hash(mac) << 16 | hash(bssid) << 24;
    words[4] = s0 | s1 << 8 | s2 << 16 | s3 << 24;
    words[5] = s4 | s5 << 8 | t0 << 16 | t1 << 24;
    words[6] = t2 | t3 << 8 | t4 << 16 | t5 << 24;
    let mut w9 = SEC_ENT_MODE_NORMAL << 16;
    if net_type == NetType::Infra {
        w9 |= u32::from(aid) & 0xFFF;
    }
    let mut valid = 0u32;
    let mut entries = [0u32; SLOTS];
    for (index, (slot, entry)) in slots.iter().zip(entries.iter_mut()).enumerate() {
        let shift = u32::try_from(index).unwrap_or(0);
        w9 |= bits(
            u32::from(slot.key_id),
            0b11 << 18_u32.saturating_add(shift.saturating_mul(2)),
        );
        valid |= u32::from(slot.valid) << shift;
        *entry = u32::from(slot.cam);
    }
    words[9] = w9;
    let [e0, e1, e2, e3, e4, e5, e6] = entries;
    words[10] = valid | e0 << 8 | e1 << 16 | e2 << 24;
    words[11] = e3 | e4 << 8 | e5 << 16 | e6 << 24;
    // w12 : entrée BSSID 0, BSSID_CAM_ENT_SIZE.
    words[12] = 0x08 << 16;
    // w13 : valide, les six octets comparés (RTW89_BSSID_MATCH_ALL).
    words[13] = 1 | 0x3F << 2 | t0 << 16 | t1 << 24;
    words[14] = t2 | t3 << 8 | t4 << 16 | t5 << 24;
    to_bytes(words)
}

/// Une table CMAC à écrire (`SET_CTRL_INFO_*`, `SET_CMC_TBL_*`) : chaque
/// champ posé met sa valeur dans le mot `1 + w` et son masque dans le mot
/// `9 + w`.
struct CmacTable([u32; 17]);

impl CmacTable {
    /// Macid `macid`, opération d'écriture.
    fn new(macid: u8) -> Self {
        let mut words = [0u32; 17];
        words[0] = bits(u32::from(macid), 0x7F) | 1 << 7;
        Self(words)
    }

    /// Le champ `mask` du mot de valeurs `w` (1 à 8) vaut `value`.
    fn set(&mut self, w: usize, mask: u32, value: u32) {
        if let Some(word) = self.0.get_mut(w) {
            *word = *word & !mask | bits(value, mask);
        }
        if let Some(word) = w.checked_add(8).and_then(|m| self.0.get_mut(m)) {
            *word |= mask;
        }
    }

    fn bytes(self) -> [u8; CMC_TBL_LEN] {
        to_bytes(self.0)
    }
}

/// `rtw89_fw_h2c_default_cmac_tbl` pour la RTL8851B
/// (`H2C_FUNC_MAC_CCTLINFO_UD`, une voie RF, PCIe sans rapport
/// d'émission).
#[must_use]
pub fn default_cmac_tbl(macid: u8) -> [u8; CMC_TBL_LEN] {
    let mut t = CmacTable::new(macid);
    t.set(5, 0b111 << 9, 0); // TXPWR_MODE
    // __rtw89_fw_h2c_set_tx_path : RF_A seule.
    t.set(6, 0xF << 16, 1); // NTX_PATH_EN
    t.set(6, 0b11 << 20, 0); // PATH_MAP_A
    t.set(6, 0b11 << 22, 0); // PATH_MAP_B
    t.set(6, 0b11 << 24, 0); // PATH_MAP_C
    t.set(6, 0b11 << 26, 0); // PATH_MAP_D
    for bit in 28..32 {
        t.set(6, 1 << bit, 0); // ANTSEL_A à D
    }
    t.set(1, 1 << 21, 0); // MGQ_RPT_EN (hci.tx_rpt_enabled faux en PCIe)
    t.set(7, 0b11 << 18, 0); // DOPPLER_CTRL
    t.set(7, 0xF << 24, 0); // TXPWR_TOLERENCE
    t.bytes()
}

/// `rtw89_fw_h2c_assoc_cmac_tbl` d'une station sans HE ni P2P : replis
/// coupés, débit RTS le plus bas (CCK 1 M sur 2,4 GHz, OFDM 6 M sur
/// 5 GHz), sens montant, port 0, pas de remplissage HE.
#[must_use]
pub fn assoc_cmac_tbl(macid: u8, band: Band) -> [u8; CMC_TBL_LEN] {
    let lowest_rate = match band {
        Band::Band2G => 0x0, // RTW89_HW_RATE_CCK1
        Band::Band5G => 0x4, // RTW89_HW_RATE_OFDM6
    };
    let mut t = CmacTable::new(macid);
    t.set(1, 1 << 25, 1); // DISRTSFB
    t.set(1, 1 << 26, 1); // DISDATAFB
    t.set(2, 0xF << 28, lowest_rate); // RTS_RTY_LOWEST_RATE
    t.set(2, 1 << 11, 0); // RTS_TXCNT_LMT_SEL
    t.set(3, 1 << 6, 0); // DATA_TXCNT_LMT_SEL
    t.set(7, 1 << 17, 1); // ULDL : station
    t.set(5, 0b111, 0); // MULTI_PORT_ID : port 0
    // NOMINAL_PKT_PADDING, 40, 80, 160 : 0 sans HE.
    t.set(7, 0b11 << 20, 0);
    t.set(7, 0b11 << 22, 0);
    t.set(7, 0b11 << 30, 0);
    t.set(8, 0b11 << 28, 0);
    t.set(6, 1 << 13, 0); // BSR_QUEUE_SIZE_FORMAT : pas de HE
    t.bytes()
}

/// Le contenu de `join_info` pour une station connectée
/// (`rtw89_fw_h2c_join_info`, `dis_conn` faux, INFRA, sans déclencheur
/// HE).
#[must_use]
pub fn join_info_connected(macid: u8) -> [u8; 4] {
    (u32::from(macid) | bits(NetType::Infra as u32, 0b11 << 24) | WIFI_ROLE_STATION << 26)
        .to_le_bytes()
}

/// `rtw89_phy_ra_mask_rssi`, `ratr_state` 0.
fn ra_mask_rssi(rssi: u8) -> u64 {
    let rssi = rssi >> 1;
    let level = [30u8, 44, 48, 52, 56, 60, 100]
        .iter()
        .position(|threshold| rssi < threshold.saturating_add(3))
        .unwrap_or(0);
    match level {
        0 => u64::MAX,
        1 => 0xFFFF_FFFF_FFFF_FFF0,
        2 => 0xFFFF_FFFF_FFFF_EFE0,
        3 => 0xFFFF_FFFF_FFFF_CFC0,
        4 => 0xFFFF_FFFF_FFFF_8F80,
        _ => 0xFFFF_FFFF_FFFF_0F00,
    }
}

/// `rtw89_phy_ra_mask_recover`.
const fn ra_mask_recover(mut mask: u64, backup: u64) -> u64 {
    let legacy = RA_MASK_CCK_RATES | RA_MASK_OFDM_RATES;
    if mask & !legacy == 0 {
        mask |= backup & !legacy;
    }
    if mask == 0 {
        mask |= backup & legacy;
    }
    mask
}

/// Le contenu de `rtw89_fw_h2c_ra` (`struct rtw89_h2c_ra`) que
/// `rtw89_phy_ra_assoc` envoie pour un point d'accès HT20 ou ancien, une
/// voie d'émission, sans formation de faisceau ni débit imposé.
#[must_use]
pub fn ra(macid: u8, band: Band, peer: &Peer) -> [u8; 16] {
    let rates = u64::from(peer.rates);
    let mut mode = 0;
    let mut mask = 0u64;
    if let Some(ht) = peer.ht {
        mode |= RA_MODE_HT;
        mask |= u64::from(ht.mcs) << 12;
    }
    match band {
        Band::Band2G => {
            mask |= rates;
            if rates & 0xF != 0 {
                mode |= RA_MODE_CCK;
            }
            if rates & 0xFF0 != 0 {
                mode |= RA_MODE_OFDM;
            }
        }
        Band::Band5G => {
            mask |= rates << 4;
            mode |= RA_MODE_OFDM;
        }
    }
    let backup = mask;
    if mode >= RA_MODE_HT {
        let mut allowed = RA_MASK_HT_1SS_RATES;
        if mode & RA_MODE_OFDM != 0 {
            allowed |= RA_MASK_SUBOFDM_RATES;
        }
        if mode & RA_MODE_CCK != 0 {
            allowed |= RA_MASK_SUBCCK_RATES;
        }
        mask &= allowed;
    } else if mode & RA_MODE_OFDM != 0 {
        mask &= RA_MASK_OFDM_RATES | RA_MASK_SUBCCK_RATES;
    }
    if mode != RA_MODE_CCK {
        mask &= ra_mask_rssi(peer.rssi);
    }
    let mask = ra_mask_recover(mask, backup);
    let level = match peer.rssi >> 1 {
        41.. => 1,
        21..=40 => 2,
        2..=20 => 3,
        _ => 0,
    };
    let ht = peer.ht;
    let w0 = bits(mode, 0x3E)
        | bits(u32::from(macid), 0xFF00)
        | bits(level, 0b11 << 18)
        | 1 << 20 // UPD_ALL
        | u32::from(ht.is_some_and(|ht| ht.sgi20)) << 21
        | u32::from(ht.is_some_and(|ht| ht.ldpc)) << 22
        | u32::from(ht.is_some_and(|ht| ht.rx_stbc)) << 23;
    let [l0, l1, l2, l3, h0, h1, h2, h3] = mask.to_le_bytes();
    let low = u32::from_le_bytes([l0, l1, l2, l3]);
    let high = u32::from_le_bytes([h0, h1, h2, h3]) & 0x7FFF_FFFF;
    to_bytes([w0, low, high, 0])
}

/// La commande d'une clé de 128 bits (`rtw89_cam_get_sec_key_cmd`,
/// `ext_key` faux) : entrée, décalage 0, longueur `RTW89_SEC_CAM_LEN`,
/// type, puis la clé en quatre mots.
#[must_use]
pub fn sec_cam(index: u8, sec_type: u8, key: &[u8; 16]) -> [u8; SEC_CAM_CMD_LEN] {
    let mut out = [0u8; SEC_CAM_CMD_LEN];
    let head = u32::from(index) | SEC_CAM_LEN << 16;
    let kind = u32::from(sec_type) & 0xF;
    for (chunk, word) in out.chunks_exact_mut(4).zip([head, kind]) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    if let Some(tail) = out.get_mut(8..) {
        tail.copy_from_slice(key);
    }
    out
}

impl Link {
    /// Crée le rôle de station comme `rtw89_mac_vif_init` : port 0 sans
    /// lien, tables DMAC et CMAC du macid 0 remises par l'accès indirect
    /// (`rtw89_mac_{d,c}mac_tbl_init`, micrologiciel sans démarrage
    /// sécurisé), macid délié, `role_maintain` (création), `join_info`
    /// (déconnexion), table d'adresses, puis table CMAC par défaut. La
    /// table DMAC par défaut n'existe pas sur la RTL8851B.
    ///
    /// Les codes de retour du micrologiciel ne sont pas lus, comme dans
    /// Linux.
    ///
    /// # Errors
    ///
    /// Celles de [`Link::command`] et de [`port::update`].
    pub fn open_station<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        mac: [u8; 6],
    ) -> Result<(), Error> {
        let ignore = |_: crate::rx::Packet<'_>| {};
        port::update(dev)?;
        tables_init(dev, MACID)?;
        self.send(
            dev,
            (h2c::CAT_MAC, h2c::CL_FW_OFLD, h2c::FUNC_MACID_PAUSE),
            &station::macid_unpause(),
            false,
        )?;
        self.command(
            dev,
            buffer,
            (h2c::CL_MEDIA_RPT, h2c::FUNC_ROLE_MAINTAIN),
            &station::role_maintain(),
            ignore,
        )?;
        self.command(
            dev,
            buffer,
            (h2c::CL_MEDIA_RPT, h2c::FUNC_JOININFO),
            &station::join_info_disconnected(),
            ignore,
        )?;
        let cam = addr_cam(&mac, &[0; 6], NetType::NoLink, 0, &[Slot::default(); SLOTS]);
        self.command(
            dev,
            buffer,
            (h2c::CL_ADDR_CAM, h2c::FUNC_ADDR_CAM),
            &cam,
            ignore,
        )?;
        self.command(
            dev,
            buffer,
            (h2c::CL_FR_EXCHG, h2c::FUNC_CCTLINFO_UD),
            &default_cmac_tbl(MACID),
            ignore,
        )
        .map(drop)
    }

    /// Prépare l'authentification auprès de `bss` : la table d'adresses
    /// et celle des BSSID visent le point d'accès (`BSS_CHANGED_BSSID`,
    /// `rtw89_cam_bssid_changed` puis `rtw89_fw_h2c_cam`). Le canal du
    /// BSS doit déjà être réglé ([`crate::channel::set_channel`]).
    ///
    /// # Errors
    ///
    /// Celles de [`Link::command`].
    pub fn join<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        mac: [u8; 6],
        bss: &Bss,
    ) -> Result<Session, Error> {
        let session = Session::new(mac, *bss);
        self.update_cam(dev, buffer, &session)?;
        Ok(session)
    }

    /// L'association a réussi avec l'identifiant `peer.aid` : ce que fait
    /// `rtw89_core_sta_link_assoc` pour une station (table CMAC
    /// d'association, `join_info` connectée, table d'adresses en INFRA
    /// avec l'AID, adaptation de débit), puis `rtw89_mac_port_update`
    /// (port 0 en INFRA, intervalle des balises et période DTIM du BSS).
    ///
    /// # Errors
    ///
    /// Celles de [`Link::command`] et de [`port::configure`].
    pub fn associated<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        session: &mut Session,
        peer: &Peer,
    ) -> Result<(), Error> {
        let ignore = |_: crate::rx::Packet<'_>| {};
        // rtw89_vif_type_mapping(.., true).
        session.net_type = NetType::Infra;
        session.aid = peer.aid;
        self.command(
            dev,
            buffer,
            (h2c::CL_FR_EXCHG, h2c::FUNC_CCTLINFO_UD),
            &assoc_cmac_tbl(MACID, session.bss.band),
            ignore,
        )?;
        self.command(
            dev,
            buffer,
            (h2c::CL_MEDIA_RPT, h2c::FUNC_JOININFO),
            &join_info_connected(MACID),
            ignore,
        )?;
        self.update_cam(dev, buffer, session)?;
        // rtw89_phy_ra_assoc : sans demande de fin.
        self.send(
            dev,
            (h2c::CAT_OUTSRC, h2c::CL_OUTSRC_RA, h2c::FUNC_RA_MACIDCFG),
            &ra(MACID, session.bss.band, peer),
            false,
        )?;
        // __rtw89_ops_bss_assoc.
        let bss = session.bss;
        port::configure(dev, &port::Config::infra(bss.beacon_int, bss.dtim_period))
    }

    /// Installe la clé de paire CCMP-128 `key` (identifiant 0) :
    /// `rtw89_cam_sec_key_add`, entrée 0 ou 1 de la table d'adresses.
    /// Rend ce que le descripteur d'émission doit porter.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] si les deux entrées de paire ou la table
    /// des clés sont pleines, sans rien envoyer ; celles de
    /// [`Link::command`], la clé alors oubliée.
    pub fn install_pairwise<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        session: &mut Session,
        key: &[u8; 16],
    ) -> Result<TxKey, Error> {
        let sec_cam_idx = self.install(dev, buffer, session, 0, 0..=1, key)?;
        Ok(TxKey {
            sec_cam_idx,
            sec_type: SEC_TYPE_CCMP128,
            key_id: 0,
        })
    }

    /// Installe la clé de groupe CCMP-128 `key` d'identifiant `key_id`
    /// (1 à 3) : entrées 2 à 4 de la table d'adresses. Elle ne sert qu'à
    /// déchiffrer. Rend son entrée de la table des clés.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] pour un autre identifiant, ou si les
    /// entrées de groupe ou la table des clés sont pleines, sans rien
    /// envoyer ; celles de [`Link::command`], la clé alors oubliée.
    pub fn install_group<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        session: &mut Session,
        key_id: u8,
        key: &[u8; 16],
    ) -> Result<u8, Error> {
        if !(1..=3).contains(&key_id) {
            return Err(Error::Unsupported);
        }
        self.install(dev, buffer, session, key_id, 2..=4, key)
    }

    /// Quitte le BSS dans l'ordre de mac80211 et de Linux : chaque clé
    /// retirée (`rtw89_cam_sec_key_del`, table d'adresses mise à jour),
    /// `rtw89_core_sta_link_disconnect` (formation de faisceau coupée,
    /// table CMAC d'association, `join_info` déconnectée, table
    /// d'adresses sans lien), puis le BSSID remis à zéro
    /// (`BSS_CHANGED_BSSID`). Comme dans Linux, le port garde son réglage
    /// jusqu'à la prochaine association.
    ///
    /// # Errors
    ///
    /// Celles de [`Link::command`].
    pub fn leave<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        mut session: Session,
    ) -> Result<(), Error> {
        let ignore = |_: crate::rx::Packet<'_>| {};
        // DISABLE_KEY : la paire, puis le groupe ; seul le bit de
        // validité tombe (__rtw89_cam_detach_sec_cam).
        for index in 0..SLOTS {
            if session.slots.get(index).is_some_and(|slot| slot.valid) {
                if let Some(slot) = session.slots.get_mut(index) {
                    slot.valid = false;
                    session.used &= !bit(slot.cam);
                }
                self.update_cam(dev, buffer, &session)?;
            }
        }
        // rtw89_core_sta_link_disconnect.
        clear32(dev, BFMEE_RESP_OPTION, BFMEE_NDPA_EN)?;
        session.net_type = NetType::NoLink;
        self.command(
            dev,
            buffer,
            (h2c::CL_FR_EXCHG, h2c::FUNC_CCTLINFO_UD),
            &assoc_cmac_tbl(MACID, session.bss.band),
            ignore,
        )?;
        self.command(
            dev,
            buffer,
            (h2c::CL_MEDIA_RPT, h2c::FUNC_JOININFO),
            &station::join_info_disconnected(),
            ignore,
        )?;
        self.update_cam(dev, buffer, &session)?;
        // BSS_CHANGED_BSSID vers l'adresse nulle.
        session.bss.bssid = [0; 6];
        self.update_cam(dev, buffer, &session)
    }

    /// Envoie la table d'adresses de `session` (`rtw89_fw_h2c_cam`).
    fn update_cam<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        session: &Session,
    ) -> Result<(), Error> {
        self.command(
            dev,
            buffer,
            (h2c::CL_ADDR_CAM, h2c::FUNC_ADDR_CAM),
            &session.addr_cam(),
            |_| {},
        )
        .map(drop)
    }

    /// `rtw89_cam_sec_key_install` d'une clé CCMP-128 : une entrée libre
    /// de la table des clés, la clé envoyée (accusé de réception, sans
    /// fin), puis attachée à la première entrée libre de `slots` dans la
    /// table d'adresses (`__rtw89_cam_attach_sec_cam`). Rend l'entrée de
    /// la table des clés.
    fn install<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        session: &mut Session,
        key_id: u8,
        slots: core::ops::RangeInclusive<usize>,
        key: &[u8; 16],
    ) -> Result<u8, Error> {
        let cam = session.free_sec_cam().ok_or(Error::Unsupported)?;
        let slot = slots
            .clone()
            .find(|&at| session.slots.get(at).is_some_and(|slot| !slot.valid))
            .ok_or(Error::Unsupported)?;
        self.send_acked(
            dev,
            (h2c::CAT_MAC, h2c::CL_SEC_CAM, h2c::FUNC_SEC_UPD),
            &sec_cam(cam, SEC_TYPE_CCMP128, key),
        )?;
        session.used |= bit(cam);
        if let Some(entry) = session.slots.get_mut(slot) {
            *entry = Slot {
                valid: true,
                key_id,
                cam,
            };
        }
        if let Err(error) = self.update_cam(dev, buffer, session) {
            if let Some(entry) = session.slots.get_mut(slot) {
                entry.valid = false;
            }
            session.used &= !bit(cam);
            return Err(error);
        }
        Ok(cam)
    }
}

/// `rtw89_mac_dmac_tbl_init` puis `rtw89_mac_cmac_tbl_init` : remettent
/// les tables du macid par l'accès indirect. Linux les saute si le
/// micrologiciel est en démarrage sécurisé ; ce pilote refuse ces
/// micrologiciels ([`crate::firmware`]).
fn tables_init<H: Host>(host: &mut H, macid: u8) -> Result<(), Error> {
    let id = u32::from(macid);
    for i in 0..4u32 {
        let at = DMAC_TBL_BASE_ADDR
            .checked_add(id << 4)
            .and_then(|a| a.checked_add(i << 2))
            .ok_or(Error::Corrupt)?;
        host.write32(FILTER_MODEL_ADDR, at);
        host.write32(INDIR_ACCESS_ENTRY, 0);
    }
    let at = id
        .checked_mul(32) // CCTL_INFO_SIZE
        .and_then(|offset| CMAC_TBL_BASE_ADDR.checked_add(offset))
        .ok_or(Error::Corrupt)?;
    host.write32(FILTER_MODEL_ADDR, at);
    let mut register = INDIR_ACCESS_ENTRY;
    for value in CMAC_TBL_INIT {
        host.write32(register, value);
        register = register.checked_add(4).ok_or(Error::Corrupt)?;
    }
    Ok(())
}

/// Débits de `rtw89_bitrates`, en unités de 500 kbit/s : quatre CCK puis
/// huit OFDM. En 5 GHz, la table commence au premier OFDM.
const BITRATES: [u8; 12] = [2, 4, 11, 22, 12, 18, 24, 36, 48, 72, 96, 108];

/// Le masque [`Peer::rates`] des débits `rates` d'un point d'accès
/// (éléments 1 et 50, bit « de base » compris), comme mac80211 le tire de
/// `supp_rates[band]`.
#[must_use]
pub fn rate_mask(band: Band, rates: &[u8]) -> u16 {
    let table = match band {
        Band::Band2G => &BITRATES[..],
        Band::Band5G => BITRATES.get(4..).unwrap_or(&[]),
    };
    rates.iter().fold(0, |mask, rate| {
        match table.iter().position(|known| *known == rate & 0x7F) {
            Some(bit) => {
                mask | 1_u16
                    .checked_shl(u32::try_from(bit).unwrap_or(16))
                    .unwrap_or(0)
            }
            None => mask,
        }
    })
}

/// Les capacités HT du point d'accès lues dans les éléments de sa
/// réponse d'association, croisées avec les nôtres (une seule chaîne,
/// MCS 0 à 7, LDPC, SGI 20, STBC) ; `None` s'il n'en annonce pas, ou si
/// nous ne les avons pas annoncées (`ours` faux : pas de WMM, comme
/// mac80211).
#[must_use]
pub fn peer_ht(elements: &[u8], ours: bool) -> Option<Ht> {
    if !ours {
        return None;
    }
    let mut rest = elements;
    while let [id, len, tail @ ..] = rest {
        let value = tail.get(..usize::from(*len))?;
        if *id == 45 {
            let info = u16::from_le_bytes([*value.first()?, *value.get(1)?]);
            let mcs = *value.get(3)?;
            value.get(25)?;
            return Some(Ht {
                mcs,
                sgi20: info & 0x0020 != 0,
                ldpc: info & 0x0001 != 0,
                rx_stbc: info & 0x0300 != 0,
            });
        }
        rest = tail.get(usize::from(*len)..)?;
    }
    None
}
