//! Pilote PS/2 de Quartz, service de Basalte.
//!
//! Le manifeste lui donne, dans cet ordre, son point de réception, les
//! deux ports du contrôleur i8042 et les deux lignes d'interruption :
//!
//! ```text
//! caps = [receive, ports:0x60+1, ports:0x64+1, irq:1, irq:12]
//! ```
//!
//! Toute la logique est ailleurs : `quartz-ps2` (mise en service bornée,
//! décodeurs, tri des octets) et `quartz-wire` (file bornée des
//! événements, abonné, demandes). Ce fichier ne fait que les appels au
//! noyau. Une erreur du contrôleur ou d'un appel finit le processus avec
//! un code non nul : son superviseur le relance.
//!
//! Le pilote n'attend jamais son client : il répond aussitôt à chaque
//! appel, lève une notification quand il range un événement, et sert le
//! contrôleur avant tout appel. Rien n'est écrit au journal d'une frappe.
#![no_std]
#![no_main]

use basalte_sys::{
    Error as SysError, INFO_NOTIFICATION, clock_now, handle_close, interrupt_ack, interrupt_bind,
    ioports_read, ioports_write, message_info, notification_bind, notification_create, notify,
    process_exit, receive, reply, spin_delay,
};
use quartz_ps2::controller::{Devices, Error, Fault, Port};
use quartz_ps2::driver::{Driver, Event};
use quartz_ps2::mouse::Protocol;
use quartz_rt::{Buffer, say};
use quartz_wire::Call;
use quartz_wire::input::{self, Outbox, Presence, Served};

/// Poignées de départ, dans l'ordre du manifeste.
const ENDPOINT: u64 = 2;
const DATA: u64 = 3;
const COMMAND: u64 = 4;
const KEYBOARD_LINE: u64 = 5;
const MOUSE_LINE: u64 = 6;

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
/// Code de sortie : appel au noyau refusé. Ce n'est pas le code définitif
/// de Basalte (3) : le superviseur relance.
const EXIT_KERNEL: u64 = 4;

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
        // Une attente refusée raccourcirait chaque essai : le service
        // s'arrête plutôt que de conclure trop tôt à un silence.
        kernel(spin_delay(PAUSE_NS), b"delay");
    }
}

fn fail(why: &'static [u8], code: u64) -> ! {
    say(b"ps2: FAILED ");
    say(why);
    say(b"\n");
    process_exit(code)
}

fn kernel<T>(result: Result<T, SysError>, why: &'static [u8]) -> T {
    match result {
        Ok(value) => value,
        Err(_) => fail(why, EXIT_KERNEL),
    }
}

/// Pourquoi le contrôleur est refusé, pour le journal.
fn reason(error: Error) -> &'static [u8] {
    match error {
        Error::Port => b"port access refused",
        Error::Stuck => b"input buffer stuck",
        Error::Silent => b"controller silent",
        Error::Chatty => b"output buffer never empties",
        Error::SelfTest(_) => b"controller self-test",
    }
}

fn controller<T>(result: Result<T, Error>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => fail(reason(error), EXIT_CONTROLLER),
    }
}

