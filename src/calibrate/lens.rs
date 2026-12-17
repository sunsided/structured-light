//! Lens calibration from views of a checkerboard drawn on a flat monitor.
//!
//! The method is Zhang's: a homography per view gives a closed-form first guess of the focal
//! lengths and principal point, then [`lm::minimise`] refines them together with the radial
//! distortion and the pose of every view, using [`Intrinsics::project`] so that calibration and
//! solvers share one camera model.
//!
//! ```mermaid
//! flowchart LR
//!     frame[Camera image] --> detect[Detect corners]
//!     detect --> steady{Same as previous image?}
//!     steady -- no --> frame
//!     steady -- yes --> novel{New angle or place?}
//!     novel -- no --> frame
//!     novel -- yes --> views[Collected views]
//!     views --> zhang[Closed-form guess] --> refine[Refine with distortion]
//! ```

use calib_targets_chessboard::{
    ChessboardDetector, ChessboardParams, GrayImageView, default_chess_config, detect_corner_frame,
};
use nalgebra::{DMatrix, DVector, Matrix3, Rotation3, Vector2, Vector3};
use serde::{Deserialize, Serialize};

use super::lm;
use crate::{
    capture::rig::Rig,
    error::{Error, Result},
    geometry::{Intrinsics, Vec3},
    num::float,
    pattern::Pattern,
};

/// Squares across the board.
pub const COLUMNS: usize = 12;
/// Squares down the board.
pub const ROWS: usize = 7;
/// Views needed before solving.
pub const VIEWS: usize = 12;
/// Share of the window height above the caption.
const BOARD_SHARE: f64 = 0.85;
/// Smallest number of corners for a view to count.
const MIN_CORNERS: usize = 30;
/// Largest mean movement of the corners between two images that still counts as still, in pixels.
///
/// Sensor noise alone moves detected corners by a few hundredths of a pixel; the rest of the
/// margin allows for a hand that holds the camera as still as it can.
const STILL: f64 = 1.0;
/// Largest root mean square error of a calibration worth keeping, in pixels.
const ACCEPTABLE_RMS: f64 = 0.5;
/// Tilt, in degrees, that at least one view must reach about each axis.
const TILT: f64 = 15.0;
/// Field of view assumed while no calibration exists, in degrees.
const NOMINAL_FIELD_OF_VIEW: f64 = 67.0;

/// Where the board sits in a window, in the window's units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// Left edge of the board.
    pub left: f64,
    /// Upper edge of the board.
    pub top: f64,
    /// Edge length of one square.
    pub square: f64,
    /// Upper edge of the caption below the board.
    pub caption: f64,
}

/// Places the board in a window of the given size, leaving a white margin of at least one square
/// around it and room for a caption below.
///
/// The units are arbitrary: points to draw the board, millimetres to know its true size.
#[must_use]
pub fn layout(width: f64, height: f64) -> Layout {
    let usable = height * BOARD_SHARE;
    let square = (width / float(COLUMNS + 2)).min(usable / float(ROWS + 2));

    Layout {
        left: (width - square * float(COLUMNS)) / 2.0,
        top: (usable - square * float(ROWS)) / 2.0,
        square,
        caption: usable,
    }
}

/// The corners found in one image.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    /// Corner positions on the board in millimetres, paired with their pixel positions.
    pub corners: Vec<(Vector2<f64>, Vector2<f64>)>,
}

impl View {
    /// Mean pixel distance between corners of the same label, or `None` if fewer than half the
    /// corners share a label, as after a change of the detector's labelling.
    fn movement(&self, other: &Self) -> Option<f64> {
        let shared: Vec<f64> = self
            .corners
            .iter()
            .filter_map(|(board, pixel)| {
                let (_, other_pixel) = other.corners.iter().find(|(known, _)| known == board)?;
                Some((pixel - other_pixel).norm())
            })
            .collect();

        (2 * shared.len() >= self.corners.len().max(other.corners.len()))
            .then(|| shared.iter().sum::<f64>() / float(shared.len()))
    }

    /// Centre of the corners in pixels.
    fn centre(&self) -> Vector2<f64> {
        self.corners
            .iter()
            .map(|(_, pixel)| pixel)
            .sum::<Vector2<f64>>()
            / float(self.corners.len())
    }
}

