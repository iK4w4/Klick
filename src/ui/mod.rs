//! Klick — the whole window.
//!
//! Three tabs, one column of cards:
//! **Clicker** (start/stop, live accuracy, speed, what is pressed, where,
//! when to stop), **Advanced** (humanizer, pauses, press timing, pointer
//! extras) and **Settings** (appearance, tray, safety, system).
//!
//! The UI is a pure *view* of `SharedState`: every frame clones the live
//! profile / app settings, draws them into local copies, and writes back
//! only when something changed in that frame. The engine is never locked
//! from here while a run transition happens.

#[cfg(test)]
mod snapshot;
pub mod theme;
pub mod widgets;

use crate::config::{
    AppSettings, ClickButton, ClickMode, ClickType, JitterDist, Point, PointOrder, PositionMode,
    PressTarget, Profile, RandomSettings,
};
use crate::engine;
use crate::state::{close_decision, lock_mutex, lock_read, lock_write, CloseDecision, SharedState};
use crate::tray::{Tray, TrayCommand};
use egui::{Align, Id, Layout, Response, RichText, Ui};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Default inner size in logical points.
pub const DEFAULT_W: f32 = 440.0;
pub const DEFAULT_H: f32 = 720.0;

pub const VERSION: &str = "0.2.0";

/// Set by `main` when launched with `--tray` (Start with Windows).
pub static LAUNCH_TO_TRAY: AtomicBool = AtomicBool::new(false);

const PICK_DELAY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Clicker,
    Advanced,
    Settings,
}

impl Tab {
    const ALL: [(Tab, &'static str); 3] = [
        (Tab::Clicker, "Clicker"),
        (Tab::Advanced, "Advanced"),
        (Tab::Settings, "Settings"),
    ];
}

/// Which screen point a countdown pick is collecting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Point,
    Fixed,
    AreaFirst,
    /// The first corner is held here until the second lands, so a
    /// cancelled pick never leaves a half-edited area behind.
    AreaSecond(i32, i32),
}

impl Pick {
    fn lead(self) -> &'static str {
        match self {
            Pick::Point => "Hover the spot to add",
            Pick::Fixed => "Hover the spot to click",
            Pick::AreaFirst => "Hover one corner of the area",
            Pick::AreaSecond(..) => "Now hover the opposite corner",
        }
    }
}

/// Humanizer presets.
struct Preset {
    name: &'static str,
    dist: JitterDist,
    jitter: f64,
    pause_every: f64,
    pause_for: f64,
    ramp: f64,
    ramp_start: f64,
    burst: u32,
    burst_rest: f64,
}

const PRESETS: [Preset; 4] = [
    Preset {
        name: "Exact",
        dist: JitterDist::Off,
        jitter: 0.0,
        pause_every: 0.0,
        pause_for: 0.0,
        ramp: 0.0,
        ramp_start: 40.0,
        burst: 0,
        burst_rest: 0.0,
    },
    Preset {
        name: "Subtle",
        dist: JitterDist::Gaussian,
        jitter: 5.0,
        pause_every: 300.0,
        pause_for: 800.0,
        ramp: 0.0,
        ramp_start: 40.0,
        burst: 0,
        burst_rest: 0.0,
    },
    Preset {
        name: "Natural",
        dist: JitterDist::Gaussian,
        jitter: 12.0,
        pause_every: 90.0,
        pause_for: 1600.0,
        ramp: 1.5,
        ramp_start: 45.0,
        burst: 0,
        burst_rest: 0.0,
    },
    Preset {
        name: "Bursty",
        dist: JitterDist::Gaussian,
        jitter: 8.0,
        pause_every: 120.0,
        pause_for: 2200.0,
        ramp: 0.0,
        ramp_start: 40.0,
        burst: 60,
        burst_rest: 220.0,
    },
];

