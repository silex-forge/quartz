//! Les commandes de virtio-gpu 2D, encodées octet par octet, et les
//! réponses du périphérique, décodées comme des données hostiles.
//!
//! Chaque commande commence par l'en-tête de 24 octets
//! (`virtio_gpu_ctrl_hdr`) : type, drapeaux, barrière, contexte. Une
//! réponse commence par le même en-tête ; son type dit si la commande est
//! faite (`OK_*`) ou refusée (`ERR_*`).

use crate::accel;
use crate::display::{DisplayInfo, Edid};

/// Octets de l'en-tête d'une commande ou d'une réponse.
pub const HEADER_BYTES: usize = 24;
/// Octets d'une entrée de la liste des pages d'une ressource.
pub const ENTRY_BYTES: usize = 16;
/// Octets d'une commande, au plus.
pub const MAX_COMMAND_BYTES: usize = accel::MAX_COMMAND_BYTES;
/// Octets de la réponse la plus longue (`virtio_gpu_resp_edid`).
pub const MAX_RESPONSE_BYTES: usize = 1056;

/// Drapeau de l'en-tête : la commande porte une barrière.
pub const FLAG_FENCE: u32 = 1;

/// Format B8G8R8X8 : octets bleu, vert, rouge, ignoré ; un pixel
/// `0xFFRRGGBB` de Jaspe, petit-boutiste.
pub const FORMAT_B8G8R8X8: u32 = 2;
/// Format B8G8R8A8 : celui du curseur, `0xAARRGGBB`.
pub const FORMAT_B8G8R8A8: u32 = 1;

/// Types des commandes.
pub mod kind {
    /// Lire les définitions des sorties.
    pub const GET_DISPLAY_INFO: u32 = 0x0100;
    /// Créer une ressource 2D.
    pub const RESOURCE_CREATE_2D: u32 = 0x0101;
    /// Détruire une ressource.
    pub const RESOURCE_UNREF: u32 = 0x0102;
    /// Montrer une ressource sur une sortie.
    pub const SET_SCANOUT: u32 = 0x0103;
    /// Afficher une zone d'une ressource.
    pub const RESOURCE_FLUSH: u32 = 0x0104;
    /// Copier une zone des pages d'une ressource vers l'hôte.
    pub const TRANSFER_TO_HOST_2D: u32 = 0x0105;
    /// Donner des pages à une ressource.
    pub const RESOURCE_ATTACH_BACKING: u32 = 0x0106;
    /// Reprendre les pages d'une ressource.
    pub const RESOURCE_DETACH_BACKING: u32 = 0x0107;
    /// Lire l'EDID d'une sortie.
    pub const GET_EDID: u32 = 0x010A;
    /// Forme et place du curseur.
    pub const UPDATE_CURSOR: u32 = 0x0300;
    /// Place du curseur.
    pub const MOVE_CURSOR: u32 = 0x0301;
    /// Réponse : faite, sans donnée.
    pub const OK_NODATA: u32 = 0x1100;
    /// Réponse : les définitions des sorties.
    pub const OK_DISPLAY_INFO: u32 = 0x1101;
    /// Réponse : l'EDID.
    pub const OK_EDID: u32 = 0x1104;
    /// Premier type d'erreur.
    pub const ERR_UNSPEC: u32 = 0x1200;
    /// Dernier type d'erreur connu.
    pub const ERR_INVALID_PARAMETER: u32 = 0x1205;
}

/// Un rectangle de virtio-gpu : coin et taille, en pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    /// Bord gauche.
    pub x: u32,
    /// Bord haut.
    pub y: u32,
    /// Largeur.
    pub width: u32,
    /// Hauteur.
    pub height: u32,
}

