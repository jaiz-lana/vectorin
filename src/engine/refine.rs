//! Precision sub-pixel segmentation by analysis-by-synthesis, parallelized with `rayon`.

use super::{
    chroma_for, clamp_f64, color_alpha, emit_progress, flatten, is_cancelled, measure,
    segment::{segment, tidy},
    CancelFlag, ProgressCallback, SegmentData, TraceOptions,
};
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

const HALO: usize = 10;

/// Abramowitz-Stegun 7.1.26 error function approximation.
#[inline]
fn erf(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t)
            * (-x * x).exp();
    if x < 0.0 {
        -y
    } else {
        y
    }
}

/// Estimates blur radius (sigma, in pixels) of edges beyond ordinary anti-aliasing.
pub fn estimate_blur(px: &[u8], w: usize, h: usize) -> f64 {
    let mut spread = Vec::new();
    let lum: Vec<f64> = px
        .chunks_exact(4)
        .map(|p| (0.3 * p[0] as f64 + 0.59 * p[1] as f64 + 0.11 * p[2] as f64) * (p[3] as f64 / 255.0))
        .collect();

    let mut scan = |n: usize, m: usize, step: usize, side: usize| {
        if m < 3 || n < 5 {
            return;
        }
        for r in 1..(m - 1) {
            let at = |i: usize| r * side + i * step;
            let mut i = 2usize;
            while i + 2 < n {
                let d = lum[at(i)] - lum[at(i - 1)];
                if d.abs() < 3.0 {
                    i += 1;
                    continue;
                }
                let sign = d.signum();
                let mut j = i;
                let mut sum = 0.0;
                let mut mean = 0.0;
                let mut tilt = 0.0;
                while j < n && (lum[at(j)] - lum[at(j - 1)]) * sign > 1.5 {
                    let v = (lum[at(j)] - lum[at(j - 1)]).abs();
                    sum += v;
                    mean += v * j as f64;
                    tilt += (lum[at(j) + side] - lum[at(j) - side]).abs() / 2.0;
                    j += 1;
                }
                if sum > 60.0 && tilt < sum * 0.25 {
                    mean /= sum;
                    let mut v = 0.0;
                    for k in i..j {
                        v += (lum[at(k)] - lum[at(k - 1)]).abs() * (k as f64 - mean).powi(2);
                    }
                    spread.push(v / sum);
                }
                i = j + 1;
            }
        }
    };

    scan(w, h, 1, w);
    scan(h, w, w, 1);
    if spread.len() < 20 {
        return 0.0;
    }
    spread.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let s2 = spread[spread.len() >> 1] - 1.0 / 6.0;
    if s2 > 0.64 && spread[spread.len() * 2 / 10] - 1.0 / 6.0 < 0.06 {
        return 0.0;
    }
    if s2 < 0.06 {
        0.0
    } else {
        s2.sqrt().min(3.0)
    }
}

#[inline]
fn step_fn(x: f64, g: f64) -> f64 {
    if g > 0.0 {
        (x * (1.0 + erf(x / (g * std::f64::consts::SQRT_2)))) / 2.0
            + g * 0.39894 * (-(x * x) / (2.0 * g * g)).exp()
    } else {
        x.max(0.0)
    }
}

/// Measures how far pixels across clean edges stray from an ideal blurred step.
pub fn misfit(px: &[u8], w: usize, h: usize, sigma: f64) -> Option<f64> {
    let lum: Vec<f64> = px
        .chunks_exact(4)
        .map(|p| (0.3 * p[0] as f64 + 0.59 * p[1] as f64 + 0.11 * p[2] as f64) * (p[3] as f64 / 255.0))
        .collect();
    let mut all = Vec::new();

    let mut scan = |n: usize, m: usize, along: usize, side: usize| {
        if m < 7 || n < 10 {
            return;
        }
        for r in 3..(m - 3) {
            let mut i = 4usize;
            while i + 5 < n {
                let at = |q: usize, k: usize| lum[q * side + k * along];
                let a = at(r, i - 1);
                let d = at(r, i) - a;
                if d.abs() < 3.0 {
                    i += 1;
                    continue;
                }
                let first = i;
                while i + 4 < n && (at(r, i + 1) - at(r, i)) * d.signum() > 1.5 {
                    i += 1;
                }
                let b = at(r, i);
                let contrast = b - a;
                if contrast.abs() < 60.0 || i - first > 5 {
                    i += 1;
                    continue;
                }
                let lo = first.saturating_sub(3);
                let hi = (i + 3).min(n - 1);
                let mut pos = Vec::with_capacity(7);
                for q in (r - 3)..=(r + 3) {
                    if (at(q, lo) - a).abs() > 0.06 * contrast.abs()
                        || (at(q, hi) - b).abs() > 0.06 * contrast.abs()
                    {
                        break;
                    }
                    let mut x = lo as f64;
                    for k in lo..=hi {
                        x += 1.0 - (at(q, k) - a) / contrast;
                    }
                    pos.push(x);
                }
                if pos.len() < 7 {
                    i += 1;
                    continue;
                }
                let mean = pos.iter().sum::<f64>() / 7.0;
                let bend = pos
                    .iter()
                    .enumerate()
                    .map(|(k, &y)| y * ((k as f64 - 3.0).powi(2) - 4.0))
                    .sum::<f64>()
                    / 84.0;
                let slope = pos
                    .iter()
                    .enumerate()
                    .map(|(k, &y)| y * (k as f64 - 3.0))
                    .sum::<f64>()
                    / 28.0;
                if slope.abs() > 1.05 {
                    i += 1;
                    continue;
                }
                let mut e = 0.0;
                let mut mixed = 0usize;
                for k in lo..=hi {
                    let mut t = 0.0;
                    for v in 0..8 {
                        let x = mean - 4.0 * bend + slope * ((v as f64 + 0.5) / 8.0 - 0.5);
                        t += (step_fn(k as f64 + 1.0 - x, sigma) - step_fn(k as f64 - x, sigma)) / 8.0;
                    }
                    e += ((at(r, k) - a) / contrast - t).powi(2);
                    if t > 0.01 && t < 0.99 {
                        mixed += 1;
                    }
                }
                if mixed > 0 {
                    all.push(e / mixed as f64);
                }
                i += 1;
            }
        }
    };

    scan(w, h, 1, w);
    scan(h, w, w, 1);
    if all.len() < 20 {
        return None;
    }
    all.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let keep = ((all.len() as f64) * 0.9).ceil() as usize;
    let avg = all[..keep].iter().sum::<f64>() / keep as f64;
    Some(avg.sqrt())
}

