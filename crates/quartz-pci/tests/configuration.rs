//! Analyse de l'espace de configuration d'une fonction PCI.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

mod commun;

use commun::Sim;
use quartz_pci::{
    Address, Bar, BarKind, ConfigAccess, Ecam, Error, Kind, Location, bars, capabilities, header,
    inspect, msi, msix,
};

// --- En-tête -----------------------------------------------------------

#[test]
fn absent_function_is_reported_after_one_read() {
    let mut sim = Sim::absent();
    assert_eq!(header(&mut sim).unwrap_err(), Error::Absent);
    assert_eq!(sim.reads, 1);
    assert_eq!(inspect(&mut sim).unwrap_err(), Error::Absent);
    assert!(sim.writes.is_empty());
}

#[test]
fn null_vendor_is_absent_too() {
    let mut sim = Sim::endpoint();
    sim.set16(0x00, 0x0000);
    assert_eq!(header(&mut sim).unwrap_err(), Error::Absent);
}

#[test]
fn endpoint_header_fields_are_read() {
    let mut sim = Sim::endpoint();
    let header = header(&mut sim).unwrap();
    assert_eq!((header.vendor, header.device), (0x1AF4, 0x1042));
    assert_eq!(header.command, 0x0007);
    assert_eq!(header.revision, 0x01);
    assert_eq!(
        (header.class.base, header.class.sub, header.class.interface),
        (0x01, 0x00, 0x00)
    );
    assert!(!header.multifunction);
    assert_eq!(
        header.kind,
        Kind::Endpoint {
            subsystem_vendor: 0x1AF4,
            subsystem: 0x0002
        }
    );
    assert_eq!((header.interrupt_line, header.interrupt_pin), (11, 1));
    assert!(sim.writes.is_empty());
}

#[test]
fn bridge_header_gives_its_buses() {
    let mut sim = Sim::bridge(0, 1, 3);
    let header = header(&mut sim).unwrap();
    assert_eq!(
        header.kind,
        Kind::Bridge {
            primary: 0,
            secondary: 1,
            subordinate: 3
        }
    );
    assert_eq!((header.class.base, header.class.sub), (0x06, 0x04));
}

#[test]
fn multifunction_bit_is_separate_from_the_header_type() {
    let mut sim = Sim::endpoint();
    sim.bytes[0x0E] = 0x80;
    let header = header(&mut sim).unwrap();
    assert!(header.multifunction);
    assert!(matches!(header.kind, Kind::Endpoint { .. }));
}

#[test]
fn unknown_header_type_is_refused() {
    let mut sim = Sim::endpoint();
    sim.bytes[0x0E] = 0x82;
    assert_eq!(header(&mut sim).unwrap_err(), Error::HeaderType(2));
}

// --- BAR ---------------------------------------------------------------

fn bars_of(sim: &mut Sim) -> Result<[Option<Bar>; 6], Error> {
    let header = header(sim).unwrap();
    bars(sim, &header)
}

#[test]
fn memory32_bar_gives_address_size_and_prefetch() {
    let mut sim = Sim::endpoint();
    sim.memory32(0, 0xFEB0_0000, 0x4000, false);
    sim.memory32(3, 0xE000_0000, 0x0100_0000, true);
    let bars = bars_of(&mut sim).unwrap();
    assert_eq!(
        bars[0],
        Some(Bar {
            kind: BarKind::Memory32,
            address: 0xFEB0_0000,
            size: 0x4000,
            prefetchable: false
        })
    );
    assert_eq!(
        bars[3],
        Some(Bar {
            kind: BarKind::Memory32,
            address: 0xE000_0000,
            size: 0x0100_0000,
            prefetchable: true
        })
    );
    assert!(bars[1].is_none() && bars[2].is_none() && bars[4].is_none() && bars[5].is_none());
}