/// Une commande de la file de contrôle ou de celle du curseur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Lire les définitions des sorties.
    GetDisplayInfo,
    /// Lire l'EDID de la sortie `scanout`.
    GetEdid {
        /// La sortie.
        scanout: u32,
    },
    /// Créer la ressource `id`.
    Create {
        /// Identifiant, non nul.
        id: u32,
        /// Format des pixels.
        format: u32,
        /// Largeur.
        width: u32,
        /// Hauteur.
        height: u32,
    },
    /// Détruire la ressource `id`.
    Unref {
        /// Identifiant.
        id: u32,
    },
    /// Donner à la ressource `id` les `entries` entrées qui suivent la
    /// commande, dans un second tampon.
    Attach {
        /// Identifiant.
        id: u32,
        /// Nombre d'entrées.
        entries: u32,
    },
    /// Reprendre les pages de la ressource `id`.
    Detach {
        /// Identifiant.
        id: u32,
    },
    /// Montrer `rect` de la ressource `id` sur la sortie `scanout` ; `id`
    /// nul éteint la sortie.
    SetScanout {
        /// La sortie.
        scanout: u32,
        /// Identifiant.
        id: u32,
        /// Zone de la ressource montrée.
        rect: Rect,
    },
    /// Copier `rect` des pages de la ressource vers l'hôte ; la première
    /// ligne commence à `offset` octets des pages.
    Transfer {
        /// Identifiant.
        id: u32,
        /// Zone.
        rect: Rect,
        /// Décalage du coin dans les pages.
        offset: u64,
    },
    /// Afficher `rect` de la ressource `id`.
    Flush {
        /// Identifiant.
        id: u32,
        /// Zone.
        rect: Rect,
    },
    /// Une commande de l'accélération sans donnée en réponse, dans un lot
    /// de l'écran : le pilote s'en sert pour son contexte de copie
    /// (`blit`).
    Accel(accel::Command),
    /// Forme du curseur (ressource `id`, nulle : caché), point actif et
    /// place, sur la file du curseur.
    UpdateCursor {
        /// La sortie.
        scanout: u32,
        /// Colonne.
        x: u32,
        /// Ligne.
        y: u32,
        /// Ressource de la forme, 64 × 64.
        id: u32,
        /// Point actif, colonne.
        hot_x: u32,
        /// Point actif, ligne.
        hot_y: u32,
    },
    /// Place du curseur, sur la file du curseur.
    MoveCursor {
        /// La sortie.
        scanout: u32,
        /// Colonne.
        x: u32,
        /// Ligne.
        y: u32,
    },
}

/// Ce qu'une commande attend en réponse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    /// `OK_NODATA`.
    NoData,
    /// `OK_DISPLAY_INFO`.
    DisplayInfo,
    /// `OK_EDID`.
    Edid,
}

impl Expect {
    /// Octets de la réponse attendue.
    #[must_use]
    pub const fn bytes(self) -> usize {
        match self {
            Self::NoData => HEADER_BYTES,
            Self::DisplayInfo => HEADER_BYTES + 16 * 24,
            Self::Edid => MAX_RESPONSE_BYTES,
        }
    }

    const fn kind(self) -> u32 {
        match self {
            Self::NoData => kind::OK_NODATA,
            Self::DisplayInfo => kind::OK_DISPLAY_INFO,
            Self::Edid => kind::OK_EDID,
        }
    }
}

/// Écrit des mots petit-boutistes dans un tableau, sans jamais en sortir.
struct Writer<'a> {
    out: &'a mut [u8],
    at: usize,
}

impl Writer<'_> {
    fn bytes(&mut self, bytes: &[u8]) {
        let end = self.at.saturating_add(bytes.len());
        if let Some(target) = self.out.get_mut(self.at..end) {
            target.copy_from_slice(bytes);
        }
        self.at = end;
    }

    fn u32(&mut self, value: u32) {
        self.bytes(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }

    fn rect(&mut self, rect: Rect) {
        for value in [rect.x, rect.y, rect.width, rect.height] {
            self.u32(value);
        }
    }
}

