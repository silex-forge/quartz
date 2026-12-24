#!/usr/bin/env python3
"""Tranches de Miri : la table `scripts/miri-tranches.txt`, partagée par
`check.sh` et par la CI.

Usage : miri-tranches.py verifie
        miri-tranches.py nombre
        miri-tranches.py plafond <k>
        miri-tranches.py juge <k> <secondes>
        miri-tranches.py commandes <k>
        miri-tranches.py essais

`verifie` refuse une table qui ne couvre pas chaque cible de chaque crate
de `crates/` exactement une fois (tout le crate, ou bien ses essais
unitaires `lib`, ses exemples `doc` et chacun de ses fichiers de tests/),
une tranche vide ou sans plafonds, une CI (`.github/workflows/ci.yml`)
qui ne joue pas le même nombre de tranches, et des plafonds incohérents
avec le délai de la tâche de Miri de la CI (`timeout-minutes`) : le
plafond de la CI au plus 60 % de ce délai, le plafond local au plus celui
de la CI.

Chaque tranche a deux plafonds : local (cette machine) et CI (l'exécuteur
en ligne, plus lent). `plafond` et `juge` prennent celui de la CI quand la
variable d'environnement `CI` est posée et non vide (GitHub la pose à
`true`), le local sinon. `juge <k> <s>` échoue si la tranche k a pris plus
que son plafond. `commandes <k>` écrit, une par ligne, les arguments de
chaque appel de `cargo miri test` de la tranche k (les cibles d'un crate
découpé ne se mêlent pas aux crates entiers, et `--doc` ne se mêle à
rien). `essais` joue les essais de ce script.
"""
import os
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TABLE = ROOT / "scripts" / "miri-tranches.txt"
CI = ROOT / ".github" / "workflows" / "ci.yml"

# Part du délai de la tâche de la CI qu'une tranche peut prendre au plus.
PART_DU_DELAI = 0.60


class Refus(Exception):
    """Table refusée, avec la raison."""


Plafonds = dict[int, tuple[int, int]]
Tranches = dict[int, list[tuple[str, list[str]]]]


def lire(texte: str) -> tuple[Plafonds, Tranches]:
    """Plafonds (local, CI) et contenu de chaque tranche."""
    plafonds: Plafonds = {}
    tranches: Tranches = {}
    for numero, ligne in enumerate(texte.splitlines(), 1):
        mots = ligne.split("#", 1)[0].split()
        if not mots:
            continue
        if mots[0] == "tranche":
            if len(mots) != 4 or not all(mot.isdigit() for mot in mots[1:]):
                raise Refus(f"ligne {numero} : « tranche <k> <plafond local> <plafond CI> » attendu")
            k, local, ci = (int(mot) for mot in mots[1:])
            if k in plafonds or local == 0 or ci == 0:
                raise Refus(f"ligne {numero} : tranche {k} redite ou plafond nul")
            plafonds[k] = (local, ci)
            continue
        if not mots[0].isdigit() or len(mots) < 2:
            raise Refus(f"ligne {numero} : « <k> <crate> [cible…] » attendu")
        tranches.setdefault(int(mots[0]), []).append((mots[1], mots[2:]))
    n = len(plafonds)
    if n == 0 or set(plafonds) != set(range(1, n + 1)):
        raise Refus("tranches à numéroter de 1 à n, chacune avec ses plafonds")
    if set(tranches) != set(plafonds):
        raise Refus("chaque tranche doit avoir des plafonds et un contenu, et rien d'autre")
    return plafonds, tranches


def cibles(crate: pathlib.Path) -> set[str]:
    """Les cibles de Miri d'un crate : lib, doc, chaque fichier de tests/."""
    found = {"doc"}
    if (crate / "src" / "lib.rs").exists():
        found.add("lib")
    found |= {test.stem for test in (crate / "tests").glob("*.rs")}
    return found


