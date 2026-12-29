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

Les deux images se dessinent juste après celle du micrologiciel, dans de la mémoire volée. Rien
ne prouve que personne d'autre ne s'en sert. Cas connu : `MTL_GSCPSMI_BASEADDR`
(contournement 14019821291 d'i915, média 13.0) y réserve une part, dans un registre
qui n'est sûr à lire que moteur média réveillé ; le pilote ne le lit pas. Ce que ces
pages contenaient n'est ni gardé ni rendu : elles sont effacées avant le prêt, puis par
le pilote quand il quitte l'écran.

**Depuis la 0.51.0**, la preuve ne vaudra que pour ce qui aura été relevé : une ligne `Measured` (puce,
place de l'image du micrologiciel, taille d'une image, mémoire volée utilisable), sans laquelle rien ne
s'ouvre, le verrou même ouvert. La construction `essai-repetition` dit cette place au journal, sans
rien écrire dans la carte.

**Bloquant** : `PAGES_PROVEN_FREE`, dans `crates/quartz-igd/src/gate.rs`, est faux, et
le gestionnaire refuse toute écriture. **Ne le passer à vrai que dans un commit à part,
relu pour lui seul**, après le relevé de `MTL_GSCPSMI_BASEADDR` sous Linux et sa
comparaison avec la place des images.

## D9 — Une faute brève de la carte peut passer

Après la bascule, le pilote lit l'état instantané des interruptions du tuyau
(`GEN8_DE_PIPE_ISR`), qu'il n'acquitte jamais. Une lecture refusée entre deux
regards ne s'y voit pas ; la sous-alimentation, elle, reste marquée.

## D10 — Les services qui reprennent l'écran ne sont essayés qu'en s'abstenant

**Bloquante avant tout branchement au bureau.**

La bascule, le retour et la reprise sans le pilote sont joués sur la carte simulée de
`quartz-igd`. `services/igd/src/takeover.rs` et `services/devmgr/src/opening.rs`
(projections, effacement, écriture de l'adresse, échéances) ne sont exécutés sous QEMU que
jusqu'à leur abstention : aucune carte de QEMU n'a de mémoire volée. `essai-bascule`, qui
sert le compositeur, est compilée et contrôlée, mais aucun scénario ne l'exécute : la
réponse « écran perdu » n'est essayée que dans `quartz_wire::gpu` et `Swap::returned`, pas
dans la boucle du service, ni la libération de ses ressources sur un refus. Le journal
ne l'est que par `Journal::note`. Ce que le pilote demande et ce que le gestionnaire en fait
sont joués par le protocole (`tests/fil.rs`) ; restent les boucles des deux services, faites
d'appels au noyau, que l'hôte ne sait pas jouer : l'ordre « répondre, puis interroger le
gestionnaire » n'y est vérifié que par relecture (`un_doute_se_dit_avant_de_quitter` montre
seulement que `Swap` le permet).

**En partie levée en 0.51.0** : le scénario `igd-repetition` joue les deux services en entier, prêt,
bascules, retour, reprise et effacement par le vrai noyau, sur une carte dont registres et table sont
calculés ; la même construction, sans la carte feinte, se joue sur une vraie carte. **Restent sans
exécution** : les projections en écriture de la table, du plan et de la mémoire volée (`map_writing`,
les écritures de `Board`), et `essai-bascule`.

Ce que la carte simulée ne joue pas : une mort entre deux pixels d'une même moitié de
ligne, le gestionnaire interrompu en pleine réponse, une trame répétée (l'essai des vingt
images vérifie leur ordre, leur intégrité et la durée des dix-neuf dernières ensemble, pas
chaque rafraîchissement). Sous Miri, seuls quelques parcours courts sont joués ; les
projections réelles (`Region`) n'y sont pas.

## D11 — Une image qui reste à l'écran

**Traitée en 0.45.0 pour un pilote mort, figé ou muet, sur carte simulée** : dès la table
posée, deux secondes sans nouvelle du pilote et le gestionnaire **commence** à remontrer
l'image du micrologiciel et à rendre la table. Toute demande **admise par le protocole** et
refusée par la machine du prêt (`takeover::Loan`) le finit de même, sans attendre ; une
demande mal formée, ou d'un autre droit, est refusée avant elle et n'y change rien. Ce délai est un
seuil, pas une borne : le gestionnaire ne regarde l'heure qu'entre deux demandes et entre les
étapes de l'une d'elles, la carte a un budget de 250 ms pour confirmer, et chacun des dix
essais est à 200 ms au moins du précédent. Il
suppose un gestionnaire vivant et une horloge qui avance : arrêtée sur une valeur, elle
suspend l'échéance (le pilote, lui, quitte alors l'écran au premier compteur incohérent).
Muette, fût-ce pour une seule lecture, elle finit le prêt à la demande ou au passage en
cours ; chaque essai de rendre attend alors, sans compter dans les dix, et le gestionnaire essaie tant qu'elle se
tait. Cette attente n'est qu'une suite de cessions du cœur, faute de rien pour mesurer 200 ms.

