//! Connected region analysis, blended-edge labeling, tidy pass, and background removal.

use super::{
    clamp_f64, color_alpha, emit_progress, is_cancelled, lab_dist, lerp, oklab,
    palette::{color_bins, flex_colors, palette_ladder, prepare, to_rgb, SENS},
    CancelFlag, ProgressCallback, SegmentData, TraceOptions,
};
use std::collections::{HashMap, HashSet};

pub struct Components {
    pub comp: Vec<i32>,
    pub first: Vec<usize>,
    pub area: Vec<usize>,
    pub joins: Vec<u8>,
}

/// Decides which diagonal stays connected where diagonal pixels share a color.
/// 0 = none, 1 = NW-SE, 2 = NE-SW.
pub fn diagonal_joins(lab: &[i32], w: usize, h: usize) -> Vec<u8> {
    let mut joins = vec![0u8; w * h];
    for y in 1..h {
        for x in 1..w {
            let d = lab[y * w + x];
            let c = lab[y * w + x - 1];
            let b = lab[(y - 1) * w + x];
            let a = lab[(y - 1) * w + x - 1];
            if a == b || a == c || b == d || c == d {
                continue;
            }
            if a == d && b == c {
                let mut na = 0i32;
                let mut nb = 0i32;
                let y0 = y.saturating_sub(3);
                let y1 = (y + 3).min(h);
                let x0 = x.saturating_sub(3);
                let x1 = (x + 3).min(w);
                for v in y0..y1 {
                    for u in x0..x1 {
                        let l = lab[v * w + u];
                        if l == a {
                            na += 1;
                        } else if l == b {
                            nb += 1;
                        }
                    }
                }
                joins[y * w + x] = if na <= nb { 1 } else { 2 };
            } else if a == d {
                joins[y * w + x] = 1;
            } else if b == c {
                joins[y * w + x] = 2;
            }
        }
    }
    joins
}

pub fn components(lab: &[i32], w: usize, h: usize) -> Components {
    let joins = diagonal_joins(lab, w, h);
    let n = w * h;
    let mut parent: Vec<usize> = (0..n).collect();

    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let join = |parent: &mut [usize], a: usize, b: usize| {
        let ra = find(parent, a);
        let rb = find(parent, b);
        if ra < rb {
            parent[rb] = ra;
        } else {
            parent[ra] = rb;
        }
    };

    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if x > 0 && lab[i] == lab[i - 1] {
                join(&mut parent, i, i - 1);
            }
            if y > 0 && lab[i] == lab[i - w] {
                join(&mut parent, i, i - w);
            }
            if joins[i] == 1 {
                join(&mut parent, i, i - w - 1);
            } else if joins[i] == 2 {
                join(&mut parent, i - 1, i - w);
            }
        }
    }

    let mut comp = vec![0i32; n];
    let mut first = Vec::new();
    let mut area = Vec::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        if r == i {
            let id = first.len() as i32;
            comp[i] = id;
            first.push(i);
            area.push(1usize);
        } else {
            let cid = comp[r];
            comp[i] = cid;
            area[cid as usize] += 1;
        }
    }

    Components {
        comp,
        first,
        area,
        joins,
    }
}

pub fn dissolve(
    lab: &mut [i32],
    w: usize,
    h: usize,
    pixels: &[usize],
    colors: &[Vec<u8>],
    px: &[u8],
    s: usize,
) -> bool {
    if pixels.is_empty() {
        return false;
    }
    let mut todo: Vec<usize> = pixels.to_vec();
    let self_label = lab[pixels[0]];
    let mut inside: HashSet<usize> = pixels.iter().copied().collect();
    let iw = w / s;

    while !todo.is_empty() {
        let mut next = Vec::new();
        let mut updates: Vec<(usize, i32)> = Vec::new();
        for &i in &todo {
            let x = i % w;
            let y = i / w;
            let p = ((y / s) * iw + (x / s)) * 4;
            let pa = px[p + 3] as f64 / 255.0;
            let pr = px[p] as f64 * pa;
            let pg = px[p + 1] as f64 * pa;
            let pb = px[p + 2] as f64 * pa;
            let pa255 = px[p + 3] as f64;

            let mut best: i32 = -1;
            let mut bd = f64::INFINITY;
            let nbrs = [
                if x > 0 { Some(i - 1) } else { None },
                if x + 1 < w { Some(i + 1) } else { None },
                if y > 0 { Some(i - w) } else { None },
                if y + 1 < h { Some(i + w) } else { None },
            ];
            for j in nbrs.into_iter().flatten() {
                if inside.contains(&j) || lab[j] == self_label {
                    continue;
                }
                let c = &colors[lab[j] as usize];
                let ca_raw = color_alpha(c) as f64;
                let ca = ca_raw / 255.0;
                let d = (pr - c[0] as f64 * ca).powi(2)
                    + (pg - c[1] as f64 * ca).powi(2)
                    + (pb - c[2] as f64 * ca).powi(2)
                    + (pa255 - ca_raw).powi(2);
                if d < bd {
                    bd = d;
                    best = lab[j];
                }
            }
            if best < 0 {
                next.push(i);
            } else {
                updates.push((i, best));
            }
        }
        if updates.is_empty() {
            return false;
        }
        for (idx, val) in updates {
            lab[idx] = val;
            inside.remove(&idx);
        }
        todo = next;
    }
    true
}

