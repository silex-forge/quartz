# Protocoles des pilotes : entrées et écran

Comment un client (le compositeur) parle aux pilotes de Quartz. Version 2
du protocole des entrées (Quartz 0.12.0 : la présence), version 1 de celui
de l'écran (0.11.0) et de celui de l'inventaire (0.13.0) ; deux sources
d'entrées depuis 0.14.0 (PS/2 et USB) ; journal de service depuis 0.15.0 ;
gestionnaire de périphériques, version 1, depuis 0.16.0 ;
carte graphique, version 1, depuis 0.30.0 ; accélération, version 2,
depuis 0.40.0 ([document à part](../a-venir/opale-accel.md)) ;
inventaire servi aussi par le pilote xHCI (périphériques USB) et mémoire
depuis 0.17.0 ; blocs, version 1, depuis 0.18.0 (protocole seul : aucun
pilote de disque ne le sert encore), servi par le pilote NVMe et son
relais de lecture seule depuis 0.19.0, par un relais d'écriture borné à
une partition depuis 0.20.0 ; ABI de Basalte 0.11.0 (`f033be2`).

- Crate des deux côtés : [`quartz-wire`](../../crates/quartz-wire/src/lib.rs)
  (`no_std`, sans `unsafe`, sans allocation, aucun appel au noyau ;
  dépend de `quartz-hid` et de `quartz-fb`).
- Pilotes : [`quartz-ps2d`](../../services/ps2/src/main.rs),
  [`quartz-xhcid`](../../services/xhci/src/main.rs),
  [`quartz-fbd`](../../services/fb/src/main.rs),
  [`quartz-devmgr`](../../services/devmgr/src/main.rs).
- Client de référence : [`quartz-witness`](../../services/witness/src/main.rs),
  et les deux réalisations de `Link` dans
  [`quartz-rt`](../../services/rt/src/lib.rs), à recopier.

## 1. Ce qui est commun

Un pilote est un service de Basalte qui déclare `receive` ; son client
déclare `endpoint:<pilote>`. Le client appelle (`call`), le pilote répond
aussitôt (`reply`). Basalte n'a pas de réponse différée : un pilote ne
garde jamais un appel en attente, tout ce qui est asynchrone passe par une
notification.

Un message porte quatre mots de 64 bits et au plus une poignée ; **aucun
octet** dans le tampon de messages. L'étiquette de protocole du mot `info`
(bits 16 à 47) nomme le protocole et sa version ; la réponse la répète.

| Mot | Demande | Réponse |
|---|---|---|
| 0 | opération | état (0 : servi) |
| 1 à 3 | selon l'opération, 0 sinon | selon l'opération, 0 sinon |

Chaque côté tient l'autre pour hostile :

- le pilote ne sert qu'une demande **exacte** (étiquette, opération, mots
  inutilisés à 0, nombre de poignées) ; toute autre reçoit l'état 1
  (`BAD_REQUEST`) et ne change rien ; une poignée reçue hors de propos est
  fermée ;
- le pilote reconnaît son client par l'**étiquette de sa poignée d'appel**,
  posée par `init` (le rang du service dans le manifeste) et que le client
  ne peut pas changer ;
