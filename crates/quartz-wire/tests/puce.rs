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
    Action, CLAIMS_MAX, CLAIMS_NS, Function, Interrupt, LABEL, OP_CLAIM, OP_TAKE, OP_VIRTIO,
    RIGHT_LIST, Registry, STATUS_BUSY, STATUS_DENIED, STATUS_NONE, TALLIES, What, status,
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
fn the_wireless_driver_gets_its_chip_keeps_it_and_claims_it_again() {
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
    // prend rien de la puce tenue, et ne la voit même pas (elle est
    // réservée à son droit par puce) : son rang 0 est l'autre carte, il
    // n'a pas de rang 1.
    assert_eq!(
        registry.decide(&call(
            WIRELESS,
            [OP_TAKE, 0x0030, What::Registers as u64, 0]
        )),
        refused(STATUS_DENIED)
    );
    assert_eq!(
        claim(&mut registry, WIRELESS, WIRELESS, 1),
        refused(STATUS_NONE)
    );
    assert_eq!(registry.owner(0x0030), Some(WIFI_RIGHT));
    // La même étiquette réclame de nouveau la carte qu'elle tient, et
    // l'obtient : c'est tout ce que cet essai montre. La relance d'un
    // processus (mort, capacités défaites, nouvelle instance) n'est pas
    // représentée ici ; les scénarios gpu-mort et usb-mort la jouent pour
    // d'autres pilotes, aucun pour le pilote Wi-Fi.
    assert!(matches!(
        claim(&mut registry, WIFI_RIGHT, WIRELESS, 0),
        Action::Claim { slot: 1, .. }
    ));
}

/// La carte Intel AX211 et le droit de son pilote (puce n° 3).
const AX211: Chip = Chip {
    vendor: 0x8086,
    device: 0x7E40,
};
const IWL_RIGHT: u32 = 0x0302_8000;

#[test]
fn a_bare_class_right_never_gets_a_chip_that_has_its_own_right() {
    // Relecture de la 0.37.0 : un manifeste qui tiendrait
    // `registry:0x028000` ne doit recevoir ni la RTL8851BE ni l'AX211,
    // que leurs pilotes restreints soient là ou non ; une carte que la
    // table ne nomme pas lui reste ouverte.
    let table = b"0x01028000 = 10ec:b851\n0x03028000 = 8086:7e40\n";
    let mut registry = Registry::new(1000);
    assert!(registry.push(card(0x0028, WIRELESS, AX211)));
    assert!(registry.push(card(0x0030, WIRELESS, RTL8851BE)));
    assert!(registry.push(card(0x0038, WIRELESS, OTHER_MAKER)));
    registry.restrict(Chips::parse(table).unwrap());
    assert_eq!(
        claim(&mut registry, WIRELESS, WIRELESS, 0),
        Action::Claim {
            slot: 2,
            address: 0x0038
        }
    );
    assert_eq!(
        claim(&mut registry, WIRELESS, WIRELESS, 1),
        refused(STATUS_NONE)
    );
    for address in [0x0028_u16, 0x0030] {
        for what in [What::Registers, What::Dma, What::Interrupt] {
            assert_eq!(
                registry.decide(&call(
                    WIRELESS,
                    [OP_TAKE, u64::from(address), what as u64, 0]
                )),
                refused(STATUS_DENIED),
                "{address:#x}"
            );
        }
        assert_eq!(registry.owner(address), None);
    }
    // Chaque pilote restreint garde sa puce.
    assert_eq!(
        claim(&mut registry, IWL_RIGHT, WIRELESS, 0),
        Action::Claim {
            slot: 0,
            address: 0x0028
        }
    );
    assert_eq!(
        claim(&mut registry, WIFI_RIGHT, WIRELESS, 0),
        Action::Claim {
            slot: 1,
            address: 0x0030
        }
    );
    // Une puce nommée sous une autre classe ne réserve pas celle-ci.
    let mut other = Registry::new(1000);
    assert!(other.push(card(0x0028, ETHERNET, RTL8851BE)));
    other.restrict(Chips::parse(table).unwrap());
    assert!(matches!(
        claim(&mut other, ETHERNET, ETHERNET, 0),
        Action::Claim { slot: 0, .. }
    ));
}

