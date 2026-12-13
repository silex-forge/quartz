#!/usr/bin/env python3
"""Scénario QEMU des pilotes de Quartz : sur Basalte, le pilote PS/2 et le
pilote de l'écran servent un client, le témoin, qui tient la place du
compositeur.

Usage : essai-pilotes.py <partition de démarrage> <dossier de travail> [mort|ecran]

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
capture de l'écran.

La variante `ecran` échoue sur Basalte 0.7.6 : le noyau donne le tampon
d'écran sans le droit `TRANSFER`, aucun message ne peut l'emporter
(exigence QB-15). Le pilote le dit au journal.

Ce que cela ne prouve pas : un contrôleur réel, un clavier qui répond
autrement que celui de QEMU, ni le refus d'un second client de l'écran
(prouvé sur l'hôte seulement).

Commande lourde (QEMU) : sur une machine partagée, à lancer sous un plafond
de mémoire.
"""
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
    def __init__(self, esp: pathlib.Path, work: pathlib.Path, machine: str = "q35"):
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


def press(machine: Machine, code: str, usage: str, release: bool = True) -> None:
    start = machine.mark()
    machine.events(key(code, True))
    machine.expect(rf"^witness: key {usage} pressed$", start)
    if release:
        start = machine.mark()
        machine.events(key(code, False))
        machine.expect(rf"^witness: key {usage} released$", start)


def check_input(machine: Machine) -> None:
    """Le témoin reçoit ce que le moniteur de QEMU envoie."""
    # Clavier : A (usage 04), puis Maj gauche tenue (e1) pendant Z (1d),
    # puis une touche à préfixe E0, flèche droite (4f).
    press(machine, "a", "04")
    press(machine, "shift", "e1", release=False)
    press(machine, "z", "1d")
    press(machine, "right", "4f")
    start = machine.mark()
    machine.events(key("shift", False))
    machine.expect(r"^witness: key e1 released$", start)

    # Souris : vers la droite et vers le bas (le protocole compte vers
    # le haut : dy négatif), bouton gauche, molette.
    start = machine.mark()
    machine.events(move("x", 7), move("y", 5))
    found = machine.expect(r"^witness: pointer dx \+(\d+) dy -(\d+) wheel \+0 buttons 00$", start)
    if (int(found[1]), int(found[2])) != (7, 5):
        raise SystemExit(f"mouvement rendu : {found[0]}")
    start = machine.mark()
    machine.events(button("left", True))
    machine.expect(r"^witness: pointer dx \+0 dy \+0 wheel \+0 buttons 01$", start)
    start = machine.mark()
    machine.events(button("left", False))
    machine.expect(r"^witness: pointer dx \+0 dy \+0 wheel \+0 buttons 00$", start)
    start = machine.mark()
    machine.events(button("wheel-up", True), button("wheel-up", False))
    machine.expect(r"^witness: pointer dx \+0 dy \+0 wheel [+-]1 buttons 00$", start)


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


def main() -> int:
    work = pathlib.Path(sys.argv[2])
    variant = sys.argv[3] if len(sys.argv) > 3 else "entrees"
    if variant not in ("entrees", "mort", "ecran", "sans-controleur"):
        raise SystemExit(f"variante inconnue : {variant}")
    if variant == "sans-controleur":
        return check_absent(pathlib.Path(sys.argv[1]), work)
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
        machine.expect(r"^witness: inventory 5 tables = .*\bMCFG\b")
        machine.expect(r"^witness: inventory read, \d+ lines$")
        # Un abonné part toujours d'un état perdu, puis apprend ce que le
        # pilote a trouvé.
        machine.expect(r"^witness: state lost$")
        machine.expect(r"^witness: present keyboard pointer$")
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
