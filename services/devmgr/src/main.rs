//! Gestionnaire de périphériques de Quartz, sur Basalte.
//!
//! Il est le **seul** processus à tenir la racine des périphériques, la
//! racine des interruptions et l'arène DMA (`caps = [receive, acpi,
//! device-root, dma, irq-root, log]`, section `[devmgr]` du manifeste).
//! Il parcourt le PCI par la fenêtre ECAM de la MCFG, puis sert le
//! protocole `quartz_wire::registry` : à un pilote qui tient
//! `registry:<classe>`, et pour une fonction de cette classe exacte
//! (base, sous-classe, interface), il
//! valide le décodage de la mémoire et la maîtrise du bus, programme une
//! interruption (MSI-X, sinon MSI, sinon aucune) et confie, par messages,
//! la mémoire des registres, l'interruption et une part de l'arène DMA.
//!
//! À l'inventaire, qui tient `registry:0x1000000` (le droit de lister) et
//! aucune capacité matérielle, il dit ce qu'il a lu : les fonctions PCI
//! (adresse, classe, fabricant, périphérique), les signatures des tables
//! ACPI et le nombre de processeurs logiques de la MADT. Lister ne confie
//! rien.
//!
//! Un pilote ne voit donc ni un espace de configuration PCI, ni les
//! registres d'un autre contrôleur, ni la mémoire DMA d'un autre pilote,
//! et ne choisit pas son vecteur d'interruption. Sans IOMMU, un
//! contrôleur fautif peut toujours écrire toute la mémoire physique :
//! cette limite est celle de la machine, pas du partage.
//!
//! Le gestionnaire ne sert qu'un appel à la fois et ne dépend d'aucun
//! pilote. S'il meurt, `init` le relance : les pilotes en vie gardent ce
//! qu'ils ont reçu, et un pilote relancé réclame de nouveau (le registre
//! neuf lui redonne une part de l'arène, la même si les pilotes réclament
//! dans le même ordre).
#![no_std]
#![no_main]

#[cfg(feature = "essai-reprise")]
mod opening;

use basalte_acpi::PhysicalMemory;
use basalte_acpi::enumerate::CopyView;
use basalte_manifest::Cap;
use basalte_sys::{
    CACHE_UNCACHED, ObjectType, Rights, handle_close, handle_info, interrupt_create,
    interrupt_msi_message, memory_derive, memory_pin, memory_pin_page, message_info, process_exit,
    receive, reply,
};
#[cfg(all(feature = "essai-reprise", not(feature = "essai-revocation")))]
use opening as lending;
#[cfg(feature = "essai-revocation")]
use opening::revocation as lending;
#[cfg(all(feature = "essai-reprise", not(feature = "essai-revocation")))]
use quartz_igd::takeover::First;
use quartz_pci::{
    ADOPTED_BYTES, Address, Bar, BarKind, Charge, ConfigAccess, Function, Identity, Permit,
    Refusal, inspect, scan,
};
use quartz_rt::device::{Config, Functions, PAGE, Sealed, Tables, device, ecam};
use quartz_rt::{Buffer, Line, Say, entry_refused_line, kernel_why, place, rights, say};
use quartz_virtio::transport::{Span, locate, locate_shared, memory_bases};
use quartz_wire::chips::{self, Chips, is_chip_right};
use quartz_wire::registry::{
    self, Action, DISPLAY_RUNS, FUNCTIONS, Interrupt, LABEL, PIN_PAGES_MAX, PIN_TABLES_MAX, PINS,
    REGISTERS_MAX, Region, Registry, STATUS_DEVICE, STATUS_OK, VirtioLayout, What, granted,
    pin_fits, pin_tables, status,
};
use quartz_wire::{Call, Words};

/// Où la copie des tables ACPI, la page ECAM courante et une table MSI-X
/// sont projetées.
/// Vendeur PCI des périphériques virtio.
const VIRTIO_VENDOR: u16 = 0x1AF4;
/// Identifiant de la région de mémoire partagée où une carte graphique
/// virtio laisse l'hôte projeter ses blobs
/// (`VIRTIO_GPU_SHM_ID_HOST_VISIBLE`).
const HOST_WINDOW: u8 = 1;
/// Épingles gardées par fonction, une par rang (`PINS` du protocole).
const PIN_SLOTS: usize = 2;
const _: () = assert!(PIN_SLOTS as u64 == PINS);
/// Tables de l'IOMMU tenues pour déjà prises par les épingles :
/// aucune, sauf pour le scénario `gpu-tables`, qui n'en laisse que 4.
const TRIAL_RESERVE: u64 = if cfg!(feature = "essai-tables") {
    PIN_TABLES_MAX - 4
} else {
    0
};
/// La borne du protocole est celle d'une épingle de Basalte.
const _: () = assert!(PIN_PAGES_MAX == basalte_sys::PIN_PAGES_MAX);
const TABLES_VA: u64 = 344 << 30;
const CONFIG_VA: u64 = 345 << 30;
const MSIX_VA: u64 = 346 << 30;
/// Où la table des droits par puce est projetée.
const CHIPS_VA: u64 = 347 << 30;

/// Code de sortie : appel au noyau refusé (le superviseur relance).
const EXIT_KERNEL: u64 = 4;

fn fail(why: &'static [u8]) -> ! {
    say(b"devmgr: FAILED ");
    say(why);
    say(b"\n");
    process_exit(EXIT_KERNEL)
}

/// Marque lue dans l'image de démarrage : cette construction n'est pas
/// livrable.
#[cfg(feature = "essai-tables")]
#[used]
static TEST_BUILD: [u8; 39] = *b"QUARTZ-TEST-BUILD: devmgr essai-tables\n";

#[cfg(any(
    feature = "essai-muet",
    feature = "essai-mort",
    feature = "essai-adoption"
))]
mod trial {
    //! Un gestionnaire muet ou tué, pour les scénarios de ses clients ; ou
    //! qui adopte la carte VGA de QEMU.