/// Finds the board's inner corners in an 8-bit image, or returns `None` if too few are visible.
///
/// `square` is the edge length of one square in millimetres.
#[must_use]
pub fn detect(luma: &[u8], width: usize, height: usize, square: f64) -> Option<View> {
    let image = GrayImageView {
        width,
        height,
        data: luma,
    };
    let frame = detect_corner_frame(&image, &default_chess_config());
    let detection = ChessboardDetector::new(ChessboardParams::default())
        .ok()?
        .detect(&frame.corners)?;

    let mut corners: Vec<_> = detection
        .corners
        .iter()
        .map(|corner| {
            let board = Vector2::new(f64::from(corner.grid.u), f64::from(corner.grid.v)) * square;
            let pixel = Vector2::new(f64::from(corner.position.x), f64::from(corner.position.y));
            (board, pixel)
        })
        .collect();
    corners.sort_by(|a, b| a.0.x.total_cmp(&b.0.x).then(a.0.y.total_cmp(&b.0.y)));

    (corners.len() >= MIN_CORNERS).then_some(View { corners })
}

/// What happened to an image offered to a [`Collection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The board moved since the previous image.
    Moving,
    /// The view is too much like one already collected.
    Similar,
    /// The view was added.
    Added,
}

/// Rough geometry of a collected view, to judge whether a new one adds information.
#[derive(Debug, Clone, Copy)]
struct Summary {
    /// Board normal in the camera frame, pointing towards the camera.
    normal: Vec3,
    /// Centre of the corners in pixels.
    centre: Vector2<f64>,
    /// Apparent size: mean distance of the corners from their centre, in pixels.
    size: f64,
}

/// Views collected so far, with the means to tell when they suffice.
#[derive(Debug, Clone)]
pub struct Collection {
    /// Image width in pixels.
    width: usize,
    /// Image height in pixels.
    height: usize,
    /// The previous image's corners, to detect movement.
    previous: Option<View>,
    /// Accepted views.
    views: Vec<View>,
    /// Geometry of each accepted view.
    summaries: Vec<Summary>,
}

impl Collection {
    /// Starts an empty collection for images of the given size.
    #[must_use]
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            previous: None,
            views: Vec::new(),
            summaries: Vec::new(),
        }
    }

    /// The accepted views.
    #[must_use]
    pub fn views(&self) -> &[View] {
        &self.views
    }

    /// Adds `view` if the board stands still and is seen from a new angle or place.
    pub fn consider(&mut self, view: View) -> Verdict {
        let is_still = self
            .previous
            .as_ref()
            .and_then(|previous| previous.movement(&view))
            .is_some_and(|movement| movement < STILL);
        self.previous = Some(view.clone());
        if !is_still {
            return Verdict::Moving;
        }

        let Some(summary) = self.summarise(&view) else {
            return Verdict::Similar;
        };
        if !self
            .summaries
            .iter()
            .all(|known| differs(known, &summary, self.width))
        {
            return Verdict::Similar;
        }

        self.views.push(view);
        self.summaries.push(summary);
        Verdict::Added
    }

    /// Estimates the geometry of a view with a nominal lens.
    fn summarise(&self, view: &View) -> Option<Summary> {
        let camera = Intrinsics::nominal(self.width, self.height, NOMINAL_FIELD_OF_VIEW);
        let (rotation, _) = pose(&camera, &homography(view)?)?;
        let normal = rotation * Vec3::z();
        let centre = view.centre();
        let size = view
            .corners
            .iter()
            .map(|(_, pixel)| (pixel - centre).norm())
            .sum::<f64>()
            / float(view.corners.len());

        Some(Summary {
            normal: if normal.z > 0.0 { -normal } else { normal },
            centre,
            size,
        })
    }

    /// What the user should do next, or `None` once the views suffice.
    #[must_use]
    pub fn advice(&self) -> Option<&'static str> {
        let tilt = |axis: fn(&Vec3) -> f64| {
            self.summaries
                .iter()
                .map(|summary| {
                    axis(&summary.normal)
                        .atan2(-summary.normal.z)
                        .to_degrees()
                        .abs()
                })
                .fold(0.0, f64::max)
        };

        if tilt(|normal| normal.x) < TILT {
            Some("Turn the camera to the left or right by about 20 degrees")
        } else if tilt(|normal| normal.y) < TILT {
            Some("Tilt the camera up or down by about 20 degrees")
        } else if self.views.len() < VIEWS {
            Some("Hold still at a new angle or in another part of the image")
        } else {
            None
        }
    }
}

