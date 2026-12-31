//! Hotkey bindings: any keyboard key (F1–F24, letters, numbers, …) and
//! any mouse button — including the side buttons Mouse 4 (XBUTTON1) and
//! Mouse 5 (XBUTTON2).
//!
//! The TRIGGER is the user's own choice — any mouse
//! button or key, captured in the Clicking card. The hooks watch
//! for it (tap = start/stop in Toggle mode, hold = run in Hold
//! mode) and track the physical held state Hold mode reads. The
//! only fixed key is the emergency stop, Ctrl+Shift+F12,
//! registered with `RegisterHotKey` (+ `MOD_NOREPEAT`) on its own
//! thread's message queue — `RegisterHotKey` cannot register
//! mouse buttons, and the trigger can be one, so the trigger
//! rides the hooks instead (physical presses only — injected
//! clicks are filtered out via `LLMHF_INJECTED`), with
//! `GetAsyncKeyState` edge-detect poll threads as fallback if a
//! hook cannot be installed.
//!
//! The binding type itself is pure logic and unit-tested on any OS; only
//! the `#[cfg(windows)]` implementation below touches Win32.

use crate::config::{ClickButton, PositionMode, PressTarget};
use crate::state::SharedState;
use std::sync::Arc;

/// Extra-info stamp on every injected event: ZERO.
///
/// The hooks classify injected events by the LLMHF/LLKHF_INJECTED
/// flags alone — nothing reads the stamp back, so a non-zero
/// value buys nothing and only marks these events as unusual to
/// receivers: the stamp rides into raw-input consumers verbatim
/// as `RAWMOUSE.ulExtraInformation`, where SDL3's relative-mode
/// filter drops values with bit 0x80 set (such as 0xBEA3) and the
/// 0xFF5157xx pen/touch signature is classified as pen/touch.
/// Zero is what physical events and mainstream clickers carry,
/// and it passes every known filter.
pub const INJECT_STAMP: usize = 0;

/// Windows modifier bits, matching MOD_* in Win32.
pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;

/// What the binding triggers on: a keyboard key or a mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Key(u32), // virtual-key code
    Mouse(ClickButton),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyBinding {
    pub modifiers: u32, // MOD_* without NOREPEAT
    pub trigger: Trigger,
}

impl HotkeyBinding {
    pub fn key(modifiers: u32, vk: u32) -> Self {
        Self {
            modifiers,
            trigger: Trigger::Key(vk),
        }
    }

    /// Parse "F9", "Ctrl+Shift+F12", "Mouse5", "Mouse 5", "Ctrl+Mouse4".
    /// Accepts spaces around '+' and inside "Mouse 5".
    pub fn parse(s: &str) -> Option<HotkeyBinding> {
        let mut modifiers = 0u32;
        let mut trigger: Option<Trigger> = None;
        for raw in s.split('+') {
            // "Mouse 5" -> "mouse5"; "Ctrl" stays "ctrl".
            let p: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
            let lower = p.to_ascii_lowercase();
            match lower.as_str() {
                "ctrl" | "control" | "shift" | "alt" | "win" | "windows" | "super" | "meta" => {
                    let bit = match lower.as_str() {
                        "ctrl" | "control" => MOD_CONTROL,
                        "shift" => MOD_SHIFT,
                        "alt" => MOD_ALT,
                        _ => MOD_WIN,
                    };
                    // A modifier AFTER the trigger ("F9+Ctrl") is a
                    // malformed binding, not a valid one — accepting
                    // it silently reorders the user's config on the
                    // next save (format() writes modifiers first).
                    // A repeated modifier ("Ctrl+Control+F9") is
                    // malformed the same way: deduplicating it
                    // silently rewrites the config on the next save.
                    if trigger.is_some() || modifiers & bit != 0 {
                        return None;
                    }
                    modifiers |= bit;
                }
                // An empty segment ("F9+", "++F9", "Ctrl++F9", "")
                // is malformed — ignoring it would let a typo in a
                // hand-edited config silently become a different
                // binding. Reject it; the caller falls back visibly.
                "" => return None,
                _ => {
                    if trigger.is_some() {
                        return None; // two triggers
                    }
                    // An unknown segment ("NotAKey+F9") is
                    // malformed, not skippable: leaving
                    // `trigger` as None here let a later valid
                    // segment silently become the binding and
                    // dropped the typo, the same silent-reorder
                    // the empty-segment rejection above prevents.
                    trigger = Some(parse_trigger(&lower)?);
                }
            }
        }
        trigger.map(|trigger| HotkeyBinding { modifiers, trigger })
    }

    /// Canonical storage form for TOML: "Mouse5", "Ctrl+Mouse5",
    /// "F9", "Ctrl+Shift+F12". Kept for the round-trip tests; the
    /// config stores the trigger as a typed value instead.
    #[cfg(test)]
    pub fn format(&self) -> String {
        let mut parts = self.modifier_parts();
        parts.push(match self.trigger {
            Trigger::Key(vk) => vk_to_name(vk),
            Trigger::Mouse(b) => mouse_button_name(b),
        });
        parts.join("+")
    }

    fn modifier_parts(&self) -> Vec<String> {
        [
            (MOD_CONTROL, "Ctrl"),
            (MOD_SHIFT, "Shift"),
            (MOD_ALT, "Alt"),
            (MOD_WIN, "Win"),
        ]
        .iter()
        .filter(|(bit, _)| self.modifiers & bit != 0)
        .map(|(_, name)| name.to_string())
        .collect()
    }

    /// Plain-words display form for the UI: "Mouse 5",
    /// "Ctrl + Mouse 4", "F9", "Ctrl + Shift + F12".
    pub fn display(&self) -> String {
        let mut parts = self.modifier_parts();
        parts.push(match self.trigger {
            Trigger::Key(vk) => vk_to_name(vk),
            Trigger::Mouse(b) => mouse_button_display(b),
        });
        parts.join(" + ")
    }
}

/// "Mouse5" in TOML, "Mouse 5" on screen.
#[cfg(test)]
pub fn mouse_button_name(b: ClickButton) -> String {
    match b {
        ClickButton::Left => "Mouse1".to_string(),
        ClickButton::Right => "Mouse2".to_string(),
        ClickButton::Middle => "Mouse3".to_string(),
        ClickButton::X1 => "Mouse4".to_string(),
        ClickButton::X2 => "Mouse5".to_string(),
    }
}

pub fn mouse_button_display(b: ClickButton) -> String {
    match b {
        ClickButton::Left => "Mouse 1 (Left)".to_string(),
        ClickButton::Right => "Mouse 2 (Right)".to_string(),
        ClickButton::Middle => "Mouse 3 (Middle)".to_string(),
        ClickButton::X1 => "Mouse 4".to_string(),
        ClickButton::X2 => "Mouse 5".to_string(),
    }
}

/// Virtual-key code for a mouse button (for GetAsyncKeyState).
pub fn mouse_button_vk(b: ClickButton) -> i32 {
    match b {
        ClickButton::Left => 0x01,
        ClickButton::Right => 0x02,
        ClickButton::Middle => 0x04,
        ClickButton::X1 => 0x05,
        ClickButton::X2 => 0x06,
    }
}

/// True while a live run moves the cursor itself: a mouse
/// target in Spot / Area / Route mode. The hook watchdog's
/// own-activity probe must not count that movement as the
/// user working the mouse, or typing during a long-interval
/// run false-reinstalls the healthy mouse hook.
#[cfg_attr(not(windows), allow(dead_code))]
fn engine_moves_cursor(running: bool, target: Option<PressTarget>, mode: PositionMode) -> bool {
    running && matches!(target, Some(PressTarget::Mouse(_))) && mode != PositionMode::Cursor
}

/// True when an async-down reading is the engine's own
/// injected press, not the user: the current click target
/// while a run is live. The watchdog's own-activity probes
/// skip it, or a long press hold false-reinstalls the
/// healthy hook for that device.
#[cfg_attr(not(windows), allow(dead_code))]
fn activity_is_own_press(running: bool, target: Option<PressTarget>, pressed: PressTarget) -> bool {
    running && target == Some(pressed)
}

/// Watchdog reinstall decision for one 1 s tick. Own-device
/// activity is latched by a fast sampler between ticks (see
/// `run_hook_loop`), so `activity_age_ms` is the age of the
/// last latched activity, not of a held state sampled only
/// at the tick — a brief trigger tap between ticks used to
/// leave no trace and a dead hook was never reinstalled.
#[cfg_attr(not(windows), allow(dead_code))]
fn watchdog_should_reinstall(unseen_ms: i32, activity_age_ms: u64, reinstall_age_ms: u64) -> bool {
    unseen_ms > 2000 && activity_age_ms < 3000 && reinstall_age_ms > 5000
}

/// Consecutive reinstall failures after which the watchdog
/// gives up on the hook and returns false, so the caller
/// starts its polling fallback instead of retrying a hook
/// that will not install for the rest of the session.
#[cfg_attr(not(windows), allow(dead_code))]
const HOOK_REINSTALL_GIVE_UP: u32 = 3;

#[cfg_attr(not(windows), allow(dead_code))]
fn hook_reinstall_give_up(consecutive_failures: u32) -> bool {
    consecutive_failures >= HOOK_REINSTALL_GIVE_UP
}

/// Startup warning for a hook that fell back to polling.
/// Names the fallback's real limitation (see the poll
/// loops): with no hook, a trigger that is also the click
/// target cannot be told apart from the app's own presses.
#[cfg_attr(not(windows), allow(dead_code))]
fn hook_fallback_warning(name: &str) -> String {
    format!(
        "The {name} hook could not start, so Klick is polling instead — \
         a Hold or Toggle trigger that is also the click target may not \
         stop the run; use Ctrl + Shift + F12 or the tray. Restart Klick."
    )
}

/// What the auto-switch watcher may do on a ToNamed tick:
/// never touch the disk while a run is live (the edge stays
/// pending), and back off after a missing profile instead of
/// re-reading the disk twice a second. The applying tick
/// always loads fresh: a copy cached while a run blocked the
/// edge went stale when the profile was edited or deleted
/// during that run, and the stale copy is what loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
enum AutoSwitchLoad {
    SkipRunning,
    Load,
    SkipMissingBackoff,
}

#[cfg_attr(not(windows), allow(dead_code))]
fn auto_switch_load(running: bool, missing_backoff: bool) -> AutoSwitchLoad {
    if running {
        AutoSwitchLoad::SkipRunning
    } else if missing_backoff {
        AutoSwitchLoad::SkipMissingBackoff
    } else {
        AutoSwitchLoad::Load
    }
}

// ---------------------------------------------------------------------------
// PHYSICAL HELD STATE — what Hold mode reads.
//
// Hold mode holds the PRESS TARGET itself (a mouse button or
// a keyboard key). The held state is tracked by the low-level
// hooks from PHYSICAL events only (injected events are dropped
// in the hooks), so the app's own injected presses can never fake
// or clear it, for keys as well as mouse buttons:
// `GetAsyncKeyState` reads the async table, which an injected
// key-up would clear mid-hold.
// ---------------------------------------------------------------------------

use std::sync::atomic::AtomicBool;

static HELD_MOUSE: [AtomicBool; 5] = [
    AtomicBool::new(false),
    AtomicBool::new(false),
    AtomicBool::new(false),
    AtomicBool::new(false),
    AtomicBool::new(false),
];

fn mouse_index(b: ClickButton) -> usize {
    match b {
        ClickButton::Left => 0,
        ClickButton::Right => 1,
        ClickButton::Middle => 2,
        ClickButton::X1 => 3,
        ClickButton::X2 => 4,
    }
}

/// Record a PHYSICAL mouse-button down/up (hooks only).
pub fn set_held_mouse(button: ClickButton, down: bool) {
    HELD_MOUSE[mouse_index(button)].store(down, std::sync::atomic::Ordering::SeqCst);
}

/// Is this mouse button physically held, per the hook?
pub fn is_held_mouse(button: ClickButton) -> bool {
    HELD_MOUSE[mouse_index(button)].load(std::sync::atomic::Ordering::SeqCst)
}

static HELD_KEYS: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];

/// Record a PHYSICAL key down/up (keyboard hook only).
pub fn set_held_key(vk: u32, down: bool) {
    if let Some(slot) = HELD_KEYS.get(vk as usize) {
        slot.store(down, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Is this key physically held, per the keyboard hook?
pub fn is_held_key(vk: u32) -> bool {
    HELD_KEYS
        .get(vk as usize)
        .is_some_and(|slot| slot.load(std::sync::atomic::Ordering::SeqCst))
}

/// True while a capture or Pick flow is armed. While it is, a
/// press of the current trigger must NOT start/stop a run —
/// the press belongs to the capture, not the trigger.
static CAPTURE_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// ---------------------------------------------------------------------------
// FOREGROUND AUTO-SWITCH (opt-in): does the app in front match
// the user's chosen name, and is a switch due? Pure logic so
// the rules are unit-tested on any host; only the watcher
// thread touches Win32.
// ---------------------------------------------------------------------------

/// Which side of a switch decision this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchAction {
    /// The named app just came to the front: load its profile.
    ToNamed,
    /// The named app went away: restore the main profile.
    FromNamed,
    /// Nothing to do this tick.
    None,
}

/// The switch decision for one watcher tick. `named_now` is
/// the raw "does the foreground title match" reading; `front_before`
/// is the latch from the previous tick. A rising edge asks for
/// ToNamed, a falling edge for FromNamed; steady states ask
/// for nothing, so a switch happens exactly once per edge.
pub fn auto_switch_action(
    enabled: bool,
    configured: &str,
    named_now: bool,
    front_before: bool,
) -> (SwitchAction, bool) {
    let named_now = enabled && !configured.trim().is_empty() && named_now;
    let action = if named_now && !front_before {
        SwitchAction::ToNamed
    } else if !named_now && front_before {
        SwitchAction::FromNamed
    } else {
        SwitchAction::None
    };
    (action, named_now)
}

/// Case-insensitive substring match of a window title against
/// a configured profile trigger name.
pub fn title_matches(title: &str, configured: &str) -> bool {
    // Whitespace spelling must not matter: titles carry NBSP /
    // tabs / double spaces, the name is typed with single
    // spaces, and exact contains never matched. Collapse every
    // whitespace run to one space on both sides. Invisible
    // format chars must not matter either: the configured name
    // is stripped of them at load, so a title carrying one
    // (copied / web-set titles do) would never match. Same set
    // the config strips; ZWNJ/ZWJ and variation selectors stay
    // — real titles (Persian, emoji) need them.
    fn fold(s: &str) -> String {
        s.chars()
            .filter(|c| {
                !matches!(
                    c,
                    '\u{00ad}' | '\u{034f}' | '\u{061c}' | '\u{115f}' | '\u{1160}'
                        | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
                        | '\u{2800}' | '\u{3164}' | '\u{ffa0}'
                        | '\u{200b}' | '\u{200e}' | '\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}'
                        | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0001}'
                        | '\u{e0020}'..='\u{e007f}'
                )
            })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    }
    let name = fold(configured);
    !name.is_empty() && fold(title).contains(&name)
}

pub fn set_capture_active(active: bool) {
    CAPTURE_ACTIVE.store(active, std::sync::atomic::Ordering::SeqCst);
}

pub fn capture_active() -> bool {
    CAPTURE_ACTIVE.load(std::sync::atomic::Ordering::SeqCst)
}

/// True while a point-pick countdown is armed. The pick owns
/// input the same way a capture does: the trigger must not
/// start a run mid-pick (the pick would then land into the
/// live profile mid-run).
static PICK_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_pick_active(active: bool) {
    PICK_ACTIVE.store(active, std::sync::atomic::Ordering::SeqCst);
}

/// Either input-owning flow is armed: presses belong to it,
/// never to the trigger.
pub fn input_gate_active() -> bool {
    capture_active() || PICK_ACTIVE.load(std::sync::atomic::Ordering::SeqCst)
}

/// Test-pad rect in screen coords (x0, y0, x1, y1), published
/// by the UI each frame. A Left-click Hold trigger may start
/// over the pad (that is its documented use) but not over the
/// app's other controls, where the release-click would race
/// the control it landed on.
static PAD_RECT: [std::sync::atomic::AtomicI32; 4] = [
    std::sync::atomic::AtomicI32::new(0),
    std::sync::atomic::AtomicI32::new(0),
    std::sync::atomic::AtomicI32::new(0),
    std::sync::atomic::AtomicI32::new(0),
];

/// The pad rect as integer screen bounds (x0, y0, x1, y1),
/// x1/y1 exclusive — the form `point_in_pad` tests against.
/// At non-100% scaling the rect is fractional, and an integer
/// cursor point is inside iff left <= x < right, so BOTH
/// bounds are the ceiling of their edge. Truncating expanded
/// the pad 1 px left/up (a Left Hold press could start over
/// the control beside it) and shrank it 1 px right/down.
fn pad_bounds_px(rect: egui::Rect) -> [i32; 4] {
    [
        rect.left().ceil() as i32,
        rect.top().ceil() as i32,
        rect.right().ceil() as i32,
        rect.bottom().ceil() as i32,
    ]
}

pub fn set_pad_rect(rect: egui::Rect) {
    use std::sync::atomic::Ordering::Relaxed;
    for (slot, bound) in PAD_RECT.iter().zip(pad_bounds_px(rect)) {
        slot.store(bound, Relaxed);
    }
}

/// Forget the pad rect (other tab showing, window hidden): a
/// stale rect must not let a Left Hold press start over the
/// app's own controls where the pad used to be.
pub fn clear_pad_rect() {
    use std::sync::atomic::Ordering::Relaxed;
    for slot in &PAD_RECT {
        slot.store(0, Relaxed);
    }
}

/// One key press recorded for a capture, stamped at press
/// time with whether it WAS the emergency chord. Sampling
/// the modifiers when the UI polls the slot is too late: a
/// fast Ctrl+Shift+F12 released before the poll read as a
/// plain F12 and answered the capture. The stamp is
/// emergency-only — a plain F12 press stamps `false` and
/// still answers a trigger capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedKeyPress {
    pub vk: u32,
    pub emergency_chord: bool,
}

