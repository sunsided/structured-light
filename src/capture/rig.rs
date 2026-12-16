//! Coordinates monitor and camera: timing, exposure and, built on both, whole captures.

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use super::{
    camera::{Camera, EXPOSURES, FRAME_PERIOD, Frame},
    display::Display,
};
use crate::{
    error::{Error, Result},
    num::{float, index},
    pattern::Pattern,
    radiometry::Response,
    raster::Raster,
};

/// A light source and a camera that looks at the object.
pub trait Rig {
    /// Shows a pattern and returns the moment it was drawn, before the light changes.
    ///
    /// # Errors
    ///
    /// Fails if the pattern cannot be shown or the user cancels.
    fn show(&mut self, pattern: Pattern) -> Result<Instant>;

    /// Waits for an image that arrived after `after`.
    ///
    /// # Errors
    ///
    /// Fails if no image arrives or the user cancels.
    fn frame(&mut self, after: Instant) -> Result<Arc<Frame>>;

    /// Requests an exposure time in units of 100 microseconds. Images already under way keep the
    /// old one.
    fn set_exposure(&mut self, exposure: i64);

    /// Lets the camera control the exposure, or freezes the exposure it has chosen.
    fn set_automatic_exposure(&mut self, automatic: bool);
}

/// The real monitor and camera.
pub struct Hardware {
    /// The running camera.
    pub camera: Arc<Camera>,
    /// Connection to the pattern window.
    pub display: Arc<Display>,
    /// Set when the user aborts.
    pub cancel: Arc<AtomicBool>,
}

impl Rig for Hardware {
    fn show(&mut self, pattern: Pattern) -> Result<Instant> {
        self.display.show(pattern, &self.cancel)
    }

    fn frame(&mut self, after: Instant) -> Result<Arc<Frame>> {
        self.camera.wait(after, &self.cancel)
    }

    fn set_exposure(&mut self, exposure: i64) {
        self.camera.set_exposure(exposure);
    }

    fn set_automatic_exposure(&mut self, automatic: bool) {
        self.camera.set_automatic_exposure(automatic);
    }
}

/// How the exposure was set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exposure {
    /// A chosen time in units of 100 microseconds.
    Time(i64),
    /// The camera's own choice, frozen. Its duration is unknown.
    Frozen,
}

/// How long images lag behind the monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timing {
    /// Time from drawing a pattern to the first image that shows nothing else, for each run.
    pub runs: Vec<Duration>,
}

impl Timing {
    /// Difference between the slowest and the fastest run.
    #[must_use]
    pub fn spread(&self) -> Duration {
        let slowest = self.runs.iter().max().copied().unwrap_or_default();
        let fastest = self.runs.iter().min().copied().unwrap_or_default();

        slowest.saturating_sub(fastest)
    }

    /// Time to wait after drawing a pattern before an image can be trusted: the slowest run and
    /// one more frame.
    #[must_use]
    pub fn settle(&self) -> Duration {
        self.runs.iter().max().copied().unwrap_or_default() + FRAME_PERIOD
    }
}

/// Measures how long images lag behind the monitor by switching from black to `lit`.
///
/// `lit` must not overexpose the object: clipped pixels reach their final level too early.
///
/// # Errors
///
/// Returns [`Error::Unsolvable`] if the camera does not see the light change, and passes on
/// failures of the rig.
pub fn measure_timing(rig: &mut impl Rig, lit: Pattern, progress: &dyn Fn(f64)) -> Result<Timing> {
    /// Number of repetitions.
    const RUNS: usize = 5;

    let mut runs = Vec::with_capacity(RUNS);
    for run in 0..RUNS {
        let dark = observe(rig, Pattern::Black)?;
        let bright = observe(rig, lit)?;
        log::debug!("timing run {run}: dark {dark:.1?}, lit {bright:.1?}");
        runs.push(settling_time(&dark, &bright)?);
        progress(float(run + 1) / float(RUNS));
    }

    Ok(Timing { runs })
}

