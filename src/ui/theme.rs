//! One palette, one set of metrics. Klick keeps a calm
//! slate surface, a mint accent for "live", and soft, low-contrast
//! cards. Both themes are kept current so switching is instant.

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Visuals};

pub const ACCENT_DARK: Color32 = Color32::from_rgb(92, 242, 176);
pub const ACCENT_LIGHT: Color32 = Color32::from_rgb(9, 143, 98);

pub fn body_fill(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(9, 12, 17)
    } else {
        Color32::from_rgb(243, 246, 250)
    }
}

pub fn card_fill(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(18, 23, 31)
    } else {
        Color32::WHITE
    }
}

pub fn card_stroke(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(32, 41, 53)
    } else {
        Color32::from_rgb(220, 226, 234)
    }
}

pub fn field_fill(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(11, 15, 21)
    } else {
        Color32::from_rgb(238, 242, 247)
    }
}

pub fn hover_fill(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(34, 43, 56)
    } else {
        Color32::from_rgb(228, 234, 242)
    }
}

pub fn strong_text(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(234, 240, 247)
    } else {
        Color32::from_rgb(21, 28, 38)
    }
}

pub fn muted_text(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(136, 150, 168)
    } else {
        Color32::from_rgb(99, 112, 128)
    }
}

pub fn faint_text(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(96, 109, 126)
    } else {
        Color32::from_rgb(140, 151, 166)
    }
}

pub fn accent(dark: bool) -> Color32 {
    if dark {
        ACCENT_DARK
    } else {
        ACCENT_LIGHT
    }
}

pub fn accent_soft(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(24, 58, 47)
    } else {
        Color32::from_rgb(219, 246, 235)
    }
}

pub fn on_accent(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(7, 22, 16)
    } else {
        Color32::WHITE
    }
}

pub fn danger(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(255, 116, 110)
    } else {
        Color32::from_rgb(193, 52, 45)
    }
}

pub fn danger_fill(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(196, 64, 60)
    } else {
        Color32::from_rgb(206, 66, 58)
    }
}

pub fn warn(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(255, 197, 92)
    } else {
        Color32::from_rgb(160, 106, 9)
    }
}

pub fn info(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(132, 198, 255)
    } else {
        Color32::from_rgb(24, 108, 176)
    }
}

pub fn switch_off(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(51, 62, 76)
    } else {
        Color32::from_rgb(200, 210, 222)
    }
}

/// Card surface radius.
pub const CARD_R: f32 = 14.0;
/// Corner radius of controls nested inside a card.
pub const INNER_R: f32 = 9.0;

pub fn apply(ctx: &egui::Context, dark: bool) {
    use egui::Theme;
    for theme in [Theme::Dark, Theme::Light] {
        let is_dark = theme == Theme::Dark;
        ctx.style_mut_of(theme, |style| {
            style.visuals = visuals(is_dark);
            style.spacing.item_spacing = egui::vec2(7.0, 5.0);
            style.spacing.button_padding = egui::vec2(10.0, 6.0);
            style.spacing.interact_size = egui::vec2(36.0, 30.0);
            style.spacing.indent = 14.0;
            style
                .text_styles
                .insert(TextStyle::Body, FontId::new(13.0, FontFamily::Proportional));
            style.text_styles.insert(
                TextStyle::Button,
                FontId::new(13.0, FontFamily::Name("bold".into())),
            );
            style.text_styles.insert(
                TextStyle::Heading,
                FontId::new(15.0, FontFamily::Name("bold".into())),
            );
            style.text_styles.insert(
                TextStyle::Small,
                FontId::new(11.5, FontFamily::Proportional),
            );
            style.text_styles.insert(
                TextStyle::Monospace,
                FontId::new(12.5, FontFamily::Monospace),
            );
        });
    }
    ctx.set_theme(if dark { Theme::Dark } else { Theme::Light });
}

fn visuals(dark: bool) -> Visuals {
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let text = strong_text(dark);
    let muted = muted_text(dark);
    let accent = accent(dark);
    let card = card_fill(dark);
    let border = card_stroke(dark);
    let field = field_fill(dark);

    v.override_text_color = Some(text);
    v.panel_fill = body_fill(dark);
    v.window_fill = card;
    v.window_stroke = Stroke::new(1.0, border);
    v.faint_bg_color = if dark {
        Color32::from_rgb(22, 28, 37)
    } else {
        Color32::from_rgb(239, 243, 248)
    };
    v.extreme_bg_color = field;
    v.hyperlink_color = info(dark);
    v.warn_fg_color = warn(dark);
    v.error_fg_color = danger(dark);
    v.selection.bg_fill = accent_soft(dark);
    v.selection.stroke = Stroke::new(1.0, accent);
    v.slider_trailing_fill = true;

    let radius = CornerRadius::same(INNER_R.round() as u8);

    v.widgets.noninteractive.bg_fill = card;
    v.widgets.noninteractive.weak_bg_fill = card;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, muted);
    v.widgets.noninteractive.corner_radius = radius;

    v.widgets.inactive.bg_fill = if dark {
        Color32::from_rgb(28, 35, 46)
    } else {
        Color32::from_rgb(236, 241, 246)
    };
    v.widgets.inactive.weak_bg_fill = v.widgets.inactive.bg_fill;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, text);
    v.widgets.inactive.corner_radius = radius;

    v.widgets.hovered.bg_fill = hover_fill(dark);
    v.widgets.hovered.weak_bg_fill = hover_fill(dark);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, accent);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, text);
    v.widgets.hovered.corner_radius = radius;
    v.widgets.hovered.expansion = 0.0;

    v.widgets.active.bg_fill = accent;
    v.widgets.active.weak_bg_fill = accent;
    v.widgets.active.bg_stroke = Stroke::new(1.0, accent);
    v.widgets.active.fg_stroke = Stroke::new(1.0, on_accent(dark));
    v.widgets.active.corner_radius = radius;

    v.widgets.open.bg_fill = v.widgets.hovered.bg_fill;
    v.widgets.open.weak_bg_fill = v.widgets.hovered.weak_bg_fill;
    v.widgets.open.bg_stroke = Stroke::new(1.0, accent);
    v.widgets.open.fg_stroke = Stroke::new(1.0, text);
    v.widgets.open.corner_radius = radius;

    v
}

/// Small uppercase caption.
pub fn caption(text: &str, dark: bool) -> egui::RichText {
    egui::RichText::new(text.to_uppercase())
        .font(egui::FontId::new(
            10.5,
            egui::FontFamily::Name("bold".into()),
        ))
        .color(muted_text(dark))
}

/// Bold text using the bundled SemiBold family.
pub fn bold(text: impl Into<String>, size: f32) -> egui::RichText {
    egui::RichText::new(text.into()).font(egui::FontId::new(
        size,
        egui::FontFamily::Name("bold".into()),
    ))
}
