//! What to capture, how the camera is mounted, and where files go.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    calibrate::Calibration,
    capture::{
        Info,
        camera::{HEIGHT, WIDTH},
        read_toml, write_toml,
    },
    error::{Error, Result},
    geometry::{Intrinsics, Pose, Screen, Vec3},
    light::Lighting,
    pattern::{Grid, photometric_sequence},
};

/// Trade-off between accuracy and speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Many small lights and much averaging, for things that do not move.
    Object,
    /// Few bright lights and little averaging, for people.
    Person,
}

impl Mode {
    /// Division of the screen into lights.
    #[must_use]
    pub fn grid(self) -> Grid {
        match self {
            Self::Object => Grid::DEFAULT,
            Self::Person => Grid::FAST,
        }
    }

    /// Images averaged per light.
    #[must_use]
    pub fn frames(self) -> usize {
        match self {
            Self::Object => 8,
            Self::Person => 3,
        }
    }
}

/// Placement of the camera, as one measures it with a ruler while facing the monitor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Mount {
    /// Height of the lens above the screen centre in millimetres.
    pub above: f64,
    /// Distance of the lens to the right of the screen centre in millimetres.
    pub right: f64,
    /// Distance of the lens in front of the screen surface in millimetres.
    pub front: f64,
    /// Downward tilt of the camera in degrees.
    pub tilt: f64,
    /// Horizontal field of view of the camera in degrees.
    pub field_of_view: f64,
}

impl Mount {
    /// Pose of the screen relative to the camera.
    ///
    /// The camera looks at the person measuring, so their right is its left: a lens to their right
    /// has the screen centre on its own right. The screen lies behind the lens.
    #[must_use]
    pub fn pose(&self) -> Pose {
        Pose::pitched(Vec3::new(self.right, self.above, -self.front), self.tilt)
    }
}

/// Everything the user decides before a capture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// Trade-off between accuracy and speed.
    pub mode: Mode,
    /// Distance from the lens to the object in millimetres.
    pub distance: f64,
    /// Placement of the camera.
    pub mount: Mount,
}

impl Default for Plan {
    /// A `LifeCam` Studio on top of the ultrawide, looking down at someone sitting close.
    fn default() -> Self {
        Self {
            mode: Mode::Person,
            distance: 450.0,
            mount: Mount {
                above: 200.0,
                right: 0.0,
                front: 20.0,
                tilt: 15.0,
                field_of_view: 67.0,
            },
        }
    }
}

impl Plan {
    /// Describes the capture for the solver, with nominal values for all that is not calibrated.
    #[must_use]
    ///
    /// A calibrated lens is used if it was measured at the camera's current `focus`.
    pub fn info(&self, screen: Screen, calibration: &Calibration, focus: Option<i64>) -> Info {
        let grid = self.mode.grid();
        let camera = calibration
            .camera(focus)
            .unwrap_or_else(|| Intrinsics::nominal(WIDTH, HEIGHT, self.mount.field_of_view));

        Info {
            seed_distance: self.distance,
            patterns: photometric_sequence(grid),
            camera,
            response: calibration.response(),
            lighting: Lighting::uniform(screen, self.mount.pose(), grid),
        }
    }

    /// Reads the plan of the last session, or returns the default if there is none.
    ///
    /// # Errors
    ///
    /// Returns an error if a plan exists but cannot be read.
    pub fn load() -> Result<Self> {
        let path = folder()?.join(PLAN);
        if path.exists() {
            read_toml(&path)
        } else {
            Ok(Self::default())
        }
    }

    /// Remembers the plan for the next session.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if the file cannot be written.
    pub fn save(&self) -> Result<()> {
        write_toml(&folder()?.join(PLAN), self)
    }
}

/// File name of the remembered plan.
const PLAN: &str = "plan.toml";

/// Folder for plan, calibrations and captures, created if needed.
///
/// # Errors
///
/// Returns [`Error::Io`] if it cannot be created.
pub fn folder() -> Result<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME").map_or_else(
        || Path::new(&std::env::var_os("HOME").unwrap_or_default()).join(".local/share"),
        PathBuf::from,
    );
    let folder = data.join("structured-light");
    fs::create_dir_all(&folder).map_err(Error::io(&folder))?;

    Ok(folder)
}

/// Folder that holds all captures.
///
/// # Errors
///
/// Returns [`Error::Io`] if it cannot be created.
pub fn captures() -> Result<PathBuf> {
    let folder = folder()?.join("captures");
    fs::create_dir_all(&folder).map_err(Error::io(&folder))?;

    Ok(folder)
}

/// Creates the folder for the next capture: `scan-001`, `scan-002` and so on.
///
/// # Errors
///
/// Returns [`Error::Io`] if it cannot be created.
pub fn next_folder() -> Result<PathBuf> {
    let captures = captures()?;

    for number in 1_u32.. {
        let folder = captures.join(format!("scan-{number:03}"));
        match fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(Error::io(&folder)(error)),
        }
    }

    Err(Error::Unsolvable("there are too many captures".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// For a level camera above and to the right of the screen centre, the centre is below, on the
    /// camera's right and behind it.
    #[test]
    fn mount_matches_ruler() {
        let mount = Mount {
            above: 200.0,
            right: 30.0,
            front: 20.0,
            tilt: 0.0,
            field_of_view: 67.0,
        };
        let centre = mount.pose().point(&Vec3::zeros());

        assert!((centre - Vec3::new(30.0, 200.0, -20.0)).norm() < 1e-9);
    }
}
