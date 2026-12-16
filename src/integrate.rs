//! Turns a field of surface normals into depth.
//!
//! Along a viewing ray `r` with z component 1, a surface point is `z * r`. The normal is
//! perpendicular to the surface, which fixes the gradient of `ln z` at every pixel. The logarithm
//! of the depth that best matches all gradients solves a Poisson equation on the object mask. Its
//! additive constant, a scale factor of the depth, has to come from elsewhere.

use crate::{
    geometry::{Intrinsics, Vec3},
    num::float,
    raster::neighbours,
};

/// Smallest accepted cosine between surface normal and viewing ray; about 84 degrees. Surfaces
/// seen more obliquely have gradients too steep to be meaningful.
const MIN_FACING: f64 = 0.1;
/// Squared relative residual at which the linear solver stops.
const TOLERANCE: f64 = 1e-12;

/// A connection between two neighbouring object pixels, by position in the list of unknowns.
struct Edge {
    /// The left or upper pixel.
    from: usize,
    /// The right or lower pixel.
    to: usize,
    /// Expected increase of the log depth from `from` to `to`.
    step: f64,
    /// Confidence in `step`.
    weight: f64,
}

/// Gradient of the log depth at one pixel.
struct Slope {
    /// Change per column.
    across: f64,
    /// Change per row.
    down: f64,
    /// Confidence, falling off for obliquely seen surfaces.
    weight: f64,
}

/// The mask pixel closest to the centroid of the mask, or `None` if the mask is empty.
#[must_use]
pub fn central_pixel(mask: &[bool], width: usize) -> Option<usize> {
    let position = |pixel: usize| (float(pixel % width), float(pixel / width));
    let pixels = || (0..mask.len()).filter(|&pixel| mask[pixel]);

    let (mut across, mut down, mut count) = (0.0, 0.0, 0.0);
    for pixel in pixels() {
        let (column, row) = position(pixel);
        across += column;
        down += row;
        count += 1.0;
    }

    let distance = |pixel: usize| {
        let (column, row) = position(pixel);
        (column - across / count).hypot(row - down / count)
    };

    pixels().min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
}

/// Integrates `normals` over `mask` into a depth per pixel, zero outside the mask.
///
/// The result is scaled so that the pixel of `seed`, which must lie inside the mask, has the depth
/// given there. The mask should be connected; separate islands keep an arbitrary scale.
///
/// `guess` is a depth map from a similar problem, or empty. A good guess saves most of the time.
#[must_use]
pub fn depth(
    normals: &[Vec3],
    mask: &[bool],
    camera: &Intrinsics,
    (seed, seed_depth): (usize, f64),
    guess: &[f64],
) -> Vec<f64> {
    let pixels: Vec<usize> = (0..mask.len()).filter(|&pixel| mask[pixel]).collect();
    let mut unknown = vec![None; mask.len()];
    for (position, &pixel) in pixels.iter().enumerate() {
        unknown[pixel] = Some(position);
    }

    let slopes: Vec<Slope> = pixels
        .iter()
        .map(|&pixel| slope(&normals[pixel], pixel, camera))
        .collect();
    let edges = edges(&pixels, &unknown, &slopes, camera.width);
    let start = pixels
        .iter()
        .map(|&pixel| guess.get(pixel).map_or(0.0, |depth| depth.ln()))
        .collect();
    let logarithm = solve(&edges, start);
    let offset = unknown[seed].map_or(0.0, |position| logarithm[position]);

    let mut depth = vec![0.0; mask.len()];
    for (&pixel, value) in pixels.iter().zip(&logarithm) {
        depth[pixel] = seed_depth * (value - offset).exp();
    }

    depth
}

/// Derives the log depth gradient from a normal.
fn slope(normal: &Vec3, pixel: usize, camera: &Intrinsics) -> Slope {
    let ray = camera.ray(float(pixel % camera.width), float(pixel / camera.width));
    let length = ray.norm();
    let facing = (-normal.dot(&ray) / length).max(MIN_FACING);
    let scale = 1.0 / (facing * length);

    Slope {
        across: normal.x * scale / camera.fx,
        down: normal.y * scale / camera.fy,
        weight: facing * facing,
    }
}

/// Connects every object pixel to its right and lower neighbour.
fn edges(pixels: &[usize], unknown: &[Option<usize>], slopes: &[Slope], width: usize) -> Vec<Edge> {
    let mut edges = Vec::with_capacity(2 * pixels.len());

    for (from, &pixel) in pixels.iter().enumerate() {
        let [_, right, _, below] = neighbours(pixel, width, unknown.len());
        let mut connect = |neighbour: Option<usize>, gradient: fn(&Slope) -> f64| {
            if let Some(to) = neighbour.and_then(|neighbour| unknown[neighbour]) {
                edges.push(Edge {
                    from,
                    to,
                    step: f64::midpoint(gradient(&slopes[from]), gradient(&slopes[to])),
                    weight: slopes[from].weight.min(slopes[to].weight),
                });
            }
        };

        connect(right, |slope| slope.across);
        connect(below, |slope| slope.down);
    }

    edges
}

/// Finds the values whose differences along `edges` fit best, by conjugate gradients with a
/// diagonal preconditioner, starting from `solution`.
fn solve(edges: &[Edge], mut solution: Vec<f64>) -> Vec<f64> {
    let count = solution.len();
    let mut diagonal = vec![0.0; count];
    let mut residual = vec![0.0; count];
    for edge in edges {
        diagonal[edge.from] += edge.weight;
        diagonal[edge.to] += edge.weight;
        residual[edge.from] -= edge.weight * edge.step;
        residual[edge.to] += edge.weight * edge.step;
    }

    let precondition = |residual: &[f64]| -> Vec<f64> {
        residual
            .iter()
            .zip(&diagonal)
            .map(|(value, diagonal)| {
                if *diagonal > 0.0 {
                    value / diagonal
                } else {
                    0.0
                }
            })
            .collect()
    };

    let target = dot(&residual, &precondition(&residual)) * TOLERANCE;
    add_scaled(&mut residual, -1.0, &laplacian(edges, &solution));
    let mut direction = precondition(&residual);
    let mut energy = dot(&residual, &direction);

    for _ in 0..count {
        if energy <= target {
            break;
        }

        let image = laplacian(edges, &direction);
        let step = energy / dot(&direction, &image);
        add_scaled(&mut solution, step, &direction);
        add_scaled(&mut residual, -step, &image);

        let preconditioned = precondition(&residual);
        let remaining = dot(&residual, &preconditioned);
        let ratio = remaining / energy;
        for (value, fresh) in direction.iter_mut().zip(&preconditioned) {
            *value = ratio.mul_add(*value, *fresh);
        }
        energy = remaining;
    }

    solution
}

/// Applies the weighted graph Laplacian.
fn laplacian(edges: &[Edge], values: &[f64]) -> Vec<f64> {
    let mut result = vec![0.0; values.len()];

    for edge in edges {
        let flow = edge.weight * (values[edge.to] - values[edge.from]);
        result[edge.to] += flow;
        result[edge.from] -= flow;
    }

    result
}

/// Inner product.
fn dot(left: &[f64], right: &[f64]) -> f64 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

/// Adds `scale * addend` to `target`.
fn add_scaled(target: &mut [f64], scale: f64, addend: &[f64]) {
    for (value, addend) in target.iter_mut().zip(addend) {
        *value += scale * addend;
    }
}
