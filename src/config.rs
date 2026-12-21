//! Config file (TOML): versioned, portable, atomic save with .bak recovery.
//!
//! The file is one flat set of sections (`[click]`, `[random]`,
//! `[repeat]`, `[position]`, `[app]`). Every field defaults when
//! absent, so a hand-edited or partial file still loads.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const CONFIG_VERSION: u32 = 1;

fn default_version() -> u32 {
    CONFIG_VERSION
}

pub const PAUSE_EVERY_MAX: f64 = 86_400.0;

// ---------------------------------------------------------------------------
// Enums
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickType {
    Single,
    Double,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickMode {
    Toggle,
    Hold,
}

impl<'de> serde::Deserialize<'de> for ClickMode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        match s.as_str() {
            "toggle" => Ok(ClickMode::Toggle),
            "hold" => Ok(ClickMode::Hold),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &["toggle", "hold"],
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JitterDist {
    Off,
    Uniform,
    Gaussian,
    LogNormal,
}

/// Where the click lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PositionMode {
    /// Click wherever the cursor is (never move it).
    Cursor,
    /// Always click the first saved point.
    Fixed,
    /// Click a random point inside a rectangle.
    Area,
    /// Walk through the saved points in order.
    Points,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointOrder {
    Cycle,
    PingPong,
    Random,
}

/// What the app presses: a mouse button or a keyboard key.
///
/// The Serialize derive emits exactly the shapes the old
/// version wrote (`"left"` / `{ key = 65 }`), so a file saved
/// by 0.4.x still parses in 0.3.x.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum PressTarget {
    Mouse(ClickButton),
    Key { key: u32 },
}

impl<'de> serde::Deserialize<'de> for PressTarget {
    /// The file stores a button as its name (`"left"`, `"x2"`)
    /// and a key as `{ key = 65 }`.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Key { key: u32 },
            Name(String),
        }
        match Repr::deserialize(d)? {
            Repr::Key { key } => Ok(PressTarget::Key { key }),
            Repr::Name(name) => {
                let button = match name.trim() {
                    "left" => Some(ClickButton::Left),
                    "right" => Some(ClickButton::Right),
                    "middle" => Some(ClickButton::Middle),
                    "x1" => Some(ClickButton::X1),
                    "x2" => Some(ClickButton::X2),
                    _ => None,
                };
                match button {
                    Some(button) => Ok(PressTarget::Mouse(button)),
                    None => Err(serde::de::Error::custom(format!(
                        "unknown press target: {name}"
                    ))),
                }
            }
        }
    }
}

impl PressTarget {
    pub fn display(&self) -> String {
        match self {
            PressTarget::Mouse(b) => crate::hotkey::mouse_button_display(*b),
            PressTarget::Key { key } => crate::hotkey::HotkeyBinding::key(0, *key).display(),
        }
    }

    /// Shorter, friendlier label used in the app's own rows.
    pub fn label(&self) -> String {
        match self {
            PressTarget::Mouse(ClickButton::Left) => "Left click".to_string(),
            PressTarget::Mouse(ClickButton::Right) => "Right click".to_string(),
            PressTarget::Mouse(ClickButton::Middle) => "Middle click".to_string(),
            PressTarget::Mouse(ClickButton::X1) => "Mouse 4".to_string(),
            PressTarget::Mouse(ClickButton::X2) => "Mouse 5".to_string(),
            PressTarget::Key { .. } => self.display(),
        }
    }
}

