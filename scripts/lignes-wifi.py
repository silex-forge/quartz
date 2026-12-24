#!/usr/bin/env python3
"""Rien de ce qu'un service de Quartz écrit ne porte un nom de réseau, une
adresse entière, une trame, une clé ou un numéro de série (0.39.2, essai sur
matériel réel du 2026-12-24 : le journal se lit dans le Terminal).

La première ligne est le compilateur : `quartz_rt::say` et
`quartz_wire::line::Line::text` ne prennent que du `&'static [u8]`, une
adresse n'entre dans une ligne que par `Masked`, qui n'en garde que trois
octets, et un texte du matériel que par `HardwareText`. Un octet peut encore
s'écrire comme un nombre : ce script, seconde ligne, le cherche.

Contrôles, sur les sources :
- aucun type de `crates/` ni de `services/` qui tient des octets (`[u8; N]`,
  `&[u8]`, `Vec<u8>`), quel que soit le nom du champ, de la variante ou du
  tuple, ne dérive `Debug`, hors d'une liste où chaque exception a sa
  raison ;
- wifi, net et iwl n'écrivent au journal que par leur module `journal.rs`,
  dont aucune fonction ne reçoit d'octets : ni tableau, ni tranche, ni
  texte qui ne soit `'static`, ni `Network`, `Info` ou `Bss` ;
- nulle part une fonction qui écrit au journal ne reçoit une adresse, ne
  lit ni ne déstructure un nom, une adresse, une clé ou un numéro de série,
  sauf pour les masquer ; ni n'écrit les octets d'un tableau un à un ;
- nulle part une mise en forme par `core::fmt`.

Limite : un script lit du texte, pas des types ; les lignes elles-mêmes sont
jugées par les essais (tests/discret.rs de quartz-80211, tests/journal.rs de
quartz-rtw89) et le journal entier de chaque scénario par
scripts/essai-pilotes.py (`indiscreet`). `quartz-iwld` a en plus la liste
exacte de ses lignes, scripts/lignes-iwl.py.

Usage : lignes-wifi.py            (contrôle, après ses propres essais)
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
# Services dont `journal.rs` est la seule sortie : ils tiennent des noms, des
# adresses ou un micrologiciel.
JOURNALS = ["wifi", "net", "iwl"]
# Programme de l'hôte, et ce qui fabrique les lignes.
NOT_SERVICES = ["image", "rt"]
# Simulateurs des essais, jamais dans un service.
NOT_SHIPPED = ["quartz-banc", "quartz-essai"]
# Types qui tiennent des octets sans rien de sensible, avec la raison.
ALLOWED = {
    ("quartz-nvme", "Info"): "modèle du disque, jamais son numéro de série",
    ("quartz-ps2", "Decoder"): "déplacement de souris en cours",
    ("quartz-rtw89", "Regd"): "code de pays de deux lettres",
    ("quartz-virtio-gpu", "Control"): "cases d'une file",
    ("quartz-virtio-gpu", "Cursor"): "cases d'une file",
    ("quartz-virtio-gpu", "Edid"): "trois lettres du fabricant de l'écran",
    ("quartz-wire", "Registry"): "signatures des tables ACPI",
}
BYTES = re.compile(r"\[(?:\[)?u8\s*(?:;[^\]]*)?\]|\bVec<u8>")
SECRET = r"(?:ssid|bssid|mac|sta|serial|passphrase|pmk|ptk|gtk|nonce|mic)"
READ = re.compile(rf"\.{SECRET}\b|\blet \w*\s*\{{[^}}]*\b{SECRET}\b[^}}]*\}}")
MASKED = re.compile(r"\bMasked::of\([^()]*(?:\(\))?\)|\.mac\.masked\(\)")
SPEAKS = re.compile(r"\bLine::new\(|\bsay\(|\.say\(\)|-> Line\b")


def bare(source: str) -> str:
    return re.sub(r"//[^\n]*", "", source)


ATTRIBUTES = r"((?:#\[[^\n]*\]\s*|#\[derive\([^)]*\)\]\s*)+)"


def aliases(source: str) -> set[str]:
    """Les alias de `source` qui nomment des octets."""
    return {name for name, meant in re.findall(r"\btype (\w+)(?:<[^=]*>)? = ([^;]*(?:;[^;\]]*\][^;]*)*);", bare(source))
            if BYTES.search(meant.replace("&'static [u8]", ""))}


def derived(source: str, known: set[str] = frozenset()) -> list[str]:
    """Les types de `source` qui dérivent `Debug` en tenant des octets, eux
    ou un alias (`known` : ceux du reste de la crate)."""
    found, source = [], bare(source)
    names = known | aliases(source)
    seen = 0
    for match in re.finditer(
            ATTRIBUTES + r"(?:pub(?:\([a-z]+\))? )?"
            r"(?:struct|enum|union) (\w+)[^{;(]*(\{.*?\n *\}|\(.*?\);|;)", source, re.S):
        attributes, kind, body = match.groups()
        traits = re.findall(r"derive\(([^)]*)\)", attributes)
        if not any(re.search(r"\bDebug\b", some) for some in traits):
            continue
        seen += 1
        body = body.replace("&'static [u8]", "")
        if BYTES.search(body) or any(re.search(rf"\b{name}\b", body) for name in names):
            found.append(kind)
    # Tous énumérés : un `derive(Debug)` que l'expression n'a pas su lire
    # est une erreur, pas un silence.
    if seen != len(re.findall(r"derive\([^)]*\bDebug\b", source)):
        found.append("(un derive(Debug) illisible)")
    return found


def functions(source: str) -> list[tuple[str, str, str]]:
    """(nom, paramètres, corps) de chaque fonction, fermetures comprises
    dans celle qui les tient."""
    source, found = bare(source), []
    for match in re.finditer(r"^( *)(?:pub(?:\([a-z]+\))? )?(?:const )?fn (\w+)(?:<[^(]*>)?\(", source, re.M):
        depth, at = 1, match.end()
        while depth and at < len(source):
            depth += {"(": 1, ")": -1}.get(source[at], 0)
            at += 1
        end = source.find(f"\n{match[1]}}}\n", at)
        found.append((match[2], source[match.end():at - 1], source[at:end if end >= 0 else len(source)]))
    return found


def spoken(source: str) -> list[str]:
    """Les fonctions de `source` qui écrivent au journal en recevant ou en
    lisant une adresse, un nom, une clé ou un numéro de série."""
    found = []
    if re.search(r"\{[^{}\n]*:[^{}\n]*\?\}|\bdbg!|\bwrite!\(|format_args!", bare(source)):
        found.append("(mise en forme par core::fmt)")
    for name, taken, body in functions(source):
        if not SPEAKS.search(body):
            continue
        body = MASKED.sub("", body)
        # L'adresse lue pour une trame ; écrite octet par octet, elle reste vue.
        body = body.replace("let mac = client.mac();", "")
        one_by_one = re.search(r"\.(?:hex|decimal)\([^()]*\w\["
                               r"|\bfor (\w+) in [^{]*\{[^}]*\.(?:hex|decimal)\(\*?\1\)", body)
        if re.search(r"\[u8; ?6\]", taken) or READ.search(body) or one_by_one:
            found.append(name)
    return found


def beside(source: str) -> list[str]:
    """Ce que `source`, hors de `journal.rs`, écrit au journal lui-même."""
    return re.findall(r"\bLine\b|(?<!journal::)\bsay\(|\bdebug_write\b|\blog_write\b|\b\w+_line\(", bare(source))


def raw(source: str) -> list[str]:
    """Les fonctions d'un `journal.rs` qui reçoivent des octets : tableau,
    tranche, texte qui n'est pas `'static`, ou un type qui porte un nom ou
    une adresse entière."""
    found = []
    for name, taken, _ in functions(source):
        taken = re.sub(r"&'static (?:\[u8\]|str)", "", taken)
        if BYTES.search(taken) or re.search(r"&(?:'\w+ )?(?:mut )?str\b|\b(?:Network|Info|Bss|Config)\b", taken):
            found.append(name)
    return found


def trials() -> None:
    """Le contrôle voit ce qu'il doit refuser : les fuites de la relecture
    de c9dccd8 (M2) y sont une à une."""
    leak = "#[derive(Debug, Clone)]\npub struct A {\n    /// x\n    pub bssid: [u8; 6],\n}\n"
    assert derived(leak) == ["A"] and derived(leak.replace("Debug, ", "")) == []
    assert derived(leak.replace("[u8; 6]", "u16")) == []
    for field in ("bytes: [u8; PROBE_MAX]", "nonce: [u8; 32]", "mic: [u8; 16]", "body: &'a [u8]",
                  "data: Option<&'a [u8]>", "all: [[u8; 4]; 3]", "kept: Vec<u8>"):
        assert derived(leak.replace("bssid: [u8; 6]", field)) == ["A"], field
    assert derived("#[derive(Debug)]\npub struct A(pub [u8; 6]);\n") == ["A"]
    assert derived("#[derive(Debug)]\npub struct A(pub &'static [u8]);\n") == []
    # La liste des points d'accès perdus de J4 (0.40.0) : un tableau
    # d'adresses, dans un type qui n'en tenait pas la veille.
    lost = "#[derive(Debug, Clone)]\npub struct Networks {\n    len: usize,\n    lost: [[u8; 6]; LOST_MAX],\n}\n"
    assert derived(lost) == ["Networks"] and derived(lost.replace("[[u8; 6]; LOST_MAX]", "u32")) == []
    # Un second `derive`, un `derive` sous condition, un alias d'octets.
    assert derived("#[derive(Clone)]\n#[derive(Debug)]\npub struct A(pub [u8; 6]);\n") == ["A"]
    assert derived("#[cfg_attr(test, derive(Debug))]\npub struct A(pub [u8; 6]);\n") == ["A"]
    assert derived("pub type Mac = [u8; 6];\n#[derive(Debug)]\npub struct A {\n    at: Mac,\n}\n") == ["A"]
    assert derived("#[derive(Debug)]\npub struct A {\n    at: Mac,\n}\n", {"Mac"}) == ["A"]
    assert derived("#[derive(Debug)]\nstruct T<'a>(&'a [u8]);\n") == ["T"]
    assert derived("#[derive(Debug)]\npub enum E {\n    A([u8; 6]),\n    B,\n}\n") == ["E"]
    assert derived("#[derive(Debug)]\npub enum P<'a> {\n    F {\n        frame: &'a [u8],\n    },\n}\n") == ["P"]

    said = "fn print(n: &N) {\n    Line::new().hex(n.ssid()).say();\n}\n"
    assert spoken(said) == ["print"] and spoken(said.replace("n.ssid()", "&d.serial")) == ["print"]
    assert spoken(said.replace("hex(n.ssid())", "address(Masked::of(n.mac))")) == []
    assert spoken('fn f() {\n    x("{:?}", y);\n}\n') == ["(mise en forme par core::fmt)"]
    # Paramètre `mac`, quel que soit son nom, écrit octet par octet.
    given = "pub fn card(at: u16, mac: [u8; 6]) {\n    Line::new().hex(mac[0]).hex(mac[5]).say();\n}\n"
    assert spoken(given) == ["card"] and raw(given) == ["card"]
    assert spoken(given.replace("mac", "a")) == ["card"]
    witness = "fn f() {\n    let mac = client.mac();\n    Line::new().hex(mac[4]).say();\n}\n"
    assert spoken(witness) == ["f"] and spoken(witness.replace("hex(mac[4])", "address(Masked::of(mac))")) == []
    # Déstructuration.
    taken = "fn efuse(info: &I) {\n    let Info { mac, .. } = *info;\n    line().hex(x).say();\n}\n"
    assert spoken(taken) == ["efuse"]
    assert spoken(taken.replace("Info { mac, .. }", "Network { ssid, .. }")) == ["efuse"]
    # Octets bruts d'une trame.
    frame = ("pub fn eapol(what: &'static [u8], eth: &[u8]) {\n    let line = discreet::eapol(eth);\n"
             "    for byte in eth {\n        line = line.hex(*byte);\n    }\n    line.say();\n}\n")
    assert raw(frame) == ["eapol"] and spoken(frame) == ["eapol"]
    # Nombres et tableaux passés à une fonction du journal.
    assert raw("pub fn firmware(version: [u8; 4], n: usize) {\n    x();\n}\n") == ["firmware"]
    assert raw("pub fn network(seen: &Network) {\n    x();\n}\n") == ["network"]
    assert raw("pub fn a(what: &'static [u8], who: &'static str, n: u64, at: Masked) {\n    x();\n}\n") == []
    assert raw("pub fn a(what: &str) {\n    x();\n}\n") == ["a"]
    # `say(payload)` hors du module du journal.
    assert beside("say(payload);") == ["say("] and beside("Line::new()") == ["Line"]
    assert beside('journal::say(b"a"); // Line\n') == []


def main() -> int:
    trials()
    errors, types, used = [], 0, set()
    paths = [path for path in sorted(ROOT.glob("crates/*/src/**/*.rs")) + sorted(ROOT.glob("services/*/src/**/*.rs"))
             if path.relative_to(ROOT).parts[1] not in NOT_SHIPPED + ["image"]]
    known: dict[str, set[str]] = {}
    for path in paths:
        known.setdefault(str(path.relative_to(ROOT).parts[:2]), set()).update(aliases(path.read_text(encoding="utf-8")))
    for path in paths:
        source, shown = path.read_text(encoding="utf-8"), path.relative_to(ROOT)
        types += len(re.findall(r"^\s*impl.* fmt::Debug for ", source, re.M))
        for kind in derived(source, known[str(shown.parts[:2])]):
            if (shown.parts[1], kind) in ALLOWED:
                used.add((shown.parts[1], kind))
            else:
                errors.append(f"{shown} : {kind} dérive Debug en tenant des octets (quartz_wire::discreet)")
    errors += [f"exception périmée : {crate} {kind}" for crate, kind in sorted(ALLOWED.keys() - used)]
    services = [path for path in paths
                if path.relative_to(ROOT).parts[0] == "services" and path.relative_to(ROOT).parts[1] not in NOT_SERVICES]
    for path in services:
        source, shown = path.read_text(encoding="utf-8"), path.relative_to(ROOT)
        errors += [f"{shown} : {name} écrit au journal en tenant un nom, une adresse, une clé ou un numéro de série"
                   for name in spoken(source)
                   # Hors de journal.rs, ces services ne tiennent aucune ligne.
                   if shown.parts[1] not in JOURNALS or path.name == "journal.rs" or name.startswith("(")]
        if shown.parts[1] in JOURNALS:
            if path.name == "journal.rs":
                errors += [f"{shown} : {name} reçoit des octets ou un type qui en porte" for name in raw(source)]
            else:
                errors += [f"{shown} : {word} hors de journal.rs" for word in beside(source)]
    for error in errors:
        print(f"lignes-wifi : {error}", file=sys.stderr)
    if errors:
        return 1
    print(f"lignes-wifi : {types} sorties Debug écrites à la main, {len(ALLOWED)} exceptions motivées ; "
          f"{len(services)} sources de services, aucune ligne ne tient d'octets ; "
          f"{', '.join(JOURNALS)} par journal.rs seul")
    return 0


if __name__ == "__main__":
    sys.exit(main())
