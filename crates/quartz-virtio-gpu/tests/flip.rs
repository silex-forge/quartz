//! Double tampon de l'image de balayage : deux ressources sur les mêmes
//! pages, la cachée reçoit les copies, puis devient la montrée. Un hôte
//! simulé tient les pixels de chaque ressource et ce que la sortie
//! montre : aucune copie ne touche jamais la ressource montrée (pas de
//! déchirure), et après chaque présentation la sortie montre exactement
//! les pages du client.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap
)]

use std::collections::BTreeMap;

use quartz_essai::campaign;
use quartz_fb::{Damage, RawRect};
use quartz_virtio_gpu::accel;
use quartz_virtio_gpu::blit::{self, COPIES_BYTES};
use quartz_virtio_gpu::command::Command;
use quartz_virtio_gpu::display::Mode;
use quartz_virtio_gpu::flip::{FLIP_COMMANDS, Flip};

const SCANOUT: u32 = 0;
const FRONT: u32 = 1;
const BACK: u32 = 3;
const BLOB: u32 = 0x101;
const COPIER: u32 = 2;

fn mode(width: u32, height: u32) -> Mode {
    Mode::new(width, height).unwrap()
}

/// L'hôte de QEMU, réduit à ce qui compte : les pixels de chaque
/// ressource, ses pages, ce que la sortie montre, et chaque image
/// affichée.
struct Host {
    width: u32,
    height: u32,
    resources: BTreeMap<u32, Vec<u32>>,
    attached: BTreeMap<u32, u32>,
    shown: u32,
    flushes: u32,
    /// L'image du blob, et les octets de la soumission en cours.
    blob: Vec<u32>,
    payload: Vec<u8>,
}

impl Host {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            resources: BTreeMap::new(),
            attached: BTreeMap::new(),
            shown: 0,
            flushes: 0,
            blob: Vec::new(),
            payload: Vec::new(),
        }
    }

    /// Joue `commands` contre les pages `guest` ; panique sur toute copie
    /// vers la ressource montrée.
    fn run(&mut self, commands: &[Command], guest: &[u32]) {
        for command in commands {
            match *command {
                Command::Create {
                    id, width, height, ..
                } => {
                    assert_eq!((width, height), (self.width, self.height));
                    assert!(self.resources.insert(id, vec![0; guest.len()]).is_none());
                }
                Command::Attach { id, entries } => {
                    assert!(self.resources.contains_key(&id));
                    assert!(self.attached.insert(id, entries).is_none());
                }
                Command::Detach { id } => {
                    assert!(self.attached.remove(&id).is_some());
                }
                Command::Unref { id } => {
                    assert_ne!(id, self.shown, "ressource montrée détruite");
                    assert!(self.resources.remove(&id).is_some());
                }
                Command::SetScanout { scanout, id, rect } => {
                    assert_eq!(scanout, SCANOUT);
                    if id != 0 {
                        assert!(self.resources.contains_key(&id));
                        assert_eq!((rect.x, rect.y), (0, 0));
                        assert_eq!((rect.width, rect.height), (self.width, self.height));
                    }
                    self.shown = id;
                }
                Command::Transfer { id, rect, offset } => {
                    assert_ne!(
                        id, self.shown,
                        "copie vers la ressource montrée : déchirure"
                    );
                    assert!(self.attached.contains_key(&id));
                    let stride = u64::from(self.width) * 4;
                    assert_eq!(offset, u64::from(rect.y) * stride + u64::from(rect.x) * 4);
                    assert!(
                        rect.x + rect.width <= self.width && rect.y + rect.height <= self.height
                    );
                    let pixels = self.resources.get_mut(&id).unwrap();
                    for y in rect.y..rect.y + rect.height {
                        for x in rect.x..rect.x + rect.width {
                            let at = (y * self.width + x) as usize;
                            pixels[at] = guest[at];
                        }
                    }
                }
                Command::Flush { id, .. } => {
                    assert_eq!(id, self.shown, "affichage d'une ressource cachée");
                    self.flushes += 1;
                }
                Command::Accel(accel::Command::Submit { context, bytes }) => {
                    assert_eq!((context, bytes as usize), (COPIER, self.payload.len()));
                    let words: Vec<u32> = self
                        .payload
                        .chunks_exact(4)
                        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
                        .collect();
                    for copy in words.chunks_exact(22) {
                        let [
                            head,
                            0xF,
                            0,
                            0,
                            to,
                            0,
                            2,
                            x,
                            y,
                            0,
                            w,
                            h,
                            1,
                            from,
                            0,
                            2,
                            sx,
                            sy,
                            0,
                            sw,
                            sh,
                            1,
                        ] = *copy
                        else {
                            panic!("copie mal formée : {copy:?}");
                        };
                        assert_eq!((head, from), (21 << 16 | 16, BLOB));
                        assert_eq!((x, y, w, h), (sx, sy, sw, sh));
                        assert_ne!(to, self.shown, "copie vers la ressource montrée");
                        assert!(w != 0 && h != 0 && x + w <= self.width && y + h <= self.height);
                        let pixels = self.resources.get_mut(&to).unwrap();
                        for y in y..y + h {
                            for x in x..x + w {
                                let at = (y * self.width + x) as usize;
                                pixels[at] = self.blob[at];
                            }
                        }
                    }
                }
                other => panic!("commande inattendue : {other:?}"),
            }
        }
    }

    fn screen(&self) -> &[u32] {
        &self.resources[&self.shown]
    }
}

