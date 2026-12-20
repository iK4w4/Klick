//! Headless screenshots of the real UI (test-only).
//!
//! Runs `App::draw` on a plain egui context, tessellates the output and
//! rasterises the triangles in software, so the layout can be checked
//! on any machine without a GPU or a window:
//!
//! ```text
//! cargo test snapshots -- --ignored
//! ```
//!
//! PPM files land in `target/snapshots/`.

use super::*;
use crate::config::ConfigFile;
use egui::epaint::{ClippedPrimitive, Primitive};
use egui::{Color32, Pos2, Rect, TextureId};
use std::collections::HashMap;

const PPP: f32 = 1.5;

struct Tex {
    w: usize,
    h: usize,
    px: Vec<Color32>,
}

struct Canvas {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
}

impl Canvas {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            px: vec![[0.0, 0.0, 0.0, 1.0]; w * h],
        }
    }

    fn save_ppm(&self, path: &std::path::Path) {
        let mut out = format!("P6\n{} {}\n255\n", self.w, self.h).into_bytes();
        for p in &self.px {
            for c in &p[..3] {
                out.push((c.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
        std::fs::write(path, out).unwrap();
    }
}

fn sample(t: &Tex, u: f32, v: f32) -> [f32; 4] {
    if t.w == 0 || t.h == 0 {
        return [0.0; 4];
    }
    let x = (u * t.w as f32 - 0.5).clamp(0.0, (t.w - 1) as f32);
    let y = (v * t.h as f32 - 0.5).clamp(0.0, (t.h - 1) as f32);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(t.w - 1), (y0 + 1).min(t.h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let g = |xx: usize, yy: usize| {
        let c = t.px[yy * t.w + xx];
        [c.r() as f32, c.g() as f32, c.b() as f32, c.a() as f32]
    };
    let (a, b, c, d) = (g(x0, y0), g(x1, y0), g(x0, y1), g(x1, y1));
    let mut o = [0.0; 4];
    for i in 0..4 {
        let top = a[i] + (b[i] - a[i]) * fx;
        let bot = c[i] + (d[i] - c[i]) * fx;
        o[i] = (top + (bot - top) * fy) / 255.0;
    }
    o
}

fn raster(canvas: &mut Canvas, prims: &[ClippedPrimitive], texes: &HashMap<TextureId, Tex>) {
    for cp in prims {
        let Primitive::Mesh(mesh) = &cp.primitive else {
            continue;
        };
        let Some(tex) = texes.get(&mesh.texture_id) else {
            continue;
        };
        let clip = Rect::from_min_max(
            Pos2::new(cp.clip_rect.min.x * PPP, cp.clip_rect.min.y * PPP),
            Pos2::new(cp.clip_rect.max.x * PPP, cp.clip_rect.max.y * PPP),
        );
        for tri in mesh.indices.as_chunks::<3>().0 {
            let v = [
                &mesh.vertices[tri[0] as usize],
                &mesh.vertices[tri[1] as usize],
                &mesh.vertices[tri[2] as usize],
            ];
            let p: Vec<(f32, f32)> = v.iter().map(|v| (v.pos.x * PPP, v.pos.y * PPP)).collect();
            let area =
                (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
            if area.abs() < 1e-6 {
                continue;
            }
            let minx = p
                .iter()
                .map(|q| q.0)
                .fold(f32::MAX, f32::min)
                .max(clip.min.x)
                .max(0.0)
                .floor() as i32;
            let maxx = p
                .iter()
                .map(|q| q.0)
                .fold(f32::MIN, f32::max)
                .min(clip.max.x)
                .min(canvas.w as f32)
                .ceil() as i32;
            let miny = p
                .iter()
                .map(|q| q.1)
                .fold(f32::MAX, f32::min)
                .max(clip.min.y)
                .max(0.0)
                .floor() as i32;
            let maxy = p
                .iter()
                .map(|q| q.1)
                .fold(f32::MIN, f32::max)
                .min(clip.max.y)
                .min(canvas.h as f32)
                .ceil() as i32;
            for y in miny..maxy {
                for x in minx..maxx {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    if px < clip.min.x || px >= clip.max.x || py < clip.min.y || py >= clip.max.y {
                        continue;
                    }
                    let w0 = ((p[1].0 - px) * (p[2].1 - py) - (p[2].0 - px) * (p[1].1 - py)) / area;
                    let w1 = ((p[2].0 - px) * (p[0].1 - py) - (p[0].0 - px) * (p[2].1 - py)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }
                    let u = w0 * v[0].uv.x + w1 * v[1].uv.x + w2 * v[2].uv.x;
                    let vv = w0 * v[0].uv.y + w1 * v[1].uv.y + w2 * v[2].uv.y;
                    let t = sample(tex, u, vv);
                    let mut src = [0.0f32; 4];
                    for (i, s) in src.iter_mut().enumerate() {
                        let c = |vx: &egui::epaint::Vertex| match i {
                            0 => vx.color.r(),
                            1 => vx.color.g(),
                            2 => vx.color.b(),
                            _ => vx.color.a(),
                        } as f32 / 255.0;
                        *s = (w0 * c(v[0]) + w1 * c(v[1]) + w2 * c(v[2])) * t[i];
                    }
                    let d = &mut canvas.px[y as usize * canvas.w + x as usize];
                    for i in 0..3 {
                        d[i] = src[i] + d[i] * (1.0 - src[3]);
                    }
                }
            }
        }
    }
}

fn shot(name: &str, w: f32, h: f32, setup: impl Fn(&mut App)) {
    if let Ok(only) = std::env::var("KLICK_PROOF_ONLY") {
        if !only.split(',').any(|part| name.contains(part)) {
            return;
        }
    }
    shot_tabs(name, w, h, setup, 0)
}

fn shot_tabs(name: &str, w: f32, h: f32, setup: impl Fn(&mut App), tabs: usize) {
    let ctx = egui::Context::default();
    let shared = Arc::new(SharedState::new(ConfigFile::default()));
    let mut app = App::with_ctx(&ctx, shared);
    setup(&mut app);
    let dark = lock_read(&app.shared.config).app.dark_theme;
    theme::apply(&ctx, dark);
    app.last_theme_dark = dark;
    let mut texes: HashMap<TextureId, Tex> = HashMap::new();
    let mut last = None;
    for frame in 0..(tabs + 3).max(8) {
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(w, h))),
            time: Some(frame as f64 * 0.1),
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(PPP);
        if frame >= 1 && frame <= tabs {
            for _ in 0..1 {
                raw.events.push(egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
                raw.events.push(egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
        }
        let mut out = ctx.run_ui(raw, |ui| app.draw(ui));
        for (id, deltas) in &out.textures_delta.set {
            for delta in deltas.iter() {
                let egui::ImageData::Color(img) = &delta.image;
                let [iw, ih] = img.resolution();
                match delta.pos {
                    None => {
                        texes.insert(
                            *id,
                            Tex {
                                w: iw,
                                h: ih,
                                px: img.pixels().to_vec(),
                            },
                        );
                    }
                    Some([ox, oy]) => {
                        let Some(t) = texes.get_mut(id) else {
                            continue;
                        };
                        for yy in 0..ih {
                            for xx in 0..iw {
                                t.px[(oy + yy) * t.w + ox + xx] = img.pixels()[yy * iw + xx];
                            }
                        }
                    }
                }
            }
        }
        out.textures_delta.clear();
        last = Some(ctx.tessellate(out.shapes, out.pixels_per_point));
    }
    let mut canvas = Canvas::new((w * PPP) as usize, (h * PPP) as usize);
    raster(&mut canvas, &last.unwrap(), &texes);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/snapshots");
    std::fs::create_dir_all(&dir).unwrap();
    canvas.save_ppm(&dir.join(format!("{name}.ppm")));
}

/// Drive a fresh app at one size for `frames` frames and hand
/// it back settled (flex distribution converged).
fn settled(w: f32, h: f32, setup: impl Fn(&mut App), frames: usize) -> App {
    let ctx = egui::Context::default();
    let shared = Arc::new(SharedState::new(ConfigFile::default()));
    let mut app = App::with_ctx(&ctx, shared);
    setup(&mut app);
    let dark = lock_read(&app.shared.config).app.dark_theme;
    theme::apply(&ctx, dark);
    app.last_theme_dark = dark;
    for frame in 0..frames {
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(w, h))),
            time: Some(frame as f64 * 0.1),
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(PPP);
        let mut out = ctx.run_ui(raw, |ui| app.draw(ui));
        out.textures_delta.clear();
    }
    app
}

fn pad_top(app: &mut App, ctx: &egui::Context, t0: f64) -> f32 {
    // Enough frames for the flex distribution to converge, as it
    // does in the real app (each correction requests a repaint).
    for frame in 0..10 {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(DEFAULT_W, DEFAULT_H),
            )),
            time: Some(t0 + frame as f64 * 0.1),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.draw(ui));
        out.textures_delta.clear();
    }
    app.pad_rect.expect("test pad drawn").top()
}

/// One fixed/clamped-size step's settled scroll geometry.
struct SeqStep {
    w: f32,
    h: f32,
    content_h: f32,
    viewport_h: f32,
    offset: f32,
    pad_top: Option<f32>,
    pad_bottom: Option<f32>,
}

/// Drive ONE app instance through fixed-frame monitor changes
/// (960x660 -> work-area clamp -> 960x660), settling several
/// frames per size, optionally wheel-scrolling at a step.
/// Returns each step's settled scroll geometry; with `save`,
/// also writes a PPM of the last frame of every step.
fn resize_seq(
    name: &str,
    setup: impl Fn(&mut App),
    steps: &[(f32, f32, bool, usize)],
    save: bool,
) -> Vec<SeqStep> {
    let ctx = egui::Context::default();
    let shared = Arc::new(SharedState::new(ConfigFile::default()));
    let mut app = App::with_ctx(&ctx, shared);
    setup(&mut app);
    let dark = lock_read(&app.shared.config).app.dark_theme;
    theme::apply(&ctx, dark);
    app.last_theme_dark = dark;
    let mut texes: HashMap<TextureId, Tex> = HashMap::new();
    let mut time = 0.0f64;
    let mut out_steps = Vec::new();
    for (i, &(w, h, scroll, frames)) in steps.iter().enumerate() {
        let mut last = None;
        for frame in 0..frames {
            time += 0.05;
            let mut raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(w, h))),
                time: Some(time),
                ..Default::default()
            };
            raw.viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(PPP);
            if scroll && frame == 4 {
                raw.events
                    .push(egui::Event::PointerMoved(egui::pos2(w / 2.0, h / 2.0)));
                raw.events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, -6.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut out = ctx.run_ui(raw, |ui| app.draw(ui));
            for (id, deltas) in &out.textures_delta.set {
                for delta in deltas.iter() {
                    let egui::ImageData::Color(img) = &delta.image;
                    let [iw, ih] = img.resolution();
                    match delta.pos {
                        None => {
                            texes.insert(
                                *id,
                                Tex {
                                    w: iw,
                                    h: ih,
                                    px: img.pixels().to_vec(),
                                },
                            );
                        }
                        Some([ox, oy]) => {
                            let Some(t) = texes.get_mut(id) else {
                                continue;
                            };
                            for yy in 0..ih {
                                for xx in 0..iw {
                                    t.px[(oy + yy) * t.w + ox + xx] = img.pixels()[yy * iw + xx];
                                }
                            }
                        }
                    }
                }
            }
            out.textures_delta.clear();
            last = Some(ctx.tessellate(out.shapes, out.pixels_per_point));
        }
        if save {
            let mut canvas = Canvas::new((w * PPP) as usize, (h * PPP) as usize);
            raster(&mut canvas, &last.unwrap(), &texes);
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/snapshots");
            std::fs::create_dir_all(&dir).unwrap();
            canvas.save_ppm(&dir.join(format!("{name}_step{i}_{w:.0}x{h:.0}.ppm")));
        }
        let (content_h, viewport_h, offset) = app.last_scroll;
        out_steps.push(SeqStep {
            w,
            h,
            content_h,
            viewport_h,
            offset,
            pad_top: app.pad_rect.map(|r| r.top()),
            pad_bottom: app.pad_rect.map(|r| r.bottom()),
        });
    }
    out_steps
}

