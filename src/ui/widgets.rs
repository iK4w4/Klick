//! Hand-built widgets: glass panels, pill segmented control
//! (gradient for primary switches, quiet tint for secondary
//! ones), choice chips, switch, accent-gradient hero button,
//! live stats, sparkline. Paint + interact only.

use egui::{Color32, CornerRadius, FontId, Id, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

use super::theme;

fn shadow_rect(ui: &Ui, rect: Rect, radius: f32, shadow: egui::Shadow) {
    let shape = shadow.as_shape(rect, CornerRadius::same(radius.round() as u8));
    ui.painter().add(egui::Shape::Rect(shape));
}

/// Fill + border as ONE rounded-rect shape. Painting them as two
/// shapes double-antialiases the same edge and leaves the rough
/// seam visible around buttons at 125% scaling; one shape lets
/// egui tessellate the edge once, cleanly.
pub fn rounded(ui: &Ui, rect: Rect, radius: f32, fill: Color32, stroke: Stroke) {
    // A 1pt border is 1.25 physical pixels at 125% scaling: it
    // can never render symmetric (one side 1px, the other 2px-ish
    // and feathered soft), which read as rough, uneven edges.
    // Snap hairline borders to exactly one physical pixel.
    let stroke = if (stroke.width - 1.0).abs() < f32::EPSILON {
        Stroke::new(1.0 / ui.ctx().pixels_per_point().max(0.5), stroke.color)
    } else {
        stroke
    };
    ui.painter()
        .add(egui::Shape::Rect(egui::epaint::RectShape::new(
            rect,
            CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8),
            fill,
            stroke,
            egui::StrokeKind::Inside,
        )));
}

