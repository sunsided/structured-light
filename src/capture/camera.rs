//! Live images from a webcam.
//!
//! One thread owns the camera and reads it without pause, so that no stale images queue up in the
//! driver. Everyone else looks at the latest [`Frame`].

use std::{
    io,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use v4l::{
    Device, Format, FourCC, buffer::Type, context, io::mmap::Stream, io::traits::CaptureStream,
    video::Capture,
};

use super::controls::Lock;
use crate::{
    error::{Error, Result},
    num::{float, single},
    raster::{Raster, dimension},
};

/// Image width used for all measurements.
pub const WIDTH: usize = 1280;
/// Image height used for all measurements.
pub const HEIGHT: usize = 720;
/// Uncompressed format, because compression artefacts would show up as shape.
const FORMAT: &[u8; 4] = b"YUYV";
/// Nominal time between images at this resolution.
pub const FRAME_PERIOD: Duration = Duration::from_millis(100);
/// Exposure times in units of 100 microseconds that fit into [`FRAME_PERIOD`].
pub const EXPOSURES: std::ops::RangeInclusive<i64> = 2..=1000;
/// Silence after which the camera is considered gone.
const TIMEOUT: Duration = Duration::from_secs(3);

/// A camera that can deliver uncompressed images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// Device file; its number can change between boots.
    pub path: PathBuf,
    /// Product name.
    pub name: String,
    /// Port the camera is plugged into.
    pub bus: String,
}

/// Turns an I/O error into a camera error with some context.
pub(super) fn failure(context: &str) -> impl FnOnce(io::Error) -> Error {
    let context = context.to_owned();
    move |error| Error::Camera(format!("{context}: {error}"))
}

/// Lists the usable cameras in the order of their device files.
#[must_use]
pub fn list() -> Vec<Info> {
    let mut cameras: Vec<Info> = context::enum_devices()
        .iter()
        .filter_map(|node| inspect(node.path().to_path_buf()))
        .collect();
    cameras.sort_by(|a, b| a.path.cmp(&b.path));

    cameras
}

/// Describes a device file, or returns `None` if it offers no uncompressed images.
fn inspect(path: PathBuf) -> Option<Info> {
    let device = Device::with_path(&path).ok()?;
    let formats = device.enum_formats().ok()?;
    let capabilities = device.query_caps().ok()?;

    formats
        .iter()
        .any(|format| &format.fourcc.repr == FORMAT)
        .then(|| Info {
            path,
            name: capabilities.card.trim_end_matches(':').to_owned(),
            bus: capabilities.bus,
        })
}

/// One image.
#[derive(Debug, Clone)]
pub struct Frame {
    /// Brightness of each pixel in row-major order, from 0 to 255.
    pub luma: Vec<u8>,
    /// Width in pixels.
    pub width: usize,
    /// Moment at which the image arrived. Its exposure ended earlier.
    pub at: Instant,
    /// Driver's running number; gaps mean lost images.
    pub sequence: u32,
}

impl Frame {
    /// Mean brightness from 0 to 255.
    #[must_use]
    pub fn mean(&self) -> f64 {
        let total: u64 = self.luma.iter().copied().map(u64::from).sum();
        #[expect(
            clippy::cast_precision_loss,
            reason = "sums of 8-bit pixels stay far below 2^53"
        )]
        let total = total as f64;
        total / float(self.luma.len().max(1))
    }

    /// Number of pixels at each brightness.
    #[must_use]
    pub fn histogram(&self) -> [usize; 256] {
        let mut histogram = [0; 256];
        for &level in &self.luma {
            histogram[usize::from(level)] += 1;
        }

        histogram
    }

    /// Brightness that all but the given share of the pixels stay below.
    #[must_use]
    pub fn bright_level(&self, share: f64) -> u8 {
        let allowed = float(self.luma.len()) * share;
        let mut above = 0;

        for (level, count) in (0..=u8::MAX).zip(self.histogram()).rev() {
            above += count;
            if float(above) > allowed {
                return level;
            }
        }

        0
    }

    /// Averages several frames of equal size.
    #[must_use]
    pub fn average(frames: &[Arc<Self>]) -> Option<Raster> {
        let first = frames.first()?;
        let scale = single(1.0 / float(frames.len()));
        let data = (0..first.luma.len())
            .map(|pixel| {
                frames
                    .iter()
                    .map(|frame| f32::from(frame.luma[pixel]))
                    .sum::<f32>()
                    * scale
            })
            .collect();

        Some(Raster {
            width: first.width,
            height: first.luma.len() / first.width,
            data,
        })
    }
}