/// Layout probe (ignored): prints panel spans / naturals /
/// section rects / divider ys for the states the audit flagged,
/// plus the true item-spacing insertion count per panel
/// (drawn-height delta between stretch 0 and stretch 10 on
/// frame 1, where the explicit distribution is identical).
#[test]
#[ignore]
fn layout_probe() {
    let report = |label: &str, app: &App| {
        let [(y0, y1, ih), (z0, z1, _)] = app.panel_spans;
        eprintln!(
            "{label}: L {y0:.1}..{y1:.1} dead {:.1} | R {z0:.1}..{z1:.1} dead {:.1} | inner {ih:.1} scroll {:?} pad {:?} div {:?} sect {:?} natural {:?}",
            y0 + ih - y1,
            z0 + ih - z1,
            app.last_scroll,
            app.pad_rect.map(|r| (r.top(), r.bottom())),
            app.divider_ys,
            app.section_rects
                .iter()
                .map(|r| r.map(|r| (r.top(), r.bottom())))
                .collect::<Vec<_>>(),
            app.panel_natural,
        );
    };
    for (label, setup) in [
        ("clicker-cursor", 0),
        ("clicker-spot", 1),
        ("clicker-area", 2),
        ("clicker-route0", 3),
        ("clicker-route3", 4),
        ("clicker-key", 5),
        ("advanced", 6),
        ("settings", 7),
        ("settings-warn", 8),
        ("advanced-custom", 9),
    ] {
        if let Ok(only) = std::env::var("KLICK_PROBE_ONLY") {
            if !label.contains(&only) {
                continue;
            }
        }
        let app = settled(
            960.0,
            660.0,
            |a| match setup {
                1 => {
                    let mut p = lock_write(&a.shared.profile);
                    p.position.mode = PositionMode::Fixed;
                    p.position.fixed = Some(Point { x: 640, y: 360 });
                }
                2 => lock_write(&a.shared.profile).position.mode = PositionMode::Area,
                3 => lock_write(&a.shared.profile).position.mode = PositionMode::Points,
                4 => {
                    let mut p = lock_write(&a.shared.profile);
                    p.position.mode = PositionMode::Points;
                    p.position.points = vec![
                        Point { x: 100, y: 200 },
                        Point { x: 640, y: 360 },
                        Point { x: 1200, y: 90 },
                    ];
                }
                5 => {
                    lock_write(&a.shared.profile).click.target = PressTarget::Key { key: 0x41 };
                }
                6 => a.tab = Tab::Advanced,
                7 => a.tab = Tab::Settings,
                8 => {
                    a.tab = Tab::Settings;
                    *lock_write(&a.shared.hotkey_conflict) =
                        Some("Emergency stop key is taken by another app".to_string());
                    a.shared
                        .set_startup_warning("Start with Windows could not be read.".to_string());
                }
                9 => {
                    a.tab = Tab::Advanced;
                    lock_write(&a.shared.profile).random.jitter_percent = 7.0;
                }
                _ => {}
            },
            5,
        );
        report(label, &app);
        // Gap-count probe: frame 1 at stretch 0 vs 10.
        let mut drawn = [0.0f32; 4];
        for (k, s) in [0.0f32, 10.0].iter().enumerate() {
            let app = settled(
                960.0,
                660.0,
                |a| {
                    a.flex_stretch_override = Some(*s);
                    match setup {
                        1 => {
                            let mut p = lock_write(&a.shared.profile);
                            p.position.mode = PositionMode::Fixed;
                            p.position.fixed = Some(Point { x: 640, y: 360 });
                        }
                        2 => lock_write(&a.shared.profile).position.mode = PositionMode::Area,
                        3 => lock_write(&a.shared.profile).position.mode = PositionMode::Points,
                        4 => {
                            let mut p = lock_write(&a.shared.profile);
                            p.position.mode = PositionMode::Points;
                            p.position.points = vec![
                                Point { x: 100, y: 200 },
                                Point { x: 640, y: 360 },
                                Point { x: 1200, y: 90 },
                            ];
                        }
                        5 => {
                            lock_write(&a.shared.profile).click.target =
                                PressTarget::Key { key: 0x41 };
                        }
                        6 => a.tab = Tab::Advanced,
                        7 => a.tab = Tab::Settings,
                        8 => {
                            a.tab = Tab::Settings;
                            *lock_write(&a.shared.hotkey_conflict) =
                                Some("Emergency stop key is taken by another app".to_string());
                            a.shared.set_startup_warning(
                                "Start with Windows could not be read.".to_string(),
                            );
                        }
                        9 => {
                            a.tab = Tab::Advanced;
                            lock_write(&a.shared.profile).random.jitter_percent = 7.0;
                        }
                        _ => {}
                    }
                },
                1,
            );
            drawn[k * 2] = app.panel_spans[0].1 - app.panel_spans[0].0;
            drawn[k * 2 + 1] = app.panel_spans[1].1 - app.panel_spans[1].0;
        }
        eprintln!(
            "  gaps L {:.2} R {:.2} (drawn0 {:.1}/{:.1})",
            (drawn[2] - drawn[0]) / 10.0,
            (drawn[3] - drawn[1]) / 10.0,
            drawn[0],
            drawn[1]
        );
    }
}

