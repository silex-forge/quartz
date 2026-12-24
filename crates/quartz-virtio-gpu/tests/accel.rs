//! virtio-gpu accéléré : commandes de capset, de contexte, de blob et de
//! soumission contre les en-têtes publiés, réponses hostiles, et leur
//! passage par la file de contrôle à côté des commandes 2D.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation
)]

use quartz_banc::norme::{constant, field, size};
use quartz_banc::virtio::{Device, Memory};
use quartz_essai::campaign;
use quartz_virtio::features::Features;
use quartz_virtio::{Layout, Queue};
use quartz_virtio_gpu::accel::{
    self, BLOB_FLAG_MAPPABLE, BLOB_MEM_HOST3D, CAPSET_VENUS, Cache, CapsetInfo, Command, Expect,
    FLAG_INFO_RING_IDX, MAX_CAPSET_BYTES, MAX_SUBMIT_BYTES, MapInfo, Reply, SHM_HOST_VISIBLE,
    decode, kind,
};
use quartz_virtio_gpu::command::{
    self, FLAG_FENCE, FORMAT_B8G8R8X8, HEADER_BYTES, Malformed, Rect, Refusal,
};
use quartz_virtio_gpu::control::{Control, Error, Finished, RESPONSE_OFFSET, SLOT_BYTES};

const AREA: u64 = 0x0080_0000;

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn encoded(command: &Command, fence: Option<u64>, ring: Option<u8>) -> Vec<u8> {
    let mut out = [0xEE_u8; 128];
    let len = command.encode(fence, ring, &mut out).unwrap();
    assert!(out[len..].iter().all(|byte| *byte == 0xEE));
    out[..len].to_vec()
}

const RECT: Rect = Rect {
    x: 0,
    y: 0,
    width: 640,
    height: 480,
};

/// Une commande de chaque sorte, valide.
fn every() -> Vec<Command> {
    vec![
        Command::CapsetInfo { index: 2 },
        Command::Capset {
            id: CAPSET_VENUS,
            version: 0,
            bytes: 160,
        },
        Command::ContextCreate {
            context: 7,
            capset: CAPSET_VENUS,
        },
        Command::ContextDestroy { context: 7 },
        Command::ContextAttach {
            context: 7,
            resource: 9,
        },
        Command::ContextDetach {
            context: 7,
            resource: 9,
        },
        Command::CreateBlob {
            context: 7,
            resource: 9,
            memory: BLOB_MEM_HOST3D,
            flags: BLOB_FLAG_MAPPABLE,
            blob: 0x1122_3344_5566_7788,
            size: 0x2_0000_1000,
        },
        Command::MapBlob {
            resource: 9,
            offset: 0x1_0000_0000,
        },
        Command::UnmapBlob { resource: 9 },
        Command::Unref { resource: 9 },
        Command::Submit {
            context: 7,
            bytes: 64,
        },
        Command::ScanoutBlob {
            scanout: 0,
            resource: 9,
            rect: RECT,
            width: 640,
            height: 480,
            format: FORMAT_B8G8R8X8,
            stride: 2560,
            offset: 0,
        },
    ]
}

// --- Norme ----------------------------------------------------------------

