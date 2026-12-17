//! Renders captures of known shapes, so that solvers can be checked without hardware.
//!
//! The renderer deliberately uses a finer light model than the solvers and degrades its images
//! the way a webcam does: lens distortion, response curve, limited video range, noise and 8-bit
//! quantisation.

pub mod board;

use crate::{
    capture::{Info, Set},
    geometry::{Intrinsics, Pose, Screen, Vec3},
    light::{Lighting, Lights},
    num::{float, level8, single},
    parallel,
    pattern::{Grid, Pattern, photometric_sequence},
    radiometry::Response,
    raster::Raster,
};

/// Point sources per cell and axis; finer than what the solvers use.
const LIGHT_DENSITY: usize = 6;
/// Standard deviation of the sensor noise in camera levels.
const NOISE: f64 = 1.0;
/// Frames averaged per pattern.
const FRAMES: usize = 8;
/// Linear light of the brightest pixel in the capture.
const PEAK: f64 = 0.8;

/// A shape whose surface is known exactly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scene {
    /// A matte sphere of 40 mm radius, centred 440 mm in front of the camera.
    Sphere,
    /// A gently undulating disc of 60 mm radius around a depth of 400 mm, with a two-tone albedo.
    Relief,
}

/// A visible point of a [`Scene`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// Position in the camera frame.
    pub point: Vec3,
    /// Outward unit normal in the camera frame.
    pub normal: Vec3,
    /// Share of light reflected, from 0 to 1.
    pub albedo: f64,
}

impl Scene {
    /// All scenes, for listing them to the user.
    pub const ALL: [Self; 2] = [Self::Sphere, Self::Relief];

    /// Sphere radius in millimetres.
    pub const SPHERE_RADIUS: f64 = 40.0;
    /// Sphere centre in the camera frame.
    pub const SPHERE_CENTRE: Vec3 = Vec3::new(0.0, 0.0, 440.0);
    /// Radius of the relief disc in millimetres.
    const RELIEF_RADIUS: f64 = 60.0;

    /// Name used on the command line.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Sphere => "sphere",
            Self::Relief => "relief",
        }
    }

    /// First surface point along a ray from the camera, or `None` if it misses.
    ///
    /// `ray` must have a z component of 1, as returned by [`Intrinsics::ray`].
    #[must_use]
    pub fn hit(self, ray: &Vec3) -> Option<Hit> {
        match self {
            Self::Sphere => hit_sphere(ray),
            Self::Relief => hit_relief(ray),
        }
    }
}

/// Intersects a ray with the sphere.
fn hit_sphere(ray: &Vec3) -> Option<Hit> {
    let centre = Scene::SPHERE_CENTRE;
    let squared = ray.norm_squared();
    let along = ray.dot(&centre) / squared;
    let missing = centre.norm_squared() - Scene::SPHERE_RADIUS.powi(2);
    let depth = along - along.mul_add(along, -missing / squared).max(-1.0).sqrt();

    if depth.is_nan() {
        return None;
    }

    let point = ray * depth;

    Some(Hit {
        point,
        normal: (point - centre) / Scene::SPHERE_RADIUS,
        albedo: 0.8,
    })
}

/// Intersects a ray with the undulating disc by fixed-point iteration on the depth.
///
/// The slopes are gentle enough that the iteration contracts and nothing is hidden.
fn hit_relief(ray: &Vec3) -> Option<Hit> {
    /// Amplitude of the undulation in millimetres.
    const AMPLITUDE: f64 = 4.0;
    /// Angular frequency of the undulation per millimetre.
    const FREQUENCY: f64 = 0.1;

    let mut depth = 400.0;
    for _ in 0..40 {
        let (x, y) = (ray.x * depth, ray.y * depth);
        depth = AMPLITUDE.mul_add((FREQUENCY * x).sin() * (FREQUENCY * y).cos(), 400.0);
    }

    let point = ray * depth;
    if point.xy().norm() > Scene::RELIEF_RADIUS {
        return None;
    }

    let (sin_x, cos_x) = (FREQUENCY * point.x).sin_cos();
    let (sin_y, cos_y) = (FREQUENCY * point.y).sin_cos();
    let slope = AMPLITUDE * FREQUENCY;
    let normal = Vec3::new(slope * cos_x * cos_y, -slope * sin_x * sin_y, -1.0).normalize();

    Some(Hit {
        point,
        normal,
        albedo: if point.x < 0.0 { 0.8 } else { 0.4 },
    })
}

