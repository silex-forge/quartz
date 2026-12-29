//! Protocole du registre des périphériques : gestionnaire et pilote,
//! chaque côté tenant l'autre pour hostile.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_essai::campaign;
use quartz_wire::registry::{
    Action, CLAIMS_MAX, CLAIMS_NS, Claim, DMA_PAGES_MAX, Error, FUNCTIONS, Function, Granted,
    Interrupt, LABEL, Lend, Link, OP_CLAIM, OP_LIST, OP_PIN, OP_QUIESCE, OP_TAKE, PIN_PAGES_MAX,
    PIN_TABLES_MAX, PINNINGS_MAX, PINS, PROCESSORS_MAX, QUIESCES_MAX, REGISTERS_MAX, RIGHT_LIST,
    Registry, STATUS_BAD_REQUEST, STATUS_BUSY, STATUS_DENIED, STATUS_DEVICE, STATUS_NONE,
    STATUS_OK, TABLES, TAKES_MAX, What, claim, granted, pin, pin_fits, pin_tables, quiesce, status,
    take,
};
use quartz_wire::{Call, Words};

/// Classe d'un contrôleur xHCI, d'un contrôleur NVMe.
const XHCI: u32 = 0x0C_03_30;
const NVME: u32 = 0x01_08_02;
/// Droits du manifeste : la classe exacte du pilote xHCI, du pilote NVMe.
const SERIAL: u64 = XHCI as u64;
const STORAGE: u64 = NVME as u64;
/// Le droit de lister, celui de l'inventaire.
const LIST: u64 = RIGHT_LIST as u64;
/// Les étiquettes d'avant la 0.33.0, un bit par classe de base : bus
/// série, stockage, réseau.
const OLD_MASKS: [u64; 3] = [1 << 0x0C, 1 << 0x01, 1 << 0x02];

/// La fonction à `address`, de classe `class`, d'un fabricant quelconque.
fn function(address: u16, class: u32) -> Function {
    Function {
        address,
        class,
        vendor: 0x1AF4,
        device: 0x1000 | address,
    }
}

fn call(caller: u64, words: Words) -> Call {
    Call {
        caller,
        label: LABEL,
        bytes: 0,
        handles: 0,
        words,
    }
}

/// Un contrôleur xHCI en 00:03.0, un NVMe en 00:04.0, un second xHCI en
/// 01:00.0 ; arène de 1 000 pages.
fn machine() -> Registry {
    let mut registry = Registry::new(1000);
    assert!(registry.push(function(0x0018, XHCI)));
    assert!(registry.push(function(0x0020, NVME)));
    assert!(registry.push(function(0x0100, XHCI)));
    registry
}

fn refused(refusal: u64) -> Action {
    Action::Reply(status(refusal))
}

#[test]
fn the_function_of_a_slot_is_told_as_it_was_listed() {
    let registry = machine();
    assert_eq!(registry.inventoried(1), Some(function(0x0020, NVME)));
    assert_eq!(registry.inventoried(3), None);
    assert_eq!(registry.inventoried(usize::MAX), None);
}

#[test]
fn a_driver_claims_the_functions_of_its_class_in_order() {
    let mut registry = machine();
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 309])),
        Action::Claim {
            slot: 0,
            address: 0x0018
        }
    );
    assert_eq!(
        registry.claimed(0, Interrupt::MsiX, 0x4000),
        [STATUS_OK, 0x0018 | 2 << 16, 0x4000, 309]
    );
    assert_eq!(registry.owner(0x0018), Some(SERIAL as u32));
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 1, 309])),
        Action::Claim {
            slot: 2,
            address: 0x0100
        }
    );
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 2, 309])),
        refused(STATUS_NONE)
    );
    // Une classe voisine (EHCI, même base, même sous-classe) : refusée,
    // qu'il y en ait une ou non.
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_CLAIM, 0x0C_03_20, 0, 1])),
        refused(STATUS_DENIED)
    );
}

#[test]
fn the_right_of_the_manifest_is_one_exact_class() {
    let mut registry = machine();
    let denied = refused(STATUS_DENIED);
    // Le pilote USB ne réclame pas un disque, même s'il en connaît la
    // classe ; ni rien avec une étiquette nulle, plus large que 32 bits,
    // ou hors de toute classe.
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(NVME), 0, 8])),
        denied
    );
    for label in [
        0,
        SERIAL | 1 << 32,
        SERIAL | 1 << 24,
        LIST + 1,
        u64::from(u32::MAX),
        u64::MAX,
    ] {
        assert_eq!(
            registry.decide(&call(label, [OP_CLAIM, u64::from(XHCI), 0, 8])),
            denied,
            "{label:#x}"
        );
    }
    // Les étiquettes d'avant, un bit par classe de base, n'ouvrent plus
    // rien : un manifeste resté en arrière échoue, il ne s'élargit pas.
    for label in OLD_MASKS {
        for class in [XHCI, NVME, 0x02_00_00] {
            assert_eq!(
                registry.decide(&call(label, [OP_CLAIM, u64::from(class), 0, 8])),
                denied,
                "{label:#x} {class:#x}"
            );
        }
    }
    // Le droit de lister ne réclame rien, même la classe que vaudrait
    // son étiquette coupée à 24 bits.
    for class in [XHCI, NVME, 0] {
        assert_eq!(
            registry.decide(&call(LIST, [OP_CLAIM, u64::from(class), 0, 8])),
            denied,
            "{class:#x}"
        );
    }
    assert_eq!(registry.owner(0x0018), None);
    assert_eq!(registry.owner(0x0020), None);
    // Avec le bon droit, oui.
    assert!(matches!(
        registry.decide(&call(STORAGE, [OP_CLAIM, u64::from(NVME), 0, 8])),
        Action::Claim { slot: 1, .. }
    ));
    assert_eq!(registry.owner(0x0020), Some(NVME));
}

#[test]
fn a_request_that_is_not_exactly_one_of_the_protocol_is_refused() {
    let mut registry = machine();
    let bad = refused(STATUS_BAD_REQUEST);
    let claim_words = [OP_CLAIM, u64::from(XHCI), 0, 8];
    let mut other = call(SERIAL, claim_words);
    other.label = LABEL ^ 1;
    assert_eq!(registry.decide(&other), bad);
    let mut bytes = call(SERIAL, claim_words);
    bytes.bytes = 1;
    assert_eq!(registry.decide(&bytes), bad);
    let mut handle = call(SERIAL, claim_words);
    handle.handles = 1;
    assert_eq!(registry.decide(&handle), bad);
    for words in [
        [0, 0, 0, 0],
        [3, 0, 0, 0],
        [5, 0, 0, 0],
        [OP_LIST, 0, 0, 0],
        [OP_LIST, 4, 0, 0],
        [OP_LIST, 1, 0, 1],
        [OP_CLAIM, 0x100_0000, 0, 8],
        [OP_CLAIM, u64::MAX, 0, 8],
        [OP_CLAIM, u64::from(XHCI), 0, DMA_PAGES_MAX + 1],
        [OP_CLAIM, u64::from(XHCI), 0, u64::MAX],
        [OP_TAKE, 0x0018, 0, 0],
        [OP_TAKE, 0x0018, 9, 0],
        [OP_TAKE, 0x0018, 1, 1],
    ] {
        assert_eq!(registry.decide(&call(SERIAL, words)), bad, "{words:?}");
    }
    // Rien n'a été réservé.
    assert_eq!(registry.owner(0x0018), None);
    assert!(matches!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, DMA_PAGES_MAX])),
        Action::Claim { .. }
    ));
}

#[test]
fn a_claimed_function_gives_its_three_capabilities_to_its_holder_only() {
    let mut registry = machine();
    let take = |registry: &mut Registry, caller, address, what: What| {
        registry.decide(&call(caller, [OP_TAKE, address, what as u64, 0]))
    };
    // Rien à prendre avant d'avoir réclamé, ni pendant la mise en service.
    assert_eq!(
        take(&mut registry, SERIAL, 0x0018, What::Registers),
        refused(STATUS_DENIED)
    );
    registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 309]));
    assert_eq!(
        take(&mut registry, SERIAL, 0x0018, What::Registers),
        refused(STATUS_DENIED)
    );
    registry.claimed(0, Interrupt::Msi, 0x1_0000);
    for what in [What::Registers, What::Dma, What::Interrupt] {
        assert_eq!(
            take(&mut registry, SERIAL, 0x0018, what),
            Action::Take {
                slot: 0,
                address: 0x0018,
                what,
                rank: 0,
                first: 0,
                pages: 309
            }
        );
    }
    // Un autre droit (un pilote, une étiquette quelconque, l'inventaire),
    // une autre fonction, une fonction inconnue : le même refus.
    assert_eq!(
        take(&mut registry, STORAGE, 0x0018, What::Dma),
        refused(STATUS_DENIED)
    );
    for other in [SERIAL | STORAGE, LIST, OLD_MASKS[0], 0, u64::MAX] {
        assert_eq!(
            take(&mut registry, other, 0x0018, What::Dma),
            refused(STATUS_DENIED),
            "{other:#x}"
        );
    }
    assert_eq!(
        take(&mut registry, SERIAL, 0x0020, What::Dma),
        refused(STATUS_DENIED)
    );
    assert_eq!(
        take(&mut registry, SERIAL, 0x0100, What::Dma),
        refused(STATUS_DENIED)
    );
    assert_eq!(
        take(&mut registry, SERIAL, 0x7777, What::Dma),
        refused(STATUS_DENIED)
    );
    assert_eq!(
        take(&mut registry, SERIAL, 0x1_0018, What::Dma),
        refused(STATUS_DENIED)
    );
    // Une fonction sans interruption n'en a pas à confier.
    registry.decide(&call(STORAGE, [OP_CLAIM, u64::from(NVME), 0, 38]));
    registry.claimed(1, Interrupt::Polled, 0x4000);
    assert_eq!(
        take(&mut registry, STORAGE, 0x0020, What::Interrupt),
        refused(STATUS_NONE)
    );
    // Sa part de l'arène suit celle du premier.
    assert_eq!(
        take(&mut registry, STORAGE, 0x0020, What::Dma),
        Action::Take {
            slot: 1,
            address: 0x0020,
            what: What::Dma,
            rank: 0,
            first: 309,
            pages: 38
        }
    );
    assert_eq!(granted(0x4000), [STATUS_OK, 0x4000, 0, 0]);
}