#[test]
fn two_chip_rights_listing_one_chip_never_share_it() {
    // Depuis que la classe nue ne voit plus les puces réservées, deux
    // droits par puce qui nomment la même puce sont le seul cas où deux
    // étiquettes voient une même fonction : la première qui la réclame la
    // tient, l'autre n'en prend rien.
    let table = b"0x01028000 = 10ec:b851\n0x02028000 = 10ec:b851\n";
    let other = 0x0202_8000;
    let mut registry = Registry::new(1000);
    assert!(registry.push(card(0x0030, WIRELESS, RTL8851BE)));
    registry.restrict(Chips::parse(table).unwrap());
    assert!(matches!(
        claim(&mut registry, WIFI_RIGHT, WIRELESS, 0),
        Action::Claim { slot: 0, .. }
    ));
    registry.claimed(0, Interrupt::Msi, 0x1000);
    assert_eq!(
        claim(&mut registry, other, WIRELESS, 0),
        refused(STATUS_DENIED)
    );
    for what in [What::Registers, What::Dma, What::Interrupt] {
        assert_eq!(
            registry.decide(&call(other, [OP_TAKE, 0x0030, what as u64, 0])),
            refused(STATUS_DENIED)
        );
    }
    assert_eq!(registry.owner(0x0030), Some(WIFI_RIGHT));
    assert!(matches!(
        registry.decide(&call(
            WIFI_RIGHT,
            [OP_TAKE, 0x0030, What::Registers as u64, 0]
        )),
        Action::Take { .. }
    ));
}