#[test]
fn constants_match_the_published_headers() {
    for (ours, name) in [
        (kind::GET_CAPSET_INFO, "VIRTIO_GPU_CMD_GET_CAPSET_INFO"),
        (kind::GET_CAPSET, "VIRTIO_GPU_CMD_GET_CAPSET"),
        (
            kind::RESOURCE_CREATE_BLOB,
            "VIRTIO_GPU_CMD_RESOURCE_CREATE_BLOB",
        ),
        (kind::SET_SCANOUT_BLOB, "VIRTIO_GPU_CMD_SET_SCANOUT_BLOB"),
        (kind::CTX_CREATE, "VIRTIO_GPU_CMD_CTX_CREATE"),
        (kind::CTX_DESTROY, "VIRTIO_GPU_CMD_CTX_DESTROY"),
        (
            kind::CTX_ATTACH_RESOURCE,
            "VIRTIO_GPU_CMD_CTX_ATTACH_RESOURCE",
        ),
        (
            kind::CTX_DETACH_RESOURCE,
            "VIRTIO_GPU_CMD_CTX_DETACH_RESOURCE",
        ),
        (kind::SUBMIT_3D, "VIRTIO_GPU_CMD_SUBMIT_3D"),
        (kind::RESOURCE_MAP_BLOB, "VIRTIO_GPU_CMD_RESOURCE_MAP_BLOB"),
        (
            kind::RESOURCE_UNMAP_BLOB,
            "VIRTIO_GPU_CMD_RESOURCE_UNMAP_BLOB",
        ),
        (kind::OK_CAPSET_INFO, "VIRTIO_GPU_RESP_OK_CAPSET_INFO"),
        (kind::OK_CAPSET, "VIRTIO_GPU_RESP_OK_CAPSET"),
        (kind::OK_MAP_INFO, "VIRTIO_GPU_RESP_OK_MAP_INFO"),
        (FLAG_INFO_RING_IDX, "VIRTIO_GPU_FLAG_INFO_RING_IDX"),
        (CAPSET_VENUS, "VIRTIO_GPU_CAPSET_VENUS"),
        (BLOB_MEM_HOST3D, "VIRTIO_GPU_BLOB_MEM_HOST3D"),
        (BLOB_FLAG_MAPPABLE, "VIRTIO_GPU_BLOB_FLAG_USE_MAPPABLE"),
        (
            u32::from(SHM_HOST_VISIBLE),
            "VIRTIO_GPU_SHM_ID_HOST_VISIBLE",
        ),
    ] {
        assert_eq!(u64::from(ours), constant(name), "{name}");
    }
    for (ours, name) in [
        (accel::FEATURE_VIRGL, "VIRTIO_GPU_F_VIRGL"),
        (accel::FEATURE_RESOURCE_BLOB, "VIRTIO_GPU_F_RESOURCE_BLOB"),
        (accel::FEATURE_CONTEXT_INIT, "VIRTIO_GPU_F_CONTEXT_INIT"),
    ] {
        assert_eq!(ours, 1 << constant(name), "{name}");
    }
    for (cache, name) in [
        (Cache::Unsaid, "VIRTIO_GPU_MAP_CACHE_NONE"),
        (Cache::Cached, "VIRTIO_GPU_MAP_CACHE_CACHED"),
        (Cache::Uncached, "VIRTIO_GPU_MAP_CACHE_UNCACHED"),
        (Cache::WriteCombining, "VIRTIO_GPU_MAP_CACHE_WC"),
    ] {
        // Les bits hors du masque de cache ne comptent pas.
        let raw = constant(name) as u32;
        assert_eq!(MapInfo(raw).cache(), cache, "{name}");
        assert_eq!(MapInfo(raw | 0xFFFF_FFF0).cache(), cache, "{name}");
    }
    assert_eq!(constant("VIRTIO_GPU_MAP_CACHE_MASK"), 0x0F);
    // Une valeur de cache que la norme ne connaît pas n'est pas devinée.
    assert_eq!(MapInfo(7).cache(), Cache::Unknown);
}

#[test]
fn acceleration_needs_its_three_features_together() {
    let all = accel::FEATURE_VIRGL | accel::FEATURE_RESOURCE_BLOB | accel::FEATURE_CONTEXT_INIT;
    assert!(accel::offered(Features::from_bits(all)));
    assert!(accel::offered(Features::from_bits(all | 1 << 1 | 1 << 32)));
    for missing in [
        accel::FEATURE_VIRGL,
        accel::FEATURE_RESOURCE_BLOB,
        accel::FEATURE_CONTEXT_INIT,
    ] {
        assert!(!accel::offered(Features::from_bits(all & !missing)));
    }
    assert!(!accel::offered(Features::from_bits(0)));
    // Ce que le pilote demande : l'EDID du 2D et les trois de l'accélération.
    assert_eq!(accel::WANTED.bits(), all | quartz_virtio_gpu::FEATURE_EDID);
}

