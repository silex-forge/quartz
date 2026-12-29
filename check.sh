#!/usr/bin/env bash
# Porte de qualité de Quartz : versions et documents, format, lints, tests,
# documentation, construction sans `std`, aucune dépendance tierce, aucun
# code C, rien de personnel, fuzzing court, mutants, Miri.
#
# Usage : ./check.sh                 (tout)
#         ./check.sh --no-miri       (sans Miri)
#         ./check.sh --miri-only     (Miri seul)
#         ./check.sh --mutants-only  (mutants seuls)
#         ./check.sh --gpu-only      (scénarios QEMU de la carte graphique seuls)
#         ./check.sh --igd-only      (services, leurs marques d'essai, scénarios QEMU de
#                                     l'écran Intel seuls)
#
# MUTANTS=0 : saute les mutants (pour itérer vite ; l'intégration continue
# les joue dans un travail à part).

# GPU=0 : saute les scénarios de la carte graphique (`scripts/gpu.sh`) ;
# ils demandent le clone de Basalte et QEMU, et sont sautés sans eux ;
# REQUIRE_GPU=1 : échec s'ils manquent. GPU_VENUS : voir scripts/gpu.sh.
# IGD=0, REQUIRE_IGD=1 : de même pour l'écran Intel (`scripts/igd.sh`) ;
# REQUIRE_IGD=1 exige aussi les services.
# REQUIRE_MIRI=1 : échec si la chaîne de Miri manque (au lieu de sauter).
# MIRI_SHARD=k/n : Miri sur la tranche k de n seulement (scripts/miri-tranches.txt).
# MUTANTS_SHARD=k/n : les mutants de la tranche k de n seulement (scripts/mutants-tranches.txt).
# FUZZ_CASES : cas par campagne du fuzzing court (200 000 par défaut, 0 pour
# sauter) ; les tests ordinaires en jouent déjà 20 000, Miri 20.
# CARGO_BUILD_JOBS : tâches de compilation (2 par défaut).
#
# Sur une machine partagée, lancer dans un cgroup à mémoire plafonnée : rien
# ici n'alloue selon une donnée hostile, un plafond atteint est un défaut.
set -euo pipefail
cd "$(dirname "$0")"

# Chaîne nocturne figée qui porte Miri (la chaîne stable vient de
# `rust-toolchain.toml`).
MIRI_TOOLCHAIN="${MIRI_TOOLCHAIN:-nightly-2026-12-06}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export CARGO_INCREMENTAL=0
FUZZ_CASES="${FUZZ_CASES:-200000}"
# Bibliothèques de logique : `no_std`, construites pour la cible nue.
LIBRARIES=(quartz-ps2 quartz-pci quartz-virtio quartz-fb quartz-virtio-blk quartz-hid quartz-virtio-input quartz-virtio-net quartz-virtio-gpu quartz-wire quartz-usb quartz-xhci quartz-80211 quartz-rtw89 quartz-iwlwifi quartz-igd)

mode="${1:-all}"
case "$mode" in
    all | --no-miri | --miri-only | --mutants-only | --gpu-only | --igd-only) ;;
    *)
        echo "usage : ./check.sh [--no-miri | --miri-only | --mutants-only | --gpu-only | --igd-only]" >&2
        exit 2
        ;;
esac

step() { printf '\n== %s\n' "$*"; }
fail() {
    echo "porte : $*" >&2
    exit 1
}