fn tint(px: &[u8], w: usize, h: usize) -> f64 {
    if w < 3 || h < 3 {
        return 0.0;
    }
    let gap = |a: usize, b: usize| -> f64 {
        let dr = px[a] as f64 - px[b] as f64;
        let dg = px[a + 1] as f64 - px[b + 1] as f64;
        let db = px[a + 2] as f64 - px[b + 2] as f64;
        dr * dr + dg * dg + db * db
    };
    let ww = (w * 4) as isize;
    let ring: [isize; 8] = [-4, 4, -ww, ww, -ww - 4, -ww + 4, ww - 4, ww + 4];
    let mut all = Vec::new();
    for y in 1..(h - 1) {
        for x in 1..(w - 1) {
            let i = (y * w + x) * 4;
            let iw = w * 4;
            if gap(i, i + 4) + gap(i, i - 4) + gap(i, i + iw) + gap(i, i - iw) < 2000.0 {
                continue;
            }
            let mut far = 0.0;
            let mut pp = 0usize;
            let mut qq = 0usize;
            for ai in 0..ring.len() {
                for bi in (ai + 1)..ring.len() {
                    let a = (i as isize + ring[ai]) as usize;
                    let b = (i as isize + ring[bi]) as usize;
                    let d = gap(a, b);
                    if d > far {
                        far = d;
                        pp = a;
                        qq = b;
                    }
                }
            }
            let mut along = 0.0;
            for k in 0..3 {
                along += (px[i + k] as f64 - px[pp + k] as f64)
                    * (px[qq + k] as f64 - px[pp + k] as f64);
            }
            if far > 8000.0 && along > 0.1 * far && along < 0.9 * far {
                all.push((gap(i, pp) - (along * along) / far).max(0.0) / far);
            }
        }
    }
    if all.len() < 20 {
        return 0.0;
    }
    all.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    all[all.len() >> 1].sqrt()
}

struct Kernel {
    r: usize,
    k: usize,
    weights: Vec<f64>,
}

fn build_kernel(s: usize, sigma: f64) -> Kernel {
    let r = if sigma > 0.0 {
        (2.2 * sigma + 0.2).ceil() as usize
    } else {
        0
    };
    let k = 2 * r + 1;
    let mut weights = vec![0.0f64; s * k];
    for u in 0..s {
        let c = (u as f64 + 0.5) / s as f64 - 0.5;
        let mut sum = 0.0;
        for d in -(r as isize)..=(r as isize) {
            let v = if sigma > 0.0 {
                0.5 * (erf((d as f64 + 0.5 - c) / (sigma * std::f64::consts::SQRT_2))
                    - erf((d as f64 - 0.5 - c) / (sigma * std::f64::consts::SQRT_2)))
            } else {
                1.0
            };
            let idx = u * k + (d + r as isize) as usize;
            weights[idx] = v;
            sum += v;
        }
        for d in 0..k {
            weights[u * k + d] /= sum * s as f64;
        }
    }
    Kernel { r, k, weights }
}

#[derive(Clone)]
pub struct SolveOptions {
    pub s: usize,
    pub chroma: f64,
    pub sigma: f64,
    pub noise: f64,
    pub slack: f64,
    pub tint: f64,
    pub border: f64,
    pub sweeps: usize,
    pub seed: u32,
}

pub struct TileResult {
    pub lab: Vec<u16>,
    pub sure: Vec<u8>,
}

