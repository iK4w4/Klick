//! Klick — the whole window.
//!
//! Four tabs, one system:
//! **Clicker** is a run deck — speed as the hero number, START under
//! it, live stats and the test pad in the same panel; what is pressed,
//! where and when to stop sit in a quiet setup panel beside it.
//! **Advanced** (humanizer, pauses, press timing, pointer extras) and
//! **Settings** (appearance, tray, safety, system) use the same two
//! glass panels. The window frame is fixed at the default size:
//! no resize grips, no maximize/fullscreen. The only smaller
//! size possible is the monitor-work-area clamp on a display too
//! small for the fixed frame; that clamped layout stacks the
//! panels into one column rather than forcing part of the window
//! off-screen.
//!
//! The UI is a pure *view* of `SharedState`: every frame clones the live
//! profile / app settings, draws them into local copies, and writes back
//! only when something changed in that frame. The engine is never locked
//! from here while a run transition happens.

#[cfg(test)]
mod snapshot;
pub mod theme;
mod update_ui;
pub mod widgets;

use update_ui::{UpdateEvent, UpdateUi};

use crate::config::{
    AppSettings, ClickButton, ClickMode, ClickType, JitterDist, Point, PointOrder, PositionMode,
    PressTarget, Profile,
};
use crate::engine;
use crate::state::{close_decision, lock_mutex, lock_read, lock_write, CloseDecision, SharedState};
use crate::stats::fmt_cps;
use crate::tray::{Tray, TrayCommand};
use egui::{Align, Id, Layout, Response, RichText, Ui};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Fixed inner size in logical points. This is the safe frame
/// exactly this size on any display
/// whose work area can contain the framed window.
pub const DEFAULT_W: f32 = 960.0;
pub const DEFAULT_H: f32 = 660.0;
pub const FIXED_W: f32 = DEFAULT_W;
pub const FIXED_H: f32 = DEFAULT_H;

/// The fixed size for a monitor whose largest fitting inner size
/// is `capacity` logical points. Normally exactly 960x660. If
/// the work area is smaller (small display, large taskbar, high
/// scaling), the fixed size follows it down axis-by-axis so the
/// whole framed window fits; saved sizes never widen it again.
pub fn fixed_window_size(capacity: Option<(f32, f32)>) -> (f32, f32) {
    let Some((capacity_w, capacity_h)) = capacity else {
        return (FIXED_W, FIXED_H);
    };
    let axis = |fixed: f32, capacity: f32| {
        if capacity.is_finite() && capacity > 0.0 {
            fixed.min(capacity)
        } else {
            fixed
        }
    };
    (axis(FIXED_W, capacity_w), axis(FIXED_H, capacity_h))
}

/// The exact fixed size `main` created the window with. App needs
/// the same value for tray-only sessions and first-frame
/// bookkeeping; recomputing from the cursor monitor could differ
/// from the monitor eframe actually placed the window on.
static INITIAL_WINDOW: OnceLock<(f32, f32)> = OnceLock::new();

pub fn set_initial_window(size: (f32, f32)) {
    let _ = INITIAL_WINDOW.set(size);
}

fn initial_window() -> Option<(f32, f32)> {
    INITIAL_WINDOW.get().copied()
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Set by `main` when launched with `--tray` (Start with Windows).
pub static LAUNCH_TO_TRAY: AtomicBool = AtomicBool::new(false);

const PICK_DELAY: Duration = Duration::from_secs(3);

/// Two panels side by side only when the content area is at least
/// this wide (window ~912). Below it the panels stack: at the old
/// 760 the right panel's rows (limits, route, armed About buttons)
/// no longer fit and labels slid under their fields.
const TWO_COL_MIN: f32 = 880.0;

/// Settings needs a little more: below this the About credit
/// buttons stack onto their own row and the right panel
/// overflows the fixed frame, so Settings stacks instead.
/// 894 is the narrowest width whose right panel still fits
/// the identity row on one line.
const SETTINGS_TWO_COL_MIN: f32 = 894.0;

/// Fixed height of the Where details viewport in the stacked
/// layout (the wide panel derives the same value from its
/// inner height at 960x660). Mode details taller than this
/// scroll inside the viewport, never the whole tab.
const WHERE_DETAILS_H: f32 = 94.0;

/// Gap between the speed field and its explanatory side text
/// ("= one click every ..."), same in Per-second and Interval
/// mode. The text hugs the field it explains; pinned to the
/// panel's right edge it floated ~100pt away from the value.
const SIDE_TEXT_GAP: f32 = 14.0;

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
    Profiles,
    Settings,
}

/// What the Profiles tab asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProfileAction {
    /// Save the live profile under the typed name.
    Save,
    /// Load / delete a named profile straight from the list
    /// row (the name travels with the action).
    LoadNamed(String),
    DeleteNamed(String),
}

/// A destructive profile action waiting for its second,
/// confirming click (same pattern as Reset all): overwriting
/// a saved profile, or deleting one. Expires after 5 s.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProfileArmed {
    Overwrite(String),
    Delete(String),
}

