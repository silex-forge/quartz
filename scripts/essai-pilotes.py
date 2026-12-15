#!/usr/bin/env python3
"""Scénario QEMU des pilotes de Quartz : sur Basalte, le pilote PS/2 et le
pilote de l'écran servent un client, le témoin, qui tient la place du
compositeur.

Usage : essai-pilotes.py <partition de démarrage> <dossier de travail>
        [mort|ecran|sans-controleur|usb|usb-msi|usb-scrute|usb-mort|livre]

La partition vient de `scripts/services.sh pilotes` (avec
`quartz-ps2d/essai-mort` pour la variante `mort`). Le témoin écrit dans le
journal du noyau, relu ici sur le port série, chaque événement reçu.

Ce que cela prouve : sur l'i8042 de QEMU, le pilote PS/2 prend ses ports et
ses deux lignes à Basalte, et un autre processus, abonné par message,
reçoit la touche, le mouvement, le bouton et la molette envoyés. Variante
`mort` : le pilote PS/2 meurt sur la touche F12, son superviseur le
relance, et le témoin, qui lit aussi sans réveil, se réabonne seul et
reçoit de nouveau. Variante `ecran` : le pilote de l'écran confie le tampon
cédé par le noyau au témoin, qui y peint quatre quarts retrouvés sur une
capture de l'écran. Variantes `usb`, `usb-msi`, `usb-scrute` : un contrôleur
xHCI (`qemu-xhci`), un clavier et une souris USB ; le pilote xHCI trouve le
contrôleur par l'ECAM, prend son interruption (MSI-X, MSI, ou aucune : il
le relit alors à échéance), et le témoin reçoit par sa seconde source les
mêmes événements ; la souris est débranchée puis rebranchée. Variante
`usb-mort` (partition construite avec `quartz-xhcid/essai-mort`) : le
pilote xHCI meurt sur F12, il est relancé, le témoin se réabonne.

La variante `ecran` échoue sur Basalte 0.7.6 : le noyau donne le tampon
d'écran sans le droit `TRANSFER`, aucun message ne peut l'emporter
(exigence QB-15). Le pilote le dit au journal.

Ce que cela ne prouve pas : un contrôleur réel, un clavier qui répond
autrement que celui de QEMU, un contrôleur xHCI réel, un concentrateur
USB, ni le refus d'un second client de l'écran
(prouvé sur l'hôte seulement).

Commande lourde (QEMU) : sur une machine partagée, à lancer sous un plafond
de mémoire.
"""
import hashlib
import json
import os
import pathlib
import re
import shutil
import socket
import subprocess
import sys
import time

OVMF = [
    ("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd"),
    ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
    ("/usr/share/edk2/ovmf/OVMF_CODE.fd", "/usr/share/edk2/ovmf/OVMF_VARS.fd"),
]
# Borne de tout le scénario, en secondes (QUARTZ_ESSAI_DELAI pour la changer).
DEADLINE_S = int(os.environ.get("QUARTZ_ESSAI_DELAI", "90"))
# Borne du journal relu : un service qui écrirait sans fin n'emplit rien.
LOG_MAX = 1 << 20


def firmware() -> tuple[str, str]:
    code, variables = os.environ.get("QUARTZ_OVMF_CODE"), os.environ.get("QUARTZ_OVMF_VARS")
    if code and variables:
        return code, variables
    for code, variables in OVMF:
        if os.path.isfile(code) and os.path.isfile(variables):
            return code, variables
    raise SystemExit("OVMF introuvable (QUARTZ_OVMF_CODE, QUARTZ_OVMF_VARS)")


