//! Klick — the whole window.
//!
//! Three tabs, one system (remastered round 3):
//! **Clicker** is a run deck — speed as the hero number, START under
//! it, live stats and the test pad in the same panel; what is pressed,
//! where and when to stop sit in a quiet setup panel beside it.
//! **Advanced** (humanizer, pauses, press timing, pointer extras) and
//! **Settings** (appearance, tray, safety, system) use the same two
//! glass panels. Narrow windows stack the panels into one column.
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
    PressTarget, Profile,
};
use crate::engine;
use crate::state::{close_decision, lock_mutex, lock_read, lock_write, CloseDecision, SharedState};
use crate::tray::{Tray, TrayCommand};
use egui::{Align, Id, Layout, Response, RichText, Ui};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Default inner size in logical points.
pub const DEFAULT_W: f32 = 960.0;
pub const DEFAULT_H: f32 = 660.0;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Set by `main` when launched with `--tray` (Start with Windows).
pub static LAUNCH_TO_TRAY: AtomicBool = AtomicBool::new(false);

const PICK_DELAY: Duration = Duration::from_secs(3);

/// Two panels side by side only when the content area is at least
/// this wide (window ~912). Below it the panels stack: at the old
/// 760 the right panel's rows (limits, route, armed About buttons)
/// no longer fit and labels slid under their fields.
const TWO_COL_MIN: f32 = 880.0;

/// The one panel split every tab shares, so the divider sits in the
/// same place on Clicker, Advanced and Settings.
fn panel_split(avail_w: f32) -> (f32, f32) {
    let gap = theme::card_gap();
    let left = ((avail_w - gap) * 0.545).floor();
    (left, avail_w - gap - left)
}

/// `add_enabled_ui` without the stacked dimming: nesting it inside
/// an already-disabled ui multiplies the disabled opacity again
/// (capture gate over running lock over a limits field washed the
/// selected segment out). Already disabled means already gated.
fn enabled_ui<R>(ui: &mut Ui, enabled: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    if enabled || !ui.is_enabled() {
        add(ui)
    } else {
        ui.add_enabled_ui(false, add).inner
    }
}

/// A widget rect in physical screen pixels. egui rects and the
/// viewport inner rect are in points; the hook point and
/// `cursor_pos()` are physical pixels, so at any scaling other
/// than 100% the two must be converted or the pad/Cancel
/// hit-tests land in the wrong place.
fn screen_rect_px(ctx: &egui::Context, rect: egui::Rect) -> egui::Rect {
    let origin = ctx
        .input(|i| i.viewport().inner_rect)
        .map(|r| r.min)
        .unwrap_or(egui::Pos2::ZERO);
    let ppp = ctx.pixels_per_point();
    let r = rect.translate(origin.to_vec2());
    egui::Rect::from_min_max(r.min * ppp, r.max * ppp)
}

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

/// How soon the next frame must happen for time-based text on
/// screen to stay honest without mouse movement, or `None` when
/// nothing visible ages (the window then sleeps event-driven).
///
/// One central rule, armed from both `logic()` and `draw()`:
/// egui only repaints on input or a scheduled wake, so every
/// age/elapsed/countdown/expiry readout needs a timer behind
/// it. The Input check age is shown to a tenth of a second, so
/// it ticks at 100 ms like the running stats — the old 1 s
/// timer left it visibly frozen between mouse moves. Capture
/// and pick polling keep their faster 16 ms cadence.
#[derive(Debug, Clone, Copy, Default)]
struct LiveText {
    window_visible: bool,
    running: bool,
    busy: bool,
    toast_active: bool,
    reset_armed: bool,
    settings_tab: bool,
    last_press_seen: bool,
    trigger_held: bool,
}