fn zones(flip: &Flip, rects: &[(u32, u32, u32, u32)]) -> Damage {
    let mut damage = flip.damage().unwrap();
    for &(x0, y0, x1, y1) in rects {
        damage.add(RawRect {
            x0: x0 as i32,
            y0: y0 as i32,
            x1: x1 as i32,
            y1: y1 as i32,
        });
    }
    damage
}

fn present(flip: &mut Flip, host: &mut Host, guest: &[u32], damage: &Damage) -> usize {
    let mut out = [Command::GetDisplayInfo; FLIP_COMMANDS];
    let count = flip.present(damage, SCANOUT, &mut out);
    host.run(&out[..count], guest);
    count
}

#[test]
fn two_distinct_nonzero_resources_are_needed() {
    assert!(Flip::new(0, BACK, mode(64, 48)).is_none());
    assert!(Flip::new(FRONT, 0, mode(64, 48)).is_none());
    assert!(Flip::new(FRONT, FRONT, mode(64, 48)).is_none());
    let flip = Flip::new(FRONT, BACK, mode(64, 48)).unwrap();
    assert_eq!(flip.shown().id(), FRONT);
    assert_eq!(flip.pages(), (64 * 48 * 4_u64).div_ceil(4096));
}

#[test]
fn setup_shows_the_first_resource_whole_and_teardown_undoes_both() {
    let flip = Flip::new(FRONT, BACK, mode(64, 48)).unwrap();
    let guest = vec![0x00FF_0000_u32; 64 * 48];
    let mut host = Host::new(64, 48);
    host.run(&flip.setup(SCANOUT, 5), &guest);
    assert_eq!(host.shown, FRONT);
    assert_eq!(host.attached, BTreeMap::from([(FRONT, 5), (BACK, 5)]));
    assert_eq!(host.resources[&FRONT], guest);
    assert_eq!(host.resources[&BACK], guest);
    assert_eq!(host.flushes, 1);
    host.run(&flip.teardown(SCANOUT), &guest);
    assert_eq!(host.shown, 0);
    assert!(host.resources.is_empty() && host.attached.is_empty());
}

#[test]
fn a_present_copies_into_the_hidden_resource_then_shows_it() {
    let mut flip = Flip::new(FRONT, BACK, mode(64, 48)).unwrap();
    let mut guest = vec![0_u32; 64 * 48];
    let mut host = Host::new(64, 48);
    host.run(&flip.setup(SCANOUT, 1), &guest);
    guest[10 * 64 + 10] = 7;
    let damage = zones(&flip, &[(10, 10, 11, 11)]);
    // Une copie, la bascule, l'affichage.
    assert_eq!(present(&mut flip, &mut host, &guest, &damage), 3);
    assert_eq!(host.shown, BACK);
    assert_eq!(flip.shown().id(), BACK);
    assert_eq!(host.screen(), &guest[..]);
    // La suivante rattrape d'abord, dans l'autre, la zone qu'il n'a pas.
    guest[0] = 9;
    let damage = zones(&flip, &[(0, 0, 1, 1)]);
    assert_eq!(present(&mut flip, &mut host, &guest, &damage), 4);
    assert_eq!(host.shown, FRONT);
    assert_eq!(host.screen(), &guest[..]);
}

#[test]
fn nothing_to_present_sends_nothing_and_does_not_flip() {
    let mut flip = Flip::new(FRONT, BACK, mode(64, 48)).unwrap();
    let guest = vec![0_u32; 64 * 48];
    let mut host = Host::new(64, 48);
    host.run(&flip.setup(SCANOUT, 1), &guest);
    let empty = flip.damage().unwrap();
    assert_eq!(present(&mut flip, &mut host, &guest, &empty), 0);
    assert_eq!(flip.shown().id(), FRONT);
}

