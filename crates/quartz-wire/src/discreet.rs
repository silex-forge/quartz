//! Ce que le journal ou une sortie `Debug` peut montrer d'une adresse ou
//! d'octets : tous deux se lisent dans le Terminal, et une capture se
//! partage (essai sur matériel réel du 2026-12-24).

use core::fmt;

/// La moitié d'une adresse, `aa:bb:cc:xx:xx:xx` : le fabricant se lit, pas
/// l'appareil. Les trois derniers octets sont perdus à la construction :
/// qui tient un `Masked` ne peut plus écrire l'adresse entière. C'est le
/// seul endroit de Quartz où une adresse se masque.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Masked {
    maker: [u8; 3],
}

impl Masked {
    /// Masque `address`.
    #[must_use]
    pub const fn of(address: [u8; 6]) -> Self {
        let [a, b, c, ..] = address;
        Self { maker: [a, b, c] }
    }

    /// `aa:bb:cc:xx:xx:xx`.
    #[must_use]
    pub fn text(&self) -> [u8; 17] {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let digit = |nibble: u8| DIGITS.get(usize::from(nibble)).copied().unwrap_or(b'?');
        let mut out = *b"..:..:..:xx:xx:xx";
        for (slot, byte) in out.chunks_exact_mut(3).zip(self.maker) {
            if let [high, low, _] = slot {
                (*high, *low) = (digit(byte >> 4), digit(byte & 15));
            }
        }
        out
    }
}

impl fmt::Debug for Masked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(core::str::from_utf8(&self.text()).unwrap_or("?"))
    }
}

/// Des octets dont `Debug` n'écrit que le nombre.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Bytes(pub usize);

impl fmt::Debug for Bytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0)
    }
}