pub struct App {
    pub shared: Arc<SharedState>,
    /// The app mark as a texture (header + About), rendered once
    /// from the same generator as the window / tray icons.
    icon_tex: egui::TextureHandle,
    /// The credit links' brand glyphs (Telegram / GitHub),
    /// white-on-alpha textures rendered once like the app mark.
    telegram_tex: egui::TextureHandle,
    github_tex: egui::TextureHandle,
    tab: Tab,
    /// (started, feeds the trigger instead of the click target)
    capture: Option<(Instant, bool)>,
    capture_blocks_input: bool,
    /// Last key-table reading, for the hook-independent key capture.
    key_scan: [bool; 256],
    /// Where the test pad was drawn last frame (layout tests).
    pub(crate) pad_rect: Option<egui::Rect>,
    /// Countdown pick in progress.
    pick: Option<(Pick, Instant)>,
    /// One-line feedback (capture result, pick result, system change).
    toast: Option<(String, Instant)>,
    save_error: Option<String>,
    save_failures: u32,
    last_save: Instant,
    last_theme_dark: bool,
    last_always_on_top: bool,
    last_title_running: Option<bool>,
    tray: Option<Tray>,
    window_visible: bool,
    was_minimized: bool,
    saw_full_size: bool,
    last_window: (f32, f32),
    cps_hist: Vec<f32>,
    last_sample: Instant,
    was_running: bool,
    start_with_windows: bool,
    reset_armed: Option<Instant>,
    scroll_reset: bool,
    /// Click test pad: recent click times seen inside the pad.
    pad_clicks: std::collections::VecDeque<Instant>,
    pad_total: u64,
    /// Window size last written to the settings file.
    saved_window: (f32, f32),
    window_changed_at: Option<Instant>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shared: Arc<SharedState>) -> Self {
        Self::with_ctx(&cc.egui_ctx, shared)
    }

    /// Build the app on any egui context (the window's, or a headless
    /// one in the screenshot tests).
    pub fn with_ctx(ctx: &egui::Context, shared: Arc<SharedState>) -> Self {
        // One font for everything: the Inter SemiBold subset ships with
        // the exe (eframe's default fonts are off).
        let mut fonts = egui::FontDefinitions::empty();
        fonts.font_data.insert(
            "inter-semibold".to_owned(),
            std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
                "../../assets/Inter-SemiBold-Subset.ttf"
            ))),
        );
        for family in [
            egui::FontFamily::Proportional,
            egui::FontFamily::Monospace,
            egui::FontFamily::Name("bold".into()),
        ] {
            fonts.families.insert(family, vec!["inter-semibold".into()]);
        }
        ctx.set_fonts(fonts);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);

        let cfg = lock_read(&shared.config);
        let dark = cfg.app.dark_theme;
        let on_top = cfg.app.always_on_top;
        let start_minimized = cfg.app.start_minimized || LAUNCH_TO_TRAY.load(Ordering::SeqCst);
        // The size main created the window with (same per-axis
        // range check): last_window starts from it, so a session
        // that never shows the window (tray only) saves the
        // loaded size back instead of overwriting it with the
        // default.
        let loaded_window = (
            if (380.0..=2000.0).contains(&cfg.app.window_w) {
                cfg.app.window_w
            } else {
                DEFAULT_W
            },
            if (480.0..=1600.0).contains(&cfg.app.window_h) {
                cfg.app.window_h
            } else {
                DEFAULT_H
            },
        );
        drop(cfg);

        theme::apply(ctx, dark);
        if on_top {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::AlwaysOnTop,
            ));
        }
        {
            let wake_ctx = ctx.clone();
            crate::state::set_wake(move || wake_ctx.request_repaint());
        }

        let icon_px = crate::icon::rgba(256, false);
        let icon_img = if icon_px.len() == 256 * 256 * 4 {
            egui::ColorImage::from_rgba_unmultiplied([256, 256], &icon_px)
        } else {
            // The raster is procedural and length-exact by
            // construction; this branch only exists so a future
            // change there degrades to a blank icon instead of
            // panicking the app on startup.
            egui::ColorImage::new([256, 256], vec![egui::Color32::TRANSPARENT; 256 * 256])
        };
        let icon_tex = ctx.load_texture("klick-icon", icon_img, egui::TextureOptions::LINEAR);

        let brand_tex = |name: &str, brand: crate::icon::Brand| {
            // Rasterized at 256 px for a ~14 pt display slot and
            // mipmapped, so the GPU's shrink to screen size samples
            // the mip chain instead of crunching the base level.
            const BRAND_PX: u32 = 256;
            let px = crate::icon::brand_rgba(brand, BRAND_PX);
            let n = BRAND_PX as usize;
            let img = if px.len() == n * n * 4 {
                egui::ColorImage::from_rgba_unmultiplied([n, n], &px)
            } else {
                // Same degrade-don't-panic guard as the app mark.
                egui::ColorImage::new([n, n], vec![egui::Color32::TRANSPARENT; n * n])
            };
            ctx.load_texture(
                name,
                img,
                egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)),
            )
        };
        let telegram_tex = brand_tex("klick-telegram", crate::icon::Brand::Telegram);
        let github_tex = brand_tex("klick-github", crate::icon::Brand::GitHub);

        let tray = Tray::new(ctx);
        // Start-minimized without a tray would strand an invisible app.
        let window_visible = !start_minimized || tray.is_none();
        if start_minimized && tray.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        } else if !window_visible {
            // eframe shows the window after the first frame no matter
            // what `with_visible(false)` asked for (its anti-flash
            // first-frame show never checks the requested initial
            // state), so a hidden start has to be ordered again here.
            // A command queued at creation is applied right after
            // that show, inside the same event-loop turn.
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        Self {
            shared,
            icon_tex,
            telegram_tex,
            github_tex,
            tab: Tab::Clicker,
            capture: None,
            capture_blocks_input: false,
            key_scan: [false; 256],
            pad_rect: None,
            pick: None,
            toast: None,
            save_error: None,
            save_failures: 0,
            last_save: Instant::now(),
            last_theme_dark: dark,
            last_always_on_top: on_top,
            last_title_running: None,
            tray,
            window_visible,
            was_minimized: false,
            saw_full_size: false,
            last_window: loaded_window,
            cps_hist: Vec::new(),
            last_sample: Instant::now(),
            was_running: false,
            start_with_windows: crate::startup::is_start_with_windows(),
            reset_armed: None,
            scroll_reset: true,
            pad_clicks: std::collections::VecDeque::new(),
            pad_total: 0,
            saved_window: (0.0, 0.0),
            window_changed_at: None,
        }
    }

    fn say(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    // ------------------------------------------------------------------
    // Exit / save / tray
    // ------------------------------------------------------------------

    fn exit_app(&mut self, ctx: &egui::Context) {
        self.shared.request_exit();
        self.disarm_capture();
        engine::release_all_buttons(&self.shared);
        self.save_now();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn save_now(&mut self) {
        self.shared.sync_profile_to_config();
        {
            let mut cfg = lock_write(&self.shared.config);
            let (w, h) = self.last_window;
            cfg.app.window_w = w.clamp(380.0, 2000.0);
            cfg.app.window_h = h.clamp(480.0, 1600.0);
        }
        let cfg = lock_read(&self.shared.config).clone();
        if let Err(e) = crate::config::save_config(&cfg) {
            self.save_failures += 1;
            if self.save_failures == 1 {
                crate::diag::log(&format!("Klick: config save failed: {e}"));
            }
            self.save_error = Some(if self.save_failures < 5 {
                "Settings could not be saved. Retrying.".to_string()
            } else {
                "Settings could not be saved.".to_string()
            });
            if self.save_failures < 5 {
                self.shared.dirty.store(true, Ordering::SeqCst);
            }
        } else {
            if self.save_failures > 0 {
                crate::diag::log("Klick: config save recovered");
                self.save_failures = 0;
            }
            self.save_error = None;
        }
    }

    fn maybe_save(&mut self) -> bool {
        if !self.shared.dirty.load(Ordering::SeqCst) {
            return false;
        }
        if self.last_save.elapsed() >= Duration::from_millis(500) {
            self.shared.dirty.store(false, Ordering::SeqCst);
            self.save_now();
            self.last_save = Instant::now();
            // A failed save re-arms `dirty` inside save_now: report
            // the attempt as unfinished so the caller arms the
            // retry frame even while the window is hidden.
            !self.shared.dirty.load(Ordering::SeqCst)
        } else {
            false
        }
    }

    fn mark_dirty(&mut self) {
        self.save_failures = 0;
        self.shared.dirty.store(true, Ordering::SeqCst);
    }

    fn poll_tray(&mut self, ctx: &egui::Context) {
        let commands = match &mut self.tray {
            Some(tray) => tray.poll(&self.shared, self.window_visible),
            None => Vec::new(),
        };
        if commands.is_empty() {
            return;
        }
        for command in commands {
            match command {
                TrayCommand::ShowWindow => self.show_window(ctx),
                TrayCommand::HideWindow => self.hide_window(ctx),
                TrayCommand::Exit => self.exit_app(ctx),
            }
        }
        ctx.request_repaint();
    }

    fn toggle_run(&mut self) {
        if self.shared.is_running() {
            self.shared.stop(None);
        } else {
            self.shared.start();
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.pick = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.window_visible = true;
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        self.window_visible = false;
    }

    // ------------------------------------------------------------------
    // Capture (click key / trigger)
    // ------------------------------------------------------------------

    fn start_capture(&mut self, is_trigger: bool) {
        self.disarm_capture();
        self.pick = None;
        crate::hotkey::set_capture_active(true);
        crate::hotkey::clear_button_capture();
        crate::hotkey::clear_key_capture();
        crate::hotkey::seed_key_scan(&mut self.key_scan);
        self.capture = Some((Instant::now(), is_trigger));
    }

    fn disarm_capture(&mut self) {
        if self.capture.is_some() {
            self.capture = None;
            crate::hotkey::set_capture_active(false);
            crate::hotkey::clear_button_capture();
            crate::hotkey::clear_key_capture();
        }
    }

    fn poll_capture(&mut self, ctx: &egui::Context) {
        let Some((started, is_trigger)) = self.capture else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(16));
        // Read the key table every frame (keeps the edge detector fresh
        // even during the 300 ms guard below).
        let polled_key = crate::hotkey::poll_async_key_edge(&mut self.key_scan);

        if ctx.input(|i| i.key_pressed(egui::Key::Escape))
            || started.elapsed() > Duration::from_secs(15)
        {
            self.disarm_capture();
            self.say("Nothing changed.");
            return;
        }
        // Ignore the click that armed the capture, and drain the slots
        // so that click cannot be consumed later.
        if started.elapsed() < Duration::from_millis(300) {
            let _ = crate::hotkey::poll_button_capture();
            let _ = crate::hotkey::poll_key_capture();
            return;
        }
        // The click target capture listens for KEYS only: mouse buttons
        // are picked from the menu, so a stray click can't replace it.
        // A key comes from the keyboard hook or, if the hook missed it,
        // straight from the key table; both are drained every frame.
        let hook_key = crate::hotkey::poll_key_capture();
        let key = hook_key.or(polled_key).map(|key| PressTarget::Key { key });
        let target = if is_trigger {
            crate::hotkey::poll_button_capture()
                .map(PressTarget::Mouse)
                .or(key)
        } else {
            let _ = crate::hotkey::poll_button_capture();
            key
        };

        if matches!(target, Some(PressTarget::Key { key: 0x1B })) {
            self.disarm_capture();
            self.say("Nothing changed.");
            return;
        }
        if let Some(target) = target {
            if is_trigger && target == PressTarget::Mouse(ClickButton::Left) {
                // Left click as a toggle trigger would fight every
                // normal click you make; allow it only for Hold.
                let mode = lock_read(&self.shared.profile).click.mode;
                if mode == ClickMode::Toggle {
                    self.disarm_capture();
                    self.say("Left click can only be a trigger in Hold mode.");
                    return;
                }
            }
            {
                let mut p = lock_write(&self.shared.profile);
                if is_trigger {
                    p.click.trigger = target;
                } else {
                    p.click.target = target;
                }
                p.clamp();
            }
            self.say(if is_trigger {
                format!("Trigger set to {}.", target.label())
            } else {
                format!("Now pressing {}.", target.label())
            });
            self.disarm_capture();
            self.shared.bump_profile_version();
            self.mark_dirty();
        }
    }

    // ------------------------------------------------------------------
    // Screen-point picks (3 s countdown)
    // ------------------------------------------------------------------

    fn begin_pick(&mut self, ctx: &egui::Context, kind: Pick) {
        if self.pick.is_some() || self.shared.is_running() {
            return;
        }
        self.disarm_capture();
        self.pick = Some((kind, Instant::now() + PICK_DELAY));
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn poll_pick(&mut self, ctx: &egui::Context) {
        let Some((kind, deadline)) = self.pick else {
            return;
        };
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.pick = None;
            self.say("Pick cancelled.");
            return;
        }
        let now = Instant::now();
        if now < deadline {
            ctx.request_repaint_after((deadline - now).min(Duration::from_millis(100)));
            return;
        }
        let (x, y) = cursor_pos();
        let mut done = true;
        {
            let mut p = lock_write(&self.shared.profile);
            match kind {
                Pick::Point => {
                    if p.position.points.len() >= 64 {
                        drop(p);
                        self.pick = None;
                        self.say("The route holds up to 64 points.");
                        return;
                    }
                    p.position.points.push(Point { x, y });
                    p.position.mode = PositionMode::Points;
                    let n = p.position.points.len();
                    drop(p);
                    self.say(format!("Point {n} added at {x}, {y}."));
                }
                Pick::Fixed => {
                    p.position.fixed = Some(Point { x, y });
                    p.position.mode = PositionMode::Fixed;
                    drop(p);
                    self.say(format!("Spot saved at {x}, {y}."));
                }
                Pick::AreaFirst => {
                    drop(p);
                    self.pick = Some((Pick::AreaSecond(x, y), Instant::now() + PICK_DELAY));
                    ctx.request_repaint_after(Duration::from_millis(100));
                    done = false;
                }
                Pick::AreaSecond(x0, y0) => {
                    // Both corners are inclusive pixels: a pick from
                    // 100 to 199 covers 100 columns.
                    p.position.area_x = x0.min(x);
                    p.position.area_y = y0.min(y);
                    p.position.area_w = (x - x0).abs() + 1;
                    p.position.area_h = (y - y0).abs() + 1;
                    p.position.mode = PositionMode::Area;
                    p.clamp();
                    let (w, h) = (p.position.area_w, p.position.area_h);
                    drop(p);
                    self.say(format!("Area saved: {w} × {h} px."));
                }
            }
        }
        if done {
            lock_write(&self.shared.profile).clamp();
            self.pick = None;
            self.shared.bump_profile_version();
            self.mark_dirty();
        }
    }

    // ------------------------------------------------------------------
    // Settings glue
    // ------------------------------------------------------------------

    fn apply_app_settings(&mut self, ctx: &egui::Context, app: &AppSettings) {
        self.shared
            .play_sounds
            .store(app.play_sounds, Ordering::SeqCst);
        self.shared
            .safety_corner_stop
            .store(app.safety_corner_stop, Ordering::SeqCst);
        if app.dark_theme != self.last_theme_dark {
            theme::apply(ctx, app.dark_theme);
            self.last_theme_dark = app.dark_theme;
        }
        if app.always_on_top != self.last_always_on_top {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if app.always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
            self.last_always_on_top = app.always_on_top;
        }
    }

    fn reset_all(&mut self, ctx: &egui::Context) {
        if self.shared.is_running() {
            self.shared.stop(None);
        }
        let mut fresh = Profile::default();
        fresh.clamp();
        *lock_write(&self.shared.profile) = fresh.clone();
        {
            let mut cfg = lock_write(&self.shared.config);
            cfg.setup = fresh;
            let mut app = AppSettings::default();
            app.window_w = cfg.app.window_w;
            app.window_h = cfg.app.window_h;
            cfg.app = app;
        }
        self.shared.bump_profile_version();
        let app = lock_read(&self.shared.config).app.clone();
        self.apply_app_settings(ctx, &app);
        self.mark_dirty();
        self.say("Settings reset to defaults.");
        self.reset_armed = None;
    }

    fn sample_cps(&mut self) {
        // The run-start clear lives in logic() (it must also
        // fire while the window is hidden); this only samples.
        let running = self.shared.is_running();
        if !running || self.last_sample.elapsed() < Duration::from_millis(120) {
            return;
        }
        self.last_sample = Instant::now();
        let cps = lock_mutex(&self.shared.stats).cps() as f32;
        self.cps_hist.push(cps);
        if self.cps_hist.len() > 64 {
            self.cps_hist.remove(0);
        }
    }

    fn busy(&self) -> bool {
        self.capture.is_some() || self.pick.is_some()
    }

    // ------------------------------------------------------------------
    // Chrome
    // ------------------------------------------------------------------

    fn header(&mut self, ui: &mut Ui, dark: bool) {
        let running = self.shared.is_running();
        ui.horizontal(|ui| {
            ui.add(egui::Image::new(egui::load::SizedTexture::new(
                self.icon_tex.id(),
                egui::Vec2::splat(26.0),
            )));
            ui.add_space(2.0);
            ui.label(theme::bold("Klick", 15.5).color(theme::strong_text(dark)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = if running { "Clicking" } else { "Ready" };
                widgets::status_pill(ui, dark, running, text);
            });
        });
    }

    fn footer(&self, ui: &mut Ui, dark: bool) {
        // The row's gaps are placed by hand so the right-hand
        // group packs exactly: the layout's item spacing is read
        // once, then switched off.
        let gap = ui.spacing().item_spacing.x;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let conflict = lock_read(&self.shared.hotkey_conflict).is_some();
            if conflict {
                ui.label(
                    RichText::new("Emergency stop key is taken by another app")
                        .size(10.5)
                        .color(theme::warn(dark)),
                );
            } else {
                ui.label(
                    RichText::new("Emergency stop")
                        .size(10.5)
                        .color(theme::faint_text(dark)),
                );
                ui.add_space(gap);
                ui.label(theme::bold("Ctrl + Shift + F12", 10.5).color(theme::muted_text(dark)));
            }
            if let Some(err) = &self.save_error {
                ui.add_space(gap);
                ui.label(RichText::new(err).size(10.5).color(theme::warn(dark)));
            }
            // Right end of the bar: the two credit icons, then
            // the version — the grouping Airo's status bar uses.
            // The icons are gated like the rest of the frame: a
            // press answering a capture must never fire one.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("v{VERSION}"))
                        .size(10.0)
                        .color(theme::faint_text(dark)),
                );
                ui.add_space(FOOTER_GROUP_GAP);
                ui.add_enabled_ui(!self.capture_blocks_input, |ui| {
                    if footer_icon(
                        ui,
                        &self.github_tex,
                        theme::strong_text(dark),
                        "GitHub",
                        dark,
                    ) {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(crate::obf::github_url()));
                    }
                    ui.add_space(FOOTER_ICON_SEP);
                    if footer_icon(
                        ui,
                        &self.telegram_tex,
                        egui::Color32::from_rgb(42, 171, 238),
                        "Telegram",
                        dark,
                    ) {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(crate::obf::telegram_url()));
                    }
                });
            });
        });
    }

    /// The strip for the two modes that take input over (listening for
    /// a key/button, and the point-pick countdown), visible on every tab
    /// with its way out.
    fn notice_banner(&mut self, ui: &mut Ui, dark: bool) {
        let text = if let Some((_, is_trigger)) = self.capture {
            if is_trigger {
                "Press the mouse button or key that should start and stop clicking.".to_string()
            } else {
                "Press the keyboard key to send.".to_string()
            }
        } else if let Some((kind, deadline)) = self.pick {
            let secs = deadline
                .saturating_duration_since(Instant::now())
                .as_secs_f32()
                .ceil()
                .max(1.0) as i32;
            let (x, y) = cursor_pos();
            format!("{} · saving in {secs} s · now at {x}, {y}", kind.lead())
        } else {
            return;
        };
        let mut cancel = false;
        egui::Frame::new()
            .fill(theme::accent_soft(dark))
            .corner_radius(theme::CARD_R)
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let text_w = (ui.available_width() - 80.0).max(80.0);
                    ui.vertical(|ui| {
                        ui.set_max_width(text_w);
                        ui.add(
                            egui::Label::new(
                                RichText::new(text)
                                    .size(11.5)
                                    .color(theme::strong_text(dark)),
                            )
                            .wrap(),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if mini_button(ui, dark, "Cancel", true).clicked() {
                            cancel = true;
                        }
                    });
                });
            });
        if cancel {
            self.pick = None;
            self.disarm_capture();
            self.say("Nothing changed.");
        }
        ui.add_space(8.0);
    }

    // ------------------------------------------------------------------
    // Clicker tab
    // ------------------------------------------------------------------

    fn tab_clicker(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, app: &mut AppSettings) {
        self.hero_card(ui, dark, p);
        ui.add_space(8.0);
        self.test_pad(ui, dark, p.click.target);
        ui.add_space(8.0);
        // Warnings that can appear mid-run sit BELOW the button and the
        // test pad, so they never shift what is under the pointer.
        self.admin_banner(ui, dark);
        self.run_warnings(ui, dark);
        // Settings are locked during a run: with Left click at the
        // cursor, a run over this window would otherwise click its own
        // presets and switches.
        let running = self.shared.is_running();
        ui.add_enabled_ui(!running, |ui| {
            self.speed_card(ui, dark, p, app);
            ui.add_space(8.0);
            self.click_card(ui, dark, p);
            ui.add_space(8.0);
            self.position_card(ui, dark, p);
            ui.add_space(8.0);
            self.limits_card(ui, dark, p);
        });
    }

    /// Windows drops input into apps that run as administrator unless
    /// the clicker is elevated too. Say so, with the fix one click away.
    fn admin_banner(&mut self, ui: &mut Ui, dark: bool) {
        if crate::system::is_elevated() {
            return;
        }
        let blocked = self.shared.admin_blocked.load(Ordering::SeqCst)
            || self.shared.send_failures.load(Ordering::SeqCst) > 0;
        if !blocked {
            return;
        }
        let mut restart = false;
        egui::Frame::new()
            .fill(theme::card_fill(dark))
            .stroke(egui::Stroke::new(1.0, theme::warn(dark)))
            .corner_radius(theme::CARD_R)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(theme::bold("Windows is blocking the clicks", 13.0).color(theme::warn(dark)));
                ui.add_space(2.0);
                widgets::hint(
                    ui,
                    dark,
                    "The app you're clicking in runs as administrator, so it ignores input from normal apps. Restart Klick as administrator to fix it.",
                );
                ui.add_space(6.0);
                if mini_button(ui, dark, "Restart as administrator", true).clicked() {
                    restart = true;
                }
            });
        ui.add_space(8.0);
        if restart {
            self.shared.stop(None);
            self.save_now();
            if crate::system::restart_as_admin() {
                self.exit_app(ui.ctx());
            } else {
                self.say("Restart cancelled.");
            }
        }
    }

    /// A pad that counts every click it receives, from the clicker or
    /// from you, so a setup can be checked without leaving the app.
    fn test_pad(&mut self, ui: &mut Ui, dark: bool, target: PressTarget) {
        let height = 64.0;
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::click(),
        );
        self.pad_rect = Some(rect);
        let now = Instant::now();
        // Count only the button the clicker presses: the hotkey itself
        // (say Mouse 5) pressed over the pad is not a click.
        let wanted = match target {
            PressTarget::Mouse(ClickButton::Left) => Some(egui::PointerButton::Primary),
            PressTarget::Mouse(ClickButton::Right) => Some(egui::PointerButton::Secondary),
            PressTarget::Mouse(ClickButton::Middle) => Some(egui::PointerButton::Middle),
            PressTarget::Mouse(ClickButton::X1) => Some(egui::PointerButton::Extra1),
            PressTarget::Mouse(ClickButton::X2) => Some(egui::PointerButton::Extra2),
            PressTarget::Key { .. } => None,
        };
        let presses = if self.capture_blocks_input {
            0
        } else {
            ui.ctx().input(|i| {
                i.events
                    .iter()
                    .filter(|e| {
                        matches!(e, egui::Event::PointerButton { pressed: true, pos, button, .. }
                        if rect.contains(*pos) && Some(*button) == wanted)
                    })
                    .count()
            })
        };
        for _ in 0..presses {
            self.pad_clicks.push_back(now);
            self.pad_total += 1;
        }
        while self
            .pad_clicks
            .front()
            .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(1))
        {
            self.pad_clicks.pop_front();
        }
        let hot = !self.pad_clicks.is_empty();
        let painter = ui.painter();
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(theme::CARD_R as u8),
            if hot {
                theme::accent_soft(dark)
            } else {
                theme::field_fill(dark)
            },
        );
        painter.rect_stroke(
            rect,
            egui::CornerRadius::same(theme::CARD_R as u8),
            egui::Stroke::new(
                1.0,
                if hot {
                    theme::accent(dark)
                } else {
                    theme::card_stroke(dark)
                },
            ),
            egui::StrokeKind::Inside,
        );
        let title = if self.pad_total == 0 {
            "Test pad".to_string()
        } else {
            format!(
                "{} clicks · {} per second",
                group(self.pad_total),
                self.pad_clicks.len()
            )
        };
        painter.text(
            rect.center() - egui::vec2(0.0, 9.0),
            egui::Align2::CENTER_CENTER,
            title,
            egui::FontId::new(13.0, egui::FontFamily::Name("bold".into())),
            theme::strong_text(dark),
        );
        painter.text(
            rect.center() + egui::vec2(0.0, 11.0),
            egui::Align2::CENTER_CENTER,
            if wanted.is_none() {
                "The test pad counts mouse clicks; you picked a key"
            } else if self.pad_total == 0 {
                "Point here and start the clicker to see it work"
            } else if wanted == Some(egui::PointerButton::Secondary) {
                "Counts are reset when you restart the app"
            } else {
                "Right-click the pad to reset"
            },
            egui::FontId::new(11.0, egui::FontFamily::Proportional),
            theme::muted_text(dark),
        );
        if resp.secondary_clicked()
            && !self.shared.is_running()
            && wanted != Some(egui::PointerButton::Secondary)
        {
            self.pad_clicks.clear();
            self.pad_total = 0;
        }
        if hot {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
    }

    fn hero_card(&mut self, ui: &mut Ui, dark: bool, p: &Profile) {
        let running = self.shared.is_running();
        let (cps_live, run_clicks, elapsed_s, timing_mean, timing_sd, timing_n, last_run, progress) = {
            let s = lock_mutex(&self.shared.stats);
            (
                s.cps(),
                s.run_clicks,
                s.elapsed().as_secs_f64(),
                s.timing.mean(),
                s.timing.std_dev(),
                s.timing.n,
                s.last_run,
                s.repeat_progress(&p.repeat),
            )
        };
        let stop_reason = lock_read(&self.shared.auto_stop_reason).clone();

        // With Left click as a Hold trigger, pressing START is itself
        // a hold: the run would start on the press, stop on the release,
        // and the button's click would then start it again for good.
        // That setup is started by holding, never by the button.
        let left_hold = p.click.mode == ClickMode::Hold
            && p.click.trigger == PressTarget::Mouse(ClickButton::Left);
        let hold_run = running && self.shared.is_hold_started();
        let (label, enabled) = if hold_run {
            ("RELEASE TO STOP", false)
        } else if running {
            ("STOP", !self.busy())
        } else if left_hold {
            ("HOLD LEFT CLICK", false)
        } else {
            ("START", !self.busy())
        };
        widgets::card(ui, dark, |ui| {
            let resp = widgets::big_button(ui, dark, running, enabled, label);
            if resp.clicked() && enabled {
                self.toggle_run();
            }
            ui.add_space(6.0);
            ui.vertical_centered(|ui| {
                let how = match p.click.mode {
                    ClickMode::Toggle => format!("or tap {} anywhere", p.click.trigger.label()),
                    ClickMode::Hold if left_hold => {
                        "Hold Left click anywhere, including the test pad below".to_string()
                    }
                    ClickMode::Hold => format!(
                        "or hold {} anywhere (the button runs until you stop it)",
                        p.click.trigger.label()
                    ),
                };
                ui.label(RichText::new(how).size(11.0).color(theme::muted_text(dark)));
            });
            ui.add_space(8.0);

            // Live numbers while running; the last run's once stopped.
            let show_cps = if running {
                cps_live
            } else {
                last_run.map(|r| r.avg_cps).unwrap_or(0.0)
            };
            let (clicks, secs) = if running {
                (run_clicks, elapsed_s)
            } else {
                last_run.map(|r| (r.clicks, r.seconds)).unwrap_or((0, 0.0))
            };
            widgets::stat_row(
                ui,
                dark,
                [
                    (
                        format!("{show_cps:.1}"),
                        if running {
                            "clicks / s"
                        } else {
                            "avg clicks / s"
                        },
                        String::new(),
                    ),
                    (group(clicks), "clicks", String::new()),
                    (clock(secs), "time", String::new()),
                ],
            );
            // Fixed layout: the chart, the progress bar (when a
            // limit is on) and one status line are ALWAYS drawn, idle or
            // running, so starting a run never pushes the test pad and
            // the cards below it down under the pointer.
            ui.add_space(6.0);
            widgets::sparkline(ui, dark, &self.cps_hist, (p.cps() * 1.25).max(1.0) as f32);
            if p.repeat.limit_clicks || p.repeat.limit_time {
                ui.add_space(4.0);
                let frac = if running {
                    progress.unwrap_or(0.0)
                } else {
                    0.0
                };
                widgets::progress_bar(ui, dark, frac as f32);
            }

            // Accuracy: measured mean interval vs the requested one.
            let (mean, sd, n) = if running {
                (timing_mean, timing_sd, timing_n)
            } else {
                match last_run {
                    Some(r) if r.mean_interval_ms > 0.0 => {
                        (Some(r.mean_interval_ms), Some(r.spread_ms), 3)
                    }
                    _ => (None, None, 0),
                }
            };
            let stopped_note = stop_reason
                .filter(|r| !running && r != "Application exiting" && r != "Hold released");
            let (line, color) = if let Some(reason) = stopped_note {
                (format!("Stopped: {reason}"), theme::warn(dark))
            } else if let (Some(mean), true) = (mean, n >= 3) {
                let target = p.click.interval_ms.max(1.0);
                let jitter_on =
                    p.random.distribution != JitterDist::Off && p.random.jitter_percent > 0.0;
                let err_pct = ((mean - target) / target * 100.0).abs();
                let text = if jitter_on {
                    format!(
                        "Avg gap {} · target {} · spread {}",
                        fmt_ms(mean),
                        fmt_ms(target),
                        fmt_ms(sd.unwrap_or(0.0))
                    )
                } else {
                    format!(
                        "Avg gap {} · target {} · error {:.2}% · spread {}",
                        fmt_ms(mean),
                        fmt_ms(target),
                        err_pct,
                        fmt_ms(sd.unwrap_or(0.0))
                    )
                };
                (text, theme::faint_text(dark))
            } else if running {
                ("Measuring timing…".to_string(), theme::faint_text(dark))
            } else {
                (
                    "Timing accuracy shows here while clicking".to_string(),
                    theme::faint_text(dark),
                )
            };
            ui.add_space(6.0);
            ui.vertical_centered(|ui| {
                ui.add(egui::Label::new(RichText::new(line).size(10.5).color(color)).truncate());
            });
        });
    }

    fn run_warnings(&mut self, ui: &mut Ui, dark: bool) {
        let failures = self.shared.send_failures.load(Ordering::SeqCst);
        if failures == 0 && self.save_error.is_none() {
            return;
        }
        widgets::card(ui, dark, |ui| {
            if failures > 0 {
                ui.add_space(4.0);
                widgets::hint(
                    ui,
                    dark,
                    "Windows blocked some clicks. If the target app runs as administrator, run Klick as administrator too.",
                );
            }
            if let Some(err) = &self.save_error {
                ui.add_space(4.0);
                ui.label(RichText::new(err).size(11.0).color(theme::warn(dark)));
            }
        });
        ui.add_space(8.0);
    }

    fn speed_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, app: &mut AppSettings) {
        widgets::card(ui, dark, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::caption("Speed", dark));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    seg_fixed(
                        ui,
                        dark,
                        Id::unique("kc_speed_unit"),
                        150.0,
                        &[(false, "Per second"), (true, "Interval")],
                        &mut app.speed_as_interval,
                    );
                });
            });
            ui.add_space(6.0);
            if app.speed_as_interval {
                let mut ms = p.click.interval_ms;
                let ms_speed = interval_drag_speed(ms);
                ui.horizontal(|ui| {
                    let r = ui.add_sized(
                        [150.0, 32.0],
                        egui::DragValue::new(&mut ms)
                            .range(1.0..=3_600_000.0)
                            .speed(ms_speed)
                            .max_decimals(2)
                            .suffix(" ms"),
                    );
                    if r.changed() {
                        p.click.interval_ms = ms.clamp(1.0, 3_600_000.0);
                    }
                    ui.label(
                        RichText::new(format!("= {} clicks per second", fmt_cps(p.cps())))
                            .size(12.0)
                            .color(theme::muted_text(dark)),
                    );
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    for preset in [10.0, 50.0, 100.0, 250.0, 500.0, 1000.0] {
                        let selected = (p.click.interval_ms - preset).abs() < 1e-6;
                        let label = if preset >= 1000.0 {
                            format!("{:.0} s", preset / 1000.0)
                        } else {
                            format!("{preset:.0} ms")
                        };
                        if widgets::chip(ui, dark, &label, selected).clicked() {
                            p.click.interval_ms = preset;
                        }
                    }
                });
            } else {
                let mut cps = p.cps();
                let cps_speed = cps_drag_speed(cps);
                ui.horizontal(|ui| {
                    let r = ui.add_sized(
                        [150.0, 32.0],
                        egui::DragValue::new(&mut cps)
                            .range(0.05..=1000.0)
                            .speed(cps_speed)
                            .max_decimals(2)
                            .suffix(" CPS"),
                    );
                    if r.changed() {
                        p.set_cps(cps);
                    }
                    ui.label(
                        RichText::new(format!("= one click every {}", fmt_ms(p.click.interval_ms)))
                            .size(12.0)
                            .color(theme::muted_text(dark)),
                    );
                });
                ui.add_space(6.0);
                let mut slider_cps = p.cps().clamp(0.5, 1000.0);
                let slider = egui::Slider::new(&mut slider_cps, 0.5..=1000.0)
                    .logarithmic(true)
                    .show_value(false);
                ui.spacing_mut().slider_width = ui.available_width();
                if ui.add(slider).changed() {
                    // Snap to a clean value at the slider's resolution.
                    let snapped = if slider_cps >= 20.0 {
                        slider_cps.round()
                    } else {
                        (slider_cps * 10.0).round() / 10.0
                    };
                    p.set_cps(snapped);
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for preset in [1.0, 5.0, 10.0, 15.0, 20.0, 50.0, 100.0] {
                        let selected = (p.cps() - preset).abs() < 1e-6;
                        if widgets::chip(ui, dark, &format!("{preset:.0}"), selected).clicked() {
                            p.set_cps(preset);
                        }
                    }
                });
            }
            if p.click.click_type == ClickType::Double {
                ui.add_space(4.0);
                widgets::hint(
                    ui,
                    dark,
                    &format!(
                        "Double click: two presses per cycle, so {} presses per second.",
                        fmt_cps(p.cps() * 2.0)
                    ),
                );
            }
        });
    }

    fn click_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile) {
        widgets::card(ui, dark, |ui| {
            ui.label(theme::caption("Click", dark));
            ui.add_space(4.0);

            // What gets pressed.
            let mut start_key_capture = false;
            row(ui, dark, "Press", |ui| {
                let listening = self.capture.is_some_and(|c| !c.1);
                let current = if listening {
                    "Press a key…".to_string()
                } else {
                    p.click.target.label()
                };
                egui::ComboBox::from_id_salt("kc_target")
                    .width(170.0)
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for b in [
                            ClickButton::Left,
                            ClickButton::Right,
                            ClickButton::Middle,
                            ClickButton::X1,
                            ClickButton::X2,
                        ] {
                            let t = PressTarget::Mouse(b);
                            ui.selectable_value(&mut p.click.target, t, t.label());
                        }
                        ui.separator();
                        let is_key = matches!(p.click.target, PressTarget::Key { .. });
                        let key_label = if is_key {
                            format!("Key: {} (change…)", p.click.target.label())
                        } else {
                            "Keyboard key…".to_string()
                        };
                        if ui.selectable_label(is_key, key_label).clicked() {
                            start_key_capture = true;
                        }
                    });
            });
            if start_key_capture {
                self.start_capture(false);
            }

            row(ui, dark, "Type", |ui| {
                seg_fixed(
                    ui,
                    dark,
                    Id::unique("kc_type"),
                    170.0,
                    &[(ClickType::Single, "Single"), (ClickType::Double, "Double")],
                    &mut p.click.click_type,
                );
            });

            widgets::divider(ui, dark);

            // How a run starts.
            let mut start_trigger_capture = false;
            row(ui, dark, "Hotkey", |ui| {
                let listening = self.capture.is_some_and(|c| c.1);
                let text = if listening {
                    "Press it now…".to_string()
                } else {
                    format!("{}   ·   change", p.click.trigger.label())
                };
                let b = egui::Button::new(theme::bold(text, 12.0))
                    .min_size(egui::vec2(170.0, 28.0))
                    .corner_radius(theme::INNER_R)
                    .fill(if listening {
                        theme::accent_soft(dark)
                    } else {
                        theme::field_fill(dark)
                    });
                let r = ui.add(b);
                if r.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if r.clicked() {
                    start_trigger_capture = true;
                }
            });
            if start_trigger_capture {
                self.start_capture(true);
            }
            row(ui, dark, "Mode", |ui| {
                let before = p.click.mode;
                seg_fixed(
                    ui,
                    dark,
                    Id::unique("kc_mode"),
                    170.0,
                    &[(ClickMode::Toggle, "Toggle"), (ClickMode::Hold, "Hold")],
                    &mut p.click.mode,
                );
                // Leaving Hold with Left click as the trigger would make
                // every normal click start a run: fall back to Mouse 5.
                if before == ClickMode::Hold
                    && p.click.mode == ClickMode::Toggle
                    && p.click.trigger == PressTarget::Mouse(ClickButton::Left)
                {
                    p.click.trigger = PressTarget::Mouse(ClickButton::X2);
                }
            });
            ui.add_space(2.0);
            widgets::hint(
                ui,
                dark,
                &match p.click.mode {
                    ClickMode::Toggle => format!(
                        "Tap {} once to start, again to stop.",
                        p.click.trigger.label()
                    ),
                    ClickMode::Hold => format!(
                        "Clicks only while {} is held down.",
                        p.click.trigger.label()
                    ),
                },
            );
        });
    }

    fn position_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile) {
        let is_key = matches!(p.click.target, PressTarget::Key { .. });
        widgets::card(ui, dark, |ui| {
            ui.label(theme::caption("Where", dark));
            ui.add_space(4.0);
            if is_key {
                widgets::hint(
                    ui,
                    dark,
                    "Keys go to the focused app; position doesn't apply.",
                );
                return;
            }
            widgets::segmented(
                ui,
                dark,
                Id::unique("kc_pos_mode"),
                &[
                    (PositionMode::Cursor, "Cursor"),
                    (PositionMode::Fixed, "Spot"),
                    (PositionMode::Area, "Area"),
                    (PositionMode::Points, "Route"),
                ],
                &mut p.position.mode,
            );
            ui.add_space(6.0);
            let can_pick = !self.busy() && !self.shared.is_running();

            match p.position.mode {
                PositionMode::Cursor => {
                    widgets::hint(
                        ui,
                        dark,
                        "Clicks wherever the pointer is. The pointer is never moved.",
                    );
                }
                PositionMode::Fixed => {
                    ui.horizontal(|ui| {
                        match p.position.fixed {
                            Some(mut pt) => {
                                let a = coord(ui, "X ", &mut pt.x);
                                let b = coord(ui, "Y ", &mut pt.y);
                                if a.changed() || b.changed() {
                                    p.position.fixed = Some(pt);
                                }
                            }
                            None => {
                                ui.label(
                                    RichText::new("No spot yet")
                                        .size(12.0)
                                        .color(theme::warn(dark)),
                                );
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if mini_button(ui, dark, "Pick on screen", can_pick).clicked() {
                                self.begin_pick(ui.ctx(), Pick::Fixed);
                            }
                        });
                    });
                    if p.position.fixed.is_none() {
                        widgets::hint(
                            ui,
                            dark,
                            "Until a spot is picked, it clicks at the pointer.",
                        );
                    }
                }
                PositionMode::Area => {
                    ui.columns(2, |cols| {
                        num_i32(
                            &mut cols[0],
                            dark,
                            "Left",
                            &mut p.position.area_x,
                            -20_000..=20_000,
                        );
                        num_i32(
                            &mut cols[1],
                            dark,
                            "Top",
                            &mut p.position.area_y,
                            -20_000..=20_000,
                        );
                    });
                    ui.columns(2, |cols| {
                        num_i32(
                            &mut cols[0],
                            dark,
                            "Width",
                            &mut p.position.area_w,
                            1..=20_000,
                        );
                        num_i32(
                            &mut cols[1],
                            dark,
                            "Height",
                            &mut p.position.area_h,
                            1..=20_000,
                        );
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        widgets::hint(ui, dark, "A random pixel inside the box each click.");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if mini_button(ui, dark, "Pick on screen", can_pick).clicked() {
                                self.begin_pick(ui.ctx(), Pick::AreaFirst);
                            }
                        });
                    });
                }
                PositionMode::Points => {
                    let mut remove = None;
                    let mut move_up = None;
                    let n = p.position.points.len();
                    if n > 0 {
                        egui::Grid::new("kc_route")
                            .num_columns(4)
                            .spacing([8.0, 6.0])
                            .min_row_height(30.0)
                            .show(ui, |ui| {
                                for (i, pt) in p.position.points.iter_mut().enumerate() {
                                    ui.label(
                                        RichText::new(format!("{}", i + 1))
                                            .size(11.5)
                                            .color(theme::faint_text(dark)),
                                    );
                                    coord(ui, "X ", &mut pt.x);
                                    coord(ui, "Y ", &mut pt.y);
                                    ui.horizontal(|ui| {
                                        if i > 0
                                            && text_button(
                                                ui,
                                                dark,
                                                "Move up",
                                                theme::muted_text(dark),
                                            )
                                            .clicked()
                                        {
                                            move_up = Some(i);
                                        }
                                        if text_button(ui, dark, "Remove", theme::danger(dark))
                                            .clicked()
                                        {
                                            remove = Some(i);
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                    }
                    if let Some(i) = remove {
                        p.position.points.remove(i);
                    }
                    if let Some(i) = move_up {
                        p.position.points.swap(i, i - 1);
                    }
                    if n == 0 {
                        widgets::hint(
                            ui,
                            dark,
                            "No points yet. Each click goes to the next point.",
                        );
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if mini_button(ui, dark, "Add point", can_pick && n < 64).clicked() {
                            self.begin_pick(ui.ctx(), Pick::Point);
                        }
                        if mini_button(ui, dark, "Clear", n > 0).clicked() {
                            p.position.points.clear();
                        }
                    });
                    if p.position.points.len() >= 2 {
                        ui.add_space(8.0);
                        widgets::segmented(
                            ui,
                            dark,
                            Id::unique("kc_order"),
                            &[
                                (PointOrder::Cycle, "Loop"),
                                (PointOrder::PingPong, "Back and forth"),
                                (PointOrder::Random, "Random"),
                            ],
                            &mut p.position.order,
                        );
                    }
                }
            }
            if p.position.mode != PositionMode::Cursor {
                ui.add_space(2.0);
                widgets::hint(
                    ui,
                    dark,
                    "Picking waits 3 s so you can hover the spot. Hold the pointer in the top-left corner to stop a run.",
                );
            }
        });
    }

    fn limits_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile) {
        widgets::card(ui, dark, |ui| {
            ui.label(theme::caption("Stop after", dark));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                widgets::switch(ui, dark, &mut p.repeat.limit_clicks);
                ui.label(
                    RichText::new("A number of clicks")
                        .size(12.5)
                        .color(theme::strong_text(dark)),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(p.repeat.limit_clicks, |ui| {
                        sized_field(
                            ui,
                            132.0,
                            egui::DragValue::new(&mut p.repeat.count)
                                .range(1..=10_000_000)
                                .speed(1.0)
                                .suffix(" clicks"),
                        );
                    });
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                widgets::switch(ui, dark, &mut p.repeat.limit_time);
                ui.label(
                    RichText::new("A length of time")
                        .size(12.5)
                        .color(theme::strong_text(dark)),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled(
                        p.repeat.limit_time,
                        egui::DragValue::new(&mut p.repeat.duration_secs)
                            .range(1.0..=86_400.0)
                            .speed(1.0)
                            .max_decimals(1)
                            .suffix(" s"),
                    );
                });
            });
            if !p.repeat.limit_clicks && !p.repeat.limit_time {
                ui.add_space(2.0);
                widgets::hint(ui, dark, "Off: runs until you stop it.");
            }
        });
    }

    // ------------------------------------------------------------------
    // Advanced tab
    // ------------------------------------------------------------------

    fn tab_advanced(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile) {
        // Locked during a run, like the Clicker tab's setup cards:
        // these values feed the live run.
        let running = self.shared.is_running();
        ui.add_enabled_ui(!running, |ui| {
        widgets::card(ui, dark, |ui| {
            ui.label(theme::caption("Rhythm", dark));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let mut any = false;
                for preset in PRESETS.iter() {
                    let selected = preset_matches(&p.random, preset);
                    any |= selected;
                    if widgets::chip(ui, dark, preset.name, selected).clicked() {
                        apply_preset(&mut p.random, preset);
                    }
                }
                if !any {
                    widgets::chip(ui, dark, "Custom", true);
                }
            });
            ui.add_space(4.0);
            widgets::hint(
                ui,
                dark,
                "Exact keeps every gap identical. The others vary the timing like a hand does.",
            );
            widgets::divider(ui, dark);
            row(ui, dark, "Variation", |ui| {
                egui::ComboBox::from_id_salt("kc_dist")
                    .width(120.0)
                    .selected_text(dist_label(p.random.distribution))
                    .show_ui(ui, |ui| {
                        for d in [JitterDist::Off, JitterDist::Gaussian, JitterDist::LogNormal, JitterDist::Uniform] {
                            ui.selectable_value(&mut p.random.distribution, d, dist_label(d));
                        }
                    });
                ui.add_enabled(
                    p.random.distribution != JitterDist::Off,
                    egui::DragValue::new(&mut p.random.jitter_percent)
                        .range(0.0..=100.0)
                        .speed(0.5)
                        .max_decimals(1)
                        .suffix(" %"),
                );
            });
        });
        ui.add_space(8.0);

        widgets::card(ui, dark, |ui| {
            ui.label(theme::caption("Breaks", dark));
            ui.add_space(4.0);
            row(ui, dark, "Pause every", |ui| {
                drag_f64(ui, &mut p.random.pause_for_ms, 0.0..=60_000.0, 25.0, " ms", 0);
                joiner(ui, dark, "for");
                drag_f64(ui, &mut p.random.pause_every_secs, 0.0..=86_400.0, 1.0, " s", 0);
            });
            row(ui, dark, "Rest after", |ui| {
                drag_f64(ui, &mut p.random.burst_pause_ms, 0.0..=60_000.0, 10.0, " ms", 0);
                joiner(ui, dark, "for");
                sized_field(
                    ui,
                    108.0,
                    egui::DragValue::new(&mut p.random.burst_clicks)
                        .range(0..=100_000)
                        .speed(1.0)
                        .suffix(" clicks"),
                );
            });
            widgets::hint(ui, dark, "Set any value to 0 to turn that break off. Pause lengths vary by up to 25%.");
        });
        ui.add_space(8.0);

        widgets::card(ui, dark, |ui| {
            ui.label(theme::caption("Timing", dark));
            ui.add_space(4.0);
            row(ui, dark, "Warm-up", |ui| {
                drag_f64(ui, &mut p.random.ramp_start_pct, 1.0..=100.0, 1.0, " %", 0);
                joiner(ui, dark, "from");
                drag_f64(ui, &mut p.random.ramp_secs, 0.0..=600.0, 0.1, " s", 1);
            });
            row(ui, dark, "Press length", |ui| {
                drag_f64(ui, &mut p.click.hold_jitter_ms, 0.0..=100.0, 0.5, " ms", 1);
                joiner(ui, dark, "varies");
                drag_f64(ui, &mut p.click.hold_ms, 1.0..=500.0, 0.5, " ms", 1);
            });
            ui.add_enabled_ui(p.click.click_type == ClickType::Double, |ui| {
                row(ui, dark, "Double-click gap", |ui| {
                    drag_f64(ui, &mut p.click.double_gap_ms, 5.0..=1000.0, 1.0, " ms", 0);
                });
            });
            widgets::hint(
                ui,
                dark,
                "Warm-up eases from a slower start to full speed. At very high speeds the press is shortened automatically so the rate stays exact.",
            );
        });
        ui.add_space(8.0);

        widgets::card(ui, dark, |ui| {
            ui.label(theme::caption("Pointer", dark));
            ui.add_space(4.0);
            row(ui, dark, "Scatter", |ui| {
                drag_f64(ui, &mut p.position.jitter_px, 0.0..=500.0, 0.5, " px", 0);
            });
            widgets::switch_row(
                ui,
                dark,
                "Return the pointer",
                "After each click on a spot, area or route.",
                &mut p.position.return_cursor,
            );
            widgets::switch_row(
                ui,
                dark,
                "Stop when I move the mouse",
                "Spot, area and route runs stop as soon as you grab the mouse.",
                &mut p.position.stop_on_move,
            );
            widgets::hint(ui, dark, "Scatter adds a random offset around the spot. 0 is pixel-exact.");
        });
        });
    }

    // ------------------------------------------------------------------
    // Settings tab
    // ------------------------------------------------------------------

    fn tab_settings(&mut self, ui: &mut Ui, dark: bool, app: &mut AppSettings) {
        widgets::card(ui, dark, |ui| {
            ui.label(theme::caption("Window", dark));
            ui.add_space(4.0);
            row(ui, dark, "Theme", |ui| {
                seg_fixed(
                    ui,
                    dark,
                    Id::unique("kc_theme"),
                    150.0,
                    &[(true, "Dark"), (false, "Light")],
                    &mut app.dark_theme,
                );
            });
            widgets::switch_row(ui, dark, "Always on top", "", &mut app.always_on_top);
            widgets::switch_row(
                ui,
                dark,
                "Close to tray",
                "The X button keeps it running in the tray.",
                &mut app.minimize_to_tray_on_close,
            );
            widgets::switch_row(
                ui,
                dark,
                "Minimize to tray",
                "",
                &mut app.minimize_button_to_tray,
            );
            widgets::switch_row(ui, dark, "Start in the tray", "", &mut app.start_minimized);
            let mut sww = self.start_with_windows;
            if widgets::switch_row(
                ui,
                dark,
                "Start with Windows",
                "Opens in the tray when you sign in.",
                &mut sww,
            ) {
                if crate::startup::set_start_with_windows(sww) {
                    self.start_with_windows = sww;
                } else {
                    self.start_with_windows = crate::startup::is_start_with_windows();
                    self.say("Windows wouldn't change the startup entry.");
                }
            }
        });
        ui.add_space(8.0);

        widgets::card(ui, dark, |ui| {
            ui.label(theme::caption("Safety", dark));
            ui.add_space(4.0);
            widgets::switch_row(
                ui,
                dark,
                "Corner stop",
                "Hold the pointer in the top-left corner for half a second to stop.",
                &mut app.safety_corner_stop,
            );
            widgets::switch_row(
                ui,
                dark,
                "Sounds",
                "A short tone on start and stop.",
                &mut app.play_sounds,
            );
            ui.add_space(2.0);
            widgets::hint(
                ui,
                dark,
                "Ctrl + Shift + F12 always stops a run, from any app.",
            );
            if let Some(conflict) = lock_read(&self.shared.hotkey_conflict).clone() {
                ui.add(
                    egui::Label::new(RichText::new(conflict).size(11.0).color(theme::warn(dark)))
                        .wrap(),
                );
            }
        });
        ui.add_space(8.0);

        self.input_check_card(ui, dark);
        ui.add_space(8.0);

        widgets::card(ui, dark, |ui| {
            ui.label(theme::caption("About", dark));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(egui::Image::new(egui::load::SizedTexture::new(
                    self.icon_tex.id(),
                    egui::Vec2::splat(34.0),
                )));
                ui.label(
                    theme::bold(format!("Klick {VERSION}"), 13.0).color(theme::strong_text(dark)),
                );
            });
            widgets::hint(ui, dark, "Portable. Settings are saved automatically next to the app, or in %LOCALAPPDATA%\\Klick.");
            widgets::hint(
                ui,
                dark,
                &format!("Settings file: {}", crate::config::config_path().display()),
            );
            ui.add_space(6.0);
            // Credit (standing rule): made by iK4w4, with clickable
            // Telegram + GitHub buttons carrying the real brand
            // glyphs. The URLs decode from obf.rs only on a click.
            ui.horizontal(|ui| {
                ui.label(theme::bold("Made by iK4w4", 11.5).color(theme::strong_text(dark)));
                if credit_button(
                    ui,
                    dark,
                    &self.telegram_tex,
                    "Telegram",
                    egui::Color32::from_rgb(42, 171, 238),
                )
                .clicked()
                {
                    ui.ctx()
                        .open_url(egui::OpenUrl::new_tab(crate::obf::telegram_url()));
                }
                if credit_button(
                    ui,
                    dark,
                    &self.github_tex,
                    "GitHub",
                    theme::strong_text(dark),
                )
                .clicked()
                {
                    ui.ctx()
                        .open_url(egui::OpenUrl::new_tab(crate::obf::github_url()));
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if mini_button(ui, dark, "Open settings folder", true).clicked() {
                    open_config_folder();
                }
                // The arm expires: a first click minutes ago
                // must not leave the next stray click one step
                // away from a full reset.
                let armed = self
                    .reset_armed
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(5));
                if self.reset_armed.is_some() && !armed {
                    self.reset_armed = None;
                }
                let label = if armed {
                    "Click again to reset"
                } else {
                    "Reset all"
                };
                if mini_button(ui, dark, label, true).clicked() {
                    if armed {
                        self.reset_all(ui.ctx());
                    } else {
                        self.reset_armed = Some(Instant::now());
                    }
                }
                if mini_button(ui, dark, "Quit", true).clicked() {
                    self.exit_app(ui.ctx());
                }
            });
        });
    }
}

