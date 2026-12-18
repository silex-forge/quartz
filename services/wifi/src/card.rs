//! La carte une fois ouverte : balayage, association menée par
//! [`Sme`], clés, trames Ethernet converties en 802.11 et retour.
//!
//! Tout ce qui se décide sans la carte est dans `quartz-rtw89` (trames,
//! conduite de l'association, tables) et se teste sur l'hôte ; ce module
//! ne fait que relier ces pièces aux registres et au temps.

use quartz_rtw89::assoc::{self, Peer, Session, TxKey};
use quartz_rtw89::channel::{Band, Channel};
use quartz_rtw89::efuse::Tssi;
use quartz_rtw89::radio::{self, Started};
use quartz_rtw89::rfk;
use quartz_rtw89::rx::{self, Packet};
use quartz_rtw89::scan::{self, Network, Networks};
use quartz_rtw89::sme::{Sme, State, Step, Target, Why};
use quartz_rtw89::station::{Buffer, Heard, Link};
use quartz_rtw89::tssi::Track;
use quartz_rtw89::tx::{self, Cipher, Kind, Security};
use quartz_rtw89::txpwr::Power;
use quartz_rtw89::wlan::{self, AssocRequest, Ccmp, DataHeader, Leave};
use quartz_rtw89::{Dma, Error, Host, pci};
use quartz_wire::frames::Sent;
use quartz_wire::wifi::{self as wire, Association};

/// L'élément RSN annoncé pour WPA2-Personnel : version 1, groupe CCMP,
/// paire CCMP, clé partagée (`tourmaline_link::RSNE_WPA2_PSK_CCMP`).
const RSNE_WPA2_PSK_CCMP: [u8; 22] = [
    0x30, 20, 1, 0, 0x00, 0x0f, 0xac, 4, 1, 0, 0x00, 0x0f, 0xac, 4, 1, 0, 0x00, 0x0f, 0xac, 2, 0, 0,
];
/// Intervalle d'écoute annoncé (mac80211 sans valeur du pilote).
const LISTEN_INTERVAL: u16 = 5;
/// Motif de désauthentification : la station quitte le BSS.
const REASON_LEAVING: u16 = 3;
/// Trames Ethernet reçues gardées pour le client, au plus.
const QUEUE: usize = 16;
/// Octets d'une trame Ethernet, au plus.
const ETHERNET_MAX: usize = 1514;
/// Octets d'une trame 802.11 à émettre ou reçue, au plus.
const FRAME_MAX: usize = 2400;

/// Ce qui est arrivé, à dire au journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    /// Associé, avec cet AID.
    Associated(u16),
    /// Association perdue ou refusée.
    Failed(Why),
    /// Une commande à la carte a échoué à cette étape.
    Broken(&'static str, Error),
}

/// Compteurs des trames de données, pour le journal.
#[derive(Debug, Clone, Copy, Default)]
pub struct Counters {
    /// Trames de données du point d'accès entendues, quelle que soit leur
    /// adresse.
    pub heard: u32,
    /// Trames de données reçues pendant l'association.
    pub received: u32,
    /// Dont EAPOL (poignée de main WPA2).
    pub received_eapol: u32,
    /// Trames de données reçues mais refusées (mal formées, non
    /// déchiffrées).
    pub refused: u32,
    /// Trames de données confiées à la carte.
    pub sent: u32,
    /// Dont EAPOL.
    pub sent_eapol: u32,
    /// Trames que la carte n'a pas prises.
    pub not_sent: u32,
}

/// Type Ethernet d'EAPOL.
const ETH_P_PAE: [u8; 2] = [0x88, 0x8E];

/// Les trames Ethernet reçues, en attente du client.
struct Queue {
    frames: [[u8; ETHERNET_MAX]; QUEUE],
    lens: [usize; QUEUE],
    head: usize,
    len: usize,
    lost: u32,
}

impl Queue {
    const fn new() -> Self {
        Self {
            frames: [[0; ETHERNET_MAX]; QUEUE],
            lens: [0; QUEUE],
            head: 0,
            len: 0,
            lost: 0,
        }
    }

