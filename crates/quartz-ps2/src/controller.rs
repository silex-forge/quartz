//! Contrôleur i8042 : mise en service du contrôleur, du clavier et de la
//! souris, puis tri des octets reçus.
//!
//! Ce module ne touche aucun port : le processus pilote réalise [`Port`]
//! avec son objet de ports (`0x60` et `0x64`, rien d'autre) et une attente
//! courte. [`initialize`] conduit toute la mise en service, interruptions
//! coupées, en interrogeant le statut ; ensuite le pilote appelle [`poll`] à
//! chaque interruption et donne l'octet au décodeur de sa source.
//!
//! Le contrôleur et les périphériques sont hostiles :
//!
//! - **aucune attente sans borne** : chaque attente a un nombre d'essais
//!   fixe ([`WRITE_TRIES`], [`REPLY_TRIES`], [`RESET_TRIES`]), le vidage du
//!   tampon aussi ([`DRAIN_MAX`]), une commande est renvoyée au plus
//!   [`SENDS`] fois ;
//! - un octet n'est pris pour la réponse d'un périphérique que s'il vient de
//!   son port (bit auxiliaire du statut) et sans erreur de parité ni de
//!   délai ; tout autre octet est jeté ;
//! - un contrôleur qui échoue à son autotest, ne répond pas ou ne se vide
//!   pas est refusé ([`Error`]) ; un périphérique qui ne répond pas comme la
//!   norme le dit est seulement déclaré absent ([`Devices`]) ;
//! - une souris n'est acceptée qu'avec un identifiant connu (0, 3 ou 4).
//!
//! La traduction vers le jeu de codes 1 est coupée : le clavier parle le jeu
//! 2, celui des tables de [`crate::keyboard`].

use crate::mouse::Protocol;

const STATUS_OUTPUT_FULL: u8 = 0x01;
const STATUS_INPUT_FULL: u8 = 0x02;
const STATUS_AUXILIARY: u8 = 0x20;
const STATUS_TIMEOUT: u8 = 0x40;
const STATUS_PARITY: u8 = 0x80;

const CONFIG_KEYBOARD_INTERRUPT: u8 = 0x01;
const CONFIG_MOUSE_INTERRUPT: u8 = 0x02;
const CONFIG_KEYBOARD_CLOCK_OFF: u8 = 0x10;
const CONFIG_MOUSE_CLOCK_OFF: u8 = 0x20;
const CONFIG_TRANSLATION: u8 = 0x40;

const READ_CONFIG: u8 = 0x20;
const WRITE_CONFIG: u8 = 0x60;
const DISABLE_MOUSE: u8 = 0xA7;
const ENABLE_MOUSE: u8 = 0xA8;
const TEST_MOUSE_PORT: u8 = 0xA9;
const SELF_TEST: u8 = 0xAA;
const TEST_KEYBOARD_PORT: u8 = 0xAB;
const DISABLE_KEYBOARD: u8 = 0xAD;
const ENABLE_KEYBOARD: u8 = 0xAE;
const TO_MOUSE: u8 = 0xD4;
const SELF_TEST_PASSED: u8 = 0x55;

const DEVICE_SCAN_SET: u8 = 0xF0;
const DEVICE_IDENTIFY: u8 = 0xF2;
const DEVICE_SAMPLE_RATE: u8 = 0xF3;
const DEVICE_ENABLE: u8 = 0xF4;
const DEVICE_DISABLE: u8 = 0xF5;
const DEVICE_RESET: u8 = 0xFF;
const ACKNOWLEDGE: u8 = 0xFA;
const RESEND: u8 = 0xFE;
const DEVICE_TEST_PASSED: u8 = 0xAA;

/// Essais, séparés par [`Port::pause`], avant de renoncer à écrire.
pub const WRITE_TRIES: u32 = 100;
/// Essais avant de renoncer à la réponse à une commande.
pub const REPLY_TRIES: u32 = 100;
/// Essais avant de renoncer à l'autotest d'un périphérique remis à zéro.
pub const RESET_TRIES: u32 = 1000;
/// Octets jetés au plus en vidant le tampon de sortie.
pub const DRAIN_MAX: u32 = 512;
/// Envois au plus d'une même commande à un périphérique.
pub const SENDS: u32 = 3;

