//! Procedural app / tray icon: the Klick mark.
//!
//! One generator, two consumers: the window icon in `main` and the
//! system-tray icon in `tray`. The tray variant can carry a live
//! status dot, so "running" is visible even when the window is hidden.
//! Everything is drawn from primitives — no embedded image files.
//!
//! The mark itself is the same artwork as `assets/icon.png` /
//! `assets/icon.ico` (the file icon): a flat slate tile, a white
//! cursor, and a mint ring + burst at the cursor's tip, centred by
//! the glyph's bounding box on a 256-unit grid.

/// Which framing of the mark to render. The standard artwork pads
/// the glyph inside its tile; at tray/titlebar sizes (16-32 px)
/// that padding shrank the glyph to a few pixels and it read
/// small next to neighbouring icons, so small surfaces use the
/// full-frame variant: same mark, glyph scaled up to fill the
/// tile, bolder ring/burst strokes.
#[derive(Clone, Copy, PartialEq)]
enum Variant {
    Approved,
    Tray,
}

/// RGBA pixels for a square icon (`size` x `size`, 4 bytes per pixel).
/// `active` adds a mint status dot in the lower-right corner.
pub fn rgba(size: u32, active: bool) -> Vec<u8> {
    render(size, active, Variant::Approved)
}

/// Full-frame variant for the tray and the window icon, where the
/// mark is shown at 16-32 px.
pub fn tray_rgba(size: u32, active: bool) -> Vec<u8> {
    render(size, active, Variant::Tray)
}

/// Icon edge clamp: 16 px floor (below that the mark is mush)
/// and a 1024 px ceiling — the largest caller asks for 256, and
/// an unbounded size overflowed the buffer capacity instead of
/// rendering.
fn clamp_size(size: u32) -> u32 {
    size.clamp(16, 1024)
}

fn render(size: u32, active: bool, variant: Variant) -> Vec<u8> {
    let size = clamp_size(size) as usize;
    let mut out = Vec::with_capacity(size * size * 4);
    // 4x4 supersampling keeps the rounded tile, cursor and dot smooth
    // at 32 px without pulling in an image resizer.
    const SS: usize = 4;
    for y in 0..size {
        for x in 0..size {
            let mut r = 0.0f64;
            let mut g = 0.0f64;
            let mut b = 0.0f64;
            let mut a = 0.0f64;
            for sy in 0..SS {
                for sx in 0..SS {
                    let nx = (x as f64 + (sx as f64 + 0.5) / SS as f64) / size as f64;
                    let ny = (y as f64 + (sy as f64 + 0.5) / SS as f64) / size as f64;
                    let (sr, sg, sb, sa) = sample(nx, ny, active, variant);
                    r += sr * sa;
                    g += sg * sa;
                    b += sb * sa;
                    a += sa;
                }
            }
            let n = (SS * SS) as f64;
            let alpha = a / n;
            let (r, g, b) = if alpha > 0.0001 {
                (r / a, g / a, b / a)
            } else {
                (0.0, 0.0, 0.0)
            };
            // Round, never truncate: truncation biased every
            // anti-aliased edge pixel dark and low-alpha
            // (1/16 coverage read 15, half coverage 127).
            out.extend_from_slice(&[
                r.round().clamp(0.0, 255.0) as u8,
                g.round().clamp(0.0, 255.0) as u8,
                b.round().clamp(0.0, 255.0) as u8,
                (alpha * 255.0).round() as u8,
            ]);
        }
    }
    out
}

/// Icon ready for `ViewportBuilder::with_icon`.
pub fn egui_icon(size: u32) -> egui::IconData {
    // tray_rgba() clamps the size; the reported dimensions
    // must be the clamped size, not the argument.
    let size = clamp_size(size);
    egui::IconData {
        // The window icon is shown small (titlebar, taskbar), so
        // it uses the full-frame variant like the tray.
        rgba: tray_rgba(size, false),
        width: size,
        height: size,
    }
}

// The mark on its native 256-unit grid. The glyph (ring centre /
// cursor tip) sits at (113.75, 89.5): the whole glyph was centred
// by its bounding box, so it is not at the tile's centre.
const TIP: (f64, f64) = (113.75, 89.5);
const TILE: (f64, f64, f64) = (22.0, 28.0, 38.0);
const STROKE: (f64, f64, f64) = (39.0, 48.0, 62.0);
const CURSOR: (f64, f64, f64) = (235.0, 241.0, 248.0);
const MINT: (f64, f64, f64) = (96.0, 232.0, 170.0);