/// Machine sans contrôleur i8042 qui réponde : le pilote reste en vie et
/// dit « rien de présent » à son abonné, qui l'apprend par le protocole et
/// non par un appel qui échoue. Mourir ne servirait à rien : le
/// superviseur relancerait cinq fois le même constat.
fn serve_nothing(error: Error, mut buffer: Buffer) -> ! {
    say(b"ps2: no controller (");
    say(reason(error));
    say(b"), serving no device\n");
    let mut outbox = Outbox::new();
    outbox.set_presence(Presence::NONE);
    let mut subscriber: Option<Subscriber> = None;
    loop {
        buffer.accept(1);
        match receive(ENDPOINT, u64::MAX) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => {}
            Ok(message) => {
                let call = Call::from_info(message.label, message.info, message.words);
                serve(&mut outbox, &mut subscriber, &buffer, &call);
            }
            Err(_) => fail(b"receive", EXIT_KERNEL),
        }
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

/// L'événement du pilote, dans le vocabulaire du protocole.
fn wire(event: Event) -> input::Event {
    match event {
        Event::Key(key) => input::Event::Key {
            usage: key.key.usage(),
            transition: key.transition,
        },
        Event::KeyboardLost => input::Event::Lost,
        Event::Mouse(motion) => input::Event::Pointer {
            dx: motion.dx,
            dy: motion.dy,
            wheel: motion.wheel,
            buttons: motion.buttons.bits(),
        },
    }
}

#[cfg(feature = "essai-mort")]
mod death {
    //! Pour le scénario de relance : le pilote meurt une fois, à la
    //! première touche F12 enfoncée.
    use quartz_ps2::driver::Event;
    use quartz_ps2::keyboard::Transition;

    /// Marque lue par les contrôles d'une archive : ce binaire meurt sur
    /// commande, il n'est pas à livrer.
    #[used]
    static TEST_BUILD: [u8; 34] = *b"QUARTZ-TEST-BUILD: ps2 essai-mort\n";

    /// Usage HID de F12.
    const F12: u8 = 0x45;

    pub fn check(event: Event, restarts: u64) {
        if let Event::Key(key) = event
            && restarts == 0
            && key.key.usage() == F12
            && key.transition == Transition::Pressed
        {
            super::fail(b"killed by the scenario", 7);
        }
    }
}

/// L'abonné : sa notification et les bits à y lever.
struct Subscriber {
    notification: u64,
    bits: u64,
}

/// Sert un appel : répond toujours, aussitôt.
fn serve(outbox: &mut Outbox, subscriber: &mut Option<Subscriber>, buffer: &Buffer, call: &Call) {
    // Une poignée au plus est acceptée par message.
    let received = (call.handles > 0).then(|| buffer.received());
    let answer = |words| {
        // Un appelant mort entre-temps n'attend plus de réponse.
        let _ = reply(message_info(0, 0, input::LABEL, false), words);
    };
    match outbox.serve(call) {
        Served::Reply(words) => {
            if let Some(handle) = received {
                let _ = handle_close(handle);
            }
            answer(words);
        }
        Served::Subscribed { reply: words, bits } => {
            if let Some(old) = subscriber.take() {
                let _ = handle_close(old.notification);
            }
            answer(words);
            if let Some(notification) = received {
                // Une poignée qui n'est pas une notification ne réveille
                // personne : l'abonné ne nuit qu'à lui-même.
                let _ = notify(notification, bits);
                *subscriber = Some(Subscriber { notification, bits });
            }
        }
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
        fail(b"no message buffer", EXIT_KERNEL)
    };
    buffer.open_log();
    #[cfg(feature = "essai-mort")]
    let restarts = basalte_manifest::StartWord::decode(word).restarts;

    let mut ports = Ports;
    let (mut driver, devices) = match Driver::start(&mut ports) {
        Ok(started) => started,
        // Un port refusé par le noyau est une erreur du manifeste.
        Err(Error::Port) => fail(reason(Error::Port), EXIT_KERNEL),
        Err(error) => serve_nothing(error, buffer),
    };
    let notification = kernel(notification_create(), b"notification");
    // Les interruptions arrivent par le point de réception, avant tout
    // appel en file.
    kernel(notification_bind(notification, ENDPOINT), b"binding");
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

    let mut outbox = Outbox::new();
    outbox.set_presence(Presence {
        keyboard: devices.keyboard,
        pointer: devices.mouse.is_some(),
    });
    let mut subscriber: Option<Subscriber> = None;
    // Vrai quand le dernier passage a pu laisser des octets : pas d'attente.
    // Vrai d'abord : un octet arrivé avant la liaison des lignes n'a levé
    // aucune interruption, le contrôleur est vidé une fois sans attendre.
    let mut more = true;
    loop {
        let deadline = if more {
            0
        } else if driver.mouse_in_packet() {
            kernel(clock_now(0), b"clock").saturating_add(SILENCE_NS)
        } else {
            u64::MAX
        };
        buffer.accept(1);
        let lines = match receive(ENDPOINT, deadline) {
            Ok(message) if message.info & INFO_NOTIFICATION != 0 => message.label,
            Ok(message) => {
                let call = Call::from_info(message.label, message.info, message.words);
                serve(&mut outbox, &mut subscriber, &buffer, &call);
                0
            }
            Err(SysError::WouldBlock) if more => 0,
            Err(SysError::TimedOut) => {
                driver.silence();
                continue;
            }
            Err(_) => fail(b"receive", EXIT_KERNEL),
        };
        // Un appel ne retarde jamais le contrôleur : un passage par tour
        // tant qu'il reste des octets, quel que soit ce qui a été reçu.
        if lines != 0 || more {
            let mut queued = false;
            more = controller(driver.pump(&mut ports, &mut |event| {
                #[cfg(feature = "essai-mort")]
                death::check(event, restarts);
                queued |= outbox.push(wire(event));
            }));
            if queued && let Some(subscriber) = &subscriber {
                let _ = notify(subscriber.notification, subscriber.bits);
            }
        }
        // Les lignes sont acquittées après la lecture : un octet arrivé
        // entre-temps relève la notification.
        if lines & KEYBOARD_BIT != 0 {
            kernel(interrupt_ack(KEYBOARD_LINE), b"keyboard acknowledgement");
        }
        if lines & MOUSE_BIT != 0 {
            kernel(interrupt_ack(MOUSE_LINE), b"mouse acknowledgement");
        }
    }
}
