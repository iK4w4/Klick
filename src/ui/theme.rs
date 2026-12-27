//! Klick's theme: palette derivation and metrics.
//!
//! The palette derivation deepens and desaturates the base slots,
//! so the hierarchy reads by lightness — darkest bg, panel a step
//! up, fields recessed into the panel — and mint is reserved for
//! the accent alone. Running the derivation at full tint washes
//! the whole window green: bg, panels and fields become one hue
//! at one volume.
//!
//! The theme is a derivation, not a fixed scheme: six palette slots
//! turn into every token. Mint sits in the accent slots: deep tinted
//! bg, glass panels a step up, cream-mint
//! text, muted/faint as mixes toward bg, and accent as a 135°
//! gradient. The backdrop is deliberately flat: decorative glows
//! behind opaque panels only showed in the margins and read as a
//! green leak around the panel corners.

use egui::{Color32, CornerRadius, FontFamily, FontId, Shadow, Stroke, TextStyle, Visuals};

fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t)
}

// Palette slots. Slot 4 is Klick's shipped mint,
// slot 3 its deeper gradient end, slot 5 the cream-mint text colour.
const S1: Color32 = Color32::from_rgb(0x0E, 0x14, 0x11);
const S2: Color32 = Color32::from_rgb(0x2A, 0x4A, 0x3A);
const S3: Color32 = Color32::from_rgb(0x12, 0xC9, 0x86);
const S4: Color32 = Color32::from_rgb(0x5C, 0xF2, 0xB0);
const S5: Color32 = Color32::from_rgb(0xE2, 0xF7, 0xEA);

pub fn body_fill(dark: bool) -> Color32 {
    if dark {
        S1
    } else {
        // Deeper body so light panels separate from it by
        // lightness too, not only by shadow/border (was
        // 1.06:1 panel-vs-body).
        mix(S5, Color32::WHITE, 0.16)
    }
}

/// The panel fill.
pub fn panel_fill(dark: bool) -> Color32 {
    if dark {
        mix(S1, S2, 0.34)
    } else {
        mix(S5, Color32::WHITE, 0.78)
    }
}

/// Raised fill, one step above the panel.
pub fn raised_fill(dark: bool) -> Color32 {
    if dark {
        mix(S1, S2, 0.52)
    } else {
        mix(S5, Color32::WHITE, 0.18)
    }
}

/// Panel border: text colour at 16% (dark) / slot1 at 12%.
pub fn glass_border(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgba_unmultiplied(S5.r(), S5.g(), S5.b(), 48)
    } else {
        // Stronger in light: chip/quiet/segmented borders
        // measured 1.47:1 and white chips vanished on the
        // near-white panel.
        Color32::from_rgba_unmultiplied(S1.r(), S1.g(), S1.b(), 78)
    }
}

/// 1 px highlight line inside the top edge.
pub fn highlight(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgba_unmultiplied(S5.r(), S5.g(), S5.b(), 26)
    } else {
        Color32::from_white_alpha(128)
    }
}

pub fn border(dark: bool) -> Color32 {
    if dark {
        mix(S1, S5, 0.14)
    } else {
        mix(S1, body_fill(false), 0.82)
    }
}

pub fn border_strong(dark: bool) -> Color32 {
    // Stepped so field/test-pad boundaries read ~3:1 on the panel
    // in both themes (the old mixes measured 2.3:1 / 2.0:1).
    mix(
        body_fill(dark),
        strong_text(dark),
        if dark { 0.40 } else { 0.44 },
    )
}

/// Recessed field: bg at 40% over the panel, as a solid.
pub fn field_fill(dark: bool) -> Color32 {
    // Light fields recess further (field-vs-panel was 1.03:1).
    mix(
        panel_fill(dark),
        body_fill(dark),
        if dark { 0.55 } else { 0.72 },
    )
}

/// Resting fill for chips / quiet buttons. In light the old
/// panel+4% accent was white-on-white; recess toward the body
/// like a field, but less deep.
pub fn chip_fill(dark: bool) -> Color32 {
    if dark {
        panel_fill(dark).lerp_to_gamma(accent2(dark), 0.04)
    } else {
        mix(panel_fill(dark), body_fill(dark), 0.48)
    }
}

/// Dedicated disabled text: clearly inactive, but still
/// at least 4.5:1 on panel/field fills before the alpha.
/// (Muted text as the disabled hero measured 2.94:1 in light.)
pub fn disabled_text(dark: bool) -> Color32 {
    if dark {
        mix(S5, S1, 0.36)
    } else {
        mix(S1, body_fill(false), 0.34)
    }
}

pub fn hover_fill(dark: bool) -> Color32 {
    // Ghost recipe: glass + accent mix grows with hover.
    mix(
        panel_fill(dark),
        accent2(dark),
        if dark { 0.12 } else { 0.10 },
    )
}

pub fn strong_text(dark: bool) -> Color32 {
    if dark {
        S5
    } else {
        S1
    }
}

pub fn muted_text(dark: bool) -> Color32 {
    if dark {
        mix(S5, S1, 0.32)
    } else {
        mix(S1, body_fill(false), 0.30)
    }
}

