# Quartz

Les **pilotes en espace utilisateur** de [Silex](https://github.com/silex-forge),
un système d'exploitation écrit en Rust autour du micro-noyau à capacités
Basalte (x86_64, UEFI). Chaque pilote vit **hors du noyau**, dans son propre
processus confiné, avec les seuls droits de son périphérique.

**État : 0.3.0 — jalon Q.1 (logique pure, sur l'hôte) terminé.** Aucun pilote
ne tourne encore : ce dépôt contient de la logique testée sur l'hôte, pas
encore de processus pour Basalte.

## À lire avant tout : ce qui existe, ce qui n'existe pas

Ce qui existe, testé sur l'hôte (tests, campagnes de fuzzing maison, Miri) :

| Crate | Contenu |
|---|---|
| `quartz-ps2` | Décodeur du clavier PS/2 en jeu de codes 2 (touches étendues, Pause, Impr. écran, répétition, modificateurs, verrous, réponses du clavier) et des paquets de la souris (3 octets, 4 octets avec molette, 5 boutons), durci contre un flux hostile |
| `quartz-pci` | Analyse de l'espace de configuration d'une fonction PCI : en-tête (point final, pont), BAR et leur taille (ports, mémoire 32 et 64 bits), chaîne des capacités, MSI, MSI-X vérifiée contre les BAR, adresses ECAM ; tout est borné, une fonction qui ment est refusée |
| `quartz-virtio` | File virtio partagée (split virtqueue), côté pilote : descripteurs, chaînes, index, événements (`EVENT_IDX`), sans aucune allocation ; liste libre et chaînes tenues en privé ; au premier mensonge du périphérique (index, identifiant, longueur) la file est cassée et refuse tout |
| `quartz-essai` | Banc d'essai : générateur déterministe et campagnes de fuzzing (dépendance de développement seulement) |

Ce qui **n'existe pas** :

- aucun processus pilote, aucun appel à Basalte, aucune entrée-sortie réelle :
  rien ici n'a touché un contrôleur i8042, un bus PCI ni un périphérique
  virtio, même sous QEMU ;
- les descripteurs indirects et la file compacte de virtio ; les capacités
  PCI étendues et le parcours des bus ; le tampon d'écran, le pilote du contrôleur i8042,
  l'énumération PCI, le transport virtio et les pilotes de bloc, d'entrée et
  d'affichage (jalons Q.2 à Q.8) ; NVMe, AHCI, USB HID (plus tard) ;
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
./check.sh             # tout
./check.sh --no-miri   # sans Miri, pour itérer
./check.sh --miri-only # Miri seul
```

Étapes : version identique partout et liens des documents, `cargo fmt`,
`clippy -D warnings` (lints de `Cargo.toml` : ni panique, ni indexation non
vérifiée, ni arithmétique qui déborde dans les bibliothèques), tests,
documentation, construction des bibliothèques pour `x86_64-unknown-none`,
aucune dépendance tierce, aucun code C, rien de personnel dans les fichiers
suivis, fuzzing court, Miri (chaîne nocturne figée). L'intégration continue
joue les mêmes étapes.

Le fuzzing est fait maison (`quartz-essai`) : un générateur déterministe,
20 000 cas par campagne dans les tests, 200 000 dans la porte, 20 sous
Miri. Une graine
fautive est imprimée ; `QUARTZ_FUZZ_SEED=0x… cargo test` la rejoue,
`QUARTZ_FUZZ_CASES=10000000` allonge une campagne. Ce n'est pas un fuzzing
guidé par la couverture.

### Aucun code C

`scripts/aucun-c.py` est repris d'Onyx : liste fermée des sources admises,
ni script de construction, ni macro procédurale, ni `extern` hors des formes
admises, ni assembleur, ni fichier de C, pour l'hôte et pour la cible nue.
Sa liste d'exceptions est vide ici. **Ce qu'il ne voit pas** : la
bibliothèque standard et la chaîne Rust elles-mêmes (sur l'hôte, `std` se
lie à la libc du système ; les bibliothèques de Quartz, `no_std`, ne s'y
lient pas), l'éditeur de liens, `RUSTFLAGS` et la configuration de Cargo
hors du dépôt, une source lue par un moyen que son analyse ne connaît pas.

## Documents

- [Conception](docs/design/conception.md) : crates, processus, droits de
  chaque pilote, ordre des jalons vers le bureau.
- [Exigences pour Basalte](docs/design/exigences-basalte.md) : ce qu'un
  pilote hors du noyau exige et que le noyau n'offre pas encore.
- [Plans par jalon](docs/plans/README.md).
- [Journal des versions](CHANGELOG.md).

## Licence

MIT ou Apache-2.0, au choix ([LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE), [NOTICE](NOTICE)).
