//! Le pilote xHCI contre un contrôleur simulé, honnête puis défaillant.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_banc::xhci::{DMA_BASE, Sim, Usb};
use quartz_essai::{XorShift, campaign};
use quartz_usb::boot::{Key, Pointer};
use quartz_xhci::{Controller, Error, Event, Host, Identity, Note, PAGES, Presence, Step};

fn poll(controller: &mut Controller, sim: &mut Sim) -> Vec<Event> {
    let mut events = Vec::new();
    controller
        .poll(sim, &mut |event| events.push(event))
        .unwrap();
    events
}

fn started(sim: &mut Sim) -> Controller {
    Controller::start(sim).unwrap()
}

fn attached(port: u8, keyboard: bool, pointer: bool) -> Event {
    Event::Note(Note::Attached {
        port,
        keyboard,
        pointer,
    })
}

fn failed(port: u8, step: Step) -> Event {
    Event::Note(Note::Failed { port, step })
}

fn key(usage: u8, pressed: bool) -> Event {
    Event::Key(Key { usage, pressed })
}

fn pointer(dx: i16, dy: i16, wheel: i8, buttons: u8) -> Event {
    Event::Pointer(Pointer {
        dx,
        dy,
        wheel,
        buttons,
    })
}

/// Un pilote qui va mourir arrête d'abord son contrôleur et le remet à
/// zéro : avec Basalte 0.33.0, la mort de sa mémoire DMA retire la
/// fonction de l'IOMMU, et un contrôleur encore en marche, ou dont un
/// emplacement vit encore, y verrait ses accès bloqués.
#[test]
fn a_halted_controller_stops_running() {
    let mut sim = Sim::new();
    let mut controller = started(&mut sim);
    // Un clavier servi : un emplacement, ses anneaux, des transferts en
    // attente que le contrôleur remplirait.
    sim.plug(1, Usb::keyboard());
    assert_eq!(poll(&mut controller, &mut sim), [attached(1, true, false)]);
    assert!(sim.running());
    assert_eq!(sim.slots_in_use(), 1);
    assert!(sim.addresses_held().iter().all(|address| *address != 0));
    assert!(controller.halt(&mut sim));
    assert!(!sim.running());
    // Arrêté puis remis à zéro : plus aucun emplacement, plus aucune
    // adresse du pilote (contextes, commandes, événements)…
    assert_eq!(sim.resets(), 2);
    assert_eq!(sim.slots_in_use(), 0);
    assert_eq!(sim.addresses_held(), [0, 0, 0]);
    // … et un clavier qui parle ne fait plus rien écrire dans la mémoire
    // DMA : rien qu'un IOMMU aurait à bloquer.
    let writes = sim.device_writes;
    sim.report(1, 0x81, &[0, 0, 4, 0, 0, 0, 0, 0]);
    assert_eq!(sim.device_writes, writes);
}

#[test]
fn the_controller_is_reset_configured_and_started() {
    let mut sim = Sim::new();
    let controller = started(&mut sim);
    assert!(sim.running());
    assert_eq!(sim.resets(), 1);
    assert_eq!(controller.ports(), 4);
    assert_eq!(controller.presence(), Presence::default());
    assert_eq!(sim.ports_cut, 0);
}

#[test]
fn the_controller_is_taken_from_the_firmware() {
    let mut sim = Sim::new().with_firmware();
    started(&mut sim);
    let (ownership, control) = sim.legacy();
    assert_eq!(ownership & (1 << 16 | 1 << 24), 1 << 24);
    // Validations d'interruption de gestion coupées, états effacés.
    assert_eq!(control & (1 | 1 << 4 | 7 << 13 | 7 << 29), 0);
    // Un micrologiciel qui ne rend rien ne retient pas le pilote.
    let mut sim = Sim::new().with_firmware();
    sim.faults.firmware_keeps = true;
    started(&mut sim);
    assert!((1000..1100).contains(&sim.pauses), "{}", sim.pauses);
}

