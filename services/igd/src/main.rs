//! Examen des cartes d'affichage Intel intégrées (8086:7d55 et 8086:7d51),
//! service de Basalte.
//!
//! ```text
//! caps = [registry:0x02030000, log]
//! ```
//!
//! **Un passage à blanc, en lecture seule** : il lit l'écran que le
//! micrologiciel UEFI a allumé, écrit au journal ce que disent les registres
//! et ce qu'une reprise de l'écran ferait, puis se termine. Il ne sert
//! personne : l'écran reste au tampon du micrologiciel.
//!
//! Rien ne peut être écrit dans la carte d'ici : le gestionnaire ne prête
//! d'une carte allumée que ses registres, sans droit d'écriture ; ce service
//! les projette en lecture, et `quartz_igd` ne connaît que
//! [`Registers::read`]. Ni table d'adresses, ni mémoire volée, ni part DMA,
//! ni interruption ne lui sont confiées.
#![no_std]
#![no_main]

use basalte_manifest::Cap;
use basalte_sys::{ACCESS_READ, clock_now, handle_close, process_exit};
use quartz_igd::{Clock, Outcome, Pipe, Reading, Registers, dump, survey};
use quartz_rt::device::{PAGE, Region};
use quartz_rt::{
    Buffer, Line, REGISTRY_TIMEOUT_NS, Say, ScreenLink, kernel_why, pause, place, say,
};
use quartz_wire::registry::{self, What};

/// Classe des cartes graphiques compatibles VGA.
const CLASS_VGA: u32 = 0x03_00_00;
/// Où les registres sont projetés.
const REGISTERS_VA: u64 = 376 << 30;
/// Ce qui en est projeté : tous ceux de `quartz_igd::regs`. Le gestionnaire
/// ne prête pas plus d'une carte allumée.
const REGISTERS_BYTES: u64 = 2 << 20;

/// Attente après chaque ligne : le compte rendu d'une carte à quatre écrans
/// dépasse ce qu'un journal accepte d'un coup (4 Kio, puis 2 par seconde).
const LINE_NS: u64 = 75_000_000;
/// Longueur au-delà de laquelle un registre de plus commence une ligne.
const LINE_FULL: usize = 85;

/// Codes de sortie, comme les autres pilotes.
const EXIT_KERNEL: u64 = 4;

fn fail(why: &'static [u8]) -> ! {
    say(b"igd: FAILED ");
    say(why);
    say(b"\n");
    process_exit(EXIT_KERNEL)
}

/// Les registres de la carte, projetés en lecture, et l'horloge.
struct Card(Region);

impl Registers for Card {
    fn read(&mut self, offset: u32) -> u32 {
        self.0.read32(u64::from(offset))
    }
}

impl Clock for Card {
    fn now(&mut self) -> Option<u64> {
        clock_now(0).ok()
    }

    fn pause(&mut self, ns: u64) {
        let _ = pause(ns);
    }
}

#[cfg(feature = "essai-ecriture")]
mod trial {
    //! La preuve par le noyau que les registres prêtés ne s'écrivent pas.

    use super::{REGISTERS_VA, Region, say};
    use basalte_sys::{ACCESS_READ, ACCESS_WRITE};

    /// Marque lue dans l'image de démarrage : cette construction n'est pas
    /// livrable.
    #[used]
    static TEST_BUILD: [u8; 38] = *b"QUARTZ-TEST-BUILD: igd essai-ecriture\n";

    /// Demande une projection en écriture ; rien n'est écrit si elle est
    /// accordée.
    pub fn write_mapping(handle: u64) {
        let asked = Region::map(handle, REGISTERS_VA, 1, ACCESS_READ | ACCESS_WRITE);
        say(match asked {
            Ok(region) => {
                region.unmap();
                b"igd: trial: write mapping GRANTED\n" as &[u8]
            }
            Err(_) => b"igd: trial: write mapping refused by the kernel\n",
        });
    }
}

/// Réclame la carte et projette ses registres ; `None`, la raison au
/// journal : rien à examiner.
fn claim(link: &mut ScreenLink<'_>) -> Option<(u16, Card, u64)> {
    let refused = |why| {
        Line::new()
            .text(b"igd: card not examined (")
            .text(why)
            .text(b")")
            .say();
        None
    };
    let claim = match registry::claim(link, CLASS_VGA, 0, 0) {
        Ok(Some(claim)) => claim,
        Ok(None) => {
            say(b"igd: no supported card\n");
            return None;
        }
        Err(registry::Error::Link(error)) => {
            Line::new()
                .text(b"igd: device manager does not answer (")
                .text(kernel_why(error))
                .text(b")")
                .say();
            return None;
        }
        Err(_) => return refused(b"refused by the device manager"),
    };
    if claim.registers < REGISTERS_BYTES {
        return refused(b"registers too short");
    }
    let Ok(handle) = registry::take(link, &claim, What::Registers) else {
        return refused(b"registers refused by the device manager");
    };
    #[cfg(feature = "essai-ecriture")]
    trial::write_mapping(handle);
    match Region::map(handle, REGISTERS_VA, REGISTERS_BYTES / PAGE, ACCESS_READ) {
        Ok(region) => Some((claim.address, Card(region), handle)),
        Err(_) => {
            let _ = handle_close(handle);
            refused(b"registers not mapped")
        }
    }
}

