//! GitHub auto-update: check-only by default, install only on the
//! user's click. HTTPS uses Windows WinHTTP (the OS TLS stack): no
//! bundled TLS library, no telemetry. The only requests are a GET of
//! the public latest-release JSON and the release asset the user
//! approves. The settings file and the profiles beside the exe
//! are never read, sent, or touched by anything in this module:
//! an update replaces only the exe itself. A click run is never
//! swapped under: installing waits until clicking has stopped.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

pub const RELEASES_API: &str = "https://api.github.com/repos/iK4w4/Klick/releases/latest";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Argument the freshly installed copy is spawned with: it waits for
/// this copy to free the single-instance claim before starting.
pub const UPDATED_ARG: &str = "--klick-updated";

/// Whether this copy holds the single-instance claim. Set once
/// at startup; false only when the guard itself failed and the
/// copy runs unguarded beside a possible live copy. Update
/// accounting (launch count, sweep, rollback notice, healthy
/// confirmation) belongs to the claim holder alone: an
/// unguarded copy touching it could roll back, confirm, or
/// consume the notice under the live copy.
static CLAIM_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_claim_held(held: bool) {
    CLAIM_HELD.store(held, std::sync::atomic::Ordering::SeqCst);
}

pub fn claim_held() -> bool {
    CLAIM_HELD.load(std::sync::atomic::Ordering::SeqCst)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// Lowercase hex SHA-256 from GitHub's asset digest, when present.
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    /// Release page on GitHub, for the View release button. Only a
    /// github.com URL from the API is kept; anything else is empty
    /// and the button falls back to the releases index.
    pub html_url: String,
    /// Installable exe asset, when the release carries one. A
    /// release without it can still be reported (up to date, or
    /// newer with a View release link) instead of erroring the
    /// whole check.
    pub asset: Option<ReleaseAsset>,
    pub draft: bool,
    pub prerelease: bool,
}

/// Whether a release may be offered over `current`: strictly
/// newer (never a downgrade or the same version), never a draft,
/// and a prerelease only to a copy that is itself a prerelease.
pub fn update_offered(release: &Release, current: &str) -> bool {
    if release.draft || !is_newer(&release.version, current) {
        return false;
    }
    // The tag suffix counts too: a beta tag whose prerelease
    // box was left unticked is still a prerelease.
    let tag_is_pre = parse_version(&release.version).is_some_and(|(_, pre)| pre);
    if release.prerelease || tag_is_pre {
        let current_is_pre = parse_version(current).is_some_and(|(_, pre)| pre);
        if !current_is_pre {
            return false;
        }
    }
    true
}

/// Where View release goes when the API gave no usable page URL.
pub const RELEASES_PAGE: &str = "https://github.com/iK4w4/Klick/releases";

/// Strip the single optional leading v/V from a version tag.
fn strip_version_prefix(s: &str) -> &str {
    s.strip_prefix(['v', 'V']).unwrap_or(s)
}

/// Parse "v1.2.3" / "1.2" / "1.2.3-beta" into comparable parts.
/// A pre-release suffix sorts before the plain release.
pub fn parse_version(s: &str) -> Option<(Vec<u64>, bool)> {
    let (parts, pre) = parse_version_full(s)?;
    Some((parts, pre.is_some()))
}

/// Core parts plus the prerelease identifiers, semver-style:
/// "2.2.0-beta.2" -> ([2, 2, 0], Some(["beta", "2"])). Build
/// metadata after '+' is ignored, as semver requires.
fn parse_version_full(s: &str) -> Option<(Vec<u64>, Option<Vec<String>>)> {
    // A real version is short; a huge tag is not one, and
    // echoing it into the UI/log would bury the message.
    if s.trim().len() > 64 {
        return None;
    }
    // One leading v only: trim_start_matches stripped every
    // one, so a tag like "vv0.5.0" parsed as 0.5.0.
    let s = strip_version_prefix(s.trim());
    // Build metadata is ignored for ordering, but it is still
    // validated: semver allows only dot-separated
    // [0-9A-Za-z-] identifiers there. Accepting anything
    // (a newline, say) let a tag parse as a plain version
    // and then corrupt the line-based pending marker, which
    // silently stopped rollback counting.
    let s = match s.split_once('+') {
        Some((core, metadata)) => {
            if metadata.is_empty()
                || metadata.split('.').any(|id| {
                    id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            {
                return None;
            }
            core
        }
        None => s,
    };
    let (core, pre) = match s.split_once('-') {
        Some((c, suffix)) => {
            if suffix.is_empty()
                || !suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            {
                return None;
            }
            (
                c,
                Some(suffix.split('.').map(str::to_string).collect::<Vec<_>>()),
            )
        }
        None => (s, None),
    };
    if pre
        .as_ref()
        .is_some_and(|ids| ids.iter().any(|id| id.is_empty()))
    {
        return None;
    }
    let mut parts = Vec::new();
    for p in core.split('.') {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        parts.push(p.parse::<u64>().ok()?);
    }
    if parts.is_empty() {
        return None;
    }
    Some((parts, pre))
}

pub fn version_cmp(a: &str, b: &str) -> Option<Ordering> {
    let (mut pa, prea) = parse_version_full(a)?;
    let (mut pb, preb) = parse_version_full(b)?;
    let n = pa.len().max(pb.len());
    pa.resize(n, 0);
    pb.resize(n, 0);
    Some(match pa.cmp(&pb) {
        Ordering::Equal => match (prea, preb) {
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(a_ids), Some(b_ids)) => cmp_prerelease(&a_ids, &b_ids),
            (None, None) => Ordering::Equal,
        },
        other => other,
    })
}

/// Semver prerelease order: numeric identifiers compare as
/// numbers and sort before text ones; a shorter list that is a
/// prefix of the longer sorts first. So alpha < alpha.1 <
/// alpha.beta < beta < beta.2 < beta.11 < rc.1.
fn cmp_prerelease(a: &[String], b: &[String]) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        // Numeric identifiers compare as numbers at any
        // length: parsing into u64 ranked a number past u64
        // as text, so 999... sorted above 1000....
        let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let ord = match (numeric(x), numeric(y)) {
            (true, true) => {
                let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                x.len().cmp(&y.len()).then_with(|| x.cmp(y))
            }
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    version_cmp(candidate, current) == Some(Ordering::Greater)
}

/// Pick the installable asset: the exact Klick.exe only. Any
/// other exe in a release is not this app and is never installed.
/// A .7z-only release cannot self-install standalone (no archiver is
/// bundled or called), so it is reported honestly instead of faked.
pub fn pick_asset(assets: &[ReleaseAsset]) -> Option<ReleaseAsset> {
    assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("Klick.exe"))
        .cloned()
}

/// Hosts an update URL may ever name: GitHub's API, release download
/// and asset CDN hosts. Anything else is rejected before any request,
/// so crafted release data cannot point the installer elsewhere.
/// Characters a real GitHub URL never carries unencoded: a
/// space, a control character, a quote or a backslash in the
/// address would make its meaning depend on how WinHTTP or
/// the browser re-parses it, not on the check done here.
fn url_text_ok(url: &str) -> bool {
    url.bytes()
        .all(|b| b > 0x20 && b != 0x7f && !matches!(b, b'\\' | b'"' | b'<' | b'>' | b'`'))
}

pub fn update_url_allowed(url: &str) -> bool {
    if !url_text_ok(url) {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let (host, path) = match rest.split_once('/') {
        Some((h, p)) => (h, p),
        None => (rest, ""),
    };
    // A "." or ".." path segment (raw or %-encoded) passes
    // the repo-prefix check below, but the browser/WinHTTP
    // normalizes it away before the request:
    // github.com/iK4w4/Klick/../../other is other, not Klick.
    // The query/fragment is not path, so it is not checked
    // (signed CDN URLs carry %-escapes there legitimately).
    let path_only = path.split(['?', '#']).next().unwrap_or(path);
    if path_only.split('/').any(|seg| {
        [".", "..", "%2e", ".%2e", "%2e.", "%2e%2e"]
            .iter()
            .any(|dot| seg.eq_ignore_ascii_case(dot))
    }) {
        return false;
    }
    match host {
        // This repo only: another repo's release asset is not
        // Klick, whatever its name or checksum says.
        "api.github.com" => path.starts_with("repos/iK4w4/Klick/"),
        "github.com" => path.starts_with("iK4w4/Klick/"),
        // Signed asset CDN URLs carry no repo path; the
        // SHA-256 from the API digest binds those bytes.
        "objects.githubusercontent.com" | "release-assets.githubusercontent.com" => true,
        _ => false,
    }
}

pub fn parse_release_json(text: &str) -> Result<Release, String> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "release data unreadable".to_string())?;
    // Draft/prerelease are recorded, not errors: update_offered
    // decides, so a manual check can still answer "up to date"
    // instead of failing on a release that was never for it.
    let draft = v.get("draft").and_then(|d| d.as_bool()) == Some(true);
    let prerelease = v.get("prerelease").and_then(|d| d.as_bool()) == Some(true);
    let tag = v
        .get("tag_name")
        .and_then(|t| t.as_str())
        .ok_or("release has no version tag")?;
    if tag.len() > 64 {
        return Err("release tag is not a version".into());
    }
    if parse_version(tag).is_none() {
        return Err(format!("release tag '{tag}' is not a version"));
    }
    let notes = v
        .get("body")
        .and_then(|b| b.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(12000)
        .collect::<String>();
    let mut assets = Vec::new();
    if let Some(list) = v.get("assets").and_then(|a| a.as_array()) {
        for a in list {
            let (Some(name), Some(url)) = (
                a.get("name").and_then(|n| n.as_str()),
                a.get("browser_download_url").and_then(|u| u.as_str()),
            ) else {
                continue;
            };
            if !update_url_allowed(url) {
                continue;
            }
            let sha256 = a
                .get("digest")
                .and_then(|d| d.as_str())
                .and_then(|d| d.strip_prefix("sha256:"))
                .map(|d| d.to_ascii_lowercase())
                .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()));
            assets.push(ReleaseAsset {
                name: name.to_string(),
                url: url.to_string(),
                size: a.get("size").and_then(|s| s.as_u64()).unwrap_or(0),
                sha256,
            });
        }
    }
    // The asset's SHA-256 comes from the API digest field only.
    // A release whose asset has no digest can be reported, but
    // verify_download refuses to install it unverified.
    let asset = pick_asset(&assets);
    let html_url = v
        .get("html_url")
        .and_then(|u| u.as_str())
        .filter(|u| u.starts_with("https://github.com/iK4w4/Klick/") && update_url_allowed(u))
        .unwrap_or(RELEASES_PAGE)
        .to_string();
    Ok(Release {
        version: strip_version_prefix(tag.trim()).to_string(),
        notes,
        html_url,
        asset,
        draft,
        prerelease,
    })
}

// --- Release notes: markdown subset -> styled blocks ---
// Release notes are markdown. Dumping them raw put "##" and "**" on
// screen; parsing the small subset GitHub notes actually use
// (headings, bullets, bold, code, links) lets the dialog render
// them as styled text. Anything unrecognised degrades to plain text,
// never to visible markup.

