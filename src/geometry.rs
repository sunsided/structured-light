//! Camera model, curved screen model and the rigid transform between them.
//!
//! Lengths are millimetres throughout. The camera frame has x to the right, y down and z forward,
//! towards the object. The screen frame has its origin in the screen centre, x along increasing
//! pixel columns, y along increasing pixel rows and z *into* the screen, away from the viewer.
//! Camera and viewer look in opposite directions, so an ideally mounted camera differs from the
//! screen by half a turn about y.

use nalgebra::{Rotation3, Vector2, Vector3};
use serde::{Deserialize, Serialize};

use crate::num::float;

/// A point or direction in millimetres.
pub type Vec3 = Vector3<f64>;

/// Number of fixed-point steps used to invert the lens distortion; webcam lenses converge to well
/// under a thousandth of a pixel.
const UNDISTORT_STEPS: usize = 12;

/// Pinhole camera with two radial distortion coefficients.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Intrinsics {
    /// Image width in pixels.
    pub width: usize,
    /// Image height in pixels.
    pub height: usize,
    /// Horizontal focal length in pixels.
    pub fx: f64,
    /// Vertical focal length in pixels.
    pub fy: f64,
    /// Column of the principal point.
    pub cx: f64,
    /// Row of the principal point.
    pub cy: f64,
    /// Coefficient of the squared radius.
    pub k1: f64,
    /// Coefficient of the fourth power of the radius.
    pub k2: f64,
}

impl Intrinsics {
    /// Guesses an undistorted camera from its horizontal field of view in degrees.
    #[must_use]
    pub fn nominal(width: usize, height: usize, horizontal_fov_deg: f64) -> Self {
        let focal = float(width) / 2.0 / (horizontal_fov_deg.to_radians() / 2.0).tan();

        Self {
            width,
            height,
            fx: focal,
            fy: focal,
            cx: (float(width) - 1.0) / 2.0,
            cy: (float(height) - 1.0) / 2.0,
            k1: 0.0,
            k2: 0.0,
        }
    }

    /// The same camera with an ideal lens, as seen after [`crate::raster::undistortion`].
    #[must_use]
    pub fn ideal(self) -> Self {
        Self {
            k1: 0.0,
            k2: 0.0,
            ..self
        }
    }

    /// Ratio between distorted and ideal radius for a normalised image position.
    fn distortion(&self, ideal: Vector2<f64>) -> f64 {
        let squared = ideal.norm_squared();
        1.0 + squared * (self.k1 + squared * self.k2)
    }

    /// Projects a point in the camera frame to a pixel position.
    ///
    /// The result is meaningless for points at or behind the camera.
    #[must_use]
    pub fn project(&self, point: &Vec3) -> Vector2<f64> {
        let ideal = Vector2::new(point.x / point.z, point.y / point.z);
        let distorted = ideal * self.distortion(ideal);

        Vector2::new(
            self.fx.mul_add(distorted.x, self.cx),
            self.fy.mul_add(distorted.y, self.cy),
        )
    }

    /// Viewing ray through a pixel position, scaled so that z is 1.
    ///
    /// Multiplying the ray by a depth therefore gives the surface point at that depth.
    #[must_use]
    pub fn ray(&self, column: f64, row: f64) -> Vec3 {
        let distorted = Vector2::new((column - self.cx) / self.fx, (row - self.cy) / self.fy);
        let mut ideal = distorted;

        for _ in 0..UNDISTORT_STEPS {
            ideal = distorted / self.distortion(ideal);
        }

        Vec3::new(ideal.x, ideal.y, 1.0)
    }
}

/// Rigid transform from the screen frame to the camera frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    /// Rotation as an axis scaled by its angle in radians.
    pub rotation: [f64; 3],
    /// Position of the screen centre in the camera frame, in millimetres.
    pub translation: [f64; 3],
}

impl Pose {
    /// Pose of a camera that looks straight away from the screen, perpendicular to its centre.
    ///
    /// `offset` is the screen centre as seen from the camera. A camera on top of the monitor has
    /// the centre below it, so its y offset is positive.
    #[must_use]
    pub fn facing_away(offset: Vec3) -> Self {
        Self {
            rotation: [0.0, std::f64::consts::PI, 0.0],
            translation: offset.into(),
        }
    }