fn live_repaint_interval(live: LiveText) -> Option<Duration> {
    if !live.window_visible {
        return None;
    }
    if live.busy {
        return Some(Duration::from_millis(16));
    }
    if live.running
        || live.toast_active
        || live.reset_armed
        || (live.settings_tab && (live.last_press_seen || live.trigger_held))
    {
        return Some(Duration::from_millis(100));
    }
    None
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
/// Two-panel layout parameters for one tab: measurement slots,
/// the fixed base height the stretch cap anchors to, how far the
/// panels may stretch before centring instead, and the estimated
/// row-gap count the extra height spreads through.
struct PanelLayout {
    slots: (usize, usize),
    base_natural: f32,
    max_stretch: f32,
    est_gaps: (f32, f32),
    /// Fraction of each panel's flex extra distributed through
    /// row-gap stretch; the rest is explicit space the panel
    /// closure inserts and reports back. Shares plus explicit
    /// fractions sum to 1, so the extra height is distributed
    /// exactly once — never amplified.
    spacing_share: (f32, f32),
}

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
    /// Banner Cancel button rect in screen coords (last frame),
    /// so a Left click on it during trigger capture cancels
    /// instead of answering the capture with Left click.
    notice_cancel_rect: Option<egui::Rect>,
    notice_cancel_focused: bool,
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
    cps_hist: std::collections::VecDeque<f32>,
    /// Target the sparkline samples were judged against
    /// (presses/sec), frozen when the run ends.
    cps_hist_target: f32,
    prev_run_clicks: u64,
    last_sample: Instant,
    was_running: bool,
    start_with_windows: bool,
    reset_armed: Option<Instant>,
    scroll_offset_override: Option<f32>,
    /// Last frame's scroll geometry: (content height, viewport
    /// height, clamped offset). The resize regression tests read
    /// it to prove a fitting tab never keeps a scrollbar or a
    /// stale offset after the window changes size.
    last_scroll: (f32, f32, f32),
    /// Click test pad: recent click times seen inside the pad.
    pad_clicks: std::collections::VecDeque<Instant>,
    pad_total: u64,
    /// Window size last written to the settings file.
    saved_window: (f32, f32),
    /// Measured natural content height per layout slot (two
    /// panels x three tabs, then single-column x three): the
    /// height the content takes with no flex distribution.
    /// Flex extra is panel height minus this, computed fresh
    /// every frame; the measurement itself subtracts the
    /// applied distribution, so it stays true at any size.
    /// Estimates seed frame 1; measurement corrects them on
    /// frame 2.
    panel_natural: [f32; 9],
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
        let icon_tex = ctx.load_texture(
            "klick-icon",
            icon_img,
            egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)),
        );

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
        #[cfg(windows)]
        if tray.is_none() {
            // Never silent: without a tray, close/minimize-to-tray
            // degrade to quit/minimize while Settings still
            // promises tray behaviour.
            crate::diag::log("Klick: tray icon could not be created");
            shared.set_startup_warning(
                "The tray icon could not be created, so close and minimize will not hide Klick to the tray."
                    .to_string(),
            );
        }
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
            notice_cancel_rect: None,
            notice_cancel_focused: false,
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
            cps_hist: std::collections::VecDeque::new(),
            cps_hist_target: 0.0,
            prev_run_clicks: 0,
            last_sample: Instant::now(),
            was_running: false,
            start_with_windows: crate::startup::is_start_with_windows(),
            reset_armed: None,
            scroll_offset_override: Some(0.0),
            last_scroll: (0.0, 0.0, 0.0),
            pad_clicks: std::collections::VecDeque::new(),
            pad_total: 0,
            saved_window: (0.0, 0.0),
            panel_natural: [
                511.0, 490.0, 400.0, 390.0, 470.0, 480.0, 1050.0, 820.0, 1010.0,
            ],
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
        // A fresh edit deserves one more save attempt, but
        // resetting the failure count to zero let a persistently
        // failing save retry (and re-log) every 500 ms forever
        // while editing. Cap the reset so the retry budget and
        // the final "could not be saved" message still settle.
        self.save_failures = self.save_failures.min(4);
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
        crate::hotkey::set_pick_active(false);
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
        crate::hotkey::set_pick_active(false);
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
        // The emergency chord is never a capture answer: it
        // stops runs, it does not become the trigger/target.
        // Keep listening (the chord's own latch already fired).
        // Modifiers come from the hook latches, not egui: egui
        // only sees keys while focused, so an unfocused chord
        // used to answer the capture as plain F12.
        if matches!(target, Some(PressTarget::Key { key: 0x7B }))
            && (ctx.input(|i| i.modifiers.ctrl && i.modifiers.shift)
                || crate::hotkey::emergency_modifiers_held())
        {
            return;
        }
        // A Left click on the banner's Cancel button cancels;
        // without this it answered trigger capture as Left
        // click (or the Hold-mode toast) and never cancelled.
        // Same for Space/Enter while Cancel has keyboard focus.
        let cancel_press = match target {
            Some(PressTarget::Mouse(ClickButton::Left)) => {
                let (cx, cy) = cursor_pos();
                self.notice_cancel_rect
                    .is_some_and(|r| r.contains(egui::pos2(cx as f32, cy as f32)))
            }
            Some(PressTarget::Key { key: 0x20 | 0x0D }) => self.notice_cancel_focused,
            _ => false,
        };
        if cancel_press {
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
        crate::hotkey::clear_escape_press();
        crate::hotkey::set_pick_active(true);
        self.pick = Some((kind, Instant::now() + PICK_DELAY));
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn poll_pick(&mut self, ctx: &egui::Context) {
        let Some((kind, deadline)) = self.pick else {
            return;
        };
        // Belt and braces with the hotkey pick gate: never land
        // a pick into a running profile.
        if self.shared.is_running() {
            self.pick = None;
            crate::hotkey::set_pick_active(false);
            self.say("Pick cancelled.");
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || crate::hotkey::poll_escape_press() {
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
                    crate::hotkey::clear_escape_press();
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
        // Defaults include Start with Windows OFF: unregister
        // it, or the toast lies while sign-in launch stays.
        if crate::startup::set_start_with_windows(false) {
            self.start_with_windows = false;
        } else {
            self.start_with_windows = crate::startup::is_start_with_windows();
        }
        lock_mutex(&self.shared.stats).last_run = None;
        *lock_write(&self.shared.auto_stop_reason) = None;
        // Stale run warnings must not survive a full reset.
        self.shared.admin_blocked.store(false, Ordering::SeqCst);
        self.shared.send_failures.store(0, Ordering::SeqCst);
        self.save_error = None;
        self.save_failures = 0;
        self.cps_hist.clear();
        self.cps_hist_target = 0.0;
        self.pad_clicks.clear();
        self.pad_total = 0;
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
        // Stop->restart between logic() frames: the click
        // counter resetting is the run boundary the frame
        // edge detector can miss.
        let clicks_now = lock_mutex(&self.shared.stats).run_clicks;
        if clicks_now < self.prev_run_clicks {
            self.cps_hist.clear();
        }
        self.prev_run_clicks = clicks_now;
        let cps = lock_mutex(&self.shared.stats).cps() as f32;
        self.cps_hist.push_back(cps);
        if self.cps_hist.len() > 64 {
            self.cps_hist.pop_front();
        }
    }

    fn busy(&self) -> bool {
        self.capture.is_some() || self.pick.is_some()
    }

    /// Arm the timed wake behind every time-based readout (see
    /// `live_repaint_interval`). Called from `logic()` — which
    /// runs on every wake, including logic-only passes — and
    /// from `draw()`, so the timer is re-armed after every
    /// paint and can never be lost to a pass that did not draw.
    fn schedule_live_repaint(&self, ctx: &egui::Context) {
        let trigger = lock_read(&self.shared.profile).click.trigger;
        let live = LiveText {
            window_visible: self.window_visible && !self.was_minimized,
            running: self.shared.is_running(),
            busy: self.busy(),
            toast_active: self
                .toast
                .as_ref()
                .is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(4)),
            reset_armed: self.reset_armed.is_some(),
            settings_tab: self.tab == Tab::Settings,
            last_press_seen: crate::hotkey::LAST_PRESS_MS.load(Ordering::Relaxed) != 0,
            trigger_held: crate::hotkey::TRIGGER_DOWN.load(Ordering::Relaxed)
                || crate::hotkey::target_down(&trigger),
        };
        let interval = live_repaint_interval(live);
        if let Some(interval) = interval {
            ctx.request_repaint_after(interval);
        }
        // Independent watchdog: egui's delayed repaint can be
        // dropped inside egui/eframe, which froze the Input
        // check age until the mouse moved. The watchdog wakes
        // the UI through the immediate path at the same tick.
        crate::state::arm_ui_tick(interval);
    }

    // ------------------------------------------------------------------
    // Chrome
    // ------------------------------------------------------------------

    fn header(&mut self, ui: &mut Ui, dark: bool) {
        // Folio title bar: mark + wordmark left (wordmark hides
        // first when narrow), the tab switch as Folio's view pill
        // dead centre, status chip right. One 32-tall row.
        let running = self.shared.is_running();
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 36.0), egui::Sense::hover());
        let painter = ui.painter().clone();
        let logo = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.center().y - 13.0),
            egui::Vec2::splat(26.0),
        );
        painter.image(
            self.icon_tex.id(),
            logo,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        if width >= 600.0 {
            painter.text(
                egui::pos2(rect.left() + 36.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                "Klick",
                egui::FontId::new(15.0, egui::FontFamily::Name("bold".into())),
                theme::strong_text(dark),
            );
        }
        // Pill dead centre, as wide as the logo (left) and status
        // chip (right) allow: at 380 the old fixed 180 squeezed the
        // three labels into each other.
        let status_text = if running { "Clicking" } else { "Ready" };
        let status_w = painter
            .layout_no_wrap(
                status_text.to_string(),
                egui::FontId::new(11.0, egui::FontFamily::Name("bold".into())),
                theme::muted_text(dark),
            )
            .size()
            .x
            + 34.0;
        let left_reserve = if width >= 600.0 { 92.0 } else { 36.0 };
        let max_pill = 2.0 * (width / 2.0 - left_reserve).min(width / 2.0 - status_w - 10.0);
        let pill_w = (width * 0.42).clamp(210.0, 336.0).min(max_pill.max(150.0));
        let pill = egui::Rect::from_center_size(rect.center(), egui::vec2(pill_w, 34.0));
        let mut tab_ui = ui.new_child(egui::UiBuilder::new().max_rect(pill));
        // The tab strip is gated by the capture snapshot like the
        // tab bodies: a press answering a capture must not also
        // switch tabs in the same frame.
        let tab_changed = enabled_ui(&mut tab_ui, !self.capture_blocks_input, |ui| {
            widgets::segmented(ui, dark, Id::unique("kc_tabs"), &Tab::ALL, &mut self.tab)
        });
        if tab_changed {
            self.scroll_offset_override = Some(0.0);
            self.reset_armed = None;
        }
        let pill_r = egui::Rect::from_min_size(
            egui::pos2(rect.right() - status_w, rect.center().y - 14.0),
            egui::vec2(status_w, 28.0),
        );
        let mut status_ui = ui.new_child(egui::UiBuilder::new().max_rect(pill_r));
        widgets::status_pill(&mut status_ui, dark, running, status_text);
    }

    fn footer(&self, ui: &mut Ui, dark: bool) {
        // The row's gaps are placed by hand so the right-hand
        // group packs exactly: the layout's item spacing is read
        // once, then switched off. The left text truncates to the
        // space before the icons + version (full text on hover) —
        // it used to paint straight over them at 440/380.
        let gap = ui.spacing().item_spacing.x;
        let width = ui.available_width();
        let version = format!("v{VERSION}");
        let version_w = ui
            .painter()
            .layout_no_wrap(
                version.clone(),
                egui::FontId::new(10.5, egui::FontFamily::Proportional),
                theme::faint_text(dark),
            )
            .size()
            .x;
        // icons (30 hit tile each) + sep + group gap + version
        let right_w = 30.0 + FOOTER_ICON_SEP + 30.0 + FOOTER_GROUP_GAP + version_w;
        let left_w = (width - right_w - 12.0).max(60.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let conflict = lock_read(&self.shared.hotkey_conflict).is_some();
            let mut warn_parts: Vec<String> = Vec::new();
            if conflict {
                warn_parts.push("Emergency stop key is taken by another app".to_string());
            }
            if let Some(err) = &self.save_error {
                warn_parts.push(err.clone());
            }
            // Startup warnings (engine/hotkey spawn failure)
            // must be visible on every tab, not only Settings:
            // a dead engine otherwise looks like a live run
            // with zero clicks.
            if let Some(warning) = lock_read(&self.shared.startup_warning).clone() {
                warn_parts.push(warning);
            }
            if warn_parts.is_empty() {
                ui.allocate_ui_with_layout(
                    egui::vec2(left_w, 30.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.label(
                            RichText::new("Emergency stop")
                                .size(11.5)
                                .color(theme::faint_text(dark)),
                        );
                        ui.label(
                            theme::bold("Ctrl + Shift + F12", 11.5).color(theme::muted_text(dark)),
                        );
                    },
                );
            } else {
                let full = warn_parts.join("  ·  ");
                let resp = ui.allocate_ui_with_layout(
                    egui::vec2(left_w, 30.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(full.clone())
                                    .size(11.5)
                                    .color(theme::warn(dark)),
                            )
                            .truncate(),
                        )
                    },
                );
                resp.inner.on_hover_text(full);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(
                    RichText::new(version)
                        .size(10.5)
                        .color(theme::faint_text(dark)),
                );
                ui.add_space(FOOTER_GROUP_GAP);
                enabled_ui(ui, !self.capture_blocks_input, |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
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
                        telegram_tint(dark),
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
    fn notice_banner(&mut self, ctx: &egui::Context, dark: bool, window_w: f32) {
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
            format!(
                "{} \u{b7} saving in {secs} s \u{b7} now at {x}, {y}",
                kind.lead()
            )
        } else {
            self.notice_cancel_rect = None;
            self.notice_cancel_focused = false;
            return;
        };
        // Foreground overlay, not layout: as a layout strip it
        // shrank the panels, forced a scrollbar at the default
        // size and moved START. The banner floats below the
        // header; Cancel stays live above the gated body.
        let mut cancel = false;
        egui::Area::new(Id::unique("kc_notice"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 66.0))
            .show(ctx, |ui| {
                ui.set_width((window_w - 32.0).clamp(200.0, 760.0));
                egui::Frame::new()
                    .fill(theme::accent_soft(dark))
                    .stroke(egui::Stroke::new(
                        1.0,
                        theme::accent2(dark).gamma_multiply(0.55),
                    ))
                    .corner_radius(16.0)
                    .shadow(theme::panel_shadow(dark))
                    .inner_margin(egui::Margin::symmetric(18, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let text_w = (ui.available_width() - 80.0).max(80.0);
                            ui.vertical(|ui| {
                                ui.set_max_width(text_w);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(text)
                                            .size(12.0)
                                            .color(theme::strong_text(dark)),
                                    )
                                    .wrap(),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let resp = mini_button(ui, dark, "Cancel", true);
                                // Screen rect (physical px) for
                                // poll_capture's cancel-press check.
                                self.notice_cancel_rect = Some(screen_rect_px(ui.ctx(), resp.rect));
                                self.notice_cancel_focused = resp.has_focus();
                                if resp.clicked() {
                                    cancel = true;
                                }
                            });
                        });
                    });
            });
        if cancel {
            self.pick = None;
            crate::hotkey::set_pick_active(false);
            self.disarm_capture();
            self.say("Nothing changed.");
        }
    }

    // ------------------------------------------------------------------
    // Clicker tab
    // ------------------------------------------------------------------

    /// Extra height a layout slot may distribute this frame:
    /// panel height minus the slot's measured natural content
    /// height. A pure function of the CURRENT height and the
    /// measured natural — nothing is carried across resizes.
    ///
    /// The 0.3.0 version carried the extra forward by the
    /// height delta and corrected it by the drawn-height error,
    /// skipping the correction when the panel overflowed by
    /// more than 72pt. A small -> big drag therefore locked
    /// the extra at a huge value: content grew with the window,
    /// overflowed at every size, and the scrollbar never left.
    fn flex_extra(&self, slot: usize, height: f32) -> f32 {
        // Signed: a panel a few points too tall tightens its
        // gaps instead of scrolling; the clamp keeps a
        // genuinely overflowing panel (Route points, banners)
        // scrolling with near-normal gaps.
        (height - self.panel_natural[slot]).clamp(-64.0, 460.0)
    }

    /// Single-column variant: only tighten when the stack is
    /// close to fitting; a stack far taller than the window
    /// keeps its normal gaps and scrolls.
    fn flex_extra_single(&self, slot: usize, height: f32) -> f32 {
        let extra = self.flex_extra(slot, height);
        if extra < -36.0 {
            // Ease back to normal gaps as overflow grows instead
            // of jumping gap 6 -> 16 at the -36 boundary.
            -30.0 + ((-extra - 36.0) * 0.5).min(30.0)
        } else {
            extra
        }
    }

    /// Record a slot's natural content height from what was
    /// drawn: drawn minus the flex distribution that was
    /// applied to it. The distribution is accounted exactly
    /// (explicit space reported by the closure, row-gap stretch
    /// by estimate), so the measurement is valid at any size —
    /// including mid-drag and while overflowing, the two cases
    /// the old feedback loop could not recover from.
    fn flex_record(&mut self, ui: &Ui, slot: usize, y0: f32, y1: f32, applied: f32) {
        let drawn = y1 - y0;
        if drawn <= 0.0 {
            return;
        }
        let natural = (drawn - applied).clamp(80.0, 4000.0);
        if (natural - self.panel_natural[slot]).abs() > 0.75 {
            self.panel_natural[slot] = natural;
            ui.ctx().request_repaint();
        }
    }

    /// The two full-height glass panels every tab shares in a wide
    /// window. Panels fill the body height exactly (no trailing
    /// space, no phantom scroll); each closure receives its panel's
    /// flex extra and reports the explicit space it inserted, so
    /// the natural-height measurement can subtract it exactly.
    fn two_panels<D>(
        &mut self,
        ui: &mut Ui,
        dark: bool,
        layout: PanelLayout,
        data: &mut D,
        left: impl FnOnce(&mut Self, &mut Ui, f32, &mut D) -> (f32, Option<f32>),
        right: impl FnOnce(&mut Self, &mut Ui, f32, &mut D) -> (f32, Option<f32>),
    ) {
        let avail = ui.available_size();
        let gap = theme::card_gap();
        // Cap the content width so a maximized window centres the
        // panels instead of stretching every row full-width.
        let content_w = avail.x.min(1180.0);
        let x_offset = ((avail.x - content_w) / 2.0).max(0.0);
        let (left_w, right_w) = panel_split(content_w);
        // Panel inner height: body height minus the panel's own
        // vertical padding (18 top + 18 bottom in widgets::panel),
        // capped so a very tall window centres the panels instead
        // of stretching them into voids. Extra height is spread
        // through every row gap (item spacing), never pooled in
        // one empty band.
        // The cap is anchored to a fixed base height, never to
        // the measured naturals: feeding measurement back into
        // the cap made the panel height oscillate frame to frame.
        // The panel also never exceeds the body height, so
        // nothing can slide beneath the footer.
        let inner_h = (avail.y - 44.0)
            .min(layout.base_natural + layout.max_stretch)
            .max(0.0);
        let panel_h = inner_h + 36.0;
        if avail.y > panel_h {
            ui.add_space((avail.y - panel_h) / 2.0);
        }
        let extras = (
            self.flex_extra(layout.slots.0, inner_h),
            self.flex_extra(layout.slots.1, inner_h),
        );
        let stretch = (
            (extras.0 * layout.spacing_share.0 / layout.est_gaps.0).clamp(-3.0, 44.0),
            (extras.1 * layout.spacing_share.1 / layout.est_gaps.1).clamp(-3.0, 44.0),
        );
        let mut spans = [(0.0, 0.0, 0.0), (0.0, 0.0, 0.0)];
        ui.horizontal_top(|ui| {
            let data = &mut *data;
            ui.spacing_mut().item_spacing.x = 0.0;
            if x_offset > 0.0 {
                ui.add_space(x_offset);
            }
            ui.allocate_ui_with_layout(
                egui::vec2(left_w, panel_h),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(left_w);
                    spans[0] = widgets::panel(ui, dark, Some(inner_h), |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0 + stretch.0;
                        let y0 = ui.cursor().top();
                        let (distributed, measure_y1) = left(self, ui, extras.0, data);
                        (
                            y0,
                            measure_y1.unwrap_or_else(|| ui.cursor().top()),
                            distributed,
                        )
                    });
                },
            );
            ui.add_space(gap);
            ui.allocate_ui_with_layout(
                egui::vec2(right_w, panel_h),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(right_w);
                    spans[1] = widgets::panel(ui, dark, Some(inner_h), |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0 + stretch.1;
                        let y0 = ui.cursor().top();
                        let (distributed, measure_y1) = right(self, ui, extras.1, data);
                        (
                            y0,
                            measure_y1.unwrap_or_else(|| ui.cursor().top()),
                            distributed,
                        )
                    });
                },
            );
        });
        self.flex_record(
            ui,
            layout.slots.0,
            spans[0].0,
            spans[0].1,
            stretch.0 * layout.est_gaps.0 + spans[0].2,
        );
        self.flex_record(
            ui,
            layout.slots.1,
            spans[1].0,
            spans[1].1,
            stretch.1 * layout.est_gaps.1 + spans[1].2,
        );
    }

    fn tab_clicker(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, app: &mut AppSettings) {
        // Settings are locked during a run: with Left click at the
        // cursor, a run over this window would otherwise click its own
        // presets and switches.
        let running = self.shared.is_running();
        if ui.available_width() >= TWO_COL_MIN {
            // Wide window: the run deck (speed, START, live stats,
            // test pad — the 95% path in one panel) beside the quiet
            // setup panel (what, where, when to stop).
            self.two_panels(
                ui,
                dark,
                PanelLayout {
                    slots: (0, 1),
                    base_natural: 490.0,
                    max_stretch: 360.0,
                    est_gaps: (11.0, 13.0),
                    spacing_share: (0.671, 1.0),
                },
                &mut (p, app),
                |app_self, ui, extra, (p, app)| {
                    // Tall window: the pad grows into a bigger
                    // target, the rest spreads over the two gaps.
                    // Fractions of the extra, normalized with
                    // the spacing share (0.671) to sum to 1:
                    // pad 0.168 + two gaps 0.0805 each. Same
                    // proportions the approved look converged
                    // to, now exact by construction.
                    let pad_grow = (extra * 0.168).clamp(-10.0, 64.0);
                    let gap = (extra * 0.0805).clamp(-6.0, 32.0);
                    enabled_ui(ui, !running, |ui| {
                        app_self.speed_card(ui, dark, p, app, true);
                    });
                    ui.add_space(14.0 + gap);
                    app_self.hero_card(ui, dark, p, true);
                    ui.add_space(12.0 + gap);
                    app_self.test_pad(ui, dark, p.click.target, 58.0 + pad_grow);
                    // Warnings sit below the pad, as in one column.
                    // Measure only to the pad's bottom: warnings
                    // below it must never move the pad, so they
                    // overflow into scroll instead of shrinking
                    // the flex gaps above it.
                    let pad_bottom = app_self.pad_rect.map(|r| r.bottom());
                    app_self.admin_banner(ui, dark);
                    app_self.run_warnings(ui, dark);
                    (pad_grow + 2.0 * gap, pad_bottom)
                },
                |app_self, ui, _extra, (p, _app)| {
                    enabled_ui(ui, !running, |ui| {
                        app_self.click_card(ui, dark, p, true);
                        widgets::divider(ui, dark);
                        app_self.position_card(ui, dark, p, true);
                        widgets::divider(ui, dark);
                        app_self.limits_card(ui, dark, p, true);
                    });
                    (0.0, None)
                },
            );
            return;
        }
        // Narrow window: the deck stacks over the setup cards. A
        // tall narrow window spreads its extra height over the
        // gaps between cards instead of pooling it at the bottom.
        let height = ui.available_height();
        let extra = self.flex_extra_single(6, height);
        let gap = (theme::card_gap() + extra / 3.0).clamp(6.0, 32.0);
        let y0 = ui.cursor().top();
        widgets::card(ui, dark, |ui| {
            enabled_ui(ui, !running, |ui| {
                self.speed_card(ui, dark, p, app, true);
            });
            ui.add_space(14.0);
            self.hero_card(ui, dark, p, true);
            ui.add_space(12.0);
            self.test_pad(ui, dark, p.click.target, 58.0);
            self.admin_banner(ui, dark);
            self.run_warnings(ui, dark);
        });
        enabled_ui(ui, !running, |ui| {
            ui.add_space(gap);
            self.click_card(ui, dark, p, false);
            ui.add_space(gap);
            self.position_card(ui, dark, p, false);
            ui.add_space(gap);
            self.limits_card(ui, dark, p, false);
        });
        let y1 = ui.cursor().top();
        self.flex_record(ui, 6, y0, y1, 3.0 * (gap - theme::card_gap()));
    }

    /// Windows drops input into apps that run as administrator unless
    /// the clicker is elevated too. Say so, with the fix one click away.
    fn admin_banner(&mut self, ui: &mut Ui, dark: bool) {
        if crate::system::is_elevated() {
            return;
        }
        // Only the proven admin block gets this banner; plain
        // send failures get run_warnings' conditional wording.
        // Showing both duplicated the message and asserted a
        // cause that may not be the real one.
        let blocked = self.shared.admin_blocked.load(Ordering::SeqCst);
        if !blocked {
            return;
        }
        let mut restart = false;
        egui::Frame::new()
            .fill(theme::raised_fill(dark))
            .stroke(egui::Stroke::new(1.0, theme::warn(dark).gamma_multiply(0.6)))
            .corner_radius(16.0)
            .inner_margin(egui::Margin::symmetric(18, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(theme::bold("Windows is blocking the clicks", 13.0).color(theme::warn(dark)));
                ui.add_space(2.0);
                widgets::hint(
                    ui,
                    dark,
                    "The app you're clicking in runs as administrator, so it ignores input from normal apps. Restart Klick as administrator to fix it.",
                );
                ui.add_space(8.0);
                if mini_button(ui, dark, "Restart as administrator", true).clicked() {
                    restart = true;
                }
            });
        ui.add_space(theme::card_gap());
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
    fn test_pad(&mut self, ui: &mut Ui, dark: bool, target: PressTarget, height: f32) {
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::click(),
        );
        self.pad_rect = Some(rect);
        crate::hotkey::set_pad_rect(screen_rect_px(ui.ctx(), rect));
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
            egui::CornerRadius::same(16),
            if hot {
                theme::accent_soft(dark)
            } else if resp.hovered() && ui.is_enabled() {
                theme::hover_fill(dark)
            } else {
                theme::field_fill(dark)
            },
        );
        // Dashed border: the pad is a target, not a button — the
        // dashes say "clicks land here" without shouting.
        let dash_color = if hot {
            theme::accent2(dark).gamma_multiply(0.8)
        } else {
            theme::border_strong(dark)
        };
        let dash = egui::Stroke::new(1.0, dash_color);
        let r = 9.0;
        let mut x = rect.left() + r;
        while x < rect.right() - r {
            let x2 = (x + 7.0).min(rect.right() - r);
            painter.line_segment(
                [
                    egui::pos2(x, rect.top() + 0.5),
                    egui::pos2(x2, rect.top() + 0.5),
                ],
                dash,
            );
            painter.line_segment(
                [
                    egui::pos2(x, rect.bottom() - 0.5),
                    egui::pos2(x2, rect.bottom() - 0.5),
                ],
                dash,
            );
            x += 12.0;
        }
        // Corner arcs so the dashed border follows the rounded
        // fill instead of stopping short at every corner.
        for (cx, cy, start) in [
            (rect.left() + r, rect.top() + r, std::f32::consts::PI),
            (
                rect.right() - r,
                rect.top() + r,
                -std::f32::consts::FRAC_PI_2,
            ),
            (rect.right() - r, rect.bottom() - r, 0.0),
            (
                rect.left() + r,
                rect.bottom() - r,
                std::f32::consts::FRAC_PI_2,
            ),
        ] {
            let pts: Vec<egui::Pos2> = (0..=6)
                .map(|i| {
                    let a = start + (i as f32 / 6.0) * std::f32::consts::FRAC_PI_2;
                    egui::pos2(cx + (r - 0.5) * a.cos(), cy + (r - 0.5) * a.sin())
                })
                .collect();
            painter.add(egui::Shape::line(pts, dash));
        }
        let mut y = rect.top() + r;
        while y < rect.bottom() - r {
            let y2 = (y + 7.0).min(rect.bottom() - r);
            painter.line_segment(
                [
                    egui::pos2(rect.left() + 0.5, y),
                    egui::pos2(rect.left() + 0.5, y2),
                ],
                dash,
            );
            painter.line_segment(
                [
                    egui::pos2(rect.right() - 0.5, y),
                    egui::pos2(rect.right() - 0.5, y2),
                ],
                dash,
            );
            y += 12.0;
        }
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
            egui::FontId::new(13.5, egui::FontFamily::Name("bold".into())),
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
            egui::FontId::new(11.5, egui::FontFamily::Proportional),
            theme::muted_text(dark),
        );
        if resp.hovered() && ui.is_enabled() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if resp.has_focus() {
            widgets::focus_ring(ui, dark, rect, 16.0);
        }
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                true,
                format!("Test pad, {} clicks", self.pad_total),
            )
        });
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

    fn hero_card(&mut self, ui: &mut Ui, dark: bool, p: &Profile, bare: bool) {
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
        section(ui, dark, bare, |ui| {
            let resp = widgets::big_button(ui, dark, running, enabled, label);
            if resp.clicked() && enabled {
                self.toggle_run();
            }
            ui.add_space(7.0);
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
                ui.label(RichText::new(how).size(11.5).color(theme::muted_text(dark)));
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
            ui.add_space(4.0);
            // Samples are presses/sec, so the target is too
            // (Double = 2 presses per cycle); after the run it
            // stays at the run's own target instead of following
            // profile edits.
            let per_cycle = match p.click.click_type {
                ClickType::Single => 1.0,
                ClickType::Double => 2.0,
            };
            let target = if running {
                self.cps_hist_target = p.cps() as f32 * per_cycle;
                self.cps_hist_target
            } else if self.cps_hist_target > 0.0 {
                self.cps_hist_target
            } else {
                p.cps() as f32 * per_cycle
            };
            widgets::sparkline(ui, dark, self.cps_hist.make_contiguous(), target);
            ui.add_space(4.0);
            if p.repeat.limit_clicks || p.repeat.limit_time {
                let frac = if running {
                    progress.unwrap_or(0.0)
                } else {
                    0.0
                };
                widgets::progress_bar(ui, dark, frac as f32);
            } else {
                // Reserve the bar's height so toggling a limit
                // never moves the test pad.
                ui.add_space(6.0);
            }

            // Accuracy: measured mean interval vs the requested one.
            let (mean, sd, n) = if running {
                (timing_mean, timing_sd, timing_n)
            } else {
                match last_run {
                    Some(r) if r.mean_interval_ms > 0.0 => {
                        (Some(r.mean_interval_ms), Some(r.spread_ms), r.timing_n)
                    }
                    _ => (None, None, 0),
                }
            };
            let stopped_note = stop_reason
                .filter(|r| !running && r != "Application exiting" && r != "Hold released");
            let (line, color) = if let Some(reason) = stopped_note {
                // Keep the accuracy visible next to the reason
                // instead of masking it until the next run.
                if let (Some(mean), true) = (mean, n >= 3) {
                    let target = last_run
                        .map(|r| r.target_interval_ms.max(1.0))
                        .unwrap_or_else(|| p.click.interval_ms.max(1.0));
                    let err_pct = (mean - target) / target * 100.0;
                    (
                        format!(
                            "Stopped: {reason} \u{b7} Avg gap {} \u{b7} target {} \u{b7} error {err_pct:.2}%",
                            fmt_ms(mean),
                            fmt_ms(target)
                        ),
                        theme::warn(dark),
                    )
                } else {
                    (format!("Stopped: {reason}"), theme::warn(dark))
                }
            } else if let (Some(mean), true) = (mean, n >= 3) {
                // A stopped run is judged against the target and
                // jitter it actually ran with, not today's profile.
                let (target, jitter_on) = if running {
                    (
                        p.click.interval_ms.max(1.0),
                        p.random.distribution != JitterDist::Off && p.random.jitter_percent > 0.0,
                    )
                } else {
                    match last_run {
                        Some(r) => (r.target_interval_ms.max(1.0), r.jitter_on),
                        None => (p.click.interval_ms.max(1.0), false),
                    }
                };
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
            ui.add_space(7.0);
            ui.vertical_centered(|ui| {
                ui.add(egui::Label::new(RichText::new(&line).size(11.0).color(color)).truncate())
                    .on_hover_text(line);
            });
        });
    }

    fn run_warnings(&mut self, ui: &mut Ui, dark: bool) {
        let failures = self.shared.send_failures.load(Ordering::SeqCst);
        if failures == 0 || self.shared.admin_blocked.load(Ordering::SeqCst) {
            return;
        }
        // Flat inset frame, not a nested card: a full panel inside
        // the panel doubled the padding and painted its own shadow
        // and highlight over the outer fill. The save error lives
        // in the footer only (it was duplicated here).
        egui::Frame::new()
            .fill(theme::raised_fill(dark))
            .stroke(egui::Stroke::new(
                1.0,
                theme::warn(dark).gamma_multiply(0.6),
            ))
            .corner_radius(14.0)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                widgets::hint(
                    ui,
                    dark,
                    "Windows blocked some clicks. If the target app runs as administrator, run Klick as administrator too.",
                );
            });
        ui.add_space(theme::card_gap());
    }

    fn speed_card(
        &mut self,
        ui: &mut Ui,
        dark: bool,
        p: &mut Profile,
        app: &mut AppSettings,
        bare: bool,
    ) {
        // Speed is the hero number of the deck: the value itself is
        // set large, the slider and preset chips sit under it, and
        // the unit switch stays quiet in the caption row.
        section(ui, dark, bare, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::caption("Speed", dark));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    seg_fixed(
                        ui,
                        dark,
                        Id::unique("kc_speed_unit"),
                        204.0,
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
                    let r = big_field(
                        ui,
                        egui::DragValue::new(&mut ms)
                            .range(1.0..=3_600_000.0)
                            .speed(ms_speed)
                            .max_decimals(2)
                            .suffix(" ms"),
                    );
                    if r.changed() {
                        p.click.interval_ms = ms.clamp(1.0, 3_600_000.0);
                    }
                    let side = format!("= {} clicks per second", fmt_cps(p.cps()));
                    ui.add(
                        egui::Label::new(
                            RichText::new(&side)
                                .size(12.5)
                                .color(theme::muted_text(dark)),
                        )
                        .truncate(),
                    )
                    .on_hover_text(side);
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let chip_w = (ui.available_width() - 8.0 * 5.0) / 6.0;
                    for preset in [10.0, 50.0, 100.0, 250.0, 500.0, 1000.0] {
                        let selected = (p.click.interval_ms - preset).abs() < 1e-6;
                        let label = if preset >= 1000.0 {
                            format!("{:.0} s", preset / 1000.0)
                        } else {
                            format!("{preset:.0} ms")
                        };
                        if widgets::chip_w(ui, dark, &label, selected, Some(chip_w)).clicked() {
                            p.click.interval_ms = preset;
                        }
                    }
                });
                // Keep the deck the same height as Per-second mode
                // (field 40 + 4 + slider 26 + 4 + chips 34), so
                // switching units never moves START or the test pad.
                ui.add_space(34.0);
            } else {
                let mut cps = p.cps();
                let cps_speed = cps_drag_speed(cps);
                ui.horizontal(|ui| {
                    let r = big_field(
                        ui,
                        egui::DragValue::new(&mut cps)
                            .range(0.05..=1000.0)
                            .speed(cps_speed)
                            .max_decimals(2)
                            .suffix(" CPS"),
                    );
                    if r.changed() {
                        p.set_cps(cps);
                    }
                    let side = format!("= one click every {}", fmt_ms(p.click.interval_ms));
                    ui.add(
                        egui::Label::new(
                            RichText::new(&side)
                                .size(12.5)
                                .color(theme::muted_text(dark)),
                        )
                        .truncate(),
                    )
                    .on_hover_text(side);
                });
                ui.add_space(4.0);
                let mut slider_cps = p.cps().clamp(0.5, 1000.0);
                let slider = egui::Slider::new(&mut slider_cps, 0.5..=1000.0)
                    .logarithmic(true)
                    .show_value(false);
                ui.spacing_mut().slider_width = ui.available_width();
                // Folio slider: 6 track in text-14%, accent fill,
                // 20 accent thumb with an on-accent ring.
                let slider_resp = ui
                    .scope(|ui| {
                        ui.spacing_mut().interact_size.y = 26.0;
                        let v = &mut ui.style_mut().visuals;
                        v.widgets.inactive.bg_fill =
                            theme::panel_fill(dark).lerp_to_gamma(theme::strong_text(dark), 0.14);
                        v.widgets.inactive.corner_radius = egui::CornerRadius::same(3);
                        v.widgets.hovered.corner_radius = egui::CornerRadius::same(3);
                        v.widgets.active.corner_radius = egui::CornerRadius::same(3);
                        ui.add(slider)
                    })
                    .inner;
                // Folio thumb over the stock handle: 20 accent
                // circle, 2 on-accent ring, soft shadow.
                {
                    let r = slider_resp.rect;
                    let frac = ((slider_cps / 0.5).ln() / (1000.0f64 / 0.5).ln()) as f32;
                    let cx = r.left() + 10.0 + frac.clamp(0.0, 1.0) * (r.width() - 20.0);
                    let c = egui::pos2(cx, r.center().y);
                    let painter = ui.painter();
                    painter.circle_filled(
                        c + egui::vec2(0.0, 1.0),
                        10.0,
                        egui::Color32::from_black_alpha(32),
                    );
                    painter.circle_filled(c, 10.0, theme::accent(dark));
                    painter.circle_stroke(
                        c,
                        9.0,
                        egui::Stroke::new(2.0, theme::on_accent(dark).gamma_multiply(0.9)),
                    );
                }
                if slider_resp.changed() {
                    // Snap to a clean value at the slider's resolution.
                    let snapped = if slider_cps >= 20.0 {
                        slider_cps.round()
                    } else {
                        (slider_cps * 10.0).round() / 10.0
                    };
                    p.set_cps(snapped);
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let chip_w = (ui.available_width() - 8.0 * 6.0) / 7.0;
                    for preset in [1.0, 5.0, 10.0, 15.0, 20.0, 50.0, 100.0] {
                        let selected = (p.cps() - preset).abs() < 1e-6;
                        if widgets::chip_w(
                            ui,
                            dark,
                            &format!("{preset:.0}"),
                            selected,
                            Some(chip_w),
                        )
                        .clicked()
                        {
                            p.set_cps(preset);
                        }
                    }
                });
            }
            // The double-click hint's height is always reserved, so
            // Single<->Double (and Per-second<->Interval) never moves
            // START or the test pad.
            ui.add_space(8.0);
            let hint_h = if ui.available_width() < 420.0 {
                36.0
            } else {
                18.0
            };
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), hint_h),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_size(egui::vec2(ui.available_width(), hint_h));
                    if p.click.click_type == ClickType::Double {
                        widgets::hint(
                            ui,
                            dark,
                            &format!(
                                "Double click: two presses per cycle, so {} presses per second.",
                                fmt_cps(p.cps() * 2.0)
                            ),
                        );
                    }
                },
            );
        });
    }

    fn click_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Click", dark));
            ui.add_space(6.0);

            // What gets pressed.
            let mut start_key_capture = false;
            row_fill(ui, dark, "Press", 76.0, |ui| {
                let listening = self.capture.is_some_and(|c| !c.1);
                let current = if listening {
                    "Press a key…".to_string()
                } else {
                    p.click.target.label()
                };
                egui::ComboBox::from_id_salt("kc_target")
                    .width(ui.available_width())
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

            row_fill(ui, dark, "Type", 76.0, |ui| {
                seg_fill(
                    ui,
                    dark,
                    Id::unique("kc_type"),
                    &[(ClickType::Single, "Single"), (ClickType::Double, "Double")],
                    &mut p.click.click_type,
                );
            });

            ui.add_space(6.0);

            // How a run starts.
            let mut start_trigger_capture = false;
            row_fill(ui, dark, "Hotkey", 76.0, |ui| {
                let listening = self.capture.is_some_and(|c| c.1);
                let text = if listening {
                    "Press it now…".to_string()
                } else {
                    format!("{}   ·   change", p.click.trigger.label())
                };
                let width = ui.available_width();
                let r = quiet_button(ui, dark, &text, true, Some(width), None, listening);
                if r.clicked() {
                    start_trigger_capture = true;
                }
            });
            if start_trigger_capture {
                self.start_capture(true);
            }
            row_fill(ui, dark, "Mode", 76.0, |ui| {
                let before = p.click.mode;
                seg_fill(
                    ui,
                    dark,
                    Id::unique("kc_mode"),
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
            ui.add_space(6.0);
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

    fn position_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, bare: bool) {
        let is_key = matches!(p.click.target, PressTarget::Key { .. });
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Where", dark));
            ui.add_space(8.0);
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
            ui.add_space(8.0);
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
                    let width = ui.available_width();
                    // Two coord fields + Pick button share the row;
                    // fields shrink first on narrow panels.
                    let field_w = ((width - 118.0 - 16.0) / 2.0).clamp(62.0, 92.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        match p.position.fixed {
                            Some(mut pt) => {
                                let a = coord_w(ui, "X ", &mut pt.x, field_w);
                                let b = coord_w(ui, "Y ", &mut pt.y, field_w);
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
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let hint_w = (ui.available_width() - 126.0).max(90.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(hint_w, 34.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_max_width(hint_w);
                                widgets::hint(
                                    ui,
                                    dark,
                                    "A random pixel inside the box each click.",
                                );
                            },
                        );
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
                        let width = ui.available_width();
                        // index + X + Y + Move up (placeholder on the
                        // first row, so Remove never shifts) + Remove
                        // on the content's right edge; coord fields
                        // shrink first on narrow panels.
                        let field_w =
                            ((width - 18.0 - 62.0 - 54.0 - 32.0) / 2.0).clamp(58.0, 104.0);
                        for (i, pt) in p.position.points.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.allocate_ui_with_layout(
                                    egui::vec2(18.0, 34.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!("{}", i + 1))
                                                .size(11.5)
                                                .color(theme::faint_text(dark)),
                                        );
                                    },
                                );
                                coord_w(ui, "X ", &mut pt.x, field_w);
                                coord_w(ui, "Y ", &mut pt.y, field_w);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(54.0, 34.0),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            if text_button(ui, dark, "Remove", theme::danger(dark))
                                                .clicked()
                                            {
                                                remove = Some(i);
                                            }
                                        },
                                    );
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(62.0, 34.0),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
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
                                        },
                                    );
                                });
                            });
                            if i + 1 < n {
                                ui.add_space(6.0);
                            }
                        }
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
                        ui.add_space(12.0);
                        widgets::segmented_quiet(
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

    fn limits_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Stop after", dark));
            ui.add_space(8.0);
            // Field shrinks on narrow panels so it never covers the
            // label (380 window, and the old two-column 792).
            let row =
                |ui: &mut Ui, label: &str, on: &mut bool, field: &mut dyn FnMut(&mut Ui, f32)| {
                    let width = ui.available_width();
                    let label_w = ui
                        .painter()
                        .layout_no_wrap(
                            label.to_string(),
                            egui::FontId::new(12.5, egui::FontFamily::Proportional),
                            theme::strong_text(dark),
                        )
                        .size()
                        .x;
                    let field_w = (width - 40.0 - 8.0 - label_w - 12.0).clamp(92.0, 140.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        widgets::switch(ui, dark, on);
                        ui.add(
                            egui::Label::new(
                                RichText::new(label)
                                    .size(12.5)
                                    .color(theme::strong_text(dark)),
                            )
                            .truncate(),
                        )
                        .on_hover_text(label);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            field(ui, field_w);
                        });
                    });
                };
            let limit_clicks = p.repeat.limit_clicks;
            row(
                ui,
                "A number of clicks",
                &mut p.repeat.limit_clicks,
                &mut |ui, w| {
                    enabled_ui(ui, limit_clicks, |ui| {
                        sized_field(
                            ui,
                            w,
                            egui::DragValue::new(&mut p.repeat.count)
                                .range(1..=10_000_000)
                                .speed(1.0)
                                .suffix(" clicks"),
                        );
                    });
                },
            );
            ui.add_space(10.0);
            let limit_time = p.repeat.limit_time;
            row(
                ui,
                "A length of time",
                &mut p.repeat.limit_time,
                &mut |ui, w| {
                    enabled_ui(ui, limit_time, |ui| {
                        sized_field(
                            ui,
                            w,
                            egui::DragValue::new(&mut p.repeat.duration_secs)
                                .range(1.0..=86_400.0)
                                .speed(1.0)
                                .max_decimals(1)
                                .suffix(" s"),
                        );
                    });
                },
            );
            if !p.repeat.limit_clicks && !p.repeat.limit_time {
                ui.add_space(8.0);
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
        if ui.available_width() >= TWO_COL_MIN {
            // Same two panels as the Clicker tab. Sections pair by
            // height: rhythm and timing (how gaps feel) left,
            // breaks and pointer (pauses and placement) right; the
            // flex extra sits between the sections.
            self.two_panels(
                ui,
                dark,
                PanelLayout {
                    slots: (2, 3),
                    base_natural: 400.0,
                    max_stretch: 360.0,
                    est_gaps: (9.0, 9.0),
                    spacing_share: (1.0, 1.0),
                },
                p,
                |app_self, ui, _extra, p| {
                    enabled_ui(ui, !running, |ui| {
                        app_self.rhythm_card(ui, dark, p, true);
                        widgets::divider(ui, dark);
                        app_self.timing_card(ui, dark, p, true);
                    });
                    (0.0, None)
                },
                |app_self, ui, _extra, p| {
                    enabled_ui(ui, !running, |ui| {
                        app_self.breaks_card(ui, dark, p, true);
                        widgets::divider(ui, dark);
                        app_self.pointer_card(ui, dark, p, true);
                    });
                    (0.0, None)
                },
            );
            return;
        }
        let height = ui.available_height();
        let extra = self.flex_extra_single(7, height);
        let gap = (theme::card_gap() + extra / 3.0).clamp(6.0, 32.0);
        let y0 = ui.cursor().top();
        enabled_ui(ui, !running, |ui| {
            self.rhythm_card(ui, dark, p, false);
            ui.add_space(gap);
            self.breaks_card(ui, dark, p, false);
            ui.add_space(gap);
            self.timing_card(ui, dark, p, false);
            ui.add_space(gap);
            self.pointer_card(ui, dark, p, false);
        });
        let y1 = ui.cursor().top();
        self.flex_record(ui, 7, y0, y1, 3.0 * (gap - theme::card_gap()));
    }

    fn rhythm_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Rhythm", dark));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let any = PRESETS.iter().any(|preset| preset_matches(p, preset));
                let count = PRESETS.len() + usize::from(!any);
                let chip_w = (ui.available_width() - 8.0 * (count - 1) as f32) / count as f32;
                for preset in PRESETS.iter() {
                    let selected = preset_matches(p, preset);
                    if widgets::chip_w(ui, dark, preset.name, selected, Some(chip_w)).clicked() {
                        apply_preset(p, preset);
                    }
                }
                if !any {
                    widgets::chip_w_static(ui, dark, "Custom", true, Some(chip_w));
                }
            });
            ui.add_space(4.0);
            widgets::hint(
                ui,
                dark,
                "Exact keeps every gap, press and landing spot identical. The others vary the timing like a hand does; % is the typical spread.",
            );
            widgets::divider(ui, dark);
            row_fill(ui, dark, "Variation", 96.0, |ui| {
                egui::ComboBox::from_id_salt("kc_dist")
                    .width((ui.available_width() - 108.0).max(96.0))
                    .selected_text(dist_label(p.random.distribution))
                    .show_ui(ui, |ui| {
                        for d in [
                            JitterDist::Off,
                            JitterDist::Gaussian,
                            JitterDist::LogNormal,
                            JitterDist::Uniform,
                        ] {
                            ui.selectable_value(&mut p.random.distribution, d, dist_label(d));
                        }
                    });
                ui.add_space(8.0);
                enabled_ui(ui, p.random.distribution != JitterDist::Off, |ui| {
                    sized_field(
                        ui,
                        100.0,
                        egui::DragValue::new(&mut p.random.jitter_percent)
                            .range(0.0..=100.0)
                            .speed(0.5)
                            .max_decimals(1)
                            .suffix(" %"),
                    );
                });
            });
        });
    }

    fn breaks_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Breaks", dark));
            ui.add_space(10.0);
            row_h(ui, dark, "Pause every", 42.0, |ui| {
                drag_f64(
                    ui,
                    &mut p.random.pause_for_ms,
                    0.0..=60_000.0,
                    25.0,
                    " ms",
                    0,
                );
                joiner(ui, dark, "for");
                drag_f64(
                    ui,
                    &mut p.random.pause_every_secs,
                    0.0..=86_400.0,
                    1.0,
                    " s",
                    0,
                );
            });
            row_h(ui, dark, "Rest after", 42.0, |ui| {
                drag_f64(
                    ui,
                    &mut p.random.burst_pause_ms,
                    0.0..=60_000.0,
                    10.0,
                    " ms",
                    0,
                );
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
            ui.add_space(6.0);
            widgets::hint(
                ui,
                dark,
                "Set any value to 0 to turn that break off. Pause lengths vary by up to 25%; rests are exact.",
            );
        });
    }

    fn timing_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Timing", dark));
            ui.add_space(10.0);
            row_h(ui, dark, "Warm-up", 42.0, |ui| {
                drag_f64(ui, &mut p.random.ramp_start_pct, 1.0..=100.0, 1.0, " %", 0);
                joiner(ui, dark, "from");
                drag_f64(ui, &mut p.random.ramp_secs, 0.0..=600.0, 0.1, " s", 1);
            });
            row_h(ui, dark, "Press length", 42.0, |ui| {
                drag_f64(ui, &mut p.click.hold_jitter_ms, 0.0..=100.0, 0.5, " ms", 1);
                joiner(ui, dark, "varies");
                drag_f64(ui, &mut p.click.hold_ms, 1.0..=500.0, 0.5, " ms", 1);
            });
            enabled_ui(ui, p.click.click_type == ClickType::Double, |ui| {
                row_h(ui, dark, "Double-click gap", 42.0, |ui| {
                    drag_f64(ui, &mut p.click.double_gap_ms, 5.0..=1000.0, 1.0, " ms", 0);
                });
            });
            ui.add_space(6.0);
            widgets::hint(
                ui,
                dark,
                "Warm-up eases from a slower start to full speed. Varies is the typical spread, not a hard limit. At very high speeds the press and double-click gap are shortened automatically so the rate stays exact.",
            );
        });
    }

    fn pointer_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, bare: bool) {
        // These only act when the clicker moves the pointer: a
        // spot/area/route with a mouse target. In Cursor mode or
        // with a key target they would silently do nothing, so
        // they disable and say why.
        let active = p.position.mode != PositionMode::Cursor
            && matches!(p.click.target, PressTarget::Mouse(_));
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Pointer", dark));
            ui.add_space(10.0);
            enabled_ui(ui, active, |ui| {
                row_h(ui, dark, "Scatter", 42.0, |ui| {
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
            });
            ui.add_space(6.0);
            widgets::hint(
                ui,
                dark,
                if active {
                    "Scatter adds a random offset around the point; in Area it can land outside the area. 0 is pixel-exact."
                } else {
                    "Pick Spot, Area or Route on the Clicker tab (with a mouse button) to use these."
                },
            );
        });
    }

    // ------------------------------------------------------------------
    // Settings tab
    // ------------------------------------------------------------------

    fn tab_settings(&mut self, ui: &mut Ui, dark: bool, app: &mut AppSettings) {
        if ui.available_width() >= TWO_COL_MIN {
            // Same two panels: window behaviour and safety left,
            // input check and about right.
            self.two_panels(
                ui,
                dark,
                PanelLayout {
                    slots: (4, 5),
                    base_natural: 460.0,
                    max_stretch: 360.0,
                    est_gaps: (11.0, 13.0),
                    spacing_share: (1.0, 1.0),
                },
                app,
                |app_self, ui, _extra, app| {
                    app_self.window_card(ui, dark, app, true);
                    widgets::divider(ui, dark);
                    app_self.safety_card(ui, dark, app, true);
                    (0.0, None)
                },
                |app_self, ui, _extra, _app| {
                    app_self.input_check_card(ui, dark, true);
                    widgets::divider(ui, dark);
                    app_self.about_card(ui, dark, true);
                    (0.0, None)
                },
            );
            return;
        }
        let height = ui.available_height();
        let extra = self.flex_extra_single(8, height);
        let gap = (theme::card_gap() + extra / 3.0).clamp(6.0, 32.0);
        let y0 = ui.cursor().top();
        self.window_card(ui, dark, app, false);
        ui.add_space(gap);
        self.safety_card(ui, dark, app, false);
        ui.add_space(gap);
        self.input_check_card(ui, dark, false);
        ui.add_space(gap);
        self.about_card(ui, dark, false);
        let y1 = ui.cursor().top();
        self.flex_record(ui, 8, y0, y1, 3.0 * (gap - theme::card_gap()));
    }

    fn window_card(&mut self, ui: &mut Ui, dark: bool, app: &mut AppSettings, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Window", dark));
            ui.add_space(10.0);
            row_fill(ui, dark, "Theme", 76.0, |ui| {
                seg_fill(
                    ui,
                    dark,
                    Id::unique("kc_theme"),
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
    }

    fn safety_card(&mut self, ui: &mut Ui, dark: bool, app: &mut AppSettings, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Safety", dark));
            ui.add_space(10.0);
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
            if let Some(warning) = lock_read(&self.shared.startup_warning).clone() {
                ui.add(
                    egui::Label::new(RichText::new(warning).size(11.0).color(theme::warn(dark)))
                        .wrap(),
                );
            }
        });
    }

    fn about_card(&mut self, ui: &mut Ui, dark: bool, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("About", dark));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add(egui::Image::new(egui::load::SizedTexture::new(
                    self.icon_tex.id(),
                    egui::Vec2::splat(38.0),
                )));
                ui.label(
                    theme::bold(format!("Klick {VERSION}"), 14.0).color(theme::strong_text(dark)),
                );
            });
            widgets::hint(ui, dark, "Portable. Settings are saved automatically next to the app, or in %LOCALAPPDATA%\\Klick.");
            let settings_path =
                format!("Settings file: {}", crate::config::config_path().display());
            ui.add(
                egui::Label::new(
                    RichText::new(settings_path.clone())
                        .size(10.5)
                        .color(theme::muted_text(dark)),
                )
                .truncate(),
            )
            .on_hover_text(settings_path);
            ui.add_space(12.0);
            // Credit (standing rule): made by iK4w4, with clickable
            // Telegram + GitHub buttons carrying the real brand
            // glyphs. The URLs decode from obf.rs only on a click.
            // One grid for the whole block: label on the left edge,
            // equal credit buttons on the right edge, then action
            // rows tiling the full content width with 8pt gaps, so
            // every button shares the panel's content edges.
            let content_w = ui.available_width();
            let gap = 8.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.label(theme::bold("Made by iK4w4", 12.0).color(theme::strong_text(dark)));
                let label_w = ui.min_rect().width();
                // Buttons shrink to fit at minimum width instead
                // of overflowing the panel (fixed 118+118 clipped
                // the GitHub button below ~396 pt wide).
                let credit_w = ((content_w - label_w - gap * 2.0) / 2.0).clamp(72.0, 118.0);
                let spacer = (content_w - label_w - gap - credit_w * 2.0 - gap).max(0.0);
                ui.add_space(spacer);
                if credit_button(
                    ui,
                    dark,
                    &self.telegram_tex,
                    "Telegram",
                    telegram_tint(dark),
                    credit_w,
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
                    credit_w,
                )
                .clicked()
                {
                    ui.ctx()
                        .open_url(egui::OpenUrl::new_tab(crate::obf::github_url()));
                }
            });
            ui.add_space(gap);
            if mini_button_w(ui, dark, "Open settings folder", content_w).clicked() {
                open_config_folder();
            }
            ui.add_space(gap);
            // The arm expires: a first click minutes ago must not
            // leave the next stray click one step away from a full
            // reset.
            let armed = self
                .reset_armed
                .is_some_and(|t| t.elapsed() < Duration::from_secs(5));
            if self.reset_armed.is_some() {
                // Expire visibly instead of on next click.
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            }
            if self.reset_armed.is_some() && !armed {
                self.reset_armed = None;
            }
            let label = if armed {
                "Click again to reset"
            } else {
                "Reset all"
            };
            let half_w = (content_w - gap) / 2.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if mini_button_w(ui, dark, label, half_w).clicked() {
                    if armed {
                        self.reset_all(ui.ctx());
                    } else {
                        self.reset_armed = Some(Instant::now());
                    }
                }
                if mini_button_w(ui, dark, "Quit", half_w).clicked() {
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
    fn input_check_card(&mut self, ui: &mut Ui, dark: bool, bare: bool) {
        use std::sync::atomic::Ordering as O;
        let trigger = lock_read(&self.shared.profile).click.trigger;
        let held =
            crate::hotkey::TRIGGER_DOWN.load(O::Relaxed) || crate::hotkey::target_down(&trigger);
        let last = crate::hotkey::LAST_PRESS_MS.load(O::Relaxed);
        // The age/held/event readouts tick via the central
        // live-repaint schedule (100 ms while this tab shows a
        // press or a held trigger) — see `live_repaint_interval`.
        // The old local 1 s timer left the tenth-of-a-second age
        // visibly frozen between mouse moves.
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
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Input check", dark));
            ui.add_space(10.0);
            let line = |ui: &mut Ui, label: &str, value: &str, good: Option<bool>| {
                let color = match good {
                    Some(true) => theme::accent(dark),
                    Some(false) => theme::warn(dark),
                    None => theme::muted_text(dark),
                };
                row_h(ui, dark, label, 36.0, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(value).size(12.0).color(color)).truncate(),
                    )
                    .on_hover_text(value);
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
                    crate::hotkey::PressOutcome::None | crate::hotkey::PressOutcome::NoChange => {
                        None
                    }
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

/// A tab section: its own Folio panel in one column, or bare inside
/// a split panel (sections separated by dividers, no nested cards).
fn section<R>(ui: &mut Ui, dark: bool, bare: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    if bare {
        add(ui)
    } else {
        widgets::card(ui, dark, add)
    }
}

/// Label on the left, controls pinned right, both on one centre
/// line. Under ~400 the label stacks above the controls instead of
/// sliding under the fields (Advanced at 380).
fn row_h(ui: &mut Ui, dark: bool, label: &str, height: f32, add: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    let label_w = ui
        .painter()
        .layout_no_wrap(
            label.to_string(),
            egui::FontId::new(12.5, egui::FontFamily::Name("bold".into())),
            theme::strong_text(dark),
        )
        .size()
        .x;
    if width < label_w + 240.0 {
        ui.label(theme::bold(label, 12.5).color(theme::strong_text(dark)));
        ui.allocate_ui_with_layout(
            egui::vec2(width, height),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.set_min_size(egui::vec2(width, height));
                ui.spacing_mut().item_spacing.x = 8.0;
                add(ui);
            },
        );
        return;
    }
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, height));
            ui.spacing_mut().item_spacing.x = 0.0;
            centered_text(
                ui,
                dark,
                theme::bold(label, 12.5).color(theme::strong_text(dark)),
                height,
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                add(ui);
            });
        },
    );
}

