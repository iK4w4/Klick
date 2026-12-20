//! Hand-built widgets in Folio's language, remastered: glass panels,
//! pill segmented control (gradient for primary switches, quiet tint
//! for secondary ones), choice chips, Folio switch, accent-gradient
//! hero button, live stats, sparkline. Paint + interact only; state
//! rules identical to 0.2.0.

use egui::{
    Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2,
};

use super::theme;

fn shadow_rect(ui: &Ui, rect: Rect, radius: f32, shadow: egui::Shadow) {
    let shape = shadow.as_shape(rect, CornerRadius::same(radius.round() as u8));
    ui.painter().add(egui::Shape::Rect(shape));
}

/// Visible keyboard-focus ring for the hand-built widgets (stock
/// controls get theirs from the visuals; these paint themselves).
pub fn focus_ring(ui: &Ui, dark: bool, rect: Rect, radius: f32) {
    focus_ring_color(ui, rect, radius, theme::accent_text(dark));
}

/// Focus ring in an explicit colour — needed on the accent
/// gradient (selected primary segment, hero button), where the
/// accent-coloured ring was mint-on-mint and effectively invisible.
pub fn focus_ring_color(ui: &Ui, rect: Rect, radius: f32, color: Color32) {
    ui.painter().rect_stroke(
        rect.shrink(1.0),
        CornerRadius::same((radius - 1.0).max(1.0).round() as u8),
        Stroke::new(2.0, color),
        egui::StrokeKind::Inside,
    );
}

/// Bold font shrunk just enough for `label` to fit `max_w`.
fn fit_bold(ui: &Ui, label: &str, size: f32, max_w: f32) -> FontId {
    let family = egui::FontFamily::Name("bold".into());
    let w = ui
        .painter()
        .layout_no_wrap(
            label.to_string(),
            FontId::new(size, family.clone()),
            Color32::WHITE,
        )
        .size()
        .x;
    let size = if w > max_w && w > 0.0 {
        (size * max_w / w).max(9.0)
    } else {
        size
    };
    FontId::new(size, family)
}

/// Rounded rect filled with Folio's 135° accent gradient
/// (top-left `from` → bottom-right `to`), as a triangle fan mesh.
pub fn gradient_rect(ui: &Ui, rect: Rect, radius: f32, from: Color32, to: Color32) {
    let r = radius
        .min(rect.width() / 2.0)
        .min(rect.height() / 2.0)
        .max(0.0);
    let corners = [
        (Pos2::new(rect.right() - r, rect.top() + r), -90.0f32),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0),
        (Pos2::new(rect.left() + r, rect.bottom() - r), 90.0),
        (Pos2::new(rect.left() + r, rect.top() + r), 180.0),
    ];
    let mut pts: Vec<Pos2> = Vec::new();
    for (centre, start) in corners {
        for i in 0..=6 {
            let a = (start + i as f32 * 15.0).to_radians();
            pts.push(Pos2::new(centre.x + r * a.cos(), centre.y + r * a.sin()));
        }
    }
    let diag = (rect.width() + rect.height()).max(1.0);
    let color_at = |p: Pos2| {
        let t = ((p.x - rect.left()) + (p.y - rect.top())) / diag;
        from.lerp_to_gamma(to, t.clamp(0.0, 1.0))
    };
    let mut mesh = egui::Mesh::default();
    let centre = rect.center();
    mesh.colored_vertex(centre, color_at(centre));
    for p in &pts {
        mesh.colored_vertex(*p, color_at(*p));
    }
    let n = pts.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    ui.painter().add(egui::Shape::Mesh(mesh.into()));
}

/// Folio panel: solid glass, radius 20, glass border, highlight line
/// inside the top edge, neutral shadow. Inner pad 20x18.
pub fn card<R>(ui: &mut Ui, dark: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    panel(ui, dark, None, add)
}

