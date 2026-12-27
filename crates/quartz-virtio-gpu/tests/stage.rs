//! Ce que l'écran montre : l'image du client, celle d'un moteur de rendu
//! copiée par la carte, ou l'image neutre du pilote. Un hôte simulé tient
//! les pixels de chaque ressource, les contextes et ce que la sortie
//! montre ; il refuse la commande qu'on lui dit de refuser et joue la
//! suite du lot, comme la carte. Ce qu'on juge : aucun pixel d'une offre
//! finie, ni d'une image du client que son détenteur n'a pas présentée
//! depuis, ne reste ni ne revient à l'écran.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap
)]

use std::collections::{BTreeMap, BTreeSet};

use quartz_essai::campaign;
use quartz_fb::RawRect;
use quartz_virtio_gpu::accel;
use quartz_virtio_gpu::command::Command;
use quartz_virtio_gpu::display::Mode;
use quartz_virtio_gpu::flip::Flip;
use quartz_virtio_gpu::stage::{Broken, Lots, Names, Picture, Prepared, Stage, TRIES};

const SCANOUT: u32 = 0;
const FRONT: u32 = 1;
const BACK: u32 = 3;
const NEUTRAL: u32 = 4;
const CONTEXT: u32 = 2;
const NAMES: Names = Names {
    scanout: SCANOUT,
    context: CONTEXT,
    neutral: NEUTRAL,
};
const A: u32 = 0x101;
const B: u32 = 0x102;
const WIDTH: u32 = 16;
const HEIGHT: u32 = 8;
const AREA: usize = (WIDTH * HEIGHT) as usize;
/// Pixels de l'image neutre.
const BLACK: u32 = 0;

/// Ce que l'hôte peut refuser.
type Refusal = fn(&Command) -> bool;

/// Le contexte de copie chez l'hôte.
#[derive(Default)]
struct Context {
    attached: BTreeSet<u32>,
    /// Une soumission refusée le condamne : il refuse toutes les suivantes.
    lost: bool,
}

/// L'hôte.
struct Host {
    /// Les pages du client.
    guest: u32,
    /// Les blobs : leur couleur.
    blobs: BTreeMap<u32, u32>,
    typed: BTreeSet<u32>,
    resources: BTreeMap<u32, Vec<u32>>,
    pages: BTreeSet<u32>,
    context: Option<Context>,
    shown: u32,
    /// Chaque couleur qu'une bascule ou une copie a mise à l'écran.
    seen: BTreeSet<u32>,
    refuse: Vec<Refusal>,
    commands: usize,
    lots: usize,
}

impl Host {
    fn new() -> Self {
        Self {
            guest: 1,
            blobs: BTreeMap::from([(A, 10), (B, 20)]),
            typed: BTreeSet::new(),
            resources: BTreeMap::new(),
            pages: BTreeSet::new(),
            context: None,
            shown: 0,
            seen: BTreeSet::new(),
            refuse: Vec::new(),
            commands: 0,
            lots: 0,
        }
    }

