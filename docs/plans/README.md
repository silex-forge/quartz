# Plans par jalon

Chaque plan dit ce qui est livré, comment c'est prouvé, ce qui reste à
prouver ailleurs, et ce qu'il exige de Basalte
([exigences QB](../design/exigences-basalte.md)). La conception est dans
[`../design/conception.md`](../design/conception.md).

| Jalon | Plan | État |
|---|---|---|
| Q.1 | [logique pure sur l'hôte](jalon-q1-logique-hote.md) | fait sur l'hôte (0.1.0 PS/2, 0.2.0 PCI, 0.3.0 virtio) ; écarts fermés en 0.4.0 |
| Q.2 | [tampon d'écran](jalon-q2-tampon-ecran.md) | logique faite sur l'hôte (0.5.0) ; processus pilote à faire |
| Q.3 | [contrôleur i8042, clavier et souris](jalon-q3-i8042.md) | **service en marche sous QEMU (0.10.0), qui sert un autre processus par messages et survit à sa relance (0.11.0)** ; restent le compositeur comme client, le matériel réel, la clôture (mutants du contrôleur, Miri, fuzzing long) |
| Q.4 | [PCI/ECAM : énumération](jalon-q4-pci.md) | à faire |
| Q.5 | [transport virtio](jalon-q5-virtio-transport.md) | logique faite sur l'hôte (0.6.0) ; négociation sous QEMU à faire |
| Q.6 | [virtio-blk](jalon-q6-virtio-blk.md) | logique faite sur l'hôte (0.7.0) ; processus, protocole de bloc et mesures à faire |
| Q.7 | [virtio-input](jalon-q7-virtio-input.md) | logique faite sur l'hôte (0.8.0) ; processus, protocole d'entrée et mesure à faire |
| Q.8 | [virtio-gpu 2D](jalon-q8-virtio-gpu.md) | **pilote 2D sous QEMU (0.30.0)** : image de balayage, zones abîmées ; curseur matériel et définition qui change (0.31.0) ; pilote tué puis relancé (0.32.0) ; restent le compositeur comme client, les mesures |

Plus tard, sans plan encore : NVMe, AHCI, USB HID (xHCI). Ils demandent du
matériel réel ou des émulations que le banc n'a pas.

Règles communes : TDD ; périphérique simulé qui ment et campagne de fuzzing
pour chaque crate de logique, mutants de chaque contrôle dans
`scripts/mutants.py` ; chaque commit est une version, avec son
entrée en tête du journal ; la porte `./check.sh` est verte avant chaque
commit.
