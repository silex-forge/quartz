//! Registres et champs de l'affichage, version 14.00.
//!
//! Décalages et masques repris de fichiers d'i915 (Linux v7.4) sous licence
//! MIT, Copyright © Intel Corporation : voir `LICENSE-i915` et `NOTICE`.
//! Les registres d'un tuyau sont ceux du tuyau A ; [`crate::Pipe::at`]
//! donne ceux des autres.

/// Version de l'affichage : architecture (bits 31 à 22), révision (21 à
/// 14), pas (5 à 0). `intel_display_regs.h`.
pub const GMD_ID_DISPLAY: u32 = 0x5_10A0;
/// États d'économie d'énergie permis. `intel_display_regs.h`.
pub const DC_STATE_EN: u32 = 0x4_5504;
/// États profonds (DC3CO, DC5, DC6 : bits 0 et 1 ; DC9 : bit 3).
pub const DC_STATE_ANY: u32 = 0b1011;
/// Puits d'alimentation, demandes du micrologiciel et états.
/// `intel_display_regs.h`.
pub const PWR_WELL_CTL1: u32 = 0x4_5400;
/// Bit d'état du puits commun (indice 0) ; l'état de l'indice n est au bit
/// 2 n.
pub const PWR_WELL_COMMON: u32 = 1;
/// Indice du puits du tuyau A ; les suivants suivent.
pub const PWR_WELL_PIPE_A: u32 = 5;

/// Transcodeur : validation et état. `intel_display_regs.h`.
pub const TRANSCONF: u32 = 0x7_0008;
/// Transcodeur demandé et en marche (bits 31 et 30).
pub const TRANSCONF_ON: u32 = 0xC000_0000;
/// Sortie du transcodeur. `intel_display_regs.h`.
pub const TRANS_DDI_FUNC_CTL: u32 = 0x6_0400;
/// Taille de l'image du tuyau, moins un : largeur aux bits hauts.
/// `intel_display_regs.h`.
pub const PIPESRC: u32 = 0x6_001C;
/// Compteur de rafraîchissements, 32 bits. `intel_display_regs.h`.
pub const PIPE_FRMCOUNT: u32 = 0x7_0040;
/// Fréquence variable. `intel_vrr_regs.h`.
pub const VRR_CTL: u32 = 0x6_0420;
/// Auto-rafraîchissement de la dalle. `intel_psr_regs.h`.
pub const PSR_CTL: u32 = 0x6_0800;
/// Auto-rafraîchissement, deuxième version. `intel_psr_regs.h`.
pub const PSR2_CTL: u32 = 0x6_0900;
/// Rejeu par la dalle. `intel_display_regs.h`.
pub const TRANS_DP2_CTL: u32 = 0x6_00A0;
/// Rejeu par la dalle permis.
pub const TRANS_DP2_PANEL_REPLAY: u32 = 1 << 30;
/// Compression de l'image en mémoire, premier bloc. `intel_fbc_regs.h`.
pub const FBC_CTL_A: u32 = 0x4_3208;
/// Second bloc.
pub const FBC_CTL_B: u32 = 0x4_3248;
/// Réunion de tuyaux, tuyau A (pas de 0x200). `intel_vdsc_regs.h`.
pub const DSS_CTL1: u32 = 0x7_8000;
/// Un seul écran dessiné par deux tuyaux : avec compression (bit 29), sans
/// (bits 21 et 20).
pub const DSS_JOINED: u32 = 1 << 29 | 1 << 21 | 1 << 20;

/// Bit de validation, commun à la plupart des registres de contrôle.
pub const ENABLE: u32 = 1 << 31;

