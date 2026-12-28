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
//
// Saved values are snake_case; on load any case (and stray
// spaces) is accepted, so a hand edit that differs only in
// case ("Right", "LOGNORMAL", " left ") cannot fail the
// whole parse and drop every setting back to defaults.
// Saving still writes snake_case.

/// Invisible format/tag chars, bidi marks, blank fillers:
/// render as nothing. Used to clean the auto-switch window
/// name, where one left in renders the status line reordered
/// or blank and can never match its profile. ZWNJ/ZWJ and
/// variation selectors are NOT here — real names need them.
pub(crate) fn is_invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{00ad}' | '\u{034f}' | '\u{061c}' | '\u{115f}' | '\u{1160}'
            | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{2028}' | '\u{2029}' | '\u{2800}' | '\u{3164}' | '\u{ffa0}'
            | '\u{200b}' | '\u{200e}' | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}'
            | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

/// Deserialize a string enum case-insensitively, ignoring
/// whitespace/hyphen/underscore separators (patterns below
/// are written separator-free), so "Right", "LOGNORMAL",
/// "log normal" and "ping-pong" all load instead of failing
/// the whole parse and dropping every setting to defaults.
/// Saving still writes snake_case.
macro_rules! de_enum {
    ($name:ident, $variants:expr, $( $pat:pat => $val:expr ),+ $(,)?) => {
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                let norm: String = s
                    .chars()
                    .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '_'))
                    .collect::<String>()
                    .to_ascii_lowercase();
                match norm.as_str() {
                    $( $pat => Ok($val), )+
                    other => Err(serde::de::Error::unknown_variant(other, $variants)),
                }
            }
        }
    };
}

/// Deserialize an unsigned count leniently: a hand edit can
/// write it negative, as a whole float, or quoted
/// (`count = -5`, `100.0`, `"100"`), and a strict u32/u64
/// field failed the whole parse before `Profile::clamp` —
/// which bounds every numeric field — ever saw it.
/// Negatives floor at 0 here; clamp does the rest. A
/// fractional value (`100.9`) still fails visibly instead
/// of silently truncating to a different count.
/// App-written values are plain integers, unchanged.
macro_rules! de_count {
    ($name:ident, $t:ty) => {
        pub(crate) fn $name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<$t, D::Error> {
            #[derive(Deserialize)]
            #[serde(untagged)]
            enum Repr {
                Unsigned(u64),
                Signed(i64),
                Float(f64),
                Text(String),
            }
            // Saturate, never truncate: a past-u32 value cast
            // straight to u32 wraps before clamp sees it.
            let from_i64 = |v: i64| (v.max(0) as u64).min(<$t>::MAX as u64) as $t;
            let from_f64 = |v: f64| -> Option<$t> {
                if !v.is_finite() {
                    Some(0)
                } else if v.fract() == 0.0 {
                    Some(if v > 0.0 { v as $t } else { 0 })
                } else {
                    None
                }
            };
            match Repr::deserialize(d)? {
                Repr::Unsigned(v) => Ok(v.min(<$t>::MAX as u64) as $t),
                Repr::Signed(v) => Ok(from_i64(v)),
                Repr::Float(v) => from_f64(v)
                    .ok_or_else(|| serde::de::Error::custom(format!("unknown numeric value: {v}"))),
                Repr::Text(s) => {
                    let t = s.trim();
                    if let Ok(v) = t.parse::<u64>() {
                        Ok(v.min(<$t>::MAX as u64) as $t)
                    } else if let Ok(v) = t.parse::<i64>() {
                        Ok(from_i64(v))
                    } else if let Some(v) = t.parse::<f64>().ok().and_then(from_f64) {
                        Ok(v)
                    } else {
                        Err(serde::de::Error::custom(format!(
                            "unknown numeric value: {s}"
                        )))
                    }
                }
            }
        }
    };
}
de_count!(de_u32_count, u32);
de_count!(de_u64_count, u64);

/// Deserialize a screen coordinate leniently, for the same
/// reason as the counts above: a whole float
/// (`area_x = 100.0`), quoted (`area_x = "100"`), or
/// past-i32 hand edit failed the whole parse before
/// `Profile::clamp` — which bounds coordinates to
/// ±20 000 — ever saw it. Values saturate at the i32 edge
/// here; clamp does the rest. A fractional value still
/// fails visibly instead of silently truncating.
/// App-written values are plain integers.
fn de_i32_coord<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i32, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Repr {
        Unsigned(u64),
        Signed(i64),
        Float(f64),
        Text(String),
    }
    let from_f64 = |v: f64| -> Option<i32> {
        if !v.is_finite() {
            Some(0)
        } else if v.fract() == 0.0 {
            Some(v as i32)
        } else {
            None
        }
    };
    match Repr::deserialize(d)? {
        Repr::Unsigned(v) => Ok(v.min(i32::MAX as u64) as i32),
        Repr::Signed(v) => Ok(v.clamp(i32::MIN as i64, i32::MAX as i64) as i32),
        Repr::Float(v) => from_f64(v)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown numeric value: {v}"))),
        Repr::Text(s) => {
            let t = s.trim();
            if let Ok(v) = t.parse::<i64>() {
                Ok(v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
            } else if let Some(v) = t.parse::<f64>().ok().and_then(from_f64) {
                Ok(v)
            } else {
                Err(serde::de::Error::custom(format!(
                    "unknown numeric value: {s}"
                )))
            }
        }
    }
}

/// Deserialize a boolean leniently, for the same reason as
/// the counts above: a hand edit writing `dark_theme =
/// "false"` or `play_sounds = 1` failed the whole parse
/// and dropped every setting to defaults. Quoted
/// true/false/yes/no/on/off (any case, stray spaces) and
/// 1/0, bare or quoted, parse; anything else still fails
/// visibly instead of guessing. App-written values are
/// plain booleans, unchanged.
fn de_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Repr {
        Bool(bool),
        Int(i64),
        Text(String),
    }
    match Repr::deserialize(d)? {
        Repr::Bool(v) => Ok(v),
        Repr::Int(0) => Ok(false),
        Repr::Int(1) => Ok(true),
        Repr::Text(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Ok(true),
            "false" | "no" | "off" | "0" => Ok(false),
            _ => Err(serde::de::Error::custom(format!(
                "unknown boolean value: {s}"
            ))),
        },
        Repr::Int(v) => Err(serde::de::Error::custom(format!(
            "unknown boolean value: {v}"
        ))),
    }
}

/// Deserialize a float leniently, for the same reason as
/// the booleans above: a hand edit quoting one
/// (`interval_ms = "250"`) failed the whole parse and
/// dropped every setting to defaults. A quoted plain
/// number (stray spaces allowed) parses; anything else
/// still fails visibly instead of guessing. Non-finite
/// values reach the existing clamp / window sanitize,
/// which already bound them. App-written values are plain
/// numbers, unchanged.
macro_rules! de_float {
    ($name:ident, $t:ty) => {
        fn $name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<$t, D::Error> {
            #[derive(Deserialize)]
            #[serde(untagged)]
            enum Repr {
                Num($t),
                Text(String),
            }
            match Repr::deserialize(d)? {
                Repr::Num(v) => Ok(v),
                Repr::Text(s) => s
                    .trim()
                    .parse::<$t>()
                    .map_err(|_| serde::de::Error::custom(format!("unknown numeric value: {s}"))),
            }
        }
    };
}
de_float!(de_f64, f64);
de_float!(de_f32, f32);

/// Deserialize a string leniently, for the same reason as
/// the fields above: an unquoted hand edit
/// (`auto_switch_window = 123`) failed the whole parse and
/// dropped every setting to defaults. Numbers/booleans/
/// dates read as their written form; app-written values
/// are plain strings, unchanged.
fn de_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    // toml::Value, not an untagged enum: a date-shaped name
    // (`2026-12-24`) is TOML's datetime type, which no
    // String/number/bool variant matches. Arrays/tables
    // still fail visibly — they are not a name in any form.
    match toml::Value::deserialize(d)? {
        toml::Value::String(s) => Ok(s),
        toml::Value::Integer(v) => Ok(v.to_string()),
        toml::Value::Float(v) => Ok(v.to_string()),
        toml::Value::Boolean(v) => Ok(v.to_string()),
        toml::Value::Datetime(v) => Ok(v.to_string()),
        other => Err(serde::de::Error::invalid_type(
            match other {
                toml::Value::Array(_) => serde::de::Unexpected::Seq,
                _ => serde::de::Unexpected::Map,
            },
            &"a window name",
        )),
    }
}

/// Serialize only: nothing deserializes a bare button —
/// `PressTarget` parses button names itself, beside the key
/// names it also accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickType {
    Single,
    Double,
}

de_enum!(ClickType, &["single", "double"], "single" => ClickType::Single, "double" => ClickType::Double);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickMode {
    Toggle,
    Hold,
}

de_enum!(ClickMode, &["toggle", "hold"], "toggle" => ClickMode::Toggle, "hold" => ClickMode::Hold);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JitterDist {
    Off,
    Uniform,
    Gaussian,
    LogNormal,
}

// Display labels too ("None"/"Even"/"Bell curve"/"Long
// tail" are what the Variation picker shows): a hand edit
// reaching for the shown name failed the whole parse.
de_enum!(JitterDist, &["off", "uniform", "gaussian", "log_normal"], "off" | "none" => JitterDist::Off, "uniform" | "even" => JitterDist::Uniform, "gaussian" | "bellcurve" => JitterDist::Gaussian, "lognormal" | "longtail" => JitterDist::LogNormal);

/// Where the click lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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

// "Spot"/"Route" are the labels the position picker shows.
de_enum!(PositionMode, &["cursor", "fixed", "area", "points"], "cursor" => PositionMode::Cursor, "fixed" | "spot" => PositionMode::Fixed, "area" => PositionMode::Area, "points" | "route" => PositionMode::Points);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PointOrder {
    Cycle,
    PingPong,
    Random,
}

