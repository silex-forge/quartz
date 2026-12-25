//! virtio-gpu 2D : commandes et réponses contre les en-têtes publiés,
//! files face à un périphérique simulé, honnête puis hostile, image de
//! balayage et zones abîmées.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::type_complexity
)]

use quartz_banc::norme::{constant, field, size};
use quartz_banc::virtio::{Device, Memory};
use quartz_essai::campaign;
use quartz_fb::RawRect;
use quartz_virtio::{Layout, Queue};
use quartz_virtio_gpu::accel;
use quartz_virtio_gpu::command::{
    self, Command, ENTRY_BYTES, Expect, FLAG_FENCE, FORMAT_B8G8R8A8, FORMAT_B8G8R8X8, HEADER_BYTES,
    MAX_RESPONSE_BYTES, Malformed, Rect, Refusal, Reply, decode, kind,
};
use quartz_virtio_gpu::control::{
    CURSOR_SLOT_BYTES, Control, Cursor, Error, RESPONSE_OFFSET, SLOT_BYTES,
};
use quartz_virtio_gpu::display::{CONFIG_BYTES, Config, DisplayInfo, EVENT_DISPLAY, Edid, Mode};
use quartz_virtio_gpu::scanout::{PAGE, Run, Runs, Scanout};
use quartz_virtio_gpu::{FEATURE_EDID, WANTED};

const AREA: u64 = 0x0080_0000;

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn encoded(command: &Command, fence: Option<u64>) -> Vec<u8> {
    let mut out = [0xEE_u8; command::MAX_COMMAND_BYTES];
    let len = command.encode(fence, &mut out).unwrap();
    out[..len].to_vec()
}

// --- Norme ----------------------------------------------------------------

#[test]
fn constants_match_the_published_headers() {
    for (ours, name) in [
        (kind::GET_DISPLAY_INFO, "VIRTIO_GPU_CMD_GET_DISPLAY_INFO"),
        (
            kind::RESOURCE_CREATE_2D,
            "VIRTIO_GPU_CMD_RESOURCE_CREATE_2D",
        ),
        (kind::RESOURCE_UNREF, "VIRTIO_GPU_CMD_RESOURCE_UNREF"),
        (kind::SET_SCANOUT, "VIRTIO_GPU_CMD_SET_SCANOUT"),
        (kind::RESOURCE_FLUSH, "VIRTIO_GPU_CMD_RESOURCE_FLUSH"),
        (
            kind::TRANSFER_TO_HOST_2D,
            "VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D",
        ),
        (
            kind::RESOURCE_ATTACH_BACKING,
            "VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING",
        ),
        (
            kind::RESOURCE_DETACH_BACKING,
            "VIRTIO_GPU_CMD_RESOURCE_DETACH_BACKING",
        ),
        (kind::GET_EDID, "VIRTIO_GPU_CMD_GET_EDID"),
        (kind::UPDATE_CURSOR, "VIRTIO_GPU_CMD_UPDATE_CURSOR"),
        (kind::MOVE_CURSOR, "VIRTIO_GPU_CMD_MOVE_CURSOR"),
        (kind::OK_NODATA, "VIRTIO_GPU_RESP_OK_NODATA"),
        (kind::OK_DISPLAY_INFO, "VIRTIO_GPU_RESP_OK_DISPLAY_INFO"),
        (kind::OK_EDID, "VIRTIO_GPU_RESP_OK_EDID"),
        (kind::ERR_UNSPEC, "VIRTIO_GPU_RESP_ERR_UNSPEC"),
        (
            kind::ERR_INVALID_PARAMETER,
            "VIRTIO_GPU_RESP_ERR_INVALID_PARAMETER",
        ),
        (FLAG_FENCE, "VIRTIO_GPU_FLAG_FENCE"),
        (FORMAT_B8G8R8X8, "VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM"),
        (FORMAT_B8G8R8A8, "VIRTIO_GPU_FORMAT_B8G8R8A8_UNORM"),
        (EVENT_DISPLAY, "VIRTIO_GPU_EVENT_DISPLAY"),
    ] {
        assert_eq!(u64::from(ours), constant(name), "{name}");
    }
    assert_eq!(FEATURE_EDID, 1 << constant("VIRTIO_GPU_F_EDID"));
    assert_eq!(WANTED.bits(), FEATURE_EDID);
    assert_eq!(HEADER_BYTES, size("virtio_gpu_ctrl_hdr"));
    assert_eq!(ENTRY_BYTES, size("virtio_gpu_mem_entry"));
    assert_eq!(MAX_RESPONSE_BYTES, size("virtio_gpu_resp_edid"));
    assert_eq!(
        Expect::DisplayInfo.bytes(),
        size("virtio_gpu_resp_display_info")
    );
    assert_eq!(Expect::NoData.bytes(), size("virtio_gpu_ctrl_hdr"));
    assert!(CONFIG_BYTES <= size("virtio_gpu_config"));
    assert_eq!(field("virtio_gpu_config.num_scanouts").0, 8);
    assert_eq!(
        u64::from(quartz_virtio_gpu::display::EVENTS_CLEAR),
        field("virtio_gpu_config.events_clear").0 as u64
    );
    const { assert!(RESPONSE_OFFSET as usize + MAX_RESPONSE_BYTES <= SLOT_BYTES as usize) };
    const { assert!(56 <= CURSOR_SLOT_BYTES) };
}

