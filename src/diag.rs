//! Diagnostics: the shipped build has no console
//! (`windows_subsystem = "windows"`), so `eprintln!` goes
//! nowhere — a failed hook spawn or config recovery would leave
//! no trace anywhere. `log` appends one line to a small log file
//! in the config folder, capped by rotation to one backup.
//! Best-effort only: logging must never fail the app.

use std::io::Write;
use std::sync::Mutex;

/// Append one line to the log beside the config file.
pub fn log(msg: &str) {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = crate::config::config_path().with_extension("log");
    // Rotate once past ~64 KB so the file can never grow wild.
    if std::fs::metadata(&path)
        .map(|m| m.len() > 65_536)
        .unwrap_or(false)
        && std::fs::rename(&path, path.with_extension("log.old")).is_err()
    {
        // If the rotation rename keeps failing (the log held
        // open by an editor, a permissions change), appending
        // anyway would grow the file without bound and void
        // the cap above. Fall back to truncating it in place.
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        // Wall-clock prefix: seconds since the epoch. Without
        // it, lines from every launch merge into one
        // undifferentiated stream, and a report like "the
        // trigger died last week" is unanswerable.
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}
