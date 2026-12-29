//! Reprendre l'écran et y basculer deux images : essai seulement, une
//! construction livrée n'a pas ce module.
//!
//! Ce pilote ne reçoit que les pixels de ses deux images : le gestionnaire
//! tient la table d'adresses et l'adresse montrée, et commence à rendre l'écran
//! sans lui s'il se tait deux secondes. À la fin du prêt, il reprend les images
//! et les efface : ce pilote, s'il y écrivait encore, meurt d'une faute de page.
//! L'enchaînement et ses vérifications sont dans `quartz_igd::takeover`, où ils
//! s'essaient ; ce module n'y met que les appels au noyau et le journal.
//!
//! `essai-reprise` : dix secondes d'une mire dont une barre se déplace à
//! chaque rafraîchissement (une déchirure la briserait), puis tout est rendu.
//! `essai-repetition` : la même mire, à blanc. Le gestionnaire prête de la mémoire
//! ordinaire et n'écrit rien de la carte ; l'écran ne change pas, et ce pilote lit
//! l'adresse montrée comme si nos demandes l'avaient changée ([`Shadow`]).
//! `essai-bascule` : les images du compositeur, par le protocole de la carte
//! graphique (`quartz_wire::gpu`), sans curseur matériel.

use basalte_sys::{ACCESS_READ, ACCESS_REVOCABLE, ACCESS_WRITE, handle_close, memory_create};
#[cfg(feature = "essai-repetition")]
use quartz_igd::takeover::Shadow;
use quartz_igd::takeover::{Canvas, Doubt, Lender, Swap, Want, paired};
use quartz_igd::{Clock, Outcome as Survey, Registers};
use quartz_rt::device::{PAGE, Region, drain};
use quartz_rt::{Line, Say, ScreenLink, say};
use quartz_wire::registry::{self, Claim};

use crate::Card;

/// Marque lue dans l'image de démarrage : cette construction n'est pas
/// livrable.
#[used]
static TEST_BUILD: [u8; 37] = *b"QUARTZ-TEST-BUILD: igd essai-reprise\n";

/// La même, pour la répétition à blanc.
#[cfg(feature = "essai-repetition")]
#[used]
static TEST_REHEARSAL: [u8; 40] = *b"QUARTZ-TEST-BUILD: igd essai-repetition\n";
/// La même, pour la carte feinte.
#[cfg(feature = "essai-carte-feinte")]
#[used]
static TEST_FEIGNED: [u8; 42] = *b"QUARTZ-TEST-BUILD: igd essai-carte-feinte\n";

/// Cette construction joue-t-elle à blanc ? Le gestionnaire doit l'être aussi.
const REHEARSAL: bool = cfg!(feature = "essai-repetition");

const IMAGES_VA: u64 = 377 << 30;
const CANVAS_VA: u64 = 378 << 30;
const WRITTEN: u64 = ACCESS_READ | ACCESS_WRITE;

/// Une mémoire tenue, projetée.
struct Held {
    region: Region,
    /// Gardée ouverte tant qu'elle est projetée ; doublée pour le compositeur.
    handle: u64,
}

impl Held {
    fn map(handle: u64, va: u64, bytes: u64) -> Option<Self> {
        // Sans effet sur la mémoire à nous ; les images prêtées, elles, sont
        // reprises à la fin du prêt.
        match Region::map(handle, va, bytes / PAGE, WRITTEN | ACCESS_REVOCABLE) {
            Ok(region) => Some(Self { region, handle }),
            Err(_) => {
                let _ = handle_close(handle);
                None
            }
        }
    }

    fn release(self) {
        self.region.release(self.handle);
    }
}

/// Tout ce que [`Swap`] demande.
struct Board<'l, 'b> {
    link: &'l mut ScreenLink<'b>,
    claim: Claim,
    card: Card,
    images: Held,
    canvas: Held,
    /// L'adresse montrée à blanc, et celles de nos deux images.
    #[cfg(feature = "essai-repetition")]
    shadow: (Shadow, [u32; 2]),
}

impl Registers for Board<'_, '_> {
    fn read(&mut self, offset: u32) -> u32 {
        #[cfg(feature = "essai-repetition")]
        return self.shadow.0.read(&mut self.card, offset);
        #[cfg(not(feature = "essai-repetition"))]
        self.card.read(offset)
    }
}

impl Clock for Board<'_, '_> {
    fn now(&mut self) -> Option<u64> {
        self.card.now()
    }

