#!/usr/bin/env python3
"""Toute construction d'essai d'un service porte la marque que
l'assemblage refuse (`QUARTZ-TEST-BUILD`), sinon une clé livrée pourrait
la porter sans que rien ne le voie.

    marques-essai.py                    les sources du dépôt
    marques-essai.py binaire <crate/essai-x>...
                                        une image d'essai : la même entrée que
                                        `livree` ; ces fonctionnalités y sont, et
                                        chaque programme porte la marque de toutes
                                        celles que cargo a activées pour lui
    marques-essai.py livree             la construction livrée : l'entrée est
                                        ce que dit `cargo build
                                        --message-format=json` des services
    marques-essai.py constructions      une ligne par fonctionnalité d'essai, de
                                        service ou de bibliothèque, et par programme
                                        d'essai : le début et la fin de sa marque,
                                        ce qui est à demander à cargo, et les services
                                        à construire (« - » : rien)
    marques-essai.py construite <crate> <fonctionnalité> <paquet>...
                                        comme `binaire`, pour ces services construits
                                        exprès avec elle seule : tous doivent y être,
                                        et porter sa marque
    marques-essai.py essai              l'essai de ce script

Dans les sources : chaque fonctionnalité d'un service ou d'une bibliothèque de
`crates/` a, dans ses fichiers, un `static` gardé (`#[used]`) dont le texte est
`QUARTZ-TEST-BUILD: <service ou crate> <fonctionnalité>` ; les programmes qui ne
servent qu'aux essais portent `QUARTZ-TEST-BUILD: <service>` sans condition. La liste
vient des `Cargo.toml`, celles que cargo tire d'une dépendance facultative comprises :
une nouvelle sans marque, ou d'un nom que la livraison ne refuserait pas (ni
`essai-*`, ni `simulation`), est une faute.

Ce contrôle est rapide mais ne lit que du texte. **Les binaires jugent** : `check.sh`
construit chaque ligne de `constructions`, seule, et `construite` cherche la marque
dans chaque programme. Une marque en commentaire, dans un module jamais compilé ou
sous une autre condition n'y est pas. Pour une bibliothèque, ce sont tous les services
qui en dépendent, directement ou non.

**Demandées ensemble**, des fonctionnalités peuvent se cacher l'une l'autre. Dans toute
construction jugée, chaque programme doit donc porter la marque de chaque fonctionnalité
que cargo dit avoir activée, dans le service ou dans une bibliothèque qu'il lie, demandée
ou entraînée. C'est vérifié pour les combinaisons des scénarios (`check.sh`) et pour
toute image d'essai (`services.sh`) ; une combinaison qu'aucun des deux ne construit
n'est pas jugée.

La construction livrée (sans fonctionnalité demandée) : cargo lui-même dit
celles qu'il a activées, aucune n'est `essai-*` ni `simulation`, dans aucune crate ; et aucun
binaire ne porte de marque. Chaque service doit y être. Basalte n'y a aucune fonctionnalité :
les siennes, dont `test-hooks`, n'ont pas de marque de ce dépôt."""
import contextlib
import io
import json
import pathlib
import re
import sys
import tempfile
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
# Programmes qui ne servent qu'aux essais : marqués toujours.
TRIALS = ("witness", "render", "victim")
# Livrables, sans marque : le pilote NVMe qui sait écrire.
DELIVERED = {("nvme", "ecriture")}
# Sans marque aujourd'hui, hors de la carte graphique : dit à chaque
# passage, à fermer avec les pilotes Wi-Fi.
KNOWN = {("iwl", "essai-depart"), ("iwl", "essai-coupure-refusee"), ("wifi", "essai-arret")}


def marked(source: str, text: str) -> bool:
    """`source` a-t-elle un `static` gardé de ce texte exact ?"""
    return re.search(r"#\[used\]\s*static \w+: \[u8; \d+\] =\s*\*b\"QUARTZ-TEST-BUILD: "
                     + re.escape(text) + r"\\n\";", source) is not None


def dependencies(manifest: dict, build: bool = False) -> list[tuple[str, str, bool]]:
    """Les dépendances d'un `Cargo.toml`, celles d'une seule cible comprises : la clé,
    le paquet, et si elle est facultative. Celles des essais (`dev-`) n'entrent dans
    aucun service ; celles de `build.rs` non plus, mais donnent des fonctionnalités."""
    tables = ["dependencies", *(["build-dependencies"] if build else [])]
    return [(key, asked.get("package", key), asked.get("optional", False))
            for place in (manifest, *manifest.get("target", {}).values()) for table in tables
            for key, asked in ((key, asked if isinstance(asked, dict) else {})
                               for key, asked in place.get(table, {}).items())]


