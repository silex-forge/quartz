// SPDX-License-Identifier: BSD-3-Clause
//! L'identification de la carte sur l'hôte, contre une carte simulée qui
//! répond aux registres CSR et au bus périphérique comme le décrit
//! `iwlwifi` (`iwl_pcie_prepare_card_hw`, `iwl_pcie_activate_nic`,
//! `_iwl_trans_pcie_grab_nic_access`, `get_crf_id`, `map_crf_id`).
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use std::collections::HashMap;

use quartz_essai::campaign;
use quartz_iwlwifi::csr::{
    CSR_DBG_LINK_PWR_MGMT_REG, CSR_GP_CNTRL, CSR_HW_IF_CONFIG_REG, CSR_HW_REV, CSR_HW_RF_ID,
    CSR_MBOX_SET_REG, CSR_RESET, GP_CNTRL_GOING_TO_SLEEP, GP_CNTRL_INIT_DONE,
    GP_CNTRL_MAC_ACCESS_REQ, GP_CNTRL_MAC_CLOCK_READY, HBUS_TARG_PRPH_RADDR, HBUS_TARG_PRPH_RDAT,
    HBUS_TARG_PRPH_WADDR, HBUS_TARG_PRPH_WDAT, HW_IF_CONFIG_PCI_OWN_SET, HW_IF_CONFIG_WAKE_ME,
    HW_IF_CONFIG_WAKE_ME_PCIE_OWNER_EN, LINK_PWR_MGMT_DISABLED, MBOX_SET_OS_ALIVE,
    RESET_MASTER_DISABLED, RESET_STOP_MASTER, RESET_SW_RESET,
};
use quartz_iwlwifi::ident::{self, Identity};
use quartz_iwlwifi::{Error, Host};
use quartz_wire::delay::{self, Clock, SPIN_MAX_NS};

/// `CSR_HW_REV` d'une MAC « ma » au pas B : type 0x44 aux bits 4 à 15,
/// pas 1 aux bits 0 à 3.
const MA_B0: u32 = 0x44 << 4 | 1;
/// `CSR_HW_RF_ID` d'une radio « gf » au pas A : type 0x10D aux bits 12 à
/// 23, pas 0 aux bits 8 à 11.
const GF_A0: u32 = 0x10D << 12;
/// `SD_REG_VER_GEN2`, `CNVI_AUX_MISC_CHIP`, et ces deux-là côté UMAC.
const SD_REG_VER_GEN2: u32 = 0x00A2_B800;
const CNVI_AUX_MISC_CHIP: u32 = 0x00A2_00B0;
const UMAC: u32 = 0x30_0000;
const WFPM_CTRL_REG: u32 = 0x00A0_3030 + UMAC;
const WFPM_OTP_CFG1_ADDR: u32 = 0x00A0_3098 + UMAC;

/// L'horloge de Basalte vue du pilote : `spin_delay` refuse au-delà de
/// 2 ms sans attendre, un sommeil finit au top suivant de l'horloge à
/// 1 000 Hz. La carte reçoit le temps que [`delay::pause`] attend
/// réellement, pas celui que l'identification demande.
#[derive(Default)]
struct Basalte {
    /// Temps écoulé, en ns.
    now: u64,
    /// Temps passé en attente active, en ns.
    spun: u64,
    /// L'horloge refuse tout.
    broken: bool,
}

impl Clock for Basalte {
    type Error = ();
    fn now(&mut self) -> Result<u64, ()> {
        if self.broken { Err(()) } else { Ok(self.now) }
    }
    fn spin(&mut self, ns: u64) -> Result<(), ()> {
        if self.broken || ns > SPIN_MAX_NS {
            return Err(());
        }
        self.now += ns;
        self.spun += ns;
        Ok(())
    }
    fn sleep_until(&mut self, deadline: u64) -> Result<(), ()> {
        self.now = self.now.max(deadline.div_ceil(1_000_000) * 1_000_000);
        Ok(())
    }
}

