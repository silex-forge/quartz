//! Descripteurs (USB 2.0, 9.6 ; HID 1.11, 4.2 et 4.3), lus dans les seuls
//! octets reçus.

/// Octets du descripteur de configuration que le pilote lit, au plus.
pub const CONFIG_MAX: usize = 512;
/// Interfaces de démarrage gardées par périphérique, au plus.
pub const INTERFACES: usize = 2;
/// Octets d'un rapport, au plus : la taille des paquets du point de
/// terminaison d'une interface gardée ne la dépasse pas.
pub const REPORT_MAX: u16 = 64;

const TYPE_DEVICE: u8 = 1;
const TYPE_CONFIGURATION: u8 = 2;
const TYPE_INTERFACE: u8 = 4;
const TYPE_ENDPOINT: u8 = 5;
const CLASS_HID: u8 = 3;
const SUBCLASS_BOOT: u8 = 1;

/// Pourquoi une configuration est refusée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Les neuf premiers octets ne sont pas un en-tête de configuration,
    /// ou il y a plus de [`CONFIG_MAX`] octets.
    Header,
    /// Un descripteur de longueur inférieure à deux, ou qui dépasse les
    /// octets reçus.
    Descriptor,
}

/// Ce que sert une interface de démarrage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootKind {
    /// Clavier : rapports de huit octets.
    Keyboard,
    /// Souris : rapports de trois octets ou plus.
    Mouse,
}

/// Une interface HID du protocole de démarrage et son point de
/// terminaison d'interruption entrant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootInterface {
    /// `bInterfaceNumber`.
    pub number: u8,
    /// Clavier ou souris.
    pub kind: BootKind,
    /// Adresse du point de terminaison : bit 7 levé, numéro de 1 à 15.
    pub endpoint: u8,
    /// Taille de ses paquets, de 1 à [`REPORT_MAX`].
    pub max_packet: u16,
    /// `bInterval`, tel qu'écrit.
    pub interval: u8,
}

/// Ce que le pilote retient d'une configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Configuration {
    /// `bConfigurationValue`, à donner à `SET_CONFIGURATION`.
    pub value: u8,
    found: [Option<BootInterface>; INTERFACES],
}

impl Configuration {
    /// Les interfaces de démarrage gardées, dans l'ordre du descripteur.
    pub fn interfaces(&self) -> impl Iterator<Item = BootInterface> + '_ {
        self.found.iter().flatten().copied()
    }
}

/// Taille des paquets du point de terminaison de contrôle, lue dans les
/// huit premiers octets du descripteur de périphérique ; `None` si ce
/// n'en est pas un, ou si la taille n'est pas 8, 16, 32 ou 64.
#[must_use]
pub fn max_packet0(bytes: &[u8]) -> Option<u16> {
    match bytes {
        [length, TYPE_DEVICE, _, _, _, _, _, size, ..]
            if *length >= 8 && matches!(size, 8 | 16 | 32 | 64) =>
        {
            Some(u16::from(*size))
        }
        _ => None,
    }
}

/// `wTotalLength` d'un en-tête de configuration (neuf octets) ; `None` si
/// ce n'en est pas un ou si la longueur est plus courte que l'en-tête.
#[must_use]
pub fn total_length(bytes: &[u8]) -> Option<u16> {
    match bytes {
        [9, TYPE_CONFIGURATION, low, high, _, _, _, _, _, ..] => {
            Some(u16::from_le_bytes([*low, *high])).filter(|total| *total >= 9)
        }
        _ => None,
    }
}

/// Qui est un périphérique, d'après son descripteur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// `idVendor`, jamais nul.
    pub vendor: u16,
    /// `idProduct`.
    pub product: u16,
    /// `bDeviceClass` : 0 quand ce sont les interfaces qui la disent.
    pub class: u8,
    /// `bDeviceSubClass`.
    pub subclass: u8,
    /// `bDeviceProtocol`.
    pub protocol: u8,
}

