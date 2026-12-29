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

use std::collections::BTreeSet;

use commun::{Card, HOME};
use quartz_essai::campaign;
use quartz_igd::{
    Abstain, Pipe, Reading, Refreshed, WATCH_NS, dump, examine, regs, situate, stolen, survey,
};
use quartz_wire::registry::{DISPLAY_PLANE, DISPLAY_RUNS};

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

    for (timeless, refused) in [(true, false), (false, true)] {
        let mut card = Card::new();
        (card.timeless, card.refused) = (timeless, refused);
        let outcome = survey(&mut card);
        assert_eq!(outcome.refreshed, None);
        assert_eq!(outcome.verdict, Err(Abstain::Clock));
    }
}

/// Un compteur qui recule, qui bondit, qui se traîne, ou une attente
/// écourtée ne prouvent aucun balayage.
#[test]
fn un_compteur_ou_une_duree_invraisemblables_sont_une_abstention() {
    // Le compteur part de 100 ; l'attente dure 500 ms.
    for (count, verdict) in [
        (99, Err(Abstain::Rate)),
        (u32::MAX, Err(Abstain::Rate)),
        (100 + 501, Err(Abstain::Rate)),
        (100 + 500, Err(Abstain::Rate)),
        (100 + 499, Ok(())),
        (100 + 11, Ok(())),
        // Vingt par seconde, ou un peu moins : le compte ne le dit pas.
        (100 + 10, Err(Abstain::Rate)),
        (100, Err(Abstain::Still)),
    ] {
        let mut card = Card::new();
        card.later = Some((regs::PIPE_FRMCOUNT, count));
        assert_eq!(survey(&mut card).verdict.map(|_| ()), verdict, "{count}");
    }
    // Onze limites vues en 501 ms : dix périodes de 50 ms au plus n'y suffisent
    // plus.
    for (late, verdict) in [(0, Ok(())), (1_000_000, Err(Abstain::Rate))] {
        let mut card = Card::new();
        card.later = Some((regs::PIPE_FRMCOUNT, 100 + 11));
        card.late = late;
        assert_eq!(survey(&mut card).verdict.map(|_| ()), verdict, "{late}");
    }
    let mut card = Card::new();
    card.hasty = true;
    let outcome = survey(&mut card);
    assert_eq!(outcome.refreshed.unwrap().ns, WATCH_NS / 10);
    assert_eq!(outcome.verdict, Err(Abstain::Clock));
}

/// Un relevé pris sur un état qui a changé ne vaut rien : c'est dit, et
/// c'est une abstention, même si l'écran n'était déjà pas compris.
#[test]
fn un_etat_qui_change_ailleurs_que_sur_le_plan_est_vu() {
    for change in [
        (regs::PWR_WELL_CTL1, 1 | 1 << 10 | 1 << 14),
        (regs::PWR_WELL_CTL1, 1 | 1 << 10 | 1 << 11),
        (regs::PWR_WELL_CTL1, u32::MAX),
        (regs::DC_STATE_EN, 1),
        (regs::PSR_CTL, 1 << 31),
        (regs::FBC_CTL_A, 1 << 31),
        (regs::PLANE_CTL + 0x200, 1 << 31),
        (regs::GGC, 3 << 8 | 0xC0),
        (regs::GMD_ID_DISPLAY, u32::MAX),
    ] {
        let mut card = Card::new();
        card.later = Some(change);
        let outcome = survey(&mut card);
        assert!(!outcome.steady, "{change:x?}");
        assert_eq!(outcome.verdict, Err(Abstain::Changed), "{change:x?}");
    }
    // Un réglage du plan ou du tuyau, même d'un bit qui ne décide de rien.
    for register in [
        regs::PLANE_CTL,
        regs::PLANE_STRIDE,
        regs::PLANE_SIZE,
        regs::PLANE_POS,
        regs::PLANE_OFFSET,
        regs::TRANSCONF,
    ] {
        let mut card = Card::new();
        let kept = card.registers.get(&register).copied().unwrap_or(0);
        card.later = Some((register, kept ^ 1 << 19));
        assert_eq!(
            survey(&mut card).verdict,
            Err(Abstain::Changed),
            "{register:#x}"
        );
    }
    assert!(survey(&mut Card::new()).steady);
}