# La tâche de Miri de la CI, et la variable qui lui donne sa tranche.
TACHE_MIRI = "name: Miri (tranche"
VARIABLE_MIRI = "MIRI_SHARD"


def tache(ci: str, nom: str) -> str:
    """Le texte de la tâche de la CI dont le nom commence par `nom`, de ce
    nom à la tâche suivante (depuis la 0.39.1, les mutants ont aussi une
    matrice : chaque contrôle ne lit que sa tâche)."""
    debut = ci.find(nom)
    if debut < 0:
        raise Refus(f"la CI n'a pas de tâche « {nom} … »")
    suite = re.search(r"^  [a-z-]+:\s*$", ci[debut:], re.M)
    return ci[debut:debut + suite.start()] if suite else ci[debut:]


def delai_de(ci: str, nom: str = TACHE_MIRI) -> int:
    """Le délai de la tâche `nom` de la CI, en secondes."""
    trouve = re.search(r"^\s*timeout-minutes: (\d+)\s*$", tache(ci, nom), re.M)
    if not trouve:
        raise Refus(f"la tâche « {nom} » de la CI n'a pas de timeout-minutes")
    return int(trouve.group(1)) * 60


def verifier(texte: str, crates: dict[str, set[str]], ci: str,
             nom_ci: str = TACHE_MIRI, variable: str = VARIABLE_MIRI) -> int:
    """Rend le nombre de tranches ; `Refus` sinon. `crates` donne, pour
    chaque crate, les noms qu'une tranche peut prendre à part ; `nom_ci`
    et `variable`, la tâche de la CI et la variable de sa tranche."""
    plafonds, tranches = lire(texte)
    entiers: dict[str, int] = {}
    parties: dict[str, dict[str, int]] = {}
    for k, contenu in tranches.items():
        for crate, noms in contenu:
            if crate not in crates:
                raise Refus(f"tranche {k} : crate inconnu {crate}")
            if not noms:
                if crate in entiers or crate in parties:
                    raise Refus(f"{crate} : dans deux tranches")
                entiers[crate] = k
                continue
            if crate in entiers:
                raise Refus(f"{crate} : entier et découpé")
            for nom in noms:
                if nom not in crates[crate]:
                    raise Refus(f"{crate} : cible inconnue {nom}")
                if nom in parties.setdefault(crate, {}):
                    raise Refus(f"{crate} : cible {nom} deux fois")
                parties[crate][nom] = k
    for crate, attendues in crates.items():
        if crate in entiers:
            continue
        manque = attendues - set(parties.get(crate, {}))
        if manque:
            raise Refus(f"{crate} : sans tranche pour {', '.join(sorted(manque))}")
    n = len(plafonds)
    sienne = tache(ci, nom_ci)
    matrice = re.search(r"^\s*shard: \[([0-9, ]+)\]", sienne, re.M)
    if not matrice or [int(x) for x in matrice.group(1).split(",")] != list(range(1, n + 1)):
        raise Refus(f"la CI ne joue pas les tranches 1 à {n} (matrix.shard)")
    for motif in (variable + r": \"\$\{\{ matrix\.shard \}\}/(\d+)\"", r"tranche \$\{\{ matrix\.shard \}\}/(\d+)"):
        trouve = re.findall(motif, sienne)
        if not trouve or any(int(x) != n for x in trouve):
            raise Refus(f"la CI ne découpe pas en {n} tranches ({motif})")
    delai = delai_de(ci, nom_ci)
    borne = int(delai * PART_DU_DELAI)
    for k, (local, en_ligne) in plafonds.items():
        if en_ligne > borne:
            raise Refus(f"tranche {k} : plafond de la CI {en_ligne} s, au-delà de 60 % du délai ({borne} s sur {delai} s)")
        if local > en_ligne:
            raise Refus(f"tranche {k} : plafond local {local} s au-delà de celui de la CI ({en_ligne} s)")
    return n


