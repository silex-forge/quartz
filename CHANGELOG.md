# Journal des versions de Quartz

Format : `## X.Y.Z — AAAA-MM-JJ · « titre »`, la version la plus récente en
tête. Chaque commit est une version.

## 0.51.1 — 2026-12-29 · « La bonne taille, au bon moment »

- Essais seulement, aucun code changé : la taille de mémoire volée que la place annonce est vérifiée sur une seconde carte simulée (72 Mio au lieu de 104), et une image demandée pendant la répétition à blanc ne se lit prise qu'au rafraîchissement suivant de la carte ; deux mutants de la tranche 9 y survivaient.

## 0.51.0 — 2026-12-29 · « Répétition générale »

**Sujet sensible** : gestionnaire de périphériques, carte d'affichage allumée. Aucune construction n'écrit
dans une vraie carte Intel (`PAGES_PROVEN_FREE` reste faux). Rien n'a encore tourné sur une vraie carte.

- **La reprise de l'écran se joue à blanc** (constructions d'essai `quartz-devmgr/essai-repetition` et
  `quartz-igdd/essai-repetition`, manifeste `igd-repetition`) : le vrai chemin, du prêt au retour, dix secondes
  de mire comprises. Ce qui se lit vient de la carte, dont le balayage donne le rythme ; la table et
  l'adresse montrée vont dans une copie, les pixels dans de la mémoire ordinaire. La carte n'est projetée
  qu'en lecture, et le code qui y écrirait n'est pas compilé dans cette construction. L'écran ne change pas.
- **Ce qu'elle mesure, au journal** : la place des images dans la mémoire volée, à comparer à la
  réservation de la carte (dette D8) ; la durée du jugement, de la préparation, de la plus longue bascule et
  du retour ; la lecture de la mémoire volée ; la pile servie du fil de l'écran. Les deux lignes de fin du
  prêt se disent aussi dans `essai-reprise`. **Les durées de préparation et de retour de la répétition sont
  prises en mémoire vive ordinaire** : elles ne valent pas pour la mémoire volée, plus lente, et le journal
  le dit.
- **Une seule carte se répète** : 8086:7d55. Toute autre, 8086:7d51 comprise, est refusée avant que ses
  registres soient projetés ou prêtés (scénario `igd-repetition-refus`).
- **Un pilote et un gestionnaire dépareillés se refusent** : l'un construit pour la répétition, l'autre pour
  la reprise, ils n'ont pas la même empreinte, et rien n'est prêté.
- **La mémoire volée ne se cherche que d'une carte connue** : le gestionnaire lit la version de l'affichage
  avant tout autre registre, et s'arrête là si ce n'est pas la bonne.
- **Le verrou devra nommer ce qui a été prouvé** : même vrai, `PAGES_PROVEN_FREE` n'ouvre que la puce, la
  place et les tailles d'une ligne `Measured`. Il n'y en a aucune.
- **Joué sous QEMU** : `igd-repetition`, sur une carte Intel feinte, registres et table calculés
  (`essai-carte-feinte`) : les boucles des deux services dépassent pour la première fois leur abstention.
  Le scénario a trouvé un défaut de la répétition elle-même : le noyau ne dérive la mémoire ordinaire qu'avec
  le cache d'ordinaire.
- **Non prouvé** : que la carte suive une table écrite, que la mémoire volée garde ce qu'on y écrit, et à
  quelle vitesse. Aucune durée relevée sous QEMU ne vaut pour une vraie carte.

## 0.50.0 — 2026-12-29 · « Tant qu'il est dû »

**Sujet sensible** : mémoire reprise à un pilote, gestionnaire de périphériques. Aucune construction
n'écrit dans une vraie carte Intel (`PAGES_PROVEN_FREE` reste faux).

- **Un prêt abandonné n'est plus oublié** (construction d'essai). Après dix essais, rien n'est reprêté,
  comme avant ; mais les images restent dues : le fil de l'écran les redemande, à 200 ms au moins
  d'une demande à l'autre, sans fin et sans attendre leur reprise. Faite, elles sont effacées et relues ; si
  l'écran du micrologiciel était revenu et l'est encore, la table est rendue aussi, sinon l'écran est
  perdu. Jusque-là l'ancien détenteur y écrit encore, et le journal dit qu'elles ne sont pas reprises.
- **Deux essais ne se suivent plus de trop près quand l'attente manque** : sans horloge, et si le noyau
  refuse aussi d'attendre, l'essai n'a pas lieu et n'est pas compté. Le premier est toujours fait ; aucun
  autre avant que l'heure ou l'attente reviennent, l'heure seule suffisant.
- **Livré : prendre, couper la maîtrise du bus et épingler sont bornés** : 256, 16 et 64 fois par
  fonction, par droit et par fenêtre de 10 s, celle des réclamations, ouverte à la première demande comptée. Au-delà,
  l'état 4, sans rien changer. **Conséquence** : `quartz-gpud` épingle à chaque changement de définition ;
  passé 64 épingles en 10 s, image de départ et curseur compris, il reste sans image jusqu'au suivant.
- **Prouvé sous QEMU** : `igd-enlisement`, reprise retardée de 32 s, finie dix secondes après l'abandon :
  mémoire pleine à l'abandon, faute de page du pilote, puis mémoire à zéro, lue de l'extérieur.
  Le pilote redemande la mémoire par sa première porte ; le prêteur compte ses refus, pendant la dette et
  pendant l'effacement, que cet essai suspend jusqu'au premier : l'effacement joué n'est donc pas à sa
  vitesse. `igd-demandes` (nouveau) : jusqu'au refus, chaque demande est servie exactement autant que
  promis, seule puis avec les autres, et une fenêtre ne se rouvre qu'à 10 s de la précédente ; ce contrôle
  a son propre essai (`essai-pilotes.py essais`). Un tiers, à 101 000 réponses par seconde quand il est seul, en gardait 207
  pendant des épingles sans fin, il en garde 52 000 ; pour la mémoire DMA, 9 500 puis 57 000 ; pour la
  coupure du bus, 17 700 puis 57 000 ; pour les registres, 57 000 avant comme après.
- **Le refus du noyau a son mutant** : pris pour une reprise faite, il rend `igd-refus` rouge
  (`scripts/mutants-services.py`). Cette liste ne se jouait plus, un de ses textes étant devenu
  double ; corrigé, et une partie de la liste ne joue plus que ses propres scénarios intacts. Seuls ses
  mutants 53 et 75 à 77 ont été rejoués ; les deux derniers, nouveaux, rendent `igd-enlisement` rouge.
- **`igd-revocation` rouge une fois sur quatre sans KVM sur deux cœurs : cause trouvée**, dans le
  scénario. Après une attente abandonnée, la reprise peut finir entre deux essais ; la faute du
  pilote précède alors la ligne du gestionnaire, et le scénario ne l'admettait pas.
- **Les scénarios jugent moins la vitesse de la machine** : une reprise trop courte pour mesurer l'attente
  du tiers le dit et n'est plus une erreur (`igd-revocation`, `igd-projections`) ; un tiers non mesuré en
  est une (`igd-demandes`).
- **Reste de la dette D11** : une demande refusée, ou qui ne coûte qu'une réponse, n'a pas de borne de
  nombre ; sous QEMU, elles ont pris près de la moitié du fil. Les bornes valent par fonction et par droit
  (2,2 s par fenêtre aux durées mesurées les plus longues), en nombre fini, sans budget commun. Un prêt
  abandonné n'est pas redit au journal, et confirmer l'écran Intel peut retenir son fil 250 ms à chaque
  nouvelle demande ; une reprise longue *dans* le noyau une fois
  le prêt abandonné n'est pas jouée ; sous
  l'IOMMU, une série d'épingles a fait attendre un tiers 186 ms, cause non cherchée ; rien n'est mesuré
  sur une vraie carte ; un gestionnaire mort avant la reprise n'efface rien. L'absence de
  fuite après de nombreux refus du noyau n'est pas éprouvée.

## 0.49.1 — 2026-12-29 · « Deux façons de le tracer »

Outillage seulement ; aucun service ne change. **La 0.49.0 n'a pas été étiquetée** : son nouveau
travail de CI était rouge au premier scénario, `igd-absente`. Cette version la remplace.

- **La trace de QEMU se lit dans ses deux formes.** Quatre scénarios (`igd-absente`, `igd-leurre`,
  `igd-adoption`, `igd-reprise`) y cherchent ce que dit le port série, pour dater les écritures
  dans la configuration de la carte. L'évènement `serial_write` y a changé de texte entre QEMU 10.2.1
  (celui de la CI) et 11.0 ; seule la forme nouvelle était lue. Le service, lui, marchait.
  Les deux formes sont essayées au chargement du script.
- **Un scénario rouge dit de quoi le comprendre** : version de QEMU, KVM ou non, fin du journal et de
  la trace.
- **Prouvé** : le rouge de la CI reproduit à l'identique avec QEMU 8.2.2, puis les quatorze scénarios
  verts avec lui et le micrologiciel de la CI (OVMF 2025.11), comme avec QEMU 11.1. QEMU 10.2.1
  lui-même n'est joué que par la CI.
- **Limite trouvée** : avec l'OVMF 2024.02 d'Ubuntu 24.04, quel que soit QEMU, le noyau ne prouve pas
  ses échéances fines sur les cœurs secondaires, et les scénarios à quatre cœurs échouent en le
  disant. Rien n'est contourné.

## 0.49.0 — 2026-12-29 · « Seize fois, deux secondes »

Une borne livrée, sur les réclamations ; le reste est en construction d'essai.
`PAGES_PROVEN_FREE` reste faux, aucune construction n'écrit dans une carte Intel.

- **Une fonction ne se réclame que seize fois, à un même droit, par fenêtre de 10 s** ouverte à la
  première réclamation (sujet sensible : gestionnaire de périphériques ; livré). Réclamer remet la carte en service, sur le fil qui répond à tous : un
  pilote qui réclamait la sienne en boucle l'occupait à volonté. Au-delà, l'état 4, sans rien
  changer : il garde sa carte. Deux droits qui nomment la même puce ont chacun leur compte
  (deux fois seize, donc) ; quatre au plus en même temps, un cinquième droit est refusé jusqu'à la
  fin d'une fenêtre. Un pilote honnête réclame une fois par démarrage. Sans horloge, la fenêtre ne finit pas.
- **Une reprise des images est attendue deux secondes par essai, dix essais au plus** (construction
  d'essai).
  Le noyau ne l'abandonne pas, et le pilote en choisit la durée dans son quota : un troisième fil
  fait l'appel, celui de l'écran attend, puis passe à l'essai suivant, qui remontre l'image du
  micrologiciel et attend la même reprise. Après dix essais, le prêt est abandonné et la dette
  dite : rien n'est effacé sous le pilote, rien n'est reprêté.
- **Corrigé, construction d'essai** : un prêt que le noyau refuse à moitié rend ce qu'il avait
  obtenu ; il gardait ses projections, et l'emprunt suivant échouait.
- **La CI joue enfin l'écran Intel** : un travail à part (`./check.sh --igd-only`,
  `scripts/igd.sh`) construit Basalte, passe format, lints et marques d'essai sur les programmes
  bâtis, que la CI sautait faute de Basalte, puis les quatorze scénarios `igd-*`. Mesuré en clone
  neuf : 288 s en tout, pour un plafond de 900 s. La porte locale
  les joue aussi (`IGD=0` pour les sauter ; refusé avec
  `REQUIRE_IGD=1`, et de même pour `GPU`).
- **Corrigé : `igd-reprise` était rouge depuis la 0.48.0**, et personne ne le rejouait. La carte de
  QEMU, qui n'est pas d'Intel, y est refusée plus tôt qu'avant, sans un mot : le gestionnaire le
  dit maintenant (construction d'essai), et le scénario attend cette ligne. Ce scénario ne passe
  donc plus par l'examen de la mémoire volée du gestionnaire, qu'aucun scénario ne joue.
- **Prouvé sous QEMU**, par le vrai noyau, l'écran et la table feints ; `igd-insistance`,
  `igd-projections` et `igd-refus` rouges avant :
  - `igd-insistance` : la carte réclamée sans pause pendant 22 s. Exactement 15 réclamations
    servies, puis 16, puis 16, la première fenêtre comptant aussi celle du démarrage, dont l'heure
    est relevée ; chacune s'ouvre 10,0 s après la précédente ; environ 27 000 réponses par seconde au tiers. Sans la borne, sur 12 s,
    93 025 servies et 13 305 réponses par seconde ;
  - `igd-projections` : le pilote projette 1 601 fois les images. Avant, une seule attente de
    4,6 s ; après, deux attentes abandonnées à 2,0 s et la fin vue à la troisième, un tiers
    attendant 20 ms au plus (une tranche) ;
  - `igd-enlisement` et `igd-tache`, pannes **injectées** : une reprise qui ne finit jamais, dix
    attentes d'au moins et d'à peine plus de deux secondes ; un mot où le gestionnaire écrit autre
    chose que zéro, et que QEMU y voit, dix effacements entiers, chaque tranche
    une fois et dans l'ordre, ce seul mot manquant à chacun, et aucune attente expirée. Puis l'abandon ;
  - `igd-refus`, deux refus **provoqués** mais vrais du noyau : un double demandé avec un droit de
    trop, la dérivée est fermée, et l'emprunt accordé à la demande suivante ; une reprise demandée sans le
    droit de reprendre, dont l'erreur suit le chemin ordinaire : essai manqué aussitôt, puis reprise
    faite et mémoire effacée. Un seul cycle : que rien ne fuie au fil de nombreux refus n'est pas joué ;
  - la pile du fil de l'écran, mesurée en marche : 2 472 octets sur 65 536 dans `igd-revocation`, 2 552 au
    plus dans `igd-tache`, sans KVM.
- **Avec l'IOMMU de QEMU**, les quatorze scénarios sont verts aussi (en local, pas dans la CI).
- **Sans KVM**, les quatorze scénarios sont verts sur quatre cœurs. Les cinq nouveaux y ont leurs
  seuils : 500 ms de retard admis à un tiers et à la fin d'une attente (241 et 139 ms vus sur deux
  cœurs), contre 40 ms sous KVM. `igd-tache` et `igd-refus`, qui comptent des essais, ne projettent
  la mémoire que deux fois : verts trois fois de suite sur deux cœurs. La reprise d'`igd-projections`
  dure plus de 20 s en émulation pure : l'abandon au dixième essai n'est admis que là. Celle de 129
  projections a dépassé 14 puis 18 s sur deux cœurs : `igd-revocation` y a rougi une fois sur quatre,
  les treize autres scénarios non. Le travail de CI se sert de KVM s'il l'a, et s'en passe sinon.
- Les neuf scénarios d'avant gardent leurs seuils ; ceux qui comparent deux captures de l'écran
  attendent que le noyau ait fini d'y peindre ses dernières lignes, ce qui les rendait rouges une
  fois sur quatre passes.
- **Non prouvé** : rien sur une vraie carte ; la pile du chemin Intel, 4 832 octets, n'est que
  calculée (l'écran feint n'y passe pas) ; la durée d'une reprise au quota entier, 4 096 projections.
- **Bloquant avant d'ouvrir l'écriture** (dette D11) : un prêt abandonné n'est jamais effacé, même si
  la reprise finit ensuite ; jusque-là, l'ancien détenteur garde les projections pas encore
  défaites. **Reste ouvert** aussi, et livré : prendre, couper la maîtrise du bus et épingler
  (`OP_TAKE`, `OP_QUIESCE`, `OP_PIN`) ne sont ni bornés ni mesurés, et un pilote hostile peut
  encore occuper par eux le fil qui répond à tous.

## 0.48.1 — 2026-12-29 · « Le dossier d'abord »

Outillage seulement ; aucun service ne change. **La 0.48.0 n'a jamais été étiquetée** : sa CI était
rouge. Cette version la remplace.

- **`scripts/services.sh` crée `target/services`** avant d'y écrire ce que dit cargo. Dans un clone
  où Basalte est construit et aucun service ne l'a encore été, le travail « scénarios QEMU de la
  carte graphique » de la CI s'arrêtait là.

## 0.48.0 — 2026-12-28 · « Marquées, toutes »

Rien de livré ne change ; `PAGES_PROVEN_FREE` reste faux.

