#!/usr/bin/env python3
"""Chaque ligne du journal du service iwl tient dans une ligne de Line.

Line (quartz-rt) compose une ligne dans LINE_MAX octets, saut compris :
un morceau qui ne tient plus est laissé, et la fin de la ligne avec lui
(0.38.0 : le refus « needs more than 512 DMA pages » en perdait la fin).
Ce script liste chaque ligne que services/iwl/src/main.rs écrit, la
compose avec la largeur maximale de chaque valeur, et refuse :
- une ligne qui ne tient pas ;
- un texte de la liste absent des sources (liste périmée) ;
- un nombre d'endroits qui écrivent au journal différent de la liste
  (une ligne ajoutée sans être relue ici).
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
MAIN = ROOT / "services/iwl/src/main.rs"
RT = ROOT / "services/rt/src/lib.rs"


def read(path: str) -> str:
    return (ROOT / path).read_text(encoding="utf-8")


def constant(path: str, name: str) -> int:
    found = re.search(rf"pub const {name}: \w+ = ([0-9_]+);", read(path))
    if not found:
        sys.exit(f"lignes-iwl : {name} introuvable dans {path}")
    return int(found.group(1).replace("_", ""))


def longest(source: str, function: str) -> int:
    """La plus longue des chaînes que rend `function` (un `match`)."""
    body = re.search(rf"fn {function}\(.*?\n}}\n", source, re.S)
    if not body:
        sys.exit(f"lignes-iwl : fonction {function} introuvable")
    texts = re.findall(r'=> b"([^"]*)"', body.group(0))
    if not texts:
        sys.exit(f"lignes-iwl : aucune chaîne dans {function}")
    return max(len(text) for text in texts)


LINE_MAX = constant("crates/quartz-wire/src/journal.rs", "LINE_MAX")
PAGES = len(str(constant("crates/quartz-wire/src/registry.rs", "DMA_PAGES_MAX")))
SECTIONS = len(str(constant("crates/quartz-iwlwifi/src/ucode.rs", "MAX_SECTIONS")))
U32 = len(str(2**32 - 1))
U64 = len(str(2**64 - 1))
HEX32 = len("0x") + 8
PLACE = len("bb:dd.f")
SOURCE = MAIN.read_text(encoding="utf-8")
WHY = longest(SOURCE, "why")
FILE_WHY = longest(SOURCE, "file_why")
NAME = max(len(name) for name in re.findall(r'Ok\("(iwlwifi-[^"]*)"\)', read("crates/quartz-iwlwifi/src/ident.rs")))

# Le début commun des lignes du micrologiciel : taille du fichier sur 32
# bits (map_entry prend une longueur u32), version u32, IML au plus le
# fichier, au plus MAX_SECTIONS sections par part.
FILE = ["iwl: firmware file, ", U32, " bytes"]
DESCRIBED = FILE + [", version ", U32, ", IML ", U32, " bytes, sections ",
                    SECTIONS, "/", SECTIONS, "/", SECTIONS]

# (endroit, morceaux) : texte tel quel, ou largeur maximale d'une valeur.
# Un endroit qui écrit deux formes de ligne y figure deux fois.
LINES = [
    ("unanswered", ["iwl", ": ", "device manager", " does not answer after ", U64, " ms",
                    ", serving none"]),
    ("no card", ["iwl: no AX211 card, stopping"]),
    ("not given", ["iwl: card at ", PLACE, " refused (registers not given)"]),
    ("not mapped", ["iwl: card at ", PLACE, " refused (registers not mapped)"]),
    ("registers", ["iwl: card at ", PLACE, ", ", U64, " KiB of registers"]),
    ("no dma", ["iwl: DMA pages not given, identification only"]),
    # Les pages réclamées sont au plus DMA_PAGES_MAX (vérifié avant).
    ("dma", ["iwl: card at ", PLACE, ", ", PAGES, " DMA pages"]),
    ("no firmware", ["iwl: no firmware in the boot image"]),
    ("refused", FILE + [", refused (", FILE_WHY, ")"]),
    ("too big", DESCRIBED),
    ("too big, why", ["iwl: firmware needs more than ", PAGES, " DMA pages, not loaded"]),
    ("file", DESCRIBED + [", ", PAGES, " DMA pages"]),
    ("identity", ["iwl: hw rev ", HEX32, ", rf id ", HEX32, ", crf id ", HEX32, ", cnv id ",
                  HEX32, ", wfpm ", HEX32]),
    ("name", ["iwl: MAC ma, radio gf, firmware ", NAME]),
    ("other", ["iwl: MAC type ", HEX32, ", radio type ", HEX32, ", not served by this driver"]),
    ("alive", ["iwl: firmware ALIVE, LMAC ", U32, ".", U32, ", image loader not seen"]),
    ("alive", ["iwl: firmware answered status ", HEX32, ", not alive, LMAC ", U32, ".", U32,
               ", image loader not seen"]),
    ("given back", ["iwl: card given back (reset, MAC uninitialized)"]),
    ("NOT given back", ["iwl: card NOT given back, ", WHY]),
    ("not started", ["iwl: firmware not started, ", WHY]),
    ("j2", ["iwl: firmware loaded up to ALIVE (J2), serving none"]),
    ("j2 failed", ["iwl: firmware NOT loaded (J2 failed), serving none"]),
    ("j1", ["iwl: identification only, no firmware loaded, serving none"]),
    ("not identified", ["iwl: card not identified, ", WHY, ", serving none"]),
]


def main() -> int:
    errors = []
    sources = SOURCE + RT.read_text(encoding="utf-8")
    for site, pieces in LINES:
        width = sum(piece if isinstance(piece, int) else len(piece) for piece in pieces)
        # Le saut de ligne compte : LINE_MAX octets en tout.
        if width + 1 > LINE_MAX:
            errors.append(f"« {site} » : {width + 1} octets, saut compris, pour {LINE_MAX}")
        for piece in pieces:
            if isinstance(piece, str) and f'b"{piece}' not in sources and piece != "iwl":
                errors.append(f"« {site} » : texte « {piece} » absent des sources")
    sites = len(re.findall(r"\.say\(\)", SOURCE)) + len(re.findall(r'say\(b"iwl: [^"]*\\n"\)', SOURCE))
    listed = len({site for site, _ in LINES})
    if sites != listed:
        errors.append(f"{sites} endroits écrivent au journal, {listed} sont listés ici")
    for error in errors:
        print(f"lignes-iwl : {error}", file=sys.stderr)
    if errors:
        return 1
    print(f"lignes-iwl : {len(LINES)} lignes, {listed} endroits, toutes sous {LINE_MAX} octets")
    return 0


if __name__ == "__main__":
    sys.exit(main())
