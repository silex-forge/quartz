#!/usr/bin/env python3
"""Écrit un fichier `.ucode` d'essai, fait ici, au format TLV d'iwlwifi.

Ce n'est pas un micrologiciel : un en-tête, un IML et une section LMAC et
UMAC d'octets reconnaissables, de quoi faire compter au pilote une part DMA
et la réclamer (scénario `wifi-intel-leurre`). Le vrai fichier d'Intel
n'entre jamais dans le dépôt ni dans la CI.

Avec --pnvm, il écrit de même un PNVM d'essai : deux parties (SKU, type
de MAC et de radio de l'AX211, version, deux données en morceaux
d'octets reconnaissables), pour que le pilote en compte la réserve dans
sa part (scénario `wifi-intel-leurre`). Le vrai PNVM d'Intel n'entre
jamais dans le dépôt ni dans la CI.

Usage : scripts/ucode-essai.py <fichier>
        scripts/ucode-essai.py --pnvm <fichier>
"""

import struct
import sys

MAGIC = 0x0A4C5749
TLV_SEC_RT = 19
TLV_IML = 52
CPU1_CPU2_SEPARATOR = 0xFFFFCCCC
TLV_ENABLED_CAPABILITIES = 30
TLV_HW_TYPE = 58
TLV_PNVM_VERSION = 62
TLV_PNVM_SKU = 64


def tlv(kind: int, data: bytes) -> bytes:
    padded = data + bytes(-len(data) % 4)
    return struct.pack("<II", kind, len(data)) + padded


def section(offset: int, data: bytes) -> bytes:
    return tlv(TLV_SEC_RT, struct.pack("<I", offset) + data)


def pattern(seed: int, length: int) -> bytes:
    return bytes((seed + index) % 251 for index in range(length))


def pnvm() -> bytes:
    """Deux parties, comme le vrai fichier en porte quatre : celle du SKU
    [1, 2, 3] fait 2 + 5 000 octets (1 + 2 pages en morceaux), l'autre
    2 + 9 000 (1 + 3)."""
    body = b""
    for sku, sizes in (((1, 2, 3), (2, 5000)), ((1, 2, 4), (2, 9000))):
        body += tlv(TLV_PNVM_SKU, struct.pack("<III", *sku))
        # MAC « ma » (0x44), radio « gf » (0x10D), puis un mot sans usage.
        body += tlv(TLV_HW_TYPE, struct.pack("<HHI", 0x44, 0x10D, 0))
        body += tlv(TLV_PNVM_VERSION, struct.pack("<I", 0x9B0C876B))
        for index, size in enumerate(sizes):
            body += section(0xCAFEDEAD ^ index, pattern(40 + index, size))
    return body


def main() -> int:
    if len(sys.argv) == 3 and sys.argv[1] == "--pnvm":
        with open(sys.argv[2], "wb") as out:
            out.write(pnvm())
        return 0
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    text = b"essai/quartz".ljust(64, b"\0")
    header = struct.pack("<II", 0, MAGIC) + text + struct.pack("<IIQ", 89, 7, 0)
    assert len(header) == 88
    # La capacité FRAGMENTED_PNVM_IMG (32 : mot 1, bit 0), que le fichier
    # 89 porte : le PNVM se donne en morceaux.
    body = (tlv(TLV_ENABLED_CAPABILITIES, struct.pack("<II", 1, 1))
            + tlv(TLV_IML, pattern(9, 4100))
            + section(0x0040_0000, pattern(1, 5000))
            + section(CPU1_CPU2_SEPARATOR, b"")
            + section(0x0080_0000, pattern(3, 13)))
    with open(sys.argv[1], "wb") as out:
        out.write(header + body)
    return 0


if __name__ == "__main__":
    sys.exit(main())