/// Classe d'une carte d'affichage « autre » (virtio-gpu), seule classe
/// qui fait épingler (0.36.0) ; droit du pilote graphique.
const DISPLAY: u32 = 0x03_80_00;
const SCREEN: u64 = DISPLAY as u64;

/// Deux cartes graphiques en 00:03.0 et 00:04.0, un xHCI et un NVMe
/// derrière ; arène de 1 000 pages.
fn screens() -> Registry {
    let mut registry = Registry::new(1000);
    assert!(registry.push(function(0x0018, DISPLAY)));
    assert!(registry.push(function(0x0020, DISPLAY)));
    assert!(registry.push(function(0x0100, XHCI)));
    assert!(registry.push(function(0x0108, NVME)));
    registry
}

fn lend(registry: &mut Registry, caller: u64, words: Words, handles: u8) -> Action {
    let mut request = call(caller, words);
    request.handles = handles;
    registry.decide(&request)
}

#[test]
fn only_a_display_function_pins_lent_memory() {
    // Le pilote xHCI, le pilote NVMe tiennent leur fonction, en service :
    // ils ne font rien épingler (M1 de la relecture de la 0.36.0 : les
    // tables de l'IOMMU sont payées par le gestionnaire).
    let mut registry = screens();
    registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 309]));
    registry.claimed(2, Interrupt::MsiX, 0x1_0000);
    registry.decide(&call(STORAGE, [OP_CLAIM, u64::from(NVME), 0, 38]));
    registry.claimed(3, Interrupt::Polled, 0x4000);
    for (caller, address) in [(SERIAL, 0x0100), (STORAGE, 0x0108)] {
        for rank in 0..PINS {
            assert_eq!(
                lend(&mut registry, caller, [OP_PIN, address, rank, 0], 1),
                refused(STATUS_DENIED),
                "{caller:#x} {address:#x} {rank}"
            );
        }
    }
    // Ils gardent tout le reste.
    assert!(matches!(
        registry.decide(&call(SERIAL, [OP_TAKE, 0x0100, What::Dma as u64, 0])),
        Action::Take { slot: 2, .. }
    ));
}

#[test]
fn a_wifi_function_pins_nothing_either() {
    // Le pilote Wi-Fi (classe 02.80, droit par classe) : sa mémoire DMA
    // est sa part de l'arène, il ne fait rien épingler.
    let mut registry = Registry::new(1000);
    assert!(registry.push(function(0x0018, WIRELESS)));
    registry.decide(&call(WIFI, [OP_CLAIM, u64::from(WIRELESS), 0, 512]));
    registry.claimed(0, Interrupt::MsiX, 0x10_0000);
    assert_eq!(
        lend(&mut registry, WIFI, [OP_PIN, 0x0018, 0, 0], 1),
        refused(STATUS_DENIED)
    );
}

#[test]
fn a_held_function_pins_lent_memory_by_rank_for_its_holder_only() {
    let mut registry = screens();
    // Rien avant d'avoir réclamé, ni pendant la mise en service.
    assert_eq!(
        lend(&mut registry, SCREEN, [OP_PIN, 0x0018, 0, 0], 1),
        refused(STATUS_DENIED)
    );
    registry.decide(&call(SCREEN, [OP_CLAIM, u64::from(DISPLAY), 0, 64]));
    assert_eq!(
        lend(&mut registry, SCREEN, [OP_PIN, 0x0018, 0, 0], 1),
        refused(STATUS_DENIED)
    );
    registry.claimed(0, Interrupt::MsiX, 0x1_0000);
    for rank in 0..PINS {
        assert_eq!(
            lend(&mut registry, SCREEN, [OP_PIN, 0x0018, rank, 0], 1),
            Action::Pin {
                slot: 0,
                address: 0x0018,
                rank: rank as usize
            }
        );
    }
    // Un rang de trop, un mot de trop, sans la mémoire ou avec deux.
    for (words, handles) in [
        ([OP_PIN, 0x0018, PINS, 0], 1),
        ([OP_PIN, 0x0018, u64::MAX, 0], 1),
        ([OP_PIN, 0x0018, 0, 1], 1),
        ([OP_PIN, 0x0018, 0, 0], 0),
        ([OP_PIN, 0x0018, 0, 0], 2),
    ] {
        assert_eq!(
            lend(&mut registry, SCREEN, words, handles),
            refused(STATUS_BAD_REQUEST),
            "{words:?} {handles}"
        );
    }
    // Une poignée jointe à une autre demande est refusée comme avant.
    for words in [
        [OP_TAKE, 0x0018, What::Dma as u64, 0],
        [OP_CLAIM, u64::from(DISPLAY), 1, 8],
        [OP_LIST, 1, 0, 0],
    ] {
        assert_eq!(
            lend(&mut registry, SCREEN, words, 1),
            refused(STATUS_BAD_REQUEST),
            "{words:?}"
        );
    }
    // Un autre droit, une autre fonction, une fonction inconnue.
    for (caller, address) in [
        (SERIAL, 0x0018),
        (STORAGE, 0x0018),
        (LIST, 0x0018),
        (SCREEN | SERIAL, 0x0018),
        (SCREEN, 0x0020),
        (SCREEN, 0x0100),
        (SCREEN, 0x7777),
        (SCREEN, 0x1_0018),
    ] {
        assert_eq!(
            lend(&mut registry, caller, [OP_PIN, address, 0, 0], 1),
            refused(STATUS_DENIED),
            "{caller:#x} {address:#x}"
        );
    }
    // Une fonction sans interruption épingle aussi : rien n'y tient.
    registry.decide(&call(SCREEN, [OP_CLAIM, u64::from(DISPLAY), 1, 64]));
    registry.claimed(1, Interrupt::Polled, 0x4000);
    assert_eq!(
        lend(&mut registry, SCREEN, [OP_PIN, 0x0020, 1, 0], 1),
        Action::Pin {
            slot: 1,
            address: 0x0020,
            rank: 1
        }
    );
}

#[test]
fn a_driver_pins_through_its_link_and_keeps_only_the_announced_size() {
    let mut link = Manager {
        registry: screens(),
        caller: SCREEN,
        kernel_bytes: None,
        discarded: Vec::new(),
        next_handle: 40,
        lent: Vec::new(),
    };
    let claimed = claim(&mut link, DISPLAY, 0, 64).unwrap().unwrap();
    assert_eq!(pin(&mut link, &claimed, 0, 7, 3 * 4096), Ok(()));
    assert_eq!(pin(&mut link, &claimed, 1, 8, 3 * 4096), Ok(()));
    assert_eq!(link.lent, [7, 8]);
    // Un rang de trop n'est pas demandé.
    assert_eq!(
        pin(&mut link, &claimed, PINS, 9, 3 * 4096),
        Err(Error::Refused(STATUS_BAD_REQUEST))
    );
    // Une autre taille que la mémoire prêtée.
    assert_eq!(
        pin(&mut link, &claimed, 0, 9, 2 * 4096),
        Err(Error::Malformed)
    );
    // Une poignée jointe à la réponse : fermée, la réponse refusée.
    link.kernel_bytes = Some(3 * 4096);
    assert_eq!(
        pin(&mut link, &claimed, 0, 10, 3 * 4096),
        Err(Error::Malformed)
    );
    assert_eq!(link.discarded, [41]);
    link.kernel_bytes = None;
    // Une fonction que le pilote ne tient pas : rien d'épinglé.
    let other = Claim {
        address: 0x0020,
        ..claimed
    };
    assert_eq!(
        pin(&mut link, &other, 0, 11, 3 * 4096),
        Err(Error::Refused(STATUS_DENIED))
    );
}

#[test]
fn a_function_keeps_its_share_of_the_arena() {
    let mut registry = machine();
    registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 309]));
    assert_eq!(registry.owner(0x0018), Some(XHCI));
    registry.claimed(0, Interrupt::MsiX, 0x4000);
    // Le pilote relancé réclame de nouveau : même part, à reprendre après
    // une nouvelle mise en service.
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 309])),
        Action::Claim {
            slot: 0,
            address: 0x0018
        }
    );
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_TAKE, 0x0018, 2, 0])),
        refused(STATUS_DENIED)
    );
    registry.claimed(0, Interrupt::MsiX, 0x4000);
    assert!(matches!(
        registry.decide(&call(SERIAL, [OP_TAKE, 0x0018, 2, 0])),
        Action::Take {
            first: 0,
            pages: 309,
            ..
        }
    ));
    // Une autre taille que la première : refusé, la part ne change pas.
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 310])),
        refused(STATUS_BUSY)
    );
    // L'arène est finie : 309 prises, 512 puis 179 passent, pas une de plus.
    assert!(matches!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 1, 512])),
        Action::Claim { slot: 2, .. }
    ));
    assert_eq!(
        registry.decide(&call(STORAGE, [OP_CLAIM, u64::from(NVME), 0, 180])),
        refused(STATUS_BUSY)
    );
    assert_eq!(registry.owner(0x0020), None);
    assert!(matches!(
        registry.decide(&call(STORAGE, [OP_CLAIM, u64::from(NVME), 0, 179])),
        Action::Claim { slot: 1, .. }
    ));
}

