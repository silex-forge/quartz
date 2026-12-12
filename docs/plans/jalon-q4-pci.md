# Jalon Q.4 — PCI/ECAM : énumération

Correspond au jalon 2.1 de Silex (bus PCI).

## Livré

1. `quartz-pci` : parcours borné des bus de l'ECAM (ponts, fonctions
   multiples, boucle de ponts refusée), table des fonctions de taille fixe.
2. `devmgr` : lit le MCFG, parcourt, associe un pilote à chaque fonction
   d'après un manifeste, dérive pour lui ses BAR et ses interruptions,
   le lance et le surveille.

## Preuve

Hôte : espaces de configuration simulés, dont des topologies hostiles
(pont qui se désigne lui-même, bus hors de la plage du MCFG). QEMU : la
liste exacte des fonctions de `q35`. Mesure : énumération en moins de 5 ms.

## Exigences pour Basalte

QB-5, QB-9, QB-12.
