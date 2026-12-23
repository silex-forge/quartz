// SPDX-License-Identifier: BSD-3-Clause
// Copyright (C) 2012-2014, 2018-2026 Intel Corporation
// Copyright (C) 2013-2015 Intel Mobile Communications GmbH
// Copyright (C) 2016-2017 Intel Deutschland GmbH
// Porté de mvm/fw.c (iwl_run_unified_mvm_ucode, iwl_send_phy_cfg_cmd),
// de fw/pnvm.c (iwl_pnvm_load), de iwl-nvm-parse.c (iwl_get_nvm), de
// pcie/tx-gen2.c (iwl_pcie_gen2_enqueue_hcmd, iwl_txq_inc_wr_ptr), de
// pcie/rx.c (iwl_pcie_rx_handle, iwl_pcie_rxmq_restock,
// iwl_pcie_rxq_inc_wr_ptr) et des en-têtes fw/api/nvm-reg.h,
// fw/api/commands.h, fw/api/alive.h, Linux v7.4, sous « GPL-2.0 OR
// BSD-3-Clause », pris ici sous BSD-3-Clause.
//! Après ALIVE, l'initialisation du micrologiciel (jalon J3) : PNVM,
//! commandes d'initialisation, fin de l'initialisation, lecture de la NVM
//! et de l'adresse MAC.
//!
//! La suite est celle de Linux pour une AX211 (`iwl_run_unified_mvm_ucode`,
//! micrologiciel unifié, mode d'opération `mvm`) :
//!
//! 1. PNVM : si l'ALIVE porte un SKU non nul, la partie du fichier PNVM
//!    qui va à la carte ([`crate::pnvm::Pnvm::parse`]) posée dans la part
//!    (`iwl_trans_pcie_ctx_info_v2_load_pnvm` : en morceaux avec leur
//!    tableau d'adresses si le micrologiciel a `FRAGMENTED_PNVM_IMG`, sinon
//!    deux données bout à bout), son adresse et sa taille dans
//!    `iwl_prph_scratch.ctrl_cfg.pnvm_cfg` (`iwl_trans_pcie_ctx_info_v2_set_pnvm`),
//!    puis la sonnette `UREG_DOORBELL_TO_ISR6_PNVM` et la notification
//!    `PNVM_INIT_COMPLETE_NTFY` en 250 ms (`iwl_pnvm_load`). Sans PNVM, la
//!    vraie carte s'arrête sur « PNVM data is missing » après
//!    `NVM_ACCESS_COMPLETE` (banc du 2026-12-24) : J3 refuse alors de
//!    commencer ([`Error::Pnvm`]).
//! 2. `INIT_EXTENDED_CFG_CMD`, drapeau `IWL_INIT_NVM` seul ;
//! 3. `NVM_ACCESS_COMPLETE` (aucune NVM externe) ;
//! 4. `PHY_CONFIGURATION_CMD` : PAS envoyée, comme Linux pour un
//!    micrologiciel unifié sans diversité d'antenne (radio « gf ») ;
//! 5. `INIT_COMPLETE_NOTIF` en 2 s ;
//! 6. `NVM_GET_INFO`, réponse de la taille exacte que dit la version de
//!    sa notification ;
//! 7. adresse MAC lue dans les registres ([`crate::nvm::mac_address`]).
//!
//! Chaque commande part seule par la file de commandes et attend sa
//! réponse 2 s au plus (`HOST_COMPLETE_TIMEOUT`). Tout ce que rend la
//! carte est tenu pour hostile : un tampon qu'elle n'a pas, une trame
//! hors de son tampon, une réponse de taille fausse sont refusés ; une
//! trame qui n'est pas attendue est rendue sans être lue. Une faute du
//! micrologiciel (`SW_ERR`) ou du DMA (`HW_ERR`) arrête tout. Tout échec
//! rend la carte ([`stop`] : la poignée de main de Linux, puis
//! [`crate::ident::leave`]).
//!
//! Un arrêt dit ce qui l'a causé ([`Refusal`]) : les registres de cause
//! et les tables d'erreur du micrologiciel pour une faute, le descripteur
//! pour un tampon refusé, l'en-tête pour une trame refusée ; et les
//! en-têtes des dernières trames lues. Jamais une charge : rien de ce
//! qu'une trame porte au-delà de son en-tête n'en sort.

use core::fmt;

use crate::boot::{
    self, ALIVE_STEP_US, Alive, CMD_QUEUE_PAGE, CMD_QUEUE_SIZE, FIRST_TB_SLOT, FREE_RBD_SIZE,
    FREE_RING_PAGE, Layout, PAGE, RX_BUFFERS, RX_QUEUE_SIZE, SCRATCH_PAGE, STATUS_PAGE, TFD_SIZE,
    bus, offset, put, store,
};
use crate::csr::{
    CSR_INT, CSR_MSIX_HW_INT_CAUSES_AD, DOORBELL_PNVM, HBUS_TARG_MEM_RADDR, HBUS_TARG_MEM_RDAT,
    HBUS_TARG_WRPTR, INT_BIT_HW_ERR, INT_BIT_SW_ERR, RFH_Q0_FRBDCB_WIDX_TRG, UMAC_PRPH_OFFSET,
    UREG_DOORBELL_TO_ISR6,
};
use crate::hcmd::{
    self, CMD_QUEUE, Command, HEADER_SIZE, Header, INIT_COMPLETE_NOTIF, INIT_EXTENDED_CFG_CMD,
    NVM_ACCESS_COMPLETE, NVM_GET_INFO, PNVM_INIT_COMPLETE_NTFY, REGULATORY_AND_NVM_GROUP,
    SYSTEM_GROUP,
};
use crate::nvm::MacAddress;
use crate::pnvm::{self, CHUNKS_MAX};
use crate::ucode::{FW_ADDR_CACHE_CONTROL, Ucode};
use crate::{Dma, Error, Host, ident, nvm};

