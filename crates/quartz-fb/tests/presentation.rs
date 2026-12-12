//! Présentation d'une image sur l'écran et curseur logiciel.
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
use quartz_fb::{CURSOR_MAX, CursorShape, Damage, Error, Presenter, RawFormat, RawRect};

fn raw(x0: i32, y0: i32, x1: i32, y1: i32) -> RawRect {
    RawRect { x0, y0, x1, y1 }
}

/// Image dont chaque pixel dit sa place.
fn frame(width: u32, height: u32) -> Frame {
    Frame::new(width, height, |x, y| {
        0xFF00_0000 | x << 16 | y << 8 | (x ^ y)
    })
}

/// Flèche de test : opaque, bord à demi transparent, coin transparent.
fn arrow(width: u32, height: u32) -> Shape {
    let pixels = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| match (x + y) % 3 {
            0 => 0xFFFF_FFFF,
            1 => 0x8040_2010,
            _ => 0,
        })
        .collect();
    Shape {
        width,
        height,
        hot_x: 0,
        hot_y: 0,
        pixels,
    }
}

struct Bench {
    presenter: Presenter,
    screen: Screen,
    frame: Frame,
    model: Model,
    damage: Damage,
}

fn bench(width: u32, height: u32, stride: u32, format: RawFormat) -> Bench {
    let geometry = commun::padded(width, height, stride, format);
    Bench {
        presenter: Presenter::new(geometry),
        screen: Screen::new(&geometry),
        frame: frame(width, height),
        model: Model::new(width, height, format),
        damage: Damage::new(&geometry),
    }
}

impl Bench {
    fn present(&mut self, rects: &[RawRect]) {
        self.damage.clear();
        for &rect in rects {
            self.damage.add(rect);
        }
        self.presenter
            .present(&self.frame, &mut self.screen, &self.damage)
            .unwrap();
        self.model.present(&self.frame, rects);
        self.model.check(&self.screen);
    }

    fn set_cursor(&mut self, shape: &Shape) {
        self.presenter
            .set_cursor(&self.frame, &mut self.screen, &shape.as_cursor())
            .unwrap();
        self.model.set_cursor(&self.frame, shape.clone());
        self.model.check(&self.screen);
    }

    fn move_cursor(&mut self, x: i32, y: i32) {
        self.presenter
            .move_cursor(&self.frame, &mut self.screen, x, y)
            .unwrap();
        self.model.move_cursor(&self.frame, x, y);
        self.model.check(&self.screen);
    }
}

#[test]
fn whole_frame_reaches_the_screen_in_each_format() {
    for format in [
        RawFormat::Bgrx,
        RawFormat::Rgbx,
        RawFormat::Masks {
            red: 0x3FF0_0000,
            green: 0x000F_FC00,
            blue: 0x0000_03FF,
            reserved: 0xC000_0000,
        },
    ] {
        let mut bench = bench(37, 11, 37 * 4 + 12, format);
        bench.present(&[raw(0, 0, 37, 11)]);
        assert_eq!(
            bench.screen.pixel(5, 3),
            commun::encode(format, bench.frame.at(5, 3))
        );
    }
}

#[test]
fn only_the_damaged_pixels_are_written() {
    let mut bench = bench(40, 20, 160, RawFormat::Bgrx);
    bench.present(&[raw(3, 4, 9, 6), raw(30, 15, 400, 400)]);
    // Le modèle a vérifié que tout le reste est intact ; compte des pixels.
    let written = bench
        .model
        .shown
        .iter()
        .filter(|pixel| pixel.is_some())
        .count();
    assert_eq!(written, 6 * 2 + 10 * 5);
}

#[test]
fn a_wide_row_is_copied_in_several_pieces() {
    // Plus large que le tampon de travail du présentateur.
    let mut bench = bench(1500, 3, 6000, RawFormat::Rgbx);
    bench.present(&[raw(1, 0, 1499, 3)]);
    assert!(bench.screen.stores > 3);
}