/// Label in a fixed column, controls filling the rest of the row —
/// every control in the section shares both edges, no dead middle.
/// Item spacing is off inside the row: with it on, each allocation
/// quietly added 8 and the controls' edges wandered row to row.
fn row_fill(ui: &mut Ui, dark: bool, label: &str, label_w: f32, add: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    let height = 38.0;
    // Narrow panels (380 window): give the control the room, the
    // label column shrinks to its text.
    let label_w = label_w.min((width * 0.26).max(58.0));
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, height));
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.allocate_ui_with_layout(
                egui::vec2(label_w, height),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_size(egui::vec2(label_w, height));
                    ui.spacing_mut().item_spacing.x = 0.0;
                    centered_text(
                        ui,
                        dark,
                        theme::bold(label, 12.5).color(theme::strong_text(dark)),
                        height,
                    );
                },
            );
            ui.add_space(12.0);
            let control_w = (width - label_w - 12.0).max(80.0);
            ui.allocate_ui_with_layout(
                egui::vec2(control_w, height),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(control_w);
                    ui.set_min_size(egui::vec2(control_w, height));
                    ui.set_max_width(control_w);
                    ui.spacing_mut().item_spacing.x = 0.0;
                    add(ui);
                },
            );
        },
    );
}

/// Text painted on the exact vertical centre of its row, so it
/// lines up with the fields beside it.
fn centered_text(ui: &mut Ui, dark: bool, text: RichText, height: f32) {
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(galley.size().x, height), egui::Sense::hover());
    let pos = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, theme::strong_text(dark));
}