/// Chaque champ encodé est à la place que dit l'en-tête de Linux.
#[test]
fn commands_are_laid_out_as_the_headers_say() {
    let rect = Rect {
        x: 11,
        y: 22,
        width: 33,
        height: 44,
    };
    let check = |command: Command, structure: &str, fields: &[(&str, u64)]| {
        let bytes = encoded(&command, None);
        assert_eq!(bytes.len(), size(structure), "{structure}");
        assert_eq!(u64::from(u32_at(&bytes, 0)), u64::from(command.kind()));
        for (name, value) in fields {
            let (at, width) = field(&format!("{structure}.{name}"));
            let seen = match width {
                4 => u64::from(u32_at(&bytes, at)),
                8 => u64_at(&bytes, at),
                // Un tableau de plans : le premier seulement.
                16 => u64::from(u32_at(&bytes, at)),
                _ => panic!("{name} : largeur {width}"),
            };
            assert_eq!(seen, *value, "{structure}.{name}");
        }
    };
    check(
        Command::Create {
            id: 7,
            format: FORMAT_B8G8R8X8,
            width: 1360,
            height: 768,
        },
        "virtio_gpu_resource_create_2d",
        &[
            ("resource_id", 7),
            ("format", 2),
            ("width", 1360),
            ("height", 768),
        ],
    );
    check(
        Command::Unref { id: 9 },
        "virtio_gpu_resource_unref",
        &[("resource_id", 9)],
    );
    check(
        Command::Attach { id: 3, entries: 5 },
        "virtio_gpu_resource_attach_backing",
        &[("resource_id", 3), ("nr_entries", 5)],
    );
    check(
        Command::Detach { id: 4 },
        "virtio_gpu_resource_detach_backing",
        &[("resource_id", 4)],
    );
    check(
        Command::SetScanout {
            scanout: 1,
            id: 2,
            rect,
        },
        "virtio_gpu_set_scanout",
        &[
            ("r.x", 11),
            ("r.y", 22),
            ("r.width", 33),
            ("r.height", 44),
            ("scanout_id", 1),
            ("resource_id", 2),
        ],
    );
    check(
        Command::Transfer {
            id: 5,
            rect,
            offset: 0x1_0000_0004,
        },
        "virtio_gpu_transfer_to_host_2d",
        &[
            ("r.x", 11),
            ("r.height", 44),
            ("offset", 0x1_0000_0004),
            ("resource_id", 5),
        ],
    );
    check(
        Command::Flush { id: 6, rect },
        "virtio_gpu_resource_flush",
        &[("r.y", 22), ("r.width", 33), ("resource_id", 6)],
    );
    // Une commande de l'accélération, telle quelle dans un lot de l'écran.
    check(
        Command::Accel(accel::Command::ContextAttach {
            context: 2,
            resource: 0x101,
        }),
        "virtio_gpu_ctx_resource",
        &[("hdr.ctx_id", 2), ("resource_id", 0x101)],
    );
    // Avec sa barrière, si elle finit le lot.
    let destroy = accel::Command::ContextDestroy { context: 2 };
    let (mut out, mut alone) = ([0_u8; command::MAX_COMMAND_BYTES], [0_u8; 96]);
    let len = Command::Accel(destroy).encode(Some(9), &mut out);
    assert_eq!(len, destroy.encode(Some(9), None, &mut alone));
    assert_eq!(out, alone);
    assert_eq!(out[4], 1, "la barrière est dans l'en-tête");
    // Jamais une dont la réponse porte autre chose.
    let map = accel::Command::MapBlob {
        resource: 1,
        offset: 0,
    };
    assert_eq!(Command::Accel(map).encode(None, &mut out), None);
    check(
        Command::GetEdid { scanout: 3 },
        "virtio_gpu_cmd_get_edid",
        &[("scanout", 3)],
    );
    check(
        Command::UpdateCursor {
            scanout: 0,
            x: 100,
            y: 200,
            id: 8,
            hot_x: 1,
            hot_y: 2,
        },
        "virtio_gpu_update_cursor",
        &[
            ("pos.x", 100),
            ("pos.y", 200),
            ("resource_id", 8),
            ("hot_x", 1),
            ("hot_y", 2),
        ],
    );
    check(
        Command::MoveCursor {
            scanout: 2,
            x: 5,
            y: 6,
        },
        "virtio_gpu_update_cursor",
        &[
            ("pos.scanout_id", 2),
            ("pos.x", 5),
            ("pos.y", 6),
            ("resource_id", 0),
        ],
    );
    assert_eq!(encoded(&Command::GetDisplayInfo, None).len(), HEADER_BYTES);
}