#[test]
fn zones_and_whole_screen_agree_on_the_touched_pixels() {
    let mut zones = bench(64, 48, 256, RawFormat::Bgrx);
    let mut whole = bench(64, 48, 256, RawFormat::Bgrx);
    whole.present(&[raw(0, 0, 64, 48)]);
    let rects = [raw(0, 0, 10, 10), raw(5, 5, 40, 12), raw(60, 40, 64, 48)];
    zones.present(&rects);
    for (index, pixel) in zones.model.shown.iter().enumerate() {
        if pixel.is_some() {
            let (x, y) = (index as u32 % 64, index as u32 / 64);
            assert_eq!(zones.screen.pixel(x, y), whole.screen.pixel(x, y));
        }
    }
}

#[test]
fn a_refused_write_is_reported() {
    let mut bench = bench(16, 16, 64, RawFormat::Bgrx);
    bench.damage.add_all();
    bench.screen.fail_after = Some(5);
    assert_eq!(
        bench
            .presenter
            .present(&bench.frame, &mut bench.screen, &bench.damage),
        Err(Error::Target)
    );
    bench.screen.fail_after = None;
    bench.frame.fail = true;
    assert_eq!(
        bench
            .presenter
            .present(&bench.frame, &mut bench.screen, &bench.damage),
        Err(Error::Source)
    );
}

#[test]
fn cursor_is_drawn_over_the_frame_and_follows_presentations() {
    let mut bench = bench(48, 32, 192, RawFormat::Bgrx);
    bench.present(&[raw(0, 0, 48, 32)]);
    bench.move_cursor(10, 10);
    bench.set_cursor(&arrow(8, 12));
    // L'image change sous le curseur : il reste par-dessus.
    for x in 8..20 {
        bench.frame.set(x, 12, 0xFF12_3456);
    }
    bench.present(&[raw(8, 12, 20, 13)]);
    assert_eq!(
        bench.screen.pixel(10, 12),
        commun::blend(arrow(8, 12).pixels[2 * 8], 0xFF12_3456) & 0x00FF_FFFF
    );
}

#[test]
fn moving_the_cursor_restores_what_was_under_it() {
    let mut bench = bench(48, 32, 192, RawFormat::Rgbx);
    bench.present(&[raw(0, 0, 48, 32)]);
    bench.set_cursor(&arrow(8, 12));
    bench.move_cursor(20, 5);
    bench.move_cursor(22, 6);
    bench.move_cursor(0, 0);
    // Aucun reste : l'écran est l'image, plus le curseur à sa place.
    for (x, y) in [(20, 5), (22, 6), (29, 17)] {
        assert_eq!(
            bench.screen.pixel(x, y),
            commun::encode(RawFormat::Rgbx, bench.frame.at(x, y))
        );
    }
}

#[test]
fn moving_the_cursor_reads_only_under_its_new_place() {
    let mut bench = bench(120, 70, 480, RawFormat::Bgrx);
    bench.present(&[raw(0, 0, 120, 70)]);
    bench.set_cursor(&arrow(16, 16));
    bench.frame.reads.borrow_mut().clear();
    let stores = bench.screen.stores;
    bench.move_cursor(100, 50);
    // Déplacer le pointeur ne présente rien : seuls les pixels sous le
    // nouveau curseur sont lus, et au plus deux fois sa hauteur de lignes
    // écrites (ancien fond rendu, nouveau curseur posé).
    for &(x, y, count) in bench.frame.reads.borrow().iter() {
        assert!(x >= 100 && x + count <= 116 && (50..66).contains(&y));
    }
    assert!(bench.screen.stores - stores <= 32);
}

#[test]
fn cursor_is_clipped_at_every_edge() {
    let mut bench = bench(40, 30, 160, RawFormat::Bgrx);
    bench.present(&[raw(0, 0, 40, 30)]);
    let mut shape = arrow(16, 16);
    shape.hot_x = 8;
    shape.hot_y = 8;
    bench.set_cursor(&shape);
    for (x, y) in [(0, 0), (39, 0), (0, 29), (39, 29), (20, 15)] {
        bench.move_cursor(x, y);
    }
}

