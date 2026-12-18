//! Le téléchargement du micrologiciel : files de la MAC, anneaux PCIe,
//! paquets sur l'anneau des commandes, attente du micrologiciel prêt.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

mod sim;

use quartz_rtw89::firmware::{Image, PART_SIZE};
use quartz_rtw89::{Error, fwdl, mac, pci};
use sim::{CH12_DESA, CH12_IDX, DMA_ADDRESS, Sim};

/// Un micrologiciel au format d'en-tête 0 : sections des tailles données,
/// en-tête dynamique de 64 octets, octets qui disent leur position.
fn firmware(lens: &[usize]) -> Vec<u8> {
    let base = 32 + 16 * lens.len();
    let mut words = [0u32; 8];
    words[1] = 0x0529_1D00;
    words[3] = ((base + 64) as u32) << 16;
    words[6] = (lens.len() as u32) << 8;
    words[7] = 1 << 16 | 0x07E4;
    let mut bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    for (index, len) in lens.iter().enumerate() {
        for word in [0x1897_0000 + index as u32, *len as u32 | 2 << 24, 0, 0] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&64u32.to_le_bytes());
    bytes.resize(base + 64, 0xD0);
    for (index, len) in lens.iter().enumerate() {
        bytes.extend((0..*len).map(|at| (at / 7) as u8 ^ index as u8));
    }
    bytes
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

#[test]
fn the_firmware_reaches_the_chip_whole_and_in_order() {
    let bytes = firmware(&[3 * PART_SIZE + 5, 100, PART_SIZE]);
    let image = Image::parse(&bytes).unwrap();
    let mut sim = Sim::new();
    assert_eq!(fwdl::boot(&mut sim, &image).map(drop), Ok(()));
    assert_eq!(sim.cpu_starts, 1);
    // En-tête : WD sans FW_DL, en-tête H2C (MAC, FWDL, FWHDR_DL), puis
    // l'en-tête du micrologiciel sans sa partie dynamique.
    let header = &sim.packets[0];
    assert!(!header.fwdl());
    assert_eq!(word(&header.wd, 0), 0x000C_0000);
    assert_eq!(word(&header.wd, 8), 8 + 80);
    assert_eq!(word(&header.payload, 0), 0x0000_000D);
    assert_eq!(word(&header.payload, 4), 8 + 80);
    assert_eq!(&header.payload[8..], &bytes[..80]);
    // Sections : morceaux de PART_SIZE au plus, recollés à l'identique.
    let mut sent = Vec::new();
    for packet in &sim.packets[1..] {
        assert!(packet.fwdl());
        assert_eq!(word(&packet.wd, 0), 0x001C_0000);
        assert!(packet.payload.len() <= PART_SIZE);
        sent.extend_from_slice(&packet.payload);
    }
    let expected: Vec<u8> = image
        .sections()
        .iter()
        .flat_map(|section| image.data(section).to_vec())
        .collect();
    assert_eq!(sent, expected);
    assert_eq!(sim.packets.len(), 1 + 4 + 1 + 1);
    // Rien n'est laissé en vol : l'index matériel a rejoint l'hôte.
    let index = sim.reg(CH12_IDX);
    assert_eq!(index & 0xFFFF, (index >> 16) & 0xFFF);
}

#[test]
fn buffers_are_never_rewritten_before_the_chip_reads_them() {
    // La puce ne lit un descripteur qu'une lecture de l'index sur deux : un
    // tampon réécrit trop tôt donnerait d'autres octets.
    let bytes = firmware(&[150 * PART_SIZE + 1]);
    let image = Image::parse(&bytes).unwrap();
    let mut sim = Sim::new();
    sim.lazy = true;
    assert_eq!(fwdl::boot(&mut sim, &image).map(drop), Ok(()));
    let sent: Vec<u8> = sim.packets[1..]
        .iter()
        .flat_map(|packet| packet.payload.clone())
        .collect();
    assert_eq!(sent, image.data(&image.sections()[0]));
}

#[test]
fn a_refused_firmware_is_reported_after_five_tries() {
    let bytes = firmware(&[300]);
    let image = Image::parse(&bytes).unwrap();
    let mut sim = Sim::new();
    sim.fw_status = 2;
    assert_eq!(
        fwdl::boot(&mut sim, &image).map(drop),
        Err(Error::Rejected(2))
    );
    assert_eq!(sim.cpu_starts, 5);
}

#[test]
fn a_silent_processor_is_a_bounded_timeout() {
    let bytes = firmware(&[300]);
    let image = Image::parse(&bytes).unwrap();
    let mut sim = Sim::new();
    sim.h2c_silent = true;
    assert_eq!(fwdl::boot(&mut sim, &image).map(drop), Err(Error::Timeout));
    assert!(sim.packets.is_empty());
    assert!(sim.waited <= 5 * 500_000, "{} µs", sim.waited);
}

#[test]
fn the_rings_are_set_like_linux() {
    let mut sim = Sim::new();
    assert_eq!(pci::pre_init(&mut sim), Ok(()));
    // CH12 : 256 descripteurs, sa part de la mémoire des descripteurs,
    // son anneau dans la mémoire DMA.
    assert_eq!(sim.reg(0x1038) & 0xFFFF, 256);
    assert_eq!(sim.reg(0x1228), 0x0001_041C);
    let ch12 = u64::from(sim.reg(CH12_DESA)) | u64::from(sim.reg(CH12_DESA + 4)) << 32;
    assert!((DMA_ADDRESS..DMA_ADDRESS + 0x80000).contains(&ch12));
    // Réception : chaque descripteur désigne un tampon de 11 498 octets,
    // distinct, dans la mémoire DMA.
    for (num, desa) in [(0x1020, 0x1100), (0x1022, 0x1108)] {
        let count = (sim.reg(num & !3) >> ((num & 2) * 8) & 0xFFFF) as usize;
        assert!(count >= 8, "{count} descripteurs");
        let base = u64::from(sim.reg(desa));
        let ring = sim.dma(base, count * 8).to_vec();
        let mut buffers = Vec::new();
        for bd in ring.chunks(8) {
            assert_eq!(u16::from_le_bytes([bd[0], bd[1]]), 11_498);
            assert_eq!(u16::from_le_bytes([bd[2], bd[3]]), 0);
            let at = u64::from(word(bd, 4));
            assert!(at >= DMA_ADDRESS && at + 11_498 <= DMA_ADDRESS + 0x80000);
            buffers.push(at);
        }
        buffers.sort_unstable();
        assert!(buffers.windows(2).all(|pair| pair[1] - pair[0] >= 11_498));
    }
    // PHY PCIe : délai de la DPHY et AUTOK, page 0.
    assert_eq!(sim.mdio[&(0, 0x1B)] & 0xF000, 0x1000);
    assert_eq!(sim.mdio[&(0, 0x1D)] & 0x000C, 0x000C);
    // Seul CH12 est relâché, entrées-sorties et DMA en marche.
    // STOP_WPDMA et ACH0-3, CH8, CH9 arrêtés ; CH12 et PCIEIO relâchés.
    assert_eq!(sim.reg(0x1010) & 0x001F_0F00, 0x000B_0F00);
    assert_eq!(sim.reg(0x1000) & 0x2800, 0x2800);
}

#[test]
fn memory_the_card_cannot_reach_is_refused() {
    let mut sim = Sim::new();
    sim.address = 0xFFFF_0000;
    assert_eq!(pci::pre_init(&mut sim), Err(Error::Unsupported));
    let mut small = Sim::new();
    small.memory.truncate(0x1000);
    assert_eq!(pci::pre_init(&mut small), Err(Error::Unsupported));
    assert!(small.writes.is_empty() && sim.writes.is_empty());
}

#[test]
fn the_mac_queues_get_the_download_quotas() {
    let mut sim = Sim::new();
    assert_eq!(mac::pre_init(&mut sim), Ok(()));
    assert_eq!(sim.reg(0x8380) & 3, 3);
    assert_eq!(sim.reg(0x8400) & 0x6484_0000, 0x6484_0000);
    assert_eq!(sim.reg(0x8C44), 0x30);
    assert_eq!(sim.reg(0x9048), 0x0010_0010);
    assert_eq!(sim.reg(0x904C), 0x0030_0030);
    assert_eq!(sim.reg(0x9008) & 0x1FFF_3F03, 0x0040_0801);
    assert_eq!(sim.reg(0x8A04), 0x0028_0000);
    assert_eq!(sim.reg(0x8A00) & 0x9, 0x8);
}

#[test]
fn queues_that_never_get_ready_are_a_timeout() {
    let mut sim = Sim::new();
    sim.regs.insert(0x9100, 1);
    assert_eq!(mac::pre_init(&mut sim), Err(Error::Timeout));
}

#[test]
fn the_dma_is_stopped_before_the_chip_is_switched_off() {
    let mut sim = Sim::new();
    pci::pre_init(&mut sim).unwrap();
    assert_eq!(pci::deinit(&mut sim), Ok(()));
    assert_eq!(sim.reg(0x1010) & 0x0010_0000, 0x0010_0000);
    assert_eq!(sim.reg(0x1000) & 0x2800, 0);
    assert_eq!(sim.reg(0x74) & 0x20, 0);
}