    fn screen(&self) -> BTreeSet<u32> {
        self.resources
            .get(&self.shown)
            .map(|pixels| pixels.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Joue une commande ; faux si l'hôte la refuse.
    fn play(&mut self, command: &Command, payload: &[u8]) -> bool {
        self.commands += 1;
        let forced = self.refuse.iter().position(|refuse| refuse(command));
        if let Some(at) = forced {
            self.refuse.remove(at);
            // Une copie refusée a pu écrire quand même.
            if is_submit(command) && !is_typing(payload) {
                self.submit(payload);
            }
            if let (Command::Accel(accel::Command::Submit { .. }), Some(context)) =
                (command, self.context.as_mut())
            {
                context.lost = true;
            }
            return false;
        }
        match *command {
            Command::Create { id, .. } => self.resources.insert(id, vec![77; AREA]).is_none(),
            Command::Attach { id, entries } => {
                entries != 0 && self.resources.contains_key(&id) && self.pages.insert(id)
            }
            Command::Detach { id } => self.pages.remove(&id),
            Command::Unref { id } => {
                assert_ne!(id, self.shown, "ressource montrée détruite");
                self.resources.remove(&id).is_some()
            }
            Command::SetScanout { id, .. } => {
                if id != 0 && !self.resources.contains_key(&id) {
                    return false;
                }
                self.shown = id;
                self.seen.extend(self.screen());
                true
            }
            Command::Transfer { id, rect, .. } => {
                if !self.pages.contains(&id) {
                    return false;
                }
                let colour = if id == NEUTRAL { BLACK } else { self.guest };
                self.paint(id, (rect.x, rect.y, rect.width, rect.height), colour);
                true
            }
            Command::Flush { id, .. } => id == self.shown,
            Command::Accel(accel::Command::ContextCreate { context, capset }) => {
                assert_eq!((context, capset), (CONTEXT, 2));
                if self.context.is_some() {
                    return false;
                }
                self.context = Some(Context::default());
                true
            }
            Command::Accel(accel::Command::ContextDestroy { .. }) => self.context.take().is_some(),
            Command::Accel(accel::Command::ContextAttach { resource, .. }) => {
                let known =
                    self.resources.contains_key(&resource) || self.blobs.contains_key(&resource);
                match self.context.as_mut() {
                    Some(context) if known => {
                        context.attached.insert(resource);
                        true
                    }
                    _ => false,
                }
            }
            Command::Accel(accel::Command::ContextDetach { resource, .. }) => self
                .context
                .as_mut()
                .is_some_and(|context| context.attached.remove(&resource)),
            Command::Accel(accel::Command::Submit { bytes, .. }) => {
                assert_eq!(bytes as usize, payload.len());
                let done = self.submit(payload);
                if !done && let Some(context) = self.context.as_mut() {
                    context.lost = true;
                }
                done
            }
            ref other => panic!("commande inattendue : {other:?}"),
        }
    }

    fn submit(&mut self, payload: &[u8]) -> bool {
        let words: Vec<u32> = payload
            .chunks_exact(4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
            .collect();
        let Some(context) = self.context.as_ref() else {
            return false;
        };
        if context.lost {
            return false;
        }
        if is_typing(payload) {
            let known = context.attached.contains(&words[1]);
            if known {
                self.typed.insert(words[1]);
            }
            return known;
        }
        let attached = context.attached.clone();
        for copy in words.chunks_exact(22) {
            let (to, from) = (copy[4], copy[13]);
            if !(attached.contains(&to) && attached.contains(&from) && self.typed.contains(&from)) {
                return false;
            }
            let colour = self.blobs[&from];
            self.paint(to, (copy[7], copy[8], copy[10], copy[11]), colour);
        }
        true
    }

    fn paint(&mut self, id: u32, (x, y, w, h): (u32, u32, u32, u32), colour: u32) {
        let pixels = self.resources.get_mut(&id).unwrap();
        for y in y..y + h {
            for x in x..x + w {
                pixels[(y * WIDTH + x) as usize] = colour;
            }
        }
        if id == self.shown {
            self.seen.insert(colour);
        }
    }
}

impl Lots for Host {
    fn run(&mut self, commands: &[Command], payload: &[u8]) -> Result<bool, Broken> {
        self.lots += 1;
        // Tout le lot part ; un refus n'arrête pas la suite.
        let mut done = true;
        for command in commands {
            done &= self.play(command, payload);
        }
        Ok(done)
    }

    fn blank(&mut self, pages: u64) -> Option<u32> {
        u32::try_from(pages).ok()
    }
}

fn picture(resource: u32) -> Picture {
    Picture {
        resource,
        width: WIDTH,
        height: HEIGHT,
        stride: 256,
    }
}

const fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> RawRect {
    RawRect { x0, y0, x1, y1 }
}

const ALL: [RawRect; 0] = [];
const CORNER: [RawRect; 1] = [rect(0, 0, 1, 1)];
const OUTSIDE: [RawRect; 1] = [rect(900, 900, 901, 901)];

/// L'image du client montrée et présentée une fois.
fn started() -> (Stage, Host) {
    let mut host = Host::new();
    let flip = Flip::new(FRONT, BACK, Mode::new(WIDTH, HEIGHT).unwrap()).unwrap();
    assert_eq!(host.run(&flip.setup(SCANOUT, 1), &[]), Ok(true));
    let mut stage = Stage::new(NAMES);
    assert!(stage.install(flip));
    stage.add_all();
    assert!(stage.present(&mut host).unwrap().is_some());
    (stage, host)
}

fn show(stage: &mut Stage, host: &mut Host, resource: u32, rects: &[RawRect]) -> bool {
    stage
        .show(picture(resource), rects.iter().copied(), host)
        .unwrap()
        .is_some()
}

fn only(colour: u32) -> BTreeSet<u32> {
    BTreeSet::from([colour])
}

const fn is_submit(command: &Command) -> bool {
    matches!(command, Command::Accel(accel::Command::Submit { .. }))
}

/// La soumission qui type un blob, et non une copie.
fn is_typing(payload: &[u8]) -> bool {
    payload.starts_with(&(10_u32 << 16 | 49).to_le_bytes())
}

/// Une copie, et non la soumission qui type un blob (44 octets).
const fn is_copy(command: &Command) -> bool {
    matches!(command, Command::Accel(accel::Command::Submit { bytes, .. }) if *bytes != 44)
}

const fn is_flush(command: &Command) -> bool {
    matches!(command, Command::Flush { .. })
}

const fn is_scanout(command: &Command) -> bool {
    matches!(command, Command::SetScanout { .. })
}

/// Une bascule vers une image de balayage, la neutre à part.
const fn is_flip(command: &Command) -> bool {
    matches!(
        command,
        Command::SetScanout {
            id: FRONT | BACK,
            ..
        }
    )
}

const fn is_destroy(command: &Command) -> bool {
    matches!(
        command,
        Command::Accel(accel::Command::ContextDestroy { .. })
    )
}

/// G1 : copie et bascule faites, affichage refusé.
#[test]
fn a_present_refused_after_its_flip_leaves_no_renderer_image() {
    let (mut stage, mut host) = started();
    host.refuse.push(is_flush);
    assert!(!show(&mut stage, &mut host, A, &ALL));
    stage.retire(|_| false, &mut host).unwrap();
    assert_eq!(host.screen(), only(BLACK), "image du moteur à l'écran");
}

/// G1 : une copie refusée ne bascule pas.
#[test]
fn a_refused_copy_does_not_change_the_screen() {
    let (mut stage, mut host) = started();
    assert!(show(&mut stage, &mut host, A, &ALL));
    host.seen.clear();
    host.refuse.push(is_submit);
    assert!(!show(&mut stage, &mut host, A, &ALL));
    assert_eq!(host.screen(), only(10));
    assert!(host.seen.is_empty(), "bascule après une copie refusée");
    // Et la présentation suivante passe : le contexte condamné est refait.
    host.blobs.insert(A, 11);
    assert!(show(&mut stage, &mut host, A, &CORNER));
    assert_eq!(host.screen(), only(11));
}

/// G2 : l'offre finit ; l'ancienne image du client ne revient pas seule.
#[test]
fn the_client_image_does_not_come_back_until_its_holder_presents() {
    let (mut stage, mut host) = started();
    assert!(show(&mut stage, &mut host, A, &ALL));
    host.seen.clear();
    assert!(stage.retire(|_| false, &mut host).unwrap());
    assert_eq!(host.screen(), only(BLACK));
    assert_eq!(host.seen, only(BLACK), "un contenu périmé a paru");
    assert!(!stage.retire(|_| false, &mut host).unwrap());
    // Le détenteur présente : son image, entière, et rien d'avant.
    host.guest = 2;
    host.seen.clear();
    assert!(stage.present(&mut host).unwrap().is_some());
    assert_eq!((host.screen(), host.seen.clone()), (only(2), only(2)));
    // Entière encore une fois, dans l'autre ressource ; puis le coin seul,
    // dans la première, qui porte la couleur 2.
    for (guest, screen) in [(3, only(3)), (4, BTreeSet::from([2, 4]))] {
        stage.add(CORNER.into_iter());
        host.guest = guest;
        stage.present(&mut host).unwrap();
        assert_eq!(host.screen(), screen);
    }
}

/// G2, après un refus : ce qui était montré avant ne reparaît pas.
#[test]
fn nothing_old_is_shown_while_leaving_the_neutral_image() {
    for refusal in [is_flush as Refusal, is_scanout, |command| {
        matches!(command, Command::Transfer { .. })
    }] {
        let (mut stage, mut host) = started();
        assert!(show(&mut stage, &mut host, A, &ALL));
        stage.retire(|_| false, &mut host).unwrap();
        host.seen.clear();
        host.guest = 2;
        host.refuse.push(refusal);
        assert!(stage.present(&mut host).unwrap().is_none());
        assert!(stage.present(&mut host).unwrap().is_some());
        assert_eq!(host.screen(), only(2));
        assert!(host.seen.is_subset(&BTreeSet::from([BLACK, 2])));
    }
}

/// Une copie du client refusée ne bascule pas vers une ressource qui porte
/// encore l'image d'une offre finie (trouvé par le tirage).
#[test]
fn a_refused_client_copy_does_not_bring_an_ended_image_back() {
    let (mut stage, mut host) = started();
    assert!(show(&mut stage, &mut host, A, &ALL));
    assert!(show(&mut stage, &mut host, A, &ALL));
    stage.retire(|_| false, &mut host).unwrap();
    assert!(stage.present(&mut host).unwrap().is_some());
    host.seen.clear();
    stage.add(CORNER.into_iter());
    host.refuse
        .push(|command| matches!(command, Command::Transfer { .. }));
    assert!(stage.present(&mut host).unwrap().is_none());
    assert_eq!(host.screen(), only(1));
    assert!(host.seen.is_empty());
}

/// L'image neutre refusée quand il la faut : la carte est en faute.
#[test]
fn a_screen_that_cannot_be_blanked_is_a_broken_card() {
    for refusal in [is_flush as Refusal, is_scanout] {
        let (mut stage, mut host) = started();
        assert!(show(&mut stage, &mut host, A, &ALL));
        host.refuse.push(refusal);
        assert_eq!(stage.retire(|_| false, &mut host), Err(Broken));
    }
}

/// Préparée d'avance, la première image du moteur ne coûte que ce qui dépend
/// d'elle ; l'écran n'en a rien vu, et préparer encore ne coûte rien.
#[test]
fn what_the_first_image_needs_is_made_ready_ahead() {
    let first = |ahead: bool| {
        let (mut stage, mut host) = started();
        if ahead {
            // Un lot par pas : l'appelant sert l'écran entre deux.
            for left in (0..5).rev() {
                let before = host.lots;
                let expected = if left == 0 {
                    Prepared::Ready
                } else {
                    Prepared::More
                };
                assert_eq!(stage.prepare(&mut host), Ok(expected));
                assert_eq!(host.lots, before + 1);
            }
            assert_eq!((host.screen(), host.seen.len()), (only(1), 1));
            let before = host.commands;
            assert_eq!(stage.prepare(&mut host), Ok(Prepared::Ready));
            assert_eq!(host.commands, before);
        }
        let before = host.commands;
        assert!(show(&mut stage, &mut host, A, &ALL));
        assert_eq!(host.screen(), only(10));
        host.commands - before
    };
    // L'image neutre (créée, attachée, transférée), le contexte et ses deux
    // images.
    assert_eq!(first(false) - first(true), 6);
}

/// Refusée ou laissée à n'importe quel pas, la préparation ne laisse rien et
/// n'interdit rien : ni une image du moteur, ni une présentation du client, ni
/// un changement de définition.
#[test]
fn a_preparation_cut_short_changes_nothing() {
    for steps in 0..6 {
        for refused in [false, true] {
            let begun = || {
                let (mut stage, mut host) = started();
                for _ in 0..steps {
                    stage.prepare(&mut host).unwrap();
                }
                if refused && steps < 5 {
                    host.refuse.push(|_| true);
                    // Ce qu'il reste à défaire du pas refusé, un lot à la fois :
                    // l'image (attachée ou non), ou le contexte.
                    let undone = [0, 1, 2, 0, 1][steps];
                    for left in (0..=undone).rev() {
                        let before = host.lots;
                        let expected = if left == 0 {
                            Prepared::Refused
                        } else {
                            Prepared::More
                        };
                        assert_eq!(stage.prepare(&mut host), Ok(expected), "{steps}");
                        assert_eq!(host.lots, before + 1);
                    }
                    assert!(!host.resources.contains_key(&NEUTRAL) || steps > 2);
                    assert!(host.context.is_none());
                }
                assert_eq!(host.screen(), only(1));
                (stage, host)
            };
            let (mut stage, mut host) = begun();
            assert!(show(&mut stage, &mut host, A, &ALL));
            assert_eq!(host.screen(), only(10));
            let (mut stage, mut host) = begun();
            host.guest = 2;
            stage.add_all();
            assert!(stage.present(&mut host).unwrap().is_some());
            assert_eq!(host.screen(), only(2));
            stage.close(&mut host).unwrap();
            assert!(host.resources.is_empty() && host.pages.is_empty());
            assert!(host.context.is_none());
        }
    }
}

/// Aucun pas ne fait attendre la carte deux fois, quoi que l'hôte refuse : ce
/// qui est refusé se défait aux pas suivants, et un refus de défaire arrête là.
#[test]
fn a_step_never_waits_for_the_card_twice() {
    let refusals = [
        (|command| matches!(command, Command::Transfer { id: NEUTRAL, .. })) as Refusal,
        |command| matches!(command, Command::Attach { id: NEUTRAL, .. }),
        is_back_given,
    ];
    for refusal in refusals {
        for undoing in [
            None,
            Some(is_neutral_detach as Refusal),
            Some(is_neutral_unref),
            Some(is_destroy),
        ] {
            let (mut stage, mut host) = started();
            host.refuse.push(refusal);
            host.refuse.extend(undoing);
            let mut steps = 0;
            loop {
                let before = host.lots;
                let done = stage.prepare(&mut host).unwrap();
                assert!(host.lots <= before + 1);
                steps += 1;
                assert!(steps < 12, "sans fin");
                if done != Prepared::More {
                    assert_eq!(done, Prepared::Refused);
                    break;
                }
            }
            assert_eq!(host.screen(), only(1));
            // Laissé là, le reste se défait avant l'image suivante.
            host.refuse.clear();
            assert!(show(&mut stage, &mut host, A, &ALL));
            assert_eq!(host.screen(), only(10));
        }
    }
}

/// Une image du moteur, ou une nouvelle préparation, reprend une préparation
/// refusée dont il reste à défaire.
#[test]
fn an_undoing_left_halfway_does_not_stop_the_next_try() {
    for shown in [false, true] {
        let (mut stage, mut host) = started();
        host.refuse
            .push(|command| matches!(command, Command::Transfer { id: NEUTRAL, .. }));
        while !host.refuse.is_empty() {
            assert_eq!(stage.prepare(&mut host), Ok(Prepared::More));
        }
        if shown {
            assert!(show(&mut stage, &mut host, A, &ALL));
            assert_eq!(stage.prepare(&mut host), Ok(Prepared::Ready));
        } else {
            stage.expect();
            while stage.prepare(&mut host) == Ok(Prepared::More) {}
            assert_eq!(stage.prepare(&mut host), Ok(Prepared::Ready));
        }
    }
}

/// Un grand écran se prépare par bandes de quatre mébioctets au plus, qui le
/// couvrent une fois.
#[test]
fn a_large_neutral_image_is_transferred_by_bands() {
    /// Une carte qui fait tout, et retient les transferts.
    struct Bands(Vec<(u32, u32, u64)>);
    impl Lots for Bands {
        fn run(&mut self, commands: &[Command], _: &[u8]) -> Result<bool, Broken> {
            for command in commands {
                if let Command::Transfer { rect, offset, .. } = command {
                    assert_eq!((rect.x, rect.width), (0, 3840));
                    self.0.push((rect.y, rect.height, *offset));
                }
            }
            Ok(true)
        }

        fn blank(&mut self, _: u64) -> Option<u32> {
            Some(1)
        }
    }
    let flip = Flip::new(FRONT, BACK, Mode::new(3840, 2160).unwrap()).unwrap();
    let mut stage = Stage::new(NAMES);
    assert!(stage.install(flip));
    let mut card = Bands(Vec::new());
    // Bien plus de pas qu'il n'en faut : sans fin, l'essai échoue au lieu de
    // tourner.
    let ends = (0..100).any(|_| stage.prepare(&mut card) != Ok(Prepared::More));
    assert!(ends, "préparation sans fin");
    let mut next = 0;
    for (y, height, offset) in card.0 {
        assert_eq!((y, offset), (next, u64::from(next) * 3840 * 4));
        assert!(height != 0 && height * 3840 * 4 <= 4 << 20);
        next += height;
    }
    assert_eq!(next, 2160);
}

const fn is_context(command: &Command) -> bool {
    matches!(
        command,
        Command::Accel(accel::Command::ContextCreate { .. })
    )
}

const fn is_back_given(command: &Command) -> bool {
    matches!(
        command,
        Command::Accel(accel::Command::ContextAttach { resource: BACK, .. })
    )
}

/// Un refus passager du contexte de copie, pendant la préparation ou à une
/// image, ne coûte que cette image : la suivante le redemande.
#[test]
fn a_copy_context_refused_once_is_asked_again() {
    for refusal in [is_context as Refusal, is_back_given] {
        let (mut stage, mut host) = started();
        host.refuse.push(refusal);
        assert!(!show(&mut stage, &mut host, A, &ALL));
        assert!(host.context.is_none(), "reste à la carte");
        assert!(stage.refused());
        assert!(show(&mut stage, &mut host, A, &ALL));
        assert!(!stage.refused());
        assert_eq!(host.screen(), only(10));
    }
}

/// Sans image neutre prête, aucune image du moteur n'est montrée.
#[test]
fn no_renderer_image_without_a_neutral_one() {
    for refusal in [
        (|command| matches!(command, Command::Create { id: NEUTRAL, .. })) as Refusal,
        |command| matches!(command, Command::Attach { id: NEUTRAL, .. }),
        |command| matches!(command, Command::Transfer { id: NEUTRAL, .. }),
    ] {
        let (mut stage, mut host) = started();
        host.refuse.push(refusal);
        assert!(!show(&mut stage, &mut host, A, &ALL));
        assert_eq!(host.screen(), only(1));
        assert!(!host.resources.contains_key(&NEUTRAL), "reste à la carte");
        assert!(!host.pages.contains(&NEUTRAL), "pages encore à la carte");
        assert!(stage.refused());
        assert!(stage.present(&mut host).unwrap().is_some());
        // Un refus passager n'interdit rien ensuite.
        assert!(show(&mut stage, &mut host, A, &ALL));
        assert_eq!(host.screen(), only(10));
        assert!(!stage.refused());
    }
}

const fn is_neutral_unref(command: &Command) -> bool {
    matches!(command, Command::Unref { id: NEUTRAL })
}

const fn is_neutral_detach(command: &Command) -> bool {
    matches!(command, Command::Detach { id: NEUTRAL })
}

/// Une image neutre à moitié faite, que l'hôte refuse de défaire : rien
/// d'autre n'est tenté avant qu'elle le soit.
#[test]
fn a_neutral_image_that_is_not_undone_is_undone_first() {
    for undoing in [is_neutral_detach as Refusal, is_neutral_unref] {
        let (mut stage, mut host) = started();
        host.refuse
            .push(|command| matches!(command, Command::Transfer { id: NEUTRAL, .. }));
        host.refuse.push(undoing);
        assert!(!show(&mut stage, &mut host, A, &ALL));
        assert!(host.resources.contains_key(&NEUTRAL));
        // Toujours refusé : une commande, pas de création du même numéro.
        host.refuse.push(undoing);
        let commands = host.commands;
        assert!(!show(&mut stage, &mut host, A, &ALL));
        assert_eq!(host.commands, commands + 1);
        assert_eq!(host.screen(), only(1));
        assert!(show(&mut stage, &mut host, A, &ALL));
        assert_eq!(host.screen(), only(10));
    }
}

/// Au changement de définition : pages encore chez l'hôte, carte en faute ;
/// numéro seul, retenté plus tard.
#[test]
fn closing_undoes_what_is_left_of_the_neutral_image() {
    let left = |undoing: Refusal| {
        let (mut stage, mut host) = started();
        host.refuse
            .push(|command| matches!(command, Command::Transfer { id: NEUTRAL, .. }));
        host.refuse.push(undoing);
        assert!(!show(&mut stage, &mut host, A, &ALL));
        (stage, host)
    };
    let (mut stage, mut host) = left(is_neutral_detach);
    host.refuse.push(is_neutral_detach);
    assert_eq!(stage.close(&mut host), Err(Broken));
    let (mut stage, mut host) = left(is_neutral_detach);
    stage.close(&mut host).unwrap();
    assert!(host.resources.is_empty() && host.pages.is_empty());
    let (mut stage, mut host) = left(is_neutral_unref);
    host.refuse.push(is_neutral_unref);
    stage.close(&mut host).unwrap();
    let flip = Flip::new(FRONT, BACK, Mode::new(WIDTH, HEIGHT).unwrap()).unwrap();
    assert_eq!(host.run(&flip.setup(SCANOUT, 1), &[]), Ok(true));
    assert!(stage.install(flip));
    assert!(show(&mut stage, &mut host, A, &ALL));
    assert_eq!(host.screen(), only(10));
}

/// Une carte qui refuse toujours le contexte de copie n'est pas sollicitée sans
/// fin ; une nouvelle définition ou une nouvelle séance rouvre les essais.
#[test]
fn a_copy_context_always_refused_is_asked_a_bounded_number_of_times() {
    for session in [false, true] {
        let (mut stage, mut host) = started();
        for _ in 0..TRIES {
            host.refuse.push(is_context);
            assert!(!show(&mut stage, &mut host, A, &ALL));
            assert!(host.refuse.is_empty(), "pas redemandé");
        }
        let commands = host.commands;
        assert!(!show(&mut stage, &mut host, A, &ALL));
        assert_eq!(stage.prepare(&mut host), Ok(Prepared::Refused));
        assert_eq!(host.commands, commands);
        assert!(stage.refused());
        if session {
            stage.expect();
        } else {
            stage.close(&mut host).unwrap();
            let flip = Flip::new(FRONT, BACK, Mode::new(WIDTH, HEIGHT).unwrap()).unwrap();
            assert_eq!(host.run(&flip.setup(SCANOUT, 1), &[]), Ok(true));
            assert!(stage.install(flip));
        }
        assert!(show(&mut stage, &mut host, A, &ALL));
    }
}

/// M3 : une admission refusée n'est pas retenue comme faite, et ne prend
/// pas de place.
#[test]
fn a_refused_admission_is_not_remembered_as_done() {
    for refusal in [is_submit as Refusal, |command| {
        matches!(
            command,
            Command::Accel(accel::Command::ContextAttach { resource: A, .. })
        )
    }] {
        let (mut stage, mut host) = started();
        for _ in 0..6 {
            host.refuse.push(refusal);
            assert!(!show(&mut stage, &mut host, A, &ALL));
            assert!(!host.typed.contains(&A));
            assert_eq!(host.screen(), only(1));
        }
        assert!(show(&mut stage, &mut host, A, &ALL));
        assert_eq!(host.screen(), only(10));
        assert!(show(&mut stage, &mut host, B, &ALL));
        assert_eq!(host.screen(), only(20));
    }
}

/// M3 : quatre images au plus ; une offre finie rend sa place.
#[test]
fn a_fifth_image_waits_for_a_place() {
    let (mut stage, mut host) = started();
    for rank in 0..5 {
        host.blobs.insert(0x200 + rank, 100 + rank);
        assert_eq!(show(&mut stage, &mut host, 0x200 + rank, &ALL), rank < 4);
    }
    assert_eq!(host.screen(), only(103));
    stage
        .retire(|resource| resource != 0x200, &mut host)
        .unwrap();
    assert!(!host.context.as_ref().unwrap().attached.contains(&0x200));
    assert!(show(&mut stage, &mut host, 0x204, &ALL));
    assert_eq!(host.screen(), only(104));
}

/// M4 : une destruction refusée interdit de redemander le même numéro
/// tant qu'elle n'est pas faite.
#[test]
fn a_context_whose_destruction_is_refused_is_not_created_again() {
    let (mut stage, mut host) = started();
    assert!(show(&mut stage, &mut host, A, &ALL));
    host.refuse.push(is_destroy);
    stage.close(&mut host).unwrap();
    assert!(host.context.is_some());
    assert!(!host.resources.contains_key(&NEUTRAL));
    let flip = Flip::new(FRONT, BACK, Mode::new(WIDTH, HEIGHT).unwrap()).unwrap();
    assert_eq!(host.run(&flip.setup(SCANOUT, 1), &[]), Ok(true));
    assert!(stage.install(flip));
    // Toujours refusée : rien d'autre n'est tenté.
    host.refuse.push(is_destroy);
    assert!(!show(&mut stage, &mut host, B, &ALL));
    assert_eq!(host.screen(), only(1));
    // Faite enfin : l'image passe.
    assert!(show(&mut stage, &mut host, B, &ALL));
    assert_eq!(host.screen(), only(20));
}

/// M5 : une présentation toute hors de l'écran, d'une autre image, ne
/// casse pas le suivi de l'offre montrée.
#[test]
fn a_present_all_off_screen_keeps_track_of_what_is_shown() {
    let (mut stage, mut host) = started();
    assert!(show(&mut stage, &mut host, A, &ALL));
    assert!(show(&mut stage, &mut host, B, &OUTSIDE));
    // Que l'écran porte A ou B, la fin de l'offre montrée le vide.
    let left = if host.screen() == only(10) { B } else { A };
    stage
        .retire(|resource| resource == left, &mut host)
        .unwrap();
    assert_eq!(host.screen(), only(BLACK));
}

/// Une autre image que la montrée, dite changée hors de l'écran seulement,
/// est montrée en entier.
#[test]
fn another_image_all_off_screen_is_shown_whole() {
    let (mut stage, mut host) = started();
    assert!(show(&mut stage, &mut host, A, &ALL));
    assert!(show(&mut stage, &mut host, B, &OUTSIDE));
    assert_eq!(host.screen(), only(20));
}

/// La première image d'un moteur remplace celle du client en entier, même
/// dite changée dans un coin : aucun pixel du client ne s'y mêle.
#[test]
fn the_first_renderer_image_replaces_the_whole_client_image() {
    let (mut stage, mut host) = started();
    // La cachée n'a plus qu'un coin de retard.
    for _ in 0..2 {
        stage.add(CORNER.into_iter());
        assert!(stage.present(&mut host).unwrap().is_some());
    }
    assert!(show(&mut stage, &mut host, A, &CORNER));
    assert_eq!(host.screen(), only(10));
}

/// Une copie refusée a pu écrire dans la cachée : rien n'en paraît avec
/// l'image suivante.
#[test]
fn a_refused_copy_leaves_nothing_in_the_next_image() {
    let (mut stage, mut host) = started();
    assert!(show(&mut stage, &mut host, B, &ALL));
    // Assez d'images pour que la cachée n'ait plus qu'un coin de retard.
    assert!(show(&mut stage, &mut host, A, &ALL));
    for _ in 0..3 {
        assert!(show(&mut stage, &mut host, A, &CORNER));
    }
    host.refuse.push(is_submit);
    assert!(!show(&mut stage, &mut host, B, &ALL));
    assert!(show(&mut stage, &mut host, A, &CORNER));
    assert_eq!(host.screen(), only(10), "reste d'une copie refusée");
}

/// La bascule du client d'issue incertaine : l'hôte montre peut-être la
/// cachée. L'image du moteur n'y est copiée qu'une fois l'écran neutre.
#[test]
fn nothing_is_copied_into_an_image_that_may_be_on_screen() {
    let (mut stage, mut host) = started();
    stage.add_all();
    host.refuse.push(is_flush);
    assert_eq!(stage.present(&mut host), Ok(None));
    host.seen.clear();
    host.refuse.push(is_flip);
    assert!(!show(&mut stage, &mut host, A, &ALL));
    assert_eq!(host.seen, only(BLACK), "copie dans l'image montrée");
}

/// Une fois l'écran neutre, la bascule incertaine d'avant est oubliée :
/// l'image suivante du client ne remontre pas l'ancienne d'abord.
#[test]
fn an_uncertain_flip_is_forgotten_once_the_screen_is_neutral() {
    let (mut stage, mut host) = started();
    stage.add_all();
    host.refuse.push(is_flush);
    assert_eq!(stage.present(&mut host), Ok(None));
    host.refuse.push(is_copy);
    assert!(!show(&mut stage, &mut host, A, &ALL));
    assert_eq!(host.screen(), only(BLACK));
    host.guest = 2;
    host.seen.clear();
    assert!(stage.present(&mut host).unwrap().is_some());
    assert_eq!(host.seen, only(2), "ancienne image du client remontrée");
}

/// M5 : la même image, sans rien de visible à refaire : rien ne part.
#[test]
fn nothing_visible_of_the_shown_image_sends_nothing() {
    let (mut stage, mut host) = started();
    assert!(show(&mut stage, &mut host, A, &ALL));
    let commands = host.commands;
    let done = stage.show(picture(A), OUTSIDE.into_iter(), &mut host);
    assert_eq!((done, host.commands), (Ok(Some((0, 0))), commands));
}

/// m2 : présenter sans zone ramène l'image du client.
#[test]
fn a_present_without_damage_brings_the_client_image_back() {
    let (mut stage, mut host) = started();
    assert!(show(&mut stage, &mut host, A, &ALL));
    let done = stage.present(&mut host).unwrap().unwrap();
    assert_eq!(done, (1, AREA as u64));
    assert_eq!(host.screen(), only(1));
    assert_eq!(stage.present(&mut host), Ok(Some((0, 0))));
}

/// Tirage : refus au hasard, offres qui finissent, présentations des deux
/// côtés. L'écran ne porte jamais que le client tel que présenté, une
/// offre vivante ou le neutre.
#[test]
fn fuzz_only_live_offers_and_presented_images_are_on_screen() {
    campaign("gpu-scene", |rng| {
        let (mut stage, mut host) = started();
        let mut live = BTreeSet::from([A, B]);
        let mut next = 0x300;
        for _ in 0..rng.below(40) {
            if rng.chance(1, 4) {
                let refusals: [Refusal; 5] =
                    [is_submit, is_flush, is_scanout, is_destroy, |command| {
                        matches!(command, Command::Transfer { .. })
                    }];
                host.refuse = vec![refusals[rng.below(5) as usize]];
            }
            let resource = *live.iter().next_back().unwrap();
            let result = match rng.below(5) {
                0 => {
                    host.guest = (host.guest + 1) % 9 + 1;
                    stage.add_all();
                    stage.present(&mut host).map(|_| ())
                }
                1 => {
                    live.remove(&resource);
                    live.insert(next);
                    host.blobs.insert(next, next);
                    next += 1;
                    let kept = live.clone();
                    let result = stage.retire(|name| kept.contains(&name), &mut host);
                    host.blobs.remove(&resource);
                    result.map(|_| ())
                }
                2 => stage.prepare(&mut host).map(|_| ()),
                _ => stage
                    .show(picture(resource), ALL.into_iter(), &mut host)
                    .map(|_| ()),
            };
            if result.is_err() {
                // Le pilote meurt, la carte est remise à zéro.
                return;
            }
            let screen = host.screen();
            assert_eq!(screen.len(), 1, "image mêlée : {screen:?}");
            let colour = *screen.first().unwrap();
            let of_live = live.iter().any(|name| host.blobs[name] == colour);
            assert!(
                colour < 10 || of_live,
                "pixel {colour} d'une offre finie à l'écran"
            );
        }
    });
}
