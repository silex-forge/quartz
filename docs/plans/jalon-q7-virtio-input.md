# Jalon Q.7 — virtio-input

Correspond au jalon 2.7 de Silex.

État : **logique faite sur l'hôte (0.8.0)** ; le processus pilote, le
protocole d'entrée, la lecture de la configuration par sélecteur et la
mesure attendent Basalte.

## Livré

Logique des événements d'entrée (touches rendues en usages USB HID, comme
`quartz-ps2` ; pointeur absolu et relatif), débordement signalé et touches
relâchées, processus pilote, protocole d'entrée.

## Preuve

Frappe et clic injectés sous QEMU ; file d'événements qui déborde. Seuil
K-A4 : de l'interruption à la notification du client, moins de 50 µs au
99ᵉ centile.

## Exigences pour Basalte

QB-7, QB-11.
