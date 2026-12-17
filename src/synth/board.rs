//! Renders the calibration board as a webcam would see it on a laptop panel.

use nalgebra::Rotation3;

use super::Noise;
use crate::{
    calibrate::lens::{COLUMNS, ROWS},
    geometry::{Intrinsics, Vec3},
    num::{float, index, level8},
    parallel,
};

/// Samples per pixel and axis, for smooth edges.
const SUPERSAMPLING: usize = 3;
/// Camera level of a white square.
const WHITE: f64 = 200.0;
/// Camera level of a black square.
const BLACK: f64 = 35.0;
/// Camera level of the panel's bezel and the room behind it.
const SURROUNDING: f64 = 25.0;

/// Renders the board with squares of `square` millimetres, placed by `rotation` and
/// `translation` from board to camera frame, as an 8-bit image. Each `seed` gives other noise.
///
/// The board frame has its origin at the outer corner of the upper left square, x along the
/// columns and y along the rows.
#[must_use]
pub fn render(
    camera: &Intrinsics,
    rotation: &Rotation3<f64>,
    translation: &Vec3,
    square: f64,
    seed: usize,
) -> Vec<u8> {
    let normal = rotation * Vec3::z();
    let rows = parallel::map(camera.height, |row| {
        let mut noise = Noise::new(row + seed * camera.height);
        (0..camera.width)
            .map(|column| {
                let light = pixel(
                    camera,
                    rotation,
                    translation,
                    &normal,
                    square,
                    (column, row),
                );
                level8((light + noise.next()).clamp(0.0, 255.0))
            })
            .collect::<Vec<u8>>()
    });

    rows.concat()
}

/// Mean level over one pixel.
fn pixel(
    camera: &Intrinsics,
    rotation: &Rotation3<f64>,
    translation: &Vec3,
    normal: &Vec3,
    square: f64,
    (column, row): (usize, usize),
) -> f64 {
    let step = 1.0 / float(SUPERSAMPLING);
    let mut total = 0.0;

    for sub_row in 0..SUPERSAMPLING {
        for sub_column in 0..SUPERSAMPLING {
            let x = float(column) - 0.5 + step * (float(sub_column) + 0.5);
            let y = float(row) - 0.5 + step * (float(sub_row) + 0.5);
            let ray = camera.ray(x, y);
            let distance = normal.dot(translation) / normal.dot(&ray);
            let point = rotation.inverse() * (ray * distance - translation);
            total += level(point.x / square, point.y / square);
        }
    }

    total / float(SUPERSAMPLING * SUPERSAMPLING)
}

/// Level at a board position measured in squares.
fn level(across: f64, down: f64) -> f64 {
    /// White margin around the squares, in squares.
    const MARGIN: f64 = 1.0;

    let inside = |value: f64, count: usize| (0.0..float(count)).contains(&value);
    let near = |value: f64, count: usize| (-MARGIN..float(count) + MARGIN).contains(&value);

    if inside(across, COLUMNS) && inside(down, ROWS) {
        if (index(across) + index(down)).is_multiple_of(2) {
            BLACK
        } else {
            WHITE
        }
    } else if near(across, COLUMNS) && near(down, ROWS) {
        WHITE
    } else {
        SURROUNDING
    }
}