    fn pause(&mut self, ns: u64) -> bool {
        self.card.pause(ns)
    }
}

/// Le gestionnaire, qui tient le prêt.
struct Manager<'a, 'b> {
    link: &'a mut ScreenLink<'b>,
    claim: &'a Claim,
}

impl Lender for Manager<'_, '_> {
    fn ask(&mut self, decision: u64, want: Want) -> bool {
        registry::ask(self.link, self.claim, paired(decision, REHEARSAL), want).is_ok()
    }
}

impl Lender for Board<'_, '_> {
    fn ask(&mut self, decision: u64, want: Want) -> bool {
        let (link, claim) = (&mut *self.link, &self.claim);
        let granted = Manager { link, claim }.ask(decision, want);
        #[cfg(feature = "essai-repetition")]
        if let (true, Want::Show(rank)) = (granted, want)
            && let Some(&image) = self.shadow.1.get(usize::from(rank))
        {
            // Accordé : le gestionnaire l'a vue balayée, à blanc lui aussi.
            self.shadow.0.taken(image);
        }
        granted
    }
}

impl Canvas for Board<'_, '_> {
    fn copy(&mut self, to: u64, from: u64, bytes: usize) -> bool {
        let (images, canvas) = (&self.images.region, &self.canvas.region);
        images.copy(to, canvas, from, bytes)
    }

    fn flush(&mut self) {
        // L'écriture combinée part avant que la carte n'apprenne l'adresse.
        drain();
    }
}

fn line(what: &'static [u8], why: &'static [u8]) {
    Line::new()
        .text(b"igd: takeover: ")
        .text(what)
        .text(b" (")
        .text(why)
        .text(b")")
        .say();
}

