//! Chooses camera and monitor, shows the live image and measures exposure and timing.

mod calibration;

use std::sync::{Arc, atomic::Ordering};

use eframe::egui::{
    Align, Color32, ColorImage, Context, DragValue, Frame as Panelled, Layout, Margin, Panel, Rect,
    RichText, ScrollArea, Sense, Slider, TextureHandle, TextureOptions, Ui, pos2, vec2,
};
use egui_phosphor::regular as icon;

use super::{
    pattern_window::{self, Identification, Outputs},
    theme, widgets,
    worker::{Handle, Job},
};
use crate::{
    calibrate::Calibration,
    capture::{
        Set,
        camera::{self, Camera, EXPOSURES, Frame},
        display::Display,
        monitor::{self, Monitor},
        rig::{self, Exposure, Hardware, Timing},
    },
    error::{Error, Result},
    num::{float, single},
    pattern::{Grid, Pattern},
    project::{self, Plan},
    radiometry::Response,
};

/// Width of the side panel in points.
const SIDE_WIDTH: f32 = 340.0;
/// Curvature of the monitor this tool was designed around, in millimetres.
const DEFAULT_RADIUS: f64 = 3800.0;
/// Largest focus position offered; cameras clamp it to their own range.
const MAX_FOCUS: i64 = 40;

/// What a measurement yields.
enum Measured {
    /// Exposure and timing were checked.
    Checked(Checked),
    /// An object was captured, which includes the check.
    Captured(Checked, Box<Set>),
    /// The camera was calibrated; the result is already stored.
    Calibrated(Box<Calibration>),
}

/// What the setup check found out.
#[derive(Debug, Clone)]
struct Checked {
    /// Exposure in effect.
    exposure: Exposure,
    /// Delay between monitor and camera.
    timing: Timing,
}

/// The newest image, prepared for drawing.
struct Preview {
    /// Driver's number of the image.
    sequence: u32,
    /// The image with overexposed parts marked.
    texture: TextureHandle,
    /// Pixel count per brightness.
    histogram: [usize; 256],
    /// Brightness that nearly all pixels stay below.
    peak: u8,
    /// Share of overexposed pixels.
    clipped: f64,
}

/// A running check and its pattern window.
struct Check {
    /// The measurement.
    job: Job<Measured>,
    /// Connection to the pattern window.
    display: Arc<Display>,
    /// Index of the monitor with the pattern window.
    output: usize,
    /// Name of that monitor.
    monitor: String,
}

/// State of the Setup screen.
#[derive(Default)]
pub struct Setup {
    /// Connected monitors, widest first.
    pub monitors: Vec<Monitor>,
    /// Connected cameras.
    pub cameras: Vec<camera::Info>,
    /// The desktop's monitor indices.
    pub outputs: Outputs,
    /// Position of the chosen monitor in `monitors`.
    monitor: usize,
    /// Radius of curvature of the chosen monitor in millimetres, or `None` before it is set.
    radius: Option<f64>,
    /// The running camera.
    camera: Option<Arc<Camera>>,
    /// Calibration of the running camera.
    calibration: Calibration,
    /// The newest image.
    preview: Option<Preview>,
    /// The running check.
    check: Option<Check>,
    /// Result of the last check.
    checked: Option<Checked>,
    /// A finished capture, until it is picked up.
    captured: Option<Set>,
    /// The identification card, while visible.
    identification: Option<Identification>,
    /// Message of the last failure, until dismissed.
    failure: Option<String>,
}

impl Setup {
    /// Looks for cameras and monitors.
    pub fn rescan(&mut self) {
        self.cameras = camera::list();
        match monitor::list() {
            Ok(monitors) => self.monitors = monitors,
            Err(error) => self.failure = Some(error.to_string()),
        }
        self.monitor = self.monitor.min(self.monitors.len().saturating_sub(1));
    }

    /// Whether the room has to stay dark because a measurement is running.
    #[must_use]
    pub fn is_measuring(&self) -> bool {
        self.check.is_some()
    }

    /// Index of a monitor that does not show patterns, for the control window to hide on.
    #[must_use]
    pub fn other_output(&self) -> Option<usize> {
        let used = match &self.check {
            Some(check) => &check.monitor,
            None => &self.monitors.get(self.monitor)?.name,
        };
        self.outputs.position(|name| name != used)
    }