/// Records the mean brightness for a while after showing a pattern, as time since drawing and
/// level.
fn observe(rig: &mut impl Rig, pattern: Pattern) -> Result<Vec<(Duration, f64)>> {
    /// Long enough for the slowest plausible combination of desktop, panel and camera.
    const OBSERVATION: Duration = Duration::from_millis(1200);

    let shown = rig.show(pattern)?;
    let mut levels = Vec::new();
    let mut last = shown;

    while last < shown + OBSERVATION {
        let frame = rig.frame(last)?;
        last = frame.at;
        levels.push((last - shown, frame.mean()));
    }

    Ok(levels)
}

/// Finds the first image that shows most of the change in brightness.
///
/// The image may still contain a little of the old pattern; [`Timing::settle`] therefore adds a
/// frame. Waiting for the final level instead would mistake slow drift for a late image.
fn settling_time(dark: &[(Duration, f64)], lit: &[(Duration, f64)]) -> Result<Duration> {
    /// Smallest change of the mean level that stands out from noise.
    const VISIBLE: f64 = 1.0;
    /// Share of the change that counts as arrived.
    const ARRIVED: f64 = 0.9;
    /// Images at the end of the observation that define the final level.
    const TAIL: usize = 3;

    let tail = |levels: &[(Duration, f64)]| {
        let tail = &levels[levels.len().saturating_sub(TAIL)..];
        tail.iter().map(|(_, level)| level).sum::<f64>() / float(tail.len().max(1))
    };
    let (low, high) = (tail(dark), tail(lit));
    if high - low < VISIBLE {
        return Err(Error::Unsolvable(
            "the camera does not see the monitor's light: place a bright object in view, or \
             increase the exposure"
                .to_owned(),
        ));
    }

    let threshold = ARRIVED.mul_add(high - low, low);
    lit.iter()
        .find(|&&(_, level)| level >= threshold)
        .map(|&(time, _)| time)
        .ok_or_else(|| Error::Unsolvable("the brightness does not settle".to_owned()))
}

/// Photographs the object under each pattern, averaging `frames` images per pattern.
///
/// `settle` is the time after drawing a pattern before images count, see [`Timing::settle`]. As a
/// second safeguard, averaging starts only once two successive images are equally bright.
///
/// # Errors
///
/// Returns [`Error::Unsolvable`] if the brightness does not come to rest, and passes on failures
/// of the rig.
pub fn capture_sequence(
    rig: &mut impl Rig,
    patterns: &[Pattern],
    settle: Duration,
    frames: usize,
    progress: &dyn Fn(f64),
) -> Result<Vec<Raster>> {
    let mut images = Vec::with_capacity(patterns.len());
    for &pattern in patterns {
        let shown = rig.show(pattern)?;
        images.push(steady_average(rig, shown + settle, frames)?);
        progress(float(images.len()) / float(patterns.len()));
    }

    Ok(images)
}

/// Averages `count` images after `start`, skipping any that precede a jump in brightness.
fn steady_average(rig: &mut impl Rig, start: Instant, count: usize) -> Result<Raster> {
    /// Largest difference of the mean level between images of the same pattern.
    const STEADY: f64 = 1.0;
    /// Images to look at before giving up.
    const PATIENCE: usize = 10;

    let mut frames: Vec<Arc<Frame>> = Vec::with_capacity(count);
    let mut after = start;
    for _ in 0..count.max(2) + PATIENCE {
        let frame = rig.frame(after)?;
        after = frame.at;

        if let [only] = frames[..].as_ref()
            && (only.mean() - frame.mean()).abs() > STEADY
        {
            frames.clear();
        }
        frames.push(frame);

        if frames.len() >= count.max(2)
            && let Some(average) = Frame::average(&frames)
        {
            return Ok(average);
        }
    }

    Err(Error::Unsolvable(
        "the brightness keeps changing: switch off flickering lights".to_owned(),
    ))
}

