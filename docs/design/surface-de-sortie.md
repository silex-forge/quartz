# Surface de sortie — exigence partagée entre Quartz et Jaspe

Statut : **proposition** de Quartz du 2026-12-12, à relire par Jaspe et par
le contrôleur. Elle dit ce qu'un pilote d'affichage de Quartz offre au
compositeur, et ce qu'il attend de lui. Elle vaut pour les deux pilotes :
le tampon d'écran du chargeur (`quartz-fb`, jalon Q.2) et virtio-gpu 2D
(`quartz-virtio-gpu`, jalon Q.8). Le compositeur ne sait pas lequel le
sert.

## 1. Ce qui a été lu chez Jaspe

Jaspe 0.44.0, révision `f4edf1e`, en lecture seule.

| Fait relevé | Où |
|---|---|
| Pixels opaques `0xFFRRGGBB`, un mot de 32 bits par pixel, aucun canal alpha gardé | `docs/architecture.md` §3, `jaspe-raster` |
| Surfaces sans remplissage : pas = largeur × 4 octets | `jaspe-raster::Surface`, `architecture.md` §7 |
| Dimensions au plus 16 384 | `jaspe-raster::Canvas::MAX_DIM` |
| Dégâts : au plus 16 rectangles `[x0, x1) × [y0, y1)` en `i32`, fusionnés au-delà | `jaspe-geom::Region`, `Rect` |
| « Le compositeur compose directement dans le tampon de balayage », puis `present(&Region)` | `architecture.md` §3.4, trait `Renderer` |
| « Curseur matériel : déplacer le pointeur ne compose rien (zéro `present`) » | `docs/plans.md`, jalon 6.2 |
| `jaspe-boot` recopie son tampon arrière au format du GOP (`Bgrx`, `Rgbx`), pas en pixels | `jaspe-boot::BootMenu::render`, `GopFormat` |
| Rendu sur processeur opaque et sans animation | décision du 2026-12-11 |

`jaspe-boot` tourne dans le chargeur, avant le noyau : il écrit lui-même
dans le tampon du GOP et ne passe pas par Quartz. Ce qui suit concerne le
compositeur.

## 2. L'interface

Un pilote d'affichage sert **un** client, le compositeur, sur un
`Endpoint`. Les messages sont décodés par copie ; tout champ est hostile.

| Opération | Demande | Réponse |
|---|---|---|
| `info` | — | largeur, hauteur (pixels), poignée de l'**image de balayage** |
| `present` | au plus 16 rectangles `(x0, y0, x1, y1)` en `i32` | fait, ou échec du pilote |
| `cursor_set` | largeur, hauteur (1 à 64), point actif, pixels `0xAARRGGBB` prémultipliés | fait, ou forme refusée |
| `cursor_move` | `x`, `y` en `i32` | fait |
| `cursor_hide`, `cursor_show` | — | fait |

**L'image de balayage** est une mémoire de `largeur × hauteur × 4` octets,
pas = largeur × 4, pixels `0xFFRRGGBB` petit-boutistes : exactement une
surface de Jaspe. Le compositeur y compose ; le pilote la lit.

- **SJ-1 — le pilote alloue l'image de balayage** et en cède au compositeur
  une poignée en écriture. Raison : pour virtio-gpu, cette mémoire est
  celle que le périphérique lit (DMA) ; elle doit venir de l'arène DMA du
  pilote, et le compositeur ne doit jamais en obtenir l'adresse physique.
  Pour le tampon d'écran, c'est une mémoire ordinaire. Dans les deux cas le
  compositeur fait la même chose : projeter, composer, `present`.
- **SJ-2 — `present` ne rend la main qu'une fois les pixels à l'écran**
  (tampon d'écran : copiés ; virtio-gpu : transférés et vidés, réponse du
  périphérique vérifiée). Le compositeur n'écrit pas dans un rectangle
  qu'il vient de présenter avant la réponse ; s'il le fait, il n'abîme que
  sa propre image.
- **SJ-3 — les rectangles sont rognés à l'écran par le pilote** ; vides,
  inversés ou dehors, ils sont ignorés ; au-delà de 16, fusionnés. Aucun
  n'est une erreur : un compositeur fautif ne peut ni faire écrire hors de
  l'écran ni faire échouer le pilote.
- **SJ-4 — le curseur appartient au pilote.** Le déplacer ne demande aucun
  `present` et ne relit de l'image que ce qui est sous sa nouvelle place.
  Sur le tampon d'écran il est logiciel (fond sauvegardé puis rendu) ; sur
  virtio-gpu il passera par la file du curseur du périphérique. La
  position est ramenée dans l'écran ; la forme est bornée à 64 × 64.
- **SJ-5 — le pilote ne décide rien d'après les pixels.** Il les recopie.
  Le format de l'écran (BGRX, RGBX, masques) est son affaire : le
  compositeur n'en sait rien.
- **SJ-6 — aucun effet.** Pas de transparence hors du curseur, pas
  d'animation, pas de synchronisation verticale : le tampon du GOP n'en
  offre pas. Une déchirure est possible pendant une présentation ; le
  pilote copie de haut en bas.
- **SJ-7 — un seul mode.** La résolution est celle que le chargeur a
  posée ; aucun changement de mode à chaud avec le tampon d'écran.

## 3. Ce que Quartz attend de Jaspe

| N° | Exigence | État chez Jaspe |
|---|---|---|
| **QJ-1** | Le compositeur compose dans l'image de balayage **reçue du pilote** (SJ-1), pas dans une mémoire à lui | à décider : `architecture.md` dit « tampon de balayage » sans dire qui l'alloue |
| **QJ-2** | `present` porte au plus 16 rectangles, en pixels physiques, demi-ouverts | conforme (`Region::MAX_RECTS`) |
| **QJ-3** | Le compositeur ne dessine pas le pointeur : il donne sa forme (au plus 64 × 64, prémultipliée) et sa position au pilote | conforme à l'intention (« curseur matériel ») ; taille et format à confirmer |
| **QJ-4** | Le compositeur attend la réponse d'un `present` avant le suivant (un seul en vol) | à confirmer ; cohérent avec « un seul `commit` retenu par fenêtre et par trame » |
| **QJ-5** | Le compositeur supporte la mort du pilote : `Endpoint` fermé, nouvelle `info`, image de balayage nouvelle, tout l'écran à représenter | à écrire (même forme que l'époque du protocole des fenêtres) |
| **QJ-6** | Pixels écrits avec l'octet de poids fort quelconque : le pilote l'ignore | conforme (surfaces opaques) |

## 4. Ce que `quartz-fb` prouve déjà, sur l'hôte

Géométrie hostile refusée si un accès pouvait sortir de la mémoire ;
aucune écriture hors de la partie visible d'une ligne ; aucune lecture hors
de l'image ; après toute suite de demandes, l'écran montre exactement le
dernier fond présenté de chaque pixel et le curseur par-dessus (modèle de
référence, campagne de fuzzing). Ce qui n'est pas prouvé : le temps d'une
présentation plein écran (cible : moins de 4 ms en 1280 × 800), qui ne se
mesure que sur la machine.

## 5. Ce que cela demande à Basalte

Voir [les exigences pour Basalte](exigences-basalte.md) : QB-3 (géométrie)
et QB-4 (cession de l'écran), offertes à `init` depuis Basalte 0.6.24 ;
QB-13 (masques de pixels). SJ-1 s'appuie sur ce que le noyau offre déjà :
une part de l'arène DMA dérivée sans le droit `DMA` est refusée à
`memory_physical`.
