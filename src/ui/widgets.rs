//! Building blocks shared by all screens.

use eframe::egui::{
    Align, Align2, Button, Color32, FontId, Frame, Layout, Margin, ProgressBar, Response, RichText,
    Role, Sense, Stroke, StrokeKind, Ui, Widget, WidgetInfo, vec2,
};
use egui_phosphor::regular as icon;

use super::theme;

/// The one filled button of a screen.
pub fn primary_button(ui: &mut Ui, icon: &str, label: &str) -> Response {
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for (state, fill) in [
            (&mut widgets.inactive, theme::ACCENT),
            (&mut widgets.hovered, theme::ACCENT_HOVERED),
            (&mut widgets.active, theme::ACCENT),
        ] {
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke.color = theme::BACKGROUND;
        }

        let text = RichText::new(format!("{icon}  {label}")).font(theme::semibold(14.0));
        ui.add(Button::new(text).min_size(vec2(0.0, 36.0)))
    })
    .inner
}

/// A quiet button for everything that is not the main action.
pub fn ghost_button(ui: &mut Ui, icon: &str, label: &str) -> Response {
    let button = Button::new(format!("{icon}  {label}")).fill(Color32::TRANSPARENT);
    ui.add(button.min_size(vec2(0.0, 36.0)))
}

/// A bordered panel that groups related content and fills the available width.
pub fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(theme::PANEL)
        .stroke(theme::hairline())
        .corner_radius(theme::CARD_RADIUS)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

/// Small heading of a group of controls.
pub fn caption(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(theme::semibold(12.0))
            .color(theme::MUTED),
    );
}

/// One option of a row of exclusive choices; returns whether it was clicked.
pub fn tab(ui: &mut Ui, label: &str, selected: bool) -> bool {
    let colour = if selected {
        theme::ACCENT
    } else {
        theme::MUTED
    };
    ui.selectable_label(selected, RichText::new(label).color(colour))
        .clicked()
}

/// Puts a label above a control and names the control after it for screen readers.
pub fn labelled(ui: &mut Ui, label: &str, control: impl Widget) {
    let label = ui.label(label);
    ui.add(control).labelled_by(label.id);
}

/// A label on the left and a number on the right.
pub fn readout(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(theme::MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.monospace(value);
        });
    });
}

/// A selectable row with an icon, a name and a smaller detail line; returns whether it was clicked.
pub fn choice(ui: &mut Ui, icon: &str, name: &str, detail: &str, selected: bool) -> bool {
    let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, name));

    let fill = if selected || response.hovered() || response.has_focus() {
        theme::RAISED
    } else {
        theme::PANEL
    };
    let border = if selected {
        Stroke::new(1.0, theme::ACCENT)
    } else {
        theme::hairline()
    };
    let painter = ui.painter_at(area);
    painter.rect(
        area,
        theme::CONTROL_RADIUS,
        fill,
        border,
        StrokeKind::Inside,
    );

    let colour = if selected {
        theme::ACCENT
    } else {
        theme::MUTED
    };
    let middle = area.left_center();
    let line = |offset, text: &str, size, colour| {
        let font = FontId::proportional(size);
        painter.text(middle + offset, Align2::LEFT_CENTER, text, font, colour);
    };
    line(vec2(14.0, 0.0), icon, 18.0, colour);
    line(vec2(44.0, -9.0), name, 14.0, theme::TEXT);
    line(vec2(44.0, 10.0), detail, 12.0, theme::MUTED);

    response.clicked()
}

/// Centres `content` vertically, assuming it is about `height` tall.
fn centred<R>(ui: &mut Ui, height: f32, content: impl FnOnce(&mut Ui) -> R) -> R {
    ui.vertical_centered(|ui| {
        ui.add_space(((ui.available_height() - height) / 2.0).max(0.0));
        content(ui)
    })
    .inner
}

/// Fills an empty screen with an icon, a title and one sentence, followed by `actions`.
pub fn empty_state<R>(
    ui: &mut Ui,
    icon: &str,
    title: &str,
    text: &str,
    actions: impl FnOnce(&mut Ui) -> R,
) -> R {
    centred(ui, 260.0, |ui| {
        let (area, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
        ui.painter()
            .circle(area.center(), 36.0, theme::PANEL, theme::hairline());
        ui.painter().text(
            area.center(),
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional(30.0),
            theme::ACCENT,
        );

        ui.add_space(8.0);
        ui.heading(title);
        ui.label(RichText::new(text).color(theme::MUTED));
        ui.add_space(12.0);
        actions(ui)
    })
}

/// Fills a screen while work is running; returns whether the user wants to stop it.
pub fn busy_state(ui: &mut Ui, title: &str, progress: f32) -> bool {
    centred(ui, 130.0, |ui| {
        ui.heading(title);
        ui.add_space(8.0);
        ui.add(
            ProgressBar::new(progress)
                .desired_width(320.0)
                .desired_height(6.0)
                .fill(theme::ACCENT),
        );
        ui.label(
            RichText::new(format!("{:.0} %", progress * 100.0))
                .monospace()
                .color(theme::MUTED),
        );
        ui.add_space(8.0);
        ghost_button(ui, icon::X, "Cancel").clicked()
    })
}

/// Shows a failure with its cause; returns whether the user dismissed it.
pub fn error_banner(ui: &mut Ui, message: &str) -> bool {
    Frame::new()
        .fill(theme::ERROR.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0, theme::ERROR.gamma_multiply(0.5)))
        .corner_radius(theme::CARD_RADIUS)
        .inner_margin(Margin::symmetric(16, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(icon::WARNING_CIRCLE)
                        .size(18.0)
                        .color(theme::ERROR),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let dismissed = ghost_button(ui, icon::X, "Dismiss").clicked();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(eframe::egui::Label::new(message).wrap());
                    });
                    dismissed
                })
                .inner
            })
            .inner
        })
        .inner
}
