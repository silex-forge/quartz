//! Pilote PS/2 de Quartz, service de Basalte.
//!
//! Le manifeste lui donne, dans cet ordre, les deux ports du contrôleur
//! i8042 et les deux lignes d'interruption :
//!
//! ```text
//! caps = [ports:0x60+1, ports:0x64+1, irq:1, irq:12]
//! ```
//!
//! Toute la logique est dans `quartz-ps2` (mise en service bornée,
//! décodeurs, tri des octets) ; ce fichier ne fait que les appels au
//! noyau. Une erreur du contrôleur ou d'un appel finit le processus avec
//! un code non nul : son superviseur le relance.
//!
//! Les événements n'ont pas encore de consommateur (l'interface avec le
//! compositeur n'est pas arrêtée). Avec la fonctionnalité `trace`, chaque
//! événement est écrit dans le journal du noyau, pour les scénarios ; sans
//! elle rien n'est écrit : une frappe ne va jamais dans un journal.
#![no_std]
#![no_main]

use basalte_sys::{
    Error as SysError, clock_now, debug_write, interrupt_ack, interrupt_bind, ioports_read,
    ioports_write, notification_create, process_exit, spin_delay, wait,
};
use quartz_ps2::controller::{Devices, Error, Fault, Port};
use quartz_ps2::driver::{Driver, Event};
use quartz_ps2::mouse::Protocol;

/// Poignées de départ, dans l'ordre du manifeste.
const DATA: u64 = 2;
const COMMAND: u64 = 3;
const KEYBOARD_LINE: u64 = 4;
const MOUSE_LINE: u64 = 5;

const DATA_PORT: u64 = 0x60;
const COMMAND_PORT: u64 = 0x64;

/// Bits de la notification : un par ligne.
const KEYBOARD_BIT: u64 = 1;
const MOUSE_BIT: u64 = 2;

/// Silence au milieu d'un paquet de souris après lequel il est abandonné.
const SILENCE_NS: u64 = 100_000_000;
/// Attente entre deux essais du contrôleur.
const PAUSE_NS: u64 = 1_000_000;

/// Code de sortie : contrôleur refusé.
const EXIT_CONTROLLER: u64 = 2;
/// Code de sortie : appel au noyau refusé.
const EXIT_KERNEL: u64 = 3;

/// Les deux ports, par les poignées reçues.
struct Ports;

impl Port for Ports {
    fn status(&mut self) -> Result<u8, Fault> {
        ioports_read(COMMAND, COMMAND_PORT).map_err(|_| Fault)
    }

    fn data(&mut self) -> Result<u8, Fault> {
        ioports_read(DATA, DATA_PORT).map_err(|_| Fault)
    }

    fn write_data(&mut self, byte: u8) -> Result<(), Fault> {
        ioports_write(DATA, DATA_PORT, byte).map_err(|_| Fault)
    }

    fn write_command(&mut self, byte: u8) -> Result<(), Fault> {
        ioports_write(COMMAND, COMMAND_PORT, byte).map_err(|_| Fault)
    }

    fn pause(&mut self) {
        // Un refus ne ferait que raccourcir l'attente : le nombre d'essais
        // reste borné.
        let _ = spin_delay(PAUSE_NS);
    }
}

fn say(text: &[u8]) {
    // Sans journal, le service continue : il ne dépend pas d'être lu.
    let _ = debug_write(text);
}

fn fail(why: &[u8], code: u64) -> ! {
    say(b"ps2: FAILED ");
    say(why);
    say(b"\n");
    process_exit(code)
}

fn kernel<T>(result: Result<T, SysError>, why: &[u8]) -> T {
    match result {
        Ok(value) => value,
        Err(_) => fail(why, EXIT_KERNEL),
    }
}

fn controller<T>(result: Result<T, Error>) -> T {
    match result {
        Ok(value) => value,
        Err(Error::Port) => fail(b"port access refused", EXIT_CONTROLLER),
        Err(Error::Stuck) => fail(b"input buffer stuck", EXIT_CONTROLLER),
        Err(Error::Silent) => fail(b"controller silent", EXIT_CONTROLLER),
        Err(Error::Chatty) => fail(b"output buffer never empties", EXIT_CONTROLLER),
        Err(Error::SelfTest(_)) => fail(b"controller self-test", EXIT_CONTROLLER),
    }
}

fn announce(devices: Devices) {
    say(if devices.keyboard {
        b"ps2: keyboard ready (set 2)\n"
    } else {
        b"ps2: no keyboard\n"
    });
    say(match devices.mouse {
        Some(Protocol::Standard) => b"ps2: mouse ready (3 bytes)\n",
        Some(Protocol::Wheel) => b"ps2: mouse ready (wheel)\n",
        Some(Protocol::FiveButton) => b"ps2: mouse ready (wheel, 5 buttons)\n",
        None => b"ps2: no mouse\n",
    });
}