pub fn panel<R>(
    ui: &mut Ui,
    dark: bool,
    min_height: Option<f32>,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let resp = egui::Frame::new()
        .fill(theme::panel_fill(dark))
        .stroke(Stroke::new(1.0, theme::glass_border(dark)))
        .corner_radius(theme::card_r())
        .shadow(theme::panel_shadow(dark))
        .inner_margin(egui::Margin::symmetric(20, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(h) = min_height {
                ui.set_min_height(h);
            }
            add(ui)
        });
    // Highlight inside the top edge, clipped to the straight run.
    let rect = resp.response.rect;
    let inset = theme::card_r();
    ui.painter().line_segment(
        [
            Pos2::new(rect.left() + inset, rect.top() + 1.0),
            Pos2::new(rect.right() - inset, rect.top() + 1.0),
        ],
        Stroke::new(1.0, theme::highlight(dark)),
    );
    resp.inner
}

pub fn divider(ui: &mut Ui, dark: bool) {
    divider_flex(ui, dark, 0.0);
}

/// Divider whose surrounding space absorbs a flex delta (positive
/// spreads sections apart, negative tightens them so a panel that
/// is a few points too tall still fits without scrolling).
/// Returns the delta actually applied.
pub fn divider_flex(ui: &mut Ui, dark: bool, delta: f32) -> f32 {
    let top = (6.0 + delta / 2.0).max(0.0);
    let bottom = (14.0 + delta / 2.0).max(2.0);
    ui.add_space(top);
    let rect = ui.available_rect_before_wrap();
    let y = rect.top() + 0.5;
    ui.painter().line_segment(
        [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
        Stroke::new(1.0, theme::border(dark)),
    );
    ui.add_space(bottom);
    (top - 6.0) + (bottom - 14.0)
}

pub fn hint(ui: &mut Ui, dark: bool, text: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(11.5)
                .color(theme::muted_text(dark)),
        )
        .wrap(),
    );
}

/// Folio switch: 40×22 track, 16 knob, 3 inset.
pub fn switch(ui: &mut Ui, dark: bool, on: &mut bool) -> Response {
    // Hit area taller than the 40x22 track it paints.
    let size = Vec2::new(40.0, 34.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let track = Rect::from_center_size(rect.center(), Vec2::new(40.0, 22.0));
    paint_switch(ui, dark, track, *on, resp.hovered(), resp.id);
    if resp.has_focus() {
        focus_ring(ui, dark, rect, 17.0);
    }
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, "Switch")
    });
    if resp.hovered() && ui.is_enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Label + help left, switch right; pads match (14 in Folio's
/// setting row; here the panel pad is the left pad and the switch
/// sits on the content's right edge). Whole row toggles.
pub fn switch_row(ui: &mut Ui, dark: bool, title: &str, help: &str, on: &mut bool) -> bool {
    let width = ui.available_width();
    let text_w = (width - 40.0 - 16.0).max(80.0);
    let title_font = FontId::new(12.5, egui::FontFamily::Name("bold".into()));
    let help_font = FontId::new(11.5, egui::FontFamily::Proportional);
    let title_h = ui
        .painter()
        .layout(
            title.to_string(),
            title_font.clone(),
            theme::strong_text(dark),
            text_w,
        )
        .size()
        .y;
    let help_h = if help.is_empty() {
        0.0
    } else {
        2.0 + ui
            .painter()
            .layout(
                help.to_string(),
                help_font.clone(),
                theme::muted_text(dark),
                text_w,
            )
            .size()
            .y
    };
    let height = (title_h + help_h + 12.0).max(40.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let text_top = rect.center().y - (title_h + help_h) / 2.0;
    let painter = ui.painter();
    let title_g = painter.layout(
        title.to_string(),
        title_font,
        theme::strong_text(dark),
        text_w,
    );
    painter.galley(
        Pos2::new(rect.left(), text_top),
        title_g,
        theme::strong_text(dark),
    );
    if !help.is_empty() {
        let help_g = painter.layout(help.to_string(), help_font, theme::muted_text(dark), text_w);
        painter.galley(
            Pos2::new(rect.left(), text_top + title_h + 2.0),
            help_g,
            theme::muted_text(dark),
        );
    }
    let switch_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 20.0, rect.center().y),
        Vec2::new(40.0, 22.0),
    );
    let mut changed = false;
    if resp.clicked() && ui.is_enabled() {
        *on = !*on;
        changed = true;
    }
    paint_switch(ui, dark, switch_rect, *on, resp.hovered(), resp.id);
    if resp.has_focus() {
        focus_ring(ui, dark, switch_rect.expand2(Vec2::new(0.0, 5.0)), 16.0);
    }
    if resp.hovered() && ui.is_enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, title)
    });
    if changed {
        ui.ctx().request_repaint();
    }
    changed
}

