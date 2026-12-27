# L'accélération graphique pour Opale (0.40.0)

Ce que `quartz-gpud` sert au moteur de rendu Opale, sous QEMU avec Venus,
et comment on y est arrivé : une section par demande d'Opale (`OQ-n`), puis
par relecture. Une section dit l'état à sa date ; les dernières corrigent
les premières. L'image livrée de Silex ne nomme aucun moteur de rendu.

## OQ-1 — régions de mémoire partagée de virtio sur PCI

- `quartz_virtio::transport::locate_shared(config, function, &locations)`
  lit les capacités de type 8 (`VIRTIO_PCI_CAP_SHARED_MEMORY_CFG`,
  `virtio_pci_cap64`) : identifiant de la région, BAR, décalage et longueur
  sur 64 bits. Rend `SharedRegions` (au plus `MAX_SHARED` = 4 régions,
  `get(identifiant)`, `iter()`).
- Refus (`SharedError`), la mémoire partagée du périphérique étant alors
  refusée en entier : capacité trop courte ou coupée ; BAR absent, hors de
  0 à 5 ou de ports ; région qui sort de son BAR (somme qui déborde de 64
  bits comprise) ; longueur nulle ; région qui n'est pas faite de pages
  entières (elle se projette par pages : mal alignée, elle ferait projeter
  ce qui partage ses pages) ; recouvrement d'une structure de la carte
  (commune, notifications, ISR, configuration propre), de la table MSI-X
  ou de ses bits en attente, ou d'une autre région ; deux régions du même
  identifiant ; plus de quatre régions.
- `locate` et `Locations` ne changent pas : aucun pilote existant n'est
  touché.
- Essais : `crates/quartz-virtio/tests/partage.rs` (espaces de
  configuration fabriqués, sains, débordants, recouvrants, tronqués ;
  disposition jugée contre les en-têtes publiés ; campagne
  `virtio-partage`) ; 19 mutants ajoutés à `scripts/mutants.py`.
