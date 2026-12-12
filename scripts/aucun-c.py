#!/usr/bin/env python3
"""Contrôle « aucun code C » (décision du 2026-12-11), repris d'Onyx 0.14.0
(`scripts/aucun-c.py` ; les renvois M-7, N-B et R3-2 sont ceux de ses
relectures). Seule différence : la liste `READ` des exceptions lues est vide,
Quartz n'ayant aucune dépendance tierce. Politique par **liste fermée** : ce
qui n'est pas admis ici est refusé.

Pour l'hôte et pour la cible sans `std`, toute crate de l'arbre de
dépendances (`cargo tree -e normal,build,dev` : dépendances normales, de
développement et de construction), locale ou non, est examinée.

1. **Provenance.** Une crate vient d'un chemin local, du registre crates.io,
   ou d'un dépôt git de l'organisation `silex-forge` épinglé par une révision
   complète (40 chiffres). Toute autre source est refusée : une dépendance
   git homonyme d'une crate admise ne passe plus (R3-2, A1).
2. **Code exécuté à la construction.** Un script de construction ou une macro
   procédurale ne sont admis que pour les crates du registre de `READ`,
   reconnues par leur nom, leur version **et l'empreinte de leurs fichiers**,
   calculée ici sur ce qui est lu (celle de `Cargo.lock` ne prouve rien : un
   registre remplacé par un dossier la déclare lui-même), et dont le code a
   été lu. Une crate locale ou venue de git n'en a jamais (R3-2, A2).
3. **Liaison.** Aucun nom de liaison ou d'outil de construction de C
   (`*-sys`, `cc`, `cmake`, `bindgen`, `pkg-config`, `libc`…), aucune clé
   `links`, aucun fichier de C, d'assembleur ou d'objet.
4. **Sources.** Chaque fichier `.rs` est lu comme du Rust, commentaires et
   chaînes retirés par un analyseur lexical (un commentaire entre `extern` et
   son ABI ne cache plus rien, R3-2, B2). Le mot `extern` n'y est admis que
   sous deux formes, `extern crate` et `extern "ABI" fn` : tout le reste est
   refusé, bloc de fonctions étrangères ou `extern` passé à une macro (R3-2,
   B1). Sont refusés aussi : `link` dans un attribut, où qu'il soit
   (`cfg_attr` compris) ; l'assembleur en ligne ; `include!` et `#[path]`
   vers un fichier qui n'est pas un `.rs` de la crate ; une cible dont la
   source est hors de la crate. Les seules exceptions sont dans `READ`.
5. **Configuration de Cargo du dépôt.** `.cargo/config.toml` ne contient que
   des options `--cfg` par cible : ni éditeur de liens, ni enveloppe de
   `rustc`, ni autre option, ni registre de remplacement.

Tout échec de `cargo` arrête le contrôle en erreur : rien n'est conclu d'un
arbre qui n'a pas pu être lu.

**Ce que ce contrôle ne voit pas** (README, « Aucun code C ») : ce
qu'engendrent les scripts de construction et les macros procédurales admis
(ils ont été lus, à leur empreinte ; leur sortie n'est pas relue) ; la
bibliothèque standard et la chaîne Rust elles-mêmes (sur l'hôte, `std` se lie
à la libc du système) ; l'éditeur de liens, `RUSTFLAGS` et les fichiers de
configuration de Cargo hors du dépôt ; une source lue autrement que comme un
`.rs` de la crate par un moyen que l'analyse ne connaît pas.

Usage : scripts/aucun-c.py [RACINE]   (racine du dépôt par défaut)
"""
import hashlib
import json
import os
import pathlib
import re
import subprocess
import sys
import tomllib

CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
# Dépôt de l'organisation, épinglé : la révision demandée est complète et
# c'est celle qui a été résolue.
SILEX_GIT = re.compile(r"git\+https://github\.com/silex-forge/[A-Za-z0-9_.-]+\?rev=([0-9a-f]{40})#\1")

# Crates du registre dont une exception a été lue, reconnues par nom, version
# et empreinte de leurs fichiers (`content`). Quartz n'a aucune dépendance
# tierce : la liste est vide, et toute exception (script de construction
# `build`, macro procédurale `proc-macro`, assembleur `asm`, `extern`,
# `include`) est donc refusée. Une crate n'entre ici qu'après lecture, sous la
# forme `"nom version": ("empreinte", {"exception", …})`.
READ = {}
FORBIDDEN_NAME = re.compile(r"-sys$|^(cc|cmake|bindgen|pkg-config|libc|vcpkg|openssl|autocfg-c)$")
FORBIDDEN_SUFFIX = {".c", ".h", ".cc", ".cpp", ".cxx", ".hpp", ".s", ".S", ".asm",
                    ".o", ".a", ".so", ".dylib", ".dll", ".lib"}
