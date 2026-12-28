#!/usr/bin/env python3
"""Toute construction d'essai d'un service porte la marque que
l'assemblage refuse (`QUARTZ-TEST-BUILD`), sinon une clé livrée pourrait
la porter sans que rien ne le voie.

    marques-essai.py                    les sources du dépôt
    marques-essai.py binaire <dossier> <crate/essai-x>...
                                        les binaires construits, plus ceux
                                        des programmes d'essai
    marques-essai.py livree             la construction livrée : l'entrée est
                                        ce que dit `cargo build
                                        --message-format=json` des services
    marques-essai.py simulee            la même entrée, pour les services construits
                                        exprès avec `simulation` : tous ceux qui
                                        dépendent de `quartz-igd` doivent y être,
                                        et être refusés
    marques-essai.py essai              l'essai de ce script

Dans les sources : chaque fonctionnalité `essai-*` d'un service a, dans ses
fichiers, un `static` gardé (`#[used]`) dont le texte est
`QUARTZ-TEST-BUILD: <service> <fonctionnalité>` ; les programmes qui ne
servent qu'aux essais portent `QUARTZ-TEST-BUILD: <service>` sans
condition. La fonctionnalité `simulation` d'une bibliothèque, que seuls ses
essais demandent, porte `QUARTZ-TEST-BUILD: <crate> simulation`. Rust ne promet
pas que le `static` d'une bibliothèque arrive dans tout binaire : `simulee` le
vérifie pour chacun de ceux du dépôt qui peuvent la lier. Reste sans marque un
binaire qui activerait la fonctionnalité sans rien nommer de la bibliothèque : il
ne la lie pas, donc n'a rien d'elle ; seul cargo (`livree`) le voit.

La construction livrée (sans fonctionnalité demandée) : cargo lui-même dit
celles qu'il a activées, aucune n'est `essai-*` ni `simulation`, dans aucune crate ; et aucun
binaire ne porte de marque. Chaque service doit y être."""
import contextlib
import io
import json
import pathlib
import re
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
# Programmes qui ne servent qu'aux essais : marqués toujours.
TRIALS = ("witness", "render", "victim")
# Sans marque aujourd'hui, hors de la carte graphique : dit à chaque
# passage, à fermer avec les pilotes Wi-Fi.
KNOWN = {("iwl", "essai-depart"), ("iwl", "essai-coupure-refusee"), ("wifi", "essai-arret")}


def marked(source: str, text: str) -> bool:
    """`source` a-t-elle un `static` gardé de ce texte exact ?"""
    return re.search(r"#\[used\]\s*static \w+: \[u8; \d+\] =\s*\*b\"QUARTZ-TEST-BUILD: "
                     + re.escape(text) + r"\\n\";", source) is not None


def features(manifest: str) -> list[str]:
    section = manifest.partition("[features]")[2].partition("\n[")[0]
    return re.findall(r"^(essai-[\w-]+) = ", section, re.M)


def missing(name: str, manifest: str, source: str) -> list[str]:
    """Les textes de marque qui manquent à ce service."""
    if name in TRIALS:
        return [] if marked(source, name) else [name]
    return [f"{name} {feature}" for feature in features(manifest)
            if not marked(source, f"{name} {feature}")]


def unmarked(crate: str, manifest: str, source: str) -> list[str]:
    """La marque de `simulation` qui manque à cette bibliothèque."""
    section = manifest.partition("[features]")[2].partition("\n[")[0]
    text = f"{crate} simulation"
    asked = re.search(r"^simulation = ", section, re.M)
    return [text] if asked and not marked(source, text) else []