/// Solves a single tile with simulated annealing MCMC and fluctuation sampling.
pub fn solve_tile(
    px: &[u8],
    w: usize,
    h: usize,
    colors: &[Vec<u8>],
    o: &SolveOptions,
    start: Option<&[u16]>,
) -> TileResult {
    let s = o.s;
    let ww = w * s;
    let hh = h * s;
    let n = colors.len();
    let kern = build_kernel(s, o.sigma);
    let r = kern.r as isize;
    let kk = kern.k;

    let mut pal = vec![0.0f64; n * 4];
    for (i, c) in colors.iter().enumerate() {
        let m = measure(c[0] as f64, c[1] as f64, c[2] as f64, color_alpha(c) as f64, o.chroma);
        pal[i * 4..i * 4 + 4].copy_from_slice(&m);
    }

    let mut goal = vec![0.0f64; w * h * 4];
    for i in 0..(w * h) {
        let p = i * 4;
        let m = measure(
            px[p] as f64,
            px[p + 1] as f64,
            px[p + 2] as f64,
            px[p + 3] as f64,
            o.chroma,
        );
        goal[p..p + 4].copy_from_slice(&m);
    }

    let mut lab: Vec<u16> = if let Some(st) = start {
        st.to_vec()
    } else {
        let mut init = vec![0u16; ww * hh];
        for y in 0..hh {
            let fy = clamp_f64((y as f64 + 0.5) / s as f64 - 0.5, 0.0, (h - 1) as f64);
            let y0 = (fy as usize).min(h.saturating_sub(2));
            let ty = fy - y0 as f64;
            let y1 = (h - 1).min(y0 + 1);
            for x in 0..ww {
                let fx = clamp_f64((x as f64 + 0.5) / s as f64 - 0.5, 0.0, (w - 1) as f64);
                let x0 = (fx as usize).min(w.saturating_sub(2));
                let tx = fx - x0 as f64;
                let x1 = (w - 1).min(x0 + 1);
                let a = (y0 * w + x0) * 4;
                let b = (y0 * w + x1) * 4;
                let c = (y1 * w + x0) * 4;
                let d = (y1 * w + x1) * 4;
                let interp = |q: usize| {
                    (goal[a + q] * (1.0 - tx) + goal[b + q] * tx) * (1.0 - ty)
                        + (goal[c + q] * (1.0 - tx) + goal[d + q] * tx) * ty
                };
                let rr = interp(0);
                let gg = interp(1);
                let bb = interp(2);
                let al = interp(3);
                let mut best = 0u16;
                let mut bd = f64::INFINITY;
                for i in 0..n {
                    let e = (pal[i * 4] - rr).powi(2)
                        + (pal[i * 4 + 1] - gg).powi(2)
                        + (pal[i * 4 + 2] - bb).powi(2)
                        + (pal[i * 4 + 3] - al).powi(2);
                    if e < bd {
                        bd = e;
                        best = i as u16;
                    }
                }
                init[y * ww + x] = best;
            }
        }
        init
    };

    let mut wx = vec![0.0f64; w];
    let mut wy = vec![0.0f64; h];
    for x in 0..ww {
        for d in 0..kk {
            let q = (x / s) as isize + d as isize - r;
            if q >= 0 && q < w as isize {
                wx[q as usize] += kern.weights[(x % s) * kk + d];
            }
        }
    }
    for y in 0..hh {
        for d in 0..kk {
            let q = (y / s) as isize + d as isize - r;
            if q >= 0 && q < h as isize {
                wy[q as usize] += kern.weights[(y % s) * kk + d];
            }
        }
    }
    let mut kx = vec![0.0f64; ww * kk];
    let mut ky = vec![0.0f64; hh * kk];
    for x in 0..ww {
        for d in 0..kk {
            let q = (x / s) as isize + d as isize - r;
            if q >= 0 && q < w as isize {
                kx[x * kk + d] = kern.weights[(x % s) * kk + d] / wx[q as usize];
            }
        }
    }
    for y in 0..hh {
        for d in 0..kk {
            let q = (y / s) as isize + d as isize - r;
            if q >= 0 && q < h as isize {
                ky[y * kk + d] = kern.weights[(y % s) * kk + d] / wy[q as usize];
            }
        }
    }

    let mut err = vec![0.0f64; w * h * 4];
    let add = |err: &mut [f64], x: usize, y: usize, dr: f64, dg: f64, db: f64, da: f64| {
        let cx = (x / s) as isize - r;
        let cy = (y / s) as isize - r;
        for j in 0..kk {
            let vy = ky[y * kk + j];
            if vy == 0.0 {
                continue;
            }
            let py = (cy + j as isize) as usize;
            for i in 0..kk {
                let v = vy * kx[x * kk + i];
                if v != 0.0 {
                    let px_idx = (py * w + (cx + i as isize) as usize) * 4;
                    err[px_idx] += v * dr;
                    err[px_idx + 1] += v * dg;
                    err[px_idx + 2] += v * db;
                    err[px_idx + 3] += v * da;
                }
            }
        }
    };

    for y in 0..hh {
        for x in 0..ww {
            let c = lab[y * ww + x] as usize * 4;
            add(&mut err, x, y, pal[c], pal[c + 1], pal[c + 2], pal[c + 3]);
        }
    }
    for i in 0..err.len() {
        err[i] -= goal[i];
    }

    let slack = o.slack;
    let wide = o.tint;
    let mut axis = vec![0.0f64; w * h * 4];
    let mut strict = vec![1.0 / (2.0 * o.noise * o.noise); w * h];
    let mut ease = vec![0.0f64; w * h];
    if slack > 0.0 {
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let mut near9 = Vec::with_capacity(9);
                for v in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                    for u in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                        near9.push((v * w + u) * 4);
                    }
                }
                let mut far = 0.0;
                let mut pp = 0usize;
                let mut qq = 0usize;
                for ai in 0..near9.len() {
                    for bi in (ai + 1)..near9.len() {
                        let a = near9[ai];
                        let b = near9[bi];
                        let d = (goal[a] - goal[b]).powi(2)
                            + (goal[a + 1] - goal[b + 1]).powi(2)
                            + (goal[a + 2] - goal[b + 2]).powi(2)
                            + (goal[a + 3] - goal[b + 3]).powi(2);
                        if d > far {
                            far = d;
                            pp = a;
                            qq = b;
                        }
                    }
                }
                if far == 0.0 {
                    continue;
                }
                let root = far.sqrt();
                for q in 0..4 {
                    axis[i * 4 + q] = (goal[pp + q] - goal[qq + q]) / root;
                }
                strict[i] = 1.0 / (2.0 * (o.noise * o.noise + wide * wide * far));
                ease[i] = (strict[i] - 1.0 / (2.0 * (o.noise * o.noise + slack * slack * far))).max(0.0);
            }
        }
    }

    let data_cost = |err: &[f64], x: usize, y: usize, dr: f64, dg: f64, db: f64, da: f64| -> f64 {
        let cx = (x / s) as isize - r;
        let cy = (y / s) as isize - r;
        let mut lin = 0.0;
        let mut sq = 0.0;
        let mut back = 0.0;
        for j in 0..kk {
            let vy = ky[y * kk + j];
            if vy == 0.0 {
                continue;
            }
            let py = (cy + j as isize) as usize;
            for i in 0..kk {
                let v = vy * kx[x * kk + i];
                if v == 0.0 {
                    continue;
                }
                let pix = py * w + (cx + i as isize) as usize;
                let p = pix * 4;
                let f = ease[pix];
                let g = v * strict[pix];
                lin += g * (err[p] * dr + err[p + 1] * dg + err[p + 2] * db + err[p + 3] * da);
                sq += g * v;
                if f != 0.0 {
                    let c = v
                        * (dr * axis[p]
                            + dg * axis[p + 1]
                            + db * axis[p + 2]
                            + da * axis[p + 3]);
                    let proj = err[p] * axis[p]
                        + err[p + 1] * axis[p + 1]
                        + err[p + 2] * axis[p + 2]
                        + err[p + 3] * axis[p + 3];
                    back += f * c * (2.0 * proj + c);
                }
            }
        }
        2.0 * lin + sq * (dr * dr + dg * dg + db * db + da * da) - back
    };

    let b_cost = o.border / s as f64;
    let d_cost = b_cost * std::f64::consts::FRAC_1_SQRT_2;
    let around = |lab: &[u16], i: usize, x: usize, y: usize, l: u16| -> f64 {
        let mut e = 0.0;
        let left = x > 0;
        let right = x + 1 < ww;
        if left && lab[i - 1] != l {
            e += b_cost;
        }
        if right && lab[i + 1] != l {
            e += b_cost;
        }
        if y > 0 {
            if lab[i - ww] != l {
                e += b_cost;
            }
            if left && lab[i - ww - 1] != l {
                e += d_cost;
            }
            if right && lab[i - ww + 1] != l {
                e += d_cost;
            }
        }
        if y + 1 < hh {
            if lab[i + ww] != l {
                e += b_cost;
            }
            if left && lab[i + ww - 1] != l {
                e += d_cost;
            }
            if right && lab[i + ww + 1] != l {
                e += d_cost;
            }
        }
        e
    };

    let mut rnd = o.seed.max(1).wrapping_mul(2_654_435_761);
    if rnd == 0 {
        rnd = 1;
    }
    let mut next_rand = || -> f64 {
        rnd ^= rnd << 13;
        rnd ^= rnd >> 17;
        rnd ^= rnd << 5;
        rnd as f64 / 4_294_967_296.0
    };

    let wwi = ww as isize;
    let near: [isize; 8] = [-1, 1, -wwi, wwi, -wwi - 1, -wwi + 1, wwi - 1, wwi + 1];

    let sweep = |lab: &mut [u16], err: &mut [f64], temp: f64, next_rand: &mut dyn FnMut() -> f64| {
        let len = lab.len() as isize;
        for y in 0..hh {
            for x in 0..ww {
                let i = y * ww + x;
                let l = lab[i];
                let mut c: Option<u16> = None;
                let start_q = (next_rand() * 8.0) as usize;
                for q in 0..8 {
                    let e = (start_q + q) & 7;
                    let d = near[e];
                    if (x == 0 && (e == 0 || e == 4 || e == 6))
                        || (x + 1 == ww && (e == 1 || e == 5 || e == 7))
                    {
                        continue;
                    }
                    let ni = i as isize + d;
                    if ni < 0 || ni >= len {
                        continue;
                    }
                    let nl = lab[ni as usize];
                    if nl != l {
                        c = Some(nl);
                        break;
                    }
                }
                let Some(c) = c else { continue };
                let a = l as usize * 4;
                let b = c as usize * 4;
                let dr = pal[b] - pal[a];
                let dg = pal[b + 1] - pal[a + 1];
                let db = pal[b + 2] - pal[a + 2];
                let da = pal[b + 3] - pal[a + 3];
                let e = around(lab, i, x, y, c) - around(lab, i, x, y, l)
                    + data_cost(err, x, y, dr, dg, db, da);
                if e <= 0.0 || next_rand() < (-e / temp).exp() {
                    lab[i] = c;
                    add(err, x, y, dr, dg, db, da);
                }
            }
        }
    };

    let swap = |lab: &mut [u16], err: &mut [f64], temp: f64, next_rand: &mut dyn FnMut() -> f64| {
        for y in 0..hh {
            for x in 0..ww {
                let i = y * ww + x;
                let l = lab[i];
                let edge = (x > 0 && lab[i - 1] != l)
                    || (x + 1 < ww && lab[i + 1] != l)
                    || (y > 0 && lab[i - ww] != l)
                    || (y + 1 < hh && lab[i + ww] != l);
                if !edge {
                    continue;
                }
                let u = x - (x % s) + ((next_rand() * s as f64) as usize).min(s - 1);
                let v = y - (y % s) + ((next_rand() * s as f64) as usize).min(s - 1);
                let j = v * ww + u;
                let c = lab[j];
                if c == l {
                    continue;
                }
                let a = l as usize * 4;
                let b = c as usize * 4;
                let dr = pal[b] - pal[a];
                let dg = pal[b + 1] - pal[a + 1];
                let db = pal[b + 2] - pal[a + 2];
                let da = pal[b + 3] - pal[a + 3];
                let mut e = around(lab, i, x, y, c) - around(lab, i, x, y, l);
                lab[i] = c;
                e += around(lab, j, u, v, l) - around(lab, j, u, v, c);
                lab[i] = l;
                if r > 0 {
                    e += data_cost(err, x, y, dr, dg, db, da);
                    add(err, x, y, dr, dg, db, da);
                    e += data_cost(err, u, v, -dr, -dg, -db, -da);
                }
                if e <= 0.0 || next_rand() < (-e / temp).exp() {
                    lab[i] = c;
                    lab[j] = l;
                    if r > 0 {
                        add(err, u, v, -dr, -dg, -db, -da);
                    }
                } else if r > 0 {
                    add(err, x, y, -dr, -dg, -db, -da);
                }
            }
        }
    };

    let plant = |lab: &mut [u16], err: &mut [f64]| {
        let sizes: Vec<usize> = if s > 1 { vec![s, (s >> 1).max(1)] } else { vec![1] };
        for size in sizes {
            let mut y0 = 0usize;
            while y0 < hh {
                let mut x0 = 0usize;
                while x0 < ww {
                    let pix = (y0 / s) * w + (x0 / s);
                    let p = pix * 4;
                    let proj = err[p] * axis[p]
                        + err[p + 1] * axis[p + 1]
                        + err[p + 2] * axis[p + 2]
                        + err[p + 3] * axis[p + 3];
                    let score = (err[p].powi(2)
                        + err[p + 1].powi(2)
                        + err[p + 2].powi(2)
                        + err[p + 3].powi(2))
                        * strict[pix]
                        - ease[pix] * proj * proj;
                    if score < 3.1 {
                        x0 += size;
                        continue;
                    }
                    let x1 = ww.min(x0 + size);
                    let y1 = hh.min(y0 + size);
                    let mut old = Vec::with_capacity((x1 - x0) * (y1 - y0));
                    for y in y0..y1 {
                        for x in x0..x1 {
                            old.push(lab[y * ww + x]);
                        }
                    }

                    let apply_block = |lab: &mut [u16], err: &mut [f64], target: Option<u16>| -> f64 {
                        let mut e = 0.0;
                        let mut q = 0usize;
                        for y in y0..y1 {
                            for x in x0..x1 {
                                let i = y * ww + x;
                                let l = lab[i];
                                let c = target.unwrap_or(old[q]);
                                q += 1;
                                if l == c {
                                    continue;
                                }
                                let a = l as usize * 4;
                                let b = c as usize * 4;
                                let dr = pal[b] - pal[a];
                                let dg = pal[b + 1] - pal[a + 1];
                                let db = pal[b + 2] - pal[a + 2];
                                let da = pal[b + 3] - pal[a + 3];
                                e += around(lab, i, x, y, c) - around(lab, i, x, y, l)
                                    + data_cost(err, x, y, dr, dg, db, da);
                                lab[i] = c;
                                add(err, x, y, dr, dg, db, da);
                            }
                        }
                        e
                    };

                    let mut best: Option<u16> = None;
                    let mut be = -0.5;
                    for c in 0..n {
                        let e = apply_block(lab, err, Some(c as u16));
                        if e < be {
                            be = e;
                            best = Some(c as u16);
                        }
                        apply_block(lab, err, None);
                    }
                    if let Some(bc) = best {
                        apply_block(lab, err, Some(bc));
                    }
                    x0 += size;
                }
                y0 += size;
            }
        }
    };

    let n_sweeps = o.sweeps;
    let init_t = if start.is_some() { 1.0 } else { 3.0 };
    for t in 0..n_sweeps {
        let temp = init_t * (1.0 - t as f64 / n_sweeps as f64).powi(2) + 0.05;
        sweep(&mut lab, &mut err, temp, &mut next_rand);
        if s > 1 {
            swap(&mut lab, &mut err, temp, &mut next_rand);
            swap(&mut lab, &mut err, temp, &mut next_rand);
        }
        if t == (n_sweeps >> 2) || t == (n_sweeps >> 1) || t + 4 == n_sweeps {
            plant(&mut lab, &mut err);
        }
    }
    for _ in 0..3 {
        sweep(&mut lab, &mut err, 0.01, &mut next_rand);
        if s > 1 {
            swap(&mut lab, &mut err, 0.01, &mut next_rand);
        }
    }

    let final_lab = lab.clone();
    let mut same = vec![0u8; lab.len()];
    const SAMPLES: usize = 15;
    for _ in 0..SAMPLES {
        sweep(&mut lab, &mut err, 0.6, &mut next_rand);
        if s > 1 {
            swap(&mut lab, &mut err, 0.6, &mut next_rand);
        }
        for i in 0..lab.len() {
            if lab[i] == final_lab[i] {
                same[i] += 1;
            }
        }
    }
    for v in &mut same {
        *v = ((*v as f64 * 255.0) / SAMPLES as f64).round() as u8;
    }

    TileResult {
        lab: final_lab,
        sure: same,
    }
}