/// One supersampled point. Returns (r, g, b, alpha).
fn sample(nx: f64, ny: f64, active: bool, variant: Variant) -> (f64, f64, f64, f64) {
    let (x, y) = (nx * 256.0, ny * 256.0);
    let tray = variant == Variant::Tray;

    // Rounded tile. Approved: inset 4, radius 56, 2-unit outline.
    // Tray: full frame, radius 40, 3-unit outline.
    let sd = if tray {
        sd_round_rect(x, y, 0.0, 256.0, 40.0)
    } else {
        sd_round_rect(x, y, 4.0, 252.0, 56.0)
    };
    if sd > 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let outline = if tray { 3.0 } else { 2.0 };
    let (mut r, mut g, mut b) = if sd >= -outline { STROKE } else { TILE };

    // Glyph space: the tray variant scales the glyph 1.34x around
    // its bounding-box centre (128.85, 129.4), centred in the
    // frame, so it fills the tile instead of floating in padding.
    let (gx, gy) = if tray {
        (128.85 + (x - 128.0) / 1.34, 129.4 + (y - 128.0) / 1.34)
    } else {
        (x, y)
    };
    // Stroke half-widths in glyph space. Tray strokes are bolder
    // on screen (ring ~7, burst ~9 units) so they survive 16 px.
    let (ring_half, burst_half) = if tray { (2.45, 3.05) } else { (2.25, 3.25) };

    // Burst rays on top, then cursor, then ring — the same stacking
    // as the master artwork.
    if on_burst(gx, gy, burst_half) {
        (r, g, b) = MINT;
    } else if inside_cursor(gx, gy) {
        (r, g, b) = CURSOR;
    } else if on_ring(gx, gy, ring_half) {
        (r, g, b) = MINT;
    }

    if active {
        let (c, rim, core) = if tray {
            (0.80, 0.09, 0.07)
        } else {
            (0.775, 0.083, 0.062)
        };
        let dx = nx - c;
        let dy = ny - c;
        if dx * dx + dy * dy <= rim * rim {
            // Dark rim keeps the dot readable on a dark taskbar.
            r = 9.0;
            g = 20.0;
            b = 15.0;
        }
        if dx * dx + dy * dy <= core * core {
            r = 96.0;
            g = 232.0;
            b = 170.0;
        }
    }

    (r, g, b, 1.0)
}

/// Signed distance to a rounded rectangle spanning [min, max] on both
/// axes with the given corner radius. Negative inside.
fn sd_round_rect(x: f64, y: f64, min: f64, max: f64, radius: f64) -> f64 {
    let c = (min + max) / 2.0;
    let half = (max - min) / 2.0;
    let qx = (x - c).abs() - (half - radius);
    let qy = (y - c).abs() - (half - radius);
    let ax = qx.max(0.0);
    let ay = qy.max(0.0);
    (ax * ax + ay * ay).sqrt() + qx.max(qy).min(0.0) - radius
}

/// The cursor polygon: the master artwork's arrow outline, scaled
/// 3.1x from the tip.
fn inside_cursor(x: f64, y: f64) -> bool {
    const RAW: [(f64, f64); 7] = [
        (0.0, 0.0),
        (0.0, 34.0),
        (8.5, 26.0),
        (13.0, 38.0),
        (18.0, 35.5),
        (13.5, 24.0),
        (22.0, 24.0),
    ];
    let pts: [(f64, f64); 7] = RAW.map(|(px, py)| (TIP.0 + px * 3.1, TIP.1 + py * 3.1));
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// The ring at the tip: radius 17.
fn on_ring(x: f64, y: f64, half_stroke: f64) -> bool {
    let dx = x - TIP.0;
    let dy = y - TIP.1;
    ((dx * dx + dy * dy).sqrt() - 17.0).abs() <= half_stroke
}

/// The burst: seven rays fanning up from the tip, from radius 24 to
/// 38, round caps.
fn on_burst(x: f64, y: f64, half_stroke: f64) -> bool {
    let mut a = -165.0f64;
    while a <= -15.0 {
        let rad = a.to_radians();
        let (ca, sa) = (rad.cos(), rad.sin());
        let d = dist_segment(
            x,
            y,
            TIP.0 + 24.0 * ca,
            TIP.1 + 24.0 * sa,
            TIP.0 + 38.0 * ca,
            TIP.1 + 38.0 * sa,
        );
        if d <= half_stroke {
            return true;
        }
        a += 25.0;
    }
    false
}

fn dist_segment(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (cx, cy) = (ax + t * dx, ay + t * dy);
    ((px - cx) * (px - cx) + (py - cy) * (py - cy)).sqrt()
}

// ---------------------------------------------------------------------------
// Brand marks for the credit links (the About card's buttons and
// the footer's icons): the real Telegram paper-plane and GitHub
// octocat outlines (the Font Awesome / simple-icons paths),
// flattened to polygons on their native grids and filled with the
// same even-odd rule the master artwork uses. The octocat path is
// a disc whose cat is the unfilled cut-out — filled even-odd, the
// cut-out falls out on its own.

/// One glyph outline set: subpaths of (x, y) points on the native grid.
type PolySet = &'static [&'static [(f64, f64)]];