def sources() -> int:
    bad = []
    for manifest in sorted((ROOT / "services").glob("*/Cargo.toml")):
        name = manifest.parent.name
        source = "\n".join(path.read_text() for path in sorted(manifest.parent.glob("src/**/*.rs")))
        for text in missing(name, manifest.read_text(), source):
            if tuple(text.split(" ")) in KNOWN:
                print(f"marques d'essai : {text} sans marque (connu, à fermer)")
            else:
                bad.append(text)
    for manifest in sorted((ROOT / "crates").glob("*/Cargo.toml")):
        source = "\n".join(path.read_text() for path in sorted(manifest.parent.glob("src/**/*.rs")))
        bad += unmarked(manifest.parent.name, manifest.read_text(), source)
    for text in bad:
        print(f"marques d'essai : « QUARTZ-TEST-BUILD: {text} » absent des sources", file=sys.stderr)
    return 1 if bad else 0


def binaries(folder: str, asked: list[str]) -> int:
    wanted = [(f"quartz-{name}", name) for name in TRIALS]
    for feature in asked:
        crate, _, feature = feature.partition("/")
        name = crate.removeprefix("quartz-").removesuffix("d")
        if feature.startswith("essai-") and name not in TRIALS and (name, feature) not in KNOWN:
            wanted.append((crate, f"{name} {feature}"))
    bad = [(crate, text) for crate, text in wanted
           if f"QUARTZ-TEST-BUILD: {text}\n".encode()
           not in (pathlib.Path(folder) / crate).read_bytes()]
    for crate, text in bad:
        print(f"marques d'essai : {crate} construit sans « {text} »", file=sys.stderr)
    return 1 if bad else 0


def faults(messages: str, services: set[str]) -> list[str]:
    """Ce qui interdit de livrer la construction que cargo décrit."""
    bad, seen = [], set()
    for line in messages.splitlines():
        message = json.loads(line)
        if message.get("reason") != "compiler-artifact":
            continue
        name = message["target"]["name"]
        bad += [f"{name} construit avec « {feature} »" for feature in message["features"]
                if feature.startswith("essai-") or feature == "simulation"]
        if message.get("executable") and name in services:
            seen.add(name)
            if b"QUARTZ-TEST-BUILD" in pathlib.Path(message["executable"]).read_bytes():
                bad.append(f"{name} porte une marque d'essai")
    return bad + [f"{name} n'est pas dans la construction" for name in sorted(services - seen)]


def users(manifests: dict[str, str]) -> set[str]:
    """Les paquets qui peuvent lier `quartz-igd`, donc activer `simulation`."""
    return {package for package, manifest in manifests.items() if package != "quartz-igd"
            and re.search(r"^quartz-igd\b", manifest.partition("[dependencies]")[2], re.M)}


def simulated(messages: str, wanted: set[str]) -> int:
    """Chaque programme de `wanted`, construit avec `simulation`, en porte la marque,
    et est refusé pour elle : seule trace pour qui n'a que le binaire."""
    text = b"QUARTZ-TEST-BUILD: quartz-igd simulation\n"
    held = {message["target"]["name"] for message in map(json.loads, messages.splitlines())
            if message.get("executable")
            and text in pathlib.Path(message["executable"]).read_bytes()}
    refused = faults(messages, wanted)
    bad = [name for name in sorted(wanted)
           if name not in held or f"{name} porte une marque d'essai" not in refused]
    for name in bad:
        print(f"construction avec « simulation » : {name} absent, ou sans la marque",
              file=sys.stderr)
    return 1 if bad or not wanted else 0


def delivered(messages: str) -> int:
    services = set()
    for manifest in (ROOT / "services").glob("*/Cargo.toml"):
        if manifest.parent.name not in (*TRIALS, "image"):
            services |= set(re.findall(r'^\[\[bin\]\]\nname = "([\w-]+)"', manifest.read_text(), re.M))
    bad = faults(messages, services)
    for text in bad:
        print(f"construction livrée : {text}", file=sys.stderr)
    if not bad:
        print(f"construction livrée : {len(services)} services, aucune fonctionnalité "
              "ni marque d'essai")
    return 1 if bad else 0