#[allow(clippy::too_many_arguments)]
fn solve_all(
    px: &[u8],
    w: usize,
    h: usize,
    colors: &[Vec<u8>],
    o: &SolveOptions,
    start: Option<&[u16]>,
    progress: Option<&ProgressCallback>,
    cancel: Option<&CancelFlag>,
    part_offset: f64,
    part_scale: f64,
) -> Option<(Vec<u16>, Vec<u8>)> {
    let s = o.s;
    let ww = w * s;
    let nx = ((w as f64 / 160.0).round() as usize).max(1);
    let ny = ((h as f64 / 160.0).round() as usize).max(1);
    let total = nx * ny;

    let mut tiles = Vec::with_capacity(total);
    for ty in 0..ny {
        for tx in 0..nx {
            let x0 = (w * tx) / nx;
            let x1 = (w * (tx + 1)) / nx;
            let y0 = (h * ty) / ny;
            let y1 = (h * (ty + 1)) / ny;
            let xx0 = x0.saturating_sub(HALO);
            let xx1 = (x1 + HALO).min(w);
            let yy0 = y0.saturating_sub(HALO);
            let yy1 = (y1 + HALO).min(h);
            tiles.push((tx, ty, x0, x1, y0, y1, xx0, xx1, yy0, yy1));
        }
    }

    let done = AtomicUsize::new(0);
    let run_tile = |(tx, ty, x0, x1, y0, y1, xx0, xx1, yy0, yy1)| {
        if is_cancelled(cancel) {
            return None;
        }
        let tw = xx1 - xx0;
        let th = yy1 - yy0;
        let mut part = vec![0u8; tw * th * 4];
        for y in 0..th {
            let src_start = ((yy0 + y) * w + xx0) * 4;
            let src_end = ((yy0 + y) * w + xx1) * 4;
            let dst_start = y * tw * 4;
            part[dst_start..dst_start + tw * 4].copy_from_slice(&px[src_start..src_end]);
        }
        let from = start.map(|st| {
            let mut f = vec![0u16; tw * th * s * s];
            for y in 0..(th * s) {
                let src_start = (yy0 * s + y) * ww + xx0 * s;
                let dst_start = y * tw * s;
                f[dst_start..dst_start + tw * s]
                    .copy_from_slice(&st[src_start..src_start + tw * s]);
            }
            f
        });
        let mut tile_o = o.clone();
        tile_o.seed = (ty * nx + tx + 1) as u32;
        let res = solve_tile(&part, tw, th, colors, &tile_o, from.as_deref());
        let cnt = done.fetch_add(1, Ordering::Relaxed) + 1;
        emit_progress(
            progress,
            "refine",
            Some(part_offset + (cnt as f64 / total as f64) * part_scale),
        );
        Some(((x0, x1, y0, y1, xx0, yy0), res))
    };

    #[cfg(not(target_arch = "wasm32"))]
    let results: Vec<Option<((usize, usize, usize, usize, usize, usize), TileResult)>> =
        tiles.into_par_iter().map(run_tile).collect();
    #[cfg(target_arch = "wasm32")]
    let results: Vec<Option<((usize, usize, usize, usize, usize, usize), TileResult)>> =
        tiles.into_iter().map(run_tile).collect();

    if is_cancelled(cancel) {
        return None;
    }

    let mut lab = vec![0u16; ww * h * s];
    let mut sure = vec![0u8; lab.len()];
    for item in results {
        let ((x0, x1, y0, y1, xx0, yy0), res) = item?;
        let tw = {
            let xx1 = (x1 + HALO).min(w);
            xx1 - xx0
        };
        let row_len = (x1 - x0) * s;
        for y in (y0 * s)..(y1 * s) {
            let a = (y - yy0 * s) * tw * s + (x0 - xx0) * s;
            let dst = y * ww + x0 * s;
            lab[dst..dst + row_len].copy_from_slice(&res.lab[a..a + row_len]);
            sure[dst..dst + row_len].copy_from_slice(&res.sure[a..a + row_len]);
        }
    }
    Some((lab, sure))
}

