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

## Limites

- Le droit est une classe exacte, pas un fabricant : le pilote Wi-Fi peut
  réclamer une carte Wi-Fi d'une autre puce (il la reconnaît à ses
  registres et la laisse), le pilote virtio-net toute carte Ethernet.
- Deux services à la même étiquette sont, pour le registre, le même
  demandeur : un seul pilote par classe.
- La mort du gestionnaire pendant la lecture de l'inventaire n'est pas
  jouée en scénario (l'inventaire s'arrête et `init` le relance).
- Tout est prouvé sur l'hôte et sous QEMU. Rien sur matériel réel ; la
  carte Wi-Fi réelle n'a pas été essayée avec cette version.