/// L'accès à un port a été refusé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fault;

/// Les deux ports du contrôleur et une attente courte, réalisés par le
/// processus pilote.
pub trait Port {
    /// Lit le statut (port `0x64`).
    ///
    /// # Errors
    ///
    /// [`Fault`] si l'accès est refusé.
    fn status(&mut self) -> Result<u8, Fault>;

    /// Lit l'octet de données (port `0x60`).
    ///
    /// # Errors
    ///
    /// [`Fault`] si l'accès est refusé.
    fn data(&mut self) -> Result<u8, Fault>;

    /// Écrit un octet de données (port `0x60`).
    ///
    /// # Errors
    ///
    /// [`Fault`] si l'accès est refusé.
    fn write_data(&mut self, byte: u8) -> Result<(), Fault>;

    /// Écrit une commande du contrôleur (port `0x64`).
    ///
    /// # Errors
    ///
    /// [`Fault`] si l'accès est refusé.
    fn write_command(&mut self, byte: u8) -> Result<(), Fault>;

    /// Attend de l'ordre d'une milliseconde.
    fn pause(&mut self);
}

/// D'où vient un octet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Premier port : le clavier.
    Keyboard,
    /// Second port : la souris.
    Mouse,
}

/// Raison du refus du contrôleur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Un accès aux ports a été refusé.
    Port,
    /// Le tampon d'entrée ne se vide pas : rien ne peut être écrit.
    Stuck,
    /// Le contrôleur ne répond pas à une de ses commandes.
    Silent,
    /// Le tampon de sortie ne se vide pas.
    Chatty,
    /// L'autotest a rendu cet octet au lieu de `0x55`.
    SelfTest(u8),
}

impl From<Fault> for Error {
    fn from(_: Fault) -> Self {
        Self::Port
    }
}

/// Ce qui est en service après [`initialize`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Devices {
    /// Un clavier répond sur le premier port, en jeu de codes 2.
    pub keyboard: bool,
    /// Une souris répond sur le second port, dans ce protocole.
    pub mouse: Option<Protocol>,
}

/// Un octet reçu, pour le décodeur de sa source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Byte {
    /// Le port d'où il vient.
    pub source: Source,
    /// L'octet.
    pub value: u8,
    /// Le contrôleur signale une erreur de parité ou de délai : l'octet est
    /// à jeter et le décodeur à remettre au début d'une suite.
    pub damaged: bool,
}