fn real_colors(
    colors: &[Vec<u8>],
    lab: &[u16],
    ww: usize,
    hh: usize,
    s: usize,
    sigma: f64,
    chroma: f64,
) -> Vec<bool> {
    let n = colors.len();
    let mut all = vec![0.0f64; n];
    let mut deep = vec![0.0f64; n];
    let mut touch: HashSet<usize> = HashSet::new();
    let r = ((s as f64 * (1.25 + sigma)).round() as usize).max(2);

    for y in 0..hh {
        for x in 0..ww {
            let i = y * ww + x;
            let l = lab[i] as usize;
            all[l] += 1.0;
            if x >= r
                && x + r < ww
                && y >= r
                && y + r < hh
                && lab[i - r] as usize == l
                && lab[i + r] as usize == l
                && lab[i - r * ww] as usize == l
                && lab[i + r * ww] as usize == l
            {
                deep[l] += 1.0;
            }
            if x + 1 < ww {
                let nl = lab[i + 1] as usize;
                if nl != l {
                    touch.insert(l.min(nl) * n + l.max(nl));
                }
            }
        }
    }

    let rim: Vec<bool> = (0..n).map(|i| deep[i] <= 0.2 * all[i]).collect();
    let mut wide = vec![0.0f64; n];
    if hh > 4 * r && ww > 4 * r {
        for y in (2 * r)..(hh - 2 * r) {
            for x in (2 * r)..(ww - 2 * r) {
                let i = y * ww + x;
                let l = lab[i] as usize;
                if rim[l]
                    && [r, 2 * r].iter().all(|&d| {
                        rim[lab[i - d] as usize]
                            && rim[lab[i + d] as usize]
                            && rim[lab[i - d * ww] as usize]
                            && rim[lab[i + d * ww] as usize]
                    })
                {
                    wide[l] += 1.0;
                }
            }
        }
    }

    let prem: Vec<[f64; 4]> = colors
        .iter()
        .map(|c| measure(c[0] as f64, c[1] as f64, c[2] as f64, color_alpha(c) as f64, chroma))
        .collect();

    let keep: Vec<bool> = (0..n)
        .map(|i| {
            if all[i] == 0.0 {
                return false;
            }
            if !rim[i] || wide[i] > 0.2 * all[i] {
                return true;
            }
            let cc = prem[i];
            for k in 0..n {
                if k != i && all[k] > all[i] * 8.0 && deep[k] / all[k] > 0.5 {
                    let e: f64 = (0..4).map(|q| (prem[k][q] - cc[q]).powi(2)).sum();
                    if e < 55.0 * 55.0 {
                        return false;
                    }
                }
            }
            let big: Vec<usize> = (0..n)
                .filter(|&k| k != i && all[k] > all[i] && touch.contains(&(i.min(k) * n + i.max(k))))
                .collect();
            for ai in 0..big.len() {
                for bi in (ai + 1)..big.len() {
                    let aa = prem[big[ai]];
                    let bb = prem[big[bi]];
                    let mut dot = 0.0;
                    let mut len = 0.0;
                    for q in 0..4 {
                        let diff = bb[q] - aa[q];
                        dot += (cc[q] - aa[q]) * diff;
                        len += diff * diff;
                    }
                    if len <= 0.0 {
                        continue;
                    }
                    let t = dot / len;
                    if !(t > 0.04 && t < 0.96) {
                        continue;
                    }
                    let d: f64 = (0..4)
                        .map(|q| (cc[q] - aa[q] - (bb[q] - aa[q]) * t).powi(2))
                        .sum();
                    if d < 45.0 * 45.0 {
                        return false;
                    }
                }
            }
            true
        })
        .collect();

    if keep.iter().any(|&v| v) {
        keep
    } else {
        vec![true; n]
    }
}