/// Whether two views differ enough in angle, place or size to both be useful.
fn differs(known: &Summary, new: &Summary, width: usize) -> bool {
    /// Smallest angle between board normals, in degrees.
    const ANGLE: f64 = 8.0;
    /// Smallest shift, as a share of the image width.
    const SHIFT: f64 = 0.12;
    /// Smallest change of apparent size.
    const SCALE: f64 = 1.25;

    let angle = known.normal.angle(&new.normal).to_degrees();
    let shift = (known.centre - new.centre).norm() / float(width);
    let scale = (known.size / new.size).max(new.size / known.size);

    angle > ANGLE || shift > SHIFT || scale > SCALE
}

/// Shows the board and collects views until they suffice.
///
/// The camera sets its own exposure meanwhile, because the board is far brighter than anything
/// the monitor lights. `caption` receives what the user should do next, `progress` the share of
/// views collected.
///
/// # Errors
///
/// Passes on failures of the rig, including cancellation by the user.
pub fn collect(
    rig: &mut impl Rig,
    square: f64,
    caption: &dyn Fn(&str),
    progress: &dyn Fn(f64),
) -> Result<Vec<View>> {
    rig.set_automatic_exposure(true);
    let views = collect_views(rig, square, caption, progress);
    // Back to manual exposure on every path; later steps set a time again.
    rig.set_automatic_exposure(false);

    views
}

/// The loop of [`collect`], while the camera exposes automatically.
fn collect_views(
    rig: &mut impl Rig,
    square: f64,
    caption: &dyn Fn(&str),
    progress: &dyn Fn(f64),
) -> Result<Vec<View>> {
    let mut after = rig.show(Pattern::Board)?;
    let mut collection: Option<Collection> = None;

    let views = loop {
        let frame = rig.frame(after)?;
        after = frame.at;
        let height = frame.luma.len() / frame.width.max(1);
        let collection = collection.get_or_insert_with(|| Collection::new(frame.width, height));

        let verdict =
            detect(&frame.luma, frame.width, height, square).map(|view| collection.consider(view));
        let count = collection.views().len();
        progress(float(count.min(VIEWS)) / float(VIEWS));

        let Some(advice) = collection.advice() else {
            break collection.views().to_vec();
        };
        caption(&format!(
            "{count} of {VIEWS} views · {}",
            hint(verdict).unwrap_or(advice)
        ));
    };

    Ok(views)
}

/// What to say about the latest image, if it was not useful.
fn hint(verdict: Option<Verdict>) -> Option<&'static str> {
    match verdict {
        None => Some("Board not found: show all of it, without reflections"),
        Some(Verdict::Moving) => Some("Hold still"),
        Some(Verdict::Similar) => Some("Got this one: change the angle or position"),
        Some(Verdict::Added) => None,
    }
}

/// A calibrated lens.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Lens {
    /// The camera model.
    pub camera: Intrinsics,
    /// Root mean square distance between detected and predicted corners, in pixels.
    pub rms: f64,
    /// Number of views used.
    pub views: usize,
}

/// Calibrates a camera of the given image size from views of the board.
///
/// # Errors
///
/// Returns [`Error::Unsolvable`] if there are fewer than three views or they do not determine
/// the lens.
pub fn solve(views: &[View], width: usize, height: usize) -> Result<Lens> {
    if views.len() < 3 {
        return Err(Error::Unsolvable(
            "at least three views are needed".to_owned(),
        ));
    }

    let homographies: Vec<_> = views
        .iter()
        .map(homography)
        .collect::<Option<_>>()
        .ok_or_else(|| Error::Unsolvable("a view has its corners on a line".to_owned()))?;
    let guess = closed_form(&homographies, width, height)
        .unwrap_or_else(|| Intrinsics::nominal(width, height, NOMINAL_FIELD_OF_VIEW));
    let start = starting_parameters(&guess, &homographies)
        .ok_or_else(|| Error::Unsolvable("a view lies behind the camera".to_owned()))?;

    let fit = lm::minimise(start, |parameters| {
        residuals(parameters, views, width, height)
    });
    let camera = intrinsics(&fit.parameters, width, height);
    if !(camera.fx > 0.0 && camera.fy > 0.0) {
        return Err(Error::Unsolvable(
            "the views do not determine the lens".to_owned(),
        ));
    }

    let rms = fit.rms * std::f64::consts::SQRT_2;
    if rms > ACCEPTABLE_RMS {
        return Err(Error::Unsolvable(format!(
            "the views disagree by {rms:.2} px: hold the camera still at every pause"
        )));
    }

    Ok(Lens {
        camera,
        rms,
        views: views.len(),
    })
}