/// Met le contrôleur en service : tampon vidé, traduction coupée, autotest,
/// second port détecté, ports testés, périphériques remis à zéro et
/// identifiés, clavier en jeu 2, souris en mode molette si elle le sait,
/// puis interruptions et horloges ouvertes pour ce qui répond, fermées pour
/// le reste.
///
/// # Errors
///
/// [`Error`] : le contrôleur est refusé, rien n'est en service.
pub fn initialize(port: &mut impl Port) -> Result<Devices, Error> {
    command(port, DISABLE_KEYBOARD)?;
    command(port, DISABLE_MOUSE)?;
    drain(port)?;

    // Interruptions et traduction coupées pendant toute la mise en service.
    let quiet = query(port, READ_CONFIG)?
        & !(CONFIG_KEYBOARD_INTERRUPT | CONFIG_MOUSE_INTERRUPT | CONFIG_TRANSLATION);
    write_config(port, quiet)?;
    let answer = query(port, SELF_TEST)?;
    if answer != SELF_TEST_PASSED {
        return Err(Error::SelfTest(answer));
    }
    // Certains contrôleurs reviennent à leur configuration de départ.
    write_config(port, quiet)?;

    // Un contrôleur à deux ports rend son horloge au second quand on le
    // lui demande.
    command(port, ENABLE_MOUSE)?;
    let dual = query(port, READ_CONFIG)? & CONFIG_MOUSE_CLOCK_OFF == 0;
    command(port, DISABLE_MOUSE)?;

    let keyboard_port = query(port, TEST_KEYBOARD_PORT)? == 0;
    let mouse_port = dual && query(port, TEST_MOUSE_PORT)? == 0;

    // Un seul port ouvert à la fois : une réponse ne peut venir que de lui.
    let mut keyboard = false;
    if keyboard_port {
        command(port, ENABLE_KEYBOARD)?;
        keyboard = start_keyboard(port)?;
        command(port, DISABLE_KEYBOARD)?;
    }
    let mut mouse = None;
    if mouse_port {
        command(port, ENABLE_MOUSE)?;
        mouse = start_mouse(port)?;
        command(port, DISABLE_MOUSE)?;
    }

    let mut config = quiet | CONFIG_KEYBOARD_CLOCK_OFF | CONFIG_MOUSE_CLOCK_OFF;
    if keyboard {
        config = (config | CONFIG_KEYBOARD_INTERRUPT) & !CONFIG_KEYBOARD_CLOCK_OFF;
    }
    if mouse.is_some() {
        config = (config | CONFIG_MOUSE_INTERRUPT) & !CONFIG_MOUSE_CLOCK_OFF;
    }
    // Les horloges rendues par la configuration rouvrent les ports.
    write_config(port, config)?;
    Ok(Devices { keyboard, mouse })
}

/// Prend l'octet que le contrôleur présente, s'il y en a un. À appeler à
/// chaque interruption, en boucle jusqu'à `None`.
///
/// # Errors
///
/// [`Error::Port`].
pub fn poll(port: &mut impl Port) -> Result<Option<Byte>, Error> {
    let status = port.status()?;
    if status & STATUS_OUTPUT_FULL == 0 {
        return Ok(None);
    }
    let value = port.data()?;
    Ok(Some(Byte {
        source: if status & STATUS_AUXILIARY == 0 {
            Source::Keyboard
        } else {
            Source::Mouse
        },
        value,
        damaged: status & (STATUS_TIMEOUT | STATUS_PARITY) != 0,
    }))
}

/// Envoie un octet à un périphérique (les voyants du clavier, par
/// exemple) ; sa réponse arrive par [`poll`].
///
/// # Errors
///
/// [`Error::Stuck`], [`Error::Port`].
pub fn send(port: &mut impl Port, target: Source, byte: u8) -> Result<(), Error> {
    if target == Source::Mouse {
        command(port, TO_MOUSE)?;
    }
    ready_to_write(port)?;
    port.write_data(byte)?;
    Ok(())
}

