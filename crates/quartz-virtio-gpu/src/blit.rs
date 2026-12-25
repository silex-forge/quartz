//! La copie, **par la carte de l'hôte**, d'une image du moteur de rendu
//! dans une image de balayage du pilote.
//!
//! Un blob montré tel quel resterait à la main du moteur de rendu : ce
//! qu'il y écrirait ensuite pourrait se voir sans présentation. Le pilote
//! en prend donc une copie privée au moment où le détenteur de l'écran
//! présente. Aucun pixel ne passe par le processeur : la copie est une
//! commande de la carte, dans un contexte de rendu qui n'est qu'au pilote
//! (capset « virgl2 », et non Venus) et où il ne soumet que les deux
//! commandes d'ici.
//!
//! Chaque commande est une suite de mots petit-boutistes : un en-tête
//! (numéro, puis nombre de mots qui suivent dans les seize bits hauts), et
//! ses mots. Numéros et places viennent du protocole public de
//! virglrenderer.

use quartz_fb::Damage;

use crate::command::FORMAT_B8G8R8X8;

/// Le capset du contexte de copie : virgl, version 2.
pub const CAPSET_VIRGL2: u32 = 2;
/// Commande 16, vingt et un mots : porter un rectangle d'une ressource dans
/// l'autre. Et non la 17 (« copier une région ») : elle ignore que l'hôte
/// range les images de balayage de bas en haut et celles des blobs de haut
/// en bas, et l'image arrive retournée.
const BLIT: u32 = 21 << 16 | 16;
/// Les quatre composantes, sans filtre, ni découpe, ni mélange.
const PLAIN: u32 = 0xF;
/// Commande 49, dix mots : dire quelle image porte un blob.
const SET_TYPE: u32 = 10 << 16 | 49;
/// Usage de l'image : lue par les copies et les nuanceurs.
const BIND_SAMPLER_VIEW: u32 = 1 << 3;
/// Mots de [`typed`] et d'une copie, en-tête compris.
const TYPED_WORDS: usize = 11;
const COPY_WORDS: usize = 22;
/// Octets de [`typed`].
pub const TYPED_BYTES: usize = TYPED_WORDS * 4;
/// Octets de [`copies`], au plus.
pub const COPIES_BYTES: usize = COPY_WORDS * 4 * Damage::MAX_RECTS;

fn write(words: &[u32], out: &mut [u8]) {
    for (slot, word) in out.chunks_exact_mut(4).zip(words) {
        slot.copy_from_slice(&word.to_le_bytes());
    }
}

/// Le blob `resource` porte, dès son premier octet, une image de `width` ×
/// `height` pixels [`FORMAT_B8G8R8X8`], `stride` octets par ligne. À dire
/// une fois, avant toute copie ; l'hôte ne sait pas changer d'avis.
#[must_use]
pub fn typed(resource: u32, (width, height): (u32, u32), stride: u32) -> [u8; TYPED_BYTES] {
    let words: [u32; TYPED_WORDS] = [
        SET_TYPE,
        resource,
        FORMAT_B8G8R8X8,
        BIND_SAMPLER_VIEW,
        width,
        height,
        0,
        // Disposition linéaire (modificateur 0), un plan, au début.
        0,
        0,
        stride,
        0,
    ];
    let mut out = [0; TYPED_BYTES];
    write(&words, &mut out);
    out
}

/// Copie ces zones de l'image `from` à la même place dans `to` ; rend les
/// octets écrits.
pub fn copies(from: u32, to: u32, zones: &Damage, out: &mut [u8; COPIES_BYTES]) -> usize {
    let mut len = 0_usize;
    for (slot, zone) in out.chunks_exact_mut(COPY_WORDS * 4).zip(zones.rects()) {
        let rect = crate::scanout::card_rect(zone);
        let words: [u32; COPY_WORDS] = [
            BLIT,
            PLAIN,
            0,
            0,
            to,
            0,
            FORMAT_B8G8R8X8,
            rect.x,
            rect.y,
            0,
            rect.width,
            rect.height,
            1,
            from,
            0,
            FORMAT_B8G8R8X8,
            rect.x,
            rect.y,
            0,
            rect.width,
            rect.height,
            1,
        ];
        write(&words, slot);
        len = len.saturating_add(slot.len());
    }
    len
}
