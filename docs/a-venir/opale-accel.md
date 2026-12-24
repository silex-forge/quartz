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
