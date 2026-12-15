//! Descripteurs USB et rapports HID de démarrage : ce qui vient d'un
//! périphérique est hostile.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_essai::campaign;
use quartz_usb::boot::{Key, Keyboard, Pointer, mouse};
use quartz_usb::descriptor::{
    BootInterface, BootKind, CONFIG_MAX, Error, INTERFACES, Identity, configuration, identity,
    max_packet0, total_length,
};
use quartz_usb::request::Setup;

/// Descripteur de configuration d'une souris de démarrage (celle de QEMU,
/// à peu près) : configuration, interface, HID, point de terminaison.
fn mouse_config() -> Vec<u8> {
    vec![
        9, 2, 34, 0, 1, 1, 0, 0xA0, 50, // configuration 1, 34 octets
        9, 4, 0, 0, 1, 3, 1, 2, 0, // interface 0 : HID, démarrage, souris
        9, 0x21, 0x11, 1, 0, 1, 0x22, 52, 0, // HID
        7, 5, 0x81, 3, 4, 0, 7, // IN 1, interruption, 4 octets, intervalle 7
    ]
}

/// Récepteur sans fil : un clavier et une souris de démarrage, puis une
/// interface HID sans protocole de démarrage.
fn combo_config() -> Vec<u8> {
    let mut bytes = vec![9, 2, 0, 0, 3, 1, 0, 0xA0, 50];
    bytes.extend([9, 4, 0, 0, 1, 3, 1, 1, 0]);
    bytes.extend([9, 0x21, 0x11, 1, 0, 1, 0x22, 59, 0]);
    bytes.extend([7, 5, 0x81, 3, 8, 0, 10]);
    bytes.extend([9, 4, 1, 0, 1, 3, 1, 2, 0]);
    bytes.extend([9, 0x21, 0x11, 1, 0, 1, 0x22, 71, 0]);
    bytes.extend([7, 5, 0x82, 3, 8, 0, 2]);
    bytes.extend([9, 4, 2, 0, 1, 3, 0, 0, 0]);
    bytes.extend([7, 5, 0x83, 3, 32, 0, 2]);
    let total = bytes.len() as u16;
    bytes[2..4].copy_from_slice(&total.to_le_bytes());
    bytes
}

#[test]
fn the_total_length_is_read_from_a_configuration_header_only() {
    assert_eq!(total_length(&mouse_config()[..9]), Some(34));
    assert_eq!(total_length(&mouse_config()[..8]), None);
    let mut wrong = mouse_config();
    wrong[1] = 4;
    assert_eq!(total_length(&wrong), None);
    wrong = mouse_config();
    wrong[2] = 8; // plus court que son propre en-tête
    assert_eq!(total_length(&wrong), None);
    wrong = mouse_config();
    wrong[0] = 8;
    assert_eq!(total_length(&wrong), None);
}

#[test]
fn a_boot_mouse_is_found_with_its_interrupt_endpoint() {
    let found = configuration(&mouse_config()).unwrap();
    assert_eq!(found.value, 1);
    assert_eq!(
        found.interfaces().collect::<Vec<_>>(),
        [BootInterface {
            number: 0,
            kind: BootKind::Mouse,
            endpoint: 0x81,
            max_packet: 4,
            interval: 7,
        }]
    );
}

#[test]
fn a_keyboard_and_a_mouse_behind_one_device_are_both_found() {
    let found = configuration(&combo_config()).unwrap();
    let kinds: Vec<_> = found
        .interfaces()
        .map(|i| (i.number, i.kind, i.endpoint))
        .collect();
    assert_eq!(
        kinds,
        [(0, BootKind::Keyboard, 0x81), (1, BootKind::Mouse, 0x82)]
    );
    assert_eq!(INTERFACES, 2);
}

