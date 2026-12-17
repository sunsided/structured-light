//! Calibration of the camera: its lens and its response to light.
//!
//! Results are kept per camera, identified by the port it is plugged into, so that the solvers
//! use them for every later capture.

pub mod lens;
pub mod lm;
pub mod response;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{
    capture::{read_toml, write_toml},
    error::Result,
    geometry::Intrinsics,
    project,
    radiometry::Response,
};

/// Everything known about one camera.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    /// The lens, with the focus position it was measured at.
    pub lens: Option<Focused>,
    /// The response to light.
    pub response: Option<response::Radiometry>,
}

/// A lens calibration, which holds only at the focus position it was made at.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Focused {
    /// The calibrated lens.
    pub lens: lens::Lens,
    /// Focus position during calibration, or `None` for a camera with fixed focus.
    pub focus: Option<i64>,
}

impl Calibration {
    /// Reads the calibration of the camera on port `bus`; empty if there is none or it cannot be
    /// read.
    #[must_use]
    pub fn load(bus: &str) -> Self {
        let Ok(path) = file(bus) else {
            return Self::default();
        };
        if !path.exists() {
            return Self::default();
        }

        read_toml(&path).unwrap_or_else(|error| {
            log::warn!("ignoring the calibration in {}: {error}", path.display());
            Self::default()
        })
    }

    /// Stores the calibration of the camera on port `bus`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::error::Error::Io`] if the file cannot be written.
    pub fn save(&self, bus: &str) -> Result<()> {
        write_toml(&file(bus)?, self)
    }

    /// The calibrated lens, if it was measured at the focus position `focus`.
    #[must_use]
    pub fn camera(&self, focus: Option<i64>) -> Option<Intrinsics> {
        self.lens
            .filter(|lens| lens.focus == focus)
            .map(|lens| lens.lens.camera)
    }

    /// The measured response, or the nominal one.
    #[must_use]
    pub fn response(&self) -> Response {
        self.response
            .as_ref()
            .map_or_else(Response::nominal, |measured| measured.response.clone())
    }
}

/// File that holds the calibration of the camera on port `bus`.
fn file(bus: &str) -> Result<PathBuf> {
    let name: String = bus
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect();

    Ok(project::folder()?.join(format!("calibration-{name}.toml")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A complete calibration survives writing and reading, with and without a focus position.
    #[test]
    fn survives_toml() {
        for focus in [Some(30), None] {
            let calibration = Calibration {
                lens: Some(Focused {
                    lens: lens::Lens {
                        camera: Intrinsics::nominal(1280, 720, 70.0),
                        rms: 0.2,
                        views: 12,
                    },
                    focus,
                }),
                response: Some(response::Radiometry {
                    response: Response::nominal(),
                    mismatch: 0.01,
                    range: 0.8,
                }),
            };

            let text = toml::to_string(&calibration).expect("serialisable");
            let restored: Calibration = toml::from_str(&text).expect("readable");
            assert_eq!(restored, calibration, "{text}");
        }
    }
}