/// The fixed frame only changes when the monitor work area
/// forces a clamp. Returning to a normal display must restore
/// the exact fitting layout: no permanent scrollbar, no stale
/// scroll offset (the 0.3.0 resize bug class).
#[test]
fn fixed_frame_clamp_then_restore_removes_scrollbar() {
    let save = std::env::var_os("KLICK_PROOF").is_some();
    for (tab_name, tab) in [
        ("clicker", Tab::Clicker),
        ("advanced", Tab::Advanced),
        ("settings", Tab::Settings),
    ] {
        let seq = vec![
            (960.0, 660.0, false, 10),
            (700.0, 500.0, true, 10),
            (820.0, 540.0, false, 10),
            (960.0, 660.0, false, 12),
            (440.0, 480.0, true, 10),
            (960.0, 660.0, false, 12),
        ];
        let steps = resize_seq(&format!("fixed_{tab_name}"), |a| a.tab = tab, &seq, save);
        for (i, step) in steps.iter().enumerate() {
            eprintln!(
                "{tab_name} {:.0}x{:.0}: content {:.1} viewport {:.1} offset {:.1} pad {:?}..{:?}",
                step.w,
                step.h,
                step.content_h,
                step.viewport_h,
                step.offset,
                step.pad_top,
                step.pad_bottom
            );
            if step.w == 960.0 && step.h == 660.0 {
                assert!(
                    step.content_h <= step.viewport_h + 1.0,
                    "{tab_name} step {i}: content {:.1} > viewport {:.1} (stuck scrollbar)",
                    step.content_h,
                    step.viewport_h
                );
                assert!(
                    step.offset.abs() <= 0.5,
                    "{tab_name} step {i}: stale scroll offset {:.1}",
                    step.offset
                );
            }
        }
    }
}

