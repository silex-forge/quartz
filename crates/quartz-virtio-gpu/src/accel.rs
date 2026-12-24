//! virtio-gpu accéléré : les commandes par lesquelles un contexte de rendu
//! de l'hôte (Venus) se crée, reçoit des octets, et partage de la mémoire
//! avec l'invité.
//!
//! Cette crate ne décode rien de ce que ces commandes transportent : un
//! capset est rendu en octets bruts, une soumission est une suite de mots
//! que seul le client comprend. Ici, seulement l'enveloppe :
//!
//! - **capsets** ([`Command::CapsetInfo`], [`Command::Capset`]) : ce que
//!   l'hôte sait faire ; la taille demandée est bornée par
//!   [`MAX_CAPSET_BYTES`], et jamais plus d'octets que le périphérique n'en
//!   a écrit ne sont rendus ;
//! - **contextes** ([`Command::ContextCreate`] avec le numéro du capset
//!   dans `context_init`, destruction, ressources attachées) ;
//! - **blobs** ([`Command::CreateBlob`], mémoire de l'hôte seulement ;
//!   [`Command::MapBlob`] à un décalage de la fenêtre de l'hôte,
//!   [`Command::UnmapBlob`]) ;
//! - **soumission** ([`Command::Submit`]) : au plus [`MAX_SUBMIT_BYTES`]
//!   octets, des mots entiers, envoyés dans un tampon à part ;
//! - **balayage** d'un blob ([`Command::ScanoutBlob`]).
//!
//! Une commande qui n'a pas de sens (contexte ou ressource 0, blob vide,
//! soumission trop grande…) n'est pas encodée : [`Command::encode`] rend
//! `None`. Les réponses viennent d'un périphérique hostile :
//! [`decode`] ne rend que ce qui est du type attendu et de la longueur
//! écrite.

use quartz_virtio::features::Features;

use crate::command::{FLAG_FENCE, HEADER_BYTES, Malformed, Rect, Refusal};

/// Fonctionnalité : le périphérique a un moteur de rendu (virgl).
pub const FEATURE_VIRGL: u64 = 1 << 0;
/// Fonctionnalité : ressources « blob ».
pub const FEATURE_RESOURCE_BLOB: u64 = 1 << 3;
/// Fonctionnalité : contextes typés par un capset (`context_init`).
pub const FEATURE_CONTEXT_INIT: u64 = 1 << 4;
/// Les trois fonctionnalités sans lesquelles rien d'accéléré ne se fait.
const NEEDED: u64 = FEATURE_VIRGL | FEATURE_RESOURCE_BLOB | FEATURE_CONTEXT_INIT;
/// Fonctionnalités que demande un pilote qui veut l'accélération : celles
/// du 2D, plus les trois de l'accélération. Ce que le périphérique n'offre
/// pas n'est pas négocié : voir [`offered`].
pub const WANTED: Features = Features::from_bits(crate::FEATURE_EDID | NEEDED);

/// Le périphérique offre-t-il tout ce qu'il faut à l'accélération ?
#[must_use]
pub const fn offered(features: Features) -> bool {
    features.has(NEEDED)
}

/// Identifiant de la région de mémoire partagée où l'hôte projette ses
/// blobs (la « fenêtre de l'hôte »).
pub const SHM_HOST_VISIBLE: u8 = 1;
/// Capset de Venus (Vulkan transporté).
pub const CAPSET_VENUS: u32 = 4;
/// Octets d'un capset, au plus (celui de Venus en fait 160).
pub const MAX_CAPSET_BYTES: u32 = 1024;
/// Octets d'une soumission, au plus.
pub const MAX_SUBMIT_BYTES: u32 = 4096;
/// Octets de la plus longue commande encodée (hors charge).
pub const MAX_COMMAND_BYTES: usize = 96;
/// Drapeau de l'en-tête : `ring_idx` est renseigné.
pub const FLAG_INFO_RING_IDX: u32 = 1 << 1;
/// Blob dont la mémoire est à l'hôte.
pub const BLOB_MEM_HOST3D: u32 = 2;
/// Blob que l'invité peut projeter.
pub const BLOB_FLAG_MAPPABLE: u32 = 1;
/// Blob partageable avec un autre contexte de l'hôte.
pub const BLOB_FLAG_SHAREABLE: u32 = 2;
/// Taille d'une page : un blob et son décalage en sont des multiples.
const PAGE: u64 = 4096;

