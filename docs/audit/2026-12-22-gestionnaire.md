# Audit du gestionnaire de périphériques — 2026-12-22

Quartz 0.33.0. Suite de l'audit de l'assemblage du 2026-12-19 (dépôt de
l'assemblage, `docs/audit/2026-12-19-assemblage.md`), dont deux constats
relèvent de Quartz : L3 (classe PCI partagée) et L4 (l'inventaire lit le
matériel). S'y ajoute une relecture de la surface de `quartz-wire`
exposée aux clients.

## L3 — classe PCI partagée : corrigé

**Constat.** Le droit `registry:<masque>` donnait un bit par classe de
base PCI. Le pilote filaire (`quartz-netd`) et le pilote Wi-Fi
(`quartz-wifid`) tenaient tous deux `registry:0x4`.

**Ce que cela permettait, vérifié.**

- Le pilote Wi-Fi réclamait la carte filaire (classe 02.00.00) et
  l'obtenait. Essai écrit d'abord, rouge sur la 0.32.0 :

  ```text
  test the_wireless_driver_does_not_get_the_wired_card ... FAILED
    left: Claim { slot: 0, address: 16 }
   right: Reply([3, 0, 0, 0])
  ```

- Plus grave que le constat : le registre reconnaissait le tenant d'une
  fonction à son étiquette. Deux pilotes à la même étiquette étaient le
  même tenant : chacun pouvait **prendre** les registres, la mémoire DMA
  et l'interruption de la carte déjà réclamée par l'autre, et la
  réclamer de nouveau, ce qui la remettait en service sous son pilote.

**Correction.** L'étiquette n'est plus un masque. Elle est un droit, l'un
de deux (`quartz_wire::registry`) :

| Droit | Valeur | Permet |
|---|---|---|
| une classe exacte | base, sous-classe, interface : 1 à `0xFFFFFF` | réclamer les fonctions de cette classe, prendre ce qu'on a réclamé |
| lister | `0x1000000` | lire la liste du matériel (L4) |

Toute autre étiquette, et toute demande hors du droit, reçoit
`STATUS_DENIED`. Les anciens masques (`0x4`, `0x1000`, `0x2`, `0x8`) ne
désignent plus aucune classe servie : un manifeste resté en arrière
échoue, il ne s'élargit pas.

**Preuves.**

- `crates/quartz-wire/tests/registre.rs` :
  `the_wireless_driver_does_not_get_the_wired_card` (l'essai rouge,
  inchangé, vert), `the_wired_and_the_wireless_driver_get_nothing_of_each_other`
  (réclamer, prendre, décrire, dans les deux sens, à tout rang),
  `the_right_of_the_manifest_is_one_exact_class` (étiquettes nulles, trop
  larges, anciens masques), et la campagne
  `no_call_gives_a_function_outside_the_class_of_the_caller`.
- Sous QEMU, scénario `reseau` : le témoin tient le droit du pilote Wi-Fi
  (`registry:0x028000`) à côté d'une carte virtio-net tenue par
  `quartz-netd` ; la carte filaire lui est refusée, comme toute prise à
  chacune des 256 adresses du bus 0.
- Mutants : le droit élargi à la classe de base
  (`own >> 16 == class >> 16`) est tué sur l'hôte et par le scénario
  `reseau`.

## L3 bis — le droit sur une puce : resserré (0.35.0)

**Limite notée à la 0.33.0.** Le droit est une classe exacte : le pilote
Wi-Fi (`registry:0x028000`) pouvait réclamer toute carte de classe
02.80.00, y compris celle d'une autre puce, et deux services à la même
valeur étaient, pour le registre, le même demandeur.

**Ce que la capacité permet d'exprimer.** `registry:<droit>` est
`Cap::Registry(u8, u32)` de Basalte : `init` pose **un mot de 32 bits**
comme étiquette du point d'appel vers le gestionnaire, refuse la valeur
nulle, et le gestionnaire ne lit rien d'autre de son appelant. La classe
prend 24 bits, un couple fabricant:périphérique 32 : les deux ne tiennent
pas ensemble, une liste encore moins. **Le couple ne tient pas dans la
capacité.** Rien n'est demandé à Basalte.

**Resserrement retenu, le plus petit qui tienne.**

- L'étiquette d'un pilote de puce est `n << 24 | classe` : un numéro de
  puce `n` de 1 à 255 (bits 24 à 31), choisi par l'assemblage, et la
  classe exacte (bits 0 à 23). Le droit de lister, `0x1000000` (classe
  nulle), n'en est pas un. Deux pilotes de même classe et de puces
  différentes ont deux étiquettes : le registre ne les confond plus.
- La liste des couples de chaque droit par puce est une **table dans
  l'image de démarrage**, entrée de données `chip_rights`
  (`services/manifests/chip_rights.txt`), que le manifeste donne au seul
  gestionnaire (`boot-entry:chip_rights`, Basalte 0.29.0). Il la lit une
  fois, à son démarrage (`quartz_wire::chips`, texte ASCII de 4 096
  octets au plus, 16 droits de 8 puces au plus).
- Le registre (`quartz_wire::registry`) vérifie la table **au moment de
  donner la carte** : une fonction hors de la liste n'est pas comptée dans
  les rangs de ce droit (`STATUS_NONE`), et rien ne s'en prend
  (`STATUS_DENIED`). Le tenant d'une fonction est l'étiquette qui l'a
  réclamée : un droit par classe et un droit par puce de la même classe
  ne prennent rien l'un à l'autre.
- **Une puce nommée est réservée** (0.37.0, relecture indépendante) :
  le droit de la classe nue (`registry:0x028000`) ne compte ni ne prend
  une fonction dont le couple est dans la liste d'un droit par puce de la
  même classe (`Chips::reserves`) ; il garde les autres cartes de la
  classe. Avant, un manifeste au droit de la classe nue recevait la
  RTL8851BE ou l'AX211 si leur pilote ne l'avait pas encore réclamée.
  Essai `a_bare_class_right_never_gets_a_chip_that_has_its_own_right`,
  rouge d'abord ; fuzz `wire-puces-registre` étendu aux droits de classe
  nue (rouge en retirant la réserve).
- Un droit par puce que la table ne nomme pas, une table absente, vide,
  trop longue ou mal formée (une seule ligne fausse suffit) n'ouvre
  **rien** : `devmgr: chip table refused at line N, no chip right opens
  anything`, ou `devmgr: no chip table, …`.

**Qui garde le droit par classe, et pourquoi.**

| Pilote | Droit | Justification |
|---|---|---|
| xHCI (`quartz-xhcid`) | `0x0c0330` | l'interface 30 de la classe 0c.03 est l'interface de programmation xHCI normalisée : le pilote sert tout contrôleur conforme, quel qu'en soit le fabricant |
| NVMe (`quartz-nvmed`) | `0x010802` | l'interface 02 de la classe 01.08 est NVM Express, normalisée de même ; le pilote ne parle que le jeu de commandes commun |
| virtio-net (`quartz-netd`) | `0x020000` | le pilote reconnaît lui-même le fabricant virtio (`1af4`) et la forme moderne, et passe toute autre carte de la classe (l'e1000e de chaque machine d'essai) sans y toucher |
| virtio-gpu (`quartz-gpud`) | `0x038000` | de même : fabricant virtio vérifié avant toute écriture |
| Wi-Fi (`quartz-wifid`) | `0x01028000`, liste `10ec:b851` | pilote d'une puce, la RTL8851BE : restreint à elle |
| Wi-Fi Intel (`quartz-iwld`, 0.37.0) | `0x03028000`, liste `8086:7e40` | pilote d'une puce, l'AX211 : restreint à elle ; réclame zéro page DMA sans micrologiciel, et depuis la 0.38.0, avec, les pages que demande le fichier (469 pour `iwlwifi-ma-b0-gf-a0-89.ucode`, 472 depuis la 0.39.0 : trois pages pour les commandes de J3), sous la borne commune de 512 : ni épingle (`OP_PIN`), ni part propre à la puce, ni classe entière |

Les deux pilotes virtio gardent la classe entière : la restreindre à
`1af4:1041` et `1af4:1050` serait juste, mais n'enlève rien que le pilote
ne refuse déjà, et la limite (une carte réelle de la classe que le pilote
réclame puis laisse) est dite plus bas.

**Preuves.**

- Essais rouges d'abord (`crates/quartz-wire/tests/puce.rs`, rouges
  contre une table qui ne lisait rien) :
  `the_wireless_driver_does_not_get_a_card_of_another_maker` (une carte
  02.80.00 `8086:2723` : rien à réclamer, rien à prendre ; rouge :
  `left: Reply([3, 0, 0, 0]) right: Claim { slot: 1, address: 48 }`),
  `a_chip_right_without_a_list_is_refused_everything`,
  `an_empty_or_malformed_list_refuses_the_whole_table` (30 tables
  fausses, ligne fautive rendue), `the_table_is_bounded`, et trois
  campagnes `fuzz_` (table tirée au hasard relue exactement ; table
  abîmée lue exactement comme une lecture de référence écrite à part,
  ou refusée par les deux, droit par droit et couple par couple, la
  campagne comptant ses tables acceptées et refusées, 0.35.2 ; aucune
  fonction hors de la liste confiée).
