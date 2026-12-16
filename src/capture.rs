//! Captured image sets and their storage on disk.

pub mod camera;
pub mod controls;
pub mod display;
pub mod monitor;
pub mod rig;

use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::{
    error::{Error, Result},
    geometry::Intrinsics,
    light::Lighting,
    pattern::Pattern,
    radiometry::Response,
    raster::Raster,
};

/// Name of the metadata file inside a capture folder.
const METADATA: &str = "capture.toml";

/// Camera level stored as white in the image files.
const FULL_SCALE: f64 = 255.0;

/// Everything needed to interpret the images of a capture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Info {
    /// Depth of the surface at the centre of the object, in millimetres along the optical axis.
    ///
    /// It fixes the scale, which a single camera cannot see.
    pub seed_distance: f64,
    /// Pattern shown for each image, in capture order.
    pub patterns: Vec<Pattern>,
    /// The camera.
    pub camera: Intrinsics,
    /// Conversion from stored levels to light.
    pub response: Response,
    /// The monitor.
    pub lighting: Lighting,
}

/// Images of one object under a sequence of patterns.
#[derive(Debug, Clone, PartialEq)]
pub struct Set {
    /// How the images were taken.
    pub info: Info,
    /// Averaged camera levels from 0 to 255, one image per pattern.
    pub images: Vec<Raster>,
}

impl Set {
    /// Writes the capture into `folder`, creating it if needed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] or [`Error::Image`] if a file cannot be written.
    pub fn save(&self, folder: &Path) -> Result<()> {
        fs::create_dir_all(folder).map_err(Error::io(folder))?;

        for (index, image) in self.images.iter().enumerate() {
            image.save_png(&folder.join(image_name(index)), FULL_SCALE)?;
        }

        write_toml(&folder.join(METADATA), &self.info)
    }

    /// Reads a capture from `folder`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] or [`Error::Image`] if a file is missing or unreadable, and
    /// [`Error::Metadata`] if the metadata is malformed or contradicts itself or the images.
    pub fn load(folder: &Path) -> Result<Self> {
        let path = folder.join(METADATA);
        let info: Info = read_toml(&path)?;
        check(&info).map_err(|reason| Error::Metadata {
            path: path.clone(),
            reason,
        })?;

        let images = (0..info.patterns.len())
            .map(|index| load_image(&folder.join(image_name(index)), &info.camera))
            .collect::<Result<_>>()?;

        Ok(Self { info, images })
    }
}

/// File name of the image for the pattern at `index`.
fn image_name(index: usize) -> String {
    format!("frame_{index:03}.png")
}

/// Reads one image and makes sure it has the resolution the camera model describes.
fn load_image(path: &Path, camera: &Intrinsics) -> Result<Raster> {
    let image = Raster::load_png(path, FULL_SCALE)?;

    if (image.width, image.height) != (camera.width, camera.height) {
        return Err(Error::Metadata {
            path: path.to_path_buf(),
            reason: format!(
                "image is {}x{} but the camera is {}x{}",
                image.width, image.height, camera.width, camera.height
            ),
        });
    }

    Ok(image)
}

/// Rejects metadata that would make later stages index out of bounds or divide by zero.
fn check(info: &Info) -> std::result::Result<(), String> {
    let cells = info.lighting.grid.cells();
    let camera = &info.camera;
    let response = &info.response;
    let unknown_cell = |pattern: &Pattern| matches!(pattern, Pattern::Cell(cell) if *cell >= cells);
    let ascending = response.curve.len() >= 2 && response.curve.is_sorted();

    let problem = if info.lighting.gains.len() != cells {
        "the number of gains does not match the light grid"
    } else if info.patterns.iter().any(unknown_cell) {
        "a pattern refers to a cell outside the light grid"
    } else if camera.width == 0 || camera.height == 0 || camera.fx <= 0.0 || camera.fy <= 0.0 {
        "the camera has no resolution or focal length"
    } else if !ascending || response.clip <= response.black {
        "the response curve is not ascending"
    } else if info.seed_distance <= 0.0 {
        "the seed distance is not positive"
    } else {
        return Ok(());
    };

    Err(problem.to_owned())
}

/// Serialises `value` into a TOML file.
///
/// # Errors
///
/// Returns [`Error::Metadata`] if the value has no TOML form and [`Error::Io`] if the file cannot
/// be written.
pub fn write_toml<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let text = toml::to_string(value).map_err(|error| Error::Metadata {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })?;

    fs::write(path, text).map_err(Error::io(path))
}

/// Reads a value back from a TOML file.
///
/// # Errors
///
/// Returns [`Error::Io`] if the file cannot be read and [`Error::Metadata`] if its content does
/// not describe a `T`.
pub fn read_toml<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).map_err(Error::io(path))?;

    toml::from_str(&text).map_err(|error| Error::Metadata {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })
}
