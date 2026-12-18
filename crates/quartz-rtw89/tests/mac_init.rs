// SPDX-License-Identifier: BSD-3-Clause
// Essais du portage de rtw89_mac_init (mac.c), rtw89_pci_ops_mac_post_init_ax (pci.c) et de la coexistence de rtw8851b.c, contre une puce simulée.
// Copyright(c) 2019-2026 Realtek Corporation
//! Une puce simulée minimale : des registres de 32 bits dans une table,
//! les bits de « prêt » levés à la lecture, sauf celui qu'on bloque.

use std::collections::BTreeMap;

use quartz_rtw89::{Error, Host, mac_init};

/// Ce que rend un bloc CMAC sans horloge.
const DEAD: u32 = 0xDEAD_BEEF;

#[derive(Default)]
struct Sim {
    /// Registres, par adresse alignée sur 4.
    regs: BTreeMap<u32, u32>,
    /// Registre dont le bit de « prêt » ne vient jamais.
    stuck: Option<u32>,
    /// Plus de carte : tout à un.
    absent: bool,
    /// La zone CMAC rend `0xDEADBEEF` tant que ses horloges n'ont pas été
    /// toutes allumées.
    cmac_asleep: bool,
    /// Microsecondes attendues.
    waited: u64,
    /// Écritures de 32 bits, dans l'ordre.
    writes: Vec<(u32, u32)>,
}

impl Sim {
    fn new() -> Self {
        let mut sim = Self::default();
        // Pages publiques libres : le compte de hfc_pub_info_chk tombe juste.
        sim.regs.insert(0x8A9C, 448);
        // Arrêts DMA du PCIe, levés avant post_init.
        sim.regs.insert(0x1010, 0x001F_0F00);
        sim
    }

    fn stuck(register: u32) -> Self {
        let mut sim = Self::new();
        sim.stuck = Some(register);
        sim
    }

    fn reg(&self, register: u32) -> u32 {
        self.regs.get(&register).copied().unwrap_or(0)
    }

    /// Valeur lue du mot aligné `word`, avec les bits de « prêt ».
    fn value(&self, word: u32) -> u32 {
        if self.absent {
            return u32::MAX;
        }
        if self.cmac_asleep && (0xC000..=0xFFFF).contains(&word) {
            return DEAD;
        }
        let raw = self.reg(word);
        if self.stuck == Some(word) {
            return match word {
                // CLR ou RST qui ne retombe jamais.
                0xCE34 | 0xCE3C => raw | 0x0100 | 0x3,
                _ => raw,
            };
        }
        match word {
            0x8D00 | 0x9100 => raw | 0x3,
            0x9E10 => raw | 0x8000_0000,
            0xCE34 => raw & !0x0100,
            0xCE3C => raw & !0x3,
            0xDAF0 => raw | 0x2000_0000,
            _ => raw,
        }
    }

    fn lane(register: u32) -> usize {
        usize::try_from(register & 0x3).unwrap_or(0)
    }

    fn store(&mut self, word: u32, value: u32) {
        self.regs.insert(word, value);
    }
}

impl Host for Sim {
    fn read32(&mut self, offset: u32) -> u32 {
        self.value(offset & !0x3)
    }

    fn write32(&mut self, offset: u32, value: u32) {
        if offset == 0xC004 && value == u32::MAX {
            self.cmac_asleep = false;
        }
        self.writes.push((offset, value));
        self.store(offset & !0x3, value);
    }

    fn read8(&mut self, offset: u32) -> u8 {
        let bytes = self.value(offset & !0x3).to_le_bytes();
        bytes.get(Self::lane(offset)).copied().unwrap_or(0)
    }

    fn write8(&mut self, offset: u32, value: u8) {
        let word = offset & !0x3;
        let mut bytes = self.reg(word).to_le_bytes();
        if let Some(slot) = bytes.get_mut(Self::lane(offset)) {
            *slot = value;
        }
        self.store(word, u32::from_le_bytes(bytes));
    }

