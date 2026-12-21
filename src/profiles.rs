//! Named click profiles: save/load the current setup as a file,
//! and (opt-in) auto-switch the profile when a chosen app comes
//! to the foreground.
//!
//! A profile file is plain TOML: a `version` key plus the setup
//! sections (`[click]`, `[random]`, `[repeat]`, `[position]`) —
//! profile-only, with no `[app]` settings inside. The loader
//! also accepts the earlier shape that embedded a full default
//! `[app]` section; that section is ignored. Profile files live
//! in `profiles\<name>.toml` beside the settings file.
//! Everything here is local: no network, no telemetry, and a
//! name is sanitized to file-system-safe characters.

use crate::config::Profile;
use serde::{Deserialize, Serialize};

/// On-disk profile shape: version + setup sections only.
#[derive(Serialize, Deserialize)]
struct ProfileFile {
    #[serde(default = "profile_version")]
    version: u32,
    #[serde(flatten)]
    profile: Profile,
}

fn profile_version() -> u32 {
    crate::config::CONFIG_VERSION
}

/// Windows device names that can never be a file name, with or
/// without an extension (`CON.toml` is still `CON` to Win32).
const RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Is this (already sanitized) name a reserved Windows device
/// name? The stem before the first dot decides, any case.
pub fn is_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim();
    RESERVED_NAMES.iter().any(|r| r.eq_ignore_ascii_case(stem))
}

/// Sanitize a profile name: keep letters and digits from any
/// language, spaces, dash, underscore and dot; path-hostile and
/// control characters become '_'. Empty or all-dot names fall
/// back to "Profile". Bounded to 64 characters.
pub fn sanitize_name(raw: &str) -> String {
    let mapped: String = raw
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Trim leading/trailing dots and spaces: a name of only
    // those would be empty or a Windows quirk.
    let mut out = mapped.trim_matches(['.', ' ']).to_string();
    if out.chars().count() > 64 {
        out = out.chars().take(64).collect();
        out = out.trim_end_matches(['.', ' ']).to_string();
    }
    if out.is_empty() {
        out = "Profile".to_string();
    }
    out
}

/// The file name a typed name would use, or why it cannot be
/// used at all (a reserved Windows device name).
pub fn validate_name(raw: &str) -> Result<String, &'static str> {
    let safe = sanitize_name(raw);
    if is_reserved_name(&safe) {
        Err("That name is reserved by Windows and cannot be a profile name.")
    } else {
        Ok(safe)
    }
}

/// Directory holding profile files, beside the config file.
fn profiles_dir() -> std::path::PathBuf {
    crate::config::config_path()
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join("profiles")
}

fn profile_path(name: &str) -> std::path::PathBuf {
    profiles_dir().join(format!("{}.toml", sanitize_name(name)))
}

/// The profile name a directory entry stands for, or `None`
/// when the entry is not a profile file. Exactly one `.toml`
/// extension (any case) is stripped, so `a.toml.toml` is the
/// profile `a.toml` and `Game.TOML` is `Game`.
fn profile_name_from_file(file_name: &str) -> Option<String> {
    let (stem, ext) = file_name.rsplit_once('.')?;
    if !ext.eq_ignore_ascii_case("toml") || stem.is_empty() {
        return None;
    }
    Some(stem.to_string())
}

/// The names currently saved (sorted). A missing directory or
/// unreadable entry is skipped, never fatal.
pub fn list_profiles() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(profiles_dir()) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.path()
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(profile_name_from_file)
        })
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Is a profile already saved under this name?
pub fn profile_exists(name: &str) -> bool {
    profile_path(name).is_file()
}