/// A small muted joining word inside a row ("for", "from", "varies").
fn joiner(ui: &mut Ui, dark: bool, text: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(42.0, 40.0), egui::Sense::hover());
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::new(11.5, egui::FontFamily::Proportional),
        theme::muted_text(dark),
    );
}

/// A quiet segmented control of a fixed width (for use inside a row).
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
        egui::vec2(width, 34.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_width(width);
            widgets::segmented_quiet(ui, dark, id, options, value)
        },
    )
    .inner
}

/// A quiet segmented control filling its row's control column.
fn seg_fill<T: Copy + PartialEq>(
    ui: &mut Ui,
    dark: bool,
    id: Id,
    options: &[(T, &str)],
    value: &mut T,
) -> bool {
    widgets::segmented_quiet(ui, dark, id, options, value)
}

/// The speed hero field: the value set large in a recessed field.
fn big_field(ui: &mut Ui, widget: impl egui::Widget) -> Response {
    // 0.46 leaves room for the "= one click every ..." side
    // label at minimum width instead of truncating it.
    let width = (ui.available_width() * 0.46).clamp(132.0, 216.0);
    ui.scope(|ui| {
        for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
            ui.style_mut().text_styles.insert(
                style,
                egui::FontId::new(24.0, egui::FontFamily::Name("bold".into())),
            );
        }
        ui.spacing_mut().interact_size = egui::vec2(width, 40.0);
        ui.add(widget)
    })
    .inner
}