/// Une carte simulée : registres CSR, bus périphérique, horloge.
struct Card {
    csr: HashMap<u32, u32>,
    prph: HashMap<u32, u32>,
    time: Basalte,
    /// Toutes les écritures de registres CSR, même sans carte, dans
    /// l'ordre.
    csr_writes: Vec<(u32, u32)>,
    /// Écritures de `CSR_HW_IF_CONFIG_REG` avant que la carte prenne
    /// `PCI_OWN_SET` (`None` : jamais).
    owned_after: Option<u32>,
    owner_writes: u32,
    /// La carte donne l'horloge à `INIT_DONE`, l'accès à `MAC_ACCESS_REQ`.
    clock: bool,
    access: bool,
    /// Adresse du bus périphérique demandée par la dernière écriture.
    raddr: u32,
    waddr: u32,
    /// Écritures sur le bus périphérique, dans l'ordre.
    prph_writes: Vec<(u32, u32)>,
    /// Lectures du bus périphérique faites sans l'accès à la MAC.
    prph_without_access: u32,
    /// Registres tout à un : la carte n'est plus là.
    gone: bool,
    /// Le système refuse toute attente d'au moins cette durée, en µs.
    refused_from: Option<u32>,
}

impl Card {
    fn ax211() -> Self {
        let mut csr = HashMap::new();
        csr.insert(CSR_HW_REV, MA_B0);
        csr.insert(CSR_HW_RF_ID, GF_A0);
        let mut prph = HashMap::new();
        prph.insert(SD_REG_VER_GEN2, 0x0041_0410);
        prph.insert(CNVI_AUX_MISC_CHIP, 0x0000_0910);
        prph.insert(WFPM_CTRL_REG, 0x0000_0001);
        prph.insert(WFPM_OTP_CFG1_ADDR, 0);
        Self {
            csr,
            prph,
            time: Basalte::default(),
            csr_writes: Vec::new(),
            owned_after: Some(0),
            owner_writes: 0,
            clock: true,
            access: true,
            raddr: 0,
            waddr: 0,
            prph_writes: Vec::new(),
            prph_without_access: 0,
            gone: false,
            refused_from: None,
        }
    }

    fn reg(&self, offset: u32) -> u32 {
        self.csr.get(&offset).copied().unwrap_or(0)
    }

    /// Temps écoulé, en µs.
    fn now(&self) -> u64 {
        self.time.now / 1000
    }

    fn wrote(&self, offset: u32, bits: u32) -> bool {
        self.csr_writes
            .iter()
            .any(|(at, value)| *at == offset && value & bits == bits)
    }

    fn awake(&self) -> bool {
        self.reg(CSR_GP_CNTRL) & GP_CNTRL_MAC_ACCESS_REQ != 0 && self.access
    }
}

impl Host for Card {
    fn read32(&mut self, offset: u32) -> u32 {
        if self.gone {
            return u32::MAX;
        }
        match offset {
            HBUS_TARG_PRPH_RDAT => {
                if !self.awake() {
                    self.prph_without_access += 1;
                }
                self.prph.get(&self.raddr).copied().unwrap_or(0)
            }
            CSR_RESET => {
                let value = self.reg(CSR_RESET);
                if value & RESET_STOP_MASTER == 0 {
                    value
                } else {
                    value | RESET_MASTER_DISABLED
                }
            }
            CSR_GP_CNTRL => {
                let mut value = self.reg(CSR_GP_CNTRL);
                if value & GP_CNTRL_INIT_DONE != 0 && self.clock {
                    value |= GP_CNTRL_MAC_CLOCK_READY;
                }
                if value & GP_CNTRL_MAC_ACCESS_REQ != 0 && !self.access {
                    // Ni prête ni éveillée : l'accès ne vient pas.
                    value = value & !GP_CNTRL_MAC_CLOCK_READY | GP_CNTRL_GOING_TO_SLEEP;
                }
                value
            }
            _ => self.reg(offset),
        }
    }

