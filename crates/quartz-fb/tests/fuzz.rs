//! Le présentateur sous des demandes hostiles : il n'écrit jamais hors de
//! la partie visible de l'écran, ne lit jamais hors de l'image, et l'écran
//! montre toujours exactement le dernier fond présenté et le curseur.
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

use commun::{Frame, Model, Screen, Shape};
use quartz_essai::{XorShift, campaign};
/// Sous Miri chaque pixel comparé coûte mille fois plus : écrans et suites
/// de demandes plus petits.
const SMALL: bool = cfg!(miri);

use quartz_fb::{
    CURSOR_MAX, CursorShape, Damage, Error, Geometry, MAX_DIMENSION, Presenter, RawFormat, RawMode,
    RawRect,
};

/// Coordonnée hostile : souvent près de l'écran, parfois extrême.
fn coordinate(rng: &mut XorShift, limit: u32) -> i32 {
    match rng.below(10) {
        0 => i32::MIN,
        1 => i32::MAX,
        2 => rng.next_u32() as i32,
        _ => rng.below(u64::from(limit) + 8) as i32 - 4,
    }
}

fn rect(rng: &mut XorShift, width: u32, height: u32) -> RawRect {
    RawRect {
        x0: coordinate(rng, width),
        y0: coordinate(rng, height),
        x1: coordinate(rng, width),
        y1: coordinate(rng, height),
    }
}

/// Masque contigu de `bits` bits à partir de `shift`.
fn mask(shift: u32, bits: u32) -> u32 {
    (((1_u64 << bits) - 1) << shift) as u32
}

fn format(rng: &mut XorShift) -> RawFormat {
    match rng.below(3) {
        0 => RawFormat::Bgrx,
        1 => RawFormat::Rgbx,
        _ => {
            // Trois canaux disjoints, dans un ordre quelconque.
            let widths = [
                1 + rng.below(10) as u32,
                1 + rng.below(10) as u32,
                1 + rng.below(10) as u32,
            ];
            let gap = rng.below(3) as u32;
            let mut order = [0_usize, 1, 2];
            order.swap(0, rng.index(3));
            order.swap(1, 1 + rng.index(2));
            let mut masks = [0_u32; 3];
            let mut shift = 0;
            for &channel in &order {
                masks[channel] = mask(shift, widths[channel]);
                shift += widths[channel] + gap;
            }
            RawFormat::Masks {
                red: masks[0],
                green: masks[1],
                blue: masks[2],
                reserved: rng.next_u32(),
            }
        }
    }
}

#[test]
fn fuzz_geometry_accepts_only_what_fits_the_memory() {
    campaign("fb-geometrie", |rng| {
        let pick = |rng: &mut XorShift| match rng.below(4) {
            0 => rng.next_u32(),
            1 => rng.below(u64::from(MAX_DIMENSION) + 2) as u32,
            _ => rng.below(2048) as u32,
        };
        let width = pick(rng);
        let raw = RawMode {
            width,
            height: pick(rng),
            stride: match rng.below(3) {
                0 => rng.next_u32(),
                1 => width.wrapping_mul(4),
                _ => width.wrapping_mul(4).wrapping_add(rng.below(64) as u32),
            },
            bytes: if rng.chance(1, 2) {
                rng.next_u64()
            } else {
                rng.below(1 << 24)
            },
            format: match rng.below(4) {
                0 => RawFormat::BltOnly,
                1 => RawFormat::Masks {
                    red: rng.next_u32(),
                    green: rng.next_u32(),
                    blue: rng.next_u32(),
                    reserved: rng.next_u32(),
                },
                _ => format(rng),
            },
        };
        let Ok(geometry) = Geometry::new(&raw) else {
            return;
        };
        assert!((1..=MAX_DIMENSION).contains(&geometry.width()));
        assert!((1..=MAX_DIMENSION).contains(&geometry.height()));
        assert_eq!(geometry.stride() % 4, 0);
        assert!(u64::from(geometry.stride()) >= u64::from(geometry.width()) * 4);
        // Le dernier octet du dernier pixel tient dans la mémoire reçue, et
        // tout décalage tient dans 32 bits.
        let last = u64::from(geometry.stride()) * u64::from(geometry.height() - 1)
            + u64::from(geometry.width()) * 4;
        assert_eq!(u64::from(geometry.bytes()), last);
        assert!(last <= raw.bytes);
        assert!(commun::same_format(geometry.format(), raw.format));
    });
}