#[test]
fn a_controller_that_cannot_be_driven_is_refused() {
    let refused = |change: &dyn Fn(&mut Sim)| {
        let mut sim = Sim::new();
        change(&mut sim);
        let result = Controller::start(&mut sim).map(|_| ());
        assert!(sim.pauses < 1200, "attente non bornée : {}", sim.pauses);
        result
    };
    assert_eq!(
        refused(&|sim| sim.faults.never_halts = true),
        Err(Error::Halt)
    );
    assert_eq!(
        refused(&|sim| sim.faults.reset_stuck = true),
        Err(Error::Reset)
    );
    assert_eq!(
        refused(&|sim| sim.scratch = 257),
        Err(Error::Scratchpad(257))
    );
    assert_eq!(refused(&|sim| sim.ports = 0), Err(Error::Registers));
    assert_eq!(refused(&|sim| sim.max_slots = 0), Err(Error::Registers));
    assert_eq!(
        refused(&|sim| {
            sim.base = 1 << 32;
            sim.ac64 = false;
        }),
        Err(Error::Address)
    );
    // Les mêmes pages, hautes, avec un contrôleur à 64 bits : accepté.
    assert_eq!(refused(&|sim| sim.base = 1 << 40), Ok(()));
    assert_eq!(refused(&|sim| sim.scratch = 256), Ok(()));
}

#[test]
fn a_mouse_plugged_before_the_start_is_served() {
    let mut sim = Sim::new();
    sim.plug(2, Usb::mouse());
    let mut controller = started(&mut sim);
    assert_eq!(poll(&mut controller, &mut sim), [attached(2, false, true)]);
    assert_eq!(
        controller.presence(),
        Presence {
            keyboard: false,
            pointer: true
        }
    );
    // Configuration choisie, puis protocole de démarrage demandé.
    let requests = &sim.devices[&2].requests;
    assert_eq!(
        requests[requests.len() - 2..],
        [[0, 9, 1, 0, 0, 0, 0, 0], [0x21, 0x0B, 0, 0, 0, 0, 0, 0]]
    );
    sim.report(2, 0x81, &[1, 7, 5, 0]);
    sim.report(2, 0x81, &[1, 0, 0, 0]); // rien n'a changé : rien n'est rendu
    sim.report(2, 0x81, &[0, 0, 0, 0xFF]);
    assert_eq!(
        poll(&mut controller, &mut sim),
        [pointer(7, -5, 0, 1), pointer(0, 0, -1, 0)]
    );
    assert_eq!(sim.ports_cut, 0);
    assert!(sim.interrupts > 0);
}

#[test]
fn a_keyboard_plugged_later_is_served_and_released_when_unplugged() {
    let mut sim = Sim::new();
    let mut controller = started(&mut sim);
    assert_eq!(poll(&mut controller, &mut sim), []);
    sim.plug(1, Usb::keyboard());
    assert_eq!(poll(&mut controller, &mut sim), [attached(1, true, false)]);
    sim.report(1, 0x81, &[2, 0, 4, 0, 0, 0, 0, 0]);
    assert_eq!(
        poll(&mut controller, &mut sim),
        [key(0xE1, true), key(4, true)]
    );
    sim.unplug(1);
    assert_eq!(
        poll(&mut controller, &mut sim),
        [
            key(0xE1, false),
            key(4, false),
            Event::Note(Note::Detached { port: 1 })
        ]
    );
    assert_eq!(controller.presence(), Presence::default());
    assert_eq!(sim.slots_in_use(), 0);
    // Rebranché : servi de nouveau.
    sim.plug(1, Usb::keyboard());
    assert_eq!(poll(&mut controller, &mut sim), [attached(1, true, false)]);
}

#[test]
fn a_receiver_with_a_keyboard_and_a_mouse_serves_both() {
    let mut sim = Sim::new();
    sim.wide = true; // contextes de 64 octets
    let mut controller = started(&mut sim);
    sim.plug(3, Usb::combo());
    assert_eq!(poll(&mut controller, &mut sim), [attached(3, true, true)]);
    sim.report(3, 0x82, &[4, 0xFF, 0, 0]);
    sim.report(3, 0x81, &[0, 0, 0x2C, 0, 0, 0, 0, 0]);
    let mut events = poll(&mut controller, &mut sim);
    events.sort_by_key(|event| matches!(event, Event::Key(_)));
    assert_eq!(events, [pointer(-1, 0, 0, 4), key(0x2C, true)]);
    // Retiré bouton tenu : le bouton est relâché.
    sim.unplug(3);
    let events = poll(&mut controller, &mut sim);
    assert!(events.contains(&pointer(0, 0, 0, 0)));
    assert!(events.contains(&key(0x2C, false)));
}

