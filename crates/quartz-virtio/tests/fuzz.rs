//! La file face à un périphérique adversaire : quoi qu'il écrive dans la
//! zone partagée, le pilote ne panique pas, ne rend que des têtes qu'il a
//! soumises, une fois chacune, avec une longueur qui tient dans leurs
//! tampons inscriptibles, et garde le compte exact de ses descripteurs.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::expect_used
)]

use std::collections::{BTreeMap, BTreeSet};

use quartz_banc::virtio::{Device, Memory};
use quartz_essai::{XorShift, campaign};
use quartz_virtio::{Buffer, Error, Queue};

/// Ce que le pilote sait d'une chaîne en vol.
struct Flight {
    descriptors: u16,
    capacity: u64,
    indices: Vec<u16>,
}

/// Le pilote et son modèle : ce que la file doit dire à tout instant.
struct Driver {
    queue: Queue<32>,
    flights: BTreeMap<u16, Flight>,
    /// Descripteurs des chaînes en vol, relevés par un périphérique
    /// honnête (vide face à un menteur, qui écrase la table).
    busy: BTreeSet<u16>,
}

impl Driver {
    fn check_counts(&self) {
        let used: u16 = self.flights.values().map(|flight| flight.descriptors).sum();
        assert_eq!(self.queue.free(), self.queue.size() - used);
        assert_eq!(usize::from(self.queue.in_flight()), self.flights.len());
    }

    /// Soumet une chaîne au hasard, parfois invalide.
    fn add(
        &mut self,
        rng: &mut XorShift,
        memory: &mut Memory,
        reader: Option<&mut Device>,
    ) -> Result<(), Error> {
        let len = rng.index(6);
        let split = rng.index(len + 1);
        let mut chain = Vec::new();
        for position in 0..len {
            let writable = if rng.chance(1, 20) {
                rng.chance(1, 2)
            } else {
                position >= split
            };
            let len = if rng.chance(1, 30) {
                0
            } else {
                rng.next_u32() >> rng.below(32)
            };
            chain.push(Buffer {
                address: rng.next_u64(),
                len,
                writable,
            });
        }
        let head = self.queue.add(memory, &chain)?;
        let capacity = chain
            .iter()
            .filter(|b| b.writable)
            .map(|b| u64::from(b.len))
            .sum();
        // Un périphérique honnête relit la chaîne dans la zone partagée :
        // elle est celle qui a été soumise, et aucun de ses descripteurs ne
        // sert déjà à une autre chaîne en vol.
        let mut indices = Vec::new();
        if let Some(device) = reader {
            let request = device.take(memory).expect("chaîne publiée");
            assert_eq!(request.head, head.index());
            let seen: Vec<Buffer> = request
                .buffers
                .iter()
                .map(|b| Buffer {
                    address: b.address,
                    len: b.len,
                    writable: b.writable,
                })
                .collect();
            assert_eq!(seen, chain);
            for &index in &request.indices {
                assert!(
                    self.busy.insert(index),
                    "descripteur {index} dans deux chaînes"
                );
            }
            indices = request.indices;
        }
        let previous = self.flights.insert(
            head.index(),
            Flight {
                descriptors: len as u16,
                capacity,
                indices,
            },
        );
        assert!(previous.is_none(), "tête déjà en vol");
        Ok(())
    }

    /// Reprend tout ce que le périphérique dit avoir fini.
    fn drain(&mut self, memory: &mut Memory) -> Result<(), Error> {
        while let Some(completion) = self.queue.pop(memory)? {
            let flight = self
                .flights
                .remove(&completion.head.index())
                .expect("tête rendue sans être en vol");
            assert!(
                u64::from(completion.written) <= flight.capacity,
                "longueur au-delà des tampons"
            );
            for index in flight.indices {
                self.busy.remove(&index);
            }
        }
        Ok(())
    }
}