Ce qui reste, **bloquant avant tout branchement au bureau** :

- **gestionnaire mort : écran perdu.** Le noyau reprend alors les deux images au pilote, mais
  personne ne les efface plus : la carte balaie toujours la dernière, donc **l'écran est figé
  sur elle pendant que le bureau et le clavier continuent** (jusqu'à la 0.45.0, le pilote
  l'effaçait et l'écran était noir). **D'ordinaire le pilote meurt aussi, à la prochaine image
  présentée** : il regarde la carte, où rien n'a changé, puis copie dans une page reprise, avant
  d'interroger le gestionnaire. Plus personne ne répond alors « écran perdu ». Il ne le dit que
  si son signe de vie (500 ms) tombe avant cette image. Interroger le gestionnaire avant de
  copier réduirait la fenêtre sans la fermer. Le compositeur ne sait pas distinguer cette mort
  d'une autre : après une première image, un `igd` mort est un écran perdu jusqu'au
  redémarrage, et `fb` ne s'y voit peut-être pas (demande à l'assemblage). Un gestionnaire
  relancé n'ouvre plus la carte (`First`) ;
- **gestionnaire figé, ou retour abandonné** : le pilote répond `STATUS_LOST`, pour toujours si
  les dix essais ont échoué ; verrouiller et refuser toute saisie revient au compositeur
  (demande à l'assemblage) ;
- **« écran perdu » n'est dit qu'à qui demande** : si le bureau est immobile, le pilote
  quitte l'écran à son propre signe de vie, et personne n'est prévenu. Une première touche
  pourrait être remise à une application que personne ne voit. Le compositeur doit
  interroger `igd` régulièrement, bureau immobile compris (demande à l'assemblage) ;
- **un pilote en retard meurt** : suspendu plus de deux secondes au milieu d'une copie, il
  reprend sur des pages qui ne sont plus à lui, et la faute de page le tue avant qu'il ait
  pu dire « écran perdu ». L'écran, lui, est d'ordinaire rendu ;
- **pilote mort, gestionnaire vivant** : le compositeur ne l'apprend aussi qu'à son appel
  suivant ; jusque-là, et tant que le retour n'est pas fini, ce qu'il dessine dans `fb` ne se
  voit pas, et plus personne ne répond « écran perdu » ;
- **gestionnaire et pilote morts** : la dernière image reste jusqu'au redémarrage de la
  machine, et plus personne ne répond « écran perdu » ;
- **retour confirmé, puis écran changé par un autre** : la confirmation est acquise, le
  pilote ne regarde plus l'écran qu'il a quitté ;
- **une panique du noyau serait invisible** : il la peint dans l'image du micrologiciel,
  que la carte ne balaie pas tant qu'une image du pilote est montrée. L'écran reste figé sur
  le bureau. Déduit du code de Basalte, jamais essayé ; demande à Basalte ;
- **compositeur mort** : le pilote donne seul signe de vie, la dernière image reste. Qui
  surveille le compositeur est à décider ;
- **l'image du micrologiciel est celle d'avant** : le compositeur doit la recomposer entière
  avant d'accepter une saisie (demande à l'assemblage) ;
- **prêter l'écran fait attendre, mais plus les autres pilotes** (0.48.0, construction d'essai) :
  500 ms pour compter les rafraîchissements, l'effacement et la pose ; à chaque image, des
  milliers de lectures sans cache puis un rafraîchissement, ou un **budget** de 250 ms ; à la fin,
  la reprise des images, dont **un pilote hostile choisit la durée** dans son quota (4 096
  projections au plus), puis leur effacement relu en entier. Un fil à
  part du gestionnaire s'en charge, à son propre point d'appel ; les demandes d'écran n'existent
  plus ailleurs. Sous QEMU, le pilote projetant 129 fois les images et demandant sans pause, un
  tiers attend 1 à 7 ms pendant des demandes de 100 ms, et 20 ms au plus pendant 250 à 360 ms de
  reprise comme pendant 53 à 61 ms d'effacement ; sur un seul cœur, 40 ms, deux tranches de
  processeur. Avant : 100 et 245 ms.
  **Une reprise est attendue deux secondes au plus par essai** (0.49.0, `protocoles.md`) : le noyau ne
  l'abandonne pas, un troisième fil fait l'appel. À 1 601 projections, elle dure 4,4 s sous QEMU ;
  l'écran l'abandonne deux fois et la voit finie à la troisième, un tiers attendant 20 ms au plus.
  Au dixième essai, la dette est dite et rien n'est reprêté : les images restent au pilote.
  **Seize réclamations par fonction, par droit et par fenêtre de 10 s** (0.49.0) : au-delà, refusées
  sans toucher à la carte. **Un prêt abandonné se redemande encore** (0.50.0,
  `State::Owing`) : à 200 ms au moins d'une demande à l'autre, sans fin ni attente, sur le fil de
  l'écran ; la reprise enfin faite, les images sont effacées et relues, la table rendue si l'écran du
  micrologiciel est confirmé, rien n'est reprêté. **D'ici là**, le pilote écrit
  encore dans l'image que l'écran montre peut-être : rien ne peut l'en empêcher avant le noyau. **Ce qui reste** : ces fils prennent leur part des processeurs, et une
  reprise que l'écran n'attend plus continue d'en prendre dans le noyau ; prendre, couper la maîtrise
  du bus et épingler occupent toujours le fil principal, mais un nombre borné de fois (0.50.0,
  `protocoles.md`) : sous QEMU, un pilote qui épinglait 8 192 pages sans cesse laissait à un tiers 207
  réponses par seconde sur 101 000, il lui en laisse 52 000 ; sous l'IOMMU, 47 000 au lieu de 52, mais
  une série d'épingles de 18 ms l'a encore fait attendre 186 ms d'affilée ; une demande refusée coûte
  un échange, et rien n'en borne le nombre : qui demande sans cesse a pris près de la moitié du fil sous QEMU, sans borne possible ici (équité
  par appelant, à demander au noyau) ; les bornes valent par fonction et par droit, en nombre fini, sans budget
  commun (`protocoles.md`) ; la dette n'est pas redite au journal, et la confirmation de l'écran Intel peut
  retenir le fil 250 ms à chaque nouvelle demande ;
  une reprise qui dure *dans* le noyau pendant que les images sont dues n'est pas jouée : le retard
  d'`igd-enlisement` est mis avant l'appel ; la pile du fil, 64 Kio, a
  servi sur 2 472 octets dans `igd-revocation`, où l'écran est feint : les 4 832 octets du chemin
  Intel ne sont que calculés sur le désassemblage, à mesurer avant d'ouvrir le verrou ; un mot qui ne garde pas le zéro coûte dix effacements entiers au plus. Aucune de
  ces durées n'est mesurée sur une vraie carte, où une relecture sans cache peut prendre des
  secondes.

