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
| `quartz-banc` | périphériques simulés (fonction PCI, file virtio) et tables de référence des tests ; développement seulement | — | Q.5 |
| `quartz-ps2` | jeu de codes 2, état du clavier, paquets de la souris ; puis machine d'initialisation du contrôleur i8042 | aucun pour le décodeur (octet → événement) ; `Port` (lire donnée, lire état, écrire donnée, écrire commande) pour le contrôleur | Q.1, Q.3 |
| `quartz-pci` | espace de configuration : en-têtes, BAR et leur taille, capacités, MSI, MSI-X ; puis parcours des bus | `ConfigAccess` (lire et écrire 32 bits dans les 4 Kio d'une fonction) | Q.1, Q.4 |
| `quartz-virtio` | file partagée (split virtqueue), négociation, transport virtio 1.x sur PCI | `RingMemory` (copier depuis et vers la zone partagée de la file) ; `transport::Registers` (lire et écrire 8, 16 ou 32 bits dans une structure projetée) ; `ConfigAccess` de `quartz-pci` pour trouver les structures | Q.1, Q.5 |
| `quartz-fb` | tampon d'écran : géométrie, formats, zones abîmées, présentation, curseur logiciel ; sert l'[interface de sortie](surface-de-sortie.md) que le compositeur de Jaspe consomme | `Source` (lire l'image du compositeur) et `Target` (écrire le tampon d'écran), par copie | Q.2 |
| `quartz-virtio-blk` | disque virtio : configuration, requêtes regroupées, résultats vérifiés | `RingMemory` deux fois : la file, et la zone des en-têtes et des octets d'état | Q.6 |
| `quartz-hid` | vocabulaire des pilotes d'entrée : `Key`, `Transition` | — | Q.7 |
| `quartz-virtio-input` | entrée virtio : file des événements, décodage en touches, boutons, mouvements | `RingMemory` deux fois : la file, et la zone des événements | Q.7 |
| `quartz-virtio-gpu` | carte graphique virtio en 2D : commandes et réponses, file de contrôle et file du curseur, définitions et EDID, image de balayage et zones transférées ; double tampon (`flip`, 0.36.0) : deux ressources sur les mêmes pages, copies dans la cachée seule, bascule ; accélération (0.40.0) | `RingMemory` deux fois par file : l'anneau, et la zone des commandes et réponses ; `quartz-fb` pour les zones | Q.8 (0.30.0) |
| `quartz-usb` | USB côté hôte : requêtes de contrôle, descripteur de configuration, rapports HID du protocole de démarrage | aucun (octets → valeurs) | 0.14.0 |
| `quartz-xhci` | contrôleur hôte xHCI : anneaux, ports racine, mise en service des périphériques d'entrée | `Host` (lire et écrire un registre de 32 bits, lire et écrire un mot d'une de ses pages DMA, adresse physique d'une page, attente d'une milliseconde) | 0.14.0 |
| `quartz-wire` | [protocoles de messages](protocoles.md) entre un pilote et son client, des deux côtés : entrées (`Outbox`, `Client`), écran (`Offer`, `acquire`) | `input::Link` et `screen::Link` (les appels au noyau du client) | Q.2, Q.3 |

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
| pilote xHCI (`quartz-xhcid`, 0.14.0) | cible : la `Memory` du BAR de son contrôleur, sa part de l'arène DMA, son `Interrupt`, `RECEIVE` sur son `Endpoint`. **Aujourd'hui** (écart daté plus bas) : la racine des périphériques, toute l'arène DMA, la racine des interruptions, la copie des tables ACPI | le tampon d'écran, les ports d'entrée-sortie, toute capacité de service |
| pilote NVMe (`quartz-nvmed`, 0.19.0) | `SEND` étiqueté vers `devmgr` (droit `0x010802`, la classe NVMe exacte, depuis la 0.33.0), dont il reçoit le BAR, une part de l'arène DMA ; `RECEIVE` sur son `Endpoint`, qui est le droit d'écrire le disque (construit avec `ecriture`) | toute racine ; tout client autre que les deux relais |
| relais de lecture seule (`quartz-diskd`, 0.19.0) | `SEND` vers le pilote NVMe, `RECEIVE` sur son `Endpoint` | tout autre droit ; il n'envoie jamais d'écriture |
| relais d'écriture (`quartz-partd`, 0.20.0) | `SEND` vers le pilote NVMe, `RECEIVE` sur son `Endpoint` | toute adresse de disque hors de la partition d'essai qu'il a trouvée lui-même dans la table GPT (type **et** identifiant unique) |
| pilote virtio | la `Memory` de ses BAR (sans les pages de la table MSI-X), sa part de l'arène DMA, ses `Interrupt`, `RECEIVE` sur son `Endpoint`, `SEND` étiqueté vers `devmgr` | l'ECAM, les autres fonctions, toute racine |

