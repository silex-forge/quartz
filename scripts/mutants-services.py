#!/usr/bin/env python3
"""Mutants des services : le scénario QEMU doit devenir rouge quand un
pilote, le relais du disque ou ce qu'ils partagent est abîmé.

Usage : mutants-services.py   (QUARTZ_MUTANT_PREMIER=n pour reprendre au mutant n)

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
INVENTORY = "services/inventory/src/main.rs"
REGISTRY = "crates/quartz-wire/src/registry.rs"
NVME = "services/nvme/src/main.rs"
DISK = "services/disk/src/main.rs"
BLOCK = "services/rt/src/block.rs"
# Le scénario qui doit voir le défaut d'un fichier.
VARIANTS = {PS2: "entrees", XHCI: "usb", RT: "livre", DEVMGR: "usb", REGISTRY: "usb", INVENTORY: "entrees",
            NVME: "disque", DISK: "disque", BLOCK: "disque"}
# Les mutants qu'un autre scénario que celui de leur fichier doit voir.
OTHER = {
    "pilote NVMe : morceaux d'une lecture recopiés au même endroit": "disque-ecrit",
    "pilote NVMe : rien n'est pris dans la fenêtre avant d'écrire": "disque-ecrit",
    "relais : pilote relancé jamais retrouvé": "disque-mort",
}
# Manifeste et fonctionnalités des scénarios qui ne se jouent pas sur la
# construction ordinaire.
SETUPS = {
    "disque-mort": ("pilotes", ["quartz-nvmed/essai-mort"]),
    "disque-ecrit": ("ecriture", ["quartz-nvmed/ecriture", "quartz-witness/ecriture"]),
}
INTACT = ("entrees", "usb", "livre", "disque", "disque-mort", "disque-ecrit")
# Borne d'un scénario qui échoue par silence, en secondes.
DEADLINE_S = "40"

# (nom, fichier, texte d'origine, texte du mutant)
MUTANTS = [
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
     "let mine = entry.owner == Some(mask) && entry.ready;",
     "let mine = entry.ready;"),
    ("gestionnaire : registres d'une autre plage", DEVMGR,
     "registers: (bar.address / PAGE, pages),",
     "registers: (bar.address / PAGE + 16, pages),"),
    ("gestionnaire : interruption jamais confiée", DEVMGR,
     "device.interrupt.take().map(|irq| (irq, Rights::RECEIVE, 0))",
     "device.interrupt.take().map(|irq| (irq, Rights::RECEIVE, 0)).filter(|_| false)"),
    ("gestionnaire : classe hors du masque confiée", REGISTRY,
     "if base >= 32 || mask & 1 << base == 0 {",
     "if base >= 32 {"),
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
     "let _ = log_write(log, line);",
     "let _ = (log, line);"),
    ("journal de service : ligne en cours oubliée entre deux morceaux", RT,
     "PENDING_LEN.store(rest.len(), Ordering::Relaxed);",
     "PENDING_LEN.store(0, Ordering::Relaxed);"),
    ("pilote NVMe qui se dit inscriptible sans être construit pour écrire", NVME,
     'const WRITABLE: bool = cfg!(feature = "ecriture");',
     "const WRITABLE: bool = true;"),
    ("pilote NVMe : ligne du disque rangée dans une autre section de l'inventaire", NVME,
     "Section::Storage,", "Section::Usb,"),
    ("pilote NVMe : morceaux d'une lecture recopiés au même endroit", NVME,
     "copy(&memory, DATA_AT, window, piece.at, piece.bytes);",
     "copy(&memory, DATA_AT, window, 0, piece.bytes);"),
    ("pilote NVMe : rien n'est pris dans la fenêtre avant d'écrire", NVME,
     "copy(window, piece.at, &memory, DATA_AT, piece.bytes);",
     "let _ = window;"),
    ("relais ouvert en écriture", DISK,
     "*server = Some((Server::new(geometry, false), geometry));",
     "*server = Some((Server::new(geometry, true), geometry));"),
    ("relais : morceaux recopiés au début de la fenêtre du client", DISK,
     "copy(&self.upstream.own, 0, window, piece.at, piece.bytes);",
     "copy(&self.upstream.own, 0, window, 0, piece.bytes);"),
    ("relais qui lit toujours le premier bloc", DISK,
     "match client.read(&mut link, lba, u64::from(blocks), 0) {",
     "match client.read(&mut link, 0, u64::from(blocks), 0) {"),
    ("relais : inventaire du disque jamais transmis", DISK,
     ".map_or(empty, |answer| answer.words)",
     ".map_or(empty, |_| empty)"),
    ("relais : pilote relancé jamais retrouvé", DISK,
     "if self.upstream.connect(self.buffer) != Some(self.geometry) {",
     "if true {"),
    ("blocs : morceaux tous lus au premier bloc", BLOCK,
     "lba: span.lba.saturating_add(u64::from(done)),",
     "lba: span.lba,"),
    ("blocs : décalage dans la fenêtre ignoré", BLOCK,
     "at: u64::from(span.offset).saturating_add(u64::from(done).saturating_mul(block)),",
     "at: u64::from(done).saturating_mul(block),"),
]


def copy() -> None:
    """Copie neuve des sources ; le clone de Basalte est partagé."""
    for name in ["crates", "services", "scripts"]:
        shutil.rmtree(COPY / name, ignore_errors=True)
        shutil.copytree(ROOT / name, COPY / name, ignore=shutil.ignore_patterns("target"))
    for name in ["Cargo.toml", "Cargo.lock", "basalte.rev", "rust-toolchain.toml", "clippy.toml"]:
        shutil.copyfile(ROOT / name, COPY / name)
    link = COPY / "target" / "basalte"
    link.parent.mkdir(parents=True, exist_ok=True)
    if not link.is_symlink():
        link.symlink_to(ROOT / "target" / "basalte")


def scenario(log: pathlib.Path, variant: str) -> bool | None:
    """Construit la copie et joue le scénario ; vrai s'il passe, `None` si
    la copie ne se construit pas."""
    environment = dict(os.environ, QUARTZ_ESSAI_DELAI=DEADLINE_S)
    with open(log, "wb") as out:
        manifest, features = SETUPS.get(variant, ("pilotes", []))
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
    COPY.mkdir(parents=True, exist_ok=True)
    copy()
    for variant in INTACT:
        if not scenario(COPY / f"intact-{variant}.log", variant):
            print(f"la copie intacte ne passe pas : {COPY / f'intact-{variant}.log'}")
            return 1
    print("copie intacte : scénarios verts", flush=True)
    survivors = 0
    for rank, (name, path, original, mutated) in enumerate(MUTANTS, 1):
        if rank < first:
            continue
        source = (ROOT / path).read_text()
        (COPY / path).write_text(source.replace(original, mutated))
        passed = scenario(COPY / f"mutant-{rank}.log", OTHER.get(name, VARIANTS[path]))
        (COPY / path).write_text(source)
        # Un mutant qui ne se construit pas n'en est pas un : compté en défaut.
        survivors += passed is not False
        verdict = {False: "tué", True: "SURVIVANT", None: "NE SE CONSTRUIT PAS"}[passed]
        print(f"mutant {rank:2} {verdict:9} {name}", flush=True)
    played = len(MUTANTS) - first + 1
    print(f"{played - survivors} mutants tués sur {played} joués ({len(MUTANTS)} dans la liste)")
    return 1 if survivors else 0


if __name__ == "__main__":
    sys.exit(main())
