//! Hand-built widgets for the compact layout: cards, switches,
//! segmented controls, chips, the hero action button, live stats and
//! the CPS sparkline. Everything here is paint + interact, so the look
//! is identical in both themes.

use egui::{Align2, Color32, CornerRadius, FontId, Id, Rect, Response, Sense, Stroke, Ui, Vec2};

use super::theme;

pub fn card<R>(ui: &mut Ui, dark: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(theme::card_fill(dark))
        .stroke(Stroke::new(1.0, theme::card_stroke(dark)))
        .corner_radius(theme::CARD_R)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn divider(ui: &mut Ui, dark: bool) {
    let rect = ui.available_rect_before_wrap();
    let y = rect.top() + 1.0;
    ui.painter().line_segment(
        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
        Stroke::new(1.0, theme::card_stroke(dark)),
    );
    ui.add_space(7.0);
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

/// Modern on/off switch (42 x 24 pill with an animated knob).
pub fn switch(ui: &mut Ui, dark: bool, on: &mut bool) -> Response {
    let size = Vec2::new(40.0, 23.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    paint_switch(ui, dark, rect, *on, resp.hovered(), resp.id);
    if resp.hovered() && ui.is_enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// A label + hint on the left, switch pinned right. The labels are
/// clickable too: a 40x23 pill is a small target, and missing it reads
/// as "the setting is stuck".
pub fn switch_row(ui: &mut Ui, dark: bool, title: &str, help: &str, on: &mut bool) -> bool {
    let width = ui.available_width();
    let text_w = (width - 40.0 - 14.0).max(80.0);
    // Measure the text first so the row has a fixed height and the
    // switch sits exactly on its vertical centre.
    let title_font = FontId::new(12.5, egui::FontFamily::Name("bold".into()));
    let help_font = FontId::new(11.0, egui::FontFamily::Proportional);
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
    let height = (title_h + help_h + 10.0).max(34.0);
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
        egui::pos2(rect.left(), text_top),
        title_g,
        theme::strong_text(dark),
    );
    if !help.is_empty() {
        let help_g = painter.layout(help.to_string(), help_font, theme::muted_text(dark), text_w);
        painter.galley(
            egui::pos2(rect.left(), text_top + title_h + 2.0),
            help_g,
            theme::muted_text(dark),
        );
    }
    // The whole row toggles: a 40x23 pill alone is a small target.
    let switch_rect = Rect::from_center_size(
        egui::pos2(rect.right() - 20.0, rect.center().y),
        Vec2::new(40.0, 23.0),
    );
    let mut changed = false;
    if resp.clicked() && ui.is_enabled() {
        *on = !*on;
        changed = true;
    }
    paint_switch(ui, dark, switch_rect, *on, resp.hovered(), resp.id);
    if resp.hovered() && ui.is_enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::CheckBox, *on, title));
    if changed {
        ui.ctx().request_repaint();
    }
    changed
}

fn paint_switch(ui: &Ui, dark: bool, rect: Rect, on: bool, hovered: bool, id: Id) {
    let t = ui.ctx().animate_bool_with_time(id.with("sw"), on, 0.12);
    let off = theme::switch_off(dark);
    let mut fill = off.lerp_to_gamma(theme::accent(dark), t);
    let mut knob = Color32::WHITE;
    if !ui.is_enabled() {
        fill = fill.gamma_multiply(0.5);
        knob = knob.gamma_multiply(0.6);
    } else if hovered {
        fill = fill.gamma_multiply(1.12);
    }
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(12), fill);
    let knob_x = rect.left() + 11.5 + t * (rect.width() - 23.0);
    painter.circle_filled(egui::pos2(knob_x, rect.center().y), 8.5, knob);
}

