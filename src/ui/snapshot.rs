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

fn pad_top(app: &mut App, ctx: &egui::Context, t0: f64) -> f32 {
    // Enough frames for the flex distribution to converge, as it
    // does in the real app (each correction requests a repaint).
    for frame in 0..10 {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(DEFAULT_W, 1500.0),
            )),
            time: Some(t0 + frame as f64 * 0.1),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.draw(ui));
        out.textures_delta.clear();
    }
    app.pad_rect.expect("test pad drawn").top()
}

/// One resize step's settled scroll geometry.
struct SeqStep {
    w: f32,
    h: f32,
    content_h: f32,
    viewport_h: f32,
    offset: f32,
    pad_top: Option<f32>,
    pad_bottom: Option<f32>,
}

/// Drive ONE app instance through a window-size sequence (the
/// user's small -> big drag), settling several frames per size,
/// optionally wheel-scrolling at a step. Returns each step's
/// settled scroll geometry; with `save`, also writes a PPM of
/// the last frame of every step.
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

/// The 0.3.0 resize bug: stretch small, then big, and the
/// scrollbar stayed forever — content height fed on the
/// available height, so no window was ever big enough. After
/// any resize sequence a fitting tab must fit exactly: content
/// no taller than the viewport, offset back at zero.
#[test]
fn resize_small_then_huge_removes_scrollbar() {
    let save = std::env::var_os("KLICK_PROOF").is_some();
    for (tab_name, tab) in [
        ("clicker", Tab::Clicker),
        ("advanced", Tab::Advanced),
        ("settings", Tab::Settings),
    ] {
        // Drag sequences, one frame per intermediate size, the
        // way a real window drag feeds the layout.
        let mut seq: Vec<(f32, f32, bool, usize)> =
            vec![(960.0, 660.0, false, 10), (440.0, 480.0, true, 10)];
        let drag =
            |seq: &mut Vec<(f32, f32, bool, usize)>, from: (f32, f32), to: (f32, f32), n: usize| {
                for k in 1..=n {
                    let t = k as f32 / n as f32;
                    seq.push((
                        from.0 + (to.0 - from.0) * t,
                        from.1 + (to.1 - from.1) * t,
                        false,
                        1,
                    ));
                }
                seq.push((to.0, to.1, false, 12));
            };
        drag(&mut seq, (440.0, 480.0), (960.0, 1000.0), 28);
        drag(&mut seq, (960.0, 1000.0), (1600.0, 1200.0), 20);
        drag(&mut seq, (1600.0, 1200.0), (960.0, 660.0), 24);
        seq.push((380.0, 480.0, true, 10));
        drag(&mut seq, (380.0, 480.0), (1280.0, 900.0), 28);
        let steps = resize_seq(&format!("resize_{tab_name}"), |a| a.tab = tab, &seq, save);
        for s in &steps {
            eprintln!(
                "{tab_name} {:.0}x{:.0}: content {:.1} viewport {:.1} offset {:.1} pad {:?}..{:?}",
                s.w, s.h, s.content_h, s.viewport_h, s.offset, s.pad_top, s.pad_bottom
            );
        }
        // Every big/default step must fit with no offset: the
        // bar is gone and the top of the tab is back.
        for (i, s) in steps.iter().enumerate() {
            // Settled steps at fitting sizes (the drag frames
            // between them may transiently overflow).
            if seq[i].3 >= 10 && s.h >= 660.0 {
                assert!(
                    s.content_h <= s.viewport_h + 1.0,
                    "{tab_name} step {i} {:.0}x{:.0}: content {:.1} > viewport {:.1} (stuck scrollbar)",
                    s.w,
                    s.h,
                    s.content_h,
                    s.viewport_h
                );
                assert!(
                    s.offset.abs() <= 0.5,
                    "{tab_name} step {i}: stale scroll offset {:.1}",
                    s.offset
                );
            }
        }
    }
}

