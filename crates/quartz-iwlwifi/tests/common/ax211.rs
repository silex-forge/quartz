// SPDX-License-Identifier: BSD-3-Clause
//! L'AX211 simulée des essais du démarrage (J2) et de l'initialisation
//! (J3) : elle relit en mémoire DMA le contexte v2, les réglages de la
//! périphérie, l'IML et chaque section comme la ROM les lirait
//! (`iwl_context_info_v2`, `iwl_prph_scratch`), ne démarre que si tout est
//! à sa place, puis lève la cause ALIVE et, une fois les tampons donnés,
//! écrit la notification ALIVE dans le premier.

use std::ops::Range;
use std::sync::OnceLock;

use super::fichier::{sample, sample_iml, sample_sections};
use super::{Card, MA_B0, UMAC};
use quartz_iwlwifi::boot::{self, ALIVE_STATUS_OK, Alive, Failed, Layout, PAGE};
use quartz_iwlwifi::csr::{
    CSR_DBG_HPET_MEM_REG, CSR_GIO_CHICKEN_BITS, CSR_GIO_REG, CSR_GP_CNTRL, CSR_HW_IF_CONFIG_REG,
    CSR_INT, CSR_INT_COALESCING, CSR_INT_MASK, CSR_MAC_ADDR0_OTP, CSR_MAC_ADDR0_STRAP,
    CSR_MAC_ADDR1_OTP, CSR_MAC_ADDR1_STRAP, CSR_MAC_SHADOW_REG_CTRL, CSR_MSIX_FH_INT_MASK_AD,
    CSR_MSIX_HW_INT_CAUSES_AD, CSR_MSIX_HW_INT_MASK_AD, CSR_RESET, CSR_UCODE_DRV_GP1_CLR,
    GP_CNTRL_INIT_DONE, HBUS_TARG_MEM_RADDR, HBUS_TARG_MEM_RDAT, HBUS_TARG_PRPH_WDAT,
    HBUS_TARG_WRPTR, RESET_SW_RESET, RFH_Q0_FRBDCB_WIDX_TRG, UREG_CPU_INIT_RUN,
    UREG_DOORBELL_TO_ISR6,
};
use quartz_iwlwifi::init::{self, Ready, Stopped};
use quartz_iwlwifi::pnvm;
use quartz_iwlwifi::ucode::Ucode;
use quartz_iwlwifi::{Dma, Error, Host};
/// Adresse de bus de la part DMA simulée : au-dessus de 4 Gio, sans
/// franchir 8 Gio.
pub const BASE: u64 = 0x1_2340_0000;

/// Ce que la carte simulée fait de travers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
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
    /// Une autre notification avant l'ALIVE, dans le même tampon que lui.
    SameBufferTwice,
}

/// Ce que la carte simulée fait de travers après ALIVE (J3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Later {
    None,
    /// Un ALIVE sans SKU (80 octets), ou de SKU nul.
    NoSku,
    ZeroSku,
    /// La sonnette du PNVM reste sans réponse.
    NoPnvm,
    /// Jamais de `INIT_COMPLETE_NOTIF`.
    NoInitComplete,
    /// `INIT_COMPLETE_NOTIF` avant la réponse à `NVM_ACCESS_COMPLETE`.
    InitFirst,
    /// Une réponse à `NVM_GET_INFO` de cette longueur.
    NvmLength(usize),
    /// La faute du micrologiciel (`SW_ERR`) à la première commande.
    SwError,
    /// La même faute, puis l'accès à la MAC refusé : les tables d'erreur
    /// ne se lisent pas.
    NoAccessAfterFault,
    /// La même faute, l'adresse MAC de la carte écrite dans ses tables
    /// d'erreur (un micrologiciel hostile).
    MacInTables,
    /// Avant chaque réponse : une réponse à une autre séquence, et une
    /// autre à la même séquence mais d'un autre numéro.
    Strays,
    /// Avant chaque réponse, 100 notifications inconnues.
    Spam,
    /// Une réponse qui nomme un tampon que le pilote n'a pas redonné.
    StaleRbid,
    /// Une notification du PNVM plus longue que son tampon.
    LongReply,
    /// Aucune réponse à cette commande (groupe, numéro).
    Mute(u8, u8),
    /// Adresse fusée invalide : l'OTP sert ; ou aucune des deux.
    OtpOnly,
    NoMac,
    /// La carte disparaît à la première commande.
    Vanish,
    /// Avant la première réponse, une trame plus courte que l'en-tête de
    /// commande (`len_n_flags` = 2).
    ShortFrame,
    /// Une notification du PNVM sans son mot d'état (2 octets).
    ShortPnvm,
    /// Une réponse dans un descripteur qui nomme le tampon 33.
    BadRbid,
    /// Le micrologiciel ne répond pas à la poignée de main de l'arrêt.
    NoHandshake,
    /// La carte ignore le PNVM donné (elle lit `pnvm_cfg` comme vide) :
    /// la faute du banc du 2026-12-24, « PNVM data is missing » après
    /// `NVM_ACCESS_COMPLETE`.
    PnvmIgnored,
    /// Un micrologiciel hostile qui écrit la fin de l'adresse de la carte
    /// dans l'état du PNVM (gros-boutiste) et dans ses chaînes d'émission
    /// (petit-boutiste) : après un J3 réussi.
    MacInReady,
    /// Ce que fait un vrai micrologiciel : avant chaque réponse, une
    /// notification sans `SEQ_RX_FRAME` à la séquence de la commande
    /// (« a few don't get set », `iwl_pcie_rx_handle_rb`) et une trace de
    /// 200 octets.
    Chatty,
}