#[test]
fn a_driver_that_needs_no_dma_claims_no_page_of_the_arena() {
    // Relecture de la 0.37.0 : le pilote Intel, qui n'a pas encore de
    // micrologiciel à charger, réclame sa carte sans page DMA.
    let mut registry = machine();
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 0])),
        Action::Claim {
            slot: 0,
            address: 0x0018
        }
    );
    registry.claimed(0, Interrupt::Msi, 0x1000);
    // Aucune mémoire DMA à prendre : rien à donner.
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_TAKE, 0x0018, What::Dma as u64, 0])),
        refused(STATUS_NONE)
    );
    assert!(matches!(
        registry.decide(&call(SERIAL, [OP_TAKE, 0x0018, What::Registers as u64, 0])),
        Action::Take { .. }
    ));
    // La même réclamation passe encore ; une part demandée ensuite ne
    // s'ajoute pas : la taille de la première tient.
    assert!(matches!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 0])),
        Action::Claim { slot: 0, .. }
    ));
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 1])),
        refused(STATUS_BUSY)
    );
    // L'arène entière reste aux autres : 1 000 pages, 512 puis 488.
    assert!(matches!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 1, 512])),
        Action::Claim { slot: 2, .. }
    ));
    assert!(matches!(
        registry.decide(&call(STORAGE, [OP_CLAIM, u64::from(NVME), 0, 488])),
        Action::Claim { slot: 1, .. }
    ));
}

#[test]
fn a_function_that_fails_to_start_is_held_by_no_one() {
    let mut registry = machine();
    registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 309]));
    assert_eq!(registry.failed(0), status(STATUS_DEVICE));
    assert_eq!(registry.owner(0x0018), None);
    // Des registres impossibles valent un échec.
    for registers in [0, 100, 4097, REGISTERS_MAX + 4096] {
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 309]));
        assert_eq!(
            registry.claimed(0, Interrupt::Msi, registers),
            status(STATUS_DEVICE),
            "{registers}"
        );
        assert_eq!(registry.owner(0x0018), None);
    }
    // Une place sans réclamation en cours, ou hors de la table : échec.
    assert_eq!(
        registry.claimed(1, Interrupt::Msi, 4096),
        status(STATUS_DEVICE)
    );
    assert_eq!(
        registry.claimed(FUNCTIONS, Interrupt::Msi, 4096),
        status(STATUS_DEVICE)
    );
    registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 309]));
    registry.claimed(0, Interrupt::Msi, 4096);
    // Deux fois la même réponse : la seconde est un échec, et libère.
    assert_eq!(
        registry.claimed(0, Interrupt::Msi, 4096),
        status(STATUS_DEVICE)
    );
    assert_eq!(registry.owner(0x0018), None);
}

/// Réclame `count` fois la fonction de rang `index` ; combien sont servies.
fn claims(registry: &mut Registry, caller: u64, class: u32, index: u64, count: u32) -> u32 {
    let words = [OP_CLAIM, u64::from(class), index, 0];
    let mut served = 0;
    for _ in 0..count {
        match registry.decide(&call(caller, words)) {
            Action::Claim { .. } => served += 1,
            other => assert_eq!(other, refused(STATUS_BUSY)),
        }
    }
    served
}

#[test]
fn a_function_claimed_without_end_is_served_a_bounded_number_of_times() {
    let mut registry = machine();
    // La fenêtre commence à la première réclamation, pas à un multiple.
    let start = CLAIMS_NS / 2;
    registry.at(Some(start));
    assert_eq!(
        claims(&mut registry, SERIAL, XHCI, 0, 4 * CLAIMS_MAX),
        CLAIMS_MAX
    );
    // Les autres fonctions, du même droit ou d'un autre, ont leur compte.
    assert_eq!(claims(&mut registry, SERIAL, XHCI, 1, 1), 1);
    assert_eq!(claims(&mut registry, STORAGE, NVME, 0, 1), 1);
    // Jusqu'à la fin de la fenêtre, pas avant.
    registry.at(Some(start + CLAIMS_NS - 1));
    assert_eq!(claims(&mut registry, SERIAL, XHCI, 0, 1), 0);
    registry.at(Some(start + CLAIMS_NS));
    assert_eq!(
        claims(&mut registry, SERIAL, XHCI, 0, 4 * CLAIMS_MAX),
        CLAIMS_MAX
    );
    // La fenêtre de l'autre fonction a commencé en même temps que la première, pas
    // que celle-ci.
    assert_eq!(
        claims(&mut registry, SERIAL, XHCI, 1, 4 * CLAIMS_MAX),
        CLAIMS_MAX
    );
}

#[test]
fn a_claim_too_many_changes_nothing_for_the_holder() {
    let mut registry = machine();
    claims(&mut registry, SERIAL, XHCI, 0, CLAIMS_MAX);
    registry.claimed(0, Interrupt::Msi, 0x1000);
    let take = call(SERIAL, [OP_TAKE, 0x18, What::Registers as u64, 0]);
    let held = registry.decide(&take);
    assert!(matches!(held, Action::Take { slot: 0, .. }));
    assert_eq!(claims(&mut registry, SERIAL, XHCI, 0, 1), 0);
    assert_eq!(registry.decide(&take), held);
}

#[test]
fn without_a_clock_the_claims_of_a_function_do_not_come_back() {
    let mut registry = machine();
    registry.at(None);
    assert_eq!(
        claims(&mut registry, SERIAL, XHCI, 0, 2 * CLAIMS_MAX),
        CLAIMS_MAX
    );
    // Une heure manquée ne rouvre rien, ni une heure qui recule.
    registry.at(Some(5 * CLAIMS_NS));
    assert_eq!(
        claims(&mut registry, SERIAL, XHCI, 0, 2 * CLAIMS_MAX),
        CLAIMS_MAX
    );
    for now in [None, Some(0), Some(6 * CLAIMS_NS - 1)] {
        registry.at(now);
        assert_eq!(claims(&mut registry, SERIAL, XHCI, 0, 1), 0);
    }
    // Une fenêtre commencée quand l'heure manque l'est à la dernière connue.
    registry.at(None);
    assert_eq!(
        claims(&mut registry, SERIAL, XHCI, 1, 2 * CLAIMS_MAX),
        CLAIMS_MAX
    );
    registry.at(Some(6 * CLAIMS_NS));
    assert_eq!(claims(&mut registry, SERIAL, XHCI, 1, 1), 0);
}

#[test]
fn a_function_that_never_starts_exhausts_its_claims_too() {
    let mut registry = machine();
    let words = [OP_CLAIM, u64::from(XHCI), 0, 0];
    for _ in 0..CLAIMS_MAX {
        assert!(matches!(
            registry.decide(&call(SERIAL, words)),
            Action::Claim { slot: 0, .. }
        ));
        registry.failed(0);
    }
    assert_eq!(registry.decide(&call(SERIAL, words)), refused(STATUS_BUSY));
}

#[test]
fn the_registry_is_bounded_and_knows_an_address_once() {
    let mut registry = Registry::new(10);
    assert!(registry.push(function(1, XHCI)));
    assert!(!registry.push(function(1, NVME)));
    assert!(!registry.push(function(2, 0x100_0000)));
    for address in 2..FUNCTIONS as u16 + 1 {
        assert!(registry.push(function(address, XHCI)), "{address}");
    }
    assert!(!registry.push(function(999, XHCI)));
    // Les tables aussi, et le nombre de processeurs.
    for rank in 0..TABLES {
        assert!(registry.table(*b"SSDT"), "{rank}");
    }
    assert!(!registry.table(*b"MCFG"));
    assert_eq!(
        registry.decide(&call(LIST, [OP_LIST, 2, TABLES as u64 - 1, 0])),
        Action::Reply([STATUS_OK, u64::from(u32::from_le_bytes(*b"SSDT")), 0, 0])
    );
    assert_eq!(
        registry.decide(&call(LIST, [OP_LIST, 2, TABLES as u64, 0])),
        refused(STATUS_NONE)
    );
    assert!(!registry.processors(PROCESSORS_MAX + 1));
    assert_eq!(
        registry.decide(&call(LIST, [OP_LIST, 3, 0, 0])),
        refused(STATUS_NONE)
    );
    assert!(registry.processors(PROCESSORS_MAX));
    assert_eq!(
        registry.decide(&call(LIST, [OP_LIST, 3, 0, 0])),
        Action::Reply([STATUS_OK, u64::from(PROCESSORS_MAX), 0, 0])
    );
}

/// Un gestionnaire en mémoire derrière un lien : il répond et confie des
/// poignées numérotées.
struct Manager {
    registry: Registry,
    caller: u64,
    /// Taille annoncée par le noyau pour la prochaine poignée confiée ;
    /// `None` : la taille juste.
    kernel_bytes: Option<u64>,
    discarded: Vec<u64>,
    next_handle: u64,
    /// Les poignées prêtées au gestionnaire, dans l'ordre.
    lent: Vec<u64>,
}

