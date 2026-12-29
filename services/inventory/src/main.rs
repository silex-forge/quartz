//! Inventaire du matériel, service de Basalte, en lecture seule.
//!
//! ```text
//! caps = [receive, registry:0x1000000, log]
//! ```
//!
//! Il ne tient **aucune capacité matérielle** : ni la copie des tables
//! ACPI, ni la racine des périphériques. Au démarrage il dresse un
//! catalogue (`quartz_wire::inventory::Catalog`) : le processeur (CPUID),
//! la mémoire (ce que le noyau en compte), le mode de l'écran (bloc de
//! départ), puis ce que le gestionnaire de périphériques lui dit par le
//! droit de lister (`quartz_wire::registry`, étiquette `0x1000000`) : les
//! processeurs logiques de la MADT, les tables ACPI présentes et chaque
//! fonction PCI. Ce droit ne réclame rien et ne confie aucune poignée.
//! Puis il répond à qui a le droit de l'appeler, et ne retient rien de
//! ses appelants.
//!
//! Chaque appel au gestionnaire est à échéance (`REGISTRY_TIMEOUT_NS`,
//! cinq secondes) : un gestionnaire relancé à temps répond, un
//! gestionnaire muet ou parti pour de bon est dit au journal
//! (`inventory: device manager does not answer`), une fois, et le
//! catalogue est servi sans ce qu'il aurait dit. Un gestionnaire qui
//! répond hors du protocole l'arrête
//! (`inventory: FAILED registry`), et `init` le relance.
//!
//! Les entrées présentes sont dites par les pilotes d'entrées
//! eux-mêmes (`quartz_wire::input::Event::Present`).
#![no_std]
#![no_main]

#[cfg(feature = "essai-demandes")]
mod demands;

use core::arch::x86_64::__cpuid;

use basalte_manifest::Cap;
use basalte_sys::{
    Error as SysError, handle_close, message_info, process_exit, receive, reply, system_memory,
};
use quartz_rt::{
    Buffer, HardwareText, Line, REGISTRY_TIMEOUT_NS, Say, ScreenLink, place, say, unanswered,
    unanswered_line,
};
use quartz_wire::Call;
use quartz_wire::inventory::{Catalog, LABEL, Section};
use quartz_wire::registry::{self, FUNCTIONS, Function, TABLES};

/// Code de sortie : appel au noyau refusé (le superviseur relance).
const EXIT_KERNEL: u64 = 4;

fn fail(why: &'static [u8]) -> ! {
    say(b"inventory: FAILED ");
    say(why);
    say(b"\n");
    process_exit(EXIT_KERNEL)
}

/// Le pilote de Quartz qui sait servir cette classe de fonction.
fn driver(class: u32) -> Option<&'static [u8]> {
    match class {
        0x0C_03_30 => Some(b"quartz-xhcid"),
        _ => None,
    }
}

fn hex16(line: Line, value: u16) -> Line {
    let [high, low] = value.to_be_bytes();
    line.hex(high).hex(low)
}

fn function(catalog: &mut Catalog, found: Function) {
    let label = place(Line::new(), found.address);
    let [_, base, sub, interface] = found.class.to_be_bytes();
    let value = hex16(hex16(Line::new(), found.vendor).text(b":"), found.device)
        .text(b" class ")
        .hex(base)
        .text(b".")
        .hex(sub)
        .text(b".")
        .hex(interface);
    let value = match driver(found.class) {
        Some(name) => value.text(b" driver ").text(name),
        None => value,
    };
    catalog.push(Section::Pci, label.bytes(), value.bytes());
}