def features(manifest: dict) -> dict[str, list[str]]:
    """Toutes les fonctionnalités d'un `Cargo.toml` : les siennes, et celle que cargo
    donne à chaque dépendance facultative qu'aucune ne nomme par `dep:`."""
    own = manifest.get("features", {})
    hidden = {asked for some in own.values() for asked in some if asked.startswith("dep:")}
    implied = {key: [f"dep:{key}"] for key, _, optional in dependencies(manifest, build=True)
               if optional and f"dep:{key}" not in hidden}
    return {**implied, **own}


def refusable(feature: str) -> bool:
    """`livree` la refuse-t-elle à son seul nom ?"""
    return feature.startswith("essai-") or feature == "simulation"


def missing(name: str, manifest: dict, source: str) -> list[str]:
    """Les textes de marque qui manquent à ce service ou à cette bibliothèque."""
    if name in TRIALS:
        return [] if marked(source, name) else [name]
    return [f"{name} {feature}" for feature in features(manifest)
            if (name, feature) not in DELIVERED
            and not (refusable(feature) and marked(source, f"{name} {feature}"))]


def sources() -> int:
    bad = []
    for manifest in sorted((ROOT / "services").glob("*/Cargo.toml")):
        name = manifest.parent.name
        source = "\n".join(path.read_text() for path in sorted(manifest.parent.glob("src/**/*.rs")))
        for text in missing(name, tomllib.loads(manifest.read_text()), source):
            if tuple(text.split(" ")) in KNOWN:
                print(f"marques d'essai : {text} sans marque (connu, à fermer)")
            else:
                bad.append(text)
    for manifest in sorted((ROOT / "crates").glob("*/Cargo.toml")):
        source = "\n".join(path.read_text() for path in sorted(manifest.parent.glob("src/**/*.rs")))
        bad += missing(manifest.parent.name, tomllib.loads(manifest.read_text()), source)
    for text in bad:
        print(f"marques d'essai : « QUARTZ-TEST-BUILD: {text} » absent des sources, "
              "ou nom que la livraison ne refuserait pas", file=sys.stderr)
    return 1 if bad else 0


def package(message: dict) -> str:
    """Le paquet d'un message de cargo : `…/services/rt#quartz-rt@1.0.0`, ou
    `…/crates/quartz-pci#1.0.0` quand le dossier a son nom."""
    place, _, name = message.get("package_id", "").partition("#")
    return name.partition("@")[0] if "@" in name else place.rpartition("/")[2]


def unmarked(messages: str, found: dict[str, tuple[str, dict]], asked: set[str]) -> list[str]:
    """Ce qui manque aux programmes que cargo décrit : la marque de chaque
    fonctionnalité activée dans le service ou dans une bibliothèque qu'il lie, celle des
    programmes d'essai, et les fonctionnalités demandées, `crate/essai-x`."""
    active, programs = {}, []
    for message in map(json.loads, messages.splitlines()):
        if message.get("reason") == "compiler-artifact" and package(message) in found:
            active.setdefault(package(message), set()).update(message["features"])
            if message.get("executable") and "bin" in message["target"]["kind"]:
                programs.append((package(message), pathlib.Path(message["executable"])))
    bad = [f"{each} demandée, pas activée" for each in sorted(asked)
           if each.partition("/")[2] not in active.get(each.partition("/")[0], ())]
    for program, path in programs:
        linked, todo = set(), [program]
        while todo:
            each = todo.pop()
            if each in linked or each not in found:
                continue
            linked.add(each)
            manifest = found[each][1]
            todo += [needed for key, needed, optional in dependencies(manifest)
                     if not optional or active.get(each, set()) & set(opening(manifest, key))]
        texts = {found[program][0]} & set(TRIALS)
        for each in linked:
            name = found[each][0]
            texts |= {f"{name} {feature}" for feature in active.get(each, ())
                      if name not in TRIALS and (name, feature) not in DELIVERED | KNOWN}
        content = path.read_bytes()
        bad += [f"{program} construit sans « {text} »" for text in sorted(texts)
                if f"QUARTZ-TEST-BUILD: {text}\n".encode() not in content]
    return bad if programs else [*bad, "aucun programme"]