pub fn region_at(lab: &[i32], w: usize, h: usize, start: usize) -> Vec<usize> {
    let target = lab[start];
    let n = w * h;
    let mut seen = vec![0u8; n];
    let mut stack = vec![start];
    let mut out = Vec::new();
    seen[start] = 1;
    while let Some(i) = stack.pop() {
        let x = i % w;
        out.push(i);
        let nbrs = [
            if x > 0 { Some(i - 1) } else { None },
            if x + 1 < w { Some(i + 1) } else { None },
            if i >= w { Some(i - w) } else { None },
            if i + w < n { Some(i + w) } else { None },
        ];
        for j in nbrs.into_iter().flatten() {
            if seen[j] == 0 && lab[j] == target {
                seen[j] = 1;
                stack.push(j);
            }
        }
    }
    out
}

pub fn fill_region(seg: &mut SegmentData, start: usize, color: i32) {
    let pixels = region_at(&seg.lab, seg.w, seg.h, start);
    for p in pixels {
        seg.lab[p] = color;
    }
}

fn is_blend(colors: &[Vec<u8>], c: usize, around: &[usize]) -> bool {
    let v = |k: usize| -> [f64; 4] {
        let ck = &colors[k];
        if color_alpha(ck) != 0 {
            [ck[0] as f64, ck[1] as f64, ck[2] as f64, color_alpha(ck) as f64]
        } else {
            [0.0, 0.0, 0.0, 0.0]
        }
    };
    let cc = v(c);
    for i in 0..around.len() {
        for j in (i + 1)..around.len() {
            let aa = v(around[i]);
            let bb = v(around[j]);
            let mut dot = 0.0;
            let mut len = 0.0;
            for k in 0..4 {
                let e = bb[k] - aa[k];
                dot += (cc[k] - aa[k]) * e;
                len += e * e;
            }
            if len <= 0.0 {
                continue;
            }
            let t = dot / len;
            if !(t > 0.05 && t < 0.95) {
                continue;
            }
            let mut d = 0.0;
            for k in 0..4 {
                d += (cc[k] - lerp(aa[k], bb[k], t)).powi(2);
            }
            if d < 900.0 {
                return true;
            }
        }
    }
    false
}

fn owner(
    seg: &SegmentData,
    cells: &[usize],
    bigger: &[usize],
    around: &[usize],
) -> Option<i32> {
    let me = seg.lab[cells[0]] as usize;
    let lab_of = |c: usize| oklab(seg.colors[c][0] as f64, seg.colors[c][1] as f64, seg.colors[c][2] as f64);
    let me_lab = lab_of(me);
    let me_a = color_alpha(&seg.colors[me]);
    if let Some(&twin) = bigger
        .iter()
        .find(|&&c| color_alpha(&seg.colors[c]) == me_a && lab_dist(lab_of(c), me_lab) < 0.08)
    {
        return Some(twin as i32);
    }

    let mut pair: Option<(usize, usize)> = None;
    'outer: for i in 0..around.len() {
        for j in (i + 1)..around.len() {
            if is_blend(&seg.colors, me, &[around[i], around[j]]) {
                pair = Some((around[i], around[j]));
                break 'outer;
            }
        }
    }
    let (pa, pb) = pair?;

    let (mut x0, mut x1, mut y0, mut y1) = (seg.w, 0usize, seg.h, 0usize);
    for &i in cells {
        let x = i % seg.w;
        let y = i / seg.w;
        x0 = x0.min(x);
        x1 = x1.max(x);
        y0 = y0.min(y);
        y1 = y1.max(y);
    }
    let pad = 4 * seg.s;
    let ys = y0.saturating_sub(pad);
    let ye = (y1 + pad).min(seg.h - 1);
    let xs = x0.saturating_sub(pad);
    let xe = (x1 + pad).min(seg.w - 1);
    let mut n = 0i32;
    for y in ys..=ye {
        for x in xs..=xe {
            let l = seg.lab[y * seg.w + x] as usize;
            if l == pa {
                n += 1;
            } else if l == pb {
                n -= 1;
            }
        }
    }
    Some(if n < 0 { pa as i32 } else { pb as i32 })
}

