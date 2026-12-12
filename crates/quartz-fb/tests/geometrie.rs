//! Géométrie reçue du noyau : traitée comme hostile, acceptée seulement si
//! tout accès qu'elle permet tient dans la mémoire projetée.
// Code de test : il peut paniquer, indexer et calculer sans garde.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

mod commun;

use quartz_fb::{Format, Geometry, GeometryError, MAX_DIMENSION, RawFormat, RawMode};

fn mode(width: u32, height: u32, stride: u32) -> RawMode {
    RawMode {
        width,
        height,
        stride,
        bytes: u64::from(stride) * u64::from(height),
        format: RawFormat::Bgrx,
    }
}

#[test]
fn ordinary_mode_is_accepted() {
    let geometry = Geometry::new(&mode(1280, 800, 5120)).unwrap();
    assert_eq!(geometry.width(), 1280);
    assert_eq!(geometry.height(), 800);
    assert_eq!(geometry.stride(), 5120);
    assert_eq!(geometry.format(), Format::Bgrx);
    assert_eq!(geometry.bytes(), 5120 * 800);
}

#[test]
fn padded_rows_are_accepted_and_the_last_row_may_be_short() {
    // Le dernier remplissage peut manquer : seul le dernier pixel compte.
    let mut raw = mode(100, 10, 512);
    raw.bytes = 512 * 9 + 400;
    let geometry = Geometry::new(&raw).unwrap();
    assert_eq!(geometry.bytes(), 512 * 9 + 400);
    raw.bytes -= 1;
    assert_eq!(Geometry::new(&raw), Err(GeometryError::Size));
}

#[test]
fn empty_or_huge_dimensions_are_refused() {
    for (width, height) in [
        (0, 10),
        (10, 0),
        (MAX_DIMENSION + 1, 10),
        (10, MAX_DIMENSION + 1),
        (u32::MAX, u32::MAX),
    ] {
        let mut raw = mode(width, height, width.saturating_mul(4));
        raw.bytes = u64::MAX;
        assert_eq!(Geometry::new(&raw), Err(GeometryError::Dimensions));
    }
    let mut raw = mode(MAX_DIMENSION, MAX_DIMENSION, MAX_DIMENSION * 4);
    raw.bytes = u64::MAX;
    assert!(Geometry::new(&raw).is_ok());
}

#[test]
fn stride_must_hold_a_row_and_stay_aligned_and_bounded() {
    assert_eq!(
        Geometry::new(&mode(100, 10, 399)),
        Err(GeometryError::Stride)
    );
    assert_eq!(Geometry::new(&mode(100, 10, 0)), Err(GeometryError::Stride));
    // Un pas qui n'est pas un multiple de 4 désalignerait chaque ligne.
    assert_eq!(
        Geometry::new(&mode(100, 10, 402)),
        Err(GeometryError::Stride)
    );
    let mut raw = mode(100, 10, 0xFFFF_FFFC);
    raw.bytes = u64::MAX;
    assert_eq!(Geometry::new(&raw), Err(GeometryError::Stride));
}

#[test]
fn memory_shorter_than_the_mode_is_refused() {
    let mut raw = mode(1280, 800, 5120);
    raw.bytes = 5120 * 800 - 1;
    assert_eq!(Geometry::new(&raw), Err(GeometryError::Size));
    raw.bytes = 0;
    assert_eq!(Geometry::new(&raw), Err(GeometryError::Size));
}

#[test]
fn blt_only_mode_has_no_linear_buffer() {
    let mut raw = mode(640, 480, 2560);
    raw.format = RawFormat::BltOnly;
    assert_eq!(Geometry::new(&raw), Err(GeometryError::Format));
}

#[test]
fn the_two_fixed_formats_encode_a_pixel() {
    assert_eq!(Format::Bgrx.encode(0xFF12_3456), 0x0012_3456);
    assert_eq!(Format::Rgbx.encode(0xFF12_3456), 0x0056_3412);
    // L'octet réservé est toujours nul, quel que soit l'alpha reçu.
    assert_eq!(Format::Bgrx.encode(0x0012_3456), 0x0012_3456);
}

fn masks(red: u32, green: u32, blue: u32) -> RawMode {
    let mut raw = mode(64, 64, 256);
    raw.format = RawFormat::Masks {
        red,
        green,
        blue,
        reserved: 0,
    };
    raw
}

#[test]
fn masks_equal_to_a_fixed_format_become_that_format() {
    let bgrx = Geometry::new(&masks(0x00FF_0000, 0x0000_FF00, 0x0000_00FF)).unwrap();
    assert_eq!(bgrx.format(), Format::Bgrx);
    let rgbx = Geometry::new(&masks(0x0000_00FF, 0x0000_FF00, 0x00FF_0000)).unwrap();
    assert_eq!(rgbx.format(), Format::Rgbx);
}

#[test]
fn other_masks_place_and_scale_each_channel() {
    // 10 bits par canal : le blanc donne les trois canaux pleins.
    let raw = masks(0x3FF0_0000, 0x000F_FC00, 0x0000_03FF);
    let format = Geometry::new(&raw).unwrap().format();
    assert_eq!(format.encode(0xFFFF_FFFF), 0x3FFF_FFFF);
    assert_eq!(format.encode(0xFF00_0000), 0);
    assert!(commun::same_format(format, raw.format));
    // 5-6-5 dans un mot de 32 bits.
    let raw = masks(0xF800, 0x07E0, 0x001F);
    let format = Geometry::new(&raw).unwrap().format();
    assert_eq!(format.encode(0xFFFF_0000), 0xF800);
    assert_eq!(format.encode(0xFF00_FF00), 0x07E0);
    assert_eq!(format.encode(0xFF00_00FF), 0x001F);
    assert!(commun::same_format(format, raw.format));
}

#[test]
fn broken_masks_are_refused() {
    for (red, green, blue) in [
        (0, 0xFF00, 0xFF),                // canal absent
        (0x00FF_0000, 0x00FF_FF00, 0xFF), // canaux qui se recouvrent
        (0x00F0_F000, 0x0F00, 0xFF),      // masque troué
        (0xFFFF_FE00, 0x0100, 0xFF),      // canal de plus de 16 bits
    ] {
        assert_eq!(
            Geometry::new(&masks(red, green, blue)),
            Err(GeometryError::Format),
            "{red:#x} {green:#x} {blue:#x}"
        );
    }
}
