//! Boucle du pilote PS/2, sans entrée-sortie : mise en service, puis
//! octets du contrôleur triés, décodés et rendus en événements.
//!
//! Le processus pilote tient un [`Driver`], réalise [`Port`], et appelle
//! [`Driver::pump`] à chaque interruption du clavier ou de la souris. Il
//! appelle [`Driver::silence`] quand la souris se tait au milieu d'un
//! paquet ([`Driver::mouse_in_packet`]) : c'est ce qui borne un décalage.
//!
//! Tout octet est accepté. Un octet abîmé (parité, délai) remet le
//! décodeur de son port au début d'une suite ; pour le clavier,
//! [`Event::KeyboardLost`] dit au consommateur de relâcher toutes les
//! touches. Un octet venu d'un port sans périphérique est jeté.

use crate::controller::{self, Devices, Error, Port, Source};
use crate::keyboard::{self, KeyEvent, Keyboard};
use crate::mouse::{self, Motion};

/// Octets traités au plus par appel de [`Driver::pump`] : un contrôleur
/// qui ne se tait jamais ne retient pas le pilote.
pub const PUMP_MAX: u32 = 256;

/// Ce que le pilote publie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Une touche change d'état.
    Key(KeyEvent),
    /// L'état du clavier est perdu : toutes les touches sont à tenir pour
    /// relâchées.
    KeyboardLost,
    /// Un paquet de la souris.
    Mouse(Motion),
}

/// État du pilote : un décodeur par périphérique en service.
#[derive(Debug, Clone)]
pub struct Driver {
    keyboard: Option<Keyboard>,
    mouse: Option<mouse::Decoder>,
}

impl Driver {
    /// Met le contrôleur en service ([`controller::initialize`]) et
    /// prépare un décodeur par périphérique qui répond.
    ///
    /// # Errors
    ///
    /// [`Error`] : le contrôleur est refusé.
    pub fn start(port: &mut impl Port) -> Result<(Self, Devices), Error> {
        let devices = controller::initialize(port)?;
        let driver = Self {
            keyboard: devices.keyboard.then(Keyboard::new),
            mouse: devices.mouse.map(mouse::Decoder::new),
        };
        Ok((driver, devices))
    }

    /// Prend les octets que le contrôleur présente, [`PUMP_MAX`] au plus,
    /// et donne à `sink` les événements qu'ils forment. Rend vrai s'il
    /// peut en rester : rappeler sans attendre d'interruption.
    ///
    /// # Errors
    ///
    /// [`Error::Port`].
    pub fn pump(
        &mut self,
        port: &mut impl Port,
        sink: &mut impl FnMut(Event),
    ) -> Result<bool, Error> {
        for _ in 0..PUMP_MAX {
            let Some(byte) = controller::poll(port)? else {
                return Ok(false);
            };
            match byte.source {
                Source::Keyboard => self.keyboard_byte(byte.value, byte.damaged, sink),
                Source::Mouse => self.mouse_byte(byte.value, byte.damaged, sink),
            }
        }
        Ok(true)
    }

    /// Un paquet de souris est-il commencé et pas fini ?
    #[must_use]
    pub fn mouse_in_packet(&self) -> bool {
        self.mouse.as_ref().is_some_and(mouse::Decoder::in_packet)
    }

    /// La souris s'est tue au milieu d'un paquet : le paquet est
    /// abandonné, le prochain octet en commence un autre.
    pub fn silence(&mut self) {
        if let Some(mouse) = self.mouse.as_mut() {
            mouse.reset();
        }
    }

    fn keyboard_byte(&mut self, value: u8, damaged: bool, sink: &mut impl FnMut(Event)) {
        let Some(keyboard) = self.keyboard.as_mut() else {
            return;
        };
        if damaged {
            keyboard.reset();
            sink(Event::KeyboardLost);
            return;
        }
        match keyboard.feed(value) {
            keyboard::Output::Key(event) => sink(Event::Key(event)),
            // Débordement, suite rompue, ou clavier qui vient de
            // redémarrer : le décodeur a oublié les touches tenues.
            keyboard::Output::Lost
            | keyboard::Output::Response(keyboard::Response::SelfTestPassed) => {
                sink(Event::KeyboardLost);
            }
            // Les accusés des commandes envoyées (voyants) n'intéressent
            // pas le consommateur.
            keyboard::Output::None | keyboard::Output::Response(_) => {}
        }
    }

    fn mouse_byte(&mut self, value: u8, damaged: bool, sink: &mut impl FnMut(Event)) {
        if damaged {
            self.silence();
            return;
        }
        let Some(mouse) = self.mouse.as_mut() else {
            return;
        };
        if let Some(motion) = mouse.feed(value) {
            sink(Event::Mouse(motion));
        }
    }
}