    #[cfg(any(feature = "essai-muet", feature = "essai-mort"))]
    use quartz_rt::say;

    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[cfg(feature = "essai-muet")]
    #[used]
    static TEST_BUILD: [u8; 37] = *b"QUARTZ-TEST-BUILD: devmgr essai-muet\n";
    #[cfg(feature = "essai-mort")]
    #[used]
    static TEST_BUILD: [u8; 37] = *b"QUARTZ-TEST-BUILD: devmgr essai-mort\n";

    /// Ne reçoit plus aucun appel : ses clients attendent l'échéance. Ne
    /// rend jamais la main ; le type `()` laisse le code d'après se
    /// compiler sans avertissement.
    #[cfg(feature = "essai-muet")]
    pub fn mute() {
        say(b"devmgr: mute, by the scenario\n");
        quartz_rt::mute(super::EXIT_KERNEL)
    }

    /// Sort pour de bon, l'appel reçu sans réponse : `init` ne relance pas
    /// un service sorti avec 3, et congédie ses appelants (`PeerClosed`).
    /// Ne rend jamais la main, comme [`mute`].
    #[cfg(feature = "essai-mort")]
    pub fn die() {
        say(b"devmgr: killed by the scenario\n");
        basalte_sys::process_exit(3)
    }

    #[cfg(feature = "essai-adoption")]
    #[used]
    static TEST_ADOPTION: [u8; 41] = *b"QUARTZ-TEST-BUILD: devmgr essai-adoption\n";

    /// La carte VGA de QEMU, inscrite à l'inventaire comme la carte Intel : le
    /// registre n'ouvre rien d'une autre.
    #[cfg(feature = "essai-revocation")]
    pub fn disguised(mut function: super::registry::Function) -> super::registry::Function {
        if (function.vendor, function.device) == (0x1234, 0x1111) {
            (function.vendor, function.device) = (0x8086, 0x7D55);
        }
        function
    }

    /// [`quartz_pci::decoy::adopting`], à la place de `quartz_pci::charge`.
    #[cfg(feature = "essai-adoption")]
    pub fn adopting(
        functions: &mut super::Functions,
        at: super::Address,
        listed: super::Identity,
        named: bool,
    ) -> super::Charge {
        let only = cfg!(feature = "essai-revocation");
        quartz_pci::decoy::adopting(functions, at, listed, named, only)
    }
}

/// Ce que le gestionnaire garde d'une fonction mise en service.
#[derive(Clone, Copy)]
struct Device {
    /// Première page et pages de la mémoire des registres.
    registers: (u64, u64),
    /// Sa place sur le bus (bus, puis périphérique et fonction), pour le
    /// journal.
    address: u16,
    /// L'interruption créée pour le pilote, pas encore prise.
    interrupt: Option<u64>,
    /// Les mémoires du pilote épinglées pour elle (`OP_PIN`), une par
    /// rang, avec les tables de l'IOMMU qu'elles peuvent coûter au plus
    /// ([`pin_tables`]) : le gestionnaire les a payées et les rend à la
    /// réclamation suivante.
    pins: [Option<(u64, u64)>; PIN_SLOTS],
    /// Première trame et pages de la fenêtre de l'hôte d'une carte
    /// graphique accélérée (région partagée virtio d'identifiant 1), si
    /// elle en a une et que le registre l'a admise.
    window: Option<HostWindow>,
    /// Le droit d'écrire dans sa configuration ; `None` : une carte
    /// d'affichage adoptée telle quelle, dont rien ne s'écrit et dont les
    /// registres ne se prêtent qu'en lecture.
    permit: Option<Permit>,
    /// Ce qu'une carte adoptée, ouverte par cette construction d'essai,
    /// laisse demander.
    #[cfg(feature = "essai-reprise")]
    opened: Option<opening::Opened>,
    /// La mémoire de la carte VGA de QEMU que cette construction d'essai prête.
    #[cfg(feature = "essai-revocation")]
    lent: Option<quartz_igd::Lent>,
}

impl Device {
    /// Ouvre la mémoire DMA `memory` à cette seule fonction (IOMMU). Faux
    /// si le noyau refuse, ou sans [`Permit`] : une carte adoptée n'est
    /// jamais attachée, son balayage serait coupé.
    fn attach(&self, functions: Option<&Functions>, memory: u64) -> bool {
        self.permit
            .as_ref()
            .zip(functions)
            .is_some_and(|(permit, functions)| functions.attach(permit, memory).is_ok())
    }
}

/// Des trames de la machine : numéro de la première, et leur nombre.
type Frames = (u64, u64);

/// Une fenêtre de l'hôte, telle que la carte la décrit.
#[derive(Clone, Copy)]
struct HostWindow {
    frames: Frames,
    /// Le numéro du BAR qui la porte.
    bar: u8,
}

/// Rend ce que le gestionnaire tenait encore d'une réclamation d'avant :
/// l'interruption jamais prise, les épingles.
fn forget(previous: Device) {
    for handle in previous
        .pins
        .into_iter()
        .map(|kept| kept.map(|(pin, _)| pin))
        .chain([previous.interrupt])
        .flatten()
    {
        let _ = handle_close(handle);
    }
}

