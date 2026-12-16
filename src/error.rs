//! The error type shared by capture, calibration, solving and export.

use std::path::{Path, PathBuf};

/// Everything that can go wrong outside the UI, phrased so it can be shown to the user as is.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file or folder could not be read or written.
    #[error("cannot access {}: {source}", path.display())]
    Io {
        /// The file or folder that was being accessed.
        path: PathBuf,
        /// The underlying operating system error.
        source: std::io::Error,
    },
    /// An image file could not be encoded or decoded.
    #[error("cannot process image {}: {source}", path.display())]
    Image {
        /// The image file that was being accessed.
        path: PathBuf,
        /// The underlying codec error.
        source: image::ImageError,
    },
    /// A metadata file exists but does not have the expected content.
    #[error("cannot understand {}: {reason}", path.display())]
    Metadata {
        /// The file with the unexpected content.
        path: PathBuf,
        /// What the parser objected to.
        reason: String,
    },
    /// The input is well formed but cannot be reconstructed or calibrated from.
    #[error("{0}")]
    Unsolvable(String),
    /// The camera cannot be opened, or stopped delivering images.
    #[error("camera: {0}")]
    Camera(String),
    /// The monitor cannot show patterns as required.
    #[error("monitor: {0}")]
    Monitor(String),
    /// The user stopped the operation.
    #[error("cancelled")]
    Cancelled,
}

impl Error {
    /// Returns a closure that attaches `path` to an I/O error, for use with `map_err`.
    pub fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_path_buf();
        move |source| Self::Io { path, source }
    }

    /// Returns a closure that attaches `path` to an image codec error, for use with `map_err`.
    pub fn image(path: &Path) -> impl FnOnce(image::ImageError) -> Self {
        let path = path.to_path_buf();
        move |source| Self::Image { path, source }
    }
}

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, Error>;
