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
