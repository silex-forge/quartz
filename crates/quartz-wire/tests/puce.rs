//! Le droit sur une puce : un pilote dont le manifeste restreint le droit
//! à une liste de couples fabricant:périphérique n'obtient du gestionnaire
//! que les fonctions de sa classe **et** de sa liste.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_essai::{XorShift, campaign};
use quartz_wire::chips::{
    CHIPS_MAX, Chip, Chips, Malformed, RIGHTS_MAX, TABLE_BYTES_MAX, is_chip_right,
};
use quartz_wire::registry::{
    Action, Function, Interrupt, LABEL, OP_CLAIM, OP_TAKE, OP_VIRTIO, RIGHT_LIST, Registry,
    STATUS_DENIED, STATUS_NONE, What, status,
};
use quartz_wire::{Call, Words};

/// Classe des cartes Wi-Fi (réseau « autre ») et des cartes Ethernet.
const WIRELESS: u32 = 0x02_80_00;
const ETHERNET: u32 = 0x02_00_00;
/// La puce du pilote Wi-Fi : RTL8851BE, Realtek 10ec:b851.
const RTL8851BE: Chip = Chip {
    vendor: 0x10EC,
    device: 0xB851,
};
/// Une carte Wi-Fi d'un autre fabricant, de la même classe.
const OTHER_MAKER: Chip = Chip {
    vendor: 0x8086,
    device: 0x2723,
};
/// Le droit du pilote Wi-Fi : la puce n° 1, classe 02.80.00.
const WIFI_RIGHT: u32 = 0x0102_8000;
/// La table du gestionnaire qui va avec.
const TABLE: &[u8] = b"# droits par puce\n0x01028000 = 10ec:b851\n";

fn call(caller: u32, words: Words) -> Call {
    Call {
        caller: u64::from(caller),
        label: LABEL,
        bytes: 0,
        handles: 0,
        words,
    }
}

fn refused(refusal: u64) -> Action {
    Action::Reply(status(refusal))
}

fn card(address: u16, class: u32, chip: Chip) -> Function {
    Function {
        address,
        class,
        vendor: chip.vendor,
        device: chip.device,
    }
}

/// Une carte Wi-Fi d'un autre fabricant en 00:05.0, puis la RTL8851BE en
/// 00:06.0 ; la table de [`TABLE`].
fn two_wireless_cards() -> Registry {
    let mut registry = Registry::new(1000);
    assert!(registry.push(card(0x0028, WIRELESS, OTHER_MAKER)));
    assert!(registry.push(card(0x0030, WIRELESS, RTL8851BE)));
    registry.restrict(Chips::parse(TABLE).unwrap());
    registry
}

fn claim(registry: &mut Registry, caller: u32, class: u32, rank: u64) -> Action {
    registry.decide(&call(caller, [OP_CLAIM, u64::from(class), rank, 4]))
}

#[test]
fn the_wireless_driver_does_not_get_a_card_of_another_maker() {
    let mut registry = two_wireless_cards();
    // Son rang 0 est sa puce : la carte de l'autre fabricant ne compte pas.
    assert_eq!(
        claim(&mut registry, WIFI_RIGHT, WIRELESS, 0),
        Action::Claim {
            slot: 1,
            address: 0x0030
        }
    );
    assert_eq!(
        claim(&mut registry, WIFI_RIGHT, WIRELESS, 1),
        refused(STATUS_NONE)
    );
    // Rien de la carte de l'autre fabricant, à aucune demande.
    for what in [What::Registers, What::Dma, What::Interrupt] {
        assert_eq!(
            registry.decide(&call(WIFI_RIGHT, [OP_TAKE, 0x0028, what as u64, 0])),
            refused(STATUS_DENIED)
        );
    }
    assert_eq!(
        registry.decide(&call(WIFI_RIGHT, [OP_VIRTIO, 0x0028, 1, 0])),
        refused(STATUS_DENIED)
    );
    assert_eq!(registry.owner(0x0028), None);

    // Seule, la carte de l'autre fabricant reste invisible.
    let mut alone = Registry::new(1000);
    assert!(alone.push(card(0x0028, WIRELESS, OTHER_MAKER)));
    alone.restrict(Chips::parse(TABLE).unwrap());
    assert_eq!(
        claim(&mut alone, WIFI_RIGHT, WIRELESS, 0),
        refused(STATUS_NONE)
    );
    assert_eq!(alone.owner(0x0028), None);
}

