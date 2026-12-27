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

## D7 — Le confinement s'arrête à ce que l'IOMMU voit

Le gestionnaire (essai seulement) n'ouvre la carte que si le noyau dit ses requêtes DMA
traduites (`dma_confined`, relu avant chaque prêt en écriture et chaque image
nouvelle). Deux limites : la traduction peut
s'arrêter après la réponse, et rien ne vérifie qu'une vraie carte passe par l'IOMMU pour
atteindre sa mémoire volée ; Basalte soupçonne le contraire.

## D8 — Que les pages visées soient libres n'est pas démontré

L'image se dessine juste après celle du micrologiciel, dans de la mémoire volée. Rien
ne prouve que personne d'autre ne s'en sert. Cas connu : `MTL_GSCPSMI_BASEADDR`
(contournement 14019821291 d'i915, média 13.0) y réserve une part, dans un registre
qui n'est sûr à lire que moteur média réveillé ; le pilote ne le lit pas. Ce que ces
pages contenaient n'est ni gardé ni rendu.

**Bloquant** : `PAGES_PROVEN_FREE`, dans `crates/quartz-igd/src/gate.rs`, est faux, et
le gestionnaire refuse toute écriture. **Ne le passer à vrai que dans un commit à part,
relu pour lui seul**, après le relevé de `MTL_GSCPSMI_BASEADDR` sous Linux et sa
comparaison avec la place des images.

## D9 — Une faute brève de la carte peut passer

Après la bascule, le pilote lit l'état instantané des interruptions du tuyau
(`GEN8_DE_PIPE_ISR`), qu'il n'acquitte jamais. Une lecture refusée entre deux
regards ne s'y voit pas ; la sous-alimentation, elle, reste marquée.

## D10 — Le service qui reprend l'écran n'est essayé qu'en s'abstenant

La reprise et le retour sont joués sur la carte simulée de `quartz-igd`. Les modules
`services/igd/src/takeover.rs` et `services/devmgr/src/opening.rs` (projections,
écriture de l'adresse) ne sont exécutés sous QEMU que jusqu'à leur abstention : aucune
carte de QEMU n'a de mémoire volée.

## D11 — Un pilote mort laisse son image à l'écran

Un pilote relancé ne rend rien. Une fiche en mémoire volée le permettrait, mais elle
peut survivre à un redémarrage : si le premier pilote meurt avant de l'effacer, le
suivant suivrait celle d'un démarrage précédent. Un gestionnaire relancé pendant que
notre image est montrée n'aide pas non plus : il a oublié celle du micrologiciel, et
n'ouvre plus la carte (`First`, d'après les relances que dit `init`), pas même pour
y revenir.

**Bloquant avant tout branchement au bureau** : un pilote mort y figerait l'écran, et
l'image restée peut tromper (D12). Piste, plus simple qu'une identité de démarrage : **le
gestionnaire, qui survit au pilote et connaît l'adresse de l'image du micrologiciel, la
remet quand il apprend la mort du pilote**. Cela suffit pour une panne, pas pour un
pilote compromis, qui a pu changer la table ou les pixels.

## D12 — Qui tient la table d'adresses tient l'écran

Un pilote compromis à qui la table et la mémoire volée seraient confiées (essai
seulement, porte ouverte) peut faire montrer à la carte toute la mémoire qu'elle a le
droit de lire, et redessiner jusqu'à l'image du micrologiciel. Il ne peut écrire aucun
registre, et le gestionnaire ne montre que deux adresses ; mais elles désignent ce que
dit la table. **Une image ainsi montrée peut imiter une invite ou l'écran de
verrouillage**, même après la mort du pilote. Il ne reçoit pas les touches : le danger
est un complice qui les a, ou une saisie à l'aveugle.

L'essai isolé (ni bureau, ni clavier, ni phrase secrète) l'accepte. **Bloquant avant tout
branchement au bureau** : la table devra être tenue par le gestionnaire ou par un
service de confiance, jamais par le pilote.

## D13 — Entre lire une entrée et l'écrire

Chaque entrée de table est comparée avant d'être écrite, mais la table n'offre pas
d'échange indivisible : un autre qui écrirait entre les deux serait écrasé sans que cela
se voie. Aucun autre service n'a cette table ; restent la carte et ses
microcontrôleurs. De même, le gestionnaire relit l'écran avant d'écrire : un écran changé
par un autre juste après, puis demandé au retour, serait refusé, et la table resterait à
nous.
