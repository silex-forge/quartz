# Exigences pour Basalte

Ce qu'un pilote hors du noyau exige de Basalte et qui manque. Ce sont des
exigences à porter chez Basalte, **pas à contourner ici**.

État du noyau lu le 2026-12-12 : Basalte 0.6.23 (jalon 1.7 en cours),
révision `b2e9fc5`. « Vérifié » : cherché dans les sources à cette révision
(`user/sys`, `lib/abi`, `kernel/src`). « Repris » : écart déjà consigné par
Silex (étape 2, écarts E1 à E9, relevés sur le noyau du 2026-12-09), non
revérifié ligne à ligne ici.

Décision du contrôleur (2026-12-12) : PS/2 reste dans le périmètre ;
**QB-1 et QB-2 sont transmises à Basalte**. Le processus pilote PS/2 les
attend.

| N° | Exigence | Pour quel jalon | État |
|---|---|---|---|
| **QB-1** | **Objet de ports d'entrée-sortie** borné à une liste de ports (`0x60`, `0x64` pour le contrôleur i8042), avec lecture et écriture d'un octet ; jamais un accès général aux ports | Q.3 | **absent** (vérifié : aucun appel ni objet de port ; un `IoPort` n'est que proposé par Silex, pour le seul service d'arrêt) |
| **QB-2** | **Interruptions héritées** : une `Interrupt` liée à une ligne de l'IOAPIC (clavier : IRQ 1, souris : IRQ 12, redirections du MADT appliquées), livrée par notification, démasquée à l'acquittement | Q.3 | **absent** (vérifié : `interrupt_create(racine, cœur)` ne donne que des vecteurs pour messages MSI ; le noyau masque toutes les entrées des IOAPIC) |
| **QB-3** | **Géométrie du tampon GOP** en espace utilisateur : largeur, hauteur, pas, format (écart E4 de Silex) | Q.2 | **offerte à `init`** depuis Basalte 0.6.24 (relu à `2f5a682` : `rdx` = largeur \| hauteur << 32, `r8` = pas \| format << 32, format 0 RGB ou 1 BGR, pas en pixels). Reste : les masques (QB-13) ; la remise au processus pilote est l'affaire d'`init` |
| **QB-4** | **Cession de l'écran** : quand un pilote prend le tampon, le noyau cesse d'y dessiner sa console, sauf l'écran de panique ; règle écrite et testée | Q.2 | **offerte à `init`** depuis Basalte 0.6.24 (relu à `2f5a682` : `hand_screen_over`, un seul propriétaire ; `take_screen_back` à la fin ou à la mort d'`init` ; écran repris à la panique). Reste à écrire : qui repeint quand c'est le pilote, et non `init`, qui meurt (le superviseur) |
| **QB-5** | **Fin du jalon 1.7** : `init`, manifeste, surveillance et relance, tables ACPI lisibles (N10) — sans quoi aucun processus pilote ne peut être lancé ni relancé | Q.2 et suivants | en cours chez Basalte |
| **QB-6** | **Plusieurs cœurs** (jalon 1.8), interruptions dirigées vers un cœur, et **affinité par fil** (écart E2 : `ThreadSpec` n'a pas de masque de cœurs — vérifié) | Q.6 | à faire (1.8) ; affinité par fil absente |
| **QB-7** | **IOMMU** : traduction DMA par fonction et remappage des interruptions (écart E1). Sans elle, un pilote DMA compromis lit et écrit toute la mémoire | Q.6 à Q.8 | absent (vérifié : aucun appel d'attache DMA) ; jalon 2.5 de Silex |
| **QB-8** | **Révocation des projections** d'une `Memory` dérivée (écart E3) : après la relance d'un pilote, un ancien client ne doit plus voir ses anneaux | Q.6 | absent (vérifié : aucun appel de révocation de mémoire) |
| **QB-9** | **Mort d'un superviseur = mort de ses descendants**, même spontanée (écart E8) : aucun pilote orphelin ne garde un périphérique | Q.4 | repris, à confirmer |
| **QB-10** | **Attente courte** sans attendre le battement (écart E5) : délais du contrôleur i8042 et remise à zéro d'un périphérique virtio, de l'ordre de la milliseconde | Q.3, Q.5 | repris (résolution du battement seulement) |
| **QB-11** | **Banc `irq-latency`** : coût mesuré d'une interruption livrée à un processus (estimé à 1 µs dans le dossier du placement des pilotes, jamais mesuré) ; les seuils K-A1 et K-A4 en dépendent | Q.6, Q.7 | absent (repris) |
| **QB-13** | **Format par masques** : le noyau ne transmet que RGB ou BGR ; un micrologiciel qui annonce `PixelBitMask` (10 bits par canal, 5-6-5) doit donner ses trois masques, ou l'écran doit être refusé explicitement. `quartz-fb` sait les traiter | Q.2, matériel réel | absent (relu à `2f5a682` : deux formats seulement) |
| **QB-12** | **ABI consommable par un autre dépôt** : `basalte-abi` et `basalte-sys` épinglables par révision (dépôt git de l'organisation), avec une règle de compatibilité écrite ; aujourd'hui ce sont des crates internes | premier processus pilote (Q.2) | à décider (vérifié : crates présentes, `publish = false`, aucune règle de compatibilité lue) |

## Jalons Q.5 et Q.6 : rien de nouveau

Le transport virtio sur PCI (0.6.0) ne demande rien de plus : l'espace de
configuration d'une fonction est une page de la fenêtre ECAM, dérivée par
`memory_derive` (son adresse vient de la table MCFG, donc de QB-5 ; cherché
dans Basalte à `d164a52` : ni `ecam` ni `mcfg` dans les sources, la table
n'est pas encore lue) ; les registres sont une part du BAR ; les vecteurs
MSI-X passent par `interrupt_msi_message` ; l'attente entre deux lectures du
statut pendant la remise à zéro est QB-10.

La logique de virtio-blk (0.7.0) non plus : les données d'une requête sont
des pages d'une arène DMA du pilote, cédées au client sans le droit `DMA`
(déjà offert) ; l'en-tête et l'octet d'état vivent dans une part que le
pilote garde pour lui.

## Déjà offert (rien à demander)

Relevé par Silex et recoupé ici sur la liste des appels de `basalte-sys` :
dérivation d'une `Memory` de périphérique avec l'attribut de cache
(`memory_derive`), adresse physique d'une part DMA (`memory_physical`),
`interrupt_create`, `interrupt_bind` vers une notification, `interrupt_ack`,
`interrupt_msi_message`, le droit `DMA` (une part de l'arène dérivée sans
lui est refusée à `memory_physical` : un pilote peut céder une mémoire DMA
à un client sans lui en donner l'adresse — relu à `2f5a682`),
`handle_info` (taille d'une `Memory` reçue), `notification_create`, `wait` avec échéance,
`endpoint_create`, `call`, `receive`, `reply_receive`, `process_create`,
`process_grant`, `process_kill`, `process_set_budget`, `clock_now`.

## Ce qui n'est pas pour Basalte

L'accès volatil et atomique aux fenêtres partagées, les fils et les verrous
(`silex-rt`), le lancement d'un processus (`silex-spawn`) et les messages
typés (`silex-ipc`) sont attendus de Silex, pas du noyau.