#[test]
fn a_fence_is_carried_in_the_header() {
    let bytes = encoded(&Command::GetDisplayInfo, Some(0x1234_5678_9ABC));
    assert_eq!(u32_at(&bytes, 4), FLAG_FENCE);
    assert_eq!(u64_at(&bytes, 8), 0x1234_5678_9ABC);
    let plain = encoded(&Command::GetDisplayInfo, None);
    assert_eq!(&plain[4..24], &[0; 20]);
    // Une sortie trop courte n'est jamais dépassée.
    let mut short = [0_u8; 31];
    assert_eq!(Command::Unref { id: 1 }.encode(None, &mut short), None);
}

#[test]
fn an_entry_is_an_address_and_a_length() {
    let bytes = command::entry(0xDEAD_B000, 0x4000);
    assert_eq!(
        u64_at(&bytes, field("virtio_gpu_mem_entry.addr").0),
        0xDEAD_B000
    );
    assert_eq!(
        u32_at(&bytes, field("virtio_gpu_mem_entry.length").0),
        0x4000
    );
    assert_eq!(&bytes[12..], &[0; 4]);
}

// --- Réponses ----------------------------------------------------------------

fn header(kind: u32, fence: Option<u64>) -> Vec<u8> {
    let mut bytes = vec![0_u8; HEADER_BYTES];
    bytes[..4].copy_from_slice(&kind.to_le_bytes());
    if let Some(fence) = fence {
        bytes[4..8].copy_from_slice(&FLAG_FENCE.to_le_bytes());
        bytes[8..16].copy_from_slice(&fence.to_le_bytes());
    }
    bytes
}

fn display_info(modes: &[(u32, u32, u32)]) -> Vec<u8> {
    let mut bytes = header(kind::OK_DISPLAY_INFO, None);
    bytes.resize(Expect::DisplayInfo.bytes(), 0);
    for (index, (width, height, enabled)) in modes.iter().enumerate() {
        let at = HEADER_BYTES + 24 * index;
        bytes[at + 8..at + 12].copy_from_slice(&width.to_le_bytes());
        bytes[at + 12..at + 16].copy_from_slice(&height.to_le_bytes());
        bytes[at + 16..at + 20].copy_from_slice(&enabled.to_le_bytes());
    }
    bytes
}

#[test]
fn responses_are_checked_against_what_was_asked() {
    assert_eq!(
        decode(&header(kind::OK_NODATA, None), Expect::NoData, None),
        Ok(Ok(Reply::NoData))
    );
    // Un autre type de succès que celui attendu : mensonge.
    assert_eq!(
        decode(&header(kind::OK_NODATA, None), Expect::DisplayInfo, None),
        Err(Malformed)
    );
    assert_eq!(
        decode(&header(kind::OK_EDID, None), Expect::NoData, None),
        Err(Malformed)
    );
    // Trop court, type inconnu.
    assert_eq!(decode(&[0; 23], Expect::NoData, None), Err(Malformed));
    assert_eq!(
        decode(&header(0x1150, None), Expect::NoData, None),
        Err(Malformed)
    );
    // Les refus sont rendus, la file reste saine.
    for (code, refusal) in [
        (0x1200, Refusal::Unspecified),
        (0x1201, Refusal::OutOfMemory),
        (0x1202, Refusal::Scanout),
        (0x1203, Refusal::Resource),
        (0x1204, Refusal::Context),
        (0x1205, Refusal::Parameter),
    ] {
        assert_eq!(
            decode(&header(code, None), Expect::DisplayInfo, None),
            Ok(Err(refusal))
        );
    }
    // Une définition plus courte que promis.
    let mut info = display_info(&[(1360, 768, 1)]);
    info.truncate(200);
    assert_eq!(decode(&info, Expect::DisplayInfo, None), Err(Malformed));
}