fn mini_button(ui: &mut Ui, dark: bool, text: &str, enabled: bool) -> Response {
    quiet_button(ui, dark, text, enabled, None, None, false)
}

/// `mini_button` at an exact width, for rows that tile the content
/// width on a shared grid.
fn mini_button_w(ui: &mut Ui, dark: bool, text: &str, width: f32) -> Response {
    quiet_button(ui, dark, text, true, Some(width), None, false)
}

/// A credit button for the About card at an exact width
/// (equal pair on the grid): brand glyph + label on the same
/// field surface and metrics as `mini_button`.
fn credit_button(
    ui: &mut Ui,
    dark: bool,
    tex: &egui::TextureHandle,
    text: &str,
    tint: egui::Color32,
    width: f32,
) -> Response {
    quiet_button(ui, dark, text, true, Some(width), Some((tex, tint)), false)
}

/// Hand-painted quiet button (mini / credit / hotkey). The stock
/// egui Button with an explicit fill kept the fill but took the
/// active-state text colour (on-accent), so the label vanished on
/// every press and on keyboard focus — white on near-white in
/// light, near-black on dark — and hover changed nothing at all.
/// Painting it here keeps text, fill, border and focus ring in
/// one consistent state machine.
fn quiet_button(
    ui: &mut Ui,
    dark: bool,
    text: &str,
    enabled: bool,
    width: Option<f32>,
    icon: Option<(&egui::TextureHandle, egui::Color32)>,
    accent: bool,
) -> Response {
    let font = egui::FontId::new(12.5, egui::FontFamily::Name("bold".into()));
    let text_w = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), theme::strong_text(dark))
        .size()
        .x;
    let icon_w = if icon.is_some() { 14.0 + 8.0 } else { 0.0 };
    let w = width.unwrap_or(text_w + icon_w + 28.0);
    let live = enabled && ui.is_enabled();
    let sense = if live {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 34.0), sense);
    let hovered = live && resp.hovered();
    let pressed = live && resp.is_pointer_button_down_on();
    let fill = if accent || pressed {
        theme::accent_soft(dark)
    } else if hovered || resp.has_focus() {
        theme::hover_fill(dark)
    } else {
        theme::panel_fill(dark).lerp_to_gamma(theme::accent2(dark), 0.04)
    };
    let painter = ui.painter();
    painter.rect_filled(rect, egui::CornerRadius::same(theme::inner_r() as u8), fill);
    let border = if accent {
        theme::accent2(dark).gamma_multiply(0.65)
    } else if hovered || resp.has_focus() {
        theme::glass_border(dark).lerp_to_gamma(theme::accent2(dark), 0.45)
    } else {
        theme::glass_border(dark)
    };
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(theme::inner_r() as u8),
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let group_w = icon_w + text_w;
    let mut x = rect.center().x - group_w / 2.0;
    if let Some((tex, tint)) = icon {
        let glyph = egui::Rect::from_center_size(
            egui::pos2(x + 7.0, rect.center().y),
            egui::Vec2::splat(14.0),
        );
        painter.image(
            tex.id(),
            glyph,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            if live { tint } else { theme::faint_text(dark) },
        );
        x += icon_w;
    }
    painter.text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        font,
        if live {
            theme::strong_text(dark)
        } else {
            theme::muted_text(dark)
        },
    );
    if resp.has_focus() && live {
        widgets::focus_ring(ui, dark, rect, theme::inner_r());
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, live, text));
    resp
}