def binaries(messages: str, asked: list[str]) -> int:
    bad = unmarked(messages, packages(), set(asked))
    for text in bad:
        print(f"marques d'essai : {text}", file=sys.stderr)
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
                if refusable(feature) or package(message).startswith("basalte-")]
        if message.get("executable") and name in services:
            seen.add(name)
            if b"QUARTZ-TEST-BUILD" in pathlib.Path(message["executable"]).read_bytes():
                bad.append(f"{name} porte une marque d'essai")
    return bad + [f"{name} n'est pas dans la construction" for name in sorted(services - seen)]


def programs(manifest: dict, folder: pathlib.Path) -> set[str]:
    """Les programmes que cargo construit pour ce paquet : ceux que le `Cargo.toml`
    nomme, et ceux qu'il trouve sans cela, sauf `autobins = false`."""
    named = manifest.get("bin", [])
    names, places = {each["name"] for each in named}, {each.get("path") for each in named}
    if not manifest["package"].get("autobins", True):
        return names
    main = {"src/main.rs": manifest["package"]["name"]} if (folder / "src/main.rs").exists() else {}
    alone = {f"src/bin/{path.name}": path.stem for path in folder.glob("src/bin/*.rs")}
    several = {f"src/bin/{path.parent.name}/main.rs": path.parent.name
               for path in folder.glob("src/bin/*/main.rs")}
    return names | {name for place, name in {**main, **alone, **several}.items()
                    if place not in places}


def packages() -> dict[str, tuple[str, dict]]:
    """Les `Cargo.toml` du dépôt, par paquet, avec le nom qu'y porte la marque : le
    dossier d'un service, la crate d'une bibliothèque."""
    found = {}
    for place in ("services", "crates"):
        for path in sorted(ROOT.glob(f"{place}/*/Cargo.toml")):
            manifest = tomllib.loads(path.read_text())
            if names := programs(manifest, path.parent):
                manifest["bin"] = [{"name": name} for name in sorted(names)]
            found[manifest["package"]["name"]] = (path.parent.name, manifest)
    return found


def opening(manifest: dict, key: str) -> list[str]:
    """Les fonctionnalités de ce `Cargo.toml` qui activent sa dépendance facultative."""
    return [name for name, asked in features(manifest).items()
            if name == key or {f"dep:{key}", key} & set(asked)
            or any(each.startswith(f"{key}/") for each in asked)]


def leading(manifests: dict[str, dict], package: str, library: str) -> set[str] | None:
    """Ce qu'il faut demander à cargo pour que `package` lie `library`, par le premier
    chemin trouvé, sans fonctionnalité de préférence ; `None` s'il n'en dépend pas."""
    if package == library:
        return set()
    for key, needed, optional in sorted(dependencies(manifests.get(package, {})),
                                        key=lambda each: each[2]):
        rest = leading(manifests, needed, library)
        if rest is None:
            continue
        if not optional:
            return rest
        if names := opening(manifests[package], key):
            return rest | {f"{package}/{names[0]}"}
    return None


def constructions(found: dict[str, tuple[str, dict]]) -> list[str]:
    """Une ligne par construction à juger, pour check.sh."""
    manifests = {package: manifest for package, (_, manifest) in found.items()}
    services = [package for package in found if "bin" in manifests[package]
                and found[package][0] != "image"]
    lines = []
    for package, (name, manifest) in found.items():
        if name in TRIALS:
            lines.append(f"{name} - - {package}")
            continue
        for feature in features(manifest):
            if (name, feature) in DELIVERED | KNOWN:
                continue
            linked = {service: asked for service in services
                      if (asked := leading(manifests, service, package)) is not None}
            if not linked:
                raise SystemExit(f"marques d'essai : {package}/{feature}, qu'aucun service ne "
                                 "lie : sa marque ne peut pas être jugée")
            asked = sorted({each for some in linked.values() for each in some})
            lines.append(" ".join([name, feature, ",".join([f"{package}/{feature}", *asked]),
                                   *sorted(linked)]))
    return lines


def built_marked(messages: str, wanted: set[str], what: str) -> int:
    """Chaque programme de `wanted`, construit exprès, porte la marque `what`, et est
    refusé pour elle : seule trace pour qui n'a que le binaire."""
    text = f"QUARTZ-TEST-BUILD: {what}\n".encode()
    held = {message["target"]["name"] for message in map(json.loads, messages.splitlines())
            if message.get("executable")
            and text in pathlib.Path(message["executable"]).read_bytes()}
    refused = faults(messages, wanted)
    bad = [name for name in sorted(wanted)
           if name not in held or f"{name} porte une marque d'essai" not in refused]
    bad = [f"{name} absent, ou sans la marque" for name in bad] + unmarked(messages, packages(), set())
    for text in bad:
        print(f"construction avec « {what} » : {text}", file=sys.stderr)
    return 1 if bad or not wanted else 0


