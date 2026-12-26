#!/usr/bin/env bash
# Les scénarios QEMU de la carte graphique (`gpu-*`), chacun avec l'image
# qu'il demande. Le clone de Basalte est déjà là (`scripts/basalte.sh`).
#
#   scripts/gpu.sh [scénario...]
#
# Sans argument, tous ceux que la machine peut jouer. `gpu-venus`,
# `gpu-bonjour`, `gpu-relance`, `gpu-rendu-mort` et `gpu-lent` demandent un QEMU avec la carte accélérée
# (`virtio-gpu-gl-pci`) et une carte de l'hôte qui sait Vulkan
# (`/dev/dri/renderD*`) : sinon ils sont sautés, et c'est dit. GPU_VENUS=1
# les exige, GPU_VENUS=0 les saute. Les scénarios `gpu-opale*` demandent
# les binaires d'Opale (QUARTZ_OPALE) et ne sont pas joués ici.
set -euo pipefail
cd "$(dirname "$0")/.."
work=target/essai-gpu
mkdir -p "$work"

plain=(gpu-2d gpu-curseur gpu-taille gpu-absente gpu-tables gpu-mort gpu-repos)
venus=(gpu-venus gpu-bonjour gpu-relance gpu-rendu-mort gpu-lent)
wanted=("$@")
if [[ ${#wanted[@]} -eq 0 ]]; then
    wanted=("${plain[@]}")
    has=0
    if qemu-system-x86_64 -device help 2>/dev/null | grep -q '"virtio-gpu-gl-pci"' &&
        compgen -G '/dev/dri/renderD*' >/dev/null; then
        has=1
    fi
    case "${GPU_VENUS:-auto}" in
    1) wanted+=("${venus[@]}") ;;
    0) echo "scénarios de la carte accélérée sautés (GPU_VENUS=0) : ${venus[*]}" ;;
    *)
        if [[ "$has" == 1 ]]; then
            wanted+=("${venus[@]}")
        else
            echo "pas de carte accélérée ici, scénarios SAUTÉS : ${venus[*]}"
        fi
        ;;
    esac
fi

# Les fonctionnalités de l'image de chaque scénario.
features() {
    case "$1" in
    gpu-2d | gpu-curseur | gpu-taille | gpu-absente | gpu-venus) ;;
    gpu-tables) echo quartz-devmgr/essai-tables ;;
    gpu-mort | gpu-relance) echo quartz-gpud/essai-mort ;;
    gpu-repos) echo quartz-gpud/essai-reveils ;;
    gpu-rendu-mort) echo quartz-render/essai-mort ;;
    gpu-bonjour) echo quartz-gpud/essai-echange ;;
    gpu-lent) echo quartz-render/essai-lent quartz-gpud/essai-lent ;;
    *)
        echo "scénario inconnu : $1" >&2
        return 1
        ;;
    esac
}

built=none
for scenario in "${wanted[@]}"; do
    asked="$(features "$scenario")"
    if [[ "$asked" != "$built" ]]; then
        # shellcheck disable=SC2086 # un argument par fonctionnalité
        if ! scripts/services.sh gpu quartz-witness/gpu $asked >"$work/construction.log" 2>&1; then
            tail -n 30 "$work/construction.log" >&2
            exit 1
        fi
        built="$asked"
    fi
    rm -rf "${work:?}/$scenario"
    if ! timeout 300 python3 scripts/essai-pilotes.py target/essai/gpu/esp \
        "$work/$scenario" "$scenario" >"$work/$scenario.log" 2>&1; then
        tail -n 40 "$work/$scenario.log" >&2
        echo "$scenario : ROUGE" >&2
        exit 1
    fi
    grep -a "^$scenario" "$work/$scenario.log" | tail -n 1
done