    fn slot(&self, offset: usize) -> usize {
        self.head.wrapping_add(offset) % QUEUE
    }

    fn push(&mut self, frame: &[u8]) {
        if self.len >= QUEUE {
            self.lost = self.lost.saturating_add(1);
            return;
        }
        let at = self.slot(self.len);
        if let (Some(slot), Some(len)) = (self.frames.get_mut(at), self.lens.get_mut(at))
            && let Some(target) = slot.get_mut(..frame.len())
        {
            target.copy_from_slice(frame);
            *len = frame.len();
            self.len = self.len.saturating_add(1);
        }
    }

    /// La plus ancienne trame, copiée dans `out`.
    fn pop(&mut self, out: &mut [u8]) -> Option<usize> {
        if self.len == 0 {
            return None;
        }
        let at = self.head;
        self.head = self.slot(1);
        self.len = self.len.saturating_sub(1);
        let len = *self.lens.get(at)?;
        let frame = self.frames.get(at)?.get(..len)?;
        out.get_mut(..len)?.copy_from_slice(frame);
        Some(len)
    }

    fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }
}

/// Ce que les calibrations RF d'un canal demandent : les valeurs TSSI de
/// l'efuse, la table thermique du micrologiciel, l'état entre deux appels
/// et la bande du dernier canal réglé.
pub struct Rf {
    /// Valeurs TSSI de l'efuse.
    pub tssi: Tssi,
    /// Table thermique (élément du micrologiciel, sinon celle de Linux).
    pub track: Track,
    state: rfk::State,
    band: Option<Band>,
}

impl Rf {
    /// Rien encore de calibré.
    pub const fn new(tssi: Tssi, track: Track) -> Self {
        Self {
            tssi,
            track,
            state: rfk::State::new(),
            band: None,
        }
    }
}

/// La carte ouverte et ce qu'elle sert ; `'f` : le fichier du
/// micrologiciel, d'où viennent les tables de puissance.
pub struct Card<'f, D> {
    /// Les registres et la mémoire DMA.
    pub dev: D,
    link: Link,
    buffer: Buffer,
    started: Started,
    power: Option<Power<'f>>,
    rf: Rf,
    mac: [u8; 6],
    networks: Networks,
    scanned: bool,
    sme: Sme,
    target: Option<Network>,
    session: Option<Session>,
    key: Option<TxKey>,
    pn: u64,
    seq: u16,
    queue: Queue,
    counters: Counters,
    /// Dernier signal entendu, pour le rapport de débit (2 × (dBm + 110)).
    rssi: u8,
    news: Option<News>,
}

/// Un signal en dBm dans les unités du rapport PPDU : 2 × (dBm + 110).
fn rssi_units(dbm: i8) -> u8 {
    u8::try_from(i16::from(dbm).saturating_add(110).saturating_mul(2)).unwrap_or(0)
}

fn band(channel: u8) -> Band {
    match scan::Band::of(channel) {
        scan::Band::Ghz2 => Band::Band2G,
        scan::Band::Ghz5 => Band::Band5G,
    }
}

impl<'f, D: Host + Dma> Card<'f, D> {
    /// La carte dont la radio écoute et dont la station est déclarée.
    pub fn new(
        dev: D,
        link: Link,
        started: Started,
        power: Option<Power<'f>>,
        rf: Rf,
        mac: [u8; 6],
    ) -> Self {
        Self {
            dev,
            link,
            buffer: [0; pci::RX_BUFFER_BYTES],
            started,
            power,
            rf,
            mac,
            networks: Networks::new(),
            scanned: false,
            sme: Sme::new(),
            target: None,
            session: None,
            key: None,
            pn: 0,
            seq: 0,
            queue: Queue::new(),
            counters: Counters {
                heard: 0,
                received: 0,
                received_eapol: 0,
                refused: 0,
                sent: 0,
                sent_eapol: 0,
                not_sent: 0,
            },
            rssi: 0,
            news: None,
        }
    }

    /// L'adresse de la carte.
    pub const fn mac(&self) -> [u8; 6] {
        self.mac
    }

    /// Les compteurs des trames de données, et les rapports de
    /// libération de la carte (acquittées, perdues).
    pub const fn counters(&self) -> (Counters, tx::Released) {
        (self.counters, self.link.released())
    }