/// Plan 1 : contrôle ; les plans suivants suivent à [`PLANE_STEP`].
/// `skl_universal_plane_regs.h`, comme les suivants.
pub const PLANE_CTL: u32 = 0x7_0180;
/// Pas : multiples de 64 octets pour une image linéaire.
pub const PLANE_STRIDE: u32 = 0x7_0188;
/// Place dans l'écran.
pub const PLANE_POS: u32 = 0x7_018C;
/// Taille, moins un : hauteur aux bits hauts.
pub const PLANE_SIZE: u32 = 0x7_0190;
/// Adresse graphique de l'image.
pub const PLANE_SURF: u32 = 0x7_019C;
/// Décalage dans l'image.
pub const PLANE_OFFSET: u32 = 0x7_01A4;
/// Adresse que le balayage lit.
pub const PLANE_SURFLIVE: u32 = 0x7_01AC;
/// Écart entre deux plans d'un tuyau.
pub const PLANE_STEP: u32 = 0x100;
/// Plans d'un tuyau.
pub const PLANES: u32 = 5;

/// Champ du format, bits 27 à 23.
pub const FORMAT_MASK: u32 = 0x0F80_0000;
/// Huit bits par couleur, quatrième octet ignoré.
pub const FORMAT_XRGB_8888: u32 = 4 << 24;
/// Rouge et bleu échangés.
pub const ORDER_RGBX: u32 = 1 << 20;
/// Tout ce qui ferait d'une image autre chose que des lignes droites à la
/// suite : clé de couleur (bits 22 et 21), compression (15 et 4), tuiles
/// (12 à 10), bascule immédiate (9), miroir (8), rotation (1 et 0). Le bit
/// 3, qu'i915 ne nomme pas pour ce plan, est refusé aussi.
pub const LAYOUT_MASK: u32 = 3 << 21 | 1 << 15 | 7 << 10 | 1 << 9 | 1 << 8 | 1 << 4 | 1 << 3 | 3;
/// Pas : champ, bits 11 à 0.
pub const STRIDE_MASK: u32 = 0xFFF;
/// Octets d'une unité de pas d'une image linéaire.
pub const STRIDE_UNIT: u32 = 64;

/// État des interruptions du tuyau A, lu et jamais acquitté ; les tuyaux se
/// suivent tous les 0x10. `intel_display_regs.h`.
pub const DE_PIPE_ISR: u32 = 0x4_4400;
/// Lectures de mémoire refusées à un plan, au curseur ou au
/// microcontrôleur du tuyau (bits 25, 24, 20, 18 et 11 à 7 :
/// `gen8_de_pipe_fault_mask`, `intel_display_irq.c`), et sous-alimentation
/// (bit 31).
pub const PIPE_FAULTS: u32 = 1 << 31 | 1 << 25 | 1 << 24 | 1 << 20 | 1 << 18 | 0x1F << 7;
/// Sous-alimentation constatée, plan par plan, gardée jusqu'à ce qu'on
/// l'efface : on ne l'efface pas. `intel_display_regs.h`.
pub const UNDERRUN_DBG1: u32 = 0x7_0064;
/// Ses quatre champs.
pub const UNDERRUN_ANY: u32 = 0x3F3F_3F3F;

/// Contrôle du curseur. `intel_cursor_regs.h`.
pub const CURSOR_CTL: u32 = 0x7_0080;
/// Mode du curseur ; nul : éteint.
pub const CURSOR_MODE: u32 = 0x27;

/// Tailles de la table globale et de la mémoire volée. `i915_reg.h`, comme
/// les suivants.
pub const GGC: u32 = 0x10_8040;
/// Base de la table globale, 64 bits.
pub const GSMBASE: u32 = 0x10_8100;
/// Base de la mémoire volée, 64 bits.
pub const DSMBASE: u32 = 0x10_80C0;
/// Partie de la mémoire volée réservée à la carte, 64 bits : posée (bit 0),
/// taille (bits 8 et 7), base ([`STOLEN_RESERVED_BASE`]).
pub const STOLEN_RESERVED: u32 = 0x10_82C0;
/// Base de la partie réservée : bits 63 à 20.
pub const STOLEN_RESERVED_BASE: u64 = 0xFFF_FFFF_FFFF << 20;
/// Les bits du registre `offset` qui disent une adresse physique de la
/// machine : le journal les tait.
#[must_use]
pub const fn physical_bits(offset: u32) -> u32 {
    match offset {
        GSMBASE | DSMBASE | STOLEN_RESERVED => 0xFFF0_0000,
        GSMBASE_HI | DSMBASE_HI | STOLEN_RESERVED_HI => u32::MAX,
        _ => 0,
    }
}
const GSMBASE_HI: u32 = GSMBASE + 4;
const DSMBASE_HI: u32 = DSMBASE + 4;
const STOLEN_RESERVED_HI: u32 = STOLEN_RESERVED + 4;
/// Vaut 1 quand le micrologiciel a ouvert la mémoire volée au processeur.
pub const STOLEN_ACCESS: u32 = 0x13_8914;

