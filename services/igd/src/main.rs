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
//! Livré, ce pilote n'écrit ni dans les registres, ni dans la table d'adresses, ni
//! dans la configuration de la carte : le gestionnaire ne prête
//! d'une carte allumée que quinze pages de registres, sans droit d'écriture ;
//! ce service les projette en lecture, et `quartz_igd` ne connaît que
//! [`Registers::read`]. Ni table d'adresses, ni mémoire volée, ni part DMA,
//! ni interruption ne lui sont confiées. La promesse s'arrête là : le reste
//! de la machine n'est pas immobile (la console du noyau, par exemple, peint
//! ces lignes dans l'image du micrologiciel tant que personne ne l'a prise).
//!
//! Deux constructions d'essai, jamais livrées, reprennent ensuite l'écran : le
//! temps d'une mire (`essai-reprise`), ou pour les images du compositeur
//! (`essai-bascule`, avec `receive`). Tout ce qui écrit est dans
//! `takeover.rs`.
//!
//! **Le journal est privé, à ne pas publier brut** : il dit la définition et
//! les durées de la dalle. Les bases physiques de la mémoire volée y sont
//! masquées, sauf dans une construction d'essai (`essai-adresses`).
#![no_std]
#![no_main]

#[cfg(feature = "essai-revocation")]
#[allow(unsafe_code)]
mod revocation;
#[cfg(feature = "essai-reprise")]
mod takeover;

use basalte_manifest::Cap;
use basalte_sys::{ACCESS_READ, clock_now, handle_close, process_exit};
use quartz_igd::{Clock, Outcome, Pipe, Reading, Registers, Tape, survey};
use quartz_rt::device::Region;
use quartz_rt::{
    Buffer, Line, REGISTRY_TIMEOUT_NS, Say, ScreenLink, kernel_why, pause, place, say,
};
use quartz_wire::registry::{self, Claim, DISPLAY_RUNS};

/// Classe des cartes graphiques compatibles VGA.
const CLASS_VGA: u32 = 0x03_00_00;
/// Où les registres sont projetés.
const REGISTERS_VA: u64 = 376 << 30;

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

/// Les pages de registres prêtées, projetées en lecture à leur décalage
/// dans le BAR, et l'horloge.
struct Card([Option<(Region, u64)>; DISPLAY_RUNS.len()]);

impl Registers for Card {
    /// Un registre d'une page qui n'est pas prêtée se lit tout à un, sans
    /// que la carte soit touchée.
    fn read(&mut self, offset: u32) -> u32 {
        #[cfg(feature = "essai-carte-feinte")]
        return quartz_igd::feigned::Feigned(clock_now(0).unwrap_or(0)).read(offset);
        #[cfg(not(feature = "essai-carte-feinte"))]
        self.0
            .iter()
            .flatten()
            .zip(DISPLAY_RUNS)
            .find_map(|((region, _), (first, _))| {
                let within = u64::from(offset).checked_sub(u64::from(first) << 12)?;
                (within < region.bytes()).then(|| region.read32(within))
            })
            .unwrap_or(u32::MAX)
    }
}

impl Card {
    /// Rend toutes les pages.
    fn release(self) {
        for (region, handle) in self.0.into_iter().flatten() {
            region.release(handle);
        }
    }
}

impl Clock for Card {
    fn now(&mut self) -> Option<u64> {
        clock_now(0).ok()
    }

