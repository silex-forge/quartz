//! Ce que le pilote accepte de reprendre : l'écran allumé tel que décrit,
//! et rien d'autre. Un essai par raison de s'abstenir.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

mod commun;

use commun::{Card, DATA, HEIGHT, HOME, TABLE, WIDTH};
use quartz_essai::campaign;
use quartz_igd::{Abstain, Pipe, Stolen, examine, look, regs, stolen};

#[test]
fn l_ecran_du_micrologiciel_est_decrit() {
    let firmware = examine(&mut Card::new()).unwrap();
    assert_eq!(firmware.pipe, Pipe::A);
    assert_eq!((firmware.width, firmware.height), (WIDTH, HEIGHT));
    assert_eq!(firmware.stride, WIDTH * 4);
    assert_eq!(firmware.surface, HOME);
    assert_eq!(firmware.step, 8);
}

#[test]
fn un_autre_tuyau_se_lit_a_ses_registres() {
    let mut card = Card::new();
    let moved: Vec<(u32, u32)> = card
        .registers
        .iter()
        .filter(|&(&at, _)| (0x6_0000..0x7_1000).contains(&at))
        .map(|(&at, &value)| (at, value))
        .collect();
    for (at, value) in moved {
        card.set(at, 0);
        card.set(at + 0x1000, value);
    }
    // Le puits d'alimentation du tuyau B, et lui seul.
    card.set(regs::PWR_WELL_CTL1, 1 | 1 << 12);
    let firmware = examine(&mut card).unwrap();
    assert_eq!(firmware.pipe, Pipe::B);
    assert_eq!(firmware.pipe.at(regs::PLANE_SURF), 0x7119C);
}

/// Chaque doute, son motif.
#[test]
fn au_moindre_doute_le_pilote_s_abstient() {
    let on = 0x8000_0000;
    let linear = on | 4 << 24;
    let cases: &[(u32, u32, Abstain)] = &[
        (regs::GMD_ID_DISPLAY, u32::MAX, Abstain::Unreachable),
        (regs::GMD_ID_DISPLAY, 20 << 22, Abstain::Version),
        (regs::GMD_ID_DISPLAY, 14 << 22 | 1 << 14, Abstain::Version),
        (regs::DC_STATE_EN, 1, Abstain::PowerSaving),
        (regs::DC_STATE_EN, 1 << 3, Abstain::PowerSaving),
        (regs::PWR_WELL_CTL1, 1, Abstain::NoPipe),
        (regs::PWR_WELL_CTL1, 1 << 10, Abstain::NoPipe),
        (regs::TRANSCONF, 0, Abstain::NoPipe),
        (regs::TRANSCONF, on, Abstain::NoPipe),
        (regs::TRANS_DDI_FUNC_CTL, 0, Abstain::NoPipe),
        (regs::PLANE_CTL, 4 << 24, Abstain::NoPlane),
        (regs::PLANE_CTL, on | 2 << 24, Abstain::Format),
        (regs::PLANE_CTL, on | 4 << 24 | 1 << 23, Abstain::Format),
        (regs::PLANE_CTL, linear | 1 << 20, Abstain::Format),
        (regs::PLANE_CTL, linear | 1 << 10, Abstain::Layout),
        (regs::PLANE_CTL, linear | 5 << 10, Abstain::Layout),
        (regs::PLANE_CTL, linear | 1 << 15, Abstain::Layout),
        (regs::PLANE_CTL, linear | 1 << 4, Abstain::Layout),
        (regs::PLANE_CTL, linear | 2, Abstain::Layout),
        (regs::PLANE_CTL, linear | 1 << 3, Abstain::Layout),
        (regs::PLANE_CTL, linear | 1 << 8, Abstain::Layout),
        (regs::PLANE_CTL, linear | 1 << 9, Abstain::Layout),
        (regs::PLANE_CTL, linear | 1 << 21, Abstain::Layout),
        (regs::PLANE_CTL + 0x100, on, Abstain::OtherPlane),
        (regs::PLANE_CTL + 0x400, on, Abstain::OtherPlane),
        (regs::CURSOR_CTL, 0x27, Abstain::OtherPlane),
        (regs::PLANE_POS, 1, Abstain::Place),
        (regs::PLANE_OFFSET, 1 << 16, Abstain::Place),
        (
            regs::PLANE_SIZE,
            (HEIGHT - 1) << 16 | (WIDTH - 2),
            Abstain::Place,
        ),
        (regs::PIPESRC, 0, Abstain::Place),
        (regs::PLANE_STRIDE, WIDTH * 4 / 64 - 1, Abstain::Place),
        (regs::PLANE_SURF, HOME | 4, Abstain::Moving),
        (regs::PLANE_SURF, HOME + 0x1000, Abstain::Moving),
        (regs::PLANE_SURFLIVE, 0, Abstain::Moving),
        (regs::PSR_CTL, on, Abstain::SelfRefresh),
        (regs::PSR2_CTL, on, Abstain::SelfRefresh),
        (regs::TRANS_DP2_CTL, 1 << 30, Abstain::SelfRefresh),
        (regs::VRR_CTL, on, Abstain::VariableRate),
        (regs::FBC_CTL_A, on, Abstain::Compression),
        (regs::FBC_CTL_B, on, Abstain::Compression),
        (regs::DSS_CTL1, 1 << 29, Abstain::Joined),
        (regs::DSS_CTL1, 1 << 21, Abstain::Joined),
        (regs::DSS_CTL1, 1 << 20, Abstain::Joined),
    ];
    for &(register, value, why) in cases {
        let mut card = Card::new();
        card.set(register, value);
        assert_eq!(examine(&mut card), Err(why), "{register:#x} = {value:#x}");
        assert!(!why.why().is_empty());
    }
}

