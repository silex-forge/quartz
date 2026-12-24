#!/usr/bin/env python3
"""Rien de ce qu'un service de Quartz écrit ne porte un nom de réseau, une
adresse entière, une trame, une clé ou un numéro de série (0.39.2, essai sur
matériel réel du 2026-12-24 : le journal se lit dans le Terminal).

Trois contrôles, sur les sources :
- aucune structure de `crates/` qui tient un nom, une adresse, une trame,
  une clé ou un numéro de série ne dérive `Debug` : elle l'écrit à la main,
  par `quartz_wire::discreet` ;
- `services/wifi` et `services/net` n'écrivent au journal que par leur
  module `journal.rs`, où un texte libre est `'static` et où un nom ou une
  adresse ne se lit que pour `masked` ou `discreet` ;
- dans tout autre service, une fonction qui écrit au journal ne lit ni nom,
  ni adresse, ni numéro de série, sauf pour les masquer ; nulle part une
  mise en forme par `core::fmt`.

Le contenu des lignes et des sorties `Debug` est jugé par les essais
(tests/discret.rs de quartz-80211, tests/journal.rs de quartz-rtw89), et le
journal entier de chaque scénario par scripts/essai-pilotes.py
(`indiscreet`). `quartz-iwld` a en plus la liste exacte de ses lignes,
scripts/lignes-iwl.py.

Usage : lignes-wifi.py            (contrôle, après ses propres essais)
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
# Services dont `journal.rs` est la seule sortie : ils tiennent des noms ou
# des adresses.
JOURNALS = ["wifi", "net"]
# Programmes de l'hôte et boîte à outils des lignes elle-même.
NOT_SERVICES = ["image", "rt"]
SECRET_NAME = re.compile(r"^(ssid|bssid|mac|sta|frame|payload|report|elements|key|keys|pmk|ptk|gtk|passphrase|serial)$")
SECRET_TYPE = re.compile(r"\[u8; ?(6|16|SSID_MAX|CCMP_KEY_BYTES)\]")
# Ce qui porte un de ces noms sans rien de secret, avec la raison.
ALLOWED = {
    ("phy.rs", "RfH2c"): "tables radio du fichier du micrologiciel",
}
SAID = re.compile(r"\.(ssid|bssid|mac|serial)\b")


def derived(name: str, source: str) -> list[str]:
    """Les types de `source` qui dérivent `Debug` en tenant un secret."""
    found = []
    for match in re.finditer(
            r"#\[derive\(([^)]*)\)\]\n(?:\s*(?:#\[|//)[^\n]*\n)*\s*(?:pub(?:\([a-z]+\))? )?"
            r"(?:struct|enum) (\w+)[^{;(]*(\{.*?\n\}|\(.*?\);|;)", source, re.S):
        traits, kind, body = match.groups()
        if not re.search(r"\bDebug\b", traits) or (name, kind) in ALLOWED:
            continue
        body = re.sub(r"//[^\n]*", "", body)
        fields = re.findall(r"(\w+): ([^,\n]+)", body)
        if any(SECRET_NAME.match(field) and "u8" in of or SECRET_TYPE.search(of) for field, of in fields) \
                or (body.startswith("(") and SECRET_TYPE.search(body)):
            found.append(kind)
    return found


def spoken(source: str) -> list[str]:
    """Les fonctions de `source` qui écrivent au journal en lisant un nom ou
    une adresse hors de `discreet`, ou qui mettent en forme par `Debug`."""
    found = []
    if re.search(r"\{[^{}\n]*:[^{}\n]*\?\}|\bdbg!|write!\(|format_args!", source):
        found.append("(mise en forme par core::fmt)")
    for match in re.finditer(r"^( *)(?:pub(?:\([a-z]+\))? )?(?:const )?fn (\w+)", source, re.M):
        end = source.find(f"\n{match[1]}}}\n", match.end())
        body = source[match.end():end if end >= 0 else len(source)]
        if not re.search(r"\bLine::new\(|\bsay\(", body):
            continue
        body = re.sub(r"//[^\n]*", "", body)
        body = re.sub(r"\bmasked\([^()]*(?:\(\))?\)|discreet::\w+\([^|]*?\)", "", body)
        # Lue pour l'usage, pas pour le journal : une liaison (`let mac =`),
        # que les scénarios jugent.
        body = re.sub(r"let mac = client\.mac\(\);|ready\.mac\.manufacturer\(\)", "", body)
        if SAID.search(body):
            found.append(match[2])
    return found


def beside(source: str) -> list[str]:
    """Ce que `source`, hors de `journal.rs`, écrit au journal lui-même."""
    source = re.sub(r"//[^\n]*", "", source)
    return re.findall(r"\bLine\b|(?<!journal::)\bsay\(|\bdebug_write\b|\b\w+_line\(", source)


def free(source: str) -> list[str]:
    """Les fonctions publiques d'un `journal.rs` qui prennent un texte libre
    sans le donner à `discreet`."""
    found = []
    for match in re.finditer(r"^pub fn (\w+)\((.*?)\) \{\n(.*?)^\}", source, re.M | re.S):
        if re.search(r"&(?:mut )?(?:\[u8\]|str)", match[2]) and "discreet::" not in match[3]:
            found.append(match[1])
    return found


def trials() -> None:
    """Le contrôle voit ce qu'il doit refuser."""
    leak = "#[derive(Debug, Clone)]\npub struct A {\n    /// x\n    pub bssid: [u8; 6],\n}\n"
    assert derived("a.rs", leak) == ["A"]
    assert derived("a.rs", leak.replace("Debug, ", "")) == []
    assert derived("a.rs", leak.replace("bssid: [u8; 6]", "frame: &'a [u8]")) == ["A"]
    assert derived("a.rs", leak.replace("bssid: [u8; 6]", "aid: u16")) == []
    assert derived("a.rs", "#[derive(Debug)]\npub struct A(pub [u8; 6]);\n") == ["A"]
    assert derived("a.rs", "#[derive(Debug)]\npub enum P<'a> {\n    F {\n        frame: &'a [u8],\n    },\n}\n") == ["P"]
    said = "fn print(n: &N) {\n    let l = Line::new();\n    l.text(n.ssid()).say();\n}\n"
    assert spoken(said) == ["print"]
    assert spoken(said.replace("n.ssid()", "n.bssid")) == ["print"]
    assert spoken(said.replace("n.ssid()", "&masked(n.bssid)")) == []
    assert spoken('fn f() {\n    x("{:?}", y);\n}\n') == ["(mise en forme par core::fmt)"]


    assert spoken(said.replace("n.ssid()", "&d.serial")) == ["print"]
    assert beside('x(); say(b"a");') == ["say("] and beside("Line::new()") == ["Line"]
    assert beside('journal::say(b"a"); // Line\n') == []
    taken = "pub fn a(what: &[u8]) {\n    x(what);\n}\n"
    assert free(taken) == ["a"]
    assert free(taken.replace("&[u8]", "&'static [u8]")) == []
    assert free(taken.replace("x(what)", "discreet::eapol(what)")) == []


