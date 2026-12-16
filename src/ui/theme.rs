//! The "Darkroom" look: dark only, because the control window shares the room with the camera.

use std::sync::Arc;

use eframe::egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow,
    Stroke, Style, TextStyle, Theme, Visuals, style::WidgetVisuals, vec2,
};

/// Window background.
pub const BACKGROUND: Color32 = Color32::from_rgb(0x0B, 0x0D, 0x10);
/// Cards and side panels.
pub const PANEL: Color32 = Color32::from_rgb(0x12, 0x15, 0x1A);
/// Controls and highlighted rows.
pub const RAISED: Color32 = Color32::from_rgb(0x1A, 0x1E, 0x25);
/// Controls under the pointer.
pub const HOVERED: Color32 = Color32::from_rgb(0x24, 0x2A, 0x33);
/// Thin separating lines.
pub const HAIRLINE: Color32 = Color32::from_rgb(0x26, 0x2B, 0x33);
/// Main text.
pub const TEXT: Color32 = Color32::from_rgb(0xE6, 0xE8, 0xEB);
/// Captions and inactive items.
pub const MUTED: Color32 = Color32::from_rgb(0x90, 0x97, 0xA1);
/// The one accent, reserved for the primary action and the current selection.
pub const ACCENT: Color32 = Color32::from_rgb(0xFF, 0xB4, 0x54);
/// The accent under the pointer.
pub const ACCENT_HOVERED: Color32 = Color32::from_rgb(0xFF, 0xC6, 0x7D);
/// Success.
pub const OK: Color32 = Color32::from_rgb(0x5F, 0xD3, 0x8D);
/// Something needs attention but works.
pub const WARNING: Color32 = Color32::from_rgb(0xF2, 0xC9, 0x4C);
/// Failure.
pub const ERROR: Color32 = Color32::from_rgb(0xFF, 0x6B, 0x6B);

/// Measured data in plots.
pub const DATA: Color32 = Color32::from_rgb(0x56, 0xC2, 0xE6);
/// Overexposed pixels.
pub const ZEBRA: Color32 = Color32::from_rgb(0xFF, 0x3D, 0xA5);

/// Corner radius of cards.
pub const CARD_RADIUS: u8 = 8;
/// Corner radius of controls.
pub const CONTROL_RADIUS: u8 = 6;

/// Name of the semibold font family.
const SEMIBOLD: &str = "semibold";

/// Font for headings and buttons.
#[must_use]
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// A hairline border.
#[must_use]
pub fn hairline() -> Stroke {
    Stroke::new(1.0, HAIRLINE)
}

/// Applies fonts, colours and spacing to every window of `context`.
pub fn install(context: &Context) {
    context.set_fonts(fonts());
    context.set_theme(Theme::Dark);
    context.all_styles_mut(apply_style);
}

/// Inter for text with icons as fallback, and the built-in monospace font for numbers.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let regular = FontData::from_static(include_bytes!("../../assets/fonts/Inter-Regular.ttf"));
    let semibold = FontData::from_static(include_bytes!("../../assets/fonts/Inter-SemiBold.ttf"));
    fonts.font_data.insert("inter".into(), Arc::new(regular));
    fonts.font_data.insert(SEMIBOLD.into(), Arc::new(semibold));

    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "inter".into());
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);

    let mut heading = fonts.families[&FontFamily::Proportional].clone();
    heading.insert(0, SEMIBOLD.into());
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), heading);

    fonts
}

/// Sets text sizes, spacing and colours.
fn apply_style(style: &mut Style) {
    style.text_styles = [
        (TextStyle::Heading, semibold(20.0)),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(14.0)),
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();

    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.interact_size.y = 22.0;
    style.spacing.slider_width = 180.0;
    style.spacing.slider_rail_height = 4.0;
    style.spacing.window_margin = Margin::same(16);
    style.visuals = visuals();
}

/// Colours of egui's own widgets.
fn visuals() -> Visuals {
    let mut visuals = Visuals::dark();
    let widgets = &mut visuals.widgets;
    widgets.noninteractive = widget(PANEL, HAIRLINE, TEXT);
    widgets.inactive = widget(RAISED, HAIRLINE, TEXT);
    widgets.hovered = widget(HOVERED, MUTED, TEXT);
    widgets.active = widget(HOVERED, ACCENT, TEXT);
    widgets.open = widget(RAISED, HAIRLINE, TEXT);

    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.hyperlink_color = ACCENT;
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = PANEL;
    visuals.window_stroke = hairline();
    visuals.window_corner_radius = CornerRadius::same(CARD_RADIUS);
    visuals.window_shadow = Shadow::NONE;
    visuals.popup_shadow = Shadow::NONE;
    visuals.extreme_bg_color = BACKGROUND;
    visuals.slider_trailing_fill = true;

    visuals
}

/// Colours of a widget in one interaction state.
fn widget(fill: Color32, border: Color32, text: Color32) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: Stroke::new(1.0, border),
        corner_radius: CornerRadius::same(CONTROL_RADIUS),
        fg_stroke: Stroke::new(1.0, text),
        expansion: 0.0,
    }
}
