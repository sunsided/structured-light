//! The fullscreen window that turns the monitor into a light source.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use eframe::egui::{
    Align2, Color32, Context, CursorIcon, Key, Painter, Rect, Ui, ViewportBuilder, ViewportId,
    pos2, vec2,
};

use super::theme;
use crate::{
    calibrate::{lens, response::STEPS},
    capture::{display::Display, monitor::Monitor},
    num::{float, index, single},
    pattern::{Area, Grid, Pattern},
};

/// How long the identification card stays visible.
const IDENTIFY_TIME: Duration = Duration::from_secs(3);

/// Names of the desktop's monitors. Their position is the index by which egui refers to them.
#[derive(Debug, Clone, Default)]
pub struct Outputs(Arc<Mutex<Vec<String>>>);

impl Outputs {
    /// Replaces the names.
    pub fn set(&self, names: Vec<String>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = names;
    }

    /// Finds the index of a monitor by name.
    #[must_use]
    pub fn position(&self, wanted: impl Fn(&str) -> bool) -> Option<usize> {
        let names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        names.iter().position(|name| wanted(name))
    }
}

/// Identifier of the pattern window.
fn viewport() -> ViewportId {
    ViewportId::from_hash_of("pattern")
}

/// Creates the connection through which a measuring thread controls the pattern window.
#[must_use]
///
/// With `exact`, patterns count only once the window covers the monitor pixel by pixel.
pub fn display(context: &Context, monitor: &Monitor, grid: Grid, exact: bool) -> Arc<Display> {
    let context = context.clone();
    let native = exact.then_some((monitor.width_px, monitor.height_px));

    Arc::new(Display::new(native, grid, move || {
        context.request_repaint_of(viewport());
    }))
}

/// Keeps the pattern window open for this frame; it closes once this is no longer called.
///
/// `abort` is called when the user presses Escape or Space or clicks.
pub fn show(
    context: &Context,
    output: usize,
    display: &Arc<Display>,
    abort: impl Fn() + Send + Sync + 'static,
) {
    let display = Arc::clone(display);

    context.show_viewport_deferred(viewport(), builder(output), move |ui, _| {
        if wants_abort(ui) {
            abort();
        }
        ui.ctx().set_cursor_icon(CursorIcon::None);

        let (pattern, request) = display.wanted();
        let window = ui.ctx().content_rect();
        let scale = ui.ctx().pixels_per_point();
        paint(ui.painter(), window, scale, pattern, &display);

        let physical = window.size() * ui.ctx().pixels_per_point();
        let pixels = |length: f32| index(f64::from(length.round()));
        display.confirm(request, (pixels(physical.x), pixels(physical.y)));
    });
}

/// Whether the user asked to stop in this window.
#[must_use]
pub fn wants_abort(ui: &Ui) -> bool {
    ui.input(|input| {
        input.key_pressed(Key::Escape)
            || input.key_pressed(Key::Space)
            || input.pointer.any_pressed()
    })
}

/// Describes a borderless window that covers one monitor.
fn builder(output: usize) -> ViewportBuilder {
    ViewportBuilder::default()
        .with_title("Structured Light pattern")
        .with_app_id("structured-light")
        .with_decorations(false)
        .with_monitor(output)
}

/// Draws a pattern over the whole window; `scale` is the number of pixels per point.
fn paint(painter: &Painter, window: Rect, scale: f32, pattern: Option<Pattern>, display: &Display) {
    painter.rect_filled(window, 0.0, Color32::BLACK);
    let lit = |area: Area| {
        painter.rect_filled(place(window, area), 0.0, Color32::WHITE);
    };
    let half = |left| Area {
        left,
        top: 0.0,
        width: 0.5,
        height: 1.0,
    };

    match pattern {
        None | Some(Pattern::Black) => {}
        Some(Pattern::White) => lit(Area {
            width: 1.0,
            ..half(0.0)
        }),
        Some(Pattern::Cell(cell)) => lit(display.grid().area(cell)),
        Some(Pattern::LeftHalf) => lit(half(0.0)),
        Some(Pattern::RightHalf) => lit(half(0.5)),
        Some(Pattern::Stripes(step)) => {
            for area in stripes(f64::from(window.width() * scale), step) {
                lit(area);
            }
        }
        Some(Pattern::Board) => paint_board(painter, window, &display.caption()),
    }
}

/// Lit stripes that cover `step` sixteenths of a screen `width` pixels wide.
///
/// Stripes repeat every 64 pixels, so that the few pixels at their edges, which a panel may draw
/// slightly differently, add up to a negligible share.
fn stripes(width: f64, step: u8) -> impl Iterator<Item = Area> {
    /// Repeat of the stripes in pixels.
    const PERIOD: f64 = 64.0;

    let periods = (width / PERIOD).round().max(1.0);
    let lit = f64::from(step) / f64::from(STEPS);

    (0..index(periods)).map(move |period| Area {
        left: float(period) / periods,
        top: 0.0,
        width: lit / periods,
        height: 1.0,
    })
}

