#!/usr/bin/env bash
# Les scénarios QEMU de l'écran Intel (`igd-*`), chacun avec l'image qu'il
# demande. Aucun ne touche une carte Intel : QEMU n'en a pas, l'écran et la
# table d'adresses y sont feints. Le clone de Basalte est déjà là
# (`scripts/basalte.sh`).
#
#   scripts/igd.sh [scénario...]
#
# Sans argument, tous. QUARTZ_NO_KVM=1 : en émulation pure, même où KVM répond.
set -euo pipefail
cd "$(dirname "$0")/.."
work=target/essai-igd
mkdir -p "$work"
# Le plus long, `igd-projections`, a duré 78 s en émulation pure sur deux cœurs.
export QUARTZ_ESSAI_DELAI="${QUARTZ_ESSAI_DELAI:-150}"

wanted=("$@")
[[ ${#wanted[@]} -gt 0 ]] || wanted=(igd-absente igd-leurre igd-adoption igd-reprise igd-repetition igd-repetition-refus
    igd-revocation igd-revocation-refus igd-reclamation igd-emprunt igd-relance igd-insistance igd-projections igd-enlisement
    igd-tache igd-refus igd-demandes)

# L'image de chaque scénario : le leurre de la table des puces (0 ou 1), le
# manifeste, les fonctionnalités.
image() {
    local lent="igd-revocation quartz-inventory/essai-revocation quartz-devmgr/essai-revocation"
    case "$1" in
    igd-absente) echo 0 igd ;;
    igd-leurre) echo 1 igd ;;
    igd-adoption) echo 1 igd quartz-devmgr/essai-adoption quartz-igdd/essai-ecriture ;;
    igd-reprise) echo 1 igd-reprise quartz-devmgr/essai-adoption quartz-devmgr/essai-reprise quartz-igdd/essai-reprise ;;
    igd-repetition) echo 0 igd-repetition quartz-devmgr/essai-carte-feinte quartz-igdd/essai-carte-feinte ;;
    igd-repetition-refus) echo 1 igd-repetition quartz-devmgr/essai-adoption quartz-devmgr/essai-repetition quartz-igdd/essai-repetition ;;
    igd-revocation | igd-revocation-refus) echo 0 "$lent" quartz-igdd/essai-revocation ;;
    igd-reclamation) echo 0 "$lent" quartz-igdd/essai-revocation quartz-devmgr/essai-engagement quartz-igdd/essai-reclamation ;;
    igd-emprunt) echo 0 "$lent" quartz-igdd/essai-revocation quartz-devmgr/essai-engagement quartz-igdd/essai-emprunt ;;
    igd-relance) echo 0 "$lent" quartz-igdd/essai-revocation quartz-devmgr/essai-relance quartz-igdd/essai-relance ;;
    igd-enlisement) echo 0 "$lent" quartz-igdd/essai-revocation quartz-devmgr/essai-enlisement quartz-igdd/essai-enlisement ;;
    igd-tache) echo 0 "$lent" quartz-igdd/essai-revocation quartz-devmgr/essai-tache quartz-igdd/essai-tache ;;
    igd-refus) echo 0 "$lent" quartz-igdd/essai-revocation quartz-devmgr/essai-refus quartz-igdd/essai-refus ;;
    igd-demandes) echo 0 "${lent/igd-revocation/igd-demandes}" quartz-inventory/essai-demandes ;;
    igd-insistance) echo 0 "$lent" quartz-igdd/essai-revocation quartz-igdd/essai-insistance ;;
    igd-projections) echo 0 "${lent/igd-revocation/igd-projections}" quartz-igdd/essai-revocation quartz-igdd/essai-projections ;;
    *)
        echo "scénario inconnu : $1" >&2
        return 1
        ;;
    esac
}

built=none
for scenario in "${wanted[@]}"; do
    begun=$SECONDS
    asked="$(image "$scenario")"
    read -r decoy manifest features <<<"$asked"
    if [[ "$asked" != "$built" ]]; then
        # shellcheck disable=SC2086 # un argument par fonctionnalité
        if ! QUARTZ_IGD_LEURRE="${decoy#0}" scripts/services.sh "$manifest" $features \
            >"$work/construction.log" 2>&1; then
            tail -n 30 "$work/construction.log" >&2
            exit 1
        fi
        built="$asked"
    fi
    rm -rf "${work:?}/$scenario"
    if ! timeout 300 python3 -I scripts/essai-pilotes.py "target/essai/$manifest/esp" \
        "$work/$scenario" "$scenario" >"$work/$scenario.log" 2>&1; then
        # De quoi comprendre sans la machine : QEMU, KVM, journal, trace (`Machine.explain`).
        tail -n 120 "$work/$scenario.log" >&2
        echo "$scenario : ROUGE" >&2
        exit 1
    fi
    grep -a "^$scenario" "$work/$scenario.log" | tail -n 1
    grep -a "^échéances fines" "$work/$scenario.log" | tail -n 1
    echo "$scenario : $((SECONDS - begun)) s"
done