#[test]
fn hostile_positions_are_clamped_to_the_screen() {
    let mut bench = bench(40, 30, 160, RawFormat::Bgrx);
    bench.present(&[raw(0, 0, 40, 30)]);
    bench.set_cursor(&arrow(4, 4));
    for (x, y) in [
        (i32::MIN, i32::MIN),
        (i32::MAX, i32::MAX),
        (-1, 1_000_000),
        (40, 30),
    ] {
        bench.move_cursor(x, y);
    }
    assert_eq!(bench.presenter.cursor_position(), (39, 29));
}

#[test]
fn hidden_cursor_leaves_the_frame_alone_and_comes_back() {
    let mut bench = bench(40, 30, 160, RawFormat::Bgrx);
    bench.present(&[raw(0, 0, 40, 30)]);
    bench.set_cursor(&arrow(8, 8));
    bench.move_cursor(12, 12);
    bench.presenter.hide_cursor(&mut bench.screen).unwrap();
    bench.model.hide();
    bench.model.check(&bench.screen);
    bench.move_cursor(3, 3);
    bench.present(&[raw(0, 0, 40, 30)]);
    bench
        .presenter
        .show_cursor(&bench.frame, &mut bench.screen)
        .unwrap();
    bench.model.show(&bench.frame);
    bench.model.check(&bench.screen);
    assert_eq!(
        bench.screen.pixel(3, 3),
        commun::blend(0xFFFF_FFFF, bench.frame.at(3, 3)) & 0x00FF_FFFF
    );
}

#[test]
fn invalid_shapes_are_refused_and_change_nothing() {
    let mut bench = bench(40, 30, 160, RawFormat::Bgrx);
    bench.present(&[raw(0, 0, 40, 30)]);
    bench.set_cursor(&arrow(8, 8));
    let pixels = vec![0xFFFF_FFFF; 65 * 65];
    for (width, height, hot_x, hot_y, len) in [
        (0, 8, 0, 0, 0),
        (8, 0, 0, 0, 0),
        (CURSOR_MAX + 1, 8, 0, 0, (CURSOR_MAX as usize + 1) * 8),
        (8, CURSOR_MAX + 1, 0, 0, (CURSOR_MAX as usize + 1) * 8),
        (8, 8, 8, 0, 64),
        (8, 8, 0, 8, 64),
        (8, 8, 0, 0, 63),
        (8, 8, 0, 0, 65),
        (u32::MAX, u32::MAX, 0, 0, 1),
    ] {
        let shape = CursorShape {
            width,
            height,
            hot_x,
            hot_y,
            pixels: &pixels[..len],
        };
        assert_eq!(
            bench
                .presenter
                .set_cursor(&bench.frame, &mut bench.screen, &shape),
            Err(Error::Cursor),
            "{width} × {height}"
        );
        bench.model.check(&bench.screen);
    }
    // La plus grande forme admise passe.
    let mut largest = arrow(CURSOR_MAX, CURSOR_MAX);
    largest.hot_x = CURSOR_MAX - 1;
    largest.hot_y = CURSOR_MAX - 1;
    bench.set_cursor(&largest);
}

#[test]
fn a_cursor_that_is_not_premultiplied_cannot_overflow_a_channel() {
    let mut bench = bench(8, 8, 32, RawFormat::Bgrx);
    bench.frame = Frame::new(8, 8, |_, _| 0xFFFF_FFFF);
    bench.present(&[raw(0, 0, 8, 8)]);
    // Alpha nul et canaux pleins : la somme sature à 255 par canal.
    let shape = Shape {
        width: 1,
        height: 1,
        hot_x: 0,
        hot_y: 0,
        pixels: vec![0x00FF_FFFF],
    };
    bench.set_cursor(&shape);
    assert_eq!(bench.screen.pixel(0, 0), 0x00FF_FFFF);
}