#[derive(Clone, Debug, PartialEq)]
pub struct NoteSpan {
    pub text: String,
    pub bold: bool,
    pub code: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NoteBlock {
    /// "# ..." / "## ..." line, e.g. "What's different since 0.2.0".
    Heading(String),
    /// "### ..." line, e.g. Added / Changed / Fixed.
    Section(String),
    Bullet(Vec<NoteSpan>),
    Para(Vec<NoteSpan>),
}

/// Inline markup: **bold** / __bold__, `code`, [text](url) -> text,
/// *italic* and _italic_ -> plain. Unclosed markers stay literal.
pub fn parse_note_spans(text: &str) -> Vec<NoteSpan> {
    let mut spans: Vec<NoteSpan> = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    // Once a '[' finds no "](...)" ahead of it, no later '['
    // can either (its search space is a suffix of this one).
    // Without this, notes full of brackets rescanned the
    // whole tail per bracket — quadratic in the 12 000-char
    // notes cap, and this runs per frame while the dialog
    // is open.
    let mut link_dead = false;
    while !rest.is_empty() {
        let mut consumed = false;
        let bold_marker = if rest.starts_with("**") {
            Some("**")
        } else if rest.starts_with("__") {
            Some("__")
        } else {
            None
        };
        if let Some(marker) = bold_marker {
            let after = &rest[marker.len()..];
            if let Some(end) = after.find(marker).filter(|&e| e > 0) {
                if !plain.is_empty() {
                    spans.push(NoteSpan {
                        text: std::mem::take(&mut plain),
                        bold: false,
                        code: false,
                    });
                }
                spans.push(NoteSpan {
                    text: after[..end].to_string(),
                    bold: true,
                    code: false,
                });
                rest = &after[end + 2..];
                consumed = true;
            }
        } else if let Some(after) = rest.strip_prefix('`') {
            if let Some(end) = after.find('`').filter(|&e| e > 0) {
                if !plain.is_empty() {
                    spans.push(NoteSpan {
                        text: std::mem::take(&mut plain),
                        bold: false,
                        code: false,
                    });
                }
                spans.push(NoteSpan {
                    text: after[..end].to_string(),
                    bold: false,
                    code: true,
                });
                rest = &after[end + 1..];
                consumed = true;
            }
        } else if rest.starts_with('[') && !link_dead {
            match rest.find("](") {
                Some(close) => match rest[close + 2..].find(')') {
                    Some(end) => {
                        plain.push_str(&rest[1..close]);
                        rest = &rest[close + 2 + end + 1..];
                        consumed = true;
                    }
                    None => link_dead = true,
                },
                None => link_dead = true,
            }
        } else if rest.starts_with('*') {
            let after = &rest[1..];
            if !after.starts_with('*') {
                if let Some(end) = after.find('*').filter(|&e| e > 0) {
                    let inner = &after[..end];
                    if !inner.contains(char::is_whitespace) {
                        plain.push_str(inner);
                        rest = &after[end + 1..];
                        consumed = true;
                    }
                }
            }
        } else if rest.starts_with('_') {
            // Underscore emphasis never starts or ends inside
            // a word (the CommonMark rule): without it, the
            // underscores were stripped out of identifiers
            // like minimize_to_tray_on_close in the notes.
            let prev = plain
                .chars()
                .last()
                .or_else(|| spans.last().and_then(|s| s.text.chars().last()));
            if prev.is_none_or(|c| !c.is_alphanumeric()) {
                let after = &rest[1..];
                let mut search = 0;
                // Whitespace in the inner text disqualifies
                // this candidate and every later one (their
                // inner text only grows), so track it
                // incrementally instead of rescanning the
                // whole inner text per candidate — that was
                // quadratic on underscore-heavy notes.
                let mut scanned = 0;
                let mut inner_has_ws = false;
                while let Some(rel) = after[search..].find('_') {
                    let end = search + rel;
                    if !inner_has_ws {
                        inner_has_ws = after[scanned..end].contains(char::is_whitespace);
                        scanned = end;
                    }
                    if inner_has_ws {
                        break;
                    }
                    let inner = &after[..end];
                    let next = after[end + 1..].chars().next();
                    if end > 0 && next.is_none_or(|c| !c.is_alphanumeric()) {
                        plain.push_str(inner);
                        rest = &after[end + 1..];
                        consumed = true;
                        break;
                    }
                    search = end + 1;
                }
            }
        }
        if !consumed {
            let ch = rest.chars().next().unwrap();
            plain.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    if !plain.is_empty() {
        spans.push(NoteSpan {
            text: plain,
            bold: false,
            code: false,
        });
    }
    spans
}

/// Whole notes -> blocks. Wrapped continuation lines join the bullet
/// or paragraph above them; blank lines, rules and HTML comments are
/// dropped. Heading text is plain (markup stripped).
pub fn parse_notes(notes: &str) -> Vec<NoteBlock> {
    let mut blocks: Vec<NoteBlock> = Vec::new();
    for raw in notes.lines() {
        let line = raw.trim();
        if line.is_empty() || line == "---" || line == "***" || line.starts_with("<!--") {
            continue;
        }
        let plain_of = |t: &str| {
            parse_note_spans(t)
                .into_iter()
                .map(|s| s.text)
                .collect::<String>()
                .trim()
                .to_string()
        };
        if let Some(t) = line.strip_prefix("### ") {
            blocks.push(NoteBlock::Section(plain_of(t)));
        } else if let Some(t) = line.strip_prefix("## ").or_else(|| line.strip_prefix("# ")) {
            blocks.push(NoteBlock::Heading(plain_of(t)));
        } else if let Some(t) = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("+ "))
        {
            blocks.push(NoteBlock::Bullet(parse_note_spans(t.trim())));
        } else if let Some(last) = blocks.last_mut() {
            // Continuation of the block above (wrapped bullet/para).
            let extra = parse_note_spans(line);
            match last {
                NoteBlock::Bullet(spans) | NoteBlock::Para(spans) => {
                    spans.push(NoteSpan {
                        text: " ".into(),
                        bold: false,
                        code: false,
                    });
                    spans.extend(extra);
                }
                _ => blocks.push(NoteBlock::Para(extra)),
            }
        } else {
            blocks.push(NoteBlock::Para(parse_note_spans(line)));
        }
    }
    blocks
}

// --- Notification policy ---
// Ask once per version with a banner; after Later, that version only
// keeps the quiet Settings entry. A newer version banners again. With
// update checks off there is no nag at all, unless the user just
// asked by hand (manual check), which always answers.

pub fn update_banner_visible(
    release_version: Option<&str>,
    dismissed_version: &str,
    checks_enabled: bool,
    found_manually: bool,
) -> bool {
    let Some(version) = release_version else {
        return false;
    };
    if version == dismissed_version {
        return false;
    }
    checks_enabled || found_manually
}

/// Download/install phases the UI reports, in order. Progress is
/// real bytes read over the asset size from the release data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UpdateProgress {
    Downloading { done: u64, total: u64 },
    Verifying,
    Installing,
}

/// SHA-256 hex, via the small pure-Rust sha2 crate.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(data))
}

/// MZ header plus a PE signature at the header's own offset.
pub fn is_pe_exe(bytes: &[u8]) -> bool {
    if bytes.len() < 64 || &bytes[..2] != b"MZ" {
        return false;
    }
    let off = u32::from_le_bytes([bytes[60], bytes[61], bytes[62], bytes[63]]) as usize;
    bytes.get(off..off + 4) == Some(b"PE\0\0".as_slice())
}

/// Known before any byte moves: a digest to check against and
/// a plausible size. Without both, installing can only fail,
/// so the dialog and the worker refuse up front instead of
/// downloading first.
pub fn asset_installable(asset: &ReleaseAsset) -> bool {
    asset_install_block(asset).is_none()
}

/// Why this asset cannot install here, in plain words, or
/// `None` when it can. Each cause named accurately: a
/// missing checksum, a size that is not a plausible exe, and
/// a size past the download limit are different problems.
pub fn asset_install_block(asset: &ReleaseAsset) -> Option<String> {
    if asset.sha256.is_none() {
        return Some(
            "this release has no SHA-256 checksum for Klick.exe, so it cannot be checked here; use View release to download it by hand"
                .into(),
        );
    }
    if asset.size < 100_000 {
        return Some(format!(
            "the Klick.exe in this release is only {} bytes, too small to be the app; use View release to download it by hand",
            asset.size
        ));
    }
    if asset.size > 64 * 1024 * 1024 {
        return Some(format!(
            "the Klick.exe in this release is {} bytes, over the {}-byte limit for installing here; use View release to download it by hand",
            asset.size,
            64 * 1024 * 1024
        ));
    }
    None
}

pub fn verify_download(bytes: &[u8], asset: &ReleaseAsset) -> Result<(), String> {
    // No digest, no install: size and MZ magic alone never prove the
    // download is the release asset.
    let Some(want) = &asset.sha256 else {
        return Err(
            "this release has no SHA-256 checksum, so the download cannot be checked; nothing was installed"
                .into(),
        );
    };
    if bytes.len() as u64 > asset.size {
        return Err(format!(
            "the download is larger than the release said ({} bytes, expected {}); nothing was installed",
            bytes.len(),
            asset.size
        ));
    }
    if asset.size == 0 || bytes.len() as u64 != asset.size {
        return Err(format!(
            "the download did not finish ({} of {} bytes); nothing was installed",
            bytes.len(),
            asset.size
        ));
    }
    if !(100_000..=64 * 1024 * 1024).contains(&bytes.len()) {
        return Err("the download is not a plausible Klick.exe; nothing was installed".into());
    }
    if !is_pe_exe(bytes) {
        return Err("the download is not a Windows program; nothing was installed".into());
    }
    if sha256_hex(bytes) != *want {
        return Err("the download does not match its SHA-256 checksum, so it was thrown away; nothing was installed".into());
    }
    Ok(())
}

/// Read a small marker/pointer file with a hard cap and BOM
/// tolerance: an unbounded read of a planted huge file, or a BOM
/// from a text editor, must not break or hang the update flow.
pub fn read_small_text(path: &Path, cap: usize) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(cap as u64 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > cap {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    Some(text.trim_start_matches('\u{feff}').to_string())
}

/// Write a marker file atomically (temp file beside it, synced,
/// renamed over): a crash or power loss mid-write can never
/// leave a torn marker that reads as "not ours". A pre-planted
/// symlink at the marker path is removed first, never followed.
fn write_marker(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static MARKER_COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            std::fs::remove_file(path)
                .map_err(|e| format!("could not replace marker link {}: {e}", path.display()))?;
        } else if !meta.is_file() {
            return Err(format!("marker path {} is not a file", path.display()));
        }
    }
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(format!(
        ".tmp-{}-{}",
        std::process::id(),
        MARKER_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = PathBuf::from(tmp_os);
    let written = (|| -> Result<(), String> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("could not write marker {}: {e}", path.display()))?;
        file.write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("could not write marker {}: {e}", path.display()))
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not write marker {}: {e}", path.display())
    })
}

/// Existence that also sees a dangling symlink: `Path::exists`
/// is false for one, and renaming onto its path still fails.
fn path_present(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

pub fn old_exe_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_os_string();
    s.push(".old");
    PathBuf::from(s)
}