/// Épingle la mémoire `lent`, prêtée par le pilote de `device` en lecture,
/// l'ouvre à la seule fonction dans l'IOMMU (les tables sont débitées au
/// gestionnaire, qui paie déjà le domaine), la garde au rang `rank` et
/// rend sa taille. L'épingle qui était à ce rang est rendue d'abord, même
/// si la nouvelle est refusée : ses tables ne comptent plus. `held` : les
/// tables que coûtent au plus toutes les autres épingles gardées ; la
/// nouvelle est refusée si elle passe [`PIN_TABLES_MAX`] avec elles
/// (relecture de la 0.36.0, M1). Une épingle ne se transmet pas
/// (Basalte) : le pilote épingle la même mémoire de son côté pour en lire
/// les adresses. `lent` est toujours fermée.
fn lend(
    roots: &Roots,
    functions: Option<&Functions>,
    device: &mut Device,
    rank: usize,
    lent: u64,
    held: u64,
) -> Option<u64> {
    if let Some((old, _)) = device.pins.get_mut(rank).and_then(Option::take) {
        let _ = handle_close(old);
    }
    let info = handle_info(lent, 0).ok();
    let bytes = info
        .filter(|info| info.word & 0xFF == ObjectType::Memory as u64)
        .map_or(0, |info| info.bytes);
    let pages = bytes / PAGE;
    let pinned = if pages == 0 || pages > PIN_PAGES_MAX {
        None
    } else {
        memory_pin(roots.arena, lent).ok()
    };
    let _ = handle_close(lent);
    let Some(pin) = pinned else {
        lent_line(device.address, pages, b" refused");
        return None;
    };
    // Les trames, lues avant d'ouvrir quoi que ce soit : une trame
    // illisible fait refuser l'épingle.
    let Some(tables) = pin_tables((0..pages).map(|page| memory_pin_page(pin, page))) else {
        lent_line(device.address, pages, b" refused, a frame unreadable");
        let _ = handle_close(pin);
        return None;
    };
    if !pin_fits(held, tables) {
        // Au-delà de la borne, le compte s'est arrêté (`pin_tables`).
        let line = place(Line::new().text(b"devmgr: "), device.address)
            .text(b" lent memory of ")
            .decimal(pages)
            .text(b" pages refused, ");
        let line = if tables > PIN_TABLES_MAX {
            line.text(b"more than ")
                .decimal(PIN_TABLES_MAX)
                .text(b" IOMMU tables, ")
        } else {
            line.decimal(tables).text(b" IOMMU tables at most, ")
        };
        line.decimal(PIN_TABLES_MAX.saturating_sub(held))
            .text(b" left")
            .say();
        let _ = handle_close(pin);
        return None;
    }
    if !device.attach(functions, pin) {
        lent_line(device.address, pages, b" NOT attached, refused");
        let _ = handle_close(pin);
        return None;
    }
    if let Some(kept) = device.pins.get_mut(rank) {
        *kept = Some((pin, tables));
    }
    place(Line::new().text(b"devmgr: "), device.address)
        .text(b" lent memory of ")
        .decimal(pages)
        .text(b" pages pinned and attached, ")
        .decimal(tables)
        .text(b" IOMMU tables at most")
        .say();
    Some(pages.saturating_mul(PAGE))
}

/// Dit au journal une mémoire prêtée par un pilote :
/// `devmgr: 00:03.0 lent memory of 1000 pages pinned and attached`.
fn lent_line(address: u16, pages: u64, outcome: &'static [u8]) {
    place(Line::new().text(b"devmgr: "), address)
        .text(b" lent memory of ")
        .decimal(pages)
        .text(b" pages")
        .text(outcome)
        .say();
}

/// La fenêtre de l'hôte d'une carte, au journal : sa place et ses pages,
/// jamais son adresse (`devmgr: 00:03.0 host window, 65536 pages`).
fn window_line(address: u16, pages: u64) {
    place(Line::new().text(b"devmgr: "), address)
        .text(b" host window, ")
        .decimal(pages)
        .text(b" pages")
        .say();
}

/// Dit au journal la mémoire DMA ouverte (ou refusée) à une fonction :
/// `devmgr: 02:00.0 DMA of 256 pages attached`.
fn dma_line(address: u16, pages: u64, outcome: &'static [u8]) {
    place(Line::new().text(b"devmgr: "), address)
        .text(b" DMA of ")
        .decimal(pages)
        .text(b" pages")
        .text(outcome)
        .say();
}

/// Les racines, que seul ce processus tient.
struct Roots {
    device: u64,
    arena: u64,
    irq: u64,
}

/// Programme une interruption pour la fonction : MSI-X d'abord (première
/// entrée de la table), MSI sinon. Rend la poignée du vecteur, gardée
/// jusqu'à ce que le pilote la prenne.
fn interrupt(roots: &Roots, config: &mut Config, function: &Function) -> Option<(u64, Interrupt)> {
    if function.msix.is_none() && function.msi.is_none() {
        return None;
    }
    let irq = interrupt_create(roots.irq, 0).ok()?;
    let programmed = interrupt_msi_message(irq)
        .ok()
        .and_then(|message| program(roots, config, function, message));
    if programmed.is_none() {
        let _ = handle_close(irq);
    }
    programmed.map(|kind| (irq, kind))
}

fn program(
    roots: &Roots,
    config: &mut Config,
    function: &Function,
    (address, data): (u64, u64),
) -> Option<Interrupt> {
    let [a0, a1, a2, a3, a4, a5, a6, a7] = address.to_le_bytes();
    let (low, high) = (
        u32::from_le_bytes([a0, a1, a2, a3]),
        u32::from_le_bytes([a4, a5, a6, a7]),
    );
    let data = u32::try_from(data & 0xFFFF_FFFF).unwrap_or(0);
    if let Some(msix) = function.msix {
        let bar = function
            .bars
            .get(usize::from(msix.table.bar))
            .copied()
            .flatten()?;
        let table = bar.address.checked_add(u64::from(msix.table.offset))?;
        let (entries, at, handle) = device(roots.device, table, 16, MSIX_VA).ok()?;
        entries.write32(at, low);
        entries.write32(at.saturating_add(4), high);
        entries.write32(at.saturating_add(8), data);
        entries.write32(at.saturating_add(12), 0);
        entries.release(handle);
        // Validation (bit 31 du mot de la capacité), masque de fonction
        // (bit 30) levé.
        let offset = u16::from(msix.offset);
        let control = config.read(offset);
        config.write(offset, (control | 1 << 31) & !(1 << 30));
        return Some(Interrupt::MsiX);
    }
    let msi = function.msi?;
    if high != 0 && !msi.address64 {
        return None;
    }
    let offset = u16::from(msi.offset);
    config.write(offset.saturating_add(4), low);
    let data_at = if msi.address64 {
        config.write(offset.saturating_add(8), high);
        offset.saturating_add(12)
    } else {
        offset.saturating_add(8)
    };
    // La donnée tient dans les 16 bits bas ; le reste du mot est gardé.
    let kept = config.read(data_at) & 0xFFFF_0000;
    config.write(data_at, kept | data & 0xFFFF);
    // Un seul vecteur (bits 20 à 22 à zéro), validation (bit 16).
    let control = config.read(offset);
    config.write(offset, control & !(7 << 20) | 1 << 16);
    Some(Interrupt::Msi)
}