def plafond(texte: str, k: int, en_ligne: bool) -> int:
    """Le plafond de la tranche k, celui de la CI ou le local."""
    plafonds, _ = lire(texte)
    if k not in plafonds:
        raise Refus(f"pas de tranche {k}")
    local, ci = plafonds[k]
    return ci if en_ligne else local


def juger(texte: str, k: int, secondes: int, en_ligne: bool) -> None:
    """`Refus` si la tranche k a pris plus que son plafond."""
    borne = plafond(texte, k, en_ligne)
    if secondes > borne:
        ou = "de la CI" if en_ligne else "local"
        raise Refus(f"tranche {k} : {secondes} s, au-delà de son plafond {ou} de {borne} s ; "
                    "redécouper scripts/miri-tranches.txt")


def commandes(texte: str, k: int) -> list[list[str]]:
    """Les arguments de chaque appel de `cargo miri test` de la tranche k."""
    _, tranches = lire(texte)
    if k not in tranches:
        raise Refus(f"pas de tranche {k}")
    entiers = [arg for crate, noms in tranches[k] if not noms for arg in ("-p", crate)]
    appels = [entiers] if entiers else []
    for crate, noms in tranches[k]:
        selection = [arg for nom in noms if nom != "doc"
                     for arg in (["--lib"] if nom == "lib" else ["--test", nom])]
        if selection:
            appels.append(["-p", crate, *selection])
        if "doc" in noms:
            appels.append(["-p", crate, "--doc"])
    return appels


def crates_du_depot() -> dict[str, set[str]]:
    return {crate.name: cibles(crate) for crate in sorted((ROOT / "crates").iterdir())
            if (crate / "Cargo.toml").exists()}


def en_ligne() -> bool:
    return bool(os.environ.get("CI"))


def refuse(appel, raison: str) -> None:
    try:
        appel()
    except Refus:
        return
    raise AssertionError(f"accepté : {raison}")