struct NearestCache {
    labs: Vec<[f64; 3]>,
    cache: Vec<i16>,
    clear: i32,
}

impl NearestCache {
    fn new(colors: &[Vec<u8>], clear: i32) -> Self {
        let labs = colors
            .iter()
            .map(|c| oklab(c[0] as f64, c[1] as f64, c[2] as f64))
            .collect();
        Self {
            labs,
            cache: vec![-1i16; 262_144],
            clear,
        }
    }

    fn reset(&mut self, colors: &[Vec<u8>]) {
        self.labs = colors
            .iter()
            .map(|c| oklab(c[0] as f64, c[1] as f64, c[2] as f64))
            .collect();
        self.cache.fill(-1);
    }

    fn nearest(&mut self, px: &[u8], i: usize) -> i32 {
        let off = i * 4;
        if px[off + 3] < 128 {
            return self.clear;
        }
        let r = px[off];
        let g = px[off + 1];
        let b = px[off + 2];
        let k = (((r as usize) >> 2) << 12) | (((g as usize) >> 2) << 6) | ((b as usize) >> 2);
        let cached = self.cache[k];
        if cached >= 0 {
            return cached as i32;
        }
        let l = oklab(r as f64, g as f64, b as f64);
        let mut best = 0i32;
        let mut bd = f64::INFINITY;
        for (c, &cl) in self.labs.iter().enumerate() {
            if c as i32 == self.clear {
                continue;
            }
            let d = lab_dist(l, cl);
            if d < bd {
                bd = d;
                best = c as i32;
            }
        }
        self.cache[k] = best as i16;
        best
    }
}