// "Loop"/"Back and forth" are the labels the order picker shows.
de_enum!(PointOrder, &["cycle", "ping_pong", "random"], "cycle" | "loop" => PointOrder::Cycle, "pingpong" | "backandforth" => PointOrder::PingPong, "random" => PointOrder::Random);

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
            Key {
                // Lenient like the other counts: a float or
                // negative hand edit reaches the clamp, which
                // resets an out-of-range key to the default,
                // instead of failing the whole parse.
                #[serde(deserialize_with = "de_u32_count")]
                key: u32,
            },
            Name(String),
        }
        match Repr::deserialize(d)? {
            Repr::Key { key } => Ok(PressTarget::Key { key }),
            Repr::Name(name) => {
                // Accept the spellings the app itself shows
                // ("Mouse 5", "F9", "Space") beside the storage
                // forms ("x2"): a hand edit reaching for the
                // display name failed the whole parse and
                // dropped every setting to defaults. Whitespace
                // is dropped like the hotkey parser drops it,
                // so "Mouse 5" and "Page Up" read as written.
                // A chord ("Ctrl+F9") still fails: a press
                // target carries no modifiers, and silently
                // dropping one would press a different key.
                let norm: String = name
                    .chars()
                    .filter(|c| !c.is_whitespace() && !matches!(c, '(' | ')'))
                    .collect::<String>()
                    .to_ascii_lowercase();
                let button = match norm.as_str() {
                    "left" | "mouse1" | "leftclick" | "mouse1left" => Some(ClickButton::Left),
                    "right" | "mouse2" | "rightclick" | "mouse2right" => Some(ClickButton::Right),
                    "middle" | "mouse3" | "middleclick" | "mouse3middle" => {
                        Some(ClickButton::Middle)
                    }
                    "x1" | "mouse4" => Some(ClickButton::X1),
                    "x2" | "mouse5" => Some(ClickButton::X2),
                    _ => None,
                };
                let target = match button {
                    Some(button) => Some(PressTarget::Mouse(button)),
                    None => crate::hotkey::name_to_vk(&norm).map(|key| PressTarget::Key { key }),
                };
                match target {
                    Some(target) => Ok(target),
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
pub struct Point {
    #[serde(deserialize_with = "de_i32_coord")]
    pub x: i32,
    #[serde(deserialize_with = "de_i32_coord")]
    pub y: i32,
}

/// A point is a table (`{ x = 1, y = 2 }`, what the app
/// writes) or an exact `[x, y]` pair. Plain serde struct
/// parsing also accepted a one-element `[100]` — and, via
/// the struct-level default, a table missing a coordinate
/// (`{ x = 100 }`) — silently defaulting y to 0 and parking
/// the spot on the top edge; any other shape now fails
/// visibly instead of guessing. Pair coordinates get the
/// same lenient parse as table ones.
fn point_from_value<E: serde::de::Error>(value: toml::Value) -> Result<Point, E> {
    #[derive(Deserialize)]
    struct Coord(#[serde(deserialize_with = "de_i32_coord")] i32);
    match value {
        toml::Value::Table(_) => value.try_into().map_err(E::custom),
        toml::Value::Array(pair) if pair.len() == 2 => {
            let mut pair = pair.into_iter();
            let x = pair
                .next()
                .expect("pair has two elements")
                .try_into::<Coord>()
                .map_err(E::custom)?
                .0;
            let y = pair
                .next()
                .expect("pair has two elements")
                .try_into::<Coord>()
                .map_err(E::custom)?
                .0;
            Ok(Point { x, y })
        }
        _ => Err(E::custom("point must be { x, y } or [x, y]")),
    }
}

fn de_points<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Point>, D::Error> {
    // A lone point — one table (`points = { x = 7, y = 8 }`)
    // or one flat pair (`points = [7, 8]`) instead of a list
    // of them — is the same hand edit `fixed` already
    // accepts; it failed the whole parse and dropped every
    // setting to defaults. A flat list that is not one exact
    // pair still fails visibly via `point_from_value`.
    let is_coord = |v: &toml::Value| {
        matches!(
            v,
            toml::Value::Integer(_) | toml::Value::Float(_) | toml::Value::String(_)
        )
    };
    match toml::Value::deserialize(d)? {
        value @ toml::Value::Table(_) => Ok(vec![point_from_value(value)?]),
        toml::Value::Array(items) if items.iter().any(is_coord) => {
            Ok(vec![point_from_value(toml::Value::Array(items))?])
        }
        toml::Value::Array(items) => items.into_iter().map(point_from_value).collect(),
        _ => Err(serde::de::Error::custom(
            "points must be a list of { x, y } or [x, y]",
        )),
    }
}

fn de_fixed<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Point>, D::Error> {
    Option::<toml::Value>::deserialize(d)?
        .map(point_from_value)
        .transpose()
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
    #[serde(deserialize_with = "de_f64")]
    pub interval_ms: f64,
    /// Gap between the two halves of a double click.
    #[serde(deserialize_with = "de_f64")]
    pub double_gap_ms: f64,
    /// Press (down -> up) duration.
    #[serde(deserialize_with = "de_f64")]
    pub hold_ms: f64,
    /// Random variation applied to hold_ms.
    #[serde(deserialize_with = "de_f64")]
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
    #[serde(deserialize_with = "de_f64")]
    pub jitter_percent: f64,
    /// Random pause every N seconds of clicking (0 = off).
    #[serde(deserialize_with = "de_f64")]
    pub pause_every_secs: f64,
    /// Base pause length, milliseconds.
    #[serde(deserialize_with = "de_f64")]
    pub pause_for_ms: f64,
    /// Ease-in: seconds spent ramping from `ramp_start_pct` to full speed.
    #[serde(deserialize_with = "de_f64")]
    pub ramp_secs: f64,
    /// Speed at the very start of a run, percent of target.
    #[serde(deserialize_with = "de_f64")]
    pub ramp_start_pct: f64,
    /// Burst: clicks per burst before a short rest (0 = off).
    #[serde(deserialize_with = "de_u32_count")]
    pub burst_clicks: u32,
    /// Rest between bursts, milliseconds.
    #[serde(deserialize_with = "de_f64")]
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
    #[serde(deserialize_with = "de_bool")]
    pub limit_clicks: bool,
    #[serde(deserialize_with = "de_u64_count")]
    pub count: u64,
    #[serde(deserialize_with = "de_bool")]
    pub limit_time: bool,
    #[serde(deserialize_with = "de_f64")]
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
    #[serde(default, deserialize_with = "de_points")]
    pub points: Vec<Point>,
    /// The Fixed-mode spot. Kept apart from the route so picking a
    /// fixed spot can never overwrite route point 1.
    #[serde(default, deserialize_with = "de_fixed")]
    pub fixed: Option<Point>,
    pub order: PointOrder,
    /// Random offset radius around a chosen point, pixels.
    #[serde(deserialize_with = "de_f64")]
    pub jitter_px: f64,
    /// Area mode rectangle, screen pixels.
    #[serde(deserialize_with = "de_i32_coord")]
    pub area_x: i32,
    #[serde(deserialize_with = "de_i32_coord")]
    pub area_y: i32,
    #[serde(deserialize_with = "de_i32_coord")]
    pub area_w: i32,
    #[serde(deserialize_with = "de_i32_coord")]
    pub area_h: i32,
    /// Put the cursor back where it was after each click.
    #[serde(deserialize_with = "de_bool")]
    pub return_cursor: bool,
    /// Spot / Area / Route: stop the run when the user moves the mouse.
    #[serde(deserialize_with = "de_bool")]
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
        // `f64::clamp` passes NaN through, so a non-finite
        // entry would poison the interval until the next
        // clamp(); keep the previous rate instead.
        if !cps.is_finite() {
            return;
        }
        // Floor is the slowest allowed interval (one hour),
        // not 0.05 CPS: interval mode can set 3 600 000 ms,
        // and a per-second edit must not snap that 180x faster.
        let cps = cps.clamp(1000.0 / 3_600_000.0, 1000.0);
        self.click.interval_ms = (1000.0 / cps).clamp(1.0, 3_600_000.0);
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

        // Modifier VKs reset too: capture filters them out,
        // so the app never injects a modifier and the
        // emergency-chord check can trust the OS modifier
        // table — a hand-edited `{ key = 160 }` (LShift)
        // would break that by injecting Shift every click.
        // Mouse-button VKs likewise: capture stores those as
        // the Mouse variant, so Key{1} only comes from a hand
        // edit and would inject a mouse VK as a keyboard
        // event whose trigger code never matches the hooks.
        let bad_key = |key: u32| {
            key == 0
                || key > 0xFF
                || matches!(
                    key,
                    0x01 | 0x02 | 0x04 | 0x05 | 0x06 | 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0
                        ..=0xA5
                )
        };
        // F12 as the TARGET resets too: capture refuses it
        // (the engine injecting F12 while Ctrl+Shift is held
        // self-triggers the emergency stop), so only a
        // hand-edited file can carry it. F12 as the trigger
        // stays: the plain key and the chord are distinct.
        if let PressTarget::Key { key } = self.click.target {
            if bad_key(key) || key == 0x7B {
                self.click.target = d.target;
            }
        }
        if let PressTarget::Key { key } = self.click.trigger {
            if bad_key(key) {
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
    #[serde(deserialize_with = "de_bool")]
    pub minimize_to_tray_on_close: bool,
    /// All-time totals (clicks, whole seconds) banked at the
    /// end of every run and kept in the config file across
    /// restarts. Written by Klick, never read by 0.3.x (extra
    /// keys are ignored there), and defaults to zero so an old
    /// file reads as 0.
    #[serde(deserialize_with = "de_u64_count")]
    pub session_clicks: u64,
    #[serde(deserialize_with = "de_u64_count")]
    pub session_seconds: u64,
    /// Sub-second remainder (0..1000 ms) carried between runs
    /// so short runs are not undercounted by flooring each
    /// run's seconds on its own.
    #[serde(deserialize_with = "de_u32_count")]
    pub session_fraction_ms: u32,
    /// Named profile auto-switch: when the foreground window's
    /// title contains this name, the profile saved under the
    /// same name is loaded; when it goes away, the profile in
    /// effect before the switch is restored. Empty (default)
    /// disables the feature entirely, so nothing happens for
    /// an untouched install.
    #[serde(deserialize_with = "de_string")]
    pub auto_switch_window: String,
    /// Whether auto-switching is armed. Kept separate from the
    /// name so a name can be prepared before arming, and so a
    /// disabled watcher stays disabled even if a name remains.
    #[serde(deserialize_with = "de_bool")]
    pub auto_switch_enabled: bool,
    /// The setup in effect before an auto-switch loaded the
    /// named profile, persisted while the named profile is
    /// active. The watcher restores it on the falling edge;
    /// if Klick exits or crashes while the named profile is
    /// active, the next launch restores it instead of making
    /// the named setup permanent. Absent in normal use.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_auto_restore_profile"
    )]
    pub auto_restore_profile: Option<Profile>,
    #[serde(deserialize_with = "de_bool")]
    pub minimize_button_to_tray: bool,
    #[serde(deserialize_with = "de_bool")]
    pub start_minimized: bool,
    #[serde(deserialize_with = "de_bool")]
    pub play_sounds: bool,
    #[serde(deserialize_with = "de_bool")]
    pub safety_corner_stop: bool,
    #[serde(deserialize_with = "de_bool")]
    pub always_on_top: bool,
    #[serde(deserialize_with = "de_bool")]
    pub dark_theme: bool,
    /// Speed is edited as an interval (ms) instead of clicks per second.
    #[serde(deserialize_with = "de_bool")]
    pub speed_as_interval: bool,
    /// Check GitHub for a newer Klick on start. Check-only:
    /// nothing ever installs without the user's click in the
    /// update dialog. On by default; an old settings file
    /// without the key reads as on.
    #[serde(deserialize_with = "de_bool")]
    pub check_for_updates: bool,
    /// The update version dismissed with Later: that version
    /// stops banner-asking (Settings still shows it); a newer
    /// one asks again. Empty when nothing was dismissed.
    #[serde(deserialize_with = "de_string")]
    pub update_dismissed: String,
    /// Compatibility fields only: the frame is fixed (960x660,
    /// work-area-clamped on small displays) and saved sizes are
    /// ignored on load. The UI keeps these truthful with the
    /// current fixed size when saving.
    #[serde(deserialize_with = "de_f32")]
    pub window_w: f32,
    #[serde(deserialize_with = "de_f32")]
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
            check_for_updates: true,
            update_dismissed: String::new(),
            window_w: 0.0,
            window_h: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigFile {
    #[serde(default = "default_version", deserialize_with = "de_u32_count")]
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
/// break a save the running copy has in flight. The probe
/// name carries this process's id for the same reason: a
/// fixed probe name truncated and deleted any pre-existing
/// file sitting at that path, and two instances probing at
/// once shared (and deleted) each other's probe.
fn dir_writable(dir: &std::path::Path) -> bool {
    let probe = dir
        .join(config_file_name())
        .with_extension(format!("toml.probe.{}", std::process::id()));
    if create_fresh(&probe).is_ok() {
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
    // Capped at i64::MAX like the load/save sanitize: TOML
    // integers are i64, so a total past that (a hand-edited
    // quoted/float value loads as u64) made every later save
    // fail to serialize, forever.
    app.session_clicks = app
        .session_clicks
        .saturating_add(clicks)
        .min(i64::MAX as u64);
    // A huge finite value saturates the u64 ms cast, and
    // dividing that by 1000 would bank far less than the
    // cap — saturate the total directly instead.
    if seconds.is_finite()
        && seconds >= (i64::MAX as u64).saturating_sub(app.session_seconds) as f64
    {
        app.session_seconds = i64::MAX as u64;
        app.session_fraction_ms = 0;
        return;
    }
    // Split whole seconds from the fraction: converting a
    // huge run straight to ms saturates the u64 cast.
    let (whole, frac_ms) = if seconds.is_finite() && seconds > 0.0 {
        let whole = seconds.floor();
        (whole as u64, ((seconds - whole) * 1000.0).round() as u64)
    } else {
        (0, 0)
    };
    let total_frac_ms = u64::from(app.session_fraction_ms.min(999)).saturating_add(frac_ms);
    app.session_seconds = app
        .session_seconds
        .saturating_add(whole)
        .saturating_add(total_frac_ms / 1000)
        .min(i64::MAX as u64);
    app.session_fraction_ms = (total_frac_ms % 1000) as u32;
}

/// Bound a string to `max` characters (never bytes: cutting a
/// `String` at a byte offset inside a multibyte character
/// panics, and these fields are typed by the user).
pub fn truncate_chars(text: &mut String, max: usize) {
    if text.chars().count() > max {
        *text = text.chars().take(max).collect();
    }
}

/// Clean an auto-switch window name the same way wherever it
/// enters: typed/pasted in the UI field, hand-edited in the
/// file, or written back on save. One function, so the live
/// name can never differ from the saved/loaded one — before,
/// the UI field only truncated, so a pasted invisible char
/// matched the window title (matching strips them) yet the
/// profile lookup mapped it to '_' and found nothing until
/// a restart re-sanitized the name. Control characters out;
/// bidi overrides/isolates, invisible format/tag chars,
/// line/paragraph separators and blank filler letters are
/// not controls, so they need naming too: left in, the
/// status line renders reordered or blank. Space-like
/// whitespace (tab, NBSP, ideographic space) becomes a
/// plain space, the form title matching collapses to and
/// profile names keep. ZWNJ/ZWJ and variation selectors
/// stay — real titles (Persian, emoji) need them. Bounded
/// to 128 characters, never bytes (a multibyte name cut
/// mid-character would panic the whole app).
pub fn sanitize_auto_switch_name(name: &mut String) {
    *name = name
        .chars()
        .filter_map(|c| {
            if c.is_whitespace() && !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                Some(' ')
            } else if c.is_control() || is_invisible_format(c) {
                None
            } else {
                Some(c)
            }
        })
        .collect();
    truncate_chars(name, 128);
}

fn sanitize_window(app: &mut AppSettings) {
    for v in [&mut app.window_w, &mut app.window_h] {
        if !v.is_finite() {
            *v = 0.0;
        }
    }
    sanitize_auto_switch_name(&mut app.auto_switch_window);
    // Same bound as the auto-switch name: the dismissed
    // version is a short string Klick writes itself, but a
    // hand-edited megabyte of it saved fine and then
    // exceeded the loader's own 1 MiB cap, so the file this
    // build wrote could never be read back. Controls and
    // invisible format chars go too — no real version
    // carries them, and the comparison is exact.
    // Filter before trimming, and trim again after the cut:
    // trimming first left " x" behind when an invisible char
    // sat before the space ("<ZWSP> x"), so the value this
    // build saved read back different next launch. The
    // sanitize must be a fixed point: save -> load -> save
    // changes nothing.
    app.update_dismissed = app
        .update_dismissed
        .chars()
        .filter(|c| !c.is_control() && !is_invisible_format(*c))
        .collect::<String>()
        .trim()
        .to_string();
    truncate_chars(&mut app.update_dismissed, 128);
    let trimmed_len = app.update_dismissed.trim_end().len();
    app.update_dismissed.truncate(trimmed_len);
    // TOML integers are i64: a quoted/float hand edit past
    // i64::MAX loads as u64, then every save fails to
    // serialize. Clamp on load and save (both pass here).
    app.session_clicks = app.session_clicks.min(i64::MAX as u64);
    app.session_seconds = app.session_seconds.min(i64::MAX as u64);
    app.session_fraction_ms = app.session_fraction_ms.min(999);
    if let Some(profile) = &mut app.auto_restore_profile {
        profile.clamp();
    }
}

/// Recognized keys per section. Every field defaults when
/// absent, so an empty, comments-only, or valid-prefix-
/// truncated file (a power cut mid-write by another tool, a
/// copy that stopped early) parsed as a full set of defaults
/// with version 1: the .bak was never consulted, and the
/// next save rotated the empty main over the good backup.
/// A file with no recognized setting key at all is corrupt,
/// not a choice of defaults — `version` alone does not
/// count, it is exactly what a truncated prefix keeps.
/// Keep these lists in step with the structs above.
const CLICK_KEYS: &[&str] = &[
    "button",
    "trigger",
    "click_type",
    "mode",
    "interval_ms",
    "double_gap_ms",
    "hold_ms",
    "hold_jitter_ms",
];
const RANDOM_KEYS: &[&str] = &[
    "distribution",
    "jitter_percent",
    "pause_every_secs",
    "pause_for_ms",
    "ramp_secs",
    "ramp_start_pct",
    "burst_clicks",
    "burst_pause_ms",
];
const REPEAT_KEYS: &[&str] = &["limit_clicks", "count", "limit_time", "duration_secs"];
const POSITION_KEYS: &[&str] = &[
    "mode",
    "points",
    "fixed",
    "order",
    "jitter_px",
    "area_x",
    "area_y",
    "area_w",
    "area_h",
    "return_cursor",
    "stop_on_move",
];
const APP_KEYS: &[&str] = &[
    "minimize_to_tray_on_close",
    "session_clicks",
    "session_seconds",
    "session_fraction_ms",
    "auto_switch_window",
    "auto_switch_enabled",
    // auto_restore_profile is deliberately absent: alone it
    // proves nothing about the rest of the file surviving,
    // and an empty snapshot is ignored on load.
    "minimize_button_to_tray",
    "start_minimized",
    "play_sounds",
    "safety_corner_stop",
    "always_on_top",
    "dark_theme",
    "speed_as_interval",
    "check_for_updates",
    "update_dismissed",
    "window_w",
    "window_h",
];

fn section_has_recognized_key(table: &toml::Table, section: &str, keys: &[&str]) -> bool {
    table
        .get(section)
        .and_then(toml::Value::as_table)
        .is_some_and(|t| keys.iter().any(|k| t.contains_key(*k)))
}

/// Does this table carry at least one recognized setup key
/// (the four profile sections)? Shared by the config gate,
/// the profile gate, and the auto-restore snapshot check.
fn table_has_recognized_setup(table: &toml::Table) -> bool {
    section_has_recognized_key(table, "click", CLICK_KEYS)
        || section_has_recognized_key(table, "random", RANDOM_KEYS)
        || section_has_recognized_key(table, "repeat", REPEAT_KEYS)
        || section_has_recognized_key(table, "position", POSITION_KEYS)
}

pub(crate) fn text_has_recognized_setup(text: &str) -> bool {
    text.parse::<toml::Table>()
        .is_ok_and(|t| table_has_recognized_setup(&t))
}

fn text_has_recognized_config(text: &str) -> bool {
    text.parse::<toml::Table>().is_ok_and(|t| {
        table_has_recognized_setup(&t) || section_has_recognized_key(&t, "app", APP_KEYS)
    })
}

/// The auto-restore snapshot must carry a real setup: an
/// empty table (`auto_restore_profile = {}`) was accepted
/// as a snapshot of pure defaults, so the falling edge (or
/// the next launch) "restored" defaults over the user's
/// setup. An empty/unknown-only snapshot is no snapshot;
/// the rest of the config still loads.
fn de_auto_restore_profile<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Profile>, D::Error> {
    match Option::<toml::Value>::deserialize(d)? {
        None => Ok(None),
        Some(toml::Value::Table(table)) if !table_has_recognized_setup(&table) => Ok(None),
        Some(value) => value.try_into().map(Some).map_err(serde::de::Error::custom),
    }
}

fn parse_config(text: &str) -> Option<ConfigFile> {
    match toml::from_str::<ConfigFile>(text) {
        Ok(mut cfg) => {
            if !text_has_recognized_config(text) {
                crate::diag::log(
                    "Klick: config file carries no recognized settings (empty or truncated); treating it as corrupt",
                );
                return None;
            }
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

/// Largest config/profile file ever read. A real file is a
/// few KB (64 points at most); 1 MiB leaves generous room for
/// hand-written comments while a copied-in huge or corrupt
/// file can never be slurped whole into memory at startup,
/// on profile load, or on every save's backup check.
pub(crate) const MAX_CONFIG_BYTES: u64 = 1_048_576;

/// Read at most `max` bytes from `path`; `None` when the file
/// is missing, unreadable, or larger than `max`. Reads one
/// byte past the cap instead of trusting metadata, so a file
/// growing between a size check and the read is still caught.
pub(crate) fn read_capped(path: &std::path::Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(max.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > max {
        return None;
    }
    Some(bytes)
}

pub(crate) fn read_text_capped(path: &std::path::Path, max: u64) -> Option<String> {
    decode_text(&read_capped(path, max)?)
}

/// Decode config/profile bytes to text. Shared by the load
/// path and the backup-rotation check, so a main file the
/// loader accepts can never read as corrupt at save time.
fn decode_text(bytes: &[u8]) -> Option<String> {
    // A hand edit saved as UTF-16 (Notepad's "Unicode", with
    // its BOM) is still this app's config: strict UTF-8
    // rejected the whole file and dropped every setting to
    // defaults, then the next save overwrote it. Decode by
    // the BOM; a truncated or unpaired-surrogate file still
    // fails whole, never half-parses.
    let utf16 = match bytes.get(..2) {
        Some([0xFF, 0xFE]) => Some(true),
        Some([0xFE, 0xFF]) => Some(false),
        _ => None,
    };
    if let Some(le) = utf16 {
        let body = &bytes[2..];
        if !body.len().is_multiple_of(2) {
            return None;
        }
        let units: Vec<u16> = body
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                if le {
                    u16::from_le_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            })
            .collect();
        return String::from_utf16(&units).ok();
    }
    // Same for a UTF-8 BOM (Notepad/PowerShell): valid
    // UTF-8, but the leading U+FEFF fails the TOML parse.
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8(bytes.to_vec()).ok()
}

pub fn load_config() -> ConfigFile {
    let path = config_path();
    if let Some(text) = read_text_capped(&path, MAX_CONFIG_BYTES) {
        if let Some(cfg) = parse_config(&text) {
            return cfg;
        }
    }
    // The main file is missing or unreadable: the .bak copy is
    // the next best thing before falling back to defaults.
    if let Some(text) = read_text_capped(&path.with_extension("toml.bak"), MAX_CONFIG_BYTES) {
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
    // Same decode as the loader: a UTF-16 main it accepted
    // is a good main, and strict UTF-8 here left the .bak a
    // generation stale while logging it as unparseable.
    let Some(text) = decode_text(bytes) else {
        return false;
    };
    // Same recognized-keys gate as the loader: an empty or
    // truncated main parses as defaults, and rotating it
    // over the good .bak destroys the recovery copy.
    text_has_recognized_config(&text)
        && toml::from_str::<ConfigFile>(&text).is_ok_and(|cfg| cfg.version == CONFIG_VERSION)
}

/// Write `bytes` to `path` and flush them to disk before
/// returning, so a rename that follows can never publish a
/// name whose contents a power cut then rolls back to empty
/// or stale.
/// Create `path` as a brand-new file, never truncating
/// whatever already sits there. The per-process temp/probe
/// names are predictable, so a pre-existing file — or a
/// symlink to an unrelated file — at that path was truncated
/// by `File::create` before the rename/delete removed the
/// name. `create_new` refuses an existing path; one unlink
/// (which removes a link itself, never its target) plus a
/// retry clears a stale temp from a crashed run, and a path
/// re-planted between the two fails the save loudly instead
/// of destroying its target.
fn create_fresh(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let open = || {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
    };
    match open() {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            std::fs::remove_file(path)?;
            open()
        }
        other => other,
    }
}

fn write_synced(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = create_fresh(path)?;
    let result = f.write_all(bytes).and_then(|()| f.sync_all());
    // Close before unlinking (Windows refuses to delete an
    // open file), and never leave a partial temp behind on
    // a write/sync failure: it sits beside the real file
    // looking like a save that almost happened. The file is
    // ours — `create_fresh` made it new.
    drop(f);
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

/// `write_synced` for other modules (profile saving reuses the
/// same flush-then-rename discipline as the config save).
pub fn write_synced_pub(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    write_synced(path, bytes)
}

/// Temp path for an atomic save beside `path`, carrying this
/// process's id like the writability probe: a fixed temp name
/// truncates and renames away any pre-existing file sitting
/// there, and two instances saving at once (the single-instance
/// guard can fail and run unguarded) would share, truncate and
/// move each other's temp mid-save.
pub fn save_tmp_path(path: &std::path::Path, kind: &str) -> std::path::PathBuf {
    path.with_extension(format!("{kind}.{}", std::process::id()))
}

/// The config as it will be written: a sanitized clone, so
/// whatever a caller hands in, the file never carries an
/// unclamped profile, a non-finite window size, or a foreign
/// version the next launch's gate would reject.
fn prepare_for_save(cfg: &ConfigFile) -> ConfigFile {
    let mut cfg = cfg.clone();
    cfg.version = CONFIG_VERSION;
    cfg.setup.clamp();
    sanitize_window(&mut cfg.app);
    cfg
}

pub fn save_config(cfg: &ConfigFile) -> std::io::Result<()> {
    let cfg = prepare_for_save(cfg);
    let text = toml::to_string_pretty(&cfg).map_err(std::io::Error::other)?;
    // Never write a file the loader's own cap would refuse:
    // it would read as corrupt next launch and fall back to
    // the .bak, silently losing this save.
    if text.len() as u64 > MAX_CONFIG_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "serialized settings exceed the load size cap",
        ));
    }
    save_text_to(&config_path(), text.as_bytes())
}

/// Publish `bytes` as the config at `path`, then rotate the
/// previous main into `.bak`. Publish first, from the main
/// bytes retained before the rename: rotating first meant a
/// failed main rename had already consumed the older .bak,
/// leaving the previous main as the only copy and no backup
/// behind it.
fn save_text_to(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    // The settings folder can vanish mid-run (the
    // LOCALAPPDATA fallback folder deleted while Klick sits
    // in the tray): without recreating it, every save fails
    // forever and the settings are lost at exit. Profile
    // saving already recreates its folder the same way.
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = save_tmp_path(path, "toml.tmp");
    write_synced(&tmp, bytes)?;
    let bak = path.with_extension("toml.bak");
    // Capped like the load path: an oversized main reads as
    // `None` here but still exists, so it takes the corrupt
    // branch below (keep the .bak) instead of rotating.
    let main_bytes = read_capped(path, MAX_CONFIG_BYTES);
    let rotate = if path.is_file() && !should_rotate_backup(main_bytes.as_deref()) {
        // The main file is corrupt (or another format): the
        // existing .bak may be the only good copy. Keep it;
        // the fresh save below still repairs the main file.
        crate::diag::log(
            "Klick: settings file did not parse as a usable config; keeping the previous .bak instead of rotating over it",
        );
        None
    } else {
        main_bytes
    };
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Some(main_bytes) = &rotate {
        let bak_tmp = save_tmp_path(path, "toml.bak.tmp");
        if write_synced(&bak_tmp, main_bytes).is_err() || std::fs::rename(&bak_tmp, &bak).is_err() {
            // Rotation failed either way: never leave a partial
            // .bak.tmp behind. The save itself still counts as
            // done (the new file already landed), but the stale
            // backup must not be silent — a later recovery
            // would restore it without anyone knowing the
            // chain broke here.
            crate::diag::log(
                "Klick: settings backup (.bak) could not be updated; the previous backup was kept",
            );
            let _ = std::fs::remove_file(&bak_tmp);
        }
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
    fn hand_edited_enum_case_still_parses() {
        // The module promises a hand-edited file still loads,
        // but a value differing only in case ("Right", "X1",
        // "LogNormal") failed the whole parse and every
        // setting fell back to defaults.
        let text = r#"
version = 1
[click]
button = "Right"
trigger = "X1"
click_type = "Double"
mode = "Hold"
[random]
distribution = "LogNormal"
[position]
mode = "Points"
order = "PingPong"
"#;
        let cfg = parse_config(text).expect("config parses");
        assert_eq!(
            cfg.setup.click.target,
            PressTarget::Mouse(ClickButton::Right)
        );
        assert_eq!(cfg.setup.click.trigger, PressTarget::Mouse(ClickButton::X1));
        assert_eq!(cfg.setup.click.click_type, ClickType::Double);
        assert_eq!(cfg.setup.click.mode, ClickMode::Hold);
        assert_eq!(cfg.setup.random.distribution, JitterDist::LogNormal);
        assert_eq!(cfg.setup.position.mode, PositionMode::Points);
        assert_eq!(cfg.setup.position.order, PointOrder::PingPong);
        // ALL-CAPS (and stray spaces) differ only in case too:
        // the capitalized aliases alone still failed these.
        let text = r#"
version = 1
[click]
button = " LEFT "
click_type = "DOUBLE"
[random]
distribution = "GAUSSIAN"
[position]
mode = "CURSOR"
order = "RANDOM"
"#;
        let cfg = parse_config(text).expect("all-caps config parses");
        assert_eq!(
            cfg.setup.click.target,
            PressTarget::Mouse(ClickButton::Left)
        );
        assert_eq!(cfg.setup.click.click_type, ClickType::Double);
        assert_eq!(cfg.setup.random.distribution, JitterDist::Gaussian);
        assert_eq!(cfg.setup.position.mode, PositionMode::Cursor);
        assert_eq!(cfg.setup.position.order, PointOrder::Random);
        // The labels the app itself shows ("Bell curve",
        // "Spot", "Back and forth") are the spellings a hand
        // edit reaches for, like the press-target names: only
        // the storage forms parsed, so one shown label failed
        // the whole file and dropped every setting to defaults.
        for (dist, want) in [
            ("None", JitterDist::Off),
            ("Even", JitterDist::Uniform),
            ("Bell curve", JitterDist::Gaussian),
            ("Long tail", JitterDist::LogNormal),
        ] {
            let text = format!("version = 1\n[random]\ndistribution = \"{dist}\"\n");
            let cfg = parse_config(&text).expect("display-label distribution parses");
            assert_eq!(cfg.setup.random.distribution, want);
        }
        for (mode, want) in [
            ("Spot", PositionMode::Fixed),
            ("Route", PositionMode::Points),
        ] {
            let text = format!("version = 1\n[position]\nmode = \"{mode}\"\n");
            let cfg = parse_config(&text).expect("display-label position mode parses");
            assert_eq!(cfg.setup.position.mode, want);
        }
        for (order, want) in [
            ("Loop", PointOrder::Cycle),
            ("Back and forth", PointOrder::PingPong),
        ] {
            let text = format!("version = 1\n[position]\norder = \"{order}\"\n");
            let cfg = parse_config(&text).expect("display-label order parses");
            assert_eq!(cfg.setup.position.order, want);
        }
        // Separator spellings of the multi-word values read
        // the same: a hand edit writes "log normal" /
        // "ping-pong" / "bell-curve" as readily as the
        // storage snake_case, and each failed the whole file.
        for (dist, want) in [
            ("log normal", JitterDist::LogNormal),
            ("log-normal", JitterDist::LogNormal),
            ("bell-curve", JitterDist::Gaussian),
            ("long-tail", JitterDist::LogNormal),
        ] {
            let text = format!("version = 1\n[random]\ndistribution = \"{dist}\"\n");
            let cfg = parse_config(&text).expect("separator distribution parses");
            assert_eq!(cfg.setup.random.distribution, want);
        }
        // Whitespace separators beyond the plain space (a tab
        // pasted from elsewhere, a non-breaking space) read
        // the same, like the press-target parser already does.
        for (dist, want) in [
            ("log\tnormal", JitterDist::LogNormal),
            ("bell\u{a0}curve", JitterDist::Gaussian),
        ] {
            let text = format!("version = 1\n[random]\ndistribution = \"{dist}\"\n");
            let cfg = parse_config(&text).expect("whitespace distribution parses");
            assert_eq!(cfg.setup.random.distribution, want);
        }
        for (order, want) in [
            ("ping pong", PointOrder::PingPong),
            ("ping-pong", PointOrder::PingPong),
            ("back-and-forth", PointOrder::PingPong),
        ] {
            let text = format!("version = 1\n[position]\norder = \"{order}\"\n");
            let cfg = parse_config(&text).expect("separator order parses");
            assert_eq!(cfg.setup.position.order, want);
        }
        // An unknown label still fails visibly.
        assert!(parse_config("version = 1\n[random]\ndistribution = \"banana\"\n").is_none());
    }

    #[test]
    fn hand_edited_press_target_names_still_parse() {
        // The names the app itself shows ("Mouse 5", "F9") are
        // the spellings a hand edit reaches for, but only the
        // storage forms ("x2", { key = 120 }) parsed — anything
        // else failed the whole file and dropped every setting
        // to defaults.
        let text = "version = 1\n[click]\nbutton = \"Mouse 5\"\ntrigger = \"F9\"\n";
        let cfg = parse_config(text).expect("display-name config parses");
        assert_eq!(cfg.setup.click.target, PressTarget::Mouse(ClickButton::X2));
        assert_eq!(cfg.setup.click.trigger, PressTarget::Key { key: 0x78 });
        let text = "version = 1\n[click]\nbutton = \"mouse4\"\ntrigger = \"space\"\n";
        let cfg = parse_config(text).expect("mouseN/key-name config parses");
        assert_eq!(cfg.setup.click.target, PressTarget::Mouse(ClickButton::X1));
        assert_eq!(cfg.setup.click.trigger, PressTarget::Key { key: 0x20 });
        // A chord is not a press target (it has no modifiers to
        // carry one), and an unknown name still fails visibly
        // instead of silently becoming some other button.
        assert!(parse_config("version = 1\n[click]\nbutton = \"Ctrl+F9\"\n").is_none());
        // Row label ("Left click") and display form
        // ("Mouse 1 (Left)") are also shown spellings.
        let text = "version = 1\n[click]\nbutton = \"Left click\"\ntrigger = \"Mouse 2 (Right)\"\n";
        let cfg = parse_config(text).expect("label/display config parses");
        assert_eq!(
            cfg.setup.click.target,
            PressTarget::Mouse(ClickButton::Left)
        );
        assert_eq!(
            cfg.setup.click.trigger,
            PressTarget::Mouse(ClickButton::Right)
        );
        assert!(parse_config("version = 1\n[click]\nbutton = \"banana\"\n").is_none());
        // The bare "-" is the minus key itself.
        let text = "version = 1\n[click]\nbutton = \"-\"\n";
        let cfg = parse_config(text).expect("minus-key config parses");
        assert_eq!(cfg.setup.click.target, PressTarget::Key { key: 0xBD });
    }

    #[test]
    fn old_config_without_update_keys_defaults_check_on() {
        // A 0.4.1 settings file has no update keys: the check
        // defaults on, nothing is dismissed, and the rest of
        // the file still loads exactly as before.
        let text = "version = 1\n[app]\ndark_theme = false\nstart_minimized = true\n";
        let cfg = parse_config(text).expect("old config parses");
        assert!(cfg.app.check_for_updates);
        assert_eq!(cfg.app.update_dismissed, "");
        assert!(!cfg.app.dark_theme);
        assert!(cfg.app.start_minimized);
        // Explicit off / dismissed round-trip through TOML.
        let text = "version = 1\n[app]\ncheck_for_updates = false\nupdate_dismissed = \"0.5.0\"\n";
        let cfg = parse_config(text).expect("update keys parse");
        assert!(!cfg.app.check_for_updates);
        assert_eq!(cfg.app.update_dismissed, "0.5.0");
    }

    #[test]
    fn hand_edited_whole_numbers_still_parse() {
        // A hand edit naturally writes `interval_ms = 250`,
        // not `250.0` — TOML reads that as an integer, and a
        // strict f64 field failed the whole parse, dropping
        // every setting to defaults.
        let text = r#"
version = 1
[click]
interval_ms = 250
hold_ms = 8
[random]
jitter_percent = 25
pause_every_secs = 120
[repeat]
duration_secs = 90
[position]
jitter_px = 12
[app]
window_w = 960
"#;
        let cfg = parse_config(text).expect("whole-number config parses");
        assert_eq!(cfg.setup.click.interval_ms, 250.0);
        assert_eq!(cfg.setup.click.hold_ms, 8.0);
        assert_eq!(cfg.setup.random.jitter_percent, 25.0);
        assert_eq!(cfg.setup.random.pause_every_secs, 120.0);
        assert_eq!(cfg.setup.repeat.duration_secs, 90.0);
        assert_eq!(cfg.setup.position.jitter_px, 12.0);
        assert_eq!(cfg.app.window_w, 960.0);
        // The unsigned counts clamp into range like every
        // other numeric field, so a negative (or float) hand
        // edit must reach the clamp instead of failing the
        // whole parse before it.
        let text = r#"
version = 1
[random]
burst_clicks = -1
[repeat]
count = -5
"#;
        let cfg = parse_config(text).expect("negative-count config parses");
        assert_eq!(cfg.setup.random.burst_clicks, 0);
        assert_eq!(cfg.setup.repeat.count, 1);
        let text = "version = 1\n[repeat]\ncount = 100.0\n";
        let cfg = parse_config(text).expect("float-count config parses");
        assert_eq!(cfg.setup.repeat.count, 100);
        // The all-time totals in [app] are unsigned counts too:
        // a negative or float hand edit there must not fail the
        // whole parse and drop every setting either.
        let text = "version = 1\n[app]\nsession_clicks = -3\nsession_seconds = 12.0\nsession_fraction_ms = -1\n";
        let cfg = parse_config(text).expect("negative-total config parses");
        assert_eq!(cfg.app.session_clicks, 0);
        assert_eq!(cfg.app.session_seconds, 12);
        assert_eq!(cfg.app.session_fraction_ms, 0);
        // Screen coordinates are i32, clamped to ±20 000: a
        // float or past-i32 hand edit must reach that clamp
        // instead of failing the whole parse before it.
        let text = "version = 1\n[position]\narea_x = 100.0\narea_y = -50.0\narea_w = 9999999999\narea_h = 300.0\nfixed = { x = 10.0, y = -9999999999 }\npoints = [{ x = 1.0, y = 2 }]\n";
        let cfg = parse_config(text).expect("float-coordinate config parses");
        assert_eq!(cfg.setup.position.area_x, 100);
        assert_eq!(cfg.setup.position.area_y, -50);
        assert_eq!(cfg.setup.position.area_w, 20_000);
        assert_eq!(cfg.setup.position.area_h, 300);
        let fixed = cfg.setup.position.fixed.expect("fixed point");
        assert_eq!((fixed.x, fixed.y), (10, -20_000));
        assert_eq!(
            (
                cfg.setup.position.points[0].x,
                cfg.setup.position.points[0].y
            ),
            (1, 2)
        );
        // Booleans parse leniently too: a hand edit
        // writing `dark_theme = "false"` or `play_sounds = 1`
        // failed the whole parse and dropped every setting.
        let text = "version = 1\n[repeat]\nlimit_clicks = \"yes\"\nlimit_time = 0\n[position]\nreturn_cursor = \"OFF\"\nstop_on_move = 1\n[app]\ndark_theme = \"false\"\nplay_sounds = \"True\"\nalways_on_top = \"on\"\n";
        let cfg = parse_config(text).expect("lenient-bool config parses");
        assert!(cfg.setup.repeat.limit_clicks);
        assert!(!cfg.setup.repeat.limit_time);
        assert!(!cfg.setup.position.return_cursor);
        assert!(cfg.setup.position.stop_on_move);
        assert!(!cfg.app.dark_theme);
        assert!(cfg.app.play_sounds);
        assert!(cfg.app.always_on_top);
        // Quoted digits are the same hand edit combined:
        // `dark_theme = "1"` failed the whole parse while
        // both `dark_theme = 1` and `dark_theme = "true"`
        // parsed.
        let text = "version = 1\n[app]\ndark_theme = \"1\"\nplay_sounds = \" 0 \"\n";
        let cfg = parse_config(text).expect("quoted-digit bool config parses");
        assert!(cfg.app.dark_theme);
        assert!(!cfg.app.play_sounds);
        assert!(parse_config("version = 1\n[app]\ndark_theme = 2.0\n").is_none());
        assert!(parse_config("version = 1\n[app]\ndark_theme = \"0.5\"\n").is_none());
        // A value that is none of those still fails visibly
        // instead of guessing.
        assert!(parse_config("version = 1\n[app]\ndark_theme = \"maybe\"\n").is_none());
        assert!(parse_config("version = 1\n[app]\ndark_theme = \"2\"\n").is_none());
        // A key target's virtual-key code is a u32 count too:
        // a float or negative hand edit there must reach the
        // clamp (which resets an out-of-range key to the
        // default) instead of failing the whole parse.
        let text = "version = 1\n[click]\nbutton = { key = 65.0 }\ntrigger = { key = -1 }\n";
        let cfg = parse_config(text).expect("float-key config parses");
        assert_eq!(cfg.setup.click.target, PressTarget::Key { key: 65 });
        assert_eq!(cfg.setup.click.trigger, PressTarget::Mouse(ClickButton::X2));
        // Float fields parse leniently too: a hand
        // edit quoting one (`interval_ms = "250"`) failed the
        // whole parse and dropped every setting to defaults,
        // like the quoted booleans above.
        let text = "version = 1\n[click]\ninterval_ms = \"250\"\nhold_ms = \" 12.5 \"\n[random]\njitter_percent = \"25\"\n[app]\nwindow_w = \"960\"\n";
        let cfg = parse_config(text).expect("quoted-float config parses");
        assert_eq!(cfg.setup.click.interval_ms, 250.0);
        assert_eq!(cfg.setup.click.hold_ms, 12.5);
        assert_eq!(cfg.setup.random.jitter_percent, 25.0);
        assert_eq!(cfg.app.window_w, 960.0);
        // A quoted value that is not a number still fails
        // visibly instead of guessing.
        assert!(parse_config("version = 1\n[click]\ninterval_ms = \"fast\"\n").is_none());
        // Counts parse quoted too, and the
        // version gate itself was strict: `count = "100"` or
        // `version = "1"` / `1.0` failed the whole parse and
        // dropped every setting, like the quoted floats.
        let text = "version = \"1\"\n[repeat]\ncount = \"100\"\n[random]\nburst_clicks = \" 5 \"\n[app]\nsession_clicks = \"12345\"\n";
        let cfg = parse_config(text).expect("quoted-count config parses");
        assert_eq!(cfg.setup.repeat.count, 100);
        assert_eq!(cfg.setup.random.burst_clicks, 5);
        assert_eq!(cfg.app.session_clicks, 12345);
        assert!(parse_config("version = 1.0\n[app]\ndark_theme = true\n").is_some());
        // A quoted count that is not a number, and a quoted
        // mismatched version, still fail visibly.
        assert!(parse_config("version = 1\n[repeat]\ncount = \"many\"\n").is_none());
        assert!(parse_config("version = \"99\"\n").is_none());
        // Coordinates parse quoted too, like the counts and
        // floats above.
        let text = "version = 1\n[position]\narea_x = \"100\"\narea_y = \" -50.0 \"\nfixed = { x = \"10\", y = \"-9999999999\" }\npoints = [{ x = \"1\", y = 2 }]\n";
        let cfg = parse_config(text).expect("quoted-coordinate config parses");
        assert_eq!(cfg.setup.position.area_x, 100);
        assert_eq!(cfg.setup.position.area_y, -50);
        let fixed = cfg.setup.position.fixed.expect("fixed point");
        assert_eq!((fixed.x, fixed.y), (10, -20_000));
        assert_eq!(cfg.setup.position.points[0].x, 1);
        assert!(parse_config("version = 1\n[position]\narea_x = \"left\"\n").is_none());
        // The window name parses unquoted too: a hand edit
        // writing it bare failed the whole parse and dropped
        // every setting to defaults.
        let cfg = parse_config("version = 1\n[app]\nauto_switch_window = 123\n")
            .expect("numeric window-name config parses");
        assert_eq!(cfg.app.auto_switch_window, "123");
        // A date-shaped name is TOML's datetime type, not a
        // number; it reads as its written form.
        let cfg = parse_config("version = 1\n[app]\nauto_switch_window = 2026-12-24\n")
            .expect("datetime window-name config parses");
        assert_eq!(cfg.app.auto_switch_window, "2026-12-24");
        // Points written as an [x, y] pair parse (serde reads
        // the struct from a sequence), but so did a one-element
        // `fixed = [100]`: the missing y silently defaulted to
        // 0, parking the fixed spot on the top edge with no
        // sign anything was wrong. A point is a table or an
        // exact pair; any other length fails visibly.
        let text = "version = 1\n[position]\nfixed = [100, \"-50.0\"]\npoints = [[1, 2], { x = 3, y = 4 }]\n";
        let cfg = parse_config(text).expect("pair-point config parses");
        let fixed = cfg.setup.position.fixed.expect("fixed point");
        assert_eq!((fixed.x, fixed.y), (100, -50));
        assert_eq!(cfg.setup.position.points.len(), 2);
        assert_eq!(
            (
                cfg.setup.position.points[0].x,
                cfg.setup.position.points[0].y
            ),
            (1, 2)
        );
        assert_eq!(
            (
                cfg.setup.position.points[1].x,
                cfg.setup.position.points[1].y
            ),
            (3, 4)
        );
        // A pair that is not two numbers still fails visibly.
        assert!(parse_config("version = 1\n[position]\nfixed = [100]\n").is_none());
        assert!(parse_config("version = 1\n[position]\npoints = [[\"left\", 2]]\n").is_none());
        // A lone point for the list — one table or one flat
        // pair instead of a list of them — is the same hand
        // edit `fixed` already accepts; it failed the whole
        // parse and dropped every setting to defaults.
        let cfg = parse_config("version = 1\n[position]\npoints = { x = 7, y = 8 }\n")
            .expect("lone-table points config parses");
        assert_eq!(cfg.setup.position.points.len(), 1);
        assert_eq!(
            (
                cfg.setup.position.points[0].x,
                cfg.setup.position.points[0].y
            ),
            (7, 8)
        );
        let cfg = parse_config("version = 1\n[position]\npoints = [7, \"8\"]\n")
            .expect("flat-pair points config parses");
        assert_eq!(cfg.setup.position.points.len(), 1);
        assert_eq!(
            (
                cfg.setup.position.points[0].x,
                cfg.setup.position.points[0].y
            ),
            (7, 8)
        );
        // A flat list that is not one exact pair still fails.
        assert!(parse_config("version = 1\n[position]\npoints = [7]\n").is_none());
        assert!(parse_config("version = 1\n[position]\npoints = [7, 8, 9]\n").is_none());
        // Same for a table missing a coordinate: `{ x = 100 }`
        // silently defaulted y to 0 (the struct-level serde
        // default), parking the spot on the top edge exactly
        // like the one-element pair above. Both coordinates
        // are required, in every point shape.
        assert!(parse_config("version = 1\n[position]\nfixed = { x = 100 }\n").is_none());
        assert!(parse_config("version = 1\n[position]\nfixed = { y = 100 }\n").is_none());
        assert!(parse_config("version = 1\n[position]\nfixed = {}\n").is_none());
        assert!(parse_config("version = 1\n[position]\npoints = [{ x = 1 }]\n").is_none());
        assert!(parse_config("version = 1\n[position]\npoints = { x = 1 }\n").is_none());
        // Spellings past plain decimal are not guessed at:
        // a fractional count must not silently truncate to a
        // different count, and quoted radix / digit-separator
        // / float-digit forms fail visibly like any other
        // unknown value.
        assert!(parse_config("version = 1\n[repeat]\ncount = 100.9\n").is_none());
        assert!(parse_config("version = 1\n[repeat]\ncount = \"100.9\"\n").is_none());
        assert!(parse_config("version = 1\n[position]\narea_x = 100.9\n").is_none());
        assert!(parse_config("version = 1\n[repeat]\ncount = \"0x64\"\n").is_none());
        assert!(parse_config("version = 1\n[repeat]\ncount = \"1_000\"\n").is_none());
        assert!(parse_config("version = 1\n[app]\ndark_theme = \"0x1\"\n").is_none());
        assert!(parse_config("version = 1\n[app]\ndark_theme = \"1.00\"\n").is_none());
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
    fn set_cps_ignores_non_finite() {
        let mut p = Profile::default();
        p.set_cps(10.0);
        assert_eq!(p.click.interval_ms, 100.0);
        p.set_cps(f64::NAN);
        assert_eq!(p.click.interval_ms, 100.0);
        p.set_cps(f64::INFINITY);
        assert_eq!(p.click.interval_ms, 100.0);
        // The slowest interval the app allows (one hour) must
        // round-trip through CPS: flooring at 0.05 CPS snapped
        // it to 20 s, 180x faster, on any per-second edit.
        p.set_cps(1000.0 / 3_600_000.0);
        assert!((p.click.interval_ms - 3_600_000.0).abs() < 1.0);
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
    fn clamp_resets_modifier_keys() {
        // Capture filters modifiers out, so the app never
        // injects one and the emergency-chord check can trust
        // the OS modifier table — but a hand-edited
        // `{ key = 160 }` (LShift) passed the 1..=0xFF clamp
        // as target and trigger alike, injecting Shift on
        // every click. Modifier VKs reset to the defaults
        // like out-of-range keys; a plain key stays. Mouse-
        // button VKs (0x01/02/04/05/06) reset too: capture
        // stores those as the Mouse variant, never Key, so a
        // hand-edited `{ key = 1 }` would inject a mouse VK
        // as INPUT_KEYBOARD and its trigger code (0x100+vk)
        // could never match the mouse hook's button code.
        for vk in [
            0x01, 0x02, 0x04, 0x05, 0x06, 0x10, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3,
            0xA4, 0xA5,
        ] {
            let mut p = Profile::default();
            p.click.target = PressTarget::Key { key: vk };
            p.click.trigger = PressTarget::Key { key: vk };
            p.clamp();
            assert_eq!(p.click.target, PressTarget::default(), "target {vk:#X}");
            assert_eq!(p.click.trigger, default_trigger_target(), "trigger {vk:#X}");
        }
        let mut p = Profile::default();
        p.click.target = PressTarget::Key { key: 0x41 };
        p.clamp();
        assert_eq!(p.click.target, PressTarget::Key { key: 0x41 });
    }

    #[test]
    fn clamp_resets_f12_target_but_not_trigger() {
        // Capture refuses F12 as the press target (injecting
        // it while Ctrl+Shift is held self-triggers the
        // emergency stop), but a hand-edited file carried it
        // straight past the clamp in both spellings. The
        // target resets to the default; F12 as the trigger
        // stays, the plain key is not the chord.
        for text in [
            "version = 1\n[click]\nbutton = \"F12\"\ntrigger = \"F12\"\n",
            "version = 1\n[click]\nbutton = { key = 123 }\ntrigger = { key = 123 }\n",
        ] {
            let cfg = parse_config(text).expect("F12 config parses");
            assert_eq!(cfg.setup.click.target, PressTarget::default(), "{text}");
            assert_eq!(
                cfg.setup.click.trigger,
                PressTarget::Key { key: 0x7B },
                "{text}"
            );
        }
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
        // A main the loader accepts (UTF-16 / UTF-8 BOM hand
        // edit) is a good main: it must rotate into .bak like
        // any other, not be treated as corrupt and leave the
        // backup a generation stale.
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice(good.as_bytes());
        assert!(should_rotate_backup(Some(&bom)));
        for le in [true, false] {
            let mut utf16: Vec<u8> = if le {
                vec![0xFF, 0xFE]
            } else {
                vec![0xFE, 0xFF]
            };
            for unit in good.encode_utf16() {
                utf16.extend_from_slice(&if le {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
            assert!(should_rotate_backup(Some(&utf16)), "le={le}");
        }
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
        // A pre-existing file at the old fixed probe name is
        // not ours to truncate or delete: the probe name is
        // per-process, so this file survives the check (and a
        // second instance's probe can never collide either).
        std::fs::write(base.join("klick.toml.probe"), b"keep me").unwrap();
        assert!(dir_writable(&base), "a real temp dir is writable");
        assert_eq!(
            std::fs::read(base.join("klick.toml.probe")).unwrap(),
            b"keep me"
        );
        // A missing dir and a file-as-dir both fail the probe,
        // so the fallback chain moves on to temp.
        assert!(!dir_writable(&base.join("missing")));
        let file = base.join("a-file");
        std::fs::write(&file, b"x").unwrap();
        assert!(!dir_writable(&file));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn save_temp_names_are_per_process() {
        // The probe got a per-process name so a second
        // instance (or a pre-existing file) never collides;
        // the save temps match: a fixed
        // "klick.toml.tmp" is truncated then renamed away on
        // every save, and two unguarded instances saving at
        // once share (and move) each other's temp.
        let path = std::path::Path::new("klick.toml");
        let pid = std::process::id();
        assert_eq!(
            save_tmp_path(path, "toml.tmp"),
            std::path::PathBuf::from(format!("klick.toml.tmp.{pid}"))
        );
        assert_eq!(
            save_tmp_path(path, "toml.bak.tmp"),
            std::path::PathBuf::from(format!("klick.toml.bak.tmp.{pid}"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn save_temp_and_probe_never_truncate_through_a_symlink() {
        // Per-process names are still predictable: a symlink
        // planted (or left) at the temp/probe path made
        // File::create / fs::write truncate the LINK TARGET,
        // then the rename/delete removed the link — an
        // unrelated file destroyed by a settings save.
        let base = std::env::temp_dir().join(format!(
            "klick-symlink-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).unwrap();
        let victim = base.join("victim.txt");
        std::fs::write(&victim, b"keep me").unwrap();
        let tmp = save_tmp_path(&base.join("klick.toml"), "toml.tmp");
        std::os::unix::fs::symlink(&victim, &tmp).unwrap();
        write_synced(&tmp, b"settings").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
        assert_eq!(std::fs::read(&tmp).unwrap(), b"settings");
        assert!(!tmp.symlink_metadata().unwrap().file_type().is_symlink());
        // Same for the writability probe path.
        let probe = base
            .join(config_file_name())
            .with_extension(format!("toml.probe.{}", std::process::id()));
        std::os::unix::fs::symlink(&victim, &probe).unwrap();
        assert!(dir_writable(&base));
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn capped_read_rejects_oversized_files() {
        let base = std::env::temp_dir().join(format!(
            "klick-capped-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("big.toml");
        std::fs::write(&file, vec![b'x'; 100]).unwrap();
        // Exactly at the cap reads; one byte over is refused
        // whole, never truncated into a half-parse.
        assert_eq!(read_capped(&file, 100).map(|b| b.len()), Some(100));
        assert_eq!(read_capped(&file, 99), None);
        assert_eq!(read_text_capped(&file, 99), None);
        assert_eq!(read_capped(&base.join("missing.toml"), 100), None);
        // A hand edit saved as UTF-16 (Notepad's "Unicode")
        // must still load: strict UTF-8 rejected the whole
        // file and dropped every setting to defaults.
        for (bom, le) in [([0xFF, 0xFE], true), ([0xFE, 0xFF], false)] {
            let mut bytes = bom.to_vec();
            for u in "version = 1\n".encode_utf16() {
                bytes.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
            }
            std::fs::write(&file, &bytes).unwrap();
            assert_eq!(
                read_text_capped(&file, 100).as_deref(),
                Some("version = 1\n"),
                "UTF-16 le={le} config reads"
            );
        }
        // A UTF-8 BOM (Notepad/PowerShell "UTF-8 with BOM")
        // must not reach the TOML parser either: it rejects
        // the leading U+FEFF and every setting drops.
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(b"version = 1\n");
        std::fs::write(&file, &bytes).unwrap();
        assert_eq!(
            read_text_capped(&file, 100).as_deref(),
            Some("version = 1\n"),
            "UTF-8 BOM config reads"
        );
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
        // Bidi overrides, invisible format/tag chars, line
        // separators and blank fillers are not controls, so
        // they passed through: the status line then renders
        // reordered/blank, and the name can never match the
        // profile it claims to load. ZWNJ/ZWJ and variation
        // selectors stay — real titles (Persian, emoji) need
        // them.
        cfg.app.auto_switch_window =
            "Ga\u{202e}me\u{200b}\u{2028}\u{3164}\u{e0041}\u{feff}\u{200c}\u{fe0f}".to_string();
        sanitize_window(&mut cfg.app);
        assert_eq!(cfg.app.auto_switch_window, "Game\u{200c}\u{fe0f}");
        // Space-like whitespace (tab, NBSP, ideographic space)
        // becomes a plain space: title matching collapses it
        // to a space, but the profile lookup mapped it to
        // '_', so a pasted "Genshin\u{a0}Impact" matched the
        // window yet never found the "Genshin Impact" profile
        // until a restart re-sanitized the name.
        cfg.app.auto_switch_window = "Genshin\t\u{a0}Impact\u{3000}II".to_string();
        sanitize_window(&mut cfg.app);
        assert_eq!(cfg.app.auto_switch_window, "Genshin  Impact II");
        // The UI field sanitizes through the same function, so
        // the live name never differs from the saved/loaded one.
        let mut typed = "Ga\u{200b}me\u{a0}II".to_string();
        sanitize_auto_switch_name(&mut typed);
        assert_eq!(typed, "Game II");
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
    fn save_always_writes_this_builds_version() {
        // prepare_for_save sanitizes whatever a caller hands
        // in; a config carrying a foreign version must not be
        // written back as-is, or the next launch's version
        // gate rejects the file this build just saved and
        // every setting drops to defaults. Profile saving
        // already forces the version the same way.
        let cfg = ConfigFile {
            version: 99,
            ..Default::default()
        };
        let prepared = prepare_for_save(&cfg);
        assert_eq!(prepared.version, CONFIG_VERSION);
        // And the written form parses back through the gate.
        let text = toml::to_string_pretty(&prepared).unwrap();
        assert!(parse_config(&text).is_some());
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

    #[test]
    fn empty_or_truncated_config_is_corrupt_not_defaults() {
        // Every field defaults when absent, so an empty,
        // comments-only, or valid-prefix-truncated main used
        // to parse as a full set of defaults (version
        // defaulting to 1): the .bak was never consulted and
        // the next save rotated the empty main over it. No
        // recognized setting key = corrupt, in the loader
        // and in the rotation check alike; an empty .bak
        // likewise never "recovers" defaults.
        for text in [
            "",
            "# just a comment\n",
            "version = 1\n",
            "version = 1\n[click]\n",
            "[app]\n",
            "unknown = 1\n",
            "[click]\nunknown = 1\n",
            "[unknown]\ninterval_ms = 5.0\n",
            "[app]\nauto_restore_profile = {}\n",
        ] {
            assert!(parse_config(text).is_none(), "{text:?}");
            assert!(!should_rotate_backup(Some(text.as_bytes())), "{text:?}");
        }
        // One recognized key is a real (partial) file and
        // still loads with the rest defaulted, dotted and
        // inline-table spellings included.
        for text in [
            "version = 1\n[click]\ninterval_ms = 250.0\n",
            "[app]\ndark_theme = false\n",
            "click.interval_ms = 250.0\n",
            "app = { dark_theme = false }\n",
        ] {
            assert!(parse_config(text).is_some(), "{text:?}");
            assert!(should_rotate_backup(Some(text.as_bytes())), "{text:?}");
        }
    }

    #[test]
    fn session_totals_past_i64_max_clamp_and_still_save() {
        // A quoted/float hand edit past i64::MAX loaded as
        // u64, then every TOML save failed to serialize
        // (TOML integers are i64) — forever, since the value
        // never left the config. Load, save-prep and banking
        // all clamp to i64::MAX.
        let text = "version = 1\n[app]\nsession_clicks = \"18446744073709551615\"\nsession_seconds = 1e19\n";
        let cfg = parse_config(text).expect("huge-total config parses");
        assert_eq!(cfg.app.session_clicks, i64::MAX as u64);
        assert_eq!(cfg.app.session_seconds, i64::MAX as u64);
        toml::to_string_pretty(&cfg).expect("clamped totals serialize");
        let mut cfg = ConfigFile::default();
        cfg.app.session_clicks = u64::MAX;
        cfg.app.session_seconds = u64::MAX;
        let prepared = prepare_for_save(&cfg);
        assert_eq!(prepared.app.session_clicks, i64::MAX as u64);
        assert_eq!(prepared.app.session_seconds, i64::MAX as u64);
        toml::to_string_pretty(&prepared).expect("prepared totals serialize");
        let mut app = AppSettings::default();
        bank_session(&mut app, u64::MAX, 1e18);
        assert_eq!(app.session_clicks, i64::MAX as u64);
        // 1e18 whole seconds bank exactly (no ms-cast
        // saturation), still under the i64::MAX cap.
        assert_eq!(app.session_seconds, 1_000_000_000_000_000_000);
    }

    #[test]
    fn update_dismissed_is_bounded_like_the_window_name() {
        // Unbounded, a hand-edited dismissed version saved
        // into a file past the loader's own 1 MiB cap.
        let mut cfg = ConfigFile::default();
        cfg.app.update_dismissed = format!(" 0.5.0\u{202e}\u{7}{} ", "x".repeat(500));
        sanitize_window(&mut cfg.app);
        assert!(cfg.app.update_dismissed.chars().count() <= 128);
        assert!(cfg.app.update_dismissed.starts_with("0.5.0x"));
        assert!(!cfg.app.update_dismissed.contains(['\u{202e}', '\u{7}']));
        // A real version is untouched.
        cfg.app.update_dismissed = "0.5.0".to_string();
        sanitize_window(&mut cfg.app);
        assert_eq!(cfg.app.update_dismissed, "0.5.0");
    }

    #[test]
    fn empty_auto_restore_snapshot_is_no_snapshot() {
        // `auto_restore_profile = {}` was accepted as a
        // snapshot of pure defaults, so the restore edge
        // reset the setup instead of restoring it. The rest
        // of the config still loads.
        for snapshot in ["{}", "{ click = {} }", "{ unknown = 1 }"] {
            let text = format!(
                "version = 1\n[app]\ndark_theme = false\nauto_restore_profile = {snapshot}\n"
            );
            let cfg = parse_config(&text).expect("config still parses");
            assert!(cfg.app.auto_restore_profile.is_none(), "{snapshot}");
            assert!(!cfg.app.dark_theme, "{snapshot}");
        }
        // A partial-but-real snapshot is kept.
        let text = "version = 1\n[app]\ndark_theme = false\nauto_restore_profile = { click = { interval_ms = 42.0 } }\n";
        let cfg = parse_config(text).expect("partial snapshot parses");
        assert_eq!(
            cfg.app.auto_restore_profile.unwrap().click.interval_ms,
            42.0
        );
    }

    #[test]
    fn save_publishes_then_rotates_and_keeps_bak_over_corrupt_main() {
        let base = std::env::temp_dir().join(format!(
            "klick-save-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).unwrap();
        let path = base.join("klick.toml");
        let bak = base.join("klick.toml.bak");
        let good_old = "version = 1\n[app]\ndark_theme = false\n";
        let good_new = "version = 1\n[app]\ndark_theme = true\n";
        // Good main: it becomes the .bak, new bytes land.
        std::fs::write(&path, good_old).unwrap();
        std::fs::write(&bak, "older backup").unwrap();
        save_text_to(&path, good_new.as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), good_new);
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), good_old);
        // Empty main (truncated): the good .bak survives the
        // save that repairs the main.
        std::fs::write(&path, "").unwrap();
        save_text_to(&path, good_new.as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), good_new);
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), good_old);
        // The settings folder deleted mid-run is recreated,
        // not a permanent save failure (the LOCALAPPDATA
        // fallback folder while Klick sits in the tray).
        std::fs::remove_dir_all(&base).unwrap();
        save_text_to(&path, good_new.as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), good_new);
        // No temp leftovers either way.
        let leftovers: Vec<_> = std::fs::read_dir(&base)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    // --- Soak / property tests (deterministic xorshift) ---

    struct Soak(u64);

    impl Soak {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
        fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
            &items[self.below(items.len())]
        }
        fn f64(&mut self) -> f64 {
            *self.pick(&[
                0.0,
                -0.0,
                1.0,
                -1.0,
                0.4,
                0.5,
                8.0,
                100.0,
                999.9,
                60_000.0,
                3_600_000.0,
                1e308,
                -1e308,
                1e-308,
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::MAX,
                f64::MIN_POSITIVE,
            ]) + if self.below(2) == 0 {
                (self.next() % 200_000) as f64 / 7.0 - 10_000.0
            } else {
                0.0
            }
        }
        fn target(&mut self) -> PressTarget {
            match self.below(7) {
                0 => PressTarget::Mouse(ClickButton::Left),
                1 => PressTarget::Mouse(ClickButton::Right),
                2 => PressTarget::Mouse(ClickButton::X2),
                _ => PressTarget::Key {
                    key: self.next() as u32,
                },
            }
        }
        fn profile(&mut self) -> Profile {
            let points = (0..self.below(200))
                .map(|_| Point {
                    x: self.next() as i32,
                    y: self.next() as i32,
                })
                .collect();
            Profile {
                click: ClickSettings {
                    target: self.target(),
                    trigger: self.target(),
                    click_type: *self.pick(&[ClickType::Single, ClickType::Double]),
                    mode: *self.pick(&[ClickMode::Toggle, ClickMode::Hold]),
                    interval_ms: self.f64(),
                    double_gap_ms: self.f64(),
                    hold_ms: self.f64(),
                    hold_jitter_ms: self.f64(),
                },
                random: RandomSettings {
                    distribution: *self.pick(&[
                        JitterDist::Off,
                        JitterDist::Uniform,
                        JitterDist::Gaussian,
                        JitterDist::LogNormal,
                    ]),
                    jitter_percent: self.f64(),
                    pause_every_secs: self.f64(),
                    pause_for_ms: self.f64(),
                    ramp_secs: self.f64(),
                    ramp_start_pct: self.f64(),
                    burst_clicks: self.next() as u32,
                    burst_pause_ms: self.f64(),
                },
                repeat: RepeatSettings {
                    limit_clicks: self.below(2) == 0,
                    count: self.next(),
                    limit_time: self.below(2) == 0,
                    duration_secs: self.f64(),
                },
                position: PositionSettings {
                    mode: *self.pick(&[
                        PositionMode::Cursor,
                        PositionMode::Fixed,
                        PositionMode::Area,
                        PositionMode::Points,
                    ]),
                    points,
                    fixed: (self.below(2) == 0).then(|| Point {
                        x: self.next() as i32,
                        y: self.next() as i32,
                    }),
                    order: *self.pick(&[
                        PointOrder::Cycle,
                        PointOrder::PingPong,
                        PointOrder::Random,
                    ]),
                    jitter_px: self.f64(),
                    area_x: self.next() as i32,
                    area_y: self.next() as i32,
                    area_w: self.next() as i32,
                    area_h: self.next() as i32,
                    return_cursor: self.below(2) == 0,
                    stop_on_move: self.below(2) == 0,
                },
            }
        }
    }

    fn assert_clamped(p: &Profile) {
        let in_range = |v: f64, lo: f64, hi: f64| v.is_finite() && (lo..=hi).contains(&v);
        assert!(in_range(p.click.interval_ms, 1.0, 3_600_000.0), "{p:?}");
        assert!(in_range(p.click.double_gap_ms, 5.0, 1000.0), "{p:?}");
        assert!(in_range(p.click.hold_ms, 1.0, 500.0), "{p:?}");
        assert!(in_range(p.click.hold_jitter_ms, 0.0, 100.0), "{p:?}");
        assert!(in_range(p.random.jitter_percent, 0.0, 100.0), "{p:?}");
        assert!(
            in_range(p.random.pause_every_secs, 0.0, PAUSE_EVERY_MAX),
            "{p:?}"
        );
        assert!(in_range(p.random.pause_for_ms, 0.0, 60_000.0), "{p:?}");
        assert!(in_range(p.random.ramp_secs, 0.0, 600.0), "{p:?}");
        assert!(in_range(p.random.ramp_start_pct, 1.0, 100.0), "{p:?}");
        assert!(p.random.burst_clicks <= 100_000, "{p:?}");
        assert!(in_range(p.random.burst_pause_ms, 0.0, 60_000.0), "{p:?}");
        assert!((1..=10_000_000).contains(&p.repeat.count), "{p:?}");
        assert!(in_range(p.repeat.duration_secs, 1.0, 86_400.0), "{p:?}");
        assert!(in_range(p.position.jitter_px, 0.0, 500.0), "{p:?}");
        // Whole-number fields display whole numbers.
        for v in [
            p.random.pause_every_secs,
            p.random.pause_for_ms,
            p.random.burst_pause_ms,
            p.random.ramp_start_pct,
            p.click.double_gap_ms,
            p.position.jitter_px,
        ] {
            assert_eq!(v.fract(), 0.0, "{p:?}");
        }
        assert!((1..=20_000).contains(&p.position.area_w), "{p:?}");
        assert!((1..=20_000).contains(&p.position.area_h), "{p:?}");
        assert!((-20_000..=20_000).contains(&p.position.area_x), "{p:?}");
        assert!((-20_000..=20_000).contains(&p.position.area_y), "{p:?}");
        assert!(p.position.points.len() <= 64, "{p:?}");
        for pt in p.position.points.iter().chain(p.position.fixed.iter()) {
            assert!((-20_000..=20_000).contains(&pt.x), "{p:?}");
            assert!((-20_000..=20_000).contains(&pt.y), "{p:?}");
        }
        for target in [p.click.target, p.click.trigger] {
            if let PressTarget::Key { key } = target {
                assert!(
                    (1..=0xFF).contains(&key)
                        && !matches!(
                            key,
                            0x01 | 0x02
                                | 0x04
                                | 0x05
                                | 0x06
                                | 0x10
                                | 0x11
                                | 0x12
                                | 0x5B
                                | 0x5C
                                | 0xA0..=0xA5
                        ),
                    "{p:?}"
                );
            }
        }
    }

    #[test]
    fn profile_clamp_soak() {
        let mut rng = Soak(0xC1A0_C1A0_C1A0_C1A0);
        for _ in 0..20_000 {
            let mut p = rng.profile();
            p.clamp();
            assert_clamped(&p);
            // Clamp is a fixed point: clamping again (the
            // save path clamps what the load path clamped)
            // changes nothing.
            let mut again = p.clone();
            again.clamp();
            assert_eq!(again, p);
        }
    }

    #[test]
    fn config_round_trip_soak() {
        let long = "x".repeat(200);
        let pieces = [
            "Game",
            " ",
            "\u{200b}",
            "\u{202e}",
            "\"",
            "\\",
            "\n",
            "\t",
            "بازی",
            "🚀",
            "0.5.0",
            ".",
            long.as_str(),
        ];
        let mut rng = Soak(0xB0B0_B0B0_B0B0_B0B0);
        for _ in 0..2_000 {
            let name = |rng: &mut Soak| -> String {
                (0..rng.below(6))
                    .map(|_| *rng.pick(&pieces))
                    .collect::<String>()
            };
            let cfg = ConfigFile {
                version: rng.next() as u32,
                setup: rng.profile(),
                app: AppSettings {
                    minimize_to_tray_on_close: rng.below(2) == 0,
                    session_clicks: *rng.pick(&[0, 1, i64::MAX as u64, u64::MAX]),
                    session_seconds: *rng.pick(&[0, 61, i64::MAX as u64, u64::MAX]),
                    session_fraction_ms: rng.next() as u32,
                    auto_switch_window: name(&mut rng),
                    auto_switch_enabled: rng.below(2) == 0,
                    auto_restore_profile: (rng.below(2) == 0).then(|| rng.profile()),
                    minimize_button_to_tray: rng.below(2) == 0,
                    start_minimized: rng.below(2) == 0,
                    play_sounds: rng.below(2) == 0,
                    safety_corner_stop: rng.below(2) == 0,
                    always_on_top: rng.below(2) == 0,
                    dark_theme: rng.below(2) == 0,
                    speed_as_interval: rng.below(2) == 0,
                    check_for_updates: rng.below(2) == 0,
                    update_dismissed: name(&mut rng),
                    window_w: rng.f64() as f32,
                    window_h: rng.f64() as f32,
                },
            };
            // Whatever a caller hands the save path, the file
            // it writes reads back as exactly the prepared
            // config — save -> load -> save is a fixed point.
            let prepared = prepare_for_save(&cfg);
            let text = toml::to_string_pretty(&prepared).unwrap();
            assert!(text.len() as u64 <= MAX_CONFIG_BYTES);
            let back = parse_config(&text).expect("own save must parse");
            assert_eq!(back, prepared);
            assert_clamped(&back.setup);
        }
    }

    #[test]
    fn config_mutation_soak() {
        // Random single/multi-char mutations and truncations
        // of a real config: parse never panics, and anything
        // that parses clamps into range and round-trips.
        let mut base_cfg = ConfigFile::default();
        base_cfg.setup.position.points = vec![Point { x: 10, y: 20 }, Point { x: -5, y: 7 }];
        base_cfg.setup.position.fixed = Some(Point { x: 1, y: 2 });
        base_cfg.app.auto_switch_window = "Game".into();
        let base = toml::to_string_pretty(&base_cfg).unwrap();
        let pool: Vec<char> = "abz019.=[]\"'_-+ \n\t#é{}truefalsinfNa".chars().collect();
        let mut rng = Soak(0x1117_A710_1117_A710);
        for _ in 0..4_000 {
            let mut chars: Vec<char> = base.chars().collect();
            for _ in 0..1 + rng.below(4) {
                match rng.below(3) {
                    0 => {
                        let i = rng.below(chars.len());
                        chars[i] = *rng.pick(&pool);
                    }
                    1 => {
                        let i = rng.below(chars.len() + 1);
                        chars.insert(i, *rng.pick(&pool));
                    }
                    _ => {
                        chars.remove(rng.below(chars.len()));
                    }
                }
            }
            let text: String = chars.into_iter().collect();
            if let Ok(mut cfg) = toml::from_str::<ConfigFile>(&text) {
                if cfg.version == CONFIG_VERSION {
                    cfg.setup.clamp();
                    sanitize_window(&mut cfg.app);
                    assert_clamped(&cfg.setup);
                    let prepared = prepare_for_save(&cfg);
                    let written = toml::to_string_pretty(&prepared).unwrap();
                    assert_eq!(parse_config(&written).unwrap(), prepared);
                }
            }
        }
        // Every truncation of the real file (power cut
        // mid-write): None, or a clamped in-range config.
        for cut in (0..base.len()).step_by(13) {
            if let Some(cfg) = parse_config(&base[..cut]) {
                assert_eq!(cfg.version, CONFIG_VERSION);
                assert_clamped(&cfg.setup);
            }
        }
    }

    #[test]
    fn cps_bank_and_name_sanitize_soak() {
        let mut rng = Soak(0x9999_8888_7777_6666);
        for _ in 0..10_000 {
            // set_cps: non-finite keeps the rate, finite
            // lands in range and reads back as the clamped
            // rate.
            let mut p = Profile::default();
            p.set_cps(10.0);
            let cps = rng.f64();
            p.set_cps(cps);
            assert!((1.0..=3_600_000.0).contains(&p.click.interval_ms));
            if cps.is_finite() {
                let want = cps.clamp(1000.0 / 3_600_000.0, 1000.0);
                assert!(
                    (p.cps() - want).abs() <= want * 1e-9,
                    "cps={cps} got {} want {want}",
                    p.cps()
                );
            } else {
                assert_eq!(p.cps(), 10.0);
            }

            // sanitize_auto_switch_name: fixed point, bounded,
            // no control/invisible chars, whitespace is plain
            // spaces only.
            let pieces = [
                "a", " ", "\t", "\n", "\u{a0}", "\u{200b}", "\u{202e}", "é", "🚀",
            ];
            let mut name: String = (0..rng.below(200)).map(|_| *rng.pick(&pieces)).collect();
            sanitize_auto_switch_name(&mut name);
            assert!(name.chars().count() <= 128, "{name:?}");
            assert!(
                name.chars().all(|c| !c.is_control()
                    && !is_invisible_format(c)
                    && (!c.is_whitespace() || c == ' ')),
                "{name:?}"
            );
            let mut again = name.clone();
            sanitize_auto_switch_name(&mut again);
            assert_eq!(again, name);

            // truncate_chars cuts on char boundaries.
            let mut s: String = (0..rng.below(50)).map(|_| *rng.pick(&pieces)).collect();
            let max = rng.below(60);
            truncate_chars(&mut s, max);
            assert!(s.chars().count() <= max);
        }
        // bank_session conserves clicks and milliseconds
        // exactly (fraction carried, never floored away),
        // and saturates instead of wrapping at the cap.
        let mut app = AppSettings::default();
        let (mut want_clicks, mut want_ms) = (0u64, 0u64);
        for _ in 0..10_000 {
            let clicks = rng.below(1_000_000) as u64;
            let seconds = rng.below(100_000) as f64 / 1000.0;
            bank_session(&mut app, clicks, seconds);
            want_clicks += clicks;
            want_ms += (seconds.floor() * 1000.0) as u64
                + ((seconds - seconds.floor()) * 1000.0).round() as u64;
            assert_eq!(app.session_clicks, want_clicks);
            assert_eq!(
                app.session_seconds * 1000 + app.session_fraction_ms as u64,
                want_ms
            );
            assert!(app.session_fraction_ms < 1000);
        }
        bank_session(&mut app, u64::MAX, 1e308);
        assert_eq!(app.session_clicks, i64::MAX as u64);
        assert_eq!(app.session_seconds, i64::MAX as u64);
        assert!(app.session_fraction_ms < 1000);
        bank_session(&mut app, 5, f64::NAN);
        assert_eq!(app.session_clicks, i64::MAX as u64);
    }
}
