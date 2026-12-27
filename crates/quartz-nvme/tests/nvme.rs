//! Le pilote NVMe contre un contrôleur simulé, qui panique à toute adresse
//! hors des pages du pilote et à toute commande mal formée.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_banc::nvme::Sim;
use quartz_essai::campaign;
use quartz_nvme::{Controller, Error};

/// Sous Miri, une attente menée jusqu'à son échéance et chaque octet du
/// disque simulé coûtent cher : une seule attente y est menée à terme (la
/// commande sans réponse), le disque et les transferts sont plus petits,
/// mais passent toujours par une page, deux pages et la liste des pages.
const SLOW: bool = cfg!(miri);
/// Cas d'une campagne sous Miri : chaque mise en service y coûte des
/// secondes.
const SLOW_CASES: usize = 6;
/// Blocs du disque des essais ordinaires.
const BLOCKS: usize = if SLOW { 96 } else { 1000 };
/// Blocs du plus long transfert essayé : trois pages au moins.
const LONG: u32 = if SLOW { 24 } else { 256 };

/// Commandes d'administration de la mise en service : la première
/// commande d'entrée-sortie porte ce rang.
const START: usize = 5;

fn started(sim: &mut Sim) -> Controller {
    Controller::start(sim).unwrap()
}

/// Les octets du disque simulé, de `lba` sur `blocks` blocs de 512.
fn disk(sim: &Sim, lba: usize, blocks: usize) -> Vec<u8> {
    sim.disk[lba * 512..(lba + blocks) * 512].to_vec()
}

#[test]
fn the_controller_is_started_and_its_disk_identified() {
    let mut sim = Sim::new(512, BLOCKS);
    let controller = started(&mut sim);
    assert!(sim.running());
    let info = controller.info();
    assert_eq!((info.block_bytes, info.blocks), (512, BLOCKS as u64));
    // 32 pages de données : 256 blocs de 512 octets par commande.
    assert_eq!(info.max_blocks, 256);
    assert_eq!(&info.model[..11], b"QUARTZ DISK");
    assert!(info.model[11..].iter().all(|byte| *byte == b' '));
    assert!(!controller.broken());
    // Rien n'a été lu ni écrit pour autant.
    assert!(sim.commands.is_empty());
}

#[test]
fn blocks_of_four_kibibytes_and_a_shorter_longest_transfer_are_honoured() {
    let blocks = if SLOW { 8 } else { 64 };
    let mut sim = Sim::new(4096, blocks);
    // Transfert le plus long : 2^2 pages, soit quatre blocs.
    sim.longest = 2;
    let mut controller = started(&mut sim);
    let info = *controller.info();
    assert_eq!(
        (info.block_bytes, info.blocks, info.max_blocks),
        (4096, blocks as u64, 4)
    );
    assert_eq!(controller.read(&mut sim, blocks as u64 - 4, 4), Ok(()));
    assert_eq!(sim.data(4 * 4096), sim.disk[(blocks - 4) * 4096..]);
    assert_eq!(controller.read(&mut sim, 0, 5), Err(Error::Range));
}

#[test]
fn a_read_brings_the_blocks_into_the_data_pages() {
    let mut sim = Sim::new(512, BLOCKS);
    let mut controller = started(&mut sim);
    // Un bloc, une page ; seize blocs, deux pages ; 256 blocs, la liste
    // des pages.
    let last = BLOCKS as u64 - 1;
    for (lba, blocks) in [(0, 1), (7, 8), (30, 16), (40, LONG), (last, 1)] {
        assert_eq!(controller.read(&mut sim, lba, blocks), Ok(()));
        assert_eq!(
            sim.data(blocks as usize * 512),
            disk(&sim, lba as usize, blocks as usize),
            "{lba} {blocks}"
        );
    }
    assert_eq!(sim.commands.len(), 5);
    assert!(sim.commands.iter().all(|command| command.1 == 2));
}

#[test]
fn a_write_takes_the_blocks_from_the_data_pages_and_a_flush_reaches_the_disk() {
    let mut sim = Sim::new(512, BLOCKS);
    let mut controller = started(&mut sim);
    let fresh: Vec<u8> = (0..24usize * 512).map(|at| (at * 31 % 251) as u8).collect();
    sim.fill_data(&fresh);
    let before = sim.disk.clone();
    assert_eq!(controller.write(&mut sim, 40, 24), Ok(()));
    assert_eq!(disk(&sim, 40, 24), fresh);
    // Rien d'autre n'a bougé.
    assert_eq!(sim.disk[..40 * 512], before[..40 * 512]);
    assert_eq!(sim.disk[64 * 512..], before[64 * 512..]);
    assert_eq!(sim.flushes, 0);
    assert_eq!(controller.flush(&mut sim), Ok(()));
    assert_eq!(sim.flushes, 1);
}

