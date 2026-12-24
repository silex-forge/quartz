#!/usr/bin/env python3
"""Chaque ligne du journal du service iwl tient dans une ligne de Line.

Line (quartz-rt) compose une ligne dans LINE_MAX octets, saut compris :
un morceau qui ne tient plus est laissé, et la fin de la ligne avec lui
(0.38.0 : le refus « needs more than 512 DMA pages » en perdait la fin).
Ce script liste chaque ligne que services/iwl/src écrit (par journal.rs
seul, depuis la 0.39.2 : scripts/lignes-wifi.py), la
compose avec la largeur maximale de chaque valeur, et refuse :
- une ligne qui ne tient pas ;
- un texte de la liste absent des sources (liste périmée) ;
- un nombre d'endroits qui écrivent au journal différent de la liste
  (une ligne ajoutée sans être relue ici) ;
- une lecture de l'adresse MAC autre que celle de ses trois premiers
  octets (ses trois derniers ne vont jamais au journal). Depuis la 0.39.0,
  c'est d'abord le type qui l'empêche (`nvm::MacAddress`, sans `Debug` ni
  `Display`, `Ready` au `Debug` masqué) ; ce contrôle refuse en plus tout
  accès du service aux six octets ;
- une sortie du service après la réclamation de la carte qui ne passe pas
  par `part::exit` (et son `Clear`) : `process_exit` hors de ses fonctions
  permises, `fail` après `bring_up`, ou `Clear::untouched` hors des
  endroits où aucune adresse de la part n'a été donnée à la carte
  (relecture de b054d21, p1 : c'est le flot du service qui tient la part,
  pas le type seul).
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
JOURNAL = ROOT / "services/iwl/src/journal.rs"
SERVICE = MAIN.read_text(encoding="utf-8")
SOURCE = SERVICE + JOURNAL.read_text(encoding="utf-8")
WHY = longest(SOURCE, "why")
STEP = longest(SOURCE, "step")
BOUND = longest(SOURCE, "bound")
FILE_WHY = longest(SOURCE, "file_why")
PNVM_WHY = longest(SOURCE, "pnvm_why")
# Les raisons du noyau (`quartz_rt::kernel_why`), et celles d'une entrée de
# l'image non projetée (`EntryRefused::why` : le noyau, ou une longueur
# menteuse).
KERNEL = longest(RT.read_text(encoding="utf-8"), "kernel_why")
ENTRY = max(KERNEL, len("longer than its memory"))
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
    ("not taken", ["iwl: FAILED card at ", PLACE, ", registers not taken (", KERNEL, ")"]),
    ("not mapped", ["iwl: card at ", PLACE, " refused (registers not mapped, ", KERNEL, ")"]),
    ("dma not mapped", ["iwl: FAILED DMA pages not taken or mapped (", KERNEL,
                        "), identification only"]),
    ("wait refused", ["iwl: wait refused by the kernel (", KERNEL, ")"]),
    # `FIRMWARE_ENTRY`, une `&str` du service.
    ("entry refused", ["iwl", ": FAILED boot entry ", len("iwl_ucode"), " not mapped (", ENTRY, ")"]),
    ("entry refused", ["iwl", ": FAILED boot entry ", len("iwl_pnvm"), " not mapped (", ENTRY,
                            ")"]),
    ("left untouched", ["iwl: card at ", PLACE, " left untouched, firmware not mapped, exit ", U64]),
    ("registers", ["iwl: card at ", PLACE, ", ", U64, " KiB of registers"]),
    ("no dma", ["iwl: DMA pages not given, identification only"]),
    # Les pages réclamées sont au plus DMA_PAGES_MAX (vérifié avant).
    ("dma", ["iwl: card at ", PLACE, ", ", PAGES, " DMA pages"]),
    ("no firmware", ["iwl: no firmware in the boot image"]),
    ("refused", FILE + [", refused (", FILE_WHY, ")"]),
    # Le PNVM : sa taille sur 32 bits, ses pages au plus DMA_PAGES_MAX.
    ("no pnvm", ["iwl: no PNVM in the boot image"]),
    ("pnvm file", ["iwl: PNVM file, ", U32, " bytes", ", up to ", PAGES, " DMA pages, in one block"]),
    ("pnvm refused", ["iwl: PNVM file, ", U32, " bytes", ", refused (", PNVM_WHY, ")"]),
    # Écarté pour ne pas empêcher le micrologiciel (relecture de f4da7ed, q4).
    ("pnvm set aside", ["iwl: PNVM file, ", U32, " bytes", ", ", PAGES, " DMA pages, set aside (part over ",
                        PAGES, ")"]),
    ("sku", ["iwl: SKU", " ", HEX32, " ", HEX32, " ", HEX32,
                      ", no PNVM in the image, J3 not tried"]),
    ("sku", ["iwl: SKU", " ", HEX32, " ", HEX32, " ", HEX32, ", PNVM version ", HEX32, ", ",
                   2, " pieces, ", U32, " bytes"]),
    ("sku", ["iwl: SKU", " ", HEX32, " ", HEX32, " ", HEX32, ", PNVM unversioned", ", ",
                   2, " pieces, ", U32, " bytes"]),
    ("sku", ["iwl: SKU", " ", HEX32, " ", HEX32, " ", HEX32, ", PNVM refused (", PNVM_WHY,
                      "), J3 not tried"]),
    # Le refus du fichier, dit avant la réclamation, rappelé avec sa raison (q2).
    ("sku", ["iwl: SKU", " ", HEX32, " ", HEX32, " ", HEX32, ", PNVM refused (", PNVM_WHY,
                             "), J3 not tried"]),
    ("sku", ["iwl: SKU", " ", HEX32, " ", HEX32, " ", HEX32, ", PNVM set aside, J3 not tried"]),
    ("too big", DESCRIBED),
    ("too big, why", ["iwl: firmware needs more than ", PAGES, " DMA pages, not loaded"]),
    ("file", DESCRIBED + [", ", PAGES, " DMA pages"]),
    ("identity", ["iwl: hw rev ", HEX32, ", rf id ", HEX32, ", crf id ", HEX32, ", cnv id ",
                  HEX32, ", wfpm ", HEX32]),
    ("name", ["iwl: MAC ma, radio gf, firmware ", NAME]),
    ("other", ["iwl: MAC type ", HEX32, ", radio type ", HEX32, ", not served by this driver"]),
    ("alive", ["iwl: firmware ALIVE, LMAC ", U32, ".", U32, ", image loader not seen",
               ", via INT+MSI-X"]),
    ("alive", ["iwl: firmware answered status ", HEX32, ", not alive, LMAC ", U32, ".", U32,
               ", image loader not seen", ", via INT+MSI-X"]),
    ("given back", ["iwl: card given back (reset, MAC uninitialized)"]),
    ("NOT given back", ["iwl: card NOT given back, ", WHY]),
    ("not started", ["iwl: firmware not started, ", WHY]),
    ("j2 failed", ["iwl: firmware NOT loaded (J2 failed), serving none"]),
    ("j2, no pnvm", ["iwl: firmware loaded (J2), no PNVM for this card, serving none"]),
    ("j3 failed", ["iwl: firmware NOT initialized (J3 failed), serving none"]),
    ("j3", ["iwl: firmware initialized (J3), serving none"]),
    ("init stopped", ["iwl: init stopped at ", STEP, ", ", WHY]),
    ("init stopped", ["iwl: init stopped at ", STEP, ", ", "the firmware raised a fault"]),
    # Diagnostic d'un arrêt : registres, tables d'erreur, descripteur, en-tête.
    ("fault causes", ["iwl: fault causes, CSR_INT ", HEX32, ", MSI-X ", HEX32]),
    # Une table non lue, et pourquoi : l'adresse que dit l'ALIVE, et celle
    # du fichier quand elles diffèrent (n1 de la relecture du correctif).
    ("error table", ["iwl: ", "UMAC", " error table ", "not given by the ALIVE"]),
    ("error table", ["iwl: ", "UMAC", " error table ", HEX32, " not read (the file gives none)"]),
    ("error table", ["iwl: ", "UMAC", " error table ", HEX32, " not read (the file gives ", HEX32,
                     ")"]),
    ("error table", ["iwl: ", "UMAC", " error table ", "not read (misaligned)"]),
    ("error table", ["iwl: ", "UMAC", " error table ", "not read (MAC access refused)"]),
    ("error log", ["iwl: ", "UMAC", " error ", HEX32, " (PNVM data is missing)", ", table ", HEX32,
                   ", valid ", HEX32]),
    ("error words", ["iwl: ", "UMAC", " words"] + [" ", HEX32] * 8),
    ("used entry", ["iwl: refused used entry 0x", 2, " of 0x", 2, ", rbid 0x", 4]),
    ("frame", ["iwl: refused frame (", BOUND, "), rbid 0x", 2, ", len_n_flags ", HEX32,
               ", group 0x", 2, ", cmd 0x", 2, ", seq 0x", 4]),
    # Quatre en-têtes au plus (`init::LAST_FRAMES`) : groupe/numéro,
    # séquence, `len_n_flags`.
    ("last frames", ["iwl: last frames", " ", 2, "/", 2, " ", 4, " ", 8]
     + [", ", 2, "/", 2, " ", 4, " ", 8] * 3),
    ("last frames", ["iwl: last frames", " none"]),
    ("pnvm status", ["iwl: PNVM status ", HEX32, ", ", U32, " frames not awaited"]),
    ("pnvm status", ["iwl: PNVM not answered", ", ", U32, " frames not awaited"]),
    # Le filtre de l'adresse de la carte (n2).
    ("masked", ["iwl: ", 3, " diagnostic fields cleared, they held the card's address"]),
    ("unchecked", ["iwl: diagnostic not checked against the card's address (unread)"]),
    # Une carte qui n'a pas confirmé son arrêt (n3).
    ("cut", ["iwl: bus mastering cut by the device manager, DMA part given back, exit ", U64]),
    ("not cut", ["iwl: bus mastering NOT cut (", max(KERNEL, len("answer out of protocol")),
                 "), DMA part kept, serving none"]),
    ("trial departure", ["iwl: card at departure NOT confirmed (trial)"]),
    # `park` : une réception refusée, puis l'horloge (p3) ; une seule
    # ligne, choisie entre deux.
    ("parked", ["iwl: receive and clock refused, parked without end"]),
    ("parked", ["iwl: receive, clock and wait refused, parked yielding"]),
    ("receive", ["iwl: FAILED receive"]),
    ("handshake", ["iwl: reset handshake acknowledged"]),
    ("no handshake", ["iwl: reset handshake not acknowledged in 200 ms"]),
    ("pnvm not asked", ["iwl: PNVM not asked (no SKU)"]),
    ("pnvm", ["iwl: PNVM given, firmware status ", HEX32]),
    # Version sur deux octets, adresses sur un, trames ignorées sur 32 bits.
    ("init complete", ["iwl: INIT_COMPLETE, NVM 0x", 4, ", ", 3, " addresses, OTP ", "filled",
                       ", ", U32, " frames not awaited"]),
    ("bands", ["iwl: bands", " 2.4", " 5", " GHz,", " 11n", " 11ac", " 11ax", ", tx chains ",
               HEX32, ", rx chains ", HEX32, ", LAR off"]),
    # Trois octets de l'adresse, jamais les trois derniers.
    ("mac", ["iwl: MAC address ", len("aa:bb:cc:xx:xx:xx")]),
    ("j1", ["iwl: identification only, no firmware loaded, serving none"]),
    ("not identified", ["iwl: card not identified, ", WHY, ", serving none"]),
]


def functions(source: str) -> list[tuple[str, int, int]]:
    """(nom, début, fin) de chaque fonction de premier niveau ou d'un module
    en ligne : du `fn` à la première accolade fermante en début de ligne de
    même retrait."""
    found = []
    for match in re.finditer(r'^( *)(?:pub(?:\([a-z]+\))? )?(?:const )?(?:extern "C" )?fn (\w+)', source, re.M):
        indent = match.group(1)
        end = source.find(f"\n{indent}}}\n", match.end())
        found.append((match.group(2), match.start(), end if end >= 0 else len(source)))
    return found


def enclosing(spans: list[tuple[str, int, int]], at: int) -> str:
    inside = [(start, name) for name, start, end in spans if start <= at < end]
    return max(inside)[1] if inside else "?"


def exits(source: str) -> list[str]:
    """Les sorties du service hors de leur place (p1)."""
    errors = []
    spans = functions(source)
    # Avant toute part (fail, l'arrêt sans carte, l'entrée refusée de
    # bring_up) ou avec la preuve (part::exit).
    allowed = {"fail", "exit", "claim", "bring_up"}
    for match in re.finditer(r"\bprocess_exit\(", source):
        name = enclosing(spans, match.start())
        if name not in allowed:
            errors.append(f"process_exit dans {name}, hors de {sorted(allowed)}")
    main_span = next((span for span in spans if span[0] == "basalte_main"), None)
    if main_span is None:
        return errors + ["basalte_main introuvable"]
    up = source.find("bring_up(", main_span[1])
    if not main_span[1] < up < main_span[2]:
        errors.append("bring_up introuvable dans basalte_main")
    for match in re.finditer(r"\bfail\(b", source):
        name = enclosing(spans, match.start())
        if name != "basalte_main" or match.start() > up:
            errors.append(f"fail dans {name}, après la réclamation ou hors de basalte_main")
    for match in re.finditer(r"Clear::untouched\(\)", source):
        name = enclosing(spans, match.start())
        if name not in {"load", "drive", "basalte_main"}:
            errors.append(f"Clear::untouched dans {name}")
    return errors


def main() -> int:
    errors = exits(SERVICE)
    sources = SOURCE + RT.read_text(encoding="utf-8")
    for site, pieces in LINES:
        width = sum(piece if isinstance(piece, int) else len(piece) for piece in pieces)
        # Le saut de ligne compte : LINE_MAX octets en tout.
        if width + 1 > LINE_MAX:
            errors.append(f"« {site} » : {width + 1} octets, saut compris, pour {LINE_MAX}")
        for piece in pieces:
            if isinstance(piece, str) and f'b"{piece}' not in sources and piece != "iwl":
                errors.append(f"« {site} » : texte « {piece} » absent des sources")
    # L'adresse MAC n'est jamais écrite entière : le service n'en lit que
    # les trois premiers octets, en un seul endroit, et jamais les six.
    uses = re.findall(r"\.mac\b[^\n]*", SOURCE)
    if uses != [".mac.masked())"]:
        errors.append(f"adresse MAC lue ailleurs qu'en ses trois premiers octets : {uses}")
    for forbidden in ("octets_for_mac_config", "mac_address(", "{ mac", "MacAddress"):
        if forbidden in SOURCE:
            errors.append(f"le service touche à l'adresse MAC entière : « {forbidden} »")
    sites = (len(re.findall(r"\.say\(\)", SOURCE))
             + len(re.findall(r'say\(\s*b"iwl: [^"]*\\n"\s*,?\s*\)', SOURCE))
             + len(re.findall(r"say\(if ", SOURCE)))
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
