# Quartz — conception

Statut : **proposition** du 2026-12-12, écrite à la création du dépôt. Elle
complète, pour les pilotes, la conception de l'étape 2 de Silex (bus PCI et
pilotes virtio) ; elle s'en écarte sur un point, dit en §6.

## 1. Intention

L'utilisateur veut un bureau qui fonctionne. Entre Basalte (le noyau) et
Jaspe (l'interface), il faut un écran, un clavier, une souris et un disque :
c'est Quartz. Décision du propriétaire (2026-12-11) : **les pilotes vivent
hors du noyau**, chacun dans son processus confiné.

## 2. Principes

1. **Un périphérique est hostile par défaut.** Ce qui vient d'un registre,
   d'un anneau, d'un espace de configuration ou d'un flux d'octets est lu
   **par copie, une seule fois**, vérifié, puis utilisé. Rien de ce qu'un
   périphérique écrit ne pilote une allocation ni un indice non vérifié.
   Une incohérence qui touche l'état partagé rend l'objet inutilisable
   (`Broken`) : le pilote sort en échec et son superviseur le relance.
2. **Logique pure, entrées-sorties derrière un trait étroit.** Chaque pilote
   a une crate de logique `no_std`, sans `alloc`, sans `unsafe`, sans
   entrée-sortie. Elle se teste sur l'hôte : tests, périphérique simulé qui
   ment, fuzzing maison, Miri. Le processus pilote, lui, ne contient que la
   réalisation du trait avec les capacités de Basalte, et la boucle
   d'attente.
3. **Un processus par pilote**, qui ne détient que les droits de son
   périphérique (§4).
4. **Aucune dépendance tierce, aucun code C.**

## 3. Découpage en crates

| Crate | Rôle | Trait d'entrées-sorties | Jalon |
|---|---|---|---|
| `quartz-essai` | banc d'essai (générateur, campagnes) ; développement seulement | — | Q.1 |
| `quartz-ps2` | jeu de codes 2, état du clavier, paquets de la souris ; puis machine d'initialisation du contrôleur i8042 | aucun pour le décodeur (octet → événement) ; `Port` (lire donnée, lire état, écrire donnée, écrire commande) pour le contrôleur | Q.1, Q.3 |
| `quartz-pci` | espace de configuration : en-têtes, BAR et leur taille, capacités, MSI, MSI-X ; puis parcours des bus | `ConfigAccess` (lire et écrire 32 bits dans les 4 Kio d'une fonction) | Q.1, Q.4 |
| `quartz-virtio` | file partagée (split virtqueue) ; puis transport virtio 1.x sur PCI | `RingMemory` (copier depuis et vers la zone partagée de la file) | Q.1, Q.5 |
| `quartz-fb` | tampon d'écran : géométrie, formats, présentation, zones abîmées | `Surface` (écrire une ligne de pixels) | Q.2 |
| `quartz-virtio-blk`, `-input`, `-gpu` | logique de chaque périphérique virtio | celles de `quartz-virtio` | Q.6 à Q.8 |

Les processus pilotes (`quartz-…-driver`, binaires pour Basalte) viendront
avec leur jalon ; ils sont la seule place où `unsafe` sera admis (accès
volatil à une fenêtre projetée), un module par sujet, chaque bloc justifié.

Les noms `silex-pci` et `silex-virtio` des plans de l'étape 2 de Silex
deviennent `quartz-pci` et `quartz-virtio`. `silex-rt`, `silex-spawn` et
`silex-ipc` restent des bibliothèques de Silex, que Quartz consommera.

## 4. Un processus par pilote, et ses droits

| Processus | Reçoit | Ne reçoit jamais |
|---|---|---|
| pilote du tampon d'écran | la `Memory` du tampon GOP (`WRITE`, `MAP`, écriture combinée), sa géométrie, `RECEIVE` sur son `Endpoint` | interruption, DMA, toute autre mémoire de périphérique |
| pilote PS/2 | les ports `0x60` et `0x64` (objet à créer, QB-1), les interruptions du clavier et de la souris (QB-2), `RECEIVE` sur son `Endpoint` | tout autre port, DMA, mémoire de périphérique |
| gestionnaire de périphériques (`devmgr`) | racine mémoire des périphériques, racine des interruptions, arène DMA, tables ACPI, l'ECAM | le tampon d'écran, toute capacité de service |
| pilote virtio | la `Memory` de ses BAR (sans les pages de la table MSI-X), sa part de l'arène DMA, ses `Interrupt`, `RECEIVE` sur son `Endpoint`, `SEND` étiqueté vers `devmgr` | l'ECAM, les autres fonctions, toute racine |

Chaque processus a un quota de pages, un budget de processeur et un masque
de cœurs. Un client n'obtient jamais d'adresse physique ni de mémoire de
périphérique.

## 5. Jalons vers le bureau

| Jalon | Contenu | Preuve |
|---|---|---|
| **Q.1** | logique pure sur l'hôte : PS/2, espace de configuration PCI, file virtio | tests, fuzzing, Miri |
| **Q.2** | tampon d'écran remis par le chargeur : présentation, zones abîmées | hôte, puis premier pixel sous QEMU |
| **Q.3** | contrôleur i8042, clavier et souris PS/2 | hôte (contrôleur simulé), puis frappe sous QEMU |
| **Q.4** | PCI/ECAM : énumération, `devmgr` | hôte, puis liste des fonctions de `q35` |
| **Q.5** | transport virtio 1.x sur PCI | hôte (périphérique simulé), puis négociation sous QEMU |
| **Q.6** | virtio-blk | lectures et écritures vérifiées, seuils K-A1 et K-A2 |
| **Q.7** | virtio-input | seuil K-A4 |
| **Q.8** | virtio-gpu 2D | mire, présentation plein écran |
| plus tard | NVMe, AHCI, USB HID | matériel réel |

Q.2 et Q.3 donnent au bureau un écran et un clavier sans attendre PCI ni
virtio : c'est le chemin le plus court. Les plans sont dans
[`../plans/`](../plans/README.md). La relance des pilotes et l'IOMMU (jalons
2.4 et 2.5 de Silex) s'appliquent à chaque pilote de Q.6 à Q.8.

## 6. Écart avec la conception de l'étape 2 de Silex

Cette conception-là range PS/2 et les ports d'entrée-sortie parmi ses
anti-objectifs (tout y passe par virtio, en mémoire projetée). La commande
de Quartz (2026-12-12) demande le clavier et la souris PS/2 avant virtio.
Les deux se concilient ainsi, **à confirmer par le contrôleur** :

- la logique PS/2 (pure) ne coûte rien au noyau et sert aussi sur matériel
  réel ;
- le processus pilote PS/2 exige deux choses que Basalte n'a pas : un objet
  de ports limité à `0x60` et `0x64`, et des interruptions héritées livrées
  par notification (QB-1 et QB-2 des
  [exigences pour Basalte](exigences-basalte.md)). Tant qu'elles manquent,
  Q.3 s'arrête à l'hôte et le clavier du bureau passe par virtio-input
  (Q.7).

## 7. Ce que la preuve sur l'hôte vaut, et ne vaut pas

Elle établit que la logique ne panique pas, ne sort pas de ses bornes et
garde un état cohérent face à des entrées quelconques, dans la limite des
cas joués (un fuzzing aléatoire n'est pas une preuve). Elle n'établit rien
sur le matériel : ordre des accès, délais, barrières mémoire, comportement
réel de QEMU. Chaque jalon dit ce qui reste à prouver sous QEMU.
