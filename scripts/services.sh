#!/usr/bin/env bash
# Construit les services de Quartz contre le Basalte épinglé et assemble
# une partition de démarrage par manifeste de `services/manifests/`.
#
# Usage : scripts/services.sh <manifeste sans extension> [fonctionnalité…]
#   scripts/services.sh pilotes
#   scripts/services.sh pilotes quartz-ps2d/essai-mort
#   scripts/services.sh pilotes quartz-xhcid/essai-mort
# Une fonctionnalité se nomme avec son paquet. Résultat :
# target/essai/<manifeste>/esp (chargeur, noyau, image).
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

# Les services : exécutables indépendants de la position, chaque segment
# au début d'une page, comme Basalte construit les siens.
sep=$'\x1f'
CARGO_ENCODED_RUSTFLAGS="-C${sep}relocation-model=pie${sep}-C${sep}link-arg=-zseparate-loadable-segments" \
    cargo build --manifest-path services/Cargo.toml --locked --release \
    --target x86_64-unknown-none -p quartz-ps2d -p quartz-fbd -p quartz-inventory -p quartz-xhcid -p quartz-witness \
    ${features:+--features "$features"}

work="target/essai/$name"
rm -rf "$work/esp"
mkdir -p "$work"
cp -r target/basalte/target/run/esp "$work/esp"
cargo run --manifest-path services/Cargo.toml --locked --release -q -p quartz-image -- \
    target/basalte/target/quartz-out/boot.img "$manifest" "$work/esp/silex/boot.img" \
    "quartz-ps2d=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-ps2d" \
    "quartz-fbd=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-fbd" \
    "quartz-inventory=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-inventory" \
    "quartz-xhcid=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-xhcid" \
    "quartz-witness=$CARGO_TARGET_DIR/x86_64-unknown-none/release/quartz-witness"