/// Une commande et sa réponse : 2 s (`HOST_COMPLETE_TIMEOUT`).
const COMMAND_TIMEOUT_US: u32 = 2_000_000;
/// Où `iwl_prph_scratch` nomme le PNVM (`ctrl_cfg.pnvm_cfg` :
/// `pnvm_base_addr`, `pnvm_size`).
const PNVM_CFG_BASE: usize = 16;
const PNVM_CFG_SIZE: usize = 24;
/// Le PNVM : 250 ms (`MVM_UCODE_PNVM_TIMEOUT`).
const PNVM_TIMEOUT_US: u32 = 250_000;
/// La fin de l'initialisation : 2 s (`MVM_UCODE_ALIVE_TIMEOUT`).
const INIT_TIMEOUT_US: u32 = 2_000_000;
/// Octets du premier tampon d'une commande (`IWL_FIRST_TB_SIZE`).
const FIRST_TB_SIZE: usize = 20;
/// `IWL_INIT_NVM` (`enum iwl_init_extended_cfg`).
const INIT_NVM: u32 = 1 << 1;
/// Version de l'ALIVE à partir de laquelle il porte le SKU (`iwl_alive_fn`).
const ALIVE_WITH_SKU: u8 = 6;
/// Groupe et numéro de l'ALIVE, pour sa version.
const LEGACY_GROUP: u8 = 0;
const LONG_GROUP: u8 = 1;
const UCODE_ALIVE_NTFY: u8 = 1;
/// Tailles de la réponse à `NVM_GET_INFO` : version 5, 4, et toute autre
/// (`iwl_nvm_get_info_rsp`, `_v4`, `_v3`).
const NVM_INFO_V5: usize = 488;
const NVM_INFO_V4: usize = 468;
const NVM_INFO_V3: usize = 128;
/// La plus grande réponse lue.
const REPLY_MAX: usize = NVM_INFO_V5;
/// OTP vide (`NVM_GENERAL_FLAGS_EMPTY_OTP`).
const EMPTY_OTP: u32 = 1 << 0;
/// En-têtes des dernières trames lues, gardés pour le journal.
pub const LAST_FRAMES: usize = 4;
/// Mots lus de chaque table d'erreur : `valid`, `error_id`, puis huit
/// (`iwl_error_event_table` jusqu'à `data3` ; `iwl_umac_error_event_table`
/// jusqu'à `umac_major`).
pub const ERROR_WORDS: usize = 10;
/// La poignée de main avant l'arrêt : 200 ms (`FW_RESET_TIMEOUT`).
const RESET_TIMEOUT_US: u32 = 200_000;
/// `UREG_DOORBELL_TO_ISR6_RESET_HANDSHAKE`.
const DOORBELL_RESET_HANDSHAKE: u32 = 0b11;
/// `CSR_INT_BIT_RESET_DONE`, et `MSIX_HW_INT_CAUSES_REG_RESET_DONE` au
/// même bit.
const INT_BIT_RESET_DONE: u32 = 1 << 2;
/// Assertion « PNVM data is missing » (`FW_SYSASSERT_PNVM_MISSING`), le
/// processeur masqué (`FW_SYSASSERT_CPU_MASK`).
const SYSASSERT_PNVM_MISSING: u32 = 0x0010_070D;
const SYSASSERT_CPU_MASK: u32 = 0xF000_0000;

/// L'étape où l'initialisation s'est arrêtée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// L'ALIVE donné n'est pas bon, ou ne porte pas le SKU que sa version
    /// promet.
    Alive,
    /// Les tampons rendus jusqu'à l'ALIVE.
    Restock,
    /// La sonnette du PNVM et sa notification.
    Pnvm,
    /// `INIT_EXTENDED_CFG_CMD`.
    InitConfig,
    /// `NVM_ACCESS_COMPLETE`.
    NvmAccess,
    /// `INIT_COMPLETE_NOTIF`.
    InitComplete,
    /// `NVM_GET_INFO`.
    NvmInfo,
    /// L'adresse MAC.
    Address,
}

/// L'en-tête d'une trame rendue, tel que lu : rien de sa charge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Head {
    /// Le tampon (`rbid`, de 1 à 32).
    pub buffer: u8,
    /// Longueur et drapeaux (`len_n_flags`).
    pub len_n_flags: u32,
    /// Numéro (`hdr.cmd`), groupe (`hdr.group_id`), séquence.
    pub cmd: u8,
    /// Voir `cmd`.
    pub group: u8,
    /// Voir `cmd`.
    pub sequence: u16,
}

/// La borne qu'une trame franchit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    /// Longueur plus courte que l'en-tête de commande.
    Short,
    /// Trame plus longue que son tampon.
    PastBuffer,
    /// Réponse attendue plus longue que la plus grande que le pilote lit.
    PastReply,
    /// Notification du PNVM sans son mot d'état.
    ShortPnvm,
}

/// Une table d'erreur lue dans la mémoire de la carte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErrorLog {
    /// Son adresse : celle du fichier, que l'ALIVE a redite (bits de cache
    /// ôtés).
    pub address: u32,
    /// Ses [`ERROR_WORDS`] premiers mots : `valid`, `error_id`, puis les
    /// liens et données de l'erreur.
    pub words: [u32; ERROR_WORDS],
}

impl ErrorLog {
    /// Le code de l'erreur (`error_id`).
    #[must_use]
    pub const fn error_id(&self) -> u32 {
        self.words[1]
    }

    /// L'assertion « PNVM data is missing » de Linux.
    #[must_use]
    pub const fn pnvm_missing(&self) -> bool {
        self.error_id() & !SYSASSERT_CPU_MASK == SYSASSERT_PNVM_MISSING
    }
}

/// Pourquoi une table d'erreur n'est pas lue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// L'ALIVE n'en donne pas (adresse nulle, ou ALIVE trop court).
    NoAddress,
    /// Le fichier ne dit pas où elle est (pas de TLV 55 ou 54) : rien à
    /// quoi comparer l'adresse de l'ALIVE, donnée ici.
    NotInFile(u32),
    /// L'ALIVE dit une autre adresse que celle du fichier.
    Elsewhere {
        /// Celle du fichier.
        file: u32,
        /// Celle de l'ALIVE, bits de cache ôtés.
        alive: u32,
    },
    /// Une adresse non alignée sur 4 octets.
    Misaligned,
    /// L'accès à la MAC refusé : la mémoire de la carte ne se lit pas.
    Access,
}

/// Où lire une table d'erreur : l'adresse que dit l'ALIVE (`alive`),
/// seulement si elle est celle du fichier (`file`, [`Ucode::error_tables`]),
/// bits de cache ([`FW_ADDR_CACHE_CONTROL`]) ôtés, et alignée. Linux prend
/// l'adresse du fichier et ne fait qu'avertir si l'ALIVE en dit une autre
/// (`iwl_fw_umac_set_alive_err_table`) ; ici, une autre adresse n'est pas
/// lue du tout : un micrologiciel ne fait pas lire au pilote l'adresse de
/// son choix (0.39.0, relecture du correctif, n1).
///
/// # Errors
///
/// Voir [`Unread`].
pub const fn error_table(alive: u32, file: Option<u32>) -> Result<u32, Unread> {
    let address = alive & !FW_ADDR_CACHE_CONTROL;
    match file {
        _ if address == 0 => Err(Unread::NoAddress),
        None => Err(Unread::NotInFile(address)),
        Some(file) if file != address => Err(Unread::Elsewhere {
            file,
            alive: address,
        }),
        Some(_) if !address.is_multiple_of(4) => Err(Unread::Misaligned),
        Some(_) => Ok(address),
    }
}