# La version est la même partout où elle est écrite.
versions() {
    local version changelog readme
    version="$(tr -d '[:space:]' <VERSION)"
    [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "VERSION illisible : $version"
    grep -qx "version = \"$version\"" Cargo.toml || fail "Cargo.toml n'est pas en $version"
    changelog="$(grep -m1 '^## ' CHANGELOG.md)"
    [[ "$changelog" == "## $version — "????-??-??" · « "*" »" ]] ||
        fail "tête de CHANGELOG.md : « $changelog », attendu « ## $version — AAAA-MM-JJ · « titre » »"
    readme="$(grep -m1 '^\*\*État : ' README.md)"
    [[ "$readme" == "**État : $version — "* ]] || fail "README.md n'annonce pas $version : $readme"
    # Chaque crate hérite la version de l'espace de travail.
    local manifest
    for manifest in crates/*/Cargo.toml; do
        grep -qx 'version.workspace = true' "$manifest" || fail "$manifest n'hérite pas la version"
        grep -qx 'workspace = true' "$manifest" || fail "$manifest n'hérite pas les lints"
    done
    grep -qx "version = \"$version\"" services/Cargo.toml || fail "services/Cargo.toml n'est pas en $version"
    # Chaque page du manuel porte la version.
    local page
    for page in docs/manual/*.html; do
        grep -q "<span class=\"version\">$version</span>" "$page" || fail "$page n'est pas en $version"
    done
    # Chaque lien relatif des documents mène à un fichier.
    python3 -I scripts/liens.py
    # Les tranches de Miri : une seule table pour check.sh et la CI.
    python3 -I scripts/miri-tranches.py essais
    python3 -I scripts/miri-tranches.py verifie
    # Les tranches des mutants : de même.
    python3 -I scripts/mutants.py tranches essais
    python3 -I scripts/mutants.py tranches verifie
    # Le contrôle des fenêtres du registre, sur des suites raccourcies.
    python3 -I scripts/essai-pilotes.py essais
    echo "version $version partout (manifestes, journal, README, manuel) ; liens des documents résolus"
}

# Aucune dépendance tierce : toute crate de Cargo.lock est locale.
no_third_party() {
    local packages sourced
    packages="$(grep -c '^\[\[package\]\]' Cargo.lock)"
    sourced="$(grep -c '^source = ' Cargo.lock || true)"
    [[ "$packages" -ge 1 ]] || fail "Cargo.lock sans crate"
    [[ "$sourced" -eq 0 ]] || fail "Cargo.lock : $sourced crate(s) non locale(s)"
    echo "aucune dépendance tierce : $packages crates, toutes locales"
}

# Dépendances git : `dependances.toml` dit exactement ce que les
# `Cargo.toml`, `Cargo.lock` et `*.rev` épinglent (SHA complets, licences),
# relu par l'outil de Grès, construit à la révision ci-dessous dans
# target/outils (une fois ; la CI le construit à chaque passe).
GRES_OUTIL_REV=b50220c4b9cc7c213e6d5a06946e8f7fd68ab227
dependencies() {
    local tool=target/outils/bin/gres-dependances
    if [[ ! -x "$tool" || "$(cat target/outils/rev 2>/dev/null)" != "$GRES_OUTIL_REV" ]]; then
        cargo install --quiet --locked --git https://github.com/silex-forge/gres \
            --rev "$GRES_OUTIL_REV" gres-dependances --root target/outils
        echo "$GRES_OUTIL_REV" > target/outils/rev
    fi
    "$tool" verifier --depot .
}

# Rien de personnel dans les fichiers du dépôt (suivis, ou à suivre) : ni
# chemin de machine, ni adresse électronique.
nothing_personal() {
    local found
    found="$(git ls-files -z --cached --others --exclude-standard | xargs -0 grep -nIE '/home/[a-z]|/Users/[A-Za-z]|[A-Za-z0-9._-]+@[A-Za-z0-9-]+\.[a-z]{2,}' -- |
        grep -vE 'actions/[a-z-]+@v[0-9]' | head -n 20 || true)"
    [[ -z "$found" ]] || fail "chemin de machine ou adresse dans un fichier suivi :
$found"
    echo "ni chemin de machine ni adresse dans les fichiers du dépôt"
}

# Services (espace de travail à part, lié au Basalte de `basalte.rev`) :
# format et lints, si le clone est là (`scripts/basalte.sh`).
services() {
    step "services (format, clippy, manifestes)"
    if [[ ! -d target/basalte/.git ]]; then
        [[ "${REQUIRE_IGD:-0}" == 1 ]] && fail "clone de Basalte absent (scripts/basalte.sh)"
        echo "clone de Basalte absent : étape sautée (scripts/basalte.sh d'abord)"
        return
    fi
    [[ "$(git -C target/basalte rev-parse HEAD)" == "$(tr -d '[:space:]' <basalte.rev)" ]] ||
        fail "target/basalte n'est pas à la révision de basalte.rev"
    cargo fmt --manifest-path services/Cargo.toml --all --check
    CARGO_TARGET_DIR="$PWD/target/services" cargo clippy --manifest-path services/Cargo.toml \
        --locked -p quartz-image -- -D warnings
    # Les manifestes du dépôt relus comme `init` les lira (droits, entrées).
    CARGO_TARGET_DIR="$PWD/target/services" cargo test --manifest-path services/Cargo.toml \
        --locked -p quartz-image
    local features combinations=("" quartz-ps2d/essai-mort quartz-xhcid/essai-mort \
        quartz-nvmed/essai-mort quartz-nvmed/ecriture quartz-witness/ecriture \
        quartz-witness/partition quartz-witness/reseau quartz-witness/gpu quartz-gpud/essai-mort \
        "quartz-witness/gpu quartz-gpud/essai-reveils" \
        "quartz-witness/reseau quartz-netd/essai-mort" \
        quartz-netd/essai-refus quartz-igdd/essai-adresses \
        "quartz-nvmed/ecriture quartz-nvmed/essai-lent" quartz-nvmed/essai-muet \
        "quartz-devmgr/essai-muet quartz-witness/sans-gestionnaire" \
        "quartz-devmgr/essai-adoption quartz-igdd/essai-ecriture" \
        "quartz-devmgr/essai-adoption quartz-devmgr/essai-reprise quartz-igdd/essai-reprise" \
        "quartz-devmgr/essai-reprise quartz-igdd/essai-reprise" \
        "quartz-devmgr/essai-repetition quartz-igdd/essai-repetition" \
        "quartz-devmgr/essai-adoption quartz-devmgr/essai-repetition quartz-igdd/essai-repetition" \
        "quartz-devmgr/essai-carte-feinte quartz-igdd/essai-carte-feinte" \
        "quartz-devmgr/essai-revocation quartz-igdd/essai-revocation quartz-inventory/essai-revocation" \
        "quartz-devmgr/essai-engagement quartz-igdd/essai-reclamation quartz-inventory/essai-revocation" \
        "quartz-devmgr/essai-engagement quartz-igdd/essai-emprunt quartz-inventory/essai-revocation" \
        "quartz-devmgr/essai-relance quartz-igdd/essai-relance quartz-inventory/essai-revocation" \
        "quartz-devmgr/essai-revocation quartz-igdd/essai-insistance quartz-inventory/essai-revocation" \
        "quartz-devmgr/essai-revocation quartz-igdd/essai-projections quartz-inventory/essai-revocation" \
        "quartz-devmgr/essai-enlisement quartz-igdd/essai-enlisement quartz-inventory/essai-revocation" \
        "quartz-devmgr/essai-revocation quartz-inventory/essai-demandes" \
        "quartz-devmgr/essai-tache quartz-igdd/essai-tache quartz-inventory/essai-revocation" \
        "quartz-devmgr/essai-refus quartz-igdd/essai-refus quartz-inventory/essai-revocation" \
        "quartz-devmgr/essai-reprise quartz-igdd/essai-bascule" \
        "quartz-devmgr/essai-mort quartz-witness/sans-gestionnaire" \
        "quartz-devmgr/essai-tables quartz-witness/gpu" \
        "quartz-witness/gpu quartz-render/essai-mort" \
        "quartz-witness/gpu quartz-render/essai-reprise quartz-gpud/essai-sans-reprise" \
        "quartz-witness/gpu quartz-render/essai-temoin quartz-gpud/essai-temoin" \
        "quartz-witness/gpu quartz-gpud/essai-lent quartz-render/essai-lent" \
        quartz-gpud/essai-sans-barriere quartz-gpud/essai-echange)
    for features in "${combinations[@]}"; do
        CARGO_TARGET_DIR="$PWD/target/services" cargo clippy --manifest-path services/Cargo.toml \
            --locked -p quartz-rt -p quartz-ps2d -p quartz-fbd -p quartz-inventory \
            -p quartz-devmgr -p quartz-xhcid -p quartz-nvmed -p quartz-netd -p quartz-gpud -p quartz-igdd -p quartz-diskd -p quartz-partd -p quartz-witness -p quartz-victim -p quartz-render -p quartz-wifid -p quartz-iwld \
            --target x86_64-unknown-none --features "$features" -- -D warnings
    done
    # Chaque fonctionnalité d'essai, seule, et chaque programme d'essai : tous les
    # services qui la lient en portent la marque, et la construction livrée les
    # refuserait. Jugé sur les programmes, pas sur les sources.
    local name feature packages combined=0 begun=$SECONDS
    python3 -I scripts/marques-essai.py constructions >target/services/constructions.txt
    while read -r name feature features packages; do
        [[ "$features" == - ]] && features=""
        # shellcheck disable=SC2086 # les paquets sont des mots séparés
        CARGO_TARGET_DIR="$PWD/target/services" cargo build -q --manifest-path services/Cargo.toml \
            --locked --release --target x86_64-unknown-none -p ${packages// / -p } \
            --features "$features" --message-format=json >target/services/construite.json </dev/null
        # shellcheck disable=SC2086
        python3 -I scripts/marques-essai.py construite "$name" "$feature" $packages \
            <target/services/construite.json || fail "$name/$feature : marque absente d'un programme"
    done <target/services/constructions.txt
    # Demandées ensemble, comme les scénarios les demandent : chaque programme porte la
    # marque de tout ce que cargo active pour lui.
    for features in "${combinations[@]}"; do
        [[ "$features" == *" "* ]] || continue
        CARGO_TARGET_DIR="$PWD/target/services" cargo build -q --manifest-path services/Cargo.toml \
            --locked --release --target x86_64-unknown-none --workspace --exclude quartz-image \
            --features "$features" --message-format=json >target/services/construite.json
        # shellcheck disable=SC2086 # un argument par fonctionnalité
        python3 -I scripts/marques-essai.py binaire $features <target/services/construite.json ||
            fail "« $features » : marque absente d'un programme"
        combined=$((combined + 1))
    done
    echo "marques : $(wc -l <target/services/constructions.txt) constructions et $combined combinaisons jugées, $((SECONDS - begun)) s"
    # La construction livrée : ni fonctionnalité d'essai (dont celle qui écrit
    # les bases physiques au journal, `essai-adresses`), ni marque.
    CARGO_TARGET_DIR="$PWD/target/services" cargo build --manifest-path services/Cargo.toml \
        --locked --release --target x86_64-unknown-none --workspace --exclude quartz-image \
        --exclude quartz-witness --exclude quartz-victim --exclude quartz-render \
        --message-format=json >target/services/livree.json
    python3 -I scripts/marques-essai.py livree <target/services/livree.json
}

# Les scénarios de la carte graphique, sous QEMU.
gpu() {
    if [[ "${GPU:-1}" == 0 ]]; then
        [[ "${REQUIRE_GPU:-0}" == 1 ]] && fail "GPU=0 et REQUIRE_GPU=1 se contredisent"
        step "scénarios de la carte graphique : sautés (GPU=0)"
        return
    fi
    step "scénarios de la carte graphique (scripts/gpu.sh)"
    if [[ ! -f target/basalte/target/quartz-out/rev ]] || ! command -v qemu-system-x86_64 >/dev/null; then
        [[ "${REQUIRE_GPU:-0}" == 1 ]] && fail "Basalte (scripts/basalte.sh) ou QEMU absent"
        echo "Basalte (scripts/basalte.sh) ou QEMU absent : étape sautée (REQUIRE_GPU=1 pour l'exiger)"
        return
    fi
    scripts/gpu.sh
}

# Les scénarios QEMU de l'écran Intel.
igd() {
    if [[ "${IGD:-1}" == 0 ]]; then
        [[ "${REQUIRE_IGD:-0}" == 1 ]] && fail "IGD=0 et REQUIRE_IGD=1 se contredisent"
        step "scénarios de l'écran Intel : sautés (IGD=0)"
        return
    fi
    step "scénarios de l'écran Intel (scripts/igd.sh)"
    if [[ ! -f target/basalte/target/quartz-out/rev ]] || ! command -v qemu-system-x86_64 >/dev/null; then
        [[ "${REQUIRE_IGD:-0}" == 1 ]] && fail "Basalte (scripts/basalte.sh) ou QEMU absent"
        echo "Basalte (scripts/basalte.sh) ou QEMU absent : étape sautée (REQUIRE_IGD=1 pour l'exiger)"
        return
    fi
    scripts/igd.sh
}

miri() {
    step "Miri ($MIRI_TOOLCHAIN)"
    if ! cargo "+$MIRI_TOOLCHAIN" miri --version >/dev/null 2>&1; then
        [[ "${REQUIRE_MIRI:-0}" == 1 ]] && fail "chaîne de Miri absente ($MIRI_TOOLCHAIN)"
        echo "Miri absent ($MIRI_TOOLCHAIN) : étape sautée (REQUIRE_MIRI=1 pour l'exiger)"
        return
    fi
    # MIRI_SHARD=k/n : la tranche k de la table scripts/miri-tranches.txt
    # (découpée par durée mesurée, la même que joue la CI), qui doit
    # compter n tranches ; la tranche échoue au-delà de son plafond, celui
    # de la CI quand CI est posée (GitHub la pose), le local sinon.
    # Sans tranche, tout l'espace de travail, sans plafond.
    local started=$SECONDS
    if [[ -z "${MIRI_SHARD:-}" ]]; then
        cargo "+$MIRI_TOOLCHAIN" miri test --workspace --locked
        echo "Miri : $((SECONDS - started)) s"
        return
    fi
    local shard="${MIRI_SHARD%/*}" shards="${MIRI_SHARD#*/}" ceiling call
    [[ "$shard" =~ ^[0-9]+$ && "$shards" =~ ^[0-9]+$ ]] && ((shard >= 1 && shard <= shards)) ||
        fail "MIRI_SHARD attendu sous la forme k/n, 1 <= k <= n : « $MIRI_SHARD »"
    python3 -I scripts/miri-tranches.py verifie >/dev/null || fail "table des tranches de Miri refusée"
    [[ "$(python3 -I scripts/miri-tranches.py nombre)" == "$shards" ]] ||
        fail "MIRI_SHARD=$MIRI_SHARD : la table compte $(python3 -I scripts/miri-tranches.py nombre) tranches"
    ceiling="$(python3 -I scripts/miri-tranches.py plafond "$shard")"
    local calls
    mapfile -t calls < <(python3 -I scripts/miri-tranches.py commandes "$shard")
    for call in "${calls[@]}"; do
        echo "tranche $MIRI_SHARD : $call"
        # shellcheck disable=SC2086 # les mots de la table, un argument chacun
        cargo "+$MIRI_TOOLCHAIN" miri test $call --locked
    done
    local spent=$((SECONDS - started))
    local where=local
    [[ -n "${CI:-}" ]] && where="celui de la CI"
    echo "Miri : $spent s (plafond de la tranche : $ceiling s, $where)"
    # Le voir venir : au-delà de 80 % du plafond, il est temps de redécouper.
    if ((spent * 100 > ceiling * 80)); then
        echo "AVERTISSEMENT : tranche $MIRI_SHARD à $((spent * 100 / ceiling)) % de son plafond ($spent s sur $ceiling s) : redécouper scripts/miri-tranches.txt"
    fi
    python3 -I scripts/miri-tranches.py juge "$shard" "$spent" || fail "tranche $MIRI_SHARD au-delà de son plafond"
}