    fn write32(&mut self, offset: u32, value: u32) {
        if !matches!(
            offset,
            HBUS_TARG_PRPH_RADDR | HBUS_TARG_PRPH_WADDR | HBUS_TARG_PRPH_WDAT
        ) {
            self.csr_writes.push((offset, value));
        }
        if self.gone {
            return;
        }
        match offset {
            HBUS_TARG_PRPH_RADDR => self.raddr = value & 0x00FF_FFFF,
            HBUS_TARG_PRPH_WADDR => self.waddr = value & 0x00FF_FFFF,
            HBUS_TARG_PRPH_WDAT => {
                self.prph_writes.push((self.waddr, value));
                self.prph.insert(self.waddr, value);
            }
            CSR_HW_IF_CONFIG_REG => {
                let mut value = value;
                if value & HW_IF_CONFIG_PCI_OWN_SET != 0 {
                    self.owner_writes += 1;
                    let owned = self.owned_after.is_some_and(|n| self.owner_writes > n);
                    if !owned {
                        value &= !HW_IF_CONFIG_PCI_OWN_SET;
                    }
                }
                self.csr.insert(offset, value);
            }
            _ => {
                self.csr.insert(offset, value);
            }
        }
    }

    fn pause(&mut self, microseconds: u32) -> Result<u32, Error> {
        if self.refused_from.is_some_and(|from| microseconds >= from) {
            return Err(Error::Clock);
        }
        let waited = delay::pause(&mut self.time, u64::from(microseconds) * 1000)
            .map_err(|_| Error::Clock)?;
        Ok(u32::try_from(waited / 1000).unwrap())
    }
}

#[test]
fn the_ax211_is_identified_and_named_like_linux() {
    let mut card = Card::ax211();
    let identity = ident::identify(&mut card).unwrap();
    assert_eq!(identity.hw_rev, MA_B0);
    assert_eq!(identity.hw_rf_id, GF_A0);
    assert_eq!(identity.mac_type(), 0x44);
    assert_eq!(identity.mac_step(), 1);
    assert_eq!(identity.rf_type(), 0x10D);
    assert_eq!(identity.rf_step(), 0);
    assert!(!identity.cdb());
    assert_eq!(identity.crf_id, 0x0041_0410);
    assert_eq!(identity.cnv_id, 0x0000_0910);
    assert_eq!(identity.firmware(), Ok("iwlwifi-ma-b0-gf-a0"));
}

#[test]
fn identification_takes_the_card_then_gives_mac_access_back() {
    let mut card = Card::ax211();
    ident::identify(&mut card).unwrap();
    // Prise à la plateforme (`PCI_OWN_SET`), système présent.
    assert_ne!(card.reg(CSR_HW_IF_CONFIG_REG) & HW_IF_CONFIG_PCI_OWN_SET, 0);
    assert_ne!(card.reg(CSR_MBOX_SET_REG) & MBOX_SET_OS_ALIVE, 0);
    // MAC éveillée (`INIT_DONE`), accès rendu (`MAC_ACCESS_REQ` à zéro).
    assert_ne!(card.reg(CSR_GP_CNTRL) & GP_CNTRL_INIT_DONE, 0);
    assert_eq!(card.reg(CSR_GP_CNTRL) & GP_CNTRL_MAC_ACCESS_REQ, 0);
    // Le seul registre périphérique écrit : la MAC propriétaire du bus
    // auxiliaire, par-dessus ce qui y était.
    assert_eq!(card.prph_writes, [(WFPM_CTRL_REG, 0x8000_0001)]);
    // Aucune lecture du bus périphérique sans l'accès à la MAC.
    assert_eq!(card.prph_without_access, 0);
}

#[test]
fn a_card_that_is_not_there_is_absent() {
    let mut card = Card::ax211();
    card.gone = true;
    assert_eq!(ident::identify(&mut card), Err(Error::Absent));
    assert_eq!(card.now(), 0, "aucune attente pour une carte absente");
    assert!(card.csr_writes.is_empty(), "{:x?}", card.csr_writes);
    assert!(card.prph_writes.is_empty());
}