impl Manager {
    fn answer(&mut self, request: &Call) -> (Words, Option<Granted>) {
        match self.registry.decide(request) {
            Action::Reply(words) => (words, None),
            Action::Claim { slot, .. } => {
                (self.registry.claimed(slot, Interrupt::MsiX, 0x4000), None)
            }
            Action::Take { what, pages, .. } => {
                let bytes = match what {
                    What::Registers => 0x4000,
                    What::Dma => u64::from(pages) * 4096,
                    // Jamais d'une fonction ordinaire (`volee.rs`).
                    _ => 0,
                };
                self.next_handle += 1;
                let handle = Granted {
                    handle: self.next_handle,
                    bytes: self.kernel_bytes.unwrap_or(bytes),
                };
                (granted(bytes), Some(handle))
            }
            // L'épingle rend la taille de la mémoire prêtée, 3 pages, sans
            // poignée ; un gestionnaire hostile (`kernel_bytes`) en joint une.
            // La maîtrise du bus coupée : rien d'autre que l'accord.
            Action::Quiesce { .. } => ([STATUS_OK, 0, 0, 0], None),
            Action::Pin { .. } => match self.kernel_bytes {
                None => (granted(3 * 4096), None),
                Some(bytes) => {
                    self.next_handle += 1;
                    let handle = Granted {
                        handle: self.next_handle,
                        bytes,
                    };
                    (granted(3 * 4096), Some(handle))
                }
            },
        }
    }
}

impl Lend for Manager {
    fn call_lending(
        &mut self,
        label: u32,
        words: Words,
        lent: u64,
    ) -> Result<(Words, Option<Granted>), ()> {
        self.lent.push(lent);
        let mut request = call(self.caller, words);
        request.label = label;
        request.handles = 1;
        Ok(self.answer(&request))
    }
}

impl Link for Manager {
    type Error = ();

    fn call_for_handle(
        &mut self,
        label: u32,
        words: Words,
    ) -> Result<(Words, Option<Granted>), ()> {
        let mut request = call(self.caller, words);
        request.label = label;
        Ok(self.answer(&request))
    }

    fn discard(&mut self, handle: u64) {
        self.discarded.push(handle);
    }
}

#[test]
fn a_driver_claims_and_takes_through_its_link() {
    let mut link = Manager {
        registry: machine(),
        caller: SERIAL,
        kernel_bytes: None,
        discarded: Vec::new(),
        next_handle: 40,
        lent: Vec::new(),
    };
    let claimed = claim(&mut link, XHCI, 0, 309).unwrap().unwrap();
    assert_eq!(
        claimed,
        Claim {
            address: 0x0018,
            interrupt: Interrupt::MsiX,
            registers: 0x4000,
            dma_pages: 309
        }
    );
    assert_eq!(take(&mut link, &claimed, What::Registers), Ok(41));
    assert_eq!(take(&mut link, &claimed, What::Dma), Ok(42));
    assert_eq!(take(&mut link, &claimed, What::Interrupt), Ok(43));
    assert!(claim(&mut link, XHCI, 1, 309).unwrap().is_some());
    assert_eq!(claim(&mut link, XHCI, 2, 309), Ok(None));
    assert_eq!(
        claim(&mut link, NVME, 0, 8),
        Err(Error::Refused(STATUS_DENIED))
    );
    // Une taille autre que celle de la première réclamation (zéro page
    // compris) : la fonction est déjà placée.
    assert_eq!(
        claim(&mut link, XHCI, 0, 0),
        Err(Error::Refused(STATUS_BUSY))
    );
    assert_eq!(
        claim(&mut link, XHCI, 0, DMA_PAGES_MAX + 1),
        Err(Error::Refused(STATUS_BAD_REQUEST))
    );
    // Le noyau ne dit pas la taille annoncée : poignée fermée, rien rendu.
    link.kernel_bytes = Some(0x2000);
    assert_eq!(
        take(&mut link, &claimed, What::Registers),
        Err(Error::Malformed)
    );
    assert_eq!(
        take(&mut link, &claimed, What::Interrupt),
        Err(Error::Malformed)
    );
    assert_eq!(link.discarded, [44, 45]);
    // Une fonction que le pilote ne tient pas.
    let other = Claim {
        address: 0x0020,
        ..claimed
    };
    assert_eq!(
        take(&mut link, &other, What::Dma),
        Err(Error::Refused(STATUS_DENIED))
    );
}

/// Lien qui répond toujours ces mots, avec cette poignée.
struct Fixed(Words, Option<Granted>, Vec<u64>);

impl Link for Fixed {
    type Error = u8;

    fn call_for_handle(&mut self, _: u32, _: Words) -> Result<(Words, Option<Granted>), u8> {
        if self.0 == [u64::MAX; 4] {
            return Err(3);
        }
        Ok((self.0, self.1))
    }

    fn discard(&mut self, handle: u64) {
        self.2.push(handle);
    }
}

#[test]
fn a_driver_keeps_nothing_of_an_answer_that_is_not_of_the_protocol() {
    let handle = Some(Granted {
        handle: 9,
        bytes: 0x4000,
    });
    assert_eq!(
        claim(&mut Fixed([u64::MAX; 4], None, Vec::new()), XHCI, 0, 8),
        Err(Error::Link(3))
    );
    for reply in [
        [STATUS_OK, 0x18, 0, 8],
        [STATUS_OK, 0x18, 100, 8],
        [STATUS_OK, 0x18, REGISTERS_MAX + 4096, 8],
        [STATUS_OK, 0x18, 0x4000, 9],
        [STATUS_OK, 0x18 | 3 << 16, 0x4000, 8],
        [STATUS_OK, 0x18 | 1 << 40, 0x4000, 8],
        [STATUS_NONE, 1, 0, 0],
        [0x100, 0, 0, 0],
        [STATUS_BUSY, 0, 0, 1],
    ] {
        let mut link = Fixed(reply, None, Vec::new());
        assert_eq!(
            claim(&mut link, XHCI, 0, 8),
            Err(Error::Malformed),
            "{reply:?}"
        );
    }
    // Une poignée jointe à une réclamation : fermée, même si le reste est
    // juste.
    let mut link = Fixed([STATUS_OK, 0x18, 0x4000, 8], handle, Vec::new());
    assert_eq!(claim(&mut link, XHCI, 0, 8), Err(Error::Malformed));
    assert_eq!(link.2, [9]);
    let mut link = Fixed(status(STATUS_BUSY), None, Vec::new());
    assert_eq!(
        claim(&mut link, XHCI, 0, 8),
        Err(Error::Refused(STATUS_BUSY))
    );

    let claimed = Claim {
        address: 0x18,
        interrupt: Interrupt::Msi,
        registers: 0x4000,
        dma_pages: 8,
    };
    // Prendre : sans poignée, avec une autre taille, avec des mots de trop,
    // avec un refus accompagné d'une poignée.
    let mut link = Fixed(granted(0x4000), None, Vec::new());
    assert_eq!(
        take(&mut link, &claimed, What::Registers),
        Err(Error::Malformed)
    );
    for reply in [
        granted(0x8000),
        [STATUS_OK, 0x4000, 1, 0],
        status(STATUS_DEVICE),
    ] {
        let mut link = Fixed(reply, handle, Vec::new());
        assert_eq!(
            take(&mut link, &claimed, What::Registers),
            Err(Error::Malformed)
        );
        assert_eq!(link.2, [9], "{reply:?}");
    }
    let mut link = Fixed(status(STATUS_DEVICE), None, Vec::new());
    assert_eq!(
        take(&mut link, &claimed, What::Registers),
        Err(Error::Refused(STATUS_DEVICE))
    );
    let mut link = Fixed(granted(0x4000), handle, Vec::new());
    assert_eq!(take(&mut link, &claimed, What::Registers), Ok(9));
    assert!(link.2.is_empty());
}

#[test]
fn no_call_gives_a_function_outside_the_class_of_the_caller() {
    campaign("wire-registre", |rng| {
        let classes = [XHCI, NVME, 0x02_00_00, 0x0C_03_20, 0x1F_00_00, 0x20_00_00];
        let mut registry = Registry::new(rng.below(3000) as u32);
        let mut known = Vec::new();
        for address in 0..rng.below(20) as u16 {
            let class = classes[rng.index(classes.len())];
            if registry.push(function(address, class)) {
                known.push((address, class));
            }
        }
        let masks = [
            SERIAL,
            STORAGE,
            SERIAL | STORAGE,
            0x02_00_00,
            0x02_80_00,
            LIST,
            OLD_MASKS[0],
            OLD_MASKS[1],
            1 << 2,
            0,
            u64::MAX,
            1 << 31,
        ];
        let mut shares: Vec<(u32, u32)> = Vec::new();
        for _ in 0..60 {
            let mask = masks[rng.index(masks.len())];
            let words = if rng.chance(1, 2) {
                [
                    OP_CLAIM,
                    u64::from(classes[rng.index(classes.len())]),
                    rng.below(4),
                    if rng.chance(9, 10) {
                        rng.below(600)
                    } else {
                        rng.next_u64()
                    },
                ]
            } else {
                [
                    [OP_TAKE, OP_LIST, OP_QUIESCE][rng.index(3)],
                    rng.below(22),
                    rng.below(5),
                    rng.below(20) / 19,
                ]
            };
            match registry.decide(&call(mask, words)) {
                Action::Claim { slot, address } => {
                    let class = known.iter().find(|known| known.0 == address).unwrap().1;
                    assert_eq!(u64::from(class), mask);
                    assert_eq!(u64::from(class), words[1]);
                    if rng.chance(1, 5) {
                        registry.failed(slot);
                    } else {
                        registry.claimed(slot, Interrupt::MsiX, 0x1000);
                    }
                }
                Action::Take {
                    address,
                    first,
                    pages,
                    ..
                } => {
                    assert_eq!(registry.owner(address).map(u64::from), Some(mask));
                    assert_eq!(words[0], OP_TAKE);
                    assert!(pages >= 1 && u64::from(pages) <= DMA_PAGES_MAX);
                    // Les parts de l'arène ne se recouvrent jamais.
                    if !shares.contains(&(first, pages)) {
                        for (other, length) in &shares {
                            assert!(first + pages <= *other || other + length <= first);
                        }
                        shares.push((first, pages));
                    }
                }
                // Seul le détenteur fait couper la maîtrise du bus.
                Action::Quiesce { address, .. } => {
                    assert_eq!(registry.owner(address).map(u64::from), Some(mask));
                    assert_eq!(words[0], OP_QUIESCE);
                }
                // Aucune poignée jointe : jamais d'épingle.
                Action::Pin { .. } => panic!("épingle sans poignée jointe"),
                // Seul le droit de lister lit la liste.
                Action::Reply([STATUS_OK, ..]) if words[0] == OP_LIST => assert_eq!(mask, LIST),
                Action::Reply(_) => {}
            }
        }
    });
}

