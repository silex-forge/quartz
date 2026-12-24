// SPDX-License-Identifier: BSD-3-Clause
// Tiré de quartz-rtw89, sous BSD-3-Clause comme lui ; les capacités HT
// portées de rtw89 (rtw89_init_ht_cap) y sont restées, la carte les donne
// ici en paramètre. Les trames suivent ce qu'émet et lit mac80211
// (ieee80211_send_auth, ieee80211_send_assoc, ieee80211_add_ht_ie,
// ieee80211_send_deauth_disassoc, ieee80211_data_to_8023_exthdr,
// ieee80211_subif_start_xmit, ieee80211_crypto_ccmp_decrypt), refaites
// d'après la norme 802.11, sans code repris.
// Copyright(c) 2019-2026 Realtek Corporation
//! Les trames 802.11 d'une station : authentification ouverte,
//! association, départ (désauthentification, désassociation), et le
//! passage des trames de données entre 802.11 et Ethernet (802.3).
//!
//! Tout est pur : les trames sont écrites dans le tampon donné et lues
//! dans des tranches, sans somme de contrôle (la carte l'ajoute à
//! l'émission, le pilote la retire à la réception). La durée
//! des en-têtes reste nulle : mac80211 ne la calcule pas pour une carte
//! qui choisit ses débits (`HAS_RATE_CONTROL`).

use core::fmt;

use crate::discreet::{Bytes, Masked};
use crate::{Band, Error};

/// En-tête de gestion : contrôle, durée, trois adresses, séquence.
const MGMT_HEADER: usize = 24;
/// En-tête CCMP (numéro de paquet et identifiant de clé), laissé par la
/// carte dans une trame qu'elle a déchiffrée.
pub const CCMP_HEADER: usize = 8;
/// MIC CCMP, laissé par la carte au bout d'une trame qu'elle a
/// déchiffrée ; ajouté par la carte à l'émission.
pub const CCMP_MIC: usize = 8;
/// Plus long nom de réseau.
const SSID_MAX: usize = 32;

/// Sous-types de gestion (octet 0 du contrôle de trame).
const ASSOC_REQ: u8 = 0x00;
const ASSOC_RESP: u8 = 0x10;
const REASSOC_RESP: u8 = 0x30;
const DISASSOC: u8 = 0xA0;
const AUTH: u8 = 0xB0;
const DEAUTH: u8 = 0xC0;

/// Bits de l'octet 1 du contrôle de trame.
const TO_DS: u8 = 0x01;
const FROM_DS: u8 = 0x02;
const PROTECTED: u8 = 0x40;

/// Capacités (`WLAN_CAPABILITY_*`).
const CAP_ESS: u16 = 0x0001;
const CAP_PRIVACY: u16 = 0x0010;
const CAP_SHORT_PREAMBLE: u16 = 0x0020;
const CAP_SHORT_SLOT_TIME: u16 = 0x0400;

/// Éléments.
const EID_SSID: u8 = 0;
const EID_SUPP_RATES: u8 = 1;
const EID_EXT_SUPP_RATES: u8 = 50;
const EID_RSN: u8 = 48;
/// Débits d'un élément « débits pris en charge », au plus.
const RATES_PER_ELEMENT: usize = 8;

/// Débits de la carte par bande, en 500 kbit/s, dans l'ordre de
/// `rtw89_bitrates` (CCK puis OFDM ; la 5 GHz commence à OFDM 6M).
const RATES_2G: [u8; 12] = [2, 4, 11, 22, 12, 18, 24, 36, 48, 72, 96, 108];
const RATES_5G: [u8; 8] = [12, 18, 24, 36, 48, 72, 96, 108];

/// Identifiant et longueur de l'élément des capacités HT (802.11-2020,
/// 9.4.2.55).
const EID_HT_CAP: u8 = 45;
const HT_CAP_LEN: u8 = 26;