#[test]
fn the_wireless_driver_gets_its_chip_and_keeps_it() {
    let mut registry = two_wireless_cards();
    assert!(matches!(
        claim(&mut registry, WIFI_RIGHT, WIRELESS, 0),
        Action::Claim { slot: 1, .. }
    ));
    assert_eq!(
        registry.claimed(1, Interrupt::Msi, 0x10_0000),
        [0, 0x0030 | 1 << 16, 0x10_0000, 4]
    );
    assert_eq!(registry.owner(0x0030), Some(WIFI_RIGHT));
    assert!(matches!(
        registry.decide(&call(
            WIFI_RIGHT,
            [OP_TAKE, 0x0030, What::Registers as u64, 0]
        )),
        Action::Take {
            slot: 1,
            address: 0x0030,
            ..
        }
    ));
    // Le droit de la classe entière n'est pas le même demandeur : il ne
    // prend rien de la puce tenue, et ne la réclame pas.
    assert_eq!(
        registry.decide(&call(
            WIRELESS,
            [OP_TAKE, 0x0030, What::Registers as u64, 0]
        )),
        refused(STATUS_DENIED)
    );
    assert_eq!(
        claim(&mut registry, WIRELESS, WIRELESS, 1),
        refused(STATUS_DENIED)
    );
    assert_eq!(registry.owner(0x0030), Some(WIFI_RIGHT));
    // Un pilote Wi-Fi relancé réclame de nouveau, et l'obtient.
    assert!(matches!(
        claim(&mut registry, WIFI_RIGHT, WIRELESS, 0),
        Action::Claim { slot: 1, .. }
    ));
}

#[test]
fn a_chip_right_claims_only_its_own_class() {
    let mut registry = Registry::new(1000);
    assert!(registry.push(card(0x0028, ETHERNET, RTL8851BE)));
    assert!(registry.push(card(0x0030, WIRELESS, RTL8851BE)));
    registry.restrict(Chips::parse(TABLE).unwrap());
    // La bonne puce, dans une autre classe : refusée.
    assert_eq!(
        claim(&mut registry, WIFI_RIGHT, ETHERNET, 0),
        refused(STATUS_DENIED)
    );
    assert_eq!(
        registry.decide(&call(
            WIFI_RIGHT,
            [OP_TAKE, 0x0028, What::Registers as u64, 0]
        )),
        refused(STATUS_DENIED)
    );
    assert!(matches!(
        claim(&mut registry, WIFI_RIGHT, WIRELESS, 0),
        Action::Claim { slot: 1, .. }
    ));
}

#[test]
fn a_chip_right_without_a_list_is_refused_everything() {
    // Sans table, avec une table vide, ou avec une table qui ne la nomme
    // pas, l'étiquette d'une puce n'ouvre rien.
    let tables: [Option<&[u8]>; 3] = [None, Some(b""), Some(b"0x02028000 = 8086:2723\n")];
    for table in tables {
        let mut registry = Registry::new(1000);
        assert!(registry.push(card(0x0030, WIRELESS, RTL8851BE)));
        if let Some(table) = table {
            registry.restrict(Chips::parse(table).unwrap());
        }
        assert_eq!(
            claim(&mut registry, WIFI_RIGHT, WIRELESS, 0),
            refused(STATUS_DENIED),
            "{table:?}"
        );
        assert_eq!(registry.owner(0x0030), None);
    }
}

