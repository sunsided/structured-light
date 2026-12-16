//! Navigation between the screens.

use eframe::egui::{
    Align, CentralPanel, Color32, CursorIcon, Frame, Layout, Margin, Panel, RichText, Sense, Ui,
    Vec2, ViewportCommand, vec2,
};
use eframe::egui_wgpu::RenderState;
use egui_phosphor::regular as icon;

use super::{
    capture::Capture,
    log_view,
    pattern_window::{Outputs, wants_abort},
    results::Results,
    setup::Setup,
    theme, widgets,
};
use crate::capture::controls;

/// Width of the navigation rail in points.
const RAIL_WIDTH: f32 = 220.0;

/// The steps from hardware to mesh, in the order in which one goes through them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// Choosing camera and monitor.
    Setup,
    /// Measuring lens, response and geometry.
    Calibrate,
    /// Taking the images.
    Capture,
    /// Looking at the reconstruction.
    Results,
}

impl Screen {
    /// All screens in navigation order.
    pub const ALL: [Self; 4] = [Self::Setup, Self::Calibrate, Self::Capture, Self::Results];

    /// Name in the navigation rail.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Setup => "Setup",
            Self::Calibrate => "Calibrate",
            Self::Capture => "Capture",
            Self::Results => "Results",
        }
    }

    /// Icon in the navigation rail.
    fn icon(self) -> &'static str {
        match self {
            Self::Setup => icon::MONITOR,
            Self::Calibrate => icon::CHECKERBOARD,
            Self::Capture => icon::APERTURE,
            Self::Results => icon::CUBE,
        }
    }

    /// What the screen is for.
    fn purpose(self) -> &'static str {
        match self {
            Self::Setup => "Choose the camera and the monitor that lights the object.",
            Self::Calibrate => "Measure the lens, the camera response and the geometry.",
            Self::Capture => "Light the object from every part of the screen.",
            Self::Results => "Inspect and export the reconstructed surface.",
        }
    }
}

/// The whole application state.
pub struct App {
    /// The visible screen.
    pub screen: Screen,
    /// The Setup screen.
    pub setup: Setup,
    /// The Capture screen.
    pub capture: Capture,
    /// The Results screen.
    pub results: Results,
    /// Whether the window is blacked out for a measurement.
    dark: bool,
    /// Whether the log drawer is open.
    log_open: bool,
}

impl Default for App {
    fn default() -> Self {
        Self {
            screen: Screen::Setup,
            setup: Setup::default(),
            capture: Capture::default(),
            dark: false,
            results: Results::default(),
            log_open: false,
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

impl App {
    /// Starts with the connected devices. `outputs` provides the desktop's monitor indices and
    /// `gpu` enables the 3D view.
    #[must_use]
    pub fn connected(outputs: Outputs, gpu: Option<RenderState>) -> Self {
        if let Err(error) = controls::recover() {
            log::warn!("cannot restore the camera settings of the last session: {error}");
        }

        let mut app = Self::default();
        if let Some(gpu) = gpu {
            app.results.enable_3d(gpu);
        }
        app.setup.outputs = outputs;
        app.setup.rescan();
        app.capture.load();

        app
    }

    /// Hides the window while measuring, because it lights the object too.
    fn update_darkness(&mut self, ui: &Ui) {
        let dark = self.setup.is_measuring();
        if dark == self.dark {
            return;
        }

        self.dark = dark;
        let command = match self.setup.other_output() {
            Some(output) if dark => ViewportCommand::SetMonitor(output),
            // With a single monitor, the pattern window covers this one anyway.
            None if dark => return,
            _ => ViewportCommand::Fullscreen(false),
        };
        ui.ctx().send_viewport_cmd(command);
    }
}

impl App {
    /// Draws rail, log drawer and the current screen.
    pub fn show(&mut self, ui: &mut Ui) {
        self.setup.update(ui.ctx());
        if let Some(set) = self.setup.take_capture() {
            self.screen = Screen::Results;
            self.results.solve_capture(ui.ctx(), set);
        }
        self.update_darkness(ui);
        if self.dark {
            ui.painter()
                .rect_filled(ui.ctx().content_rect(), 0.0, Color32::BLACK);
            ui.ctx().set_cursor_icon(CursorIcon::None);
            if wants_abort(ui) {
                self.setup.abort();
            }
            return;
        }

        Panel::left("rail")
            .exact_size(RAIL_WIDTH)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(theme::PANEL)
                    .inner_margin(Margin::same(12)),
            )
            .show(ui, |ui| self.show_rail(ui));

        if self.log_open {
            Panel::bottom("log")
                .exact_size(180.0)
                .resizable(false)
                .frame(
                    Frame::new()
                        .fill(theme::PANEL)
                        .inner_margin(Margin::same(16)),
                )
                .show(ui, log_view::show);
        }

        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::BACKGROUND)
                    .inner_margin(Margin::same(24)),
            )
            .show(ui, |ui| self.show_screen(ui));
    }