def delivered(messages: str) -> int:
    services = {program["name"] for name, manifest in packages().values()
                if name not in (*TRIALS, "image") for program in manifest.get("bin", [])}
    bad = faults(messages, services)
    for text in bad:
        print(f"construction livrée : {text}", file=sys.stderr)
    if not bad:
        print(f"construction livrée : {len(services)} services, aucune fonctionnalité "
              "ni marque d'essai")
    return 1 if bad else 0


def trial() -> int:
    good = '#[used]\n    static T: [u8; 34] = *b"QUARTZ-TEST-BUILD: gpu essai-lent\\n";'
    read = tomllib.loads
    manifest = read("[features]\n# essai-faux = commentaire\nessai-lent = []\n\n[lints]\nessai-autre = 1\n")
    assert list(features(manifest)) == ["essai-lent"]
    assert missing("gpu", manifest, good) == []
    assert missing("gpu", manifest, good.replace("#[used]", "")) == ["gpu essai-lent"]
    assert missing("gpu", manifest, good.replace("gpu", "net")) == ["gpu essai-lent"]
    assert missing("gpu", manifest, "") == ["gpu essai-lent"]
    assert missing("render", manifest, good) == ["render"]
    assert missing("render", {}, good.replace("gpu essai-lent", "render")) == []
    # Une fonctionnalité qui ne se nomme pas comme un essai doit être connue.
    writes = read("[features]\necriture = []\n")
    assert missing("gpu", writes, "") == ["gpu ecriture"]
    assert missing("nvme", writes, "") == []
    other = read("[features]\nautre = []\n")
    assert missing("gpu", other, good.replace("essai-lent", "autre")) == ["gpu autre"]
    library = read("[features]\nsimulation = []\n\"essai-leurre\" = []\n")
    mark = '#[used]\nstatic T: [u8; 41] = *b"QUARTZ-TEST-BUILD: quartz-igd simulation\\n";'
    assert missing("quartz-igd", library, mark) == ["quartz-igd essai-leurre"]
    assert missing("quartz-igd", library, "") == ["quartz-igd simulation", "quartz-igd essai-leurre"]
    assert missing("quartz-fb", {"features": {}}, "") == []
    # Une dépendance facultative est une fonctionnalité, sauf si `dep:` la cache.
    for table in ("dependencies", "build-dependencies", "target.'cfg(unix)'.dependencies"):
        implicit = f"[{table}]\ndiagnostic = {{ path = 'd', optional = true }}\nautre = '1'\n"
        assert missing("gpu", read(implicit), "") == ["gpu diagnostic"]
        assert missing("gpu", read(implicit + "[features]\nessai-lent = ['dep:diagnostic']"), good) == []
        assert missing("gpu", read(implicit + "[features]\nessai-lent = ['diagnostic']"), good) == [
            "gpu diagnostic"]
    path = {"path": "x"}
    held = {"x": ("x", {"features": {"simulation": [], "essai-y": []}}),
            "loin": ("loin", {"bin": [{}]}), "libre": ("libre", {"dependencies": {"x": path}}),
            "a": ("a", {"bin": [{}], "dependencies": {"x": {**path, "optional": True}},
                        "features": {"essai-z": ["dep:x"], "essai-w": ["dep:x"]}}),
            # Par une bibliothèque, puis par une autre, facultative et renommée.
            "b": ("b", {"bin": [{}], "dependencies": {"libre": path}}),
            "c": ("c", {"bin": [{}], "dependencies": {"milieu": path}}),
            "milieu": ("milieu", {"dependencies": {"y": {**path, "package": "x", "optional": True}},
                                  "features": {"simulation": ["y"]}}),
            "quartz-render": ("render", {"bin": [{}], "features": {"essai-mort": []}})}
    lines = constructions(held)
    for feature in ("simulation", "essai-y"):
        assert f"x {feature} x/{feature},a/essai-z,milieu/y a b c" in lines, lines
    assert "a essai-w a/essai-w a" in lines and "render - - quartz-render" in lines
    assert not any(line.startswith("render essai") for line in lines)
    assert not any(line.startswith(("nvme ecriture", "wifi essai-arret"))
                   for line in constructions(packages()))
    # Les programmes d'un paquet : nommés, puis trouvés, comme cargo.
    with tempfile.TemporaryDirectory() as folder:
        root = pathlib.Path(folder)
        (root / "src/bin/multi").mkdir(parents=True)
        for file in ("main", "bin/n", "bin/sonde", "bin/multi/main"):
            (root / f"src/{file}.rs").touch()
        named = ("[package]\nname = 'p'\n[[bin]]\nname = 'autre'\npath = 'src/main.rs'\n"
                 "[[bin]]\nname = 'nomme'\npath = 'src/bin/n.rs'\n")
        assert programs(read(named), root) == {"autre", "nomme", "sonde", "multi"}
        assert programs(read("[package]\nname = 'p'\n"), root) == {"p", "n", "sonde", "multi"}
        fixed = named.replace("'p'\n", "'p'\nautobins = false\n")
        assert programs(read(fixed), root) == {"autre", "nomme"}
        assert programs(read("[package]\nname = 'p'\n"), root / "src") == set()
    # Une bibliothèque que rien ne lie n'est pas jugée : c'est dit, pas ignoré.
    try:
        constructions({"x": held["x"]})
    except SystemExit as said:
        assert "x/simulation" in str(said)
    else:
        raise AssertionError("bibliothèque sans service acceptée")
    # Demandées ensemble : tout ce que cargo active, là où c'est lié.
    with tempfile.TemporaryDirectory() as folder:
        def together(contents: dict[str, str], asked: set[str], **active: list[str]) -> list[str]:
            messages = []
            for name in ("x", "milieu", "libre", *contents):
                path = pathlib.Path(folder) / name
                path.write_text("".join(f"QUARTZ-TEST-BUILD: {text}\n"
                                        for text in contents.get(name, "").split(",") if text))
                messages.append(json.dumps({
                    "reason": "compiler-artifact", "package_id": f"path+file:///q/{name}#1.0.0",
                    "target": {"name": name, "kind": ["bin" if name in contents else "lib"]},
                    "features": active.get(name, []),
                    "executable": str(path) if name in contents else None}))
            return unmarked("\n".join(messages), held, asked)
        assert together({"loin": ""}, set()) == []
        # `b` lie `x` par `libre` ; `loin` ne la lie pas ; `a` seulement si on le demande.
        both = {"a": "", "b": "x simulation", "loin": ""}
        assert together(both, {"x/simulation"}, x=["simulation"]) == []
        assert together(both, set(), x=["simulation", "essai-y"]) == ["b construit sans « x essai-y »"]
        assert together(both, set(), x=["simulation"], a=["essai-w"]) == [
            "a construit sans « a essai-w »", "a construit sans « x simulation »"]
        assert together(both, {"x/essai-y"}, x=["simulation"]) == ["x/essai-y demandée, pas activée"]
        assert together({"c": ""}, set(), x=["simulation"], milieu=["simulation"]) == [
            "c construit sans « milieu simulation »", "c construit sans « x simulation »"]
        assert together({}, set()) == ["aucun programme"]
    assert package({"package_id": "path+file:///q/services/rt#quartz-rt@1.0.0"}) == "quartz-rt"
    assert faults(json.dumps({"reason": "compiler-artifact", "target": {"name": "basalte_sys"},
                              "package_id": "path+file:///q/target/basalte/user/sys#basalte-sys@1.0.0",
                              "features": ["test-hooks"]}), set()) == [
        "basalte_sys construit avec « test-hooks »"]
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
        message = json.dumps({"reason": "compiler-artifact",
                              "package_id": "path+file:///q/services/igd#quartz-igdd@1.0.0",
                              "target": {"name": "quartz-igdd", "kind": ["bin"]},
                              "features": [], "executable": str(program)})
        with contextlib.redirect_stderr(io.StringIO()):
            assert built_marked(message, {"quartz-igdd"}, "quartz-igd simulation") == 0
            assert built_marked(message, {"quartz-igdd", "quartz-devmgr"}, "quartz-igd simulation") == 1
            assert built_marked(message, {"quartz-igdd"}, "quartz-pci essai-leurre") == 1
            program.write_bytes(b"QUARTZ-TEST-BUILD: igd essai-reprise\n")
            assert built_marked(message, {"quartz-igdd"}, "quartz-igd simulation") == 1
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
        case ["constructions"]:
            print("\n".join(constructions(packages())))
        case ["construite", name, feature, *wanted]:
            what = name if feature == "-" else f"{name} {feature}"
            raise SystemExit(built_marked(sys.stdin.read(), set(wanted), what))
        case ["binaire", *asked]:
            raise SystemExit(binaries(sys.stdin.read(), asked))
        case _:
            raise SystemExit(__doc__)