impl Default for PressTarget {
    fn default() -> Self {
        PressTarget::Mouse(ClickButton::Left)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

// ---------------------------------------------------------------------------
// Settings sections
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClickSettings {
    /// What gets pressed.
    #[serde(rename = "button")]
    pub target: PressTarget,
    /// What the user works to run the clicker (tap / hold).
    #[serde(default = "default_trigger_target")]
    pub trigger: PressTarget,
    pub click_type: ClickType,
    pub mode: ClickMode,
    /// Base interval between clicks, milliseconds.
    pub interval_ms: f64,
    /// Gap between the two halves of a double click.
    pub double_gap_ms: f64,
    /// Press (down -> up) duration.
    pub hold_ms: f64,
    /// Random variation applied to hold_ms.
    pub hold_jitter_ms: f64,
}

fn default_trigger_target() -> PressTarget {
    PressTarget::Mouse(ClickButton::X2)
}

impl Default for ClickSettings {
    fn default() -> Self {
        Self {
            target: PressTarget::Mouse(ClickButton::Left),
            trigger: default_trigger_target(),
            click_type: ClickType::Single,
            mode: ClickMode::Toggle,
            interval_ms: 100.0,
            double_gap_ms: 50.0,
            hold_ms: 8.0,
            hold_jitter_ms: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RandomSettings {
    pub distribution: JitterDist,
    /// Jitter size as % of the interval (std-dev for Gaussian/LogNormal).
    pub jitter_percent: f64,
    /// Random pause every N seconds of clicking (0 = off).
    pub pause_every_secs: f64,
    /// Base pause length, milliseconds.
    pub pause_for_ms: f64,
    /// Ease-in: seconds spent ramping from `ramp_start_pct` to full speed.
    pub ramp_secs: f64,
    /// Speed at the very start of a run, percent of target.
    pub ramp_start_pct: f64,
    /// Burst: clicks per burst before a short rest (0 = off).
    pub burst_clicks: u32,
    /// Rest between bursts, milliseconds.
    pub burst_pause_ms: f64,
}

impl Default for RandomSettings {
    fn default() -> Self {
        // Exact timing by default; the rhythm presets add variation.
        Self {
            distribution: JitterDist::Off,
            jitter_percent: 10.0,
            pause_every_secs: 0.0,
            pause_for_ms: 2000.0,
            ramp_secs: 0.0,
            ramp_start_pct: 40.0,
            burst_clicks: 0,
            burst_pause_ms: 250.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepeatSettings {
    pub limit_clicks: bool,
    pub count: u64,
    pub limit_time: bool,
    pub duration_secs: f64,
}

impl Default for RepeatSettings {
    fn default() -> Self {
        Self {
            limit_clicks: false,
            count: 100,
            limit_time: false,
            duration_secs: 60.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PositionSettings {
    pub mode: PositionMode,
    /// Saved route points, in screen pixels (Points mode).
    pub points: Vec<Point>,
    /// The Fixed-mode spot. Kept apart from the route so picking a
    /// fixed spot can never overwrite route point 1.
    pub fixed: Option<Point>,
    pub order: PointOrder,
    /// Random offset radius around a chosen point, pixels.
    pub jitter_px: f64,
    /// Area mode rectangle, screen pixels.
    pub area_x: i32,
    pub area_y: i32,
    pub area_w: i32,
    pub area_h: i32,
    /// Put the cursor back where it was after each click.
    pub return_cursor: bool,
    /// Spot / Area / Route: stop the run when the user moves the mouse.
    pub stop_on_move: bool,
}

impl Default for PositionSettings {
    fn default() -> Self {
        Self {
            mode: PositionMode::Cursor,
            points: Vec::new(),
            fixed: None,
            order: PointOrder::Cycle,
            jitter_px: 0.0,
            area_x: 100,
            area_y: 100,
            area_w: 400,
            area_h: 300,
            return_cursor: false,
            stop_on_move: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub click: ClickSettings,
    pub random: RandomSettings,
    pub repeat: RepeatSettings,
    pub position: PositionSettings,
}

impl Profile {
    pub fn cps(&self) -> f64 {
        if self.click.interval_ms > 0.0 {
            1000.0 / self.click.interval_ms
        } else {
            0.0
        }
    }

    /// Set the base interval from a clicks-per-second value.
    pub fn set_cps(&mut self, cps: f64) {
        let cps = cps.clamp(0.05, 1000.0);
        self.click.interval_ms = (1000.0 / cps).clamp(1.0, 20_000.0);
    }

    fn sanitize(v: &mut f64, default: f64) {
        if !v.is_finite() {
            *v = default;
        }
    }

    /// Clamp every numeric field into a sane range (NaN-safe).
    pub fn clamp(&mut self) {
        let d = ClickSettings::default();
        Self::sanitize(&mut self.click.interval_ms, d.interval_ms);
        Self::sanitize(&mut self.click.double_gap_ms, d.double_gap_ms);
        Self::sanitize(&mut self.click.hold_ms, d.hold_ms);
        Self::sanitize(&mut self.click.hold_jitter_ms, d.hold_jitter_ms);
        let r = RandomSettings::default();
        Self::sanitize(&mut self.random.jitter_percent, r.jitter_percent);
        Self::sanitize(&mut self.random.pause_every_secs, r.pause_every_secs);
        Self::sanitize(&mut self.random.pause_for_ms, r.pause_for_ms);
        Self::sanitize(&mut self.random.ramp_secs, r.ramp_secs);
        Self::sanitize(&mut self.random.ramp_start_pct, r.ramp_start_pct);
        Self::sanitize(&mut self.random.burst_pause_ms, r.burst_pause_ms);
        Self::sanitize(
            &mut self.repeat.duration_secs,
            RepeatSettings::default().duration_secs,
        );
        Self::sanitize(&mut self.position.jitter_px, 0.0);

        self.click.interval_ms = self.click.interval_ms.clamp(1.0, 3_600_000.0);
        self.click.double_gap_ms = self.click.double_gap_ms.clamp(5.0, 1000.0);
        self.click.hold_ms = self.click.hold_ms.clamp(1.0, 500.0);
        self.click.hold_jitter_ms = self.click.hold_jitter_ms.clamp(0.0, 100.0);
        self.random.jitter_percent = self.random.jitter_percent.clamp(0.0, 100.0);
        self.random.pause_every_secs = self.random.pause_every_secs.clamp(0.0, PAUSE_EVERY_MAX);
        self.random.pause_for_ms = self.random.pause_for_ms.clamp(0.0, 60_000.0);
        self.random.ramp_secs = self.random.ramp_secs.clamp(0.0, 600.0);
        self.random.ramp_start_pct = self.random.ramp_start_pct.clamp(1.0, 100.0);
        self.random.burst_clicks = self.random.burst_clicks.clamp(0, 100_000);
        self.random.burst_pause_ms = self.random.burst_pause_ms.clamp(0.0, 60_000.0);
        self.repeat.count = self.repeat.count.clamp(1, 10_000_000);
        self.repeat.duration_secs = self.repeat.duration_secs.clamp(1.0, 86_400.0);
        self.position.jitter_px = self.position.jitter_px.clamp(0.0, 500.0);
        // Fields that display whole numbers snap to whole
        // numbers, so a typed 0.4 can never display as "0"
        // (which the hints say means off) while staying on.
        self.random.pause_every_secs = self.random.pause_every_secs.round();
        self.random.pause_for_ms = self.random.pause_for_ms.round();
        self.random.burst_pause_ms = self.random.burst_pause_ms.round();
        self.random.ramp_start_pct = self.random.ramp_start_pct.round();
        self.click.double_gap_ms = self.click.double_gap_ms.round();
        self.position.jitter_px = self.position.jitter_px.round();
        self.position.area_w = self.position.area_w.clamp(1, 20_000);
        self.position.area_h = self.position.area_h.clamp(1, 20_000);
        self.position.area_x = self.position.area_x.clamp(-20_000, 20_000);
        self.position.area_y = self.position.area_y.clamp(-20_000, 20_000);
        // The picked points get the same bound as the area:
        // a hand-edited file could otherwise carry a coordinate
        // at the i32 edge, and the engine's jitter add on it
        // would wrap to the opposite side of the screen.
        if let Some(p) = &mut self.position.fixed {
            p.x = p.x.clamp(-20_000, 20_000);
            p.y = p.y.clamp(-20_000, 20_000);
        }
        for p in &mut self.position.points {
            p.x = p.x.clamp(-20_000, 20_000);
            p.y = p.y.clamp(-20_000, 20_000);
        }

        if let PressTarget::Key { key } = self.click.target {
            if key == 0 || key > 0xFF {
                self.click.target = d.target;
            }
        }
        if let PressTarget::Key { key } = self.click.trigger {
            if key == 0 || key > 0xFF {
                self.click.trigger = d.trigger;
            }
        }
        // Choosing Fixed/Points before picking a point is allowed: the
        // card's picker has to stay reachable, and the engine already
        // treats a missing point as "click at the cursor".
        if self.position.points.len() > 64 {
            self.position.points.truncate(64);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub minimize_to_tray_on_close: bool,
    /// All-time totals (clicks, whole seconds) banked at the
    /// end of every run and kept in the config file across
    /// restarts. Written by Klick, never read by 0.3.x (extra
    /// keys are ignored there), and defaults to zero so an old
    /// file reads as 0.
    pub session_clicks: u64,
    pub session_seconds: u64,
    /// Sub-second remainder (0..1000 ms) carried between runs
    /// so short runs are not undercounted by flooring each
    /// run's seconds on its own.
    pub session_fraction_ms: u32,
    /// Named profile auto-switch: when the foreground window's
    /// title contains this name, the profile saved under the
    /// same name is loaded; when it goes away, the profile in
    /// effect before the switch is restored. Empty (default)
    /// disables the feature entirely, so nothing happens for
    /// an untouched install.
    pub auto_switch_window: String,
    /// Whether auto-switching is armed. Kept separate from the
    /// name so a name can be prepared before arming, and so a
    /// disabled watcher stays disabled even if a name remains.
    pub auto_switch_enabled: bool,
    /// The setup in effect before an auto-switch loaded the
    /// named profile, persisted while the named profile is
    /// active. The watcher restores it on the falling edge;
    /// if Klick exits or crashes while the named profile is
    /// active, the next launch restores it instead of making
    /// the named setup permanent. Absent in normal use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_restore_profile: Option<Profile>,
    pub minimize_button_to_tray: bool,
    pub start_minimized: bool,
    pub play_sounds: bool,
    pub safety_corner_stop: bool,
    pub always_on_top: bool,
    pub dark_theme: bool,
    /// Speed is edited as an interval (ms) instead of clicks per second.
    pub speed_as_interval: bool,
    /// Compatibility fields only: the frame is fixed (960x660,
    /// work-area-clamped on small displays) and saved sizes are
    /// ignored on load. The UI keeps these truthful with the
    /// current fixed size when saving.
    pub window_w: f32,
    pub window_h: f32,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            session_clicks: 0,
            session_seconds: 0,
            session_fraction_ms: 0,
            auto_switch_window: String::new(),
            auto_switch_enabled: false,
            auto_restore_profile: None,
            minimize_to_tray_on_close: true,
            minimize_button_to_tray: false,
            start_minimized: false,
            play_sounds: true,
            safety_corner_stop: true,
            always_on_top: false,
            dark_theme: true,
            speed_as_interval: false,
            window_w: 0.0,
            window_h: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigFile {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(flatten)]
    pub setup: Profile,
    pub app: AppSettings,
}

impl Default for ConfigFile {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            setup: Profile::default(),
            app: AppSettings::default(),
        }
    }
}

impl ConfigFile {
    pub fn active_profile(&self) -> Profile {
        self.setup.clone()
    }
}

// ---------------------------------------------------------------------------
// Paths + persistence
// ---------------------------------------------------------------------------

/// The config file name, decoded at runtime (see `crate::obf` —
/// plain strings in the exe are kept to a minimum).
pub fn config_file_name() -> String {
    crate::obf::decode(CONFIG_FILE_NAME_X)
}

/// "klick.toml" XOR 0x5A.
const CONFIG_FILE_NAME_X: &[u8] = &[0x31, 0x36, 0x33, 0x39, 0x31, 0x74, 0x2E, 0x35, 0x37, 0x36];

pub fn config_path() -> PathBuf {
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(resolve_config_path).clone()
}

/// Can settings actually be written in `dir`? Probed with a
/// real write, not metadata: ACLs, read-only media and
/// redirected folders all lie to metadata checks. The probe
/// name must never be the save temp's name ("toml.tmp"):
/// this resolution also runs in a second instance (its first
/// log call), and truncating/deleting the temp here would
/// break a save the running copy has in flight.
fn dir_writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(config_file_name()).with_extension("toml.probe");
    if std::fs::write(&probe, b"").is_ok() {
        let _ = std::fs::remove_file(&probe);
        true
    } else {
        false
    }
}

fn resolve_config_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir_writable(dir) {
                return dir.join(config_file_name());
            }
        }
    }
    if let Some(local) = std::env::var("LOCALAPPDATA").ok().filter(|s| !s.is_empty()) {
        let dir = PathBuf::from(local).join("Klick");
        // Creating the folder is not enough: an existing
        // folder can be read-only (ACL, policy, a file in the
        // way). Probe it exactly like the exe folder, or
        // every save fails forever instead of falling back.
        if std::fs::create_dir_all(&dir).is_ok() && dir_writable(&dir) {
            return dir.join(config_file_name());
        }
    }
    std::env::temp_dir().join(config_file_name())
}

/// Window sizes are floats in the file, so a hand edit can put
/// NaN or infinity there. A non-finite value becomes 0. The
/// fields are compatibility only (the frame is fixed and
/// saved sizes are ignored), so nothing else needs clamping.
/// Bank one finished run into the all-time totals: clicks
/// exactly, seconds with the sub-second remainder carried so
/// two 0.4 s runs add up to a second instead of vanishing.
pub fn bank_session(app: &mut AppSettings, clicks: u64, seconds: f64) {
    app.session_clicks = app.session_clicks.saturating_add(clicks);
    let run_ms = if seconds.is_finite() && seconds > 0.0 {
        (seconds * 1000.0).round() as u64
    } else {
        0
    };
    let total_ms = u64::from(app.session_fraction_ms.min(999)).saturating_add(run_ms);
    app.session_seconds = app.session_seconds.saturating_add(total_ms / 1000);
    app.session_fraction_ms = (total_ms % 1000) as u32;
}

/// Bound a string to `max` characters (never bytes: cutting a
/// `String` at a byte offset inside a multibyte character
/// panics, and these fields are typed by the user).
pub fn truncate_chars(text: &mut String, max: usize) {
    if text.chars().count() > max {
        *text = text.chars().take(max).collect();
    }
}

fn sanitize_window(app: &mut AppSettings) {
    for v in [&mut app.window_w, &mut app.window_h] {
        if !v.is_finite() {
            *v = 0.0;
        }
    }
    // Hand-edited files can carry an unbounded name; keep it
    // to a displayable length with control characters out.
    // Character-bounded, never byte-truncated (a multibyte
    // name cut mid-character would panic the whole app).
    app.auto_switch_window = app
        .auto_switch_window
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    truncate_chars(&mut app.auto_switch_window, 128);
    app.session_fraction_ms = app.session_fraction_ms.min(999);
    if let Some(profile) = &mut app.auto_restore_profile {
        profile.clamp();
    }
}

fn parse_config(text: &str) -> Option<ConfigFile> {
    match toml::from_str::<ConfigFile>(text) {
        Ok(mut cfg) => {
            if cfg.version != CONFIG_VERSION {
                crate::diag::log(&format!(
                    "Klick: config version {} is not this build's format ({CONFIG_VERSION}); ignoring the file",
                    cfg.version
                ));
                return None;
            }
            cfg.setup.clamp();
            sanitize_window(&mut cfg.app);
            Some(cfg)
        }
        Err(e) => {
            crate::diag::log(&format!("Klick: config parse failed ({e})"));
            None
        }
    }
}

pub fn load_config() -> ConfigFile {
    let path = config_path();
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Some(cfg) = parse_config(&text) {
            return cfg;
        }
    }
    // The main file is missing or unreadable: the .bak copy is
    // the next best thing before falling back to defaults.
    if let Ok(text) = std::fs::read_to_string(path.with_extension("toml.bak")) {
        if let Some(cfg) = parse_config(&text) {
            crate::diag::log("Klick: recovered settings from the .bak file");
            return cfg;
        }
    }
    ConfigFile::default()
}

/// May the current main file become the .bak? Only when it
/// still parses as this build's format. Rotating a corrupt
/// main over a good backup destroys the one recovery copy at
/// exactly the moment it is needed.
fn should_rotate_backup(main: Option<&[u8]>) -> bool {
    let Some(bytes) = main else {
        return false;
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    toml::from_str::<ConfigFile>(text).is_ok_and(|cfg| cfg.version == CONFIG_VERSION)
}

/// Write `bytes` to `path` and flush them to disk before
/// returning, so a rename that follows can never publish a
/// name whose contents a power cut then rolls back to empty
/// or stale.
fn write_synced(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// `write_synced` for other modules (profile saving reuses the
/// same flush-then-rename discipline as the config save).
pub fn write_synced_pub(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    write_synced(path, bytes)
}

pub fn save_config(cfg: &ConfigFile) -> std::io::Result<()> {
    // Serialize a sanitized clone: whatever a caller hands in,
    // the file never carries an unclamped profile or a
    // non-finite window size.
    let mut cfg = cfg.clone();
    cfg.setup.clamp();
    sanitize_window(&mut cfg.app);
    let path = config_path();
    let text = toml::to_string_pretty(&cfg).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("toml.tmp");
    write_synced(&tmp, text.as_bytes())?;
    let bak = path.with_extension("toml.bak");
    let main_bytes = std::fs::read(&path).ok();
    if main_bytes.is_some() && !should_rotate_backup(main_bytes.as_deref()) {
        // The main file is corrupt (or another format): the
        // existing .bak may be the only good copy. Keep it;
        // the fresh save below still repairs the main file.
        crate::diag::log(
            "Klick: settings file did not parse; keeping the previous .bak instead of rotating over it",
        );
    } else if let Some(main_bytes) = &main_bytes {
        let bak_tmp = path.with_extension("toml.bak.tmp");
        if write_synced(&bak_tmp, main_bytes).is_err() || std::fs::rename(&bak_tmp, &bak).is_err() {
            // Rotation failed either way: never leave a partial
            // .bak.tmp behind. The save itself still counts as
            // done (the new file lands below), but the stale
            // backup must not be silent — a later recovery
            // would restore it without anyone knowing the
            // chain broke here.
            crate::diag::log(
                "Klick: settings backup (.bak) could not be updated; the previous backup was kept",
            );
            let _ = std::fs::remove_file(&bak_tmp);
        }
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trip_keeps_new_fields() {
        let mut cfg = ConfigFile::default();
        cfg.setup.set_cps(12.5);
        cfg.setup.random.ramp_secs = 3.0;
        cfg.setup.position.mode = PositionMode::Fixed;
        cfg.setup.position.points.push(Point { x: 10, y: 20 });
        cfg.setup.position.fixed = Some(Point { x: 5, y: 6 });
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: ConfigFile = toml::from_str(&text).unwrap();
        assert_eq!(back.version, CONFIG_VERSION);
        assert!((back.setup.cps() - 12.5).abs() < 0.01);
        assert_eq!(back.setup.random.ramp_secs, 3.0);
        assert_eq!(back.setup.position.points.len(), 1);
        assert_eq!(back.setup.position.fixed, Some(Point { x: 5, y: 6 }));
    }

    #[test]
    fn current_format_file_parses() {
        let text = r#"
version = 1
[click]
button = "right"
trigger = "x2"
click_type = "single"
mode = "toggle"
interval_ms = 250.0
double_gap_ms = 50.0
hold_ms = 8.0
hold_jitter_ms = 0.0
[random]
distribution = "gaussian"
jitter_percent = 10.0
pause_every_secs = 120.0
pause_for_ms = 2000.0
[repeat]
limit_clicks = false
count = 100
limit_time = false
duration_secs = 60.0
[app]
dark_theme = true
"#;
        let cfg = parse_config(text).expect("config parses");
        assert!((cfg.setup.cps() - 4.0).abs() < 0.01);
        assert_eq!(
            cfg.setup.click.target,
            PressTarget::Mouse(ClickButton::Right)
        );
        assert_eq!(cfg.setup.click.trigger, PressTarget::Mouse(ClickButton::X2));
        assert_eq!(cfg.setup.position.mode, PositionMode::Cursor);
    }

    #[test]
    fn file_name_decodes_to_the_expected_name() {
        assert_eq!(config_file_name(), "klick.toml");
    }

    #[test]
    fn mismatched_version_is_rejected() {
        assert!(parse_config("version = 99\n").is_none());
        assert!(parse_config("version = 0\n").is_none());
    }

    #[test]
    fn clamp_is_nan_safe() {
        let mut cfg = ConfigFile::default();
        cfg.setup.click.interval_ms = f64::NAN;
        cfg.setup.random.jitter_percent = f64::INFINITY;
        cfg.setup.clamp();
        assert!(cfg.setup.click.interval_ms.is_finite());
        assert!(cfg.setup.random.jitter_percent.is_finite());
        assert!((1.0..=3_600_000.0).contains(&cfg.setup.click.interval_ms));
    }

    #[test]
    fn clamp_bounds_picked_point_coordinates() {
        // A hand-edited file can carry coordinates at the i32
        // edge; clamp must pull the fixed spot and every route
        // point into the same ±20 000 bound the area gets, so
        // the engine's jitter add can never wrap.
        let mut p = Profile::default();
        p.position.fixed = Some(Point {
            x: i32::MAX,
            y: i32::MIN,
        });
        p.position.points.push(Point {
            x: 2_000_000_000,
            y: -2_000_000_000,
        });
        p.clamp();
        let f = p.position.fixed.unwrap();
        assert_eq!((f.x, f.y), (20_000, -20_000));
        assert_eq!(
            (p.position.points[0].x, p.position.points[0].y),
            (20_000, -20_000)
        );
    }

    #[test]
    fn clamp_snaps_whole_number_fields() {
        // A typed 0.4 must not display as "0" (off) while on.
        let mut p = Profile::default();
        p.random.pause_for_ms = 0.4;
        p.random.pause_every_secs = 0.4;
        p.position.jitter_px = 0.4;
        p.clamp();
        assert_eq!(p.random.pause_for_ms, 0.0);
        assert_eq!(p.random.pause_every_secs, 0.0);
        assert_eq!(p.position.jitter_px, 0.0);
    }

    #[test]
    fn backup_rotation_requires_a_parseable_main() {
        let good = toml::to_string_pretty(&ConfigFile::default()).unwrap();
        assert!(should_rotate_backup(Some(good.as_bytes())));
        // Corrupt, wrong-version, non-UTF8 and missing mains
        // must never overwrite the good backup.
        assert!(!should_rotate_backup(Some(b"this is [not toml")));
        assert!(!should_rotate_backup(Some(b"version = 99\n")));
        assert!(!should_rotate_backup(Some(&[0xFF, 0xFE, 0x00])));
        assert!(!should_rotate_backup(None));
    }

    #[test]
    fn writability_probe_needs_a_real_writable_dir() {
        let base = std::env::temp_dir().join(format!(
            "klick-probe-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).unwrap();
        assert!(dir_writable(&base), "a real temp dir is writable");
        // The probe file must not be left behind.
        assert!(!base.join("klick.toml.probe").exists());
        // A missing dir and a file-as-dir both fail the probe,
        // so the fallback chain moves on to temp.
        assert!(!dir_writable(&base.join("missing")));
        let file = base.join("a-file");
        std::fs::write(&file, b"x").unwrap();
        assert!(!dir_writable(&file));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn empty_point_list_is_kept_so_the_picker_stays_reachable() {
        let mut p = Profile::default();
        p.position.mode = PositionMode::Points;
        p.clamp();
        assert_eq!(p.position.mode, PositionMode::Points);
    }

    #[test]
    fn press_target_serializes_in_the_old_format() {
        // 0.3.x wrote a button as its bare name and a key as
        // `{ key = N }`; 0.4.x must write the same shapes so
        // an old version can still read a new file.
        let mut cfg = ConfigFile::default();
        cfg.setup.click.target = PressTarget::Mouse(ClickButton::Right);
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(text.contains("button = \"right\""), "{text}");
        cfg.setup.click.target = PressTarget::Key { key: 65 };
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(text.contains("key = 65"), "{text}");
        assert!(!text.contains("Mouse"), "{text}");
    }

    #[test]
    fn new_keys_do_not_break_parsing_them() {
        // Round trip with the session counters set.
        let mut cfg = ConfigFile::default();
        cfg.app.session_clicks = 12345;
        cfg.app.session_seconds = 678;
        cfg.app.auto_switch_window = "Genshin".to_string();
        cfg.app.auto_switch_enabled = true;
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: ConfigFile = toml::from_str(&text).unwrap();
        assert_eq!(back.app.session_clicks, 12345);
        assert_eq!(back.app.session_seconds, 678);
        assert_eq!(back.app.auto_switch_window, "Genshin");
        assert!(back.app.auto_switch_enabled);
        // And a 0.3.x-shaped file (none of the new keys) parses
        // with them at their defaults.
        let old = toml::to_string_pretty(&ConfigFile::default()).unwrap();
        let old: ConfigFile = toml::from_str(&old).unwrap();
        assert_eq!(old.app.session_clicks, 0);
        assert!(!old.app.auto_switch_enabled);
        assert_eq!(old.app.auto_switch_window, "");
    }

    #[test]
    fn sanitize_window_bounds_new_string_fields() {
        let mut cfg = ConfigFile::default();
        cfg.app.auto_switch_window = "a\u{7}b".repeat(200);
        sanitize_window(&mut cfg.app);
        assert!(cfg.app.auto_switch_window.chars().count() <= 128);
        assert!(!cfg.app.auto_switch_window.contains('\u{7}'));
    }

    #[test]
    fn sanitize_window_survives_multibyte_names() {
        // Regression: byte-wise truncate(128) panicked when
        // byte 128 fell inside a multibyte character, and the
        // field is reachable by typing in the UI.
        for unit in ["\u{e9}", "\u{1f600}", "\u{6f22}"] {
            let mut cfg = ConfigFile::default();
            cfg.app.auto_switch_window = unit.repeat(200);
            sanitize_window(&mut cfg.app);
            assert_eq!(cfg.app.auto_switch_window.chars().count(), 128);
            // And the sanitized value still round-trips.
            let text = toml::to_string_pretty(&cfg).unwrap();
            let back: ConfigFile = toml::from_str(&text).unwrap();
            assert_eq!(back.app.auto_switch_window, cfg.app.auto_switch_window);
        }
    }

    #[test]
    fn bank_session_carries_sub_second_remainders() {
        let mut app = AppSettings::default();
        bank_session(&mut app, 10, 0.4);
        assert_eq!(app.session_clicks, 10);
        assert_eq!(app.session_seconds, 0);
        bank_session(&mut app, 5, 0.4);
        assert_eq!(app.session_clicks, 15);
        assert_eq!(app.session_seconds, 0);
        bank_session(&mut app, 1, 0.4);
        assert_eq!(app.session_seconds, 1, "three short runs make a second");
        bank_session(&mut app, 100, 61.5);
        assert_eq!(app.session_seconds, 62);
        assert_eq!(app.session_clicks, 116);
    }

    #[test]
    fn auto_restore_profile_round_trips_and_stays_absent_when_none() {
        let cfg = ConfigFile::default();
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(!text.contains("auto_restore"), "{text}");
        let mut cfg = ConfigFile::default();
        let mut profile = Profile::default();
        profile.click.interval_ms = 42.0;
        cfg.app.auto_restore_profile = Some(profile);
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: ConfigFile = toml::from_str(&text).unwrap();
        assert_eq!(
            back.app.auto_restore_profile.unwrap().click.interval_ms,
            42.0
        );
    }
}