/// Parameter vector: lens, then rotation and translation of every view.
fn starting_parameters(guess: &Intrinsics, homographies: &[Matrix3<f64>]) -> Option<DVector<f64>> {
    let mut parameters = vec![guess.fx, guess.fy, guess.cx, guess.cy, 0.0, 0.0];

    for homography in homographies {
        let (rotation, translation) = pose(guess, homography)?;
        parameters.extend(rotation.scaled_axis().iter());
        parameters.extend(translation.iter());
    }

    Some(DVector::from_vec(parameters))
}

/// The lens described by the first six parameters.
fn intrinsics(parameters: &DVector<f64>, width: usize, height: usize) -> Intrinsics {
    Intrinsics {
        width,
        height,
        fx: parameters[0],
        fy: parameters[1],
        cx: parameters[2],
        cy: parameters[3],
        k1: parameters[4],
        k2: parameters[5],
    }
}

/// Differences between predicted and detected corners, two per corner.
fn residuals(
    parameters: &DVector<f64>,
    views: &[View],
    width: usize,
    height: usize,
) -> DVector<f64> {
    let camera = intrinsics(parameters, width, height);
    let mut residuals = Vec::new();

    for (index, view) in views.iter().enumerate() {
        let base = 6 + 6 * index;
        let rotation = Rotation3::new(Vec3::new(
            parameters[base],
            parameters[base + 1],
            parameters[base + 2],
        ));
        let translation = Vec3::new(
            parameters[base + 3],
            parameters[base + 4],
            parameters[base + 5],
        );

        for (board, pixel) in &view.corners {
            let point = rotation * Vec3::new(board.x, board.y, 0.0) + translation;
            let predicted = camera.project(&point);
            residuals.extend([predicted.x - pixel.x, predicted.y - pixel.y]);
        }
    }

    DVector::from_vec(residuals)
}

/// Unit vector that minimises `|matrix * x|`: the eigenvector of the smallest eigenvalue of
/// `matrixᵀ matrix`.
fn null_vector(matrix: &DMatrix<f64>) -> DVector<f64> {
    let eigen = matrix.tr_mul(matrix).symmetric_eigen();
    let smallest = eigen.eigenvalues.imin();

    eigen.eigenvectors.column(smallest).into_owned()
}

/// Similarity that moves points to their centroid and scales them to a mean distance of √2.
fn normalisation(points: impl Iterator<Item = Vector2<f64>> + Clone) -> Matrix3<f64> {
    let count = float(points.clone().count());
    let centre = points.clone().sum::<Vector2<f64>>() / count;
    let spread = points.map(|point| (point - centre).norm()).sum::<f64>() / count;
    let scale = std::f64::consts::SQRT_2 / spread.max(f64::EPSILON);

    Matrix3::new(
        scale,
        0.0,
        -scale * centre.x, //
        0.0,
        scale,
        -scale * centre.y, //
        0.0,
        0.0,
        1.0,
    )
}

/// Homography from board millimetres to pixels by the normalised direct linear transform.
fn homography(view: &View) -> Option<Matrix3<f64>> {
    let board = normalisation(view.corners.iter().map(|(board, _)| *board));
    let image = normalisation(view.corners.iter().map(|(_, pixel)| *pixel));
    let apply = |matrix: &Matrix3<f64>, point: &Vector2<f64>| {
        let mapped = matrix * Vector3::new(point.x, point.y, 1.0);
        (mapped.x, mapped.y)
    };

    let mut rows = DMatrix::zeros(2 * view.corners.len(), 9);
    for (index, (from, to)) in view.corners.iter().enumerate() {
        let (x, y) = apply(&board, from);
        let (u, v) = apply(&image, to);
        rows.row_mut(2 * index)
            .copy_from_slice(&[-x, -y, -1.0, 0.0, 0.0, 0.0, u * x, u * y, u]);
        rows.row_mut(2 * index + 1).copy_from_slice(&[
            0.0,
            0.0,
            0.0,
            -x,
            -y,
            -1.0,
            v * x,
            v * y,
            v,
        ]);
    }

    let solution = null_vector(&rows);
    let normalised = Matrix3::from_row_slice(solution.as_slice());

    image
        .try_inverse()
        .map(|inverse| inverse * normalised * board)
}