fn paint_switch(ui: &Ui, dark: bool, rect: Rect, on: bool, hovered: bool, id: Id) {
    let t = ui
        .ctx()
        .animate_bool_with_time(id.with("sw"), on, 0.12)
        .clamp(0.0, 1.0);
    let mut fill = theme::switch_off(dark).lerp_to_gamma(theme::accent2(dark), t);
    let mut knob = Color32::WHITE.lerp_to_gamma(theme::on_accent(dark), t);
    if !ui.is_enabled() {
        // Desaturate toward the off track: a disabled-but-on switch
        // kept its full mint and read as the one active control in
        // an inactive section.
        fill = fill
            .lerp_to_gamma(theme::switch_off(dark), 0.55)
            .gamma_multiply(0.9);
        knob = theme::muted_text(dark);
    } else if hovered {
        fill = fill.gamma_multiply(1.10);
    }
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(11), fill);
    if t < 0.99 {
        painter.rect_stroke(
            rect,
            CornerRadius::same(11),
            Stroke::new(
                1.0,
                theme::strong_text(dark).gamma_multiply(0.22 * (1.0 - t)),
            ),
            egui::StrokeKind::Inside,
        );
    }
    let knob_x = rect.left() + 11.0 + t * (rect.width() - 22.0);
    let c = Pos2::new(knob_x, rect.center().y);
    painter.circle_filled(c + Vec2::new(0.0, 1.0), 8.0, Color32::from_black_alpha(28));
    painter.circle_filled(c, 8.0, knob);
}

/// Folio view pill: glass track, segments inset 3, one accent
/// gradient highlight that slides between segments. Height 32.
pub fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    dark: bool,
    id: Id,
    options: &[(T, &str)],
    value: &mut T,
) -> bool {
    segmented_styled(ui, dark, id, options, value, false)
}

/// Secondary segmented control: the chosen segment is a quiet accent
/// tint with accent text instead of the full gradient, so primary
/// switches (tabs, Where) keep the visual lead.
pub fn segmented_quiet<T: Copy + PartialEq>(
    ui: &mut Ui,
    dark: bool,
    id: Id,
    options: &[(T, &str)],
    value: &mut T,
) -> bool {
    segmented_styled(ui, dark, id, options, value, true)
}