#[test]
fn after_a_refused_batch_the_hidden_resource_is_sent_whole() {
    let mut flip = Flip::new(FRONT, BACK, mode(64, 48)).unwrap();
    let mut guest = vec![0_u32; 64 * 48];
    let mut host = Host::new(64, 48);
    host.run(&flip.setup(SCANOUT, 1), &guest);
    // Une présentation réussie : la cachée d'après (FRONT) n'a pas ce
    // pixel, il est dans le retard.
    guest[64 + 1] = 2;
    let damage = zones(&flip, &[(1, 1, 2, 2)]);
    present(&mut flip, &mut host, &guest, &damage);
    assert_eq!(host.shown, BACK);
    // Le lot suivant est refusé avant d'arriver : l'hôte n'a rien vu.
    let mut out = [Command::GetDisplayInfo; FLIP_COMMANDS];
    guest[5] = 3;
    let damage = zones(&flip, &[(5, 0, 6, 1)]);
    let before = flip.shown().id();
    let _ = flip.present(&damage, SCANOUT, &mut out);
    flip.forget();
    // La bascule est défaite : la montrée est celle d'avant le lot, qui
    // tient une image entière.
    assert_eq!(flip.shown().id(), before);
    // La présentation suivante recopie toute l'image dans la cachée : le
    // pixel de la première présentation, que seul le retard d'avant le
    // lot raté connaissait, y est.
    guest[64 * 47] = 4;
    let damage = zones(&flip, &[(0, 47, 1, 48)]);
    present(&mut flip, &mut host, &guest, &damage);
    assert_eq!(host.shown, FRONT);
    assert_eq!(host.screen(), &guest[..]);
    // Et la suivante encore, dans l'autre.
    guest[64 * 20 + 20] = 5;
    let damage = zones(&flip, &[(20, 20, 21, 21)]);
    present(&mut flip, &mut host, &guest, &damage);
    assert_eq!(host.shown, BACK);
    assert_eq!(host.screen(), &guest[..]);
}

#[test]
fn after_a_refused_copy_whose_flip_was_done_nothing_tears() {
    let mut flip = Flip::new(FRONT, BACK, mode(64, 48)).unwrap();
    let mut guest = vec![0_u32; 64 * 48];
    let mut host = Host::new(64, 48);
    host.run(&flip.setup(SCANOUT, 1), &guest);
    guest[3] = 6;
    let damage = zones(&flip, &[(3, 0, 4, 1)]);
    present(&mut flip, &mut host, &guest, &damage);
    // Un vrai refus : la copie est refusée, les commandes suivantes sont
    // faites, la bascule comprise. L'hôte montre la cachée sans ce pixel.
    let mut out = [Command::GetDisplayInfo; FLIP_COMMANDS];
    guest[64 * 10 + 7] = 8;
    let damage = zones(&flip, &[(7, 10, 8, 11)]);
    let count = flip.present(&damage, SCANOUT, &mut out);
    let done: Vec<Command> = out[..count]
        .iter()
        .copied()
        .filter(|command| !matches!(command, Command::Transfer { .. }))
        .collect();
    host.run(&done, &guest);
    assert_eq!(host.shown, FRONT);
    flip.forget();
    assert_eq!(flip.shown().id(), BACK);
    // La présentation suivante remontre d'abord celle que le pilote croit
    // montrée, puis copie dans l'autre : jamais de copie vers ce que
    // l'hôte montre (le faux hôte panique sur une déchirure).
    guest[64 * 30 + 30] = 9;
    let damage = zones(&flip, &[(30, 30, 31, 31)]);
    present(&mut flip, &mut host, &guest, &damage);
    assert_eq!(host.shown, FRONT);
    assert_eq!(host.screen(), &guest[..]);
    guest[64 * 40 + 40] = 10;
    let damage = zones(&flip, &[(40, 40, 41, 41)]);
    present(&mut flip, &mut host, &guest, &damage);
    assert_eq!(host.shown, BACK);
    assert_eq!(host.screen(), &guest[..]);
}