/// Entrée de table : présente. `intel_gtt.h`, comme les suivants.
pub const PTE_PRESENT: u64 = 1;
/// Entrée de table : adresse relative à la base de la table globale.
pub const PTE_LOCAL: u64 = 2;
/// Adresse qu'une entrée de table peut porter, bits 45 à 12.
pub const PTE_ADDRESS: u64 = 0x3FFF_FFFF_F000;

/// Un registre et son nom, celui du relevé fait sous Linux.
pub type Named = (&'static [u8], u32);

/// Registres communs du compte rendu.
pub const COMMON: [Named; 13] = [
    (b"GMD_ID_DISPLAY", GMD_ID_DISPLAY),
    (b"DC_STATE_EN", DC_STATE_EN),
    (b"PWR_WELL_CTL1", PWR_WELL_CTL1),
    (b"FBC_CTL_A", FBC_CTL_A),
    (b"FBC_CTL_B", FBC_CTL_B),
    (b"GGC", GGC),
    (b"GSMBASE", GSMBASE),
    (b"GSMBASE_HI", GSMBASE_HI),
    (b"DSMBASE", DSMBASE),
    (b"DSMBASE_HI", DSMBASE_HI),
    (b"STOLEN_RESERVED", STOLEN_RESERVED),
    (b"STOLEN_RESERVED_HI", STOLEN_RESERVED_HI),
    (b"STOLEN_ACCESS", STOLEN_ACCESS),
];

/// Registres d'un tuyau alimenté, tuyau A. Les durées de ligne et d'image
/// (`intel_display_regs.h`) et les états d'auto-rafraîchissement
/// (`intel_psr_regs.h`) ne décident de rien : ils se comparent.
pub const PIPE: [Named; 15] = [
    (b"TRANSCONF", TRANSCONF),
    (b"TRANS_DDI_FUNC_CTL", TRANS_DDI_FUNC_CTL),
    (b"PIPESRC", PIPESRC),
    (b"TRANS_HTOTAL", 0x6_0000),
    (b"TRANS_VTOTAL", 0x6_000C),
    (b"TRANS_VBLANK", 0x6_0010),
    (b"TRANS_VSYNC", 0x6_0014),
    (b"TRANS_DP2_CTL", TRANS_DP2_CTL),
    (b"VRR_CTL", VRR_CTL),
    (b"PSR_CTL", PSR_CTL),
    (b"PSR_STATUS", PSR_STATUS),
    (b"PSR2_CTL", PSR2_CTL),
    (b"PSR2_STATUS", PSR2_STATUS),
    (b"CURSOR_CTL", CURSOR_CTL),
    (b"UNDERRUN_DBG1", UNDERRUN_DBG1),
];

const PSR_STATUS: u32 = 0x6_0840;
const PSR2_STATUS: u32 = 0x6_0940;

/// Le registre `offset`, de l'un des tuyaux, dit-il un état qui bouge de
/// lui-même sur une carte dont personne ne touche les réglages ? Lui seul
/// peut changer entre deux relevés.
#[must_use]
pub const fn is_volatile(offset: u32) -> bool {
    matches!(offset & !0x3000, PSR_STATUS | PSR2_STATUS | UNDERRUN_DBG1)
}

/// Registres d'un plan, plan 1 du tuyau A.
pub const PLANE: [Named; 7] = [
    (b"CTL", PLANE_CTL),
    (b"STRIDE", PLANE_STRIDE),
    (b"POS", PLANE_POS),
    (b"SIZE", PLANE_SIZE),
    (b"SURF", PLANE_SURF),
    (b"OFFSET", PLANE_OFFSET),
    (b"SURFLIVE", PLANE_SURFLIVE),
];
