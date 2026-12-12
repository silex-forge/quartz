# Journal des versions de Quartz

Format : `## X.Y.Z — AAAA-MM-JJ · « titre »`, la version la plus récente en
tête. Chaque commit est une version.

## 0.2.0 — 2026-12-12 · « Ce que dit une fonction »

- `quartz-pci` : analyse de l'espace de configuration d'une fonction PCI,
  derrière le trait `ConfigAccess` (lire et écrire un registre de 32 bits).
- En-tête : identité, classe, commande et statut, fonction multiple, point
  final (sous-système) ou pont PCI-PCI (bus) ; fonction absente reconnue en
  une lecture ; type d'en-tête inconnu refusé.
- BAR : ports, mémoire de 32 et de 64 bits, taille mesurée par l'écriture de
  uns, décodage coupé pendant la mesure, commande et BAR rendus à leur
  valeur même en cas de refus, aucune écriture dans le statut. Refusés :
  type réservé, bits inscriptibles troués, BAR de 64 bits dans le dernier
  emplacement, adresse non alignée sur la taille, fin qui déborde.
- Capacités : chaîne suivie avec au plus 48 entrées, pointeur vers l'en-tête
  et boucle refusés.
- MSI (nombre de vecteurs, 64 bits, masquage) et MSI-X : table et bits en
  attente dans un BAR mémoire accepté, sans dépassement ni recouvrement.
- ECAM : adresse de la page d'une fonction, plage à projeter, plage
  incohérente refusée.
- Fuzzing : contenus quelconques, fonctions plausibles abîmées, réponses
  qui changent à chaque lecture ; au plus 71 lectures par analyse, fonction
  laissée telle qu'elle était, invariants de tout ce qui est accepté.
- Limites connues : ni capacités étendues, ni parcours des bus, ni fenêtres
  des ponts ; rien n'a lu un vrai espace de configuration, même sous QEMU.

## 0.1.0 — 2026-12-12 · « Premier éclat »

- Dépôt créé : licences MIT et Apache-2.0, porte de qualité `check.sh`
  (version identique partout, liens des documents, format, clippy
  `-D warnings`, tests, documentation, construction pour
  `x86_64-unknown-none`, aucune dépendance tierce, aucun code C, rien de
  personnel, fuzzing court, Miri), intégration continue qui joue les mêmes
  étapes.
- Conception : logique pure par pilote derrière un trait d'entrées-sorties
  étroit, un processus par pilote, droits de chacun, jalons Q.1 à Q.8 vers
  le bureau ; plans par jalon ; exigences pour Basalte (QB-1 à QB-12).
- `quartz-ps2`, clavier : décodeur du jeu de codes 2 (86 codes simples,
  19 codes étendus, Maj fictifs d'Impr. écran, suite de huit octets de
  Pause), répétition, modificateurs de chaque côté, verrous et octet des
  voyants, réponses du clavier ; un débordement ou une suite de Pause rompue
  après son appui relâchent tout (`Output::Lost`). Les touches portent leur
  usage USB HID.
- `quartz-ps2`, souris : paquets de 3 octets, de 4 avec molette, de 4 avec
  molette sur quatre bits et cinq boutons ; mouvement sur neuf bits signés,
  débordement signalé et mouvement annulé, premier octet sans bit de
  synchronisation sauté.
- `quartz-essai` : générateur xorshift64* et campagnes de fuzzing maison,
  graine fautive imprimée et rejouable.
- Limites connues : rien ne tourne sur Basalte ; un octet perdu au milieu
  d'une suite ne se voit pas toujours sans l'horloge du pilote (`reset`
  après un silence) ; les touches multimédias ne sont pas traduites.
