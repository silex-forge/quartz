//! File virtio partagée (split virtqueue) face à un périphérique simulé.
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

mod commun;

use commun::{Device, Memory, Seen};
use quartz_virtio::{Buffer, Completion, Error, Layout, Queue};

fn readable(address: u64, len: u32) -> Buffer {
    Buffer {
        address,
        len,
        writable: false,
    }
}

fn writable(address: u64, len: u32) -> Buffer {
    Buffer {
        address,
        len,
        writable: true,
    }
}

/// File de `size` descripteurs, sa mémoire initialisée et son périphérique.
fn setup(size: u16, event_index: bool) -> (Queue<16>, Memory, Device) {
    let mut queue = Queue::<16>::new(size, event_index).unwrap();
    let mut memory = Memory::new(&queue.layout());
    queue.initialize(&mut memory).unwrap();
    let device = Device::new(&queue.layout());
    (queue, memory, device)
}

// --- Disposition -------------------------------------------------------

#[test]
fn layout_follows_the_specification() {
    let layout = Layout::new(8).unwrap();
    assert_eq!(layout.size(), 8);
    assert_eq!(layout.descriptors(), 0);
    // 8 descripteurs de 16 octets.
    assert_eq!(layout.available(), 128);
    // Drapeaux, index, 8 entrées de 2 octets, used_event : 22 octets, puis
    // alignement sur 4.
    assert_eq!(layout.used(), 152);
    // Drapeaux, index, 8 entrées de 8 octets, avail_event.
    assert_eq!(layout.bytes(), 152 + 4 + 64 + 2);
}

#[test]
fn layout_of_the_largest_queue_fits() {
    let layout = Layout::new(32768).unwrap();
    assert_eq!(layout.available(), 524_288);
    assert_eq!(layout.used(), 524_288 + 65_544);
    assert_eq!(layout.bytes(), 524_288 + 65_544 + 262_150);
}

#[test]
fn size_must_be_a_power_of_two_within_the_queue() {
    for size in [0, 3, 6, 12, 65_535] {
        assert_eq!(Layout::new(size).unwrap_err(), Error::Size);
        assert_eq!(Queue::<16>::new(size, false).unwrap_err(), Error::Size);
    }
    assert!(Queue::<16>::new(16, false).is_ok());
    assert!(Queue::<16>::new(1, false).is_ok());
    // Plus grand que la place réservée par le pilote.
    assert_eq!(Queue::<16>::new(32, false).unwrap_err(), Error::Size);
}

#[test]
fn initialize_zeroes_the_whole_area() {
    let (queue, memory, _) = setup(8, true);
    assert!(memory.bytes.iter().all(|&byte| byte == 0));
    assert_eq!((queue.free(), queue.in_flight()), (8, 0));
}

// --- Soumission --------------------------------------------------------

#[test]
fn single_buffer_is_published() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    let head = queue.add(&mut memory, &[readable(0x1000, 512)]).unwrap();
    assert_eq!(device.available_index(&memory), 1);
    let request = device.take(&memory).unwrap();
    assert_eq!(request.head, head.index());
    assert_eq!(
        request.buffers,
        [Seen {
            address: 0x1000,
            len: 512,
            writable: false
        }]
    );
    assert_eq!((queue.free(), queue.in_flight()), (7, 1));
    assert!(device.take(&memory).is_none());
}

#[test]
fn chain_keeps_order_and_direction() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    let chain = [
        readable(0x1000, 16),
        readable(0xFFFF_FFFF_0000, 512),
        writable(0x3000, 4096),
        writable(0x5000, 1),
    ];
    queue.add(&mut memory, &chain).unwrap();
    let request = device.take(&memory).unwrap();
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
    assert_eq!(queue.free(), 4);
}

#[test]
fn refused_chains_publish_nothing() {
    let (mut queue, mut memory, device) = setup(4, false);
    let stores = memory.stores;
    assert_eq!(queue.add(&mut memory, &[]).unwrap_err(), Error::Empty);
    assert_eq!(
        queue.add(&mut memory, &[readable(0x1000, 0)]).unwrap_err(),
        Error::ZeroLength
    );
    // La norme veut les tampons lisibles avant les inscriptibles.
    assert_eq!(
        queue
            .add(&mut memory, &[writable(0x1000, 8), readable(0x2000, 8)])
            .unwrap_err(),
        Error::Order
    );
    assert_eq!(
        queue
            .add(&mut memory, &[readable(0x1000, 8); 5])
            .unwrap_err(),
        Error::Full
    );
    assert_eq!(memory.stores, stores);
    assert_eq!(device.available_index(&memory), 0);
    assert_eq!((queue.free(), queue.in_flight()), (4, 0));
    // Aucune de ces erreurs ne casse la file.
    assert!(!queue.is_broken());
    assert!(queue.add(&mut memory, &[readable(0x1000, 8); 4]).is_ok());
    assert_eq!(
        queue.add(&mut memory, &[readable(0x1000, 8)]).unwrap_err(),
        Error::Full
    );
}

