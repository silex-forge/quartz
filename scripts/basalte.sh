#!/usr/bin/env bash
# Pose dans target/basalte le dépôt de Basalte à la révision de
# `basalte.rev`, et y construit ce que les services de Quartz en prennent :
# le chargeur, le noyau et l'image de démarrage d'où vient `init`, puis la
# partition du noyau livré (`cargo xtask dist`).
#
# Source du clone : QUARTZ_BASALTE_SOURCE, sinon le dépôt frère
# `../basalte`, sinon le dépôt public. Le dépôt source n'est jamais
# modifié. Le chargeur (Galet) vient de BASALTE_GALET_SOURCE, sinon du
# dépôt frère `../galet`, sinon du dépôt public.
#
# Commande lourde : sur une machine partagée, à lancer sous un plafond de
# mémoire.
set -euo pipefail
cd "$(dirname "$0")/.."
root="$PWD"

rev="$(tr -d '[:space:]' <basalte.rev)"
[[ "$rev" =~ ^[0-9a-f]{40}$ ]] || {
    echo "basalte.rev : 40 chiffres hexadécimaux attendus" >&2
    exit 1
}
source="${QUARTZ_BASALTE_SOURCE:-}"
if [[ -z "$source" ]]; then
    if [[ -d ../basalte/.git ]]; then
        source="$root/../basalte"
    else
        source="https://github.com/silex-forge/basalte.git"
    fi
fi
clone=target/basalte
if [[ ! -d "$clone/.git" ]]; then
    mkdir -p target
    git clone -q "$source" "$clone"
fi
if [[ "$(git -C "$clone" rev-parse HEAD)" != "$rev" ]]; then
    git -C "$clone" fetch -q "$source"
    git -C "$clone" checkout -q --detach "$rev"
fi

out="$clone/target/quartz-out"
if [[ -f "$out/rev" && "$(cat "$out/rev")" == "$rev" ]]; then
    echo "Basalte $rev : déjà construit"
    exit 0
fi
if [[ -z "${BASALTE_GALET_SOURCE:-}" && -d ../galet/.git ]]; then
    export BASALTE_GALET_SOURCE="$root/../galet"
fi
(
    cd "$clone"
    cargo xtask build
    cargo xtask kernel target/quartz-out
    # Le noyau livré (sans appel de développement), pour le scénario
    # `livre` : target/dist/esp.
    cargo xtask dist
)
echo "$rev" >"$out/rev"
echo "Basalte $rev : chargeur, noyau et image construits"
