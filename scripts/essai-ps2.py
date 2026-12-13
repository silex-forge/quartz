#!/usr/bin/env python3
"""Scénario QEMU du pilote PS/2 : le service démarre sur Basalte, met le
contrôleur i8042 en service, puis doit rendre les frappes et les mouvements
injectés par le moniteur de QEMU.

Usage : essai-ps2.py <partition de démarrage> <dossier de travail>

La partition vient de `scripts/services.sh ps2 trace` (le service y écrit
chaque événement dans le journal du noyau, relu ici sur le port série).

Ce que cela prouve : sur l'i8042 de QEMU, le service prend ses ports et ses
deux lignes d'interruption à Basalte, et rend la touche, le mouvement, le
bouton et la molette envoyés. Ce que cela ne prouve pas : un contrôleur
réel, ni un clavier qui répond autrement que celui de QEMU.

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
DEADLINE_S = 90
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
    def __init__(self, esp: pathlib.Path, work: pathlib.Path):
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
            "qemu-system-x86_64", "-machine", "q35", *cpu, "-m", "256M",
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
            if "ps2: FAILED" in self.log() or self.qemu.poll() is not None:
                break
            time.sleep(0.05)
        raise SystemExit(f"attendu et jamais vu : {pattern}\n--- journal\n{self.log()[-3000:]}")

    def mark(self) -> int:
        return len(self.log())

    def events(self, *events: dict) -> None:
        self.command("input-send-event", events=list(events))

    def close(self) -> None:
        self.qemu.kill()
        self.qemu.wait()


def key(code: str, down: bool) -> dict:
    return {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": code}}}


def button(name: str, down: bool) -> dict:
    return {"type": "btn", "data": {"down": down, "button": name}}


def move(axis: str, value: int) -> dict:
    return {"type": "rel", "data": {"axis": axis, "value": value}}


def main() -> int:
    machine = Machine(pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]))
    try:
        machine.expect(r"^ps2: keyboard ready \(set 2\)$")
        machine.expect(r"^ps2: mouse ready \(wheel(, 5 buttons)?\)$")

        # Clavier : A (usage 04), puis Maj gauche tenue (e1) pendant Z (1d),
        # puis une touche à préfixe E0, flèche droite (4f).
        for code, usage in [("a", "04"), ("shift", "e1"), ("z", "1d"), ("right", "4f")]:
            start = machine.mark()
            machine.events(key(code, True))
            machine.expect(rf"^ps2: key {usage} pressed$", start)
            if code == "shift":
                continue
            start = machine.mark()
            machine.events(key(code, False))
            machine.expect(rf"^ps2: key {usage} released$", start)
        start = machine.mark()
        machine.events(key("shift", False))
        machine.expect(r"^ps2: key e1 released$", start)

        # Souris : vers la droite et vers le bas (le protocole compte vers
        # le haut : dy négatif), bouton gauche, molette.
        start = machine.mark()
        machine.events(move("x", 7), move("y", 5))
        found = machine.expect(r"^ps2: mouse dx \+(\d+) dy -(\d+) wheel \+0 buttons 00$", start)
        if (int(found[1]), int(found[2])) != (7, 5):
            raise SystemExit(f"mouvement rendu : {found[0]}")
        start = machine.mark()
        machine.events(button("left", True))
        machine.expect(r"^ps2: mouse dx \+0 dy \+0 wheel \+0 buttons 01$", start)
        start = machine.mark()
        machine.events(button("left", False))
        machine.expect(r"^ps2: mouse dx \+0 dy \+0 wheel \+0 buttons 00$", start)
        start = machine.mark()
        machine.events(button("wheel-up", True), button("wheel-up", False))
        machine.expect(r"^ps2: mouse dx \+0 dy \+0 wheel [+-]1 buttons 00$", start)

        log = machine.log()
        for refused in ["ps2: FAILED", "panic", "restarting"]:
            if refused in log:
                raise SystemExit(f"« {refused} » dans le journal\n{log[-3000:]}")
        print("essai-ps2 : clavier (4 touches, appuis et relâchements) et souris "
              "(mouvement, bouton, molette) rendus par le service")
        for line in log.splitlines():
            if line.startswith("ps2: "):
                print("  " + line)
        return 0
    finally:
        machine.close()


if __name__ == "__main__":
    sys.exit(main())