fn wide(line: Line, value: u64) -> Line {
    let bytes = value.to_be_bytes();
    let first = bytes.iter().position(|byte| *byte != 0).unwrap_or(7);
    bytes
        .iter()
        .skip(first)
        .fold(line.text(b"0x"), |line, byte| line.hex(*byte))
}

fn word(line: Line, value: u32) -> Line {
    value
        .to_be_bytes()
        .iter()
        .fold(line.text(b"0x"), |line, byte| line.hex(*byte))
}

const fn letter(pipe: Pipe) -> &'static [u8] {
    match pipe {
        Pipe::A => b"A",
        Pipe::B => b"B",
        Pipe::C => b"C",
        Pipe::D => b"D",
    }
}

/// Écrit la ligne, puis laisse au journal le temps de l'accepter.
fn tell(line: Line) {
    line.say();
    let _ = pause(LINE_NS);
}

/// Écrit au journal les registres lus, sous les noms de `releve.py`.
fn registers(card: &mut Card) {
    let mut pending: Option<(Option<Pipe>, u32, Line)> = None;
    dump(card, &mut |reading: Reading| {
        let Reading {
            pipe,
            plane,
            name,
            value,
        } = reading;
        let line = match pending.take() {
            Some((p, n, line)) if p == pipe && n == plane && line.bytes().len() < LINE_FULL => line,
            previous => {
                previous.into_iter().for_each(|(.., line)| tell(line));
                let line = Line::new().text(b"igd:");
                let line = match pipe {
                    Some(pipe) => line.text(b" pipe ").text(letter(pipe)),
                    None => line,
                };
                match plane {
                    0 => line,
                    _ => line.text(b" plane ").decimal(u64::from(plane)),
                }
            }
        };
        let line = word(line.text(b" ").text(name).text(b"="), value);
        pending = Some((pipe, plane, line));
    });
    pending.into_iter().for_each(|(.., line)| tell(line));
}

/// Écrit au journal ce que l'examen a trouvé et ce qu'une reprise ferait.
fn report(outcome: &Outcome) {
    tell(match outcome.firmware {
        Ok(screen) => {
            let line = Line::new()
                .text(b"igd: screen on pipe ")
                .text(letter(screen.pipe))
                .text(b", ")
                .decimal(u64::from(screen.width))
                .text(b"x")
                .decimal(u64::from(screen.height))
                .text(b", XRGB 8888 linear, stride ")
                .decimal(u64::from(screen.stride))
                .text(b", image at ");
            word(line, screen.surface)
                .text(b", display step ")
                .decimal(u64::from(screen.step))
        }
        Err(why) => Line::new()
            .text(b"igd: screen not understood (")
            .text(why.why())
            .text(b")"),
    });
    if let Some(refreshed) = outcome.refreshed {
        tell(
            Line::new()
                .text(b"igd: ")
                .decimal(u64::from(refreshed.frames))
                .text(b" refreshes in ")
                .decimal(refreshed.ns / 1_000_000)
                .text(b" ms"),
        );
    }
    tell(match outcome.stolen {
        Ok(stolen) => {
            let line = wide(
                Line::new().text(b"igd: stolen memory: table "),
                stolen.table,
            );
            wide(line.text(b", data "), stolen.data)
                .text(b", ")
                .decimal(stolen.bytes >> 20)
                .text(b" MiB usable")
        }
        Err(why) => Line::new()
            .text(b"igd: stolen memory not understood (")
            .text(why.why())
            .text(b")"),
    });
    match outcome.verdict {
        Ok(plan) => {
            let [one, two] = plan.images;
            let line = Line::new()
                .text(b"igd: would write table entries ")
                .decimal(u64::from(plan.first))
                .text(b" to ")
                .decimal(u64::from(plan.first.saturating_add(plan.count)).saturating_sub(1))
                .text(b", two images of ")
                .decimal(u64::from(plan.pages))
                .text(b" pages at ");
            tell(word(word(line, one).text(b" and "), two));
            say(b"igd: verdict: registers allow a takeover (address table not read)\n");
        }
        Err(why) => Line::new()
            .text(b"igd: verdict: would abstain (")
            .text(why.why())
            .text(b")")
            .say(),
    }
}

// Le point d'entrée que `basalte-sys` appelle doit garder son nom, et le
// tampon de messages se prend au mot de départ : ce sont les deux seuls
// `unsafe` du service.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64, _: u64) -> ! {
    // SAFETY: `word` est le mot de départ donné par `init` à ce fil, le
    // fil initial ; aucun autre `Buffer` n'est construit.
    let Some(mut buffer) = (unsafe { Buffer::new(word) }) else {
        fail(b"no message buffer")
    };
    buffer.open_log();
    let Some(block) = buffer.start_block() else {
        fail(b"start block")
    };
    let manager = block
        .find(|cap| matches!(cap, Cap::Registry(..)))
        .and_then(|grant| grant.handle)
        .map(u64::from);
    let Some(manager) = manager else {
        fail(b"no registry capability")
    };
    let mut link = ScreenLink {
        endpoint: manager,
        buffer: &mut buffer,
        timeout: Some(REGISTRY_TIMEOUT_NS),
    };
    if let Some((address, mut card, handle)) = claim(&mut link) {
        place(Line::new().text(b"igd: card at "), address)
            .text(b", dry run, registers lent read-only")
            .say();
        registers(&mut card);
        report(&survey(&mut card));
        card.0.unmap();
        let _ = handle_close(handle);
        say(b"igd: dry run finished, nothing written\n");
    }
    // Une fin normale : `init` ne relance pas.
    process_exit(0)
}
