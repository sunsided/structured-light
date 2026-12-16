//! Timing and exposure against a simulated monitor and camera with a virtual clock.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use structured_light::{
    capture::{
        camera::{FRAME_PERIOD, Frame},
        rig::{Exposure, Rig, auto_expose, capture_sequence, measure_timing},
    },
    error::{Error, Result},
    num::{float, level8},
    pattern::Pattern,
    radiometry::Response,
};

/// Delay between drawing a pattern and the light changing.
const DISPLAY_DELAY: Duration = Duration::from_millis(60);
/// Delay between the end of an exposure and the arrival of the image.
const TRANSFER_DELAY: Duration = Duration::from_millis(30);

/// A monitor and a camera that lag behind like real ones.
struct Simulated {
    /// Arrival of the previous image; the only clock there is.
    now: Instant,
    /// When the light changed, and whether it is on from then on.
    changes: Vec<(Instant, bool)>,
    /// Exposure in units of 100 microseconds.
    exposure: i64,
    /// Linear light at an exposure of one unit.
    brightness: f64,
    /// Whether writing an exposure time blacks out the camera until it was automatic again.
    is_faulty: bool,
    /// Whether the last write did so.
    is_blind: bool,
}

impl Simulated {
    /// Starts in the dark.
    fn new(brightness: f64) -> Self {
        let now = Instant::now();
        Self {
            now,
            changes: vec![(now, false)],
            exposure: 500,
            brightness,
            is_faulty: false,
            is_blind: false,
        }
    }

    /// Length of the exposure.
    fn exposure_time(&self) -> Duration {
        Duration::from_micros(u64::try_from(self.exposure).expect("positive") * 100)
    }

    /// Share of an exposure ending at `end` during which the light was on.
    fn lit_share(&self, end: Instant) -> f64 {
        /// Points in time at which the light is sampled.
        const SAMPLES: u32 = 50;

        let start = end.checked_sub(self.exposure_time()).expect("after boot");
        let is_lit = |at: Instant| {
            let past = self.changes.iter().rev().find(|(change, _)| *change <= at);
            past.is_some_and(|&(_, lit)| lit)
        };
        let lit = (0..SAMPLES)
            .filter(|&sample| is_lit(start + self.exposure_time() * sample / SAMPLES))
            .count();

        float(lit) / f64::from(SAMPLES)
    }
}

impl Rig for Simulated {
    fn show(&mut self, pattern: Pattern) -> Result<Instant> {
        self.now += Duration::from_millis(7);
        let lit = pattern != Pattern::Black;
        self.changes.push((self.now + DISPLAY_DELAY, lit));

        Ok(self.now)
    }

    fn frame(&mut self, after: Instant) -> Result<Arc<Frame>> {
        while self.now <= after {
            self.now += FRAME_PERIOD;
        }

        let end = self.now.checked_sub(TRANSFER_DELAY).expect("after boot");
        let units = float(usize::try_from(self.exposure).expect("positive"));
        let gain = if self.is_blind { 0.0 } else { self.brightness };
        let light = gain * units * self.lit_share(end);
        let level = level8(Response::nominal().encode(light));

        Ok(Arc::new(Frame {
            luma: vec![level; 64],
            width: 8,
            at: self.now,
            sequence: 0,
        }))
    }

    fn set_exposure(&mut self, exposure: i64) {
        self.exposure = exposure;
        self.is_blind = self.is_faulty;
    }

    fn set_automatic_exposure(&mut self, automatic: bool) {
        if automatic {
            self.exposure = 400;
            self.is_blind = false;
        }
    }
}

/// The settle time is never shorter than the true delay, so no mixed image can be accepted, and
/// not much longer either.
#[test]
fn settle_time_covers_the_delay() {
    let mut rig = Simulated::new(0.001);
    let timing =
        measure_timing(&mut rig, Pattern::White, &|_| {}).expect("the light change is visible");
    let delay = DISPLAY_DELAY + TRANSFER_DELAY + rig.exposure_time();

    assert!(timing.settle() >= delay, "{timing:?}");
    assert!(timing.settle() <= delay + 2 * FRAME_PERIOD, "{timing:?}");
    assert!(timing.spread() <= FRAME_PERIOD, "{timing:?}");
}

/// A camera that looks elsewhere is reported instead of yielding a meaningless time.
#[test]
fn unseen_light_is_reported() {
    let outcome = measure_timing(&mut Simulated::new(0.0), Pattern::White, &|_| {});

    assert!(matches!(outcome, Err(Error::Unsolvable(_))));
}

/// Dim and bright objects both end up well exposed.
#[test]
fn exposure_adapts_to_the_object() {
    for brightness in [0.0008, 0.005, 0.1] {
        let mut rig = Simulated::new(brightness);
        let exposure = auto_expose(&mut rig, Pattern::White, &Response::nominal(), &|_| {})
            .expect("the object is bright enough");
        let units = usize::try_from(rig.exposure).expect("positive");
        let light = brightness * float(units);

        assert!((0.5..0.9).contains(&light), "{brightness}: {light}");
        assert_eq!(exposure, Exposure::Time(rig.exposure));
    }
}

/// A camera that goes black when an exposure time is written falls back to its automatic mode.
#[test]
fn faulty_exposure_control_is_avoided() {
    let mut rig = Simulated::new(0.001);
    rig.is_faulty = true;
    let exposure = auto_expose(&mut rig, Pattern::White, &Response::nominal(), &|_| {})
        .expect("the automatic exposure works");

    assert_eq!(exposure, Exposure::Frozen);
    assert!(!rig.is_blind);
}

/// An object that stays dark at the longest exposure is reported.
#[test]
fn hopeless_exposure_is_reported() {
    let mut rig = Simulated::new(0.000_01);
    let outcome = auto_expose(&mut rig, Pattern::White, &Response::nominal(), &|_| {});

    assert!(matches!(outcome, Err(Error::Unsolvable(_))));
}

/// No image mixes two patterns, even if the settle time was measured too short.
#[test]
fn captured_images_show_one_pattern() {
    let patterns = [
        Pattern::Black,
        Pattern::Cell(0),
        Pattern::Black,
        Pattern::Cell(1),
    ];
    let lit = Response::nominal().encode(0.5);

    for settle in [300, 150] {
        let mut rig = Simulated::new(0.001);
        let settle = Duration::from_millis(settle);
        let images = capture_sequence(&mut rig, &patterns, settle, 4, &|_| {})
            .expect("the simulated light is steady");

        for (pattern, image) in patterns.iter().zip(&images) {
            let expected = if *pattern == Pattern::Black {
                16.0
            } else {
                lit
            };
            let level = f64::from(image.data[0]);
            assert!((level - expected).abs() < 1.0, "{pattern:?}: {level}");
        }
    }
}