/// Types des commandes et des réponses.
pub mod kind {
    /// Demande d'un capset : son identifiant et sa taille.
    pub const GET_CAPSET_INFO: u32 = 0x0108;
    /// Demande des octets d'un capset.
    pub const GET_CAPSET: u32 = 0x0109;
    /// Libération d'une ressource (la même commande qu'en 2D).
    pub const RESOURCE_UNREF: u32 = 0x0102;
    /// Création d'un blob.
    pub const RESOURCE_CREATE_BLOB: u32 = 0x010C;
    /// Balayage d'un blob.
    pub const SET_SCANOUT_BLOB: u32 = 0x010D;
    /// Création d'un contexte.
    pub const CTX_CREATE: u32 = 0x0200;
    /// Destruction d'un contexte.
    pub const CTX_DESTROY: u32 = 0x0201;
    /// Ressource attachée à un contexte.
    pub const CTX_ATTACH_RESOURCE: u32 = 0x0202;
    /// Ressource détachée d'un contexte.
    pub const CTX_DETACH_RESOURCE: u32 = 0x0203;
    /// Octets soumis à un contexte.
    pub const SUBMIT_3D: u32 = 0x0207;
    /// Projection d'un blob dans la fenêtre de l'hôte.
    pub const RESOURCE_MAP_BLOB: u32 = 0x0208;
    /// Fin de la projection d'un blob.
    pub const RESOURCE_UNMAP_BLOB: u32 = 0x0209;
    /// Réponse : fait, sans donnée.
    pub const OK_NODATA: u32 = 0x1100;
    /// Réponse : identifiant et taille d'un capset.
    pub const OK_CAPSET_INFO: u32 = 0x1102;
    /// Réponse : octets d'un capset.
    pub const OK_CAPSET: u32 = 0x1103;
    /// Réponse : attributs de la projection d'un blob.
    pub const OK_MAP_INFO: u32 = 0x1106;
}

/// Une commande de l'accélération.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Quel est le capset de ce rang ?
    CapsetInfo {
        /// Rang, de 0 au nombre de capsets de la configuration.
        index: u32,
    },
    /// Les octets d'un capset.
    Capset {
        /// Identifiant du capset.
        id: u32,
        /// Version demandée.
        version: u32,
        /// Octets attendus, de 1 à [`MAX_CAPSET_BYTES`].
        bytes: u32,
    },
    /// Crée un contexte du type de ce capset.
    ContextCreate {
        /// Numéro du contexte, non nul, choisi par le pilote.
        context: u32,
        /// Capset, de 1 à 255.
        capset: u32,
    },
    /// Détruit un contexte.
    ContextDestroy {
        /// Le contexte.
        context: u32,
    },
    /// Donne une ressource à un contexte.
    ContextAttach {
        /// Le contexte.
        context: u32,
        /// La ressource.
        resource: u32,
    },
    /// Reprend une ressource à un contexte.
    ContextDetach {
        /// Le contexte.
        context: u32,
        /// La ressource.
        resource: u32,
    },
    /// Crée un blob de mémoire de l'hôte.
    CreateBlob {
        /// Le contexte qui le tient.
        context: u32,
        /// Numéro de la ressource, non nul, choisi par le pilote.
        resource: u32,
        /// Sorte de mémoire : [`BLOB_MEM_HOST3D`] seulement.
        memory: u32,
        /// Drapeaux d'usage.
        flags: u32,
        /// Identifiant du blob chez le contexte (opaque ici).
        blob: u64,
        /// Taille en octets, des pages entières.
        size: u64,
    },
    /// Projette un blob dans la fenêtre de l'hôte.
    MapBlob {
        /// La ressource.
        resource: u32,
        /// Décalage dans la fenêtre, multiple d'une page.
        offset: u64,
    },
    /// Retire un blob de la fenêtre de l'hôte.
    UnmapBlob {
        /// La ressource.
        resource: u32,
    },
    /// Libère une ressource.
    Unref {
        /// La ressource.
        resource: u32,
    },
    /// Soumet des octets à un contexte ; ils partent dans un tampon à part.
    Submit {
        /// Le contexte.
        context: u32,
        /// Octets soumis : des mots entiers, de 4 à [`MAX_SUBMIT_BYTES`].
        bytes: u32,
    },
    /// Montre un blob sur une sortie.
    ScanoutBlob {
        /// La sortie.
        scanout: u32,
        /// La ressource.
        resource: u32,
        /// La zone montrée.
        rect: Rect,
        /// Largeur de l'image du blob.
        width: u32,
        /// Hauteur de l'image du blob.
        height: u32,
        /// Format des pixels.
        format: u32,
        /// Octets par ligne.
        stride: u32,
        /// Décalage de l'image dans le blob.
        offset: u32,
    },
}

