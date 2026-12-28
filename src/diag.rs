//! Diagnostics: the shipped build has no console
//! (`windows_subsystem = "windows"`), so `eprintln!` goes
//! nowhere — a failed hook spawn or config recovery would leave
//! no trace anywhere. `log` appends one line to a small log file
//! in the config folder, capped by rotation to one backup.
//! Best-effort only: logging must never fail the app.

use std::borrow::Cow;
use std::io::Write;
use std::sync::Mutex;

/// Longest single log line, marker included. Rotation only
/// runs before an append, so an uncapped message (a TOML
/// parse error carrying a huge snippet) could blow straight
/// past the ~64 KB cap in one write.
const MAX_LINE: usize = 2_048;
const TRUNCATED: &str = "… [truncated]";

/// Collapse a message to a single capped log line. Callers
/// pass formatted errors (a TOML parse error carries a
/// multi-line snippet), and raw newlines would split one
/// entry across several untimestamped lines that read as
/// separate events. Other control characters (a raw ESC in
/// that snippet) become U+FFFD: written through, a terminal
/// viewing the log would obey the escape. Invisible format
/// chars get the same treatment (the config module's list:
/// bidi overrides/isolates and marks U+061C/U+200E/U+200F,
/// word joiner U+2060, BOM U+FEFF, tag chars, blank
/// fillers): they are format chars, not controls, so
/// `is_control` misses them, and one written through
/// visually reorders or blanks the line a reader sees.
/// U+2028/U+2029 line/paragraph separators collapse
/// like newlines: they are Zl/Zp, not controls, but an
/// editor still breaks the entry on them. Tab is kept.
fn one_line(msg: &str) -> Cow<'_, str> {
    fn unsafe_char(c: char) -> bool {
        (c.is_control() && c != '\t') || crate::config::is_invisible_format(c)
    }
    let collapsed: Cow<'_, str> = if msg.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        Cow::Owned(
            msg.replace("\r\n", " | ")
                .replace(['\n', '\r', '\u{2028}', '\u{2029}'], " | "),
        )
    } else {
        Cow::Borrowed(msg)
    };
    let collapsed: Cow<'_, str> = if collapsed.chars().any(unsafe_char) {
        Cow::Owned(
            collapsed
                .chars()
                .map(|c| if unsafe_char(c) { '\u{fffd}' } else { c })
                .collect(),
        )
    } else {
        collapsed
    };
    if collapsed.len() <= MAX_LINE {
        return collapsed;
    }
    let mut end = MAX_LINE - TRUNCATED.len();
    while !collapsed.is_char_boundary(end) {
        end -= 1;
    }
    Cow::Owned(format!("{}{TRUNCATED}", &collapsed[..end]))
}

/// Append one line to the log beside the config file.
pub fn log(msg: &str) {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = crate::state::lock_mutex(&LOCK);
    let path = crate::config::config_path().with_extension("log");
    append_log(&path, msg);
}

fn append_log(path: &std::path::Path, msg: &str) {
    // Never append (or truncate, in the rotation fallback
    // below) through a symlink planted at the predictable
    // log path: that writes log lines into — or empties —
    // whatever file the link points at. Same discipline as
    // the config temp/probe (`create_fresh`): unlink the
    // link itself, never its target, and log to a real file
    // here instead. If the link cannot be removed, skip
    // logging rather than write through it.
    if path
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
        && std::fs::remove_file(path).is_err()
    {
        return;
    }
    // Rotate once past ~64 KB so the file can never grow wild.
    if std::fs::metadata(path)
        .map(|m| m.len() > 65_536)
        .unwrap_or(false)
        && std::fs::rename(path, path.with_extension("log.old")).is_err()
    {
        // If the rotation rename keeps failing (the log held
        // open by an editor, a permissions change), appending
        // anyway would grow the file without bound and void
        // the cap above. Fall back to truncating it in place.
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        // Wall-clock prefix: seconds since the epoch. Without
        // it, lines from every launch merge into one
        // undifferentiated stream, and a report like "the
        // trigger died last week" is unanswerable.
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{secs}] {}", one_line(msg));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_stay_on_one_line() {
        assert_eq!(one_line("plain"), "plain");
        assert_eq!(one_line("a\nb"), "a | b");
        assert_eq!(one_line("a\r\nb\rc"), "a | b | c");
        assert!(!one_line("x\ny\r\nz").contains(['\n', '\r']));
        // Other control bytes ride in on error snippets (a
        // copied-in config can carry a raw ESC): they must
        // not reach the log file, where a terminal viewing
        // it would obey the escape. Tab is harmless, kept.
        assert_eq!(one_line("a\u{1b}[31mb\0c\u{7f}d\te"), "a�[31mb�c�d\te");
        // Bidi overrides/isolates are format chars (Cf), not
        // controls (Cc), so is_control misses them: written
        // through, one in a copied-in config snippet visually
        // reorders the log line a reader sees.
        assert_eq!(one_line("a\u{202e}b\u{2066}c"), "a\u{fffd}b\u{fffd}c");
        // The rest of the invisible-format set rides the
        // same way: bidi marks (U+061C, U+200E/U+200F),
        // word joiner (U+2060), a stray BOM (U+FEFF) and
        // tag chars render as nothing or reorder the line.
        assert_eq!(
            one_line("a\u{61c}b\u{200e}c\u{200f}d\u{2060}e\u{feff}f\u{e0041}g"),
            "a\u{fffd}b\u{fffd}c\u{fffd}d\u{fffd}e\u{fffd}f\u{fffd}g"
        );
        // U+2028/U+2029 are line/paragraph separators (Zl/Zp),
        // not controls: written through, an editor breaks the
        // entry across untimestamped lines exactly like a raw
        // newline would. They collapse the same way.
        assert_eq!(one_line("a\u{2028}b\u{2029}c"), "a | b | c");
    }

    #[cfg(unix)]
    #[test]
    fn log_never_writes_through_a_symlink() {
        // The log path is predictable (klick.log beside the
        // config): a symlink planted there made every append
        // write into the link target, and the rotation
        // fallback truncated it. The link itself is removed
        // and a real log file takes its place.
        let base = std::env::temp_dir().join(format!(
            "klick-log-symlink-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).unwrap();
        let victim = base.join("victim.txt");
        // Past the rotation cap, so the truncate fallback is
        // exercised too, not just the append.
        std::fs::write(&victim, vec![b'x'; 70_000]).unwrap();
        let log = base.join("klick.log");
        std::os::unix::fs::symlink(&victim, &log).unwrap();
        append_log(&log, "hello");
        assert_eq!(std::fs::read(&victim).unwrap(), vec![b'x'; 70_000]);
        assert!(!log.symlink_metadata().unwrap().file_type().is_symlink());
        assert!(std::fs::read_to_string(&log).unwrap().contains("hello"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn long_messages_are_capped() {
        // A TOML parse error can carry a huge snippet; one
        // append must not blow past the rotation cap.
        let huge = "é".repeat(10_000);
        let line = one_line(&huge);
        assert!(line.len() <= 2_048, "len {}", line.len());
        assert!(line.ends_with("[truncated]"), "{line:.40}");
        assert_eq!(one_line("short"), "short");
    }
}
