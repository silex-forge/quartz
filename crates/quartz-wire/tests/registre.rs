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
    Action, Claim, DMA_PAGES_MAX, Error, FUNCTIONS, Function, Granted, Interrupt, LABEL, Link,
    OP_CLAIM, OP_LIST, OP_TAKE, PROCESSORS_MAX, REGISTERS_MAX, RIGHT_LIST, Registry,
    STATUS_BAD_REQUEST, STATUS_BUSY, STATUS_DENIED, STATUS_DEVICE, STATUS_NONE, STATUS_OK, TABLES,
    What, claim, granted, status, take,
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
        [OP_CLAIM, u64::from(XHCI), 0, 0],
        [OP_CLAIM, u64::from(XHCI), 0, DMA_PAGES_MAX + 1],
        [OP_CLAIM, u64::from(XHCI), 0, u64::MAX],
        [OP_TAKE, 0x0018, 0, 0],
        [OP_TAKE, 0x0018, 4, 0],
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
            first: 309,
            pages: 38
        }
    );
    assert_eq!(granted(0x4000), [STATUS_OK, 0x4000, 0, 0]);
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
        Ok(match self.registry.decide(&request) {
            Action::Reply(words) => (words, None),
            Action::Claim { slot, .. } => {
                (self.registry.claimed(slot, Interrupt::MsiX, 0x4000), None)
            }
            Action::Take { what, pages, .. } => {
                let bytes = match what {
                    What::Registers => 0x4000,
                    What::Dma => u64::from(pages) * 4096,
                    What::Interrupt => 0,
                };
                self.next_handle += 1;
                let handle = Granted {
                    handle: self.next_handle,
                    bytes: self.kernel_bytes.unwrap_or(bytes),
                };
                (granted(bytes), Some(handle))
            }
        })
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
    assert_eq!(
        claim(&mut link, XHCI, 0, 0),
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
                    [OP_TAKE, OP_LIST][rng.index(2)],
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
                Action::Take { .. } => panic!(),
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