impl Tab {
    const ALL: [(Tab, &'static str); 4] = [
        (Tab::Clicker, "Clicker"),
        (Tab::Advanced, "Advanced"),
        (Tab::Profiles, "Profiles"),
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
/// it. The Input check age is shown to a tenth of a second
/// while fresh, so it ticks at 100 ms like the running stats;
/// once the last press is over a minute old (and the trigger
/// is not held) the age shows whole seconds and ticks at 1 s
/// instead of repainting at 10 fps forever. Capture and pick
/// polling keep their faster 16 ms cadence. A pending fixed-
/// frame correction (size mismatch or position clamp) ticks
/// at 260 ms through this same watchdog schedule: its old
/// standalone delayed repaint could be dropped inside
/// egui/eframe, dropping the retry with it.
#[derive(Debug, Clone, Copy, Default)]
struct LiveText {
    window_visible: bool,
    running: bool,
    busy: bool,
    toast_active: bool,
    reset_armed: bool,
    /// A profile notice or armed confirm is showing on the
    /// Profiles tab and must expire on its own.
    profile_notice_active: bool,
    settings_tab: bool,
    /// Age of the last hotkey press, ms (`None` = no press yet).
    last_press_age_ms: Option<u64>,
    trigger_held: bool,
    /// A fixed-frame size/position correction is still owed.
    frame_pending: bool,
    /// Settings are waiting for their deferred save retry.
    save_pending: bool,
    /// A just-installed update has not confirmed healthy
    /// yet: logic must keep ticking (hidden in the tray
    /// included) until the confirmation lands, or a healthy
    /// tray start starves and counts as a failed start.
    update_unconfirmed: bool,
}

fn live_repaint_interval(live: LiveText) -> Option<Duration> {
    // Every reason that needs a tick contributes its
    // interval and the soonest wins: a slow reason (save
    // retry, 500 ms) must never outrank a fast one (busy
    // polling, 16 ms) just by being checked first.
    let mut soonest: Option<Duration> = None;
    let mut need = |interval: Duration| {
        soonest = Some(soonest.map_or(interval, |cur| cur.min(interval)));
    };
    if live.save_pending {
        // Even hidden: the deferred save retry must not rely
        // on a delayed repaint that can be dropped.
        need(Duration::from_millis(500));
    }
    if live.update_unconfirmed {
        // Even hidden: the healthy-start confirmation is
        // timed in logic(), and logic only runs on a wake.
        need(Duration::from_millis(500));
    }
    if !live.window_visible && live.running {
        // Hidden/minimized while clicking: the tray tooltip
        // CPS refresh rides this watchdog tick, not a
        // droppable delayed repaint.
        need(Duration::from_millis(500));
    }
    if live.window_visible {
        if live.busy {
            need(Duration::from_millis(16));
        }
        let fresh_press = live.last_press_age_ms.is_some_and(|age| age <= 60_000);
        if live.running
            || live.toast_active
            || live.reset_armed
            || live.profile_notice_active
            || (live.settings_tab && (fresh_press || live.trigger_held))
        {
            need(Duration::from_millis(100));
        }
        if live.frame_pending {
            need(Duration::from_millis(260));
        }
        if live.settings_tab && live.last_press_age_ms.is_some() {
            // Stale press age, trigger not held: whole seconds
            // at 1 s (see `press_age_text`).
            need(Duration::from_secs(1));
        }
    }
    soonest
}

/// Apply at most one route edit from a frame. Remove and
/// Move-up can both report clicked in one frame (keyboard
/// activation plus a click, overlapping hit rects); applying
/// both removed a point and then swapped at the stale index
/// — wrong point, or a panic past the end. Bounds are
/// checked either way.
fn apply_route_action<T>(points: &mut Vec<T>, remove: Option<usize>, move_up: Option<usize>) {
    if let Some(i) = remove {
        if i < points.len() {
            points.remove(i);
        }
    } else if let Some(i) = move_up {
        if i >= 1 && i < points.len() {
            points.swap(i, i - 1);
        }
    }
}

/// May this frame's profile edits be written back? Only
/// when the frame actually edited and nothing else (an
/// auto-switch swap landing mid-frame) moved the live
/// profile under it: writing the stale copy back would
/// stomp the swap. The version alone cannot prove that:
/// a swap writes the live profile and bumps the version
/// as two steps, so a check between them reads the old
/// version over the new profile. `live_unchanged` is
/// read under the profile lock at write time and closes
/// that gap.
fn profile_writeback_allowed(
    edited: bool,
    version_before: u64,
    version_now: u64,
    live_unchanged: bool,
) -> bool {
    edited && version_before == version_now && live_unchanged
}

/// Input check "last press" age text. A tenth of a second
/// while fresh (the 100 ms tick), whole seconds past a
/// minute (the 1 s tick), whole minutes past an hour.
fn press_age_text(ago_secs: f64) -> String {
    // Same floor as fmt_cps/fmt_ms/clock: negative printed
    // "-5.0 s ago" raw, NaN fell through every branch to
    // "0 min ago", and infinity saturated the minute count.
    let ago_secs = if ago_secs.is_finite() {
        ago_secs.max(0.0)
    } else {
        0.0
    };
    if ago_secs <= 60.0 {
        format!("{ago_secs:.1} s ago")
    } else if ago_secs < 3600.0 {
        format!("{} s ago", ago_secs.floor() as u64)
    } else {
        format!("{} min ago", (ago_secs / 60.0).floor() as u64)
    }
}

/// Hero CPS readout. One decimal at normal rates, but a
/// slow rate must not round to a false "0.0" while clicks
/// are landing (intervals run to 3 600 000 ms = 0.000278
/// CPS): below the one-decimal floor it uses the shared
/// `fmt_cps` ladder. A true zero (idle / no run yet) and
/// non-finite values still read plain "0.0".
fn hero_cps_text(cps: f64) -> String {
    if !cps.is_finite() || cps <= 0.0 {
        "0.0".to_string()
    } else if cps < 0.05 {
        fmt_cps(cps)
    } else {
        format!("{cps:.1}")
    }
}

/// Does the reported inner size differ from the fixed size
/// enough to owe a correction? Compared against the fixed
/// size itself, never an absolute floor: a work-area clamp
/// can legitimately fix an axis at or below 100 points, and
/// that axis still needs its correction (and its
/// minimize-to-tray arming) to work.
fn frame_size_mismatch(size: (f32, f32), fixed: (f32, f32)) -> bool {
    size.0.is_finite()
        && size.1.is_finite()
        && size.0 > 0.0
        && size.1 > 0.0
        && ((size.0 - fixed.0).abs() > 0.5 || (size.1 - fixed.1).abs() > 0.5)
}

/// Has the window been seen at (approximately) its fixed
/// size? Same compare-to-fixed rule as
/// `frame_size_mismatch`, with a point of rounding slack.
fn at_fixed_frame_size(size: (f32, f32), fixed: (f32, f32)) -> bool {
    size.0.is_finite()
        && size.1.is_finite()
        && size.0 > 0.0
        && size.1 > 0.0
        && (size.0 - fixed.0).abs() <= 1.0
        && (size.1 - fixed.1).abs() <= 1.0
}

/// A capture answer that must be refused while listening
/// continues, with the toast that explains it. F12 as the
/// press TARGET is refused: the engine would inject F12,
/// and with Ctrl+Shift held that self-triggers the
/// emergency stop. (A hand-edited config carrying F12 as
/// target is reset by the config clamp the same way. F12
/// as the trigger stays allowed — the chord is distinct
/// from the plain key.)
fn capture_rejection(is_trigger: bool, target: PressTarget) -> Option<&'static str> {
    if !is_trigger && target == (PressTarget::Key { key: 0x7B }) {
        Some(
            "F12 can't be the click target — Ctrl + Shift + F12 is the emergency stop. Press another key.",
        )
    } else {
        None
    }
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
/// Two-panel layout parameters for one tab: measurement slots
/// and the estimated row-gap count the flex extra spreads
/// through. The frame is fixed (or work-area-clamped smaller),
/// so there is no tall/wide stretch cap or centring case left.
struct PanelLayout {
    slots: (usize, usize),
    est_gaps: (f32, f32),
    /// Fraction of each panel's flex extra distributed through
    /// row-gap stretch; the rest is explicit space the panel
    /// closure inserts and reports back. Shares plus explicit
    /// fractions sum to 1, so the extra height is distributed
    /// exactly once — never amplified.
    spacing_share: (f32, f32),
    /// Base item spacing per panel (the Clicker setup panel
    /// runs tighter so its fixed Where section gets the room).
    base_spacing: (f32, f32),
    /// Both panels take the smaller stretch, so section
    /// headers line up row for row across the panels
    /// (Settings); the taller panel keeps a few points of
    /// dead space at its bottom instead.
    equal_stretch: bool,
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
    /// Current fixed size for the monitor the window is on:
    /// 960x660 normally, work-area-clamped only when that cannot
    /// fit. Updated live on monitor/scaling/taskbar changes.
    fixed_size: (f32, f32),
    /// Last exact-size correction sent to the OS. Physical-pixel
    /// rounding can leave the reported logical size a fraction
    /// away from the request; without this throttle that would
    /// re-send InnerSize every frame and keep the UI awake.
    last_frame_correction: Option<Instant>,
    /// The reported size still differs from the fixed size:
    /// a correction retry is owed. Folded into the live
    /// repaint watchdog (`LiveText::frame_pending`) so the
    /// retry cannot be dropped with a delayed repaint.
    frame_mismatch_pending: bool,
    /// The frame's position still needs clamping into the
    /// monitor work area (first placement, fixed-size change,
    /// show/restore). Cleared once checked; normal user
    /// positioning is never fought frame by frame.
    frame_position_pending: bool,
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
    /// Measured natural content height per layout slot: the
    /// height the content takes with no flex distribution.
    /// Flex extra is panel height minus this, computed fresh
    /// every frame; the measurement itself subtracts the
    /// applied distribution, so it stays true at any size.
    /// Estimates seed frame 1; measurement corrects them on
    /// frame 2.
    panel_natural: [f32; 13],
    /// Last frame's two-panel geometry for layout regression
    /// tests: (content top, content bottom drawn, inner height)
    /// per panel, plus the Clicker setup sections' rects, the
    /// route rows' button rects and the warning banner rect.
    pub(crate) panel_spans: [(f32, f32, f32); 2],
    pub(crate) section_rects: [Option<egui::Rect>; 3],
    pub(crate) route_button_rects: Vec<(Option<egui::Rect>, egui::Rect)>,
    pub(crate) warning_rect: Option<egui::Rect>,
    pub(crate) divider_ys: Vec<f32>,
    /// Test-only: force the row-gap stretch (gap-count probe).
    #[cfg(test)]
    flex_stretch_override: Option<f32>,
    /// Measured height of everything in the Clicker setup
    /// panel except the Where details viewport (Click, both
    /// dividers, Where header, Stop-after). The viewport takes
    /// the rest of the inner height, so switching Where mode
    /// can never move the Click rows or the limits. Measured
    /// from the previous frame; the seed only shapes frame 1.
    where_rest: f32,
    /// Profile-card UI state: the pending save name typed in
    /// the card's field, and the transient confirmation the
    /// card shows after a save/load/delete (expiry-checked).
    profile_name: String,
    profile_notice: Option<(String, Instant)>,
    /// Destructive profile action armed for its confirming
    /// second click, with when it was armed (5 s expiry).
    profile_armed: Option<(ProfileArmed, Instant)>,
    /// Profile action clicked last frame, executed at the top
    /// of the next Profiles draw so the saved list and notice
    /// refresh in the same frame the action lands.
    pending_profile_action: Option<ProfileAction>,
    /// Update check/install surface (banner, dialog, worker).
    update: UpdateUi,
    /// The startup update check has been kicked off (once).
    update_check_started: bool,
    /// Healthy-start confirmation for a just-installed update:
    /// when the first logic pass ran; confirmation (and the
    /// rollback copy's deletion) waits until the app has run
    /// healthily for a few seconds, not just reached logic.
    update_confirm_since: Option<Instant>,
    update_confirmed: bool,
}

/// Windows system fonts used only for glyphs the bundled
/// subset lacks (accented Latin, Arabic/Persian, Greek,
/// Cyrillic, Hebrew). Read from the Fonts folder at startup;
/// a missing or unreadable file just leaves that fallback
/// out. Empty off Windows (headless tests render with the
/// subset alone, as before).
#[cfg(windows)]
fn system_fallback_fonts() -> Vec<(String, Vec<u8>)> {
    let root = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    let dir = root.join("Fonts");
    ["segoeui.ttf", "tahoma.ttf", "arial.ttf"]
        .iter()
        .filter_map(|file| {
            let data = std::fs::read(dir.join(file)).ok()?;
            // A real system font is well under this; the cap
            // only stops a hostile replacement file from being
            // slurped whole at startup.
            (data.len() <= 8 * 1024 * 1024).then(|| (file.to_string(), data))
        })
        .collect()
}

#[cfg(not(windows))]
fn system_fallback_fonts() -> Vec<(String, Vec<u8>)> {
    Vec::new()
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shared: Arc<SharedState>) -> Self {
        Self::with_ctx(&cc.egui_ctx, shared)
    }

    /// Build the app on any egui context (the window's, or a headless
    /// one in the screenshot tests).
    pub fn with_ctx(ctx: &egui::Context, shared: Arc<SharedState>) -> Self {
        // The Inter SemiBold subset ships with the exe and draws
        // the whole UI (eframe's default fonts are off). It has
        // no glyphs past ASCII + UI symbols, so a profile or
        // window name with other letters (café, Persian, Greek)
        // drew as missing-glyph boxes even though the name
        // itself was kept and matched correctly. Windows' own
        // fonts ride behind it as fallback — only glyphs the
        // subset lacks ever reach them, so the UI itself is
        // unchanged, and nothing is bundled.
        let mut fonts = egui::FontDefinitions::empty();
        fonts.font_data.insert(
            "inter-semibold".to_owned(),
            std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
                "../../assets/Inter-SemiBold-Subset.ttf"
            ))),
        );
        let mut chain = vec!["inter-semibold".to_string()];
        for (name, data) in system_fallback_fonts() {
            fonts.font_data.insert(
                name.clone(),
                std::sync::Arc::new(egui::FontData::from_owned(data)),
            );
            chain.push(name);
        }
        for family in [
            egui::FontFamily::Proportional,
            egui::FontFamily::Monospace,
            egui::FontFamily::Name("bold".into()),
        ] {
            fonts.families.insert(family, chain.clone());
        }
        ctx.set_fonts(fonts);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);

        let cfg = lock_read(&shared.config);
        let dark = cfg.app.dark_theme;
        let on_top = cfg.app.always_on_top;
        let start_minimized = cfg.app.start_minimized || LAUNCH_TO_TRAY.load(Ordering::SeqCst);
        // The exact fixed size main created the window with.
        // Saved sizes are ignored by design; headless tests fall
        // back to the same work-area resolver.
        let fixed_size = initial_window()
            .unwrap_or_else(|| fixed_window_size(crate::system::window_work_area_capacity()));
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
            fixed_size,
            last_frame_correction: None,
            frame_mismatch_pending: false,
            // First placement can park the frame partly
            // outside the work area; correct it once shown.
            frame_position_pending: true,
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
            panel_natural: [
                511.0, 486.0, 436.0, 433.0, 460.0, 461.0, 1050.0, 860.0, 1140.0, 500.0, 400.0,
                486.0, 486.0,
            ],
            panel_spans: [(0.0, 0.0, 0.0); 2],
            section_rects: [None; 3],
            route_button_rects: Vec::new(),
            warning_rect: None,
            divider_ys: Vec::new(),
            #[cfg(test)]
            flex_stretch_override: None,
            where_rest: 392.0, // 486 inner - 94 details at 960x660
            profile_name: String::new(),
            profile_notice: None,
            profile_armed: None,
            pending_profile_action: None,
            update: UpdateUi::default(),
            update_check_started: false,
            update_confirm_since: None,
            // Confirmation is only owed when a pending marker
            // names THIS version; every ordinary launch is
            // already confirmed and pays no tick for it.
            update_confirmed: !std::env::current_exe()
                .ok()
                .and_then(|exe| crate::update::pending_unconfirmed(&exe))
                .is_some_and(|v| {
                    crate::update::version_cmp(&v, crate::update::CURRENT_VERSION)
                        == Some(std::cmp::Ordering::Equal)
                }),
        }
    }

    fn say(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    // ------------------------------------------------------------------
    // Exit / save / tray
    // ------------------------------------------------------------------

    fn exit_app(&mut self, ctx: &egui::Context) {
        // A download cancels cleanly (bytes live in memory);
        // the verify/swap seconds refuse quit instead of
        // stranding a half-installed update. The status check
        // alone races: the worker can commit to installing
        // after the last poll folded its phase in, while this
        // frame still shows Downloading. cancel_for_exit
        // claims cancellation atomically against that commit
        // (see InstallGate in update_ui.rs) — false means the
        // swap already started and quit must wait.
        if matches!(
            self.update.status(),
            crate::update::UpdateStatus::Verifying { .. }
                | crate::update::UpdateStatus::Installing { .. }
        ) || !self.update.cancel_for_exit()
        {
            self.say("The update is installing — one moment.");
            self.show_window(ctx);
            return;
        }
        self.shared.request_exit();
        self.disarm_capture();
        engine::release_all_buttons(&self.shared);
        // Leaving while a named auto-switch profile is active
        // must not make it permanent: the pre-switch setup is
        // what gets saved.
        self.shared.auto_restore();
        self.save_now();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Act on what the update surface decided. Installing is
    /// re-checked against a live run here too: the dialog
    /// button is disabled while running, but a run can start
    /// between the frame that drew it and the click landing.
    fn handle_update_event(&mut self, ctx: &egui::Context, event: UpdateEvent) {
        match event {
            UpdateEvent::Installed(exe) => {
                // Save first (settings/profiles untouched by the
                // swap itself), reopen the new exe, then close:
                // it waits for this copy to free the
                // single-instance claim.
                self.save_now();
                match crate::update::relaunch_updated(&exe) {
                    Ok(()) => {
                        self.update.finish_install();
                        self.exit_app(ctx);
                    }
                    Err(e) => {
                        crate::diag::log(&format!("Klick: update reopen failed: {e}"));
                        // Leave Installing: the exit guard refuses
                        // quit while installing, and the install
                        // itself already finished.
                        self.update.finish_install();
                        self.say("The update is installed. Close and open Klick to use it.");
                    }
                }
            }
            UpdateEvent::InstallRequested => {
                if self.shared.is_running() {
                    self.say("Stop clicking first, then install the update.");
                } else {
                    // The worker claims the exe under the run
                    // lock right before the swap (a hotkey run
                    // starting mid-download refuses the swap,
                    // and no run can start during it).
                    let claim_shared = self.shared.clone();
                    let release_shared = self.shared.clone();
                    self.update.start_install(
                        ctx,
                        Arc::new(move || claim_shared.claim_update_install()),
                        Arc::new(move || release_shared.release_update_install()),
                    );
                }
            }
            UpdateEvent::Dismissed(version) => {
                lock_write(&self.shared.config).app.update_dismissed = version;
                self.mark_dirty();
            }
        }
    }

    /// Save now; false when the write failed (the caller
    /// on an exit path at least logs it honestly — the
    /// deferred retry cannot run once the app is closing).
    fn save_now(&mut self) -> bool {
        self.shared.sync_profile_to_config();
        {
            let mut cfg = lock_write(&self.shared.config);
            // The frame is fixed and saved sizes are ignored on
            // load; keep the compatibility fields truthful anyway
            // (the current fixed/clamped size, never a transient
            // OS size from a monitor move).
            cfg.app.window_w = self.fixed_size.0;
            cfg.app.window_h = self.fixed_size.1;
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
            false
        } else {
            if self.save_failures > 0 {
                crate::diag::log("Klick: config save recovered");
                self.save_failures = 0;
            }
            self.save_error = None;
            true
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

    fn profile_say(&mut self, msg: String) {
        self.profile_notice = Some((msg, Instant::now()));
    }

    /// Is this destructive action armed and still fresh?
    fn profile_is_armed(&self, armed: &ProfileArmed) -> bool {
        self.profile_armed
            .as_ref()
            .is_some_and(|(a, at)| a == armed && at.elapsed() < Duration::from_secs(5))
    }

    /// Save / load / delete named profiles. The Profiles tab
    /// queues these; they run at the top of its next draw so
    /// the saved list refreshes in the same frame. Every path
    /// reports through the card's notice line and never touches
    /// a live run. Overwriting or deleting takes a second,
    /// confirming click (the Reset all pattern) — no silent
    /// data loss.
    fn profile_action(&mut self, action: ProfileAction) {
        if self.shared.is_running() {
            self.profile_armed = None;
            self.profile_say(
                "Stop the run first — a profile cannot change a live setup.".to_string(),
            );
            return;
        }
        match action {
            ProfileAction::Save => {
                let name = self.profile_name.trim().to_string();
                if name.is_empty() {
                    self.profile_say("Type a profile name first.".to_string());
                    return;
                }
                let safe = match crate::profiles::validate_name(&name) {
                    Ok(safe) => safe,
                    Err(why) => {
                        self.profile_say(why.to_string());
                        return;
                    }
                };
                if crate::profiles::profile_exists(&safe)
                    && !self.profile_is_armed(&ProfileArmed::Overwrite(safe.clone()))
                {
                    self.profile_armed =
                        Some((ProfileArmed::Overwrite(safe.clone()), Instant::now()));
                    self.profile_say(format!(
                        "Profile “{safe}” already exists. Press Save again to overwrite it."
                    ));
                    return;
                }
                self.profile_armed = None;
                // Re-check after the disk probe: a run that
                // started meanwhile locks profile changes.
                if self.shared.is_running() {
                    self.profile_say(
                        "Stop the run first — a profile cannot change a live setup.".to_string(),
                    );
                    return;
                }
                let profile = lock_read(&self.shared.profile).clone();
                match crate::profiles::save_profile(&safe, &profile) {
                    Ok(()) => {
                        self.profile_name = safe.clone();
                        self.profile_say(format!("Saved profile “{safe}”."));
                    }
                    Err(e) => {
                        crate::diag::log(&format!("Klick: profile save failed: {e}"));
                        self.profile_say("The profile could not be saved.".to_string());
                    }
                }
            }
            ProfileAction::LoadNamed(name) => {
                self.profile_armed = None;
                match crate::profiles::load_profile(&name) {
                    Some(profile) => {
                        // The swap re-checks `is_running` under
                        // the transition lock, so a run that
                        // started during the disk read is never
                        // swapped under.
                        if self.shared.replace_profile_if_stopped(profile) {
                            self.mark_dirty();
                            self.profile_say(format!(
                                "Loaded profile “{name}”. Your previous setup was replaced."
                            ));
                        } else {
                            self.profile_say(
                                "Stop the run first — a profile cannot change a live setup."
                                    .to_string(),
                            );
                        }
                    }
                    None => {
                        // A file that exists but does not load
                        // (damaged, or another format version)
                        // is not "no profile saved" — saying so
                        // sends the user hunting for a file that
                        // is right there in the list.
                        if crate::profiles::profile_exists(&name) {
                            self.profile_say(format!(
                                "Profile “{name}” could not be read — its file may be damaged or from another version."
                            ));
                        } else {
                            self.profile_say(format!("No profile named “{name}” is saved."));
                        }
                    }
                }
            }
            ProfileAction::DeleteNamed(name) => {
                if !self.profile_is_armed(&ProfileArmed::Delete(name.clone())) {
                    self.profile_armed = Some((ProfileArmed::Delete(name.clone()), Instant::now()));
                    self.profile_say(format!("Press Delete again to delete profile “{name}”."));
                    return;
                }
                self.profile_armed = None;
                if self.shared.is_running() {
                    self.profile_say(
                        "Stop the run first — a profile cannot change a live setup.".to_string(),
                    );
                    return;
                }
                if crate::profiles::delete_profile(&name) {
                    self.profile_say(format!("Deleted profile “{name}”."));
                } else if crate::profiles::profile_exists(&name) {
                    // Still there: locked or read-only, not missing.
                    self.profile_say(format!(
                        "Profile “{name}” could not be deleted — its file may be locked or read-only."
                    ));
                } else {
                    self.profile_say(format!("No profile named “{name}” is saved."));
                }
            }
        }
    }

    fn toggle_run(&mut self) {
        if self.shared.is_running() {
            self.shared.stop(None);
        } else {
            self.shared.start();
        }
    }

    /// Keep the fixed frame matched to the monitor the window is
    /// on now. Moving to a display whose work area cannot contain
    /// 960x660 clamps the fixed size to what fits; moving back
    /// restores exactly 960x660. Min and max are always the same
    /// value, and resizable/maximize/fullscreen are re-asserted
    /// off if the OS ever reports them (snap shortcuts, DPI
    /// transitions). Hidden/minimized windows get the new limits
    /// immediately and the exact size when shown again, so a tray
    /// restore never flashes the wrong frame. Position is
    /// clamped into the work area on a fixed-size change and
    /// on show/restore/initial placement — size clamping alone
    /// left the origin partly outside after a taskbar/monitor
    /// change while hidden — but never fought frame by frame
    /// against normal user positioning.
    fn refresh_fixed_frame(&mut self, ctx: &egui::Context) {
        let (minimized, maximized, fullscreen, rect) = ctx.input(|i| {
            let v = i.viewport();
            (
                v.minimized.unwrap_or(false),
                v.maximized.unwrap_or(false),
                v.fullscreen.unwrap_or(false),
                v.inner_rect,
            )
        });
        if maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        }
        if fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }

        // No capacity reading: keep the current fixed size,
        // but still run the size/position corrections below
        // (the position clamp does its own monitor lookup),
        // or a pending correction would retry forever.
        let fixed = crate::system::window_work_area_capacity()
            .map(|capacity| fixed_window_size(Some(capacity)))
            .unwrap_or(self.fixed_size);
        let old = self.fixed_size;
        let changed = (fixed.0 - old.0).abs() > 0.5 || (fixed.1 - old.1).abs() > 0.5;
        if changed {
            self.fixed_size = fixed;
            // Relax both limits outward before pinning them to the
            // new exact size. Sending a larger minimum while the
            // old smaller maximum is still active (or the reverse
            // on the other axis) can make winit clamp/reject one
            // command when a monitor move grows one axis and
            // shrinks the other.
            ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(
                old.0.min(fixed.0),
                old.1.min(fixed.1),
            )));
            ctx.send_viewport_cmd(egui::ViewportCommand::MaxInnerSize(egui::vec2(
                old.0.max(fixed.0),
                old.1.max(fixed.1),
            )));
            let size = egui::vec2(fixed.0, fixed.1);
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(size));
            ctx.send_viewport_cmd(egui::ViewportCommand::MaxInnerSize(size));
            // The new size can push the existing origin out
            // of the work area (or the change happened while
            // hidden/minimized): position correction is owed
            // once the window is shown at the new size.
            self.frame_position_pending = true;
            self.frame_mismatch_pending = true;
        }

        if !self.window_visible || minimized || maximized || fullscreen {
            return;
        }
        if let Some(rect) = rect {
            let size = (rect.width(), rect.height());
            // Compared to the fixed size, not an absolute
            // 100-point floor: a clamped axis at or below
            // 100 still owes its correction.
            let mismatch = frame_size_mismatch(size, self.fixed_size);
            self.frame_mismatch_pending = mismatch;
            let due = changed
                || self
                    .last_frame_correction
                    .is_none_or(|at| at.elapsed() >= Duration::from_millis(250));
            if mismatch && due {
                self.last_frame_correction = Some(Instant::now());
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                    self.fixed_size.0,
                    self.fixed_size.1,
                )));
                // Resizing can move the origin out of the
                // work area; re-check position after it.
                // The retry itself rides the live-repaint
                // watchdog (`frame_pending`, 260 ms), not a
                // standalone delayed repaint egui can drop.
                self.frame_position_pending = true;
            }
        }
        if self.frame_position_pending && crate::system::clamp_own_window_into_work_area() {
            self.frame_position_pending = false;
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.pick = None;
        crate::hotkey::set_pick_active(false);
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.window_visible = true;
        // A tray restore gets its exact-size correction now, not
        // after the anti-spin throttle.
        self.last_frame_correction = None;
        // The monitor/taskbar may have changed while hidden
        // in the tray, leaving the origin partly outside the
        // work area: clamp position on show.
        self.frame_position_pending = true;
        self.refresh_fixed_frame(ctx);
        ctx.request_repaint();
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
        let key_press = hook_key.or(polled_key);
        let key = key_press.map(|press| PressTarget::Key { key: press.vk });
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
        // The press-time stamp decides: a fast chord released
        // before this poll used to read as plain F12 because
        // the modifiers were already up. Modifiers still held
        // (hook latches, not egui — egui only sees keys while
        // focused) remain the fallback.
        if let Some(press) = key_press {
            let modifiers_now = ctx.input(|i| i.modifiers.ctrl && i.modifiers.shift)
                || crate::hotkey::emergency_modifiers_held();
            if target == Some(PressTarget::Key { key: press.vk })
                && crate::hotkey::capture_is_emergency_chord(press, modifiers_now)
            {
                return;
            }
        }
        // F12 as the press target is refused (keep listening):
        // injected F12 with Ctrl+Shift held would self-trigger
        // the emergency stop.
        if let Some(target) = target {
            if let Some(rejection) = capture_rejection(is_trigger, target) {
                self.say(rejection);
                return;
            }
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
        // Clear any owed auto-switch restore first, or the
        // watcher writes the pre-switch setup back over the
        // defaults below.
        self.shared.auto_restore();
        let mut fresh = Profile::default();
        fresh.clamp();
        *lock_write(&self.shared.profile) = fresh.clone();
        {
            let mut cfg = lock_write(&self.shared.config);
            cfg.setup = fresh;
            let app = AppSettings {
                window_w: self.fixed_size.0,
                window_h: self.fixed_size.1,
                ..AppSettings::default()
            };
            cfg.app = app;
        }
        self.shared.bump_profile_version();
        let app = lock_read(&self.shared.config).app.clone();
        self.apply_app_settings(ctx, &app);
        // Defaults include Start with Windows OFF: unregister
        // it, or the toast lies while sign-in launch stays.
        let windows_off = if crate::startup::set_start_with_windows(false) {
            self.start_with_windows = false;
            true
        } else {
            self.start_with_windows = crate::startup::is_start_with_windows();
            !self.start_with_windows
        };
        // All-time totals reset with everything else: they
        // live in the config, which was just defaulted above.
        self.profile_armed = None;
        self.pending_profile_action = None;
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
        if windows_off {
            self.say("Settings reset to defaults.");
        } else {
            self.say("Settings reset. Start with Windows could not be turned off.");
        }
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

    /// All-time totals for the hero line: what finished runs
    /// banked in the config, plus the live run while it runs.
    fn all_time_totals(&self, running: bool, run_clicks: u64, elapsed_s: f64) -> (u64, u64) {
        let (clicks, seconds, fraction_ms) = {
            let cfg = lock_read(&self.shared.config);
            (
                cfg.app.session_clicks,
                cfg.app.session_seconds,
                cfg.app.session_fraction_ms,
            )
        };
        if running {
            let live_ms = u64::from(fraction_ms) + (elapsed_s.max(0.0) * 1000.0) as u64;
            (
                clicks.saturating_add(run_clicks),
                seconds.saturating_add(live_ms / 1000),
            )
        } else {
            (clicks, seconds)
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
            profile_notice_active: self.tab == Tab::Profiles
                && (self
                    .profile_notice
                    .as_ref()
                    .is_some_and(|(_, at)| at.elapsed() < Duration::from_millis(5250))
                    || self
                        .profile_armed
                        .as_ref()
                        .is_some_and(|(_, at)| at.elapsed() < Duration::from_millis(5250))),
            settings_tab: self.tab == Tab::Settings,
            last_press_age_ms: {
                let last = crate::hotkey::LAST_PRESS_MS.load(Ordering::Relaxed);
                (last != 0).then(|| crate::hotkey::monotonic_ms().saturating_sub(last))
            },
            trigger_held: crate::hotkey::TRIGGER_DOWN.load(Ordering::Relaxed)
                || crate::hotkey::target_down(&trigger),
            frame_pending: self.frame_mismatch_pending || self.frame_position_pending,
            save_pending: self.shared.dirty.load(Ordering::SeqCst),
            update_unconfirmed: !self.update_confirmed,
        };
        let interval = live_repaint_interval(live);
        if let Some(interval) = interval {
            ctx.request_repaint_after(interval);
        }
        // Independent watchdog: egui's delayed repaint can be
        // dropped inside egui/eframe, which froze the Input
        // check age until the mouse moved. The watchdog wakes
        // the UI through the immediate path at the same tick.
        crate::state::arm_ui_tick(interval, &self.shared);
    }

    // ------------------------------------------------------------------
    // Chrome
    // ------------------------------------------------------------------

    fn header(&mut self, ui: &mut Ui, dark: bool) {
        // Title bar: mark + wordmark left (wordmark hides
        // first when narrow), the tab switch as a view pill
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
            widgets::paint_left_centered(
                &painter,
                rect.left() + 36.0,
                rect.center().y,
                "Klick",
                egui::FontId::new(15.0, egui::FontFamily::Name("bold".into())),
                theme::strong_text(dark),
            );
        }
        // Pill dead centre, as wide as the logo (left) and status
        // chip (right) allow: at 380 the old fixed 180 squeezed the
        // three labels into each other.
        let status_text = if running { "Clicking" } else { "Ready" };
        let status_w = widgets::ink_width(
            &painter,
            status_text,
            egui::FontId::new(11.0, egui::FontFamily::Name("bold".into())),
        ) + 31.8;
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
            // Priority order: a dead engine first, then the
            // emergency-stop conflict, then save failures.
            // Only the first shows, with a count for the rest:
            // joined into one truncating line, later warnings
            // were invisible except on hover. Startup warnings
            // must be visible on every tab, not only Settings.
            let mut warn_parts: Vec<String> = Vec::new();
            if let Some(warning) = lock_read(&self.shared.startup_warning).clone() {
                warn_parts.push(warning);
            }
            if lock_read(&self.shared.hotkey_conflict).is_some() {
                warn_parts.push("Emergency stop key is taken by another app".to_string());
            }
            if let Some(err) = &self.save_error {
                warn_parts.push(err.clone());
            }
            if warn_parts.is_empty() {
                // Exact-size allocation: allocate_ui_with_layout
                // advances the parent by the child's content
                // width, not the requested width, which collapsed
                // the spacer math when this row went left-to-right.
                let (left_rect, _) =
                    ui.allocate_exact_size(egui::vec2(left_w, 30.0), egui::Sense::hover());
                let mut left_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(left_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                {
                    let ui = &mut left_ui;
                    {
                        ui.spacing_mut().item_spacing.x = gap;
                        if left_w >= 196.0 {
                            ui.label(
                                RichText::new("Emergency stop")
                                    .size(11.5)
                                    .color(theme::faint_text(dark)),
                            );
                        }
                        ui.add(
                            egui::Label::new(
                                theme::bold("Ctrl + Shift + F12", 11.5)
                                    .color(theme::muted_text(dark)),
                            )
                            .truncate(),
                        )
                        .on_hover_text("Emergency stop: Ctrl + Shift + F12");
                    }
                }
            } else {
                let full = warn_parts.join("\n");
                let first = warn_parts[0].clone();
                let more = warn_parts.len() - 1;
                let suffix = if more > 0 {
                    format!("  (+{more} more)")
                } else {
                    String::new()
                };
                // Reserve the count's width so truncation can
                // never eat it.
                let suffix_w = ui
                    .painter()
                    .layout_no_wrap(
                        suffix.clone(),
                        egui::FontId::new(11.5, egui::FontFamily::Proportional),
                        theme::warn(dark),
                    )
                    .size()
                    .x;
                let (left_rect, resp) =
                    ui.allocate_exact_size(egui::vec2(left_w, 30.0), egui::Sense::hover());
                let mut left_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(left_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                {
                    let ui = &mut left_ui;
                    {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.allocate_ui_with_layout(
                            egui::vec2((left_w - suffix_w).max(40.0), 30.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(first).size(11.5).color(theme::warn(dark)),
                                    )
                                    .truncate(),
                                );
                            },
                        );
                        if more > 0 {
                            ui.label(RichText::new(suffix).size(11.5).color(theme::warn(dark)));
                        }
                    }
                }
                resp.on_hover_text(full);
            }
            // Left-to-right with a computed spacer: the old
            // right-to-left group registered GitHub before
            // Telegram, against the painted order.
            ui.add_space((width - left_w - right_w).max(0.0));
            enabled_ui(ui, !self.capture_blocks_input, |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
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
                ui.add_space(FOOTER_ICON_SEP);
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
            });
            ui.add_space(FOOTER_GROUP_GAP);
            ui.allocate_ui_with_layout(
                egui::vec2(version_w, 30.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_size(egui::vec2(version_w, 30.0));
                    ui.label(
                        RichText::new(version)
                            .size(10.5)
                            .color(theme::faint_text(dark)),
                    );
                },
            );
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
            // Edges on the panel grid (x16..window-16) at every
            // width; the old centred 760 aligned with nothing.
            .anchor(egui::Align2::LEFT_TOP, egui::vec2(16.0, 66.0))
            .show(ctx, |ui| {
                ui.set_width((window_w - 32.0).max(200.0));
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
                            // Text centred on the same line as
                            // Cancel (it was top-aligned, ~9pt
                            // above the button's centre).
                            let text_h = ui
                                .painter()
                                .layout(
                                    text.clone(),
                                    egui::FontId::new(12.0, egui::FontFamily::Proportional),
                                    theme::strong_text(dark),
                                    text_w,
                                )
                                .size()
                                .y;
                            let row_h = text_h.max(34.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(text_w, row_h),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.set_min_size(egui::vec2(text_w, row_h));
                                    ui.set_max_width(text_w);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(text)
                                                .size(12.0)
                                                .color(theme::strong_text(dark)),
                                        )
                                        .wrap(),
                                    );
                                },
                            );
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
        left: impl FnOnce(&mut Self, &mut Ui, f32, f32, &mut D) -> (f32, Option<f32>),
        right: impl FnOnce(&mut Self, &mut Ui, f32, f32, &mut D) -> (f32, Option<f32>),
    ) {
        let avail = ui.available_size();
        let gap = theme::card_gap();
        let (left_w, right_w) = panel_split(avail.x);
        // Panel inner height: body height minus the panel's own
        // vertical padding (18 top + 18 bottom in widgets::panel)
        // and the scroll frame insets. The frame is fixed (or
        // clamped smaller), so panels simply fill the body; flex
        // extra spreads through row gaps, never pooled in a void,
        // and the panel never exceeds the body height.
        let inner_h = (avail.y - 44.0).max(0.0);
        let panel_h = inner_h + 36.0;
        let extras = (
            self.flex_extra(layout.slots.0, inner_h),
            self.flex_extra(layout.slots.1, inner_h),
        );
        #[cfg_attr(not(test), allow(unused_mut))]
        let mut stretch = (
            (extras.0 * layout.spacing_share.0 / layout.est_gaps.0).clamp(-3.0, 44.0),
            (extras.1 * layout.spacing_share.1 / layout.est_gaps.1).clamp(-3.0, 44.0),
        );
        if layout.equal_stretch {
            let m = stretch.0.min(stretch.1);
            stretch = (m, m);
        }
        #[cfg(test)]
        if let Some(s) = self.flex_stretch_override {
            stretch = (s, s);
        }
        let mut spans = [(0.0, 0.0, 0.0), (0.0, 0.0, 0.0)];
        ui.horizontal_top(|ui| {
            let data = &mut *data;
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.allocate_ui_with_layout(
                egui::vec2(left_w, panel_h),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(left_w);
                    spans[0] = widgets::panel(ui, dark, Some(inner_h), |ui| {
                        ui.spacing_mut().item_spacing.y = layout.base_spacing.0 + stretch.0;
                        let y0 = ui.cursor().top();
                        let (distributed, measure_y1) = left(self, ui, extras.0, inner_h, data);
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
                        ui.spacing_mut().item_spacing.y = layout.base_spacing.1 + stretch.1;
                        let y0 = ui.cursor().top();
                        let (distributed, measure_y1) = right(self, ui, extras.1, inner_h, data);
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
        self.panel_spans = [
            (spans[0].0, spans[0].1, inner_h),
            (spans[1].0, spans[1].1, inner_h),
        ];
    }

    /// Divider that records its line y for layout tests.
    fn divider(&mut self, ui: &mut Ui, dark: bool) {
        self.divider_delta(ui, dark, 0.0);
    }

    fn divider_delta(&mut self, ui: &mut Ui, dark: bool, delta: f32) {
        // divider_flex: (6 + delta/2) top space, then the line
        // at +0.5, plus the item spacing inserted first.
        let y = ui.cursor().top() + ui.spacing().item_spacing.y + 6.5 + delta / 2.0;
        self.divider_ys.push(y);
        widgets::divider_flex(ui, dark, delta);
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
                    // Measured insertion counts (stretch probe):
                    // left 10, not 11. The setup panel does not
                    // flex at all: Click pinned top, Stop-after
                    // pinned bottom, fixed Where between them.
                    est_gaps: (10.0, 13.0),
                    spacing_share: (0.671, 0.0),
                    base_spacing: (4.0, 1.5),
                    equal_stretch: false,
                },
                &mut (p, app),
                |app_self, ui, extra, _inner_h, (p, app)| {
                    // Flex extra: the pad grows into a bigger
                    // target, the rest spreads over the two gaps.
                    // Fractions of the extra, normalized with
                    // the spacing share (0.671) to sum to 1:
                    // pad 0.168 + two gaps 0.0805 each. Same
                    // proportions the layout converged
                    // to, now exact by construction.
                    let pad_grow = (extra * 0.168).clamp(-10.0, 64.0);
                    let gap = (extra * 0.0805).clamp(-6.0, 32.0);
                    enabled_ui(ui, !running, |ui| {
                        app_self.speed_card(ui, dark, p, app, true);
                    });
                    ui.add_space(10.0 + gap);
                    app_self.hero_card(ui, dark, p, true);
                    ui.add_space(8.0 + gap);
                    // The pad keeps its full 58pt: the all-time
                    // line's height is reclaimed from the deck
                    // gaps and hero spacing, not from the pad.
                    app_self.test_pad(ui, dark, p.click.target, 58.0 + pad_grow);
                    // Run warnings are an overlay banner (see
                    // warning_banner): in flow below the pad they
                    // landed below the fold, invisible.
                    let pad_bottom = app_self.pad_rect.map(|r| r.bottom());
                    (pad_grow + 2.0 * gap, pad_bottom)
                },
                |app_self, ui, _extra, inner_h, (p, _app)| {
                    // Fixed-height Where details viewport: Click
                    // pinned at the top, Stop-after pinned at the
                    // bottom, the viewport takes exactly what is
                    // left. Spot/Area/Route/key-target switching
                    // only changes what is inside the viewport
                    // (scrolling internally when it overflows),
                    // never the Click rows or the limits.
                    let details_h = (inner_h - app_self.where_rest).clamp(48.0, 240.0);
                    let top = ui.cursor().top();
                    enabled_ui(ui, !running, |ui| {
                        let x = ui.available_rect_before_wrap();
                        let y = ui.cursor().top();
                        app_self.click_card(ui, dark, p, true);
                        app_self.section_rects[0] = Some(egui::Rect::from_min_max(
                            egui::pos2(x.left(), y),
                            egui::pos2(x.right(), ui.cursor().top()),
                        ));
                        app_self.divider_delta(ui, dark, -8.0);
                        let y = ui.cursor().top();
                        app_self.position_card(ui, dark, p, true, details_h);
                        app_self.section_rects[1] = Some(egui::Rect::from_min_max(
                            egui::pos2(x.left(), y),
                            egui::pos2(x.right(), ui.cursor().top()),
                        ));
                        app_self.divider_delta(ui, dark, -8.0);
                        let y = ui.cursor().top();
                        app_self.limits_card(ui, dark, p, true);
                        app_self.section_rects[2] = Some(egui::Rect::from_min_max(
                            egui::pos2(x.left(), y),
                            egui::pos2(x.right(), ui.cursor().top()),
                        ));
                    });
                    // Re-measure the fixed rest for next frame
                    // (hint wraps at other widths change it).
                    let rest = ui.cursor().top() - top - details_h;
                    if (rest - app_self.where_rest).abs() > 0.75 {
                        app_self.where_rest = rest;
                        ui.ctx().request_repaint();
                    }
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
            ui.add_space(10.0);
            self.hero_card(ui, dark, p, true);
            ui.add_space(8.0);
            self.test_pad(ui, dark, p.click.target, 58.0);
        });
        enabled_ui(ui, !running, |ui| {
            ui.add_space(gap);
            self.click_card(ui, dark, p, false);
            ui.add_space(gap);
            // Same fixed details height as the wide panel, so
            // switching Where mode never moves the limits card
            // in the stack either.
            self.position_card(ui, dark, p, false, WHERE_DETAILS_H);
            ui.add_space(gap);
            self.limits_card(ui, dark, p, false);
        });
        let y1 = ui.cursor().top();
        self.flex_record(ui, 6, y0, y1, 3.0 * (gap - theme::card_gap()));
    }

    /// Run warnings as a foreground overlay, like the notice
    /// banner. In flow below the test pad they landed below
    /// the fold (pad bottom flush with the panel), so the
    /// admin block was invisible except for a scrollbar.
    /// The overlay never moves the pad. It hides while a
    /// capture/pick is listening (the notice banner owns the
    /// top then), so a capture-answering press can never hit
    /// Restart; Restart is also gated on the capture snapshot.
    fn warning_banner(&mut self, ctx: &egui::Context, dark: bool, window_w: f32) {
        if self.tab != Tab::Clicker || self.capture_blocks_input {
            return;
        }
        // Only the proven admin block gets the Restart banner;
        // plain send failures get conditional wording. Showing
        // both duplicated the message and asserted a cause
        // that may not be the real one.
        let blocked =
            self.shared.admin_blocked.load(Ordering::SeqCst) && !crate::system::is_elevated();
        let failures = self.shared.send_failures.load(Ordering::SeqCst);
        if !blocked && failures == 0 {
            return;
        }
        // Align to the panel grid: left panel in two columns,
        // full content width when stacked.
        let content_w = (window_w - 32.0).max(200.0);
        let width = if content_w >= TWO_COL_MIN {
            panel_split(content_w).0
        } else {
            content_w
        };
        let mut restart = false;
        egui::Area::new(Id::unique("kc_warning"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::LEFT_TOP, egui::vec2(16.0, 66.0))
            .show(ctx, |ui| {
                ui.set_width(width);
                let resp = egui::Frame::new()
                    .fill(theme::raised_fill(dark))
                    .stroke(egui::Stroke::new(
                        1.0,
                        theme::warn(dark).gamma_multiply(0.6),
                    ))
                    .corner_radius(16.0)
                    .shadow(theme::panel_shadow(dark))
                    .inner_margin(egui::Margin::symmetric(18, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if blocked {
                            ui.label(
                                theme::bold("Windows is blocking the clicks", 13.0)
                                    .color(theme::warn(dark)),
                            );
                            ui.add_space(2.0);
                            widgets::hint(
                                ui,
                                dark,
                                "The app you're clicking in runs as administrator, so it ignores input from normal apps. Restart Klick as administrator to fix it.",
                            );
                            ui.add_space(8.0);
                            if mini_button(ui, dark, "Restart as administrator", true).clicked()
                            {
                                restart = true;
                            }
                        } else {
                            widgets::hint(
                                ui,
                                dark,
                                "Windows blocked some clicks. If the target app runs as administrator, run Klick as administrator too.",
                            );
                        }
                    });
                self.warning_rect = Some(resp.response.rect);
            });
        if restart && !self.capture_blocks_input {
            if matches!(
                self.update.status(),
                crate::update::UpdateStatus::Verifying { .. }
                    | crate::update::UpdateStatus::Installing { .. }
            ) || !self.update.cancel_for_exit()
            {
                // exit_app would refuse after the elevated copy
                // already spawned, losing the restart silently.
                // The atomic claim runs before the spawn for
                // the same reason; a cancelled UAC prompt
                // leaves the download cancelled, retryable
                // from the dialog.
                self.say("The update is installing — one moment.");
                return;
            }
            self.shared.stop(None);
            self.save_now();
            if crate::system::restart_as_admin() {
                self.exit_app(ctx);
            } else {
                self.say("Restart cancelled.");
            }
        }
    }

    /// A pad that counts every click it receives, from the clicker or
    /// from you, so a setup can be checked without leaving the app.
    fn test_pad(&mut self, ui: &mut Ui, dark: bool, target: PressTarget, height: f32) {
        // CLICK without FOCUSABLE: the pad counts pointer
        // clicks and right-click resets, but Space/Enter on a
        // focused pad did nothing — a dead Tab stop dressed as
        // a button.
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::CLICK);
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
        let hover = widgets::animated_bool(
            ui,
            resp.id.with("hover"),
            resp.hovered() && ui.is_enabled(),
            0.12,
        );
        let hot_amount = widgets::animated_bool(ui, resp.id.with("hot"), hot, 0.16);
        let fill = theme::field_fill(dark)
            .lerp_to_gamma(theme::hover_fill(dark), hover)
            .lerp_to_gamma(theme::accent_soft(dark), hot_amount);
        widgets::rounded(ui, rect, 16.0, fill, egui::Stroke::NONE);
        // Dashed border: the pad is a target, not a button — the
        // dashes say "clicks land here" without shouting. Its
        // corner radius matches the fill exactly; the old 9pt
        // dash arc cut inside the 16pt fill corner and seamed.
        let dash_color = theme::border_strong(dark)
            .lerp_to_gamma(theme::accent2(dark).gamma_multiply(0.8), hot_amount);
        let dash = egui::Stroke::new(1.0, dash_color);
        let painter = ui.painter();
        // One dash pattern walked around the whole perimeter
        // (straights + corner arcs), starting at the top
        // centre so the phase is symmetric left/right and the
        // corners are dashed like the edges. The old version
        // painted solid corner arcs and restarted the pattern
        // per edge, so top/bottom phases disagreed.
        {
            let r = 15.5;
            let inset = rect.shrink(0.5);
            let mut path: Vec<egui::Pos2> = Vec::new();
            let corners = [
                (
                    egui::pos2(inset.right() - r, inset.top() + r),
                    -std::f32::consts::FRAC_PI_2,
                ),
                (egui::pos2(inset.right() - r, inset.bottom() - r), 0.0),
                (
                    egui::pos2(inset.left() + r, inset.bottom() - r),
                    std::f32::consts::FRAC_PI_2,
                ),
                (
                    egui::pos2(inset.left() + r, inset.top() + r),
                    std::f32::consts::PI,
                ),
            ];
            // Start at top centre, walk clockwise.
            path.push(egui::pos2(inset.center().x, inset.top()));
            path.push(egui::pos2(inset.right() - r, inset.top()));
            for (corner_i, (centre, start)) in corners.iter().enumerate() {
                for i in 1..=16 {
                    let a = start + (i as f32 / 16.0) * std::f32::consts::FRAC_PI_2;
                    path.push(egui::pos2(centre.x + r * a.cos(), centre.y + r * a.sin()));
                }
                // Straight to the next corner's arc start is
                // added by the next arc's first point; insert
                // the tangent point explicitly.
                let next = match corner_i {
                    0 => egui::pos2(inset.right(), inset.bottom() - r),
                    1 => egui::pos2(inset.left() + r, inset.bottom()),
                    2 => egui::pos2(inset.left(), inset.top() + r),
                    _ => egui::pos2(inset.center().x, inset.top()),
                };
                path.push(next);
            }
            let mut dist = 0.0f32;
            for pair in path.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let len = a.distance(b);
                if len <= 0.0 {
                    continue;
                }
                // Subdivide so dash boundaries land cleanly.
                let steps = (len / 1.5).ceil() as usize;
                for i in 0..steps {
                    let t0 = i as f32 / steps as f32;
                    let t1 = (i + 1) as f32 / steps as f32;
                    let mid = dist + len * (t0 + t1) / 2.0;
                    if mid % 12.0 < 7.0 {
                        painter.line_segment([a.lerp(b, t0), a.lerp(b, t1)], dash);
                    }
                }
                dist += len;
            }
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
        widgets::paint_centered(
            painter,
            rect.center() - egui::vec2(0.0, 9.0),
            &title,
            egui::FontId::new(13.5, egui::FontFamily::Name("bold".into())),
            theme::strong_text(dark),
        );
        widgets::paint_centered(
            painter,
            rect.center() + egui::vec2(0.0, 11.0),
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
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Status,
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
                // Reserved one-line height, truncating with
                // hover: a long trigger name wrapped to two
                // lines at narrow widths and moved the stats.
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 18.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let w = ui.available_width();
                        ui.set_min_size(egui::vec2(w, 18.0));
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let text_w = ui
                            .painter()
                            .layout_no_wrap(
                                how.clone(),
                                egui::FontId::new(11.5, egui::FontFamily::Proportional),
                                theme::muted_text(dark),
                            )
                            .size()
                            .x
                            .min(w);
                        ui.add_space(((w - text_w) / 2.0).max(0.0));
                        ui.allocate_ui_with_layout(
                            egui::vec2(text_w, 18.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(how.clone())
                                            .size(11.5)
                                            .color(theme::muted_text(dark)),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(how);
                            },
                        );
                    },
                );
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
                        hero_cps_text(show_cps),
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
            // All-time totals: every finished run banks its
            // clicks and time into the settings file, so this
            // line adds up across runs and restarts (the live
            // run counts too, while it runs). One quiet line
            // under the hero numbers; reserved height so
            // toggling nothing ever moves the pad.
            ui.add_space(1.0);
            let (all_clicks, all_seconds) = self.all_time_totals(running, run_clicks, elapsed_s);
            let session_line = format!(
                "All time: {} clicks · {}",
                group(all_clicks),
                clock(all_seconds as f64)
            );
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 16.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_size(egui::vec2(ui.available_width(), 16.0));
                    ui.vertical_centered(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(session_line.clone())
                                    .size(10.5)
                                    .color(theme::faint_text(dark)),
                            )
                            .truncate(),
                        )
                        .on_hover_text(session_line);
                    });
                },
            );
            // Fixed layout: the chart, the progress bar (when a
            // limit is on) and one status line are ALWAYS drawn, idle or
            // running, so starting a run never pushes the test pad and
            // the cards below it down under the pointer.
            ui.add_space(2.0);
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
                // Caption centred on the pill's centre line
                // (it sat ~11pt above it, top-aligned).
                ui.allocate_ui_with_layout(
                    egui::vec2(80.0, 34.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_size(egui::vec2(80.0, 34.0));
                        ui.label(theme::caption("Speed", dark));
                    },
                );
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
                    side_text(ui, dark, side);
                });
                ui.add_space(4.0);
                // Dashed placeholder where the slider sits in
                // Per-second mode: same height, clearly not a
                // control (no thumb, dashed).
                {
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 26.0),
                        egui::Sense::hover(),
                    );
                    let y = rect.center().y;
                    let dash = egui::Stroke::new(2.0, theme::border(dark).gamma_multiply(0.7));
                    let mut x = rect.left() + 10.0;
                    while x < rect.right() - 10.0 {
                        let x2 = (x + 7.0).min(rect.right() - 10.0);
                        ui.painter()
                            .line_segment([egui::pos2(x, y), egui::pos2(x2, y)], dash);
                        x += 12.0;
                    }
                }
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
                // Same total height as Per-second mode (field
                // 40 + 4 + slider/placeholder 26 + 4 + chips
                // 34), so switching units never moves START or
                // the test pad.
            } else {
                let mut cps = p.cps();
                let cps_speed = cps_drag_speed(cps);
                let cps_decimals = cps_field_decimals(cps);
                ui.horizontal(|ui| {
                    let r = big_field(
                        ui,
                        egui::DragValue::new(&mut cps)
                            .range((1000.0 / 3_600_000.0)..=1000.0)
                            .speed(cps_speed)
                            .max_decimals(cps_decimals)
                            .suffix(" CPS"),
                    );
                    if r.changed() {
                        p.set_cps(cps);
                    }
                    let side = format!("= one click every {}", fmt_ms(p.click.interval_ms));
                    side_text(ui, dark, side);
                });
                ui.add_space(4.0);
                let mut slider_cps = p.cps().clamp(0.5, 1000.0);
                let slider = egui::Slider::new(&mut slider_cps, 0.5..=1000.0)
                    .logarithmic(true)
                    .show_value(false);
                ui.spacing_mut().slider_width = ui.available_width();
                // Slider: 6 track in text-14%, accent fill,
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
                // Thumb over the stock handle: 20 accent
                // circle, 2 on-accent ring, soft shadow.
                {
                    let r = slider_resp.rect;
                    let frac = ((slider_cps / 0.5).ln() / (1000.0f64 / 0.5).ln()) as f32;
                    let cx = r.left() + 10.0 + frac.clamp(0.0, 1.0) * (r.width() - 20.0);
                    let c = egui::pos2(cx, r.center().y);
                    // Hover/pressed feedback, eased like the
                    // hand-built buttons.
                    let hover = widgets::animated_bool(
                        ui,
                        slider_resp.id.with("thumb-hover"),
                        slider_resp.hovered() && ui.is_enabled(),
                        0.12,
                    );
                    let pressed = widgets::animated_bool(
                        ui,
                        slider_resp.id.with("thumb-pressed"),
                        slider_resp.dragged() && ui.is_enabled(),
                        0.08,
                    );
                    let radius = 10.0 + 1.0 * hover - 0.5 * pressed;
                    let fill = theme::accent(dark)
                        .lerp_to_gamma(egui::Color32::WHITE, 0.10 * hover)
                        .gamma_multiply(1.0 - 0.08 * pressed);
                    let painter = ui.painter();
                    painter.circle_filled(
                        c + egui::vec2(0.0, 1.0),
                        radius,
                        egui::Color32::from_black_alpha(32),
                    );
                    painter.circle_filled(c, radius, fill);
                    painter.circle_stroke(
                        c,
                        radius - 1.0,
                        egui::Stroke::new(2.0, theme::on_accent(dark).gamma_multiply(0.9)),
                    );
                }
                // Stock slider info carries no name (no .text,
                // which would paint a label): name it here.
                slider_resp.widget_info(|| {
                    egui::WidgetInfo::slider(
                        ui.is_enabled(),
                        slider_cps,
                        "Speed, clicks per second",
                    )
                });
                if slider_resp.has_focus() && ui.is_enabled() {
                    // The custom thumb overpaints the stock
                    // handle, so stock focus paint never showed:
                    // keyboard focus on the slider was invisible.
                    widgets::focus_ring(
                        ui,
                        dark,
                        slider_resp.rect.shrink2(egui::vec2(0.0, 2.0)),
                        11.0,
                        slider_resp.id,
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
            ui.add_space(4.0);

            // What gets pressed.
            let mut start_key_capture = false;
            row_fill(ui, dark, "Press", 76.0, |ui| {
                let listening = self.capture.is_some_and(|c| !c.1);
                let current = if listening {
                    "Press a key…".to_string()
                } else {
                    p.click.target.label()
                };
                // Accent tint while listening, like the hotkey
                // button (it was plain text before).
                let selected = if listening {
                    RichText::new(current).color(theme::accent_text(dark))
                } else {
                    RichText::new(current)
                };
                egui::ComboBox::from_id_salt("kc_target")
                    .width(ui.available_width())
                    .selected_text(selected)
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

            ui.add_space(4.0);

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
            ui.add_space(4.0);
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

    fn position_card(
        &mut self,
        ui: &mut Ui,
        dark: bool,
        p: &mut Profile,
        bare: bool,
        details_h: f32,
    ) {
        let is_key = matches!(p.click.target, PressTarget::Key { .. });
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Where", dark));
            ui.add_space(4.0);
            if is_key {
                // Same total height as segmented + details, hint
                // centred in it: switching to a key target moves
                // nothing outside this section.
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 34.0 + 4.0 + details_h),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_size(egui::vec2(ui.available_width(), 34.0 + 4.0 + details_h));
                        widgets::hint(
                            ui,
                            dark,
                            "Keys go to the focused app; position doesn't apply.",
                        );
                    },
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
            ui.add_space(4.0);
            let can_pick = !self.busy() && !self.shared.is_running();
            let width = ui.available_width();
            // Fixed-height details viewport. Taller details
            // (Area, a route) scroll inside it; the whole tab
            // never scrolls because of Where, and Click /
            // Stop-after never move when the mode switches.
            ui.allocate_ui_with_layout(
                egui::vec2(width, details_h),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_min_size(egui::vec2(width, details_h));
                    ui.set_max_size(egui::vec2(width, details_h));
                    egui::ScrollArea::vertical()
                        .id_salt("kc_where")
                        .auto_shrink([false, false])
                        .max_height(details_h)
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                        )
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            // Scrollbar gutter for the modes that
                            // overflow, so it never covers the
                            // route buttons / Pick button.
                            let gutter = match p.position.mode {
                                PositionMode::Area | PositionMode::Points => 12.0,
                                _ => 0.0,
                            };
                            ui.set_width(width - gutter);
                            ui.set_max_width(width - gutter);
                            match p.position.mode {
                                PositionMode::Cursor => {
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(width, details_h),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.set_min_size(egui::vec2(width, details_h));
                                            widgets::hint(
                                                ui,
                                                dark,
                                                "Clicks wherever the pointer is. The pointer is never moved.",
                                            );
                                        },
                                    );
                                }
                                PositionMode::Fixed => {
                                    let inner_w = ui.available_width();
                                    // Two coord fields + Pick share
                                    // the row, tiled to both edges:
                                    // fields take what Pick leaves.
                                    let pick_w = 118.0;
                                    let field_w =
                                        ((inner_w - pick_w - 16.0) / 2.0).clamp(56.0, 140.0);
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
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(field_w * 2.0 + 8.0, 34.0),
                                                    Layout::left_to_right(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new("No spot yet")
                                                                .size(12.0)
                                                                .color(theme::warn(dark)),
                                                        );
                                                    },
                                                );
                                            }
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if mini_button_w(
                                                    ui,
                                                    dark,
                                                    "Pick on screen",
                                                    pick_w,
                                                )
                                                .clicked()
                                                    && can_pick
                                                {
                                                    self.begin_pick(ui.ctx(), Pick::Fixed);
                                                }
                                            },
                                        );
                                    });
                                    // Reserved hint height: picking a
                                    // spot must not shift the hint
                                    // below it.
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(ui.available_width(), 18.0),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.set_min_size(egui::vec2(
                                                ui.available_width(),
                                                18.0,
                                            ));
                                            if p.position.fixed.is_none() {
                                                widgets::hint(
                                                    ui,
                                                    dark,
                                                    "Until a spot is picked, it clicks at the pointer.",
                                                );
                                            }
                                        },
                                    );
                                }
                                PositionMode::Area => {
                                    // Four label-over-field columns:
                                    // the 2x2 inline grid pushed the
                                    // hint/Pick row below the fixed
                                    // viewport, half-clipped.
                                    ui.columns(4, |cols| {
                                        num_i32_stacked(
                                            &mut cols[0],
                                            dark,
                                            "Left",
                                            &mut p.position.area_x,
                                            -20_000..=20_000,
                                        );
                                        num_i32_stacked(
                                            &mut cols[1],
                                            dark,
                                            "Top",
                                            &mut p.position.area_y,
                                            -20_000..=20_000,
                                        );
                                        num_i32_stacked(
                                            &mut cols[2],
                                            dark,
                                            "Width",
                                            &mut p.position.area_w,
                                            1..=20_000,
                                        );
                                        num_i32_stacked(
                                            &mut cols[3],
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
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if mini_button(ui, dark, "Pick on screen", can_pick)
                                                    .clicked()
                                                {
                                                    self.begin_pick(ui.ctx(), Pick::AreaFirst);
                                                }
                                            },
                                        );
                                    });
                                }
                                PositionMode::Points => {
                                    let mut remove = None;
                                    let mut move_up = None;
                                    let n = p.position.points.len();
                                    if n > 0 {
                                        let inner_w = ui.available_width();
                                        // index + X + Y + Move up
                                        // (placeholder on the first
                                        // row, so Remove never
                                        // shifts) + Remove on the
                                        // gutter edge; coord fields
                                        // take the rest. Buttons are
                                        // hand-painted at exact
                                        // widths: the stock text
                                        // button overflowed its
                                        // allocation and the two
                                        // hit rects overlapped.
                                        let field_w = ((inner_w
                                            - 18.0
                                            - 62.0
                                            - 54.0
                                            - 32.0)
                                            / 2.0)
                                            .clamp(54.0, 120.0);
                                        for (i, pt) in
                                            p.position.points.iter_mut().enumerate()
                                        {
                                            let mut rects = (None, egui::Rect::NOTHING);
                                            // Left-to-right with a
                                            // computed spacer, so Tab
                                            // reaches Move up before
                                            // Remove (the old
                                            // right-to-left block
                                            // registered Remove first).
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 0.0;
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
                                                ui.add_space(8.0);
                                                coord_w(ui, "X ", &mut pt.x, field_w);
                                                ui.add_space(8.0);
                                                coord_w(ui, "Y ", &mut pt.y, field_w);
                                                let spacer = (inner_w
                                                    - 18.0
                                                    - 8.0
                                                    - field_w
                                                    - 8.0
                                                    - field_w
                                                    - 62.0
                                                    - 8.0
                                                    - 54.0)
                                                    .max(0.0);
                                                ui.add_space(spacer);
                                                if i > 0 {
                                                    let r = text_button_exact(
                                                        ui,
                                                        dark,
                                                        "Move up",
                                                        &format!("Move point {} up", i + 1),
                                                        theme::muted_text(dark),
                                                        62.0,
                                                    );
                                                    rects.0 = Some(r.rect);
                                                    if r.clicked() {
                                                        move_up = Some(i);
                                                    }
                                                } else {
                                                    ui.allocate_exact_size(
                                                        egui::vec2(62.0, 34.0),
                                                        egui::Sense::hover(),
                                                    );
                                                }
                                                ui.add_space(8.0);
                                                let r = text_button_exact(
                                                    ui,
                                                    dark,
                                                    "Remove",
                                                    &format!("Remove point {}", i + 1),
                                                    theme::danger(dark),
                                                    54.0,
                                                );
                                                rects.1 = r.rect;
                                                if r.clicked() {
                                                    remove = Some(i);
                                                }
                                            });
                                            self.route_button_rects.push(rects);
                                            if i + 1 < n {
                                                ui.add_space(6.0);
                                            }
                                        }
                                    }
                                    apply_route_action(
                                        &mut p.position.points,
                                        remove,
                                        move_up,
                                    );
                                    if n == 0 {
                                        widgets::hint(
                                            ui,
                                            dark,
                                            "No points yet. Each click goes to the next point.",
                                        );
                                    }
                                    ui.add_space(4.0);
                                    // Tiled to both content edges,
                                    // like the About buttons.
                                    let inner_w = ui.available_width();
                                    let half_w = (inner_w - 8.0) / 2.0;
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        if quiet_button(
                                            ui,
                                            dark,
                                            "Add point",
                                            can_pick && n < 64,
                                            Some(half_w),
                                            None,
                                            false,
                                        )
                                        .clicked()
                                        {
                                            self.begin_pick(ui.ctx(), Pick::Point);
                                        }
                                        if quiet_button(
                                            ui,
                                            dark,
                                            "Clear",
                                            n > 0,
                                            Some(half_w),
                                            None,
                                            false,
                                        )
                                        .clicked()
                                        {
                                            p.position.points.clear();
                                        }
                                    });
                                    ui.add_space(8.0);
                                    // Always drawn (disabled under 2
                                    // points) so adding the second
                                    // point never shifts the hint.
                                    enabled_ui(ui, p.position.points.len() >= 2, |ui| {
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
                                    });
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
                },
            );
        });
    }

    fn limits_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Stop after", dark));
            ui.add_space(4.0);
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
                    let field_w = (width - 40.0 - 8.0 - label_w - 12.0).clamp(92.0, 196.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        widgets::switch(ui, dark, label, on);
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
            ui.add_space(6.0);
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
            // Reserved whether or not a limit is on: toggling
            // one must not move anything below (in the wide
            // panel it would shrink the Where viewport).
            ui.add_space(4.0);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 18.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_size(egui::vec2(ui.available_width(), 18.0));
                    if !p.repeat.limit_clicks && !p.repeat.limit_time {
                        widgets::hint(ui, dark, "Off: runs until you stop it.");
                    }
                },
            );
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
                    est_gaps: (9.0, 9.0),
                    spacing_share: (1.0, 1.0),
                    base_spacing: (4.0, 4.0),
                    equal_stretch: false,
                },
                p,
                |app_self, ui, _extra, _inner_h, p| {
                    enabled_ui(ui, !running, |ui| {
                        app_self.rhythm_card(ui, dark, p, true);
                        app_self.divider(ui, dark);
                        app_self.timing_card(ui, dark, p, true);
                    });
                    (0.0, None)
                },
                |app_self, ui, _extra, _inner_h, p| {
                    enabled_ui(ui, !running, |ui| {
                        app_self.breaks_card(ui, dark, p, true);
                        app_self.divider(ui, dark);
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

    // ------------------------------------------------------------------
    // Profiles tab: named setups, save/load/delete, and the
    // auto-switch. Same two full-height panels as every other
    // tab in a wide window (saved profiles left, auto-switch
    // right); stacked cards when narrow. The live profile is
    // never edited here, only swapped.
    // ------------------------------------------------------------------

    fn tab_profiles(&mut self, ui: &mut Ui, dark: bool) {
        // Execute last frame's click before drawing, so the
        // saved list and notice below already show its result
        // in this frame — never a stale list for one frame.
        if let Some(action) = self.pending_profile_action.take() {
            self.profile_action(action);
        }
        // Expired armed confirms clear visibly (the live
        // repaint schedule ticks while one is showing).
        if self
            .profile_armed
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(5))
        {
            self.profile_armed = None;
        }
        // The auto-switch state rides in the config, not the
        // profile copy this tab draws from.
        let mut app = lock_read(&self.shared.config).app.clone();
        let app_before = app.clone();
        if ui.available_width() >= TWO_COL_MIN {
            self.two_panels(
                ui,
                dark,
                PanelLayout {
                    slots: (11, 12),
                    est_gaps: (5.0, 9.0),
                    spacing_share: (0.0, 1.0),
                    base_spacing: (4.0, 4.0),
                    equal_stretch: false,
                },
                &mut app,
                |app_self, ui, _extra, inner_h, _app| {
                    // The list takes whatever height the rest of
                    // the card leaves, like the Where viewport:
                    // the panel fills the frame at any profile
                    // count and the save row never moves.
                    let list_h = (inner_h - 104.0).clamp(80.0, 720.0);
                    app_self.profiles_main_card(ui, dark, true, list_h);
                    (list_h - 180.0, None)
                },
                |app_self, ui, _extra, _inner_h, app| {
                    app_self.profiles_auto_card(ui, dark, app, true);
                    app_self.divider(ui, dark);
                    app_self.profiles_about_card(ui, dark, true);
                    (0.0, None)
                },
            );
        } else {
            let height = ui.available_height();
            let extra = self.flex_extra_single(10, height);
            let gap = (theme::card_gap() + extra / 2.0).clamp(6.0, 32.0);
            let y0 = ui.cursor().top();
            self.profiles_main_card(ui, dark, false, 180.0);
            ui.add_space(gap);
            self.profiles_auto_card(ui, dark, &mut app, false);
            ui.add_space(gap);
            self.profiles_about_card(ui, dark, false);
            let y1 = ui.cursor().top();
            self.flex_record(ui, 10, y0, y1, 2.0 * (gap - theme::card_gap()));
        }
        if app != app_before {
            // Same bookkeeping guard as the main write-back:
            // totals/snapshot changed under this frame win.
            let mut cfg = lock_write(&self.shared.config);
            app.session_clicks = cfg.app.session_clicks;
            app.session_seconds = cfg.app.session_seconds;
            app.session_fraction_ms = cfg.app.session_fraction_ms;
            app.auto_restore_profile = cfg.app.auto_restore_profile.clone();
            app.update_dismissed = cfg.app.update_dismissed.clone();
            cfg.app = app.clone();
            drop(cfg);
            self.mark_dirty();
        }
    }

    /// The saved-profiles card: list, save, load, delete.
    /// `list_h` is the list viewport height (the panel's flex
    /// share in a wide window, fixed when stacked).
    fn profiles_main_card(&mut self, ui: &mut Ui, dark: bool, bare: bool, list_h: f32) {
        // Every action is locked while a run is live (a swap
        // mid-run would change the target/trigger under the
        // engine).
        let running = self.shared.is_running();
        let mut name_buf = self.profile_name.clone();
        let mut action: Option<ProfileAction> = None;
        let saved = crate::profiles::list_profiles();
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Saved profiles", dark));
            ui.add_space(8.0);
            // Fixed-height list viewport: empty or 64 profiles,
            // the save row and notice never move, and a long
            // list scrolls inside its own area only.
            // The list lives in a recessed well that fills the
            // panel: empty state centred in it, rows inset from
            // its edges — never a void with text in one corner.
            let (well, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), list_h),
                egui::Sense::hover(),
            );
            widgets::rounded(
                ui,
                well,
                theme::inner_r(),
                theme::field_fill(dark),
                egui::Stroke::new(1.0, theme::border(dark)),
            );
            let inner = well.shrink2(egui::vec2(10.0, 8.0));
            {
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(inner)
                        .layout(Layout::top_down(Align::Min)),
                );
                let ui = &mut child;
                ui.set_min_size(inner.size());
                if saved.is_empty() {
                    let centre = inner.center();
                    widgets::paint_centered(
                        ui.painter(),
                        centre - egui::vec2(0.0, 22.0),
                        "Nothing saved yet",
                        egui::FontId::new(13.5, egui::FontFamily::Name("bold".into())),
                        theme::strong_text(dark),
                    );
                    widgets::paint_centered(
                        ui.painter(),
                        centre + egui::vec2(0.0, 2.0),
                        "Set up a clicker the way you like it,",
                        egui::FontId::new(11.5, egui::FontFamily::Proportional),
                        theme::muted_text(dark),
                    );
                    widgets::paint_centered(
                        ui.painter(),
                        centre + egui::vec2(0.0, 20.0),
                        "give it a name below, and press Save.",
                        egui::FontId::new(11.5, egui::FontFamily::Proportional),
                        theme::muted_text(dark),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("kc_profile_list")
                        .max_height(inner.height())
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            for name in &saved {
                                let delete_armed =
                                    self.profile_is_armed(&ProfileArmed::Delete(name.clone()));
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        ui.set_width((ui.available_width() - 136.0).max(60.0));
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(name)
                                                    .size(12.5)
                                                    .color(theme::strong_text(dark)),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(name);
                                    });
                                    if quiet_button_aria(
                                        ui,
                                        dark,
                                        "Load",
                                        &format!("Load profile {name}"),
                                        !running,
                                        Some(56.0),
                                    )
                                    .clicked()
                                    {
                                        action = Some(ProfileAction::LoadNamed(name.clone()));
                                    }
                                    if quiet_button_styled_h(
                                        ui,
                                        dark,
                                        if delete_armed { "Sure?" } else { "Delete" },
                                        !running,
                                        Some(64.0),
                                        34.0,
                                        None,
                                        false,
                                        delete_armed,
                                        Some(&format!(
                                            "{} profile {name}",
                                            if delete_armed {
                                                "Confirm delete"
                                            } else {
                                                "Delete"
                                            }
                                        )),
                                    )
                                    .clicked()
                                    {
                                        action = Some(ProfileAction::DeleteNamed(name.clone()));
                                    }
                                });
                            }
                        });
                }
            }
            ui.add_space(8.0);
            let save_armed = {
                let typed = name_buf.trim();
                !typed.is_empty()
                    && self.profile_is_armed(&ProfileArmed::Overwrite(
                        crate::profiles::sanitize_name(typed),
                    ))
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let field_w = (ui.available_width() - 98.0).max(120.0);
                ui.add_sized(
                    [field_w, 34.0],
                    egui::TextEdit::singleline(&mut name_buf)
                        // Stock singleline text hugs the top of a
                        // 34pt field (measured 2-3px high, off
                        // baseline from its label); centre it.
                        .align(egui::Align2::LEFT_CENTER)
                        .hint_text("Profile name")
                        .desired_width(field_w),
                );
                if quiet_button_styled(
                    ui,
                    dark,
                    if save_armed { "Save again" } else { "Save" },
                    !running,
                    Some(90.0),
                    None,
                    false,
                    save_armed,
                )
                .clicked()
                {
                    action = Some(ProfileAction::Save);
                }
            });
            // Typing a name is not a settings edit: it never
            // marks dirty or rewrites the config per keystroke.
            // The field itself is length-bounded.
            crate::config::truncate_chars(&mut name_buf, 64);
            self.profile_name = name_buf;
            if let Some(action) = action {
                self.pending_profile_action = Some(action);
                ui.ctx().request_repaint();
            }
            // Notice line, reserved height: a save/load never
            // moves anything below it. Auto-expires (the live
            // repaint schedule ticks while it shows).
            let mut notice = String::new();
            if let Some((msg, at)) = &self.profile_notice {
                if at.elapsed() < Duration::from_secs(5) {
                    notice = msg.clone();
                } else {
                    self.profile_notice = None;
                }
            }
            ui.add_space(6.0);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 18.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_size(egui::vec2(ui.available_width(), 18.0));
                    let (text, color) = if notice.is_empty() {
                        (
                            "Profiles are saved beside the settings file and survive restarts.",
                            theme::muted_text(dark),
                        )
                    } else {
                        (notice.as_str(), theme::accent_text(dark))
                    };
                    ui.add(
                        egui::Label::new(RichText::new(text).size(11.0).color(color)).truncate(),
                    )
                    .on_hover_text(text);
                },
            );
        });
    }

    /// The auto-switch card: window name and armed state. The
    /// one home for this control (Settings carries no copy).
    fn profiles_auto_card(&mut self, ui: &mut Ui, dark: bool, app: &mut AppSettings, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Auto profile switch", dark));
            ui.add_space(8.0);
            widgets::switch_row(
                ui,
                dark,
                "Switch by window title",
                "When the app in front matches the name, the profile saved under that name loads; when it goes away, the setup you had before returns. Off by default. A running clicker is never interrupted.",
                &mut app.auto_switch_enabled,
            );
            row_h(ui, dark, "Window name", 34.0, |ui| {
                // Shrink with a clamped panel instead of
                // painting past its right edge.
                let field_w = ui.available_width().clamp(120.0, 220.0);
                let field = ui.add_sized(
                    [field_w, 34.0],
                    egui::TextEdit::singleline(&mut app.auto_switch_window)
                        .align(egui::Align2::LEFT_CENTER)
                        .hint_text("e.g. Genshin Impact")
                        .desired_width(field_w),
                );
                if field.has_focus() && !field.hovered() {
                    field.show_tooltip_text(
                        "Matched case-insensitively against the window title. Save a profile with the same name first.",
                    );
                }
                field.on_hover_text(
                    "Matched case-insensitively against the window title. Save a profile with the same name first.",
                );
            });
            // Clean the field as typed through the same
            // sanitizer the config load/save path uses, so a
            // pasted invisible char or NBSP cannot make the
            // live name match the window yet miss its profile
            // until a restart.
            crate::config::sanitize_auto_switch_name(&mut app.auto_switch_window);
            ui.add_space(2.0);
            let name = app.auto_switch_window.trim();
            let status = if !app.auto_switch_enabled {
                "Off. Nothing switches until you turn this on.".to_string()
            } else if name.is_empty() {
                "On, but no window name is set yet.".to_string()
            } else if crate::profiles::is_reserved_name(&crate::profiles::sanitize_name(name)) {
                // Save refuses reserved names, so telling the
                // user to save one with that name is a dead end.
                format!(
                    "On, but “{name}” is reserved by Windows and cannot be a profile name — pick another name."
                )
            } else if crate::profiles::profile_exists(name) {
                format!("On. Profile “{name}” loads when a matching window comes to the front.")
            } else {
                format!("On, but no profile named “{name}” is saved yet — save one with that name.")
            };
            widgets::hint(ui, dark, &status);
            ui.add_space(2.0);
            widgets::hint(
                ui,
                dark,
                "The watcher checks every half second and only acts while no run is live; a switch that has to wait is retried, not dropped.",
            );
        });
    }

    /// What profiles are and where they live — the right
    /// panel's second section, so both panels fill the frame.
    fn profiles_about_card(&mut self, ui: &mut Ui, dark: bool, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("About profiles", dark));
            ui.add_space(8.0);
            widgets::hint(
                ui,
                dark,
                "A profile is the whole clicker setup — speed, button, trigger, rhythm, position and limits — saved as a plain file in the profiles folder beside the settings file.",
            );
            ui.add_space(2.0);
            widgets::hint(
                ui,
                dark,
                "Loading a profile replaces your current setup. Save the current one first if you want it back.",
            );
            ui.add_space(2.0);
            widgets::hint(
                ui,
                dark,
                "Overwriting or deleting a profile asks for a second click, so a stray press cannot lose a setup.",
            );
        });
    }

    fn rhythm_card(&mut self, ui: &mut Ui, dark: bool, p: &mut Profile, bare: bool) {
        section(ui, dark, bare, |ui| {
            ui.label(theme::caption("Rhythm", dark));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let any = PRESETS.iter().any(|preset| preset_matches(p, preset));
                // The Custom slot is always reserved (dimmed
                // when a preset matches) so the chips never
                // shrink when a value is edited off-preset.
                let count = PRESETS.len() + 1;
                let chip_w = (ui.available_width() - 8.0 * (count - 1) as f32) / count as f32;
                for preset in PRESETS.iter() {
                    let selected = preset_matches(p, preset);
                    if widgets::chip_w(ui, dark, preset.name, selected, Some(chip_w)).clicked() {
                        apply_preset(p, preset);
                    }
                }
                widgets::chip_w_static(ui, dark, "Custom", !any, Some(chip_w));
            });
            ui.add_space(8.0);
            widgets::hint(
                ui,
                dark,
                "Exact keeps every gap, press and landing spot identical. The others vary the timing like a hand does; % is the typical spread.",
            );
            widgets::divider_flex(ui, dark, 16.0);
            row_fill(ui, dark, "Variation", 96.0, |ui| {
                egui::ComboBox::from_id_salt("kc_dist")
                    .width((ui.available_width() - 108.0).max(72.0))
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
            ui.add_space(12.0);
            row_pair(
                ui,
                dark,
                "Pause every",
                48.0,
                "for",
                96.0,
                96.0,
                |ui| {
                    drag_f64(
                        ui,
                        &mut p.random.pause_every_secs,
                        0.0..=86_400.0,
                        1.0,
                        " s",
                        0,
                    );
                },
                |ui| {
                    drag_f64(
                        ui,
                        &mut p.random.pause_for_ms,
                        0.0..=60_000.0,
                        25.0,
                        " ms",
                        0,
                    );
                },
            );
            row_pair(
                ui,
                dark,
                "Rest after",
                48.0,
                "for",
                108.0,
                96.0,
                |ui| {
                    sized_field(
                        ui,
                        108.0,
                        egui::DragValue::new(&mut p.random.burst_clicks)
                            .range(0..=100_000)
                            .speed(1.0)
                            .suffix(" clicks"),
                    );
                },
                |ui| {
                    drag_f64(
                        ui,
                        &mut p.random.burst_pause_ms,
                        0.0..=60_000.0,
                        10.0,
                        " ms",
                        0,
                    );
                },
            );
            ui.add_space(10.0);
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
            ui.add_space(12.0);
            row_pair(
                ui,
                dark,
                "Warm-up",
                48.0,
                "from",
                96.0,
                96.0,
                |ui| {
                    drag_f64(ui, &mut p.random.ramp_secs, 0.0..=600.0, 0.1, " s", 1);
                },
                |ui| {
                    drag_f64(ui, &mut p.random.ramp_start_pct, 1.0..=100.0, 1.0, " %", 0);
                },
            );
            row_pair(
                ui,
                dark,
                "Press length",
                48.0,
                "varies",
                96.0,
                96.0,
                |ui| {
                    drag_f64(ui, &mut p.click.hold_ms, 1.0..=500.0, 0.5, " ms", 1);
                },
                |ui| {
                    drag_f64(ui, &mut p.click.hold_jitter_ms, 0.0..=100.0, 0.5, " ms", 1);
                },
            );
            enabled_ui(ui, p.click.click_type == ClickType::Double, |ui| {
                row_h(ui, dark, "Double-click gap", 48.0, |ui| {
                    drag_f64_w(
                        ui,
                        &mut p.click.double_gap_ms,
                        5.0..=1000.0,
                        1.0,
                        " ms",
                        0,
                        180.0,
                    );
                });
            });
            ui.add_space(10.0);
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
            ui.add_space(12.0);
            enabled_ui(ui, active, |ui| {
                row_h(ui, dark, "Scatter", 48.0, |ui| {
                    drag_f64_w(
                        ui,
                        &mut p.position.jitter_px,
                        0.0..=500.0,
                        0.5,
                        " px",
                        0,
                        180.0,
                    );
                });
                widgets::switch_row_h(
                    ui,
                    dark,
                    "Return the pointer",
                    "After each click on a spot, area or route.",
                    &mut p.position.return_cursor,
                    48.0,
                );
                widgets::switch_row_h(
                    ui,
                    dark,
                    "Stop when I move the mouse",
                    "Spot, area and route runs stop as soon as you grab the mouse.",
                    &mut p.position.stop_on_move,
                    48.0,
                );
            });
            ui.add_space(10.0);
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
        if ui.available_width() >= SETTINGS_TWO_COL_MIN {
            // Standard settings layout: grouped lists on one row
            // grid. Window, tray and input check left; system,
            // safety and about right. Section heights match across
            // the panels, so the headers line up row for row, and
            // the flex extra lands only in the two gaps between
            // sections — never inside a group.
            self.two_panels(
                ui,
                dark,
                PanelLayout {
                    slots: (4, 5),
                    est_gaps: (2.0, 2.0),
                    spacing_share: (1.0, 1.0),
                    base_spacing: (12.0, 12.0),
                    equal_stretch: true,
                },
                app,
                |app_self, ui, _extra, _inner_h, app| {
                    app_self.window_section(ui, dark, app, true);
                    app_self.tray_section(ui, dark, app, true);
                    app_self.input_section(ui, dark, true);
                    (0.0, None)
                },
                |app_self, ui, _extra, _inner_h, app| {
                    app_self.system_section(ui, dark, app, true);
                    app_self.safety_section(ui, dark, app, true);
                    app_self.about_section(ui, dark, true);
                    (0.0, None)
                },
            );
            return;
        }
        // Stacked (work-area clamp): the same sections as cards,
        // in reading order, scrolling as one column.
        let height = ui.available_height();
        let extra = self.flex_extra_single(8, height);
        let gap = (theme::card_gap() + extra / 5.0).clamp(6.0, 32.0);
        let y0 = ui.cursor().top();
        self.window_section(ui, dark, app, false);
        ui.add_space(gap);
        self.tray_section(ui, dark, app, false);
        ui.add_space(gap);
        self.system_section(ui, dark, app, false);
        ui.add_space(gap);
        self.safety_section(ui, dark, app, false);
        ui.add_space(gap);
        self.input_section(ui, dark, false);
        ui.add_space(gap);
        self.about_section(ui, dark, false);
        let y1 = ui.cursor().top();
        self.flex_record(ui, 8, y0, y1, 5.0 * (gap - theme::card_gap()));
    }

    fn window_section(&mut self, ui: &mut Ui, dark: bool, app: &mut AppSettings, bare: bool) {
        settings_section(ui, dark, bare, "Window", |ui| {
            widgets::group(ui, dark, |ui| {
                // Theme sits on the same right edge as the switches.
                let seg_w = (ui.available_width() - 96.0).clamp(150.0, 220.0);
                row_h(ui, dark, "Theme", SETTINGS_ROW_H, |ui| {
                    seg_fixed(
                        ui,
                        dark,
                        Id::unique("kc_theme"),
                        seg_w,
                        &[(true, "Dark"), (false, "Light")],
                        &mut app.dark_theme,
                    );
                });
                widgets::group_divider(ui, dark);
                settings_switch(
                    ui,
                    dark,
                    "Always on top",
                    "Keeps Klick above other windows.",
                    &mut app.always_on_top,
                );
            });
        });
    }

    fn tray_section(&mut self, ui: &mut Ui, dark: bool, app: &mut AppSettings, bare: bool) {
        settings_section(ui, dark, bare, "Tray", |ui| {
            widgets::group(ui, dark, |ui| {
                settings_switch(
                    ui,
                    dark,
                    "Close to tray",
                    "The X button keeps Klick running in the tray.",
                    &mut app.minimize_to_tray_on_close,
                );
                widgets::group_divider(ui, dark);
                settings_switch(
                    ui,
                    dark,
                    "Minimize to tray",
                    "The minimize button keeps Klick running in the tray.",
                    &mut app.minimize_button_to_tray,
                );
                widgets::group_divider(ui, dark);
                settings_switch(
                    ui,
                    dark,
                    "Start in tray",
                    "Opens hidden in the tray.",
                    &mut app.start_minimized,
                );
            });
        });
    }

    fn system_section(&mut self, ui: &mut Ui, dark: bool, app: &mut AppSettings, bare: bool) {
        settings_section(ui, dark, bare, "System", |ui| {
            widgets::group(ui, dark, |ui| {
                let mut sww = self.start_with_windows;
                if settings_switch(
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
                widgets::group_divider(ui, dark);
                settings_switch(
                    ui,
                    dark,
                    "Automatic update check",
                    "Checks on start. Nothing installs without your click.",
                    &mut app.check_for_updates,
                );
            });
        });
    }

    fn safety_section(&mut self, ui: &mut Ui, dark: bool, app: &mut AppSettings, bare: bool) {
        settings_section(ui, dark, bare, "Safety", |ui| {
            widgets::group(ui, dark, |ui| {
                settings_switch(
                    ui,
                    dark,
                    "Corner stop",
                    "Hold the pointer in the top-left corner for half a second to stop a run.",
                    &mut app.safety_corner_stop,
                );
                widgets::group_divider(ui, dark);
                settings_switch(
                    ui,
                    dark,
                    "Sounds",
                    "A short tone on start and stop.",
                    &mut app.play_sounds,
                );
                widgets::group_divider(ui, dark);
                emergency_row(ui, dark);
            });
        });
    }

    /// Live view of what the app hears: is the hotkey held, what
    /// did the last press do, are the hooks receiving input. Lets a
    /// "nothing happens" be narrowed down at a glance.
    fn input_section(&mut self, ui: &mut Ui, dark: bool, bare: bool) {
        use std::sync::atomic::Ordering as O;
        let trigger = lock_read(&self.shared.profile).click.trigger;
        let held =
            crate::hotkey::TRIGGER_DOWN.load(O::Relaxed) || crate::hotkey::target_down(&trigger);
        let last = crate::hotkey::LAST_PRESS_MS.load(O::Relaxed);
        // The age/held/event readouts tick via the central
        // live-repaint schedule — 100 ms while the press is
        // fresh or the trigger held, 1 s once the age passes
        // a minute (whole seconds then, see `press_age_text`)
        // instead of 10 fps forever.
        let outcome = crate::hotkey::PressOutcome::from_u8(
            crate::hotkey::LAST_PRESS_OUTCOME.load(O::Relaxed),
        );
        let last_text = if last == 0 {
            "No press yet".to_string()
        } else {
            let ago = crate::hotkey::monotonic_ms().saturating_sub(last) as f64 / 1000.0;
            format!("{}, {}", press_age_text(ago), outcome.describe())
        };
        let hook_text = |n: u64| {
            if n == 0 {
                "None yet".to_string()
            } else {
                format!("{} events", group(n))
            }
        };
        let mouse = hook_text(crate::hotkey::MOUSE_HOOK_EVENTS.load(O::Relaxed));
        let keys = hook_text(crate::hotkey::KEY_HOOK_EVENTS.load(O::Relaxed));
        let last_good = match outcome {
            crate::hotkey::PressOutcome::None | crate::hotkey::PressOutcome::NoChange => None,
            crate::hotkey::PressOutcome::Started
            | crate::hotkey::PressOutcome::Stopped
            | crate::hotkey::PressOutcome::AlreadyRunning => Some(true),
            _ => Some(false),
        };
        settings_section(ui, dark, bare, "Input check", |ui| {
            widgets::group(ui, dark, |ui| {
                value_row(
                    ui,
                    dark,
                    &format!("Hotkey ({})", trigger.label()),
                    if held { "Held now" } else { "Not held" },
                    if held {
                        theme::accent_text(dark)
                    } else {
                        theme::muted_text(dark)
                    },
                    Some(if held {
                        theme::accent(dark)
                    } else {
                        theme::faint_text(dark)
                    }),
                );
                widgets::group_divider(ui, dark);
                value_row(
                    ui,
                    dark,
                    "Last press",
                    &last_text,
                    match last_good {
                        Some(true) => theme::accent_text(dark),
                        Some(false) => theme::warn(dark),
                        None => theme::muted_text(dark),
                    },
                    None,
                );
                widgets::group_divider(ui, dark);
                value_row(ui, dark, "Mouse", &mouse, theme::muted_text(dark), None);
                widgets::group_divider(ui, dark);
                value_row(ui, dark, "Keyboard", &keys, theme::muted_text(dark), None);
            });
            ui.add_space(6.0);
            widgets::hint(ui, dark, "Hold the hotkey to test it.");
        });
    }

    fn about_section(&mut self, ui: &mut Ui, dark: bool, bare: bool) {
        settings_section(ui, dark, bare, "About", |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let content_w = ui.available_width();
            let gap = 8.0;
            // Identity row: mark, name and maker left, the two
            // credit buttons right on the panel's content edge.
            // Narrow stacked cards give the buttons their own row
            // instead of squeezing the name.
            let credit_row = content_w < 360.0;
            ui.allocate_ui_with_layout(
                egui::vec2(content_w, 48.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add(egui::Image::new(egui::load::SizedTexture::new(
                        self.icon_tex.id(),
                        egui::Vec2::splat(40.0),
                    )));
                    ui.add_space(12.0);
                    // Fixed text column so the credit buttons keep
                    // their computed place on the right edge.
                    ui.allocate_ui_with_layout(
                        egui::vec2(104.0, 48.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add_space(7.0);
                            ui.label(
                                theme::bold(format!("Klick {VERSION}"), 14.0)
                                    .color(theme::strong_text(dark)),
                            );
                            ui.label(
                                RichText::new("Made by iK4w4")
                                    .size(11.5)
                                    .color(theme::muted_text(dark)),
                            );
                        },
                    );
                    if !credit_row {
                        let credit_w =
                            ((content_w - 52.0 - 104.0 - gap * 3.0) / 2.0).clamp(84.0, 120.0);
                        let used = 52.0 + 104.0 + credit_w * 2.0 + gap;
                        ui.add_space((content_w - used).max(gap));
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
                        ui.add_space(gap);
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
                    }
                },
            );
            if credit_row {
                ui.add_space(gap);
                let credit_w = (content_w - gap) / 2.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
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
            }
            ui.add_space(10.0);
            // Settings file: label left, path right on one line.
            // A long path keeps its tail (the file name is the
            // useful end); the full path is the tooltip.
            let settings_path = crate::config::config_path().display().to_string();
            row_h(ui, dark, "Settings file", 28.0, |ui| {
                // available_width here is already net of the
                // label; only the gap before it is reserved.
                let max_w = (ui.available_width() - 8.0).max(80.0);
                let font = egui::FontId::new(11.0, egui::FontFamily::Proportional);
                let shown = tail_fit(ui.painter(), &settings_path, font, max_w);
                let cut = shown != settings_path;
                ui.allocate_ui_with_layout(
                    egui::vec2(max_w, 28.0),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let resp = ui.add(
                            egui::Label::new(
                                RichText::new(&shown)
                                    .size(11.0)
                                    .color(theme::muted_text(dark)),
                            )
                            .truncate(),
                        );
                        if cut {
                            resp.on_hover_text(&settings_path);
                        }
                    },
                );
            });
            ui.add_space(11.0);
            // Action grid: two equal columns on the content edges,
            // rows on the same grid as the switch rows. The
            // update button carries its state; a waiting update
            // opens the notes dialog instead of re-checking, and a
            // failed check retries on click.
            let half_w = (content_w - gap) / 2.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                let (label, accent) = match self.update.status() {
                    crate::update::UpdateStatus::Checking => {
                        ("Checking for updates…".to_string(), false)
                    }
                    crate::update::UpdateStatus::Available(r) => {
                        (format!("Update {} available", r.version), true)
                    }
                    crate::update::UpdateStatus::Downloading { .. } => {
                        ("Downloading update…".to_string(), true)
                    }
                    crate::update::UpdateStatus::Verifying { .. } => {
                        ("Verifying update…".to_string(), true)
                    }
                    crate::update::UpdateStatus::Installing { .. } => {
                        ("Installing update…".to_string(), true)
                    }
                    crate::update::UpdateStatus::UpToDate => {
                        ("Klick is up to date".to_string(), false)
                    }
                    crate::update::UpdateStatus::Failed(_) => {
                        ("Update failed · retry".to_string(), false)
                    }
                    _ => ("Check for updates".to_string(), false),
                };
                if quiet_button_styled_h(
                    ui,
                    dark,
                    &label,
                    true,
                    Some(half_w),
                    SETTINGS_ROW_H,
                    None,
                    accent,
                    false,
                    None,
                )
                .clicked()
                {
                    match self.update.status() {
                        crate::update::UpdateStatus::Available(_)
                        | crate::update::UpdateStatus::Downloading { .. }
                        | crate::update::UpdateStatus::Verifying { .. }
                        | crate::update::UpdateStatus::Installing { .. } => {
                            self.update.open_dialog();
                        }
                        // Checking falls through: start_check
                        // promotes the running auto-check and
                        // opens the dialog, so the click is
                        // never dead.
                        _ => {
                            let ctx = ui.ctx().clone();
                            self.update.start_check(&ctx, true);
                        }
                    }
                }
                if mini_button_w_h(ui, dark, "Open settings folder", half_w, SETTINGS_ROW_H)
                    .clicked()
                {
                    open_config_folder();
                }
            });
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
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if quiet_button_styled_h(
                    ui,
                    dark,
                    label,
                    true,
                    Some(half_w),
                    SETTINGS_ROW_H,
                    None,
                    false,
                    armed,
                    None,
                )
                .clicked()
                {
                    if armed {
                        self.reset_all(ui.ctx());
                    } else {
                        self.reset_armed = Some(Instant::now());
                    }
                }
                if mini_button_w_h(ui, dark, "Quit", half_w, SETTINGS_ROW_H).clicked() {
                    self.exit_app(ui.ctx());
                }
            });
        });
    }
}