#[test]
fn memory64_bar_takes_two_slots() {
    let mut sim = Sim::endpoint();
    // 8 Gio au-dessus de 4 Gio : la taille ne tient pas sur 32 bits.
    sim.memory64(1, 0x0000_0008_0000_0000, 0x0000_0002_0000_0000);
    sim.memory32(3, 0xFEB0_0000, 0x1000, false);
    let bars = bars_of(&mut sim).unwrap();
    assert_eq!(
        bars[1],
        Some(Bar {
            kind: BarKind::Memory64,
            address: 0x0000_0008_0000_0000,
            size: 0x0000_0002_0000_0000,
            prefetchable: false
        })
    );
    assert!(bars[2].is_none());
    assert!(bars[3].is_some());
}

#[test]
fn memory64_bar_in_the_last_two_slots_is_accepted() {
    let mut sim = Sim::endpoint();
    sim.memory64(4, 0xFE00_0000, 0x4000);
    assert_eq!(bars_of(&mut sim).unwrap()[4].unwrap().size, 0x4000);
}

#[test]
fn io_bar_with_sixteen_writable_bits() {
    let mut sim = Sim::endpoint();
    // Les seize bits hauts sont câblés à zéro, comme le permet la norme.
    sim.io(2, 0xC040, 0x0000_FFE0);
    sim.io(5, 0x0001_0000, 0xFFFF_FF00);
    let bars = bars_of(&mut sim).unwrap();
    assert_eq!(
        bars[2],
        Some(Bar {
            kind: BarKind::Io,
            address: 0xC040,
            size: 0x20,
            prefetchable: false
        })
    );
    assert_eq!(bars[5].unwrap().size, 0x100);
}

#[test]
fn sizing_disables_decoding_then_restores_everything() {
    let mut sim = Sim::endpoint();
    sim.memory32(0, 0xFEB0_0000, 0x4000, false);
    sim.memory64(4, 0x0000_0008_0000_0000, 0x10_0000);
    sim.set16(0x06, 0xF900);
    let before = sim.bytes;
    bars_of(&mut sim).unwrap();
    assert_eq!(sim.bytes, before);
    // La première écriture coupe le décodage mémoire et ports, avant tout
    // BAR ; la dernière rend la commande ; aucune ne touche au statut.
    assert_eq!(sim.writes.first(), Some(&(0x04, 0x0004)));
    assert_eq!(sim.writes.last(), Some(&(0x04, 0x0007)));
    assert!(
        sim.writes
            .iter()
            .all(|&(offset, _)| offset == 0x04 || (0x10..=0x24).contains(&offset))
    );
}

#[test]
fn bridge_has_two_bars_only() {
    let mut sim = Sim::bridge(0, 1, 1);
    sim.memory32(1, 0xFEB0_0000, 0x1000, false);
    let bars = bars_of(&mut sim).unwrap();
    assert!(bars[1].is_some());
    // Les registres des bus (0x18) et la suite ne sont pas des BAR.
    assert!(sim.writes.iter().all(|&(offset, _)| offset <= 0x14));
}

#[test]
fn reserved_memory_type_is_refused() {
    for kind in [0b010, 0b110] {
        let mut sim = Sim::endpoint();
        sim.masks[2] = 0xFFFF_F000;
        sim.set32(0x18, 0xFEB0_0000 | kind);
        assert_eq!(bars_of(&mut sim).unwrap_err(), Error::BarType(2));
        // Même refusée, la fonction retrouve sa commande.
        assert_eq!(sim.get16(0x04), 0x0007);
    }
}

#[test]
fn mask_with_a_hole_is_refused() {
    let mut sim = Sim::endpoint();
    sim.masks[0] = 0xFFF0_F000;
    assert_eq!(bars_of(&mut sim).unwrap_err(), Error::BarMask(0));
}

#[test]
fn memory64_bar_in_the_last_slot_is_refused() {
    let mut sim = Sim::endpoint();
    sim.masks[5] = 0xFFFF_F000;
    sim.set32(0x24, 0xFEB0_0000 | 0b100);
    assert_eq!(bars_of(&mut sim).unwrap_err(), Error::BarTruncated(5));
    // Pour un pont, le second emplacement est le dernier.
    let mut sim = Sim::bridge(0, 1, 1);
    sim.masks[1] = 0xFFFF_F000;
    sim.set32(0x14, 0xFEB0_0000 | 0b100);
    assert_eq!(bars_of(&mut sim).unwrap_err(), Error::BarTruncated(1));
}

