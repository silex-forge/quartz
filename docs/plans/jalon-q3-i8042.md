# Jalon Q.3 — contrôleur i8042, clavier et souris PS/2

État : **service en marche sous QEMU (0.10.0), client servi par messages
(0.11.0)** : `quartz_ps2::controller` et `quartz_ps2::driver` sur l'hôte,
`quartz-ps2d` sur Basalte, qui sert un abonné par le protocole de
[`quartz-wire`](../design/protocoles.md) ; scénario
`scripts/essai-pilotes.py` vert (événements reçus par un autre processus,
pilote tué puis relancé et client réabonné), rouge sous dix mutations du
service (`scripts/mutants-services.py`). Restent : le compositeur comme
client, un contrôleur réel, les voyants, et la clôture (mutants du
contrôleur, Miri, fuzzing long).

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