/// Telegram brand blue, stepped darker in light theme where the
/// brand colour measured only 2.5:1 on the panel.
fn telegram_tint(dark: bool) -> egui::Color32 {
    if dark {
        egui::Color32::from_rgb(42, 171, 238)
    } else {
        egui::Color32::from_rgb(0, 105, 170)
    }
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
    // Folio icon button: 26 painted tile, radius 9, hover fill,
    // glyph 14 — inside a 30 hit tile.
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(30.0), egui::Sense::click());
    let tile_rect = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(26.0));
    let enabled = ui.is_enabled();
    let hovered = enabled && response.hovered();
    let glyph_tint = if enabled {
        tint
    } else {
        theme::faint_text(dark)
    };
    if ui.is_rect_visible(rect) {
        if hovered {
            ui.painter().rect_filled(
                tile_rect,
                egui::CornerRadius::same(9),
                theme::raised_fill(dark).lerp_to_gamma(theme::strong_text(dark), 0.06),
            );
        }
        let glyph = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(FOOTER_ICON));
        ui.painter().image(
            tex.id(),
            glyph,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            glyph_tint,
        );
    }
    if response.has_focus() {
        widgets::focus_ring(ui, dark, tile_rect, 9.0);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    let response = response.on_hover_text(name);
    response.clicked()
}