/// Vrai si `ht` est un élément des capacités HT entier : son en-tête,
/// puis exactement ses 26 octets.
fn is_ht_element(ht: &[u8]) -> bool {
    matches!(ht, [EID_HT_CAP, HT_CAP_LEN, body @ ..] if body.len() == usize::from(HT_CAP_LEN))
}

/// Élément d'information WMM d'une station sans U-APSD
/// (`ieee80211_add_wmm_info_ie`).
const WMM_INFO: [u8; 9] = [0xDD, 7, 0x00, 0x50, 0xF2, 2, 0, 1, 0];

/// En-tête LLC/SNAP RFC 1042 et tunnel 802.1H.
const RFC1042: [u8; 6] = [0xAA, 0xAA, 3, 0, 0, 0];
const BRIDGE_TUNNEL: [u8; 6] = [0xAA, 0xAA, 3, 0, 0, 0xF8];
/// Types qui passent par le tunnel 802.1H : AppleTalk AARP et IPX.
const ETH_P_AARP: u16 = 0x80F3;
const ETH_P_IPX: u16 = 0x8137;
/// En deçà, le champ Ethernet est une longueur (802.3), pas un type.
const ETH_P_802_3_MIN: u16 = 0x0600;
/// Adresses et type d'une trame Ethernet.
const ETH_HEADER: usize = 14;

/// Ce qu'écrit un constructeur : la place restante dans `out`.
struct Writer<'a> {
    out: &'a mut [u8],
    len: usize,
}

impl<'a> Writer<'a> {
    const fn new(out: &'a mut [u8]) -> Self {
        Self { out, len: 0 }
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let end = self
            .len
            .checked_add(bytes.len())
            .ok_or(Error::Unsupported)?;
        self.out
            .get_mut(self.len..end)
            .ok_or(Error::Unsupported)?
            .copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }

    fn element(&mut self, id: u8, body: &[u8]) -> Result<(), Error> {
        let len = u8::try_from(body.len()).map_err(|_| Error::Unsupported)?;
        self.put(&[id, len])?;
        self.put(body)
    }

    /// En-tête d'une trame de gestion de la station vers le point d'accès.
    fn mgmt(&mut self, subtype: u8, sta: [u8; 6], bssid: [u8; 6], seq: u16) -> Result<(), Error> {
        self.put(&[subtype, 0, 0, 0])?;
        self.put(&bssid)?;
        self.put(&sta)?;
        self.put(&bssid)?;
        self.put(&sequence(seq))
    }
}

/// Le champ de séquence : numéro sur 12 bits, fragment 0.
fn sequence(seq: u16) -> [u8; 2] {
    (seq.wrapping_shl(4)).to_le_bytes()
}