/// One Settings row height everywhere: switches, theme, values
/// and the About action grid all sit on this grid.
const SETTINGS_ROW_H: f32 = 38.0;

/// A Settings section: caption over its content, as one unit so
/// the panel flex only ever stretches the gaps between sections.
/// Bare inside a split panel; its own card when stacked.
fn settings_section(ui: &mut Ui, dark: bool, bare: bool, title: &str, add: impl FnOnce(&mut Ui)) {
    let body = |ui: &mut Ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        ui.label(theme::caption(title, dark));
        ui.add_space(6.0);
        add(ui);
    };
    if bare {
        ui.vertical(body);
    } else {
        section(ui, dark, false, body);
    }
}

/// A Settings switch row: label left, switch right, explanation
/// in the tooltip only.
fn settings_switch(ui: &mut Ui, dark: bool, label: &str, tip: &str, on: &mut bool) -> bool {
    widgets::switch_row_tip(ui, dark, label, tip, on, SETTINGS_ROW_H)
}

/// Fit `text` into `max_w` by cutting its head, not its tail:
/// "…/Klick/klick.toml" keeps the part that identifies the
/// file. Returns the text unchanged when it already fits.
fn tail_fit(painter: &egui::Painter, text: &str, font: egui::FontId, max_w: f32) -> String {
    if widgets::ink_width(painter, text, font.clone()) <= max_w {
        return text.to_string();
    }
    let mut start = text.len();
    for (i, _) in text.char_indices() {
        let cand = format!("…{}", &text[i..]);
        if widgets::ink_width(painter, &cand, font.clone()) <= max_w {
            start = i;
            break;
        }
    }
    if start == text.len() {
        return "…".to_string();
    }
    format!("…{}", &text[start..])
}