fn text_button(ui: &mut Ui, _dark: bool, text: &str, color: egui::Color32) -> Response {
    let r = ui.add(
        egui::Button::new(RichText::new(text).size(11.5).color(color))
            .frame(false)
            .min_size(egui::vec2(0.0, 30.0)),
    );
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
        96.0,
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

fn coord_w(ui: &mut Ui, prefix: &str, v: &mut i32, width: f32) -> Response {
    sized_field(
        ui,
        width,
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
                .size(12.0)
                .color(theme::muted_text(dark)),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_sized(
                [88.0, 34.0],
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

fn preset_matches(profile: &Profile, p: &Preset) -> bool {
    let r = &profile.random;
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    // "Exact" is any setting with no variation anywhere: gaps,
    // press length and landing spot all identical, no breaks,
    // no ramp.
    if p.dist == JitterDist::Off {
        return (r.distribution == JitterDist::Off || r.jitter_percent <= 0.0)
            && (r.pause_every_secs <= 0.0 || r.pause_for_ms <= 0.0)
            && r.ramp_secs <= 0.0
            && (r.burst_clicks == 0 || r.burst_pause_ms <= 0.0)
            && profile.click.hold_jitter_ms <= 0.0
            && profile.position.jitter_px <= 0.0;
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

fn apply_preset(profile: &mut Profile, p: &Preset) {
    // Exact means exact everywhere, not just the gaps.
    if p.dist == JitterDist::Off {
        profile.click.hold_jitter_ms = 0.0;
        profile.position.jitter_px = 0.0;
    }
    let r = &mut profile.random;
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

/// Flat window backdrop. This used to paint Folio's aurora (four
/// large radial glows), but the panels above it are opaque, so the
/// glows were visible only in the margins and the inter-panel gap
/// — exactly where they read as green pouring around the panel
/// corners. A clean solid backdrop cannot leak.
fn paint_backdrop(ui: &Ui, dark: bool) {
    ui.painter().rect_filled(
        ui.max_rect(),
        egui::CornerRadius::ZERO,
        theme::body_fill(dark),
    );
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
            // draw() re-syncs the pick gate, but it does not run
            // while hidden: clear it here or the trigger stays
            // swallowed until the window comes back.
            crate::hotkey::set_pick_active(false);
            crate::hotkey::clear_pad_rect();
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
            // Freeze the sparkline target at run start even if
            // the whole run happens hidden in the tray.
            let p = lock_read(&self.shared.profile);
            let per_cycle = match p.click.click_type {
                ClickType::Single => 1.0,
                ClickType::Double => 2.0,
            };
            self.cps_hist_target = p.cps() as f32 * per_cycle;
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
                // One more logic pass so the tray menu text
                // flips to "Show window" now, not next wake.
                ctx.request_repaint();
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

        // Time-based readouts (Input check age, run time,
        // countdowns, toast/reset expiry) tick without input.
        self.schedule_live_repaint(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl App {
    /// One frame of the whole window.
    pub fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();

        self.schedule_live_repaint(&ctx);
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
        crate::hotkey::set_pick_active(self.pick.is_some());
        self.sample_cps();
        // Keyboard-trigger gate: only real text editing owns
        // keys, plus Space/Enter while a clickable has focus
        // (that press both activates the control and would fire
        // the trigger). Any-widget focus alone must not kill a
        // keyboard trigger while Klick is focused.
        let trigger_is_activation_key = matches!(
            lock_read(&self.shared.profile).click.trigger,
            PressTarget::Key { key: 0x20 | 0x0D }
        );
        let activation_risk = trigger_is_activation_key && ctx.memory(|m| m.focused().is_some());
        crate::hotkey::set_ui_text_focus(ctx.text_edit_focused() || activation_risk);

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
                ctx.request_repaint();
            }
        }

        // Flat backdrop over the whole window (see paint_backdrop).
        paint_backdrop(ui, dark);
        let window_w = ui.max_rect().width();
        egui::Panel::top("kc_header")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(theme::body_fill(dark))
                    .inner_margin(egui::Margin {
                        left: 16,
                        right: 16,
                        top: 10,
                        bottom: 10,
                    }),
            )
            .show(ui, |ui| {
                // Whole header dims during capture/pick, not just
                // the tab strip (half-dim band before).
                enabled_ui(ui, !self.capture_blocks_input, |ui| {
                    self.header(ui, dark);
                });
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(r.left() - 16.0, r.bottom() + 9.5),
                        egui::pos2(r.right() + 16.0, r.bottom() + 9.5),
                    ],
                    egui::Stroke::new(1.0, theme::border(dark)),
                );
            });

        egui::Panel::bottom("kc_footer")
            .show_separator_line(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(16, 6)))
            .show(ui, |ui| {
                // Matching manual seam (the stock separator made
                // the header seam double and the footer seam a
                // different colour).
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(r.left() - 16.0, r.top() - 6.5),
                        egui::pos2(r.right() + 16.0, r.top() - 6.5),
                    ],
                    egui::Stroke::new(1.0, theme::border(dark)),
                );
                enabled_ui(ui, !self.capture_blocks_input, |ui| {
                    self.footer(ui, dark);
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2)))
            .show(ui, |ui| {
                if let Some((msg, at)) = self.toast.clone() {
                    if at.elapsed() < Duration::from_secs(4) {
                        // Overlay pill: a toast must not shove START
                        // and the test pad down the window.
                        egui::Area::new(Id::unique("kc_toast"))
                            .order(egui::Order::Foreground)
                            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -48.0))
                            .interactable(false)
                            .show(&ctx, |ui| {
                                egui::Frame::new()
                                    .fill(theme::raised_fill(dark))
                                    .stroke(egui::Stroke::new(1.0, theme::glass_border(dark)))
                                    .corner_radius(14.0)
                                    .shadow(theme::panel_shadow(dark))
                                    .inner_margin(egui::Margin::symmetric(14, 7))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(msg)
                                                .size(12.0)
                                                .color(theme::accent_text(dark)),
                                        );
                                    });
                            });
                        ctx.request_repaint_after(Duration::from_millis(250));
                    } else if at.elapsed() >= Duration::from_secs(4) {
                        self.toast = None;
                    }
                }
                // The bar shows only when content genuinely
                // overflows: two-column panels fill the body
                // height exactly, so a fitting tab never scrolls.
                let mut area = egui::ScrollArea::vertical()
                    .id_salt(("kc_scroll", self.tab))
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                    );
                if let Some(offset) = self.scroll_offset_override {
                    area = area.vertical_scroll_offset(offset);
                }
                let scroll_out = area.show(ui, |ui| {
                    // 12pt inset inside the scroll clip: panel
                    // shadows and borders get room instead of
                    // being clipped flush, and the overlay bar
                    // rides in the right inset. Net geometry is
                    // unchanged (4+12 = the old 16 margin,
                    // 2+12 = the old 14).
                    egui::Frame::NONE
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            if self.tab != Tab::Clicker {
                                // No test pad on this tab: its
                                // screen rect must not stay live.
                                crate::hotkey::clear_pad_rect();
                            }
                            enabled_ui(ui, !self.capture_blocks_input, |ui| match self.tab {
                                Tab::Clicker => {
                                    self.tab_clicker(ui, dark, &mut profile, &mut app_cfg)
                                }
                                Tab::Advanced => self.tab_advanced(ui, dark, &mut profile),
                                Tab::Settings => self.tab_settings(ui, dark, &mut app_cfg),
                            });
                        });
                });
                self.last_scroll = (
                    scroll_out.content_size.y,
                    scroll_out.inner_rect.height(),
                    scroll_out.state.clamped_offset().y,
                );
                // A stale offset must never survive the content
                // shrinking under it (window grown after
                // scrolling small): clamp to the range the
                // CURRENT content allows, next frame. When the
                // content fits, that range is exactly zero and
                // the top of the tab comes back.
                let max_offset =
                    (scroll_out.content_size.y - scroll_out.inner_rect.height()).max(0.0);
                if scroll_out.state.clamped_offset().y > max_offset + 0.5 {
                    self.scroll_offset_override = Some(max_offset);
                    ctx.request_repaint();
                } else {
                    self.scroll_offset_override = None;
                }
            });

        self.notice_banner(&ctx, dark, window_w);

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

        // Re-arm after painting: the next wake is scheduled from
        // the state this frame actually showed.
        self.schedule_live_repaint(&ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_text_ticks_without_input() {
        let idle = LiveText {
            window_visible: true,
            ..Default::default()
        };
        // Nothing ages on screen: sleep event-driven.
        assert_eq!(live_repaint_interval(idle), None);
        // Settings with a last press: the "s ago" age (shown to
        // 0.1 s) ticks at 100 ms even with no mouse movement.
        let settings_age = LiveText {
            settings_tab: true,
            last_press_seen: true,
            ..idle
        };
        assert_eq!(
            live_repaint_interval(settings_age),
            Some(Duration::from_millis(100))
        );
        // Held trigger lights up live too.
        let held = LiveText {
            settings_tab: true,
            trigger_held: true,
            ..idle
        };
        assert_eq!(
            live_repaint_interval(held),
            Some(Duration::from_millis(100))
        );
        // Other tabs do not pay for the Input check card.
        let clicker_age = LiveText {
            last_press_seen: true,
            ..idle
        };
        assert_eq!(live_repaint_interval(clicker_age), None);
        // Running stats, toast and reset-arm expiry tick.
        for live in [
            LiveText {
                running: true,
                ..idle
            },
            LiveText {
                toast_active: true,
                ..idle
            },
            LiveText {
                reset_armed: true,
                ..idle
            },
        ] {
            assert_eq!(
                live_repaint_interval(live),
                Some(Duration::from_millis(100))
            );
        }
        // Capture/pick polling stays fast.
        let busy = LiveText { busy: true, ..idle };
        assert_eq!(live_repaint_interval(busy), Some(Duration::from_millis(16)));
        // Hidden to tray: no UI timer at all.
        let hidden = LiveText {
            window_visible: false,
            running: true,
            settings_tab: true,
            last_press_seen: true,
            ..Default::default()
        };
        assert_eq!(live_repaint_interval(hidden), None);
    }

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
        let mut profile = Profile::default();
        apply_preset(&mut profile, &PRESETS[0]);
        assert!(preset_matches(&profile, &PRESETS[0]));
        assert_eq!(profile.click.hold_jitter_ms, 0.0);
        assert_eq!(profile.position.jitter_px, 0.0);
        profile.random.distribution = JitterDist::Gaussian; // still 0 %
        assert!(preset_matches(&profile, &PRESETS[0]));
        profile.random.jitter_percent = 3.0;
        assert!(!preset_matches(&profile, &PRESETS[0]));
        profile.random.jitter_percent = 0.0;
        profile.position.jitter_px = 5.0; // scatter breaks Exact
        assert!(!preset_matches(&profile, &PRESETS[0]));
    }
}