- **`quartz-pci/essai-leurre` porte une marque d'essai** (`QUARTZ-TEST-BUILD: quartz-pci
  essai-leurre`) : demandée seule, elle donnait un `quartz-devmgr` sans marque, que
  l'assemblage aurait accepté. Tous les services lient `quartz-pci` : avec elle, tous la portent.
- **La porte lit les fonctionnalités dans les `Cargo.toml`** (`marques-essai.py`) : une nouvelle
  fonctionnalité sans marque est une faute, dans un service comme dans une bibliothèque, ou si
  son nom n'est pas de ceux que la livraison refuse (`essai-*`, `simulation`) ; celles que cargo
  tire d'une dépendance facultative comptent aussi. Seule exception, nommée :
  `quartz-nvmed/ecriture`, livrable.
- **Les programmes jugent, pas les sources** : la porte construit chaque fonctionnalité d'essai
  seule, de service comme de bibliothèque, et cherche sa marque dans tous les services qui la
  lient, directement ou non. Une marque en commentaire, sous une autre condition ou dans un
  module jamais compilé est donc une faute. Trois fonctionnalités des pilotes Wi-Fi restent sans
  marque, connues et dites.
- **Demandées ensemble, elles sont toutes marquées** : dans les 18 combinaisons des scénarios
  (`check.sh`) et dans toute image d'essai (`services.sh`), chaque programme porte la marque de
  chaque fonctionnalité que cargo a activée pour lui, demandée ou entraînée. Une combinaison que
  ni l'un ni l'autre ne construit n'est pas jugée.
- **La construction livrée refuse toute fonctionnalité de Basalte**, dont `test-hooks`, qui n'a
  pas de marque ici : un service qui l'aurait demandée passait.
- **Un fil à part prête l'écran** (sujet sensible : gestionnaire de périphériques ; construction
  d'essai `essai-reprise` seulement). Un pilote hostile, en répétant ses demandes ou en faisant
  durer la reprise de ses images, faisait attendre tous les autres pilotes. Le fil a son propre
  point d'appel, la porte de l'écran (`What::Screen`, 8), que prend le pilote de la carte ;
  `OP_BORROW`, `OP_SHOW`, `OP_RENEW` et `OP_RETURN` n'existent plus que là. Le fil principal lui
  dit seulement que la carte est réclamée de nouveau, et ne l'attend jamais. Changement de
  comportement : cette réclamation est accordée avant que l'écran soit rendu ; rien n'est alors
  prêté au nouveau pilote, comme avant. Une demande envoyée ensuite est refusée ; une demande
  déjà engagée l'est aussi, sauf si elle a passé son dernier contrôle avant la réclamation, et ce
  qu'elle prêtait est alors repris aussitôt.
- **La construction `essai-revocation` ne prête plus rien après une relance du gestionnaire** :
  il pouvait mourir avant d'avoir effacé les images, et son successeur les reprêtait pleines. Le
  chemin Intel le refusait déjà. Si le noyau refuse le fil de l'écran, le gestionnaire rend ce
  qu'il avait obtenu et ne réessaie plus à chaque réclamation, ce qui usait son quota.
- **Prouvé sous QEMU**, par le vrai noyau, l'écran et la table feints ; chacun rouge avant :
  - `igd-revocation` : le pilote projette 129 fois 63 Mio, puis demande sans pause pendant trois
    secondes, chaque demande durant 100 ms. Un tiers, qui interroge le gestionnaire et lui
    reprend sans cesse les registres d'une autre carte, attendait 100 ms pendant ces demandes et
    245 ms pendant la reprise ; il attend 1 à 7 ms pendant les demandes, et 20 ms au plus
    pendant la reprise comme pendant l'effacement, 40 ms sur un seul cœur (deux tranches).
    La reprise et l'effacement sont jugés à part. Le pilote meurt en touchant à la dernière de ses
    projections, après qu'une faute de page a arrêté son fil dans la première ;
  - `igd-reclamation` et `igd-emprunt` : la carte réclamée pendant qu'une demande, montrer une
    image ou emprunter, est admise et pas encore jugée une dernière fois. Le gestionnaire
    d'essai (`essai-engagement`) la retient et en écrit le témoin ; le pilote ne réclame qu'après
    l'avoir lu. Accordé en 0,8 à 1,8 ms, la demande étant encore retenue 100 ms : la
    réclamation n'attend ni elle, ni la reprise qui la suit. Cette demande, puis les deux
    portes, refusent ;
  - `igd-relance` : le gestionnaire tué pendant le prêt ; la mémoire, encore pleine vue de QEMU,
    n'est pas reprêtée. Seul `quartz-devmgr/essai-relance` obéit à cet ordre, et seulement
    pendant un prêt : ailleurs, un pilote ne peut pas interrompre ainsi l'effacement.
- `quartz-rt` : `Say::alone` écrit une ligne sans rien partager avec les autres fils, et
  `Buffer::on_page` sert à un fil lancé par le service.
- Mutants de la CI en neuf tranches : la 6 touchait son plafond (1 584 s sur 1 680 ici) ; les 5, 6
  et 9 prennent 1 127, 1 015 et 937 s. Aucun plafond relevé, aucun mutant retiré.
- **Non prouvé** : tout ce qui touche un vrai écran, une vraie table ou une mémoire sans cache ;
  un échec de reprise, d'effacement ou d'horloge ; plusieurs fils du pilote qui écrivent. Une
  réclamation qui tombe entre le dernier contrôle et la réponse n'est établie que par lecture : la
  réponse part, et ce qu'elle prêtait est repris au tour suivant. Le refus du fil par le noyau n'a été joué qu'à la main. La pile du fil n'est que calculée (4 832 octets sur
  64 Kio), jamais mesurée en marche sur le chemin d'une vraie carte.

## 0.47.0 — 2026-12-28 · « Reprises pour de bon »

Sujet sensible (mémoire reprise à un pilote vivant). Rien de livré ne change :
`PAGES_PROVEN_FREE` reste faux, et tout ce qui suit est en construction d'essai.

- **La fin d'un prêt est jouée par le vrai noyau** (scénario QEMU `igd-revocation`), sur la
  mémoire d'une carte VGA ordinaire : un fil du pilote y écrit sans cesse et ne demande rien ; à
  l'échéance, `memory_revoke` la lui reprend, et une faute de page dans cette mémoire arrête
  le fil. Le pilote, encore vivant, demande à garder l'écran : le refus lui dit la reprise
  faite. Il touche encore à la mémoire, et en meurt ; chaque ligne du journal ne peut
  s'écrire qu'après la précédente. Le gestionnaire efface 64 800 Kio et les relit. QEMU lit la même
  mémoire de l'extérieur : pleine avant, à zéro après, et encore deux secondes plus tard.
  Sans la reprise, le même scénario échoue : l'effacement est réécrit par le pilote.
- **Ce que ce scénario ne prouve pas** : l'ordre avec un vrai écran et une vraie table, qui y
  sont **feints** et répondent toujours oui (dette D12) ; une mémoire lue sans cache ou écrite
  en écriture combinée (sous KVM, c'est de la mémoire ordinaire) ; la reprise à un pilote qui
  a plusieurs projections ou copies, ou dont plusieurs fils écrivent ; un échec de reprise, d'effacement ou d'horloge.
- **Cette construction d'essai ne prête que la mémoire de la carte VGA de QEMU** : la carte
  doit se lire 1234:1111 dans sa configuration, et sa page de contrôle annoncer assez de
  mémoire. Une vraie 8086:7D55 ou 8086:7D51 est refusée avant l'adoption, comme toute carte
  d'affichage sauf virtio-gpu, qui se met en service comme d'ordinaire et n'a rien à emprunter : ce chemin ne passe pas par `PAGES_PROVEN_FREE`, et n'écrit donc jamais dans une
  carte Intel. Ce refus est essayé sur l'hôte (`quartz-pci`, `tests/leurre.rs`), celui d'une
  carte trop petite sous QEMU (`igd-revocation-refus`).
- **Mesuré là, donc sur une mémoire de QEMU et pas sur celle d'une carte** : effacer et relire
  deux images de 1920 × 1080 prend 11 à 14 ms, de 3840 × 2160 44 à 55 ms ; sans KVM, 134 à 208 et 521 à 793 ms.
  Une vraie mémoire volée, lue sans cache, sera plus lente, de combien n'est pas connu.
- **L'effacement rend la main** toutes les 256 Kio (`takeover::SLICE`), et le gestionnaire
  sert un autre client entre deux tranches : un tiers l'interroge sans cesse, et il ne s'est
  jamais passé plus de 7 à 9 ms entre deux de ses réponses (18 à 25 ms sans KVM). L'effacement,
  daté sur la même horloge, en dure 48 au moins : des réponses sont donc arrivées pendant. Le
  scénario échoue si cet écart, ou la plus longue absence du gestionnaire (6 à 7 ms, 15 à 25 ms
  sans KVM, reprise et journal compris), atteint la moitié de l'effacement. La promesse ne change pas : « rendu » exige que la somme des mots relus à zéro
  soit tous les mots.
- **Une heure manquée à n'importe quelle étape d'un essai de rendre**, même revenue depuis, et
  cet essai ne compte pas : la machine du prêt le retient elle-même, sans dépendre de qui
  l'appelle.
- Conséquence pour un pilote : « rendre » peut n'être confirmé qu'à une demande suivante.

## 0.46.0 — 2026-12-28 · « Les images reprises, puis effacées »

Sujet sensible (mémoire reprise à un pilote vivant ; écrire dans une carte allumée).
**Construction d'essai seulement, et toute écriture y reste fermée**
(`PAGES_PROVEN_FREE` faux) ; rien de livré ne change. Vérifié sur carte simulée, où le
noyau n'est que représenté : la révocation de ces pages n'a jamais été jouée.

- **À la fin du prêt, le gestionnaire reprend les deux images au pilote, puis les efface**
  (dette D12), quelle qu'en soit la cause : retour demandé, demande refusée, silence, mort.
  Le pilote les tient d'une dérivée révocable dont le gestionnaire garde la poignée
  (`memory_revoke`, Basalte 0.38.0). La table n'est rendue, et le retour dit confirmé,
  qu'ensuite, **chaque mot des deux images relu à zéro**. Restent pleines : celles que le noyau
  refuse de reprendre, celles d'une mémoire déplacée ou qui ne garde pas les zéros, ou un
  gestionnaire mort, ou une horloge muette devant un écran qui ne revient pas (dette D12).
- **L'ordre est dans la machine du prêt** (`takeover::Loan`) : deux états, `Revoking` et
  `Erasing`, et les images ne vont que de `Pages::Lent` à `Revoked`, puis `Erased`. Elles se
  redemandent au noyau dès le premier essai de retour, réussi ou non ; elles ne s'effacent que
  l'image du micrologiciel vue balayée, ou au dernier essai si elle ne revient pas. Une reprise
  refusée ou un effacement incomplet compte comme un essai manqué.
- **Une heure manquée pendant une attente compte aussi** : `Clock::pause` le dit, et la
  demande la retient (`hour.rs`) ; jusque-là, une lecture perdue par l'attente elle-même
  passait inaperçue. Un essai de rendre, effacement compris, ne compte alors pas.
- **`State::Lost` et le journal disent ce qui reste** : images effacées, non effacées, ou
  non reprises.
- **Le pilote n'efface plus rien** : il retire sa projection avant de demander le retour.
  S'il y écrit encore une fois la reprise faite, une faute de page le tue. Conséquence, le
  gestionnaire mort, l'écran reste figé sur la dernière image au lieu de devenir noir, et le
  pilote meurt d'ordinaire à l'image suivante sans dire l'écran perdu (dette D11).
- **La fonctionnalité `simulation` de `quartz-igd` porte une marque d'essai**
  (`QUARTZ-TEST-BUILD: quartz-igd simulation`), que l'assemblage peut refuser sans interroger
  cargo. Rust ne promet pas qu'elle arrive dans tout binaire : la porte construit avec elle
  chaque service qui peut lier la bibliothèque (`quartz-igdd`, `quartz-devmgr`) et vérifie
  qu'il la porte et serait refusé (`marques-essai.py simulee`). Un binaire qui activerait la
  fonctionnalité sans rien nommer de la bibliothèque ne la lie pas : il n'a ni la marque, ni
  rien de la simulation.
- **`quartz-igd` a deux tranches de Miri** (quatorze en tout) : 493 s d'un tenant, 254 s et
  233 s ensuite. Trois de ses fichiers passent à la tranche 6 des mutants, la 8 approchant de
  son plafond. Aucun plafond n'est relevé.

## 0.45.0 — 2026-12-28 · « Deux images, un seul état du prêt »

Sujet sensible (écrire dans une carte allumée ; qui décide de ce que l'écran montre).
**Construction d'essai seulement, et toute écriture y reste fermée**
(`PAGES_PROVEN_FREE` faux) ; le service livré reste le passage à blanc. Rien n'a été
essayé sur une vraie carte : la bascule est vérifiée dans les scénarios d'une carte
simulée, et seule l'abstention est jouée sous QEMU.

- **Le pilote bascule deux images** (`quartz_igd::takeover::Swap`) : il copie les zones
  abîmées dans l'image cachée, la fait montrer, et attend que la carte en prenne
  l'adresse avant de toucher à l'autre. Le compteur de rafraîchissements est suivi d'une image à la
  suivante : inchangé plus de 100 ms, de la fin du dernier regard qui l'a vu avancer au
  début du suivant, l'écran est quitté. La reprise d'une image fixe de la 0.44.0 est remplacée.
- **La table d'adresses reste au gestionnaire** (dette D12) : il la lit, y pose les
  entrées et les retire. Le pilote ne reçoit que les pixels de ses deux images, effacés.
  `What::StolenTable` disparaît du registre. Il ne juge que la mémoire qu'il projette, et
  relit les entrées de l'image demandée avant chaque présentation ; avant la première,
  celles des deux images et de celle du micrologiciel.
- **L'état du prêt est une seule machine à états, pure** (`takeover::Loan`), tenue par le
  gestionnaire : libre, table posée, image commandée, image montrée, retour dû, balayage
  confirmé, rendu, perdu. **Une demande n'est accordée que par l'état où elle finit**
  (`granted`) : un écran rendu en chemin n'accorde rien d'autre que « rendre ». « Montrée »
  veut dire que le gestionnaire a vu la carte prendre l'image et son compteur avancer ;
  « gardée », que ce compteur a avancé depuis le dernier accord. L'échéance court aussi pendant la demande. Ce qu'elle n'admet pas est un refus, et un refus finit le prêt. « Rendu » demande
  que l'image du micrologiciel ait été **vue balayée**, même si aucune autre n'a été
  montrée, puis la table rendue. Chaque état est essayé face à chaque événement, et des
  suites au hasard vérifient ses invariants.
- **Le pilote ne nomme plus d'adresse** : emprunter, montrer (un rang), garder et rendre
  sont quatre demandes distinctes (`OP_BORROW`, `OP_SHOW`, `OP_RENEW`, `OP_RETURN`), qui
  portent toutes l'empreinte de ce que le pilote a compris de l'écran et de la mémoire
  volée. Différente de celle du gestionnaire, elle ne donne ni image ni retour confirmé.
- **Sans horloge, rien ne se prête** : une seule lecture de l'heure manquée pendant une
  demande la refuse et finit le prêt ; le pilote dit l'écran perdu, et revoit l'heure et son
  prêt après chaque appel reçu, avant d'y répondre. Les
  essais de rendre s'attendent alors l'un l'autre sans être comptés. Le journal dit
  `no clock`, et non plus un pilote muet.
- **Devant un pilote mort, figé ou muet, le gestionnaire commence à reprendre l'écran**
  (dette D11) : dès la table posée, deux secondes sans nouvelle et il remontre
  l'image du micrologiciel, puis rend la table, dix essais comptés au plus. Le pilote efface ses
  images en quittant, si la mémoire volée est toujours où il l'a trouvée ; mort, il les laisse en mémoire volée, et à l'écran peut-être si aucun
  essai n'est confirmé (dette D12, bloquante avant le bureau). Restent dits en dette : gestionnaire mort, panique du noyau invisible,
  compositeur mort, et un pilote compromis vivant, qui dessine ce qu'il veut.
- **`STATUS_LOST`, « écran perdu »** : tant que le gestionnaire n'a pas confirmé le retour
  de l'écran du micrologiciel, le pilote le dit à toute demande, au lieu de laisser croire
  au compositeur qu'on le voit, y compris quand un emprunt est refusé après avoir touché la
  table (`STATUS_OWED`) ou que les images prêtées n'ont pas pu lui servir. En service, il répond
  avant d'interroger de nouveau le gestionnaire ; au démarrage, il l'interroge une fois d'abord. Seul qui interroge le
  pilote l'apprend.
- **Un écran à moins de vingt rafraîchissements par seconde n'est plus repris** (dix
  jusqu'ici) : sa confirmation ne tiendrait pas dans les 250 ms données à la carte. Le
  gestionnaire le juge lui-même avant d'écrire, et le passage à blanc livré le dit aussi
  (`would abstain`). Le compte se fait à un rafraîchissement près : jusqu'à
  24 par seconde (23,976 compris), l'écran peut être refusé.
- **`essai-bascule`** : `quartz-igdd` sert les images du compositeur par le protocole de
  la carte graphique, sans curseur matériel. Compilée seulement, aucun scénario ne
  l'exécute. `essai-reprise` montre une barre qui traverse une mire, dix secondes.
- La construction livrée refuse aussi la fonctionnalité `simulation`.
- `rt::device::Region::copy` : d'une mémoire projetée à une autre, sans tampon.

## 0.44.1 — 2026-12-27 · « Miri en treize tranches »

Outillage seulement : ni le code, ni les essais, ni les services ne changent.

- **`tests/accel.rs` de `quartz-wire` a sa propre tranche de Miri**, la treizième. La
  CI de la 0.44.0 (a5709f5) jouait la tranche 7 en 1 265 s pour un plafond de
  1 080 s, tous les essais verts ; ce fichier en prenait 666. D'après les durées de ce
  run, chaque tranche tient sous 65 % de son plafond, inchangé. Le plafond local de la
  nouvelle est de 900 s, et non de 570 s : le fichier prend 669 s ici, et une tranche ne
  coupe pas un fichier.
- README et manuel : nombre de tranches de Miri et des mutants remis à jour.

## 0.44.0 — 2026-12-27 · « Reprendre l'écran, et le rendre »

Sujet sensible (écrire dans une carte allumée ; prêter une table qui peut viser
toute la mémoire physique). Le chemin d'écriture existe, **en construction
d'essai seulement** ; le service livré reste le passage à blanc. **Rien n'a été
essayé sur une vraie carte** : tout est prouvé sur une carte simulée, sauf
l'abstention, jouée aussi sous QEMU. La bascule des images du bureau n'y est pas :
une image fixe, montrée dix secondes, puis l'écran rendu.

- **`quartz_igd::takeover` sait reprendre l'écran allumé par le micrologiciel,
  montrer une image et tout rendre.** Un seul registre change, l'adresse du plan ; le
  reste est notre image, dans de la mémoire volée, et des entrées de table inutilisées. La
  table d'avant est gardée **dans la mémoire du pilote**. L'image est relue avant la
  première entrée ; chaque entrée est comparée à la copie, écrite, relue. Un verdict
  négatif du passage à blanc interdit la reprise.
- **Une image n'est tenue pour montrée que si la carte la balaie sans s'arrêter** :
  l'adresse ne la quitte pas, le compteur de rafraîchissements ne s'arrête, ne recule
  ni ne bondit, aucune faute nouvelle n'est dite. Les pixels, eux, ne se jugent qu'à
  l'œil : une traduction ancienne gardée par la carte ne se verrait dans aucun
  registre lu.
- **La table n'est rendue qu'une fois l'image du micrologiciel vue balayée**, à cet
  essai comme aux suivants (dix au plus), et d'après la seule copie. Une entrée
  qu'un autre a changée est laissée, à la pose comme au retour, et la table n'est
  alors pas dite rendue ; un instant reste entre lire et écrire (D13). Tout n'est dit
  rendu que si l'image du micrologiciel est encore entière à la fin.
- **Une reprise par démarrage, et pas de restitution après la mort du pilote.** Rien
  n'identifie un démarrage : un pilote relancé ne peut pas savoir si ce qu'il trouve
  est de lui. Il n'écrit rien. Mort image montrée, elle reste à l'écran
  jusqu'au redémarrage de la machine (`docs/design/dettes.md`, D11). **Bloquant avant
  tout branchement au bureau** : une image restée peut imiter une invite (D12).
- **Rien ne s'écrit encore, et c'est le gestionnaire qui le garantit**
  (`quartz_igd::Gate`, `PAGES_PROVEN_FREE`) : que les pages de mémoire volée visées
  soient libres n'est pas démontré (D8). Tant que cette constante est fausse, il
  refuse l'adresse d'une image et tout prêt en écriture, quoi que le pilote demande.
- **La carte simulée refuse tout ce qui n'est pas prévu** : registre inconnu,
  adresse, valeur, ordre, barrière ou relecture manquante, table rendue sans
  balayage vu. Elle traduit elle-même les adresses et garde ses traductions. L'écran
  y est jugé sur ses pixels à chaque rafraîchissement, et la mort jouée **à chacun**
  des accès, lectures et attentes comprises, puis regardée soixante
  rafraîchissements. Ses refus d'une image sont ceux du vrai gestionnaire : la même
  porte. Miri ne joue que quatre des essais de reprise, trop longs sinon ; la crate
  interdit `unsafe`.
- **Une carte allumée ne prête plus que quinze pages de registres**, celles que
  l'examen lit, au lieu de 2 Mio, toujours sans droit d'écriture
  (`What::DisplayRegisters`, par suites, `DISPLAY_RUNS`). Prendre ses registres en
  bloc est refusé. **Rupture pour un pilote tiers** de carte adoptée ; aucun
  n'existe.
- **`quartz-devmgr/essai-reprise`** ouvre la carte une seule fois, par le premier
  gestionnaire du démarrage (relancé, il n'ouvre rien), au seul droit par puce, si le noyau dit son DMA traduit (`dma_confined`). La table
  d'adresses se confie en lecture ; en écriture, elle et la mémoire volée ne se
  confient que porte ouverte. L'adresse de l'image, c'est **le gestionnaire qui
  l'écrit** (`OP_SHOW`) : sur le tuyau allumé, et pour deux images seulement, celle du
  micrologiciel et celle qu'il calcule lui-même, entières dans la table. Le
  confinement, et l'écran, qui doit être resté celui de la réclamation, sont relus avant
  chaque prêt en écriture et chaque image nouvelle, jamais pour revenir à celle du
  micrologiciel. Aucune page de registres ne se prête en
  écriture : celle du plan porte aussi le transcodeur et des moteurs qui écrivent
  d'autres registres.
- **Basalte 0.44.1** (`0426086`) : dit si le DMA d'une carte est confiné, confie la
  mémoire volée et la table d'adresses des 8086:7d51 et 8086:7d55, et garde lisible
  l'image du micrologiciel sous l'IOMMU.
- **`quartz-igdd/essai-reprise`** et le manifeste `igd-reprise` jugent la
  reprise de l'image fixe, puis s'arrêtent au refus du gestionnaire : ils ne montrent
  rien aujourd'hui. `scripts/marques-essai.py livree` refuse ces deux fonctionnalités
  dans la construction livrée. Nouveau scénario `igd-reprise` : sur la carte de QEMU, qui
  n'a pas de mémoire volée, le gestionnaire n'ouvre rien et le pilote s'abstient.

## 0.43.0 — 2026-12-27 · « Lire l'écran »

Sujet sensible (un droit nouveau sur les registres d'une carte allumée). Un
passage à blanc, **en lecture seule** : rien ne reprend encore l'écran. Rien ne
change pour les assemblages existants : le service n'est dans aucun manifeste
livré, et son droit n'ouvre rien à qui ne tient pas `registry:0x02030000`.

- **`quartz-igd` et `quartz-igdd` examinent les cartes Intel intégrées**
  (affichage 14.00 : 8086:7d55 et 8086:7d51). Le service lit l'écran que le
  micrologiciel a allumé et écrit au journal les registres, sous les noms du
  relevé fait sous Linux, puis ce qu'il en comprend : tuyau, taille, pas, adresse
  de l'image, avancée du balayage, taille de la mémoire volée, entrées de table
  qu'une reprise viserait, et le verdict (reprise permise par les registres, ou la
  raison de s'abstenir). Puis il se termine ; l'écran reste à `quartz-fbd`.
- **Le pilote n'écrit ni dans les registres, ni dans la table, ni dans la
  configuration de la carte.** Le gestionnaire ne prête d'une carte allumée que ses
  registres, sans droit d'écriture ; sous QEMU, le noyau refuse de les projeter
  autrement, et une écriture par la projection du service est une faute de page.
  `quartz_igd` ne connaît que « lire » ; ni table d'adresses, ni mémoire volée, ni
  DMA, ni interruption ne sont confiées. La promesse s'arrête à ce pilote : la
  console du noyau, elle, peint les lignes du journal dans l'image du micrologiciel
  tant que personne ne l'a prise.
- **Le verdict juge le relevé que le journal montre.** Les registres sont lus d'un
  trait, avant d'être écrits ; repris à la fin, ils doivent être les mêmes (états
  d'auto-rafraîchissement et de sous-alimentation exceptés), sinon le journal le dit
  et le verdict est une abstention. Ce qui changerait puis reviendrait entre les
  deux relevés ne se voit pas. Des
  puits d'alimentation muets (tout à un), une carte qui peut s'endormir, un
  compteur d'images qui recule ou bondit, une attente écourtée : abstention aussi.
- **Le journal de l'examen est privé, à ne pas publier brut** : il dit la définition
  et les durées de la dalle. Les bases physiques de la mémoire volée y sont
  masquées (`GSMBASE=0x***00000`), sauf dans une construction d'essai
  (`quartz-igdd/essai-adresses`).
- **Une carte d'affichage ne se met jamais en service** : mesurer ses BAR ou
  programmer une interruption l'éteindrait. `quartz_pci::charge` en décide d'après
  l'inventaire **et** la relecture ; si les deux diffèrent, pour quelque fonction
  que ce soit, elle est refusée. Seules les deux cartes Intel s'adoptent, par un
  droit par puce ; toute autre carte de classe 03, hors virtio-gpu, est refusée
  sans qu'un de ses registres soit lu.
- **Écrire dans une configuration PCI demande un `Permit`**, que `charge` ne
  fait que pour la fonction à mettre en service ; le reste du temps, le
  gestionnaire projette ces pages en lecture seule.
- **Cartes virtio (réseau, graphique)** : une mise en service du transport qui échoue
  remet d'abord la carte à zéro et attend qu'elle le confirme, puis rend projections,
  poignées, interruption et fenêtre de l'hôte. Une carte qui ne confirme pas peut
  encore viser sa mémoire : tout reste alors au pilote, et le journal le dit.
  Scénario `reseau-refus`, avec et sans IOMMU.
- **Une réclamation qui échoue rend sa part de l'arène DMA**, si elle n'avait
  encore été confiée à personne.
- **Une attente ne tourne plus sans fin sur une horloge figée** :
  `quartz_wire::delay::pause` rend `Error::Frozen` quand elle répond sans avancer
  (16 réveils de suite). Un sommeil dont le noyau ne reviendrait pas n'est pas couvert.
- **La porte contrôle la construction livrée** (`marques-essai.py livree`) : d'après
  cargo, aucune fonctionnalité d'essai n'y est active, `essai-adresses` comprise, et
  aucun binaire ne porte de marque d'essai.
- **Dettes écrites** dans `docs/design/dettes.md`, dont un contrôleur NVMe refusé, qui
  garde ses ressources comme avant : le pilote NVMe ne change pas.
- `rt::device::Region` n'est plus `Copy` (**rupture** pour qui la copie) : une
  projection retirée ne peut plus servir. `Region::unmap` rend l'erreur du noyau ;
  `Region::release` retire la projection puis ferme la poignée, et la garde si le
  retrait est refusé. `rt::virtio::Mapped` tient une carte projetée : ses vues
  l'empruntent, elle ne peut être rendue tant qu'il en reste une.
  `device::attach` devient `Functions::attach`, qui demande un `Permit`.
  Une région en lecture seule ignore les écritures, une projection refusée à
  mi-chemin est défaite. `Config` ne se construit plus que par `Functions::open`.
- Scénarios `igd-absente`, `igd-leurre` et `igd-adoption` (manifeste `igd`) :
  l'écran ne change pas d'un pixel, et QEMU compte zéro écriture dans l'espace de
  configuration de la carte après le départ de Silex. QEMU ne compte pas les
  écritures de registres : là, la preuve est la projection sans droit d'écriture.
- **Ce qui n'est pas prouvé** : aucune vraie carte n'a été lue. Sous QEMU, l'examen
  s'arrête à la version de l'affichage ; le reste n'est joué que sur une carte
  simulée. Que l'image du micrologiciel se suive dans la table d'adresses n'est pas
  vérifié : la table n'est pas lue. Ni une carte virtio qui ne confirme pas sa remise
  à zéro, ni les échecs du pilote graphique n'ont été provoqués dans une machine.

## 0.42.0 — 2026-12-27 · « La place d'un grand écran »

Sujet sensible (mémoire de la carte confiée plus loin, quota de la fenêtre).
Pour Opale 0.14.0. Pour un moteur de rendu qui ne demande rien de neuf, les
droits ne changent pas ; mais son quota grandit, sa première image est préparée
d'avance, et ce qu'il confie est repris même quand la carte refuse ou se tait.

- **Un droit de plus sur la poignée d'un blob, si le moteur le demande**
  (`FLAG_SHAREABLE`, 2, à `OP_BLOB_CREATE`). Exactement :
  - *Qui le donne, à qui.* Le pilote seul, et au seul moteur de rendu que nomme le
    manifeste, pour un blob que ce moteur vient de créer dans sa séance. Le
    moteur peut alors remettre la poignée à qui il peut joindre un message : dans
    Silex, le pilote et ceux qui l'appellent, donc le bureau. Le pilote ne sait
    pas à qui elle va, et ne le juge pas : c'est au manifeste de ne donner
    `endpoint:opaled` qu'au bureau.
  - *Ce qu'il permet.* La poignée porte lire, écrire, projeter et **transmettre**,
    au lieu des trois premiers. Elle ne désigne que ce blob, jamais le reste de la
    fenêtre, et ne se projette qu'avec `ACCESS_REVOCABLE`. Elle ne porte ni le
    droit de dupliquer, ni celui de reprendre. Qui la reçoit a au plus ces
    droits ; Opale retire « transmettre » : le bureau ne peut pas la passer plus
    loin (joué sous QEMU, ici avec un destinataire d'essai : la poignée lui
    arrive sans ce droit, le noyau refuse qu'il la transmette, la reprenne ou en
    fasse un double, et sa projection est une faute de page dès la destruction
    du blob, avant que la plage resserve). Un moteur hostile pourrait le lui laisser : il ne
    livrerait jamais que sa propre mémoire de rendu.
  - *Comment il est repris.* Le pilote garde la poignée d'auteur, la seule qui
    porte « reprendre ». À `OP_BLOB_DESTROY`, à « au revoir », au bonjour suivant
    et à la mort du moteur, il demande la reprise au noyau : toute poignée venue
    de la sienne meurt, et toute projection est ôtée, chez le moteur comme chez
    qui l'a reçue. La carte ne détruit le blob et la plage ne ressert qu'après
    la réponse du noyau ; sans elle, la plage est condamnée. La mort du moteur se
    voit à son témoin de vie, regardé une fois par seconde (`SWEEP_NS`). Ensuite
    seulement, et une fois répondue la commande en cours (une seconde au plus),
    les blobs sont repris **l'un après l'autre**, chacun après que la carte a
    rendu le précédent : les derniers restent visibles de qui les tient plus
    longtemps qu'une commande, sans borne fixe si la carte ou le noyau sont
    lents. Aucune plage ne ressert entre-temps. À la mort du pilote,
    le noyau reprend tout. Y toucher ensuite est une faute de page, chez le
    bureau aussi : Opale lui donne une écriture qui y survit.
  - *Sans le drapeau*, rien ne change : les droits d'avant, au bit près. Tout
    autre drapeau est refusé, et `FLAG_SHAREABLE` seul aussi.
- **Une séance tient 192 Mio de la fenêtre au lieu de 128**
  (`quartz_wire::accel::SESSION`). Le compte, pour un écran de 3840 × 2160 :
  deux sorties, 63,3 Mio ; un tampon d'échange, 31,6 ; les deux tampons d'une
  surface partagée plein écran, 63,3. Soit un peu plus de 158 Mio :
  128 n'y suffisaient pas, et la surface repassait par la copie. Il reste une
  trentaine de Mio pour de plus petites : une seule surface plein écran est
  partagée à la fois. Le quart restant d'une fenêtre de 256 Mio aide à trouver un
  trou, sans le garantir : un blob veut une plage d'un seul tenant, que le
  morcellement ou une plage condamnée peuvent refuser (`STATUS_WINDOW`).
- **Un blob que la carte refuse de rendre n'arrête plus la reprise des autres.**
  Avant, ce refus fermait l'accélération et plus rien n'était repris au moteur ni
  à qui il avait confié une poignée, jusqu'à la mort du pilote. Maintenant la
  plage de ce blob est condamnée, elle seule ; la demande reçoit `STATUS_DEVICE`,
  la séance continue. Le pilote en retient 64 ; à la suivante, il ne saurait plus
  ce qu'il ne doit pas redonner : l'accélération ferme jusqu'à sa relance.
  Reprendre est l'affaire du noyau : cela se fait aussi
  derrière une commande que la carte ne finit pas, et quand l'accélération est
  condamnée (contexte que la carte refuse de détruire, réponse incohérente).
- **La première image vient plus vite** : l'image neutre et le contexte de copie
  sont préparés après l'ouverture de la séance (`Stage::prepare`), un lot de
  commandes à la fois, quand personne n'a appelé le pilote depuis 5 ms, jamais
  derrière une commande accélérée. Un appel, de l'écran ou du moteur, qui arrive
  pendant un pas attend la fin de ce pas et de lui seul : au plus un transfert de
  4 Mio, ou la création du contexte de copie. Un pas que la carte refuse se défait
  aux pas suivants, une commande à la fois, puis la préparation s'arrête : l'appel
  n'attend jamais deux réponses. Derrière une commande sans réponse, elle ne
  réveille plus le pilote. C'est une attente nouvelle, une
  fois par séance, pour tout moteur, même s'il n'offre jamais d'image ; et une
  carte qui se tait pendant un pas fait relancer le pilote au bout d'une seconde,
  comme pendant toute commande de l'écran. Ce qui n'est pas prêt se fait à la
  première image, comme avant.
  Sous QEMU avec Venus, sans relecture de l'écran par l'hôte, montrer la première
  image prend 6 à 8 ms en 3840 × 2160 et en 1360 × 768, au lieu de 30 et de 15 ;
  des ordres de grandeur, trois tours.
- **Un refus passager du contexte de copie ne coûte qu'une image** : il est
  redemandé à la suivante, huit fois de suite au plus, et de nouveau après un
  changement de définition ou à la séance suivante. Avant, un seul refus privait
  l'écran des images du moteur jusqu'au changement de définition.
- **Banc : la soumission d'essai est une vraie commande de Venus.** Elle portait
  huit octets invalides ; le processus de rendu de l'hôte (virglrenderer 1.3.0) en
  meurt, et la barrière qui les suit reste parfois sans réponse :
  la trace de QEMU la montre partie et jamais revenue. Le pilote fermait alors la
  séance à bon droit, et le scénario était rouge. C'est maintenant
  `vkEnumerateInstanceVersion`, que l'hôte accepte toujours, et l'essai exige
  qu'elle soit prise. La carte muette reste jouée, exprès, par `gpu-lent`.
- **Banc : `gpu-lent` échoue de nouveau à la moindre fuite** : une plage condamnée
  ou une commande refusée y sont des fautes, et la séance fermée doit avoir tout
  rendu avant que la suivante ouvre.
- **Banc : `gpu-reprise` et `gpu-repos` veulent quatre cœurs libres.** Chaque
  projection ôtée attend que tous les processeurs l'aient oubliée ; si l'hôte en
  a suspendu un, chacune attend son tour, et le délai d'une seconde peut passer.

## 0.41.1 — 2026-12-26 · « À l'heure, jusqu'à la carte »

Aucun changement des protocoles ni du pilote de carte graphique ; celui du
Wi-Fi Realtek relit sa carte moins souvent quand rien ne passe, celui de l'USB
sans interruption toutes les 10 ms.

- **Basalte 0.39.0** (`9aedd65`) : une attente finit à son échéance, et non plus
  au battement suivant de 10 ms. Les échéances sont tenues avec une granularité
  de 10 µs ; ce n'est pas une borne du retard, qu'un cœur occupé ou des
  interruptions rapprochées allongent. Tout ce qui attend la carte en profite ;
  Opale 0.13.3 en donne les mesures.
- **Sous QEMU, il faut `+invtsc`** (`-cpu host,la57=off,+invtsc`), que le banc
  demande maintenant avec KVM. Sans lui le noyau garde ses échéances de 10 ms ;
  il dit ce qu'il fait : `timer: fine deadlines: yes`, ou `no` et la raison.
- **Le banc lit ce que le noyau dit tenir** et l'écrit à la fin de chaque
  scénario. Pas d'échéances fines, ou rien de dit, sur une machine qui les
  permet : l'essai échoue ; ailleurs, il dit qu'elles n'ont pas été jouées. Une mesure de temps, et
  un scénario qui juge une durée (`gpu-reprise`, `gpu-lent`,
  `gpu-opale-bloque`, `gpu-opale-retenu`), refusent de se faire sans elles.
- **Le quota de la carte passe de 28 à 44 Mio** dans le manifeste d'essai du
  moteur de rendu (`opale`), comme dans Silex, et la réserve du système de 128 à
  144 Mio. Le pilote y prend l'image de balayage : en 3840 × 2160 elle fait
  31,6 Mio à elle seule, et le banc ne pouvait rien montrer.
- **Wi-Fi (RTL8851BE) : la relecture ralentit quand rien ne passe.** Cette carte
  est relue sans interruption, toutes les 2 ms demandées, que le battement
  arrondissait à 10 : tenues, elles auraient fait 500 réveils par seconde au
  repos. Elle est relue après 2 ms tant que des trames passent ou qu'une
  association est en cours, puis 4, 8 et enfin 10 ms, comme avant. Pas essayé
  sur la carte.
- **Les autres attentes courtes des services**, relues une à une :
  - USB **sans interruption** : 8 ms demandées, soit 125 réveils par seconde au
    repos au lieu de 100 ; ramené à 10 ms, rien n'exigeant 8. Avec interruption,
    500 ms. Aucune autre attente ne réveille plus souvent au repos ;
  - carte graphique : 1 ms, seulement pendant une reprise de mémoire ou, sans
    interruption, une commande en vol, et une seconde au plus ; ensuite 100 ms ;
  - réseau, disque et partitions : une seconde. PS/2 : 100 ms, au milieu d'un
    paquet seulement ;
  - attentes actives, que le battement n'arrondissait pas et qui ne changent
    pas : carte graphique 20 µs (sans interruption), VirtIO et NVMe 100 µs, PS/2
    et xHCI 1 ms, toute pause d'au plus 0,5 ms des pilotes Wi-Fi ;
  - démarrage et arrêt du Wi-Fi Intel (AX211) : pas de 1 ms, repos de 5 et de
    25 ms, tenus au lieu d'être arrondis au battement ; ses délais comptent le
    temps passé, non les essais, et ne changent pas. Au repos, il n'attend qu'un
    message ;
  - démarrage du Wi-Fi Realtek : les attentes de 1 ms répétées (alimentation, boîte aux
    lettres du micrologiciel) durent maintenant ce que Linux leur donne, 5 à
    21 ms, au lieu de dix fois plus : une marge qui n'était pas voulue disparaît.
    Pas essayé sur la carte.
- **`gpu-sans-reprise` ne dépend plus de qui parle le premier** : sous ce noyau,
  le moteur d'essai annonce la faute attendue avant que le témoin ait fini de
  peindre, et le banc la prenait pour un échec. Seule cette ligne, au mot près,
  est permise ; toute autre faute du moteur reste un échec. Le moteur d'essai
  l'écrit d'un seul coup : un autre service pouvait la couper en deux.
- **Une ligne interdite arrête un scénario même si celle qu'il attend est là** :
  le banc rendait la main sans regarder.
- **`gpu-opale-bloque` prouve que l'attente retient la carte** : barrière remise
  et acceptée, puis attente, puis seulement la suspension, au bout du délai.

## 0.41.0 — 2026-12-26 · « Prêté, donc repris »

Sujet sensible (mémoire partagée avec la carte, démontage de projections).
**Rupture pour le moteur de rendu** : un blob se projette désormais avec
`ACCESS_REVOCABLE`. Opale jusqu'à la 0.13.0 ne le fait pas : elle n'obtient
aucune mémoire de ce pilote.

- **La fenêtre de la carte ressert.** Jusqu'ici chaque fermeture de session la
  consommait : 256 Mio tenaient huit sessions en 1080p, deux en 4K, et un
  bureau ferme la sienne à chaque verrouillage. Le pilote reprend maintenant
  chaque blob au moteur de rendu (`memory_revoke`), attend que la carte
  confirme l'avoir retiré, puis redonne la plage.
- **Une projection gardée est une faute de page** de celui qui y touche, plus
  jamais une vue sur le blob suivant.
- **L'écran n'attend pas la reprise**, que le client peut rendre longue : un fil
  à part la fait. Une seconde après son départ, si le pilote n'en tient pas
  l'issue, la session est condamnée, elle seule.
- **Limite qui reste** : si le noyau refuse de reprendre une plage, elle est
  condamnée jusqu'à la relance du pilote (`gpu: range not taken back,
  condemned…`), et manque à la fenêtre ; plus de 64, l'accélération se ferme. La
  demande qui l'a causé reçoit `STATUS_DEVICE`, jamais `STATUS_OK`.
- **Témoin de vie** : une mémoire que son auteur peut reprendre est refusée au
  bonjour (elle ne dirait pas sa mort) ; le témoin doit porter les droits lire et
  projeter. Pour tous les services qui guettent la mort d'un client (carte
  graphique, disque, réseau, Wi-Fi), toute réponse du noyau qui ne dit pas le
  payeur vivant vaut sa mort, et non plus `PeerClosed` seul.
- À la mort du pilote, le noyau reprend tous les blobs avant sa relance : un
  moteur de rendu qui touche encore les siens en meurt.
- **À savoir** : l'image 2D et le curseur ne se reprennent pas et ne s'effacent
  pas. Un compositeur relancé sous la même étiquette retrouve la dernière image
  de celui d'avant ; une autre étiquette reçoit `STATUS_BUSY`.
- Scénario `gpu-reprise`, sur quatre processeurs : douze blobs d'un quart de la
  fenêtre à la suite, chaque ancienne projection sondée ; un blob projeté 4 000
  fois (96 sous le plafond de 4 096 du noyau), toutes sondées ; vingt blobs
  repris à un fil qui y écrit sans relâche, arrêté chaque fois par une faute de
  page ; vingt sessions de 95 Mio (trois images de
  3840 × 2160 et un anneau), chaque page écrite et relue, les quatre
  projections de la session d'avant sondées à leur première et à leur dernière
  page. `gpu-sans-reprise` : le même contre un pilote qui ne reprend rien, qui
  doit être pris. `gpu-temoin` : un témoin repris par son auteur. Les trois
  demandent une carte Venus ; la CI publique n'en a pas et dit les sauter.
- **Non essayé** : un refus du noyau de reprendre n'est joué que sur le modèle.
- Basalte 0.38.1 épinglé (0.33.0 avant).

## 0.40.2 — 2026-12-26 · « Le verrou, comparé »

Aucun pilote ne change : essais seuls.

- **`gpu-opale-bureau` compare le verrouillage d'Opale 0.13.0** : après « tout
  oublier », l'écran montre l'image 2D du client, puis une image toute noire,
  puis le bureau confié de nouveau, trois captures comparées au pixel. Le
  journal du moteur et du pilote montre que la séance a continué : aucune
  fermeture ni réouverture, des images remises d'une en une, une seule entre le
  verrouillage et le retour. Le banc calcule lui-même l'image du retour. Ce
  scénario demande donc Opale 0.13.0.
- **Sans argument ni `GPU_VENUS`, `scripts/gpu.sh` saute ses cinq scénarios de
  la carte accélérée, en le disant, quand `virgl_render_server` ne démarre
  pas** : sans lui la carte s'annonce et rien ne répond. Le programme cherché
  est celui que virglrenderer lancerait. `GPU_VENUS=1`, ou un scénario nommé,
  les joue toujours.

## 0.40.1 — 2026-12-26 · « Cinq survivants »

Aucun pilote ne change : essais et découpage de la CI, rouge sur la 0.40.0
(c3c2fe2), qui n'a pas été étiquetée.

- **Cinq mutants de `stage.rs` survivaient** (ce que l'écran montre). Un essai
  pour chacun : une autre image dite changée hors de l'écran est montrée en
  entier ; la première image d'un moteur remplace toute celle du client ; une
  copie refusée, que l'hôte simulé écrit désormais quand même, ne laisse rien
  dans l'image suivante ; rien n'est copié dans une image peut-être à
  l'écran ; une bascule incertaine est oubliée une fois l'écran neutre.
- **Les mutants de la CI en sept tranches** : `quartz-wire`, seule dans la
  sienne, y prenait 2 489 s pour un plafond de 1 800 s. Aucun plafond n'est
  relevé, aucun mutant retiré.

## 0.40.0 — 2026-12-26 · « La carte dessine »

Sujet sensible (mémoire partagée avec la carte, ce que l'écran montre).
Trois tours de relecture indépendante. **Le chemin 2D est inchangé** pour ses
clients, et **l'image livrée de Silex ne donne cet accès à aucun moteur de
rendu** : seuls les manifestes d'essai `gpu` et `opale` en nomment un.

- **Accélération par Venus** (`quartz_wire::accel`, `quartz_virtio_gpu::accel`),
  sous QEMU : un contexte de rendu, des blobs de la mémoire de l'hôte, des
  soumissions dont l'issue est celle de leur exécution. Un seul moteur de
  rendu, celui que nomme le manifeste ; il n'a jamais l'écran.
- **Montrer son image** (`OP_BLOB_OFFER`, `gpu::OP_SHOW_BLOB`) : le détenteur
  de l'écran le demande, la carte en copie les zones changées dans l'image du
  pilote, aucun pixel ne passe par le processeur. L'offre finie, l'écran est
  neutre, noir, jusqu'à la présentation suivante du compositeur.
- **Deux refus au compositeur** : `STATUS_BLOB_TAKEN`, garder l'écran et
  montrer l'image suivante ; `STATUS_NO_BLOB`, recomposer toute l'image 2D
  avant de la présenter.
- **Session fermée** à la mort du moteur (témoin de vie), à son au revoir
  (`OP_BYE`), ou quand une commande ne finit pas : l'écran reste servi.
- **Régions de mémoire partagée de virtio sur PCI** (`transport::locate_shared`)
  et **fenêtre de l'hôte** au gestionnaire (`What::HostWindow`), jugées comme
  hostiles.
- **Limites** : la fenêtre de mémoire s'use, une plage confiée ne ressert qu'à
  la relance du pilote (Basalte ne sait pas encore retirer une projection),
  puis l'écran reste au chemin 2D ; relancer le pilote n'est sûr que si le
  moteur finit aussi ; un moteur qui triche peut écrire son image pendant la
  copie, et n'y mêle que les siennes. Rien sur une carte réelle, rien derrière
  l'IOMMU.
- **Essais** : `scripts/gpu.sh` joue chaque scénario de la carte graphique avec
  sa construction, et la CI le joue ; `gpu-venus`, `gpu-bonjour`,
  `gpu-rendu-mort`, `gpu-lent` et `gpu-relance` demandent une carte qui sait
  Venus : la CI les saute, et le dit. `scripts/marques-essai.py` : chaque
  construction d'essai porte sa marque. 257 mutants de plus.
- Détail : [l'accélération](docs/a-venir/opale-accel.md).

## 0.39.2 — 2026-12-24 · « Le journal ne dit pas où vous êtes »

Constat sur matériel réel (Quartz 0.39.1, carte Realtek), classé grave par
la relecture de l'assemblage : le journal, lisible dans le Terminal et gardé
d'un démarrage à l'autre, portait le nom de chaque réseau et des adresses
entières. Aucun pilote ne le fait plus, avec la forme de l'assemblage
(`aa:bb:cc:xx:xx:xx`, « name of N bytes »).

- **`quartz-wifid`** : une ligne par réseau, `wifi: network 1: name of 6
  bytes, aa:bb:cc:xx:xx:xx, channel 40, -69 dBm, rsn` (avant : le nom et
  l'adresse entière), et `wifi: address aa:bb:cc:xx:xx:xx, RFE type …` pour
  l'adresse de la carte, écrite même sans micrologiciel. Un nom hostile
  (commandes de terminal, saut de ligne) ne peut plus rien écrire.
- **`quartz-netd`** : `net: virtio-net at 00:03.0, address
  aa:bb:cc:xx:xx:xx, link up`. **`quartz-iwld`** masquait déjà, ses lignes
  sont inchangées.
- **Les types d'abord** (`quartz_wire::line::Line`, `discreet::Masked`) :
  une ligne du journal, dans tous les services, n'accepte qu'un texte du
  programme (`&'static [u8]`), des nombres, une adresse masquée et un texte
  du matériel nommé (`HardwareText`). Des octets reçus ne compilent pas.
  Une adresse se masque à un seul endroit, qui en perd trois octets.
