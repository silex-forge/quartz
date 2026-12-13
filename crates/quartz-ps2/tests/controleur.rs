//! Contrôleur i8042 : mise en service face à un contrôleur simulé honnête,
//! muet, bavard, bloqué, menteur ; tri des octets reçus.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use std::collections::VecDeque;

use quartz_essai::{XorShift, campaign};
use quartz_ps2::controller::{
    Byte, DRAIN_MAX, Devices, Error, Fault, Port, SENDS, Source, initialize, poll, send,
};
use quartz_ps2::driver::{Driver, Event, PUMP_MAX};
use quartz_ps2::keyboard::Transition;
use quartz_ps2::mouse::Protocol;
use quartz_ps2::{Key, mouse};

/// Appels aux ports (attentes comprises) au plus pour une mise en service,
/// quoi que réponde le contrôleur : la borne que tient la logique.
const MAX_OPERATIONS: usize = 40_000;

/// Ce que le pilote a écrit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    Command(u8),
    Data(u8),
}

#[derive(Debug, Clone, Default)]
struct SimKeyboard {
    scanning: bool,
    set: u8,
    awaiting_set: bool,
    /// Demandes de renvoi encore à faire avant d'accuser.
    resends: u32,
    /// Octets parasites émis avant chaque accusé.
    noise: Vec<u8>,
    /// Ce que rend l'autotest après une remise à zéro.
    self_test: u8,
    received: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
struct SimMouse {
    /// Identifiant le plus élevé que la souris sait prendre (0, 3 ou 4).
    best: u8,
    id: u8,
    /// Ce que rend l'autotest après une remise à zéro, s'il échoue.
    failed_test: Option<u8>,
    /// Identifiant rendu quel que soit l'état, pour mentir.
    forced_id: Option<u8>,
    rates: Vec<u8>,
    awaiting_rate: bool,
    reporting: bool,
    received: Vec<u8>,
}

/// Un i8042 simulé, honnête par défaut.
#[derive(Debug, Clone)]
struct Sim {
    config: u8,
    /// Octets à lire : (valeur, vient du second port).
    output: VecDeque<(u8, bool)>,
    /// Bits d'erreur ajoutés au statut du prochain octet lu.
    damage: u8,
    awaiting_config: bool,
    to_mouse: bool,
    dual: bool,
    self_test: u8,
    keyboard_port_test: u8,
    mouse_port_test: u8,
    keyboard: Option<SimKeyboard>,
    mouse: Option<SimMouse>,
    /// Le tampon d'entrée reste plein.
    stuck: bool,
    /// Le contrôleur ne répond à rien.
    mute: bool,
    /// Le tampon de sortie est toujours plein.
    chatty: bool,
    /// Accès refusé à partir de ce nombre d'appels.
    fault_after: Option<usize>,
    /// Statuts et données quelconques.
    hostile: Option<XorShift>,
    written: Vec<Written>,
    operations: usize,
    pauses: usize,
}

impl Sim {
    fn new() -> Self {
        Self {
            // Au démarrage : interruptions ouvertes, traduction en service.
            config: 0x47,
            output: VecDeque::new(),
            damage: 0,
            awaiting_config: false,
            to_mouse: false,
            dual: true,
            self_test: 0x55,
            keyboard_port_test: 0,
            mouse_port_test: 0,
            keyboard: Some(SimKeyboard {
                scanning: true,
                set: 2,
                self_test: 0xAA,
                ..SimKeyboard::default()
            }),
            mouse: Some(SimMouse {
                best: 3,
                ..SimMouse::default()
            }),
            stuck: false,
            mute: false,
            chatty: false,
            fault_after: None,
            hostile: None,
            written: Vec::new(),
            operations: 0,
            pauses: 0,
        }
    }

    fn step(&mut self) -> Result<(), Fault> {
        self.operations += 1;
        assert!(
            self.operations <= MAX_OPERATIONS,
            "mise en service sans fin"
        );
        match self.fault_after {
            Some(limit) if self.operations > limit => Err(Fault),
            _ => Ok(()),
        }
    }

    fn keyboard_receives(&mut self, byte: u8) {
        let Some(keyboard) = self.keyboard.as_mut() else {
            return;
        };
        // Horloge coupée : le clavier n'entend rien.
        if self.config & 0x10 != 0 {
            return;
        }
        keyboard.received.push(byte);
        for &noise in &keyboard.noise {
            self.output.push_back((noise, false));
        }
        if keyboard.resends > 0 {
            keyboard.resends -= 1;
            keyboard.received.pop();
            self.output.push_back((0xFE, false));
            return;
        }
        self.output.push_back((0xFA, false));
        if keyboard.awaiting_set {
            keyboard.awaiting_set = false;
            keyboard.set = byte;
            return;
        }
        match byte {
            0xFF => {
                keyboard.scanning = true;
                keyboard.set = 2;
                self.output.push_back((keyboard.self_test, false));
            }
            0xF0 => keyboard.awaiting_set = true,
            0xF4 => keyboard.scanning = true,
            0xF5 => keyboard.scanning = false,
            _ => {}
        }
    }

