#!/usr/bin/env python3
"""Écrit un fichier `.ucode` d'essai, fait ici, au format TLV d'iwlwifi.

Ce n'est pas un micrologiciel : un en-tête, un IML et une section LMAC et
UMAC d'octets reconnaissables, de quoi faire compter au pilote une part DMA
et la réclamer (scénario `wifi-intel-leurre`). Le vrai fichier d'Intel
n'entre jamais dans le dépôt ni dans la CI.

Usage : scripts/ucode-essai.py <fichier>
"""

import struct
import sys

MAGIC = 0x0A4C5749
TLV_SEC_RT = 19
TLV_IML = 52
CPU1_CPU2_SEPARATOR = 0xFFFFCCCC


def tlv(kind: int, data: bytes) -> bytes:
    padded = data + bytes(-len(data) % 4)
    return struct.pack("<II", kind, len(data)) + padded


def section(offset: int, data: bytes) -> bytes:
    return tlv(TLV_SEC_RT, struct.pack("<I", offset) + data)


def pattern(seed: int, length: int) -> bytes:
    return bytes((seed + index) % 251 for index in range(length))


def main() -> int:
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    text = b"essai/quartz".ljust(64, b"\0")
    header = struct.pack("<II", 0, MAGIC) + text + struct.pack("<IIQ", 89, 7, 0)
    assert len(header) == 88
    body = (tlv(TLV_IML, pattern(9, 4100))
            + section(0x0040_0000, pattern(1, 5000))
            + section(CPU1_CPU2_SEPARATOR, b"")
            + section(0x0080_0000, pattern(3, 13)))
    with open(sys.argv[1], "wb") as out:
        out.write(header + body)
    return 0


if __name__ == "__main__":
    sys.exit(main())
