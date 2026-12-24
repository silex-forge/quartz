#!/usr/bin/env python3
"""Extrait des en-têtes publiés de Linux les constantes et la disposition
des structures de virtio.

Source indépendante de ce dépôt : les fichiers `linux/virtio_*.h` des
en-têtes de l'interface du noyau Linux (paquet `linux-api-headers` ou
équivalent), qui suivent la norme virtio. Les tests rejouent le fichier
produit contre ce que les crates écrivent et lisent : numéros de commande,
bits de fonctionnalité, décalage de chaque champ.

Usage : table-virtio.py RÉPERTOIRE_DES_EN-TÊTES FICHIER_DE_SORTIE

Lignes du fichier de sortie, séparées par des tabulations :
    C  NOM  valeur                    constante (`#define` ou énumération)
    F  structure.champ  décalage  taille
    S  structure  taille

L'analyse ne connaît que ce que ces en-têtes emploient : entiers de taille
fixe, tableaux, structures et unions emboîtées, attribut `packed`. Une
structure dont une déclaration a une forme inconnue est laissée de côté et
nommée sur la sortie d'erreur : rien n'est deviné.

Ce script n'est pas joué par la porte (il lui faut les en-têtes) ; le
fichier qu'il produit est suivi dans le dépôt.
"""
import pathlib
import re
import sys

HEADERS = ["virtio_config.h", "virtio_ring.h", "virtio_pci.h", "virtio_blk.h",
           "virtio_input.h", "virtio_gpu.h", "virtio_ids.h", "virtio_net.h"]
SCALARS = {"__u8": 1, "__u16": 2, "__u32": 4, "__u64": 8, "__s32": 4,
           "__le16": 2, "__le32": 4, "__le64": 8,
           "__virtio16": 2, "__virtio32": 4, "__virtio64": 8, "char": 1}

constants: dict[str, int] = {}
structs: dict[str, tuple[int, int, list]] = {}  # nom -> (taille, alignement, champs)


def number(text: str):
    text = text.strip()
    if re.fullmatch(r"0[xX][0-9a-fA-F]+|[0-9]+", text):
        return int(text, 0)
    found = re.fullmatch(r"\(?\s*1\s*(?:ULL|UL|U)?\s*<<\s*([0-9]+)\s*\)?", text)
    if found:
        return 1 << int(found.group(1))
    return constants.get(text)


def split(body: str) -> list[str]:
    """Déclarations d'un corps, coupées aux `;` de premier niveau."""
    parts, depth, start = [], 0, 0
    for index, char in enumerate(body):
        depth += char == "{"
        depth -= char == "}"
        if char == ";" and depth == 0:
            parts.append(body[start:index].strip())
            start = index + 1
    return [part for part in parts if part]


def layout(body: str, union: bool, packed: bool):
    fields, offset, size, alignment = [], 0, 0, 1
    for declaration in split(body):
        inner = re.fullmatch(r"(struct|union)\s*(\w*)\s*\{(.*)\}\s*(\w*)\s*(?:\[(\w*)\])?", declaration, re.S)
        if inner:
            kind, tag, inner_body, name, count = inner.groups()
            one, align, inner_fields = layout(inner_body, kind == "union", False)
            if tag:
                structs[tag] = (one, align, inner_fields)
        else:
            plain = re.fullmatch(r"(struct\s+\w+|\w+)\s+(\w+)\s*(?:\[(\w*)\])?", declaration)
            if not plain:
                raise ValueError(f"déclaration inconnue : {declaration!r}")
            kind, name, count = plain.groups()
            if kind.startswith("struct") and kind.split()[1] in structs:
                one, align, inner_fields = structs[kind.split()[1]]
            elif kind in SCALARS:
                one, align, inner_fields = SCALARS[kind], SCALARS[kind], []
            else:
                raise ValueError(f"type inconnu : {declaration!r}")
        # Un tableau sans taille (membre flexible) n'occupe rien.
        repeat = 1 if count is None else 0 if count == "" else number(count)
        if repeat is None:
            raise ValueError(f"taille de tableau inconnue : {declaration!r}")
        if packed:
            align = 1
        at = 0 if union else -(-offset // align) * align
        fields.append((name, at, one * repeat))
        fields += [(f"{name}.{sub}", at + sub_at, sub_size) for sub, sub_at, sub_size in inner_fields]
        offset = at + one * repeat
        size = max(size, offset)
        alignment = max(alignment, align)
    return -(-size // alignment) * alignment, alignment, fields


def main() -> int:
    directory = pathlib.Path(sys.argv[1])
    out = pathlib.Path(sys.argv[2])
    for header in HEADERS:
        text = (directory / header).read_text(encoding="utf-8", errors="replace")
        text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
        text = re.sub(r"//[^\n]*", "", text)
        for name, value in re.findall(r"^#define\s+(VIRTIO_\w+)[ \t]+([^\n]+)$", text, re.M):
            value = number(value)
            if value is not None:
                constants[name] = value
        for body in re.findall(r"\benum\s+\w*\s*\{(.*?)\}", text, re.S):
            following = 0
            for entry in body.split(","):
                entry = entry.strip()
                if not entry:
                    continue
                name, _, value = entry.partition("=")
                value = number(value) if value.strip() else following
                if value is None:
                    sys.exit(f"énumération inconnue : {entry!r}")
                constants[name.strip()] = value
                following = value + 1
        for found in re.finditer(r"^struct\s+(\w+)\s*\{", text, re.M):
            depth, index = 1, found.end()
            while depth:
                depth += text[index] == "{"
                depth -= text[index] == "}"
                index += 1
            tail = text[index:text.index(";", index)]
            # Des `#define` écrits au milieu d'une structure (leurs
            # constantes sont déjà relevées plus haut) ne sont pas des champs.
            body = re.sub(r"^[ \t]*#define[^\n]*$", "", text[found.end():index - 1], flags=re.M)
            try:
                structs[found.group(1)] = layout(body, False, "packed" in tail)
            except ValueError as error:
                # Structure laissée de côté, dite : un test qui en a besoin
                # échouera en ne la trouvant pas.
                print(f"{header} : {found.group(1)} ignorée ({error})", file=sys.stderr)
    lines = [
        "# Constantes et structures de virtio, extraites de linux/virtio_*.h.",
        "# Produit par scripts/table-virtio.py ; ne pas éditer à la main.",
    ]
    lines += [f"C\t{name}\t{value}" for name, value in sorted(constants.items())]
    for name, (size, _, fields) in sorted(structs.items()):
        lines.append(f"S\t{name}\t{size}")
        lines += [f"F\t{name}.{field}\t{at}\t{length}" for field, at, length in fields]
    if len(constants) < 100 or len(structs) < 20:
        print(f"{len(constants)} constantes, {len(structs)} structures seulement", file=sys.stderr)
        return 1
    out.write_text("\n".join(lines) + "\n")
    print(f"{len(constants)} constantes, {len(structs)} structures dans {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
