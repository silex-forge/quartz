// SPDX-License-Identifier: BSD-3-Clause
//! Le démarrage du micrologiciel jusqu'à ALIVE, sur l'hôte, contre une
//! AX211 simulée : elle relit en mémoire DMA le contexte v2, les réglages
//! de la périphérie, l'IML et chaque section comme la ROM les lirait
//! (`iwl_context_info_v2`, `iwl_prph_scratch`), ne démarre que si tout est
//! à sa place, puis lève la cause ALIVE et, une fois les tampons donnés,
//! écrit la notification ALIVE dans le premier.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod common;

use std::ops::Range;

use common::fichier::{sample, sample_iml, sample_sections};
use common::{Card, MA_B0};
use quartz_essai::campaign;
use quartz_iwlwifi::boot::{self, ALIVE_STATUS_OK, Failed, Layout, PAGE};
use quartz_iwlwifi::csr::{
    CSR_DBG_HPET_MEM_REG, CSR_GIO_CHICKEN_BITS, CSR_GIO_REG, CSR_GP_CNTRL, CSR_HW_IF_CONFIG_REG,
    CSR_INT, CSR_INT_COALESCING, CSR_INT_MASK, CSR_MAC_SHADOW_REG_CTRL, CSR_MSIX_FH_INT_MASK_AD,
    CSR_MSIX_HW_INT_CAUSES_AD, CSR_MSIX_HW_INT_MASK_AD, CSR_RESET, CSR_UCODE_DRV_GP1_CLR,
    GP_CNTRL_INIT_DONE, HBUS_TARG_PRPH_WDAT, RESET_STOP_MASTER, RESET_SW_RESET,
    RFH_Q0_FRBDCB_WIDX_TRG, UREG_CPU_INIT_RUN,
};
use quartz_iwlwifi::ucode::Ucode;
use quartz_iwlwifi::{Dma, Error, Host};

/// Adresse de bus de la part DMA simulée : au-dessus de 4 Gio, sans
/// franchir 8 Gio.
const BASE: u64 = 0x1_2340_0000;
const UMAC: u32 = 0x30_0000;

/// Ce que la carte simulée fait de travers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    /// Jamais de cause ALIVE.
    NeverAlive,
    /// La cause, mais aucune notification.
    NoPacket,
    /// Le chargeur d'image ne signale jamais sa fin.
    NoIml,
    /// La cause dans `CSR_INT` seulement, ou dans MSI-X seulement.
    LegacyOnly,
    MsixOnly,
    /// Un ALIVE d'état autre que 0xCAFE.
    Status(u16),
    /// Un descripteur rendu qui désigne ce tampon.
    Rbid(u16),
    /// Une trame de cette longueur (`len_n_flags`).
    Length(u32),
    /// Un ALIVE de 8 octets.
    ShortAlive,
    /// Une autre notification avant l'ALIVE.
    OtherFirst,
    /// Une trame invalide avant l'ALIVE.
    InvalidFirst,
    /// Une commande 1 d'un autre groupe avant l'ALIVE.
    OtherGroupFirst,
    /// Un compte de tampons rendus de 64 : un tour complet de l'anneau de
    /// 64 places, lu comme zéro (`r &= queue_size - 1`).
    Wrapped,
    /// La carte disparaît au lancement du processeur.
    Vanish,
}

struct Ax211 {
    card: Card,
    memory: Vec<u8>,
    base: u64,
    fault: Fault,
    /// Causes de `CSR_INT` et de `CSR_MSIX_HW_INT_CAUSES_AD`.
    int: u32,
    msix: u32,
    /// Pauses avant la fin de l'IML et avant la cause ALIVE.
    iml_in: Option<u32>,
    alive_in: Option<u32>,
    alive_raised: bool,
    /// Pourquoi la carte a refusé de démarrer.
    refused: Option<String>,
    /// Sections relues en place.
    checked: usize,
    /// Plages de la part déjà tenues par une structure.
    ranges: Vec<Range<u64>>,
    free_ring: u64,
    used_ring: u64,
    status: u64,
    /// La carte a lancé son processeur.
    started: bool,
    /// Ce que la carte attend du fichier chargé.
    expected: Expected,
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}
fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
fn le64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

impl Ax211 {
    fn new(pages: usize, fault: Fault) -> Self {
        Self::loading(pages, fault, Expected::sample())
    }