fn segmented_styled<T: Copy + PartialEq>(
    ui: &mut Ui,
    dark: bool,
    id: Id,
    options: &[(T, &str)],
    value: &mut T,
    quiet: bool,
) -> bool {
    if options.is_empty() {
        return false;
    }
    let height = 34.0;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter().clone();
    // Pill track: glass fill + border + highlight.
    shadow_rect(
        ui,
        rect,
        height / 2.0,
        egui::Shadow {
            offset: [0, 3],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(24),
        },
    );
    painter.rect_filled(
        rect,
        CornerRadius::same(17),
        theme::field_fill(dark).lerp_to_gamma(theme::panel_fill(dark), 0.35),
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(17),
        Stroke::new(1.0, theme::glass_border(dark)),
        egui::StrokeKind::Inside,
    );

    let n = options.len() as f32;
    let seg_w = (width - 6.0) / n;
    let current = options.iter().position(|(o, _)| o == value).unwrap_or(0);
    let slide = ui
        .ctx()
        .animate_value_with_time(id.with("slide"), current as f32, 0.16)
        .clamp(0.0, n - 1.0);
    let seg_at = |i: f32| {
        Rect::from_min_size(
            Pos2::new(rect.left() + 3.0 + i * seg_w, rect.top() + 3.0),
            Vec2::new(seg_w, height - 6.0),
        )
    };
    // Sliding highlight.
    let hl = seg_at(slide);
    if quiet {
        painter.rect_filled(hl, CornerRadius::same(14), theme::accent_soft(dark));
        painter.rect_stroke(
            hl,
            CornerRadius::same(14),
            Stroke::new(1.0, theme::accent2(dark).gamma_multiply(0.45)),
            egui::StrokeKind::Inside,
        );
    } else if ui.is_enabled() {
        shadow_rect(
            ui,
            hl,
            hl.height() / 2.0,
            egui::Shadow {
                offset: [0, 1],
                blur: 5,
                spread: 0,
                color: theme::accent2(dark).gamma_multiply(0.18),
            },
        );
        gradient_rect(
            ui,
            hl,
            hl.height() / 2.0,
            theme::accent(dark),
            theme::accent2(dark),
        );
    } else {
        // Locked (running / capture): quiet tint, but the chosen
        // label below switches to accent text so it stays legible.
        painter.rect_filled(hl, CornerRadius::same(14), theme::accent_soft(dark));
        painter.rect_stroke(
            hl,
            CornerRadius::same(14),
            Stroke::new(1.0, theme::accent2(dark).gamma_multiply(0.45)),
            egui::StrokeKind::Inside,
        );
    }

    let mut changed = false;
    for (i, (opt, label)) in options.iter().enumerate() {
        let r = seg_at(i as f32);
        let resp = ui.interact(r, id.with(i), Sense::click());
        let under = (1.0 - (slide - i as f32).abs()).clamp(0.0, 1.0);
        let base = if resp.hovered() && ui.is_enabled() {
            theme::strong_text(dark)
        } else {
            theme::muted_text(dark)
        };
        let chosen = if quiet || !ui.is_enabled() {
            theme::accent_text(dark)
        } else {
            theme::on_accent(dark)
        };
        let color = base.lerp_to_gamma(chosen, under);
        let font = fit_bold(ui, label, 12.0, (seg_w - 10.0).max(24.0));
        painter.text(r.center(), Align2::CENTER_CENTER, *label, font, color);
        if resp.has_focus() {
            // On the gradient highlight the ring must be the
            // on-accent colour; accent-on-accent is invisible.
            if !quiet && ui.is_enabled() && *value == *opt {
                focus_ring_color(ui, r, 14.0, theme::on_accent(dark));
            } else {
                focus_ring(ui, dark, r, 14.0);
            }
        }
        let selected = *value == *opt;
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, *label)
        });
        if resp.clicked() && *value != *opt {
            *value = *opt;
            changed = true;
        }
        if resp.hovered() && ui.is_enabled() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    if changed {
        ui.ctx().request_repaint();
    }
    changed
}

/// Folio choice button as a chip: chosen = accent tint + accent
/// border + accent text; unchosen = ghost. Radius 11, height 34.
pub fn chip_w(
    ui: &mut Ui,
    dark: bool,
    label: &str,
    selected: bool,
    width: Option<f32>,
) -> Response {
    chip_inner(ui, dark, label, selected, width, true)
}

/// A chip that only reports state (the Rhythm "Custom" marker):
/// no click sense, no pointing hand, no focus stop.
pub fn chip_w_static(
    ui: &mut Ui,
    dark: bool,
    label: &str,
    selected: bool,
    width: Option<f32>,
) -> Response {
    chip_inner(ui, dark, label, selected, width, false)
}

fn chip_inner(
    ui: &mut Ui,
    dark: bool,
    label: &str,
    selected: bool,
    width: Option<f32>,
    interactive: bool,
) -> Response {
    let font = FontId::new(12.0, egui::FontFamily::Name("bold".into()));
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, theme::strong_text(dark))
        .size()
        .x;
    let w = width.unwrap_or(text_w + 24.0);
    let h = 34.0;
    let sense = if interactive {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), sense);
    let painter = ui.painter();
    let fill = if selected {
        theme::accent_soft(dark)
    } else if resp.hovered() && ui.is_enabled() {
        theme::hover_fill(dark)
    } else {
        theme::panel_fill(dark).lerp_to_gamma(theme::accent2(dark), 0.04)
    };
    painter.rect_filled(rect, CornerRadius::same(11), fill);
    let border = if selected {
        theme::accent2(dark).gamma_multiply(0.65)
    } else if resp.hovered() && ui.is_enabled() {
        theme::glass_border(dark).lerp_to_gamma(theme::accent2(dark), 0.40)
    } else {
        theme::glass_border(dark)
    };
    painter.rect_stroke(
        rect,
        CornerRadius::same(11),
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    // Highlight top line.
    painter.line_segment(
        [
            Pos2::new(rect.left() + 11.0, rect.top() + 1.0),
            Pos2::new(rect.right() - 11.0, rect.top() + 1.0),
        ],
        Stroke::new(1.0, theme::highlight(dark)),
    );
    let font = fit_bold(ui, label, 12.0, (w - 12.0).max(20.0));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        if selected {
            theme::accent_text(dark)
        } else if resp.hovered() && ui.is_enabled() {
            theme::strong_text(dark)
        } else {
            theme::muted_text(dark)
        },
    );
    if resp.has_focus() {
        focus_ring(ui, dark, rect, 11.0);
    }
    resp.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            ui.is_enabled() && interactive,
            selected,
            label,
        )
    });
    if interactive && resp.hovered() && ui.is_enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Hero action: Folio accent button scaled up — mint gradient,