/// Ce que la carte a fait hors des règles, avec ses valeurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Faute dite (`SW_ERR`, `HW_ERR`) : `CSR_INT`, les causes MSI-X, et
    /// les tables d'erreur de la LMAC et de l'UMAC si l'ALIVE les situe.
    Fault {
        /// `CSR_INT`.
        int: u32,
        /// `CSR_MSIX_HW_INT_CAUSES_AD`.
        msix: u32,
        /// Voir [`ErrorLog`] et [`Unread`].
        lmac: Result<ErrorLog, Unread>,
        /// Voir [`ErrorLog`] et [`Unread`].
        umac: Result<ErrorLog, Unread>,
    },
    /// Le descripteur rendu `index` (le compte des rendus disant `closed`)
    /// nomme `rbid`, hors de 1 à 32 ou un tampon que la carte ne tient pas.
    Rbid {
        /// Voir la variante.
        index: u8,
        /// Voir la variante.
        closed: u8,
        /// Voir la variante.
        rbid: u16,
    },
    /// Une trame qui franchit `bound`.
    Frame {
        /// Voir [`Bound`].
        bound: Bound,
        /// Voir [`Head`].
        head: Head,
    },
}

/// Une initialisation arrêtée : où, pourquoi, ce que la carte a fait de
/// travers, et son départ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped {
    /// L'étape.
    pub step: Step,
    /// Ce qui l'a arrêtée.
    pub cause: Error,
    /// Ce qu'a rendu le départ de la carte : `Err` dit qu'elle n'est PAS
    /// rendue, ou que son arrêt n'est pas confirmé ([`ident::Quiet`]).
    pub left: Result<ident::Quiet, Error>,
    /// La règle enfreinte, avec ses valeurs ; `None` pour une attente
    /// échue, une carte partie ou une mémoire refusée.
    pub refusal: Option<Refusal>,
    /// Les en-têtes des dernières trames lues, la plus ancienne d'abord.
    pub last: [Option<Head>; LAST_FRAMES],
    /// L'état que la notification du PNVM a dit, si elle est venue.
    pub pnvm: Option<u32>,
    /// Trames rendues sans être attendues.
    pub ignored: u32,
    /// La carte a accusé la poignée de main de l'arrêt.
    pub handshake: bool,
    /// Champs du diagnostic mis à zéro parce qu'ils portaient les trois
    /// derniers octets de l'adresse de la carte (`mask`) ; `None` :
    /// l'adresse ne s'est pas lue, le diagnostic n'est pas vérifié contre
    /// elle.
    pub masked: Option<u8>,
}

/// Ce qu'a dit le PNVM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pnvm {
    /// SKU nul : rien à demander (`iwl_pnvm_load`).
    NotAsked,
    /// Partie donnée, sonnette tirée ; l'état que dit la notification.
    /// Linux ne l'interprète pas (`iwl_pnvm_complete_fn` l'écrit au
    /// journal de mise au point et rend vrai quel qu'il soit) : c'est la
    /// venue de la notification qui compte.
    Answered(u32),
}

/// Ce que la NVM dit de la carte (`iwl_nvm_get_info_rsp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nvm {
    /// Version de la NVM.
    pub version: u16,
    /// Adresses MAC réservées à la carte.
    pub addresses: u8,
    /// L'OTP est vide.
    pub empty_otp: bool,
    /// Drapeaux du SKU de la MAC (`NVM_MAC_SKU_FLAGS_*`).
    pub mac_sku: u32,
    /// Chaînes d'émission et de réception.
    pub tx_chains: u32,
    /// Voir `tx_chains`.
    pub rx_chains: u32,
    /// Régulation par le micrologiciel (`lar_enabled`).
    pub lar: bool,
}

impl Nvm {
    /// Bande 2,4 GHz (`NVM_MAC_SKU_FLAGS_BAND_2_4_ENABLED`).
    #[must_use]
    pub const fn band_2ghz(&self) -> bool {
        self.mac_sku & 1 << 0 != 0
    }

    /// Bande 5,2 GHz.
    #[must_use]
    pub const fn band_5ghz(&self) -> bool {
        self.mac_sku & 1 << 1 != 0
    }

    /// 802.11n, ac et ax.
    #[must_use]
    pub const fn ht(&self) -> bool {
        self.mac_sku & 1 << 2 != 0
    }

    /// Voir [`Self::ht`].
    #[must_use]
    pub const fn vht(&self) -> bool {
        self.mac_sku & 1 << 3 != 0
    }

    /// Voir [`Self::ht`].
    #[must_use]
    pub const fn he(&self) -> bool {
        self.mac_sku & 1 << 4 != 0
    }
}

/// Une carte initialisée.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Ready {
    /// Le PNVM.
    pub pnvm: Pnvm,
    /// La NVM.
    pub nvm: Nvm,
    /// L'adresse MAC, opaque : seuls ses trois premiers octets se lisent
    /// pour le journal.
    pub mac: MacAddress,
    /// Trames rendues sans être attendues, toutes étapes comprises.
    pub ignored: u32,
    /// Champs que le micrologiciel a choisis (état du PNVM, version de la
    /// NVM, nombre d'adresses, chaînes) mis à zéro parce qu'ils portaient
    /// une part de l'adresse de la carte, comme ceux d'un arrêt
    /// ([`Stopped::masked`]) ; `None` si aucune adresse ne s'est lue.
    pub masked: Option<u8>,
}

/// L'adresse MAC masquée : ses trois derniers octets ne sont jamais écrits.
impl fmt::Debug for Ready {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.mac.manufacturer();
        formatter
            .debug_struct("Ready")
            .field("pnvm", &self.pnvm)
            .field("nvm", &self.nvm)
            .field("mac", &format_args!("{a:02x}:{b:02x}:{c:02x}:xx:xx:xx"))
            .field("ignored", &self.ignored)
            .field("masked", &self.masked)
            .finish()
    }
}

