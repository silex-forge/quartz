#!/usr/bin/env python3
"""Mutants des services : le scénario QEMU doit devenir rouge quand le
pilote PS/2 est abîmé.

Usage : mutants-services.py

Travaille sur une copie du dépôt dans `target/mutants-services/` (le dépôt
n'est jamais modifié) : la copie intacte doit passer le scénario
`entrees`, puis chaque mutant, appliqué seul, doit le faire échouer sans
passer. Un mutant qui passe est un survivant : le scénario ne voit pas ce
défaut. Un mutant qui ne se construit pas est une erreur de cette liste.

Commande lourde (compilations, QEMU) : sur une machine partagée, à lancer
sous un plafond de mémoire.
"""
import os
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
COPY = ROOT / "target" / "mutants-services"
PS2 = "services/ps2/src/main.rs"
# Borne d'un scénario qui échoue par silence, en secondes.
DEADLINE_S = "40"

# (nom, fichier, texte d'origine, texte du mutant)
MUTANTS = [
    ("interruptions jamais liées au point de réception", PS2,
     'kernel(notification_bind(notification, ENDPOINT), b"binding");',
     ""),
    ("ligne du clavier jamais acquittée", PS2,
     'kernel(interrupt_ack(KEYBOARD_LINE), b"keyboard acknowledgement");',
     'kernel(interrupt_ack(MOUSE_LINE), b"keyboard acknowledgement");'),
    ("événements jamais rangés", PS2,
     "queued |= outbox.push(wire(event));",
     "queued |= false; let _ = wire(event);"),
    ("abonné jamais réveillé", PS2,
     "if queued && let Some(subscriber) = &subscriber {",
     "if false && queued && let Some(subscriber) = &subscriber {"),
    ("abonné jamais retenu", PS2,
     "*subscriber = Some(Subscriber { notification, bits });",
     "let _ = Subscriber { notification, bits };"),
    ("lecture jamais répondue", PS2,
     """            if let Some(handle) = received {
                let _ = handle_close(handle);
            }
            answer(words);""",
     """            if let Some(handle) = received {
                let _ = handle_close(handle);
            }
            let _ = (words, &answer);"""),
    ("aucune poignée acceptée", PS2,
     "buffer.accept(1);",
     "buffer.accept(0);"),
    ("dy pris pour dx", PS2,
     "dy: motion.dy,",
     "dy: motion.dx,"),
    ("ports de données et de commande échangés", PS2,
     "const DATA: u64 = 3;\nconst COMMAND: u64 = 4;",
     "const DATA: u64 = 4;\nconst COMMAND: u64 = 3;"),
    ("relâchement pris pour un appui", PS2,
     "transition: key.transition,",
     "transition: quartz_ps2::keyboard::Transition::Pressed,"),
]


def copy() -> None:
    """Copie neuve des sources ; le clone de Basalte est partagé."""
    for name in ["crates", "services", "scripts"]:
        shutil.rmtree(COPY / name, ignore_errors=True)
        shutil.copytree(ROOT / name, COPY / name, ignore=shutil.ignore_patterns("target"))
    for name in ["Cargo.toml", "Cargo.lock", "basalte.rev", "rust-toolchain.toml", "clippy.toml"]:
        shutil.copyfile(ROOT / name, COPY / name)
    link = COPY / "target" / "basalte"
    link.parent.mkdir(parents=True, exist_ok=True)
    if not link.is_symlink():
        link.symlink_to(ROOT / "target" / "basalte")


def scenario(log: pathlib.Path) -> bool | None:
    """Construit la copie et joue le scénario ; vrai s'il passe, `None` si
    la copie ne se construit pas."""
    environment = dict(os.environ, QUARTZ_ESSAI_DELAI=DEADLINE_S)
    with open(log, "wb") as out:
        built = subprocess.run(["scripts/services.sh", "pilotes"], cwd=COPY,
                               stdout=out, stderr=subprocess.STDOUT, check=False)
        if built.returncode != 0:
            return None
        played = subprocess.run(
            [sys.executable, "-I", "scripts/essai-pilotes.py",
             "target/essai/pilotes/esp", "target/essai/pilotes/travail"],
            cwd=COPY, stdout=out, stderr=subprocess.STDOUT, env=environment, check=False)
    return played.returncode == 0


def main() -> int:
    COPY.mkdir(parents=True, exist_ok=True)
    copy()
    if not scenario(COPY / "intact.log"):
        print(f"la copie intacte ne passe pas : {COPY / 'intact.log'}")
        return 1
    print("copie intacte : scénario vert", flush=True)
    survivors = 0
    for rank, (name, path, original, mutated) in enumerate(MUTANTS, 1):
        source = (ROOT / path).read_text()
        if source.count(original) != 1:
            print(f"mutant {rank} ({name}) : texte d'origine trouvé {source.count(original)} fois")
            return 1
        (COPY / path).write_text(source.replace(original, mutated))
        passed = scenario(COPY / f"mutant-{rank}.log")
        (COPY / path).write_text(source)
        # Un mutant qui ne se construit pas n'en est pas un : compté en défaut.
        survivors += passed is not False
        verdict = {False: "tué", True: "SURVIVANT", None: "NE SE CONSTRUIT PAS"}[passed]
        print(f"mutant {rank:2} {verdict:9} {name}", flush=True)
    print(f"{len(MUTANTS) - survivors} mutants tués sur {len(MUTANTS)}")
    return 1 if survivors else 0


if __name__ == "__main__":
    sys.exit(main())