#[test]
fn fuzz_presents_never_tear_and_always_show_the_client_pages() {
    campaign("gpu-bascule", |rng| {
        let (width, height) = (1 + rng.below(96) as u32, 1 + rng.below(64) as u32);
        let mut flip = Flip::new(FRONT, BACK, mode(width, height)).unwrap();
        let mut guest = vec![0_u32; (width * height) as usize];
        let mut host = Host::new(width, height);
        host.run(&flip.setup(SCANOUT, 1), &guest);
        for _ in 0..rng.below(24) {
            // Le client compose dans ses pages, puis présente ces zones
            // (parfois plus de seize : elles sont fusionnées).
            let mut rects = Vec::new();
            for _ in 0..rng.below(20) {
                let x0 = rng.below(u64::from(width)) as u32;
                let y0 = rng.below(u64::from(height)) as u32;
                let x1 = x0 + 1 + rng.below(u64::from(width - x0)) as u32;
                let y1 = y0 + 1 + rng.below(u64::from(height - y0)) as u32;
                let colour = rng.next_u32();
                for y in y0..y1 {
                    for x in x0..x1 {
                        guest[(y * width + x) as usize] = colour;
                    }
                }
                rects.push((x0, y0, x1, y1));
            }
            let damage = zones(&flip, &rects);
            if !damage.is_empty() && rng.chance(1, 6) {
                // Un lot qui n'aboutit pas : l'hôte n'en exécute qu'un
                // début (rien, une partie, ou tout sans la barrière), ou
                // refuse une commande et fait les suivantes (un vrai
                // refus : la bascule peut être faite sans la copie).
                let mut out = [Command::GetDisplayInfo; FLIP_COMMANDS];
                let before = flip.shown().id();
                let count = flip.present(&damage, SCANOUT, &mut out);
                if rng.chance(1, 2) {
                    let done = rng.below(count as u64 + 1) as usize;
                    host.run(&out[..done], &guest);
                } else {
                    let refused = rng.below(count as u64) as usize;
                    let done: Vec<Command> = out[..count]
                        .iter()
                        .enumerate()
                        .filter(|&(at, command)| {
                            at != refused || !matches!(command, Command::Transfer { .. })
                        })
                        .map(|(_, command)| *command)
                        .collect();
                    host.run(&done, &guest);
                }
                flip.forget();
                assert_eq!(flip.shown().id(), before);
                continue;
            }
            let before = flip.shown().id();
            let sent = present(&mut flip, &mut host, &guest, &damage);
            if damage.is_empty() {
                assert_eq!((sent, flip.shown().id()), (0, before));
            } else {
                assert_ne!(flip.shown().id(), before);
                assert!(sent <= FLIP_COMMANDS);
                assert_eq!(host.shown, flip.shown().id());
                assert_eq!(host.screen(), &guest[..]);
            }
        }
    });
}

fn present_blob(flip: &mut Flip, host: &mut Host, damage: &Damage) {
    let mut payload = [0; COPIES_BYTES];
    let (copy, len) = flip.copy_blob(damage, (BLOB, COPIER), &mut payload);
    host.payload = payload[..len].to_vec();
    host.run(&[copy], &[]);
    host.run(&flip.reveal(damage, SCANOUT), &[]);
}

/// Présente les pages du client en deux lots : la copie, puis la bascule.
fn present_apart(flip: &mut Flip, host: &mut Host, guest: &[u32], damage: &Damage) {
    let mut out = [Command::GetDisplayInfo; FLIP_COMMANDS];
    let count = flip.copy_pages(damage, SCANOUT, &mut out);
    let before = host.screen().to_vec();
    host.run(&out[..count], guest);
    assert_eq!(host.screen(), before, "la copie seule a changé l'écran");
    host.run(&flip.reveal(damage, SCANOUT), guest);
}

#[test]
fn the_words_that_say_what_image_a_blob_holds() {
    let words: Vec<u32> = blit::typed(BLOB, (1280, 800), 5376)
        .chunks_exact(4)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
        .collect();
    // Dix mots après l'en-tête ; B8G8R8X8 ; lue par des nuanceurs ;
    // linéaire ; un plan, au début du blob.
    assert_eq!(
        words,
        [10 << 16 | 49, BLOB, 2, 8, 1280, 800, 0, 0, 0, 5376, 0]
    );
}