#[test]
fn what_is_not_a_boot_interface_with_an_interrupt_in_endpoint_is_passed() {
    // Classe, sous-classe, protocole, réglage alterné, sens, genre, taille.
    for (at, value) in [
        (9 + 5, 8),     // classe : stockage
        (9 + 6, 0),     // pas le protocole de démarrage
        (9 + 7, 0),     // ni clavier ni souris
        (9 + 7, 3),     // protocole inconnu
        (9 + 3, 1),     // réglage alterné
        (27 + 2, 0x01), // point de terminaison OUT
        (27 + 2, 0x80), // numéro 0
        (27 + 3, 2),    // en bloc
        (27 + 4, 0),    // taille nulle
        (27 + 4, 65),   // rapport plus grand que le tampon
    ] {
        let mut bytes = mouse_config();
        bytes[at] = value;
        let found = configuration(&bytes).unwrap();
        assert_eq!(found.interfaces().count(), 0, "octet {at} = {value}");
    }
}

#[test]
fn a_configuration_that_lies_about_its_shape_is_refused() {
    assert_eq!(configuration(&[]), Err(Error::Header));
    let mut bytes = mouse_config();
    bytes[1] = 1;
    assert_eq!(configuration(&bytes), Err(Error::Header));
    // Un descripteur de longueur nulle, ou qui dépasse : rien n'est gardé.
    bytes = mouse_config();
    bytes[18] = 0;
    assert_eq!(configuration(&bytes), Err(Error::Descriptor));
    bytes = mouse_config();
    bytes[27] = 9;
    assert_eq!(configuration(&bytes), Err(Error::Descriptor));
    // Plus long que ce que le pilote lit.
    assert_eq!(configuration(&vec![9; CONFIG_MAX + 1]), Err(Error::Header));
}

/// Un en-tête de configuration juste, suivi de `tail`.
fn headed(tail: &[u8]) -> Vec<u8> {
    let mut bytes = mouse_config();
    bytes.truncate(9);
    bytes.extend_from_slice(tail);
    bytes
}

#[test]
fn a_well_formed_configuration_longer_than_the_bound_is_refused() {
    // Des descripteurs inconnus de deux octets, bien formés : à la borne
    // la configuration est lue, un descripteur de plus et elle est refusée
    // pour sa seule taille.
    let padding = [2, 0xFF].repeat((CONFIG_MAX - 9) / 2 + 1);
    let over = headed(&padding);
    assert_eq!(over.len(), CONFIG_MAX + 1);
    assert_eq!(configuration(&over), Err(Error::Header));
    let bounded = headed(&padding[..padding.len() - 2]);
    assert!(configuration(&bounded).is_ok());
}

#[test]
fn a_descriptor_of_one_byte_or_a_stray_last_byte_is_refused() {
    // Un descripteur ne peut pas être plus court que sa longueur et son
    // type : une longueur de 1 ferait lire le type comme une longueur.
    assert_eq!(configuration(&headed(&[1, 2, 0])), Err(Error::Descriptor));
    // Un dernier octet seul n'est pas un descripteur.
    assert_eq!(configuration(&headed(&[7])), Err(Error::Descriptor));
    assert!(configuration(&headed(&[2, 0xFF])).is_ok());
}

#[test]
fn the_control_packet_size_is_read_from_the_device_descriptor() {
    let device = [18, 1, 0, 2, 0, 0, 0, 64];
    assert_eq!(max_packet0(&device), Some(64));
    for size in [8, 16, 32] {
        assert_eq!(
            max_packet0(&[18, 1, 0, 2, 0, 0, 0, size]),
            Some(u16::from(size))
        );
    }
    assert_eq!(max_packet0(&[18, 1, 0, 2, 0, 0, 0, 9]), None);
    assert_eq!(max_packet0(&[18, 2, 0, 2, 0, 0, 0, 8]), None);
    assert_eq!(max_packet0(&[7, 1, 0, 2, 0, 0, 0, 8]), None);
    assert_eq!(max_packet0(&device[..7]), None);
}