    fn mouse_receives(&mut self, byte: u8) {
        let Some(mouse) = self.mouse.as_mut() else {
            return;
        };
        if !self.dual || self.config & 0x20 != 0 {
            return;
        }
        mouse.received.push(byte);
        self.output.push_back((0xFA, true));
        if mouse.awaiting_rate {
            mouse.awaiting_rate = false;
            mouse.rates.push(byte);
            if mouse.rates.ends_with(&[200, 100, 80]) && mouse.best >= 3 && mouse.id == 0 {
                mouse.id = 3;
            } else if mouse.rates.ends_with(&[200, 200, 80]) && mouse.best >= 4 && mouse.id == 3 {
                mouse.id = 4;
            }
            return;
        }
        match byte {
            0xFF => {
                mouse.id = 0;
                mouse.rates.clear();
                mouse.reporting = false;
                self.output
                    .push_back((mouse.failed_test.unwrap_or(0xAA), true));
                self.output.push_back((0x00, true));
            }
            0xF2 => self
                .output
                .push_back((mouse.forced_id.unwrap_or(mouse.id), true)),
            0xF3 => mouse.awaiting_rate = true,
            0xF4 => mouse.reporting = true,
            _ => {}
        }
    }

    fn commands(&self) -> Vec<u8> {
        self.written
            .iter()
            .filter_map(|written| match written {
                Written::Command(byte) => Some(*byte),
                Written::Data(_) => None,
            })
            .collect()
    }
}

impl Port for Sim {
    fn status(&mut self) -> Result<u8, Fault> {
        self.step()?;
        if let Some(rng) = self.hostile.as_mut() {
            return Ok(rng.byte());
        }
        let mut status = 0;
        if self.chatty {
            status |= 0x01;
        } else if let Some(&(_, auxiliary)) = self.output.front() {
            status |= 0x01 | self.damage;
            if auxiliary {
                status |= 0x20;
            }
        }
        if self.stuck {
            status |= 0x02;
        }
        Ok(status)
    }

    fn data(&mut self) -> Result<u8, Fault> {
        self.step()?;
        if let Some(rng) = self.hostile.as_mut() {
            return Ok(rng.byte());
        }
        self.damage = 0;
        Ok(self.output.pop_front().map_or(0, |(byte, _)| byte))
    }

    fn write_data(&mut self, byte: u8) -> Result<(), Fault> {
        self.step()?;
        assert!(!self.stuck, "écriture dans un tampon plein");
        self.written.push(Written::Data(byte));
        if self.mute || self.hostile.is_some() {
            return Ok(());
        }
        if self.awaiting_config {
            self.awaiting_config = false;
            self.config = byte;
        } else if self.to_mouse {
            self.to_mouse = false;
            self.mouse_receives(byte);
        } else {
            self.keyboard_receives(byte);
        }
        Ok(())
    }

    fn write_command(&mut self, byte: u8) -> Result<(), Fault> {
        self.step()?;
        assert!(!self.stuck, "écriture dans un tampon plein");
        self.written.push(Written::Command(byte));
        if self.mute || self.hostile.is_some() {
            return Ok(());
        }
        match byte {
            0x20 => self.output.push_back((self.config, false)),
            0x60 => self.awaiting_config = true,
            0xA7 => self.config |= 0x20,
            0xA8 if self.dual => self.config &= !0x20,
            0xA9 => self.output.push_back((self.mouse_port_test, false)),
            0xAA => {
                self.output.push_back((self.self_test, false));
                // Comme certains contrôleurs réels : tout revient au départ.
                self.config = 0x77;
            }
            0xAB => self.output.push_back((self.keyboard_port_test, false)),
            0xAD => self.config |= 0x10,
            0xAE => self.config &= !0x10,
            0xD4 => self.to_mouse = true,
            _ => {}
        }
        Ok(())
    }