#[test]
fn an_empty_or_malformed_list_refuses_the_whole_table() {
    let malformed: [&[u8]; 30] = [
        // Liste vide, virgule de trop, séparateurs manquants.
        b"0x01028000 =\n",
        b"0x01028000 = \n",
        b"0x01028000 = 10ec:b851,\n",
        b"0x01028000 = ,10ec:b851\n",
        b"0x01028000 10ec:b851\n",
        b"0x01028000 = 10ecb851\n",
        b"0x01028000 = 10ec:b851 8086:2723\n",
        // Chiffres : quatre exactement, hexadécimaux.
        b"0x01028000 = 10e:b851\n",
        b"0x01028000 = 10ec:b8510\n",
        b"0x01028000 = 10eg:b851\n",
        b"0x01028000 = +0ec:b851\n",
        // Fabricants qui n'existent pas.
        b"0x01028000 = 0000:b851\n",
        b"0x01028000 = ffff:b851\n",
        // Le droit : hexadécimal préfixé, une puce et une classe.
        b"01028000 = 10ec:b851\n",
        b"0x = 10ec:b851\n",
        b"0x1028000g = 10ec:b851\n",
        b"0x101028000 = 10ec:b851\n",
        b"0x028000 = 10ec:b851\n",
        b"0x01000000 = 10ec:b851\n",
        b"0x00000000 = 10ec:b851\n",
        // Deux fois le même droit, deux fois la même puce.
        b"0x01028000 = 10ec:b851\n0x01028000 = 10ec:b852\n",
        b"0x01028000 = 10ec:b851, 10ec:b851\n",
        // Un caractère hors de la forme texte.
        b"0x01028000 = 10ec:b851\r\n",
        b"0x01028000 =\t10ec:b851\x00\n",
        "0x01028000 = 10ec:b851 # é\n".as_bytes(),
        b"0x01028000 == 10ec:b851\n",
        b"= 10ec:b851\n",
        b"0x01028000\n",
        // Une ligne juste qui suit une ligne fausse : tout est refusé.
        b"0x01028000 = 10ec\n0x02028000 = 8086:2723\n",
        b"0x02028000 = 8086:2723\nnimporte quoi\n",
    ];
    for text in malformed {
        assert!(
            Chips::parse(text).is_err(),
            "{:?}",
            String::from_utf8_lossy(text)
        );
    }
    // La ligne fautive est nommée, à partir de 1.
    assert_eq!(
        Chips::parse(b"# x\n0x01028000 = 10ec:b851\n\n0x02028000 = 8086\n"),
        Err(Malformed { line: 4 })
    );
    // Une table refusée ne laisse rien au registre : le gestionnaire
    // garde la table vide, qui refuse toute puce.
    assert!(!Chips::none().holds(WIFI_RIGHT));
}

#[test]
fn the_table_accepts_comments_blanks_and_spaces() {
    let chips = Chips::parse(
        b"# droits par puce du gestionnaire\n\
          \n\
          0x01028000 = 10ec:b851   # RTL8851BE\n\
          \t0x02028000=8086:2723,8086:2725 ,  8086:A0F0\n\
          0x0302_0000 = 10EC:8168\n",
    );
    // Le tiret bas n'est pas un chiffre : refusé.
    assert!(chips.is_err());
    let chips = Chips::parse(
        b"# droits par puce du gestionnaire\n\
          \n\
          0x01028000 = 10ec:b851   # RTL8851BE\n\
          \t0x02028000=8086:2723,8086:2725 ,  8086:A0F0\n\
          0x03020000 = 10EC:8168",
    )
    .unwrap();
    assert!(chips.allows(WIFI_RIGHT, 0x10EC, 0xB851));
    assert!(!chips.allows(WIFI_RIGHT, 0x8086, 0x2723));
    assert!(chips.allows(0x0202_8000, 0x8086, 0x2725));
    assert!(chips.allows(0x0202_8000, 0x8086, 0xA0F0));
    assert!(chips.allows(0x0302_0000, 0x10EC, 0x8168));
    assert!(!chips.allows(0x0302_0000, 0x10EC, 0xB851));
    assert!(!chips.allows(0x0402_0000, 0x10EC, 0x8168));
    assert_eq!(Chips::parse(b"").unwrap(), Chips::none());
    assert_eq!(Chips::parse(b"\n# rien\n   \n").unwrap(), Chips::none());
}

