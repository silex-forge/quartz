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

## État (0.30.0)

Livré : `quartz-virtio-gpu` (logique sur l'hôte, 22 essais dont trois
campagnes, mutants), `quartz_wire::gpu` (protocole, 14 essais),
`quartz-gpud` (processus) et le témoin comme client. Prouvé sous QEMU, avec
et sans KVM : à côté de la carte VGA, capture de la carte virtio-gpu
identique au pixel à celle du GOP et à l'image attendue ; tout l'écran
transféré une fois, puis les seuls 2 048 pixels d'un bloc abîmé
(`essai-pilotes.py … gpu-2d`). Sans carte, pilote en vie (`gpu-absente`).
En 0.31.0 : curseur matériel déplacé par la souris, hors de l'image
(`gpu-curseur`) ; définition changée sans redémarrer, de 1360 × 768 à
2560 × 1600, recomposée à l'échelle 2 (`gpu-taille`). En 0.32.0 : pilote
tué pendant une présentation, client repassé sur l'écran du micrologiciel,
pilote relancé, image reprise (`gpu-mort`).

Pas encore : les cibles de temps (premier scanout, présentation plein
écran) ne sont pas mesurées ; une carte qui ment ne fait que finir le
pilote, relancé par `init` (scénario `gpu-mort`, 0.32.0) ; le compositeur
de Jaspe n'est pas encore client.

## Exigences pour Basalte

QB-6, QB-7. Pages épinglées (`memory_pin`, `memory_pin_page`) depuis
Basalte 0.22.0 : l'image de balayage est une mémoire anonyme du pilote,
confiée au compositeur par une seule poignée. Manque : attacher ces pages
à la fonction dans l'IOMMU (`memory_attach` exige la page de configuration,
que seul le gestionnaire tient, et un épinglage ne se transfère pas).
