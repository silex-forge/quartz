#!/usr/bin/env python3
"""Mutants des services : le scénario QEMU doit devenir rouge quand un
pilote, le relais du disque ou ce qu'ils partagent est abîmé.

Usage : mutants-services.py   (QUARTZ_MUTANT_PREMIER=n pour reprendre au mutant n,
        QUARTZ_MUTANT_DERNIER=m pour s'arrêter après le mutant m)

Travaille sur une copie du dépôt dans `target/mutants-services/` (le dépôt
n'est jamais modifié) : la copie intacte doit passer les scénarios
`INTACT`, puis chaque mutant, appliqué seul, doit faire échouer le sien
(celui de son fichier dans `VARIANTS`, ou celui que `OTHER` lui donne ;
`SETUPS` dit le manifeste et les fonctionnalités des scénarios qui ne se
jouent pas sur la construction ordinaire). Un mutant qui passe est un
survivant : le scénario ne voit pas ce
défaut. Un mutant qui ne se construit pas est une erreur de cette liste.

Commande lourde (compilations, QEMU) : sur une machine partagée, à lancer
sous un plafond de mémoire.
"""
import os
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
COPY = ROOT / "target" / "mutants-services"
PS2 = "services/ps2/src/main.rs"
XHCI = "services/xhci/src/main.rs"
RT = "services/rt/src/lib.rs"
DEVMGR = "services/devmgr/src/main.rs"
RECALL = "services/devmgr/src/opening/recall.rs"
LOAN = "services/devmgr/src/opening/revocation.rs"
INVENTORY = "services/inventory/src/main.rs"
REGISTRY = "crates/quartz-wire/src/registry.rs"
NVME = "services/nvme/src/main.rs"
DISK = "services/disk/src/main.rs"
BLOCK = "services/rt/src/block.rs"
PARTITION = "services/partition/src/main.rs"
GPU = "services/gpu/src/main.rs"
NET = "services/net/src/main.rs"
# Le scénario qui doit voir le défaut d'un fichier.
VARIANTS = {PS2: "entrees", XHCI: "usb", RT: "livre", DEVMGR: "usb", REGISTRY: "usb", INVENTORY: "entrees",
            NVME: "disque", DISK: "disque", BLOCK: "disque", PARTITION: "partition", GPU: "gpu-repos",
            NET: "reseau-mort", RECALL: "igd-refus", LOAN: "igd-enlisement"}