#[test]
fn a_fence_must_come_back_unchanged() {
    assert_eq!(
        decode(&header(kind::OK_NODATA, Some(9)), Expect::NoData, Some(9)),
        Ok(Ok(Reply::NoData))
    );
    for lie in [None, Some(8)] {
        assert_eq!(
            decode(&header(kind::OK_NODATA, lie), Expect::NoData, Some(9)),
            Err(Malformed)
        );
    }
}

#[test]
fn display_info_keeps_only_enabled_possible_modes() {
    let bytes = display_info(&[
        (1360, 768, 1),
        (800, 600, 0),
        (0, 600, 1),
        (16_385, 10, 1),
        (2560, 1600, 1),
    ]);
    let Ok(Ok(Reply::DisplayInfo(info))) = decode(&bytes, Expect::DisplayInfo, None) else {
        panic!("définitions refusées");
    };
    assert_eq!(info.mode(0), Mode::new(1360, 768));
    assert_eq!(info.mode(1), None);
    assert_eq!(info.mode(2), None);
    assert_eq!(info.mode(3), None);
    assert_eq!(info.mode(4), Mode::new(2560, 1600));
    assert_eq!(info.mode(16), None);
    assert_eq!(info.mode(u32::MAX), None);
    assert_eq!(DisplayInfo::parse(&[]).mode(0), None);
}

#[test]
fn the_configuration_is_bounded() {
    let config = |events: u32, scanouts: u32| {
        let mut bytes = [0_u8; CONFIG_BYTES];
        bytes[..4].copy_from_slice(&events.to_le_bytes());
        bytes[8..12].copy_from_slice(&scanouts.to_le_bytes());
        Config::parse(&bytes)
    };
    let one = config(EVENT_DISPLAY, 1).unwrap();
    assert!(one.display_changed());
    assert_eq!(one.scanouts(), 1);
    assert_eq!(one.events(), EVENT_DISPLAY);
    assert!(!config(0, 16).unwrap().display_changed());
    assert!(config(0, 0).is_err());
    assert!(config(0, 17).is_err());
}

fn edid(maker: &[u8; 3], width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0_u8; 128];
    bytes[..8].copy_from_slice(&[0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0]);
    let code = |letter: u8| u16::from(letter - b'@');
    let id = (code(maker[0]) << 10) | (code(maker[1]) << 5) | code(maker[2]);
    bytes[8..10].copy_from_slice(&id.to_be_bytes());
    bytes[54] = 0x01; // horloge non nulle
    bytes[56] = (width & 0xFF) as u8;
    bytes[58] = ((width >> 8) as u8) << 4;
    bytes[59] = (height & 0xFF) as u8;
    bytes[61] = ((height >> 8) as u8) << 4;
    let sum = bytes.iter().fold(0_u8, |sum, byte| sum.wrapping_add(*byte));
    bytes[127] = 0_u8.wrapping_sub(sum);
    bytes
}

#[test]
fn an_edid_is_read_only_when_sound() {
    let good = edid(b"QSE", 1360, 768);
    let read = Edid::parse(&good).unwrap();
    assert_eq!(&read.maker(), b"QSE");
    assert_eq!(read.preferred(), Mode::new(1360, 768));
    for delta in [1_u8, 2, 255] {
        let mut bad_sum = good.clone();
        bad_sum[100] = bad_sum[100].wrapping_add(delta);
        assert_eq!(Edid::parse(&bad_sum), None);
    }
    let mut bad_magic = good.clone();
    bad_magic[0] = 1;
    assert_eq!(Edid::parse(&bad_magic), None);
    assert_eq!(Edid::parse(&good[..127]), None);
    // Réponse EDID : taille annoncée au-delà de la place = illisible, sans
    // faute du périphérique.
    let mut response = header(kind::OK_EDID, None);
    response.resize(MAX_RESPONSE_BYTES, 0);
    response[24..28].copy_from_slice(&5000_u32.to_le_bytes());
    assert_eq!(
        decode(&response, Expect::Edid, None),
        Ok(Ok(Reply::Edid(None)))
    );
    response[24..28].copy_from_slice(&128_u32.to_le_bytes());
    response[32..160].copy_from_slice(&good);
    assert_eq!(
        decode(&response, Expect::Edid, None),
        Ok(Ok(Reply::Edid(Some(read))))
    );
}

