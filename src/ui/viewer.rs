//! A zoomable, pannable image.

use eframe::egui::{Color32, Pos2, Rect, Sense, TextureId, Ui, Vec2, pos2, vec2};

use super::theme;

/// Share of the view left free around the content after fitting it.
const FIT_MARGIN: f32 = 0.1;
/// Largest magnification, in points per image pixel.
const MAX_ZOOM: f32 = 40.0;

/// Position and magnification of an image inside its view.
#[derive(Debug, Clone, Copy)]
pub struct Viewer {
    /// Image position shown in the middle of the view, in image pixels.
    centre: Pos2,
    /// Points per image pixel, or `None` to fit `content` into the view.
    zoom: Option<f32>,
    /// Part of the image worth looking at, in image pixels.
    content: Rect,
}

impl Viewer {
    /// Starts out fitted to `content`, in image pixels.
    #[must_use]
    pub fn new(content: Rect) -> Self {
        Self {
            centre: content.center(),
            zoom: None,
            content,
        }
    }

    /// Returns to the fitted view.
    pub fn fit(&mut self) {
        *self = Self::new(self.content);
    }

    /// Draws the image over the remaining space and handles zooming and panning.
    ///
    /// Returns the image position under the pointer, if any.
    pub fn show(&mut self, ui: &mut Ui, texture: TextureId, size: Vec2) -> Option<Pos2> {
        let (view, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let fitted = (view.size() / self.content.size()).min_elem() * (1.0 - FIT_MARGIN);
        let mut zoom = self.zoom.unwrap_or(fitted);

        if response.double_clicked() {
            self.fit();
            zoom = fitted;
        }
        if response.dragged() {
            self.centre -= response.drag_delta() / zoom;
            self.zoom = Some(zoom);
        }
        if let Some(pointer) = response.hover_pos() {
            let factor = ui
                .input(|input| input.zoom_delta() * (input.smooth_scroll_delta().y / 300.0).exp());
            if (factor - 1.0).abs() > f32::EPSILON {
                let anchor = self.centre + (pointer - view.center()) / zoom;
                zoom = (zoom * factor).clamp(fitted.min(1.0) * 0.5, MAX_ZOOM);
                self.centre = anchor - (pointer - view.center()) / zoom;
                self.zoom = Some(zoom);
            }
        }

        let origin = view.center() - self.centre.to_vec2() * zoom;
        let painter = ui.painter_at(view);
        painter.rect_filled(view, theme::CARD_RADIUS, Color32::BLACK);
        painter.image(
            texture,
            Rect::from_min_size(origin, size * zoom),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );

        response
            .hover_pos()
            .map(|pointer| ((pointer - origin) / zoom).to_pos2())
            .filter(|position| {
                Rect::from_min_size(Pos2::ZERO, size - vec2(0.01, 0.01)).contains(*position)
            })
    }
}