#[test]
fn the_table_is_bounded() {
    // Autant de droits et de puces que permis : accepté.
    let mut text = String::new();
    for right in 1..=RIGHTS_MAX {
        text += &format!("0x{right:02x}028000 =");
        for chip in 0..CHIPS_MAX {
            text += &format!(" 10ec:{chip:04x},");
        }
        text.pop();
        text.push('\n');
    }
    assert!(text.len() <= TABLE_BYTES_MAX);
    let chips = Chips::parse(text.as_bytes()).unwrap();
    assert!(chips.allows(
        (RIGHTS_MAX as u32) << 24 | WIRELESS,
        0x10EC,
        CHIPS_MAX as u16 - 1
    ));
    // Un droit de plus, une puce de plus : refusé.
    let more = format!("{text}0x{:02x}028000 = 10ec:b851\n", RIGHTS_MAX + 1);
    assert!(Chips::parse(more.as_bytes()).is_err());
    let mut wide = String::from("0x01028000 = 10ec:0000");
    for chip in 1..=CHIPS_MAX {
        wide += &format!(", 10ec:{chip:04x}");
    }
    assert!(Chips::parse(wide.as_bytes()).is_err());
    // Trop long, même fait de commentaires.
    let long = vec![b'#'; TABLE_BYTES_MAX + 1];
    assert_eq!(Chips::parse(&long), Err(Malformed { line: 0 }));
    let exact = vec![b'#'; TABLE_BYTES_MAX];
    assert_eq!(Chips::parse(&exact), Ok(Chips::none()));
}

#[test]
fn a_chip_right_has_a_chip_number_and_a_class() {
    assert!(is_chip_right(WIFI_RIGHT));
    assert!(is_chip_right(0xFF02_8000));
    assert!(is_chip_right(0x0100_0001));
    assert!(!is_chip_right(WIRELESS));
    assert!(!is_chip_right(RIGHT_LIST));
    assert!(!is_chip_right(0x0200_0000));
    assert!(!is_chip_right(0));
}

/// Une table quelconque, et le modèle qu'elle décrit.
fn random_table(rng: &mut XorShift) -> (String, Vec<(u32, Vec<Chip>)>) {
    let mut model: Vec<(u32, Vec<Chip>)> = Vec::new();
    let mut text = String::new();
    for _ in 0..rng.index(RIGHTS_MAX + 1) {
        let right = (1 + rng.below(255) as u32) << 24 | (1 + rng.below(0xFF_FFFF) as u32);
        if model.iter().any(|(known, _)| *known == right) {
            continue;
        }
        let mut chips: Vec<Chip> = Vec::new();
        for _ in 0..1 + rng.index(CHIPS_MAX) {
            let chip = Chip {
                vendor: 1 + rng.below(0xFFFE) as u16,
                device: rng.next_u16(),
            };
            if !chips.contains(&chip) {
                chips.push(chip);
            }
        }
        let list: Vec<String> = chips
            .iter()
            .map(|chip| format!("{:04x}:{:04X}", chip.vendor, chip.device))
            .collect();
        text += &format!("{right:#010x} = {}", list.join(", "));
        if rng.chance(1, 3) {
            text += "  # commentaire";
        }
        text += "\n";
        if rng.chance(1, 4) {
            text += "\n";
        }
        model.push((right, chips));
    }
    (text, model)
}

#[test]
fn fuzz_a_table_says_exactly_what_it_lists() {
    campaign("wire-puces-table", |rng| {
        let (text, model) = random_table(rng);
        let chips = Chips::parse(text.as_bytes()).unwrap();
        for (right, list) in &model {
            assert!(chips.holds(*right));
            for chip in list {
                assert!(chips.allows(*right, chip.vendor, chip.device));
            }
        }
        // Un couple, un droit quelconques : permis si et seulement si le
        // modèle le dit.
        for _ in 0..8 {
            let right = rng.next_u32();
            let chip = Chip {
                vendor: rng.next_u16(),
                device: rng.next_u16(),
            };
            let expected = model
                .iter()
                .any(|(known, list)| *known == right && list.contains(&chip));
            assert_eq!(chips.allows(right, chip.vendor, chip.device), expected);
        }
    });
}

