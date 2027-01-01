//! Pixel preparation, OKLab color binning, palette ladder, and automatic image analysis.

use super::{flatten, lab_dist, oklab, AlphaOptions, AnalyzeResult, TraceOptions};
use std::collections::HashMap;

pub const SENS: [f64; 3] = [0.11, 0.065, 0.04];

#[derive(Debug, Clone)]
pub struct ColorBin {
    pub n: f64,
    pub lab: [f64; 3],
    pub rep: [f64; 3],
    pub rep_n: f64,
}

/// Average each pixel with nearby ones of similar color: removes noise while keeping edges.
pub fn denoise(px: &[u8], w: usize, h: usize, r: usize, threshold: i32) -> Vec<u8> {
    let mut out = vec![0u8; px.len()];
    for y in 0..h {
        let y0 = y.saturating_sub(r);
        let y1 = (y + r).min(h - 1);
        for x in 0..w {
            let x0 = x.saturating_sub(r);
            let x1 = (x + r).min(w - 1);
            let i = (y * w + x) * 4;
            let rr = px[i] as i32;
            let gg = px[i + 1] as i32;
            let bb = px[i + 2] as i32;
            let aa = px[i + 3] as i32;
            let mut sr = 0u64;
            let mut sg = 0u64;
            let mut sb = 0u64;
            let mut n = 0u64;
            for v in y0..=y1 {
                for u in x0..=x1 {
                    let j = (v * w + u) * 4;
                    if (px[j] as i32 - rr).abs() <= threshold
                        && (px[j + 1] as i32 - gg).abs() <= threshold
                        && (px[j + 2] as i32 - bb).abs() <= threshold
                        && (px[j + 3] as i32 - aa).abs() <= threshold
                    {
                        sr += px[j] as u64;
                        sg += px[j + 1] as u64;
                        sb += px[j + 2] as u64;
                        n += 1;
                    }
                }
            }
            out[i] = (sr / n) as u8;
            out[i + 1] = (sg / n) as u8;
            out[i + 2] = (sb / n) as u8;
            out[i + 3] = px[i + 3];
        }
    }
    out
}

/// Returns 1 where a pixel agrees with its horizontal/vertical neighbors within `threshold`.
pub fn flat_mask(px: &[u8], w: usize, h: usize, threshold: i32) -> Vec<u8> {
    let mut m = vec![1u8; w * h];
    let differ = |i: usize, j: usize| -> bool {
        let a = i * 4;
        let b = j * 4;
        (px[a] as i32 - px[b] as i32).abs() > threshold
            || (px[a + 1] as i32 - px[b + 1] as i32).abs() > threshold
            || (px[a + 2] as i32 - px[b + 2] as i32).abs() > threshold
            || (px[a + 3] as i32 - px[b + 3] as i32).abs() > threshold
    };
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if x + 1 < w && differ(i, i + 1) {
                m[i] = 0;
                m[i + 1] = 0;
            }
            if y + 1 < h && differ(i, i + w) {
                m[i] = 0;
                m[i + w] = 0;
            }
        }
    }
    m
}

pub struct PreparedPixels {
    pub base: Vec<u8>,
    pub px: Vec<u8>,
    pub flat: Vec<u8>,
}

pub fn prepare(src: &[u8], w: usize, h: usize, o: &TraceOptions) -> PreparedPixels {
    let base = if o.alpha == "flat" {
        flatten(src, o.background)
    } else {
        src.to_vec()
    };
    let px = if o.image_type == "photo" {
        let thr = match o.quality.as_str() {
            "high" => 14,
            "medium" => 24,
            _ => 36,
        };
        denoise(&base, w, h, 2, thr)
    } else if o.quality == "medium" {
        denoise(&base, w, h, 1, 20)
    } else if o.quality == "low" {
        denoise(&base, w, h, 2, 44)
    } else {
        base.clone()
    };
    let flat_thr = match o.quality.as_str() {
        "high" => 5,
        "medium" => 14,
        _ => 26,
    };
    let flat = flat_mask(&px, w, h, flat_thr);
    PreparedPixels { base, px, flat }
}

fn absorb(a: &mut ColorBin, b: &ColorBin) {
    let n = a.n + b.n;
    if n > 0.0 {
        for k in 0..3 {
            a.lab[k] = (a.lab[k] * a.n + b.lab[k] * b.n) / n;
        }
    }
    if b.rep_n > a.rep_n {
        a.rep = b.rep;
        a.rep_n = b.rep_n;
    }
    a.n = n;
}

