// SPDX-License-Identifier: BSD-3-Clause
//! Les arrêts de J3 dits avec leurs valeurs, le départ d'un micrologiciel
//! qui tourne, et les correctifs de la relecture de la 0.39.0, contre
//! l'AX211 simulée de `common::ax211` (mode INT, comme la vraie carte).
//!
//! Après le banc réel du 2026-12-24 (« init stopped at
//! NVM_ACCESS_COMPLETE, the card answered out of bounds », sans dire
//! quelle valeur) : chaque refus dit les registres de cause et les tables
//! d'erreur, le descripteur, ou l'en-tête de la trame ; jamais une charge.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::panic,
    clippy::result_large_err
)]

mod common;

use common::MA_B0;
use common::ax211::{
    Ax211, ERROR_TABLES, LMAC_LOG, Later, MAC, UMAC_LOG, booted, initialize as run, left, pnvm,
    ready, stopped, versioned,
};
use common::fichier::{SAMPLE_VERSIONS, pattern, sample, sample_with_iml};
use quartz_iwlwifi::Error;
use quartz_iwlwifi::boot::{self, Layout, PAGE};
use quartz_iwlwifi::init::{
    self, Bound, Head, LAST_FRAMES, Ready, Refusal, Step, Stopped, Unread, error_table,
};
use quartz_iwlwifi::ucode::Ucode;

// Diagnostic d'un arrêt (0.39.0, après le banc : « init stopped at
// NVM_ACCESS_COMPLETE, the card answered out of bounds », sans dire
// quelle valeur). Chaque refus dit ses valeurs : registres de cause,
// descripteur, ou en-tête de trame, jamais une charge.

#[test]
fn a_firmware_fault_is_told_with_its_causes_and_both_error_tables() {
    let (card, stopped) = stopped(Later::SwError);
    let Some(Refusal::Fault {
        int,
        msix,
        lmac,
        umac,
    }) = stopped.refusal
    else {
        panic!("{:?}", stopped.refusal);
    };
    // La vraie carte est en mode INT : rien dans les causes MSI-X.
    assert_eq!((int & 1 << 25, msix), (1 << 25, 0));
    let (lmac, umac) = (lmac.unwrap(), umac.unwrap());
    assert_eq!((lmac.address, lmac.words), (ERROR_TABLES[0], LMAC_LOG));
    assert_eq!((umac.address, umac.words), (ERROR_TABLES[1], UMAC_LOG));
    assert!(umac.pnvm_missing() && !lmac.pnvm_missing());
    // Lues avant la remise à zéro, l'accès à la MAC tenu.
    assert_eq!(card.refused, None);
    assert!(left(&card));
    // Un micrologiciel en faute n'accuse pas la poignée de main.
    assert_eq!(card.shaken, Some(true));
    assert!(!stopped.handshake);
    assert_eq!(stopped.pnvm, Some(0));
}

#[test]
fn error_tables_at_no_address_or_misaligned_are_not_read() {
    let (mut card, file) = Ax211::later(Later::SwError);
    card.error_tables = [0, ERROR_TABLES[1] + 2];
    let stopped = run(&mut card, &file).unwrap_err();
    assert!(
        matches!(
            stopped.refusal,
            Some(Refusal::Fault {
                lmac: Err(Unread::NoAddress),
                umac: Err(Unread::Elsewhere { .. }),
                ..
            })
        ),
        "{:?}",
        stopped.refusal
    );
    assert_eq!(card.sram_reads, 0);
}

#[test]
fn the_alive_gives_where_the_error_tables_are() {
    let (_, alive) = booted(Later::None);
    assert_eq!(alive.error_tables, ERROR_TABLES);
    // Un ALIVE trop court pour les porter : aucune table.
    let (mut card, file) = Ax211::later(Later::NoSku);
    let alive = boot::start(&mut card, &Ucode::parse(&file).unwrap(), MA_B0).unwrap();
    assert_eq!(alive.error_tables, [0, 0]);
}