#[test]
fn blocks_outside_the_disk_never_reach_the_controller() {
    let mut sim = Sim::new(512, BLOCKS);
    let mut controller = started(&mut sim);
    for (lba, blocks) in [
        (0, 0),
        (BLOCKS as u64, 1),
        (BLOCKS as u64 - 1, 2),
        (0, 257),
        (u64::MAX, 1),
        (u64::MAX - 1, 2),
    ] {
        assert_eq!(controller.read(&mut sim, lba, blocks), Err(Error::Range));
        assert_eq!(controller.write(&mut sim, lba, blocks), Err(Error::Range));
    }
    assert!(sim.commands.is_empty());
    assert!(!controller.broken());
    // La dernière lecture permise passe.
    assert_eq!(
        controller.read(&mut sim, (BLOCKS - LONG as usize) as u64, LONG),
        Ok(())
    );
}

#[test]
fn a_controller_that_is_not_one_is_refused() {
    let mut sim = Sim::new(512, 8);
    sim.faults.absent = true;
    assert_eq!(Controller::start(&mut sim).unwrap_err(), Error::Absent);

    let mut sim = Sim::new(512, 8);
    sim.page_min = 1;
    assert_eq!(Controller::start(&mut sim).unwrap_err(), Error::PageSize);

    let mut sim = Sim::new(512, 8);
    sim.sets = 0;
    assert_eq!(Controller::start(&mut sim).unwrap_err(), Error::CommandSet);

    let mut sim = Sim::new(512, 8);
    sim.max_entries = 0;
    assert_eq!(Controller::start(&mut sim).unwrap_err(), Error::QueueSize);

    let mut sim = Sim::new(512, 8);
    sim.faults.never_stops = true;
    assert_eq!(
        Controller::start(&mut sim).unwrap_err(),
        Error::ResetTimeout
    );

    let mut sim = Sim::new(512, 8);
    sim.faults.never_starts = true;
    assert_eq!(
        Controller::start(&mut sim).unwrap_err(),
        Error::EnableTimeout
    );

    let mut sim = Sim::new(512, 8);
    sim.faults.fatal_on_enable = true;
    assert_eq!(Controller::start(&mut sim).unwrap_err(), Error::Fatal);
}

/// Un pilote ne rend ses pages que d'un contrôleur qui dit s'être arrêté.
#[test]
fn a_controller_is_stopped_only_when_it_says_so() {
    let mut sim = Sim::new(512, 8);
    sim.faults.silent_at = Some(0);
    // La première commande reste sans réponse : le contrôleur tourne.
    assert!(Controller::start(&mut sim).is_err());
    assert!(sim.running());
    assert!(Controller::stop(&mut sim));
    assert!(!sim.running());

    let mut sim = Sim::new(512, 8);
    let _ = started(&mut sim);
    sim.faults.never_stops = true;
    assert!(!Controller::stop(&mut sim));

    let mut sim = Sim::new(512, 8);
    let _ = started(&mut sim);
    sim.faults.absent = true;
    assert!(!Controller::stop(&mut sim));
}

#[test]
fn a_disk_the_driver_does_not_serve_is_refused() {
    // Des métadonnées par bloc.
    let mut sim = Sim::new(512, 8);
    sim.metadata = 8;
    assert_eq!(Controller::start(&mut sim).unwrap_err(), Error::Format);
    // Un format en service au-delà du dernier annoncé.
    let mut sim = Sim::new(512, 8);
    sim.formats = (3, 1);
    assert_eq!(Controller::start(&mut sim).unwrap_err(), Error::Format);
    // Des blocs de 256 octets, de 8 Kio.
    for shift in [8, 13] {
        let mut sim = Sim::new(512, 8);
        sim.shift = shift;
        sim.announced = Some(8);
        assert_eq!(Controller::start(&mut sim).unwrap_err(), Error::Format);
    }
    // Aucun bloc, ou plus que 63 bits d'octets.
    let mut sim = Sim::new(512, 8);
    sim.announced = Some(0);
    assert_eq!(Controller::start(&mut sim).unwrap_err(), Error::Namespace);
    let mut sim = Sim::new(512, 8);
    sim.announced = Some(u64::MAX >> 9);
    assert_eq!(Controller::start(&mut sim).unwrap_err(), Error::Format);
    // Une commande d'administration refusée arrête la mise en service.
    for rank in 0..START {
        let mut sim = Sim::new(512, 8);
        sim.faults.status_at = Some((rank, 0x02));
        assert_eq!(
            Controller::start(&mut sim).unwrap_err(),
            Error::Status(0x02),
            "{rank}"
        );
    }
}

