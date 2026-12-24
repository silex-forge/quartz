// SPDX-License-Identifier: BSD-3-Clause
// Tiré de quartz-rtw89, sous BSD-3-Clause comme lui ; écrit pour Silex
// d'après la norme 802.11 et ce que fait mac80211 (net/mac80211/mlme.c).
//! Conduite de l'association d'une station : authentification ouverte,
//! puis association, comme mac80211 la mène pour un pilote dont le
//! micrologiciel ne s'en charge pas (`net/mac80211/mlme.c`).
//!
//! Ce module n'est pas porté de rtw89 : il est écrit pour Silex et ne
//! touche pas la carte. Il dit quoi émettre et quand abandonner ; le
//! service construit les trames, les émet et lui rend les réponses.
//!
//! Délais et essais de mac80211 : 200 ms par demande, trois essais
//! (`IEEE80211_AUTH_TIMEOUT`, `IEEE80211_AUTH_MAX_TRIES`,
//! `IEEE80211_ASSOC_TIMEOUT`, `IEEE80211_ASSOC_MAX_TRIES`).

use core::fmt;

use crate::discreet::Masked;

/// Délai d'une demande d'authentification, en millisecondes.
pub const AUTH_TIMEOUT_MS: u64 = 200;
/// Délai d'une demande d'association, en millisecondes.
pub const ASSOC_TIMEOUT_MS: u64 = 200;
/// Essais de chaque demande.
pub const MAX_TRIES: u8 = 3;

/// AID le plus grand (802.11-2020, 9.4.1.8).
const MAX_AID: u16 = 2007;
/// Numéro de séquence de la réponse d'authentification ouverte.
const AUTH_RESPONSE_SEQ: u16 = 2;
/// Code d'état 802.11 : succès.
const SUCCESS: u16 = 0;

/// Le point d'accès visé.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// Son adresse.
    pub bssid: [u8; 6],
    /// Son canal.
    pub channel: u8,
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Target")
            .field("bssid", &Masked::of(self.bssid))
            .field("channel", &self.channel)
            .finish()
    }
}

/// Où en est l'association.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Rien de demandé.
    Idle,
    /// Authentification demandée.
    Authenticating,
    /// Association demandée.
    Associating,
    /// Associé, avec cet AID.
    Associated {
        /// Identifiant d'association donné par le point d'accès.
        aid: u16,
    },
    /// Refusée, sans réponse, ou perdue.
    Failed,
}

/// Pourquoi l'association a échoué.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Pas de réponse d'authentification après tous les essais.
    AuthTimeout,
    /// Pas de réponse d'association après tous les essais.
    AssocTimeout,
    /// Authentification refusée, avec ce code d'état.
    AuthRefused(u16),
    /// Association refusée, avec ce code d'état.
    AssocRefused(u16),
    /// Réponse d'association acceptée mais AID impossible.
    BadAid,
    /// Désauthentifié ou désassocié par le point d'accès, avec ce motif.
    SentAway(u16),
}

/// Ce que le service doit faire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Émettre une demande d'authentification ouverte (séquence 1).
    SendAuth,
    /// Émettre la demande d'association.
    SendAssoc,
    /// Associé : déclarer le lien au micrologiciel.
    Associated {
        /// AID.
        aid: u16,
    },
    /// Abandonner.
    Failed(Why),
}

/// La conduite de l'association.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sme {
    state: State,
    target: Option<Target>,
    tries: u8,
    deadline: u64,
}

impl Default for Sme {
    fn default() -> Self {
        Self::new()
    }
}

impl Sme {
    /// Rien de demandé.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: State::Idle,
            target: None,
            tries: 0,
            deadline: 0,
        }
    }

    /// Où en est l'association.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// Le point d'accès visé, s'il y en a un.
    #[must_use]
    pub const fn target(&self) -> Option<Target> {
        self.target
    }

    fn timeout(&self) -> u64 {
        match self.state {
            State::Associating => ASSOC_TIMEOUT_MS,
            _ => AUTH_TIMEOUT_MS,
        }
    }

    fn begin(&mut self, state: State, now: u64) {
        self.state = state;
        self.tries = 1;
        self.sent(now);
    }

    /// Vise `target` : tout recommence par l'authentification.
    pub fn start(&mut self, target: Target, now: u64) -> Step {
        self.target = Some(target);
        self.begin(State::Authenticating, now);
        Step::SendAuth
    }

    /// La demande vient de partir à `now` : le délai court de là. À
    /// appeler après chaque émission que demande un [`Step`].
    pub fn sent(&mut self, now: u64) {
        self.deadline = now.saturating_add(self.timeout());
    }

    fn is_target(&self, from: [u8; 6]) -> bool {
        self.target.is_some_and(|target| target.bssid == from)
    }

    fn fail(&mut self, why: Why) -> Option<Step> {
        self.state = State::Failed;
        Some(Step::Failed(why))
    }

    /// Une trame d'authentification de `from`, de numéro de séquence
    /// `seq`, avec le code d'état `status`.
    pub fn auth_response(&mut self, from: [u8; 6], seq: u16, status: u16) -> Option<Step> {
        if self.state != State::Authenticating || !self.is_target(from) || seq != AUTH_RESPONSE_SEQ
        {
            return None;
        }
        if status != SUCCESS {
            return self.fail(Why::AuthRefused(status));
        }
        let now = self.deadline.saturating_sub(AUTH_TIMEOUT_MS);
        self.begin(State::Associating, now);
        Some(Step::SendAssoc)
    }

    /// Une réponse d'association (ou de réassociation) de `from`.
    /// `aid_field` est le champ brut, ses deux bits hauts à un.
    pub fn assoc_response(&mut self, from: [u8; 6], status: u16, aid_field: u16) -> Option<Step> {
        if self.state != State::Associating || !self.is_target(from) {
            return None;
        }
        if status != SUCCESS {
            return self.fail(Why::AssocRefused(status));
        }
        let aid = aid_field & 0x3FFF;
        if aid == 0 || aid > MAX_AID {
            return self.fail(Why::BadAid);
        }
        self.state = State::Associated { aid };
        Some(Step::Associated { aid })
    }

    /// Une désauthentification ou une désassociation de `from`, avec ce
    /// motif.
    pub fn deauthenticated(&mut self, from: [u8; 6], reason: u16) -> Option<Step> {
        let engaged = matches!(
            self.state,
            State::Authenticating | State::Associating | State::Associated { .. }
        );
        if !engaged || !self.is_target(from) {
            return None;
        }
        self.fail(Why::SentAway(reason))
    }

    /// L'heure est `now` : une demande à refaire, ou l'abandon.
    pub fn tick(&mut self, now: u64) -> Option<Step> {
        let (again, gave_up) = match self.state {
            State::Authenticating => (Step::SendAuth, Why::AuthTimeout),
            State::Associating => (Step::SendAssoc, Why::AssocTimeout),
            _ => return None,
        };
        if now < self.deadline {
            return None;
        }
        if self.tries >= MAX_TRIES {
            return self.fail(gave_up);
        }
        self.tries = self.tries.saturating_add(1);
        self.sent(now);
        Some(again)
    }

    /// Quitte le point d'accès : tout est oublié.
    pub fn leave(&mut self) {
        *self = Self::new();
    }
}