    /// Stops a running measurement.
    pub fn abort(&self) {
        if let Some(check) = &self.check {
            check.job.cancel();
        }
    }

    /// Takes over finished work and keeps the extra windows open. Runs on every frame, whatever
    /// screen is visible.
    pub fn update(&mut self, context: &Context) {
        if let Some(outcome) = self.check.as_ref().and_then(|check| check.job.poll()) {
            self.check = None;
            match outcome {
                Ok(measured) => self.take_over(measured),
                Err(Error::Cancelled) => log::info!("measurement cancelled"),
                Err(error) => {
                    log::error!("{error}");
                    self.failure = Some(error.to_string());
                }
            }
        }

        if let Some(check) = &self.check {
            let cancel = check.job.cancel_flag();
            let wake = context.clone();
            pattern_window::show(context, check.output, &check.display, move || {
                cancel.store(true, Ordering::Relaxed);
                wake.request_repaint();
            });
        } else if let Some(card) = &self.identification
            && !card.show(context)
        {
            self.identification = None;
        }
    }

    /// Keeps the results of a finished measurement.
    fn take_over(&mut self, measured: Measured) {
        let checked = match measured {
            Measured::Checked(checked) => checked,
            Measured::Captured(checked, set) => {
                self.captured = Some(*set);
                checked
            }
            Measured::Calibrated(calibration) => {
                log::info!("calibration stored");
                self.calibration = *calibration;
                return;
            }
        };

        log::info!(
            "exposure {}, settle time {} ms, spread {} ms",
            describe(checked.exposure),
            checked.timing.settle().as_millis(),
            checked.timing.spread().as_millis()
        );
        self.checked = Some(checked);
    }

    /// Starts a camera, replacing the running one.
    fn open(&mut self, context: &Context, info: camera::Info) {
        self.close();
        self.calibration = Calibration::load(&info.bus);
        let wake = context.clone();
        self.camera = Some(Arc::new(Camera::start(info, move || {
            wake.request_repaint();
        })));
    }

    /// Stops the camera, which restores its settings.
    fn close(&mut self) {
        self.camera = None;
        self.preview = None;
        self.checked = None;
        self.calibration = Calibration::default();
        self.failure = None;
    }

    /// Hands over a finished capture.
    pub fn take_capture(&mut self) -> Option<Set> {
        self.captured.take()
    }