def main() -> int:
    trials()
    errors, types = [], 0
    for path in sorted((ROOT / "crates").glob("*/src/**/*.rs")):
        source = path.read_text(encoding="utf-8")
        types += len(re.findall(r"^impl fmt::Debug for ", source, re.M))
        errors += [f"{path.relative_to(ROOT)} : {kind} dérive Debug en tenant un nom, une adresse, une trame, "
                   "une clé ou un numéro de série (quartz_wire::discreet)" for kind in derived(path.name, source)]
    services = [path for path in sorted((ROOT / "services").glob("*/src/**/*.rs"))
                if path.relative_to(ROOT).parts[1] not in NOT_SERVICES]
    for path in services:
        source, shown = path.read_text(encoding="utf-8"), path.relative_to(ROOT)
        errors += [f"{shown} : {name} écrit au journal en lisant un nom, une adresse ou un numéro de série"
                   for name in spoken(source)
                   # Hors de journal.rs, ces services ne tiennent aucune ligne.
                   if shown.parts[1] not in JOURNALS or path.name == "journal.rs" or name.startswith("(")]
        if shown.parts[1] in JOURNALS:
            if path.name == "journal.rs":
                errors += [f"{shown} : {name} prend un texte qui n'est pas 'static" for name in free(source)]
            else:
                errors += [f"{shown} : {word} hors de journal.rs" for word in beside(source)]
    for error in errors:
        print(f"lignes-wifi : {error}", file=sys.stderr)
    if errors:
        return 1
    print(f"lignes-wifi : {types} sorties Debug écrites à la main, aucune dérivée ne tient un secret ; "
          f"{len(services)} sources de services, aucune ligne n'en lit ; wifi et net par journal.rs seul")
    return 0


if __name__ == "__main__":
    sys.exit(main())
