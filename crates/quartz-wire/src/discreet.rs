//! Ce que le journal ou une sortie `Debug` peut montrer d'une adresse ou
//! d'octets venus de l'air. `Debug` compris : il finit tôt ou tard au journal, qui se lit dans le
//! Terminal (essai sur matériel réel du 2026-12-24).

use core::fmt;

/// La moitié d'une adresse, `aa:bb:cc:xx:xx:xx` (la forme de l'assemblage) :
/// le fabricant se lit, pas l'appareil.
#[must_use]
pub fn masked(address: [u8; 6]) -> [u8; 17] {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let digit = |nibble: u8| DIGITS.get(usize::from(nibble)).copied().unwrap_or(b'?');
    let mut out = *b"aa:bb:cc:xx:xx:xx";
    let [a, b, c, ..] = address;
    for (slot, byte) in out.chunks_exact_mut(3).zip([a, b, c]) {
        if let [high, low, _] = slot {
            (*high, *low) = (digit(byte >> 4), digit(byte & 15));
        }
    }
    out
}

/// Une adresse, dont `Debug` n'écrit que la moitié.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Address(pub [u8; 6]);

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(core::str::from_utf8(&masked(self.0)).unwrap_or("?"))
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