# Les mutants qu'un autre scénario que celui de leur fichier doit voir.
OTHER = {
    "reprise : attendue même une fois le prêt abandonné": "igd-enlisement",
    "gestionnaire : carte filaire confiée au droit du Wi-Fi": "reseau",
    "gestionnaire : fabricant d'une fonction faux dans la liste": "entrees",
    "gestionnaire : tables ACPI jamais inscrites": "entrees",
    "gestionnaire : processeurs jamais comptés": "entrees",
    "pilote NVMe : morceaux d'une lecture recopiés au même endroit": "disque-ecrit",
    "pilote NVMe : rien n'est pris dans la fenêtre avant d'écrire": "disque-ecrit",
    "relais : pilote relancé jamais retrouvé": "disque-mort",
    "partition : octets à écrire posés une fois, avant de retrouver le pilote": "partition-mort",
    "partition : type jamais comparé": "partition-autre-type",
    "blocs : client parti jamais vu": "partition-client-mort",
    "partition : réponse perdue sans défaire la fenêtre": "partition-client-mort",
    "relais : client parti jamais cherché au repos": "partition-client-mort",
    "blocs : attente sans échéance, fenêtres tenues ou non": "partition-client-mort",
    "gestionnaire : carte d'un autre fabricant confiée au droit d'une puce": "reseau",
    "échéance d'un appel jamais posée": "gestionnaire-muet",
    "relais : échéance du pilote jamais posée": "disque-muet",
    "relais : silence redit à chaque demande": "disque-muet",
    "échéance : attente jamais mesurée": "gestionnaire-muet",
    "serveur parti dit muet": "gestionnaire-mort",
    "échéance du gestionnaire raccourcie": "gestionnaire-muet",
    "xHCI : contrôleur jamais arrêté avant de mourir": "usb-mort@iommu",
    "gestionnaire : mémoire prêtée jamais attachée": "gpu-2d@iommu",
    "gestionnaire : aucune poignée acceptée": "gpu-2d",
}
# Manifeste et fonctionnalités des scénarios qui ne se jouent pas sur la
# construction ordinaire.
SETUPS = {
    "disque-mort": ("pilotes", ["quartz-nvmed/essai-mort"]),
    "reseau": ("reseau", ["quartz-witness/reseau"]),
    "disque-ecrit": ("ecriture", ["quartz-nvmed/ecriture", "quartz-witness/ecriture"]),
    "partition": ("partition", ["quartz-nvmed/ecriture", "quartz-witness/partition"]),
    "partition-mort": ("partition", ["quartz-nvmed/ecriture", "quartz-nvmed/essai-mort",
                                     "quartz-witness/partition"]),
    "partition-autre-type": ("partition", ["quartz-nvmed/ecriture", "quartz-witness/partition"]),
    "partition-chevauche": ("partition", ["quartz-nvmed/ecriture", "quartz-witness/partition"]),
    "partition-client-mort": ("partition-victime", ["quartz-nvmed/ecriture", "quartz-nvmed/essai-lent",
                                                    "quartz-witness/partition"]),
    "gestionnaire-muet": ("pilotes", ["quartz-devmgr/essai-muet", "quartz-witness/sans-gestionnaire"]),
    "gestionnaire-mort": ("pilotes", ["quartz-devmgr/essai-mort", "quartz-witness/sans-gestionnaire"]),
    "disque-muet": ("partition", ["quartz-nvmed/ecriture", "quartz-nvmed/essai-muet",
                                  "quartz-witness/partition"]),
    "usb-mort@iommu": ("pilotes", ["quartz-xhcid/essai-mort"]),
    "gpu-repos": ("gpu", ["quartz-witness/gpu", "quartz-gpud/essai-reveils"]),
    "gpu-2d@iommu": ("gpu", ["quartz-witness/gpu"]),
    "gpu-2d": ("gpu", ["quartz-witness/gpu"]),
    "reseau-mort": ("reseau", ["quartz-witness/reseau", "quartz-netd/essai-mort"]),
    # Comme `scripts/igd.sh` les construit.
    "igd-refus": ("igd-revocation", ["quartz-inventory/essai-revocation", "quartz-devmgr/essai-refus",
                                     "quartz-igdd/essai-refus"]),
    "igd-enlisement": ("igd-revocation", ["quartz-inventory/essai-revocation",
                                          "quartz-igdd/essai-revocation",
                                          "quartz-devmgr/essai-enlisement",
                                          "quartz-igdd/essai-enlisement"]),
}
INTACT = ("entrees", "usb", "livre", "reseau", "disque", "disque-mort", "disque-ecrit", "partition",
          "partition-mort", "partition-autre-type", "partition-chevauche", "partition-client-mort",
          "gestionnaire-muet", "gestionnaire-mort", "disque-muet", "usb-mort@iommu", "gpu-repos",
          "gpu-2d@iommu", "gpu-2d", "reseau-mort", "igd-refus", "igd-enlisement")
# Borne d'un scénario qui échoue par silence, en secondes.
DEADLINE_S = "40"
# Scénarios dont l'issue verte passe elle-même par des échéances : le
# pilote muet coûte 10 s (DRIVER_TIMEOUT_NS) à chaque appel des deux
# relais, quatre fois de suite avant la dernière ligne du témoin.
# `gpu-repos` compte quatre fenêtres de 10 s après le démarrage.
DEADLINES = {"disque-muet": "90", "gpu-repos": "90", "igd-refus": "90", "igd-enlisement": "150"}

