# Quartz

Les **pilotes en espace utilisateur** de [Silex](https://github.com/silex-forge),
un système d'exploitation écrit en Rust autour du micro-noyau à capacités
Basalte (x86_64, UEFI). Chaque pilote vit **hors du noyau**, dans son propre
processus confiné, avec les seuls droits de son périphérique.

**État : 0.51.1 — la reprise de l'écran Intel se joue en entier à blanc, sur une vraie carte qui n'est que lue (construction d'essai, jouée sous QEMU sur une carte feinte), pour préparer la première image réelle ; 0.50.0 — un prêt abandonné de l'écran Intel (construction d'essai) se redemande encore, et ses images sont effacées dès que le noyau les reprend ; prendre, couper la maîtrise du bus et épingler sont bornés par fenêtre de dix secondes, comme les réclamations ; 0.49.1 — les scénarios de l'écran Intel lisent la trace de QEMU dans ses deux formes ; 0.49.0 — une fonction PCI ne se réclame que seize fois par droit et par fenêtre de dix secondes ouverte à la première réclamation (deux droits qui la nomment : deux fois seize ; quatre droits au plus comptés en même temps, un cinquième est refusé), la reprise des images de l'écran Intel (construction d'essai) est attendue deux secondes par essai, dix essais au plus, et la CI joue les scénarios de cet écran ; 0.48.0 — toute construction d'essai se reconnaît à sa marque, bibliothèques comprises, et le prêt de l'écran Intel (construction d'essai) ne fait plus attendre les autres pilotes ; 0.47.0 — la reprise des images à un pilote vivant et leur effacement sont joués sous QEMU, par le vrai noyau, sur la mémoire d'une carte ordinaire ; 0.46.0 — à la fin d'un prêt de l'écran Intel, les deux images sont reprises au pilote par le noyau puis effacées, avant que la table d'adresses ne soit rendue (construction d'essai, sur carte simulée) ; 0.45.0 — les images du bureau basculées sur une carte Intel intégrée, en construction d'essai seulement et vérifiées sur carte simulée seulement : le gestionnaire tient la table d'adresses et commence à rendre l'écran si le pilote se tait deux secondes ; toute écriture reste fermée ; 0.44.0 — une carte allumée ne prête plus que quinze pages de registres ; 0.43.0 — examen en lecture seule des cartes d'affichage Intel intégrées (8086:7d55, 8086:7d51) : dit au journal (privé, à ne pas publier brut) ce qu'une reprise de l'écran ferait ; le pilote n'écrit ni dans les registres, ni dans la table, ni dans la configuration de la carte ; jamais essayé sur une vraie carte, dans aucun manifeste livré ; 0.42.0 — un blob du moteur de rendu peut se confier au bureau, une séance tient 192 Mio pour qu'une surface plein écran en 3840 × 2160 y soit partagée, et la première image est préparée d'avance ; 0.41.1 — sur Basalte 0.39.0, dont les échéances fines suppriment des attentes de 10 ms autour de la carte graphique ; 0.41.0 — les blobs confiés au moteur de rendu lui sont repris par le noyau (Basalte 0.38.1) et leur place dans la fenêtre de la carte ressert ; 0.40.0 — accélération graphique sous QEMU : `quartz-gpud` ouvre à un seul moteur de rendu, nommé par le manifeste, un contexte Venus de virtio-gpu, et montre l'image qu'il offre ; l'image livrée de Silex ne nomme aucun moteur, le chemin 2D y est inchangé ; 0.39.2 — journal et sorties `Debug` sans nom de réseau, adresse entière ni numéro de série (constat sur matériel réel) ; 0.39.1 — mutants de la CI en cinq tranches parallèles, code des pilotes inchangé depuis la 0.39.0 (non étiquetée) ; pilote AX211, jalon J3 : après ALIVE, PNVM (la partie du SKU de la carte, lue dans l'entrée `iwl_pnvm` de l'image, posée en mémoire DMA comme Linux ; sans elle, arrêt propre à J2), commandes d'initialisation par la file de commandes, fin de l'initialisation, NVM et adresse MAC (adresse dans un type opaque, trois derniers octets jamais écrits au journal), sur la carte simulée, et **initialisé sur la vraie carte** (banc VFIO du 24/12 : PNVM donné, NVM et adresse lues, poignée de main acquittée, carte rendue ; aucune émission radio ni balayage) ; un arrêt se dit avec ses valeurs (faute et tables d'erreur du micrologiciel, ou descripteur, ou en-tête de trame) ; poignée de main de Linux avant d'arrêter un micrologiciel qui tourne ; la part DMA n'est rendue qu'après un arrêt confirmé de la carte (sinon maîtrise du bus coupée par le gestionnaire, ou part gardée) ; tables d'erreur lues seulement où le fichier les dit ; diagnostic filtré contre l'adresse de la carte, après un J3 réussi aussi ; fichier PNVM analysé comme hostile, borné avant toute copie ; un manque de mémoire (quota trop court) est dit avec la raison du noyau, et jamais pris pour un micrologiciel ou une part DMA absents ; 0.38.3 — premier micrologiciel chargé par un pilote Silex sur matériel réel (AX211 jusqu'à ALIVE, banc VFIO du 2026-12-23), dit et borné ; 0.38.2 — pilote AX211 corrigé après le premier banc sur la vraie carte : part DMA annoncée de la taille demandée (la 0.38.0 en projetait 4 pages, celles des registres ; scénario `wifi-intel-leurre` qui le voit sous QEMU), ligne finale de J2 fidèle à ALIVE, service arrêté sans carte ; J1 réussi sur la vraie carte ; 0.38.1 — Miri redécoupé à 55 % du plafond de la CI au pire de deux runs ; 0.38.0 — pilote Wi-Fi Intel AX211, jalon J2 : micrologiciel chargé jusqu'à ALIVE (fichier `.ucode` vérifié comme une donnée hostile, contexte de démarrage v2 en mémoire DMA, 469 pages pour `iwlwifi-ma-b0-gf-a0-89.ucode`, carte simulée sur l'hôte ; rien encore sur la vraie carte) ; 0.37.1 : Miri en huit tranches, avertissement à 80 % du plafond ; 0.37.0 : jalon J1, identification (`quartz-iwlwifi`, `quartz-iwld`, droit par puce `8086:7e40`, Linux v7.4 épinglé), et partie 802.11 commune aux pilotes Wi-Fi sortie de `quartz-rtw89` (`quartz-80211`) ; 0.36.0 : virtio-gpu sur interruption MSI-X, double tampon sans déchirure, image de balayage attachée à l'IOMMU par le gestionnaire ; pilote réseau mort et relancé sous QEMU ; dépendances git déclarées et vérifiées ; 0.35.2 : preuves renforcées après une relecture indépendante (table des puces comparée à une lecture de référence, droit Wi-Fi exact, domaines IOMMU comptés, échéances mesurées et dites une fois) ; tranches de Miri à deux plafonds (0.35.1) ; depuis la 0.35.0, sur Basalte 0.33.0, le pilote Wi-Fi ne peut plus réclamer que sa puce (droit par puce, table `chip_rights` lue par le gestionnaire de périphériques), chaque appel d'un service à un autre est à échéance (un gestionnaire ou un pilote muet ou tué est dit au journal, sans attente sans fin), et le pilote xHCI arrête et remet à zéro ses contrôleurs avant de mourir ; le pilote Wi-Fi ne lit que l'entrée de son micrologiciel dans l'image de démarrage (`boot-entry:`) ; le service PS/2 et le service xHCI (claviers et souris USB du protocole de démarrage, sur les ports racine) servent un autre processus par messages, sur Basalte, sous QEMU, et lui disent ce qu'ils ont trouvé (clavier, pointeur, ou rien) ; un service d'inventaire, qui ne tient aucune capacité matérielle et interroge le gestionnaire de périphériques, liste le processeur, la mémoire, les tables ACPI et les fonctions PCI, et le pilote xHCI les périphériques USB branchés ; le pilote de l'écran confie le tampon à son client ; sous un noyau livré, les pilotes écrivent leurs lignes par leur journal de service ; un gestionnaire de périphériques tient seul les racines du matériel et confie à chaque pilote, pour les seules fonctions de sa classe PCI exacte, les registres, l'interruption et la part d'arène DMA de son contrôleur, rien d'autre : le pilote filaire et le pilote Wi-Fi n'obtiennent rien l'un de l'autre. Un pilote NVMe sert un disque par le protocole des blocs, sous QEMU seulement, et un relais de lecture seule le sert aux clients ordinaires ; écrire n'est possible que par un second relais, borné à la partition d'essai de Silex qu'il trouve lui-même dans la table GPT (type et identifiant unique), et seulement si le pilote est construit avec `ecriture` (le pilote construit par défaut ne sait pas écrire) ; rien n'a tourné sur un disque réel. Un pilote virtio-net sert une carte réseau de QEMU à un seul client par le protocole des trames ; Un pilote Wi-Fi porté de `rtw89` (Linux) trouve une carte RTL8851BE réelle prêtée à QEMU par VFIO, l'allume, en lit l'efuse (adresse MAC, identique à celle que Linux lit), y démarre le micrologiciel de Realtek (lu à l'exécution dans l'image de démarrage, jamais dans le dépôt), ouvre la radio, puis sert la carte à un client par le protocole des trames : balayage actif des 38 canaux (dans Silex entier, les points d'accès que Linux voit au même moment, aux mêmes BSSID, sauf le plus faible), association, WPA2 et clés CCMP posées dans la carte (dans Silex entier, carte réelle prêtée à QEMU : bail DHCP, nom résolu, TCP et HTTP vers Internet), trames Ethernet converties en 802.11 ; l'image d'essai la laisse éteinte au bout de 40 s, et le pilote livré l'éteint quand on le lui demande avant l'arrêt de la machine. Un pilote virtio-gpu 2D montre l'image que compose un seul client (le compositeur ; dans les scénarios, le témoin) par le protocole de la carte graphique : image de balayage épinglée, seules les zones abîmées transférées, curseur matériel (forme vue hors de l'image, déplacé par la souris) ; la définition change sans redémarrer (1360 × 768 puis 2560 × 1600, recomposé à l'échelle 2) ; le pilote tué, le compositeur repasse sur l'écran du micrologiciel, puis reprend la carte du pilote relancé ; sous QEMU seulement, capture identique au pixel à celle du GOP. Sur un portable réel (essai de l'assemblage, 0.16.0), le pilote xHCI a reçu deux contrôleurs et une souris USB a servi de pointeur ; clavier USB, débranchement et relance n'y sont pas essayés.** Le
service de l'écran est écrit mais attend un droit que Basalte ne donne pas
encore. Les autres jalons (Q.1, Q.2, Q.5 à Q.7) sont de la logique testée
sur l'hôte, sans processus encore.

## À lire avant tout : ce qui existe, ce qui n'existe pas

**Sur matériel réel** (seul cas à ce jour) : le 2026-12-23 à 21:41, avec
les images de la 0.38.2, `quartz-iwld` a identifié une vraie AX211 (J1),
puis y a chargé le micrologiciel `iwlwifi-ma-b0-gf-a0-89` jusqu'à ALIVE
(J2). La version qu'ALIVE annonce, `89.2792367026` (`0xa67023b2`), est
l'étiquette de construction du fichier. La carte a ensuite été rendue et
reprise par l'hôte. C'est le premier micrologiciel chargé sur du matériel
réel par un pilote Silex. La carte était prêtée par VFIO à Silex sous QEMU
(banc à chien de garde de la seconde machine), donc l'IOMMU était celle de
l'hôte. Rien n'est prouvé au-delà d'ALIVE (aucune commande ni radio), ni
sur Silex nu. « image loader not seen » n'est pas un échec : le bit de fin
du chargeur d'image n'a pas été vu dans les 100 ms où le pilote le scrute,
comme Linux, qui ne le traite pas non plus en échec. Le banc de J3
(2026-12-24, images de la 0.39.0 avant son amendement) l'explique : ALIVE
n'a été vu que dans `CSR_INT` (« via INT ») ; la carte est en mode INT et
ne lève aucune cause MSI-X. Ce même banc a vu J1 et J2 réussir, la
notification du PNVM et la réponse à `INIT_EXTENDED_CFG_CMD` arriver,
puis l'initialisation s'arrêter après `NVM_ACCESS_COMPLETE` (« the card
answered out of bounds », libellé qui couvrait aussi une faute du
micrologiciel). Le banc suivant (03:30, images de `70f7476`) a confirmé la
cause par les tables d'erreur du micrologiciel : « PNVM data is missing »
(UMAC 0x2010070D). La 0.39.0 amendée charge donc le PNVM, et le troisième
banc (04:13) a vu J3 réussir : PNVM donné, `INIT_COMPLETE`, NVM, bandes
2,4 et 5 GHz (11n, 11ac, 11ax), adresse lue (écrite masquée), poignée de
main acquittée, carte rendue, réseau de l'hôte revenu en 5 s. Cela prouve
la séquence d'initialisation de Linux sur la vraie carte ; cela ne prouve
rien de la radio : aucune émission, aucun balayage, aucune association.
La relecture qui a suivi a retouché des messages et un repli du pilote
(SKU filtré, raison du refus du PNVM gardée, PNVM écarté plutôt que le
micrologiciel) : le banc est à rejouer sur ce commit. Détail dans
`docs/audit/2026-12-22-gestionnaire.md`.

Ce qui existe, testé sur l'hôte (tests, campagnes de fuzzing maison,
mutants, Miri) :

| Crate | Contenu |
|---|---|
| `quartz-ps2` | Décodeur du clavier PS/2 en jeu de codes 2 (touches étendues, Pause, Impr. écran, répétition, modificateurs, verrous, réponses du clavier) et des paquets de la souris (3 octets, 4 octets avec molette, 5 boutons), durci contre un flux hostile ; tables confirmées, entrée par entrée, par une capture de l'i8042 de QEMU (107 touches et combinaisons) |
| `quartz-pci` | Analyse de l'espace de configuration d'une fonction PCI : en-tête (point final, pont), BAR et leur taille (ports, mémoire 32 et 64 bits), chaîne des capacités, MSI, MSI-X vérifiée contre les BAR, adresses ECAM ; tout est borné, une fonction qui ment est refusée |
| `quartz-virtio` | File virtio partagée (split virtqueue), côté pilote : descripteurs, chaînes, index, événements (`EVENT_IDX`), sans aucune allocation ; liste libre et chaînes tenues en privé ; au premier mensonge du périphérique (index, identifiant, longueur) la file est cassée et refuse tout ; négociation des fonctionnalités : `VERSION_1` exigée, descripteurs indirects et file compacte jamais acceptés ; transport sur PCI (interface moderne) : structures du périphérique trouvées et vérifiées dans les BAR, initialisation dans l'ordre de la norme, remise à zéro bornée, files posées et relues, vecteurs MSI-X, génération de la configuration |
| `quartz-fb` | Tampon d'écran : géométrie reçue traitée comme hostile (dimensions, pas, taille, formats BGRX, RGBX et masques), zones abîmées rognées à l'écran et bornées à 16 rectangles, présentation de l'image du compositeur sans jamais sortir de la partie visible, curseur logiciel avec sauvegarde du fond ; aucune allocation |
| `quartz-virtio-blk` | Disque virtio : configuration vérifiée (capacité, taille de bloc), requêtes de lecture, d'écriture et de vidage refusées ici si elles sortent de la capacité, regroupées (une seule notification par lot), résultat accepté seulement avec la longueur exacte et un octet d'état connu, effacé avant la soumission ; disque cassé au premier mensonge ; aucune allocation |
| `quartz-virtio-input` | Entrée virtio : file des événements (tampons de 8 octets offerts, repris avec la longueur exacte, rendus), décodage des codes de Linux en touches (usages USB HID, les mêmes que `quartz-ps2`), boutons, mouvements relatifs cumulés par paquet, position absolue ramenée à 0..65 535 ; débordement annoncé = tout est relâché ; aucune allocation |
| `quartz-virtio-gpu` | Carte graphique virtio, en 2D : commandes (ressource, pages, sortie, transfert, affichage, curseur) encodées à la place que disent les en-têtes de Linux, réponses vérifiées contre ce que chaque commande attend (type, longueur, barrière), refus de la carte rendus sans casser la file ; file de contrôle à plusieurs commandes en vol (une case par commande, la liste des pages dans une zone à part) et file du curseur ; définitions offertes et EDID lus comme hostiles ; image de balayage au format de Jaspe (`0xFFRRGGBB`, ressource B8G8R8X8) dont seules les zones abîmées sont copiées puis affichées (seize au plus, rognées par `quartz-fb`) ; pages éparses regroupées en suites ; aucune allocation ; double tampon (`flip`, 0.36.0) : deux ressources sur les mêmes pages, copies dans la cachée seule, bascule et affichage, aucune copie dans la ressource montrée, état défait après un lot perdu ; accélération (`accel`, `stage`, 0.40.0) : capsets, contextes, blobs de la mémoire de l'hôte, soumissions ; image d'un moteur de rendu copiée par la carte dans celle du pilote, image neutre quand elle finit |
| `quartz-virtio-net` | Réseau virtio : configuration (adresse, état du lien), file de réception (tampons de 1 536 octets offerts, longueur annoncée vérifiée, trame copiée une fois, tampon rendu ; trame trop courte perdue et comptée), file d'émission (trame copiée derrière un en-tête nul dans une case libre, file pleine dite) ; longueur impossible = file cassée ; aucune allocation |
| `quartz-hid` | Vocabulaire commun des pilotes d'entrée : `Key` (usage USB HID) et `Transition` |
| `quartz-wire` | Protocoles de messages entre un pilote et son client, des deux côtés et sans appel au noyau : blocs (disque lu et écrit par blocs dans une fenêtre de mémoire du client ; un serveur en lecture seule refuse d'écrire avant tout autre examen : c'est celui du relais ; servi depuis 0.19.0), trames (carte Ethernet confiée à un seul client, une trame par appel dans une fenêtre d'une page ; servi depuis 0.21.0), entrées (abonné unique, file bornée à 256 événements, « perdu » au débordement, client qui se réabonne seul) écran (tampon confié à un seul détenteur, mode vérifié contre la mémoire reçue) et carte graphique (image de balayage confiée au seul compositeur, zones abîmées trois par message, curseur, génération qui change avec la définition ou au redémarrage du pilote ; depuis 0.30.0) ; chaque côté tient l'autre pour hostile ; aucune allocation. Aussi `delay` (0.37.0) : l'attente des pilotes, active jusqu'à 0,5 ms et endormie au-delà, refusée au-delà d'une minute, sans jamais dépasser les 2 ms d'attente active que Basalte accepte, qui rend la durée réellement attendue |
| `quartz-rtw89` | Puce Wi-Fi Realtek RTL8851B, **portée du pilote `rtw89` de Linux, sous BSD-3-Clause** ([LICENSE](crates/quartz-rtw89/LICENSE)), derrière un trait `Host` (registres, attente) : version de la puce, bus série du quartz, état d'alimentation, allumage et extinction de la MAC (`rtw8851b_pwr_on_func`, `rtw8851b_pwr_off_func`), lecture de l'efuse et décodage de sa carte logique (adresse MAC, type RFE) ; analyse du fichier du micrologiciel (entrée choisie selon la version de la puce, en-tête, sections ; tenu pour hostile, fuzzé) ; files de la MAC, réglages PCIe et anneaux DMA (`pci`, mémoire sous 4 Gio), anneau des commandes CH12 et téléchargement du micrologiciel (`fwdl`, trait `Dma` en plus de `Host`) ; fin de l'initialisation de la MAC (`mac_init`), tables BB et RF tirées du fichier du micrologiciel, canal, calibrations RF de l'initialisation (`rfk`), réglage du quartz, diversité d'antenne (`phy`, `channel`, `radio`) ; port 0 et station sans lien (`port`, `station`), file de réception, messages du micrologiciel (`rx`), balayage délégué au micrologiciel (`scan` ; la lecture des balises est dans `quartz-80211` depuis la 0.37.0) ; toute attente bornée ; essayé contre une puce simulée. Pour une puce que `SYS_CFG1` dit de première découpe, la vraie version est relue dans l'efuse (octet 0x5EA), comme Linux |
| `quartz-80211` | Logique 802.11 d'une station, **commune aux pilotes Wi-Fi**, sortie de `quartz-rtw89` à la 0.37.0 (BSD-3-Clause, [LICENSE](crates/quartz-80211/LICENSE), copyright de Realtek gardé sur les parties portées) : trames de connexion (authentification ouverte, association avec RSN et WMM ; capacités HT données par le pilote, propres à sa puce, élément 45 de 26 octets exigé), départ, passage 802.11 ↔ 802.3, en-tête CCMP ; balises et réponses de sonde (nom, canal, débits, RSN, WMM ; tenues pour hostiles, fuzzées) et liste d'un balayage ; conduite de l'association (`sme`, délais et essais de mac80211, écrite pour Silex) |
| `quartz-igd` | Reprise de l'écran allumé par le micrologiciel (`takeover`, appelé par les seules constructions d'essai) : deux images basculées par le pilote (`Swap`) ; la table, l'adresse montrée et l'état du prêt, une machine à états pure (`Loan`), tenus par le gestionnaire, qui commence à rendre l'écran sans le pilote (`Tenure`) ; examen, en lecture seule, des cartes Intel intégrées d'affichage 14.00 (`8086:7d55`, `8086:7d51`) : état laissé par le micrologiciel et raisons de s'abstenir, place de la mémoire volée, entrées de table qu'une reprise viserait, compte rendu des registres. Constantes de registres reprises d'i915 (Linux v7.4, fichiers MIT, [LICENSE-i915](crates/quartz-igd/LICENSE-i915)) |
| `quartz-iwlwifi` | Carte Wi-Fi Intel AX211 CNVi (`8086:7e40`, MAC « ma », radio « gf »), **portée du pilote `iwlwifi` de Linux v7.4** (`87b69755cfd3`, fichiers sous « GPL-2.0 OR BSD-3-Clause » pris sous BSD-3-Clause, [LICENSE](crates/quartz-iwlwifi/LICENSE)), derrière un trait `Host` (registres du BAR 0, attente) — jalon J1 : prendre la carte à la plateforme (`iwl_pcie_prepare_card_hw`), réveiller la MAC (`iwl_pcie_activate_nic`), demander et rendre l'accès à la MAC, lire `CSR_HW_REV`, `CSR_HW_RF_ID`, le CRF, le CNVi et le WFPM par le bus périphérique (`get_crf_id`, `map_crf_id` quand l'OTP est vierge), nommer le micrologiciel (`iwlwifi-ma-b0-gf-a0`, la seule paire servie), puis rendre la carte comme Linux au départ du pilote (`ident::leave`, `iwl_pcie_gen2_apm_stop` : moteur de gestion prévenu, maîtrise du bus arrêtée et confirmée — preuve `Quiet` —, remise à zéro, MAC à D0U) ; chaque attente bornée (2,2 s au plus) en temps réellement attendu, toute attente refusée dite (`Error::Clock`), carte tenue pour hostile (fuzzée) — jalon J2 : `ucode` vérifie le fichier `.ucode` comme une donnée hostile (en-tête, TLV bornés par le fichier et complétés à 4, sections LMAC / UMAC / pagination entre leurs séparateurs, 64 au plus par part, IML et taille de pagination uniques, sans copie ; fuzzé), `boot` pose dans un `Dma` contigu le contexte v2 (`iwl_context_info_v2`, `iwl_prph_scratch`, `iwl_prph_info`), l'IML, les anneaux de réception (64 places, 32 tampons de 4 Kio), la file de commandes vide et chaque section à sa page, lance la carte (`iwl_trans_pcie_gen2_start_fw`, `iwl_pcie_ctxt_info_v2_kick`, `UREG_CPU_INIT_RUN`), tient la carte occupée pendant l'IML (100 ms au plus), scrute la cause ALIVE (`CSR_INT` ou MSI-X, 2 s), donne les tampons, lit la notification ALIVE bornée (descripteur, longueur, groupe, état `0xCAFE`, SKU des versions 6 et plus, tampon rendu deux fois refusé) et rend la carte sur tout échec ; essais contre une AX211 simulée qui relit chaque structure et chaque section en place — jalon J3 (0.39.0) : `hcmd` (en-tête large, séquence, TFD gen2, paquet rendu lu borné), `init` après ALIVE comme `iwl_run_unified_mvm_ucode` : si le SKU n'est pas nul, la partie du PNVM de la carte posée dans la part comme `iwl_trans_pcie_ctx_info_v2_load_pnvm` (en morceaux pour le fichier 89, `FRAGMENTED_PNVM_IMG`), nommée dans `pnvm_cfg` avant la sonnette, puis `PNVM_INIT_COMPLETE_NTFY` en 250 ms (sans partie pour la carte, rien n'est tenté), `INIT_EXTENDED_CFG_CMD` (`IWL_INIT_NVM`), `NVM_ACCESS_COMPLETE`, pas de `PHY_CONFIGURATION_CMD` (micrologiciel unifié, radio gf, comme Linux), `INIT_COMPLETE_NOTIF` en 2 s, `NVM_GET_INFO` de la taille exacte que dit la version de sa notification (`ucode::notif_version`, TLV `CMD_VERSIONS`), puis `nvm::mac_address` (fusée, sinon OTP) ; `pnvm` : fichier PNVM analysé comme hostile (64 données et 128 Kio par partie au plus), partie du SKU et de la carte retenue comme `iwl_pnvm_parse`, réserve de la plus grande partie comptée avant la réclamation ; chaque commande seule, 2 s pour sa réponse ; tampons rendus suivis un à un (un tampon que la carte n'a pas est refusé, chacun redonné une fois, par 8), réponse reconnue à sa séquence, son groupe et son numéro, le reste rendu sans être lu ; faute du micrologiciel ou du DMA (`SW_ERR`, `HW_ERR`) : arrêt ; tout échec rend la carte ; essais contre la même AX211 simulée, qui relit chaque TFD comme la carte, fuzzée après ALIVE |
| `quartz-nvme` | Contrôleur NVMe, derrière un trait `Host` (registres, pages DMA) : arrêt, files d'administration, identification du contrôleur et de l'espace de noms 1, une file d'entrées-sorties, lire, écrire et vider, une commande à la fois, sans interruption ; le contrôleur est tenu pour hostile (attentes bornées, réponse d'une autre commande, silence ou état fatal : cassé pour de bon ; tailles annoncées bornées ou refusées) ; essayé contre un contrôleur simulé qui refuse toute adresse hors des pages du pilote |
| `quartz-usb` | USB, côté hôte, sans matériel : requêtes de contrôle standard, descripteur de configuration lu comme une donnée hostile (512 octets au plus, deux interfaces HID du protocole de démarrage retenues, avec leur point de terminaison d'interruption entrant), rapports de démarrage du clavier (touches enfoncées et relâchées par différence, dépassement `ErrorRollOver` ignoré) et de la souris (boutons, mouvement, molette) ; aucune allocation |
| `quartz-xhci` | Contrôleur hôte xHCI, derrière un trait `Host` (registres, pages DMA, attente) : reprise au micrologiciel, arrêt, remise à zéro, anneaux de commandes, d'événements et de transferts, ports racine, mise en service d'un périphérique (adresse, descripteurs, configuration, protocole de démarrage), rapports rendus en touches et en mouvements, débranchement qui relâche tout ; huit périphériques d'entrée au plus, pas de concentrateur ; toute attente est bornée, tout ce que le contrôleur écrit est tenu pour hostile, et il ne reçoit que des adresses des pages du pilote ; aucune allocation |
| `quartz-essai` | Banc d'essai : générateur déterministe, campagnes de fuzzing aléatoires et campagnes guidées par des marques déclarées (dépendance de développement seulement) |
| `quartz-banc` | Ce que les tests de plusieurs crates partagent : fonction PCI simulée, file virtio simulée (honnête ou adversaire), contrôleur xHCI simulé avec ses périphériques USB (il refuse toute adresse hors des pages du pilote), constantes et dispositions tirées des en-têtes publiés de Linux (dépendance de développement seulement) |

Ce qui tourne sur Basalte, prouvé par un scénario QEMU :

| Service | Contenu | Preuve |
|---|---|---|
| `quartz-ps2d` (`services/ps2`) | Pilote du contrôleur i8042 : reçoit du manifeste son point de réception, les ports `0x60` et `0x64` et les lignes 1 et 12, met le contrôleur en service (`quartz_ps2::controller`), décode clavier et souris (`quartz_ps2::driver`) et sert son abonné par messages (`quartz_wire::input`) sans jamais l'attendre | `scripts/essai-pilotes.py` : quatre touches (dont une tenue et une à préfixe `E0`), un mouvement, un bouton et la molette injectés par le moniteur de QEMU sont reçus par un autre processus ; variante `mort` : le pilote tué est relancé et son client se réabonne seul ; `scripts/mutants-services.py` : le scénario devient rouge quand le pilote est abîmé |
| `quartz-fbd` (`services/fb`) | Pilote du tampon d'écran : reçoit le tampon cédé par le noyau et le confie au premier client qui le demande, à lui seul (`quartz_wire::screen`) | `scripts/essai-pilotes.py … ecran` (vert depuis 0.15.0, Basalte 0.7.15 pose le droit `TRANSFER`, exigence QB-15) : le témoin reçoit le tampon, le peint, la capture de l'écran le montre, une seconde demande du même détenteur est servie ; refus d'un second client : hôte seulement |
| `quartz-devmgr` (`services/devmgr`) | Gestionnaire de périphériques, section `[devmgr]` du manifeste : seul à tenir `acpi`, `device-root`, `dma` et `irq-root`. Il parcourt le PCI et, à un pilote qui tient `registry:<classe>` et pour une fonction de cette classe exacte (base, sous-classe, interface : le pilote filaire, `0x020000`, et le pilote Wi-Fi n'obtiennent rien l'un de l'autre, depuis la 0.33.0), ou, pour un droit par puce `n << 24 | classe` (depuis la 0.35.0, `quartz_wire::chips`), pour une fonction de cette classe dont le couple fabricant:périphérique est dans la ligne du droit de la table `chip_rights` que lui seul lit dans l'image (`boot-entry:chip_rights`), valide décodage et maîtrise du bus, programme MSI-X ou MSI, et confie par messages la mémoire des registres, l'interruption (droit de recevoir seul) et une part de l'arène DMA (`quartz_wire::registry`), ouverte à la seule fonction du pilote dans l'IOMMU (Basalte 0.18.0, `memory_attach`, depuis la 0.29.0). Sans IOMMU, le contrôleur lui-même reste libre d'écrire toute la mémoire | `scripts/essai-pilotes.py … usb` : le contrôleur est confié au pilote xHCI (`devmgr: 00:03.0 given to class 0c.03.30, msi-x`) et refusé au témoin, qui tient le droit du pilote Wi-Fi et à qui sont refusés aussi la carte filaire (`… reseau`), le disque, l'affichage et la liste du matériel ; à l'inventaire (`registry:0x1000000`, le droit de lister) il dit les fonctions PCI, les tables ACPI et les processeurs, sans rien confier ; `scripts/mutants-services.py` |
| `quartz-xhcid` (`services/xhci`) | Pilote xHCI (`caps = [receive, registry:0x0c0330, log]`, aucune racine du matériel) : réclame au gestionnaire les contrôleurs (classe `0c.03.30`, quatre au plus), en reçoit les registres, 309 pages de l'arène DMA et une interruption déjà programmée (MSI-X, sinon MSI, sinon relecture toutes les 10 ms ; une interruption qui se tait est abandonnée pour la relecture), n'annonce ce qui est branché qu'une fois sa première passe finie (0,4 à 0,5 s sous QEMU), écrit qui est chaque périphérique (`xhci: port 5: device 0627:0001 class 00 at 00:03.0`) et en sert la liste par le protocole de l'inventaire (section USB, 0.17.0), et sert son abonné comme le pilote PS/2 (`quartz_wire::input`) ; pendant la mise en service d'un port il continue de répondre | `scripts/essai-pilotes.py … usb`, `usb-msi`, `usb-scrute` : sous QEMU (`qemu-xhci`, `usb-kbd`, `usb-mouse`), quatre touches, un mouvement, un bouton et la molette reçus par un autre processus, souris débranchée puis rebranchée ; `usb-mort` : pilote tué, relancé, client réabonné ; **rien sur un contrôleur réel** |
| `quartz-nvmed` (`services/nvme`) | Pilote NVMe (`caps = [receive, registry:0x010802, log]`, aucune racine du matériel) : réclame au gestionnaire le premier contrôleur de classe `01.08.02`, en reçoit les registres et 38 pages de l'arène DMA, écrit au journal ce qu'il a lu sans rien du contenu (modèle, taille, signature du bloc 0, en-tête GPT) et sert le disque par `quartz_wire::block`. **Livré en lecture seule** : écrire et vider n'existent que construit avec `ecriture`, et seulement pour qui tient son point d'appel | `scripts/essai-pilotes.py … disque`, `disque-4k`, `disque-mort`, `disque-ecrit` |
| `quartz-wifid` (`services/wifi`) | Pilote Wi-Fi (`caps = [receive, registry:0x01028000, log, boot-entry:rtw8851b_fw]`, aucune racine du matériel, BSD-3-Clause) : réclame au gestionnaire les contrôleurs de classe `02.80.00` de la seule puce RTL8851BE (`10ec:b851`, droit par puce depuis la 0.35.0), en reçoit les registres (BAR 2, 1 Mio ; le gestionnaire prend désormais le premier BAR de mémoire, une carte Realtek ayant ses ports au BAR 0), écrit les premiers registres et la version de la puce, allume la MAC, lit l'efuse (adresse MAC, type RFE), lit le micrologiciel dans son entrée de l'image de démarrage (une fenêtre en lecture seule sur les seules pages de cette entrée, de sa longueur exacte ; il ne voit ni les autres programmes ni un réseau enregistré) et le démarre, ouvre la radio (puissance d'émission du domaine réglementaire de l'efuse ; calibrations RF du canal avant chaque association : RX DCK, IQK, TSSI, DPK), déclare une station sans lien, puis sert la carte à un client par le protocole des trames (drapeau Wi-Fi) : balayage actif des 38 canaux (requêtes de sonde émises par le micrologiciel), chaque réseau écrit au journal (SSID, BSSID, canal, signal, sécurité), association (authentification ouverte, demande d'association avec RSN, 200 ms et trois essais comme mac80211), clés CCMP posées dans la table de la carte, trames Ethernet converties en 802.11 et retour ; sans carte, « en panne » à tout appel ; avec `essai-arret`, au bout de 40 s il arrête le DMA et **laisse la MAC éteinte** (séquence d'extinction de `rtw89`) | `scripts/essai-pilotes.py … wifi-absente` sous QEMU ; `wifi-config` et `wifi` avec la carte RTL8851BE réelle prêtée par VFIO (`QUARTZ_VFIO`, hors CI) : vue par l'inventaire, puis confiée au pilote, version lue, MAC allumée, adresse MAC lue (celle que Linux lit), micrologiciel 0.29.41.5 en marche, balayage actif complet (38 canaux ; dans Silex entier, trois des quatre points d'accès que Linux voit, mêmes BSSID), MAC éteinte, carte rendue à Linux saine ; association, WPA2, DHCP, DNS et HTTP vers Internet dans Silex entier |
| `quartz-iwld` (`services/iwl`) | Pilote Wi-Fi d'Intel, jalons J1, J2 et J3 (`caps = [receive, registry:0x03028000, log, boot-entry:iwl_ucode, boot-entry:iwl_pnvm]`, aucune racine du matériel, BSD-3-Clause) : lit le micrologiciel et le PNVM par les seules entrées `iwl_ucode` et `iwl_pnvm` de l'image (posées par l'assemblage, jamais par le dépôt ; sans elles, les capacités sont retirées et le pilote le dit), les vérifie et compte leurs pages DMA (512 au plus, 477 pour le fichier 89 et son PNVM), réclame au gestionnaire la seule AX211 (droit par puce `0x03028000 = 8086:7e40`) avec cette part de l'arène, en projette le BAR 0, l'identifie (`quartz_iwlwifi::ident`) et écrit au journal révision, radio, CRF, CNVi, WFPM et le micrologiciel qui lui irait ; pour la paire « ma » B0 / « gf » A0, démarre le micrologiciel jusqu'à ALIVE (`quartz_iwlwifi::boot`), l'initialise (`quartz_iwlwifi::init` : PNVM de son SKU, commandes d'initialisation, NVM ; sans PNVM pour sa carte, le dit et s'arrête à J2), écrit bandes, chaînes et les trois premiers octets de l'adresse MAC (jamais les trois derniers), puis rend la carte ; ne rend sa part DMA qu'après un arrêt confirmé (sinon `registry::quiesce` : maîtrise du bus coupée par le gestionnaire, sortie 5 ; ou part gardée sans sortir) ; dort dans ses attentes longues (`quartz_rt::pause`), répond « en panne » à tout appel ; sans AX211, le dit | `scripts/essai-pilotes.py … wifi-intel-absente` sous QEMU (leurre `rocker` de classe 02.80.00 refusé au droit de l'AX211) ; jamais sur la carte réelle (son banc VFIO coupe le réseau de la machine : décidé par le coordinateur) |
| `quartz-netd` (`services/net`) | Pilote virtio-net (`caps = [receive, registry:0x020000, log]`, aucune racine du matériel) : réclame au gestionnaire les cartes de classe `02.00.00` dans l'ordre, garde la première qui est virtio moderne (le gestionnaire lui confie le BAR de ses structures et leur place, `registry::virtio`), en reçoit 20 pages de l'arène DMA, négocie l'adresse et l'état du lien et rien d'autre, et sert la carte à un seul client par `quartz_wire::frames`, sans interruption. **Son point d'appel donne tout le trafic** | `scripts/essai-pilotes.py … reseau` : à côté d'une e1000e, la carte virtio est confiée au pilote ; le témoin envoie une requête ARP, la passerelle de l'émulateur répond ; `… reseau-mort` : pilote tué à la première trame, relancé, carte réclamée de nouveau, le témoin la rouvre et reçoit la réponse ; **rien sur une carte réelle** |
| `quartz-gpud` (`services/gpu`) | Pilote virtio-gpu 2D (`caps = [receive, registry:0x038000, log]`, aucune racine du matériel, quota de 28 Mio (44 pour un écran de 3840 × 2160)) : réclame la première fonction d'affichage `03.80.00` virtio moderne, en reçoit le BAR de ses structures et 46 pages de l'arène DMA, négocie l'EDID, lit la définition de la sortie ; fait l'image de balayage dans une mémoire à lui, épinglée (`memory_pin`, Basalte 0.22.0) et attachée à la fonction dans l'IOMMU par le gestionnaire (« épingler », 0.36.0), en double tampon (deux ressources sur les mêmes pages, bascule sur barrière : la ressource montrée ne reçoit jamais de copie), la montre, et en confie au premier client une poignée qui ne permet que lire, écrire et projeter (`quartz_wire::gpu`) ; ne transfère et n'affiche que les zones présentées, la réponse attend la barrière de la carte ; tient le curseur (ressource de 64 × 64, file du curseur) ; suit un changement de définition de la carte (nouvelle image, génération suivante) ; sur interruption MSI-X (second fil), sans relecture à échéance : au repos il ne se réveille que pour ses clients | `scripts/essai-pilotes.py … gpu-2d` : à côté de la carte VGA, le même motif peint par le témoin sur l'écran du micrologiciel et sur la carte virtio-gpu donne deux captures identiques au pixel ; tout l'écran transféré une fois, puis les seuls 2 048 pixels d'un bloc abîmé ; `gpu-curseur` : curseur matériel déplacé par la souris, vu par VNC hors de l'image, capture sans trace ; `gpu-taille` : 1360 × 768 puis 2560 × 1600 sans redémarrer, recomposé à l'échelle 2 ; `gpu-mort` : pilote tué pendant une présentation, écran du micrologiciel identique à l'image composée, pilote relancé, image reprise et recomposée ; `gpu-absente` ; `gpu-repos` (`essai-reveils`) : réveils comptés par fenêtre de 10 s, aucune relecture de la file, une échéance au repos (de 68 à 88 avant la 0.36.0) ; accélération (0.40.0, protocole `quartz_wire::accel`, un seul moteur de rendu nommé par le manifeste, jamais détenteur de l'écran) : `gpu-venus`, `gpu-bonjour`, `gpu-rendu-mort`, `gpu-lent`, `gpu-relance`, sur une carte de QEMU qui sait Venus, et `gpu-opale*` avec le moteur de rendu Opale ; **rien sur une carte réelle** (QEMU seulement) |
| `quartz-igdd` (`services/igd`) | Passage à blanc sur une carte Intel intégrée (`caps = [registry:0x02030000, log]`) : lit les registres, prêtés sans droit d'écriture, écrit au journal (privé, à ne pas publier brut) ce qu'il comprend et ce qu'une reprise de l'écran ferait, puis se termine. L'écran reste à `quartz-fbd`. La construction d'essai `essai-reprise` (manifeste `igd-reprise`, avec `quartz-devmgr/essai-reprise`) juge la reprise de l'écran par une mire animée de dix secondes ; `essai-repetition` (0.51.0, manifeste `igd-repetition`, avec `quartz-devmgr/essai-repetition`) joue la même mire à blanc : la carte n'est que lue, l'écran ne change pas, et le journal dit la place des images, les durées et la pile ; `essai-bascule` y sert les images du compositeur, seulement compilée ici. La première et la dernière s'arrêtent avant d'écrire tant que les pages visées ne sont pas prouvées libres ; jamais livrées. Jamais essayé sur une vraie carte |
| `quartz-diskd` (`services/disk`) | Relais de lecture seule, section `[disk]` (`caps = [receive, endpoint:nvme, log]`) : le seul à tenir le point d'appel du pilote ; sert quatre clients, refuse d'écrire et de vider, retrouve un pilote relancé, transmet la ligne d'inventaire du disque. C'est `endpoint:disk` qu'un client reçoit | les mêmes |
| `quartz-partd` (`services/partition`) | Relais d'écriture borné à **une** partition, section `[partition]` (`caps = [receive, endpoint:nvme, log]`) : lit lui-même la table GPT par le pilote (`gres-gpt`, de Grès : en-tête, sommes, bornes, chevauchements), n'accorde rien si la partition du type `8E0FB31F-03CD-42C8-B7E6-420B8F9DD880` **et** de l'identifiant `270F876C-8DDC-4754-B653-9728C30EC9F6` n'y est pas une fois exactement ; sert alors un disque qui **est** la partition (blocs relatifs, traduits par lui seul, tout dépassement refusé, débordement du calcul compris) ; un pilote relancé est retrouvé, la table relue, la même partition exigée. C'est `endpoint:partition` que reçoit qui doit écrire | `scripts/essai-pilotes.py … partition`, `partition-mort`, `partition-autre-type`, `partition-chevauche`, `partition-client-mort` : écrit et relu dans la partition, voisins inchangés à l'octet, refus au-delà de la fin, d'un autre type, d'une table falsifiée ; pilote tué pendant l'écriture ; client tué pendant son écriture |
| `quartz-witness` (`services/witness`) | Programme d'essai, jamais livré : il tient la place du compositeur dans les scénarios ; construit avec `reseau`, il est le client de la carte réseau ; construit avec `gpu`, celui de la carte graphique | — |
| `quartz-victim` (`services/victim`) | Programme d'essai, jamais livré : client des deux relais du disque qui meurt pendant une écriture | `partition-client-mort` |

Les limites : le seul client est le témoin des scénarios, pas encore un
compositeur. Rien n'est prouvé sur un contrôleur réel (le pilote PS/2 a
trouvé le clavier d'un portable, vu par son journal ; le pilote xHCI n'a
tourné que sous QEMU). Sans IOMMU, un contrôleur xHCI peut lire et écrire
toute la mémoire ; avec une IOMMU Intel (Basalte 0.18.0), chaque
contrôleur ne voit que sa part de l'arène DMA (0.29.0) : voir « écarts datés » dans
[la conception](docs/design/conception.md). Depuis Basalte 0.33.0, la part
morte avec son pilote retire la fonction de l'IOMMU : le pilote xHCI arrête
et remet à zéro ses contrôleurs avant de mourir quand il meurt de lui-même ; un pilote tué
par une faute ne le peut pas, et les accès de son contrôleur sont alors
bloqués (et dits au journal du noyau) jusqu'à sa relance. Les tables de
l'IOMMU sont au quota du gestionnaire, qui dérive et attache toutes les
parts. Tous les scénarios sont joués aussi avec l'IOMMU de QEMU
(`QUARTZ_IOMMU=1`), et chacun exige le nombre exact de parts attachées et
de domaines rendus qu'il attend. Le protocole de
l'écran n'est prouvé que sur l'hôte. Voir « Services » plus bas et
[les protocoles](docs/design/protocoles.md).

Ce qui **n'existe pas** :

- aucun processus pilote virtio, aucun pilote AHCI ni virtio-blk ; le
  pilote NVMe **n'a jamais tourné sur un disque réel**, ne sert que
  l'espace de noms 1, sans interruption (une commande à la fois), et
  l'écriture n'a été jouée que sous QEMU, sur une image d'essai ; que
  le cache du disque soit vidé sur le support n'est **pas prouvé** (QEMU
  répond au vidage sans qu'on puisse l'observer) ; les seuls clients des
  relais sont les programmes d'essai (aucun système de fichiers) ; et
  aucun client n'a encore reçu l'écran de son service ;
- côté USB : les concentrateurs (un périphérique derrière un
  concentrateur, interne ou non, n'est pas vu), les pavés tactiles I2C,
  les tablettes à position absolue, tout ce qui n'est pas un clavier ou
  une souris du protocole de démarrage ; la répétition d'une touche USB
  tenue (au bureau de la faire) ;
- les descripteurs indirects et la file compacte de virtio (refusés à la
  négociation, par décision) ; les capacités PCI étendues ; les pilotes
  virtio de bloc et d'entrée en processus (jalons Q.6 et Q.7) ; AHCI ;
- côté carte graphique : une carte réelle ; l'accélération (0.40.0) n'existe
  que sous QEMU avec Venus, sans rien derrière l'IOMMU, et l'image livrée de
  Silex n'y donne accès à aucun moteur de rendu ; une plage
  de la fenêtre que le noyau refuserait de reprendre, ou un blob que la carte
  refuserait de rendre, reste **condamnée** (elle seule) jusqu'à
  la relance du pilote, et la reprise n'arrête que les processeurs (c'est la
  carte qui confirme avoir retiré le blob) ; l'image de balayage et celle du
  curseur, confiées au compositeur, ne se reprennent pas ;
  un moteur qui triche peut écrire son image pendant que la carte la copie, et
  n'y mêle que les siennes
  ([l'accélération](docs/a-venir/opale-accel.md)) ; les tables de l'IOMMU de l'image épinglée sont payées par le
  gestionnaire (bornées à `PIN_TABLES_MAX` = 64 pages pour toutes les
  épingles, seule la classe d'affichage fait épingler ; les faire payer
  au pilote demande Basalte) ; une seule sortie (la première) ; aucun
  client réel (le bureau n'utilise pas encore la carte) ;
- ce que Basalte doit encore offrir pour qu'un pilote vive hors du noyau :
  voir [les exigences pour Basalte](docs/design/exigences-basalte.md) ;
- aucune mesure : les seuils du placement des pilotes (K-A1 à K-A6) ne se
  mesurent qu'avec de vrais pilotes.

## Principes

- **Un périphérique est hostile.** Tout ce qu'il écrit est copié, vérifié,
  puis seulement utilisé ; rien de ce qu'il écrit ne pilote une allocation
  ni un indice non vérifié. Les crates de logique n'allouent pas du tout.
- **Logique pure, entrées-sorties derrière un trait étroit.** Chaque crate de
  logique est `no_std`, sans `alloc`, sans `unsafe` (`#![forbid(unsafe_code)]`)
  et sans entrée-sortie : elle se teste sur l'hôte. Le processus pilote
  réalisera le trait avec les capacités de Basalte.
- **Un processus par pilote**, avec les seuls droits de son périphérique
  ([conception](docs/design/conception.md)).
- **Aucune dépendance tierce**, ni à l'exécution, ni en développement, et
  aucun code C.

## Porte de qualité

```sh
./check.sh                # tout
./check.sh --no-miri      # sans Miri
./check.sh --miri-only    # Miri seul
MIRI_SHARD=2/14 ./check.sh --miri-only    # une tranche de Miri (scripts/miri-tranches.txt, sous son plafond local ; CI=1 : celui de la CI)
./check.sh --gpu-only     # scénarios QEMU de la carte graphique seuls
./check.sh --igd-only     # services, marques d'essai, scénarios QEMU de l'écran Intel seuls
./check.sh --mutants-only # mutants seuls
MUTANTS_SHARD=3/9 ./check.sh --mutants-only   # une tranche des mutants (scripts/mutants-tranches.txt)
MUTANTS=0 ./check.sh --no-miri   # pour itérer vite
```

Étapes : version identique partout (manifestes, journal, README, manuel) et
liens des documents, `cargo fmt`,
`clippy -D warnings` (lints de `Cargo.toml` : ni panique, ni indexation non
vérifiée, ni arithmétique qui déborde dans les bibliothèques), tests,
documentation, construction des bibliothèques pour `x86_64-unknown-none`,
aucune dépendance tierce, aucun code C, rien de personnel dans les fichiers
suivis, fuzzing court, mutants, Miri (chaîne nocturne figée). L'intégration
continue joue les mêmes étapes, en cinq travaux : les vérifications, les scénarios de la
carte graphique, les services avec leurs marques d'essai et les scénarios de l'écran Intel, les
mutants en neuf tranches et Miri en quatorze, chaque tranche sous un plafond
de la CI d'au plus 60 % du délai de son travail.

Le fuzzing est fait maison (`quartz-essai`) : un générateur déterministe,
20 000 cas par campagne dans les tests, 200 000 dans la porte, 20 sous
Miri. Une graine
fautive est imprimée ; `QUARTZ_FUZZ_SEED=0x… cargo test` la rejoue,
`QUARTZ_FUZZ_CASES=10000000` allonge une campagne.

Les campagnes **guidées** (`quartz_essai::guided`) gardent un corpus : le
corps du test déclare des marques (un état, une sorte de sortie, une
profondeur), une entrée qui atteint une marque nouvelle entre au corpus et
les suivantes en sont des mutations. La suite de huit octets de la touche
Pause, hors de portée du hasard, est atteinte ainsi. Une entrée fautive est
imprimée ; `QUARTZ_FUZZ_INPUT=…` la rejoue. **Limite** : les marques sont
déclarées à la main, ce n'est pas la couverture du code mesurée par le
compilateur. Celle-ci demanderait un support d'exécution en C
(`compiler-rt` pour `-C instrument-coverage`) ou des symboles exportés par
du code `unsafe` (rappels de `sancov`) : refusé ici.

### Mutants

`scripts/mutants.py` tient une liste de défauts écrits à la main (une borne
retirée, un refus neutralisé, une ligne de table faussée : 1 383 à cette
version). Chacun est joué sur une copie des sources dans `target/mutants/`,
avec un plafond d'espace d'adressage et un délai ; les tests de sa crate
doivent échouer. La porte échoue si un mutant survit, si son motif a disparu,
s'il ne compile pas ou si sa compilation dépasse le délai (hôte chargé : dit
à part, « DÉLAI DÉPASSÉ À LA COMPILATION », pour ne pas le prendre pour une
erreur de la liste). Ce n'est pas une mutation systématique de tout le
code.

La CI joue la liste en neuf tranches parallèles (`MUTANTS_SHARD=k/9`),
celles de `scripts/mutants-tranches.txt`, découpées par la durée de chaque
fichier mesurée sur la CI : d'un seul tenant, la liste a dépassé les
60 minutes du travail sur 3ba6882 (0.39.0). La table se vérifie comme celle
de Miri (`scripts/mutants.py tranches verifie`) : chaque fichier qui porte
un mutant dans une seule tranche, la matrice de la CI d'accord, chaque
plafond de la CI au plus 60 % du délai, et chaque tranche mesurée (comme
son plafond local), ramenée à l'exécuteur de la CI par le facteur mesuré
(`facteur 80` : un exécuteur GitHub à 4 cœurs met 0,80 fois le temps de la
machine de travail, sur le plus lent vu), sous 75 % du plafond de la CI.
Une tranche qui dépasse son
plafond fait échouer la porte : on redécoupe, sans relever le délai ni
retirer de mutant. Sans `MUTANTS_SHARD`, la porte locale joue toute la
liste.

### Tables du clavier

`scripts/capture-set2.py` démarre QEMU sur un secteur d'amorçage de
44 octets (code machine écrit dans le script) qui coupe la traduction de
l'i8042 et recopie chaque octet du port `0x60` ; chaque touche est envoyée
par `send-key`. Le fichier produit, `crates/quartz-ps2/tests/donnees/qemu-set2.tsv`,
est rejoué par les tests : chaque touche capturée doit donner son usage, et
chaque entrée des tables doit avoir été vue dans la capture. La capture a
fait trouver un code absent (`84`, Alt + Impr. écran). Elle vaut pour QEMU
11.1.3, pas pour tout clavier réel.

### Codes d'événements d'entrée

`scripts/table-evdev.py` extrait de `linux/input-event-codes.h` les codes
`EV_*`, `SYN_*`, `KEY_*`, `BTN_*`, `REL_*` et `ABS_*`, dans
`crates/quartz-virtio-input/tests/donnees/linux-input.tsv`. Un test rejoue
chaque code de touche dans le décodeur et compare la touche rendue à celle
que son nom désigne ; à l'inverse, tout code des tables doit être une
constante de l'en-tête, du nom attendu.

### Constantes et structures de virtio

`scripts/table-virtio.py` extrait des en-têtes publiés de Linux
(`linux/virtio_*.h`, dont `virtio_net.h` depuis 0.21.0, paquet `linux-api-headers` 7.3) les constantes et le
décalage de chaque champ des structures de virtio, dans
`crates/quartz-banc/donnees/linux-virtio.tsv`. Les tests comparent
à ce fichier ce que les crates lisent et écrivent : registres de la
configuration commune, capacités PCI, bits de statut et de fonctionnalité.
Aucune de ces valeurs ne repose sur la seule mémoire de la norme.

### Aucun code C

`scripts/aucun-c.py` est repris d'Onyx : liste fermée des sources admises,
ni script de construction, ni macro procédurale, ni `extern` hors des formes
admises, ni assembleur, ni fichier de C, pour l'hôte et pour la cible nue.
Sa liste d'exceptions est vide ici. **Ce qu'il ne voit pas** : la
bibliothèque standard et la chaîne Rust elles-mêmes (sur l'hôte, `std` se
lie à la libc du système ; les bibliothèques de Quartz, `no_std`, ne s'y
lient pas), l'éditeur de liens, `RUSTFLAGS` et la configuration de Cargo
hors du dépôt, une source lue par un moyen que son analyse ne connaît pas.

## Services

`services/` est un espace de travail à part : ses binaires dépendent de
Basalte, pris à la révision écrite dans `basalte.rev`. Les bibliothèques de
`crates/` n'en dépendent pas.

```sh
scripts/basalte.sh               # clone épinglé dans target/basalte, chargeur, noyau, init
scripts/services.sh pilotes      # services, image de démarrage, partition dans target/essai/pilotes/esp
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail

# Relance : le pilote PS/2 meurt sur F12, son client se réabonne seul.
scripts/services.sh pilotes quartz-ps2d/essai-mort
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail mort

# Machine sans contrôleur i8042 : le pilote reste en vie et répond « rien de présent ».
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail sans-controleur

# Clavier et souris USB derrière un contrôleur xHCI : MSI-X, MSI, puis sans interruption.
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail usb
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail usb-msi
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail usb-scrute

# Noyau livré (sans appel de développement) : les pilotes écrivent par leur
# capacité `log`, le témoin est muet. Partition `esp-livre`.
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp-livre target/essai/pilotes/travail livre

# Écran confié au témoin, peint, vu sur la capture.
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail ecran

# Relance : le pilote xHCI meurt sur F12, son client se réabonne seul.
scripts/services.sh pilotes quartz-xhcid/essai-mort
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail usb-mort

# Disque NVMe (GPT et ext4) lu d'un bout à l'autre à travers le relais de
# lecture seule, écriture refusée, image inchangée ; blocs de 4 Kio.
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail disque
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail disque-4k

# Relance : le pilote NVMe meurt pendant une lecture, le relais le retrouve.
scripts/services.sh pilotes quartz-nvmed/essai-mort
python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail disque-mort

# Carte réseau virtio-net : le témoin, construit avec `reseau`, en est le
# client ; requête ARP vers la passerelle de l'émulateur.
scripts/services.sh reseau quartz-witness/reseau
python3 -I scripts/essai-pilotes.py target/essai/reseau/esp target/essai/reseau/travail reseau
# Relance : le pilote meurt à la première trame, le témoin rouvre la carte.
scripts/services.sh reseau quartz-witness/reseau quartz-netd/essai-mort
python3 -I scripts/essai-pilotes.py target/essai/reseau/esp target/essai/reseau/travail reseau-mort
scripts/services.sh reseau quartz-netd/essai-refus
python3 -I scripts/essai-pilotes.py target/essai/reseau/esp target/essai/reseau/travail reseau-refus

# Carte graphique virtio-gpu 2D : le témoin, construit avec `gpu`, en est
# le client ; mêmes pixels que le GOP, seules les zones abîmées transférées.
scripts/services.sh gpu quartz-witness/gpu
python3 -I scripts/essai-pilotes.py target/essai/gpu/esp target/essai/gpu/travail gpu-2d
python3 -I scripts/essai-pilotes.py target/essai/gpu/esp target/essai/gpu/travail gpu-absente
# Curseur matériel (vu par un client VNC hors de l'image) ; définition
# changée par VNC, de 1360 × 768 à 2560 × 1600, sans redémarrer.
python3 -I scripts/essai-pilotes.py target/essai/gpu/esp target/essai/gpu/travail gpu-curseur
python3 -I scripts/essai-pilotes.py target/essai/gpu/esp target/essai/gpu/travail gpu-taille
# Relance : le pilote meurt à la présentation du bloc abîmé.
scripts/services.sh gpu quartz-witness/gpu quartz-gpud/essai-mort
python3 -I scripts/essai-pilotes.py target/essai/gpu/esp target/essai/gpu/travail gpu-mort
# Repos : réveils du pilote comptés par fenêtre de 10 s (aucune relecture
# sur interruption, au plus une échéance au repos).
scripts/services.sh gpu quartz-witness/gpu quartz-gpud/essai-reveils
python3 -I scripts/essai-pilotes.py target/essai/gpu/esp target/essai/gpu/travail gpu-repos
# Tous les scénarios de la carte graphique, chacun avec sa construction ; ceux
# de l'accélération (gpu-venus…) sont sautés, et c'est dit, sans carte Venus.
scripts/gpu.sh

# Carte Wi-Fi : sans carte, le pilote le dit et s'arrête.
scripts/services.sh wifi
python3 -I scripts/essai-pilotes.py target/essai/wifi/esp target/essai/wifi/travail wifi-absente

# Carte Wi-Fi d'Intel (AX211) : sans elle, le pilote ne reçoit pas le
# leurre de classe 02.80.00 d'un autre fabricant, le dit et s'arrête.
# QUARTZ_IWL_FW et QUARTZ_IWL_PNVM (fichiers de linux-firmware, jamais
# copiés dans le dépôt) : le micrologiciel et le PNVM sont vérifiés dans
# Basalte et comptés en pages DMA.
scripts/services.sh wifi-intel
#   ou : QUARTZ_IWL_FW=/usr/lib/firmware/intel/iwlwifi/iwlwifi-ma-b0-gf-a0-89.ucode.zst \
#        QUARTZ_IWL_PNVM=/usr/lib/firmware/intel/iwlwifi/iwlwifi-ma-b0-gf-a0.pnvm.zst scripts/services.sh wifi-intel
python3 -I scripts/essai-pilotes.py target/essai/wifi-intel/esp target/essai/wifi-intel/travail wifi-intel-absente

# Le même leurre, cette fois DONNÉ au pilote d'Intel (table des puces
# d'essai, QUARTZ_IWL_LEURRE=1) avec un fichier .ucode et un PNVM d'essai
# faits ici : la part DMA réclamée (réserve du PNVM comprise), attachée et
# annoncée doit avoir la même taille.
python3 -I scripts/ucode-essai.py target/essai/ucode-essai.ucode
python3 -I scripts/ucode-essai.py --pnvm target/essai/ucode-essai.pnvm
QUARTZ_IWL_LEURRE=1 QUARTZ_IWL_FW=target/essai/ucode-essai.ucode QUARTZ_IWL_PNVM=target/essai/ucode-essai.pnvm \
    scripts/services.sh wifi-intel
python3 -I scripts/essai-pilotes.py target/essai/wifi-intel/esp target/essai/wifi-intel/travail wifi-intel-leurre

# Un quota trop court pour projeter le micrologiciel (QUARTZ_IWL_QUOTA, essai
# seulement) : le pilote le dit (« FAILED boot entry iwl_ucode not mapped
# (quota exceeded) ») au lieu de se croire sans micrologiciel (0.39.0) ;
# sans carte, il s'arrête proprement (code 0) ; avec le leurre
# (QUARTZ_IWL_LEURRE=1, variante wifi-intel-quota-leurre), il laisse la
# carte intacte et sort avec le code 4.
# 424K et 428K sont les seuls quotas où le pilote démarre sans projeter
# l'entrée (depuis la 0.39.2) ; à 440K ou 444K avec le leurre
# (wifi-intel-quota-part), la part DMA est refusée et dite avec sa raison.
QUARTZ_IWL_QUOTA=428K QUARTZ_IWL_FW=target/essai/ucode-essai.ucode scripts/services.sh wifi-intel
python3 -I scripts/essai-pilotes.py target/essai/wifi-intel/esp target/essai/wifi-intel/travail wifi-intel-quota

# Une carte qui ne confirme pas son arrêt (pilote construit avec
# essai-depart, essai seulement) : le pilote fait couper sa maîtrise du bus
# par le gestionnaire avant de rendre sa part DMA, et sort en code 5 ;
# coupure refusée (essai-coupure-refusee) : il garde la part et ne sort pas.
QUARTZ_IWL_LEURRE=1 QUARTZ_IWL_FW=target/essai/ucode-essai.ucode scripts/services.sh wifi-intel quartz-iwld/essai-depart
python3 -I scripts/essai-pilotes.py target/essai/wifi-intel/esp target/essai/wifi-intel/travail wifi-intel-depart
QUARTZ_IWL_LEURRE=1 QUARTZ_IWL_FW=target/essai/ucode-essai.ucode scripts/services.sh wifi-intel quartz-iwld/essai-coupure-refusee
python3 -I scripts/essai-pilotes.py target/essai/wifi-intel/esp target/essai/wifi-intel/travail wifi-intel-depart-garde

# Carte RTL8851BE réelle prêtée à QEMU (liée à vfio-pci sur l'hôte, sans
# remise à zéro FLR ni du bus : la puce n'y survit pas). Pendant le prêt,
# l'hôte n'a plus de Wi-Fi. `wifi-config` (partition `pilotes`) : personne
# ne touche aux registres ; `wifi` : le pilote lit la version, l'efuse,
# démarre le micrologiciel s'il est dans l'image (QUARTZ_WIFI_FW, fichier
# de Linux, jamais copié dans le dépôt ; `QUARTZ_WIFI_FW_OCTETS` pour exiger sa longueur exacte dans le journal du scénario `wifi-absente`), balaye, éteint.
QUARTZ_WIFI_FW=/lib/firmware/rtw89/rtw8851b_fw-1.bin.zst scripts/services.sh wifi quartz-wifid/essai-arret
QUARTZ_VFIO=02:00.0 python3 -I scripts/essai-pilotes.py target/essai/pilotes/esp target/essai/pilotes/travail wifi-config
QUARTZ_VFIO=02:00.0 python3 -I scripts/essai-pilotes.py target/essai/wifi/esp target/essai/wifi/travail wifi

# Écriture : pilote et témoin construits pour écrire, manifeste à part.
scripts/services.sh ecriture quartz-nvmed/ecriture quartz-witness/ecriture
python3 -I scripts/essai-pilotes.py target/essai/ecriture/esp target/essai/ecriture/travail disque-ecrit

# Écriture bornée à la partition d'essai, par le relais quartz-partd :
# accordée, refusée (autre type, table falsifiée), pilote tué pendant
# l'écriture ; voisins de la partition comparés à l'octet.
scripts/services.sh partition quartz-nvmed/ecriture quartz-witness/partition
python3 -I scripts/essai-pilotes.py target/essai/partition/esp target/essai/partition/travail partition
python3 -I scripts/essai-pilotes.py target/essai/partition/esp target/essai/partition/travail partition-autre-type
python3 -I scripts/essai-pilotes.py target/essai/partition/esp target/essai/partition/travail partition-chevauche
scripts/services.sh partition quartz-nvmed/ecriture quartz-nvmed/essai-mort quartz-witness/partition
python3 -I scripts/essai-pilotes.py target/essai/partition/esp target/essai/partition/travail partition-mort

# Client tué pendant son écriture : les deux relais défont ses fenêtres.
scripts/services.sh partition-victime quartz-nvmed/ecriture quartz-nvmed/essai-lent quartz-witness/partition
python3 -I scripts/essai-pilotes.py target/essai/partition-victime/esp target/essai/partition-victime/travail partition-client-mort

# Le scénario devient-il rouge quand le pilote est abîmé ? (sur une copie)
python3 -I scripts/mutants-services.py
```

`scripts/basalte.sh` clone le dépôt frère `../basalte` (ou
`QUARTZ_BASALTE_SOURCE`, ou le dépôt public) sans jamais le modifier.
`quartz-image` (`services/image`) assemble l'image : l'`init` de Basalte,
les services, le manifeste de `services/manifests/` validé puis relu, et
des entrées de données (`data:<nom>=<fichier>`, que nul service ne peut
prendre pour source : le micrologiciel du Wi-Fi, lu par `boot-entry:<nom>`). Sans `QUARTZ_WIFI_FW`, `scripts/services.sh` retire cette capacité du manifeste copié : l'assemblage refuse une entrée absente.
Le manifeste `pilotes.silex` lance le gestionnaire de périphériques, les
pilotes (PS/2, écran, xHCI), l'inventaire (`quartz-inventory`, sans capacité matérielle depuis la 0.33.0 : il tient `caps = [receive, registry:0x1000000, log]` et le gestionnaire lui dit tables ACPI, processeurs et fonctions PCI ; processeur,
mémoire, tables ACPI, fonctions PCI, en lecture seule ; les périphériques
USB sont listés par le pilote xHCI) et le témoin
(`quartz-witness`), seul à pouvoir les appeler. Le témoin écrit chaque
événement reçu dans le journal du noyau : c'est un programme d'essai, les
pilotes eux-mêmes n'écrivent jamais une frappe. `quartz-rt` (`services/rt`)
tient ce que les services partagent : le tampon de messages du fil et les
appels au noyau des deux protocoles, modèle pour tout autre client. La
fonctionnalité `essai-mort` de `quartz-ps2d` et de `quartz-xhcid` les fait
mourir une fois sur F12 : pour les scénarios de relance seulement ; celle
de `quartz-nvmed` le fait mourir à la lecture du dernier bloc, celle de
`quartz-gpud` à sa deuxième présentation (ses autres : `essai-reveils`,
`essai-lent`, `essai-sans-barriere`, `essai-echange`), celle de `quartz-netd` à la
première trame à émettre (scénario `reseau-mort`), et
`essai-lent` lui fait attendre 100 ms avant chaque écriture (scénario du
client mort pendant une écriture).

Le relais d'écriture `quartz-partd` dépend de `gres-gpt` (Grès 0.4.1,
dépendance git épinglée par son SHA complet, `rev`, depuis la 0.36.0) : la
seule dépendance de Quartz hors de ses dépôts, première partie de Silex,
jamais tierce. Les bibliothèques de `crates/` n'en ont aucune.
`dependances.toml` déclare chaque dépendance git (Grès, et Basalte par
`basalte.rev`, et Linux v7.4 d'où `iwlwifi` est porté, nature `porte`)
avec son SHA, sa version et sa licence ; la porte et la CI le font relire
par `gres-dependances verifier` (outil de Grès). Le pilote Wi-Fi Realtek
est porté de `rtw89` de Linux, mais la révision de Linux d'où il a été porté
n'a pas été notée et ne se retrouve pas avec certitude : il n'a donc pas
d'entrée.

## Documents

- [Conception](docs/design/conception.md) : crates, processus, droits de
  chaque pilote, ordre des jalons vers le bureau.
- [Exigences pour Basalte](docs/design/exigences-basalte.md) : ce qu'un
  pilote hors du noyau exige et que le noyau n'offre pas encore.
- [Surface de sortie](docs/design/surface-de-sortie.md) : l'interface
  d'affichage que le compositeur de Jaspe consomme, exigence partagée.
- [Audit du gestionnaire de périphériques](docs/audit/2026-12-22-gestionnaire.md)
  (0.33.0) : les deux constats corrigés (droit par classe exacte,
  inventaire sans capacité matérielle) et la relecture de `quartz-wire`.
- [Dettes](docs/design/dettes.md) : ce qui est connu et pas encore fait.
- [Protocoles](docs/design/protocoles.md) : les messages entre un pilote
  et son client (entrées, écran, inventaire), et ce que le client doit
  réaliser.
- [Plans par jalon](docs/plans/README.md).
- [Manuel](docs/manual/index.html) : utilisateur, administrateur,
  développeur (HTML, sans ressource externe).
- [Journal des versions](CHANGELOG.md).

## Licence

MIT ou Apache-2.0, au choix ([LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE), [NOTICE](NOTICE)), sauf les crates
`quartz-rtw89` et `quartz-80211` et le service `quartz-wifid`, portés du
pilote `rtw89` de Linux, et la crate `quartz-iwlwifi` et le service
`quartz-iwld`, portés du pilote `iwlwifi` de Linux v7.4 (fichiers sous
« GPL-2.0 OR BSD-3-Clause », pris sous BSD-3-Clause) : BSD-3-Clause
([LICENSE](crates/quartz-rtw89/LICENSE), [LICENSE](crates/quartz-80211/LICENSE),
[LICENSE](crates/quartz-iwlwifi/LICENSE)), copyrights de Realtek et d'Intel
gardés. Aucun micrologiciel n'est dans le dépôt.