# Les deux seules formes admises du mot `extern` : `extern crate`, et
# `extern "ABI" fn` (une fonction écrite en Rust, ou un type de pointeur :
# rien n'est lié). Les chaînes sont vides ici (voir `lex`).
EXTERN = re.compile(r"\bextern\b")
EXTERN_ALLOWED = re.compile(r'extern\s+crate\b|extern\s*(?:""\s*)?fn\b')
ATTRIBUTE = re.compile(r"#\s*!?\s*\[")
LINK_WORD = re.compile(r"\blink(?:age|_[a-z_]+)?\b")
# Le nom seul, sans `!` : une macro importée sous un autre nom porte encore
# le sien à l'import.
ASSEMBLY = re.compile(r"\b(?:global_asm|naked_asm|asm|naked)\b")
INCLUDE = re.compile(r"\binclude\b")
PATH_ATTRIBUTE = re.compile(r'\bpath\s*=\s*("")?')
TARGETS_BARE = ("x86_64-unknown-none",)
SOURCE_MAX = 8 * 1024 * 1024
TIMEOUT_SECONDS = 600
SKIPPED_DIRECTORIES = ("target", ".git")


def fail(message):
    sys.exit(f"aucun C : {message}")


def run(root, command):
    """Sortie de `command` ; tout échec arrête le contrôle."""
    try:
        done = subprocess.run(command, cwd=root, capture_output=True, text=True,
                              timeout=TIMEOUT_SECONDS)
    except (OSError, subprocess.TimeoutExpired) as error:
        fail(f"`{' '.join(command)}` n'a pas abouti ({error}) : rien n'est conclu")
    if done.returncode != 0:
        tail = "\n".join(done.stderr.splitlines()[-8:])
        fail(f"`{' '.join(command)}` a échoué (code {done.returncode}) : rien n'est conclu\n{tail}")
    return done.stdout


def tree(root, target):
    """Crates (nom, version) de l'arbre complet pour `target`."""
    out = run(root, ["cargo", "tree", "--locked", "--workspace", "--all-features",
                     "-e", "normal,build,dev",
                     "--target", target, "--prefix", "none", "--format", "{p}"])
    found = set()
    for line in out.splitlines():
        parts = line.split()
        if not parts:
            continue
        if len(parts) < 2 or not re.fullmatch(r"v\d+\.\d+\.\d+\S*", parts[1]):
            fail(f"ligne de `cargo tree` illisible : {line!r}")
        found.add((parts[0], parts[1][1:]))
    if not found:
        fail(f"`cargo tree` ne donne aucune crate pour {target} : rien n'est conclu")
    return found


def content(directory):
    """Empreinte des fichiers d'une crate : SHA-256 des couples (chemin,
    SHA-256 du fichier), triés. Les deux témoins que Cargo écrit lui-même à
    côté des sources n'en font pas partie."""
    total = hashlib.sha256()
    for path in sorted(sources(directory)):
        if path.name in (".cargo-ok", ".cargo-checksum.json"):
            continue
        ordinary = path.is_file() and not path.is_symlink()
        digest = hashlib.sha256(path.read_bytes()).hexdigest() if ordinary else "non ordinaire"
        total.update(f"{path.relative_to(directory).as_posix()}\0{digest}\n".encode())
    return total.hexdigest()


class Unreadable(Exception):
    """Source que l'analyse lexicale ne sait pas lire jusqu'au bout."""


RAW_STRING = re.compile(r'[bc]?r(#*)"')
STRING = re.compile(r'[bc]?"(?:\\.|[^"\\])*"', re.DOTALL)
CHARACTER = re.compile(r"b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^\\'\n])'")
WORD = re.compile(r"[A-Za-z0-9_]")