## D12 — Le pilote dessine ce qu'il veut dans ses deux images

**Réduite en 0.45.0 et en 0.46.0, et bloquante avant tout branchement au bureau.** Le pilote ne reçoit
plus la table et ne nomme aucune adresse : il demande un rang, zéro ou un, au titre d'une
décision que le gestionnaire doit avoir prise aussi. Cette empreinte évite une confusion, pas
un mensonge : un pilote hostile peut la recopier, et n'y gagne que ce qui lui est prêté. Avant
chaque présentation et chaque renouvellement, le gestionnaire relit que la mémoire volée n'a
pas bougé, que la table mène l'image voulue aux pages prêtées (avant la première image : les
deux, et celle du micrologiciel), et en dernier que l'écran montre ce qu'il doit ; au premier
écart, il refuse et reprend tout, même si la lecture suivante est bonne. Il ne garantit pas ce
que la carte lit vraiment : une traduction ancienne qu'elle garderait ne se voit pas (essai
`une_traduction_ancienne_ne_se_voit_pas`), ni une entrée changée après la relecture (D13).

Les images sont prêtées effacées. **À la fin du prêt, elles sont reprises au pilote, puis
effacées, par le gestionnaire** (0.46.0). L'ordre complet n'est joué que sur la carte
simulée. **La reprise à un pilote vivant qui écrit, sa mort, l'effacement et sa relecture le
sont par le vrai noyau** sur la mémoire d'une carte VGA de QEMU (0.47.0, scénario
`igd-revocation`), l'écran et la table feints ; jamais sur la mémoire volée d'une vraie carte. Le pilote les tient d'une dérivée que le gestionnaire peut révoquer
(`memory_revoke`) ; il n'a ni la poignée de l'auteur, ni de quoi dériver ou prêter la
sienne. Dès le premier essai de retour, réussi ou non, la reprise est demandée au noyau, et
redemandée à chaque essai s'il la refuse ; faite, plus aucun processeur ne lit ni n'écrit par
elle. L'image du micrologiciel vue balayée et la mémoire
volée relue à sa place, les deux images sont mises à zéro **et relues en entier** ; au premier
mot qui reste, l'essai est manqué. La table n'est rendue, et le
retour dit confirmé, qu'ensuite. Aucun effacement n'a lieu avant la reprise : une copie
interrompue du pilote pourrait le suivre. Au dernier essai, l'écran pas revenu, elles s'effacent quand
même : l'écran est perdu, ce qu'il montrait ne doit pas y rester.

