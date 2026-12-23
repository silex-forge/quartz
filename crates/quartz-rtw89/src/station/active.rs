// SPDX-License-Identifier: BSD-3-Clause
// Portage de rtw89_fw_h2c_add_pkt_offload, __rtw89_fw_h2c_add_pkt_offload,
// rtw89_fw_h2c_del_pkt_offload, rtw89_hw_scan_update_probe_req,
// rtw89_hw_scan_release_pkt_list, rtw89_hw_scan_start,
// rtw89_hw_scan_offload et rtw89_hw_scan_complete_cb (fw.c), du pilote
// rtw89 de Linux, sous « GPL-2.0 OR BSD-3-Clause », pris ici sous
// BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Le balayage actif : une requête de sonde par bande déposée chez le
//! micrologiciel, qui l'émet lui-même sur chaque canal, puis retirée.

use super::{Buffer, Heard, Link, POLL_US, REPLY_POLLS, SCAN_POLLS, Scan, accepted};
use crate::channel::Band;
use crate::fwdl::wd;
use crate::h2c;
use crate::mac_init;
use crate::probe::{self, PKT_OFLD_OP_ADD, PKT_OFLD_OP_DEL, PROBE_MAX};
use crate::rx::{self, Event, Packet};
use crate::scan;
use crate::{Dma, Error, Host};
use quartz_80211::networks::Network;

/// Bit `rack` du second mot d'en-tête (`H2C_HDR_REC_ACK`), octet 5.
const REC_ACK: u8 = 0x40;