impl App {
    /// Live view of what the app hears: is the hotkey held, what
    /// did the last press do, are the hooks receiving input. Lets a
    /// "nothing happens" be narrowed down at a glance.
    fn input_check_card(&mut self, ui: &mut Ui, dark: bool) {
        use std::sync::atomic::Ordering as O;
        let trigger = lock_read(&self.shared.profile).click.trigger;
        let held =
            crate::hotkey::TRIGGER_DOWN.load(O::Relaxed) || crate::hotkey::target_down(&trigger);
        let last = crate::hotkey::LAST_PRESS_MS.load(O::Relaxed);
        // Poll fast only while input is actually happening (a key
        // held, or a press in the last few seconds); an idle window
        // sleeps event-driven instead of repainting on a timer.
        let recent = last != 0 && crate::hotkey::monotonic_ms().saturating_sub(last) < 3_000;
        if held || recent {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        let outcome = crate::hotkey::PressOutcome::from_u8(
            crate::hotkey::LAST_PRESS_OUTCOME.load(O::Relaxed),
        );
        let last_text = if last == 0 {
            "no press yet".to_string()
        } else {
            let ago = crate::hotkey::monotonic_ms().saturating_sub(last) as f64 / 1000.0;
            format!("{ago:.1} s ago, {}", outcome.describe())
        };
        let hook_text = |n: u64| {
            if n == 0 {
                "no input seen yet".to_string()
            } else {
                format!("receiving ({} events)", group(n))
            }
        };
        let mouse = hook_text(crate::hotkey::MOUSE_HOOK_EVENTS.load(O::Relaxed));
        let keys = hook_text(crate::hotkey::KEY_HOOK_EVENTS.load(O::Relaxed));
        widgets::card(ui, dark, |ui| {
            ui.label(theme::caption("Input check", dark));
            ui.add_space(4.0);
            let line = |ui: &mut Ui, label: &str, value: &str, good: Option<bool>| {
                let color = match good {
                    Some(true) => theme::accent(dark),
                    Some(false) => theme::warn(dark),
                    None => theme::muted_text(dark),
                };
                row(ui, dark, label, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(value).size(11.5).color(color)).truncate(),
                    );
                });
            };
            line(
                ui,
                &format!("Hotkey ({})", trigger.label()),
                if held { "held now" } else { "not held" },
                Some(held).filter(|h| *h),
            );
            line(
                ui,
                "Last press",
                &last_text,
                match outcome {
                    crate::hotkey::PressOutcome::None => None,
                    crate::hotkey::PressOutcome::Started
                    | crate::hotkey::PressOutcome::Stopped
                    | crate::hotkey::PressOutcome::AlreadyRunning => Some(true),
                    _ => Some(false),
                },
            );
            line(ui, "Mouse", &mouse, None);
            line(ui, "Keyboard", &keys, None);
            ui.add_space(2.0);
            widgets::hint(
                ui,
                dark,
                "Hold your hotkey: \"held now\" should light up. If clicking still doesn't start, a screenshot of this card and the log in the settings folder show why.",
            );
        });
    }
}