/// Ce qu'une commande attend en réponse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    /// Rien que l'en-tête.
    NoData,
    /// Identifiant et taille d'un capset.
    CapsetInfo,
    /// Les octets d'un capset, au plus `bytes`.
    Capset {
        /// Octets demandés.
        bytes: u32,
    },
    /// Attributs d'une projection.
    MapInfo,
}

impl Expect {
    /// Octets de la place à donner à la réponse.
    #[must_use]
    pub const fn bytes(self) -> usize {
        match self {
            Self::NoData => HEADER_BYTES,
            Self::CapsetInfo => 40,
            Self::Capset { bytes } => HEADER_BYTES.saturating_add(bytes as usize),
            Self::MapInfo => 32,
        }
    }

    const fn kind(self) -> u32 {
        match self {
            Self::NoData => kind::OK_NODATA,
            Self::CapsetInfo => kind::OK_CAPSET_INFO,
            Self::Capset { .. } => kind::OK_CAPSET,
            Self::MapInfo => kind::OK_MAP_INFO,
        }
    }
}

/// Identifiant et taille d'un capset, tels que le périphérique les dit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapsetInfo {
    /// Identifiant.
    pub id: u32,
    /// Version la plus haute.
    pub max_version: u32,
    /// Taille en octets.
    pub max_size: u32,
}

/// Attributs de la projection d'un blob, tels que le périphérique les dit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapInfo(pub u32);

/// Comment l'hôte veut que la projection d'un blob soit mise en cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cache {
    /// L'hôte ne dit rien.
    Unsaid,
    /// Cache ordinaire.
    Cached,
    /// Sans cache.
    Uncached,
    /// Écriture combinée.
    WriteCombining,
    /// Une valeur que la norme ne connaît pas.
    Unknown,
}

impl MapInfo {
    /// Le mode de cache demandé.
    #[must_use]
    pub const fn cache(self) -> Cache {
        match self.0 & 0x0F {
            0 => Cache::Unsaid,
            1 => Cache::Cached,
            2 => Cache::Uncached,
            3 => Cache::WriteCombining,
            _ => Cache::Unknown,
        }
    }
}

/// Une réponse vérifiée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// Fait.
    NoData,
    /// Un capset existe à ce rang.
    CapsetInfo(CapsetInfo),
    /// Un capset : `bytes` octets suivent l'en-tête de la réponse.
    Capset {
        /// Octets du capset, de 1 à ce qui a été demandé.
        bytes: u32,
    },
    /// Un blob est projeté.
    MapInfo(MapInfo),
}

/// Écrit des mots petit-boutistes dans un tableau, sans jamais en sortir.
struct Writer<'a> {
    out: &'a mut [u8],
    at: usize,
}

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) {
        let end = self.at.saturating_add(bytes.len());
        if let Some(target) = self.out.get_mut(self.at..end) {
            target.copy_from_slice(bytes);
        }
        self.at = end;
    }

    fn u32(&mut self, value: u32) {
        self.put(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.put(&value.to_le_bytes());
    }

    fn skip(&mut self, bytes: usize) {
        self.at = self.at.saturating_add(bytes);
    }
}

impl Command {
    /// Type de la commande.
    #[must_use]
    pub const fn kind(&self) -> u32 {
        match self {
            Self::CapsetInfo { .. } => kind::GET_CAPSET_INFO,
            Self::Capset { .. } => kind::GET_CAPSET,
            Self::ContextCreate { .. } => kind::CTX_CREATE,
            Self::ContextDestroy { .. } => kind::CTX_DESTROY,
            Self::ContextAttach { .. } => kind::CTX_ATTACH_RESOURCE,
            Self::ContextDetach { .. } => kind::CTX_DETACH_RESOURCE,
            Self::CreateBlob { .. } => kind::RESOURCE_CREATE_BLOB,
            Self::MapBlob { .. } => kind::RESOURCE_MAP_BLOB,
            Self::UnmapBlob { .. } => kind::RESOURCE_UNMAP_BLOB,
            Self::Unref { .. } => kind::RESOURCE_UNREF,
            Self::Submit { .. } => kind::SUBMIT_3D,
            Self::ScanoutBlob { .. } => kind::SET_SCANOUT_BLOB,
        }
    }

