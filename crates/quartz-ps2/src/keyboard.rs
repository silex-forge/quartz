//! Clavier PS/2 : décodeur du jeu de codes 2 et état des touches.
//!
//! Le flux est hostile par défaut. Garanties, vérifiées par les campagnes de
//! `tests/fuzz.rs` :
//!
//! - aucun octet ne fait paniquer ;
//! - un [`Transition::Pressed`] ne vient que pour une touche relâchée, un
//!   [`Transition::Repeated`] ou un [`Transition::Released`] que pour une
//!   touche tenue ;
//! - la plus longue suite (Pause) fait huit octets : le décodeur ne garde
//!   jamais plus que la position dans cette suite ;
//! - un octet de débordement (`00` ou `FF`) ramène toujours à l'état de
//!   repos, toutes touches relâchées ([`Output::Lost`]).
//!
//! Limite : un octet perdu au milieu d'une suite ne se voit pas toujours
//! (le `F0` d'un relâchement perdu donne une répétition). Le pilote appelle
//! [`Keyboard::reset`] après un silence au milieu d'une suite.

use crate::Key;
use crate::set2;

/// Ce qui arrive à une touche.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    /// La touche vient d'être enfoncée.
    Pressed,
    /// La touche, tenue, est répétée par le clavier.
    Repeated,
    /// La touche vient d'être relâchée.
    Released,
}

/// Modificateurs tenus, dans la disposition de l'octet de l'USB HID :
/// bits 0 à 3 pour Contrôle, Maj, Alt et Silex de gauche, 4 à 7 pour ceux
/// de droite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers(u8);

impl Modifiers {
    /// Les huit bits.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Un Contrôle est tenu.
    #[must_use]
    pub const fn control(self) -> bool {
        self.0 & 0b0001_0001 != 0
    }

    /// Un Maj est tenu.
    #[must_use]
    pub const fn shift(self) -> bool {
        self.0 & 0b0010_0010 != 0
    }

    /// Un Alt est tenu (Alt Gr compris).
    #[must_use]
    pub const fn alt(self) -> bool {
        self.0 & 0b0100_0100 != 0
    }

    /// Une touche Silex (Super) est tenue.
    #[must_use]
    pub const fn gui(self) -> bool {
        self.0 & 0b1000_1000 != 0
    }
}

/// Verrous du clavier : basculés à chaque appui (pas aux répétitions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Locks {
    /// Verrouillage des majuscules.
    pub caps: bool,
    /// Verrouillage numérique.
    pub num: bool,
    /// Arrêt du défilement.
    pub scroll: bool,
}

impl Locks {
    /// Octet des voyants pour la commande `ED` du clavier : bit 0 arrêt du
    /// défilement, bit 1 verrouillage numérique, bit 2 majuscules.
    #[must_use]
    pub const fn leds(self) -> u8 {
        (self.scroll as u8) | (self.num as u8) << 1 | (self.caps as u8) << 2
    }
}

/// Événement d'une touche, avec l'état du clavier après lui.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    /// La touche.
    pub key: Key,
    /// Ce qui lui arrive.
    pub transition: Transition,
    /// Modificateurs tenus après l'événement.
    pub modifiers: Modifiers,
    /// Verrous après l'événement.
    pub locks: Locks,
}

/// Réponse du clavier à une commande, ou annonce de son démarrage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Response {
    /// `AA` : autotest réussi (le clavier vient de démarrer).
    SelfTestPassed,
    /// `EE` : écho.
    Echo,
    /// `FA` : commande acceptée.
    Acknowledge,
    /// `FC` ou `FD` : autotest échoué.
    SelfTestFailed,
    /// `FE` : le clavier demande de renvoyer la commande.
    Resend,
}

/// Ce que donne un octet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// Rien : suite en cours, octet ignoré ou anomalie comptée.
    None,
    /// Événement d'une touche.
    Key(KeyEvent),
    /// Réponse du clavier.
    Response(Response),
    /// État perdu (débordement du clavier, suite rompue) : toutes les
    /// touches sont tenues pour relâchées, sans événement pour chacune.
    Lost,
}

