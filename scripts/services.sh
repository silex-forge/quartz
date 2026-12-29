#!/usr/bin/env bash
# Construit les services de Quartz contre le Basalte épinglé et assemble
# une partition de démarrage par manifeste de `services/manifests/`.
#
# Usage : scripts/services.sh <manifeste sans extension> [fonctionnalité…]
#   scripts/services.sh pilotes
#   scripts/services.sh pilotes quartz-ps2d/essai-mort
#   scripts/services.sh pilotes quartz-xhcid/essai-mort
#   scripts/services.sh pilotes quartz-nvmed/essai-mort
#   scripts/services.sh gpu quartz-witness/gpu quartz-gpud/essai-mort
#   scripts/services.sh reseau quartz-witness/reseau
#   scripts/services.sh gpu quartz-witness/gpu
#   scripts/services.sh wifi-intel
# Une fonctionnalité se nomme avec son paquet. Résultat :
# target/essai/<manifeste>/esp (chargeur, noyau d'essai, image) et
# target/essai/<manifeste>/esp-livre (chargeur et noyau livrés, image).
# « Livré » ne dit que le noyau : les services sont ceux demandés,
# fonctionnalités d'essai comprises, et le témoin en est toujours un. Rien de
# target/essai ne se distribue ; la construction livrée des services est
# celle que contrôle check.sh (`marques-essai.py livree`).
#
# QUARTZ_WIFI_FW=<fichier> pose le micrologiciel du Wi-Fi (rtw8851b_fw-1.bin,
# décompressé, ou .zst décompressé ici par zstd) comme entrée de données
# `rtw8851b_fw` de l'image, que le pilote lit par sa capacité
# `boot-entry:rtw8851b_fw` (Basalte 0.29.0). Il n'est jamais copié dans le
# dépôt. Sans lui, l'entrée n'existe pas : l'assemblage refuserait la
# capacité, elle est donc retirée d'une copie du manifeste, et le pilote
# écrit « no firmware in the boot image ».
#
# QUARTZ_IWL_FW=<fichier> pose de même le micrologiciel de l'AX211
# (iwlwifi-ma-b0-gf-a0-89.ucode, décompressé, ou .zst) comme entrée
# `iwl_ucode`, lue par `boot-entry:iwl_ucode` ; sans lui, la capacité est
# retirée de la copie du manifeste et le pilote écrit « no firmware in the
# boot image ».
#
# QUARTZ_IWL_PNVM=<fichier> pose de même le PNVM de l'AX211
# (iwlwifi-ma-b0-gf-a0.pnvm, décompressé, ou .zst) comme entrée `iwl_pnvm`,
# lue par `boot-entry:iwl_pnvm` ; sans lui, la capacité est retirée et le
# pilote écrit « no PNVM in the boot image ». Jamais copié dans le dépôt.
#
# Commande lourde : sur une machine partagée, à lancer sous un plafond de
# mémoire.
set -euo pipefail
cd "$(dirname "$0")/.."

name="${1:?usage : scripts/services.sh <manifeste> [fonctionnalité…]}"
shift
features="$*"
manifest="services/manifests/$name.silex"
[[ -f "$manifest" ]] || {
    echo "$manifest absent" >&2
    exit 1
}

scripts/basalte.sh
export CARGO_TARGET_DIR="$PWD/target/services"
# Cargo le créerait, mais le shell y ouvre `construite.json` avant de le lancer.
mkdir -p "$CARGO_TARGET_DIR"