/// Refuse la fonction à `address`, la raison au journal.
fn refuse(address: u16, why: &'static [u8]) {
    place(Line::new().text(b"devmgr: "), address)
        .text(b" refused (")
        .text(why)
        .text(b")")
        .say();
}

/// Une fonction prise en main, son interruption, et la place de ses
/// structures virtio.
type Charged = (Device, Interrupt, Option<VirtioLayout>);

/// Prend en main la fonction à `address`, que l'inventaire a vue comme
/// `listed`. Une carte d'affichage peut être allumée : elle n'est jamais
/// mise en service ([`bring_up`]), qui l'éteindrait ; `quartz_pci::charge`
/// en décide, d'après l'inventaire et la relecture.
fn charge(
    roots: &Roots,
    functions: &mut Functions,
    address: u16,
    listed: Option<registry::Function>,
    previous: Option<Device>,
    named: bool,
) -> Option<Charged> {
    // L'interruption d'une réclamation d'avant, jamais prise, et ses
    // épingles : rendues.
    if let Some(previous) = previous {
        forget(previous);
    }
    let [bus, low] = address.to_be_bytes();
    let at = Address::new(bus, low >> 3, low & 7)?;
    let listed = listed.map(|function| Identity {
        vendor: function.vendor,
        device: function.device,
        class: function.class,
    });
    let decided = listed.map_or(Charge::Refuse(Refusal::Changed), |listed| {
        decide(functions, at, listed, named)
    });
    match decided {
        Charge::BringUp(permit) => bring_up(roots, functions, address, permit),
        Charge::Adopt(base) => take_lit(address, base),
        Charge::Refuse(why) => {
            refuse(address, why.why());
            None
        }
    }
}

#[cfg(not(feature = "essai-adoption"))]
use quartz_pci::charge as decide;
#[cfg(feature = "essai-adoption")]
use trial::adopting as decide;

/// Adopte une carte d'affichage allumée, ses registres à `base` : aucune
/// écriture, ni dans son espace de configuration ni dans ses registres. Ni
/// interruption, ni mémoire DMA, ni épingle : l'attacher à l'IOMMU couperait
/// ce que le balayage lit.
fn take_lit(address: u16, base: u64) -> Option<Charged> {
    let device = Device {
        registers: (base / PAGE, ADOPTED_BYTES / PAGE),
        address,
        interrupt: None,
        pins: [None; PIN_SLOTS],
        window: None,
        permit: None,
        #[cfg(feature = "essai-reprise")]
        opened: None,
        #[cfg(feature = "essai-revocation")]
        lent: None,
    };
    Some((device, Interrupt::Polled, None))
}

/// Met en service la fonction que `permit` ouvre, pour un pilote :
/// décodage, maîtrise du bus, interruption. `None`, avec la raison au
/// journal, si elle ne peut pas être confiée.
fn bring_up(
    roots: &Roots,
    functions: &mut Functions,
    address: u16,
    permit: Permit,
) -> Option<Charged> {
    // (la fenêtre de l'hôte, s'il y en a une, est dans `Device::window`)
    let refuse = |why| refuse(address, why);
    let mut config = functions.open(&permit)?;
    let Ok(function) = inspect(&mut config) else {
        refuse(b"configuration space");
        return None;
    };
    // Les registres : pour une fonction virtio moderne, le BAR de ses
    // structures ; sinon le premier BAR de mémoire (une carte Realtek
    // met ses ports d'entrée-sortie au BAR 0 et ses registres au BAR 2).
    // De mémoire, posé par le micrologiciel au début d'une page.
    let usable =
        |bar: &Bar| bar.kind != BarKind::Io && bar.address != 0 && bar.address.is_multiple_of(PAGE);
    let layout = virtio_layout(&mut config, &function);
    let window = layout.and_then(|(_, _, window)| window);
    let layout = layout.map(|(index, layout, _)| (index, layout));
    let bar = match layout {
        Some((index, _)) => function.bars.get(index).copied().flatten().filter(usable),
        None => function
            .bars
            .iter()
            .flatten()
            .copied()
            .find(|bar| bar.kind != BarKind::Io),
    };
    let layout = layout.map(|(_, layout)| layout);
    let Some(bar) = bar.filter(usable) else {
        refuse(b"no memory BAR");
        return None;
    };
    let pages = bar.size.min(REGISTERS_MAX).div_ceil(PAGE);
    if pages == 0 {
        refuse(b"empty BAR");
        return None;
    }
    // Décodage de la mémoire et maîtrise du bus (bits 1 et 2), ligne
    // d'interruption héritée coupée (bit 10) ; le statut (16 bits hauts,
    // effacés en y écrivant 1) est écrit à zéro.
    let command = config.read(0x04) & 0xFFFF;
    config.write(0x04, command | 0x406);
    let interrupt = interrupt(roots, &mut config, &function);
    let device = Device {
        permit: Some(permit),
        #[cfg(feature = "essai-reprise")]
        opened: None,
        #[cfg(feature = "essai-revocation")]
        lent: None,
        registers: (bar.address / PAGE, pages),
        address,
        interrupt: interrupt.map(|(irq, _)| irq),
        pins: [None; PIN_SLOTS],
        window,
    };
    Some((
        device,
        interrupt.map_or(Interrupt::Polled, |(_, kind)| kind),
        layout,
    ))
}