pub fn faint_text(dark: bool) -> Color32 {
    // 0.40 both ways keeps small faint text at/above 4.5:1 on the
    // panel, field and body fills (0.44/0.42 dipped below on the
    // raised/body fills).
    if dark {
        mix(S5, S1, 0.40)
    } else {
        mix(S1, body_fill(false), 0.40)
    }
}

/// Gradient start (dark accent = slot4; light seeds from slot3
/// stepped darker so on-accent text clears contrast).
pub fn accent(dark: bool) -> Color32 {
    if dark {
        S4
    } else {
        // Dark enough that white on-accent text clears contrast at
        // the gradient's light end too.
        rgb(0x08, 0x85, 0x5E)
    }
}

/// Gradient end (slot3; light stepped darker).
pub fn accent2(dark: bool) -> Color32 {
    if dark {
        S3
    } else {
        rgb(0x06, 0x70, 0x4F)
    }
}

/// Accent as text, stepped to clear 4.5:1 on the panel.
pub fn accent_text(dark: bool) -> Color32 {
    if dark {
        S4
    } else {
        rgb(0x07, 0x6B, 0x4A)
    }
}

pub fn accent_soft(dark: bool) -> Color32 {
    // Choice-button chosen tint: glass + 14% accent.
    mix(
        panel_fill(dark),
        accent2(dark),
        if dark { 0.24 } else { 0.16 },
    )
}

pub fn on_accent(dark: bool) -> Color32 {
    if dark {
        rgb(0x07, 0x1F, 0x16)
    } else {
        Color32::WHITE
    }
}

pub fn danger(dark: bool) -> Color32 {
    if dark {
        rgb(0xF8, 0x71, 0x71)
    } else {
        rgb(0xDC, 0x26, 0x26)
    }
}

/// Danger text on the armed-button danger tint (panel mixed
/// toward danger_fill). Plain danger measured 3.46:1 at rest
/// and 2.97:1 on hover in light, 4.33:1 on hover in dark;
/// these steps clear 4.5:1 in both states and themes.
pub fn danger_on_tint(dark: bool) -> Color32 {
    if dark {
        rgb(0xFC, 0xA5, 0xA5)
    } else {
        rgb(0x99, 0x1B, 0x1B)
    }
}

pub fn danger_fill(dark: bool) -> Color32 {
    if dark {
        rgb(0xC4, 0x40, 0x3C)
    } else {
        rgb(0xCE, 0x42, 0x3A)
    }
}

pub fn warn(dark: bool) -> Color32 {
    if dark {
        rgb(0xFB, 0xBF, 0x24)
    } else {
        // Amber-700: the 600 step washed out on the light panel.
        rgb(0xB4, 0x53, 0x09)
    }
}

pub fn info(dark: bool) -> Color32 {
    if dark {
        rgb(0x84, 0xC6, 0xFF)
    } else {
        rgb(0x18, 0x6C, 0xB0)
    }
}

/// Switch off track: text at 16% over the panel, as a solid.
pub fn switch_off(dark: bool) -> Color32 {
    // Light needs a deeper track or the white knob edge vanishes
    // against it (was 1.44:1).
    mix(
        panel_fill(dark),
        strong_text(dark),
        if dark { 0.16 } else { 0.38 },
    )
}

// ---------------------------------------------------------------------------
// Metrics (spacing scale 4/8/12/16/24, target 32)
// ---------------------------------------------------------------------------

pub fn card_r() -> f32 {
    20.0 // panel radius
}

pub fn inner_r() -> f32 {
    11.0 // button radius
}

pub fn card_gap() -> f32 {
    16.0
}

/// Panel shadow: neutral and tight. An accent-tinted, wide-blur
/// shadow stacked in the 16 pt window margins and the inter-panel
/// gap and read as green glow pouring around the corners; a plain
/// dark shadow only separates the panel from the flat backdrop.
pub fn panel_shadow(dark: bool) -> Shadow {
    // Tight enough to stay inside the scroll viewport on all
    // sides (offset 6 / blur 18 clipped at the bottom and
    // read heavier there, worse in light).
    Shadow {
        offset: [0, 3],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 40 } else { 28 }),
    }
}