#[test]
fn commands_are_laid_out_as_the_headers_say() {
    let check = |command: Command, structure: &str, fields: &[(&str, u64)]| {
        let bytes = encoded(&command, None, None);
        assert_eq!(bytes.len(), size(structure), "{structure}");
        assert_eq!(bytes.len(), command.bytes(), "{structure}");
        assert_eq!(u32_at(&bytes, 0), command.kind(), "{structure}");
        let mut covered = vec![false; bytes.len()];
        covered[..4].fill(true);
        for (name, value) in fields {
            let (at, width) = field(&format!("{structure}.{name}"));
            let seen = bytes[at..at + width]
                .iter()
                .rev()
                .fold(0u64, |v, byte| v << 8 | u64::from(*byte));
            assert_eq!(seen, *value, "{structure}.{name}");
            covered[at..at + width].fill(true);
        }
        // Tout ce qui n'est pas un champ nommé ici est à zéro.
        for (at, byte) in bytes.iter().enumerate() {
            assert!(
                covered[at] || *byte == 0,
                "{structure} : octet {at} non nul"
            );
        }
    };
    check(
        Command::CapsetInfo { index: 2 },
        "virtio_gpu_get_capset_info",
        &[("capset_index", 2)],
    );
    check(
        Command::Capset {
            id: 4,
            version: 3,
            bytes: 160,
        },
        "virtio_gpu_get_capset",
        &[("capset_id", 4), ("capset_version", 3)],
    );
    check(
        Command::ContextCreate {
            context: 7,
            capset: 4,
        },
        "virtio_gpu_ctx_create",
        &[("hdr.ctx_id", 7), ("context_init", 4), ("nlen", 0)],
    );
    check(
        Command::ContextDestroy { context: 7 },
        "virtio_gpu_ctrl_hdr",
        &[("ctx_id", 7)],
    );
    check(
        Command::ContextAttach {
            context: 7,
            resource: 9,
        },
        "virtio_gpu_ctx_resource",
        &[("hdr.ctx_id", 7), ("resource_id", 9)],
    );
    check(
        Command::ContextDetach {
            context: 7,
            resource: 9,
        },
        "virtio_gpu_ctx_resource",
        &[("hdr.ctx_id", 7), ("resource_id", 9)],
    );
    check(
        Command::CreateBlob {
            context: 7,
            resource: 9,
            memory: 2,
            flags: 1,
            blob: 0x1122_3344_5566_7788,
            size: 0x2_0000_1000,
        },
        "virtio_gpu_resource_create_blob",
        &[
            ("hdr.ctx_id", 7),
            ("resource_id", 9),
            ("blob_mem", 2),
            ("blob_flags", 1),
            ("nr_entries", 0),
            ("blob_id", 0x1122_3344_5566_7788),
            ("size", 0x2_0000_1000),
        ],
    );
    check(
        Command::MapBlob {
            resource: 9,
            offset: 0x1_0000_0000,
        },
        "virtio_gpu_resource_map_blob",
        &[("resource_id", 9), ("offset", 0x1_0000_0000)],
    );
    check(
        Command::UnmapBlob { resource: 9 },
        "virtio_gpu_resource_unmap_blob",
        &[("resource_id", 9)],
    );
    check(
        Command::Unref { resource: 9 },
        "virtio_gpu_resource_unref",
        &[("resource_id", 9)],
    );
    check(
        Command::Submit {
            context: 7,
            bytes: 64,
        },
        "virtio_gpu_cmd_submit",
        &[("hdr.ctx_id", 7), ("size", 64)],
    );
    check(
        Command::ScanoutBlob {
            scanout: 1,
            resource: 9,
            rect: Rect {
                x: 1,
                y: 2,
                width: 3,
                height: 4,
            },
            width: 640,
            height: 480,
            format: 2,
            stride: 2560,
            offset: 4096,
        },
        "virtio_gpu_set_scanout_blob",
        &[
            ("r.x", 1),
            ("r.y", 2),
            ("r.width", 3),
            ("r.height", 4),
            ("scanout_id", 1),
            ("resource_id", 9),
            ("width", 640),
            ("height", 480),
            ("format", 2),
            // Le premier des quatre plans seulement.
            ("strides", 2560),
            ("offsets", 4096),
        ],
    );
    assert_eq!(kind::RESOURCE_UNREF, command::kind::RESOURCE_UNREF);
}

#[test]
fn fence_and_ring_are_carried_in_the_header() {
    let (flags, fence, ring) = (
        field("virtio_gpu_ctrl_hdr.flags").0,
        field("virtio_gpu_ctrl_hdr.fence_id").0,
        field("virtio_gpu_ctrl_hdr.ring_idx").0,
    );
    let submit = Command::Submit {
        context: 7,
        bytes: 8,
    };
    let bytes = encoded(&submit, Some(0xAABB_CCDD_0011_2233), Some(5));
    assert_eq!(u32_at(&bytes, flags), FLAG_FENCE | FLAG_INFO_RING_IDX);
    assert_eq!(
        u64::from_le_bytes(bytes[fence..fence + 8].try_into().unwrap()),
        0xAABB_CCDD_0011_2233
    );
    assert_eq!(bytes[ring], 5);
    assert_eq!(bytes[ring + 1..ring + 4], [0, 0, 0]);
    let bytes = encoded(&submit, Some(1), None);
    assert_eq!((u32_at(&bytes, flags), bytes[ring]), (FLAG_FENCE, 0));
    // Un anneau sans barrière n'a pas de sens pour le périphérique : il
    // n'est pas écrit.
    let bytes = encoded(&submit, None, Some(5));
    assert_eq!((u32_at(&bytes, flags), bytes[ring]), (0, 0));
}

