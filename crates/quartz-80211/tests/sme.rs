// SPDX-License-Identifier: BSD-3-Clause
//! La conduite de l'association : authentification ouverte puis
//! association, avec les délais et les essais de mac80211.
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

use quartz_80211::sme::{
    ASSOC_TIMEOUT_MS, AUTH_TIMEOUT_MS, MAX_TRIES, Sme, State, Step, Target, Why,
};

const AP: [u8; 6] = [2, 0, 0, 0, 0, 1];
const OTHER: [u8; 6] = [2, 0, 0, 0, 0, 2];

fn target() -> Target {
    Target {
        bssid: AP,
        channel: 9,
    }
}

fn authenticated() -> Sme {
    let mut sme = Sme::new();
    assert_eq!(sme.start(target(), 1000), Step::SendAuth);
    assert_eq!(sme.auth_response(AP, 2, 0), Some(Step::SendAssoc));
    sme
}

#[test]
fn open_authentication_then_association() {
    let mut sme = Sme::new();
    assert_eq!(sme.state(), State::Idle);
    assert_eq!(sme.start(target(), 1000), Step::SendAuth);
    assert_eq!(sme.state(), State::Authenticating);
    assert_eq!(sme.target(), Some(target()));
    assert_eq!(sme.auth_response(AP, 2, 0), Some(Step::SendAssoc));
    assert_eq!(sme.state(), State::Associating);
    assert_eq!(
        sme.assoc_response(AP, 0, 0xC005),
        Some(Step::Associated { aid: 5 })
    );
    assert_eq!(sme.state(), State::Associated { aid: 5 });
}

#[test]
fn answers_from_another_station_or_out_of_turn_are_ignored() {
    let mut sme = Sme::new();
    assert_eq!(sme.auth_response(AP, 2, 0), None);
    sme.start(target(), 1000);
    assert_eq!(sme.auth_response(OTHER, 2, 0), None);
    // Séquence 1 : c'est notre propre demande, pas une réponse.
    assert_eq!(sme.auth_response(AP, 1, 0), None);
    assert_eq!(sme.assoc_response(AP, 0, 1), None);
    assert_eq!(sme.state(), State::Authenticating);
    sme.auth_response(AP, 2, 0);
    assert_eq!(sme.assoc_response(OTHER, 0, 1), None);
    assert_eq!(sme.auth_response(AP, 2, 0), None);
    assert_eq!(sme.state(), State::Associating);
}

#[test]
fn a_refusal_fails_with_the_status_code() {
    let mut sme = Sme::new();
    sme.start(target(), 1000);
    assert_eq!(
        sme.auth_response(AP, 2, 13),
        Some(Step::Failed(Why::AuthRefused(13)))
    );
    assert_eq!(sme.state(), State::Failed);
    let mut sme = authenticated();
    assert_eq!(
        sme.assoc_response(AP, 17, 0),
        Some(Step::Failed(Why::AssocRefused(17)))
    );
    assert_eq!(sme.state(), State::Failed);
}

#[test]
fn an_aid_out_of_range_is_a_failure() {
    let mut sme = authenticated();
    assert_eq!(
        sme.assoc_response(AP, 0, 0xC000),
        Some(Step::Failed(Why::BadAid))
    );
    let mut sme = authenticated();
    assert_eq!(
        sme.assoc_response(AP, 0, 0xC000 | 2008),
        Some(Step::Failed(Why::BadAid))
    );
    let mut sme = authenticated();
    assert_eq!(
        sme.assoc_response(AP, 0, 0xC000 | 2007),
        Some(Step::Associated { aid: 2007 })
    );
}

#[test]
fn each_request_is_retried_then_given_up() {
    let mut sme = Sme::new();
    let mut now = 1000;
    assert_eq!(sme.start(target(), now), Step::SendAuth);
    assert_eq!(sme.tick(now + AUTH_TIMEOUT_MS - 1), None);
    for _ in 1..MAX_TRIES {
        now += AUTH_TIMEOUT_MS;
        assert_eq!(sme.tick(now), Some(Step::SendAuth));
    }
    now += AUTH_TIMEOUT_MS;
    assert_eq!(sme.tick(now), Some(Step::Failed(Why::AuthTimeout)));
    assert_eq!(sme.tick(now + 10_000), None);

    let mut sme = Sme::new();
    sme.start(target(), 0);
    sme.tick(150);
    sme.auth_response(AP, 2, 0);
    // L'association a ses propres essais, comptés depuis la réponse.
    assert_eq!(sme.tick(150 + ASSOC_TIMEOUT_MS), Some(Step::SendAssoc));
    assert_eq!(sme.tick(150 + 2 * ASSOC_TIMEOUT_MS), Some(Step::SendAssoc));
    assert_eq!(
        sme.tick(150 + 3 * ASSOC_TIMEOUT_MS),
        Some(Step::Failed(Why::AssocTimeout))
    );
}

#[test]
fn the_clock_starts_at_the_answer_not_at_the_start() {
    let mut sme = Sme::new();
    sme.start(target(), 0);
    assert_eq!(sme.auth_response(AP, 2, 0), Some(Step::SendAssoc));
    sme.sent(100);
    assert_eq!(sme.tick(100 + ASSOC_TIMEOUT_MS - 1), None);
}

#[test]
fn being_sent_away_ends_the_association() {
    let mut sme = authenticated();
    sme.assoc_response(AP, 0, 0xC001);
    assert_eq!(sme.deauthenticated(OTHER, 3), None);
    assert_eq!(
        sme.deauthenticated(AP, 3),
        Some(Step::Failed(Why::SentAway(3)))
    );
    assert_eq!(sme.state(), State::Failed);
    assert_eq!(sme.deauthenticated(AP, 3), None);
}

#[test]
fn leaving_forgets_everything() {
    let mut sme = authenticated();
    sme.leave();
    assert_eq!(sme.state(), State::Idle);
    assert_eq!(sme.target(), None);
    assert_eq!(sme.tick(1_000_000), None);
    assert_eq!(sme.assoc_response(AP, 0, 0xC001), None);
}

#[test]
fn starting_again_restarts_from_authentication() {
    let mut sme = authenticated();
    sme.assoc_response(AP, 0, 0xC001);
    assert_eq!(sme.start(target(), 5000), Step::SendAuth);
    assert_eq!(sme.state(), State::Authenticating);
}