pub fn color_bins(px: &[u8], mask: Option<&[u8]>, keep_rare: bool) -> Vec<ColorBin> {
    let mut map: HashMap<u32, (u64, u64, u64, u64)> = HashMap::new();
    let count = px.len() / 4;
    for p in 0..count {
        let i = p * 4;
        if px[i + 3] < 128 {
            continue;
        }
        if let Some(m) = mask {
            if m[p] == 0 {
                continue;
            }
        }
        let k = ((px[i] as u32 >> 3) << 10)
            | ((px[i + 1] as u32 >> 3) << 5)
            | (px[i + 2] as u32 >> 3);
        let entry = map.entry(k).or_insert((0, 0, 0, 0));
        entry.0 += 1;
        entry.1 += px[i] as u64;
        entry.2 += px[i + 1] as u64;
        entry.3 += px[i + 2] as u64;
    }
    let mut all: Vec<ColorBin> = map
        .into_values()
        .map(|(n, r, g, b)| {
            let nf = n as f64;
            let rgb = [r as f64 / nf, g as f64 / nf, b as f64 / nf];
            ColorBin {
                n: nf,
                lab: oklab(rgb[0], rgb[1], rgb[2]),
                rep: rgb,
                rep_n: nf,
            }
        })
        .collect();
    all.sort_by(|a, b| b.n.partial_cmp(&a.n).unwrap_or(std::cmp::Ordering::Equal));
    if all.is_empty() {
        return vec![ColorBin {
            n: 1.0,
            lab: oklab(0.0, 0.0, 0.0),
            rep: [0.0, 0.0, 0.0],
            rep_n: 1.0,
        }];
    }
    let split = all.len().min(256);
    let mut head: Vec<ColorBin> = all.drain(..split).collect();
    for b in all {
        let mut best_idx = 0usize;
        let mut bd = f64::INFINITY;
        for (idx, c) in head.iter().enumerate() {
            let d = lab_dist(b.lab, c.lab);
            if d < bd {
                bd = d;
                best_idx = idx;
            }
        }
        if keep_rare && bd > 0.05 && b.n > 3.0 && head.len() < 400 {
            head.push(b);
        } else {
            absorb(&mut head[best_idx], &b);
        }
    }
    head
}

fn merge_colors<F, S, O>(
    bins: &[ColorBin],
    cost: F,
    stop: S,
    mut on_step: O,
) -> Vec<ColorBin>
where
    F: Fn(&ColorBin, &ColorBin) -> f64,
    S: Fn(f64, usize) -> bool,
    O: FnMut(&[ColorBin]),
{
    let mut c: Vec<ColorBin> = bins.to_vec();
    loop {
        on_step(&c);
        let mut bi: Option<usize> = None;
        let mut bj: usize = 0;
        let mut bd = f64::INFINITY;
        for i in 0..c.len() {
            for j in (i + 1)..c.len() {
                let d = cost(&c[i], &c[j]);
                if d < bd {
                    bd = d;
                    bi = Some(i);
                    bj = j;
                }
            }
        }
        let Some(i) = bi else { return c };
        if stop(bd, c.len()) {
            return c;
        }
        let removed = c.remove(bj);
        absorb(&mut c[i], &removed);
    }
}

#[inline]
pub fn to_rgb(c: &ColorBin) -> [u8; 3] {
    [
        c.rep[0].round().clamp(0.0, 255.0) as u8,
        c.rep[1].round().clamp(0.0, 255.0) as u8,
        c.rep[2].round().clamp(0.0, 255.0) as u8,
    ]
}

#[inline]
fn by_distance(a: &ColorBin, b: &ColorBin) -> f64 {
    lab_dist(a.lab, b.lab)
}

#[inline]
fn by_weight(a: &ColorBin, b: &ColorBin) -> f64 {
    let d = lab_dist(a.lab, b.lab);
    ((a.n * b.n) / (a.n + b.n)).sqrt() * d * d
}

