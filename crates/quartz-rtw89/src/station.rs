// SPDX-License-Identifier: BSD-3-Clause
// Portage de fw.c, cam.c, mac.c et pci.c du pilote rtw89 de Linux
// (rtw89_h2c_tx, rtw89_h2c_tx_and_wait, rtw89_fw_h2c_role_maintain,
// rtw89_fw_h2c_join_info, rtw89_fw_h2c_cam, rtw89_cam_fill_addr_cam_info,
// rtw89_cam_fill_bssid_cam_info, rtw89_hw_scan_start et
// rtw89_hw_scan_complete), sous « GPL-2.0 OR BSD-3-Clause », pris ici sous
// BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Le dialogue avec le micrologiciel en marche : commandes H2C sur
//! l'anneau des commandes, réponses lues dans la file de réception ; puis
//! un rôle de station et un balayage passif.

mod active;

use crate::channel::Band;
use crate::fwdl::wd;
use crate::h2c::{self, Sequence};
use crate::mac_init;
use crate::pci::{Commands, Queue, RX_BUFFER_BYTES, Receiver};
use crate::rx::{self, Event, Packet};
use crate::scan::{self, CHANNEL_ENTRY, CHANNELS};
use crate::tx::{self, Kind, Transmitter};
use crate::{Dma, Error, Host};
use quartz_80211::networks::{self, Network};

/// Attente d'une réponse du micrologiciel : 1 s par pas de 100 µs
/// (Linux : `RTW89_C2H_TIMEOUT`, 1 s).
const REPLY_POLLS: u32 = 10_000;
const POLL_US: u32 = 100;
/// Attente de la fin du balayage : 20 s. La liste dure 13 × 45 ms
/// + 25 × 105 ms, un peu plus de 3 s.
const SCAN_POLLS: u32 = 200_000;
/// Un tampon de réception.
pub type Buffer = [u8; RX_BUFFER_BYTES];

/// Le lien avec le micrologiciel : l'anneau des commandes, les files de
/// réception et le numéro de la prochaine commande.
#[derive(Debug)]
pub struct Link {
    commands: Commands,
    receiver: Receiver,
    seq: Sequence,
    /// L'émission par l'hôte : ses tampons reviennent par les rapports de
    /// libération que lit [`Link::receive`].
    tx: Transmitter,
    released: tx::Released,
}

impl Link {
    /// Reprend l'anneau des commandes laissé par [`crate::fwdl::boot`].
    #[must_use]
    pub fn new(commands: Commands) -> Self {
        Self {
            commands,
            receiver: Receiver::new(),
            seq: Sequence::default(),
            tx: Transmitter::new(Band::Band2G, crate::assoc::MACID),
            released: tx::Released {
                acked: 0,
                failed: 0,
            },
        }
    }