/// Le processeur, par CPUID : fabricant et marque.
fn processor(catalog: &mut Catalog) {
    let leaf = __cpuid(0);
    let mut vendor = [0u8; 12];
    for (slot, byte) in vendor.iter_mut().zip(
        [leaf.ebx, leaf.edx, leaf.ecx]
            .into_iter()
            .flat_map(u32::to_le_bytes),
    ) {
        *slot = byte;
    }
    catalog.push(Section::Processor, b"vendor", &vendor);
    if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
        let mut brand = [0u8; 48];
        let words = (0x8000_0002..=0x8000_0004u32).flat_map(|leaf| {
            let r = __cpuid(leaf);
            [r.eax, r.ebx, r.ecx, r.edx]
        });
        for (slot, byte) in brand.iter_mut().zip(words.flat_map(u32::to_le_bytes)) {
            *slot = byte;
        }
        // La marque est cadrée par des espaces et finie par des zéros.
        let end = brand.iter().position(|b| *b == 0).unwrap_or(brand.len());
        let brand = brand.get(..end).unwrap_or(&[]).trim_ascii();
        catalog.push(Section::Processor, b"brand", brand);
    }
}

/// Le gestionnaire s'est tu : la suite du catalogue reste vide.
#[derive(Debug)]
struct Silent;

/// Une réponse du gestionnaire : `Err(Silent)`, dit au journal, s'il ne
/// répond pas (muet jusqu'à l'échéance, ou parti) ; tout autre refus est
/// une faute.
fn asked<T>(
    answer: Result<T, registry::Error<SysError>>,
    waited_ms: u64,
    what: &'static [u8],
) -> Result<T, Silent> {
    match answer {
        Ok(value) => Ok(value),
        Err(registry::Error::Link(error)) if unanswered(error) => {
            unanswered_line(b"inventory", b"device manager", error, waited_ms).say();
            Err(Silent)
        }
        Err(_) => fail(what),
    }
}

/// Les signatures des tables présentes, quinze par ligne. Elles viennent
/// du micrologiciel : le catalogue remplace ce qui n'est pas imprimable.
fn tables(catalog: &mut Catalog, link: &mut ScreenLink<'_>) -> Result<(), Silent> {
    let mut line = Line::new();
    let mut held = 0u32;
    for rank in 0..TABLES as u64 {
        let Some(signature) = asked(
            registry::table(link, rank),
            link.buffer.waited_ms(),
            b"registry (tables)",
        )?
        else {
            break;
        };
        line = line.hardware(HardwareText::signature(signature)).text(b" ");
        held = held.saturating_add(1);
        if held == 15 {
            catalog.push(Section::Acpi, b"tables", line.bytes().trim_ascii());
            line = Line::new();
            held = 0;
        }
    }
    if held != 0 {
        catalog.push(Section::Acpi, b"tables", line.bytes().trim_ascii());
    }
    Ok(())
}

/// Les fonctions PCI que le gestionnaire a trouvées ; rend leur nombre.
fn functions(catalog: &mut Catalog, link: &mut ScreenLink<'_>) -> u64 {
    let mut count = 0u64;
    for rank in 0..FUNCTIONS as u64 {
        match asked(
            registry::function(link, rank),
            link.buffer.waited_ms(),
            b"registry (functions)",
        ) {
            Ok(Some(found)) => function(catalog, found),
            Ok(None) | Err(Silent) => break,
        }
        count = count.saturating_add(1);
    }
    count
}

/// Le tiers du scénario `igd-revocation` : ce que le gestionnaire fait attendre
/// à un autre que le pilote de la carte.
#[cfg(feature = "essai-revocation")]
mod trial {
    use basalte_sys::{ACCESS_READ, clock_now};
    use quartz_rt::device::{PAGE, Region};
    use quartz_rt::{Buffer, Line, Say, ScreenLink};
    use quartz_wire::registry::{self, Claim, What};

    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[used]
    static TEST_BUILD: [u8; 46] = *b"QUARTZ-TEST-BUILD: inventory essai-revocation\n";

    const SECOND_NS: u64 = 1_000_000_000;
    /// Plus que le plus long des scénarios, même sans KVM.
    const SECONDS: u32 = 140;

    /// Un temps sans réponse plus long qu'une tranche de processeur est dit, avec
    /// ses bornes.
    const LONG_NS: u64 = 20_000_000;
    /// Entre deux prises des registres : le gestionnaire les compte (`TAKES_MAX`).
    const TAKES_NS: u64 = 50_000_000;
    /// Où sont projetés les registres d'une autre carte.
    const REGISTERS_VA: u64 = 360 << 30;
    /// Une carte réseau de QEMU, à qui personne d'autre ne parle.
    const CLASS: u32 = 0x02_00_00;