// --- Retour ------------------------------------------------------------

#[test]
fn nothing_used_gives_nothing() {
    let (mut queue, mut memory, _) = setup(8, false);
    queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    assert_eq!(queue.pop(&mut memory).unwrap(), None);
}

#[test]
fn completion_returns_the_head_and_frees_the_chain() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    let head = queue
        .add(&mut memory, &[readable(0x1000, 16), writable(0x2000, 512)])
        .unwrap();
    let request = device.take(&memory).unwrap();
    device.complete(&mut memory, request.head, 512);
    assert_eq!(
        queue.pop(&mut memory).unwrap(),
        Some(Completion { head, written: 512 })
    );
    assert_eq!((queue.free(), queue.in_flight()), (8, 0));
    assert_eq!(queue.pop(&mut memory).unwrap(), None);
}

#[test]
fn completions_may_come_out_of_order() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    let a = queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    let b = queue
        .add(&mut memory, &[readable(0x2000, 8), writable(0x3000, 8)])
        .unwrap();
    let c = queue.add(&mut memory, &[writable(0x4000, 8)]).unwrap();
    device.complete(&mut memory, c.index(), 1);
    device.complete(&mut memory, a.index(), 2);
    device.complete(&mut memory, b.index(), 3);
    let order: Vec<_> = std::iter::from_fn(|| queue.pop(&mut memory).unwrap()).collect();
    assert_eq!(
        order,
        [
            Completion {
                head: c,
                written: 1
            },
            Completion {
                head: a,
                written: 2
            },
            Completion {
                head: b,
                written: 3
            }
        ]
    );
    assert_eq!(queue.free(), 8);
}

#[test]
fn indices_wrap_around_sixteen_bits() {
    let (mut queue, mut memory, mut device) = setup(4, true);
    let rounds = if cfg!(miri) { 300 } else { 70_000 };
    for round in 0..rounds {
        let len = 1 + (round % 3) as usize;
        let chain = [
            writable(0x1000, 64),
            writable(0x2000, 64),
            writable(0x3000, 64),
        ];
        let head = queue.add(&mut memory, &chain[..len]).unwrap();
        let request = device.take(&memory).unwrap();
        assert_eq!((request.head, request.buffers.len()), (head.index(), len));
        device.complete(&mut memory, request.head, 64);
        assert_eq!(
            queue.pop(&mut memory).unwrap(),
            Some(Completion { head, written: 64 })
        );
        assert_eq!(queue.free(), 4);
    }
    assert_eq!(device.available_index(&memory), rounds as u16);
}

#[test]
fn large_chains_are_measured_without_overflow() {
    let (mut queue, mut memory, mut device) = setup(4, false);
    let head = queue
        .add(
            &mut memory,
            &[writable(0x1000, u32::MAX), writable(0x2000, u32::MAX)],
        )
        .unwrap();
    device.complete(&mut memory, head.index(), u32::MAX);
    assert_eq!(
        queue.pop(&mut memory).unwrap(),
        Some(Completion {
            head,
            written: u32::MAX
        })
    );
}

// --- Périphérique hostile ----------------------------------------------

/// La file est cassée : elle refuse tout, sans toucher à la mémoire.
fn assert_broken(queue: &mut Queue<16>, memory: &mut Memory) {
    assert!(queue.is_broken());
    let stores = memory.stores;
    assert_eq!(
        queue.add(memory, &[readable(0x1000, 8)]).unwrap_err(),
        Error::Broken
    );
    assert_eq!(queue.pop(memory).unwrap_err(), Error::Broken);
    assert_eq!(queue.needs_notification(memory).unwrap_err(), Error::Broken);
    assert_eq!(
        queue.set_interrupts(memory, true).unwrap_err(),
        Error::Broken
    );
    assert_eq!(memory.stores, stores);
}

#[test]
fn used_index_beyond_what_is_in_flight_breaks_the_queue() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    device.set_used_index(&mut memory, 2);
    assert_eq!(queue.pop(&mut memory).unwrap_err(), Error::UsedIndex);
    assert_broken(&mut queue, &mut memory);
}

#[test]
fn used_index_going_backwards_breaks_the_queue() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    let head = queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    device.complete(&mut memory, head.index(), 0);
    queue.pop(&mut memory).unwrap().unwrap();
    queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    device.set_used_index(&mut memory, 0);
    assert_eq!(queue.pop(&mut memory).unwrap_err(), Error::UsedIndex);
    assert_broken(&mut queue, &mut memory);
}