// --- File de contrôle ----------------------------------------------------------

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
        let entries = match command {
            Command::Attach { entries, .. } => Some((0x1000, entries * ENTRY_BYTES as u32)),
            _ => None,
        };
        self.control
            .submit(&mut self.ring, &mut self.area, command, fence, entries)
    }

    /// Le périphérique prend la chaîne suivante, écrit `response` à la place
    /// de la réponse et la rend en annonçant `written` octets.
    fn answer(&mut self, response: &[u8], written: u32) -> Vec<u8> {
        let request = self.device.take(&self.ring).unwrap();
        let last = *request.buffers.last().unwrap();
        assert!(last.writable);
        let at = (last.address - AREA) as u32;
        assert_eq!(at % SLOT_BYTES, RESPONSE_OFFSET);
        self.area.put(at, response);
        let first = request.buffers[0];
        let start = (first.address - AREA) as usize;
        let command = self.area.bytes[start..start + first.len as usize].to_vec();
        self.device.complete(&mut self.ring, request.head, written);
        command
    }
}

#[test]
fn a_command_goes_out_and_its_answer_comes_back() {
    let mut ctl = Ctl::new();
    assert_eq!(ctl.control.slots(), 5);
    assert!(ctl.submit(&Command::GetDisplayInfo, None).unwrap());
    assert_eq!(ctl.control.in_flight(), 1);
    assert!(ctl.control.needs_notification(&mut ctl.ring).unwrap());
    let reply = display_info(&[(1360, 768, 1)]);
    let command = ctl.answer(&reply, reply.len() as u32);
    assert_eq!(command, encoded(&Command::GetDisplayInfo, None));
    let done = ctl
        .control
        .complete(&mut ctl.ring, &ctl.area)
        .unwrap()
        .unwrap();
    assert_eq!(done.kind, kind::GET_DISPLAY_INFO);
    let Ok(Reply::DisplayInfo(info)) = done.outcome else {
        panic!("{done:?}");
    };
    assert_eq!(info.mode(0), Mode::new(1360, 768));
    assert_eq!(ctl.control.in_flight(), 0);
    assert_eq!(ctl.control.complete(&mut ctl.ring, &ctl.area), Ok(None));
}

#[test]
fn a_copy_in_a_batch_of_the_screen_sends_its_bytes_and_their_exact_count() {
    let mut ctl = Ctl::new();
    let submit = Command::Accel(accel::Command::Submit {
        context: 2,
        bytes: 88,
    });
    let mut send = |entries| {
        ctl.control
            .submit(&mut ctl.ring, &mut ctl.area, &submit, None, entries)
    };
    for entries in [None, Some((0x2000, 84)), Some((0x2000, 92))] {
        assert_eq!(send(entries), Err(Error::Entries));
    }
    assert_eq!(send(Some((0x2000, 88))), Ok(true));
    assert!(!ctl.control.is_broken());
    let request = ctl.device.take(&ctl.ring).unwrap();
    assert_eq!(request.buffers.len(), 3);
    let payload = request.buffers[1];
    assert_eq!(
        (payload.address, payload.len, payload.writable),
        (0x2000, 88, false)
    );
}

#[test]
fn attach_sends_its_page_list_between_command_and_answer() {
    let mut ctl = Ctl::new();
    assert!(
        ctl.submit(&Command::Attach { id: 1, entries: 3 }, None)
            .unwrap()
    );
    let request = ctl.device.take(&ctl.ring).unwrap();
    assert_eq!(request.buffers.len(), 3);
    assert!(!request.buffers[0].writable);
    assert_eq!(request.buffers[0].len, 32);
    assert_eq!(request.buffers[1].address, 0x1000);
    assert_eq!(request.buffers[1].len, 48);
    assert!(!request.buffers[1].writable);
    assert!(request.buffers[2].writable);
    assert_eq!(request.buffers[2].len, 24);
    // Sans liste, ou une liste qui ne compte pas les entrées : refusé.
    for entries in [None, Some((0x1000, 47))] {
        assert_eq!(
            ctl.control.submit(
                &mut ctl.ring,
                &mut ctl.area,
                &Command::Attach { id: 1, entries: 3 },
                None,
                entries
            ),
            Err(Error::Entries)
        );
    }
    assert!(!ctl.control.is_broken());
}

