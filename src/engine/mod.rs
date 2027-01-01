//! Vectorin native multi-core raster-to-vector tracing engine.
//!
//! Faithful Rust port of the shared-boundary Bezier tracing algorithm:
//! - `palette`: denoising, flat-area detection, OKLab color binning, palette ladder, auto-analysis
//! - `segment`: diagonal-aware connected components, blended-edge labeling, tidy & background removal
//! - `refine`: parallel sub-pixel analysis-by-synthesis MCMC solver (`rayon`)
//! - `trace`: sub-pixel boundary tracing, corner detection, arena-based joint curve fitting & assembly

pub mod palette;
pub mod refine;
pub mod segment;
pub mod trace;

use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, OnceLock,
};

pub type ProgressCallback = Arc<dyn Fn(&str, Option<f64>) + Send + Sync>;
pub type CancelFlag = Arc<AtomicBool>;

pub fn is_cancelled(cancel: Option<&CancelFlag>) -> bool {
    cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false)
}

pub fn emit_progress(progress: Option<&ProgressCallback>, stage: &str, part: Option<f64>) {
    if let Some(cb) = progress {
        cb(stage, part);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceOptions {
    #[serde(rename = "type", default = "default_type")]
    pub image_type: String,
    #[serde(default = "default_quality")]
    pub quality: String,
    #[serde(default = "default_color_mode")]
    pub color_mode: String,
    #[serde(default = "default_n_colors")]
    pub n_colors: usize,
    #[serde(default)]
    pub palette: Option<Vec<[u8; 3]>>,
    #[serde(default = "default_alpha")]
    pub alpha: String,
    #[serde(default = "default_bg")]
    pub background: [u8; 3],
    #[serde(default = "default_remove_bg")]
    pub remove_bg: String,
    #[serde(default = "default_true")]
    pub precise: bool,
    #[serde(default = "default_true")]
    pub aa: bool,
    #[serde(default = "default_sensitivity")]
    pub sensitivity: usize,
    #[serde(default = "default_complexity")]
    pub complexity: f64,
    #[serde(default)]
    pub min_pixels: usize,
    #[serde(default = "default_true")]
    pub cluster: bool,
    #[serde(default = "default_smooth")]
    pub smooth: f64,
    #[serde(default = "default_true")]
    pub corners: bool,
    #[serde(default = "default_nodes")]
    pub nodes: f64,
}

fn default_type() -> String {
    "aa".to_string()
}
fn default_quality() -> String {
    "high".to_string()
}
fn default_color_mode() -> String {
    "flex".to_string()
}
fn default_n_colors() -> usize {
    8
}
fn default_alpha() -> String {
    "keep".to_string()
}
fn default_bg() -> [u8; 3] {
    [255, 255, 255]
}
fn default_remove_bg() -> String {
    "none".to_string()
}
fn default_true() -> bool {
    true
}
fn default_sensitivity() -> usize {
    1
}
fn default_complexity() -> f64 {
    92.0
}
fn default_smooth() -> f64 {
    5.0
}
fn default_nodes() -> f64 {
    88.0
}

impl Default for TraceOptions {
    fn default() -> Self {
        let (aa, sensitivity, complexity, min_pixels, cluster, smooth, corners, nodes) =
            defaults("aa", "high");
        Self {
            image_type: "aa".to_string(),
            quality: "high".to_string(),
            color_mode: "flex".to_string(),
            n_colors: 8,
            palette: None,
            alpha: "keep".to_string(),
            background: [255, 255, 255],
            remove_bg: "none".to_string(),
            precise: true,
            aa,
            sensitivity,
            complexity,
            min_pixels,
            cluster,
            smooth,
            corners,
            nodes,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AlphaOptions {
    #[serde(default)]
    pub alpha: Option<String>,
    #[serde(default)]
    pub background: Option<[u8; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzeResult {
    #[serde(rename = "type")]
    pub image_type: String,
    pub quality: String,
    pub has_alpha: bool,
    pub palettes: Vec<Option<Vec<[u8; 3]>>>,
    pub suggested: usize,
}

#[derive(Debug, Clone)]
pub struct SegmentData {
    pub w: usize,
    pub h: usize,
    pub s: usize,
    pub lab: Vec<i32>,
    /// Each color is `[r, g, b, a]` or `[r, g, b, a, seen]` (when background removed).
    pub colors: Vec<Vec<u8>>,
    pub sure: Option<Vec<u8>>,
    pub px: Option<Vec<u8>>,
    pub full: Option<[usize; 2]>,
    pub sigma: f64,
    pub slack: f64,
    pub noise: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorLoop {
    pub start: [f64; 2],
    pub segs: Vec<Vec<f64>>,
    pub solid: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Shape {
    pub color: [u8; 3],
    pub area: f64,
    pub loops: Vec<VectorLoop>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorResult {
    pub w: f64,
    pub h: f64,
    pub shapes: Vec<Shape>,
    pub nodes: usize,
}

#[inline]
pub fn clamp_f64(v: f64, a: f64, b: f64) -> f64 {
    if v < a {
        a
    } else if v > b {
        b
    } else {
        v
    }
}

#[inline]
pub fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// sRGB -> linear light lookup table (0..=255 -> 0.0..=1.0).
pub fn lin_table() -> &'static [f64; 256] {
    static LIN: OnceLock<[f64; 256]> = OnceLock::new();
    LIN.get_or_init(|| {
        let mut t = [0.0f64; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let c = i as f64 / 255.0;
            *slot = if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
        }
        t
    })
}

/// Converts sRGB (0..=255 floats) to OKLab `[L, a, b]`.
#[inline]
pub fn oklab(r: f64, g: f64, b: f64) -> [f64; 3] {
    let lin = lin_table();
    let ri = (r.round() as isize).clamp(0, 255) as usize;
    let gi = (g.round() as isize).clamp(0, 255) as usize;
    let bi = (b.round() as isize).clamp(0, 255) as usize;
    let rr = lin[ri];
    let gg = lin[gi];
    let bb = lin[bi];
    let l = (0.412_221_470_8 * rr + 0.536_332_536_3 * gg + 0.051_445_992_9 * bb).cbrt();
    let m = (0.211_903_498_2 * rr + 0.680_699_545_1 * gg + 0.107_396_956_6 * bb).cbrt();
    let s = (0.088_302_461_9 * rr + 0.281_718_837_6 * gg + 0.629_978_700_5 * bb).cbrt();
    [
        0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s,
    ]
}

#[inline]
pub fn lab_dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dl = a[0] - b[0];
    let da = a[1] - b[1];
    let db = a[2] - b[2];
    (dl * dl + da * da + db * db).sqrt()
}

/// Advanced values implied by image type + quality choice.
pub fn defaults(img_type: &str, quality: &str) -> (bool, usize, f64, usize, bool, f64, bool, f64) {
    let q = match quality {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    };
    match img_type {
        "photo" => (
            false,
            1,
            [80.0, 55.0, 25.0][q],
            0,
            false,
            [35.0, 45.0, 60.0][q],
            false,
            [70.0, 55.0, 35.0][q],
        ),
        "alias" => (
            false,
            [2, 1, 0][q],
            [95.0, 65.0, 35.0][q],
            0,
            true,
            [30.0, 45.0, 65.0][q],
            true,
            [60.0, 50.0, 40.0][q],
        ),
        _ => (
            true,
            [2, 1, 0][q],
            [92.0, 65.0, 35.0][q],
            0,
            true,
            [5.0, 25.0, 55.0][q],
            true,
            [88.0, 70.0, 50.0][q],
        ),
    }
}

#[inline]
pub fn chroma_for(quality: &str) -> f64 {
    match quality {
        "high" => 1.0,
        "medium" => 0.4,
        _ => 0.3,
    }
}

/// Premultiplied color measurement with optional chroma attenuation for compressed inputs.
#[inline]
pub fn measure(r: f64, g: f64, b: f64, a: f64, chroma: f64) -> [f64; 4] {
    let k = a / 255.0;
    if (chroma - 1.0).abs() < f64::EPSILON {
        return [r * k, g * k, b * k, a];
    }
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    let q = 1.732 * k;
    [
        y * q,
        (b - y) * 0.564 * q * chroma,
        (r - y) * 0.713 * q * chroma,
        a,
    ]
}

/// Composites RGBA bytes onto a solid RGB background.
pub fn flatten(px: &[u8], bg: [u8; 3]) -> Vec<u8> {
    let mut out = px.to_vec();
    let br = bg[0] as f64;
    let bg_g = bg[1] as f64;
    let bb = bg[2] as f64;
    for chunk in out.chunks_exact_mut(4) {
        if chunk[3] == 255 {
            continue;
        }
        let a = chunk[3] as f64 / 255.0;
        chunk[0] = lerp(br, chunk[0] as f64, a).round().clamp(0.0, 255.0) as u8;
        chunk[1] = lerp(bg_g, chunk[1] as f64, a).round().clamp(0.0, 255.0) as u8;
        chunk[2] = lerp(bb, chunk[2] as f64, a).round().clamp(0.0, 255.0) as u8;
        chunk[3] = 255;
    }
    out
}

#[inline]
pub fn color_alpha(c: &[u8]) -> u8 {
    c.get(3).copied().unwrap_or(255)
}

#[inline]
pub fn color_seen(c: &[u8]) -> u8 {
    c.get(4).copied().unwrap_or_else(|| color_alpha(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_two_color_image(w: usize, h: usize) -> Vec<u8> {
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let inside = (16..48).contains(&x) && (16..48).contains(&y);
                let col = if inside {
                    [230u8, 80, 40, 255]
                } else {
                    [245u8, 245, 245, 255]
                };
                px[i..i + 4].copy_from_slice(&col);
            }
        }
        px
    }

    #[test]
    fn test_oklab_bounds() {
        let black = oklab(0.0, 0.0, 0.0);
        let white = oklab(255.0, 255.0, 255.0);
        assert!(black[0].abs() < 1e-4);
        assert!((white[0] - 1.0).abs() < 1e-3);
        assert!(lab_dist(black, white) > 0.99);
    }

    #[test]
    fn test_flatten_blends_alpha() {
        let px = [0u8, 0, 0, 128, 255, 0, 0, 255];
        let out = flatten(&px, [255, 255, 255]);
        assert_eq!(out[3], 255);
        assert!(out[0] > 120 && out[0] < 135);
        assert_eq!(&out[4..8], &[255, 0, 0, 255]);
    }

    #[test]
    fn test_analyze_segment_trace_pipeline() {
        let (w, h) = (64, 64);
        let px = synthetic_two_color_image(w, h);
        let info = palette::analyze(&px, w, h, &AlphaOptions::default());
        assert!(!info.has_alpha);
        assert!(info.suggested >= 2);
        assert!(!info.palettes.is_empty());

        let opts = TraceOptions {
            image_type: "alias".to_string(),
            quality: "high".to_string(),
            precise: false,
            aa: false,
            ..Default::default()
        };
        let seg = segment::segment(&px, w, h, &opts, None, None).expect("segment failed");
        assert_eq!(seg.w, w);
        assert_eq!(seg.h, h);
        assert!(seg.colors.len() >= 2);

        let vec = trace::trace(&px, &seg, &opts, None, None).expect("trace failed");
        assert_eq!(vec.w, w as f64);
        assert_eq!(vec.h, h as f64);
        assert!(vec.shapes.len() >= 2);
        assert!(vec.nodes >= 4);
    }

    fn synthetic_aa_logo(w: usize, h: usize) -> Vec<u8> {
        let mut px = vec![0u8; w * h * 4];
        let cx = w as f64 * 0.5;
        let cy = h as f64 * 0.5;
        let r_outer = w as f64 * 0.36;
        let r_inner = w as f64 * 0.18;
        for y in 0..h {
            for x in 0..w {
                let dx = x as f64 + 0.5 - cx;
                let dy = y as f64 + 0.5 - cy;
                let d = (dx * dx + dy * dy).sqrt();
                // Simple anti-aliased edge blend
                let t_outer = (r_outer + 0.7 - d).clamp(0.0, 1.4) / 1.4;
                let t_inner = (r_inner + 0.7 - d).clamp(0.0, 1.4) / 1.4;
                let bg = [248.0, 245.0, 240.0];
                let ring = [225.0, 95.0, 45.0];
                let core = [35.0, 65.0, 140.0];
                let r = lerp(lerp(bg[0], ring[0], t_outer), core[0], t_inner).round() as u8;
                let g = lerp(lerp(bg[1], ring[1], t_outer), core[1], t_inner).round() as u8;
                let b = lerp(lerp(bg[2], ring[2], t_outer), core[2], t_inner).round() as u8;
                let i = (y * w + x) * 4;
                px[i..i + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        px
    }

    #[test]
    fn test_precise_logo_aa_curves() {
        let (w, h) = (96, 96);
        let px = synthetic_aa_logo(w, h);
        for precise in [false, true] {
            let opts = TraceOptions {
                image_type: "aa".to_string(),
                quality: "high".to_string(),
                precise,
                aa: true,
                ..Default::default()
            };
            let seg = if precise {
                refine::precise_segment(&px, w, h, &opts, None, None).expect("precise_segment failed")
            } else {
                segment::segment(&px, w, h, &opts, None, None).expect("segment failed")
            };
            assert!(seg.colors.len() >= 2, "precise={precise}: expected >=2 colors");
            let vec = trace::trace(&px, &seg, &opts, None, None).expect("trace failed");
            assert!(vec.shapes.len() >= 3, "precise={precise}: got {} shapes", vec.shapes.len());
            assert!(vec.nodes >= 8, "precise={precise}: got {} nodes", vec.nodes);
            let total_area: f64 = vec.shapes.iter().map(|s| s.area.abs()).sum();
            assert!(total_area > 0.0, "precise={precise}: total area must be > 0");
            for s in &vec.shapes {
                for l in &s.loops {
                    assert!(l.start[0] >= -2.0 && l.start[0] <= w as f64 + 2.0);
                    assert!(l.start[1] >= -2.0 && l.start[1] <= h as f64 + 2.0);
                }
            }
        }
    }

    #[test]
    fn test_alpha_transparency_and_remove_bg() {
        let (w, h) = (64, 64);
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let inside = (16..48).contains(&x) && (16..48).contains(&y);
                let col = if inside {
                    [20u8, 130, 110, 255]
                } else {
                    [0u8, 0, 0, 0]
                };
                px[i..i + 4].copy_from_slice(&col);
            }
        }
        let info = palette::analyze(&px, w, h, &AlphaOptions::default());
        assert!(info.has_alpha);

        for (alpha, remove_bg) in [("keep", "none"), ("flat", "edge")] {
            let opts = TraceOptions {
                image_type: "alias".to_string(),
                quality: "high".to_string(),
                alpha: alpha.to_string(),
                background: [255, 255, 255],
                remove_bg: remove_bg.to_string(),
                precise: false,
                aa: false,
                ..Default::default()
            };
            let seg = segment::segment(&px, w, h, &opts, None, None).expect("segment failed");
            let vec = trace::trace(&px, &seg, &opts, None, None).expect("trace failed");
            assert!(!vec.shapes.is_empty(), "alpha={alpha} remove_bg={remove_bg}: no shapes");
        }
    }

    #[test]
    fn test_photo_gradient_pipeline() {
        let (w, h) = (96, 96);
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let r = (x * 255 / w) as u8;
                let g = (y * 255 / h) as u8;
                let b = (180 - (x * 120 / w)) as u8;
                px[i..i + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        let opts = TraceOptions {
            image_type: "photo".to_string(),
            quality: "medium".to_string(),
            precise: false,
            aa: false,
            ..Default::default()
        };
        let seg = segment::segment(&px, w, h, &opts, None, None).expect("photo segment failed");
        assert!(seg.colors.len() >= 2);
        let vec = trace::trace(&px, &seg, &opts, None, None).expect("photo trace failed");
        assert!(vec.shapes.len() >= 2);
    }

    #[test]
    fn test_pixel_art_alias_corners() {
        let (w, h) = (32, 32);
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let col = if x < 16 && y < 16 {
                    [235u8, 64, 52, 255]
                } else if x >= 16 && y < 16 {
                    [52u8, 168, 83, 255]
                } else if x < 16 && y >= 16 {
                    [66u8, 133, 244, 255]
                } else {
                    [251u8, 188, 5, 255]
                };
                px[i..i + 4].copy_from_slice(&col);
            }
        }
        let opts = TraceOptions {
            image_type: "alias".to_string(),
            quality: "high".to_string(),
            precise: false,
            aa: false,
            ..Default::default()
        };
        let seg = segment::segment(&px, w, h, &opts, None, None).expect("pixel segment failed");
        assert_eq!(seg.colors.len(), 4);
        let vec = trace::trace(&px, &seg, &opts, None, None).expect("pixel trace failed");
        assert_eq!(vec.shapes.len(), 4);
    }
}