/// Clavier : remise à zéro, balayage coupé, jeu 2, balayage rendu.
fn start_keyboard(port: &mut impl Port) -> Result<bool, Error> {
    let source = Source::Keyboard;
    if !reset(port, source)? {
        return Ok(false);
    }
    for byte in [DEVICE_DISABLE, DEVICE_SCAN_SET, 2, DEVICE_ENABLE] {
        if !acknowledged(port, source, byte)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Souris : remise à zéro, mode molette puis cinq boutons si elle les
/// sait, envoi des paquets ouvert.
fn start_mouse(port: &mut impl Port) -> Result<Option<Protocol>, Error> {
    let source = Source::Mouse;
    // L'identifiant qui suit l'autotest est jeté avec les octets parasites
    // par l'attente de l'accusé suivant ; il est redemandé plus bas.
    if !reset(port, source)? {
        return Ok(None);
    }
    let mut protocol = match identify_after(port, &[200, 100, 80])? {
        Some(0) => Protocol::Standard,
        Some(3) => Protocol::Wheel,
        _ => return Ok(None),
    };
    if protocol == Protocol::Wheel {
        protocol = match identify_after(port, &[200, 200, 80])? {
            Some(3) => Protocol::Wheel,
            Some(4) => Protocol::FiveButton,
            _ => return Ok(None),
        };
    }
    if !acknowledged(port, source, DEVICE_ENABLE)? {
        return Ok(None);
    }
    Ok(Some(protocol))
}

/// Remet le périphérique à zéro et attend la réussite de son autotest.
fn reset(port: &mut impl Port, source: Source) -> Result<bool, Error> {
    Ok(acknowledged(port, source, DEVICE_RESET)?
        && reply(port, source, RESET_TRIES)? == Some(DEVICE_TEST_PASSED))
}

/// Règle les fréquences `rates` l'une après l'autre, puis demande à la
/// souris son identifiant.
fn identify_after(port: &mut impl Port, rates: &[u8]) -> Result<Option<u8>, Error> {
    let source = Source::Mouse;
    for &rate in rates {
        if !acknowledged(port, source, DEVICE_SAMPLE_RATE)? || !acknowledged(port, source, rate)? {
            return Ok(None);
        }
    }
    if !acknowledged(port, source, DEVICE_IDENTIFY)? {
        return Ok(None);
    }
    reply(port, source, REPLY_TRIES)
}

/// Envoie `byte` au périphérique et attend son accusé ; le renvoie s'il le
/// demande, [`SENDS`] fois au plus. Les autres octets sont jetés.
fn acknowledged(port: &mut impl Port, source: Source, byte: u8) -> Result<bool, Error> {
    for _ in 0..SENDS {
        send(port, source, byte)?;
        let mut resend = false;
        for _ in 0..REPLY_TRIES {
            match take(port, source)? {
                Some(ACKNOWLEDGE) => return Ok(true),
                Some(RESEND) => {
                    resend = true;
                    break;
                }
                Some(_) | None => {}
            }
        }
        if !resend {
            return Ok(false);
        }
    }
    Ok(false)
}

/// Premier octet venu de `source` en `tries` essais au plus.
fn reply(port: &mut impl Port, source: Source, tries: u32) -> Result<Option<u8>, Error> {
    for _ in 0..tries {
        if let Some(byte) = take(port, source)? {
            return Ok(Some(byte));
        }
    }
    Ok(None)
}

/// Un essai : l'octet présenté s'il vient de `source` sans erreur ; sinon
/// il est jeté ; sans octet, une attente.
fn take(port: &mut impl Port, source: Source) -> Result<Option<u8>, Error> {
    match poll(port)? {
        Some(byte) if byte.source == source && !byte.damaged => Ok(Some(byte.value)),
        Some(_) => Ok(None),
        None => {
            port.pause();
            Ok(None)
        }
    }
}

/// Attend que le contrôleur puisse recevoir un octet.
fn ready_to_write(port: &mut impl Port) -> Result<(), Error> {
    for _ in 0..WRITE_TRIES {
        if port.status()? & STATUS_INPUT_FULL == 0 {
            return Ok(());
        }
        port.pause();
    }
    Err(Error::Stuck)
}

/// Envoie une commande au contrôleur.
fn command(port: &mut impl Port, byte: u8) -> Result<(), Error> {
    ready_to_write(port)?;
    port.write_command(byte)?;
    Ok(())
}

/// Envoie une commande au contrôleur et attend l'octet qu'il répond.
fn query(port: &mut impl Port, byte: u8) -> Result<u8, Error> {
    command(port, byte)?;
    for _ in 0..REPLY_TRIES {
        match poll(port)? {
            Some(answer) => return Ok(answer.value),
            None => port.pause(),
        }
    }
    Err(Error::Silent)
}

fn write_config(port: &mut impl Port, config: u8) -> Result<(), Error> {
    command(port, WRITE_CONFIG)?;
    ready_to_write(port)?;
    port.write_data(config)?;
    Ok(())
}

/// Jette ce que le tampon de sortie contient.
fn drain(port: &mut impl Port) -> Result<(), Error> {
    for _ in 0..DRAIN_MAX {
        if poll(port)?.is_none() {
            return Ok(());
        }
    }
    Err(Error::Chatty)
}
