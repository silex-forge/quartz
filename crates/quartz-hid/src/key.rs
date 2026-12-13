//! Nom d'une touche : son usage dans la page clavier de l'USB HID.

/// Touche physique, nommée par son usage USB HID (page `0x07`).
///
/// C'est une position sur le clavier, pas un caractère : la disposition
/// (AZERTY, BÉPO…) est appliquée plus haut. Le futur pilote USB HID rendra
/// les mêmes valeurs sans traduction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(u8);

macro_rules! keys {
    ($($(#[$doc:meta])* $name:ident = $usage:literal;)*) => {
        impl Key {
            $($(#[$doc])* pub const $name: Self = Self($usage);)*
        }
    };
}

keys! {
    /// Lettre A (position QWERTY).
    A = 0x04;
    /// Lettre B.
    B = 0x05;
    /// Lettre C.
    C = 0x06;
    /// Lettre D.
    D = 0x07;
    /// Lettre E.
    E = 0x08;
    /// Lettre F.
    F = 0x09;
    /// Lettre G.
    G = 0x0A;
    /// Lettre H.
    H = 0x0B;
    /// Lettre I.
    I = 0x0C;
    /// Lettre J.
    J = 0x0D;
    /// Lettre K.
    K = 0x0E;
    /// Lettre L.
    L = 0x0F;
    /// Lettre M.
    M = 0x10;
    /// Lettre N.
    N = 0x11;
    /// Lettre O.
    O = 0x12;
    /// Lettre P.
    P = 0x13;
    /// Lettre Q.
    Q = 0x14;
    /// Lettre R.
    R = 0x15;
    /// Lettre S.
    S = 0x16;
    /// Lettre T.
    T = 0x17;
    /// Lettre U.
    U = 0x18;
    /// Lettre V.
    V = 0x19;
    /// Lettre W.
    W = 0x1A;
    /// Lettre X.
    X = 0x1B;
    /// Lettre Y.
    Y = 0x1C;
    /// Lettre Z.
    Z = 0x1D;
    /// Chiffre 1 de la rangée du haut.
    DIGIT_1 = 0x1E;
    /// Chiffre 2.
    DIGIT_2 = 0x1F;
    /// Chiffre 3.
    DIGIT_3 = 0x20;
    /// Chiffre 4.
    DIGIT_4 = 0x21;
    /// Chiffre 5.
    DIGIT_5 = 0x22;
    /// Chiffre 6.
    DIGIT_6 = 0x23;
    /// Chiffre 7.
    DIGIT_7 = 0x24;
    /// Chiffre 8.
    DIGIT_8 = 0x25;
    /// Chiffre 9.
    DIGIT_9 = 0x26;
    /// Chiffre 0.
    DIGIT_0 = 0x27;
    /// Entrée.
    ENTER = 0x28;
    /// Échappement.
    ESCAPE = 0x29;
    /// Retour arrière.
    BACKSPACE = 0x2A;
    /// Tabulation.
    TAB = 0x2B;
    /// Barre d'espace.
    SPACE = 0x2C;
    /// Tiret.
    MINUS = 0x2D;
    /// Égal.
    EQUAL = 0x2E;
    /// Crochet ouvrant.
    LEFT_BRACKET = 0x2F;
    /// Crochet fermant.
    RIGHT_BRACKET = 0x30;
    /// Barre oblique inverse.
    BACKSLASH = 0x31;
    /// Point-virgule.
    SEMICOLON = 0x33;
    /// Apostrophe.
    APOSTROPHE = 0x34;
    /// Accent grave.
    GRAVE = 0x35;
    /// Virgule.
    COMMA = 0x36;
    /// Point.
    PERIOD = 0x37;
    /// Barre oblique.
    SLASH = 0x38;
    /// Verrouillage des majuscules.
    CAPS_LOCK = 0x39;
    /// F1.
    F1 = 0x3A;
    /// F2.
    F2 = 0x3B;
    /// F3.
    F3 = 0x3C;
    /// F4.
    F4 = 0x3D;
    /// F5.
    F5 = 0x3E;
    /// F6.
    F6 = 0x3F;
    /// F7.
    F7 = 0x40;
    /// F8.
    F8 = 0x41;
    /// F9.
    F9 = 0x42;
    /// F10.
    F10 = 0x43;
    /// F11.
    F11 = 0x44;
    /// F12.
    F12 = 0x45;
    /// Impression d'écran.
    PRINT_SCREEN = 0x46;
    /// Arrêt du défilement.
    SCROLL_LOCK = 0x47;
    /// Pause (et Attn, la même touche avec Contrôle).
    PAUSE = 0x48;
    /// Insertion.
    INSERT = 0x49;
    /// Début.
    HOME = 0x4A;
    /// Page précédente.
    PAGE_UP = 0x4B;
    /// Suppression.
    DELETE = 0x4C;
    /// Fin.
    END = 0x4D;
    /// Page suivante.
    PAGE_DOWN = 0x4E;
    /// Flèche droite.
    RIGHT = 0x4F;
    /// Flèche gauche.
    LEFT = 0x50;
    /// Flèche bas.
    DOWN = 0x51;
    /// Flèche haut.
    UP = 0x52;
    /// Verrouillage numérique.
    NUM_LOCK = 0x53;
    /// Division du pavé numérique.
    KEYPAD_SLASH = 0x54;
    /// Multiplication du pavé numérique.
    KEYPAD_ASTERISK = 0x55;
    /// Soustraction du pavé numérique.
    KEYPAD_MINUS = 0x56;
    /// Addition du pavé numérique.
    KEYPAD_PLUS = 0x57;
    /// Entrée du pavé numérique.
    KEYPAD_ENTER = 0x58;
    /// 1 du pavé numérique.
    KEYPAD_1 = 0x59;
    /// 2 du pavé numérique.
    KEYPAD_2 = 0x5A;
    /// 3 du pavé numérique.
    KEYPAD_3 = 0x5B;
    /// 4 du pavé numérique.
    KEYPAD_4 = 0x5C;
    /// 5 du pavé numérique.
    KEYPAD_5 = 0x5D;
    /// 6 du pavé numérique.
    KEYPAD_6 = 0x5E;
    /// 7 du pavé numérique.
    KEYPAD_7 = 0x5F;
    /// 8 du pavé numérique.
    KEYPAD_8 = 0x60;
    /// 9 du pavé numérique.
    KEYPAD_9 = 0x61;
    /// 0 du pavé numérique.
    KEYPAD_0 = 0x62;
    /// Point du pavé numérique.
    KEYPAD_PERIOD = 0x63;
    /// Touche de plus des claviers ISO, à droite du Maj de gauche.
    NON_US_BACKSLASH = 0x64;
    /// Menu contextuel.
    APPLICATION = 0x65;
    /// Contrôle de gauche.
    LEFT_CONTROL = 0xE0;
    /// Maj de gauche.
    LEFT_SHIFT = 0xE1;
    /// Alt de gauche.
    LEFT_ALT = 0xE2;
    /// Touche Silex de gauche (Super).
    LEFT_GUI = 0xE3;
    /// Contrôle de droite.
    RIGHT_CONTROL = 0xE4;
    /// Maj de droite.
    RIGHT_SHIFT = 0xE5;
    /// Alt de droite (Alt Gr).
    RIGHT_ALT = 0xE6;
    /// Touche Silex de droite (Super).
    RIGHT_GUI = 0xE7;
}

impl Key {
    /// Usage USB HID de la touche.
    #[must_use]
    pub const fn usage(self) -> u8 {
        self.0
    }

    /// Touche d'usage `usage`, sans vérifier qu'un clavier la porte.
    #[must_use]
    pub const fn from_usage(usage: u8) -> Self {
        Self(usage)
    }
}
