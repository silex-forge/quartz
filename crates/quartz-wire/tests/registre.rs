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
    Action, Claim, DMA_PAGES_MAX, Error, FUNCTIONS, Granted, Interrupt, LABEL, Link, OP_CLAIM,
    OP_TAKE, REGISTERS_MAX, Registry, STATUS_BAD_REQUEST, STATUS_BUSY, STATUS_DENIED,
    STATUS_DEVICE, STATUS_NONE, STATUS_OK, What, claim, granted, status, take,
};
use quartz_wire::{Call, Words};

/// Classe d'un contrôleur xHCI, d'un contrôleur NVMe.
const XHCI: u32 = 0x0C_03_30;
const NVME: u32 = 0x01_08_02;
/// Masques : bus série (classe de base 0x0C), stockage (0x01).
const SERIAL: u64 = 1 << 0x0C;
const STORAGE: u64 = 1 << 0x01;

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
    assert!(registry.push(0x0018, XHCI));
    assert!(registry.push(0x0020, NVME));
    assert!(registry.push(0x0100, XHCI));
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
    // Une classe voisine du même masque : aucune fonction.
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_CLAIM, 0x0C_03_20, 0, 1])),
        refused(STATUS_NONE)
    );
}

#[test]
fn the_mask_of_the_manifest_bounds_what_a_driver_may_claim() {
    let mut registry = machine();
    let denied = refused(STATUS_DENIED);
    // Le pilote USB ne réclame pas un disque, même s'il en connaît la
    // classe ; ni rien avec un masque nul ou plus large que 32 bits.
    assert_eq!(
        registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(NVME), 0, 8])),
        denied
    );
    assert_eq!(
        registry.decide(&call(0, [OP_CLAIM, u64::from(XHCI), 0, 8])),
        denied
    );
    assert_eq!(
        registry.decide(&call(SERIAL | 1 << 32, [OP_CLAIM, u64::from(XHCI), 0, 8])),
        denied
    );
    // Une classe de base au-delà de 31 n'a pas de bit.
    assert_eq!(
        registry.decide(&call(u64::from(u32::MAX), [OP_CLAIM, 0x40_00_00, 0, 8])),
        denied
    );
    assert_eq!(registry.owner(0x0020), None);
    // Avec le bon masque, oui.
    assert!(matches!(
        registry.decide(&call(STORAGE, [OP_CLAIM, u64::from(NVME), 0, 8])),
        Action::Claim { slot: 1, .. }
    ));
    // Un masque de deux classes permet les deux.
    let mut registry = machine();
    for class in [XHCI, NVME] {
        assert!(matches!(
            registry.decide(&call(SERIAL | STORAGE, [OP_CLAIM, u64::from(class), 0, 8])),
            Action::Claim { .. }
        ));
    }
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
    // Un autre masque, une autre fonction, une fonction inconnue : le
    // même refus.
    assert_eq!(
        take(&mut registry, STORAGE, 0x0018, What::Dma),
        refused(STATUS_DENIED)
    );
    assert_eq!(
        take(&mut registry, SERIAL | STORAGE, 0x0018, What::Dma),
        refused(STATUS_DENIED)
    );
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
fn a_function_belongs_to_one_mask_and_keeps_its_share_of_the_arena() {
    let mut registry = machine();
    let both = SERIAL | STORAGE;
    registry.decide(&call(SERIAL, [OP_CLAIM, u64::from(XHCI), 0, 309]));
    // Tenue dès la réclamation : un autre masque qui permet la classe est
    // refusé.
    assert_eq!(
        registry.decide(&call(both, [OP_CLAIM, u64::from(XHCI), 0, 309])),
        refused(STATUS_BUSY)
    );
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
    assert!(registry.push(1, XHCI));
    assert!(!registry.push(1, NVME));
    assert!(!registry.push(2, 0x100_0000));
    for address in 2..FUNCTIONS as u16 + 1 {
        assert!(registry.push(address, XHCI), "{address}");
    }
    assert!(!registry.push(999, XHCI));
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
fn no_call_gives_a_function_outside_the_mask_or_held_by_another() {
    campaign("wire-registre", |rng| {
        let classes = [XHCI, NVME, 0x02_00_00, 0x0C_03_20, 0x1F_00_00, 0x20_00_00];
        let mut registry = Registry::new(rng.below(3000) as u32);
        let mut known = Vec::new();
        for address in 0..rng.below(20) as u16 {
            let class = classes[rng.index(classes.len())];
            if registry.push(address, class) {
                known.push((address, class));
            }
        }
        let masks = [
            SERIAL,
            STORAGE,
            SERIAL | STORAGE,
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
                [OP_TAKE, rng.below(22), rng.below(5), rng.below(20) / 19]
            };
            match registry.decide(&call(mask, words)) {
                Action::Claim { slot, address } => {
                    let class = known.iter().find(|known| known.0 == address).unwrap().1;
                    assert!(mask <= u64::from(u32::MAX) && mask & 1 << (class >> 16) != 0);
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
                    assert_eq!(registry.owner(address), Some(mask as u32));
                    assert!(pages >= 1 && u64::from(pages) <= DMA_PAGES_MAX);
                    // Les parts de l'arène ne se recouvrent jamais.
                    if !shares.contains(&(first, pages)) {
                        for (other, length) in &shares {
                            assert!(first + pages <= *other || other + length <= first);
                        }
                        shares.push((first, pages));
                    }
                }
                Action::Reply(_) => {}
            }
        }
    });
}

// --- Disposition virtio -----------------------------------------------------

use quartz_wire::registry::{OP_VIRTIO, Part, Region, VirtioLayout, virtio};

/// Classe d'une carte Ethernet ; masque du réseau (classe de base 0x02).
const ETHERNET: u32 = 0x02_00_00;
const NETWORK: u64 = 1 << 0x02;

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
    assert!(registry.push(0x0010, ETHERNET));
    assert!(registry.push(0x0018, ETHERNET));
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
    assert!(registry.push(0x0010, ETHERNET));
    assert!(registry.push(0x0018, ETHERNET));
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