fn le16(frame: &[u8], at: usize) -> Option<u16> {
    let bytes = frame.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

fn be16(frame: &[u8], at: usize) -> Option<u16> {
    let bytes = frame.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

fn address(frame: &[u8], at: usize) -> Option<[u8; 6]> {
    frame.get(at..at.checked_add(6)?)?.try_into().ok()
}

/// Le sous-type de gestion d'une trame (type 0), sans les bits de version.
fn mgmt_subtype(frame: &[u8]) -> Option<u8> {
    let fc = *frame.first()?;
    (fc & 0x0C == 0).then_some(fc & 0xF0)
}

/// Écrit dans `out` une demande d'authentification ouverte, premier
/// échange (`ieee80211_send_auth`, algorithme 0, transaction 1) ; rend sa
/// longueur. `seq` est le numéro de séquence, que la carte remplace.
///
/// # Errors
///
/// [`Error::Unsupported`] si `out` est trop petit.
pub fn auth_request(
    out: &mut [u8],
    sta: [u8; 6],
    bssid: [u8; 6],
    seq: u16,
) -> Result<usize, Error> {
    let mut writer = Writer::new(out);
    writer.mgmt(AUTH, sta, bssid, seq)?;
    writer.put(&[0, 0, 1, 0, 0, 0])?;
    Ok(writer.len)
}

/// Ce qu'il faut pour demander l'association.
#[derive(Clone, Copy)]
pub struct AssocRequest<'a> {
    /// Adresse de la station.
    pub sta: [u8; 6],
    /// Adresse du point d'accès.
    pub bssid: [u8; 6],
    /// Numéro de séquence (la carte le remplace).
    pub seq: u16,
    /// Bande du canal du point d'accès.
    pub band: Band,
    /// Nom du réseau.
    pub ssid: &'a [u8],
    /// Débits annoncés par le point d'accès (éléments 1 et 50 de sa
    /// balise, bit « de base » compris).
    pub rates: &'a [u8],
    /// Intervalle d'écoute, en intervalles de balise (mac80211 : celui de
    /// la carte, 5 quand le pilote n'en donne pas).
    pub listen_interval: u16,
    /// Élément RSN complet (identifiant et longueur compris), comme
    /// `RSNE_WPA2_PSK_CCMP` de Tourmaline ; `None` pour un réseau ouvert.
    pub rsne: Option<&'a [u8]>,
    /// Le point d'accès fait du WMM : capacités HT et information WMM sont
    /// annoncées (sans WMM, mac80211 n'associe pas en HT).
    pub wmm: bool,
    /// Élément des capacités HT de la carte, complet (identifiant 45 et
    /// longueur 26 compris), annoncé avec WMM ; vide pour n'en annoncer
    /// aucune. Il est propre à la puce (flux, largeurs, A-MPDU).
    pub ht: &'a [u8],
}

impl fmt::Debug for AssocRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AssocRequest")
            .field("sta", &Masked::of(self.sta))
            .field("bssid", &Masked::of(self.bssid))
            .field("seq", &self.seq)
            .field("band", &self.band)
            .field("ssid", &Bytes(self.ssid.len()))
            .field("rates", &Bytes(self.rates.len()))
            .field("listen_interval", &self.listen_interval)
            .field("rsne", &self.rsne.map(|bytes| Bytes(bytes.len())))
            .field("wmm", &self.wmm)
            .field("ht", &Bytes(self.ht.len()))
            .finish()
    }
}

/// Écrit dans `out` une demande d'association telle que mac80211 la fait
/// pour cette carte (`ieee80211_send_assoc`) ; rend sa longueur.
///
/// Capacités : ESS, confidentialité avec un élément RSN, préambule et
/// créneau courts en 2,4 GHz. Éléments : SSID, débits communs à la carte
/// et au point d'accès dans l'ordre de la bande (tous ceux de la bande
/// s'il n'y en a aucun), sans le bit « de base », huit au plus puis
/// débits étendus ; RSN ; avec WMM, capacités HT puis information WMM.
///
/// # Errors
///
/// [`Error::Unsupported`] pour un nom de plus de 32 octets ou un `out`
/// trop petit ; [`Error::Corrupt`] si la longueur de l'élément RSN ne
/// correspond pas à ses octets, ou si l'élément HT donné n'est pas un
/// élément 45 de 26 octets.
pub fn assoc_request(out: &mut [u8], request: &AssocRequest<'_>) -> Result<usize, Error> {
    if request.ssid.len() > SSID_MAX {
        return Err(Error::Unsupported);
    }
    if let Some(rsne) = request.rsne {
        let declared = rsne.get(1).map(|len| usize::from(*len).saturating_add(2));
        if rsne.first() != Some(&EID_RSN) || declared != Some(rsne.len()) {
            return Err(Error::Corrupt);
        }
    }
    if !request.ht.is_empty() && !is_ht_element(request.ht) {
        return Err(Error::Corrupt);
    }
    let band: &[u8] = match request.band {
        Band::Band2G => &RATES_2G,
        Band::Band5G => &RATES_5G,
    };
    let mut rates = [0u8; RATES_2G.len()];
    let mut count = 0usize;
    for rate in band {
        if request.rates.iter().any(|ap| ap & 0x7F == *rate)
            && let Some(slot) = rates.get_mut(count)
        {
            *slot = *rate;
            count = count.saturating_add(1);
        }
    }
    let rates = if count == 0 {
        band
    } else {
        rates.get(..count).unwrap_or(band)
    };

    let mut capability = CAP_ESS;
    if request.band == Band::Band2G {
        capability |= CAP_SHORT_SLOT_TIME | CAP_SHORT_PREAMBLE;
    }
    if request.rsne.is_some() {
        capability |= CAP_PRIVACY;
    }

    let mut writer = Writer::new(out);
    writer.mgmt(ASSOC_REQ, request.sta, request.bssid, request.seq)?;
    writer.put(&capability.to_le_bytes())?;
    writer.put(&request.listen_interval.to_le_bytes())?;
    writer.element(EID_SSID, request.ssid)?;
    let (supported, extended) = rates.split_at(rates.len().min(RATES_PER_ELEMENT));
    writer.element(EID_SUPP_RATES, supported)?;
    if !extended.is_empty() {
        writer.element(EID_EXT_SUPP_RATES, extended)?;
    }
    if let Some(rsne) = request.rsne {
        writer.put(rsne)?;
    }
    if request.wmm {
        writer.put(request.ht)?;
        writer.put(&WMM_INFO)?;
    }
    Ok(writer.len)
}