    /// Whether camera and monitor are ready to measure.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.preview.is_some() && self.camera.is_some() && !self.monitors.is_empty()
    }

    /// Adjusts the exposure and measures the timing with the real monitor.
    fn start_check(&mut self, context: &Context) {
        let title = "Checking exposure and timing";
        self.measure(context, title, Grid::DEFAULT, |rig, handle| {
            check(rig, Grid::DEFAULT, None, handle).map(Measured::Checked)
        });
    }

    /// Captures the object as described by `plan`.
    pub fn start_capture(&mut self, context: &Context, plan: Plan) {
        let Some(monitor) = self.monitors.get(self.monitor) else {
            return;
        };
        let screen = monitor.screen(self.radius.unwrap_or(DEFAULT_RADIUS));
        let timing = self.checked.as_ref().map(|checked| checked.timing.clone());
        let grid = plan.mode.grid();
        let calibration = self.calibration.clone();

        self.measure(context, "Capturing", grid, move |rig, handle| {
            let checked = check(rig, grid, timing, handle)?;
            let info = plan.info(screen, &calibration, rig.camera.settings().focus);
            let images = rig::capture_sequence(
                rig,
                &info.patterns,
                checked.timing.settle(),
                plan.mode.frames(),
                &|share| handle.report(share),
            )?;
            let set = Set { info, images };
            set.save(&project::next_folder()?)?;

            Ok(Measured::Captured(checked, Box::new(set)))
        });
    }

    /// Opens the pattern window on the chosen monitor and runs `work` with it and the camera.
    fn measure(
        &mut self,
        context: &Context,
        title: &'static str,
        grid: Grid,
        work: impl FnOnce(&mut Hardware, &Handle) -> Result<Measured> + Send + 'static,
    ) {
        self.measure_on(context, title, self.monitor, grid, true, work);
    }

    /// Opens the pattern window on the monitor at position `index` of `monitors` and runs `work`
    /// with it and the camera. With `exact`, patterns count only at the monitor's native size.
    fn measure_on(
        &mut self,
        context: &Context,
        title: &'static str,
        index: usize,
        grid: Grid,
        exact: bool,
        work: impl FnOnce(&mut Hardware, &Handle) -> Result<Measured> + Send + 'static,
    ) {
        let (Some(camera), Some(monitor)) = (&self.camera, self.monitors.get(index)) else {
            return;
        };
        let Some(output) = self.outputs.position(|name| name == monitor.name) else {
            self.failure = Some(format!("the desktop does not list {}", monitor.name));
            return;
        };

        let display = pattern_window::display(context, monitor, grid, exact);
        let (camera, remote) = (Arc::clone(camera), Arc::clone(&display));
        let job = Job::spawn(context, title, move |handle| {
            let mut rig = Hardware {
                camera,
                display: remote,
                cancel: Arc::clone(&handle.cancel),
            };
            work(&mut rig, handle)
        });

        self.failure = None;
        self.identification = None;
        self.check = Some(Check {
            job,
            display,
            output,
            monitor: monitor.name.clone(),
        });
    }

    /// Prepares an image for drawing.
    pub fn show_frame(&mut self, context: &Context, frame: &Frame) {
        /// Share of pixels ignored as outliers.
        const OUTLIERS: f64 = 0.001;

        let response = Response::nominal();
        let histogram = frame.histogram();
        let clipped: usize = (0..=u8::MAX)
            .zip(histogram)
            .filter(|&(level, _)| response.is_clipped(f64::from(level)))
            .map(|(_, count)| count)
            .sum();

        self.preview = Some(Preview {
            sequence: frame.sequence,
            texture: context.load_texture(
                "preview",
                zebra(frame, &response),
                TextureOptions::LINEAR,
            ),
            histogram,
            peak: frame.bright_level(OUTLIERS),
            clipped: float(clipped) / float(frame.luma.len().max(1)),
        });
    }

    /// Takes the newest image from the camera.
    fn refresh_preview(&mut self, context: &Context) {
        let Some(camera) = &self.camera else {
            return;
        };

        if let Some(failure) = camera.failure() {
            self.close();
            self.failure = Some(failure);
            return;
        }

        if let Some(frame) = camera.latest()
            && self
                .preview
                .as_ref()
                .is_none_or(|preview| preview.sequence != frame.sequence)
        {
            self.show_frame(context, &frame);
        }
    }

    /// Draws the last failure, if any.
    pub fn show_failure(&mut self, ui: &mut Ui) {
        if let Some(failure) = &self.failure
            && widgets::error_banner(ui, failure)
        {
            self.failure = None;
        }
    }

    /// Draws the screen.
    pub fn show(&mut self, ui: &mut Ui) {
        self.refresh_preview(ui.ctx());
        self.show_failure(ui);

        Panel::right("devices")
            .exact_size(SIDE_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(Panelled::new().inner_margin(Margin {
                left: 16,
                ..Margin::ZERO
            }))
            .show(ui, |ui| {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    self.show_cameras(ui);
                    self.show_monitors(ui);
                    if self.camera.is_some() {
                        self.show_controls(ui);
                    }
                });
            });

        self.show_preview(ui);
    }

    /// Draws the list of cameras.
    fn show_cameras(&mut self, ui: &mut Ui) {
        let running = self.camera.as_ref().map(|camera| camera.info.clone());
        let mut chosen = None;

        widgets::card(ui, |ui| {
            ui.horizontal(|ui| {
                widgets::caption(ui, "CAMERA");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .small_button(icon::ARROWS_CLOCKWISE)
                        .on_hover_text("Look for devices again")
                        .clicked()
                    {
                        self.rescan();
                    }
                });
            });
            if self.cameras.is_empty() {
                ui.label(RichText::new("No usable camera found.").color(theme::MUTED));
            }
            for info in &self.cameras {
                let selected = running.as_ref() == Some(info);
                let detail = info.path.display().to_string();
                if widgets::choice(ui, icon::WEBCAM, &info.name, &detail, selected) && !selected {
                    chosen = Some(info.clone());
                }
            }
            if running.is_some() && widgets::ghost_button(ui, icon::STOP, "Stop camera").clicked() {
                self.close();
            }
        });

        if let Some(info) = chosen {
            self.open(ui.ctx(), info);
        }
    }

    /// Draws the list of monitors.
    fn show_monitors(&mut self, ui: &mut Ui) {
        widgets::card(ui, |ui| {
            widgets::caption(ui, "LIGHT SOURCE");
            for (position, monitor) in self.monitors.iter().enumerate() {
                let selected = position == self.monitor;
                let detail = monitor.describe();
                if widgets::choice(ui, icon::MONITOR, &monitor.name, &detail, selected) && !selected
                {
                    self.monitor = position;
                    self.checked = None;
                }
            }

            ui.horizontal(|ui| {
                let label = ui.label(RichText::new("Curvature radius").color(theme::MUTED));
                let mut radius = self.radius.unwrap_or(DEFAULT_RADIUS);
                let field = DragValue::new(&mut radius)
                    .range(500.0..=1.0e6)
                    .speed(10.0)
                    .suffix(" mm");
                if ui.add(field).labelled_by(label.id).changed() {
                    self.radius = Some(radius);
                }
            });

            if widgets::ghost_button(ui, icon::SCAN, "Identify").clicked()
                && let Some(monitor) = self.monitors.get(self.monitor)
            {
                let output = self.outputs.position(|name| name == monitor.name);
                self.identification =
                    output.map(|output| Identification::new(output, monitor.clone()));
            }
        });
    }

    /// Draws exposure and focus.
    fn show_controls(&self, ui: &mut Ui) {
        let Some(camera) = &self.camera else {
            return;
        };
        let settings = camera.settings();

        widgets::card(ui, |ui| {
            ui.horizontal(|ui| {
                widgets::caption(ui, "IMAGE");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let text = format!("{}  Automatics locked", icon::LOCK_SIMPLE);
                    ui.label(RichText::new(text).small().color(theme::OK));
                });
            });

            if let Some(mut exposure) = settings.exposure {
                let slider = Slider::new(&mut exposure, EXPOSURES)
                    .logarithmic(true)
                    .custom_formatter(|value, _| format!("{:.1} ms", value / 10.0))
                    .custom_parser(|text| {
                        let number = text.trim_end_matches("ms").trim();
                        number.parse::<f64>().ok().map(|value| value * 10.0)
                    });
                widgets::labelled(ui, "Exposure", slider);
                if Some(exposure) != settings.exposure {
                    camera.set_exposure(exposure);
                }
                if exposure < 500 {
                    let text = "Below 50 ms, the monitor's refresh may cause bands.";
                    ui.label(RichText::new(text).small().color(theme::WARNING));
                }
            } else {
                let text = "Exposure: chosen by the camera and frozen.";
                ui.label(RichText::new(text).color(theme::MUTED));
            }
            if let Some(mut focus) = settings.focus {
                widgets::labelled(ui, "Focus", Slider::new(&mut focus, 0..=MAX_FOCUS));
                if Some(focus) != settings.focus {
                    camera.set_focus(focus);
                }
            }
        });
    }

    /// Draws the live image with its brightness figures and the main action.
    fn show_preview(&mut self, ui: &mut Ui) {
        /// Space below the image for histogram, figures and button.
        const FOOTER: f32 = 190.0;

        let Some(preview) = &self.preview else {
            let (title, text) = if self.camera.is_some() {
                ("Starting the camera", "The first image takes a moment.")
            } else {
                (
                    "No camera selected",
                    "Choose one on the right. Its settings are restored when you are done.",
                )
            };
            widgets::empty_state(ui, icon::WEBCAM, title, text, |_| {});
            return;
        };

        let size = preview.texture.resolution_vec2();
        let space = ui.available_size() - vec2(0.0, FOOTER);
        let scale = (space / size).min_elem().max(0.05);
        let (area, _) = ui.allocate_exact_size(size * scale, Sense::hover());
        ui.painter().image(
            preview.texture.id(),
            area,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );

        ui.add_space(4.0);
        show_histogram(ui, &preview.histogram, area.width());
        ui.horizontal(|ui| {
            show_figures(ui, preview);
            if let Some(checked) = &self.checked {
                let text = format!(
                    "{}  Checked: settles in {} ms, spread {} ms",
                    icon::CHECK_CIRCLE,
                    checked.timing.settle().as_millis(),
                    checked.timing.spread().as_millis()
                );
                ui.label(RichText::new(text).color(theme::OK));
            }
        });

        if self.camera.is_some() {
            ui.horizontal(|ui| {
                if widgets::primary_button(ui, icon::TIMER, "Check exposure and timing").clicked() {
                    self.start_check(&ui.ctx().clone());
                }
                let hint = "Both screens go dark. Esc stops.";
                ui.label(RichText::new(hint).color(theme::MUTED));
            });
        }
    }
}