/// Fonction qui ment sur un BAR : après l'écriture de uns, l'emplacement 0
/// rend `mask` au lieu de ses bits inscriptibles.
struct Liar {
    sim: Sim,
    mask: u32,
    probing: bool,
}

impl ConfigAccess for Liar {
    fn read(&mut self, offset: u16) -> u32 {
        if offset == 0x10 && self.probing {
            self.mask
        } else {
            self.sim.read(offset)
        }
    }

    fn write(&mut self, offset: u16, value: u32) {
        if offset == 0x10 {
            self.probing = value == u32::MAX;
        }
        self.sim.write(offset, value);
    }
}

#[test]
fn address_not_aligned_on_its_size_is_refused() {
    // L'adresse d'origine a un bit sous la taille que le masque annonce :
    // un matériel honnête ne peut pas le faire, une fonction qui ment si.
    let mut sim = Sim::endpoint();
    sim.set32(0x10, 0xFEB0_1000);
    let mut liar = Liar {
        sim,
        mask: 0xFFFF_0000,
        probing: false,
    };
    let header = header(&mut liar).unwrap();
    assert_eq!(bars(&mut liar, &header).unwrap_err(), Error::BarRange(0));
}

#[test]
fn bar_that_ends_past_the_address_space_is_refused() {
    let mut sim = Sim::endpoint();
    sim.memory64(0, 0xFFFF_FFFF_FFFF_F000, 0x1000);
    assert_eq!(bars_of(&mut sim).unwrap_err(), Error::BarRange(0));
    // Sur 32 bits, finir exactement à 4 Gio est permis.
    let mut sim = Sim::endpoint();
    sim.memory32(0, 0xFFFF_F000, 0x1000, false);
    assert!(bars_of(&mut sim).is_ok());
}

#[test]
fn unassigned_bar_is_kept_with_a_null_address() {
    let mut sim = Sim::endpoint();
    sim.memory32(0, 0, 0x1000, false);
    assert_eq!(bars_of(&mut sim).unwrap()[0].unwrap().address, 0);
}

// --- Capacités ---------------------------------------------------------

#[test]
fn no_capability_list_without_the_status_bit() {
    let mut sim = Sim::endpoint();
    sim.bytes[0x34] = 0x40;
    sim.bytes[0x40] = 0x05;
    let header = header(&mut sim).unwrap();
    assert_eq!(capabilities(&mut sim, &header).unwrap().len(), 0);
}

#[test]
fn capabilities_are_listed_in_chain_order() {
    let mut sim = Sim::endpoint();
    sim.capability(0x98, 0x11, &[0; 10]);
    sim.capability(0x40, 0x09, &[0x10, 0x01]);
    sim.capability(0x84, 0x05, &[0; 8]);
    let header = header(&mut sim).unwrap();
    let list = capabilities(&mut sim, &header).unwrap();
    let found: Vec<(u8, u8)> = list.iter().map(|c| (c.id, c.offset)).collect();
    assert_eq!(found, [(0x11, 0x98), (0x09, 0x40), (0x05, 0x84)]);
    assert_eq!(list.find(0x05).unwrap().offset, 0x84);
    assert!(list.find(0x10).is_none());
}

#[test]
fn low_bits_of_a_capability_pointer_are_ignored() {
    let mut sim = Sim::endpoint();
    sim.capability(0x40, 0x09, &[]);
    sim.bytes[0x34] = 0x43;
    let header = header(&mut sim).unwrap();
    assert_eq!(
        capabilities(&mut sim, &header)
            .unwrap()
            .iter()
            .next()
            .unwrap()
            .offset,
        0x40
    );
}

#[test]
fn capability_pointer_into_the_header_is_refused() {
    let mut sim = Sim::endpoint();
    sim.capability(0x40, 0x09, &[]);
    sim.bytes[0x41] = 0x3C;
    let header = header(&mut sim).unwrap();
    assert_eq!(
        capabilities(&mut sim, &header).unwrap_err(),
        Error::CapabilityPointer(0x3C)
    );
}