#[test]
fn une_adresse_qui_porte_des_drapeaux_n_est_pas_comprise() {
    let mut card = Card::new();
    card.set(regs::PLANE_SURF, HOME | 4);
    card.set(regs::PLANE_SURFLIVE, HOME | 4);
    assert_eq!(examine(&mut card), Err(Abstain::Moving));
}

#[test]
fn deux_ecrans_allumes_ne_se_reprennent_pas() {
    let mut card = Card::new();
    card.set(regs::PWR_WELL_CTL1, 1 | 1 << 10 | 1 << 12);
    card.set(regs::TRANSCONF + 0x1000, 0xC000_0000);
    card.set(regs::TRANS_DDI_FUNC_CTL + 0x1000, 0x8000_0000);
    assert_eq!(examine(&mut card), Err(Abstain::SeveralPipes));
}

/// Un tuyau sans courant ne se lit pas : ses registres ne répondent pas.
#[test]
fn les_registres_d_un_tuyau_eteint_ne_sont_pas_lus() {
    struct Strict(Card);
    impl quartz_igd::Registers for Strict {
        fn read(&mut self, offset: u32) -> u32 {
            let pipe_register =
                (0x6_0000..0x6_4000).contains(&offset) || (0x7_0000..0x7_4000).contains(&offset);
            assert!(!pipe_register || offset & 0xF000 == 0, "{offset:#x}");
            self.0.read(offset)
        }
    }
    assert!(examine(&mut Strict(Card::new())).is_ok());
}

#[test]
fn le_regard_dit_ce_qui_a_change() {
    let mut card = Card::new();
    let firmware = examine(&mut card).unwrap();
    let seen = look(&mut card, &firmware);
    assert!(seen.intact);
    assert_eq!((seen.armed, seen.live, seen.frame), (HOME, HOME, 100));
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
        card.set(register, kept ^ 1);
        assert!(!look(&mut card, &firmware).intact, "{register:#x}");
    }
}