- Ce qui n'est pas prouvé : aucune carte réelle ni QEMU ne l'a encore
  exercé (c'est OQ-3).

## OQ-2 — commandes de l'accélération de virtio-gpu, logique pure

- Nouveau module `quartz_virtio_gpu::accel` : `Command` (`CapsetInfo`,
  `Capset`, `ContextCreate` avec le capset dans `context_init`,
  `ContextDestroy`, `ContextAttach`, `ContextDetach`, `CreateBlob`,
  `MapBlob`, `UnmapBlob`, `Unref`, `Submit`, `ScanoutBlob`), `encode(fence,
  ring, out)` (champs `ctx_id` et `ring_idx`, drapeau
  `VIRTIO_GPU_FLAG_INFO_RING_IDX` ; une ligne de temps sans barrière n'est
  pas écrite), `Expect`, `Reply` (`CapsetInfo`, `Capset { bytes }`,
  `MapInfo` et son mode de cache `Cache`), `decode` hostile.
- Fonctionnalités : `FEATURE_VIRGL`, `FEATURE_RESOURCE_BLOB`,
  `FEATURE_CONTEXT_INIT`, `WANTED` (avec l'EDID du 2D) et `offered` (les
  trois ensemble, sinon pas d'accélération).
- Une commande qui n'a pas de sens n'est pas encodée : contexte ou
  ressource 0, capset hors de 1 à 255, blob vide, hors pages entières ou
  d'une autre mémoire que `HOST3D` (un blob de l'invité demanderait une
  liste de pages), décalage de projection hors pages, soumission vide, de
  plus de `MAX_SUBMIT_BYTES` (4 Kio) ou qui n'est pas faite de mots, capset
  de plus de `MAX_CAPSET_BYTES` (1 Kio).
- Réponses : type exact attendu, longueur entière pour les réponses de
  taille fixe, barrière revenue telle quelle (drapeau et numéro) ; un
  capset rend au plus les octets que le périphérique dit avoir écrits et
  au plus ceux demandés, jamais zéro.
- File de contrôle : `Control::submit_accel(ring, area, &commande, fence,
  ligne de temps, charge)` (deux tampons ; trois pour `Submit`, dont les
  octets sont dans une zone de l'appelant, de la taille dite exactement) et
  `Control::complete_any(ring, area, capset)`, qui rend `Finished::Flat`
  (2D) ou `Finished::Accel` et copie le capset chez l'appelant.
  `Control::complete` (2D) est inchangée pour un pilote sans accélération ;
  une réponse accélérée reprise par elle rend `Error::Payload`, sans casser
  la file. `Error` gagne la variante `Payload` (**rupture de source** pour
  un `match` exhaustif hors du dépôt ; aucun dans Quartz).
- `scripts/table-virtio.py` ignore les `#define` écrits au milieu d'une
  structure : `virtio_gpu_resource_create_blob` entre dans la table des
  en-têtes (`crates/quartz-banc/donnees/linux-virtio.tsv`, régénérée :
  ajouts seulement, dont les structures `virtio_net_stats_*` qui tombaient
  sous le même défaut).
- Essais : `crates/quartz-virtio-gpu/tests/accel.rs` (constantes et
  disposition de chaque commande contre les en-têtes publiés, octets hors
  champs à zéro, réponses hostiles, campagne
  `virtio-gpu-accel-reponses`, file de contrôle avec un périphérique
  simulé, 2D et accélération mêlés) ; 45 mutants ajoutés.
- Ce qui n'est pas prouvé : aucun périphérique réel ne les a reçues
  (c'est OQ-4, sous QEMU).

## OQ-3 — la fenêtre de l'hôte

- Registre (`quartz_wire::registry`) : quatrième chose à prendre,
  `What::HostWindow` (4). `Registry::window(case, octets)` l'annonce pour
  une fonction **d'affichage** (`PIN_CLASSES`) en service, une fois par
  mise en service, non vide, en pages entières, de `WINDOW_MAX` (16 Gio)
  au plus ; une nouvelle réclamation l'oublie. Sans fenêtre, « prendre »
  rend `STATUS_NONE`. Côté pilote, `take_window(lien, réclamation)` rend
  la poignée et sa taille (que le pilote ne connaît pas d'avance) : la
  taille annoncée doit être celle que le noyau dit de la poignée ; toute
  autre réponse fait fermer la poignée.
- `quartz_virtio::transport::Shared::frames(&fonction)` : les trames de
  la machine qu'une région partagée couvre, ou rien (BAR absent, de ports,
  non posé, non aligné, région qui n'y tient pas, fin au-delà de 52 bits).
- `quartz-devmgr` : pour une fonction virtio, lit les régions de mémoire
  partagée (OQ-1), retient celle d'identifiant 1, la fait admettre par le
  registre et la dit au journal (`devmgr: 00:03.0 host window, 65536
  pages` : ses pages, jamais son adresse). « Prendre » la dérive de la
  racine des périphériques avec lecture, écriture, projection et
  `DUPLICATE` (le pilote en dérivera un blob à la fois), **sans** `DMA`
  et sans attache à l'IOMMU, sans cache (`UC`), hors du plafond de 16 Mio
  des registres. Des capacités de mémoire partagée fausses : pas de
  fenêtre, dit au journal, la carte sert en 2D.
- `quartz-gpud` : demande `accel::WANTED` ; si la carte offre les trois
  fonctionnalités de l'accélération, prend la fenêtre et le dit (`gpu:
  acceleration offered, host window of 65536 pages`), puis cherche le
  capset de Venus parmi ceux que la carte annonce (`Config::capsets`, au
  plus `MAX_CAPSETS` = 16 ; `GET_CAPSET_INFO`, `GET_CAPSET`) et le garde
  en octets bruts (`gpu: venus capset version 0, 160 bytes`) : début
  d'OQ-4. Il ne projette pas la fenêtre, ne crée aucun contexte. Le 2D est
  inchangé ; l'attente d'un retour de la file est factorisée
  (`Card::idle`), `drain` s'en sert comme avant.
- Scénario `gpu-venus` de `scripts/essai-pilotes.py` (QEMU avec
  `virtio-gpu-gl-pci,venus=on,blob=on,hostmem=256M`, `-display
  egl-headless`, mémoire de l'invité en memfd) : les trois lignes
  ci-dessus, puis le déroulé de `gpu-2d` ; la capture, lue par VNC (le
  balayage d'une carte accélérée est une texture, que `screendump` refuse
  : « no surface »), est identique au pixel à celle du GOP et à l'image
  attendue. `Vnc.keep()` et `Vnc.rgb()` gardent l'image reçue.
- Essais : `crates/quartz-wire/tests/fenetre.rs`, un essai de plus dans
  `crates/quartz-virtio/tests/partage.rs`, 23 mutants ; tranche Miri 7
  étendue à `fenetre`.
- À reprendre par l'intégrateur : la ligne de `quartz-gpud` et celle de
  `quartz-devmgr` au README, le manuel, et un scénario `gpu-venus` dans la
  liste de ceux que la porte ou la CI joue (il demande un hôte avec
  virglrenderer et une carte qui sait Vulkan : pas la CI d'aujourd'hui).
- Ce qui n'est pas prouvé : aucune projection de la fenêtre (aucun blob) ;
  rien derrière l'IOMMU ; une seule machine hôte ; Basalte 0.33.0
  (`basalte.rev`), pas 0.35.0.

## OQ-5 — décalages et budget (et la logique du protocole d'OQ-4)

- Nouveau module `quartz_wire::accel`, logique pure : le protocole que
  `quartz-gpud` servira au moteur de rendu, à **un seul client** reconnu
  par l'étiquette de sa poignée. Étiquette de protocole `LABEL`
  (`0x5141_0001`). Quatre demandes : bonjour (`OP_HELLO` : octets du
  capset, octets de la fenêtre, capset joint), créer un blob
  (`OP_BLOB_CREATE` : ressource, octets, mode de cache, poignée jointe),
  détruire un blob (`OP_BLOB_DESTROY`), soumettre (`OP_SUBMIT`, octets
  joints au message).
- `accel::Server` décide (`Action`) et tient la session : rien avant
  bonjour ; bonjour redit par un client relancé fait d'abord rendre au
  pilote ce que tenait l'ancienne session (`Action::Hello { again }`,
  `Server::live`) ; une demande à la fois (le pilote dit l'issue par
  `greeted`, `created`, `destroyed` avant la suivante, sinon
  `STATUS_BUSY`).
- Les blobs sont rangés dans la fenêtre **par le pilote** : premier
  décalage où le blob tient sans en toucher un autre, pages entières, au
  plus `Limits::blobs` blobs (64 au plus) et `Limits::bytes` octets (la
  fenêtre au plus). Le client ne dit ni ne voit jamais un décalage. Seul
  le drapeau « projetable » est servi. Un blob que la carte refuse rend
  sa place et son budget. Les numéros de ressource partent de `0x100`
  (au-dessus du 2D) et ne sont jamais repris, même d'une session à
  l'autre.
- **Écart par rapport à la demande** : une soumission tient dans les
  octets d'un message de Basalte, `MAX_SUBMIT_BYTES` = 256 et non 4 Kio.
  Hors de son anneau, Opale ne soumet que `vkCreateRingMESA` et
  `vkNotifyRingMESA` (quelques dizaines d'octets, mesuré au banc) ; 4 Kio
  demanderaient une mémoire partagée de plus entre le client et le
  pilote. Balayage d'un blob, présentation et barrières ne sont pas
  encore du protocole.
- Essais : `crates/quartz-wire/tests/accel.rs` (dont la campagne
  `accel-fenetre` : un client hostile n'obtient jamais deux blobs qui se
  recouvrent, ni hors de la fenêtre, ni plus que son budget, ni un numéro
  repris) ; 32 mutants ; tranche Miri 7 étendue à `accel`.
- Ce qui n'est pas fait : le service ne sert pas encore ce protocole
  (OQ-4) ; aucun client ne l'a parlé.

## OQ-4 — `quartz-gpud` sert le protocole de l'accélération

> **Remplacé en partie par « Corrections de la relecture » plus bas** : le
> client n'est plus « le premier qui parle », les commandes ne sont plus
> attendues, le témoin n'est plus le client de l'accélération, et le
> protocole (`LABEL` 0x5141_0002) n'est plus celui décrit ici.

- `quartz-gpud` sert `quartz_wire::accel` à côté du 2D, par la même file
  de contrôle, une commande à la fois (`Card::accel`, échéance d'une
  seconde, comme un lot du 2D) :
  - **bonjour** : `CTX_CREATE` du contexte 1 avec le capset de Venus
    dans `context_init` ; le capset part en octets joints à la réponse,
    tel que la carte l'a donné. Redit : les blobs de la session d'avant
    sont retirés de la fenêtre, détachés et libérés, le contexte détruit,
    puis recréé ;
  - **créer un blob** : `RESOURCE_CREATE_BLOB` (mémoire de l'hôte,
    projetable, identifiant du client), `CTX_ATTACH_RESOURCE`,
    `RESOURCE_MAP_BLOB` au décalage choisi par le pilote, puis
    `memory_derive` de la fenêtre : la poignée du client est **réduite à
    ce blob** (lecture, écriture, projection), sans cache (`UC`) quel que
    soit le mode que l'hôte dit — ce mode est rendu au client. Un refus à
    une étape défait les précédentes et rend un code ;
  - **détruire un blob** : `RESOURCE_UNMAP_BLOB`, `CTX_DETACH_RESOURCE`,
    `RESOURCE_UNREF` ;
  - **soumettre** : les octets du message, recopiés dans la zone DMA des
    listes (libre hors d'un lot), partent par `SUBMIT_3D`.
- Budget d'une session : 64 blobs, 192 Mio (128 avant la 0.42.0). Un refus de la carte est dit
  au journal (`gpu: blob refused by the card (create|attach|map)`, `gpu:
  blob not derived from the host window`) et rendu au client ; seule une
  file cassée arrête le pilote, comme en 2D.
- **Le client** est le premier appelant qui parle ce protocole, et lui
  seul tant que le pilote vit. **Provisoire** : c'est au manifeste de le
  nommer (voir « reste à faire »).
- `quartz-devmgr` : la fenêtre est confiée avec `DUPLICATE` **et
  `TRANSFER`** (correctif d'OQ-3 trouvé sous QEMU : une dérivée n'a que
  des droits de sa source, le pilote ne pouvait pas confier un blob).
- `quartz-rt` : `Buffer::data()` et `Buffer::set_data()` (octets joints
  d'un message, 256 au plus), `DATA_BYTES`.
- Témoin (`quartz-witness`, fonctionnalité `gpu`) : à la place du moteur
  de rendu, il dit bonjour, vérifie le capset, essuie un refus, crée deux
  blobs (32 pages et 1), les projette, y écrit, les relit, les détruit,
  redit bonjour. Scénario `gpu-venus` : `witness: accel hello, capset of
  160 bytes, first word 1, window of 65536 pages`, `witness: accel blobs
  256 and 257 mapped apart, cache mode 1, written and read back`,
  `witness: accel blobs destroyed, session reopened`. Les scénarios sans
  carte accélérée attendent `witness: no acceleration`.
- Rejoués sous QEMU : `gpu-2d`, `gpu-venus`, `gpu-curseur`, `gpu-taille`,
  `gpu-repos`, `gpu-mort`, `gpu-absente`.
- **Reste à faire, non prouvé** :
  - rien n'a été **soumis** à un contexte réel (`OP_SUBMIT` n'est essayé
    que par la logique pure) : il faut un client qui parle Venus (Opale) ;
  - balayage d'un blob (`SET_SCANOUT_BLOB`), présentation, barrières et
    réveil du client : pas dans le protocole ;
  - la mort du client ne rend rien avant son prochain bonjour (le pilote
    n'en est pas averti) ; la poignée d'un blob détruit reste chez le
    client, sur une plage de la fenêtre qui n'est plus projetée par
    l'hôte, puis réattribuable **au même client** seulement ;
  - le client nommé par le manifeste ; le mode de cache (OQ-7) ;
  - rien derrière l'IOMMU ; pas de mutants de services
    (`scripts/mutants-services.py`) pour ces chemins ; manifeste, README
    et manuel à mettre à jour par l'intégrateur.

## Corrections de la relecture (`ba9975e..`)

Relecture indépendante des cinq commits : 2 graves, 5 moyens, 6 mineurs
(2026-12-24). Tout est corrigé ici, sauf
la révocation (M3), que le noyau ne permet pas : elle est demandée à
Basalte (OB-6) et contenue en attendant.

### Protocole `quartz_wire::accel`, version 2 (`LABEL` 0x5141_0002)

- **Qui parle (G1, M2)** : le moteur de rendu est **nommé par le
  manifeste du pilote** (`caps = [receive, registry:0x038000, log,
  endpoint:<moteur>]`). Le pilote n'en retient que l'étiquette (l'indice
  du service, posé par `init`) et ne se sert jamais du point d'appel.
  `accel::route(renderer, caller, label)` juge chaque appel **avant toute
  lecture** : le moteur de rendu ne parle que l'accélération, tout autre
  appelant ne parle que l'écran ; le reste reçoit `STATUS_DENIED`
  (`quartz_wire::gpu::STATUS_DENIED` = 6 est nouveau). Sans moteur nommé,
  personne ne parle l'accélération. Le moteur de rendu ne peut donc ni
  prendre l'image de balayage, ni le curseur, ni les figer ; le
  compositeur ne peut ni ouvrir de session, ni la fermer. Le moteur de
  rendu doit avoir `receive` (Basalte ne nomme que des serveurs).
- **Rien n'attend la carte (G2, M1)** : toute demande reçoit aussitôt
  `STATUS_PENDING` ; le client vient chercher l'issue par `OP_RESULT`.
  Une demande à la fois (`STATUS_BUSY`). `accel::Server` est une machine
  pure : `step()` rend la prochaine commande à envoyer, `answered()`
  reçoit sa réponse, `expired()` son délai passé. Le capset de Venus est
  cherché par les mêmes pas, après le départ du pilote.
- **Délai passé** : la **session** est fermée (toute demande reçoit
  `STATUS_DEVICE`, plus aucune commande ne part), pas le pilote. Quand la
  réponse tardive vient, tout ce que la session tenait est rendu à la
  carte et un bonjour repasse. Si elle ne vient jamais, l'accélération
  reste fermée jusqu'à la relance du pilote. Une carte qui refuse de
  rendre (UNMAP, DETACH, UNREF, CTX_DESTROY : m1, m5) ou répond autre
  chose que ce qui est attendu condamne l'accélération de la même façon
  (`broken`) : on ne sait plus ce que la fenêtre porte.
- **Témoin de vie (M4)** (resserré à la 0.41.0, dernière section) : `OP_HELLO` exige une poignée, une mémoire que
  le client paie. Le pilote la regarde une fois par seconde
  (`quartz_rt::block::peer_gone`, rendu public) : `PeerClosed`, et tout
  est rendu à la carte (`Server::client_gone`). Limite dite : le noyau ne
  dit pas qui paie une mémoire. Un client qui joint celle d'un autre n'est
  pas vu mort, ou est cru mort trop tôt : sa session se ferme, ce qui ne nuit
  qu'à lui, et rien d'autre n'en est conclu (voir la fenêtre).
- **Fenêtre (M3)** (remplacé à la 0.41.0, dernière section) : une plage confiée n'est **jamais reprise tant que vit
  le pilote** (rangement à la suite), ni par un nouveau bonjour, ni après la
  mort du témoin de vie ; les numéros de ressource ne sont jamais repris. La
  projection gardée d'un blob détruit ne donne donc sur aucun autre blob.
  Conséquence : toutes les sessions ensemble ne rangent que la taille de la
  fenêtre (256 Mio sous QEMU) ; ensuite, `STATUS_WINDOW` jusqu'à la relance
  du pilote.
  Une poignée dont la réponse n'a pas pu partir rend son blob à la carte
  (m2, `Server::granted(slot, false)`).

### `quartz-gpud`

- Une seule commande accélérée en vol, jamais attendue : sa réponse est
  reprise entre deux appels (`Card::poll`), ou par un lot du 2D qui la
  croise (`Card::drain` n'attend plus que les commandes du 2D). Délai
  d'une seconde par commande (`ACCEL_NS`). Le fil principal se réveille
  sur l'interruption, à l'échéance de la commande, ou une fois par
  milliseconde sans MSI-X.
- Les octets d'une soumission ont **leur page DMA** (47 pages réclamées
  au lieu de 46) : la zone des listes sert aux lots du 2D pendant qu'une
  soumission est en vol.
- Une poignée au plus est acceptée par message (le témoin de vie) ;
  toute autre est refermée sitôt reçue.
- Journal (m3) : chaque état une fois (`gpu: acceleration kept for the
  renderer the manifest names`, `gpu: venus capset version V, N bytes`,
  `gpu: accelerated command unanswered, acceleration suspended`, `gpu:
  late answer taken, acceleration resumes`, `gpu: card does not give
  back, acceleration closed`, `gpu: renderer gone, N blobs taken back`,
  `gpu: accelerated session closed, nothing held`) ; les refus de la
  carte et les appels refusés sont dits au premier, puis à chaque
  décuple.
- m6 : le commentaire des ressources du 2D est revenu sur `SCANOUT_ID`.

### `quartz-devmgr`, `quartz-virtio`, `quartz_wire::registry`

- **M5** : `quartz_virtio::transport::memory_bases` relit les bases des
  BAR d'une fonction **sans rien écrire** ; `window_clear_of` refuse une
  fenêtre dont les trames couvrent la base d'un BAR d'une autre fonction
  de la machine, ou d'un autre BAR de la sienne. Le gestionnaire retient
  au départ où sont toutes les fonctions (96 au plus ; au-delà, aucune
  fenêtre n'est confiée) et juge la fenêtre à la réclamation (`devmgr:
  … host window over another BAR, refused`). Limite dite : seules les
  bases sont comparées (les tailles des BAR des voisines ne sont pas
  mesurées, cela demanderait d'écrire dans leur configuration pendant
  qu'un pilote les tient) ; un BAR voisin qui commencerait sous la
  fenêtre et finirait dedans n'est pas vu, ce que le micrologiciel ne
  pose pas.
- **m4** : la fenêtre ne se prend qu'une fois par réclamation
  (`OP_TAKE` rend ensuite `STATUS_NONE`).

### Essais

- Hôte : `crates/quartz-wire/tests/accel.rs` réécrit (20 essais, dont
  une campagne client hostile + carte lente ou qui refuse + mort du
  client + délais, contre une carte simulée qui juge chaque commande :
  aucune plage reprise dans une session, aucun recouvrement, ressources
  uniques, démontage dans l'ordre) ; `tests/fenetre.rs` (fenêtre prise
  une fois) ; `quartz-virtio/tests/partage.rs` (bases des BAR, fenêtre
  et BAR voisins). C'est là qu'est jugée la logique du service : le
  pilote ne fait plus que traduire les pas en commandes.
- Mutants : les 34 de l'ancien protocole remplacés par 58 pour le
  nouveau, 1 de plus pour le registre, 14 de plus pour `transport.rs` ;
  tous tués (`mutants.py quartz-wire/src/accel.rs
  quartz-wire/src/registry.rs quartz-virtio/src/transport.rs`). Cinq
  survivants au premier passage montraient des contrôles redondants : ils
  ont été retirés du code, pas de la liste.
- `quartz-render` (`services/render`, programme d'essai) : le moteur de
  rendu que `gpu.silex` nomme. Il vérifie que l'écran lui est refusé,
  que chaque poignée de blob a **exactement** la taille du blob et les
  droits lire, écrire, projeter (`handle_info`), qu'elle ne se duplique
  pas, ne se dérive pas plus grande, ne se projette pas une page plus
  loin ; que deux blobs sont à part ; qu'une projection gardée ne voit
  pas le blob suivant ; qu'une soumission part. Le témoin, lui, vérifie
  que l'accélération lui est refusée, même malformée, même avec une
  poignée.
- Scénarios QEMU nouveaux : `gpu-rendu-mort` (le moteur de rendu meurt
  avec deux blobs : rendus, écran servi) et `gpu-lent` (pilote d'essai
  qui retient le capset trois secondes, une soumission trois secondes,
  une autre toujours : seule la session en pâtit, l'écran est servi à
  chaque étape par une présentation de plus, pilote jamais relancé).

### Revue de sécurité — à reprendre telle quelle

- **La soumission est relayée sans filtrage.** `quartz-gpud` ne lit pas
  les octets qu'il soumet et ne sait pas ce qu'est Venus : il borne leur
  longueur (256 octets, des mots entiers) et le contexte où ils vont (le
  seul contexte du seul moteur de rendu). **La frontière est le contexte
  Venus de l'hôte** (virglrenderer et la carte de l'hôte) : un moteur de
  rendu hostile y fait ce que Venus lui permet, et rien dans Silex ne
  l'en protège. Vu sous QEMU : des octets qui ne sont pas du Venus sont
  pris par la carte (`SUBMIT_3D` répond OK), refusés par le serveur de
  rendu de l'hôte, et le contexte ne crée plus rien ensuite.
- Le moteur de rendu ne reçoit de Silex que des poignées réduites à ses
  blobs ; ni la fenêtre, ni un décalage, ni une adresse, ni le DMA, ni
  l'écran.
- **Non révocable (M3), levé à la 0.41.0** (« Reprise des blobs », dernière
  section ; ce qui suit ne vaut que jusqu'à la 0.40.2) : une poignée de blob et ses
  projections survivent à la destruction du blob, à la fermeture de la
  session et à la mort du pilote (Basalte 0.33 à 0.35 : une mémoire
  dérivée vit tant qu'une poignée ou une projection la tient ; rien ne
  retire une projection à un autre processus). Ce qui le contient : un
  seul client, nommé par le manifeste ; aucune plage confiée ne ressert
  tant que vit le pilote, quoi que dise le témoin de vie (« Corrections de
  la seconde relecture »). Ce qui reste ouvert : après la **mort du
  pilote**, le pilote relancé ne sait rien des anciennes poignées ; le
  même moteur de rendu garde des projections sur la fenêtre. Tant qu'un
  seul moteur de rendu existe, il ne lit que sa propre mémoire de l'hôte.
  Demande OB-6 à Basalte.
- **Une commande que l'hôte ne finit pas** : montré depuis, et corrigé ;
  voir « Corrections de la seconde relecture », N2.
- `quartz-gpud` tient un point d'appel vers le moteur de rendu dont il
  n'a pas l'usage : c'est le seul moyen de nommer un service dans un
  manifeste. Demande à Basalte : une capacité qui nomme sans donner.

### Prouvé, non prouvé

- Prouvé sous QEMU 11.1.4 (Venus, sans IOMMU) : `gpu-venus`,
  `gpu-rendu-mort`, `gpu-lent` ; rejoués : `gpu-2d`, `gpu-curseur`,
  `gpu-taille`, `gpu-absente`, `gpu-tables`, `gpu-mort`, `gpu-repos`.
- Qu'une commande de Venus puisse retenir la file de contrôle de QEMU :
  prouvé depuis (`gpu-opale-retenu`, plus bas).
- Non prouvé : M5 sous QEMU (aucune carte de QEMU ne ment sur la taille
  de son BAR : essais d'hôte seulement) ; rien derrière l'IOMMU ; pas de
  mutants de services pour ces chemins.
- La présentation d'un blob est venue depuis (« Montrer l'image du moteur
  de rendu », plus bas). Reste : mode de cache (OQ-7) ; manifeste de
  l'assemblage.


## La première image d'Opale sur le banc

- Manifeste `services/manifests/opale.silex` : `gpu` nomme `opaled`
  (`endpoint:opaled`), `opaled` tient l'accélération, `presente` l'écran.
- `scripts/services.sh opale` avec `QUARTZ_OPALE=<dossier>` : les binaires
  `opaled` et `opale-presente` viennent du dépôt d'Opale (`silex/`), ils
  ne sont pas construits ici.
- Scénarios `gpu-opale` (carte accélérée : image rendue par la carte de
  l'hôte à travers Venus, anneau dans un blob, relue, présentée par le
  chemin 2D) et `gpu-opale-sans` (même image par la carte logicielle) :
  capture comparée au pixel à `QUARTZ_OPALE_REFERENCE`, un PPM rendu par
  Opale sur l'hôte. Verts le 2026-12-24. Ils ne sont pas dans la CI : ils
  demandent le dépôt d'Opale, non publié.

## Montrer l'image du moteur de rendu

Sans qu'un pixel passe par le processeur, et sans donner l'écran au moteur.

- **Offrir** (`accel::OP_BLOB_OFFER`, le moteur de rendu) : « ce blob porte
  une image de tant de pixels, tant d'octets par ligne ». Jugé sur la taille
  du blob ; une offre ne se change pas, et finit avec son blob ou sa session.
- **Montrer** (`gpu::OP_SHOW_BLOB`, le détenteur de l'écran seul) : la
  ressource, et deux zones changées au plus. L'offre doit être à la
  définition de l'écran, sinon `STATUS_NO_BLOB`.
- **Une copie privée, faite par la carte** (`quartz_virtio_gpu::blit`,
  `Stage`). Balayer le blob lui-même (`SET_SCANOUT_BLOB`) a été
  écrit et marchait ; abandonné, parce que le moteur garde sa mémoire Vulkan
  et pouvait donc changer l'écran sans présentation. Le retirer au moteur
  est impossible : virtio-gpu ne sait pas reprendre une mémoire à un
  contexte Venus. Le pilote tient donc un contexte de copie à lui (capset
  virgl2, contexte 2), y attache ses deux ressources de balayage et le blob
  offert, et présente en deux lots : `BLIT` des zones vers l'image cachée,
  puis, sa réponse reçue, bascule et affichage.
- **Fin de l'image** (`Stage::retire`) : une image dont l'offre a fini
  quitte l'écran dans le même tour, avant que son blob soit rendu. L'écran
  passe à une **image neutre**, noire, que le pilote paie et que personne
  n'écrit. Fermeture de séance, mort du moteur et bascule refusée passent
  par là. Refusée par l'hôte, elle est redemandée à la présentation
  suivante ; à moitié faite, elle est défaite avant. Le détenteur de l'écran présente ensuite la sienne.
- **Remise et restitution** : offrir remet l'image. Pour la réécrire, le
  moteur la **reprend** (`accel::OP_BLOB_TAKE`) : le pilote répond une fois sa
  dernière copie finie, barrière reçue, et refuse de la montrer
  (`STATUS_BLOB_TAKEN`) jusqu'à ce qu'elle soit offerte de nouveau. L'écran garde
  la copie déjà faite. **Au compositeur** : `STATUS_BLOB_TAKEN` ne change rien,
  il montre l'image suivante ; `STATUS_NO_BLOB` dit l'offre finie, et il
  **recompose en entier** son image 2D avant de la présenter (ses pages
  peuvent dater d'avant un verrouillage). `opaled` le suit depuis Opale 0.12.2.
  **Ce que cela ne tient pas** : le pilote refuse de montrer, il n'empêche
  pas d'écrire. Un moteur qui écrit une image remise pendant la copie, par sa
  projection ou par Vulkan, met à l'écran un mélange de ses propres images.
  L'empêcher demande que le noyau retire une projection (OB-6), et que l'hôte
  retire une mémoire à un contexte Venus, ce que virtio-gpu ne sait pas faire.
- **Hôte sans virgl2** : `gpu: no copy context, images of the renderer not
  shown`, le détenteur reçoit un refus et garde le chemin 2D. Jamais joué.
- Quatre blobs offerts au plus dans le contexte de copie à la fois.

Prouvé (`gpu-opale-bureau`, QEMU 11.1.4, virglrenderer 1.3.0, sans IOMMU) :
six images d'un bureau (fenêtres translucides, système devant)
identiques au pixel ; écran inchangé quand le moteur écrit
dans la sortie montrée sans présentation ; écran neutre après la
fermeture et après la mort du moteur, puis l'image 2D que son détenteur
présente. Non prouvé : ce qu'on voit si le
moteur écrit **pendant** la copie (un mélange de ses propres images, dans
cette présentation) ; rien derrière IOMMU ; une seule taille.

**Surface de confiance ajoutée** : le pilote soumet lui-même à virglrenderer
deux commandes fixes (typer, copier) dont les seuls paramètres venus du
moteur sont une taille et un pas de ligne déjà jugés. Ce code n'est pas relu.

## Corrections de la seconde relecture (`7f158d3..`)

Seconde relecture indépendante : 5 moyens (N1 à N5), 6 mineurs (n1 à n6).

### N2 — une vraie commande Venus retient la file de QEMU

**Mesuré** (QEMU 11.1.4, virglrenderer 1.3.0). Soumettre ne retient rien :
QEMU passe les octets au serveur de rendu et répond. Mais créer un blob
attend la réponse du contexte de rendu **dans la boucle principale de
QEMU**. `opaled` soumet hors de l'anneau `vkWaitForFences` (trois
secondes, une barrière que rien ne lève), puis demande un blob : QEMU
entier s'arrête 3,0 s (QMP compris). Avec le pilote de `7f158d3`, le lot
de l'écran pris derrière tuait le pilote (`gpu: FAILED card broken`),
accélération et écran perdus jusqu'à la relance.

- **À la source** : une soumission porte une barrière sur la ligne de temps
  0 du contexte (`VIRTIO_GPU_FLAG_FENCE`, `ring_idx`). La carte n'y répond
  qu'une fois les octets **exécutés** ; comme le pilote n'a qu'une commande
  accélérée en vol, il ne demande plus jamais un blob à un contexte occupé.
  La même attente condamne la session au bout d'une seconde et rien
  d'autre : QMP répond en 6 ms au plus, 2 727 présentations en quatorze
  secondes, aucune refusée, la plus lente 12 ms (`gpu-opale-bloque`).
- **Si la file est retenue quand même** (autre chemin, autre QEMU) :
  `accel::silence` juge le silence d'un lot de l'écran. Derrière une
  commande accélérée il attend dix secondes au lieu d'une, et c'est la
  session qui est condamnée (`gpu: screen held behind an accelerated
  command, its session is closed`). `gpu-opale-retenu` retire la barrière
  (`essai-sans-barriere`) : file retenue trois secondes pour de vrai,
  aucune relance, écran repris, session rendue.
- **Pas de mort en boucle** : un pilote relancé ne demande rien d'accéléré
  avant soixante secondes (`accel::opening`), deux fois la fenêtre de
  `restart = 5/30s` ; le client reçoit « plus tard » (`gpu-relance`).
- **Limites** : une retenue sans fin de QEMU arrête la machine entière,
  rien dans l'invité n'y peut. Pendant une retenue, l'écran est gelé. Une
  soumission qui ne finit jamais laisse l'accélération fermée jusqu'à la
  relance du pilote. Un QEMU qui ne connaît pas `ring_idx` répondrait
  avant l'exécution : la seconde défense reste seule (non essayé).
- **Contrat pour Opale** : une soumission hors de l'anneau s'exécute en
  moins d'une seconde ; toute attente se met dans l'anneau.

### N1 — la fenêtre et les BAR voisins

`window_clear` et `window_clear_of` sont remplacées par `transport::Span`.
On juge l'intervalle qui va de la **base du BAR porteur**, connu par son
numéro, à la fin de la fenêtre (additions vérifiées, 64 bits) : la base
d'aucun autre BAR de la machine ne doit y être, et il ne touche rien de ce
qu'un pilote tient déjà (registres et fenêtres confiés, tailles connues).
Les deux contournements de la relecture sont des essais ; campagne
`fenetre-et-bar` contre un jugement page à page. **Reste** : une carte qui
mentirait aussi sur la **base** de son BAR, pour se dire dans celui d'une
voisine non réclamée qui commence plus bas ; la voir demanderait de
mesurer les voisines, donc d'écrire dans leur configuration. n6 : au-delà
de 96 fonctions, le journal dit que la fenêtre n'a pas pu être jugée.

### N3 — marques des constructions d'essai

`essai-lent`, `essai-sans-barriere`, `essai-echange`, `essai-tables` et les programmes
`quartz-render` et `quartz-victim` portent `QUARTZ-TEST-BUILD`.
`scripts/marques-essai.py` l'exige des sources (`check.sh`) et des
binaires construits (`services.sh`). Il nomme trois fonctionnalités encore
sans marque, hors de cette branche : `quartz-iwld/essai-depart`,
`quartz-iwld/essai-coupure-refusee`, `quartz-wifid/essai-arret`.

### N4 — un moteur de rendu, et un seul

`accel::sole_renderer` et `accel::route` lisent **tous** les `endpoint:` du
manifeste du pilote. Plusieurs : l'accélération est fermée à tous, c'est
dit, et aucun des nommés n'a l'écran. Un service qui tient `endpoint:gpu`
**sans être nommé** n'a pas l'accélération, mais reste pour le pilote un
client de l'écran : il ne peut pas le distinguer du compositeur. C'est
l'essai du manifeste de l'assemblage qui doit le refuser (demande écrite).

### N5 — la fenêtre

- Une plage dont la poignée n'est jamais partie (refus de la carte, client
  qui n'accepte pas) ressert.
- La fenêtre se range bout à bout. Le réemploi des trous, écrit à cette
  étape, a été **retiré** (M1 plus bas) : une projection gardée d'un blob
  détruit aurait donné sur le blob qui reprenait sa place.
- `STATUS_WINDOW` (7), distinct de `STATUS_BUSY` : la fenêtre est épuisée.

### Mineurs

- n1 : le client qui n'accepte pas de poignée reçoit `STATUS_DEVICE`
  aussitôt. Essayé à la relecture du code seulement.
- n2 : chaque poignée gardée après destruction coûte 128 octets au pilote,
  32 767 au plus (table du client) : son quota passe de 24 à 28 Mio, le
  compte du pire. Borner les créations aurait coupé un client honnête qui
  rend ses poignées. Calculé, non joué.
- n3 : le témoin de vie doit être une mémoire (`handle_info`), sinon
  `STATUS_BAD_REQUEST`.
- n4 : pour un « bonjour » dit alors qu'une issue n'a pas été cherchée :
  `STATUS_BUSY` jusqu'à ce qu'elle le soit, ou que le pilote voie le client
  précédent mort (une seconde). L'en-tête du module le dit.
- n5 : `gpu: renderer gone, N blobs to give back to the card` ; « nothing
  held » dit que c'est fait.

### Porte et CI

`scripts/gpu.sh` joue les scénarios `gpu-*` (une image par jeu de
fonctionnalités) ; `check.sh` l'appelle si Basalte et QEMU sont là
(`GPU=0` pour sauter, `--gpu-only` seul, `REQUIRE_GPU=1` pour l'exiger). La
CI a un travail `gpu` ; les quatre qui demandent la carte accélérée y sont
sautés, et c'est dit. Pourquoi : ils demandent `virtio-gpu-gl-pci` avec
Venus, un virglrenderer construit avec Venus et une carte Vulkan de l'hôte
(`/dev/dri/renderD*`) capable d'exporter sa mémoire en dma-buf ; les
machines hébergées n'ont pas de carte. Il faudrait une machine à soi avec
une carte, ou une image où une carte logicielle (lavapipe) sert Venus : non
essayé. **Le travail de la CI n'a jamais tourné** : rien
n'est poussé. Les scénarios `gpu-opale*` demandent le dépôt d'Opale, non
publié : hors de la CI.

## Corrections de la relecture de l'image (`d20c598`)

Relecture indépendante, deux constats graves, sept moyens, trois mineurs.

- **G1, G2 — ce que l'écran montre quand l'image du moteur finit**
  (`quartz_virtio_gpu::stage`) : une présentation refusée laissait l'image du
  moteur à l'écran, et le retour au 2D réaffichait un contenu périmé.
  L'image neutre du pilote remplace les deux. Copie et bascule partent en
  deux lots : rien ne bascule vers une image dont la copie n'est pas
  confirmée. Issue de bascule inconnue : image neutre ; neutre refusée : le
  pilote finit, et sa relance reprend l'écran.
- **Contexte de copie** : une soumission refusée condamne le contexte chez
  l'hôte ; il est détruit et refait. Sa destruction refusée : aucune image du
  moteur tant qu'elle ne l'est pas ; elle est redemandée à chaque
  présentation, et les images reviennent une fois faite.
- **M1 — quarantaine de la fenêtre** (`accel::Server`) : une plage confiée ne
  ressert pas, « bonjour » compris. La mort du client la libérait : retiré à
  la relecture suivante.
- **L'image avant le blob** (`accel::pump`) : dans un même tour, l'image
  quitte l'écran avant que son blob soit rendu à la carte.
- **M2 — écriture pendant la copie** : un moteur hostile n'y gagne rien (il
  mêle deux de ses images, qu'il peut dessiner mêlées). La cohérence, elle,
  demandait un protocole : « Remise et restitution ».
- **Sonnette** (`doorbell::relieve`) : le pilote regarde s'il peut réarmer les
  interruptions avant de dormir. Câblage dans `quartz-gpud` relu, non joué.
- **m1** : zones toutes vides, `Presented { 0, 0 }` sans rien envoyer.
- **m3** : ce document disait la fenêtre autrement que le code.

Non prouvé : le refus d'une copie ou d'une bascule par une vraie carte (joué
sur carte d'essai seulement, `tests/stage.rs`).

## Corrections de la seconde relecture (`83efc2a`)

- **Remise et restitution** : `OP_BLOB_TAKE`, plus haut, et sa limite.
- **Quarantaine sans condition** : une mémoire payée par un tiers pouvait
  servir de témoin de vie ; sa mort passait pour celle du moteur, qui gardait
  ses projections sur des plages redonnées. Basalte (0.33.0) ne dit ni qui paie
  une mémoire reçue, ni quel processus appelle : la mort du moteur ne se
  vérifie pas. Elle ne libère donc plus rien. **Coût** : relancer le moteur ne
  rend plus la fenêtre ; épuisée, l'écran reste au chemin 2D jusqu'à la
  relance du pilote. La révocation des projections (OB-6) lèvera la limite.
- **Bonjour après un changement de définition** : l'échange avec le
  gestionnaire remettait à zéro le nombre de poignées acceptées, et le bonjour
  suivant était refusé. `accept(1)` est dit juste avant la réception. Essai :
  scénario `gpu-bonjour`, qui remet ce nombre à zéro avant chaque réception,
  rouge avant, vert après.
- **Image neutre et contexte de copie refusés** : plus rien de définitif.
  L'image neutre est redemandée à chaque présentation, et ce qui en reste
  défait d'abord ; le contexte, après un changement de définition. Pages
  impossibles à reprendre au changement de définition : le pilote finit.

## Corrections de la troisième relecture (`b4d0784`)

- **Deux refus distincts** pour le compositeur : reprise passagère
  (`STATUS_BLOB_TAKEN`) et offre finie (`STATUS_NO_BLOB`).
- **Au revoir** (`accel::OP_BYE`) : ferme la session et rend le contexte sans
  en ouvrir une autre. Redire bonjour en laissait un vide, que gardait un
  moteur qui n'avait plus rien à faire. Le pilote lâche alors son témoin de vie.
- **Relancer le pilote** pour retrouver la fenêtre n'est sûr que si le moteur
  finit aussi : un ancien moteur vivant garderait ses projections.

## Reprise des blobs (0.41.0, Basalte 0.38.1)

OB-6 est livrée : la quarantaine sans condition (M3, puis seconde relecture)
est levée. Cette section corrige les précédentes.

- **Confier.** Le pilote dérive chaque blob de la fenêtre avec le droit
  `REVOKE`, garde cette poignée, et envoie un double sans ce droit. Le client
  projette avec `ACCESS_REVOCABLE`, sans quoi le noyau refuse.
- **Reprendre**, à la destruction, au bonjour suivant, à l'au revoir et à la
  mort du témoin de vie, dans l'ordre : l'image quitte l'écran ;
  `memory_revoke` (plus aucun processeur ne voit la plage) ; la carte retire le
  blob de la fenêtre, le reprend au contexte et le libère ; sa dernière réponse
  venue, la plage ressert. L'ordre compte : la révocation n'arrête pas la
  carte, et une plage rendue par la carte seule resterait visible du client.
- **Sans attendre.** `memory_revoke` se refait dans le noyau jusqu'au bout et ne
  rend jamais `WouldBlock` ; sa durée dépend du nombre de projections que le
  client a faites. Un fil à part l'appelle (`quartz_virtio_gpu::recall`), le fil
  principal sert l'écran. Au-delà du délai d'une commande (une seconde, comptée
  du départ de la reprise au moment où le pilote en tient l'issue), la session
  est condamnée, même si la reprise a fini entre-temps ; elle est rendue quand la reprise finit.
- **Refus du noyau** : le blob est rendu à la carte, mais sa plage est
  condamnée jusqu'à la relance du pilote, et c'est dit au journal. La demande
  qui l'a causé (détruire, au revoir, bonjour) reçoit `STATUS_DEVICE`, jamais
  `STATUS_OK` : le client a peut-être encore ses projections. Après un bonjour
  refusé ainsi, le suivant ouvre une session. La poignée d'auteur reste
  ouverte sans être redemandée : le noyau reprend à la mort du pilote. Au-delà
  de 64 plages condamnées, l'accélération se ferme.
- **Témoin de vie.** Une mémoire que son auteur peut reprendre ne dirait pas sa
  mort : le pilote projette le témoin sans `ACCESS_REVOCABLE`, ce que le noyau
  refuse d'une telle mémoire, et répond alors `STATUS_BAD_REQUEST`. Le témoin
  porte donc les droits lire et projeter. Ensuite, toute réponse du noyau qui ne
  dit pas le payeur vivant vaut sa mort (`peer_gone`), pour ce pilote comme pour
  les services de blocs et de réseau. Reste indécidable : qui paie.
- **Mort du pilote** : le noyau reprend tout avant d'annoncer sa fin ; le pilote
  relancé trouve une fenêtre que personne ne voit. Un moteur vivant qui touche
  un ancien blob, son anneau compris, en meurt.
- **Rangement** : le premier trou assez grand.

**L'image 2D et le curseur ne se reprennent pas et ne s'effacent pas.** Ce sont
des mémoires anonymes, jamais rangées dans la fenêtre. Un compositeur relancé
sous la même étiquette d'appel (`init` relance un service sans la changer)
reçoit **la même mémoire, avec la dernière image et le dernier curseur** de
celui d'avant, peut-être d'avant un verrouillage ; l'écran les montre jusqu'à sa
première présentation. Une autre étiquette reçoit `STATUS_BUSY` tant que vit le
pilote : la place n'est pas rendue à la mort de son détenteur. À l'assemblage :
un seul service tient `endpoint:gpu` avec l'écran ; à son départ, il efface
l'image et le curseur, et présente, avant toute autre chose ; en changer demande
de relancer le pilote.

Limites : le refus du noyau n'est joué que sur le modèle ; deux
processus vivants ne se partagent pas la fenêtre, donc `gpu-reprise` fait tenir
l'ancienne projection et le nouveau blob par le même ; rien derrière l'IOMMU ;
la reprise d'un blob projeté 4 000 fois a pris 3,2 puis 3,4 ms, de la demande du client à
l'issue lue, carte comprise (deux mesures, 2026-12-26, sous QEMU avec KVM,
quatre processeurs ; `gpu-reprise` l'écrit au journal, sans seuil). Le noyau
permet 4 096 projections par processus, tout compris : l'essai s'arrête 96 plus
bas, et un client qui irait au bout n'en ajouterait pas plus. Une reprise
partagée entre plusieurs processus n'est pas mesurée. Le fil qui écrit pendant
`gpu-reprise` écrit encore après la demande de reprise (compteur lu avant et
après) ; qu'une écriture tombe à l'instant même de la révocation n'est pas
observé ;
une fenêtre morcelée peut refuser un grand blob (`STATUS_WINDOW`) alors que le
total suffirait.

Quota : une poignée gardée meurt avec son blob, les 4 Mio qui les payaient (n2
de la seconde relecture) ne sont plus qu'une marge ; le quota reste à 28 Mio.

0.41.1 : le manifeste d'essai `opale` passe à 44 Mio, comme Silex. Deux images
de balayage de 3840 × 2160 ne tiennent pas dans 28, et le pilote refusait la
première (`gpu: first scanout refused, serving none`).

0.42.0 : `FLAG_SHAREABLE` laisse le moteur de rendu confier la poignée d'un blob ;
budget porté à 192 Mio (`quartz_wire::accel::SESSION`, compte au journal des
versions) ; image neutre et contexte de copie faits à l'ouverture de la séance.