/// Le refus d'une trame : sa borne et son en-tête.
fn frame_refused(later: Later) -> (Stopped, Bound, Head) {
    let (_, stopped) = stopped(later);
    match stopped.refusal {
        Some(Refusal::Frame { bound, head }) => (stopped, bound, head),
        other => panic!("{later:?} : {other:?}"),
    }
}

#[test]
fn a_frame_out_of_bounds_is_told_by_its_header_alone() {
    let (stopped, bound, head) = frame_refused(Later::LongReply);
    assert_eq!(bound, Bound::PastBuffer);
    assert_eq!(
        (head.len_n_flags, head.group, head.cmd, head.sequence),
        (5000, 0xC, 0xFE, 0x8000)
    );
    assert!((1..=32).contains(&head.buffer));
    // La dernière trame lue est la refusée, et c'est la première après
    // l'ALIVE.
    assert_eq!(stopped.last[LAST_FRAMES - 1], Some(head));
    assert!(stopped.last[..LAST_FRAMES - 1].iter().all(Option::is_none));
    assert_eq!(stopped.pnvm, None);
}

#[test]
fn each_frame_bound_is_named() {
    let (_, bound, head) = frame_refused(Later::ShortFrame);
    assert_eq!((bound, head.len_n_flags, head.cmd), (Bound::Short, 2, 0x99));
    let (_, bound, head) = frame_refused(Later::ShortPnvm);
    assert_eq!((bound, head.len_n_flags), (Bound::ShortPnvm, 6));
    let (stopped, bound, head) = frame_refused(Later::NvmLength(4000));
    assert_eq!(
        (bound, head.len_n_flags, head.group, head.cmd, head.sequence),
        (Bound::PastReply, 4004, 0xC, 0x2, 2)
    );
    assert_eq!(stopped.step, Step::NvmInfo);
}

#[test]
fn a_buffer_out_of_range_or_not_held_is_told_with_its_entry() {
    let (_, bad) = stopped(Later::BadRbid);
    let Some(Refusal::Rbid {
        index,
        closed,
        rbid,
    }) = bad.refusal
    else {
        panic!("{:?}", bad.refusal);
    };
    assert_eq!(rbid, 33);
    assert!(index < closed, "{index} {closed}");
    let (_, stale) = stopped(Later::StaleRbid);
    let Some(Refusal::Rbid { rbid, .. }) = stale.refusal else {
        panic!("{:?}", stale.refusal);
    };
    assert!((1..=32).contains(&rbid));
}

#[test]
fn a_wait_that_ends_refuses_nothing() {
    let (_, stopped) = stopped(Later::Mute(0xC, 0x0));
    assert_eq!(
        (stopped.step, stopped.cause, stopped.refusal),
        (Step::NvmAccess, Error::Timeout, None)
    );
    // Le micrologiciel vit : il accuse la poignée de main.
    assert!(stopped.handshake);
    // Les deux trames lues, la plus ancienne d'abord : la notification du
    // PNVM, puis la réponse à `INIT_EXTENDED_CFG_CMD`.
    let seen: Vec<(u8, u8, u16, u32)> = stopped
        .last
        .iter()
        .flatten()
        .map(|head| (head.group, head.cmd, head.sequence, head.len_n_flags))
        .collect();
    assert_eq!(seen, [(0xC, 0xFE, 0x8000, 8), (0x2, 0x3, 0, 4)]);
}

#[test]
fn a_chatty_firmware_in_int_mode_is_initialized() {
    // Ce que fait un vrai micrologiciel entre deux réponses : une
    // notification à la séquence de la commande sans `SEQ_RX_FRAME`, et
    // une trace. Ni l'une ni l'autre n'est prise pour la réponse.
    let (card, ready) = ready(Later::Chatty);
    let ready = ready.unwrap();
    assert_eq!(card.refused, None);
    assert_eq!(ready.ignored, 6);
    assert_eq!(card.msix & 1, 0, "mode INT : aucune cause MSI-X");
}