/// Copy `src` onto `dst`, flush it to disk, and prove the
/// bytes that landed match `want_sha256`. The rename path
/// needs none of this (same bytes, already verified staged);
/// a copy is new bytes on disk, so it is synced and
/// re-verified before it may be called installed.
fn copy_verified(src: &Path, dst: &Path, want_sha256: &str) -> Result<(), String> {
    std::fs::copy(src, dst).map_err(|e| format!("could not copy the new exe into place: {e}"))?;
    // Sync through a write handle (FlushFileBuffers on
    // Windows wants one), then read back and hash: what is
    // on disk is what gets checked, not what copy reported.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(dst)
        .map_err(|e| format!("could not open the copied exe to check it: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("could not flush the copied exe to disk: {e}"))?;
    drop(file);
    let landed =
        std::fs::read(dst).map_err(|e| format!("could not read back the copied exe: {e}"))?;
    if sha256_hex(&landed) != want_sha256 {
        return Err(
            "the copied exe does not match its SHA-256 checksum; nothing was installed".into(),
        );
    }
    Ok(())
}

/// Replace `exe` with `new_exe`: running exe -> .old, new -> exe.
/// On any failure the original is restored. Caller restarts afterwards;
/// the .old file is cleaned on next launch (it is the running image
/// until then, so it cannot be deleted now).
/// `want_sha256` is the verified digest of `new_exe`; the
/// copy fallback (rename refused) re-proves it on the landed
/// bytes. Known window, accepted for now: between the two
/// renames there is briefly no exe at `exe` — closing that
/// needs a ReplaceFileW redesign, not a tweak here.
pub fn replace_exe(exe: &Path, new_exe: &Path, want_sha256: &str) -> Result<(), String> {
    let old = old_exe_path(exe);
    let marker = old_marker_path(exe);
    let marker_ours =
        read_small_text(&marker, 1024).is_some_and(|text| text.trim() == "klick update");
    // An unmarked .old file is not ours to delete: it may be the
    // user's own copy. Stop before touching anything and name it.
    if path_present(&old) && !marker_ours {
        return Err(format!(
            "{} already exists and was not left by an update; move or delete it, then retry. Nothing was changed",
            old.display()
        ));
    }
    if path_present(&old) {
        std::fs::remove_file(&old).map_err(|e| {
            format!(
                "could not remove previous update copy {}: {e}",
                old.display()
            )
        })?;
    }
    // Marker first, so a crash after the rename still proves the
    // .old file is ours; a marker failure aborts before the exe
    // moves, never after.
    write_marker(&marker, "klick update")?;
    if let Err(e) = std::fs::rename(exe, &old) {
        if !marker_ours {
            let _ = std::fs::remove_file(&marker);
        }
        return Err(format!("could not move current exe aside: {e}"));
    }
    match std::fs::rename(new_exe, exe).or_else(|_| {
        copy_verified(new_exe, exe, want_sha256)
            .and_then(|()| std::fs::remove_file(new_exe).or(Ok(())))
    }) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Restore, and say plainly if the restore itself failed
            // instead of claiming the original is back.
            let _ = std::fs::remove_file(exe);
            match std::fs::rename(&old, exe) {
                Ok(()) => {
                    let _ = std::fs::remove_file(&marker);
                    Err(format!("could not install new exe, original restored: {e}"))
                }
                Err(restore) => Err(format!(
                    "could not install new exe ({e}) and could not restore the original ({restore}); the previous exe is at {} - rename it back to {}",
                    old.display(),
                    exe.display()
                )),
            }
        }
    }
}
fn old_marker_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_os_string();
    s.push(".old.marker");
    PathBuf::from(s)
}

/// Delete the previous exe left by an update, only when the update
/// itself left its marker: a user file that happens to share the
/// .old name is never deleted.
fn cleanup_old_exe_at(exe: &Path) {
    let marker = old_marker_path(exe);
    let ours = read_small_text(&marker, 1024).is_some_and(|text| text.trim() == "klick update");
    if !ours {
        return;
    }
    let old = old_exe_path(exe);
    // The marker goes only when the old exe is actually gone:
    // removing it after a failed delete orphaned the .old file
    // forever, with no proof left that it was ours.
    if !path_present(&old) || std::fs::remove_file(&old).is_ok() {
        let _ = std::fs::remove_file(marker);
    }
}

// --- Update relaunch: pending marker + rollback ---
// Sequence: old copy downloads, verifies, swaps exe (old -> .old,
// new -> exe), writes this marker, spawns the new exe with
// UPDATED_ARG, then closes cleanly. The new copy waits for the
// single-instance claim, starts, and after running healthily
// for a few seconds clears the marker and deletes .old. If
// the new exe cannot start, the marker survives: each launch bumps
// its attempt count, and after MAX_UPDATE_ATTEMPTS launches that
// never confirmed, the launch rolls back to .old and
// spawns that instead. Never an "already open" dead end, never a
// silently broken install.

#[cfg_attr(not(windows), allow(dead_code))]
pub const MAX_UPDATE_ATTEMPTS: u32 = 3;

fn pending_marker_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_os_string();
    s.push(".update-pending");
    PathBuf::from(s)
}

/// Marker content: our prefix, target version, launch attempts,
/// and an optional "confirmed" line once the new copy ran
/// healthily. Anything else at that path is not ours and is never
/// acted on.
pub fn write_pending_marker(exe: &Path, version: &str) -> Result<(), String> {
    write_marker(
        &pending_marker_path(exe),
        &format!("klick update pending\n{version}\n0\n"),
    )
}

fn read_pending_marker(exe: &Path) -> Option<(String, u32, bool)> {
    let text = read_small_text(&pending_marker_path(exe), 1024)?;
    let mut lines = text.lines();
    if lines.next()?.trim() != "klick update pending" {
        return None;
    }
    let version = lines.next()?.trim().to_string();
    let attempts = lines.next()?.trim().parse::<u32>().ok()?;
    let confirmed = lines.next().is_some_and(|l| l.trim() == "confirmed");
    Some((version, attempts, confirmed))
}

/// Called once per launch before the UI starts. Returns true when
/// this launch rolled back to the previous exe (caller spawns the
/// restored exe with UPDATED_ARG and exits without opening a window).
/// The marker is bound to its version: it is written before
/// the swap, so a crash before the swap lands leaves it
/// beside the OLD exe. Counting those launches would accrue
/// attempts against a version that never ran, block the
/// retry as "already installed", and could roll back to an
/// even older .old. A marker naming any version but the
/// running one is stale: clear it, count nothing.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn update_launch_attempt(exe: &Path, current: &str) -> bool {
    let Some((version, attempts, confirmed)) = read_pending_marker(exe) else {
        return false;
    };
    if version_cmp(&version, current) != Some(Ordering::Equal) {
        let _ = std::fs::remove_file(pending_marker_path(exe));
        return false;
    }
    if confirmed {
        // A previous launch reached its first frame but could not
        // delete the marker: the update works, never roll it back.
        let _ = std::fs::remove_file(pending_marker_path(exe));
        return false;
    }
    // Saturating: a count at the limit is past the rollback
    // threshold, never a wrap back to zero (or a panic).
    let attempts = attempts.saturating_add(1);
    if attempts > MAX_UPDATE_ATTEMPTS
        && (!path_present(&old_exe_path(exe))
            || !read_small_text(&old_marker_path(exe), 1024)
                .is_some_and(|text| text.trim() == "klick update"))
    {
        // Nothing left to roll back to: clear the stale marker
        // instead of bumping it forever.
        let _ = std::fs::remove_file(pending_marker_path(exe));
        return false;
    }
    if attempts <= MAX_UPDATE_ATTEMPTS {
        // If the count cannot persist, it can never reach the
        // rollback threshold: roll back now instead of letting
        // a broken build launch forever.
        if write_marker(
            &pending_marker_path(exe),
            &format!("klick update pending\n{version}\n{attempts}\n"),
        )
        .is_err()
        {
            return rollback_to_old(exe);
        }
        return false;
    }
    rollback_to_old(exe)
}

/// Restore .old as the exe. The failed new exe is kept beside it as
/// .failed (never deleted blind), the marker is cleared.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn rollback_to_old(exe: &Path) -> bool {
    let old = old_exe_path(exe);
    // Ownership first: an unmarked .old is the user's own file and
    // is never moved over the exe, whatever a pending marker says.
    let ours = read_small_text(&old_marker_path(exe), 1024)
        .is_some_and(|text| text.trim() == "klick update");
    if !ours || !path_present(&old) {
        return false;
    }
    // Keep the failed exe beside the restored one, under the first
    // free .failed name: an existing .failed file is never deleted
    // blind, it may be the user's own copy.
    let failed = {
        let mut candidate = exe.as_os_str().to_os_string();
        candidate.push(".failed");
        let mut path = PathBuf::from(candidate);
        let mut n = 2u32;
        while path_present(&path) && n < 1000 {
            let mut candidate = exe.as_os_str().to_os_string();
            candidate.push(format!(".failed{n}"));
            path = PathBuf::from(candidate);
            n += 1;
        }
        path
    };
    if path_present(&failed) {
        // Every .failed name through .failed999 is taken:
        // renaming onto the last candidate would overwrite a
        // file the never-overwrite guarantee protects. Abort
        // before the notice and any rename; a later launch
        // retries once a name is free.
        crate::diag::log("Klick: rollback held — no free .failed name for the failed exe");
        return false;
    }
    // Plain notice for the restored copy's first start: which
    // version failed, so the rollback is never silent. It is
    // written BEFORE anything moves: if it cannot be written,
    // the rollback does not happen and both markers stay, so
    // a later launch retries instead of the failure being
    // silently dropped with the markers. (A notice left by a
    // rollback whose renames then fail is recognised and
    // discarded by take_rolled_back_notice: it names the
    // version still running.)
    let notice_version = read_pending_marker(exe).map(|(version, _, _)| version);
    if let Some(version) = &notice_version {
        if let Err(e) = write_marker(
            &rolled_back_notice_path(exe),
            &format!("klick update rolled back\n{version}\n"),
        ) {
            crate::diag::log(&format!(
                "Klick: rollback notice could not be written ({e}); rollback held for a later launch"
            ));
            return false;
        }
    }
    if std::fs::rename(exe, &failed).is_err() {
        let _ = std::fs::remove_file(rolled_back_notice_path(exe));
        return false;
    }
    if std::fs::rename(&old, exe).is_err() {
        // Put the new exe back rather than leave no exe at all.
        if std::fs::rename(&failed, exe).is_ok() {
            let _ = std::fs::remove_file(rolled_back_notice_path(exe));
        }
        return false;
    }
    let _ = std::fs::remove_file(pending_marker_path(exe));
    let _ = std::fs::remove_file(old_marker_path(exe));
    true
}

#[cfg_attr(not(windows), allow(dead_code))]
fn rolled_back_notice_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_os_string();
    s.push(".update-rolled-back");
    PathBuf::from(s)
}

/// The version a rollback just undid, once: reading the notice
/// deletes it, so it shows on one start only. A notice that
/// cannot be deleted still reads once here; the caller shows
/// it and the file is retried next start. Only a version
/// newer than the running copy counts: the notice is written
/// before the rollback renames, so one naming the running
/// version (or older) is a rollback that never landed, and
/// claiming it would be a lie.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn take_rolled_back_notice(exe: &Path, current: &str) -> Option<String> {
    let path = rolled_back_notice_path(exe);
    let text = read_small_text(&path, 1024)?;
    let mut lines = text.lines();
    if lines.next()?.trim() != "klick update rolled back" {
        return None;
    }
    let version = lines.next()?.trim().to_string();
    parse_version(&version)?;
    let _ = std::fs::remove_file(&path);
    (version_cmp(&version, current) == Some(Ordering::Greater)).then_some(version)
}

/// The new version has run healthily: the pending marker and
/// the previous exe can go. The rollback copy is deleted only
/// once confirmation is actually recorded — if the marker can
/// neither be removed nor marked confirmed, both stay, so a
/// later launch can still roll back.
pub fn confirm_update_started() {
    if !claim_held() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        if confirm_update_started_at(&exe) {
            cleanup_old_exe_at(&exe);
        }
    }
}

fn confirm_update_started_at(exe: &Path) -> bool {
    let marker = pending_marker_path(exe);
    if !path_present(&marker) {
        return true;
    }
    // Bound to the running version, like the launch count:
    // a marker for another version is not this copy's to
    // confirm (it may be the next update, seen by the copy
    // about to close). Leave it and the rollback copy
    // exactly as they are; the launch-attempt binding
    // clears a truly stale one on a later start.
    if let Some((version, _, _)) = read_pending_marker(exe) {
        if version_cmp(&version, CURRENT_VERSION) != Some(Ordering::Equal) {
            return false;
        }
    }
    if std::fs::remove_file(&marker).is_ok() {
        return true;
    }
    // Marker stuck (locked file): record confirmation inside
    // it, so later launches never roll back a working update
    // just because the marker could not be deleted.
    match read_pending_marker(exe) {
        Some((version, attempts, _)) => write_marker(
            &marker,
            &format!("klick update pending\n{version}\n{attempts}\nconfirmed\n"),
        )
        .is_ok(),
        None => false,
    }
}

/// Spawn the freshly installed exe. UPDATED_ARG tells it to wait for
/// this copy to close and free the single-instance mutex.
pub fn relaunch_updated(exe: &Path) -> Result<(), String> {
    std::process::Command::new(exe)
        .arg(UPDATED_ARG)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not reopen the updated app: {e}"))
}

