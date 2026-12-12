# Journal des versions de Quartz

Format : `## X.Y.Z — AAAA-MM-JJ · « titre »`, la version la plus récente en
tête. Chaque commit est une version.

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