    /// Ce qui est arrivé depuis la dernière question.
    pub fn news(&mut self) -> Option<News> {
        self.news.take()
    }

    /// Balaye tous les canaux, requêtes de sonde émises par le
    /// micrologiciel (balayage actif de Linux) ; refusé pendant une
    /// association.
    pub fn scan(&mut self, heard: &mut Heard) -> Result<usize, Error> {
        if self.session.is_some() {
            return Err(Error::Unsupported);
        }
        let mut networks = Networks::new();
        rfk::scan(&mut self.dev, true);
        let result = self.link.scan_active(
            &mut self.dev,
            &mut self.buffer,
            heard,
            self.mac,
            |network| {
                networks.add(network);
            },
        );
        rfk::scan(&mut self.dev, false);
        self.networks = networks;
        self.scanned = true;
        result.map(|()| self.networks.len())
    }

    /// Le nombre de réseaux du dernier balayage, s'il y en a eu un.
    pub const fn found(&self) -> Option<usize> {
        if self.scanned {
            Some(self.networks.len())
        } else {
            None
        }
    }

    /// Les réseaux du dernier balayage.
    pub fn networks(&self) -> impl Iterator<Item = &Network> {
        self.networks.iter()
    }

    /// Le réseau `index` du dernier balayage, sous la forme du protocole.
    pub fn network(&self, index: usize) -> Option<wire::Bss> {
        self.networks.iter().nth(index).map(wire_bss)
    }

    /// L'état de l'association, pour le protocole.
    pub const fn association(&self) -> Association {
        match self.sme.state() {
            State::Idle => Association::Idle,
            State::Authenticating | State::Associating => Association::Pending,
            State::Associated { .. } => Association::Associated,
            State::Failed => Association::Failed,
        }
    }

    /// Vise le point d'accès `wanted`, vu au dernier balayage : canal,
    /// BSSID déclaré au micrologiciel, puis l'authentification.
    pub fn associate(&mut self, wanted: &wire::Bss, now: u64) -> Result<(), Error> {
        self.disassociate();
        let network = *self
            .networks
            .iter()
            .find(|network| network.bssid == wanted.bssid)
            .ok_or(Error::Unsupported)?;
        let band = band(network.channel);
        let channel = Channel::new(network.channel, band)?;
        radio::tune(
            &mut self.dev,
            &mut self.started,
            self.power.as_ref(),
            &channel,
        )?;
        self.link.set_band(band);
        self.calibrate(&channel);
        let bss = assoc::Bss {
            bssid: network.bssid,
            band,
            beacon_int: network.beacon_int,
            dtim_period: network.dtim_period,
        };
        let session = self
            .link
            .join(&mut self.dev, &mut self.buffer, self.mac, &bss)?;
        self.session = Some(session);
        self.target = Some(network);
        self.rssi = network.signal.map_or(0, rssi_units);
        let step = self.sme.start(
            Target {
                bssid: network.bssid,
                channel: network.channel,
            },
            now,
        );
        self.act(step, now);
        Ok(())
    }

    /// Les calibrations RF du canal (`rtw89_chip_rfk_channel`, avant
    /// l'authentification comme Linux), précédées de celles d'un
    /// changement de bande ; un échec est dit, sans arrêter l'association,
    /// comme Linux.
    fn calibrate(&mut self, channel: &Channel) {
        let rf = &mut self.rf;
        if rf.band != Some(channel.band()) {
            if let Err(error) =
                rfk::band_changed(&mut self.dev, &mut rf.state, channel, &rf.tssi, &rf.track)
            {
                self.news = Some(News::Broken("band calibration", error));
            }
            rf.band = Some(channel.band());
        }
        if let Err(failed) =
            rfk::channel(&mut self.dev, &mut rf.state, channel, &rf.tssi, &rf.track)
        {
            self.news = Some(News::Broken("channel calibration", failed.error));
        }
    }