fn deepen(colors: &[Vec<u8>], lab: &[u16], px: &[u8], w: usize, h: usize, s: usize) -> Vec<Vec<u8>> {
    let ww = w * s;
    let n = colors.len();
    let mid = |x: usize, y: usize| lab[(y * s + (s >> 1)) * ww + x * s + (s >> 1)] as usize;
    let mut own: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut solid = vec![0.0f64; n];
    let mut beside = vec![0.0f64; n * n];
    if w >= 3 && h >= 3 {
        for y in 1..(h - 1) {
            for x in 1..(w - 1) {
                let l = mid(x, y);
                let around = [mid(x - 1, y), mid(x + 1, y), mid(x, y - 1), mid(x, y + 1)];
                own[l].push((y * w + x) * 4);
                if around.iter().all(|&k| k == l) {
                    solid[l] += 1.0;
                }
                for k in around {
                    if k != l {
                        beside[l * n + k] += 1.0;
                    }
                }
            }
        }
    }
    let thin: Vec<bool> = (0..n).map(|l| solid[l] < 0.5 * own[l].len() as f64).collect();
    colors
        .iter()
        .enumerate()
        .map(|(l, c)| {
            if color_alpha(c) == 0 || own[l].len() < 30 || !thin[l] {
                return c.clone();
            }
            let mut best_k = 0usize;
            let mut best_v = -1.0f64;
            for k in 0..n {
                let v = if thin[k] { 0.0 } else { beside[l * n + k] };
                if v > best_v {
                    best_v = v;
                    best_k = k;
                }
            }
            let g = &colors[best_k];
            if color_alpha(g) == 0 {
                return c.clone();
            }
            let mut list = own[l].clone();
            list.sort_by(|&a, &b| {
                let fa = (px[a] as f64 - g[0] as f64).powi(2)
                    + (px[a + 1] as f64 - g[1] as f64).powi(2)
                    + (px[a + 2] as f64 - g[2] as f64).powi(2);
                let fb = (px[b] as f64 - g[0] as f64).powi(2)
                    + (px[b + 1] as f64 - g[1] as f64).powi(2)
                    + (px[b + 2] as f64 - g[2] as f64).powi(2);
                fb.partial_cmp(&fa).unwrap_or(std::cmp::Ordering::Equal)
            });
            let take = (list.len() >> 4).max(1);
            let pure = &list[..take];
            let mut rgb = [0u8; 3];
            for k in 0..3 {
                let sum: f64 = pure.iter().map(|&p| px[p + k] as f64).sum();
                rgb[k] = (sum / pure.len() as f64).round() as u8;
            }
            vec![rgb[0], rgb[1], rgb[2], 255]
        })
        .collect()
}