    fn loading(pages: usize, fault: Fault, expected: Expected) -> Self {
        Self {
            expected,
            card: Card::ax211(),
            // Des octets non nuls : ce qui doit être à zéro est écrit.
            memory: vec![0xA5; pages * PAGE],
            base: BASE,
            fault,
            int: 0,
            msix: 0,
            iml_in: None,
            alive_in: None,
            alive_raised: false,
            refused: None,
            checked: 0,
            ranges: Vec::new(),
            free_ring: 0,
            used_ring: 0,
            status: 0,
            started: false,
        }
    }

    fn sample(fault: Fault) -> (Self, Vec<u8>) {
        let file = sample().bytes;
        let pages = Layout::of(&Ucode::parse(&file).unwrap()).unwrap().pages();
        (Self::new(pages, fault), file)
    }

    fn reg64(&self, low: u32) -> u64 {
        u64::from(self.card.reg(low)) | u64::from(self.card.reg(low + 4)) << 32
    }

    /// Les octets `[address, address + len)` de la part, et la plage tenue.
    fn claim(&mut self, what: &str, address: u64, len: usize) -> Result<Vec<u8>, String> {
        let end = address + len as u64;
        if address < self.base || end > self.base + self.memory.len() as u64 {
            return Err(format!("{what} hors de la part : {address:#x}"));
        }
        let range = address..end;
        if let Some(other) = self
            .ranges
            .iter()
            .find(|other| other.start < end && address < other.end)
        {
            return Err(format!("{what} chevauche {other:#x?}"));
        }
        self.ranges.push(range);
        let at = (address - self.base) as usize;
        Ok(self.memory[at..at + len].to_vec())
    }