    /// Quitte le point d'accès : désauthentification, clés et tables
    /// défaites.
    pub fn disassociate(&mut self) {
        if let Some(session) = self.session.take() {
            let bssid = session.bss().bssid;
            if matches!(self.sme.state(), State::Associated { .. }) {
                let mut frame = [0; 64];
                if let Ok(len) = wlan::leave(
                    &mut frame,
                    Leave::Deauth,
                    self.mac,
                    bssid,
                    self.next_seq(),
                    REASON_LEAVING,
                ) {
                    let _ = self.transmit_mgmt(frame.get(..len).unwrap_or(&[]));
                }
            }
            if let Err(error) = self.link.leave(&mut self.dev, &mut self.buffer, session) {
                self.news = Some(News::Broken("leave", error));
            }
        }
        self.sme.leave();
        self.target = None;
        self.key = None;
        self.pn = 0;
        self.queue.clear();
    }

    /// Pose la clé de la paire puis celle du groupe d'indice
    /// `group_index`, dans la table de la carte.
    pub fn install_keys(
        &mut self,
        pairwise: &[u8; 16],
        group: &[u8; 16],
        group_index: u8,
    ) -> Result<(), Error> {
        let session = self.session.as_mut().ok_or(Error::Unsupported)?;
        let key = self
            .link
            .install_pairwise(&mut self.dev, &mut self.buffer, session, pairwise)?;
        self.link
            .install_group(&mut self.dev, &mut self.buffer, session, group_index, group)?;
        self.key = Some(key);
        self.pn = 0;
        Ok(())
    }