/// More resize directions and states: tall -> wide,
/// maximize -> restore, light theme, route points (genuine
/// overflow at default, must fit when huge), running.
#[test]
fn resize_sequences_all_directions() {
    let save = std::env::var_os("KLICK_PROOF").is_some();
    let drag =
        |seq: &mut Vec<(f32, f32, bool, usize)>, from: (f32, f32), to: (f32, f32), n: usize| {
            for k in 1..=n {
                let t = k as f32 / n as f32;
                seq.push((
                    from.0 + (to.0 - from.0) * t,
                    from.1 + (to.1 - from.1) * t,
                    false,
                    1,
                ));
            }
            seq.push((to.0, to.1, false, 12));
        };
    let check = |label: &str, steps: &[SeqStep], seq: &[(f32, f32, bool, usize)]| {
        for (i, s) in steps.iter().enumerate() {
            eprintln!(
                "{label} {:.0}x{:.0}: content {:.1} viewport {:.1} offset {:.1}",
                s.w, s.h, s.content_h, s.viewport_h, s.offset
            );
            // Two-column sizes must fit; a narrow stack taller
            // than the window scrolls genuinely.
            if seq[i].3 >= 10 && s.w >= 900.0 && s.h >= 660.0 {
                assert!(
                    s.content_h <= s.viewport_h + 1.0,
                    "{label} step {i} {:.0}x{:.0}: content {:.1} > viewport {:.1}",
                    s.w,
                    s.h,
                    s.content_h,
                    s.viewport_h
                );
                assert!(
                    s.offset.abs() <= 0.5,
                    "{label} step {i}: stale offset {:.1}",
                    s.offset
                );
            }
        }
    };

    // Tall narrow -> wide short -> default, light theme.
    let mut seq = vec![(700.0, 1200.0, false, 10)];
    drag(&mut seq, (700.0, 1200.0), (1600.0, 700.0), 24);
    drag(&mut seq, (1600.0, 700.0), (960.0, 660.0), 16);
    let steps = resize_seq(
        "resize_light_tallwide",
        |a| lock_write(&a.shared.config).app.dark_theme = false,
        &seq,
        save,
    );
    check("light-tall-wide", &steps, &seq);

    // Maximize -> restore, Advanced.
    let mut seq = vec![(960.0, 660.0, false, 10)];
    drag(&mut seq, (960.0, 660.0), (1920.0, 1080.0), 20);
    drag(&mut seq, (1920.0, 1080.0), (960.0, 660.0), 20);
    let steps = resize_seq("resize_max_restore", |a| a.tab = Tab::Advanced, &seq, save);
    check("max-restore", &steps, &seq);

    // Route points: small + scroll -> huge must fit, offset 0.
    let mut seq = vec![(440.0, 480.0, true, 10)];
    drag(&mut seq, (440.0, 480.0), (1600.0, 1200.0), 28);
    let steps = resize_seq(
        "resize_route",
        |a| {
            let mut p = lock_write(&a.shared.profile);
            p.position.mode = PositionMode::Points;
            p.position.points = vec![
                Point { x: 100, y: 200 },
                Point { x: 640, y: 360 },
                Point { x: 1200, y: 90 },
            ];
        },
        &seq,
        save,
    );
    let last = steps.last().unwrap();
    assert!(
        last.content_h <= last.viewport_h + 1.0 && last.offset.abs() <= 0.5,
        "route huge: content {:.1} viewport {:.1} offset {:.1}",
        last.content_h,
        last.viewport_h,
        last.offset
    );

    // Running state through small -> huge -> default.
    let mut seq = vec![(960.0, 660.0, false, 10), (440.0, 480.0, true, 10)];
    drag(&mut seq, (440.0, 480.0), (1400.0, 1100.0), 24);
    drag(&mut seq, (1400.0, 1100.0), (960.0, 660.0), 20);
    let steps = resize_seq(
        "resize_running",
        |a| {
            a.shared.start();
        },
        &seq,
        save,
    );
    check("running", &steps, &seq);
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
    // Tall / wide: no phantom scrollbar, no dead air at the
    // panel bottoms (the user's maximized-window screenshot).
    for (name, w, h) in [
        ("960x900", 960.0, 900.0),
        ("1280x800", 1280.0, 800.0),
        ("960x1200", 960.0, 1200.0),
    ] {
        shot(&format!("proof_clicker_{name}"), w, h, |_| {});
        shot(&format!("proof_advanced_{name}"), w, h, |a| {
            a.tab = Tab::Advanced
        });
        shot(&format!("proof_settings_{name}"), w, h, |a| {
            a.tab = Tab::Settings
        });
    }
    shot("proof_clicker_light_960x900", 960.0, 900.0, |a| {
        lock_write(&a.shared.config).app.dark_theme = false;
    });
    shot("proof_route3_960x900", 960.0, 900.0, route3);
    shot("proof_clicker_700x1100", 700.0, 1100.0, |_| {});
    shot("proof_advanced_700x1100", 700.0, 1100.0, |a| {
        a.tab = Tab::Advanced
    });
    shot("proof_settings_700x1100", 700.0, 1100.0, |a| {
        a.tab = Tab::Settings
    });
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
        for w in [380.0, 440.0, 700.0, 880.0, 960.0, 1280.0] {
            for h in [480.0, 660.0, 900.0, 1200.0] {
                shot(&format!("matrix_clicker_{w:.0}x{h:.0}"), w, h, |_| {});
                shot(&format!("matrix_advanced_{w:.0}x{h:.0}"), w, h, |a| {
                    a.tab = Tab::Advanced
                });
                shot(&format!("matrix_settings_{w:.0}x{h:.0}"), w, h, |a| {
                    a.tab = Tab::Settings
                });
            }
        }
        for (w, h) in [(960.0, 900.0), (440.0, 900.0), (1280.0, 1200.0)] {
            shot(&format!("matrix_clicker_light_{w:.0}x{h:.0}"), w, h, |a| {
                lock_write(&a.shared.config).app.dark_theme = false;
            });
            shot(&format!("matrix_advanced_light_{w:.0}x{h:.0}"), w, h, |a| {
                a.tab = Tab::Advanced;
                lock_write(&a.shared.config).app.dark_theme = false;
            });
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
    // Tall variants: rows that sit below the fold at 380x480.
    shot("proof_route3_380x1800_tall", 380.0, 1800.0, route3);
    shot("proof_area_380x1800_tall", 380.0, 1800.0, |a| {
        lock_write(&a.shared.profile).position.mode = PositionMode::Area;
    });
    shot("proof_spot_380x1800_tall", 380.0, 1800.0, |a| {
        let mut p = lock_write(&a.shared.profile);
        p.position.mode = PositionMode::Fixed;
        p.position.fixed = Some(Point { x: 640, y: 360 });
    });
    shot("proof_limits_380x1800_tall", 380.0, 1800.0, |a| {
        let mut p = lock_write(&a.shared.profile);
        p.repeat.limit_clicks = true;
        p.repeat.limit_time = true;
        p.repeat.count = 10_000_000;
    });
    shot("proof_advanced_380x1400_tall", 380.0, 1400.0, |a| {
        a.tab = Tab::Advanced
    });
    shot("proof_settings_armed_380x1600_tall", 380.0, 1600.0, |a| {
        a.tab = Tab::Settings;
        a.reset_armed = Some(Instant::now());
    });
    shot("proof_extreme_380x900_tall", 380.0, 900.0, |a| {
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
        shot("clicker_narrow", 440.0, 720.0, |_| {});
        shot("clicker_min", 380.0, 700.0, |_| {});
        return;
    }
    let (w, h) = (DEFAULT_W, 1500.0);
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
    shot("advanced", w, 900.0, |a| a.tab = Tab::Advanced);
    shot("settings", w, 1300.0, |a| a.tab = Tab::Settings);
    shot("capture", w, 400.0, |a| {
        a.capture = Some((Instant::now(), true))
    });
    shot("narrow", 380.0, 700.0, |_| {});
}