/// Why an install must wait, in plain words, or None when it
/// may start. A live click run blocks installing outright: the
/// exe is never swapped under a run, and the run is never
/// stopped behind the user's back either.
pub fn install_block_reason(running: bool) -> Option<&'static str> {
    if running {
        return Some(
            "Clicking is running. Stop it first, then install the update. Nothing was changed.",
        );
    }
    None
}

/// Refuse a downgrade, the same version, a draft, or a
/// prerelease this copy may not take — checked again at install
/// time, not only when the release was first offered.
pub fn install_guard(release: &Release, current: &str) -> Result<(), String> {
    if update_offered(release, current) {
        Ok(())
    } else {
        Err(format!(
            "version {} is not newer than this copy ({current}); nothing was installed",
            release.version
        ))
    }
}

/// An update is swapped in and still waiting for its first
/// confirmed start: installing again would overwrite the
/// previous exe kept for rollback.
pub fn pending_unconfirmed(exe: &Path) -> Option<String> {
    read_pending_marker(exe).and_then(|(v, _, confirmed)| (!confirmed).then_some(v))
}

/// The `<pid>-<counter>` tail every generated temp name
/// carries (marker temps, write probes, staged exes).
/// Exact grammar, not a prefix: a user file that merely
/// shares the prefix (`Klick.exe.update-pending.tmp-notes`,
/// `Klick-new-backup.exe`) is not litter and must survive
/// the sweep.
fn is_pid_counter_tail(tail: &str) -> bool {
    match tail.split_once('-') {
        Some((pid, counter)) => {
            !pid.is_empty()
                && !counter.is_empty()
                && pid.bytes().all(|b| b.is_ascii_digit())
                && counter.bytes().all(|b| b.is_ascii_digit())
        }
        None => false,
    }
}

fn is_staged_exe_name(name: &str) -> bool {
    name.strip_prefix("Klick-new-")
        .and_then(|rest| rest.strip_suffix(".exe"))
        .is_some_and(is_pid_counter_tail)
}

/// Sweep temp litter a crash mid-write can leave beside the
/// exe: marker temp files (`<marker>.tmp-<pid>-<n>`) and the
/// staging folder's write probes / staged exes. Only our
/// exact name shapes, files only; anything else in the
/// folder is the user's and stays. Called once at launch,
/// after the single-instance claim, so no live copy can be
/// mid-write under it.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn sweep_update_litter(exe: &Path) {
    let Some(dir) = exe.parent() else {
        return;
    };
    let exe_name = exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let marker_tmp_prefixes = [
        format!("{exe_name}.old.marker.tmp-"),
        format!("{exe_name}.update-pending.tmp-"),
        format!("{exe_name}.update-rolled-back.tmp-"),
    ];
    let sweep = |dir: &Path, is_litter: &dyn Fn(&str) -> bool| {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                // Files and links only: a folder with a
                // litter-shaped name is not ours to remove.
                let is_file = entry
                    .file_type()
                    .map(|t| t.is_file() || t.is_symlink())
                    .unwrap_or(false);
                if is_file && is_litter(&name) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    };
    sweep(dir, &|name| {
        marker_tmp_prefixes.iter().any(|p| {
            name.strip_prefix(p.as_str())
                .is_some_and(is_pid_counter_tail)
        })
    });
    sweep(&dir.join("Klick-update"), &|name| {
        name.strip_prefix(".write-probe-")
            .is_some_and(is_pid_counter_tail)
            || is_staged_exe_name(name)
    });
}

pub fn check_latest() -> Result<Release, String> {
    #[cfg(debug_assertions)]
    if let Some(body) = mock_body(RELEASES_API) {
        let text = String::from_utf8(body?).map_err(|_| "release data is not text".to_string())?;
        return parse_release_json(&text);
    }
    let body = https_get(RELEASES_API, 2 * 1024 * 1024, 0, &mut |_, _| true)?;
    let text = String::from_utf8(body).map_err(|_| "release data is not text".to_string())?;
    parse_release_json(&text)
}

fn staging_dir(exe: &Path) -> Result<PathBuf, String> {
    Ok(exe
        .parent()
        .ok_or("this program has no folder to update in")?
        .join("Klick-update"))
}

/// Make the staging folder and prove the app folder is writable
/// with a probe file, sweeping staged exes a crashed earlier
/// attempt left behind. A planted link at the folder path is
/// removed, never written through.
fn prepare_staging_dir(dir: &Path) -> Result<(), String> {
    if let Ok(meta) = std::fs::symlink_metadata(dir) {
        if meta.file_type().is_symlink() {
            std::fs::remove_file(dir).map_err(|e| {
                format!(
                    "could not clear the update folder link {}: {e}",
                    dir.display()
                )
            })?;
        } else if !meta.is_dir() {
            return Err(format!(
                "{} exists and is not a folder; move it away, then retry. Nothing was changed",
                dir.display()
            ));
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| {
        format!(
            "the folder Klick is in cannot be written to ({e}). Move Klick.exe to a folder you can write to, then retry. Nothing was changed"
        )
    })?;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_staged_exe_name(&name) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    use std::sync::atomic::{AtomicU64, Ordering};
    static PROBE_COUNTER: AtomicU64 = AtomicU64::new(0);
    let probe = dir.join(format!(
        ".write-probe-{}-{}",
        std::process::id(),
        PROBE_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .and_then(|f| f.sync_all());
    let _ = std::fs::remove_file(&probe);
    written.map_err(|e| {
        format!(
            "the folder Klick is in cannot be written to ({e}). Move Klick.exe to a folder you can write to, then retry. Nothing was changed"
        )
    })
}

/// Download + verify + install, reporting real phases: bytes downloaded over the asset size,
/// then verifying, then installing. The UI shows these instead of a
/// dead "Downloading..." label with no end in sight.
pub fn download_and_install_progress(
    release: &Release,
    progress: &mut dyn FnMut(UpdateProgress) -> bool,
    claim_install: &dyn Fn() -> bool,
) -> Result<PathBuf, String> {
    install_guard(release, CURRENT_VERSION)?;
    let asset = release.asset.as_ref().ok_or(
        "this release has no Klick.exe to install; use View release to download it by hand",
    )?;
    if let Some(block) = asset_install_block(asset) {
        return Err(block);
    }
    let exe = std::env::current_exe()
        .map_err(|e| format!("could not find this program's own file: {e}"))?;
    if let Some(pending) = pending_unconfirmed(&exe) {
        return Err(format!(
            "version {pending} is already installed; close and open Klick to use it"
        ));
    }
    // Read-only folder fails here, before any download, with the
    // fix named — never halfway through the swap.
    let dir = staging_dir(&exe)?;
    prepare_staging_dir(&dir)?;
    // The empty staging folder goes away on every exit path,
    // not only on success (remove_dir only removes it empty).
    struct StagingGuard(PathBuf);
    impl Drop for StagingGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    let _staging_guard = StagingGuard(dir.clone());
    let total = asset.size;
    if !progress(UpdateProgress::Downloading { done: 0, total }) {
        return Err("cancelled".into());
    }
    #[cfg(debug_assertions)]
    let mock = mock_body(&asset.url);
    #[cfg(not(debug_assertions))]
    let mock: Option<Result<Vec<u8>, String>> = None;
    let bytes = match mock {
        Some(bytes) => {
            let bytes = bytes?;
            if !progress(UpdateProgress::Downloading {
                done: (bytes.len() as u64).min(total),
                total,
            }) {
                return Err("cancelled".into());
            }
            bytes
        }
        // The cap is the asset's exact size: one byte over
        // is not the release asset, whatever it claims, and
        // progress can never pass 100% on the way to finding
        // that out. (verify_download still re-checks size
        // and hash on the landed bytes.)
        None => https_get(&asset.url, total as usize, total, &mut |done, total| {
            progress(UpdateProgress::Downloading {
                done: done.min(total),
                total,
            })
        })?,
    };
    if !progress(UpdateProgress::Verifying) {
        return Err("cancelled".into());
    }
    verify_download(&bytes, asset)?;
    // Unique staging name, created exclusively: a pre-planted file or
    // junction at a predictable path is never written through.
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    static STAGE_COUNTER: AtomicU64 = AtomicU64::new(0);
    let staged = dir.join(format!(
        "Klick-new-{}-{}.exe",
        std::process::id(),
        STAGE_COUNTER.fetch_add(1, AtomicOrdering::Relaxed)
    ));
    let write_staged = (|| -> Result<(), String> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)
            .map_err(|e| format!("could not write the update beside the app: {e}"))?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("could not write the update beside the app: {e}"))
    })();
    if let Err(e) = write_staged {
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }
    // Re-verify the staged file from disk, not just the bytes in
    // memory, so what gets installed is what was checked.
    let staged_bytes = match std::fs::read(&staged) {
        Ok(bytes) => bytes,
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            return Err(format!("could not read back the downloaded update: {e}"));
        }
    };
    if let Err(e) = verify_download(&staged_bytes, asset) {
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }
    // A run may have started (hotkey, tray) while the download
    // was in flight: claim the exe under the run lock, so the
    // swap and a run start can never interleave.
    if !claim_install() {
        let _ = std::fs::remove_file(&staged);
        return Err(
            "clicking started while the update downloaded, so it was not installed; stop clicking and try again"
                .into(),
        );
    }
    if !progress(UpdateProgress::Installing) {
        let _ = std::fs::remove_file(&staged);
        return Err("cancelled".into());
    }
    // The rollback marker goes down BEFORE the swap: a crash or
    // power loss after it still leaves a guarded install, and a
    // marker that cannot be written aborts with nothing changed
    // instead of landing an unguarded one.
    if let Err(e) = write_pending_marker(&exe, &release.version) {
        let _ = std::fs::remove_file(&staged);
        return Err(format!(
            "the update could not be prepared ({e}); nothing was installed"
        ));
    }
    // asset_install_block above proved the digest exists.
    let want_sha256 = asset.sha256.as_deref().unwrap_or_default();
    if let Err(e) = replace_exe(&exe, &staged, want_sha256) {
        // The original exe is back (or named in the error): the
        // marker must not claim a pending update that never
        // landed, or it would block the retry.
        let _ = std::fs::remove_file(pending_marker_path(&exe));
        let _ = std::fs::remove_file(&staged);
        return Err(e);
    }
    let _ = std::fs::remove_dir(&dir);
    Ok(exe)
}

/// Plain words for a non-success HTTP status, or `None` for
/// success/redirect (handled by the caller). A 403 is not
/// always rate limiting — GitHub also refuses for other
/// reasons — so only 429 is called that.
#[cfg_attr(not(windows), allow(dead_code))]
fn http_status_error(status: u32) -> Option<String> {
    match status {
        200..=299 | 301 | 302 | 303 | 307 | 308 => None,
        404 => Some("no GitHub release found yet".into()),
        429 => Some("GitHub is rate-limiting update checks (HTTP 429); try again later".into()),
        403 => Some("GitHub refused the update request (HTTP 403); try again later".into()),
        _ => Some(format!("GitHub answered HTTP {status}")),
    }
}