#[test]
fn each_report_goes_to_the_device_it_came_from() {
    let mut sim = Sim::new();
    sim.plug(1, Usb::mouse());
    sim.plug(2, Usb::keyboard());
    sim.plug(4, Usb::mouse());
    let mut controller = started(&mut sim);
    assert_eq!(poll(&mut controller, &mut sim).len(), 3);
    sim.report(2, 0x81, &[0, 0, 5, 0, 0, 0, 0, 0]);
    sim.report(4, 0x81, &[2, 0, 0, 0]);
    sim.report(1, 0x81, &[0, 9, 0, 0]);
    assert_eq!(
        poll(&mut controller, &mut sim),
        [key(5, true), pointer(0, 0, 0, 2), pointer(9, 0, 0, 0)]
    );
    // Les boutons se tiennent par périphérique : le même paquet de la
    // souris du port 4 ne dit rien de neuf, celle du port 1 si.
    sim.report(4, 0x81, &[2, 0, 0, 0]);
    sim.report(1, 0x81, &[2, 0, 0, 0]);
    assert_eq!(poll(&mut controller, &mut sim), [pointer(0, 0, 0, 2)]);
}

#[test]
fn a_device_says_who_it_is_before_what_becomes_of_it() {
    let mut sim = Sim::new();
    let mut controller = started(&mut sim);
    let identified = |port, vendor, product, class| {
        Event::Note(Note::Identified {
            port,
            identity: Identity {
                vendor,
                product,
                class,
                subclass: 0,
                protocol: 0,
            },
        })
    };
    // Une souris qui dit son nom, puis une clé qui dit le sien et n'est
    // pas servie ; un clavier sans nom (fabricant nul) n'en reçoit pas, et
    // ne reçoit pas non plus celui du périphérique d'avant.
    let mut mouse = Usb::mouse();
    mouse.device[8..12].copy_from_slice(&[0x34, 0x12, 0xCD, 0xAB]);
    sim.plug(2, mouse);
    assert_eq!(
        poll(&mut controller, &mut sim),
        [identified(2, 0x1234, 0xABCD, 0), attached(2, false, true)]
    );
    let mut storage = Usb::storage();
    storage.device[4] = 8;
    storage.device[8..12].copy_from_slice(&[0x01, 0x00, 0x02, 0x00]);
    sim.plug(4, storage);
    assert_eq!(
        poll(&mut controller, &mut sim),
        [
            identified(4, 1, 2, 8),
            Event::Note(Note::Ignored { port: 4 })
        ]
    );
    sim.plug(1, Usb::keyboard());
    assert_eq!(poll(&mut controller, &mut sim), [attached(1, true, false)]);
}

#[test]
fn a_short_device_descriptor_never_borrows_the_name_of_the_device_before() {
    let mut sim = Sim::new();
    let mut controller = started(&mut sim);
    let mut mouse = Usb::mouse();
    mouse.device[8..12].copy_from_slice(&[0x34, 0x12, 0xCD, 0xAB]);
    sim.plug(2, mouse);
    assert_eq!(poll(&mut controller, &mut sim).len(), 2);
    sim.unplug(2);
    poll(&mut controller, &mut sim);
    // Le suivant prend la même place et ne rend que huit octets de son
    // descripteur : les dix autres ne sont pas ceux de la souris.
    let mut keyboard = Usb::keyboard();
    keyboard.device[8..12].copy_from_slice(&[0x78, 0x56, 1, 0]);
    keyboard.device_bytes = 8;
    sim.plug(2, keyboard);
    assert_eq!(poll(&mut controller, &mut sim), [attached(2, true, false)]);
}