#[test]
fn capability_loop_is_refused() {
    let mut sim = Sim::endpoint();
    sim.capability(0x40, 0x09, &[]);
    sim.capability(0x50, 0x09, &[]);
    sim.bytes[0x51] = 0x40;
    let header = header(&mut sim).unwrap();
    assert_eq!(
        capabilities(&mut sim, &header).unwrap_err(),
        Error::CapabilityLoop
    );
    // Une capacité qui se désigne elle-même.
    let mut sim = Sim::endpoint();
    sim.capability(0x40, 0x09, &[]);
    sim.bytes[0x41] = 0x40;
    let second = quartz_pci::header(&mut sim).unwrap();
    assert_eq!(
        capabilities(&mut sim, &second).unwrap_err(),
        Error::CapabilityLoop
    );
}

/// Fonction dont la capacité à `0x40` se désigne elle-même à la première
/// lecture, puis finit la chaîne à la seconde.
struct Fickle {
    sim: Sim,
    asked: bool,
}

impl ConfigAccess for Fickle {
    fn read(&mut self, offset: u16) -> u32 {
        if offset == 0x40 && !self.asked {
            self.asked = true;
            return 0x0000_4009;
        }
        self.sim.read(offset)
    }

    fn write(&mut self, offset: u16, value: u32) {
        self.sim.write(offset, value);
    }
}

#[test]
fn capability_seen_twice_is_refused_even_if_the_chain_then_ends() {
    // Trouvé par le fuzzing des réponses instables : sans le relevé des
    // capacités déjà vues, la liste rendue portait deux fois `0x40`.
    let mut sim = Sim::endpoint();
    sim.capability(0x40, 0x09, &[]);
    let mut fickle = Fickle { sim, asked: false };
    let header = header(&mut fickle).unwrap();
    assert_eq!(
        capabilities(&mut fickle, &header).unwrap_err(),
        Error::CapabilityLoop
    );
}

#[test]
fn longest_possible_chain_is_accepted() {
    let mut sim = Sim::endpoint();
    for offset in (0x40..=0xFC_u8).step_by(4) {
        sim.capability(offset, 0x09, &[]);
    }
    let header = header(&mut sim).unwrap();
    assert_eq!(capabilities(&mut sim, &header).unwrap().len(), 48);
}

// --- MSI et MSI-X ------------------------------------------------------

fn capability_at(sim: &mut Sim, offset: u8) -> quartz_pci::Capability {
    let header = header(sim).unwrap();
    let list = capabilities(sim, &header).unwrap();
    list.iter().find(|c| c.offset == offset).unwrap()
}

#[test]
fn msi_control_is_decoded() {
    let mut sim = Sim::endpoint();
    // 64 bits, masquable, 8 vecteurs possibles (2³).
    sim.capability(0x50, 0x05, &0x0186_u16.to_le_bytes());
    sim.capability(0x80, 0x05, &0x0000_u16.to_le_bytes());
    let cap = capability_at(&mut sim, 0x50);
    let found = msi(&mut sim, cap).unwrap();
    assert_eq!(
        (
            found.offset,
            found.max_vectors,
            found.address64,
            found.maskable
        ),
        (0x50, 8, true, true)
    );
    let cap = capability_at(&mut sim, 0x80);
    let found = msi(&mut sim, cap).unwrap();
    assert_eq!(
        (found.max_vectors, found.address64, found.maskable),
        (1, false, false)
    );
}

#[test]
fn msi_with_an_impossible_vector_count_is_refused() {
    let mut sim = Sim::endpoint();
    sim.capability(0x50, 0x05, &0x000C_u16.to_le_bytes());
    let cap = capability_at(&mut sim, 0x50);
    assert_eq!(msi(&mut sim, cap).unwrap_err(), Error::MsiVectors);
}

#[test]
fn msi_that_runs_past_the_space_is_refused() {
    let mut sim = Sim::endpoint();
    // 64 bits et masquable : 24 octets, il n'en reste que 12 à 0xF4.
    sim.capability(0xF4, 0x05, &0x0180_u16.to_le_bytes());
    let cap = capability_at(&mut sim, 0xF4);
    assert_eq!(
        msi(&mut sim, cap).unwrap_err(),
        Error::CapabilityTruncated(0xF4)
    );
}