/// Must this captured key be refused as a capture answer
/// because it is the emergency chord? The press-time stamp
/// decides; modifiers still held at poll time are the
/// fallback for a press a path recorded without a stamp.
pub fn capture_is_emergency_chord(press: CapturedKeyPress, modifiers_held_now: bool) -> bool {
    press.vk == 0x7B && (press.emergency_chord || modifiers_held_now)
}

/// Ctrl+Shift held right now, from the hook-maintained key
/// latches (global, so this works while Klick is unfocused,
/// unlike egui's modifier state).
pub fn emergency_modifiers_held() -> bool {
    let ctrl = [0x11, 0xA2, 0xA3].iter().any(|&k| is_held_key(k));
    let shift = [0x10, 0xA0, 0xA1].iter().any(|&k| is_held_key(k));
    ctrl && shift
}

pub fn point_in_pad(pt: Option<(i32, i32)>) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let Some((x, y)) = pt else { return false };
    x >= PAD_RECT[0].load(Relaxed)
        && x < PAD_RECT[2].load(Relaxed)
        && y >= PAD_RECT[1].load(Relaxed)
        && y < PAD_RECT[3].load(Relaxed)
}

/// A press target as a small code the hooks can compare
/// without a lock: 1..=5 for a mouse button, 0x100 + vk for a
/// key, 0 = none.
pub(crate) fn press_target_code(t: &crate::config::PressTarget) -> u32 {
    match t {
        crate::config::PressTarget::Mouse(b) => match b {
            ClickButton::Left => 1,
            ClickButton::Right => 2,
            ClickButton::Middle => 3,
            ClickButton::X1 => 4,
            ClickButton::X2 => 5,
        },
        crate::config::PressTarget::Key { key } => 0x100 + *key,
    }
}

// ---- The authoritative swallowed-press stamp ----
//
// When the trigger is not the click target, the trigger
// thread owns the press: it re-derives "was this press
// swallowed?" by sampling capture/emergency state up to 2 ms
// AFTER the hook saw the press. That sample can lie — a
// capture that disarmed in between, or modifiers released in
// between, turns an emergency-chord / capture press into a
// run start. So the hook (and the poll fallbacks) stamp every
// swallowed press here, at press time, and the trigger thread
// consults the stamp on its pressed edge. Sampling stays as
// the fallback for a press the async table saw first.

/// How long a swallowed stamp stays authoritative. The
/// trigger thread polls every 2 ms, so this is generous; a
/// genuine release-and-repress inside the window being
/// swallowed is the safe direction.
pub(crate) const SWALLOWED_STAMP_WINDOW_MS: u64 = 100;

/// Packed stamp: target code in the high 32 bits, the low 32
/// bits of monotonic_ms in the low half. 0 = no stamp.
static SWALLOWED_PRESS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn pack_swallowed_stamp(code: u32, now_ms: u64) -> u64 {
    ((code as u64) << 32) | (now_ms as u32 as u64)
}

pub(crate) fn swallowed_stamp_matches(packed: u64, code: u32, now_ms: u64, window_ms: u64) -> bool {
    if packed == 0 || (packed >> 32) as u32 != code {
        return false;
    }
    let stamped = packed as u32;
    (now_ms as u32).wrapping_sub(stamped) <= window_ms as u32
}

/// Stamp a press that was swallowed at press time (capture
/// answer or emergency chord).
pub(crate) fn stamp_swallowed_press(pressed: &crate::config::PressTarget, now_ms: u64) {
    SWALLOWED_PRESS.store(
        pack_swallowed_stamp(press_target_code(pressed), now_ms),
        std::sync::atomic::Ordering::SeqCst,
    );
}

/// Consume the stamp if it names `pressed` and is still
/// fresh. Consuming matters: a later genuine press inside
/// the window must not be swallowed by a stamp that already
/// did its job.
pub(crate) fn take_swallowed_stamp(pressed: &crate::config::PressTarget, now_ms: u64) -> bool {
    let code = press_target_code(pressed);
    loop {
        let packed = SWALLOWED_PRESS.load(std::sync::atomic::Ordering::SeqCst);
        if !swallowed_stamp_matches(packed, code, now_ms, SWALLOWED_STAMP_WINDOW_MS) {
            return false;
        }
        if SWALLOWED_PRESS
            .compare_exchange(
                packed,
                0,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .is_ok()
        {
            return true;
        }
    }
}

// ---- Escape presses, for flows that must cancel without
// window focus (the pick countdown). egui only sees Escape
// while Klick's window is focused, but the user hovers the
// target spot in another app during the countdown. The
// keyboard hook (and its poll fallback) stamp physical
// Escape presses here; the UI clears at pick start and polls
// during the countdown.

static ESCAPE_PRESS_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn note_escape_press() {
    ESCAPE_PRESS_MS.store(monotonic_ms().max(1), std::sync::atomic::Ordering::SeqCst);
}

/// Drop any Escape press recorded before now (call when a
/// pick/capture flow arms, so a stale press cannot cancel it).
pub fn clear_escape_press() {
    ESCAPE_PRESS_MS.store(0, std::sync::atomic::Ordering::SeqCst);
}

/// Drain a physical Escape press recorded since the last
/// clear/poll, wherever focus was when it happened.
pub fn poll_escape_press() -> bool {
    ESCAPE_PRESS_MS.swap(0, std::sync::atomic::Ordering::SeqCst) != 0
}

/// True while a text field in the app's own window has keyboard
/// focus. A keyboard trigger typed into one of the app's number
/// fields (trigger "5", typing 50 CPS) must not start a run; while a
/// field is focused, the key belongs to the field.
static UI_TEXT_FOCUS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_ui_text_focus(active: bool) {
    UI_TEXT_FOCUS.store(active, std::sync::atomic::Ordering::SeqCst);
}

#[cfg_attr(not(windows), allow(dead_code))]
fn ui_text_focus() -> bool {
    UI_TEXT_FOCUS.load(std::sync::atomic::Ordering::SeqCst)
}

/// Is the given button/key physically held right now? This is Hold
/// mode's one signal.
pub fn target_down(target: &crate::config::PressTarget) -> bool {
    match target {
        crate::config::PressTarget::Mouse(b) => is_held_mouse(*b),
        crate::config::PressTarget::Key { key } => is_held_key(*key),
    }
}

// ---------------------------------------------------------------------------
// THE EMERGENCY STOP (fixed). The trigger is user-chosen and
// rides the hooks (it can be a mouse button, which
// RegisterHotKey cannot do); the emergency stop stays a fixed
// keyboard chord on RegisterHotKey, so it works even if a hook
// fails to install.
// ---------------------------------------------------------------------------

/// Emergency stop key (fixed).
pub const EMERGENCY_KEY: &str = "Ctrl+Shift+F12";

/// The fixed emergency-stop binding, parsed once and cached:
/// this runs on the hook thread for every key press, so it
/// must not re-parse the string each time.
pub fn emergency_binding() -> HotkeyBinding {
    static BINDING: std::sync::OnceLock<HotkeyBinding> = std::sync::OnceLock::new();
    *BINDING.get_or_init(|| HotkeyBinding::parse(EMERGENCY_KEY).expect("fixed binding parses"))
}

fn parse_trigger(lower: &str) -> Option<Trigger> {
    if let Some(rest) = lower.strip_prefix("mouse") {
        let n: u32 = rest.parse().ok()?;
        return Some(Trigger::Mouse(match n {
            1 => ClickButton::Left,
            2 => ClickButton::Right,
            3 => ClickButton::Middle,
            4 => ClickButton::X1,
            5 => ClickButton::X2,
            _ => return None,
        }));
    }
    // "x1"/"x2" also accepted for the side buttons.
    match lower {
        "x1" => return Some(Trigger::Mouse(ClickButton::X1)),
        "x2" => return Some(Trigger::Mouse(ClickButton::X2)),
        _ => {}
    }
    name_to_vk(lower).map(Trigger::Key)
}

/// The key-name table: (parse name, display name,
/// VK). Both directions read THIS table, so every key here
/// round-trips through parsing and display alike.
static KEY_NAMES: &[(&str, &str, u32)] = &[
    ("space", "Space", 0x20),
    ("enter", "Enter", 0x0D),
    ("escape", "Escape", 0x1B),
    ("tab", "Tab", 0x09),
    ("backspace", "Backspace", 0x08),
    ("insert", "Insert", 0x2D),
    ("delete", "Delete", 0x2E),
    ("home", "Home", 0x24),
    ("end", "End", 0x23),
    ("pageup", "PageUp", 0x21),
    ("pagedown", "PageDown", 0x22),
    ("up", "Up", 0x26),
    ("down", "Down", 0x28),
    ("left", "Left", 0x25),
    ("right", "Right", 0x27),
    ("capslock", "CapsLock", 0x14),
    ("numlock", "NumLock", 0x90),
    ("scrolllock", "ScrollLock", 0x91),
    ("pause", "Pause", 0x13),
    ("printscreen", "PrintScreen", 0x2C),
    ("multiply", "Multiply", 0x6A),
    ("add", "Add", 0x6B),
    ("subtract", "Subtract", 0x6D),
    ("decimal", "Decimal", 0x6E),
    ("divide", "Divide", 0x6F),
    // Capturable keys on real keyboards: without names the
    // UI showed raw codes ("VK0xAD") for a captured volume /
    // media / browser / Menu key.
    ("help", "Help", 0x2F),
    ("menu", "Menu", 0x5D),
    ("sleep", "Sleep", 0x5F),
    ("browserback", "BrowserBack", 0xA6),
    ("browserforward", "BrowserForward", 0xA7),
    ("browserrefresh", "BrowserRefresh", 0xA8),
    ("browserstop", "BrowserStop", 0xA9),
    ("browsersearch", "BrowserSearch", 0xAA),
    ("browserfavorites", "BrowserFavorites", 0xAB),
    ("browserhome", "BrowserHome", 0xAC),
    ("volumemute", "VolumeMute", 0xAD),
    ("volumedown", "VolumeDown", 0xAE),
    ("volumeup", "VolumeUp", 0xAF),
    ("medianext", "MediaNext", 0xB0),
    ("mediaprev", "MediaPrev", 0xB1),
    ("mediastop", "MediaStop", 0xB2),
    ("mediaplaypause", "MediaPlayPause", 0xB3),
    ("launchmail", "LaunchMail", 0xB4),
    ("launchmedia", "LaunchMedia", 0xB5),
    ("launchapp1", "LaunchApp1", 0xB6),
    ("launchapp2", "LaunchApp2", 0xB7),
    // Numpad Clear (5 with NumLock off) / Separator and the
    // ISO extra key beside left Shift (OEM102).
    ("clear", "Clear", 0x0C),
    ("separator", "Separator", 0x6C),
    ("oem102", "OEM102", 0xE2),
    // IME keys (JP/KR keyboards; Kana == Hangul, Kanji ==
    // Hanja, the aliases below) and Select/Print/Execute.
    ("kana", "Kana", 0x15),
    ("imeon", "IMEOn", 0x16),
    ("junja", "Junja", 0x17),
    ("final", "Final", 0x18),
    ("kanji", "Kanji", 0x19),
    ("imeoff", "IMEOff", 0x1A),
    ("convert", "Convert", 0x1C),
    ("nonconvert", "NonConvert", 0x1D),
    ("accept", "Accept", 0x1E),
    ("modechange", "ModeChange", 0x1F),
    ("select", "Select", 0x29),
    ("print", "Print", 0x2A),
    ("execute", "Execute", 0x2B),
    // Cancel (Ctrl+Break), the ABNT keys on Brazilian
    // keyboards, and OEM8.
    ("cancel", "Cancel", 0x03),
    ("abntc1", "ABNTC1", 0xC1),
    ("abntc2", "ABNTC2", 0xC2),
    ("oem8", "OEM8", 0xDF),
    ("`", "`", 0xC0),
    ("-", "-", 0xBD),
    ("=", "=", 0xBB),
    ("[", "[", 0xDB),
    ("]", "]", 0xDD),
    ("\\", "\\", 0xDC),
    (";", ";", 0xBA),
    ("'", "'", 0xDE),
    (",", ",", 0xBC),
    (".", ".", 0xBE),
    ("/", "/", 0xBF),
];

/// Extra spellings the parser accepts (never display names).
static KEY_ALIASES: &[(&str, u32)] = &[
    ("return", 0x0D),
    // Keycap labels: "Spacebar" for Space, "SysRq" for
    // PrintScreen (the other legend on that key).
    ("spacebar", 0x20),
    ("sysrq", 0x2C),
    // Arrow keys: display Up/Down/Left/Right, spelled
    // ArrowUp etc. in every key list people copy from.
    ("arrowup", 0x26),
    ("arrowdown", 0x28),
    ("arrowleft", 0x25),
    ("arrowright", 0x27),
    // Menu key: VK_APPS in every VK table, ContextMenu in
    // DOM key lists; display stays Menu.
    ("apps", 0x5D),
    ("contextmenu", 0x5D),
    // VK-table names whose display differs: VK_BACK,
    // VK_PRIOR/VK_NEXT, VK_CAPITAL, VK_SCROLL, VK_SNAPSHOT.
    ("back", 0x08),
    ("prior", 0x21),
    ("next", 0x22),
    ("capital", 0x14),
    ("scroll", 0x91),
    ("snapshot", 0x2C),
    // DOM names for the volume/media keys; display stays
    // Volume*/MediaNext/MediaPrev.
    ("audiovolumemute", 0xAD),
    ("audiovolumedown", 0xAE),
    ("audiovolumeup", 0xAF),
    ("mediatracknext", 0xB0),
    ("mediatrackprevious", 0xB1),
    // DOM spells the launch keys out in full; display
    // stays LaunchApp1/2, LaunchMedia.
    ("launchapplication1", 0xB6),
    ("launchapplication2", 0xB7),
    ("launchmediaplayer", 0xB5),
    ("esc", 0x1B),
    ("ins", 0x2D),
    ("del", 0x2E),
    ("pgup", 0x21),
    ("pgdn", 0x22),
    ("prtsc", 0x2C),
    ("tilde", 0xC0),
    ("minus", 0xBD),
    ("equals", 0xBB),
    ("hangul", 0x15),
    ("hanja", 0x19),
    // The OEM punctuation keys by their VK names, like
    // OEM8/OEM102 above; display stays the glyph itself.
    ("oem1", 0xBA),
    ("oem2", 0xBF),
    ("oem3", 0xC0),
    ("oem4", 0xDB),
    ("oem5", 0xDC),
    ("oem6", 0xDD),
    ("oem7", 0xDE),
    ("oemplus", 0xBB),
    ("oemcomma", 0xBC),
    ("oemminus", 0xBD),
    ("oemperiod", 0xBE),
];

/// Virtual-key code for a single key name (lowercase, no spaces).
pub fn name_to_vk(name: &str) -> Option<u32> {
    let n = name.trim();
    // Round-trip for any VK that has no friendly name: `vk_to_name`
    // stores it as "VK0xE8" and this parses it back, so a captured
    // key outside the name table still works after a restart.
    if let Some(hex) = n.strip_prefix("VK").or_else(|| n.strip_prefix("vk")) {
        let hex = hex.strip_prefix("0x").or_else(|| hex.strip_prefix("0X"))?;
        // 0 is not a key (config clamp resets it to the
        // default); only real VK codes round-trip.
        return u32::from_str_radix(hex, 16)
            .ok()
            .filter(|&vk| (1..=0xFF).contains(&vk));
    }
    // F1..F24
    if n.len() > 1 && n.starts_with('f') {
        if let Ok(num) = n[1..].parse::<u32>() {
            if (1..=24).contains(&num) {
                return Some(0x70 + num - 1);
            }
        }
    }
    if n.len() == 1 {
        let c = n.chars().next().unwrap();
        if c.is_ascii_alphabetic() {
            return Some(c.to_ascii_uppercase() as u32);
        }
        if c.is_ascii_digit() {
            return Some(c as u32);
        }
    }
    // Numpad digits: display Num0..Num9, but VK_NUMPAD0..9
    // is the name every VK table gives them, so "NumPad5"
    // typed in config is the same hand edit. NumLock falls
    // through to the name table below.
    if let Some(rest) = n.strip_prefix("numpad").or_else(|| n.strip_prefix("num")) {
        if let Ok(d) = rest.parse::<u32>() {
            if d <= 9 {
                return Some(0x60 + d);
            }
        }
    }
    KEY_NAMES
        .iter()
        .find(|(name, _, _)| *name == n)
        .map(|(_, _, vk)| *vk)
        .or_else(|| {
            KEY_ALIASES
                .iter()
                .find(|(name, _)| *name == n)
                .map(|(_, vk)| *vk)
        })
}

/// Key name for a virtual-key code.
pub fn vk_to_name(vk: u32) -> String {
    match vk {
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        _ => KEY_NAMES
            .iter()
            .find(|(_, _, v)| *v == vk)
            .map(|(_, display, _)| display.to_string())
            .unwrap_or_else(|| format!("VK{:#X}", vk)),
    }
}

// ---------------------------------------------------------------------------
// Windows implementation: RegisterHotKey threads + mouse hook / poll thread.
// ---------------------------------------------------------------------------

/// Milliseconds since the app started (monotonic).
pub fn monotonic_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// The hotkey's state, worked out from two independent sources:
/// the low-level hook's latch, and Windows' live key table
/// read every 2 ms by the trigger thread.
///
/// * Down when EITHER source says down. The hook usually reports a
///   press first; the key table still works when the hook is slow,
///   blocked, or was removed by Windows.
/// * A latch the key table contradicts is a release the hook missed,
///   but only once the table has shown this press down and then up
///   for 150 ms in a row (right after a press the table lags the hook,
///   and if the table never shows the button at all, the hook alone is
///   trusted).
#[derive(Debug, Default, Clone, Copy)]
pub struct TriggerTracker {
    pub down: bool,
    async_seen: bool,
    up_since: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackOut {
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
    /// The hook latch is stale (missed release): clear it.
    pub clear_latch: bool,
}

impl TriggerTracker {
    /// Start tracking from the current state without reporting an edge
    /// (a hotkey still held right after setting it is not a press).
    pub fn starting(latch: bool, async_down: bool) -> Self {
        Self {
            down: latch || async_down,
            async_seen: async_down,
            up_since: 0,
        }
    }

    pub fn update(&mut self, latch: bool, async_down: bool, now_ms: u64) -> TrackOut {
        let now = now_ms.max(1);
        let mut clear_latch = false;
        let down = if async_down {
            self.async_seen = true;
            self.up_since = 0;
            true
        } else if latch {
            if !self.async_seen {
                // The table has not caught up yet (or never shows this
                // button): the hook is the only witness.
                true
            } else {
                if self.up_since == 0 {
                    self.up_since = now;
                }
                if now.saturating_sub(self.up_since) >= 150 {
                    clear_latch = true;
                    false
                } else {
                    true
                }
            }
        } else {
            false
        };
        if !down {
            self.async_seen = false;
            self.up_since = 0;
        }
        let out = TrackOut {
            down,
            pressed: down && !self.down,
            released: !down && self.down,
            clear_latch,
        };
        self.down = down;
        out
    }
}

// ---- Diagnostics (Settings > Input check, and the log) ----

pub static MOUSE_HOOK_EVENTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static KEY_HOOK_EVENTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// monotonic_ms of the last hotkey press, 0 = none yet.
pub static LAST_PRESS_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// What the last hotkey press did (`PressOutcome as u8`).
pub static LAST_PRESS_OUTCOME: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Is the hotkey held right now (as the trigger thread sees it)?
pub static TRIGGER_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PressOutcome {
    None = 0,
    Started = 1,
    Stopped = 2,
    WhileCapturing = 3,
    Emergency = 4,
    OverOwnWindow = 5,
    InTextField = 6,
    AlreadyRunning = 7,
    /// The press raced another transition and flipped nothing.
    NoChange = 8,
}

impl PressOutcome {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Started,
            2 => Self::Stopped,
            3 => Self::WhileCapturing,
            4 => Self::Emergency,
            5 => Self::OverOwnWindow,
            6 => Self::InTextField,
            7 => Self::AlreadyRunning,
            8 => Self::NoChange,
            _ => Self::None,
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Self::None => "no press yet",
            Self::Started => "started clicking",
            Self::Stopped => "stopped clicking",
            Self::WhileCapturing => "ignored, the app was waiting for a new key",
            Self::Emergency => "ignored, emergency stop chord",
            Self::OverOwnWindow => "ignored, Left click over Klick",
            Self::InTextField => "ignored, typing in a Klick field",
            Self::AlreadyRunning => "already clicking",
            Self::NoChange => "no change, the run state had just changed",
        }
    }
}