    fn write_memory(&mut self, address: u64, bytes: &[u8]) {
        let at = (address - self.base) as usize;
        self.memory[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// Ce que la ROM relit au lancement du processeur.
    fn verify(&mut self) -> Result<(), String> {
        let reg = |card: &Card, offset: u32, bits: u32| card.reg(offset) & bits == bits;
        for (offset, bits, what) in [
            (CSR_HW_IF_CONFIG_REG, 1 << 1, "démarrage autonome"),
            (CSR_HW_IF_CONFIG_REG, 0x0008_0000, "HAP_WAKE"),
            (CSR_GIO_CHICKEN_BITS, 0x0080_0000, "L1A_NO_L0S_RX"),
            (CSR_DBG_HPET_MEM_REG, 0xFFFF_0000, "seuil HPET"),
            (CSR_GIO_REG, 0x2, "L0s coupé"),
            (CSR_GP_CNTRL, GP_CNTRL_INIT_DONE, "INIT_DONE"),
            (CSR_MAC_SHADOW_REG_CTRL, 0x800F_FFFF, "registres fantômes"),
            (CSR_MSIX_FH_INT_MASK_AD, u32::MAX, "masque MSI-X FH"),
            (CSR_MSIX_HW_INT_MASK_AD, u32::MAX, "masque MSI-X HW"),
        ] {
            if !reg(&self.card, offset, bits) {
                return Err(format!("{what} manque"));
            }
        }
        if self.card.reg(CSR_INT_MASK) != 0 {
            return Err("interruptions non masquées".into());
        }
        if self.card.reg(CSR_INT_COALESCING) & 0xFF != 0x40 {
            return Err("regroupement des interruptions".into());
        }
        for bits in [0x2, 0x4] {
            if !self
                .card
                .csr_writes
                .contains(&(CSR_UCODE_DRV_GP1_CLR, bits))
            {
                return Err(format!("GP1_CLR {bits:#x} non effacé"));
            }
        }
        // L'IML.
        let iml = self.expected.iml.clone();
        let iml_address = self.reg64(0x120);
        if self.card.reg(0x128) as usize != iml.len() {
            return Err("longueur de l'IML".into());
        }
        if self.claim("IML", iml_address, iml.len())? != iml {
            return Err("IML faux".into());
        }
        // Le contexte.
        let context = self.claim("contexte", self.reg64(0x118), 104)?;
        if context[..8] != [0; 8] {
            return Err("version, taille, réglage du contexte non nuls".into());
        }
        let info = le64(&context, 8);
        let page = self.claim("état", info, PAGE)?;
        if page.iter().any(|byte| *byte != 0) {
            return Err("page d'état non nulle".into());
        }
        if le64(&context, 24) != info + 2048 || le64(&context, 32) != info + 3072 {
            return Err("indices factices de queue".into());
        }
        self.status = le64(&context, 16);
        if self.claim("rb_stts", self.status, 2)? != [0, 0] {
            return Err("rb_stts non nul".into());
        }
        if self
            .claim("file de commandes", le64(&context, 52), 128 * 256)?
            .iter()
            .any(|byte| *byte != 0)
        {
            return Err("file de commandes non vide".into());
        }
        self.used_ring = le64(&context, 60);
        if self
            .claim("tampons rendus", self.used_ring, 64 * 32)?
            .iter()
            .any(|byte| *byte != 0)
        {
            return Err("anneau des tampons rendus non nul".into());
        }
        if le16(&context, 68) != 4 || le16(&context, 70) != 6 {
            return Err("tailles des anneaux".into());
        }
        if le32(&context, 96) != 1660 {
            return Err("taille des réglages".into());
        }
        // Les réglages de la périphérie.
        let scratch = self.claim("réglages", le64(&context, 88), 1724)?;
        if le16(&scratch, 0) != (MA_B0 & 0xFFFF) as u16 || le16(&scratch, 2) != 0 {
            return Err("mac_id ou version des réglages".into());
        }
        if le16(&scratch, 4) != 431 {
            return Err("taille des réglages en mots".into());
        }
        if le32(&scratch, 8) != 0x000F_0000 || le32(&scratch, 12) != 0 {
            return Err(format!("drapeaux {:#x}", le32(&scratch, 8)));
        }
        self.free_ring = le64(&scratch, 48);
        if self
            .claim("tampons libres", self.free_ring, 64 * 16)?
            .iter()
            .any(|byte| *byte != 0)
        {
            return Err("anneau des tampons libres non nul".into());
        }
        // Chaque section à l'adresse que dit sa table, alignée sur la page.
        for (table, expected) in [636usize, 124, 1148]
            .into_iter()
            .zip(self.expected.sections.clone())
        {
            for index in 0..64 {
                let address = le64(&scratch, table + index * 8);
                match expected.get(index) {
                    Some((_, data)) => {
                        if !address.is_multiple_of(PAGE as u64) {
                            return Err(format!("section {index} non alignée"));
                        }
                        if self.claim("section", address, data.len())? != *data {
                            return Err(format!("section {index} fausse"));
                        }
                        self.checked += 1;
                    }
                    None if address != 0 => return Err(format!("entrée {index} en trop")),
                    None => {}
                }
            }
        }
        Ok(())
    }

    fn launch(&mut self) {
        if self.fault == Fault::Vanish {
            self.card.gone = true;
            return;
        }
        if !self.card.awake() {
            self.refused = Some("processeur lancé sans l'accès à la MAC".into());
            return;
        }
        match self.verify() {
            Ok(()) => {
                self.started = true;
                self.iml_in = (self.fault != Fault::NoIml).then_some(3);
                self.alive_in = (self.fault != Fault::NeverAlive).then_some(20);
            }
            Err(why) => self.refused = Some(why),
        }
    }

    fn tick(&mut self) {
        if let Some(left) = self.iml_in.as_mut() {
            *left = left.saturating_sub(1);
            if *left == 0 {
                self.msix |= 1 << 1;
                self.iml_in = None;
            }
        }
        if let Some(left) = self.alive_in.as_mut() {
            *left = left.saturating_sub(1);
            if *left == 0 {
                if self.fault != Fault::MsixOnly {
                    self.int |= 1;
                }
                if self.fault != Fault::LegacyOnly {
                    self.msix |= 1;
                }
                self.alive_in = None;
                self.alive_raised = true;
            }
        }
    }

    /// Les tampons donnés : la carte y écrit ses notifications.
    fn restock(&mut self, write: u32) {
        if !self.alive_raised {
            self.refused = Some("tampons donnés avant la cause ALIVE".into());
            return;
        }
        if write != 32 {
            self.refused = Some(format!("indice d'écriture {write}"));
            return;
        }
        let mut buffers = Vec::new();
        for index in 0..write as usize {
            let at = (self.free_ring - self.base) as usize + index * 16;
            let descriptor = self.memory[at..at + 16].to_vec();
            let rbid = le16(&descriptor, 0);
            let address = le64(&descriptor, 8);
            if rbid as usize != index + 1 || !address.is_multiple_of(PAGE as u64) {
                self.refused = Some(format!("descripteur libre {index}"));
                return;
            }
            if let Err(why) = self.claim("tampon", address, PAGE) {
                self.refused = Some(why);
                return;
            }
            buffers.push((rbid, address));
        }
        if self.fault == Fault::NoPacket {
            return;
        }
        let mut frames: Vec<Vec<u8>> = Vec::new();
        match self.fault {
            Fault::OtherFirst => frames.push(frame(2, 0, &[0; 16])),
            Fault::InvalidFirst => frames.push(0x5555_0000u32.to_le_bytes().to_vec()),
            Fault::OtherGroupFirst => frames.push(frame(1, 5, &[0; 16])),
            _ => {}
        }
        let status = match self.fault {
            Fault::Status(status) => status,
            _ => ALIVE_STATUS_OK,
        };
        let mut payload = Vec::new();
        payload.extend_from_slice(&status.to_le_bytes());
        payload.extend_from_slice(&0u16.to_le_bytes());
        payload.extend_from_slice(&89u32.to_le_bytes());
        payload.extend_from_slice(&0x1234u32.to_le_bytes());
        payload.resize(
            if self.fault == Fault::ShortAlive {
                8
            } else {
                80
            },
            0,
        );
        let mut alive = frame(1, 0, &payload);
        if let Fault::Length(length) = self.fault {
            alive[..4].copy_from_slice(&length.to_le_bytes());
        }
        frames.push(alive);
        for (index, bytes) in frames.iter().enumerate() {
            let (rbid, address) = buffers[index];
            self.write_memory(address, bytes);
            let mut used = [0u8; 32];
            let rbid = match self.fault {
                Fault::Rbid(rbid) => rbid,
                _ => rbid,
            };
            used[4..6].copy_from_slice(&rbid.to_le_bytes());
            self.write_memory(self.used_ring + index as u64 * 32, &used);
        }
        let closed = if self.fault == Fault::Wrapped {
            64
        } else {
            frames.len() as u16
        };
        self.write_memory(self.status, &closed.to_le_bytes());
    }
}

/// Une trame : longueur (en-tête de commande compris), commande, groupe,
/// séquence, données.
fn frame(command: u8, group: u8, payload: &[u8]) -> Vec<u8> {
    let mut bytes = ((payload.len() + 4) as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(&[command, group, 0, 0]);
    bytes.extend_from_slice(payload);
    bytes
}

/// Ce que la carte attend : l'IML et les sections du fichier chargé.
struct Expected {
    iml: Vec<u8>,
    sections: [Vec<(u32, Vec<u8>)>; 3],
}

impl Expected {
    fn sample() -> Self {
        Self {
            iml: sample_iml(),
            sections: sample_sections(),
        }
    }
}

impl Host for Ax211 {
    fn read32(&mut self, offset: u32) -> u32 {
        if self.card.gone {
            return u32::MAX;
        }
        match offset {
            CSR_INT => self.int,
            CSR_MSIX_HW_INT_CAUSES_AD => self.msix,
            _ => self.card.read32(offset),
        }
    }

    fn write32(&mut self, offset: u32, value: u32) {
        self.card.write32(offset, value);
        if self.card.gone {
            return;
        }
        match offset {
            CSR_INT => self.int &= !value,
            CSR_MSIX_HW_INT_CAUSES_AD => self.msix &= !value,
            RFH_Q0_FRBDCB_WIDX_TRG => self.restock(value),
            HBUS_TARG_PRPH_WDAT
                if self.card.waddr == (UREG_CPU_INIT_RUN + UMAC) & 0x00FF_FFFF && value == 1 =>
            {
                self.launch();
            }
            _ => {}
        }
    }

    fn pause(&mut self, microseconds: u32) -> Result<u32, Error> {
        let waited = self.card.pause(microseconds)?;
        self.tick();
        Ok(waited)
    }
}

impl Dma for Ax211 {
    fn address(&self) -> u64 {
        self.base
    }
    fn size(&self) -> usize {
        self.memory.len()
    }
    fn store(&mut self, offset: usize, bytes: &[u8]) -> bool {
        match self.memory.get_mut(offset..offset + bytes.len()) {
            Some(slot) => {
                slot.copy_from_slice(bytes);
                true
            }
            None => false,
        }
    }
    fn load(&mut self, offset: usize, bytes: &mut [u8]) -> bool {
        match self.memory.get(offset..offset + bytes.len()) {
            Some(slot) => {
                bytes.copy_from_slice(slot);
                true
            }
            None => false,
        }
    }
}

fn attempt(card: &mut Ax211, file: &[u8]) -> Result<boot::Alive, Failed> {
    let ucode = Ucode::parse(file).unwrap();
    boot::start(card, &ucode, MA_B0)
}

/// La cause seule, pour les essais qui ne regardent pas le départ.
fn start(card: &mut Ax211, file: &[u8]) -> Result<boot::Alive, Error> {
    attempt(card, file).map_err(|failed| failed.cause)
}

fn left(card: &Ax211) -> bool {
    card.card.wrote(CSR_RESET, RESET_SW_RESET)
}

#[test]
fn the_sample_firmware_boots_to_alive_like_linux() {
    let (mut card, file) = Ax211::sample(Fault::None);
    let alive = start(&mut card, &file).unwrap();
    assert_eq!(card.refused, None);
    assert!(card.started);
    assert_eq!(card.checked, 5, "deux LMAC, une UMAC, deux de pagination");
    assert!(alive.ok());
    assert_eq!(
        (alive.status, alive.major, alive.minor),
        (ALIVE_STATUS_OK, 89, 0x1234)
    );
    assert!(alive.iml_done);
    // Les causes ALIVE sont acquittées ; la carte reste en marche.
    assert_eq!(card.int & 1, 0);
    assert_eq!(card.msix & 1, 0);
    assert!(!left(&card));
}

#[test]
fn the_layout_counts_every_page() {
    let file = sample().bytes;
    let ucode = Ucode::parse(&file).unwrap();
    // 14 pages fixes, IML de 4 100 octets (2), 32 tampons, sections de
    // 5 000 (2), 4 096 (1), 13 (1), 4 097 (2), 8 192 (2) octets.
    assert_eq!(Layout::of(&ucode).unwrap().pages(), 14 + 2 + 32 + 8);
}

#[test]
fn the_alive_cause_is_seen_in_either_register() {
    for fault in [Fault::LegacyOnly, Fault::MsixOnly] {
        let (mut card, file) = Ax211::sample(fault);
        assert!(start(&mut card, &file).unwrap().ok(), "{fault:?}");
    }
}

#[test]
fn a_firmware_that_never_comes_alive_times_out_and_gives_the_card_back() {
    let (mut card, file) = Ax211::sample(Fault::NeverAlive);
    assert_eq!(start(&mut card, &file), Err(Error::Timeout));
    assert!(card.started);
    assert!(left(&card));
    // 100 ms d'IML au plus, puis 2 s d'attente de la cause, et le départ.
    let now = card.card.now();
    assert!((2_000_000..2_200_000).contains(&now), "{now} µs");
}

#[test]
fn an_alive_cause_without_notification_times_out() {
    let (mut card, file) = Ax211::sample(Fault::NoPacket);
    assert_eq!(start(&mut card, &file), Err(Error::Timeout));
    assert!(left(&card));
    assert!(card.card.now() < 4_300_000);
}

#[test]
fn an_image_loader_that_never_ends_is_waited_100_ms_awake_then_passed() {
    let (mut card, file) = Ax211::sample(Fault::NoIml);
    let alive = start(&mut card, &file).unwrap();
    assert!(!alive.iml_done);
    // Linux tient la carte occupée : des pas de 10 µs, sans dormir.
    assert!(
        card.card.time.spun >= 100_000_000,
        "{} ns",
        card.card.time.spun
    );
}

#[test]
fn a_bad_alive_status_is_reported_not_hidden() {
    let (mut card, file) = Ax211::sample(Fault::Status(0xDEAD));
    let alive = start(&mut card, &file).unwrap();
    assert!(!alive.ok());
    assert_eq!(alive.status, 0xDEAD);
}

#[test]
fn notifications_before_alive_are_skipped() {
    for fault in [
        Fault::OtherFirst,
        Fault::InvalidFirst,
        Fault::OtherGroupFirst,
    ] {
        let (mut card, file) = Ax211::sample(fault);
        assert!(start(&mut card, &file).unwrap().ok(), "{fault:?}");
    }
}

#[test]
fn a_closed_count_is_read_modulo_the_ring_like_linux() {
    let (mut card, file) = Ax211::sample(Fault::Wrapped);
    assert_eq!(start(&mut card, &file), Err(Error::Timeout));
}

#[test]
fn a_descriptor_naming_no_given_buffer_is_refused() {
    for rbid in [0, 33, u16::MAX] {
        let (mut card, file) = Ax211::sample(Fault::Rbid(rbid));
        assert_eq!(start(&mut card, &file), Err(Error::Firmware), "{rbid}");
        assert!(left(&card));
    }
}

#[test]
fn a_frame_longer_than_its_buffer_or_a_short_alive_is_refused() {
    for fault in [
        Fault::Length(0x3FFF),
        Fault::Length(4093),
        Fault::Length(3),
        Fault::Length(0),
        Fault::ShortAlive,
    ] {
        let (mut card, file) = Ax211::sample(fault);
        assert_eq!(start(&mut card, &file), Err(Error::Firmware), "{fault:?}");
    }
    // Juste ce qui tient : 4 092 octets après le mot de longueur.
    let (mut card, file) = Ax211::sample(Fault::Length(4092));
    assert!(start(&mut card, &file).unwrap().ok());
}

#[test]
fn a_dma_part_too_small_is_refused_before_touching_the_card() {
    let file = sample().bytes;
    let pages = Layout::of(&Ucode::parse(&file).unwrap()).unwrap().pages();
    let mut card = Ax211::new(pages - 1, Fault::None);
    assert_eq!(start(&mut card, &file), Err(Error::Memory));
    assert!(card.card.csr_writes.is_empty());
}

#[test]
fn a_dma_part_across_4_gib_is_refused_before_touching_the_card() {
    let (mut card, file) = Ax211::sample(Fault::None);
    card.base = 0x1_0000_0000 - PAGE as u64;
    assert_eq!(start(&mut card, &file), Err(Error::Memory));
    assert!(card.card.csr_writes.is_empty());
    // Juste sous la frontière, elle sert.
    let (mut card, file) = Ax211::sample(Fault::None);
    card.base = 0x1_0000_0000 - card.memory.len() as u64;
    assert!(start(&mut card, &file).unwrap().ok());
}

#[test]
fn a_card_that_vanishes_after_its_launch_is_still_stopped_and_said_not_given_back() {
    // Elle peut encore écrire en mémoire : arrêt de la maîtrise du bus et
    // remise à zéro écrits à l'aveugle, sans lire-modifier-écrire.
    let (mut card, file) = Ax211::sample(Fault::Vanish);
    let writes = card.card.csr_writes.len();
    assert_eq!(
        attempt(&mut card, &file),
        Err(Failed {
            cause: Error::Absent,
            left: Some(Err(Error::Absent)),
        })
    );
    assert!(card.card.gone);
    let after: Vec<_> = card.card.csr_writes[writes..]
        .iter()
        .rev()
        .take(2)
        .copied()
        .collect();
    assert_eq!(
        after,
        [(CSR_RESET, RESET_SW_RESET), (CSR_RESET, RESET_STOP_MASTER)]
    );
}

#[test]
fn a_failed_boot_says_whether_the_card_was_given_back() {
    let (mut card, file) = Ax211::sample(Fault::NeverAlive);
    assert_eq!(
        attempt(&mut card, &file),
        Err(Failed {
            cause: Error::Timeout,
            left: Some(Ok(())),
        })
    );
    // Le départ complet (`ident::leave`), pas l'arrêt à l'aveugle : la MAC
    // est rendue non initialisée.
    assert_eq!(card.card.reg(CSR_GP_CNTRL) & GP_CNTRL_INIT_DONE, 0);
    // Rien n'est touché quand la part DMA est refusée.
    let pages = Layout::of(&Ucode::parse(&file).unwrap()).unwrap().pages();
    let mut card = Ax211::new(pages - 1, Fault::None);
    assert_eq!(
        attempt(&mut card, &file),
        Err(Failed {
            cause: Error::Memory,
            left: None,
        })
    );
}

#[test]
fn a_refused_wait_stops_the_boot_and_the_failed_give_back_is_told() {
    let (mut card, file) = Ax211::sample(Fault::None);
    card.card.refused_from = Some(1000);
    assert_eq!(start(&mut card, &file), Err(Error::Clock));
    // Toute attente refusée : le départ échoue aussi, et le dit.
    let (mut card, file) = Ax211::sample(Fault::None);
    card.card.refused_from = Some(0);
    assert_eq!(
        attempt(&mut card, &file),
        Err(Failed {
            cause: Error::Clock,
            left: Some(Err(Error::Clock)),
        })
    );
}

#[test]
fn the_dma_part_is_wiped_before_anything_is_placed() {
    // Une part reprise par le même pilote relancé garde ce qu'il y avait
    // laissé : le démarrage l'efface d'abord, toute entière.
    // Une page et demie de plus que le plan, que rien d'autre n'écrit.
    let file = sample().bytes;
    let pages = Layout::of(&Ucode::parse(&file).unwrap()).unwrap().pages();
    let mut card = Ax211::new(pages + 2, Fault::None);
    card.memory.truncate((pages + 1) * PAGE + PAGE / 2);
    assert!(start(&mut card, &file).unwrap().ok());
    assert!(card.memory[pages * PAGE..].iter().all(|byte| *byte == 0));
}

#[test]
fn fuzz_a_hostile_card_never_panics_and_never_waits_forever() {
    // Registres tirés au hasard, disparition possible, et une mémoire DMA
    // que la carte griffonne : le démarrage finit, en 6 s au plus.
    struct Hostile<'a> {
        rng: &'a mut quartz_essai::XorShift,
        now: u64,
        memory: Vec<u8>,
    }
    impl Host for Hostile<'_> {
        fn read32(&mut self, _: u32) -> u32 {
            match self.rng.index(8) {
                0 => u32::MAX,
                1 => 0,
                _ => self.rng.next_u64() as u32,
            }
        }
        fn write32(&mut self, _: u32, _: u32) {}
        fn pause(&mut self, microseconds: u32) -> Result<u32, Error> {
            self.now += u64::from(microseconds);
            Ok(microseconds)
        }
    }
    impl Dma for Hostile<'_> {
        fn address(&self) -> u64 {
            BASE
        }
        fn size(&self) -> usize {
            self.memory.len()
        }
        fn store(&mut self, offset: usize, bytes: &[u8]) -> bool {
            self.memory
                .get_mut(offset..offset + bytes.len())
                .map(|slot| slot.copy_from_slice(bytes))
                .is_some()
        }
        fn load(&mut self, offset: usize, bytes: &mut [u8]) -> bool {
            if self.memory.get(offset..offset + bytes.len()).is_none() {
                return false;
            }
            if self.rng.chance(1, 2) {
                self.rng.fill(bytes);
            } else {
                bytes.copy_from_slice(&self.memory[offset..offset + bytes.len()]);
            }
            true
        }
    }
    let file = sample().bytes;
    let ucode = Ucode::parse(&file).unwrap();
    let pages = Layout::of(&ucode).unwrap().pages();
    campaign("iwl-boot", |rng| {
        let mut card = Hostile {
            rng,
            now: 0,
            memory: vec![0; pages * PAGE],
        };
        let _ = boot::start(&mut card, &ucode, MA_B0);
        assert!(card.now <= 6_000_000, "{} µs", card.now);
    });
}

