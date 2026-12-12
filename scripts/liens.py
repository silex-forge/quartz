#!/usr/bin/env python3
"""Chaque lien relatif d'un document suivi (Markdown, ou page HTML du manuel)
mène à un fichier du dépôt ; dans le manuel, l'ancre doit exister aussi.

Usage : scripts/liens.py   (depuis la racine du dépôt)
"""
import pathlib
import re
import subprocess
import sys

LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
HREF = re.compile(r'(?:href|src)="([^"]+)"')
ANCHOR = re.compile(r'id="([^"]+)"')
SIZE_MAX = 4 * 1024 * 1024


def main():
    root = pathlib.Path(__file__).resolve().parent.parent
    listed = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard",
                             "*.md", "*.html"], cwd=root, capture_output=True, text=True, check=True)
    documents = [root / name for name in listed.stdout.split("\0") if name]
    if not documents:
        sys.exit("liens : aucun document trouvé")
    bad, seen = [], 0
    for document in documents:
        if document.is_symlink() or not document.is_file() or document.stat().st_size > SIZE_MAX:
            bad.append(f"{document.relative_to(root)} : document non ordinaire ou trop grand")
            continue
        html = document.suffix == ".html"
        pattern = HREF if html else LINK
        for target in pattern.findall(document.read_text(encoding="utf-8")):
            if re.match(r"[a-z]+:", target):
                # Le manuel ne charge aucune ressource externe.
                if html:
                    bad.append(f"{document.relative_to(root)} : ressource externe, {target}")
                continue
            if target.startswith("#"):
                continue
            seen += 1
            name, _, anchor = target.partition("#")
            path = (document.parent / name).resolve()
            if not path.is_file() and not (path.is_dir() and not html) or root not in (path, *path.parents):
                bad.append(f"{document.relative_to(root)} : lien mort ou hors du dépôt, {target}")
            elif html and anchor and path.suffix == ".html" and path.stat().st_size <= SIZE_MAX:
                if anchor not in ANCHOR.findall(path.read_text(encoding="utf-8")):
                    bad.append(f"{document.relative_to(root)} : ancre absente, {target}")
    if bad:
        sys.exit("liens :\n  " + "\n  ".join(bad))
    print(f"liens : {seen} liens relatifs dans {len(documents)} documents, tous résolus")


if __name__ == "__main__":
    main()
