#!/usr/bin/env python3
"""Extrait de l'en-tête publié de Linux les codes d'événements d'entrée.

Source indépendante des tables de `quartz-virtio-input` : le fichier
`linux/input-event-codes.h` des en-têtes de l'interface du noyau Linux
(paquet `linux-api-headers` ou équivalent), que la norme virtio reprend
pour virtio-input.

Usage : table-evdev.py EN-TÊTE FICHIER_DE_SORTIE

Le fichier de sortie a une ligne par constante `EV_*`, `SYN_*`, `KEY_*`,
`BTN_*`, `REL_*` et `ABS_*` de valeur numérique : nom, valeur décimale,
séparés par une tabulation. `tests/table_linux.rs` le rejoue dans le
décodeur.

Ce script n'est pas joué par la porte (il lui faut l'en-tête) ; le fichier
qu'il produit est suivi dans le dépôt.
"""
import pathlib
import re
import sys

DEFINE = re.compile(r"^#define\s+((?:EV|SYN|KEY|BTN|REL|ABS)_[A-Z0-9_]+)\s+(0x[0-9a-fA-F]+|[0-9]+)\b")


def main() -> int:
    header = pathlib.Path(sys.argv[1])
    out = pathlib.Path(sys.argv[2])
    lines = [
        "# Codes d'événements d'entrée de Linux, extraits de linux/input-event-codes.h.",
        "# Produit par scripts/table-evdev.py ; ne pas éditer à la main.",
        "# nom <TAB> valeur",
    ]
    count = 0
    for line in header.read_text(encoding="utf-8", errors="replace").splitlines():
        found = DEFINE.match(line)
        if found:
            lines.append(f"{found.group(1)}\t{int(found.group(2), 0)}")
            count += 1
    if count < 500:
        print(f"{header} : {count} constantes seulement", file=sys.stderr)
        return 1
    out.write_text("\n".join(lines) + "\n")
    print(f"{count} constantes dans {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