/// Octets d'un descripteur de périphérique.
pub const DEVICE_BYTES: usize = 18;

/// L'identité lue dans un descripteur de périphérique entier (18 octets) ;
/// `None` si ce n'en est pas un, s'il est tronqué, ou si le fabricant est
/// nul (aucun fabricant ne porte ce numéro : ce sont des octets vides).
#[must_use]
pub fn identity(bytes: &[u8]) -> Option<Identity> {
    match bytes.get(..DEVICE_BYTES)? {
        [
            18,
            TYPE_DEVICE,
            _,
            _,
            class,
            subclass,
            protocol,
            _,
            v0,
            v1,
            p0,
            p1,
            ..,
        ] => Some(Identity {
            vendor: u16::from_le_bytes([*v0, *v1]),
            product: u16::from_le_bytes([*p0, *p1]),
            class: *class,
            subclass: *subclass,
            protocol: *protocol,
        })
        .filter(|identity| identity.vendor != 0),
        _ => None,
    }
}

/// L'interface de démarrage que décrit un descripteur d'interface.
fn boot_interface(descriptor: &[u8]) -> Option<(u8, BootKind)> {
    match descriptor {
        // Réglage alterné 0 seulement : c'est celui d'après la
        // configuration.
        [
            _,
            _,
            number,
            0,
            _,
            CLASS_HID,
            SUBCLASS_BOOT,
            protocol,
            _,
            ..,
        ] => match protocol {
            1 => Some((*number, BootKind::Keyboard)),
            2 => Some((*number, BootKind::Mouse)),
            _ => None,
        },
        _ => None,
    }
}

/// Lit une configuration : `bytes` sont les octets reçus, en-tête compris.
/// Les interfaces HID de démarrage (réglage alterné 0) dont le premier
/// point de terminaison est entrant, d'interruption, de 1 à
/// [`REPORT_MAX`] octets sont gardées, [`INTERFACES`] au plus ; tout le
/// reste est passé. Le parcours suit les longueurs écrites sans jamais
/// sortir de `bytes`.
///
/// # Errors
///
/// [`Error`] : rien n'est gardé.
pub fn configuration(bytes: &[u8]) -> Result<Configuration, Error> {
    if bytes.len() > CONFIG_MAX || total_length(bytes).is_none() {
        return Err(Error::Header);
    }
    let value = bytes.get(5).copied().ok_or(Error::Header)?;
    let mut found = [None; INTERFACES];
    let mut count = 0;
    // Interface de démarrage en attente de son point de terminaison.
    let mut open: Option<(u8, BootKind)> = None;
    let mut rest = bytes;
    // Chaque tour avance d'au moins deux octets.
    while let [length, kind, ..] = rest {
        let length = usize::from(*length);
        if length < 2 {
            return Err(Error::Descriptor);
        }
        let descriptor = rest.get(..length).ok_or(Error::Descriptor)?;
        rest = rest.get(length..).unwrap_or(&[]);
        match *kind {
            TYPE_INTERFACE => open = boot_interface(descriptor),
            TYPE_ENDPOINT => {
                // Le premier point de terminaison d'une interface décide.
                let Some((number, kind)) = open.take() else {
                    continue;
                };
                let [_, _, address, attributes, low, high, interval, ..] = descriptor else {
                    continue;
                };
                let max_packet = u16::from_le_bytes([*low, *high]) & 0x07FF;
                let wanted = address & 0x80 != 0
                    && address & 0x0F != 0
                    && address & 0x70 == 0
                    && attributes & 3 == 3
                    && (1..=REPORT_MAX).contains(&max_packet);
                if let (true, Some(slot)) = (wanted, found.get_mut(count)) {
                    *slot = Some(BootInterface {
                        number,
                        kind,
                        endpoint: *address,
                        max_packet,
                        interval: *interval,
                    });
                    count = count.saturating_add(1);
                }
            }
            _ => {}
        }
    }
    if !rest.is_empty() {
        return Err(Error::Descriptor);
    }
    Ok(Configuration { value, found })
}