    /// Une autre carte, ses registres repris et rendus sans cesse.
    fn card(manager: u64, buffer: &mut Buffer) -> Claim {
        let mut link = ScreenLink {
            endpoint: manager,
            buffer,
            timeout: None,
        };
        match registry::claim(&mut link, CLASS, 0, 0) {
            Ok(Some(claim)) => claim,
            _ => super::fail(b"no network card (trial)"),
        }
    }

    /// Une demande après l'autre, à `lister` et, toutes les [`TAKES_NS`], à `cards` : le
    /// nombre de processeurs, ou les registres d'une autre carte, que le gestionnaire dérive et
    /// que ce processus projette puis rend : une réponse compte une fois cela fait.
    /// Chaque seconde, combien ont eu leur
    /// réponse, le plus long temps entre deux réponses, et les bornes de chacun de
    /// ceux qui passent [`LONG_NS`]. Une période commence à la dernière réponse de la
    /// précédente.
    pub fn poll(lister: u64, cards: u64, buffer: &mut Buffer) {
        let claim = card(cards, buffer);
        let mut link = ScreenLink {
            endpoint: lister,
            buffer,
            timeout: None,
        };
        let now = || clock_now(0).unwrap_or_else(|_| super::fail(b"clock"));
        let mut last = now();
        let mut taken_at = 0u64;
        for _ in 0..SECONDS {
            let (start, mut answers, mut longest) = (last, 0u64, 0);
            let (mut gaps, mut long) = ([(0, 0); 50], 0u64);
            while last.saturating_sub(start) < SECOND_NS {
                if last.saturating_sub(taken_at) < TAKES_NS {
                    link.endpoint = lister;
                    if registry::processors(&mut link).is_err() {
                        super::fail(b"registry (trial)");
                    }
                } else {
                    taken_at = last;
                    link.endpoint = cards;
                    let taken = registry::take(&mut link, &claim, What::Registers);
                    let pages = claim.registers / PAGE;
                    let mapped = taken.ok().and_then(|handle| {
                        let region = Region::map(handle, REGISTERS_VA, pages, ACCESS_READ).ok()?;
                        Some((region, handle))
                    });
                    if !mapped.is_some_and(|(region, handle)| region.release(handle)) {
                        super::fail(b"registers of another card (trial)");
                    }
                }
                let answered = now();
                let gap = answered.saturating_sub(last);
                longest = longest.max(gap);
                if gap >= LONG_NS {
                    if let Some(kept) = usize::try_from(long).ok().and_then(|at| gaps.get_mut(at)) {
                        *kept = (last, answered);
                    }
                    long = long.saturating_add(1);
                }
                answers = answers.saturating_add(1);
                last = answered;
            }
            for (from, to) in gaps.iter().take_while(|(_, to)| *to != 0) {
                Line::new()
                    .text(b"inventory: revocation trial: no answer from ")
                    .decimal(from / 1_000)
                    .text(b" to ")
                    .decimal(to / 1_000)
                    .text(b" us")
                    .say();
            }
            Line::new()
                .text(b"inventory: revocation trial: ")
                .decimal(answers)
                .text(b" answers from ")
                .decimal(start / 1_000)
                .text(b" to ")
                .decimal(last / 1_000)
                .text(b" us, ")
                .decimal(longest / 1_000)
                .text(b" us apart at most, ")
                .decimal(long)
                .text(b" long")
                .say();
        }
    }
}