#[test]
fn a_model_of_hostile_bytes_is_made_printable() {
    let mut sim = Sim::new(512, 8);
    sim.model = [0x1B; 40];
    sim.model[..6].copy_from_slice(b"A\0B\xFFC\n");
    let controller = started(&mut sim);
    assert_eq!(&controller.info().model[..6], b"A B C ");
    assert!(
        controller.info().model[6..]
            .iter()
            .all(|byte| *byte == b' ')
    );
}

#[test]
fn absurd_sizes_from_the_controller_are_bounded_or_refused() {
    // Files de 65 536 entrées, sonnettes espacées, attente
    // la plus longue, transfert le plus long démesuré : le pilote garde
    // ses seize entrées et ses 32 pages.
    let mut sim = Sim::new(512, BLOCKS);
    sim.max_entries = u16::MAX;
    sim.stride = 2;
    sim.timeout = 255;
    sim.longest = 40;
    let mut controller = started(&mut sim);
    assert_eq!(controller.info().max_blocks, 256);
    assert_eq!(controller.read(&mut sim, 40, LONG), Ok(()));
    assert_eq!(sim.data(LONG as usize * 512), disk(&sim, 40, LONG as usize));
    // Un disque annoncé plus grand qu'il n'est : la lecture au-delà est
    // refusée par le contrôleur, sans casser le pilote.
    let mut sim = Sim::new(512, 8);
    sim.announced = Some(1 << 40);
    let mut controller = started(&mut sim);
    assert_eq!(controller.info().blocks, 1 << 40);
    assert_eq!(
        controller.read(&mut sim, 1 << 39, 1),
        Err(Error::Status(0x80))
    );
    assert!(!controller.broken());
    assert_eq!(controller.read(&mut sim, 7, 1), Ok(()));
    // Des sonnettes espacées au plus large tombent hors des registres que
    // le pilote projette : la commande reste sans réponse, le contrôleur
    // est cassé, rien d'autre.
    if !SLOW {
        let mut sim = Sim::new(512, 8);
        sim.stride = 15;
        let mut controller = started(&mut sim);
        assert_eq!(controller.read(&mut sim, 0, 1), Err(Error::CommandTimeout));
        assert!(controller.broken());
    }
    // Une attente de 127 secondes qui n'aboutit pas reste une attente
    // bornée.
    let mut sim = Sim::new(512, 8);
    sim.timeout = if SLOW { 1 } else { 255 };
    sim.faults.never_starts = true;
    assert_eq!(
        Controller::start(&mut sim).unwrap_err(),
        Error::EnableTimeout
    );
}

#[test]
fn a_refused_command_is_an_error_and_the_controller_goes_on() {
    let mut sim = Sim::new(512, BLOCKS);
    let mut controller = started(&mut sim);
    // Bloc illisible : « Unrecovered Read Error » (type 2, code 0x81).
    sim.faults.bad_block = Some((12, 0x281));
    assert_eq!(controller.read(&mut sim, 10, 4), Err(Error::Status(0x281)));
    assert!(!controller.broken());
    assert_eq!(controller.read(&mut sim, 13, 4), Ok(()));
    assert_eq!(sim.data(4 * 512), disk(&sim, 13, 4));
}

#[test]
fn a_controller_that_lies_or_stops_answering_is_broken_for_good() {
    type Fault = fn(&mut Sim);
    let cases: [(Fault, Error); 5] = [
        (
            |sim| sim.faults.silent_at = Some(START),
            Error::CommandTimeout,
        ),
        (|sim| sim.faults.fatal_at = Some(START), Error::Fatal),
        (
            |sim| sim.faults.wrong_id_at = Some(START),
            Error::Completion,
        ),
        (
            |sim| sim.faults.wrong_queue_at = Some(START),
            Error::Completion,
        ),
        (
            |sim| sim.faults.wrong_head_at = Some(START),
            Error::Completion,
        ),
    ];
    for (fault, error) in cases {
        let mut sim = Sim::new(512, 64);
        let mut controller = started(&mut sim);
        fault(&mut sim);
        assert_eq!(controller.read(&mut sim, 0, 1), Err(error));
        assert!(controller.broken());
        // Plus rien ne lui est demandé : ni lecture, ni écriture, ni vidage.
        let asked = sim.commands.len();
        assert_eq!(controller.read(&mut sim, 0, 1), Err(Error::Broken));
        // Des blocs hors du disque restent dits hors du disque.
        assert_eq!(controller.read(&mut sim, 64, 1), Err(Error::Range));
        assert_eq!(controller.write(&mut sim, 0, 1), Err(Error::Broken));
        assert_eq!(controller.flush(&mut sim), Err(Error::Broken));
        assert_eq!(sim.commands.len(), asked);
    }
}

