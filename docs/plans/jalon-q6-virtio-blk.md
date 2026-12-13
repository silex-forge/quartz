# Jalon Q.6 — virtio-blk

Correspond aux jalons 2.3 et 2.4 de Silex.

État : **logique faite sur l'hôte (0.7.0)** ; le processus pilote, le
protocole de bloc et les mesures attendent Basalte (QB-5 à QB-8, QB-11).

## Livré

Logique du périphérique de bloc (requêtes, `flush`, capacité, statut de
chaque requête vérifié) ; processus pilote ; protocole de bloc à anneaux
partagés et lots dès sa première version ; mode « pilote seul » pour mesurer
le coût des traversées.

## Preuve

Lectures au hasard et écritures relues, image vérifiée sur l'hôte ;
périphérique qui ment ; relance sans perte d'écriture engagée. Seuils
K-A1 (surcoût ≤ 10 µs et ≤ 25 % sur une lecture de 4 Kio) et K-A2
(≥ 90 % du débit du pilote seul, et plus de 200 Mo/s).

## Exigences pour Basalte

QB-6, QB-7, QB-8, QB-11.