#[test]
fn a_right_does_not_use_up_the_claims_of_another() {
    // Cinq droits qui nomment la même puce. Une mise en service qui échoue rend la
    // fonction, pas la réclamation : la carte n'est jamais tenue.
    let table: String = (1..=TALLIES as u32 + 1)
        .map(|n| format!("0x{n:02x}028000 = 10ec:b851\n"))
        .collect();
    let right = |n: usize| (n as u32) << 24 | WIRELESS;
    let mut registry = Registry::new(1000);
    assert!(registry.push(card(0x0030, WIRELESS, RTL8851BE)));
    registry.restrict(Chips::parse(table.as_bytes()).unwrap());
    registry.at(Some(CLAIMS_NS));
    let served = |registry: &mut Registry, right| {
        let mut served = 0;
        for _ in 0..2 * CLAIMS_MAX {
            match claim(registry, right, WIRELESS, 0) {
                Action::Claim { slot, .. } => {
                    registry.failed(slot);
                    served += 1;
                }
                other => assert_eq!(other, refused(STATUS_BUSY)),
            }
        }
        served
    };
    for n in 1..=TALLIES {
        assert_eq!(served(&mut registry, right(n)), CLAIMS_MAX, "droit {n}");
    }
    // Revenir à un droit qui a déjà eu les siennes n'en rend aucune, et il n'y a pas de
    // compte pour un droit de plus : refusé, la fonction reste bornée.
    assert_eq!(served(&mut registry, right(1)), 0);
    assert_eq!(served(&mut registry, right(TALLIES + 1)), 0);
    // La fenêtre de chacun finie, un compte se reprend.
    registry.at(Some(2 * CLAIMS_NS));
    assert_eq!(served(&mut registry, right(TALLIES + 1)), CLAIMS_MAX);
    assert_eq!(served(&mut registry, right(1)), CLAIMS_MAX);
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
        assert_eq!(table_of(&chips), model);
        assert_eq!(reference(text.as_bytes()), Some(model.clone()));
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

/// La table telle que `Chips` la lit : chaque droit et sa liste, dans
/// l'ordre du texte.
fn table_of(chips: &Chips) -> Vec<(u32, Vec<Chip>)> {
    chips
        .rights()
        .map(|right| (right, chips.list(right).unwrap().to_vec()))
        .collect()
}

/// Lecture de référence de la forme décrite au module `chips`, écrite à
/// part, avec les chaînes de la bibliothèque standard : `None` pour une
/// table refusée.
fn reference(bytes: &[u8]) -> Option<Vec<(u32, Vec<Chip>)>> {
    let blank = |c: char| c == ' ' || c == '\t';
    let hex = |word: &str, most: usize| {
        (!word.is_empty() && word.len() <= most && word.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(word, 16).unwrap())
    };
    if bytes.len() > TABLE_BYTES_MAX {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let mut table: Vec<(u32, Vec<Chip>)> = Vec::new();
    for line in text.split('\n') {
        if !line.chars().all(|c| c.is_ascii_graphic() || blank(c)) {
            return None;
        }
        let line = line.split('#').next().unwrap().trim_matches(blank);
        if line.is_empty() {
            continue;
        }
        let (right, list) = line.split_once('=')?;
        let right = hex(right.trim_matches(blank).strip_prefix("0x")?, 8)?;
        if right >> 24 == 0 || right & 0xFF_FFFF == 0 || table.iter().any(|(r, _)| *r == right) {
            return None;
        }
        let mut chips: Vec<Chip> = Vec::new();
        for word in list.split(',') {
            let (vendor, device) = word.trim_matches(blank).split_once(':')?;
            if vendor.len() != 4 || device.len() != 4 {
                return None;
            }
            let chip = Chip {
                vendor: hex(vendor, 4)? as u16,
                device: hex(device, 4)? as u16,
            };
            if chip.vendor == 0 || chip.vendor == 0xFFFF || chips.contains(&chip) {
                return None;
            }
            chips.push(chip);
        }
        if chips.len() > CHIPS_MAX {
            return None;
        }
        table.push((right, chips));
    }
    (table.len() <= RIGHTS_MAX).then_some(table)
}

#[test]
fn the_reference_reading_agrees_with_the_written_examples() {
    assert_eq!(reference(TABLE), Some(vec![(WIFI_RIGHT, vec![RTL8851BE])]));
    assert_eq!(
        table_of(&Chips::parse(TABLE).unwrap()),
        vec![(WIFI_RIGHT, vec![RTL8851BE])]
    );
    assert_eq!(reference(b"0x01028000 = ffff:b851\n"), None);
    assert_eq!(reference(b"0X01028000 = 10ec:b851\n"), None);
    assert_eq!(reference(b""), Some(vec![]));
}

#[test]
fn fuzz_a_damaged_table_is_refused_or_says_no_more_than_its_text() {
    let (mut accepted, mut refused) = (0_u64, 0_u64);
    campaign("wire-puces-texte", |rng| {
        let (text, _) = random_table(rng);
        let mut bytes = text.into_bytes();
        // Quelques octets changés, retirés ou ajoutés, parfois n'importe
        // quoi ; souvent un chiffre hexadécimal pour un autre ou une lettre
        // changée de casse, ce qui garde la table bien formée mais en
        // change le sens, ou la rend tout juste fausse.
        if rng.chance(1, 8) {
            bytes = vec![0; rng.index(TABLE_BYTES_MAX + 64)];
            rng.fill(&mut bytes);
        } else {
            for _ in 0..1 + rng.index(4) {
                let at = rng.index(bytes.len() + 1);
                match rng.below(6) {
                    0 if at < bytes.len() => bytes[at] = rng.byte(),
                    // Une lettre changée de casse : `0X`, `B851`.
                    4 if at < bytes.len() && bytes[at].is_ascii_alphabetic() => bytes[at] ^= 0x20,
                    1 if at < bytes.len() => {
                        bytes.remove(at);
                    }
                    2 | 3 if at < bytes.len() && bytes[at].is_ascii_hexdigit() => {
                        bytes[at] = b"0123456789abcdefABCDEF"[rng.index(22)];
                    }
                    _ => bytes.insert(at, rng.byte()),
                }
            }
        }
        // Acceptée par l'une, acceptée par l'autre, et la même table,
        // droit par droit et couple par couple ; refusée, refusée par les
        // deux.
        let read = Chips::parse(&bytes).ok().map(|chips| table_of(&chips));
        assert_eq!(
            read,
            reference(&bytes),
            "{:?}",
            String::from_utf8_lossy(&bytes)
        );
        if read.is_some() {
            accepted += 1;
        } else {
            refused += 1;
        }
    });
    // La campagne a vraiment comparé des tables acceptées, et refusées.
    assert!(
        accepted > 0 && refused > 0,
        "{accepted} acceptées, {refused} refusées"
    );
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
                // Le droit par puce, ou le droit de la classe nue de la
                // même classe.
                Some((right, _)) if rng.chance(2, 3) => *right,
                Some((right, _)) => right & 0xFF_FFFF,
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
                // Aucune poignée jointe : jamais d'épingle.
                Action::Pin { .. } => panic!("épingle sans poignée jointe"),
                // Aucun OP_QUIESCE tiré.
                Action::Quiesce { .. } => panic!("coupure non demandée"),
            };
            let function = functions[slot];
            if is_chip_right(caller) {
                let (_, list) = model.iter().find(|(right, _)| *right == caller).unwrap();
                assert_eq!(function.class, caller & 0xFF_FFFF);
                assert!(list.contains(&Chip {
                    vendor: function.vendor,
                    device: function.device
                }));
            } else {
                // Une classe nue ne reçoit aucune puce réservée à sa
                // classe.
                let chip = Chip {
                    vendor: function.vendor,
                    device: function.device,
                };
                assert!(!model.iter().any(|(right, list)| {
                    right & 0xFF_FFFF == function.class && list.contains(&chip)
                }));
            }
            if let Action::Claim { slot, .. } = action {
                let _ = registry.claimed(slot, Interrupt::Polled, 0x1000);
            }
        }
    });
}