# Les services : exécutables indépendants de la position, chaque segment
# au début d'une page, comme Basalte construit les siens.
sep=$'\x1f'
CARGO_ENCODED_RUSTFLAGS="-C${sep}relocation-model=pie${sep}-C${sep}link-arg=-zseparate-loadable-segments" \
    cargo build --manifest-path services/Cargo.toml --locked --release \
    --target x86_64-unknown-none -p quartz-ps2d -p quartz-fbd -p quartz-inventory -p quartz-devmgr -p quartz-xhcid -p quartz-nvmed -p quartz-netd -p quartz-gpud -p quartz-igdd -p quartz-wifid -p quartz-iwld -p quartz-diskd -p quartz-partd -p quartz-witness -p quartz-victim -p quartz-render \
    ${features:+--features "$features"} \
    --message-format=json-render-diagnostics >"$CARGO_TARGET_DIR/construite.json"

# Les constructions d'essai portent leur marque jusque dans le binaire.
# shellcheck disable=SC2086 # un argument par fonctionnalité
python3 -I scripts/marques-essai.py binaire ${features//,/ } <"$CARGO_TARGET_DIR/construite.json"

work="target/essai/$name"
mkdir -p "$work"
firmware=()
if [[ -n "${QUARTZ_WIFI_FW:-}" ]]; then
    case "$QUARTZ_WIFI_FW" in
    *.zst)
        zstd -dqf "$QUARTZ_WIFI_FW" -o "$work/rtw8851b_fw.bin"
        firmware=("data:rtw8851b_fw=$work/rtw8851b_fw.bin")
        ;;
    *) firmware=("data:rtw8851b_fw=$QUARTZ_WIFI_FW") ;;
    esac
fi
if [[ -n "${QUARTZ_IWL_FW:-}" ]]; then
    case "$QUARTZ_IWL_FW" in
    *.zst)
        zstd -dqf "$QUARTZ_IWL_FW" -o "$work/iwl_ucode.bin"
        firmware+=("data:iwl_ucode=$work/iwl_ucode.bin")
        ;;
    *) firmware+=("data:iwl_ucode=$QUARTZ_IWL_FW") ;;
    esac
fi
if [[ -n "${QUARTZ_IWL_PNVM:-}" ]]; then
    case "$QUARTZ_IWL_PNVM" in
    *.zst)
        zstd -dqf "$QUARTZ_IWL_PNVM" -o "$work/iwl_pnvm.bin"
        firmware+=("data:iwl_pnvm=$work/iwl_pnvm.bin")
        ;;
    *) firmware+=("data:iwl_pnvm=$QUARTZ_IWL_PNVM") ;;
    esac
fi
# Chaque capacité `boot-entry:` d'un micrologiciel absent est retirée.
# QUARTZ_IWL_LEURRE=1 (scénario `wifi-intel-leurre` seulement) : la table
# des puces donne le droit de l'AX211 (0x03028000) au commutateur rocker de
# QEMU (1b36:0006, classe 02.80.00), pour que le pilote d'Intel réclame une
# carte, sa part DMA comprise, sur une machine sans AX211. Jamais dans une
# image livrée.
# QUARTZ_OPALE : le dossier des binaires d'Opale pour Silex (`opaled`,
# `opale-presente`), pour le manifeste `opale` ; ils ne sont pas de ce dépôt.
opale=()
if [[ -n "${QUARTZ_OPALE:-}" ]]; then
    for binary in opaled opale-presente; do
        [[ -f "$QUARTZ_OPALE/$binary" ]] || {
            echo "QUARTZ_OPALE : $QUARTZ_OPALE/$binary absent" >&2
            exit 1
        }
        opale+=("$binary=$QUARTZ_OPALE/$binary")
    done
fi
chips=services/manifests/chip_rights.txt
if [[ "${QUARTZ_IWL_LEURRE:-}" == 1 ]]; then
    sed 's/^0x03028000 = 8086:7e40$/0x03028000 = 1b36:0006/' "$chips" >"$work/chip_rights.txt"
    grep -qx '0x03028000 = 1b36:0006' "$work/chip_rights.txt" || {
        echo "QUARTZ_IWL_LEURRE : ligne de l'AX211 introuvable dans $chips" >&2
        exit 1
    }
    chips="$work/chip_rights.txt"
