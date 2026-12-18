// SPDX-License-Identifier: BSD-3-Clause
// Portage de fw.c du pilote rtw89 de Linux (rtw89_h2c_pkt_set_hdr,
// rtw89_fw_h2c_role_maintain, rtw89_fw_h2c_join_info,
// rtw89_fw_h2c_scan_list_offload_ax, rtw89_fw_h2c_scan_offload_ax),
// sous « GPL-2.0 OR BSD-3-Clause », pris ici sous BSD-3-Clause.
// Copyright(c) 2019-2026 Realtek Corporation
//! Les commandes au micrologiciel (H2C) : leur en-tête de 8 octets et le
//! contenu de celles qu'il faut pour balayer.

/// Longueur de l'en-tête H2C (`H2C_HEADER_LEN`).
pub const HEADER: usize = 8;
/// Catégorie MAC (`H2C_CAT_MAC`).
pub const CAT_MAC: u8 = 1;
/// Classe des rôles (`H2C_CL_MAC_MEDIA_RPT`).
pub const CL_MEDIA_RPT: u8 = 8;
/// Classe du délestage (`H2C_CL_MAC_FW_OFLD`).
pub const CL_FW_OFLD: u8 = 9;
/// Classe de la table d'adresses (`H2C_CL_MAC_ADDR_CAM_UPDATE`).
pub const CL_ADDR_CAM: u8 = 6;
/// `H2C_FUNC_MAC_JOININFO`.
pub const FUNC_JOININFO: u8 = 0;
/// `H2C_FUNC_MAC_FWROLE_MAINTAIN`.
pub const FUNC_ROLE_MAINTAIN: u8 = 4;
/// `H2C_FUNC_MAC_ADDR_CAM_UPD`.
pub const FUNC_ADDR_CAM: u8 = 0;
/// `H2C_FUNC_MAC_MACID_PAUSE` (classe `H2C_CL_MAC_FW_OFLD`).
pub const FUNC_MACID_PAUSE: u8 = 0x8;
/// `H2C_FUNC_ADD_SCANOFLD_CH`.
pub const FUNC_ADD_SCANOFLD_CH: u8 = 0x16;
/// `H2C_FUNC_SCANOFLD`.
pub const FUNC_SCANOFLD: u8 = 0x17;
/// Catégorie des algorithmes (`H2C_CAT_OUTSRC`).
pub const CAT_OUTSRC: u8 = 2;
/// Classe de l'adaptation de débit (`H2C_CL_OUTSRC_RA`).
pub const CL_OUTSRC_RA: u8 = 1;
/// `H2C_FUNC_OUTSRC_RA_MACIDCFG`.
pub const FUNC_RA_MACIDCFG: u8 = 0;
/// Classe des tables par macid (`H2C_CL_MAC_FR_EXCHG`).
pub const CL_FR_EXCHG: u8 = 5;
/// `H2C_FUNC_MAC_CCTLINFO_UD`, la table CMAC de la RTL8851B
/// (`h2c_cctl_func_id`).
pub const FUNC_CCTLINFO_UD: u8 = 2;
/// Classe de la table des clés (`H2C_CL_MAC_SEC_CAM`).
pub const CL_SEC_CAM: u8 = 0xA;
/// `H2C_FUNC_MAC_SEC_UPD`.
pub const FUNC_SEC_UPD: u8 = 1;

/// Le numéro de la prochaine commande et l'en-tête qui va avec.
#[derive(Debug, Default)]
pub struct Sequence(u8);

impl Sequence {
    /// L'en-tête d'une commande de `len` octets (`rtw89_h2c_pkt_set_hdr`) ;
    /// en génération AX, l'accusé de réception est forcé une fois sur
    /// quatre. Rend aussi le numéro donné, que reprend l'accusé de fin.
    #[must_use]
    pub fn header(
        &mut self,
        cat: u8,
        class: u8,
        func: u8,
        done_ack: bool,
        len: usize,
    ) -> ([u8; HEADER], u8) {
        self.header_acked(cat, class, func, false, done_ack, len)
    }

    /// Comme [`Sequence::header`], l'accusé de réception demandé si
    /// `rec_ack` (`rack` de `rtw89_h2c_pkt_set_hdr`), en plus d'une fois
    /// sur quatre.
    #[must_use]
    pub fn header_acked(
        &mut self,
        cat: u8,
        class: u8,
        func: u8,
        rec_ack: bool,
        done_ack: bool,
        len: usize,
    ) -> ([u8; HEADER], u8) {
        let seq = self.0;
        self.0 = seq.wrapping_add(1);
        let rec_ack = rec_ack || seq.is_multiple_of(4);
        let hdr0 = u32::from(cat & 0x3)
            | u32::from(class & 0x3F) << 2
            | u32::from(func) << 8
            | u32::from(seq) << 24;
        let total = u32::try_from(len.saturating_add(HEADER)).unwrap_or(u32::MAX) & 0x3FFF;
        let hdr1 = total | u32::from(rec_ack) << 14 | u32::from(done_ack) << 15;
        let mut out = [0; HEADER];
        out[..4].copy_from_slice(&hdr0.to_le_bytes());
        out[4..].copy_from_slice(&hdr1.to_le_bytes());
        (out, seq)
    }
}
