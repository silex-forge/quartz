// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2012-2014, 2018-2026 Intel Corporation
// Copyright (C) 2013-2015 Intel Mobile Communications GmbH
// Copyright (C) 2016-2017 Intel Deutschland GmbH
// Portage de `iwl_cmd_header_wide`, `iwl_tfh_tfd`, `iwl_rx_packet` et des
// numéros de commandes (fw/api/cmdhdr.h, iwl-fh.h, iwl-trans.h,
// fw/api/commands.h, fw/api/nvm-reg.h, Linux v7.4), sous BSD-3-Clause.
//! Commandes vers le micrologiciel et paquets qu'il rend (jalon J3).
//!
//! Une commande part par la file de commandes : un descripteur de
//! transfert (TFD) de 256 octets nomme jusqu'à 25 tampons ; le premier
//! porte l'en-tête large de 8 octets. Le micrologiciel répond par
//! l'anneau de réception : un paquet, tenu pour hostile, lu borné par son
//! tampon.

use core::fmt;

use quartz_wire::discreet::Bytes;

/// File des commandes (`IWL_MVM_DQA_CMD_QUEUE`).
pub const CMD_QUEUE: u8 = 0;
/// Tampons d'un TFD au plus (`IWL_TFH_NUM_TBS`).
pub const MAX_TBS: usize = 25;
/// Taille d'un TFD (`struct iwl_tfh_tfd`).
pub const TFD_SIZE: usize = 256;
/// Taille de l'en-tête large (`struct iwl_cmd_header_wide`).
pub const HEADER_SIZE: usize = 8;

/// Groupe des commandes du système (`SYSTEM_GROUP`).
pub const SYSTEM_GROUP: u8 = 0x2;
/// Groupe de la régulation et de la NVM (`REGULATORY_AND_NVM_GROUP`).
pub const REGULATORY_AND_NVM_GROUP: u8 = 0xC;
/// Réglage étendu de l'initialisation (`INIT_EXTENDED_CFG_CMD`, groupe système).
pub const INIT_EXTENDED_CFG_CMD: u8 = 0x03;
/// Fin des accès à la NVM (`NVM_ACCESS_COMPLETE`, groupe régulation).
pub const NVM_ACCESS_COMPLETE: u8 = 0x00;
/// Lecture de la NVM (`NVM_GET_INFO`, groupe régulation).
pub const NVM_GET_INFO: u8 = 0x02;
/// Notification de fin d'initialisation (`INIT_COMPLETE_NOTIF`, groupe 0).
pub const INIT_COMPLETE_NOTIF: u8 = 0x04;
/// Notification de fin du PNVM (`PNVM_INIT_COMPLETE_NTFY`, groupe régulation).
pub const PNVM_INIT_COMPLETE_NTFY: u8 = 0xFE;

/// Bit de séquence d'un paquet que personne n'a demandé (`SEQ_RX_FRAME`).
const SEQ_RX_FRAME: u16 = 0x8000;
/// Longueur dans `len_n_flags` (`FH_RSCSR_FRAME_SIZE_MSK`).
const FRAME_SIZE_MASK: u32 = 0x3FFF;
/// « Rien ici » (`FH_RSCSR_FRAME_INVALID`).
const FRAME_INVALID: u32 = 0x5555_0000;
/// Mot de longueur et en-tête court d'un paquet.
pub const PACKET_HEAD: usize = 8;

/// Une commande : son groupe, son numéro, sa version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    /// Groupe (`group_id`).
    pub group: u8,
    /// Numéro dans le groupe (`cmd`).
    pub id: u8,
    /// Version de l'API (`version`).
    pub version: u8,
}

/// Séquence d'une commande : file sur 5 bits, indice sur 8
/// (`QUEUE_TO_SEQ`, `INDEX_TO_SEQ`).
#[must_use]
pub const fn sequence(queue: u8, index: u8) -> u16 {
    ((queue as u16 & 0x1F) << 8) | index as u16
}

/// L'en-tête large d'une commande de `length` octets de charge.
#[must_use]
pub fn header(command: Command, sequence: u16, length: u16) -> [u8; HEADER_SIZE] {
    let [s0, s1] = sequence.to_le_bytes();
    let [l0, l1] = length.to_le_bytes();
    [
        command.id,
        command.group,
        s0,
        s1,
        l0,
        l1,
        0,
        command.version,
    ]
}