#[test]
fn commands_in_flight_are_bounded_by_the_slots() {
    let mut ctl = Ctl::new();
    for _ in 0..5 {
        assert!(ctl.submit(&Command::Unref { id: 1 }, None).unwrap());
    }
    assert_eq!(ctl.submit(&Command::Unref { id: 1 }, None), Ok(false));
    let answers: Vec<_> = (0..5)
        .map(|_| ctl.device.take(&ctl.ring).unwrap())
        .collect();
    // Rendues dans le désordre : chacune retrouve sa case.
    for request in answers.iter().rev() {
        let at = (request.buffers[1].address - AREA) as u32;
        ctl.area.put(at, &header(kind::OK_NODATA, None));
        ctl.device.complete(&mut ctl.ring, request.head, 24);
        let done = ctl
            .control
            .complete(&mut ctl.ring, &ctl.area)
            .unwrap()
            .unwrap();
        assert_eq!(done.outcome, Ok(Reply::NoData));
    }
    assert!(ctl.submit(&Command::Unref { id: 1 }, None).unwrap());
}

#[test]
fn a_refusal_is_returned_and_the_queue_stays_sound() {
    let mut ctl = Ctl::new();
    ctl.submit(
        &Command::Create {
            id: 1,
            format: 2,
            width: 1,
            height: 1,
        },
        None,
    )
    .unwrap();
    ctl.answer(&header(0x1201, None), 24);
    let done = ctl
        .control
        .complete(&mut ctl.ring, &ctl.area)
        .unwrap()
        .unwrap();
    assert_eq!(done.outcome, Err(Refusal::OutOfMemory));
    assert!(!ctl.control.is_broken());
    assert!(ctl.submit(&Command::GetDisplayInfo, None).unwrap());
}

#[test]
fn a_lying_answer_breaks_the_queue() {
    let lies: [(&dyn Fn(&mut Ctl), &str); 5] = [
        (
            &|ctl| {
                ctl.answer(&header(kind::OK_NODATA, None), 23);
            },
            "trop court",
        ),
        (
            &|ctl| {
                ctl.answer(&header(kind::OK_DISPLAY_INFO, None), 24);
            },
            "autre type",
        ),
        (
            &|ctl| {
                ctl.answer(&header(kind::OK_NODATA, Some(3)), 24);
            },
            "barrière changée",
        ),
        (
            &|ctl| {
                ctl.device.complete(&mut ctl.ring, 9, 24);
            },
            "tête jamais soumise",
        ),
        (
            &|ctl| {
                ctl.answer(&header(kind::OK_NODATA, Some(2)), 24);
                let head = 0;
                ctl.device.complete(&mut ctl.ring, head, 24);
            },
            "tête rendue deux fois",
        ),
    ];
    for (lie, name) in lies {
        let mut ctl = Ctl::new();
        ctl.submit(&Command::Unref { id: 1 }, Some(2)).unwrap();
        lie(&mut ctl);
        let mut result = ctl.control.complete(&mut ctl.ring, &ctl.area);
        if result.is_ok() {
            result = ctl.control.complete(&mut ctl.ring, &ctl.area);
        }
        assert!(result.is_err(), "{name} : {result:?}");
        assert!(ctl.control.is_broken(), "{name}");
        assert_eq!(
            ctl.submit(&Command::GetDisplayInfo, None),
            Err(Error::Broken)
        );
        assert_eq!(
            ctl.control.complete(&mut ctl.ring, &ctl.area),
            Err(Error::Broken)
        );
    }
}

#[test]
fn fuzz_control_survives_a_hostile_device() {
    campaign("gpu-controle", |rng| {
        let mut ctl = Ctl::new();
        for _ in 0..rng.below(48) {
            match rng.below(5) {
                0 => {
                    let command = match rng.below(4) {
                        0 => Command::GetDisplayInfo,
                        1 => Command::GetEdid { scanout: 0 },
                        2 => Command::Attach {
                            id: 1,
                            entries: 1 + rng.below(4) as u32,
                        },
                        _ => Command::Flush {
                            id: 1,
                            rect: Rect::default(),
                        },
                    };
                    let fence = rng.chance(1, 2).then(|| rng.next_u64());
                    let _ = ctl.submit(&command, fence);
                }
                1 => {
                    let head = rng.next_u16() % 16;
                    let written = if rng.chance(1, 2) {
                        rng.next_u32()
                    } else {
                        rng.below(1100) as u32
                    };
                    ctl.device.complete(&mut ctl.ring, head, written);
                }
                2 => {
                    let at = rng.below(u64::from(ctl.control.area_bytes()) - 64) as u32;
                    let mut bytes = [0_u8; 64];
                    rng.fill(&mut bytes);
                    if rng.chance(1, 2) {
                        let kinds = [0x1100_u32, 0x1101, 0x1104, 0x1200, 0x1205];
                        bytes[..4].copy_from_slice(&kinds[rng.index(kinds.len())].to_le_bytes());
                    }
                    ctl.area.put(at, &bytes);
                }
                3 => {
                    let index = rng.next_u16();
                    ctl.device.set_used_index(&mut ctl.ring, index);
                }
                _ => {
                    let _ = ctl.device.take(&ctl.ring);
                }
            }
            let before = ctl.control.in_flight();
            match ctl.control.complete(&mut ctl.ring, &ctl.area) {
                Ok(Some(_)) => assert_eq!(ctl.control.in_flight() + 1, before),
                Ok(None) => assert_eq!(ctl.control.in_flight(), before),
                Err(_) => assert!(ctl.control.is_broken()),
            }
            assert!(ctl.control.in_flight() <= ctl.control.slots());
        }
    });
}