#[test]
fn the_queues_wrap_without_losing_a_command() {
    let mut sim = Sim::new(512, 64);
    // Une file de quatre entrées : elle fait le tour dix fois (cinq sous
    // Miri).
    sim.max_entries = 3;
    let mut controller = started(&mut sim);
    for turn in 0..if SLOW { 20u64 } else { 40 } {
        let lba = turn % 60;
        assert_eq!(controller.read(&mut sim, lba, 2), Ok(()), "{turn}");
        assert_eq!(sim.data(1024), disk(&sim, lba as usize, 2));
    }
    assert_eq!(sim.commands.len(), if SLOW { 20 } else { 40 });
}

#[test]
fn fuzz_the_disk_is_what_a_model_says_whatever_is_read_and_written() {
    let mut cases = 0;
    campaign("nvme-disque", |rng| {
        cases += 1;
        if SLOW && cases > SLOW_CASES {
            return;
        }
        // Disque court : vingt mille cas, et jusqu'à six pages par commande
        // (une page, deux pages, liste de pages).
        let blocks = 1 + rng.index(if SLOW { 20 } else { 48 });
        let mut sim = Sim::new(512, blocks);
        sim.max_entries = 1 + rng.index(40) as u16;
        sim.stride = rng.index(3) as u8;
        let mut controller = started(&mut sim);
        let mut model = sim.disk.clone();
        for _ in 0..if SLOW { 4 } else { 12 } {
            let lba = rng.index(blocks + 2) as u64;
            let count = rng.index(blocks + 3) as u32;
            let inside = count != 0 && lba as usize + count as usize <= blocks;
            let (from, bytes) = (lba as usize * 512, count as usize * 512);
            if rng.chance(1, 3) {
                let mut fresh = vec![0u8; bytes];
                rng.fill(&mut fresh);
                sim.fill_data(&fresh);
                let wrote = controller.write(&mut sim, lba, count);
                assert_eq!(wrote.is_ok(), inside, "{lba} {count} {blocks}");
                if inside {
                    model[from..from + bytes].copy_from_slice(&fresh);
                }
            } else {
                let read = controller.read(&mut sim, lba, count);
                assert_eq!(read.is_ok(), inside, "{lba} {count} {blocks}");
                if inside {
                    assert_eq!(sim.data(bytes), model[from..from + bytes]);
                }
            }
            assert_eq!(sim.disk, model);
        }
        assert!(!controller.broken());
    });
}

#[test]
fn fuzz_a_hostile_controller_never_takes_the_driver_out_of_its_pages() {
    let mut cases = 0;
    campaign("nvme-hostile", |rng| {
        cases += 1;
        if SLOW && cases > SLOW_CASES {
            return;
        }
        let mut sim = Sim::new(512, 64);
        // Le simulateur panique à toute adresse hors des pages du pilote :
        // une faute au hasard, à un rang au hasard, mise en service
        // comprise.
        let rank = rng.index(START + 6);
        match rng.below(7) {
            0 if SLOW => sim.faults.fatal_at = Some(rank),
            0 => sim.faults.silent_at = Some(rank),
            1 => sim.faults.fatal_at = Some(rank),
            2 => sim.faults.wrong_id_at = Some(rank),
            3 => sim.faults.wrong_queue_at = Some(rank),
            4 => sim.faults.wrong_head_at = Some(rank),
            5 => sim.faults.status_at = Some((rank, 1 + rng.byte() as u16)),
            _ => sim.announced = Some(rng.next_u64()),
        }
        sim.longest = rng.byte() % 8;
        let Ok(mut controller) = Controller::start(&mut sim) else {
            return;
        };
        let info = *controller.info();
        assert!(matches!(info.block_bytes, 512 | 1024 | 2048 | 4096));
        assert!(info.max_blocks >= 1 && info.max_blocks <= 256);
        for _ in 0..if SLOW { 3 } else { 8 } {
            let lba = rng.index(70) as u64;
            let count = rng.index(20) as u32;
            let _ = match rng.below(3) {
                0 => controller.write(&mut sim, lba, count),
                1 => controller.flush(&mut sim),
                _ => controller.read(&mut sim, lba, count),
            };
        }
    });
}
