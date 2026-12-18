# Exigences pour Basalte

Ce qu'un pilote hors du noyau exige de Basalte et qui manque. Ce sont des
exigences à porter chez Basalte, **pas à contourner ici**.

État du noyau lu le 2026-12-12 : Basalte 0.6.23 (jalon 1.7 en cours),
révision `b2e9fc5`. « Vérifié » : cherché dans les sources à cette révision
(`user/sys`, `lib/abi`, `kernel/src`). « Repris » : écart déjà consigné par
Silex (étape 2, écarts E1 à E9, relevés sur le noyau du 2026-12-09), non
revérifié ligne à ligne ici.

Relecture du 2026-12-13 à Basalte 0.7.3 (`bdbaf10`, poussée) : journal des
versions 0.7.0 à 0.7.3 et liste des appels de `basalte-sys`. « Offert
(relu) » veut dire : l'appel existe et le journal de Basalte dit l'avoir
prouvé par scénario ; **rien n'en a encore été essayé depuis Quartz**. Le
branchement des pilotes attend la ligne « ABI PUBLIÉE » de Basalte, absente
à cette date.

Décision du contrôleur (2026-12-12) : PS/2 reste dans le périmètre ;
**QB-1 et QB-2 sont transmises à Basalte**. Le processus pilote PS/2 les
attend.

