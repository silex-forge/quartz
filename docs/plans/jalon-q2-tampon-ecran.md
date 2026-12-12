# Jalon Q.2 — tampon d'écran

But : un écran pour le bureau sans attendre PCI ni virtio, par le tampon
linéaire que le chargeur (Galet) tient du micrologiciel (GOP).

État : **logique faite sur l'hôte (0.5.0)** ; le processus pilote reste à
faire.

## Livré

1. `quartz-fb`, logique pure (0.5.0) : géométrie vérifiée (largeur,
   hauteur, pas, format ; dimensions et pas bornés, pas ≥ largeur × 4 et
   multiple de 4, dernier pixel dans la mémoire reçue), formats BGRX, RGBX
   et masques de 1 à 16 bits par canal, présentation de l'image du
   compositeur vers l'écran par morceaux de 1 024 pixels, **zones abîmées**
   (rectangles rognés à l'écran, au plus 16, fusionnés au-delà avec celui
   qui coûte le moins de pixels), **curseur logiciel** (au plus 64 × 64,
   prémultiplié, fond sauvegardé puis rendu, position ramenée dans
   l'écran). Le repli sur l'écran entier du plan d'origine est remplacé
   par la fusion : rien n'est jamais présenté en moins.
2. [Interface de sortie](../design/surface-de-sortie.md), exigence
   partagée avec Jaspe (SJ-1 à SJ-7, QJ-1 à QJ-6).
3. À faire — processus pilote : projette le tampon en écriture combinée,
   réalise `Target` et `Source`, sert l'interface au compositeur.

## Preuve

Hôte : surface simulée, propriétés (aucune écriture hors de l'écran quelle
que soit la zone demandée ; présentation par zones = présentation entière
sur les pixels touchés), fuzzing des géométries et des rectangles hostiles
(un client est hostile aussi). QEMU : premier pixel, capture comparée.

## Exigences pour Basalte

QB-3 (géométrie) et QB-4 (cession de l'écran), offertes à `init` depuis
Basalte 0.6.24 ; QB-5 (lancer un processus), QB-12 (ABI consommable),
QB-13 (masques de pixels).

## Reste à prouver

Le coût d'une présentation plein écran (cible de Silex : moins de 4 ms en
1280 × 800) ne se mesure que sous QEMU avec KVM.