/// Initialise le micrologiciel qui vient de dire ALIVE (`alive`, rendu
/// par [`boot::start`] sur cette carte). Le plan de la part est celui que
/// le démarrage a vérifié, gardé dans `alive` : `ucode` ne sert qu'aux
/// versions des notifications. En cas de succès, le micrologiciel tourne
/// toujours : rendez la carte ([`stop`]) quand vous en avez fini.
///
/// # Errors
///
/// [`Stopped`] : l'étape, la cause ([`Error::Firmware`] pour une réponse
/// ou un tampon hors des règles, une faute du micrologiciel ou un ALIVE
/// sans SKU ; [`Error::Timeout`] pour une réponse ou une notification qui
/// ne vient pas ; [`Error::Absent`] pour une carte qui lit tout à un ;
/// [`Error::Memory`] et [`Error::Clock`] comme au démarrage), et le
/// départ de la carte.
// Sans allocation (`no_std`), l'arrêt et ses diagnostics sont rendus par
// valeur, une seule fois, à la fin de J3 : leur taille ne coûte rien.
#[allow(clippy::result_large_err)]
pub fn run<C: Host + Dma>(
    card: &mut C,
    ucode: &Ucode<'_>,
    alive: &Alive,
    pnvm: Option<&pnvm::Pnvm<'_>>,
) -> Result<Ready, Stopped> {
    let mut link = Link::new(alive);
    let mut step = Step::Alive;
    let outcome = init(card, ucode, alive, pnvm, &mut link, &mut step);
    // Après un J3 réussi aussi, tout champ que le micrologiciel a choisi
    // passe au filtre de l'adresse avant d'être rendu (relecture, p5).
    let outcome = outcome.map(|mut ready| {
        ready.masked = filter(&nvm::address_tails(card), &mut ready, ready_fields);
        ready
    });
    outcome.map_err(|cause| {
        // Les tables d'erreur se lisent avant la remise à zéro, aux seules
        // adresses que le fichier dit.
        if let Some(Refusal::Fault { lmac, umac, .. }) = link.refusal.as_mut() {
            let [lmac_at, umac_at] = alive.error_tables;
            let [lmac_file, umac_file] = ucode.error_tables;
            *lmac = error_table(lmac_at, lmac_file).and_then(|at| error_log(card, at));
            *umac = error_table(umac_at, umac_file).and_then(|at| error_log(card, at));
        }
        // L'adresse de la carte, lue avant la remise à zéro pour le seul
        // filtre du diagnostic (n2), jamais gardée.
        let tails = nvm::address_tails(card);
        let (handshake, left) = if cause == Error::Absent {
            // Arrêtée à l'aveugle : jamais confirmée.
            (false, ident::halt(card).and(Err(Error::Master)))
        } else {
            stop(card)
        };
        let mut stopped = Stopped {
            step,
            cause,
            left,
            refusal: link.refusal,
            last: link.last,
            pnvm: link.pnvm,
            ignored: link.ignored,
            handshake,
            masked: None,
        };
        stopped.masked = filter(&tails, &mut stopped, fields);
        stopped
    })
}

/// Arrête un micrologiciel qui tourne et rend la carte, comme Linux
/// (`_iwl_trans_pcie_gen2_stop_device` : poignée de main si le
/// micrologiciel l'annonce, ce que fait le fichier 89, puis l'arrêt).
/// Rend l'accusé de la poignée de main, et le départ ([`ident::leave`]).
pub fn stop(card: &mut impl Host) -> (bool, Result<ident::Quiet, Error>) {
    let shaken = reset_handshake(card);
    (shaken, ident::leave(card))
}

/// `_iwl_trans_pcie_fw_reset_handshake` (AX210) : la sonnette
/// `UREG_DOORBELL_TO_ISR6_RESET_HANDSHAKE`, puis `RESET_DONE` en 200 ms,
/// dans `CSR_INT` ou dans les causes MSI-X. Sans accusé, comme Linux,
/// l'arrêt suit quand même.
fn reset_handshake(card: &mut impl Host) -> bool {
    if ident::grab(card).is_err() {
        return false;
    }
    ident::write_prph(
        card,
        UREG_DOORBELL_TO_ISR6 + UMAC_PRPH_OFFSET,
        DOORBELL_RESET_HANDSHAKE,
    );
    ident::release(card);
    let mut waited = 0u32;
    loop {
        let legacy = card.read32(CSR_INT);
        let msix = card.read32(CSR_MSIX_HW_INT_CAUSES_AD);
        if legacy == u32::MAX || msix == u32::MAX {
            return false;
        }
        if (legacy | msix) & INT_BIT_RESET_DONE != 0 {
            card.write32(CSR_INT, INT_BIT_RESET_DONE);
            card.write32(CSR_MSIX_HW_INT_CAUSES_AD, INT_BIT_RESET_DONE);
            return true;
        }
        if waited >= RESET_TIMEOUT_US {
            return false;
        }
        match card.pause(ALIVE_STEP_US) {
            Ok(step) => waited = waited.saturating_add(step),
            Err(_) => return false,
        }
    }
}

/// Lit la table d'erreur à `address` dans la mémoire de la carte
/// (`iwl_trans_pcie_read_mem` : l'accès à la MAC tenu, l'adresse écrite
/// une fois, chaque mot lu à la suite). Aucune adresse (0) ou une adresse
/// non alignée ([`error_table`] l'a déjà refusée) : rien n'est lu.
fn error_log(card: &mut impl Host, address: u32) -> Result<ErrorLog, Unread> {
    // L'adresse vient d'`error_table` : non nulle, alignée.
    ident::grab(card).map_err(|_| Unread::Access)?;
    card.write32(HBUS_TARG_MEM_RADDR, address);
    let mut words = [0u32; ERROR_WORDS];
    for word in &mut words {
        *word = card.read32(HBUS_TARG_MEM_RDAT);
    }
    ident::release(card);
    Ok(ErrorLog { address, words })
}