    fn next_seq(&mut self) -> u16 {
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1) & 0x0FFF;
        seq
    }

    fn transmit_mgmt(&mut self, frame: &[u8]) -> Result<(), Error> {
        self.link.transmit(&mut self.dev, frame, Kind::Mgmt, None)
    }

    /// Émet la trame Ethernet `eth` vers le point d'accès.
    pub fn send(&mut self, eth: &[u8]) -> Sent {
        let Some(target) = self.target else {
            return Sent::Failed;
        };
        if !matches!(self.sme.state(), State::Associated { .. }) {
            return Sent::Failed;
        }
        let ccmp = self.key.map(|key| Ccmp {
            pn: self.pn.wrapping_add(1),
            key_id: key.key_id,
        });
        let header = DataHeader {
            bssid: target.bssid,
            seq: self.next_seq(),
            qos: target.wmm.then_some(0),
            ccmp,
        };
        let mut frame = [0; FRAME_MAX];
        let Ok(len) = wlan::from_ethernet(eth, &header, &mut frame) else {
            return Sent::Failed;
        };
        let security = self.key.map(|key| Security {
            cam_idx: key.sec_cam_idx,
            cipher: Cipher::Ccmp128,
        });
        let frame = frame.get(..len).unwrap_or(&[]);
        match self
            .link
            .transmit(&mut self.dev, frame, Kind::Data { tid: 0 }, security)
        {
            Ok(()) => {
                self.counters.sent = self.counters.sent.wrapping_add(1);
                if eth.get(12..14) == Some(&ETH_P_PAE[..]) {
                    self.counters.sent_eapol = self.counters.sent_eapol.wrapping_add(1);
                    eapol_line(b"wifi: eapol out", frame, eth);
                }
                if ccmp.is_some() {
                    self.pn = self.pn.wrapping_add(1);
                }
                Sent::Queued
            }
            // Tous les tampons attendent leur rapport : réessayer.
            Err(Error::Timeout) => {
                self.poll(0);
                Sent::Full
            }
            Err(_) => {
                self.counters.not_sent = self.counters.not_sent.wrapping_add(1);
                Sent::Failed
            }
        }
    }

    /// La plus ancienne trame Ethernet reçue, copiée dans `out` ; s'il en
    /// reste.
    pub fn receive(&mut self, out: &mut [u8]) -> (Option<usize>, bool) {
        let len = self.queue.pop(out);
        (len, self.queue.len > 0)
    }

    /// Lit tout ce que la carte a reçu, puis fait avancer l'association à
    /// l'heure `now` (ms ; 0 : sans faire avancer les délais).
    pub fn poll(&mut self, now: u64) {
        let mut frame = [0_u8; FRAME_MAX];
        loop {
            let (len, decrypted) = match self.link.receive(&mut self.dev, &mut self.buffer) {
                Ok(Some(Packet::Frame { frame: got, .. })) => {
                    let len = got.len().min(FRAME_MAX);
                    if let (Some(to), Some(from)) = (frame.get_mut(..len), got.get(..len)) {
                        to.copy_from_slice(from);
                    }
                    (len, rx::decrypted(&self.buffer).unwrap_or(false))
                }
                Ok(Some(Packet::PpduStatus {
                    report, mac_info, ..
                })) => {
                    if self.target.is_some()
                        && let Some(dbm) = rx::signal(report, mac_info)
                    {
                        self.rssi = rssi_units(dbm);
                    }
                    continue;
                }
                Ok(Some(_)) => continue,
                Ok(None) => break,
                Err(error) => {
                    self.news = Some(News::Broken("receive", error));
                    break;
                }
            };
            self.heard(frame.get(..len).unwrap_or(&[]), decrypted, now);
        }
        if now != 0
            && let Some(step) = self.sme.tick(now)
        {
            self.act(step, now);
        }
    }

    /// Une trame 802.11 reçue.
    fn heard(&mut self, frame: &[u8], decrypted: bool, now: u64) {
        let Some(target) = self.target else {
            return;
        };
        let to_us = frame.get(4..10) == Some(&self.mac[..]);
        // Adresse de groupe (diffusion, multidiffusion : DHCP, ARP), sauf
        // nos propres trames que le point d'accès renvoie à tous.
        let group = frame.get(4).is_some_and(|first| first & 1 != 0)
            && frame.get(16..22) != Some(&self.mac[..]);
        let from_ap = frame.get(10..16) == Some(&target.bssid[..]);
        if from_ap && frame.first().is_some_and(|fc| fc & 0x0C == 0x08) {
            self.counters.heard = self.counters.heard.wrapping_add(1);
        }
        if !to_us && !group {
            return;
        }
        if !from_ap {
            return;
        }
        let fc = frame.first().copied().unwrap_or(0);
        let step = match fc & 0xFC {
            0xB0 => wlan::parse_auth(frame).and_then(|auth| {
                self.sme
                    .auth_response(auth.from, auth.transaction, auth.status)
            }),
            0x10 | 0x30 => match wlan::parse_assoc(frame) {
                Some(response) => {
                    let step =
                        self.sme
                            .assoc_response(response.from, response.status, response.aid);
                    if let Some(Step::Associated { aid }) = step {
                        self.joined(aid, response.elements);
                    }
                    step
                }
                None => None,
            },
            0xC0 | 0xA0 => wlan::parse_leave(frame)
                .filter(|left| left.to == self.mac || left.to == [0xFF; 6])
                .and_then(|left| self.sme.deauthenticated(left.from, left.reason)),
            _ if fc & 0x0C == 0x08 => {
                if matches!(self.sme.state(), State::Associated { .. }) {
                    let mut eth = [0; ETHERNET_MAX];
                    if let Ok(received) = wlan::to_ethernet(frame, decrypted, &mut eth) {
                        self.counters.received = self.counters.received.wrapping_add(1);
                        if eth.get(12..14) == Some(&ETH_P_PAE[..]) {
                            self.counters.received_eapol =
                                self.counters.received_eapol.wrapping_add(1);
                            eapol_line(
                                b"wifi: eapol in",
                                frame,
                                eth.get(..received.len).unwrap_or(&[]),
                            );
                        }
                        self.queue.push(eth.get(..received.len).unwrap_or(&[]));
                    } else {
                        self.counters.refused = self.counters.refused.wrapping_add(1);
                    }
                }
                None
            }
            _ => None,
        };
        if let Some(step) = step {
            self.act(step, now);
        }
    }

    /// L'association acceptée : ce que le micrologiciel doit savoir du
    /// point d'accès.
    fn joined(&mut self, aid: u16, elements: &[u8]) {
        let Some(target) = self.target else {
            return;
        };
        let band = band(target.channel);
        let peer = Peer {
            aid,
            rates: assoc::rate_mask(band, target.rates()),
            ht: assoc::peer_ht(elements, target.wmm),
            rssi: self.rssi,
        };
        if let Some(session) = self.session.as_mut()
            && let Err(error) =
                self.link
                    .associated(&mut self.dev, &mut self.buffer, session, &peer)
        {
            self.news = Some(News::Broken("associated", error));
        }
    }

    /// Fait ce que demande la conduite de l'association.
    fn act(&mut self, step: Step, now: u64) {
        let Some(target) = self.target else {
            return;
        };
        let mut frame = [0; FRAME_MAX];
        let built = match step {
            Step::SendAuth => {
                let seq = self.next_seq();
                wlan::auth_request(&mut frame, self.mac, target.bssid, seq)
            }
            Step::SendAssoc => {
                let seq = self.next_seq();
                let rsne = target
                    .rsn
                    .filter(|rsn| rsn.psk && rsn.ccmp)
                    .map(|_| &RSNE_WPA2_PSK_CCMP[..]);
                wlan::assoc_request(
                    &mut frame,
                    &AssocRequest {
                        sta: self.mac,
                        bssid: target.bssid,
                        seq,
                        band: band(target.channel),
                        ssid: target.ssid(),
                        rates: target.rates(),
                        listen_interval: LISTEN_INTERVAL,
                        rsne,
                        wmm: target.wmm,
                    },
                )
            }
            Step::Associated { aid } => {
                self.news = Some(News::Associated(aid));
                return;
            }
            Step::Failed(why) => {
                self.news = Some(News::Failed(why));
                if let Some(session) = self.session.take()
                    && let Err(error) = self.link.leave(&mut self.dev, &mut self.buffer, session)
                {
                    self.news = Some(News::Broken("leave", error));
                }
                self.key = None;
                return;
            }
        };
        let sent = built.and_then(|len| self.transmit_mgmt(frame.get(..len).unwrap_or(&[])));
        if let Err(error) = sent {
            self.news = Some(News::Broken("send", error));
        }
        self.sme.sent(now);
    }

    #[cfg_attr(not(feature = "essai-arret"), allow(dead_code))]
    /// Arrête le DMA et rend la carte : le pilote n'y touche plus ensuite.
    pub fn stop(mut self) -> D {
        self.disassociate();
        if let Err(error) = pci::deinit(&mut self.dev) {
            self.news = Some(News::Broken("dma stop", error));
        }
        self.dev
    }
}

