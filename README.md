# Quartz

Les **pilotes en espace utilisateur** de [Silex](https://github.com/silex-forge),
un système d'exploitation écrit en Rust autour du micro-noyau à capacités
Basalte (x86_64, UEFI). Chaque pilote vit **hors du noyau**, dans son propre
processus confiné, avec les seuls droits de son périphérique.

**État : 0.10.0 — un premier pilote tourne : le service PS/2 (clavier et souris) sur Basalte, sous QEMU.** Les
autres jalons (Q.1, Q.2, Q.5 à Q.7) sont de la logique testée sur l'hôte,
sans processus encore.

## À lire avant tout : ce qui existe, ce qui n'existe pas

Ce qui existe, testé sur l'hôte (tests, campagnes de fuzzing maison,
mutants, Miri) :

| Crate | Contenu |
|---|---|
| `quartz-ps2` | Décodeur du clavier PS/2 en jeu de codes 2 (touches étendues, Pause, Impr. écran, répétition, modificateurs, verrous, réponses du clavier) et des paquets de la souris (3 octets, 4 octets avec molette, 5 boutons), durci contre un flux hostile ; tables confirmées, entrée par entrée, par une capture de l'i8042 de QEMU (107 touches et combinaisons) |
| `quartz-pci` | Analyse de l'espace de configuration d'une fonction PCI : en-tête (point final, pont), BAR et leur taille (ports, mémoire 32 et 64 bits), chaîne des capacités, MSI, MSI-X vérifiée contre les BAR, adresses ECAM ; tout est borné, une fonction qui ment est refusée |
| `quartz-virtio` | File virtio partagée (split virtqueue), côté pilote : descripteurs, chaînes, index, événements (`EVENT_IDX`), sans aucune allocation ; liste libre et chaînes tenues en privé ; au premier mensonge du périphérique (index, identifiant, longueur) la file est cassée et refuse tout ; négociation des fonctionnalités : `VERSION_1` exigée, descripteurs indirects et file compacte jamais acceptés ; transport sur PCI (interface moderne) : structures du périphérique trouvées et vérifiées dans les BAR, initialisation dans l'ordre de la norme, remise à zéro bornée, files posées et relues, vecteurs MSI-X, génération de la configuration |
| `quartz-fb` | Tampon d'écran : géométrie reçue traitée comme hostile (dimensions, pas, taille, formats BGRX, RGBX et masques), zones abîmées rognées à l'écran et bornées à 16 rectangles, présentation de l'image du compositeur sans jamais sortir de la partie visible, curseur logiciel avec sauvegarde du fond ; aucune allocation |
| `quartz-virtio-blk` | Disque virtio : configuration vérifiée (capacité, taille de bloc), requêtes de lecture, d'écriture et de vidage refusées ici si elles sortent de la capacité, regroupées (une seule notification par lot), résultat accepté seulement avec la longueur exacte et un octet d'état connu, effacé avant la soumission ; disque cassé au premier mensonge ; aucune allocation |
| `quartz-virtio-input` | Entrée virtio : file des événements (tampons de 8 octets offerts, repris avec la longueur exacte, rendus), décodage des codes de Linux en touches (usages USB HID, les mêmes que `quartz-ps2`), boutons, mouvements relatifs cumulés par paquet, position absolue ramenée à 0..65 535 ; débordement annoncé = tout est relâché ; aucune allocation |
| `quartz-hid` | Vocabulaire commun des pilotes d'entrée : `Key` (usage USB HID) et `Transition` |
| `quartz-essai` | Banc d'essai : générateur déterministe, campagnes de fuzzing aléatoires et campagnes guidées par des marques déclarées (dépendance de développement seulement) |
| `quartz-banc` | Ce que les tests de plusieurs crates partagent : fonction PCI simulée, file virtio simulée (honnête ou adversaire), constantes et dispositions tirées des en-têtes publiés de Linux (dépendance de développement seulement) |

Ce qui tourne sur Basalte, prouvé par un scénario QEMU :

| Service | Contenu | Preuve |
|---|---|---|
| `quartz-ps2d` (`services/ps2`) | Pilote du contrôleur i8042 : reçoit du manifeste les ports `0x60` et `0x64` et les lignes 1 et 12, met le contrôleur en service (`quartz_ps2::controller`), attend les deux interruptions, décode clavier et souris (`quartz_ps2::driver`) | `scripts/essai-ps2.py` : quatre touches (dont une tenue et une à préfixe `E0`), un mouvement, un bouton et la molette injectés par le moniteur de QEMU sont rendus tels quels |