/// Une réponse d'authentification.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AuthResponse {
    /// Émetteur (adresse 2).
    pub from: [u8; 6],
    /// Destinataire (adresse 1).
    pub to: [u8; 6],
    /// Algorithme (0 : ouvert).
    pub algorithm: u16,
    /// Numéro de transaction (2 pour la réponse ouverte).
    pub transaction: u16,
    /// Code d'état (0 : réussie).
    pub status: u16,
}

impl fmt::Debug for AuthResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthResponse")
            .field("from", &Masked::of(self.from))
            .field("to", &Masked::of(self.to))
            .field("algorithm", &self.algorithm)
            .field("transaction", &self.transaction)
            .field("status", &self.status)
            .finish()
    }
}

/// Lit une trame d'authentification ; `None` pour une autre trame ou une
/// trame trop courte.
#[must_use]
pub fn parse_auth(frame: &[u8]) -> Option<AuthResponse> {
    if mgmt_subtype(frame)? != AUTH {
        return None;
    }
    Some(AuthResponse {
        from: address(frame, 10)?,
        to: address(frame, 4)?,
        algorithm: le16(frame, MGMT_HEADER)?,
        transaction: le16(frame, 26)?,
        status: le16(frame, 28)?,
    })
}

/// Une réponse d'association ou de réassociation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AssocResponse<'a> {
    /// Émetteur (adresse 2).
    pub from: [u8; 6],
    /// Destinataire (adresse 1).
    pub to: [u8; 6],
    /// Capacités du point d'accès.
    pub capability: u16,
    /// Code d'état (0 : réussie).
    pub status: u16,
    /// Identifiant d'association, sans ses deux bits hauts.
    pub aid: u16,
    /// Les éléments qui suivent (débits, HT, paramètres WMM…).
    pub elements: &'a [u8],
}

impl fmt::Debug for AssocResponse<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AssocResponse")
            .field("from", &Masked::of(self.from))
            .field("to", &Masked::of(self.to))
            .field("capability", &self.capability)
            .field("status", &self.status)
            .field("aid", &self.aid)
            .field("elements", &Bytes(self.elements.len()))
            .finish()
    }
}

/// Lit une réponse d'association ou de réassociation ; `None` pour une
/// autre trame ou une trame trop courte.
#[must_use]
pub fn parse_assoc(frame: &[u8]) -> Option<AssocResponse<'_>> {
    let subtype = mgmt_subtype(frame)?;
    if subtype != ASSOC_RESP && subtype != REASSOC_RESP {
        return None;
    }
    Some(AssocResponse {
        from: address(frame, 10)?,
        to: address(frame, 4)?,
        capability: le16(frame, MGMT_HEADER)?,
        status: le16(frame, 26)?,
        aid: le16(frame, 28)? & 0x3FFF,
        elements: frame.get(30..)?,
    })
}