// ---------------------------------------------------------------------------
// Small drawing helpers
// ---------------------------------------------------------------------------

/// Label on the left, controls pinned right, both on one centre line.
fn row(ui: &mut Ui, dark: bool, label: &str, add: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        egui::vec2(width, 34.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, 34.0));
            centered_text(
                ui,
                dark,
                theme::bold(label, 12.5).color(theme::strong_text(dark)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), add);
        },
    );
}

/// Text painted on the exact vertical centre of a 34 px row, so it
/// lines up with the fields beside it.
fn centered_text(ui: &mut Ui, dark: bool, text: RichText) {
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let (rect, _) = ui.allocate_exact_size(egui::vec2(galley.size().x, 34.0), egui::Sense::hover());
    let pos = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, theme::strong_text(dark));
}

/// A small muted joining word inside a row ("for", "from", "varies").
fn joiner(ui: &mut Ui, dark: bool, text: &str) {
    centered_text(
        ui,
        dark,
        RichText::new(text)
            .size(11.5)
            .color(theme::muted_text(dark)),
    );
}

/// A segmented control of a fixed width (for use inside a row).
fn seg_fixed<T: Copy + PartialEq>(
    ui: &mut Ui,
    dark: bool,
    id: Id,
    width: f32,
    options: &[(T, &str)],
    value: &mut T,
) -> bool {
    let width = width.min(ui.available_width());
    ui.allocate_ui_with_layout(
        egui::vec2(width, 30.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_width(width);
            widgets::segmented(ui, dark, id, options, value)
        },
    )
    .inner
}