#[test]
fn a_running_firmware_is_asked_to_stop_before_the_reset_like_linux() {
    let (mut card, ready) = ready(Later::None);
    ready.unwrap();
    let (shaken, given_back) = init::stop(&mut card);
    assert!(shaken);
    assert!(given_back.is_ok());
    assert_eq!(
        card.shaken,
        Some(true),
        "poignée de main avant la remise à zéro"
    );
    assert!(left(&card));
}

#[test]
fn an_unanswered_handshake_still_gives_the_card_back_after_200_ms() {
    let (mut card, ready) = ready(Later::NoHandshake);
    ready.unwrap();
    let before = card.card.now();
    let (shaken, given_back) = init::stop(&mut card);
    let waited_ms = (card.card.now() - before) / 1000;
    assert!(!shaken);
    assert!(given_back.is_ok());
    assert!(left(&card));
    assert!((200..=260).contains(&waited_ms), "{waited_ms} ms");
}

#[test]
fn init_keeps_the_plan_checked_at_boot_whatever_file_it_is_given() {
    // Un autre fichier que celui du démarrage, à l'IML plus long : son
    // plan décalerait les tampons de réception. J3 garde celui de
    // l'ALIVE, vérifié contre la part.
    let (mut card, alive) = booted(Later::None);
    let ucode = Ucode::parse(versioned()).unwrap();
    let other = sample_with_iml(&pattern(9, 4100 + 3 * PAGE))
        .versions(&SAMPLE_VERSIONS)
        .bytes;
    let other = Ucode::parse(&other).unwrap();
    assert_ne!(Layout::of(&other), Layout::of(&ucode));
    let ready = init::run(&mut card, &other, &alive, Some(&pnvm()));
    assert_eq!(card.refused, None);
    assert!(ready.is_ok());
}

#[test]
fn the_first_buffer_of_a_command_is_built_from_the_local_copy() {
    // La carte réécrit la page de commande dès qu'elle est écrite : un
    // pilote qui la relit pour le premier tampon y lirait 0xEE.
    let (mut card, alive) = booted(Later::None);
    let ucode = Ucode::parse(versioned()).unwrap();
    let command = Layout::of(&ucode).unwrap().command() * PAGE;
    card.lying = Some(command..command + PAGE);
    let ready = init::run(&mut card, &ucode, &alive, Some(&pnvm()));
    assert_eq!(card.refused, None);
    assert!(ready.is_ok());
}

#[test]
fn nothing_formatted_shows_the_whole_mac_address() {
    let ready = ready(Later::None).1.unwrap();
    let shown = [
        format!("{ready:?}"),
        format!("{ready:#?}"),
        format!("{:?}", Ok::<Ready, Stopped>(ready)),
    ];
    let tail = &MAC[3..];
    for text in &shown {
        let lower = text.to_lowercase();
        for byte in tail {
            for form in [format!("{byte:02x}"), format!("{byte}")] {
                assert!(
                    !lower.contains(&format!(":{form}")) && !lower.contains(&format!("{form},")),
                    "{form} dans {text}"
                );
            }
        }
        assert!(lower.contains("02:1b:2c:xx:xx:xx"), "{text}");
    }
    assert_eq!(&ready.mac.masked().text(), b"02:1b:2c:xx:xx:xx");
}

// Relecture du correctif (n1, n2, n4).