/// The simulated setup: a distorting 720p webcam on top of the ultrawide, pitched down a little.
#[must_use]
pub fn setup(seed_distance: f64) -> Info {
    let camera = Intrinsics {
        k1: -0.08,
        k2: 0.02,
        ..Intrinsics::nominal(1280, 720, 60.0)
    };
    let pose = Pose::pitched(Vec3::new(5.0, 190.0, 10.0), 20.0);

    Info {
        seed_distance,
        patterns: photometric_sequence(Grid::DEFAULT),
        camera,
        response: Response::nominal(),
        lighting: Lighting {
            emission_exponent: 1.5,
            ..Lighting::uniform(Screen::ultrawide(), pose, Grid::DEFAULT)
        },
    }
}

/// Renders a complete photometric stereo capture of `scene` under the default light grid.
#[must_use]
pub fn render(scene: Scene) -> Set {
    render_with(scene, Grid::DEFAULT)
}

/// Renders a complete photometric stereo capture of `scene` under the given light grid.
#[must_use]
pub fn render_with(scene: Scene, grid: Grid) -> Set {
    let mut info = setup(400.0);
    info.patterns = photometric_sequence(grid);
    info.lighting.grid = grid;
    info.lighting.gains = vec![1.0; grid.cells()];
    let hits = visible(scene, &info.camera);
    let lights = Lights::new(&info.lighting, LIGHT_DENSITY);
    let light = parallel::map(info.patterns.len(), |image| {
        shade(&hits, &lights, info.patterns[image])
    });

    let brightest = light.iter().flatten().copied().fold(0.0, f64::max);
    let images = parallel::map(light.len(), |image| {
        let mut noise = Noise::new(image);
        expose(&light[image], PEAK / brightest, &info, &mut noise)
    });

    info.seed_distance = seed_distance(&hits, info.camera.width);
    Set { info, images }
}

/// Depth where the true seed lies: the surface point nearest to the centroid of the silhouette.
fn seed_distance(hits: &[Option<Hit>], width: usize) -> f64 {
    let mask: Vec<bool> = hits.iter().map(Option::is_some).collect();
    let centre = crate::integrate::central_pixel(&mask, width);

    centre
        .and_then(|pixel| hits[pixel])
        .map_or(400.0, |hit| hit.point.z)
}

/// Casts one ray per pixel of the distorting camera.
#[must_use]
pub fn visible(scene: Scene, camera: &Intrinsics) -> Vec<Option<Hit>> {
    (0..camera.width * camera.height)
        .map(|pixel| {
            let (column, row) = (pixel % camera.width, pixel / camera.width);
            scene.hit(&camera.ray(float(column), float(row)))
        })
        .collect()
}

/// Reflected light per pixel under one pattern, in arbitrary linear units.
fn shade(hits: &[Option<Hit>], lights: &Lights, pattern: Pattern) -> Vec<f64> {
    let cells = match pattern {
        Pattern::White => 0..lights.len(),
        Pattern::Cell(cell) => cell..cell + 1,
        // Calibration patterns are not simulated; they light nothing, like black.
        _ => 0..0,
    };

    hits.iter()
        .map(|hit| {
            hit.map_or(0.0, |hit| {
                cells
                    .clone()
                    .map(|cell| lights.vector(cell, &hit.point, Some(&hit.normal)))
                    .map(|vector| hit.albedo * hit.normal.dot(&vector))
                    .sum()
            })
        })
        .collect()
}

/// Turns linear light into the average of several noisy 8-bit frames.
fn expose(light: &[f64], gain: f64, info: &Info, noise: &mut Noise) -> Raster {
    let data = light
        .iter()
        .map(|&light| {
            let level = info.response.encode(light * gain);
            let total: f64 = (0..FRAMES)
                .map(|_| f64::from(level8(NOISE.mul_add(noise.next(), level))))
                .sum();
            single(total / float(FRAMES))
        })
        .collect();

    Raster {
        width: info.camera.width,
        height: info.camera.height,
        data,
    }
}

/// Small deterministic generator of normally distributed noise, so that tests are repeatable.
struct Noise {
    /// State of the xorshift generator; never zero.
    state: u64,
}

impl Noise {
    /// Starts the sequence for the image at `index`; every image gets its own.
    fn new(index: usize) -> Self {
        /// Spreads small consecutive indices over the whole state.
        const MIX: u64 = 0x9E37_79B9_7F4A_7C15;

        Self {
            state: (index as u64 + 1).wrapping_mul(MIX),
        }
    }

    /// Next uniform value from 0 to 1.
    fn uniform(&mut self) -> f64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;

        let bits = u32::try_from(self.state >> 32).expect("32 bits remain after the shift");
        f64::from(bits) / f64::from(u32::MAX)
    }

    /// Next value with zero mean and, nearly, unit variance: the sum of twelve uniform values.
    fn next(&mut self) -> f64 {
        (0..12).map(|_| self.uniform()).sum::<f64>() - 6.0
    }
}