/// Un TFD qui nomme `tbs` (adresse de bus, longueur) ; `None` sans tampon,
/// avec plus de [`MAX_TBS`] tampons, ou un tampon vide.
#[must_use]
pub fn tfd(tbs: &[(u64, u16)]) -> Option<[u8; TFD_SIZE]> {
    if tbs.is_empty() || tbs.len() > MAX_TBS || tbs.iter().any(|(_, len)| *len == 0) {
        return None;
    }
    let mut made = [0u8; TFD_SIZE];
    let count = u16::try_from(tbs.len()).ok()?;
    made.get_mut(..2)?.copy_from_slice(&count.to_le_bytes());
    for (slot, (address, len)) in made
        .get_mut(2..2 + MAX_TBS * 10)?
        .chunks_exact_mut(10)
        .zip(tbs)
    {
        slot.get_mut(..2)?.copy_from_slice(&len.to_le_bytes());
        slot.get_mut(2..)?.copy_from_slice(&address.to_le_bytes());
    }
    Some(made)
}

/// Pourquoi un paquet est refusé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketError {
    /// Plus court que son en-tête, ou plus long que son tampon.
    Length,
    /// Le motif « rien ici » de la carte.
    Invalid,
}

/// Une séquence de notification, pas de réponse (`SEQ_RX_FRAME`).
const fn unsolicited(sequence: u16) -> bool {
    sequence & SEQ_RX_FRAME != 0
}

/// L'en-tête d'un paquet : mot de longueur et en-tête court.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Numéro (`hdr.cmd`).
    pub cmd: u8,
    /// Groupe (`hdr.group_id`).
    pub group: u8,
    /// Séquence (`hdr.sequence`).
    pub sequence: u16,
    /// Octets de charge annoncés, en-tête de 4 octets ôté
    /// (`iwl_rx_packet_payload_len`), à borner par l'appelant.
    pub payload_len: usize,
}

impl Header {
    /// Lit l'en-tête `head`.
    ///
    /// # Errors
    ///
    /// [`PacketError::Invalid`] pour le motif « rien ici » ;
    /// [`PacketError::Length`] si la longueur annoncée est plus courte que
    /// l'en-tête.
    pub fn parse(head: [u8; PACKET_HEAD]) -> Result<Self, PacketError> {
        let [l0, l1, l2, l3, cmd, group, s0, s1] = head;
        let len_n_flags = u32::from_le_bytes([l0, l1, l2, l3]);
        if len_n_flags == FRAME_INVALID {
            return Err(PacketError::Invalid);
        }
        // La longueur compte l'en-tête de 4 octets.
        let payload_len = usize::try_from(len_n_flags & FRAME_SIZE_MASK)
            .ok()
            .and_then(|len| len.checked_sub(4))
            .ok_or(PacketError::Length)?;
        Ok(Self {
            cmd,
            group,
            sequence: u16::from_le_bytes([s0, s1]),
            payload_len,
        })
    }

    /// Une notification, pas une réponse (`SEQ_RX_FRAME`).
    #[must_use]
    pub const fn unsolicited(&self) -> bool {
        unsolicited(self.sequence)
    }
}

/// Un paquet rendu par le micrologiciel, lu dans son tampon.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Packet<'a> {
    /// Numéro (`hdr.cmd`).
    pub cmd: u8,
    /// Groupe (`hdr.group_id`).
    pub group: u8,
    /// Séquence (`hdr.sequence`).
    pub sequence: u16,
    /// La charge, bornée par la longueur annoncée et par le tampon.
    pub payload: &'a [u8],
}

impl fmt::Debug for Packet<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Packet")
            .field("cmd", &self.cmd)
            .field("group", &self.group)
            .field("sequence", &self.sequence)
            .field("payload", &Bytes(self.payload.len()))
            .finish()
    }
}

impl<'a> Packet<'a> {
    /// Lit le paquet au début de `buffer`.
    ///
    /// # Errors
    ///
    /// [`PacketError::Invalid`] pour le motif « rien ici » ;
    /// [`PacketError::Length`] si le tampon ne tient pas l'en-tête, ou si
    /// la longueur annoncée est plus courte que l'en-tête ou dépasse le
    /// tampon.
    pub fn parse(buffer: &'a [u8]) -> Result<Self, PacketError> {
        let (head, rest) = buffer
            .split_first_chunk::<PACKET_HEAD>()
            .ok_or(PacketError::Length)?;
        let header = Header::parse(*head)?;
        let payload = rest.get(..header.payload_len).ok_or(PacketError::Length)?;
        Ok(Self {
            cmd: header.cmd,
            group: header.group,
            sequence: header.sequence,
            payload,
        })
    }

    /// La file de la commande à laquelle il répond (`SEQ_TO_QUEUE`).
    #[must_use]
    pub const fn queue(&self) -> u8 {
        ((self.sequence >> 8) & 0x1F) as u8
    }

    /// L'indice de la commande dans sa file (`SEQ_TO_INDEX`).
    #[must_use]
    pub const fn index(&self) -> u8 {
        (self.sequence & 0xFF) as u8
    }

    /// Une notification, pas une réponse (`SEQ_RX_FRAME`).
    #[must_use]
    pub const fn unsolicited(&self) -> bool {
        unsolicited(self.sequence)
    }
}