/// May an ignored press be written to the diag log now?
/// `last_logged` is the outcome of the last line actually
/// written (`None` before the first). A changed outcome gets
/// a shorter wait than a repeat, but never zero: alternating
/// outcomes (typing in a field, clicking the window, typing…)
/// used to count as "changed" every time and bypass the
/// rate limit entirely, one file write per press.
#[cfg_attr(not(windows), allow(dead_code))]
fn press_log_due(
    now_ms: u64,
    last_log_ms: u64,
    last_logged: PressOutcome,
    outcome: PressOutcome,
) -> bool {
    if last_logged == PressOutcome::None {
        return true;
    }
    let elapsed = now_ms.saturating_sub(last_log_ms);
    elapsed >= 5_000 || (outcome != last_logged && elapsed >= 1_000)
}

pub fn note_press(outcome: PressOutcome) {
    LAST_PRESS_MS.store(monotonic_ms().max(1), std::sync::atomic::Ordering::Relaxed);
    LAST_PRESS_OUTCOME.store(outcome as u8, std::sync::atomic::Ordering::Relaxed);
    // The Input check card exists to show ignored presses;
    // wake the UI so the first one appears without input.
    crate::state::wake_ui();
    if !matches!(
        outcome,
        PressOutcome::Started
            | PressOutcome::Stopped
            | PressOutcome::AlreadyRunning
            | PressOutcome::NoChange
    ) {
        // Rate-limit: with Left click as trigger every ordinary
        // click on Klick's own UI lands here, and per-keystroke
        // logging drowned the log's diagnostic value.
        use std::sync::atomic::{AtomicU64, AtomicU8, Ordering::Relaxed};
        static LAST_LOG_MS: AtomicU64 = AtomicU64::new(0);
        static LAST_LOG_OUTCOME: AtomicU8 = AtomicU8::new(0);
        let now = monotonic_ms();
        // Only a line actually written updates the gate state:
        // recording a suppressed outcome would make its next
        // press look like a repeat and bury it for the full 5 s.
        let last_logged = PressOutcome::from_u8(LAST_LOG_OUTCOME.load(Relaxed));
        if press_log_due(now, LAST_LOG_MS.load(Relaxed), last_logged, outcome) {
            LAST_LOG_MS.store(now, Relaxed);
            LAST_LOG_OUTCOME.store(outcome as u8, Relaxed);
            crate::diag::log(&format!("Klick: hotkey press {}", outcome.describe()));
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Threading::Sleep;
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
        MOD_NOREPEAT as WIN_MOD_NOREPEAT,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, PeekMessageW, SetWindowsHookExW,
        TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE,
        WH_KEYBOARD_LL, WH_MOUSE_LL, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MBUTTONDOWN, WM_MBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
        WM_XBUTTONDOWN, WM_XBUTTONUP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, WindowFromPoint,
        GA_ROOT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, KillTimer, SetTimer, HHOOK, SM_SWAPBUTTON, WM_TIMER,
    };

    /// The virtual key GetAsyncKeyState reads for a LOGICAL button.
    /// GetAsyncKeyState reports physical buttons, so with the buttons
    /// swapped (left-handed setting) logical Left is VK_RBUTTON.
    fn physical_vk(b: ClickButton) -> i32 {
        // SAFETY: Win32 FFI by value.
        let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
        match (b, swapped) {
            (ClickButton::Left, true) => 0x02,
            (ClickButton::Right, true) => 0x01,
            _ => mouse_button_vk(b),
        }
    }

    /// Is the trigger physically held? The hook's latch is the
    /// source of truth; when the trigger is not also the click target
    /// (so our own injected events cannot touch its async state), the
    /// live async state must agree too. A release the hook missed
    /// (UAC prompt, secure desktop, a hook Windows timed out) then
    /// still stops a Hold run within one check instead of clicking on.
    pub fn trigger_held(
        trigger: &crate::config::PressTarget,
        target: &crate::config::PressTarget,
    ) -> bool {
        if trigger == target {
            // Our own clicks pollute the key table: hook latch only.
            return super::target_down(trigger);
        }
        // The trigger thread tracks it (hook + key table, every 2 ms).
        // Right after a change it may still be on the previous hotkey
        // for up to 50 ms; the hook latch covers that moment.
        if TRACKED_TRIGGER.load(Ordering::Relaxed) == super::press_target_code(trigger) {
            super::TRIGGER_DOWN.load(Ordering::Relaxed)
        } else {
            super::target_down(trigger)
        }
    }

    static TRACKED_TRIGGER: AtomicU32 = AtomicU32::new(0);

    /// The click target as a small code the hooks can read without a
    /// lock: 1..=5 for a mouse button, 0x100 + vk for a key, 0 = none.
    static TARGET_CODE: AtomicU32 = AtomicU32::new(0);

    /// Stamp a swallowed press at press time, so the trigger
    /// thread (which owns trigger != target and would otherwise
    /// re-sample capture/emergency state up to 2 ms late) can
    /// consult the stamp instead of the late sample.
    fn note_swallowed(pressed: crate::config::PressTarget, swallowed: bool) {
        if swallowed {
            super::stamp_swallowed_press(&pressed, super::monotonic_ms());
        }
    }

    /// Tell the hooks which button or key the clicker presses, so they
    /// drop only that one's injected events (our own clicks) and accept
    /// injected events of every other button. Mouse software (Logitech
    /// G Hub, Razer Synapse) sends remapped side buttons as injected
    /// input; dropping only the target's events keeps those remapped
    /// buttons visible as a hotkey.
    pub fn set_click_target(t: &crate::config::PressTarget) {
        TARGET_CODE.store(super::press_target_code(t), Ordering::Relaxed);
    }

    fn is_our_injection(injected: bool, t: crate::config::PressTarget) -> bool {
        // The click target's injected events are ours; so is
        // an injected press the engine latch still owns after
        // a stop (target changed since it went down). The
        // injected flag keeps physical presses — and other
        // apps' remapped buttons — visible either way.
        injected
            && (TARGET_CODE.load(Ordering::Relaxed) == super::press_target_code(&t)
                || crate::engine::injected_suppression().contains(&t))
    }

    fn key_down(vk: i32) -> bool {
        // SAFETY: Win32 FFI call; the arguments are valid for this call.
        unsafe { GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
    }

    // ---- emergency stop (RegisterHotKey thread) ----
    //
    // ONE thread, the textbook pattern: create the thread's
    // message queue, RegisterHotKey with NO window (WM_HOTKEY is
    // posted to the registering thread's queue), then block in
    // GetMessageW. The binding never changes, so registration
    // happens once; a failure (another app owns the chord) is
    // retried every 2 s and reported in Settings. The trigger is
    // NOT here — it can be a mouse button, so it rides the hooks
    // (on_trigger_press below).

    const ID_EMERGENCY: i32 = 2;

    fn register(id: i32, b: &HotkeyBinding) -> bool {
        let Trigger::Key(vk) = b.trigger else {
            return false;
        };
        // SAFETY: Win32 FFI call; the arguments are valid for this call.
        unsafe {
            RegisterHotKey(
                None,
                id,
                HOT_KEY_MODIFIERS(b.modifiers) | WIN_MOD_NOREPEAT,
                vk,
            )
            .is_ok()
        }
    }

    fn emergency_thread(shared: Arc<SharedState>) {
        // SAFETY: Win32 FFI call; the arguments are valid for this call.
        unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        }
        let emergency = super::emergency_binding();
        // Outer loop: a GetMessageW ERROR (-1) must not break
        // the thread — the emergency stop would die silently for
        // the rest of the session. It logs and falls back to
        // re-registering. Only a real WM_QUIT (0) ends the thread.
        'outer: loop {
            loop {
                // Write + wake only when the value changes: a
                // conflict that lasts all day must not wake the
                // UI every retry. The Settings warning may need
                // to appear or clear while the window sits idle,
                // which the change wake covers.
                let set_conflict = |value: Option<String>| {
                    let mut slot = crate::state::lock_write(&shared.hotkey_conflict);
                    if *slot != value {
                        *slot = value;
                        drop(slot);
                        crate::state::wake_ui();
                    }
                };
                if register(ID_EMERGENCY, &emergency) {
                    set_conflict(None);
                    break;
                }
                set_conflict(Some(format!(
                    "{} is used by another app — the emergency stop still works through the keyboard hook.",
                    emergency.display()
                )));
                // SAFETY: Win32 FFI call; the arguments are valid for this call.
                unsafe {
                    Sleep(2000);
                }
            }
            loop {
                // SAFETY: Win32 FFI call; the arguments are valid for this call.
                unsafe {
                    let mut msg = MSG::default();
                    // Raw value: >0 = message, 0 = WM_QUIT, -1 = error.
                    let r = GetMessageW(&mut msg, None, 0, 0).0;
                    if r == 0 {
                        return;
                    }
                    if r < 0 {
                        crate::diag::log(
                            "Klick: emergency-stop message loop error; re-registering the hotkey",
                        );
                        // A message-loop error does NOT
                        // unregister the hotkey — this thread may
                        // still own ID_EMERGENCY, and re-registering
                        // over a live registration can fail and
                        // strand the thread in the retry loop (with
                        // a false conflict warning) while the
                        // existing registration keeps working.
                        // Drop it first; the result is ignored
                        // either way.
                        // SAFETY: Win32 FFI call; the arguments are valid for this call.
                        let _ = UnregisterHotKey(None, ID_EMERGENCY);
                        continue 'outer;
                    }
                    if msg.message == WM_HOTKEY && msg.wParam.0 as i32 == ID_EMERGENCY {
                        shared.emergency_stop();
                    }
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                }
            }
        }
    }

    static HOOK_SHARED: std::sync::OnceLock<Arc<SharedState>> = std::sync::OnceLock::new();

    /// A physical press of the TRIGGER (the trigger
    /// is the button/key the USER works; the click target is what
    /// the app presses — two different settings). Toggle mode: a
    /// tap starts the run, the next tap stops it. Hold mode: the
    /// press starts a run that lasts while the trigger stays held
    /// (the engine watches the held state). Called from both
    /// hooks and both poll fallbacks, physical presses only.
    /// Queue a trigger press for the worker thread. The LL hook
    /// callbacks must do as little as possible before
    /// CallNextHookEx — real work inside the callback (lock
    /// reads, start/stop, stats) delays the system hook chain
    /// and risks Windows silently removing the hook
    /// (LowLevelHooksTimeout). Hooks only RECORD (held state,
    /// capture slot) and queue; the worker decides. The poll
    /// fallbacks run on their own threads and may call
    /// `on_trigger_press` directly.
    /// Is this press the EMERGENCY CHORD itself?
    /// The trigger fires under ANY held keys: no modifier gate
    /// treats a press with Ctrl/Alt/Win/Shift held as a
    /// non-trigger press, because the user often holds Shift
    /// or Ctrl for the app they are using the clicker with. The
    /// ONE press that must never double as a trigger press
    /// is the emergency stop's own chord: if the trigger
    /// were F12, Ctrl+Shift+F12 would stop the run via
    /// RegisterHotKey AND start a new one via the hook in
    /// the same instant. So: the pressed key is the
    /// emergency key AND the held modifiers are EXACTLY the
    /// chord's (RegisterHotKey itself fires only on the
    /// exact combination) — that press is the emergency
    /// stop, nothing else. Sampled at press time.
    fn is_emergency_chord(pressed: crate::config::PressTarget) -> bool {
        let crate::config::PressTarget::Key { key } = pressed else {
            return false;
        };
        let b = super::emergency_binding();
        let super::Trigger::Key(vk) = b.trigger else {
            return false;
        };
        if key != vk {
            return false;
        }
        // The modifiers are read from the OS
        // async state, NOT the hook-maintained latches. The
        // latches can be stale in both directions (a modifier
        // keydown missed before the hooks installed reads as
        // "not the chord" and the chord restarts a run; a
        // missed keyup eats a plain press). The async table
        // is trustworthy for exactly these keys: the app
        // never injects a modifier (capture filters them
        // out), so pollution from the app's own injected
        // events does not apply to them.
        let mut held = 0u32;
        if [0x11, 0xA2, 0xA3].iter().any(|&k| key_down(k)) {
            held |= super::MOD_CONTROL;
        }
        if [0x10, 0xA0, 0xA1].iter().any(|&k| key_down(k)) {
            held |= super::MOD_SHIFT;
        }
        if [0x12, 0xA4, 0xA5].iter().any(|&k| key_down(k)) {
            held |= super::MOD_ALT;
        }
        if [0x5B, 0x5C].iter().any(|&k| key_down(k)) {
            held |= super::MOD_WIN;
        }
        held == b.modifiers
    }

    /// Does this window belong to this process?
    fn is_own_window(hwnd: HWND) -> bool {
        if hwnd.0.is_null() {
            return false;
        }
        // SAFETY: Win32 FFI with a window handle and a valid out-pointer.
        unsafe {
            let root = GetAncestor(hwnd, GA_ROOT);
            let root = if root.0.is_null() { hwnd } else { root };
            let mut pid = 0u32;
            GetWindowThreadProcessId(root, Some(&mut pid));
            pid == std::process::id()
        }
    }

    /// Is the screen point over one of the app's own windows? With
    /// a mouse-button trigger such as Left click, pressing START
    /// would otherwise also be a trigger press: the hook would start
    /// the run on the press and the button stop it on the release.
    fn cursor_pos() -> Option<(i32, i32)> {
        let mut p = POINT::default();
        // SAFETY: Win32 FFI with a valid out-pointer.
        unsafe { GetCursorPos(&mut p) }.ok().map(|()| (p.x, p.y))
    }

    fn point_over_own_window(pt: Option<(i32, i32)>) -> bool {
        let Some((x, y)) = pt.or_else(cursor_pos) else {
            return false;
        };
        // SAFETY: Win32 FFI by value.
        let hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
        is_own_window(hwnd)
    }

    fn own_window_focused() -> bool {
        // SAFETY: Win32 FFI with no arguments.
        is_own_window(unsafe { GetForegroundWindow() })
    }

    /// Why a press was swallowed at press time. Carried with
    /// the press: re-sampling the capture gate when the worker
    /// processes it mislabelled a capture-owned press that
    /// arrived after the capture disarmed as an emergency
    /// chord in the input diagnostic.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Swallowed {
        No,
        Capture,
        Emergency,
    }

    /// (pressed, swallowed reason, typed-into-own-text-field
    /// stamp, press point). The text-field stamp is taken at
    /// press time for the same reason as the capture stamp:
    /// sampling focus when the worker processes the press let
    /// a key typed into a Klick field start a run if focus
    /// left before the worker ran.
    type TriggerMsg = (
        crate::config::PressTarget,
        Swallowed,
        bool,
        Option<(i32, i32)>,
    );

    /// Worker messages: a trigger press, or the emergency
    /// chord itself. The chord rides its own variant because
    /// `on_trigger_press` drops presses that are not the
    /// trigger — with the default Mouse 5 trigger the chord
    /// (F12) never reached any stop path when another app
    /// owned the RegisterHotKey registration, leaving the
    /// emergency stop dead. The hook/poll detection of the
    /// physical chord now stops the run directly;
    /// RegisterHotKey remains as a second, idempotent path.
    enum QueueMsg {
        Press(TriggerMsg),
        Emergency,
    }

    static TRIGGER_QUEUE: std::sync::OnceLock<std::sync::mpsc::Sender<QueueMsg>> =
        std::sync::OnceLock::new();

    /// Start the trigger worker now, at startup — lazily inside
    /// the first hook callback it spawned a thread (and could
    /// log/wake) on the low-level hook thread.
    fn init_trigger_queue() {
        let _ = trigger_queue();
    }

    fn trigger_queue() -> &'static std::sync::mpsc::Sender<QueueMsg> {
        TRIGGER_QUEUE.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<QueueMsg>();
            if std::thread::Builder::new()
                .name("klick-trigger".to_string())
                .spawn(move || {
                    while let Ok(msg) = rx.recv() {
                        match msg {
                            QueueMsg::Emergency => {
                                if let Some(shared) = HOOK_SHARED.get() {
                                    shared.emergency_stop();
                                }
                                super::note_press(super::PressOutcome::Emergency);
                            }
                            QueueMsg::Press((pressed, swallowed, in_text_field, pt)) => {
                                on_trigger_press(pressed, swallowed, in_text_field, pt, false);
                            }
                        }
                    }
                })
                .is_err()
            {
                crate::diag::log("Klick: failed to spawn the trigger worker thread");
                if let Some(shared) = HOOK_SHARED.get() {
                    shared.set_startup_warning(
                        "The hotkey worker could not start — the trigger may not respond. Restart Klick."
                            .to_string(),
                    );
                }
            }
            tx
        })
    }

    fn queue_trigger_press(pressed: crate::config::PressTarget, pt: Option<(i32, i32)>) {
        // The capture state is stamped HERE, at press time:
        // sampling it when the worker PROCESSES the press would
        // let a press made during a capture but processed after
        // it disarmed fire as a normal trigger press.
        // Swallowed at press time: the press answered a
        // capture, or it IS the emergency chord. Everything
        // else is a trigger press — under any held keys
        // whatsoever.
        let emergency = is_emergency_chord(pressed);
        let swallowed = if emergency {
            Swallowed::Emergency
        } else if super::input_gate_active() {
            Swallowed::Capture
        } else {
            Swallowed::No
        };
        note_swallowed(pressed, swallowed != Swallowed::No);
        let in_text_field = matches!(pressed, crate::config::PressTarget::Key { .. })
            && super::ui_text_focus()
            && own_window_focused();
        let tx = trigger_queue();
        // A failed send means the worker is gone (its receiver
        // dropped). Deciding INLINE here would run on the
        // low-level hook thread — the very work the queue
        // exists to keep off it — and that decision takes the
        // transition mutex, so a stalled callback could get
        // the system hooks removed by Windows. One dropped
        // press is the safe direction. No log line either:
        // file I/O on this thread is the same hazard.
        let msg = if emergency {
            QueueMsg::Emergency
        } else {
            QueueMsg::Press((pressed, swallowed, in_text_field, pt))
        };
        let _ = tx.send(msg);
    }

    fn on_trigger_press(
        pressed: crate::config::PressTarget,
        swallowed: Swallowed,
        in_text_field: bool,
        pt: Option<(i32, i32)>,
        from_poll: bool,
    ) {
        let Some(shared) = HOOK_SHARED.get() else {
            return;
        };
        let (mode, trigger, target) = {
            let p = crate::state::lock_read(&shared.profile);
            (p.click.mode, p.click.trigger, p.click.target)
        };
        if pressed != trigger {
            return;
        }
        // ONE owner per setup: the trigger thread owns every
        // hotkey that is not also the click target; the hook queue owns
        // the rest. Two owners would start and stop the same run.
        if from_poll != (trigger != target) {
            return;
        }
        // A capture/Pick flow owned this press, or the press
        // was the emergency chord (both stamped at press
        // time by the caller). The capture half is checked
        // again here: a press queued just before a
        // capture armed (stamp false) but processed after
        // it armed must not fire either — dropping is always
        // the safe direction around a capture.
        if swallowed != Swallowed::No || super::input_gate_active() {
            super::note_press(match swallowed {
                Swallowed::Emergency => super::PressOutcome::Emergency,
                // Capture-owned, or the gate armed after the
                // press was stamped: either way a capture
                // flow owns it, never the emergency chord.
                Swallowed::Capture | Swallowed::No => super::PressOutcome::WhileCapturing,
            });
            return;
        }
        // NO modifier gate: the trigger fires under any
        // held keys — Shift, Ctrl, Alt, Win, in any
        // combination. Treating every modified press as a
        // chord would make the trigger dead in exactly the
        // situations the app is used in (holding Shift/Ctrl
        // for the target app). The emergency chord is the single
        // exception, and it is stamped at press time, not
        // gated here.
        // Paths that cannot carry the press point (the trigger
        // thread, which owns trigger != target, and the poll
        // fallbacks) pass None: resolve the cursor here, or
        // `point_in_pad(None)` is always false and a Left Hold
        // press over the test pad is refused as over-own-window
        // even though the pad is its documented start spot.
        // The press was detected at most a poll tick ago, so
        // the cursor is still where it landed.
        let pt = if pressed == crate::config::PressTarget::Mouse(ClickButton::Left) {
            pt.or_else(cursor_pos)
        } else {
            pt
        };
        match pressed {
            // A Left-click Toggle trigger would fire on every click on
            // the app's own buttons (START would start, then stop the
            // run). Holding a trigger over the app is fine in Hold
            // mode, and any other button is never a UI click.
            crate::config::PressTarget::Mouse(ClickButton::Left)
                if point_over_own_window(pt)
                    && (mode == crate::config::ClickMode::Toggle || !super::point_in_pad(pt)) =>
            {
                super::note_press(super::PressOutcome::OverOwnWindow);
                return;
            }
            // A key typed into the app's own text field belongs to it.
            crate::config::PressTarget::Key { .. }
                if in_text_field || (super::ui_text_focus() && own_window_focused()) =>
            {
                super::note_press(super::PressOutcome::InTextField);
                return;
            }
            _ => {}
        }
        // THE RUN LAW (state.rs) decides what a press does.
        use super::PressOutcome as O;
        // The outcome reports what the transition ACTUALLY did:
        // press_action read a snapshot, and another thread may
        // have flipped the run since. A begin/stop that flipped
        // nothing is NoChange, never a claimed start/stop.
        let outcome = match crate::state::press_action(shared.is_running(), mode) {
            crate::state::PressAction::Start => {
                if shared.start_by_trigger() {
                    O::Started
                } else {
                    O::NoChange
                }
            }
            crate::state::PressAction::StartHold => {
                if shared.start_hold() {
                    O::Started
                } else {
                    O::NoChange
                }
            }
            crate::state::PressAction::Stop => {
                if shared.stop(None) {
                    O::Stopped
                } else {
                    O::NoChange
                }
            }
            // Hold mode, but this run was started by the button or the
            // tray (it never ends on a release): a press of the trigger
            // stops it, instead of being ignored.
            crate::state::PressAction::Ignore if !shared.is_hold_started() => {
                if shared.stop(None) {
                    O::Stopped
                } else {
                    O::NoChange
                }
            }
            crate::state::PressAction::Ignore => O::AlreadyRunning,
        };
        super::note_press(outcome);
    }

    // ---- low-level mouse hook: capture + held state ----
    //
    // The hook's job here: record PHYSICAL mouse
    // presses so the Button card's Change button can capture the
    // button the user really pressed. Injected events (including
    // the clicker's own clicks) are dropped, so the app can never
    // capture itself.

    static BUTTON_CAPTURE: std::sync::OnceLock<std::sync::Mutex<Option<ClickButton>>> =
        std::sync::OnceLock::new();

    fn record_button_press(button: ClickButton) {
        // try_lock: this runs on the low-level hook thread,
        // which must never wait. The UI poll holds the lock
        // only for a take(), so a contended press is rare —
        // and dropping it beats stalling the hook.
        let slot = BUTTON_CAPTURE.get_or_init(|| std::sync::Mutex::new(None));
        if let Ok(mut guard) = slot.try_lock() {
            *guard = Some(button);
        }
    }

    /// Drain the last recorded physical mouse press, if any.
    pub fn poll_button_capture() -> Option<ClickButton> {
        let slot = BUTTON_CAPTURE.get_or_init(|| std::sync::Mutex::new(None));
        slot.lock().ok().and_then(|mut g| g.take())
    }

    /// Drop any press recorded before capture started (e.g. the
    /// click on the "Change" button itself).
    pub fn clear_button_capture() {
        let _ = poll_button_capture();
    }

    // SAFETY: Windows calls this only with code == HC_ACTION
    // and an lparam pointing at the hook struct; the body
    // checks the code before dereferencing.

    /// Event time (ms tick) of the last event each hook saw, injected
    /// or physical. Compared with GetLastInputInfo by the watchdog.
    static MOUSE_HOOK_TICK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static KEY_HOOK_TICK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// Surface the polling-fallback degradation in the UI
    /// (the existing startup-warning slot), not only the log.
    fn note_hook_fallback(name: &str) {
        if let Some(shared) = HOOK_SHARED.get() {
            shared.set_startup_warning(super::hook_fallback_warning(name));
        }
    }

    /// Run a low-level hook's message loop with a watchdog.
    ///
    /// Windows silently removes a low-level hook whose callback is late
    /// too often (LowLevelHooksTimeout), which would kill the
    /// trigger, and Hold mode, for the rest of the session. The thread
    /// runs above normal priority, and once a second it compares
    /// the system's last-input time with the last event THIS hook
    /// saw: system input this hook missed for 2 s means the hook
    /// is gone, so it is installed again (at most every 5 s). A
    /// hook whose own device is idle while the other device is
    /// active is NOT reinstalled: own-device activity (async
    /// key/button state, cursor movement) must be recent, or
    /// typing alone would churn the mouse hook forever. That
    /// activity is LATCHED by a sampler thread every 10 ms
    /// between watchdog ticks: sampling the held state only at
    /// the 1 Hz tick missed brief trigger taps entirely, so a
    /// dead hook could go unrepaired while the user tapped the
    /// trigger at it. Returns false when the hook could not be
    /// installed at all, when reinstalling keeps failing, and
    /// also when the message loop itself fails, so the caller
    /// falls back to polling either way.
    fn run_hook_loop(
        name: &str,
        own_tick: &std::sync::atomic::AtomicU32,
        install: impl Fn() -> Option<HHOOK>,
        own_activity: impl Fn() -> bool + Send + 'static,
    ) -> bool {
        let Some(mut hhook) = install() else {
            crate::diag::log(&format!("Klick: {name} hook failed; polling instead"));
            note_hook_fallback(name);
            return false;
        };
        // Seed the seen-tick at install: a hook Windows removes
        // before its first event would otherwise leave seen==0
        // forever and the watchdog could never repair it.
        seed_hook_tick(own_tick);
        // Activity latch + sampler (see above). The probe sits
        // behind a mutex so this thread can still sample it
        // directly at the tick if the sampler could not spawn.
        let activity = std::sync::Arc::new(std::sync::Mutex::new(own_activity));
        let latched = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sampler_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sampler = {
            let activity = activity.clone();
            let latched = latched.clone();
            let stop = sampler_stop.clone();
            std::thread::Builder::new()
                .name(format!("klick-{name}-activity"))
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let active = activity
                            .lock()
                            .map(|probe| probe())
                            .unwrap_or_else(|e| e.into_inner()());
                        if active {
                            latched.store(true, Ordering::Relaxed);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                })
                .ok()
        };
        if sampler.is_none() {
            crate::diag::log(&format!(
                "Klick: {name} activity sampler failed to start; watchdog samples at 1 Hz"
            ));
        }
        // SAFETY: Win32 FFI calls with valid arguments.
        let timer_id = unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            SetTimer(None, 0, 1000, None)
        };
        let mut last_reinstall = std::time::Instant::now();
        let mut last_own_activity = std::time::Instant::now();
        let mut reinstall_failures = 0u32;
        let mut give_up = false;
        let mut msg = MSG::default();
        // SAFETY: Win32 FFI message loop with a valid MSG out-pointer.
        let result = unsafe {
            let mut result = GetMessageW(&mut msg, None, 0, 0).0;
            while result > 0 {
                if msg.message == WM_TIMER {
                    let mut lii = LASTINPUTINFO {
                        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
                        dwTime: 0,
                    };
                    let active = latched.swap(false, Ordering::Relaxed)
                        || (sampler.is_none()
                            && activity
                                .lock()
                                .map(|probe| probe())
                                .unwrap_or_else(|e| e.into_inner()()));
                    if active {
                        last_own_activity = std::time::Instant::now();
                    }
                    if GetLastInputInfo(&mut lii).as_bool() {
                        let seen = own_tick.load(std::sync::atomic::Ordering::Relaxed);
                        let unseen = lii.dwTime.wrapping_sub(seen) as i32;
                        // Only reinstall when THIS device was
                        // actually used recently: system input
                        // from the other device alone made an
                        // idle hook look dead and churned a
                        // reinstall + log line every ~5 s.
                        if super::watchdog_should_reinstall(
                            unseen,
                            last_own_activity.elapsed().as_millis() as u64,
                            last_reinstall.elapsed().as_millis() as u64,
                        ) {
                            match install() {
                                Some(fresh) => {
                                    let _ = UnhookWindowsHookEx(hhook);
                                    hhook = fresh;
                                    reinstall_failures = 0;
                                    // Re-seed: input up to now was
                                    // missed by the OLD hook, not
                                    // this one; without this an idle
                                    // device reinstalls every 5 s.
                                    seed_hook_tick(own_tick);
                                    crate::diag::log(&format!(
                                        "Klick: {name} hook reinstalled (input went unseen)"
                                    ));
                                }
                                None => {
                                    // A failed reinstall used to be
                                    // silent and retry forever: the
                                    // dead hook stayed, polling never
                                    // started, and nothing said so.
                                    reinstall_failures += 1;
                                    crate::diag::log(&format!(
                                        "Klick: {name} hook reinstall failed (attempt {reinstall_failures})"
                                    ));
                                    if reinstall_failures == 1 {
                                        if let Some(shared) = HOOK_SHARED.get() {
                                            shared.set_startup_warning(format!(
                                                "The {name} hook could not be reinstalled —                                                  the trigger and Hold mode may not respond.                                                  Klick will switch to polling if it keeps                                                  failing; a Hold or Toggle trigger that is                                                  also the click target may then not stop                                                  the run — use Ctrl + Shift + F12 or the tray."
                                            ));
                                        }
                                    }
                                    if super::hook_reinstall_give_up(reinstall_failures) {
                                        crate::diag::log(&format!(
                                            "Klick: {name} hook reinstall keeps failing; polling instead"
                                        ));
                                        give_up = true;
                                    }
                                }
                            }
                            last_reinstall = std::time::Instant::now();
                            if give_up {
                                break;
                            }
                        }
                    }
                } else {
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                }
                result = GetMessageW(&mut msg, None, 0, 0).0;
            }
            result
        };
        // SAFETY: Win32 FFI calls with valid arguments.
        unsafe {
            let _ = KillTimer(None, timer_id);
            let _ = UnhookWindowsHookEx(hhook);
        }
        sampler_stop.store(true, Ordering::Relaxed);
        if let Some(sampler) = sampler {
            let _ = sampler.join();
        }
        if give_up {
            note_hook_fallback(name);
            return false;
        }
        if result < 0 {
            // GetMessageW failed: without the loop the hook
            // is dead weight. Report the failure so the
            // caller starts its polling fallback instead of
            // running the rest of the session with no hook.
            crate::diag::log(&format!(
                "Klick: {name} hook message loop failed; polling instead"
            ));
            note_hook_fallback(name);
            return false;
        }
        true
    }

    /// Seed a hook's seen-tick from the system's last-input
    /// time (the same clock the watchdog compares against), so
    /// only input missed AFTER install counts as unseen.
    fn seed_hook_tick(own_tick: &std::sync::atomic::AtomicU32) {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: Win32 FFI with a valid out-pointer.
        let tick = if unsafe { GetLastInputInfo(&mut lii) }.as_bool() {
            lii.dwTime.max(1)
        } else {
            1
        };
        own_tick.store(tick, std::sync::atomic::Ordering::Relaxed);
    }

    unsafe extern "system" fn mouse_hook_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // HC_ACTION (0) only — HC_NOREMOVE previews repeat the press.
        if code == 0 {
            let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            MOUSE_HOOK_TICK.store(info.time, std::sync::atomic::Ordering::Relaxed);
            super::MOUSE_HOOK_EVENTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // LLMHF_INJECTED (0x1) / LLMHF_LOWER_IL_INJECTED (0x2).
            let injected = info.flags & 0x3 != 0;
            {
                let msg = wparam.0 as u32;
                let down_button = match msg {
                    WM_LBUTTONDOWN => Some(ClickButton::Left),
                    WM_RBUTTONDOWN => Some(ClickButton::Right),
                    WM_MBUTTONDOWN => Some(ClickButton::Middle),
                    WM_XBUTTONDOWN => xbutton_from_mouse_data(info.mouseData),
                    _ => None,
                };
                let up_button = match msg {
                    WM_LBUTTONUP => Some(ClickButton::Left),
                    WM_RBUTTONUP => Some(ClickButton::Right),
                    WM_MBUTTONUP => Some(ClickButton::Middle),
                    WM_XBUTTONUP => xbutton_from_mouse_data(info.mouseData),
                    _ => None,
                };
                let ours = |b: ClickButton| {
                    is_our_injection(injected, crate::config::PressTarget::Mouse(b))
                };
                if let Some(button) = down_button.filter(|b| !ours(*b)) {
                    // Rising edge only, like the keyboard hook:
                    // during a watchdog reinstall the old and new
                    // hooks briefly coexist and both deliver the
                    // same press — without this guard it queues
                    // twice and a Toggle run starts then stops.
                    let was_held = super::is_held_mouse(button);
                    super::set_held_mouse(button, true);
                    if !was_held {
                        record_button_press(button);
                        queue_trigger_press(
                            crate::config::PressTarget::Mouse(button),
                            Some((info.pt.x, info.pt.y)),
                        );
                    }
                } else if let Some(button) = up_button.filter(|b| !ours(*b)) {
                    super::set_held_mouse(button, false);
                }
            }
        }
        // SAFETY: Win32 FFI call; the arguments are valid for this call.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    /// XBUTTON1 (high word 1) / XBUTTON2 (high word 2) from
    /// MSLLHOOKSTRUCT.mouseData; None for anything else.
    fn xbutton_from_mouse_data(mouse_data: u32) -> Option<ClickButton> {
        let which = (mouse_data >> 16) & 0xFFFF;
        if which == 1 {
            Some(ClickButton::X1)
        } else if which == 2 {
            Some(ClickButton::X2)
        } else {
            None
        }
    }

    /// Mouse-hook thread, with a poll fallback if the hook cannot
    /// be installed (capture only — rising edges).
    fn mouse_thread() {
        let install = || {
            // SAFETY: Win32 FFI call; the arguments are valid for this call.
            unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0).ok() }
        };
        // Own-device activity: any mouse button held, or the
        // cursor moved since the last watchdog tick. Engine-
        // aware: while a run is live, the engine's own cursor
        // moves (Spot / Area / Route) and its injected target
        // button held down are not the user working the mouse
        // — counting them false-reinstalled the healthy hook
        // whenever the user typed during a long-interval run.
        let last_cursor = std::cell::Cell::new((i32::MIN, i32::MIN));
        let mouse_activity = move || {
            let (running, target, mode) = HOOK_SHARED.get().map_or(
                (false, None, crate::config::PositionMode::Cursor),
                |shared| {
                    let profile = crate::state::lock_read(&shared.profile);
                    (
                        shared.is_running(),
                        Some(profile.click.target),
                        profile.position.mode,
                    )
                },
            );
            let mut pt = POINT::default();
            // SAFETY: Win32 FFI with a valid out-pointer.
            let moved = unsafe { GetCursorPos(&mut pt) }.is_ok()
                && last_cursor.replace((pt.x, pt.y)) != (pt.x, pt.y);
            (moved && !super::engine_moves_cursor(running, target, mode))
                || [
                    ClickButton::Left,
                    ClickButton::Right,
                    ClickButton::Middle,
                    ClickButton::X1,
                    ClickButton::X2,
                ]
                .iter()
                .any(|b| {
                    key_down(physical_vk(*b))
                        && !super::activity_is_own_press(
                            running,
                            target,
                            crate::config::PressTarget::Mouse(*b),
                        )
                })
        };
        if !run_hook_loop("mouse", &MOUSE_HOOK_TICK, install, mouse_activity) {
            let buttons = [
                ClickButton::Left,
                ClickButton::Right,
                ClickButton::Middle,
                ClickButton::X1,
                ClickButton::X2,
            ];
            let mut prev: [bool; 5] = buttons.map(|b| key_down(physical_vk(b)));
            loop {
                let (running, target) = HOOK_SHARED.get().map_or((false, None), |shared| {
                    (
                        shared.is_running(),
                        Some(crate::state::lock_read(&shared.profile).click.target),
                    )
                });
                // The engine's injected press (and its short
                // post-release grace): edges on it are ours
                // even after the run stopped — the stop can
                // land between the injected down and this
                // poll sampling it, and `running` alone then
                // let our own click answer a capture or
                // re-trigger a run.
                let injected = crate::engine::injected_suppression();
                for (i, b) in buttons.iter().enumerate() {
                    let down = key_down(physical_vk(*b));
                    let pressed = crate::config::PressTarget::Mouse(*b);
                    // Freeze the held latch for the current click
                    // target while a run is live: this poll reads
                    // the async table, which the app's own clicks
                    // pollute — writing it would clear the latch
                    // on the first injected up and a Hold run with
                    // trigger == target would stop after one
                    // click. Frozen means the latch keeps its
                    // last physical value for the run; in this
                    // degraded path a trigger==target Hold run
                    // then ends by emergency stop / tray / limit,
                    // and reconcile heals the latch between runs.
                    // The same freeze covers an injected press
                    // still outstanding after a stop.
                    if !(running && target == Some(pressed)) && !injected.contains(&pressed) {
                        super::set_held_mouse(*b, down);
                    }
                    if down && !prev[i] {
                        // Poll fallback only:
                        // GetAsyncKeyState cannot tell the app's
                        // own injected clicks from physical ones.
                        // While a run is live, an edge on the
                        // click TARGET is the clicker itself —
                        // never a capture answer or a trigger (it
                        // would toggle its own run off). After a
                        // stop, the injected latch (plus grace)
                        // says the same for the press that was
                        // still outstanding; a physical press
                        // after that is seen normally.
                        let own_click =
                            injected.contains(&pressed) || (running && target == Some(pressed));
                        if !own_click {
                            record_button_press(*b);
                            let t = crate::config::PressTarget::Mouse(*b);
                            let swallowed = if super::input_gate_active() {
                                Swallowed::Capture
                            } else {
                                Swallowed::No
                            };
                            note_swallowed(t, swallowed != Swallowed::No);
                            on_trigger_press(t, swallowed, false, None, false);
                        }
                    }
                    prev[i] = down;
                }
                // SAFETY: Win32 FFI call; the arguments are valid for this call.
                unsafe { Sleep(2) };
            }
        }
    }

    // ---- low-level keyboard hook: held state + key capture ----

    static KEY_CAPTURE: std::sync::OnceLock<std::sync::Mutex<Option<super::CapturedKeyPress>>> =
        std::sync::OnceLock::new();

    /// Record a press for capture, stamping NOW whether it
    /// is the emergency chord (see `CapturedKeyPress`): by
    /// the time the UI polls, a fast chord may be released.
    fn record_key_press(vk: u32) {
        // Pure modifiers are never a target by themselves.
        if matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
            return;
        }
        let press = super::CapturedKeyPress {
            vk,
            emergency_chord: is_emergency_chord(crate::config::PressTarget::Key { key: vk }),
        };
        // try_lock, as in record_button_press: hook thread.
        let slot = KEY_CAPTURE.get_or_init(|| std::sync::Mutex::new(None));
        if let Ok(mut guard) = slot.try_lock() {
            *guard = Some(press);
        }
    }

    /// Drain the last recorded physical key press, if any.
    pub fn poll_key_capture() -> Option<super::CapturedKeyPress> {
        let slot = KEY_CAPTURE.get_or_init(|| std::sync::Mutex::new(None));
        slot.lock().ok().and_then(|mut g| g.take())
    }

    /// Drop any press recorded before capture started.
    pub fn clear_key_capture() {
        let _ = poll_key_capture();
    }

    // SAFETY: Windows calls this only with code == HC_ACTION
    // and an lparam pointing at the hook struct; the body
    // checks the code before dereferencing.
    unsafe extern "system" fn keyboard_hook_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code == 0 {
            let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            KEY_HOOK_TICK.store(info.time, std::sync::atomic::Ordering::Relaxed);
            super::KEY_HOOK_EVENTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // Injected (LLKHF_INJECTED 0x10, or the
            // lower-integrity variant 0x02): drop — our own
            // injected keys must never set held state or be
            // captured. Both flags are checked here, as in
            // the mouse hook.
            let injected = info.flags.0 & 0x12 != 0;
            if !is_our_injection(
                injected,
                crate::config::PressTarget::Key { key: info.vkCode },
            ) {
                let msg = wparam.0 as u32;
                if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                    // Rising edge only: holding a key makes the OS
                    // repeat WM_KEYDOWN at the repeat rate, and
                    // re-firing on every repeat would strobe a
                    // held keyboard trigger's Toggle run
                    // start/stop/start. (The poll fallbacks apply
                    // the same filter.)
                    let was_held = super::is_held_key(info.vkCode);
                    super::set_held_key(info.vkCode, true);
                    if !was_held {
                        if info.vkCode == 0x1B {
                            super::note_escape_press();
                        }
                        // Recorded on the rising edge ONLY:
                        // auto-repeat must not refill the capture
                        // slot on every repeat, or a key already
                        // held when a capture armed would answer
                        // it after the 300 ms guard with no fresh
                        // press.
                        record_key_press(info.vkCode);
                        queue_trigger_press(
                            crate::config::PressTarget::Key { key: info.vkCode },
                            None,
                        );
                    }
                } else if msg == WM_KEYUP || msg == WM_SYSKEYUP {
                    super::set_held_key(info.vkCode, false);
                }
            }
        }
        // SAFETY: Win32 FFI call; the arguments are valid for this call.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    fn keyboard_hook_thread() {
        let install = || {
            // SAFETY: Win32 FFI call; the arguments are valid for this call.
            unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook_proc), None, 0).ok() }
        };
        // Own-device activity: any non-mouse key held.
        // Engine-aware, like the mouse probe: the engine's
        // injected key target held down during a press is not
        // the user typing.
        let keyboard_activity = || {
            let (running, target) = HOOK_SHARED.get().map_or((false, None), |shared| {
                (
                    shared.is_running(),
                    Some(crate::state::lock_read(&shared.profile).click.target),
                )
            });
            (0x08..=0xFE).any(|vk| {
                key_down(vk)
                    && !super::activity_is_own_press(
                        running,
                        target,
                        crate::config::PressTarget::Key { key: vk as u32 },
                    )
            })
        };
        if !run_hook_loop("keyboard", &KEY_HOOK_TICK, install, keyboard_activity) {
            // Fallback: poll every VK (rising edge = press). Own
            // injected keys are visible to this poll — a degraded
            // path, used only when the hook cannot be installed.
            let mut prev = [false; 256];
            for (vk, slot) in prev.iter_mut().enumerate() {
                *slot = key_down(vk as i32);
            }
            loop {
                let (running, target) = HOOK_SHARED.get().map_or((false, None), |shared| {
                    (
                        shared.is_running(),
                        Some(crate::state::lock_read(&shared.profile).click.target),
                    )
                });
                // Injected press still outstanding (or in its
                // release grace) after a stop: ours, exactly
                // as in the mouse fallback.
                let injected = crate::engine::injected_suppression();
                for vk in 0x08u32..=0xFE {
                    let down = key_down(vk as i32);
                    let i = vk as usize;
                    let pressed = crate::config::PressTarget::Key { key: vk };
                    // Freeze the click target's latch while a run
                    // is live, exactly as the mouse fallback:
                    // our own injected key-ups clear the async
                    // table mid-hold and would stop a
                    // trigger==target Hold run after one press.
                    if !(running && target == Some(pressed)) && !injected.contains(&pressed) {
                        super::set_held_key(vk, down);
                    }
                    if down && !prev[i] {
                        // The mouse fallback's own-click guard,
                        // mirrored: this poll cannot
                        // tell the app's own injected keys from
                        // physical ones, so while a run is live
                        // an edge on the click TARGET key is the
                        // clicker itself, and after a stop the
                        // injected latch says the same for the
                        // press still outstanding. (Trade-off,
                        // same as the mouse path: in fallback
                        // mode a trigger that IS the target
                        // cannot stop its own Toggle run — the
                        // hook path, which filters injected
                        // events exactly, has no such limit.)
                        let own_click =
                            injected.contains(&pressed) || (running && target == Some(pressed));
                        let t = crate::config::PressTarget::Key { key: vk };
                        if is_emergency_chord(t) {
                            // The emergency chord is decided
                            // BEFORE the own-click guard: with
                            // F12 as the click target and a run
                            // live, own_click discarded the
                            // physical chord, and with another
                            // app owning RegisterHotKey the
                            // emergency stop was dead in this
                            // fallback. Trade-off: holding
                            // Ctrl+Shift while the clicker
                            // presses F12 can stop the run
                            // spuriously here — a stop is the
                            // safe direction, a dead emergency
                            // stop is not.
                            record_key_press(vk);
                            note_swallowed(t, true);
                            if let Some(shared) = HOOK_SHARED.get() {
                                shared.emergency_stop();
                            }
                            super::note_press(super::PressOutcome::Emergency);
                        } else if !own_click {
                            if vk == 0x1B {
                                super::note_escape_press();
                            }
                            record_key_press(vk);
                            let swallowed = if super::input_gate_active() {
                                Swallowed::Capture
                            } else {
                                Swallowed::No
                            };
                            note_swallowed(t, swallowed != Swallowed::No);
                            let in_text_field = super::ui_text_focus() && own_window_focused();
                            on_trigger_press(t, swallowed, in_text_field, None, false);
                        }
                    }
                    prev[i] = down;
                }
                // SAFETY: Win32 FFI call; the arguments are valid for this call.
                unsafe { Sleep(2) };
            }
        }
    }

    /// Held-state reconciliation. The hooks can miss an UP (UAC
    /// prompt, secure-desktop switch, a hook Windows removed
    /// for timing out), which would latch a button/key "held"
    /// forever — a Hold run that never ends. Every 300 ms,
    /// re-sync any latched input from GetAsyncKeyState — except
    /// the current CLICK target: our own injected presses are
    /// visible to GetAsyncKeyState, so only the target can be
    /// polluted, and everything else can be trusted.
    fn reconcile_thread(shared: Arc<SharedState>) {
        let buttons = [
            ClickButton::Left,
            ClickButton::Right,
            ClickButton::Middle,
            ClickButton::X1,
            ClickButton::X2,
        ];
        // The target's slow-clear: the target is skipped
        // below because our own clicks pollute its async
        // state — but that leaves ONE latch otherwise
        // unrepairable: trigger == target, the hook misses
        // the physical UP (UAC prompt, secure desktop), and
        // the latch stays down forever, killing the trigger
        // for every later press. Counting async-up ticks
        // DURING runs does not work: the async table is
        // cleared by our own injected ups mid-hold, so during
        // a run the target's async state cannot prove
        // anything — counting then could clear the latch
        // under a user who is still holding and stop a
        // legitimate Hold run. The repair therefore runs
        // ONLY between runs: ~3 s (10 ticks) of async-up
        // with no run live clears the latch. A run whose
        // release was missed still ends at a limit or the
        // emergency stop, and the latch heals before the
        // next press. Any down reading, or a live run,
        // resets the count.
        let mut target_up_ticks = 0u32;
        let mut up_ticks = [0u8; 5];
        let mut key_up_ticks = [0u8; 256];
        let mut counted_target: Option<crate::config::PressTarget> = None;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(300));
            // The run gate below covers ONLY the target's
            // slow-clear counting. It must not `continue` past
            // the whole loop body, or it would also suspend
            // the FAST latch repair (bottom of the loop) for
            // the whole run — a trigger release swallowed
            // mid-run (secure desktop, hook stall) would then
            // never heal, and a Hold run would click on past
            // its release. The fast loops skip the click
            // target and are safe during runs; they run
            // unconditionally.
            let running = shared.is_running();
            let target = crate::state::lock_read(&shared.profile).click.target;
            set_click_target(&target);
            if !running {
                if counted_target != Some(target) {
                    counted_target = Some(target);
                    target_up_ticks = 0;
                }
                let mut target_clear = false;
                match target {
                    crate::config::PressTarget::Mouse(b) => {
                        if super::is_held_mouse(b) && !key_down(physical_vk(b)) {
                            target_up_ticks += 1;
                            target_clear = target_up_ticks >= 10;
                            if target_clear {
                                super::set_held_mouse(b, false);
                            }
                        } else {
                            target_up_ticks = 0;
                        }
                    }
                    crate::config::PressTarget::Key { key } => {
                        if super::is_held_key(key) && !key_down(key as i32) {
                            target_up_ticks += 1;
                            target_clear = target_up_ticks >= 10;
                            if target_clear {
                                super::set_held_key(key, false);
                            }
                        } else {
                            target_up_ticks = 0;
                        }
                    }
                }
                if target_clear {
                    target_up_ticks = 0;
                }
            } else {
                target_up_ticks = 0;
            }
            // Two up readings in a row (300 ms apart): one reading can
            // land between the hook seeing a press and Windows updating
            // the async table, and must not cancel a fresh hold.
            for (i, b) in buttons.into_iter().enumerate() {
                if super::is_held_mouse(b)
                    && target != crate::config::PressTarget::Mouse(b)
                    && !key_down(physical_vk(b))
                {
                    up_ticks[i] += 1;
                    if up_ticks[i] >= 2 {
                        super::set_held_mouse(b, false);
                        up_ticks[i] = 0;
                    }
                } else {
                    up_ticks[i] = 0;
                }
            }
            for vk in 0x08u32..=0xFE {
                if super::is_held_key(vk)
                    && target != (crate::config::PressTarget::Key { key: vk })
                    && !key_down(vk as i32)
                {
                    key_up_ticks[vk as usize] += 1;
                    if key_up_ticks[vk as usize] >= 2 {
                        super::set_held_key(vk, false);
                        key_up_ticks[vk as usize] = 0;
                    }
                } else {
                    key_up_ticks[vk as usize] = 0;
                }
            }
        }
    }

    /// Is this VK one a key capture may return? (Not a mouse button,
    /// not a bare modifier.)
    fn capturable_vk(vk: u32) -> bool {
        (0x08..=0xFE).contains(&vk) && !matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
    }

    /// Key capture straight from Windows' key table, independent of the
    /// keyboard hook: returns the first key that went down since the
    /// previous call (`prev` holds the last reading; seed it with
    /// `seed_key_scan`). The UI polls this every frame while it listens
    /// for a key, so a key press registers even if the hook is blocked
    /// or slow.
    pub fn poll_async_key_edge(prev: &mut [bool; 256]) -> Option<super::CapturedKeyPress> {
        let mut found = None;
        // Our own injected key (outstanding, or in its
        // release grace after a stop) must never answer a
        // capture: this table cannot tell it from physical.
        let injected = crate::engine::injected_suppression();
        for vk in 0x08u32..=0xFE {
            let down = key_down(vk as i32);
            let i = vk as usize;
            if down
                && !prev[i]
                && found.is_none()
                && capturable_vk(vk)
                && !injected.contains(&crate::config::PressTarget::Key { key: vk })
            {
                found = Some(super::CapturedKeyPress {
                    vk,
                    // Stamped at the edge this poll sees; the
                    // hook slot's stamp covers a chord
                    // released before this frame.
                    emergency_chord: is_emergency_chord(crate::config::PressTarget::Key {
                        key: vk,
                    }),
                });
            }
            prev[i] = down;
        }
        found
    }

    pub fn seed_key_scan(prev: &mut [bool; 256]) {
        for vk in 0x08u32..=0xFE {
            prev[vk as usize] = key_down(vk as i32);
        }
    }

    /// THE hotkey reader for every hotkey that is not also the
    /// click target. Every 2 ms it combines the hook latch with Windows'
    /// key table (see `TriggerTracker`), publishes the held state for
    /// Hold mode, and acts on each fresh press itself, off the hook
    /// thread. A slow, blocked or removed hook cannot make the
    /// hotkey miss a press or a release.
    fn trigger_thread(shared: Arc<SharedState>) {
        // SAFETY: Win32 FFI calls with valid arguments.
        unsafe {
            let _ = windows::Win32::Media::timeBeginPeriod(1);
            let _ = SetThreadPriority(
                GetCurrentThread(),
                windows::Win32::System::Threading::THREAD_PRIORITY_HIGHEST,
            );
        }
        let mut current: Option<(crate::config::PressTarget, crate::config::PressTarget)> = None;
        let mut tracker = super::TriggerTracker::default();
        loop {
            // SAFETY: Win32 FFI call; no arguments.
            unsafe { Sleep(2) };
            // Re-read every tick: caching for 25 ticks (~50 ms)
            // lost a quick test-tap of a just-captured hotkey.
            let cached = {
                let p = crate::state::lock_read(&shared.profile);
                (p.click.trigger, p.click.target)
            };
            let (trigger, target) = cached;
            let vk = match trigger {
                crate::config::PressTarget::Mouse(b) => physical_vk(b),
                crate::config::PressTarget::Key { key } => key as i32,
            };
            let latch = super::target_down(&trigger);
            if current != Some(cached) {
                current = Some(cached);
                tracker = super::TriggerTracker::starting(latch, trigger != target && key_down(vk));
                TRACKED_TRIGGER.store(
                    if trigger == target {
                        0
                    } else {
                        super::press_target_code(&trigger)
                    },
                    Ordering::Relaxed,
                );
                super::TRIGGER_DOWN.store(tracker.down, Ordering::Relaxed);
                continue;
            }
            if trigger == target {
                // The hook queue owns this setup; mirror the latch for
                // the Input check only.
                super::TRIGGER_DOWN.store(latch, Ordering::Relaxed);
                continue;
            }
            let out = tracker.update(latch, key_down(vk), super::monotonic_ms());
            if out.clear_latch {
                match trigger {
                    crate::config::PressTarget::Mouse(b) => super::set_held_mouse(b, false),
                    crate::config::PressTarget::Key { key } => super::set_held_key(key, false),
                }
                crate::diag::log("Klick: hotkey release missed by the hook; repaired");
            }
            super::TRIGGER_DOWN.store(out.down, Ordering::Relaxed);
            // Our own injected press still outstanding after
            // a stop (target changed since, so trigger ==
            // injected): the async edge is the clicker, not
            // the user. The tracker still follows the
            // release, so the next physical press edges fresh.
            if out.pressed && crate::engine::injected_suppression().contains(&trigger) {
                continue;
            }
            if out.pressed {
                // The hook's press-time stamp is authoritative;
                // sampling capture/emergency state now (up to
                // 2 ms late) is only the fallback for a press
                // the async table saw before the hook did.
                let stamped = super::take_swallowed_stamp(&trigger, super::monotonic_ms());
                let swallowed = if is_emergency_chord(trigger) {
                    Swallowed::Emergency
                } else if stamped || super::input_gate_active() {
                    Swallowed::Capture
                } else {
                    Swallowed::No
                };
                let in_text_field = matches!(trigger, crate::config::PressTarget::Key { .. })
                    && super::ui_text_focus()
                    && own_window_focused();
                on_trigger_press(trigger, swallowed, in_text_field, None, true);
            }
        }
    }

    /// Spawn the hotkey threads (keyboard + mouse capture).
    pub fn spawn_hotkeys(shared: Arc<SharedState>) {
        // Publish the shared state BEFORE any hook thread exists:
        // the keyboard hook can fire on the very first press after
        // installation, and on_trigger_press must already see it.
        let _ = HOOK_SHARED.set(shared.clone());
        init_trigger_queue();
        set_click_target(&crate::state::lock_read(&shared.profile).click.target);
        // A failed spawn must not kill the app before its window
        // exists: log it, surface it in the UI, and run with
        // the remaining path. The emergency thread's failure
        // goes to hotkey_conflict (its existing warning slot);
        // the rest go to the generic startup warning.
        fn spawn_named(name: &str, shared: &Arc<SharedState>, f: impl FnOnce() + Send + 'static) {
            if std::thread::Builder::new()
                .name(name.to_string())
                .spawn(f)
                .is_err()
            {
                crate::diag::log(&format!("Klick: failed to spawn thread {name}"));
                if name == "klick-emergency" {
                    *crate::state::lock_write(&shared.hotkey_conflict) = Some(
                        "The emergency stop could not start — Ctrl + Shift + F12 is off. Restart Klick."
                            .to_string(),
                    );
                    crate::state::wake_ui();
                } else {
                    shared.set_startup_warning(format!(
                        "A background thread ({name}) could not start — the hotkey may not respond. Restart Klick."
                    ));
                }
            }
        }
        let reconcile_shared = shared.clone();
        spawn_named("klick-reconcile", &shared, move || {
            reconcile_thread(reconcile_shared)
        });
        let trigger_shared = shared.clone();
        spawn_named("klick-trigger-reader", &shared, move || {
            trigger_thread(trigger_shared)
        });
        let emergency_shared = shared.clone();
        spawn_named("klick-emergency", &shared, move || {
            emergency_thread(emergency_shared)
        });
        spawn_named("klick-mousehook", &shared, mouse_thread);
        spawn_named("klick-keyhook", &shared, keyboard_hook_thread);
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn spawn_hotkeys(_shared: Arc<SharedState>) {}
    pub fn set_click_target(_t: &crate::config::PressTarget) {}
    pub fn poll_async_key_edge(_prev: &mut [bool; 256]) -> Option<super::CapturedKeyPress> {
        None
    }
    pub fn seed_key_scan(_prev: &mut [bool; 256]) {}
    pub fn trigger_held(
        trigger: &crate::config::PressTarget,
        _target: &crate::config::PressTarget,
    ) -> bool {
        super::target_down(trigger)
    }
    pub fn poll_button_capture() -> Option<ClickButton> {
        None
    }
    pub fn clear_button_capture() {}
    pub fn poll_key_capture() -> Option<super::CapturedKeyPress> {
        None
    }
    pub fn clear_key_capture() {}
}