/// More fixed-frame transitions and states: light theme, route
/// overflow at the exact fixed size, and running.
#[test]
fn fixed_frame_transitions_all_states() {
    let save = std::env::var_os("KLICK_PROOF").is_some();
    let check_default = |label: &str, steps: &[SeqStep]| {
        for (i, step) in steps.iter().enumerate() {
            eprintln!(
                "{label} {:.0}x{:.0}: content {:.1} viewport {:.1} offset {:.1}",
                step.w, step.h, step.content_h, step.viewport_h, step.offset
            );
            if step.w == 960.0 && step.h == 660.0 {
                assert!(
                    step.content_h <= step.viewport_h + 1.0,
                    "{label} step {i}: content {:.1} > viewport {:.1}",
                    step.content_h,
                    step.viewport_h
                );
                assert!(
                    step.offset.abs() <= 0.5,
                    "{label} step {i}: stale offset {:.1}",
                    step.offset
                );
            }
        }
    };

    // Light theme: width clamp -> height clamp -> exact frame.
    let seq = vec![
        (700.0, 660.0, true, 10),
        (960.0, 540.0, false, 10),
        (960.0, 660.0, false, 12),
    ];
    let steps = resize_seq(
        "fixed_light_clamps",
        |a| lock_write(&a.shared.config).app.dark_theme = false,
        &seq,
        save,
    );
    check_default("light-clamps", &steps);

    // Many route points overflow the Where details viewport,
    // which scrolls internally: the whole tab still fits the
    // fixed frame at 960x660 (limits stay visible). In the
    // stacked clamp the stack genuinely overflows and the
    // offset stays in range.
    let seq = vec![(960.0, 660.0, true, 12), (700.0, 500.0, true, 10)];
    let steps = resize_seq(
        "fixed_route_overflow",
        |a| {
            let mut p = lock_write(&a.shared.profile);
            p.position.mode = PositionMode::Points;
            p.position.points = (0..24)
                .map(|i| Point {
                    x: 100 + i * 40,
                    y: 200 + i * 20,
                })
                .collect();
        },
        &seq,
        save,
    );
    for step in &steps {
        let max_offset = (step.content_h - step.viewport_h).max(0.0);
        if step.w == 960.0 {
            assert!(
                step.content_h <= step.viewport_h + 1.0,
                "route-24 whole tab must fit: content {:.1} viewport {:.1}",
                step.content_h,
                step.viewport_h
            );
            assert!(step.offset.abs() <= 0.5, "route-24 stale offset");
        }
        assert!(
            step.offset >= -0.5 && step.offset <= max_offset + 0.5,
            "route offset {:.1} outside 0..={max_offset:.1}",
            step.offset
        );
    }

    // Running state through clamp -> exact frame.
    let seq = vec![
        (960.0, 660.0, false, 10),
        (700.0, 500.0, true, 10),
        (960.0, 660.0, false, 12),
    ];
    let steps = resize_seq(
        "fixed_running",
        |a| {
            a.shared.start();
        },
        &seq,
        save,
    );
    check_default("running", &steps);
}