/// Label left, value right, one row of the grid. Long values
/// truncate with the full text on hover.
fn value_row(
    ui: &mut Ui,
    dark: bool,
    label: &str,
    value: &str,
    color: egui::Color32,
    dot: Option<egui::Color32>,
) {
    row_h(ui, dark, label, SETTINGS_ROW_H, |ui| {
        // available_width is already net of the label; reserve
        // only the gap (and the status dot, when present) so a
        // long value uses the room it actually has.
        let reserve = if dot.is_some() { 24.0 } else { 8.0 };
        let max_w = (ui.available_width() - reserve).max(80.0);
        let ink_w = widgets::ink_width(
            ui.painter(),
            value,
            egui::FontId::new(12.0, egui::FontFamily::Proportional),
        );
        ui.allocate_ui_with_layout(
            egui::vec2(max_w.min(ink_w + 4.0), SETTINGS_ROW_H),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let resp = ui
                    .add(egui::Label::new(RichText::new(value).size(12.0).color(color)).truncate());
                if ink_w > max_w {
                    resp.on_hover_text(value);
                }
            },
        );
        if let Some(dot) = dot {
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(8.0, SETTINGS_ROW_H), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 4.0, dot);
        }
    });
}

/// Emergency stop as key caps on the right edge, like a standard
/// shortcut row. The chord itself is fixed.
fn emergency_row(ui: &mut Ui, dark: bool) {
    row_h(ui, dark, "Emergency stop", SETTINGS_ROW_H, |ui| {
        let font = egui::FontId::new(11.0, egui::FontFamily::Name("bold".into()));
        let keys = ["Ctrl", "Shift", "F12"];
        let widths: Vec<f32> = keys
            .iter()
            .map(|k| widgets::ink_width(ui.painter(), k, font.clone()) + 16.0)
            .collect();
        let total: f32 = widths.iter().sum::<f32>() + 18.0 * 2.0;
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(total, SETTINGS_ROW_H), egui::Sense::hover());
        let painter = ui.painter();
        let mut x = rect.left();
        for (i, key) in keys.iter().enumerate() {
            if i > 0 {
                widgets::paint_centered(
                    painter,
                    egui::pos2(x + 9.0, rect.center().y),
                    "+",
                    font.clone(),
                    theme::muted_text(dark),
                );
                x += 18.0;
            }
            let cap = egui::Rect::from_center_size(
                egui::pos2(x + widths[i] / 2.0, rect.center().y),
                egui::vec2(widths[i], 24.0),
            );
            widgets::rounded(
                ui,
                cap,
                7.0,
                theme::chip_fill(dark),
                egui::Stroke::new(1.0, theme::glass_border(dark)),
            );
            widgets::paint_centered(
                painter,
                cap.center(),
                key,
                font.clone(),
                theme::strong_text(dark),
            );
            x += widths[i];
        }
    });
}