pub const TELEGRAM_VIEW: (f64, f64) = (448.0, 512.0);
#[rustfmt::skip]
pub const TELEGRAM_POLYS: PolySet = &[
    &[(446.70, 98.60), (379.10, 417.40), (373.78, 431.12), (370.04, 435.62), (365.62, 438.56), (360.56, 439.95), (354.88, 439.80), (341.80, 434.90), (238.80, 359.00), (189.10, 406.80), (180.66, 413.91), (175.33, 416.10), (168.40, 416.90), (175.80, 312.00), (366.70, 139.50), (369.75, 134.70), (367.53, 131.90), (361.67, 131.88), (353.80, 135.40), (117.80, 284.00), (16.20, 252.20), (8.94, 249.25), (3.78, 245.67), (0.80, 241.62), (0.05, 237.24), (1.61, 232.69), (5.54, 228.11), (11.92, 223.67), (20.80, 219.50), (418.20, 66.40), (424.95, 64.65), (431.26, 64.57), (436.89, 66.15), (441.60, 69.38), (445.17, 74.24), (447.37, 80.74), (447.95, 88.87), (446.70, 98.60)],
];

pub const GITHUB_VIEW: (f64, f64) = (24.0, 24.0);
#[rustfmt::skip]
#[allow(clippy::approx_constant)] // grid coordinates, not math constants
pub const GITHUB_POLYS: PolySet = &[
    &[(12.00, 0.30), (10.77, 0.36), (9.58, 0.54), (8.43, 0.84), (7.33, 1.24), (6.28, 1.75), (5.29, 2.35), (4.37, 3.04), (3.51, 3.81), (2.74, 4.66), (2.05, 5.59), (1.45, 6.58), (0.94, 7.63), (0.54, 8.73), (0.24, 9.88), (0.06, 11.07), (0.00, 12.30), (0.04, 13.28), (0.16, 14.24), (0.35, 15.18), (0.61, 16.09), (1.34, 17.81), (2.31, 19.38), (3.51, 20.78), (4.91, 21.98), (6.48, 22.96), (8.21, 23.68), (8.59, 23.68), (8.84, 23.56), (8.98, 23.35), (9.03, 23.11), (9.01, 21.07), (7.88, 21.20), (6.97, 21.12), (6.26, 20.87), (5.74, 20.53), (5.37, 20.16), (5.13, 19.81), (4.97, 19.46), (4.53, 18.60), (4.10, 18.06), (3.63, 17.70), (3.32, 17.46), (3.19, 17.27), (3.18, 17.14), (3.27, 17.06), (3.55, 16.98), (3.72, 16.97), (4.14, 17.05), (4.51, 17.20), (5.09, 17.62), (5.44, 18.03), (5.55, 18.21), (5.98, 18.79), (6.46, 19.18), (6.95, 19.41), (7.45, 19.51), (7.92, 19.51), (8.36, 19.44), (9.05, 19.21), (9.17, 18.67), (9.34, 18.22), (9.56, 17.87), (9.81, 17.60), (8.81, 17.45), (7.83, 17.19), (6.91, 16.80), (6.08, 16.25), (5.37, 15.49), (4.82, 14.49), (4.47, 13.23), (4.34, 11.67), (4.43, 10.73), (4.67, 9.88), (5.06, 9.12), (5.58, 8.45), (5.45, 8.06), (5.34, 7.37), (5.38, 6.43), (5.68, 5.27), (5.88, 5.25), (6.47, 5.31), (7.50, 5.66), (8.18, 6.01), (8.98, 6.50), (10.46, 6.20), (11.98, 6.10), (13.51, 6.20), (14.98, 6.50), (15.78, 6.01), (16.46, 5.66), (17.48, 5.31), (18.08, 5.25), (18.27, 5.27), (18.58, 6.43), (18.62, 7.37), (18.51, 8.06), (18.39, 8.45), (18.90, 9.12), (19.29, 9.88), (19.53, 10.73), (19.62, 11.67), (19.49, 13.24), (19.14, 14.50), (18.59, 15.49), (17.88, 16.25), (17.05, 16.80), (16.13, 17.19), (15.15, 17.44), (14.14, 17.59), (14.45, 17.93), (14.71, 18.41), (14.89, 19.04), (14.95, 19.81), (14.94, 23.10), (14.98, 23.33), (15.12, 23.54), (15.38, 23.67), (15.76, 23.67), (17.50, 22.94), (19.08, 21.97), (20.48, 20.77), (21.68, 19.38), (22.66, 17.81), (23.39, 16.09), (23.65, 15.18), (23.84, 14.24), (23.96, 13.28), (24.00, 12.30), (23.94, 11.07), (23.76, 9.88), (23.46, 8.73), (23.06, 7.63), (22.55, 6.58), (21.95, 5.59), (21.26, 4.66), (20.49, 3.81), (19.63, 3.04), (18.71, 2.35), (17.72, 1.75), (16.67, 1.24), (15.57, 0.84), (14.42, 0.54), (13.23, 0.36), (12.00, 0.30)],
];