/// Un départ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// Désauthentification.
    Deauth,
    /// Désassociation.
    Disassoc,
}

/// Un départ reçu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Left {
    /// Désauthentification ou désassociation.
    pub kind: Leave,
    /// Émetteur (adresse 2).
    pub from: [u8; 6],
    /// Destinataire (adresse 1).
    pub to: [u8; 6],
    /// Raison.
    pub reason: u16,
}

impl fmt::Debug for Left {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Left")
            .field("kind", &self.kind)
            .field("from", &Masked::of(self.from))
            .field("to", &Masked::of(self.to))
            .field("reason", &self.reason)
            .finish()
    }
}

/// Écrit dans `out` une désauthentification ou une désassociation pour
/// `reason` (`ieee80211_send_deauth_disassoc`) ; rend sa longueur.
///
/// # Errors
///
/// [`Error::Unsupported`] si `out` est trop petit.
pub fn leave(
    out: &mut [u8],
    kind: Leave,
    sta: [u8; 6],
    bssid: [u8; 6],
    seq: u16,
    reason: u16,
) -> Result<usize, Error> {
    let subtype = match kind {
        Leave::Deauth => DEAUTH,
        Leave::Disassoc => DISASSOC,
    };
    let mut writer = Writer::new(out);
    writer.mgmt(subtype, sta, bssid, seq)?;
    writer.put(&reason.to_le_bytes())?;
    Ok(writer.len)
}

/// Lit une désauthentification ou une désassociation ; `None` pour une
/// autre trame ou une trame trop courte.
#[must_use]
pub fn parse_leave(frame: &[u8]) -> Option<Left> {
    let kind = match mgmt_subtype(frame)? {
        DEAUTH => Leave::Deauth,
        DISASSOC => Leave::Disassoc,
        _ => return None,
    };
    Some(Left {
        kind,
        from: address(frame, 10)?,
        to: address(frame, 4)?,
        reason: le16(frame, MGMT_HEADER)?,
    })
}

/// Une trame de données reçue, passée en Ethernet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Received {
    /// Longueur de la trame Ethernet écrite.
    pub len: usize,
    /// Numéro de paquet CCMP d'une trame protégée, que l'appelant compare
    /// au dernier reçu de la même clé (contre le rejeu, comme mac80211).
    pub pn: Option<u64>,
}