#[test]
fn the_identity_is_read_from_a_whole_device_descriptor_only() {
    // Clavier composite : classe 0 (dite par les interfaces), fabricant
    // 0x1234, produit 0xABCD.
    let device = [
        18, 1, 0, 2, 0, 0, 0, 64, 0x34, 0x12, 0xCD, 0xAB, 0, 1, 1, 2, 0, 1,
    ];
    assert_eq!(
        identity(&device),
        Some(Identity {
            vendor: 0x1234,
            product: 0xABCD,
            class: 0,
            subclass: 0,
            protocol: 0,
        })
    );
    let mut hub = device;
    hub[4..7].copy_from_slice(&[9, 1, 2]);
    let found = identity(&hub).unwrap();
    assert_eq!((found.class, found.subclass, found.protocol), (9, 1, 2));
    // Tronqué, d'un autre type, d'une autre longueur écrite : rien.
    assert_eq!(identity(&device[..17]), None);
    assert_eq!(identity(&[]), None);
    let mut other = device;
    other[1] = 2;
    assert_eq!(identity(&other), None);
    other = device;
    other[0] = 17;
    assert_eq!(identity(&other), None);
    // Le fabricant 0 n'existe pas : des octets vides ne sont pas une
    // identité.
    other = device;
    other[8..10].copy_from_slice(&[0, 0]);
    assert_eq!(identity(&other), None);
    // Ce qui suit les 18 octets est ignoré.
    let mut longer = device.to_vec();
    longer.extend_from_slice(&[0xFF; 6]);
    assert!(identity(&longer).is_some());
}

#[test]
fn setup_packets_are_the_ones_of_the_standard() {
    assert_eq!(
        Setup::get_device_descriptor(8).bytes(),
        [0x80, 6, 0, 1, 0, 0, 8, 0]
    );
    assert_eq!(
        Setup::get_configuration_descriptor(34).bytes(),
        [0x80, 6, 0, 2, 0, 0, 34, 0]
    );
    assert_eq!(
        Setup::set_configuration(1).bytes(),
        [0, 9, 1, 0, 0, 0, 0, 0]
    );
    assert_eq!(
        Setup::set_boot_protocol(2).bytes(),
        [0x21, 0x0B, 0, 0, 2, 0, 0, 0]
    );
    assert!(Setup::get_device_descriptor(8).device_to_host());
    assert!(!Setup::set_configuration(1).device_to_host());
}

fn keys(keyboard: &mut Keyboard, report: &[u8]) -> Vec<(u8, bool)> {
    let mut seen = Vec::new();
    keyboard.report(report, &mut |key: Key| seen.push((key.usage, key.pressed)));
    seen
}

#[test]
fn a_keyboard_report_becomes_presses_and_releases() {
    let mut keyboard = Keyboard::new();
    assert_eq!(keys(&mut keyboard, &[0, 0, 4, 0, 0, 0, 0, 0]), [(4, true)]);
    // Majuscule gauche, « a » tenu, « b » de plus.
    assert_eq!(
        keys(&mut keyboard, &[0x02, 0, 4, 5, 0, 0, 0, 0]),
        [(0xE1, true), (5, true)]
    );
    // Le même rapport répété (périphérique au repos) : rien.
    assert_eq!(keys(&mut keyboard, &[0x02, 0, 4, 5, 0, 0, 0, 0]), []);
    // « a » relâché : l'ordre des cases ne compte pas.
    assert_eq!(
        keys(&mut keyboard, &[0x02, 0, 5, 0, 0, 0, 0, 0]),
        [(4, false)]
    );
    assert_eq!(
        keys(&mut keyboard, &[0, 0, 0, 0, 0, 0, 0, 0]),
        [(0xE1, false), (5, false)]
    );
}