Chaque processus a un quota de pages, un budget de processeur et un masque
de cœurs. Un client n'obtient jamais d'adresse physique ni de mémoire de
périphérique.

**Écrire sur le disque (0.20.0).** Le reste du disque est en lecture
seule pour tout client : seul le relais d'écriture `quartz-partd` envoie
des écritures au pilote, et seulement à des adresses qu'il calcule
lui-même dans la partition « Silex — essai » qu'il a trouvée et vérifiée
(`gres-gpt`, de Grès ; voir [les protocoles](protocoles.md), §6). Un
client lui parle en blocs relatifs à la partition ; tout dépassement est
refusé deux fois (par `block::Server`, puis par `Partition::absolute`).
Un client mort est reconnu par la mémoire de sa fenêtre, qui rend
`PeerClosed` (Basalte 0.11.0) : sa fenêtre est défaite, sa place rendue.
Écart daté : ces deux relais tiennent ensemble le point d'appel du
pilote, qui reste capable d'écrire tout le disque ; la borne est dans le
code du relais d'écriture, pas dans une capacité du noyau (une mémoire
ou un point d'appel borné à une plage de blocs n'existe pas).

**Écart daté (2026-12-13, décision du coordinateur pour le premier
bureau).** Le protocole de l'écran en version 1 (`quartz_wire::screen`)
confie au compositeur la mémoire du tampon d'écran elle-même, réduite à
lire, écrire et projeter : c'est le plus simple, et le compositeur est
alors le seul client à tenir une mémoire de périphérique. Ce que le
pilote garde : le tampon ne va qu'à un détenteur, nommé par le manifeste.
Ce qu'il perd : il ne peut ni rogner ce que le compositeur écrit, ni
reprendre le tampon. La cible reste la présentation par copie de
[la surface de sortie](surface-de-sortie.md) (`quartz_fb::Presenter`,
image partagée en lecture seule), où le compositeur ne tient aucune
mémoire de périphérique.

**Écarts datés (2026-12-13, pilote xHCI, premier pilote DMA de Quartz).**
Ce que `quartz-xhcid` prend à Basalte 0.7.12, exactement :
`memory_derive(device-root, …, CACHE_UNCACHED)` pour une page de la fenêtre
ECAM à la fois (lue dans la MCFG de la copie ACPI), pour le BAR 0 du
contrôleur (1 Mio au plus) et pour la page de sa table MSI-X ;
`memory_derive(dma, 309 × rang, 309, READ | WRITE | MAP | DMA)` puis
`memory_physical` pour ses pages DMA ; `interrupt_create(irq-root, 0)`,
`interrupt_bind`, `interrupt_msi_message`, `interrupt_ack` ; `receive` à
échéance et `clock_now`. Trois écarts avec la cible du tableau :

1. **Pas d'IOMMU (QB-7).** Le contrôleur fait de la DMA vers les adresses
   physiques qu'on lui écrit ; rien dans la machine ne l'empêche d'en
   viser d'autres. La seule garde est logicielle : `quartz-xhci` n'écrit
   dans les registres et les anneaux que des adresses de ses 309 pages
   (prouvé sur l'hôte contre un contrôleur simulé qui panique à toute
   autre adresse, y compris sous campagne), et ne suit jamais une adresse
   que le contrôleur lui rend (il n'en tire qu'un rang, vérifié). Un
   contrôleur malveillant ou un périphérique USB qui corromprait le
   contrôleur lit et écrit donc toute la mémoire : l'isolement du
   processus ne vaut que contre les défauts du pilote, pas contre le
   matériel. À fermer avec l'IOMMU (jalon 2.5 de Silex). **Réduit en
   0.29.0** : avec une IOMMU Intel, Basalte 0.18.0 et `memory_attach`,
   chaque part de l'arène DMA n'est ouverte qu'à la fonction de son
   pilote ; reste sans garde une machine sans IOMMU, et les
   interruptions ne sont pas remappées.
2. **(Fermé en 0.16.0 : `quartz-devmgr` tient seul les racines et confie
   au pilote les registres, l'interruption et la part d'arène de son
   contrôleur ; écarts restants dans [les protocoles](protocoles.md), §5.)
   Avant : toute la racine des périphériques, toute l'arène, toute la
   racine des interruptions.** Faute de gestionnaire de périphériques (`devmgr`,
   Q.4), le pilote reçoit `device-root`, `dma` et `irq-root` entiers et se
   sert lui-même : il pourrait dériver la mémoire d'un autre périphérique.
   Il ne dérive que la fenêtre ECAM (en lecture, sauf le registre de
   commande et la capacité MSI de son contrôleur), son BAR 0 et sa table
   MSI-X. À fermer quand `devmgr` distribuera des parts (exigence QB-16).