/// Equal-width segmented control. Returns true when the value changed.
pub fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    dark: bool,
    id: Id,
    options: &[(T, &str)],
    value: &mut T,
) -> bool {
    if options.is_empty() {
        return false;
    }
    let height = 30.0;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, CornerRadius::same(9), theme::field_fill(dark));

    let n = options.len() as f32;
    let seg_w = (width - 4.0) / n;
    let mut changed = false;
    for (i, (opt, label)) in options.iter().enumerate() {
        let r = Rect::from_min_size(
            egui::pos2(rect.left() + 2.0 + i as f32 * seg_w, rect.top() + 2.0),
            Vec2::new(seg_w, height - 4.0),
        );
        let resp = ui.interact(r, id.with(i), Sense::click());
        let selected = *value == *opt;
        let fill = if selected {
            theme::accent(dark)
        } else if resp.hovered() {
            theme::hover_fill(dark)
        } else {
            Color32::TRANSPARENT
        };
        if selected || resp.hovered() {
            painter.rect_filled(r, CornerRadius::same(7), fill);
        }
        let color = if selected {
            theme::on_accent(dark)
        } else {
            theme::muted_text(dark)
        };
        painter.text(
            r.center(),
            Align2::CENTER_CENTER,
            *label,
            FontId::new(12.0, egui::FontFamily::Name("bold".into())),
            color,
        );
        if resp.clicked() && !selected {
            *value = *opt;
            changed = true;
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    if changed {
        ui.ctx().request_repaint();
    }
    changed
}

/// Small selectable pill (quick speed presets, humanizer presets).
pub fn chip(ui: &mut Ui, dark: bool, label: &str, selected: bool) -> Response {
    let font = FontId::new(11.5, egui::FontFamily::Name("bold".into()));
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), font.clone(), theme::strong_text(dark));
    let w = galley.size().x + 20.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::click());
    let fill = if selected {
        theme::accent(dark)
    } else if resp.hovered() {
        theme::hover_fill(dark)
    } else {
        theme::field_fill(dark)
    };
    let stroke = if selected {
        Stroke::NONE
    } else {
        Stroke::new(1.0, theme::card_stroke(dark))
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        if selected {
            theme::on_accent(dark)
        } else {
            theme::muted_text(dark)
        },
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// The hero action button: a tall rounded pill with a painted play/stop
/// icon. Returns the click response.
pub fn big_button(ui: &mut Ui, dark: bool, running: bool, enabled: bool, label: &str) -> Response {
    let height = 62.0;
    let width = ui.available_width();
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    let hover =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("hover"), resp.hovered() && enabled, 0.12);
    let fill = if !enabled {
        theme::hover_fill(dark).gamma_multiply(0.7)
    } else if running {
        theme::danger_fill(dark).lerp_to_gamma(theme::danger_fill(dark).gamma_multiply(1.12), hover)
    } else {
        theme::accent(dark).lerp_to_gamma(theme::accent(dark).gamma_multiply(1.10), hover)
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(16), fill);
    if hover > 0.01 && enabled {
        painter.rect_stroke(
            rect.expand(1.5),
            CornerRadius::same(17),
            Stroke::new(
                1.5,
                if running {
                    theme::danger(dark)
                } else {
                    theme::accent(dark)
                }
                .gamma_multiply(0.35 * hover),
            ),
            egui::StrokeKind::Outside,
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
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), fg)
        .size()
        .x;
    let group_w = 22.0 + 14.0 + text_w;
    let left = rect.center().x - group_w / 2.0;
    let icon_center = egui::pos2(left + 11.0, rect.center().y);
    if running {
        let s = 11.0;
        painter.rect_filled(
            Rect::from_center_size(icon_center, Vec2::splat(s)),
            CornerRadius::same(2),
            fg,
        );
    } else {
        let s = 7.5;
        let pts = vec![
            egui::pos2(icon_center.x - s, icon_center.y - s),
            egui::pos2(icon_center.x - s, icon_center.y + s),
            egui::pos2(icon_center.x + s + 1.0, icon_center.y),
        ];
        painter.add(egui::Shape::convex_polygon(pts, fg, Stroke::NONE));
    }
    painter.text(
        egui::pos2(left + 36.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );

    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if !enabled {
        resp = resp.on_disabled_hover_text("Use the hotkey");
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

/// Value + unit + caption stacked in a column of equal thirds.
pub fn stat_row(ui: &mut Ui, dark: bool, stats: [(String, &str, String); 3]) {
    ui.columns(3, |cols| {
        for (i, (value, label, unit)) in stats.iter().enumerate() {
            let ui = &mut cols[i];
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.label(theme::bold(value.clone(), 19.0).color(theme::strong_text(dark)));
                    if !unit.is_empty() {
                        ui.label(
                            egui::RichText::new(unit.clone())
                                .size(10.5)
                                .color(theme::muted_text(dark)),
                        );
                    }
                });
                ui.label(
                    egui::RichText::new(*label)
                        .size(10.0)
                        .color(theme::faint_text(dark)),
                );
            });
        }
    });
}

/// Rolling CPS sparkline drawn as slim bars.
pub fn sparkline(ui: &mut Ui, dark: bool, values: &[f32], max_cps: f32) {
    let height = 34.0;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter();
    let n = 56usize;
    let peak = max_cps.max(1.0);

    // baseline
    painter.line_segment(
        [
            egui::pos2(rect.left(), rect.bottom() - 0.5),
            egui::pos2(rect.right(), rect.bottom() - 0.5),
        ],
        Stroke::new(1.0, theme::card_stroke(dark)),
    );

    let gap = 2.0;
    let slot = (width - gap * (n as f32 - 1.0)) / n as f32;
    let bar_w = slot.max(1.0);
    for i in 0..n {
        let v = values
            .get(values.len().saturating_sub(n) + i)
            .copied()
            .unwrap_or(0.0);
        let h = (v / peak).clamp(0.0, 1.0) * (height - 4.0);
        let x = rect.left() + i as f32 * (bar_w + gap);
        let bar = Rect::from_min_max(
            egui::pos2(x, rect.bottom() - 1.0 - h.max(1.0)),
            egui::pos2(x + bar_w, rect.bottom() - 1.0),
        );
        let alpha = if i + 6 >= n { 235 } else { 110 };
        let color = theme::accent(dark).gamma_multiply(alpha as f32 / 255.0);
        painter.rect_filled(bar, CornerRadius::same(1), color);
    }
}

pub fn progress_bar(ui: &mut Ui, dark: bool, frac: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 5.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(3), theme::field_fill(dark));
    let w = (rect.width() * frac.clamp(0.0, 1.0)).max(2.0);
    painter.rect_filled(
        Rect::from_min_size(rect.min, Vec2::new(w, rect.height())),
        CornerRadius::same(3),
        theme::accent(dark),
    );
}

/// A small live status pill: dot + text.
pub fn status_pill(ui: &mut Ui, dark: bool, running: bool, text: &str) {
    let dot = if running {
        theme::accent(dark)
    } else {
        theme::faint_text(dark)
    };
    let font = FontId::new(10.5, egui::FontFamily::Name("bold".into()));
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_string(), font.clone(), theme::muted_text(dark));
    let w = galley.size().x + 30.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        CornerRadius::same(11),
        theme::accent_soft(dark).gamma_multiply(if running { 1.0 } else { 0.55 }),
    );
    painter.circle_filled(egui::pos2(rect.left() + 11.0, rect.center().y), 3.2, dot);
    painter.text(
        egui::pos2(rect.left() + 20.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font,
        if running {
            theme::accent(dark)
        } else {
            theme::muted_text(dark)
        },
    );
}