    /// Draws the navigation rail.
    fn show_rail(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(
                RichText::new(icon::CIRCLE_HALF)
                    .size(22.0)
                    .color(theme::ACCENT),
            );
            ui.label(RichText::new("Structured Light").font(theme::semibold(16.0)));
        });
        ui.add_space(16.0);

        ui.spacing_mut().item_spacing.y = 4.0;
        for screen in Screen::ALL {
            if rail_item(ui, screen.icon(), screen.label(), screen == self.screen) {
                self.screen = screen;
            }
        }

        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            if rail_item(ui, icon::TERMINAL_WINDOW, "Log", self.log_open) {
                self.log_open = !self.log_open;
            }
        });
    }

    /// Draws the title and body of the current screen.
    fn show_screen(&mut self, ui: &mut Ui) {
        ui.heading(self.screen.label());
        ui.label(RichText::new(self.screen.purpose()).color(theme::MUTED));
        ui.add_space(8.0);

        match self.screen {
            Screen::Results => self.results.show(ui),
            Screen::Setup => self.setup.show(ui),
            Screen::Capture => {
                if self.capture.show(ui, &mut self.setup) {
                    self.screen = Screen::Setup;
                }
            }
            Screen::Calibrate => self.show_unavailable(ui),
        }
    }

    /// Stands in for screens that do not exist yet.
    fn show_unavailable(&mut self, ui: &mut Ui) {
        widgets::empty_state(
            ui,
            self.screen.icon(),
            "Not available yet",
            "Until then, simulated captures exercise the same solver.",
            |ui| {
                if widgets::primary_button(ui, icon::CUBE, "Go to Results").clicked() {
                    self.screen = Screen::Results;
                }
            },
        );
    }
}

/// Draws one entry of the rail; returns whether it was clicked.
fn rail_item(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> bool {
    let size = Vec2::new(ui.available_width(), 40.0);
    let (area, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        eframe::egui::WidgetInfo::selected(eframe::egui::Role::Button, true, selected, label)
    });

    let highlighted = selected || response.hovered() || response.has_focus();
    if highlighted {
        ui.painter()
            .rect_filled(area, theme::CONTROL_RADIUS, theme::RAISED);
    }

    let (icon_colour, text_colour) = if selected {
        (theme::ACCENT, theme::TEXT)
    } else {
        (theme::MUTED, theme::MUTED)
    };
    let middle = area.left_center();
    let anchor = eframe::egui::Align2::LEFT_CENTER;
    let painter = ui.painter();
    painter.text(
        middle + vec2(12.0, 0.0),
        anchor,
        icon,
        eframe::egui::FontId::proportional(18.0),
        icon_colour,
    );
    painter.text(
        middle + vec2(42.0, 0.0),
        anchor,
        label,
        eframe::egui::FontId::proportional(14.0),
        text_colour,
    );

    response.clicked()
}
