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
    #[serde(
        default = "profile_version",
        deserialize_with = "crate::config::de_u32_count"
    )]
    version: u32,
    #[serde(flatten)]
    profile: Profile,
}

fn profile_version() -> u32 {
    crate::config::CONFIG_VERSION
}

/// Windows device names that can never be a file name, with or
/// without an extension (`CON.toml` is still `CON` to Win32).
const RESERVED_NAMES: [&str; 30] = [
    "CON", "PRN", "AUX", "NUL", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
    "COM8", "COM9", "COM¹", "COM²", "COM³", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6",
    "LPT7", "LPT8", "LPT9", "LPT¹", "LPT²", "LPT³",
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
    let mut prev_was_letter = false;
    let mapped: String = raw
        .chars()
        .map(|c| {
            // Blank filler letters and invisible combining
            // marks count as alphanumeric/alphabetic, but a
            // name made of them renders blank in the profile
            // list and distinct invisible names look identical.
            let invisible = matches!(
                c,
                '\u{034f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
                    | '\u{180b}'..='\u{180f}' | '\u{3164}' | '\u{ffa0}'
                    | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}'
            );
            // ZWNJ/ZWJ and combining marks are part of real
            // names (Persian نیم‌فاصله, decomposed café) but
            // are not alphanumeric, so they collapsed to '_'
            // and distinct names could collide. Kept only
            // after a letter (or a kept mark), so a lone mark
            // still maps to '_' and no invisible name forms.
            let joiner_or_mark = matches!(
                c,
                '\u{200c}' | '\u{200d}'
                    | '\u{0300}'..='\u{036f}'
                    | '\u{0483}'..='\u{0489}'
                    | '\u{0591}'..='\u{05bd}'
                    | '\u{0610}'..='\u{061a}'
                    | '\u{064b}'..='\u{065f}'
                    | '\u{06d6}'..='\u{06ed}'
                    | '\u{1ab0}'..='\u{1aff}'
                    | '\u{1dc0}'..='\u{1dff}'
                    | '\u{20d0}'..='\u{20ff}'
                    | '\u{fe20}'..='\u{fe2f}'
            );
            let keep = !invisible
                && (c.is_alphanumeric()
                    || c == ' '
                    || c == '-'
                    || c == '_'
                    || c == '.'
                    || (joiner_or_mark && prev_was_letter));
            prev_was_letter = keep && (c.is_alphanumeric() || joiner_or_mark);
            if keep {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Trim leading/trailing dots and spaces: a name of only
    // those would be empty or a Windows quirk. Trailing
    // ZWNJ/ZWJ go too: a joiner at the end joins nothing,
    // renders as nothing, and would make a second profile
    // that looks identical to the plain name in the list.
    // (Internal joiners are kept above; a leading one already
    // mapped to '_'.) One trim set, so "Game\u{200c}. " and
    // the 64-char cut landing on a joiner both clean up.
    let trim = ['.', ' ', '\u{200c}', '\u{200d}'];
    let mut out = mapped.trim_matches(trim).to_string();
    if out.chars().count() > 64 {
        out = out.chars().take(64).collect();
        out = out.trim_end_matches(trim).to_string();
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

/// Path for `name`, or `None` for a reserved Windows device
/// name. Save validates up front, but load/delete/exists also
/// take names the user never saved under — the auto-switch
/// window name is free-typed (or hand-edited in config), so
/// "CON" would otherwise build `profiles\CON.toml`, which
/// Win32 opens as the CON device, not a file: a read can
/// block on console input. One choke point guards them all.
fn profile_path(name: &str) -> Option<std::path::PathBuf> {
    let safe = sanitize_name(name);
    if is_reserved_name(&safe) {
        return None;
    }
    Some(profiles_dir().join(format!("{safe}.toml")))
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
    // Only list names load/delete would map back to THIS file.
    // A stem that sanitize_name rewrites ("Game " -> "Game",
    // ".." -> "Profile", a >64-char or hostile-char stem) would
    // make clicking the listed entry load — or delete — a
    // different profile's file. Reserved device stems are
    // likewise names this app can never have created.
    if sanitize_name(stem) != stem || is_reserved_name(stem) {
        return None;
    }
    Some(stem.to_string())
}

/// The names currently saved (sorted). A missing directory or
/// unreadable entry is skipped, never fatal.
pub fn list_profiles() -> Vec<String> {
    list_profiles_in(&profiles_dir())
}

fn list_profiles_in(dir: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            // Only real files: a folder (or broken link) named
            // `X.toml` would list as profile X, but load/delete
            // of it can only fail. `is_file` follows links, so
            // a link to a real profile file still lists.
            let path = e.path();
            if !path.is_file() {
                return None;
            }
            path.file_name()
                .and_then(|s| s.to_str())
                .and_then(profile_name_from_file)
        })
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Is a profile already saved under this name?
pub fn profile_exists(name: &str) -> bool {
    profile_path(name).is_some_and(|p| p.is_file())
}

/// Save `profile` under `name`. Returns Ok(()) or an IO error.
/// The caller confirms overwrites; this writes what it is told.
pub fn save_profile(name: &str, profile: &Profile) -> std::io::Result<()> {
    // Reserved-name check first: a refused save must not
    // create the profiles folder on its way out.
    let Some(path) = profile_path(name) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "reserved Windows device name",
        ));
    };
    std::fs::create_dir_all(profiles_dir())?;
    let mut setup = profile.clone();
    setup.clamp();
    let file = ProfileFile {
        version: crate::config::CONFIG_VERSION,
        profile: setup,
    };
    let text = toml::to_string_pretty(&file).map_err(std::io::Error::other)?;
    // Atomic: write a temp beside the target, then rename.
    let tmp = crate::config::save_tmp_path(&path, "toml.tmp");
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
    let path = profile_path(name)?;
    let text = crate::config::read_text_capped(&path, crate::config::MAX_CONFIG_BYTES)?;
    parse_profile_text(name, &text)
}