#[test]
fn fuzz_responses_never_read_beyond_what_was_written() {
    campaign("gpu-reponses", |rng| {
        let len = rng.below(MAX_RESPONSE_BYTES as u64 + 64) as usize;
        let mut bytes = vec![0_u8; len];
        rng.fill(&mut bytes);
        if len >= 4 && rng.chance(1, 2) {
            let kinds = [0x1100_u32, 0x1101, 0x1104, 0x1200, 0x1205];
            bytes[..4].copy_from_slice(&kinds[rng.index(kinds.len())].to_le_bytes());
        }
        let expect = [Expect::NoData, Expect::DisplayInfo, Expect::Edid][rng.index(3)];
        if let Ok(Ok(reply)) = decode(&bytes, expect, None) {
            assert!(len >= expect.bytes());
            if let Reply::DisplayInfo(info) = reply {
                for scanout in 0..16 {
                    if let Some(mode) = info.mode(scanout) {
                        assert!((1..=16_384).contains(&mode.width()));
                        assert!((1..=16_384).contains(&mode.height()));
                    }
                }
            }
        }
        let _ = Edid::parse(&bytes);
    });
}

// --- File du curseur ----------------------------------------------------------

#[test]
fn the_cursor_queue_sends_one_readable_buffer_without_answer() {
    let layout = Layout::new(8).unwrap();
    let mut ring = Memory::new(&layout);
    let mut queue = Queue::<8>::new(8, false).unwrap();
    queue.initialize(&mut ring).unwrap();
    let mut cursor = Cursor::new(queue, AREA);
    let mut area = Memory {
        bytes: vec![0; cursor.area_bytes() as usize],
        failing: false,
        stores: 0,
    };
    let mut device = Device::new(&layout);
    let moved = Command::MoveCursor {
        scanout: 0,
        x: 10,
        y: 20,
    };
    for _ in 0..8 {
        assert!(cursor.submit(&mut ring, &mut area, &moved).unwrap());
    }
    assert_eq!(cursor.submit(&mut ring, &mut area, &moved), Ok(false));
    let request = device.take(&ring).unwrap();
    assert_eq!(request.buffers.len(), 1);
    assert!(!request.buffers[0].writable);
    assert_eq!(request.buffers[0].len, 56);
    let start = (request.buffers[0].address - AREA) as usize;
    assert_eq!(&area.bytes[start..start + 56], &encoded(&moved, None)[..]);
    device.complete(&mut ring, request.head, 0);
    assert!(cursor.submit(&mut ring, &mut area, &moved).unwrap());
    // Une commande de la file de contrôle n'y entre pas.
    assert_eq!(
        cursor.submit(&mut ring, &mut area, &Command::GetDisplayInfo),
        Err(Error::Device)
    );
    assert!(!cursor.is_broken());
    // Une tête jamais soumise casse la file.
    device.complete(&mut ring, request.head, 0);
    device.complete(&mut ring, request.head, 0);
    assert!(cursor.reclaim(&mut ring).is_err());
    assert!(cursor.is_broken());
}

// --- Image de balayage ----------------------------------------------------------

fn scanout(width: u32, height: u32) -> Scanout {
    Scanout::new(1, Mode::new(width, height).unwrap()).unwrap()
}

