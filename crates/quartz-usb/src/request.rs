//! Paquets de contrôle (USB 2.0, 9.3 ; HID 1.11, 7.2).

/// Un paquet `SETUP` : huit octets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup {
    /// `bmRequestType` : sens (bit 7), genre, destinataire.
    pub request_type: u8,
    /// `bRequest`.
    pub request: u8,
    /// `wValue`.
    pub value: u16,
    /// `wIndex`.
    pub index: u16,
    /// `wLength` : octets de l'étape de données.
    pub length: u16,
}

const GET_DESCRIPTOR: u8 = 6;
const SET_CONFIGURATION: u8 = 9;
const HID_SET_PROTOCOL: u8 = 0x0B;
const DESCRIPTOR_DEVICE: u16 = 1 << 8;
const DESCRIPTOR_CONFIGURATION: u16 = 2 << 8;

impl Setup {
    /// Lire les `length` premiers octets du descripteur de périphérique.
    #[must_use]
    pub const fn get_device_descriptor(length: u16) -> Self {
        Self {
            request_type: 0x80,
            request: GET_DESCRIPTOR,
            value: DESCRIPTOR_DEVICE,
            index: 0,
            length,
        }
    }

    /// Lire les `length` premiers octets du descripteur de la première
    /// configuration (et de ce qui le suit).
    #[must_use]
    pub const fn get_configuration_descriptor(length: u16) -> Self {
        Self {
            request_type: 0x80,
            request: GET_DESCRIPTOR,
            value: DESCRIPTOR_CONFIGURATION,
            index: 0,
            length,
        }
    }

    /// Choisir la configuration `value`.
    #[must_use]
    pub const fn set_configuration(value: u8) -> Self {
        Self {
            request_type: 0x00,
            request: SET_CONFIGURATION,
            value: value as u16,
            index: 0,
            length: 0,
        }
    }

    /// Mettre l'interface HID `interface` au protocole de démarrage.
    #[must_use]
    pub const fn set_boot_protocol(interface: u8) -> Self {
        Self {
            request_type: 0x21,
            request: HID_SET_PROTOCOL,
            value: 0,
            index: interface as u16,
            length: 0,
        }
    }

    /// Les données vont-elles du périphérique vers l'hôte ?
    #[must_use]
    pub const fn device_to_host(&self) -> bool {
        self.request_type & 0x80 != 0
    }

    /// Les huit octets du paquet.
    #[must_use]
    pub const fn bytes(&self) -> [u8; 8] {
        let [v0, v1] = self.value.to_le_bytes();
        let [i0, i1] = self.index.to_le_bytes();
        let [l0, l1] = self.length.to_le_bytes();
        [self.request_type, self.request, v0, v1, i0, i1, l0, l1]
    }
}