/// Le verdict vaut pour le relevé écrit au journal : une lecture qui ment
/// une seule fois, à n'importe quel moment de l'examen, ne laisse jamais un
/// verdict favorable.
#[test]
fn une_seule_lecture_incoherente_n_importe_quand_est_une_abstention() {
    let mut card = Card::new();
    assert!(survey(&mut card).verdict.is_ok());
    let mut told = 0;
    // Sous Miri, une lecture sur vingt-trois : les mêmes chemins, vingt fois
    // plus lents.
    let step = if cfg!(miri) { 23 } else { 1 };
    for (rank, &register) in card.reads.iter().enumerate().step_by(step) {
        // Le compteur d'images a son essai ; un état volatil a le droit de
        // bouger.
        if register == regs::PIPE_FRMCOUNT || regs::is_volatile(register) {
            continue;
        }
        let truth = Card::new().registers.get(&register).copied().unwrap_or(0);
        for lie in [u32::MAX, !truth, truth ^ 1 << 19] {
            let mut card = Card::new();
            card.glitches = vec![(rank, lie)];
            let outcome = survey(&mut card);
            assert!(!outcome.steady, "lecture {rank}, {register:#x}");
            assert_eq!(outcome.verdict, Err(Abstain::Changed), "lecture {rank}");
            told += 1;
        }
    }
    // Deux relevés d'un tuyau et d'un plan.
    assert!(cfg!(miri) || told > 2 * 3 * 30, "{told}");
}

/// Un registre lu deux fois dans le relevé, et jamais pareil : le même
/// mensonge aux deux relevés les laisse égaux, mais incohérents.
#[test]
fn deux_releves_egaux_mais_incoherents_sont_une_abstention() {
    let mut card = Card::new();
    let _ = survey(&mut card);
    let ranks = card.reads.iter().enumerate();
    let ranks: Vec<usize> = ranks
        .filter_map(|(rank, at)| (*at == regs::TRANSCONF).then_some(rank))
        .collect();
    assert_eq!(ranks.len(), 4);
    let mut card = Card::new();
    card.glitches = vec![(ranks[1], 0xC008_0000), (ranks[3], 0xC008_0000)];
    assert_eq!(survey(&mut card).verdict, Err(Abstain::Changed));
}

/// Seuls les états d'auto-rafraîchissement et de sous-alimentation peuvent
/// bouger, sur tous les tuyaux.
#[test]
fn un_etat_volatil_peut_bouger() {
    let volatile = |name: &[u8]| name.ends_with(b"_STATUS") || name == b"UNDERRUN_DBG1";
    for (name, register) in regs::PIPE {
        for pipe in [Pipe::A, Pipe::B, Pipe::C, Pipe::D] {
            assert_eq!(regs::is_volatile(pipe.at(register)), volatile(name));
        }
        if volatile(name) {
            let mut card = Card::new();
            card.later = Some((register, 7));
            assert!(survey(&mut card).verdict.is_ok(), "{register:#x}");
        }
    }
}

/// Le cas de la relecture : les deux états concordent, mais le relevé du
/// milieu n'a vu aucun tuyau.
#[test]
fn un_releve_sans_tuyau_entre_deux_etats_egaux_est_une_abstention() {
    let mut card = Card::new();
    let _ = survey(&mut card);
    let wells = |(rank, at): (usize, &u32)| (*at == regs::PWR_WELL_CTL1).then_some(rank);
    let ranks: Vec<usize> = card.reads.iter().enumerate().filter_map(wells).collect();
    for rank in ranks {
        let mut card = Card::new();
        card.glitches = vec![(rank, 0)];
        assert_eq!(
            survey(&mut card).verdict,
            Err(Abstain::Changed),
            "lecture {rank}"
        );
    }
}

/// Les puits d'alimentation : un registre muet n'allume pas tous les
/// tuyaux, et rien n'est lu d'un tuyau quand la carte peut s'endormir.
#[test]
fn des_puits_muets_ou_une_carte_qui_peut_dormir_arretent_le_releve() {
    for (register, value, why) in [
        (regs::PWR_WELL_CTL1, u32::MAX, Abstain::Unreachable),
        (regs::DC_STATE_EN, u32::MAX, Abstain::Unreachable),
        (regs::DC_STATE_EN, 2, Abstain::PowerSaving),
    ] {
        let mut card = Card::new();
        card.set(register, value);
        assert_eq!(readings(&mut card).len(), regs::COMMON.len());
        assert_eq!(survey(&mut card).verdict, Err(why));
        assert!(!card.reads.contains(&regs::TRANSCONF), "{register:x}");
    }
}

/// Le relevé est pris d'un trait, avant l'attente, puis redit sans relire
/// la carte.
#[test]
fn le_releve_garde_ce_qu_il_a_lu() {
    let mut card = Card::new();
    card.set(regs::PLANE_CTL + 0x200, 1 << 31 | 7);
    let direct = readings(&mut card);
    card.later = Some((regs::PIPESRC, 0));
    let outcome = survey(&mut card);
    let read = card.reads.len();
    let mut kept = Vec::new();
    outcome.tape.tell(&mut |reading| kept.push(reading));
    assert_eq!(kept, direct);
    assert_eq!(card.reads.len(), read);
}

