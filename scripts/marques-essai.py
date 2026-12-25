#!/usr/bin/env python3
"""Toute construction d'essai d'un service porte la marque que
l'assemblage refuse (`QUARTZ-TEST-BUILD`), sinon une clé livrée pourrait
la porter sans que rien ne le voie.

    marques-essai.py                    les sources du dépôt
    marques-essai.py binaire <dossier> <crate/essai-x>...
                                        les binaires construits, plus ceux
                                        des programmes d'essai
    marques-essai.py essai              l'essai de ce script

Dans les sources : chaque fonctionnalité `essai-*` d'un service a, dans ses
fichiers, un `static` gardé (`#[used]`) dont le texte est
`QUARTZ-TEST-BUILD: <service> <fonctionnalité>` ; les programmes qui ne
servent qu'aux essais portent `QUARTZ-TEST-BUILD: <service>` sans
condition."""
import pathlib
import re
import sys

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
    return 0


if __name__ == "__main__":
    match sys.argv[1:]:
        case []:
            raise SystemExit(sources())
        case ["essai"]:
            raise SystemExit(trial())
        case ["binaire", folder, *asked]:
            raise SystemExit(binaries(folder, asked))
        case _:
            raise SystemExit(__doc__)