fn mini_button(ui: &mut Ui, dark: bool, text: &str, enabled: bool) -> Response {
    let button = egui::Button::new(theme::bold(text, 11.5))
        .min_size(egui::vec2(0.0, 27.0))
        .corner_radius(theme::INNER_R)
        .fill(theme::field_fill(dark));
    let r = ui.add_enabled(enabled, button);
    if r.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    r
}

/// A credit button for the About card: a brand glyph + label on the
/// same field surface and metrics as `mini_button`.
fn credit_button(
    ui: &mut Ui,
    dark: bool,
    tex: &egui::TextureHandle,
    text: &str,
    tint: egui::Color32,
) -> Response {
    let image = egui::Image::new(egui::load::SizedTexture::new(
        tex.id(),
        egui::Vec2::splat(14.0),
    ))
    .tint(tint);
    let button = egui::Button::image_and_text(image, theme::bold(text, 11.5))
        .min_size(egui::vec2(0.0, 27.0))
        .corner_radius(theme::INNER_R)
        .fill(theme::field_fill(dark));
    let r = ui.add(button);
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    r
}

/// Footer credit-icon geometry: a 14 pt brand glyph and nothing
/// else — the name lives in the hover tooltip, like Airo's status
/// bar. The separator is the space between the two icons; the
/// group gap separates them from the version text.
const FOOTER_ICON: f32 = 14.0;
const FOOTER_ICON_SEP: f32 = 8.0;
const FOOTER_GROUP_GAP: f32 = 10.0;

