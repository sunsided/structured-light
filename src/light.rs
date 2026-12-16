//! Near-field illumination of a surface point by the cells of the monitor.

use serde::{Deserialize, Serialize};

use crate::{
    geometry::{Pose, Screen, Vec3},
    num::float,
    pattern::Grid,
};

/// Distance in millimetres at which light strength is normalised to the cell area, which keeps
/// values near 1 for convenience.
const REFERENCE_DISTANCE: f64 = 400.0;

/// Everything that determines how the monitor lights the scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lighting {
    /// Shape and resolution of the monitor.
    pub screen: Screen,
    /// Placement of the monitor relative to the camera.
    pub pose: Pose,
    /// Division of the monitor into lights.
    pub grid: Grid,
    /// Exponent of the cosine falloff with viewing angle; 1 for an ideal diffuse emitter, larger
    /// for panels that dim when seen from the side.
    pub emission_exponent: f64,
    /// Relative brightness of each cell; as long as the grid has cells.
    pub gains: Vec<f64>,
}

impl Lighting {
    /// A perfectly uniform, diffusely emitting monitor.
    #[must_use]
    pub fn uniform(screen: Screen, pose: Pose, grid: Grid) -> Self {
        Self {
            screen,
            pose,
            grid,
            emission_exponent: 1.0,
            gains: vec![1.0; grid.cells()],
        }
    }
}

/// A small patch of the monitor, treated as a point source with a direction.
#[derive(Debug, Clone, Copy)]
struct Emitter {
    /// Position in the camera frame.
    position: Vec3,
    /// Unit emission direction in the camera frame.
    direction: Vec3,
}

/// The monitor's cells, each sampled as a set of point sources in the camera frame.
#[derive(Debug, Clone)]
pub struct Lights {
    /// Sources of each cell.
    cells: Vec<Vec<Emitter>>,
    /// Strength of a single source in each cell.
    strengths: Vec<f64>,
    /// See [`Lighting::emission_exponent`].
    exponent: f64,
}

impl Lights {
    /// Samples every cell with `density` by `density` point sources.
    #[must_use]
    pub fn new(lighting: &Lighting, density: usize) -> Self {
        let cells = (0..lighting.grid.cells())
            .map(|cell| emitters(lighting, cell, density))
            .collect();
        let per_source = 1.0 / float(density * density);

        Self {
            cells,
            strengths: lighting
                .gains
                .iter()
                .map(|gain| gain * per_source)
                .collect(),
            exponent: lighting.emission_exponent,
        }
    }

    /// Number of cells.
    #[must_use]
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// Whether there are no cells at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Light vector of a cell at a surface point.
    ///
    /// A diffuse surface with albedo `a` and normal `n` reflects `a * n.dot(vector)`. Sources
    /// below the horizon of `normal` are left out when it is given, which makes the product exact
    /// for partially visible cells too.
    #[must_use]
    pub fn vector(&self, cell: usize, point: &Vec3, normal: Option<&Vec3>) -> Vec3 {
        let mut total = Vec3::zeros();

        for emitter in &self.cells[cell] {
            let towards = emitter.position - point;
            if normal.is_some_and(|normal| normal.dot(&towards) <= 0.0) {
                continue;
            }

            let squared = towards.norm_squared();
            let towards = towards / squared.sqrt();
            let emission = (-emitter.direction.dot(&towards)).max(0.0);
            total += towards * (emission.powf(self.exponent) / squared);
        }

        total * (self.strengths[cell] * REFERENCE_DISTANCE * REFERENCE_DISTANCE)
    }
}

/// Samples one cell on a regular grid of patch centres.
fn emitters(lighting: &Lighting, cell: usize, density: usize) -> Vec<Emitter> {
    let area = lighting.grid.area(cell);
    let rotation = lighting.pose.matrix();

    (0..density * density)
        .map(|sample| {
            let across = (float(sample % density) + 0.5) / float(density);
            let down = (float(sample / density) + 0.5) / float(density);
            let (position, direction) = lighting.screen.surface(
                across.mul_add(area.width, area.left),
                down.mul_add(area.height, area.top),
            );

            Emitter {
                position: lighting.pose.point(&position),
                direction: rotation * direction,
            }
        })
        .collect()
}
