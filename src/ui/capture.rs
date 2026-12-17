//! Describes the subject and the camera's placement, and starts the capture.

use std::ops::RangeInclusive;

use eframe::egui::{DragValue, RichText, ScrollArea, Ui};
use egui_phosphor::regular as icon;

use super::{setup::Setup, theme, widgets};
use crate::{
    geometry::Intrinsics,
    num::float,
    project::{Mode, Plan},
};

/// State of the Capture screen.
#[derive(Default)]
pub struct Capture {
    /// The user's choices.
    plan: Plan,
}

impl Capture {
    /// Restores the choices of the last session.
    pub fn load(&mut self) {
        match Plan::load() {
            Ok(plan) => self.plan = plan,
            Err(error) => log::warn!("starting with default measurements: {error}"),
        }
    }

    /// Draws the screen; returns whether the user wants to go to the Setup screen.
    pub fn show(&mut self, ui: &mut Ui, setup: &mut Setup) -> bool {
        setup.show_failure(ui);

        ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.columns(2, |columns| {
                    self.show_subject(&mut columns[0]);
                    let calibrated = setup.calibration().camera(setup.focus());
                    self.show_mount(&mut columns[1], calibrated);
                });
                ui.add_space(8.0);
                self.show_action(ui, setup)
            })
            .inner
    }

    /// Draws the choice of mode and the distance.
    fn show_subject(&mut self, ui: &mut Ui) {
        widgets::card(ui, |ui| {
            widgets::caption(ui, "SUBJECT");
            let choices = [
                (Mode::Person, icon::USER, "Person", "Fast: hold still"),
                (Mode::Object, icon::CUBE, "Object", "Slower, more accurate"),
            ];
            for (mode, icon, name, hint) in choices {
                let detail = format!("{hint}, about {:.0} s", duration(mode));
                if widgets::choice(ui, icon, name, &detail, self.plan.mode == mode) {
                    self.plan.mode = mode;
                }
            }

            number(
                ui,
                "Distance from lens to subject",
                " mm",
                150.0..=1500.0,
                &mut self.plan.distance,
            );
        });
    }

    /// Draws the form for the camera's placement. The field of view is asked for only without a
    /// `calibrated` lens.
    fn show_mount(&mut self, ui: &mut Ui, calibrated: Option<Intrinsics>) {
        let mount = &mut self.plan.mount;

        widgets::card(ui, |ui| {
            widgets::caption(ui, "CAMERA PLACEMENT");
            ui.label(RichText::new("Measured while facing the monitor.").color(theme::MUTED));
            let fields: [(_, _, RangeInclusive<f64>, _); 4] = [
                (
                    "Lens above screen centre",
                    " mm",
                    -500.0..=800.0,
                    &mut mount.above,
                ),
                (
                    "Lens right of screen centre",
                    " mm",
                    -800.0..=800.0,
                    &mut mount.right,
                ),
                (
                    "Lens in front of screen",
                    " mm",
                    -100.0..=800.0,
                    &mut mount.front,
                ),
                ("Downward tilt", "°", -45.0..=60.0, &mut mount.tilt),
            ];
            for (label, unit, range, value) in fields {
                number(ui, label, unit, range, value);
            }

            let field_of_view = "Horizontal field of view";
            if let Some(camera) = calibrated {
                let degrees = 2.0 * (float(camera.width) / 2.0 / camera.fx).atan().to_degrees();
                widgets::readout(ui, field_of_view, &format!("{degrees:.1}° calibrated"));
            } else {
                number(
                    ui,
                    field_of_view,
                    "°",
                    30.0..=120.0,
                    &mut mount.field_of_view,
                );
            }
        });
    }

    /// Draws the start button, or the way to Setup if no camera runs.
    fn show_action(&self, ui: &mut Ui, setup: &mut Setup) -> bool {
        let is_ready = setup.is_ready();

        widgets::card(ui, |ui| {
            let (title, text) = if is_ready {
                (
                    "Ready",
                    "Darken the room. Both screens go black, then the light moves across the \
                     ultrawide. Esc stops.",
                )
            } else {
                (
                    "No camera running",
                    "Choose a camera on the Setup screen first.",
                )
            };
            ui.label(RichText::new(title).font(theme::semibold(16.0)));
            ui.label(RichText::new(text).color(theme::MUTED));
            if is_ready && self.plan.mode == Mode::Person {
                let text = "Remove glasses, rest your head against something, keep your eyes \
                            closed and breathe calmly.";
                ui.label(RichText::new(text).color(theme::MUTED));
            }
            ui.add_space(4.0);

            if !is_ready {
                return widgets::primary_button(ui, icon::WEBCAM, "Go to Setup").clicked();
            }
            if widgets::primary_button(ui, icon::APERTURE, "Start capture").clicked() {
                if let Err(error) = self.plan.save() {
                    log::warn!("cannot remember the measurements: {error}");
                }
                setup.start_capture(&ui.ctx().clone(), self.plan);
            }
            false
        })
    }
}

/// Estimated time the light moves, in seconds.
fn duration(mode: Mode) -> f64 {
    /// Typical time for a new pattern to reach the camera.
    const SETTLE: f64 = 0.45;
    /// Time between images.
    const FRAME: f64 = 0.1;

    float(mode.grid().cells() + 2) * FRAME.mul_add(float(mode.frames()), SETTLE)
}

/// Draws a number field with its label on the line above.
fn number(ui: &mut Ui, label: &str, unit: &str, range: RangeInclusive<f64>, value: &mut f64) {
    let field = DragValue::new(value)
        .range(range)
        .speed(1.0)
        .max_decimals(1)
        .suffix(unit);
    widgets::labelled(ui, label, field);
}