/// Où l'ALIVE simulé place les tables d'erreur de la LMAC et de l'UMAC
/// (`error_event_table_ptr`, `error_info_addr`), dans la mémoire de la
/// carte.
pub const ERROR_TABLES: [u32; 2] = super::fichier::SAMPLE_ERROR_TABLES;
/// Ce que les tables disent après la faute simulée : `valid`, puis
/// `error_id` (l'UMAC : « PNVM data is missing », processeur 2), puis des
/// mots reconnaissables.
pub const LMAC_LOG: [u32; 10] = [1, 0x0000_0071, 2, 3, 4, 5, 6, 7, 8, 9];
pub const UMAC_LOG: [u32; 10] = [1, 0x2010_070D, 12, 13, 14, 15, 16, 17, 18, 19];
/// Les tables d'un micrologiciel hostile qui y écrit l'adresse de la carte
/// ([`MAC`]) : ses trois derniers octets dans un mot de la LMAC, à
/// l'envers (petit-boutiste), et à cheval sur deux mots de l'UMAC.
pub const MAC_LOGS: [[u32; 10]; 2] = [
    [
        1,
        0x0000_0071,
        2,
        3,
        u32::from_le_bytes([MAC[3], MAC[4], MAC[5], 0x77]),
        5,
        // À cheval sur deux mots, vue seulement en petit boutiste.
        u32::from_le_bytes([0x11, 0x22, 0x33, MAC[3]]),
        u32::from_le_bytes([MAC[4], MAC[5], 0x44, 0x55]),
        8,
        9,
    ],
    [
        1,
        0x2010_070D,
        12,
        13,
        14,
        u32::from_be_bytes([0x12, 0x34, 0x56, MAC[3]]),
        u32::from_be_bytes([MAC[4], MAC[5], 0, 0]),
        // À cheval sur deux mots, à l'envers, vue seulement en gros boutiste.
        u32::from_be_bytes([0x12, 0x34, 0x56, MAC[5]]),
        u32::from_be_bytes([MAC[4], MAC[3], 0, 0]),
        19,
    ],
];

/// L'adresse MAC de la carte simulée, une adresse administrée
/// localement : `02:1b:2c:3d:4e:5f`.
pub const MAC: [u8; 6] = [0x02, 0x1B, 0x2C, 0x3D, 0x4E, 0x5F];
/// Une autre, dans l'OTP.
pub const OTP_MAC: [u8; 6] = [0x02, 0x99, 0x88, 0x77, 0x66, 0x55];
/// Le SKU que dit l'ALIVE simulé.
pub const SKU: [u32; 3] = [0x0000_0001, 0x0000_0002, 0x0000_0003];
/// Notifications et réponses vues par la carte simulée : (groupe, numéro,
/// séquence, charge).
pub type Seen = (u8, u8, u16, Vec<u8>);