- le client vérifie chaque mot d'une réponse avant d'en rendre quoi que ce
  soit (`Malformed` sinon, rien n'est gardé).

Qui peut appeler un pilote est écrit dans le manifeste : `endpoint:<pilote>`
n'est donné qu'au compositeur.

Échéances (0.35.0, `call_until` de Basalte 0.30.0). Un service de Quartz
qui en appelle un autre n'attend plus sans fin un serveur muet :

| Appelant | Appelé | Échéance | Pourquoi cette durée |
|---|---|---|---|
| pilotes, inventaire | gestionnaire de périphériques | 5 s (`REGISTRY_TIMEOUT_NS`) | le gestionnaire répond sans attendre aucun matériel : il lit sa table et dérive des poignées ; 5 s couvrent largement une machine chargée sans KVM |
| relais de lecture seule et relais d'écriture | pilote NVMe | 10 s (`DRIVER_TIMEOUT_NS`) | une commande du pilote est bornée à 5 s (50 000 pauses de 100 µs) avant qu'il ne tienne le contrôleur pour cassé, et le pilote, au démarrage, attend lui-même jusqu'à 5 s le gestionnaire |

À l'échéance, ou quand le noyau congédie l'appelant (serveur mort pendant
l'appel ou abandonné par `init` : `PeerClosed`), l'appelant le dit au
journal une fois : muet, `<service>: device manager does not answer after
<n> ms` (`<relais>: driver does not answer after <n> ms`), la durée
attendue mesurée par l'appelant à l'horloge du noyau ; parti, `<service>:
device manager is gone` (`<relais>: driver is gone`). Un relais retrouve le
pilote à chaque demande de ses clients (un pilote relancé est repris), et
ne redit son silence qu'après une réponse. Il continue sans ce serveur : pas de
panique, pas de nouvel essai en boucle. Le témoin et le compositeur
appellent les pilotes sans échéance : un client ordinaire choisit la
sienne.

## 2. Entrées (`quartz_wire::input`, étiquette `0x5149_0002`)

| Opération | Mots de la demande | Poignée jointe | Réponse |
|---|---|---|---|
| 1, s'abonner | 1, bits, 0, 0 | une notification, droit `SEND` | état, 0, 0, 0 |
| 2, lire | 2, 0, 0, 0 | aucune | état et nombre, puis trois événements au plus |

États : 0 servi, 1 demande refusée, 2 l'appelant n'est pas l'abonné.

**S'abonner.** Le client joint un double de sa notification et dit quels
`bits` (non nuls) y lever : il peut partager une notification entre
plusieurs pilotes. Le pilote garde **un** abonné ; un nouvel abonnement
remplace l'ancien, dont la notification est fermée. La file repart avec un
seul événement, « perdu ».

**Lire.** Mot 0 de la réponse : état dans l'octet 0, nombre d'événements
(0 à 3) dans l'octet 1, le reste à 0. Les mots 1 à 3 portent les
événements, dans l'ordre ; les mots au-delà du nombre sont nuls. Une
réponse à zéro événement dit que la file est vide.

**Réveil.** Quand il range un événement, le pilote lève les bits de
l'abonné (`notify`, qui n'attend jamais). Le client lit alors jusqu'à une
réponse vide.

**Un événement** tient dans un mot, octets petit-boutistes :

| Octet | Touche | Pointeur | Perdu | Présence |
|---|---|---|---|---|
| 0 | 1 | 2 | 3 | 4 |
| 1 | usage HID (page 0x07) | boutons tenus, bits 0 à 4 (gauche, droit, milieu, 4, 5) | 0 | bit 0 clavier, bit 1 pointeur |
| 2 | 0 relâchée, 1 enfoncée, 2 répétée | `dx`, octet bas | 0 | 0 |
| 3 | 0 | `dx`, octet haut (`i16`, positif vers la droite) | 0 | 0 |
| 4 | 0 | `dy`, octet bas | 0 | 0 |
| 5 | 0 | `dy`, octet haut (`i16`, positif **vers le haut**) | 0 | 0 |
| 6 | 0 | molette (`i8`, en crans, positif quand elle tourne **vers l'utilisateur**) | 0 | 0 |
| 7 | 0 | 0 | 0 | 0 |

Tout autre mot n'est pas un événement.

**« Perdu »** (`Event::Lost`) : l'état est perdu, touches et boutons sont à
tenir pour relâchés. C'est le premier événement de tout abonnement, ce que
devient une file qui déborde, et ce que le pilote envoie quand le clavier
perd son propre état (octet abîmé).

**Présence** (`Event::Present`, version 2) : ce que le pilote a trouvé et
sert, un clavier, un pointeur, les deux ou rien. Elle suit le « perdu » de
tout abonnement et de tout débordement, et revient seule à chaque
changement (un périphérique branché ou retiré). Un client qui écoute
plusieurs pilotes (PS/2, USB) fait le « ou » de leurs présences ; « sans
souris » se dit quand aucun n'annonce de pointeur. Un pilote dont le
contrôleur manque reste en vie et annonce « rien » : le client l'apprend
par le protocole, pas par un appel qui échoue.

**Quand la présence est dite (0.16.0).** Un pilote n'annonce aucune
présence avant d'avoir fini sa première passe : tant qu'un abonné n'a reçu
aucun événement « présent » d'un pilote, il sait qu'il ne sait pas encore,
et le premier qu'il reçoit est vrai. Le pilote PS/2 l'annonce dès que le
contrôleur est en service. Le pilote xHCI l'annonce tout de suite quand le
gestionnaire ne lui confie aucun contrôleur (« rien »), sinon quand les
ports déjà branchés sont en service et qu'un tour passe sans événement,
300 ms au moins après la mise en marche (un port met jusqu'à 100 ms à voir
ce qui y est branché) : mesuré sous QEMU, clavier et souris annoncés
0,4 à 0,5 s après la ligne `xhci: controller at …` (2,2 à 2,5 s en
0.15.0, où chaque pause d'une milliseconde en durait près de dix). Un
client n'a donc pas à attendre à l'aveugle : il attend un « présent » de
chaque source, avec une échéance de sûreté pour un pilote mort. Un
périphérique branché plus tard change la présence, comme avant. Un client de la version 1
est refusé (état 1) : pilote et client se prennent à la même révision.

**Bornes.** La file du pilote tient 256 événements. Pleine, elle est vidée
et repart de « perdu » suivi du nouvel événement : un client lent perd des
événements et le sait, le pilote ne l'attend jamais. Sans abonné, rien
n'est gardé. Le pilote sert ses interruptions avant tout appel en file, et
vide le contrôleur à chaque tour quel que soit ce qu'il a reçu : un client
qui appelle en boucle ne retarde pas le clavier.

**Pilote relancé.** Le nouveau pilote ne connaît plus son abonné et ne
peut pas le réveiller. Le client doit donc lire aussi sans réveil : une
attente à échéance (le témoin attend 200 ms au plus). Sa lecture reçoit
l'état 2 et `Client::next` se réabonne seul ; le premier événement est
« perdu ».

### Côté client

```rust
let mut client = quartz_wire::input::Client::new(BITS);
// À chaque tour, jusqu'à `None` :
match client.next(&mut link) {
    Ok(Some(event)) => { /* Key, Pointer, Lost ou Present */ }
    Ok(None) => { /* plus rien : attendre la notification, à échéance */ }
    Err(error) => { /* Link, Refused ou Malformed */ }
}
```

`link` réalise `quartz_wire::input::Link` : deux appels au noyau,
`quartz_rt::InputLink` en est le modèle.

- `call(label, words)` : `call(ep, message_info(0, 0, label, false), words)`,
  rendre les mots de la réponse.
- `call_with_notification(label, words)` : faire un double de la
  notification (`handle_duplicate(notif, SEND | TRANSFER, 0, 0)`), écrire
  son numéro (`u32`) à l'octet 256 du tampon de messages et le masque
  `SEND` (`u16`) à l'octet 272, puis
  `call(ep, message_info(0, 1, label, false), words)` ; si l'appel échoue,
  fermer le double (il n'est pas parti).

**Deux sources** (0.14.0). `quartz-ps2d` et `quartz-xhcid` parlent le même
protocole, chacun à son point d'appel (`endpoint:ps2`, `endpoint:xhci` dans
le manifeste). Le client tient un `Client` par source et **une seule
notification**, avec un bit par source (`Client::new(1)`, `Client::new(2)`) :
il attend la notification, puis lit chaque source jusqu'à `None`. Chaque
source a son « perdu » et sa présence ; ce que le bureau montre (« sans
souris ») est le « ou » des présences. Une source « perdue » ne relâche
que ses touches à elle. La présence de la source USB change en cours de
route (branchement, débranchement) : un `Present` suit. Une touche USB
tenue n'est **pas répétée** par le pilote (`Transition::Repeated` ne vient
que du clavier PS/2, qui répète lui-même) : la répétition est au client.
Le témoin (`services/witness`) est le modèle.

Vers le bureau de Jaspe (`DeviceEvent`) : `Key` donne
`Key { usage, pressed: transition != Released }` ; `Pointer` donne
`Motion { dx, dy: -dy }` s'il n'est pas nul, un `Button` par bouton qui a
changé depuis le paquet précédent (bits 0, 1, 2), puis `Wheel` ; `Lost`
donne `KeyboardLost`, et les boutons tenus sont à relâcher ; `Present`
donne `Presence`.

## 3. Écran (`quartz_wire::screen`, étiquette `0x5153_0001`)

Le pilote reçoit le tampon d'écran cédé par le noyau
(`caps = [receive, framebuffer]`). Il ne dessine pas et ne projette rien :
il confie le tampon au compositeur, et à lui seul.

| Opération | Mots de la demande | Réponse | Poignée de la réponse |
|---|---|---|---|
| 1, prendre l'écran | 1, 0, 0, 0 | état ; largeur, hauteur ; pas, format ; 0 | la mémoire du tampon |

États : 0 confié, 1 demande refusée, 2 pas d'écran à offrir, 3 confié à un
autre.

Réponse qui confie l'écran : mot 1, largeur (32 bits bas) et hauteur
(32 bits hauts), en pixels ; mot 2, pas en **octets** (32 bits bas) et
format (32 bits hauts : 0 octets rouge, vert, bleu, réservé ; 1 octets
bleu, vert, rouge, réservé). La poignée jointe est un double de la mémoire
du tampon réduit à `READ`, `WRITE` et `MAP` : le client ne peut ni le
dupliquer ni le redonner.

**À lui seul.** Le premier appelant qui demande exactement l'écran en
devient le détenteur, reconnu par l'étiquette de sa poignée d'appel. Tout
autre appelant reçoit l'état 3. Le détenteur, relancé, le reçoit de
nouveau. Le pilote ne peut pas reprendre un tampon confié (Basalte ne
retire pas une projection déjà faite, exigence QB-8) : la sûreté tient au
manifeste, qui ne donne `endpoint:fb` qu'au compositeur, et à ce
détenteur unique.

**Le client ne croit rien.** `screen::acquire` vérifie le mode annoncé
contre la taille réelle de la mémoire reçue (`handle_info`) par
`quartz_fb::Geometry::new`, et ferme la poignée d'une réponse refusée. Il
rend `Screen { geometry, handle }` ; le client projette `geometry.bytes()`
octets (`memory_map`, 512 pages au plus par appel) et y écrit par
`geometry.format().encode(argb)`.

`link` réalise `quartz_wire::screen::Link`, modèle `quartz_rt::ScreenLink` :
écrire 1 (`u64`) à l'octet 288 du tampon de messages (`BUFFER_ACCEPT`),
appeler, remettre 0 ; si le mot `info` de la réponse annonce une poignée,
la lire (`u32`) à l'octet 256 et demander sa taille à `handle_info`.

### État : servi depuis Basalte 0.7.15 (QB-15)

Jusqu'à Basalte 0.7.14 le noyau donnait le tampon d'écran **sans
`TRANSFER`** : aucun message ne pouvait l'emporter ; le pilote le
constatait, l'écrivait au journal (`fb: screen 1280x800 held but not
transferable`) et répondait l'état 2. Basalte 0.7.15 pose le droit : sans
changement de Quartz, le scénario `ecran` est vert (tampon confié au
témoin, peint, vu sur la capture de l'écran, redonné à son détenteur). Le
refus d'un second client reste prouvé sur l'hôte seulement.

## 4. Inventaire (`quartz_wire::inventory`, étiquette `0x5156_0001`)

Ce que la machine contient, en lecture seule, pour une application qui
l'affiche. Le pilote [`quartz-inventory`](../../services/inventory/src/main.rs)
(`caps = [receive, registry:0x1000000, log]`, `after = [devmgr]`) dresse
son catalogue une fois, au démarrage ; le client déclare
`endpoint:inventory`. Le pilote ne retient rien de ses appelants :
plusieurs clients peuvent lire. Depuis la 0.33.0 il ne tient **aucune
capacité matérielle** : processeurs logiques, tables ACPI et fonctions PCI
lui sont dits par le gestionnaire de périphériques (§5, « lister »).

| Opération | Mots de la demande | Réponse |
|---|---|---|
| 1, compter | 1, 0, 0, 0 | état, nombre de lignes (0 à 96), 0, 0 |
| 2, lire | 2, rang, morceau (0 à 3), 0 | mot 0 : état (octet 0), longueur de la ligne (octet 1, 0 à 96), section (octet 2) ; mots 1 à 3 : 24 octets de la ligne à partir de `24 × morceau`, petit-boutistes, zéros au-delà de la longueur |

États : 0 servi, 1 demande refusée, 2 pas de ligne à ce rang.

**Une ligne** : un libellé, une tabulation (`0x09`), une valeur ; ASCII
imprimable (`0x20` à `0x7E`) seulement, 96 octets au plus en tout. Le
pilote remplace tout autre octet par `?` et coupe une valeur trop longue.
Le client relit les morceaux nécessaires (quatre appels au plus), exige
qu'ils portent le même mot 0, une section connue, une tabulation et une
seule, et rien au-delà de la longueur : sinon `Malformed`, rien n'est
rendu. `Line::label()` et `Line::value()` rendent les deux textes.

**Sections et libellés** (le client traduit les titres ; les valeurs
s'affichent telles quelles) :

| Section | N° | Libellé | Valeur |
|---|---|---|---|
| `Processor` | 1 | `vendor` | fabricant selon CPUID, 12 caractères |
| | | `brand` | marque selon CPUID |
| | | `threads` | processeurs logiques en service d'après la MADT, en décimal |
| `Memory` | 2 | `total` | `<n> MiB` : mémoire vive de la carte du micrologiciel, un peu moins que la mémoire installée (0.17.0, `system_memory()` de Basalte 0.8.1 ; figée au démarrage) |
| | | `usable` | `<n> MiB` : ce que le noyau en distribue ; pas de mémoire libre |
| `Screen` | 3 | `mode` | `<largeur>x<hauteur> rgbx` ou `bgrx` ; seulement si le bloc de départ du service porte une géométrie (pas le cas sans `framebuffer` : le compositeur connaît son écran) |
| `Pci` | 4 | `bb:dd.f` (bus et périphérique en hexadécimal, fonction) | `vvvv:dddd class bb.ss.ii`, suivi de ` driver <nom>` quand un pilote de Quartz sait servir cette classe (cela ne dit pas qu'il tourne) |
| `Acpi` | 5 | `tables` | signatures des tables, séparées par une espace, quinze par ligne |
| `Usb` | 6 | `bb:dd.f port <n>` (le contrôleur, son port racine) | `vvvv:pppp class cc` (fabricant, produit, classe du périphérique : `00` quand ce sont ses interfaces qui la disent) ou `unknown`, puis `, keyboard`, `, mouse` ou `, keyboard and mouse` et `, driver quartz-xhcid` s'il est servi, `, no driver` s'il est laissé là, `, given up` s'il a été abandonné. **Servi par `quartz-xhcid`, à son point d'appel** (0.17.0), pas par `quartz-inventory` |
| `Storage` | 7 | — | réservé (pilotes de disque) |
| `Input` | 8 | — | réservé ; la présence d'un clavier et d'un pointeur est dite par le protocole des entrées |

Un client doit ignorer un libellé qu'il ne connaît pas et afficher une
section vide comme telle : des lignes s'ajouteront.

**Plusieurs sources (0.17.0).** Le protocole est servi par
`quartz-inventory` (processeur, mémoire, écran, PCI, ACPI : un catalogue
fixe) et par `quartz-xhcid` à son point d'appel des entrées
(`endpoint:xhci`, même étiquette `0x5156_0001`) : les périphériques USB
branchés sur les ports racine, 32 par contrôleur au plus. Le client lit
chaque source avec les mêmes `count` et `line` et met les lignes bout à
bout. Le catalogue du pilote xHCI **change** quand on branche ou retire un
périphérique : il est à jour avant chaque événement « présent », que le
client prend comme signal pour le relire ; une ligne qui manque en cours
de lecture (état 2) veut dire que la liste a changé, et se relit. Un
concentrateur paraît (`class 09 … no driver`), ce qui est branché derrière
lui non. Micrologiciel : aucune ligne tant que le noyau ne donne pas les
tables SMBIOS (exigence QB-19, annoncée pour Basalte 0.9.0).

```rust
let mut link = InventoryLink { endpoint };          // modèle : quartz_rt
for index in 0..quartz_wire::inventory::count(&mut link)? {
    let line = quartz_wire::inventory::line(&mut link, index)?;
    show(line.section, line.label(), line.value());
}
```

**Limites.** Le catalogue est celui du démarrage : un périphérique
branché ensuite n'y entre pas. Le parcours PCI part du bus 0 du segment 0
et suit les ponts : les bus d'un second pont hôte ne sont pas vus. Le
gestionnaire nomme 64 fonctions et 64 tables au plus : le reste ne paraît
pas. Sans la capacité `registry:0x1000000`, le service démarre et le dit
(`inventory: no registry capability`) : ni processeurs logiques, ni
tables, ni fonctions PCI dans son catalogue.

## 5. Gestionnaire de périphériques (`quartz_wire::registry`, étiquette `0x5152_0001`)

Depuis 0.16.0 un pilote PCI ne tient plus aucune racine du matériel.
`quartz-devmgr`, section **`[devmgr]`** du manifeste (le nom est fixé par
Basalte), est le seul à tenir `acpi`, `device-root`, `dma` et `irq-root`.
Un service déclare `registry:<droit>` : Basalte lui donne un point d'appel
vers `devmgr` dont le badge est ce droit, posé par `init` et
infalsifiable. Depuis la 0.35.0 le droit est l'un des trois que voici, et
toute autre étiquette n'obtient que l'état 3 (refusé) :

| Droit | Valeur | Ce qu'il permet |
|---|---|---|
| une classe exacte | `base << 16 \| sous-classe << 8 \| interface`, de 1 à `0xFFFFFF` | réclamer les fonctions de cette classe-là, et prendre ce qu'on a réclamé |
| une classe restreinte à des puces | `n << 24 \| classe`, numéro de puce `n` de 1 à 255 | de même, pour les seules fonctions dont le couple fabricant:périphérique est dans la liste de ce droit ; les autres ne comptent pas dans les rangs (état 2, rien) |
| lister (`RIGHT_LIST`) | `0x1000000` | lire la liste du matériel ; ne réclame rien, ne reçoit aucune poignée |

Les listes des droits par puce sont dans une table que le gestionnaire
lit à son démarrage dans l'image (`boot-entry:chip_rights`,
`quartz_wire::chips`, `services/manifests/chip_rights.txt`) ; un droit par
puce que la table ne nomme pas, ou une table absente ou mal formée,
n'ouvre rien. Une fonction est tenue par l'étiquette qui l'a réclamée : un
droit par classe et un droit par puce de la même classe ne prennent rien
l'un à l'autre. Chaque appel au gestionnaire est à échéance de 5 s
(`quartz_rt::REGISTRY_TIMEOUT_NS`, `call_until` de Basalte 0.30.0) : un
gestionnaire muet ou parti est dit au journal, une fois (`<service>:
device manager does not answer after <n> ms`, ou `… is gone`), le service
continue sans rien de lui.

| Service | Droit | Classe |
|---|---|---|
| `quartz-xhcid` | `registry:0x0c0330` | xHCI |
| `quartz-nvmed` | `registry:0x010802` | NVMe |
| `quartz-netd` | `registry:0x020000` | Ethernet |
| `quartz-wifid` | `registry:0x01028000` | réseau « autre » (Wi-Fi), puce n° 1 : RTL8851BE (`10ec:b851`) seule |
| `quartz-iwld` | `registry:0x03028000` | réseau « autre » (Wi-Fi), puce n° 3 : AX211 (`8086:7e40`) seule |
| `quartz-gpud` | `registry:0x038000` | affichage « autre » |
| `quartz-inventory` | `registry:0x1000000` | — (lister) |

Jusqu'à la 0.32.0 le droit était un masque, un bit par classe de base :
le pilote filaire et le pilote Wi-Fi tenaient tous deux `0x4`, chacun
pouvait réclamer la carte de l'autre et, le registre reconnaissant le
tenant à son étiquette, en prendre les registres et la mémoire DMA
(constat L3 de l'audit de l'assemblage du 2026-12-19). Un manifeste resté
aux masques (`0x4`, `0x1000`…) n'ouvre plus rien : ses pilotes disent
qu'ils n'ont pas de contrôleur.

| Appel | Mots | Réponse |
|---|---|---|
| réclamer (1) | `[1, classe sur 24 bits, rang, pages DMA]` | `[0, adresse \| interruption << 16, octets des registres, pages DMA]` ; `[2, 0, 0, 0]` : aucune fonction de cette classe à ce rang |
| prendre (2) | `[2, adresse, quoi, rang]` ; rang 0 sauf pour `quoi` 5 et 6 | `[0, octets, 0, 0]` et **une** poignée |
| lister (4) | `[4, quoi, rang, 0]` | `[0, mot, mot, 0]` ; `[2, 0, 0, 0]` au-delà de la dernière ligne |
| épingler (5) | `[5, adresse, rang, 0]` et **une** poignée | `[0, octets, 0, 0]` |
| montrer (7) | `[7, adresse, tuyau, adresse graphique]` ; carte allumée ouverte en écriture seulement | `[0, 0, 0, 0]` |

« Épingler » (0.36.0) ouvre à la fonction réclamée une mémoire du pilote
hors de sa part de l'arène, l'image de balayage de la carte graphique :
avec une IOMMU, la carte n'atteindrait pas sinon des pages que le pilote
lui donne. Le pilote joint un double de sa mémoire en **lecture seule**
(`registry::pin`, trait `Lend` ; il garde l'original) ; le gestionnaire
l'épingle lui-même (`memory_pin` sur son arène : l'épingle est à son
compte, comme les parts de l'arène, et une fonction n'a qu'un compte
d'IOMMU), l'attache à la fonction (`memory_attach`), en garde une poignée
par rang et répond la taille. Une épingle de Basalte ne se transmet pas :
le pilote épingle la même mémoire de son côté (sur sa part de l'arène)
pour lire les adresses de ses pages, les mêmes. Une épingle d'une mémoire
reçue en lecture seule n'ouvre la mémoire à la carte qu'en lecture. Rangs 0 et 1 seulement (`PINS` : l'image, le
curseur) ; une nouvelle épingle au même rang remplace l'ancienne, une
nouvelle réclamation les rend toutes. Une mémoire de plus de 8 192 pages
(`PIN_PAGES_MAX`, 32 Mio), une fonction que l'appelant ne tient pas, un
rang hors borne ou une poignée jointe à toute autre demande sont refusés ;
le pilote refuse une réponse dont la taille n'est pas celle de sa mémoire,
et ferme toute poignée jointe à la réponse.

« Lister » (0.33.0, droit `0x1000000` seulement) lit ce que le
gestionnaire a trouvé au démarrage, sans rien mettre en service :

| `quoi` | Mots de la réponse |
|---|---|
| 1, fonction PCI de ce rang (64 au plus) | `adresse \| classe << 16`, puis `fabricant \| périphérique << 16` |
| 2, table ACPI de ce rang (64 au plus) | signature, quatre octets, le premier aux bits bas ; puis 0 |
| 3, processeurs logiques en service (rang 0) | leur nombre d'après la MADT, 4 096 au plus ; puis 0 ; état 2 sans MADT |

Le client (`registry::function`, `table`, `processors`) refuse un mot qui
dépasse sa largeur, un nombre de processeurs au-delà de la borne, un mot
de trop et toute poignée jointe. La signature d'une table vient du
micrologiciel : `quartz-inventory` en remplace les octets non imprimables.

`adresse` est `bus << 8 | périphérique << 3 | fonction` ; `interruption`
vaut 0 (aucune : le pilote relit à échéance), 1 (MSI) ou 2 (MSI-X) ;
`quoi` vaut 1 (registres : le premier BAR de mémoire, 16 Mio au plus,
droits lire, écrire, projeter), 2 (la part de l'arène DMA, 512 pages au
plus, droits lire, écrire, projeter, DMA ; une réclamation de zéro page,
depuis la 0.37.0, sert un pilote sans DMA : sa part est vide et la prendre
rend l'état 2) ou 3 (l'interruption, droit
recevoir seul : lier et acquitter). États de refus : 1 requête mal formée,
3 refusé (étiquette qui n'est pas un droit, classe qui n'est pas celle du
droit, fonction que l'appelant n'a pas réclamée, liste demandée par un
pilote), 4 arène épuisée ou taille
différente de celle de la première réclamation, ou fonction réclamée trop souvent, 5 le
matériel n'a pas pu être confié.

**Une fonction ne se réclame que seize fois, à un même droit, par fenêtre de 10 s** (0.49.0,
`CLAIMS_MAX`, `CLAIMS_NS`). Réclamer remet la carte en service sur le fil qui répond à tous, et
écrit une ligne au journal. Au-delà, l'état 4, **sans rien changer** : le détenteur garde sa
fonction telle qu'elle est, et n'a rien coûté de plus qu'une question. Le compte est celui de la
fonction et du droit : qui tient plusieurs fonctions a seize réclamations pour chacune, et deux
droits par puce qui nomment la même puce, seul cas où deux droits voient une même fonction, ne
s'épuisent pas l'un l'autre. Quatre droits au plus sont comptés en même temps (`TALLIES`) ; un
cinquième est refusé jusqu'à la fin d'une fenêtre. Une mise en service qui échoue compte aussi ;
un refus, non. La fenêtre s'ouvre à la première demande comptée, quelle que soit sa sorte (0.50.0),
elle ne glisse pas : au plus
trente-deux de suite, à cheval sur deux. Sans horloge, elle ne finit pas. Un pilote réclame une
fois par démarrage, et les manifestes de ce dépôt n'en permettent pas plus de cinq en 30 s : aucun
n'approche la borne. Un manifeste où plus de quatre droits nommeraient la même puce y perdrait :
le cinquième serait refusé sans avoir rien réclamé. 

**Prendre, couper la maîtrise du bus et épingler se comptent dans la même fenêtre** (0.50.0) : au plus
256 prises, toutes sortes confondues (`TAKES_MAX`), 16 coupures (`QUIESCES_MAX`) et 64 épingles, tous
rangs confondus (`PINNINGS_MAX`), par fonction et par droit ; au-delà, l'état 4, sans rien changer :
l'épingle d'avant reste, la fenêtre de l'hôte n'est pas perdue. Seule une demande que le registre
accepte compte ; réclamer de nouveau ne rend rien. Une carte confie moins de seize choses par
réclamation, et un pilote ne coupe qu'une fois. **Limite** : le pilote virtio-gpu épingle à chaque
changement de définition ; les 64 comptent aussi l'image de départ et celle du curseur, donc le refus
peut venir avant le soixante-cinquième changement en 10 s ; il reste alors sans image jusqu'au suivant.
Mesuré sous QEMU, l'appel vu du pilote, sans puis avec IOMMU : prendre les registres 21 et 22 us, la
mémoire DMA 205 us et 2,4 ms, couper le bus 72 et 77 us, épingler 8 192 pages 4,8 et 17,7 ms.
**La somme** : à ces durées, sous l'IOMMU, une fonction coûte au plus 256 × 2,4 + 64 × 17,7 + 16 × 0,08 ms,
soit 1,75 s par droit et par fenêtre de 10 s, plus seize réclamations (2,2 s aux durées de la passe la
plus lente) ; les comptes de deux fenêtres
peuvent se dépenser l'un juste après l'autre. Les fonctions (64) et les droits comptés par fonction (4)
sont en nombre fini, donc la somme aussi, mais aucun budget commun ne la limite. **Ne sont pas
bornés** : les demandes refusées et celles qui ne coûtent qu'une réponse (compter, demander où sont les
structures virtio). Sous QEMU, un pilote qui en fait sans cesse laisse à un tiers un peu plus de la moitié
de son débit ; ce n'est qu'une observation, rien ne garantit cette part.

En réclamant, le gestionnaire valide le décodage de la mémoire et la
maîtrise du bus de la fonction, coupe sa ligne héritée, crée un vecteur et
programme la table MSI-X ou la capacité MSI. Le pilote ne voit donc **ni
un espace de configuration PCI, ni les registres d'une autre fonction, ni
la mémoire DMA d'un autre pilote, ni le message MSI** ; il ne choisit pas
son vecteur. Une fonction appartient au droit de sa classe : son pilote
peut la réclamer de nouveau (pilote relancé) et retrouve la même part de
l'arène, avec une interruption neuve. Deux services qui tiendraient la
même étiquette seraient, pour le registre, le même demandeur. Une puce
qu'un droit par puce nomme est réservée à ce droit : le droit de la classe
nue ne la compte ni ne la prend (0.37.0).

**Carte d'affichage allumée (0.44.0).** Une carte que le micrologiciel a
allumée est adoptée telle quelle : `quoi` 1 y rend l'état 2, et ses registres se
prennent par suites de pages, `quoi` 5, rang de 0 à 6 (`DISPLAY_RUNS` : pages
`0x43`-`0x45`, `0x51`, `0x60`-`0x63`, `0x70`-`0x73`, `0x78`, `0x108`, `0x138`),
droits lire et projeter seulement. Un gestionnaire **d'essai** peut l'ouvrir en
écriture (`Registry::open`) pour un droit par puce ; alors, et seulement alors :

| `quoi` | Rang | Ce qui est confié |
|---|---|---|
| 8 | 0 | la porte de l'écran, un point d'appel (appeler seulement ; ni doubler, ni passer) (0.48.0) |

La table d'adresses ne se prête plus (`quoi` 6 retiré en 0.45.0) : le gestionnaire la
lit, y pose les entrées des deux images et les en retire. Quatre demandes portent sur
l'écran. **Elles ne se font qu'à sa porte** (0.48.0 ; le registre des cartes les refuse, état 1),
où un fil à part du gestionnaire répond : l'écran ne fait attendre que son pilote. La poignée
porte le numéro de la réclamation ; seule la première depuis le démarrage est servie. La carte
réclamée de nouveau, la réclamation est accordée sans attendre que l'écran soit rendu ; toute
demande envoyée après cette réponse, à une porte ancienne ou neuve, est refusée. Une demande déjà
engagée à l'ancienne porte l'est aussi, sauf si le fil a relu le compte des réclamations avant que
celle-ci n'y soit : elle a réussi avant la réclamation, même si sa réponse arrive après, et ce
qu'elle a prêté est repris au tour suivant. Elle ne donne jamais rien au nouveau demandeur. Les
quatre viennent avec l'empreinte de ce que le pilote a compris de l'écran et de la mémoire volée, et de la place des images qui s'en déduit (`takeover::decision`) :

| Demande | Mots | Réponse |
|---|---|---|
| emprunter | `OP_BORROW` (7), adresse, décision, 0 | état, octets, 0, 0 et une poignée |
| montrer | `OP_SHOW` (8), adresse, décision, rang 0 ou 1 | état, 0, 0, 0 |
| garder | `OP_RENEW` (9), adresse, décision, 0 | état, 0, 0, 0 |
| rendre | `OP_RETURN` (10), adresse, décision, 0 | état, 0, 0, 0 |

Emprunter donne les pixels des deux images, effacés (lire, écrire, projeter). La poignée est révocable (0.46.0) : elle se projette avec
`ACCESS_REVOCABLE`, et le pilote retire sa projection avant de demander « rendre » ; y toucher
après la reprise par le noyau le tue. C'est refusé
(état 5 ; 6, `STATUS_OWED`, si la table a déjà été touchée : « rendre » est alors à demander)
tant que `PAGES_PROVEN_FREE` est faux, si la décision n'est pas celle du
gestionnaire, si le noyau ne dit pas le DMA de la carte traduit, si l'écran ne se
rafraîchit pas assez vite, ou si la place de la mémoire volée ou une entrée a changé. Le
pilote ne nomme aucune adresse : le gestionnaire seul sait où est l'image d'un rang, et
écrit l'adresse du plan principal du tuyau qu'il a vu allumé.

**Un seul état du prêt** (`takeover::Loan`, dont la table est en tête du fichier) dit ce qui
est admis. **Le prêt court pour deux secondes** (`TENURE_NS`), que chaque demande accordée
renouvelle ; un pilote sans image nouvelle garde l'écran par `OP_RENEW` (`RENEW_NS`, 500 ms),
qui n'écrit aucun registre. Passé ce délai, sur une demande refusée par cette machine, si la
carte est réclamée de nouveau, ou si les images n'ont pas pu être remises, le gestionnaire
commence à rendre : remontrer l'image du micrologiciel si l'une des nôtres a pu l'être, la
voir balayée **dans tous les cas**, reprendre les deux images au pilote (`memory_revoke`, tenté dès
le premier essai, réussi ou non), les effacer et relire chaque mot (par tranches de 256 Kio : refusé tant qu'il en reste, « rendre » se redemande), puis rendre la table ; dix essais comptés au plus, à 200 ms
au moins l'un de l'autre, quoi que le pilote redemande (sans horloge, ils ne sont pas comptés, et c'est l'attente du noyau qui fait l'écart : si elle manque aussi, rien n'est redemandé).
Si l'écran n'est pas revenu au dernier, il efface quand même les images, si elles sont reprises (dette D12 : ce qui peut en rester). « Rendre » n'est accordé qu'une fois tout cela fait ; abandonné, il est refusé pour
toujours. « Montrer » l'est quand le gestionnaire a vu la carte prendre l'image et son compteur
avancer (un rafraîchissement d'attente, sinon un budget de 250 ms) ; « garder », si le compteur a
avancé depuis le dernier accord, attendu de même. Ni l'une ni l'autre, ni un emprunt, si
l'échéance passe pendant l'examen ou si une seule lecture de l'heure y manque ; « rendre »,
une fois acquis, reste accordé (`takeover::granted`).
Un second emprunt est refusé sans toucher au premier.
Une carte ne s'ouvre qu'une fois, par un gestionnaire
qui n'a pas été relancé. La page de ce registre ne se prête pas : elle porte aussi le
transcodeur et des moteurs qui exécutent une liste d'écritures lue en mémoire. Un refus
ou une réponse perdue ne prouve pas que rien n'a été écrit.

Sinon, l'état 2. Une nouvelle réclamation referme tout, mais ne reprend pas les
poignées déjà confiées.

**Une reprise est attendue deux secondes** (0.49.0, `RECALL_NS`). `memory_revoke` ne
s'abandonne pas : le noyau défait les projections du pilote par passes jusqu'à la dernière, et
leur nombre est à la main du pilote, dans son quota. L'appel se fait donc sur un troisième fil,
qui ne fait que cela ; celui de l'écran attend sa fin, deux secondes au plus. S'il la voit, la
suite est celle d'avant. Sinon l'essai est manqué, comme si le noyau avait refusé : rien n'est
effacé, la table n'est pas rendue, rien n'est reprêté. L'essai suivant remontre d'abord l'image
du micrologiciel, puis attend **la même reprise**, jamais une seconde. Au dixième, le prêt est
abandonné et le journal le dit : rien n'est reprêté jusqu'au redémarrage.
**Les images, elles, restent dues** (0.50.0, `State::Owing`) : le fil de l'écran les redemande, à
200 ms au moins d'une demande à l'autre, sans fin, et sans attendre la reprise : il regarde si elle est
finie. Si elle seule manquait, il confirme d'abord l'écran à chaque fois, ce qui peut le retenir jusqu'à
250 ms, le budget de la carte ; et rien ne redit la dette au journal d'ici la fin. Finie, elles sont effacées et relues, tranche par tranche, et le journal le dit. Si la reprise
seule manquait, l'écran du micrologiciel est relu à chaque fois sans jamais être réécrit, et la table est
rendue à la fin, journal compris ; si l'écran n'était pas confirmé, ou ne l'est plus, il est perdu et ni lui
ni la table ne sont plus touchés. Jusque-là, l'ancien détenteur garde les projections que le noyau n'a
pas encore défaites, sans pouvoir en faire d'autres. Si le gestionnaire meurt avant, personne
n'efface plus, et son successeur ne prête rien. La poignée d'une reprise en cours n'est jamais rendue.

Le fil de l'écran, donc le retour du micrologiciel, n'est jamais retenu plus de deux secondes par
une reprise. L'ensemble l'est par dix essais : 20 s d'attente, 2 s d'écart, et dix budgets de
la carte. Sans horloge, rien ne mesure ces deux secondes : la reprise n'est pas attendue, elle est
seulement regardée à chaque essai. Si l'attente de 200 ms entre deux essais manque elle aussi, l'essai
n'a pas lieu et n'est pas compté (`Event::Unrested`) : le premier est toujours fait, aucun autre
ne l'est avant que l'heure ou l'attente reviennent. L'heure revenue seule, le suivant se compte
200 ms après elle ; l'écran, lui, ne se confirme pas sans attendre.

```rust
let claim = registry::claim(&mut link, 0x0C_03_30, 0, PAGES)?;   // Ok(None) : aucun
let registers = registry::take(&mut link, &claim, What::Registers)?;
let dma = registry::take(&mut link, &claim, What::Dma)?;
let irq = registry::take(&mut link, &claim, What::Interrupt)?;   // si claim.interrupt != Polled
```

**Fonctions virtio modernes (0.21.0).** Une fonction virtio moderne
(vendeur `0x1AF4`) range ses structures où ses capacités PCI le disent,
souvent hors du premier BAR (BAR 4 pour la virtio-net de QEMU). Le
gestionnaire les lit (`quartz_virtio::transport::locate`, qui refuse une
structure qui recouvre la table MSI-X), exige qu'elles soient toutes dans
un même BAR, confie ce BAR pour registres, et répond à une troisième
demande :

| Demande | Mots | Réponse |
|---|---|---|
| décrire virtio | `OP_VIRTIO` (3), adresse, partie (1 commune, 2 notifications, 3 état d'interruption, 4 configuration propre), 0 | état, décalage, longueur, multiplicateur (notifications seulement) |

Une fonction qui n'est pas virtio moderne répond `STATUS_NONE` : le
pilote passe à la suivante de la même classe. Chaque plage est vérifiée
deux fois contre les registres annoncés, par le gestionnaire avant de la
garder (`Registry::claimed_virtio`) et par le pilote en la recevant
(`registry::virtio`). Le pilote n'a toujours pas l'espace de
configuration.

**Écarts restants, dits.**

- **Une carte Ethernet qui n'est pas virtio est réclamée quand même** par
  le pilote virtio-net, le temps de savoir qu'elle ne l'est pas : elle
  reste à son droit, avec sa part de l'arène, et en service.
- **IOMMU (QB-7), depuis la 0.29.0.** La part de l'arène confiée à un
  pilote est ouverte à sa seule fonction (`memory_attach` de Basalte
  0.18.0) : avec une IOMMU Intel, la part borne aussi le matériel. Sans
  IOMMU, un contrôleur qui fait de la DMA écrit où il veut.
- **Droit par classe exacte**, pas par fabricant ni par fonction : le
  pilote Wi-Fi peut réclamer toute fonction de classe 02.80.00, même
  d'une puce qu'il ne sait pas servir (il la reconnaît à ses registres et
  la laisse), et le pilote virtio-net toute carte Ethernet. Un seul
  pilote par classe.
- **Registres : le premier BAR entier.** Une table MSI-X logée dans ce
  BAR reste donc inscriptible par le pilote (c'est le cas du contrôleur
  des scénarios) : il peut perdre sa propre interruption ou faire lever à
  tort le vecteur d'un autre (sans remappage des interruptions, tout
  contrôleur qui fait de la DMA le peut aussi) ; il ne peut pas recevoir
  l'interruption d'un autre, le noyau ne livrant un vecteur qu'à qui le
  tient.
- **Rien n'est repris à un pilote mort** : la fonction reste à son droit
  et l'arène n'est jamais rendue (512 pages par fonction au plus, 64
  fonctions connues au plus).
- **Si `devmgr` meurt**, `init` le relance avec un registre vide : les
  pilotes en vie gardent ce qu'ils tiennent, et un pilote relancé ensuite
  reçoit la même part de l'arène seulement si les pilotes réclament dans
  le même ordre qu'avant. Non joué en scénario.
- **La liste est celle du démarrage du gestionnaire** : si `devmgr`
  meurt pendant que `quartz-inventory` la lit, l'appel échoue, le service
  s'arrête (`inventory: FAILED registry`) et `init` le relance. Non joué
  en scénario.
- Parcours PCI du démarrage : pas de branchement à chaud, segment 0 et
  bus du premier pont hôte.

## 6. Blocs (`quartz_wire::block`, étiquette `0x5142_0001`)

Lire et écrire un disque par blocs entiers. **État en 0.19.0 : servi sous
QEMU par le pilote NVMe (`quartz-nvmed`) et, pour tout client ordinaire,
par le relais de lecture seule (`quartz-diskd`, section `[disk]`,
`endpoint:disk`). Rien sur matériel réel.** Le format des messages n'a pas
changé depuis 0.18.0.

Les données ne passent pas par les messages : le client confie une fois
au pilote une **fenêtre**, une mémoire à lui (4 Kio à 1 Mio, pages
entières, poignée jointe à la demande, droits lire et écrire, que le
pilote projette). Chaque lecture en remplit une partie, chaque écriture
en part.

| Demande | Mots | Poignée | Réponse |
|---|---|---|---|
| 1, décrire | 1, 0, 0, 0 | — | état, `taille du bloc \| drapeaux << 32`, nombre de blocs, 0 |
| 2, confier la fenêtre | 2, 0, 0, 0 | la mémoire | état, octets de la fenêtre, 0, 0 |
| 3, lire | 3, premier bloc, blocs, décalage dans la fenêtre | — | état, 0, 0, 0 |
| 4, écrire | 4, premier bloc, blocs, décalage | — | état, 0, 0, 0 |
| 5, vider les caches du disque | 5, 0, 0, 0 | — | état, 0, 0, 0 |
| 6, reprendre la fenêtre | 6, 0, 0, 0 | — | état, 0, 0, 0 |

États : 0 servi ; 1 demande refusée ; 2 blocs hors du disque, ou aucun
bloc ; 3 pas de fenêtre, ou transfert qui n'y tient pas ; 4 **lecture
seule** ; 5 le disque a refusé ou n'a pas répondu ; 6 trop de clients, ou
fenêtre tenue par un autre. Taille du bloc : 512, 1 024, 2 048 ou 4 096
octets. Drapeau 1 : ce point d'appel permet d'écrire. Le décalage est un
multiple de 512. Une demande est servie en entier avant sa réponse ; une
lecture refusée ou en échec laisse dans la fenêtre un contenu quelconque.
Une fenêtre confiée de nouveau remplace la précédente.

**Lecture seule par défaut.** Le droit d'écrire n'est pas un mot du
message, que le client pourrait forger : c'est le point d'appel. Le pilote
du disque sert lecture et écriture à qui tient **son** point d'appel
(`endpoint:<pilote>`), que le manifeste ne donne à personne d'autre qu'au
**relais** (`quartz-diskd`), un processus à part. Le relais sert à ses
propres clients le même protocole avec un `block::Server` construit en
lecture seule : il répond lui-même l'état 4 à écrire et à vider, avant
tout autre examen, ne décrit jamais le drapeau d'écriture, et ne demande
au pilote que décrire, confier et lire (aucun code du relais n'envoie une
écriture). Un client ordinaire reçoit du manifeste le point d'appel du
relais : aucun de ses messages n'atteint l'écriture. Écrire demande deux
choses, visibles et distinctes : un pilote construit avec la
fonctionnalité `ecriture` (le pilote livré ne l'a pas : il refuse lui
aussi par l'état 4, et le code qui écrit n'est pas dans son binaire), et
une ligne de manifeste qui donne à un service nommé le point d'appel du
pilote lui-même. Aucun manifeste livré ne le fait ; `partition.silex` le
donne aux deux relais seulement.

**Écriture bornée à une partition (0.20.0).** Le seul service qui écrive
pour un client est le relais d'écriture **`quartz-partd`** (section
`[partition]`, `caps = [receive, endpoint:nvme, log]`, `after = [nvme]`),
un processus séparé du pilote et du relais de lecture seule. Il lit
lui-même la table GPT par le pilote, avec `gres-gpt` (Grès) : en-tête au
bloc 1, révision 1.0, sommes de l'en-tête et des entrées, bornes contre la
taille du disque, chaque entrée dans la zone utilisable, aucune paire de
partitions qui se chevauchent ; il n'accorde rien si la partition du type
« Silex — essai » `8E0FB31F-03CD-42C8-B7E6-420B8F9DD880` **et** de
l'identifiant unique `270F876C-8DDC-4754-B653-9728C30EC9F6` n'y est pas
une fois exactement. Une partition qui porte l'identifiant mais un autre
type, ou une table dont une seule entrée déborde sur sa voisine (sommes
refaites), est refusée :

```text
partition: 4096 blocks of 512 bytes from block 4096, granted for writing
partition: nothing granted, no test partition in the table
partition: nothing granted, partitions overlap
```

À ses clients il sert le protocole des blocs pour un disque qui **est** la
partition : le bloc 0 du client est le premier de la partition, le nombre
de blocs décrit est le sien, et `block::Server` refuse (état 2) tout ce
qui en sort. Chaque morceau envoyé au pilote est traduit par
`Partition::absolute`, qui refuse de nouveau tout dépassement et tout
débordement du calcul : le pilote ne reçoit jamais une adresse venue d'un
client, seulement celles que le relais a calculées dans la partition. Un
pilote relancé est retrouvé, la table **relue**, la même partition
exigée, l'opération rejouée une fois. Si le pilote n'est pas construit
avec `ecriture`, la partition est servie en lecture seule. Tables de
128 à 512 octets par entrée, secteurs de 512 ou 4 096 octets ; un disque
à blocs de 1 024 ou 2 048 octets n'a pas de partition accordée.

Vider (`flush`) est transmis au pilote, qui envoie la commande NVMe
`Flush` ; que le cache du disque soit réellement écrit sur le support
**n'est pas prouvé** : QEMU répond sans qu'on puisse l'observer.

Le relais sert **quatre clients à la fois**, chacun avec sa fenêtre et
reconnu par l'étiquette de son point d'appel ; un cinquième reçoit l'état
6. Un client relancé garde son étiquette : sa nouvelle fenêtre remplace
l'ancienne. **Un client mort** sans reprendre sa fenêtre est reconnu
(0.20.0, Basalte 0.11.0) : la mémoire d'un processus mort rend
`PeerClosed` à tout usage neuf ; les relais l'éprouvent par un double de
la poignée (aussitôt refermé) avant chaque fenêtre confiée, après une
réponse qui ne trouve plus son appelant, et toutes les secondes sans
appel tant qu'ils tiennent des fenêtres ; ils défont alors la projection,
ferment la poignée et rendent la place (`block::Server::forget`) :

```text
partition: caller gone before its answer
partition: client gone, its window released
disk: client gone, its window released
```

Une écriture en cours quand son client meurt est menée à son terme : la
projection déjà faite garde ses pages, les blocs écrits sont ceux que le
client avait posés. Le relais tient auprès du pilote une
fenêtre à lui (128 Kio) : une lecture y passe puis est recopiée dans celle
du client, une copie de plus. Un pilote relancé a oublié cette fenêtre :
le relais la confie de nouveau et rejoue la lecture, une fois ; le client
ne voit qu'une lecture plus longue. Le relais transmet aussi au pilote les
demandes d'inventaire (§ 4) : la ligne du disque (section 7) se lit à
`endpoint:disk`.

(0.18.0 décrivait un relais qui transmettait les messages, `block::ReadOnly`,
un client à la fois : jamais servi, retiré en 0.19.0.)

```rust
let mut disk = block::Client::open(&mut link)?;      // géométrie, drapeau
disk.attach(&mut link, window_handle, 64 * 1024)?;   // la fenêtre
let span = disk.read(&mut link, lba, 8, 0)?;         // 8 blocs au début de la fenêtre
// les octets sont dans la fenêtre, de span.offset à span.offset + span.bytes
```

`block::Client::write` et `flush` refusent sans appeler quand la
description ne porte pas le drapeau. `link` réalise `block::Link`
(`call(label, mots, Option<poignée>)`) ; le modèle est
`quartz_rt::block::BlockLink`, à recopier comme les autres au-dessus de
son propre `basalte-sys`.

**Le pilote NVMe** (`quartz-nvmed`, section `[nvme]`,
`caps = [receive, registry:0x010802, log]`, `after = [devmgr]`) réclame au
gestionnaire le premier contrôleur de classe `01.08.02`, le met en service
sans interruption (une commande à la fois, attendue en relisant la file
des réponses), et sert l'espace de noms 1 : blocs de 512 à 4 096 octets
sans métadonnées, 128 Kio par commande au plus (moins si le contrôleur le
demande), demandes plus longues découpées. Au départ il écrit, sans rien
du contenu du disque :

```text
nvme: controller at 00:03.0, QEMU NVMe Ctrl
nvme: 16384 blocks of 512 bytes, 8 MiB, read-only
nvme: block 0 read, boot signature present
nvme: GPT header present
```

Ce sont les quatre lignes à relever au premier essai sur une machine
réelle, où le pilote ne fait que cela et servir des lectures. Un
contrôleur qui répond faux, se tait ou se dit en panne finit le
processus : relancé, le pilote remet le contrôleur à zéro.

## 7. Trames (`quartz_wire::frames`, étiquette `0x514E_0001`)

Une carte réseau Ethernet confiée à **un seul** client. Les trames ne
passent pas par les messages : le client confie une fois au pilote une
fenêtre d'une page, une mémoire à lui ; la trame à émettre est posée à
l'octet 0, la trame reçue est rendue à l'octet 2048.

| Demande | Mots | Poignée | Réponse |
|---|---|---|---|
| décrire | `OP_INFO` (1), 0, 0, 0 | — | état, adresse de la carte (6 octets bas, petit-boutiste), drapeaux (bit 0 : lien établi), 0 |
| confier la fenêtre | `OP_ATTACH` (2), 0, 0, 0 | la mémoire (4 096 octets exactement) | état, octets, 0, 0 |
| émettre | `OP_SEND` (3), octets (14 à 1 514), 0, 0 | — | état (`STATUS_FULL` : file pleine, réessayer) |
| recevoir | `OP_RECEIVE` (4), 0, 0, 0 | — | état, octets (0 : rien), encore (0 ou 1), 0 |
| reprendre la fenêtre | `OP_DETACH` (5), 0, 0, 0 | — | état |

Le premier client qui confie sa fenêtre tient la carte jusqu'à ce qu'il
la rende ou meure (le pilote le voit en une seconde au plus : sa mémoire
rend `PeerClosed`) ; tout autre est refusé (`STATUS_BUSY`), et émettre,
recevoir ou reprendre sans tenir la carte est refusé (`STATUS_NO_WINDOW`).
Qui tient le point d'appel du pilote peut lire et écrire tout le trafic :
le manifeste ne le donne qu'au gestionnaire de réseau. Émettre n'attend
pas la carte ; recevoir rend une trame au plus. Le pilote ne prend pas
d'interruption : il relit ses files à chaque appel, et le client appelle
assez souvent (le gestionnaire de réseau, à chaque tour).

**Carte Wi-Fi** (0.26.0) : `OP_INFO` porte alors le drapeau `FLAG_WIFI`
(bit 1), le lien (bit 0) ne valant qu'une fois associé. Sept demandes de
plus, refusées (`STATUS_BAD_REQUEST`) par une carte Ethernet et
(`STATUS_NO_WINDOW`) à qui ne tient pas la carte :

| Demande | Mots | Réponse |
|---|---|---|
| balayer | `OP_SCAN` (6), 0, 0, 0 | état (`STATUS_FULL` : balayage refusé, associé) ; le pilote rend la main balayage fini |
| état du balayage | `OP_SCAN_STATE` (7), 0, 0, 0 | état, fini (0 ou 1), nombre de réseaux, 0 |
| un réseau | `OP_SCAN_RESULT` (8), indice, 0, 0 | état, 48 octets (`wifi::Bss` à l'octet 2048 de la fenêtre), 0, 0 |
| s'associer | `OP_ASSOCIATE` (9), 0, 0, 0 | état ; le réseau (`wifi::Bss`, 48 octets) est posé à l'octet 0 |
| état de l'association | `OP_ASSOCIATION` (10), 0, 0, 0 | état, `Association` (0 libre, 1 en cours, 2 associé, 3 échec), 0, 0 |
| quitter | `OP_DISASSOCIATE` (11), 0, 0, 0 | état |
| poser les clés | `OP_KEYS` (12), 16, 16, indice du groupe (1 à 3) | état ; clé de la paire puis du groupe à l'octet 0, effacées de la fenêtre par le client |
| éteindre la carte | `OP_POWER_DOWN` (13), 0, 0, 0 | état, une fois le DMA arrêté et la MAC éteinte ; permise à tout tenant du point d'appel (0.28.0, le bureau avant l'arrêt) ; ensuite `STATUS_DEVICE` à tout appel |

`wifi::Bss` : BSSID (6 octets), longueur du SSID (au plus 32), SSID
complété de zéros (32), canal (2, petit-boutiste), signal en dBm (1, signé),
sécurité (1 : 0 ouvert, 1 WEP, 2 WPA2-Personnel, 3 WPA3-Personnel,
4 entreprise), 5 zéros ; tout autre contenu est refusé.

```rust
let mut client = frames::Client::open(&mut link)?;     // adresse, lien
client.attach(&mut link, memory, frames::WINDOW_BYTES)?;
window.store(frames::SEND_OFFSET, &frame);
client.send(&mut link, frame.len() as u64)?;           // Ok(false) : file pleine
while let Some((len, _more)) = client.receive(&mut link)? {
    window.load(frames::RECEIVE_OFFSET, &mut buffer[..len]);
}
```

Le pilote, `quartz-netd` (`services/net`, section `[net]`,
`caps = [receive, registry:0x020000, log]`, `after = [devmgr]`), réclame les
cartes de classe `02.00.00` dans l'ordre et garde la première qui est
virtio moderne. Il négocie l'adresse et l'état du lien (`VIRTIO_NET_F_MAC`,
`VIRTIO_NET_F_STATUS`) et rien d'autre : ni sommes de contrôle déléguées,
ni segmentation, ni tampons fusionnés. Il offre 32 tampons de réception et
16 cases d'émission de 1 536 octets (`quartz-virtio-net`). Au démarrage :

```text
devmgr: 00:03.0 given to class 02.00.00, msi-x
net: virtio-net at 00:03.0, address 52:54:00:xx:xx:xx, link up
```

Sans carte virtio : `net: no virtio-net card, serving none`, et toute
demande répond `STATUS_DEVICE`. Une carte cassée finit le processus :
relancé, le pilote la remet à zéro.

## 8. Carte graphique (`quartz_wire::gpu`, étiquette `0x5147_0001`)

Depuis 0.30.0. La carte montre l'image que le compositeur compose et tient
le curseur ; elle est confiée à **un seul** client, le premier qui prend
l'image de balayage, reconnu par l'étiquette de sa poignée d'appel. Le
rendu reste sur processeur : opaque, sans effet, sans animation. C'est la
[surface de sortie](surface-de-sortie.md) (SJ-1 à SJ-5) servie par
virtio-gpu.

| Demande | Mots | Poignée | Réponse |
|---|---|---|---|
| bonjour | `OP_HELLO` (1), 0, 0, 0 | — | état, définition (largeur en bas, hauteur en haut ; 0 sans carte), capacités (bit 0 `CAP_SCANOUT`, bit 1 `CAP_CURSOR`), génération |
| prendre l'image | `OP_ACQUIRE` (2), 0, 0, 0 | rendue : l'image (lire, écrire, projeter) | état, définition, pas (largeur × 4) et format (0 : `0xFFRRGGBB`), génération |
| zones abîmées | `OP_DAMAGE` (3), trois rectangles | — | état |
| présenter | `OP_PRESENT` (4), trois rectangles | — | état, rectangles transférés, pixels transférés, 0 |
| image du curseur | `OP_CURSOR_IMAGE` (5), 0, 0, 0 | rendue : 64 × 64 pixels `0xAARRGGBB` | état, côtés (64, 64), pas (256), 0 |
| forme du curseur | `OP_CURSOR_SET` (6), point actif (colonne en bas, ligne en haut, chacun sous 64), 0, 0 | — | état |
| place du curseur | `OP_CURSOR_MOVE` (7), colonne et ligne (`i32`), 0, 0 | — | état |
| cacher le curseur | `OP_CURSOR_HIDE` (8), 0, 0, 0 | — | état |

Un rectangle tient dans un mot : `x0`, `y0`, `x1`, `y1` sur 16 bits
chacun, demi-ouvert ; 0 : aucun. Le client les ramène à `0..=16 384` et
omet les vides ; le pilote refuse un rectangle vide ou inversé sur le fil
(`STATUS_BAD_REQUEST`), puis les rogne à l'écran et les fusionne au-delà
de seize (`quartz_fb::Damage`) : aucun n'est une erreur. `gpu::present`
envoie les zones trois par message (`OP_DAMAGE`), le dernier message
présente ; la réponse vient une fois la copie et l'affichage faits par la
carte (barrière vérifiée).

Un appel qui échoue sur le lien, ou que le pilote refuse en
`STATUS_DEVICE`, veut dire pilote mort ou carte en panne : le compositeur
revient au tampon du micrologiciel (`quartz_wire::screen`) et continue d'y
composer ; le pilote relancé offre une autre génération, que le
compositeur reprend (`… gpu-mort`).

**Répétition à blanc** (0.51.0, constructions d'essai) : l'empreinte de la décision y est marquée ; un
pilote et un gestionnaire dont un seul est construit pour elle ne s'accordent pas. La carte n'y est que
lue, mais qui le garantit diffère. Le pilote ne reçoit que des poignées sans droit d'écriture : le noyau
l'arrête. Pour le gestionnaire, cela **tient à son code** : il a `device-root`, et rien dans le noyau ne
l'empêcherait de dériver une poignée qui écrit ; ce code n'est pas compilé dans cette construction.

**Écran perdu** (`STATUS_LOST`, 9, 0.45.0 ; `quartz-igdd` d'essai seulement) : le
gestionnaire n'a pas confirmé le retour au tampon du micrologiciel ; la carte montre peut-être
encore une image du pilote, ou, si les images prêtées n'ont pas pu lui servir, un balayage que
personne n'a confirmé. Le compositeur **verrouille et ne prend aucune saisie**, puis
redemande `OP_HELLO` ; toute autre réponse dit que le retour est confirmé, ou que rien n'a été
touché. Toute demande
reçoit cet état tant qu'il dure, pour toujours si le gestionnaire est mort ou a abandonné.
**Le pilote ne prévient pas** : le compositeur l'interroge régulièrement, même immobile. Un
pilote compromis peut taire cet état (dette D12).

Seul le détenteur présente et touche au curseur (`STATUS_NOT_HELD` sinon) ;
tout autre qui veut l'image reçoit `STATUS_BUSY` ; le détenteur relancé la
reprend. **La génération** change avec l'image : nouvelle définition
(`STATUS_STALE` à qui présente sur l'ancienne), ou pilote relancé (il tire
une génération de son horloge et ne connaît plus personne). Le compositeur
redemande `OP_HELLO` à chaque battement ; une génération nouvelle : il
reprend l'image, défait l'ancienne projection, et présente tout.

Le client ne croit rien : définition de 1 à 16 384, pas égal à largeur × 4,
format connu, mémoire reçue d'au moins pas × hauteur octets (lue au noyau),
sinon la poignée est rendue ; une poignée jointe à une réponse qui n'en
porte pas est rendue.

```rust
let offer = gpu::hello(&mut link)?;                  // définition, capacités
let scanout = gpu::acquire(&mut link)?;             // la mémoire, à projeter
compose(&mut image);                                 // sur processeur
let done = gpu::present(&mut link, &damage)?;        // les seules zones
gpu::cursor_move(&mut link, x, y)?;                  // ne compose rien
```

Le pilote, `quartz-gpud` (`services/gpu`, section `[gpu]`,
`caps = [receive, registry:0x038000, log]`, `after = [devmgr]`, quota 28 Mio (44 pour un écran de 3840 × 2160)),
réclame la première fonction `03.80.00` virtio moderne, en reçoit 46 pages
de l'arène DMA (deux anneaux, 21 cases de commandes de 2 Kio, la liste des
pages d'une ressource : 8 192 entrées) et négocie l'EDID seulement (et
`ACCESS_PLATFORM` quand la carte passe par l'IOMMU). L'image de balayage
est une mémoire anonyme du pilote, épinglée et attachée à la fonction par
le gestionnaire (« épingler », 0.36.0) : ses pages, éparses, sont données
à la carte en suites contiguës. Seule la classe d'affichage fait épingler,
et les tables de l'IOMMU de toutes les épingles, payées par le
gestionnaire et comptées au plus large avant l'attache, ne passent jamais
64 pages : au-delà, l'image est refusée et le pilote reste sans image
(`gpu: first scanout refused, serving none`, scénario `gpu-tables`).
Pendant un lot, les interruptions ne réveillent pas le fil principal ;
il relit la configuration après tout appel qui a fait des lots (leurs
retours sonnent aussi), et encore tant qu'une interruption a sonné
pendant la relecture elle-même (huit fois de suite au plus).

Depuis la 0.36.0, **sur interruption MSI-X** : un second fil du pilote
attend le vecteur, réveille le premier (un futex pendant une commande, une
notification liée au point d'appel au repos) et l'acquitte ; le pilote ne
relit plus la file ni la configuration à échéance, et dort sans échéance
quand rien ne change. Sans MSI-X, il relit la file comme avant.
**Double tampon** (`quartz_virtio_gpu::flip`) : deux ressources de la
carte sur les mêmes pages ; une présentation copie les zones abîmées, et
celles de la présentation d'avant, dans la ressource cachée, la montre
(`SET_SCANOUT`), l'affiche et attend la barrière (`FLAG_FENCE`) avant de
répondre. La ressource montrée ne reçoit jamais de copie : plus de
déchirure. Le protocole du fil ne change pas. Au démarrage :

```text
devmgr: 00:03.0 given to class 03.80.00, msi-x
gpu: virtio-gpu at 00:03.0, display 1280x800, screen ABC
devmgr: 00:03.0 lent memory of 1000 pages pinned and attached
gpu: scanout 1280x800 shown, 1000 pages pinned
gpu: msi-x interrupts, scanout double buffered
```

(`ABC` : le code du fabricant de l'écran, lu dans son EDID.)

Sans carte : `gpu: no virtio-gpu card, serving none`, `OP_HELLO` rend une
définition nulle et aucune capacité, tout le reste `STATUS_DEVICE`. Une
carte qui ment (réponse trop courte ou d'un autre type, barrière perdue)
ou se tait plus d'une seconde finit le processus.

## 9. Journal d'un service (`quartz_wire::journal`)

Ce n'est pas un protocole entre deux processus, mais c'est ce qu'un
pilote dit à qui lit la machine. Un noyau livré refuse l'appel de
développement (`debug_write`) ; depuis Basalte 0.7.13 un service écrit par
une capacité `log` du manifeste : une ligne par appel, 120 octets au plus,
que le noyau signe du **nom de la section du manifeste** (`ps2: keyboard
ready`), au débit de 2 048 octets par seconde (rafale de 4 096, 32 octets
de coût par ligne ; une ligne refusée est perdue et comptée par le noyau :
`ps2: 3 lines dropped`).

- Manifeste : ajouter `log` aux `caps` de chaque pilote, **en dernier**
  pour ne déplacer aucune poignée. Nommer la section du nom court du
  pilote (`ps2`, `xhci`, `fb`, `inventory`) : c'est ce nom qui paraît.
- Pilote : `quartz_rt::Buffer::open_log` au départ ; ensuite
  `quartz_rt::say` assemble ses morceaux en lignes (`journal::Journal`),
  retire le nom qui commence la ligne (minuscules, chiffres et tirets, 16
  octets au plus, puis « : ») puisque le noyau met le sien, coupe une
  ligne trop longue en lignes pleines et n'écrit pas une ligne vide.
- Sans `log` dans le manifeste, rien ne change : l'appel de développement,
  donc le silence sous un noyau livré.

Les lignes sont celles d'avant, au nom près si la section s'appelle
autrement que le pilote. Le témoin, programme d'essai, n'a pas `log`.

## 10. Preuves

| Quoi | Où |
|---|---|
| protocole de la carte graphique : un seul détenteur, image périmée à chaque génération, zones trois par message, curseur borné, client qui ne croit ni la définition ni la mémoire reçue | `crates/quartz-wire/tests/gpu.rs` (14 essais, dont deux campagnes) |
| virtio-gpu 2D : chaque commande à la place que disent les en-têtes de Linux, réponses vérifiées contre ce qui est attendu (type, longueur, barrière), refus rendus, file cassée au premier mensonge, zones rognées dans l'image, pages regroupées en suites | `crates/quartz-virtio-gpu/tests/gpu.rs` (22 essais, dont trois campagnes) |
| carte virtio-gpu de QEMU à côté de la carte VGA : le même motif peint par le témoin sur l'écran du micrologiciel et sur l'image de balayage, captures identiques au pixel et à l'image attendue ; tout l'écran transféré une fois, puis les seuls 2 048 pixels du bloc abîmé | `scripts/essai-pilotes.py … gpu-2d`, sous KVM et sans KVM |
| double tampon : aucune copie dans la ressource montrée, aucun affichage d'une cachée, l'image montrée toujours celle du client, lots perdus en partie (0.36.0) | `crates/quartz-virtio-gpu/tests/flip.rs` (6 essais, dont une campagne) |
| pilote virtio-gpu sur interruption MSI-X : au repos, aucune relecture de la file, une échéance par fenêtre de 10 s (de 49 à 88 avant) | `… gpu-repos` (0.36.0, pilote construit avec `essai-reveils`), sous KVM et sans KVM, avec et sans IOMMU |
| image de balayage et curseur épinglés et attachés par le gestionnaire, comptés exactement, attachés après la part de la fonction | `… gpu-2d`, `gpu-curseur`, `gpu-taille`, `gpu-mort`, `gpu-repos` avec IOMMU (0.36.0) |
| épingle au-delà de la borne des tables refusée avant d'être ouverte à la carte, pilote vivant sans image | `… gpu-tables`, gestionnaire construit avec `essai-tables` (0.36.0) |
| accélération : session, blobs dans la fenêtre, budget, offre et reprise, moteur mort, lent ou hostile (0.40.0) | `crates/quartz-wire/tests/accel.rs`, `crates/quartz-virtio-gpu/tests/{accel,stage}.rs` ; `… gpu-venus`, `gpu-bonjour`, `gpu-rendu-mort`, `gpu-lent`, `gpu-relance` (carte Venus, sautés sans elle), `gpu-opale*` (avec Opale) |
| accélération : blob repris au moteur de rendu avant que sa plage resserve ; projection gardée = faute de page ; vingt sessions de 95 Mio, chaque page écrite et relue, dans une fenêtre de 256 ; blob repris à un fil qui y écrit sans relâche, arrêté par une faute de page ; reprise tardive ou refusée jamais dite faite (0.41.0) | `crates/quartz-wire/tests/accel.rs`, `crates/quartz-virtio-gpu/tests/recall.rs` ; `… gpu-reprise` (quatre processeurs), et son contre-essai `gpu-sans-reprise` (pilote qui ne reprend rien) |
| accélération : témoin de vie que son auteur peut reprendre refusé au bonjour ; disparu quand même, il vaut une mort (0.41.0) | `… gpu-reprise` ; `gpu-temoin` (les deux construits avec `essai-temoin`) |
| fin d'un prêt d'images : mémoire de la carte VGA reprise à un pilote qui y écrit sans cesse : faute de page, puis mort après la reprise ; effacée, relue en entier, et vue à zéro de QEMU ; écran et table feints (0.47.0) ; pilote hostile, qui projette les images 129 fois et demande sans pause : un tiers servi pendant ses demandes, la reprise et l'effacement (0.48.0) | `… igd-revocation`, avec et sans IOMMU, sans KVM (manifeste du même nom ; `essai-revocation` de `quartz-devmgr`, `quartz-igdd` et `quartz-inventory`) |
| carte réclamée pendant un prêt, une demande engagée : accordée sans attendre la reprise, demande engagée et deux portes refusées (0.48.0) | `… igd-reclamation`, et `igd-emprunt` quand la demande est l'emprunt (même manifeste ; `quartz-devmgr/essai-engagement`, et `quartz-igdd/essai-reclamation` ou `essai-emprunt`) |
| gestionnaire mort pendant un prêt, puis relancé : la mémoire, encore pleine, n'est pas reprêtée (0.48.0) | `… igd-relance` (même manifeste ; `essai-relance` de `quartz-devmgr` et `quartz-igdd`) |
| fonction réclamée sans cesse : seize fois servie par fenêtre de 10 s, comptées sur trois fenêtres, puis refusée sans rien changer ; le pilote tient toujours sa carte, un tiers est servi (0.49.0) | `crates/quartz-wire/tests/{registre,puce}.rs` ; `… igd-insistance` (`quartz-igdd/essai-insistance`) |
| prendre, couper le bus, épingler, demandés sans cesse par qui tient la carte, un par un puis ensemble : servis exactement 256, 16 et 64 fois entre deux refus, réclamations 16 ; un tiers garde le quart au moins de son débit (0.50.0) | `crates/quartz-wire/tests/registre.rs` ; `… igd-demandes`, avec et sans IOMMU (manifeste du même nom ; `quartz-inventory/essai-demandes`, sur la carte virtio-gpu de QEMU) |
| reprise plus longue que le gestionnaire ne l'attend : 1 601 projections du pilote, attente bornée à 2 s, rejouée jusqu'à la fin, puis effacement (0.49.0) | `… igd-projections` (manifeste du même nom ; `quartz-igdd/essai-projections`) |
| reprise qui finit après l'abandon (retard injecté, 0.50.0) : dix attentes, prêt abandonné, rien d'effacé sous le pilote qui écrit toujours ; puis sa faute de page, la mémoire à zéro vue de QEMU ; l'emprunt redemandé par la porte d'origine, refusé pendant la dette et pendant l'effacement, d'après le compte du prêteur (l'effacement attend le second refus, 30 s au plus) ; mot qui reçoit autre chose que zéro (injecté) : dix effacements entiers, prêt abandonné, rien de reprêté (0.49.0) | `crates/quartz-igd/tests/passes.rs` (le compte des effacements) ; `… igd-enlisement` (`essai-enlisement` de `quartz-devmgr` et `quartz-igdd`), `… igd-tache` (`essai-tache` de `quartz-devmgr` et `quartz-igdd`) |
| deux refus du noyau, provoqués : un double de trop de droits, la dérivée est fermée et le prêt se redemande, une fois ; une reprise sans le droit de reprendre, dont l'erreur suit le chemin ordinaire : essai manqué aussitôt, puis reprise faite (0.49.0) | `… igd-refus` (`essai-refus` de `quartz-devmgr` et `quartz-igdd`) |
| reprise de l'écran jouée à blanc par les deux services : mémoire ordinaire prêtée, dix secondes de bascules, retour, reprise et effacement, aucune projection en écriture de la carte ; carte feinte sous QEMU (0.51.0) | `crates/quartz-igd/tests/repetition.rs` ; `… igd-repetition` (manifeste du même nom ; `essai-carte-feinte` de `quartz-devmgr` et `quartz-igdd`) |
| répétition refusée à toute carte adoptée autre que 8086:7d55, avant tout prêt (0.51.0) | `une_seule_puce_se_repete` ; `… igd-repetition-refus` (manifeste `igd-repetition`, `essai-adoption` et `essai-repetition` de `quartz-devmgr`, `essai-repetition` de `quartz-igdd`) |
| cette construction ne prête que la mémoire de la carte VGA de QEMU : une vraie carte Intel refusée, une mémoire trop petite aussi (0.47.0) | `crates/quartz-pci/tests/leurre.rs` ; `… igd-revocation-refus` |
| sans carte virtio-gpu, pilote en vie, « aucune capacité » au témoin | `… gpu-absente` |
| curseur matériel : la forme que QEMU tient hors de l'image (vue par VNC) est, pixel à pixel, celle du témoin ; déplacé par la souris PS/2, gardé dans l'image ; capture de la carte sans trace du curseur | `… gpu-curseur` (0.31.0), sous KVM et sans KVM |
| définition changée par la carte (1360 × 768 puis 2560 × 1600, demandée par VNC) : nouvelle image, nouvelle génération, reprise et recomposée à l'échelle 2, curseur gardé, rien de redémarré ; captures identiques à l'image composée | `… gpu-taille` (0.31.0), sous KVM et sans KVM |
| pilote tué pendant une présentation : le client le voit, compose sur l'écran du micrologiciel (capture identique à l'image composée) ; pilote relancé, carte remise à zéro, image reprise et recomposée (capture identique à celle de `gpu-2d`), curseur remontré | `… gpu-mort` (0.32.0, pilote construit avec `essai-mort`), sous KVM et sans KVM |
| protocole des trames : un seul tenant, fenêtre d'une page exactement, longueurs bornées, réponses hostiles refusées par le client | `crates/quartz-wire/tests/trames.rs` (10 essais, dont une campagne) |
| disposition virtio : donnée au seul tenant, refusée hors des registres des deux côtés | `crates/quartz-wire/tests/registre.rs` |
| virtio-net : configuration, réception et émission face à un périphérique honnête puis hostile (longueurs impossibles, anneaux griffonnés) | `crates/quartz-virtio-net/tests/trames.rs` (13 essais, dont deux campagnes) |
| carte virtio-net de QEMU à côté d'une e1000e : la bonne carte confiée au pilote, une requête ARP du témoin et la réponse de la passerelle de l'émulateur à travers le pilote | `scripts/essai-pilotes.py … reseau` |
| pilote virtio-net tué à la première trame, relancé, carte réclamée de nouveau ; le témoin rouvre la carte et reçoit la réponse ARP (0.36.0) | `… reseau-mort` (pilote construit avec `essai-mort`) |
| carte virtio-net refusée une fois en marche : remise à zéro confirmée, mémoire et domaine de l'IOMMU rendus (0.43.0) | `… reseau-refus` (pilote construit avec `essai-refus`) |
| protocole des blocs : bornes du disque et de la fenêtre, serveur en lecture seule, place d'un client parti rendue, réponses hostiles | `crates/quartz-wire/tests/blocs.rs` (15 essais, dont une campagne) |
| contrôleur NVMe : mise en service, identification, lecture, écriture, vidage ; contrôleur hostile (tailles absurdes, réponse d'une autre commande, silence, état fatal) sans jamais sortir des pages du pilote | `crates/quartz-nvme/tests/nvme.rs` (14 essais, dont deux campagnes) contre `quartz_banc::nvme` |
| disque NVMe de QEMU (`-device nvme`, GPT et ext4) lu d'un bout à l'autre à travers le relais, somme comparée à celle de l'image ; écriture et vidage refusés par le relais, image inchangée au bit près | `scripts/essai-pilotes.py … disque` |
| blocs de 4 096 octets et 16 Kio par commande | `… disque-4k` |
| pilote NVMe tué pendant une lecture, relancé, retrouvé par le relais, somme juste | `… disque-mort` (pilote construit avec `essai-mort`) |
| écriture, vidage et relecture par qui tient le point d'appel du pilote, image changée à ces seuls blocs | `… disque-ecrit` (manifeste `ecriture`, pilote et témoin construits avec `ecriture`) |
| table GPT lue comme une donnée hostile (en-tête, sommes, bornes, chevauchements, entrées de 128 à 512 octets, secteurs de 4 Kio) | essais et campagnes de `gres-gpt`, dans Grès |
| partition d'essai accordée par le relais d'écriture, écrite à ses deux bords (dont 300 blocs découpés par le relais), vidée, relue ; écritures et lectures au-delà de la fin et dont le calcul déborde refusées ; image comparée à l'octet : ce qui a été écrit est à sa place dans la partition, les voisins sont inchangés | `… partition` (manifeste `partition`, pilote construit avec `ecriture`, témoin avec `partition`) |
| partition du bon identifiant mais d'un autre type refusée ; table falsifiée (chevauchement, sommes refaites) refusée ; image inchangée | `… partition-autre-type`, `… partition-chevauche` |
| pilote tué pendant la lecture du disque, retrouvé par les deux relais, table relue, écriture rejouée | `… partition-mort` |
| client tué pendant qu'il fait écrire 1 Mio : écriture menée à son terme et retrouvée dans l'image, réponse sans destinataire, fenêtres défaites par les deux relais, les autres clients servis | `… partition-client-mort` (manifeste `partition-victime`, pilote construit aussi avec `essai-lent`) |
| identité d'un périphérique USB lue dans 18 octets hostiles ; liste de ce qui est branché, une entrée par port | `crates/quartz-usb/tests/usb.rs`, `crates/quartz-xhci/tests/branches.rs` (6 essais, 1 campagne), `tests/xhci.rs` (nom dit avant le sort, descripteur court) |
| périphériques USB nommés au journal et servis à l'inventaire, liste à jour au débranchement ; mémoire de la machine | `scripts/essai-pilotes.py … usb` (`xhci: port 5: device 0627:0001 class 00 at 00:03.0`, `witness: usb inventory …`), `… entrees` (`witness: inventory 2 total = 251 MiB`) |
| registre du gestionnaire : droit par classe exacte, pilote filaire et pilote Wi-Fi séparés, anciens masques sans effet, liste réservée à l'inventaire, parts de l'arène, épingles par rang (0.36.0), requêtes et réponses hostiles | `crates/quartz-wire/tests/registre.rs` (21 essais, 1 campagne) |
| contrôleur xHCI confié au seul pilote dont le droit est sa classe ; refusé au témoin, qui tient le droit du pilote Wi-Fi (0.33.0), comme la carte filaire (`… reseau`), le disque, l'affichage et la liste du matériel ; rien à prendre à aucune adresse du bus 0 pour qui ne tient pas la fonction | `scripts/essai-pilotes.py … usb` (lignes `devmgr: … given to class 0c.03.30` et `witness: registry denies what the right does not allow`) |
| aucune présence USB annoncée avant la fin de la première passe | `scripts/essai-pilotes.py … usb` (refuse `witness: usb present nothing`) |
| format des événements, file bornée, abonné unique, présence annoncée, demandes refusées, client sous un pilote hostile, modèle de la file sous appelants hostiles | `crates/quartz-wire/tests/entrees.rs` (26 essais, 3 campagnes) |
| pilote en vie sans contrôleur, « rien de présent » reçu | `scripts/essai-pilotes.py … sans-controleur` |
| catalogue relu tel que rangé, demandes refusées, client sous un pilote hostile | `crates/quartz-wire/tests/inventaire.rs` (8 essais, 1 campagne) |
| parcours des bus PCI borné sous un segment hostile | `crates/quartz-pci/tests/parcours.rs` (6 essais, 1 campagne) |
| inventaire lu par un autre processus (pont hôte, MADT, MCFG) | `scripts/essai-pilotes.py … entrees` |
| détenteur unique, mode vérifié contre la mémoire reçue, poignée toujours rendue | `crates/quartz-wire/tests/ecran.rs` (13 essais, 2 campagnes) |
| touches, mouvement, bouton et molette reçus par un autre processus | `scripts/essai-pilotes.py … entrees` |
| pilote tué, relancé, client réabonné seul | `scripts/essai-pilotes.py … mort` |
| descripteurs USB et rapports de démarrage sous des octets hostiles | `crates/quartz-usb/tests/usb.rs` (12 essais, 2 campagnes) |
| contrôleur xHCI simulé : mise en service, rapports, débranchement, pannes de chaque étape, attentes bornées, contrôleur hostile | `crates/quartz-xhci/tests/xhci.rs` (18 essais, 2 campagnes) |
| clavier et souris USB reçus par un autre processus, deux sources à la fois, souris débranchée et rebranchée, avec MSI-X, MSI, ou sans interruption | `scripts/essai-pilotes.py … usb`, `usb-msi`, `usb-scrute` |
| pilote xHCI tué, relancé, contrôleur remis à zéro, client réabonné seul | `scripts/essai-pilotes.py … usb-mort` |
| écran confié et peint | `scripts/essai-pilotes.py … ecran` (Basalte 0.7.15) |
| lignes des pilotes écrites sous un noyau livré, par la capacité `log`, témoin muet | `scripts/essai-pilotes.py … livre` |
| morceaux assemblés en lignes de 120 octets, nom retiré du seul début de ligne | `crates/quartz-wire/tests/journal.rs` (9 essais, 1 campagne) |

Non prouvé : la place du curseur vue de l'extérieur (QEMU ne la donne
pas à VNC : seule la réponse du pilote à chaque mouvement est vue) ; le vidage du cache d'un disque sur son support (QEMU ne le
laisse pas voir) ; la place rendue par un relais au départ d'un client
n'est vue par aucun scénario (il faudrait cinq clients distincts), seule
l'est la fenêtre défaite, et `forget` par son essai sur l'hôte ; le refus
d'un second client de l'écran de bout en bout (hôte
seulement) ; un client qui inonde le pilote d'appels pendant une rafale
d'interruptions (raisonné, pas mesuré) ; le matériel réel (aucun contrôleur
xHCI réel, aucun périphérique USB réel).