fn shrink(px: &[u8], w: usize, h: usize, ww: usize, hh: usize) -> Vec<u8> {
    let mut out = vec![0u8; ww * hh * 4];
    for y in 0..hh {
        let y0 = (y * h) as f64 / hh as f64;
        let y1 = ((y + 1) * h) as f64 / hh as f64;
        for x in 0..ww {
            let x0 = (x * w) as f64 / ww as f64;
            let x1 = ((x + 1) * w) as f64 / ww as f64;
            let mut s = [0.0f64; 4];
            let mut area = 0.0;
            for v in (y0.floor() as usize)..h.min(y1.ceil() as usize) {
                let cy = (v as f64 + 1.0).min(y1) - (v as f64).max(y0);
                if cy <= 0.0 {
                    continue;
                }
                for u in (x0.floor() as usize)..w.min(x1.ceil() as usize) {
                    let cx = (u as f64 + 1.0).min(x1) - (u as f64).max(x0);
                    if cx <= 0.0 {
                        continue;
                    }
                    let c = cx * cy;
                    let p = (v * w + u) * 4;
                    let a = c * px[p + 3] as f64;
                    s[0] += a * px[p] as f64;
                    s[1] += a * px[p + 1] as f64;
                    s[2] += a * px[p + 2] as f64;
                    s[3] += a;
                    area += c;
                }
            }
            let q = (y * ww + x) * 4;
            if s[3] > 0.0 {
                out[q] = (s[0] / s[3]).round().clamp(0.0, 255.0) as u8;
                out[q + 1] = (s[1] / s[3]).round().clamp(0.0, 255.0) as u8;
                out[q + 2] = (s[2] / s[3]).round().clamp(0.0, 255.0) as u8;
            }
            out[q + 3] = if area > 0.0 {
                (s[3] / area).round().clamp(0.0, 255.0) as u8
            } else {
                0
            };
        }
    }
    out
}

fn repeated(px: &[u8], w: usize, h: usize) -> Option<(Vec<usize>, Vec<usize>)> {
    let pixel_u32 = |idx: usize| -> u32 {
        let p = idx * 4;
        u32::from_ne_bytes([px[p], px[p + 1], px[p + 2], px[p + 3]])
    };
    let find = |n: usize, m: usize, along: usize, side: usize| -> Option<Vec<usize>> {
        let mut change = Vec::new();
        for i in 1..n {
            for k in 0..m {
                if pixel_u32(k * side + i * along) != pixel_u32(k * side + (i - 1) * along) {
                    change.push(i);
                    break;
                }
            }
        }
        let min_k = (n >> 4).max(1);
        let max_k = (n as f64 * 0.95) as usize;
        for kk in min_k..max_k {
            if change.len() <= ((kk as f64 * 0.3) as usize).max(12) {
                break;
            }
            for c in [0.5f64, 0.0f64] {
                let mut used = 0isize;
                let ok = change.iter().all(|&i| {
                    let lo = (((i as f64 + c - 1.0) * kk as f64) / n as f64 - 1e-4).floor() as isize + 1;
                    used = (used + 1).max(lo);
                    (used as f64) <= ((i as f64 + c) * kk as f64) / n as f64 + 1e-4
                });
                if ok {
                    let map: Vec<usize> = (0..kk)
                        .map(|y| {
                            let v = (((y as f64 + 0.5) * n as f64) / kk as f64 - c).round() as isize;
                            v.clamp(0, n as isize - 1) as usize
                        })
                        .collect();
                    return Some(map);
                }
            }
        }
        None
    };

    let xx = find(w, h, 1, w)?;
    let yy = find(h, w, w, 1)?;
    if (xx.len() as f64 / w as f64 - yy.len() as f64 / h as f64).abs() < 0.02 {
        Some((xx, yy))
    } else {
        None
    }
}

fn on_white(px: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    if w < 3 || h < 3 {
        return None;
    }
    let mut n = 0usize;
    for y in 1..(h - 1) {
        for x in 1..(w - 1) {
            let i = (y * w + x) * 4 + 3;
            if px[i] < 8 || px[i] > 247 {
                continue;
            }
            let mut lo = 255u8;
            let mut hi = 0u8;
            for v in -1isize..=1 {
                for u in -1isize..=1 {
                    let idx = (i as isize + (v * w as isize + u) * 4) as usize;
                    lo = lo.min(px[idx]);
                    hi = hi.max(px[idx]);
                }
            }
            if hi - lo < 40 {
                n += 1;
            }
        }
    }
    if n > ((w * h) as f64 * 0.0005).max(20.0) as usize {
        Some(flatten(px, [255, 255, 255]))
    } else {
        None
    }
}

fn reopen(seg: &mut SegmentData, px: &[u8], w: usize, h: usize) {
    let white: Vec<bool> = seg
        .colors
        .iter()
        .map(|c| color_alpha(c) != 0 && c[0].min(c[1]).min(c[2]) > 247)
        .collect();
    let clear = seg.colors.len() as i32;
    seg.colors.push(vec![255, 255, 255, 0, 255]);
    let s = seg.s as f64;
    let ww = seg.w;
    for y in 0..seg.h {
        for x in 0..ww {
            let idx = y * ww + x;
            if !white[seg.lab[idx] as usize] {
                continue;
            }
            let u = clamp_f64((x as f64 + 0.5) / s - 0.5, 0.0, (w - 1) as f64);
            let v = clamp_f64((y as f64 + 0.5) / s - 0.5, 0.0, (h - 1) as f64);
            let i = u as usize;
            let j = v as usize;
            let a = |p: usize, q: usize| px[((h - 1).min(j + q) * w + (w - 1).min(i + p)) * 4 + 3] as f64;
            let val = (a(0, 0) * (1.0 - u + i as f64) + a(1, 0) * (u - i as f64)) * (1.0 - v + j as f64)
                + (a(0, 1) * (1.0 - u + i as f64) + a(1, 1) * (u - i as f64)) * (v - j as f64);
            if val < 128.0 {
                seg.lab[idx] = clear;
            }
        }
    }
}

