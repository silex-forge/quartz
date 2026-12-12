#!/usr/bin/env python3
"""Capture du jeu de codes 2 sur le contrôleur i8042 de QEMU.

Source indépendante des tables de `quartz-ps2` : chaque touche est envoyée
par la commande `send-key` du moniteur de QEMU, et les octets que le clavier
PS/2 émulé rend sont relus sur le port `0x60`, traduction du contrôleur
coupée (sans quoi l'i8042 rend du jeu 1). Les tables de QEMU viennent de
`keycodemapdb`, pas de ce dépôt.

Le programme invité est un secteur d'amorçage de 44 octets, écrit ici en
code machine (aucun assembleur, aucun compilateur) :

    cli
    attendre que le tampon d'entrée du contrôleur soit vide
    out 0x64, 0x60        ; commande « écrire l'octet de commande »
    attendre encore
    out 0x60, 0x24        ; ni interruption, ni souris, ni traduction
    out 0xE9, 'R'         ; prêt
    boucle : attendre un octet (bit 0 de 0x64), le lire en 0x60,
             l'écrire tel quel sur le port de mise au point 0xE9

Usage : capture-set2.py RÉPERTOIRE_DE_TRAVAIL FICHIER_DE_SORTIE

Le fichier de sortie a une ligne par touche : nom QEMU, octets de
l'appui, octets du relâchement (hexadécimal), séparés par des tabulations ;
pour une combinaison (`ctrl+pause`), tout le flux est dans la première
colonne.
`tests/capture_qemu.rs` de `quartz-ps2` le rejoue dans le décodeur.

Ce script n'est pas joué par la porte (il lui faut QEMU) ; le fichier
qu'il produit est suivi dans le dépôt.
"""
import json
import pathlib
import socket
import subprocess
import sys
import time

BOOT = bytes.fromhex(
    "fa"            # cli
    "e464a80275fa"  # in al,0x64 ; test al,2 ; jnz
    "b060e664"      # mov al,0x60 ; out 0x64,al
    "e464a80275fa"  # attendre
    "b024e660"      # mov al,0x24 ; out 0x60,al
    "b052e6e9"      # mov al,'R' ; out 0xe9,al
    "e464a80174fa"  # in al,0x64 ; test al,1 ; jz
    "e460e6e9"      # in al,0x60 ; out 0xe9,al
    "ebf4"          # jmp boucle
)

LETTERS = list("abcdefghijklmnopqrstuvwxyz")
DIGITS = list("1234567890")
KEYS = (
    LETTERS + DIGITS + [
        "ret", "esc", "backspace", "tab", "spc", "minus", "equal",
        "bracket_left", "bracket_right", "backslash", "semicolon",
        "apostrophe", "grave_accent", "comma", "dot", "slash", "caps_lock",
    ]
    + [f"f{n}" for n in range(1, 13)]
    + [
        "print", "scroll_lock", "pause", "insert", "home", "pgup", "delete",
        "end", "pgdn", "right", "left", "down", "up", "num_lock",
        "kp_divide", "kp_multiply", "kp_subtract", "kp_add", "kp_enter",
    ]
    + [f"kp_{n}" for n in "1234567890"]
    + [
        "kp_decimal", "less", "compose", "ctrl", "shift", "alt", "meta_l",
        "ctrl_r", "shift_r", "alt_r", "meta_r",
    ]
)
# Combinaisons dont le code change avec le modificateur tenu.
COMBOS = [["ctrl", "pause"], ["alt", "print"]]

HOLD_MS = 400


def main() -> int:
    work = pathlib.Path(sys.argv[1])
    out = pathlib.Path(sys.argv[2])
    work.mkdir(parents=True, exist_ok=True)
    image = work / "set2-boot.img"
    image.write_bytes(BOOT.ljust(510, b"\0") + b"\x55\xaa")
    raw = work / "set2-raw.bin"
    raw.write_bytes(b"")
    sock_path = work / "set2-qmp.sock"
    if sock_path.exists():
        sock_path.unlink()
    qemu = subprocess.Popen([
        "qemu-system-x86_64", "-display", "none", "-no-reboot",
        "-drive", f"format=raw,file={image}",
        "-debugcon", f"file:{raw}",
        "-qmp", f"unix:{sock_path},server=on,wait=off",
    ])
    try:
        for _ in range(100):
            if sock_path.exists():
                break
            time.sleep(0.1)
        qmp = socket.socket(socket.AF_UNIX)
        qmp.connect(str(sock_path))
        stream = qmp.makefile("rw")

        def command(name: str, **arguments) -> dict:
            stream.write(json.dumps({"execute": name, "arguments": arguments}) + "\n")
            stream.flush()
            while True:
                answer = json.loads(stream.readline())
                if "return" in answer or "error" in answer:
                    return answer

        stream.readline()  # bannière
        command("qmp_capabilities")
        version = command("query-version")["return"]["qemu"]
        for _ in range(200):
            if raw.read_bytes().endswith(b"R"):
                break
            time.sleep(0.1)
        else:
            print("le secteur d'amorçage n'a pas dit « prêt »", file=sys.stderr)
            return 1

        def delta(start: int) -> bytes:
            return raw.read_bytes()[start:]

        def settle(start: int) -> bytes:
            """Attend des octets après `start`, puis que leur suite arrive."""
            for _ in range(500):
                if raw.stat().st_size > start:
                    break
                time.sleep(0.01)
            time.sleep(HOLD_MS / 4000)
            return delta(start)

        lines = [
            "# Jeu de codes 2 relu sur le port 0x60 de l'i8042 de QEMU "
            f"{version['major']}.{version['minor']}.{version['micro']}, traduction coupée.",
            "# Produit par scripts/capture-set2.py ; ne pas éditer à la main.",
            "# nom QEMU <TAB> appui <TAB> relâchement",
        ]
        for keys in [[key] for key in KEYS] + COMBOS:
            start = raw.stat().st_size
            answer = command(
                "send-key",
                keys=[{"type": "qcode", "data": key} for key in keys],
                **{"hold-time": HOLD_MS},
            )
            if "error" in answer:
                print(f"{keys} : {answer['error']['desc']}", file=sys.stderr)
                return 1
            if len(keys) > 1:
                # Combinaison : tout le flux, appuis et relâchements, dans
                # la première colonne.
                # QEMU attend `hold-time` après chaque appui et chaque
                # relâchement de la suite.
                time.sleep(HOLD_MS * (2 * len(keys) + 1) / 1000)
                make = delta(start)
                both = make
            else:
                make = settle(start)
                both = make + settle(start + len(make))
            # Pause n'a pas de relâchement : sa seconde colonne reste vide.
            if not make:
                print(f"{keys} : aucun octet", file=sys.stderr)
                return 1
            lines.append("\t".join(["+".join(keys), make.hex(" "), both[len(make):].hex(" ")]))
        out.write_text("\n".join(lines) + "\n")
        print(f"{len(lines) - 3} captures dans {out}")
        return 0
    finally:
        qemu.kill()
        qemu.wait()


if __name__ == "__main__":
    sys.exit(main())