/// One credit icon in the footer bar: the brand glyph painted
/// into an exact rect at the right end of the bar. Returns true
/// on a click.
fn footer_icon(
    ui: &mut Ui,
    tex: &egui::TextureHandle,
    tint: egui::Color32,
    name: &str,
    dark: bool,
) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(egui::Vec2::splat(FOOTER_ICON), egui::Sense::click());
    let enabled = ui.is_enabled();
    let hovered = enabled && response.hovered();
    let glyph_tint = if enabled {
        tint
    } else {
        theme::faint_text(dark)
    };
    if ui.is_rect_visible(rect) {
        ui.painter().image(
            tex.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            glyph_tint,
        );
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    let response = response.on_hover_text(name);
    response.clicked()
}

fn text_button(ui: &mut Ui, _dark: bool, text: &str, color: egui::Color32) -> Response {
    let r = ui.add(egui::Button::new(RichText::new(text).size(10.5).color(color)).frame(false));
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    r
}

fn drag_f64(
    ui: &mut Ui,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    speed: f64,
    suffix: &str,
    decimals: usize,
) -> Response {
    sized_field(
        ui,
        90.0,
        egui::DragValue::new(value)
            .range(range)
            .speed(speed)
            .max_decimals(decimals)
            .suffix(suffix),
    )
}