class Machine:
    def __init__(self, esp: pathlib.Path, work: pathlib.Path, machine: str = "q35",
                 devices: tuple[str, ...] = (), drives: tuple[str, ...] = ()):
        code, variables = firmware()
        work.mkdir(parents=True, exist_ok=True)
        self.serial = work / "serie.log"
        self.serial.write_bytes(b"")
        own_variables = work / "ovmf-vars.fd"
        shutil.copyfile(variables, own_variables)
        self.sock_path = work / "qmp.sock"
        if self.sock_path.exists():
            self.sock_path.unlink()
        kvm = os.access("/dev/kvm", os.R_OK | os.W_OK) and not os.environ.get("QUARTZ_NO_KVM")
        cpu = ["-cpu", "host,la57=off", "-accel", "kvm"] if kvm else ["-cpu", "max,la57=off"]
        if kvm:
            # Sous KVM, la puce d'interruptions du noyau hôte ne réveille
            # parfois pas un processeur virtuel endormi à l'échéance de sa
            # minuterie : la machine reste figée. Mesuré, corrigé ainsi.
            machine += ",kernel-irqchip=split"
        self.qemu = subprocess.Popen([
            "qemu-system-x86_64", "-machine", machine, *cpu, "-m", "256M",
            "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,file={own_variables}",
            "-drive", f"format=raw,file=fat:rw:{esp}",
            "-serial", f"file:{self.serial}",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-no-reboot", "-display", "none",
            "-netdev", "user,id=net0,restrict=on", "-device", "e1000e,netdev=net0,romfile=",
            "-qmp", f"unix:{self.sock_path},server=on,wait=off",
            *(part for drive in drives for part in ("-drive", drive)),
            *(part for device in devices for part in ("-device", device)),
        ])
        for _ in range(100):
            if self.sock_path.exists():
                break
            time.sleep(0.1)
        qmp = socket.socket(socket.AF_UNIX)
        qmp.connect(str(self.sock_path))
        self.stream = qmp.makefile("rw")
        self.stream.readline()  # bannière
        self.command("qmp_capabilities")
        self.end = time.monotonic() + DEADLINE_S
        # Lignes qui arrêtent l'attente : rien de bon ne viendra après.
        self.refused = ["FAILED", "panic"]

    def command(self, name: str, **arguments) -> dict:
        self.stream.write(json.dumps({"execute": name, "arguments": arguments}) + "\n")
        self.stream.flush()
        while True:
            answer = json.loads(self.stream.readline())
            if "error" in answer:
                raise SystemExit(f"{name} : {answer['error']['desc']}")
            if "return" in answer:
                return answer

    def log(self) -> str:
        with open(self.serial, "rb") as file:
            return file.read(LOG_MAX).decode("utf-8", "replace")

    def expect(self, pattern: str, start: int = 0) -> re.Match:
        """Attend une ligne du journal après `start` ; rend ce qui l'a trouvée."""
        # Le noyau finit ses lignes par un retour chariot et un saut.
        expression = re.compile(pattern.replace("$", r"\r?$"), re.M)
        while time.monotonic() < self.end:
            found = expression.search(self.log(), start)
            if found:
                return found
            if self.qemu.poll() is not None:
                break
            if any(refused in self.log() for refused in self.refused):
                break
            time.sleep(0.05)
        raise SystemExit(f"attendu et jamais vu : {pattern}\n--- journal\n{self.log()[-3000:]}")

    def mark(self) -> int:
        return len(self.log())

    def events(self, *events: dict) -> None:
        self.command("input-send-event", events=list(events))

    def screen(self, path: pathlib.Path) -> tuple[int, int, bytes]:
        """Capture de l'écran : largeur, hauteur, pixels RVB."""
        self.command("screendump", filename=str(path))
        data = path.read_bytes()
        magic, size, depth, pixels = data.split(b"\n", 3)
        if magic != b"P6" or depth != b"255":
            raise SystemExit(f"capture illisible : {magic!r} {depth!r}")
        width, height = (int(part) for part in size.split())
        return width, height, pixels

    def close(self) -> None:
        self.qemu.kill()
        self.qemu.wait()