    /// Pose of a camera pitched down by `pitch_deg` degrees, towards an object below its axis.
    ///
    /// `offset` is measured along the level axes, as one does with a ruler.
    #[must_use]
    pub fn pitched(offset: Vec3, pitch_deg: f64) -> Self {
        let tilt = Rotation3::from_axis_angle(&Vec3::x_axis(), pitch_deg.to_radians());
        let level = Rotation3::from_axis_angle(&Vec3::y_axis(), std::f64::consts::PI);

        Self {
            rotation: (tilt * level).scaled_axis().into(),
            translation: (tilt * offset).into(),
        }
    }

    /// The rotation in matrix form.
    #[must_use]
    pub fn matrix(&self) -> Rotation3<f64> {
        Rotation3::new(Vec3::from(self.rotation))
    }

    /// Maps a point from the screen frame to the camera frame.
    #[must_use]
    pub fn point(&self, point: &Vec3) -> Vec3 {
        self.matrix() * point + Vec3::from(self.translation)
    }
}

/// A cylindrically curved monitor, concave towards the viewer.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    /// Native horizontal resolution in pixels.
    pub width_px: usize,
    /// Native vertical resolution in pixels.
    pub height_px: usize,
    /// Width of the active area in millimetres, measured along the curved surface.
    pub width_mm: f64,
    /// Height of the active area in millimetres.
    pub height_mm: f64,
    /// Radius of curvature in millimetres.
    pub radius_mm: f64,
}

impl Screen {
    /// The ultrawide this tool was designed around: 5120x1440 on 1198 x 337 mm, 3800R.
    #[must_use]
    pub fn ultrawide() -> Self {
        Self {
            width_px: 5120,
            height_px: 1440,
            width_mm: 1198.0,
            height_mm: 337.0,
            radius_mm: 3800.0,
        }
    }

    /// Position and unit emission direction at a normalised screen position, in the screen frame.
    ///
    /// `across` and `down` run from 0 to 1 over the active area.
    #[must_use]
    pub fn surface(&self, across: f64, down: f64) -> (Vec3, Vec3) {
        let angle = (across - 0.5) * self.width_mm / self.radius_mm;
        let (sin, cos) = angle.sin_cos();
        let position = Vec3::new(
            self.radius_mm * sin,
            (down - 0.5) * self.height_mm,
            -self.radius_mm * (1.0 - cos),
        );

        (position, Vec3::new(-sin, 0.0, -cos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Projection and ray casting must be inverse to each other, distortion included.
    #[test]
    fn ray_inverts_projection() {
        let camera = Intrinsics {
            k1: -0.12,
            k2: 0.03,
            ..Intrinsics::nominal(1280, 720, 60.0)
        };
        let point = Vec3::new(120.0, -60.0, 400.0);
        let pixel = camera.project(&point);

        assert!((camera.ray(pixel.x, pixel.y) * point.z - point).norm() < 1e-3);
    }

    /// The edges of a 3800R ultrawide bow about 47 mm towards the viewer and face its axis.
    #[test]
    fn screen_bows_towards_viewer() {
        let (edge, normal) = Screen::ultrawide().surface(1.0, 0.5);

        assert!((edge.z + 47.1).abs() < 0.2, "sagitta {}", edge.z);
        assert!(normal.x < 0.0 && normal.z < 0.0);
    }

    /// Through the default pose, increasing screen columns run towards the camera's left, and the
    /// screen emits towards the object.
    #[test]
    fn default_pose_mirrors_columns() {
        let pose = Pose::facing_away(Vec3::new(0.0, 180.0, 0.0));
        let (right, normal) = Screen::ultrawide().surface(1.0, 0.5);

        assert!(pose.point(&right).x < -500.0);
        assert!((pose.matrix() * normal).z > 0.9);
    }

    /// A camera pitched down sees a level object in front of the screen centre near its axis.
    #[test]
    fn pitch_looks_down() {
        let offset = Vec3::new(0.0, 200.0, 0.0);
        let pose = Pose::pitched(offset, 26.565);
        let in_front_of_centre = pose.point(&Vec3::new(0.0, 0.0, -400.0));

        assert!(in_front_of_centre.y.abs() < 0.1, "{in_front_of_centre}");
        assert!(in_front_of_centre.z > 0.0);
    }
}
