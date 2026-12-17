//! Look and feel: a calm dark theme with one blue accent, plus small helpers
//! for cards and status chips.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Stroke, TextStyle, Theme, ThemePreference, Vec2,
};

pub const BG: Color32 = Color32::from_rgb(0x12, 0x14, 0x18);
pub const PANEL: Color32 = Color32::from_rgb(0x17, 0x1a, 0x20);
pub const CARD: Color32 = Color32::from_rgb(0x1e, 0x22, 0x2a);
pub const CARD_HI: Color32 = Color32::from_rgb(0x24, 0x29, 0x33);
pub const STROKE: Color32 = Color32::from_rgb(0x2b, 0x31, 0x3c);
pub const TEXT: Color32 = Color32::from_rgb(0xd9, 0xdf, 0xea);
pub const WEAK: Color32 = Color32::from_rgb(0x8b, 0x94, 0xa7);
pub const ACCENT: Color32 = Color32::from_rgb(0x6e, 0xa8, 0xfe);
pub const OK: Color32 = Color32::from_rgb(0x5c, 0xc9, 0x8a);
pub const WARN: Color32 = Color32::from_rgb(0xe6, 0xb4, 0x50);
pub const ERR: Color32 = Color32::from_rgb(0xf2, 0x77, 0x7a);
pub const MUTED: Color32 = Color32::from_rgb(0x6b, 0x73, 0x84);

pub fn apply(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = CARD;
    v.extreme_bg_color = BG;
    v.faint_bg_color = Color32::from_rgb(0x1b, 0x1f, 0x26);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_stroke = Stroke::new(1.0, STROKE);
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARN;
    v.error_fg_color = ERR;
    v.selection.bg_fill = ACCENT.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, ACCENT);

    let w = &mut v.widgets;
    for wv in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        wv.corner_radius = CornerRadius::same(7);
    }
    w.noninteractive.bg_stroke = Stroke::new(1.0, STROKE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.weak_bg_fill = Color32::from_rgb(0x27, 0x2c, 0x36);
    w.inactive.bg_fill = Color32::from_rgb(0x27, 0x2c, 0x36);
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    w.hovered.weak_bg_fill = Color32::from_rgb(0x30, 0x37, 0x44);
    w.hovered.bg_fill = Color32::from_rgb(0x30, 0x37, 0x44);
    w.hovered.bg_stroke = Stroke::new(1.0, ACCENT.gamma_multiply(0.6));
    w.active.weak_bg_fill = Color32::from_rgb(0x38, 0x41, 0x51);
    w.active.bg_fill = Color32::from_rgb(0x38, 0x41, 0x51);

    ctx.set_visuals_of(Theme::Dark, v);
    ctx.set_theme(ThemePreference::Dark);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 8.0);
        s.spacing.button_padding = Vec2::new(12.0, 5.0);
        s.spacing.interact_size.y = 28.0;
        s.text_styles = [
            (TextStyle::Heading, FontId::new(21.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.5, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
        ]
        .into();
    });
}

/// A rounded card around some content.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, STROKE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, add)
        .inner
}

/// A small coloured pill with text.
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| ui.label(RichText::new(text).color(color).size(12.0).strong()))
        .response
}

/// A filled accent button for the main action on a screen.
pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(Color32::from_rgb(0x0e, 0x14, 0x20)).strong())
        .fill(ACCENT)
}

pub fn danger(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(Color32::from_rgb(0x20, 0x0e, 0x10)).strong()).fill(ERR)
}

pub fn section_title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text.to_uppercase()).size(11.5).color(WEAK).strong());
}