/// Settings in effect.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settings {
    /// Exposure time in units of 100 microseconds, or `None` if the camera chose it itself.
    pub exposure: Option<i64>,
    /// Focus position, or `None` for a fixed focus.
    pub focus: Option<i64>,
}

/// A change requested by the user.
enum Command {
    /// New exposure time in units of 100 microseconds.
    Exposure(i64),
    /// New focus position.
    Focus(i64),
    /// Whether the camera controls the exposure itself.
    Automatic(bool),
}

/// What the camera thread publishes.
#[derive(Default)]
struct State {
    /// The newest image.
    frame: Option<Arc<Frame>>,
    /// Settings read back from the camera.
    settings: Settings,
    /// Why the thread ended, if it failed.
    failure: Option<String>,
}

/// State shared between the camera thread and everyone else.
#[derive(Default)]
struct Shared {
    /// The published state.
    state: Mutex<State>,
    /// Signalled after every change of `state`.
    changed: Condvar,
    /// Set to end the thread.
    stop: AtomicBool,
}

impl Shared {
    /// Locks the state; a panic elsewhere cannot leave it inconsistent.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the state and wakes everyone who waits for it.
    fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }
}

/// A running camera under manual control. Dropping it restores the camera's settings.
pub struct Camera {
    /// Which camera this is.
    pub info: Info,
    /// State published by the thread.
    shared: Arc<Shared>,
    /// Requests to the thread.
    commands: Sender<Command>,
    /// The thread, until it is joined.
    thread: Option<JoinHandle<()>>,
}

impl Camera {
    /// Starts reading a camera and calls `notify` after each image or failure.
    ///
    /// Opening takes a moment and happens in the background; failures appear in
    /// [`Self::failure`].
    pub fn start(info: Info, notify: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Shared::default());
        let (commands, requests) = channel();
        let (remote, device) = (Arc::clone(&shared), info.clone());

        let thread = thread::spawn(move || {
            if let Err(error) = stream(&device, &remote, &requests, &notify) {
                log::error!("{error}");
                remote.update(|state| state.failure = Some(error.to_string()));
            }
            notify();
        });

        Self {
            info,
            shared,
            commands,
            thread: Some(thread),
        }
    }

    /// The newest image, or `None` until the first one arrives.
    #[must_use]
    pub fn latest(&self) -> Option<Arc<Frame>> {
        self.shared.lock().frame.clone()
    }

    /// Settings in effect.
    #[must_use]
    pub fn settings(&self) -> Settings {
        self.shared.lock().settings
    }

    /// Why the camera stopped, if it did.
    #[must_use]
    pub fn failure(&self) -> Option<String> {
        self.shared.lock().failure.clone()
    }

    /// Requests an exposure time in units of 100 microseconds.
    pub fn set_exposure(&self, exposure: i64) {
        self.send(Command::Exposure(exposure));
    }

    /// Requests a focus position.
    pub fn set_focus(&self, focus: i64) {
        self.send(Command::Focus(focus));
    }

    /// Lets the camera control the exposure, or freezes the exposure it has chosen.
    pub fn set_automatic_exposure(&self, automatic: bool) {
        self.send(Command::Automatic(automatic));
    }

    /// Passes a command on; after a failure there is nobody left to receive it.
    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// Waits for an image that arrived after `after`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Camera`] if the camera fails or stays silent, and [`Error::Cancelled`]
    /// once `cancel` is set.
    pub fn wait(&self, after: Instant, cancel: &AtomicBool) -> Result<Arc<Frame>> {
        /// How often `cancel` is checked.
        const PATIENCE: Duration = Duration::from_millis(50);

        let deadline = Instant::now().max(after) + TIMEOUT;
        let mut state = self.shared.lock();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if let Some(failure) = &state.failure {
                return Err(Error::Camera(failure.clone()));
            }
            if let Some(frame) = state.frame.as_ref().filter(|frame| frame.at > after) {
                return Ok(Arc::clone(frame));
            }
            if Instant::now() > deadline {
                return Err(Error::Camera("no image arrived in time".to_owned()));
            }

            state = self
                .shared
                .changed
                .wait_timeout(state, PATIENCE)
                .map_or_else(|poisoned| poisoned.into_inner().0, |(state, _)| state);
        }
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::error!("the camera thread panicked; settings are restored on the next start");
        }
    }
}