/// radius 14, white top line, restrained shadow. Height 60.
pub fn big_button(ui: &mut Ui, dark: bool, running: bool, enabled: bool, label: &str) -> Response {
    let height = 60.0;
    let width = ui.available_width();
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    let hover = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("hover"), resp.hovered() && enabled, 0.12)
        .clamp(0.0, 1.0);
    let radius = 14.0;
    let painter = ui.painter().clone();
    if enabled {
        shadow_rect(
            ui,
            rect,
            radius,
            egui::Shadow {
                offset: [0, 3],
                blur: 12,
                spread: 0,
                color: if running {
                    theme::danger_fill(dark).gamma_multiply(0.18 + 0.08 * hover)
                } else {
                    theme::accent2(dark).gamma_multiply(0.16 + 0.08 * hover)
                },
            },
        );
        if running {
            let fill = theme::danger_fill(dark)
                .lerp_to_gamma(theme::danger_fill(dark).gamma_multiply(1.12), hover);
            painter.rect_filled(rect, CornerRadius::same(14), fill);
        } else {
            let from = theme::accent(dark).lerp_to_gamma(Color32::WHITE, 0.10 * hover);
            let to = theme::accent2(dark).lerp_to_gamma(Color32::WHITE, 0.10 * hover);
            gradient_rect(ui, rect, radius, from, to);
        }
        painter.rect_stroke(
            rect,
            CornerRadius::same(14),
            Stroke::new(
                1.0,
                if running {
                    theme::danger_fill(dark).lerp_to_gamma(Color32::WHITE, 0.25)
                } else {
                    theme::accent2(dark).lerp_to_gamma(Color32::WHITE, 0.25)
                }
                .gamma_multiply(0.55),
            ),
            egui::StrokeKind::Inside,
        );
        painter.line_segment(
            [
                Pos2::new(rect.left() + 14.0, rect.top() + 1.0),
                Pos2::new(rect.right() - 14.0, rect.top() + 1.0),
            ],
            Stroke::new(1.0, Color32::from_white_alpha(46)),
        );
    } else {
        painter.rect_filled(
            rect,
            CornerRadius::same(14),
            theme::hover_fill(dark).gamma_multiply(0.7),
        );
        painter.rect_stroke(
            rect,
            CornerRadius::same(14),
            Stroke::new(1.0, theme::glass_border(dark)),
            egui::StrokeKind::Inside,
        );
    }

    let fg = if !enabled {
        theme::muted_text(dark)
    } else if running {
        Color32::WHITE
    } else {
        theme::on_accent(dark)
    };
    let font = FontId::new(17.0, egui::FontFamily::Name("bold".into()));
    let text_w = painter
        .layout_no_wrap(label.to_string(), font.clone(), fg)
        .size()
        .x;
    let group_w = 20.0 + 12.0 + text_w;
    let left = rect.center().x - group_w / 2.0;
    let icon_center = Pos2::new(left + 10.0, rect.center().y);
    if running {
        painter.rect_filled(
            Rect::from_center_size(icon_center, Vec2::splat(11.0)),
            CornerRadius::same(2),
            fg,
        );
    } else {
        let s = 7.0;
        let pts = vec![
            Pos2::new(icon_center.x - s, icon_center.y - s),
            Pos2::new(icon_center.x - s, icon_center.y + s),
            Pos2::new(icon_center.x + s + 1.0, icon_center.y),
        ];
        painter.add(egui::Shape::convex_polygon(pts, fg, Stroke::NONE));
    }
    painter.text(
        Pos2::new(left + 32.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );

    if resp.has_focus() && enabled {
        focus_ring_color(
            ui,
            rect,
            radius,
            if running {
                Color32::WHITE
            } else {
                theme::on_accent(dark)
            },
        );
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if !enabled {
        resp = resp.on_disabled_hover_text(match label {
            "HOLD LEFT CLICK" => "Hold Left click anywhere to start",
            "RELEASE TO STOP" => "Release the trigger to stop",
            _ => "Use the hotkey",
        });
    }
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            enabled,
            if running {
                "Stop clicking"
            } else {
                "Start clicking"
            },
        )
    });
    resp
}