/// Adjusts the exposure for a single cell of `grid` and measures the timing unless it is known.
fn check(
    rig: &mut Hardware,
    grid: Grid,
    timing: Option<Timing>,
    handle: &Handle,
) -> Result<Checked> {
    let lit = Pattern::Cell(grid.centre());
    let exposure = rig::auto_expose(rig, lit, &Response::nominal(), &|share| {
        handle.report(share / 2.0);
    })?;
    let timing = match timing {
        Some(timing) => timing,
        None => rig::measure_timing(rig, lit, &|share| handle.report(0.5 + share / 2.0))?,
    };

    Ok(Checked { exposure, timing })
}

/// Exposure as text.
fn describe(exposure: Exposure) -> String {
    match exposure {
        Exposure::Time(units) => {
            let units = u32::try_from(units).unwrap_or(0);
            format!("{:.1} ms", f64::from(units) / 10.0)
        }
        Exposure::Frozen => "frozen automatic".to_owned(),
    }
}

/// Draws how brightly exposed the image is.
fn show_figures(ui: &mut Ui, preview: &Preview) {
    ui.label(RichText::new("Peak").color(theme::MUTED));
    ui.monospace(preview.peak.to_string());
    ui.add_space(12.0);
    ui.label(RichText::new("Overexposed").color(theme::MUTED));

    let colour = if preview.clipped > 0.001 {
        theme::WARNING
    } else {
        theme::TEXT
    };
    let text = format!("{:.2} %", preview.clipped * 100.0);
    ui.label(RichText::new(text).monospace().color(colour));
    ui.add_space(12.0);
}