/// Pourquoi il n'y a rien à basculer, et ce qui a pu être touché.
enum Refusal {
    /// Rien n'a été demandé au gestionnaire : rien n'est écrit.
    Untried(&'static [u8]),
    /// Le gestionnaire a refusé les images ; ce qu'il a fait, il le dit.
    Refused,
    /// Les images sont prêtées, ou l'ont peut-être été : à rendre.
    Useless(&'static [u8]),
}

/// L'image du compositeur et les nôtres ; au premier refus, ce qui était pris
/// est rendu, et [`Swap`] vient avec si le gestionnaire ne l'a pas confirmé.
#[allow(clippy::result_large_err)] // une fois par processus
fn take(
    link: &mut ScreenLink<'_>,
    claim: &Claim,
    card: &mut Card,
    survey: &Survey,
) -> Result<(Swap, Held, Held), (Refusal, Option<Swap>)> {
    let untried = |why| (Refusal::Untried(why), None);
    let mut swap = Swap::new(card, survey).map_err(|why| untried(why.why()))?;
    // Avant de rien demander : le quota peut manquer.
    let canvas = memory_create(swap.canvas() / PAGE)
        .ok()
        .and_then(|handle| Held::map(handle, CANVAS_VA, swap.canvas()))
        .ok_or_else(|| untried(b"no memory for the image (quota?)"))?;
    let images = match registry::borrow(link, claim, paired(swap.decision(), REHEARSAL)) {
        Ok(images) if images.bytes == swap.images() => {
            Held::map(images.handle, IMAGES_VA, images.bytes)
                .ok_or(Refusal::Useless(b"images not mapped (quota?)"))
        }
        Ok(images) => {
            let _ = handle_close(images.handle);
            Err(Refusal::Useless(b"images of an unexpected size"))
        }
        Err(registry::Error::Refused(registry::STATUS_OWED)) => Err(Refusal::Useless(
            b"refused once the address table was touched",
        )),
        Err(registry::Error::Refused(_)) => Err(Refusal::Refused),
        // Muet, ou incompris : il a pu prêter.
        Err(_) => Err(Refusal::Useless(b"no believable answer to the request")),
    };
    match images {
        Ok(images) => Ok((swap, canvas, images)),
        Err(refusal) => {
            canvas.release();
            let lost =
                matches!(refusal, Refusal::Useless(_)) && !swap.leave(&mut Manager { link, claim });
            Err((refusal, lost.then_some(swap)))
        }
    }
}

/// Pas de bascule : le lien, et l'écran que le gestionnaire n'a pas dit rendu.
type Without<'l, 'b> = (&'l mut ScreenLink<'b>, Option<(Claim, Swap)>);

/// Prend de quoi basculer ; sinon la raison au journal, et tout ce que ce
/// pilote tenait est rendu, registres compris.
#[allow(clippy::result_large_err)] // une fois par processus
fn start<'l, 'b>(
    link: &'l mut ScreenLink<'b>,
    claim: Claim,
    mut card: Card,
    survey: &Survey,
) -> Result<(Board<'l, 'b>, Swap), Without<'l, 'b>> {
    let (refusal, lost) = match take(link, &claim, &mut card, survey) {
        Ok((swap, canvas, images)) => {
            if swap.troubled() {
                say(
                    b"igd: takeover: the card already reported faults before us, these are ignored\n",
                );
            }
            let board = Board {
                link,
                claim,
                card,
                images,
                canvas,
                #[cfg(feature = "essai-repetition")]
                shadow: {
                    let firmware = swap.firmware();
                    (
                        Shadow::new(firmware.pipe, firmware.surface),
                        survey.verdict.map_or([0; 2], |plan| plan.images),
                    )
                },
            };
            return Ok((board, swap));
        }
        Err(refusal) => refusal,
    };
    card.release();
    match refusal {
        Refusal::Untried(why) => line(b"not tried, nothing written", why),
        Refusal::Refused => line(
            b"no image shown",
            b"images refused by the device manager, which says what it wrote",
        ),
        Refusal::Useless(why) => line(b"no image shown, screen left to the device manager", why),
    }
    Err((link, lost.map(|swap| (claim, swap))))
}

/// Quitte l'écran : retire toutes les projections de ce pilote, puis demande le
/// retour. Avant, car le gestionnaire reprend les images, et y toucher ensuite
/// tuerait ce pilote. Rend de quoi redemander, et si le retour est confirmé.
fn leave<'l, 'b>(board: Board<'l, 'b>, swap: &mut Swap) -> (&'l mut ScreenLink<'b>, Claim, bool) {
    let Board {
        link,
        claim,
        card,
        images,
        canvas,
        ..
    } = board;
    images.release();
    canvas.release();
    card.release();
    let given = swap.leave(&mut Manager {
        link: &mut *link,
        claim: &claim,
    });
    (link, claim, given)
}

/// L'écran est quitté. Ce qui est rendu, le gestionnaire le dit.
fn quit(doubt: Doubt) {
    line(b"image not shown, or no longer", doubt.why());
}

#[cfg(not(feature = "essai-bascule"))]
mod trial {
    use super::{
        Board, Clock, Doubt, Line, Manager, Say, ScreenLink, Survey, Swap, leave, quit, say, start,
    };
    use crate::{Card, Claim};
    use basalte_sys::process_exit;
    use quartz_fb::RawRect;
    use quartz_igd::takeover::{RETRY_NS, pixel};
    use quartz_rt::pause;

    /// Le temps de regarder.
    const HOLD_NS: u64 = 10_000_000_000;
    /// Le retour de l'écran est redemandé pendant dix secondes.
    const RETURN_TRIES: u32 = 50;
    /// Largeur de la barre, et son pas d'une image à l'autre.
    const BAR: u32 = 8;

    /// Dessine les colonnes de `x` à `x + BAR` : la barre, ou la mire dessous.
    fn columns(board: &Board<'_, '_>, swap: &mut Swap, x: u32, bar: bool) {
        let firmware = *swap.firmware();
        let end = x.saturating_add(BAR).min(firmware.width);
        for y in 0..firmware.height {
            for x in x..end {
                let color = if bar { 0 } else { pixel(&firmware, x, y) };
                let at = u64::from(y)
                    .saturating_mul(firmware.width.into())
                    .saturating_add(x.into())
                    .saturating_mul(4);
                board.canvas.region.write32(at, color);
            }
        }
        let [x0, x1, y1] = [x, end, firmware.height].map(|at| i32::try_from(at).unwrap_or(0));
        swap.add(RawRect { x0, y0: 0, x1, y1 });
    }

    fn play(board: &mut Board<'_, '_>, swap: &mut Swap) -> Result<u64, Doubt> {
        let width = swap.firmware().width;
        for x in (0..width).step_by(BAR as usize) {
            columns(board, swap, x, false);
            // Les images sont déjà prêtées : dessiner lentement n'est pas se taire.
            swap.tend(board)?;
        }
        let end = board.now().ok_or(Doubt::Clock)?.saturating_add(HOLD_NS);
        let (mut frames, mut x) = (0_u64, 0);
        while board.now().ok_or(Doubt::Clock)? < end {
            columns(board, swap, x, true);
            swap.present(board)?;
            columns(board, swap, x, false);
            x = x.saturating_add(BAR);
            if x >= width {
                x = 0;
            }
            frames = frames.saturating_add(1);
        }
        Ok(frames)
    }

    /// Joue la mire, puis rend l'écran.
    pub fn run(link: &mut ScreenLink<'_>, claim: Claim, card: Card, survey: &Survey) -> ! {
        if let Ok((mut board, mut swap)) = start(link, claim, card, survey) {
            say(if cfg!(feature = "essai-repetition") {
                b"igd: takeover: REHEARSAL, nothing shown, screen unchanged for 10 s\n" as &[u8]
            } else {
                b"igd: takeover: trial, a black bar crossing eight others for 10 s\n"
            });
            match play(&mut board, &mut swap) {
                Ok(frames) => Line::new()
                    .text(b"igd: takeover: ")
                    .decimal(frames)
                    .text(if cfg!(feature = "essai-repetition") {
                        b" images rehearsed, card read and never written" as &[u8]
                    } else {
                        b" images scanned, no fault seen in the card's registers, pixels NOT checked"
                    })
                    .say(),
                Err(doubt) => quit(doubt),
            }
            let (link, claim, mut given) = leave(board, &mut swap);
            // De grandes images s'effacent en plusieurs fois.
            for _ in 0..RETURN_TRIES {
                if given {
                    break;
                }
                let _ = pause(RETRY_NS);
                let (link, claim) = (&mut *link, &claim);
                given = swap.ask_back(&mut Manager { link, claim });
            }
            say(if given {
                b"igd: takeover: screen given back\n" as &[u8]
            } else {
                b"igd: takeover: screen NOT given back\n"
            });
        }
        process_exit(0)
    }
}

#[cfg(not(feature = "essai-bascule"))]
pub use trial::run;

#[cfg(feature = "essai-bascule")]
mod desktop {
    use super::{Board, Manager, ScreenLink, Survey, Swap, leave, quit, say, start};
    use crate::{Card, Claim, EXIT_KERNEL};
    use basalte_sys::{
        Error, Message, Rights, handle_close, handle_duplicate, message_info, process_exit,
        receive, reply,
    };
    use quartz_igd::Clock;
    use quartz_igd::takeover::Doubt;
    use quartz_rt::{Buffer, rights};
    use quartz_wire::gpu::{self, Action, CAP_SCANOUT, Server};
    use quartz_wire::{Call, Words};

    #[used]
    static TEST_BUILD: [u8; 37] = *b"QUARTZ-TEST-BUILD: igd essai-bascule\n";

    /// Répond avec un double de la mémoire de l'image, réduit à lire, écrire
    /// et projeter ; rend la réponse à faire si elle n'est pas partie.
    fn grant(buffer: &mut Buffer, memory: u64, words: Words) -> Option<Words> {
        let granted = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
        let wanted = rights(granted.union(Rights::TRANSFER));
        let Ok(double) = handle_duplicate(memory, wanted, 0, 0) else {
            return Some(gpu::status(gpu::STATUS_DEVICE));
        };
        buffer.attach(double, granted);
        if reply(message_info(0, 1, gpu::LABEL, false), words).is_ok() {
            return None;
        }
        // Tout ou rien : le double n'est pas parti.
        let _ = handle_close(double);
        Some(gpu::status(gpu::STATUS_BAD_REQUEST))
    }

    /// Reprend l'écran si tout est jugé bon, puis sert le compositeur.
    pub fn run(
        link: &mut ScreenLink<'_>,
        endpoint: u64,
        claim: Claim,
        card: Card,
        survey: &Survey,
    ) -> ! {
        match start(link, claim, card, survey) {
            Ok((board, swap)) => {
                say(b"igd: takeover: serving the compositor, two images\n");
                serve(endpoint, board, swap)
            }
            Err((link, lost)) => refuse(link, endpoint, lost),
        }
    }

    /// Répond qu'il n'y a pas d'écran à offrir ou, `lost`, qu'il est perdu.
    fn answer(message: &Message, lost: bool) {
        let mut server = Server::new(None, 0);
        server.set_lost(lost);
        let call = Call::from_info(message.label, message.info, message.words);
        let words = match server.decide(&call) {
            Action::Reply(words) => words,
            _ => gpu::status(gpu::STATUS_DEVICE),
        };
        let _ = reply(message_info(0, 0, gpu::LABEL, false), words);
    }

    /// Pas d'écran à offrir, et le dire à qui demande. `lost` : un écran quitté
    /// dont le gestionnaire n'a pas confirmé le retour ; jusque-là il est perdu
    /// ([`gpu::STATUS_LOST`]), et le compositeur ne doit rien y croire visible.
    ///
    /// Personne n'est prévenu : le compositeur l'apprend en demandant.
    pub fn refuse(link: &mut ScreenLink<'_>, endpoint: u64, mut lost: Option<(Claim, Swap)>) -> ! {
        loop {
            link.buffer.accept(0);
            let Ok(message) = receive(endpoint, u64::MAX) else {
                process_exit(EXIT_KERNEL)
            };
            // Répondre, puis demander : un gestionnaire occupé ou figé ne retarde
            // pas « écran perdu ». Le retour se dit donc à l'appel suivant.
            answer(&message, lost.is_some());
            let link = &mut *link;
            lost.take_if(|(claim, swap)| swap.ask_back(&mut Manager { link, claim }));
        }
    }

    /// L'écran est perdu : le dire à qui attend déjà, le quitter, rendre tout,
    /// et garder de quoi demander s'il est revenu.
    fn quit_for_good(board: Board<'_, '_>, mut swap: Swap, endpoint: u64, doubt: Doubt) -> ! {
        quit(doubt);
        board.link.buffer.accept(0);
        if let Ok(message) = receive(endpoint, 0) {
            answer(&message, true);
        }
        let (link, claim, given) = leave(board, &mut swap);
        refuse(link, endpoint, (!given).then_some((claim, swap)))
    }

    fn serve(endpoint: u64, mut board: Board<'_, '_>, mut swap: Swap) -> ! {
        let mode = (swap.firmware().width, swap.firmware().height);
        // Une génération tirée de l'horloge : le compositeur voit un pilote
        // relancé.
        let Some(born) = board.now() else {
            quit_for_good(board, swap, endpoint, Doubt::Clock)
        };
        let mut server = Server::new(Some(mode), CAP_SCANOUT).starting_at(born.max(1));
        loop {
            let due = match swap.tend(&mut board) {
                Ok(due) => due,
                Err(doubt) => quit_for_good(board, swap, endpoint, doubt),
            };
            board.link.buffer.accept(0);
            // Pour le noyau, `u64::MAX` veut dire « jamais ».
            let message = match receive(endpoint, due.min(u64::MAX - 1)) {
                Ok(message) => message,
                Err(Error::TimedOut | Error::WouldBlock) => continue,
                Err(_) => process_exit(EXIT_KERNEL),
            };
            let call = Call::from_info(message.label, message.info, message.words);
            let action = match swap.decide(&mut board, &mut server, &call) {
                Ok(action) => action,
                Err(doubt) => {
                    answer(&message, true);
                    quit_for_good(board, swap, endpoint, doubt)
                }
            };
            let words = match action {
                Action::Reply(words) => Some(words),
                Action::GrantScanout(words) => {
                    swap.add_all();
                    grant(board.link.buffer, board.canvas.handle, words)
                }
                Action::Damage(rects) => {
                    rects.iter().flatten().for_each(|rect| swap.add(*rect));
                    Some(Server::ok())
                }
                Action::Present(rects) => {
                    rects.iter().flatten().for_each(|rect| swap.add(*rect));
                    match swap.present(&mut board) {
                        Ok((count, pixels)) => Some(Server::presented(count, pixels)),
                        Err(doubt) => {
                            // Avant d'interroger encore le gestionnaire.
                            let lost = gpu::status(gpu::STATUS_LOST);
                            let _ = reply(message_info(0, 0, gpu::LABEL, false), lost);
                            quit_for_good(board, swap, endpoint, doubt)
                        }
                    }
                }
                // Ni curseur matériel ni image d'un moteur de rendu.
                _ => Some(gpu::status(gpu::STATUS_DEVICE)),
            };
            if let Some(words) = words {
                // Un appelant mort entre-temps n'attend plus de réponse.
                let _ = reply(message_info(0, 0, gpu::LABEL, false), words);
            }
        }
    }
}

#[cfg(feature = "essai-bascule")]
pub use desktop::{refuse, run};