#[cfg(windows)]
fn https_get(
    url: &str,
    max_bytes: usize,
    expected_total: u64,
    progress: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<Vec<u8>, String> {
    // Redirects are followed by hand, never by WinHTTP: its
    // automatic following goes to any host, and a redirected
    // release JSON could carry a forged checksum for a forged
    // exe. Every hop must pass the same allowlist as the first
    // URL (the asset download's hop to GitHub's CDN does).
    let mut url = url.to_string();
    for _ in 0..=5 {
        match https_get_once(&url, max_bytes, expected_total, progress)? {
            HttpsReply::Body(bytes) => return Ok(bytes),
            HttpsReply::Redirect(next) => {
                if !update_url_allowed(&next) {
                    return Err("GitHub redirected the update to an address that is not allowed; nothing was installed".into());
                }
                url = next;
            }
        }
    }
    Err("GitHub redirected the update too many times; nothing was installed".into())
}

#[cfg(windows)]
enum HttpsReply {
    Body(Vec<u8>),
    Redirect(String),
}

#[cfg(windows)]
fn https_get_once(
    url: &str,
    max_bytes: usize,
    expected_total: u64,
    progress: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<HttpsReply, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::*;
    if !update_url_allowed(url) {
        return Err("that update address is not allowed".into());
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or("only https update addresses are allowed")?;
    let (host, path) = match rest.split_once('/') {
        Some((h, p)) => (h.to_string(), format!("/{p}")),
        None => (rest.to_string(), "/".to_string()),
    };
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    // Buffers outlive every call below; WinHTTP reads them only
    // during the call, but keeping them named makes that obvious.
    let agent = wide(&format!("Klick/{CURRENT_VERSION}"));
    let host_w = wide(&host);
    let path_w = wide(&path);
    let verb_w = wide("GET");
    // No NUL: WinHttpSendRequest takes the header slice length.
    let headers_w: Vec<u16> =
        "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n"
            .encode_utf16()
            .collect();
    // SAFETY: every PCWSTR points into a named NUL-terminated
    // UTF-16 buffer that outlives the call, and every handle is
    // one this block opened and closes on every path. The read
    // buffer, status word and header buffer are plain locals
    // passed by pointer for the duration of one call each.
    unsafe {
        let session = WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("the update check could not start".into());
        }
        // Slow links: generous receive timeout; progress is per
        // chunk, so a slow download of the exe still reports.
        // Known limits, accepted: Cancel only lands between
        // chunks (a connect/receive already blocked waits out
        // its timeout), and there is no total deadline — a
        // drip-feed under the per-receive timeout can hold a
        // download open, bounded only by the exact size cap.
        let _ = WinHttpSetTimeouts(session, 10000, 10000, 15000, 60000);
        let connect = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), 443, 0);
        if connect.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("could not connect to GitHub (offline?)".into());
        }
        let request = WinHttpOpenRequest(
            connect,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if request.is_null() {
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err("the update check could not start".into());
        }
        // No automatic redirects (see https_get): a 3xx comes
        // back to us with its Location header to check.
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
        if WinHttpSetOption(
            Some(request as *const std::ffi::c_void),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy),
        )
        .is_err()
        {
            // Without this, WinHTTP would follow redirects to
            // any host itself, past the allowlist. Fail closed.
            let _ = WinHttpCloseHandle(request);
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err("the update check could not start".into());
        }
        let sent = WinHttpSendRequest(request, Some(&headers_w), None, 0, 0, 0);
        let result = (|| -> Result<HttpsReply, String> {
            if sent.is_err() || WinHttpReceiveResponse(request, std::ptr::null_mut()).is_err() {
                return Err("no answer from GitHub (offline?)".into());
            }
            let mut status: u32 = 0;
            let mut len = 4u32;
            if WinHttpQueryHeaders(
                request,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut std::ffi::c_void),
                &mut len,
                std::ptr::null_mut(),
            )
            .is_err()
            {
                return Err("no answer from GitHub (offline?)".into());
            }
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                // Location, sized by a first query (the length
                // comes back in bytes, NUL included).
                let mut bytes = 0u32;
                let _ = WinHttpQueryHeaders(
                    request,
                    WINHTTP_QUERY_LOCATION,
                    PCWSTR::null(),
                    None,
                    &mut bytes,
                    std::ptr::null_mut(),
                );
                if bytes == 0 || bytes > 8192 {
                    return Err(format!(
                        "GitHub answered HTTP {status} with no usable address"
                    ));
                }
                let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
                let mut got = bytes;
                if WinHttpQueryHeaders(
                    request,
                    WINHTTP_QUERY_LOCATION,
                    PCWSTR::null(),
                    Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
                    &mut got,
                    std::ptr::null_mut(),
                )
                .is_err()
                {
                    return Err(format!(
                        "GitHub answered HTTP {status} with no usable address"
                    ));
                }
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let next = String::from_utf16_lossy(&buf[..end]);
                return Ok(HttpsReply::Redirect(next));
            }
            if let Some(error) = http_status_error(status) {
                return Err(error);
            }
            let mut out = Vec::new();
            let mut buf = [0u8; 16384];
            loop {
                let mut read: u32 = 0;
                if WinHttpReadData(
                    request,
                    buf.as_mut_ptr() as *mut std::ffi::c_void,
                    buf.len() as u32,
                    &mut read,
                )
                .is_err()
                {
                    return Err("the download was interrupted; nothing was installed".into());
                }
                if read == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..read as usize]);
                if out.len() > max_bytes {
                    return Err(format!(
                        "the download is larger than allowed ({} bytes, limit {}); nothing was installed",
                        out.len(),
                        max_bytes
                    ));
                }
                if !progress(out.len() as u64, expected_total) {
                    return Err("cancelled".into());
                }
            }
            Ok(HttpsReply::Body(out))
        })();
        let _ = WinHttpCloseHandle(request);
        let _ = WinHttpCloseHandle(connect);
        let _ = WinHttpCloseHandle(session);
        result
    }
}

#[cfg(not(windows))]
fn https_get(
    _url: &str,
    _max_bytes: usize,
    _expected_total: u64,
    _progress: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<Vec<u8>, String> {
    Err("updates install on Windows only; download the new version by hand".into())
}

/// Debug-build test hook for the rig: KLICK_UPDATE_MOCK_FILE
/// names a saved release JSON and KLICK_UPDATE_MOCK_ASSET the
/// exe bytes to "download", so the available/progress/install
/// states can be driven without a published newer release.
/// Compiled out of release builds entirely; the shipped exe
/// only ever talks to GitHub.
#[cfg(debug_assertions)]
fn mock_body(url: &str) -> Option<Result<Vec<u8>, String>> {
    let var = if url == RELEASES_API {
        "KLICK_UPDATE_MOCK_FILE"
    } else {
        "KLICK_UPDATE_MOCK_ASSET"
    };
    let path = std::env::var_os(var)?;
    Some(std::fs::read(&path).map_err(|e| {
        format!(
            "mock update file {} unreadable: {e}",
            path.to_string_lossy()
        )
    }))
}

/// Where the update flow stands, as the UI reports it.
#[derive(Clone, Debug, PartialEq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading {
        release: Release,
        done: u64,
        total: u64,
    },
    Verifying {
        release: Release,
    },
    Installing {
        release: Release,
    },
    Failed(String),
}

impl UpdateStatus {
    pub fn busy(&self) -> bool {
        matches!(
            self,
            UpdateStatus::Checking
                | UpdateStatus::Downloading { .. }
                | UpdateStatus::Verifying { .. }
                | UpdateStatus::Installing { .. }
        )
    }
    pub fn release(&self) -> Option<&Release> {
        match self {
            UpdateStatus::Available(r)
            | UpdateStatus::Downloading { release: r, .. }
            | UpdateStatus::Verifying { release: r }
            | UpdateStatus::Installing { release: r } => Some(r),
            _ => None,
        }
    }
    /// One plain line for Settings and the dialog.
    pub fn label(&self) -> String {
        match self {
            UpdateStatus::Idle => format!("Klick {CURRENT_VERSION}"),
            UpdateStatus::Checking => "Checking for updates…".into(),
            UpdateStatus::UpToDate => {
                format!("Klick {CURRENT_VERSION} is up to date")
            }
            UpdateStatus::Available(r) => format!("Klick {} is available", r.version),
            UpdateStatus::Downloading { done, total, .. } => {
                if *total > 0 {
                    format!(
                        "Downloading… {}%",
                        (done.saturating_mul(100) / total).min(100)
                    )
                } else {
                    "Downloading…".into()
                }
            }
            UpdateStatus::Verifying { .. } => "Verifying download…".into(),
            UpdateStatus::Installing { .. } => "Installing…".into(),
            UpdateStatus::Failed(e) => format!("Update failed — {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pe_fixture() -> Vec<u8> {
        let mut bytes = vec![0u8; 200_000];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&128u32.to_le_bytes());
        bytes[128..132].copy_from_slice(b"PE\0\0");
        bytes
    }

    #[test]
    fn version_compare() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0-beta", "0.1.0"));
        assert!(is_newer("0.1.0", "0.1.0-beta"));
        assert!(!is_newer("junk", "0.1.0"));
        assert!(is_newer("2.2.0-beta", "2.2.0-alpha"));
        assert!(is_newer("2.2.0-beta.11", "2.2.0-beta.2"));
        assert!(is_newer("2.2.0-rc.1", "2.2.0-beta.11"));
        assert!(!is_newer("2.2.0-alpha", "2.2.0-alpha.1"));
        assert!(!is_newer("2.2.0+build", "2.2.0"));
        // Numeric, not lexical: 0.4.10 is newer than 0.4.9.
        assert!(is_newer("0.4.10", "0.4.9"));
        assert!(!is_newer("0.4.9", "0.4.10"));
    }

    #[test]
    fn asset_pick_prefers_exact_exe() {
        let mk = |name: &str| ReleaseAsset {
            name: name.into(),
            url: "https://example.invalid/x".into(),
            size: 1,
            sha256: None,
        };
        let assets = vec![mk("Klick.7z"), mk("other.exe"), mk("Klick.exe")];
        assert_eq!(pick_asset(&assets).unwrap().name, "Klick.exe");
        assert!(pick_asset(&[mk("Klick.7z")]).is_none());
        assert!(pick_asset(&[mk("other.exe")]).is_none());
    }