/// Les bases physiques ne sortent qu'à qui les demande.
#[test]
fn les_bases_physiques_sont_masquees() {
    let mut card = Card::new();
    card.set(regs::STOLEN_RESERVED, 0x6800_0181);
    card.set(regs::STOLEN_RESERVED + 4, 0x12);
    let all = readings(&mut card);
    let text = |name: &[u8], bases| {
        let found = all.iter().find(|r| r.name == name).unwrap();
        String::from_utf8(found.digits(bases).concat()).unwrap()
    };
    assert_eq!(text(b"STOLEN_RESERVED", false), "***00181");
    assert_eq!(text(b"STOLEN_RESERVED", true), "68000181");
    assert_eq!(text(b"STOLEN_RESERVED_HI", false), "********");
    assert_eq!(text(b"GSMBASE", false), "***00000");
    assert_eq!(text(b"GSMBASE_HI", false), "********");
    assert_eq!(text(b"DSMBASE", false), "***00000");
    assert_eq!(text(b"DSMBASE_HI", false), "********");
    // Ni la taille, ni l'adresse graphique ne sont des bases physiques.
    assert_eq!(text(b"GGC", false), "000004c0");
    assert_eq!(text(b"SURF", false), "f0000000");
    assert_eq!(all.iter().filter(|r| r.hidden != 0).count(), 6);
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

/// Le gestionnaire ne cherche la mémoire volée que d'une carte connue : d'une autre,
/// seule la version est lue.
#[test]
fn la_memoire_volee_ne_se_cherche_que_d_une_carte_connue() {
    for (version, why) in [
        (u32::MAX, Abstain::Unreachable),
        (20 << 22, Abstain::Version),
        (14 << 22 | 1 << 14, Abstain::Version),
    ] {
        let mut card = Card::new();
        card.set(regs::GMD_ID_DISPLAY, version);
        assert_eq!(situate(&mut card), Err(why));
        assert_eq!(card.reads, [regs::GMD_ID_DISPLAY]);
    }
    let mut card = Card::new();
    let place = situate(&mut card);
    assert_eq!(place, stolen(&mut Card::new()));
    assert!(place.is_ok());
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
        let outcome = survey(&mut card);
        // Une carte qui ne change pas, si étrange soit-elle, est stable.
        assert!(outcome.steady);
        let direct = readings(&mut card);
        let mut kept = Vec::new();
        outcome.tape.tell(&mut |reading| kept.push(reading));
        assert_eq!(kept, direct);
        assert!(card.reads.iter().all(|&at| at % 4 == 0 && at < 2 << 20));
    });
}

/// Le relevé le plus long, tout allumé, tient dans ce qui est gardé.
#[test]
fn le_plus_long_releve_est_garde_entier() {
    let mut card = Card::new();
    card.set(regs::PWR_WELL_CTL1, 1 | 0x55 << 10);
    for pipe in [Pipe::A, Pipe::B, Pipe::C, Pipe::D] {
        card.set(pipe.at(regs::TRANSCONF), 0xC000_0000);
        for plane in 0..regs::PLANES {
            let at = regs::PLANE_CTL + plane * regs::PLANE_STEP;
            card.set(pipe.at(at), 1 << 31 | plane);
            card.set(pipe.at(at + 0x2C), pipe as u32 * 16 + plane);
        }
    }
    let direct = readings(&mut card);
    assert_eq!(direct.len(), 13 + 4 * (16 + 5 * 7));
    let mut kept = Vec::new();
    survey(&mut card)
        .tape
        .tell(&mut |reading| kept.push(reading));
    assert_eq!(kept, direct);
}

/// Le gestionnaire ne prête d'une carte allumée que quelques pages de
/// registres : l'examen n'en lit pas d'autre, sur aucun tuyau, et chaque
/// page prêtée sert (celle de 0x44000, à la reprise seulement).
#[test]
fn l_examen_ne_lit_que_les_pages_pretees() {
    let mut pages = BTreeSet::from([regs::DE_PIPE_ISR >> 12]);
    for pipe in 0..4 {
        let mut card = Card::new();
        let lit = [
            regs::TRANSCONF,
            regs::TRANS_DDI_FUNC_CTL,
            regs::PIPESRC,
            regs::PLANE_CTL,
            regs::PLANE_STRIDE,
            regs::PLANE_SIZE,
            regs::PLANE_SURF,
            regs::PLANE_SURFLIVE,
            regs::PIPE_FRMCOUNT,
        ];
        let values = lit.map(|register| card.registers.remove(&register).unwrap());
        for (register, value) in lit.into_iter().zip(values) {
            card.set(register + pipe * 0x1000, value);
        }
        // L'horloge de la carte simulée compte sur le tuyau A.
        card.set(regs::PIPE_FRMCOUNT, 100);
        card.set(regs::PWR_WELL_CTL1, 1 | 1 << (10 + 2 * pipe));
        assert!(examine(&mut card).is_ok(), "tuyau {pipe}");
        let _ = survey(&mut card);
        pages.extend(card.reads.iter().map(|offset| offset >> 12));
    }
    let lent: BTreeSet<u32> = DISPLAY_RUNS
        .iter()
        .flat_map(|&(first, pages)| u32::from(first)..u32::from(first + pages))
        .collect();
    assert_eq!(pages, lent);
    assert_eq!(regs::PLANE_SURF >> 12, u32::from(DISPLAY_PLANE));
}