def key(code: str, down: bool) -> dict:
    return {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": code}}}


def button(name: str, down: bool) -> dict:
    return {"type": "btn", "data": {"down": down, "button": name}}


def move(axis: str, value: int) -> dict:
    return {"type": "rel", "data": {"axis": axis, "value": value}}


QUARTERS = {
    "haut gauche": ((1, 1), (255, 0, 0)),
    "haut droite": ((3, 1), (0, 255, 0)),
    "bas gauche": ((1, 3), (0, 0, 255)),
    "bas droite": ((3, 3), (255, 255, 255)),
}


def check_screen(machine: Machine, work: pathlib.Path) -> str:
    """L'écran montre les quatre quarts peints par le témoin."""
    found = machine.expect(r"^fb: screen (\d+)x(\d+) ready$")
    size = (int(found[1]), int(found[2]))
    machine.expect(rf"^witness: screen {size[0]}x{size[1]} painted$")
    machine.expect(r"^witness: screen granted again to its holder$")
    width, height, pixels = machine.screen(work / "ecran.ppm")
    if (width, height) != size:
        raise SystemExit(f"capture de {width}x{height}, écran annoncé de {size[0]}x{size[1]}")
    for name, ((column, row), colour) in QUARTERS.items():
        at = (row * height // 4 * width + column * width // 4) * 3
        seen = tuple(pixels[at:at + 3])
        if seen != colour:
            raise SystemExit(f"quart {name} : {seen}, attendu {colour}")
    return f"{width}x{height}"


def press(machine: Machine, code: str, usage: str, release: bool = True,
          source: str = "") -> None:
    start = machine.mark()
    machine.events(key(code, True))
    machine.expect(rf"^witness: {source}key {usage} pressed$", start)
    if release:
        start = machine.mark()
        machine.events(key(code, False))
        machine.expect(rf"^witness: {source}key {usage} released$", start)


def check_input(machine: Machine, source: str = "") -> None:
    """Le témoin reçoit ce que le moniteur de QEMU envoie, par la source
    nommée (« usb » ou, sans nom, le pilote PS/2)."""
    # Clavier : A (usage 04), puis Maj gauche tenue (e1) pendant Z (1d),
    # puis une touche à préfixe E0, flèche droite (4f).
    press(machine, "a", "04", source=source)
    press(machine, "shift", "e1", release=False, source=source)
    press(machine, "z", "1d", source=source)
    press(machine, "right", "4f", source=source)
    start = machine.mark()
    machine.events(key("shift", False))
    machine.expect(rf"^witness: {source}key e1 released$", start)

    # Souris : vers la droite et vers le bas (le protocole compte vers
    # le haut : dy négatif), bouton gauche, molette d'un cran vers l'avant
    # (le protocole compte vers l'utilisateur : -1).
    start = machine.mark()
    machine.events(move("x", 7), move("y", 5))
    found = machine.expect(
        rf"^witness: {source}pointer dx \+(\d+) dy -(\d+) wheel \+0 buttons 00$", start)
    if (int(found[1]), int(found[2])) != (7, 5):
        raise SystemExit(f"mouvement rendu : {found[0]}")
    start = machine.mark()
    machine.events(button("left", True))
    machine.expect(rf"^witness: {source}pointer dx \+0 dy \+0 wheel \+0 buttons 01$", start)
    start = machine.mark()
    machine.events(button("left", False))
    machine.expect(rf"^witness: {source}pointer dx \+0 dy \+0 wheel \+0 buttons 00$", start)
    start = machine.mark()
    machine.events(button("wheel-up", True), button("wheel-up", False))
    machine.expect(rf"^witness: {source}pointer dx \+0 dy \+0 wheel -1 buttons 00$", start)


def check_death(machine: Machine) -> None:
    """Le pilote PS/2 meurt sur F12 ; relancé, il sert de nouveau le témoin."""
    machine.refused = ["witness: FAILED", "fb: FAILED", "panic"]
    start = machine.mark()
    machine.events(key("f12", True))
    machine.expect(r"^ps2: FAILED killed by the scenario$", start)
    machine.events(key("f12", False))
    machine.expect(r"^ps2: keyboard ready \(set 2\)$", start)
    machine.expect(r"^ps2: mouse ready \(wheel(, 5 buttons)?\)$", start)
    # Le témoin n'a reçu aucun réveil du nouveau pilote : c'est sa lecture
    # à échéance qui le réabonne.
    machine.expect(r"^witness: state lost$", start)
    press(machine, "a", "04")
    if "witness: key 45" in machine.log():
        raise SystemExit("la touche qui tue le pilote a été livrée")


def check_absent(esp: pathlib.Path, work: pathlib.Path) -> int:
    """Machine sans contrôleur i8042 : le pilote reste en vie et le dit par
    le protocole."""
    machine = Machine(esp, work, "q35,i8042=off")
    try:
        machine.expect(r"^ps2: no controller \(.*\), serving no device$")
        machine.expect(r"^witness: state lost$")
        machine.expect(r"^witness: present nothing$")
        time.sleep(1.0)
        log = machine.log()
        for line in ("FAILED", "restarting", "panic"):
            if line in log:
                raise SystemExit(f"« {line} » dans le journal\n{log[-3000:]}")
        print("essai-pilotes (sans-controleur) : pilote PS/2 en vie sans contrôleur, "
              "« rien de présent » reçu par le témoin")
        for line in log.splitlines():
            if line.startswith(("ps2: ", "witness: ", "init: ")):
                print("  " + line)
        return 0
    finally:
        machine.close()


def check_delivered(esp: pathlib.Path, work: pathlib.Path) -> int:
    """Noyau livré, sans appel de développement (partition `esp-livre` de
    `scripts/services.sh`) : les pilotes écrivent par leur capacité `log`,
    le noyau signe chaque ligne du nom de la section du manifeste. Le
    témoin, qui n'a que l'appel de développement, doit rester muet : c'est
    la preuve que ce noyau le refuse et que les lignes lues viennent du
    journal de service. La machine n'a pas de contrôleur i8042 : la ligne
    du pilote PS/2 est alors écrite en trois morceaux, que le journal doit
    assembler."""
    machine = Machine(esp, work, "q35,i8042=off",
                      devices=("qemu-xhci,id=xhci", "usb-kbd,bus=xhci.0,id=clavier"))
    try:
        machine.expect(r"^ps2: no controller \(.*\), serving no device$")
        machine.expect(r"^fb: screen \d+x\d+ ready$")
        machine.expect(r"^inventory: \d+ lines, \d+ PCI functions$")
        machine.expect(r"^xhci: controller at [0-9a-f]{2}:[0-9a-f]{2}\.\d, \d+ ports, msi-x$")
        machine.expect(r"^xhci: port \d+: keyboard$")
        time.sleep(1.0)
        log = machine.log()
        if "witness: " in log:
            raise SystemExit("le témoin écrit : ce noyau n'est pas un noyau livré\n" + log[-3000:])
        for line in ("FAILED", "restarting", "panic", "lines dropped", "ps2: ps2: "):
            if line in log:
                raise SystemExit(f"« {line} » dans le journal\n{log[-3000:]}")
        print("essai-pilotes (livre) : noyau livré, lignes des quatre pilotes écrites par "
              "leur journal de service, témoin muet")
        for line in log.splitlines():
            if line.startswith(("ps2: ", "fb: ", "inventory: ", "xhci: ", "init: ")):
                print("  " + line)
        return 0
    finally:
        machine.close()


USB_VARIANTS = {
    # Variante : propriétés du contrôleur, interruption attendue.
    "usb": ("", "msi-x"),
    "usb-msi": (",msi=on,msix=off", "msi"),
    "usb-scrute": (",msi=off,msix=off", "polled"),
    "usb-mort": ("", "msi-x"),
}


def check_usb(esp: pathlib.Path, work: pathlib.Path, variant: str) -> int:
    """Clavier et souris USB derrière un contrôleur xHCI : mêmes événements
    que par le pilote PS/2, par la seconde source du témoin ; souris
    débranchée puis rebranchée ; dans la variante `usb-mort`, pilote tué
    puis relancé."""
    properties, interrupt = USB_VARIANTS[variant]
    machine = Machine(esp, work, devices=(
        "qemu-xhci,id=xhci" + properties,
        "usb-kbd,bus=xhci.0,id=clavier",
        "usb-mouse,bus=xhci.0,id=souris",
    ))
    try:
        machine.refused = ["witness: FAILED", "panic"]
        machine.expect(rf"^xhci: controller at [0-9a-f]{{2}}:[0-9a-f]{{2}}\.\d, \d+ ports, {interrupt}$")
        machine.expect(r"^xhci: port \d+: keyboard$")
        machine.expect(r"^xhci: port \d+: mouse$")
        # Chaque périphérique a dit qui il est avant d'être servi (0627 :
        # le fabricant des périphériques de QEMU), et le pilote sert la
        # liste de ce qui est branché par le protocole de l'inventaire.
        for kind in ("keyboard", "mouse"):
            found = machine.expect(rf"^xhci: port (\d+): {kind}$")
            port = found.group(1)
            named = machine.expect(
                rf"^xhci: port {port}: device (0627:[0-9a-f]{{4}} class 00) at ([0-9a-f]{{2}}:[0-9a-f]{{2}}\.\d)$")
            if named.start() > found.start():
                raise SystemExit(f"port {port} : servi avant d'avoir dit qui il est")
            machine.expect(rf"^witness: usb inventory 6 {re.escape(named.group(2))} port {port} = "
                           rf"{re.escape(named.group(1))}, {kind}, driver quartz-xhcid$")
        machine.expect(r"^witness: usb inventory read, 2 lines$")
        # Le pilote PS/2 sert toujours son clavier et sa souris : deux
        # sources à la fois.
        machine.expect(r"^witness: present keyboard pointer$")
        machine.expect(r"^witness: usb state lost$")
        machine.expect(r"^witness: usb present keyboard pointer$")
        machine.expect(r"^witness: inventory read, \d+ lines$")
        # Le gestionnaire a confié le contrôleur au pilote dont le masque
        # le permet, et l'a refusé au témoin, dont le masque dit stockage.
        machine.expect(r"^devmgr: [0-9a-f]{2}:[0-9a-f]{2}\.\d given to mask 00001000, ")
        machine.expect(r"^witness: registry denies what the mask does not allow$")
        check_input(machine, "usb ")
        if interrupt != "polled":
            machine.expect(r"^xhci: interrupts delivered$")
        elif "xhci: interrupts delivered" in machine.log():
            raise SystemExit("interruption reçue d'un contrôleur sans MSI ni MSI-X")

        # Souris débranchée : le pilote le dit, la présence suit.
        start = machine.mark()
        machine.command("device_del", id="souris")
        machine.expect(r"^xhci: port \d+: detached$", start)
        machine.expect(r"^witness: usb present keyboard$", start)
        # La liste de ce qui est branché suit : le clavier seul.
        machine.expect(r"^witness: usb inventory read, 1 lines$", start)
        press(machine, "b", "05", source="usb ")
        # Rebranchée : servie de nouveau.
        start = machine.mark()
        machine.command("device_add", driver="usb-mouse", bus="xhci.0", id="souris2")
        machine.expect(r"^xhci: port \d+: mouse$", start)
        machine.expect(r"^witness: usb present keyboard pointer$", start)
        machine.expect(r"^witness: usb inventory read, 2 lines$", start)
        start = machine.mark()
        machine.events(move("x", -3))
        machine.expect(r"^witness: usb pointer dx -3 dy \+0 wheel \+0 buttons 00$", start)

        if variant == "usb-mort":
            start = machine.mark()
            machine.events(key("f12", True))
            machine.expect(r"^xhci: FAILED killed by the scenario$", start)
            machine.events(key("f12", False))
            # Relancé : contrôleur remis à zéro, périphériques retrouvés ;
            # le témoin n'a reçu aucun réveil du nouveau pilote, c'est sa
            # lecture à échéance qui le réabonne.
            machine.expect(r"^xhci: controller at .* ports, msi-x$", start)
            machine.expect(r"^witness: usb state lost$", start)
            machine.expect(r"^witness: usb present keyboard pointer$", start)
            press(machine, "a", "04", source="usb ")
            start = machine.mark()
            machine.events(move("y", 4))
            machine.expect(r"^witness: usb pointer dx \+0 dy -4 wheel \+0 buttons 00$", start)

        log = machine.log()
        # « Rien » avant la fin de la première passe du pilote xHCI serait un
        # mensonge : le témoin ne doit apprendre que clavier et pointeur.
        refused = ["witness: FAILED", "fb: FAILED", "inventory: FAILED", "ps2: FAILED", "panic",
                   "given up", "interrupt silent", "witness: usb present nothing",
                   "devmgr: FAILED", "not given (", " refused ("]
        if variant != "usb-mort":
            refused += ["FAILED", "restarting"]
        for line in refused:
            if line in log:
                raise SystemExit(f"« {line} » dans le journal\n{log[-3000:]}")
        print(f"essai-pilotes ({variant}) : contrôleur xHCI ({interrupt}), clavier et souris USB "
              "reçus par le témoin, souris débranchée et rebranchée"
              + (" ; pilote xHCI tué, relancé, témoin réabonné" if variant == "usb-mort" else ""))
        for line in log.splitlines():
            if line.startswith(("xhci: ", "witness: usb", "init: ")):
                print("  " + line)
        return 0
    finally:
        machine.close()


DISK_VARIANTS = ("disque", "disque-mort", "disque-ecrit", "disque-4k")
# Ce que le témoin construit avec `ecriture` écrit : premier bloc, blocs.
DISK_WRITTEN = (14400, 16)
# Le disque d'essai : 8 Mio, blocs de 512 octets, une partition ext4 au
# bloc 2048.
DISK_BLOCKS = 16384
DISK_PARTITION = 2048


def disk_image(work: pathlib.Path, block: int) -> pathlib.Path:
    """Disque d'essai : table GPT écrite pour des blocs de `block` octets,
    une partition ext4 à 1 Mio qui porte un fichier."""
    work.mkdir(parents=True, exist_ok=True)
    image = work / "disque.img"
    with open(image, "wb") as file:
        file.truncate(DISK_BLOCKS * 512)
    start, size = DISK_PARTITION * 512 // block, 12288 * 512 // block
    subprocess.run(["sfdisk", "--quiet", "--sector-size", str(block), str(image)],
                   check=True, text=True,
                   input=f"label: gpt\nstart={start}, size={size}, type=L\n",
                   stdout=subprocess.DEVNULL)
    tree = work / "disque-arbre"
    tree.mkdir(exist_ok=True)
    (tree / "lisezmoi.txt").write_text("Disque d'essai de Quartz.\n")
    subprocess.run(["mke2fs", "-q", "-F", "-t", "ext4", "-d", str(tree),
                    "-E", f"offset={DISK_PARTITION * 512}", str(image), "6144k"],
                   check=True, stdout=subprocess.DEVNULL)
    return image


def fnv1a(data: bytes) -> str:
    """La somme que le témoin écrit : FNV-1a sur 64 bits."""
    value = 0xCBF29CE484222325
    for byte in data:
        value = ((value ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return f"{value:016x}"


def check_disk(esp: pathlib.Path, work: pathlib.Path, variant: str) -> int:
    """Un disque NVMe à table GPT et partition ext4 : le pilote le décrit,
    le témoin le lit d'un bout à l'autre à travers le relais de lecture
    seule (somme comparée à celle de l'image), y trouve la table et le
    système de fichiers, et se voit refuser d'écrire et de vider. L'image
    ne doit pas avoir changé d'un octet. Dans la variante `disque-mort`, le
    pilote meurt à la lecture du dernier bloc : relancé, il est retrouvé
    par le relais et la somme reste juste. Dans la variante `disque-4k`,
    le disque a des blocs de 4 096 octets et le contrôleur ne prend que
    16 Kio par commande.

    La variante `disque-ecrit` se joue sur la partition du manifeste
    `ecriture`, pilote et témoin construits avec `ecriture` : le témoin y
    tient le point d'appel du pilote, écrit seize blocs, fait vider et
    relit ; l'image doit avoir changé à ces blocs, et nulle part ailleurs."""
    writes = variant == "disque-ecrit"
    access = "writable" if writes else "read-only"
    # `disque-4k` : blocs de 4 096 octets et transfert le plus long de
    # 16 Kio, que le pilote doit lire dans le contrôleur et respecter.
    block = 4096 if variant == "disque-4k" else 512
    image = disk_image(work, block)
    before = image.read_bytes()
    geometry = rf"{DISK_BLOCKS * 512 // block} blocks of {block} bytes"
    properties = ",logical_block_size=4096,physical_block_size=4096,mdts=2" if block == 4096 else ""
    machine = Machine(esp, work, drives=(f"file={image},if=none,id=disque,format=raw",),
                      devices=("nvme,serial=quartz,drive=disque" + properties,))
    try:
        machine.refused = ["witness: FAILED", "disk: FAILED", "panic"]
        machine.expect(r"^devmgr: [0-9a-f]{2}:[0-9a-f]{2}\.\d given to mask 00000002, ")
        # Ce que le pilote dit du disque sans rien de son contenu : c'est
        # ce qu'on lira sur une machine réelle.
        machine.expect(r"^nvme: controller at [0-9a-f]{2}:[0-9a-f]{2}\.\d, QEMU NVMe Ctrl$")
        machine.expect(rf"^nvme: {geometry}, 8 MiB, {access}$")
        machine.expect(r"^nvme: block 0 read, boot signature present$")
        machine.expect(r"^nvme: GPT header present$")
        if not writes:
            machine.expect(rf"^disk: {geometry}, read-only, 4 clients at most$")
        machine.expect(rf"^witness: disk of {geometry}, {access}$")
        if variant == "disque-mort":
            start = machine.expect(r"^nvme: FAILED killed by the scenario$").end()
            # Relancé : contrôleur remis à zéro, disque décrit de nouveau,
            # fenêtre du relais confiée de nouveau.
            machine.expect(r"^nvme: GPT header present$", start)
            machine.expect(r"^disk: driver found again$", start)
        found = machine.expect(r"^witness: disk read, checksum ([0-9a-f]{16})$").group(1)
        if found != fnv1a(before):
            raise SystemExit(f"somme lue par le témoin : {found} ; celle de l'image : "
                             f"{fnv1a(before)}")
        machine.expect(r"^witness: disk GPT, first partition at block "
                       rf"{DISK_PARTITION * 512 // block}$")
        machine.expect(r"^witness: disk ext4 superblock in the first partition$")
        if writes:
            machine.expect(rf"^witness: disk written at block {DISK_WRITTEN[0]}, "
                           r"flushed and read back$")
        else:
            machine.expect(r"^witness: disk write and flush refused by the relay$")
        machine.expect(r"^witness: disk window given back$")
        machine.expect(r"^witness: disk inventory 7 [0-9a-f]{2}:[0-9a-f]{2}\.\d = "
                       rf"QEMU NVMe Ctrl, 8 MiB, {access}, driver quartz-nvmed$")
        machine.expect(r"^witness: disk inventory read, 1 lines$")
        # Le témoin sert ensuite ses entrées comme sans disque.
        machine.expect(r"^witness: present keyboard pointer$")
        log = machine.log()
        refused = ["witness: FAILED", "disk: FAILED", "devmgr: FAILED", "panic",
                   "not given (", " refused ("]
        if variant != "disque-mort":
            refused += ["FAILED", "restarting", "disk: driver found again"]
        for line in refused:
            if line in log:
                raise SystemExit(f"« {line} » dans le journal\n{log[-3000:]}")
    finally:
        machine.close()
    # La machine est arrêtée : ce que QEMU a écrit dans l'image y est.
    after = image.read_bytes()
    if writes:
        start, end = DISK_WRITTEN[0] * 512, (DISK_WRITTEN[0] + DISK_WRITTEN[1]) * 512
        written = bytes((at * 7 + 3) & 0xFF for at in range(end - start))
        if after[start:end] != written:
            raise SystemExit("l'image ne porte pas ce que le témoin a écrit")
        if after[:start] != before[:start] or after[end:] != before[end:]:
            raise SystemExit("l'image a changé hors des blocs écrits par le témoin")
        print(f"essai-pilotes ({variant}) : disque NVMe lu d'un bout à l'autre par le témoin "
              f"au point d'appel du pilote (somme juste), {DISK_WRITTEN[1]} blocs écrits, "
              "vidés et relus, retrouvés dans l'image, rien d'autre n'y a changé")
    else:
        if hashlib.sha256(after).digest() != hashlib.sha256(before).digest():
            raise SystemExit("l'image du disque a changé : quelque chose y a écrit")
        print(f"essai-pilotes ({variant}) : disque NVMe lu d'un bout à l'autre par le témoin "
              "à travers le relais (somme juste), table GPT et ext4 trouvés, écriture et "
              "vidage refusés, image inchangée"
              + (" ; pilote NVMe tué, relancé, retrouvé par le relais"
                 if variant == "disque-mort" else ""))
    for line in log.splitlines():
        if line.startswith(("nvme: ", "disk: ", "witness: disk", "init: ")):
            print("  " + line)
    return 0


def main() -> int:
    work = pathlib.Path(sys.argv[2])
    variant = sys.argv[3] if len(sys.argv) > 3 else "entrees"
    known = ("entrees", "mort", "ecran", "sans-controleur", "livre", *USB_VARIANTS, *DISK_VARIANTS)
    if variant not in known:
        raise SystemExit(f"variante inconnue : {variant}")
    if variant in USB_VARIANTS:
        return check_usb(pathlib.Path(sys.argv[1]), work, variant)
    if variant in DISK_VARIANTS:
        return check_disk(pathlib.Path(sys.argv[1]), work, variant)
    if variant == "sans-controleur":
        return check_absent(pathlib.Path(sys.argv[1]), work)
    if variant == "livre":
        return check_delivered(pathlib.Path(sys.argv[1]), work)
    machine = Machine(pathlib.Path(sys.argv[1]), work)
    try:
        machine.expect(r"^ps2: keyboard ready \(set 2\)$")
        machine.expect(r"^ps2: mouse ready \(wheel(, 5 buttons)?\)$")
        machine.expect(r"^fb: screen \d+x\d+ ")
        screen = "non essayé"
        if variant == "ecran":
            machine.refused.append("not transferable")
            screen = check_screen(machine, work) + " confié au témoin et peint"
        # L'inventaire : le pont hôte de la machine q35 y est, à son adresse.
        machine.expect(r"^witness: inventory 4 00:00\.0 = 8086:29c0 class 06\.00\.00$")
        machine.expect(r"^witness: inventory 1 threads = 1$")
        # La mémoire : celle de la machine (256 Mio), moins ce que le
        # micrologiciel garde ; le noyau n'en distribue pas plus.
        total = int(machine.expect(r"^witness: inventory 2 total = (\d+) MiB$").group(1))
        usable = int(machine.expect(r"^witness: inventory 2 usable = (\d+) MiB$").group(1))
        if not (128 <= total <= 256 and 64 <= usable <= total):
            raise SystemExit(f"mémoire annoncée : {total} Mio dont {usable} distribués, sur 256")
        machine.expect(r"^witness: inventory 5 tables = .*\bMCFG\b")
        machine.expect(r"^witness: inventory read, \d+ lines$")
        # Un abonné part toujours d'un état perdu, puis apprend ce que le
        # pilote a trouvé.
        machine.expect(r"^witness: state lost$")
        machine.expect(r"^witness: present keyboard pointer$")
        # Pas de contrôleur xHCI sur cette machine : le pilote USB reste en
        # vie et le dit par le protocole.
        machine.expect(r"^xhci: no controller, serving no device$")
        machine.expect(r"^witness: usb present nothing$")
        # Pas de contrôleur NVMe non plus : le pilote et le relais restent
        # en vie, le témoin apprend qu'il n'y a pas de disque.
        machine.expect(r"^nvme: no controller, serving no disk$")
        machine.expect(r"^disk: no disk yet$")
        machine.expect(r"^witness: no disk$")
        machine.expect(r"^witness: disk inventory read, 0 lines$")
        check_input(machine)
        if variant == "mort":
            check_death(machine)

        log = machine.log()
        refused = ["witness: FAILED", "fb: FAILED", "inventory: FAILED", "panic"]
        if variant != "mort":
            refused += ["FAILED", "restarting"]
        for line in refused:
            if line in log:
                raise SystemExit(f"« {line} » dans le journal\n{log[-3000:]}")
        print(f"essai-pilotes ({variant}) : écran {screen} ; clavier (4 touches, "
              "appuis et relâchements) et souris (mouvement, bouton, molette) reçus "
              "par le témoin"
              + (" ; pilote PS/2 tué, relancé, témoin réabonné" if variant == "mort" else ""))
        for line in log.splitlines():
            if line.startswith(("ps2: ", "fb: ", "inventory: ", "witness: ", "init: ")):
                print("  " + line)
        return 0
    finally:
        machine.close()


if __name__ == "__main__":
    sys.exit(main())
