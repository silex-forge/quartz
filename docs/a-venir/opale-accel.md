# À venir : l'accélération graphique pour Opale

Travail fait sur la branche `travail/opale-accel` (partie de `c3221f1`,
0.39.2), **sans version ni entrée de CHANGELOG** : l'intégrateur reprendra
les entrées ci-dessous au moment de numéroter. Les demandes sont celles
d'Opale (`OQ-n`).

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
- Budget d'une session : 64 blobs, 128 Mio. Un refus de la carte est dit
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
