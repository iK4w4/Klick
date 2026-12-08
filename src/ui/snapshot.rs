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
    let ctx = egui::Context::default();
    let shared = Arc::new(SharedState::new(ConfigFile::default()));
    let mut app = App::with_ctx(&ctx, shared);
    setup(&mut app);
    let dark = lock_read(&app.shared.config).app.dark_theme;
    theme::apply(&ctx, dark);
    app.last_theme_dark = dark;
    let mut texes: HashMap<TextureId, Tex> = HashMap::new();
    let mut last = None;
    for frame in 0..4 {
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

fn pad_top(app: &mut App, ctx: &egui::Context) -> f32 {
    for frame in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(DEFAULT_W, 1500.0),
            )),
            time: Some(frame as f64 * 0.1),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| app.draw(ui));
        out.textures_delta.clear();
    }
    app.pad_rect.expect("test pad drawn").top()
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
        let idle = pad_top(&mut app, &ctx);
        app.shared.start_hold();
        // A warning that appears mid-run must not move the pad either.
        app.shared.admin_blocked.store(true, Ordering::SeqCst);
        app.shared.send_failures.store(3, Ordering::SeqCst);
        let measuring = pad_top(&mut app, &ctx);
        {
            let mut s = lock_mutex(&app.shared.stats);
            let t0 = Instant::now();
            for i in 0..30 {
                s.record_cycle(t0 + Duration::from_millis(100 * i), 1, i > 0);
                s.record_click();
            }
        }
        let running = pad_top(&mut app, &ctx);
        app.shared.stop(Some("Hold released"));
        let after = pad_top(&mut app, &ctx);
        assert_eq!(idle, measuring, "limit={limit}");
        assert_eq!(idle, running, "limit={limit}");
        assert_eq!(idle, after, "limit={limit}");
    }
}

#[test]
#[ignore]
fn snapshots() {
    let (w, h) = (DEFAULT_W, 1500.0);
    shot("clicker_dark", w, h, |_| {});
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