    fn read16(&mut self, offset: u32) -> u16 {
        let [b0, b1, b2, b3] = self.value(offset & !0x3).to_le_bytes();
        if offset & 0x2 == 0 {
            u16::from_le_bytes([b0, b1])
        } else {
            u16::from_le_bytes([b2, b3])
        }
    }

    fn write16(&mut self, offset: u32, value: u16) {
        let word = offset & !0x3;
        let [b0, b1, b2, b3] = self.reg(word).to_le_bytes();
        let [v0, v1] = value.to_le_bytes();
        let bytes = if offset & 0x2 == 0 {
            [v0, v1, b2, b3]
        } else {
            [b0, b1, v0, v1]
        };
        self.store(word, u32::from_le_bytes(bytes));
    }

    fn pause(&mut self, microseconds: u32) {
        self.waited = self.waited.saturating_add(u64::from(microseconds));
    }
}

#[test]
fn init_writes_the_scc_quotas() {
    let mut sim = Sim::new();
    assert_eq!(mac_init::init(&mut sim), Ok(()));
    for (register, value) in mac_init::WDE_QUOTAS_SCC
        .into_iter()
        .chain(mac_init::PLE_QUOTAS_SCC)
    {
        assert_eq!(sim.reg(register), value, "quota {register:#x}");
    }
    // Valeurs résolues à la main depuis wde_qt6, ple_qt18 et ple_qt58.
    assert_eq!(sim.reg(0x8C40), 0x01C0_01C0);
    assert_eq!(sim.reg(0x8C50), 0x0010_0010);
    assert_eq!(sim.reg(0x9040), 0x0093_0093);
    assert_eq!(sim.reg(0x9050), 0x009D_0011);
    assert_eq!(sim.reg(0x9058), 0x00E5_0059);
    assert_eq!(sim.reg(0x9068), 0x0018_0008);
    // WDE : pages de 64 o, 512 libres ; PLE : 128 o, début 4, 496 libres.
    assert_eq!(sim.reg(0x8C08), 0x0200_0000);
    assert_eq!(sim.reg(0x9008), 0x01F0_0401);
}

#[test]
fn init_sets_flow_control_and_releases_pcie_dma() {
    let mut sim = Sim::new();
    assert_eq!(mac_init::init(&mut sim), Ok(()));
    assert_eq!(sim.reg(0x8A10), 0x0157_0005);
    assert_eq!(sim.reg(0x8A34), 0x0158_0004);
    assert_eq!(sim.reg(0x8A04), 0x0028_0002);
    assert_eq!(sim.reg(0x8A94), 448);
    // HCI_FC_EN | HCI_FC_CH12_EN | WD_FULL_COND = 1, mode POH.
    assert_eq!(sim.reg(0x8A00), 0x19);
    assert_eq!(sim.reg(0x8400) & 0xFF7D_0000, 0xFF7D_0000);
    assert_eq!(sim.reg(0xC000), 0xF000_003F);
    assert_eq!(sim.reg(0x1010), 0);
    assert_eq!(sim.reg(0x8810) & 0x1, 0x1);
}

#[test]
fn rx_filter_switches_and_keeps_mpdu_max_len() {
    let mut sim = Sim::new();
    assert_eq!(mac_init::init(&mut sim), Ok(()));
    let normal = mac_init::DEFAULT_AX_RX_FLTR | 0x16 << 16;
    assert_eq!(sim.reg(0xCE20), normal);

    assert_eq!(mac_init::rx_filter(&mut sim, true), Ok(()));
    assert_eq!(sim.reg(0xCE20), 0x0316_4438);
    assert_eq!(mac_init::rx_filter(&mut sim, false), Ok(()));
    assert_eq!(sim.reg(0xCE20), normal);

    // Un autre MPDU_MAX_LEN reste tel quel.
    sim.store(0xCE20, 0x003F_0000);
    assert_eq!(mac_init::rx_filter(&mut sim, true), Ok(()));
    assert_eq!(sim.reg(0xCE20), mac_init::SCAN_AX_RX_FLTR | 0x003F_0000);
    assert_eq!(
        sim.reg(0xCE20) & mac_init::B_AX_RX_MPDU_MAX_LEN_MASK,
        0x003F_0000
    );
}