// --- Disposition virtio -----------------------------------------------------

use quartz_wire::registry::{OP_VIRTIO, Part, Region, VirtioLayout, virtio};

/// Classe d'une carte Ethernet, d'un contrôleur réseau « autre » (une
/// carte Wi-Fi) ; droits du pilote filaire et du pilote Wi-Fi.
const ETHERNET: u32 = 0x02_00_00;
const WIRELESS: u32 = 0x02_80_00;
const NETWORK: u64 = ETHERNET as u64;
const WIFI: u64 = WIRELESS as u64;

fn layout() -> VirtioLayout {
    VirtioLayout {
        common: Region {
            offset: 0,
            length: 0x38,
        },
        isr: Region {
            offset: 0x1000,
            length: 4,
        },
        device: Some(Region {
            offset: 0x2000,
            length: 0x100,
        }),
        notify: Region {
            offset: 0x3000,
            length: 0x1000,
        },
        notify_multiplier: 4,
    }
}

/// Deux cartes : une e1000e en 00:02.0, une virtio-net en 00:03.0.
fn network() -> (Registry, usize, usize) {
    let mut registry = Registry::new(100);
    assert!(registry.push(function(0x0010, ETHERNET)));
    assert!(registry.push(function(0x0018, ETHERNET)));
    let Action::Claim { slot: plain, .. } =
        registry.decide(&call(NETWORK, [OP_CLAIM, u64::from(ETHERNET), 0, 4]))
    else {
        panic!()
    };
    registry.claimed(plain, Interrupt::Polled, 0x4000);
    let Action::Claim { slot: modern, .. } =
        registry.decide(&call(NETWORK, [OP_CLAIM, u64::from(ETHERNET), 1, 4]))
    else {
        panic!()
    };
    (registry, plain, modern)
}

#[test]
fn a_virtio_function_describes_its_structures_to_its_holder_only() {
    let (mut registry, _, modern) = network();
    assert_eq!(
        registry.claimed_virtio(modern, Interrupt::Polled, 0x4000, layout())[0],
        STATUS_OK
    );
    let ask = |part: Part| [OP_VIRTIO, 0x0018, part as u64, 0];
    assert_eq!(
        registry.decide(&call(NETWORK, ask(Part::Common))),
        Action::Reply([STATUS_OK, 0, 0x38, 0])
    );
    assert_eq!(
        registry.decide(&call(NETWORK, ask(Part::Notify))),
        Action::Reply([STATUS_OK, 0x3000, 0x1000, 4])
    );
    assert_eq!(
        registry.decide(&call(NETWORK, ask(Part::Isr))),
        Action::Reply([STATUS_OK, 0x1000, 4, 0])
    );
    assert_eq!(
        registry.decide(&call(NETWORK, ask(Part::Device))),
        Action::Reply([STATUS_OK, 0x2000, 0x100, 0])
    );
    // Pas au masque d'un autre ; pas pour une fonction qui n'est pas virtio.
    assert_eq!(
        registry.decide(&call(STORAGE, ask(Part::Common))),
        refused(STATUS_DENIED)
    );
    assert_eq!(
        registry.decide(&call(NETWORK, [OP_VIRTIO, 0x0010, Part::Common as u64, 0])),
        refused(STATUS_NONE)
    );
    for words in [
        [OP_VIRTIO, 0x0018, 0, 0],
        [OP_VIRTIO, 0x0018, 5, 0],
        [OP_VIRTIO, 0x0018, 1, 1],
    ] {
        assert_eq!(
            registry.decide(&call(NETWORK, words)),
            refused(STATUS_BAD_REQUEST),
            "{words:?}"
        );
    }
}

#[test]
fn a_layout_outside_the_registers_is_not_kept() {
    let mut beyond = layout();
    beyond.notify.offset = 0x3800;
    let mut empty = layout();
    empty.isr.length = 0;
    let mut wrapping = layout();
    wrapping.device = Some(Region {
        offset: u32::MAX,
        length: 2,
    });
    for bad in [beyond, empty, wrapping] {
        let (mut registry, _, modern) = network();
        assert_eq!(
            registry.claimed_virtio(modern, Interrupt::Polled, 0x4000, bad),
            status(STATUS_DEVICE)
        );
        assert_eq!(registry.owner(0x0018), None);
    }
}

#[test]
fn a_driver_reads_the_layout_through_its_link() {
    struct Virtio(Registry, Vec<u64>);
    impl Link for Virtio {
        type Error = ();
        fn call_for_handle(
            &mut self,
            label: u32,
            words: Words,
        ) -> Result<(Words, Option<Granted>), ()> {
            let mut request = call(NETWORK, words);
            request.label = label;
            Ok(match self.0.decide(&request) {
                Action::Reply(words) => (words, None),
                Action::Claim { slot, address } => {
                    let words = if address == 0x0018 {
                        self.0
                            .claimed_virtio(slot, Interrupt::Polled, 0x4000, layout())
                    } else {
                        self.0.claimed(slot, Interrupt::Polled, 0x4000)
                    };
                    (words, None)
                }
                Action::Take { .. } | Action::Pin { .. } | Action::Quiesce { .. } => panic!(),
            })
        }
        fn discard(&mut self, handle: u64) {
            self.1.push(handle);
        }
    }
    let mut registry = Registry::new(100);
    assert!(registry.push(function(0x0010, ETHERNET)));
    assert!(registry.push(function(0x0018, ETHERNET)));
    let mut link = Virtio(registry, Vec::new());
    let plain = claim(&mut link, ETHERNET, 0, 4).unwrap().unwrap();
    assert_eq!(virtio(&mut link, &plain), Ok(None));
    let modern = claim(&mut link, ETHERNET, 1, 4).unwrap().unwrap();
    assert_eq!(virtio(&mut link, &modern), Ok(Some(layout())));
    // Une réponse hors des registres annoncés n'est pas gardée.
    let mut fixed = Fixed([STATUS_OK, 0x3F00, 0x200, 0], None, Vec::new());
    assert_eq!(virtio(&mut fixed, &modern), Err(Error::Malformed));
    let mut fixed = Fixed(
        [STATUS_OK, 0, 0x38, 0],
        Some(Granted {
            handle: 5,
            bytes: 0,
        }),
        Vec::new(),
    );
    assert_eq!(virtio(&mut fixed, &modern), Err(Error::Malformed));
    assert_eq!(fixed.2, [5]);
}

// --- Constat L3 de l'audit de l'assemblage du 2026-12-19 ---------------------

/// Une carte filaire en 00:02.0, une carte Wi-Fi en 00:03.0.
fn wired_and_wireless() -> Registry {
    let mut registry = Registry::new(1000);
    assert!(registry.push(function(0x0010, ETHERNET)));
    assert!(registry.push(function(0x0018, WIRELESS)));
    registry
}

/// Le pilote Wi-Fi et le pilote filaire tenaient la même étiquette
/// (`registry:0x4`, toute la classe réseau) : avec elle, le pilote Wi-Fi
/// réclamait la carte filaire et l'obtenait. Cette étiquette n'obtient
/// plus rien.
#[test]
fn the_wireless_driver_does_not_get_the_wired_card() {
    let mut registry = wired_and_wireless();
    assert_eq!(
        registry.decide(&call(1 << 0x02, [OP_CLAIM, u64::from(ETHERNET), 0, 1])),
        refused(STATUS_DENIED)
    );
    assert_eq!(registry.owner(0x0010), None);
}