    /// La réponse attendue.
    #[must_use]
    pub const fn expects(&self) -> Expect {
        match self {
            Self::CapsetInfo { .. } => Expect::CapsetInfo,
            Self::Capset { bytes, .. } => Expect::Capset { bytes: *bytes },
            Self::MapBlob { .. } => Expect::MapInfo,
            _ => Expect::NoData,
        }
    }

    /// Octets de la commande encodée (hors charge d'une soumission).
    #[must_use]
    pub const fn bytes(&self) -> usize {
        match self {
            Self::ContextDestroy { .. } => HEADER_BYTES,
            Self::CapsetInfo { .. }
            | Self::Capset { .. }
            | Self::ContextAttach { .. }
            | Self::ContextDetach { .. }
            | Self::UnmapBlob { .. }
            | Self::Unref { .. }
            | Self::Submit { .. } => 32,
            Self::MapBlob { .. } => 40,
            Self::CreateBlob { .. } => 56,
            Self::ContextCreate { .. } | Self::ScanoutBlob { .. } => MAX_COMMAND_BYTES,
        }
    }

    /// Le contexte que la commande désigne dans son en-tête.
    const fn context(&self) -> u32 {
        match self {
            Self::ContextCreate { context, .. }
            | Self::ContextDestroy { context }
            | Self::ContextAttach { context, .. }
            | Self::ContextDetach { context, .. }
            | Self::CreateBlob { context, .. }
            | Self::Submit { context, .. } => *context,
            _ => 0,
        }
    }

    /// La commande a-t-elle un sens ? Contexte et ressource non nuls,
    /// tailles dans leurs bornes.
    const fn sound(&self) -> bool {
        match *self {
            Self::CapsetInfo { .. } | Self::ScanoutBlob { .. } => true,
            Self::Capset { bytes, .. } => bytes != 0 && bytes <= MAX_CAPSET_BYTES,
            Self::ContextCreate { context, capset } => {
                context != 0 && capset != 0 && capset <= 0xFF
            }
            Self::ContextDestroy { context } => context != 0,
            Self::ContextAttach { context, resource }
            | Self::ContextDetach { context, resource } => context != 0 && resource != 0,
            Self::CreateBlob {
                context,
                resource,
                memory,
                size,
                ..
            } => {
                context != 0
                    && resource != 0
                    && memory == BLOB_MEM_HOST3D
                    && size != 0
                    && size.is_multiple_of(PAGE)
            }
            Self::MapBlob { resource, offset } => resource != 0 && offset.is_multiple_of(PAGE),
            Self::UnmapBlob { resource } | Self::Unref { resource } => resource != 0,
            Self::Submit { context, bytes } => {
                context != 0 && bytes != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)
            }
        }
    }

    /// Encode la commande dans `out`, avec une barrière `fence` si elle en
    /// porte une, sur la ligne de temps `ring` si elle en a une (une ligne
    /// de temps sans barrière n'est pas écrite) ; rend les octets écrits.
    /// `None` : `out` est trop court, ou la commande n'a pas de sens — rien
    /// n'est alors à envoyer.
    #[must_use]
    pub fn encode(&self, fence: Option<u64>, ring: Option<u8>, out: &mut [u8]) -> Option<usize> {
        if !self.sound() {
            return None;
        }
        let len = self.bytes();
        let out = out.get_mut(..len)?;
        out.fill(0);
        let timeline = match (fence, ring) {
            (Some(_), Some(ring)) => Some(ring),
            _ => None,
        };
        let mut flags = 0;
        if fence.is_some() {
            flags |= FLAG_FENCE;
        }
        if timeline.is_some() {
            flags |= FLAG_INFO_RING_IDX;
        }
        let mut w = Writer { out, at: 0 };
        w.u32(self.kind());
        w.u32(flags);
        w.u64(fence.unwrap_or(0));
        w.u32(self.context());
        w.put(&[timeline.unwrap_or(0), 0, 0, 0]);
        match *self {
            Self::ContextDestroy { .. } => {}
            Self::CapsetInfo { index } => w.u32(index),
            Self::Capset { id, version, .. } => {
                w.u32(id);
                w.u32(version);
            }
            Self::ContextCreate { capset, .. } => {
                // Pas de nom de mise au point : longueur nulle.
                w.u32(0);
                w.u32(capset);
            }
            Self::ContextAttach { resource, .. }
            | Self::ContextDetach { resource, .. }
            | Self::UnmapBlob { resource }
            | Self::Unref { resource } => w.u32(resource),
            Self::CreateBlob {
                resource,
                memory,
                flags,
                blob,
                size,
                ..
            } => {
                // Aucune page de l'invité : la mémoire est à l'hôte.
                for value in [resource, memory, flags, 0] {
                    w.u32(value);
                }
                w.u64(blob);
                w.u64(size);
            }
            Self::MapBlob { resource, offset } => {
                w.u32(resource);
                w.u32(0);
                w.u64(offset);
            }
            Self::Submit { bytes, .. } => w.u32(bytes),
            Self::ScanoutBlob {
                scanout,
                resource,
                rect,
                width,
                height,
                format,
                stride,
                offset,
            } => {
                for value in [rect.x, rect.y, rect.width, rect.height] {
                    w.u32(value);
                }
                for value in [scanout, resource, width, height, format, 0] {
                    w.u32(value);
                }
                // Un seul plan : les trois autres pas et décalages à zéro.
                w.u32(stride);
                w.skip(12);
                w.u32(offset);
            }
        }
        Some(len)
    }
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    let mut word = [0; 4];
    word.copy_from_slice(slice);
    Some(u32::from_le_bytes(word))
}