/// A field of a fixed width at the normal control height, so it shares
/// the row's centre line with the text beside it.
fn sized_field(ui: &mut Ui, width: f32, widget: impl egui::Widget) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.x = width;
        ui.add(widget)
    })
    .inner
}

fn coord(ui: &mut Ui, prefix: &str, v: &mut i32) -> Response {
    sized_field(
        ui,
        84.0,
        egui::DragValue::new(v)
            .range(-20_000..=20_000)
            .speed(1.0)
            .prefix(prefix),
    )
}

fn num_i32(
    ui: &mut Ui,
    dark: bool,
    label: &str,
    value: &mut i32,
    range: std::ops::RangeInclusive<i32>,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .size(11.5)
                .color(theme::muted_text(dark)),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_sized(
                [76.0, 22.0],
                egui::DragValue::new(value)
                    .range(range)
                    .speed(1.0)
                    .suffix(" px"),
            );
        });
    });
}

/// Drag sensitivity that scales with the value, so fine edits at low
/// speeds and fast sweeps at high speeds both feel right.
fn cps_drag_speed(cps: f64) -> f64 {
    (cps * 0.01).clamp(0.01, 5.0)
}

fn interval_drag_speed(ms: f64) -> f64 {
    (ms * 0.01).clamp(0.05, 1000.0)
}

fn dist_label(d: JitterDist) -> &'static str {
    match d {
        JitterDist::Off => "None",
        JitterDist::Uniform => "Even",
        JitterDist::Gaussian => "Bell curve",
        JitterDist::LogNormal => "Long tail",
    }
}

fn preset_matches(r: &RandomSettings, p: &Preset) -> bool {
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    // "Exact" is any setting with no variation, no breaks and no ramp.
    if p.dist == JitterDist::Off {
        return (r.distribution == JitterDist::Off || r.jitter_percent <= 0.0)
            && (r.pause_every_secs <= 0.0 || r.pause_for_ms <= 0.0)
            && r.ramp_secs <= 0.1
            && (r.burst_clicks == 0 || r.burst_pause_ms <= 0.0);
    }
    r.distribution == p.dist
        && near(r.jitter_percent, p.jitter)
        && near(r.pause_every_secs, p.pause_every)
        && near(r.pause_for_ms, p.pause_for)
        && near(r.ramp_secs, p.ramp)
        && near(r.ramp_start_pct, p.ramp_start)
        && r.burst_clicks == p.burst
        && near(r.burst_pause_ms, p.burst_rest)
}