Ses limites : les événements n'ont **pas encore de consommateur** —
l'interface avec le compositeur n'est pas arrêtée ; hors de la
fonctionnalité `trace` des scénarios, ils sont décodés puis jetés. Rien
n'est prouvé sur un contrôleur réel. Voir « Services » plus bas.

Ce qui **n'existe pas** :

- aucun autre processus pilote : rien ici n'a touché un bus PCI ni un
  périphérique virtio, même sous QEMU, et l'écran n'a pas encore son
  service ;
- les descripteurs indirects et la file compacte de virtio (refusés à la
  négociation, par décision) ; les capacités PCI étendues et le parcours des bus ; le processus pilote du tampon
  d'écran, le pilote du contrôleur i8042, l'énumération PCI, les pilotes
  de bloc, d'entrée et d'affichage (jalons Q.2 à Q.8) ; NVMe, AHCI, USB HID (plus tard) ;
- ce que Basalte doit encore offrir pour qu'un pilote vive hors du noyau :
  voir [les exigences pour Basalte](docs/design/exigences-basalte.md) ;
- aucune mesure : les seuils du placement des pilotes (K-A1 à K-A6) ne se
  mesurent qu'avec de vrais pilotes.

## Principes

- **Un périphérique est hostile.** Tout ce qu'il écrit est copié, vérifié,
  puis seulement utilisé ; rien de ce qu'il écrit ne pilote une allocation
  ni un indice non vérifié. Les crates de logique n'allouent pas du tout.
- **Logique pure, entrées-sorties derrière un trait étroit.** Chaque crate de
  logique est `no_std`, sans `alloc`, sans `unsafe` (`#![forbid(unsafe_code)]`)
  et sans entrée-sortie : elle se teste sur l'hôte. Le processus pilote
  réalisera le trait avec les capacités de Basalte.
- **Un processus par pilote**, avec les seuls droits de son périphérique
  ([conception](docs/design/conception.md)).
- **Aucune dépendance tierce**, ni à l'exécution, ni en développement, et
  aucun code C.

## Porte de qualité

```sh
./check.sh                # tout
./check.sh --no-miri      # sans Miri
./check.sh --miri-only    # Miri seul
./check.sh --mutants-only # mutants seuls
MUTANTS=0 ./check.sh --no-miri   # pour itérer vite
```

Étapes : version identique partout (manifestes, journal, README, manuel) et
liens des documents, `cargo fmt`,
`clippy -D warnings` (lints de `Cargo.toml` : ni panique, ni indexation non
vérifiée, ni arithmétique qui déborde dans les bibliothèques), tests,
documentation, construction des bibliothèques pour `x86_64-unknown-none`,
aucune dépendance tierce, aucun code C, rien de personnel dans les fichiers
suivis, fuzzing court, mutants, Miri (chaîne nocturne figée). L'intégration
continue joue les mêmes étapes, en trois travaux.

Le fuzzing est fait maison (`quartz-essai`) : un générateur déterministe,
20 000 cas par campagne dans les tests, 200 000 dans la porte, 20 sous
Miri. Une graine
fautive est imprimée ; `QUARTZ_FUZZ_SEED=0x… cargo test` la rejoue,
`QUARTZ_FUZZ_CASES=10000000` allonge une campagne.

Les campagnes **guidées** (`quartz_essai::guided`) gardent un corpus : le
corps du test déclare des marques (un état, une sorte de sortie, une
profondeur), une entrée qui atteint une marque nouvelle entre au corpus et
les suivantes en sont des mutations. La suite de huit octets de la touche
Pause, hors de portée du hasard, est atteinte ainsi. Une entrée fautive est
imprimée ; `QUARTZ_FUZZ_INPUT=…` la rejoue. **Limite** : les marques sont
déclarées à la main, ce n'est pas la couverture du code mesurée par le
compilateur. Celle-ci demanderait un support d'exécution en C
(`compiler-rt` pour `-C instrument-coverage`) ou des symboles exportés par
du code `unsafe` (rappels de `sancov`) : refusé ici.

### Mutants

`scripts/mutants.py` tient une liste de défauts écrits à la main (une borne
retirée, un refus neutralisé, une ligne de table faussée : 132 à cette
version). Chacun est joué sur une copie des sources dans `target/mutants/`,
avec un plafond d'espace d'adressage et un délai ; les tests de sa crate
doivent échouer. La porte échoue si un mutant survit, si son motif a disparu
ou s'il ne compile pas. Ce n'est pas une mutation systématique de tout le
code.