/// Save `profile` under `name`. Returns Ok(()) or an IO error.
/// The caller confirms overwrites; this writes what it is told.
pub fn save_profile(name: &str, profile: &Profile) -> std::io::Result<()> {
    let dir = profiles_dir();
    std::fs::create_dir_all(&dir)?;
    let mut setup = profile.clone();
    setup.clamp();
    let file = ProfileFile {
        version: crate::config::CONFIG_VERSION,
        profile: setup,
    };
    let text = toml::to_string_pretty(&file).map_err(std::io::Error::other)?;
    // Atomic: write a temp beside the target, then rename.
    let path = profile_path(name);
    let tmp = path.with_extension("toml.tmp");
    crate::config::write_synced_pub(&tmp, text.as_bytes())?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Parse profile file text (new profile-only shape, or the
/// earlier shape with an embedded `[app]` section, which is
/// ignored). `None` when it does not parse as this format.
fn parse_profile_text(name: &str, text: &str) -> Option<Profile> {
    let file: ProfileFile = toml::from_str(text).ok()?;
    if file.version != crate::config::CONFIG_VERSION {
        crate::diag::log(&format!(
            "Klick: profile '{name}' is format v{}, not this build's ({}); ignoring it",
            file.version,
            crate::config::CONFIG_VERSION
        ));
        return None;
    }
    let mut profile = file.profile;
    profile.clamp();
    Some(profile)
}

/// Load the profile saved under `name`. Returns None when the
/// file is missing or does not parse as this build's format.
pub fn load_profile(name: &str) -> Option<Profile> {
    let text = std::fs::read_to_string(profile_path(name)).ok()?;
    parse_profile_text(name, &text)
}

/// Delete the profile file under `name`. True only when a file
/// was actually removed; false when there was nothing there.
pub fn delete_profile(name: &str) -> bool {
    std::fs::remove_file(profile_path(name)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sanitized_safely() {
        assert_eq!(sanitize_name("Game 1"), "Game 1");
        assert_eq!(sanitize_name("a/b\\c:d*?\"<>|"), "a_b_c_d______");
        // Leading/trailing dots and spaces are trimmed.
        assert_eq!(sanitize_name("  ..x..  "), "x");
        // An empty / all-noise name falls back.
        assert_eq!(sanitize_name(""), "Profile");
        assert_eq!(sanitize_name("..  "), "Profile");
        // Long names are bounded by characters, not bytes.
        let long = "x".repeat(200);
        assert_eq!(sanitize_name(&long).chars().count(), 64);
    }

    #[test]
    fn unicode_names_are_kept_not_collapsed() {
        // Regression: non-ASCII names used to collapse to
        // underscores, so distinct names overwrote each other.
        assert_eq!(sanitize_name("بازی یک"), "بازی یک");
        assert_eq!(sanitize_name("café"), "café");
        assert_ne!(sanitize_name("بازی"), sanitize_name("کار"));
        let long = "é".repeat(200);
        assert_eq!(sanitize_name(&long).chars().count(), 64);
    }

    #[test]
    fn reserved_windows_names_are_rejected() {
        for name in ["CON", "con", "Prn", "AUX", "nul", "COM1", "lpt9", "CON.txt"] {
            assert!(validate_name(name).is_err(), "{name}");
        }
        for name in ["Console", "COM10", "Game", "aux setup"] {
            assert!(validate_name(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn list_names_strip_exactly_one_extension_any_case() {
        assert_eq!(profile_name_from_file("Game.toml").as_deref(), Some("Game"));
        assert_eq!(profile_name_from_file("Game.TOML").as_deref(), Some("Game"));
        assert_eq!(
            profile_name_from_file("a.toml.toml").as_deref(),
            Some("a.toml")
        );
        assert_eq!(profile_name_from_file("notes.txt"), None);
        assert_eq!(profile_name_from_file(".toml"), None);
        assert_eq!(profile_name_from_file("noext"), None);
    }

    #[test]
    fn profile_files_carry_no_app_section_and_old_shape_loads() {
        let mut profile = Profile::default();
        profile.click.interval_ms = 33.0;
        let file = ProfileFile {
            version: crate::config::CONFIG_VERSION,
            profile: profile.clone(),
        };
        let text = toml::to_string_pretty(&file).unwrap();
        assert!(!text.contains("[app]"), "{text}");
        let back = parse_profile_text("Game", &text).unwrap();
        assert_eq!(back.click.interval_ms, 33.0);
        // The earlier shape embedded a full default [app]:
        // it must still load, with [app] ignored.
        let mut cfg = crate::config::ConfigFile {
            setup: profile,
            ..Default::default()
        };
        cfg.app.session_clicks = 999;
        let old_text = toml::to_string_pretty(&cfg).unwrap();
        assert!(old_text.contains("[app]"));
        let back = parse_profile_text("Game", &old_text).unwrap();
        assert_eq!(back.click.interval_ms, 33.0);
    }

    #[test]
    fn missing_dir_lists_empty() {
        // No profiles dir exists in a fresh checkout.
        let _ = profile_path("definitely-not-there");
        // list_profiles must not panic even with no dir.
        let _ = list_profiles();
    }
}