#[derive(Clone)]
pub struct Ax211 {
    pub card: Card,
    pub memory: Vec<u8>,
    pub base: u64,
    pub fault: Fault,
    /// Causes de `CSR_INT` et de `CSR_MSIX_HW_INT_CAUSES_AD`.
    pub int: u32,
    pub msix: u32,
    /// Pauses avant la fin de l'IML et avant la cause ALIVE.
    pub iml_in: Option<u32>,
    pub alive_in: Option<u32>,
    pub alive_raised: bool,
    /// Pourquoi la carte a refusé de démarrer.
    pub refused: Option<String>,
    /// Sections relues en place.
    pub checked: usize,
    /// Plages de la part déjà tenues par une structure.
    pub ranges: Vec<Range<u64>>,
    pub free_ring: u64,
    pub used_ring: u64,
    pub status: u64,
    /// La carte a lancé son processeur.
    pub started: bool,
    /// Ce que la carte attend du fichier chargé.
    pub expected: Expected,
    /// J3 : ce que la carte fait de travers.
    pub later: Later,
    /// Tampons libres que tient la carte, et l'adresse de chacun.
    pub pool: std::collections::VecDeque<u16>,
    pub addresses: std::collections::HashMap<u16, u64>,
    /// Tampons rendus au pilote, pas encore redonnés.
    pub out: std::collections::HashSet<u16>,
    /// Prochain descripteur libre à lire ; prochain descripteur rendu.
    pub free_read: usize,
    pub used: usize,
    /// Trames prêtes, en attente d'un tampon.
    pub pending: std::collections::VecDeque<Vec<u8>>,
    /// Prochain TFD à lire.
    pub cmd_read: usize,
    /// Commandes reçues, dans l'ordre.
    pub commands: Vec<Seen>,
    /// La sonnette du PNVM a été tirée.
    pub rung: bool,
    /// Sa réponse est rendue.
    pub pnvm_done: bool,
    /// Le PNVM que la carte attend, donnée par donnée, et s'il lui vient
    /// en morceaux (capacité `FRAGMENTED_PNVM_IMG` du fichier).
    pub expected_pnvm: Vec<Vec<u8>>,
    pub fragmented: bool,
    /// Ce que la carte a trouvé à la sonnette : `Some(vrai)` si le PNVM
    /// nommé par `pnvm_cfg` est celui qu'elle attend.
    pub pnvm_loaded: Option<bool>,
    /// Les tables d'erreur que dit l'ALIVE.
    pub error_tables: [u32; 2],
    /// La mémoire de la carte, lue par `HBUS_TARG_MEM_RADDR` et `_RDAT`.
    pub sram: std::collections::HashMap<u32, u32>,
    pub sram_at: u32,
    pub sram_reads: usize,
    /// Octets de la part que la carte réécrit dès qu'ils sont écrits : le
    /// pilote qui les relit lit 0xEE.
    pub lying: Option<Range<usize>>,
    /// La poignée de main de l'arrêt : `Some(vrai)` si elle est venue avant
    /// la remise à zéro.
    pub shaken: Option<bool>,
}

pub fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}
pub fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
pub fn le64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

impl Ax211 {
    pub fn new(pages: usize, fault: Fault) -> Self {
        Self::loading(pages, fault, Expected::sample())
    }

