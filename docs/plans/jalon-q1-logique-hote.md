# Jalon Q.1 — logique pure sur l'hôte

But : la logique des trois briques dont tout dépend, prouvée sur l'hôte
avant qu'un seul processus pilote existe.

| Tâche | Crate | Contenu | Version |
|---|---|---|---|
| 1 | `quartz-ps2` | jeu de codes 2 (touches étendues, Pause, répétition, modificateurs, verrous), souris 3 et 4 octets avec molette, resynchronisation | 0.1.0 |
| 2 | `quartz-pci` | espace de configuration : en-têtes, BAR et leur taille, capacités, MSI, MSI-X ; adresse ECAM d'une fonction ; tout borné | 0.2.0 |
| 3 | `quartz-virtio` | file partagée (descripteurs, chaînes, index, événements) et périphérique simulé qui joue l'adversaire | 0.3.0 |

## Preuve

Tests unitaires ; propriétés sous fuzzing maison (flux, espaces de
configuration et périphériques quelconques : pas de panique, bornes tenues,
état cohérent avec les sorties) ; Miri ; construction pour
`x86_64-unknown-none` ; lints qui refusent panique, indexation non vérifiée
et arithmétique qui déborde.

## Ce que ce jalon ne prouve pas

Rien sur le matériel ni sous QEMU. Le fuzzing est aléatoire, non guidé par
la couverture. Aucune campagne de mutations n'est dans la porte : 35
mutants écrits à la main ont été joués une fois, hors du dépôt, à la
version 0.3.0 : 33 tués, 2 survivants. L'un était un contrôle redondant,
retiré ; l'autre, pris à tort pour redondant, a reçu le test qui lui
manquait.

## Exigences pour Basalte

Aucune : tout tourne sur l'hôte.