#[test]
fn used_index_without_anything_in_flight_breaks_the_queue() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    device.push_used(&mut memory, 0, 0);
    assert_eq!(queue.pop(&mut memory).unwrap_err(), Error::UsedIndex);
    assert_broken(&mut queue, &mut memory);
}

#[test]
fn used_identifier_outside_the_queue_breaks_it() {
    for id in [8, 9, 0xFFFF, 0x0001_0000, u32::MAX] {
        let (mut queue, mut memory, mut device) = setup(8, false);
        queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
        device.push_used(&mut memory, id, 0);
        assert_eq!(
            queue.pop(&mut memory).unwrap_err(),
            Error::UsedId,
            "identifiant {id:#x}"
        );
        assert_broken(&mut queue, &mut memory);
    }
}

#[test]
fn used_identifier_of_a_free_descriptor_breaks_the_queue() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    let head = queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    let free = (head.index() + 3) % 8;
    device.push_used(&mut memory, u32::from(free), 0);
    assert_eq!(queue.pop(&mut memory).unwrap_err(), Error::UsedId);
    assert_broken(&mut queue, &mut memory);
}

#[test]
fn used_identifier_inside_a_chain_breaks_the_queue() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    queue
        .add(
            &mut memory,
            &[
                readable(0x1000, 8),
                writable(0x2000, 8),
                writable(0x3000, 8),
            ],
        )
        .unwrap();
    let request = device.take(&memory).unwrap();
    // Le deuxième descripteur de la chaîne, lu dans la table : pas une tête.
    let second = memory.u16_at(queue.layout().descriptors() + 16 * u32::from(request.head) + 14);
    assert_ne!(second, request.head);
    device.push_used(&mut memory, u32::from(second), 0);
    assert_eq!(queue.pop(&mut memory).unwrap_err(), Error::UsedId);
    assert_broken(&mut queue, &mut memory);
}

#[test]
fn head_returned_twice_breaks_the_queue() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    let a = queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    queue.add(&mut memory, &[writable(0x2000, 8)]).unwrap();
    device.complete(&mut memory, a.index(), 8);
    device.complete(&mut memory, a.index(), 8);
    assert_eq!(
        queue.pop(&mut memory).unwrap(),
        Some(Completion {
            head: a,
            written: 8
        })
    );
    assert_eq!(queue.pop(&mut memory).unwrap_err(), Error::UsedId);
    assert_broken(&mut queue, &mut memory);
}

#[test]
fn written_length_beyond_the_writable_buffers_breaks_the_queue() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    let head = queue
        .add(
            &mut memory,
            &[
                readable(0x1000, 4096),
                writable(0x2000, 8),
                writable(0x3000, 8),
            ],
        )
        .unwrap();
    // 16 octets inscriptibles : 17 est un mensonge, même si la chaîne en
    // compte 4 112.
    device.complete(&mut memory, head.index(), 17);
    assert_eq!(queue.pop(&mut memory).unwrap_err(), Error::UsedLength);
    assert_broken(&mut queue, &mut memory);
}

#[test]
fn written_length_up_to_the_writable_buffers_is_accepted() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    let full = queue
        .add(
            &mut memory,
            &[
                readable(0x1000, 4096),
                writable(0x2000, 8),
                writable(0x3000, 8),
            ],
        )
        .unwrap();
    let read_only = queue.add(&mut memory, &[readable(0x1000, 4096)]).unwrap();
    device.complete(&mut memory, full.index(), 16);
    device.complete(&mut memory, read_only.index(), 0);
    assert_eq!(queue.pop(&mut memory).unwrap().unwrap().written, 16);
    assert_eq!(queue.pop(&mut memory).unwrap().unwrap().written, 0);
}

#[test]
fn read_only_chain_cannot_be_written() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    let head = queue.add(&mut memory, &[readable(0x1000, 4096)]).unwrap();
    device.complete(&mut memory, head.index(), 1);
    assert_eq!(queue.pop(&mut memory).unwrap_err(), Error::UsedLength);
}

#[test]
fn scribbled_descriptors_and_available_ring_change_nothing() {
    let (mut queue, mut memory, mut device) = setup(8, false);
    let a = queue
        .add(&mut memory, &[readable(0x1000, 8), writable(0x2000, 8)])
        .unwrap();
    let b = queue.add(&mut memory, &[writable(0x3000, 8)]).unwrap();
    device.take(&memory).unwrap();
    device.take(&memory).unwrap();
    // Le périphérique écrase ce que le pilote a écrit : chaînes, index.
    device.scribble_descriptors(&mut memory, || 0xFF);
    device.scribble_available(&mut memory, || 0xFF);
    device.complete(&mut memory, b.index(), 8);
    device.complete(&mut memory, a.index(), 8);
    assert_eq!(queue.pop(&mut memory).unwrap().unwrap().head, b);
    assert_eq!(queue.pop(&mut memory).unwrap().unwrap().head, a);
    assert_eq!((queue.free(), queue.in_flight()), (8, 0));
    // La liste libre, tenue en privé, est intacte : huit tampons repartent,
    // et l'index publié est celui du pilote, pas celui qui a été écrasé.
    let chain = [writable(0x4000, 8); 8];
    queue.add(&mut memory, &chain).unwrap();
    assert_eq!(device.available_index(&memory), 3);
    assert_eq!(device.take(&memory).unwrap().buffers.len(), 8);
}