#[test]
fn a_device_without_a_boot_interface_is_left_alone_until_unplugged() {
    let mut sim = Sim::new();
    let mut controller = started(&mut sim);
    sim.plug(4, Usb::storage());
    assert_eq!(
        poll(&mut controller, &mut sim),
        [Event::Note(Note::Ignored { port: 4 })]
    );
    assert_eq!(sim.slots_in_use(), 0);
    let asked = sim.devices[&4].requests.len();
    assert_eq!(poll(&mut controller, &mut sim), []);
    assert_eq!(sim.devices[&4].requests.len(), asked);
    // Il s'en va : le pilote le dit, pour qui tient la liste de ce qui
    // est branché.
    sim.unplug(4);
    assert_eq!(
        poll(&mut controller, &mut sim),
        [Event::Note(Note::Gone { port: 4 })]
    );
    assert_eq!(poll(&mut controller, &mut sim), []);
    sim.plug(4, Usb::storage());
    assert_eq!(
        poll(&mut controller, &mut sim),
        [Event::Note(Note::Ignored { port: 4 })]
    );
    sim.unplug(4);
    sim.plug(4, Usb::mouse());
    assert_eq!(
        poll(&mut controller, &mut sim),
        [
            Event::Note(Note::Gone { port: 4 }),
            attached(4, false, true)
        ]
    );
}

#[test]
fn a_full_speed_device_tells_its_control_packet_size() {
    for size in [64, 8, 16] {
        let mut sim = Sim::new();
        let mut controller = started(&mut sim);
        let mut usb = Usb::mouse();
        usb.speed = 1;
        usb.device[7] = size;
        sim.plug(1, usb);
        assert_eq!(poll(&mut controller, &mut sim), [attached(1, false, true)]);
        assert_eq!(sim.packet0(1), Some(u32::from(size)));
    }
    // Un port USB 3 est actif sans remise à zéro ; paquets de 512 octets.
    let mut sim = Sim::new();
    let mut controller = started(&mut sim);
    let mut usb = Usb::keyboard();
    usb.speed = 4;
    usb.usb3 = true;
    sim.plug(2, usb);
    assert_eq!(poll(&mut controller, &mut sim), [attached(2, true, false)]);
    assert_eq!(sim.packet0(2), Some(512));
}

#[test]
fn a_device_that_fails_is_given_up_and_its_slot_returned() {
    let attempt = |change: &dyn Fn(&mut Sim, &mut Usb)| {
        let mut sim = Sim::new();
        let mut controller = started(&mut sim);
        let mut usb = Usb::mouse();
        change(&mut sim, &mut usb);
        sim.plug(1, usb);
        let before = sim.pauses;
        let events = poll(&mut controller, &mut sim);
        assert!(sim.pauses - before < 2500, "attente non bornée");
        assert_eq!(sim.slots_in_use(), 0);
        // Abandonné : pas de nouvel essai tant qu'il reste branché.
        assert_eq!(poll(&mut controller, &mut sim), []);
        events
    };
    assert_eq!(
        attempt(&|sim, _| sim.faults.dead_port = Some(1)),
        [failed(1, Step::Reset)]
    );
    assert_eq!(
        attempt(&|sim, _| sim.faults.mute = true),
        [failed(1, Step::Slot)]
    );
    assert_eq!(
        attempt(&|sim, _| sim.faults.refuse = Some(11)),
        [failed(1, Step::Address)]
    );
    assert_eq!(
        attempt(&|sim, _| sim.faults.refuse = Some(12)),
        [failed(1, Step::Configuration)]
    );
    assert_eq!(
        attempt(&|_, usb| usb.stall = Some(6)),
        [failed(1, Step::Descriptor)]
    );
    assert_eq!(
        attempt(&|_, usb| usb.stall = Some(9)),
        [failed(1, Step::Configuration)]
    );
    assert_eq!(
        attempt(&|_, usb| usb.config[2] = 5),
        [failed(1, Step::Descriptor)]
    );
    assert_eq!(
        attempt(&|_, usb| usb.config[9] = 0),
        [failed(1, Step::Descriptor)]
    );
}

#[test]
fn a_device_that_refuses_the_boot_protocol_is_served_anyway() {
    let mut sim = Sim::new();
    let mut controller = started(&mut sim);
    let mut usb = Usb::mouse();
    usb.stall = Some(0x0B);
    sim.plug(1, usb);
    assert_eq!(poll(&mut controller, &mut sim), [attached(1, false, true)]);
}

