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
    //! service ne tient l'image de démarrage entière, et le pilote Wi-Fi
    //! ne tient que l'entrée de son micrologiciel.

    use std::fs;
    use std::path::Path;

    use basalte_manifest::{Cap, Manifest, entry_tag, text};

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
}
