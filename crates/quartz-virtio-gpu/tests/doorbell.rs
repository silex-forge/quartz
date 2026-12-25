//! La sonnette entre le fil des interruptions et le fil principal du
//! pilote : une interruption arrivée pendant un lot ne réveille pas le
//! fil principal, et n'est jamais perdue (relecture de la 0.36.0, m1).
#![allow(clippy::unwrap_used, clippy::panic, clippy::arithmetic_side_effects)]

use quartz_virtio_gpu::doorbell::Doorbell;
use std::sync::Arc;
use std::thread;

#[test]
fn outside_a_batch_an_interrupt_wakes_the_main_thread() {
    let bell = Doorbell::new();
    assert!(!bell.take());
    assert!(bell.rung());
    assert!(bell.take());
    // Vue une fois.
    assert!(!bell.take());
}

#[test]
fn during_a_batch_an_interrupt_waits_for_its_end() {
    let bell = Doorbell::new();
    bell.begin();
    // Retours du lot : aucun réveil du fil principal.
    assert!(!bell.rung());
    assert!(!bell.rung());
    bell.end();
    // Vue après le lot, une fois.
    assert!(bell.take());
    assert!(!bell.take());
    // Hors lot, de nouveau un réveil.
    assert!(bell.rung());
}

#[test]
fn an_interrupt_racing_the_end_of_a_batch_is_never_lost() {
    // Quel que soit l'entrelacement, l'interruption réveille le fil
    // principal, ou le fil principal la voit après la fin du lot.
    let rounds = if cfg!(miri) { 64 } else { 20_000 };
    for _ in 0..rounds {
        let bell = Arc::new(Doorbell::new());
        let irq = {
            let bell = Arc::clone(&bell);
            thread::spawn(move || bell.rung())
        };
        bell.begin();
        bell.end();
        let seen = bell.take();
        let woke = irq.join().unwrap();
        assert!(woke || seen, "interruption perdue");
    }
}

/// Une relecture de la configuration, telle que le pilote la fait : ses
/// lots sonnent eux-mêmes (retours de la file) ; `changes` sont les
/// changements de définition encore à venir, dont l'un peut arriver
/// pendant la relecture.
struct Card<'a> {
    bell: &'a Doorbell,
    /// Définitions changées pas encore vues par une relecture.
    unseen: u32,
    /// Changements qui arriveront pendant les relectures suivantes.
    coming: u32,
    reads: u32,
}

impl Card<'_> {
    fn follow(&mut self) {
        self.reads += 1;
        // La relecture voit ce qui a changé avant elle.
        let changed = self.unseen > 0;
        self.unseen = 0;
        if changed {
            // Nouvelle image : des lots, qui sonnent.
            self.bell.begin();
            self.bell.rung();
            if self.coming > 0 {
                // Un second changement pendant ces lots : il sonne aussi.
                self.coming -= 1;
                self.unseen += 1;
                self.bell.rung();
            }
            self.bell.end();
        }
    }
}

#[test]
fn a_change_during_the_follow_of_the_first_is_followed_too() {
    // Relecture du correctif, D1 : au repos, un changement de définition
    // réveille le pilote ; un second arrive pendant les lots de la
    // relecture du premier. Il doit être relu sans attendre un appel.
    let bell = Doorbell::new();
    let mut card = Card {
        bell: &bell,
        unseen: 1,
        coming: 1,
        reads: 0,
    };
    assert!(bell.rung());
    assert!(bell.take());
    assert!(bell.settle(8, || card.follow()));
    assert_eq!(card.unseen, 0, "second changement jamais relu");
    // Premier, second, puis une relecture qui ne trouve rien.
    assert_eq!(card.reads, 3);
    assert!(!bell.take());
}

#[test]
fn a_storm_of_changes_stops_after_the_bound_and_stays_rung() {
    let bell = Doorbell::new();
    let mut card = Card {
        bell: &bell,
        unseen: 1,
        coming: u32::MAX,
        reads: 0,
    };
    assert!(!bell.settle(4, || card.follow()));
    assert_eq!(card.reads, 4);
    // La sonnette reste levée : l'appel suivant relira.
    assert!(bell.take());
}

#[test]
fn nothing_changed_one_read_is_enough() {
    let bell = Doorbell::new();
    let mut reads = 0;
    assert!(bell.settle(8, || reads += 1));
    assert_eq!(reads, 1);
}

/// Relecture d'Opale, M6 : une définition change pendant un lot fait hors
/// d'un appel (l'image d'un moteur qui quitte l'écran). Le fil principal
/// n'est pas réveillé : c'est à lui de relire avant de dormir.
#[test]
fn a_change_during_a_batch_outside_any_call_is_followed_before_sleeping() {
    let bell = Doorbell::new();
    let mut card = Card {
        bell: &bell,
        unseen: 1,
        coming: 0,
        reads: 0,
    };
    bell.begin();
    assert!(!bell.rung(), "réveil pendant un lot");
    bell.end();
    assert_eq!(bell.relieve(8, || card.follow()), Some(true));
    assert_eq!(card.unseen, 0);
    // Rien n'a sonné depuis : le fil peut dormir, sans relire.
    let reads = card.reads;
    assert_eq!(bell.relieve(8, || card.follow()), None);
    assert_eq!(card.reads, reads);
    // Une tempête : la borne est dite, la sonnette reste levée.
    let mut storm = Card {
        bell: &bell,
        unseen: 1,
        coming: u32::MAX,
        reads: 0,
    };
    bell.rung();
    assert_eq!(bell.relieve(4, || storm.follow()), Some(false));
    assert!(bell.take());
}