Il en reste quelque chose dans quatre cas :

- le noyau refuse de les reprendre jusqu'au dernier essai : rien n'est effacé, rien n'est dit
  rendu, rien n'est reprêté, et le journal dit `images NOT taken back` ;
- la mémoire volée a changé de place, ou ne garde pas les zéros : `images NOT erased`. Ces
  pages sont peut-être à un autre, on n'y écrit plus ;
- l'horloge reste muette et l'écran ne revient pas : aucun essai ne compte, donc aucun n'est
  le dernier ; les images sont reprises, pas effacées ;
- le gestionnaire meurt avant de l'avoir fait : le noyau reprend les images au pilote, leur
  contenu reste jusqu'au redémarrage au moins, et un autre système lancé ensuite pourrait
  encore l'y lire.

Un pilote compromis **et vivant** peut toujours y imiter une invite ou
l'écran de verrouillage, comme tout pilote d'écran. Il ne reçoit pas les touches : le
danger est un complice qui les a, ou une saisie à l'aveugle. Avant le prêt,
l'effacement n'est vérifié qu'aux bords de chaque page : un mot qui y résisterait donnerait au
pilote un reste du démarrage précédent.

**Rien ne finit le prêt au verrouillage de la séance** : aucun service ne le dit au
gestionnaire. Le compositeur doit faire rendre l'écran, ou y peindre le verrouillage dans les
deux images avant de le tenir pour verrouillé (demande à l'assemblage).

**Un pilote compromis peut aussi taire la perte de l'écran**, ou dire revenu un écran qui
montre encore son image : le compositeur n'a que sa parole. `STATUS_LOST` protège d'une
panne, pas d'un pilote hostile.

## D13 — Entre lire une entrée et l'écrire

Chaque entrée de table est comparée avant d'être écrite, mais la table n'offre pas
d'échange indivisible : un autre qui écrirait entre les deux serait écrasé sans que cela
se voie. Aucun autre service n'a cette table ; restent la carte et ses
microcontrôleurs. De même, le gestionnaire relit l'écran avant d'écrire : un écran changé
par un autre juste après, puis demandé au retour, serait refusé, et la table resterait à
nous.

Les autres relevés sont successifs aussi, et rien ne les rend indivisibles :

- les bases de la mémoire volée sont lues avant les entrées, et peuvent changer pendant ce
  parcours ;
- une entrée déjà vérifiée peut changer avant que l'adresse ne soit écrite, ou l'image gardée ;
- au retour, les bases sont relues après l'attente du balayage, juste avant de rendre la
  table ; elles peuvent encore changer pendant qu'elle s'écrit ;
- la table rendue mais l'écran changé au dernier regard, le prêt n'est pas dit rendu : il
  réessaie, balayage compris, et finit perdu si l'écran reste à un autre ;
- le pilote relit les bases avant de copier, le gestionnaire avant d'effacer, pas pendant.

Relire réduit ces fenêtres sans les fermer ; les fermer demanderait l'usage exclusif de la
carte, que rien ici ne donne.