#[test]
fn a_card_taken_late_is_waited_for_with_wake_me() {
    let mut card = Card::ax211();
    card.owned_after = Some(40);
    assert!(ident::identify(&mut card).is_ok());
    assert_ne!(card.reg(CSR_HW_IF_CONFIG_REG) & HW_IF_CONFIG_WAKE_ME, 0);
    assert_ne!(card.reg(CSR_DBG_LINK_PWR_MGMT_REG) & 0x8000_0000, 0);
}

#[test]
fn a_card_never_taken_times_out_in_bounded_time() {
    let mut card = Card::ax211();
    card.owned_after = None;
    assert_eq!(ident::identify(&mut card), Err(Error::Timeout));
    // Linux : 1 ms, puis dix fois 150 ms d'essais et 25 ms de repos, le
    // temps réellement attendu : 1,751 s au moins (les repos de 25 ms
    // comptent : `spin_delay` les refusait), 2,13 s au plus.
    assert!(card.now() >= 1_751_000, "{} µs", card.now());
    assert!(card.now() <= 2_130_000, "{} µs", card.now());
    // Le cœur n'est pas occupé tout ce temps : seules les prises de 50 µs
    // tournent, les pas et les repos dorment.
    assert!(
        card.time.spun <= 100_000_000,
        "{} ns actifs",
        card.time.spun
    );
    // Jamais prise : la carte est rendue quand même (relecture du
    // correctif) : `LINK_PWR_MGMT_DISABLED`, levé pour la réveiller, est
    // retiré, la carte remise à zéro, la MAC à D0U.
    assert!(card.wrote(CSR_RESET, RESET_SW_RESET));
    assert_eq!(
        card.reg(CSR_DBG_LINK_PWR_MGMT_REG) & LINK_PWR_MGMT_DISABLED,
        0
    );
    assert_eq!(card.reg(CSR_GP_CNTRL) & GP_CNTRL_INIT_DONE, 0);
}

#[test]
fn a_refused_wait_stops_identification_instead_of_timing_out_early() {
    for setup in [
        (|card: &mut Card| card.owned_after = None) as fn(&mut Card),
        |card| card.clock = false,
        |card| card.access = false,
    ] {
        let mut card = Card::ax211();
        setup(&mut card);
        card.time.broken = true;
        assert_eq!(ident::identify(&mut card), Err(Error::Clock));
        assert_eq!(card.prph_without_access, 0);
    }
    // Le seul repos de 25 ms refusé : l'identification s'arrête au premier,
    // sans enchaîner les dix essais.
    let mut card = Card::ax211();
    card.owned_after = None;
    card.refused_from = Some(25_000);
    assert_eq!(ident::identify(&mut card), Err(Error::Clock));
    assert!(card.now() < 200_000, "{} µs", card.now());
}

