# Dettes de Quartz

Ce qui est connu, écrit, et pas encore fait. Une dette se ferme avec l'essai
qui la prouve, dans la version qui le dit au journal des versions.

## D1 — Un contrôleur NVMe refusé garde ses ressources

`services/nvme/src/main.rs`, `bring_up`. Si les registres ou les pages DMA ne se
projettent pas, ou si `Controller::start` échoue, les poignées et les projections
restent au pilote jusqu'à sa fin. Après un échec survenu une fois les files
données, le contrôleur peut en plus rester en marche et viser ces pages.

Une première correction a été retirée de la 0.43.0 : elle arrêtait aussi un
contrôleur refusé sur ses seules capacités, que le pilote n'avait pas commencé à
programmer, et pouvait attendre 127,5 s de plus, alors que le relais du disque
n'attend que 10 s.

À faire : distinguer le refus avant toute écriture (rendre, sans toucher au
contrôleur) de l'échec après ; borner l'arrêt sous l'échéance du relais.
Scénarios à jouer dans une machine, avec et sans IOMMU :
1. capacités incompatibles : refus immédiat, aucune écriture dans `CC`, mémoire
   rendue ;
2. première commande sans réponse : contrôleur arrêté, confirmé, puis mémoire et
   domaine de l'IOMMU rendus ;
3. contrôleur qui ne s'arrête jamais, échéance annoncée la plus longue : mémoire
   gardée, relais du disque servi ou refusé dans ses 10 s.

## D2 — Un refus de retrait de projection, côté disque

`services/rt/src/block.rs` ferme la poignée d'une fenêtre même si le noyau refuse
de retirer sa projection. `Region::release` garde la poignée et le dit ; l'employer
ici change le chemin du pilote NVMe, du relais et des partitions : avec D1.

## D3 — Deux sorties du pilote graphique hors du retour commun

`services/gpu/src/main.rs`, `start` : aucun écran allumé, ou première image
refusée. La carte est alors en marche et garde ses ressources ; le service vit
sans image. Scénario à écrire : première image refusée, carte remise à zéro.

## D4 — Une carte virtio qui ne confirme pas sa remise à zéro

Le cas est codé (tout est gardé, c'est dit au journal) et n'a jamais été joué :
il faut une carte simulée qui ment.

## D5 — L'écran pendant l'examen Intel

Les captures des scénarios `igd-*` sont prises après la fin du service : elles ne
disent rien d'un écran qui changerait puis reviendrait pendant l'examen.

## D6 — `Permit` se copie et n'expire pas

Ses limites sont écrites sur le type (`quartz_pci::Permit`). À revoir le jour où
Quartz connaîtra le branchement à chaud.

## D7 — Le confinement de la carte Intel n'est pas vérifiable

`services/devmgr/src/opening.rs` (essai seulement) n'ouvre la carte que si une
unité de l'IOMMU la couvre dans la table ACPI. Le noyau ne dit à aucun service s'il
a mis cette unité en marche, ni si le domaine de la carte est en place. Sans elle,
qui écrit la table d'adresses peut faire lire et écrire toute la mémoire physique à
la carte. À demander à Basalte ; d'ici là, lire son journal avant tout essai.

## D8 — La réservation du GSC dans la mémoire volée n'est pas lue

`MTL_GSCPSMI_BASEADDR` (contournement 14019821291 d'i915, média 13.0) réserve une
part de la mémoire volée. Le registre n'est sûr à lire que moteur média réveillé :
le pilote ne le lit pas, et se tient à l'écart de la fin de la mémoire. Que cette
marge couvre la réservation **n'est pas démontré**. À relever sous Linux avant tout
essai qui écrit.

## D9 — Une faute brève de la carte peut passer

Après la bascule, le pilote lit l'état instantané des interruptions du tuyau
(`GEN8_DE_PIPE_ISR`), qu'il n'acquitte jamais. Une lecture refusée entre deux
regards ne s'y voit pas ; la sous-alimentation, elle, reste marquée.

## D10 — Le service qui reprend l'écran n'est essayé qu'en s'abstenant

La reprise, la mort et le retour sont joués sur la carte simulée de `quartz-igd`.
Le module `services/igd/src/takeover.rs` (projections, relance, code de sortie)
n'est exécuté sous QEMU que jusqu'à son abstention : aucune carte de QEMU n'a de
mémoire volée.
