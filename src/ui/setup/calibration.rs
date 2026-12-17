//! Starts the calibrations of lens and response, which use the same camera and pattern window
//! as every other measurement.

use std::sync::Arc;

use eframe::egui::Context;

use super::{Measured, Setup};
use crate::{
    calibrate::{
        Calibration, Focused,
        lens::{self, Lens},
        response::{self, STEPS},
    },
    capture::{
        camera::{HEIGHT, WIDTH},
        rig::{self, Hardware},
    },
    error::Result,
    pattern::{Grid, Pattern},
    radiometry::Response,
};

/// Images averaged per pattern of the response measurement.
const RESPONSE_FRAMES: usize = 4;

impl Setup {
    /// Calibration of the running camera.
    #[must_use]
    pub fn calibration(&self) -> &Calibration {
        &self.calibration
    }

    /// Focus position of the running camera, or `None` for a fixed focus or no camera.
    #[must_use]
    pub fn focus(&self) -> Option<i64> {
        self.camera
            .as_ref()
            .and_then(|camera| camera.settings().focus)
    }

    /// Position in `monitors` of the monitor to draw the board on: a flat one other than the
    /// pattern monitor, if there is one.
    #[must_use]
    pub fn board_monitor(&self) -> Option<usize> {
        let others = (0..self.monitors.len()).filter(|&index| index != self.monitor);

        others
            .chain([self.monitor])
            .find(|&index| index < self.monitors.len())
    }

    /// Shows the board on [`Self::board_monitor`] and calibrates the lens from views of it.
    pub fn start_lens(&mut self, context: &Context) {
        let Some(index) = self.board_monitor() else {
            return;
        };
        let monitor = &self.monitors[index];
        let square = lens::layout(monitor.width_mm, monitor.height_mm).square;
        let mut calibration = self.calibration.clone();

        self.measure_on(
            context,
            "Calibrating the lens",
            index,
            Grid::DEFAULT,
            false,
            move |rig, handle| {
                let display = Arc::clone(&rig.display);
                let caption = move |text: &str| display.set_caption(text);
                let views = lens::collect(rig, square, &caption, &|share| handle.report(share))?;
                let lens: Lens = lens::solve(&views, WIDTH, HEIGHT)?;
                log::info!("lens: {lens:?}");

                calibration.lens = Some(Focused {
                    lens,
                    focus: rig.camera.settings().focus,
                });
                store(rig, calibration)
            },
        );
    }

    /// Lights the scene with coverage patterns and fits the camera's response.
    pub fn start_response(&mut self, context: &Context) {
        let timing = self.checked.as_ref().map(|checked| checked.timing.clone());
        let mut calibration = self.calibration.clone();

        self.measure(
            context,
            "Measuring the response",
            Grid::DEFAULT,
            move |rig, handle| {
                let report = |share: f64| handle.report(share);
                let white = Pattern::Stripes(STEPS);
                let timing = match timing {
                    Some(timing) => timing,
                    None => rig::measure_timing(rig, white, &|share| report(share * 0.2))?,
                };
                rig::auto_expose(rig, white, &Response::nominal(), &|share| {
                    report(0.2 + share * 0.2);
                })?;

                let patterns = response::sequence();
                let images = rig::capture_sequence(
                    rig,
                    &patterns,
                    timing.settle(),
                    RESPONSE_FRAMES,
                    &|share| report(0.4 + share * 0.6),
                )?;
                let measured = response::fit(&patterns, &images)?;
                log::info!(
                    "response: mismatch {:.2} %, measured up to {:.0} % of the range",
                    measured.mismatch * 100.0,
                    measured.range * 100.0
                );

                calibration.response = Some(measured);
                store(rig, calibration)
            },
        );
    }
}

/// Saves the calibration for the rig's camera.
fn store(rig: &Hardware, calibration: Calibration) -> Result<Measured> {
    calibration.save(&rig.camera.info.bus)?;

    Ok(Measured::Calibrated(Box::new(calibration)))
}