# Mutants écrits à la main, joués sur une copie des sources : chacun doit
# faire échouer les tests de sa crate.
mutants() {
    if [[ "${MUTANTS:-1}" == 0 ]]; then
        step "mutants : sautés (MUTANTS=0)"
        return
    fi
    # MUTANTS_SHARD=k/n : la tranche k de la table scripts/mutants-tranches.txt
    # (découpée par durée mesurée, la même que joue la CI), qui doit
    # compter n tranches ; la tranche échoue au-delà de son plafond, celui
    # de la CI quand CI est posée, le local sinon. Sans tranche, toute la
    # liste, sans plafond.
    python3 -I scripts/mutants.py tranches verifie >/dev/null || fail "table des tranches des mutants refusée"
    if [[ -z "${MUTANTS_SHARD:-}" ]]; then
        step "mutants (scripts/mutants.py)"
        python3 -I scripts/mutants.py
        return
    fi
    local shard="${MUTANTS_SHARD%/*}" shards="${MUTANTS_SHARD#*/}" ceiling started=$SECONDS
    [[ "$shard" =~ ^[0-9]+$ && "$shards" =~ ^[0-9]+$ ]] && ((shard >= 1 && shard <= shards)) ||
        fail "MUTANTS_SHARD attendu sous la forme k/n, 1 <= k <= n : « $MUTANTS_SHARD »"
    [[ "$(python3 -I scripts/mutants.py tranches nombre)" == "$shards" ]] ||
        fail "MUTANTS_SHARD=$MUTANTS_SHARD : la table compte $(python3 -I scripts/mutants.py tranches nombre) tranches"
    ceiling="$(python3 -I scripts/mutants.py tranches plafond "$shard")"
    step "mutants, tranche $MUTANTS_SHARD (scripts/mutants.py --tranche $shard)"
    python3 -I scripts/mutants.py --tranche "$shard"
    local spent=$((SECONDS - started))
    local where=local
    [[ -n "${CI:-}" ]] && where="celui de la CI"
    echo "mutants : $spent s (plafond de la tranche : $ceiling s, $where)"
    if ((spent * 100 > ceiling * 80)); then
        echo "AVERTISSEMENT : tranche $MUTANTS_SHARD à $((spent * 100 / ceiling)) % de son plafond ($spent s sur $ceiling s) : redécouper scripts/mutants-tranches.txt"
    fi
    python3 -I scripts/mutants.py tranches juge "$shard" "$spent" || fail "tranche $MUTANTS_SHARD au-delà de son plafond"
}