pub fn flex_colors(bins: &[ColorBin], thr: f64, max: usize) -> Vec<ColorBin> {
    let c = merge_colors(bins, by_distance, |d, n| d > thr && n <= max, |_| {});
    let total: f64 = c.iter().map(|b| b.n).sum();
    let min_n = (total * 0.00004).max(3.0);
    let mut kept: Vec<ColorBin> = c.iter().filter(|b| b.n >= min_n).cloned().collect();
    if kept.is_empty() {
        kept = c;
    }
    kept.sort_by(|a, b| b.n.partial_cmp(&a.n).unwrap_or(std::cmp::Ordering::Equal));
    kept
}

/// Returns `palettes[n]` = best n-color palette for `n = 1..=24` (index 0 is `None`).
pub fn palette_ladder(bins: &[ColorBin]) -> Vec<Option<Vec<[u8; 3]>>> {
    let start = merge_colors(bins, by_distance, |d, _| d > 0.025, |_| {});
    let mut out: Vec<Option<Vec<[u8; 3]>>> = vec![None; 25];
    merge_colors(
        &start,
        by_weight,
        |_, n| n <= 1,
        |c| {
            if c.len() <= 24 {
                let mut sorted = c.to_vec();
                sorted.sort_by(|a, b| b.n.partial_cmp(&a.n).unwrap_or(std::cmp::Ordering::Equal));
                out[c.len()] = Some(sorted.iter().map(to_rgb).collect());
            }
        },
    );
    out
}

/// Automatically detects artwork type (aa/alias/photo), quality, alpha presence, and palettes.
pub fn analyze(src: &[u8], w: usize, h: usize, alpha_opts: &AlphaOptions) -> AnalyzeResult {
    let flat_bg = alpha_opts.alpha.as_deref() == Some("flat");
    let px = if flat_bg {
        flatten(src, alpha_opts.background.unwrap_or([255, 255, 255]))
    } else {
        src.to_vec()
    };
    let n = w * h;
    let mut has_alpha = false;
    for i in (3..src.len()).step_by(4) {
        if src[i] < 250 {
            has_alpha = true;
            break;
        }
    }

    let loose = flat_mask(&px, w, h, 14);
    let strict = flat_mask(&px, w, h, 0);
    let n_loose: usize = loose.iter().map(|&v| v as usize).sum();
    let n_strict: usize = strict.iter().map(|&v| v as usize).sum();

    let use_mask = if n_loose as f64 > n as f64 * 0.02 {
        Some(loose.as_slice())
    } else {
        None
    };
    let bins = color_bins(&px, use_mask, false);
    let flex = flex_colors(&bins, SENS[1], 64);

    let reps: Vec<[f64; 3]> = flex
        .iter()
        .take(24)
        .map(|c| oklab(c.rep[0], c.rep[1], c.rep[2]))
        .collect();
    let mut solid = 0.0;
    let mut total = 0.0;
    for b in &bins {
        total += b.n;
        if reps.iter().any(|&r| lab_dist(r, b.lab) < 0.03) {
            solid += b.n;
        }
    }
    solid /= if total > 0.0 { total } else { 1.0 };
    let noise = if n_loose > 0 {
        1.0 - n_strict as f64 / n_loose as f64
    } else {
        1.0
    };

    let mut edge = 0usize;
    let mut blended = 0usize;
    let mut near: HashMap<u32, bool> = HashMap::new();
    for i in 0..n {
        if loose[i] != 0 || px[i * 4 + 3] < 5 {
            continue;
        }
        edge += 1;
        let r = px[i * 4];
        let g = px[i * 4 + 1];
        let b = px[i * 4 + 2];
        let k = ((r as u32) << 16) | ((g as u32) << 8) | b as u32;
        let far = *near.entry(k).or_insert_with(|| {
            let l = oklab(r as f64, g as f64, b as f64);
            flex.iter().all(|c| lab_dist(c.lab, l) > 0.05)
        });
        if far || px[i * 4 + 3] < 250 {
            blended += 1;
        }
    }
    let blend = if edge > 0 {
        blended as f64 / edge as f64
    } else {
        0.0
    };

    let image_type = if solid < 0.8 {
        "photo"
    } else if blend > 0.12 {
        "aa"
    } else {
        "alias"
    };
    let quality = if image_type == "photo" || noise < 0.06 {
        "high"
    } else if noise < 0.6 {
        "medium"
    } else {
        "low"
    };

    AnalyzeResult {
        image_type: image_type.to_string(),
        quality: quality.to_string(),
        has_alpha,
        palettes: palette_ladder(&bins),
        suggested: flex.len().clamp(2, 24),
    }
}