/// Passe en Ethernet une trame de données reçue du point d'accès
/// (FromDS) : destination = adresse 1, source = adresse 3, puis le type
/// tiré de l'en-tête LLC/SNAP (RFC 1042, sauf AARP et IPX, ou tunnel
/// 802.1H), ou la longueur du corps à défaut
/// (`ieee80211_data_to_8023_exthdr`). EAPOL (0x888E) passe comme le
/// reste.
///
/// Une trame protégée n'est livrée que si `decrypted` (ce que dit le
/// descripteur de réception de la carte) : la carte y a laissé l'en-tête CCMP, dont le
/// numéro de paquet est rendu, et le MIC, retirés ici
/// (`ieee80211_crypto_ccmp_decrypt`).
///
/// # Errors
///
/// [`Error::Unsupported`] pour ce qui n'est pas une trame de données
/// FromDS portant des données, un A-MSDU, une trame protégée que la carte
/// n'a pas déchiffrée, ou un `out` trop petit ; [`Error::Corrupt`] pour
/// une trame tronquée ou un en-tête de sécurité qui n'est pas du CCMP.
pub fn to_ethernet(frame: &[u8], decrypted: bool, out: &mut [u8]) -> Result<Received, Error> {
    let fc = le16(frame, 0).ok_or(Error::Corrupt)?;
    let [kind, flags] = fc.to_le_bytes();
    // Données (type 2), sous-types 0 (données) et 8 (données QoS).
    if kind & 0x0C != 0x08 || kind & 0x70 != 0 || flags & (TO_DS | FROM_DS) != FROM_DS {
        return Err(Error::Unsupported);
    }
    let hdr_len = header_len(fc);
    let header = frame.get(..hdr_len).ok_or(Error::Corrupt)?;
    if kind & 0x80 != 0 && header.get(24).is_some_and(|qos| qos & 0x80 != 0) {
        return Err(Error::Unsupported);
    }
    let dst = address(header, 4).ok_or(Error::Corrupt)?;
    let src = address(header, 16).ok_or(Error::Corrupt)?;
    let mut body = frame.get(hdr_len..).ok_or(Error::Corrupt)?;
    let mut pn = None;
    if flags & PROTECTED != 0 {
        if !decrypted {
            return Err(Error::Unsupported);
        }
        let (number, plain) = strip_ccmp(body)?;
        pn = Some(number);
        body = plain;
    }

    let snap = body.get(..6);
    let ethertype = be16(body, 6);
    let stripped = match (snap, ethertype) {
        (Some(snap), Some(ethertype))
            if (snap == RFC1042 && ethertype != ETH_P_AARP && ethertype != ETH_P_IPX)
                || snap == BRIDGE_TUNNEL =>
        {
            Some((ethertype, body.get(8..).ok_or(Error::Corrupt)?))
        }
        _ => None,
    };
    let (ethertype, payload) = match stripped {
        Some(found) => found,
        None => (
            u16::try_from(body.len()).map_err(|_| Error::Unsupported)?,
            body,
        ),
    };
    let mut writer = Writer::new(out);
    writer.put(&dst)?;
    writer.put(&src)?;
    writer.put(&ethertype.to_be_bytes())?;
    writer.put(payload)?;
    Ok(Received {
        len: writer.len,
        pn,
    })
}

/// L'en-tête CCMP d'une trame à émettre : PN0, PN1, 0, ExtIV et
/// identifiant de clé (bits 6-7), PN2 à PN5. La puce ne l'écrit pas
/// (`hw_sec_hdr` faux, `IEEE80211_KEY_FLAG_GENERATE_IV`, cam.c:524) : l'hôte
/// le met derrière l'en-tête 802.11, lève le bit « protégée », et la carte
/// chiffre puis ajoute le MIC. Seuls les 48 bits bas de `pn` et les 2 bits
/// bas de `key_id` sont pris.
#[must_use]
pub const fn ccmp_header(pn: u64, key_id: u8) -> [u8; CCMP_HEADER] {
    let [pn0, pn1, pn2, pn3, pn4, pn5, _, _] = pn.to_le_bytes();
    [pn0, pn1, 0, 0x20 | (key_id & 0x3) << 6, pn2, pn3, pn4, pn5]
}

/// Retire d'un corps de trame déchiffré par la carte l'en-tête CCMP (8
/// octets en tête) et le MIC (8 octets en queue), que Linux laisse à
/// mac80211 (ni `RX_FLAG_IV_STRIPPED` ni `RX_FLAG_MIC_STRIPPED`) ; rend le
/// numéro de paquet (48 bits) et le texte clair. `body` est ce qui suit
/// l'en-tête 802.11.
///
/// # Errors
///
/// [`Error::Corrupt`] si le corps est trop court ou si l'en-tête n'a pas
/// ExtIV (ce n'est pas du CCMP).
pub fn strip_ccmp(body: &[u8]) -> Result<(u64, &[u8]), Error> {
    let end = body
        .len()
        .checked_sub(CCMP_MIC)
        .filter(|end| *end >= CCMP_HEADER)
        .ok_or(Error::Corrupt)?;
    let ccmp: [u8; CCMP_HEADER] = body
        .get(..CCMP_HEADER)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(Error::Corrupt)?;
    if ccmp[3] & 0x20 == 0 {
        return Err(Error::Corrupt);
    }
    let pn = u64::from_le_bytes([ccmp[0], ccmp[1], ccmp[4], ccmp[5], ccmp[6], ccmp[7], 0, 0]);
    Ok((pn, body.get(CCMP_HEADER..end).ok_or(Error::Corrupt)?))
}

