# Jalon Q.5 — transport virtio 1.x sur PCI

## Livré

`quartz-virtio` : lecture des capacités propres au fabricant (structures
commune, de notification et du périphérique : BAR existant, plage dans le
BAR), initialisation dans l'ordre de la norme, négociation des
fonctionnalités (`VERSION_1` exigée), pose des files de Q.1, MSI-X, remise à
zéro bornée. Trait d'accès aux registres projetés.

## Preuve

Hôte : périphérique simulé complet, qui ment à chaque étape (statut qui ne
suit pas, taille de file nulle ou non puissance de deux, génération de
configuration qui bouge). QEMU : négociation avec un périphérique virtio
réel de `q35`.

## Exigences pour Basalte

QB-5, QB-10, QB-12 ; QB-7 (IOMMU) pour tenir la promesse de confinement.