#[test]
fn the_screen_keeps_what_was_presented_whatever_the_blob_becomes() {
    let mut flip = Flip::new(FRONT, BACK, mode(64, 48)).unwrap();
    let guest = vec![1_u32; 64 * 48];
    let mut host = Host::new(64, 48);
    host.run(&flip.setup(SCANOUT, 1), &guest);
    host.blob = vec![2; 64 * 48];
    // Une seule zone dite : l'origine change, tout est copié quand même.
    let corner = zones(&flip, &[(0, 0, 1, 1)]);
    flip.refresh();
    present_blob(&mut flip, &mut host, &corner);
    assert_eq!(host.screen(), vec![2; 64 * 48]);
    // Le moteur écrit dans son blob : l'écran ne bouge pas.
    host.blob = vec![3; 64 * 48];
    assert_eq!(host.screen(), vec![2; 64 * 48]);
    present_blob(&mut flip, &mut host, &corner);
    assert_eq!(
        host.screen(),
        vec![3; 64 * 48],
        "l'autre ressource, entière aussi"
    );
    // Ensuite, seules les zones dites et le retard.
    host.blob = vec![4; 64 * 48];
    let other = zones(&flip, &[(8, 8, 9, 9)]);
    present_blob(&mut flip, &mut host, &other);
    let changed = host.screen().iter().filter(|p| **p == 4).count();
    assert_eq!(
        changed, 2,
        "la zone dite et celle que cette ressource avait manquée"
    );
    // Retour aux pages du client : entières, dans les deux.
    flip.refresh();
    present_apart(&mut flip, &mut host, &guest, &corner);
    assert_eq!(host.screen(), &guest[..]);
    present(&mut flip, &mut host, &guest, &corner);
    assert_eq!(host.screen(), &guest[..]);
}

#[test]
fn fuzz_presents_from_either_origin_show_that_origin_whole() {
    campaign("gpu-bascule-blob", |rng| {
        let (width, height) = (1 + rng.below(48) as u32, 1 + rng.below(32) as u32);
        let mut flip = Flip::new(FRONT, BACK, mode(width, height)).unwrap();
        let mut guest = vec![0_u32; (width * height) as usize];
        let mut host = Host::new(width, height);
        host.run(&flip.setup(SCANOUT, 1), &guest);
        host.blob = guest.clone();
        let mut from_blob = false;
        for _ in 0..rng.below(24) {
            let blob = rng.chance(1, 2);
            if blob != from_blob {
                flip.refresh();
                from_blob = blob;
            }
            // Au plus seize zones, sur l'origine choisie.
            let mut rects = Vec::new();
            for _ in 0..=rng.below(18) {
                let x0 = rng.below(u64::from(width)) as u32;
                let y0 = rng.below(u64::from(height)) as u32;
                let x1 = x0 + 1 + rng.below(u64::from(width - x0)) as u32;
                let y1 = y0 + 1 + rng.below(u64::from(height - y0)) as u32;
                let colour = rng.next_u32();
                let pixels = if blob { &mut host.blob } else { &mut guest };
                for y in y0..y1 {
                    for x in x0..x1 {
                        pixels[(y * width + x) as usize] = colour;
                    }
                }
                rects.push((x0, y0, x1, y1));
            }
            let damage = zones(&flip, &rects);
            if blob {
                if flip.unsure() {
                    // Une autre image passe à l'écran d'abord.
                    host.shown = 0;
                    flip.offstage();
                }
                present_blob(&mut flip, &mut host, &damage);
                assert_eq!(host.screen(), &host.blob[..]);
            } else {
                present(&mut flip, &mut host, &guest, &damage);
                assert_eq!(host.screen(), &guest[..]);
            }
            if rng.chance(1, 5) {
                // Un lot qui n'aboutit pas, sans rien d'exécuté.
                let mut out = [Command::GetDisplayInfo; FLIP_COMMANDS];
                flip.present(&damage, SCANOUT, &mut out);
                flip.forget();
            }
        }
    });
}

#[test]
fn what_is_not_known_or_not_the_clients_is_said_until_it_is_mended() {
    let mut flip = Flip::new(FRONT, BACK, mode(64, 48)).unwrap();
    let mut host = Host::new(64, 48);
    let guest = vec![1_u32; 64 * 48];
    host.run(&flip.setup(SCANOUT, 1), &guest);
    let damage = zones(&flip, &[(0, 0, 1, 1)]);
    // Deux présentations entières, puis plus rien n'est douteux.
    for _ in 0..2 {
        present(&mut flip, &mut host, &guest, &damage);
    }
    assert!(!flip.stale() && !flip.unsure());
    // Un lot qui n'a pas abouti : on ne sait plus ce que l'hôte montre,
    // jusqu'à la bascule suivante.
    flip.forget();
    assert!(flip.stale() && flip.unsure());
    present(&mut flip, &mut host, &guest, &damage);
    assert!(flip.stale() && !flip.unsure());
    // Une autre image à l'écran : aucune des deux n'est montrée, et les deux
    // sont à recopier.
    present(&mut flip, &mut host, &guest, &damage);
    flip.forget();
    flip.offstage();
    host.shown = 0;
    assert!(!flip.unsure());
    for _ in 0..2 {
        assert!(flip.stale());
        present(&mut flip, &mut host, &guest, &damage);
    }
    assert!(!flip.stale());
    flip.offstage();
    assert!(flip.stale(), "sans refus avant");
}