#[test]
fn memory_fault_breaks_the_queue() {
    let (mut queue, mut memory, _) = setup(8, false);
    memory.failing = true;
    assert_eq!(
        queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap_err(),
        Error::Memory
    );
    memory.failing = false;
    assert_broken(&mut queue, &mut memory);

    let (mut queue, mut memory, _) = setup(8, false);
    memory.failing = true;
    assert_eq!(queue.pop(&mut memory).unwrap_err(), Error::Memory);
    assert!(queue.is_broken());

    // Une zone trop courte pour la file.
    let mut queue = Queue::<16>::new(16, false).unwrap();
    let mut memory = Memory::new(&Layout::new(8).unwrap());
    assert_eq!(queue.initialize(&mut memory).unwrap_err(), Error::Memory);
    assert!(queue.is_broken());
}

// --- Événements --------------------------------------------------------

#[test]
fn notification_follows_the_device_flag_without_event_index() {
    let (mut queue, mut memory, device) = setup(8, false);
    // Rien de neuf : rien à signaler.
    assert!(!queue.needs_notification(&mut memory).unwrap());
    queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    assert!(queue.needs_notification(&mut memory).unwrap());
    // Déjà signalé.
    assert!(!queue.needs_notification(&mut memory).unwrap());
    // Le périphérique demande de ne pas être réveillé.
    device.set_used_flags(&mut memory, 1);
    queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    assert!(!queue.needs_notification(&mut memory).unwrap());
}

#[test]
fn notification_follows_the_event_index() {
    let (mut queue, mut memory, device) = setup(8, true);
    // Le périphérique veut être réveillé quand l'index dépasse 2 ; le
    // drapeau, lui, ne compte plus.
    device.set_available_event(&mut memory, 2);
    device.set_used_flags(&mut memory, 1);
    queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    // Index 2 : l'événement 2 n'est pas franchi.
    assert!(!queue.needs_notification(&mut memory).unwrap());
    queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    // Index 3 : franchi.
    assert!(queue.needs_notification(&mut memory).unwrap());
    queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    // Index 4 : l'événement 2 est derrière, déjà signalé.
    assert!(!queue.needs_notification(&mut memory).unwrap());
}

#[test]
fn a_batch_that_crosses_the_event_index_is_notified_once() {
    let (mut queue, mut memory, device) = setup(8, true);
    device.set_available_event(&mut memory, 1);
    for _ in 0..4 {
        queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
    }
    assert!(queue.needs_notification(&mut memory).unwrap());
    assert!(!queue.needs_notification(&mut memory).unwrap());
}

#[test]
fn interrupts_are_suppressed_by_the_flag_without_event_index() {
    let (mut queue, mut memory, device) = setup(8, false);
    assert_eq!(device.available_flags(&memory), 0);
    queue.set_interrupts(&mut memory, false).unwrap();
    assert_eq!(device.available_flags(&memory), 1);
    queue.set_interrupts(&mut memory, true).unwrap();
    assert_eq!(device.available_flags(&memory), 0);
}

#[test]
fn interrupts_are_requested_by_used_event_with_event_index() {
    let (mut queue, mut memory, mut device) = setup(8, true);
    for _ in 0..3 {
        let head = queue.add(&mut memory, &[writable(0x1000, 8)]).unwrap();
        device.complete(&mut memory, head.index(), 0);
    }
    queue.pop(&mut memory).unwrap().unwrap();
    // Chaque retour demande une interruption pour le suivant.
    assert_eq!(device.used_event(&memory), 1);
    queue.set_interrupts(&mut memory, false).unwrap();
    queue.pop(&mut memory).unwrap().unwrap();
    // Interruptions coupées : used_event reste en arrière, le drapeau
    // n'est pas utilisé.
    assert_eq!(device.used_event(&memory), 1);
    assert_eq!(device.available_flags(&memory), 0);
    queue.set_interrupts(&mut memory, true).unwrap();
    assert_eq!(device.used_event(&memory), 2);
    queue.pop(&mut memory).unwrap().unwrap();
    assert_eq!(device.used_event(&memory), 3);
}
