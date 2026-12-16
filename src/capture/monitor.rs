//! Connected monitors with their native resolution and physical size.
//!
//! The kernel knows both, whereas the desktop reports scaled figures.

use std::{fs, path::Path};

use crate::{error::Result, geometry::Screen};

/// Where the kernel lists graphics outputs.
const OUTPUTS: &str = "/sys/class/drm";

/// A connected monitor.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    /// Name of the connector, such as `DP-3`.
    pub name: String,
    /// Native horizontal resolution in pixels.
    pub width_px: usize,
    /// Native vertical resolution in pixels.
    pub height_px: usize,
    /// Width of the active area in millimetres.
    pub width_mm: f64,
    /// Height of the active area in millimetres.
    pub height_mm: f64,
}

impl Monitor {
    /// The monitor as a light source with the given radius of curvature.
    #[must_use]
    pub fn screen(&self, radius_mm: f64) -> Screen {
        Screen {
            width_px: self.width_px,
            height_px: self.height_px,
            width_mm: self.width_mm,
            height_mm: self.height_mm,
            radius_mm,
        }
    }

    /// Resolution and size as text.
    #[must_use]
    pub fn describe(&self) -> String {
        format!(
            "{}x{}, {:.0} x {:.0} mm",
            self.width_px, self.height_px, self.width_mm, self.height_mm
        )
    }
}

/// Lists all connected monitors, widest first.
///
/// Monitors that do not report their size are left out, because they cannot serve as calibrated
/// light sources.
///
/// # Errors
///
/// Returns [`crate::error::Error::Io`] if the kernel's list of outputs cannot be read.
pub fn list() -> Result<Vec<Monitor>> {
    let root = Path::new(OUTPUTS);
    let entries = fs::read_dir(root).map_err(crate::error::Error::io(root))?;
    let mut monitors: Vec<Monitor> = entries
        .flatten()
        .filter_map(|entry| read(&entry.path()))
        .collect();
    monitors.sort_by(|a, b| b.width_mm.total_cmp(&a.width_mm));

    Ok(monitors)
}

/// Reads one output, or returns `None` if nothing usable is connected to it.
fn read(output: &Path) -> Option<Monitor> {
    let text = |name: &str| fs::read_to_string(output.join(name)).ok();
    if text("status")?.trim() != "connected" {
        return None;
    }

    let (_, name) = output.file_name()?.to_str()?.split_once('-')?;
    let modes = text("modes")?;
    let (width, height) = modes.lines().next()?.split_once('x')?;
    let (width_mm, height_mm) = size(&fs::read(output.join("edid")).ok()?)?;

    Some(Monitor {
        name: name.to_owned(),
        width_px: width.parse().ok()?,
        height_px: height.parse().ok()?,
        width_mm,
        height_mm,
    })
}

/// Extracts the image size in millimetres from the preferred timing of an EDID block.
///
/// The more prominent size field of the block is rounded to centimetres, which is too coarse.
#[must_use]
pub fn size(edid: &[u8]) -> Option<(f64, f64)> {
    /// Position of the preferred timing inside the block.
    const TIMING: usize = 54;

    let timing = edid.get(TIMING..TIMING + 18)?;
    let high = u16::from(timing[14]);
    let width = u16::from(timing[12]) | (high >> 4) << 8;
    let height = u16::from(timing[13]) | (high & 0x0F) << 8;

    (width > 0 && height > 0).then(|| (f64::from(width), f64::from(height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The size of a real ultrawide is decoded to the millimetre; its serial number is blanked.
    #[test]
    fn decodes_ultrawide() {
        let edid = include_bytes!("../../tests/data/ultrawide.edid");

        assert_eq!(size(edid), Some((1198.0, 337.0)));
    }

    /// Truncated data must not panic.
    #[test]
    fn rejects_truncated_block() {
        assert_eq!(size(&[0; 60]), None);
    }
}