#[test]
fn la_memoire_volee_se_lit_dans_les_registres_de_la_carte() {
    let found = stolen(&mut Card::new()).unwrap();
    // 128 Mio, moins 8 réservés en haut, moins la marge de 16.
    assert_eq!(
        found,
        Stolen {
            table: TABLE,
            data: DATA,
            bytes: 104 << 20
        }
    );
    let refused: &[(u32, u32, Abstain)] = &[
        (regs::STOLEN_ACCESS, 0, Abstain::StolenClosed),
        (regs::GGC, 4 << 8 | 0x80, Abstain::StolenUnknown),
        (regs::GGC, 0xC0, Abstain::StolenUnknown),
        (regs::GGC, 5 << 8 | 0xC0, Abstain::StolenUnknown),
        (regs::GGC, 0xFF << 8 | 0xC0, Abstain::StolenUnknown),
        // 4 Mio : rien ne reste sous la marge.
        (regs::GGC, 0xF0 << 8 | 0xC0, Abstain::StolenUnknown),
        (regs::GSMBASE, 0, Abstain::StolenUnknown),
        (regs::DSMBASE, 0x6090_0000, Abstain::StolenUnknown),
        (regs::GSMBASE + 4, u32::MAX, Abstain::StolenUnknown),
        // La partie réservée : pas posée, ailleurs qu'en haut, plus bas que
        // sa taille ne le dit, ou hors de la mémoire volée.
        (
            regs::STOLEN_RESERVED,
            0x6800_0000 | 3 << 7,
            Abstain::StolenUnknown,
        ),
        (
            regs::STOLEN_RESERVED,
            0x6400_0000 | 3 << 7 | 1,
            Abstain::StolenUnknown,
        ),
        (
            regs::STOLEN_RESERVED,
            0x6800_0000 | 2 << 7 | 1,
            Abstain::StolenUnknown,
        ),
        (regs::STOLEN_RESERVED, 3 << 7 | 1, Abstain::StolenUnknown),
        (regs::STOLEN_RESERVED + 4, 1, Abstain::StolenUnknown),
    ];
    for &(register, value, why) in refused {
        let mut card = Card::new();
        card.set(register, value);
        assert_eq!(stolen(&mut card), Err(why), "{register:#x} = {value:#x}");
    }
    // Les petites tailles se comptent par 4 Mio.
    let mut card = Card::new();
    card.set(regs::GGC, 0xFE << 8 | 0xC0);
    card.set(regs::STOLEN_RESERVED, 0x63C0_0000 | 3 << 7 | 1);
    assert_eq!(stolen(&mut card).unwrap().bytes, (60 - 24) << 20);
}

/// Des registres au hasard : jamais de panique, et jamais un écran accepté
/// sans dimensions justes.
#[test]
fn fuzz_des_registres_hostiles_ne_paniquent_pas() {
    campaign("igd-registres", |source| {
        let mut card = Card::new();
        // Ceux que la carte porte, ceux qu'elle rend nuls au repos, et ceux
        // des autres tuyaux.
        let mut known: Vec<u32> = card.registers.keys().copied().collect();
        known.extend([
            regs::DC_STATE_EN,
            regs::PSR_CTL,
            regs::PSR2_CTL,
            regs::TRANS_DP2_CTL,
            regs::VRR_CTL,
            regs::FBC_CTL_A,
            regs::FBC_CTL_B,
            regs::DSS_CTL1,
            regs::CURSOR_CTL,
            regs::PLANE_CTL + regs::PLANE_STEP,
        ]);
        for _ in 0..3 {
            let rank = source.below(known.len() as u64) as usize;
            let register = known[rank];
            let pipe = if (0x6_0000..0x7_1000).contains(&register) {
                source.below(4) as u32 * 0x1000
            } else {
                0
            };
            card.set(register + pipe, source.next_u32());
        }
        if let Ok(firmware) = examine(&mut card) {
            assert!(firmware.width >= 1 && firmware.stride >= firmware.width * 4);
        }
        if let Ok(found) = stolen(&mut card) {
            assert_eq!(found.data, found.table + (8 << 20));
        }
    });
}
