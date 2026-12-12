# Jalon Q.8 — virtio-gpu 2D

Correspond au jalon 2.6 de Silex.

## Livré

Logique des commandes 2D (ressource, attache, transfert, vidage, scanout),
réponses vérifiées, zones abîmées de Q.2 réutilisées, processus pilote,
protocole d'affichage. Le rendu reste sur processeur : opaque, sans
animation.

## Preuve

Mire comparée par sondes et somme, identique quel que soit le nombre de
cœurs ; réponses fausses → pilote en échec, relancé. Cibles : premier
scanout en moins de 200 ms, présentation plein écran en moins de 4 ms.

## Exigences pour Basalte

QB-6, QB-7.