impl Command {
    /// Type de la commande.
    #[must_use]
    pub const fn kind(&self) -> u32 {
        match self {
            Self::GetDisplayInfo => kind::GET_DISPLAY_INFO,
            Self::GetEdid { .. } => kind::GET_EDID,
            Self::Create { .. } => kind::RESOURCE_CREATE_2D,
            Self::Unref { .. } => kind::RESOURCE_UNREF,
            Self::Attach { .. } => kind::RESOURCE_ATTACH_BACKING,
            Self::Detach { .. } => kind::RESOURCE_DETACH_BACKING,
            Self::SetScanout { .. } => kind::SET_SCANOUT,
            Self::Transfer { .. } => kind::TRANSFER_TO_HOST_2D,
            Self::Flush { .. } => kind::RESOURCE_FLUSH,
            Self::Accel(command) => command.kind(),
            Self::UpdateCursor { .. } => kind::UPDATE_CURSOR,
            Self::MoveCursor { .. } => kind::MOVE_CURSOR,
        }
    }

    /// La réponse attendue.
    #[must_use]
    pub const fn expects(&self) -> Expect {
        match self {
            Self::GetDisplayInfo => Expect::DisplayInfo,
            Self::GetEdid { .. } => Expect::Edid,
            _ => Expect::NoData,
        }
    }

    /// Octets de la commande encodée.
    #[must_use]
    pub const fn bytes(&self) -> usize {
        match self {
            Self::GetDisplayInfo => HEADER_BYTES,
            Self::GetEdid { .. }
            | Self::Unref { .. }
            | Self::Attach { .. }
            | Self::Detach { .. } => 32,
            Self::Accel(command) => command.bytes(),
            Self::Create { .. } => 40,
            Self::SetScanout { .. } | Self::Flush { .. } => 48,
            Self::Transfer { .. } | Self::UpdateCursor { .. } | Self::MoveCursor { .. } => 56,
        }
    }

    /// Encode la commande dans `out`, avec une barrière `fence` si elle en
    /// porte une ; rend les octets écrits, `None` si `out` est trop court.
    #[must_use]
    pub fn encode(&self, fence: Option<u64>, out: &mut [u8]) -> Option<usize> {
        if let Self::Accel(command) = self {
            // Rien de ce qu'un lot de l'écran ne saurait pas lire.
            return match command.expects() {
                accel::Expect::NoData => command.encode(fence, None, out),
                _ => None,
            };
        }
        let len = self.bytes();
        let out = out.get_mut(..len)?;
        out.fill(0);
        let mut w = Writer { out, at: 0 };
        w.u32(self.kind());
        w.u32(if fence.is_some() { FLAG_FENCE } else { 0 });
        w.u64(fence.unwrap_or(0));
        w.u64(0); // contexte, anneau, remplissage
        match *self {
            // Encodée plus haut.
            Self::Accel(_) => {}
            Self::GetDisplayInfo => {}
            Self::GetEdid { scanout } => w.u32(scanout),
            Self::Create {
                id,
                format,
                width,
                height,
            } => {
                for value in [id, format, width, height] {
                    w.u32(value);
                }
            }
            Self::Unref { id } | Self::Detach { id } => w.u32(id),
            Self::Attach { id, entries } => {
                w.u32(id);
                w.u32(entries);
            }
            Self::SetScanout { scanout, id, rect } => {
                w.rect(rect);
                w.u32(scanout);
                w.u32(id);
            }
            Self::Transfer { id, rect, offset } => {
                w.rect(rect);
                w.u64(offset);
                w.u32(id);
            }
            Self::Flush { id, rect } => {
                w.rect(rect);
                w.u32(id);
            }
            Self::UpdateCursor {
                scanout,
                x,
                y,
                id,
                hot_x,
                hot_y,
            } => {
                for value in [scanout, x, y, 0, id, hot_x, hot_y] {
                    w.u32(value);
                }
            }
            Self::MoveCursor { scanout, x, y } => {
                for value in [scanout, x, y] {
                    w.u32(value);
                }
            }
        }
        Some(len)
    }
}