    fn pause(&mut self) {
        self.pauses += 1;
        self.operations += 1;
        assert!(
            self.operations <= MAX_OPERATIONS,
            "mise en service sans fin"
        );
    }
}

fn both(protocol: Protocol) -> Devices {
    Devices {
        keyboard: true,
        mouse: Some(protocol),
    }
}

#[test]
fn an_honest_controller_ends_with_keyboard_and_wheel_mouse_in_service() {
    let mut sim = Sim::new();
    assert_eq!(initialize(&mut sim), Ok(both(Protocol::Wheel)));
    // Interruptions des deux ports ouvertes, horloges rendues, traduction
    // coupée.
    assert_eq!(sim.config & 0x73, 0x03, "{:#04x}", sim.config);
    let keyboard = sim.keyboard.as_ref().unwrap();
    assert!(keyboard.scanning);
    assert_eq!(keyboard.set, 2);
    assert_eq!(keyboard.received, [0xFF, 0xF5, 0xF0, 2, 0xF4]);
    let mouse = sim.mouse.as_ref().unwrap();
    assert!(mouse.reporting);
    assert_eq!(mouse.id, 3);
    // Rien ne reste à lire, et aucune attente : le simulé répond aussitôt.
    assert!(sim.output.is_empty());
    assert_eq!(sim.pauses, 0);
}

#[test]
fn interrupts_and_translation_are_off_before_anything_else_is_asked() {
    let mut sim = Sim::new();
    initialize(&mut sim).unwrap();
    // Les deux ports sont fermés d'abord, puis la première configuration
    // écrite coupe les interruptions et la traduction.
    assert_eq!(
        sim.written[..2],
        [Written::Command(0xAD), Written::Command(0xA7)]
    );
    let first = sim
        .written
        .windows(2)
        .find_map(|pair| match pair {
            [Written::Command(0x60), Written::Data(config)] => Some(*config),
            _ => None,
        })
        .unwrap();
    assert_eq!(first & 0x43, 0);
    // La configuration est réécrite après l'autotest, qui l'a défaite.
    let self_test = sim
        .written
        .iter()
        .position(|&written| written == Written::Command(0xAA))
        .unwrap();
    assert_eq!(sim.written[self_test + 1], Written::Command(0x60));
    assert_eq!(sim.written[self_test + 2], Written::Data(first));
}

#[test]
fn the_mouse_protocol_follows_what_the_mouse_answers() {
    for (best, protocol) in [
        (0, Protocol::Standard),
        (3, Protocol::Wheel),
        (4, Protocol::FiveButton),
    ] {
        let mut sim = Sim::new();
        sim.mouse.as_mut().unwrap().best = best;
        assert_eq!(initialize(&mut sim), Ok(both(protocol)), "{best}");
        assert!(sim.mouse.as_ref().unwrap().reporting);
    }
}

#[test]
fn a_mouse_with_an_unknown_identifier_is_refused() {
    for id in [1, 2, 5, 0xAB, 0xFA, 0xFF] {
        let mut sim = Sim::new();
        sim.mouse.as_mut().unwrap().forced_id = Some(id);
        let devices = initialize(&mut sim).unwrap();
        assert_eq!(
            devices,
            Devices {
                keyboard: true,
                mouse: None
            },
            "{id:#x}"
        );
        // Ni interruption ni horloge pour le second port.
        assert_eq!(sim.config & 0x22, 0x20);
        assert!(!sim.mouse.as_ref().unwrap().reporting);
    }
}

#[test]
fn a_single_port_controller_never_talks_to_a_mouse() {
    let mut sim = Sim::new();
    sim.dual = false;
    assert_eq!(
        initialize(&mut sim),
        Ok(Devices {
            keyboard: true,
            mouse: None
        })
    );
    assert!(!sim.commands().contains(&0xD4));
    assert!(!sim.commands().contains(&0xA9));
    assert_eq!(sim.config & 0x53, 0x01);
}

#[test]
fn a_missing_device_is_reported_absent_after_a_bounded_wait() {
    let mut sim = Sim::new();
    sim.keyboard = None;
    assert_eq!(
        initialize(&mut sim),
        Ok(Devices {
            keyboard: false,
            mouse: Some(Protocol::Wheel)
        })
    );
    // Horloge du clavier coupée, pas d'interruption pour lui.
    assert_eq!(sim.config & 0x33, 0x12);
    assert!(sim.pauses > 0);
    // Un silence n'est pas une demande de renvoi : une seule remise à zéro
    // par port.
    let resets = sim
        .written
        .iter()
        .filter(|&&written| written == Written::Data(0xFF))
        .count();
    assert_eq!(resets, 2);

    let mut sim = Sim::new();
    sim.mouse = None;
    assert_eq!(
        initialize(&mut sim),
        Ok(Devices {
            keyboard: true,
            mouse: None
        })
    );
    assert_eq!(sim.config & 0x33, 0x21);

    let mut sim = Sim::new();
    sim.keyboard = None;
    sim.mouse = None;
    assert_eq!(
        initialize(&mut sim),
        Ok(Devices {
            keyboard: false,
            mouse: None
        })
    );
    assert_eq!(sim.config & 0x33, 0x30);
}

#[test]
fn a_device_that_fails_its_own_test_is_absent() {
    for answer in [0xFC, 0xFD, 0x00] {
        let mut sim = Sim::new();
        sim.keyboard.as_mut().unwrap().self_test = answer;
        let devices = initialize(&mut sim).unwrap();
        assert_eq!(
            devices,
            Devices {
                keyboard: false,
                mouse: Some(Protocol::Wheel)
            },
            "{answer:#x}"
        );
        assert_eq!(sim.keyboard.as_ref().unwrap().received, [0xFF]);

        let mut sim = Sim::new();
        sim.mouse.as_mut().unwrap().failed_test = Some(answer);
        let devices = initialize(&mut sim).unwrap();
        assert_eq!(
            devices,
            Devices {
                keyboard: true,
                mouse: None
            },
            "{answer:#x}"
        );
        assert_eq!(sim.mouse.as_ref().unwrap().received, [0xFF]);
    }
}

#[test]
fn a_port_that_fails_its_test_is_left_closed() {
    let mut sim = Sim::new();
    sim.keyboard_port_test = 0x01;
    let devices = initialize(&mut sim).unwrap();
    assert!(!devices.keyboard);
    assert!(sim.keyboard.as_ref().unwrap().received.is_empty());
    assert!(!sim.commands().contains(&0xAE));

    let mut sim = Sim::new();
    sim.mouse_port_test = 0x04;
    let devices = initialize(&mut sim).unwrap();
    assert_eq!(devices.mouse, None);
    assert!(sim.mouse.as_ref().unwrap().received.is_empty());
    assert!(!sim.commands().contains(&0xD4));
}

#[test]
fn a_failed_self_test_refuses_the_controller() {
    for answer in [0x00, 0xFC, 0x54, 0xFF] {
        let mut sim = Sim::new();
        sim.self_test = answer;
        assert_eq!(initialize(&mut sim), Err(Error::SelfTest(answer)));
        // Rien n'a été dit aux périphériques, aucun port rouvert.
        assert!(sim.keyboard.as_ref().unwrap().received.is_empty());
        assert!(!sim.commands().contains(&0xAE));
        assert!(!sim.commands().contains(&0xD4));
    }
}

#[test]
fn a_mute_controller_is_refused_after_a_bounded_wait() {
    let mut sim = Sim::new();
    sim.mute = true;
    assert_eq!(initialize(&mut sim), Err(Error::Silent));
    assert_eq!(sim.pauses, 100);
}

#[test]
fn a_stuck_input_buffer_is_refused_without_writing() {
    let mut sim = Sim::new();
    sim.stuck = true;
    assert_eq!(initialize(&mut sim), Err(Error::Stuck));
    assert!(sim.written.is_empty());
    assert_eq!(sim.pauses, 100);
    assert_eq!(send(&mut sim, Source::Keyboard, 0xED), Err(Error::Stuck));
    assert_eq!(send(&mut sim, Source::Mouse, 0xF4), Err(Error::Stuck));
    assert!(sim.written.is_empty());
}

#[test]
fn an_output_buffer_that_never_empties_is_refused() {
    let mut sim = Sim::new();
    sim.chatty = true;
    assert_eq!(initialize(&mut sim), Err(Error::Chatty));
    // Deux commandes, puis le vidage : deux appels par octet jeté.
    assert!(sim.operations <= 4 + 2 * DRAIN_MAX as usize);
}

#[test]
fn pending_bytes_are_drained_before_the_first_question() {
    let mut sim = Sim::new();
    // Des frappes et un paquet de souris attendaient ; 0x47 pourrait être
    // pris pour la configuration.
    for byte in [0x1C, 0xF0, 0x1C, 0x47] {
        sim.output.push_back((byte, false));
    }
    sim.output.push_back((0x08, true));
    assert_eq!(initialize(&mut sim), Ok(both(Protocol::Wheel)));
    assert_eq!(sim.config & 0x73, 0x03);
}

#[test]
fn a_refused_port_access_stops_everything() {
    // À chaque rang où l'accès peut être refusé, la mise en service rend
    // l'erreur et ne touche plus aux ports.
    let mut honest = Sim::new();
    initialize(&mut honest).unwrap();
    for limit in 0..honest.operations {
        let mut sim = Sim::new();
        sim.fault_after = Some(limit);
        assert_eq!(initialize(&mut sim), Err(Error::Port), "{limit}");
        assert_eq!(sim.operations, limit + 1, "{limit}");
    }
}

#[test]
fn a_command_is_sent_again_when_the_device_asks_and_no_more_than_allowed() {
    let mut sim = Sim::new();
    sim.keyboard.as_mut().unwrap().resends = 2;
    assert_eq!(initialize(&mut sim), Ok(both(Protocol::Wheel)));
    let resets = sim
        .written
        .iter()
        .filter(|&&written| written == Written::Data(0xFF))
        .count();
    // Trois envois au clavier, un à la souris.
    assert_eq!(resets, 3 + 1);

    let mut sim = Sim::new();
    sim.keyboard.as_mut().unwrap().resends = u32::MAX;
    let devices = initialize(&mut sim).unwrap();
    assert!(!devices.keyboard);
    let resets = sim
        .written
        .iter()
        .filter(|&&written| written == Written::Data(0xFF))
        .count();
    assert_eq!(resets, SENDS as usize + 1);
}

#[test]
fn stray_bytes_before_an_acknowledgement_are_dropped() {
    let mut sim = Sim::new();
    // Des codes de touches partent encore avant chaque accusé.
    sim.keyboard.as_mut().unwrap().noise = vec![0x1C, 0xF0, 0x1C];
    assert_eq!(initialize(&mut sim), Ok(both(Protocol::Wheel)));
}

#[test]
fn a_byte_from_the_other_port_is_not_taken_for_an_answer() {
    // Un accusé qui porte le bit du second port pendant que le clavier est
    // interrogé : le clavier, muet, reste absent.
    let mut sim = Sim::new();
    sim.keyboard = None;
    sim.output.clear();
    let mut wrapped = Crosstalk {
        sim,
        injected: false,
    };
    let devices = initialize(&mut wrapped).unwrap();
    assert!(wrapped.injected);
    assert!(!devices.keyboard);
}

/// Glisse, après la remise à zéro du clavier, un accusé et un autotest qui
/// viennent du second port.
struct Crosstalk {
    sim: Sim,
    injected: bool,
}

impl Port for Crosstalk {
    fn status(&mut self) -> Result<u8, Fault> {
        self.sim.status()
    }
    fn data(&mut self) -> Result<u8, Fault> {
        self.sim.data()
    }
    fn write_data(&mut self, byte: u8) -> Result<(), Fault> {
        let to_keyboard = !self.sim.to_mouse && !self.sim.awaiting_config;
        self.sim.write_data(byte)?;
        if to_keyboard && byte == 0xFF {
            self.injected = true;
            self.sim.output.push_back((0xFA, true));
            self.sim.output.push_back((0xAA, true));
        }
        Ok(())
    }
    fn write_command(&mut self, byte: u8) -> Result<(), Fault> {
        self.sim.write_command(byte)
    }
    fn pause(&mut self) {
        self.sim.pause();
    }
}

#[test]
fn a_damaged_answer_is_not_taken_for_an_answer() {
    // L'accusé de la remise à zéro arrive avec une erreur de parité : il
    // est jeté, le clavier n'est pas mis en service.
    for damage in [0x40, 0x80, 0xC0] {
        let sim = Sim::new();
        let mut wrapped = Damaging {
            sim,
            damage,
            done: false,
        };
        let devices = initialize(&mut wrapped).unwrap();
        assert!(wrapped.done);
        assert!(!devices.keyboard, "{damage:#x}");
    }
}

/// Abîme le premier octet rendu par le clavier.
struct Damaging {
    sim: Sim,
    damage: u8,
    done: bool,
}

impl Port for Damaging {
    fn status(&mut self) -> Result<u8, Fault> {
        self.sim.status()
    }
    fn data(&mut self) -> Result<u8, Fault> {
        self.sim.data()
    }
    fn write_data(&mut self, byte: u8) -> Result<(), Fault> {
        let to_keyboard = !self.sim.to_mouse && !self.sim.awaiting_config;
        self.sim.write_data(byte)?;
        if to_keyboard && !self.done {
            self.done = true;
            self.sim.damage = self.damage;
        }
        Ok(())
    }
    fn write_command(&mut self, byte: u8) -> Result<(), Fault> {
        self.sim.write_command(byte)
    }
    fn pause(&mut self) {
        self.sim.pause();
    }
}

#[test]
fn poll_sorts_bytes_by_port_and_flags_damaged_ones() {
    let mut sim = Sim::new();
    assert_eq!(poll(&mut sim), Ok(None));
    sim.output.push_back((0x1C, false));
    sim.output.push_back((0x09, true));
    assert_eq!(
        poll(&mut sim),
        Ok(Some(Byte {
            source: Source::Keyboard,
            value: 0x1C,
            damaged: false
        }))
    );
    assert_eq!(
        poll(&mut sim),
        Ok(Some(Byte {
            source: Source::Mouse,
            value: 0x09,
            damaged: false
        }))
    );
    assert_eq!(poll(&mut sim), Ok(None));
    for damage in [0x40, 0x80] {
        sim.output.push_back((0x33, false));
        sim.damage = damage;
        assert_eq!(
            poll(&mut sim),
            Ok(Some(Byte {
                source: Source::Keyboard,
                value: 0x33,
                damaged: true
            }))
        );
    }
    // Le statut est lu une fois, la donnée une fois.
    let before = sim.operations;
    sim.output.push_back((0x01, false));
    poll(&mut sim).unwrap();
    assert_eq!(sim.operations, before + 2);
}

#[test]
fn send_reaches_the_right_device() {
    let mut sim = Sim::new();
    initialize(&mut sim).unwrap();
    sim.written.clear();
    send(&mut sim, Source::Keyboard, 0xED).unwrap();
    assert_eq!(sim.written, [Written::Data(0xED)]);
    sim.written.clear();
    send(&mut sim, Source::Mouse, 0xF5).unwrap();
    assert_eq!(sim.written, [Written::Command(0xD4), Written::Data(0xF5)]);
    assert_eq!(sim.mouse.as_ref().unwrap().received.last(), Some(&0xF5));
}

/// Campagne : un contrôleur honnête dont l'équipement est tiré au sort ; le
/// résultat dit exactement ce qui est branché.
#[test]
fn fuzz_honest_controller_reports_what_is_plugged() {
    campaign("i8042-honnete", |rng| {
        let mut sim = Sim::new();
        sim.dual = rng.chance(3, 4);
        sim.config = rng.byte();
        if rng.chance(1, 4) {
            sim.keyboard = None;
        }
        if rng.chance(1, 4) {
            sim.mouse = None;
        }
        let best = [0, 3, 4][rng.index(3)];
        if let Some(mouse) = sim.mouse.as_mut() {
            mouse.best = best;
        }
        if let Some(keyboard) = sim.keyboard.as_mut() {
            keyboard.resends = rng.below(3) as u32;
            keyboard.scanning = rng.chance(1, 2);
            keyboard.set = rng.byte();
        }
        for _ in 0..rng.below(20) {
            sim.output.push_back((rng.byte(), rng.chance(1, 2)));
        }
        let devices = initialize(&mut sim).unwrap();
        assert_eq!(devices.keyboard, sim.keyboard.is_some());
        let expected = match (sim.dual, sim.mouse.as_ref()) {
            (true, Some(_)) => Some(match best {
                0 => Protocol::Standard,
                3 => Protocol::Wheel,
                _ => Protocol::FiveButton,
            }),
            _ => None,
        };
        assert_eq!(devices.mouse, expected);
        // Traduction coupée ; une interruption et une horloge par
        // périphérique en service, rien pour les autres.
        assert_eq!(sim.config & 0x40, 0);
        assert_eq!(sim.config & 0x01 != 0, devices.keyboard);
        assert_eq!(sim.config & 0x10 == 0, devices.keyboard);
        assert_eq!(sim.config & 0x02 != 0, devices.mouse.is_some());
        if sim.dual {
            assert_eq!(sim.config & 0x20 == 0, devices.mouse.is_some());
        }
        if let Some(keyboard) = sim.keyboard.as_ref() {
            assert!(keyboard.scanning && keyboard.set == 2);
        }
    });
}

/// Campagne : statuts et données quelconques. La mise en service finit
/// toujours, en un nombre d'appels borné (le simulé panique au-delà), et
/// n'écrit jamais quand le statut lu disait le tampon d'entrée plein.
#[test]
fn fuzz_hostile_controller_never_hangs() {
    campaign("i8042-hostile", |rng| {
        let mut sim = Sim::new();
        sim.hostile = Some(XorShift::new(rng.next_u64()));
        if rng.chance(1, 8) {
            sim.fault_after = Some(rng.index(2000));
        }
        let mut guard = WriteGuard {
            sim,
            last_status: None,
        };
        let result = initialize(&mut guard);
        if guard
            .sim
            .fault_after
            .is_some_and(|limit| guard.sim.operations > limit)
        {
            assert_eq!(result, Err(Error::Port));
        }
        // Après la mise en service aussi, le tri ne fait que deux appels.
        let before = guard.sim.operations;
        if guard.sim.fault_after.is_none() {
            poll(&mut guard).unwrap();
            assert!(guard.sim.operations - before <= 2);
        }
    });
}

/// Vérifie que toute écriture suit un statut qui disait le tampon d'entrée
/// vide.
struct WriteGuard {
    sim: Sim,
    last_status: Option<u8>,
}

impl WriteGuard {
    fn check(&mut self) {
        let status = self.last_status.take();
        assert!(
            status.is_some_and(|status| status & 0x02 == 0),
            "écriture sans statut libre juste avant : {status:?}"
        );
    }
}

impl Port for WriteGuard {
    fn status(&mut self) -> Result<u8, Fault> {
        let status = self.sim.status()?;
        self.last_status = Some(status);
        Ok(status)
    }
    fn data(&mut self) -> Result<u8, Fault> {
        self.last_status = None;
        self.sim.data()
    }
    fn write_data(&mut self, byte: u8) -> Result<(), Fault> {
        self.check();
        self.sim.write_data(byte)
    }
    fn write_command(&mut self, byte: u8) -> Result<(), Fault> {
        self.check();
        self.sim.write_command(byte)
    }
    fn pause(&mut self) {
        self.sim.pause();
    }
}

// --- Boucle du pilote -------------------------------------------------------

fn started() -> (Sim, Driver) {
    let mut sim = Sim::new();
    let (driver, devices) = Driver::start(&mut sim).unwrap();
    assert_eq!(devices, both(Protocol::Wheel));
    (sim, driver)
}

fn pump(sim: &mut Sim, driver: &mut Driver) -> Vec<Event> {
    let mut events = Vec::new();
    let more = driver.pump(sim, &mut |event| events.push(event)).unwrap();
    assert!(!more);
    events
}

fn keys(events: &[Event]) -> Vec<(Key, Transition)> {
    events
        .iter()
        .map(|event| match event {
            Event::Key(key) => (key.key, key.transition),
            other => panic!("pas une touche : {other:?}"),
        })
        .collect()
}

#[test]
fn bytes_of_both_ports_are_decoded_each_by_its_own_decoder() {
    let (mut sim, mut driver) = started();
    assert_eq!(pump(&mut sim, &mut driver), []);
    // A enfoncée (1C), un paquet de souris entrelacé, A relâchée (F0 1C).
    for (byte, auxiliary) in [
        (0x1C, false),
        (0x29, true),
        (0xF0, false),
        (0x05, true),
        (0xFD, true),
        (0x1C, false),
        (0x01, true),
    ] {
        sim.output.push_back((byte, auxiliary));
    }
    let events = pump(&mut sim, &mut driver);
    assert_eq!(events.len(), 3, "{events:?}");
    assert_eq!(
        // Le paquet de la souris finit après le relâchement.
        keys(&events[..2]),
        [
            (Key::A, Transition::Pressed),
            (Key::A, Transition::Released)
        ]
    );
    let Event::Mouse(motion) = events[2] else {
        panic!("{events:?}");
    };
    assert_eq!((motion.dx, motion.dy, motion.wheel), (5, -3, 1));
    assert!(motion.buttons.left());
    assert!(!driver.mouse_in_packet());
}

#[test]
fn a_silence_in_the_middle_of_a_packet_starts_a_new_one() {
    let (mut sim, mut driver) = started();
    sim.output.push_back((0x08, true));
    sim.output.push_back((0x7F, true));
    assert_eq!(pump(&mut sim, &mut driver), []);
    assert!(driver.mouse_in_packet());
    driver.silence();
    assert!(!driver.mouse_in_packet());
    for byte in [0x0A, 0x02, 0x00, 0x00] {
        sim.output.push_back((byte, true));
    }
    let events = pump(&mut sim, &mut driver);
    let [Event::Mouse(motion)] = events[..] else {
        panic!("{events:?}");
    };
    assert_eq!((motion.dx, motion.dy), (2, 0));
    assert!(motion.buttons.right() && !motion.buttons.left());
}

#[test]
fn a_damaged_byte_restarts_the_decoder_of_its_port() {
    let (mut sim, mut driver) = started();
    // Souris : deux octets, puis un octet abîmé ; le paquet est abandonné.
    sim.output.push_back((0x08, true));
    sim.output.push_back((0x10, true));
    assert_eq!(pump(&mut sim, &mut driver), []);
    sim.output.push_back((0x55, true));
    sim.damage = 0x80;
    assert_eq!(pump(&mut sim, &mut driver), []);
    assert!(!driver.mouse_in_packet());
    // Clavier : un préfixe de relâchement, puis un octet abîmé : l'état
    // est perdu, et le code suivant est un appui, pas un relâchement.
    sim.output.push_back((0x1C, false));
    assert_eq!(
        keys(&pump(&mut sim, &mut driver)),
        [(Key::A, Transition::Pressed)]
    );
    sim.output.push_back((0xF0, false));
    assert_eq!(pump(&mut sim, &mut driver), []);
    sim.output.push_back((0x1C, false));
    sim.damage = 0x40;
    assert_eq!(pump(&mut sim, &mut driver), [Event::KeyboardLost]);
    sim.output.push_back((0x1B, false));
    assert_eq!(
        keys(&pump(&mut sim, &mut driver)),
        [(Key::S, Transition::Pressed)]
    );
}

#[test]
fn a_keyboard_that_restarts_loses_its_held_keys() {
    let (mut sim, mut driver) = started();
    sim.output.push_back((0x1C, false));
    assert_eq!(
        keys(&pump(&mut sim, &mut driver)),
        [(Key::A, Transition::Pressed)]
    );
    // AA : le clavier annonce la réussite de son autotest, il a redémarré.
    sim.output.push_back((0xAA, false));
    assert_eq!(pump(&mut sim, &mut driver), [Event::KeyboardLost]);
    sim.output.push_back((0x1C, false));
    assert_eq!(
        keys(&pump(&mut sim, &mut driver)),
        [(Key::A, Transition::Pressed)]
    );
}

#[test]
fn bytes_of_an_absent_device_are_dropped() {
    let mut sim = Sim::new();
    sim.mouse = None;
    sim.keyboard = None;
    let (mut driver, devices) = Driver::start(&mut sim).unwrap();
    assert_eq!(
        devices,
        Devices {
            keyboard: false,
            mouse: None
        }
    );
    for byte in [0x1C, 0xF0, 0x1C] {
        sim.output.push_back((byte, false));
        sim.output.push_back((0x08, true));
    }
    assert_eq!(pump(&mut sim, &mut driver), []);
    assert!(sim.output.is_empty());
    assert!(!driver.mouse_in_packet());
}

#[test]
fn a_pump_is_bounded_and_says_when_more_may_wait() {
    let (mut sim, mut driver) = started();
    sim.chatty = true;
    let before = sim.operations;
    let mut count = 0_u32;
    assert_eq!(driver.pump(&mut sim, &mut |_| count += 1), Ok(true));
    assert_eq!(sim.operations - before, 2 * PUMP_MAX as usize);
    sim.fault_after = Some(sim.operations);
    assert_eq!(driver.pump(&mut sim, &mut |_| count += 1), Err(Error::Port));
}

/// Campagne : octets, ports et erreurs quelconques après une mise en
/// service honnête. Rien ne panique ; l'état que disent les événements du
/// clavier reste cohérent (jamais deux appuis sans relâchement), et un
/// paquet de souris reste dans les bornes du protocole.
#[test]
fn fuzz_driver_events_stay_consistent_under_hostile_bytes() {
    campaign("i8042-pilote", |rng| {
        let mut sim = Sim::new();
        let best = [0, 3, 4][rng.index(3)];
        sim.mouse.as_mut().unwrap().best = best;
        let (mut driver, _) = Driver::start(&mut sim).unwrap();
        let mut held = std::collections::BTreeSet::new();
        for _ in 0..rng.below(64) {
            for _ in 0..rng.below(6) {
                sim.output.push_back((rng.byte(), rng.chance(1, 2)));
            }
            if rng.chance(1, 8) {
                sim.damage = [0x40, 0x80][rng.index(2)];
            }
            if rng.chance(1, 8) {
                driver.silence();
                assert!(!driver.mouse_in_packet());
            }
            let mut events = Vec::new();
            driver
                .pump(&mut sim, &mut |event| events.push(event))
                .unwrap();
            for event in events {
                match event {
                    Event::Key(key) => match key.transition {
                        Transition::Pressed => assert!(held.insert(key.key.usage())),
                        Transition::Repeated => assert!(held.contains(&key.key.usage())),
                        Transition::Released => assert!(held.remove(&key.key.usage())),
                    },
                    Event::KeyboardLost => held.clear(),
                    Event::Mouse(motion) => {
                        assert!((-256..=255).contains(&motion.dx));
                        assert!((-256..=255).contains(&motion.dy));
                        let _: mouse::Buttons = motion.buttons;
                    }
                }
            }
        }
    });
}