// ---------------------------------------------------------------------------
// Small drawing helpers
// ---------------------------------------------------------------------------

/// A tab section: its own panel in one column, or bare inside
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

/// Label left, two fields and a joining word pinned right —
/// laid out left-to-right so Tab visits the fields in reading
/// order. The old right-to-left row registered the right field
/// first, so keyboard focus jumped backwards through every
/// "Pause every X for Y" row. Geometry matches `row_h` exactly:
/// fields on the right edge, 42pt joiner, 8pt gaps.
#[allow(clippy::too_many_arguments)]
fn row_pair(
    ui: &mut Ui,
    dark: bool,
    label: &str,
    height: f32,
    joiner_text: &str,
    left_w: f32,
    right_w: f32,
    left: impl FnOnce(&mut Ui),
    right: impl FnOnce(&mut Ui),
) {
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
    let group_w = left_w + 8.0 + 42.0 + 8.0 + right_w;
    if width < label_w + 240.0 {
        ui.label(theme::bold(label, 12.5).color(theme::strong_text(dark)));
        ui.allocate_ui_with_layout(
            egui::vec2(width, height),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_size(egui::vec2(width, height));
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space((width - group_w).max(0.0));
                left(ui);
                ui.add_space(8.0);
                joiner(ui, dark, joiner_text);
                ui.add_space(8.0);
                right(ui);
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
            ui.add_space((width - label_w - group_w).max(0.0));
            left(ui);
            ui.add_space(8.0);
            joiner(ui, dark, joiner_text);
            ui.add_space(8.0);
            right(ui);
        },
    );
}