/// Three equal columns, value + caption dead-centre in each third.
pub fn stat_row(ui: &mut Ui, dark: bool, stats: [(String, &str, String); 3]) {
    let width = ui.available_width();
    let col_w = width / 3.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 52.0), Sense::hover());
    let painter = ui.painter();
    for i in 1..3 {
        let x = rect.left() + col_w * i as f32;
        painter.line_segment(
            [
                Pos2::new(x, rect.top() + 8.0),
                Pos2::new(x, rect.bottom() - 8.0),
            ],
            Stroke::new(1.0, theme::border(dark)),
        );
    }
    for (i, (value, label, unit)) in stats.iter().enumerate() {
        let cx = rect.left() + col_w * (i as f32 + 0.5);
        // Shrink long values (1000.0 / 10,000,000 / 1:02:05 at the
        // minimum width) so neighbouring columns never collide.
        let value_font = fit_bold(ui, value, 24.0, (col_w - 10.0).max(30.0));
        let unit_font = FontId::new(10.5, egui::FontFamily::Proportional);
        let value_w = painter
            .layout_no_wrap(value.clone(), value_font.clone(), theme::strong_text(dark))
            .size()
            .x;
        let unit_w = if unit.is_empty() {
            0.0
        } else {
            3.0 + painter
                .layout_no_wrap(unit.clone(), unit_font.clone(), theme::muted_text(dark))
                .size()
                .x
        };
        let left = cx - (value_w + unit_w) / 2.0;
        painter.text(
            Pos2::new(left, rect.top() + 15.0),
            Align2::LEFT_CENTER,
            value.clone(),
            value_font,
            theme::strong_text(dark),
        );
        if !unit.is_empty() {
            painter.text(
                Pos2::new(left + value_w + 3.0, rect.top() + 19.0),
                Align2::LEFT_CENTER,
                unit.clone(),
                unit_font,
                theme::muted_text(dark),
            );
        }
        painter.text(
            Pos2::new(cx, rect.top() + 40.0),
            Align2::CENTER_CENTER,
            *label,
            FontId::new(10.5, egui::FontFamily::Proportional),
            theme::faint_text(dark),
        );
    }
}

