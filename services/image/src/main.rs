//! Assemble une image de démarrage de Basalte : l'`init` de Basalte, pris
//! dans une image qu'il a construite, les services de Quartz, et leur
//! manifeste compilé comme `init` le relira.
//!
//! ```text
//! quartz-image <image de Basalte> <manifeste.silex> <sortie> [<nom>=<binaire>…] [data:<nom>=<fichier>…]
//! ```
//!
//! Une entrée `data:` est posée telle quelle, sans être un programme : un
//! service qui tient la capacité `boot-entry:<nom>` la lit, et elle seule
//! (le micrologiciel du Wi-Fi, lu à l'exécution et jamais copié dans un
//! dépôt). Aucun service
//! ne peut la prendre pour source.
//!
//! Le manifeste est validé contre les programmes donnés (une source absente
//! arrête l'assemblage), écrit, puis relu : la table que lira `init` est
//! celle qui a été vérifiée.

use std::error::Error;
use std::fs;
use std::process::ExitCode;

use basalte_bootimg::Image;
use basalte_manifest::{MAX_BYTES, Manifest, text};

/// Nom de l'entrée du manifeste dans l'image.
const MANIFEST: &str = "manifest";
/// Nom du premier programme, que le noyau lance.
const INIT: &str = "init";
/// Préfixe d'une entrée de données.
const DATA: &str = "data:";

fn pages(bytes: &[u8]) -> Option<u64> {
    basalte_elf::pie::Pie::parse(bytes)
        .ok()
        .map(|pie| pie.span().div_ceil(4096))
}

fn run(args: &[String]) -> Result<String, Box<dyn Error>> {
    let [basalte, manifest, out, programs @ ..] = args else {
        return Err(
            "usage : quartz-image <image de Basalte> <manifeste> <sortie> [<nom>=<binaire>…] [data:<nom>=<fichier>…]"
                .into(),
        );
    };
    let source = fs::read(basalte)?;
    let image = Image::parse(&source).map_err(|error| format!("{basalte} : {error:?}"))?;
    let init = image
        .find(INIT)
        .ok_or_else(|| format!("{basalte} : pas d'entrée {INIT}"))?;
    let mut entries: Vec<(String, Vec<u8>)> = vec![(INIT.to_string(), image.bytes(&init).to_vec())];
    let mut data: Vec<(String, Vec<u8>)> = Vec::new();
    for program in programs {
        let is_data = program.starts_with(DATA);
        let rest = program.strip_prefix(DATA).unwrap_or(program);
        let (name, path) = rest
            .split_once('=')
            .ok_or_else(|| format!("{program} : attendu <nom>=<fichier>"))?;
        let bytes = fs::read(path)?;
        if !is_data && pages(&bytes).is_none() {
            return Err(format!("{path} : pas un exécutable indépendant de la position").into());
        }
        if name == MANIFEST || entries.iter().chain(&data).any(|(known, _)| known == name) {
            return Err(format!("{name} : entrée en double").into());
        }
        if is_data {
            data.push((name.to_string(), bytes));
        } else {
            entries.push((name.to_string(), bytes));
        }
    }

    let named = |error: basalte_manifest::BuildError| format!("{manifest} : {error}");
    let parsed = text::parse(&fs::read_to_string(manifest)?).map_err(named)?;
    let source_pages = |source: &str| {
        entries
            .iter()
            .find(|(name, _)| name == source)
            .and_then(|(_, bytes)| pages(bytes))
    };
    parsed.validate(Some(&source_pages)).map_err(named)?;
    let mut table = vec![0_u8; MAX_BYTES];
    let len = parsed
        .write(&mut table)
        .ok_or_else(|| format!("{manifest} : trop long"))?;
    table.truncate(len);
    if Manifest::read(&table).as_ref() != Ok(&parsed) {
        return Err(format!("{manifest} : relecture différente").into());
    }
    entries.push((MANIFEST.to_string(), table));
    entries.extend(data);

    let lens: Vec<usize> = entries.iter().map(|(_, bytes)| bytes.len()).collect();
    let mut bytes = vec![0_u8; basalte_bootimg::image_len(&lens)];
    let borrowed: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    basalte_bootimg::write(&borrowed, &mut bytes).map_err(|error| format!("image : {error:?}"))?;
    fs::write(out, &bytes)?;
    let names: Vec<&str> = borrowed.iter().map(|(name, _)| *name).collect();
    Ok(format!(
        "{out} : {} octets, entrées {}",
        bytes.len(),
        names.join(", ")
    ))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(summary) => {
            println!("{summary}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("quartz-image : {error}");
            ExitCode::FAILURE
        }
    }
}