    fn pause(&mut self, ns: u64) -> bool {
        pause(ns).is_ok()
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

    /// Écrit pour de vrai dans les registres projetés comme le service les
    /// projette : le processeur doit refuser, par une faute de page qui
    /// termine ce processus. Passée, le service ne se termine jamais : sa
    /// fin, qu'`init` annonce, est la preuve de la faute. Le dernier geste de cette construction, sur la
    /// carte simulée du scénario seulement.
    #[allow(unsafe_code)]
    pub fn write_register() -> ! {
        say(b"igd: trial: writing a register through the lent mapping\n");
        let [(first, _), ..] = super::DISPLAY_RUNS;
        let run = REGISTERS_VA.saturating_add(u64::from(first) << 12);
        if let Ok(address) = usize::try_from(run) {
            // SAFETY: l'adresse est alignée et projetée par ce service, sans
            // droit d'écriture ; aucune référence Rust ne la vise. Si la
            // projection s'écrivait, seul un registre de la carte simulée
            // changerait.
            unsafe { core::ptr::with_exposed_provenance_mut::<u32>(address).write_volatile(0) }
        }
        say(b"igd: trial: register write PASSED\n");
        quartz_rt::mute(super::EXIT_KERNEL)
    }

    /// Demande une projection en écriture ; rien n'est écrit si elle est
    /// accordée.
    pub fn write_mapping(handle: u64) {
        let asked = Region::map(handle, REGISTERS_VA, 1, ACCESS_READ | ACCESS_WRITE);
        say(match asked {
            Ok(region) => {
                let _ = region.unmap();
                b"igd: trial: write mapping GRANTED\n" as &[u8]
            }
            Err(_) => b"igd: trial: write mapping refused by the kernel\n",
        });
    }
}

/// Marque lue dans l'image de démarrage : cette construction, qui écrit les
/// bases physiques au journal, n'est pas livrable.
#[cfg(feature = "essai-adresses")]
#[used]
static TEST_BUILD: [u8; 38] = *b"QUARTZ-TEST-BUILD: igd essai-adresses\n";

/// Vrai : les bases physiques vont au journal.
const BASES: bool = cfg!(feature = "essai-adresses");

/// Réclame la carte et projette ses registres ; `None`, la raison au
/// journal : rien à examiner.
fn claim(link: &mut ScreenLink<'_>) -> Option<(Claim, Card)> {
    let refused = |why| {
        Line::new()
            .text(b"igd: card not examined (")
            .text(why)
            .text(b")")
            .say();
        None
    };
    #[cfg(feature = "essai-insistance")]
    revocation::claiming();
    let claimed = registry::claim(link, CLASS_VGA, 0, 0);
    #[cfg(feature = "essai-insistance")]
    revocation::claimed();
    let claim = match claimed {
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
    let mut card = Card([const { None }; DISPLAY_RUNS.len()]);
    for ((slot, rank), (first, pages)) in card.0.iter_mut().zip(0..).zip(DISPLAY_RUNS) {
        let Ok(handle) = registry::take_display(link, &claim, rank) else {
            card.release();
            return refused(b"registers refused by the device manager");
        };
        #[cfg(feature = "essai-ecriture")]
        if rank == 0 {
            trial::write_mapping(handle);
        }
        let va = REGISTERS_VA.saturating_add(u64::from(first) << 12);
        let Ok(region) = Region::map(handle, va, u64::from(pages), ACCESS_READ) else {
            let _ = handle_close(handle);
            card.release();
            return refused(b"registers not mapped");
        };
        *slot = Some((region, handle));
    }
    // L'écran se demande à sa porte ; sans elle, le registre des cartes refuse
    // tout ce qui suit.
    #[cfg(any(feature = "essai-reprise", feature = "essai-revocation"))]
    if let Ok(door) = registry::take(link, &claim, registry::What::Screen) {
        link.endpoint = door;
    }
    Some((claim, card))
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
fn registers(tape: &Tape) {
    let mut pending: Option<(Option<Pipe>, u32, Line)> = None;
    tape.tell(&mut |reading: Reading| {
        let Reading {
            pipe, plane, name, ..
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
        let line = line.text(b" ").text(name).text(b"=0x");
        let line = reading.digits(BASES).into_iter().fold(line, Line::text);
        pending = Some((pipe, plane, line));
    });
    pending.into_iter().for_each(|(.., line)| tell(line));
}

/// Écrit au journal ce que l'examen a trouvé et ce qu'une reprise ferait.
fn report(outcome: &Outcome) {
    if !outcome.steady {
        say(b"igd: card changed while examined: registers above not to be relied on\n");
        let _ = pause(LINE_NS);
    }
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
            // Où elle est ne se dit que par les registres, masqués.
            Line::new()
                .text(b"igd: stolen memory where expected, ")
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
    #[cfg(feature = "essai-bascule")]
    let Some(endpoint) = block.handle(Cap::Receive).map(u64::from) else {
        fail(b"no receive capability")
    };
    let mut link = ScreenLink {
        endpoint: manager,
        buffer: &mut buffer,
        timeout: Some(REGISTRY_TIMEOUT_NS),
    };
    if let Some((claim, mut card)) = claim(&mut link) {
        place(Line::new().text(b"igd: card at "), claim.address)
            .text(b", dry run, registers lent read-only")
            .say();
        // Tout est lu avant d'être dit : une ligne attend le journal.
        let outcome = survey(&mut card);
        registers(&outcome.tape);
        report(&outcome);
        say(b"igd: dry run finished, card not written by this driver\n");
        #[cfg(feature = "essai-ecriture")]
        {
            // Gardés : la projection doit être là.
            let _kept = card;
            trial::write_register()
        }
        #[cfg(all(feature = "essai-bascule", not(feature = "essai-ecriture")))]
        takeover::run(&mut link, endpoint, claim, card, &outcome);
        #[cfg(all(
            feature = "essai-reprise",
            not(any(feature = "essai-ecriture", feature = "essai-bascule"))
        ))]
        takeover::run(&mut link, claim, card, &outcome);
        #[cfg(not(any(feature = "essai-ecriture", feature = "essai-reprise")))]
        card.release();
        #[cfg(all(
            feature = "essai-revocation",
            not(any(feature = "essai-ecriture", feature = "essai-reprise"))
        ))]
        revocation::run(&mut link, manager, &claim);
    }
    #[cfg(feature = "essai-bascule")]
    takeover::refuse(&mut link, endpoint, None);
    // Une fin normale : `init` ne relance pas.
    #[cfg(not(feature = "essai-bascule"))]
    process_exit(0)
}