# (nom, fichier, texte d'origine, texte du mutant)
MUTANTS = [
    ("gpu : interruption jamais prise", GPU,
     "let vector = (claim.interrupt == Interrupt::MsiX)",
     "let vector = (claim.interrupt == Interrupt::MsiX && false)"),
    ("gpu : le second fil ne réveille jamais le premier", GPU,
     "            let _ = futex_wake(&SEQUENCE, 1);\n", ""),
    ("gpu : vecteur jamais acquitté", GPU,
     "            let _ = interrupt_ack(vector);\n", ""),
    ("gpu : la file relue même sur interruption", GPU,
     "        if self.interrupts {\n            count(Wake::Sleep);",
     "        if false {\n            count(Wake::Sleep);"),
    ("gpu : réveil à échéance même sur interruption", GPU,
     "        let deadline = if driver.is_some() && !interrupts {",
     "        let deadline = if driver.is_some() {"),
    ("gestionnaire : aucune poignée acceptée", DEVMGR,
     "        buffer.accept(1);\n        let Ok(message) = receive(endpoint, u64::MAX) else {",
     "        let Ok(message) = receive(endpoint, u64::MAX) else {"),
    ("gestionnaire : mémoire prêtée jamais attachée", DEVMGR,
     "    if !device.attach(functions, pin) {",
     "    if false {"),
    ("réseau : le pilote relancé meurt encore", NET,
     "            if send && !self.restarted {", "            if send {"),
    ("interruptions jamais liées au point de réception", PS2,
     'kernel(notification_bind(notification, ENDPOINT), b"binding");',
     ""),
    ("ligne du clavier jamais acquittée", PS2,
     'kernel(interrupt_ack(KEYBOARD_LINE), b"keyboard acknowledgement");',
     'kernel(interrupt_ack(MOUSE_LINE), b"keyboard acknowledgement");'),
    ("événements jamais rangés", PS2,
     "queued |= outbox.push(wire(event));",
     "queued |= false; let _ = wire(event);"),
    ("abonné jamais réveillé", PS2,
     "if queued && let Some(subscriber) = &subscriber {",
     "if false && queued && let Some(subscriber) = &subscriber {"),
    ("abonné jamais retenu", PS2,
     "*subscriber = Some(Subscriber { notification, bits });",
     "let _ = Subscriber { notification, bits };"),
    ("lecture jamais répondue", PS2,
     """            if let Some(handle) = received {
                let _ = handle_close(handle);
            }
            answer(words);""",
     """            if let Some(handle) = received {
                let _ = handle_close(handle);
            }
            let _ = (words, &answer);"""),
    ("aucune poignée acceptée", PS2,
     "buffer.accept(1);\n        let lines = match receive(ENDPOINT, deadline) {",
     "buffer.accept(0);\n        let lines = match receive(ENDPOINT, deadline) {"),
    ("dy pris pour dx", PS2,
     "dy: motion.dy,",
     "dy: motion.dx,"),
    ("ports de données et de commande échangés", PS2,
     "const DATA: u64 = 3;\nconst COMMAND: u64 = 4;",
     "const DATA: u64 = 4;\nconst COMMAND: u64 = 3;"),
    ("relâchement pris pour un appui", PS2,
     "transition: key.transition,",
     "transition: quartz_ps2::keyboard::Transition::Pressed,"),
    ("xHCI : interruption jamais acquittée", XHCI,
     'kernel(interrupt_ack(irq), b"interrupt acknowledgement");',
     "let _ = irq;"),
    ("gestionnaire : MSI-X jamais validée", DEVMGR,
     "config.write(offset, (control | 1 << 31) & !(1 << 30));",
     "let _ = control;"),
    # Le micrologiciel de la machine virtuelle laisse la maîtrise du bus
    # validée : ne pas la poser ne se voit pas, la retirer si.
    ("gestionnaire : maîtrise du bus coupée", DEVMGR,
     "config.write(0x04, command | 0x406);",
     "config.write(0x04, (command | 0x402) & !0x4);"),
    ("xHCI : molette non retournée", XHCI,
     "wheel: packet.wheel.saturating_neg(),",
     "wheel: packet.wheel,"),
    ("xHCI : événements jamais rangés", XHCI,
     "queued |= shared.borrow_mut().outbox.push(event);",
     "let _ = event;"),
    ("xHCI : abonné jamais réveillé", XHCI,
     "        if queued {\n            state.wake();",
     "        if false {\n            state.wake();"),
    ("xHCI : présence jamais annoncée", XHCI,
     "queued |= state.outbox.set_presence(presence);",
     "let _ = (presence, &mut state);"),
    ("xHCI : relâchement pris pour un appui", XHCI,
     "transition: if key.pressed {",
     "transition: if key.pressed || key.usage != 0 {"),
    ("xHCI : pages DMA d'un autre contrôleur", XHCI,
     "let page = if page < PAGES { page as u64 } else { 0 };",
     "let page = if page < PAGES { (page as u64) ^ 1 } else { 0 };"),
    ("xHCI : « rien » annoncé avant la première passe", XHCI,
     "let outbox = Outbox::new();",
     "let mut outbox = Outbox::new();\n    outbox.set_presence(Presence::NONE);"),
    ("gestionnaire : fonction confiée à qui ne la tient pas", REGISTRY,
     """            let mine = entry.ready
                && entry.owner == right.label()
                && right.admits(&self.chips, &entry.function);""",
     "            let mine = entry.ready;"),
    ("gestionnaire : registres d'une autre plage", DEVMGR,
     "registers: (bar.address / PAGE, pages),",
     "registers: (bar.address / PAGE + 16, pages),"),
    ("gestionnaire : interruption jamais confiée", DEVMGR,
     "device.interrupt.take().map(|irq| (irq, Rights::RECEIVE, 0))",
     "device.interrupt.take().map(|irq| (irq, Rights::RECEIVE, 0)).filter(|_| false)"),
    ("gestionnaire : classe hors du droit confiée", REGISTRY,
     "        if right.class() != Some(class) {\n",
     "        if false {\n"),
    ("gestionnaire : carte filaire confiée au droit du Wi-Fi", REGISTRY,
     "        if right.class() != Some(class) {\n",
     "        if right.class().map(|own| own >> 16) != Some(class >> 16) {\n"),
    ("gestionnaire : carte d'un autre fabricant confiée au droit d'une puce", REGISTRY,
     "function.class == class && chips.allows(label, function.vendor, function.device)",
     "function.class == class"),
    ("gestionnaire : table des puces jamais lue", DEVMGR,
     "            registry.restrict(table);\n",
     "            let _ = &table;\n"),
    ("xHCI : contrôleur jamais arrêté avant de mourir", XHCI,
     "            halt_all(&mut units);\n",
     ""),
    ("échéance d'un appel jamais posée", RT,
     "        let Some(timeout) = timeout else {\n",
     "        let Some(timeout) = timeout.filter(|_| false) else {\n"),
    ("relais : échéance du pilote jamais posée", BLOCK,
     """            buffer,
            timeout: Some(DRIVER_TIMEOUT_NS),
        };
        let (who, said) = (self.who, &mut self.silence_said);""",
     """            buffer,
            timeout: None,
        };
        let (who, said) = (self.who, &mut self.silence_said);"""),
    ("relais : silence redit à chaque demande", BLOCK,
     "                && !*said\n",
     ""),
    ("échéance : attente jamais mesurée", RT,
     "        self.waited_ms = clock_now(0).map_or(0, |now| now.saturating_sub(started) / 1_000_000);\n",
     "        let _ = started;\n"),
    ("échéance du gestionnaire raccourcie", RT,
     "pub const REGISTRY_TIMEOUT_NS: u64 = 5_000_000_000;",
     "pub const REGISTRY_TIMEOUT_NS: u64 = 2_000_000_000;"),
    ("serveur parti dit muet", RT,
     "    if error == Error::TimedOut {\n",
     "    if true {\n"),
    ("gestionnaire : liste du matériel lue par un pilote", REGISTRY,
     "                if right != Right::List {\n",
     "                if false {\n"),
    ("gestionnaire : fabricant d'une fonction faux dans la liste", DEVMGR,
     "vendor: found.header.vendor,",
     "vendor: found.header.device,"),
    ("gestionnaire : tables ACPI jamais inscrites", DEVMGR,
     "let _ = registry.table(table.signature);",
     "let _ = table.signature;"),
    ("gestionnaire : processeurs jamais comptés", DEVMGR,
     "let _ = registry.processors(count);",
     "let _ = count;"),
    ("inventaire : fonctions PCI jamais rangées", INVENTORY,
     "Ok(Some(found)) => function(catalog, found),",
     "Ok(Some(_)) => {}"),
    ("xHCI : périphériques branchés jamais retenus", XHCI,
     "listed |= unit.roster.apply(what);",
     "let _ = unit.roster.apply(what);"),
    ("xHCI : liste des périphériques jamais vidée", XHCI,
     "    catalog.clear();\n    for unit in units.iter().flatten() {",
     "    for unit in units.iter().flatten() {"),
    ("xHCI : inventaire jamais servi", XHCI,
     "if call.label == inventory::LABEL {",
     "if false {"),
    ("inventaire : mémoire distribuée dite pour la mémoire vive", INVENTORY,
     'catalog.push(Section::Memory, b"total", mib(memory.ram).bytes());',
     'catalog.push(Section::Memory, b"total", mib(memory.usable / 4).bytes());'),
    ("journal de service jamais ouvert", RT,
     "LOG.store(u64::from(log), Ordering::Relaxed);",
     "let _ = log;"),
    ("journal de service : ligne jamais écrite", RT,
     "journal.feed(text, &mut |line| {\n        let _ = log_write(log, line);",
     "journal.feed(text, &mut |line| {\n        let _ = (log, line);"),
    ("journal de service : ligne en cours oubliée entre deux morceaux", RT,
     "PENDING_LEN.store(rest.len(), Ordering::Relaxed);",
     "PENDING_LEN.store(0, Ordering::Relaxed);"),
    ("pilote NVMe qui se dit inscriptible sans être construit pour écrire", NVME,
     'const WRITABLE: bool = cfg!(feature = "ecriture");',
     "const WRITABLE: bool = true;"),
    ("pilote NVMe : ligne du disque rangée dans une autre section de l'inventaire", NVME,
     "Section::Storage,", "Section::Usb,"),
    ("pilote NVMe : morceaux d'une lecture recopiés au même endroit", NVME,
     "                window,\n                piece.at,\n                piece.bytes,",
     "                window,\n                0,\n                piece.bytes,"),
    ("pilote NVMe : rien n'est pris dans la fenêtre avant d'écrire", NVME,
     "                &self.hardware.memory,\n                DATA_AT,\n                piece.bytes,",
     "                &self.hardware.memory,\n                DATA_AT,\n                0,"),
    ("relais ouvert en écriture", DISK,
     "*server = Some((Server::new(geometry, false), geometry));",
     "*server = Some((Server::new(geometry, true), geometry));"),
    ("relais : morceaux recopiés au début de la fenêtre du client", DISK,
     "copy(&self.upstream.own, 0, window, piece.at, piece.bytes);",
     "copy(&self.upstream.own, 0, window, 0, piece.bytes);"),
    ("relais qui lit toujours le premier bloc", DISK,
     "|client, link, _| client.read(link, lba, u64::from(blocks), 0).map(|_| ()),",
     "|client, link, _| client.read(link, 0, u64::from(blocks), 0).map(|_| ()),"),
    ("relais : inventaire du disque jamais transmis", DISK,
     ".map_or(empty, |answer| answer.words)",
     ".map_or(empty, |_| empty)"),
    ("relais : pilote relancé jamais retrouvé", DISK,
     "if upstream.connect(buffer) != Some(geometry) {",
     "if true {"),
    ("partition : adresse du client envoyée telle quelle au pilote", PARTITION,
     "client.write(link, lba, blocks, 0).map(|_| ())",
     "client.write(link, piece.lba, blocks, 0).map(|_| ())"),
    ("partition : lecture à l'adresse du client", PARTITION,
     "client.read(link, lba, blocks, 0)?;",
     "client.read(link, piece.lba, blocks, 0)?;"),
    ("partition : morceaux pris au début de la fenêtre du client", PARTITION,
     "copy(window, piece.at, own, 0, piece.bytes);",
     "copy(window, 0, own, 0, piece.bytes);"),
    ("partition : octets à écrire posés une fois, avant de retrouver le pilote", PARTITION,
     """            let sent = self.pass(|client, link, own| {
                if write {
                    // Retrouver le pilote relit la table dans la fenêtre
                    // du relais : les octets à écrire y sont posés à
                    // chaque envoi.
                    copy(window, piece.at, own, 0, piece.bytes);
""",
     """            if write {
                copy(window, piece.at, &self.upstream.own, 0, piece.bytes);
            }
            let sent = self.pass(|client, link, own| {
                let _ = own;
                if write {
"""),
    ("partition : type jamais comparé", PARTITION,
     ".find(KIND, UNIQUE)",
     ".find(Guid::from_fields(0x0FC6_3DAF, 0x8483, 0x4772, [0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4]), UNIQUE)"),
    ("blocs : client parti jamais vu", BLOCK,
     "Err(_) => true,",
     "Err(_) => false,"),
    ("partition : réponse perdue sans défaire la fenêtre", PARTITION,
     "if reply(message_info(0, 0, block::LABEL, false), words).is_err() {",
     "if reply(message_info(0, 0, block::LABEL, false), words).is_err() && false {"),
    ("relais : client parti jamais cherché au repos", DISK,
     """                if let Some((server, _)) = &mut server {
                    windows.sweep(server, b"disk");
                }
                continue;""",
     """                continue;"""),
    ("blocs : attente sans échéance, fenêtres tenues ou non", BLOCK,
     "clock_now(0).map_or(u64::MAX, |now| now.saturating_add(SWEEP_NS))",
     "u64::MAX"),
    ("blocs : morceaux tous lus au premier bloc", BLOCK,
     "lba: span.lba.saturating_add(u64::from(done)),",
     "lba: span.lba,"),
    ("blocs : décalage dans la fenêtre ignoré", BLOCK,
     "at: u64::from(span.offset).saturating_add(u64::from(done).saturating_mul(block)),",
     "at: u64::from(done).saturating_mul(block),"),
    ("reprise : le refus du noyau pris pour une reprise faite", RECALL,
     "            Err(_) => REFUSED,", "            Err(_) => DONE,"),
    # Après l'abandon d'un prêt (0.50.0).
    ("reprise : attendue même une fois le prêt abandonné", RECALL,
     "let end = if linger {", "let end = if true {"),
    ("prêt : la mémoire due se reprête par la porte d'origine", LOAN,
     "    if let Some(lent) = screen {", "    if let Some(lent) = screen.as_mut().filter(|_| false) {"),
]