/// Une trame EAPOL au journal, sans rien de secret : numéro de séquence
/// 802.11 et bit de répétition, informations de clé, compteur de rejeu.
fn eapol_line(what: &[u8], frame: &[u8], eth: &[u8]) {
    let be = |at: usize, len: usize| {
        eth.get(at..at.saturating_add(len)).map_or(0, |bytes| {
            bytes.iter().fold(0_u64, |acc, b| acc << 8 | u64::from(*b))
        })
    };
    let seq = frame
        .get(22..24)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map_or(0, |b| u64::from(u16::from_le_bytes(b) >> 4));
    let retry = frame.get(1).map_or(0, |flags| u64::from(flags >> 3 & 1));
    quartz_rt::Line::new()
        .text(what)
        .text(b" seq ")
        .decimal(seq)
        .text(b" retry ")
        .decimal(retry)
        .text(b" info ")
        .decimal(be(19, 2))
        .text(b" replay ")
        .decimal(be(23, 8))
        .text(b" len ")
        .decimal(eth.len() as u64)
        .say();
}

/// Un réseau vu, sous la forme du protocole des trames.
fn wire_bss(network: &Network) -> wire::Bss {
    let security = match network.security {
        scan::Security::Open => wire::Security::Open,
        scan::Security::Legacy => wire::Security::Wep,
        scan::Security::Rsn => match network.rsn {
            Some(rsn) if rsn.psk && rsn.ccmp => wire::Security::Wpa2Personal,
            Some(rsn) if rsn.sae => wire::Security::Wpa3Personal,
            _ => wire::Security::Enterprise,
        },
    };
    wire::Bss {
        bssid: network.bssid,
        ssid: network.ssid,
        ssid_len: network.ssid_len.min(32),
        channel: u16::from(network.channel),
        signal_dbm: network.signal.unwrap_or(-100),
        security,
    }
}