- **Un module `journal.rs`** pour `quartz-wifid`, `quartz-netd` et
  `quartz-iwld`, seule sortie de chacun, qui ne reçoit aucun octet
  (`discreet::Seen`, `discreet::Eapol`, `efuse::Written`).
- **Lignes `eapol`** : le journal n'a pas de niveaux de détail, elles
  restent affichées. Elles portent le numéro de séquence, le bit de
  répétition et la longueur ; pour une trame de clé, aussi les informations
  de clé et le compteur de rejeu ; sinon « not a key » (une réponse
  d'identité 802.1X porte un nom d'utilisateur, dont ces deux champs
  pouvaient montrer des octets).
- **Sorties `Debug`** : tout type livré qui tient des octets (nom, adresse,
  trame, clé, micrologiciel, touches tenues) l'écrit à la main, ou figure
  dans une liste d'exceptions motivées. La requête de sonde de la RTL8851B
  montrait encore l'adresse entière de la carte dans la première rédaction
  de cette version (relecture de c9dccd8, M1) ; aucun service ne l'écrivait.
- **Numéros de série** : aucun service n'en lit (le modèle d'un disque NVMe,
  oui ; fabricant, produit et classe d'un périphérique USB).
- **Essais** : la carte simulée fait entendre des noms ordinaires et
  hostiles et donne son efuse ; les lignes `wifi: network`, `wifi: eapol` et
  `wifi: address` sont jugées à l'octet, et une fuite partielle compte
  (`quartz_essai::leaks` : quatre octets de suite). **Chaque scénario**
  échoue si une ligne d'un service porte une adresse entière ou le numéro de
  série du disque d'essai ; le scénario `wifi` (carte prêtée, hors CI, pas
  rejoué ici) exige la forme exacte de ses lignes. `scripts/lignes-wifi.py`,
  dans `check.sh`, reste en seconde ligne. Il énumère tous les types qui
  dérivent `Debug` (second `derive`, `cfg_attr`, alias d'octets compris) et
  refuse un `derive(Debug)` qu'il ne sait pas lire.
- **Miri** : `leaks` prépare le texte une fois ; sous Miri, les essais du
  journal jouent deux noms au lieu de quatre ou cinq (`discret.rs` y prenait
  1 198 s, au-delà du plafond d'une tranche). Hors Miri, tous.
  `journal.rs` de quartz-rtw89 passe de la tranche 5 à la tranche 10 : côte
  à côte sur les mêmes cœurs, la 5 va de 2 097 s à 910 s, la 10 de 452 s à
  694 s. Plafonds inchangés.
- **Fenêtres de quota** : le code de `quartz-iwld` a rétréci d'une page ;
  `wifi-intel-quota` et `wifi-intel-quota-leurre` se jouent à 424K ou 428K
  (428K ou 432K avant), `wifi-intel-quota-part` à 440K ou 444K (444K ou
  448K avant). Mesuré ; 420K, 432K, 436K et 448K sortent des fenêtres. Aucun
  manifeste ne change.
- **Vus rouges** : sur le code de la 0.39.1, le scénario `reseau` (ligne de
  `quartz-netd`) et les essais des sorties `Debug` ; les essais des lignes
  `wifi:` n'y compilent pas, leurs fonctions n'existaient pas. Sur c9dccd8,
  l'essai de la requête de sonde, celui de la fuite partielle, et
  `lignes-wifi.py` avec, un à un, les trous de la relecture.

## 0.39.1 — 2026-12-24 · « Les mutants en cinq tranches »

Correctif de l'intégration continue seule. **La 0.39.0 (3ba6882) reste sans
étiquette** : son travail « mutants » a dépassé ses 60 minutes
(`timeout-minutes`) et la CI a été annulée, tout le reste vert. **Code des
pilotes et des bibliothèques inchangé** depuis la 0.39.0 : `git diff 3ba6882
-- crates services` est vide hors manifestes et verrous (version).

- Les mutants de la CI se jouent en **cinq tranches parallèles** (matrice
  `mutants (tranche k/5)`, `MUTANTS_SHARD=k/5`), celles de
  `scripts/mutants-tranches.txt` : crates entières, ou fichiers d'une crate
  (`quartz-iwlwifi` en deux tranches). Même mécanisme que Miri : plafond
  local et plafond de la CI par tranche, ce dernier au plus 60 % du délai
  du travail ; `check.sh` vérifie la table, joue la tranche, avertit à 80 %
  du plafond et échoue au-delà. Le délai n'est pas relevé, aucun mutant
  n'est retiré : les 725 de la liste sont joués.
- Durées : lues dans le journal de la CI de 3ba6882 (run 51513197014),
  qui horodate chaque ligne : 617 mutants joués en 3 590 s avant
  l'annulation, les 108 restants (`quartz-iwlwifi` surtout) estimés à
  8,3 s chacun ; liste entière vers 4 480 s sur cet exécuteur à 4 cœurs.
  Celui de d70b744 (run 51459720441, 599 mutants en 2 244 s, vert)
  allait 1,34 fois plus vite sur les mêmes fichiers ; les plafonds se
  règlent sur le plus lent. Ce qui a fait passer la liste au-delà du
  délai : 126 mutants de plus (599 sur d70b744, 725 ici), presque tous de
  J3 dans `quartz-iwlwifi`, et des essais de cette crate plus lourds à
  chaque mutant (boot.rs : 1,9 s par mutant sur d70b744, 8,1 s sur
  3ba6882).
- **Marge mesurée, pas supposée.** Chaque tranche jouée par sa commande
  exacte de la CI (`MUTANTS_SHARD=k/5 ./check.sh --mutants-only`,
  `CARGO_BUILD_JOBS=4`, `CARGO_HOME` vide, hors ligne) dans un clone neuf,
  sur les cœurs 9-11 de la machine de travail : 1 326, 966, 991, 1 313 et
  919 s, les 725 mutants tués. Facteur entre cette machine et un exécuteur
  GitHub : mutants appariés par fichier et texte avec le journal horodaté
  de la CI. Travail « mutants » de d70b744 (vert, 23:05:06 → 23:42:45,
  2 259 s) : 541 mutants communs, 2 052 s contre 3 935 s ici, facteur
  0,52 ; exécuteur de 3ba6882, le plus lent vu : 560 communs, 3 280 s
  contre 4 123 s, facteur 0,80. **Retenu : 0,80.** Tranche la plus longue :
  1 326 × 0,80 = 1 060 s sur la CI, sous les 1 350 s qui laissent 25 % de
  marge au plafond de 1 800 s. Le facteur et les mesures sont dans la
  table (`facteur 80`, `mesure k s`), et `mutants.py tranches verifie`
  refuse une mesure ou un plafond local qui, ramené à la CI par le
  facteur, ne tient pas sous 75 % du plafond de la CI (plafonds locaux à
  1 680 s : 1 344 s) ; essais de ce contrôle (facteur absent, nul ou
  redit, mesure manquante ou redite, marge manquée).
- Seconde machine, cœurs 12-19, même commande : tranche 4 en 1 020 s,
  tranche 5 en 979 s, vertes.
- `miri-tranches.py` lit désormais chaque contrôle dans la seule tâche
  qu'il vérifie (matrice, variable, délai) : la tâche des mutants a aussi
  une matrice, placée avant celle de Miri. `mutants.py tranches …` réutilise
  ce code (un seul lecteur de table) ; essais des deux scripts dans la
  porte (matrice d'une autre tâche refusée, fichier oublié ou deux fois,
  plafond au-delà de 60 % des 60 minutes).
- `mutants.py` écrit la durée de chaque mutant (`[12 s]`).
- README et manuel du développeur : les tranches des mutants, et la table
  à tenir quand un fichier reçoit son premier mutant.

## 0.39.0 — 2026-12-24 · « Après ALIVE, le PNVM puis l'adresse de la carte »

Jalon J3 du pilote AX211. Après ALIVE, le pilote donne à la carte la
partie du PNVM de son SKU, initialise le micrologiciel comme
`iwl_run_unified_mvm_ucode` de Linux v7.4, lit la NVM et l'adresse MAC,
puis rend la carte. **Initialisé sur la vraie carte** (banc du 2026-12-24,
04:13) : PNVM donné, NVM lue, bandes et chaînes, adresse MAC lue, poignée
de main acquittée, carte rendue. Ce que cela ne prouve pas : aucune
émission radio, aucun balayage, aucune association ; rien sur Silex nu
(VFIO sous QEMU). Sans PNVM, les deux bancs précédents s'arrêtaient par
« PNVM data is missing ». Sujet sensible (DMA) : relecture indépendante
avant publication.

- **Banc réel du 2026-12-24, 04:13** (images de cet arbre avant commit) :
  J1, J2 et J3 réussis : `PNVM file, 55072 bytes, up to 5 DMA pages, in
  pieces`, `card at …, 477 DMA pages`, `firmware ALIVE, LMAC 89.…, image
  loader not seen, via INT`, `SKU 0x000610d1 0x00000000 0x00000000, PNVM
  version 0x9b0c876b, 2 pieces, 13660 bytes`, `PNVM given, firmware status
  0x00050001`, `INIT_COMPLETE, NVM 0x1290, 4 addresses, OTP filled`, `bands
  2.4 5 GHz, 11n 11ac 11ax, tx chains 0x00000003, rx chains 0x00000003, LAR
  on`, adresse MAC écrite masquée (`aa:bb:cc:xx:xx:xx`), `reset handshake
  acknowledged`, `firmware initialized (J3), serving none`. Carte rendue,
  réseau revenu en 5 s, 40 s en tout. L'état du PNVM vaut 0x00050001 avec
  le fichier, 0x00050005 sans : une observation, pas une règle (Linux ne
  le lit pas).

- **Banc réel du 2026-12-24, 03:30** (images de `70f7476`) : J1 et J2
  réussis, J3 arrêté avec le diagnostic complet, qui confirme la cause :
  `UMAC error 0x2010070d (PNVM data is missing), table 0x0024b5c0, valid
  0x00000007`, `LMAC error 0x00000071, table 0x002f7208, valid
  0x00000006`, `fault causes, CSR_INT 0x82000002, MSI-X 0x00000000`,
  `PNVM status 0x00050005, 2 frames not awaited`, puis `reset handshake
  not acknowledged in 200 ms`. Carte rendue, réseau de l'hôte revenu en
  5 s. Les tables d'erreur ont été lues aux adresses du fichier, égales à
  celles de l'ALIVE sur la vraie carte.
  - L'état 0x00050005 n'a pas de sens connu : Linux ne le lit pas
    (`iwl_pnvm_complete_fn` l'écrit au journal de mise au point et rend
    vrai quel qu'il soit) ; c'est la venue de la notification qui compte.
    Écrit tel quel au journal (filtré contre l'adresse), jamais jugé.
  - La poignée de main non acquittée après une faute est normale : Linux
    attend le même délai (`FW_RESET_TIMEOUT` = HZ/5, 200 ms), la tente
    aussi sur un micrologiciel en faute (l'état reste « démarré ») et
    l'écrit (« timeout waiting for FW reset ACK »), son commentaire disant
    que le micrologiciel est alors déjà mort. Le délai n'est pas trop
    court ; après un J3 réussi (banc de 04:13), elle est acquittée.
- **PNVM chargé** (`init::run` prend la partie retenue) :
  - le fichier arrive par l'entrée de démarrage `iwl_pnvm`
    (`boot-entry:iwl_pnvm`, comme le micrologiciel ; aucun `.pnvm` dans le
    dépôt, `QUARTZ_IWL_PNVM` pour l'image d'essai) ; il est vérifié tout
    entier avant la réclamation, et la plus grande partie qu'une carte
    pourrait recevoir (`pnvm::Pnvm::largest`) ajoute ses pages en fin de
    part (`boot::start_with`, `Layout::with_pnvm`) ;
  - après ALIVE, la partie est choisie comme `iwl_pnvm_parse` : SKU de
    l'ALIVE égal, puis un `HW_TYPE` égal à la MAC (`CSR_HW_REV`) et à la
    radio (`CSR_HW_RF_ID`) ; la ligne `iwl: SKU … , PNVM version …, N
    pieces, B bytes` le dit. Le vrai fichier de l'AX211 en porte quatre,
    toutes pour MAC 0x44 et radio 0x10D ; la carte du banc a le SKU
    `[0x000610D1, 0, 0]`, la première ;
  - posée comme `iwl_trans_pcie_ctx_info_v2_load_pnvm` : le fichier 89 a
    `FRAGMENTED_PNVM_IMG` (capacité 32, lue du TLV 30, longueur exacte
    comme Linux) : tableau de 64 adresses de bus en tête de réserve, puis
    chaque donnée à sa page ; sans la capacité, deux données exactement,
    bout à bout. Adresse et taille totale dans
    `iwl_prph_scratch.ctrl_cfg.pnvm_cfg` (octets 16 et 24), **avant** la
    sonnette, puis `PNVM_INIT_COMPLETE_NTFY` attendue 250 ms, comme
    `iwl_pnvm_load` ;
  - sans fichier, ou sans partie pour la carte, ou une partie plus grande
    que sa réserve : la ligne le dit (`no PNVM in the image, J3 not
    tried`), la carte est rendue, l'arrêt est propre à J2 (`firmware
    loaded (J2), no PNVM for this card, serving none`), sans essayer un J3
    voué à la faute. Linux, lui, sonne quand même ;
  - bornes : 64 données, 128 Kio de données par partie (`pnvm::BYTES_MAX`,
    `TooBig`), vérifiées avant toute copie ; l'`offset` d'une donnée n'est
    ni utilisé ni donné à la carte, par Linux comme ici.
- **Relecture de `f4da7ed`** (aucun grave ni moyen, quatre mineurs, tous
  traités ; le banc de 04:13 a tourné sur ce code moins ces quatre
  retouches de messages et de repli, il est à rejouer sur ce commit) :
  - q1 : les trois mots du SKU, choisis par le micrologiciel, passent au
    filtre de l'adresse avant d'être écrits (`init::said_sku`) ; la
    partie du PNVM se choisit toujours sur le SKU entier. Le SKU désigne
    un modèle, pas un exemplaire (limite de l'audit) ;
  - q2 : un PNVM refusé n'est plus dit « no PNVM in the image » après
    l'ALIVE : son sort est gardé (`boot::plan`, `PnvmPlan`) et la ligne
    du SKU redit la raison du refus ;
  - q3 : une cause par refus de pose : `Error::Pnvm` (aucune partie pour
    son SKU), `Error::PnvmReserve` (plus grande que sa réserve),
    `Error::PnvmPieces` (en un bloc, pas exactement deux morceaux), et un
    message pour chacune ;
  - q4 : un PNVM (même hostile, 97 pages au plus) qui ferait passer la
    part au-delà de 512 pages est seul écarté et dit (`PNVM file, …, set
    aside`) ; le micrologiciel se charge, J3 s'arrête comme sans PNVM ;
  - rouges d'abord, vus rouges : `a_refused_pnvm_keeps_its_reason` (q2),
    `a_part_larger_than_its_reserve_is_refused` et
    `one_block_takes_exactly_two_pieces` (q3),
    `a_pnvm_that_would_pass_the_bound_is_set_aside_not_the_firmware` (q4),
    `the_sku_written_is_filtered_against_the_address` (q1) ;
  - les trois points supposés de la relecture (la carte lit `pnvm_cfg` à
    la sonnette, `rest` sans horloge, fenêtres disjointes) : ce qui les
    établit est écrit dans les limites de l'audit ;
  - journal : 73 formes de ligne en 63 endroits (`scripts/lignes-iwl.py`).
- **Mutants en passe longue sur `f4da7ed`** (seconde machine, fichiers
  `pnvm`, `ucode`, `boot`, `init` et `delay`) : 166 joués, 165 tués. Un
  survivant : retirer « au moins une donnée » de la réserve passait (une
  partie vide, seule, demandait la page du tableau) ; tué par un essai de
  `tests/pnvm.rs`. Un mutant périmé (`stopped.masked = …`, disparu avec
  le filtre générique) réécrit sur `filter`.
- **Relecture de `b054d21`** (aucun grave ni moyen, six mineurs, tous
  traités, essais rouges d'abord) :
  - p1 : « garanti par le type » était trop fort. Après la réclamation,
    toute sortie passe par `part::exit`, qui demande un `Clear` ; la
    coupure de la maîtrise du bus rend le `Clear` elle-même
    (`part::cut`). Ce qui reste hors du type (`Clear::untouched`
    appelable partout, `Region` simple adresse) est vérifié par
    `scripts/lignes-iwl.py` : `process_exit` hors de `fail`, `exit`,
    `claim` et `bring_up`, `fail` après `bring_up`, `untouched` hors de
    `load`, `drive` et `basalte_main` sont refusés. Écrit ainsi dans le
    code et l'audit ;
  - p2 : couper la maîtrise du bus arrête une carte défaillante mais
    honnête, pas une carte hostile, qui peut ignorer le bit et mentir à sa
    relecture ; la barrière est l'IOMMU. Dit dans `OP_QUIESCE`, `devmgr`
    et l'audit ;
  - p3 : `park` ne tient plus un cœur à vide : sur une réception refusée,
    `quartz_wire::delay::rest` dort une seconde, sinon (horloge refusée)
    attend sans échéance sur un mot que personne ne réveille, sinon cède
    le cœur 1 000 fois ; une ligne le dit une fois. Trois essais ;
  - p4 : sans objet d'après le banc (adresses égales) ; écrit dans l'étude
    avec ce que fait Linux quand elles diffèrent : il avertit
    (`WARN_ON`) et prend celle de l'ALIVE ; ce pilote ne lit alors rien ;
  - p5 : après un J3 réussi aussi, l'état du PNVM, la version de la NVM,
    le nombre d'adresses et les chaînes passent au filtre de l'adresse
    (`Ready::masked`) ; essai d'un micrologiciel hostile qui les y écrit ;
  - p6 : total des octets borné (ci-dessus), `offset` sans usage, essais
    hostiles d'abord ;
  - la doc de `virtio_layout` remise à sa place dans `devmgr`.
- **Carte simulée** : elle lit `pnvm_cfg` à la sonnette, vérifie le
  tableau des adresses et chaque donnée à l'octet près (ou le bloc d'un
  seul tenant sans la capacité) ; sans PNVM elle répond 0x00050005 et lève
  à `NVM_ACCESS_COMPLETE` la faute du banc (UMAC 0x2010070D, LMAC 0x71).
  Essais rouges d'abord : `tests/pnvm_j3.rs` (10 essais : succès en
  morceaux et d'un bloc, faute du banc rejouée, aucun J3 sans PNVM, partie
  d'un autre SKU, réserve trop petite, une seule donnée d'un bloc, filtre
  après un J3 réussi), capacité 32 dans `tests/ucode.rs`, bornes et pages
  dans `tests/pnvm.rs`, repos de `park` dans `quartz-wire/tests/delay.rs`.
  `scripts/ucode-essai.py --pnvm` fait un PNVM d'essai pour le leurre.
- **Journal** : 73 formes de ligne en 63 endroits, toutes sous 120
  octets ; `iwl: PNVM not in the image, firmware status` devient `iwl:
  PNVM given, firmware status`.
- **Miri en onze tranches** : `arret.rs` (323 s) et `tests/pnvm_j3.rs`
  (160 s) forment la tranche 11, `init.rs` (264 s) et `pnvm.rs` (10 s)
  restent en tranche 10 (cœurs 9-11 ; ensemble, `init.rs` et `arret.rs`
  dépassaient le plafond local, 587 s pour 570). `boot.rs` : 359 s
  (315 s avant). La CI passe à `MIRI_SHARD=k/11`.

- **Banc réel du 2026-12-24, 00:05** (images de `bb03bff`, cette version
  avant son amendement) : J1 et J2 réussis ; ALIVE vu `via INT` seulement
  (la carte est en mode INT, aucune cause MSI-X : c'est la raison
  d'« image loader not seen ») ; la notification du PNVM et la réponse à
  `INIT_EXTENDED_CFG_CMD` sont venues ; puis `iwl: init stopped at
  NVM_ACCESS_COMPLETE, the card answered out of bounds`. Carte rendue,
  réseau de l'hôte revenu en 5 s, aucune adresse entière au journal.
  - Ce libellé était celui de `Error::Firmware`, qui couvrait aussi une
    faute levée par le micrologiciel (`SW_ERR`, `HW_ERR`) : la ligne ne
    disait pas laquelle des six causes possibles.
  - Hypothèse la plus forte, par lecture, non prouvée : l'assertion
    « PNVM data is missing » du micrologiciel (`FW_SYSASSERT_PNVM_MISSING`
    = 0x0010070D, que Linux reconnaît), le pilote sonnant le PNVM sans
    fichier. Le contrôle de bornes n'est pas desserré.
- **Arrêts diagnostiquables** (`init::Refusal`, `Stopped`) : chaque refus
  dit ses valeurs, en hexadécimal, jamais une charge ni l'adresse :
  - faute : `CSR_INT` et causes MSI-X, puis les tables d'erreur de la
    LMAC et de l'UMAC (code, `valid`, huit mots), lues dans la mémoire de
    la carte (`HBUS_TARG_MEM_RADDR`/`RDAT`, accès à la MAC tenu, comme
    `iwl_trans_pcie_read_mem`) à l'adresse que dit l'ALIVE (octets 20 et
    108), avant la remise à zéro ; « PNVM data is missing » nommé ;
  - tampon : l'entrée de l'anneau des rendus, le compte, l'identifiant ;
  - trame : la borne franchie (plus courte qu'un en-tête, plus longue que
    son tampon, plus longue que la réponse lue, état du PNVM manquant),
    le tampon, `len_n_flags`, groupe, numéro, séquence ;
  - toujours : les en-têtes des quatre dernières trames lues, l'état du
    PNVM, les trames non attendues. 49 formes de ligne au journal (34
    avant), toutes sous 120 octets (`scripts/lignes-iwl.py`) ; le banc les
    met toutes au verdict de J3.
- **Poignée de main avant l'arrêt** (`init::stop`), comme
  `_iwl_trans_pcie_gen2_stop_device` pour un micrologiciel qui l'annonce
  (bit 57 et version > 77 : le fichier 89) : sonnette
  `UREG_DOORBELL_TO_ISR6_RESET_HANDSHAKE`, `RESET_DONE` attendu 200 ms, le
  départ suit même sans accusé ; après J3 réussi comme manqué. Après J2
  seul, le départ reste celui mesuré au banc.
- **Carte simulée alignée sur la vraie** : mode INT (aucune cause MSI-X),
  notifications intercalées (à la séquence de la commande sans
  `SEQ_RX_FRAME`, et une trace de 200 octets avant chaque réponse), tables
  d'erreur dans sa mémoire, poignée de main. 13 essais nouveaux dans
  `tests/arret.rs` ; le fuzz « iwl-init » vérifie aussi que chaque échec
  rend la carte. La carte est démarrée jusqu'à ALIVE une fois par binaire
  d'essais puis copiée (`common::ax211::booted`) ; un essai démarre encore
  pour de bon et vérifie que la copie fait de même. Sous Miri, tests/arret.rs
  passe de 640 s à 122 s et tests/init.rs de 452 s à 213 s (cœurs 9-11) :
  les deux tiennent dans la tranche 10.
- **Relecture indépendante** (aucun grave ni moyen, cinq mineurs, tous
  corrigés, essais rouges d'abord) :
  - m1 : J3 garde le plan de la part vérifié au démarrage (`Alive`), au
    lieu de le recalculer d'un fichier qu'on lui passe ;
  - m2 : un refus du noyau pendant la prise des registres ou de la part
    (`registry::take`) se dit avec sa raison dans `iwl` et `wifi`, jamais
    « not given » ;
  - m3 : l'adresse MAC est un type opaque (`nvm::MacAddress`, sans
    `Debug` ni `Display`) ; trois octets pour le journal
    (`manufacturer`), les six seulement par `octets_for_mac_config` ; le
    `Debug` de `Ready` masque l'adresse ; essai qui formate tout et la
    cherche ; `lignes-iwl.py` refuse tout accès du service aux six octets ;
  - m4 : le premier tampon d'une commande vient de la copie locale, jamais
    relu dans la page DMA ;
  - m5 : sans carte, l'arrêt propre (code 0) quel que soit le quota ; le
    micrologiciel refusé ne fait sortir en code 4 qu'avec une carte,
    laissée intacte (la part à réclamer se compte sur le fichier : il faut
    le projeter avant). Scénario `wifi-intel-quota-leurre`. Les deux
    variantes ne refusent plus « DMA pages » partout : la ligne de devmgr le
    porte toujours, et l'attente s'arrêtait dès qu'une ligne attendue
    n'était pas encore entière (rouge intermittent sous charge) ; une ligne
    d'`iwl` sur la part est cherchée à la fin.
  - Points non vérifiés, tranchés dans l'étude : la taille de
    `NVM_GET_INFO` suit la table des versions comme Linux (fichier 89 :
    version 4, 468 octets) ; `iwl_pcie_gen2_enqueue_hcmd` ne tient pas de
    table des tailles pour la file de commandes ; la poignée de main
    ci-dessus.

- **Relecture du correctif `70f7476`** (aucun grave ni moyen, quatre
  mineurs, tous corrigés, essais rouges d'abord) :
  - n3 (antérieur au correctif) : la part DMA n'est rendue qu'après un
    arrêt **confirmé** de la carte. `ident::leave` rend `Ok(Quiet)`
    seulement si la carte a dit `MASTER_DISABLED` (Linux ne fait
    qu'avertir), sinon `Error::Master` (« its bus mastering not seen
    stopped ») ; une carte disparue n'est jamais confirmée. Dans le
    service, la part montrée à la carte reste `part::Shown` tant que
    `Quiet` manque, et `fail(b"receive")` ne se compile qu'avec un
    `part::Clear`. Une part `Shown` : `registry::quiesce` (`OP_QUIESCE`,
    réservé au détenteur), `devmgr` efface la maîtrise du bus dans la
    configuration PCI et la relit (`devmgr: <bdf> bus mastering cut`),
    puis le pilote sort en code 5 ; sinon il garde la part et ne sort
    jamais (`bus mastering NOT cut (…), DMA part kept, serving none`).
    Lu dans Basalte et écrit dans l'audit : à la fin de la part, le noyau
    la retire du domaine de la fonction, invalidation finie, avant toute
    nouvelle dérivation. Scénarios `wifi-intel-depart` et
    `wifi-intel-depart-garde` (fonctionnalités d'essai `essai-depart`,
    `essai-coupure-refusee`), sous KVM et avec l'IOMMU ;
  - n1 : les tables d'erreur ne se lisent qu'à l'adresse que donne le
    fichier (TLV 55 et 54, longueurs exactes, masquées de
    `FW_ADDR_CACHE_CONTROL`, comme Linux v7.4, qui n'a pas de plage fixe),
    et seulement si l'ALIVE dit la même, alignée (`init::error_table`) ;
    sinon la ligne dit pourquoi (cinq raisons, `init::Unread`) ;
  - n2 : le diagnostic est filtré contre l'adresse de la carte : trois
    octets consécutifs de la fin de l'adresse (fusibles ou OTP, lus avant
    la remise à zéro, jamais gardés), dans un sens ou dans l'autre, à
    cheval sur deux champs compris, mettent les champs à zéro (`iwl: N
    diagnostic fields cleared, …`) ; adresse illisible : dit ;
  - n4 : essais de l'accès à la MAC refusé pendant la lecture des tables
    et pendant la poignée de main, d'une adresse alignée mais absurde, de
    la raison du noyau sur `registry::take` (m2) ; m5 rejoué aux deux
    quotas où il se voit (412K et 416K), scénario
    `wifi-intel-quota-part` (part DMA refusée à 428K, dite avec sa
    raison) ; `wifi-intel-leurre` refuse aussi une attente refusée.
  - 58 formes de ligne au journal en 50 endroits, toutes sous 120 octets.
  - Mutants : 35 nouveaux (tables, filtre, arrêt confirmé, TLV, PNVM,
    `OP_QUIESCE`) ; cinq anciens récrits sur le code nouveau. Premier
    passage : cinq survivants. Deux portaient sur un contrôle redondant
    d'`error_log`, retiré avec eux (`error_table` est la seule porte) ;
    trois sont tués par des essais de plus (adresse à cheval vue d'un seul
    boutisme, adresse à l'envers, première partie PNVM fermée par une
    autre). Les 245 de `quartz-iwlwifi` et du registre de `quartz-wire` :
    tous tués.
  - Miri, tranche 10 sur les cœurs 9-11 : `arret.rs` 305 s (122 s avant :
    neuf essais de plus, filtre parcouru deux fois), `init.rs` 233 s,
    `pnvm.rs` 8 s, soit 546 s pour un plafond local de 570 s (96 %,
    au-dessus de l'avertissement de 80 %).
- **Analyse du PNVM** : `quartz_iwlwifi::pnvm` analyse le fichier PNVM
  comme hostile et retient la partie du SKU et de la carte comme
  `iwl_pnvm_parse`, plus strictement que Linux (fichier entier bien formé,
  TLV connus de taille juste, 64 données au plus, `MEM_DESC` refusé).
  18 essais, fuzz « iwl-pnvm » (la réserve couvre toute partie retenue),
  essai sur le vrai fichier si `QUARTZ_IWL_PNVM` le donne (aucun `.pnvm`
  dans le dépôt).

- **`quartz_iwlwifi::init`** (nouveau), dans l'ordre de Linux :
  - PNVM (ci-dessus) si le SKU de l'ALIVE n'est pas nul : partie posée,
    sonnette (`UREG_DOORBELL_TO_ISR6`), puis `PNVM_INIT_COMPLETE_NTFY`
    attendue 250 ms ;
  - `INIT_EXTENDED_CFG_CMD` (`IWL_INIT_NVM`), puis `NVM_ACCESS_COMPLETE` ;
  - pas de `PHY_CONFIGURATION_CMD` : Linux ne l'envoie qu'aux radios
    « hr », pas à « gf » ;
  - `INIT_COMPLETE_NOTIF` attendue 2 s ;
  - `NVM_GET_INFO`, dont la réponse doit avoir la taille exacte que dit la
    version de sa notification (468 octets en version 4, celle du fichier
    89) ;
  - adresse MAC lue aux fusibles, sinon à l'OTP (`nvm::mac_address`).
- **File de commandes** (`hcmd`) : une commande à la fois, TFD gen2 avec un
  premier tampon de 20 octets au plus, sonnette `HBUS_TARG_WRPTR`,
  réponse attendue 2 s. La réponse est reconnue à sa séquence, son groupe
  et son numéro ; le reste est rendu sans être lu.
- **Tampons de réception** : chaque tampon est suivi un à un. Un descripteur
  qui nomme un tampon que la carte ne tient pas est refusé. Chaque tampon
  est redonné une seule fois, l'indice d'écriture n'avance que par 8, et
  une attente lit un tour d'anneau au plus. `SW_ERR` et `HW_ERR` arrêtent
  tout ; tout échec rend la carte.
- **ALIVE** : SKU lu dans les notifications de version 6 et plus, tampon
  rendu deux fois refusé ; la ligne dit aussi où la cause a été vue
  (`via INT`, `via MSI-X` ou les deux), pour trancher « image loader not
  seen » au prochain banc.
- **`ucode`** : TLV `CMD_VERSIONS` lu comme Linux (`notif_version` : la
  première entrée qui convient, 99 tenu pour inconnu, entrées partielles
  ignorées, seconde table refusée).
- **Part DMA** : 472 pages pour `iwlwifi-ma-b0-gf-a0-89.ucode` (469 + 3 :
  premiers tampons des 128 TFD, commande en cours), 477 avec la réserve
  de son PNVM (5 pages), sous la borne de 512.
- **Journal du service** : PNVM, `INIT_COMPLETE` (version de la NVM,
  adresses, OTP), bandes et chaînes, et `iwl: MAC address aa:bb:cc:xx:xx:xx`.
  Les trois derniers octets ne sont jamais écrits ; `scripts/lignes-iwl.py`
  refuse tout autre usage de l'adresse dans le service. Lignes finales :
  `firmware initialized (J3)`, `firmware NOT initialized (J3 failed)` ou
  `firmware NOT loaded (J2 failed)`. « loaded up to ALIVE (J2) » disparaît.
- **Essais** : carte simulée sortie dans `tests/common/ax211.rs`. Elle relit
  chaque TFD comme la carte, tient sa réserve de tampons et répond aux
  commandes. 16 essais de `init` : ordre, délais, réponses égarées, rafale
  de 300 notifications, tampon périmé, tailles fausses, faute du
  micrologiciel, carte disparue, adresse absente. Campagne de fuzz
  « iwl-init ». Mutants pour chaque contrôle nouveau.
- **Leurre** : le rocker ne donne pas d'ALIVE. Le scénario
  `wifi-intel-leurre` ne peut vérifier que la part, désormais de 472
  pages ; le reste de J3 n'est essayé que sur la carte simulée et sur la
  vraie carte.
- **Manque de mémoire dit, jamais pris pour une absence** (constat de
  l'assemblage : avec un quota trop court, `quartz-iwld` finissait par
  « init: iwl ended » sans aucune ligne `iwl:`). Deux causes, reproduites
  ici :
  - quota juste au-dessus du minimum de l'outil d'image : la projection de
    l'entrée `iwl_ucode` était refusée par le noyau (`quota exceeded`),
    `Sealed::map_entry` rendait `None`, et le pilote disait « no firmware
    in the boot image », puis s'arrêtait comme sans carte. Désormais
    `map_entry` sépare l'entrée absente (`Ok(None)`) de l'entrée refusée
    (`Err`, raison du noyau nommée par `quartz_rt::kernel_why`). `iwl` et
    `wifi` écrivent `<pilote>: FAILED boot entry <entrée> not mapped
    (<raison>)` ; `wifi` sort avec le code 4, `iwl` aussi s'il a une carte
    (voir m5 ci-dessus) ; `devmgr` dit la même chose pour `chip_rights` et
    continue sans droit par puce (les autres pilotes n'en dépendent pas).
    Nouveau scénario `wifi-intel-quota` (`QUARTZ_IWL_QUOTA=412K`, essai
    seulement) : rouge avant, vert ici ;
  - quota au minimum même (396K sous Basalte 0.33.0) : le processus meurt
    d'une faute dès la première instruction qui empile (`call
    basalte_main` dans `_start`, pile non fournie), avant tout code de
    Quartz. Aucun service ne peut le dire : `init` le voit (« crashed at
    0xbab4 » avec une politique de relance) mais écrit seulement « ended »
    pour `restart = never`. Remonté pour Basalte ; Quartz n'y peut rien.
  - avec une carte (leurre), le même manque de mémoire se lisait « DMA
    pages not given » (part donnée mais non projetée) : désormais `iwl:
    FAILED DMA pages not taken or mapped (quota exceeded), identification
    only`.
    Registres non projetés et attente refusée disent aussi la raison du
    noyau (`iwl: wait refused by the kernel (…)`). Même séparation dans
    `wifi` (« DMA pages not mapped, <raison> ») et dans `devmgr` (`devmgr:
    FAILED ACPI tables not mapped (…)`, qui passait pour « no PCI
    configuration window »).
  - Aucun service de Quartz n'a de tas : il n'y a pas de gestionnaire
    d'échec d'allocation à poser. Dans les autres pilotes (NVMe, xHCI,
    virtio-net, virtio-gpu, relais), une projection refusée était déjà
    dite comme un refus, sans la raison du noyau.
- **Miri en dix tranches** : les essais de `tests/init.rs` forment la
  tranche 10, parce que chacun démarre la carte simulée avant
  d'initialiser. Mesures sur les mêmes cœurs :
  - tranche 9 de la 0.38.3 : 844 s ;
  - tranche 9 avec ces essais : 1341 s ;
  - après séparation : tranche 9 à 846 s (comme la 0.38.3), tranche 10 à
    452 s.

  Sur ces cœurs, la tranche 9 dépasse son plafond local (570 s) dès la
  0.38.3, publiée avec une CI verte : ce plafond a été mesuré sur des
  cœurs plus rapides.

  La CI passe à 10 tranches (`MIRI_SHARD=k/10`).
- **Quotas mesurés** de `quartz-iwld` sous QEMU, au pas de 4 Kio, avec
  Basalte 0.33.0 (après la relecture du correctif, qui a grandi le service
  de 12 Kio, trois pages de code) :
  - sans carte ni micrologiciel : 412K ;
  - sans carte, avec le fichier 89 : 420K ;
  - avec le leurre (carte, part de 54 pages) : 440K.

  Remesurés après le branchement du PNVM et la relecture de `f4da7ed`
  (16 Kio de code de plus) :
  - sans carte ni micrologiciel : 428K ;
  - sans carte, avec le fichier 89, avec ou sans le PNVM : 436K ;
  - avec le leurre, fichier et PNVM d'essai (part de 59 pages) : 464K.

  Fenêtres des scénarios de quota déplacées d'autant : `wifi-intel-quota`
  et `wifi-intel-quota-leurre` à 428K ou 432K (412K et 416K avant, où le
  pilote ne démarre plus), `wifi-intel-quota-part` à 444K ou 448K (428K
  avant). Ces fenêtres suivent la taille du code à 4 Kio près : chaque
  version qui grandit le service doit les remesurer. Avec la vraie carte, le vrai fichier et le PNVM (part de 477
  pages), pas de bissection ; 512K ont suffi au banc de J3.
  `wifi-intel-quota-part` a désormais son attente sous l'IOMMU (une
  part attachée, son domaine rendu pour de bon : le pilote n'a pu la
  prendre) ; il en manquait une, le scénario n'avait tourné que sans IOMMU. Les valeurs sont dans le manuel d'administration.
- README, manuel d'administration et rapport d'audit (section J3, DMA) à
  jour.

## 0.38.3 — 2026-12-23 · « ALIVE sur la vraie carte »

Version de documentation, sans changement de code.

- **Mesuré** : au banc VFIO du 2026-12-23 à 21:41 (images de fadd0e9),
  J1 et J2 ont réussi sur une vraie AX211 :
  - `iwl: card at 00:02.0, 469 DMA pages` ;
  - `iwl: firmware ALIVE, LMAC 89.2792367026, image loader not seen` ;
  - carte rendue, puis reprise par l'hôte.

  C'est le premier micrologiciel chargé par un pilote Silex sur du
  matériel réel. La version annoncée à ALIVE (`0xa67023b2`) est
  l'étiquette de construction du fichier.
- **Ce que ça ne prouve pas** :
  - rien au-delà d'ALIVE ;
  - rien sous l'IOMMU de Basalte : sous VFIO, c'est l'IOMMU de l'hôte ;
  - rien sur Silex nu.
- **« image loader not seen »** : le bit de fin du chargeur d'image n'a
  pas été vu dans les 100 ms de scrutation. Ce n'est pas un échec, ni
  pour ce pilote ni pour Linux. Cause probable, non vérifiée : pas de
  mode MSI-X.
- README (page d'état) et rapport d'audit à jour.

## 0.38.2 — 2026-12-23 · « La part DMA de sa vraie taille »

Suites du premier banc VFIO sur la vraie AX211 (images de 0.38.0). Sujet
sensible : la mémoire DMA que la carte lit et écrit.

- **Cause du « 4 DMA pages »** : dans `bring_up` de `quartz-iwld`, le
  nombre de pages des registres (16 Kio, 4 pages) prenait le nom de la
  part DMA demandée (`pages`) ; `dma()` ne projetait donc que 4 des 469
  pages que le gestionnaire avait attachées, et `boot` refusait (« the DMA
  part does not hold the firmware ») avant tout DMA. La projection était
  plus petite que la part : rien n'a été écrit hors d'elle. En J1, la
  même faute écrivait à tort `iwl: DMA pages not given`. Corrigé
  (`register_pages`), et `#![deny(clippy::shadow_unrelated)]` dans le
  service.
- **Le scénario qui le voit** : `wifi-intel-absente` refusait le leurre au
  droit de l'AX211, il ne passait jamais par la réclamation et ne pouvait
  pas voir ce défaut. Nouveau `wifi-intel-leurre` : `QUARTZ_IWL_LEURRE=1`
  (`scripts/services.sh`) donne le droit `0x03028000` au rocker de QEMU
  (1b36:0006) dans une table d'essai, `scripts/ucode-essai.py` écrit un
  fichier `.ucode` d'essai (aucun octet d'Intel) ; le scénario exige
  `devmgr: … DMA of N pages attached` puis `iwl: card at …, N DMA pages`
  avec le même N que le fichier, et l'IOMMU une part attachée. Rouge sur
  la 0.38.1 (51 pages attachées, 2 annoncées), vert ici.
- **Ligne finale fidèle** : `load` rend l'issue du départ ;
  `iwl: firmware loaded up to ALIVE (J2), serving none` n'est écrite que
  si le micrologiciel s'est dit en vie, sinon
  `iwl: firmware NOT loaded (J2 failed), serving none`. `card not
  identified, …` finit aussi par `, serving none`.
- **Sans carte, le service s'arrête** : `iwl: no AX211 card, stopping`
  puis sortie de code 0 (`init: iwl ended`), au lieu d'attendre des
  appels ; `wifi-intel-absente` l'exige.
- `scripts/lignes-iwl.py` : 24 lignes, 23 endroits, toutes sous 120
  octets.
- Banc VFIO (hors dépôt) : QEMU arrêté dès que Silex a fini, par son PID ;
  verdict écrit avant l'attente du réseau ; réseau jugé sur l'adresse et
  la route par défaut de l'interface (la passerelle ne répond pas au
  ping) ; chien de garde qui ne redémarre que si elles manquent ; invité
  borné à 39 bits physiques, ce qui retire l'avertissement
  `vfio_container_dma_map … 0x380000000000 … = -22` (fenêtre PCI 64 bits
  au-delà des 42 bits de l'IOMMU de l'hôte, sans effet sur le DMA vers la
  part).
- Rapport d'audit, manuel d'administration, README à jour.

## 0.38.1 — 2026-12-23 · « Miri à 55 % au pire »

Aucun changement de code ni de comportement : le découpage de Miri et un
essai allégé sous Miri seulement.

- **Pourquoi** : la plus longue tranche de Miri a pris 800 s sur la CI de
  66abee0 (0.37.1) puis 838 s sur celle de d3cdda9 (0.38.0), 74 % et 78 %
  du plafond de 1 080 s, quand la porte locale en prévoyait 59 %. D'un run
  à l'autre, la même tranche varie de 25 à 37 % (tranche 3 : 446 s puis
  611 s ; tranche 1 : 673 s puis 502 s), variabilité notée en tête de
  `scripts/miri-tranches.txt`.
- **Redécoupe** (`scripts/miri-tranches.txt`, toujours neuf tranches,
  `ci.yml` et `check.sh` inchangés) : visée 55 % du plafond (594 s) au
  pire des deux runs, estimée par fichier au prorata de l'horloge de Miri.
  `xhci.rs` seul en tranche 1 (~575 s) ; `quartz-nvme` seul en tranche 2
  (~390) ; `fwdl.rs` seul en tranche 3 (~285) ; `rfk_channel.rs`, `rfk.rs`
  et `mac_init.rs` rejoignent `quartz-iwlwifi` en tranche 9 (~500) ; le
  reste de `quartz-rtw89` en tranche 5 (~370) ; `quartz-virtio-gpu` seul
  en tranche 8 (~470) ; les autres cibles de `quartz-xhci` et
  `quartz-virtio` en tranche 6 (~360) ; `registre.rs` en tranche 7
  (~440 avec elle).
- **`registre.rs` allégé sous Miri seulement** : un essai comptait les
  tables de 8 192 trames éparses une à une, 486 s de l'horloge de Miri à
  lui seul. Sous `cfg(miri)`, 256 trames (`WORST_PAGES`, raison écrite à
  côté) : le compte s'arrête « au-delà » dès ses 64 places prises, la suite
  relit chaque trame par le même chemin. Hors Miri, toujours 8 192.
  Mesuré en local : 783 s puis 118 s de l'horloge de Miri pour le fichier.
- Essais des scripts : `miri-tranches.py verifie` et `essais` verts ;
  essais de `registre.rs` sur l'hôte et sous Miri verts. Les durées sur
  la CI restent des estimations jusqu'au run de cette version.

## 0.38.0 — 2026-12-23 · « Le micrologiciel d'Intel jusqu'à son ALIVE »

Deuxième jalon (J2) du pilote de la carte Wi-Fi Intel AX211 CNVi
(`8086:7e40`) : charger le micrologiciel jusqu'à ce qu'il se dise en vie.
Rien n'a tourné sur la vraie carte : la séquence est jouée sur l'hôte
contre une AX211 simulée, et le banc VFIO (hors dépôt, lancé par le
coordinateur seul) joue J1 puis J2.

- **Le fichier `.ucode`, donnée hostile** (`quartz_iwlwifi::ucode`, porté
  d'`iwl_parse_tlv_firmware`, `iwl_store_ucode_sec`, `fw/file.h`,
  `fw/img.h`) : en-tête de 88 octets (mot nul, signature `IWL\n`), TLV
  bornés par ce qui reste du fichier et complétés à 4 octets, même le
  dernier, aucun octet après ; sections `SEC_RT` (adresse sur 32 bits puis
  octets, jamais vides) réparties entre LMAC, UMAC et pagination par leurs
  deux séparateurs, dans cet ordre seulement ; 64 sections au plus par
  part ; IML (`IWL_UCODE_TLV_IML`) unique et non vide ; taille de
  pagination unique, de 4 octets, multiple de 4 Kio et d'au plus 1 Mio,
  comme Linux. Rien n'est copié : les sections sont des tranches du
  fichier. Écarts à Linux, tous plus stricts : TLV répété, séparateur hors
  de place, section vide, fichier sans IML, LMAC ou UMAC refusés. Essais
  rouges : chaque coupe à l'intérieur d'un TLV (`Truncated`), longueurs
  menteuses jusqu'à `u32::MAX`, complément manquant, octets en trop,
  signature fausse, sections trop courtes, séparateurs déplacés ou en
  trop, 65 sections, IML ou pagination répétés (un IML vide compte),
  pagination mal formée ; campagne de fuzz `iwl-ucode` (octets, longueurs,
  coupes, TLV répétés ou déplacés : jamais de panique, aucune section hors
  du fichier).
- **Le démarrage jusqu'à ALIVE** (`quartz_iwlwifi::boot`, porté
  d'`iwl_trans_pcie_gen2_start_fw`, `iwl_pcie_gen2_nic_init`,
  `iwl_pcie_gen2_apm_init`, `iwl_pcie_ctxt_info_v2_alloc` et `_kick`,
  `iwl_pcie_init_fw_sec`, `iwl_pcie_set_ltr`, `iwl_pcie_spin_for_iml`,
  `iwl_pcie_rxmq_restock`, `iwl_pcie_rx_handle`, délai d'ALIVE de
  `mvm/fw.c`) : un trait `Dma` (bloc contigu, adresse de bus) ; un plan
  page par page (`Layout`) : contexte v2, réglages de la périphérie
  (`iwl_prph_scratch`, 1 724 octets, 1 660 annoncés), état et indices
  factices de queue, `rb_stts`, anneaux de réception (64 places, 32
  tampons de 4 Kio), file de commandes de 128 TFD vide, IML, puis chaque
  section à sa page ; part refusée avant toute écriture si elle est trop
  petite ou franchit une frontière de 4 Gio. Séquence : prise de la carte,
  interruptions masquées, échange de coupure radio effacé, APM (L0s
  coupé, `HAP_WAKE`, seuil HPET), MAC réveillée, regroupement des
  interruptions, registres fantômes, structures écrites, adresses du
  contexte et de l'IML, démarrage autonome, `UREG_CPU_INIT_RUN` côté UMAC
  sous l'accès à la MAC, carte tenue occupée pendant l'IML (100 ms au
  plus, sans dormir, comme Linux), cause ALIVE scrutée dans `CSR_INT` ou
  dans les causes MSI-X (2 s, en dormant), acquittée, tampons donnés
  (indice d'écriture par 8), notification lue bornée : compte des tampons
  rendus modulo l'anneau, identifiant de tampon de 1 à 32, longueur d'au
  moins l'en-tête et tenant dans 4 Kio, commande 1 du groupe 0, 12 octets
  au moins ; état `0xCAFE` et version de la LMAC rendus, un autre état dit
  tel quel. Tout échec rend la carte (`ident::leave`), sauf carte
  disparue. Écarts dits : aucune interruption (causes scrutées), anneau de
  64 places au lieu de 4 096 et plus, ni PNVM ni débogage (J3).
- **Une AX211 simulée** (`tests/boot.rs`, carte commune dans
  `tests/common`) : elle ne lance son processeur que si tout est à sa
  place — démarrage autonome, APM, masques, registres fantômes,
  regroupement, contexte (adresses, tailles d'anneaux, longueur des
  réglages), réglages (`mac_id`, taille en mots, drapeaux `RB_SIZE_4K |
  MTR_MODE | MTR_FORMAT_256B`, anneau libre), IML relu, chaque section
  relue octet pour octet à l'adresse de sa table, alignée, aucune entrée
  en trop, structures à zéro sur une mémoire remplie de `0xA5`, aucune
  plage qui en chevauche une autre, processeur lancé sous l'accès à la
  MAC ; elle refuse des tampons donnés avant la cause ALIVE ou par un
  indice autre que 32. Essais : ALIVE comme Linux ; cause dans un seul des
  deux registres ; jamais d'ALIVE (délai, carte rendue, 2 à 2,2 s) ; cause
  sans notification ; IML muet (100 ms de scrutation active, puis la
  suite) ; état autre que `0xCAFE` ; notifications d'autres commandes,
  d'un autre groupe ou invalides avant l'ALIVE ; compte de 64 lu comme
  zéro ; identifiants 0, 33 et 65 535 ; longueurs 0, 3, 4 093, 16 383 et
  ALIVE de 8 octets refusés, 4 092 accepté ; part trop petite ou à cheval
  sur 4 Gio refusée sans écrire ; carte disparue ; attente refusée ;
  campagne de fuzz `iwl-boot` (registres et mémoire DMA griffonnés : ni
  panique, ni plus de 6 s). Avec `QUARTZ_IWL_UCODE=<fichier>`, le vrai
  fichier (jamais dans le dépôt) est analysé et démarré sur la carte
  simulée, qui relit ses 58 sections en place.
- **Pic mesuré** : `iwlwifi-ma-b0-gf-a0-89.ucode` (1 753 076 octets,
  version 89, IML de 13 944 octets, sections 15 / 17 / 26) demande
  **469 pages** DMA : 14 fixes, 4 d'IML, 32 tampons, 419 de sections. La
  part DMA du pilote suffit (512 au plus) : ni épingle (`OP_PIN`), ni
  taille de part propre à la puce, ni classe entière.
- **Service `quartz-iwld`** : `boot-entry:iwl_ucode` (manifeste
  `wifi-intel.silex`) ; le micrologiciel est lu, vérifié et compté avant
  la réclamation ; la carte est réclamée avec ce nombre de pages (zéro
  sans micrologiciel), identifiée, rendue, puis, pour la paire « ma » B0 /
  « gf » A0, démarrée jusqu'à ALIVE et rendue. Nouvelles lignes du journal
  (`iwl: firmware file, …, N DMA pages`, `… refused (…)`, `iwl: card at …,
  N DMA pages`, `iwl: firmware ALIVE, LMAC M.m, image loader done`,
  `iwl: firmware not started, …`, `iwl: firmware loaded up to ALIVE (J2),
  serving none`). `scripts/services.sh` prend `QUARTZ_IWL_FW` (entrée
  `iwl_ucode`, `.zst` décompressé ; sans lui, la capacité est retirée de la
  copie du manifeste) ; le scénario `wifi-intel-absente` exige la ligne du
  micrologiciel (absent dans la CI, vérifié dans Basalte quand il est
  donné).
- `scripts/mutants.py` : 63 mutants de `ucode.rs`, `boot.rs` et `ident.rs` (halt), joués avant
  le commit. Trois survivants de la première passe sont levés : deux
  vérifications redondantes réécrites (la prise des données d'un TLV ne
  peut plus manquer après celle de son complément ; l'IML vide est compté
  comme un IML, `Option`), et la borne de pagination essayée contre sa
  valeur littérale (1 Mio) et non contre la constante.
- **Relecture indépendante de 6be514f** (quatre mineurs, corrigés ici,
  essais rouges d'abord ; détail dans la revue du gestionnaire) :
  - carte lue tout à un après son lancement : `ident::halt` écrit à
    l'aveugle l'arrêt de la maîtrise du bus puis la remise à zéro, au lieu
    de ne rien tenter (elle pouvait continuer son DMA) ;
  - `boot::start` rend `Failed { cause, left }` ; un départ manqué est
    dit à part, `iwl: card NOT given back, <raison>` (toutes les lignes de
    départ manqué sont désormais en capitales), et le banc VFIO en fait un
    verdict, « CARTE NON RENDUE » ;
  - le refus « needs more than 512 DMA pages » passait les 120 octets
    d'une ligne (141 aux valeurs maximales) : deux lignes, et
    `scripts/lignes-iwl.py` (porte) compose chaque ligne du service à ses
    valeurs maximales et refuse toute ligne trop longue ou tout endroit
    qui écrit au journal sans y être listé ; le scénario
    `wifi-intel-absente` refuse la ligne `iwl: firmware needs more than` ;
  - la part DMA n'est effacée qu'une fois, par le noyau au démarrage
    (Basalte v0.33.0, `kernel/src/frames.rs:114`) ; le gestionnaire rend
    une part reprise telle quelle : le pilote l'efface toute entière avant
    d'y poser quoi que ce soit (`boot::wipe`), et les mises à zéro
    partielles, devenues redondantes, sont retirées avec leurs mutants.
  - La revue dit ce que seule la vraie carte tranchera : causes
    d'interruption lues avec tout masqué, réglages du contexte, adresse de
    bus de la part DMA (IOMMU supposée en identité).
- **Une ligne du journal garde toujours son saut** (`quartz-rt`, `Line`) :
  le tampon d'une ligne passe de 96 octets à `LINE_MAX` (120, la ligne du
  journal de Basalte), et une ligne pleine perd son dernier octet plutôt
  que son saut. La ligne du micrologiciel d'iwl faisait 96 octets sans
  saut avec le vrai fichier : elle se collait à « no AX211 card » ; le
  scénario `wifi-intel-absente` avec `QUARTZ_IWL_FW` l'a vu rouge.
- **Miri en neuf tranches** : `quartz-iwlwifi` seul en tranche 9
  (`scripts/miri-tranches.txt`, `ci.yml`). Ses essais du jalon J2 avaient
  porté la tranche 6 à 764 s sur la seconde machine, au-dessus de son
  plafond local de 570 s (`boot.rs` 476 s et `ucode.rs` 559 s de
  l'horloge de Miri). Deux allègements : le fichier modèle se construit
  par recopie d'un cycle de 251 octets (mêmes octets ; l'essai qui refuse
  une part DMA trop petite prenait 11 s sous Miri sur la seconde machine
  avant, 1,2 s ici après), et, sous Miri seulement,
  l'essai des coupes coupe autour de chaque TLV (frontière, en-tête et
  4 premiers octets de données, 4 derniers octets avant la frontière
  suivante) au lieu des 25 000 longueurs, les mêmes chemins de
  `Ucode::parse` ; hors Miri, toutes les coupes. Tranche 9 mesurée en
  local : 310 s (`ucode` 17 s, `boot` 220 s, `ident` 51 s), 29 % du
  plafond de la CI.
- Porte courte, sur la machine de développement : `check.sh --no-miri`
  vert (mutants de la campagne sautés ; les 59 de `ucode.rs` et `boot.rs`
  joués à part, tous tués), Miri de la tranche 9, scénarios `entrees`,
  `reseau`, `wifi-absente` et `wifi-intel-absente` (sans micrologiciel,
  puis avec `iwlwifi-ma-b0-gf-a0-89.ucode`) sous KVM.
- NOTICE, LICENSE de la crate et en-têtes : fichiers d'`iwlwifi` portés au
  jalon J2, tous sous « GPL-2.0 OR BSD-3-Clause », copyrights d'Intel
  Corporation 2003-2015 et 2018-2026 ; README, manuel (administration,
  développement, index), revue du gestionnaire à jour.
## 0.37.1 — 2026-12-23 · « Miri en huit tranches »

La 0.37.0 n'a pas été étiquetée : une tranche Miri dépassait son plafond
en CI ; aucun essai en défaut. Aucun changement de code.

- CI de a70bcc0 : tout vert sauf la tranche 4/7 de Miri (`quartz-wire`,
  `quartz-pci`, `quartz-usb`, `quartz-hid`), 1 143 s pour un plafond de
  1 080 s. Durées du même run, en temps réel : `registre.rs` 608 s,
  `blocs.rs` 206 s, `journal.rs` 195 s, `puce.rs` 75 s, le reste de la
  tranche 60 s ; autres tranches 95 à 635 s.
- `scripts/miri-tranches.txt` redécoupé en **huit tranches** : les essais
  de `quartz-wire` hors `registre.rs` restent en tranche 4 (environ 535 s,
  50 % du plafond de la CI), `registre.rs` seul part en tranche 8
  (environ 608 s, 56 %). Aucune tranche au-delà de 70 % d'après ce run
  (la plus longue, la 3, 635 s, 59 %). Plafonds inchangés : on redécoupe,
  on ne relève pas.
- `.github/workflows/ci.yml` : matrice de 8 tranches, `MIRI_SHARD=k/8` ;
  README et manuel de développement donnent `MIRI_SHARD=2/8`.
- `check.sh` : avertissement quand une tranche dépasse 80 % de son
  plafond (« AVERTISSEMENT : tranche k/n à N % de son plafond… »), pour
  voir venir le prochain redécoupage.
- Vérifié : `scripts/miri-tranches.py verifie` et `essais` (8 tranches,
  chaque cible une fois, CI d'accord, plafonds sous 60 % du délai) ;
  Miri non rejoué en local.

## 0.37.0 — 2026-12-23 · « Une seconde carte Wi-Fi se présente »

Premier jalon (J1) du pilote de la carte Wi-Fi Intel AX211 CNVi
(`8086:7e40`), demandé par l'utilisateur, et sortie de la partie 802.11
que ce pilote partagera avec celui de la RTL8851BE.

La 0.36.0 n'a pas été étiquetée : un mutant de frontière survivait dans
la CI (`pin_tables`, `count.saturating_add(1) >= CAP` changé en `> CAP`).
Pas de 0.36.1 : le correctif est plié dans cette version, la version
étiquetée.

- **Frontière du compte des tables d'une épingle** : la borne voulue est
  « au plus `PIN_TABLES_MAX` tables, racine comprise », soit 63 tranches
  distinctes ; la 64e fait refuser. Le code la tenait déjà : le mutant
  était équivalent (la 64e tranche entrait dans la dernière place et
  rendait le même « au-delà »). La boucle est récrite sans comparaison à
  la borne : 64 places, la place manquante arrête le compte, le résultat
  est le compte plus la racine (65 disant « au-delà »). Essai
  `the_largest_pin_accepted_costs_exactly_the_budget` : le plus grand
  ensemble accepté rend exactement `PIN_TABLES_MAX` (par des tranches de
  2 Mio comme de 1 Gio), une tranche de plus rend `PIN_TABLES_MAX + 1`,
  `pin_fits` tranche en conséquence, une trame déjà vue à la frontière ne
  coûte rien, une trame illisible après la frontière refuse encore.
  `scripts/mutants.py` prend aussi un fichier (`crate/src/fichier.rs`) :
  les mutants des lignes touchées par un correctif se jouent avant de
  pousser.

- Nouvelle crate `quartz-80211` (no_std, sans `unsafe`, BSD-3-Clause,
  copyright de Realtek gardé sur les parties portées) : `sme` (conduite de
  l'association, écrite pour Silex) et `wlan` (trames de connexion, passage
  802.11 ↔ 802.3, en-tête CCMP) sortis de `quartz-rtw89`, ainsi que la
  lecture des balises et du RSN (`networks`, tirée de `scan`), une seule
  `Band` (celle de `channel` ; le `scan::Band` en double est retiré) et
  `wlan::header_len` (tiré de `tx`). Les capacités HT, propres à la puce,
  ne sont plus dans `wlan` : le pilote les donne (`AssocRequest::ht`, un
  élément 45 de 26 octets entier, ou rien ; toute autre forme est refusée,
  `Error::Corrupt`). `quartz-rtw89` garde `HT_CAP` (`assoc`), l'ordre de
  balayage délégué et convertit l'erreur commune (`From`). Comportement du
  pilote RTL8851BE inchangé : mêmes trames, mêmes essais, déplacés.
- Nouvelle crate `quartz-iwlwifi` (no_std, sans `unsafe`, BSD-3-Clause,
  copyright d'Intel), portée d'`iwlwifi` de Linux v7.4 (commit
  `87b69755cfd3`, fichiers sous « GPL-2.0 OR BSD-3-Clause » seulement) :
  `ident` prend la carte à la plateforme (`iwl_pcie_prepare_card_hw`),
  réveille la MAC (`iwl_pcie_activate_nic`), demande et rend l'accès à la
  MAC, lit `CSR_HW_REV`, `CSR_HW_RF_ID`, le CRF, le CNVi et le WFPM par le
  bus périphérique (`get_crf_id` ; `map_crf_id` quand l'OTP est vierge) et
  nomme le micrologiciel (`iwlwifi-ma-b0-gf-a0`, seule paire servie).
  Attentes bornées comme Linux (2,2 s au plus en tout) ; registres tout à
  un : carte absente, rien écrit. Écarts dits : carte qui ne se laisse pas
  prendre refusée, CSME non interrogé, espace de configuration PCI non
  touché.
- Nouveau service `quartz-iwld` (`services/iwl`, manifeste
  `services/manifests/wifi-intel.silex`) : droit par puce
  `registry:0x03028000`, ligne `0x03028000 = 8086:7e40` de la table des
  droits par puce ; BAR 0 projeté, identification écrite au journal, aucun
  micrologiciel, aucune mémoire DMA prise, « en panne » à tout appel.
- Linux v7.4 déclaré dans `dependances.toml` (nature `porte`), NOTICE et
  LICENSE des deux nouvelles crates.
- Essais : rouges d'abord. `quartz-iwlwifi` contre une carte simulée
  (identification, prise et accès rendus, carte absente, prise tardive,
  jamais prise, horloge et accès refusés, OTP vierge, seule paire servie,
  fuzz « iwl-ident ») ; `quartz-80211` (élément HT entier ou refusé, longueur
  d'en-tête, fuzz « networks » des balises hostiles) ; l'image exige la
  table égale à la politique (trois droits) et l'AX211 ouverte par le seul
  droit du pilote d'Intel. Scénario `wifi-intel-absente` (QEMU, KVM) : la
  table de trois droits est lue, le leurre `rocker` de classe 02.80.00 n'est
  pas confié au pilote d'Intel, qui le dit ; vu rouge avec un droit par
  classe (`registry:0x028000` : le leurre lui est confié). Scénario
  `reseau` : trois droits par puce attendus.
- Mutants : 27 nouveaux ou déplacés (`quartz-80211`, `quartz-iwlwifi`),
  27 tués.
- Miri : `quartz-80211` et `quartz-iwlwifi` dans la tranche 6.

Suites de la relecture indépendante (un moyen, des mineurs), dans la même
version :

- **Attentes longues (moyen)** : `basalte_sys::spin_delay` refuse
  au-delà de 2 ms sans attendre, et le pilote Intel ignorait l'erreur : le
  repos de 25 ms entre deux réveils de la carte durait zéro. Nouveau
  `quartz_wire::delay::pause` (et `quartz_rt::pause` sur l'horloge de
  Basalte) : attente active jusqu'à 0,5 ms, sommeil au-delà, refus sans
  attendre au-delà d'une minute (`delay::Error::TooLong` : une durée proche
  de `u64::MAX` aurait fait « aucune échéance »)
  (`futex_wait` à échéance sur un mot que personne ne réveille, le cœur
  est rendu), fin en attente active si le réveil vient tôt, jamais plus de
  2 ms actives d'un coup, toute erreur rendue ; la durée réellement
  attendue est rendue (l'horloge du noyau bat à 1 000 Hz). `Host::pause`
  de `quartz-iwlwifi` rend cette durée ou `Error::Clock` : les essais de
  150 ms comptent le temps passé, le pas entre deux prises est la borne
  haute de Linux (`usleep_range(200, 1000)` : 1 ms, en dormant), une
  attente refusée arrête l'identification au lieu de conclure à un délai
  dépassé. Même motif dans le pilote Realtek (attentes de 50 ms de
  `rtw89`) : `quartz_rt::pause`, arrêt du pilote si l'attente est refusée ;
  les attentes courtes (ps2, remise à zéro virtio, file de la carte
  graphique) ne sont plus ignorées en cas de refus. Essais : la carte
  simulée reçoit le temps que `delay::pause` attend vraiment, sur une
  horloge qui refuse comme Basalte (jamais prise : 1,751 s au moins, moins
  de 0,1 s actives) ; vu rouge en comptant le temps demandé.
- **Masques** alignés sur Linux : type de MAC `0x000FFF0` (bits 4 à 15),
  type de radio `0x0FFF000` (bits 12 à 23), essai avec les bits au-dessus
  levés (vu rouge avec les anciens masques).
- **Droit de la classe nue** : `registry:0x028000` ne reçoit plus une
  puce qu'un droit par puce de sa classe nomme (RTL8851BE, AX211),
  `Chips::reserves` ; il garde les autres cartes de la classe. Essai rouge
  d'abord, fuzz « wire-puces-registre » étendu aux droits de classe nue.
  Deux droits par puce qui nomment la même puce restent le seul cas de
  deux étiquettes devant une même fonction : essai qui fixe que la
  première tient la carte et que l'autre n'en prend rien (il tue les deux
  mutants que la réserve avait rendus sans essai).
- **Zéro page DMA** : le gestionnaire accepte une réclamation de zéro
  page (part vide, « prendre » la part DMA rend `STATUS_NONE`, une autre
  taille ensuite rend `STATUS_BUSY`) ; `quartz-iwld` n'en réclame plus.
- **Carte rendue** : `ident::leave` porte `iwl_pcie_gen2_apm_stop(trans,
  true)` (moteur de gestion prévenu, maîtrise du bus arrêtée, remise à
  zéro, MAC ramenée à D0U) ; appelée après l'identification par le pilote,
  et par `identify` sur tout échec, celui de la prise compris. Restent, comme sous
  Linux, `PCI_OWN_SET`, `WAKE_ME` et `OS_ALIVE` (manuel). L'essai « carte
  absente » prouve qu'aucun registre n'est écrit.
- **Licences** : « Copyright (C) 2015-2017 Intel Deutschland GmbH »
  (union des fichiers portés, `cfg/ax210.c` compris) dans les en-têtes,
  `LICENSE` et `NOTICE` ; en-têtes SPDX de `sme.rs` et de son essai.
- `check.sh` passe aussi clippy sur `quartz-iwld`.

Où la porte courte a tourné : ici, cœurs 9 à 15, fmt, clippy `-D warnings`
(crates et services, `quartz-iwld` compris), 771 essais de l'hôte de
l'espace de travail et ceux des manifestes, verts ; sous KVM, une
résolution, `entrees`, `reseau`, `gpu-2d`, `wifi-absente` et
`wifi-intel-absente` verts, puis `gpu-2d` et `gpu-taille` avec IOMMU sur l'arbre final ; mutants des fichiers touchés par les
correctifs (`registry.rs`, `chips.rs`, `delay.rs`, `doorbell.rs`,
`ident.rs`) joués avant de commiter, 117 joués, 117 tués ; seconde machine,
Miri de `quartz-wire` et `quartz-iwlwifi` sur l'arbre final, sans défaut. Laissés à la CI
et à la nuit : le reste des mutants, ceux des services, sans KVM, seconde
résolution, reste de Miri. Rien sur une vraie carte : le banc VFIO de
l'AX211 est préparé hors dépôt, pas lancé ; le chemin « zéro page DMA » et
le départ de la carte ne sont joués que sur l'hôte, aucune AX211 n'étant
sous QEMU.

## 0.36.0 — 2026-12-23 · « La carte se tait quand rien ne change »

Première étape, côté pilote, du rendu par carte graphique (note de
conception du 2026-12-23, étape 2). Le protocole `quartz_wire::gpu` ne
change pas : le bureau actuel n'a rien à changer.

- **virtio-gpu sur interruption MSI-X** (`services/gpu`) : le
  gestionnaire programme l'entrée 0 de la table MSI-X ; la file de
  contrôle et la configuration y sont rattachées (le curseur n'a pas de
  vecteur). Un second fil du pilote (tremplin d'entrée à lui, le
  `thread_entry!` de Basalte 0.33.1 n'étant pas épinglé) attend le
  vecteur, avance une séquence, réveille par un futex le fil principal
  qui attend un lot, lève la notification liée au point d'appel (un
  changement de définition au repos) et acquitte. Le pilote ne relit plus
  la file ni la configuration à échéance ; au repos, il attend sans
  échéance. Sans MSI-X, il relit la file comme avant. Au journal : `gpu:
  msi-x interrupts, scanout double buffered`.
- **Réveils au repos mesurés** (fonctionnalité `essai-reveils`, scénario
  `gpu-repos`, même témoin et même machine avant et après, fenêtres de
  10 s) : échéances au repos de 68 à 88 (sous KVM) et de 49 à 60 (sans
  KVM) avant, **1** après (l'échéance de la mesure elle-même) ;
  relectures de la file pendant la composition 269 (KVM) et 18 (sans KVM)
  avant, **0** après (5 interruptions). Les appels du témoin (un
  `bonjour` toutes les 200 ms, 47 à 56 par fenêtre) restent : ce sont
  ceux du client. Le scénario exige aussi des interruptions pendant la
  composition et aucun sommeil fini à l'échéance du lot (`late`) : un
  vecteur non acquitté ou un second fil qui ne réveille pas le premier
  ralentissent chaque lot d'une seconde sans rien casser, et seuls ces
  comptes les voient (deux mutants survivaient sans eux).
- **Double tampon et bascule sur barrière** (`quartz_virtio_gpu::flip`,
  nouveau) : deux ressources de la carte sur les mêmes pages ; une
  présentation copie dans la cachée les zones abîmées et celles que la
  présentation d'avant lui a fait manquer, la montre (`SET_SCANOUT`),
  l'affiche, et le pilote ne répond qu'après la barrière (`FLAG_FENCE`).
  La ressource montrée ne reçoit jamais de copie : plus de déchirure.
  Après un lot qui n'aboutit pas, la bascule est défaite, la montrée est
  remontrée avant toute copie et l'image est recopiée entière dans
  chacune. Essais : un hôte modèle qui refuse toute copie vers la
  ressource montrée et tout affichage d'une cachée (rouges sur une
  version à une seule ressource : 5 essais sur 6), campagne `gpu-bascule`
  avec des lots perdus en partie. La réponse à `OP_PRESENT` compte
  toujours les seules zones du client.
- **Image de balayage attachée à l'IOMMU** : nouvelle demande du
  gestionnaire « épingler » (`registry::OP_PIN`, `registry::pin`, trait
  `Lend`) : le pilote prête un double en lecture seule de sa mémoire ; le
  gestionnaire l'épingle sur son arène, l'attache à la fonction (un seul
  payeur par domaine, le sien), la garde par rang (`PINS` = 2 : l'image,
  le curseur ; remplacée au même rang, rendue à la réclamation
  suivante), et répond sa taille. Une épingle de Basalte ne se transmet
  pas : le pilote épingle les mêmes pages de son côté pour en lire les
  adresses. L'épingle d'une mémoire reçue en lecture seule n'ouvre à la
  carte que la lecture. Au journal : `devmgr: 00:03.0 lent memory of 1000
  pages pinned and attached, 10 IOMMU tables at most`. Les scénarios avec IOMMU passent
  `iommu_platform=on` à la carte et comptent ces lignes exactement.
  Limite de l'audit levée.
- **`essai-mort` dans `quartz-netd`** (demande de l'assemblage) : le
  pilote meurt à la première trame à émettre, au premier lancement
  seulement ; marque `QUARTZ-TEST-BUILD: net essai-mort` comme les
  autres fautes d'essai, absente des constructions de version. Scénario
  `reseau-mort` : pilote tué, relancé, carte réclamée de nouveau ; le
  témoin voit son appel échouer, rouvre la carte et reçoit la réponse
  ARP.
- **Grès épinglé par SHA** (`rev = "a01418…"` au lieu du tag `v0.4.1`) et
  **`dependances.toml`** d'après Grès 0.5.0 (Grès et Basalte, SHA,
  version, licence) ; `gres-dependances verifier` (outil de Grès,
  construit à `b50220c`) dans la porte et donc dans la CI. La révision de
  Linux d'où `rtw89` a été porté n'a pas été notée et ne se retrouve pas
  avec certitude : pas d'entrée, c'est dit au manifeste et au README.
- `quartz_rt::virtio::enable` prend une `Slot` (numéro, page de l'anneau,
  vecteur) ; le gestionnaire accepte une poignée par message (la mémoire
  prêtée) et ferme toute poignée jointe à une autre demande.
- `scripts/mutants.py` : un mutant dont les essais dépassent le délai
  n'est plus compté tué ; il est dit à part (`DÉLAI DÉPASSÉ`) et compté
  dans la dernière ligne. `QUARTZ_DELAI_FACTEUR` multiplie ce délai, et
  la borne des scénarios de `mutants-services.py`, sur des cœurs lents
  (la porte locale le met à 2 sur les cœurs à 2,5 GHz).
- Mutants : double tampon (copie dans la montrée, retard oublié, bascule
  oubliée, lot perdu oublié), épingles (rang, taille, poignée parasite),
  services (interruption jamais prise, fil qui ne réveille pas, vecteur
  jamais acquitté, file relue malgré l'interruption, mémoire prêtée
  jamais attachée, aucune poignée acceptée, pilote réseau relancé qui
  meurt encore).

Réponse à la relecture indépendante de `6480983` (aucun constat grave,
deux moyens, cinq mineurs ; verdicts au rapport d'audit), puis à la
relecture de ce correctif (un défaut moyen de la sonnette, D1, et trois
mineurs, m-A à m-C, repris ci-dessous) :

- **M1, épingles bornées** : `OP_PIN` n'est plus ouvert qu'aux classes de
  `registry::PIN_CLASSES`, l'affichage (`0x038000`) ; xHCI, NVMe,
  virtio-net et Wi-Fi travaillent dans leur part de l'arène et sont
  refusés (`STATUS_DENIED`, essais rouges d'abord). Le gestionnaire lit
  les trames de chaque épingle avant de l'ouvrir et compte au plus large
  ce qu'elle peut coûter en tables (`registry::pin_tables` : la racine,
  puis une table par tranche distincte de 2 Mio, 1 Gio et 512 Gio, compte
  arrêté au-delà de la borne ; une trame illisible fait refuser
  l'épingle) ;
  toutes les épingles gardées ensemble ne passent jamais
  `PIN_TABLES_MAX` = 64 pages (256 Kio du quota de 1 Mio,
  `registry::pin_fits`), au-delà l'épingle est refusée et dite
  (`devmgr: … lent memory of <n> pages refused, <t> IOMMU tables at most,
  <r> left`). L'épingle d'un rang est rendue avant d'épingler la
  suivante. La ligne d'une épingle acceptée dit son coût : `devmgr:
  00:03.0 lent memory of 1000 pages pinned and attached, 10 IOMMU tables
  at most`. Mesuré sous QEMU (512 Mio, IOMMU) : image de 1 000 ou 1 020
  pages, 10 tables au plus, la même après relance du pilote ; 4 000
  pages, 15 ; curseur, 4 ; au plus 19 tenues ensemble, pour 64 (en
  comptant les changements de tranche au lieu des tranches distinctes,
  la même image relancée en valait 29). Quota du gestionnaire : 412 Kio mesurés sans
  épingle, plus 256 Kio au pire pour les épingles, sous son 1 Mio. Sans la borne, une épingle de 8 192 pages éparses, une par
  tranche de 2 Mio, pouvait faire payer au gestionnaire une table par
  page : 8 192 tables (32 Mio) sur une machine de 16 Gio, 256 (1 Mio,
  tout son quota) dans les 512 Mio d'un scénario.
  Scénario `gpu-tables` (gestionnaire construit avec `essai-tables`, qui
  ne laisse que 4 tables) : l'image est refusée avant d'être ouverte à la
  carte, le pilote le dit (`gpu: first scanout refused, serving none`) et
  reste en vie sans image au lieu de mourir. Faire payer les tables au
  pilote demande Basalte : demande écrite au journal.
- **M2, échéance avalée** : `ensure_cursor` rend la faute ; une carte en
  faute (échéance du lot comprise) finit le processus au lieu de rendre
  l'image du curseur et de réécrire la zone des entrées sous des
  commandes encore en vol. Aucun autre appel du service n'avalait
  `Fault::Broken` (relu : présentation, curseur, définition, EDID,
  première image).
- **m1, réveil de trop** : une sonnette (`quartz_virtio_gpu::doorbell`)
  entre le fil des interruptions et le fil principal ; pendant un lot,
  les interruptions ne réveillent plus le fil principal. Seul le réveil
  est évité : les retours des lots sonnent comme un changement de
  configuration, qui est donc relue après tout appel qui a fait des lots.
  Une interruption qui sonne pendant les lots de la relecture elle-même
  (un second changement de définition) est relue aussitôt
  (`Doorbell::settle`, huit relectures de suite au plus, puis
  `gpu: display keeps changing, left to the next call`). `gpu-repos`
  exige désormais aucune interruption comptée pendant la composition
  (5 avant).
- **m2, mise en place à mi-chemin** : une mise en place ou un démontage
  de l'image refusé par la carte compte comme une carte en faute
  (processus fini, carte remise à zéro à la relance) ; refusée avant
  toute commande (définition, épingle), l'image manque et le pilote le
  dit.
- **m3, essai trop faible** : `after_a_refused_batch_…` présente une fois
  avant le lot raté et deux fois après ; nouvel essai « copie refusée,
  bascule faite » ; tous deux rouges sans `whole` ou sans `unsure`
  (contre-essais joués) ; la campagne `gpu-bascule` joue aussi des refus
  au milieu d'un lot dont les commandes suivantes sont faites.
- **m4, fenêtre instable** : `gpu-repos` additionne toutes les fenêtres
  dites jusqu'à la première après la composition.
- **m5, ordre de l'acquittement** : vérifié dans Basalte 0.33.0, rien à
  changer ; une interruption reçue avant l'acquittement met la porte du
  vecteur « en attente » et l'acquittement la signale aussitôt
  (`basalte_msg::Gates::ack`, `GATE_PENDING`). Dit dans le code.

Où a tourné la porte courte de la réponse à la relecture (cœurs 14-15
ici, 12-19 sur la seconde machine) : ici, `check.sh --no-miri` sans
mutants vert (format, clippy, essais de l'hôte, services et manifestes) ;
ici, sous KVM, une résolution, scénarios `entrees`, `usb`, `disque`,
`reseau`, `gpu-2d`, `gpu-absente`, `gpu-curseur`, `gpu-taille`,
`gpu-mort`, `gpu-repos`, `gpu-tables`, `gestionnaire-muet-gpu`, puis
`gpu-2d`, `gpu-taille`, `gpu-mort`, `gpu-repos`, `gpu-tables` avec
IOMMU : 17 verts, puis, après la relecture du correctif, les 13 de la
carte graphique de nouveau verts ; seconde machine : Miri de `quartz-wire` et
`quartz-virtio-gpu` sans aucun essai en défaut. Laissés à la CI et à la nuit :
mutants (211 des deux crates touchées tués sur la seconde machine avant la relecture du correctif ; les 5 nouveaux de ce tour non joués),
scénarios sans KVM, seconde résolution, Miri des autres crates.

Où la porte complète avait tourné (sur `b50d96f`, code d'avant la
réponse à la relecture) :

- ici, cœurs 14-15 (2,5 GHz) : `check.sh --no-miri` vert ; scénarios sous
  KVM, sans KVM, avec IOMMU sous KVM et sans KVM, tous verts ; mutants des
  services, 73 tués sur 74 : « xHCI : « rien » annoncé avant la première
  passe » a survécu (code du xHCI inchangé ici, tué à la 0.35.2 sur des
  cœurs plus rapides ; à reprendre en 0.36.1) ;
- seconde machine, cœurs 12-19 : mutants des crates, 486 tués sur 486,
  aucun en délai dépassé (`QUARTZ_DELAI_FACTEUR=2`) ; Miri, sept tranches,
  aucun essai en défaut ; durées de 264 à 1242 s, cinq tranches au-delà
  du plafond local de 570 s, qui est calibré pour les cœurs d'ici : le
  verdict de durée reste à la CI ;
- rien ne tournait plus au moment du commit.

## 0.35.2 — 2026-12-23 · « Exiger, pas observer »

Réponse à une relecture indépendante de `a7ff40d..9d6a8b3` (aucun défaut
grave, quatre preuves trop faibles, deux remarques ; détail et verdicts au
rapport d'audit, section « Relecture indépendante »). Chaque essai
renforcé a été vu rouge sur une mutation que les essais de la 0.35.1
laissaient passer.

- **Table des puces abîmée** : la campagne compare chaque table, entière,
  à une lecture de référence écrite à part (même verdict, même table droit
  par droit et couple par couple), mute aussi la casse et les chiffres
  hexadécimaux, et exige des tables acceptées et refusées.
  `quartz_wire::chips::Chips::list` et `Chips::rights` sont publics.
  Rouge : `0X` accepté.
- **Droit Wi-Fi exact** (`services/image`) : la table est exactement la
  politique ; le pilote Wi-Fi tient le seul droit `0x01028000`, de liste
  exactement `10ec:b851`, et rien d'autre n'ouvre cette puce. Rouge : une
  seconde puce dans sa liste.
- **Domaines IOMMU comptés** : chaque scénario dit combien de parts sont
  attachées et de domaines rendus (`IOMMU_DMA`), dans quel ordre, avec au
  moins 3 tables ; un scénario sans attente est refusé. Rouge : le
  journal de `usb-mort` privé de son rendu.
- **Échéances mesurées et dites une fois** : `quartz_rt::Buffer::call`
  mesure chaque appel à échéance (`waited_ms`), et
  `quartz_rt::unanswered_line` dit `<service>: <serveur> does not answer
  after <n> ms` (muet) ou `<service>: <serveur> is gone` (parti) ; les
  lignes de la 0.35.0 (`… does not answer`) changent donc. Un relais du
  disque ne redit son silence qu'après une réponse du pilote : il le
  disait à chaque demande, deux fois dans `disque-muet`, quand le
  CHANGELOG de la 0.35.0 promettait une fois. Les scénarios exigent chaque
  ligne une fois, du bon genre, et une attente entre l'échéance et
  l'échéance plus 2,5 s ; `gestionnaire-muet-gpu` et
  `gestionnaire-muet-wifi` couvrent les pilotes virtio-gpu et Wi-Fi.
- **Arrêt du xHCI** : l'essai sert un clavier, puis exige après `halt`
  aucun emplacement, aucune adresse du pilote dans le contrôleur et aucune
  écriture DMA quand le clavier parle (`device_writes`,
  `addresses_held` du banc).
- Relance du pilote Wi-Fi : essai renommé selon ce qu'il montre (la même
  étiquette réclame de nouveau) ; aucune relance réelle n'est jouée.
- Mutants : `0X` accepté et `rights` tronqué (crates), silence redit,
  attente jamais mesurée, serveur parti dit muet (services).

## 0.35.1 — 2026-12-23 · « Deux plafonds »

- **Correctif de la CI de 9d6a8b3** : les tranches 5/7 et 6/7 de Miri,
  tous essais verts, échouaient sur le chronomètre (636 s et 664 s pour
  un plafond de 570 s) : ce plafond, mesuré sur la machine de
  développement, s'appliquait aussi à l'exécuteur en ligne, 1,3 à 1,6 fois
  plus lent.
- **Deux plafonds par tranche** dans `scripts/miri-tranches.txt` :
  `tranche <k> <local> <CI>`, 570 s et 1 080 s. `check.sh` prend celui de
  la CI quand la variable `CI` est posée (GitHub la pose), le local sinon,
  et confie le jugement à `scripts/miri-tranches.py juge`. La porte refuse
  un plafond de la CI au-delà de 60 % du délai de la tâche de Miri
  (`timeout-minutes` de `ci.yml`, lu dans le fichier), et un plafond local
  au-delà de celui de la CI. Essais du script : local à 571 s refusé, CI à
  664 s accepté, CI à 1 081 s refusé, délai raccourci, absent ou pris à une
  autre tâche refusé ; essais rouges d'abord sur le script de la 0.35.0.
- **Banc de virtio-blk allégé sous Miri** : chaque banc remplissait ses
  96 Kio (pages du client, disque simulé) octet par octet, près de 20 s
  de l'horloge de Miri à chaque fois, et les deux campagnes en montent
  vingt chacune.
  Le motif est désormais recopié (`client_pages`, `disk_image`), mêmes
  octets ; un essai, `bench_contents_follow_their_formula`, les compare à
  leur formule (tous les octets hors Miri, un sur 61 sous Miri). Le
  fichier passe de 1 270 s à 215 s à l'horloge de Miri (le « finished in »
  des essais, un temps simulé, pas celui de la montre), et la tranche 6/7
  de 506 s à 45 s en temps réel (charge 7 puis 3) ; aucun plafond par
  essai ni nombre de cas changé.
- Aucun crate de pilote ni service ne change : les scénarios QEMU ne
  sont pas rejoués. Le job `mutants` a pris 1 894 s sur la CI de
  9d6a8b3, 53 % de ses 60 minutes : inchangé.

## 0.35.0 — 2026-12-22 · « Chacun sa puce »

Basalte 0.33.0 épinglé, appels à échéance entre services, et le droit sur
une carte resserré à la puce pour le pilote Wi-Fi. **Rupture de
manifeste** pour l'assemblage (gestionnaire, pilote Wi-Fi, table des
puces dans l'image).

- **Basalte épinglé à 0.33.0** (409cf00), au lieu de 0.29.0. Aucun
  changement d'ABI pour les services : `basalte_sys::call_until` (0.30.0)
  est employé ; `log-read` (0.31.0) et `stats` (0.32.0) ne servent à aucun
  service de Quartz (le terminal et le moniteur de Jaspe en ont l'usage).
  0.33.0 : les tables de l'IOMMU d'un domaine sont débitées au compte qui
  paie la mémoire attachée, un domaine n'a qu'un compte, et une fonction
  dont le domaine est rendu n'a plus aucun accès DMA. Dans Quartz, le
  gestionnaire dérive et attache seul chaque part de l'arène : il paie
  toutes les tables, les pilotes aucune, et chaque fonction n'a qu'un
  payeur. Mesuré sous QEMU (une part de 309 pages, unité à 3 niveaux) :
  3 tables, rendues à la mort du pilote ; quota minimal du gestionnaire
  412 Kio avec ou sans IOMMU, 1 Mio dans les manifestes. Le mot de porte
  des interruptions (D2) est interne au noyau.
- **Le pilote xHCI arrête et remet à zéro ses contrôleurs avant de
  mourir** (`quartz_xhci::Controller::halt`, `halt_all`) : sa mémoire DMA
  morte, la fonction sort de l'IOMMU ; un contrôleur encore en marche y
  voyait ses lectures bloquées (rouge d'abord : `iommu: blocked read by
  00:03.0` dans `usb-mort` avec l'IOMMU), et un contrôleur seulement
  arrêté achevait encore, sous QEMU, le transfert d'un clavier réveillé
  (`iommu: blocked write`, une fois sur plusieurs) : il est donc aussi
  remis à zéro. Essai `a_halted_controller_stops_running`.
- **Appels à échéance** (`quartz_rt::Buffer::call`, champ `timeout` de
  `ScreenLink` et `BlockLink`, `quartz_rt::unanswered`) : pilotes et
  inventaire appellent le gestionnaire à 5 s (`REGISTRY_TIMEOUT_NS`), les
  deux relais du disque le pilote NVMe à 10 s (`DRIVER_TIMEOUT_NS`, plus
  que les 5 s d'une commande NVMe et que l'échéance du pilote vers le
  gestionnaire). Un serveur muet à l'échéance ou parti (`PeerClosed`) est
  dit une fois au journal (`xhci: device manager does not answer`,
  `nvme: … serving no disk`, `net: … serving none`, `gpu: …`, `wifi: …`,
  `inventory: device manager does not answer`, `disk: driver does not
  answer`, `partition: driver does not answer`) ; le service continue
  sans lui, sans panique ni nouvel essai en boucle.
- Scénarios `gestionnaire-muet` (gestionnaire construit avec
  `essai-muet` : il ne reçoit plus rien après le parcours du PCI),
  `gestionnaire-mort` (`essai-mort` : il sort pour de bon au premier
  appel, `init` ne le relance pas) et `disque-muet` (pilote NVMe construit
  avec `essai-muet`) ; témoin construit avec `sans-gestionnaire`. Rouges
  d'abord, échéance retirée : le témoin et les relais attendent sans fin
  (gestionnaire muet, pilote muet).
- **Le droit par puce** (`quartz_wire::chips`, nouveau). La capacité
  `registry:` de Basalte est un mot de 32 bits : classe (24 bits) et couple
  fabricant:périphérique (32 bits) n'y tiennent pas ensemble. Un droit
  par puce est donc `n << 24 | classe` (numéro de puce de 1 à 255), et la
  liste de ses couples est dans une table de l'image de démarrage,
  `chip_rights` (`services/manifests/chip_rights.txt`, posée par
  `scripts/services.sh`), que le gestionnaire seul lit à son démarrage
  (`boot-entry:chip_rights`). Le registre ne compte, ne confie et ne
  laisse prendre à ce droit que les fonctions de la liste ; le tenant
  d'une fonction est l'étiquette qui l'a réclamée. Table absente, vide,
  trop longue ou mal formée (une seule ligne fausse) : aucun droit par
  puce n'ouvre rien.
- **Le pilote Wi-Fi est restreint à sa puce** : `registry:0x01028000`,
  liste `10ec:b851` (RTL8851BE). xHCI (`0x0c0330`), NVMe (`0x010802`),
  virtio-net (`0x020000`) et virtio-gpu (`0x038000`) gardent la classe :
  interfaces normalisées ou fabricant vérifié par le pilote (justifié dans
  le rapport d'audit).
- Essais rouges d'abord (`crates/quartz-wire/tests/puce.rs`) : le pilote
  Wi-Fi ne reçoit pas une carte 02.80.00 d'un autre fabricant ; un droit
  sans liste et une table vide ou mal formée (30 formes) refusent tout ;
  bornes de la table ; trois campagnes `fuzz_`. `services/image` : chaque
  droit des manifestes est une classe, une puce de la table ou la liste,
  jamais deux fois ; le gestionnaire seul lit la table ; le pilote Wi-Fi
  n'a que sa puce (essais joués par `./check.sh`). Scénario `reseau` : un
  droit de puce Ethernet absente n'obtient ni la carte virtio-net ni
  l'e1000e de la machine.
- `scripts/essai-pilotes.py` : `QUARTZ_IOMMU=1` joue un scénario avec
  l'IOMMU Intel de QEMU (`intel-iommu,intremap=on,aw-bits=39`) et exige
  l'IOMMU en marche, aucune part refusée, aucun accès bloqué ; tous les
  scénarios rejoués ainsi, sous KVM et sans KVM.
- **Tranches de Miri par durée mesurée.** Sur la CI de main, la tranche
  2/6 (quartz-rtw89, crates distribués tour à tour) prenait 1 431 s,
  80 % de ses 30 minutes. Le découpage est désormais une table,
  `scripts/miri-tranches.txt`, sept tranches (crates entiers, ou cibles d'un crate :
  `lib`, `doc`, fichiers de tests), visant 60 % du délai au plus ;
  `check.sh` la joue (`MIRI_SHARD=k/n`) et échoue au-delà du plafond local
  de la tranche (570 s), et `scripts/miri-tranches.py` refuse une table
  qui ne couvre pas chaque cible exactement une fois ou dont le nombre de
  tranches n'est pas celui de la CI. Délais de la CI inchangés. Le job
  `mutants` (1 738 s sur 60 minutes, 48 %) reste tel quel.
- Mutants : liste ignorée, table jamais lue, tenant non vérifié, échéances
  retirées, contrôleur xHCI non arrêté, et les contrôles de la table.
- Rapport d'audit (L3 bis), protocoles, README et manuel à jour.
- Non prouvé : rien sur matériel réel ; la carte Wi-Fi réelle n'a pas été
  essayée (le droit par puce n'y est joué que sous QEMU, sans carte).

## 0.34.0 — 2026-12-22 · « Rien que son entrée »

Le pilote Wi-Fi ne lit plus toute l'image de démarrage (demande de
l'audit de l'assemblage : l'image peut aussi porter un réseau enregistré
avec sa phrase de passe). **Rupture de manifeste** pour l'assemblage.

- Basalte épinglé à 0.29.0 (a204be8) : `boot-entry:<entrée>` donne au
  service une fenêtre en lecture seule sur les seules pages de cette
  entrée, avec sa longueur exacte dans le bloc de départ.
- `quartz-wifid` : `caps = [receive, registry:0x028000, log,
  boot-entry:rtw8851b_fw]` à la place de `boot-image` ; il retrouve la
  capacité par son entrée (`StartBlock::entry`), jamais par son rang, et
  lit exactement les octets du fichier (`Sealed::map_entry`, nouvelle,
  `quartz-rt`). Entrée absente ou vide : « wifi: no firmware in the boot
  image », arrêt propre comme avant.
- `scripts/services.sh` : sans `QUARTZ_WIFI_FW`, l'entrée n'existe pas et
  l'assemblage refuse une capacité sans entrée ; la capacité est retirée
  d'une copie du manifeste. `QUARTZ_WIFI_FW_OCTETS` : le scénario
  `wifi-absente` exige alors la longueur exacte dans le journal.
- Essais (rouges d'abord) : aucun manifeste du dépôt ne donne
  `boot-image` à un service, et le pilote Wi-Fi ne tient que
  `boot-entry:rtw8851b_fw` de l'image (`quartz-image`) ; calcul des pages
  d'une entrée (vide, plus longue que sa mémoire, hors-mesure) ; chaque
  préfixe d'un fichier de micrologiciel valide est refusé ou reste dans
  ses octets (`quartz-rtw89`). Aucun autre service ne tenait
  `boot-image`.
- Non prouvé sur matériel réel : la carte n'a pas été prêtée ; le
  chargement du micrologiciel par la nouvelle fenêtre n'est joué que sous
  QEMU, sans carte, avec un fichier d'essai.

## 0.33.0 — 2026-12-22 · « À chacun sa classe »

Correction des deux constats de l'audit de l'assemblage du 2026-12-19 qui
relèvent de Quartz (L3 et L4), et relecture de la surface de
`quartz-wire` exposée aux clients. Rapport :
`docs/audit/2026-12-22-gestionnaire.md`. **Rupture** : le sens de
`registry:<valeur>` dans le manifeste change, tout manifeste est à
reprendre.

- **L3, classe PCI partagée.** `registry:<masque>` donnait un bit par
  classe de base : le pilote filaire et le pilote Wi-Fi tenaient tous deux
  `registry:0x4`. Le pilote Wi-Fi pouvait réclamer la carte filaire et
  l'obtenait (essai écrit d'abord, rouge sur la 0.32.0 :
  `the_wireless_driver_does_not_get_the_wired_card`), et inversement ;
  pire, le registre reconnaissant le tenant d'une fonction à son
  étiquette, chacun pouvait prendre les registres, la mémoire DMA et
  l'interruption de la carte déjà tenue par l'autre.
- `quartz_wire::registry` : l'étiquette est désormais **un droit**, l'un
  de deux. Une **classe PCI exacte** (base, sous-classe, interface, de 1
  à `0xFFFFFF`) : le pilote ne réclame que les fonctions de cette
  classe-là, et le gestionnaire refuse le reste (`STATUS_DENIED`). Ou
  `RIGHT_LIST` (`0x1000000`), le droit de lister. Toute autre étiquette
  n'obtient rien ; les anciens masques (`0x4`, `0x1000`…) n'ouvrent plus
  rien, un manifeste resté en arrière échoue au lieu de s'élargir.
  L'état `STATUS_BUSY` ne dit plus « tenue par un autre » (impossible :
  une fonction n'a qu'un droit) mais seulement l'arène épuisée ou une
  part d'une autre taille.
- Manifestes : `xhci` `registry:0x0c0330`, `nvme` `registry:0x010802`,
  `net` `registry:0x020000`, `wifi` `registry:0x028000`, `gpu`
  `registry:0x038000`. Ligne du journal :
  `devmgr: 00:03.0 given to class 02.00.00, msi-x` (au lieu de
  `given to mask 00000004`).
- **L4, l'inventaire lisait le matériel.** `quartz-inventory` tenait
  `acpi` et `device-root` et parcourait lui-même les tables et l'ECAM. Il
  ne tient plus **aucune capacité matérielle** :
  `caps = [receive, registry:0x1000000, log]`, `after = [devmgr]`. Il ne
  dépend plus de `quartz-pci` ni de `basalte-acpi`.
- `quartz_wire::registry` : demande `OP_LIST` (4), réservée au droit
  `RIGHT_LIST` : fonction PCI d'un rang (adresse, classe, fabricant,
  périphérique ; 64 au plus), signature de la table ACPI d'un rang (64 au
  plus), nombre de processeurs logiques (4 096 au plus). Elle ne confie
  aucune poignée et ne met rien en service ; un pilote qui la demande est
  refusé. Clients `registry::function`, `table`, `processors`, qui
  refusent un mot hors de sa largeur, un nombre hors borne, un mot de
  trop, une poignée jointe. `Registry::push` prend une `Function`
  (adresse, classe, fabricant, périphérique) ; `Registry::table` et
  `Registry::processors` inscrivent le reste.
- `quartz-devmgr` inscrit les tables de la copie ACPI et compte les
  processeurs de la MADT (code repris de l'inventaire) ; il reste le seul
  à tenir `acpi`, `device-root`, `dma` et `irq-root`.
- Le catalogue de l'inventaire est le même à l'octet (scénario `entrees` :
  pont hôte `8086:29c0`, `threads = 1`, table `MCFG`).
- **Relecture de `quartz-wire`** (tailles reçues bornées, aucune panique
  sur un message hostile). Un défaut réel :
  `frames::Client::scan_state` rendait le nombre de réseaux annoncé par le
  pilote Wi-Fi sans le borner (jusqu'à 2⁶⁴ − 1 ; essai rouge d'abord,
  `the_number_of_networks_found_is_bounded`). `wifi::NETWORKS_MAX` (64,
  la borne du pilote) : le client refuse une annonce qui la dépasse
  (`Malformed`) et ne demande pas un rang au-delà, le serveur n'annonce
  pas davantage ; le service Wi-Fi vérifie à la compilation que sa table
  tient dans la borne. Rien d'autre à corriger : détail au rapport.
- Témoin : il tient le droit du pilote Wi-Fi (`registry:0x028000`) dans
  tous les manifestes d'essai et vérifie qu'il n'obtient ni la carte
  filaire, ni xHCI, ni NVMe, ni l'affichage, ni le pont hôte (deux rangs
  chacun), rien à prendre ni à décrire à aucune des 256 adresses du bus 0,
  et pas la liste du matériel
  (`witness: registry denies what the right does not allow`).
- Essais : `tests/registre.rs` passe de 13 à 19 essais (classe exacte,
  filaire et Wi-Fi séparés, anciens masques, liste, réponses hostiles à
  la liste) ; `tests/wifi.rs`, un essai. Mutants de `quartz-wire` : les 9
  du masque remplacés par 35 (448 joués dans la porte, tous tués). Mutants de
  services : deux repris, six ajoutés, les dix du gestionnaire rejoués et tués (droit
  élargi à la classe de base joué sur `reseau`, liste lue par un pilote,
  fabricant faux, tables et processeurs jamais inscrits, fonctions jamais
  rangées) ; `QUARTZ_MUTANT_DERNIER` borne la campagne.
- **Basalte épinglé à 0.28.0** (`b77e720`, audit de l'ABI ; avant :
  0.22.0, `4cc14b6`). Le noyau refuse désormais une projection lisible,
  inscriptible et exécutable à la fois, et `memory_attach` n'ouvre la
  mémoire au périphérique en écriture que si la poignée porte `WRITE`.
  Relu dans Quartz : aucun service ne projette une mémoire exécutable
  (toutes les projections sont en lecture et écriture, ou en lecture) ; le
  seul appel à `memory_attach` est celui du gestionnaire, sur une part de
  l'arène dérivée avec lire, écrire, projeter et DMA. Rien à corriger ;
  tous les scénarios rejoués sur ce noyau.
- **Limites.** Le droit est une classe, pas un fabricant : le pilote
  Wi-Fi peut encore réclamer une carte Wi-Fi d'une autre puce (il la
  reconnaît à ses registres et la laisse). Deux services à la même
  étiquette sont le même demandeur. La mort du gestionnaire pendant la
  lecture de l'inventaire n'est pas jouée en scénario. Rien sur matériel
  réel ; la carte Wi-Fi réelle n'a pas été essayée.

## 0.32.0 — 2026-12-19 · « Le pilote meurt, l'écran reste »

- `quartz-gpud` : fonctionnalité `essai-mort` (jamais livrée, marquée
  `QUARTZ-TEST-BUILD: gpu essai-mort` dans l'image) : au premier
  lancement, le pilote meurt à la deuxième présentation, sans répondre.
- Témoin (fonctionnalité `gpu`) : un appel qui trouve le pilote mort ou
  la carte en panne n'est plus une faute ; il défait l'image tenue, écrit
  `witness: gpu lost, back to the firmware screen` et compose sur l'écran
  du micrologiciel (rendu processeur, opaque), qu'il tient à jour comme
  la carte. À chaque battement il redemande ce que le pilote offre ; le
  pilote relancé (autre génération), il reprend l'image, y recompose tout,
  le bloc abîmé compris, et remontre le curseur à sa place. Une image
  reprise après un changement de définition garde aussi le bloc et le
  curseur.
- Scénario `gpu-mort` : pilote tué à la présentation du bloc ; capture de
  l'écran du micrologiciel identique, au pixel, à l'image composée ;
  pilote relancé une fois par `init`, carte remise à zéro ; image reprise
  et recomposée, capture de la carte identique à celle de `gpu-2d` ;
  curseur remontré. Vert sous KVM et sans KVM ; `gpu-taille` compare
  désormais la grande image au bloc compris.
- Porte : clippy de `quartz-gpud` avec `essai-mort`.

## 0.31.0 — 2026-12-19 · « Le curseur hors de l'image, la définition qui change »

- Témoin (fonctionnalité `gpu`) : montre un curseur matériel, une flèche
  de 64 × 64 pixels (point actif à la pointe), au centre de l'écran, et le
  déplace à chaque mouvement de la souris, gardé dans l'image ; l'image
  n'est jamais repeinte pour lui. À une nouvelle génération (définition
  changée), il reprend l'image, la recompose à l'échelle 2 à partir de
  2560 pixels de large et garde le curseur à sa place.
- Témoin : défaire la projection de l'image se fait par appels de 512
  pages au plus (le noyau refuse au-delà) ; une image de 2560 × 1600
  restait projetée et la reprendre échouait.
- `quartz-gpud` écrit `gpu: cursor 64x64 shown, hot X,Y` quand le
  curseur prend une forme.
- `essai-pilotes.py` : un client VNC minimal (RFB 3.8 sans sécurité, sur
  une prise Unix) voit la forme du curseur que QEMU tient hors de l'image
  (pseudo-encodage `Cursor`) et demande une autre taille d'écran
  (`SetDesktopSize`), que QEMU fait suivre à la carte virtio-gpu.
- Scénario `gpu-curseur` : forme du curseur vue par VNC, pixel à pixel
  la flèche du témoin ; trois mouvements de la souris PS/2 suivis au
  pixel, puis le bord ; capture de la carte identique à l'image composée,
  sans trace du curseur.
- Scénario `gpu-taille` : 1360 × 768, puis 2560 × 1600 demandés par VNC ;
  nouvelle image montrée, reprise et recomposée à l'échelle 2 (4 096 000
  pixels présentés), curseur gardé ; chaque capture identique à l'image
  composée ; ni le noyau, ni le pilote, ni le témoin redémarrés.
- Les deux scénarios sont verts sous KVM et sans KVM.
- Limite : la place du curseur n'est pas vue de l'extérieur (QEMU ne la
  donne pas à VNC) ; seule la réponse du pilote à chaque mouvement l'est.

## 0.30.0 — 2026-12-19 · « La carte montre ce qu'on lui présente »

- Basalte 0.22.0 (`4cc14b6`, `basalte.rev`) : pages épinglées
  (`memory_pin`, `memory_pin_page`).
- Nouvelle crate `quartz-virtio-gpu` (`no_std`, sans `unsafe`, sans
  allocation) : commandes 2D et du curseur encodées à la place que disent
  les en-têtes de Linux ; réponses vérifiées contre ce que chaque commande
  attend (type, longueur, barrière), refus de la carte rendus sans casser
  la file ; file de contrôle à plusieurs commandes en vol et file du
  curseur, cassées au premier mensonge ; configuration, définitions et
  EDID lus comme hostiles ; image de balayage au format de Jaspe
  (`0xFFRRGGBB`) dont seules les zones abîmées sont copiées puis affichées ;
  pages éparses regroupées en suites. 22 essais dont trois campagnes,
  15 mutants.
- `quartz-wire` : protocole de la carte graphique (`quartz_wire::gpu`,
  étiquette `0x5147_0001`) : bonjour, prendre l'image, zones abîmées trois
  par message, présenter, image, forme, place et masque du curseur ; un
  seul détenteur ; génération qui change avec la définition ou au
  redémarrage du pilote ; client qui ne croit ni la définition ni la
  mémoire reçue. 14 essais dont deux campagnes, 10 mutants.
- Nouveau service `quartz-gpud` (section `[gpu]`, `registry:0x8`, quota
  24 Mio) : réclame la première fonction d'affichage virtio, montre une
  image épinglée qui est une mémoire à lui, la confie au compositeur par
  une poignée qui ne permet que lire, écrire et projeter, ne transfère que
  les zones présentées et répond après la barrière de la carte ; curseur
  matériel ; suit un changement de définition de la carte. Sans carte, il
  le dit et répond « aucune capacité ».
- `quartz_rt::virtio` : registres projetés, mémoire des files, remise à
  zéro et mise en service d'une file, sortis de `quartz-netd` pour être
  partagés avec `quartz-gpud`.
- Témoin : motif d'essai à cases (`pattern`) ; construit avec `gpu`, il
  peint le même motif sur l'écran du micrologiciel et sur la carte, puis
  abîme un bloc de 64 × 32 pixels sur les deux et ne présente que lui.
  Dans le manifeste `gpu`, son masque devient multimédia (0x10) pour ne
  pas pouvoir réclamer la carte graphique.
- Scénarios `gpu-2d` (sous KVM et sans KVM : captures de la carte
  virtio-gpu et du GOP identiques au pixel et à l'image attendue, tout
  l'écran puis les seuls 2 048 pixels transférés) et `gpu-absente`.
  `Machine` prend la mémoire, des arguments de plus et l'affichage à
  capturer.
- Scénario `ecran` : la capture est comparée au motif entier, au pixel,
  et non plus à quatre sondes.
- Limites : rien sur une carte réelle ; l'image épinglée n'est pas
  attachée à la fonction dans l'IOMMU ; temps de présentation non mesuré ;
  le bureau n'est pas encore client.

## 0.29.0 — 2026-12-18 · « Chaque carte dans sa mémoire »

- Basalte 0.18.0 (`1dd5c03`, `basalte.rev`) : IOMMU Intel (VT-d) et appel
  `memory_attach`.
- `quartz-devmgr` ouvre chaque part de l'arène DMA qu'il confie à un
  pilote à la seule fonction PCI de ce pilote (`quartz_rt::device::attach`
  : page de configuration dérivée le temps de l'appel, puis
  `memory_attach`) : avec une IOMMU, la carte ne voit plus que sa mémoire,
  ni le reste de l'arène ni la mémoire du système. Journal :
  `devmgr: 02:00.0 DMA of 512 pages attached` ; si le noyau refuse, rien
  n'est donné (`… NOT attached, refused`). Sans IOMMU, sans effet.
- `quartz_rt::device::Functions::config_base` : adresse physique de la
  page de configuration d'une fonction.
- Limites de Basalte 0.18.0 : pas de remappage des interruptions, VT-d et
  segment 0 seulement.

## 0.28.0 — 2026-12-18 · « Éteinte avant l'arrêt »

- `quartz-wire` : nouvelle demande Wi-Fi `OP_POWER_DOWN` (13), permise à
  tout tenant du point d'appel du pilote, pas seulement au client qui tient
  la carte : le bureau fait éteindre la carte avant d'arrêter la machine.
  `frames::power_down_request()` en donne les mots ; une carte Ethernet la
  refuse.
- `quartz-wifid` : à cette demande, départ du point d'accès, DMA arrêté et
  MAC éteinte, puis réponse ; ensuite « en panne » à tout appel
  (`wifi: power down asked, card switched off`). Le pilote livré laisse
  donc la carte éteinte quand la machine s'arrête, comme l'image d'essai
  au bout de 40 s.

## 0.27.0 — 2026-12-18 · « Connectée »

- `quartz-rtw89` : calibrations RF d'un canal, dans l'ordre de Linux
  (`rfk::channel`, `rtw8851b_rfk_channel`) : RX DCK, IQK, TSSI et DPK ;
  celles d'un changement de bande (`rfk::band_changed`) et de la fin d'un
  balayage (`rfk::scan`). Un retard n'arrête pas les suivantes : le
  rapport dit laquelle a tardé ; un bus SWSI bloqué arrête tout. Modules
  `iqk`, `dpk`, `tssi` (table thermique tirée de l'élément du
  micrologiciel, sinon celle de Linux), registres et tables tirés de
  `rtw8851b_rfk.c` et `rtw8851b_rfk_table.c` (`rfk_regs`, `rfk_tables`).
  `efuse::tssi` lit les valeurs TSSI de l'efuse (thermomètre, décalages
  CCK et OFDM) et de la zone phycap (ajustements d'usine).
  `elements::walk` parcourt les éléments du micrologiciel.
- `quartz-rtw89` : `Link::released`, les trames émises acquittées et
  perdues d'après les rapports de libération, cumulées.
- `quartz-wifid` : lit la zone phycap de l'efuse ; calibre le canal avant
  chaque authentification (et la bande quand elle change), comme Linux ;
  un échec est dit sans arrêter l'association. Trames de groupe du point
  d'accès acceptées (DHCP, ARP ; nos propres trames renvoyées écartées),
  désauthentification diffusée reconnue. Au journal : chaque trame EAPOL
  (séquence, informations de clé, compteur de rejeu, rien de secret) et
  les compteurs des trames de données à la fin d'une association ou de
  l'essai.
- **Prouvé sur la carte réelle prêtée à QEMU, dans Silex entier** :
  association, WPA2-Personnel (clés CCMP posées dans la carte), bail DHCP
  du routeur, nom résolu, connexion TCP et réponse HTTP 200 d'un serveur
  d'Internet ; aucune trame perdue. Avec un correctif de Tourmaline
  (vérification du MIC du message 3 sur les octets reçus), à verser.

## 0.26.0 — 2026-12-18 · « Une carte qui se sert »

- `quartz-wire` : le protocole des trames sert aussi une carte Wi-Fi
  (drapeau `FLAG_WIFI` de `INFO`) : balayage (`OP_SCAN`, `OP_SCAN_STATE`,
  `OP_SCAN_RESULT`), association (`OP_ASSOCIATE`, `OP_ASSOCIATION`,
  `OP_DISASSOCIATE`) et pose des clés (`OP_KEYS`, clé de la paire puis du
  groupe, 16 octets chacune, par la fenêtre) ; réseaux et états en format
  fixe (`wifi::Bss`, 48 octets, `Security`, `Association`), enregistrement
  mal formé refusé ; une carte Ethernet refuse ces appels, un client qui
  n'a pas la fenêtre aussi.
- `quartz-rtw89` : conduite de l'association écrite pour Silex (`sme` :
  authentification ouverte puis demande d'association, 200 ms et trois
  essais chacune comme mac80211, refus, AID impossible et
  désauthentification) ; trames de gestion et de données (`wlan` :
  authentification, demande d'association avec RSN et WMM, réponses,
  désauthentification et dissociation, 802.3 vers 802.11 avec en-tête QoS
  et CCMP et retour) ; émission (`tx` : descripteurs, file de données et
  de gestion, chiffrement CCMP par la carte, tampons rendus par les
  rapports de la RPQ) ; association côté micrologiciel (`assoc` : table
  CMAC, `join_info`, adresses, débits et HT du point d'accès, clés de la
  paire et du groupe dans la table de sécurité, départ) ; port d'une
  station liée (`port`) ; lecture des débits, du DTIM, de l'intervalle des
  balises, du RSN détaillé et de WMM dans les balises (`scan`).
- `quartz-rtw89` : puissance d'émission (`txpwr` : par débit, décalages,
  forme du spectre, limites et limites RU du domaine réglementaire tiré
  de l'efuse, référence et ajustements d'usine), ordonnanceur d'émission
  arrêté et repris par la boîte aux lettres du micrologiciel autour de
  chaque changement de canal (`sch`) ; balayage actif (`probe`,
  `Link::scan_active` : une requête de sonde par bande déposée chez le
  micrologiciel, émise sur chaque canal, DFS compris après une balise
  entendue, comme Linux).
- `quartz-wifid` : ne s'arrête plus après un balayage ; il sert la carte
  à un client par le protocole des trames (`card.rs`) : balayage actif,
  association, clés, trames Ethernet converties en 802.11 et retour, file
  de seize trames reçues ; sans carte ou carte restée éteinte, « en
  panne » à tout appel. Avec `essai-arret` (image d'essai seulement), un
  balayage au démarrage puis, au bout de 40 s, DMA arrêté et MAC éteinte.
  Arène DMA à la taille de `pci::DMA_BYTES` (émission comprise).
- Prouvé sur la carte réelle prêtée à QEMU, dans Silex entier (service
  `reseau` et gestionnaire de Tourmaline comme client) : deux balayages
  actifs, trois points d'accès sur les quatre que Linux voit au même
  moment, mêmes BSSID ; carte éteinte à 40 s et rendue saine à Linux.
  L'association n'est pas encore essayée sur la carte.
- `scripts/essai-pilotes.py` : scénarios `wifi` et `wifi-absente` à la
  mesure du pilote qui sert.

## 0.25.0 — 2026-12-18 · « Les réseaux entendus »

- `quartz-rtw89` : fin de l'initialisation de la MAC (`mac_init`,
  `rtw89_mac_init` après l'initialisation partielle, réglages PCIe d'après
  le téléchargement, filtres de réception, rapports de PPDU, coexistence
  qui donne l'antenne au Wi-Fi) ; tables BB et RF tirées des éléments du
  fichier du micrologiciel (`elements`, `tables`, `gain`), moteur
  conditionnel des tables, pages RF envoyées au micrologiciel, NCTL, canal
  à 20 MHz en 2,4 et 5 GHz (`phy`, `channel`) ; diversité d'antenne
  (`rtw89_phy_antdiv_init` puis `antdiv_set_ant`, antenne principale) ;
  réglage du quartz par l'efuse et compensation de l'écart de fréquence
  (`rtw89_phy_cfo_init`) ; calibrations RF de l'initialisation (`rfk` :
  `dpk_init`, `aack`, `rck`, `dack` avec `addck`, `rx_dck`), une
  calibration en retard étant notée sans arrêter l'ouverture, comme Linux ;
  le tout dans l'ordre de `rtw89_core_start` (`radio::start`, qui nomme
  l'étape qui échoue).
- `quartz-rtw89` : file de réception RXQ et RPQ (`pci::Receiver`, seize
  tampons par file en attendant la mémoire DMA au-delà de 512 pages),
  lecture des descripteurs de réception, des trames, des rapports de PPDU
  et du signal, des messages du micrologiciel (`rx`) ; commandes avec
  attente de leur fin et de leur numéro (`station::Link`, `h2c`) ; port 0
  d'une station sans lien (`port`, `rtw89_mac_port_update`), macid délié,
  rôle créé, station déconnectée, table d'adresses ; balayage passif
  délégué au micrologiciel sur 38 canaux, 105 ms par canal faute de
  requêtes de sonde (`scan`, `rtw89_hw_scan_start`), filtre de réception
  rétabli dans tous les cas ; lecture des balises et réponses de sonde
  (SSID, canal, RSN), réseaux dédoublonnés par BSSID au meilleur signal.
  Une lecture tout à un n'est une absence de carte que si `SYS_CFG1`
  l'est aussi (les horloges CMAC valent tout à un, carte vivante) ; les
  lectures CMAC réveillent l'horloge comme Linux.
- `quartz-wifid` : ouvre la radio, déclare la station, balaye et écrit
  chaque réseau entendu (SSID, BSSID, canal, signal, sécurité), ce qu'il a
  reçu, et l'étape et le code d'un échec ; le réglage du quartz est écrit
  avec l'adresse. Prouvé sur la carte réelle prêtée à QEMU : balayage des
  38 canaux jusqu'à sa fin, le seul réseau que Linux voit au même endroit
  trouvé au même canal et à quelques dB près, carte rendue à Linux.
- Corrigés en chemin, sur la carte : `role_maintain` portait le mode
  « suppression » au lieu de « création » ; sans port 0 réglé, le
  micrologiciel restait sur le premier canal ; sans calibrations RF, la
  radio entendait des PPDU sans en décoder un.
- Écarts à Linux, notés : pas de calibrations par canal (`rfk_channel`),
  de puissance d'émission ni d'arrêt de l'émission autour de `rx_dck` ;
  aucun envoi : ni requête de sonde, ni association.
- `check.sh` passe aussi clippy sur `quartz-wifid` ; mutants de la
  réception, des commandes, du balayage, du port, du quartz et des
  calibrations ; essais contre la puce simulée, campagne de fuzzing de la
  lecture des balises.

## 0.24.0 — 2026-12-18 · « Le micrologiciel en marche »

- `quartz-rtw89` : analyse du fichier du micrologiciel (`firmware`,
  `rtw89_mfw_recognize`, `rtw89_fw_hdr_parser_v0`) — entrée « CE » puis
  normale, de la version la plus proche sans dépasser celle de la puce,
  hors micrologiciel de production ; en-tête, en-tête dynamique, sections,
  sommes de contrôle et signatures ; le fichier vient du disque, il est
  tenu pour hostile (toute longueur vérifiée, campagne de fuzzing).
- `quartz-rtw89` : files de la MAC aux quotas du téléchargement (`mac`,
  `rtw89_mac_dmac_pre_init`), réglages PCIe et anneaux DMA (`pci`,
  `rtw89_pci_ops_mac_pre_init_ax` ; mémoire sous 4 Gio, la carte
  n'adressant au-delà qu'avec un réglage de l'espace de configuration),
  anneau des commandes CH12 (un tampon n'est réécrit qu'une fois lu par
  la puce, huit descripteurs de marge comme Linux), téléchargement
  (`fwdl`, `rtw89_fw_download` : en-tête en commande H2C, sections en
  paquets de 2 020 octets, cinq essais, état d'échec rendu) et arrêt du
  DMA avant l'extinction (`rtw89_pci_ops_deinit`). Nouveau trait `Dma`
  (mémoire vue par la carte) à côté de `Host`, qui gagne les accès de
  16 bits ; accès partagés dans un module `io`. Essais contre une puce
  simulée qui lit les descripteurs comme la carte, recolle le
  micrologiciel reçu et, en mode paresseux, détecte un tampon réécrit trop
  tôt ; 34 mutants tués.
- Écarts à Linux, notés : les accès à l'espace de configuration de
  `rtw89_pci_auto_refclk_cal` ne sont pas faits (ils n'effacent qu'un bit
  déjà effacé par Linux ; le PHY PCIe est réglé par MDIO comme Linux) ;
  16 descripteurs par anneau de réception au lieu de 256, la part DMA
  d'une carte étant de 2 Mio au plus (demande à Basalte).
- `quartz-wifid` (`caps` + `boot-image`) : lit le micrologiciel dans
  l'image de démarrage, le choisit pour la version de la puce et le
  démarre, puis arrête le DMA et éteint la MAC. Prouvé sur la carte
  réelle prêtée à QEMU : `wifi: firmware 0.29.41.5, 3 sections`,
  `wifi: firmware running` au premier essai ; carte rendue, que Linux
  sonde sans erreur.
- `quartz-image` : entrées de données `data:<nom>=<fichier>`, posées
  telles quelles, qu'aucun service ne peut prendre pour source ; noms en
  double refusés. `scripts/services.sh` y pose le micrologiciel quand
  `QUARTZ_WIFI_FW` le désigne (un `.zst` est décompressé dans `target/`) :
  le fichier de Realtek n'est jamais dans le dépôt ni dans la CI.
- `quartz-rt` : `device::Sealed`, une mémoire scellée projetée en lecture
  seule (copie des tables ACPI, image de démarrage) ; `Tables` s'appuie
  dessus.

## 0.23.0 — 2026-12-18 · « La carte allumée, son adresse lue »

- `quartz-wifid` allume la MAC (`quartz_rtw89::power::on`, séquence de
  `rtw8851b_pwr_on_func`), lit toute la carte physique de l'efuse (1 216
  octets, sous l'alimentation de l'efuse), la décode et écrit l'adresse MAC
  et le type de façade radio, puis éteint la MAC avant de s'arrêter, même
  si l'allumage ou la lecture échouent.
- `power::on` rend la puce avec sa vraie version : une puce que `SYS_CFG1`
  dit de première découpe (CAV) prend celle de l'efuse (octet 0x5EA, bits 4
  à 7, sauf vierge), comme `rtw8851b_pwr_on_func` ; la suite de l'allumage
  et l'extinction suivent cette version. Trois essais de plus, un mutant de
  plus (15, tous tués).
- Prouvé sur la carte réelle prêtée à QEMU : version relue 1 (Linux dit
  « CV: 1 »), adresse MAC identique à l'adresse permanente que Linux donne
  à la carte, type RFE 2 comme Linux ; MAC éteinte par le pilote ; la carte
  rendue est sondée par Linux sans erreur.
- Toujours ni micrologiciel ni radio.

## 0.22.0 — 2026-12-18 · « Une carte Wi-Fi réelle, trouvée et laissée éteinte »

- Nouvelle crate `quartz-rtw89` (**BSD-3-Clause**, `crates/quartz-rtw89/LICENSE`) :
  logique de la puce Wi-Fi Realtek RTL8851B portée du pilote `rtw89` de
  Linux, dont les 107 fichiers portent « GPL-2.0 OR BSD-3-Clause » (pris
  sous BSD-3-Clause, copyright de Realtek gardé en tête de chaque fichier
  porté et dans NOTICE). Derrière un trait `Host` (registres, attente) :
  version de la puce (`rtw89_read_chip_ver`), bus série du quartz,
  état d'alimentation, allumage (`rtw8851b_pwr_on_func`, avec la reprise
  de Linux : MAC trouvée allumée éteinte d'abord, un second essai après un
  échec) et extinction (`rtw8851b_pwr_off_func`, chemin de la première
  découpe compris), lecture de l'efuse sous son alimentation et décodage
  de la carte logique (adresse MAC à 0x400, RFE, quartz, pays). Toute
  attente bornée (bus du quartz 50 ms, alimentation 20 ms, efuse 1 s par
  octet). 20 essais contre une puce simulée, une campagne de fuzzing du
  décodage de l'efuse, 14 mutants tous tués. Allumage et efuse ne servent
  pas encore au pilote.
- Nouveau service `quartz-wifid` (`services/wifi`, BSD-3-Clause,
  `caps = [receive, registry:0x4, log]`) : réclame la première carte de
  classe 02.80.00, en projette les registres (BAR 2, 1 Mio), écrit au
  journal quatre registres et la version de la puce, puis **laisse
  toujours la MAC éteinte** (extinction de `rtw89` si elle est allumée) et
  s'arrête (`wifi: driver stopped`). Manifeste `services/manifests/wifi.silex`.
- `quartz-devmgr` : pour une fonction qui n'est pas virtio, les registres
  sont le **premier BAR de mémoire**, plus forcément le BAR 0 (la carte
  Realtek a ses ports d'entrée-sortie au BAR 0 et ses registres au BAR 2) ;
  les contrôleurs déjà servis (xHCI, NVMe) ont leur mémoire au BAR 0 et ne
  changent pas.
- Scénarios `wifi-absente` (QEMU, sans carte : le pilote le dit et
  s'arrête), `wifi-config` et `wifi` (carte RTL8851BE réelle prêtée à QEMU
  par VFIO, `QUARTZ_VFIO`, hors CI). Prouvé sur la carte réelle : vue par
  l'inventaire (`10ec:b851 class 02.80.00`) sans qu'on touche à ses
  registres ; confiée au pilote (`msi`), registres lus (MAC éteinte par
  Linux, `SYS_CFG1` = CAV, version analogique 0, comme Linux), MAC laissée
  éteinte, carte rendue à `rtw89` qui la sonde sans erreur.
- Leçon de l'essai : la puce ne survit ni au FLR ni à la remise à zéro du
  bus que `vfio-pci` fait en la prenant (lien PCIe tombé, « xtal si not
  ready » côté Linux, redémarrage obligatoire) ; elle se prête **sans
  remise à zéro** (`reset_method` vide) et sans état D3.
- Rien ne passe encore par la radio : ni micrologiciel, ni balayage.

## 0.21.0 — 2026-12-18 · « Une carte réseau virtio »

Une carte réseau est servie, sous QEMU seulement : la carte virtio-net de
l'émulateur. **Aucune carte réseau réelle n'a de pilote.**

- **`quartz-virtio-net`** (crate de logique, sans entrée-sortie ni
  allocation) : configuration (adresse de la carte, refusée nulle ou de
  groupe ; état du lien), file de réception (tampons de 1 536 octets
  offerts, longueur annoncée vérifiée, trame copiée une fois puis tampon
  rendu ; trame plus courte qu'un en-tête Ethernet perdue et comptée ;
  longueur impossible = file cassée), file d'émission (trame copiée
  derrière un en-tête nul dans une case libre ; file pleine dite, cases
  reprises quand la carte a fini). Seules l'adresse et l'état du lien sont
  négociés. 13 essais contre le périphérique simulé de `quartz-banc`,
  honnête puis hostile (deux campagnes).
- **Protocole des trames** (`quartz_wire::frames`, étiquette `QN`) : une
  carte confiée à un seul client, qui confie une fenêtre d'une page ; la
  trame à émettre à l'octet 0, la trame reçue à l'octet 2048 ; décrire,
  confier, émettre, recevoir, reprendre. Le serveur n'agit que pour le
  tenant de la carte et une longueur possible ; le client refuse toute
  réponse hors du protocole. 10 essais, dont une campagne.
- **Fonctions virtio modernes dans le registre** : `devmgr` lit les
  capacités virtio d'une fonction de vendeur `0x1AF4`
  (`quartz_virtio::transport::locate`), exige ses structures dans un même
  BAR, confie ce BAR pour registres et en donne la place par une nouvelle
  demande, `OP_VIRTIO` (`Registry::claimed_virtio`,
  `registry::virtio`) ; chaque plage est vérifiée contre les registres des
  deux côtés. Le pilote n'a toujours pas l'espace de configuration.
- **`quartz-netd`** (service, section `[net]`,
  `caps = [receive, registry:0x4, log]`) : réclame les cartes de classe
  `02.00.00` dans l'ordre et garde la première qui est virtio moderne,
  20 pages DMA (deux anneaux, 32 tampons de réception, 16 cases
  d'émission), sans interruption ; défait la fenêtre d'un client mort en
  une seconde au plus. Ligne de démarrage :
  `net: virtio-net at 00:03.0, address 52:54:00:12:34:56, link up`.
- `quartz_rt::device::Region` : accès de 8 et 16 bits, copies `load` et
  `store` qui lisent et écrivent chaque champ aligné d'un seul accès (un
  indice d'anneau n'est jamais déchiré). `BlockLink` sert aussi le
  protocole des trames.
- **Scénario `reseau`** (`scripts/essai-pilotes.py`, manifeste
  `services/manifests/reseau.silex`, témoin construit avec `reseau`) :
  à côté de l'e1000e de chaque machine, la carte virtio est confiée au
  pilote, le témoin envoie une requête ARP et reçoit la réponse de la
  passerelle de l'émulateur (réseau isolé de l'hôte), sous KVM et sans
  KVM. Les scénarios `entrees`, `disque` et `livre` restent verts ;
  `[net]` est aussi dans `pilotes.silex` (réserve portée à 12 Mio), où le
  pilote dit n'avoir aucune carte virtio.
- `scripts/table-virtio.py` lit aussi `virtio_net.h` : l'en-tête de 12
  octets et les bits de fonctionnalité sont comparés aux en-têtes publiés
  de Linux. Mutants ajoutés pour `quartz-virtio-net`, les trames et la
  disposition virtio ; porte : clippy des services avec `quartz-netd` et
  `quartz-witness/reseau`, construction sans `std` de `quartz-virtio-net`.
- Écart dit : une carte Ethernet qui n'est pas virtio est réclamée le temps
  de savoir qu'elle ne l'est pas, et reste au masque du réseau.

## 0.20.0 — 2026-12-16 · « Écrire, dans une partition seulement »

Écrire sur un disque devient possible, et seulement dans la partition
d'essai de Silex, par un relais séparé du pilote. **Sous QEMU seulement :
rien n'a été écrit sur un disque réel.**

- **`quartz-partd`** (service, section `[partition]`,
  `caps = [receive, endpoint:nvme, log]`, `after = [nvme]`) : le relais
  d'écriture. Il lit lui-même la table GPT par le pilote et n'accorde que
  la partition de type « Silex — essai »
  `8E0FB31F-03CD-42C8-B7E6-420B8F9DD880` **et** d'identifiant unique
  `270F876C-8DDC-4754-B653-9728C30EC9F6`, présente une fois exactement ;
  sinon rien (`partition: nothing granted, …` et sa raison). Il sert un
  disque qui **est** la partition : blocs relatifs, traduits par lui seul,
  tout dépassement refusé deux fois (par `block::Server`, puis par
  `Partition::absolute`, débordement du calcul compris) ; le pilote ne
  reçoit jamais une adresse venue d'un client. Pilote relancé : retrouvé,
  table relue, même partition exigée, opération rejouée une fois. Le
  reste du disque reste en lecture seule (relais `quartz-diskd`).
- **Grès d'abord : `gres-gpt` (Grès 0.4.1, dépendance git au tag
  `v0.4.1`) lit la table**, en-tête, sommes, bornes, chevauchements,
  entrées de 128 à 512 octets, secteurs de 512 ou 4 096 octets.
  `quartz-gpt`, écrit pour cette version et jamais publié, est supprimé
  avec ses essais et ses 37 mutants (environ 770 lignes), repris par Grès.
  Mesuré : `quartz-partd` passe de 46 112 à 46 936 octets (code : 28 260
  à 31 665 octets, +12 %), lu une fois au départ et à chaque relance du
  pilote, hors de tout chemin chaud : aucune perte à faire valoir.
- **Client mort reconnu** (Basalte épinglé à **0.11.0**, `f033be2`) : la
  mémoire d'un client mort rend `PeerClosed` ; `quartz_rt::block::Windows`
  l'éprouve (double de la poignée, aussitôt refermé) avant chaque fenêtre
  confiée, après une réponse sans destinataire, et toutes les secondes
  sans appel tant qu'il tient des fenêtres ; il défait la projection,
  ferme la poignée et rend la place (`block::Server::forget`, nouveau).
  Les deux relais et le pilote en profitent. Une écriture en cours quand
  son client meurt est menée à son terme (les pages projetées restent).
- **Scénarios** (manifeste `partition`, pilote construit avec `ecriture`,
  témoin avec `partition`) : `partition` (deux bords écrits, dont 300
  blocs découpés par le relais, vidés, relus ; écritures et lectures
  au-delà de la fin et dont le calcul déborde refusées ; image comparée à
  l'octet : l'écrit à sa place, **voisins inchangés**),
  `partition-autre-type`, `partition-chevauche` (table falsifiée, sommes
  refaites) : rien d'accordé, image inchangée ; `partition-mort` (pilote
  tué, retrouvé par les deux relais, table relue) ;
  `partition-client-mort` (manifeste `partition-victime`) : la victime
  `quartz-victim`, programme d'essai à deux fils, meurt pendant qu'elle
  fait écrire 1 Mio ; le pilote construit avec `essai-lent` attend 100 ms
  avant chaque écriture pour que la mort tombe au milieu. Joués sous KVM
  et sans KVM.
- **`scripts/mutants-services.py`** : la copie des sources ne garde plus
  leurs dates ; une source rendue après le dernier mutant d'un passage
  paraissait plus vieille que le binaire de ce mutant, et Cargo ne
  reconstruisait pas (vu : copie intacte rouge sur le binaire du mutant
  précédent). Neuf mutants de plus, 51 en tout (client parti, attente à
  échéance, adresses et fenêtre du relais d'écriture) ; motifs du témoin et
  de la victime sans période de 64 Kio, qui cachait un mutant du découpage.
- **Miri en six tranches** dans la CI (quatre jusqu'ici) : mesurée ici, la
  première des quatre prenait 1 319 s (`quartz-nvme` et `quartz-xhci`
  ensemble), au-delà de la moitié des 30 minutes du job. Chaque essai des
  binaires les plus lourds a été mesuré seul sous Miri : la campagne
  `xhci-honnete` prenait 156 s, `blk-honnete` 252 s, `blk-adversaire`
  250 s : sous Miri elles jouent moins d'événements par cas (12 au lieu de
  24, 16 au lieu de 40, 18 au lieu de 48 ; hors de Miri, inchangées) ;
  `quartz_banc::norme` ne découpe plus chaque ligne de la table des
  en-têtes de virtio pour y chercher un nom (158 s pour un essai de
  `transport.rs`).
- **Le pilote construit par défaut ne sait toujours pas écrire** :
  `ecriture` reste une fonctionnalité, à prendre pour une image qui
  contient le relais d'écriture ; `endpoint:nvme` ne va qu'aux deux
  relais.
- **Non prouvé** : le vidage du cache du disque sur son support (QEMU
  répond au `Flush` sans qu'on puisse l'observer) ; la place rendue au
  départ d'un client n'est vue par aucun scénario (seulement la fenêtre
  défaite, et `forget` par son essai) ; rien sur matériel réel.

## 0.19.1 — 2026-12-15 · « Miri tient son délai »

Les essais seulement : aucun changement dans le code des crates ni des
services. **La 0.19.0 n'est pas à publier seule** : sa porte complète
était verte, mais sa première tranche Miri durait 3 246 s, au-delà des
30 minutes de la CI.

- **`crates/quartz-nvme/tests/nvme.rs` sous Miri** : disque simulé de 96
  blocs (1 000 ailleurs), transferts de 24 blocs au plus (256 ailleurs),
  toujours par une page, deux pages et la liste des pages ; une seule
  attente menée jusqu'à son échéance (la commande sans réponse) ; six cas
  par campagne ; vingt lectures pour le tour des files. Hors de Miri les
  essais gardent leurs tailles.
- Mesuré : l'essai le plus long passe de 1 219 s à 81 s (temps de Miri).

## 0.19.0 — 2026-12-15 · « Un disque, en lecture seule »

Le premier pilote de disque : NVMe, derrière le gestionnaire de
périphériques, servi aux clients par un relais de lecture seule. **Sous
QEMU seulement (`-device nvme`) : rien n'a tourné sur un disque réel.**

- **`quartz-nvme`** (crate) et **`quartz-nvmed`** (service, section
  `[nvme]`, `caps = [receive, registry:0x2, log]`) : arrêt du contrôleur,
  files d'administration, identification, une file d'entrées-sorties,
  lecture de l'espace de noms 1 ; une commande à la fois, sans
  interruption. Au départ le pilote écrit le modèle, la taille, si le
  bloc 0 porte la signature d'amorce et si le bloc 1 est un en-tête GPT,
  rien du contenu : c'est tout ce que fera le premier essai sur une
  machine réelle, avec servir des lectures.
- **Lecture seule par défaut, deux fois.** Le pilote livré refuse
  d'écrire et de vider : ce code n'entre dans le binaire qu'avec la
  fonctionnalité `ecriture`. Et son point d'appel, qui est le droit
  d'écrire, n'est donné qu'au relais.
- **`quartz-diskd`** (section `[disk]`) : le relais. Un `block::Server` en
  lecture seule devant le pilote, quatre clients, une fenêtre à lui de
  128 Kio ; un pilote relancé est retrouvé et la lecture rejouée. C'est
  `endpoint:disk` qu'un client reçoit ; la ligne du disque dans
  l'inventaire (section 7) s'y lit aussi.
- **Contrôleur hostile** : tailles de file, de bloc, de disque et de
  transfert bornées ou refusées, réponse d'une autre commande, silence et
  état fatal cassent le contrôleur pour de bon (le processus finit, il est
  relancé). Prouvé contre un contrôleur simulé, pas sous QEMU, qui ne
  ment pas.
- **Protocole des blocs : format inchangé.** `block::ReadOnly` et
  `Relayed` (relais qui transmettait les messages, un client à la fois,
  jamais servi) sont retirés de `quartz-wire` ; `quartz_rt::block` donne
  le lien modèle (`BlockLink`) et ce que partagent pilote et relais.
- **Scénarios** : `disque` (GPT et ext4 lus d'un bout à l'autre à travers
  le relais, somme comparée à l'image, écriture et vidage refusés, image
  inchangée), `disque-4k` (blocs de 4 096 octets, 16 Kio par commande),
  `disque-mort` (pilote tué pendant une lecture), `disque-ecrit`
  (manifeste `ecriture` : seize blocs écrits, vidés, relus, retrouvés
  dans l'image, rien d'autre n'y change).
- Le témoin passe au masque `registry:0x8` (le `0x2` est celui du pilote
  NVMe) ; `check.sh` vérifie maintenant par clippy **tous** les services
  et leurs fonctionnalités (`devmgr`, `inventory` et `xhci` ne l'étaient
  pas : cinq fautes de style corrigées, aucun changement de comportement).
- Correction d'un document : `protocoles.md` comptait 5 essais dans
  `branches.rs` en 0.18.2, il y en a 6.
- **Limites** : espace de noms 1 seul ; pas d'interruption ; blocs sans
  métadonnées ; un seul contrôleur ; une copie de plus par le relais ;
  virtio-blk et AHCI restent à écrire.

## 0.18.2 — 2026-12-15 · « Le même nom redit »

Correctif trouvé par la porte complète, que les versions 0.17.0 à 0.18.1
n'avaient pas passée : **ces trois versions ne sont pas à publier seules.**

- **`quartz_xhci::roster`** : un port qui redisait le même nom pouvait
  faire annoncer un changement de la liste de ce qui est branché alors
  qu'elle n'avait pas changé (l'entrée était retirée puis reposée à la
  première place libre). L'entrée est maintenant remplacée à sa place.
  Effet du défaut : le pilote xHCI refaisait son catalogue d'inventaire
  pour rien ; aucune ligne fausse n'était servie.
- Trouvé par la campagne `xhci-branches` à sa taille de porte complète
  (graine `0xc7b9c3aab9c594cf`) ; un essai fixe le rejoue, deux mutants le
  gardent.

## 0.18.1 — 2026-12-15 · « Délai n'est pas erreur »

Version de stabilisation : aucun changement dans le code des crates ni des
services, un essai de plus.

- **`scripts/mutants.py`** : un mutant dont la compilation dépasse le
  délai est annoncé « DÉLAI DÉPASSÉ À LA COMPILATION », et non plus « NE
  COMPILE PAS ». Sous forte charge de l'hôte, trois mutants anciens de
  `quartz-wire` avaient été rangés à tort parmi les erreurs de la liste.
  Les deux cas restent des défauts de la porte.
- **Un mutant du protocole des blocs survivait** (« sans fenêtre » jamais
  vérifié avant les bornes du disque, chez le client) : la 0.18.0
  annonçait ses 21 mutants tués, c'était faux pour celui-là. Une
  assertion de plus le tue.
- **README** : dit en toutes lettres que le protocole des blocs (0.18.0)
  n'est servi par aucun service, ni pilote ni relais ; nombre de mutants
  redressé (248, et non 132).
- Le pilote NVMe et le relais de lecture seule ne sont pas dans cette
  version : travail en cours, hors de `main`.

## 0.18.0 — 2026-12-15 · « Le protocole des blocs »

Le protocole par lequel un client lira un disque, avant le premier pilote
qui le servira : le système de fichiers peut s'écrire contre lui dès
maintenant. **Aucun pilote de disque ne le sert encore ; essayé sur l'hôte
seulement.**

- **`quartz_wire::block`** (étiquette `0x5142_0001`, version 1) : décrire
  le disque, confier une fenêtre de mémoire (4 Kio à 1 Mio), lire et
  écrire des blocs entiers dans cette fenêtre, vider les caches, reprendre
  la fenêtre. `block::Server` chez le pilote (bornes du disque et de la
  fenêtre vérifiées avant toute action, quatre clients au plus),
  `block::Client` chez le client (toute réponse vérifiée mot à mot).
- **Lecture seule par défaut.** Le droit d'écrire est le point d'appel du
  pilote, pas un mot du message. `block::ReadOnly` est la logique d'un
  relais, processus à part, qui ne transmet ni écriture ni vidage et
  efface le drapeau d'écriture de la description : un client qui ne
  reçoit que le point d'appel du relais ne peut pas écrire, quoi qu'il
  envoie.
- **Limites** : le relais sert un client à la fois ; un client mort sans
  reprendre sa fenêtre la garde ; pas encore de `Link` modèle dans
  `quartz-rt` (il vient avec le pilote NVMe).
- **Preuves** : 17 essais dont une campagne ; 21 mutants.

## 0.17.0 — 2026-12-15 · « Ce qui est branché, et combien de mémoire »

L'application Matériel du bureau montrait des sections USB et Mémoire
vides (demande Q-10 de l'assemblage), et sur un portable réel le bureau
annonçait un clavier USB sans qu'on sache lequel. **Prouvé sous QEMU
seulement.**

- **Chaque périphérique USB dit qui il est.** Le pilote lit le descripteur
  de périphérique entier (18 octets) après l'adressage et écrit
  `xhci: port 5: device 0627:0001 class 00 at 00:14.0` (fabricant, produit,
  classe, contrôleur) **avant** `xhci: port 5: keyboard` : sur une machine
  à plusieurs contrôleurs, c'est la ligne qui dit quel périphérique
  s'annonce clavier. Un fabricant nul n'est pas une identité ; une réponse
  courte ne laisse pas lire les octets du périphérique d'avant.
- **Section USB de l'inventaire, servie par `quartz-xhcid`** à son point
  d'appel (`endpoint:xhci`, protocole `quartz_wire::inventory` inchangé) :
  une ligne par périphérique branché, `00:14.0 port 5` puis
  `0627:0001 class 00, keyboard, driver quartz-xhcid` (ou `no driver`,
  `given up`). La liste suit les branchements ; elle est à jour avant
  chaque événement « présent ».
- **Un périphérique laissé là qui s'en va est dit** (`xhci: port 4: gone`,
  note `Gone`) : la liste ne garde pas de fantôme.
- **Section Mémoire** dans `quartz-inventory` : `total` (mémoire vive de la
  carte du micrologiciel) et `usable` (ce que le noyau distribue), en Mio,
  par `system_memory()`. **Exige Basalte 0.8.1 (`7fc4266`)**, que
  `basalte.rev` épingle ; sur un noyau plus ancien la section reste vide
  et rien d'autre ne change.
- **`Catalog::clear`** dans `quartz-wire`, pour un pilote dont la liste
  change. `quartz_xhci::roster` tient la liste par contrôleur (32 entrées
  au plus, une par port), essayée sur l'hôte et sous campagne.
- **Micrologiciel** : aucune ligne. Les tables SMBIOS ne sont atteignables
  par aucune capacité d'aujourd'hui (exigence QB-19, annoncée pour
  Basalte 0.9.0).
- **Preuves.** Essais de l'hôte (`quartz-usb` 15, `quartz-xhci` 20 et
  `branches.rs` 5 dont une campagne, `quartz-wire` inventaire 9) ; mutants
  de bibliothèque sans survivant (usb 18, xhci 20, wire 86) ; 31 mutants
  de services tués sur 31 ; scénarios `entrees`, `usb`, `usb-msi`,
  `usb-scrute`, `usb-mort`, `mort`, `sans-controleur`, `ecran`, `livre`
  verts sur Basalte 0.8.1, sans une seule panique d'étalonnage de
  l'horloge sur une quarantaine de démarrages (elle en touchait un sur dix
  en 0.7.15).
- **Limites** : ports racine seulement (un concentrateur paraît, ce qui
  est derrière non) ; ni nom du fabricant ni nom du produit en clair (les
  chaînes du périphérique ne sont pas lues) ; pas de mémoire libre.

## 0.16.1 — 2026-12-14 · « Miri en quatre tranches »

Aucun changement des pilotes ni des protocoles.

- **Miri par tranches.** `MIRI_SHARD=k/n ./check.sh --miri-only` joue Miri
  sur un crate sur *n*, dans l'ordre de leurs noms. La CI lance quatre
  tranches en parallèle au lieu d'un seul travail : celui-ci prenait ici
  environ 26 minutes sur un hôte chargé, pour un plafond de 30. Sans
  `MIRI_SHARD`, la porte joue tout l'espace de travail comme avant, et
  écrit la durée de l'étape.
- **Scénarios joués sans KVM** sur la 0.16.0 (émulation pure,
  `QUARTZ_NO_KVM=1`) : `entrees`, `usb`, `usb-msi`, `usb-scrute`,
  `sans-controleur`, `ecran`, `livre`, `usb-mort`, `mort` verts. Un
  passage de `usb-scrute` a été rouge sur une panique du noyau à son
  démarrage (étalonnage de l'horloge), sans rapport avec les pilotes ;
  rejoué deux fois, vert.
- **Sur matériel réel** (rapporté par l'assemblage, version 0.16.0) : deux
  contrôleurs xHCI confiés au pilote par le gestionnaire de périphériques,
  une souris USB sert de pointeur au bureau.

## 0.16.0 — 2026-12-14 · « Un pilote ne tient plus les racines du matériel »

Le pilote xHCI recevait `acpi`, `device-root`, `dma` et `irq-root` : de
quoi projeter la mémoire de n'importe quel périphérique (demande Q-9 de
l'assemblage). Et le bureau attendait huit secondes à l'aveugle que
l'énumération USB finisse (demandes Q-7 et Q-8). **Prouvé sous QEMU
seulement.**

- **`quartz-devmgr`, gestionnaire de périphériques** (`services/devmgr`,
  section `[devmgr]` du manifeste) : le seul service à tenir les racines du
  matériel. Il parcourt le PCI, et pour un pilote qui tient
  `registry:<masque>` il valide le décodage et la maîtrise du bus de la
  fonction, programme MSI-X ou MSI, puis confie par messages la mémoire des
  registres, l'interruption (droit de recevoir seul) et une part de l'arène
  DMA. Aucun changement du noyau : Basalte 0.7.15 le permet tel quel.
- **Protocole `quartz_wire::registry`** (étiquette `0x5152_0001`,
  version 1) : réclamer une fonction par sa classe, prendre ses trois
  poignées. Le masque du manifeste (un bit par classe de base PCI) est le
  badge du point d'appel, posé par `init`. Une fonction appartient au
  premier masque qui la réclame ; un pilote relancé la retrouve avec la
  même part de l'arène.
- **`quartz-xhcid` : `caps = [receive, registry:0x1000, log]`.** Plus de
  tables ACPI, plus de fenêtre ECAM, plus d'espace de configuration PCI,
  plus de racines : le pilote ne voit que les registres et les pages DMA de
  ses contrôleurs.
- **La présence n'est dite qu'une fois la première passe finie.** Le
  pilote xHCI annonçait « rien » à l'abonnement, puis le clavier, puis la
  souris. Il n'annonce plus rien avant que les ports déjà branchés soient
  en service (300 ms au moins après la mise en marche), « rien » tout de
  suite s'il n'a aucun contrôleur. Le premier « présent » reçu d'une source
  est vrai.
- **Énumération cinq fois plus rapide.** Chaque pause d'une milliseconde
  du pilote en durait près de dix (attente d'un message jusqu'à une
  échéance) : le pilote sert maintenant les appels en file puis attend une
  milliseconde juste. Sous QEMU, clavier et souris sont annoncés 0,4 à
  0,5 s après la mise en marche du contrôleur, contre 2,2 à 2,5 s.
- **Écarts restants, dits** ([protocoles](docs/design/protocoles.md), §5) :
  pas d'IOMMU ; masque par classe de base, pas par fonction ; le premier
  BAR entier, table MSI-X comprise quand elle y loge ; rien n'est repris à
  un pilote mort ; `quartz-inventory` tient encore `acpi` et `device-root`
  en lecture ; la mort du gestionnaire n'est pas jouée en scénario.
- **Preuves.** `crates/quartz-wire/tests/registre.rs` (10 essais, une
  campagne), 22 mutants du registre tués, les 27 mutants de services tués
  (dont sept nouveaux : masque, propriété, plage des registres,
  interruption, première passe) ; scénarios `usb`, `usb-msi`,
  `usb-scrute`, `usb-mort`, `entrees`, `sans-controleur`, `ecran`, `livre`
  verts ; le témoin, masque « stockage », se voit refuser le contrôleur
  xHCI, le pont hôte et toute poignée d'une fonction qu'il ne tient pas.
  Trois mutants survivants de `quartz-usb` (descripteur plus long que la
  borne, descripteur d'un octet, dernier octet seul) fermés par deux
  essais.

## 0.15.0 — 2026-12-14 · « Des pilotes qu'on lit sur un noyau livré »

Sur la clé d'essai, le noyau est livré sans appel de développement : les
pilotes de Quartz y étaient muets (`ps2: keyboard ready`, `ps2: no mouse`
ne paraissaient plus), demande Q-6 de l'assemblage. **Prouvé sous QEMU
seulement.**

- **`basalte.rev` à `8577566`** (Basalte 0.7.15) : journal des services
  (0.7.13), arrêt (0.7.14), droit `TRANSFER` sur le tampon d'écran
  (0.7.15). `init` et les services doivent venir de la même révision.
- **Journal de service** : `quartz_rt::Buffer::open_log` puis
  `quartz_rt::say` écrivent par la capacité `log` du manifeste quand elle
  est donnée, sinon par l'appel de développement comme avant. Les quatre
  pilotes l'ouvrent ; le témoin non. Le noyau signe chaque ligne du nom de
  la section du manifeste : `quartz_wire::journal` (nouveau module, pur)
  assemble les morceaux en lignes de 120 octets au plus, retire le nom qui
  commence la ligne, coupe une ligne trop longue, n'écrit pas une ligne
  vide. Neuf essais dont une campagne, onze mutants tués (un survivant
  fermé par un essai : nom vide). Essais et code écrits ensemble : les
  essais n'ont pas été vus rouges avant le code.
- **Manifeste des scénarios** : `log` en dernier dans les `caps` des
  pilotes ; **sections renommées** `[fb]` (était `[screen]`) et `[xhci]`
  (était `[usb]`) pour que les lignes gardent leur nom ; le client déclare
  donc `endpoint:fb` et `endpoint:xhci`. Rupture pour qui recopiait ce
  manifeste ; rien ne change dans les protocoles.
- **Scénario `livre`** : `scripts/basalte.sh` construit aussi la partition
  du noyau livré (`cargo xtask dist`), `scripts/services.sh` assemble
  `esp-livre` à côté de `esp` ; le scénario y attend les lignes des quatre
  pilotes (pilote PS/2 sans contrôleur, dont la ligne est écrite en trois
  morceaux, écran, inventaire, contrôleur xHCI et clavier USB) et exige que le témoin, qui n'a que l'appel de développement, soit
  muet. Trois mutants du journal joués contre lui (jamais ouvert, ligne
  jamais écrite, ligne en cours oubliée — celui-ci avait survécu tant que
  le scénario ne lisait que des lignes écrites d'un seul morceau).
- **Écran de bout en bout** : le scénario `ecran` est vert sans changement
  de Quartz (QB-15 servie) : tampon confié au témoin, peint, vu sur la
  capture. Le refus d'un second client reste prouvé sur l'hôte seulement.
- Protocoles (§ 5, nouveau : journal d'un service), exigences (QB-15
  offerte), README et manuel à jour.

## 0.14.0 — 2026-12-14 · « Une souris USB »

Sur un portable réel le bureau n'avait pas de pointeur : le pavé tactile
n'est pas une souris PS/2. Voie choisie, la plus courte (raisons dans la
conception, § 6 ter) : xHCI et HID du protocole de démarrage. **Prouvé
sous QEMU seulement ; aucun contrôleur réel, aucun périphérique USB réel.**

- **`quartz-usb`** (nouvelle crate) : requêtes de contrôle, descripteur
  de configuration lu comme une donnée hostile (512 octets au plus, deux
  interfaces du protocole de démarrage), rapports du clavier (appuis et
  relâchements par différence) et de la souris. Douze essais, deux
  campagnes.
- **`quartz-xhci`** (nouvelle crate) : le contrôleur hôte derrière un
  trait `Host`. Reprise au micrologiciel, arrêt, remise à zéro, tampons
  de travail, anneaux de commandes, d'événements et de transferts, ports
  racine, mise en service (emplacement, adresse, taille du paquet de
  contrôle, descripteurs, configuration, protocole de démarrage),
  rapports, débranchement (touches et boutons relâchés, emplacement
  rendu). Huit périphériques d'entrée, 309 pages DMA par contrôleur,
  toute attente bornée, pas de concentrateur. Un périphérique qui échoue
  est abandonné jusqu'à son rebranchement.
- **`quartz_banc::xhci`** : contrôleur simulé (registres, anneaux lus dans
  les pages du pilote, périphériques USB, pannes commandées) qui panique
  à toute adresse hors des pages du pilote et compte les ports coupés par
  une écriture maladroite de `PORTSC`. Dix-huit essais dont une campagne
  de branchements et de rapports au hasard, et une sous un contrôleur qui
  répond n'importe quoi (travail borné, jamais de panique). Défaut trouvé
  par ces essais avant tout matériel : seul le premier périphérique
  recevait ses rapports.
- **Service `quartz-xhcid`** (`caps = [receive, acpi, device-root, dma,
  irq-root]`) : contrôleurs trouvés par la fenêtre ECAM (`quartz_pci::scan`),
  quatre au plus ; MSI-X, sinon MSI, sinon relecture toutes les 8 ms ; une
  interruption qui se tait trois fois de suite alors que des événements
  attendent — trouvés à l'échéance ou à l'occasion d'un appel du client —
  est abandonnée pour la relecture (`xhci: interrupt silent, polling
  instead`) ; les appels du client sont servis pendant la mise en service
  d'un port ; sans contrôleur, le pilote reste en vie et annonce « rien ».
  Mêmes événements que `quartz-ps2d`, par `quartz_wire::input` ; la
  molette est retournée (un rapport HID compte vers l'avant, le protocole
  vers l'utilisateur, comme le pilote PS/2 : c'est désormais écrit dans
  le protocole).
- **Deux sources d'entrées** : le témoin s'abonne au pilote PS/2 et au
  pilote xHCI avec une notification et un bit par source (lignes
  `witness: usb …`) ; c'est le modèle pour le bureau.
- **Scénarios** : `usb` (MSI-X), `usb-msi`, `usb-scrute` (sans
  interruption) — `qemu-xhci`, `usb-kbd`, `usb-mouse` : quatre touches,
  mouvement, bouton, molette, souris débranchée puis rebranchée par le
  moniteur, interruptions vues au journal ; `usb-mort` : pilote tué sur
  F12, relancé, contrôleur remis à zéro, témoin réabonné. Le scénario
  `entrees` voit maintenant le pilote xHCI sans contrôleur. Mutants des
  services : neuf pour le pilote xHCI, joués contre `usb`, tous tués. Deux
  avaient d'abord survécu : « interruption jamais acquittée » (le témoin,
  qui relit toutes les 200 ms, cachait l'interruption perdue : le pilote
  ne comptait les silences qu'à sa propre échéance — corrigé) et
  « maîtrise du bus jamais validée » (le micrologiciel de la machine
  virtuelle la laisse validée : le mutant la retire désormais).
- **Banc** : sous KVM, `scripts/essai-pilotes.py` lance la machine avec
  `kernel-irqchip=split` ; sans cela l'hôte ne réveille parfois pas un
  processeur virtuel endormi et le scénario reste figé.
- **Écarts datés** (conception, § 4) : pas d'IOMMU (un contrôleur fautif
  lit et écrit toute la mémoire ; la garde est logicielle), racines
  entières données au pilote, arène DMA partagée par convention.
  Exigences QB-16 (parts par pilote), QB-17 (mémoire pour l'inventaire),
  QB-18 (géométrie de l'écran pour l'inventaire).
- Non fait : concentrateurs, pavé tactile I2C, tablettes, répétition des
  touches USB, section USB de l'inventaire. Les essais ont été écrits
  après le code de `quartz-xhci`, contre le contrôleur simulé, pas avant.

## 0.13.0 — 2026-12-13 · « L'inventaire du matériel »

Pour l'application « Matériel » du bureau : un service isolé qui dit, en
lecture seule, ce que la machine contient.

- **`quartz_pci::scan`** : parcours des bus d'un segment (trait
  `Segment`), ponts suivis, aucun bus visité deux fois, fonctions 1 à 7
  lues seulement derrière une fonction 0 multifonction, rien d'écrit.
  Six essais dont une campagne sous un segment hostile. C'est le parcours
  que le pilote xHCI prendra aussi.
- **Protocole de l'inventaire** (`quartz_wire::inventory`, étiquette
  `0x5156_0001`) : `Catalog` chez le pilote (96 lignes de 96 octets,
  « libellé, tabulation, valeur » en ASCII imprimable, rangées par
  `Section`), `count` et `line` chez le client, qui vérifie tout. Huit
  essais dont une campagne.
- **Service `quartz-inventory`** (`caps = [receive, acpi, device-root]`) :
  processeur (CPUID, processeurs logiques de la MADT), tables ACPI,
  fonctions PCI de la fenêtre ECAM (adresse, fabricant, identifiant,
  classe, pilote de Quartz qui sait servir la classe). Pas encore : la
  mémoire (aucune source hors du noyau), l'écran (géométrie absente du
  bloc de départ d'un service sans `framebuffer`).
- **`quartz_rt::device`** : copie des tables ACPI projetée, fenêtre ECAM
  de la MCFG, pages de périphérique dérivées et projetées (`Region`,
  accès vérifiés), `Functions` (les fonctions d'un segment pour `scan`).
  `quartz_rt::InventoryLink`, `Line::bytes`.
- Le témoin lit l'inventaire et l'écrit ; le scénario `entrees` y attend
  le pont hôte de la machine, la MADT et la MCFG.
- 15 mutants de plus (`scan`, inventaire), tous tués ; deux survivants
  fermés par des essais ajoutés, deux autres étaient des gardes
  redondantes, retirées du code. `docs/design/protocoles.md`
  (§4), README, manuel.

## 0.12.0 — 2026-12-13 · « Le client sait ce que le pilote a trouvé »

Demande Q-5 de l'assemblage : sur un portable réel le pilote PS/2 trouve
le clavier et pas de souris, et le bureau ne pouvait plus le dire.

- **Protocole des entrées, version 2** (étiquette `0x5149_0002`) :
  quatrième événement `Present(Presence { keyboard, pointer })`, genre 4,
  bits dans l'octet 1. Il suit le « perdu » de tout abonnement et de tout
  débordement, et revient à chaque changement. `Outbox::set_presence`
  (pilote), `Outbox::presence`. **Rupture** : un client de la version 1 est
  refusé (état 1) ; pilote et client se prennent à la même révision.
- **`quartz-ps2d` ne meurt plus sans contrôleur** : `ps2: no controller
  (…), serving no device`, il reste en vie et annonce « rien de présent ».
  Un port refusé par le noyau reste une fin (code 4).
- `basalte.rev` passe à `1e051e9` (Basalte 0.7.12, bloc de départ en
  version 2) ; scénarios `entrees` et `sans-controleur` verts. L'écran
  reste rouge : QB-15 n'est pas servie à cette révision.
- Scénario `sans-controleur` (`-machine q35,i8042=off`) ; le témoin écrit
  `witness: present …`.
- 5 essais de plus pour `quartz-wire` (26), la présence entre dans le
  modèle de la campagne de la file ; 6 mutants de plus (39 pour la crate,
  tous tués ; un survivant fermé par un essai ajouté : présence annoncée
  deux fois après un débordement).
- `docs/design/protocoles.md`, README, manuel.

## 0.11.0 — 2026-12-13 · « Un pilote sert un autre processus »

Les événements du pilote PS/2 ont un consommateur : un autre processus,
par messages. Le service de l'écran est écrit, et attend Basalte.

- `basalte.rev` passe à `cb48495` (Basalte 0.7.6, ABI publiée).
- Nouvelle crate `quartz-wire` : les deux côtés de deux protocoles de
  messages, sans appel au noyau, `no_std`, sans `unsafe`, sans allocation.
  Quatre mots par message, au plus une poignée, aucun octet. Chaque côté
  tient l'autre pour hostile : une demande qui n'est pas exacte est refusée
  et ne change rien, une réponse est vérifiée en entier avant d'en rendre
  quoi que ce soit.
  - `quartz_wire::input` : `Outbox` (pilote : un abonné reconnu par
    l'étiquette de sa poignée d'appel, file bornée à 256 événements, vidée
    et repartie de « perdu » quand elle déborde, rien de gardé sans
    abonné) et `Client` (client : s'abonne seul, se réabonne quand le
    pilote ne le connaît plus, trois appels au plus par événement
    demandé). Événements : `Key`, `Pointer`, `Lost`, un mot chacun.
  - `quartz_wire::screen` : `Offer` (pilote : le tampon va au premier
    appelant et à lui seul, relancé il le reçoit de nouveau) et `acquire`
    (client : mode vérifié contre la taille réelle de la mémoire reçue par
    `quartz_fb::Geometry`, poignée d'une réponse refusée toujours rendue).
  - 34 essais dont 5 campagnes (file comparée à un modèle sous appelants
    hostiles, client sous un pilote qui répond n'importe quoi), 33 mutants
    écrits à la main dans `scripts/mutants.py`.
- `quartz-ps2d` sert un abonné : il déclare `receive`, lie ses
  interruptions à son point de réception (elles passent avant tout appel),
  répond aussitôt à chaque appel, lève la notification de l'abonné quand
  il range des événements, et vide le contrôleur à chaque tour quel que
  soit ce qu'il a reçu : un client lent ou bavard ne le retient pas. Il
  vide aussi le contrôleur une fois au démarrage, sans attendre
  d'interruption. La fonctionnalité `trace` disparaît : le pilote n'écrit
  plus aucun événement au journal, dans aucune construction.
- Corrigé : le code de sortie « appel au noyau refusé » du pilote valait
  3, le code que Basalte ne relance jamais. Il vaut 4.
- Nouveau service `quartz-fbd` : il reçoit le tampon d'écran et le confie
  par message, réduit à lire, écrire et projeter. **Il ne confie rien sur
  Basalte 0.7.6** : le noyau donne le tampon sans le droit `TRANSFER`, le
  pilote le constate, l'écrit au journal et répond qu'il n'a rien à
  offrir. Exigence QB-15 écrite pour Basalte.
- Nouveau programme d'essai `quartz-witness`, à la place du compositeur :
  il prend l'écran, le peint, s'abonne aux entrées et écrit chaque
  événement au journal. Il lit aussi sans réveil, toutes les 200 ms : c'est
  ainsi qu'un client remarque un pilote relancé. Il échoue s'il trouve
  ainsi des événements que le pilote n'a pas annoncés.
- `quartz-rt` (`services/rt`) : le tampon de messages du fil, le bloc de
  départ, et les appels au noyau des deux protocoles (`InputLink`,
  `ScreenLink`), modèle pour le client d'un autre dépôt.
- Scénarios : `scripts/essai-ps2.py` devient `scripts/essai-pilotes.py`,
  manifeste `pilotes.silex`. Variante `entrees` (verte) : touches,
  mouvement, bouton et molette reçus par le témoin. Variante `mort`
  (verte, avec `quartz-ps2d/essai-mort`) : le pilote meurt sur F12, `init`
  le relance, le témoin se réabonne seul et reçoit de nouveau. Variante
  `ecran` : **rouge** tant que QB-15 n'est pas servie.
- `scripts/mutants-services.py` : dix défauts injectés dans le pilote PS/2
  sur une copie du dépôt ; chacun fait échouer le scénario.
- Documents : `docs/design/protocoles.md` (les deux protocoles, mot par
  mot, et ce que le client doit réaliser), écart daté dans la conception
  (le compositeur tient la mémoire du tampon d'écran, pour le premier
  bureau), manuel administrateur (manifeste des services, lignes du
  journal, codes de sortie) et développeur (parler à un pilote).
- Non prouvé : le protocole de l'écran de bout en bout ; le refus d'un
  second client de l'écran ailleurs que sur l'hôte ; le matériel réel. Non
  joué pour cette version (clôture du jalon) : Miri, fuzzing long.

## 0.10.0 — 2026-12-13 · « Le premier pilote qui tourne »

Jalon Q.3, seconde moitié : le service PS/2 sur Basalte, sous QEMU.

- `quartz_ps2::driver`, logique de la boucle du pilote, sur l'hôte :
  `Driver::start` (mise en service et un décodeur par périphérique qui
  répond), `Driver::pump` (256 octets au plus par appel, triés par port,
  décodés, rendus en `Event`), `Driver::silence` quand la souris se tait
  au milieu d'un paquet (`mouse::Decoder::in_packet`, nouveau). Un octet
  abîmé remet le décodeur de son port au début ; un clavier qui redémarre
  (`AA`) ou perd son état donne `Event::KeyboardLost` — cas trouvé par la
  campagne, qui a vu deux appuis sans relâchement. 7 essais de plus (29).
- `services/`, espace de travail à part, lié au Basalte de `basalte.rev`
  (0.7.4, `33c20c5`) :
  - `quartz-ps2d`, binaire `no_std` : ports `0x60` et `0x64` par
    `ioports_read` et `ioports_write`, attente courte par `spin_delay`,
    lignes 1 et 12 liées à une notification, acquittées après la lecture ;
    paquet de souris abandonné après 100 ms de silence ; toute erreur finit
    le processus, que son superviseur relance (`restart = 5/30s`). Un seul
    attribut `unsafe` : le nom du point d'entrée ;
  - `quartz-image`, outil de l'hôte : image de démarrage faite de l'`init`
    de Basalte, des services et du manifeste validé puis relu.
- `scripts/basalte.sh` (clone épinglé, jamais le dépôt source),
  `scripts/services.sh` (service, image, partition), `scripts/essai-ps2.py`
  (scénario).
- **Prouvé sous QEMU 11.1** : le service annonce le clavier (jeu 2) et la
  souris (molette, cinq boutons), puis rend A, Maj gauche tenue pendant Z,
  flèche droite (préfixe `E0`), un mouvement (+7, −5), le bouton gauche et
  un cran de molette, injectés par le moniteur.
- Non prouvé : aucun contrôleur réel ; le scénario n'a pas été vu rouge
  par mutation du service ; relance après une mort du pilote non essayée ;
  les événements n'ont pas de consommateur (interface avec le compositeur
  à arrêter) ; les voyants du clavier ne sont pas pilotés ; mutants, Miri
  et fuzzing long du contrôleur et de la boucle : à la clôture du jalon.
- Porte : `./check.sh` contrôle aussi la version, le format et les lints
  de `services/` quand le clone de Basalte est là.
- Exigences pour Basalte : QB-1, QB-2 et QB-10 **essayées** et tenues
  (ports, lignes 1 et 12, attente courte) ; QB-14 ajoutée (assembler une
  image avec des programmes d'un autre dépôt).

## 0.9.0 — 2026-12-13 · « Le contrôleur i8042 »

Jalon Q.3, première moitié : la logique du contrôleur, sur l'hôte.

- `quartz_ps2::controller`, derrière le trait `Port` (statut, donnée,
  écriture, commande, attente courte) que le processus pilote réalisera
  avec ses deux ports :
  - `initialize` : ports fermés, tampon vidé, interruptions et traduction
    coupées, autotest (configuration réécrite ensuite), second port
    détecté, ports testés, puis un port ouvert à la fois : clavier remis à
    zéro, balayage coupé, jeu 2, balayage rendu ; souris remise à zéro,
    mode molette (200, 100, 80) puis cinq boutons (200, 200, 80),
    identifiant exigé parmi 0, 3 et 4 ; enfin une interruption et une
    horloge par périphérique qui répond, rien pour les autres ;
  - `poll` : un statut, une donnée ; l'octet est rendu avec son port
    (bit auxiliaire) et son erreur de parité ou de délai ;
  - `send` : un octet à un périphérique (préfixe `D4` pour la souris).
- **Aucune attente sans borne** : 100 essais pour écrire, 100 pour une
  réponse, 1 000 pour l'autotest d'un périphérique, 512 octets jetés au
  plus, 3 envois au plus d'une commande ; un octet du mauvais port ou
  abîmé n'est jamais pris pour une réponse ; contrôleur muet, bloqué,
  bavard ou à l'autotest faux : refusé ; périphérique muet ou qui échoue :
  absent.
- Preuves : contrôleur simulé honnête, muet, bloqué, bavard, à accès
  refusé à chaque rang, clavier qui redemande, octets parasites, octet de
  l'autre port, octet abîmé ; deux campagnes (équipement tiré au sort,
  statuts et données quelconques : fin en moins de 40 000 appels, jamais
  d'écriture sans statut libre juste avant). 22 essais.
- Non prouvé : rien sous QEMU ni sur matériel (le processus pilote vient
  ensuite) ; les mutants de ce module ne sont pas encore dans la porte, et
  Miri n'a pas rejoué ces essais : l'un et l'autre à la clôture du jalon.
- Règle de travail depuis ce jour : plus de publication avant un bureau
  qui fonctionne (ni push, ni tag, ni release) ; porte rapide (format,
  lints, essais de l'hôte) avant chaque commit, porte complète à la
  clôture d'un jalon. La porte complète de 0.8.0 a passé tout sauf la fin
  de Miri : ses 31 binaires d'essais verts, puis la phase des essais de
  documentation coupée par l'écriture de cette version dans l'arbre.

## 0.8.0 — 2026-12-13 · « Le clavier et la souris virtio »

Jalon Q.7, logique pure.

- `quartz-hid`, crate nouvelle : `Key` (touche nommée par son usage USB
  HID) et `Transition` sortent de `quartz-ps2`, qui les réexporte ; les
  pilotes d'entrée rendent tous le même vocabulaire. `Key::from_usage`
  devient publique.
- `quartz-virtio-input`, deux étages, sans allocation :
  - `EventQueue` : offre au périphérique des tampons de 8 octets, reprend
    ceux qu'il a remplis (**longueur exacte exigée**), copie l'événement une
    fois, rend le tampon ; file cassée au premier mensonge ;
  - `Decoder` : codes de Linux traduits en touches, boutons (cinq),
    mouvements relatifs cumulés sans déborder et rendus à la fin du paquet
    (`SYN_REPORT`), position absolue ramenée à 0..65 535 d'après les bornes
    du périphérique (refusées si `min >= max`). Type, code ou valeur
    inconnus : comptés, ignorés. `SYN_DROPPED` relâche tout
    (`Output::Lost`).
- **Tables vérifiées contre une source indépendante** :
  `scripts/table-evdev.py` extrait de `linux/input-event-codes.h` les codes
  d'événements ; un test rejoue chaque `KEY_*` et compare la touche rendue à
  celle que son nom désigne.
- Preuves : périphérique simulé honnête puis adversaire, campagne contre un
  modèle des touches tenues, campagne guidée, 19 mutants de plus dans la
  porte (132 en tout).
- Trouvé en posant le jalon, dans les essais préparés et jamais compilés :
  le banc ne tenait pas `avail_event` comme un périphérique réel (l'essai
  du lot annoncé une seule fois échouait avec `EVENT_IDX`) ; la campagne
  guidée ne dépassait jamais l'entrée vide (événements de 8 octets
  quelconques, aucune marque avant le premier événement valide) : entrée
  compacte de 4 octets par événement et longueur marquée ; la table de
  Linux était relue à chaque question (10 s pour 65 536 codes) : lue une
  fois, et bornée à `KEY_MAX` sous Miri. Deux mutants équivalents écartés
  (tête hors vol : inatteignable derrière la file ; borne haute de
  l'échelle : la conversion sature déjà), le second remplacé par la borne
  basse.
- Exigences pour Basalte relues à Basalte 0.7.3 : QB-1 (ports), QB-2
  (IRQ héritées), QB-9 (mort du superviseur) et QB-10 (attente courte)
  offertes depuis 0.7.1, QB-5 close pour le jalon 1.7, QB-12 en cours ;
  rien n'en est encore essayé depuis Quartz.
- Non prouvé : aucune frappe injectée sous QEMU ; la lecture de la
  configuration du périphérique (nom, bits pris en charge, bornes des axes)
  par sélecteur n'est pas écrite ici : `AbsRange::parse` prend les 8
  premiers octets d'une réponse que le processus pilote devra lire ; file
  d'état (voyants) absente ; seuil K-A4 non mesuré.

## 0.7.0 — 2026-12-13 · « Le disque »

Jalon Q.6, logique pure.

- `quartz-virtio-blk` : logique de virtio-blk au-dessus de la file de
  `quartz-virtio`, sans allocation, `N` requêtes au plus en vol.
- `Config::parse` : capacité (qui doit tenir en octets dans 64 bits) et
  taille de bloc (puissance de deux de 512 à 65 536) vérifiées ; lecture
  seule et vidage d'après les fonctionnalités négociées.
- `Disk::submit` : lecture, écriture, vidage. Refusé ici, sans rien envoyer :
  segment vide, plus de 16 segments, plus de 4 Mio, longueur qui n'est pas
  un multiple de 512, plage hors de la capacité, écriture sur un disque en
  lecture seule, vidage non pris en charge. En-tête et octet d'état dans
  une zone partagée à part, un emplacement par requête en vol.
- **Requêtes regroupées** : soumettre ne prévient pas le périphérique ;
  `needs_notification` se demande une fois par lot, `complete` se boucle
  après une interruption.
- `Disk::complete` : la requête rendue doit être en vol, avec **exactement**
  la longueur attendue (données et état pour une lecture, état seul
  sinon) ; l'octet d'état est effacé avant la soumission, lu une fois, et
  doit être une valeur de la norme. Au premier mensonge le disque est
  cassé.
- Constantes (types de requête, états, bits de fonctionnalité) et
  disposition de la configuration et de l'en-tête comparées aux en-têtes
  publiés de Linux.
- Preuves : disque simulé honnête (image relue), puis adversaire ; campagne
  de lots au hasard contre un modèle ; campagne de réponses quelconques ;
  21 mutants de plus dans la porte (113 en tout) ; l'un a survécu au
  premier essai (état non effacé avant la soumission) et a fait écrire le
  test de l'emplacement qui ressert.
- Non prouvé : rien n'a parlé à un disque virtio, même sous QEMU ; aucun
  débit mesuré (seuils K-A1 et K-A2) ; pas de `discard`, pas de plusieurs
  files.

## 0.6.0 — 2026-12-12 · « Le transport »

Jalon Q.5, logique pure.

- `quartz-virtio::transport` : transport virtio 1.x sur PCI, interface
  moderne. `quartz-virtio` dépend désormais de `quartz-pci`.
- `locate` : lit les capacités propres au fabricant d'une fonction déjà
  analysée et rend la place de la configuration commune, des
  notifications (avec leur multiplicateur), de l'état d'interruption et
  de la configuration propre au type. Refusé : structure requise absente,
  capacité trop courte ou qui sort de l'espace de configuration, BAR
  absent ou de ports, plage hors du BAR, structure plus courte que la
  norme ou mal alignée, **structure qui recouvre la table MSI-X ou ses
  bits en attente**. La première capacité de chaque type compte ; rien
  n'est écrit.
- `Transport` : remise à zéro (au plus 100 lectures du statut, l'attente
  entre deux est au pilote), annonce, négociation, `FEATURES_OK` relu,
  nombre de files, taille maximale d'une file (puissance de deux d'au plus
  32 768, file pas déjà en service), pose d'une file (taille, vecteur et
  mise en service **relus**, décalage de notification vérifié dans sa
  zone), vecteur de configuration, `DRIVER_OK`, surveillance de
  `NEEDS_RESET`, lecture de la configuration propre au type sous une
  génération stable (au plus 8 relectures).
- Le statut est tenu par le pilote, jamais relu pour être modifié. Au
  premier mensonge le transport écrit `FAILED`, passe en échec et ne fait
  plus aucun accès jusqu'à une remise à zéro. Un appel hors de l'ordre est
  refusé sans toucher le périphérique.
- Trait `Registers` : lectures et écritures de 8, 16 et 32 bits dans une
  structure projetée.
- **Constantes et dispositions vérifiées contre une source indépendante** :
  `scripts/table-virtio.py` extrait des en-têtes publiés de Linux
  (`linux/virtio_*.h`) 299 constantes et 75 structures ; les tests y
  comparent les 19 registres de la configuration commune, les champs des
  capacités, les types de structure, les bits de statut et de
  fonctionnalité.
- `quartz-banc`, crate de développement : la fonction PCI simulée, la file
  virtio simulée et la table de référence y sont rangées, pour qu'aucun
  test ne lise un fichier hors de sa crate (la porte « aucun C » refuse un
  `#[path]` qui en sort, et a refusé le premier essai).
- Preuves : périphérique simulé complet, honnête puis menteur à chaque
  étape ; campagne où les registres répondent n'importe quoi (accès
  bornés par opération, aucun accès une fois en échec, invariants de tout
  ce qui est accepté) ; campagne sur des capacités quelconques ; 27
  mutants de plus dans la porte (92 en tout).
- Non prouvé : rien n'a négocié avec un périphérique réel, même sous
  QEMU ; l'ordre des accès vu du périphérique dépend de la réalisation de
  `Registers`.

## 0.5.0 — 2026-12-12 · « Le premier écran, sur l'hôte »

Jalon Q.2, logique pure.

- `quartz-fb` : logique du tampon d'écran linéaire, 32 bits par pixel,
  sans allocation, derrière deux traits par copie : `Source` (l'image du
  compositeur, `0xFFRRGGBB`, pas = largeur × 4) et `Target` (le tampon
  d'écran).
- Géométrie reçue traitée comme hostile (`Geometry::new`) : dimensions de
  1 à 16 384, pas multiple de 4, au moins une ligne, au plus 131 072
  octets, dernier pixel dans la mémoire reçue ; ensuite aucun décalage ne
  dépasse `Geometry::bytes()` ni ne touche le remplissage de fin de ligne.
- Formats : BGRX, RGBX, et masques par canal (contigus, disjoints, 1 à
  16 bits ; ramenés à BGRX ou RGBX quand ils leur sont égaux) ;
  `PixelBltOnly` refusé. Les bits réservés sont écrits à zéro.
- Zones abîmées (`Damage`) : rectangles demandés en `i32`, rognés à
  l'écran, vides ignorés, couverts absorbés, au plus 16, fusionnés au-delà
  avec celui qui fait présenter le moins de pixels en trop ; jamais moins
  que la demande, jamais hors de son enveloppe.
- Présentation (`Presenter::present`) par morceaux de 1 024 pixels.
- Curseur logiciel : forme d'au plus 64 × 64, prémultipliée, vérifiée ;
  fond sauvegardé à la pose, rendu au départ ; le déplacer ne lit de
  l'image que ce qui est sous sa nouvelle place et ne demande aucune
  présentation ; position ramenée dans l'écran ; rogné aux bords ; un
  pixel non prémultiplié sature sans déborder.
- Preuves : écran simulé qui relève toute écriture hors de la partie
  visible ; modèle de référence indépendant (fond présenté de chaque pixel,
  curseur par-dessus) comparé pixel à pixel après chaque demande d'une
  campagne de fuzzing (géométries, formats, rectangles et positions
  hostiles) ; 22 mutants de plus dans la porte (65 en tout).
- `docs/design/surface-de-sortie.md` : l'interface de sortie que le
  compositeur de Jaspe consommera, écrite comme exigence partagée (SJ-1 à
  SJ-7 offertes, QJ-1 à QJ-6 attendues de Jaspe), d'après Jaspe 0.44.0 lu
  en lecture seule.
- Exigences pour Basalte relues à 0.6.24 (`2f5a682`) : QB-3 et QB-4 sont
  offertes à `init` ; QB-13 ajoutée (format par masques non transmis) ;
  le droit `DMA` relevé parmi ce qui est déjà offert.
- Non prouvé : le temps d'une présentation plein écran, et tout ce qui
  touche la machine (aucun processus pilote).

## 0.4.0 — 2026-12-12 · « Rien n'est reporté »

Les écarts relevés à la fin du jalon Q.1 sont fermés.

- `quartz-ps2` : tables du jeu de codes 2 **vérifiées contre une source
  indépendante**. `scripts/capture-set2.py` démarre QEMU 11.1.3 sur un
  secteur d'amorçage de 44 octets qui coupe la traduction de l'i8042 et
  recopie le port `0x60` ; 105 touches et 2 combinaisons envoyées par
  `send-key`, octets relus. Le fichier `tests/donnees/qemu-set2.tsv` est
  rejoué par `tests/capture_qemu.rs` : chaque touche donne son usage, sans
  anomalie, et chaque entrée des tables a été vue dans la capture.
- Défaut trouvé par la capture : le code `84` (Alt + Impr. écran, « Syst »)
  manquait ; il était compté comme une anomalie. Ajouté.
- `quartz-virtio` : négociation des fonctionnalités (`features`).
  `VERSION_1` exigée ; `EVENT_IDX` et `ACCESS_PLATFORM` acceptées si
  offertes ; **descripteurs indirects et file compacte jamais acceptés**,
  quoi qu'offre le périphérique ; les bits du transport sont fermés aux
  pilotes de périphérique. La file est déplacée dans `queue.rs`, sans
  changement d'interface.
- `quartz-essai` : **campagnes guidées** (`guided`) par des marques
  déclarées, avec corpus, mutations et dictionnaire ; entrée fautive
  imprimée, rejouée par `QUARTZ_FUZZ_INPUT`. Limite écrite : ce n'est pas
  la couverture mesurée par le compilateur, qui demanderait du C
  (`compiler-rt`) ou de l'`unsafe`.
- Campagne guidée du clavier : la suite de Pause (huit octets exacts) et
  Impr. écran sont atteintes, modèle d'état vérifié à chaque octet.
- **Mutants dans la porte** : `scripts/mutants.py`, 43 défauts écrits à la
  main, joués sur une copie des sources (`target/mutants/`), espace
  d'adressage plafonné, délai ; survivant, motif absent ou mutant qui ne
  compile pas = porte rouge. `./check.sh --mutants-only`, `MUTANTS=0`,
  travail à part dans l'intégration continue.
- **Manuel HTML** `docs/manual/` : accueil, utilisateur, administrateur,
  développeur ; la porte vérifie que chaque page porte la version.
- Décision du contrôleur inscrite : PS/2 reste dans le périmètre, QB-1 et
  QB-2 transmises à Basalte (conception §6, exigences).

## 0.3.0 — 2026-12-12 · « Le périphérique ment »

- `quartz-virtio` : file virtio partagée (split virtqueue de virtio 1.2),
  côté pilote, derrière le trait `RingMemory` (copier depuis et vers la zone
  partagée). Aucune allocation : `Queue<N>` tient dans des tableaux dont la
  place est choisie à la compilation ; la taille négociée peut être plus
  petite.
- Disposition (`Layout`) : table des descripteurs, anneau des tampons
  disponibles, anneau des tampons utilisés, pour toute taille puissance de
  deux jusqu'à 32 768.
- Soumission : chaînes de tampons lisibles puis inscriptibles, entrée
  écrite avant l'index ; chaîne vide, tampon nul, ordre inversé ou file
  pleine refusés sans rien écrire.
- Périphérique hostile : la liste libre, les chaînes et les index du pilote
  sont privés, jamais relus de la zone partagée ; l'index des tampons
  utilisés ne peut pas avancer plus que le nombre de chaînes en vol, un
  identifiant doit être la tête d'une chaîne en vol (mot de 32 bits
  entier), une longueur ne peut pas dépasser les tampons inscriptibles de
  la chaîne ; au premier mensonge la file est cassée, refuse tout et
  n'écrit plus rien.
- Événements : notification du périphérique d'après son drapeau ou
  d'après `avail_event` (`EVENT_IDX`, arithmétique modulo 2¹⁶),
  interruptions suspendues par le drapeau ou par `used_event`.
- Périphérique simulé (tests) : honnête, il relit ce que le pilote a
  écrit ; adversaire, il avance ou recule l'index, rend des identifiants
  hors file, libres, internes à une chaîne ou déjà rendus, ment sur les
  longueurs, écrase la table, l'anneau ou toute la zone. Sous fuzzing, le
  pilote ne rend que des têtes soumises, une fois chacune, et garde le
  compte exact de ses descripteurs.
- `quartz-pci` : test d'une fonction qui se désigne elle-même à une lecture
  puis finit sa chaîne à la suivante. Un essai de retirer le relevé des
  capacités déjà vues (un mutant y survivait) a été rattrapé par le fuzzing
  des réponses instables, à 200 000 cas : la liste rendue portait deux fois
  le même décalage. Le relevé est gardé, et ce cas a son test.
- Jalon Q.1 terminé sur l'hôte. Limites connues : ni descripteurs
  indirects, ni file compacte, ni transport sur PCI ; l'ordre des accès vu
  par un vrai périphérique (barrières mémoire) reste à la charge de la
  réalisation de `RingMemory` et n'est pas prouvé ici.

## 0.2.0 — 2026-12-12 · « Ce que dit une fonction »

- `quartz-pci` : analyse de l'espace de configuration d'une fonction PCI,
  derrière le trait `ConfigAccess` (lire et écrire un registre de 32 bits).
- En-tête : identité, classe, commande et statut, fonction multiple, point
  final (sous-système) ou pont PCI-PCI (bus) ; fonction absente reconnue en
  une lecture ; type d'en-tête inconnu refusé.
- BAR : ports, mémoire de 32 et de 64 bits, taille mesurée par l'écriture de
  uns, décodage coupé pendant la mesure, commande et BAR rendus à leur
  valeur même en cas de refus, aucune écriture dans le statut. Refusés :
  type réservé, bits inscriptibles troués, BAR de 64 bits dans le dernier
  emplacement, adresse non alignée sur la taille, fin qui déborde.
- Capacités : chaîne suivie avec au plus 48 entrées, pointeur vers l'en-tête
  et boucle refusés.
- MSI (nombre de vecteurs, 64 bits, masquage) et MSI-X : table et bits en
  attente dans un BAR mémoire accepté, sans dépassement ni recouvrement.
- ECAM : adresse de la page d'une fonction, plage à projeter, plage
  incohérente refusée.
- Fuzzing : contenus quelconques, fonctions plausibles abîmées, réponses
  qui changent à chaque lecture ; au plus 71 lectures par analyse, fonction
  laissée telle qu'elle était, invariants de tout ce qui est accepté.
- Limites connues : ni capacités étendues, ni parcours des bus, ni fenêtres
  des ponts ; rien n'a lu un vrai espace de configuration, même sous QEMU.

## 0.1.0 — 2026-12-12 · « Premier éclat »

- Dépôt créé : licences MIT et Apache-2.0, porte de qualité `check.sh`
  (version identique partout, liens des documents, format, clippy
  `-D warnings`, tests, documentation, construction pour
  `x86_64-unknown-none`, aucune dépendance tierce, aucun code C, rien de
  personnel, fuzzing court, Miri), intégration continue qui joue les mêmes
  étapes.
- Conception : logique pure par pilote derrière un trait d'entrées-sorties
  étroit, un processus par pilote, droits de chacun, jalons Q.1 à Q.8 vers
  le bureau ; plans par jalon ; exigences pour Basalte (QB-1 à QB-12).
- `quartz-ps2`, clavier : décodeur du jeu de codes 2 (86 codes simples,
  19 codes étendus, Maj fictifs d'Impr. écran, suite de huit octets de
  Pause), répétition, modificateurs de chaque côté, verrous et octet des
  voyants, réponses du clavier ; un débordement ou une suite de Pause rompue
  après son appui relâchent tout (`Output::Lost`). Les touches portent leur
  usage USB HID.
- `quartz-ps2`, souris : paquets de 3 octets, de 4 avec molette, de 4 avec
  molette sur quatre bits et cinq boutons ; mouvement sur neuf bits signés,
  débordement signalé et mouvement annulé, premier octet sans bit de
  synchronisation sauté.
- `quartz-essai` : générateur xorshift64* et campagnes de fuzzing maison,
  graine fautive imprimée et rejouable.
- Limites connues : rien ne tourne sur Basalte ; un octet perdu au milieu
  d'une suite ne se voit pas toujours sans l'horloge du pilote (`reset`
  après un silence) ; les touches multimédias ne sont pas traduites.