#[test]
fn nine_input_devices_do_not_fit() {
    let mut sim = Sim::new();
    sim.ports = 12;
    sim.max_slots = 16;
    let mut controller = started(&mut sim);
    for port in 1..=9 {
        sim.plug(port, Usb::mouse());
    }
    let events = poll(&mut controller, &mut sim);
    assert_eq!(events.len(), 9);
    assert_eq!(events[8], failed(9, Step::Room));
    assert_eq!(sim.slots_in_use(), 8);
}

#[test]
fn the_rings_wrap_without_losing_a_report() {
    let mut sim = Sim::new();
    sim.plug(1, Usb::mouse());
    let mut controller = started(&mut sim);
    poll(&mut controller, &mut sim);
    for round in 0..700u32 {
        let dx = (round % 100 + 1) as u8;
        sim.report(1, 0x81, &[0, dx, 0, 0]);
        if round % 3 == 0 {
            sim.report(1, 0x81, &[0, 1, 1, 0]);
        }
        let events = poll(&mut controller, &mut sim);
        assert_eq!(
            events.len(),
            if round % 3 == 0 { 2 } else { 1 },
            "tour {round}"
        );
        assert!(matches!(events[0], Event::Pointer(p) if p.dx == i16::from(dx)));
    }
}

#[test]
fn a_transfer_error_gives_the_device_up_until_it_is_plugged_again() {
    let mut sim = Sim::new();
    sim.plug(1, Usb::keyboard());
    let mut controller = started(&mut sim);
    poll(&mut controller, &mut sim);
    sim.report(1, 0x81, &[0, 0, 4, 0, 0, 0, 0, 0]);
    poll(&mut controller, &mut sim);
    // Erreur de transaction sur le point de terminaison 1 entrant (dci 3)
    // de l'emplacement 1.
    sim.post([0, 0, 4 << 24, 32 << 10 | 3 << 16 | 1 << 24]);
    assert_eq!(
        poll(&mut controller, &mut sim),
        [
            key(4, false),
            Event::Note(Note::Detached { port: 1 }),
            failed(1, Step::Transfer)
        ]
    );
    assert_eq!(controller.presence(), Presence::default());
    assert_eq!(poll(&mut controller, &mut sim), []);
    sim.unplug(1);
    sim.plug(1, Usb::keyboard());
    assert_eq!(
        poll(&mut controller, &mut sim),
        [
            Event::Note(Note::Gone { port: 1 }),
            attached(1, true, false)
        ]
    );
}

#[test]
fn events_the_driver_did_not_ask_for_are_ignored() {
    let mut sim = Sim::new();
    sim.plug(1, Usb::mouse());
    let mut controller = started(&mut sim);
    poll(&mut controller, &mut sim);
    for trb in [
        [0, 0, 1 << 24, 32 << 10 | 3 << 16 | 9 << 24], // emplacement inconnu
        [0, 0, 1 << 24, 32 << 10 | 5 << 16 | 1 << 24], // point de terminaison inconnu
        [0, 0, 1 << 24, 33 << 10 | 1 << 24],           // fin d'une commande jamais lancée
        [0, 0, 0, 63 << 10],
    ] {
        sim.post(trb);
    }
    assert_eq!(poll(&mut controller, &mut sim), []);
    // Le rapport d'après arrive encore.
    sim.report(1, 0x81, &[0, 3, 0, 0]);
    assert_eq!(poll(&mut controller, &mut sim), [pointer(3, 0, 0, 0)]);
}

#[test]
fn a_controller_that_stops_on_an_error_ends_the_driver() {
    let mut sim = Sim::new();
    let mut controller = started(&mut sim);
    sim.raise(1 << 2);
    assert_eq!(controller.poll(&mut sim, &mut |_| {}), Err(Error::Fatal));
}

