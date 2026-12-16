//! Locks a camera's automatic controls and puts everything back afterwards.
//!
//! Controls outlive the process that sets them, so a crash would leave other programs with a
//! strangely exposed camera. The original values therefore go to a file before the first change.
//! The file disappears once they are restored; one that is left over is restored on the next start.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use v4l::{
    Device, Format, FourCC,
    control::{Control, Value},
    video::Capture,
};

use super::{camera, read_toml, write_toml};
use crate::error::{Error, Result};

/// Image sharpening.
const SHARPNESS: u32 = 0x0098_091B;
/// Brightening of backlit scenes.
const BACKLIGHT: u32 = 0x0098_091C;
/// Automatic white balance.
const WHITE_BALANCE_AUTO: u32 = 0x0098_090C;
/// Colour temperature in kelvin.
const WHITE_BALANCE: u32 = 0x0098_091A;
/// Exposure mode; 1 is manual.
const EXPOSURE_AUTO: u32 = 0x009A_0901;
/// Exposure time in units of 100 microseconds.
const EXPOSURE: u32 = 0x009A_0902;
/// Whether automatic exposure may lower the frame rate.
const EXPOSURE_FRAMERATE: u32 = 0x009A_0903;
/// Focus position in arbitrary units.
const FOCUS: u32 = 0x009A_090A;
/// Automatic focus.
const FOCUS_AUTO: u32 = 0x009A_090C;

/// Everything that is saved and restored. Values precede the automatic modes that own them,
/// because a camera rejects changes to a value that is under automatic control.
///
/// The list is fixed because the `v4l` crate panics when it enumerates the controls of cameras
/// with a region of interest.
const SAVED: [u32; 9] = [
    SHARPNESS,
    BACKLIGHT,
    WHITE_BALANCE,
    EXPOSURE,
    FOCUS,
    EXPOSURE_FRAMERATE,
    WHITE_BALANCE_AUTO,
    EXPOSURE_AUTO,
    FOCUS_AUTO,
];

/// Values for measuring: nothing automatic, no image enhancement.
const LOCKED: [(u32, i64); 7] = [
    (EXPOSURE_AUTO, 1),
    (EXPOSURE_FRAMERATE, 0),
    (WHITE_BALANCE_AUTO, 0),
    (WHITE_BALANCE, 4600),
    (FOCUS_AUTO, 0),
    (SHARPNESS, 0),
    (BACKLIGHT, 0),
];

/// State of a camera before it was changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Original {
    /// Port the camera is plugged into; tells identical cameras apart.
    bus: String,
    /// Image width in pixels.
    width: u32,
    /// Image height in pixels.
    height: u32,
    /// Four-character code of the pixel format.
    fourcc: [u8; 4],
    /// Identifier and value of each supported control in [`SAVED`].
    controls: Vec<(u32, i64)>,
}

/// A camera under manual control. Dropping it restores the original state.
pub struct Lock<'a> {
    /// The open camera.
    device: &'a Device,
    /// What to restore.
    original: Original,
    /// Where `original` is stored.
    path: PathBuf,
}

impl<'a> Lock<'a> {
    /// Saves the current state and switches to manual control.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] or [`Error::Metadata`] if the original state cannot be saved, in
    /// which case nothing is changed, and [`Error::Camera`] if the camera rejects manual control.
    pub fn new(device: &'a Device, bus: &str) -> Result<Self> {
        let path = folder()?.join(file_name(bus));
        reserve(device)?;
        let original = if path.exists() {
            read_toml(&path)?
        } else {
            let original = Original::read(device, bus)?;
            write_toml(&path, &original)?;
            original
        };

        let lock = Self {
            device,
            original,
            path,
        };
        for (id, value) in LOCKED {
            if lock.supports(id) {
                write(device, id, value)?;
            }
        }

        Ok(lock)
    }

    /// Whether the camera has a control.
    fn supports(&self, id: u32) -> bool {
        self.original.controls.iter().any(|&(known, _)| known == id)
    }

    /// Sets the exposure time in units of 100 microseconds and returns the value in effect.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Camera`] if the camera rejects the value.
    pub fn set_exposure(&self, exposure: i64) -> Result<i64> {
        write(self.device, EXPOSURE, exposure)?;
        read(self.device, EXPOSURE).ok_or_else(|| Error::Camera("no exposure control".to_owned()))
    }