/// Un champ du diagnostic, de sa largeur écrite au journal.
enum Field<'a> {
    Byte(&'a mut u8),
    Half(&'a mut u16),
    Word(&'a mut u32),
}

impl Field<'_> {
    /// Ses octets, gros-boutistes (l'ordre de l'hexadécimal écrit), et leur
    /// nombre.
    fn bytes(&self) -> ([u8; 4], usize) {
        match self {
            Self::Byte(value) => ([**value, 0, 0, 0], 1),
            Self::Half(value) => {
                let [a, b] = value.to_be_bytes();
                ([a, b, 0, 0], 2)
            }
            Self::Word(value) => (value.to_be_bytes(), 4),
        }
    }

    fn clear(self) {
        match self {
            Self::Byte(value) => *value = 0,
            Self::Half(value) => *value = 0,
            Self::Word(value) => *value = 0,
        }
    }
}

fn head_fields(head: &mut Head, visit: &mut dyn FnMut(Field<'_>)) {
    visit(Field::Byte(&mut head.buffer));
    visit(Field::Word(&mut head.len_n_flags));
    visit(Field::Byte(&mut head.group));
    visit(Field::Byte(&mut head.cmd));
    visit(Field::Half(&mut head.sequence));
}

/// Passe `target` au filtre de chaque adresse lue (`tails`) : le nombre de
/// champs mis à zéro, `None` si aucune adresse ne s'est lue.
fn filter<T>(tails: &[Option<[u8; 3]>; 2], target: &mut T, walk: Walk<T>) -> Option<u8> {
    let checked = tails.iter().flatten().count() > 0;
    let masked = tails.iter().flatten().fold(0u8, |count, tail| {
        count.saturating_add(mask(target, walk, *tail))
    });
    checked.then_some(masked)
}

/// Le parcours des champs que la carte a choisis, dans l'ordre où le
/// service les écrit.
type Walk<T> = fn(&mut T, &mut dyn FnMut(Field<'_>));

/// Chaque champ d'un J3 réussi que la carte a choisi et que le service
/// écrit en nombre (les drapeaux des bandes ne sont écrits qu'en mots
/// choisis par le service).
/// Le SKU de l'ALIVE tel qu'il peut s'écrire au journal : ses trois mots,
/// choisis par le micrologiciel, passés au filtre de l'adresse de la carte
/// (relecture de f4da7ed, q1), et le nombre de mots mis à zéro (`None` si
/// aucune adresse ne s'est lue). Le choix de la partie du PNVM garde le
/// SKU entier : seul ce qui s'écrit est filtré.
#[must_use]
pub fn said_sku(card: &mut impl Host, sku: [u32; 3]) -> ([u32; 3], Option<u8>) {
    let mut said = sku;
    let masked = filter(&nvm::address_tails(card), &mut said, sku_fields);
    (said, masked)
}

fn sku_fields(sku: &mut [u32; 3], visit: &mut dyn FnMut(Field<'_>)) {
    sku.iter_mut().for_each(|word| visit(Field::Word(word)));
}

fn ready_fields(ready: &mut Ready, visit: &mut dyn FnMut(Field<'_>)) {
    if let Pnvm::Answered(status) = &mut ready.pnvm {
        visit(Field::Word(status));
    }
    visit(Field::Half(&mut ready.nvm.version));
    visit(Field::Byte(&mut ready.nvm.addresses));
    visit(Field::Word(&mut ready.nvm.tx_chains));
    visit(Field::Word(&mut ready.nvm.rx_chains));
}

/// Chaque champ du diagnostic que la carte a pu choisir, dans l'ordre où
/// le service l'écrit.
fn fields(stopped: &mut Stopped, visit: &mut dyn FnMut(Field<'_>)) {
    match stopped.refusal.as_mut() {
        Some(Refusal::Fault {
            int,
            msix,
            lmac,
            umac,
        }) => {
            visit(Field::Word(int));
            visit(Field::Word(msix));
            for log in [lmac, umac] {
                match log {
                    Ok(log) => {
                        visit(Field::Word(&mut log.address));
                        log.words
                            .iter_mut()
                            .for_each(|word| visit(Field::Word(word)));
                    }
                    // L'adresse que l'ALIVE a choisie, écrite elle aussi.
                    Err(Unread::NotInFile(alive) | Unread::Elsewhere { alive, .. }) => {
                        visit(Field::Word(alive));
                    }
                    Err(_) => {}
                }
            }
        }
        Some(Refusal::Rbid {
            index,
            closed,
            rbid,
        }) => {
            visit(Field::Byte(index));
            visit(Field::Byte(closed));
            visit(Field::Half(rbid));
        }
        Some(Refusal::Frame { head, .. }) => head_fields(head, visit),
        None => {}
    }
    for head in stopped.last.iter_mut().flatten() {
        head_fields(head, visit);
    }
    if let Some(pnvm) = stopped.pnvm.as_mut() {
        visit(Field::Word(pnvm));
    }
}

/// Champs du diagnostic, au plus : deux causes, deux tables (adresse et
/// mots), un en-tête refusé et les derniers lus, l'état du PNVM.
const FIELDS: usize = 2 + 2 * (1 + ERROR_WORDS) + 5 * (1 + LAST_FRAMES) + 1;
/// Leurs octets, au plus.
const STREAM: usize = 4 * FIELDS;

/// Met à zéro tout champ du diagnostic qui porte une part des trois
/// derniers octets `tail` de l'adresse de la carte, à la suite dans les
/// octets écrits (gros-boutistes, l'ordre du journal) ou dans ceux de la
/// mémoire (petits-boutistes), à l'endroit ou à l'envers, même à cheval sur
/// deux champs. Rend le nombre de champs mis à zéro. Limite : un
/// micrologiciel hostile peut encore coder l'adresse autrement (décalée
/// d'un demi-octet, chiffrée) dans les mots qu'il choisit ; ce filtre ne
/// retient que l'adresse en clair.
fn mask<T>(target: &mut T, walk: Walk<T>, tail: [u8; 3]) -> u8 {
    let mut big = [0u8; STREAM];
    let mut little = [0u8; STREAM];
    let mut owner = [0usize; STREAM];
    let mut length = 0usize;
    let mut index = 0usize;
    walk(target, &mut |field| {
        let (bytes, width) = field.bytes();
        for at in 0..width {
            let mirrored = width.saturating_sub(1).saturating_sub(at);
            if let (Some(b), Some(l), Some(o), Some(byte), Some(back)) = (
                big.get_mut(length),
                little.get_mut(length),
                owner.get_mut(length),
                bytes.get(at),
                bytes.get(mirrored),
            ) {
                *b = *byte;
                *l = *back;
                *o = index;
                length = length.saturating_add(1);
            }
        }
        index = index.saturating_add(1);
    });
    let [a, b, c] = tail;
    let mut marked = [false; FIELDS];
    for stream in [&big, &little] {
        let bytes = stream.get(..length).unwrap_or(&[]);
        for (start, window) in bytes.windows(3).enumerate() {
            if window == [a, b, c] || window == [c, b, a] {
                for at in start..start.saturating_add(3) {
                    if let Some(flag) = owner.get(at).and_then(|o| marked.get_mut(*o)) {
                        *flag = true;
                    }
                }
            }
        }
    }
    let mut count = 0u8;
    let mut index = 0usize;
    walk(target, &mut |field| {
        if marked.get(index).copied().unwrap_or(false) {
            field.clear();
            count = count.saturating_add(1);
        }
        index = index.saturating_add(1);
    });
    count
}

/// Pose la partie `given` dans la réserve de la part et la nomme dans
/// `pnvm_cfg` (`iwl_trans_pcie_ctx_info_v2_load_pnvm`, `_set_pnvm`) : en
/// morceaux (capacité du fichier démarré), le tableau de leurs adresses de bus en tête de
/// réserve puis chaque donnée à sa page (`iwl_pcie_load_payloads_segments`,
/// `iwl_pcie_set_pnvm_segments`) ; sinon exactement deux données bout à
/// bout (`iwl_pcie_load_payloads_contig`, `iwl_pcie_set_contig_pnvm`). La
/// taille donnée est le total des données dans les deux cas.
fn load_pnvm(card: &mut impl Dma, layout: &Layout, given: &pnvm::Pnvm<'_>) -> Result<(), Error> {
    let (first, reserved, fragmented) = layout.pnvm();
    // `UNFRAGMENTED_PNVM_PAYLOADS_NUMBER` : deux, ni plus ni moins.
    if given.pages(fragmented) > reserved {
        return Err(Error::PnvmReserve);
    }
    if !fragmented && given.chunks().len() != 2 {
        return Err(Error::PnvmPieces);
    }
    // Au plus 128 Kio (`pnvm::BYTES_MAX`) : tient toujours.
    let size = u32::try_from(given.bytes()).map_err(|_| Error::PnvmReserve)?;
    let start = offset(first)?;
    if fragmented {
        let mut table = [0u8; 8 * CHUNKS_MAX];
        let mut page = first.checked_add(1).ok_or(Error::Memory)?;
        for (index, chunk) in given.chunks().iter().enumerate() {
            let at = offset(page)?;
            store(card, at, chunk.data)?;
            let slot = index.checked_mul(8).ok_or(Error::Memory)?;
            put(&mut table, slot, &bus(card, at)?.to_le_bytes())?;
            page = page
                .checked_add(chunk.data.len().div_ceil(PAGE))
                .ok_or(Error::Memory)?;
        }
        store(card, start, &table)?;
    } else {
        let mut at = start;
        for chunk in given.chunks() {
            store(card, at, chunk.data)?;
            at = at.checked_add(chunk.data.len()).ok_or(Error::Memory)?;
        }
    }
    // `iwl_prph_scratch.ctrl_cfg.pnvm_cfg` : adresse (octet 16), taille
    // (octet 24).
    let scratch = offset(SCRATCH_PAGE)?;
    store(
        card,
        scratch.checked_add(PNVM_CFG_BASE).ok_or(Error::Memory)?,
        &bus(card, start)?.to_le_bytes(),
    )?;
    store(
        card,
        scratch.checked_add(PNVM_CFG_SIZE).ok_or(Error::Memory)?,
        &size.to_le_bytes(),
    )
}

fn init<C: Host + Dma>(
    card: &mut C,
    ucode: &Ucode<'_>,
    alive: &Alive,
    pnvm: Option<&pnvm::Pnvm<'_>>,
    link: &mut Link,
    step: &mut Step,
) -> Result<Ready, Error> {
    // Le plan vérifié au démarrage, jamais recalculé d'un autre fichier.
    let layout = alive.layout;
    if !alive.ok() {
        return Err(Error::Firmware);
    }
    let with_sku = ucode
        .notif_version(LEGACY_GROUP, UCODE_ALIVE_NTFY)
        .is_some_and(|version| version >= ALIVE_WITH_SKU);
    let sku_id = match alive.sku_id {
        Some(sku) => sku,
        None if with_sku => return Err(Error::Firmware),
        None => [0; 3],
    };
    *step = Step::Restock;
    link.restock_consumed(card, &layout)?;

    *step = Step::Pnvm;
    let pnvm = if sku_id == [0; 3] {
        Pnvm::NotAsked
    } else {
        // `iwl_pnvm_load` : la partie du SKU, ou rien ne commence.
        let given = pnvm
            .filter(|given| given.sku == sku_id)
            .ok_or(Error::Pnvm)?;
        load_pnvm(card, &layout, given)?;
        ident::grab(card)?;
        ident::write_prph(
            card,
            UREG_DOORBELL_TO_ISR6 + UMAC_PRPH_OFFSET,
            DOORBELL_PNVM,
        );
        ident::release(card);
        link.wait(card, &layout, PNVM_TIMEOUT_US, |link| link.pnvm.is_some())?;
        Pnvm::Answered(link.pnvm.unwrap_or_default())
    };

    *step = Step::InitConfig;
    let mut reply = [0u8; REPLY_MAX];
    link.command(
        card,
        &layout,
        Command {
            group: SYSTEM_GROUP,
            id: INIT_EXTENDED_CFG_CMD,
            version: 0,
        },
        &INIT_NVM.to_le_bytes(),
        &mut reply,
    )?;

    *step = Step::NvmAccess;
    link.command(
        card,
        &layout,
        Command {
            group: REGULATORY_AND_NVM_GROUP,
            id: NVM_ACCESS_COMPLETE,
            version: 0,
        },
        &[0; 4],
        &mut reply,
    )?;

    // `PHY_CONFIGURATION_CMD` : pas pour un micrologiciel unifié sans
    // diversité d'antenne (`iwl_send_phy_cfg_cmd`).
    *step = Step::InitComplete;
    link.wait(card, &layout, INIT_TIMEOUT_US, |link| link.init_complete)?;

    *step = Step::NvmInfo;
    let length = link.command(
        card,
        &layout,
        Command {
            group: REGULATORY_AND_NVM_GROUP,
            id: NVM_GET_INFO,
            version: 0,
        },
        &[0; 4],
        &mut reply,
    )?;
    let expected = match ucode.notif_version(REGULATORY_AND_NVM_GROUP, NVM_GET_INFO) {
        Some(5) => NVM_INFO_V5,
        Some(4) => NVM_INFO_V4,
        _ => NVM_INFO_V3,
    };
    if length != expected {
        return Err(Error::Firmware);
    }
    let nvm = parse_nvm(reply.get(..length).ok_or(Error::Firmware)?)?;

    *step = Step::Address;
    let mac: MacAddress = nvm::mac_address(card)?;
    Ok(Ready {
        pnvm,
        nvm,
        mac,
        ignored: link.ignored,
        masked: None,
    })
}

fn le32(bytes: &[u8], at: usize) -> Result<u32, Error> {
    let word = bytes
        .get(at..at.checked_add(4).ok_or(Error::Firmware)?)
        .ok_or(Error::Firmware)?;
    let mut four = [0u8; 4];
    four.copy_from_slice(word);
    Ok(u32::from_le_bytes(four))
}

/// Les champs communs aux trois versions de la réponse.
fn parse_nvm(reply: &[u8]) -> Result<Nvm, Error> {
    let flags = le32(reply, 0)?;
    let [v0, v1, _, addresses] = le32(reply, 4)?.to_le_bytes();
    Ok(Nvm {
        version: u16::from_le_bytes([v0, v1]),
        addresses,
        empty_otp: flags & EMPTY_OTP != 0,
        mac_sku: le32(reply, 8)?,
        tx_chains: le32(reply, 12)?,
        rx_chains: le32(reply, 16)?,
        lar: le32(reply, 20)? != 0,
    })
}

/// L'état des files après ALIVE.
struct Link {
    /// Prochain descripteur rendu à lire.
    read: usize,
    /// Prochaine place libre de l'anneau des tampons libres.
    free: usize,
    /// Tampons que tient la carte, un bit par identifiant : posés dans
    /// l'anneau ET annoncés par l'indice d'écriture.
    owned: u32,
    /// Tampons posés dans l'anneau, pas encore annoncés.
    queued: u32,
    /// Tampons rendus à redonner (jusqu'à l'ALIVE compris).
    consumed: u32,
    /// Prochain TFD de la file de commandes.
    next: usize,
    /// Notifications vues.
    pnvm: Option<u32>,
    init_complete: bool,
    /// Trames rendues sans être attendues.
    ignored: u32,
    /// La règle enfreinte, notée au moment du refus.
    refusal: Option<Refusal>,
    /// Les en-têtes des dernières trames lues, la plus ancienne d'abord.
    last: [Option<Head>; LAST_FRAMES],
}

/// Ce qu'une commande attend : sa séquence, son groupe, son numéro ; et
/// la longueur de la réponse quand elle est venue.
struct Pending {
    sequence: u16,
    command: Command,
    replied: Option<usize>,
}

impl Link {
    fn new(alive: &Alive) -> Self {
        let all = u32::MAX >> (32 - RX_BUFFERS);
        Self {
            read: alive.rx_read & (RX_QUEUE_SIZE - 1),
            free: RX_BUFFERS & (RX_QUEUE_SIZE - 1),
            owned: all & !alive.consumed,
            queued: 0,
            consumed: alive.consumed & all,
            next: 0,
            pnvm: None,
            init_complete: false,
            ignored: 0,
            refusal: None,
            last: [None; LAST_FRAMES],
        }
    }

    /// Note le refus `refusal` et rend l'erreur qui arrête tout.
    fn refuse(&mut self, refusal: Refusal) -> Result<(), Error> {
        self.refusal = Some(refusal);
        Err(Error::Firmware)
    }

    /// Garde l'en-tête `head`, le plus ancien sortant.
    fn remember(&mut self, head: Head) {
        self.last.rotate_left(1);
        if let Some(newest) = self.last.last_mut() {
            *newest = Some(head);
        }
    }

    /// Redonne les tampons rendus jusqu'à l'ALIVE.
    fn restock_consumed<C: Host + Dma>(
        &mut self,
        card: &mut C,
        layout: &Layout,
    ) -> Result<(), Error> {
        for index in 0..RX_BUFFERS {
            if self.consumed & 1 << index != 0 {
                self.give(card, layout, index.saturating_add(1))?;
            }
        }
        self.consumed = 0;
        Ok(())
    }

    /// Redonne le tampon `rbid` à la carte (`iwl_pcie_rxmq_restock`) ;
    /// l'indice d'écriture n'avance que par 8 (`iwl_pcie_rxq_inc_wr_ptr`).
    fn give<C: Host + Dma>(
        &mut self,
        card: &mut C,
        layout: &Layout,
        rbid: usize,
    ) -> Result<(), Error> {
        let bit = 1u32 << rbid.saturating_sub(1);
        let mut descriptor = [0u8; FREE_RBD_SIZE];
        let id = u16::try_from(rbid).map_err(|_| Error::Memory)?;
        descriptor
            .get_mut(..2)
            .ok_or(Error::Memory)?
            .copy_from_slice(&id.to_le_bytes());
        let page = boot::buffer_page(layout, rbid.saturating_sub(1))?;
        let address = boot::bus(card, boot::offset(page)?)?;
        descriptor
            .get_mut(8..)
            .ok_or(Error::Memory)?
            .copy_from_slice(&address.to_le_bytes());
        let at = boot::offset(FREE_RING_PAGE)?
            .checked_add(self.free.saturating_mul(FREE_RBD_SIZE))
            .ok_or(Error::Memory)?;
        boot::store(card, at, &descriptor)?;
        self.queued |= bit;
        self.free = self.free.saturating_add(1) & (RX_QUEUE_SIZE - 1);
        if self.free.is_multiple_of(8) {
            let write = u32::try_from(self.free).map_err(|_| Error::Memory)?;
            card.write32(RFH_Q0_FRBDCB_WIDX_TRG, write);
            self.owned |= self.queued;
            self.queued = 0;
        }
        Ok(())
    }

    /// Une faute dite par la carte, ou une carte partie.
    fn check_faults(&mut self, card: &mut impl Host) -> Result<(), Error> {
        let legacy = card.read32(CSR_INT);
        let msix = card.read32(CSR_MSIX_HW_INT_CAUSES_AD);
        if legacy == u32::MAX || msix == u32::MAX {
            return Err(Error::Absent);
        }
        if (legacy | msix) & (INT_BIT_SW_ERR | INT_BIT_HW_ERR) != 0 {
            return self.refuse(Refusal::Fault {
                int: legacy,
                msix,
                lmac: Err(Unread::NoAddress),
                umac: Err(Unread::NoAddress),
            });
        }
        Ok(())
    }

    /// Lit les tampons rendus, au plus un tour d'anneau : chacun est lu,
    /// noté s'il est attendu, puis redonné.
    fn pump<C: Host + Dma>(
        &mut self,
        card: &mut C,
        layout: &Layout,
        mut pending: Option<&mut Pending>,
        reply: &mut [u8],
    ) -> Result<(), Error> {
        self.check_faults(card)?;
        let [c0, c1] = boot::load::<2>(card, boot::offset(STATUS_PAGE)?)?;
        let closed = usize::from(u16::from_le_bytes([c0, c1])) & (RX_QUEUE_SIZE - 1);
        let mut seen = 0usize;
        while self.read != closed && seen < RX_QUEUE_SIZE {
            seen = seen.saturating_add(1);
            let raw = boot::rendered_raw(card, self.read)?;
            let refused = Refusal::Rbid {
                index: u8::try_from(self.read).unwrap_or(u8::MAX),
                closed: u8::try_from(closed).unwrap_or(u8::MAX),
                rbid: raw,
            };
            let rbid = usize::from(raw);
            if rbid == 0 || rbid > RX_BUFFERS {
                return self.refuse(refused);
            }
            let bit = 1u32 << rbid.saturating_sub(1);
            if self.owned & bit == 0 {
                // Un tampon que la carte n'a pas.
                return self.refuse(refused);
            }
            self.owned &= !bit;
            self.read = self.read.saturating_add(1) & (RX_QUEUE_SIZE - 1);
            self.handle(card, layout, rbid, pending.as_deref_mut(), reply)?;
            self.give(card, layout, rbid)?;
        }
        Ok(())
    }

    /// Une trame rendue dans le tampon `rbid`.
    fn handle<C: Host + Dma>(
        &mut self,
        card: &mut C,
        layout: &Layout,
        rbid: usize,
        pending: Option<&mut Pending>,
        reply: &mut [u8],
    ) -> Result<(), Error> {
        let buffer = boot::offset(boot::buffer_page(layout, rbid.saturating_sub(1))?)?;
        let head = boot::load::<{ hcmd::PACKET_HEAD }>(card, buffer)?;
        let [l0, l1, l2, l3, cmd, group, s0, s1] = head;
        let seen = Head {
            buffer: u8::try_from(rbid).unwrap_or(u8::MAX),
            len_n_flags: u32::from_le_bytes([l0, l1, l2, l3]),
            cmd,
            group,
            sequence: u16::from_le_bytes([s0, s1]),
        };
        self.remember(seen);
        let refused = |bound| Refusal::Frame { bound, head: seen };
        let header = match Header::parse(head) {
            Ok(header) => header,
            Err(hcmd::PacketError::Invalid) => {
                self.ignored = self.ignored.saturating_add(1);
                return Ok(());
            }
            Err(hcmd::PacketError::Length) => return self.refuse(refused(Bound::Short)),
        };
        if header.payload_len > PAGE.saturating_sub(hcmd::PACKET_HEAD) {
            return self.refuse(refused(Bound::PastBuffer));
        }
        let payload = buffer.checked_add(hcmd::PACKET_HEAD).ok_or(Error::Memory)?;
        if let Some(pending) = pending
            && pending.replied.is_none()
            && !header.unsolicited()
            && header.sequence == pending.sequence
            && header.cmd == pending.command.id
            && header.group == pending.command.group
        {
            let Some(slot) = reply.get_mut(..header.payload_len) else {
                return self.refuse(refused(Bound::PastReply));
            };
            if !card.load(payload, slot) {
                return Err(Error::Memory);
            }
            pending.replied = Some(header.payload_len);
            return Ok(());
        }
        match (header.group, header.cmd) {
            (LEGACY_GROUP | LONG_GROUP, INIT_COMPLETE_NOTIF) => self.init_complete = true,
            (REGULATORY_AND_NVM_GROUP, PNVM_INIT_COMPLETE_NTFY) => {
                if header.payload_len < 4 {
                    return self.refuse(refused(Bound::ShortPnvm));
                }
                self.pnvm = Some(u32::from_le_bytes(boot::load::<4>(card, payload)?));
            }
            _ => self.ignored = self.ignored.saturating_add(1),
        }
        Ok(())
    }

    /// Lit les tampons rendus jusqu'à ce que `done` soit vrai, `timeout_us`
    /// au plus.
    fn wait<C: Host + Dma>(
        &mut self,
        card: &mut C,
        layout: &Layout,
        timeout_us: u32,
        done: impl Fn(&Self) -> bool,
    ) -> Result<(), Error> {
        let mut waited = 0u32;
        loop {
            self.pump(card, layout, None, &mut [])?;
            if done(self) {
                return Ok(());
            }
            if waited >= timeout_us {
                return Err(Error::Timeout);
            }
            waited = waited.saturating_add(card.pause(ALIVE_STEP_US)?);
        }
    }

    /// Envoie `command` (`iwl_pcie_gen2_enqueue_hcmd`) et attend sa
    /// réponse, copiée dans `reply` ; rend sa longueur.
    fn command<C: Host + Dma>(
        &mut self,
        card: &mut C,
        layout: &Layout,
        command: Command,
        payload: &[u8],
        reply: &mut [u8],
    ) -> Result<usize, Error> {
        let index = self.next;
        let sequence = hcmd::sequence(CMD_QUEUE, u8::try_from(index).map_err(|_| Error::Memory)?);
        let length = u16::try_from(payload.len()).map_err(|_| Error::Memory)?;
        let total = HEADER_SIZE.saturating_add(payload.len());
        if total > PAGE {
            return Err(Error::Memory);
        }
        // La commande entière dans sa page, ses premiers octets aussi dans
        // le premier tampon de son TFD.
        let at = boot::offset(layout.command())?;
        let header = hcmd::header(command, sequence, length);
        boot::store(card, at, &header)?;
        boot::store(card, at.saturating_add(HEADER_SIZE), payload)?;
        // Le premier tampon, fait de la copie locale : jamais relu de la
        // page que la carte peut réécrire.
        let first = total.min(FIRST_TB_SIZE);
        let mut head = [0u8; FIRST_TB_SIZE];
        for (slot, byte) in head.iter_mut().zip(header.iter().chain(payload)) {
            *slot = *byte;
        }
        let head = head.get(..first).ok_or(Error::Memory)?;
        let slot = boot::offset(layout.first_tbs())?
            .checked_add(index.saturating_mul(FIRST_TB_SLOT))
            .ok_or(Error::Memory)?;
        boot::store(card, slot, head)?;
        let first_len = u16::try_from(first).map_err(|_| Error::Memory)?;
        let first_bus = boot::bus(card, slot)?;
        let tfd = if total > first {
            let rest = u16::try_from(total.saturating_sub(first)).map_err(|_| Error::Memory)?;
            hcmd::tfd(&[
                (first_bus, first_len),
                (boot::bus(card, at.saturating_add(first))?, rest),
            ])
        } else {
            hcmd::tfd(&[(first_bus, first_len)])
        }
        .ok_or(Error::Memory)?;
        let tfd_at = boot::offset(CMD_QUEUE_PAGE)?
            .checked_add(index.saturating_mul(TFD_SIZE))
            .ok_or(Error::Memory)?;
        boot::store(card, tfd_at, &tfd)?;
        self.next = index.saturating_add(1) % CMD_QUEUE_SIZE;
        let write = u32::try_from(self.next).map_err(|_| Error::Memory)?;
        card.write32(HBUS_TARG_WRPTR, write | u32::from(CMD_QUEUE) << 16);
        let mut pending = Pending {
            sequence,
            command,
            replied: None,
        };
        let mut waited = 0u32;
        loop {
            self.pump(card, layout, Some(&mut pending), reply)?;
            if let Some(length) = pending.replied {
                return Ok(length);
            }
            if waited >= COMMAND_TIMEOUT_US {
                return Err(Error::Timeout);
            }
            waited = waited.saturating_add(card.pause(ALIVE_STEP_US)?);
        }
    }
}
