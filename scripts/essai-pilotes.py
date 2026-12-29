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
import random
import re
import shutil
import socket
import struct
import subprocess
import sys
import time
import zlib

OVMF = [
    ("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd"),
    ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
    ("/usr/share/edk2/ovmf/OVMF_CODE.fd", "/usr/share/edk2/ovmf/OVMF_VARS.fd"),
]
# Borne de tout le scénario, en secondes (QUARTZ_ESSAI_DELAI pour la changer).
DEADLINE_S = int(os.environ.get("QUARTZ_ESSAI_DELAI", "90"))
# Borne du journal relu : un service qui écrirait sans fin n'emplit rien.
LOG_MAX = 1 << 20
# QUARTZ_IOMMU=1 : scénario joué avec l'IOMMU de QEMU (voir `iommu_checked`).
IOMMU = os.environ.get("QUARTZ_IOMMU") == "1"
# Ligne du noyau quand l'unité de QEMU traduit et remappe.
IOMMU_ON = re.compile(r"^iommu: 1 unit, translation on \(\d levels\)", re.M)


def firmware() -> tuple[str, str]:
    code, variables = os.environ.get("QUARTZ_OVMF_CODE"), os.environ.get("QUARTZ_OVMF_VARS")
    if code and variables:
        return code, variables
    for code, variables in OVMF:
        if os.path.isfile(code) and os.path.isfile(variables):
            return code, variables
    raise SystemExit("OVMF introuvable (QUARTZ_OVMF_CODE, QUARTZ_OVMF_VARS)")


# Numéro de série donné aux disques d'essai : aucune ligne d'un service ne
# doit le porter.
DISK_SERIAL = "NUMERO-9F3A71"


# Les seules formes d'une ligne de réseau et d'une ligne EAPOL : longueur,
# moitié d'adresse, canal, niveau, sécurité ; compteurs et longueur.
WIFI_LINES = {
    "wifi: network": re.compile(
        r"wifi: network \d+: name of (?:\d|[12]\d|3[0-2]) bytes, (?:[0-9a-f]{2}:){3}xx:xx:xx, channel \d{1,3}, "
        r"(?:-?\d{1,3} dBm|signal unknown), (?:open|wep-or-wpa1|rsn)"),
    "wifi: eapol": re.compile(
        r"wifi: eapol (?:in|out) seq \d+ retry [01] (?:info \d+ replay \d+|not a key) len \d+"),
    "wifi: address": re.compile(
        r"wifi: address (?:[0-9a-f]{2}:){3}xx:xx:xx, RFE type \d+, crystal [0-9a-f]{2}"),
}


def loose(log: str) -> list[str]:
    """Les lignes de quartz-wifid sur un réseau, une trame ou une adresse
    qui portent autre chose que leur forme exacte."""
    return [line for line in re.findall(r"^(wifi: [^\r\n]*)\r?\n", log, re.M)
            for start, form in WIFI_LINES.items() if line.startswith(start) and not form.fullmatch(line)]


def indiscreet(log: str) -> list[str]:
    """Les lignes des services (`nom: …`, jamais celles du micrologiciel de
    la machine) qui portent une adresse entière ou le numéro de série d'un
    disque (0.39.2) : le journal se lit dans le Terminal."""
    return [line for line in re.findall(r"^[a-z][a-z0-9-]*: [^\r\n]*", log, re.M)
            if re.search(r"(?i)\b[0-9a-f]{2}(?:[:-][0-9a-f]{2}){5}\b", line) or DISK_SERIAL in line] + loose(log)


assert indiscreet("net: address 52:54:00:12:34:56\r\n") and indiscreet(f"nvme: {DISK_SERIAL}\n")
for shown in ('wifi: network "maison" 02:a1:b2:xx:xx:xx channel 6',
              "wifi: network 1: name of 6 bytes, 02:a1:b2:xx:xx:xx, channel 6, -40 dBm, rsn maison",
              "wifi: network 1: name of 6 bytes, 02:a1:b2:c3:xx:xx, channel 6, -40 dBm, rsn",
              "wifi: eapol in seq 1 retry 0 info 138 replay 1 len 99 0203005f",
              "wifi: address 02a1b2c3d4e5, RFE type 2, crystal 3f"):
    assert indiscreet(shown + "\r\n"), shown
assert not indiscreet("wifi: network 1: name of 32 bytes, 02:a1:b2:xx:xx:xx, channel 149, signal unknown, open\r\n"
                      "wifi: network 12: name of 0 bytes, 02:a1:b2:xx:xx:xx, channel 6, -40 dBm, wep-or-wpa1\n"
                      "wifi: eapol out seq 5 retry 1 not a key len 33\n"
                      "wifi: address 02:a1:b2:xx:xx:xx, RFE type 2, crystal 3f\n")
assert not indiscreet("net: address 52:54:00:xx:xx:xx\nBdsDxe: 52:54:00:12:34:56\nnvme: at 00:03.0\n")


def forbidden(log: str, refused: list[str], tolerated: tuple[str, ...] = ()) -> str | None:
    """La première ligne interdite du journal. `tolerated` : des lignes
    entières, au mot près, qui n'en sont pas ; lue pendant qu'elle s'écrit,
    la dernière peut n'en être que le début."""
    lines = log.splitlines()
    if lines and not log.endswith("\n") and any(whole.startswith(lines[-1]) for whole in tolerated):
        lines.pop()
    return next((line for line in lines
                 if line not in tolerated and any(bad in line for bad in refused)), None)


KEPT = "render: FAILED a mapping kept past its blob is still readable"
assert forbidden(f"a\r\n{KEPT}\r\n", ["render: FAILED"], (KEPT,)) is None
assert forbidden(f"{KEPT}\r\n", ["render: FAILED"]) == KEPT
assert forbidden(KEPT[:20], ["render: FAILED"], (KEPT,)) is None
assert forbidden(f"{KEPT[:20]}\r\n", ["render: FAILED"], (KEPT,)) == KEPT[:20]
for other in (f"{KEPT} twice", "render: FAILED receive"):
    assert forbidden(f"{KEPT}\r\n{other}\r\n", ["render: FAILED"], (KEPT,)) == other


def deadlines(log: str, able: bool) -> tuple[str, bool]:
    """Les échéances que le noyau dit tenir à son démarrage, et si c'est une
    faute : `able`, cette machine peut tenir les fines ; ne rien en dire en
    est une aussi. Sans elles, une
    attente finit au battement de 10 ms : rien de fin n'a été essayé."""
    said = re.search(r"^timer: fine deadlines: ([^\r\n]*)\r?\n", log, re.M)
    if said and said[1] == "yes":
        return "échéances fines : actives", False
    why = said[1] if said else "le noyau n'en a rien dit"
    return f"échéances fines NON JOUÉES : {why}", able


assert deadlines("timer: fine deadlines: yes\r\n", True) == ("échéances fines : actives", False)
for able in (True, False):
    assert deadlines("timer: fine deadlines: no on 1 of 4 cpus (x)\r\n", able)[1] == able
    assert "NON JOUÉES" in deadlines("timer: fine deadlines: no on 1 of 4 cpus (x)\r\n", able)[0]
    assert "NON JOUÉES" in deadlines("", able)[0] and deadlines("", able)[1] == able
    # Coupée avant la fin de sa ligne, l'annonce n'en est pas une.
    assert deadlines("timer: fine deadlines: yes", able)[1] == able


FENCE_RESET = "opaled: fence reset accepted"
WAIT_ASKED = "opaled: submitting a command the host waits on"


def unproved_wait(log: str) -> str | None:
    """Pourquoi le journal ne prouve pas que l'attente retient la carte : la
    barrière est remise, puis l'attente demandée, rien des deux services entre
    les deux. `None` : c'est prouvé."""
    lines = log.splitlines()
    if FENCE_RESET not in lines or WAIT_ASKED not in lines:
        return "barrière remise ou attente demandée absente"
    reset, asked = lines.index(FENCE_RESET), lines.index(WAIT_ASKED)
    if asked < reset:
        return "attente demandée avant que la barrière soit remise"
    between = [line for line in lines[reset + 1:asked] if line.startswith(("gpu: ", "opaled: "))]
    return f"entre les deux : {between}" if between else None


assert unproved_wait(f"{FENCE_RESET}\r\nwitness: x\r\n{WAIT_ASKED}\r\n") is None
for wrong in ("", FENCE_RESET, WAIT_ASKED, f"{WAIT_ASKED}\r\n{FENCE_RESET}",
              f"{WAIT_ASKED}\r\n{FENCE_RESET}\r\n{WAIT_ASKED}",
              f"{FENCE_RESET}\r\ngpu: x\r\n{WAIT_ASKED}"):
    assert unproved_wait(wrong), wrong


def host_keeps_time() -> bool:
    """Le processeur de l'hôte a-t-il ce que le noyau exige pour ses échéances
    fines : TSC invariant, minuterie qui ne s'arrête jamais (ARAT) ?"""
    flags = re.search(r"^flags\s*:(.*)$", pathlib.Path("/proc/cpuinfo").read_text(), re.M)
    return flags is not None and {"constant_tsc", "nonstop_tsc", "arat"} <= set(flags[1].split())