/// Zhang's closed-form focal lengths and principal point, assuming square pixels without skew.
///
/// The homographies are first scaled to image coordinates of order one, which keeps the linear
/// system well conditioned.
fn closed_form(homographies: &[Matrix3<f64>], width: usize, height: usize) -> Option<Intrinsics> {
    let scale = float(width);
    let (centre_x, centre_y) = (float(width) / 2.0, float(height) / 2.0);
    let shrink = Matrix3::new(
        1.0 / scale,
        0.0,
        -centre_x / scale, //
        0.0,
        1.0 / scale,
        -centre_y / scale, //
        0.0,
        0.0,
        1.0,
    );

    let mut rows = DMatrix::zeros(2 * homographies.len() + 1, 6);
    for (index, homography) in homographies.iter().enumerate() {
        let scaled = shrink * homography;
        let v11 = constraint(&scaled, 0, 0);
        let v12 = constraint(&scaled, 0, 1);
        let v22 = constraint(&scaled, 1, 1);
        rows.row_mut(2 * index).copy_from_slice(&v12);
        let difference: Vec<f64> = v11.iter().zip(v22).map(|(a, b)| a - b).collect();
        rows.row_mut(2 * index + 1).copy_from_slice(&difference);
    }
    // No skew: B12 = 0, weighted so that it holds almost exactly.
    rows[(2 * homographies.len(), 1)] = 1e3;

    let mut b = null_vector(&rows);
    if b[0] < 0.0 {
        b = -b;
    }

    let (b11, b12, b22, b13, b23, b33) = (b[0], b[1], b[2], b[3], b[4], b[5]);
    let determinant = b11 * b22 - b12 * b12;
    let row = (b12 * b13 - b11 * b23) / determinant;
    let lambda = b33 - (b13 * b13 + row * (b12 * b13 - b11 * b23)) / b11;
    let fx = (lambda / b11).sqrt();
    let fy = (lambda * b11 / determinant).sqrt();
    let column = -b13 * fx * fx / lambda;

    let camera = Intrinsics {
        fx: fx * scale,
        fy: fy * scale,
        cx: column * scale + centre_x,
        cy: row * scale + centre_y,
        ..Intrinsics::nominal(width, height, NOMINAL_FIELD_OF_VIEW)
    };
    let is_plausible = [camera.fx, camera.fy, camera.cx, camera.cy]
        .iter()
        .all(|value| value.is_finite() && *value > 0.0);

    is_plausible.then_some(camera)
}

/// Zhang's vector `v_ij`, which turns `h_iᵀ B h_j` into a dot product with the entries of `B`.
fn constraint(homography: &Matrix3<f64>, i: usize, j: usize) -> [f64; 6] {
    let (a, b) = (homography.column(i), homography.column(j));

    [
        a[0] * b[0],
        a[0] * b[1] + a[1] * b[0],
        a[1] * b[1],
        a[2] * b[0] + a[0] * b[2],
        a[2] * b[1] + a[1] * b[2],
        a[2] * b[2],
    ]
}

/// Rotation and translation of the board from its homography, for a board in front of the camera.
fn pose(camera: &Intrinsics, homography: &Matrix3<f64>) -> Option<(Rotation3<f64>, Vec3)> {
    let matrix = Matrix3::new(
        camera.fx, 0.0, camera.cx, //
        0.0, camera.fy, camera.cy, //
        0.0, 0.0, 1.0,
    );
    let columns = matrix.try_inverse()? * homography;
    let mut scale = 1.0 / columns.column(0).norm();
    if columns[(2, 2)] * scale < 0.0 {
        scale = -scale;
    }

    let first = columns.column(0) * scale;
    let second = columns.column(1) * scale;
    let third = first.cross(&second);
    let rotation = Rotation3::from_matrix(&Matrix3::from_columns(&[first, second, third]));

    Some((rotation, columns.column(2) * scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The board fits inside the window with a margin and leaves the caption free.
    #[test]
    fn layout_fits() {
        let layout = layout(302.0, 188.0);

        assert!(layout.left >= layout.square - 1e-9);
        assert!(layout.top >= 0.0);
        assert!(layout.top + layout.square * float(ROWS) <= layout.caption);
    }
}