/// Un coup de l'adversaire.
fn lie(rng: &mut XorShift, memory: &mut Memory, device: &mut Device, driver: &Driver) {
    let size = u32::from(driver.queue.size());
    match rng.below(9) {
        0 => device.set_used_index(memory, rng.next_u16()),
        1 => device.set_used_index(
            memory,
            device.used_index.wrapping_add(1 + rng.below(3) as u16),
        ),
        2 => device.push_used(memory, rng.next_u32(), rng.next_u32()),
        3 => device.push_used(
            memory,
            rng.below(u64::from(size) + 2) as u32,
            rng.below(64) as u32,
        ),
        4 => device.scribble_descriptors(memory, || rng.byte()),
        5 => device.scribble_available(memory, || rng.byte()),
        6 => rng.fill(&mut memory.bytes),
        7 => {
            // Une tête en vol, avec une longueur d'un octet de trop.
            if let Some((&head, flight)) = driver.flights.iter().next() {
                device.push_used(
                    memory,
                    u32::from(head),
                    flight.capacity.saturating_add(1).min(u64::from(u32::MAX)) as u32,
                );
            }
        }
        _ => {
            device.set_used_flags(memory, rng.next_u16());
            device.set_available_event(memory, rng.next_u16());
        }
    }
}

/// Le périphérique rend honnêtement une chaîne en vol au hasard.
fn honest(rng: &mut XorShift, memory: &mut Memory, device: &mut Device, driver: &Driver) {
    let Some((&head, flight)) = driver
        .flights
        .iter()
        .nth(rng.index(driver.flights.len().max(1)))
    else {
        return;
    };
    let written = rng.below(flight.capacity.min(u64::from(u32::MAX)) + 1) as u32;
    device.complete(memory, head, written);
}

/// Un tour honnête : le pilote reprend ce qui est fini, le périphérique
/// rend une chaîne encore en vol (jamais deux fois la même), le pilote la
/// reprend.
fn serve(
    rng: &mut XorShift,
    memory: &mut Memory,
    device: &mut Device,
    driver: &mut Driver,
) -> Result<(), Error> {
    driver.drain(memory)?;
    honest(rng, memory, device, driver);
    driver.drain(memory)
}

/// Joue une partie ; rend vrai si la file a fini cassée.
fn run(rng: &mut XorShift, lies: bool) -> bool {
    let size = 1 << rng.below(6);
    let mut driver = Driver {
        queue: Queue::new(size, rng.chance(1, 2)).unwrap(),
        flights: BTreeMap::new(),
        busy: BTreeSet::new(),
    };
    let mut memory = Memory::new(&driver.queue.layout());
    driver.queue.initialize(&mut memory).unwrap();
    let mut device = Device::new(&driver.queue.layout());
    let mut lied = false;
    for _ in 0..rng.below(80) {
        let outcome = match rng.below(8) {
            0..=2 => driver.add(
                rng,
                &mut memory,
                if lies { None } else { Some(&mut device) },
            ),
            3 | 4 => serve(rng, &mut memory, &mut device, &mut driver),
            5 => driver.queue.needs_notification(&mut memory).map(|_| ()),
            6 => driver.queue.set_interrupts(&mut memory, rng.chance(1, 2)),
            _ if lies && rng.chance(1, 3) => {
                lied = true;
                lie(rng, &mut memory, &mut device, &driver);
                driver.drain(&mut memory)
            }
            _ => driver.drain(&mut memory),
        };
        match outcome {
            Ok(()) => assert!(!driver.queue.is_broken()),
            // Refus d'une chaîne invalide : rien n'a changé.
            Err(Error::Empty | Error::ZeroLength | Error::Order | Error::Full) => {
                assert!(!driver.queue.is_broken());
            }
            Err(Error::UsedIndex | Error::UsedId | Error::UsedLength) => {
                assert!(lied, "file cassée sans mensonge du périphérique");
                assert!(driver.queue.is_broken());
                // Une file cassée refuse tout et n'écrit plus rien.
                let stores = memory.stores;
                assert_eq!(
                    driver.add(rng, &mut memory, None).unwrap_err(),
                    Error::Broken
                );
                assert_eq!(driver.queue.pop(&mut memory).unwrap_err(), Error::Broken);
                assert_eq!(memory.stores, stores);
                return true;
            }
            Err(other) => panic!("erreur inattendue : {other:?}"),
        }
        // Menteur ou non, tant que la file n'est pas cassée, son compte est
        // celui du modèle.
        driver.check_counts();
    }
    false
}

#[test]
fn fuzz_honest_device_never_breaks_the_queue() {
    campaign("virtio-honnete", |rng| {
        assert!(!run(rng, false));
    });
}

#[test]
fn fuzz_adversary_never_gets_past_the_checks() {
    let mut broken = 0_u64;
    let mut total = 0_u64;
    campaign("virtio-adversaire", |rng| {
        total += 1;
        broken += u64::from(run(rng, true));
    });
    // Garde du générateur : l'adversaire doit vraiment être pris, souvent.
    assert!(broken * 10 >= total, "{broken} files cassées sur {total}");
}