/// Draws the calibration board on white, with `caption` below it.
fn paint_board(painter: &Painter, window: Rect, caption: &str) {
    painter.rect_filled(window, 0.0, Color32::WHITE);
    let layout = lens::layout(f64::from(window.width()), f64::from(window.height()));
    let at = |column: usize, row: usize| {
        window.min
            + vec2(
                single(float(column).mul_add(layout.square, layout.left)),
                single(float(row).mul_add(layout.square, layout.top)),
            )
    };

    for row in 0..lens::ROWS {
        for column in (row % 2..lens::COLUMNS).step_by(2) {
            let square = Rect::from_min_max(at(column, row), at(column + 1, row + 1));
            painter.rect_filled(square, 0.0, Color32::BLACK);
        }
    }

    let size = single(layout.square * 0.35);
    painter.text(
        pos2(
            window.center().x,
            window.min.y + single(layout.caption) + size,
        ),
        Align2::CENTER_TOP,
        caption,
        theme::semibold(size),
        Color32::from_gray(40),
    );
}

/// Maps a normalised screen area to whole pixels of the window.
fn place(window: Rect, area: Area) -> Rect {
    let corner = |across: f64, down: f64| {
        let size = window.size();
        window.min
            + vec2(
                (single(across) * size.x).round(),
                (single(down) * size.y).round(),
            )
    };

    Rect::from_min_max(
        corner(area.left, area.top),
        corner(area.left + area.width, area.top + area.height),
    )
}

/// A card that shows which physical monitor belongs to a name.
pub struct Identification {
    /// Index of the monitor.
    output: usize,
    /// Text on the card.
    monitor: Monitor,
    /// When the card disappears.
    until: Instant,
}

impl Identification {
    /// Starts showing the card.
    #[must_use]
    pub fn new(output: usize, monitor: Monitor) -> Self {
        Self {
            output,
            monitor,
            until: Instant::now() + IDENTIFY_TIME,
        }
    }

    /// Draws the card; returns `false` once its time is over.
    #[must_use]
    pub fn show(&self, context: &Context) -> bool {
        let remaining = self.until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        context.request_repaint_after(remaining);

        let monitor = self.monitor.clone();
        context.show_viewport_deferred(viewport(), builder(self.output), move |ui, _| {
            paint_card(ui, &monitor);
        });

        true
    }
}

/// Draws name, size and the edges of the window, so that one sees whether it covers the monitor.
fn paint_card(ui: &Ui, monitor: &Monitor) {
    let window = ui.ctx().content_rect();
    let painter = ui.painter();
    let physical = window.size() * ui.ctx().pixels_per_point();
    let covers = (f64::from(physical.x) - float(monitor.width_px)).abs() < 1.0
        && (f64::from(physical.y) - float(monitor.height_px)).abs() < 1.0;
    let (colour, verdict) = if covers {
        (theme::OK, "pixel-exact")
    } else {
        (theme::WARNING, "scaled: set the display scale to 100 %")
    };

    painter.rect_filled(window, 0.0, theme::BACKGROUND);
    painter.rect_stroke(
        window,
        0.0,
        (4.0, theme::ACCENT),
        eframe::egui::StrokeKind::Inside,
    );
    let line = |offset: f32, text: &str, size: f32, colour| {
        let at = pos2(window.center().x, window.center().y + offset);
        painter.text(
            at,
            Align2::CENTER_CENTER,
            text,
            theme::semibold(size),
            colour,
        );
    };
    line(-70.0, &monitor.name, 96.0, theme::TEXT);
    line(20.0, &monitor.describe(), 32.0, theme::MUTED);
    line(70.0, verdict, 24.0, colour);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Neighbouring cells meet without gap or overlap, also where the grid does not divide evenly.
    #[test]
    fn cells_tile_the_window() {
        let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(1366.0, 768.0));

        for cell in 0..7 {
            let left = place(window, Grid::DEFAULT.area(cell));
            let right = place(window, Grid::DEFAULT.area(cell + 1));
            assert!((left.right() - right.left()).abs() < f32::EPSILON);
        }
    }

    /// Stripes light exactly the requested share of an ultrawide.
    #[test]
    fn stripes_cover_their_share() {
        for step in 0..=STEPS {
            let lit: f64 = stripes(5120.0, step).map(|area| area.width).sum();
            assert!(
                (lit - f64::from(step) / f64::from(STEPS)).abs() < 1e-12,
                "{step}"
            );
        }
    }
}