fi
# QUARTZ_IGD_LEURRE=1 (scénarios `igd-leurre` et `igd-adoption` seulement) :
# le droit de la carte Intel intégrée est donné à la carte VGA de QEMU
# (1234:1111). Le gestionnaire livré la refuse quand même. Jamais dans une
# image livrée.
if [[ "${QUARTZ_IGD_LEURRE:-}" == 1 ]]; then
    sed 's/^0x02030000 = .*$/0x02030000 = 1234:1111/' "$chips" >"$work/chip_rights.igd.txt"
    grep -qx '0x02030000 = 1234:1111' "$work/chip_rights.igd.txt" || {
        echo "QUARTZ_IGD_LEURRE : ligne de la carte Intel introuvable dans $chips" >&2
        exit 1
    }
    chips="$work/chip_rights.igd.txt"
fi
drop=()
[[ -n "${QUARTZ_WIFI_FW:-}" ]] || drop+=(-e 's/, boot-entry:rtw8851b_fw\]/]/')
[[ -n "${QUARTZ_IWL_PNVM:-}" ]] || drop+=(-e 's/, boot-entry:iwl_pnvm\]/]/')
[[ -n "${QUARTZ_IWL_FW:-}" ]] || drop+=(-e 's/, boot-entry:iwl_ucode\([],]\)/\1/')
# QUARTZ_IWL_QUOTA=<quota> (scénarios `wifi-intel-quota*` et mesures seulement) : le
# quota du pilote d'Intel, à la place de celui du manifeste, pour essayer
# un manque de mémoire au départ. Jamais dans une image livrée.
if [[ -n "${QUARTZ_IWL_QUOTA:-}" ]]; then
    [[ "$QUARTZ_IWL_QUOTA" =~ ^[0-9]+K$ ]] || {
        echo "QUARTZ_IWL_QUOTA : attendu <n>K, pas « $QUARTZ_IWL_QUOTA »" >&2
        exit 1
    }
    drop+=(-e "/^\[iwl\]/,/^restart/ s/^quota = .*/quota = $QUARTZ_IWL_QUOTA/")
fi
if [[ ${#drop[@]} -gt 0 ]]; then
    sed "${drop[@]}" "$manifest" >"$work/manifeste.silex"
    manifest="$work/manifeste.silex"
fi
# Deux partitions : `esp`, noyau d'essai (appel de développement permis),
# et `esp-livre`, noyau livré de `cargo xtask dist`, où un service n'écrit
# que par sa capacité `log`. Mêmes services, même manifeste ; `init` vient
# de l'image de chaque noyau.
assemble() {
    rm -rf "$work/$1"
    cp -r "$2" "$work/$1"
    cargo run --manifest-path services/Cargo.toml --locked --release -q -p quartz-image -- \
        "$3" "$manifest" "$work/$1/silex/boot.img" \
        "quartz-ps2d=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-ps2d" \
        "quartz-fbd=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-fbd" \
        "quartz-inventory=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-inventory" \
        "quartz-devmgr=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-devmgr" \
        "quartz-xhcid=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-xhcid" \
        "quartz-nvmed=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-nvmed" \
        "quartz-netd=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-netd" \
        "quartz-gpud=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-gpud" \
        "quartz-igdd=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-igdd" \
        "quartz-wifid=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-wifid" \
        "quartz-iwld=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-iwld" \
        "quartz-diskd=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-diskd" \
        "quartz-partd=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-partd" \
        "quartz-witness=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-witness" \
        "quartz-victim=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-victim" \
        "quartz-render=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-render" \
        "data:chip_rights=$chips" \
        ${opale[@]+"${opale[@]}"} \
        ${firmware[@]+"${firmware[@]}"}
}
assemble esp target/basalte/target/run/esp target/basalte/target/quartz-out/boot.img
assemble esp-livre target/basalte/target/dist/esp target/basalte/target/dist/esp/silex/boot.img