### Tables du clavier

`scripts/capture-set2.py` démarre QEMU sur un secteur d'amorçage de
44 octets (code machine écrit dans le script) qui coupe la traduction de
l'i8042 et recopie chaque octet du port `0x60` ; chaque touche est envoyée
par `send-key`. Le fichier produit, `crates/quartz-ps2/tests/donnees/qemu-set2.tsv`,
est rejoué par les tests : chaque touche capturée doit donner son usage, et
chaque entrée des tables doit avoir été vue dans la capture. La capture a
fait trouver un code absent (`84`, Alt + Impr. écran). Elle vaut pour QEMU
11.1.3, pas pour tout clavier réel.

### Codes d'événements d'entrée

`scripts/table-evdev.py` extrait de `linux/input-event-codes.h` les codes
`EV_*`, `SYN_*`, `KEY_*`, `BTN_*`, `REL_*` et `ABS_*`, dans
`crates/quartz-virtio-input/tests/donnees/linux-input.tsv`. Un test rejoue
chaque code de touche dans le décodeur et compare la touche rendue à celle
que son nom désigne ; à l'inverse, tout code des tables doit être une
constante de l'en-tête, du nom attendu.

### Constantes et structures de virtio

`scripts/table-virtio.py` extrait des en-têtes publiés de Linux
(`linux/virtio_*.h`, paquet `linux-api-headers` 7.3) les constantes et le
décalage de chaque champ des structures de virtio, dans
`crates/quartz-banc/donnees/linux-virtio.tsv`. Les tests comparent
à ce fichier ce que les crates lisent et écrivent : registres de la
configuration commune, capacités PCI, bits de statut et de fonctionnalité.
Aucune de ces valeurs ne repose sur la seule mémoire de la norme.

### Aucun code C

`scripts/aucun-c.py` est repris d'Onyx : liste fermée des sources admises,
ni script de construction, ni macro procédurale, ni `extern` hors des formes
admises, ni assembleur, ni fichier de C, pour l'hôte et pour la cible nue.
Sa liste d'exceptions est vide ici. **Ce qu'il ne voit pas** : la
bibliothèque standard et la chaîne Rust elles-mêmes (sur l'hôte, `std` se
lie à la libc du système ; les bibliothèques de Quartz, `no_std`, ne s'y
lient pas), l'éditeur de liens, `RUSTFLAGS` et la configuration de Cargo
hors du dépôt, une source lue par un moyen que son analyse ne connaît pas.

## Services

`services/` est un espace de travail à part : ses binaires dépendent de
Basalte, pris à la révision écrite dans `basalte.rev`. Les bibliothèques de
`crates/` n'en dépendent pas.

```sh
scripts/basalte.sh               # clone épinglé dans target/basalte, chargeur, noyau, init
scripts/services.sh ps2 trace    # service, image de démarrage, partition dans target/essai/ps2/esp
python3 -I scripts/essai-ps2.py target/essai/ps2/esp target/essai/ps2
```

`scripts/basalte.sh` clone le dépôt frère `../basalte` (ou
`QUARTZ_BASALTE_SOURCE`, ou le dépôt public) sans jamais le modifier.
`quartz-image` (`services/image`) assemble l'image : l'`init` de Basalte,
les services, et le manifeste de `services/manifests/` validé puis relu.
La fonctionnalité `trace` fait écrire chaque événement dans le journal du
noyau : pour les scénarios seulement, jamais dans un service livré.

## Documents

- [Conception](docs/design/conception.md) : crates, processus, droits de
  chaque pilote, ordre des jalons vers le bureau.
- [Exigences pour Basalte](docs/design/exigences-basalte.md) : ce qu'un
  pilote hors du noyau exige et que le noyau n'offre pas encore.
- [Surface de sortie](docs/design/surface-de-sortie.md) : l'interface
  d'affichage que le compositeur de Jaspe consomme, exigence partagée.
- [Plans par jalon](docs/plans/README.md).
- [Manuel](docs/manual/index.html) : utilisateur, administrateur,
  développeur (HTML, sans ressource externe).
- [Journal des versions](CHANGELOG.md).

## Licence

MIT ou Apache-2.0, au choix ([LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE), [NOTICE](NOTICE)).