#[cfg(feature = "trace")]
mod trace {
    //! Une ligne par événement, pour les scénarios.
    use quartz_ps2::driver::Event;
    use quartz_ps2::keyboard::Transition;

    /// Marque lue par les contrôles d'une archive : ce binaire journalise
    /// les frappes, il n'est pas à livrer.
    #[used]
    static TEST_BUILD: [u8; 29] = *b"QUARTZ-TEST-BUILD: ps2 trace\n";

    struct Line {
        bytes: [u8; 80],
        len: usize,
    }

    impl Line {
        fn text(&mut self, text: &[u8]) {
            let end = self.len.saturating_add(text.len());
            if let Some(slot) = self.bytes.get_mut(self.len..end) {
                slot.copy_from_slice(text);
                self.len = end;
            }
        }

        fn hex(&mut self, value: u8) {
            const DIGITS: &[u8; 16] = b"0123456789abcdef";
            for nibble in [value >> 4, value & 15] {
                if let Some(digit) = DIGITS.get(usize::from(nibble)) {
                    self.text(&[*digit]);
                }
            }
        }

        fn signed(&mut self, value: i16) {
            self.text(if value < 0 { b"-" } else { b"+" });
            let mut rest = value.unsigned_abs();
            let mut digits = [b'0'; 5];
            for digit in digits.iter_mut().rev() {
                *digit = b'0'.saturating_add(u8::try_from(rest % 10).unwrap_or(0));
                rest /= 10;
            }
            let first = digits.iter().position(|&digit| digit != b'0').unwrap_or(4);
            self.text(digits.get(first..).unwrap_or(b"0"));
        }
    }

    pub fn event(event: Event) {
        let mut line = Line {
            bytes: [0; 80],
            len: 0,
        };
        match event {
            Event::Key(key) => {
                line.text(b"ps2: key ");
                line.hex(key.key.usage());
                line.text(match key.transition {
                    Transition::Pressed => b" pressed",
                    Transition::Repeated => b" repeated",
                    Transition::Released => b" released",
                });
            }
            Event::KeyboardLost => line.text(b"ps2: keyboard state lost"),
            Event::Mouse(motion) => {
                line.text(b"ps2: mouse dx ");
                line.signed(motion.dx);
                line.text(b" dy ");
                line.signed(motion.dy);
                line.text(b" wheel ");
                line.signed(i16::from(motion.wheel));
                line.text(b" buttons ");
                line.hex(motion.buttons.bits());
            }
        }
        line.text(b"\n");
        super::say(line.bytes.get(..line.len).unwrap_or(b"ps2: ?\n"));
    }
}

fn publish(event: Event) {
    #[cfg(feature = "trace")]
    trace::event(event);
    #[cfg(not(feature = "trace"))]
    let _ = event;
}

// Le point d'entrée que `basalte-sys` appelle doit garder son nom : c'est
// le seul attribut `unsafe` du service.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "C" fn basalte_main(_: u64, _: u64) -> ! {
    let mut ports = Ports;
    let (mut driver, devices) = controller(Driver::start(&mut ports));
    let notification = kernel(notification_create(), b"notification");
    if devices.keyboard {
        kernel(
            interrupt_bind(KEYBOARD_LINE, notification, KEYBOARD_BIT),
            b"keyboard line",
        );
    }
    if devices.mouse.is_some() {
        kernel(
            interrupt_bind(MOUSE_LINE, notification, MOUSE_BIT),
            b"mouse line",
        );
    }
    announce(devices);

    // Vrai quand le dernier passage a pu laisser des octets : pas d'attente.
    let mut more = false;
    loop {
        let deadline = if more {
            0
        } else if driver.mouse_in_packet() {
            kernel(clock_now(0), b"clock").saturating_add(SILENCE_NS)
        } else {
            u64::MAX
        };
        let bits = match wait(notification, deadline) {
            Ok(bits) => bits,
            Err(SysError::WouldBlock) if more => 0,
            Err(SysError::TimedOut) => {
                driver.silence();
                continue;
            }
            Err(_) => fail(b"wait", EXIT_KERNEL),
        };
        more = controller(driver.pump(&mut ports, &mut publish));
        // Les lignes sont acquittées après la lecture : un octet arrivé
        // entre-temps relève la notification.
        if bits & KEYBOARD_BIT != 0 {
            kernel(interrupt_ack(KEYBOARD_LINE), b"keyboard acknowledgement");
        }
        if bits & MOUSE_BIT != 0 {
            kernel(interrupt_ack(MOUSE_LINE), b"mouse acknowledgement");
        }
    }
}