/// Which credit button a glyph belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brand {
    Telegram,
    GitHub,
}

/// White RGBA pixels for a brand glyph (`size` x `size`): the glyph
/// is pure white and its shape lives in the alpha channel, so the
/// caller tints it to whatever colour the button needs.
pub fn brand_rgba(brand: Brand, size: u32) -> Vec<u8> {
    let size = clamp_size(size) as usize;
    let (view, polys): ((f64, f64), PolySet) = match brand {
        Brand::Telegram => (TELEGRAM_VIEW, TELEGRAM_POLYS),
        Brand::GitHub => (GITHUB_VIEW, GITHUB_POLYS),
    };
    // Fit the native grid into the square canvas, centred.
    let scale = (size as f64) / view.0.max(view.1);
    let ox = (size as f64 - view.0 * scale) / 2.0;
    let oy = (size as f64 - view.1 * scale) / 2.0;
    let mut out = Vec::with_capacity(size * size * 4);
    const SS: usize = 4;
    for y in 0..size {
        for x in 0..size {
            let mut covered = 0usize;
            for sy in 0..SS {
                for sx in 0..SS {
                    let px = (x as f64 + (sx as f64 + 0.5) / SS as f64 - ox) / scale;
                    let py = (y as f64 + (sy as f64 + 0.5) / SS as f64 - oy) / scale;
                    if inside_polys(polys, px, py) {
                        covered += 1;
                    }
                }
            }
            let a = (covered as f64 / (SS * SS) as f64 * 255.0).round() as u8;
            out.extend_from_slice(&[255, 255, 255, a]);
        }
    }
    out
}

