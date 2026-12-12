#!/usr/bin/env python3
"""Chaque lien relatif d'un document Markdown suivi mène à un fichier du dépôt.

Usage : scripts/liens.py   (depuis la racine du dépôt)
"""
import pathlib
import re
import subprocess
import sys

LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
SIZE_MAX = 4 * 1024 * 1024


def main():
    root = pathlib.Path(__file__).resolve().parent.parent
    listed = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard",
                             "*.md"], cwd=root, capture_output=True, text=True, check=True)
    documents = [root / name for name in listed.stdout.split("\0") if name]
    if not documents:
        sys.exit("liens : aucun document trouvé")
    bad, seen = [], 0
    for document in documents:
        if document.is_symlink() or not document.is_file() or document.stat().st_size > SIZE_MAX:
            bad.append(f"{document.relative_to(root)} : document non ordinaire ou trop grand")
            continue
        for target in LINK.findall(document.read_text(encoding="utf-8")):
            if re.match(r"[a-z]+:", target) or target.startswith("#"):
                continue
            seen += 1
            path = (document.parent / target.split("#")[0]).resolve()
            if not path.exists() or root not in (path, *path.parents):
                bad.append(f"{document.relative_to(root)} : lien mort ou hors du dépôt, {target}")
    if bad:
        sys.exit("liens :\n  " + "\n  ".join(bad))
    print(f"liens : {seen} liens relatifs dans {len(documents)} documents, tous résolus")


if __name__ == "__main__":
    main()
