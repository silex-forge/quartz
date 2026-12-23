// SPDX-License-Identifier: BSD-3-Clause
//! Fichiers `.ucode` construits pour les essais : en-tête, TLV complétés
//! à 4 octets, sections et séparateurs, au format de `fw/file.h`.

use quartz_iwlwifi::ucode::{
    CPU1_CPU2_SEPARATOR, MAGIC, PAGING_SEPARATOR, TLV_CMD_VERSIONS, TLV_IML, TLV_LMAC_DEBUG_ADDRS,
    TLV_PAGING, TLV_SEC_RT, TLV_UMAC_DEBUG_ADDRS,
};

/// Un type de TLV que le chargement ignore (`IWL_UCODE_TLV_FLAGS`).
pub const TLV_OTHER: u32 = 18;

/// Un fichier en construction ; `bounds` garde la fin de chaque TLV.
pub struct File {
    pub bytes: Vec<u8>,
    pub bounds: Vec<usize>,
}

impl File {
    /// L'en-tête seul : mot nul, signature, texte, version 89,
    /// construction 7.
    pub fn new() -> Self {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&MAGIC.to_le_bytes());
        let mut text = [0u8; 64];
        text[..12].copy_from_slice(b"essai/quartz");
        bytes.extend_from_slice(&text);
        bytes.extend_from_slice(&89u32.to_le_bytes());
        bytes.extend_from_slice(&7u32.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        assert_eq!(bytes.len(), 88);
        Self {
            bounds: vec![bytes.len()],
            bytes,
        }
    }

    /// Ajoute un TLV, complété à 4 octets.
    pub fn tlv(mut self, kind: u32, data: &[u8]) -> Self {
        self.bytes.extend_from_slice(&kind.to_le_bytes());
        self.bytes
            .extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
        self.bytes.extend_from_slice(data);
        while !self.bytes.len().is_multiple_of(4) {
            self.bytes.push(0);
        }
        self.bounds.push(self.bytes.len());
        self
    }

    /// Ajoute une section placée à `offset`.
    pub fn section(self, offset: u32, data: &[u8]) -> Self {
        let mut body = offset.to_le_bytes().to_vec();
        body.extend_from_slice(data);
        self.tlv(TLV_SEC_RT, &body)
    }

    pub fn cpu_separator(self) -> Self {
        self.section(CPU1_CPU2_SEPARATOR, &[])
    }

    pub fn paging_separator(self) -> Self {
        self.section(PAGING_SEPARATOR, &[])
    }

    pub fn iml(self, data: &[u8]) -> Self {
        self.tlv(TLV_IML, data)
    }

    pub fn paging(self, size: u32) -> Self {
        self.tlv(TLV_PAGING, &size.to_le_bytes())
    }

    /// Les adresses des tables d'erreur (`IWL_UCODE_TLV_LMAC_DEBUG_ADDRS`,
    /// 32 octets, la table en tête ; `IWL_UCODE_TLV_UMAC_DEBUG_ADDRS`,
    /// 8 octets), comme le vrai fichier les donne.
    pub fn error_tables(self, lmac: u32, umac: u32) -> Self {
        let mut lmac_addrs = lmac.to_le_bytes().to_vec();
        lmac_addrs.resize(32, 0x11);
        let mut umac_addrs = umac.to_le_bytes().to_vec();
        umac_addrs.resize(8, 0x22);
        self.tlv(TLV_LMAC_DEBUG_ADDRS, &lmac_addrs)
            .tlv(TLV_UMAC_DEBUG_ADDRS, &umac_addrs)
    }

    /// Versions des commandes : `(commande, groupe, version de la
    /// commande, version de la notification)`, comme `iwl_fw_cmd_version`.
    /// Un TLV de capacités (`ENABLED_CAPABILITIES`) : rang et bits.
    pub fn capabilities(self, index: u32, flags: u32) -> Self {
        let mut data = index.to_le_bytes().to_vec();
        data.extend_from_slice(&flags.to_le_bytes());
        self.tlv(30, &data)
    }

    pub fn versions(self, entries: &[(u8, u8, u8, u8)]) -> Self {
        let bytes: Vec<u8> = entries
            .iter()
            .flat_map(|(cmd, group, cmd_ver, notif_ver)| [*cmd, *group, *cmd_ver, *notif_ver])
            .collect();
        self.tlv(TLV_CMD_VERSIONS, &bytes)
    }
}

/// Les versions que donne le vrai fichier pour ce que J3 lit : ALIVE en
/// version 6, `NVM_GET_INFO` en version 4.
pub const SAMPLE_VERSIONS: [(u8, u8, u8, u8); 3] =
    [(0x1, 0x0, 99, 6), (0x2, 0xC, 1, 4), (0x3, 0x2, 1, 0)];