if [[ "$mode" == --mutants-only ]]; then
    mutants
    printf '\nporte : verte (%s)\n' "$mode"
    exit 0
fi

if [[ "$mode" == --gpu-only ]]; then
    gpu
    printf '\nporte : verte (%s)\n' "$mode"
    exit 0
fi

if [[ "$mode" == --igd-only ]]; then
    services
    igd
    printf '\nporte : verte (%s)\n' "$mode"
    exit 0
fi

if [[ "$mode" != --miri-only ]]; then
    step "versions et documents"
    versions

    step "format"
    cargo fmt --all --check

    step "clippy (-D warnings)"
    cargo clippy --workspace --all-targets --locked -- -D warnings

    step "tests"
    cargo test --workspace --locked

    step "marques des constructions d'essai (scripts/marques-essai.py)"
    python3 -I scripts/marques-essai.py essai
    python3 -I scripts/marques-essai.py

    services
    gpu
    igd

    step "documentation (-D warnings)"
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked

    step "construction sans std (x86_64-unknown-none)"
    for library in "${LIBRARIES[@]}"; do
        grep -qx '#!\[no_std\]' "crates/$library/src/lib.rs" || fail "$library n'est pas no_std"
        grep -qx '#!\[forbid(unsafe_code)\]' "crates/$library/src/lib.rs" ||
            fail "$library ne verrouille pas unsafe_code"
        cargo build -p "$library" --target x86_64-unknown-none --locked
    done

    step "dépendances git (gres-dependances verifier)"
    dependencies

    step "aucune dépendance tierce"
    no_third_party

    # Aucun code C (décision du 2026-12-11) : voir l'en-tête du script pour
    # la politique et pour ce que le contrôle ne voit pas.
    step "aucun code C (scripts/aucun-c.py)"
    python3 -I scripts/aucun-c.py
    step "lignes du journal d'iwl (scripts/lignes-iwl.py)"
    python3 -I scripts/lignes-iwl.py

    step "journal des pilotes Wi-Fi sans nom ni adresse (scripts/lignes-wifi.py)"
    python3 -I scripts/lignes-wifi.py

    step "rien de personnel"
    nothing_personal

    if [[ "$FUZZ_CASES" != 0 ]]; then
        step "fuzzing court ($FUZZ_CASES cas par campagne)"
        QUARTZ_FUZZ_CASES="$FUZZ_CASES" cargo test --workspace --locked --release -- fuzz_
    fi

    mutants
fi

if [[ "$mode" != --no-miri ]]; then
    miri
fi

printf '\nporte : verte (%s)\n' "$mode"
