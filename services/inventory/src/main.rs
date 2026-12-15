//! Inventaire du matériel, service de Basalte, en lecture seule.
//!
//! ```text
//! caps = [receive, acpi, device-root]
//! ```
//!
//! Au démarrage il dresse un catalogue (`quartz_wire::inventory::Catalog`) :
//! le processeur (CPUID, et les processeurs logiques de la MADT), le mode
//! de l'écran (bloc de départ), les tables ACPI présentes, et chaque
//! fonction PCI trouvée par `quartz_pci::scan` dans la fenêtre ECAM de la
//! MCFG. Puis il répond à qui a le droit de l'appeler. Il ne lit que des
//! espaces de configuration, n'y écrit jamais, et ne retient rien de ses
//! appelants.
//!
//! Ce qu'il ne sait pas encore dire, faute de source : la quantité de
//! mémoire. Les entrées présentes sont dites par les pilotes d'entrées
//! eux-mêmes (`quartz_wire::input::Event::Present`).
#![no_std]
#![no_main]

use core::arch::x86_64::__cpuid;

use basalte_acpi::PhysicalMemory;
use basalte_acpi::enumerate::CopyView;
use basalte_manifest::Cap;
use basalte_sys::{handle_close, message_info, process_exit, receive, reply, system_memory};
use quartz_pci::{Class, Found, scan};
use quartz_rt::device::{Functions, Tables, ecam};
use quartz_rt::{Buffer, Line, say};
use quartz_wire::Call;
use quartz_wire::inventory::{Catalog, LABEL, Section};

/// Où la copie des tables ACPI et la page ECAM courante sont projetées.
const TABLES_VA: u64 = 352 << 30;
const CONFIG_VA: u64 = 353 << 30;

/// Code de sortie : appel au noyau refusé (le superviseur relance).
const EXIT_KERNEL: u64 = 4;

fn fail(why: &[u8]) -> ! {
    say(b"inventory: FAILED ");
    say(why);
    say(b"\n");
    process_exit(EXIT_KERNEL)
}

/// Le pilote de Quartz qui sait servir cette classe de fonction.
fn driver(class: Class) -> Option<&'static [u8]> {
    match (class.base, class.sub, class.interface) {
        (0x0C, 0x03, 0x30) => Some(b"quartz-xhcid"),
        _ => None,
    }
}

fn hex16(line: Line, value: u16) -> Line {
    let [high, low] = value.to_be_bytes();
    line.hex(high).hex(low)
}

fn function(catalog: &mut Catalog, found: Found) {
    let (at, header) = (found.address, found.header);
    let label = Line::new()
        .hex(at.bus())
        .text(b":")
        .hex(at.device())
        .text(b".")
        .decimal(u64::from(at.function()));
    let value = hex16(hex16(Line::new(), header.vendor).text(b":"), header.device)
        .text(b" class ")
        .hex(header.class.base)
        .text(b".")
        .hex(header.class.sub)
        .text(b".")
        .hex(header.class.interface);
    let value = match driver(header.class) {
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

/// Processeurs logiques en service d'après la MADT (ACPI 6.5, 5.2.12 :
/// 44 octets d'en-tête, puis des entrées « genre, longueur » ; genre 0,
/// APIC local, drapeaux à 4 ; genre 9, x2APIC local, drapeaux à 8).
fn threads(view: &mut CopyView<'_>) -> Option<u64> {
    let madt = view.find(b"APIC")?;
    let mut at: u64 = 44;
    let mut count: u64 = 0;
    // Borné : une entrée fait au moins deux octets.
    for _ in 0..4096 {
        let mut entry = [0u8; 12];
        let left = madt.len.checked_sub(at)?;
        if left < 2 {
            break;
        }
        let take = usize::try_from(left).unwrap_or(usize::MAX).min(entry.len());
        if !view.read(madt.addr.checked_add(at)?, entry.get_mut(..take)?) {
            return None;
        }
        let [kind, len, _, _, f0, _, _, _, g0, ..] = entry;
        let enabled = match (kind, len) {
            (0, 8) => f0 & 1 != 0,
            (9, 16) => g0 & 1 != 0,
            _ => false,
        };
        count = count.saturating_add(u64::from(enabled));
        if len < 2 {
            break;
        }
        at = at.checked_add(u64::from(len))?;
    }
    Some(count)
}

/// Les signatures des tables présentes, quinze par ligne.
fn tables(catalog: &mut Catalog, view: &CopyView<'_>) {
    let mut line = Line::new();
    let mut held = 0u32;
    for table in view.tables() {
        line = line.text(&table.signature).text(b" ");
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
}

// Le point d'entrée que `basalte-sys` appelle doit garder son nom, et le
// tampon de messages se prend au mot de départ.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64, _: u64) -> ! {
    // SAFETY: `word` est le mot de départ donné par `init` à ce fil, le
    // fil initial ; aucun autre `Buffer` n'est construit.
    let Some(buffer) = (unsafe { Buffer::new(word) }) else {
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
    let tables_map = handle(Cap::Acpi).and_then(|acpi| Tables::map(acpi, TABLES_VA));
    let mut window = None;
    match tables_map.as_ref().and_then(Tables::view) {
        Some(mut view) => {
            if let Some(count) = threads(&mut view) {
                catalog.push(
                    Section::Processor,
                    b"threads",
                    Line::new().decimal(count).bytes(),
                );
            }
            tables(&mut catalog, &view);
            window = ecam(&mut view);
        }
        None => say(b"inventory: no ACPI copy\n"),
    }
    let mut functions = 0u64;
    match (window, handle(Cap::DeviceRoot)) {
        (Some((ecam, first, last)), Some(root)) => {
            let mut segment = Functions::new(root, ecam, CONFIG_VA);
            scan(&mut segment, first, last, &mut |found| {
                functions = functions.saturating_add(1);
                function(&mut catalog, found);
            });
            segment.release();
        }
        _ => say(b"inventory: no PCI configuration window\n"),
    }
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