/// Le calcul des pages d'une entrée de l'image, tel que `quartz-rt` s'en
/// sert : ses essais ne tournent que sur l'hôte, donc ici.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../rt/src/entry.rs"]
mod entry;

#[cfg(test)]
mod tests {
    //! Les manifestes d'essai du dépôt, relus comme `init` les lira : aucun
    //! service ne tient l'image de démarrage entière, le pilote Wi-Fi ne
    //! tient que l'entrée de son micrologiciel et le droit de sa puce, le
    //! gestionnaire seul lit la table des droits par puce, et chaque droit
    //! du registre est une classe, une puce de la table ou la liste.

    use std::fs;
    use std::path::Path;

    use basalte_manifest::{Cap, Manifest, entry_tag, text};
    use quartz_wire::chips::{self, Chip, Chips, is_chip_right};
    use quartz_wire::registry::RIGHT_LIST;

    /// Entrée de l'image qui porte le micrologiciel du pilote Wi-Fi.
    const FIRMWARE_ENTRY: &str = "rtw8851b_fw";

    /// Chaque manifeste de `services/manifests/`, avec son nom.
    fn manifests() -> Vec<(String, Manifest)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../manifests");
        let mut found = Vec::new();
        for file in fs::read_dir(&dir).expect("répertoire des manifestes") {
            let path = file.expect("entrée").path();
            if path.extension().is_some_and(|ext| ext == "silex") {
                let source = fs::read_to_string(&path).expect("manifeste lisible");
                let parsed = text::parse(&source).expect("manifeste valide");
                found.push((path.display().to_string(), parsed));
            }
        }
        assert!(!found.is_empty(), "aucun manifeste trouvé");
        found
    }

    #[test]
    fn no_service_holds_the_whole_boot_image() {
        for (file, manifest) in manifests() {
            for service in manifest.services() {
                assert!(
                    !service.caps().contains(&Cap::BootImage),
                    "{file} : le service {} tient boot-image",
                    service.name()
                );
            }
        }
    }

    #[test]
    fn the_wifi_driver_holds_only_its_firmware_entry() {
        let mut seen = 0;
        for (file, manifest) in manifests() {
            for service in manifest.services().iter().filter(|s| s.name() == "wifi") {
                seen += 1;
                let entries: Vec<_> = service
                    .caps()
                    .iter()
                    .filter(|cap| matches!(cap, Cap::BootImage | Cap::BootEntry(_)))
                    .collect();
                assert_eq!(
                    entries,
                    [&Cap::BootEntry(entry_tag(FIRMWARE_ENTRY))],
                    "{file} : le pilote Wi-Fi doit tenir boot-entry:{FIRMWARE_ENTRY} et rien d'autre de l'image"
                );
            }
        }
        assert!(seen > 0, "aucun manifeste ne déclare le pilote Wi-Fi");
    }

    /// La table des droits par puce que `scripts/services.sh` pose dans
    /// chaque image.
    fn chip_table() -> Chips {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../manifests/chip_rights.txt");
        let text = fs::read(path).expect("table des droits par puce");
        Chips::parse(&text).expect("table des droits par puce bien formée")
    }

    #[test]
    fn the_device_manager_alone_holds_the_chip_table() {
        let table = Cap::BootEntry(entry_tag(chips::ENTRY));
        for (file, manifest) in manifests() {
            for service in manifest.services() {
                assert_eq!(
                    service.caps().contains(&table),
                    service.name() == "devmgr",
                    "{file} : {} et boot-entry:{}",
                    service.name(),
                    chips::ENTRY
                );
            }
        }
    }

    #[test]
    fn every_registry_right_is_a_class_a_listed_chip_or_the_list() {
        let table = chip_table();
        for (file, manifest) in manifests() {
            let mut held = Vec::new();
            for service in manifest.services() {
                for cap in service.caps() {
                    let Cap::Registry(_, right) = *cap else {
                        continue;
                    };
                    let sound = right == RIGHT_LIST
                        || (1..=0xFF_FFFF).contains(&right)
                        || (is_chip_right(right) && table.holds(right));
                    assert!(
                        sound,
                        "{file} : {} tient registry:{right:#x}",
                        service.name()
                    );
                    // Deux services au même droit seraient le même demandeur.
                    assert!(
                        !held.contains(&right),
                        "{file} : registry:{right:#x} deux fois"
                    );
                    held.push(right);
                }
            }
        }
    }

    /// Le droit `registry:` de `name` dans chaque manifeste qui le déclare.
    fn rights_of(name: &str) -> Vec<(String, u32)> {
        let mut rights = Vec::new();
        for (file, manifest) in manifests() {
            for service in manifest.services().iter().filter(|s| s.name() == name) {
                for cap in service.caps() {
                    if let Cap::Registry(_, right) = *cap {
                        rights.push((file.clone(), right));
                    }
                }
            }
        }
        assert!(!rights.is_empty(), "aucun manifeste ne déclare {name}");
        rights
    }

    /// Le droit du pilote Wi-Fi : la puce 1 de la classe 02.80.00.
    const WIFI_RIGHT: u32 = 0x0102_8000;
    /// La RTL8851BE.
    const RTL8851BE: Chip = Chip {
        vendor: 0x10EC,
        device: 0xB851,
    };

    /// Le droit du pilote d'affichage Intel et ses deux cartes.
    const INTEL_DISPLAY_RIGHT: u32 = 0x0203_0000;
    const INTEL_DISPLAYS: [Chip; 2] = [
        Chip {
            vendor: 0x8086,
            device: 0x7D51,
        },
        Chip {
            vendor: 0x8086,
            device: 0x7D55,
        },
    ];

    #[test]
    fn the_chip_table_is_exactly_the_policy() {
        // Toute la table, droit par droit et couple par couple : la puce du
        // pilote Wi-Fi, celle du pilote Wi-Fi d'Intel, les deux cartes
        // graphiques intégrées du pilote d'affichage, et la carte Ethernet que le témoin du scénario
        // reseau réclame sous un droit par puce pour s'en voir refuser une
        // autre.
        let table = chip_table();
        let read: Vec<(u32, Vec<Chip>)> = table
            .rights()
            .map(|right| (right, table.list(right).unwrap().to_vec()))
            .collect();
        assert_eq!(
            read,
            vec![
                (WIFI_RIGHT, vec![RTL8851BE]),
                (
                    0x0202_0000,
                    vec![Chip {
                        vendor: 0x10EC,
                        device: 0x8168
                    }]
                ),
                (INTEL_WIFI_RIGHT, vec![AX211]),
                (INTEL_DISPLAY_RIGHT, INTEL_DISPLAYS.to_vec()),
            ]
        );
    }

    #[test]
    fn only_the_display_driver_holds_the_intel_display_right() {
        // Ce droit ouvre les registres d'une carte allumée : au service
        // `igd`, seul, avec le journal et rien d'autre.
        let mut found = 0;
        for (file, manifest) in manifests() {
            for service in manifest.services() {
                let holds = service.caps().iter().any(
                    |cap| matches!(*cap, Cap::Registry(_, right) if right == INTEL_DISPLAY_RIGHT),
                );
                assert_eq!(holds, service.name() == "igd", "{file} {}", service.name());
                if holds {
                    found += 1;
                    assert_eq!(service.caps().len(), 2, "{file}");
                }
            }
        }
        // Le passage à blanc, les essais de reprise, de répétition et de révocation, et
        // celui des projections.
        assert_eq!(found, 5);
    }

    /// Le passage à blanc : le service `igd` livré n'a pas de quoi écrire
    /// dans la carte, ni n'en nomme le moyen.
    #[test]
    fn the_display_survey_holds_no_way_to_write() {
        let source = include_str!("../../igd/src/main.rs");
        let trial = source
            .find("#[cfg(feature = \"essai-ecriture\")]\nmod trial {")
            .unwrap();
        let end = trial + source[trial..].find("\n}\n").unwrap();
        let shipped = format!("{}{}", &source[..trial], &source[end..]);
        for word in [
            "ACCESS_WRITE",
            ".write",
            ".store(",
            "memory_derive",
            "What::Dma",
        ] {
            assert!(!shipped.contains(word), "{word}");
        }
        assert_eq!(shipped.matches("Region::map(").count(), 1);
        // Ce qui écrit est à part, et absent d'une construction livrée.
        assert!(shipped.contains("#[cfg(feature = \"essai-reprise\")]\nmod takeover;"));
        // Jamais relancé. Que rien ne s'écrive tant que la dette D8 est
        // ouverte s'essaie en l'exécutant (`quartz-igd`, `tests/porte.rs`).
        let manifest = include_str!("../../manifests/igd-reprise.silex");
        assert!(manifest.trim_end().ends_with("restart = never"));
        let gestionnaire = include_str!("../../devmgr/src/main.rs");
        assert!(gestionnaire.contains("#[cfg(feature = \"essai-reprise\")]\nmod opening;"));
    }

    #[test]
    fn the_wifi_driver_is_restricted_to_its_chip() {
        let table = chip_table();
        for (file, manifest) in manifests() {
            let mut wifi = 0;
            for service in manifest.services() {
                let rights: Vec<u32> = service
                    .caps()
                    .iter()
                    .filter_map(|cap| match *cap {
                        Cap::Registry(_, right) => Some(right),
                        _ => None,
                    })
                    .collect();
                if service.name() == "wifi" {
                    wifi += 1;
                    // Un seul droit, cette valeur exacte, et sa liste est
                    // la seule RTL8851BE.
                    assert_eq!(rights, vec![WIFI_RIGHT], "{file}");
                    assert_eq!(table.list(WIFI_RIGHT), Some(&[RTL8851BE][..]), "{file}");
                }
                // Aucun autre droit de la table n'ouvre la puce du pilote
                // Wi-Fi, et aucun service ne tient un droit qui l'ouvre,
                // sauf le pilote Wi-Fi ou, dans les images d'essai sans
                // lui, le témoin qui s'assure de ne rien en recevoir.
                for right in rights {
                    if table.allows(right, RTL8851BE.vendor, RTL8851BE.device) {
                        assert_eq!(right, WIFI_RIGHT, "{file}");
                        assert!(
                            service.name() == "wifi" || service.name() == "witness",
                            "{file} : {} tient la puce du pilote Wi-Fi",
                            service.name()
                        );
                    }
                }
            }
            assert!(wifi <= 1, "{file} : deux pilotes Wi-Fi");
        }
        // Le seul droit qui nomme la RTL8851BE est celui du pilote Wi-Fi.
        let openers: Vec<u32> = table
            .rights()
            .filter(|right| table.allows(*right, RTL8851BE.vendor, RTL8851BE.device))
            .collect();
        assert_eq!(openers, vec![WIFI_RIGHT]);
        assert_eq!(
            rights_of("wifi").len(),
            1,
            "un manifeste déclare le pilote Wi-Fi"
        );
    }

    /// Le droit du pilote Wi-Fi d'Intel : la puce 3 de la classe 02.80.00.
    const INTEL_WIFI_RIGHT: u32 = 0x0302_8000;
    /// L'AX211 CNVi.
    const AX211: Chip = Chip {
        vendor: 0x8086,
        device: 0x7E40,
    };

    #[test]
    fn the_intel_wifi_driver_is_restricted_to_its_chip() {
        let table = chip_table();
        for (file, right) in rights_of("iwl") {
            assert_eq!(right, INTEL_WIFI_RIGHT, "{file}");
        }
        assert_eq!(table.list(INTEL_WIFI_RIGHT), Some(&[AX211][..]));
        // Le seul droit qui ouvre l'AX211 est le sien, et il n'ouvre pas la
        // RTL8851BE.
        let openers: Vec<u32> = table
            .rights()
            .filter(|right| table.allows(*right, AX211.vendor, AX211.device))
            .collect();
        assert_eq!(openers, vec![INTEL_WIFI_RIGHT]);
        assert!(!table.allows(INTEL_WIFI_RIGHT, RTL8851BE.vendor, RTL8851BE.device));
        // Aucun autre service ne tient ce droit.
        for (file, manifest) in manifests() {
            for service in manifest.services() {
                let holds = service.caps().iter().any(
                    |cap| matches!(*cap, Cap::Registry(_, right) if right == INTEL_WIFI_RIGHT),
                );
                if holds {
                    assert_eq!(service.name(), "iwl", "{file}");
                }
            }
        }
    }

    #[test]
    fn the_generic_drivers_keep_their_class() {
        for (name, class) in [
            ("xhci", 0x0C_03_30),
            ("nvme", 0x01_08_02),
            ("net", 0x02_00_00),
            ("gpu", 0x03_80_00),
        ] {
            for (file, right) in rights_of(name) {
                assert_eq!(right, class, "{file} : {name}");
            }
        }
    }
}
