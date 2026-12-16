//! Photometric stereo: surface normals from shading under known lights.
//!
//! ```mermaid
//! flowchart LR
//!     A[Capture] --> B[Linear light minus black]
//!     B --> C[Object mask]
//!     C --> D[Normals and albedo]
//!     D --> E[Depth]
//!     E -- better light vectors --> D
//!     E --> F[Reconstruction]
//! ```
//!
//! The first round treats all pixels as if they sat at one point in front of the camera. Every
//! further round computes the light vectors at the surface found so far, which accounts for the
//! monitor being as close as the object is large.

use std::sync::atomic::{AtomicBool, Ordering};

use nalgebra::Matrix3;

use crate::{
    capture::Set,
    error::{Error, Result},
    geometry::{Intrinsics, Vec3},
    integrate,
    light::Lights,
    num::{float, single},
    parallel,
    pattern::Pattern,
    radiometry::Response,
    raster::{Raster, largest_region, undistortion},
};

/// Point sources per cell and axis.
const LIGHT_DENSITY: usize = 3;
/// Reweighting rounds of the robust fit.
const ROBUST_ROUNDS: usize = 6;
/// Residual, in standard deviations, beyond which the robust fit discounts a sample.
const HUBER_THRESHOLD: f64 = 1.345;
/// Smallest share of a pixel's brightest sample that still counts as lit in the first round.
const SHADOW_SHARE: f64 = 0.05;
/// Fewest lit samples for a normal; three is the mathematical minimum, the fourth detects errors.
const MIN_SAMPLES: usize = 4;

/// Choices the user can make when solving.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// Share of the object's typical brightness below which a pixel is background, from 0 to 1.
    pub mask_threshold: f64,
    /// Near-field refinement rounds; 0 assumes distant lights.
    pub refinements: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mask_threshold: 0.15,
            refinements: 3,
        }
    }
}

/// The reconstructed surface, on the pixel grid of an ideal lens.
#[derive(Debug, Clone)]
pub struct Reconstruction {
    /// The undistorted camera in whose pixels the maps are expressed.
    pub camera: Intrinsics,
    /// Whether each pixel belongs to the object; all maps are zero elsewhere.
    pub mask: Vec<bool>,
    /// Outward unit normals in the camera frame.
    pub normals: Vec<Vec3>,
    /// Reflectance, scaled so that the brightest parts are near 1.
    pub albedo: Raster,
    /// Distance along the optical axis in millimetres.
    pub depth: Raster,
    /// Root mean square misfit of the shading, relative to the pixel's brightness.
    pub residual: Raster,
}

impl Reconstruction {
    /// Surface point seen at a pixel, or `None` outside the object.
    #[must_use]
    pub fn point(&self, pixel: usize) -> Option<Vec3> {
        self.mask[pixel].then(|| {
            let (column, row) = (pixel % self.camera.width, pixel / self.camera.width);
            self.camera.ray(float(column), float(row)) * f64::from(self.depth.data[pixel])
        })
    }
}

/// Lit images in linear light, with everything that does not come from the monitor removed.
struct Samples {
    /// Cell shown in each image.
    cells: Vec<usize>,
    /// Linear light per image and pixel; NaN where the camera clipped.
    light: Vec<Vec<f64>>,
}

/// Normal and reflectance of one pixel, with the misfit.
#[derive(Clone, Copy)]
struct Fit {
    /// Outward unit normal.
    normal: Vec3,
    /// Reflectance in the units of the light vectors.
    albedo: f64,
    /// Root mean square residual divided by the brightest sample.
    residual: f64,
}

/// Reports progress from 0 to 1 while solving.
pub type Progress<'a> = &'a dyn Fn(f64);

/// Reconstructs the object in a photometric stereo capture.
///
/// # Errors
///
/// Returns [`Error::Unsolvable`] if the capture lacks a black reference or enough lit images, or
/// shows no object, and [`Error::Cancelled`] once `cancel` is set.
pub fn solve(
    set: &Set,
    settings: &Settings,
    cancel: &AtomicBool,
    progress: Progress,
) -> Result<Reconstruction> {
    let samples = samples(set)?;
    let camera = set.info.camera.ideal();
    let mask = object_mask(&samples, camera.width, settings.mask_threshold);
    let seed = integrate::central_pixel(&mask, camera.width).ok_or_else(|| {
        Error::Unsolvable("no object found: every image is as dark as the reference".to_owned())
    })?;

    let lights = Lights::new(&set.info.lighting, LIGHT_DENSITY);
    let rounds = settings.refinements + 1;
    let distance = set.info.seed_distance;
    let mut fits = vec![None; mask.len()];
    let mut depth = Vec::new();

    for round in 0..rounds {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }

        fits = parallel::map(mask.len(), |pixel| {
            mask[pixel].then(|| {
                let point = position(&camera, &depth, pixel, distance);
                fit(&samples, &lights, pixel, &point, fits[pixel])
            })?
        });
        let normals = filled_normals(&fits);
        depth = integrate::depth(&normals, &mask, &camera, (seed, distance), &depth);
        progress(float(round + 1) / float(rounds));
    }

    Ok(assemble(camera, &mask, &fits, &depth))
}