/// Starting a run must not move the test pad.
#[test]
fn test_pad_does_not_move_when_a_run_starts() {
    for limit in [false, true] {
        let ctx = egui::Context::default();
        let shared = Arc::new(SharedState::new(ConfigFile::default()));
        let mut app = App::with_ctx(&ctx, shared);
        {
            let mut p = lock_write(&app.shared.profile);
            p.click.mode = ClickMode::Hold;
            p.click.trigger = PressTarget::Mouse(ClickButton::X2);
            p.repeat.limit_clicks = limit;
        }
        let idle = pad_top(&mut app, &ctx, 0.0);
        app.shared.start_hold();
        // A warning that appears mid-run must not move the pad either.
        app.shared.admin_blocked.store(true, Ordering::SeqCst);
        app.shared.send_failures.store(3, Ordering::SeqCst);
        let measuring = pad_top(&mut app, &ctx, 10.0);
        {
            let mut s = lock_mutex(&app.shared.stats);
            let t0 = Instant::now();
            for i in 0..30 {
                s.record_cycle(t0 + Duration::from_millis(100 * i), 1, i > 0);
                s.record_click();
            }
        }
        let running = pad_top(&mut app, &ctx, 20.0);
        app.shared.stop(Some("Hold released"));
        let after = pad_top(&mut app, &ctx, 30.0);
        assert_eq!(idle, measuring, "limit={limit}");
        assert_eq!(idle, running, "limit={limit}");
        assert_eq!(idle, after, "limit={limit}");
    }
}