/// Coupe la maîtrise du bus de la fonction que `permit` ouvre et la relit :
/// `Some(())` si elle est coupée, d'après la carte : une carte défaillante
/// mais honnête s'arrête, une carte hostile peut ignorer le bit et mentir à
/// la relecture (la barrière est alors l'IOMMU, relecture de b054d21, p2).
/// Une carte adoptée n'a pas de `permit` : son balayage lit la mémoire, on
/// ne le coupe pas.
fn quiesce(functions: &mut Functions, permit: &Permit) -> Option<()> {
    let mut config = functions.open(permit)?;
    let command = config.read(0x04) & 0xFFFF;
    config.write(0x04, command & !BUS_MASTER);
    (config.read(0x04) & BUS_MASTER == 0).then_some(())
}

/// Maîtrise du bus, bit 2 du registre de commande.
const BUS_MASTER: u32 = 1 << 2;

/// Pour une fonction virtio moderne (vendeur 0x1AF4) dont les structures
/// sont toutes dans un même BAR : ce BAR et leur place. Une fonction
/// virtio dont les capacités sont fausses n'en a pas : son pilote la
/// refusera.
///
/// Avec elles, les trames de sa fenêtre de l'hôte (région de mémoire
/// partagée d'identifiant [`HOST_WINDOW`], carte graphique accélérée).
/// Des capacités de mémoire partagée fausses, ou une fenêtre que son BAR
/// ne porte pas : pas de fenêtre, dit au journal ; la carte sert sans.
fn virtio_layout(
    config: &mut Config,
    function: &Function,
) -> Option<(usize, VirtioLayout, Option<HostWindow>)> {
    if function.header.vendor != VIRTIO_VENDOR {
        return None;
    }
    let found = locate(config, function).ok()?;
    let bar = found.common.bar;
    let regions = [
        Some(found.common),
        Some(found.notify),
        Some(found.isr),
        found.device,
    ];
    if regions.iter().flatten().any(|region| region.bar != bar) {
        return None;
    }
    let region = |region: quartz_virtio::transport::Region| Region {
        offset: region.offset,
        length: region.length,
    };
    let window = match locate_shared(config, function, &found) {
        Ok(shared) => match shared.get(HOST_WINDOW) {
            None => None,
            Some(region) => {
                let frames = region.frames(function);
                if frames.is_none() {
                    Line::new()
                        .text(b"devmgr: host window outside its BAR, refused")
                        .say();
                }
                frames.map(|frames| HostWindow {
                    frames,
                    bar: region.bar,
                })
            }
        },
        Err(_) => {
            Line::new()
                .text(b"devmgr: shared memory capabilities refused, no host window")
                .say();
            None
        }
    };
    Some((
        usize::from(bar),
        VirtioLayout {
            common: region(found.common),
            notify: region(found.notify),
            notify_multiplier: found.notify_multiplier,
            isr: region(found.isr),
            device: found.device.map(region),
        },
        window,
    ))
}

/// Fonctions dont les BAR sont relus pour juger une fenêtre, au plus.
const SEEN: usize = 96;

/// Les fonctions trouvées au départ : où elles sont, et combien de BAR
/// leur en-tête porte.
struct Seen {
    functions: [Option<(Address, usize)>; SEEN],
    /// Il y en avait plus que de places : aucune fenêtre n'est jugée sûre.
    overflowed: bool,
}

impl Seen {
    const fn new() -> Self {
        Self {
            functions: [None; SEEN],
            overflowed: false,
        }
    }

    fn push(&mut self, address: Address, bars: usize) {
        match self.functions.iter_mut().find(|place| place.is_none()) {
            Some(place) => *place = Some((address, bars)),
            None => self.overflowed = true,
        }
    }
}

/// La fenêtre de la fonction à `address` touche-t-elle un BAR de la
/// machine, hors le sien ? `Some` : oui, ou on ne sait pas, et pourquoi.
/// Tout est jugé de la base du BAR de la fenêtre à la fin de celle-ci
/// ([`Span::of_window`]). Des autres fonctions, la base de chaque BAR,
/// relue dans l'espace de configuration **sans rien écrire** (mesurer une
/// taille couperait un pilote en marche) ; des fonctions déjà confiées
/// (`taken`), tout ce que leur pilote tient.
fn window_refused(
    functions: &mut Functions,
    seen: &Seen,
    taken: &[Option<Device>],
    address: u16,
    window: HostWindow,
) -> Option<&'static [u8]> {
    use quartz_pci::Segment as _;
    const OVER: &[u8] = b" host window over another BAR, refused";
    if seen.overflowed {
        return Some(b" host window not judged (too many PCI functions), refused");
    }
    let [bus, low] = address.to_be_bytes();
    let own = Address::new(bus, low >> 3, low & 7);
    let base = seen
        .functions
        .iter()
        .flatten()
        .find(|(place, _)| Some(*place) == own)
        .and_then(|(place, bars)| {
            let bases = memory_bases(|offset| functions.read(*place, offset), *bars);
            bases.get(usize::from(window.bar)).copied().flatten()
        });
    let Some(span) = base.and_then(|base| Span::of_window(base, window.frames)) else {
        return Some(b" host window outside its BAR, refused");
    };
    let bases_clear = seen.functions.iter().flatten().all(|(place, bars)| {
        let bases = memory_bases(|offset| functions.read(*place, offset), *bars);
        span.clear_of_bases(bases, (Some(*place) == own).then_some(window.bar))
    });
    let taken_clear = taken
        .iter()
        .flatten()
        .filter(|device| device.address != address)
        .flat_map(|device| [Some(device.registers), device.window.map(|w| w.frames)])
        .flatten()
        .all(|(first, pages)| {
            // Ce qui déborde n'a jamais été confié.
            Span::of_window(first.saturating_mul(PAGE), (first, pages))
                .is_none_or(|held| span.apart(held))
        });
    (!bases_clear || !taken_clear).then_some(OVER)
}

/// Processeurs logiques en service d'après la MADT (ACPI 6.5, 5.2.12 :
/// 44 octets d'en-tête, puis des entrées « genre, longueur » ; genre 0,
/// APIC local, drapeaux à 4 ; genre 9, x2APIC local, drapeaux à 8).
fn threads(view: &mut CopyView<'_>) -> Option<u32> {
    let madt = view.find(b"APIC")?;
    let mut at: u64 = 44;
    let mut count: u32 = 0;
    // Borné : une entrée fait au moins deux octets.
    for _ in 0..registry::PROCESSORS_MAX {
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
        count = count.saturating_add(u32::from(enabled));
        if len < 2 {
            break;
        }
        at = at.checked_add(u64::from(len))?;
    }
    Some(count)
}