/// Live CPS chart: a smooth mint area line in a recessed well,
/// stretched over the full width at any sample count (a short
/// history spans the chart instead of bunching at one end), with
/// faint grid lines and a dashed line at the target speed. Idle
/// shows the empty well and grid — intentional, not broken.
pub fn sparkline(ui: &mut Ui, dark: bool, values: &[f32], target_cps: f32) {
    let height = 42.0;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(12), theme::field_fill(dark));
    painter.rect_stroke(
        rect.shrink(0.5),
        CornerRadius::same(12),
        Stroke::new(1.0, theme::border(dark)),
        egui::StrokeKind::Inside,
    );
    // Plot area inside the well, aligned to the panel grid.
    let plot = Rect::from_min_max(
        Pos2::new(rect.left() + 10.0, rect.top() + 7.0),
        Pos2::new(rect.right() - 10.0, rect.bottom() - 7.0),
    );
    let target = target_cps.max(0.1);
    let peak = values
        .iter()
        .fold(target * 1.25, |m, v| m.max(v * 1.1))
        .max(1.0);
    let y_of = |v: f32| plot.bottom() - (v / peak).clamp(0.0, 1.0) * plot.height();
    // Grid: two faint lines plus the baseline.
    for frac in [1.0 / 3.0, 2.0 / 3.0] {
        let y = plot.bottom() - frac * plot.height();
        painter.line_segment(
            [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
            Stroke::new(1.0, theme::border(dark).gamma_multiply(0.45)),
        );
    }
    painter.line_segment(
        [
            Pos2::new(plot.left(), plot.bottom()),
            Pos2::new(plot.right(), plot.bottom()),
        ],
        Stroke::new(1.0, theme::border_strong(dark).gamma_multiply(0.7)),
    );
    // Dashed target line: the speed the run is aiming at.
    let ty = y_of(target);
    let dash = Stroke::new(1.0, theme::accent_text(dark).gamma_multiply(0.4));
    let mut x = plot.left();
    while x < plot.right() {
        let x2 = (x + 5.0).min(plot.right());
        painter.line_segment([Pos2::new(x, ty), Pos2::new(x2, ty)], dash);
        x += 9.0;
    }
    if values.is_empty() {
        return;
    }
    // Smooth curve through the samples, stretched full width.
    // Catmull-Rom between neighbours, clamped so it never dips
    // below zero or overshoots wildly.
    let n = values.len();
    let sample = |t: f32| -> f32 {
        if n == 1 {
            return values[0];
        }
        let pos = t * (n - 1) as f32;
        let i = (pos.floor() as usize).min(n - 2);
        let f = pos - i as f32;
        let p0 = values[i.saturating_sub(1)];
        let p1 = values[i];
        let p2 = values[i + 1];
        let p3 = values[(i + 2).min(n - 1)];
        let v = 0.5
            * ((2.0 * p1)
                + (-p0 + p2) * f
                + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * f * f
                + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * f * f * f);
        v.clamp(0.0, peak)
    };
    let steps = 96usize;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|k| {
            let t = k as f32 / steps as f32;
            Pos2::new(plot.left() + t * plot.width(), y_of(sample(t)))
        })
        .collect();
    // Gradient fill under the line.
    let mut mesh = egui::Mesh::default();
    let top_color = theme::accent(dark).gamma_multiply(0.32);
    let bot_color = theme::accent(dark).gamma_multiply(0.03);
    for pt in &pts {
        mesh.colored_vertex(*pt, top_color);
        mesh.colored_vertex(Pos2::new(pt.x, plot.bottom()), bot_color);
    }
    for k in 0..steps as u32 {
        let a = k * 2;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    painter.add(egui::Shape::Mesh(mesh.into()));
    painter.add(egui::Shape::line(
        pts.clone(),
        Stroke::new(2.0, theme::accent(dark)),
    ));
    // Newest sample: a dot with a ring, on the right edge.
    let last = *pts.last().unwrap();
    painter.circle_filled(last, 4.5, theme::field_fill(dark));
    painter.circle_stroke(last, 4.5, Stroke::new(1.5, theme::accent(dark)));
    painter.circle_filled(last, 2.2, theme::accent(dark));
}

pub fn progress_bar(ui: &mut Ui, dark: bool, frac: f32) {
    let h = 6.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
    let painter = ui.painter();
    let r = CornerRadius::same(3);
    painter.rect_filled(
        rect,
        r,
        theme::panel_fill(dark).lerp_to_gamma(theme::strong_text(dark), 0.14),
    );
    let w = rect.width() * frac.clamp(0.0, 1.0);
    if w >= 1.0 {
        let fill = Rect::from_min_size(
            rect.min,
            Vec2::new(w.max(6.0).min(rect.width()), rect.height()),
        );
        gradient_rect(ui, fill, 3.0, theme::accent(dark), theme::accent2(dark));
    }
}

/// Status chip: glass pill, dot + label.
pub fn status_pill(ui: &mut Ui, dark: bool, running: bool, text: &str) {
    let font = FontId::new(11.0, egui::FontFamily::Name("bold".into()));
    let text_w = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), theme::muted_text(dark))
        .size()
        .x;
    let w = text_w + 34.0;
    let h = 28.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, text));
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        CornerRadius::same(14),
        if running {
            theme::accent_soft(dark)
        } else {
            theme::panel_fill(dark)
        },
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(14),
        Stroke::new(1.0, theme::glass_border(dark)),
        egui::StrokeKind::Inside,
    );
    let dot = if running {
        theme::accent(dark)
    } else {
        theme::faint_text(dark)
    };
    painter.circle_filled(Pos2::new(rect.left() + 13.0, rect.center().y), 3.2, dot);
    painter.text(
        Pos2::new(rect.left() + 22.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font,
        if running {
            theme::accent_text(dark)
        } else {
            theme::muted_text(dark)
        },
    );
}