// `set_click_target` / `trigger_held` are only called from the
// Windows engine, so on other hosts the re-export reads as unused.
#[cfg_attr(not(windows), allow(unused_imports))]
pub use imp::{
    clear_button_capture, clear_key_capture, poll_async_key_edge, poll_button_capture,
    poll_key_capture, seed_key_scan, set_click_target, spawn_hotkeys, trigger_held,
};

// ---------------------------------------------------------------------------
// PROFILE AUTO-SWITCH WATCHER (opt-in).
//
// A 500 ms poll thread: while `auto_switch_enabled` is set and
// a name is configured, a rising edge of "the foreground window
// title contains the name" snapshots the current setup and
// loads the profile saved under that name; a falling edge (or
// disarming, or renaming) restores the snapshot. The snapshot
// is persisted in the config while the named profile is
// active, so exiting or crashing mid-switch restores the
// pre-switch setup on the next launch instead of making the
// named one permanent. A run in progress is never interrupted:
// the edge stays pending and is retried until it can apply —
// it is never consumed by a skip. When the watcher is off and
// nothing is owed, the thread costs one cheap settings read
// every 500 ms and does nothing else.
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn auto_switch_thread(shared: Arc<SharedState>) {
    // Latch: the named app was in front at the last applied
    // decision. Only an applied switch (or a steady state)
    // moves it; a skipped edge stays pending.
    let mut front_before = false;
    // The name the active switch was made for, so disarming or
    // renaming while active restores before anything else.
    let mut active_name: Option<String> = None;
    // Log a missing profile once per pending episode, not
    // twice a second while the edge retries.
    let mut missing_logged = false;
    // Missing-profile backoff: (name, earliest retry). The
    // edge stays pending — saving the profile still applies
    // it — but the disk is re-checked every few seconds,
    // not twice a second.
    let mut missing_retry: Option<(String, std::time::Instant)> = None;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        // Re-read the watcher settings every tick: the user
        // can arm or disarm it while Klick sits in the tray.
        let (enabled, name) = {
            let cfg = crate::state::lock_read(&shared.config);
            (
                cfg.app.auto_switch_enabled,
                cfg.app.auto_switch_window.trim().to_string(),
            )
        };
        let armed = enabled && !name.is_empty();
        // A missing record for another name is stale: its
        // backoff must not delay the new profile.
        if missing_retry.as_ref().is_some_and(|(n, _)| *n != name) {
            missing_retry = None;
            missing_logged = false;
        }
        // Disarmed or renamed while the named profile is
        // active: restore the pre-switch setup first. A live
        // run defers it; the restore stays owed.
        if shared.auto_switch_active() && (!armed || active_name.as_deref() != Some(name.as_str()))
        {
            if shared.auto_restore() {
                active_name = None;
                front_before = false;
                missing_logged = false;
                missing_retry = None;
                crate::diag::log("Klick: previous profile restored");
            }
            continue;
        }
        if !armed {
            front_before = false;
            missing_logged = false;
            missing_retry = None;
            continue;
        }
        let title = crate::system::foreground_title();
        let named_now = title.is_some_and(|t| title_matches(&t, &name));
        let (action, _) = auto_switch_action(true, &name, named_now, front_before);
        match action {
            SwitchAction::None => {
                front_before = named_now;
                missing_logged = false;
                missing_retry = None;
            }
            SwitchAction::ToNamed => {
                // No disk I/O while a run is live or while a
                // missing profile is backing off: this edge
                // used to reload the profile from disk twice a
                // second for as long as it stayed pending or
                // missing. The applying tick loads fresh, so
                // edits (or a delete) made while a long run
                // blocked the edge are what apply.
                let backing_off = missing_retry
                    .as_ref()
                    .is_some_and(|(n, at)| *n == name && std::time::Instant::now() < *at);
                match auto_switch_load(shared.is_running(), backing_off) {
                    AutoSwitchLoad::SkipRunning | AutoSwitchLoad::SkipMissingBackoff => {
                        // Edge stays pending, retried next tick.
                    }
                    AutoSwitchLoad::Load => {
                        match crate::profiles::load_profile(&name) {
                            Some(profile) => {
                                missing_retry = None;
                                // The swap re-checks `is_running`
                                // under the transition lock: a run
                                // that started during the load is
                                // never swapped under. A refused
                                // swap drops the copy; the next
                                // applying tick reloads it fresh.
                                if shared.auto_switch_to_named(profile) {
                                    front_before = true;
                                    active_name = Some(name.clone());
                                    missing_logged = false;
                                    crate::diag::log(&format!("Klick: profile '{name}' loaded"));
                                }
                            }
                            None => {
                                missing_retry = Some((
                                    name.clone(),
                                    std::time::Instant::now() + std::time::Duration::from_secs(5),
                                ));
                                if !missing_logged {
                                    missing_logged = true;
                                    crate::diag::log(&format!(
                                        "Klick: auto-switch found no profile '{name}'"
                                    ));
                                }
                                // Missing profile: edge stays
                                // pending (saving the profile
                                // applies it, after the backoff).
                            }
                        }
                    }
                }
            }
            SwitchAction::FromNamed => {
                if shared.auto_restore() {
                    front_before = false;
                    active_name = None;
                    missing_logged = false;
                    missing_retry = None;
                    crate::diag::log("Klick: previous profile restored");
                }
                // Running: restore stays owed, retried.
            }
        }
    }
}