#[test]
fn every_wait_of_init_ends_in_timeout() {
    // WDE, PLE, ordonnanceur des stations, CAM d'adresses : 2 ms chacun.
    for register in [0x8D00, 0x9100, 0x9E10, 0xCE34] {
        let mut sim = Sim::stuck(register);
        assert_eq!(
            mac_init::init(&mut sim),
            Err(Error::Timeout),
            "{register:#x}"
        );
        assert!(sim.waited <= 2_100, "{register:#x} : {} µs", sim.waited);
    }
}

#[test]
fn bacam_reset_failure_is_only_a_warning() {
    let mut sim = Sim::stuck(0xCE3C);
    assert_eq!(mac_init::init(&mut sim), Ok(()));
    assert!(sim.waited <= 1_100);
}

#[test]
fn lte_wait_ends_in_timeout() {
    let mut sim = Sim::stuck(0xDAF0);
    assert_eq!(mac_init::init(&mut sim), Ok(()));
    sim.waited = 0;
    assert_eq!(mac_init::coex_wifi(&mut sim), Err(Error::Timeout));
    assert!(sim.waited <= 50_000);
}

#[test]
fn absent_card_is_reported() {
    let mut sim = Sim::new();
    sim.absent = true;
    assert_eq!(mac_init::init(&mut sim), Err(Error::Absent));
    assert_eq!(mac_init::rx_filter(&mut sim, true), Err(Error::Absent));
    assert_eq!(mac_init::ppdu_status(&mut sim), Err(Error::Absent));
    assert_eq!(mac_init::coex_wifi(&mut sim), Err(Error::Absent));
}

#[test]
fn stopped_cmac_is_refused() {
    let mut sim = Sim::new();
    assert_eq!(mac_init::ppdu_status(&mut sim), Err(Error::Corrupt));
}

#[test]
fn ppdu_status_goes_to_the_host() {
    let mut sim = Sim::new();
    assert_eq!(mac_init::init(&mut sim), Ok(()));
    assert_eq!(mac_init::ppdu_status(&mut sim), Ok(()));
    assert_eq!(sim.reg(0xCE40), 0x2B);
    assert_eq!(sim.reg(0x9C18) & 0x3, 0x1);
}

#[test]
fn sleeping_cmac_is_woken_on_read() {
    let mut sim = Sim::new();
    assert_eq!(mac_init::init(&mut sim), Ok(()));
    sim.cmac_asleep = true;
    assert_eq!(mac_init::ppdu_status(&mut sim), Ok(()));
    assert!(sim.writes.contains(&(0xC004, u32::MAX)));
}

#[test]
fn coex_gives_the_antenna_to_wifi() {
    let mut sim = Sim::new();
    assert_eq!(mac_init::init(&mut sim), Ok(()));
    sim.writes.clear();
    assert_eq!(mac_init::coex_wifi(&mut sim), Ok(()));
    let gnt = sim
        .writes
        .windows(2)
        .any(|pair| pair == [(0xDAF4, mac_init::GNT_WL_ONLY), (0xDAF0, 0xC00F_0038)]);
    assert!(gnt, "GNT_WL non écrit");
    assert_eq!(mac_init::GNT_WL_ONLY, 0x7700_7700);
    assert_eq!(sim.reg(0x70) >> 24 & 0x4, 0x4);
    assert_eq!(sim.reg(0xC67C) & 0xFFFF, 0x0111);
    assert_eq!(sim.reg(0xDA2C), 0xF0FF_FFFF);
}