    /// Émet la trame 802.11 `frame` (voir [`Transmitter::send`]).
    ///
    /// # Errors
    ///
    /// Celles de [`Transmitter::send`] ; [`Error::Timeout`] : tous les
    /// tampons attendent leur rapport, réessayer après une réception.
    pub fn transmit<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        frame: &[u8],
        kind: Kind,
        security: Option<tx::Security>,
    ) -> Result<(), Error> {
        self.tx.send(dev, frame, kind, security)
    }

    /// Trames émises acquittées et perdues depuis l'ouverture, d'après les
    /// rapports de libération (compteurs qui tournent).
    #[must_use]
    pub const fn released(&self) -> tx::Released {
        self.released
    }

    /// Tampons d'émission posés pas encore rendus : (données, gestion).
    #[must_use]
    pub const fn in_flight(&self) -> (u8, u8) {
        self.tx.in_flight()
    }

    /// La bande du canal courant, pour le débit des trames de gestion.
    pub const fn set_band(&mut self, band: Band) {
        self.tx.set_band(band);
    }

    /// Envoie une commande H2C (`rtw89_h2c_tx`) ; rend son numéro.
    ///
    /// # Errors
    ///
    /// Celles de [`Commands::send`].
    pub fn send<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        (cat, class, func): (u8, u8, u8),
        payload: &[u8],
        done_ack: bool,
    ) -> Result<u8, Error> {
        let (header, seq) = self.seq.header(cat, class, func, done_ack, payload.len());
        let len = payload
            .len()
            .checked_add(h2c::HEADER)
            .ok_or(Error::Corrupt)?;
        self.commands
            .send(dev, &[&wd(len, false)?, &header, payload])?;
        Ok(seq)
    }

    /// Comme [`Link::send`], l'accusé de réception toujours demandé
    /// (`rack` de `rtw89_h2c_pkt_set_hdr`, que `rtw89_cam_send_sec_key_cmd`
    /// pose sans demander la fin).
    ///
    /// # Errors
    ///
    /// Celles de [`Commands::send`].
    pub fn send_acked<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        (cat, class, func): (u8, u8, u8),
        payload: &[u8],
    ) -> Result<u8, Error> {
        let (header, seq) = self
            .seq
            .header_acked(cat, class, func, true, false, payload.len());
        let len = payload
            .len()
            .checked_add(h2c::HEADER)
            .ok_or(Error::Corrupt)?;
        self.commands
            .send(dev, &[&wd(len, false)?, &header, payload])?;
        Ok(seq)
    }

    /// Nombre de tampons reçus, par file (RXQ, RPQ).
    #[must_use]
    pub const fn taken(&self) -> [u32; 2] {
        self.receiver.taken()
    }

    /// Le prochain paquet de la file de réception, lu dans `buffer` ; les
    /// rapports de libération (RPQ) rendent leurs tampons à l'émission
    /// (un rapport illisible est perdu).
    ///
    /// # Errors
    ///
    /// Celles de [`Receiver::take`].
    pub fn receive<'b, D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &'b mut Buffer,
    ) -> Result<Option<Packet<'b>>, Error> {
        while self.receiver.take(dev, Queue::Rpq, buffer)? {
            if let Ok(released) = self.tx.reclaim(buffer) {
                self.released.acked = self.released.acked.wrapping_add(released.acked);
                self.released.failed = self.released.failed.wrapping_add(released.failed);
            }
        }
        if !self.receiver.take(dev, Queue::Rxq, buffer)? {
            return Ok(None);
        }
        // Un paquet illisible est perdu, pas fatal.
        Ok(Some(rx::parse(buffer).unwrap_or(Packet::Other)))
    }

    /// Envoie une commande de la catégorie MAC et attend sa fin
    /// (`rtw89_h2c_tx_and_wait`) ; les paquets reçus entre-temps passent
    /// par `other`. Rend le code de retour du micrologiciel, que Linux ne
    /// lit que pour quelques commandes.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] sans réponse en 1 s ; celles de l'envoi.
    pub fn command<D, F>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        (class, func): (u8, u8),
        payload: &[u8],
        mut other: F,
    ) -> Result<u8, Error>
    where
        D: Host + Dma,
        F: FnMut(Packet<'_>),
    {
        let seq = self.send(dev, (h2c::CAT_MAC, class, func), payload, true)?;
        for _ in 0..REPLY_POLLS {
            match self.receive(dev, buffer)? {
                Some(Packet::C2h(message)) => match rx::event(&message) {
                    Ok(Event::Done {
                        class: done_class,
                        func: done_func,
                        status,
                        seq: done_seq,
                    }) if done_class == class && done_func == func && done_seq == seq => {
                        return Ok(status);
                    }
                    _ => other(Packet::C2h(message)),
                },
                Some(packet) => other(packet),
                None => dev.pause(POLL_US),
            }
        }
        Err(Error::Timeout)
    }

    /// Déclare au micrologiciel une station (macid 0, port 0, bande 0)
    /// non associée, d'adresse `mac` : port 0 réglé
    /// ([`crate::port::update`]), macid délié, `rtw89_fw_h2c_role_maintain`
    /// (création), `rtw89_fw_h2c_join_info` (déconnexion) et
    /// `rtw89_fw_h2c_cam` (table d'adresses). Rend les trois codes de
    /// retour, que Linux ne lit pas.
    ///
    /// # Errors
    ///
    /// Celles de [`Link::command`].
    pub fn station<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        mac: [u8; 6],
    ) -> Result<[u8; 3], Error> {
        let ignore = |_: Packet<'_>| {};
        // rtw89_mac_vif_init : le port, puis le macid 0 délié.
        crate::port::update(dev)?;
        self.send(
            dev,
            (h2c::CAT_MAC, h2c::CL_FW_OFLD, h2c::FUNC_MACID_PAUSE),
            &macid_unpause(),
            false,
        )?;
        let role = self.command(
            dev,
            buffer,
            (h2c::CL_MEDIA_RPT, h2c::FUNC_ROLE_MAINTAIN),
            &role_maintain(),
            ignore,
        )?;
        let join = self.command(
            dev,
            buffer,
            (h2c::CL_MEDIA_RPT, h2c::FUNC_JOININFO),
            &join_info_disconnected(),
            ignore,
        )?;
        let cam = self.command(
            dev,
            buffer,
            (h2c::CL_ADDR_CAM, h2c::FUNC_ADDR_CAM),
            &addr_cam(mac, [0; 6]),
            ignore,
        )?;
        Ok([role, join, cam])
    }

    /// Balaye tous les [`CHANNELS`] sans émettre (`rtw89_hw_scan_start`,
    /// puis la liste et l'ordre de départ) ; chaque réseau entendu passe
    /// par `found`, avec son signal quand le rapport du PPDU suit. Le
    /// filtre de réception normal est remis à la fin, même en cas
    /// d'erreur (`rtw89_hw_scan_complete`).
    ///
    /// # Errors
    ///
    /// Celles de [`Link::command`] ; [`Error::Timeout`] si la fin du
    /// balayage n'est pas annoncée en 20 s.
    pub fn scan<D, F>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        heard: &mut Heard,
        found: F,
    ) -> Result<(), Error>
    where
        D: Host + Dma,
        F: FnMut(Network),
    {
        mac_init::rx_filter(dev, true)?;
        let mut state = Scan {
            listening: 0,
            pending: [None; 8],
            ended: false,
            heard: Heard::default(),
            found,
        };
        let result = self.scan_inner(dev, buffer, &mut state);
        for network in state.pending.iter_mut().filter_map(Option::take) {
            (state.found)(network);
        }
        *heard = state.heard;
        let restored = mac_init::rx_filter(dev, false);
        result.and(restored)
    }

    fn scan_inner<D, F>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        state: &mut Scan<F>,
    ) -> Result<(), Error>
    where
        D: Host + Dma,
        F: FnMut(Network),
    {
        self.command(
            dev,
            buffer,
            (h2c::CL_FW_OFLD, h2c::FUNC_ADD_SCANOFLD_CH),
            &channel_list()?,
            |packet| state.handle(packet),
        )
        .and_then(accepted)?;
        self.command(
            dev,
            buffer,
            (h2c::CL_FW_OFLD, h2c::FUNC_SCANOFLD),
            &scan::scan_order(true),
            |packet| state.handle(packet),
        )
        .and_then(accepted)?;
        for _ in 0..SCAN_POLLS {
            if state.ended {
                return Ok(());
            }
            match self.receive(dev, buffer)? {
                Some(packet) => state.handle(packet),
                None => dev.pause(POLL_US),
            }
        }
        if state.ended {
            Ok(())
        } else {
            Err(Error::Timeout)
        }
    }
}