/// Delete the profile file under `name`. True only when a file
/// was actually removed; false when there was nothing there.
pub fn delete_profile(name: &str) -> bool {
    profile_path(name).is_some_and(|p| std::fs::remove_file(p).is_ok())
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
        // A trailing joiner joins nothing: kept, it makes a
        // second profile that renders identical to "Game".
        assert_eq!(sanitize_name("Game\u{200c}"), "Game");
        assert_eq!(sanitize_name("Game\u{200d}. "), "Game");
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
        // Blank-rendering filler letters and invisible
        // combining marks are alphanumeric/alphabetic, so
        // they would survive as an invisible profile name:
        // the list shows a blank entry and distinct invisible
        // names look identical. They map to '_' like other
        // hostile characters.
        for name in [
            "\u{115f}", "\u{1160}", "\u{3164}", "\u{ffa0}", "\u{34f}", "\u{180b}", "\u{fe0f}",
        ] {
            assert_eq!(sanitize_name(name), "_", "{name:?}");
        }
        assert_eq!(sanitize_name("a\u{3164}b"), "a_b");
        // ZWNJ/ZWJ and combining marks are part of real names
        // (Persian نیم‌فاصله, decomposed café) but are not
        // alphanumeric, so they collapsed to '_' and distinct
        // names could collide. Kept after a letter; a lone
        // mark still maps to '_' so no invisible name forms.
        assert_eq!(sanitize_name("نیم\u{200c}فاصله"), "نیم\u{200c}فاصله");
        assert_eq!(sanitize_name("cafe\u{301}"), "cafe\u{301}");
        assert_eq!(sanitize_name("\u{301}"), "_");
        assert_eq!(sanitize_name("\u{200c}"), "_");
    }

    #[test]
    fn reserved_windows_names_are_rejected() {
        for name in [
            "CON", "con", "Prn", "AUX", "nul", "COM0", "COM1", "lpt0", "lpt9", "COM¹", "LPT³",
            "CON.txt",
        ] {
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
        // Stems sanitize_name would rewrite must not be listed:
        // load/delete of the listed name would hit another file
        // ("Game " -> Game.toml, ".." -> Profile.toml).
        assert_eq!(profile_name_from_file("Game .toml"), None);
        assert_eq!(profile_name_from_file("...toml"), None);
        assert_eq!(profile_name_from_file("a:b.toml"), None);
        assert_eq!(
            profile_name_from_file(&format!("{}.toml", "x".repeat(65))),
            None
        );
        // Reserved device stems are never app-created profiles.
        assert_eq!(profile_name_from_file("CON.toml"), None);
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
        // The version gate is lenient like the config file's:
        // a hand edit quoting it (`version = "1"`) or writing
        // it as a float must not drop the whole profile.
        for text in [
            "version = \"1\"\n[click]\ninterval_ms = 33.0\n",
            "version = 1.0\n[click]\ninterval_ms = 33.0\n",
        ] {
            let back = parse_profile_text("Game", text).expect("lenient-version profile parses");
            assert_eq!(back.click.interval_ms, 33.0);
        }
        // A mismatched version is still rejected, quoted or not.
        assert!(parse_profile_text("Game", "version = \"99\"\n").is_none());
    }

    #[test]
    fn list_only_shows_real_profile_files() {
        // A copied-in folder (or broken link) named like a
        // profile must not be listed: load/delete of that
        // entry can only fail with "no profile saved".
        let dir =
            std::env::temp_dir().join(format!("klick-profiles-list-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Folder.toml")).unwrap();
        std::fs::write(dir.join("Real.toml"), "x").unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert_eq!(list_profiles_in(&dir), vec!["Real".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reserved_names_have_no_profile_path() {
        // Load/delete/exists take unvalidated names (the
        // auto-switch window name is free-typed): a reserved
        // name must never become a path, or Win32 opens the
        // device (CON.toml is CON) instead of a file.
        for name in ["CON", "con", "COM1", "nul.txt", "LPT³"] {
            assert!(profile_path(name).is_none(), "{name}");
            assert!(!profile_exists(name), "{name}");
            assert!(load_profile(name).is_none(), "{name}");
            assert!(!delete_profile(name), "{name}");
        }
        let game = profile_path("Game").expect("normal name has a path");
        assert!(game.ends_with("profiles/Game.toml"), "{game:?}");
    }

    #[test]
    fn missing_dir_lists_empty() {
        // No profiles dir exists in a fresh checkout.
        let _ = profile_path("definitely-not-there");
        // list_profiles must not panic even with no dir.
        let _ = list_profiles();
    }
}