#[test]
fn leaving_gives_the_card_back_like_linux() {
    let mut card = Card::ax211();
    ident::identify(&mut card).unwrap();
    let before = card.now();
    card.csr_writes.clear();
    ident::leave(&mut card).unwrap();
    // `iwl_pcie_gen2_apm_stop(trans, true)` : le moteur de gestion est
    // prévenu (gestion d'énergie du lien coupée le temps de lever
    // WAKE_ME), la maîtrise du bus est arrêtée, la carte remise à zéro,
    // la MAC rendue à D0U.
    let config = card.reg(CSR_HW_IF_CONFIG_REG);
    assert_eq!(
        config & (HW_IF_CONFIG_WAKE_ME | HW_IF_CONFIG_WAKE_ME_PCIE_OWNER_EN),
        HW_IF_CONFIG_WAKE_ME | HW_IF_CONFIG_WAKE_ME_PCIE_OWNER_EN
    );
    assert_eq!(
        card.reg(CSR_DBG_LINK_PWR_MGMT_REG) & LINK_PWR_MGMT_DISABLED,
        0
    );
    assert_eq!(card.reg(CSR_GP_CNTRL) & GP_CNTRL_INIT_DONE, 0);
    let at = |offset: u32, bits: u32, set: bool| {
        card.csr_writes
            .iter()
            .position(|(o, v)| *o == offset && (v & bits == bits) == set)
            .unwrap()
    };
    let link_off = at(CSR_DBG_LINK_PWR_MGMT_REG, LINK_PWR_MGMT_DISABLED, true);
    let wake = at(
        CSR_HW_IF_CONFIG_REG,
        HW_IF_CONFIG_WAKE_ME_PCIE_OWNER_EN,
        true,
    );
    let link_on = at(CSR_DBG_LINK_PWR_MGMT_REG, LINK_PWR_MGMT_DISABLED, false);
    let master = at(CSR_RESET, RESET_STOP_MASTER, true);
    let reset = at(CSR_RESET, RESET_SW_RESET, true);
    let d0u = at(CSR_GP_CNTRL, GP_CNTRL_INIT_DONE, false);
    assert!(link_off < wake && wake < link_on && link_on < master);
    assert!(master < reset && reset < d0u, "{:x?}", card.csr_writes);
    // 1 ms, 5 ms, puis 5 ms après la remise à zéro.
    assert!(card.now() - before >= 11_000, "{} µs", card.now() - before);
    // Rien d'écrit sur le bus périphérique en partant.
    assert_eq!(card.prph_writes, [(WFPM_CTRL_REG, 0x8000_0001)]);
}

#[test]
fn a_failed_identification_gives_the_taken_card_back() {
    for setup in [
        (|card: &mut Card| card.clock = false) as fn(&mut Card),
        |card| card.access = false,
        |card| {
            card.csr.insert(CSR_HW_RF_ID, 0);
            card.prph.insert(SD_REG_VER_GEN2, 0x0000_0123);
        },
    ] {
        let mut card = Card::ax211();
        setup(&mut card);
        assert!(ident::identify(&mut card).is_err());
        assert!(card.wrote(CSR_RESET, RESET_SW_RESET));
        assert_eq!(card.reg(CSR_GP_CNTRL) & GP_CNTRL_INIT_DONE, 0);
        assert_eq!(card.reg(CSR_GP_CNTRL) & GP_CNTRL_MAC_ACCESS_REQ, 0);
    }
}

#[test]
fn a_clock_that_never_comes_times_out_after_25_ms() {
    let mut card = Card::ax211();
    card.clock = false;
    assert_eq!(ident::identify(&mut card), Err(Error::Timeout));
    // 25 ms d'attente de l'horloge, puis la carte rendue (11 ms).
    assert!(
        card.now() >= 25_000 && card.now() < 40_000,
        "{} µs",
        card.now()
    );
    assert_eq!(card.prph_without_access, 0);
    assert!(card.prph_writes.is_empty());
}

#[test]
fn mac_access_refused_times_out_and_is_asked_no_more() {
    let mut card = Card::ax211();
    card.access = false;
    assert_eq!(ident::identify(&mut card), Err(Error::Timeout));
    assert_eq!(card.reg(CSR_GP_CNTRL) & GP_CNTRL_MAC_ACCESS_REQ, 0);
    assert_eq!(card.prph_without_access, 0);
    assert!(card.prph_writes.is_empty());
}