/// Le code de retour d'une commande de balayage : Linux n'en lit que les
/// six bits bas (`RTW89_C2H_SCAN_DONE_ACK_RETURN`), 0 voulant dire faite.
fn accepted(status: u8) -> Result<(), Error> {
    match status & 0x3F {
        0 => Ok(()),
        code => Err(Error::Rejected(code)),
    }
}

/// Un balayage en cours : le canal écouté, la dernière balise de chaque
/// PPDU en attente de son rapport, la fin annoncée.
struct Scan<F> {
    listening: u8,
    pending: [Option<Network>; 8],
    ended: bool,
    heard: Heard,
    found: F,
}

/// Ce qu'un balayage a reçu, pour le diagnostic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Heard {
    /// Trames 802.11.
    pub frames: u32,
    /// Rapports de PPDU.
    pub reports: u32,
    /// Messages du micrologiciel.
    pub messages: u32,
    /// Canaux annoncés par le micrologiciel.
    pub channels: u32,
    /// Autres paquets.
    pub others: u32,
    /// Les quatre premiers messages : catégorie, classe, fonction et
    /// premier mot du contenu.
    pub first: [(u8, u8, u8, u32); 4],
}

impl<F: FnMut(Network)> Scan<F> {
    fn handle(&mut self, packet: Packet<'_>) {
        match packet {
            Packet::Frame { frame, ppdu } => {
                self.heard.frames = self.heard.frames.saturating_add(1);
                let Some(network) = networks::network(frame, self.listening) else {
                    return;
                };
                if let Some(older) = self
                    .pending
                    .get_mut(usize::from(ppdu))
                    .and_then(|slot| slot.replace(network))
                {
                    (self.found)(older);
                }
            }
            Packet::PpduStatus {
                report,
                ppdu,
                mac_info,
            } => {
                self.heard.reports = self.heard.reports.saturating_add(1);
                if let Some(mut network) = self
                    .pending
                    .get_mut(usize::from(ppdu))
                    .and_then(Option::take)
                {
                    network.signal = rx::signal(report, mac_info);
                    (self.found)(network);
                }
            }
            Packet::C2h(message) => {
                let w2 = message
                    .body
                    .get(..4)
                    .and_then(|bytes| bytes.try_into().ok())
                    .map_or(0, u32::from_le_bytes);
                if let Some(slot) = usize::try_from(self.heard.messages)
                    .ok()
                    .and_then(|at| self.heard.first.get_mut(at))
                {
                    *slot = (message.cat, message.class, message.func, w2);
                }
                self.heard.messages = self.heard.messages.saturating_add(1);
                match rx::event(&message) {
                    Ok(Event::EnterChannel(channel)) => {
                        self.heard.channels = self.heard.channels.saturating_add(1);
                        self.listening = channel;
                    }
                    Ok(Event::ScanEnd) => self.ended = true,
                    _ => {}
                }
            }
            Packet::Other => self.heard.others = self.heard.others.saturating_add(1),
        }
    }
}