/// Eased 0..1 state amount for hover/pressed/selected. Linear
/// colour changes read as steps; a short ease-out makes every
/// button settle instead of snapping.
pub fn animated_bool(ui: &Ui, id: Id, on: bool, seconds: f32) -> f32 {
    ui.ctx()
        .animate_bool_with_time_and_easing(id, on, seconds, egui::emath::easing::quadratic_out)
        .clamp(0.0, 1.0)
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

/// Visible keyboard-focus ring for the hand-built widgets (stock
/// controls get theirs from the visuals; these paint themselves).
pub fn focus_ring(ui: &Ui, dark: bool, rect: Rect, radius: f32, id: Id) {
    focus_ring_color(ui, rect, radius, theme::accent_text(dark), id);
}

/// Focus ring in an explicit colour — needed on the accent
/// gradient (selected primary segment, hero button), where the
/// accent-coloured ring was mint-on-mint and effectively invisible.
pub fn focus_ring_color(ui: &Ui, rect: Rect, radius: f32, color: Color32, id: Id) {
    // Eased in like every other state change, not instant.
    let t = animated_bool(ui, id.with("focus-ring"), true, 0.12);
    rounded(
        ui,
        rect.shrink(1.0),
        (radius - 1.0).max(1.0),
        Color32::TRANSPARENT,
        Stroke::new(2.0, color.gamma_multiply(t)),
    );
}

/// Top highlight line with faded ends, inset past the corner
/// arcs so it never double-edges with the border or ends in a
/// square cut.
pub fn highlight_line(ui: &Ui, rect: Rect, radius: f32, color: Color32) {
    let y = rect.top() + 1.0;
    let x0 = rect.left() + radius + 4.0;
    let x1 = rect.right() - radius - 4.0;
    if x1 <= x0 {
        return;
    }
    let fade = ((x1 - x0) / 2.0).min(28.0);
    let painter = ui.painter();
    for (a, b, alpha) in [
        (x0, x0 + fade, 0.35),
        (x0 + fade, x1 - fade, 1.0),
        (x1 - fade, x1, 0.35),
    ] {
        if b > a {
            painter.line_segment(
                [Pos2::new(a, y), Pos2::new(b, y)],
                Stroke::new(1.0, color.gamma_multiply(alpha)),
            );
        }
    }
}

/// Optical text centring, shared by every hand-painted control.
///
/// `Painter::text` with `Align2::CENTER_CENTER` centres the
/// *galley rect* (full line height, ascent+descent+leading), not
/// the ink. At 125% scaling the pixel-rounded row height shifts
/// the ink up to ~0.8 pt above the control's true centre, which
/// reads as "text not dead centre" in the tab pill and every
/// segmented control. These helpers centre the cap-height band
/// vertically (baseline = centre + cap_height/2, so labels in a
/// row keep one shared baseline) and the ink width horizontally
/// (side bearings differ per label). Cap height is measured from
/// a laid-out "H" in the same font, so it tracks the bundled
/// Inter subset and any size/scaling exactly.
fn cap_height(painter: &egui::Painter, font: &FontId) -> f32 {
    let g = painter.layout_no_wrap("H".to_string(), font.clone(), Color32::WHITE);
    match g.rows.first().and_then(|r| r.row.glyphs.first()) {
        Some(glyph) => {
            let baseline = g.rows[0].pos.y + glyph.pos.y;
            (baseline - g.mesh_bounds.top()).max(1.0)
        }
        None => font.size * 0.72,
    }
}

/// Paint `text` optically centred on `centre`. Returns ink width.
pub fn paint_centered(
    painter: &egui::Painter,
    centre: Pos2,
    text: &str,
    font: FontId,
    color: Color32,
) -> f32 {
    let galley = painter.layout_no_wrap(text.to_string(), font.clone(), color);
    let ink_w = galley.mesh_bounds.width();
    paint_optical(painter, centre, &galley, &font, color);
    ink_w
}

/// Paint `text` with its ink left edge at `left` and the
/// cap-height band centred on `centre_y`. Returns ink width.
pub fn paint_left_centered(
    painter: &egui::Painter,
    left: f32,
    centre_y: f32,
    text: &str,
    font: FontId,
    color: Color32,
) -> f32 {
    let galley = painter.layout_no_wrap(text.to_string(), font.clone(), color);
    let ink_w = galley.mesh_bounds.width();
    let centre = Pos2::new(left + ink_w / 2.0, centre_y);
    paint_optical(painter, centre, &galley, &font, color);
    ink_w
}

/// Ink width of `text` in `font` (for centring icon+text groups).
pub fn ink_width(painter: &egui::Painter, text: &str, font: FontId) -> f32 {
    painter
        .layout_no_wrap(text.to_string(), font, Color32::WHITE)
        .mesh_bounds
        .width()
}

fn paint_optical(
    painter: &egui::Painter,
    centre: Pos2,
    galley: &std::sync::Arc<egui::Galley>,
    font: &FontId,
    color: Color32,
) {
    let baseline = galley
        .rows
        .first()
        .and_then(|r| r.row.glyphs.first().map(|g| r.pos.y + g.pos.y))
        .unwrap_or(galley.rect.height() * 0.8);
    // Galley origin that puts the ink centre on `centre.x` and
    // the cap band centre on `centre.y`.
    let origin = Pos2::new(
        centre.x - galley.mesh_bounds.center().x,
        centre.y + cap_height(painter, font) / 2.0 - baseline,
    );
    painter.galley(origin, galley.clone(), color);
}

/// Bold font shrunk just enough for `label` to fit `max_w`.
pub fn fit_bold(ui: &Ui, label: &str, size: f32, max_w: f32) -> FontId {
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

/// Rounded rect filled with the 135° accent gradient
/// (top-left `from` → bottom-right `to`), as a triangle fan mesh.
pub fn gradient_rect(ui: &Ui, rect: Rect, radius: f32, from: Color32, to: Color32) {
    let r = radius
        .min(rect.width() / 2.0)
        .min(rect.height() / 2.0)
        .max(0.0);
    // Dense corner arcs plus subdivided straight edges. The old
    // 15-degree fan facets were visible on the tab pill and START
    // at 125% scaling, and long fan triangles made the gradient
    // derivative change visibly at each spoke.
    let corner_steps = ((r * ui.ctx().pixels_per_point()).ceil() as usize).clamp(12, 32);
    let corners = [
        (Pos2::new(rect.right() - r, rect.top() + r), -90.0f32),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0),
        (Pos2::new(rect.left() + r, rect.bottom() - r), 90.0),
        (Pos2::new(rect.left() + r, rect.top() + r), 180.0),
    ];
    let mut pts: Vec<Pos2> = Vec::new();
    for (corner_index, (centre, start)) in corners.iter().enumerate() {
        for i in 0..=corner_steps {
            let a = (start + i as f32 * 90.0 / corner_steps as f32).to_radians();
            pts.push(Pos2::new(centre.x + r * a.cos(), centre.y + r * a.sin()));
        }
        // Subdivide the straight edge to the next corner so the
        // gradient interpolation stays smooth across wide buttons.
        let next = corners[(corner_index + 1) % corners.len()].0;
        let edge_start = *pts.last().unwrap();
        let edge_end = match corner_index {
            0 => Pos2::new(rect.right(), next.y),
            1 => Pos2::new(next.x, rect.bottom()),
            2 => Pos2::new(rect.left(), next.y),
            _ => Pos2::new(next.x, rect.top()),
        };
        let edge_len = edge_start.distance(edge_end);
        let edge_steps = (edge_len / 28.0).ceil().max(1.0) as usize;
        for i in 1..edge_steps {
            pts.push(edge_start.lerp(edge_end, i as f32 / edge_steps as f32));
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
    // Feathered edge ring: a raw mesh gets no anti-aliasing from
    // the tessellator (only Path/Rect shapes do), so the curved
    // edge stair-stepped visibly at 125% scaling — the selected
    // tab segment and START looked jagged. An outer ring pushed
    // ~1 physical pixel out along each point's normal from the
    // centre, fading to transparent, is the same trick epaint's
    // fill_closed_path uses.
    let feather = 1.0 / ui.ctx().pixels_per_point().max(0.5);
    let ring_start = mesh.vertices.len() as u32;
    for p in &pts {
        let dir = (*p - centre).normalized();
        let outer = *p + dir * feather;
        mesh.colored_vertex(outer, color_at(*p).gamma_multiply(0.0));
    }
    for i in 0..n {
        let a = 1 + i;
        let b = 1 + (i + 1) % n;
        let a2 = ring_start + i;
        let b2 = ring_start + (i + 1) % n;
        mesh.add_triangle(a, a2, b);
        mesh.add_triangle(b, a2, b2);
    }
    ui.painter().add(egui::Shape::Mesh(mesh.into()));
}

/// Panel: solid glass, radius 20, glass border, highlight line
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
    // Highlight inside the top edge, faded at the ends.
    highlight_line(
        ui,
        resp.response.rect,
        theme::card_r(),
        theme::highlight(dark),
    );
    resp.inner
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

/// Inset grouped list (Settings): one recessed surface holding
/// uniform rows, separated by hairlines. Rows share both edges;
/// the group's own padding is the only inset, so every label
/// starts on one line and every control ends on one line.
pub fn group<R>(ui: &mut Ui, dark: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(theme::field_fill(dark).lerp_to_gamma(theme::panel_fill(dark), 0.35))
        .stroke(Stroke::new(1.0, theme::glass_border(dark)))
        .corner_radius(14.0)
        .inner_margin(egui::Margin::symmetric(14, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            add(ui)
        })
        .inner
}

/// Hairline between two rows of a `group`.
pub fn group_divider(ui: &mut Ui, dark: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.left(), rect.center().y),
            Pos2::new(rect.right(), rect.center().y),
        ],
        Stroke::new(1.0, theme::border(dark)),
    );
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

/// Switch: 40×22 track, 16 knob, 3 inset. `label` is the
/// accessible name: the visible row label sits beside it, so
/// without this every bare switch announced as just "Switch".
pub fn switch(ui: &mut Ui, dark: bool, label: &str, on: &mut bool) -> Response {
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
        focus_ring(ui, dark, rect, 17.0, resp.id);
    }
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, label)
    });
    if resp.hovered() && ui.is_enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Label + help left, switch right; the panel pad is the left