    pub fn loading(pages: usize, fault: Fault, expected: Expected) -> Self {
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
            later: Later::None,
            pool: std::collections::VecDeque::new(),
            addresses: std::collections::HashMap::new(),
            out: std::collections::HashSet::new(),
            free_read: 0,
            used: 0,
            pending: std::collections::VecDeque::new(),
            cmd_read: 0,
            commands: Vec::new(),
            rung: false,
            pnvm_done: false,
            expected_pnvm: super::fichier::SAMPLE_PNVM_CHUNKS
                .iter()
                .map(|(seed, len)| super::fichier::pattern(*seed, *len))
                .collect(),
            fragmented: true,
            pnvm_loaded: None,
            error_tables: ERROR_TABLES,
            sram: std::collections::HashMap::new(),
            sram_at: 0,
            sram_reads: 0,
            lying: None,
            shaken: None,
        }
    }

    /// Une carte qui ira jusqu'à J3, avec `later`.
    pub fn later(later: Later) -> (Self, Vec<u8>) {
        let file = super::fichier::sample_versioned().bytes;
        let pages = Layout::of(&Ucode::parse(&file).unwrap())
            .unwrap()
            .with_pnvm(pnvm_reserve(true))
            .unwrap()
            .pages();
        // Comme la vraie carte au banc : la cause ALIVE dans `CSR_INT`
        // seulement (« via INT »), aucune cause MSI-X.
        let mut card = Self::new(pages, Fault::LegacyOnly);
        card.set_later(later);
        (card, file)
    }

    /// Ce que la carte fera de travers après ALIVE, et les adresses
    /// fusée et de l'OTP qui vont avec.
    pub fn set_later(&mut self, later: Later) {
        self.later = later;
        let words = |mac: [u8; 6]| {
            (
                u32::from_le_bytes([mac[3], mac[2], mac[1], mac[0]]),
                u32::from_le_bytes([mac[5], mac[4], 0, 0]),
            )
        };
        let (strap0, strap1) = match later {
            Later::OtpOnly | Later::NoMac => (0xFFFF_FFFF, 0xFFFF),
            _ => words(MAC),
        };
        let (otp0, otp1) = match later {
            Later::NoMac => (0, 0),
            _ => words(OTP_MAC),
        };
        for (offset, value) in [
            (CSR_MAC_ADDR0_STRAP, strap0),
            (CSR_MAC_ADDR1_STRAP, strap1),
            (CSR_MAC_ADDR0_OTP, otp0),
            (CSR_MAC_ADDR1_OTP, otp1),
        ] {
            self.card.csr.insert(offset, value);
        }
    }

    pub fn sample(fault: Fault) -> (Self, Vec<u8>) {
        let file = sample().bytes;
        let pages = Layout::of(&Ucode::parse(&file).unwrap()).unwrap().pages();
        (Self::new(pages, fault), file)
    }

    pub fn reg64(&self, low: u32) -> u64 {
        u64::from(self.card.reg(low)) | u64::from(self.card.reg(low + 4)) << 32
    }

    /// Les octets `[address, address + len)` de la part, et la plage tenue.
    pub fn claim(&mut self, what: &str, address: u64, len: usize) -> Result<Vec<u8>, String> {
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

    pub fn write_memory(&mut self, address: u64, bytes: &[u8]) {
        let at = (address - self.base) as usize;
        self.memory[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// Ce que la ROM relit au lancement du processeur.
    pub fn verify(&mut self) -> Result<(), String> {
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

    pub fn launch(&mut self) {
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

    pub fn tick(&mut self) {
        if let Some(left) = self.iml_in.as_mut() {
            *left = left.saturating_sub(1);
            if *left == 0 {
                // Mode INT, comme la vraie carte au banc : « image loader
                // not seen », aucune cause MSI-X.
                if self.fault != Fault::LegacyOnly {
                    self.msix |= 1 << 1;
                }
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

    /// Les tampons donnés : la carte y écrit ses notifications. La
    /// première fois, les 32 d'un coup ; ensuite, ceux que le pilote
    /// redonne, chacun une seule fois.
    pub fn restock(&mut self, write: u32) {
        if !self.alive_raised {
            self.refused = Some("tampons donnés avant la cause ALIVE".into());
            return;
        }
        if self.addresses.is_empty() {
            self.first_restock(write);
        } else {
            self.more_buffers(write);
        }
        self.deliver();
    }

    fn descriptor(&self, index: usize) -> (u16, u64) {
        let at = (self.free_ring - self.base) as usize + index * 16;
        let descriptor = &self.memory[at..at + 16];
        (le16(descriptor, 0), le64(descriptor, 8))
    }

    fn first_restock(&mut self, write: u32) {
        if write != 32 {
            self.refused = Some(format!("indice d'écriture {write}"));
            return;
        }
        for index in 0..write as usize {
            let (rbid, address) = self.descriptor(index);
            if rbid as usize != index + 1 || !address.is_multiple_of(PAGE as u64) {
                self.refused = Some(format!("descripteur libre {index}"));
                return;
            }
            if let Err(why) = self.claim("tampon", address, PAGE) {
                self.refused = Some(why);
                return;
            }
            self.pool.push_back(rbid);
            self.addresses.insert(rbid, address);
        }
        self.free_read = 32;
        if self.fault == Fault::NoPacket {
            return;
        }
        match self.fault {
            Fault::OtherFirst | Fault::SameBufferTwice => {
                self.pending.push_back(frame(2, 0, &[0; 16]));
            }
            Fault::InvalidFirst => self
                .pending
                .push_back(0x5555_0000u32.to_le_bytes().to_vec()),
            Fault::OtherGroupFirst => self.pending.push_back(frame(1, 5, &[0; 16])),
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
        // `iwl_alive_ntf_v7` : 144 octets, le SKU à 116.
        payload.resize(
            match (self.fault, self.later) {
                (Fault::ShortAlive, _) => 8,
                (_, Later::NoSku) => 80,
                _ => 144,
            },
            0,
        );
        if payload.len() == 144 {
            payload[20..24].copy_from_slice(&self.error_tables[0].to_le_bytes());
            payload[108..112].copy_from_slice(&self.error_tables[1].to_le_bytes());
        }
        if payload.len() == 144 && self.later != Later::ZeroSku {
            for (index, word) in SKU.iter().enumerate() {
                payload[116 + index * 4..120 + index * 4].copy_from_slice(&word.to_le_bytes());
            }
        }
        let mut alive = frame(1, 0, &payload);
        if let Fault::Length(length) = self.fault {
            alive[..4].copy_from_slice(&length.to_le_bytes());
        }
        self.pending.push_back(alive);
    }

    /// Les tampons redonnés, du dernier descripteur lu jusqu'à `write`.
    fn more_buffers(&mut self, write: u32) {
        if !write.is_multiple_of(8) || write as usize >= 64 {
            self.refused = Some(format!("indice d'écriture {write}"));
            return;
        }
        while self.free_read != write as usize {
            let (rbid, address) = self.descriptor(self.free_read);
            if self.addresses.get(&rbid) != Some(&address) || !self.out.remove(&rbid) {
                self.refused = Some(format!("tampon {rbid} redonné sans être rendu"));
                return;
            }
            self.pool.push_back(rbid);
            self.free_read = (self.free_read + 1) % 64;
        }
    }

    /// Les trames prêtes, chacune dans un tampon libre.
    pub fn deliver(&mut self) {
        while !self.pending.is_empty() {
            let Some(rbid) = self.pool.pop_front() else {
                break;
            };
            let mut bytes = self.pending.pop_front().unwrap();
            if self.later == Later::LongReply
                && bytes.len() > 8
                && bytes[4] == 0xFE
                && bytes[5] == 0xC
            {
                bytes[..4].copy_from_slice(&5000u32.to_le_bytes());
            }
            let mut named = match self.fault {
                Fault::Rbid(rbid) => rbid,
                Fault::SameBufferTwice => 1,
                _ => rbid,
            };
            let address = self.addresses[&rbid];
            self.write_memory(address, &bytes);
            if self.later == Later::BadRbid && !self.commands.is_empty() {
                named = 33;
            }
            if self.later == Later::StaleRbid && !self.commands.is_empty() {
                // Un tampon déjà rendu, et pas redonné : le premier
                // rendu après ALIVE.
                named = *self.out.iter().next().unwrap_or(&rbid);
            }
            self.out.insert(rbid);
            let mut used = [0u8; 32];
            used[4..6].copy_from_slice(&named.to_le_bytes());
            self.write_memory(self.used_ring + (self.used % 64) as u64 * 32, &used);
            self.used += 1;
        }
        let closed = if self.fault == Fault::Wrapped {
            64
        } else {
            (self.used & 0xFFF) as u16
        };
        self.write_memory(self.status, &closed.to_le_bytes());
    }

    /// La sonnette du PNVM.
    pub fn doorbell(&mut self, value: u32) {
        // `UREG_DOORBELL_TO_ISR6_RESET_HANDSHAKE` : un micrologiciel vivant
        // l'accuse par `RESET_DONE` ; un micrologiciel en faute, jamais.
        if value & 0b11 == 0b11 {
            self.shaken = Some(!left(self));
            if self.later != Later::NoHandshake && self.int & 1 << 25 == 0 {
                self.int |= 1 << 2;
            }
            return;
        }
        if value & 1 << 20 == 0 {
            return;
        }
        if self.later == Later::ZeroSku || self.later == Later::NoSku {
            self.refused = Some("sonnette sans SKU".into());
            return;
        }
        if !self.commands.is_empty() {
            self.refused = Some("sonnette après les commandes".into());
            return;
        }
        self.rung = true;
        let loaded = self.later != Later::PnvmIgnored && self.pnvm_given();
        self.pnvm_loaded = Some(loaded);
        if self.later != Later::NoPnvm {
            // Sans PNVM, l'état qu'a dit la vraie carte au banc ; avec, une
            // valeur choisie ici (celle de la vraie carte n'est pas encore
            // connue, et Linux ne la lit pas).
            let word: u32 = match (loaded, self.later) {
                (true, Later::MacInReady) => u32::from_be_bytes([0, MAC[3], MAC[4], MAC[5]]),
                (true, _) => 0,
                (false, _) => 0x0005_0005,
            };
            let full = word.to_le_bytes();
            let status: &[u8] = if self.later == Later::ShortPnvm {
                &full[..2]
            } else {
                &full
            };
            self.pending.push_back(frame_seq(0xFE, 0xC, 0x8000, status));
            self.pnvm_done = true;
        }
        self.deliver();
    }

    /// Le PNVM que nomme `iwl_prph_scratch.ctrl_cfg.pnvm_cfg` (octets 16
    /// et 24 des réglages, dont le contexte de démarrage donne l'adresse à
    /// son octet 88) : celui qu'attend la carte, à l'octet près, posé comme
    /// Linux (tableau d'adresses en morceaux, ou bout à bout).
    fn pnvm_given(&mut self) -> bool {
        let context = (self.reg64(0x118) - self.base) as usize;
        let scratch = (le64(&self.memory, context + 88) - self.base) as usize;
        let base = le64(&self.memory, scratch + 16);
        let size = le32(&self.memory, scratch + 24) as usize;
        let total: usize = self.expected_pnvm.iter().map(Vec::len).sum();
        if size == 0 {
            return false;
        }
        if size != total {
            self.refused = Some(format!("PNVM de {size} octets, {total} attendus"));
            return false;
        }
        let inside = |address: u64, len: usize| {
            address >= self.base && address + len as u64 <= self.base + self.memory.len() as u64
        };
        if self.fragmented {
            if !inside(base, 512) {
                self.refused = Some("tableau du PNVM hors de la part".into());
                return false;
            }
            let table = (base - self.base) as usize;
            for (index, chunk) in self.expected_pnvm.iter().enumerate() {
                let address = le64(&self.memory, table + index * 8);
                if !inside(address, chunk.len()) || !address.is_multiple_of(PAGE as u64) {
                    self.refused = Some(format!("donnée {index} du PNVM hors de la part"));
                    return false;
                }
                let at = (address - self.base) as usize;
                if self.memory[at..at + chunk.len()] != chunk[..] {
                    self.refused = Some(format!("donnée {index} du PNVM fausse"));
                    return false;
                }
            }
            if le64(&self.memory, table + self.expected_pnvm.len() * 8) != 0 {
                self.refused = Some("tableau du PNVM trop long".into());
                return false;
            }
        } else {
            let whole: Vec<u8> = self.expected_pnvm.concat();
            if !inside(base, whole.len()) {
                self.refused = Some("PNVM hors de la part".into());
                return false;
            }
            let at = (base - self.base) as usize;
            if self.memory[at..at + whole.len()] != whole[..] {
                self.refused = Some("PNVM bout à bout faux".into());
                return false;
            }
        }
        true
    }

    /// L'indice d'écriture de la file de commandes : chaque TFD nouveau
    /// est lu, relu contre ce que Linux pose, puis la carte répond.
    pub fn commands_written(&mut self, value: u32) {
        if value >> 16 != 0 {
            self.refused = Some(format!("file {}", value >> 16));
            return;
        }
        if self.later == Later::Vanish {
            self.card.gone = true;
            return;
        }
        let needs_pnvm = !matches!(self.later, Later::ZeroSku | Later::NoSku);
        if needs_pnvm && !self.pnvm_done {
            self.refused = Some("commande avant la fin du PNVM".into());
            return;
        }
        while self.cmd_read != (value & 0xFF) as usize {
            if let Err(why) = self.command() {
                self.refused = Some(why);
                return;
            }
            self.cmd_read = (self.cmd_read + 1) % 128;
        }
        self.deliver();
    }

    fn command(&mut self) -> Result<(), String> {
        // La file, à l'adresse que dit le contexte de démarrage.
        let context = self.reg64(0x118);
        let at = (context - self.base) as usize;
        let tfd_base = le64(&self.memory, at + 52);
        let tfd_at = (tfd_base - self.base) as usize + self.cmd_read * 256;
        let tfd = self.memory[tfd_at..tfd_at + 256].to_vec();
        let count = le16(&tfd, 0) as usize;
        if count == 0 || count > 25 {
            return Err(format!("TFD de {count} tampons"));
        }
        let mut bytes = Vec::new();
        for index in 0..count {
            let len = le16(&tfd, 2 + index * 10) as usize;
            let address = le64(&tfd, 4 + index * 10);
            if address < self.base || address + len as u64 > self.base + self.memory.len() as u64 {
                return Err("tampon de commande hors de la part".into());
            }
            if index == 0 && !address.is_multiple_of(64) {
                return Err("premier tampon non aligné sur 64 octets".into());
            }
            let from = (address - self.base) as usize;
            bytes.extend_from_slice(&self.memory[from..from + len]);
        }
        // Le premier tampon tient les 20 premiers octets, ou toute la
        // commande si elle est plus courte (`IWL_FIRST_TB_SIZE`).
        if le16(&tfd, 2) as usize != bytes.len().min(20) {
            return Err(format!("premier tampon de {} octets", le16(&tfd, 2)));
        }
        if bytes.len() < 8 {
            return Err("commande sans en-tête".into());
        }
        let (id, group, sequence) = (bytes[0], bytes[1], le16(&bytes, 2));
        let length = le16(&bytes, 4) as usize;
        if sequence != self.cmd_read as u16
            || length != bytes.len() - 8
            || bytes[6] != 0
            || bytes[7] != 0
        {
            return Err(format!("en-tête {:x?}", &bytes[..8]));
        }
        let payload = bytes[8..].to_vec();
        self.commands.push((group, id, sequence, payload.clone()));
        // Le micrologiciel lit le PNVM après `NVM_ACCESS_COMPLETE` : sans
        // lui, la faute du banc (`SW_ERR`, « PNVM data is missing »).
        let missing = self.pnvm_loaded == Some(false) && (group, id) == (0xC, 0x0);
        if missing
            || matches!(
                self.later,
                Later::SwError | Later::NoAccessAfterFault | Later::MacInTables
            )
        {
            self.int |= 1 << 25;
            let logs = if self.later == Later::MacInTables {
                MAC_LOGS
            } else {
                [LMAC_LOG, UMAC_LOG]
            };
            for (table, log) in self.error_tables.into_iter().zip(logs) {
                for (index, word) in log.into_iter().enumerate() {
                    // Les bits de cache ne font pas partie de l'adresse.
                    self.sram
                        .insert((table & !0xC000_0000) + index as u32 * 4, word);
                }
            }
            if self.later == Later::NoAccessAfterFault {
                self.card.access = false;
            }
            return Ok(());
        }
        if self.later == Later::Mute(group, id) {
            return Ok(());
        }
        let reply = match (group, id) {
            (0x2, 0x3) if payload == 2u32.to_le_bytes() => Vec::new(),
            (0xC, 0x0) if payload == [0; 4] => Vec::new(),
            (0xC, 0x2) if payload == [0; 4] => {
                let mut info = vec![0u8; 468];
                info[4..6].copy_from_slice(&0x0A1Du16.to_le_bytes());
                info[6] = 7;
                info[7] = 2;
                info[8..12].copy_from_slice(&0x1Fu32.to_le_bytes());
                let tx = if self.later == Later::MacInReady {
                    u32::from_le_bytes([MAC[5], MAC[4], MAC[3], 0])
                } else {
                    3
                };
                info[12..16].copy_from_slice(&tx.to_le_bytes());
                info[16..20].copy_from_slice(&3u32.to_le_bytes());
                info[20..24].copy_from_slice(&1u32.to_le_bytes());
                if let Later::NvmLength(length) = self.later {
                    info.resize(length, 0);
                }
                info
            }
            _ => return Err(format!("commande {group:#x}/{id:#x} {payload:x?}")),
        };
        if self.later == Later::Spam {
            for _ in 0..100 {
                self.pending
                    .push_back(frame_seq(0x99, 0x1, 0x8000, &[1, 2, 3, 4]));
            }
        }
        if self.later == Later::Chatty {
            self.pending
                .push_back(frame_seq(0xB1, 0x0, sequence, &[0; 8]));
            self.pending
                .push_back(frame_seq(0xF7, 0x0, 0x8000, &[0x77; 200]));
        }
        if self.later == Later::ShortFrame && self.commands.len() == 1 {
            let mut short = frame(0x99, 0x0, &[]);
            short[..4].copy_from_slice(&2u32.to_le_bytes());
            self.pending.push_back(short);
        }
        if self.later == Later::Strays {
            self.pending
                .push_back(frame_seq(id, group, sequence.wrapping_add(5), &[9; 8]));
            self.pending
                .push_back(frame_seq(id ^ 0x40, group, sequence, &[9; 8]));
        }
        let init_complete = frame_seq(4, 0, 0x8000, &[0; 4]);
        let done = (group, id) == (0xC, 0x0) && self.later != Later::NoInitComplete;
        if done && self.later == Later::InitFirst {
            self.pending.push_back(init_complete.clone());
        }
        self.pending
            .push_back(frame_seq(id, group, sequence, &reply));
        if done && self.later != Later::InitFirst {
            self.pending.push_back(init_complete);
        }
        Ok(())
    }
}

/// Une trame de séquence donnée.
pub fn frame_seq(command: u8, group: u8, sequence: u16, payload: &[u8]) -> Vec<u8> {
    let mut bytes = frame(command, group, payload);
    bytes[6..8].copy_from_slice(&sequence.to_le_bytes());
    bytes
}

/// Une trame : longueur (en-tête de commande compris), commande, groupe,
/// séquence, données.
pub fn frame(command: u8, group: u8, payload: &[u8]) -> Vec<u8> {
    let mut bytes = ((payload.len() + 4) as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(&[command, group, 0, 0]);
    bytes.extend_from_slice(payload);
    bytes
}

/// Ce que la carte attend : l'IML et les sections du fichier chargé.
#[derive(Clone)]
pub struct Expected {
    pub iml: Vec<u8>,
    pub sections: [Vec<(u32, Vec<u8>)>; 3],
}

impl Expected {
    pub fn sample() -> Self {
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
            HBUS_TARG_MEM_RDAT => {
                if !self.card.awake() {
                    self.refused = Some("mémoire lue sans l'accès à la MAC".into());
                    return 0xA5A5_A5A2;
                }
                let word = self.sram.get(&self.sram_at).copied().unwrap_or(0);
                self.sram_at = self.sram_at.wrapping_add(4);
                self.sram_reads += 1;
                word
            }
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
            HBUS_TARG_WRPTR => self.commands_written(value),
            HBUS_TARG_MEM_RADDR => self.sram_at = value,
            HBUS_TARG_PRPH_WDAT
                if self.card.waddr == (UREG_DOORBELL_TO_ISR6 + UMAC) & 0x00FF_FFFF =>
            {
                self.doorbell(value);
            }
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
                if let Some(lying) = &self.lying {
                    for (index, byte) in bytes.iter_mut().enumerate() {
                        if lying.contains(&(offset + index)) {
                            *byte = 0xEE;
                        }
                    }
                }
                true
            }
            None => false,
        }
    }
}

/// Le PNVM modèle, pour le SKU de l'ALIVE simulé, fait une fois.
pub fn pnvm_file() -> &'static [u8] {
    static FILE: OnceLock<Vec<u8>> = OnceLock::new();
    FILE.get_or_init(|| super::fichier::sample_pnvm(SKU))
}

/// La partie du PNVM modèle qui va à la carte simulée.
pub fn pnvm() -> pnvm::Pnvm<'static> {
    let card = pnvm::Card {
        sku: SKU,
        hw_rev: MA_B0,
        rf_id: super::GF_A0,
    };
    pnvm::Pnvm::parse(pnvm_file(), &card).unwrap()
}

/// Les pages réservées au PNVM modèle.
pub fn pnvm_reserve(fragmented: bool) -> usize {
    pnvm::Pnvm::largest(pnvm_file(), fragmented).unwrap()
}

/// Démarre `ucode` avec la réserve du PNVM modèle.
pub fn boot_for_j3(card: &mut Ax211, ucode: &Ucode<'_>) -> Result<Alive, Failed> {
    boot::start_with(card, ucode, MA_B0, pnvm_reserve(ucode.fragmented_pnvm))
}

pub fn attempt(card: &mut Ax211, file: &[u8]) -> Result<boot::Alive, Failed> {
    let ucode = Ucode::parse(file).unwrap();
    boot::start(card, &ucode, MA_B0)
}

/// La cause seule, pour les essais qui ne regardent pas le départ.
pub fn start(card: &mut Ax211, file: &[u8]) -> Result<boot::Alive, Error> {
    attempt(card, file).map_err(|failed| failed.cause)
}

/// Démarre puis initialise : l'ALIVE doit venir sans refus.
#[allow(clippy::result_large_err)] // `Stopped`, celui de `init::run`
pub fn initialize(card: &mut Ax211, file: &[u8]) -> Result<Ready, Stopped> {
    let ucode = Ucode::parse(file).unwrap();
    let alive = boot_for_j3(card, &ucode).unwrap();
    assert_eq!(card.refused, None);
    init::run(card, &ucode, &alive, Some(&pnvm()))
}

/// Le fichier modèle versionné, fait une fois.
pub fn versioned() -> &'static [u8] {
    static FILE: OnceLock<Vec<u8>> = OnceLock::new();
    FILE.get_or_init(|| super::fichier::sample_versioned().bytes)
}

/// Une carte démarrée jusqu'à ALIVE par le fichier modèle versionné, puis
/// réglée pour `later`. Le démarrage se fait une fois par binaire d'essais
/// et chaque essai en part d'une copie : sous Miri, il coûtait l'essentiel
/// d'un essai de J3 (0.39.0 : 640 s pour les 13 essais de tests/arret.rs).
/// Ce qui change l'ALIVE lui-même (`NoSku`, `ZeroSku`) se démarre pour de
/// bon ; un essai qui règle la carte avant ALIVE (tables d'erreur, faute)
/// démarre lui-même : `Ax211::later` puis `boot::start`.
pub fn booted(later: Later) -> (Ax211, Alive) {
    static BOOTED: OnceLock<(Ax211, Alive)> = OnceLock::new();
    if matches!(later, Later::NoSku | Later::ZeroSku) {
        let (mut card, file) = Ax211::later(later);
        let alive = boot_for_j3(&mut card, &Ucode::parse(&file).unwrap()).unwrap();
        assert_eq!(card.refused, None);
        return (card, alive);
    }
    let (template, alive) = BOOTED.get_or_init(|| {
        let (mut card, _) = Ax211::later(Later::None);
        let alive = boot_for_j3(&mut card, &Ucode::parse(versioned()).unwrap()).unwrap();
        assert_eq!(card.refused, None);
        (card, alive)
    });
    let mut card = template.clone();
    card.set_later(later);
    (card, *alive)
}

/// Initialise une copie de la carte démarrée, réglée pour `later`.
#[allow(clippy::result_large_err)] // `Stopped`, celui de `init::run`
pub fn ready(later: Later) -> (Ax211, Result<Ready, Stopped>) {
    let (mut card, alive) = booted(later);
    let outcome = init::run(
        &mut card,
        &Ucode::parse(versioned()).unwrap(),
        &alive,
        Some(&pnvm()),
    );
    (card, outcome)
}

/// Une initialisation de `later` qui s'arrête : la carte et l'arrêt.
pub fn stopped(later: Later) -> (Ax211, Stopped) {
    let (card, outcome) = ready(later);
    (card, outcome.unwrap_err())
}

pub fn left(card: &Ax211) -> bool {
    card.card.wrote(CSR_RESET, RESET_SW_RESET)
}