/// Les deux tables d'une faute.
fn tables(
    stopped: &Stopped,
) -> (
    Result<init::ErrorLog, Unread>,
    Result<init::ErrorLog, Unread>,
) {
    match stopped.refusal {
        Some(Refusal::Fault { lmac, umac, .. }) => (lmac, umac),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_error_table_is_read_only_where_the_file_says_like_linux() {
    // Linux prend l'adresse au fichier (TLV 55 et 54), bits de cache
    // ôtés ; l'ALIVE qui en dit une autre n'est pas suivi (n1).
    assert_eq!(error_table(0x0080_4A00, Some(0x0080_4A00)), Ok(0x0080_4A00));
    assert_eq!(error_table(0xC040_3F00, Some(0x0040_3F00)), Ok(0x0040_3F00));
    assert_eq!(error_table(0, Some(0x0040_3F00)), Err(Unread::NoAddress));
    assert_eq!(
        error_table(0xC040_3F00, None),
        Err(Unread::NotInFile(0x0040_3F00))
    );
    for absurd in [0xFFFF_FFFC, 0x0040_3F04, 0x0000_0004, 0x3FFF_FFFC] {
        assert_eq!(
            error_table(absurd, Some(0x0040_3F00)),
            Err(Unread::Elsewhere {
                file: 0x0040_3F00,
                alive: absurd & 0x3FFF_FFFF
            }),
            "{absurd:#x}"
        );
    }
    // Le fichier lui-même dit une adresse non alignée : pas lue non plus.
    assert_eq!(
        error_table(0x0040_3F02, Some(0x0040_3F02)),
        Err(Unread::Misaligned)
    );
}

#[test]
fn an_alive_that_points_elsewhere_than_the_file_is_not_followed() {
    let (mut card, file) = Ax211::later(Later::SwError);
    card.error_tables = [0xFFFF_FFFC, ERROR_TABLES[1] | 0xC000_0000];
    let stopped = run(&mut card, &file).unwrap_err();
    let (lmac, umac) = tables(&stopped);
    assert_eq!(
        lmac,
        Err(Unread::Elsewhere {
            file: ERROR_TABLES[0],
            alive: 0x3FFF_FFFC
        })
    );
    // L'UMAC aux bits de cache près : lue, à l'adresse sans eux.
    let umac = umac.unwrap();
    assert_eq!((umac.address, umac.words), (ERROR_TABLES[1], UMAC_LOG));
    assert_eq!(card.sram_reads, init::ERROR_WORDS);
}

#[test]
fn a_file_that_does_not_say_where_its_tables_are_has_them_not_read() {
    let (mut card, _) = Ax211::later(Later::SwError);
    let file = sample().versions(&SAMPLE_VERSIONS).bytes;
    let stopped = run(&mut card, &file).unwrap_err();
    assert_eq!(
        tables(&stopped),
        (
            Err(Unread::NotInFile(ERROR_TABLES[0])),
            Err(Unread::NotInFile(ERROR_TABLES[1]))
        )
    );
    assert_eq!(card.sram_reads, 0);
}

#[test]
fn error_tables_refused_access_to_the_mac_are_said_unread_and_the_card_still_left() {
    let (card, stopped) = stopped(Later::NoAccessAfterFault);
    assert_eq!(tables(&stopped), (Err(Unread::Access), Err(Unread::Access)));
    assert_eq!(card.sram_reads, 0);
    assert!(stopped.left.is_ok());
    assert!(left(&card));
}

#[test]
fn a_handshake_refused_access_to_the_mac_is_not_waited_for_and_the_card_still_left() {
    let (mut card, ready) = ready(Later::None);
    ready.unwrap();
    card.card.access = false;
    let before = card.card.now();
    let (shaken, given_back) = init::stop(&mut card);
    assert!(!shaken);
    assert_eq!(card.shaken, None, "aucune sonnette sans l'accès à la MAC");
    assert!(card.card.now() - before < 100_000);
    assert!(given_back.is_ok());
    assert!(left(&card));
}

#[test]
fn a_card_that_does_not_stop_its_bus_mastering_is_not_said_given_back() {
    let (mut card, ready) = ready(Later::None);
    ready.unwrap();
    card.card.master_stuck = true;
    let (_, given_back) = init::stop(&mut card);
    assert_eq!(given_back.err(), Some(Error::Master));
    let (mut card, alive) = booted(Later::SwError);
    card.card.master_stuck = true;
    let stuck = init::run(
        &mut card,
        &Ucode::parse(versioned()).unwrap(),
        &alive,
        Some(&pnvm()),
    )
    .unwrap_err();
    assert_eq!(stuck.left.err(), Some(Error::Master));
    // Une carte partie, arrêtée à l'aveugle : jamais confirmée.
    let (_, vanished) = stopped(Later::Vanish);
    assert!(vanished.left.is_err());
}

#[test]
fn the_address_of_the_card_written_by_its_firmware_is_masked_from_the_diagnosis() {
    // n2 : un micrologiciel hostile choisit les mots de ses tables ; une
    // fois l'adresse lue, tout champ du diagnostic qui en porte les trois
    // derniers octets (à l'endroit ou à l'envers, même à cheval sur deux
    // champs) est mis à zéro, et compté.
    let (_, hostile) = stopped(Later::MacInTables);
    assert_eq!(hostile.masked, Some(7));
    let (lmac, umac) = tables(&hostile);
    let (lmac, umac) = (lmac.unwrap(), umac.unwrap());
    assert_eq!(lmac.words[4], 0);
    // À cheval, seulement en petit boutiste ; puis seulement à l'envers.
    assert_eq!((lmac.words[6], lmac.words[7]), (0, 0));
    assert_eq!((umac.words[5], umac.words[6]), (0, 0));
    assert_eq!((umac.words[7], umac.words[8]), (0, 0));
    assert_eq!(
        (umac.words[4], umac.words[9]),
        (14, 19),
        "les autres mots restent"
    );
    assert_eq!(lmac.words[5], 5);
    let shown = format!("{hostile:?} {hostile:#?} {hostile:x?}");
    let tail = &MAC[3..];
    for word in [
        u32::from_le_bytes([MAC[3], MAC[4], MAC[5], 0x77]),
        u32::from_be_bytes([0x12, 0x34, 0x56, MAC[3]]),
        u32::from_be_bytes([MAC[4], MAC[5], 0, 0]),
    ] {
        assert!(!shown.contains(&word.to_string()), "{word}");
        assert!(!shown.contains(&format!("{word:x}")), "{word:x}");
    }
    assert!(!shown.contains(&format!("{:x}{:x}{:x}", tail[0], tail[1], tail[2])));
    // Un micrologiciel honnête : rien de masqué.
    let (_, clean) = stopped(Later::SwError);
    assert_eq!(clean.masked, Some(0));
}

#[test]
fn without_a_readable_address_the_diagnosis_is_said_unchecked() {
    let (mut card, file) = Ax211::later(Later::MacInTables);
    for offset in [
        quartz_iwlwifi::csr::CSR_MAC_ADDR0_STRAP,
        quartz_iwlwifi::csr::CSR_MAC_ADDR1_STRAP,
        quartz_iwlwifi::csr::CSR_MAC_ADDR0_OTP,
        quartz_iwlwifi::csr::CSR_MAC_ADDR1_OTP,
    ] {
        card.card.csr.insert(offset, 0);
    }
    let stopped = run(&mut card, &file).unwrap_err();
    assert_eq!(stopped.masked, None);
}

#[test]
fn the_address_from_the_otp_is_masked_too() {
    // La carte en a deux : celle des fusibles et celle de l'OTP ; les
    // deux sont cherchées.
    use quartz_iwlwifi::csr::{
        CSR_MAC_ADDR0_OTP, CSR_MAC_ADDR0_STRAP, CSR_MAC_ADDR1_OTP, CSR_MAC_ADDR1_STRAP,
    };
    let (mut card, file) = Ax211::later(Later::MacInTables);
    // Les fusibles et l'OTP échangés : l'adresse écrite dans les tables est
    // désormais celle de l'OTP.
    for (strap, otp) in [
        (CSR_MAC_ADDR0_STRAP, CSR_MAC_ADDR0_OTP),
        (CSR_MAC_ADDR1_STRAP, CSR_MAC_ADDR1_OTP),
    ] {
        let (a, b) = (card.card.reg(strap), card.card.reg(otp));
        card.card.csr.insert(strap, b);
        card.card.csr.insert(otp, a);
    }
    let stopped = run(&mut card, &file).unwrap_err();
    assert_eq!(stopped.masked, Some(7));
}