/// Switching Where mode (Cursor/Spot/Area/Route/key target)
/// must not move the Click section or Stop-after, and no mode
/// may make the whole tab scroll at the fixed frame: the
/// Where details viewport is fixed-height and scrolls inside.
#[test]
fn where_modes_keep_click_and_limits_pinned() {
    type ModeSetup = (&'static str, fn(&mut App));
    let modes: [ModeSetup; 6] = [
        ("cursor", |_| {}),
        ("spot", |a| {
            let mut p = lock_write(&a.shared.profile);
            p.position.mode = PositionMode::Fixed;
            p.position.fixed = Some(Point { x: 640, y: 360 });
        }),
        ("area", |a| {
            lock_write(&a.shared.profile).position.mode = PositionMode::Area;
        }),
        ("route0", |a| {
            lock_write(&a.shared.profile).position.mode = PositionMode::Points;
        }),
        ("route3", |a| {
            let mut p = lock_write(&a.shared.profile);
            p.position.mode = PositionMode::Points;
            p.position.points = vec![
                Point { x: 100, y: 200 },
                Point { x: 640, y: 360 },
                Point { x: 1200, y: 90 },
            ];
        }),
        ("key", |a| {
            lock_write(&a.shared.profile).click.target = PressTarget::Key { key: 0x41 };
        }),
    ];
    let mut reference = None;
    for (label, setup) in modes {
        let app = settled(960.0, 660.0, setup, 4);
        let sect = app.section_rects;
        assert!(sect.iter().all(|r| r.is_some()), "{label}: sections drawn");
        let (content_h, viewport_h, offset) = app.last_scroll;
        assert!(
            content_h <= viewport_h + 1.0,
            "{label}: whole tab scrolls ({content_h:.1} > {viewport_h:.1})"
        );
        assert!(offset.abs() <= 0.5, "{label}: stale offset {offset:.1}");
        // Limits fully inside the panel inner bottom.
        let limits = sect[2].unwrap();
        let inner_bottom = app.panel_spans[1].0 + app.panel_spans[1].2;
        assert!(
            limits.bottom() <= inner_bottom + 0.5,
            "{label}: limits below fold ({:.1} > {inner_bottom:.1})",
            limits.bottom()
        );
        match reference {
            None => reference = Some(sect),
            Some(reference) => {
                for i in [0, 2] {
                    let (a, b) = (reference[i].unwrap(), sect[i].unwrap());
                    assert!(
                        (a.top() - b.top()).abs() <= 0.5 && (a.bottom() - b.bottom()).abs() <= 0.5,
                        "{label}: section {i} moved {a:?} -> {b:?}"
                    );
                }
            }
        }
    }
}

/// The admin/run warning overlay is visible without scrolling
/// and does not move the test pad.
#[test]
fn admin_warning_visible_without_pad_moving() {
    let idle = settled(960.0, 660.0, |_| {}, 4);
    let pad = idle.pad_rect.expect("pad drawn");
    assert!(idle.warning_rect.is_none());
    for (label, setup) in [("admin", 0), ("failures", 1)] {
        let app = settled(
            960.0,
            660.0,
            |a| match setup {
                0 => a.shared.admin_blocked.store(true, Ordering::SeqCst),
                _ => a.shared.send_failures.store(3, Ordering::SeqCst),
            },
            6,
        );
        let warning = app.warning_rect.expect("warning banner drawn");
        assert!(
            warning.top() < 200.0 && warning.bottom() < 660.0,
            "{label}: warning off-screen {warning:?}"
        );
        assert_eq!(app.pad_rect.expect("pad drawn"), pad, "{label}: pad moved");
        let (content_h, viewport_h, _) = app.last_scroll;
        assert!(
            content_h <= viewport_h + 1.0,
            "{label}: warning made the tab scroll"
        );
    }
}

/// Panel bottom dead space stays within ~4pt on every tab at
/// the fixed frame, and the Advanced dividers align.
#[test]
fn panel_bottom_dead_space_bounded() {
    for (label, tab) in [
        ("clicker", Tab::Clicker),
        ("advanced", Tab::Advanced),
        ("settings", Tab::Settings),
    ] {
        let app = settled(960.0, 660.0, |a| a.tab = tab, 4);
        for (side, (y0, y1, inner_h)) in app.panel_spans.iter().enumerate() {
            let dead = y0 + inner_h - y1;
            assert!(
                (-1.0..=4.0).contains(&dead),
                "{label} panel {side}: dead space {dead:.1}pt"
            );
        }
        if tab == Tab::Advanced {
            assert_eq!(app.divider_ys.len(), 2);
            assert!(
                (app.divider_ys[0] - app.divider_ys[1]).abs() <= 1.0,
                "advanced dividers misaligned: {:?}",
                app.divider_ys
            );
        }
    }
}

/// Route Move up / Remove hit rects stay inside the content
/// edges and never overlap.
#[test]
fn route_button_rects_inside_and_non_overlapping() {
    let app = settled(
        960.0,
        660.0,
        |a| {
            let mut p = lock_write(&a.shared.profile);
            p.position.mode = PositionMode::Points;
            p.position.points = vec![
                Point { x: 100, y: 200 },
                Point { x: 640, y: 360 },
                Point { x: 1200, y: 90 },
            ];
        },
        6,
    );
    let where_rect = app.section_rects[1].expect("where section");
    assert_eq!(app.route_button_rects.len(), 3);
    for (i, (move_up, remove)) in app.route_button_rects.iter().enumerate() {
        assert!(
            remove.right() <= where_rect.right() + 0.5,
            "row {i}: Remove past content edge {remove:?} vs {where_rect:?}"
        );
        assert!(
            remove.left() >= where_rect.left() - 0.5,
            "row {i}: Remove past left edge"
        );
        if let Some(move_up) = move_up {
            assert!(
                move_up.right() <= remove.left() + 0.5,
                "row {i}: Move up overlaps Remove {move_up:?} {remove:?}"
            );
            assert!(move_up.left() >= where_rect.left() - 0.5);
        }
    }
}

/// Proof renders for the 0.3.0 UI-fix round (KLICK_PROOF=1):
/// every width/state the audit flagged, at real window sizes.
fn proof_shots() {
    let route3 = |a: &mut App| {
        let mut p = lock_write(&a.shared.profile);
        p.position.mode = PositionMode::Points;
        p.position.points = vec![
            Point { x: 100, y: 200 },
            Point { x: 640, y: 360 },
            Point { x: 1200, y: 90 },
        ];
    };
    shot("proof_clicker_960x660", 960.0, 660.0, |_| {});
    shot("proof_advanced_960x660", 960.0, 660.0, |a| {
        a.tab = Tab::Advanced
    });
    shot("proof_settings_960x660", 960.0, 660.0, |a| {
        a.tab = Tab::Settings
    });
    shot("proof_clicker_light_960x660", 960.0, 660.0, |a| {
        lock_write(&a.shared.config).app.dark_theme = false;
    });
    shot("proof_advanced_light_960x660", 960.0, 660.0, |a| {
        a.tab = Tab::Advanced;
        lock_write(&a.shared.config).app.dark_theme = false;
    });
    for w in [791.0, 792.0, 880.0, 912.0, 960.0] {
        shot(&format!("proof_clicker_{w:.0}x660"), w, 660.0, |_| {});
        shot(&format!("proof_route3_{w:.0}x660"), w, 660.0, route3);
    }
    // Work-area clamps: the only smaller fixed sizes possible.
    for (name, w, h) in [
        ("820x540", 820.0, 540.0),
        ("700x500", 700.0, 500.0),
        ("960x540", 960.0, 540.0),
        ("700x660", 700.0, 660.0),
    ] {
        shot(&format!("proof_clicker_{name}"), w, h, |_| {});
        shot(&format!("proof_advanced_{name}"), w, h, |a| {
            a.tab = Tab::Advanced
        });
        shot(&format!("proof_settings_{name}"), w, h, |a| {
            a.tab = Tab::Settings
        });
    }
    shot("proof_clicker_light_700x500", 700.0, 500.0, |a| {
        lock_write(&a.shared.config).app.dark_theme = false;
    });
    shot("proof_route3_700x500", 700.0, 500.0, route3);
    // Sparkline states: few samples and a full history must both
    // fill the chart width.
    shot("proof_spark_few_960x660", 960.0, 660.0, |a| {
        a.cps_hist = [9.2, 10.1, 10.0, 9.8].into_iter().collect();
    });
    shot("proof_spark_full_960x660", 960.0, 660.0, |a| {
        a.cps_hist = (0..64)
            .map(|i| 10.0 + (i as f32 * 0.35).sin() * 0.8)
            .collect();
    });
    if std::env::var_os("KLICK_MATRIX").is_some() {
        // Only reachable sizes: exact fixed frame and clamps.
        for w in [380.0, 440.0, 700.0, 820.0, 960.0] {
            for h in [480.0, 540.0, 660.0] {
                shot(&format!("matrix_clicker_{w:.0}x{h:.0}"), w, h, |_| {});
                shot(&format!("matrix_advanced_{w:.0}x{h:.0}"), w, h, |a| {
                    a.tab = Tab::Advanced
                });
                shot(&format!("matrix_settings_{w:.0}x{h:.0}"), w, h, |a| {
                    a.tab = Tab::Settings
                });
            }
        }
    }
    shot("proof_clicker_440x660", 440.0, 660.0, |_| {});
    shot("proof_clicker_380x480", 380.0, 480.0, |_| {});
    shot("proof_advanced_380x480", 380.0, 480.0, |a| {
        a.tab = Tab::Advanced
    });
    shot("proof_settings_380x480", 380.0, 480.0, |a| {
        a.tab = Tab::Settings
    });
    shot("proof_advanced_440x660", 440.0, 660.0, |a| {
        a.tab = Tab::Advanced
    });
    shot("proof_settings_armed_380x480", 380.0, 480.0, |a| {
        a.tab = Tab::Settings;
        a.reset_armed = Some(Instant::now());
    });
    shot("proof_settings_armed_792x660", 792.0, 660.0, |a| {
        a.tab = Tab::Settings;
        a.reset_armed = Some(Instant::now());
    });
    shot("proof_route3_380x480", 380.0, 480.0, route3);
    shot("proof_route3_960x660", 960.0, 660.0, route3);
    shot("proof_area_380x480", 380.0, 480.0, |a| {
        lock_write(&a.shared.profile).position.mode = PositionMode::Area;
    });
    shot("proof_area_792x660", 792.0, 660.0, |a| {
        lock_write(&a.shared.profile).position.mode = PositionMode::Area;
    });
    shot("proof_spot_380x480", 380.0, 480.0, |a| {
        let mut p = lock_write(&a.shared.profile);
        p.position.mode = PositionMode::Fixed;
        p.position.fixed = Some(Point { x: 640, y: 360 });
    });
    shot("proof_limits_380x480", 380.0, 480.0, |a| {
        let mut p = lock_write(&a.shared.profile);
        p.repeat.limit_clicks = true;
        p.repeat.limit_time = true;
        p.repeat.count = 10_000_000;
    });
    shot("proof_running_960x660", 960.0, 660.0, |a| {
        a.shared.start();
        a.cps_hist = (0..18)
            .map(|i| 9.2 + ((i * 37 % 11) as f32) * 0.16)
            .collect();
        let mut st = lock_mutex(&a.shared.stats);
        let t0 = Instant::now();
        for i in 0..30 {
            st.record_cycle(t0 + Duration::from_millis(100 * i), 1, i > 0);
            st.record_click();
        }
    });
    shot("proof_running_light_960x660", 960.0, 660.0, |a| {
        lock_write(&a.shared.config).app.dark_theme = false;
        a.shared.start();
    });
    shot("proof_conflict_saveerr_440x660", 440.0, 660.0, |a| {
        *lock_write(&a.shared.hotkey_conflict) =
            Some("Emergency stop key is taken by another app".to_string());
        a.save_error = Some("Settings could not be saved. Retrying.".to_string());
    });
    shot("proof_conflict_saveerr_380x480", 380.0, 480.0, |a| {
        *lock_write(&a.shared.hotkey_conflict) =
            Some("Emergency stop key is taken by another app".to_string());
        a.save_error = Some("Settings could not be saved. Retrying.".to_string());
    });
    shot("proof_interval_double_960x660", 960.0, 660.0, |a| {
        lock_write(&a.shared.config).app.speed_as_interval = true;
        let mut p = lock_write(&a.shared.profile);
        p.click.click_type = ClickType::Double;
        p.repeat.limit_clicks = true;
        p.repeat.limit_time = true;
    });
    shot("proof_interval_double_380x480", 380.0, 480.0, |a| {
        lock_write(&a.shared.config).app.speed_as_interval = true;
        lock_write(&a.shared.profile).click.click_type = ClickType::Double;
    });
    shot("proof_extreme_380x480", 380.0, 480.0, |a| {
        lock_mutex(&a.shared.stats).last_run = Some(crate::stats::RunSummary {
            clicks: 10_000_000,
            seconds: 3725.0,
            avg_cps: 1000.0,
            mean_interval_ms: 1.0,
            spread_ms: 0.1,
            timing_n: 999,
            target_interval_ms: 1.0,
            jitter_on: false,
        });
    });
    shot("proof_toast_960x660", 960.0, 660.0, |a| {
        a.toast = Some(("Trigger set to Mouse 5.".to_string(), Instant::now()));
    });
    shot("proof_startup_warning_960x660", 960.0, 660.0, |a| {
        a.tab = Tab::Settings;
        a.shared
            .set_startup_warning("Start with Windows could not be read.".to_string());
    });
    // Batch B states: Where modes, warning overlay, banners.
    shot("proof_spot_960x660", 960.0, 660.0, |a| {
        let mut p = lock_write(&a.shared.profile);
        p.position.mode = PositionMode::Fixed;
        p.position.fixed = Some(Point { x: 640, y: 360 });
    });
    shot("proof_spot_none_960x660", 960.0, 660.0, |a| {
        lock_write(&a.shared.profile).position.mode = PositionMode::Fixed;
    });
    shot("proof_area_960x660", 960.0, 660.0, |a| {
        lock_write(&a.shared.profile).position.mode = PositionMode::Area;
    });
    shot("proof_route0_960x660", 960.0, 660.0, |a| {
        lock_write(&a.shared.profile).position.mode = PositionMode::Points;
    });
    shot("proof_route24_960x660", 960.0, 660.0, |a| {
        let mut p = lock_write(&a.shared.profile);
        p.position.mode = PositionMode::Points;
        p.position.points = (0..24)
            .map(|i| Point {
                x: 100 + i * 40,
                y: 200 + i * 20,
            })
            .collect();
    });
    shot("proof_key_target_960x660", 960.0, 660.0, |a| {
        lock_write(&a.shared.profile).click.target = PressTarget::Key { key: 0x41 };
    });
    shot("proof_admin_warning_960x660", 960.0, 660.0, |a| {
        a.shared.admin_blocked.store(true, Ordering::SeqCst);
    });
    shot("proof_admin_warning_light_960x660", 960.0, 660.0, |a| {
        lock_write(&a.shared.config).app.dark_theme = false;
        a.shared.admin_blocked.store(true, Ordering::SeqCst);
    });
    shot("proof_run_warning_960x660", 960.0, 660.0, |a| {
        a.shared.send_failures.store(3, Ordering::SeqCst);
    });
    shot("proof_capture_trigger_960x660", 960.0, 660.0, |a| {
        a.capture = Some((Instant::now(), true));
    });
    shot("proof_capture_key_960x660", 960.0, 660.0, |a| {
        a.capture = Some((Instant::now(), false));
    });
    shot("proof_countdown_960x660", 960.0, 660.0, |a| {
        a.pick = Some((Pick::Fixed, Instant::now() + Duration::from_secs(3)));
    });
    shot("proof_footer_warnings_960x660", 960.0, 660.0, |a| {
        a.shared
            .set_startup_warning("The tray icon could not be created.".to_string());
        *lock_write(&a.shared.hotkey_conflict) =
            Some("Emergency stop key is taken by another app".to_string());
        a.save_error = Some("Settings could not be saved.".to_string());
    });
    shot("proof_footer_warnings_380x480", 380.0, 480.0, |a| {
        a.shared
            .set_startup_warning("The tray icon could not be created.".to_string());
        *lock_write(&a.shared.hotkey_conflict) =
            Some("Emergency stop key is taken by another app".to_string());
        a.save_error = Some("Settings could not be saved.".to_string());
    });
    shot("proof_toast_long_380x480", 380.0, 480.0, |a| {
        a.toast = Some((
            "F12 can't be the click target — Ctrl + Shift + F12 is the emergency stop. Press another key."
                .to_string(),
            Instant::now(),
        ));
    });
    shot("proof_settings_light_960x660", 960.0, 660.0, |a| {
        a.tab = Tab::Settings;
        lock_write(&a.shared.config).app.dark_theme = false;
    });
    shot("proof_clicker_320x480", 320.0, 480.0, |_| {});
    shot("proof_settings_320x480", 320.0, 480.0, |a| {
        a.tab = Tab::Settings;
    });
    shot("proof_advanced_320x480", 320.0, 480.0, |a| {
        a.tab = Tab::Advanced;
    });
    shot_tabs("proof_focus_tab1_960x660", 960.0, 660.0, |_| {}, 1);
    shot_tabs("proof_focus_tab8_960x660", 960.0, 660.0, |_| {}, 8);
}

#[test]
#[ignore]
fn snapshots() {
    if std::env::var_os("KLICK_PROOF").is_some() {
        proof_shots();
        return;
    }
    if std::env::var_os("KLICK_PREVIEW_ONLY").is_some() {
        shot("clicker_preview", DEFAULT_W, DEFAULT_H, |_| {});
        shot("advanced_preview", DEFAULT_W, DEFAULT_H, |app| {
            app.tab = Tab::Advanced
        });
        shot("settings_preview", DEFAULT_W, DEFAULT_H, |app| {
            app.tab = Tab::Settings
        });
        shot("clicker_light_preview", DEFAULT_W, DEFAULT_H, |a| {
            lock_write(&a.shared.config).app.dark_theme = false;
        });
        shot("clicker_running_preview", DEFAULT_W, DEFAULT_H, |a| {
            a.shared.start();
            a.cps_hist = (0..56)
                .map(|i| 9.2 + ((i * 37 % 11) as f32) * 0.16)
                .collect();
            a.pad_total = 1284;
            for _ in 0..10 {
                a.pad_clicks.push_back(Instant::now());
            }
            let mut s = lock_mutex(&a.shared.stats);
            let t0 = Instant::now();
            for i in 0..30 {
                s.record_cycle(t0 + Duration::from_millis(100 * i), 1, i > 0);
                s.record_click();
            }
        });
        shot("clicker_narrow", 440.0, 660.0, |_| {});
        shot("clicker_min", 380.0, 660.0, |_| {});
        return;
    }
    let (w, h) = (DEFAULT_W, DEFAULT_H);
    shot("clicker_dark", w, h, |_| {});
    shot("clicker_preview", DEFAULT_W, DEFAULT_H, |_| {});
    shot("clicker_light", w, h, |a| {
        lock_write(&a.shared.config).app.dark_theme = false;
    });
    shot("clicker_interval_route", w, h, |a| {
        lock_write(&a.shared.config).app.speed_as_interval = true;
        let mut p = lock_write(&a.shared.profile);
        p.position.mode = PositionMode::Points;
        p.position.points = vec![
            Point { x: 100, y: 200 },
            Point { x: 640, y: 360 },
            Point { x: 1200, y: 90 },
        ];
        p.click.click_type = ClickType::Double;
        p.repeat.limit_clicks = true;
    });
    shot("clicker_hold_left", w, h, |a| {
        let mut p = lock_write(&a.shared.profile);
        p.click.mode = ClickMode::Hold;
        p.click.trigger = PressTarget::Mouse(ClickButton::Left);
    });
    shot("clicker_running", w, h, |a| {
        a.shared.start();
        a.shared.admin_blocked.store(true, Ordering::SeqCst);
        let mut s = lock_mutex(&a.shared.stats);
        let t0 = Instant::now();
        for i in 0..30 {
            s.record_cycle(t0 + Duration::from_millis(100 * i), 1, i > 0);
            s.record_click();
        }
    });
    shot("advanced", w, h, |a| a.tab = Tab::Advanced);
    shot("settings", w, h, |a| a.tab = Tab::Settings);
    shot("capture", w, h, |a| {
        a.capture = Some((Instant::now(), true))
    });
    shot("narrow", 380.0, 660.0, |_| {});
}
