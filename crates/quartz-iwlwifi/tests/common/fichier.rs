// SPDX-License-Identifier: BSD-3-Clause
//! Fichiers `.ucode` construits pour les essais : en-tête, TLV complétés
//! à 4 octets, sections et séparateurs, au format de `fw/file.h`.

use quartz_iwlwifi::ucode::{
    CPU1_CPU2_SEPARATOR, MAGIC, PAGING_SEPARATOR, TLV_IML, TLV_PAGING, TLV_SEC_RT,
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
    let [lmac, umac, paging] = sample_sections();
    let mut file = File::new()
        .tlv(TLV_OTHER, &[1, 2, 3])
        .iml(&sample_iml())
        .paging(8192);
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