#[test]
fn commands_that_make_no_sense_are_not_encoded() {
    let mut out = [0u8; 128];
    for command in [
        // Le contexte 0 est celui du périphérique lui-même.
        Command::ContextCreate {
            context: 0,
            capset: 4,
        },
        Command::ContextDestroy { context: 0 },
        Command::ContextAttach {
            context: 0,
            resource: 9,
        },
        Command::Submit {
            context: 0,
            bytes: 8,
        },
        // Le capset tient dans l'octet bas de `context_init`.
        Command::ContextCreate {
            context: 7,
            capset: 0x100,
        },
        Command::ContextCreate {
            context: 7,
            capset: 0,
        },
        // Ressource 0 : aucune.
        Command::ContextAttach {
            context: 7,
            resource: 0,
        },
        Command::MapBlob {
            resource: 0,
            offset: 0,
        },
        Command::UnmapBlob { resource: 0 },
        Command::Unref { resource: 0 },
        Command::CreateBlob {
            context: 7,
            resource: 0,
            memory: 2,
            flags: 1,
            blob: 1,
            size: 4096,
        },
        // Blob vide, ou qui n'est pas fait de pages entières.
        Command::CreateBlob {
            context: 7,
            resource: 9,
            memory: 2,
            flags: 1,
            blob: 1,
            size: 0,
        },
        Command::CreateBlob {
            context: 7,
            resource: 9,
            memory: 2,
            flags: 1,
            blob: 1,
            size: 4097,
        },
        // Seule la mémoire de l'hôte : un blob de l'invité demanderait une
        // liste de pages, que ce pilote ne donne pas.
        Command::CreateBlob {
            context: 7,
            resource: 9,
            memory: 1,
            flags: 1,
            blob: 1,
            size: 4096,
        },
        // Un décalage de projection hors des pages.
        Command::MapBlob {
            resource: 9,
            offset: 0x800,
        },
        // Soumission vide, trop grande, ou qui n'est pas faite de mots.
        Command::Submit {
            context: 7,
            bytes: 0,
        },
        Command::Submit {
            context: 7,
            bytes: MAX_SUBMIT_BYTES + 4,
        },
        Command::Submit {
            context: 7,
            bytes: 6,
        },
        // Capset vide ou plus grand que la place de sa réponse.
        Command::Capset {
            id: 4,
            version: 0,
            bytes: 0,
        },
        Command::Capset {
            id: 4,
            version: 0,
            bytes: MAX_CAPSET_BYTES + 1,
        },
    ] {
        assert_eq!(command.encode(None, None, &mut out), None, "{command:?}");
    }
    // Les bornes mêmes sont admises.
    for command in [
        Command::Submit {
            context: 7,
            bytes: MAX_SUBMIT_BYTES,
        },
        Command::Capset {
            id: 4,
            version: 0,
            bytes: MAX_CAPSET_BYTES,
        },
        Command::ContextCreate {
            context: 7,
            capset: 0xFF,
        },
    ] {
        assert!(
            command.encode(None, None, &mut out).is_some(),
            "{command:?}"
        );
    }
    // Un tampon trop court d'un octet : rien.
    for command in every() {
        let mut short = vec![0u8; command.bytes() - 1];
        assert_eq!(command.encode(None, None, &mut short), None, "{command:?}");
    }
}

#[test]
fn the_configuration_counts_the_capsets_within_a_bound() {
    use quartz_virtio_gpu::display::{Config, MAX_CAPSETS};
    assert_eq!(field("virtio_gpu_config.num_capsets"), (12, 4));
    let capsets = |count: u32| {
        let mut bytes = [0u8; 16];
        bytes[8] = 1;
        bytes[12..16].copy_from_slice(&count.to_le_bytes());
        Config::parse(&bytes).unwrap().capsets()
    };
    assert_eq!(capsets(0), 0);
    assert_eq!(capsets(3), 3);
    assert_eq!(capsets(MAX_CAPSETS), MAX_CAPSETS);
    // Une carte qui en annonce davantage n'en fait pas demander davantage.
    assert_eq!(capsets(MAX_CAPSETS + 1), MAX_CAPSETS);
    assert_eq!(capsets(u32::MAX), MAX_CAPSETS);
}

// --- Réponses ---------------------------------------------------------------

fn header(kind: u32, fence: Option<u64>) -> Vec<u8> {
    let mut bytes = vec![0; HEADER_BYTES];
    bytes[..4].copy_from_slice(&kind.to_le_bytes());
    if let Some(fence) = fence {
        bytes[4..8].copy_from_slice(&FLAG_FENCE.to_le_bytes());
        bytes[8..16].copy_from_slice(&fence.to_le_bytes());
    }
    bytes
}

fn capset_info(id: u32, version: u32, max: u32) -> Vec<u8> {
    let mut bytes = header(kind::OK_CAPSET_INFO, None);
    for value in [id, version, max, 0] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    assert_eq!(bytes.len(), size("virtio_gpu_resp_capset_info"));
    bytes
}