/// High-accuracy parallel segmentation (equivalent to `preciseSegment` in `refine.js`).
pub fn precise_segment(
    src: &[u8],
    mut w: usize,
    mut h: usize,
    o: &TraceOptions,
    progress: Option<&ProgressCallback>,
    cancel: Option<&CancelFlag>,
) -> Option<SegmentData> {
    let mut px = if o.alpha == "flat" {
        flatten(src, o.background)
    } else {
        src.to_vec()
    };
    let mut full: Option<[usize; 2]> = None;

    if let Some((xx, yy)) = repeated(&px, w, h) {
        let mut small = vec![0u8; xx.len() * yy.len() * 4];
        for (j, &y) in yy.iter().enumerate() {
            for (i, &x) in xx.iter().enumerate() {
                let sidx = (y * w + x) * 4;
                let didx = (j * xx.len() + i) * 4;
                small[didx..didx + 4].copy_from_slice(&px[sidx..sidx + 4]);
            }
        }
        px = small;
        full = Some([w, h]);
        w = xx.len();
        h = yy.len();
    }

    if !o.aa && o.image_type != "photo" {
        let mut seg = segment(&px, w, h, o, progress, cancel)?;
        if full.is_some() {
            seg.px = Some(px);
            seg.full = full;
        }
        return Some(seg);
    }

    let photo = o.image_type == "photo";
    let blurred = if photo { 0.0 } else { estimate_blur(&px, w, h) };
    let f = (if blurred > 0.8 {
        (blurred / 0.42).min(4.0)
    } else {
        1.0
    })
    .max(((w * h) as f64 / 2_000_000.0).sqrt());
    if f > 1.0 {
        let lw = ((w as f64 / f).round() as usize).max(1);
        let lh = ((h as f64 / f).round() as usize).max(1);
        px = shrink(&px, w, h, lw, lh);
        if full.is_none() {
            full = Some([w, h]);
        }
        w = lw;
        h = lh;
    }

    let glass = px.clone();
    let solid = on_white(&px, w, h);
    let has_solid = solid.is_some();
    if let Some(s_px) = solid {
        px = s_px;
    }

    let mut init_o = o.clone();
    init_o.remove_bg = "none".to_string();
    init_o.cluster = true;
    init_o.min_pixels = 0;
    init_o.sensitivity = (o.sensitivity + 1).min(2);
    init_o.complexity = (o.complexity + 20.0).min(100.0);
    let g = segment(&px, w, h, &init_o, progress, cancel)?;
    let fixed = o.color_mode == "fixed";
    let used: HashSet<i32> = g.lab.iter().copied().collect();
    let colors: Vec<Vec<u8>> = g
        .colors
        .into_iter()
        .enumerate()
        .filter(|(i, _)| fixed || used.contains(&(*i as i32)))
        .map(|(_, c)| c)
        .collect();

    let chroma = chroma_for(&o.quality);
    let size = w * h;
    let sigma = if photo { 0.0 } else { estimate_blur(&px, w, h) };
    let mut s = if size <= 1_000_000 { 4 } else { 3 };
    if sigma > 0.9 {
        s = s.min(2);
    }
    if photo {
        s = s.min(3);
    }
    let stain = if photo { 0.0 } else { tint(&px, w, h).min(0.1) };
    let clean = o.quality == "high" || (o.quality == "medium" && !photo && stain < 0.008);

    let prem: Vec<[f64; 4]> = colors
        .iter()
        .map(|c| measure(c[0] as f64, c[1] as f64, c[2] as f64, color_alpha(c) as f64, chroma))
        .collect();
    let step = (size / 40_000).max(1);
    let mut miss = Vec::new();
    let mut i = 0usize;
    while i < size {
        let p = i * 4;
        let q = measure(
            px[p] as f64,
            px[p + 1] as f64,
            px[p + 2] as f64,
            px[p + 3] as f64,
            chroma,
        );
        let mut m = f64::INFINITY;
        for c in &prem {
            let d = (c[0] - q[0]).powi(2)
                + (c[1] - q[1]).powi(2)
                + (c[2] - q[2]).powi(2)
                + (c[3] - q[3]).powi(2);
            if d < m {
                m = d;
            }
        }
        miss.push(m);
        i += step;
    }
    miss.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let min_noise = if clean {
        if s == 4 { 4.0 } else { 9.0 }
    } else if o.quality == "medium" {
        11.0
    } else {
        16.0
    };
    let noise_sample = miss.get(miss.len() * 6 / 10).copied().unwrap_or(0.0);
    let noise = clamp_f64((noise_sample / 3.0).sqrt() * 1.6, min_noise, 18.0);
    let off = if photo {
        0.0
    } else {
        misfit(&px, w, h, sigma).unwrap_or(if o.quality == "high" { 0.0 } else { 0.08 })
    };
    let slack = if off < 0.01 { 0.0 } else { (off * 3.0).min(0.1) };
    let solve_o = SolveOptions {
        s,
        chroma,
        sigma,
        noise,
        slack,
        tint: if slack > 0.0 { stain } else { 0.0 },
        border: if photo {
            2.5
        } else if slack > 0.0 {
            3.0
        } else {
            4.0
        },
        sweeps: 10,
        seed: 1,
    };

    let (lab1, _sure1) = solve_all(&px, w, h, &colors, &solve_o, None, progress, cancel, 0.0, 0.4)?;
    let mut use_colors = colors.clone();
    let mut start: Option<Vec<u16>> = Some(lab1);
    if !fixed {
        let keep = real_colors(&colors, start.as_deref().unwrap(), w * s, h * s, s, sigma, chroma);
        let base_colors = if photo || o.quality != "high" {
            colors.clone()
        } else {
            deepen(&colors, start.as_deref().unwrap(), &px, w, h, s)
        };
        use_colors = base_colors
            .into_iter()
            .enumerate()
            .filter(|(idx, _)| keep[*idx])
            .map(|(_, c)| c)
            .collect();
        if use_colors.len() < colors.len() {
            start = None;
        }
    }

    let mut solve_o2 = solve_o;
    solve_o2.sweeps = 45;
    let (lab2, sure2) = solve_all(
        &px,
        w,
        h,
        &use_colors,
        &solve_o2,
        start.as_deref(),
        progress,
        cancel,
        0.4,
        0.6,
    )?;

    let mut fine = SegmentData {
        w: w * s,
        h: h * s,
        s,
        lab: lab2.into_iter().map(|v| v as i32).collect(),
        colors: use_colors,
        sure: Some(sure2),
        px: None,
        full: None,
        sigma,
        slack,
        noise,
    };

    if has_solid {
        reopen(&mut fine, &glass, w, h);
    }
    let mut seg = tidy(fine, &px, o);
    if full.is_some() || has_solid {
        seg.px = Some(px);
        seg.full = full;
    }
    Some(seg)
}