/// Décode la réponse `bytes` (les octets que le périphérique dit avoir
/// écrits) à une commande qui attend `expect`, envoyée avec la barrière
/// `fence`.
///
/// # Errors
///
/// [`Malformed`] : réponse trop courte, d'un type inconnu ou d'un autre
/// type que celui attendu, barrière perdue ou changée, capset vide.
pub fn decode(
    bytes: &[u8],
    expect: Expect,
    fence: Option<u64>,
) -> Result<Result<Reply, Refusal>, Malformed> {
    if bytes.len() < HEADER_BYTES {
        return Err(Malformed);
    }
    let found = word(bytes, 0).ok_or(Malformed)?;
    let flags = word(bytes, 4).ok_or(Malformed)?;
    let fence_low = word(bytes, 8).ok_or(Malformed)?;
    let fence_high = word(bytes, 12).ok_or(Malformed)?;
    let refusal = match found {
        0x1200 => Some(Refusal::Unspecified),
        0x1201 => Some(Refusal::OutOfMemory),
        0x1202 => Some(Refusal::Scanout),
        0x1203 => Some(Refusal::Resource),
        0x1204 => Some(Refusal::Context),
        0x1205 => Some(Refusal::Parameter),
        _ => None,
    };
    if let Some(refusal) = refusal {
        return Ok(Err(refusal));
    }
    if found != expect.kind() {
        return Err(Malformed);
    }
    // Une réponse de taille fixe est là en entier ; un capset, lui, est
    // aussi long que le périphérique l'a écrit.
    let whole = match expect {
        Expect::Capset { .. } => HEADER_BYTES,
        fixed => fixed.bytes(),
    };
    if bytes.len() < whole {
        return Err(Malformed);
    }
    // Une commande avec barrière revient avec la même barrière.
    let came = u64::from(fence_low) | (u64::from(fence_high) << 32);
    if let Some(fence) = fence
        && (flags & FLAG_FENCE == 0 || came != fence)
    {
        return Err(Malformed);
    }
    Ok(Ok(match expect {
        Expect::NoData => Reply::NoData,
        Expect::CapsetInfo => Reply::CapsetInfo(CapsetInfo {
            id: word(bytes, 24).ok_or(Malformed)?,
            max_version: word(bytes, 28).ok_or(Malformed)?,
            max_size: word(bytes, 32).ok_or(Malformed)?,
        }),
        Expect::MapInfo => Reply::MapInfo(MapInfo(word(bytes, 24).ok_or(Malformed)?)),
        Expect::Capset { bytes: wanted } => {
            // Ce que le périphérique a écrit après l'en-tête, au plus ce
            // qui a été demandé.
            let written = bytes.len().saturating_sub(HEADER_BYTES);
            let given = u32::try_from(written).unwrap_or(u32::MAX).min(wanted);
            if given == 0 {
                return Err(Malformed);
            }
            Reply::Capset { bytes: given }
        }
    }))
}