fn map_info(raw: u32) -> Vec<u8> {
    let mut bytes = header(kind::OK_MAP_INFO, None);
    bytes.extend_from_slice(&raw.to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    assert_eq!(bytes.len(), size("virtio_gpu_resp_map_info"));
    bytes
}

#[test]
fn each_answer_is_read_as_the_headers_lay_it_out() {
    assert_eq!(field("virtio_gpu_resp_capset_info.capset_id"), (24, 4));
    assert_eq!(
        field("virtio_gpu_resp_capset_info.capset_max_version"),
        (28, 4)
    );
    assert_eq!(
        field("virtio_gpu_resp_capset_info.capset_max_size"),
        (32, 4)
    );
    assert_eq!(field("virtio_gpu_resp_map_info.map_info"), (24, 4));
    assert_eq!(
        decode(&capset_info(4, 1, 160), Expect::CapsetInfo, None),
        Ok(Ok(Reply::CapsetInfo(CapsetInfo {
            id: 4,
            max_version: 1,
            max_size: 160
        })))
    );
    assert_eq!(
        decode(&map_info(3), Expect::MapInfo, None),
        Ok(Ok(Reply::MapInfo(MapInfo(3))))
    );
    assert_eq!(
        decode(&header(kind::OK_NODATA, None), Expect::NoData, None),
        Ok(Ok(Reply::NoData))
    );
    // Le capset : les octets après l'en-tête, autant que le périphérique
    // dit en avoir écrit, au plus ce qui a été demandé.
    let mut capset = header(kind::OK_CAPSET, None);
    capset.extend(0..160_u8);
    assert_eq!(
        decode(&capset, Expect::Capset { bytes: 160 }, None),
        Ok(Ok(Reply::Capset { bytes: 160 }))
    );
    assert_eq!(
        decode(
            &capset[..HEADER_BYTES + 100],
            Expect::Capset { bytes: 160 },
            None
        ),
        Ok(Ok(Reply::Capset { bytes: 100 }))
    );
    assert_eq!(
        decode(&capset, Expect::Capset { bytes: 64 }, None),
        Ok(Ok(Reply::Capset { bytes: 64 }))
    );
    // Un capset sans un octet n'est pas un capset.
    assert_eq!(
        decode(&capset[..HEADER_BYTES], Expect::Capset { bytes: 160 }, None),
        Err(Malformed)
    );
    assert_eq!(Expect::Capset { bytes: 160 }.bytes(), HEADER_BYTES + 160);
    assert_eq!(Expect::CapsetInfo.bytes(), 40);
    assert_eq!(Expect::MapInfo.bytes(), 32);
    assert_eq!(Expect::NoData.bytes(), HEADER_BYTES);
}

#[test]
fn answers_are_checked_against_what_was_asked() {
    let expects = [
        (Expect::NoData, header(kind::OK_NODATA, None)),
        (Expect::CapsetInfo, capset_info(4, 0, 160)),
        (Expect::MapInfo, map_info(1)),
        (Expect::Capset { bytes: 8 }, {
            let mut bytes = header(kind::OK_CAPSET, None);
            bytes.extend([1; 8]);
            bytes
        }),
    ];
    for (expect, answer) in &expects {
        assert!(
            matches!(decode(answer, *expect, None), Ok(Ok(_))),
            "{expect:?}"
        );
        // La réponse d'une autre sorte de commande est un mensonge.
        for (other, _) in &expects {
            if other != expect {
                assert_eq!(
                    decode(answer, *other, None),
                    Err(Malformed),
                    "{expect:?}/{other:?}"
                );
            }
        }
        // Trop courte d'un octet, à chaque longueur.
        let needed = match expect {
            Expect::Capset { .. } => HEADER_BYTES + 1,
            other => other.bytes(),
        };
        for len in 0..needed {
            assert_eq!(
                decode(&answer[..len], *expect, None),
                Err(Malformed),
                "{expect:?} {len}"
            );
        }
        // Une réponse du 2D n'est pas une réponse d'ici.
        for foreign in [
            command::kind::OK_DISPLAY_INFO,
            command::kind::OK_EDID,
            0,
            0x1105,
        ] {
            let mut lie = answer.clone();
            lie[..4].copy_from_slice(&foreign.to_le_bytes());
            assert_eq!(
                decode(&lie, *expect, None),
                Err(Malformed),
                "{expect:?} {foreign:#x}"
            );
        }
        // Un refus du périphérique est rendu tel quel.
        for (code, refusal) in [
            (0x1200, Refusal::Unspecified),
            (0x1201, Refusal::OutOfMemory),
            (0x1202, Refusal::Scanout),
            (0x1203, Refusal::Resource),
            (0x1204, Refusal::Context),
            (0x1205, Refusal::Parameter),
        ] {
            assert_eq!(decode(&header(code, None), *expect, None), Ok(Err(refusal)));
        }
    }
}

#[test]
fn a_fence_must_come_back_unchanged() {
    let good = header(kind::OK_NODATA, Some(77));
    assert_eq!(
        decode(&good, Expect::NoData, Some(77)),
        Ok(Ok(Reply::NoData))
    );
    assert_eq!(decode(&good, Expect::NoData, Some(78)), Err(Malformed));
    // Le bon numéro sans le drapeau : la barrière n'est pas revenue.
    let mut unflagged = good.clone();
    unflagged[4..8].fill(0);
    assert_eq!(decode(&unflagged, Expect::NoData, Some(77)), Err(Malformed));
    // Une commande sans barrière ne regarde pas ces champs.
    assert_eq!(decode(&good, Expect::NoData, None), Ok(Ok(Reply::NoData)));
    assert_eq!(
        decode(&header(kind::OK_NODATA, None), Expect::NoData, Some(77)),
        Err(Malformed)
    );
}

#[test]
fn hostile_answers_never_give_more_than_was_written() {
    campaign("virtio-gpu-accel-reponses", |rng| {
        let wanted = 1 + rng.below(u64::from(MAX_CAPSET_BYTES)) as u32;
        let expect = match rng.below(4) {
            0 => Expect::NoData,
            1 => Expect::CapsetInfo,
            2 => Expect::MapInfo,
            _ => Expect::Capset { bytes: wanted },
        };
        let len = rng.below(1100) as usize;
        let mut bytes: Vec<u8> = (0..len).map(|_| rng.next_u32() as u8).collect();
        if rng.below(2) == 0 && len >= 4 {
            let kinds = [
                kind::OK_NODATA,
                kind::OK_CAPSET_INFO,
                kind::OK_CAPSET,
                kind::OK_MAP_INFO,
            ];
            bytes[..4].copy_from_slice(&kinds[rng.below(4) as usize].to_le_bytes());
        }
        if let Ok(Ok(Reply::Capset { bytes: given })) = decode(&bytes, expect, None) {
            assert!(given >= 1 && given <= wanted);
            assert!(HEADER_BYTES + given as usize <= len);
        }
    });
}

// --- File de contrôle -----------------------------------------------------------

struct Ctl {
    control: Control<16>,
    ring: Memory,
    area: Memory,
    device: Device,
}

impl Ctl {
    fn new() -> Self {
        let layout = Layout::new(16).unwrap();
        let mut ring = Memory::new(&layout);
        let mut queue = Queue::<16>::new(16, false).unwrap();
        queue.initialize(&mut ring).unwrap();
        let control = Control::new(queue, AREA);
        let area = Memory {
            bytes: vec![0xEE; control.area_bytes() as usize],
            failing: false,
            stores: 0,
        };
        Self {
            control,
            ring,
            area,
            device: Device::new(&layout),
        }
    }

    fn submit(&mut self, command: &Command, fence: Option<u64>) -> Result<bool, Error> {
        let payload = match command {
            Command::Submit { bytes, .. } => Some((0x9000, *bytes)),
            _ => None,
        };
        self.control.submit_accel(
            &mut self.ring,
            &mut self.area,
            command,
            fence,
            None,
            payload,
        )
    }

    /// Le périphérique prend la chaîne suivante, écrit `response` à la place
    /// de la réponse et la rend en annonçant `written` octets ; rend les
    /// tampons de la chaîne.
    fn answer(&mut self, response: &[u8], written: u32) -> Vec<(u64, u32, bool)> {
        let request = self.device.take(&self.ring).unwrap();
        let last = *request.buffers.last().unwrap();
        assert!(last.writable);
        let at = (last.address - AREA) as u32;
        assert_eq!(at % SLOT_BYTES, RESPONSE_OFFSET);
        self.area.put(at, response);
        self.device.complete(&mut self.ring, request.head, written);
        request
            .buffers
            .iter()
            .map(|b| (b.address, b.len, b.writable))
            .collect()
    }

    fn finish(&mut self, capset: &mut [u8]) -> Result<Option<Finished>, Error> {
        self.control
            .complete_any(&mut self.ring, &self.area, capset)
    }
}

#[test]
fn an_accelerated_command_goes_out_and_its_answer_comes_back() {
    let mut ctl = Ctl::new();
    let command = Command::CapsetInfo { index: 0 };
    assert!(ctl.submit(&command, None).unwrap());
    assert_eq!(ctl.control.in_flight(), 1);
    let reply = capset_info(4, 0, 160);
    let buffers = ctl.answer(&reply, reply.len() as u32);
    // Deux tampons : la commande, lue, puis la place de la réponse.
    assert_eq!(buffers.len(), 2);
    assert_eq!((buffers[0].1, buffers[0].2), (32, false));
    assert_eq!((buffers[1].1, buffers[1].2), (40, true));
    let start = (buffers[0].0 - AREA) as usize;
    assert_eq!(
        ctl.area.bytes[start..start + 32],
        encoded(&command, None, None)[..]
    );
    let done = ctl.finish(&mut []).unwrap().unwrap();
    assert_eq!(
        done,
        Finished::Accel {
            kind: kind::GET_CAPSET_INFO,
            outcome: Ok(Reply::CapsetInfo(CapsetInfo {
                id: 4,
                max_version: 0,
                max_size: 160
            }))
        }
    );
    assert_eq!(ctl.control.in_flight(), 0);
    assert_eq!(ctl.finish(&mut []), Ok(None));
}

#[test]
fn the_capset_is_copied_out_no_further_than_asked_written_or_roomy() {
    let ask = |wanted: u32, sent: usize, written: u32, room: usize| {
        let mut ctl = Ctl::new();
        let command = Command::Capset {
            id: CAPSET_VENUS,
            version: 0,
            bytes: wanted,
        };
        assert!(ctl.submit(&command, None).unwrap());
        let mut reply = header(kind::OK_CAPSET, None);
        reply.extend((0..sent).map(|i| 1 + (i % 250) as u8));
        let buffers = ctl.answer(&reply, written);
        assert_eq!(buffers[1].1 as usize, HEADER_BYTES + wanted as usize);
        let mut capset = vec![0xAA; room];
        let done = ctl.finish(&mut capset);
        (done, capset)
    };
    // Tout ce qui a été demandé et écrit.
    let (done, capset) = ask(160, 160, 184, 200);
    assert_eq!(
        done,
        Ok(Some(Finished::Accel {
            kind: kind::GET_CAPSET,
            outcome: Ok(Reply::Capset { bytes: 160 })
        }))
    );
    assert!((0..160).all(|i| capset[i] == 1 + (i % 250) as u8));
    assert!(capset[160..].iter().all(|byte| *byte == 0xAA));
    // Le périphérique dit en avoir écrit moins : rien au-delà n'est rendu,
    // même s'il a griffonné plus loin.
    let (done, capset) = ask(160, 160, 24 + 10, 200);
    assert!(matches!(
        done,
        Ok(Some(Finished::Accel {
            outcome: Ok(Reply::Capset { bytes: 10 }),
            ..
        }))
    ));
    assert!(capset[10..].iter().all(|byte| *byte == 0xAA));
    // Il dit en avoir écrit plus que la place donnée : c'est la file qui
    // le refuse (il ment sur ses écritures).
    let (done, _) = ask(160, 160, 24 + 161, 200);
    assert!(matches!(done, Err(Error::Queue(_))));
    // L'appelant n'a pas la place : rien n'est tronqué en silence.
    let (done, capset) = ask(160, 160, 184, 159);
    assert_eq!(done, Err(Error::Payload));
    assert!(capset.iter().all(|byte| *byte == 0xAA));
}

#[test]
fn a_submission_sends_its_bytes_between_command_and_answer() {
    let mut ctl = Ctl::new();
    let command = Command::Submit {
        context: 7,
        bytes: 64,
    };
    assert!(ctl.submit(&command, Some(5)).unwrap());
    let reply = header(kind::OK_NODATA, Some(5));
    let buffers = ctl.answer(&reply, reply.len() as u32);
    assert_eq!(buffers.len(), 3);
    assert_eq!((buffers[0].1, buffers[0].2), (32, false));
    assert_eq!(buffers[1], (0x9000, 64, false));
    assert_eq!((buffers[2].1, buffers[2].2), (24, true));
    assert_eq!(
        ctl.finish(&mut []),
        Ok(Some(Finished::Accel {
            kind: kind::SUBMIT_3D,
            outcome: Ok(Reply::NoData)
        }))
    );
    // La charge doit être là, et de la taille dite ; nulle autre commande
    // n'en prend.
    let mut ctl = Ctl::new();
    for payload in [
        None,
        Some((0x9000, 60)),
        Some((0x9000, 68)),
        Some((0x9000, 0)),
    ] {
        assert_eq!(
            ctl.control
                .submit_accel(&mut ctl.ring, &mut ctl.area, &command, None, None, payload),
            Err(Error::Payload)
        );
    }
    assert_eq!(
        ctl.control.submit_accel(
            &mut ctl.ring,
            &mut ctl.area,
            &Command::UnmapBlob { resource: 9 },
            None,
            None,
            Some((0x9000, 64))
        ),
        Err(Error::Payload)
    );
    // Une commande qui n'a pas de sens n'est pas envoyée, et ne casse rien.
    assert_eq!(
        ctl.submit(
            &Command::Submit {
                context: 0,
                bytes: 64
            },
            None
        ),
        Err(Error::Payload)
    );
    assert_eq!(ctl.control.in_flight(), 0);
    assert!(!ctl.control.is_broken());
    assert!(ctl.device.take(&ctl.ring).is_none());
}

#[test]
fn a_fence_lost_on_the_way_back_breaks_the_queue() {
    let mut ctl = Ctl::new();
    let command = Command::Submit {
        context: 7,
        bytes: 64,
    };
    assert!(ctl.submit(&command, Some(5)).unwrap());
    let reply = header(kind::OK_NODATA, None);
    ctl.answer(&reply, reply.len() as u32);
    assert_eq!(ctl.finish(&mut []), Err(Error::Device));
    assert!(ctl.control.is_broken());
}

#[test]
fn the_ring_index_goes_out_with_the_fence() {
    let mut ctl = Ctl::new();
    let command = Command::Submit {
        context: 7,
        bytes: 8,
    };
    ctl.control
        .submit_accel(
            &mut ctl.ring,
            &mut ctl.area,
            &command,
            Some(9),
            Some(3),
            Some((0x9000, 8)),
        )
        .unwrap();
    let reply = header(kind::OK_NODATA, Some(9));
    let buffers = ctl.answer(&reply, reply.len() as u32);
    let start = (buffers[0].0 - AREA) as usize;
    assert_eq!(
        ctl.area.bytes[start..start + 32],
        encoded(&command, Some(9), Some(3))[..]
    );
}

#[test]
fn flat_and_accelerated_commands_share_the_queue_and_come_back_apart() {
    let mut ctl = Ctl::new();
    let flat = command::Command::Unref { id: 3 };
    assert!(
        ctl.control
            .submit(&mut ctl.ring, &mut ctl.area, &flat, None, None)
            .unwrap()
    );
    assert!(
        ctl.submit(
            &Command::MapBlob {
                resource: 9,
                offset: 0
            },
            None
        )
        .unwrap()
    );
    assert_eq!(ctl.control.in_flight(), 2);
    let ok = header(kind::OK_NODATA, None);
    ctl.answer(&ok, ok.len() as u32);
    let info = map_info(1);
    ctl.answer(&info, info.len() as u32);
    assert_eq!(
        ctl.finish(&mut []),
        Ok(Some(Finished::Flat(quartz_virtio_gpu::control::Done {
            kind: command::kind::RESOURCE_UNREF,
            outcome: Ok(command::Reply::NoData)
        })))
    );
    assert_eq!(
        ctl.finish(&mut []),
        Ok(Some(Finished::Accel {
            kind: kind::RESOURCE_MAP_BLOB,
            outcome: Ok(Reply::MapInfo(MapInfo(1)))
        }))
    );
}

#[test]
fn a_refusal_is_returned_and_a_lie_breaks_the_queue() {
    let mut ctl = Ctl::new();
    assert!(
        ctl.submit(
            &Command::MapBlob {
                resource: 9,
                offset: 0
            },
            None
        )
        .unwrap()
    );
    let refusal = header(0x1203, None);
    ctl.answer(&refusal, refusal.len() as u32);
    assert_eq!(
        ctl.finish(&mut []),
        Ok(Some(Finished::Accel {
            kind: kind::RESOURCE_MAP_BLOB,
            outcome: Err(Refusal::Resource)
        }))
    );
    assert!(!ctl.control.is_broken());
    // Une réponse d'une autre sorte : la file est cassée, pour tout.
    assert!(
        ctl.submit(
            &Command::MapBlob {
                resource: 9,
                offset: 0
            },
            None
        )
        .unwrap()
    );
    // (de la bonne longueur : trop longue, c'est la file qui la refuserait)
    let mut lie = map_info(1);
    lie[..4].copy_from_slice(&kind::OK_CAPSET_INFO.to_le_bytes());
    ctl.answer(&lie, lie.len() as u32);
    assert_eq!(ctl.finish(&mut []), Err(Error::Device));
    assert!(ctl.control.is_broken());
    assert_eq!(
        ctl.submit(&Command::UnmapBlob { resource: 9 }, None),
        Err(Error::Broken)
    );
    assert_eq!(ctl.finish(&mut []), Err(Error::Broken));
}

#[test]
fn the_old_way_of_completing_still_serves_the_flat_commands() {
    // `complete` (2D seul) ne sait pas rendre une réponse accélérée : elle
    // n'est ni perdue en silence ni prise pour une réponse 2D.
    let mut ctl = Ctl::new();
    assert!(
        ctl.submit(&Command::UnmapBlob { resource: 9 }, None)
            .unwrap()
    );
    let ok = header(kind::OK_NODATA, None);
    ctl.answer(&ok, ok.len() as u32);
    assert_eq!(
        ctl.control.complete(&mut ctl.ring, &ctl.area),
        Err(Error::Payload)
    );
    assert!(!ctl.control.is_broken());
    assert_eq!(ctl.control.in_flight(), 0);
}

#[test]
fn every_command_passes_through_the_queue() {
    for command in every() {
        let mut ctl = Ctl::new();
        assert!(ctl.submit(&command, None).unwrap(), "{command:?}");
        let request = ctl.device.take(&ctl.ring).unwrap();
        let first = request.buffers[0];
        assert_eq!(first.len as usize, command.bytes(), "{command:?}");
        let last = request.buffers.last().unwrap();
        assert_eq!(last.len as usize, command.expects().bytes(), "{command:?}");
        // Commande et réponse tiennent dans leur case, sans se toucher.
        assert!(command.bytes() <= RESPONSE_OFFSET as usize);
        assert!(RESPONSE_OFFSET as usize + command.expects().bytes() <= SLOT_BYTES as usize);
    }
}