def trial() -> int:
    good = '#[used]\n    static T: [u8; 34] = *b"QUARTZ-TEST-BUILD: gpu essai-lent\\n";'
    manifest = "[features]\n# essai-faux = commentaire\nessai-lent = []\n\n[lints]\nessai-autre = 1\n"
    assert features(manifest) == ["essai-lent"]
    assert missing("gpu", manifest, good) == []
    assert missing("gpu", manifest, good.replace("#[used]", "")) == ["gpu essai-lent"]
    assert missing("gpu", manifest, good.replace("gpu", "net")) == ["gpu essai-lent"]
    assert missing("gpu", manifest, "") == ["gpu essai-lent"]
    assert missing("render", manifest, good) == ["render"]
    assert missing("render", "", good.replace("gpu essai-lent", "render")) == []
    library = "[features]\nsimulation = []\n"
    mark = '#[used]\nstatic T: [u8; 41] = *b"QUARTZ-TEST-BUILD: quartz-igd simulation\\n";'
    assert unmarked("quartz-igd", library, mark) == []
    assert unmarked("quartz-igd", library, "") == ["quartz-igd simulation"]
    assert unmarked("quartz-fb", library, mark) == ["quartz-fb simulation"]
    assert unmarked("quartz-fb", "[features]\n", "") == []
    uses = '[package]\n[dependencies]\nquartz-igd = { path = "x", optional = true }\n'
    assert users({"a": uses, "quartz-igd": uses, "b": "[dependencies]\nquartz-igdx = 1\n"}) == {"a"}
    with tempfile.TemporaryDirectory() as folder:
        program = pathlib.Path(folder) / "igdd"

        def built(content: bytes, *active: str, name: str = "quartz-igdd") -> list[str]:
            program.write_bytes(content)
            return faults(json.dumps({"reason": "compiler-artifact", "target": {"name": name},
                                      "features": active, "executable": str(program)}),
                          {"quartz-igdd"})
        assert built(b"service") == []
        assert built(b"service", "ecriture") == []
        assert len(built(b"service", "essai-adresses")) == 1
        # Ce que seule la carte simulée des essais emploie.
        assert len(built(b"service", "simulation", name="quartz_igd")) == 2
        assert len(built(b"..QUARTZ-TEST-BUILD: igd essai-adresses\n")) == 1
        assert len(built(b"..QUARTZ-TEST-BUILD: quartz-igd simulation\n")) == 1
        message = json.dumps({"reason": "compiler-artifact", "target": {"name": "quartz-igdd"},
                              "features": [], "executable": str(program)})
        with contextlib.redirect_stderr(io.StringIO()):
            assert simulated(message, {"quartz-igdd"}) == 0
            assert simulated(message, {"quartz-igdd", "quartz-devmgr"}) == 1
            program.write_bytes(b"QUARTZ-TEST-BUILD: igd essai-reprise\n")
            assert simulated(message, {"quartz-igdd"}) == 1
        # Absent de la construction, ou une bibliothèque en mode d'essai.
        assert len(built(b"service", name="autre")) == 1
        assert len(built(b"service", "essai-x", name="quartz_rt")) == 2
    assert faults("", {"quartz-igdd"}) == ["quartz-igdd n'est pas dans la construction"]
    return 0


if __name__ == "__main__":
    match sys.argv[1:]:
        case []:
            raise SystemExit(sources())
        case ["essai"]:
            raise SystemExit(trial())
        case ["livree"]:
            raise SystemExit(delivered(sys.stdin.read()))
        case ["simulee"]:
            packages = {}
            for path in [*ROOT.glob("services/*/Cargo.toml"), *ROOT.glob("crates/*/Cargo.toml")]:
                manifest = path.read_text()
                packages[re.search(r'^name = "([\w-]+)"', manifest, re.M)[1]] = manifest
            raise SystemExit(simulated(sys.stdin.read(), users(packages)))
        case ["binaire", folder, *asked]:
            raise SystemExit(binaries(folder, asked))
        case _:
            raise SystemExit(__doc__)