#[test]
fn msi_parser_refuses_another_capability() {
    let mut sim = Sim::endpoint();
    sim.capability(0x50, 0x09, &[]);
    let cap = capability_at(&mut sim, 0x50);
    assert_eq!(msi(&mut sim, cap).unwrap_err(), Error::CapabilityKind);
    let bars = [None; 6];
    assert_eq!(
        msix(&mut sim, cap, &bars).unwrap_err(),
        Error::CapabilityKind
    );
}

fn msix_of(sim: &mut Sim, offset: u8) -> Result<quartz_pci::MsiX, Error> {
    let header = header(sim).unwrap();
    let bars = bars(sim, &header).unwrap();
    let cap = capability_at(sim, offset);
    msix(sim, cap, &bars)
}

#[test]
fn msix_table_and_pending_bits_are_located() {
    let mut sim = Sim::endpoint();
    sim.memory32(1, 0xFEB0_0000, 0x1000, false);
    sim.msix(0x98, 3, (1, 0x000), (1, 0x800));
    let found = msix_of(&mut sim, 0x98).unwrap();
    assert_eq!(found.offset, 0x98);
    assert_eq!(found.table_size, 3);
    assert_eq!(found.table, Location { bar: 1, offset: 0 });
    assert_eq!(
        found.pending,
        Location {
            bar: 1,
            offset: 0x800
        }
    );
}

#[test]
fn msix_largest_table_fits_exactly() {
    let mut sim = Sim::endpoint();
    // 2 048 entrées de 16 octets : 32 Kio ; 2 048 bits en attente : 256 octets.
    sim.memory32(0, 0xFEB0_0000, 0x8000, false);
    sim.memory32(1, 0xFEC0_0000, 0x100, false);
    sim.msix(0x40, 2048, (0, 0), (1, 0));
    assert_eq!(msix_of(&mut sim, 0x40).unwrap().table_size, 2048);
}

#[test]
fn msix_reserved_control_bits_do_not_change_the_count() {
    let mut sim = Sim::endpoint();
    sim.memory32(0, 0xFEB0_0000, 0x10_0000, false);
    sim.msix(0x40, 2048, (0, 0), (0, 0x8000));
    // Le champ a onze bits : 0x7FF + 1 = 2 048 est le plus grand compte
    // légal ; les bits réservés autour ne comptent pas.
    sim.bytes[0x43] |= 0x38;
    assert_eq!(msix_of(&mut sim, 0x40).unwrap().table_size, 2048);
}

#[test]
fn msix_in_a_missing_or_io_bar_is_refused() {
    for bir in [0_u8, 2, 6, 7] {
        let mut sim = Sim::endpoint();
        sim.io(2, 0xC000, 0xFFFF_FF00);
        sim.memory32(1, 0xFEB0_0000, 0x1000, false);
        sim.msix(0x40, 1, (bir, 0), (1, 0x800));
        assert_eq!(
            msix_of(&mut sim, 0x40).unwrap_err(),
            Error::MsiXBar,
            "BIR {bir}"
        );
    }
}

#[test]
fn msix_table_past_its_bar_is_refused() {
    let mut sim = Sim::endpoint();
    sim.memory32(1, 0xFEB0_0000, 0x1000, false);
    // 4 entrées à 0xFC8 : la dernière finit à 0x1008.
    sim.msix(0x40, 4, (1, 0xFC8), (1, 0));
    assert_eq!(msix_of(&mut sim, 0x40).unwrap_err(), Error::MsiXRange);
    let mut sim = Sim::endpoint();
    sim.memory32(1, 0xFEB0_0000, 0x1000, false);
    // 65 entrées : 16 octets de bits en attente, à 8 octets de la fin.
    sim.msix(0x40, 65, (1, 0), (1, 0xFF8));
    assert_eq!(msix_of(&mut sim, 0x40).unwrap_err(), Error::MsiXRange);
}