#[test]
fn fuzz_damage_covers_every_requested_pixel_and_stays_bounded() {
    campaign("fb-zones", |rng| {
        let side = if SMALL { 10 } else { 40 };
        let (width, height) = (1 + rng.below(side) as u32, 1 + rng.below(side) as u32);
        let mut damage = Damage::new(&commun::geometry(width, height));
        let mut wanted = vec![false; (width * height) as usize];
        let mut envelope: Option<(u32, u32, u32, u32)> = None;
        for _ in 0..rng.below(if SMALL { 20 } else { 48 }) {
            let raw = rect(rng, width, height);
            damage.add(raw);
            let (x0, y0, x1, y1) = commun::clip(raw, width, height);
            if x0 < x1 && y0 < y1 {
                envelope = Some(envelope.map_or((x0, y0, x1, y1), |e| {
                    (e.0.min(x0), e.1.min(y0), e.2.max(x1), e.3.max(y1))
                }));
            }
            for y in y0..y1 {
                for x in x0..x1 {
                    wanted[(y * width + x) as usize] = true;
                }
            }
            let rects = damage.rects();
            assert!(rects.len() <= Damage::MAX_RECTS);
            let mut covered = vec![false; wanted.len()];
            for r in rects {
                assert!(r.x0() < r.x1() && r.x1() <= width);
                assert!(r.y0() < r.y1() && r.y1() <= height);
                // La fusion ne déborde pas de l'enveloppe des demandes.
                let e = envelope.unwrap();
                assert!(e.0 <= r.x0() && r.x1() <= e.2 && e.1 <= r.y0() && r.y1() <= e.3);
                for y in r.y0()..r.y1() {
                    for x in r.x0()..r.x1() {
                        covered[(y * width + x) as usize] = true;
                    }
                }
            }
            for (index, &pixel) in wanted.iter().enumerate() {
                assert!(!pixel || covered[index], "pixel {index} perdu");
            }
            assert_eq!(damage.is_empty(), envelope.is_none());
        }
    });
}

fn shape(rng: &mut XorShift) -> Shape {
    let limit = if rng.chance(1, 8) && !SMALL {
        u64::from(CURSOR_MAX)
    } else {
        12
    };
    let (width, height) = (1 + rng.below(limit) as u32, 1 + rng.below(limit) as u32);
    Shape {
        width,
        height,
        hot_x: rng.below(u64::from(width)) as u32,
        hot_y: rng.below(u64::from(height)) as u32,
        // Pixels quelconques : pas toujours prémultipliés.
        pixels: (0..width * height)
            .map(|_| match rng.below(4) {
                0 => 0,
                1 => 0xFF00_0000 | rng.next_u32(),
                _ => rng.next_u32(),
            })
            .collect(),
    }
}

#[test]
fn fuzz_screen_always_shows_the_last_presented_frame_and_the_cursor() {
    campaign("fb-presentation", |rng| {
        let (wide, high) = if SMALL { (10, 6) } else { (40, 28) };
        let (width, height) = (1 + rng.below(wide) as u32, 1 + rng.below(high) as u32);
        let stride = width * 4 + 4 * rng.below(4) as u32;
        let format = format(rng);
        let geometry = commun::padded(width, height, stride, format);
        let mut presenter = Presenter::new(geometry);
        let mut screen = Screen::new(&geometry);
        let mut frame = Frame::new(width, height, |_, _| 0xFF00_0000 | rng.next_u32());
        let mut model = Model::new(width, height, format);
        let mut damage = Damage::new(&geometry);
        for _ in 0..rng.below(if SMALL { 10 } else { 24 }) {
            match rng.below(8) {
                0 | 1 => {
                    // Le compositeur dessine, sans présenter.
                    for _ in 0..rng.below(64) {
                        let (x, y) = (
                            rng.below(u64::from(width)) as u32,
                            rng.below(u64::from(height)) as u32,
                        );
                        frame.set(x, y, rng.next_u32());
                    }
                }
                2 | 3 => {
                    damage.clear();
                    let rects: Vec<RawRect> = (0..rng.below(20))
                        .map(|_| rect(rng, width, height))
                        .collect();
                    for &raw in &rects {
                        damage.add(raw);
                    }
                    presenter.present(&frame, &mut screen, &damage).unwrap();
                    // Ce qui est fusionné est présenté en plus : le modèle
                    // suit les rectangles gardés, pas les demandes.
                    let kept: Vec<RawRect> = damage
                        .rects()
                        .iter()
                        .map(|r| RawRect {
                            x0: r.x0() as i32,
                            y0: r.y0() as i32,
                            x1: r.x1() as i32,
                            y1: r.y1() as i32,
                        })
                        .collect();
                    model.present(&frame, &kept);
                }
                4 => {
                    let shape = shape(rng);
                    presenter
                        .set_cursor(&frame, &mut screen, &shape.as_cursor())
                        .unwrap();
                    model.set_cursor(&frame, shape);
                }
                5 => {
                    let (x, y) = (coordinate(rng, width), coordinate(rng, height));
                    presenter.move_cursor(&frame, &mut screen, x, y).unwrap();
                    model.move_cursor(&frame, x, y);
                    assert_eq!(presenter.cursor_position(), (model.x, model.y));
                }
                6 => {
                    presenter.hide_cursor(&mut screen).unwrap();
                    model.hide();
                }
                _ => {
                    if rng.chance(1, 2) {
                        presenter.show_cursor(&frame, &mut screen).unwrap();
                        model.show(&frame);
                    } else {
                        // Forme refusée : rien ne change.
                        let pixels = [0_u32; 4];
                        let bad = CursorShape {
                            width: 2 + rng.below(3) as u32,
                            height: 2,
                            hot_x: rng.below(8) as u32,
                            hot_y: rng.below(8) as u32,
                            pixels: &pixels[..rng.index(4)],
                        };
                        assert_eq!(
                            presenter.set_cursor(&frame, &mut screen, &bad),
                            Err(Error::Cursor)
                        );
                    }
                }
            }
            model.check(&screen);
            assert_eq!(frame.violations.get(), 0, "lecture hors de l'image");
        }
    });
}
