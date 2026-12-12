# Jalon Q.2 — tampon d'écran

But : un écran pour le bureau sans attendre PCI ni virtio, par le tampon
linéaire que le chargeur (Galet) tient du micrologiciel (GOP).

## Livré

1. `quartz-fb`, logique pure : géométrie vérifiée (largeur, hauteur, pas,
   format ; produit borné, pas ≥ largeur × octets par pixel), conversion des
   formats de pixel, présentation d'un tampon arrière vers la `Surface`
   ligne par ligne, **zones abîmées** (rectangles rognés à l'écran, fusion
   bornée, repli sur l'écran entier au-delà d'un nombre fixe de rectangles).
2. Processus pilote : projette le tampon en écriture combinée, réalise
   `Surface`, sert `present(zone)` à un client (le compositeur de Jaspe).

## Preuve

Hôte : surface simulée, propriétés (aucune écriture hors de l'écran quelle
que soit la zone demandée ; présentation par zones = présentation entière
sur les pixels touchés), fuzzing des géométries et des rectangles hostiles
(un client est hostile aussi). QEMU : premier pixel, capture comparée.

## Exigences pour Basalte

QB-3 (géométrie), QB-4 (cession de l'écran), QB-5 (lancer un processus),
QB-12 (ABI consommable).

## Reste à prouver

Le coût d'une présentation plein écran (cible de Silex : moins de 4 ms en
1280 × 800) ne se mesure que sous QEMU avec KVM.