/// Le vrai fichier, s'il est donné (`QUARTZ_IWL_UCODE=<chemin>`) : la
/// carte simulée relit ses 58 sections en place.
#[test]
fn the_real_file_boots_on_the_simulated_card_when_given() {
    let Ok(path) = std::env::var("QUARTZ_IWL_UCODE") else {
        eprintln!("QUARTZ_IWL_UCODE absent : essai sur le vrai fichier sauté");
        return;
    };
    let file = std::fs::read(path).unwrap();
    let ucode = Ucode::parse(&file).unwrap();
    let sections = [
        quartz_iwlwifi::ucode::Part::Lmac,
        quartz_iwlwifi::ucode::Part::Umac,
        quartz_iwlwifi::ucode::Part::Paging,
    ]
    .map(|part| {
        ucode
            .sections(part)
            .map(|section| (section.offset, section.data.to_vec()))
            .collect::<Vec<_>>()
    });
    let total: usize = sections.iter().map(Vec::len).sum();
    let pages = Layout::of(&ucode).unwrap().pages();
    let expected = Expected {
        iml: ucode.iml.to_vec(),
        sections,
    };
    let mut card = Ax211::loading(pages, Fault::None, expected);
    let alive = boot::start(&mut card, &ucode, MA_B0);
    assert_eq!(card.refused, None);
    assert!(alive.unwrap().ok());
    assert_eq!(card.checked, total);
    eprintln!("{total} sections relues, {pages} pages DMA");
}