/// Label in a fixed column, controls filling the rest of the row —
/// every control in the section shares both edges, no dead middle.
/// Item spacing is off inside the row: with it on, each allocation
/// quietly added 8 and the controls' edges wandered row to row.
fn row_fill(ui: &mut Ui, dark: bool, label: &str, label_w: f32, add: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    let height = 34.0;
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
    widgets::paint_centered(
        ui.painter(),
        rect.center(),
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

/// Explanatory text beside the speed field, a fixed
/// SIDE_TEXT_GAP after it (truncates with the full text on
/// hover if the panel is too narrow for both).
fn side_text(ui: &mut Ui, dark: bool, side: String) {
    ui.spacing_mut().item_spacing.x = SIDE_TEXT_GAP;
    ui.add(
        egui::Label::new(
            RichText::new(&side)
                .size(12.5)
                .color(theme::muted_text(dark)),
        )
        .truncate(),
    )
    .on_hover_text(side);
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

/// `mini_button_w` at an exact height.
fn mini_button_w_h(ui: &mut Ui, dark: bool, text: &str, width: f32, height: f32) -> Response {
    quiet_button_styled_h(
        ui,
        dark,
        text,
        true,
        Some(width),
        height,
        None,
        false,
        false,
        None,
    )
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
    quiet_button_styled(ui, dark, text, enabled, width, icon, accent, false)
}

/// Quiet button whose accessible name says more than its
/// visible text (repeated row actions: Load/Delete per profile).
fn quiet_button_aria(
    ui: &mut Ui,
    dark: bool,
    text: &str,
    aria: &str,
    enabled: bool,
    width: Option<f32>,
) -> Response {
    quiet_button_styled_h(
        ui,
        dark,
        text,
        enabled,
        width,
        34.0,
        None,
        false,
        false,
        Some(aria),
    )
}

/// Quiet button with an optional danger tint (armed Reset).
#[allow(clippy::too_many_arguments)]
fn quiet_button_styled(
    ui: &mut Ui,
    dark: bool,
    text: &str,
    enabled: bool,
    width: Option<f32>,
    icon: Option<(&egui::TextureHandle, egui::Color32)>,
    accent: bool,
    danger: bool,
) -> Response {
    quiet_button_styled_h(
        ui, dark, text, enabled, width, 34.0, icon, accent, danger, None,
    )
}

/// `quiet_button_styled` at an exact height (Settings About grid
/// rows sit on the same 38pt row grid as the switch rows).
#[allow(clippy::too_many_arguments)]
fn quiet_button_styled_h(
    ui: &mut Ui,
    dark: bool,
    text: &str,
    enabled: bool,
    width: Option<f32>,
    height: f32,
    icon: Option<(&egui::TextureHandle, egui::Color32)>,
    accent: bool,
    danger: bool,
    aria: Option<&str>,
) -> Response {
    // Fixed-width buttons shrink the label to fit instead of
    // painting it past both edges (long hotkey names, the
    // update-state labels at clamped widths).
    let font = match width {
        Some(w) => widgets::fit_bold(
            ui,
            text,
            12.5,
            (w - if icon.is_some() { 38.0 } else { 16.0 }).max(24.0),
        ),
        None => egui::FontId::new(12.5, egui::FontFamily::Name("bold".into())),
    };
    let text_w = widgets::ink_width(ui.painter(), text, font.clone());
    let icon_w = if icon.is_some() { 14.0 + 8.0 } else { 0.0 };
    let w = width.unwrap_or(text_w + icon_w + 28.0);
    let live = enabled && ui.is_enabled();
    let sense = if live {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, height), sense);
    let hovered = live && resp.hovered();
    let hover = widgets::animated_bool(ui, resp.id.with("hover"), hovered, 0.12);
    let pressed = widgets::animated_bool(
        ui,
        resp.id.with("pressed"),
        live && resp.is_pointer_button_down_on(),
        0.08,
    );
    let focus = widgets::animated_bool(ui, resp.id.with("focus"), live && resp.has_focus(), 0.12);
    let resting = theme::chip_fill(dark);
    let mut fill = resting.lerp_to_gamma(theme::hover_fill(dark), hover.max(focus));
    if accent {
        fill = theme::accent_soft(dark).lerp_to_gamma(
            theme::accent_soft(dark).lerp_to_gamma(theme::accent2(dark), 0.14),
            hover,
        );
    }
    if danger {
        // Armed Reset: danger tint, not text alone.
        fill = theme::panel_fill(dark).lerp_to_gamma(theme::danger_fill(dark), 0.22 + 0.10 * hover);
    }
    fill = fill.lerp_to_gamma(
        theme::accent_soft(dark).lerp_to_gamma(theme::accent2(dark), 0.18),
        pressed,
    );
    let painter = ui.painter();
    let mut border = theme::glass_border(dark).lerp_to_gamma(
        theme::glass_border(dark).lerp_to_gamma(theme::accent2(dark), 0.45),
        hover.max(focus),
    );
    if accent {
        border = theme::accent2(dark).gamma_multiply(0.65 + 0.20 * hover);
    }
    if danger {
        border = theme::danger(dark).gamma_multiply(0.65 + 0.25 * hover);
    }
    widgets::rounded(
        ui,
        rect,
        theme::inner_r(),
        fill,
        egui::Stroke::new(1.0, border),
    );
    // Same soft top highlight as chips, so every quiet button
    // catches light the same way instead of looking flat-cut.
    widgets::highlight_line(
        ui,
        rect,
        theme::inner_r(),
        theme::highlight(dark).gamma_multiply(0.70 + 0.30 * hover),
    );
    let group_w = icon_w + text_w;
    let mut x = rect.center().x - group_w / 2.0;
    if let Some((tex, tint)) = icon {
        let glyph = egui::Rect::from_center_size(
            egui::pos2(x + 7.0, rect.center().y + 0.5 * pressed),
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
    widgets::paint_left_centered(
        painter,
        x,
        rect.center().y + 0.5 * pressed,
        text,
        font,
        if danger && live {
            theme::danger_on_tint(dark)
        } else if live {
            theme::muted_text(dark)
                .lerp_to_gamma(theme::strong_text(dark), 0.72 + 0.28 * hover.max(focus))
        } else {
            theme::disabled_text(dark)
        },
    );
    if resp.has_focus() && live {
        widgets::focus_ring(ui, dark, rect, theme::inner_r(), resp.id);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, live, aria.unwrap_or(text)));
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
/// else — the name lives in the hover tooltip. The separator is
/// the space between the two icons; the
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
    // Icon button: 26 painted tile, radius 9, hover fill,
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
    let hover = widgets::animated_bool(ui, response.id.with("hover"), hovered, 0.12);
    let pressed = widgets::animated_bool(
        ui,
        response.id.with("pressed"),
        enabled && response.is_pointer_button_down_on(),
        0.08,
    );
    if ui.is_rect_visible(rect) && hover > 0.01 {
        let fill = theme::raised_fill(dark)
            .lerp_to_gamma(theme::strong_text(dark), 0.06)
            .gamma_multiply(hover);
        let fill = fill.lerp_to_gamma(theme::accent_soft(dark), pressed * 0.65);
        widgets::rounded(
            ui,
            tile_rect,
            9.0,
            fill,
            egui::Stroke::new(1.0, theme::glass_border(dark).gamma_multiply(hover)),
        );
    }
    if ui.is_rect_visible(rect) {
        let glyph = egui::Rect::from_center_size(
            rect.center() + egui::vec2(0.0, 0.5 * pressed),
            egui::Vec2::splat(FOOTER_ICON),
        );
        ui.painter().image(
            tex.id(),
            glyph,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            glyph_tint,
        );
    }
    if response.has_focus() {
        widgets::focus_ring(ui, dark, tile_rect, 9.0, response.id);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    if response.has_focus() && !response.hovered() {
        response.show_tooltip_text(name);
    }
    let response = response.on_hover_text(name);
    response.clicked()
}

/// Exact-width text button (route Move up / Remove). The stock
/// frameless Button added its padding on top of the allocation,
/// so the hit rects overflowed the content edge and overlapped
/// each other; this paints and interacts inside `width` exactly.
fn text_button_exact(
    ui: &mut Ui,
    dark: bool,
    text: &str,
    aria: &str,
    color: egui::Color32,
    width: f32,
) -> Response {
    let live = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(width, 34.0),
        if live {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let hover = widgets::animated_bool(ui, resp.id.with("hover"), live && resp.hovered(), 0.12);
    let pressed = widgets::animated_bool(
        ui,
        resp.id.with("pressed"),
        live && resp.is_pointer_button_down_on(),
        0.08,
    );
    if hover > 0.01 || pressed > 0.01 {
        let fill = theme::hover_fill(dark)
            .gamma_multiply(0.55 * hover)
            .lerp_to_gamma(theme::accent_soft(dark), pressed * 0.65);
        widgets::rounded(ui, rect, 9.0, fill, egui::Stroke::NONE);
    }
    let fg = if live {
        color.lerp_to_gamma(theme::strong_text(dark), 0.35 * hover)
    } else {
        theme::faint_text(dark)
    };
    widgets::paint_centered(
        ui.painter(),
        rect.center() + egui::vec2(0.0, 0.5 * pressed),
        text,
        egui::FontId::new(11.5, egui::FontFamily::Name("bold".into())),
        fg,
    );
    if resp.has_focus() && live {
        widgets::focus_ring(ui, dark, rect, 9.0, resp.id);
    }
    if live && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, live, aria));
    resp
}

fn drag_f64(
    ui: &mut Ui,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    speed: f64,
    suffix: &str,
    decimals: usize,
) -> Response {
    drag_f64_w(ui, value, range, speed, suffix, decimals, 96.0)
}

fn drag_f64_w(
    ui: &mut Ui,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    speed: f64,
    suffix: &str,
    decimals: usize,
    width: f32,
) -> Response {
    sized_field(
        ui,
        width,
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

fn num_i32_stacked(
    ui: &mut Ui,
    dark: bool,
    label: &str,
    value: &mut i32,
    range: std::ops::RangeInclusive<i32>,
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            RichText::new(label)
                .size(11.5)
                .color(theme::muted_text(dark)),
        );
        ui.add_sized(
            [ui.available_width(), 34.0],
            egui::DragValue::new(value)
                .range(range)
                .speed(1.0)
                .suffix(" px"),
        );
    });
}

/// Drag sensitivity that scales with the value, so fine edits at low
/// speeds and fast sweeps at high speeds both feel right.
fn cps_drag_speed(cps: f64) -> f64 {
    // No 0.01 floor: at the slowest rates (one click an hour
    // is 0.000278 CPS) that floor made one drag pixel a 36x
    // jump. Speed stays proportional to the value.
    (cps * 0.01).clamp(0.000_001, 5.0)
}

/// Decimals the CPS field shows: two normally, more at slow
/// rates so an hour-long interval never reads as a false
/// "0.00 CPS" (the same ladder as `fmt_cps`, floored at two
/// so fast rates keep their editing precision).
fn cps_field_decimals(cps: f64) -> usize {
    if cps >= 0.9995 {
        2
    } else if cps >= 0.09995 {
        3
    } else if cps >= 0.009995 {
        4
    } else if cps >= 0.0009995 {
        5
    } else {
        6
    }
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
    // and no effective ramp (a warm-up starting at 100% holds
    // the engine's ramp factor at 1.0, so it varies nothing).
    if p.dist == JitterDist::Off {
        return (r.distribution == JitterDist::Off || r.jitter_percent <= 0.0)
            && (r.pause_every_secs <= 0.0 || r.pause_for_ms <= 0.0)
            && (r.ramp_secs <= 0.0 || r.ramp_start_pct >= 100.0)
            && (r.burst_clicks == 0 || r.burst_pause_ms <= 0.0)
            && profile.click.hold_jitter_ms <= 0.0
            // Landing spot identical too: scatter never
            // applies in Cursor mode (the engine clicks at
            // the cursor and returns before the offset), nor
            // in Spot/Route with no point picked (same early
            // return), but Area picks a random point in its
            // box and Route walks its points, so those vary
            // the spot by themselves even with scatter at 0.
            && match profile.position.mode {
                PositionMode::Cursor => true,
                PositionMode::Fixed => {
                    profile.position.fixed.is_none() || profile.position.jitter_px <= 0.0
                }
                PositionMode::Area => {
                    profile.position.jitter_px <= 0.0
                        && profile.position.area_w <= 1
                        && profile.position.area_h <= 1
                }
                PositionMode::Points => {
                    profile.position.points.is_empty()
                        || (profile.position.jitter_px <= 0.0
                            && profile
                                .position
                                .points
                                .iter()
                                .all(|pt| Some(pt) == profile.position.points.first()))
                }
            };
    }
    // A value whose break is off in both the profile and the
    // preset cannot change anything, so it cannot break the
    // match either: editing the rest length while burst is
    // off (or the ramp start while warm-up is off) flipped
    // the chip to Custom over a field that does nothing.
    r.distribution == p.dist
        && near(r.jitter_percent, p.jitter)
        && near(r.pause_every_secs, p.pause_every)
        && near(r.pause_for_ms, p.pause_for)
        && near(r.ramp_secs, p.ramp)
        && (near(r.ramp_start_pct, p.ramp_start) || (r.ramp_secs <= 0.0 && p.ramp <= 0.0))
        && r.burst_clicks == p.burst
        && (near(r.burst_pause_ms, p.burst_rest) || (r.burst_clicks == 0 && p.burst == 0))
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
    // Non-finite floors to zero like fmt_cps: `as u64` would
    // saturate infinity into a 16-digit hour count.
    let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
    let total = secs as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// "12.5 ms", "1.25 s", "2 min 5 s", "1 h 0 min" — never more
/// precision than useful. Branch thresholds sit half a displayed
/// step below each unit boundary, so rounding can never cross it:
/// 999.99 ms reads "1.00 s", not "1000.0 ms", and the longest
/// allowed interval (3 600 000 ms) reads "1 h 0 min", not
/// "60 min 0 s".
fn fmt_ms(ms: f64) -> String {
    // Same floor as fmt_cps: negative read "-5.00 ms" raw,
    // NaN fell through every branch to "0 h 0 min", and
    // infinity saturated the hour count.
    let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
    if ms < 9.995 {
        format!("{ms:.2} ms")
    } else if ms < 999.95 {
        format!("{ms:.1} ms")
    } else if ms < 59_995.0 {
        format!("{:.2} s", ms / 1000.0)
    } else if ms < 3_599_500.0 {
        let s = (ms / 1000.0).round() as u64;
        format!("{} min {} s", s / 60, s % 60)
    } else {
        let m = (ms / 60_000.0).round() as u64;
        format!("{} h {} min", m / 60, m % 60)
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

/// Flat window backdrop. Decorative radial glows behind it do
/// not work: the panels above are opaque, so the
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
        self.shared.auto_restore();
        if !self.save_now() {
            crate::diag::log("Klick: settings could not be saved on exit");
        }
        // A clean close after reaching logic is a healthy
        // start, even inside the ten-second window: confirm
        // now instead of counting the quick close as a
        // failed start toward rollback. (confirm is bound
        // to the running version, so the copy closing after
        // installing an update cannot confirm the new one.)
        if !self.update_confirmed && self.update_confirm_since.is_some() {
            self.update_confirmed = true;
            crate::update::confirm_update_started();
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.shared.mark_logic_ran();
        // logic() runs even while the window is hidden to the tray.
        if !self.update_confirmed {
            match self.update_confirm_since {
                None => self.update_confirm_since = Some(Instant::now()),
                Some(since) if since.elapsed() >= std::time::Duration::from_secs(10) => {
                    self.update_confirmed = true;
                    // Ten healthy seconds in logic() (not draw(): a
                    // start-in-the-tray launch may not draw for a
                    // long time and must never count as failed):
                    // the update works, its rollback copy can go.
                    crate::update::confirm_update_started();
                }
                Some(_) => {}
            }
        }
        if !self.update_check_started {
            self.update_check_started = true;
            // Check-only on start, when the setting allows.
            // Offline failure stays silent (see UpdateUi::poll).
            if lock_read(&self.shared.config).app.check_for_updates {
                self.update.start_check(ctx, false);
            }
        }
        if let Some(event) = self.update.poll() {
            self.handle_update_event(ctx, event);
        }
        self.poll_tray(ctx);
        if crate::system::SHOW_REQUESTED.swap(false, Ordering::SeqCst) {
            self.show_window(ctx);
        }
        let minimized_now = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if self.was_minimized && !minimized_now {
            self.window_visible = true;
            // Restore: the taskbar/monitor may have changed
            // while minimized, leaving the origin partly
            // outside the work area. Clamp position (and get
            // the exact-size correction without throttle).
            self.frame_position_pending = true;
            self.last_frame_correction = None;
        }
        self.was_minimized = minimized_now;
        self.refresh_fixed_frame(ctx);
        if !self.window_visible || minimized_now {
            self.disarm_capture();
            self.pick = None;
            // draw() re-syncs the pick gate, but it does not run
            // while hidden: clear it here or the trigger stays
            // swallowed until the window comes back.
            crate::hotkey::set_pick_active(false);
            crate::hotkey::clear_pad_rect();
            // Same latch, same reason: draw() syncs the
            // text-field gate, but it does not run while
            // hidden. Hiding with a field focused (or
            // Space/Enter trigger + widget focus) left the
            // gate set, so the global trigger — including
            // the press that stops a live run — stayed
            // ignored until the window came back.
            crate::hotkey::set_ui_text_focus(false);
        } else {
            self.poll_pick(ctx);
        }

        let running = self.shared.is_running();
        // The run-start edge for the CPS sparkline lives here,
        // not in draw(): while the window is hidden only
        // logic() runs, so a run stopped and started again in
        // the tray would otherwise inherit the previous run's
        // samples when the window comes back.
        if running {
            if !self.was_running {
                self.cps_hist.clear();
            }
            // The sparkline target follows the LIVE profile:
            // freezing it at run start left the readout
            // comparing against the old CPS/click type after
            // a mid-run edit or auto-switch, while the
            // engine already used the new settings. Here in
            // logic(), so a hidden run stays honest too.
            let p = lock_read(&self.shared.profile);
            let per_cycle = match p.click.click_type {
                ClickType::Single => 1.0,
                ClickType::Double => 2.0,
            };
            self.cps_hist_target = p.cps() as f32 * per_cycle;
        }
        self.was_running = running;
        // All-time totals bank in the stop transition itself
        // (state.rs), so tray/hidden/exit stops all count.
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
                // Seen at the fixed size itself — a clamped
                // axis at or below 100 points counts, or
                // minimize-to-tray could never arm there.
                if at_fixed_frame_size((rect.width(), rect.height()), self.fixed_size) && !minimized
                {
                    self.saw_full_size = true;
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
        }
        // Hidden while running needs no branch here: the
        // tray CPS tick is a LiveText reason in
        // schedule_live_repaint below, armed through the
        // watchdog instead of a droppable delayed repaint.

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
        self.divider_ys.clear();
        self.section_rects = [None; 3];
        self.route_button_rects.clear();
        self.warning_rect = None;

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
        // Captured before the clone: an auto-switch swap
        // landing during this frame moves the version, and
        // the write-back at the end must then stand down
        // instead of stomping the swapped-in profile.
        let profile_version_before = self.shared.profile_version();
        let mut profile = lock_read(&self.shared.profile).clone();
        let profile_before = profile.clone();
        let dark = app_cfg.dark_theme;

        if ctx.input(|i| i.viewport().close_requested()) {
            let to_tray = app_cfg.minimize_to_tray_on_close;
            let will_hide = close_decision(self.shared.exit_requested(), to_tray)
                == CloseDecision::CancelAndHide
                && self.tray.is_some();
            // The X button must not kill the verify/swap seconds
            // either (exit_app guards the tray/button paths).
            // Hiding to the tray is not an exit and claims
            // nothing; a close that really exits claims
            // cancellation atomically, so a swap the worker
            // committed after the last poll still refuses it.
            if !self.shared.exit_requested()
                && (matches!(
                    self.update.status(),
                    crate::update::UpdateStatus::Verifying { .. }
                        | crate::update::UpdateStatus::Installing { .. }
                ) || (!will_hide && !self.update.cancel_for_exit()))
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.say("The update is installing — one moment.");
            }
            if will_hide {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.window_visible = false;
                ctx.request_repaint();
            }
        }

        // Flat backdrop over the whole window (see paint_backdrop).
        paint_backdrop(ui, dark);
        let window_w = ui.max_rect().width();
        // Tooltips never wider than the (possibly clamped) window.
        for theme_kind in [egui::Theme::Dark, egui::Theme::Light] {
            ctx.style_mut_of(theme_kind, |style| {
                style.spacing.tooltip_width = (window_w - 24.0).clamp(160.0, 320.0);
            });
        }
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
            });

        // Body above, footer strip below, allocated by hand in
        // that order: egui panels register in code order, and a
        // bottom panel must be declared before the central one,
        // which put the footer icons second in Tab order —
        // before every control in the tab body. Same geometry
        // as the panels: central fills all but the 42pt footer
        // strip (30 tall, 6 above the bottom, x16..window-16).
        let body_rect = ui.available_rect_before_wrap();
        let central_size = egui::vec2(body_rect.width(), (body_rect.height() - 42.0).max(0.0));
        ui.allocate_ui_with_layout(central_size, Layout::top_down(Align::Min), |ui| {
            ui.set_min_size(central_size);
            ui.set_max_size(central_size);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2)))
                .show(ui, |ui| {
                    if let Some((msg, at)) = self.toast.clone() {
                        if at.elapsed() < Duration::from_secs(4) {
                            // Overlay pill: a toast must not shove START
                            // and the test pad down the window.
                            egui::Area::new(Id::unique("kc_toast"))
                                .order(egui::Order::Foreground)
                                .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -58.0))
                                .interactable(false)
                                .show(&ctx, |ui| {
                                    egui::Frame::new()
                                        .fill(theme::raised_fill(dark))
                                        .stroke(egui::Stroke::new(1.0, theme::glass_border(dark)))
                                        .corner_radius(14.0)
                                        .shadow(theme::panel_shadow(dark))
                                        .inner_margin(egui::Margin::symmetric(14, 7))
                                        .show(ui, |ui| {
                                            // Wrap inside the window:
                                            // a long toast overflowed
                                            // below ~340 wide.
                                            ui.set_max_width((window_w - 60.0).max(160.0));
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(msg)
                                                        .size(12.0)
                                                        .color(theme::accent_text(dark)),
                                                )
                                                .wrap(),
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
                                    Tab::Profiles => self.tab_profiles(ui, dark),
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
        });
        // Footer strip, after the body for Tab order.
        ui.allocate_ui_with_layout(
            egui::vec2(body_rect.width(), 42.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_size(egui::vec2(body_rect.width(), 42.0));
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(16.0);
                let size = egui::vec2((window_w - 32.0).max(200.0), 30.0);
                ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_size(size);
                    ui.set_max_size(size);
                    // The strip zeroed item spacing for its own
                    // packing; the footer reads it as its gap.
                    ui.spacing_mut().item_spacing.x = 8.0;
                    enabled_ui(ui, !self.capture_blocks_input, |ui| {
                        self.footer(ui, dark);
                    });
                });
            },
        );

        // Chrome seams, painted on the root so neither is
        // clipped by its panel: symmetric around the panels
        // (header seam 55.5, panel top 70; panel bottom 594,
        // footer seam 608.5 at the fixed frame). The old
        // footer seam sat at 617.5 inside the footer panel's
        // clip and was invisible.
        {
            let r = ui.max_rect();
            let seam = egui::Stroke::new(1.0, theme::border(dark));
            ui.painter().line_segment(
                [egui::pos2(r.left(), 55.5), egui::pos2(r.right(), 55.5)],
                seam,
            );
            let y = r.bottom() - 51.5;
            ui.painter()
                .line_segment([egui::pos2(r.left(), y), egui::pos2(r.right(), y)], seam);
        }
        self.notice_banner(&ctx, dark, window_w);
        self.warning_banner(&ctx, dark, window_w);
        // Update banner yields the strip to the capture notice
        // and the admin warning; the dialog sits above all.
        let warning_showing = self.tab == Tab::Clicker
            && (self.shared.admin_blocked.load(Ordering::SeqCst)
                || self.shared.send_failures.load(Ordering::SeqCst) > 0);
        let (dismissed, checks_enabled) = {
            let cfg = lock_read(&self.shared.config);
            (cfg.app.update_dismissed.clone(), cfg.app.check_for_updates)
        };
        if let Some(event) = self.update.banner(
            &ctx,
            dark,
            window_w,
            &dismissed,
            checks_enabled,
            self.capture_blocks_input || warning_showing,
        ) {
            self.handle_update_event(&ctx, event);
        }
        let block_reason = crate::update::install_block_reason(self.shared.is_running());
        if let Some(event) = self.update.dialog(&ctx, dark, block_reason) {
            self.handle_update_event(&ctx, event);
        }

        // Write back only edits made in THIS frame (a capture or pick
        // writes the live profile directly and must not be undone),
        // and only while the live profile is still the one this
        // frame started from.
        if profile != profile_before {
            profile.clamp();
            let mut live = lock_write(&self.shared.profile);
            if profile_writeback_allowed(
                true,
                profile_version_before,
                self.shared.profile_version(),
                *live == profile_before,
            ) {
                *live = profile;
                drop(live);
                self.shared.bump_profile_version();
                self.mark_dirty();
            }
        }

        if app_cfg != app_before {
            // Bookkeeping the UI does not edit (all-time totals,
            // the auto-switch snapshot) may have changed under
            // this frame; never write the stale copy back over
            // it.
            let mut cfg = lock_write(&self.shared.config);
            app_cfg.session_clicks = cfg.app.session_clicks;
            app_cfg.session_seconds = cfg.app.session_seconds;
            app_cfg.session_fraction_ms = cfg.app.session_fraction_ms;
            app_cfg.auto_restore_profile = cfg.app.auto_restore_profile.clone();
            app_cfg.update_dismissed = cfg.app.update_dismissed.clone();
            cfg.app = app_cfg.clone();
            drop(cfg);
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
        // Settings with a fresh last press: the "s ago" age
        // (shown to 0.1 s) ticks at 100 ms even with no
        // mouse movement.
        let settings_age = LiveText {
            settings_tab: true,
            last_press_age_ms: Some(5_000),
            ..idle
        };
        assert_eq!(
            live_repaint_interval(settings_age),
            Some(Duration::from_millis(100))
        );
        // Past a minute, trigger not held: whole seconds at
        // 1 s, not 10 fps forever.
        let stale_age = LiveText {
            settings_tab: true,
            last_press_age_ms: Some(61_000),
            ..idle
        };
        assert_eq!(
            live_repaint_interval(stale_age),
            Some(Duration::from_secs(1))
        );
        // Held trigger lights up live too, fresh or stale.
        for age in [None, Some(61_000)] {
            let held = LiveText {
                settings_tab: true,
                last_press_age_ms: age,
                trigger_held: true,
                ..idle
            };
            assert_eq!(
                live_repaint_interval(held),
                Some(Duration::from_millis(100))
            );
        }
        // Other tabs do not pay for the Input check card.
        let clicker_age = LiveText {
            last_press_age_ms: Some(5_000),
            ..idle
        };
        assert_eq!(live_repaint_interval(clicker_age), None);
        let clicker_stale = LiveText {
            last_press_age_ms: Some(61_000),
            ..idle
        };
        assert_eq!(live_repaint_interval(clicker_stale), None);
        // A pending frame correction retries through the
        // watchdog at 260 ms; faster live reasons still win.
        let frame = LiveText {
            frame_pending: true,
            ..idle
        };
        assert_eq!(
            live_repaint_interval(frame),
            Some(Duration::from_millis(260))
        );
        let frame_running = LiveText {
            frame_pending: true,
            running: true,
            ..idle
        };
        assert_eq!(
            live_repaint_interval(frame_running),
            Some(Duration::from_millis(100))
        );
        let frame_stale = LiveText {
            frame_pending: true,
            settings_tab: true,
            last_press_age_ms: Some(61_000),
            ..idle
        };
        assert_eq!(
            live_repaint_interval(frame_stale),
            Some(Duration::from_millis(260))
        );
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
        // Hidden to tray and idle: no UI timer at all, frame
        // retry included (show/restore re-arms it).
        let hidden = LiveText {
            window_visible: false,
            settings_tab: true,
            last_press_age_ms: Some(5_000),
            frame_pending: true,
            ..Default::default()
        };
        assert_eq!(live_repaint_interval(hidden), None);
        // Hidden while clicking ticks at 500 ms through the
        // watchdog: the tray tooltip CPS rides it, not a
        // droppable delayed repaint.
        let hidden_running = LiveText {
            running: true,
            ..hidden
        };
        assert_eq!(
            live_repaint_interval(hidden_running),
            Some(Duration::from_millis(500))
        );
        // A pending deferred save still ticks while hidden,
        // so the retry cannot be lost with a dropped repaint.
        let hidden_save = LiveText {
            save_pending: true,
            ..hidden
        };
        assert_eq!(
            live_repaint_interval(hidden_save),
            Some(Duration::from_millis(500))
        );
        // An unconfirmed update ticks while hidden until the
        // healthy-start confirmation lands.
        let hidden_unconfirmed = LiveText {
            update_unconfirmed: true,
            ..hidden
        };
        assert_eq!(
            live_repaint_interval(hidden_unconfirmed),
            Some(Duration::from_millis(500))
        );
        // The soonest reason wins: a pending save (500 ms)
        // never outranks busy polling (16 ms) or running
        // stats (100 ms).
        let save_busy = LiveText {
            save_pending: true,
            busy: true,
            ..idle
        };
        assert_eq!(
            live_repaint_interval(save_busy),
            Some(Duration::from_millis(16))
        );
        let save_running = LiveText {
            save_pending: true,
            running: true,
            ..idle
        };
        assert_eq!(
            live_repaint_interval(save_running),
            Some(Duration::from_millis(100))
        );
    }

    #[test]
    fn route_remove_and_move_up_same_frame_apply_one() {
        // Both clicked in one frame at the last row: applying
        // both removed the point, then swapped past the end.
        let mut points = vec![1, 2, 3];
        apply_route_action(&mut points, Some(2), Some(2));
        assert_eq!(points, vec![1, 2]);
        // Move-up alone still swaps; stale indices are inert.
        let mut points = vec![1, 2, 3];
        apply_route_action(&mut points, None, Some(2));
        assert_eq!(points, vec![1, 3, 2]);
        apply_route_action(&mut points, None, Some(0));
        apply_route_action(&mut points, None, Some(99));
        apply_route_action(&mut points, Some(99), None);
        assert_eq!(points, vec![1, 3, 2]);
    }

    #[test]
    fn profile_writeback_stands_down_after_a_swap() {
        assert!(profile_writeback_allowed(true, 7, 7, true));
        // Auto-switch moved the version mid-frame: no stomp.
        assert!(!profile_writeback_allowed(true, 7, 8, true));
        assert!(!profile_writeback_allowed(false, 7, 7, true));
        // Swap wrote the live profile but had not bumped
        // the version yet when the check ran: the live
        // compare under the lock still stands it down.
        assert!(!profile_writeback_allowed(true, 7, 7, false));
    }

    #[test]
    fn press_age_text_matches_the_tick() {
        assert_eq!(press_age_text(0.04), "0.0 s ago");
        assert_eq!(press_age_text(12.34), "12.3 s ago");
        assert_eq!(press_age_text(60.0), "60.0 s ago");
        assert_eq!(press_age_text(61.9), "61 s ago");
        assert_eq!(press_age_text(3599.0), "3599 s ago");
        assert_eq!(press_age_text(3600.0), "60 min ago");
        assert_eq!(press_age_text(7325.0), "122 min ago");
        // Same floor as fmt_cps/fmt_ms/clock: a negative age
        // printed "-5.0 s ago" raw, NaN fell through to
        // "0 min ago", and infinity saturated the minute
        // count.
        assert_eq!(press_age_text(-5.0), "0.0 s ago");
        assert_eq!(press_age_text(f64::NAN), "0.0 s ago");
        assert_eq!(press_age_text(f64::INFINITY), "0.0 s ago");
    }

    #[test]
    fn tiny_clamped_axis_still_corrects_and_arms() {
        // Fixed axis at/below 100: mismatch is judged
        // against the fixed size, not an absolute floor.
        let fixed = (90.0, 660.0);
        assert!(!frame_size_mismatch((90.0, 660.0), fixed));
        assert!(frame_size_mismatch((120.0, 660.0), fixed));
        assert!(frame_size_mismatch((90.0, 600.0), fixed));
        assert!(at_fixed_frame_size((90.0, 660.0), fixed));
        assert!(at_fixed_frame_size((90.4, 659.6), fixed));
        assert!(!at_fixed_frame_size((120.0, 660.0), fixed));
        // Both axes tiny.
        let tiny = (80.0, 90.0);
        assert!(!frame_size_mismatch(tiny, tiny));
        assert!(frame_size_mismatch((80.0, 140.0), tiny));
        assert!(at_fixed_frame_size(tiny, tiny));
        // Broken readings owe no correction and arm nothing.
        assert!(!frame_size_mismatch((0.0, 0.0), fixed));
        assert!(!frame_size_mismatch((f32::NAN, 660.0), fixed));
        assert!(!at_fixed_frame_size((0.0, 660.0), fixed));
    }

    #[test]
    fn f12_target_capture_is_refused_trigger_is_not() {
        let f12 = PressTarget::Key { key: 0x7B };
        assert!(capture_rejection(false, f12).is_some());
        assert!(capture_rejection(true, f12).is_none());
        assert!(capture_rejection(false, PressTarget::Key { key: 0x41 }).is_none());
        assert!(capture_rejection(false, PressTarget::Mouse(ClickButton::Left)).is_none());
    }

    #[test]
    fn fixed_frame_is_exactly_the_safe_size() {
        // Normal/large display: exactly the fixed frame.
        assert_eq!(fixed_window_size(None), (960.0, 660.0));
        assert_eq!(fixed_window_size(Some((1920.0, 1040.0))), (960.0, 660.0));
        assert_eq!(fixed_window_size(Some((3840.0, 2160.0))), (960.0, 660.0));
        // Small work area: fixed at the clamped size, axis-by-axis.
        assert_eq!(fixed_window_size(Some((820.0, 900.0))), (820.0, 660.0));
        assert_eq!(fixed_window_size(Some((1200.0, 540.0))), (960.0, 540.0));
        assert_eq!(fixed_window_size(Some((700.0, 500.0))), (700.0, 500.0));
        // Even a tiny work area wins over an artificial floor.
        assert_eq!(fixed_window_size(Some((320.0, 240.0))), (320.0, 240.0));
        // Broken capacity readings cannot shrink the fixed frame.
        assert_eq!(
            fixed_window_size(Some((f32::NAN, f32::INFINITY))),
            (960.0, 660.0)
        );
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
        // Rounding must not cross the unit boundary it just
        // missed: 999.99 ms is "1.00 s", never "1000.0 ms".
        assert_eq!(fmt_ms(9.999), "10.0 ms");
        assert_eq!(fmt_ms(999.99), "1.00 s");
        assert_eq!(fmt_ms(59_999.0), "1 min 0 s");
        // The longest allowed interval is exactly one hour:
        // it must not read as "60 min 0 s". Just under the
        // rounding boundary the seconds stay exact.
        assert_eq!(fmt_ms(3_599_499.0), "59 min 59 s");
        assert_eq!(fmt_ms(3_600_000.0), "1 h 0 min");
        assert_eq!(fmt_cps(12.34), "12.3");
        assert_eq!(fmt_cps(9.996), "10.0");
        assert_eq!(fmt_cps(99.96), "100");
        // Slow intervals are allowed to 3 600 000 ms, whose
        // rate must not round to a false "0.00".
        assert_eq!(fmt_cps(0.05), "0.0500");
        assert_eq!(fmt_cps(1000.0 / 3_600_000.0), "0.000278");
        assert_eq!(fmt_cps(0.09996), "0.100");
        // A rate readout never shows inf/NaN/negative raw.
        assert_eq!(fmt_cps(f64::INFINITY), "0.000000");
        assert_eq!(fmt_cps(f64::NAN), "0.000000");
        assert_eq!(fmt_cps(-5.0), "0.000000");
        // Duration readouts follow the same rule: a negative
        // or non-finite span floors to zero, never "-5.00 ms",
        // "0 h 0 min" for NaN, or a saturated hour count.
        assert_eq!(fmt_ms(-5.0), "0.00 ms");
        assert_eq!(fmt_ms(f64::NAN), "0.00 ms");
        assert_eq!(fmt_ms(f64::INFINITY), "0.00 ms");
        assert_eq!(clock(f64::INFINITY), "00:00");
        assert_eq!(clock(f64::NAN), "00:00");
        // Hero readout: one decimal normally, the fmt_cps
        // ladder below it, plain "0.0" for a true zero.
        assert_eq!(hero_cps_text(12.34), "12.3");
        assert_eq!(hero_cps_text(0.0), "0.0");
        assert_eq!(hero_cps_text(1000.0 / 3_600_000.0), "0.000278");
        assert_eq!(hero_cps_text(0.04), "0.0400");
        assert_eq!(hero_cps_text(f64::INFINITY), "0.0");
        assert_eq!(hero_cps_text(f64::NAN), "0.0");
        assert_eq!(hero_cps_text(-5.0), "0.0");
        // The editable CPS field follows the same ladder
        // (floored at two decimals), never a false "0.00".
        assert_eq!(cps_field_decimals(12.34), 2);
        assert_eq!(cps_field_decimals(0.5), 3);
        assert_eq!(cps_field_decimals(0.05), 4);
        assert_eq!(cps_field_decimals(1000.0 / 3_600_000.0), 6);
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
        // Scatter is dead in Cursor mode (the engine returns
        // before applying it), so a leftover value there is
        // no variation; in Spot mode it really scatters.
        profile.position.jitter_px = 5.0;
        assert_eq!(profile.position.mode, PositionMode::Cursor);
        assert!(preset_matches(&profile, &PRESETS[0]));
        profile.position.mode = PositionMode::Fixed;
        profile.position.fixed = Some(Point { x: 10, y: 20 });
        assert!(!preset_matches(&profile, &PRESETS[0]));
        profile.position.jitter_px = 0.0;
        profile.position.mode = PositionMode::Cursor;
        // A warm-up starting at 100% never slows anything:
        // the engine's ramp factor is 1.0 from the first
        // click, so it is no variation either.
        profile.random.ramp_secs = 10.0;
        profile.random.ramp_start_pct = 100.0;
        assert!(preset_matches(&profile, &PRESETS[0]));
        profile.random.ramp_start_pct = 99.0; // a real warm-up
        assert!(!preset_matches(&profile, &PRESETS[0]));
        profile.random.ramp_secs = 0.0;
        // Area/Route vary the landing spot by themselves,
        // even with scatter at 0: a multi-pixel area picks a
        // random point in it, a route walks its points.
        profile.position.mode = PositionMode::Area;
        profile.position.area_w = 400;
        profile.position.area_h = 300;
        assert!(!preset_matches(&profile, &PRESETS[0]));
        profile.position.area_w = 1;
        profile.position.area_h = 1; // one pixel: no variation
        assert!(preset_matches(&profile, &PRESETS[0]));
        profile.position.mode = PositionMode::Points;
        profile.position.points = vec![Point { x: 10, y: 20 }, Point { x: 30, y: 40 }];
        assert!(!preset_matches(&profile, &PRESETS[0]));
        profile.position.points = vec![Point { x: 10, y: 20 }, Point { x: 10, y: 20 }];
        assert!(preset_matches(&profile, &PRESETS[0]));
        // Scatter is dead with no spot picked / an empty
        // route too: the engine returns "click at the
        // cursor" before applying it, exactly like Cursor
        // mode — a leftover value there flipped the chip to
        // Custom over a field that does nothing.
        profile.position.jitter_px = 5.0;
        profile.position.mode = PositionMode::Fixed;
        profile.position.fixed = None;
        assert!(preset_matches(&profile, &PRESETS[0]));
        profile.position.mode = PositionMode::Points;
        profile.position.points = Vec::new();
        assert!(preset_matches(&profile, &PRESETS[0]));
        // Picking a point makes the scatter effective again.
        profile.position.points = vec![Point { x: 10, y: 20 }];
        assert!(!preset_matches(&profile, &PRESETS[0]));
    }

    #[test]
    fn preset_match_ignores_ineffective_fields() {
        // Subtle has no warm-up and no burst rest, so the
        // ramp-start and rest-length values cannot change
        // anything while those breaks are off — editing them
        // must not flip the chip to Custom (Exact already
        // ignores ineffective variation the same way).
        let mut profile = Profile::default();
        apply_preset(&mut profile, &PRESETS[1]); // Subtle
        assert!(preset_matches(&profile, &PRESETS[1]));
        profile.random.burst_pause_ms = 250.0; // burst clicks still 0
        profile.random.ramp_start_pct = 80.0; // warm-up still 0 s
        assert!(preset_matches(&profile, &PRESETS[1]));
        // Turning the break on makes the value effective again.
        profile.random.burst_clicks = 10;
        assert!(!preset_matches(&profile, &PRESETS[1]));
    }
}