/// Reads images until asked to stop.
fn stream(
    info: &Info,
    shared: &Shared,
    requests: &Receiver<Command>,
    notify: &impl Fn(),
) -> Result<()> {
    let device = Device::with_path(&info.path).map_err(failure("cannot open the camera"))?;
    let lock = Lock::new(&device, &info.bus)?;
    let format = configure(&device)?;
    let (exposure, focus) = lock.current();
    shared.update(|state| state.settings = Settings { exposure, focus });

    let mut stream = Stream::with_buffers(&device, Type::VideoCapture, 2).map_err(failure(
        "cannot start the camera; another program may be using it",
    ))?;
    stream.set_timeout(TIMEOUT);

    while !shared.stop.load(Ordering::Relaxed) {
        for command in requests.try_iter() {
            apply(&lock, &command, shared);
        }

        let (buffer, metadata) = stream.next().map_err(failure("the camera stopped"))?;
        let at = Instant::now();
        let expected = WIDTH * HEIGHT * 2;
        if metadata.bytesused as usize != expected || buffer.len() < expected {
            log::warn!("skipped an incomplete image");
            continue;
        }

        let frame = Arc::new(Frame {
            luma: luma(buffer, format.stride as usize),
            width: WIDTH,
            at,
            sequence: metadata.sequence,
        });
        shared.update(|state| state.frame = Some(frame));
        notify();
    }

    Ok(())
}

/// Selects the measuring format and makes sure that the camera accepted it.
fn configure(device: &Device) -> Result<Format> {
    let wanted = Format::new(dimension(WIDTH), dimension(HEIGHT), FourCC::new(FORMAT));
    let format = device.set_format(&wanted).map_err(failure(
        "cannot set the format; another program may be using the camera",
    ))?;

    if (format.width, format.height, format.fourcc) != (wanted.width, wanted.height, wanted.fourcc)
    {
        return Err(Error::Camera(format!(
            "{WIDTH}x{HEIGHT} uncompressed is not supported"
        )));
    }

    Ok(format)
}

/// Carries out a command. A rejected value is logged; the settings in effect stay visible.
fn apply(lock: &Lock, command: &Command, shared: &Shared) {
    let outcome = match *command {
        Command::Exposure(value) => lock
            .set_automatic_exposure(false)
            .and_then(|()| lock.set_exposure(value))
            .map(|value| shared.update(|state| state.settings.exposure = Some(value))),
        Command::Automatic(automatic) => lock
            .set_automatic_exposure(automatic)
            .map(|()| shared.update(|state| state.settings.exposure = None)),
        Command::Focus(value) => lock
            .set_focus(value)
            .map(|value| shared.update(|state| state.settings.focus = value)),
    };

    if let Err(error) = outcome {
        log::warn!("{error}");
    }
}

/// Extracts the brightness from interleaved brightness and colour samples.
fn luma(buffer: &[u8], stride: usize) -> Vec<u8> {
    buffer
        .chunks(stride.max(1))
        .take(HEIGHT)
        .flat_map(|row| row.iter().take(WIDTH * 2).step_by(2).copied())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates a frame from its pixels.
    fn frame(luma: &[u8]) -> Frame {
        Frame {
            luma: luma.to_vec(),
            width: luma.len(),
            at: Instant::now(),
            sequence: 0,
        }
    }

    /// Colour samples and row padding are skipped.
    #[test]
    fn luma_skips_colour_and_padding() {
        let mut buffer = Vec::new();
        for _ in 0..HEIGHT {
            buffer.extend([7, 128].repeat(WIDTH));
            buffer.extend([99; 8]);
        }
        let luma = luma(&buffer, WIDTH * 2 + 8);

        assert_eq!(luma.len(), WIDTH * HEIGHT);
        assert!(luma.iter().all(|&level| level == 7));
    }

    /// A few hot pixels do not count as the bright level.
    #[test]
    fn bright_level_ignores_outliers() {
        let mut pixels = vec![50; 99];
        pixels.push(255);

        assert_eq!(frame(&pixels).bright_level(0.02), 50);
        assert_eq!(frame(&pixels).bright_level(0.0), 255);
    }

    /// Averaging keeps fractions.
    #[test]
    fn average_keeps_fractions() {
        let frames = [Arc::new(frame(&[10, 20])), Arc::new(frame(&[11, 20]))];
        let average = Frame::average(&frames).expect("there are frames");

        assert_eq!(average.data, [10.5, 20.0]);
    }
}
