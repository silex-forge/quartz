# Jalon Q.3 — contrôleur i8042, clavier et souris PS/2

État : **logique du contrôleur faite sur l'hôte (0.9.0)** (`quartz_ps2::controller`) ;
le processus pilote suit.

## Livré

1. `quartz-ps2`, logique pure du contrôleur derrière le trait `Port` :
   vidage du tampon, autotest, désactivation de la traduction vers le jeu 1,
   détection du second port, remise à zéro et identification des
   périphériques, passage de la souris en mode molette (suite des fréquences
   200, 100, 80), envoi d'une commande avec accusé, renvoi borné, délai
   borné. Chaque attente a un nombre d'essais fixe.
2. Processus pilote : réalise `Port` avec l'objet de ports, attend les deux
   interruptions, donne les octets aux décodeurs de Q.1, appelle `reset`
   après un silence au milieu d'une suite, publie les événements.

## Preuve

Hôte : contrôleur simulé (honnête, muet, bavard, menteur) ; aucune boucle
sans borne ; fuzzing des réponses. QEMU : frappe et clic injectés par le
moniteur.

## Exigences pour Basalte

QB-1 (ports `0x60` et `0x64`), QB-2 (IRQ 1 et 12), QB-10 (attente courte).
Tant qu'elles manquent, le jalon s'arrête à l'hôte.
