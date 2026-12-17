//! Calibrates the lens and the response of the running camera.

use eframe::egui::{Color32, RichText, ScrollArea, Sense, Shape, Stroke, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

use super::{setup::Setup, theme, widgets};
use crate::{
    calibrate::{Focused, response::Radiometry},
    num::{float, single},
    radiometry::Response,
};

/// Largest mismatch of the response check that counts as good.
const GOOD_MISMATCH: f64 = 0.02;

/// What the user asked for on this screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Request {
    /// Calibrate the lens.
    Lens,
    /// Measure the response.
    Response,
}

/// Draws the screen and starts what the user asks for.
pub fn show(ui: &mut Ui, setup: &mut Setup) {
    setup.show_failure(ui);

    let request = ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            let mut request = None;
            ui.columns(2, |columns| {
                request = show_lens(&mut columns[0], setup).or(request);
                request = show_response(&mut columns[1], setup).or(request);
            });
            ui.add_space(8.0);
            show_screen_note(ui);
            request
        })
        .inner;

    match request {
        Some(Request::Lens) => setup.start_lens(&ui.ctx().clone()),
        Some(Request::Response) => setup.start_response(&ui.ctx().clone()),
        None => {}
    }
}

/// Draws the lens card; returns a request if its button was clicked.
fn show_lens(ui: &mut Ui, setup: &Setup) -> Option<Request> {
    let lens = setup.calibration().lens;
    let focus = setup.focus();

    widgets::card(ui, |ui| {
        widgets::caption(ui, "LENS");
        match lens {
            Some(focused) => show_lens_figures(ui, &focused, focused.focus == focus),
            None => status(
                ui,
                theme::MUTED,
                "Not calibrated: captures use the field of view from the Capture screen.",
            ),
        }

        ui.add_space(4.0);
        hint(
            ui,
            "The laptop screen shows a checkerboard. Unclip the webcam and hold it 25 to 50 cm in \
             front of it, so that it sees the whole board. Pause at a dozen different \
             angles and places; hints appear below the board. The laptop's own camera cannot see \
             its screen and keeps the nominal lens.",
        );
        action(
            ui,
            setup,
            lens.is_none(),
            icon::CHECKERBOARD,
            "Calibrate lens",
        )
        .then_some(Request::Lens)
    })
}

/// Shows the figures of a calibrated lens; `is_current` tells whether the focus still matches.
fn show_lens_figures(ui: &mut Ui, focused: &Focused, is_current: bool) {
    let camera = focused.lens.camera;
    let field = 2.0 * (float(camera.width) / 2.0 / camera.fx).atan().to_degrees();

    if is_current {
        status(ui, theme::OK, "Calibrated");
    } else {
        status(ui, theme::WARNING, "Calibrated at another focus: not used");
    }
    widgets::readout(ui, "Focal length", &format!("{:.0} px", camera.fx));
    widgets::readout(ui, "Field of view", &format!("{field:.1}°"));
    widgets::readout(
        ui,
        "Principal point",
        &format!("{:.0}, {:.0}", camera.cx, camera.cy),
    );
    widgets::readout(
        ui,
        "Distortion",
        &format!("{:+.3}, {:+.3}", camera.k1, camera.k2),
    );
    widgets::readout(
        ui,
        "Fit",
        &format!("{:.2} px, {} views", focused.lens.rms, focused.lens.views),
    );
}

/// Draws the response card; returns a request if its button was clicked.
fn show_response(ui: &mut Ui, setup: &Setup) -> Option<Request> {
    let measured = setup.calibration().response.as_ref();
    let lens_done = setup.calibration().lens.is_some();

    widgets::card(ui, |ui| {
        widgets::caption(ui, "RESPONSE");
        match measured {
            Some(measured) => show_response_figures(ui, measured),
            None => status(
                ui,
                theme::MUTED,
                "Not measured: captures assume the sRGB curve.",
            ),
        }
        plot(ui, measured.map(|measured| &measured.response));

        ui.add_space(4.0);
        hint(
            ui,
            "Darken the room and point the camera at something still and matte 30 to 60 cm from \
             the ultrawide: a wall, a cushion or a sheet of paper. The ultrawide shows stripes \
             for about 30 s.",
        );
        let is_first = lens_done && measured.is_none();
        action(ui, setup, is_first, icon::CHART_LINE, "Measure response")
            .then_some(Request::Response)
    })
}

/// Shows the quality figures of a measured response.
fn show_response_figures(ui: &mut Ui, measured: &Radiometry) {
    if measured.mismatch < GOOD_MISMATCH {
        status(ui, theme::OK, "Measured");
    } else {
        status(
            ui,
            theme::WARNING,
            "Measured, but inconsistent: measure again",
        );
    }
    widgets::readout(
        ui,
        "Halves against whole",
        &format!("{:.1} %", measured.mismatch * 100.0),
    );
    widgets::readout(
        ui,
        "Measured up to",
        &format!("{:.0} % of the range", measured.range * 100.0),
    );
}

/// Draws the measured curve, if any, over the nominal sRGB curve.
fn plot(ui: &mut Ui, measured: Option<&Response>) {
    /// Points per curve.
    const POINTS: usize = 64;

    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 150.0), Sense::hover());
    let painter = ui.painter_at(area);
    painter.rect_filled(area, f32::from(theme::CONTROL_RADIUS), theme::RAISED);

    let curve = |response: &Response, colour: Color32| {
        let points = (0..=POINTS)
            .map(|step| {
                let share = float(step) / float(POINTS);
                let level = share.mul_add(response.clip - response.black, response.black);
                let light = response.decode(level).clamp(0.0, 1.0);
                pos2(
                    area.left() + single(share) * area.width(),
                    area.bottom() - single(light) * area.height(),
                )
            })
            .collect();
        painter.add(Shape::line(points, Stroke::new(2.0, colour)));
    };

    curve(&Response::nominal(), theme::HAIRLINE.gamma_multiply(2.0));
    if let Some(measured) = measured {
        curve(measured, theme::DATA);
    }

    ui.label(
        RichText::new("Camera level (across) against light (up); grey: sRGB")
            .small()
            .color(theme::MUTED),
    );
}

/// Explains where the screen position comes from.
fn show_screen_note(ui: &mut Ui) {
    widgets::card(ui, |ui| {
        widgets::caption(ui, "SCREEN POSITION");
        hint(
            ui,
            "Comes from the ruler measurements on the Capture screen. Check them first if \
             reconstructions look flat.",
        );
    });
}

/// A status line with a coloured mark.
fn status(ui: &mut Ui, colour: Color32, text: &str) {
    ui.label(RichText::new(format!("{}  {text}", icon::CIRCLE)).color(colour));
}

/// A muted explanatory paragraph.
fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(theme::MUTED));
}

/// The card's button, filled if `is_first` marks it as the next step; or a note while no camera
/// runs. Returns whether it was clicked.
fn action(ui: &mut Ui, setup: &Setup, is_first: bool, icon: &str, label: &str) -> bool {
    ui.add_space(4.0);
    if !setup.is_ready() {
        hint(ui, "Start a camera on the Setup screen first.");
        return false;
    }

    let button = if is_first {
        widgets::primary_button
    } else {
        widgets::ghost_button
    };
    button(ui, icon, label).clicked()
}