/// Les adresses des tables d'erreur LMAC et UMAC du fichier modèle, celles
/// que l'ALIVE de la carte simulée donne (l'UMAC avec les bits de cache,
/// `FW_ADDR_CACHE_CONTROL`, comme la vraie carte peut les poser).
pub const SAMPLE_ERROR_TABLES: [u32; 2] = [0x0080_4A00, 0x0040_3F00];

/// Le fichier modèle, avec les versions des commandes et les adresses des
/// tables d'erreur, comme le vrai fichier.
pub fn sample_versioned() -> File {
    sample_unfragmented().capabilities(1, 1 << 0)
}

/// Le même, sans la capacité `FRAGMENTED_PNVM_IMG` : le PNVM s'y donne
/// bout à bout.
pub fn sample_unfragmented() -> File {
    sample()
        .versions(&SAMPLE_VERSIONS)
        .error_tables(SAMPLE_ERROR_TABLES[0], SAMPLE_ERROR_TABLES[1] | 0xC000_0000)
}

/// Les données du PNVM modèle : (graine de [`pattern`], longueur). Deux,
/// comme le vrai fichier de l'AX211 (et comme le chemin bout à bout de
/// Linux l'exige).
pub const SAMPLE_PNVM_CHUNKS: [(u8, usize); 2] = [(40, 5000), (41, 1652)];

/// Un TLV du PNVM, complété à 4 octets.
fn pnvm_tlv(bytes: &mut Vec<u8>, kind: u32, data: &[u8]) {
    bytes.extend_from_slice(&kind.to_le_bytes());
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(data);
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
}

/// Le PNVM modèle : une partie d'un autre SKU, puis celle de `sku` pour
/// une MAC « ma » et une radio « gf » (`HW_TYPE` 0x44 / 0x10D).
pub fn sample_pnvm(sku: [u32; 3]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (part_sku, seed_shift) in [([sku[0], sku[1] ^ 0xFF, sku[2]], 10u8), (sku, 0)] {
        let sku_bytes: Vec<u8> = part_sku
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        pnvm_tlv(&mut bytes, 64, &sku_bytes);
        pnvm_tlv(
            &mut bytes,
            58,
            &[0x44, 0, 0x0D, 0x01, 1, 0, 0, 0, 0, 0, 0, 0],
        );
        pnvm_tlv(&mut bytes, 62, &0x9B0C_876Bu32.to_le_bytes());
        for (index, (seed, len)) in SAMPLE_PNVM_CHUNKS.into_iter().enumerate() {
            let mut data = (0xCAFE_DEADu32 ^ index as u32).to_le_bytes().to_vec();
            data.extend_from_slice(&pattern(seed.wrapping_add(seed_shift), len));
            pnvm_tlv(&mut bytes, 19, &data);
        }
    }
    bytes
}

/// Octets reconnaissables : `len` octets à partir de `seed`.
pub fn pattern(seed: u8, len: usize) -> Vec<u8> {
    // Un cycle de 251 octets recopié par blocs : les mêmes octets qu'un
    // calcul octet par octet, sans des dizaines de milliers de pas sous Miri.
    let cycle: Vec<u8> = (0..251u8).map(|index| seed.wrapping_add(index)).collect();
    let mut bytes = Vec::with_capacity(len);
    while bytes.len() < len {
        let take = cycle.len().min(len - bytes.len());
        bytes.extend_from_slice(&cycle[..take]);
    }
    bytes
}

/// Les sections du fichier modèle, part par part : `(adresse, octets)`.
pub fn sample_sections() -> [Vec<(u32, Vec<u8>)>; 3] {
    [
        vec![
            (0x0040_0000, pattern(1, 5000)),
            (0x0040_8000, pattern(2, 4096)),
        ],
        vec![(0x0080_0000, pattern(3, 13))],
        vec![
            (0x0000_0000, pattern(4, 4097)),
            (0x0000_1000, pattern(5, 8192)),
        ],
    ]
}

/// L'IML du fichier modèle.
pub fn sample_iml() -> Vec<u8> {
    pattern(9, 4100)
}

/// Le fichier modèle : un TLV ignoré, l'IML, la pagination, deux
/// sections LMAC, une UMAC, deux de pagination.
pub fn sample() -> File {
    sample_with_iml(&sample_iml())
}

/// Le fichier modèle avec cet IML.
pub fn sample_with_iml(iml: &[u8]) -> File {
    let [lmac, umac, paging] = sample_sections();
    let mut file = File::new().tlv(TLV_OTHER, &[1, 2, 3]).iml(iml).paging(8192);
    for (offset, data) in &lmac {
        file = file.section(*offset, data);
    }
    file = file.cpu_separator();
    for (offset, data) in &umac {
        file = file.section(*offset, data);
    }
    file = file.paging_separator();
    for (offset, data) in &paging {
        file = file.section(*offset, data);
    }
    file
}