class Machine:
    def __init__(self, esp: pathlib.Path, work: pathlib.Path, machine: str = "q35",
                 devices: tuple[str, ...] = (), drives: tuple[str, ...] = (),
                 netdevs: tuple[str, ...] = (), memory: str = "256M",
                 extra: tuple[str, ...] = (), cores: int = 1):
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
        cpu = ["-cpu", "host,la57=off,+invtsc", "-accel", "kvm"] if kvm else ["-cpu", "max,la57=off"]
        self.kvm = kvm
        self.able = kvm and host_keeps_time()
        if kvm:
            # Sous KVM, la puce d'interruptions du noyau hôte ne réveille
            # parfois pas un processeur virtuel endormi à l'échéance de sa
            # minuterie : la machine reste figée. Mesuré, corrigé ainsi.
            machine += ",kernel-irqchip=split"
        # QUARTZ_IOMMU=1 : l'IOMMU Intel de QEMU, interruptions remappées,
        # adresses de 39 bits, avant toute autre carte. Chaque fonction
        # confiée à un pilote n'écrit alors que dans sa part de l'arène.
        iommu = ["-device", "intel-iommu,intremap=on,aw-bits=39"] if IOMMU else []
        if IOMMU and not kvm:
            machine += ",kernel-irqchip=split"
        self.qemu = subprocess.Popen([
            "qemu-system-x86_64", "-machine", machine, *cpu, "-m", memory, "-smp", str(cores),
            "-drive", f"if=pflash,format=raw,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,file={own_variables}",
            "-drive", f"format=raw,file=fat:rw:{esp}",
            "-serial", f"file:{self.serial}",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-no-reboot", "-display", "none", *iommu,
            "-netdev", "user,id=net0,restrict=on", "-device", "e1000e,netdev=net0,romfile=",
            "-qmp", f"unix:{self.sock_path},server=on,wait=off",
            *(part for netdev in netdevs for part in ("-netdev", netdev)),
            *(part for drive in drives for part in ("-drive", drive)),
            *(part for device in devices for part in ("-device", device)),
            *extra,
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
        # Lignes entières qui n'en sont pas, au mot près.
        self.tolerated: tuple[str, ...] = ()
        # Fonctionnalités d'essai des services de l'image, pour les attentes
        # qui en dépendent.
        self.features = ""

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
        """Attend une ligne du journal après `start` ; rend ce qui l'a trouvée.
        Une ligne interdite est une faute, que celle attendue soit là ou non."""
        # Le noyau finit ses lignes par un retour chariot et un saut.
        expression = re.compile(pattern.replace("$", r"\r?$"), re.M)
        while time.monotonic() < self.end:
            log = self.log()
            if bad := forbidden(log, self.refused, self.tolerated):
                raise SystemExit(f"interdit dans le journal : {bad}\n(en attendant : {pattern})\n"
                                 f"--- journal\n{log[-3000:]}")
            found = expression.search(log, start)
            if found:
                return found
            if self.qemu.poll() is not None:
                break
            time.sleep(0.05)
        raise SystemExit(f"attendu et jamais vu : {pattern}\n--- journal\n{self.log()[-3000:]}")

    def require_fine(self) -> None:
        """Pour une mesure de temps, ou un scénario qui en juge une : sans les
        échéances fines du noyau, il n'est pas joué, et c'est un échec."""
        self.expect(r"^timer: fine deadlines: .*$")
        said, _ = deadlines(self.log(), self.able)
        if "NON JOUÉES" in said:
            raise SystemExit(f"mesure non jouée ; {said}")

    def mark(self) -> int:
        return len(self.log())

    def events(self, *events: dict) -> None:
        self.command("input-send-event", events=list(events))

    def screen(self, path: pathlib.Path, device: str = "") -> tuple[int, int, bytes]:
        """Capture de l'écran (de l'affichage `device`, sinon du premier) :
        largeur, hauteur, pixels RVB."""
        if device:
            self.command("screendump", filename=str(path), device=device)
        else:
            self.command("screendump", filename=str(path))
        data = path.read_bytes()
        magic, size, depth, pixels = data.split(b"\n", 3)
        if magic != b"P6" or depth != b"255":
            raise SystemExit(f"capture illisible : {magic!r} {depth!r}")
        width, height = (int(part) for part in size.split())
        return width, height, pixels

    def explain(self, failure: BaseException) -> None:
        """Ce qu'il faut pour comprendre un échec sur une machine où l'on n'est pas : QEMU, KVM,
        la fin du journal, sauf si la faute la porte déjà, et celle de la trace de QEMU."""
        version = subprocess.run(["qemu-system-x86_64", "--version"], capture_output=True, text=True)
        print(f"--- {(version.stdout.splitlines() or ['QEMU muet'])[0]}, {'avec' if self.kvm else 'sans'} KVM")
        if "--- journal" not in str(failure):
            print("--- journal (fin)", *self.log().splitlines()[-40:], sep="\n")
        trace = self.serial.with_name("qemu.trace")
        if trace.exists():
            print("--- trace de QEMU (fin)", *trace.read_text(errors="replace").splitlines()[-10:], sep="\n")
        sys.stdout.flush()

    def close(self) -> None:
        self.qemu.kill()
        self.qemu.wait()
        failure = sys.exc_info()[1]
        failing = failure is not None
        said, wrong = deadlines(self.log(), self.able)
        print(said)
        if failing:
            self.explain(failure)
        # Tout scénario, réussi ou non, juge aussi le journal entier.
        if lines := indiscreet(self.log()):
            raise SystemExit("journal indiscret (adresse entière ou numéro de série) :\n" + "\n".join(lines))
        # Une faute déjà trouvée n'est pas cachée par celle-ci.
        if wrong and not failing:
            failure = SystemExit(f"cette machine peut les tenir, le noyau non ; {said}")
            self.explain(failure)
            raise failure


def key(code: str, down: bool) -> dict:
    return {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": code}}}


def button(name: str, down: bool) -> dict:
    return {"type": "btn", "data": {"down": down, "button": name}}


def move(axis: str, value: int) -> dict:
    return {"type": "rel", "data": {"axis": axis, "value": value}}


# Le bloc abîmé du témoin, en pixels logiques, et sa couleur.
GPU_BLOCK = (100, 50, 164, 82)
GPU_BLOCK_COLOUR = 0xFF8000


def pattern(x: int, y: int, width: int, height: int) -> int:
    """Le motif d'essai du témoin (`quartz-witness`, `pattern`), en
    0xRRGGBB : quatre quarts, assombris une case de 16 pixels sur deux."""
    quarter = {(True, True): 0xFF0000, (False, True): 0x00FF00,
               (True, False): 0x0000FF, (False, False): 0xFFFFFF}[(x < width // 2,
                                                                   y < height // 2)]
    return quarter & 0x7F7F7F if ((x >> 4) ^ (y >> 4)) & 1 else quarter


def expected(width: int, height: int, block: bool, scale: int = 0) -> bytes:
    """L'image que le témoin compose, en RVB : sur la carte graphique à
    l'échelle de sa définition (× 2 à partir de 2560 pixels de large, si
    `scale` vaut 0), sur l'écran du micrologiciel à l'échelle 1 ; le bloc
    abîmé compris si `block`."""
    scale = scale or (2 if width >= 2560 else 1)
    logical = (width // scale, height // scale)
    x0, y0, x1, y1 = (value * scale for value in GPU_BLOCK)
    rgb = lambda colour: bytes(((colour >> 16) & 255, (colour >> 8) & 255, colour & 255))
    block_rgb = rgb(GPU_BLOCK_COLOUR)
    rows: dict[int, bytes] = {}
    out = []
    for y in range(height):
        logical_y = y // scale
        if logical_y not in rows:
            pixels = [rgb(pattern(x // scale, logical_y, *logical)) for x in range(width)]
            rows[logical_y] = b"".join(pixels)
        row = rows[logical_y]
        if block and y0 <= y < y1:
            row = row[:x0 * 3] + block_rgb * (x1 - x0) + row[x1 * 3:]
        out.append(row)
    return b"".join(out)


def check_screen(machine: Machine, work: pathlib.Path) -> str:
    """L'écran montre, au pixel, le motif peint par le témoin."""
    found = machine.expect(r"^fb: screen (\d+)x(\d+) ready$")
    size = (int(found[1]), int(found[2]))
    machine.expect(rf"^witness: screen {size[0]}x{size[1]} painted$")
    machine.expect(r"^witness: screen granted again to its holder$")
    width, height, pixels = machine.screen(work / "ecran.ppm")
    if (width, height) != size:
        raise SystemExit(f"capture de {width}x{height}, écran annoncé de {size[0]}x{size[1]}")
    if pixels != expected(width, height, block=False, scale=1):
        raise SystemExit("la capture de l'écran n'est pas le motif du témoin")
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
        # Le gestionnaire a confié le contrôleur au pilote dont le droit
        # est sa classe, et l'a refusé au témoin, qui tient le droit du
        # pilote Wi-Fi.
        machine.expect(r"^devmgr: [0-9a-f]{2}:[0-9a-f]{2}\.\d given to class 0c\.03\.30, ")
        machine.expect(r"^witness: registry denies what the right does not allow$")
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
                      devices=(f"nvme,serial={DISK_SERIAL},drive=disque" + properties,))
    try:
        machine.refused = ["witness: FAILED", "disk: FAILED", "panic"]
        machine.expect(r"^devmgr: [0-9a-f]{2}:[0-9a-f]{2}\.\d given to class 01\.08\.02, ")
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


PARTITION_VARIANTS = ("partition", "partition-mort", "partition-autre-type",
                      "partition-chevauche", "partition-client-mort")
# La partition d'essai de Silex : son type et son identifiant, les seuls
# que le relais d'écriture accepte ; sur le disque d'essai, ses blocs,
# entre deux voisines.
PARTITION_TYPE = "8E0FB31F-03CD-42C8-B7E6-420B8F9DD880"
PARTITION_UNIQUE = "270F876C-8DDC-4754-B653-9728C30EC9F6"
PARTITION_FIRST, PARTITION_BLOCKS = 4096, 4096
# Ce que le témoin construit avec `partition` écrit : blocs au début de
# la partition, blocs jusqu'à sa fin.
PARTITION_WRITTEN = (16, 300)
# Ce que la victime (`quartz-victim`, variante `partition-client-mort`)
# fait écrire avant de mourir : premier bloc et nombre de blocs, dans la
# partition.
VICTIM_WRITTEN = (1024, 2048)
LINUX_TYPE = "0FC63DAF-8483-4772-8E79-3D69D8477DE4"


def partition_image(work: pathlib.Path, variant: str) -> pathlib.Path:
    """Disque d'essai rempli d'octets quelconques (une écriture égarée s'y
    voit, même de zéros) : la partition d'essai entre deux voisines. Dans
    la variante `partition-autre-type`, elle garde son identifiant mais
    porte le type de Linux ; dans `partition-chevauche`, la table est
    falsifiée, sommes refaites : la partition déborde d'un bloc sur la
    suivante."""
    work.mkdir(parents=True, exist_ok=True)
    image = work / "disque.img"
    image.write_bytes(random.Random(0x51A7).randbytes(DISK_BLOCKS * 512))
    kind = LINUX_TYPE if variant == "partition-autre-type" else PARTITION_TYPE
    end = PARTITION_FIRST + PARTITION_BLOCKS
    subprocess.run(["sfdisk", "--quiet", str(image)], check=True, text=True,
                   input="label: gpt\n"
                         f"start=2048, size={PARTITION_FIRST - 2048}, type={LINUX_TYPE}\n"
                         f"start={PARTITION_FIRST}, size={PARTITION_BLOCKS}, type={kind}, "
                         f"uuid={PARTITION_UNIQUE}, name=silex-essai\n"
                         f"start={end}, size=4096, type={LINUX_TYPE}\n",
                   stdout=subprocess.DEVNULL)
    if variant == "partition-chevauche":
        data = bytearray(image.read_bytes())
        header, entries = 512, int.from_bytes(data[512 + 72:512 + 80], "little") * 512
        count = int.from_bytes(data[header + 80:header + 84], "little")
        last = entries + 128 + 40
        if int.from_bytes(data[last:last + 8], "little") != end - 1:
            raise SystemExit("la table du disque d'essai n'est pas celle attendue")
        # Le dernier bloc de la partition d'essai devient le premier de la
        # suivante, et les deux sommes sont refaites : un outil qui ne
        # vérifie que les sommes croit cette table.
        data[last:last + 8] = end.to_bytes(8, "little")
        table = zlib.crc32(data[entries:entries + count * 128])
        data[header + 88:header + 92] = table.to_bytes(4, "little")
        data[header + 16:header + 20] = bytes(4)
        size = int.from_bytes(data[header + 12:header + 16], "little")
        data[header + 16:header + 20] = zlib.crc32(data[header:header + size]).to_bytes(4, "little")
        image.write_bytes(data)
    return image


def partition_pattern(at: int) -> int:
    """L'octet que le témoin écrit à ce rang de la partition."""
    high = (at >> 16) & 0xFF
    return (((at * 11 + 5) & 0xFF) ^ ((at >> 8) & 0xFF) ^ (((high << 3) | (high >> 5)) & 0xFF)
            ^ ((at & 0xFF) >> 5))


def victim_pattern(at: int) -> int:
    """L'octet que la victime fait écrire à ce rang de la partition."""
    middle = (at >> 8) & 0xFF
    return (((at * 7 + 3) & 0xFF) ^ 0x5A ^ (((middle << 1) | (middle >> 7)) & 0xFF)
            ^ ((at >> 16) & 0xFF))


def check_partition(esp: pathlib.Path, work: pathlib.Path, variant: str) -> int:
    """La partition d'essai, seul endroit du disque où l'on écrit. Sur le
    manifeste `partition`, pilote NVMe construit avec `ecriture` et témoin
    avec `partition` : le relais d'écriture lit la table, n'accorde que la
    partition du type et de l'identifiant attendus, le témoin y écrit ses
    deux bords et les relit, puis se voit refuser tout ce qui dépasse la
    fin. L'image est ensuite comparée à ce qu'elle était : ce que le
    témoin a écrit y est, dans la partition, et rien d'autre n'a changé.

    Variante `partition-mort` : le pilote meurt pendant la lecture du
    disque et le relais d'écriture le retrouve, relit la table et rejoue
    l'écriture. Variantes `partition-autre-type` et `partition-chevauche` :
    rien n'est accordé, et l'image ne change pas d'un octet.

    Variante `partition-client-mort` (manifeste `partition-victime`, pilote
    construit aussi avec `essai-lent`) : une victime, client des deux
    relais, meurt pendant qu'elle fait écrire 1 Mio dans la partition. Le
    relais d'écriture mène l'écriture en cours à son terme (les pages
    projetées restent), ne trouve personne à qui répondre, et les deux
    relais défont les fenêtres de la victime ; le témoin est servi comme
    avant, et l'image porte, dans la partition seulement, ce que le témoin
    et la victime ont écrit."""
    image = partition_image(work, variant)
    before = image.read_bytes()
    granted = variant in ("partition", "partition-mort", "partition-client-mort")
    victim = variant == "partition-client-mort"
    machine = Machine(esp, work, drives=(f"file={image},if=none,id=disque,format=raw",),
                      devices=(f"nvme,serial={DISK_SERIAL},drive=disque",))
    try:
        machine.refused = ["witness: FAILED", "disk: FAILED", "partition: FAILED", "victim: FAILED",
                           "panic"]
        machine.expect(rf"^nvme: {DISK_BLOCKS} blocks of 512 bytes, 8 MiB, writable$")
        machine.expect(rf"^disk: {DISK_BLOCKS} blocks of 512 bytes, read-only, 4 clients at most$")
        if granted:
            machine.expect(rf"^partition: {PARTITION_BLOCKS} blocks of 512 bytes from block "
                           rf"{PARTITION_FIRST}, granted for writing$")
        elif variant == "partition-autre-type":
            machine.expect(r"^partition: nothing granted, no test partition in the table$")
        else:
            machine.expect(r"^partition: nothing granted, partitions overlap$")
        # Le témoin lit d'abord tout le disque par le relais de lecture
        # seule, qui refuse d'écrire.
        found = machine.expect(r"^witness: disk read, checksum ([0-9a-f]{16})$").group(1)
        if found != fnv1a(before):
            raise SystemExit(f"somme lue par le témoin : {found} ; celle de l'image : "
                             f"{fnv1a(before)}")
        machine.expect(r"^witness: disk write and flush refused by the relay$")
        if variant == "partition-mort":
            start = machine.expect(r"^nvme: FAILED killed by the scenario$").end()
            machine.expect(r"^disk: driver found again$", start)
            machine.expect(r"^partition: driver found again$", start)
        if granted:
            head, tail = PARTITION_WRITTEN
            machine.expect(rf"^witness: partition of {PARTITION_BLOCKS} blocks, writable$")
            machine.expect(rf"^witness: partition written, {head} blocks at 0 and {tail} up to "
                           r"its end, flushed and read back$")
            machine.expect(r"^witness: partition writes and reads past its end refused$")
            machine.expect(r"^witness: partition window given back$")
        else:
            machine.expect(r"^witness: no partition granted$")
        if victim:
            start = machine.expect(r"^victim: writing, to die meanwhile$").end()
            machine.expect(r"^init: victim ended$", start)
            machine.expect(r"^partition: caller gone before its answer$", start)
            machine.expect(r"^partition: client gone, its window released$", start)
            machine.expect(r"^disk: client gone, its window released$", start)
        machine.expect(r"^witness: present keyboard pointer$")
        log = machine.log()
        refused = ["witness: FAILED", "disk: FAILED", "partition: FAILED", "devmgr: FAILED",
                   "victim: FAILED", "panic", "not given (", " refused ("]
        if variant != "partition-mort":
            refused += ["FAILED", "restarting", "driver found again"]
        if not granted:
            refused += ["granted for writing", "witness: partition"]
        if not victim:
            refused += ["client gone", "caller gone"]
        for line in refused:
            if line in log:
                raise SystemExit(f"« {line} » dans le journal\n{log[-3000:]}")
    finally:
        machine.close()
    # La machine est arrêtée : ce que QEMU a écrit dans l'image y est.
    after = image.read_bytes()
    if len(after) != len(before):
        raise SystemExit("l'image du disque a changé de taille")
    expected = bytearray(before)
    if granted:
        head, tail = PARTITION_WRITTEN
        writes = [(0, head, partition_pattern), (PARTITION_BLOCKS - tail, tail, partition_pattern)]
        if victim:
            writes.append((*VICTIM_WRITTEN, victim_pattern))
        for first, blocks, pattern in writes:
            start = (PARTITION_FIRST + first) * 512
            expected[start:start + blocks * 512] = bytes(
                pattern(first * 512 + at) for at in range(blocks * 512))
    low, high = PARTITION_FIRST * 512, (PARTITION_FIRST + PARTITION_BLOCKS) * 512
    # Les voisins : tout ce qui précède la partition, tout ce qui la suit,
    # par leur somme avant et après.
    sums = [hashlib.sha256(data[part]).hexdigest()
            for data in (before, after) for part in (slice(0, low), slice(high, None))]
    if sums[:2] != sums[2:]:
        raise SystemExit("l'image a changé hors de la partition d'essai : "
                         f"avant {sums[:2]}, après {sums[2:]}")
    if after != bytes(expected):
        raise SystemExit("la partition d'essai ne porte pas exactement ce que le témoin a écrit"
                         if granted else "l'image du disque a changé : quelque chose y a écrit")
    if granted:
        print(f"essai-pilotes ({variant}) : partition d'essai accordée par le relais "
              f"d'écriture, {head} blocs écrits à son début et {tail} jusqu'à sa fin, vidés, "
              "relus et retrouvés dans l'image à leur place ; écritures et lectures au-delà "
              "de la fin refusées ; hors de la partition, pas un octet n'a changé (sommes "
              f"avant et après : {sums[0][:16]}… et {sums[1][:16]}…)"
              + (" ; pilote NVMe tué, relancé, retrouvé par les deux relais, table relue"
                 if variant == "partition-mort" else "")
              + (" ; victime morte pendant son écriture de 1 Mio, écriture menée à son terme "
                 "et retrouvée dans l'image, réponse sans destinataire, fenêtres de la victime "
                 "défaites par les deux relais" if victim else ""))
    else:
        print(f"essai-pilotes ({variant}) : rien d'accordé par le relais d'écriture ("
              + ("partition d'un autre type" if variant == "partition-autre-type"
                 else "table falsifiée, la partition chevauche la suivante")
              + "), le témoin n'a rien pu écrire, image inchangée")
    for line in log.splitlines():
        if line.startswith(("nvme: ", "disk: ", "partition: ", "witness: partition",
                            "witness: no partition", "victim: ", "init: ")):
            print("  " + line)
    return 0


SILENT_VARIANTS = ("gestionnaire-muet", "gestionnaire-mort", "disque-muet",
                   "gestionnaire-muet-gpu", "gestionnaire-muet-wifi")
# Échéances des appels, en ms (`REGISTRY_TIMEOUT_NS`, `DRIVER_TIMEOUT_NS`),
# et ce qu'un client peut attendre au-delà, réveil compris, sans KVM et
# machine chargée.
REGISTRY_DEADLINE_MS = 5_000
DRIVER_DEADLINE_MS = 10_000
DEADLINE_SLACK_MS = 2_500
# Les clients du gestionnaire dans chaque image, et ce que chacun ajoute.
MANAGER_CLIENTS = {
    "gestionnaire-muet": (("inventory", ""), ("xhci", ""), ("nvme", ", serving no disk"),
                          ("net", ", serving none"), ("witness", "")),
    "gestionnaire-muet-gpu": (("inventory", ""), ("xhci", ""), ("nvme", ", serving no disk"),
                              ("gpu", ", serving none"), ("witness", "")),
    "gestionnaire-muet-wifi": (("wifi", ", serving none"),),
}
MANAGER_CLIENTS["gestionnaire-mort"] = MANAGER_CLIENTS["gestionnaire-muet"]


def silences(log: str, who: str, whom: str, tail: str) -> tuple[list[int], int]:
    """Les durées des lignes « muet » de `who` vers `whom`, et le nombre
    de ses lignes « parti »."""
    muted = [int(found.group(1)) for found in re.finditer(
        rf"^{who}: {whom} does not answer after (\d+) ms{re.escape(tail)}\r?$", log, re.M)]
    gone = len(re.findall(rf"^{who}: {whom} is gone{re.escape(tail)}\r?$", log, re.M))
    return muted, gone


def check_silent(esp: pathlib.Path, work: pathlib.Path, variant: str) -> int:
    """Un serveur muet ou tué : ses clients ne l'attendent pas sans fin.

    Variantes `gestionnaire-muet` et `gestionnaire-mort` (manifeste
    `pilotes`, gestionnaire construit avec `essai-muet` ou `essai-mort`,
    témoin avec `sans-gestionnaire`) : le gestionnaire de périphériques ne
    reçoit plus rien après le parcours du PCI, ou sort pour de bon au
    premier appel (`init` ne le relance pas). L'inventaire, les pilotes
    xHCI, NVMe et virtio-net et le témoin le disent chacun **une fois** au
    journal : muet, après l'échéance de leur appel, mesurée par eux (de 5 s
    à 5 s plus la marge) ; tué, « is gone », et jamais « does not
    answer ». Le pilote PS/2, qui ne lui demande rien, sert toujours le
    témoin. `gestionnaire-muet-gpu` (manifeste `gpu`) ajoute le pilote
    virtio-gpu, `gestionnaire-muet-wifi` (manifeste `wifi`, sans clavier ni
    témoin) le pilote Wi-Fi, chacun une fois, à l'échéance.

    Variante `disque-muet` (manifeste `partition`, pilote NVMe construit
    avec `ecriture` et `essai-muet`) : le pilote décrit le disque puis ne
    reçoit plus rien. Chacun des deux relais le dit une fois, après
    l'échéance (10 s, mesurée par lui), ne sert aucun disque, le témoin n'a
    ni disque ni partition, et l'image du disque ne change pas d'un
    octet."""
    disk = variant == "disque-muet"
    wifi = variant == "gestionnaire-muet-wifi"
    image = partition_image(work, "partition") if disk else None
    before = image.read_bytes() if image else b""
    machine = Machine(esp, work,
                      drives=(f"file={image},if=none,id=disque,format=raw",) if disk else (),
                      devices=(f"nvme,serial={DISK_SERIAL},drive=disque",) if disk else ())
    try:
        machine.refused = ["witness: FAILED", "panic", "restarting"]
        if disk:
            machine.expect(rf"^nvme: {DISK_BLOCKS} blocks of 512 bytes, 8 MiB, writable$")
            machine.expect(r"^nvme: mute, by the scenario$")
            clients = (("disk", "driver", ""), ("partition", "driver", ""))
            lines = (r"^partition: nothing granted, no disk yet$", r"^witness: no disk$",
                     r"^witness: no partition granted$",
                     r"^witness: disk inventory read, 0 lines$")
        else:
            if variant == "gestionnaire-mort":
                machine.expect(r"^devmgr: killed by the scenario$")
                machine.expect(r"^init: devmgr exited \(3\), not restarted$")
            else:
                machine.expect(r"^devmgr: mute, by the scenario$")
            clients = tuple((who, "device manager", tail) for who, tail in MANAGER_CLIENTS[variant])
            lines = ()
        dead = variant == "gestionnaire-mort"
        for who, whom, tail in clients:
            machine.expect(rf"^{who}: {whom} " + ("is gone" if dead else r"does not answer after \d+ ms")
                           + re.escape(tail) + "$")
        for line in lines:
            machine.expect(line)
        if not wifi:
            # Les autres services vivent : le clavier et la souris passent.
            machine.expect(r"^witness: present keyboard pointer$")
            check_input(machine)
        else:
            # Rien après : le pilote ne redit pas, ne réessaie pas.
            time.sleep(2)
        log = machine.log()
        deadline = DRIVER_DEADLINE_MS if disk else REGISTRY_DEADLINE_MS
        waited = []
        for who, whom, tail in clients:
            muted, gone = silences(log, who, whom, tail)
            # Chacun une fois, et du bon genre : muet ou parti.
            if (len(muted), gone) != ((0, 1) if dead else (1, 0)):
                raise SystemExit(f"{who} : {len(muted)} lignes « does not answer » et {gone} "
                                 f"« is gone », attendu {'0 et 1' if dead else '1 et 0'}\n{log[-3000:]}")
            for ms in muted:
                if not deadline <= ms <= deadline + DEADLINE_SLACK_MS:
                    raise SystemExit(f"{who} : a attendu {ms} ms, échéance de {deadline} ms "
                                     f"(marge {DEADLINE_SLACK_MS} ms)\n{log[-3000:]}")
                waited.append(f"{who} {ms} ms")
        # Gestionnaire muet ou tué : rien n'est confié. Pilote muet : rien
        # n'est accordé pour l'écriture.
        refused = ["FAILED", "panic", "restarting",
                   "granted for writing" if disk else "given to class"]
        for line in refused:
            if line in log:
                raise SystemExit(f"« {line} » dans le journal\n{log[-3000:]}")
    finally:
        machine.close()
    if image and image.read_bytes() != before:
        raise SystemExit("l'image du disque a changé : quelque chose y a écrit")
    said = ", ".join(waited) if waited else "chacun « is gone », une fois"
    print(f"essai-pilotes ({variant}) : "
          + ("pilote NVMe muet, chaque relais le dit une fois à l'échéance et ne sert rien, "
             "image inchangée" if disk else
             "gestionnaire " + ("tué, non relancé" if dead else "muet")
             + ", chaque client le dit une fois sans l'attendre")
          + f" ({said})" + ("" if wifi else " ; clavier et souris servis"))
    return 0


def check_network(esp: pathlib.Path, work: pathlib.Path) -> int:
    """Une carte virtio-net moderne à côté de l'e1000e de chaque machine :
    le pilote passe l'e1000e, garde la carte virtio, la met en service, et
    le témoin, seul client, y fait passer une requête ARP à laquelle la
    passerelle de l'émulateur répond. Réseau de l'émulateur isolé de
    l'hôte (`restrict=on`)."""
    machine = Machine(esp, work, netdevs=("user,id=net1,restrict=on",),
                      devices=("virtio-net-pci,disable-legacy=on,netdev=net1,romfile=,"
                               "mac=52:54:00:12:34:56",))
    try:
        machine.refused = ["witness: FAILED", "net: FAILED", "panic"]
        machine.expect(r"^devmgr: chip table read, 4 chip rights$")
        machine.expect(r"^devmgr: [0-9a-f]{2}:[0-9a-f]{2}\.\d given to class 02\.00\.00, ")
        # Le droit d'une puce Ethernet absente : ni la carte virtio, ni
        # l'e1000e de la machine, de la même classe.
        machine.expect(r"^witness: registry gives no card of another maker$")
        machine.expect(r"^net: virtio-net at [0-9a-f]{2}:[0-9a-f]{2}\.\d, "
                       r"address 52:54:00:xx:xx:xx, link up$")
        machine.expect(r"^witness: network card 52:54:00:xx:xx:xx, the scenario's, link up$")
        machine.expect(r"^witness: network ARP answered by 52:55:0a:xx:xx:xx$")
        print("réseau : carte virtio-net confiée au pilote, ARP aller et retour ; "
              "aucune carte de la classe confiée au droit d'une autre puce")
        return 0
    finally:
        machine.close()


def check_network_death(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`reseau-mort` (`quartz-netd/essai-mort`) : le pilote virtio-net meurt
    à la première trame que le témoin lui confie, sans répondre ; le
    témoin voit son appel échouer, le superviseur relance le pilote, qui
    réclame de nouveau la carte, et le témoin rouvre la carte et reçoit la
    réponse ARP. Un seul lancement de plus, une seule mort."""
    machine = Machine(esp, work, netdevs=("user,id=net1,restrict=on",),
                      devices=("virtio-net-pci,disable-legacy=on,netdev=net1,romfile=,"
                               "mac=52:54:00:12:34:56",))
    try:
        machine.refused = ["witness: FAILED", "panic"]
        card = r"^net: virtio-net at [0-9a-f]{2}:[0-9a-f]{2}\.\d, address 52:54:00:xx:xx:xx, link up$"
        first = machine.expect(card)
        died = machine.expect(r"^net: FAILED killed by the scenario$", first.end())
        machine.expect(r"^witness: network driver lost, opening the card again$", died.end())
        again = machine.expect(card, died.end())
        machine.expect(r"^witness: network ARP answered by 52:55:0a:xx:xx:xx$", again.end())
        log = machine.log()
        if log.count("net: FAILED") != 1 or len(re.findall(card.replace("$", "\r?$"), log, re.M)) != 2:
            raise SystemExit(f"reseau-mort : une mort et deux lancements attendus\n{log[-3000:]}")
        print("reseau-mort : pilote tué à la première trame, relancé, carte réclamée de nouveau ; "
              "le témoin rouvre la carte et reçoit la réponse ARP")
        return 0
    finally:
        machine.close()


def check_network_refused(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`reseau-refus` (`quartz-netd/essai-refus`) : la mise en service de la
    carte virtio-net échoue une fois ses files et sa mémoire DMA en place.
    Le pilote la remet à zéro, elle le confirme, et tout est rendu ; il
    reste en vie, sans carte. Sous IOMMU, le domaine de la carte est rendu
    aussi : la mémoire n'est pas restée projetée ou tenue."""
    machine = Machine(esp, work, netdevs=("user,id=net1,restrict=on",),
                      devices=("virtio-net-pci,disable-legacy=on,netdev=net1,romfile=,"
                               "mac=52:54:00:12:34:56",))
    try:
        machine.refused = ["net: FAILED", "panic", "mapping not removed", "memory kept"]
        refused = machine.expect(
            r"^net: card at [0-9a-f]{2}:[0-9a-f]{2}\.\d refused \(does not start\)$")
        machine.expect(r"^net: refused card reset, its memory returned$", refused.end())
        print("reseau-refus : carte refusée en marche, remise à zéro confirmée, mémoire rendue")
        return 0
    finally:
        machine.close()


def config_writes(trace: str, card: str, start: str) -> tuple[int, int]:
    """Écritures dans l'espace de configuration de la fonction `card`
    (`00:01.0`), avant et après que le port série a émis `start`. La trace
    de QEMU porte les deux dans l'ordre où elles ont eu lieu. Il y écrit un octet du
    port série « write addr 0x00 val 0x64 » (lu dans ses sources de la 8.0 à la 10.2.1,
    vu sur la 8.2.2), puis « [0x00] <- 0x64 » (depuis la 11.0)."""
    before = after = 0
    said, started = "", False
    for line in trace.splitlines():
        if "serial_write " in line and not started:
            port = re.search(r"serial_write (?:\[|write addr )(0x[0-9a-f]+)(?:\] <-| val) (0x[0-9a-f]+)$",
                             line)
            if port and int(port[1], 16) == 0:
                said = (said + chr(int(port[2], 16)))[-len(start):]
                started = said == start
        elif "pci_cfg_write " in line and f" {card} " in line:
            before, after = before + (not started), after + started
    if not started:
        raise SystemExit(f"trace de QEMU : « {start} » n'y est pas")
    return before, after


for written in ("serial_write write addr 0x{:02x} val 0x{:02x}", "serial_write [0x{:02x}] <- 0x{:02x}"):
    wrote = "pci_cfg_write VGA 00:01.0 @0x4 <- 0x7"
    ok = "\n".join([wrote, written.format(1, 0x6b), *(written.format(0, ord(c)) for c in "ok"), wrote, wrote])
    assert config_writes(ok, "00:01.0", "ok") == (1, 2), written


def check_intel_display(esp: pathlib.Path, work: pathlib.Path, name: str) -> int:
    """`igd-absente`, `igd-leurre` et `igd-adoption` (manifeste `igd`) :
    aucune machine d'essai n'a la carte Intel ; l'examen en lecture seule
    n'écrit rien, le dit, et l'écran du micrologiciel reste au pixel près ce
    qu'il était.

    `igd-absente` : la carte VGA de QEMU, de la même classe, n'est pas
    donnée à son droit par puce. `igd-leurre` (image construite avec
    QUARTZ_IGD_LEURRE=1) : elle l'est, et le gestionnaire livré la refuse
    sans lire un seul de ses registres : elle n'est pas d'Intel.
    `igd-adoption` (de plus, `quartz-devmgr/essai-adoption` et
    `quartz-igdd/essai-ecriture`) : le gestionnaire l'adopte ; le noyau
    refuse au service une projection en écriture, et l'examen s'arrête à la
    version de l'affichage ; puis le service tente d'écrire dans un registre
    par la projection de l'examen lui-même, et la faute de page l'arrête.

    `igd-repetition-refus` (manifeste `igd-repetition`, répétition sans la carte feinte) : une
    carte adoptée qui n'est pas 8086:7d55 est refusée avant que quiconque en reçoive un registre.

    `igd-reprise` (manifeste et construction d'essai `igd-reprise`, même
    adoption) : la carte de QEMU n'est pas d'Intel. Le
    gestionnaire ne lance pas le fil de l'écran, le dit, et le pilote d'essai s'abstient
    avant toute écriture. La reprise elle-même ne s'essaie que sur la carte
    simulée de `quartz-igd`.

    Ce qui est prouvé de l'écriture des registres est donc qu'aucune ne peut
    passer par cette projection, la seule du service ; QEMU n'en compte pas.

    Partout, rien n'est écrit dans l'espace de configuration de la carte
    VGA, d'après QEMU lui-même : un écran allumé s'y éteindrait."""
    said = {
        "igd-absente": [r"^igd: no supported card$"],
        "igd-leurre": [
            r"^devmgr: 00:01\.0 refused \(display card not supported, left as it is\)$",
            r"^igd: card not examined \(refused by the device manager\)$",
        ],
        "igd-adoption": [
            r"^devmgr: 00:01\.0 given to class 03\.00\.00, no interrupt$",
            r"^igd: trial: write mapping refused by the kernel$",
            r"^igd: card at 00:01\.0, dry run, registers lent read-only$",
            r"^igd: GMD_ID_DISPLAY=0x[0-9a-f]{8}$",
            r"^igd: screen not understood \((?:display version not supported|registers do not answer)\)$",
            r"^igd: verdict: would abstain \(.+\)$",
            r"^igd: dry run finished, card not written by this driver$",
            r"^igd: trial: writing a register through the lent mapping$",
        ],
        "igd-repetition-refus": [
            r"^devmgr: 00:01\.0 refused \(rehearsal is for card 8086:7d55 only\)$",
            r"^igd: card not examined \(refused by the device manager\)$",
        ],
        "igd-reprise": [
            r"^devmgr: 00:01\.0 given to class 03\.00\.00, no interrupt$",
            r"^devmgr: 00:01\.0 not opened for writing \(not an Intel display card\)$",
            r"^igd: verdict: would abstain \((?:display version not supported|registers do not answer)\)$",
            r"^igd: dry run finished, card not written by this driver$",
            # Le verdict du passage à blanc est celui de la reprise.
            r"^igd: takeover: not tried, nothing written "
            r"\((?:display version not supported|registers do not answer)\)$",
        ],
    }[name]
    traced = work / "qemu.trace"
    machine = Machine(esp, work, extra=("-trace", "pci_cfg_write", "-trace", "serial_write",
                                        "-D", str(traced)))
    try:
        machine.refused = ["FAILED", "panic", "GRANTED", "PASSED", "card changed",
                           "OPENED FOR WRITING"]
        machine.expect(r"^devmgr: chip table read, 4 chip rights$")
        machine.expect(r"^fb: screen \d+x\d+ ready$")
        for line in said:
            last = machine.expect(line)
        # Après l'écriture tentée, seule une faute de page termine le service.
        ended = machine.expect(r"^init: igd ended$", last.end())
        # Dernière ligne du noyau, elle aussi à l'écran : entre les deux
        # captures, elle passerait pour un écran changé.
        machine.expect(r"^kernel: idle, every thread waiting without deadline$", ended.end())
        # Le noyau écrit une ligne sur le port série avant de la peindre : sans KVM, la
        # capture d'avant est tombée entre les deux. Un écran encore en train de se peindre
        # est attendu, cinq secondes au plus.
        before = machine.screen(work / "avant.ppm")
        for _ in range(10):
            time.sleep(0.5)
            painted, before = before, machine.screen(work / "avant.ppm")
            if painted == before:
                break
        time.sleep(2)
        after = machine.screen(work / "apres.ppm")
        if before != after or not any(before[2]):
            raise SystemExit(f"{name} : l'écran a changé, ou il est noir")
        early, late = config_writes(traced.read_text(errors="replace"), "00:01.0",
                                    "devmgr: chip table read")
        if not early or late:
            raise SystemExit(f"{name} : {late} écritures dans la configuration de la carte "
                             f"allumée (et {early} du micrologiciel)")
        print(f"{name} : l'examen se termine, l'écran {after[0]}x{after[1]} du micrologiciel est "
              "inchangé, aucune écriture dans la configuration de la carte "
              f"({early} par le micrologiciel, avant)")
        return 0
    finally:
        machine.close()


def check_rehearsal(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`igd-repetition` (manifeste du même nom, `essai-carte-feinte` au gestionnaire et au
    pilote) : la reprise à blanc jouée en entier par les deux vrais services, sur une carte
    Intel feinte : ses registres et sa table sont calculés d'après l'heure.

    **Vrai** : les deux programmes, leurs messages, la mémoire prêtée puis reprise par le
    noyau et effacée, la pile. **Feint** : la carte, et son DMA dit confiné. Les durées
    d'un rafraîchissement sont celles de la carte feinte ; aucune ne vaut pour une vraie."""
    machine = Machine(esp, work, extra=("-vga", "std"))
    try:
        machine.refused = ["FAILED", "panic", "OPENED FOR WRITING", "not opened", "NOT given back",
                           "images not lent", "abandon", "driver silent"]
        last = None
        for line in (
            r"^devmgr: rehearsal: place to prove: chip 0x1111, 109051904 usable bytes of stolen memory$",
            r"^devmgr: rehearsal: firmware image at 0 in stolen memory, 2250 pages; judged in \d+ us$",
            r"^devmgr: rehearsal: stolen memory not read, feigned card$",
            r"^devmgr: 00:01\.0 judged, trial build: REHEARSAL, card only read, nothing written to it$",
            r"^igd: verdict: registers allow a takeover \(address table not read\)$",
            r"^devmgr: two images lent, erased$",
            r"^igd: takeover: REHEARSAL, nothing shown, screen unchanged for 10 s$",
        ):
            last = machine.expect(line)
        played = machine.expect(r"^igd: takeover: (\d+) images rehearsed, card read and never written$", last.end())
        machine.expect(r"^devmgr: 00:01\.0 rehearsal: screen and address table given back, "
                       r"images taken back and erased$")
        times = machine.expect(r"^devmgr: takeover: images ready in (\d+) us, (\d+) shown, longest (\d+) us$")
        stack = machine.expect(r"^devmgr: takeover: given back in (\d+) us; screen thread stack, (\d+) bytes used$")
        machine.expect(r"^devmgr: rehearsal: ready and given back timed in ordinary memory, NOT stolen memory$")
        machine.expect(r"^igd: takeover: screen given back$")
        machine.expect(r"^init: igd ended$")
        images = int(played.group(1))
        ready, shown, longest = map(int, times.groups())
        if not (ready and longest and int(stack.group(1))):
            raise SystemExit("igd-repetition : une durée nulle")
        # Dix secondes à soixante images par seconde au plus. Sans KVM, leur nombre ne dit
        # que la vitesse de l'hôte : les deux images montrées suffisent.
        if images != shown or not (20 if machine.kvm else 2) <= images <= 620:
            raise SystemExit(f"igd-repetition : {images} images au pilote, {shown} au gestionnaire")
        if not 1024 < int(stack.group(2)) < 32 << 10:
            raise SystemExit(f"igd-repetition : pile de {stack.group(2)} octets")
        print(f"igd-repetition : {images} images à blanc, la plus longue {longest} us, rendu en "
              f"{stack.group(1)} us, pile {stack.group(2)} octets")
        return 0
    finally:
        machine.close()


# Un tiers ne dit les bornes de son attente qu'à partir de là : une tranche de processeur.
LONG_US = 20_000
REVOCATION_MACHINE = ("-vga", "std", "-global", "VGA.vgamem_mb=128", "-device", "e1000")
RECALLED = r"^devmgr: revocation trial: memory taken back in (\d+) us, from (\d+) to (\d+) us$"


def third_party(machine: "Machine", until: int) -> tuple[list[tuple[int, ...]], list[tuple[int, ...]]]:
    """Les périodes du tiers jusqu'à `until`, contiguës (réponses, début, fin, plus long
    temps sans réponse), et chacun de ses temps sans réponse de `LONG_US` ou plus. Le
    tiers en dit le compte : une ligne perdue par le journal est une faute."""
    head = "^inventory: revocation trial: "
    period = head + (r"(\d+) answers from (\d+) to (\d+) us, (\d+) us apart at most, (\d+) long$")
    periods, gaps, seen = [], [], 0
    while not periods or periods[-1][2] < until:
        found = machine.expect(period, seen)
        *numbers, long = map(int, found.groups())
        lines = re.findall(head + r"no answer from (\d+) to (\d+) us\r?$",
                           machine.log()[seen:found.start()], re.M)
        if len(lines) != long:
            raise SystemExit(f"tiers : {len(lines)} attentes au journal, {long} annoncées")
        periods.append(tuple(numbers))
        gaps += [tuple(map(int, line)) for line in lines]
        seen = found.end()
    if any(a[2] != b[1] for a, b in zip(periods, periods[1:])):
        raise SystemExit(f"tiers : périodes non contiguës : {periods}")
    return periods, gaps


def silent(gaps: list[tuple[int, ...]], since: int, until: int) -> int:
    """Le plus long temps sans réponse à l'intérieur de `since`-`until`, `LONG_US` si
    aucun ne passe ce seuil. S'il est plus court que l'intervalle, une réponse au moins
    y est arrivée."""
    return max([LONG_US, *(min(stop, until) - max(start, since) for start, stop in gaps)])


def check_revocation(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`igd-revocation` (manifeste du même nom, `essai-revocation` du
    gestionnaire, du pilote et de l'inventaire) : la fin d'un prêt, jouée par le
    vrai noyau sur la mémoire de la carte VGA de QEMU, déguisée en carte Intel.

    Un fil du pilote y écrit sans cesse et ne demande rien. À l'échéance, le noyau
    la lui reprend, et l'écriture suivante est une faute de page. Le pilote, vivant,
    s'entend refuser l'écran, touche encore à la mémoire et en meurt. Le
    gestionnaire l'efface et la relit. QEMU lit la même mémoire de l'extérieur : pleine avant, à zéro après,
    et encore deux secondes plus tard. Un tiers interroge le gestionnaire tout du
    long. L'écran et la table d'adresses sont feints. Les durées sont celles
    d'une mémoire de QEMU, pas d'une carte."""
    place, size = 64 << 20, 2 * 3840 * 2160 * 4
    # `-global` seul retire la carte par défaut. Plusieurs processeurs : sur un
    # seul, le tiers attend surtout son tour derrière le pilote, qui l'occupe.
    machine = Machine(esp, work, cores=4, extra=REVOCATION_MACHINE)
    try:
        machine.refused = ["FAILED", "REFUSED", "panic", "OPENED FOR WRITING", "igd crashed, "]
        harassed = machine.expect(
            r"^igd: revocation trial: (\d+) requests without a pause from (\d+) to (\d+) us$")
        filled = machine.expect(
            r"^igd: revocation trial: memory filled, writing on without a word$")
        base = vga_memory(machine) + place
        before = physical(machine, work / "avant.bin", base, size)
        if 0 in memoryview(before).cast("Q"):
            raise SystemExit("igd-revocation : mot à zéro dans la mémoire que le pilote a remplie")
        if "memory taken back" in machine.log():
            raise SystemExit("igd-revocation : reprise avant la capture d'avant, rien n'est montré")
        # Chaque ligne ne peut s'écrire qu'une fois la précédente écrite : le
        # gestionnaire dit la reprise réussie avant de répondre au pilote, qui dit sa
        # réponse avant de toucher la mémoire, et `init` ne dit la faute qu'ensuite.
        # « crashed at » : une faute du processeur, à une instruction du programme.
        # Sauf après une attente abandonnée (deux secondes, vu en émulation pure sur deux
        # cœurs) : le pilote a déjà sa réponse, et la reprise peut finir entre deux essais ; la
        # faute précède alors la ligne du gestionnaire.
        taken = machine.expect(RECALLED, filled.end())
        waits = attempts(machine, filled.end(), taken.start())
        alive = machine.expect(
            r"^igd: revocation trial: page fault there, loan over, touching it again$",
            filled.end() if waits else taken.end())
        crashed = machine.expect(r"^init: igd (.*)\n", filled.end())
        if crashed.start() < alive.end():
            raise SystemExit("igd-revocation : le pilote est mort avant de voir la reprise")
        if not re.fullmatch(r"crashed at 0x[0-9a-f]+, restarting\r?", crashed[1]):
            raise SystemExit(f"igd-revocation : fin du pilote sans faute : {crashed[1]}")
        words = size // 8
        spent = machine.expect(
            rf"^devmgr: revocation trial: {words} words of {words} erased and read back in "
            r"(\d+) us, the first (\d+) in (\d+) us$", taken.end())
        steps = machine.expect(
            r"^devmgr: revocation trial: steps (\d+), from (\d+) to (\d+) us$", spent.end())
        if int(steps[1]) != -(-size // (256 << 10)):
            raise SystemExit(f"igd-revocation : {steps[1]} tranches")
        machine.expect(
            r"^devmgr: revocation trial: loan over, memory taken back and erased$", steps.end())
        deep = int(machine.expect(
            r"^devmgr: revocation trial: screen thread stack, (\d+) bytes used$", steps.end())[1])
        print(f"igd-revocation : pile du fil de l'écran, {deep} octets sur {64 << 10}")
        if not 0 < deep < 16 << 10:
            raise SystemExit("igd-revocation : pile du fil de l'écran presque pleine, ou pas mesurée")
        # Lu avant de capturer la mémoire, ce qui fige la machine.
        begin, end = int(steps[2]), int(steps[3])
        # La reprise entière, de la première demande.
        since, until = waits[0][1] if waits else int(taken[2]), int(taken[3])
        recalled = until - since
        periods, gaps = third_party(machine, end)
        calls, first, last = map(int, harassed.groups())
        if not periods[0][1] < first < last < since < until <= begin:
            raise SystemExit("igd-revocation : phases dans le désordre, ou pas toutes couvertes")
        # Les périodes entières du harcèlement : dans la première, le pilote projetait
        # encore ses pages.
        harassing = [gap for _, start, stop, gap in periods if start >= first and stop <= last]
        if not harassing:
            raise SystemExit("igd-revocation : aucune période du tiers entière dans le harcèlement")
        for what, silence, most, enough in (
                ("harcèlement, par demande", max(harassing), (last - first) // calls // 2, True),
                ("reprise", silent(gaps, since, until), min(recalled, RECALL_US) // 2,
                 recalled >= 100_000),
                # Aussi courte que deux tranches de processeur : une réponse au moins.
                ("effacement", silent(gaps, begin, end), end - begin, end - begin > LONG_US)):
            # Une machine rapide n'est pas en faute : `igd-enlisement` impose sa durée.
            if not enough:
                print(f"igd-revocation : {what} : trop court, l'attente du tiers N'EST PAS JUGÉE")
                continue
            print(f"igd-revocation : {what} : le tiers attend {silence} us au plus, admis {most}")
            if silence >= most:
                raise SystemExit(f"igd-revocation : le tiers attend l'écran : {what}")
        after = physical(machine, work / "apres.bin", base, size)
        # Relancé, il redemande la mémoire : elle ne se prête pas deux fois.
        machine.expect(r"^igd: revocation trial: nothing lent, refused with status 3$", crashed.end())
        time.sleep(2)
        if any(after) or any(physical(machine, work / "apres.bin", base, size)):
            raise SystemExit("igd-revocation : la mémoire n'est pas effacée, vue de QEMU")
        print(f"igd-revocation : {size >> 10} Kio repris en {recalled} us à un pilote qui y écrivait, "
              "faute de page, puis mort après la reprise ; à zéro vu de QEMU ; effacer et relire "
              f"{int(spent[2]) >> 7} Kio en {spent[3]} us, tout en {spent[1]} us et {steps[1]} "
              f"tranches ; {calls} demandes sans pause")
        return 0
    finally:
        machine.close()


def check_revocation_refused(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`igd-revocation-refus` : la même image, une carte VGA de 64 Mio. Ce qui
    serait prêté commence où sa mémoire finit : rien ne l'est. Le refus d'une
    vraie carte Intel, que QEMU n'a pas, s'essaie sur l'hôte (`quartz-pci`,
    `tests/leurre.rs`)."""
    machine = Machine(esp, work,
                      extra=("-vga", "std", "-global", "VGA.vgamem_mb=64", "-device", "e1000"))
    try:
        machine.refused = ["FAILED", "panic", "OPENED FOR WRITING", "memory filled",
                           "screen and address table feigned"]
        refused = machine.expect(
            r"^devmgr: revocation trial: REFUSED, not enough memory of QEMU's VGA card$")
        machine.expect(r"^igd: revocation trial: nothing lent, refused with status 5$", refused.end())
        time.sleep(1)
        machine.expect(r"^inventory: revocation trial: \d+ answers", refused.end())
        print("igd-revocation-refus : carte de 64 Mio, rien n'est prêté ni écrit")
        return 0
    finally:
        machine.close()


def check_reclaimed(esp: pathlib.Path, work: pathlib.Path, name: str) -> int:
    """La même image, `quartz-devmgr` construit avec `essai-engagement` : la carte
    réclamée de nouveau pendant un prêt, une demande à l'ancienne porte étant admise. Le
    gestionnaire la retient avant son dernier contrôle, et l'écrit en mémoire ; le
    pilote ne réclame qu'après l'avoir lu, et la demande n'est relâchée que 100 ms après
    que la réclamation est comptée. La réponse à celle-ci doit arriver avant : elle n'a
    attendu ni la demande ni la reprise, qui vient ensuite. `igd-reclamation` (pilote : `essai-reclamation`) : la demande
    est de montrer une image ; `igd-emprunt` (`essai-emprunt`) : l'emprunt lui-même.

    La demande est refusée, comme toutes les suivantes, à l'ancienne porte (état 5) et à
    la neuve (état 3 : une étiquette qui n'est pas servie) ; la mémoire est effacée. Le pilote qui la tenait meurt d'y toucher."""
    place, size = 64 << 20, 2 * 3840 * 2160 * 4
    machine = Machine(esp, work, cores=4, extra=REVOCATION_MACHINE)
    try:
        machine.refused = ["FAILED", "REFUSED", "panic", "OPENED FOR WRITING"]
        held = machine.expect(r"^devmgr: revocation trial: request held from (\d+) to (\d+) us$")
        taken = machine.expect(RECALLED, held.end())
        machine.expect(r"^devmgr: revocation trial: loan over, memory taken back and erased$",
                       taken.end())
        claimed = machine.expect(r"^igd: revocation trial: card claimed again from (\d+) to (\d+) us, "
                                 r"held request and both doors refused$")
        # Tout à la même horloge.
        admitted, released = map(int, held.groups())
        began, end = map(int, claimed.groups())
        recalled, since, _ = map(int, taken.groups())
        if not admitted <= began <= end <= released <= since:
            raise SystemExit(f"{name} : demande retenue de {admitted} à {released}, carte réclamée "
                             f"de {began} à {end}, reprise à {since} us")
        if name == "igd-reclamation":
            crashed = machine.expect(r"^init: igd crashed at 0x[0-9a-f]+, restarting$", claimed.end())
            machine.expect(r"^igd: revocation trial: nothing lent, refused with status 3$",
                           crashed.end())
        else:
            machine.expect(r"^init: igd ended$", claimed.end())
        if any(physical(machine, work / "apres.bin", vga_memory(machine) + place, size)):
            raise SystemExit(f"{name} : la mémoire n'est pas effacée, vue de QEMU")
        print(f"{name} : demande admise, puis carte réclamée, accordée en {end - began} us, "
              f"{since - end} us avant une reprise de {recalled} us ; demande "
              "refusée, les deux portes aussi, à zéro vu de QEMU")
        return 0
    finally:
        machine.close()


def check_insistent(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`igd-insistance` (pilote : `essai-insistance`) : la carte réclamée sans cesse pendant
    22 s, trois fenêtres du compte. La première s'est ouverte à la réclamation du démarrage :
    15 de plus y sont servies, puis 16, puis 16, chacune ouverte 10 s après la précédente, les
    autres refusées, le pilote tient toujours sa carte, et un tiers est servi tout du
    long. Le compte des mises en service se lit aussi au journal du gestionnaire."""
    machine = Machine(esp, work, cores=4, extra=REVOCATION_MACHINE)
    try:
        machine.refused = ["FAILED", "REFUSED", "panic", "OPENED FOR WRITING"]
        first = machine.expect(r"^igd: revocation trial: first claimed from (\d+) to (\d+) us$")
        said = machine.expect(r"^igd: revocation trial: card claimed without a pause from (\d+) to "
                              r"(\d+) us, (\d+) served, (\d+) refused, still held$")
        begin, end, served, refused = map(int, said.groups())
        windows = [tuple(map(int, found)) for found in re.findall(
            r"^igd: revocation trial: window of (\d+) claims, open after (\d+) us, full at (\d+) us\r?$",
            machine.log()[:said.start()], re.M)]
        periods, gaps = third_party(machine, end)
        during = [period for period in periods if period[1] >= begin and period[2] <= end]
        given = len(re.findall(r"^devmgr: \S+ given to class 03\.00\.00", machine.log(), re.M))
        silence = silent(gaps, begin, end)
        rate = sum(period[0] for period in during) // max(len(during), 1)
        print(f"igd-insistance : {served} réclamations servies, {refused} refusées en "
              f"{(end - begin) // 1000} ms ; le tiers : {rate} réponses par seconde, attend "
              f"{max(period[3] for period in during)} us au plus")
        print("igd-insistance : fenêtres : " + ", ".join(
            f"{count} de {opened} à {full} us" for count, opened, full in windows))
        # La première, celle du démarrage, n'est pas de la boucle.
        if [window[0] for window in windows] != [15, 16, 16]:
            raise SystemExit("igd-insistance : seize réclamations par fenêtre attendues")
        if served != 47 or given != 48 or end - begin < 22_000_000:
            raise SystemExit(f"igd-insistance : {served} servies, {given} mises en service, "
                             f"{end - begin} us")
        # `open after` : le dernier refus, juste avant que la fenêtre ne s'ouvre. La première
        # s'ouvre entre les deux heures de la réclamation du démarrage.
        asked, granted = map(int, first.groups())
        second, third = windows[1][1], windows[2][1]
        late = tardy(machine)
        print(f"igd-insistance : réclamation du démarrage de {asked} à {granted} us")
        if not asked <= granted <= begin:
            raise SystemExit("igd-insistance : réclamation du démarrage mal datée")
        if not (asked + CLAIMS_US - late <= second <= granted + CLAIMS_US + late
                and abs(third - second - CLAIMS_US) <= late):
            raise SystemExit(f"igd-insistance : fenêtres ouvertes à {granted}, {second} et {third} us")
        hours = [hour for window in windows for hour in window[1:]]
        if hours != sorted(hours) or hours[-1] > end:
            raise SystemExit("igd-insistance : heures dans le désordre")
        if len(during) < 20 or silence > tardy(machine):
            raise SystemExit(f"igd-insistance : le tiers attend {silence} us, {len(during)} périodes")
        return 0
    finally:
        machine.close()


def reopenings(rows: list[tuple[str, int, int]]) -> list[int]:
    """Le temps d'une fenêtre à la suivante, d'après les séries servies (compte, première
    demandée, première servie). Un compte déjà servi dans la fenêtre ne l'est de nouveau que
    dans une autre. La première demande d'une série précède l'ouverture, sa réponse la suit :
    pas de tolérance, un temps trop court est une faute."""
    seen, opened, apart = set(), 0, []
    for count, asked, served in sorted(rows, key=lambda row: row[1]):
        if count in seen:
            apart.append(served - opened)
        if count in seen or not seen:
            seen, opened = set(), asked
        seen.add(count)
    return apart


def early(rows: list[tuple[str, int, int]]) -> bool:
    """Une fenêtre s'est-elle rouverte à moins de 10 s de la précédente, à l'arrondi près ?"""
    return any(apart < CLAIMS_US - 1 for apart in reopenings(rows))


def trials() -> int:
    """Le contrôle des fenêtres, sur des séries écrites à la main."""
    second = 1_000_000
    right = [("claim", 0, 5), ("take", 3 * second, 3 * second + 9), ("claim", 10 * second, 10 * second + 5),
             ("take", 10 * second + 5, 10 * second + 9), ("take", 20 * second, 20 * second + 9)]
    wrong = {
        "prises rouvertes à 9 s": [*right[:4], ("take", 19 * second, 19 * second + 9)],
        "réclamations rouvertes à 9 s": [right[0], right[1], ("claim", 9 * second, 9 * second + 5)],
        "deux séries de suite": [("pin", 0, 5), ("pin", 50, 60)],
        "prises rouvertes à 7 s, 10 s après d'autres": [("claim", 0, 5), ("take", 3 * second, 3 * second + 9),
                                                        ("take", 7 * second, 7 * second + 9)],
    }
    if early(right) or len(reopenings(right)) != 2:
        raise SystemExit(f"fenêtres : une suite juste est refusée : {reopenings(right)}")
    for name, rows in wrong.items():
        if not early(rows):
            raise SystemExit(f"fenêtres : {name}, admis : {reopenings(rows)}")
    print(f"fenêtres du registre : {len(wrong)} suites raccourcies refusées, la juste admise")
    return 0


def check_demands(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`igd-demandes` (second inventaire : `essai-demandes`) : un pilote tient la carte
    virtio-gpu de QEMU et demande sans cesse, jusqu'à la fenêtre suivante, ce qui coûte au
    gestionnaire : ses registres, sa mémoire DMA, les deux tour à tour, la coupure du bus,
    l'épingle de la plus grande image ; puis presque tout ensemble, réclamations comprises.
    Entre deux refus, chacune est servie **exactement** autant que le contrat le dit, et une
    fenêtre s'ouvre 10 s au moins après la précédente. Le pilote tient toujours sa carte ; un
    tiers garde le quart au moins de son débit."""
    # Par fenêtre, d'après `docs/design/protocoles.md` ; les prises ont un seul compte.
    limits = {"registers": 256, "dma": 256, "both": 256, "quiesce": 16, "pin": 64, "claim": 16}
    played = [("alone", name) for name in ("registers", "dma", "both", "quiesce", "pin")]
    played += [("together", name) for name in ("claim", "dma", "quiesce", "pin")]
    machine = Machine(esp, work, cores=4, extra=(*REVOCATION_MACHINE, "-device", "virtio-gpu-pci"))
    try:
        machine.refused = ["FAILED", "REFUSED", "NOT cut", "NOT attached", "panic", "crashed"]
        over = machine.expect(r"^demands: over, card still held$")
        log = machine.log()[:over.start()].replace("\r", "")
        counts = [(found[1], found[2], *map(int, found.groups()[2:])) for found in re.finditer(
            r"^demands: (\w+), (\w+): (\d+) served, (\d+) refused, (\d+) us at most, (\d+) us each$",
            log, re.M)]
        spans = [tuple(map(int, found)) for found in re.findall(
            r"^demands: (?:alone|together) from (\d+) to (\d+) us$", log, re.M)]
        rows = [(found[1], found[2], int(found[3]), int(found[4]), int(found[5]))
                for found in re.finditer(
            r"^demands: (\w+), (\w+): row of (\d+), first from (\d+) to (\d+) us$", log, re.M)]
        if [count[:2] for count in counts] != played or len(spans) != 6:
            raise SystemExit(f"igd-demandes : demandes jouées : {counts} {spans}")
        for phase, name, served, refused, *_ in counts:
            mine = [row for row in rows if row[:2] == (phase, name)]
            if (not mine or any(row[2] != limits[name] for row in mine)
                    or sum(row[2] for row in mine) != served or not refused):
                raise SystemExit(f"igd-demandes : {phase}, {name} : {served} servies, {refused} "
                                 f"refusées, séries {mine}, {limits[name]} attendues")
        # Une fenêtre au moins se rouvre par phase ; la première s'ouvre à la réclamation du début, et
        # les autres réclamations en ont vu deux.
        shared = {"registers": "take", "dma": "take", "both": "take"}
        opened = [(shared.get(row[1], row[1]), row[3], row[4]) for row in rows]
        if early(opened) or len(reopenings(opened)) < len(spans) or sum(row[0] == "claim" for row in opened) < 3:
            raise SystemExit(f"igd-demandes : fenêtres rouvertes après {reopenings(opened)} us : {opened}")
        periods, gaps = third_party(machine, spans[-1][1])

        def rate(since: int, until: int) -> int:
            during = [period for period in periods if period[1] >= since and period[2] <= until]
            if not during or not sum(period[0] for period in during):
                raise SystemExit(f"igd-demandes : le tiers n'est pas mesuré de {since} à {until} us")
            return sum(p[0] for p in during) * 1_000_000 // sum(p[2] - p[1] for p in during)

        # Une série d'épingles a fait attendre 186 ms sous l'IOMMU, 481 ms sans KVM.
        late = tardy(machine) if machine.kvm and not IOMMU else RECALL_US // 2
        names = [name for phase, name in played if phase == "alone"] + ["ensemble"]
        for name, (begin, end) in zip(names, spans):
            alone, kept = rate(begin - 3_000_000, begin), rate(begin, end)
            silence = silent(gaps, begin, end)
            said = [f"{count[1]} {count[2]} servies, {count[4]} us au plus, {count[5]} us chacune"
                    for count in (counts[5:] if name == "ensemble" else [counts[names.index(name)]])]
            print(f"igd-demandes : {name} : {' ; '.join(said)} ; le tiers : {kept} réponses par "
                  f"seconde, {alone} juste avant, attend {silence} us au plus")
            if 4 * kept < alone:
                raise SystemExit(f"igd-demandes : {name} : le tiers perd plus des trois quarts de son débit")
            if silence > late:
                raise SystemExit(f"igd-demandes : {name} : le tiers attend")
        return 0
    finally:
        machine.close()


NOT_YET = r"^devmgr: revocation trial: memory NOT taken back after (\d+) us, from (\d+) to (\d+) us$"
# Ce que le gestionnaire attend une reprise (`RECALL_NS`).
RECALL_US = 2_000_000
# L'écart entre la fin d'un essai et le début du suivant, au moins (`RETRY_NS`).
RETRY_US = 200_000
# La fenêtre du compte des réclamations (`CLAIMS_NS`).
CLAIMS_US = 10_000_000


def tardy(machine: "Machine") -> int:
    """Le retard admis d'un fil qui n'attend que son tour : deux tranches de processeur sous
    KVM ; le quart d'une attente sans, où deux cœurs pour quatre processeurs émulés ont
    donné 241 ms à un tiers et 139 ms à la fin d'une attente."""
    return 2 * LONG_US if machine.kvm else RECALL_US // 4


def unbounded(machine: "Machine", waits: list[tuple[int, ...]]) -> bool:
    """Une attente abandonnée l'a-t-elle été trop tôt, ou trop tard ? L'heure de la fin est lue
    après l'échéance, celle du début avant : pas de tolérance en dessous, à l'arrondi près."""
    return any(not RECALL_US - 1 <= wait[0] <= RECALL_US + tardy(machine) for wait in waits)


def attempts(machine: "Machine", since: int, until: int) -> list[tuple[int, ...]]:
    """Les essais où la reprise n'était pas faite, dits au journal entre ces deux places :
    durée, début, fin."""
    return [tuple(map(int, found.groups())) for found in
            re.finditer(NOT_YET.replace("$", r"\r?$"), machine.log()[since:until], re.M)]


def hurried(tries: list[tuple[int, ...]]) -> bool:
    """Deux essais se suivent-ils à moins de `RETRY_NS`, à l'arrondi près ?"""
    return any(later[1] - sooner[2] < RETRY_US - 1 for sooner, later in zip(tries, tries[1:]))


def check_long_recall(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`igd-projections` (pilote : `essai-projections`) : la mémoire prêtée projetée 1 601 fois.
    Le noyau met plus de deux secondes à la reprendre ; le fil de l'écran n'attend pas
    davantage, le dit, et recommence jusqu'à la voir reprise, puis efface. Un tiers est
    servi tout du long. Aucune lenteur n'est injectée : tout est le fait du pilote.

    Sans KVM, sur deux cœurs, la reprise a duré plus de 20 s : dix attentes bornées, puis le
    prêt abandonné, l'issue sûre. Elle n'est admise que là."""
    place, size = 64 << 20, 2 * 3840 * 2160 * 4
    machine = Machine(esp, work, cores=4, extra=REVOCATION_MACHINE, memory="1G")
    try:
        machine.refused = ["FAILED", "REFUSED", "panic", "OPENED FOR WRITING"]
        filled = machine.expect(r"^igd: revocation trial: memory filled, writing on without a word$")
        over = machine.expect(r"^devmgr: revocation trial: loan (over, memory taken back and erased"
                              r"|ABANDONED, images owed, asked for again)$", filled.end())
        waits = attempts(machine, 0, over.end())
        if over[1].startswith("ABANDONED"):
            longest = max(wait[0] for wait in waits)
            silence = silent(third_party(machine, waits[-1][2])[1], waits[0][1], waits[-1][2])
            print(f"igd-projections : reprise de plus de {len(waits)} attentes de {longest} us au "
                  f"plus, prêt abandonné ; le tiers attend {silence} us au plus")
            if machine.kvm or len(waits) != 10 or unbounded(machine, waits):
                raise SystemExit("igd-projections : prêt abandonné sous KVM, ou attente pas bornée")
            if silence > tardy(machine):
                raise SystemExit("igd-projections : le tiers attend la reprise")
            return 0
        taken = machine.expect(RECALLED, filled.end())
        crashed = machine.expect(r"^init: igd crashed at 0x[0-9a-f]+, restarting$", filled.end())
        recalled, _, until = map(int, taken.groups())
        since = waits[0][1] if waits else int(taken[2])
        _, gaps = third_party(machine, until)
        silence = silent(gaps, since, until)
        print(f"igd-projections : reprise en {until - since} us, {len(waits)} attentes abandonnées "
              f"({', '.join(str(wait[0]) for wait in waits)} us), la dernière de {recalled} us ; le "
              f"tiers attend {silence} us au plus")
        # La dernière finit avec la reprise, quand elle veut.
        if not waits:
            print("igd-projections : reprise en moins de deux secondes, aucune attente à juger ici")
        if unbounded(machine, waits) or recalled > RECALL_US + tardy(machine):
            raise SystemExit("igd-projections : une reprise n'a pas été bornée")
        if silence > tardy(machine):
            raise SystemExit("igd-projections : le tiers attend la reprise")
        machine.expect(r"^igd: revocation trial: nothing lent, refused with status 3$", crashed.end())
        if any(physical(machine, work / "apres.bin", vga_memory(machine) + place, size)):
            raise SystemExit("igd-projections : la mémoire n'est pas effacée, vue de QEMU")
        return 0
    finally:
        machine.close()


def check_bogged_recall(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`igd-enlisement` (gestionnaire et pilote : `essai-enlisement`) : une reprise qui finit
    après l'abandon. Dix attentes de deux secondes, puis le prêt est abandonné, la dette dite :
    rien n'est effacé sous le pilote, qui y écrit toujours. La reprise finit 10 s plus tard :
    le pilote meurt de sa faute de page, la mémoire est effacée, vue de QEMU. Il a redemandé la
    mémoire tout du long par sa première porte : rien n'est reprêté. Un tiers est servi tout du long."""
    place, size = 64 << 20, 2 * 3840 * 2160 * 4
    machine = Machine(esp, work, cores=4, extra=REVOCATION_MACHINE)
    try:
        never = ["FAILED", "REFUSED", "panic", "OPENED FOR WRITING"]
        # Avant l'abandon seulement.
        machine.refused = [*never, "memory taken back", "loan over, memory", "igd crashed",
                           "under way at last"]
        filled = machine.expect(r"^igd: revocation trial: memory filled, writing on without a word$")
        over = machine.expect(r"^devmgr: revocation trial: loan ABANDONED, images owed, asked for again$",
                              filled.end())
        waits = attempts(machine, 0, over.end())
        stopping = len(machine.log())
        before = physical(machine, work / "abandon.bin", vga_memory(machine) + place, size)
        running = len(machine.log())
        if len(waits) != 10 or unbounded(machine, waits) or hurried(waits):
            raise SystemExit(f"igd-enlisement : la reprise n'a pas été bornée : {waits}")
        if "under way at last" in machine.log() or 0 in memoryview(before).cast("Q"):
            raise SystemExit("igd-enlisement : la mémoire du pilote a été effacée sous lui")
        machine.refused = never
        started = machine.expect(r"^devmgr: revocation trial: recall under way at last$", over.end())
        taken = machine.expect(RECALLED, started.end())
        # L'écran feint est resté celui du micrologiciel : la table feinte se rend aussi.
        machine.expect(r"^devmgr: revocation trial: loan over, memory taken back and erased$",
                       taken.end())
        refused = machine.expect(r"^devmgr: revocation trial: loan asked again and refused, (\d+) times "
                                 r"owed, (\d+) times being erased$", taken.end())
        crashed = machine.expect(r"^init: igd crashed at 0x[0-9a-f]+, restarting$", started.end())
        machine.expect(r"^igd: revocation trial: nothing lent, refused with status 3$", crashed.end())
        # Après l'abandon, la même cadence, et plus d'attente : le fil de l'écran répond.
        tries = [*attempts(machine, 0, taken.start()), tuple(map(int, taken.groups()))]
        # Dix secondes de dette, une demande toutes les 200 ms : dix au moins, même lentes.
        if hurried(tries) or len(tries) < 20 or max(wait[0] for wait in tries[10:]) > tardy(machine):
            raise SystemExit(f"igd-enlisement : demandes trop rapprochées, trop rares ou pas bornées : {tries}")
        # Comptés par le prêteur, dans ces deux états : la porte d'origine est toujours servie, et
        # la mémoire n'est pas reprêtée. Le pilote relancé, lui, n'a plus de porte servie.
        if not int(refused[1]) or not int(refused[2]):
            raise SystemExit(f"igd-enlisement : emprunt jamais redemandé dans un état : {refused[0]}")
        since, until = waits[0][1], int(taken[3])
        gaps = third_party(machine, until)[1]
        # `physical` arrête la machine entière : du dernier essai dit avant, au second dit après
        # (le premier a pu commencer avant). Le reste se juge ; rien, si la reprise est venue
        # avant ce second essai : l'intervalle non jugé va alors jusqu'à elle.
        stopped = attempts(machine, 0, stopping)[-1][2]
        after = [*attempts(machine, running, taken.start()), tries[-1]]
        resumed = after[1][1] if len(after) > 1 else until
        silence = max(silent(gaps, since, stopped), silent(gaps, resumed, until))
        print(f"igd-enlisement : {len(waits)} attentes de {max(wait[0] for wait in waits)} us au plus, "
              f"prêt abandonné en {(waits[-1][2] - since) // 1000} ms ; {len(tries) - 10} demandes de "
              f"plus, mémoire reprise à {(until - since) // 1000} ms, puis à zéro vu de QEMU ; emprunt "
              f"refusé {refused[1]} fois pendant la dette, {refused[2]} pendant l'effacement ; le tiers "
              f"attend {silence} us au plus, non jugé pendant {(resumed - stopped) // 1000} ms (copie)")
        if silence > tardy(machine):
            raise SystemExit("igd-enlisement : le tiers attend la reprise")
        if any(physical(machine, work / "apres.bin", vga_memory(machine) + place, size)):
            raise SystemExit("igd-enlisement : la mémoire n'est pas effacée, vue de QEMU")
        if len(re.findall(RECALLED.replace("$", r"\r?$"), machine.log(), re.M)) != 1:
            raise SystemExit("igd-enlisement : la mémoire a été reprise plus d'une fois")
        return 0
    finally:
        machine.close()


def check_stained(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`igd-tache` (gestionnaire : `essai-tache`) : la mémoire est reprise, mais un mot ne se
    relit jamais à zéro : il reçoit vraiment autre chose, et QEMU l'y voit. Elle est
    effacée dix fois en entier, sans trou ni recouvrement, un mot et un seul manquant à chaque
    fois, puis le prêt est abandonné et la dette dite ; le pilote relancé n'en reçoit rien.

    Le pilote ne projette la mémoire que deux fois : aucune attente ne doit expirer, et les dix
    essais sont tous des effacements."""
    machine = Machine(esp, work, cores=4, extra=REVOCATION_MACHINE)
    words = 2 * 3840 * 2160 * 4 // 8
    try:
        machine.refused = ["FAILED", "REFUSED", "panic", "OPENED FOR WRITING", "taken back and erased"]
        taken = machine.expect(RECALLED)
        missed = machine.expect(rf"^devmgr: revocation trial: (\d+) words of {words} erased and read "
                                r"back in (\d+) us, the first \d+ in \d+ us$", taken.end())
        steps = machine.expect(r"^devmgr: revocation trial: steps \d+, from (\d+) to (\d+) us$",
                               missed.end())
        passes = machine.expect(r"^devmgr: revocation trial: (\d+) whole wipes, (\d+) with one word not "
                                r"at zero, (\d+) irregular$", steps.end())
        machine.expect(r"^devmgr: revocation trial: loan ABANDONED, images owed$", passes.end())
        whole, failed, irregular = map(int, passes.groups())
        waits = len(attempts(machine, 0, passes.end()))
        if (whole, failed, irregular, waits) != (10, 10, 0, 0):
            raise SystemExit(f"igd-tache : {whole} effacements entiers, {failed} manqués, {irregular} "
                             f"irréguliers, {waits} attentes expirées")
        # Dix essais, donc neuf écarts, entre la reprise et le début du dernier effacement.
        if int(taken[1]) > RECALL_US + tardy(machine) or int(steps[1]) - int(taken[3]) < 9 * (RETRY_US - 1):
            raise SystemExit(f"igd-tache : reprise en {taken[1]} us, finie à {taken[3]} us, dernier "
                             f"effacement à {steps[1]} us")
        held = memoryview(physical(machine, work / "apres.bin", vga_memory(machine) + (64 << 20),
                                   8 * words)).cast("Q")
        if held[words // 2] != 1 or sum(held) != 1:
            raise SystemExit("igd-tache : la tache n'est pas dans la mémoire, vue de QEMU")
        machine.expect(r"^igd: revocation trial: nothing lent, refused with status 3$", taken.end())
        if int(missed[1]) != words - 1:
            raise SystemExit(f"igd-tache : {missed[1]} mots à zéro sur {words}")
        if len(re.findall(RECALLED.replace("$", r"\r?$"), machine.log(), re.M)) != 1:
            raise SystemExit("igd-tache : la mémoire a été reprise plus d'une fois")
        spent = (int(steps[2]) - int(taken[3])) // 1000
        print(f"igd-tache : un mot sur {words} ne garde pas le zéro ; prêt abandonné {spent} ms après "
              f"la reprise, {whole} effacements entiers, le dernier en {missed[2]} us, rien n'est reprêté")
        return 0
    finally:
        machine.close()


def check_refused_by_kernel(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`igd-refus` (gestionnaire et pilote : `essai-refus`) : deux refus du noyau, vrais,
    provoqués. Le double de la mémoire à prêter, demandé avec un droit de trop : rien n'est
    prêté, la dérivée est fermée, et l'emprunt redemandé réussit. Puis la première reprise,
    demandée sans le droit de reprendre : essai manqué aussitôt, sans attendre deux secondes ;
    une suivante reprend, et la mémoire est effacée.

    Le pilote ne projette la mémoire que deux fois. Le refus et la reprise faite prennent deux
    des dix essais : huit attentes au plus peuvent expirer entre eux."""
    place, size = 64 << 20, 2 * 3840 * 2160 * 4
    machine = Machine(esp, work, cores=4, extra=REVOCATION_MACHINE)
    try:
        machine.refused = ["FAILED", "REFUSED", "panic", "OPENED FOR WRITING", "ABANDONED"]
        closed = machine.expect(r"^devmgr: revocation trial: duplicate refused for its rights, "
                                r"derived handle closed$")
        first = machine.expect(r"^devmgr: revocation trial: memory refused by the kernel$", closed.end())
        machine.expect(r"^igd: revocation trial: first loan refused, asking again$", first.end())
        filled = machine.expect(r"^igd: revocation trial: memory filled, writing on without a word$",
                                first.end())
        refused = machine.expect(r"^devmgr: revocation trial: recall refused by the kernel$",
                                 filled.end())
        missed = machine.expect(NOT_YET, filled.end())
        taken = machine.expect(RECALLED, missed.end())
        machine.expect(r"^init: igd crashed at 0x[0-9a-f]+, restarting$", refused.end())
        over = machine.expect(r"^devmgr: revocation trial: loan over, memory taken back and erased$",
                              taken.end())
        # Après le refus, une attente abandonnée l'est comme les autres : à deux secondes.
        waits = attempts(machine, missed.end(), over.end())
        if len(waits) > 8 or unbounded(machine, waits):
            raise SystemExit(f"igd-refus : attentes de {[wait[0] for wait in waits]} us")
        tries = [tuple(map(int, found.groups())) for found in (missed, taken)]
        tries[1:1] = waits
        if int(taken[1]) > RECALL_US + tardy(machine) or hurried(tries):
            raise SystemExit(f"igd-refus : essais {tries}")
        again = tries[1][1]
        if int(missed[1]) >= RECALL_US // 2:
            raise SystemExit(f"igd-refus : refus vu en {missed[1]} us, redemandé à {again} us")
        if any(physical(machine, work / "apres.bin", vga_memory(machine) + place, size)):
            raise SystemExit("igd-refus : la mémoire n'est pas effacée, vue de QEMU")
        print(f"igd-refus : prêt refusé par le noyau, puis accordé ; reprise refusée en {missed[1]} us, "
              f"redemandée {(again - int(missed[3])) // 1000} ms après, faite au bout de "
              f"{int(taken[3]) - again} us ; "
              "à zéro vu de QEMU")
        return 0
    finally:
        machine.close()


def check_manager_restarted(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`igd-relance` (la même image, gestionnaire et pilote construits avec
    `essai-relance`) : le gestionnaire meurt pendant le prêt, la mémoire pleine. Relancé, il ne sait pas ce
    qu'elle contient : rien n'est prêté."""
    place, size = 64 << 20, 2 * 3840 * 2160 * 4
    machine = Machine(esp, work, cores=4, extra=REVOCATION_MACHINE)
    try:
        machine.refused = ["igd: FAILED", "panic", "OPENED FOR WRITING"]
        filled = machine.expect(r"^igd: revocation trial: memory filled, killing the device manager$")
        killed = machine.expect(
            r"^devmgr: revocation trial: killed by the scenario, memory still lent$", filled.end())
        # Mort, relance, diagnostic, refus, dans cet ordre, et rien d'autre entre eux.
        ended = machine.expect(r"^init: devmgr exited \(4\), restarting$", killed.end())
        for said in ("devmgr: revocation trial: REFUSED, device manager restarted, memory "
                     "content unknown",
                     "igd: revocation trial: nothing lent, refused with status 5"):
            ended = machine.expect(r"^((?:igd|devmgr): revocation trial\b.*)\n", ended.end())
            if ended[1].strip() != said:
                raise SystemExit(f"igd-relance : « {ended[1].strip()} » au lieu de « {said} »")
        held = memoryview(physical(machine, work / "apres.bin", vga_memory(machine) + place, size))
        if 0 in held.cast("Q"):
            raise SystemExit("igd-relance : la mémoire n'était plus pleine, rien n'est montré")
        print("igd-relance : gestionnaire mort pendant le prêt, relancé ; la mémoire, encore pleine "
              "vue de QEMU, n'est pas reprêtée")
        return 0
    finally:
        machine.close()


def vga_memory(machine: Machine) -> int:
    """L'adresse physique de la mémoire de la carte VGA."""
    for bus in machine.command("query-pci")["return"]:
        for device in bus["devices"]:
            if (device["id"]["vendor"], device["id"]["device"]) == (0x1234, 0x1111):
                return next(region["address"] for region in device["regions"]
                            if region["bar"] == 0)
    raise SystemExit("pas de carte VGA")


def physical(machine: Machine, path: pathlib.Path, base: int, size: int) -> bytes:
    machine.command("pmemsave", val=base, size=size, filename=str(path))
    data = path.read_bytes()
    path.unlink()
    return data


def check_intel_wifi(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`wifi-intel-absente` (manifeste `wifi-intel`) : sans AX211, le pilote
    Wi-Fi d'Intel ne reçoit aucune carte, et surtout pas la carte de classe
    02.80.00 d'un autre fabricant que porte la machine (un commutateur
    `rocker`, 1b36:0006) : son droit par puce n'ouvre que 8086:7e40. Il le
    dit et ne sert rien. L'AX211 réelle n'est jamais prêtée ici."""
    machine = Machine(esp, work, devices=("rocker,name=leurre",))
    try:
        machine.refused = ["iwl: FAILED", "devmgr: FAILED", "panic", "given to class 02.80.00",
                           "iwl: firmware needs more than"]
        machine.expect(r"^devmgr: chip table read, 4 chip rights$")
        # Le micrologiciel n'est dans l'image que si l'assemblage l'a reçu
        # (QUARTZ_IWL_FW) : jamais dans le dépôt ni dans la CI. Présent, il
        # est vérifié dans Basalte et compté en pages DMA avant la
        # réclamation.
        firmware = machine.expect(r"^iwl: (firmware file, \d+ bytes, .*|no firmware in the boot image)$")
        if "refused" in firmware.group(1) or "not loaded" in firmware.group(1):
            raise SystemExit(f"wifi-intel-absente : micrologiciel refusé : {firmware.group(1)}")
        # Sans carte, le service s'arrête (code 0) au lieu d'attendre.
        machine.expect(r"^iwl: no AX211 card, stopping$")
        machine.expect(r"^init: iwl ended$")
        log = machine.log()
        if "iwl: card at" in log or "iwl: hw rev" in log:
            raise SystemExit(f"wifi-intel-absente : une carte confiée au pilote\n{log[-3000:]}")
        print("wifi-intel-absente : table de 4 droits lue, leurre rocker de classe 02.80.00 "
              f"refusé au droit de l'AX211, le pilote le dit et s'arrête ; {firmware.group(1)}")
        return 0
    finally:
        machine.close()


def check_intel_decoy(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`wifi-intel-leurre` (manifeste `wifi-intel`, image construite avec
    QUARTZ_IWL_LEURRE=1, QUARTZ_IWL_FW=<fichier de scripts/ucode-essai.py> et
    QUARTZ_IWL_PNVM=<fichier de scripts/ucode-essai.py --pnvm>) :
    la table des puces donne le droit de l'AX211 au rocker de QEMU. Le
    pilote réclame donc une carte avec la part DMA que son fichier demande,
    la reçoit attachée, et doit l'annoncer de la MÊME taille : c'est ce que
    `wifi-intel-absente` ne voyait pas (0.38.0 annonçait 4 pages, celles
    des registres). Le rocker n'est pas une AX211 : l'identification
    s'arrête là, et la carte n'est pas démarrée. Depuis la 0.39.0 (J3), la
    part compte aussi les premiers tampons des commandes et la commande en
    cours (3 pages) ; le reste de J3 (commandes, NVM, adresse MAC) demande
    un ALIVE, que le leurre ne peut pas donner : il n'est essayé que sur la
    carte simulée des essais de quartz-iwlwifi et sur la vraie carte. Depuis
    la 0.39.0 (PNVM), la part compte aussi la réserve de la plus grande
    partie du PNVM d'essai (5 pages en morceaux : le tableau des adresses,
    puis 1 et 3 pages)."""
    machine = Machine(esp, work, devices=("rocker,name=leurre",))
    try:
        machine.refused = ["iwl: FAILED", "devmgr: FAILED", "panic", "iwl: firmware needs more than",
                           "iwl: DMA pages not given", "iwl: firmware ALIVE", "iwl: PNVM given",
                           "iwl: PNVM status", "iwl: PNVM not", "iwl: SKU", "iwl: no PNVM",
                           "iwl: firmware initialized", "iwl: wait refused"]
        machine.expect(r"^devmgr: chip table read, 4 chip rights$")
        machine.expect(r"^iwl: PNVM file, \d+ bytes, up to 5 DMA pages, in pieces$")
        firmware = machine.expect(
            r"^iwl: firmware file, \d+ bytes, version 89, IML \d+ bytes, sections 1/1/0, (\d+) DMA pages$")
        pages = firmware.group(1)
        attached = machine.expect(rf"^devmgr: (\S+) DMA of {pages} pages attached$")
        address = re.escape(attached.group(1))
        machine.expect(rf"^iwl: card at {address}, {pages} DMA pages$")
        final = machine.expect(r"^iwl: (card not identified, .*|identification only, .*), serving none$")
        # Le refus n'arrête l'attente que tant que la ligne attendue manque :
        # une ligne refusée venue avant elle (une attente refusée faute de
        # quota, relecture du correctif) est cherchée ici.
        for line in machine.refused:
            if line in machine.log():
                raise SystemExit(f"wifi-intel-leurre : « {line} » dans le journal\n{machine.log()[-3000:]}")
        print(f"wifi-intel-leurre : part de {pages} pages demandée, attachée et annoncée de la même "
              f"taille ; rocker en {attached.group(1)} non identifié ({final.group(1)})")
        return 0
    finally:
        machine.close()


def check_intel_departure(esp: pathlib.Path, work: pathlib.Path, kept: bool) -> int:
    """`wifi-intel-depart` et `wifi-intel-depart-garde` (manifeste
    `wifi-intel`, QUARTZ_IWL_LEURRE=1, QUARTZ_IWL_FW=<fichier d'essai>,
    pilote construit avec `quartz-iwld/essai-depart`, et
    `quartz-iwld/essai-coupure-refusee` pour le second) : la part DMA, à
    peine prise, est tenue pour montrée à une carte qui n'a pas confirmé
    son arrêt (0.39.0, relecture du correctif, n3). Attendu : le pilote ne
    rend pas la part avant que le gestionnaire ait coupé la maîtrise du bus
    de la carte (relue coupée), puis sort en code 5 ; sous l'IOMMU, le
    domaine de la carte n'est rendu qu'après la coupure. Si le
    gestionnaire refuse (coupure demandée pour une autre fonction), le
    pilote le dit, garde la part et ne sort pas."""
    name = "wifi-intel-depart-garde" if kept else "wifi-intel-depart"
    machine = Machine(esp, work, devices=("rocker,name=leurre",))
    try:
        machine.refused = ["panic", "iwl: hw rev", "iwl: card not identified", "iwl: FAILED",
                           "init: iwl ended" if kept else "bus mastering NOT cut"]
        machine.expect(r"^devmgr: chip table read, 4 chip rights$")
        attached = machine.expect(r"^devmgr: (\S+) DMA of \d+ pages attached$")
        address = re.escape(attached.group(1))
        machine.expect(rf"^iwl: card at {address}, \d+ DMA pages$")
        machine.expect(r"^iwl: card at departure NOT confirmed \(trial\)$")
        if kept:
            machine.expect(r"^iwl: bus mastering NOT cut \(refused\), DMA part kept, serving none$")
            # Le pilote reste, la part avec lui.
            time.sleep(5)
            if "init: iwl ended" in machine.log() or "domain of" in machine.log():
                raise SystemExit(f"{name} : le pilote est sorti ou sa part rendue\n{machine.log()[-3000:]}")
            outcome = "coupure refusée, part gardée, pilote resté"
        else:
            cut = machine.expect(rf"^devmgr: {address} bus mastering cut$")
            machine.expect(r"^iwl: bus mastering cut by the device manager, DMA part given back, exit 5$")
            machine.expect(r"^init: iwl ended$")
            if IOMMU:
                released = machine.expect(rf"^iommu: domain of {address} released, \d+ tables returned")
                if released.start() < cut.start():
                    raise SystemExit(f"{name} : domaine rendu avant la coupure")
            outcome = "maîtrise du bus coupée, puis part rendue, sortie 5"
        print(f"{name} : départ non confirmé de {attached.group(1)} ; {outcome}")
        return 0
    finally:
        machine.close()


def check_intel_quota_part(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`wifi-intel-quota-part` (manifeste `wifi-intel`, QUARTZ_IWL_LEURRE=1,
    QUARTZ_IWL_FW=<fichier d'essai>, QUARTZ_IWL_QUOTA=440K ou 444K) : le quota laisse
    projeter le micrologiciel et les registres du leurre, pas la part DMA
    (relecture de la 0.39.0, m2, rejoué à la relecture du correctif, n4).
    Attendu : le refus dit avec la raison du noyau, jamais « DMA pages not
    given » (part que le gestionnaire n'aurait pas donnée) ; la carte
    seulement identifiée, puisque rien ne lui a été montré de la part."""
    machine = Machine(esp, work, devices=("rocker,name=leurre",))
    try:
        machine.refused = ["panic", "iwl: DMA pages not given", "iwl: firmware ALIVE", "iwl: firmware not started"]
        machine.expect(r"^devmgr: chip table read, 4 chip rights$")
        machine.expect(r"^iwl: firmware file, \d+ bytes, version 89, .* (\d+) DMA pages$")
        card = machine.expect(r"^iwl: card at (\S+), \d+ KiB of registers$")
        failed = machine.expect(r"^iwl: FAILED DMA pages not taken or mapped \((quota exceeded|out of memory)\), "
                                r"identification only$")
        final = machine.expect(r"^iwl: (card not identified, .*|identification only, .*), serving none$")
        print(f"wifi-intel-quota-part : part de {card.group(1)} non projetée, dite ({failed.group(1)}) ; "
              f"{final.group(1)}")
        return 0
    finally:
        machine.close()


def check_intel_quota(esp: pathlib.Path, work: pathlib.Path, decoy: bool) -> int:
    """`wifi-intel-quota` et `wifi-intel-quota-leurre` (manifeste
    `wifi-intel`, image construite avec QUARTZ_IWL_FW=<fichier de
    scripts/ucode-essai.py> et QUARTZ_IWL_QUOTA=424K ou 428K, les deux
    seuls quotas où le pilote démarre sans pouvoir projeter l'entrée depuis
    la 0.39.2 (428K et 432K avant) ; le second aussi avec
    QUARTZ_IWL_LEURRE=1) : le quota laisse le pilote démarrer, mais pas
    projeter l'entrée du micrologiciel (ses tables de pages manquent).
    Avant la 0.39.0, le pilote disait « no firmware in the boot image » et
    finissait par « init: iwl ended » comme un arrêt normal (constat de
    l'assemblage, quota trop court). Attendu : l'échec dit, avec la raison
    du noyau ; puis, sans carte, l'arrêt propre (code 0), quel que soit le
    quota ; avec une carte (le leurre), la carte laissée intacte et la
    sortie en code 4 (relecture de la 0.39.0 : la sortie en 4 venait avant
    de savoir s'il y avait une carte). `restart = never` : `init` dit
    « ended » dans les deux cas ; la ligne du pilote porte le code."""
    name = "wifi-intel-quota-leurre" if decoy else "wifi-intel-quota"
    machine = Machine(esp, work, devices=("rocker,name=leurre",) if decoy else ())
    try:
        # Pas « DMA pages » ici : la ligne de devmgr (« 4096 DMA pages ») la
        # porte toujours, et le refus coupait l'attente dès qu'une ligne
        # attendue n'était pas encore entière (rouge intermittent). Les
        # lignes d'iwl sur la part sont cherchées à la fin.
        machine.refused = ["no firmware in the boot image", "panic", "iwl: hw rev", "KiB of registers",
                           "iwl: no AX211 card" if decoy else "left untouched"]
        machine.expect(r"^devmgr: chip table read, 4 chip rights$")
        failed = machine.expect(
            r"^iwl: FAILED boot entry iwl_ucode not mapped \((quota exceeded|out of memory)\)$")
        if decoy:
            card = machine.expect(r"^iwl: card at (\S+) left untouched, firmware not mapped, exit 4$")
            outcome = f"leurre en {card.group(1)} laissé intact, sortie 4"
        else:
            machine.expect(r"^iwl: no AX211 card, stopping$")
            outcome = "sans carte, arrêt propre (code 0)"
        machine.expect(r"^init: iwl ended$")
        part = re.search(r"^iwl: .*DMA pages.*$", machine.log(), re.M)
        if part:
            raise SystemExit(f"{name} : la part DMA touchée sans micrologiciel : {part.group(0)}")
        print(f"{name} : entrée du micrologiciel non projetée, dite ({failed.group(1)}) ; {outcome}")
        return 0
    finally:
        machine.close()


def check_wifi(esp: pathlib.Path, work: pathlib.Path, variant: str) -> int:
    """La carte Wi-Fi RTL8851BE d'une machine réelle, prêtée à QEMU par
    VFIO (`QUARTZ_VFIO` : son adresse PCI sur l'hôte, liée à `vfio-pci`) :
    le gestionnaire la confie au pilote, qui en lit la version de la puce
    par ses registres et par le bus série du quartz. Variante `wifi-absente` :
    sans carte, le pilote le dit et répond « en panne » à tout appel. Variante `wifi-config`
    (partition du manifeste `pilotes`, où aucun pilote ne réclame la classe
    02.80.00) : la carte n'est vue que par son espace de configuration, lu
    par l'inventaire et relu par le témoin ; personne ne touche à ses
    registres. Pour `wifi`, le pilote est construit avec `essai-arret`
    (`scripts/services.sh wifi quartz-wifid/essai-arret`) : il balaye une
    fois, sert la carte, puis l'éteint au bout de 40 s."""
    devices: tuple[str, ...] = ()
    if variant in ("wifi", "wifi-config"):
        host = os.environ.get("QUARTZ_VFIO")
        if not host:
            raise SystemExit("QUARTZ_VFIO : adresse PCI de la carte prêtée (ex. 02:00.0)")
        devices = (f"vfio-pci,host={host}",)
    machine = Machine(esp, work, devices=devices)
    try:
        machine.refused = ["wifi: FAILED", "devmgr: FAILED", "panic"]
        if variant == "wifi-config":
            found = machine.expect(r"^witness: inventory 4 ([0-9a-f]{2}:[0-9a-f]{2}\.\d) = "
                                   r"10ec:b851 class 02\.80\.00")
            print(f"wifi-config : carte 10ec:b851 vue à {found.group(1)}, registres intouchés")
            return 0
        # Le micrologiciel n'est dans l'image que si l'assemblage l'a reçu
        # (QUARTZ_WIFI_FW) : jamais dans le dépôt ni dans la CI.
        firmware = machine.expect(r"^wifi: (firmware file, \d+ bytes|no firmware in the boot image)$")
        if variant == "wifi-absente":
            machine.expect(r"^wifi: no wireless card, serving none$")
            # Fichier d'essai de longueur connue (QUARTZ_WIFI_FW_OCTETS) : la
            # fenêtre de `boot-entry:` donne sa longueur exacte, pas celle de
            # ses pages ni de l'image.
            expected = os.environ.get("QUARTZ_WIFI_FW_OCTETS")
            if expected and firmware.group(1) != f"firmware file, {expected} bytes":
                raise SystemExit(f"wifi-absente : « {firmware.group(1)} », attendu {expected} octets")
            print(f"wifi-absente : {firmware.group(1)} ; pas de carte, le pilote le dit et ne sert rien")
            return 0
        machine.expect(r"^devmgr: [0-9a-f]{2}:[0-9a-f]{2}\.\d given to class 02\.80\.00, ")
        machine.expect(r"^wifi: card at [0-9a-f]{2}:[0-9a-f]{2}\.\d, 1024 KiB of registers, ")
        found = machine.expect(r"^wifi: RTL8851B, chip version (\d+), analog version (\d+)$")
        machine.expect(r"^wifi: MAC powered on, chip version \d+$")
        address = machine.expect(r"^wifi: address ((?:[0-9a-f]{2}:){3}xx:xx:xx), RFE type (\d+), crystal [0-9a-f]{2}$")
        loaded = "micrologiciel absent de l'image"
        if firmware.group(1).startswith("firmware file"):
            version = machine.expect(r"^wifi: firmware (\d+\.\d+\.\d+\.\d+), (\d+) sections$")
            started = machine.expect(r"^wifi: (firmware running|firmware not started \(.*\))$")
            loaded = f"micrologiciel {version.group(1)} : {started.group(1)}"
            if started.group(1) == "firmware running":
                # Radio en écoute, station déclarée, un balayage actif, puis
                # la carte servie jusqu'à la fin de l'essai.
                heard = machine.expect(r"^wifi: (scan (?:done|cut short), \d+ networks|"
                                       r"(?:radio start|station) failed .*)$")
                loaded += f" ; {heard.group(1)}"
                if heard.group(1).startswith("scan"):
                    # Un réseau entendu a sa ligne, dans sa forme exacte ;
                    # `close` refuse toute autre (`loose`).
                    if not heard.group(1).endswith(", 0 networks"):
                        machine.expect(r"^" + WIFI_LINES["wifi: network"].pattern + r"$", heard.end())
                    machine.expect(r"^wifi: trial over, card switched off$")
        # Le pilote ne rend la carte qu'après avoir laissé la MAC éteinte.
        power = machine.expect(r"^wifi: (MAC was on, switched off)$")
        print(f"wifi : carte confiée au pilote, puce de version {found.group(1)}, "
              f"partie analogique {found.group(2)} ; MAC allumée, efuse lu (RFE "
              f"{address.group(2)}) ; {loaded} ; {power.group(1)}")
        for line in machine.log().splitlines():
            if line.startswith(("devmgr: ", "wifi: ")):
                print("  " + line)
        if loaded.endswith(")") or ("firmware running" in loaded and "scan done" not in loaded):
            return 1
        return 0
    finally:
        machine.close()


# --- Carte graphique (virtio-gpu 2D) ---------------------------------------

GPU_VARIANTS = ("gpu-2d", "gpu-absente", "gpu-curseur", "gpu-taille", "gpu-mort", "gpu-repos",
                "gpu-tables", "gpu-venus", "gpu-bonjour", "gpu-rendu-mort", "gpu-reprise",
                "gpu-sans-reprise", "gpu-temoin", "gpu-lent", "gpu-relance", "gpu-opale",
                "gpu-opale-sans", "gpu-opale-bloque", "gpu-opale-retenu", "gpu-opale-bureau")
# Fenêtre de l'hôte de la carte accélérée de `gpu-venus`, en Mio.
VENUS_WINDOW_MIB = 256
# La flèche du curseur du témoin (`quartz-witness`, `gpu::arrow`) : haute
# de 24 pixels, pointe (point actif) en (0, 0).
CURSOR_ARROW = 24


# --- Client VNC minimal (affichage de la carte graphique) -------------------

# Encodages RFB : pixels bruts, et pseudo-encodages du curseur et de la
# taille de l'écran (étendue, celle qui permet de la demander).
RFB_RAW = 0
RFB_CURSOR = -239
RFB_EXTENDED_DESKTOP_SIZE = -308


class Vnc:
    """Juste assez de RFB 3.8 (sans sécurité, sur une prise Unix) pour voir
    ce que QEMU montre de la carte graphique : la forme du curseur qu'il
    tient (pseudo-encodage `Cursor` : le curseur n'est pas dans l'image) et
    demander une autre taille d'écran (`SetDesktopSize`), que QEMU fait
    suivre à la carte virtio-gpu comme un changement de définition."""

    def __init__(self, path: pathlib.Path):
        for _ in range(100):
            if path.exists():
                break
            time.sleep(0.1)
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(str(path))
        self.sock.settimeout(DEADLINE_S)
        if not self.read(12).startswith(b"RFB 003."):
            raise SystemExit("VNC : bannière inattendue")
        self.sock.sendall(b"RFB 003.008\n")
        types = self.read(self.read(1)[0])
        if 1 not in types:
            raise SystemExit(f"VNC : pas de connexion sans sécurité ({list(types)})")
        self.sock.sendall(b"\x01")
        if self.read(4) != b"\0\0\0\0":
            raise SystemExit("VNC : connexion refusée")
        self.sock.sendall(b"\x01")  # partagée
        self.width, self.height = struct.unpack(">HH", self.read(4))
        self.read(16)
        self.read(struct.unpack(">I", self.read(4))[0])
        # 32 bits par pixel, petit-boutiste, rouge en 16, vert en 8, bleu en 0.
        self.sock.sendall(struct.pack(">BxxxBBBBHHHBBBxxx", 0, 32, 24, 0, 1,
                                      255, 255, 255, 16, 8, 0))
        encodings = (RFB_RAW, RFB_CURSOR, RFB_EXTENDED_DESKTOP_SIZE)
        self.sock.sendall(struct.pack(">BxH", 2, len(encodings))
                          + b"".join(struct.pack(">i", code) for code in encodings))
        self.cursor: tuple[int, int, int, int, bytes, bytes] | None = None
        # L'image reçue, gardée seulement sur demande (`keep`).
        self.frame: bytearray | None = None

    def keep(self) -> None:
        """Garde désormais les pixels reçus (32 bits, bleu d'abord)."""
        self.frame = bytearray(self.width * self.height * 4)

    def rgb(self) -> bytes:
        """L'image gardée, trois octets par pixel, rouge d'abord."""
        frame = self.frame or b""
        out = bytearray(len(frame) // 4 * 3)
        out[0::3], out[1::3], out[2::3] = frame[2::4], frame[1::4], frame[0::4]
        return bytes(out)

    def read(self, count: int) -> bytes:
        data = b""
        while len(data) < count:
            chunk = self.sock.recv(count - len(data))
            if not chunk:
                raise SystemExit("VNC : connexion fermée par QEMU")
            data += chunk
        return data

    def request(self) -> None:
        """Demande une mise à jour de tout l'écran."""
        self.sock.sendall(struct.pack(">BBHHHH", 3, 0, 0, 0, self.width, self.height))

    def drain(self, seconds: float) -> None:
        """Lit ce que QEMU envoie pendant `seconds` : taille de l'écran et
        forme du curseur retenues, pixels ignorés."""
        end = time.monotonic() + seconds
        while (left := end - time.monotonic()) > 0:
            self.sock.settimeout(left)
            try:
                kind = self.read(1)[0]
            except (socket.timeout, TimeoutError):
                break
            self.sock.settimeout(DEADLINE_S)
            if kind == 2:  # sonnerie
                continue
            if kind == 1:  # couleurs
                self.read(3)
                self.read(6 * struct.unpack(">H", self.read(2))[0])
                continue
            if kind == 3:  # presse-papiers
                self.read(3)
                self.read(struct.unpack(">I", self.read(4))[0])
                continue
            if kind != 0:
                raise SystemExit(f"VNC : message {kind} inconnu")
            self.read(1)
            for _ in range(struct.unpack(">H", self.read(2))[0]):
                x, y, width, height, encoding = struct.unpack(">HHHHi", self.read(12))
                if encoding == RFB_RAW:
                    pixels = self.read(width * height * 4)
                    if self.frame is not None and x + width <= self.width and y + height <= self.height:
                        for row in range(height):
                            at = ((y + row) * self.width + x) * 4
                            self.frame[at:at + width * 4] = pixels[row * width * 4:(row + 1) * width * 4]
                elif encoding == RFB_CURSOR:
                    pixels = self.read(width * height * 4)
                    mask = self.read((width + 7) // 8 * height)
                    self.cursor = (x, y, width, height, pixels, mask)
                elif encoding == RFB_EXTENDED_DESKTOP_SIZE:
                    screens = self.read(4)[0]
                    self.read(16 * screens)
                    # x : la raison (1 : à la demande de ce client),
                    # y : le résultat (0 : fait ; 4 : demande transmise,
                    # ce que fait QEMU pour une carte virtio-gpu).
                    if x == 1 and y not in (0, 4):
                        raise SystemExit(f"VNC : taille {width}x{height} refusée ({y})")
                    self.width, self.height = width, height
                    if self.frame is not None:
                        self.keep()
                else:
                    raise SystemExit(f"VNC : encodage {encoding} inattendu")
        self.sock.settimeout(DEADLINE_S)

    def resize(self, width: int, height: int) -> None:
        """Demande un écran de `width` × `height` (`SetDesktopSize`)."""
        self.sock.sendall(struct.pack(">BxHHBx", 251, width, height, 1)
                          + struct.pack(">IHHHHI", 0, 0, 0, width, height, 0))

    def close(self) -> None:
        self.sock.close()


def arrow(x: int, y: int) -> int:
    """Pixel 0xAARRGGBB de la flèche du témoin."""
    if y >= CURSOR_ARROW or x > y:
        return 0
    if x == 0 or x == y or y == CURSOR_ARROW - 1:
        return 0xFF000000
    return 0xFFFFFFFF


def check_cursor_shape(vnc: "Vnc") -> None:
    """Le curseur que QEMU montre (pseudo-encodage `Cursor` de VNC, hors
    de l'image) est la flèche du témoin : point actif, taille, pixels et
    masque."""
    vnc.request()
    vnc.drain(2)
    if vnc.cursor is None:
        raise SystemExit("VNC : aucun curseur défini par la carte")
    hot_x, hot_y, width, height, pixels, mask = vnc.cursor
    if (hot_x, hot_y, width, height) != (0, 0, 64, 64):
        raise SystemExit(f"curseur {width}x{height}, point actif {hot_x},{hot_y}")
    stride = (width + 7) // 8
    for y in range(height):
        for x in range(width):
            want = arrow(x, y)
            shown = mask[y * stride + x // 8] >> (7 - x % 8) & 1
            if shown != (want >> 31):
                raise SystemExit(f"masque du curseur faux en {x},{y}")
            if shown:
                seen = int.from_bytes(pixels[(y * width + x) * 4:][:4], "little") & 0xFFFFFF
                if seen != want & 0xFFFFFF:
                    raise SystemExit(f"curseur en {x},{y} : {seen:06x}, attendu {want & 0xFFFFFF:06x}")


def gpu_machine(esp: pathlib.Path, work: pathlib.Path, width: int, height: int,
                extra: tuple[str, ...] = ()) -> Machine:
    """Une machine à deux affichages : la carte VGA de QEMU, dont le
    micrologiciel cède le tampon (GOP) au pilote de l'écran, et une carte
    virtio-gpu (`gpu0`, 00:03.0) de définition `width` × `height`. Avec
    l'IOMMU, la carte y passe (`iommu_platform`) : sans cela, QEMU lit les
    pages de l'image directement, et l'attache de l'image ne serait pas
    éprouvée."""
    platform = ",iommu_platform=on" if IOMMU else ""
    return Machine(esp, work, memory="512M", extra=extra,
                   devices=(f"virtio-gpu-pci,id=gpu0,addr=03.0,xres={width},yres={height}{platform}",))


def venus_machine(esp: pathlib.Path, work: pathlib.Path, width: int, height: int, cores: int = 1) -> Machine:
    """La machine de `gpu_machine`, la carte virtio-gpu étant accélérée :
    moteur de rendu de l'hôte (virglrenderer, sans écran : `egl-headless`),
    Venus, blobs, et une fenêtre de l'hôte de `VENUS_WINDOW_MIB` Mio. Les
    blobs demandent que la mémoire de l'invité soit partagée (memfd). Sans
    IOMMU : la carte accélérée n'est pas éprouvée derrière lui ici."""
    if IOMMU:
        raise SystemExit("gpu-venus : variante sans IOMMU")
    return Machine(esp, work, machine="q35,memory-backend=mem", memory="512M", cores=cores,
                   devices=(f"virtio-gpu-gl-pci,id=gpu0,addr=03.0,xres={width},yres={height},"
                            f"venus=on,blob=on,hostmem={VENUS_WINDOW_MIB}M",),
                   extra=("-object", "memory-backend-memfd,id=mem,size=512M",
                          "-display", "egl-headless",
                          "-vnc", f"unix:{work / 'vnc.sock'},display=gpu0"))


def venus_capture(work: pathlib.Path, width: int, height: int) -> tuple[int, int, bytes]:
    """L'image de la carte accélérée, lue par VNC : son balayage est une
    texture de l'hôte, que `screendump` ne sait pas rendre (« no surface »)
    ; `egl-headless` la relit pour les clients VNC."""
    vnc = Vnc(work / "vnc.sock")
    try:
        vnc.keep()
        vnc.request()
        vnc.drain(3)
        if (vnc.width, vnc.height) != (width, height):
            vnc.request()
            vnc.drain(3)
        return vnc.width, vnc.height, vnc.rgb()
    finally:
        vnc.close()


def check_gpu(esp: pathlib.Path, work: pathlib.Path, variant: str) -> int:
    """`gpu-2d` : le témoin, à la place du compositeur, peint le même motif
    sur l'écran du micrologiciel (GOP) et sur l'image de balayage de la
    carte virtio-gpu, présente tout, puis abîme un bloc de 64 × 32 pixels
    sur les deux et ne présente que lui. Les deux captures sont identiques
    au pixel, et à l'image attendue ; le pilote dit avoir transféré tout
    l'écran puis les seuls 2 048 pixels du bloc.

    `gpu-absente` : sans carte virtio-gpu, le pilote le dit et reste en vie,
    le témoin apprend qu'il n'y a rien.

    `gpu-curseur` et `gpu-taille` : voir `check_gpu_cursor` et
    `check_gpu_size`.

    `gpu-venus` : la même chose sur une carte accélérée (`venus_machine`).
    `gpu-bonjour` : comme `gpu-venus`, chaque réception du pilote précédée de
    ce que laisse un changement de définition (`essai-echange`) : le bonjour
    du moteur de rendu, et sa poignée, sont pris quand même.
    Le gestionnaire trouve la fenêtre de l'hôte dans les capacités de
    mémoire partagée de la carte et la confie au pilote, qui négocie les
    trois fonctionnalités de l'accélération et lit le capset de Venus
    (`GET_CAPSET_INFO`, `GET_CAPSET`) ; le 2D reste servi, au pixel. Le
    témoin parle ensuite le protocole de l'accélération à la place du
    moteur de rendu : contexte créé chez l'hôte, capset reçu, deux blobs
    de mémoire de l'hôte créés, projetés dans la fenêtre, dérivés pour lui
    seul, qu'il projette, écrit et relit ; détruits ; session rouverte.
    Ce que cela ne prouve pas : rien n'est soumis au contexte (le témoin
    ne parle pas Venus), aucune image n'est rendue par la carte de l'hôte,
    et la mort du client n'est pas jouée."""
    if variant == "gpu-curseur":
        return check_gpu_cursor(esp, work)
    if variant == "gpu-taille":
        return check_gpu_size(esp, work)
    if variant == "gpu-mort":
        return check_gpu_death(esp, work)
    if variant == "gpu-repos":
        return check_gpu_idle(esp, work)
    if variant == "gpu-tables":
        return check_gpu_tables(esp, work)
    if variant in ("gpu-rendu-mort", "gpu-reprise", "gpu-sans-reprise", "gpu-temoin", "gpu-lent"):
        return check_gpu_accel(esp, work, variant)
    if variant == "gpu-relance":
        return check_gpu_rest(esp, work)
    if variant in ("gpu-opale", "gpu-opale-sans"):
        return check_gpu_opale(esp, work, variant)
    if variant == "gpu-opale-bureau":
        return check_gpu_opale_desk(esp, work)
    if variant in ("gpu-opale-bloque", "gpu-opale-retenu"):
        return check_gpu_opale_blocked(esp, work, variant)
    if variant == "gpu-absente":
        machine = Machine(esp, work, memory="512M")
        try:
            machine.refused = ["witness: FAILED", "gpu: FAILED", "panic"]
            machine.expect(r"^gpu: no virtio-gpu card, serving none$")
            machine.expect(r"^witness: gpu offers 0x0 caps 0$")
            machine.expect(r"^witness: registry denies what the right does not allow$")
            print("gpu-absente : sans carte, le pilote reste en vie et le dit")
            return 0
        finally:
            machine.close()
    width, height = 1280, 800
    venus = variant in ("gpu-venus", "gpu-bonjour")
    machine = (venus_machine if venus else gpu_machine)(esp, work, width, height)
    try:
        machine.refused = ["witness: FAILED", "render: FAILED", "gpu: FAILED", "panic"]
        machine.expect(rf"^fb: screen {width}x{height} ready$")
        machine.expect(r"^devmgr: 00:03\.0 given to class 03\.80\.00, ")
        if venus:
            pages = VENUS_WINDOW_MIB * 256
            machine.expect(rf"^devmgr: 00:03\.0 host window, {pages} pages$")
            machine.expect(rf"^gpu: acceleration offered, host window of {pages} pages$")
            machine.expect(r"^gpu: acceleration kept for the renderer the manifest names$")
            # Le capset de Venus de virglrenderer : 160 octets à ce jour ;
            # sa taille est celle que la carte dit, bornée par le pilote.
            # Il est cherché sans retenir le pilote : après la première
            # image, pas avant.
            machine.expect(r"^gpu: venus capset version \d+, \d+ bytes$")
        machine.expect(rf"^gpu: virtio-gpu at 00:03\.0, display {width}x{height}, screen [A-Z?]{{3}}$")
        machine.expect(rf"^gpu: scanout {width}x{height} shown, \d+ pages pinned$")
        machine.expect(rf"^witness: gpu offers {width}x{height} caps 3$")
        whole = width * height
        machine.expect(rf"^witness: gpu {width}x{height} painted, presented 1 rects {whole} pixels$")
        machine.expect(r"^witness: gpu damage, presented 1 rects 2048 pixels$")
        # L'écran et l'accélération sont tenus à part : le témoin
        # (compositeur) n'a pas l'accélération, le moteur de rendu que le
        # manifeste nomme n'a pas l'écran.
        machine.expect(r"^witness: acceleration denied to the compositor$")
        machine.expect(r"^render: screen denied to the renderer$")
        if venus:
            renderer_session(machine, pages)
            if "gpu: accelerated commands refused" in machine.log():
                raise SystemExit("gpu-venus : la carte a refusé une commande accélérée")
        else:
            machine.expect(r"^render: no acceleration$")
        machine.expect(r"^witness: registry denies what the right does not allow$")
        firmware = machine.screen(work / "gop.ppm")
        card = (venus_capture(work, width, height) if venus
                else machine.screen(work / "virtio-gpu.ppm", "gpu0"))
        if firmware[:2] != (width, height) or card[:2] != (width, height):
            raise SystemExit(f"captures de {firmware[:2]} et {card[:2]}, attendu {width}x{height}")
        if firmware[2] != card[2]:
            differ = sum(1 for at in range(0, len(card[2]), 3)
                         if card[2][at:at + 3] != firmware[2][at:at + 3])
            raise SystemExit(f"virtio-gpu et GOP diffèrent en {differ} pixels")
        if card[2] != expected(width, height, block=True):
            raise SystemExit("la capture n'est pas l'image composée par le témoin")
        digest = hashlib.sha256(card[2]).hexdigest()[:16]
        if venus:
            print(f"gpu-venus : fenêtre de l'hôte de {VENUS_WINDOW_MIB} Mio trouvée par le "
                  "gestionnaire et confiée au pilote, accélération négociée, refusée au témoin "
                  "(compositeur), écran refusé au moteur de rendu nommé par le manifeste ; "
                  "capset de Venus rendu à lui seul, poignées de blob de taille et de droits "
                  "exacts, blobs écrits et relus, soumission relayée, projection gardée d'un "
                  "blob détruit sans vue sur le suivant, session rouverte")
        print(f"{variant} : capture virtio-gpu {width}x{height} identique au pixel à celle du GOP "
              f"et à l'image attendue (sha256 {digest}) ; transférés : {whole} pixels puis "
              "les seuls 2048 du bloc abîmé")
        return 0
    finally:
        machine.close()


def check_gpu_tables(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`gpu-tables` (gestionnaire construit avec `essai-tables`, qui ne
    laisse que 4 pages de tables à toutes les épingles) : l'image de
    balayage en demande plus ; le gestionnaire la refuse avant de l'ouvrir
    à la carte et le dit, le pilote le dit, ne montre rien et reste en
    vie ; le témoin apprend qu'il n'y a pas d'image (relecture de la
    0.36.0, M1)."""
    width, height = 1280, 800
    machine = gpu_machine(esp, work, width, height)
    try:
        machine.refused = ["witness: FAILED", "gpu: FAILED", "panic", "pinned and attached"]
        machine.expect(r"^devmgr: 00:03\.0 given to class 03\.80\.00, ")
        refused = machine.expect(r"^devmgr: 00:03\.0 lent memory of (\d+) pages refused, (\d+) IOMMU "
                                 r"tables at most, 4 left$")
        pages, tables = int(refused.group(1)), int(refused.group(2))
        if pages != width * height * 4 // 4096 or tables <= 4:
            raise SystemExit(f"gpu-tables : {pages} pages et {tables} tables refusées")
        machine.expect(rf"^gpu: image of {pages} pages not pinned by the device manager, state \d+$")
        machine.expect(r"^gpu: first scanout refused, serving none$")
        machine.expect(r"^witness: gpu offers 0x0 caps 0$")
        machine.expect(r"^witness: registry denies what the right does not allow$")
        print(f"gpu-tables : image de {pages} pages refusée par le gestionnaire ({tables} tables au "
              "plus, 4 laissées), rien d'ouvert à la carte, pilote en vie sans image")
        return 0
    finally:
        machine.close()


# Une fenêtre de mesure des réveils du pilote (`quartz-gpud/essai-reveils`).
GPU_WAKES = re.compile(r"^gpu: in 10000 ms, (\d+) calls, (\d+) timer wakeups, (\d+) interrupts, "
                       r"(\d+) polls, (\d+) sleeps, (\d+) late\r?$", re.M)
# Fenêtres de repos mesurées, après la composition du témoin.
GPU_IDLE_WINDOWS = 3


def check_gpu_idle(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`gpu-repos` : le témoin compose et présente comme dans `gpu-2d`,
    puis ne fait plus que son battement (un `bonjour` toutes les 200 ms).
    Le pilote compte ses réveils par cause et les dit toutes les dix
    secondes. Au repos, il ne se réveille que pour les appels du témoin et
    l'échéance de la mesure elle-même : au plus une échéance par fenêtre,
    aucune interruption, aucune relecture de la file, aucun sommeil dans
    l'attente d'un lot. Pendant la composition, la file n'est jamais
    relue : le pilote dort jusqu'à l'interruption (MSI-X), aucun sommeil
    ne finit à l'échéance du lot (une interruption perdue, un vecteur non
    acquitté ou un fil qui ne réveille pas le pilote s'y verraient), et
    les retours des lots ne réveillent pas le fil principal une fois de
    plus (relecture de la 0.36.0, m1) : aucune interruption comptée.

    Les fenêtres de la composition sont toutes celles dites jusqu'à la
    première après la dernière présentation du témoin, additionnées : un
    rapport tombé entre la réponse du pilote et la ligne du témoin ne
    laisse plus une fenêtre de composition vide (m4)."""
    width, height = 1280, 800
    machine = gpu_machine(esp, work, width, height)
    try:
        machine.refused = ["witness: FAILED", "gpu: FAILED", "panic"]
        machine.expect(r"^devmgr: 00:03\.0 given to class 03\.80\.00, msi-x$")
        machine.expect(rf"^gpu: virtio-gpu at 00:03\.0, display {width}x{height}, screen [A-Z?]{{3}}$")
        started = machine.expect(r"^gpu: msi-x interrupts, scanout double buffered$").end()
        composed = machine.expect(r"^witness: gpu damage, presented 1 rects 2048 pixels$").end()
        pattern = GPU_WAKES.pattern.replace("\\r?$", "$")
        # La première fenêtre finie après la composition, et celles d'avant.
        first = machine.expect(pattern, composed)
        busy_windows = [tuple(int(value) for value in found.groups())
                        for found in re.compile(GPU_WAKES.pattern, re.M).finditer(
                            machine.log(), started, first.start())]
        busy_windows.append(tuple(int(value) for value in first.groups()))
        windows = []
        start = first.end()
        for _ in range(GPU_IDLE_WINDOWS):
            found = machine.expect(pattern, start)
            windows.append(tuple(int(value) for value in found.groups()))
            start = found.end()
        busy = tuple(sum(column) for column in zip(*busy_windows))
        idle = windows
        said = "; ".join(f"{c} appels, {t} échéances, {i} interruptions, {p} relectures, {z} sommeils, "
                         f"{late} en retard" for c, t, i, p, z, late in [busy, *windows])
        print(f"  réveils (composition sur {len(busy_windows)} fenêtre(s), puis par fenêtre de 10 s) : "
              f"{said}")
        if busy[3] != 0:
            raise SystemExit(f"gpu-repos : {busy[3]} relectures de la file pendant la composition")
        if busy[4] == 0:
            raise SystemExit("gpu-repos : aucun sommeil jusqu'à l'interruption pendant la composition")
        if busy[2] != 0:
            raise SystemExit(f"gpu-repos : {busy[2]} réveils du fil principal par interruption pendant "
                             "la composition (les retours d'un lot ne doivent pas le réveiller)")
        late = busy[5] + sum(window[5] for window in windows)
        if late:
            raise SystemExit(f"gpu-repos : {late} sommeils finis à l'échéance du lot, sans interruption")
        for calls, timers, interrupts, polls, sleeps, _ in idle:
            if timers > 1 or interrupts or polls or sleeps:
                raise SystemExit(f"gpu-repos : au repos, {timers} échéances, {interrupts} interruptions, "
                                 f"{polls} relectures, {sleeps} sommeils (attendu au plus 1, 0, 0, 0)")
            if calls == 0:
                raise SystemExit("gpu-repos : aucun appel du témoin dans une fenêtre")
        print(f"gpu-repos : au repos, le pilote ne se réveille que pour les appels du témoin "
              f"et une échéance de mesure par fenêtre ({GPU_IDLE_WINDOWS} fenêtres de 10 s) ; "
              f"pendant la composition, il dort jusqu'aux interruptions sans être réveillé par elles")
        return 0
    finally:
        machine.close()


def gpu_started(machine: Machine, width: int, height: int) -> None:
    """Le pilote montre la carte, le témoin la prend, la peint, présente
    tout puis le bloc abîmé, et montre le curseur au centre."""
    machine.refused = ["witness: FAILED", "gpu: FAILED", "render: FAILED", "panic"]
    machine.expect(rf"^gpu: virtio-gpu at 00:03\.0, display {width}x{height}, screen [A-Z?]{{3}}$")
    machine.expect(rf"^gpu: scanout {width}x{height} shown, \d+ pages pinned$")
    machine.expect(rf"^witness: gpu {width}x{height} painted, presented 1 rects {width * height} pixels$")
    machine.expect(r"^witness: gpu damage, presented 1 rects 2048 pixels$")
    machine.expect(r"^gpu: cursor 64x64 shown, hot 0,0$")
    machine.expect(rf"^witness: gpu cursor 64x64 shown at {width // 2},{height // 2}$")


def renderer_session(machine: Machine, pages: int) -> None:
    """Le moteur de rendu d'essai (`quartz-render`) ouvre une session :
    contexte créé chez l'hôte, capset reçu ; chaque poignée de blob jugée
    (taille et droits exacts, ni double, ni morceau plus grand, ni page de
    plus) ; deux blobs à part, écrits et relus ; une soumission relayée ;
    blobs détruits, et la projection gardée du premier, dont la plage sert
    déjà au blob suivant, est une faute de page ; un blob partageable confié
    à un second processus sans le droit de le transmettre, qui le perd dès
    sa destruction."""
    machine.expect(rf"^render: hello, capset of \d+ bytes, first word \d+, "
                   rf"window of {pages} pages$")
    machine.expect(r"^render: blob handles of the exact size, rights read, write, map$")
    machine.expect(r"^render: blobs 256 and 257 mapped apart, cache mode \d, "
                   r"written and read back$")
    if "essai-mort" not in machine.features:
        machine.expect(r"^render: submission relayed, taken by the card$")
        machine.expect(r"^render: blobs destroyed, a kept mapping is a page fault$")
        machine.expect(r"^render: shareable blob, the right to hand it over and no other$")
        machine.expect(r"^render: blob taken back from its receiver before its range serves again$")
        machine.expect(r"^render: session reopened$")


def screen_served(machine: Machine, why: str) -> None:
    """L'écran est toujours servi : un clic fait présenter de nouveau le
    bloc au témoin (une commande de plus à la file de contrôle, attendue
    jusqu'à sa barrière), et le pilote n'a pas été relancé."""
    # Un clic d'avant l'abonnement du témoin à la souris serait perdu.
    machine.expect(r"^witness: present keyboard pointer$")
    start = machine.mark()
    machine.events(button("left", True))
    machine.events(button("left", False))
    machine.expect(r"^witness: gpu again, presented 1 rects 2048 pixels$", start)
    if machine.log().count("gpu: virtio-gpu at") != 1:
        raise SystemExit(f"{why} : le pilote a été relancé")


def check_gpu_accel(esp: pathlib.Path, work: pathlib.Path, variant: str) -> int:
    """Sur la carte accélérée de `gpu-venus`.

    `gpu-rendu-mort` (moteur de rendu construit avec `essai-mort`) : il
    meurt en tenant deux blobs, sans rien rendre. Le pilote le voit à son
    témoin de vie, rend à la carte les blobs et le contexte, et l'écran
    reste servi.

    `gpu-reprise` (moteur de rendu construit avec `essai-reprise`) : il
    garde la projection de chaque blob qu'il rend. Douze blobs d'un quart de
    la fenêtre s'y suivent, donc aux mêmes places : chaque fois, le suivant
    est écrit, l'ancienne projection lue sur un fil à part est une faute de
    page, et le suivant est intact. De même pour un blob projeté 4 000 fois
    (chacune sondée) et d'une session à la suivante. La machine a quatre
    processeurs : vingt fois, un fil écrit sans relâche dans un blob pendant
    qu'il est repris ; il s'arrête d'une faute de page et le blob suivant, à la
    même place, ne change pas. Vingt séances se suivent alors, chacune avec
    la mémoire d'un écran de 3840 × 2160 (95 Mio d'une fenêtre de 256), chaque
    page écrite puis relue ; les quatre projections de la précédente sont
    sondées à leur première et à leur dernière page. Enfin il y touche sans relais : il en meurt,
    le pilote non, et l'écran reste servi. Ce que cela ne prouve pas : deux
    processus vivants ne se partagent pas la fenêtre (le manifeste nomme un
    seul moteur de rendu), c'est le même qui tient l'ancienne projection et
    le nouveau blob ; un refus du noyau de reprendre n'est joué que sur le
    modèle (`quartz-wire`).

    `gpu-sans-reprise` : le même moteur, sur un pilote qui ne reprend rien
    (`essai-sans-reprise`) ; il doit le voir.

    `gpu-temoin` (les deux construits avec `essai-temoin`) : un témoin de vie
    que son auteur reprend, une demande en cours. Un pilote livré le refuse au
    bonjour ; celui-ci l'accepte, et doit tenir sa disparition pour une mort.

    `gpu-lent` (pilote et moteur de rendu construits avec `essai-lent`) :
    le pilote retient trois secondes la lecture du capset, puis une
    soumission, et n'envoie jamais une autre : pour la session, des
    commandes dont la réponse tarde ou ne vient pas. Le capset tardif ne
    retarde que l'accélération ; la commande sans réponse ferme la session
    et rien d'autre ; la réponse tardive venue, tout est rendu à la carte
    et un bonjour repasse ; sans réponse, l'accélération reste fermée.
    L'écran est servi à chaque étape, et le pilote n'est jamais relancé.

    Ce que cela ne prouve pas : la commande retenue l'est par le pilote
    d'essai, pas par l'hôte : une vraie commande de Venus qui retient la
    file de contrôle de QEMU est l'affaire de `gpu-opale-retenu`."""
    width, height = 1280, 800
    pages = VENUS_WINDOW_MIB * 256
    recall = variant in ("gpu-reprise", "gpu-sans-reprise")
    machine = venus_machine(esp, work, width, height, cores=4 if recall else 1)
    machine.features = {"gpu-rendu-mort": "essai-mort", "gpu-lent": "essai-lent",
                        "gpu-temoin": "essai-temoin"}.get(variant, "essai-reprise")
    try:
        if variant == "gpu-sans-reprise":
            # Le contre-essai : un pilote qui ne reprend rien doit être pris,
            # et le moteur peut le dire avant que le témoin ait fini. Cette
            # faute-là, au mot près, et aucune autre.
            machine.tolerated = (KEPT,)
            gpu_started(machine, width, height)
            machine.refused.append("a kept mapping is a page fault")
            machine.expect(f"^{re.escape(KEPT)}$")
            screen_served(machine, variant)
            print("gpu-sans-reprise : le pilote ne reprend rien et le dit fait ; le moteur de "
                  "rendu lit encore l'ancienne projection, et l'essai le voit")
            return 0
        if variant in ("gpu-reprise", "gpu-lent"):
            # Une durée y est dite, ou un délai jugé.
            machine.require_fine()
        gpu_started(machine, width, height)
        machine.expect(r"^gpu: acceleration kept for the renderer the manifest names$")
        machine.expect(r"^witness: acceleration denied to the compositor$")
        machine.expect(r"^render: screen denied to the renderer$")
        if variant == "gpu-rendu-mort":
            machine.expect(r"^gpu: venus capset version \d+, \d+ bytes$")
            renderer_session(machine, pages)
            machine.expect(r"^render: dying with two blobs held$")
            machine.expect(r"^gpu: renderer gone, 2 blobs to give back to the card$")
            machine.expect(r"^gpu: accelerated session closed, nothing held$")
            screen_served(machine, variant)
            for line in ("gpu: accelerated commands refused", "gpu: state of the card unknown",
                         "gpu: accelerated command unanswered"):
                if line in machine.log():
                    raise SystemExit(f"{variant} : « {line} » dans le journal")
            print("gpu-rendu-mort : moteur de rendu mort avec deux blobs ; le pilote l'a vu à "
                  "son témoin de vie, a rendu blobs et contexte à la carte sans un refus, et "
                  "l'écran est resté servi, pilote jamais relancé")
            return 0
        if variant == "gpu-temoin":
            renderer_session(machine, pages)
            # Le pilote peut voir le témoin parti avant que le moteur de rendu
            # n'ait dit l'avoir repris : ces deux lignes n'ont pas d'ordre.
            lost = machine.expect(r"^render: witness taken back, one request left behind$")
            machine.expect(r"^gpu: renderer gone, \d+ blobs to give back to the card$")
            machine.expect(r"^render: hello accepted after a lost witness$", lost.end())
            screen_served(machine, variant)
            print("gpu-temoin : témoin de vie repris par son auteur, une création jamais relevée ; "
                  "le pilote l'a tenu pour mort, a tout repris, et le bonjour suivant passe")
            return 0
        if variant == "gpu-reprise":
            machine.expect(r"^smp: 4 cpus online")
            renderer_session(machine, pages)
            machine.expect(r"^render: a witness that can be taken back is refused$")
            machine.expect(r"^render: 12 blobs of a quarter window in turn, each kept mapping a "
                           r"page fault$")
            machine.expect(r"^render: blob mapped 4000 times, every mapping a page fault$")
            took = machine.expect(r"^render: blob mapped 4000 times taken back in (\d+) us, card included$")
            racing = machine.expect(r"^render: 20 blobs taken back from a writing thread, each stopped "
                                    r"by a page fault, (\d+) seen writing after the request$")
            machine.expect(r"^render: session closed and reopened, the kept mapping is a page "
                           r"fault$")
            machine.expect(r"^render: 20 sessions in turn, each given and writing 24332 pages$")
            touched = machine.expect(r"^render: touching a kept mapping without a net$")
            # Vivant après y avoir touché, il dirait « FAILED » avant de finir.
            machine.expect(r"^gpu: accelerated session closed, nothing held$", touched.end())
            machine.expect(r"^init: render ended$", touched.end())
            screen_served(machine, variant)
            for line in ("render: FAILED", "gpu: accelerated commands refused",
                         "gpu: state of the card unknown", "gpu: range not taken back",
                         "acceleration suspended"):
                if line in machine.log():
                    raise SystemExit(f"{variant} : « {line} » dans le journal")
            print(f"gpu-reprise (quatre processeurs ; 4 000 projections reprises en {took[1]} us ; "
                  f"écrivain encore actif après la demande {racing[1]} fois sur 20) : témoin révocable refusé ; douze blobs d'un quart "
                  "de la fenêtre à la suite, un blob projeté 4000 fois, toutes sondées ; vingt blobs "
                  "repris à un fil qui y écrit ; une session rouverte ; vingt séances de 95 Mio "
                  "écrites et relues à chaque page, leurs quatre projections sondées aux deux bouts : "
                  "chaque projection gardée est une faute de page, chaque blob suivant intact ; le moteur de rendu meurt d'y toucher, "
                  "l'écran reste servi, pilote jamais relancé")
            return 0
        # Le capset tarde : l'accélération attend, l'écran non (le témoin
        # a déjà peint et présenté, `gpu_started`).
        late = machine.expect(r"^gpu: accelerated command unanswered, acceleration suspended$")
        if "gpu: venus capset version" in machine.log()[:late.start()]:
            raise SystemExit("gpu-lent : le capset n'a pas été retenu")
        screen_served(machine, "capset tardif")
        resumed = machine.expect(r"^gpu: late answer taken, acceleration resumes$", late.end())
        machine.expect(r"^gpu: venus capset version \d+, \d+ bytes$", late.end())
        renderer_session(machine, pages)
        # Une soumission dont la réponse tarde : la session seule est
        # fermée, puis rendue quand la réponse vient.
        closed = machine.expect(r"^render: command unanswered, session closed$")
        machine.expect(r"^gpu: accelerated command unanswered, acceleration suspended$",
                       resumed.end())
        screen_served(machine, "soumission tardive")
        # Tout ce que la session tenait est rendu avant la suivante.
        machine.expect(r"^gpu: accelerated session closed, nothing held$", closed.end())
        again = machine.expect(r"^render: late answer taken, session reopened$", closed.end())
        screen_served(machine, "session rouverte")
        # Une soumission sans réponse : l'accélération reste fermée, mais ce
        # qui était confié est repris.
        machine.expect(r"^render: blob taken back behind a silent card$", again.end())
        machine.expect(r"^render: command never answered, acceleration stays closed$",
                       again.end())
        screen_served(machine, "soumission sans réponse")
        # Un blob que la carte ou le noyau garde ne ferme plus l'accélération :
        # sa plage est condamnée, et c'est une fuite tout autant.
        for line in ("gpu: state of the card unknown", "gpu: range not taken back",
                     "gpu: accelerated commands refused"):
            if line in machine.log():
                raise SystemExit(f"gpu-lent : « {line} » dans le journal, tout n'est pas rendu")
        print("gpu-lent : capset rendu après trois secondes, pris ; soumission sans réponse en "
              "une seconde, session fermée et elle seule ; réponse tardive, tout rendu à la "
              "carte, session rouverte ; soumission jamais répondue, accélération fermée ; "
              "écran servi à chaque étape, pilote jamais relancé")
        return 0
    finally:
        machine.close()


def opale_reference(variant: str, name: str, suffix: str = "") -> bytes:
    """Les pixels de l'image de référence (PPM de 1280 × 800, rendu par
    Opale sur l'hôte) que dit la variable `name`, suivie de `suffix`."""
    path = os.environ.get(name, "")
    if not path:
        raise SystemExit(f"{variant} : {name} (PPM de référence) absent")
    magic, size, depth, pixels = pathlib.Path(path + suffix).read_bytes().split(b"\n", 3)
    if (magic, size.split(), depth) != (b"P6", [b"1280", b"800"], b"255"):
        raise SystemExit(f"{variant} : référence illisible")
    return pixels


def opale_compare(variant: str, work: pathlib.Path, name: str, reference: bytes) -> str:
    """La capture de l'écran accéléré est, au pixel, cette référence ; elle
    est gardée dans `work`. Rend son empreinte."""
    width, height, pixels = venus_capture(work, 1280, 800)
    (work / f"{name}.ppm").write_bytes(b"P6\n%d %d\n255\n" % (width, height) + pixels)
    if (width, height) != (1280, 800):
        raise SystemExit(f"{variant}, {name} : capture de {width}x{height}")
    if pixels != reference:
        differ = sum(1 for at in range(0, len(reference), 3)
                     if pixels[at:at + 3] != reference[at:at + 3])
        raise SystemExit(f"{variant}, {name} : {differ} pixels diffèrent de la référence")
    return hashlib.sha256(pixels).hexdigest()[:16]


def opale_images(variant: str, session: str) -> list[str]:
    """Les images que le moteur dit avoir remises dans ce morceau du journal,
    générations : elles s'y suivent d'une en une depuis 1. Une séance rouverte
    repartirait à 1, et rien ici ne doit avoir fermé ni rouvert quoi que ce
    soit : ni le moteur, ni le pilote, qui n'a pas non plus montré son image
    neutre."""
    broken = ("opaled: ready", "opaled: session", "opaled: venus ring", "opaled: 2 outputs ready",
              "gpu: accelerated session", "gpu: renderer image ended", "gpu: renderer gone",
              "gpu: acceleration offered")
    for line in broken:
        if line in session:
            raise SystemExit(f"{variant} : la séance n'a pas continué, « {line} » dans le journal")
    given = re.findall(r"^opaled: image (\d+) given in resource (\d+)\r?$", session, re.M)
    if [int(rank) for rank, _ in given] != list(range(1, len(given) + 1)):
        raise SystemExit(f"{variant} : images remises hors de leur suite : {given}")
    return [resource for _, resource in given]


def check_gpu_opale_desk(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`gpu-opale-bureau` (binaires d'Opale construits avec
    `OPALE_ESSAI=bureau`) : `presente` tient l'écran et présente la première
    image par le chemin 2D, puis `opaled` ouvre une séance et rend, l'une
    après l'autre, les images du bureau d'essai dans deux sorties de la
    carte ; `presente` les fait montrer par le pilote (`OP_SHOW_BLOB`),
    sans qu'un pixel passe par le processeur : la carte copie l'image dans
    celle du pilote. Chaque capture est comparée
    au pixel à la référence rendue sur l'hôte (`QUARTZ_OPALE_BUREAU`, le
    début du nom des PPM). Puis le moteur écrit dans ses deux sorties sans
    que personne présente : l'écran ne change pas. La séance fermée, l'écran
    est à l'image neutre du pilote (tout noir), jusqu'à ce que son détenteur
    présente la sienne ; de même quand le détenteur se tait trente secondes,
    et quand le moteur meurt, son image à l'écran. Une sortie que le moteur a
    reprise pour la réécrire ne se montre plus. Avant de fermer, un
    verrouillage (`OP_WIPE`) dans la même séance : l'image 2D, une image du
    moteur sans rien de confié, toute noire, puis le bureau confié de nouveau.
    Que ce soit la même séance se lit chez le moteur et le pilote
    (`opale_images`), pas chez le client ; l'image noire est la seule que le
    moteur ait remise depuis le verrouillage, et n'est pas l'image neutre du
    pilote, qu'il annonce ; l'image du retour est celle que le banc attend,
    d'après le nombre d'images remises.
    La carte n'a refusé aucune commande.

    Ce que cela ne prouve pas : rien derrière IOMMU ; une seule taille ;
    qu'aucune image à moitié copiée ne se voit entre deux captures ; que
    l'image noire capturée vienne du moteur plutôt que d'une image 2D noire :
    le pilote ne dit pas chaque image montrée, seul le client le dit."""
    variant = "gpu-opale-bureau"
    before = opale_reference(variant, "QUARTZ_OPALE_REFERENCE")
    neutral = bytes(1280 * 800 * 3)
    machine = venus_machine(esp, work, 1280, 800)
    try:
        machine.refused = ["opaled: FAILED", "presente: FAILED", "gpu: FAILED", "init: gpu exited",
                           "opaled: projection not removed", "opaled: session refused", "opaled: image refused", "panic"]
        machine.expect(r"^presente: accelerated image 1280x800 presented, \d+ pixels$")
        opale_compare(variant, work, "avant", before)
        held = machine.expect(r"^opaled: 2 outputs ready, (\d+) KiB of the card held$")
        shown = []
        while len(shown) < int(os.environ.get("QUARTZ_OPALE_IMAGES", "6")):
            seen = machine.expect(
                rf"^presente: desk image {len(shown)} shown from resource (\d+), (\d+) pixels "
                r"changed, rendered in (\d+) us$")
            name = f"bureau-{len(shown)}"
            digest = opale_compare(variant, work, name, opale_reference(
                variant, "QUARTZ_OPALE_BUREAU", f"-{len(shown)}.ppm"))
            shown.append((seen.group(1), int(seen.group(2)), int(seen.group(3)), digest))
        machine.expect(r"^presente: two more images drawn, none presented$")
        opale_compare(variant, work, "sans-presentation", opale_reference(
            variant, "QUARTZ_OPALE_BUREAU", f"-{len(shown) - 1}.ppm"))
        machine.expect(r"^presente: output taken back is refused$")
        machine.expect(r"^presente: newest output given back first, used again$")
        # Le verrouillage : l'écran 2D, puis plus rien à montrer, puis tout de
        # nouveau, dans la même séance.
        locked = machine.expect(r"^presente: locked, everything forgotten$")
        opale_compare(variant, work, "verrou", before)
        black = machine.expect(r"^presente: nothing left to show from resource (\d+)$")
        opale_compare(variant, work, "oublie", neutral)
        back = machine.expect(r"^presente: unlocked on desk image \d+$")
        # Chaque image remise avant le verrouillage est une image du bureau,
        # dans l'ordre : le retour montre la suivante. Ni celle d'avant le
        # verrouillage, ni aucune que le client choisirait.
        log = machine.log()
        drawn = len(opale_images(variant, log[held.end():locked.start()]))
        if drawn < len(shown):
            raise SystemExit(f"{variant} : {drawn} images remises, {len(shown)} montrées")
        given = opale_images(variant, log[held.end():back.start()])
        if len(given) != drawn + 2 or given[drawn] != black.group(1):
            raise SystemExit(f"{variant} : après le verrouillage, images remises : {given[drawn:]}")
        if log[held.end():back.start()].count("opaled: everything confided is forgotten") != 2:
            raise SystemExit(f"{variant} : le moteur n'a pas oublié deux fois")
        wanted = drawn % len(shown)
        returned = opale_reference(variant, "QUARTZ_OPALE_BUREAU", f"-{wanted}.ppm")
        if returned in (neutral, before, opale_reference(
                variant, "QUARTZ_OPALE_BUREAU", f"-{len(shown) - 1}.ppm")):
            raise SystemExit(f"{variant} : l'image {wanted} ne distingue pas le retour")
        opale_compare(variant, work, "deverrouille", returned)
        machine.expect(r"^gpu: renderer image ended, neutral image shown$")
        machine.expect(r"^presente: desk closed$")
        opale_compare(variant, work, "neutre", neutral)
        again = machine.expect(r"^presente: own image presented again$")
        opale_compare(variant, work, "apres", before)
        # Séance muette : fermée par le moteur seul.
        machine.end += 60
        machine.expect(rf"^presente: desk image {len(shown)} shown from resource ")
        machine.expect(r"^opaled: session owner silent, session closed$")
        machine.expect(r"^presente: silent desk closed by its renderer$")
        opale_compare(variant, work, "neutre-muette", neutral)
        again = machine.expect(r"^presente: own image presented again$", again.end())
        opale_compare(variant, work, "apres-muette", before)
        machine.expect(rf"^presente: desk image {len(shown) + 1} shown from resource ")
        opale_compare(variant, work, "seconde", opale_reference(
            variant, "QUARTZ_OPALE_BUREAU", "-0.ppm"))
        machine.expect(r"^opaled: dies with its image on screen$")
        machine.expect(r"^presente: desk left by its renderer$")
        deadline = time.monotonic() + 20
        while machine.log().count("gpu: renderer image ended, neutral image shown") < 3:
            if time.monotonic() > deadline:
                raise SystemExit(f"{variant} : l'image d'un moteur mort est restée")
            time.sleep(0.2)
        opale_compare(variant, work, "neutre-mort", neutral)
        machine.expect(r"^presente: own image presented again$", again.end())
        opale_compare(variant, work, "apres-mort", before)
        for line in ("gpu: accelerated command unanswered", "gpu: accelerated commands refused"):
            if line in machine.log():
                raise SystemExit(f"{variant} : « {line} » dans le journal")
        if len({resource for resource, *_ in shown}) != 2:
            raise SystemExit(f"{variant} : les deux sorties n'ont pas tourné : {shown}")
        print(f"{variant} : {len(shown)} images rendues puis copiées par la carte, sans "
              f"le processeur, identiques au pixel à leur référence ({held.group(1)} Kio de "
              "carte) : " + " ; ".join(f"ressource {r}, {p} pixels changés, {t} µs"
                                       for r, p, t, _ in shown)
              + " ; le moteur écrit sans présenter : écran inchangé ; sortie reprise refusée ; "
              f"verrouillage dans la même séance ({drawn + 2} images remises à la suite) : écran 2D, "
              f"image noire, puis image {wanted} du bureau, trois captures identiques ; séance "
              "fermée, puis muette, puis moteur mort : écran neutre, puis l'image 2D que son détenteur présente")
        return 0
    finally:
        machine.close()


def check_gpu_opale(esp: pathlib.Path, work: pathlib.Path, variant: str) -> int:
    """La première image d'Opale (image du manifeste `opale`, binaires
    d'Opale donnés par `QUARTZ_OPALE`).

    `gpu-opale`, sur la carte accélérée : `opaled`, le moteur de rendu que
    le manifeste nomme, ouvre une session, partage un anneau de Venus avec
    l'hôte dans un blob, fait rendre l'image par la carte de l'hôte, la
    relit et la remet à `presente`, qui tient l'écran et la présente par le
    chemin 2D. La capture de l'écran est comparée, au pixel, à l'image de
    référence `QUARTZ_OPALE_REFERENCE` (un PPM rendu par Opale sur l'hôte).

    `gpu-opale-sans`, sur la carte sans accélération : `opaled` le dit,
    `presente` compose la même image par la carte logicielle ; la capture
    est identique à la même référence.

    Ce que cela ne prouve pas : rien derrière IOMMU ; une seule image, une
    seule taille ; l'image passe par la mémoire du processeur (relue, puis
    copiée dans l'image de balayage), pas par le balayage d'un blob."""
    width, height = 1280, 800
    reference = opale_reference(variant, "QUARTZ_OPALE_REFERENCE")
    venus = variant == "gpu-opale"
    machine = (venus_machine if venus else gpu_machine)(esp, work, width, height)
    try:
        machine.refused = ["opaled: FAILED", "presente: FAILED", "gpu: FAILED", "panic"]
        machine.expect(r"^opaled: ready$")
        if venus:
            machine.expect(r"^gpu: acceleration kept for the renderer the manifest names$")
            machine.expect(r"^opaled: session opened, capset \d+ bytes$")
            machine.expect(r"^opaled: venus ring shared with the host$")
            rendered = machine.expect(
                rf"^opaled: frame {width}x{height} rendered by the card, (\d+) venus commands$")
            machine.expect(r"^presente: image rendered by opaled, \d+ venus commands$")
            machine.expect(
                rf"^presente: accelerated image {width}x{height} presented, {width * height} pixels$")
        else:
            machine.expect(r"^opaled: no acceleration on this machine$")
            machine.expect(r"^presente: no acceleration, software card$")
            machine.expect(
                rf"^presente: software image {width}x{height} presented, {width * height} pixels$")
        card = (venus_capture(work, width, height) if venus
                else machine.screen(work / "ecran.ppm", "gpu0"))
        (work / "ecran-capture.ppm").write_bytes(
            b"P6\n%d %d\n255\n" % card[:2] + card[2])
        if card[:2] != (width, height):
            raise SystemExit(f"{variant} : capture de {card[0]}x{card[1]}")
        if card[2] != reference:
            differ = sum(1 for at in range(0, len(reference), 3)
                         if card[2][at:at + 3] != reference[at:at + 3])
            raise SystemExit(f"{variant} : {differ} pixels diffèrent de la référence")
        for line in ("gpu: accelerated command unanswered", "gpu: accelerated commands refused"):
            if line in machine.log():
                raise SystemExit(f"{variant} : « {line} » dans le journal")
        digest = hashlib.sha256(card[2]).hexdigest()[:16]
        if venus:
            print(f"gpu-opale : image rendue par la carte de l'hôte en {rendered.group(1)} "
                  f"commandes Venus passées par un anneau dans un blob, relue, présentée par le "
                  f"chemin 2D ; capture {width}x{height} identique au pixel à la référence "
                  f"(sha256 {digest})")
        else:
            print(f"gpu-opale-sans : sans accélération, la même image composée par la carte "
                  f"logicielle ; capture {width}x{height} identique au pixel à la référence "
                  f"(sha256 {digest})")
        return 0
    finally:
        machine.close()


def check_gpu_rest(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`gpu-relance` : sur la carte accélérée, un pilote tué (construit avec
    `essai-mort`) puis relancé montre l'écran aussitôt, mais ne demande
    rien d'accéléré à la carte avant une minute, deux fois la fenêtre où
    `init` compte les relances ; ensuite, l'accélération revient."""
    machine = venus_machine(esp, work, 1280, 800)
    try:
        machine.refused = ["panic"]
        gone = machine.expect(r"^init: gpu exited \(7\), restarting$")
        shown = machine.expect(r"^gpu: scanout 1280x800 shown, \d+ pages pinned$", gone.end())
        machine.expect(r"^gpu: started again, acceleration rests for 60 s$", shown.end())
        started = time.monotonic()
        while time.monotonic() < started + 55:
            if "gpu: venus capset version" in machine.log()[gone.end():]:
                raise SystemExit("gpu-relance : accélération rouverte avant son repos")
            time.sleep(1)
        machine.expect(r"^gpu: venus capset version \d+, \d+ bytes$", shown.end())
        waited = time.monotonic() - started
        if len(re.findall(r"^init: gpu exited", machine.log(), re.M)) != 1:
            raise SystemExit("gpu-relance : plus d'une relance")
        print(f"gpu-relance : pilote relancé, écran montré aussitôt, accélération rouverte "
              f"après {waited:.0f} s, une seule relance")
        return 0
    finally:
        machine.close()


def check_gpu_opale_blocked(esp: pathlib.Path, work: pathlib.Path, variant: str) -> int:
    """Une vraie commande Venus qui attend chez l'hôte (image du manifeste
    `opale`, binaires d'Opale construits avec `OPALE_ESSAI=bloque`).

    Son image présentée, `presente` présente l'écran sans relâche pendant
    quatorze secondes, et `opaled` soumet hors de l'anneau
    `vkWaitForFences`, trois secondes, sur une barrière que rien ne lève,
    puis demande un blob : pour le créer, QEMU attend le contexte de rendu
    dans sa boucle principale, et la file de contrôle avec.

    `gpu-opale-bloque`, le pilote livré : la soumission n'a pas de réponse
    avant d'être exécutée (barrière sur la ligne de temps du contexte), le
    blob n'est donc jamais demandé à un contexte occupé. La session est
    condamnée au bout d'une seconde, et elle seule : la machine n'est
    jamais retenue, l'écran ne manque aucune présentation.

    `gpu-opale-retenu` (pilote construit avec `essai-sans-barriere`) : la
    file est vraiment retenue trois secondes, QEMU entier avec elle (QMP
    ne répond plus : c'est vérifié). Le pilote ne prend pas ce silence
    pour une carte morte : aucune relance, l'écran reprend, la session est
    condamnée et rendue.

    Ce que cela ne prouve pas : une retenue sans fin (rien dans l'invité
    n'y peut, QEMU est arrêté) ; un autre QEMU que celui de la machine."""
    width, height = 1280, 800
    held = variant == "gpu-opale-retenu"
    machine = venus_machine(esp, work, width, height)
    try:
        machine.refused = ["opaled: FAILED", "presente: FAILED", "gpu: FAILED", "init: gpu exited",
                           "panic"]
        machine.require_fine()
        machine.expect(rf"^presente: accelerated image {width}x{height} presented, \d+ pixels$")
        # La barrière remise d'abord, et c'est la carte qui le dit : levée,
        # l'attente rendrait la main et ne retiendrait rien.
        machine.expect(f"^{FENCE_RESET}$")
        asked = machine.expect(f"^{WAIT_ASKED}$")
        if why := unproved_wait(machine.log()):
            raise SystemExit(f"{variant} : {why}")
        slowest = 0.0
        until = time.monotonic() + 8
        while time.monotonic() < until:
            started = time.monotonic()
            machine.command("query-status")
            slowest = max(slowest, time.monotonic() - started)
            time.sleep(0.05)
        if held:
            machine.expect(r"^gpu: screen held behind an accelerated command, "
                           r"its session is closed$")
        else:
            # Suspendue après l'attente demandée, jamais avant.
            late = machine.expect(r"^gpu: accelerated command unanswered, acceleration suspended$")
            if late.start() < asked.end():
                raise SystemExit(f"{variant} : suspendue avant que l'attente soit demandée")
            machine.expect(r"^gpu: late answer taken, acceleration resumes$", late.end())
        machine.expect(r"^gpu: accelerated session closed, nothing held$")
        fate = machine.expect(r"^opaled: blocking command (accepted|refused) after (\d+) ms, "
                              r"next blob (accepted|refused) after (\d+) ms$")
        served = machine.expect(
            r"^presente: presented (\d+) times, (\d+) refused, slowest call (\d+) ms$")
        for line in ("gpu: state of the card unknown", "gpu: accelerated commands refused"):
            if line in machine.log():
                raise SystemExit(f"{variant} : « {line} » dans le journal")
        done, refused, worst = (int(served.group(at)) for at in (1, 2, 3))
        if refused or done < 10:
            raise SystemExit(f"{variant} : {done} présentations, {refused} refusées")
        if held:
            if slowest < 2 or fate.group(1) != "accepted":
                raise SystemExit(f"{variant} : la file n'a pas été retenue "
                                 f"(QMP au plus lent {slowest * 1000:.0f} ms)")
        # Refusée au bout du délai du pilote (une seconde), pas aussitôt.
        elif slowest > 1 or worst > 1000 or fate.group(1) != "refused" or int(fate.group(2)) < 900:
            raise SystemExit(f"{variant} : commande {fate.group(1)}, QMP au plus lent "
                             f"{slowest * 1000:.0f} ms, présentation {worst} ms")
        print(f"{variant} : attente Venus de trois secondes {fate.group(1)} après "
              f"{fate.group(2)} ms ; QMP au plus lent {slowest * 1000:.0f} ms ; {done} "
              f"présentations, aucune refusée, la plus lente {worst} ms ; session condamnée et "
              "rendue, pilote jamais relancé")
        return 0
    finally:
        machine.close()


def check_gpu_capture(machine: Machine, work: pathlib.Path, name: str,
                      width: int, height: int, block: bool) -> str:
    """La capture de la carte est, au pixel, l'image que le témoin a
    composée : le curseur matériel n'y laisse aucune trace."""
    card = machine.screen(work / f"{name}.ppm", "gpu0")
    if card[:2] != (width, height):
        raise SystemExit(f"capture de {card[0]}x{card[1]}, attendu {width}x{height}")
    if card[2] != expected(width, height, block):
        want = expected(width, height, block)
        differ = sum(1 for at in range(0, len(want), 3) if card[2][at:at + 3] != want[at:at + 3])
        raise SystemExit(f"capture {name} : {differ} pixels diffèrent de l'image composée")
    return hashlib.sha256(card[2]).hexdigest()[:16]


def check_gpu_cursor(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`gpu-curseur` : le témoin montre un curseur matériel ; QEMU le
    montre hors de l'image (VNC le reçoit comme forme de curseur, pixel
    à pixel la flèche du témoin) ; des mouvements de la souris PS/2 le
    déplacent (le témoin le dit à chaque pas) ; la capture de la carte
    reste, au pixel, l'image composée : aucune trace du curseur."""
    width, height = 1280, 800
    vnc_path = work / "vnc.sock"
    work.mkdir(parents=True, exist_ok=True)
    if vnc_path.exists():
        vnc_path.unlink()
    machine = gpu_machine(esp, work, width, height,
                          extra=("-vnc", f"unix:{vnc_path},display=gpu0"))
    try:
        gpu_started(machine, width, height)
        vnc = Vnc(vnc_path)
        try:
            check_cursor_shape(vnc)
            x, y = width // 2, height // 2
            for dx, dy in ((40, 30), (-100, 25), (7, -60)):
                start = machine.mark()
                machine.events(move("x", dx), move("y", dy))
                x, y = x + dx, y + dy
                machine.expect(rf"^witness: gpu cursor at {x},{y}$", start)
            # Bien au-delà du bord : le curseur reste dans l'image.
            start = machine.mark()
            for _ in range(8):
                machine.events(move("x", -255), move("y", -255))
            machine.expect(r"^witness: gpu cursor at 0,0$", start)
            digest = check_gpu_capture(machine, work, "curseur", width, height, block=True)
            check_cursor_shape(vnc)
        finally:
            vnc.close()
        print(f"gpu-curseur : flèche 64x64 montrée par la carte hors de l'image (forme vue par VNC), "
              f"déplacée par la souris jusqu'au bord ; capture {width}x{height} sans trace "
              f"(sha256 {digest})")
        return 0
    finally:
        machine.close()


def check_gpu_size(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`gpu-taille` : la carte démarre en 1360 × 768 ; un client VNC
    demande 2560 × 1600 (`SetDesktopSize`, que QEMU fait suivre à la carte
    virtio-gpu) ; le pilote montre une nouvelle image, le témoin la reprend
    et la recompose à l'échelle 2, sans que rien ne redémarre ; chaque
    capture est, au pixel, l'image composée (le bloc abîmé compris, à
    l'échelle)."""
    small, large = (1360, 768), (2560, 1600)
    vnc_path = work / "vnc.sock"
    work.mkdir(parents=True, exist_ok=True)
    if vnc_path.exists():
        vnc_path.unlink()
    machine = gpu_machine(esp, work, *small,
                          extra=("-vnc", f"unix:{vnc_path},display=gpu0"))
    try:
        gpu_started(machine, *small)
        first = check_gpu_capture(machine, work, "petite", *small, block=True)
        vnc = Vnc(vnc_path)
        try:
            start = machine.mark()
            vnc.resize(*large)
            vnc.drain(1)
            machine.expect(r"^gpu: display changed$", start)
            pixels = large[0] * large[1]
            machine.expect(rf"^gpu: scanout {large[0]}x{large[1]} shown, \d+ pages pinned$", start)
            machine.expect(rf"^witness: gpu {large[0]}x{large[1]} taken again, "
                           rf"presented 1 rects {pixels} pixels$", start)
            machine.expect(rf"^witness: gpu cursor kept at {small[0] // 2},{small[1] // 2}$", start)
        finally:
            vnc.close()
        second = check_gpu_capture(machine, work, "grande", *large, block=True)
        log = machine.log()
        for line in ("init: started", "gpu: virtio-gpu at", "witness: gpu offers"):
            if log.count(line) != 1:
                raise SystemExit(f"« {line} » {log.count(line)} fois : quelque chose a redémarré")
        print(f"gpu-taille : {small[0]}x{small[1]} (sha256 {first}) puis {large[0]}x{large[1]} "
              f"recomposé à l'échelle 2 (sha256 {second}), {pixels} pixels présentés, "
              "sans redémarrer ni le pilote ni le témoin")
        return 0
    finally:
        machine.close()


def check_gpu_death(esp: pathlib.Path, work: pathlib.Path) -> int:
    """`gpu-mort` (pilote construit avec `essai-mort`) : le pilote meurt à
    la deuxième présentation, celle du bloc abîmé, sans répondre. Le
    témoin le voit et compose sur l'écran du micrologiciel (rendu
    processeur, opaque) : la capture du GOP est, au pixel, l'image
    composée. `init` relance le pilote, qui remet la carte à zéro et tire
    une autre génération ; le témoin reprend l'image, y recompose tout
    (bloc compris) et remontre le curseur : la capture de la carte est
    de nouveau, au pixel, l'image composée."""
    width, height = 1280, 800
    machine = gpu_machine(esp, work, width, height)
    try:
        machine.refused = ["witness: FAILED", "panic"]
        machine.expect(rf"^witness: gpu {width}x{height} painted, presented 1 rects {width * height} pixels$")
        died = machine.expect(r"^gpu: FAILED killed by the scenario$").end()
        machine.expect(r"^witness: gpu lost, back to the firmware screen$", died)
        firmware = machine.screen(work / "gop.ppm")
        if firmware[:2] != (width, height) or firmware[2] != expected(width, height, True, scale=1):
            raise SystemExit("pilote mort : l'écran du micrologiciel n'est pas l'image composée")
        machine.tolerated = ("gpu: FAILED killed by the scenario",)
        machine.refused.append("gpu: FAILED")
        machine.expect(rf"^gpu: virtio-gpu at 00:03\.0, display {width}x{height}, ", died)
        machine.expect(rf"^gpu: scanout {width}x{height} shown, \d+ pages pinned$", died)
        machine.expect(rf"^witness: gpu {width}x{height} taken again, presented 1 rects "
                       rf"{width * height} pixels$", died)
        machine.expect(r"^gpu: cursor 64x64 shown, hot 0,0$", died)
        machine.expect(rf"^witness: gpu cursor 64x64 shown at {width // 2},{height // 2}$", died)
        digest = check_gpu_capture(machine, work, "reprise", width, height, block=True)
        if machine.log().count("gpu: virtio-gpu at") != 2:
            raise SystemExit("le pilote n'a pas été relancé une fois exactement")
        print(f"gpu-mort : pilote tué à la présentation du bloc, témoin repassé sur l'écran du "
              f"micrologiciel (capture identique à l'image composée), pilote relancé, image "
              f"reprise et recomposée (sha256 {digest}), curseur remontré")
        return 0
    finally:
        machine.close()


# Ce que chaque scénario joué avec l'IOMMU doit montrer de la mémoire DMA
# (0.35.2) : parts attachées et domaines rendus, comptés exactement. Une
# fonction dont le pilote est tué (`*-mort`) voit sa part attachée, son
# domaine rendu à la mort du pilote, puis une nouvelle part attachée au
# pilote relancé, dans cet ordre. Un scénario absent de la table est
# refusé : chaque scénario dit ce qu'il attend.
IOMMU_DMA = {
    **{variant: (0, 0) for variant in (
        "ecran", "entrees", "igd-absente", "igd-leurre", "igd-adoption", "igd-reprise", "igd-repetition", "igd-repetition-refus", "igd-revocation", "igd-revocation-refus",
             "igd-reclamation", "igd-emprunt", "igd-relance", "igd-insistance", "igd-projections",
             "igd-enlisement", "igd-tache", "igd-refus", "gestionnaire-mort", "gestionnaire-muet", "gestionnaire-muet-gpu",
        "gestionnaire-muet-wifi", "gpu-absente",
        "mort", "sans-controleur", "wifi-absente", "wifi-intel-absente", "wifi-intel-quota",
        "wifi-intel-quota-leurre")},
    **{variant: (1, 0) for variant in ("wifi-intel-leurre", "wifi-intel-depart-garde")},
    # Rendu pour de bon : le pilote ne revient pas (`restart = never`).
    "wifi-intel-depart": (1, 1),
    # Part attachée que le pilote, faute de quota, n'a pu ni prendre ni
    # projeter : sa dernière poignée finie, le domaine est rendu, et
    # personne ne la reprend (`restart = never`, le pilote reste).
    "wifi-intel-quota-part": (1, 1),
    # Carte refusée en marche : sa mémoire rendue, le domaine aussi.
    "reseau-refus": (1, 1),
    **{variant: (1, 0) for variant in (
        "disque", "disque-4k", "disque-ecrit", "disque-muet", "gpu-2d", "gpu-curseur",
        "gpu-repos", "gpu-tables", "gpu-taille", "livre", "partition", "partition-autre-type", "partition-chevauche",
        "partition-client-mort", "reseau", "usb", "usb-msi", "usb-scrute")},
    **{variant: (2, 1) for variant in (
        "disque-mort", "gpu-mort", "partition-mort", "reseau-mort", "usb-mort")},
}
# Domaines rendus pour de bon, sans pilote relancé après : le départ non
# confirmé, dont le pilote sort une fois la maîtrise du bus coupée, et la
# part que le pilote n'a pu projeter faute de quota.
IOMMU_FOR_GOOD = {"wifi-intel-depart", "wifi-intel-quota-part", "reseau-refus"}
# Pages de tables de l'IOMMU que toutes les épingles font payer au
# gestionnaire, au plus : lue dans quartz_wire::registry, jamais recopiée.
PIN_TABLES_MAX = int(re.search(
    r"^pub const PIN_TABLES_MAX: u64 = (\d+);$",
    (pathlib.Path(__file__).resolve().parent.parent / "crates/quartz-wire/src/registry.rs").read_text(),
    re.M).group(1))
# Mémoires d'un pilote épinglées par le gestionnaire et attachées (0.36.0) :
# l'image de balayage et celle du curseur du pilote virtio-gpu, chaque
# image refaite (nouvelle définition, pilote relancé) comptant de nouveau :
# `gpu-taille`, une seconde image ; `gpu-mort`, l'image d'avant la mort
# (tué avant d'avoir montré son curseur), puis image et curseur du pilote
# relancé. Toute autre variante n'en a aucune.
IOMMU_LENT = {"gpu-2d": 2, "gpu-curseur": 2, "gpu-repos": 2, "gpu-taille": 3, "gpu-mort": 3}
# Tables d'une part, au moins : une par niveau de l'unité de QEMU (trois
# niveaux, aw-bits=39).
IOMMU_TABLES_MIN = 3


def iommu_checked(work: pathlib.Path, variant: str) -> None:
    """Après un scénario vert joué avec l'IOMMU : le noyau l'a mise en
    marche, aucune part n'a été refusée, aucun accès d'un périphérique n'a
    été bloqué ni de faute perdue ; les parts attachées et les domaines
    rendus sont ceux qu'attend le scénario ([`IOMMU_DMA`]), dans l'ordre :
    chaque domaine rendu l'est après l'attache de sa fonction, et le
    pilote relancé en attache une nouvelle ensuite. Une fonction réclamée
    puis laissée (l'e1000e, que le pilote virtio-net passe) ne prend pas
    de part. Le compte débité n'est pas nommé par le noyau : cela, le
    journal ne le prouve pas."""
    with open(work / "serie.log", "rb") as file:
        log = file.read(LOG_MAX).decode("utf-8", "replace").replace("\r", "")
    if not IOMMU_ON.search(log):
        raise SystemExit(f"{variant} : l'IOMMU n'est pas en marche\n{log[-3000:]}")
    for line in ("NOT attached", "iommu: blocked", "iommu: faults lost"):
        if line in log:
            raise SystemExit(f"{variant} : « {line} » dans le journal\n{log[-3000:]}")
    if variant == "igd-demandes":
        return  # Des centaines d'attaches, et le noyau perd des lignes : pas de compte.
    if variant not in IOMMU_DMA:
        raise SystemExit(f"{variant} : aucune attente IOMMU pour ce scénario (IOMMU_DMA)")
    events = [(found.start(), "attached" if found.group(1) else "released",
               found.group(1) or found.group(2), int(found.group(3) or 0))
              for found in re.finditer(
                  r"^devmgr: (\S+) DMA of \d+ pages attached$|"
                  r"^iommu: domain of (\S+) released, (\d+) tables returned to its account$",
                  log, re.M)]
    attached = [event for event in events if event[1] == "attached"]
    released = [event for event in events if event[1] == "released"]
    expected = IOMMU_DMA[variant]
    if (len(attached), len(released)) != expected:
        raise SystemExit(f"{variant} : {len(attached)} parts attachées et {len(released)} domaines "
                         f"rendus, attendu {expected[0]} et {expected[1]}\n{log[-3000:]}")
    lent = [(found.start(), found.group(1)) for found in re.finditer(
        r"^devmgr: (\S+) lent memory of \d+ pages pinned and attached, \d+ IOMMU tables at most\r?$",
        log, re.M)]
    # Ce que coûtent les épingles en tables, au plus, chacune sous la borne
    # du gestionnaire (relecture de la 0.36.0, M1).
    costs = [(int(found.group(1)), int(found.group(2))) for found in re.finditer(
        r"^devmgr: \S+ lent memory of (\d+) pages pinned and attached, (\d+) IOMMU tables at most\r?$",
        log, re.M)]
    if any(tables > PIN_TABLES_MAX for _, tables in costs):
        raise SystemExit(f"{variant} : épingle au-delà de {PIN_TABLES_MAX} tables : {costs}")
    if len(lent) != IOMMU_LENT.get(variant, 0):
        raise SystemExit(f"{variant} : {len(lent)} mémoires prêtées attachées, attendu "
                         f"{IOMMU_LENT.get(variant, 0)}\n{log[-3000:]}")
    # Une mémoire prêtée n'est attachée qu'à une fonction dont la part
    # l'est déjà : le même domaine, payé par le même compte.
    for at, function in lent:
        if not any(event[2] == function and event[0] < at for event in attached):
            raise SystemExit(f"{variant} : mémoire prêtée de {function} attachée avant sa part")
    for at, _, function, tables in released:
        before = [event for event in attached if event[2] == function and event[0] < at]
        after = [event for event in attached if event[2] == function and event[0] > at]
        if not before or not after and variant not in IOMMU_FOR_GOOD:
            raise SystemExit(f"{variant} : domaine de {function} rendu sans attache avant et "
                             f"nouvelle attache après\n{log[-3000:]}")
        if tables < IOMMU_TABLES_MIN:
            raise SystemExit(f"{variant} : {tables} tables rendues pour {function}, "
                             f"au moins {IOMMU_TABLES_MIN} attendues")
    print(f"  IOMMU : {len(attached)} parts et {len(lent)} mémoires prêtées attachées, "
          f"{len(released)} domaines rendus, comme attendu, aucun accès bloqué")
    if costs:
        print("  épingles (pages, tables au plus) : "
              + ", ".join(f"{pages} p. {tables} t." for pages, tables in costs))


def main() -> int:
    # Sans image ni QEMU, donc avant tout contrôle de l'IOMMU.
    if sys.argv[1:] == ["essais"]:
        return trials()
    code = run()
    if code == 0 and IOMMU:
        variant = sys.argv[3] if len(sys.argv) > 3 else "entrees"
        iommu_checked(pathlib.Path(sys.argv[2]), variant)
    return code


def run() -> int:
    work = pathlib.Path(sys.argv[2])
    variant = sys.argv[3] if len(sys.argv) > 3 else "entrees"
    known = ("entrees", "mort", "ecran", "sans-controleur", "livre", "reseau", "reseau-mort", "reseau-refus", "wifi",
             "igd-absente", "igd-leurre", "igd-adoption", "igd-reprise", "igd-repetition", "igd-repetition-refus", "igd-revocation", "igd-revocation-refus",
             "igd-reclamation", "igd-emprunt", "igd-relance", "igd-insistance", "igd-projections", "igd-enlisement", "igd-demandes", "igd-tache",
             "igd-refus",
             "wifi-absente", "wifi-config", "wifi-intel-absente", "wifi-intel-leurre", "wifi-intel-quota",
             "wifi-intel-quota-leurre", "wifi-intel-quota-part", "wifi-intel-depart", "wifi-intel-depart-garde",
             *USB_VARIANTS,
             *DISK_VARIANTS, *PARTITION_VARIANTS, *GPU_VARIANTS, *SILENT_VARIANTS)
    if variant not in known:
        raise SystemExit(f"variante inconnue : {variant}")
    if variant in USB_VARIANTS:
        return check_usb(pathlib.Path(sys.argv[1]), work, variant)
    if variant in GPU_VARIANTS:
        return check_gpu(pathlib.Path(sys.argv[1]), work, variant)
    if variant in DISK_VARIANTS:
        return check_disk(pathlib.Path(sys.argv[1]), work, variant)
    if variant in SILENT_VARIANTS:
        return check_silent(pathlib.Path(sys.argv[1]), work, variant)
    if variant in PARTITION_VARIANTS:
        return check_partition(pathlib.Path(sys.argv[1]), work, variant)
    if variant in ("igd-absente", "igd-leurre", "igd-adoption", "igd-reprise", "igd-repetition-refus"):
        return check_intel_display(pathlib.Path(sys.argv[1]), work, variant)
    if variant == "igd-repetition":
        return check_rehearsal(pathlib.Path(sys.argv[1]), work)
    if variant == "igd-revocation":
        return check_revocation(pathlib.Path(sys.argv[1]), work)
    if variant == "igd-revocation-refus":
        return check_revocation_refused(pathlib.Path(sys.argv[1]), work)
    if variant in ("igd-reclamation", "igd-emprunt"):
        return check_reclaimed(pathlib.Path(sys.argv[1]), work, variant)
    if variant == "igd-insistance":
        return check_insistent(pathlib.Path(sys.argv[1]), work)
    if variant == "igd-refus":
        return check_refused_by_kernel(pathlib.Path(sys.argv[1]), work)
    if variant == "igd-tache":
        return check_stained(pathlib.Path(sys.argv[1]), work)
    if variant == "igd-demandes":
        return check_demands(pathlib.Path(sys.argv[1]), work)
    if variant == "igd-enlisement":
        return check_bogged_recall(pathlib.Path(sys.argv[1]), work)
    if variant == "igd-projections":
        return check_long_recall(pathlib.Path(sys.argv[1]), work)
    if variant == "igd-relance":
        return check_manager_restarted(pathlib.Path(sys.argv[1]), work)
    if variant == "wifi-intel-absente":
        return check_intel_wifi(pathlib.Path(sys.argv[1]), work)
    if variant == "wifi-intel-leurre":
        return check_intel_decoy(pathlib.Path(sys.argv[1]), work)
    if variant == "wifi-intel-quota-part":
        return check_intel_quota_part(pathlib.Path(sys.argv[1]), work)
    if variant in ("wifi-intel-depart", "wifi-intel-depart-garde"):
        return check_intel_departure(pathlib.Path(sys.argv[1]), work, variant.endswith("-garde"))
    if variant in ("wifi-intel-quota", "wifi-intel-quota-leurre"):
        return check_intel_quota(pathlib.Path(sys.argv[1]), work, variant.endswith("-leurre"))
    if variant in ("wifi", "wifi-absente", "wifi-config"):
        return check_wifi(pathlib.Path(sys.argv[1]), work, variant)
    if variant == "reseau":
        return check_network(pathlib.Path(sys.argv[1]), work)
    if variant == "reseau-refus":
        return check_network_refused(pathlib.Path(sys.argv[1]), work)
    if variant == "reseau-mort":
        return check_network_death(pathlib.Path(sys.argv[1]), work)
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