#[test]
fn msix_table_over_its_pending_bits_is_refused() {
    let mut sim = Sim::endpoint();
    sim.memory32(1, 0xFEB0_0000, 0x1000, false);
    sim.msix(0x40, 4, (1, 0x100), (1, 0x138));
    assert_eq!(msix_of(&mut sim, 0x40).unwrap_err(), Error::MsiXOverlap);
    // Juste après la table : accepté.
    let mut sim = Sim::endpoint();
    sim.memory32(1, 0xFEB0_0000, 0x1000, false);
    sim.msix(0x40, 4, (1, 0x100), (1, 0x140));
    assert!(msix_of(&mut sim, 0x40).is_ok());
}

// --- Vue d'ensemble ----------------------------------------------------

#[test]
fn inspect_gathers_a_whole_function() {
    let mut sim = Sim::endpoint();
    sim.memory32(1, 0xFEBD_1000, 0x1000, false);
    sim.memory64(4, 0x0000_00FE_0000_0000, 0x4000);
    sim.msix(0x98, 2, (1, 0), (1, 0x800));
    sim.capability(0x84, 0x09, &[0x14, 0x01, 0x04, 0, 0, 0]);
    sim.capability(0x70, 0x05, &0x0080_u16.to_le_bytes());
    let before = sim.bytes;
    let function = inspect(&mut sim).unwrap();
    assert_eq!(function.header.device, 0x1042);
    assert_eq!(function.bars[4].unwrap().kind, BarKind::Memory64);
    assert_eq!(function.capabilities.len(), 3);
    assert_eq!(function.msix.unwrap().table_size, 2);
    assert!(function.msi.unwrap().address64);
    assert_eq!(sim.bytes, before);
}

#[test]
fn inspect_refuses_a_function_whose_msix_lies() {
    let mut sim = Sim::endpoint();
    sim.msix(0x98, 2, (1, 0), (1, 0x800));
    assert_eq!(inspect(&mut sim).unwrap_err(), Error::MsiXBar);
}

// --- ECAM --------------------------------------------------------------

#[test]
fn address_fields_are_bounded() {
    let address = Address::new(0xFF, 31, 7).unwrap();
    assert_eq!(
        (address.bus(), address.device(), address.function()),
        (0xFF, 31, 7)
    );
    assert!(Address::new(0, 32, 0).is_none());
    assert!(Address::new(0, 0, 8).is_none());
}

#[test]
fn ecam_gives_the_page_of_each_function() {
    // Le MCFG de `q35` : segment 0, bus 0 à 255, à 0xB000_0000.
    let ecam = Ecam::new(0xB000_0000, 0, 0, 255).unwrap();
    assert_eq!(ecam.region(), (0xB000_0000, 0x1000_0000));
    assert_eq!(
        ecam.function_base(Address::new(0, 0, 0).unwrap()),
        Some(0xB000_0000)
    );
    assert_eq!(
        ecam.function_base(Address::new(1, 2, 3).unwrap()),
        Some(0xB000_0000 + (1 << 20) + (2 << 15) + (3 << 12))
    );
    assert_eq!(
        ecam.function_base(Address::new(255, 31, 7).unwrap()),
        Some(0xBFFF_F000)
    );
}

#[test]
fn ecam_base_is_the_address_of_bus_zero() {
    let ecam = Ecam::new(0xE000_0000, 1, 0x40, 0x7F).unwrap();
    assert_eq!(ecam.segment(), 1);
    assert_eq!(ecam.region(), (0xE400_0000, 0x0400_0000));
    assert_eq!(
        ecam.function_base(Address::new(0x40, 0, 0).unwrap()),
        Some(0xE400_0000)
    );
    assert!(
        ecam.function_base(Address::new(0x3F, 0, 0).unwrap())
            .is_none()
    );
    assert!(
        ecam.function_base(Address::new(0x80, 0, 0).unwrap())
            .is_none()
    );
}

#[test]
fn ecam_that_makes_no_sense_is_refused() {
    assert_eq!(Ecam::new(0xB000_0000, 0, 9, 8).unwrap_err(), Error::Ecam);
    assert_eq!(Ecam::new(0xB000_0800, 0, 0, 255).unwrap_err(), Error::Ecam);
    assert_eq!(
        Ecam::new(0xFFFF_FFFF_F800_0000, 0, 0, 255).unwrap_err(),
        Error::Ecam
    );
}