fn apply_preset(r: &mut RandomSettings, p: &Preset) {
    r.distribution = p.dist;
    r.jitter_percent = p.jitter;
    r.pause_every_secs = p.pause_every;
    r.pause_for_ms = p.pause_for;
    r.ramp_secs = p.ramp;
    r.ramp_start_pct = p.ramp_start;
    r.burst_clicks = p.burst;
    r.burst_pause_ms = p.burst_rest;
}

fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn clock(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// "12.5 ms", "1.25 s", "2 min 5 s" — never more precision than useful.
fn fmt_ms(ms: f64) -> String {
    if ms < 10.0 {
        format!("{ms:.2} ms")
    } else if ms < 1000.0 {
        format!("{ms:.1} ms")
    } else if ms < 60_000.0 {
        format!("{:.2} s", ms / 1000.0)
    } else {
        let s = (ms / 1000.0).round() as u64;
        format!("{} min {} s", s / 60, s % 60)
    }
}

fn fmt_cps(cps: f64) -> String {
    if cps >= 100.0 {
        format!("{cps:.0}")
    } else if cps >= 10.0 {
        format!("{cps:.1}")
    } else {
        format!("{cps:.2}")
    }
}

fn open_config_folder() {
    if let Some(dir) = crate::config::config_path().parent() {
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("explorer").arg(dir).spawn();
        }
        #[cfg(not(windows))]
        {
            let _ = dir;
        }
    }
}

#[cfg(windows)]
fn cursor_pos() -> (i32, i32) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: Win32 FFI with a valid out-pointer; no references escape.
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

#[cfg(not(windows))]
fn cursor_pos() -> (i32, i32) {
    (0, 0)
}

// ---------------------------------------------------------------------------
// eframe App
// ---------------------------------------------------------------------------

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shared.request_exit();
        self.disarm_capture();
        engine::release_all_buttons(&self.shared);
        self.save_now();
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // logic() runs even while the window is hidden to the tray.
        self.poll_tray(ctx);
        if crate::system::SHOW_REQUESTED.swap(false, Ordering::SeqCst) {
            self.show_window(ctx);
        }
        let minimized_now = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if self.was_minimized && !minimized_now {
            self.window_visible = true;
        }
        self.was_minimized = minimized_now;
        if !self.window_visible || minimized_now {
            self.disarm_capture();
            self.pick = None;
        } else {
            self.poll_pick(ctx);
        }

        let running = self.shared.is_running();
        // The run-start edge for the CPS sparkline lives here,
        // not in draw(): while the window is hidden only
        // logic() runs, so a run stopped and started again in
        // the tray would otherwise inherit the previous run's
        // samples when the window comes back.
        if running && !self.was_running {
            self.cps_hist.clear();
        }
        self.was_running = running;
        if self.last_title_running != Some(running) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                if running {
                    "Klick · Clicking"
                } else {
                    "Klick"
                }
                .to_string(),
            ));
            self.last_title_running = Some(running);
        }

        if self.window_visible {
            let (minimized, rect) = ctx.input(|i| {
                let v = i.viewport();
                (v.minimized.unwrap_or(false), v.inner_rect)
            });
            if let Some(rect) = rect {
                if rect.width() > 100.0 && rect.height() > 100.0 && !minimized {
                    let now = (rect.width(), rect.height());
                    if now != self.last_window {
                        self.window_changed_at = Some(Instant::now());
                    }
                    self.last_window = now;
                    self.saw_full_size = true;
                }
                // Persist a resized window once it has settled for 1 s,
                // so the size survives a Windows shutdown with the app
                // in the tray, which exit-time saving would never reach.
                if self
                    .window_changed_at
                    .is_some_and(|t| t.elapsed() > Duration::from_secs(1))
                {
                    self.window_changed_at = None;
                    if self.last_window != self.saved_window {
                        self.saved_window = self.last_window;
                        self.mark_dirty();
                    }
                } else if self.window_changed_at.is_some() {
                    ctx.request_repaint_after(Duration::from_millis(1100));
                }
            }
            let to_tray = lock_read(&self.shared.config).app.minimize_button_to_tray;
            if to_tray && self.tray.is_some() && self.saw_full_size && minimized {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.window_visible = false;
            } else if minimized {
                self.window_visible = false;
            }
        } else if running {
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        if self.shared.exit_requested() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        if !self.maybe_save() && self.shared.dirty.load(Ordering::SeqCst) {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl App {
    /// One frame of the whole window.
    pub fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();

        if self.shared.is_running() || self.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let capture_was_active = self.capture.is_some();
        self.poll_capture(&ctx);
        // The gate covers both modes that take input over (see
        // notice_banner): a capture, whose answering press must
        // not reach the controls in the same frame, and a
        // point-pick countdown, whose landing write forces the
        // position mode and must not stomp edits made under it
        // (a mode switch, a route Clear) while it runs. The
        // banner's Cancel stays outside the gated areas and
        // stays live for both.
        self.capture_blocks_input =
            capture_was_active || self.capture.is_some() || self.pick.is_some();
        self.sample_cps();
        crate::hotkey::set_ui_text_focus(ctx.egui_wants_keyboard_input());

        let mut app_cfg = lock_read(&self.shared.config).app.clone();
        let app_before = app_cfg.clone();
        // Draw from the LIVE profile, never from the config file.
        let mut profile = lock_read(&self.shared.profile).clone();
        let profile_before = profile.clone();
        let dark = app_cfg.dark_theme;

        if ctx.input(|i| i.viewport().close_requested()) {
            let to_tray = app_cfg.minimize_to_tray_on_close;
            if close_decision(self.shared.exit_requested(), to_tray) == CloseDecision::CancelAndHide
                && self.tray.is_some()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.window_visible = false;
            }
        }

        egui::Panel::top("kc_header")
            .frame(
                egui::Frame::NONE
                    .fill(theme::body_fill(dark))
                    .inner_margin(egui::Margin {
                        left: 14,
                        right: 14,
                        top: 10,
                        bottom: 6,
                    }),
            )
            .show(ui, |ui| {
                self.header(ui, dark);
                ui.add_space(8.0);
                // The tab strip is gated by the capture snapshot
                // like the tab bodies below: a press answering a
                // capture must not also switch tabs in the same
                // frame. (The notice banner's Cancel button stays
                // live on purpose — it is the capture's way out.)
                let tab_changed = ui
                    .add_enabled_ui(!self.capture_blocks_input, |ui| {
                        widgets::segmented(
                            ui,
                            dark,
                            Id::unique("kc_tabs"),
                            &Tab::ALL,
                            &mut self.tab,
                        )
                    })
                    .inner;
                if tab_changed {
                    self.scroll_reset = true;
                    self.reset_armed = None;
                }
            });

        egui::Panel::bottom("kc_footer")
            .frame(
                egui::Frame::NONE
                    .fill(theme::body_fill(dark))
                    .inner_margin(egui::Margin::symmetric(14, 6)),
            )
            .show(ui, |ui| self.footer(ui, dark));

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(theme::body_fill(dark))
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| {
                self.notice_banner(ui, dark);
                if let Some((msg, at)) = self.toast.clone() {
                    if at.elapsed() < Duration::from_secs(4) && !self.busy() {
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(msg).size(11.5).color(theme::accent(dark)));
                        });
                        ui.add_space(6.0);
                        ctx.request_repaint_after(Duration::from_millis(250));
                    } else if at.elapsed() >= Duration::from_secs(4) {
                        self.toast = None;
                    }
                }
                let mut area = egui::ScrollArea::vertical()
                    .id_salt(("kc_scroll", self.tab))
                    .auto_shrink([false, false]);
                if self.scroll_reset {
                    area = area.vertical_scroll_offset(0.0);
                }
                area.show(ui, |ui| {
                    ui.add_enabled_ui(!self.capture_blocks_input, |ui| match self.tab {
                        Tab::Clicker => self.tab_clicker(ui, dark, &mut profile, &mut app_cfg),
                        Tab::Advanced => self.tab_advanced(ui, dark, &mut profile),
                        Tab::Settings => self.tab_settings(ui, dark, &mut app_cfg),
                    });
                    ui.add_space(10.0);
                });
            });
        self.scroll_reset = false;

        // Write back only edits made in THIS frame (a capture or pick
        // writes the live profile directly and must not be undone).
        if profile != profile_before {
            profile.clamp();
            *lock_write(&self.shared.profile) = profile;
            self.shared.bump_profile_version();
            self.mark_dirty();
        }

        if app_cfg != app_before {
            lock_write(&self.shared.config).app = app_cfg.clone();
            self.apply_app_settings(&ctx, &app_cfg);
            self.mark_dirty();
        }

        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_formats() {
        assert_eq!(group(1234567), "1,234,567");
        assert_eq!(group(12), "12");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(clock(65.0), "01:05");
        assert_eq!(fmt_ms(5.0), "5.00 ms");
        assert_eq!(fmt_ms(50.0), "50.0 ms");
        assert_eq!(fmt_ms(1500.0), "1.50 s");
        assert_eq!(fmt_cps(12.34), "12.3");
    }

    #[test]
    fn exact_preset_matches_any_zero_variation() {
        let mut r = RandomSettings::default();
        apply_preset(&mut r, &PRESETS[0]);
        assert!(preset_matches(&r, &PRESETS[0]));
        r.distribution = JitterDist::Gaussian; // still 0 %
        assert!(preset_matches(&r, &PRESETS[0]));
        r.jitter_percent = 3.0;
        assert!(!preset_matches(&r, &PRESETS[0]));
    }
}