/// Une entrée de la liste des pages d'une ressource : adresse et longueur.
#[must_use]
pub fn entry(address: u64, length: u32) -> [u8; ENTRY_BYTES] {
    let mut bytes = [0; ENTRY_BYTES];
    let mut w = Writer {
        out: &mut bytes,
        at: 0,
    };
    w.u64(address);
    w.u32(length);
    bytes
}

/// Une réponse de succès.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// Faite.
    NoData,
    /// Les définitions des sorties.
    DisplayInfo(DisplayInfo),
    /// L'EDID, lu ; `None` s'il est illisible (ce n'est pas une faute du
    /// périphérique : un écran peut mentir).
    Edid(Option<Edid>),
}

/// Refus du périphérique : la commande n'est pas faite, la file reste
/// saine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `ERR_UNSPEC`.
    Unspecified,
    /// `ERR_OUT_OF_MEMORY`.
    OutOfMemory,
    /// `ERR_INVALID_SCANOUT_ID`.
    Scanout,
    /// `ERR_INVALID_RESOURCE_ID`.
    Resource,
    /// `ERR_INVALID_CONTEXT_ID`.
    Context,
    /// `ERR_INVALID_PARAMETER`.
    Parameter,
}

/// Réponse qui n'est pas du protocole : le périphérique ment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    let mut word = [0; 4];
    word.copy_from_slice(slice);
    Some(u32::from_le_bytes(word))
}

fn quad(bytes: &[u8], at: usize) -> Option<u64> {
    let slice = bytes.get(at..at.checked_add(8)?)?;
    let mut word = [0; 8];
    word.copy_from_slice(slice);
    Some(u64::from_le_bytes(word))
}

/// Décode la réponse `bytes` (les octets que le périphérique dit avoir
/// écrits) à une commande qui attend `expect`, envoyée avec la barrière
/// `fence`.
///
/// # Errors
///
/// [`Malformed`] : réponse trop courte, d'un type inconnu ou d'un autre
/// type que celui attendu, barrière perdue ou changée.
pub fn decode(
    bytes: &[u8],
    expect: Expect,
    fence: Option<u64>,
) -> Result<Result<Reply, Refusal>, Malformed> {
    let kind = word(bytes, 0).ok_or(Malformed)?;
    let flags = word(bytes, 4).ok_or(Malformed)?;
    let fence_id = quad(bytes, 8).ok_or(Malformed)?;
    if bytes.len() < HEADER_BYTES {
        return Err(Malformed);
    }
    let refusal = match kind {
        0x1200 => Some(Refusal::Unspecified),
        0x1201 => Some(Refusal::OutOfMemory),
        0x1202 => Some(Refusal::Scanout),
        0x1203 => Some(Refusal::Resource),
        0x1204 => Some(Refusal::Context),
        kind::ERR_INVALID_PARAMETER => Some(Refusal::Parameter),
        _ => None,
    };
    if let Some(refusal) = refusal {
        return Ok(Err(refusal));
    }
    if kind != expect.kind() {
        return Err(Malformed);
    }
    // Une commande avec barrière revient avec la même barrière.
    if let Some(fence) = fence
        && (flags & FLAG_FENCE == 0 || fence_id != fence)
    {
        return Err(Malformed);
    }
    if bytes.len() < expect.bytes() {
        return Err(Malformed);
    }
    let body = bytes.get(HEADER_BYTES..).ok_or(Malformed)?;
    Ok(Ok(match expect {
        Expect::NoData => Reply::NoData,
        Expect::DisplayInfo => Reply::DisplayInfo(DisplayInfo::parse(body)),
        Expect::Edid => {
            let size = word(body, 0).ok_or(Malformed)?;
            let edid = usize::try_from(size)
                .ok()
                .and_then(|size| body.get(8..8_usize.checked_add(size)?))
                .and_then(Edid::parse);
            Reply::Edid(edid)
        }
    }))
}