#[cfg(not(windows))]
fn auto_switch_thread(_shared: Arc<SharedState>) {}

/// Spawn the auto-switch watcher (the thread itself no-ops
/// while the setting is off).
pub fn spawn_auto_switch(shared: Arc<SharedState>) {
    let watcher = shared.clone();
    if std::thread::Builder::new()
        .name("klick-auto-switch".to_string())
        .spawn(move || auto_switch_thread(watcher))
        .is_err()
    {
        crate::diag::log("Klick: failed to spawn the profile auto-switch thread");
        shared.set_startup_warning(
            "The profile auto-switch could not start. Restart Klick.".to_string(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_bounds_round_the_fractional_edges_correctly() {
        // At non-100% scaling the pad's screen rect is
        // fractional. An integer cursor point is inside iff
        // left <= x < right, so both stored bounds are the
        // ceiling of the fractional edge: truncating let a
        // press 1 px left of / above the pad count as on it
        // (where a Left Hold press may start) and refused a
        // press on its last inside column/row.
        let rect = egui::Rect::from_min_max(egui::pos2(100.9, 50.2), egui::pos2(200.9, 80.0));
        assert_eq!(pad_bounds_px(rect), [101, 51, 201, 80]);
        // Negative coordinates (monitor left of primary):
        // ceiling is still the inside bound on both edges.
        let rect = egui::Rect::from_min_max(egui::pos2(-100.9, -50.2), egui::pos2(-10.9, -5.0));
        assert_eq!(pad_bounds_px(rect), [-100, -50, -10, -5]);
    }

    #[test]
    fn key_names_round_trip_both_directions() {
        // The unified table's whole point: every named key
        // parses back from its parse name AND displays back
        // from its VK — plus every alias resolves.
        for (parse, display, vk) in KEY_NAMES {
            assert_eq!(name_to_vk(parse), Some(*vk), "parse {parse}");
            assert_eq!(vk_to_name(*vk), *display, "display {display}");
        }
        for (alias, vk) in KEY_ALIASES {
            assert_eq!(name_to_vk(alias), Some(*vk), "alias {alias}");
        }
        // OEM8/OEM102 parse by their VK names, but the other
        // OEM punctuation keys only parsed as the glyph
        // itself: typing "OEM1" (the name every VK table
        // gives the ; key) in config failed the whole parse.
        for (alias, vk) in [
            ("oem1", 0xBA),
            ("oem2", 0xBF),
            ("oem3", 0xC0),
            ("oem4", 0xDB),
            ("oem5", 0xDC),
            ("oem6", 0xDD),
            ("oem7", 0xDE),
            ("oemplus", 0xBB),
            ("oemcomma", 0xBC),
            ("oemminus", 0xBD),
            ("oemperiod", 0xBE),
        ] {
            assert_eq!(name_to_vk(alias), Some(vk), "alias {alias}");
        }
        // Capturable keys on real keyboards (Menu, media,
        // volume, browser) must show their names, not raw
        // VK codes, and parse back from those names.
        for (display, vk) in [
            ("Menu", 0x5D),
            ("VolumeMute", 0xAD),
            ("VolumeUp", 0xAF),
            ("MediaPlayPause", 0xB3),
            ("BrowserBack", 0xA6),
            ("Clear", 0x0C),
            ("Separator", 0x6C),
            ("OEM102", 0xE2),
            // IME keys on JP/KR keyboards, plus Select/Print/
            // Execute: capturable, so they need names too.
            ("Kana", 0x15),
            ("IMEOn", 0x16),
            ("Junja", 0x17),
            ("Final", 0x18),
            ("Kanji", 0x19),
            ("IMEOff", 0x1A),
            ("Convert", 0x1C),
            ("NonConvert", 0x1D),
            ("Accept", 0x1E),
            ("ModeChange", 0x1F),
            ("Select", 0x29),
            ("Print", 0x2A),
            ("Execute", 0x2B),
            // Cancel (Ctrl+Break), the ABNT keys on Brazilian
            // keyboards, and OEM8: capturable, so they need
            // names too.
            ("Cancel", 0x03),
            ("ABNTC1", 0xC1),
            ("ABNTC2", 0xC2),
            ("OEM8", 0xDF),
        ] {
            assert_eq!(vk_to_name(vk), display, "display {display}");
            assert_eq!(
                name_to_vk(&display.to_ascii_lowercase()),
                Some(vk),
                "parse {display}"
            );
        }
        // Numpad digits display as Num0..Num9 and parse from
        // that, but the name every VK table gives them
        // (VK_NUMPAD0..9, typed "NumPad5") failed the parse.
        for d in 0..=9u32 {
            assert_eq!(name_to_vk(&format!("numpad{d}")), Some(0x60 + d));
            assert_eq!(name_to_vk(&format!("num{d}")), Some(0x60 + d));
        }
        assert_eq!(name_to_vk("numpad10"), None);
        assert_eq!(name_to_vk("numlock"), Some(0x90));
        // The keycap names people actually type: the space
        // bar is labelled Space here but "Spacebar" in most
        // key lists, and PrintScreen's other label is SysRq.
        assert_eq!(name_to_vk("spacebar"), Some(0x20));
        assert_eq!(name_to_vk("sysrq"), Some(0x2C));
        // Arrow keys display as Up/Down/Left/Right, but
        // ArrowUp/ArrowDown/ArrowLeft/ArrowRight is the
        // spelling every key list (DOM, egui) gives them.
        assert_eq!(name_to_vk("arrowup"), Some(0x26));
        assert_eq!(name_to_vk("arrowdown"), Some(0x28));
        assert_eq!(name_to_vk("arrowleft"), Some(0x25));
        assert_eq!(name_to_vk("arrowright"), Some(0x27));
        // The Menu key's VK name is VK_APPS and DOM lists call
        // it ContextMenu; either spelling typed in config
        // failed the whole parse.
        assert_eq!(name_to_vk("apps"), Some(0x5D));
        assert_eq!(name_to_vk("contextmenu"), Some(0x5D));
        // Remaining VK-table names whose display differs:
        // VK_BACK/Prior/Next/Capital/Scroll/Snapshot typed
        // in config failed the whole parse.
        assert_eq!(name_to_vk("back"), Some(0x08));
        assert_eq!(name_to_vk("prior"), Some(0x21));
        assert_eq!(name_to_vk("next"), Some(0x22));
        assert_eq!(name_to_vk("capital"), Some(0x14));
        assert_eq!(name_to_vk("scroll"), Some(0x91));
        assert_eq!(name_to_vk("snapshot"), Some(0x2C));
        // DOM key lists name the volume/media keys
        // AudioVolume*/MediaTrack*; display here is
        // Volume*/MediaNext/MediaPrev, so the DOM spelling
        // typed in config failed the whole parse.
        assert_eq!(name_to_vk("audiovolumemute"), Some(0xAD));
        assert_eq!(name_to_vk("audiovolumedown"), Some(0xAE));
        assert_eq!(name_to_vk("audiovolumeup"), Some(0xAF));
        assert_eq!(name_to_vk("mediatracknext"), Some(0xB0));
        assert_eq!(name_to_vk("mediatrackprevious"), Some(0xB1));
        // DOM lists spell the launch keys out in full
        // (LaunchApplication1/2, LaunchMediaPlayer); display
        // here is LaunchApp1/2, LaunchMedia.
        assert_eq!(name_to_vk("launchapplication1"), Some(0xB6));
        assert_eq!(name_to_vk("launchapplication2"), Some(0xB7));
        assert_eq!(name_to_vk("launchmediaplayer"), Some(0xB5));
    }

    #[test]
    fn parse_and_format_round_trip() {
        for s in [
            "F9",
            "F24",
            "Ctrl+Shift+F12",
            "Alt+X",
            "Ctrl+Alt+Delete",
            "Space",
            "Mouse5",
            "Mouse4",
            "Ctrl+Mouse5",
            "Shift+Mouse4",
            "Mouse 5",
            "Ctrl + Mouse 4",
        ] {
            let b = HotkeyBinding::parse(s).unwrap_or_else(|| panic!("parse {s}"));
            // format() is the canonical storage form; parsing it again must
            // give the same binding.
            let stored = b.format();
            let back = HotkeyBinding::parse(&stored).unwrap();
            assert_eq!(b, back, "round trip {s} -> {stored}");
        }
    }

    #[test]
    fn canonical_storage_forms() {
        assert_eq!(HotkeyBinding::parse("Mouse5").unwrap().format(), "Mouse5");
        assert_eq!(HotkeyBinding::parse("Mouse 5").unwrap().format(), "Mouse5");
        assert_eq!(
            HotkeyBinding::parse("Ctrl+Shift+F12").unwrap().format(),
            "Ctrl+Shift+F12"
        );
        assert_eq!(
            HotkeyBinding::parse("Ctrl+Mouse5").unwrap().format(),
            "Ctrl+Mouse5"
        );
    }

    #[test]
    fn plain_words_display() {
        assert_eq!(HotkeyBinding::parse("Mouse5").unwrap().display(), "Mouse 5");
        assert_eq!(
            HotkeyBinding::parse("Ctrl+Mouse4").unwrap().display(),
            "Ctrl + Mouse 4"
        );
        assert_eq!(HotkeyBinding::parse("F9").unwrap().display(), "F9");
        assert_eq!(
            HotkeyBinding::parse("Ctrl+Shift+F12").unwrap().display(),
            "Ctrl + Shift + F12"
        );
        // The Win modifier is "Meta" in DOM key lists; typing
        // "Meta+F9" in config failed the whole parse, unlike
        // Win/Windows/Super which already parse.
        assert_eq!(HotkeyBinding::parse("Meta+F9").unwrap().format(), "Win+F9");
        assert!(HotkeyBinding::parse("Meta+Win+F9").is_none());
    }

    #[test]
    fn parse_invalid() {
        assert!(HotkeyBinding::parse("").is_none());
        assert!(HotkeyBinding::parse("Ctrl").is_none());
        assert!(HotkeyBinding::parse("F9+F7").is_none());
        assert!(HotkeyBinding::parse("NotAKey").is_none());
        assert!(HotkeyBinding::parse("Mouse6").is_none());
        assert!(HotkeyBinding::parse("Mouse5+Mouse4").is_none());
        // Malformed segment placement is rejected, not silently
        // normalised into a different binding on the next save.
        assert!(HotkeyBinding::parse("F9+").is_none());
        assert!(HotkeyBinding::parse("++F9").is_none());
        assert!(HotkeyBinding::parse("Ctrl++F9").is_none());
        assert!(HotkeyBinding::parse("F9+Ctrl").is_none());
        // An unknown segment before a valid trigger is not
        // dropped: "NotAKey+F9" must not silently become F9.
        assert!(HotkeyBinding::parse("NotAKey+F9").is_none());
        assert!(HotkeyBinding::parse("Ctrl+Mouse6+F9").is_none());
        assert!(HotkeyBinding::parse("Foo+Ctrl+F9").is_none());
        // A repeated modifier (either spelling) is malformed
        // too: silently deduplicating it rewrites the user's
        // config on the next save, same as F9+Ctrl would.
        assert!(HotkeyBinding::parse("Ctrl+Ctrl+F9").is_none());
        assert!(HotkeyBinding::parse("Ctrl+Control+F9").is_none());
        assert!(HotkeyBinding::parse("Shift+Shift+Mouse5").is_none());
    }

    #[test]
    fn button_capture_slot_starts_empty() {
        // Draining with no press recorded returns None (and clearing
        // is safe to call twice). The physical-press path is Windows-only.
        clear_button_capture();
        assert_eq!(poll_button_capture(), None);
    }

    #[test]
    fn unnamed_vk_round_trips_through_storage_form() {
        // A captured key outside the friendly-name table must survive
        // a restart: format() stores it as "VK0xE8" and parse() must
        // read that back instead of dropping the binding.
        let b = HotkeyBinding::key(0, 0xE8);
        assert_eq!(b.format(), "VK0xE8");
        assert_eq!(HotkeyBinding::parse(&b.format()), Some(b));
        // Out-of-range values are still rejected (no silent garbage).
        assert_eq!(name_to_vk("VK0x100"), None);
        // VK 0 is not a key: config clamp resets a 0 key to the
        // default, so the parser must not mint a binding on it.
        assert_eq!(name_to_vk("VK0x00"), None);
        assert!(HotkeyBinding::parse("VK0x00").is_none());
    }

    #[test]
    fn mouse_button_vks() {
        assert_eq!(mouse_button_vk(ClickButton::X1), 0x05);
        assert_eq!(mouse_button_vk(ClickButton::X2), 0x06);
        assert_eq!(mouse_button_vk(ClickButton::Left), 0x01);
    }

    #[test]
    fn emergency_binding_is_ctrl_shift_f12() {
        // The only fixed key — the trigger is the user's own
        // choice (config), the emergency stop is not.
        assert_eq!(EMERGENCY_KEY, "Ctrl+Shift+F12");
        assert_eq!(emergency_binding().display(), "Ctrl + Shift + F12");
    }

    #[test]
    fn fast_emergency_chord_stamp_survives_release_before_poll() {
        // Pressed as Ctrl+Shift+F12, released before the UI
        // poll: modifiers read up, but the press-time stamp
        // still refuses it as a capture answer.
        let chord = CapturedKeyPress {
            vk: 0x7B,
            emergency_chord: true,
        };
        assert!(capture_is_emergency_chord(chord, false));
        // Plain F12 stamps false and answers normally when
        // no modifiers are held at poll time either.
        let plain = CapturedKeyPress {
            vk: 0x7B,
            emergency_chord: false,
        };
        assert!(!capture_is_emergency_chord(plain, false));
        // Modifiers still held at poll time remain a fallback.
        assert!(capture_is_emergency_chord(plain, true));
        // The stamp is emergency-only: another key pressed
        // with Ctrl+Shift held is a normal capture answer.
        let other = CapturedKeyPress {
            vk: 0x41,
            emergency_chord: false,
        };
        assert!(!capture_is_emergency_chord(other, true));
    }

    #[test]
    fn tracker_press_is_seen_from_either_source() {
        // Hook first (the usual order).
        let mut t = TriggerTracker::default();
        let o = t.update(true, false, 10);
        assert!(o.down && o.pressed);
        assert!(!t.update(true, true, 12).pressed);
        // Key table only (the hook missed it).
        let mut t = TriggerTracker::default();
        let o = t.update(false, true, 10);
        assert!(o.down && o.pressed);
    }

    #[test]
    fn tracker_survives_the_table_lag_after_a_press() {
        let mut t = TriggerTracker::default();
        assert!(t.update(true, false, 1000).down);
        // The table never caught up: trust the hook.
        assert!(t.update(true, false, 5000).down);
        assert!(t.update(true, true, 5001).down);
        let o = t.update(false, false, 6000);
        assert!(!o.down && o.released && !o.clear_latch);
    }

    #[test]
    fn tracker_repairs_a_missed_release_after_150_ms() {
        let mut t = TriggerTracker::default();
        t.update(true, true, 100);
        assert!(t.update(true, false, 200).down);
        assert!(t.update(true, false, 349).down);
        let o = t.update(true, false, 350);
        assert!(!o.down && o.released && o.clear_latch);
        // The next press starts clean.
        let o = t.update(true, false, 9000);
        assert!(o.down && o.pressed);
        assert!(t.update(true, false, 9500).down);
    }

    #[test]
    fn tracker_starting_reports_no_edge_for_a_held_key() {
        let mut t = TriggerTracker::starting(true, true);
        let o = t.update(true, true, 50);
        assert!(o.down && !o.pressed);
        let o = t.update(false, false, 60);
        assert!(o.released);
    }

    #[test]
    fn press_outcomes_round_trip() {
        for o in [
            PressOutcome::None,
            PressOutcome::Started,
            PressOutcome::Stopped,
            PressOutcome::WhileCapturing,
            PressOutcome::Emergency,
            PressOutcome::OverOwnWindow,
            PressOutcome::InTextField,
            PressOutcome::AlreadyRunning,
            PressOutcome::NoChange,
        ] {
            assert_eq!(PressOutcome::from_u8(o as u8), o);
        }
    }

    #[test]
    fn swallowed_stamp_matches_only_its_target_inside_the_window() {
        let f12 = crate::config::PressTarget::Key { key: 0x7B };
        let code = press_target_code(&f12);
        let packed = pack_swallowed_stamp(code, 10_000);
        assert!(swallowed_stamp_matches(packed, code, 10_000, 100));
        assert!(swallowed_stamp_matches(packed, code, 10_100, 100));
        assert!(!swallowed_stamp_matches(packed, code, 10_101, 100));
        // Another target's stamp never swallows this press.
        let other = press_target_code(&crate::config::PressTarget::Mouse(ClickButton::X2));
        assert!(!swallowed_stamp_matches(packed, other, 10_050, 100));
        assert!(!swallowed_stamp_matches(0, code, 10_050, 100));
        // The low-32 ms wrap (49.7 days) still measures age.
        let packed = pack_swallowed_stamp(code, u32::MAX as u64 - 10);
        assert!(swallowed_stamp_matches(
            packed,
            code,
            u32::MAX as u64 + 50,
            100
        ));
    }

    #[test]
    fn swallowed_stamp_is_consumed_once() {
        let t = crate::config::PressTarget::Key { key: 0x7B };
        stamp_swallowed_press(&t, 50_000);
        assert!(take_swallowed_stamp(&t, 50_050));
        assert!(
            !take_swallowed_stamp(&t, 50_060),
            "a consumed stamp must not swallow the next genuine press"
        );
        // A stale stamp does not match either.
        stamp_swallowed_press(&t, 60_000);
        assert!(!take_swallowed_stamp(
            &t,
            60_000 + SWALLOWED_STAMP_WINDOW_MS + 1
        ));
    }

    #[test]
    fn escape_press_slot_clears_and_drains() {
        clear_escape_press();
        assert!(!poll_escape_press());
        note_escape_press();
        assert!(poll_escape_press());
        assert!(!poll_escape_press(), "drained");
        note_escape_press();
        clear_escape_press();
        assert!(!poll_escape_press(), "clear drops a stale press");
    }

    #[test]
    fn watchdog_activity_ignores_the_engines_own_input() {
        use crate::config::{ClickButton, PositionMode, PressTarget};
        let mouse = Some(PressTarget::Mouse(ClickButton::Left));
        let key = Some(PressTarget::Key { key: 0x41 });
        // Cursor movement is the engine's only while a mouse-
        // target run is live in a position mode.
        assert!(engine_moves_cursor(true, mouse, PositionMode::Area));
        assert!(engine_moves_cursor(true, mouse, PositionMode::Fixed));
        assert!(engine_moves_cursor(true, mouse, PositionMode::Points));
        assert!(!engine_moves_cursor(true, mouse, PositionMode::Cursor));
        assert!(!engine_moves_cursor(true, key, PositionMode::Area));
        assert!(!engine_moves_cursor(false, mouse, PositionMode::Area));
        assert!(!engine_moves_cursor(true, None, PositionMode::Area));
        // Async-down is the engine's only for the live target.
        assert!(activity_is_own_press(
            true,
            mouse,
            PressTarget::Mouse(ClickButton::Left)
        ));
        assert!(!activity_is_own_press(
            true,
            mouse,
            PressTarget::Mouse(ClickButton::Right)
        ));
        assert!(activity_is_own_press(
            true,
            key,
            PressTarget::Key { key: 0x41 }
        ));
        assert!(!activity_is_own_press(
            true,
            key,
            PressTarget::Key { key: 0x42 }
        ));
        assert!(!activity_is_own_press(
            false,
            mouse,
            PressTarget::Mouse(ClickButton::Left)
        ));
    }

    #[test]
    fn watchdog_reinstalls_on_latched_activity_only_when_input_unseen() {
        // Dead hook: input unseen >2 s, a brief tap latched
        // between ticks (activity age small even though the
        // button is already up at the tick), throttle passed.
        assert!(watchdog_should_reinstall(2_001, 100, 5_001));
        // Healthy hook: nothing unseen.
        assert!(!watchdog_should_reinstall(2_000, 100, 5_001));
        // Other device only: no own-device activity lately.
        assert!(!watchdog_should_reinstall(9_000, 3_000, 5_001));
        // Throttle: at most one reinstall per 5 s.
        assert!(!watchdog_should_reinstall(9_000, 100, 5_000));
    }

    #[test]
    fn hook_reinstall_gives_up_to_polling_after_repeated_failures() {
        assert!(!hook_reinstall_give_up(0));
        assert!(!hook_reinstall_give_up(1));
        assert!(!hook_reinstall_give_up(2));
        assert!(hook_reinstall_give_up(3));
        assert!(hook_reinstall_give_up(4));
        // The fallback warning names the device and the
        // Hold/Toggle limitation of polling.
        let warning = hook_fallback_warning("mouse");
        assert!(warning.contains("mouse hook"));
        assert!(warning.contains("Hold or Toggle"));
        assert!(warning.contains("polling"));
    }

    #[test]
    fn pad_test_needs_the_resolved_cursor_point() {
        // point_in_pad(None) is always false — the trigger
        // paths that pass no point must resolve the cursor
        // first, or Left Hold over the pad never starts.
        set_pad_rect(egui::Rect::from_min_max(
            egui::pos2(100.0, 100.0),
            egui::pos2(200.0, 200.0),
        ));
        assert!(!point_in_pad(None));
        assert!(point_in_pad(Some((150, 150))));
        assert!(!point_in_pad(Some((250, 150))));
        clear_pad_rect();
        assert!(!point_in_pad(Some((150, 150))));
    }

    #[test]
    fn auto_switch_never_loads_from_disk_while_pending_or_missing() {
        use AutoSwitchLoad::*;
        // Running: no disk read, whatever else is true. The
        // edge stays pending and the applying tick after the
        // run loads fresh — never a copy cached before it.
        assert_eq!(auto_switch_load(true, false), SkipRunning);
        assert_eq!(auto_switch_load(true, true), SkipRunning);
        // Missing and backing off: wait, do not re-read.
        assert_eq!(auto_switch_load(false, true), SkipMissingBackoff);
        // Otherwise the one real, fresh load.
        assert_eq!(auto_switch_load(false, false), Load);
    }

    #[test]
    fn auto_switch_fires_once_per_edge() {
        use super::SwitchAction::*;
        // Disabled watcher: never fires, whatever the title is.
        assert_eq!(
            auto_switch_action(false, "Game", true, false),
            (None, false)
        );
        // Empty name never matches (must not mean "every window").
        assert_eq!(auto_switch_action(true, "  ", true, false), (None, false));
        // Rising edge -> ToNamed; steady inside -> None; falling -> FromNamed.
        assert_eq!(
            auto_switch_action(true, "Game", true, false),
            (ToNamed, true)
        );
        assert_eq!(auto_switch_action(true, "Game", true, true), (None, true));
        assert_eq!(
            auto_switch_action(true, "Game", false, true),
            (FromNamed, false)
        );
        assert_eq!(
            auto_switch_action(true, "Game", false, false),
            (None, false)
        );
    }

    #[test]
    fn auto_switch_matching_is_case_insensitive_substring() {
        assert!(title_matches("Genshin Impact", "genshin"));
        assert!(title_matches("Genshin Impact", "Impact"));
        assert!(title_matches("Minecraft 1.21.4", "minecraft"));
        assert!(!title_matches("Notepad", "minecraft"));
        assert!(!title_matches("Anything", ""));
        assert!(title_matches("\u{c9}clair", "\u{e9}CLAIR"));
        // Whitespace spelling must not matter: titles carry
        // NBSP / tabs / double spaces (browser and document
        // titles do), while the name is typed with single
        // spaces — exact contains never matched those.
        assert!(title_matches("My\u{a0}Game", "my game"));
        assert!(title_matches("My  Game", "My Game"));
        assert!(title_matches("My\tGame", "my  game"));
        assert!(!title_matches("MyGame", "my game"));
        // Invisible format chars must not matter either: a
        // title carrying a zero-width space / BOM / bidi mark
        // (copied or web-set titles do) never matched the
        // plain typed name.
        assert!(title_matches("Ga\u{200b}me", "game"));
        assert!(title_matches("\u{feff}Game", "game"));
        assert!(title_matches("Ga\u{202e}me\u{2060}", "game"));
        assert!(!title_matches("Ga\u{200b}me", "other"));
    }

    #[test]
    fn skipped_edge_stays_pending_until_applied() {
        use super::SwitchAction::*;
        // The watcher only moves its latch on an applied
        // switch: while a skip keeps `front_before` at the old
        // value, the same edge is asked for again next tick.
        let (action, _) = auto_switch_action(true, "Game", true, false);
        assert_eq!(action, ToNamed);
        let (action, _) = auto_switch_action(true, "Game", true, false);
        assert_eq!(action, ToNamed, "unapplied rising edge retries");
        let (action, _) = auto_switch_action(true, "Game", false, true);
        assert_eq!(action, FromNamed);
        let (action, _) = auto_switch_action(true, "Game", false, true);
        assert_eq!(action, FromNamed, "unapplied falling edge retries");
    }

    #[test]
    fn press_log_gate_cannot_be_bypassed_by_alternating_outcomes() {
        use PressOutcome::*;
        // First ignored press always logs, even in the first
        // second after launch.
        assert!(press_log_due(10, 0, None, InTextField));
        // Alternating outcomes inside 1 s: suppressed (the old
        // "changed" check logged every flip).
        assert!(!press_log_due(1_100, 1_000, OverOwnWindow, InTextField));
        assert!(!press_log_due(1_200, 1_000, OverOwnWindow, OverOwnWindow));
        // A changed outcome logs after 1 s; a repeat waits 5 s.
        assert!(press_log_due(2_000, 1_000, OverOwnWindow, InTextField));
        assert!(!press_log_due(5_999, 1_000, OverOwnWindow, OverOwnWindow));
        assert!(press_log_due(6_000, 1_000, OverOwnWindow, OverOwnWindow));
    }

    #[test]
    fn engine_stamp_is_zero() {
        // The stamp is zero — the value physical input carries — so
        // raw-input games and anti-cheat filters treat injected events
        // the same as the user's own mouse.
        assert_eq!(INJECT_STAMP, 0);
    }
}