    /// Hands the exposure to the camera, or freezes it at whatever the camera has settled on.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Camera`] if the camera rejects the change.
    pub fn set_automatic_exposure(&self, automatic: bool) -> Result<()> {
        /// Automatic exposure time at a fixed aperture, the only automatic mode of webcams.
        const APERTURE_PRIORITY: i64 = 3;
        /// Manual exposure.
        const MANUAL: i64 = 1;

        let mode = if automatic { APERTURE_PRIORITY } else { MANUAL };
        write(self.device, EXPOSURE_AUTO, mode)
    }

    /// Sets the focus position and returns the value in effect, or `None` for a fixed focus.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Camera`] if the camera rejects the value.
    pub fn set_focus(&self, focus: i64) -> Result<Option<i64>> {
        if !self.supports(FOCUS) {
            return Ok(None);
        }

        write(self.device, FOCUS, focus)?;
        Ok(read(self.device, FOCUS))
    }

    /// Exposure and focus at the time of the call.
    #[must_use]
    pub fn current(&self) -> (Option<i64>, Option<i64>) {
        (read(self.device, EXPOSURE), read(self.device, FOCUS))
    }
}

impl Drop for Lock<'_> {
    fn drop(&mut self) {
        match self.original.restore(self.device) {
            Ok(()) => {
                if let Err(error) = fs::remove_file(&self.path) {
                    log::warn!("cannot remove {}: {error}", self.path.display());
                }
            }
            Err(error) => log::error!("cannot restore the camera settings: {error}"),
        }
    }
}

impl Original {
    /// Reads the current state of a camera.
    fn read(device: &Device, bus: &str) -> Result<Self> {
        let format = device
            .format()
            .map_err(camera::failure("cannot read the format"))?;

        Ok(Self {
            bus: bus.to_owned(),
            width: format.width,
            height: format.height,
            fourcc: format.fourcc.repr,
            controls: SAVED
                .into_iter()
                .filter_map(|id| read(device, id).map(|value| (id, value)))
                .collect(),
        })
    }

    /// Writes the state back, attempting every control even if one fails.
    ///
    /// The format comes first because it cannot change while another program uses the camera. That
    /// program then keeps its settings.
    fn restore(&self, device: &Device) -> Result<()> {
        let format = Format::new(self.width, self.height, FourCC::new(&self.fourcc));
        device
            .set_format(&format)
            .map_err(camera::failure("cannot restore the format"))?;

        let mut outcome = Ok(());
        for &(id, value) in &self.controls {
            outcome = outcome.and(write(device, id, value));
        }

        outcome
    }
}

/// Makes sure that no other program uses the camera, by setting the format it already has.
fn reserve(device: &Device) -> Result<()> {
    device
        .format()
        .and_then(|format| device.set_format(&format))
        .map(|_| ())
        .map_err(camera::failure("another program may be using the camera"))
}

/// Reads a control as a number, or `None` if the camera does not have it.
fn read(device: &Device, id: u32) -> Option<i64> {
    match device.control(id).ok()?.value {
        Value::Integer(value) => Some(value),
        Value::Boolean(value) => Some(i64::from(value)),
        _ => None,
    }
}

/// Writes a control. Drivers clamp values that are out of range.
fn write(device: &Device, id: u32, value: i64) -> Result<()> {
    let value = Value::Integer(value);
    device
        .set_control(Control { id, value })
        .map_err(camera::failure(&format!("cannot set control {id:#x}")))
}

/// Folder for the saved states, created if needed.
fn folder() -> Result<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME").map_or_else(
        || Path::new(&std::env::var_os("HOME").unwrap_or_default()).join(".local/state"),
        PathBuf::from,
    );
    let folder = state.join("structured-light");
    fs::create_dir_all(&folder).map_err(Error::io(&folder))?;

    Ok(folder)
}

/// File name for the state of the camera on a port.
fn file_name(bus: &str) -> String {
    let safe: String = bus
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();

    format!("camera-{safe}.toml")
}

/// Restores cameras that a crashed session left under manual control.
///
/// # Errors
///
/// Returns the first failure; the saved state is kept in that case, for the next attempt.
pub fn recover() -> Result<()> {
    let folder = folder()?;
    let devices = camera::list();

    for entry in fs::read_dir(&folder).map_err(Error::io(&folder))?.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "toml") {
            continue;
        }

        let original: Original = read_toml(&path)?;
        let Some(found) = devices.iter().find(|device| device.bus == original.bus) else {
            continue;
        };
        let device = Device::with_path(&found.path).map_err(camera::failure("cannot open"))?;
        original.restore(&device)?;
        log::info!("restored the settings of {} after a crash", found.name);

        match fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(Error::io(&path)(error));
            }
            _ => {}
        }
    }

    Ok(())
}