#[allow(clippy::too_many_arguments)]
fn label_blended(
    px: &[u8],
    w: usize,
    h: usize,
    lab: &mut [i32],
    core: &mut [u8],
    colors: &mut Vec<Vec<u8>>,
    nc: &mut NearestCache,
    allow_new_colors: bool,
    quality: &str,
) {
    let n = w * h;
    let seed_dist = match quality {
        "high" => 30.0,
        "medium" => 60.0,
        _ => 80.0,
    };
    let same_thr = match quality {
        "high" => 60.0,
        "medium" => 400.0,
        _ => 1200.0,
    };

    let p_val = |i: usize, k: usize| -> f64 {
        let off = i * 4;
        if k == 3 {
            px[off + 3] as f64
        } else {
            px[off + k] as f64 * px[off + 3] as f64 / 255.0
        }
    };
    let c_val = |c: &[u8], k: usize| -> f64 {
        if color_alpha(c) != 0 {
            c.get(k).copied().unwrap_or(255) as f64
        } else {
            0.0
        }
    };
    let cands = |lab_slice: &[i32], core_slice: &[u8], i: usize, r2: i32| -> Vec<i32> {
        let x = (i % w) as isize;
        let y = (i / w) as isize;
        let mut out = Vec::new();
        let vy0 = (y - 2).max(0);
        let vy1 = (y + 2).min(h as isize - 1);
        let vx0 = (x - 2).max(0);
        let vx1 = (x + 2).min(w as isize - 1);
        for v in vy0..=vy1 {
            for u in vx0..=vx1 {
                let dx = u - x;
                let dy = v - y;
                if (dx * dx + dy * dy) as i32 > r2 {
                    continue;
                }
                let j = v as usize * w + u as usize;
                if core_slice[j] != 0 && !out.contains(&lab_slice[j]) {
                    out.push(lab_slice[j]);
                }
            }
        }
        out
    };
    let dist2 = |i: usize, c: &[u8]| -> f64 {
        let mut s = 0.0;
        for k in 0..4 {
            let d = p_val(i, k) - c_val(c, k);
            s += d * d;
        }
        s
    };
    let explain = |i: usize, cs: &[i32], cols: &[Vec<u8>]| -> (i32, f64) {
        let mut best = -1i32;
        let mut bd = f64::INFINITY;
        for &a in cs {
            let d = dist2(i, &cols[a as usize]);
            if d < bd {
                bd = d;
                best = a;
            }
        }
        for p in 0..cs.len() {
            for q in (p + 1)..cs.len() {
                let aa = &cols[cs[p] as usize];
                let bb = &cols[cs[q] as usize];
                let mut dot = 0.0;
                let mut len = 0.0;
                for k in 0..4 {
                    let e = c_val(bb, k) - c_val(aa, k);
                    dot += (p_val(i, k) - c_val(aa, k)) * e;
                    len += e * e;
                }
                let t = if len > 0.0 {
                    clamp_f64(dot / len, 0.0, 1.0)
                } else {
                    0.0
                };
                let mut d = 0.0;
                for k in 0..4 {
                    let diff = p_val(i, k) - lerp(c_val(aa, k), c_val(bb, k), t);
                    d += diff * diff;
                }
                if d < bd - 1.0 {
                    bd = d;
                    best = if t < 0.5 { cs[p] } else { cs[q] };
                }
            }
        }
        (best, bd)
    };

    for i in 0..n {
        if core[i] != 0 {
            lab[i] = nc.nearest(px, i);
        }
    }

    let mut pure = Vec::new();
    for i in 0..n {
        if core[i] == 0 {
            let cs = cands(lab, core, i, 2);
            if let Some(&c) = cs.iter().find(|&&k| dist2(i, &colors[k as usize]) < same_thr) {
                pure.push((i, c));
            }
        }
    }
    for (i, c) in pure {
        core[i] = 1;
        lab[i] = c;
    }

    let mut resid = vec![0.0f64; n];
    for i in 0..n {
        if core[i] == 0 {
            let cs = cands(lab, core, i, 8);
            resid[i] = if cs.is_empty() {
                255.0
            } else {
                explain(i, &cs, colors).1.sqrt()
            };
        }
    }
    let ridge = |i: usize| -> bool {
        let x = i % w;
        let v = resid[i];
        let horiz = !(x > 0 && resid[i - 1] > v) && !(x + 1 < w && resid[i + 1] > v);
        let vert = !(i >= w && resid[i - w] > v) && !(i + w < n && resid[i + w] > v);
        horiz || vert
    };

    let mut seeds = Vec::new();
    let mut is_seed = vec![0u8; n];
    for i in 0..n {
        if resid[i] >= seed_dist && ridge(i) {
            is_seed[i] = 1;
            seeds.push(i);
        }
    }
    let mut k = 0;
    while k < seeds.len() {
        let idx = seeds[k];
        k += 1;
        let x = idx % w;
        let y = idx / w;
        for v in y.saturating_sub(1)..=(y + 1).min(h - 1) {
            for u in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                let j = v * w + u;
                if is_seed[j] == 0 && resid[j] >= seed_dist * 0.6 && ridge(j) {
                    is_seed[j] = 1;
                    seeds.push(j);
                }
            }
        }
    }

    if !seeds.is_empty() {
        let identify = |i: usize, cols: &[Vec<u8>], cache: &mut NearestCache| -> (i32, f64) {
            let cs = cands(lab, core, i, 8);
            let mut best = cache.nearest(px, i);
            let mut score = dist2(i, &cols[best as usize]).sqrt();
            if cs.contains(&best) {
                score = f64::INFINITY;
            }
            for c in 0..cols.len() {
                let ci = c as i32;
                if cs.contains(&ci) {
                    continue;
                }
                for &a in &cs {
                    let aa = &cols[a as usize];
                    let bb = &cols[c];
                    let mut dot = 0.0;
                    let mut len = 0.0;
                    for ch in 0..4 {
                        let e = c_val(bb, ch) - c_val(aa, ch);
                        dot += (p_val(i, ch) - c_val(aa, ch)) * e;
                        len += e * e;
                    }
                    let t = if len > 0.0 {
                        clamp_f64(dot / len, 0.0, 1.0)
                    } else {
                        0.0
                    };
                    let mut d = 0.0;
                    for ch in 0..4 {
                        let diff = p_val(i, ch) - lerp(c_val(aa, ch), c_val(bb, ch), t);
                        d += diff * diff;
                    }
                    let v = d.sqrt() + 25.0 * (1.0 - t);
                    if t > 0.15 && v < score {
                        score = v;
                        best = ci;
                    }
                }
            }
            (best, score)
        };

        if allow_new_colors {
            let mut sp = Vec::new();
            for &s in &seeds {
                if identify(s, colors, nc).1 > seed_dist {
                    let off = s * 4;
                    sp.extend_from_slice(&px[off..off + 4]);
                }
            }
            if !sp.is_empty() {
                let bins = color_bins(&sp, None, false);
                let extra: Vec<[u8; 3]> = flex_colors(&bins, 0.13, 16)
                    .into_iter()
                    .filter(|c| c.n >= 3.0)
                    .map(|c| to_rgb(&c))
                    .collect();
                for c in extra {
                    let l = oklab(c[0] as f64, c[1] as f64, c[2] as f64);
                    let distinct = colors.iter().all(|k| {
                        color_alpha(k) == 0
                            || lab_dist(oklab(k[0] as f64, k[1] as f64, k[2] as f64), l) > 0.13
                    });
                    if distinct {
                        colors.push(vec![c[0], c[1], c[2], 255]);
                    }
                }
                nc.reset(colors);
            }
        }

        let found: Vec<i32> = seeds.iter().map(|&s| identify(s, colors, nc).0).collect();
        for (s, f) in seeds.into_iter().zip(found) {
            lab[s] = f;
            core[s] = 1;
        }
    }

    for i in 0..n {
        if core[i] != 0 {
            continue;
        }
        lab[i] = -1;
        for r2 in [1i32, 2, 8] {
            let cs = cands(lab, core, i, r2);
            if cs.is_empty() {
                continue;
            }
            let (best, d) = explain(i, &cs, colors);
            lab[i] = best;
            if d < (seed_dist * 0.4).powi(2) {
                break;
            }
        }
        if lab[i] < 0 {
            lab[i] = nc.nearest(px, i);
        }
    }
}

