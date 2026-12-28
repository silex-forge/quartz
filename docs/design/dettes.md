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
- **le gestionnaire occupé ne répond à aucun autre pilote** : 500 ms pour compter les
  rafraîchissements, puis l'effacement et la pose ; à chaque image, la relecture de ses
  entrées de table et de ses gardes (plusieurs milliers de lectures sans cache), puis
  l'attente que la carte la prenne, un rafraîchissement d'ordinaire, sinon un **budget** de 250 ms,
  comme à chaque essai de rendre ; à la fin du prêt, la reprise des images, dont **un pilote
  hostile choisit la durée** dans son quota (4 096 projections au plus, sans échéance ni
  abandon), puis leur effacement, **dont chaque mot est relu sans cache** : 44 à 55 ms
  en 3840 × 2160 sous QEMU et KVM, qui garde le cache, 521 ms sans KVM (793 au pire) ; sur une vraie carte,
  des secondes peut-être, jamais mesuré. **Depuis la 0.47.0 il rend la main toutes les
  256 Kio** (254 tranches), et un autre client est servi entre deux : son attente la plus longue
  y est de 7 à 9 ms, 25 ms sans KVM, surtout la reprise, qui reste un seul appel, et la tranche qui la
  suit. Un mot qui ne garde pas le zéro coûte dix effacements entiers au plus, un par essai,
  l'écran déjà rendu mais le retour refusé jusqu'au dernier. Si le premier essai de retour échoue, cette reprise a lieu la
  dernière image encore affichée, et retarde d'autant les essais suivants. Le budget se juge
  entre deux regards : une suspension ou des lectures lentes s'y ajoutent. Durées jamais mesurées sur une vraie carte. **Un pilote hostile peut
  l'occuper en continu**, en répétant `OP_RENEW` ou en alternant `OP_SHOW` 0 et 1 : chaque accord
  attend un rafraîchissement. Un bureau honnête et animé fait presque de même. Une cadence
  minimale n'y suffirait pas ; piste, à prévoir avant le bureau : un fil à part, comme celui de `quartz-gpud`
  pour la même révocation. La forme en est arrêtée (un second point d'appel, que ce fil est seul
  à recevoir), rien n'en est codé : il faut d'abord un journal et un tampon de messages par fil.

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
