//! L'examen entier et le compte rendu des registres. La carte simulée,
//! comme la vraie, n'est vue qu'à travers `Registers` : lire.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

mod commun;

use commun::{Card, HOME};
use quartz_essai::campaign;
use quartz_igd::{Abstain, Pipe, Reading, Refreshed, WATCH_NS, dump, regs, survey};

#[test]
fn un_ecran_compris_donne_un_plan() {
    let mut card = Card::new();
    let outcome = survey(&mut card);
    assert_eq!(outcome.firmware.unwrap().surface, HOME);
    assert_eq!(outcome.stolen.unwrap().bytes, 104 << 20);
    assert_eq!(
        outcome.refreshed,
        Some(Refreshed {
            frames: 31,
            ns: WATCH_NS
        })
    );
    assert_eq!(outcome.verdict.unwrap().first, 256);
}

/// Chaque part est dite, même quand une autre suffit à s'abstenir.
#[test]
fn une_abstention_ne_cache_pas_le_reste() {
    let mut card = Card::new();
    card.set(regs::STOLEN_ACCESS, 0);
    let outcome = survey(&mut card);
    assert!(outcome.firmware.is_ok() && outcome.refreshed.is_some());
    assert_eq!(outcome.stolen, Err(Abstain::StolenClosed));
    assert_eq!(outcome.verdict, Err(Abstain::StolenClosed));

    let mut card = Card::new();
    card.set(regs::PSR_CTL, 1 << 31);
    card.set(regs::STOLEN_ACCESS, 0);
    let outcome = survey(&mut card);
    assert_eq!(outcome.firmware, Err(Abstain::SelfRefresh));
    assert_eq!(outcome.refreshed, None);
    assert_eq!(outcome.stolen, Err(Abstain::StolenClosed));
    // La première raison.
    assert_eq!(outcome.verdict, Err(Abstain::SelfRefresh));

    let mut card = Card::new();
    card.set(regs::STOLEN_RESERVED, 0x6200_0000 | 3 << 7 | 1);
    card.set(regs::GGC, 1 << 8 | 0xC0);
    assert_eq!(survey(&mut card).verdict, Err(Abstain::Room));
}

#[test]
fn un_balayage_fige_ou_sans_horloge_est_une_abstention() {
    let mut card = Card::new();
    card.frozen = true;
    let outcome = survey(&mut card);
    assert_eq!(outcome.refreshed.unwrap().frames, 0);
    assert_eq!(outcome.verdict, Err(Abstain::Still));

    let mut card = Card::new();
    card.timeless = true;
    let outcome = survey(&mut card);
    assert_eq!(outcome.refreshed, None);
    assert_eq!(outcome.verdict, Err(Abstain::Still));
}

/// Constat I13 : l'état ne doit pas changer pendant l'examen.
#[test]
fn un_ecran_qui_change_pendant_l_examen_est_une_abstention() {
    for change in [
        (regs::PLANE_SURF, HOME + 0x1000),
        (regs::PLANE_SURFLIVE, HOME + 0x1000),
        (regs::PLANE_STRIDE, 5),
        (regs::PLANE_CTL, 0),
    ] {
        let mut card = Card::new();
        card.later = Some(change);
        assert_eq!(
            survey(&mut card).verdict,
            Err(Abstain::Changed),
            "{change:?}"
        );
    }
}

fn readings(card: &mut Card) -> Vec<Reading> {
    let mut all = Vec::new();
    dump(card, &mut |reading| all.push(reading));
    all
}

#[test]
fn le_compte_rendu_dit_les_registres_dans_l_ordre_du_releve() {
    let mut card = Card::new();
    // Un plan 3 allumé se dit aussi ; le plan 2, éteint, non.
    card.set(regs::PLANE_CTL + 0x200, 1 << 31 | 7);
    let all = readings(&mut card);
    let common = regs::COMMON.len();
    let pipe = regs::PIPE.len() + 1;
    assert_eq!(all.len(), common + pipe + 2 * regs::PLANE.len());
    assert!(all[..common].iter().all(|r| r.pipe.is_none()));
    assert!(all[common..].iter().all(|r| r.pipe == Some(Pipe::A)));
    let find = |plane, name: &[u8]| {
        all.iter()
            .find(|r| r.plane == plane && r.name == name)
            .map(|r| r.value)
    };
    assert_eq!(find(0, b"GMD_ID_DISPLAY"), Some(14 << 22 | 8));
    assert_eq!(find(1, b"SURF"), Some(HOME));
    assert_eq!(find(3, b"CTL"), Some(1 << 31 | 7));
    assert_eq!(find(2, b"CTL"), None);
    // Le plan 1 se dit même éteint : c'est lui que l'on cherche.
    card.set(regs::PLANE_CTL, 0);
    let all = readings(&mut card);
    assert!(all.iter().any(|r| r.plane == 1 && r.name == b"CTL"));
}

#[test]
fn un_tuyau_allume_dit_ses_plans_un_tuyau_eteint_non() {
    let mut card = Card::new();
    card.set(regs::PWR_WELL_CTL1, 1 | 1 << 10 | 1 << 14);
    let all = readings(&mut card);
    let of = |pipe| all.iter().filter(|r| r.pipe == Some(pipe)).count();
    assert_eq!(of(Pipe::A), regs::PIPE.len() + 1 + regs::PLANE.len());
    // Alimenté, transcodeur éteint : ses registres, pas ses plans.
    assert_eq!(of(Pipe::C), regs::PIPE.len() + 1);
    // Sans courant : rien n'y est lu.
    assert_eq!((of(Pipe::B), of(Pipe::D)), (0, 0));
    assert!(!card.reads.contains(&Pipe::B.at(regs::TRANSCONF)));
    // Le puits commun coupé : aucun tuyau.
    card.set(regs::PWR_WELL_CTL1, 1 << 10);
    assert_eq!(readings(&mut card).len(), regs::COMMON.len());
}

/// D'une carte muette ou d'une autre version, seule la version est lue.
#[test]
fn une_carte_inconnue_n_est_lue_qu_a_sa_version() {
    for version in [u32::MAX, 0, 20 << 22, 14 << 22 | 1 << 14] {
        let mut card = Card::new();
        card.set(regs::GMD_ID_DISPLAY, version);
        assert_eq!(readings(&mut card).len(), 1);
        let outcome = survey(&mut card);
        assert!(outcome.verdict.is_err());
        assert_eq!(outcome.stolen.err(), outcome.firmware.err());
        assert!(card.reads.iter().all(|&at| at == regs::GMD_ID_DISPLAY));
    }
}

/// Des registres au hasard : ni panique, ni lecture hors des deux
/// mébioctets prêtés, ni compte rendu sans fin.
#[test]
fn fuzz_l_examen_reste_dans_les_registres_pretes() {
    campaign("igd-examen", |source| {
        let mut card = Card::new();
        let known: Vec<u32> = card.registers.keys().copied().collect();
        for _ in 0..4 {
            let register = known[source.below(known.len() as u64) as usize];
            card.set(register, source.next_u32());
        }
        assert!(readings(&mut card).len() <= 13 + 4 * (16 + 5 * 7));
        let _ = survey(&mut card);
        assert!(card.reads.iter().all(|&at| at % 4 == 0 && at < 2 << 20));
    });
}