pub fn remove_background(seg: &mut SegmentData, mode: &str) {
    let w = seg.w;
    let h = seg.h;
    let mut border = Vec::with_capacity((w + h) * 2);
    for x in 0..w {
        border.push(x);
        border.push((h - 1) * w + x);
    }
    for y in 0..h {
        border.push(y * w);
        border.push(y * w + w - 1);
    }

    let mut count: HashMap<Vec<u8>, usize> = HashMap::new();
    for &i in &border {
        let c = &seg.colors[seg.lab[i] as usize];
        if color_alpha(c) != 0 {
            *count.entry(c.clone()).or_insert(0) += 1;
        }
    }
    let Some((bg_color, _)) = count.into_iter().max_by_key(|(_, n)| *n) else {
        return;
    };
    let clear = seg.colors.len() as i32;
    seg.colors
        .push(vec![bg_color[0], bg_color[1], bg_color[2], 0, 255]);

    if mode == "all" {
        for l in &mut seg.lab {
            if seg.colors[*l as usize] == bg_color {
                *l = clear;
            }
        }
    } else {
        for i in border {
            if seg.colors[seg.lab[i] as usize] == bg_color {
                fill_region(seg, i, clear);
            }
        }
    }
}

pub fn segment(
    src: &[u8],
    w: usize,
    h: usize,
    o: &TraceOptions,
    progress: Option<&ProgressCallback>,
    cancel: Option<&CancelFlag>,
) -> Option<SegmentData> {
    emit_progress(progress, "palette", None);
    let prep = prepare(src, w, h, o);
    let n = w * h;
    let n_flat: usize = prep.flat.iter().map(|&v| v as usize).sum();
    let photo = o.image_type == "photo";
    let mask = if !photo && n_flat as f64 > n as f64 * 0.02 {
        Some(prep.flat.as_slice())
    } else {
        None
    };
    let bins = color_bins(&prep.px, mask, photo);

    let mut pal: Vec<[u8; 3]> = if o.color_mode == "fixed" {
        if let Some(ref custom) = o.palette {
            if !custom.is_empty() {
                custom.clone()
            } else {
                vec![[0, 0, 0]]
            }
        } else {
            let ladder = palette_ladder(&bins);
            let mut k = o.n_colors.clamp(1, 24);
            while k > 1 && ladder[k].is_none() {
                k -= 1;
            }
            ladder[k].clone().unwrap_or_else(|| vec![[0, 0, 0]])
        }
    } else if photo {
        flex_colors(&bins, lerp(0.09, 0.03, o.complexity / 100.0), 96)
            .iter()
            .map(to_rgb)
            .collect()
    } else {
        let sens = SENS[o.sensitivity.min(2)];
        flex_colors(&bins, sens, 96).iter().map(to_rgb).collect()
    };

    if pal.is_empty() {
        pal.push([0, 0, 0]);
    }
    let mut colors: Vec<Vec<u8>> = pal.iter().map(|c| vec![c[0], c[1], c[2], 255]).collect();
    let mut clear: i32 = -1;
    for i in (3..prep.px.len()).step_by(4) {
        if prep.px[i] < 128 {
            clear = colors.len() as i32;
            colors.push(vec![0, 0, 0, 0]);
            break;
        }
    }

    if is_cancelled(cancel) {
        return None;
    }

    emit_progress(progress, "segments", None);
    let mut nc = NearestCache::new(&colors, clear);
    let mut lab = vec![0i32; n];
    let mut core = if o.aa {
        prep.flat.clone()
    } else {
        vec![1u8; n]
    };
    if !o.aa {
        for (i, slot) in lab.iter_mut().enumerate() {
            *slot = nc.nearest(&prep.px, i);
        }
    } else {
        label_blended(
            &prep.px,
            w,
            h,
            &mut lab,
            &mut core,
            &mut colors,
            &mut nc,
            o.color_mode == "flex",
            &o.quality,
        );
    }

    let min_area = (if photo { 400.0 } else { 60.0 }) * (1.0 - o.complexity / 100.0).powi(2);
    let min_area = min_area.max(1.0);

    for _pass in 0..4 {
        if is_cancelled(cancel) {
            return None;
        }
        let comps = components(&lab, w, h);
        let nc_len = comps.area.len();
        let mut contrast = vec![9.0f64; nc_len];
        let mut has_core = vec![0u8; nc_len];
        let mut around: HashMap<usize, HashSet<usize>> = HashMap::new();

        for i in 0..n {
            let ca = comps.comp[i] as usize;
            if core[i] != 0 {
                has_core[ca] = 1;
            }
            if (i + 1) % w != 0 {
                let b = i + 1;
                let cb = comps.comp[b] as usize;
                if ca != cb {
                    let la = lab[i];
                    let lb = lab[b];
                    if o.aa {
                        if comps.area[ca] <= 6 {
                            around.entry(ca).or_default().insert(lb as usize);
                        }
                        if comps.area[cb] <= 6 {
                            around.entry(cb).or_default().insert(la as usize);
                        }
                    }
                    let d = if (la == clear) != (lb == clear) {
                        0.5
                    } else {
                        lab_dist(nc.labs[la as usize], nc.labs[lb as usize])
                    };
                    if d < contrast[ca] {
                        contrast[ca] = d;
                    }
                    if d < contrast[cb] {
                        contrast[cb] = d;
                    }
                }
            }
            if i + w < n {
                let b = i + w;
                let cb = comps.comp[b] as usize;
                if ca != cb {
                    let la = lab[i];
                    let lb = lab[b];
                    if o.aa {
                        if comps.area[ca] <= 6 {
                            around.entry(ca).or_default().insert(lb as usize);
                        }
                        if comps.area[cb] <= 6 {
                            around.entry(cb).or_default().insert(la as usize);
                        }
                    }
                    let d = if (la == clear) != (lb == clear) {
                        0.5
                    } else {
                        lab_dist(nc.labs[la as usize], nc.labs[lb as usize])
                    };
                    if d < contrast[ca] {
                        contrast[ca] = d;
                    }
                    if d < contrast[cb] {
                        contrast[cb] = d;
                    }
                }
            }
        }

        let mut drop: HashMap<usize, Vec<usize>> = HashMap::new();
        for c in 0..nc_len {
            let weight = comps.area[c] as f64 * clamp_f64(contrast[c] / 0.25, 0.25, 2.0);
            let blend_drop = around
                .get(&c)
                .map(|set| {
                    let arr: Vec<usize> = set.iter().copied().collect();
                    is_blend(&colors, lab[comps.first[c]] as usize, &arr)
                })
                .unwrap_or(false);
            if comps.area[c] < o.min_pixels
                || weight < min_area
                || (o.aa && has_core[c] == 0)
                || blend_drop
            {
                drop.insert(c, Vec::new());
            }
        }
        if drop.is_empty() || drop.len() == nc_len {
            break;
        }
        for i in 0..n {
            if let Some(list) = drop.get_mut(&(comps.comp[i] as usize)) {
                list.push(i);
            }
        }
        let mut lists: Vec<Vec<usize>> = drop.into_values().collect();
        lists.sort_by_key(|a| a.len());
        for pixels in lists {
            dissolve(&mut lab, w, h, &pixels, &colors, &prep.px, 1);
        }
    }

    let mut out_colors = colors;
    if o.color_mode == "flex" && !o.cluster {
        let comps = components(&lab, w, h);
        let mut sum = vec![[0f64; 4]; comps.first.len()];
        for i in 0..n {
            if core[i] == 0 {
                continue;
            }
            let c = comps.comp[i] as usize;
            let off = i * 4;
            sum[c][0] += prep.base[off] as f64;
            sum[c][1] += prep.base[off + 1] as f64;
            sum[c][2] += prep.base[off + 2] as f64;
            sum[c][3] += 1.0;
        }
        out_colors = comps
            .first
            .iter()
            .enumerate()
            .map(|(c, &f)| {
                let l = &out_colors[lab[f] as usize];
                let cnt = sum[c][3];
                if color_alpha(l) == 0 || cnt == 0.0 {
                    l.clone()
                } else {
                    vec![
                        (sum[c][0] / cnt).round() as u8,
                        (sum[c][1] / cnt).round() as u8,
                        (sum[c][2] / cnt).round() as u8,
                        255,
                    ]
                }
            })
            .collect();
        lab = comps.comp;
    }

    let mut seg = SegmentData {
        w,
        h,
        s: 1,
        lab,
        colors: out_colors,
        sure: None,
        px: None,
        full: None,
        sigma: 0.0,
        slack: 0.0,
        noise: 0.0,
    };
    if o.remove_bg != "none" && !o.remove_bg.is_empty() {
        remove_background(&mut seg, &o.remove_bg);
    }
    Some(seg)
}