/// Share of pixels that may be overexposed, such as highlights.
const HIGHLIGHTS: f64 = 0.001;
/// Linear light below which the object is not worth capturing.
const TOO_DARK: f64 = 0.05;
/// Generous time for a new exposure and a new pattern to take effect.
const EXPOSURE_DELAY: Duration = Duration::from_millis(600);

/// Adjusts the exposure so that the object is bright but not clipped under `pattern`.
///
/// Some webcams turn black as soon as an exposure time is written. If no time gives an image, the
/// camera's automatic exposure is tried and frozen.
///
/// # Errors
///
/// Returns [`Error::Unsolvable`] if the object stays too dark or too bright, and passes on
/// failures of the rig.
pub fn auto_expose(
    rig: &mut impl Rig,
    pattern: Pattern,
    response: &Response,
    progress: &dyn Fn(f64),
) -> Result<Exposure> {
    rig.show(pattern)?;

    match expose_by_time(rig, response, progress)? {
        Some(exposure) => Ok(Exposure::Time(exposure)),
        None => freeze_exposure(rig, pattern, response),
    }
}

/// Brightness of the object in an image taken once all changes have taken effect.
fn bright_level(rig: &mut impl Rig) -> Result<f64> {
    let frame = rig.frame(Instant::now() + EXPOSURE_DELAY)?;
    Ok(f64::from(frame.bright_level(HIGHLIGHTS)))
}

/// Searches for an exposure time, or returns `None` if the object is dark even at the longest.
fn expose_by_time(
    rig: &mut impl Rig,
    response: &Response,
    progress: &dyn Fn(f64),
) -> Result<Option<i64>> {
    /// Linear light the brightest pixels should reach.
    const TARGET: f64 = 0.7;
    /// Relative error at which the search ends.
    const TOLERANCE: f64 = 0.1;
    /// Most corrections before giving up on a better value.
    const STEPS: usize = 8;

    let (shortest, longest) = (*EXPOSURES.start(), *EXPOSURES.end());
    let mut exposure: i64 = 200;
    let mut light = 0.0;

    for step in 0..STEPS {
        rig.set_exposure(exposure);
        let level = bright_level(rig)?;
        light = response.decode(level);
        progress(float(step + 1) / float(STEPS));

        // A clipped image only tells that the exposure is far too long.
        let correction = if response.is_clipped(level) {
            0.3
        } else {
            (TARGET / light.max(0.01)).min(8.0)
        };
        let next = scale(exposure, correction).clamp(shortest, longest);
        if next == exposure || (correction - 1.0).abs() < TOLERANCE {
            break;
        }
        exposure = next;
    }

    rig.set_exposure(exposure);
    Ok((light >= TOO_DARK).then_some(exposure))
}

/// Freezes the automatic exposure at a level that suits `pattern`.
///
/// Automatic exposure brightens a small object in a dark room too much. Letting it settle under
/// the whole screen instead leaves headroom for the single light.
fn freeze_exposure(rig: &mut impl Rig, pattern: Pattern, response: &Response) -> Result<Exposure> {
    /// Time for the automatic exposure to settle.
    const ADAPTATION: Duration = Duration::from_secs(3);

    for guide in [pattern, Pattern::White] {
        rig.set_automatic_exposure(true);
        let shown = rig.show(guide)?;
        rig.frame(shown + ADAPTATION)?;
        rig.set_automatic_exposure(false);
        rig.show(pattern)?;

        let level = bright_level(rig)?;
        if response.decode(level) < TOO_DARK {
            break;
        }
        if !response.is_clipped(level) {
            return Ok(Exposure::Frozen);
        }
    }

    Err(Error::Unsolvable(
        "no usable exposure found: place a bright, matte object in view, 30 to 50 cm from the \
         monitor"
            .to_owned(),
    ))
}

/// Multiplies an exposure by a positive factor.
fn scale(exposure: i64, factor: f64) -> i64 {
    let exposure = usize::try_from(exposure).unwrap_or(0);
    i64::try_from(index((float(exposure) * factor).round())).unwrap_or(i64::MAX)
}