def lex(text):
    """Rend (code, chaînes) : `text` sans ses commentaires, chaque chaîne
    réduite à `""`, et le contenu de ces chaînes dans l'ordre. Un commentaire
    devient une espace : `extern /* … */ "C" {` se lit `extern "" {`.

    `Unreadable` si un commentaire ou une chaîne ne se ferme pas : rien n'est
    conclu d'une source lue à moitié.
    """
    bare, strings, i, n = [], [], 0, len(text)
    while i < n:
        c = text[i]
        if text.startswith("//", i):
            end = text.find("\n", i)
            i = n if end < 0 else end
            continue
        if text.startswith("/*", i):
            depth, i = 1, i + 2
            while depth:
                opened, closed = text.find("/*", i), text.find("*/", i)
                if closed < 0:
                    raise Unreadable("commentaire non fermé")
                if 0 <= opened < closed:
                    depth, i = depth + 1, opened + 2
                else:
                    depth, i = depth - 1, closed + 2
            bare.append(" ")
            continue
        literal = None
        if c in 'brc"' and not (i and WORD.match(text[i - 1])):
            raw = RAW_STRING.match(text, i)
            if raw:
                end = text.find('"' + raw.group(1), raw.end())
                if end < 0:
                    raise Unreadable("chaîne brute non fermée")
                literal = text[i:end + 1 + len(raw.group(1))]
            else:
                found = STRING.match(text, i)
                if found:
                    literal = found.group()
                elif c == '"':
                    raise Unreadable("chaîne non fermée")
        elif c == '"':
            found = STRING.match(text, i)
            if not found:
                raise Unreadable("chaîne non fermée")
            literal = found.group()
        if literal is not None:
            bare.append('""')
            strings.append(literal[literal.index('"') + 1:literal.rindex('"')])
            i += len(literal)
            continue
        if c == "'" or (c == "b" and text.startswith("b'", i) and not (i and WORD.match(text[i - 1]))):
            found = CHARACTER.match(text, i)
            if found:
                bare.append("' '")
                i = found.end()
                continue
        bare.append(c)
        i += 1
    return "".join(bare), strings


def attributes(code):
    """Chaque attribut `#[…]` ou `#![…]` de `code`, crochets appariés :
    (position de son texte, texte)."""
    for start in ATTRIBUTE.finditer(code):
        depth, i = 1, start.end()
        while depth and i < len(code):
            depth += {"[": 1, "]": -1}.get(code[i], 0)
            i += 1
        yield start.end(), code[start.end():i - 1]


def inside(directory, path):
    """`path` est-il un fichier `.rs` de la crate, hors des dossiers non lus ?"""
    try:
        relative = path.resolve().relative_to(directory.resolve())
    except ValueError:
        return False
    return path.suffix == ".rs" and not set(relative.parts[:-1]) & set(SKIPPED_DIRECTORIES)


def examine_source(directory, path):
    """Raisons de refuser la source `path` : couples (exception qui
    l'admettrait ou None, raison)."""
    if path.is_symlink() or not path.is_file() or path.stat().st_size > SOURCE_MAX:
        return [(None, "source non ordinaire ou trop grande, non lue")]
    try:
        code, strings = lex(path.read_text(encoding="utf-8"))
    except (Unreadable, UnicodeDecodeError) as error:
        return [(None, f"source illisible ({error}), non lue")]
    bad = []
    if any(not EXTERN_ALLOWED.match(code, found.start()) for found in EXTERN.finditer(code)):
        bad.append(("extern", "`extern` hors de `extern crate` et de `extern \"ABI\" fn` "
                          "(bloc de fonctions étrangères, ou `extern` passé à une macro)"))
    if any(LINK_WORD.search(attribute) for _, attribute in attributes(code)):
        bad.append((None, "attribut de liaison (`link`)"))
    if ASSEMBLY.search(code):
        bad.append(("asm", "assembleur en ligne"))
    if INCLUDE.search(code):
        bad.append(("include", "`include!` (source lue hors des fichiers `.rs` examinés)"))
    for start, attribute in attributes(code):
        for found in PATH_ATTRIBUTE.finditer(attribute):
            # Le fichier nommé : la chaîne de ce rang dans la source (chaque
            # chaîne vaut `""` dans `code`) ; aucun si ce n'est pas un littéral.
            target = None
            if found.group(1):
                target = strings[code.count('""', 0, start + found.start(1))]
            if target is None or not inside(directory, path.parent / target):
                bad.append((None, f"#[path = {target!r}] : hors des fichiers `.rs` examinés"))
    return bad


def sources(directory):
    """Fichiers d'une crate, sans ses produits de construction."""
    for base, dirs, files in os.walk(directory):
        dirs[:] = [d for d in dirs if d not in SKIPPED_DIRECTORIES]
        for name in files:
            yield pathlib.Path(base) / name