    #[test]
    fn release_json_parses_digest() {
        let text = r#"{"tag_name":"v0.2.0","body":"notes","assets":[
          {"name":"Klick.exe","browser_download_url":"https://github.com/iK4w4/Klick/releases/download/v0.2.0/Klick.exe","size":3,"digest":"sha256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}]}"#;
        let r = parse_release_json(text).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert_eq!(
            r.asset.unwrap().sha256.as_deref(),
            Some(&"a".repeat(64)[..])
        );
    }

    #[test]
    fn release_page_link_stays_in_this_repo() {
        let foreign = r#"{"tag_name":"0.4.4","body":"n","html_url":"https://github.com/other/repo/releases/tag/1","assets":[]}"#;
        assert_eq!(parse_release_json(foreign).unwrap().html_url, RELEASES_PAGE);
        let own = r#"{"tag_name":"0.4.4","body":"n","html_url":"https://github.com/iK4w4/Klick/releases/tag/0.4.4","assets":[]}"#;
        assert_eq!(
            parse_release_json(own).unwrap().html_url,
            "https://github.com/iK4w4/Klick/releases/tag/0.4.4"
        );
    }

    #[test]
    fn sha256_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn download_needs_digest_and_github_host() {
        let bytes = &pe_fixture();
        let no_digest = ReleaseAsset {
            name: "Klick.exe".into(),
            url: "https://github.com/x".into(),
            size: bytes.len() as u64,
            sha256: None,
        };
        assert!(verify_download(bytes, &no_digest).is_err());
        let with_digest = ReleaseAsset {
            sha256: Some(sha256_hex(bytes)),
            ..no_digest.clone()
        };
        assert!(verify_download(bytes, &with_digest).is_ok());
        assert!(update_url_allowed("https://github.com/iK4w4/Klick/x"));
        assert!(update_url_allowed(
            "https://api.github.com/repos/iK4w4/Klick/releases/latest"
        ));
        assert!(update_url_allowed(
            "https://release-assets.githubusercontent.com/x"
        ));
        assert!(!update_url_allowed("https://example.invalid/x"));
        assert!(!update_url_allowed("https://github.com@example.invalid/x"));
        assert!(!update_url_allowed("http://github.com/iK4w4/Klick/x"));
        // Another repo on an allowed host is not Klick.
        assert!(!update_url_allowed(
            "https://github.com/someone-else/Klick/releases/download/v9/Klick.exe"
        ));
        assert!(!update_url_allowed(
            "https://api.github.com/repos/someone-else/Klick/releases/latest"
        ));
        assert!(!update_url_allowed("https://github.com/iK4w4/KlickEvil/x"));
    }

    #[test]
    fn notes_render_without_raw_markdown() {
        let notes = "## What's different since 0.2.0\n\n### Added\n\n- **152 settings** — each with a reason,\n  wrapped onto a second line.\n- See [Releases](https://github.com/x) and `code` and *plain*.\n\n### Fixed\n\n- **GPU counted** — in game.\n";
        let blocks = parse_notes(notes);
        assert_eq!(
            blocks[0],
            NoteBlock::Heading("What's different since 0.2.0".into())
        );
        assert_eq!(blocks[1], NoteBlock::Section("Added".into()));
        let NoteBlock::Bullet(spans) = &blocks[2] else {
            panic!("bullet")
        };
        assert_eq!(spans[0].text, "152 settings");
        assert!(spans[0].bold);
        let joined: String = spans.iter().map(|s| s.text.as_str()).collect();
        assert!(joined.contains("wrapped onto a second line"), "{joined}");
        assert!(!joined.contains("**"));
        let NoteBlock::Bullet(spans) = &blocks[3] else {
            panic!("bullet")
        };
        let joined: String = spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(joined, "See Releases and code and plain.");
        assert!(spans.iter().any(|s| s.code && s.text == "code"));
        assert_eq!(blocks[4], NoteBlock::Section("Fixed".into()));
        // No block anywhere carries visible markup.
        for block in &blocks {
            let text = format!("{block:?}");
            assert!(!text.contains("##") && !text.contains("**"), "{text}");
        }
    }

    #[test]
    fn banner_asks_once_per_version() {
        // New version, checks on: banner.
        assert!(update_banner_visible(Some("0.3.1"), "", true, false));
        // Dismissed that version: no banner.
        assert!(!update_banner_visible(Some("0.3.1"), "0.3.1", true, false));
        // Newer than dismissed: banner again.
        assert!(update_banner_visible(Some("0.3.2"), "0.3.1", true, false));
        // Checks off: no nag; manual find still answers.
        assert!(!update_banner_visible(Some("0.3.1"), "", false, false));
        assert!(update_banner_visible(Some("0.3.1"), "", false, true));
        assert!(!update_banner_visible(None, "", true, true));
    }

    #[test]
    fn pending_update_rolls_back_after_failed_starts() {
        let dir = std::env::temp_dir().join(format!("klick-pend-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Klick.exe");
        std::fs::write(&exe, b"MZ-new").unwrap();
        std::fs::write(old_exe_path(&exe), b"MZ-old").unwrap();
        std::fs::write(old_marker_path(&exe), b"klick update").unwrap();
        write_pending_marker(&exe, "0.3.1").unwrap();
        // Launches that never confirm: first MAX attempts pass.
        for _ in 0..MAX_UPDATE_ATTEMPTS {
            assert!(!update_launch_attempt(&exe, "0.3.1"));
        }
        // Next launch rolls back: old exe restored, new kept aside.
        assert!(update_launch_attempt(&exe, "0.3.1"));
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-old");
        assert_eq!(
            std::fs::read(dir.join("Klick.exe.failed")).unwrap(),
            b"MZ-new"
        );
        assert!(!pending_marker_path(&exe).exists());
        // No marker: ordinary launch, nothing touched.
        assert!(!update_launch_attempt(&exe, "0.3.1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_and_rollback() {
        let dir = std::env::temp_dir().join(format!("klick-upd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Klick.exe");
        let new = dir.join("new.exe");
        std::fs::write(&exe, b"MZ-old").unwrap();
        std::fs::write(&new, b"MZ-new").unwrap();
        replace_exe(&exe, &new, &sha256_hex(b"MZ-new")).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-new");
        assert_eq!(std::fs::read(old_exe_path(&exe)).unwrap(), b"MZ-old");
        // Missing staged file: original must come back.
        assert!(replace_exe(&exe, &dir.join("missing.exe"), &sha256_hex(b"MZ-new")).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn release_without_exe_asset_still_parses() {
        // Up to date (or newer) with no exe attached: the check
        // answers with the version instead of failing outright.
        let text = r#"{"tag_name":"v0.3.1","body":"notes","assets":[]}"#;
        let r = parse_release_json(text).unwrap();
        assert_eq!(r.version, "0.3.1");
        assert!(r.asset.is_none());
        assert!(!is_newer(&r.version, "0.3.1"));
    }

    #[test]
    fn unmarked_old_and_failed_files_are_never_deleted() {
        let dir = std::env::temp_dir().join(format!("klick-unmarked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Klick.exe");
        let new = dir.join("new.exe");
        std::fs::write(&exe, b"MZ-old").unwrap();
        std::fs::write(&new, b"MZ-new").unwrap();
        std::fs::write(old_exe_path(&exe), b"user copy").unwrap();
        // Unmarked .old blocks the install and survives untouched.
        assert!(replace_exe(&exe, &new, &sha256_hex(b"MZ-new")).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-old");
        assert_eq!(std::fs::read(old_exe_path(&exe)).unwrap(), b"user copy");
        // Unmarked .old is never rolled back over the exe either.
        assert!(!rollback_to_old(&exe));
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-old");
        assert_eq!(std::fs::read(old_exe_path(&exe)).unwrap(), b"user copy");
        // Marked .old rolls back, keeping an existing .failed.
        std::fs::write(old_marker_path(&exe), b"klick update").unwrap();
        std::fs::write(dir.join("Klick.exe.failed"), b"user failed").unwrap();
        assert!(rollback_to_old(&exe));
        assert_eq!(std::fs::read(&exe).unwrap(), b"user copy");
        assert_eq!(
            std::fs::read(dir.join("Klick.exe.failed")).unwrap(),
            b"user failed"
        );
        assert_eq!(
            std::fs::read(dir.join("Klick.exe.failed2")).unwrap(),
            b"MZ-old"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rollback_never_overwrites_the_last_failed_name() {
        let dir = std::env::temp_dir().join(format!("klick-failed999-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Klick.exe");
        std::fs::write(&exe, b"MZ-new").unwrap();
        std::fs::write(old_exe_path(&exe), b"MZ-old").unwrap();
        std::fs::write(old_marker_path(&exe), b"klick update").unwrap();
        std::fs::write(dir.join("Klick.exe.failed"), b"user").unwrap();
        for n in 2..=999 {
            std::fs::write(dir.join(format!("Klick.exe.failed{n}")), b"user").unwrap();
        }
        assert!(!rollback_to_old(&exe));
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-new");
        assert_eq!(
            std::fs::read(dir.join("Klick.exe.failed999")).unwrap(),
            b"user"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn confirmed_marker_never_rolls_back_and_bom_is_tolerated() {
        let dir = std::env::temp_dir().join(format!("klick-confirmed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Klick.exe");
        std::fs::write(&exe, b"MZ-new").unwrap();
        std::fs::write(old_exe_path(&exe), b"MZ-old").unwrap();
        // BOM + attempts past the limit, but confirmed: no rollback.
        std::fs::write(
            pending_marker_path(&exe),
            "\u{feff}klick update pending\n0.3.1\n9\nconfirmed\n",
        )
        .unwrap();
        assert!(!update_launch_attempt(&exe, "0.3.1"));
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-new");
        // Cleanup keeps the marker when the old exe cannot go:
        // a directory at the .old path cannot be removed as a file.
        std::fs::remove_file(old_exe_path(&exe)).unwrap();
        std::fs::create_dir(old_exe_path(&exe)).unwrap();
        std::fs::write(old_marker_path(&exe), b"klick update").unwrap();
        cleanup_old_exe_at(&exe);
        assert!(old_marker_path(&exe).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn release(version: &str, draft: bool, prerelease: bool) -> Release {
        Release {
            version: version.into(),
            notes: String::new(),
            html_url: RELEASES_PAGE.into(),
            asset: None,
            draft,
            prerelease,
        }
    }

    #[test]
    fn offered_only_when_strictly_newer_and_not_draft_or_prerelease() {
        assert!(update_offered(&release("2.2.0", false, false), "2.1.0"));
        // Same version and downgrade are never offered.
        assert!(!update_offered(&release("2.1.0", false, false), "2.1.0"));
        assert!(!update_offered(&release("2.0.9", false, false), "2.1.0"));
        assert!(!update_offered(&release("9.9.9", true, false), "2.1.0"));
        // Prerelease only to a prerelease copy.
        assert!(!update_offered(
            &release("2.2.0-beta", false, true),
            "2.1.0"
        ));
        // A beta tag with the prerelease box unticked is still
        // a prerelease and is never offered to a stable copy.
        assert!(!update_offered(
            &release("2.2.0-beta", false, false),
            "2.1.0"
        ));
        assert!(update_offered(
            &release("2.2.0-beta", false, true),
            "2.2.0-alpha"
        ));
        assert!(update_offered(
            &release("2.2.0", false, false),
            "2.2.0-beta"
        ));
        // The install guard repeats the check.
        assert!(install_guard(&release("2.2.0", false, false), "2.1.0").is_ok());
        assert!(install_guard(&release("2.1.0", false, false), "2.1.0").is_err());
        assert!(install_guard(&release("1.0.0", false, false), "2.1.0").is_err());
    }

    #[test]
    fn malformed_release_json_is_a_plain_error() {
        for bad in [
            "",
            "not json",
            "[]",
            "{}",
            "{\"tag_name\":42}",
            "{\"tag_name\":\"latest\"}",
        ] {
            assert!(parse_release_json(bad).is_err(), "{bad:?}");
        }
        // Draft/prerelease parse but are never offered.
        let r = parse_release_json(
            "{\"tag_name\":\"v9.0.0\",\"draft\":true,\"prerelease\":true,\"assets\":[]}",
        )
        .unwrap();
        assert!(r.draft && r.prerelease);
        assert!(!update_offered(&r, CURRENT_VERSION));
    }

    #[test]
    fn missing_digest_is_never_filled_from_notes() {
        // A checksum printed in the notes is not the API digest:
        // the asset stays unverifiable and install refuses it.
        let hex = "b".repeat(64);
        let text = format!(
            "{{\"tag_name\":\"v0.5.0\",\"body\":\"notes\\nSHA-256: {hex}\",\"assets\":[{{\"name\":\"Klick.exe\",\"browser_download_url\":\"https://github.com/iK4w4/Klick/releases/download/v0.5.0/Klick.exe\",\"size\":200000}}]}}"
        );
        let r = parse_release_json(&text).unwrap();
        let asset = r.asset.unwrap();
        assert!(asset.sha256.is_none());
        assert!(verify_download(&pe_fixture(), &asset).is_err());
    }

    #[test]
    fn partial_and_wrong_hash_downloads_are_refused() {
        let bytes = pe_fixture();
        let asset = ReleaseAsset {
            name: "Klick.exe".into(),
            url: "https://github.com/x/Klick.exe".into(),
            size: bytes.len() as u64,
            sha256: Some(sha256_hex(&bytes)),
        };
        assert!(verify_download(&bytes, &asset).is_ok());
        // Partial download: short of the release size.
        assert!(verify_download(&bytes[..bytes.len() - 1], &asset).is_err());
        assert!(verify_download(&[], &asset).is_err());
        // Right size, wrong content: hash catches it.
        let mut wrong = bytes.clone();
        wrong[1000] ^= 0xff;
        assert!(verify_download(&wrong, &asset).is_err());
        // Not a PE at all.
        let junk = vec![0u8; bytes.len()];
        let junk_asset = ReleaseAsset {
            sha256: Some(sha256_hex(&junk)),
            ..asset.clone()
        };
        assert!(verify_download(&junk, &junk_asset).is_err());
    }

    #[test]
    fn install_waits_until_clicking_stops() {
        assert_eq!(install_block_reason(false), None);
        assert!(install_block_reason(true).is_some());
    }

    #[test]
    fn rollback_notice_reads_once() {
        let dir = std::env::temp_dir().join(format!("klick-notice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Klick.exe");
        std::fs::write(&exe, b"MZ-new").unwrap();
        std::fs::write(old_exe_path(&exe), b"MZ-old").unwrap();
        std::fs::write(old_marker_path(&exe), b"klick update").unwrap();
        write_pending_marker(&exe, "0.5.0").unwrap();
        for _ in 0..MAX_UPDATE_ATTEMPTS {
            assert!(!update_launch_attempt(&exe, "0.5.0"));
        }
        assert!(update_launch_attempt(&exe, "0.5.0"));
        assert_eq!(
            take_rolled_back_notice(&exe, "0.4.4").as_deref(),
            Some("0.5.0")
        );
        assert_eq!(take_rolled_back_notice(&exe, "0.4.4"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn staging_dir_probe_and_sweep() {
        let dir = std::env::temp_dir().join(format!("klick-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let staging = dir.join("Klick-update");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("Klick-new-1-0.exe"), b"stale").unwrap();
        std::fs::write(staging.join("keep.txt"), b"user").unwrap();
        prepare_staging_dir(&staging).unwrap();
        assert!(!staging.join("Klick-new-1-0.exe").exists());
        assert!(staging.join("keep.txt").exists());
        // A file where the folder belongs: plain error, untouched.
        let blocked = dir.join("blocked");
        std::fs::write(&blocked, b"user file").unwrap();
        assert!(prepare_staging_dir(&blocked).is_err());
        assert_eq!(std::fs::read(&blocked).unwrap(), b"user file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_labels_are_plain() {
        assert_eq!(UpdateStatus::Checking.label(), "Checking for updates…");
        assert!(UpdateStatus::Available(release("2.2.0", false, false))
            .label()
            .contains("2.2.0"));
        assert_eq!(
            UpdateStatus::Downloading {
                release: release("2.2.0", false, false),
                done: 50,
                total: 200,
            }
            .label(),
            "Downloading… 25%"
        );
        assert!(UpdateStatus::Checking.busy());
        assert!(!UpdateStatus::Idle.busy());
    }

    #[test]
    fn unusable_asset_is_refused_before_download() {
        let mut asset = ReleaseAsset {
            name: "Klick.exe".into(),
            url: "https://github.com/iK4w4/Klick/releases/download/0.5.0/Klick.exe".into(),
            size: 6_000_000,
            sha256: Some("a".repeat(64)),
        };
        assert!(asset_installable(&asset));
        asset.sha256 = None;
        assert!(!asset_installable(&asset));
        asset.sha256 = Some("a".repeat(64));
        asset.size = 0;
        assert!(!asset_installable(&asset));
        asset.size = 65 * 1024 * 1024;
        assert!(!asset_installable(&asset));
    }

    #[test]
    fn marker_write_is_atomic_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!("klick-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("Klick.exe.update-pending");
        write_marker(&marker, "klick update pending\n0.5.0\n1\n").unwrap();
        write_marker(&marker, "klick update pending\n0.5.0\n2\n").unwrap();
        assert_eq!(
            read_small_text(&marker, 1024).unwrap(),
            "klick update pending\n0.5.0\n2\n"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_marker_for_another_version_counts_nothing() {
        // Crash after the marker, before the swap: the old
        // exe is still running and the marker names the new
        // version. Its launches must not accrue attempts
        // (false "already installed", rollback to an even
        // older .old): the stale marker clears, exe and .old
        // stay exactly as they were.
        let dir = std::env::temp_dir().join(format!("klick-stale-pend-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Klick.exe");
        std::fs::write(&exe, b"MZ-old").unwrap();
        std::fs::write(old_exe_path(&exe), b"MZ-older").unwrap();
        std::fs::write(old_marker_path(&exe), b"klick update").unwrap();
        // Attempts already past the limit: still no rollback.
        std::fs::write(
            pending_marker_path(&exe),
            "klick update pending\n0.5.0\n9\n",
        )
        .unwrap();
        assert!(!update_launch_attempt(&exe, "0.4.4"));
        assert!(!pending_marker_path(&exe).exists());
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-old");
        assert_eq!(std::fs::read(old_exe_path(&exe)).unwrap(), b"MZ-older");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_fallback_is_synced_and_hash_verified() {
        let dir = std::env::temp_dir().join(format!("klick-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("new.exe");
        let dst = dir.join("Klick.exe");
        std::fs::write(&src, b"MZ-new").unwrap();
        copy_verified(&src, &dst, &sha256_hex(b"MZ-new")).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"MZ-new");
        // Landed bytes that do not match the digest are an
        // error, never an Ok install.
        assert!(copy_verified(&src, &dst, &sha256_hex(b"MZ-other")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_version_tags_are_rejected() {
        let long = format!("1.2.3-{}", "a".repeat(80));
        assert!(parse_version(&long).is_none());
        let text = format!("{{\"tag_name\":\"v{long}\",\"assets\":[]}}");
        let err = parse_release_json(&text).unwrap_err();
        // The huge tag is not echoed back.
        assert!(err.len() < 64, "{err}");
        assert!(parse_version("0.5.0-beta.1").is_some());
    }

    #[test]
    fn http_and_asset_errors_name_the_real_cause() {
        assert!(http_status_error(200).is_none());
        assert!(http_status_error(302).is_none());
        let e403 = http_status_error(403).unwrap();
        assert!(e403.contains("403") && !e403.contains("rate"), "{e403}");
        assert!(http_status_error(429).unwrap().contains("rate-limiting"));
        let mut asset = ReleaseAsset {
            name: "Klick.exe".into(),
            url: "https://github.com/iK4w4/Klick/releases/download/0.5.0/Klick.exe".into(),
            size: 0,
            sha256: Some("a".repeat(64)),
        };
        let small = asset_install_block(&asset).unwrap();
        assert!(small.contains("0 bytes"), "{small}");
        asset.size = 65 * 1024 * 1024;
        let big = asset_install_block(&asset).unwrap();
        assert!(big.contains("over the"), "{big}");
        asset.size = 6_000_000;
        assert!(asset_install_block(&asset).is_none());
        asset.sha256 = None;
        assert!(asset_install_block(&asset).unwrap().contains("no SHA-256"));
        // Oversize download wording is not "did not finish".
        let bytes = pe_fixture();
        let asset = ReleaseAsset {
            size: (bytes.len() - 1) as u64,
            sha256: Some(sha256_hex(&bytes)),
            ..asset
        };
        let err = verify_download(&bytes, &asset).unwrap_err();
        assert!(err.contains("larger than the release said"), "{err}");
    }

    #[test]
    fn rollback_notice_for_running_version_is_discarded() {
        // Notice written, renames then failed: the failed
        // version is still the running one, so no rollback
        // may be claimed for it.
        let dir = std::env::temp_dir().join(format!("klick-notice2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Klick.exe");
        std::fs::write(&exe, b"MZ-new").unwrap();
        std::fs::write(
            rolled_back_notice_path(&exe),
            "klick update rolled back\n0.5.0\n",
        )
        .unwrap();
        assert_eq!(take_rolled_back_notice(&exe, "0.5.0"), None);
        assert!(!rolled_back_notice_path(&exe).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn launch_sweep_removes_only_update_litter() {
        let dir = std::env::temp_dir().join(format!("klick-litter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Klick-update")).unwrap();
        let exe = dir.join("Klick.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        for litter in [
            "Klick.exe.update-pending.tmp-123-0",
            "Klick.exe.old.marker.tmp-123-1",
            "Klick.exe.update-rolled-back.tmp-123-2",
            "Klick-update/.write-probe-123-0",
            "Klick-update/Klick-new-123-0.exe",
        ] {
            std::fs::write(dir.join(litter), b"litter").unwrap();
        }
        for keep in [
            "Klick.exe.update-pending",
            "Klick.exe.old",
            "notes.tmp-123",
            "Klick-update/keep.txt",
            // Prefix-sharing user files are not litter:
            // only the exact <pid>-<counter> grammar is.
            "Klick.exe.update-pending.tmp-notes",
            "Klick-update/Klick-new-backup.exe",
            "Klick-update/.write-probe-notes",
        ] {
            std::fs::write(dir.join(keep), b"keep").unwrap();
        }
        sweep_update_litter(&exe);
        for litter in [
            "Klick.exe.update-pending.tmp-123-0",
            "Klick.exe.old.marker.tmp-123-1",
            "Klick.exe.update-rolled-back.tmp-123-2",
            "Klick-update/.write-probe-123-0",
            "Klick-update/Klick-new-123-0.exe",
        ] {
            assert!(!dir.join(litter).exists(), "{litter}");
        }
        for keep in [
            "Klick.exe.update-pending",
            "Klick.exe.old",
            "notes.tmp-123",
            "Klick-update/keep.txt",
            // Prefix-sharing user files are not litter:
            // only the exact <pid>-<counter> grammar is.
            "Klick.exe.update-pending.tmp-notes",
            "Klick-update/Klick-new-backup.exe",
            "Klick-update/.write-probe-notes",
        ] {
            assert!(dir.join(keep).exists(), "{keep}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_metadata_must_be_plain_identifiers() {
        // Semver build metadata is dot-separated [0-9A-Za-z-]
        // identifiers. Anything else was accepted and ignored,
        // so a tag like "0.5.0+foo\nbar" parsed as 0.5.0 and
        // then corrupted the line-based pending marker: the
        // marker read back as unreadable, rollback counting
        // silently stopped, and a second install could
        // overwrite the rollback copy.
        assert!(parse_version("0.5.0+build.1").is_some());
        assert!(parse_version("0.5.0+").is_none());
        assert!(parse_version("0.5.0+foo..bar").is_none());
        assert!(parse_version("0.5.0+foo bar").is_none());
        assert!(parse_version("0.5.0+foo\nbar").is_none());
        let text = "{\"tag_name\":\"v0.5.0+foo\\nbar\",\"assets\":[]}";
        assert!(parse_release_json(text).is_err());
    }

    #[test]
    fn update_urls_carry_no_space_control_or_backslash() {
        // A space, control character, quote or backslash is
        // never part of a real GitHub URL. Passing one through
        // handed WinHTTP (or the browser, for View release) an
        // address whose meaning depends on how that stack
        // re-parses it, instead of the address that was checked.
        assert!(update_url_allowed(
            "https://github.com/iK4w4/Klick/releases/download/v0.5.0/Klick.exe"
        ));
        assert!(!update_url_allowed("https://github.com/iK4w4/Klick/x y"));
        assert!(!update_url_allowed(
            "https://github.com/iK4w4/Klick\\..\\other"
        ));
        assert!(!update_url_allowed(
            "https://github.com/iK4w4/Klick/x\u{7f}"
        ));
        assert!(!update_url_allowed(
            "https://release-assets.githubusercontent.com/x\"y"
        ));
        let text = "{\"tag_name\":\"0.5.0\",\"html_url\":\"https://github.com/iK4w4/Klick/x y\",\"assets\":[]}";
        assert_eq!(parse_release_json(text).unwrap().html_url, RELEASES_PAGE);
    }

    #[test]
    fn notes_keep_underscores_inside_identifiers() {
        // CommonMark never starts underscore emphasis inside a
        // word, precisely so identifiers survive. The parser
        // stripped the underscores out of setting names with
        // two or more of them, mangling the notes text.
        let blocks = parse_notes(
            "- the minimize_to_tray_on_close setting, a _plain_ word and start_with_windows\n",
        );
        let NoteBlock::Bullet(spans) = &blocks[0] else {
            panic!("bullet")
        };
        let joined: String = spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            joined,
            "the minimize_to_tray_on_close setting, a plain word and start_with_windows"
        );
    }

    #[test]
    fn huge_prerelease_numbers_compare_as_numbers() {
        // Numeric prerelease identifiers past u64 fell back to
        // text order, which ranks 999... above 1000... even
        // though the number is smaller.
        assert!(is_newer(
            "1.0.0-beta.100000000000000000000",
            "1.0.0-beta.99999999999999999999"
        ));
        assert!(!is_newer(
            "1.0.0-beta.99999999999999999999",
            "1.0.0-beta.100000000000000000000"
        ));
    }

    #[test]
    fn launch_count_at_the_limit_rolls_back_not_wraps() {
        // A marker count at u32::MAX overflowed the +1: a
        // panic in debug builds, a wrap to zero in release,
        // either way delaying or defeating the rollback the
        // count exists to trigger.
        let dir = std::env::temp_dir().join(format!("klick-maxcount-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Klick.exe");
        std::fs::write(&exe, b"MZ-new").unwrap();
        std::fs::write(old_exe_path(&exe), b"MZ-old").unwrap();
        std::fs::write(old_marker_path(&exe), b"klick update").unwrap();
        std::fs::write(
            pending_marker_path(&exe),
            format!("klick update pending\n0.5.0\n{}\n", u32::MAX),
        )
        .unwrap();
        assert!(update_launch_attempt(&exe, "0.5.0"));
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-old");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- Soak / property tests (deterministic, no new deps) ---
    // A tiny xorshift so failures reproduce exactly from the seed.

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
    }

    fn soak_version(rng: &mut Soak) -> String {
        // Stay under the parser's 64-char cap.
        loop {
            let s = soak_version_once(rng);
            if s.len() <= 60 {
                return s;
            }
        }
    }

    fn soak_version_once(rng: &mut Soak) -> String {
        let mut s = String::new();
        if rng.below(3) == 0 {
            s.push(*rng.pick(&['v', 'V']));
        }
        let parts = 1 + rng.below(4);
        for i in 0..parts {
            if i > 0 {
                s.push('.');
            }
            // Small numbers mostly (collisions exercise Equal),
            // sometimes past u32.
            if rng.below(8) == 0 {
                s.push_str(&(rng.next() % 10_000_000_000).to_string());
            } else {
                s.push_str(&rng.below(6).to_string());
            }
        }
        if rng.below(2) == 0 {
            s.push('-');
            let ids = 1 + rng.below(3);
            for i in 0..ids {
                if i > 0 {
                    s.push('.');
                }
                s.push_str(rng.pick(&[
                    "alpha",
                    "beta",
                    "rc",
                    "0",
                    "1",
                    "2",
                    "11",
                    "01",
                    "x-y",
                    "99999999999999999999",
                ]));
            }
        }
        if rng.below(4) == 0 {
            s.push_str(rng.pick(&["+build", "+b.1", "+0"]));
        }
        s
    }

    #[test]
    fn version_cmp_is_a_total_order_soak() {
        let mut rng = Soak(0x9E37_79B9_7F4A_7C15);
        for _ in 0..4000 {
            let (a, b, c) = (
                soak_version(&mut rng),
                soak_version(&mut rng),
                soak_version(&mut rng),
            );
            // Reflexive, antisymmetric, is_newer agrees.
            assert_eq!(version_cmp(&a, &a), Some(Ordering::Equal), "{a}");
            let ab = version_cmp(&a, &b).unwrap();
            assert_eq!(version_cmp(&b, &a), Some(ab.reverse()), "{a} vs {b}");
            assert_eq!(is_newer(&a, &b), ab == Ordering::Greater, "{a} vs {b}");
            assert!(!is_newer(&a, &a), "{a}");
            // Transitive: sorted order is pairwise consistent.
            let mut trio = [&a, &b, &c];
            trio.sort_by(|x, y| version_cmp(x, y).unwrap());
            for w in trio.windows(2) {
                assert_ne!(version_cmp(w[0], w[1]), Some(Ordering::Greater), "{trio:?}");
            }
            assert_ne!(
                version_cmp(trio[0], trio[2]),
                Some(Ordering::Greater),
                "{trio:?}"
            );
            // Equal spellings: trailing .0 core part, build
            // metadata and the v prefix never change the order.
            let core_end = a.find(['-', '+']).unwrap_or(a.len());
            let mut variant = format!("{}.0{}", &a[..core_end], &a[core_end..]);
            if variant.starts_with(['v', 'V']) {
                variant.remove(0);
            } else {
                variant.insert(0, 'v');
            }
            assert_eq!(
                version_cmp(&a, &variant),
                Some(Ordering::Equal),
                "{a} vs {variant}"
            );
        }
    }

    #[test]
    fn version_parse_junk_soak() {
        let mut rng = Soak(0x1234_5678_9ABC_DEF0);
        let alphabet: Vec<char> = "0123456789.vV-+abz \n_/:é".chars().collect();
        for _ in 0..8000 {
            let len = rng.below(40);
            let s: String = (0..len).map(|_| *rng.pick(&alphabet)).collect();
            // Never panics; anything that parses compares
            // equal to itself and antisymmetrically.
            if parse_version(&s).is_some() {
                assert_eq!(version_cmp(&s, &s), Some(Ordering::Equal), "{s:?}");
                let t = soak_version(&mut rng);
                let st = version_cmp(&s, &t).unwrap();
                assert_eq!(version_cmp(&t, &s), Some(st.reverse()), "{s:?} vs {t}");
            } else {
                assert_eq!(version_cmp(&s, "1.0.0"), None, "{s:?}");
                assert!(!is_newer(&s, "0.0.1"), "{s:?}");
                assert!(!is_newer("999.0.0", &s), "{s:?}");
            }
        }
        // A bad character inserted inside a valid version
        // always breaks it (ends excluded: outer whitespace
        // is trimmed by design).
        for base in ["1.2.3", "v0.5.0-beta.1+build.2", "2.0-rc-1"] {
            for bad in ['_', '/', ':', '\n', 'é', ' ', '\t'] {
                for pos in 1..base.len() {
                    let mut s = base.to_string();
                    s.insert(pos, bad);
                    assert!(parse_version(&s).is_none(), "{s:?}");
                }
            }
        }
        // Only one leading v: "vv0.5.0" is not a version.
        for s in ["vv0.5.0", "Vv0.5.0", "vV0.5.0", "vvv1", "v v1.2"] {
            assert!(parse_version(s).is_none(), "{s}");
        }
        assert!(parse_version("v0.5.0").is_some());
        assert!(parse_version("V0.5.0").is_some());
    }

    #[test]
    fn update_url_allowlist_soak() {
        // Dot segments pass a naive repo-prefix check but
        // normalize away in the browser/WinHTTP, landing
        // outside this repo: rejected in every spelling.
        for url in [
            "https://github.com/iK4w4/Klick/../../other/repo/x",
            "https://github.com/iK4w4/Klick/./releases",
            "https://github.com/iK4w4/Klick/%2e%2e/other",
            "https://github.com/iK4w4/Klick/%2E./other",
            "https://github.com/iK4w4/Klick/.%2e/other",
            "https://api.github.com/repos/iK4w4/Klick/../other",
            "https://release-assets.githubusercontent.com/../x",
            "https://github.com:443/iK4w4/Klick/x",
            "https://github.com./iK4w4/Klick/x",
            "https://sub.github.com/iK4w4/Klick/x",
            "https://github.com.evil.example/iK4w4/Klick/x",
            "https://github.com/iK4w4/klick/x",
            "https://github.com/IK4W4/Klick/x",
            "HTTPS://github.com/iK4w4/Klick/x",
            "https://github.com//iK4w4/Klick/x",
            "https://github.com/iK4w4/Klick%2f..%2fother",
        ] {
            assert!(!update_url_allowed(url), "{url}");
        }
        // The same trick in the release-page link falls back
        // to the releases index instead of opening elsewhere.
        let text = "{\"tag_name\":\"0.5.0\",\"html_url\":\"https://github.com/iK4w4/Klick/../../other/repo\",\"assets\":[]}";
        assert_eq!(parse_release_json(text).unwrap().html_url, RELEASES_PAGE);
        // %-escapes in the query are legitimate (signed CDN).
        assert!(update_url_allowed(
            "https://release-assets.githubusercontent.com/asset?sig=a%2Fb%2e%2e"
        ));
        assert!(update_url_allowed(
            "https://github.com/iK4w4/Klick/releases/download/v0.5.0/Klick.exe?x=../y"
        ));

        // Random mutations of allowed URLs: whatever still
        // passes must satisfy every allowlist invariant.
        let bases = [
            "https://github.com/iK4w4/Klick/releases/download/v0.5.0/Klick.exe",
            "https://api.github.com/repos/iK4w4/Klick/releases/latest",
            "https://release-assets.githubusercontent.com/asset/1?sig=abc",
        ];
        let pool: Vec<char> = "abz019./:?#@%2eE-_\\\"<>\u{7f} é".chars().collect();
        let mut rng = Soak(0x0BAD_5EED_0BAD_5EED);
        for _ in 0..8000 {
            let mut chars: Vec<char> = rng.pick(&bases).chars().collect();
            for _ in 0..1 + rng.below(3) {
                match rng.below(3) {
                    0 if !chars.is_empty() => {
                        let i = rng.below(chars.len());
                        chars[i] = *rng.pick(&pool);
                    }
                    1 => {
                        let i = rng.below(chars.len() + 1);
                        chars.insert(i, *rng.pick(&pool));
                    }
                    _ if chars.len() > 1 => {
                        chars.remove(rng.below(chars.len()));
                    }
                    _ => {}
                }
            }
            let url: String = chars.into_iter().collect();
            if !update_url_allowed(&url) {
                continue;
            }
            let rest = url.strip_prefix("https://").expect("https only");
            let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
            assert!(
                matches!(
                    host,
                    "api.github.com"
                        | "github.com"
                        | "objects.githubusercontent.com"
                        | "release-assets.githubusercontent.com"
                ),
                "{url}"
            );
            if host == "github.com" {
                assert!(path.starts_with("iK4w4/Klick/"), "{url}");
            }
            if host == "api.github.com" {
                assert!(path.starts_with("repos/iK4w4/Klick/"), "{url}");
            }
            assert!(
                url.bytes().all(|b| b > 0x20
                    && b != 0x7f
                    && !matches!(b, b'\\' | b'"' | b'<' | b'>' | b'`')),
                "{url:?}"
            );
            let path_only = path.split(['?', '#']).next().unwrap_or(path);
            for seg in path_only.split('/') {
                assert!(
                    ![".", "..", "%2e", ".%2e", "%2e.", "%2e%2e"]
                        .iter()
                        .any(|d| seg.eq_ignore_ascii_case(d)),
                    "{url}"
                );
            }
        }
    }

    #[test]
    fn notes_spans_soak() {
        let pieces = [
            "**",
            "__",
            "`",
            "[",
            "](",
            ")",
            "*",
            "_",
            "a",
            "b ",
            "é",
            "نیم",
            "\n",
            "- ",
            "## ",
            "### ",
            "[x](y)",
            "**bold**",
            "`code`",
            "_it_",
            "*it*",
            "a_b_c",
            " ",
            ".",
            "]",
            "(",
            "---",
            "<!--",
            "minimize_to_tray_on_close",
            "\t",
            "🚀",
        ];
        let mut rng = Soak(0xFEED_FACE_1234_5678);
        for _ in 0..6000 {
            let n = rng.below(40);
            let text: String = (0..n).map(|_| *rng.pick(&pieces)).collect();
            let spans = parse_note_spans(&text);
            // Deterministic, no empty spans, and the visible
            // text is a subsequence of the input: markup is
            // only ever removed, never invented or reordered.
            assert_eq!(spans, parse_note_spans(&text), "{text:?}");
            let joined: String = spans.iter().map(|s| s.text.as_str()).collect();
            assert!(spans.iter().all(|s| !s.text.is_empty()), "{text:?}");
            assert!(joined.chars().count() <= text.chars().count(), "{text:?}");
            let mut input = text.chars();
            for ch in joined.chars() {
                assert!(
                    input.any(|c| c == ch),
                    "{joined:?} not a subsequence of {text:?}"
                );
            }
            // Whole-notes parse also never panics and is stable.
            assert_eq!(parse_notes(&text), parse_notes(&text), "{text:?}");
        }
        // Adversarial shapes at the notes cap: unclosed
        // brackets/underscores stay literal, whole.
        let brackets = "[".repeat(12_000);
        let joined: String = parse_note_spans(&brackets)
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(joined, brackets);
        let underscores = "_a".repeat(6_000);
        let joined: String = parse_note_spans(&underscores)
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(joined, underscores);
    }
}