fn answer(handles: u64, words: Words) -> bool {
    // Un appelant mort entre-temps n'attend plus de réponse.
    reply(message_info(0, handles, LABEL, false), words).is_ok()
}

/// Répond `words` avec la poignée `handle`, que la réponse emporte avec
/// les seuls droits `kept` ; si elle ne part pas, elle est fermée.
fn give(buffer: &mut Buffer, handle: u64, kept: Rights, words: Words) -> bool {
    buffer.attach(handle, kept);
    if answer(1, words) {
        return true;
    }
    let _ = handle_close(handle);
    let _ = answer(0, status(STATUS_DEVICE));
    false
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
    let handle = |cap, why: &'static [u8]| match block.handle(cap) {
        Some(handle) => u64::from(handle),
        None => fail(why),
    };
    let endpoint = handle(Cap::Receive, b"no receive capability");
    let roots = Roots {
        device: handle(Cap::DeviceRoot, b"no device-root capability"),
        arena: handle(Cap::Dma, b"no dma capability"),
        irq: handle(Cap::IrqRoot, b"no irq-root capability"),
    };
    let acpi = handle(Cap::Acpi, b"no acpi capability");
    let arena_pages = handle_info(roots.arena, 0).map_or(0, |info| info.bytes / PAGE);

    #[cfg(all(feature = "essai-reprise", not(feature = "essai-revocation")))]
    let mut first = First::new(basalte_manifest::StartWord::decode(word).restarts);
    #[cfg(feature = "essai-reprise")]
    let mut screen: Option<lending::Screen> = None;
    let mut registry = Registry::new(u32::try_from(arena_pages).unwrap_or(u32::MAX));
    // La table des droits par puce, par la seule entrée de l'image que le
    // manifeste donne (`boot-entry:chip_rights`), lue une fois. Absente,
    // vide ou refusée : aucun droit par puce n'ouvre rien ; les droits
    // par classe n'en dépendent pas. Présente mais non projetée (quota trop
    // court, par exemple) : dit comme un échec, jamais comme une table
    // absente ; le gestionnaire continue (les autres pilotes n'en
    // dépendent pas), sans droit par puce.
    let table = match Sealed::map_entry(block.entry(chips::ENTRY), CHIPS_VA) {
        Ok(table) => table,
        Err(refused) => {
            entry_refused_line(b"devmgr", chips::ENTRY.as_bytes(), refused)
                .text(b", no chip right opens anything")
                .say();
            None
        }
    };
    match table.as_ref().map(|table| Chips::parse(table.bytes())) {
        Some(Ok(table)) => {
            registry.restrict(table);
            Line::new()
                .text(b"devmgr: chip table read, ")
                .decimal(table.len() as u64)
                .text(b" chip rights")
                .say();
        }
        Some(Err(malformed)) => Line::new()
            .text(b"devmgr: chip table refused at line ")
            .decimal(malformed.line as u64)
            .text(b", no chip right opens anything")
            .say(),
        None => say(b"devmgr: no chip table, no chip right opens anything\n"),
    }
    let mut devices: [Option<Device>; FUNCTIONS] = [None; FUNCTIONS];
    // Ce que l'inventaire lira : les tables présentes et les processeurs
    // en service. Le registre borne les deux.
    // Une copie refusée par le noyau (quota trop court, par exemple) est
    // dite comme telle, jamais comme une machine sans tables.
    let tables = Tables::map(acpi, TABLES_VA)
        .inspect_err(|error| {
            Line::new()
                .text(b"devmgr: FAILED ACPI tables not mapped (")
                .text(kernel_why(*error))
                .text(b")")
                .say();
        })
        .ok();
    let window = tables.as_ref().and_then(Tables::view).and_then(|mut view| {
        for table in view.tables() {
            let _ = registry.table(table.signature);
        }
        if let Some(count) = threads(&mut view) {
            let _ = registry.processors(count);
        }
        ecam(&mut view)
    });
    let mut seen = Seen::new();
    let mut functions = window.map(|(ecam, first, last)| {
        let mut functions = Functions::new(roots.device, ecam, CONFIG_VA);
        let mut count = 0u64;
        scan(&mut functions, first, last, &mut |found| {
            let class = found.header.class;
            let class = u32::from(class.base) << 16
                | u32::from(class.sub) << 8
                | u32::from(class.interface);
            let address = u16::from(found.address.bus()) << 8
                | u16::from(found.address.device()) << 3
                | u16::from(found.address.function());
            let function = registry::Function {
                address,
                class,
                vendor: found.header.vendor,
                device: found.header.device,
            };
            #[cfg(feature = "essai-revocation")]
            let function = trial::disguised(function);
            if registry.push(function) {
                count = count.saturating_add(1);
            }
            // Tous les BAR de la machine, pour juger une fenêtre de l'hôte.
            let bars = match found.header.kind {
                quartz_pci::Kind::Endpoint { .. } => 6,
                _ => 2,
            };
            seen.push(found.address, bars);
        });
        functions.release();
        Line::new()
            .text(b"devmgr: ")
            .decimal(count)
            .text(b" PCI functions, ")
            .decimal(arena_pages)
            .text(b" DMA pages")
            .say();
        functions
    });
    if functions.is_none() {
        say(b"devmgr: no PCI configuration window, nothing to give\n");
    }
    #[cfg(feature = "essai-muet")]
    trial::mute();

    loop {
        // Une poignée au plus est acceptée par message : la mémoire prêtée
        // à « épingler ».
        buffer.accept(1);
        // Un écran pris se rend à son heure, que son pilote vive ou non.
        #[cfg(feature = "essai-reprise")]
        let deadline = lending::wake(&mut screen);
        #[cfg(not(feature = "essai-reprise"))]
        let deadline = None::<u64>;
        // Pour le noyau, `u64::MAX` veut dire « jamais ».
        let deadline = deadline.map_or(u64::MAX, |at| at.min(u64::MAX - 1));
        let message = match receive(endpoint, deadline) {
            Ok(message) => message,
            #[cfg(feature = "essai-reprise")]
            Err(basalte_sys::Error::TimedOut | basalte_sys::Error::WouldBlock) => continue,
            Err(_) => fail(b"receive"),
        };
        let call = Call::from_info(message.label, message.info, message.words);
        // La mémoire jointe à « épingler » ; à toute autre demande, une
        // poignée jointe est fermée aussitôt.
        let mut lent = (call.handles > 0).then(|| buffer.received());
        #[cfg(feature = "essai-mort")]
        trial::die();
        let action = registry.decide(&call);
        if !matches!(action, Action::Pin { .. })
            && let Some(handle) = lent.take()
        {
            let _ = handle_close(handle);
        }
        match action {
            Action::Reply(words) => {
                let _ = answer(0, words);
            }
            Action::Claim { slot, address } => {
                #[cfg(feature = "essai-reprise")]
                if let Some(screen) = screen.as_mut() {
                    screen.gone(slot);
                }
                // Sortie de sa place : si la mise en service échoue, rien de
                // ce qu'elle tenait n'est rendu deux fois.
                let previous = devices.get_mut(slot).and_then(Option::take);
                let brought = functions.as_mut().and_then(|functions| {
                    let named = u32::try_from(call.caller).is_ok_and(is_chip_right);
                    let listed = registry.inventoried(slot);
                    charge(&roots, functions, address, listed, previous, named)
                });
                if let Some(functions) = functions.as_mut() {
                    functions.release();
                }
                // Une fenêtre qui touche le BAR d'une voisine (carte qui
                // ment sur la taille ou la place du sien) n'est pas
                // confiée : ses pages iraient au client du pilote.
                let window = brought.as_ref().and_then(|(device, ..)| device.window);
                let refusal = window
                    .zip(functions.as_mut())
                    .and_then(|(window, functions)| {
                        let refusal = window_refused(functions, &seen, &devices, address, window);
                        functions.release();
                        refusal
                    });
                let words = match (brought, devices.get_mut(slot)) {
                    (Some((device, kind, layout)), Some(kept)) => {
                        *kept = Some(device);
                        let bytes = device.registers.1.saturating_mul(PAGE);
                        // Le droit du manifeste : la classe, les 24 bits
                        // bas de l'étiquette.
                        let [.., base, sub, interface] = call.caller.to_be_bytes();
                        place(Line::new().text(b"devmgr: "), address)
                            .text(b" given to class ")
                            .hex(base)
                            .text(b".")
                            .hex(sub)
                            .text(b".")
                            .hex(interface)
                            .text(match kind {
                                Interrupt::MsiX => b", msi-x" as &[u8],
                                Interrupt::Msi => b", msi",
                                Interrupt::Polled => b", no interrupt",
                            })
                            .say();
                        let words = match layout {
                            Some(layout) => registry.claimed_virtio(slot, kind, bytes, layout),
                            None => registry.claimed(slot, kind, bytes),
                        };
                        // Une carte allumée ne prête que quelques pages.
                        if device.permit.is_none() {
                            registry.adopted(slot);
                            #[cfg(feature = "essai-revocation")]
                            if let Some((kept, functions)) = kept.as_mut().zip(functions.as_mut()) {
                                kept.lent = lending::find(roots.device, kept, functions)
                                    .filter(|lent| registry.open(slot, lent.bytes));
                            }
                            #[cfg(all(
                                feature = "essai-reprise",
                                not(feature = "essai-revocation")
                            ))]
                            if let Some(kept) = kept.as_mut() {
                                kept.opened = opening::find(
                                    roots.device,
                                    kept,
                                    functions.as_ref(),
                                    first.take(),
                                )
                                .filter(|opened| registry.open(slot, opened.bytes()));
                            }
                        }
                        // La fenêtre de l'hôte : gardée seulement si le
                        // registre l'admet (fonction d'affichage en
                        // service, taille bornée).
                        if let Some(kept) = kept.as_mut() {
                            if let Some(why) = refusal {
                                place(Line::new().text(b"devmgr: "), address)
                                    .text(why)
                                    .say();
                                kept.window = None;
                            }
                            kept.window = kept.window.filter(|window| {
                                registry.window(slot, window.frames.1.saturating_mul(PAGE))
                            });
                            if let Some(HostWindow {
                                frames: (_, pages), ..
                            }) = kept.window
                            {
                                window_line(address, pages);
                            }
                        }
                        words
                    }
                    _ => registry.failed(slot),
                };
                let _ = answer(0, words);
            }
            #[cfg(feature = "essai-reprise")]
            Action::Borrow { slot, decision } => {
                let device = devices.get(slot).and_then(Option::as_ref);
                let lent = device.ok_or(STATUS_DEVICE).and_then(|device| {
                    let functions = functions.as_ref();
                    lending::lend(roots.device, slot, device, decision, functions, &mut screen)
                });
                match lent {
                    // La table est déjà posée : si personne ne s'en servira,
                    // rendue sans attendre l'échéance.
                    Ok((handle, kept, bytes)) => {
                        if !give(&mut buffer, handle, kept, granted(bytes))
                            && let Some(screen) = screen.as_mut()
                        {
                            screen.gone(slot);
                        }
                    }
                    Err(refused) => {
                        let _ = answer(0, status(refused));
                    }
                }
            }
            #[cfg(feature = "essai-reprise")]
            Action::Loan {
                slot,
                decision,
                want,
            } => {
                let granted = screen
                    .as_mut()
                    .is_some_and(|screen| screen.ask(slot, functions.as_ref(), decision, want));
                let _ = answer(0, status(if granted { STATUS_OK } else { STATUS_DEVICE }));
            }
            // Jamais demandé : ce gestionnaire n'ouvre aucune carte.
            #[cfg(not(feature = "essai-reprise"))]
            Action::Borrow { .. } | Action::Loan { .. } => {
                let _ = answer(0, status(STATUS_DEVICE));
            }
            Action::Quiesce { slot, address } => {
                // La maîtrise du bus coupée (bit 2 du registre de
                // commande), relue coupée : la carte d'un pilote qui n'a pas
                // pu l'arrêter n'écrit plus dans sa part DMA quand il la
                // rend. Rouverte à la prochaine réclamation (`bring_up`).
                let permit = devices
                    .get(slot)
                    .and_then(Option::as_ref)
                    .and_then(|device| device.permit);
                let cut = functions
                    .as_mut()
                    .zip(permit)
                    .and_then(|(functions, permit)| quiesce(functions, &permit));
                if let Some(functions) = functions.as_mut() {
                    functions.release();
                }
                let outcome: &[u8] = if cut.is_some() {
                    b" bus mastering cut"
                } else {
                    b" bus mastering NOT cut"
                };
                place(Line::new().text(b"devmgr: "), address)
                    .text(outcome)
                    .say();
                let _ = answer(
                    0,
                    cut.map_or(status(STATUS_DEVICE), |()| [STATUS_OK, 0, 0, 0]),
                );
            }
            Action::Pin { slot, rank, .. } => {
                // Les tables de toutes les autres épingles gardées, toutes
                // fonctions confondues.
                let held = devices
                    .iter()
                    .enumerate()
                    .flat_map(|(at, device)| {
                        device.iter().flat_map(move |device| {
                            device.pins.iter().enumerate().filter_map(move |(r, kept)| {
                                kept.filter(|_| (at, r) != (slot, rank)).map(|(_, t)| t)
                            })
                        })
                    })
                    .fold(TRIAL_RESERVE, u64::saturating_add);
                let device = devices.get_mut(slot).and_then(Option::as_mut);
                let given = match (device, lent.take()) {
                    (Some(device), Some(lent)) if device.permit.is_some() => {
                        lend(&roots, functions.as_ref(), device, rank, lent, held)
                    }
                    (_, Some(lent)) => {
                        let _ = handle_close(lent);
                        None
                    }
                    _ => None,
                };
                let _ = answer(0, given.map_or(status(STATUS_DEVICE), granted));
            }
            Action::Take {
                slot,
                what,
                rank,
                first,
                pages,
                ..
            } => {
                let memory = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
                let device = devices.get_mut(slot).and_then(Option::as_mut);
                let derived = match (what, device) {
                    (What::Registers, Some(device)) if device.permit.is_some() => {
                        let (first, pages) = device.registers;
                        let wanted = rights(memory.union(Rights::TRANSFER));
                        memory_derive(roots.device, first, pages, wanted, CACHE_UNCACHED)
                            .ok()
                            .map(|handle| (handle, memory, pages.saturating_mul(PAGE)))
                    }
                    // D'une carte allumée, les seules pages que son pilote
                    // lit, et sans droit d'écriture.
                    (What::DisplayRegisters, Some(device)) if device.permit.is_none() => {
                        DISPLAY_RUNS
                            .get(usize::from(rank))
                            .and_then(|&(run, pages)| {
                                let first = device.registers.0.checked_add(u64::from(run))?;
                                let kept = Rights::READ.union(Rights::MAP);
                                let wanted = rights(kept.union(Rights::TRANSFER));
                                let pages = u64::from(pages);
                                memory_derive(roots.device, first, pages, wanted, CACHE_UNCACHED)
                                    .ok()
                                    .map(|handle| (handle, kept, pages.saturating_mul(PAGE)))
                            })
                    }
                    // La mémoire DMA n'est ouverte qu'à la fonction du
                    // pilote (son domaine de l'IOMMU) ; si le noyau
                    // refuse, rien n'est donné.
                    (What::Dma, Some(device)) if device.permit.is_some() => {
                        let kept = memory.union(Rights::DMA);
                        let wanted = rights(kept.union(Rights::TRANSFER));
                        let (first, pages) = (u64::from(first), u64::from(pages));
                        memory_derive(roots.arena, first, pages, wanted, CACHE_UNCACHED)
                            .ok()
                            .and_then(|handle| {
                                if device.attach(functions.as_ref(), handle) {
                                    dma_line(device.address, pages, b" attached");
                                    Some(handle)
                                } else {
                                    dma_line(device.address, pages, b" NOT attached, refused");
                                    let _ = handle_close(handle);
                                    None
                                }
                            })
                            .map(|handle| (handle, kept, pages.saturating_mul(PAGE)))
                    }
                    // La fenêtre de l'hôte : de la mémoire de la carte,
                    // pas de l'invité. Ni `DMA` (aucune adresse physique
                    // n'en est lue), ni attache à l'IOMMU. `DUPLICATE` et
                    // `TRANSFER` restent au pilote : il en dérive un blob
                    // à la fois et le confie à son client (une dérivée
                    // n'a que des droits de sa source).
                    (What::HostWindow, Some(device)) => device.window.and_then(|window| {
                        let (first, pages) = window.frames;
                        let kept = memory.union(Rights::DUPLICATE).union(Rights::TRANSFER);
                        memory_derive(roots.device, first, pages, rights(kept), CACHE_UNCACHED)
                            .ok()
                            .map(|handle| (handle, kept, pages.saturating_mul(PAGE)))
                    }),
                    // Lier et acquitter, rien d'autre : le message MSI
                    // reste au gestionnaire.
                    (What::Interrupt, Some(device)) => {
                        device.interrupt.take().map(|irq| (irq, Rights::RECEIVE, 0))
                    }
                    // Ni registres en bloc ni mémoire DMA pour une carte
                    // allumée ; rien d'elle ne s'écrit.
                    (_, Some(_) | None) => None,
                };
                match derived {
                    Some((handle, kept, bytes)) => {
                        give(&mut buffer, handle, kept, granted(bytes));
                    }
                    None => {
                        let _ = answer(0, status(STATUS_DEVICE));
                    }
                }
            }
        }
    }
}