#[test]
fn the_scanout_is_a_jaspe_surface() {
    let image = scanout(1360, 768);
    assert_eq!(image.stride(), 5440);
    assert_eq!(image.bytes(), 5440 * 768);
    assert_eq!(image.pages(), (5440 * 768_u64).div_ceil(4096));
    assert_eq!(
        image.create(),
        Command::Create {
            id: 1,
            format: FORMAT_B8G8R8X8,
            width: 1360,
            height: 768
        }
    );
    assert_eq!(
        image.show(0),
        Command::SetScanout {
            scanout: 0,
            id: 1,
            rect: Rect {
                x: 0,
                y: 0,
                width: 1360,
                height: 768
            }
        }
    );
    assert!(Scanout::new(0, Mode::new(1, 1).unwrap()).is_none());
    assert!(Mode::new(16_384, 16_384).is_some());
    assert!(Mode::new(16_385, 1).is_none());
}

#[test]
fn only_damaged_zones_are_transferred() {
    let image = scanout(1360, 768);
    let mut damage = image.damage().unwrap();
    damage.add(RawRect {
        x0: 100,
        y0: 50,
        x1: 164,
        y1: 82,
    });
    // Hors de l'écran : rogné ; vide : ignoré.
    damage.add(RawRect {
        x0: 1300,
        y0: 700,
        x1: 5000,
        y1: 5000,
    });
    damage.add(RawRect {
        x0: 10,
        y0: 10,
        x1: 10,
        y1: 20,
    });
    assert_eq!(damage.rects().len(), 2);
    assert_eq!(damage.pixels(), 64 * 32 + 60 * 68);
    let [transfer, flush] = image.present(&damage.rects()[0]);
    let rect = Rect {
        x: 100,
        y: 50,
        width: 64,
        height: 32,
    };
    assert_eq!(
        transfer,
        Command::Transfer {
            id: 1,
            rect,
            offset: 50 * 5440 + 100 * 4
        }
    );
    assert_eq!(flush, Command::Flush { id: 1, rect });
    let [transfer, _] = image.present(&damage.rects()[1]);
    assert_eq!(
        transfer,
        Command::Transfer {
            id: 1,
            rect: Rect {
                x: 1300,
                y: 700,
                width: 60,
                height: 68
            },
            offset: 700 * 5440 + 1300 * 4
        }
    );
}

#[test]
fn fuzz_transfers_stay_inside_the_image() {
    campaign("gpu-zones", |rng| {
        let image = scanout(1 + rng.below(3000) as u32, 1 + rng.below(2000) as u32);
        let mut damage = image.damage().unwrap();
        for _ in 0..rng.below(40) {
            let coordinate = |rng: &mut quartz_essai::XorShift| rng.next_u32() as i32 % 4000;
            damage.add(RawRect {
                x0: coordinate(rng),
                y0: coordinate(rng),
                x1: coordinate(rng),
                y1: coordinate(rng),
            });
        }
        assert!(damage.rects().len() <= 16);
        for zone in damage.rects() {
            let [
                Command::Transfer { rect, offset, .. },
                Command::Flush { rect: flushed, .. },
            ] = image.present(zone)
            else {
                panic!("présentation sans copie ni affichage");
            };
            assert_eq!(rect, flushed);
            assert!(rect.width > 0 && rect.height > 0);
            assert!(rect.x + rect.width <= image.mode().width());
            assert!(rect.y + rect.height <= image.mode().height());
            // La dernière ligne copiée finit dans l'image.
            let last = offset
                + u64::from(rect.height - 1) * u64::from(image.stride())
                + u64::from(rect.width) * 4;
            assert!(last <= image.bytes());
        }
    });
}

#[test]
fn scattered_pages_become_runs() {
    let mut runs = Runs::new();
    let pages = [0x10_000, 0x11_000, 0x12_000, 0x40_000, 0x3F_000, 0x40_000];
    let mut out: Vec<Run> = pages.iter().filter_map(|page| runs.push(*page)).collect();
    out.extend(runs.finish());
    assert_eq!(
        out,
        vec![
            Run {
                address: 0x10_000,
                length: 3 * PAGE as u32
            },
            Run {
                address: 0x40_000,
                length: PAGE as u32
            },
            Run {
                address: 0x3F_000,
                length: 2 * PAGE as u32
            },
        ]
    );
    assert_eq!(Runs::new().finish(), None);
}

/// Une suite ne déborde jamais d'un u32 (un million de pages : trop long
/// sous Miri).
#[test]
#[cfg_attr(miri, ignore)]
fn a_run_never_overflows() {
    let mut long = Runs::new();
    let mut emitted = 0;
    for page in 0..(1_u64 << 20) + 1 {
        if long.push(page * PAGE).is_some() {
            emitted += 1;
        }
    }
    assert_eq!(emitted, 1);
}