| N° | Exigence | Pour quel jalon | État |
|---|---|---|---|
| **QB-1** | **Objet de ports d'entrée-sortie** borné à une liste de ports (`0x60`, `0x64` pour le contrôleur i8042), avec lecture et écriture d'un octet ; jamais un accès général aux ports | Q.3 | **offert (relu)** depuis Basalte 0.7.1 : objet `IoPorts` (type 7), `ioports_derive(racine, premier, nombre)`, `ioports_read`, `ioports_write` d'un octet, plages et droits contrôlés ; `init` traduit `ports:0x60+1` du manifeste. **Essayé (0.10.0)** : `quartz-ps2d` y fait toute la mise en service du contrôleur |
| **QB-2** | **Interruptions héritées** : une `Interrupt` liée à une ligne de l'IOAPIC (clavier : IRQ 1, souris : IRQ 12, redirections du MADT appliquées), livrée par notification, démasquée à l'acquittement | Q.3 | **offert (relu)** depuis Basalte 0.7.1 : `interrupt_create_line(racine, irq)` réserve la broche d'une IRQ ISA, redirections de la MADT appliquées, masquée avant la fin d'interruption, démasquée à l'acquittement ; `init` traduit `irq:1`. **Essayé (0.10.0)** à Basalte 0.7.4 (`33c20c5`, lignes sur front non masquées) : lignes 1 et 12 liées à une même notification, frappes et paquets de souris reçus sous QEMU |
| **QB-3** | **Géométrie du tampon GOP** en espace utilisateur : largeur, hauteur, pas, format (écart E4 de Silex) | Q.2 | **offerte à `init`** depuis Basalte 0.6.24 (relu à `2f5a682` : `rdx` = largeur \| hauteur << 32, `r8` = pas \| format << 32, format 0 RGB ou 1 BGR, pas en pixels). Reste : les masques (QB-13) ; la remise au processus pilote est l'affaire d'`init` |
| **QB-4** | **Cession de l'écran** : quand un pilote prend le tampon, le noyau cesse d'y dessiner sa console, sauf l'écran de panique ; règle écrite et testée | Q.2 | **offerte à `init`** depuis Basalte 0.6.24 (relu à `2f5a682` : `hand_screen_over`, un seul propriétaire ; `take_screen_back` à la fin ou à la mort d'`init` ; écran repris à la panique). Reste à écrire : qui repeint quand c'est le pilote, et non `init`, qui meurt (le superviseur) |
| **QB-5** | **Fin du jalon 1.7** : `init`, manifeste, surveillance et relance, tables ACPI lisibles (N10) — sans quoi aucun processus pilote ne peut être lancé ni relancé | Q.2 et suivants | **jalon 1.7 clos** en Basalte 0.7.0 (relu) : manifeste, surveillance, relance. Reste : la table MCFG donnée à un service (l'adresse de la fenêtre ECAM, pour Q.4) — non trouvée dans `basalte-sys` |
| **QB-6** | **Plusieurs cœurs** (jalon 1.8), interruptions dirigées vers un cœur, et **affinité par fil** (écart E2 : `ThreadSpec` n'a pas de masque de cœurs — vérifié) | Q.6 | en cours : Basalte 0.7.2 démarre les autres cœurs, **aucun fil n'y tourne encore** (tâche 4 du jalon 1.8) ; affinité par fil absente |
| **QB-7** | **IOMMU** : traduction DMA par fonction et remappage des interruptions (écart E1). Sans elle, un pilote DMA compromis lit et écrit toute la mémoire | Q.6 à Q.8 | **traduction DMA par fonction : Basalte 0.18.0** (`memory_attach`, VT-d, segment 0), prise par `quartz-devmgr` en 0.29.0 ; remappage des interruptions absent |
| **QB-8** | **Révocation des projections** d'une `Memory` dérivée (écart E3) : après la relance d'un pilote, un ancien client ne doit plus voir ses anneaux | Q.6 | absent (vérifié : aucun appel de révocation de mémoire) |
| **QB-9** | **Mort d'un superviseur = mort de ses descendants**, même spontanée (écart E8) : aucun pilote orphelin ne garde un périphérique | Q.4 | **offert (relu)** depuis Basalte 0.7.1 : chaque service lancé par `init` est un superviseur, sa mort démonte ses descendants (`supervisor-death`) |
| **QB-10** | **Attente courte** sans attendre le battement (écart E5) : délais du contrôleur i8042 et remise à zéro d'un périphérique virtio, de l'ordre de la milliseconde | Q.3, Q.5 | **offert (relu)** depuis Basalte 0.7.1 : `spin_delay(ns)`, attente active à l'horloge monotone, jusqu'à 2 ms (`MAX_SPIN_NS`), débitée du budget du fil. **Essayé (0.10.0)** : attente de 1 ms entre deux essais du contrôleur |
| **QB-11** | **Banc `irq-latency`** : coût mesuré d'une interruption livrée à un processus (estimé à 1 µs dans le dossier du placement des pilotes, jamais mesuré) ; les seuils K-A1 et K-A4 en dépendent | Q.6, Q.7 | absent (repris) |
| **QB-13** | **Format par masques** : le noyau ne transmet que RGB ou BGR ; un micrologiciel qui annonce `PixelBitMask` (10 bits par canal, 5-6-5) doit donner ses trois masques, ou l'écran doit être refusé explicitement. `quartz-fb` sait les traiter | Q.2, matériel réel | absent (relu à `2f5a682` : deux formats seulement) |
| **QB-12** | **ABI consommable par un autre dépôt** : `basalte-abi` et `basalte-sys` épinglables par révision (dépôt git de l'organisation), avec une règle de compatibilité écrite ; aujourd'hui ce sont des crates internes | premier processus pilote (Q.2) | **en cours** : `ABI_REVISION = 1` et règle de compatibilité depuis Basalte 0.6.26 (relu), dépendance git épinglée essayée chez Basalte ; Quartz attend l'annonce « ABI PUBLIÉE » avec la révision à épingler |
| **QB-14** | **Assembler une image de démarrage avec des programmes d'un autre dépôt** : aujourd'hui Quartz clone Basalte, en tire l'`init` d'une image de scénario (`cargo xtask kernel`) et écrit l'image avec `basalte-bootimg`, `basalte-manifest` et `basalte-elf` pris par chemin dans le clone. Il faut : ces trois crates dans la règle de compatibilité de l'ABI, et l'`init` de l'archive (noyau sans appels de développement) livré comme artefact, ou une commande `xtask` qui prend des programmes extérieurs et un manifeste | tout service de Quartz | contourné par le clone épinglé (`basalte.rev`) ; rien d'officiel |
| **QB-15** | **Droit `TRANSFER` sur le tampon d'écran** : le noyau pose la capacité du tampon GOP avec `READ`, `WRITE`, `MAP` et `DUPLICATE` (`install_framebuffer`), et `init` la donne telle quelle au service qui déclare `framebuffer`. Sans `TRANSFER`, ce service ne peut pas en joindre un double à une réponse (le transfert par message l'exige) : un pilote d'écran isolé ne peut pas confier le tampon au compositeur. Il faut `TRANSFER` sur cette poignée (le pilote le retire du double qu'il confie) | Q.2, service `quartz-fbd` | **offert** depuis Basalte 0.7.15 (`8577566`) : scénario `ecran` vert sans changement de Quartz. Manquait jusqu'à 0.7.14 (`handle_duplicate` avec `TRANSFER` refusé) |

## Pilote xHCI (0.14.0) : ce qui a servi, ce qui manque

Essayé depuis Quartz à Basalte 0.7.12 (`1e051e9`), sous QEMU : la MCFG lue
dans la copie des tables ACPI (`acpi`), une page de la fenêtre ECAM et un
BAR dérivés de `device-root`, 309 pages de l'arène `dma` avec leur adresse
physique, une interruption MSI-X ou MSI créée depuis `irq-root`, liée à une
notification, acquittée. Tout cela marche. Ce qui manque :

| N° | Exigence | État |
|---|---|---|
| **QB-7** | IOMMU (déjà demandée) | **devient pressante** : `quartz-xhcid` est le premier pilote DMA ; un contrôleur fautif lit et écrit toute la mémoire. Écart daté dans [la conception](conception.md) |
| **QB-16** | **Parts de `device-root`, de l'arène DMA et d'`irq-root` par pilote** : aujourd'hui un pilote PCI reçoit les trois racines entières. Il faut soit un `devmgr` (Q.4) qui dérive et distribue, soit, dans le manifeste, une capacité bornée à une fonction PCI (`pci:classe` ou `pci:bus:dev.fn` → page ECAM de la fonction, ses BAR, n interruptions) et une part nommée de l'arène (`dma:pages`) | **servi sans rien demander au noyau (Quartz 0.16.0)** : `quartz-devmgr` tient seul les racines, dérive (`memory_derive` de `device-root` et de l'arène, `interrupt_create`) et transfère des parts étroites ; Basalte 0.7.15 le permet tel quel (`registry:<masque>`, droits `TRANSFER` sur les dérivées). Reste souhaitable : un masque plus fin que la classe de base |
| **QB-17** | **Mémoire totale et libre lisibles par un service** (pour l'inventaire) | **servi en Basalte 0.8.1** (`system_memory()` : mémoire vive de la carte du micrologiciel et mémoire distribuée, figées au démarrage ; pas de mémoire libre), pris en Quartz 0.17.0 |
| **QB-19** | **Tables SMBIOS lisibles par un service** (fabricant et version du micrologiciel pour l'inventaire) : leur adresse n'est connue que du chargeur, et la zone n'est pas dérivable de `device-root` | annoncé pour Basalte 0.9.0 (capacité `smbios`, copie scellée) ; Quartz les analysera alors |
| **QB-18** | **Géométrie de l'écran lisible sans tenir le tampon** (pour l'inventaire : le bloc de départ ne la donne qu'au service qui déclare `framebuffer`) | manque |

**Fenêtre ECAM en mémoire réservée par le micrologiciel.** Sur le premier
portable, Basalte 0.7.11 a dit `devices: no ECAM derivable, 4 reserved
firmware ranges refused`. Basalte 0.7.12 accepte une fenêtre de la MCFG en
mémoire réservée quand son premier bus est 0, et écrit une ligne par
fenêtre (`devices: MCFG ECAM … derivable|refused`). **Non revu sur la
machine** : si la ligne dit `refused`, ni `quartz-inventory` ni
`quartz-xhcid` ne trouvent rien (`xhci: no PCI configuration window`), et
c'est une demande à écrire ici avec la ligne exacte. Pas de demande tant
que la ligne n'a pas été lue.

## Jalons Q.5 à Q.7 : rien de nouveau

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

La logique de virtio-input (0.8.0) non plus : une file, une part DMA de
8 octets par événement, une interruption.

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

Depuis Basalte 0.10.2 (épinglé à 0.11.0, `f033be2`, par Quartz 0.20.0) :
tout usage neuf d'une mémoire dont le payeur est mort rend `PeerClosed`
(double, projection, envoi…), une projection déjà faite garde ses pages.
Les relais du disque s'en servent pour reconnaître un client mort sans
reprendre sa fenêtre ; aucune demande de plus.

**Non demandé, noté :** une capacité d'écriture bornée par le noyau à une
plage de blocs n'existe pas ; la borne de la partition d'essai est tenue
par le code du relais `quartz-partd` (voir [la conception](conception.md),
§4).

## Ce qui n'est pas pour Basalte

L'accès volatil et atomique aux fenêtres partagées, les fils et les verrous
(`silex-rt`), le lancement d'un processus (`silex-spawn`) et les messages
typés (`silex-ipc`) sont attendus de Silex, pas du noyau.