/// Suite de la touche Pause : frappe en trois octets, relâchement en cinq,
/// envoyés d'un trait.
const PAUSE: [u8; 8] = [0xE1, 0x14, 0x77, 0xE1, 0xF0, 0x14, 0xF0, 0x77];
/// Nombre d'octets de `PAUSE` après lesquels la touche est enfoncée.
const PAUSE_PRESSED: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Entre deux suites.
    Idle,
    /// Après `F0`.
    Break,
    /// Après `E0`.
    Extended,
    /// Après `E0 F0`.
    ExtendedBreak,
    /// Dans la suite de Pause, ce nombre d'octets reconnus (1 à 7).
    Pause(u8),
}

/// Octet qui a un sens à lui seul : il ne peut pas finir une suite, et
/// rompt celle qui est en cours.
const fn is_special(byte: u8) -> bool {
    matches!(
        byte,
        0x00 | 0xAA | 0xE0 | 0xE1 | 0xEE | 0xF0 | 0xFA | 0xFC..=0xFF
    )
}

/// Clavier PS/2 en jeu de codes 2 : décodeur et état des touches.
#[derive(Debug, Clone)]
pub struct Keyboard {
    state: State,
    /// Une touche tenue par bit, rangée par usage.
    held: [u64; 4],
    locks: Locks,
    anomalies: u32,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Keyboard {
    /// Clavier au repos, aucune touche tenue, verrous éteints.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: State::Idle,
            held: [0; 4],
            locks: Locks {
                caps: false,
                num: false,
                scroll: false,
            },
            anomalies: 0,
        }
    }

    /// Donne un octet reçu du clavier.
    pub fn feed(&mut self, byte: u8) -> Output {
        match self.state {
            State::Idle => self.idle(byte),
            State::Break => self.finish(byte, set2::base(byte), false),
            State::Extended if byte == 0xF0 => {
                self.state = State::ExtendedBreak;
                Output::None
            }
            State::Extended => self.finish_extended(byte, true),
            State::ExtendedBreak => self.finish_extended(byte, false),
            State::Pause(matched) => self.pause(matched, byte),
        }
    }

    /// Oublie une suite en cours et les touches tenues ; les verrous
    /// restent. À appeler après un silence au milieu d'une suite, ou quand
    /// le pilote remet le clavier à zéro.
    pub fn reset(&mut self) {
        self.state = State::Idle;
        self.held = [0; 4];
    }

    /// Modificateurs tenus.
    #[must_use]
    pub fn modifiers(&self) -> Modifiers {
        // Les usages E0 à E7 sont les bits 32 à 39 du dernier mot : son
        // cinquième octet, du poids faible au poids fort.
        let [.., last] = self.held;
        let [_, _, _, _, modifiers, ..] = last.to_le_bytes();
        Modifiers(modifiers)
    }

    /// Verrous.
    #[must_use]
    pub const fn locks(&self) -> Locks {
        self.locks
    }

    /// La touche est-elle tenue ?
    #[must_use]
    pub fn is_pressed(&self, key: Key) -> bool {
        let (word, bit) = position(key);
        self.held.get(word).is_some_and(|held| held & bit != 0)
    }

    /// Touches tenues, par usage croissant.
    pub fn pressed(&self) -> impl Iterator<Item = Key> + '_ {
        (0..=u8::MAX)
            .map(Key::from_usage)
            .filter(|&key| self.is_pressed(key))
    }

    /// Nombre d'anomalies vues (code inconnu, suite rompue, relâchement
    /// d'une touche qui n'est pas tenue) ; plafonné, jamais remis à zéro.
    #[must_use]
    pub const fn anomalies(&self) -> u32 {
        self.anomalies
    }

    fn anomaly(&mut self) {
        self.anomalies = self.anomalies.saturating_add(1);
    }

    fn idle(&mut self, byte: u8) -> Output {
        self.state = State::Idle;
        match byte {
            0x00 | 0xFF => self.lose(),
            0xAA => {
                // Le clavier vient de démarrer : il ne tient plus rien.
                self.held = [0; 4];
                Output::Response(Response::SelfTestPassed)
            }
            0xEE => Output::Response(Response::Echo),
            0xFA => Output::Response(Response::Acknowledge),
            0xFC | 0xFD => Output::Response(Response::SelfTestFailed),
            0xFE => Output::Response(Response::Resend),
            0xE0 => {
                self.state = State::Extended;
                Output::None
            }
            0xE1 => {
                self.state = State::Pause(1);
                Output::None
            }
            0xF0 => {
                self.state = State::Break;
                Output::None
            }
            code => match set2::base(code) {
                Some(key) => self.press(key),
                None => {
                    self.anomaly();
                    Output::None
                }
            },
        }
    }

    /// Dernier octet d'une suite étendue.
    fn finish_extended(&mut self, byte: u8, pressed: bool) -> Output {
        if set2::is_fake_shift(byte) {
            self.state = State::Idle;
            return Output::None;
        }
        self.finish(byte, set2::extended(byte), pressed)
    }

    /// Dernier octet d'une suite à préfixe : `key` est sa traduction.
    fn finish(&mut self, byte: u8, key: Option<Key>, pressed: bool) -> Output {
        self.state = State::Idle;
        match key {
            Some(key) if pressed => self.press(key),
            Some(key) => self.release(key),
            None => {
                self.anomaly();
                // Un octet qui a un sens à lui seul rompt la suite et repart
                // de lui ; un code inconnu est avalé avec son préfixe.
                if is_special(byte) {
                    self.idle(byte)
                } else {
                    Output::None
                }
            }
        }
    }

    fn pause(&mut self, matched: u8, byte: u8) -> Output {
        if PAUSE.get(usize::from(matched)) != Some(&byte) {
            self.anomaly();
            if matched >= PAUSE_PRESSED {
                // La touche est annoncée enfoncée et son relâchement ne
                // viendra plus : l'état est perdu.
                return self.lose();
            }
            return self.idle(byte);
        }
        let matched = matched.saturating_add(1);
        if usize::from(matched) == PAUSE.len() {
            self.state = State::Idle;
            self.release(Key::PAUSE)
        } else {
            self.state = State::Pause(matched);
            if matched == PAUSE_PRESSED {
                self.press(Key::PAUSE)
            } else {
                Output::None
            }
        }
    }

    fn lose(&mut self) -> Output {
        self.state = State::Idle;
        self.held = [0; 4];
        Output::Lost
    }

    fn press(&mut self, key: Key) -> Output {
        let transition = if self.is_pressed(key) {
            Transition::Repeated
        } else {
            self.set(key, true);
            match key {
                Key::CAPS_LOCK => self.locks.caps ^= true,
                Key::NUM_LOCK => self.locks.num ^= true,
                Key::SCROLL_LOCK => self.locks.scroll ^= true,
                _ => {}
            }
            Transition::Pressed
        };
        self.event(key, transition)
    }

    fn release(&mut self, key: Key) -> Output {
        if !self.is_pressed(key) {
            self.anomaly();
            return Output::None;
        }
        self.set(key, false);
        self.event(key, Transition::Released)
    }

    fn event(&self, key: Key, transition: Transition) -> Output {
        Output::Key(KeyEvent {
            key,
            transition,
            modifiers: self.modifiers(),
            locks: self.locks,
        })
    }

    fn set(&mut self, key: Key, pressed: bool) {
        let (word, bit) = position(key);
        if let Some(held) = self.held.get_mut(word) {
            if pressed {
                *held |= bit;
            } else {
                *held &= !bit;
            }
        }
    }
}

/// Mot et bit d'une touche dans l'ensemble des touches tenues.
const fn position(key: Key) -> (usize, u64) {
    let usage = key.usage();
    ((usage >> 6) as usize, 1 << (usage & 63))
}