#[test]
fn a_blank_rf_id_is_mapped_from_the_crf_id() {
    let mut card = Card::ax211();
    card.csr.insert(CSR_HW_RF_ID, 0);
    // CRF « gf » (0x410), pas 2 aux bits 24 à 27, sans esclave.
    card.prph.insert(SD_REG_VER_GEN2, 0x0200_0410);
    let identity = ident::identify(&mut card).unwrap();
    assert_eq!(identity.rf_type(), 0x10D);
    assert_eq!(identity.rf_step(), 2);
    assert!(!identity.cdb());
    // Esclave, ou CDB dit par le WFPM : CDB.
    let mut card = Card::ax211();
    card.csr.insert(CSR_HW_RF_ID, 0);
    card.prph.insert(SD_REG_VER_GEN2, 0x0008_0410);
    assert!(ident::identify(&mut card).unwrap().cdb());
    let mut card = Card::ax211();
    card.csr.insert(CSR_HW_RF_ID, 0);
    card.prph.insert(WFPM_OTP_CFG1_ADDR, 0x10);
    assert!(ident::identify(&mut card).unwrap().cdb());
    // CRF inconnu : refusé.
    let mut card = Card::ax211();
    card.csr.insert(CSR_HW_RF_ID, 0);
    card.prph.insert(SD_REG_VER_GEN2, 0x0000_0123);
    assert_eq!(ident::identify(&mut card), Err(Error::Unsupported));
}

#[test]
fn only_the_ma_b0_gf_a0_pair_has_a_firmware() {
    let named = |hw_rev: u32, hw_rf_id: u32| {
        Identity {
            hw_rev,
            hw_rf_id,
            crf_id: 0,
            cnv_id: 0,
            wfpm_id: 0,
        }
        .firmware()
    };
    assert_eq!(named(MA_B0, GF_A0), Ok("iwlwifi-ma-b0-gf-a0"));
    // Linux nomme « ma-a0 », « gf4 », « so-a0 », « ma-b0-hr-b0 » : ce
    // pilote ne sert aucune autre paire que la sienne.
    for (hw_rev, hw_rf_id) in [
        (0x44 << 4, GF_A0),
        (MA_B0, GF_A0 | 1 << 28),
        (0x37 << 4, GF_A0),
        (MA_B0, 0x10A << 12 | 1 << 8),
        (MA_B0, 0),
        (u32::MAX, u32::MAX),
    ] {
        assert_eq!(
            named(hw_rev, hw_rf_id),
            Err(Error::Unsupported),
            "{hw_rev:#x} {hw_rf_id:#x}"
        );
    }
    // Le pas de la radio « gf » est toujours « a0 » pour Linux.
    assert_eq!(named(MA_B0, GF_A0 | 3 << 8), Ok("iwlwifi-ma-b0-gf-a0"));
}

#[test]
fn fuzz_hostile_registers_never_panic_and_never_wait_forever() {
    // Une carte dont chaque registre est tiré au hasard, et qui peut
    // disparaître à tout moment : l'identification finit, en 2,2 s au
    // plus (prise, horloge, accès).
    struct Hostile<'a> {
        rng: &'a mut quartz_essai::XorShift,
        now: u64,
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
    campaign("iwl-ident", |rng| {
        let mut card = Hostile { rng, now: 0 };
        if let Ok(identity) = ident::identify(&mut card) {
            let _ = identity.firmware();
        }
        assert!(card.now <= 2_200_000, "{} µs", card.now);
    });
}

#[test]
fn mac_and_radio_types_read_only_the_bits_linux_reads() {
    // `CSR_HW_REV_TYPE_MSK` = 0x000FFF0, `CSR_HW_RFID_TYPE` = 0x0FFF000 :
    // les bits au-dessus ne changent ni le type ni le micrologiciel.
    let identity = Identity {
        hw_rev: MA_B0 | 0xFFFF_0000,
        hw_rf_id: GF_A0 | 0x0F00_0000,
        crf_id: 0,
        cnv_id: 0,
        wfpm_id: 0,
    };
    assert_eq!(identity.mac_type(), 0x44);
    assert_eq!(identity.rf_type(), 0x10D);
    assert_eq!(identity.firmware(), Ok("iwlwifi-ma-b0-gf-a0"));
    // Un identifiant de radio dont seuls les bits 24 à 27 sont levés est
    // vierge pour Linux : le CRF le dit.
    let mut card = Card::ax211();
    card.csr.insert(CSR_HW_RF_ID, 0x0F00_0000);
    assert_eq!(ident::identify(&mut card).unwrap().rf_type(), 0x10D);
}