def copy() -> None:
    """Copie neuve des sources ; le clone de Basalte est partagé."""
    for name in ["crates", "services", "scripts"]:
        shutil.rmtree(COPY / name, ignore_errors=True)
        # Copiés sans leur date : une source rendue après le dernier mutant
        # garderait sinon une date plus ancienne que le binaire du mutant,
        # et Cargo ne reconstruirait pas.
        shutil.copytree(ROOT / name, COPY / name, ignore=shutil.ignore_patterns("target"),
                        copy_function=shutil.copy)
    for name in ["Cargo.toml", "Cargo.lock", "basalte.rev", "rust-toolchain.toml", "clippy.toml"]:
        shutil.copyfile(ROOT / name, COPY / name)
    link = COPY / "target" / "basalte"
    link.parent.mkdir(parents=True, exist_ok=True)
    if not link.is_symlink():
        link.symlink_to(ROOT / "target" / "basalte")


def scenario(log: pathlib.Path, variant: str) -> bool | None:
    """Construit la copie et joue le scénario ; vrai s'il passe, `None` si
    la copie ne se construit pas."""
    # Sur des cœurs lents, `QUARTZ_DELAI_FACTEUR` (2 à 2,5 GHz) allonge la
    # borne : un défaut s'y voit à une ligne attendue et jamais vue, pas à
    # une lenteur de l'hôte.
    factor = float(os.environ.get("QUARTZ_DELAI_FACTEUR", "1"))
    deadline = str(round(int(DEADLINES.get(variant, DEADLINE_S)) * factor))
    environment = dict(os.environ, QUARTZ_ESSAI_DELAI=deadline)
    manifest, features = SETUPS.get(variant, ("pilotes", []))
    # `<variante>@iommu` : jouée avec l'IOMMU de QEMU.
    variant, iommu = variant.removesuffix("@iommu"), variant.endswith("@iommu")
    if iommu:
        environment["QUARTZ_IOMMU"] = "1"
    with open(log, "wb") as out:
        built = subprocess.run(["scripts/services.sh", manifest, *features], cwd=COPY,
                               stdout=out, stderr=subprocess.STDOUT, check=False)
        if built.returncode != 0:
            return None
        played = subprocess.run(
            [sys.executable, "-I", "scripts/essai-pilotes.py",
             f"target/essai/{manifest}/esp-livre" if variant == "livre"
             else f"target/essai/{manifest}/esp",
             f"target/essai/{manifest}/travail", variant],
            cwd=COPY, stdout=out, stderr=subprocess.STDOUT, env=environment, check=False)
    return played.returncode == 0