/// Even-odd point-in-polygons test across every subpath.
fn inside_polys(polys: PolySet, x: f64, y: f64) -> bool {
    let mut inside = false;
    for pts in polys {
        let mut j = pts.len() - 1;
        for i in 0..pts.len() {
            let (xi, yi) = pts[i];
            let (xj, yj) = pts[j];
            if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
                inside = !inside;
            }
            j = i;
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn produces_a_full_rgba_buffer_with_a_transparent_corner() {
        let px = rgba(32, false);
        assert_eq!(px.len(), 32 * 32 * 4);
        // Top-left corner is outside the rounded tile.
        assert_eq!(px[3], 0, "corner should be transparent");
        // Centre is the cursor / tile, fully opaque.
        let centre = ((16 * 32) + 16) * 4;
        assert_eq!(px[centre + 3], 255);
    }

    #[test]
    fn oversized_icon_requests_are_clamped() {
        // The 16 px floor had no ceiling: a huge size overflowed
        // the buffer capacity (panic) instead of rendering.
        // Assert the clamp itself — rendering three 1024 px
        // icons in a debug test took over a minute.
        assert_eq!(clamp_size(u32::MAX), 1024);
        assert_eq!(clamp_size(0), 16);
        assert_eq!(clamp_size(256), 256);
    }

    #[test]
    fn partial_coverage_alpha_rounds_not_truncates() {
        // 4x4 supersampling gives coverage in sixteenths.
        // Truncating k/16 * 255 biased low-coverage edge
        // pixels low (1/16 read 15, half coverage 127);
        // rounding gives 16, 32, …, 128 for k = 1..=8, so
        // none of the truncated values may appear. (Above
        // half coverage both agree: 14/16 is 223 either way.)
        for px in [
            rgba(32, false),
            tray_rgba(32, true),
            brand_rgba(Brand::GitHub, 96),
        ] {
            let alphas: Vec<u8> = px.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
            assert!(
                alphas.iter().any(|a| (1..255).contains(a)),
                "test needs partial-coverage pixels"
            );
            assert!(
                alphas
                    .iter()
                    .all(|a| ![15, 31, 47, 63, 79, 95, 111, 127].contains(a)),
                "truncated alpha present: {:?}",
                alphas
                    .iter()
                    .find(|a| [15, 31, 47, 63, 79, 95, 111, 127].contains(a))
            );
        }
    }

    #[test]
    fn active_icon_differs_from_idle_icon() {
        assert_ne!(rgba(32, true), rgba(32, false));
    }

    #[test]
    fn tray_variant_fills_the_frame() {
        // Bright/mint glyph coverage at 16 px: the full-frame
        // variant must cover clearly more of the canvas than the
        // padded standard mark (that smallness is the bug).
        let coverage = |px: &[u8]| {
            px.as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[3] > 127 && (p[0] > 120 || p[1] > 150))
                .count()
        };
        let standard = coverage(&rgba(16, false));
        let tray = coverage(&tray_rgba(16, false));
        assert!(
            tray >= standard * 3 / 2,
            "tray glyph {tray} vs standard {standard} at 16px"
        );
        assert!(tray_rgba(16, false)[3] < 64, "corner mostly transparent");
        assert_ne!(tray_rgba(32, true), tray_rgba(32, false));
        let px = tray_rgba(256, false);
        let has = |want: [u8; 3]| {
            px.as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] == want[0] && p[1] == want[1] && p[2] == want[2] && p[3] == 255)
        };
        assert!(has([235, 241, 248]), "cursor colour present");
        assert!(has([96, 232, 170]), "mint present");
    }

    #[test]
    fn brand_glyphs_render_their_marks() {
        for brand in [Brand::Telegram, Brand::GitHub] {
            let px = brand_rgba(brand, 96);
            assert_eq!(px.len(), 96 * 96 * 4);
            // Corners are outside both marks.
            assert_eq!(px[3], 0, "{brand:?} corner should be transparent");
            // Each mark fills a sane share of the canvas.
            let filled = px.as_chunks::<4>().0.iter().filter(|p| p[3] > 127).count();
            let share = filled as f64 / (96.0 * 96.0);
            assert!(share > 0.05 && share < 0.65, "{brand:?} fills {share:.2}");
        }
        // The GitHub cut-out, probed on the 24-grid (canvas is 4x):
        // (12, 1.2) is filled disc above the head, (12, 10) is the
        // unfilled cat at the head's centre.
        let px = brand_rgba(Brand::GitHub, 96);
        let alpha = |gx: f64, gy: f64| {
            let x = (gx / 24.0 * 96.0) as usize;
            let y = (gy / 24.0 * 96.0) as usize;
            px[((y * 96) + x) * 4 + 3]
        };
        assert_eq!(alpha(12.0, 1.2), 255, "disc above the head is filled");
        assert_eq!(alpha(12.0, 10.0), 0, "octocat cut-out stays empty");
    }

    #[test]
    fn mark_uses_the_b2_colours() {
        let px = rgba(256, false);
        let has = |want: [u8; 3]| {
            px.as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] == want[0] && p[1] == want[1] && p[2] == want[2] && p[3] == 255)
        };
        assert!(has([22, 28, 38]), "tile colour present");
        assert!(has([235, 241, 248]), "cursor colour present");
        assert!(has([96, 232, 170]), "mint ring/burst present");
    }
}