/// pad and the switch sits on the content's right edge.
/// Whole row toggles.
pub fn switch_row(ui: &mut Ui, dark: bool, title: &str, help: &str, on: &mut bool) -> bool {
    switch_row_h(ui, dark, title, help, on, 40.0)
}

pub fn switch_row_h(
    ui: &mut Ui,
    dark: bool,
    title: &str,
    help: &str,
    on: &mut bool,
    min_h: f32,
) -> bool {
    switch_row_full(ui, dark, title, help, on, min_h).0
}

/// Switch row with no visible help text; the explanation lives
/// in a hover tooltip so the row stays one standard height.
pub fn switch_row_tip(
    ui: &mut Ui,
    dark: bool,
    title: &str,
    tip: &str,
    on: &mut bool,
    min_h: f32,
) -> bool {
    let (changed, resp) = switch_row_full(ui, dark, title, "", on, min_h);
    if !tip.is_empty() {
        if resp.has_focus() && !resp.hovered() {
            // The explanation must not be hover-only: keyboard
            // focus shows the same tooltip.
            resp.show_tooltip_text(tip);
        }
        resp.on_hover_text(tip);
    }
    changed
}

fn switch_row_full(
    ui: &mut Ui,
    dark: bool,
    title: &str,
    help: &str,
    on: &mut bool,
    min_h: f32,
) -> (bool, Response) {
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
    let height = (title_h + help_h + 12.0).max(min_h);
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
        focus_ring(
            ui,
            dark,
            switch_rect.expand2(Vec2::new(0.0, 5.0)),
            16.0,
            resp.id,
        );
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
    (changed, resp)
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
    } else {
        let hover = animated_bool(ui, id.with("hover"), hovered, 0.12);
        fill = fill.gamma_multiply(1.0 + 0.10 * hover);
    }
    rounded(
        ui,
        rect,
        11.0,
        fill,
        Stroke::new(
            1.0,
            theme::strong_text(dark).gamma_multiply(0.22 * (1.0 - t)),
        ),
    );
    let painter = ui.painter();
    let knob_x = rect.left() + 11.0 + t * (rect.width() - 22.0);
    let c = Pos2::new(knob_x, rect.center().y);
    painter.circle_filled(c + Vec2::new(0.0, 1.0), 8.0, Color32::from_black_alpha(28));
    painter.circle_filled(c, 8.0, knob);
    // Knob edge: the white off-knob vanished against the light
    // track (1.84:1); a quiet stroke keeps it defined.
    painter.circle_stroke(
        c,
        7.5,
        Stroke::new(
            1.0,
            theme::border_strong(dark).gamma_multiply(0.55 * (1.0 - t) + 0.15),
        ),
    );
}