// Le point d'entrée que `basalte-sys` appelle doit garder son nom, et le
// tampon de messages se prend au mot de départ.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64, _: u64) -> ! {
    // SAFETY: `word` est le mot de départ donné par `init` à ce fil, le
    // fil initial ; aucun autre `Buffer` n'est construit.
    let Some(mut buffer) = (unsafe { Buffer::new(word) }) else {
        fail(b"no message buffer")
    };
    buffer.open_log();
    let Some(block) = buffer.start_block() else {
        fail(b"start block")
    };
    let handle = |cap| block.handle(cap).map(u64::from);
    let Some(endpoint) = handle(Cap::Receive) else {
        fail(b"no receive capability")
    };

    // Le catalogue vit dans la pile du fil initial pour toute la vie du
    // service.
    let mut catalog = Catalog::new();
    processor(&mut catalog);
    // La mémoire, telle que le noyau l'a comptée au démarrage : la mémoire
    // vive de la carte du micrologiciel (un peu moins que la mémoire
    // installée) et ce que le noyau en distribue. Sur un noyau qui ne sait
    // pas le dire, la section reste vide.
    if let Ok(memory) = system_memory() {
        const MIB: u64 = 1 << 20;
        let mib = |bytes: u64| Line::new().decimal(bytes / MIB).text(b" MiB");
        catalog.push(Section::Memory, b"total", mib(memory.ram).bytes());
        catalog.push(Section::Memory, b"usable", mib(memory.usable).bytes());
    }
    if let Some(screen) = block.framebuffer {
        let mode = Line::new()
            .decimal(u64::from(screen.width))
            .text(b"x")
            .decimal(u64::from(screen.height))
            .text(if screen.format == 1 {
                b" bgrx"
            } else {
                b" rgbx"
            });
        catalog.push(Section::Screen, b"mode", mode.bytes());
    }
    // Le reste vient du gestionnaire de périphériques, seul à lire les
    // tables ACPI et les espaces de configuration.
    let manager = block
        .find(|cap| matches!(cap, Cap::Registry(..)))
        .and_then(|grant| grant.handle)
        .map(u64::from);
    #[cfg(feature = "essai-demandes")]
    if let Some(manager) = block
        .find(|cap| matches!(cap, Cap::Registry(_, demands::CLASS)))
        .and_then(|grant| grant.handle)
    {
        demands::run(u64::from(manager), &mut buffer);
    }
    #[cfg(feature = "essai-revocation")]
    {
        // La seconde capacité `registry` : la classe d'une autre carte.
        let cards = block
            .find(|cap| matches!(cap, Cap::Registry(_, class) if *class != 0x0100_0000))
            .and_then(|grant| grant.handle)
            .map(u64::from);
        match manager.zip(cards) {
            Some((lister, cards)) => trial::poll(lister, cards, &mut buffer),
            None => fail(b"no registry capability"),
        }
    }
    let functions = match manager {
        Some(endpoint) => {
            let mut link = ScreenLink {
                endpoint,
                buffer: &mut buffer,
                timeout: Some(REGISTRY_TIMEOUT_NS),
            };
            // Un gestionnaire muet ou parti n'est demandé qu'une fois : le
            // catalogue est servi sans ce qu'il aurait dit.
            let answered = asked(
                registry::processors(&mut link),
                link.buffer.waited_ms(),
                b"registry (processors)",
            )
            .map(|count| {
                if let Some(count) = count {
                    let count = Line::new().decimal(u64::from(count));
                    catalog.push(Section::Processor, b"threads", count.bytes());
                }
            })
            .and_then(|()| tables(&mut catalog, &mut link));
            match answered {
                Ok(()) => functions(&mut catalog, &mut link),
                Err(Silent) => 0,
            }
        }
        None => {
            say(b"inventory: no registry capability\n");
            0
        }
    };
    Line::new()
        .text(b"inventory: ")
        .decimal(catalog.len() as u64)
        .text(b" lines, ")
        .decimal(functions)
        .text(b" PCI functions")
        .say();

    loop {
        match receive(endpoint, u64::MAX) {
            Ok(message) => {
                let call = Call::from_info(message.label, message.info, message.words);
                if call.handles > 0 {
                    let _ = handle_close(buffer.received());
                }
                // Un appelant mort entre-temps n'attend plus de réponse.
                let _ = reply(message_info(0, 0, LABEL, false), catalog.serve(&call));
            }
            Err(_) => fail(b"receive"),
        }
    }
}