#[test]
fn fuzz_a_damaged_table_is_refused_or_says_no_more_than_its_text() {
    campaign("wire-puces-texte", |rng| {
        let (text, _) = random_table(rng);
        let mut bytes = text.into_bytes();
        // Quelques octets changés, retirés ou ajoutés, parfois n'importe
        // quoi.
        if rng.chance(1, 8) {
            bytes = vec![0; rng.index(TABLE_BYTES_MAX + 64)];
            rng.fill(&mut bytes);
        } else {
            for _ in 0..1 + rng.index(4) {
                let at = rng.index(bytes.len() + 1);
                match rng.below(3) {
                    0 if at < bytes.len() => bytes[at] = rng.byte(),
                    1 if at < bytes.len() => {
                        bytes.remove(at);
                    }
                    _ => bytes.insert(at, rng.byte()),
                }
            }
        }
        let Ok(chips) = Chips::parse(&bytes) else {
            return;
        };
        // Acceptée : chaque droit qu'elle tient est celui d'une puce, et
        // chacun est écrit dans le texte.
        let text = String::from_utf8(bytes).unwrap().to_ascii_lowercase();
        for _ in 0..8 {
            let right = (1 + rng.below(255) as u32) << 24 | rng.below(0x100_0000) as u32;
            if chips.holds(right) {
                assert!(is_chip_right(right));
                assert!(text.contains(&format!("{right:x}")), "{right:#x} {text}");
            }
        }
    });
}

#[test]
fn fuzz_no_chip_right_gets_a_function_outside_its_list() {
    campaign("wire-puces-registre", |rng| {
        let (text, model) = random_table(rng);
        let chips = Chips::parse(text.as_bytes()).unwrap();
        let mut registry = Registry::new(4096);
        let mut functions = Vec::new();
        for address in 0..rng.below(12) as u16 {
            // Des classes et des puces tirées de la table, ou non.
            let (class, chip) = match model.get(rng.index(model.len() + 1)) {
                Some((right, list)) if rng.chance(2, 3) => (
                    right & 0xFF_FFFF,
                    if rng.chance(1, 2) {
                        list[rng.index(list.len())]
                    } else {
                        Chip {
                            vendor: rng.next_u16(),
                            device: rng.next_u16(),
                        }
                    },
                ),
                _ => (
                    rng.below(0x100_0000) as u32,
                    Chip {
                        vendor: rng.next_u16(),
                        device: rng.next_u16(),
                    },
                ),
            };
            let function = card(address, class, chip);
            assert!(registry.push(function));
            functions.push(function);
        }
        registry.restrict(chips);
        for _ in 0..24 {
            let caller = match model.get(rng.index(model.len() + 1)) {
                Some((right, _)) => *right,
                None => rng.next_u32(),
            };
            let class = if rng.chance(3, 4) {
                caller & 0xFF_FFFF
            } else {
                rng.below(0x100_0000) as u32
            };
            let words = match rng.below(3) {
                0 => [OP_CLAIM, u64::from(class), rng.below(4), 1 + rng.below(4)],
                1 => [OP_TAKE, rng.below(14), 1 + rng.below(3), 0],
                _ => [OP_VIRTIO, rng.below(14), 1 + rng.below(4), 0],
            };
            let action = registry.decide(&call(caller, words));
            let slot = match action {
                Action::Claim { slot, .. } | Action::Take { slot, .. } => slot,
                Action::Reply(_) => continue,
            };
            let function = functions[slot];
            if is_chip_right(caller) {
                let (_, list) = model.iter().find(|(right, _)| *right == caller).unwrap();
                assert_eq!(function.class, caller & 0xFF_FFFF);
                assert!(list.contains(&Chip {
                    vendor: function.vendor,
                    device: function.device
                }));
            }
            if let Action::Claim { slot, .. } = action {
                let _ = registry.claimed(slot, Interrupt::Polled, 0x1000);
            }
        }
    });
}