def examine(package):
    """Raisons de refuser `package` (liste vide : rien à dire)."""
    name, version, source = package["name"], package["version"], package["source"]
    key, local = f"{name} {version}", source is None
    if local:
        where = "crate locale"
    elif source == CRATES_IO:
        where = "crate du registre"
    elif SILEX_GIT.fullmatch(source):
        where = "crate d'un dépôt silex-forge épinglé"
    else:
        return [f"{key} : source hors liste fermée ({source}) ; seuls sont admis un chemin "
                "local, le registre crates.io et un dépôt git silex-forge épinglé par une "
                "révision complète"]
    directory = pathlib.Path(package["manifest_path"]).parent
    # Ce qui demande une exception (ou n'en admet aucune : None).
    found = []
    if FORBIDDEN_NAME.search(name):
        found.append((None, f"{key} : liaison ou outil de construction de C"))
    if package.get("links"):
        found.append((None, f"{key} : links = {package['links']}"))
    kinds = {kind for target in package["targets"] for kind in target["kind"]}
    outside = "hors liste fermée" if source == CRATES_IO else "(rien de tel n'est admis hors du registre)"
    if "custom-build" in kinds:
        found.append(("build", f"{key} ({where}) : script de construction {outside}"))
    if "proc-macro" in kinds:
        found.append(("proc-macro", f"{key} ({where}) : macro procédurale {outside}"))
    for target in package["targets"]:
        if not inside(directory, pathlib.Path(target["src_path"])):
            found.append((None, f"{key} : cible {target['name']} hors des fichiers `.rs` de la crate"))
    for path in sources(directory):
        shown = f"{key} : {path.relative_to(directory)}"
        if path.suffix in FORBIDDEN_SUFFIX:
            found.append((None, f"{shown} : fichier de C, d'assembleur ou d'objet"))
        elif path.suffix == ".rs":
            found.extend((exception, f"{shown} : {reason}")
                         for exception, reason in examine_source(directory, path))
    # Exceptions lues : seulement pour la crate du registre dont les fichiers
    # ont cette empreinte.
    read, bad = set(), []
    if source == CRATES_IO and key in READ:
        expected, read = READ[key]
        if content(directory) != expected:
            read = set()
            bad.append(f"{key} : contenu différent de celui qui a été lu (empreinte "
                       f"{content(directory)})")
    bad.extend(reason for exception, reason in found if exception not in read)
    return bad


def examine_configuration(root):
    """Raisons de refuser la configuration de Cargo du dépôt."""
    bad = []
    for name in ("config.toml", "config"):
        path = root / ".cargo" / name
        if not (path.exists() or path.is_symlink()):
            continue
        try:
            config = tomllib.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError) as error:
            bad.append(f".cargo/{name} : illisible ({error})")
            continue
        for table, content in config.items():
            for target, options in (content.items() if table == "target" else [(None, None)]):
                flags = options.get("rustflags") if isinstance(options, dict) else None
                plain = (isinstance(options, dict) and set(options) == {"rustflags"}
                         and isinstance(flags, list) and len(flags) % 2 == 0
                         and all(flag == "--cfg" for flag in flags[0::2])
                         and all(isinstance(value, str) and not value.startswith("-")
                                 for value in flags[1::2]))
                if not plain:
                    shown = table if target is None else f"target.{target}"
                    bad.append(f".cargo/{name} : [{shown}] hors liste fermée (seules des options "
                               "`--cfg` par cible sont admises)")
    return bad


def main():
    root = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else pathlib.Path(__file__).parent.parent)
    root = root.resolve()
    # D'abord la configuration : elle agit sur les commandes qui suivent.
    bad = examine_configuration(root)
    if bad:
        fail("configuration de Cargo du dépôt :\n  " + "\n  ".join(bad))
    host = re.search(r"^host: (\S+)$", run(root, ["rustc", "-vV"]), re.MULTILINE)
    if not host:
        fail("hôte de rustc illisible")
    metadata = json.loads(run(root, ["cargo", "metadata", "--locked", "--format-version", "1",
                                     "--all-features"]))
    packages = {(p["name"], p["version"]): p for p in metadata["packages"]}
    if len(packages) != len(metadata["packages"]):
        fail("deux crates de même nom et de même version, de sources différentes")
    wanted = set()
    for target in (host.group(1), *TARGETS_BARE):
        wanted |= tree(root, target)
    local = 0
    for key in sorted(wanted):
        package = packages.get(key)
        if package is None:
            bad.append(f"{key[0]} {key[1]} : absente de `cargo metadata`, non examinée")
            continue
        local += package["source"] is None
        bad.extend(examine(package))
    if bad:
        fail("code C, liaison native ou code exécuté à la construction :\n  " + "\n  ".join(bad))
    print(f"aucun C : {len(wanted)} crates examinées, dont {local} locales ; aucune source hors "
          f"liste fermée, aucun script de construction ni macro procédurale hors liste fermée, "
          f"aucun lien natif, aucun `extern` hors des formes admises")


if __name__ == "__main__":
    main()
