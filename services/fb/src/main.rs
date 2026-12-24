//! Pilote du tampon d'écran de Quartz, service de Basalte.
//!
//! Le manifeste lui donne, dans cet ordre, son point de réception et le
//! tampon d'écran cédé par le noyau :
//!
//! ```text
//! caps = [receive, framebuffer]
//! ```
//!
//! Il ne dessine rien et ne projette pas le tampon. Il le confie au
//! compositeur, et à lui seul (`quartz_wire::screen`) : le premier
//! appelant qui le demande reçoit un double de la mémoire du tampon,
//! réduit à lire, écrire et projeter ; tout autre est refusé. La géométrie
//! vient du bloc de départ écrit par `init`, vérifiée contre la taille
//! réelle de la mémoire reçue avant d'être annoncée.
//!
//! Confier le tampon demande que la poignée reçue du noyau porte le droit
//! `TRANSFER`. Sans lui (Basalte 0.7.6 ne le donne pas : exigence QB-15),
//! le pilote le dit au journal et répond qu'il n'a pas d'écran à offrir.
#![no_std]
#![no_main]

use basalte_sys::{
    Error, Rights, handle_close, handle_duplicate, handle_info, message_info, process_exit,
    receive, reply,
};
use quartz_fb::{Geometry, RawFormat, RawMode};
use quartz_rt::{Buffer, Line, Say, rights, say};
use quartz_wire::screen::{self, Mode, Offer, Served};
use quartz_wire::{Call, Words};

/// Poignées de départ, dans l'ordre du manifeste.
const ENDPOINT: u64 = 2;
const FRAMEBUFFER: u64 = 3;

/// Format du bloc de départ de Basalte : octets bleu, vert, rouge.
const BASALTE_BGR: u32 = 1;

/// Code de sortie : appel au noyau refusé (le superviseur relance).
const EXIT_KERNEL: u64 = 4;

fn fail(why: &'static [u8]) -> ! {
    say(b"fb: FAILED ");
    say(why);
    say(b"\n");
    process_exit(EXIT_KERNEL)
}

/// Le mode de l'écran reçu, s'il y en a un et s'il tient tout entier dans
/// la mémoire reçue.
fn mode(buffer: &Buffer) -> Option<Mode> {
    let announced = buffer.start_block()?.framebuffer?;
    let bytes = handle_info(FRAMEBUFFER, 0).ok()?.bytes;
    let mode = Mode {
        width: announced.width,
        height: announced.height,
        // Basalte compte le pas en pixels de 32 bits.
        stride: announced.stride.checked_mul(4)?,
        bgr: announced.format == BASALTE_BGR,
    };
    Geometry::new(&RawMode {
        width: mode.width,
        height: mode.height,
        stride: mode.stride,
        bytes,
        format: if mode.bgr {
            RawFormat::Bgrx
        } else {
            RawFormat::Rgbx
        },
    })
    .ok()?;
    Some(mode)
}

/// La poignée reçue permet-elle d'en confier un double par message ?
fn transferable() -> bool {
    let needed = rights(Rights::DUPLICATE.union(Rights::TRANSFER));
    handle_info(FRAMEBUFFER, 0).is_ok_and(|info| info.word >> 8 & needed == needed)
}

fn answer(handles: u64, words: Words) -> Result<(), Error> {
    reply(message_info(0, handles, screen::LABEL, false), words)
}

/// Confie le tampon à l'appelant en cours : un double, que la réponse
/// emporte.
fn grant(buffer: &mut Buffer, words: Words) {
    let granted = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
    let Ok(double) = handle_duplicate(FRAMEBUFFER, rights(granted.union(Rights::TRANSFER)), 0, 0)
    else {
        let _ = answer(0, [screen::STATUS_NO_SCREEN, 0, 0, 0]);
        return;
    };
    buffer.attach(double, granted);
    if answer(1, words).is_err() {
        // Tout ou rien : le double n'est pas parti. Un appelant qui
        // n'accepte pas de poignée attend encore sa réponse.
        let _ = handle_close(double);
        let _ = answer(0, [screen::STATUS_BAD_REQUEST, 0, 0, 0]);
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
    let mode = mode(&buffer).filter(|mode| {
        let size = Line::new()
            .text(b"fb: screen ")
            .decimal(u64::from(mode.width))
            .text(b"x")
            .decimal(u64::from(mode.height));
        let offered = transferable();
        if offered {
            size.text(b" ready").say();
        } else {
            // Rien à confier : une réponse ne peut pas emporter la mémoire.
            size.text(b" held but not transferable (no TRANSFER right from the kernel)")
                .say();
        }
        offered
    });
    if mode.is_none() {
        say(b"fb: no screen to offer\n");
    }
    let mut offer = Offer::new(mode);
    loop {
        // Aucune poignée n'est acceptée : le mot du tampon reste à zéro.
        let Ok(message) = receive(ENDPOINT, u64::MAX) else {
            fail(b"receive")
        };
        let call = Call::from_info(message.label, message.info, message.words);
        match offer.serve(&call) {
            Served::Reply(words) => {
                // Un appelant mort entre-temps n'attend plus de réponse.
                let _ = answer(0, words);
            }
            Served::Grant(words) => grant(&mut buffer, words),
        }
    }
}