pub fn apply(ctx: &egui::Context, dark: bool) {
    use egui::Theme;
    for theme in [Theme::Dark, Theme::Light] {
        let is_dark = theme == Theme::Dark;
        ctx.style_mut_of(theme, |style| {
            style.visuals = visuals(is_dark);
            style.spacing.item_spacing = egui::vec2(8.0, 4.0);
            style.spacing.button_padding = egui::vec2(14.0, 7.0);
            style.spacing.interact_size = egui::vec2(36.0, 34.0);
            style.spacing.slider_rail_height = 6.0;
            // Scroll bar always visible when content overflows
            // (dormant opacity instead of fading to nothing), in
            // allocated space so it never paints over a panel border.
            style.spacing.scroll.floating = true;
            style.spacing.scroll.floating_width = 5.0;
            style.spacing.scroll.bar_width = 8.0;
            style.spacing.scroll.bar_inner_margin = 4.0;
            // No scroll fade: the default 20pt body-colour wash
            // painted over panel content at the viewport edges.
            style.spacing.scroll.fade.strength = 0.0;
            style.spacing.scroll.fade.size = 0.0;
            // The bar overlays the scroll frame's right margin
            // (see App::draw) instead of allocating width, so its
            // appearance never shifts the panels or flips the
            // two-column layout at 912-923 wide.
            style.spacing.scroll.floating_allocated_width = 0.0;
            style.spacing.scroll.dormant_handle_opacity = 0.42;
            style.spacing.scroll.dormant_background_opacity = 0.10;
            style.spacing.scroll.active_handle_opacity = 0.85;
            style.spacing.indent = 14.0;
            // Tooltips wrap inside a minimum-width window instead
            // of the 500pt stock width overflowing it.
            style.spacing.tooltip_width = 320.0;
            style
                .text_styles
                .insert(TextStyle::Body, FontId::new(12.5, FontFamily::Proportional));
            style.text_styles.insert(
                TextStyle::Button,
                FontId::new(12.5, FontFamily::Name("bold".into())),
            );
            style.text_styles.insert(
                TextStyle::Heading,
                FontId::new(15.0, FontFamily::Name("bold".into())),
            );
            style.text_styles.insert(
                TextStyle::Small,
                FontId::new(11.0, FontFamily::Proportional),
            );
            style.text_styles.insert(
                TextStyle::Monospace,
                FontId::new(11.5, FontFamily::Monospace),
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

    v.override_text_color = Some(text);
    v.panel_fill = body_fill(dark);
    v.window_fill = raised_fill(dark);
    v.window_stroke = Stroke::new(1.0, glass_border(dark));
    v.window_shadow = panel_shadow(dark);
    v.popup_shadow = v.window_shadow;
    v.faint_bg_color = raised_fill(dark);
    v.extreme_bg_color = field_fill(dark);
    v.hyperlink_color = info(dark);
    v.warn_fg_color = warn(dark);
    v.error_fg_color = danger(dark);
    v.selection.bg_fill = accent2(dark);
    // egui paints selected combo rows / selected text in the
    // selection stroke colour: accent_text on accent2 measured
    // 1.5:1 dark and 1.1:1 light (nearly invisible). On-accent
    // is the readable pairing.
    v.selection.stroke = Stroke::new(1.0, on_accent(dark));
    // Stock popups/tooltips follow the app radii, and the text
    // caret is accent instead of stock blue.
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(12);
    v.text_cursor.stroke = Stroke::new(2.0, accent_text(dark));
    // Locked-while-running / capture-gated areas dim once.
    // 0.70 reads clearly inactive; the old 0.78 looked near-
    // enabled, and the default 0.5 washed labels out (locked
    // settings must stay legible).
    v.disabled_alpha = 0.70;
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;

    // Stock controls (fields, combo boxes): recessed fill, quiet
    // border, radius 12 — the text field.
    let field_r = CornerRadius::same(10);
    v.widgets.noninteractive.bg_fill = panel_fill(dark);
    v.widgets.noninteractive.weak_bg_fill = panel_fill(dark);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, glass_border(dark));
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, muted);
    v.widgets.noninteractive.corner_radius = field_r;

    v.widgets.inactive.bg_fill = field_fill(dark);
    v.widgets.inactive.weak_bg_fill = field_fill(dark);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, border_strong(dark));
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, text);
    v.widgets.inactive.corner_radius = field_r;

    v.widgets.hovered.bg_fill = mix(field_fill(dark), accent2(dark), 0.08);
    v.widgets.hovered.weak_bg_fill = v.widgets.hovered.bg_fill;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, mix(border_strong(dark), accent2(dark), 0.40));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, text);
    v.widgets.hovered.corner_radius = field_r;
    // No expansion in any state: stock egui grows hovered/active
    // widgets by a couple of points, which made fields and combo
    // boxes jump and roughen their edges on press.
    v.widgets.noninteractive.expansion = 0.0;
    v.widgets.inactive.expansion = 0.0;
    v.widgets.hovered.expansion = 0.0;
    v.widgets.active.expansion = 0.0;
    v.widgets.open.expansion = 0.0;

    v.widgets.active.bg_fill = accent(dark);
    v.widgets.active.weak_bg_fill = accent(dark);
    v.widgets.active.bg_stroke = Stroke::new(1.0, accent2(dark));
    v.widgets.active.fg_stroke = Stroke::new(1.0, on_accent(dark));
    v.widgets.active.corner_radius = field_r;

    v.widgets.open.bg_fill = v.widgets.hovered.bg_fill;
    v.widgets.open.weak_bg_fill = v.widgets.hovered.weak_bg_fill;
    v.widgets.open.bg_stroke = v.widgets.hovered.bg_stroke;
    v.widgets.open.fg_stroke = Stroke::new(1.0, text);
    v.widgets.open.corner_radius = field_r;

    v
}

/// Section caption: 11 semibold muted.
pub fn caption(text: &str, dark: bool) -> egui::RichText {
    egui::RichText::new(text.to_uppercase())
        .font(egui::FontId::new(
            11.5,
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