/// Best guess of the surface position at a pixel: from `depth` if known, else a common point.
fn position(camera: &Intrinsics, depth: &[f64], pixel: usize, distance: f64) -> Vec3 {
    let Some(depth) = depth.get(pixel) else {
        return Vec3::new(0.0, 0.0, distance);
    };

    camera.ray(float(pixel % camera.width), float(pixel / camera.width)) * *depth
}

/// Linearises, undistorts and subtracts the black reference.
fn samples(set: &Set) -> Result<Samples> {
    let map = undistortion(&set.info.camera);
    let mut linear = parallel::map(set.images.len(), |image| {
        linearise(&set.images[image], &set.info.response).resample(&map)
    });

    let black = mean_black(&set.info.patterns, &linear);
    let cells: Vec<(usize, usize)> = set
        .info
        .patterns
        .iter()
        .enumerate()
        .filter_map(|(image, pattern)| match pattern {
            Pattern::Cell(cell) => Some((image, *cell)),
            Pattern::Black | Pattern::White => None,
        })
        .collect();

    let (Some(black), true) = (black, cells.len() >= MIN_SAMPLES) else {
        return Err(Error::Unsolvable(format!(
            "a black reference and at least {MIN_SAMPLES} lit images are needed"
        )));
    };

    for image in &mut linear {
        for (value, black) in image.data.iter_mut().zip(&black) {
            *value -= black;
        }
    }

    Ok(Samples {
        light: cells
            .iter()
            .map(|&(image, _)| linear[image].data.iter().copied().map(f64::from).collect())
            .collect(),
        cells: cells.into_iter().map(|(_, cell)| cell).collect(),
    })
}

/// Converts camera levels to linear light, marking clipped pixels as NaN.
fn linearise(image: &Raster, response: &Response) -> Raster {
    let convert = |&level: &f32| {
        let level = f64::from(level);
        if response.is_clipped(level) {
            f32::NAN
        } else {
            single(response.decode(level))
        }
    };

    Raster {
        data: image.data.iter().map(convert).collect(),
        ..*image
    }
}

/// Averages all black references, or returns `None` if there are none.
fn mean_black(patterns: &[Pattern], images: &[Raster]) -> Option<Vec<f32>> {
    let blacks: Vec<&Raster> = patterns
        .iter()
        .zip(images)
        .filter(|(pattern, _)| **pattern == Pattern::Black)
        .map(|(_, image)| image)
        .collect();
    let share = single(1.0 / float(blacks.len()));
    let pixels = blacks.first()?.data.len();

    Some(
        (0..pixels)
            .map(|pixel| blacks.iter().map(|image| image.data[pixel] * share).sum())
            .collect(),
    )
}

/// Finds the object: the largest region that is clearly lit by the monitor.
fn object_mask(samples: &Samples, width: usize, threshold: f64) -> Vec<bool> {
    /// Light below this is indistinguishable from noise.
    const NOISE_FLOOR: f64 = 0.01;

    let pixels = samples.light[0].len();
    let brightness: Vec<f64> = (0..pixels)
        .map(|pixel| {
            samples
                .light
                .iter()
                .map(|image| image[pixel])
                .fold(0.0, f64::max)
        })
        .collect();

    let mut lit: Vec<f64> = brightness
        .iter()
        .copied()
        .filter(|&value| value > NOISE_FLOOR)
        .collect();
    lit.sort_by(f64::total_cmp);
    let typical = lit.get(lit.len() / 2).copied().unwrap_or(f64::INFINITY);
    let limit = (typical * threshold).max(NOISE_FLOOR);

    let mask: Vec<bool> = brightness.iter().map(|&value| value > limit).collect();
    largest_region(&mask, width)
}