def essais() -> None:
    crates = {"a": {"lib", "doc", "x", "y"}, "b": {"lib", "doc"}}
    ci = ('  miri:\n    name: Miri (tranche ${{ matrix.shard }}/2)\n    timeout-minutes: 30\n'
          '        shard: [1, 2]\n'
          '          MIRI_SHARD: "${{ matrix.shard }}/2"\n')
    bonne = "tranche 1 570 1080\ntranche 2 570 1080\n1 a lib doc x\n2 a y\n2 b\n"
    assert verifier(bonne, crates, ci) == 2
    assert commandes(bonne, 1) == [["-p", "a", "--lib", "--test", "x"], ["-p", "a", "--doc"]]
    assert commandes(bonne, 2) == [["-p", "b"], ["-p", "a", "--test", "y"]]
    mauvaises = {
        "cible oubliée": "tranche 1 9 10\ntranche 2 9 10\n1 a lib doc\n2 a y\n2 b\n",
        "crate oublié": "tranche 1 9 10\ntranche 2 9 10\n1 a\n2 a\n",
        "cible deux fois": "tranche 1 9 10\ntranche 2 9 10\n1 a lib doc x y\n2 a y\n2 b\n",
        "entier et découpé": "tranche 1 9 10\ntranche 2 9 10\n1 a\n2 a y\n2 b\n",
        "crate inconnu": "tranche 1 9 10\ntranche 2 9 10\n1 a\n2 b\n2 c\n",
        "cible inconnue": "tranche 1 9 10\ntranche 2 9 10\n1 a\n2 b z\n",
        "tranche vide": "tranche 1 9 10\ntranche 2 9 10\n1 a\n1 b\n",
        "sans plafond": "tranche 1 9 10\n1 a\n2 b\n",
        "plafond nul": "tranche 1 0 10\ntranche 2 9 10\n1 a\n2 b\n",
        "plafond de la CI nul": "tranche 1 9 0\ntranche 2 9 10\n1 a\n2 b\n",
        "un seul plafond": "tranche 1 10\ntranche 2 10\n1 a\n2 b\n",
        "numéros troués": "tranche 1 9 10\ntranche 3 9 10\n1 a\n3 b\n",
        "CI au-delà de 60 % du délai": "tranche 1 570 1081\ntranche 2 570 1080\n1 a\n2 b\n",
        "local au-delà de la CI": "tranche 1 1000 900\ntranche 2 570 1080\n1 a\n2 b\n",
    }
    for raison, texte in mauvaises.items():
        refuse(lambda texte=texte: verifier(texte, crates, ci), raison)
    # La CI qui diverge : autre nombre de tranches, d'une façon ou d'une autre.
    for autre in (ci.replace("[1, 2]", "[1, 2, 3]"), ci.replace('"${{ matrix.shard }}/2"', '"${{ matrix.shard }}/3"'),
                  ci.replace("tranche ${{ matrix.shard }}/2", "tranche ${{ matrix.shard }}/6")):
        refuse(lambda autre=autre: verifier(bonne, crates, autre), "CI divergente")
    # Délai de la CI raccourci sous les plafonds, ou absent.
    refuse(lambda: verifier(bonne, crates, ci.replace("timeout-minutes: 30", "timeout-minutes: 20")), "délai raccourci")
    refuse(lambda: verifier(bonne, crates, ci.replace("    timeout-minutes: 30\n", "")), "délai absent")
    # Le délai d'une autre tâche, plus loin, n'est pas celui de Miri.
    refuse(lambda: verifier(bonne, crates, ci.replace("    timeout-minutes: 30\n", "") + "  mutants:\n    timeout-minutes: 60\n"),
           "délai d'une autre tâche")
    # La matrice d'une autre tâche, placée avant, n'est pas celle de Miri.
    avant = ('  mutants:\n    name: mutants (tranche ${{ matrix.shard }}/3)\n    timeout-minutes: 60\n'
             '        shard: [1, 2, 3]\n          MUTANTS_SHARD: "${{ matrix.shard }}/3"\n')
    assert verifier(bonne, crates, avant + ci) == 2
    refuse(lambda: verifier(bonne, crates, avant + ci.replace("        shard: [1, 2]\n", "")),
           "matrice d'une autre tâche")
    # Les deux plafonds, chacun là où il s'applique.
    assert plafond(bonne, 1, False) == 570 and plafond(bonne, 1, True) == 1080
    juger(bonne, 1, 570, False)
    refuse(lambda: juger(bonne, 1, 571, False), "local au-dessus de 570 s")
    juger(bonne, 2, 664, True)
    juger(bonne, 2, 1080, True)
    refuse(lambda: juger(bonne, 2, 1081, True), "CI au-dessus de 1 080 s")
    refuse(lambda: juger(bonne, 3, 1, True), "tranche inconnue")
    print("miri-tranches : essais verts")


def main() -> int:
    commande = sys.argv[1:] or ["verifie"]
    try:
        if commande[0] == "essais":
            essais()
            return 0
        texte = TABLE.read_text()
        if commande[0] == "verifie":
            n = verifier(texte, crates_du_depot(), CI.read_text())
            print(f"miri-tranches : {n} tranches, chaque cible une fois, CI d'accord, plafonds sous 60 % du délai")
        elif commande[0] == "nombre":
            print(len(lire(texte)[0]))
        elif commande[0] == "plafond" and len(commande) == 2:
            print(plafond(texte, int(commande[1]), en_ligne()))
        elif commande[0] == "juge" and len(commande) == 3:
            juger(texte, int(commande[1]), int(commande[2]), en_ligne())
        elif commande[0] == "commandes" and len(commande) == 2:
            for appel in commandes(texte, int(commande[1])):
                print(" ".join(appel))
        else:
            print(__doc__, file=sys.stderr)
            return 2
    except (Refus, KeyError, ValueError) as refus:
        print(f"miri-tranches : refusée : {refus}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
