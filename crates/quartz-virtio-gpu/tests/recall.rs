//! La reprise d'une mémoire confiée : une à la fois, son issue prise une fois.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::atomic::Ordering;

use quartz_virtio_gpu::recall::Recall;

#[test]
fn one_recall_at_a_time_and_its_outcome_taken_once() {
    let recall = Recall::new();
    // Une issue que personne n'a demandée ne dit rien de fait.
    recall.finish(true);
    assert_eq!(recall.take(), None);
    let idle = recall.asked().unwrap_err();
    assert_eq!(recall.word().load(Ordering::SeqCst), idle);
    for done in [true, false] {
        assert!(recall.ask(7));
        assert_eq!((recall.asked(), recall.take()), (Ok(7), None));
        // Pas finie : la suivante attend, et ne prend pas sa place.
        assert!(!recall.ask(8));
        assert_eq!(recall.asked(), Ok(7));
        recall.finish(done);
        assert!(recall.asked().is_err());
        // Finie, mais personne ne l'a su : la suivante attend encore.
        assert!(!recall.ask(8));
        recall.finish(!done);
        assert_eq!((recall.take(), recall.take()), (Some(done), None));
    }
}

/// Relit jusqu'à une valeur, sans fin seulement en apparence : une issue
/// perdue fait échouer l'essai.
fn until<T>(mut read: impl FnMut() -> Option<T>) -> T {
    for _ in 0..5_000_000 {
        if let Some(value) = read() {
            return value;
        }
        std::thread::yield_now();
    }
    panic!("l'autre fil n'a rien dit")
}

/// Entre deux fils : chaque issue est celle de la poignée demandée.
#[test]
fn an_outcome_is_that_of_the_handle_asked_for() {
    let rounds = if cfg!(miri) { 50 } else { 20_000 };
    let recall = Recall::new();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..rounds {
                let handle = until(|| recall.asked().ok());
                recall.finish(handle % 3 != 0);
            }
        });
        for handle in 0..rounds {
            assert!(recall.ask(handle));
            let done = until(|| recall.take());
            assert_eq!(done, handle % 3 != 0);
        }
    });
}