/// View pill: glass track, segments inset 3, one accent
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
    let n = options.len() as f32;
    let seg_w = (width - 6.0) / n;
    let seg_at = |i: f32| {
        Rect::from_min_size(
            Pos2::new(rect.left() + 3.0 + i * seg_w, rect.top() + 3.0),
            Vec2::new(seg_w, height - 6.0),
        )
    };

    // Interact first so hover/pressed can be painted smoothly in
    // the same frame; painting first made state changes snap a
    // frame late and left rough seams around the highlight.
    let mut responses = Vec::with_capacity(options.len());
    for i in 0..options.len() {
        responses.push(ui.interact(seg_at(i as f32), id.with(i), Sense::click()));
    }

    let painter = ui.painter().clone();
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
    rounded(
        ui,
        rect,
        height / 2.0,
        theme::field_fill(dark).lerp_to_gamma(theme::panel_fill(dark), 0.35),
        Stroke::new(1.0, theme::glass_border(dark)),
    );

    let current = options.iter().position(|(o, _)| o == value).unwrap_or(0);
    let slide = animated_slide(ui, id.with("slide"), current as f32);
    let hl = seg_at(slide);
    let selected_hover = animated_bool(
        ui,
        id.with("selected-hover"),
        responses[current].hovered() && ui.is_enabled(),
        0.12,
    );
    let selected_pressed = animated_bool(
        ui,
        id.with("selected-pressed"),
        responses[current].is_pointer_button_down_on() && ui.is_enabled(),
        0.08,
    );
    if quiet || !ui.is_enabled() {
        let fill = lerp_color(
            theme::accent_soft(dark),
            theme::accent_soft(dark).lerp_to_gamma(theme::accent2(dark), 0.16),
            selected_hover,
        );
        let fill = lerp_color(
            fill,
            theme::accent_soft(dark).lerp_to_gamma(theme::accent2(dark), 0.28),
            selected_pressed,
        );
        rounded(
            ui,
            hl,
            14.0,
            fill,
            Stroke::new(
                1.0,
                theme::accent2(dark).gamma_multiply(0.45 + 0.25 * selected_hover),
            ),
        );
    } else {
        shadow_rect(
            ui,
            hl,
            hl.height() / 2.0,
            egui::Shadow {
                offset: [0, 1],
                blur: 5,
                spread: 0,
                color: theme::accent2(dark)
                    .gamma_multiply(0.09 + 0.05 * selected_hover - 0.04 * selected_pressed),
            },
        );
        // Light theme darkens on hover instead: white text on
        // the lightened accent measured 4.05:1 at this size.
        let lighten = (if dark { 0.08 } else { -0.08 }) * selected_hover - 0.05 * selected_pressed;
        let from = if lighten >= 0.0 {
            theme::accent(dark).lerp_to_gamma(Color32::WHITE, lighten)
        } else {
            theme::accent(dark).lerp_to_gamma(theme::accent2(dark), -lighten * 2.0)
        };
        let to = if lighten >= 0.0 {
            theme::accent2(dark).lerp_to_gamma(Color32::WHITE, lighten)
        } else {
            theme::accent2(dark).gamma_multiply(1.0 + lighten)
        };
        gradient_rect(ui, hl, hl.height() / 2.0, from, to);
        rounded(
            ui,
            hl,
            14.0,
            Color32::TRANSPARENT,
            Stroke::new(
                1.0,
                theme::accent2(dark)
                    .lerp_to_gamma(Color32::WHITE, 0.18)
                    .gamma_multiply(0.45 + 0.25 * selected_hover),
            ),
        );
    }

    let mut changed = false;
    for (i, (opt, label)) in options.iter().enumerate() {
        let r = seg_at(i as f32);
        let resp = &responses[i];
        let hover = animated_bool(
            ui,
            id.with(("hover", i)),
            resp.hovered() && ui.is_enabled(),
            0.12,
        );
        let pressed = animated_bool(
            ui,
            id.with(("pressed", i)),
            resp.is_pointer_button_down_on() && ui.is_enabled(),
            0.08,
        );
        if *value != *opt && (hover > 0.01 || pressed > 0.01) {
            let fill = lerp_color(
                Color32::TRANSPARENT,
                theme::hover_fill(dark).gamma_multiply(0.55),
                hover,
            );
            let fill = lerp_color(fill, theme::accent_soft(dark), pressed * 0.65);
            rounded(ui, r, 14.0, fill, Stroke::NONE);
        }
        let under = (1.0 - (slide - i as f32).abs()).clamp(0.0, 1.0);
        let base = lerp_color(theme::muted_text(dark), theme::strong_text(dark), hover);
        let chosen = if quiet || !ui.is_enabled() {
            theme::accent_text(dark)
        } else {
            theme::on_accent(dark)
        };
        let color = lerp_color(base, chosen, under);
        let font = fit_bold(ui, label, 12.0, (seg_w - 10.0).max(24.0));
        paint_centered(
            &painter,
            r.center() + Vec2::new(0.0, 0.5 * pressed),
            label,
            font,
            color,
        );
        if resp.has_focus() {
            if !quiet && ui.is_enabled() && *value == *opt {
                focus_ring_color(ui, r, 14.0, theme::on_accent(dark), resp.id);
            } else {
                focus_ring(ui, dark, r, 14.0, resp.id);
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

/// Cubic-eased slide between segment indices. egui's value
/// animation is linear, which made the tab pill start and stop
/// abruptly; this keeps the same duration with a smooth settle
/// and correctly retargets mid-flight.
fn animated_slide(ui: &Ui, id: Id, target: f32) -> f32 {
    #[derive(Clone, Copy)]
    struct Slide {
        from: f32,
        to: f32,
        started: f64,
        value: f32,
    }
    let now = ui.ctx().input(|i| i.time);
    let mut slide = ui.ctx().data_mut(|data| {
        *data.get_temp_mut_or_insert_with(id, || Slide {
            from: target,
            to: target,
            started: now,
            value: target,
        })
    });
    if (slide.to - target).abs() > f32::EPSILON {
        slide = Slide {
            from: slide.value,
            to: target,
            started: now,
            value: slide.value,
        };
    }
    let t = ((now - slide.started) / 0.18).clamp(0.0, 1.0) as f32;
    let eased = 1.0 - (1.0 - t).powi(3);
    slide.value = slide.from + (slide.to - slide.from) * eased;
    ui.ctx().data_mut(|data| data.insert_temp(id, slide));
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    slide.value
}

/// Choice button as a chip: chosen = accent tint + accent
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
    let hover = animated_bool(
        ui,
        resp.id.with("hover"),
        interactive && resp.hovered() && ui.is_enabled(),
        0.12,
    );
    let pressed = animated_bool(
        ui,
        resp.id.with("pressed"),
        interactive && resp.is_pointer_button_down_on() && ui.is_enabled(),
        0.08,
    );
    let chosen = animated_bool(ui, resp.id.with("selected"), selected, 0.14);
    let resting = theme::chip_fill(dark);
    let mut fill = lerp_color(resting, theme::hover_fill(dark), hover);
    fill = lerp_color(fill, theme::accent_soft(dark), chosen);
    fill = lerp_color(
        fill,
        theme::accent_soft(dark).lerp_to_gamma(theme::accent2(dark), 0.18),
        pressed,
    );
    let mut border = lerp_color(
        theme::glass_border(dark),
        theme::glass_border(dark).lerp_to_gamma(theme::accent2(dark), 0.40),
        hover,
    );
    border = lerp_color(border, theme::accent2(dark).gamma_multiply(0.65), chosen);
    rounded(ui, rect, 11.0, fill, Stroke::new(1.0, border));
    highlight_line(
        ui,
        rect,
        11.0,
        theme::highlight(dark).gamma_multiply(0.75 + 0.25 * hover),
    );
    let font = fit_bold(ui, label, 12.0, (w - 12.0).max(20.0));
    let mut color = lerp_color(theme::muted_text(dark), theme::strong_text(dark), hover);
    color = lerp_color(color, theme::accent_text(dark), chosen);
    paint_centered(
        ui.painter(),
        rect.center() + Vec2::new(0.0, 0.5 * pressed),
        label,
        font,
        color,
    );
    if resp.has_focus() {
        focus_ring(ui, dark, rect, 11.0, resp.id);
    }
    if interactive {
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, label)
        });
    } else {
        // A state marker, not a control: announcing it as a
        // disabled button promised an action that does not exist.
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Label,
                true,
                if selected {
                    format!("{label} (current)")
                } else {
                    label.to_string()
                },
            )
        });
    }
    if interactive && resp.hovered() && ui.is_enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Hero action: accent button scaled up — mint gradient,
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
    let hover = animated_bool(ui, resp.id.with("hover"), resp.hovered() && enabled, 0.12);
    let pressed = animated_bool(
        ui,
        resp.id.with("pressed"),
        resp.is_pointer_button_down_on() && enabled,
        0.08,
    );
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
                    theme::danger_fill(dark).gamma_multiply(0.10 + 0.05 * hover - 0.04 * pressed)
                } else {
                    theme::accent2(dark).gamma_multiply(0.09 + 0.05 * hover - 0.04 * pressed)
                },
            },
        );
        if running {
            let mut fill = theme::danger_fill(dark)
                .lerp_to_gamma(theme::danger_fill(dark).gamma_multiply(1.12), hover);
            fill = fill.gamma_multiply(1.0 - 0.08 * pressed);
            rounded(ui, rect, radius, fill, Stroke::NONE);
        } else {
            // Light theme darkens on hover (see segmented).
            let lighten = (if dark { 0.10 } else { -0.10 }) * hover - 0.06 * pressed;
            let from = if lighten >= 0.0 {
                theme::accent(dark).lerp_to_gamma(Color32::WHITE, lighten)
            } else {
                theme::accent(dark).lerp_to_gamma(theme::accent2(dark), -lighten * 2.0)
            };
            let to = if lighten >= 0.0 {
                theme::accent2(dark).lerp_to_gamma(Color32::WHITE, lighten)
            } else {
                theme::accent2(dark).gamma_multiply(1.0 + lighten)
            };
            gradient_rect(ui, rect, radius, from, to);
        }
        rounded(
            ui,
            rect,
            radius,
            Color32::TRANSPARENT,
            Stroke::new(
                1.0,
                if running {
                    theme::danger_fill(dark).lerp_to_gamma(Color32::WHITE, 0.25)
                } else {
                    theme::accent2(dark).lerp_to_gamma(Color32::WHITE, 0.25)
                }
                .gamma_multiply(0.55 + 0.20 * hover),
            ),
        );
        highlight_line(ui, rect, radius, Color32::from_white_alpha(46));
    } else {
        rounded(
            ui,
            rect,
            radius,
            theme::chip_fill(dark),
            Stroke::new(1.0, theme::glass_border(dark)),
        );
    }

    let fg = if !enabled {
        theme::disabled_text(dark)
    } else if running {
        Color32::WHITE
    } else {
        theme::on_accent(dark)
    };
    let font = FontId::new(17.0, egui::FontFamily::Name("bold".into()));
    let text_w = ink_width(&painter, label, font.clone());
    // Centre the ink group, not an assumed slot: the play
    // triangle's ink is 15 wide, the stop square 11 — the old
    // fixed 20-wide slot pushed the whole group ~2pt right.
    let icon_w = if running { 11.0 } else { 15.0 };
    let group_w = icon_w + 12.0 + text_w;
    let left = rect.center().x - group_w / 2.0;
    let content_y = rect.center().y + 0.5 * pressed;
    let icon_center = Pos2::new(left + icon_w / 2.0, content_y);
    if running {
        painter.rect_filled(
            Rect::from_center_size(icon_center, Vec2::splat(11.0)),
            CornerRadius::same(2),
            fg,
        );
    } else {
        let s = 7.0;
        let pts = vec![
            Pos2::new(icon_center.x - s - 0.5, icon_center.y - s),
            Pos2::new(icon_center.x - s - 0.5, icon_center.y + s),
            Pos2::new(icon_center.x + s + 0.5, icon_center.y),
        ];
        painter.add(egui::Shape::convex_polygon(pts, fg, Stroke::NONE));
    }
    paint_left_centered(&painter, left + icon_w + 12.0, content_y, label, font, fg);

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
            resp.id,
        );
    }
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if !enabled {
        // on_hover_text, not on_disabled_hover_text: the ui
        // itself is enabled (only this button is inert, via
        // Sense::hover), so egui's disabled-tooltip gate
        // (!response.enabled) never opened and this text
        // could never show.
        resp = resp.on_hover_text(match label {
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
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 52.0), Sense::hover());
    // The numbers are painted, not widgets: give assistive
    // tech the same three values as one status line.
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Status,
            true,
            stats
                .iter()
                .map(|(value, label, unit)| {
                    if unit.is_empty() {
                        format!("{value} {label}")
                    } else {
                        format!("{value} {unit} {label}")
                    }
                })
                .collect::<Vec<_>>()
                .join(", "),
        )
    });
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
        let value_w = ink_width(painter, value, value_font.clone());
        let unit_w = if unit.is_empty() {
            0.0
        } else {
            3.0 + ink_width(painter, unit, unit_font.clone())
        };
        let left = cx - (value_w + unit_w) / 2.0;
        paint_left_centered(
            painter,
            left,
            rect.top() + 15.0,
            value,
            value_font,
            theme::strong_text(dark),
        );
        if !unit.is_empty() {
            paint_left_centered(
                painter,
                left + value_w + 3.0,
                rect.top() + 19.0,
                unit,
                unit_font,
                theme::muted_text(dark),
            );
        }
        paint_centered(
            painter,
            Pos2::new(cx, rect.top() + 40.0),
            label,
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
    rounded(
        ui,
        rect,
        12.0,
        theme::field_fill(dark),
        Stroke::new(1.0, theme::border(dark)),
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
    // Grid: two faint lines plus the baseline. Idle keeps
    // only the baseline + dashed target: four horizontals in
    // a 42pt well read as clutter with no line to judge.
    for frac in if values.is_empty() {
        [0.0, 0.0]
    } else {
        [1.0 / 3.0, 2.0 / 3.0]
    } {
        if frac == 0.0 {
            continue;
        }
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
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::ProgressIndicator,
            true,
            format!("{}%", (frac.clamp(0.0, 1.0) * 100.0).round() as i32),
        )
    });
    let painter = ui.painter();
    rounded(
        ui,
        rect,
        3.0,
        theme::panel_fill(dark).lerp_to_gamma(theme::strong_text(dark), 0.14),
        Stroke::NONE,
    );
    let _ = painter;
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
    let text_w = ink_width(ui.painter(), text, font.clone());
    // Equal ink pads: dot ink starts 9.8 from the left edge,
    // so the right pad matches at 9.8 (was 12, group sat left).
    let w = text_w + 31.8;
    let h = 28.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, text));
    let painter = ui.painter();
    let active = animated_bool(ui, resp.id.with("running"), running, 0.16);
    rounded(
        ui,
        rect,
        14.0,
        lerp_color(theme::panel_fill(dark), theme::accent_soft(dark), active),
        Stroke::new(
            1.0,
            lerp_color(
                theme::glass_border(dark),
                theme::accent2(dark).gamma_multiply(0.45),
                active,
            ),
        ),
    );
    let dot = lerp_color(theme::faint_text(dark), theme::accent(dark), active);
    painter.circle_filled(Pos2::new(rect.left() + 13.0, rect.center().y), 3.2, dot);
    paint_left_centered(
        painter,
        rect.left() + 22.0,
        rect.center().y,
        text,
        font,
        lerp_color(theme::muted_text(dark), theme::accent_text(dark), active),
    );
}