/// En-tête CCMP d'une trame à émettre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ccmp {
    /// Numéro de paquet (48 bits), croissant pour chaque trame de la clé.
    pub pn: u64,
    /// Identifiant de la clé (0 à 3).
    pub key_id: u8,
}

/// Comment encadrer une trame Ethernet à émettre.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DataHeader {
    /// Adresse du point d'accès.
    pub bssid: [u8; 6],
    /// Numéro de séquence de la trame.
    pub seq: u16,
    /// Classe de trafic (0 à 7) d'une trame QoS, si le point d'accès fait
    /// du WMM ; `None` pour une trame de données simple.
    pub qos: Option<u8>,
    /// En-tête CCMP, si la trame sera chiffrée par la carte (qui ajoute le
    /// MIC).
    pub ccmp: Option<Ccmp>,
}

impl fmt::Debug for DataHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataHeader")
            .field("bssid", &Masked::of(self.bssid))
            .field("seq", &self.seq)
            .field("qos", &self.qos)
            .field("ccmp", &self.ccmp)
            .finish()
    }
}

/// Passe une trame Ethernet en trame de données vers le point d'accès
/// (ToDS ; adresse 1 = BSSID, 2 = source, 3 = destination), QoS ou non,
/// avec en-tête LLC/SNAP (tunnel 802.1H pour AARP et IPX), comme
/// `ieee80211_subif_start_xmit` pour une station ; rend sa longueur.
///
/// # Errors
///
/// [`Error::Corrupt`] pour une trame Ethernet de moins de 14 octets ;
/// [`Error::Unsupported`] pour une trame 802.3 (longueur au lieu du
/// type), une classe au-delà de 7, un identifiant de clé au-delà de 3 ou
/// un `out` trop petit.
pub fn from_ethernet(eth: &[u8], header: &DataHeader, out: &mut [u8]) -> Result<usize, Error> {
    let dst = address(eth, 0).ok_or(Error::Corrupt)?;
    let src = address(eth, 6).ok_or(Error::Corrupt)?;
    let ethertype = be16(eth, 12).ok_or(Error::Corrupt)?;
    let payload = eth.get(ETH_HEADER..).ok_or(Error::Corrupt)?;
    if ethertype < ETH_P_802_3_MIN
        || header.qos.is_some_and(|tid| tid > 7)
        || header.ccmp.is_some_and(|ccmp| ccmp.key_id > 3)
    {
        return Err(Error::Unsupported);
    }
    let kind = if header.qos.is_some() { 0x88 } else { 0x08 };
    let flags = TO_DS | if header.ccmp.is_some() { PROTECTED } else { 0 };

    let mut writer = Writer::new(out);
    writer.put(&[kind, flags, 0, 0])?;
    writer.put(&header.bssid)?;
    writer.put(&src)?;
    writer.put(&dst)?;
    writer.put(&sequence(header.seq))?;
    if let Some(tid) = header.qos {
        writer.put(&[tid, 0])?;
    }
    if let Some(ccmp) = header.ccmp {
        writer.put(&ccmp_header(ccmp.pn, ccmp.key_id))?;
    }
    if ethertype == ETH_P_AARP || ethertype == ETH_P_IPX {
        writer.put(&BRIDGE_TUNNEL)?;
    } else {
        writer.put(&RFC1042)?;
    }
    writer.put(&ethertype.to_be_bytes())?;
    writer.put(payload)?;
    Ok(writer.len)
}

/// Longueur de l'en-tête 802.11 d'une trame de données
/// (`ieee80211_hdrlen`) : 24 octets, 30 à quatre adresses, plus le
/// contrôle QoS et, s'il y a l'ordre, le contrôle HT.
#[must_use]
pub const fn header_len(fc: u16) -> usize {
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