/// La liste des canaux (`struct rtw89_h2c_chinfo`) : nombre, taille d'un
/// élément en mots, puis les éléments.
fn channel_list() -> Result<[u8; 4 + CHANNEL_ENTRY * CHANNELS.len()], Error> {
    let mut list = [0u8; 4 + CHANNEL_ENTRY * CHANNELS.len()];
    let count = u8::try_from(CHANNELS.len()).map_err(|_| Error::Corrupt)?;
    let words = u8::try_from(CHANNEL_ENTRY / 4).map_err(|_| Error::Corrupt)?;
    for (at, byte) in list.iter_mut().zip([count, words, 0, 0]) {
        *at = byte;
    }
    if let Some(entries) = list.get_mut(4..) {
        for (chunk, channel) in entries.chunks_exact_mut(CHANNEL_ENTRY).zip(CHANNELS) {
            chunk.copy_from_slice(&scan::channel_entry(channel));
        }
    }
    Ok(list)
}

/// Le contenu de `macid_pause` qui délie le macid 0
/// (`rtw89_fw_h2c_macid_pause`, `pause` faux) : `pause_grp` nul, puis
/// `mask_grp` avec le seul bit 0.
#[must_use]
pub fn macid_unpause() -> [u8; 32] {
    let mut payload = [0; 32];
    if let Some(mask) = payload.get_mut(16) {
        *mask = 1;
    }
    payload
}

/// Le contenu de `role_maintain` pour une station créée sur le macid 0
/// (`rtw89_fw_h2c_role_maintain`, `RTW89_ROLE_CREATE`, `RTW89_WIFI_ROLE_STATION`).
#[must_use]
pub fn role_maintain() -> [u8; 4] {
    // self_role 0 (client), upd_mode 0 (RTW89_ROLE_CREATE), wifi_role 1
    // (station), aux bits 16:13.
    (1u32 << 13).to_le_bytes()
}

/// Le contenu de `join_info` pour une station déconnectée
/// (`rtw89_fw_h2c_join_info`, `RTW89_FWROLE_DIS_CONN`).
#[must_use]
pub fn join_info_disconnected() -> [u8; 4] {
    // op 1 (déconnexion), net_type 0 (sans lien), wifi_role 1 (station).
    (1u32 << 8 | 1 << 26).to_le_bytes()
}

/// `rtw89_cam_addr_hash` : le ou exclusif des octets de l'adresse.
fn hash(address: [u8; 6]) -> u32 {
    u32::from(address.iter().fold(0, |hash, byte| hash ^ byte))
}

/// La table d'adresses de la station (`struct rtw89_h2c_addr_cam_v0`,
/// remplie par `rtw89_cam_fill_addr_cam_info` et
/// `rtw89_cam_fill_bssid_cam_info`) : entrée 0 de 0x40 octets, adresse
/// propre `mac`, point d'accès `bssid`, macid 0, port 0.
#[must_use]
pub fn addr_cam(mac: [u8; 6], bssid: [u8; 6]) -> [u8; 60] {
    let [s0, s1, s2, s3, s4, s5] = mac.map(u32::from);
    let [t0, t1, t2, t3, t4, t5] = bssid.map(u32::from);
    let mut words = [0u32; 15];
    // w1 : index 0, décalage 0, longueur ADDR_CAM_ENT_SIZE.
    words[1] = 0x40 << 16;
    // w2 : valide, sans lien, hachages des deux adresses.
    words[2] = 1 | hash(mac) << 16 | hash(bssid) << 24;
    words[4] = s0 | s1 << 8 | s2 << 16 | s3 << 24;
    words[5] = s4 | s5 << 8 | t0 << 16 | t1 << 24;
    words[6] = t2 | t3 << 8 | t4 << 16 | t5 << 24;
    // w12 : entrée BSSID 0, longueur BSSID_CAM_ENT_SIZE.
    words[12] = 0x08 << 16;
    // w13 : valide, les six octets comparés (RTW89_BSSID_MATCH_ALL).
    words[13] = 1 | 0x3F << 2 | t0 << 16 | t1 << 24;
    words[14] = t2 | t3 << 8 | t4 << 16 | t5 << 24;
    let mut out = [0u8; 60];
    for (chunk, word) in out.chunks_exact_mut(4).zip(words) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    out
}