/// Draws the distribution of brightness on a logarithmic scale, so that small objects in a dark
/// room remain visible.
fn show_histogram(ui: &mut Ui, histogram: &[usize; 256], width: f32) {
    /// Height in points.
    const HEIGHT: f32 = 56.0;

    let (area, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
    let painter = ui.painter_at(area);
    painter.rect_filled(area, theme::CONTROL_RADIUS, theme::PANEL);

    let height = |count: usize| float(count + 1).ln();
    let tallest = histogram.iter().copied().map(height).fold(1.0, f64::max);
    let step = width / 256.0;
    let response = Response::nominal();

    let mut left = area.left();
    for (level, &count) in (0..=u8::MAX).zip(histogram) {
        let top = area.bottom() - single(height(count) / tallest) * (HEIGHT - 6.0);
        let colour = if response.is_clipped(f64::from(level)) {
            theme::ZEBRA
        } else {
            theme::DATA
        };
        let bar = Rect::from_min_max(pos2(left, top), pos2(left + step, area.bottom()));
        if count > 0 {
            painter.rect_filled(bar, 0.0, colour);
        }
        left += step;
    }
}

/// Converts an image to grey and marks overexposed pixels with diagonal stripes.
fn zebra(frame: &Frame, response: &Response) -> ColorImage {
    /// Width of a stripe in pixels.
    const STRIPE: usize = 6;

    let height = frame.luma.len() / frame.width;
    let pixels = frame
        .luma
        .iter()
        .enumerate()
        .map(|(pixel, &level)| {
            let diagonal = pixel % frame.width + pixel / frame.width;
            let striped = (diagonal / STRIPE).is_multiple_of(2);
            if striped && response.is_clipped(f64::from(level)) {
                theme::ZEBRA
            } else {
                Color32::from_gray(level)
            }
        })
        .collect();

    ColorImage::new([frame.width, height], pixels)
}