/// Fits normal and albedo of one pixel, or `None` if too few lights reach it.
///
/// `previous` is the result of the last round. It tells which parts of the monitor lie below the
/// surface's horizon.
fn fit(
    samples: &Samples,
    lights: &Lights,
    pixel: usize,
    point: &Vec3,
    previous: Option<Fit>,
) -> Option<Fit> {
    let brightest = samples
        .light
        .iter()
        .map(|image| image[pixel])
        .fold(0.0, f64::max);
    let normal = previous.map(|fit| fit.normal);

    let usable: Vec<(Vec3, f64)> = samples
        .cells
        .iter()
        .zip(&samples.light)
        .map(|(&cell, image)| (lights.vector(cell, point, normal.as_ref()), image[pixel]))
        .filter(|(vector, value)| value.is_finite() && *vector != Vec3::zeros())
        .filter(|(_, value)| *value > SHADOW_SHARE * brightest)
        .collect();

    if usable.len() < MIN_SAMPLES {
        return None;
    }

    let scaled = robust_fit(&usable)?;
    let albedo = scaled.norm();
    let squares: f64 = usable
        .iter()
        .map(|(vector, value)| (scaled.dot(vector) - value).powi(2))
        .sum();

    (albedo > 0.0).then(|| Fit {
        normal: scaled / albedo,
        albedo,
        residual: (squares / float(usable.len())).sqrt() / brightest,
    })
}

/// Solves `vector . x = value` in the least squares sense while discounting outliers, such as
/// highlights and cast shadows.
fn robust_fit(samples: &[(Vec3, f64)]) -> Option<Vec3> {
    let mut weights = vec![1.0; samples.len()];
    let mut solution = Vec3::zeros();

    for _ in 0..ROBUST_ROUNDS {
        let mut system = Matrix3::zeros();
        let mut target = Vec3::zeros();
        for ((vector, value), weight) in samples.iter().zip(&weights) {
            system += vector * vector.transpose() * *weight;
            target += vector * (value * weight);
        }
        solution = system.cholesky()?.solve(&target);

        let errors: Vec<f64> = samples
            .iter()
            .map(|(vector, value)| (solution.dot(vector) - value).abs())
            .collect();
        let limit = HUBER_THRESHOLD * spread(&errors);
        for (weight, error) in weights.iter_mut().zip(&errors) {
            *weight = if *error <= limit { 1.0 } else { limit / error };
        }
    }

    Some(solution)
}

/// Robust standard deviation estimate from absolute errors, kept above zero.
fn spread(errors: &[f64]) -> f64 {
    /// Ratio between standard deviation and median absolute error for normal noise.
    const NORMAL_RATIO: f64 = 1.4826;

    let mut sorted = errors.to_vec();
    sorted.sort_by(f64::total_cmp);

    (NORMAL_RATIO * sorted[sorted.len() / 2]).max(1e-9)
}

/// Normals for the integrator; pixels without a fit face the camera.
fn filled_normals(fits: &[Option<Fit>]) -> Vec<Vec3> {
    fits.iter()
        .map(|fit| fit.map_or(-Vec3::z(), |fit| fit.normal))
        .collect()
}

/// Packs the per-pixel results into maps and normalises the albedo.
fn assemble(
    camera: Intrinsics,
    mask: &[bool],
    fits: &[Option<Fit>],
    depth: &[f64],
) -> Reconstruction {
    let mut albedos: Vec<f64> = fits.iter().flatten().map(|fit| fit.albedo).collect();
    albedos.sort_by(f64::total_cmp);
    let bright = albedos
        .get(albedos.len() * 95 / 100)
        .copied()
        .unwrap_or(1.0);

    let map = |value: &dyn Fn(&Fit) -> f64| Raster {
        width: camera.width,
        height: camera.height,
        data: fits
            .iter()
            .map(|fit| fit.as_ref().map_or(0.0, |fit| single(value(fit))))
            .collect(),
    };

    Reconstruction {
        camera,
        mask: mask
            .iter()
            .zip(fits)
            .map(|(&inside, fit)| inside && fit.is_some())
            .collect(),
        normals: fits
            .iter()
            .map(|fit| fit.map_or(Vec3::zeros(), |fit| fit.normal))
            .collect(),
        albedo: map(&|fit| fit.albedo / bright),
        residual: map(&|fit| fit.residual),
        depth: Raster {
            width: camera.width,
            height: camera.height,
            data: fits
                .iter()
                .zip(depth)
                .map(|(fit, &depth)| if fit.is_some() { single(depth) } else { 0.0 })
                .collect(),
        },
    }
}