/// Finishes a precise sub-pixel segmentation: removes specks/fringes and optionally unclusters colors.
pub fn tidy(mut seg: SegmentData, px: &[u8], o: &TraceOptions) -> SegmentData {
    let w = seg.w;
    let h = seg.h;
    let s = seg.s;
    let n = w * h;
    let photo = o.image_type == "photo";
    let labs: Vec<[f64; 3]> = seg
        .colors
        .iter()
        .map(|c| oklab(c[0] as f64, c[1] as f64, c[2] as f64))
        .collect();
    let least = (if photo { 200.0 } else { 30.0 })
        * (1.0 - o.complexity / 100.0).powi(2)
        * (s * s) as f64
        * (1.0 + 2.0 * seg.sigma);
    let least = least.max(0.5);
    let small = (if o.quality == "high" { 30 } else { 600 }) * s * s;

    for _pass in 0..3 {
        let comps = components(&seg.lab, w, h);
        let nc = comps.area.len();
        let mut contrast = vec![9.0f64; nc];
        let mut beside: HashMap<usize, HashSet<usize>> = HashMap::new();
        let mut rim = vec![0u32; nc];
        let near_cap = small.max(4000 * s * s);

        let mut seen = |a: usize, b: usize| {
            let ca = comps.comp[a] as usize;
            let cb = comps.comp[b] as usize;
            if ca == cb {
                return;
            }
            let la = seg.lab[a] as usize;
            let lb = seg.lab[b] as usize;
            let d = if (color_alpha(&seg.colors[la]) == 0) != (color_alpha(&seg.colors[lb]) == 0) {
                0.5
            } else {
                lab_dist(labs[la], labs[lb])
            };
            rim[ca] += 1;
            if comps.area[ca] < near_cap {
                beside.entry(ca).or_default().insert(cb);
            }
            rim[cb] += 1;
            if comps.area[cb] < near_cap {
                beside.entry(cb).or_default().insert(ca);
            }
            if d < contrast[ca] {
                contrast[ca] = d;
            }
            if d < contrast[cb] {
                contrast[cb] = d;
            }
        };

        for i in 0..n {
            if (i + 1) % w != 0 {
                seen(i, i + 1);
            }
            if i + w < n {
                seen(i, i + w);
            }
        }

        let sliver = |c: usize| -> bool { 2 * comps.area[c] < ((0.9 * s as f64) * rim[c] as f64) as usize };
        let mut drop: HashMap<usize, Vec<usize>> = HashMap::new();
        for c in 0..nc {
            let a = comps.area[c];
            if a < o.min_pixels * s * s
                || (a as f64 * clamp_f64(contrast[c] / 0.25, 0.25, 2.0)) < least
                || (!photo && (a < small || sliver(c)))
            {
                drop.insert(c, Vec::new());
            }
        }
        if drop.is_empty() || drop.len() == nc {
            break;
        }
        for i in 0..n {
            if let Some(list) = drop.get_mut(&(comps.comp[i] as usize)) {
                list.push(i);
            }
        }
        let mut lists: Vec<Vec<usize>> = drop.into_values().collect();
        lists.sort_by_key(|a| a.len());

        for cells in lists {
            let c = comps.comp[cells[0]] as usize;
            let self_label = seg.lab[cells[0]] as usize;
            let by: Vec<usize> = beside
                .get(&c)
                .map(|st| st.iter().copied().collect())
                .unwrap_or_default();
            let labels_of = |list: &[usize]| -> Vec<usize> {
                let mut set = HashSet::new();
                for &k in list {
                    let l = seg.lab[comps.first[k]] as usize;
                    if l != self_label {
                        set.insert(l);
                    }
                }
                set.into_iter().collect()
            };
            let bigger: Vec<usize> = by
                .iter()
                .copied()
                .filter(|&k| comps.area[k] >= comps.area[c])
                .collect();
            let bigger_labels = labels_of(&bigger);
            let around_labels = if comps.area[c] < 30 * s * s {
                labels_of(&by)
            } else {
                Vec::new()
            };
            let to = if photo {
                None
            } else {
                owner(&seg, &cells, &bigger_labels, &around_labels)
            };
            let fringe = !photo && sliver(c) && is_blend(&seg.colors, self_label, &labels_of(&by));
            if let Some(target) = to {
                for i in cells {
                    seg.lab[i] = target;
                }
            } else if fringe
                || comps.area[c] < o.min_pixels * s * s
                || (comps.area[c] as f64 * clamp_f64(contrast[c] / 0.25, 0.25, 2.0)) < least
            {
                dissolve(&mut seg.lab, w, h, &cells, &seg.colors, px, s);
            }
        }
    }

    if o.color_mode == "flex" && !o.cluster {
        let comps = components(&seg.lab, w, h);
        let mut sum = vec![[0f64; 4]; comps.first.len()];
        let iw = w / s;
        let ih = h / s;
        let e = s - 1;
        for y in 0..ih {
            for x in 0..iw {
                let i = (y * w + x) * s;
                let c = comps.comp[i];
                if comps.comp[i + e] != c
                    || comps.comp[i + e * w] != c
                    || comps.comp[i + e * w + e] != c
                {
                    continue;
                }
                let p = (y * iw + x) * 4;
                let ci = c as usize;
                sum[ci][0] += px[p] as f64;
                sum[ci][1] += px[p + 1] as f64;
                sum[ci][2] += px[p + 2] as f64;
                sum[ci][3] += 1.0;
            }
        }
        seg.colors = comps
            .first
            .iter()
            .enumerate()
            .map(|(c, &f)| {
                let l = &seg.colors[seg.lab[f] as usize];
                let cnt = sum[c][3];
                if color_alpha(l) == 0 || cnt == 0.0 {
                    l.clone()
                } else {
                    vec![
                        (sum[c][0] / cnt).round() as u8,
                        (sum[c][1] / cnt).round() as u8,
                        (sum[c][2] / cnt).round() as u8,
                        255,
                    ]
                }
            })
            .collect();
        seg.lab = comps.comp;
    }

    if o.remove_bg != "none" && !o.remove_bg.is_empty() {
        remove_background(&mut seg, &o.remove_bg);
    }
    seg
}