3. **(Fermé en 0.16.0 : `quartz-devmgr` alloue les parts.) Avant : pas
   de partage de l'arène DMA entre pilotes.** L'arène (16 Mio) est
   un seul objet ; deux pilotes qui la reçoivent doivent convenir de leurs
   pages. `quartz-xhcid` prend les pages 0 à 1 235 (quatre contrôleurs de
   309 pages) : le prochain pilote DMA (disque) devra en prendre d'autres,
   par convention écrite, tant que le noyau ou `devmgr` n'alloue pas
   (QB-16).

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
| **Q.8** | virtio-gpu 2D (0.30.0) | mire, présentation plein écran : capture identique au pixel à celle du GOP, seules les zones abîmées transférées |
| **0.14.0** | xHCI et HID du protocole de démarrage (souris et clavier USB), en processus | hôte (contrôleur simulé), puis frappe et mouvement sous QEMU ; matériel réel : rien encore |
| plus tard | NVMe, AHCI ; concentrateurs USB, I2C-HID | matériel réel |

Q.2 et Q.3 donnent au bureau un écran et un clavier sans attendre PCI ni
virtio : c'est le chemin le plus court. Les plans sont dans
[`../plans/`](../plans/README.md). La relance des pilotes et l'IOMMU (jalons
2.4 et 2.5 de Silex) s'appliquent à chaque pilote de Q.6 à Q.8.

## 6. PS/2 : décision du contrôleur (2026-12-12)

La conception de l'étape 2 de Silex rangeait PS/2 et les ports
d'entrée-sortie parmi ses anti-objectifs. **Décision : PS/2 reste dans le
périmètre.** Le clavier interne d'un portable réel passe par l'i8042, et
l'USB HID est lointain. L'anti-objectif est levé pour l'i8042 seul :

- QB-1 (ports bornés à `0x60` et `0x64`) et QB-2 (IRQ 1 et 12 livrées par
  notification) sont transmises à Basalte
  ([exigences](exigences-basalte.md)) ;
- le processus pilote PS/2 attend ces deux objets ; tant qu'ils manquent,
  Q.3 s'arrête à l'hôte et le clavier du bureau sous QEMU passe par
  virtio-input (Q.7).

## 6 ter. Un pointeur sur matériel réel : xHCI d'abord (2026-12-13)

Sur le premier portable où Silex a atteint le bureau, le pilote PS/2 a
trouvé le clavier et pas de souris : le pavé tactile n'est pas une souris
PS/2. Deux voies :

- **(a) xHCI et HID du protocole de démarrage** : souris et claviers USB.
  Tout PC a un contrôleur xHCI ; la description est entièrement sur le
  bus PCI (pas d'ACPI à interpréter) ; QEMU offre `qemu-xhci`,
  `usb-kbd` et `usb-mouse` pour des scénarios ; le protocole de démarrage
  évite l'analyse des descripteurs de rapport.
- **(b) I2C-HID du pavé tactile** : le contrôleur I2C du jeu de puces et
  l'adresse du pavé ne sont décrits que par l'espace de noms ACPI (AML à
  interpréter : `_CRS`, `_DSM`), il faut une ligne GPIO pour
  l'interruption, puis l'analyse complète des descripteurs de rapport
  (un pavé de précision n'a pas de protocole de démarrage), et rien de
  cela ne s'émule simplement sous QEMU.

**Choix : (a).** C'est la voie la plus courte vers un pointeur qui marche
(une souris USB branchée), elle sert tous les PC et se prouve sous QEMU.
Elle ne rend pas le pavé tactile : (b) reste à faire, après un
interpréteur AML. Limite connue de (a) telle que livrée : pas de
concentrateur, donc seuls les ports racine (les prises de la machine, en
général) sont servis.

## 6 bis. Ce que la file virtio refuse

Les descripteurs indirects et la file compacte ne sont pas réalisés.
Plutôt que de les laisser « pour plus tard », la négociation les refuse :
`features::negotiate` n'accepte que `VERSION_1` (exigée), `EVENT_IDX` et
`ACCESS_PLATFORM`, plus les bits propres au type de périphérique que son
pilote demande ; les bits du transport sont fermés aux pilotes de
périphérique. Un périphérique ne peut donc pas attendre de la file ce
qu'elle ne sait pas faire. Coût : une chaîne occupe un descripteur par
tampon (pas de table indirecte) ; les files sont dimensionnées pour.

## 7. Ce que la preuve sur l'hôte vaut, et ne vaut pas

Elle établit que la logique ne panique pas, ne sort pas de ses bornes et
garde un état cohérent face à des entrées quelconques, dans la limite des
cas joués (un fuzzing n'est pas une preuve ; les campagnes guidées suivent
des marques déclarées à la main, pas la couverture mesurée du code). Les
mutants de la porte établissent que les contrôles listés sont tenus par un
test, pas que tout défaut possible serait vu. Elle n'établit rien
sur le matériel : ordre des accès, délais, barrières mémoire, comportement
réel de QEMU. Chaque jalon dit ce qui reste à prouver sous QEMU.