def main() -> int:
    # Toute la liste est vérifiée avant la première construction.
    for rank, (name, path, original, _) in enumerate(MUTANTS, 1):
        found = (ROOT / path).read_text().count(original)
        if found != 1:
            print(f"mutant {rank} ({name}) : texte d'origine trouvé {found} fois")
            return 1
    first = int(os.environ.get("QUARTZ_MUTANT_PREMIER", "1"))
    last = int(os.environ.get("QUARTZ_MUTANT_DERNIER", str(len(MUTANTS))))
    COPY.mkdir(parents=True, exist_ok=True)
    copy()
    # Une partie de la liste : ses seuls scénarios.
    needed = {OTHER.get(name, VARIANTS[path]) for name, path, *_ in MUTANTS[first - 1:last]}
    whole = (first, last) == (1, len(MUTANTS))
    for variant in (variant for variant in INTACT if whole or variant in needed):
        if not scenario(COPY / f"intact-{variant}.log", variant):
            print(f"la copie intacte ne passe pas : {COPY / f'intact-{variant}.log'}")
            return 1
    print("copie intacte : scénarios verts", flush=True)
    survivors = 0
    for rank, (name, path, original, mutated) in enumerate(MUTANTS, 1):
        if rank < first or rank > last:
            continue
        source = (ROOT / path).read_text()
        (COPY / path).write_text(source.replace(original, mutated))
        passed = scenario(COPY / f"mutant-{rank}.log", OTHER.get(name, VARIANTS[path]))
        (COPY / path).write_text(source)
        # Un mutant qui ne se construit pas n'en est pas un : compté en défaut.
        survivors += passed is not False
        verdict = {False: "tué", True: "SURVIVANT", None: "NE SE CONSTRUIT PAS"}[passed]
        print(f"mutant {rank:2} {verdict:9} {name}", flush=True)
    played = min(last, len(MUTANTS)) - first + 1
    print(f"{played - survivors} mutants tués sur {played} joués ({len(MUTANTS)} dans la liste)")
    return 1 if survivors else 0


if __name__ == "__main__":
    sys.exit(main())