- `services/image` : chaque droit `registry:` des manifestes est une
  classe, une puce de la table ou la liste, jamais deux fois ; le
  gestionnaire seul lit `chip_rights` ; la table est exactement la
  politique (deux droits, un couple chacun) ; le pilote Wi-Fi tient un
  seul droit, `0x01028000`, dont la liste est la seule `10ec:b851`, et
  aucun autre droit ni aucun autre service que lui (ou le témoin, dans
  les images d'essai sans lui) n'ouvre cette puce (0.35.2) ;
  les pilotes génériques gardent leur classe (rouges sur les manifestes
  de la 0.34.0).
- Sous QEMU, scénario `reseau` : le témoin tient en plus le droit d'une
  puce Ethernet absente (`registry:0x02020000`, liste `10ec:8168`) ; ni
  la carte virtio-net (`1af4:1041`) ni l'e1000e (`8086:10d3`), de la même
  classe, ne lui sont confiées, rien ne se prend à aucune des 256
  adresses du bus 0 (`witness: registry gives no card of another
  maker`). Dans chaque scénario, le droit Wi-Fi du témoin est servi comme
  droit par puce et ne trouve rien.
- Mutants : liste ignorée, table jamais lue, tenant non vérifié, numéro
  de puce ignoré, et les contrôles de l'analyse de la table
  (`scripts/mutants.py`, `scripts/mutants-services.py`).

## L4 — l'inventaire lit le matériel : corrigé

**Constat.** `quartz-inventory` tenait `acpi` et `device-root` : il
projetait la copie des tables ACPI et les pages ECAM, et parcourait
lui-même le PCI.

**Correction.** Le gestionnaire, seul à tenir ces racines, inscrit au
démarrage les fonctions PCI (adresse, classe, fabricant, périphérique),
les signatures des tables ACPI et le nombre de processeurs logiques de la
MADT, et les sert par la demande `OP_LIST` au seul droit de lister.
L'inventaire les lui demande.

**Capacités de `quartz-inventory` après correction, exactement :**

```text
caps = [receive, registry:0x1000000, log]
```

- `receive` : son point de réception ;
- `registry:0x1000000` : un point d'appel vers `devmgr`, étiquette
  « lister ». Ce droit ne réclame aucune fonction, ne prend rien, et
  aucune réponse ne porte de poignée (le client ferme et refuse celle
  qu'on lui joindrait) ;
- `log` : son journal de service.

Aucune capacité matérielle : ni `acpi`, ni `device-root`, ni `dma`, ni
`irq-root`, ni port, ni ligne d'interruption. Le service ne dépend plus de
`quartz-pci` ni de `basalte-acpi`. Ce qu'il lit encore sans le
gestionnaire : CPUID (instruction du processeur), `system_memory()` (appel
au noyau sans capacité) et le bloc de départ.

**Preuves.**

- `crates/quartz-wire/tests/registre.rs` : la liste lue par son droit
  (`the_list_right_reads_…`, `the_inventory_reads_the_list_through_its_link`),
  refusée à un pilote (`a_driver_does_not_read_the_list`), bornée
  (`the_registry_is_bounded_…`), et un gestionnaire hostile
  (`the_inventory_keeps_nothing_of_a_list_that_is_not_of_the_protocol`).
- Sous QEMU, tous les scénarios se jouent avec le manifeste ci-dessus ; le
  catalogue est le même qu'avant (scénario `entrees` : pont hôte
  `8086:29c0 class 06.00.00`, `threads = 1`, table `MCFG`), et le témoin,
  qui tient un droit de pilote, se voit refuser la liste.
- Mutants de services : liste lue par un pilote, fabricant faux, tables ou
  processeurs jamais inscrits, fonctions jamais rangées.

## Relecture de `quartz-wire`

Lus en entier : `registry`, `inventory`, `screen`, `input`, `block`,
`frames`, `wifi`, `gpu`, `journal`, `lib`. Critères : toute taille ou tout
nombre reçu est borné avant d'être rendu ; aucun chemin ne panique sur un
message hostile (ni indexation, ni arithmétique non vérifiée, ni
`unwrap` : les lints du dépôt l'interdisent, et la lecture le confirme).

| Module | Verdict |
|---|---|
| `registry` | corrigé (L3, L4) ; registres, pages DMA, plages virtio déjà bornés des deux côtés |
| `frames` | **un défaut, corrigé** (ci-dessous) ; longueur de trame bornée des deux côtés, fenêtre d'une page exactement |
| `inventory` | rien : 96 lignes de 96 octets au plus, vérifiées en entier par le client |
| `input` | rien : file de 256 événements, trois par réponse, chaque mot décodé strictement |
| `block` | rien : transfert vérifié contre le disque et la fenêtre (débordements compris), fenêtre de 4 Kio à 1 Mio, quatre clients |
| `screen` | rien : géométrie vérifiée contre la taille que le noyau dit de la mémoire |
| `gpu` | rien à corriger ; deux remarques ci-dessous |
| `wifi` | rien : réseau de 48 octets décodé strictement |
| `journal` | rien : lignes de 120 octets, reprise bornée |

**Défaut corrigé : nombre de réseaux d'un balayage.**
`frames::Client::scan_state` rendait le nombre annoncé par le pilote Wi-Fi
tel quel (tout `u64` qui tient dans un `usize`). Un client qui lit ensuite
chaque réseau suivait un pilote hostile aussi loin qu'il le disait. Essai
rouge d'abord (`the_number_of_networks_found_is_bounded` :
`left: Ok(Some(65))`, `right: Err(Malformed)`). `wifi::NETWORKS_MAX` (64,
la borne que le pilote tenait déjà pour lui-même) : le client refuse une
annonce au-delà et ne demande pas un rang au-delà, le serveur n'annonce
pas davantage, et `quartz-wifid` vérifie à la compilation que sa table
tient dans la borne.

**Remarques sans correction.**

- `gpu` : les rectangles d'une zone abîmée vont jusqu'à 65 535 sur le fil,
  au-delà de `MAX_DIM`. Sans effet : le pilote les rogne à l'écran
  (`quartz_fb::Damage::add`) avant tout transfert.
- `gpu::present` rend deux compteurs (rectangles, pixels) non bornés. Ce
  sont des mesures, qu'aucun code de Quartz n'emploie comme taille.
- `frames` : `OP_POWER_DOWN` est permis à tout tenant du point d'appel du
  pilote Wi-Fi, par conception (le service d'arrêt).

## Basalte 0.28.0

Quartz 0.33.0 épingle Basalte 0.28.0 (`b77e720`), dont l'audit de l'ABI
ferme deux portes : une projection lisible, inscriptible et exécutable à
la fois est refusée, et `memory_attach` n'ouvre la mémoire au périphérique
en écriture que si la poignée porte `WRITE`. Relu dans les services :

- aucune projection exécutable : `memory_map` n'est appelé qu'avec lire et
  écrire, ou lire (`quartz_rt::device::Region::map` et ses appelants, le
  témoin) ; `memory_protect` n'est appelé nulle part ;
- un seul `memory_attach`, dans `quartz_rt::device::attach`, appelé par le
  gestionnaire sur la part de l'arène qu'il vient de dériver avec lire,
  écrire, projeter et DMA : la poignée porte `WRITE`, le périphérique
  garde l'écriture dont il a besoin pour recevoir.

Rien à corriger. Les scénarios ont été rejoués sur ce noyau.

## Basalte 0.30.0 à 0.33.0 (Quartz 0.35.0)

Quartz 0.35.0 épingle Basalte 0.33.0 (`409cf00`). Relu dans les services :

- **Appels à échéance** (`call_until`, 0.30.0). Un service qui en appelle
  un autre n'attend plus sans fin : pilotes et inventaire vers le
  gestionnaire (5 s), relais du disque vers le pilote NVMe (10 s). Le
  noyau congédiait déjà l'appelant d'un serveur mort pendant l'appel ou
  abandonné (`PeerClosed`) ; seul un serveur **muet** (vivant, qui ne
  reçoit plus) le bloquait. Scénarios `gestionnaire-muet` et
  `disque-muet` rouges sans échéance (le témoin et les relais attendent
  jusqu'à la borne du scénario), verts avec ; `gestionnaire-mort` (le
  gestionnaire sort pour de bon au premier appel) vert dans les deux cas :
  il prouve que chaque client le dit et continue.
- **`log-read` et `stats`** (0.31.0, 0.32.0) : aucun service de Quartz
  n'en a l'usage.
- **Tables de l'IOMMU au payeur** (0.33.0, B3). Seul le gestionnaire
  appelle `memory_attach`, sur la part de l'arène qu'il vient de dériver :
  l'objet est à son compte, il paie donc les tables de chaque domaine, et
  chaque fonction n'a qu'un payeur (pas de `Busy`). Les pilotes ne paient
  aucune table. **Limite levée à la 0.36.0** : l'image épinglée du pilote
  virtio-gpu n'était pas attachée ; le pilote la prête désormais au
  gestionnaire en lecture seule (demande « épingler », `OP_PIN`), qui
  l'épingle lui-même sur son arène (l'épingle est à son compte, le même
  que la part de l'arène : un seul payeur par domaine), l'attache et la
  garde ; le pilote épingle les mêmes pages de son côté pour en lire les
  adresses (une épingle ne se transmet pas). L'épingle d'une mémoire reçue
  en lecture seule n'est ouverte à la carte qu'en lecture
  (`FLAG_LENT_WRITABLE` de Basalte) : la carte lit l'image, n'y écrit
  rien. Mesuré sous QEMU (scénario `usb`, une part de 309
  pages, unité à 3 niveaux) : 3 tables, rendues à la mort du pilote
  (`iommu: domain of 00:03.0 released, 3 tables returned to its account`) ;
  quota minimal du gestionnaire 412 Kio avec ou sans IOMMU (408 Kio avec
  IOMMU : `DMA of 309 pages NOT attached, refused`). Le quota de 1 Mio des
  manifestes laisse environ 150 pages, soit des dizaines de parts à 4 ou
  5 tables (4 niveaux sur une machine réelle, une table de plus par
  tranche de 2 Mio).
- **Domaine rendu, plus aucun accès** (0.33.0). La part du pilote meurt
  avec lui : la fonction sort de l'IOMMU. Le pilote xHCI tué par le
  scénario laissait son contrôleur en marche, et ses lectures étaient
  bloquées (`iommu: blocked read by 00:03.0 at 0xa06000`, scénario
  `usb-mort` avec l'IOMMU), puis, contrôleur seulement arrêté, une
  écriture (QEMU achève le transfert d'un clavier réveillé). Il arrête et
  remet à zéro ses contrôleurs avant de mourir de lui-même
  (`Controller::halt`) ; relancé, il les remet à zéro
  et le gestionnaire attache une part neuve. Le pilote NVMe tué
  (`disque-mort`, `partition-mort`) n'avait pas de commande en cours :
  rien de bloqué. Tous les scénarios sont rejoués avec l'IOMMU de QEMU
  (`QUARTZ_IOMMU=1`), sous KVM et sans KVM, et exigent : IOMMU en marche,
  aucune part refusée, aucun accès bloqué, et (0.35.2) le nombre exact de
  parts attachées et de domaines rendus que chaque scénario attend
  (`IOMMU_DMA` de `scripts/essai-pilotes.py` ; un scénario absent de la
  table est refusé), chaque domaine rendu après l'attache de sa fonction
  et avant celle du pilote relancé, avec au moins 3 tables. Le compte
  débité n'est pas nommé par le noyau : que ce soit celui du gestionnaire
  se lit dans le code (seul appelant de `memory_attach`), pas au journal.
- **Génération du mot de porte** (D2, 0.33.0) : interne au noyau,
  l'interface des interruptions ne change pas ; rien à adapter.

## Relecture indépendante de `a7ff40d..9d6a8b3` (Quartz 0.35.2)

Une relecture des preuves de la 0.35.0 n'établit aucun défaut grave,
mais quatre garanties écrites plus haut sans essai qui échoue quand elles
tombent, et deux remarques. Chaque point a été vérifié dans le code ;
chaque essai renforcé a été vu rouge sur une mutation que les essais de
la 0.35.1 laissaient passer.

| Point | Verdict | Ce qui change |
|---|---|---|
| 1. La campagne des tables abîmées vérifie peu | exact : huit droits tirés sur 2³², presque jamais un droit de la table ; une sous-chaîne pour preuve | chaque table abîmée est comparée, entière, à une lecture de référence écrite à part (`reference`, chaînes de la bibliothèque standard) : acceptée par les deux et identique droit par droit et couple par couple, ou refusée par les deux ; mutations de casse et de chiffres hexadécimaux qui gardent la table bien formée ; la campagne exige des tables acceptées et refusées. `Chips::list` et `Chips::rights` rendus publics pour cela. Rouge : un `0X` accepté passe les essais de la 0.35.1, pas les neufs |
| 2. L'exclusivité de la RTL8851BE n'est pas démontrée | exact : trois couples refusés, ni le nombre de couples ni la valeur du droit fixés | `the_chip_table_is_exactly_the_policy` (table entière égale à la politique), et le pilote Wi-Fi tient exactement `[0x01028000]`, liste exactement `[10ec:b851]`, aucun autre droit ni service n'ouvre la puce. Rouge : une seconde puce ajoutée à sa liste passe les essais de la 0.35.1, pas les neufs |
| 3. Le rendu des domaines IOMMU est affiché, pas exigé | exact | `IOMMU_DMA` : nombre exact de parts attachées et de domaines rendus par scénario, ordre attache, rendu, nouvelle attache, au moins 3 tables. Rouge : le journal de `usb-mort` privé de sa ligne de rendu passe le contrôle de la 0.35.1, pas le neuf. Le compte débité reste hors de portée du journal |
| 4. Les échéances ne sont pas mesurées, l'unicité pas vérifiée | exact ; de plus, inexact au CHANGELOG de la 0.35.0 : chaque relais du disque disait son silence à chaque demande (deux fois chacun dans `disque-muet`), pas une fois | chaque appelant mesure son attente à l'horloge du noyau et la dit (`does not answer after <n> ms`) ; un serveur parti a sa propre ligne (`is gone`) ; un relais ne redit plus son silence avant une réponse. Les scénarios exigent chaque ligne exactement une fois, du bon genre (muet ou parti), et une attente entre l'échéance et l'échéance plus 2,5 s. Nouveaux scénarios `gestionnaire-muet-gpu` et `gestionnaire-muet-wifi` : les pilotes virtio-gpu et Wi-Fi |
| 5. La relance du pilote Wi-Fi est une réclamation répétée | exact | essai renommé (`…_and_claims_it_again`), commentaire réduit à ce qu'il montre ; aucun scénario ne relance le pilote Wi-Fi (limite) |
| 6. L'arrêt du xHCI est mieux dit que montré | exact | l'essai sert d'abord un clavier, puis exige après `halt` : aucun emplacement, aucune adresse du pilote tenue (contextes, commandes, événements), et aucune écriture du contrôleur dans la mémoire DMA quand le clavier parle (`device_writes` du banc) |

Non couvert, et dit : une réponse **invalide** d'un serveur (autre chose
que le silence ou le départ) relève des essais de chaque protocole sur
l'hôte, pas de ces scénarios ; l'identité du compte débité des tables ;
la relance du pilote Wi-Fi ; la mort du gestionnaire au milieu d'une
lecture.

## Relecture indépendante de `9e6094f..6480983` (Quartz 0.36.0)

Aucun défaut grave, deux moyens, cinq mineurs. Chaque constat a été
vérifié dans le code, et tranché par un essai rouge d'abord quand c'était
possible.

| Constat | Verdict | Ce qui change |
|---|---|---|
| M1. `OP_PIN` ouvert à toutes les classes ; tables de l'IOMMU payées par le gestionnaire | exact : `decide` acceptait l'épingle de tout pilote tenant une fonction, et `attach_lent` (Basalte) débite les tables au propriétaire de l'épingle, le gestionnaire. Pire cas : une table de pages par page éparse, 256 pages (tout son quota) dans les 512 Mio d'un scénario | `OP_PIN` réservé à `PIN_CLASSES` (affichage, `0x038000`) ; coût compté au plus large sur les trames avant l'attache (`pin_tables`) ; toutes les épingles ensemble sous `PIN_TABLES_MAX` = 64 pages (`pin_fits`), refus dit ; l'épingle d'un rang rendue avant la suivante. Une trame illisible fait refuser l'épingle ; les tranches distinctes sont comptées, compte arrêté au-delà de la borne (relecture du correctif, m-A et m-B). Mesuré : 10 tables pour une image de 1 000 pages (relancée comprise), 15 pour 4 000, 4 pour le curseur. Scénario `gpu-tables` (borne réduite) : refus propre, pilote vivant sans image. Les faire payer au pilote demande Basalte (demande au journal) |
| M2. `ensure_cursor` avale une échéance | exact | la faute est rendue et finit le processus ; l'image n'est rendue que sur un refus. Aucun autre appel du service n'avalait `Broken` |
| m1. Réveil de trop après chaque lot | exact | sonnette `quartz_virtio_gpu::doorbell` : le réveil est évité, pas la relecture de la configuration après un appel (m-C) ; un changement arrivé pendant la relecture d'un autre est relu aussitôt (`Doorbell::settle`, D1, essai sur un modèle de deux changements) ; `gpu-repos` exige 0 interruption comptée pendant la composition (5 avant) |
| m2. Mise en place ou démontage refusés à mi-chemin | exact | carte en faute : processus fini, carte remise à zéro à la relance ; un refus avant toute commande laisse le pilote vivant sans image |
| m3. Essai du lot refusé trop faible | exact | présentation réussie avant, deux après ; essai « copie refusée, bascule faite » ; rouges sur `whole = 0`, `whole = 1` et `unsure = false` ; campagne avec refus au milieu d'un lot |
| m4. Fenêtre instable de `gpu-repos` | exact | fenêtres additionnées jusqu'à la première après la composition |
| m5. Acquittement après la notification | faux : une interruption reçue avant l'acquittement met la porte « en attente » (`GATE_PENDING`, `basalte_msg`), que `Gates::ack` signale aussitôt ; rien n'est perdu | dit en commentaire dans le pilote |

## Relecture indépendante de `6be514f` (Quartz 0.38.0, jalon J2 d'iwl)

Aucun constat grave ni moyen ; quatre mineurs, corrigés dans la 0.38.0,
essai rouge d'abord quand c'était possible.

| Constat | Verdict | Ce qui change |
|---|---|---|
| m1. Carte lue tout à un après son lancement : pas d'arrêt tenté, alors qu'elle peut continuer son DMA | exact | `ident::halt` : arrêt de la maîtrise du bus puis remise à zéro écrits à l'aveugle (sans lire-modifier-écrire), relus ensuite ; `boot::start` le joue sur `Absent`, `leave` sur toute autre erreur. Essai : carte qui disparaît après son lancement, les deux écritures exigées, « NOT given back » rendu |
| m2. Départ manqué sur un chemin d'erreur, jamais dit | exact | `boot::start` rend `Failed { cause, left }` ; le service écrit `iwl: card NOT given back, <raison>` à part de `firmware not started` ; le banc VFIO en fait un verdict à part, « CARTE NON RENDUE ». Essais : attente refusée (départ manqué), part refusée (carte non touchée, `left` vide) |
| m3. Refus « needs more than 512 DMA pages » au-delà de 120 octets, fin perdue | exact (141 octets saut compris, aux valeurs maximales) | deux lignes ; `scripts/lignes-iwl.py` (porte) compose chaque ligne du service à ses valeurs maximales, refuse une ligne de plus de `LINE_MAX` octets et une liste qui ne couvre pas chaque endroit qui écrit. Les autres services n'y sont pas : leurs lignes se composent par morceaux à travers des fonctions, une liste à la main ne suivrait pas |
| m4. Part DMA non remise à zéro avant usage | exact pour une part reprise | l'arène est mise à zéro une fois par le noyau au démarrage (Basalte v0.33.0, `kernel/src/frames.rs:114`, `write_bytes(…, 0, DMA_ARENA_BYTES)`), mais le gestionnaire n'efface pas une part rendue : elle reste à sa fonction (`Registry::claim`, `entry.placed`, `quartz-wire/src/registry.rs`), et un pilote relancé la retrouve telle que l'instance précédente l'a laissée. Le pilote Intel efface donc sa part toute entière avant d'y poser quoi que ce soit (`boot::wipe`, essai : page hors du plan relue à zéro) ; il en répond, pas le gestionnaire. Pour les autres pilotes à DMA, une part reprise garde aussi ce que l'instance précédente du même pilote y a laissé (jamais celle d'un autre pilote : la part reste à sa fonction) ; ce qu'ils en relisent n'a pas été relu ici |

Ce que seule la vraie carte tranchera (pilote Intel, jalon J2) :
- les causes d'interruption lues avec tout masqué : le pilote masque
  toutes les interruptions et scrute `CSR_INT` et les causes MSI-X ; que
  l'AX211 y pose ALIVE et la fin de l'IML ainsi masquées n'est prouvé que
  sur la carte simulée ;
- les réglages du contexte de démarrage (contexte v2, réglages de la
  périphérie, tailles des anneaux, drapeaux `RB_SIZE_4K`, `MTR_MODE`,
  `MTR_FORMAT_256B`) : relus contre Linux v7.4, jamais acceptés par une
  ROM réelle ;
- l'adresse de bus de la part DMA : le pilote donne à la carte l'adresse
  physique de sa part, l'IOMMU étant supposée en identité pour le domaine
  du pilote ; une traduction autre ferait lire à la carte une autre
  mémoire, refusée par l'IOMMU au mieux.

## Premier banc sur la vraie AX211 (2026-12-23, images de `d3cdda9`, Quartz 0.38.0)

Sujet sensible (DMA). Le banc VFIO de la seconde machine a prêté la carte
(hôte `0000:00:14.3`, CNVi, sous-système `8086:4090`) à Silex sous QEMU.

| Constat | Cause | Ce qui change (0.38.2) |
|---|---|---|
| J1 réussi : `hw rev 0x00000441`, paire « ma » B0 / « gf » A0, carte rendue | — | rien |
| J2 : `devmgr: 00:02.0 DMA of 469 pages attached`, puis `iwl: card at 00:02.0, 4 DMA pages` et `firmware not started, the DMA part does not hold the firmware` | dans `bring_up` du service, le nombre de pages des registres (16 Kio, 4 pages) était rangé sous le même nom que celui de la part DMA demandée (`pages`) : `dma()` ne projetait que 4 des 469 pages attachées. Aucune écriture hors de la part : la projection était plus PETITE que la part, et `boot` a refusé avant tout DMA. En J1 (zéro page demandée), la même faute écrivait à tort `DMA pages not given` | nom propre aux registres (`register_pages`) ; `#![deny(clippy::shadow_unrelated)]` dans le service ; scénario `wifi-intel-leurre` (droit de l'AX211 donné au rocker de QEMU, fichier d'essai de `scripts/ucode-essai.py`) : rouge sur la 0.38.1 (`devmgr: 00:03.0 DMA of 51 pages attached` puis `iwl: card at 00:03.0, 2 DMA pages`), vert ici |
| `iwl: firmware loaded up to ALIVE (J2)` écrit alors que le micrologiciel n'avait pas démarré | la ligne finale ne dépendait pas de l'issue de `load` | `load` rend l'issue ; sinon `iwl: firmware NOT loaded (J2 failed), serving none` ; le banc exige ALIVE ET la ligne finale |
| Ce que prouvait `wifi-intel-absente` | le leurre y est REFUSÉ au droit de l'AX211 : le scénario ne passait jamais par la réclamation, il prouvait seulement le refus d'une autre puce et le compte des pages du fichier | inchangé, complété par `wifi-intel-leurre` ; il vérifie aussi l'arrêt du service sans carte (`iwl: no AX211 card, stopping`, `init: iwl ended`) |
| `vfio_container_dma_map(…, 0x380000000000, 0x2000, …) = -22` | l'invité prenait la largeur physique de l'hôte (46 bits) et OVMF plaçait la fenêtre PCI 64 bits (BAR de la carte) à 0x380000000000, au-delà des 42 bits que l'IOMMU de l'hôte traduit (MGAW de `dmar0`). Sans effet sur le DMA de la carte vers la part (mémoire basse de l'invité), seulement sur un accès pair-à-pair vers ce BAR, que rien ne fait | banc : `-cpu host,…,host-phys-bits=on,host-phys-bits-limit=39` |

## Second banc sur la vraie AX211 (2026-12-23, 21:41, images de `fadd0e9`, Quartz 0.38.2)

Sujet sensible (DMA). J1 et J2 réussis :
- `iwl: card at 00:02.0, 469 DMA pages`, puis `iwl: firmware ALIVE, LMAC 89.2792367026, image loader not seen` ;
- carte rendue, QEMU arrêté sur marqueur (5 s par jalon), réseau revenu en 5 s, aucun avertissement `vfio_container_dma_map`, pas de redémarrage.

La version lue à ALIVE (`0xa67023b2`) est l'étiquette de construction du fichier : la carte a lu la part que le gestionnaire avait attachée, à l'adresse que le pilote lui avait donnée.

Les points de la section « Ce que seule la vraie carte tranchera » :

| Point | Ce que le banc a montré |
|---|---|
| Causes lues avec tout masqué | ALIVE vu ; la fin de l'IML ne l'a pas été (voir plus bas) |
| Réglages du contexte de démarrage | acceptés par la ROM réelle |
| Adresse de bus de la part | juste sous VFIO, où l'adresse de bus vaut l'adresse physique de l'invité. Pas éprouvé sous l'IOMMU de Basalte |

« image loader not seen » : le bit IML des causes MSI-X n'a pas été vu dans les 100 ms où le pilote le scrute. Linux ne s'y arrête pas non plus. ALIVE prouve que l'IML a chargé le micrologiciel. Cause probable, non vérifiée : la fonction n'est pas en mode MSI-X.

Ce banc ne prouve pas :
- les commandes d'hôte ni la radio (J3 et suite) ;
- Silex nu ;
- des départs répétés.

## J3 de `quartz-iwld` (Quartz 0.39.0) : ce qui a changé côté DMA

Sujet sensible. La carte lit désormais, en plus, des TFD de la file de
commandes et les tampons de commande qu'ils nomment, et elle écrit des
réponses dans les tampons de réception, qu'on lui redonne au fil de l'eau.

- **Part DMA** : trois pages de plus en fin de part, sous la borne de
  512 : deux pour les premiers tampons des 128 TFD (64 octets chacun),
  une pour la commande en cours. Il n'y a pas de table des comptes
  d'octets pour la file de commandes (gen2, comme Linux). Total : 472
  pages pour `iwlwifi-ma-b0-gf-a0-89.ucode`. Les pages de l'image ne sont
  pas encore réemployées après ALIVE. Le PNVM ajoute sa réserve après la
  commande en cours (ci-dessous, 477 pages en tout).
- **Ce que la carte lit** : chaque TFD nomme un ou deux tampons, tous dans
  la part : le premier tampon du TFD, et la suite de la commande dans sa
  page. Ce sont des adresses calculées par le pilote, jamais lues de la
  carte.
- **Ce que la carte rend** : un descripteur rendu doit nommer un tampon que
  la carte tient, c'est-à-dire posé dans l'anneau ET annoncé par l'indice
  d'écriture. Sinon la carte est refusée et rendue. Un tampon n'est
  redonné qu'une fois, et l'indice d'écriture n'avance que par 8. La trame
  est bornée par son tampon. Une réponse n'est copiée qu'à la taille de la
  copie du pilote, et seulement si sa séquence, son groupe et son numéro
  sont ceux de la commande en cours. Tout le reste est rendu sans être lu.
  Un tour d'anneau au plus est lu par attente, avec un sommeil entre deux
  attentes.
- **Arrêts** : `SW_ERR` ou `HW_ERR` dans `CSR_INT` ou dans les causes
  MSI-X, ou une carte qui lit tout à un, arrêtent tout. Chaque attente a
  le délai de Linux : 250 ms pour le PNVM, 2 s pour une réponse et pour
  `INIT_COMPLETE`. Tout échec rend la carte (`init::stop` : poignée de
  main de Linux, 200 ms au plus, puis `ident::leave`), ou l'arrête à
  l'aveugle (`ident::halt`) si elle a disparu. Un arrêt dit la règle
  enfreinte et ses valeurs (`init::Refusal`) : registres de cause et
  tables d'erreur du micrologiciel (lues dans la mémoire de la carte, à
  l'adresse que dit l'ALIVE, accès à la MAC tenu, avant la remise à zéro),
  descripteur rendu, ou en-tête de trame (longueur, groupe, numéro,
  séquence), et les en-têtes des quatre dernières trames. Jamais une
  charge : rien de ce qu'une trame porte au-delà de son en-tête.
- **Le plan de la part** est celui que le démarrage a vérifié contre la
  part (`boot::check`), gardé dans l'ALIVE : J3 ne le recalcule pas d'un
  autre fichier (relecture de la 0.39.0, m1). Le premier tampon d'une
  commande est fait de la copie locale, jamais relu dans la page que la
  carte peut réécrire (m4).
- **Le journal** : l'adresse MAC n'y va jamais entière. Elle est tenue
  dans un type opaque (`nvm::MacAddress`, sans `Debug` ni `Display`) : le
  journal n'en lit que les trois premiers octets (`manufacturer`, `masked` depuis la 0.39.2), et les
  six ne se lisent que par `octets_for_mac_config`, que le service
  n'appelle pas ; le `Debug` de `Ready` est écrit à la main et masque
  l'adresse (essai qui formate tout et la cherche). `scripts/lignes-iwl.py`
  refuse en plus tout accès du service aux six octets (relecture, m3).

Relecture du correctif `70f7476` (aucun grave ni moyen, quatre mineurs,
tous corrigés, essais rouges d'abord) :

- **n3, la part n'est rendue qu'après un arrêt confirmé.** Avant, après
  « card NOT given back », le service pouvait sortir (réception refusée,
  `fail(b"receive")`) : la part DMA était rendue avec la carte peut-être
  encore maîtresse du bus. Désormais :
  - `ident::leave` ne rend `Ok(Quiet)` que si la carte a dit
    `MASTER_DISABLED` après `STOP_MASTER` (Linux, `iwl_pcie_apm_stop_master`,
    se contente d'un avertissement) ; sinon `Err(Error::Master)`, après la
    remise à zéro quand même. Une carte disparue (tout à un), arrêtée à
    l'aveugle, n'est jamais confirmée. `Quiet` ne se fabrique que là.
  - Dans le service, la part montrée à la carte (dès `boot::start`) ne
    redevient libre (`part::Clear`) que sur un `Quiet`. Sinon elle reste
    tenue (`part::Shown`) et le service ne peut ni servir ni sortir sur
    une panne de réception. Ce n'est pas le type seul qui le tient
    (relecture de `b054d21`, p1 : `Clear::untouched` est appelable partout,
    `Region` n'est qu'une adresse et seule la sortie du processus rend la
    part) : après la réclamation, toute sortie passe par `part::exit`, qui
    demande un `Clear`, et `scripts/lignes-iwl.py` refuse `process_exit`
    hors de `fail`, `exit`, `claim` et `bring_up`, tout `fail` après
    `bring_up`, et `Clear::untouched` hors de `load`, `drive` et
    `basalte_main`.
  - Une part `Shown` : le pilote demande au gestionnaire de couper la
    maîtrise du bus de sa fonction (`registry::quiesce`, `OP_QUIESCE`,
    réservé au détenteur de la fonction). `devmgr` efface le bit 2 du
    registre de commande, le relit, et dit `devmgr: <bdf> bus mastering
    cut` (ou `NOT cut`). Sur un oui franc, `iwl` dit `bus mastering cut by
    the device manager, DMA part given back, exit 5` et sort en code 5,
    la part rendue avec lui. Sur tout autre réponse, `iwl` dit `bus
    mastering NOT cut (…), DMA part kept, serving none`, garde la part et
    ne sort jamais. Réception refusée : une seconde de sommeil, puis
    encore ; l'horloge refusée aussi, une attente sans échéance (un mot
    que personne ne réveille), ou, refusée elle aussi, 1 000 cessions du
    cœur par tour : jamais une boucle qui tient le processeur (relecture
    de `b054d21`, p3, `quartz_wire::delay::rest`).
  - Ce que la coupure prouve (relecture de `b054d21`, p2) : c'est la carte
    qui respecte le bit de maîtrise du bus et qui répond à sa relecture.
    Une carte défaillante mais honnête s'arrête ; une carte hostile peut
    l'ignorer et répondre « coupé ». Contre elle, la barrière est l'IOMMU,
    dont Basalte détache la part à la sortie du pilote (ci-dessous) ; sans
    IOMMU, elle atteint toute la mémoire, comme toute carte qui fait du DMA.
    L'AX211 intégrée n'a pas de pont amont qu'on puisse couper à sa place.
  - Scénarios `wifi-intel-depart` (coupure, sortie 5 ; sous l'IOMMU, le
    domaine n'est rendu qu'après la ligne de `devmgr`) et
    `wifi-intel-depart-garde` (coupure demandée pour une autre fonction,
    refusée : part gardée, pilote resté, aucun domaine rendu), sous KVM et
    avec l'IOMMU, pilote construit avec `essai-depart` (la part tenue pour
    montrée à une carte qui ne s'est pas arrêtée ; un service livré ne
    ment pas sur sa carte).
- **Ce que fait Basalte d'une part dont le pilote meurt** (lu dans Basalte
  `409cf00`, `lib/cap/src/memory.rs` `end_memory`, `kernel/src/iommu.rs`) :
  la mort du processus ferme ses poignées ; à la fin du dernier objet
  `Memory` de la part (genre `Arena`), le noyau la retire du domaine de la
  fonction (`dma_detach`), TLB de l'unité invalidée avant le retour, donc
  avant que la plage ne puisse être dérivée de nouveau. Un domaine vidé
  rend l'entrée de contexte de la fonction : elle ne retombe pas dans le
  domaine commun, tout accès lui est refusé jusqu'à sa prochaine attache.
  Les pages de l'arène ne vont jamais à l'allocateur général. Sans DMAR,
  `memory_attach` réussit sans effet : une carte encore active écrirait
  dans sa propre part de l'arène, qui ne resservira qu'à la prochaine
  réclamation de la même fonction (`restart = never` pour `iwl`).
- **n1, les tables d'erreur où le fichier les dit.** Linux v7.4 ne compare
  pas l'adresse à une plage fixe : il prend l'adresse des tables au
  fichier (TLV 55 `LMAC_DEBUG_ADDRS`, 32 octets ; TLV 54
  `UMAC_DEBUG_ADDRS`, 8 octets ; masquées de `FW_ADDR_CACHE_CONTROL`), et
  ne fait qu'avertir quand l'ALIVE en dit une autre. Ici : la longueur
  exacte est exigée (sinon le fichier est refusé), un TLV répété aussi ;
  une table n'est lue que si l'ALIVE, masqué, dit la même adresse que le
  fichier, alignée sur 4 (`init::error_table`). Sinon la ligne dit
  pourquoi (`not given by the ALIVE`, `not read (the file gives none)`,
  `not read (the file gives 0x…)`, `misaligned`, `MAC access refused`).
  Fichier 89 : LMAC `0x002F7208`, UMAC `0x0024B5C0`.
- **n2, le diagnostic filtré contre l'adresse de la carte.** Le
  micrologiciel choisit environ 80 octets que le diagnostic écrit (tables
  d'erreur, en-têtes). Avant la remise à zéro, le pilote lit les trois
  derniers octets des adresses des fusibles et de l'OTP (`nvm::address_tails`,
  jamais gardées) ; tout champ qui porte ces trois octets consécutifs, dans
  un sens ou dans l'autre, en gros ou en petit boutiste, y compris à
  cheval sur deux champs, est mis à zéro, et le nombre est dit (`N
  diagnostic fields cleared, they held the card's address`). Adresse
  illisible : `diagnostic not checked against the card's address
  (unread)`.
- **n4** : essais ajoutés pour l'accès à la MAC refusé pendant la lecture
  des tables et pendant la poignée de main, une adresse alignée mais hors
  du fichier, la raison du noyau sur `registry::take` (m2), et m5 rejoué
  à plusieurs quotas.

- **Mémoire du pilote** (constat de l'assemblage) : une entrée de l'image,
  une part DMA, des registres ou une attente que le noyau refuse faute de
  quota sont dits avec la raison du noyau, et la projection du
  micrologiciel refusée fait sortir le pilote avec le code 4. Avant, ils
  se lisaient « no firmware in the boot image » ou « DMA pages not
  given ». Seul cas muet : un quota si court que la pile manque à la
  première instruction. Le processus meurt avant tout code de Quartz, et
  `init` (Basalte) ne dit que « ended » pour `restart = never`.

Banc réel du 2026-12-24 (00:05, images de `bb03bff`, avant amendement) :
J1 et J2 réussis, ALIVE « via INT » seulement (mode INT : aucune cause
MSI-X) ; la notification du PNVM et la réponse à `INIT_EXTENDED_CFG_CMD`
sont venues ; puis « init stopped at NVM_ACCESS_COMPLETE, the card
answered out of bounds ». Carte rendue, réseau de l'hôte revenu en 5 s,
aucune adresse entière au journal. Le libellé couvrait aussi une faute du
micrologiciel : la cause n'est pas connue. Hypothèse la plus forte, non
prouvée : l'assertion « PNVM data is missing » (le pilote sonne sans
fichier PNVM). Les bornes ne sont pas desserrées ; l'arrêt est désormais
dit avec ses valeurs.

Ce que seule la vraie carte tranchera (J3) :
- que la ROM et le micrologiciel acceptent les TFD tels que posés, avec un
  ou deux tampons et le premier de 20 octets au plus. C'est relu contre
  Linux et contre la carte simulée, jamais contre la vraie carte ;
- que la notification `PNVM_INIT_COMPLETE_NTFY` vienne sans fichier PNVM,
  comme Linux le suppose : venue au banc du 2026-12-24 ; reste à savoir si
  le micrologiciel continue sans fichier ;
- que les tampons redonnés par paquets de 8, sur un anneau de 64 places
  et 32 tampons, suffisent au micrologiciel pendant l'initialisation ;
- qu'aucune notification non attendue n'arrive en rafale au point de
  retarder une réponse au-delà de 2 s ;
- dans quel registre ALIVE et les causes sont vus, et donc la raison de
  « image loader not seen » : tranché au banc du 2026-12-24, `CSR_INT`
  seul (mode INT).

Banc réel du 2026-12-24 (03:30, images de `70f7476`) : la cause est
confirmée par les tables d'erreur, lues aux adresses du fichier, égales à
celles de l'ALIVE : `UMAC error 0x2010070d (PNVM data is missing)`, `LMAC
error 0x00000071`, `CSR_INT 0x82000002`, `PNVM status 0x00050005`. La
poignée de main n'a pas été acquittée en 200 ms : normal après une faute
(Linux, même délai, la tente aussi). Carte rendue, réseau revenu en 5 s.
Le micrologiciel ne continue donc pas sans PNVM.

**Le PNVM chargé (0.39.0 amendée) : ce qui change côté DMA.**
- Le fichier arrive par l'entrée `iwl_pnvm` (`boot-entry:`), en lecture
  seule, de sa longueur exacte, comme le micrologiciel ; il est vérifié
  tout entier avant la réclamation (`pnvm::Pnvm::largest`) : TLV bornés,
  64 données et 128 Kio par partie au plus (`pnvm::BYTES_MAX`, relecture
  de `b054d21`, p6) ; mal formé, il est refusé et la raison est redite
  après l'ALIVE (relecture de `f4da7ed`, q2). Sa réserve ne peut jamais
  empêcher le micrologiciel de se charger : si la part passait 512 pages
  avec elle, seul le PNVM est écarté et dit (`PnvmPlan::SetAside`, q4) ;
  le micrologiciel se charge, J3 s'arrête comme sans PNVM.
- La réserve, celle de la plus grande partie (le SKU qui choisit ne vient
  qu'avec l'ALIVE), est comptée dans la part avant la réclamation et
  effacée avec elle au démarrage ; la partie retenue est vérifiée contre
  sa réserve avant toute copie (`Error::PnvmReserve` sinon, rien
  d'écrit ; en un bloc, exactement deux morceaux, `Error::PnvmPieces` ;
  aucune partie pour son SKU, `Error::Pnvm` : une cause par cas, q3). Le
  fichier 89 annonce `FRAGMENTED_PNVM_IMG` : un tableau de 64 adresses de
  bus en tête de réserve, chaque donnée à sa page, adresses calculées par
  le pilote dans sa part, jamais lues de la carte. Fichier de l'AX211 : 5
  pages, 477 en tout, sous la borne de 512.
- `pnvm_cfg` (adresse du tableau, taille totale) est écrit dans les
  réglages (`prph_scratch`, page 1 de la part) avant la sonnette, comme
  Linux. La carte lit donc, en plus, le tableau et les données du PNVM.
- Sans partie pour la carte, J3 n'est pas tenté : la carte est rendue
  après ALIVE (départ confirmé ou part gardée, comme ailleurs), au lieu
  d'un J3 voué à la faute.

## Journal des pilotes réseau (Quartz 0.39.2)

Sur matériel réel, le journal de `quartz-wifid`, que l'utilisateur lit dans
le Terminal, portait le nom des réseaux et les adresses entières : de quoi
situer une machine à partir d'une capture. Un nom venant de l'air y arrivait
aussi. `quartz-netd` écrivait l'adresse entière de sa carte. Désormais :
longueur du nom, trois premiers octets d'une adresse ; d'une trame EAPOL,
séquence, répétition, longueur et, pour une trame de clé, informations de
clé et compteur de rejeu.

Trois barrières, de la plus forte à la plus faible :

1. **Les types.** `quartz_wire::line::Line`, la ligne de tous les services,
   n'accepte qu'un texte du programme (`&'static [u8]`), des nombres, une
   adresse déjà masquée (`Masked`, construite à un seul endroit, qui en a
   perdu trois octets) et un texte du matériel nommé (`HardwareText` :
   modèle de disque, signature ACPI, fabricant d'écran, ligne
   d'inventaire). Un nom ou une trame passés à une ligne ne compilent pas ;
   deux exemples `compile_fail` le tiennent. `quartz-wifid`, `quartz-netd`
   et `quartz-iwld` écrivent par un seul module, qui ne reçoit aucun octet.
2. **Les essais**, joués en CI : les lignes exactes de `wifi: network`,
   `wifi: eapol` et `wifi: address`, de ce que la carte simulée entend et de
   son efuse ; le journal entier de chaque scénario.
3. **`scripts/lignes-wifi.py`** : un nombre peut encore porter un octet, et
   le script cherche ces écritures. Il lit du texte, pas des types : il
   peut en manquer.

Un `Debug` dérivé sur une adresse compile toujours (`[u8; 6]` a le sien) :
c'est le script, joué par `check.sh` et la CI, qui énumère tous les types et
refuse, pas le compilateur. Un alias d'octets n'est suivi que dans sa crate.

Les sorties `Debug` des types livrés de `crates/` et de `services/` qui
tiennent des octets sont écrites à la main, ou figurent dans la liste
motivée du script (sept : modèle de disque, souris, code de pays, files
graphiques, fabricant d'écran, signatures ACPI). La première rédaction de
la 0.39.2 l'affirmait déjà, à tort : la requête de sonde
(`quartz_rtw89::probe::Frame`), qui porte l'adresse de la carte, dérivait
`Debug` (relecture de c9dccd8, M1). Aucun service ne l'écrivait.

Limites : les trois premiers octets d'une adresse disent un constructeur ;
un client du protocole reçoit le réseau complet et doit tenir la même règle
dans son propre journal ; le balayage de `quartz-wifid` ne se joue ni en CI
ni sans carte prêtée. Le scénario `wifi`, lancé à la main avec la vraie
carte, exige maintenant la forme exacte de ces lignes ; il n'a pas été
rejoué pour cette version.

## Limites

- Levée à la 0.35.0 pour le pilote Wi-Fi : il ne voit plus que sa puce
  (L3 bis) ; depuis la 0.37.0, une puce nommée dans la table n'est plus
  donnée au droit de la classe nue. Les pilotes génériques gardent la classe entière : le pilote
  virtio-net peut réclamer une carte Ethernet réelle, qu'il reconnaît à
  son fabricant et laisse.
- Deux services à la même étiquette restent, pour le registre, le même
  demandeur. Les essais des manifestes refusent deux fois la même
  étiquette ; l'assemblage doit faire de même, et donner un numéro de
  puce distinct à chaque pilote de puce.
- La table des puces est lue une fois : la changer demande une nouvelle
  image. Un droit par puce que la table ne nomme pas n'ouvre rien, même
  si sa classe est servie.
- La mort du gestionnaire est jouée au premier appel reçu
  (`gestionnaire-mort`), pas au milieu de la lecture de l'inventaire.
- Un pilote tué par une faute ne peut pas arrêter son contrôleur : ses
  accès sont alors bloqués par l'IOMMU (et dits par le noyau) jusqu'à sa
  relance ; sans IOMMU, ils continuent dans sa part de l'arène.
- Épingles (0.36.0) : classe d'affichage seule, deux par fonction au
  plus, rendues à la réclamation suivante ; un pilote mort laisse les
  siennes attachées jusqu'à sa relance (comme sa part de l'arène). Le
  compte du gestionnaire paie leurs tables, bornées à 64 pages pour
  toutes ensemble : une image très éparse (machine longtemps allumée)
  peut être refusée, le pilote reste alors sans image. Mesuré sous QEMU
  seulement (au plus 19 tables tenues).
- Filtre de l'adresse de la carte (0.39.0) : seuls trois octets
  consécutifs, dans l'ordre ou à l'envers, sont cherchés ; une autre
  écriture (bits décalés, octets dispersés, chiffrée) passe. Il couvre le
  diagnostic d'un arrêt et, depuis la relecture de `b054d21` (p5), ce
  qu'un J3 réussi écrit en nombres choisis par le micrologiciel (état du
  PNVM, version de la NVM, adresses, chaînes ; les bandes ne sont écrites
  qu'en mots du service), et, depuis la relecture de `f4da7ed` (q1), les
  trois mots du SKU écrits après l'ALIVE (lus aux fusibles et à l'OTP à
  ce moment ; illisibles, la ligne le dit, « not checked »). Le SKU
  désigne un modèle de carte, pas un exemplaire : il n'identifie pas la
  machine. La partie du PNVM se choisit sur le SKU entier, seul ce qui
  s'écrit est filtré. Reste non filtrée la ligne de l'ALIVE de J2
  (version, état), écrite avant toute lecture de l'adresse.
- Un pilote d'`iwl` tué (panique, faute) rend sa part sans arrêt confirmé
  de la carte : c'est alors Basalte qui la retire du domaine (ci-dessus) ;
  sans IOMMU, la carte peut encore écrire dans sa part.
- Le PNVM est chargé (0.39.0 amendée) et J3 a réussi sur la vraie carte
  (banc VFIO du 2026-12-24, 04:13 : PNVM donné, état 0x00050001, NVM,
  adresse lue et écrite masquée, poignée de main acquittée, carte rendue,
  réseau revenu en 5 s). Ce banc ne prouve rien de la radio (aucune
  émission ni balayage), ni de Silex nu (VFIO sous QEMU, IOMMU de l'hôte).
- Après ce banc, la relecture de `f4da7ed` a changé des messages et un
  repli (q1 à q4 : SKU filtré, raison du refus du PNVM gardée, une cause
  par refus de pose, PNVM écarté plutôt que le micrologiciel) : le banc
  est à rejouer sur le nouveau commit.
- Trois points tenus pour acquis par la relecture, et sur quoi ils
  reposent :
  - la carte lit `pnvm_cfg` à la sonnette du PNVM, pas au démarrage :
    c'est l'ordre de Linux (`iwl_trans_pcie_ctx_info_gen3_load_pnvm`
    puis la sonnette, dans `iwl_pnvm_load`, après ALIVE), et le banc du
    2026-12-24 le confirme : réglages vides au démarrage, PNVM posé après
    ALIVE, puis `PNVM given, firmware status 0x00050001` et
    `INIT_COMPLETE` ; sans lui, « PNVM data is missing ». Ce qui n'est pas
    établi : que la carte ne relise jamais ces réglages plus tard ;
  - `rest` sans horloge n'en lit aucune : `futex_wait` de Basalte 0.33.0
    ne compare que le mot et l'échéance à 0 (`lib/cap/src/futex.rs`,
    `sys_futex_wait`), et `u64::MAX` y est `NO_DEADLINE`
    (`lib/cap/src/notify.rs`) ; établi par lecture et par l'essai de
    `quartz_wire::delay`, pas par un scénario où l'horloge est refusée ;
  - les fenêtres du micrologiciel (380 Gio) et du PNVM (384 Gio) ne se
    chevauchent pas : une entrée de l'image a une longueur sur 32 bits
    (`basalte_manifest::start::Grant::bytes: u32`), donc moins de 4 Gio,
    l'écart des deux fenêtres ; établi par lecture.
- Hors du banc VFIO de l'AX211 ci-dessus, tout est prouvé sur l'hôte et
  sous QEMU.