#[test]
fn a_rollover_or_a_short_or_hostile_report_changes_nothing() {
    let mut keyboard = Keyboard::new();
    keys(&mut keyboard, &[0, 0, 4, 0, 0, 0, 0, 0]);
    assert_eq!(keys(&mut keyboard, &[0, 0, 1, 1, 1, 1, 1, 1]), []);
    assert_eq!(keys(&mut keyboard, &[0, 0, 4, 0, 0, 0, 0]), []);
    // Usages hors de la page des touches (erreurs 2 et 3, modificateurs
    // dans les cases, au-delà) : ignorés, la touche tenue le reste.
    assert_eq!(keys(&mut keyboard, &[0, 0, 4, 2, 3, 0xE0, 0xFF, 0]), []);
    // Une touche en double ne s'enfonce qu'une fois.
    assert_eq!(keys(&mut keyboard, &[0, 0, 4, 6, 6, 0, 0, 0]), [(6, true)]);
    // Tout relâcher rend les touches tenues, puis oublie.
    let mut released = Vec::new();
    keyboard.release_all(&mut |key: Key| released.push((key.usage, key.pressed)));
    assert_eq!(released, [(4, false), (6, false)]);
    assert_eq!(keys(&mut keyboard, &[0, 0, 0, 0, 0, 0, 0, 0]), []);
}

#[test]
fn a_mouse_report_turns_up_into_positive_dy() {
    assert_eq!(
        mouse(&[0x01, 7, 5, 0xFF]),
        Some(Pointer {
            dx: 7,
            dy: -5,
            wheel: -1,
            buttons: 0x01,
        })
    );
    // Trois octets : pas de molette. Le pire déplacement ne déborde pas.
    assert_eq!(
        mouse(&[0xFF, 0x80, 0x80]),
        Some(Pointer {
            dx: -128,
            dy: 128,
            wheel: 0,
            buttons: 0x1F,
        })
    );
    assert_eq!(mouse(&[0, 0]), None);
    // Les octets au-delà du quatrième sont ignorés.
    assert_eq!(mouse(&[0, 1, 0, 0, 9, 9, 9, 9]).map(|p| p.dx), Some(1));
}

#[test]
fn fuzz_any_configuration_is_parsed_in_bounds() {
    campaign("usb-configuration", |rng| {
        let mut bytes = if rng.chance(1, 2) {
            combo_config()
        } else {
            mouse_config()
        };
        for _ in 0..rng.below(4) {
            let at = rng.index(bytes.len());
            bytes[at] = rng.byte();
        }
        if rng.chance(1, 4) {
            bytes.truncate(rng.index(bytes.len() + 1));
        }
        if rng.chance(1, 8) {
            bytes = vec![0; rng.index(CONFIG_MAX + 8)];
            rng.fill(&mut bytes);
        }
        let _ = total_length(&bytes);
        let _ = max_packet0(&bytes);
        if let Some(found) = identity(&bytes) {
            assert!(found.vendor != 0 && bytes.len() >= 18);
        }
        if let Ok(found) = configuration(&bytes) {
            assert!(found.interfaces().count() <= INTERFACES);
            for interface in found.interfaces() {
                assert!(interface.endpoint & 0x80 != 0 && interface.endpoint & 0x0F != 0);
                assert!((1..=64).contains(&interface.max_packet));
            }
        }
    });
}

#[test]
fn fuzz_a_keyboard_never_holds_more_than_its_report_says() {
    campaign("usb-clavier", |rng| {
        let mut keyboard = Keyboard::new();
        let mut held = std::collections::BTreeSet::new();
        for _ in 0..rng.below(40) {
            let mut report = [0u8; 8];
            rng.fill(&mut report);
            if rng.chance(3, 4) {
                for key in &mut report[2..] {
                    *key = [0, 4, 5, 6, 7, 1, 0xE0][rng.index(7)];
                }
            }
            let len = if rng.chance(1, 8) { rng.index(9) } else { 8 };
            keyboard.report(&report[..len], &mut |key: Key| {
                // Jamais deux appuis sans relâchement, ni l'inverse.
                if key.pressed {
                    assert!(
                        held.insert(key.usage),
                        "{:#x} enfoncée deux fois",
                        key.usage
                    );
                } else {
                    assert!(
                        held.remove(&key.usage),
                        "{:#x} relâchée sans appui",
                        key.usage
                    );
                }
            });
            assert!(held.len() <= 6 + 8);
        }
        keyboard.release_all(&mut |key: Key| {
            assert!(!key.pressed && held.remove(&key.usage));
        });
        assert!(held.is_empty());
    });
}