#[test]
fn fuzz_an_honest_controller_under_random_plugs_and_reports() {
    campaign("xhci-honnete", |rng| {
        let mut sim = Sim::new();
        sim.wide = rng.chance(1, 2);
        sim.scratch = rng.below(6) as u32;
        let mut controller = started(&mut sim);
        let mut plugged = [false; 5];
        // Sous Miri, moitié moins d'événements par cas : l'essai y tient
        // sous 150 s (156 s mesurées avec 24).
        for _ in 0..rng.below(if cfg!(miri) { 12 } else { 24 }) {
            let port = rng.below(4) as u8 + 1;
            match rng.below(5) {
                0 if !plugged[usize::from(port)] => {
                    let mut usb = [Usb::mouse(), Usb::keyboard(), Usb::combo(), Usb::storage()]
                        [rng.index(4)]
                    .clone();
                    usb.speed = rng.below(4) as u32 + 1;
                    usb.usb3 = usb.speed == 4;
                    sim.plug(port, usb);
                    plugged[usize::from(port)] = true;
                }
                1 if plugged[usize::from(port)] => {
                    sim.unplug(port);
                    plugged[usize::from(port)] = false;
                }
                2 | 3 => {
                    let mut report = vec![0u8; rng.index(9)];
                    rng.fill(&mut report);
                    sim.report(port, 0x81 + rng.below(2) as u8, &report);
                }
                _ => {}
            }
            if rng.chance(2, 3) {
                let before = sim.accesses;
                controller.poll(&mut sim, &mut |_| {}).unwrap();
                assert!(sim.accesses - before < 200_000);
            }
        }
        controller.poll(&mut sim, &mut |_| {}).unwrap();
        controller.poll(&mut sim, &mut |_| {}).unwrap();
        // À la fin, la présence est celle de ce qui est branché.
        let has = |protocol: u8| {
            sim.devices
                .values()
                .any(|usb| usb.config.windows(4).any(|w| w == [3, 1, protocol, 0]))
        };
        assert_eq!(
            controller.presence(),
            Presence {
                keyboard: has(1),
                pointer: has(2)
            }
        );
        assert_eq!(sim.ports_cut, 0);
    });
}

/// Hôte qui répond n'importe quoi : il ne vérifie que les bornes.
struct Chaos<'a> {
    rng: &'a mut XorShift,
    accesses: usize,
    pauses: usize,
}

impl Host for Chaos<'_> {
    fn read(&mut self, offset: u32) -> u32 {
        self.accesses += 1;
        assert!(offset.is_multiple_of(4));
        match (offset, self.rng.below(4)) {
            // Souvent plausible : sinon rien ne dépasse la première étape.
            (0x00, 0..=2) => 0x0100_0020,
            (0x04, 0..=2) => 0x0300_0108,
            (0x08, 0..=2) => 0,
            (0x10, 0..=2) => 1,
            (0x14, 0..=2) => 0x2000,
            (0x18, 0..=2) => 0x1000,
            (_, 0) => 0,
            (_, 1) => u32::MAX,
            _ => self.rng.next_u32(),
        }
    }

    fn write(&mut self, offset: u32, _: u32) {
        self.accesses += 1;
        assert!(offset.is_multiple_of(4));
    }

    fn physical(&mut self, page: usize) -> u64 {
        assert!(page < PAGES);
        DMA_BASE + page as u64 * 4096
    }

    fn load(&mut self, page: usize, offset: usize) -> u32 {
        self.accesses += 1;
        assert!(page < PAGES && offset < 4096 && offset.is_multiple_of(4));
        if self.rng.chance(1, 3) {
            0
        } else {
            self.rng.next_u32()
        }
    }

    fn store(&mut self, page: usize, offset: usize, _: u32) {
        self.accesses += 1;
        assert!(page < PAGES && offset < 4096 && offset.is_multiple_of(4));
    }

    fn pause(&mut self) {
        self.pauses += 1;
    }
}

#[test]
fn fuzz_a_hostile_controller_never_panics_and_is_served_in_bounded_work() {
    campaign("xhci-hostile", |rng| {
        let mut chaos = Chaos {
            rng,
            accesses: 0,
            pauses: 0,
        };
        let Ok(mut controller) = Controller::start(&mut chaos) else {
            assert!(chaos.pauses < 2200 && chaos.accesses < 600_000);
            return;
        };
        for _ in 0..2 {
            let (accesses, pauses) = (chaos.accesses, chaos.pauses);
            let _ = controller.poll(&mut chaos, &mut |_| {});
            assert!(chaos.pauses - pauses < 255 * 12 * 1300);
            assert!(
                chaos.accesses - accesses < 50_000_000,
                "{}",
                chaos.accesses - accesses
            );
        }
    });
}