#[test]
fn the_wired_and_the_wireless_driver_get_nothing_of_each_other() {
    let mut registry = wired_and_wireless();
    let denied = refused(STATUS_DENIED);
    // Chacun réclame la classe de l'autre : refusé, à tout rang.
    for rank in 0..3 {
        assert_eq!(
            registry.decide(&call(WIFI, [OP_CLAIM, u64::from(ETHERNET), rank, 1])),
            denied
        );
        assert_eq!(
            registry.decide(&call(NETWORK, [OP_CLAIM, u64::from(WIRELESS), rank, 1])),
            denied
        );
    }
    assert_eq!(registry.owner(0x0010), None);
    assert_eq!(registry.owner(0x0018), None);
    // Chacun réclame la sienne, et l'obtient.
    assert_eq!(
        registry.decide(&call(NETWORK, [OP_CLAIM, u64::from(ETHERNET), 0, 4])),
        Action::Claim {
            slot: 0,
            address: 0x0010
        }
    );
    registry.claimed_virtio(0, Interrupt::MsiX, 0x4000, layout());
    assert_eq!(
        registry.decide(&call(WIFI, [OP_CLAIM, u64::from(WIRELESS), 0, 256])),
        Action::Claim {
            slot: 1,
            address: 0x0018
        }
    );
    registry.claimed(1, Interrupt::Msi, 0x10_0000);
    // Ni les registres, ni la mémoire DMA, ni l'interruption, ni la
    // disposition virtio de la carte de l'autre.
    for (other, address) in [(WIFI, 0x0010), (NETWORK, 0x0018)] {
        for what in 1..=3 {
            assert_eq!(
                registry.decide(&call(other, [OP_TAKE, address, what, 0])),
                denied,
                "{other:#x} {what}"
            );
        }
        for part in 1..=4 {
            assert_eq!(
                registry.decide(&call(other, [OP_VIRTIO, address, part, 0])),
                denied
            );
        }
    }
    // Une réclamation refusée ne défait pas celle du tenant.
    assert_eq!(
        registry.decide(&call(WIFI, [OP_CLAIM, u64::from(ETHERNET), 0, 4])),
        denied
    );
    assert!(matches!(
        registry.decide(&call(NETWORK, [OP_TAKE, 0x0010, 1, 0])),
        Action::Take { slot: 0, .. }
    ));
    assert!(matches!(
        registry.decide(&call(WIFI, [OP_TAKE, 0x0018, 2, 0])),
        Action::Take {
            slot: 1,
            first: 4,
            pages: 256,
            ..
        }
    ));
}

// --- Constat L4 : la liste du matériel, pour l'inventaire --------------------

use quartz_wire::registry::{function as listed_function, processors, table};

/// Le registre de `machine`, avec trois tables et huit processeurs.
fn listed_machine() -> Registry {
    let mut registry = machine();
    for signature in [*b"FACP", *b"APIC", *b"MCFG"] {
        assert!(registry.table(signature));
    }
    assert!(registry.processors(8));
    registry
}

#[test]
fn the_list_right_reads_the_functions_the_tables_and_the_processors() {
    let mut registry = listed_machine();
    let mut list =
        |listed: u64, rank: u64| registry.decide(&call(LIST, [OP_LIST, listed, rank, 0]));
    // 00:03.0, xHCI, 1af4:1018.
    assert_eq!(
        list(1, 0),
        Action::Reply([
            STATUS_OK,
            0x0018 | 0x0C_03_30 << 16,
            0x1AF4 | 0x1018 << 16,
            0
        ])
    );
    assert_eq!(
        list(1, 2),
        Action::Reply([
            STATUS_OK,
            0x0100 | 0x0C_03_30 << 16,
            0x1AF4 | 0x1100 << 16,
            0
        ])
    );
    assert_eq!(list(1, 3), refused(STATUS_NONE));
    assert_eq!(list(1, u64::MAX), refused(STATUS_NONE));
    assert_eq!(
        list(2, 1),
        Action::Reply([STATUS_OK, u64::from(u32::from_le_bytes(*b"APIC")), 0, 0])
    );
    assert_eq!(list(2, 3), refused(STATUS_NONE));
    assert_eq!(list(2, u64::MAX), refused(STATUS_NONE));
    assert_eq!(list(3, 0), Action::Reply([STATUS_OK, 8, 0, 0]));
    assert_eq!(list(3, 1), refused(STATUS_NONE));
    // Lister ne réclame rien.
    assert_eq!(registry.owner(0x0018), None);
}

#[test]
fn a_driver_does_not_read_the_list() {
    let mut registry = listed_machine();
    registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 8]));
    registry.claimed(0, Interrupt::MsiX, 0x4000);
    for label in [SERIAL, STORAGE, WIFI, OLD_MASKS[0], 0, LIST | 1, u64::MAX] {
        for listed in 1..=3 {
            assert_eq!(
                registry.decide(&call(label, [OP_LIST, listed, 0, 0])),
                refused(STATUS_DENIED),
                "{label:#x} {listed}"
            );
        }
    }
}

#[test]
fn the_inventory_reads_the_list_through_its_link() {
    let mut link = Manager {
        registry: listed_machine(),
        caller: LIST,
        kernel_bytes: None,
        discarded: Vec::new(),
        next_handle: 40,
        lent: Vec::new(),
    };
    assert_eq!(
        listed_function(&mut link, 1),
        Ok(Some(function(0x0020, NVME)))
    );
    assert_eq!(listed_function(&mut link, 3), Ok(None));
    assert_eq!(table(&mut link, 2), Ok(Some(*b"MCFG")));
    assert_eq!(table(&mut link, 3), Ok(None));
    assert_eq!(processors(&mut link), Ok(Some(8)));
    // Il ne réclame ni ne prend rien.
    assert_eq!(
        claim(&mut link, XHCI, 0, 8),
        Err(Error::Refused(STATUS_DENIED))
    );
    // Un pilote, par les mêmes fonctions : refusé.
    link.caller = SERIAL;
    let denied = Error::Refused(STATUS_DENIED);
    assert_eq!(listed_function(&mut link, 0), Err(denied));
    assert_eq!(table(&mut link, 0), Err(denied));
    assert_eq!(processors(&mut link), Err(denied));
    // Un registre qui ne sait pas le nombre de processeurs.
    let mut link = Manager {
        registry: machine(),
        caller: LIST,
        kernel_bytes: None,
        discarded: Vec::new(),
        next_handle: 40,
        lent: Vec::new(),
    };
    assert_eq!(processors(&mut link), Ok(None));
    assert_eq!(table(&mut link, 0), Ok(None));
}

#[test]
fn the_inventory_keeps_nothing_of_a_list_that_is_not_of_the_protocol() {
    let handle = Some(Granted {
        handle: 9,
        bytes: 0x4000,
    });
    let malformed = Error::Malformed;
    assert_eq!(
        listed_function(&mut Fixed([u64::MAX; 4], None, Vec::new()), 0),
        Err(Error::Link(3))
    );
    // Une fonction : rien au-delà de 40 bits, de 32 bits, ni de mot en trop.
    for reply in [
        [STATUS_OK, 1 << 40, 0, 0],
        [STATUS_OK, u64::MAX, 0, 0],
        [STATUS_OK, 0x18, 1 << 32, 0],
        [STATUS_OK, 0x18, 0, 1],
        [STATUS_NONE, 0, 1, 0],
        [0x100, 0, 0, 0],
    ] {
        let mut link = Fixed(reply, None, Vec::new());
        assert_eq!(listed_function(&mut link, 0), Err(malformed), "{reply:?}");
    }
    let mut link = Fixed(
        [STATUS_OK, 0xFF_FFFF_FFFF, 0xFFFF_FFFF, 0],
        None,
        Vec::new(),
    );
    assert_eq!(
        listed_function(&mut link, 0),
        Ok(Some(Function {
            address: 0xFFFF,
            class: 0xFF_FFFF,
            vendor: 0xFFFF,
            device: 0xFFFF
        }))
    );
    // Une table : quatre octets, quelconques, et rien d'autre.
    for reply in [
        [STATUS_OK, 1 << 32, 0, 0],
        [STATUS_OK, 0x4746_434D, 1, 0],
        [STATUS_OK, 0x4746_434D, 0, 1],
    ] {
        let mut link = Fixed(reply, None, Vec::new());
        assert_eq!(table(&mut link, 0), Err(malformed), "{reply:?}");
    }
    let mut link = Fixed([STATUS_OK, 0xFFFF_FF00, 0, 0], None, Vec::new());
    assert_eq!(table(&mut link, 0), Ok(Some([0, 0xFF, 0xFF, 0xFF])));
    // Des processeurs : jamais plus que la borne.
    for reply in [
        [STATUS_OK, u64::from(PROCESSORS_MAX) + 1, 0, 0],
        [STATUS_OK, u64::MAX, 0, 0],
        [STATUS_OK, 8, 1, 0],
    ] {
        let mut link = Fixed(reply, None, Vec::new());
        assert_eq!(processors(&mut link), Err(malformed), "{reply:?}");
    }
    // Une poignée jointe à une liste : fermée, même si le reste est juste.
    let mut link = Fixed([STATUS_OK, 0x18, 0, 0], handle, Vec::new());
    assert_eq!(listed_function(&mut link, 0), Err(malformed));
    assert_eq!(table(&mut link, 0), Err(malformed));
    assert_eq!(processors(&mut link), Err(malformed));
    assert_eq!(link.2, [9, 9, 9]);
    let mut link = Fixed(status(STATUS_DENIED), None, Vec::new());
    assert_eq!(processors(&mut link), Err(Error::Refused(STATUS_DENIED)));
}

/// Trames d'une mémoire épinglée, en pages de 4 Kio.
const KIB4: u64 = 4096;
const MIB2: u64 = 2 << 20;
const GIB1: u64 = 1 << 30;
const GIB512: u64 = 512 << 30;

/// Les tables d'une épingle aux trames toutes lisibles.
fn tables<I: IntoIterator<Item = u64>>(frames: I) -> u64 {
    pin_tables(frames.into_iter().map(Ok::<u64, ()>)).unwrap()
}

/// Au-delà de la borne : la valeur exacte n'importe plus.
const BEYOND: u64 = PIN_TABLES_MAX + 1;

/// Le pire cas d'une épingle : PIN_PAGES_MAX trames éparses hors Miri.
/// Sous Miri, 256 : le compte s'arrête « au-delà » dès que ses 64 places
/// sont prises (au plus 64 trames, une tranche nouvelle au moins par
/// trame dans ces essais), et la suite ne fait que relire des trames par
/// le même chemin (lecture de chaque trame, place manquante) ; les
/// 8 192 trames prenaient près de 500 s de l'horloge de Miri pour un seul
/// essai (0.39.0).
const WORST_PAGES: u64 = if cfg!(miri) { 256 } else { PIN_PAGES_MAX };