impl Link {
    /// Envoie une commande avec les deux accusés demandés, comme
    /// `rtw89_h2c_pkt_set_hdr(…, rack = 1, dack = 1, …)` ; rend son numéro.
    fn send_both_acked<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        (class, func): (u8, u8),
        parts: [&[u8]; 2],
    ) -> Result<u8, Error> {
        let [head, tail] = parts;
        let payload = head.len().checked_add(tail.len()).ok_or(Error::Corrupt)?;
        let (mut header, seq) = self.seq.header(h2c::CAT_MAC, class, func, true, payload);
        if let Some(byte) = header.get_mut(5) {
            *byte |= REC_ACK;
        }
        let len = payload.checked_add(h2c::HEADER).ok_or(Error::Corrupt)?;
        self.commands
            .send(dev, &[&wd(len, false)?, &header, head, tail])?;
        Ok(seq)
    }

    /// [`Link::command`] avec les deux accusés demandés, comme Linux pour
    /// la liste des canaux et l'ordre de balayage.
    fn command_acked<D, F>(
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
        let seq = self.send_both_acked(dev, (class, func), [payload, &[]])?;
        for _ in 0..REPLY_POLLS {
            match self.receive(dev, buffer)? {
                Some(Packet::C2h(message)) => match rx::event(&message) {
                    Ok(Event::Done {
                        class: done_class,
                        func: done_func,
                        status,
                        seq: done_seq,
                    }) if (done_class, done_func, done_seq) == (class, func, seq) => {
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

    /// Une opération de délestage (`H2C_FUNC_PACKET_OFLD`) et l'attente de
    /// sa réponse `PKT_OFLD_RSP` (`RTW89_FW_OFLD_WAIT_COND_PKT_OFLD`) ;
    /// rend la longueur gardée par le micrologiciel, 0 pour un échec.
    fn packet_offload<D, F>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        (id, op): (u8, u8),
        frame: &[u8],
        mut other: F,
    ) -> Result<u16, Error>
    where
        D: Host + Dma,
        F: FnMut(Packet<'_>),
    {
        let command = probe::pkt_ofld_command(id, op, frame.len())?;
        self.send_both_acked(
            dev,
            (h2c::CL_FW_OFLD, probe::FUNC_PACKET_OFLD),
            [&command, frame],
        )?;
        for _ in 0..REPLY_POLLS {
            match self.receive(dev, buffer)? {
                Some(Packet::C2h(message)) => match probe::pkt_ofld_rsp(&message) {
                    Some(rsp) if (rsp.id, rsp.op) == (id, op) => return Ok(rsp.len),
                    _ => other(Packet::C2h(message)),
                },
                Some(packet) => other(packet),
                None => dev.pause(POLL_US),
            }
        }
        Err(Error::Timeout)
    }

    /// Retire le paquet `id` (`rtw89_fw_h2c_del_pkt_offload`).
    ///
    /// # Errors
    ///
    /// [`Error::Rejected`] si le micrologiciel ne l'avait pas ;
    /// [`Error::Timeout`] sans réponse en 1 s ; celles de l'envoi.
    pub fn del_pkt_offload<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        id: u8,
    ) -> Result<(), Error> {
        let ignore = |_: Packet<'_>| {};
        match self.packet_offload(dev, buffer, (id, PKT_OFLD_OP_DEL), &[], ignore)? {
            0 => Err(Error::Rejected(0)),
            _ => Ok(()),
        }
    }

    /// Dépose `frame` sous le numéro `id` (`rtw89_fw_h2c_add_pkt_offload`)
    /// : un ajout manqué est suivi d'un retrait (le micrologiciel a pu le
    /// garder) puis d'un second essai.
    ///
    /// # Errors
    ///
    /// [`Error::Rejected`] si les deux essais échouent ; celles de l'envoi.
    pub fn add_pkt_offload<D: Host + Dma>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        id: u8,
        frame: &[u8],
    ) -> Result<(), Error> {
        let mut result = Err(Error::Rejected(0));
        for _ in 0..2 {
            let ignore = |_: Packet<'_>| {};
            result = match self.packet_offload(dev, buffer, (id, PKT_OFLD_OP_ADD), frame, ignore) {
                Ok(0) => Err(Error::Rejected(0)),
                Ok(_) => return Ok(()),
                Err(error) => Err(error),
            };
            // Le retrait n'est pas vérifié, comme dans Linux.
            let _ = self.del_pkt_offload(dev, buffer, id);
        }
        result
    }

    /// Balaye tous les [`scan::CHANNELS`] en émettant une requête de sonde
    /// générique sur chacun (`rtw89_hw_scan_start` avec un SSID vide) :
    /// une sonde par bande déposée chez le micrologiciel
    /// ([`probe::probe_request`], adresse source `mac`), filtre de
    /// balayage, liste des canaux qui désigne la sonde de leur bande
    /// ([`probe::active_channel_list`]), ordre de départ, puis, à la fin et
    /// même en cas d'erreur, filtre normal et sondes retirées
    /// (`rtw89_hw_scan_complete_cb`). Chaque réseau entendu, balise ou
    /// réponse de sonde, passe par `found`.
    ///
    /// # Errors
    ///
    /// Celles de [`Link::add_pkt_offload`] (rien n'est alors balayé), de
    /// [`Link::command`] ; [`Error::Timeout`] si la fin du balayage n'est
    /// pas annoncée en 20 s.
    pub fn scan_active<D, F>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        heard: &mut Heard,
        mac: [u8; 6],
        found: F,
    ) -> Result<(), Error>
    where
        D: Host + Dma,
        F: FnMut(Network),
    {
        let probes: [(u8, probe::Frame); 2] = [
            (probe::PROBE_ID_2G, probe::probe_request(mac, Band::Band2G)),
            (probe::PROBE_ID_5G, probe::probe_request(mac, Band::Band5G)),
        ];
        let mut added = [false; 2];
        let mut offloaded = Ok(());
        for ((id, frame), done) in probes.iter().zip(added.iter_mut()) {
            offloaded = self.add_pkt_offload(dev, buffer, *id, frame.as_bytes());
            *done = offloaded.is_ok();
            if offloaded.is_err() {
                break;
            }
        }
        let result = offloaded.and_then(|()| {
            mac_init::rx_filter(dev, true)?;
            let mut state = Scan {
                listening: 0,
                pending: [None; 8],
                ended: false,
                heard: Heard::default(),
                found,
            };
            let result = self.scan_active_inner(dev, buffer, &mut state);
            for network in state.pending.iter_mut().filter_map(Option::take) {
                (state.found)(network);
            }
            *heard = state.heard;
            let restored = mac_init::rx_filter(dev, false);
            result.and(restored)
        });
        // rtw89_hw_scan_release_pkt_list : les retraits ne sont pas vérifiés.
        for ((id, _), done) in probes.iter().zip(added) {
            if done {
                let _ = self.del_pkt_offload(dev, buffer, *id);
            }
        }
        result
    }

    fn scan_active_inner<D, F>(
        &mut self,
        dev: &mut D,
        buffer: &mut Buffer,
        state: &mut Scan<F>,
    ) -> Result<(), Error>
    where
        D: Host + Dma,
        F: FnMut(Network),
    {
        self.command_acked(
            dev,
            buffer,
            (h2c::CL_FW_OFLD, h2c::FUNC_ADD_SCANOFLD_CH),
            &probe::active_channel_list()?,
            |packet| state.handle(packet),
        )
        .and_then(accepted)?;
        self.command_acked(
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

/// Garde la taille d'une sonde sous celle d'une commande H2C.
const _: () = assert!(PROBE_MAX < 0x3FFF);