#[test]
fn the_tables_of_a_pin_are_counted_level_by_level() {
    // Rien épinglé : aucune table.
    assert_eq!(tables([]), 0);
    // Une page : la racine, un répertoire de répertoires, un répertoire,
    // une table de pages.
    assert_eq!(tables([0x1234_5000]), 4);
    // 512 pages contiguës dans une tranche de 2 Mio : toujours quatre.
    assert_eq!(tables((0..512).map(|i| 0x4000_0000 + i * KIB4)), 4);
    // Une de plus déborde sur la tranche suivante : une table de pages
    // de plus.
    assert_eq!(tables((0..513).map(|i| 0x4000_0000 + i * KIB4)), 5);
    // Image de 2560 × 1600 contiguë (4 000 pages), alignée : huit tranches.
    assert_eq!(tables((0..4000).map(|i| 0x4000_0000 + i * KIB4)), 3 + 8);
    // Pages éparses, une par tranche de 2 Mio : une table par page.
    assert_eq!(tables((0..40).map(|i| i * MIB2)), 3 + 40);
    // Une par tranche de 1 Gio : un répertoire et une table par page.
    assert_eq!(tables((0..10).map(|i| i * GIB1)), 2 + 2 * 10);
    // Une par tranche de 512 Gio : trois tables par page, et la racine.
    assert_eq!(tables((0..3).map(|i| i * GIB512)), 1 + 3 * 3);
    // Adresses au bout de l'espace : aucun débordement.
    assert_eq!(tables([!0xFFF, 0]), 1 + 3 * 2);
}

#[test]
fn frames_alternating_between_two_slices_cost_two_page_tables_not_one_per_frame() {
    // Relecture du correctif, m-B : les tranches distinctes, pas les
    // changements de tranche dans l'ordre des trames.
    assert_eq!(tables([0, MIB2, KIB4, MIB2 + KIB4]), 3 + 2);
    let alternating = (0..4000).map(|i| (i % 2) * MIB2 + (i / 2 % 512) * KIB4);
    assert_eq!(tables(alternating), 3 + 2);
    // Une image dispersée sur 40 tranches, trames mêlées : 40 tables.
    let mixed = (0..4000_u64).map(|i| (i * 7 % 40) * MIB2 + (i / 40) * KIB4);
    assert_eq!(tables(mixed), 3 + 40);
}

#[test]
fn beyond_the_budget_the_count_stops_and_says_beyond() {
    assert_eq!(tables((0..61).map(|i| i * MIB2)), 3 + 61);
    assert_eq!(tables((0..62).map(|i| i * MIB2)), BEYOND);
    assert_eq!(tables((0..100).map(|i| i * MIB2)), BEYOND);
    // Le pire cas d'une épingle de Basalte : 8 192 pages éparses.
    assert_eq!(tables((0..WORST_PAGES).map(|i| i * GIB512)), BEYOND);
    assert_eq!(tables((0..WORST_PAGES).map(|i| i * MIB2)), BEYOND);
}

#[test]
fn the_largest_pin_accepted_costs_exactly_the_budget() {
    // La frontière voulue : « au plus PIN_TABLES_MAX tables », racine
    // comprise. 61 tranches de 2 Mio, une de 1 Gio, une de 512 Gio : 63
    // tranches et la racine, 64 tables, acceptées ; une tranche de plus,
    // 65, refusées. Même frontière par un autre chemin : 31 tranches de
    // 1 Gio (chacune avec sa table de 2 Mio) et une de 512 Gio : 63.
    let largest = tables((0..61).map(|i| i * MIB2));
    assert_eq!(largest, PIN_TABLES_MAX);
    assert!(pin_fits(0, largest));
    assert!(!pin_fits(1, largest));
    let one_more = tables((0..62).map(|i| i * MIB2));
    assert_eq!(one_more, PIN_TABLES_MAX + 1);
    assert!(!pin_fits(0, one_more));
    assert_eq!(tables((0..31).map(|i| i * GIB1)), PIN_TABLES_MAX);
    assert_eq!(tables((0..32).map(|i| i * GIB1)), PIN_TABLES_MAX + 1);
    // Une trame de plus dans une tranche déjà vue, à la frontière, ne
    // coûte rien ; une trame illisible après la frontière refuse encore.
    assert_eq!(
        tables((0..61).map(|i| i * MIB2).chain([60 * MIB2 + KIB4])),
        PIN_TABLES_MAX
    );
    assert_eq!(
        pin_tables((0..62).map(|i| Ok::<u64, ()>(i * MIB2)).chain([Err(())])),
        None
    );
}

#[test]
fn an_unreadable_frame_refuses_the_pin() {
    // Relecture du correctif, m-A : une trame illisible, où qu'elle soit,
    // ne compte pas pour une tranche : l'épingle est refusée.
    assert_eq!(pin_tables([Err::<u64, ()>(())]), None);
    assert_eq!(pin_tables([Ok(0), Err(()), Ok(KIB4)]), None);
    assert_eq!(pin_tables((0..3).map(|_| Err::<u64, ()>(()))), None);
    assert_eq!(pin_tables([Ok::<u64, ()>(0), Ok(KIB4), Err(())]), None);
}

#[test]
fn pins_fit_in_one_budget_of_tables_for_the_whole_manager() {
    assert!(pin_fits(0, PIN_TABLES_MAX));
    assert!(pin_fits(PIN_TABLES_MAX - 11, 11));
    assert!(!pin_fits(PIN_TABLES_MAX - 10, 11));
    assert!(!pin_fits(0, PIN_TABLES_MAX + 1));
    assert!(!pin_fits(u64::MAX, 1));
    assert!(!pin_fits(1, u64::MAX));
    // Une image de 2560 × 1600 contiguë et le curseur tiennent, avec
    // de quoi en refaire une éparse sur 40 tranches.
    let image = tables((0..4000).map(|i| 0x4000_0000 + i * KIB4));
    let cursor = tables((0..4).map(|i| 0x8000_0000 + i * KIB4));
    assert!(pin_fits(image, cursor));
    assert!(pin_fits(image + cursor, 3 + 40));
    // Le pire cas d'une seule épingle ne tient jamais.
    assert!(!pin_fits(0, tables((0..WORST_PAGES).map(|i| i * MIB2))));
    assert!(!pin_fits(0, BEYOND));
}

// Couper la maîtrise du bus (0.39.0, relecture du correctif, n3) : un
// pilote dont la carte n'a pas confirmé son arrêt ne rend pas sa part DMA
// avant que le gestionnaire ait coupé la maîtrise du bus de la fonction.

#[test]
fn only_the_holder_has_the_bus_mastering_of_its_function_cut() {
    let mut registry = machine();
    let cut = |registry: &mut Registry, caller, words| registry.decide(&call(caller, words));
    let words = [OP_QUIESCE, 0x0018, 0, 0];
    // Ni avant la réclamation, ni pendant la mise en service.
    assert_eq!(cut(&mut registry, SERIAL, words), refused(STATUS_DENIED));
    registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 309]));
    assert_eq!(cut(&mut registry, SERIAL, words), refused(STATUS_DENIED));
    registry.claimed(0, Interrupt::MsiX, 0x4000);
    assert_eq!(
        cut(&mut registry, SERIAL, words),
        Action::Quiesce {
            slot: 0,
            address: 0x0018
        }
    );
    // Un autre droit, une autre fonction, une fonction inconnue : refusés.
    for (caller, address) in [
        (STORAGE, 0x0018),
        (LIST, 0x0018),
        (0, 0x0018),
        (u64::MAX, 0x0018),
        (SERIAL, 0x0020),
        (SERIAL, 0x0100),
        (SERIAL, 0x7777),
        (SERIAL, 0x1_0018),
    ] {
        assert_eq!(
            cut(&mut registry, caller, [OP_QUIESCE, address, 0, 0]),
            refused(STATUS_DENIED),
            "{caller:#x} {address:#x}"
        );
    }
    // Un mot de trop, une poignée jointe : hors du protocole.
    for words in [[OP_QUIESCE, 0x0018, 1, 0], [OP_QUIESCE, 0x0018, 0, 1]] {
        assert_eq!(
            cut(&mut registry, SERIAL, words),
            refused(STATUS_BAD_REQUEST),
            "{words:?}"
        );
    }
    let mut handle = call(SERIAL, words);
    handle.handles = 1;
    assert_eq!(registry.decide(&handle), refused(STATUS_BAD_REQUEST));
}

#[test]
fn a_driver_has_the_bus_mastering_cut_through_its_link_and_trusts_only_a_plain_yes() {
    let mut link = Manager {
        registry: machine(),
        caller: SERIAL,
        kernel_bytes: None,
        discarded: Vec::new(),
        next_handle: 40,
        lent: Vec::new(),
    };
    let claimed = claim(&mut link, XHCI, 0, 309).unwrap().unwrap();
    assert_eq!(quiesce(&mut link, &claimed), Ok(()));
    let other = Claim {
        address: 0x0020,
        ..claimed
    };
    assert_eq!(
        quiesce(&mut link, &other),
        Err(Error::Refused(STATUS_DENIED))
    );
    // Lien mort : l'erreur du noyau, jamais un refus ni un accord.
    assert_eq!(
        quiesce(&mut Fixed([u64::MAX; 4], None, Vec::new()), &claimed),
        Err(Error::Link(3))
    );
    // Tout autre accord est hors du protocole ; une poignée jointe est
    // fermée.
    for reply in [
        [STATUS_OK, 1, 0, 0],
        [STATUS_OK, 0, 0, 1],
        [STATUS_DEVICE, 1, 0, 0],
    ] {
        assert_eq!(
            quiesce(&mut Fixed(reply, None, Vec::new()), &claimed),
            Err(Error::Malformed),
            "{reply:?}"
        );
    }
    let mut fixed = Fixed(
        [STATUS_OK, 0, 0, 0],
        Some(Granted {
            handle: 9,
            bytes: 0,
        }),
        Vec::new(),
    );
    assert_eq!(quiesce(&mut fixed, &claimed), Err(Error::Malformed));
    assert_eq!(fixed.2, [9]);
    assert_eq!(
        quiesce(
            &mut Fixed(status(STATUS_DEVICE), None, Vec::new()),
            &claimed
        ),
        Err(Error::Refused(STATUS_DEVICE))
    );
}

#[test]
fn a_dead_link_is_told_apart_from_a_refusal_when_taking() {
    // Ce que le pilote Wi-Fi d'Intel dit avec la raison du noyau (m2 de la
    // relecture de la 0.39.0) : `Link`, jamais `Refused`.
    let claimed = Claim {
        address: 0x0018,
        interrupt: Interrupt::MsiX,
        registers: 0x4000,
        dma_pages: 309,
    };
    for what in [What::Registers, What::Dma, What::Interrupt] {
        assert_eq!(
            take(&mut Fixed([u64::MAX; 4], None, Vec::new()), &claimed, what),
            Err(Error::Link(3))
        );
        assert_eq!(
            take(
                &mut Fixed(status(STATUS_DENIED), None, Vec::new()),
                &claimed,
                what
            ),
            Err(Error::Refused(STATUS_DENIED))
        );
    }
}

/// Une réclamation dont la mise en service échoue ne garde rien de
/// l'arène ; une part déjà confiée, elle, reste à sa fonction : l'ancienne
/// carte pourrait encore y écrire.
#[test]
fn a_failed_claim_gives_its_fresh_pages_back() {
    let mut registry = Registry::new(8);
    assert!(registry.push(function(0x0018, XHCI)));
    assert!(registry.push(function(0x0020, NVME)));
    let claim = |registry: &mut Registry, class: u32, pages: u64| {
        registry.decide(&call(
            u64::from(class),
            [OP_CLAIM, u64::from(class), 0, pages],
        ))
    };
    assert!(matches!(
        claim(&mut registry, XHCI, 8),
        Action::Claim { slot: 0, .. }
    ));
    registry.failed(0);
    // Toute l'arène est de nouveau libre, à une autre taille aussi.
    assert!(matches!(
        claim(&mut registry, NVME, 6),
        Action::Claim { slot: 1, .. }
    ));
    registry.claimed(1, Interrupt::Polled, 4096);
    assert!(matches!(
        claim(&mut registry, XHCI, 2),
        Action::Claim { slot: 0, .. }
    ));
    registry.failed(0);
    // Confiée une fois : une nouvelle mise en service qui échoue ne la
    // rend pas.
    assert!(matches!(
        claim(&mut registry, NVME, 6),
        Action::Claim { slot: 1, .. }
    ));
    registry.failed(1);
    assert_eq!(claim(&mut registry, XHCI, 3), refused(STATUS_BUSY));
    assert_eq!(claim(&mut registry, NVME, 5), refused(STATUS_BUSY));
    assert!(matches!(
        claim(&mut registry, NVME, 6),
        Action::Claim { slot: 1, .. }
    ));
}

/// Les bornes que `docs/design/protocoles.md` promet : les changer est une décision.
#[test]
fn the_bounds_are_the_ones_promised() {
    assert_eq!(
        (CLAIMS_MAX, TAKES_MAX, QUIESCES_MAX, PINNINGS_MAX),
        (16, 256, 16, 64)
    );
    assert_eq!(CLAIMS_NS, 10_000_000_000);
}

/// Les deux sortes de prises ont un seul compte.
#[test]
fn every_kind_of_take_spends_the_same_count() {
    let mut registry = machine();
    let claim = call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 8]);
    assert!(matches!(registry.decide(&claim), Action::Claim { .. }));
    registry.claimed(0, Interrupt::Msi, 0x1000);
    let take = |what: What| call(SERIAL, [OP_TAKE, 0x18, what as u64, 0]);
    assert_eq!(served(&mut registry, &take(What::Registers), 100), 100);
    assert_eq!(served(&mut registry, &take(What::Dma), 200), 156);
    assert_eq!(served(&mut registry, &take(What::Registers), 1), 0);
}

/// Un pilote d'affichage qui tient sa carte, et ses demandes qui coûtent.
fn costly(now: u64) -> (Registry, [(Call, u32); 3]) {
    const DISPLAY: u32 = 0x03_80_00;
    let mut registry = Registry::new(1024);
    assert!(registry.push(function(0x0018, DISPLAY)));
    registry.at(Some(now));
    assert_eq!(claims(&mut registry, u64::from(DISPLAY), DISPLAY, 0, 1), 1);
    registry.claimed(0, Interrupt::Msi, 0x1000);
    let holder = u64::from(DISPLAY);
    let pin = Call {
        handles: 1,
        ..call(holder, [OP_PIN, 0x18, 1, 0])
    };
    let take = call(holder, [OP_TAKE, 0x18, What::Registers as u64, 0]);
    let quiesce = call(holder, [OP_QUIESCE, 0x18, 0, 0]);
    let asked = [(take, 256), (quiesce, 16), (pin, 64)];
    (registry, asked)
}

/// Combien des `count` demandes sont servies ; les autres sont refusées, occupé.
fn served(registry: &mut Registry, asked: &Call, count: u32) -> u32 {
    let mut served = 0;
    for _ in 0..count {
        match registry.decide(asked) {
            Action::Take { .. } | Action::Quiesce { .. } | Action::Pin { .. } => served += 1,
            other => assert_eq!(other, refused(STATUS_BUSY)),
        }
    }
    served
}

#[test]
fn what_costs_the_manager_is_served_a_bounded_number_of_times() {
    let start = CLAIMS_NS / 2;
    let (mut registry, asked) = costly(start);
    // Chacune a son compte, que les autres n'entament pas.
    for (asked, most) in &asked {
        assert_eq!(served(&mut registry, asked, 2 * most), *most);
    }
    // La fenêtre est celle de la réclamation ; rien d'autre ne se perd.
    registry.at(Some(start + CLAIMS_NS - 1));
    for (asked, _) in &asked {
        assert_eq!(served(&mut registry, asked, 1), 0);
    }
    assert_eq!(registry.owner(0x0018), Some(0x03_80_00));
    registry.at(Some(start + CLAIMS_NS));
    for (asked, most) in &asked {
        assert_eq!(served(&mut registry, asked, 2 * most), *most);
    }
    // Sans réclamation, la première demande a ouvert cette fenêtre-ci.
    registry.at(Some(start + 2 * CLAIMS_NS - 1));
    assert_eq!(served(&mut registry, &asked[0].0, 1), 0);
    registry.at(Some(start + 2 * CLAIMS_NS));
    assert_eq!(served(&mut registry, &asked[0].0, 1), 1);
}

/// La réclamation a ouvert la fenêtre de son détenteur : prendre plus tard n'en ouvre
/// pas une autre.
#[test]
fn what_is_served_spends_the_window_of_the_claim() {
    let (mut registry, asked) = costly(0);
    registry.at(Some(CLAIMS_NS / 2));
    for (asked, most) in &asked {
        assert_eq!(served(&mut registry, asked, 2 * most), *most);
    }
    registry.at(Some(CLAIMS_NS - 1));
    for (asked, _) in &asked {
        assert_eq!(served(&mut registry, asked, 1), 0);
    }
    registry.at(Some(CLAIMS_NS));
    for (asked, most) in &asked {
        assert_eq!(served(&mut registry, asked, *most), *most);
    }
}

#[test]
fn claiming_again_does_not_give_back_what_was_served() {
    let (mut registry, asked) = costly(0);
    for (asked, most) in &asked {
        assert_eq!(served(&mut registry, asked, *most), *most);
    }
    assert_eq!(claims(&mut registry, 0x03_80_00, 0x03_80_00, 0, 1), 1);
    registry.claimed(0, Interrupt::Msi, 0x1000);
    for (asked, _) in &asked {
        assert_eq!(served(&mut registry, asked, 1), 0);
    }
}

#[test]
fn a_demand_refused_for_another_reason_is_not_counted() {
    let (mut registry, asked) = costly(0);
    let holder = 0x03_80_00;
    // Aucune page DMA, aucune fenêtre : rien à prendre.
    for what in [What::Dma, What::HostWindow, What::Screen] {
        let take = call(holder, [OP_TAKE, 0x18, what as u64, 0]);
        assert_eq!(registry.decide(&take), refused(STATUS_NONE));
    }
    for (asked, most) in &asked {
        let stranger = Call {
            caller: u64::from(XHCI),
            ..*asked
        };
        assert_eq!(registry.decide(&stranger), refused(STATUS_DENIED));
        assert_eq!(served(&mut registry, asked, *most), *most);
    }
}

#[test]
fn a_host_window_refused_for_being_asked_too_often_is_not_lost() {
    let (mut registry, asked) = costly(0);
    assert!(registry.window(0, 4096));
    let (take, most) = &asked[0];
    assert_eq!(served(&mut registry, take, *most), *most);
    let window = call(0x03_80_00, [OP_TAKE, 0x18, What::HostWindow as u64, 0]);
    assert_eq!(registry.decide(&window), refused(STATUS_BUSY));
    registry.at(Some(CLAIMS_NS));
    assert!(matches!(registry.decide(&window), Action::Take { .. }));
}
