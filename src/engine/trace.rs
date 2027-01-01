//! Sub-pixel boundary tracing, curve fitting (index-based arena), and shape assembly.

use super::{
    chroma_for, clamp_f64, color_alpha, color_seen, emit_progress, flatten, is_cancelled, lerp,
    lin_table, measure, segment::components, CancelFlag, ProgressCallback, SegmentData, Shape,
    TraceOptions, VectorLoop, VectorResult,
};
use std::collections::{HashMap, HashSet};

const DX: [isize; 4] = [1, 0, -1, 0];
const DY: [isize; 4] = [0, 1, 0, -1];
const GAP: f64 = 0.5;
const PRICE: f64 = 10.0;

#[inline]
fn pair_dir(join: u8, back: usize) -> usize {
    match join {
        1 => [3, 2, 1, 0][back],
        _ => [1, 0, 3, 2][back],
    }
}

#[inline]
fn sub2(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

#[inline]
fn dot2(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

#[inline]
fn hypot2(v: [f64; 2]) -> f64 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

#[inline]
fn unit2(v: [f64; 2]) -> [f64; 2] {
    let l = hypot2(v);
    let l = if l > 0.0 { l } else { 1.0 };
    [v[0] / l, v[1] / l]
}

#[inline]
fn bez(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2], t: f64) -> [f64; 2] {
    let s = 1.0 - t;
    let aa = s * s * s;
    let bb = 3.0 * s * s * t;
    let cc = 3.0 * s * t * t;
    let dd = t * t * t;
    [
        aa * a[0] + bb * b[0] + cc * c[0] + dd * d[0],
        aa * a[1] + bb * b[1] + cc * c[1] + dd * d[1],
    ]
}

#[derive(Clone)]
struct Chain {
    left: i32,
    right: i32,
    closed: bool,
    fixed: bool,
    pts: Vec<[f64; 2]>,
    home: Vec<[f64; 2]>,
    a: usize,
    b: usize,
    d: [f64; 4],
    d2: f64,
    ends: Vec<usize>, // spot indices when fixed
    pieces: Vec<usize>, // piece indices when not fixed
    start: [f64; 2],
    segs: Vec<Vec<f64>>,
}

#[derive(Clone)]
struct Spot {
    p: [f64; 2],
    home: Option<[f64; 2]>,
    ix: isize,
    iy: isize,
}

#[derive(Clone)]
struct Dir {
    a: f64,
    line_piece: Option<usize>,
    id: isize,
}

#[derive(Clone)]
struct PieceEnd {
    spot: usize,
    dir: usize,
    sign: f64,
    h: f64,
}

#[derive(Clone)]
struct Piece {
    line: bool,
    n: usize,
    pts: Vec<[f64; 2]>,
    from: usize,
    t: Vec<f64>,
    ends: [PieceEnd; 2],
}

fn destair(mut pts: Vec<[f64; 2]>, closed: bool) -> Vec<[f64; 2]> {
    let is_flat = |p: [f64; 2]| p[1].fract().abs() < 1e-12;
    if closed && !pts.is_empty() {
        let mut start = 0usize;
        while start < pts.len()
            && is_flat(pts[start]) == is_flat(pts[(start + pts.len() - 1) % pts.len()])
        {
            start += 1;
        }
        if start > 0 && start < pts.len() {
            pts.rotate_left(start);
        }
    }
    let mut runs: Vec<Vec<[f64; 2]>> = Vec::new();
    for p in &pts {
        if let Some(last) = runs.last_mut() {
            if is_flat(last[0]) == is_flat(*p) {
                last.push(*p);
                continue;
            }
        }
        runs.push(vec![*p]);
    }
    let n = runs.len();
    if n < 3 {
        return pts;
    }
    let run_len = |i: isize| -> usize {
        if closed {
            let idx = ((i % n as isize) + n as isize) as usize % n;
            runs[idx].len()
        } else if i >= 0 && (i as usize) < n {
            runs[i as usize].len()
        } else {
            0
        }
    };
    let mut out = Vec::new();
    for (i, r) in runs.iter().enumerate() {
        let ll = r.len();
        let a = r[0];
        let b = r[ll - 1];
        let inset = |step: isize, prev: isize| -> f64 {
            let ls = run_len(step);
            if ls == 0 || (ls > 1 && ll > 1) {
                0.5
            } else {
                let lp = run_len(prev);
                (ll as f64 / 2.0).min(if lp > 0 {
                    (lp as f64 + 1.0) / 2.0
                } else {
                    ll as f64
                })
            }
        };
        let from = inset(i as isize - 1, i as isize - 2);
        let to = ll as f64 - inset(i as isize + 1, i as isize + 2);
        let at = |d: f64| -> [f64; 2] {
            if ll == 1 {
                a
            } else {
                let f = (d - 0.5) / (ll as f64 - 1.0);
                [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]
            }
        };
        if to - from < 0.75 {
            out.push(at((from + to) / 2.0));
            continue;
        }
        let k = ((to - from).round() as usize).max(1);
        for j in 0..=k {
            out.push(at(from + ((to - from) * j as f64) / k as f64));
        }
    }
    if out.len() > 2 {
        out
    } else {
        pts
    }
}

fn place_nodes(chains: &mut [Chain], w: usize, h: usize, ww: usize) {
    let mut sum: HashMap<usize, [f64; 3]> = HashMap::new();
    let mut add = |v: usize, p: [f64; 2], q: Option<[f64; 2]>| {
        let entry = sum.entry(v).or_insert([0.0, 0.0, 0.0]);
        if let Some(q) = q {
            entry[0] += p[0] + (p[0] - q[0]) * 0.5;
            entry[1] += p[1] + (p[1] - q[1]) * 0.5;
        } else {
            entry[0] += p[0];
            entry[1] += p[1];
        }
        entry[2] += 1.0;
    };
    for c in chains.iter() {
        if c.closed || c.left < 0 || c.right < 0 || c.pts.is_empty() {
            continue;
        }
        add(c.a, c.pts[0], c.pts.get(1).copied());
        add(
            c.b,
            c.pts[c.pts.len() - 1],
            c.pts.len().checked_sub(2).map(|i| c.pts[i]),
        );
    }
    let pos = |v: usize| -> [f64; 2] {
        let x = v % ww;
        let y = v / ww;
        if let Some(s) = sum.get(&v) {
            let px = if x == 0 || x == w {
                x as f64
            } else {
                clamp_f64(s[0] / s[2], x as f64 - 1.0, x as f64 + 1.0)
            };
            let py = if y == 0 || y == h {
                y as f64
            } else {
                clamp_f64(s[1] / s[2], y as f64 - 1.0, y as f64 + 1.0)
            };
            [px, py]
        } else {
            [x as f64, y as f64]
        }
    };
    for c in chains.iter_mut() {
        if !c.closed {
            if c.left < 0 || c.right < 0 {
                c.pts = vec![pos(c.a), pos(c.b)];
            } else {
                let mut np = Vec::with_capacity(c.pts.len() + 2);
                np.push(pos(c.a));
                np.extend_from_slice(&c.pts);
                np.push(pos(c.b));
                c.pts = np;
            }
        }
    }
}

fn resample(pts: &[[f64; 2]], closed: bool, gap: f64) -> Vec<[f64; 2]> {
    if pts.is_empty() {
        return Vec::new();
    }
    let mut q: Vec<[f64; 2]> = pts.to_vec();
    if closed {
        q.push(pts[0]);
    }
    let mut at = Vec::with_capacity(q.len());
    at.push(0.0);
    for i in 1..q.len() {
        at.push(at[i - 1] + hypot2(sub2(q[i], q[i - 1])));
    }
    let len = *at.last().unwrap_or(&0.0);
    let min_n = if closed { 6 } else { 2 };
    let n = ((len / gap).round() as usize).max(min_n);
    let count = if closed { n } else { n + 1 };
    let mut out = Vec::with_capacity(count);
    let mut i = 1usize;
    for k in 0..count {
        let d = (len * k as f64) / n as f64;
        while i + 1 < q.len() && at[i] < d {
            i += 1;
        }
        let seg_len = at[i] - at[i - 1];
        let t = if seg_len > 0.0 {
            clamp_f64((d - at[i - 1]) / seg_len, 0.0, 1.0)
        } else {
            0.0
        };
        out.push([
            lerp(q[i - 1][0], q[i][0], t),
            lerp(q[i - 1][1], q[i][1], t),
        ]);
    }
    out
}

fn blur_rgba(img: &mut [f64], w: usize, h: usize, sigma: f64) {
    let r = (sigma * 2.5).ceil() as isize;
    let mut k = Vec::with_capacity((2 * r + 1) as usize);
    let mut sum = 0.0;
    for d in -r..=r {
        let v = (-((d * d) as f64) / (2.0 * sigma * sigma)).exp();
        k.push(v);
        sum += v;
    }
    let mut tmp = vec![0.0f64; img.len()];
    // Horizontal pass
    for row in 0..h {
        for i in 0..w {
            for c in 0..4 {
                let mut v = 0.0;
                for d in -r..=r {
                    let ii = (i as isize + d).clamp(0, w as isize - 1) as usize;
                    v += k[(d + r) as usize] * img[(row * w + ii) * 4 + c];
                }
                tmp[(row * w + i) * 4 + c] = v / sum;
            }
        }
    }
    // Vertical pass
    for col in 0..w {
        for i in 0..h {
            for c in 0..4 {
                let mut v = 0.0;
                for d in -r..=r {
                    let ii = (i as isize + d).clamp(0, h as isize - 1) as usize;
                    v += k[(d + r) as usize] * tmp[(ii * w + col) * 4 + c];
                }
                img[(i * w + col) * 4 + c] = v / sum;
            }
        }
    }
}

struct Matcher {
    w: usize,
    h: usize,
    cw: usize,
    s: usize,
    sigma: f64,
    goal: Vec<f64>,
    diff: Vec<f64>,
    row: Vec<f64>,
    comp: Vec<i32>,
}

impl Matcher {
    #[allow(clippy::too_many_arguments)]
    fn new(
        chains: &mut [Chain],
        colors: &[Vec<u8>],
        lab: &[i32],
        first: &[usize],
        px: &[u8],
        cw: usize,
        s: usize,
        sigma: f64,
        h: usize,
        o: &TraceOptions,
        linear: bool,
    ) -> Self {
        let lin = lin_table();
        let tone = |v: u8| if linear { lin[v as usize] * 255.0 } else { v as f64 };
        let w = cw / s;
        let chroma = chroma_for(&o.quality);
        let n = w * h;
        let mut goal = vec![0.0f64; n * 4];
        for i in 0..n {
            let p = i * 4;
            let m = measure(
                tone(px[p]),
                tone(px[p + 1]),
                tone(px[p + 2]),
                px[p + 3] as f64,
                chroma,
            );
            goal[p..p + 4].copy_from_slice(&m);
        }
        let prem = |c: i32| -> [f64; 4] {
            if c < 0 {
                return [0.0; 4];
            }
            let col = &colors[lab[first[c as usize]] as usize];
            measure(
                tone(col[0]),
                tone(col[1]),
                tone(col[2]),
                color_seen(col) as f64,
                chroma,
            )
        };
        for c in chains.iter_mut() {
            let l = prem(c.left);
            let r = prem(c.right);
            let mut d = [0.0; 4];
            let mut d2 = 0.0;
            for k in 0..4 {
                d[k] = l[k] - r[k];
                d2 += d[k] * d[k];
            }
            c.d = d;
            c.d2 = d2;
        }
        Self {
            w,
            h,
            cw,
            s,
            sigma,
            goal,
            diff: vec![0.0f64; n * 4],
            row: vec![0.0f64; (w + 2) * 4 * h],
            comp: Vec::new(),
        }
    }

    fn draw(&mut self, chains: &[Chain]) {
        self.row.fill(0.0);
        let w = self.w;
        let h = self.h;
        let mut edge = |a: [f64; 2], b: [f64; 2], d: [f64; 4]| {
            let dy = b[1] - a[1];
            if dy == 0.0 {
                return;
            }
            let dx = b[0] - a[0];
            let mut cuts = vec![0.0f64, 1.0];
            let ymin = a[1].min(b[1]).ceil() as isize;
            let ymax = a[1].max(b[1]);
            let mut y = ymin;
            while (y as f64) < ymax {
                cuts.push((y as f64 - a[1]) / dy);
                y += 1;
            }
            if dx != 0.0 {
                let xmin = a[0].min(b[0]).ceil() as isize;
                let xmax = a[0].max(b[0]);
                let mut x = xmin;
                while (x as f64) < xmax {
                    cuts.push((x as f64 - a[0]) / dx);
                    x += 1;
                }
            }
            if cuts.len() > 2 {
                cuts.sort_by(|p, q| p.partial_cmp(q).unwrap_or(std::cmp::Ordering::Equal));
            }
            for i in 1..cuts.len() {
                let t = (cuts[i] + cuts[i - 1]) / 2.0;
                let v = (cuts[i] - cuts[i - 1]) * dy;
                let x = clamp_f64(a[0] + dx * t, 0.0, w as f64);
                let xi = x.floor() as usize;
                let f = x - xi as f64;
                let yi = clamp_f64((a[1] + dy * t).floor(), 0.0, (h - 1) as f64) as usize;
                let p = (yi * (w + 2) + xi) * 4;
                for k in 0..4 {
                    self.row[p + k] += d[k] * v * (1.0 - f);
                    self.row[p + 4 + k] += d[k] * v * f;
                }
            }
        };

        for c in chains {
            let q = &c.pts;
            for i in 1..q.len() {
                edge(q[i - 1], q[i], c.d);
            }
            if c.closed && q.len() > 1 {
                edge(q[q.len() - 1], q[0], c.d);
            }
        }

        for y in 0..h {
            for k in 0..4 {
                let mut t = 0.0;
                for x in 0..w {
                    t += self.row[(y * (w + 2) + x) * 4 + k];
                    self.diff[(y * w + x) * 4 + k] = t;
                }
            }
        }
        if self.sigma > 0.0 {
            blur_rgba(&mut self.diff, w, h, self.sigma);
        }
        for i in 0..self.diff.len() {
            self.diff[i] -= self.goal[i];
        }
    }

    fn sample(&self, x: f64, y: f64, d: [f64; 4]) -> f64 {
        let w = self.w;
        let h = self.h;
        let x = clamp_f64(x - 0.5, 0.0, (w - 1) as f64);
        let y = clamp_f64(y - 0.5, 0.0, (h - 1) as f64);
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let u = x - x0 as f64;
        let v = y - y0 as f64;
        let a = (y0 * w + x0) * 4;
        let b = if x0 + 1 < w { a + 4 } else { a };
        let down = if y0 + 1 < h { w * 4 } else { 0 };
        let mut t = 0.0;
        for k in 0..4 {
            let top = self.diff[a + k] * (1.0 - u) + self.diff[b + k] * u;
            let bot = self.diff[a + down + k] * (1.0 - u) + self.diff[b + down + k] * u;
            t += d[k] * (top * (1.0 - v) + bot * v);
        }
        t
    }

    fn region_at(&self, x: f64, y: f64) -> i32 {
        if x < 0.0 || y < 0.0 || x >= self.w as f64 || y >= self.h as f64 {
            return -1;
        }
        let ix = (x * self.s as f64).floor() as usize;
        let iy = (y * self.s as f64).floor() as usize;
        self.comp[iy * self.cw + ix]
    }

    fn room(&self, x: f64, y: f64, nx: f64, ny: f64, own: i32) -> f64 {
        let mut t = 0.5;
        while t < 4.0 && self.region_at(x + nx * t, y + ny * t) == own {
            t += 0.25;
        }
        t / 2.0
    }

    fn shift(&self, x: f64, y: f64, nx: f64, ny: f64, left: i32, right: i32, d: [f64; 4], d2: f64) -> f64 {
        let a = self.room(x, y, -nx, -ny, left);
        let b = self.room(x, y, nx, ny, right);
        let n = (((a + b) * 4.0).round() as usize).max(1);
        let e = (a + b) / n as f64;
        let mut t = 0.0;
        for k in 0..n {
            let off = (k as f64 + 0.5) * e - a;
            t += self.sample(x + nx * off, y + ny * off, d);
        }
        (t * e) / (d2 + 400.0)
    }

    fn miss(&mut self, chains: &[Chain]) -> f64 {
        self.draw(chains);
        let num: f64 = self.diff.iter().map(|v| v * v).sum();
        let den: f64 = chains
            .iter()
            .map(|c| if c.fixed { 0.0 } else { c.d2 * c.pts.len() as f64 })
            .sum();
        num / if den > 0.0 { den } else { 1.0 }
    }
}

fn relax(pts: &[[f64; 2]], closed: bool, amount: usize) -> Vec<[f64; 2]> {
    let n = pts.len();
    if n < 4 {
        return pts.to_vec();
    }
    let mut p = pts.to_vec();
    for it in 0..(amount * 2) {
        let f = if it & 1 != 0 { -0.52 } else { 0.5 };
        let mut next = Vec::with_capacity(n);
        for i in 0..n {
            if !closed && (i == 0 || i == n - 1) {
                next.push(p[i]);
            } else {
                let a = p[(i + n - 1) % n];
                let b = p[(i + 1) % n];
                next.push([
                    p[i][0] + f * ((a[0] + b[0]) / 2.0 - p[i][0]),
                    p[i][1] + f * ((a[1] + b[1]) / 2.0 - p[i][1]),
                ]);
            }
        }
        p = next;
    }
    p
}

fn polish(chains: &mut [Chain], matcher: &mut Matcher, w: f64, h: f64, o: &TraceOptions) {
    let photo = o.image_type == "photo";
    let gain = if photo { 0.4 } else { 0.8 };
    let reach = if photo { 0.7 } else { 1.0 };
    for c in chains.iter_mut() {
        if !c.fixed {
            c.home = c.pts.clone();
        }
    }
    for _t in 0..8 {
        matcher.draw(chains);
        let mut nodes: HashMap<usize, [f64; 3]> = HashMap::new();
        for c in chains.iter_mut() {
            if c.fixed || c.pts.is_empty() {
                continue;
            }
            let n = c.pts.len();
            let mut next = Vec::with_capacity(n);
            for i in 0..n {
                let p = c.pts[i];
                let ia = if c.closed {
                    (i + n - 1) % n
                } else {
                    i.saturating_sub(1)
                };
                let ib = if c.closed {
                    (i + 1) % n
                } else {
                    (i + 1).min(n - 1)
                };
                let a = c.pts[ia];
                let b = c.pts[ib];
                let l = hypot2(sub2(b, a));
                let l = if l > 0.0 { l } else { 1.0 };
                let nx = (a[1] - b[1]) / l;
                let ny = (b[0] - a[0]) / l;
                let d = clamp_f64(gain * matcher.shift(p[0], p[1], nx, ny, c.left, c.right, c.d, c.d2), -0.4, 0.4);
                let r = [p[0] - d * nx, p[1] - d * ny];
                let g = c.home[i];
                let e = hypot2(sub2(r, g));
                next.push(if e > reach {
                    [lerp(g[0], r[0], reach / e), lerp(g[1], r[1], reach / e)]
                } else {
                    r
                });
            }
            next = relax(&next, c.closed, 3);
            if !c.closed {
                for (v, p) in [(c.a, next[0]), (c.b, next[n - 1])] {
                    let s = nodes.entry(v).or_insert([0.0, 0.0, 0.0]);
                    s[0] += p[0];
                    s[1] += p[1];
                    s[2] += 1.0;
                }
            }
            c.pts = next;
        }
        let mut rim: HashMap<usize, [f64; 2]> = HashMap::new();
        for c in chains.iter() {
            if c.fixed && !c.closed && !c.pts.is_empty() {
                rim.insert(c.a, c.pts[0]);
                rim.insert(c.b, c.pts[c.pts.len() - 1]);
            }
        }
        let meet = |v: usize| -> [f64; 2] {
            let s = nodes[&v];
            let p = [s[0] / s[2], s[1] / s[2]];
            if let Some(&r) = rim.get(&v) {
                [
                    if r[0] == 0.0 || r[0] == w { r[0] } else { clamp_f64(p[0], 0.0, w) },
                    if r[1] == 0.0 || r[1] == h { r[1] } else { clamp_f64(p[1], 0.0, h) },
                ]
            } else {
                p
            }
        };
        for c in chains.iter_mut() {
            if !c.closed && !c.fixed && !c.pts.is_empty() {
                c.pts[0] = meet(c.a);
                let last = c.pts.len() - 1;
                c.pts[last] = meet(c.b);
            }
        }
        for c in chains.iter_mut() {
            if !c.closed && c.fixed && !c.pts.is_empty() {
                if nodes.contains_key(&c.a) {
                    c.pts[0] = meet(c.a);
                }
                if nodes.contains_key(&c.b) {
                    let last = c.pts.len() - 1;
                    c.pts[last] = meet(c.b);
                }
            }
        }
    }
}

fn solve_linear(m: &mut [Vec<f64>], b: &mut [f64]) {
    let n = b.len();
    for i in 0..n {
        let d = if m[i][i].abs() > 1e-12 { m[i][i] } else { 1e-12 };
        for r in (i + 1)..n {
            let f = m[r][i] / d;
            if f != 0.0 {
                for c in i..n {
                    m[r][c] -= f * m[i][c];
                }
                b[r] -= f * b[i];
            }
        }
    }
    for i in (0..n).rev() {
        for c in (i + 1)..n {
            b[i] -= m[i][c] * b[c];
        }
        let d = if m[i][i].abs() > 1e-12 { m[i][i] } else { 1e-12 };
        b[i] /= d;
    }
}

#[derive(Clone)]
struct Knot {
    i: usize,
    q: [f64; 2],
    t: Option<[f64; 2]>,
    e: f64,
    r: f64,
    corner: bool,
    skip: Option<usize>,
}

fn parabola<F>(at: F, a: isize, b: isize, i: isize) -> Knot
where
    F: Fn(isize) -> [f64; 2],
{
    let r = (i - a).max(b - i).max(1) as f64;
    let step = ((b - a) >> 4).max(1);
    let mut s = [0.0f64; 5];
    let mut x = [0.0f64; 3];
    let mut y = [0.0f64; 3];
    let mut k = a;
    while k <= b {
        let u = (k - i) as f64 / r;
        let p = at(k);
        let mut m = 1.0;
        for j in 0..5 {
            s[j] += m;
            if j < 3 {
                x[j] += m * p[0];
                y[j] += m * p[1];
            }
            m *= u;
        }
        k += step;
    }
    let mut mx = vec![
        vec![s[0], s[1], s[2]],
        vec![s[1], s[2], s[3]],
        vec![s[2], s[3], s[4]],
    ];
    let mut my = mx.clone();
    let mut bx = x.to_vec();
    let mut by = y.to_vec();
    solve_linear(&mut mx, &mut bx);
    solve_linear(&mut my, &mut by);
    let mut e = 0.0;
    let mut k = a;
    while k <= b {
        let u = (k - i) as f64 / r;
        let p = at(k);
        let t = unit2([bx[1] + 2.0 * u * bx[2], by[1] + 2.0 * u * by[2]]);
        let dx = p[0] - bx[0] - u * (bx[1] + u * bx[2]);
        let dy = p[1] - by[0] - u * (by[1] + u * by[2]);
        e += (dx * t[1] - dy * t[0]).powi(2);
        k += step;
    }
    Knot {
        i: 0,
        q: [bx[0], by[0]],
        t: Some(unit2([bx[1], by[1]])),
        e: (e / (s[0] - 3.0).max(1.0)).sqrt(),
        r,
        corner: false,
        skip: None,
    }
}

fn stray_of(chains: &[Chain]) -> f64 {
    for n in [48usize, 24, 12] {
        let mut found = Vec::new();
        let mut all = 0usize;
        for c in chains {
            if c.fixed {
                continue;
            }
            let m = c.pts.len();
            if n >= m {
                continue;
            }
            let limit = if c.closed { m + (n >> 1) } else { m };
            let mut i = 0usize;
            while i + n < limit {
                all += 1;
                let k = parabola(
                    |idx| c.pts[(idx as usize) % m],
                    i as isize,
                    (i + n) as isize,
                    (i + (n >> 1)) as isize,
                );
                if k.e < 0.35 {
                    found.push(k.e);
                }
                i += (n >> 2).max(1);
            }
        }
        if n == 12 || (found.len() > 20 && found.len() as f64 > all as f64 * 0.6) {
            if found.is_empty() {
                return 0.0;
            }
            found.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            return found[found.len() >> 1];
        }
    }
    0.0
}

struct CornerHit {
    i: usize,
    at: [f64; 2],
    bend: f64,
    score: f64,
}

fn find_corners(p: &[[f64; 2]], closed: bool, sig: f64) -> Vec<CornerHit> {
    let n = p.len();
    let get = |idx: isize| -> [f64; 2] {
        if closed {
            p[((idx % n as isize) + n as isize) as usize % n]
        } else {
            p[idx.clamp(0, n as isize - 1) as usize]
        }
    };
    let near = 2isize;
    let least = (6.0 + (12.0 * (sig - 0.05).max(0.0)).round()) as usize;
    let short = least.saturating_sub(2).max(4);

    let arm = |i: usize, d: isize, k_len: usize| -> ([f64; 2], [f64; 2], f64) {
        let kk = k_len as isize;
        let m = (kk - near + 1) as f64;
        let mid = (near + kk) as f64 / 2.0;
        let (mut x, mut y, mut u, mut v) = (0.0, 0.0, 0.0, 0.0);
        for k in near..=kk {
            let q = get(i as isize + d * k);
            x += q[0];
            y += q[1];
            u += (k as f64 - mid) * q[0];
            v += (k as f64 - mid) * q[1];
        }
        x /= m;
        y /= m;
        let t = unit2([u, v]);
        let mut e = 0.0f64;
        for k in near..=kk {
            let q = get(i as isize + d * k);
            e = e.max(((q[0] - x) * t[1] - (q[1] - y) * t[0]).abs());
        }
        ([x, y], t, e)
    };

    let arms = [
        [3 * least, 3 * least],
        [2 * least, 2 * least],
        [3 * least, least],
        [least, 3 * least],
        [2 * least, least],
        [least, 2 * least],
        [least, least],
        [least, short],
        [short, least],
    ];

    let start_i = if closed { 0 } else { 4 };
    let end_i = if closed { n } else { n.saturating_sub(4) };
    let mut found: Vec<CornerHit> = Vec::new();
    for i in start_i..end_i {
        let room = if closed { (n.saturating_sub(1)) >> 1 } else { usize::MAX };
        for [l, r] in arms {
            let kl = l.min(room).min(if closed { usize::MAX } else { i });
            let kr = r.min(room).min(if closed { usize::MAX } else { n.saturating_sub(1 + i) });
            if kl < 4 || kr < 4 {
                continue;
            }
            let (ac, at, ae) = arm(i, -1, kl);
            let (bc, bt, be) = arm(i, 1, kr);
            let turn = std::f64::consts::PI - clamp_f64(dot2(at, bt), -1.0, 1.0).acos();
            if turn < 0.4 + 1.75 * sig * (least as f64 / kl as f64 + least as f64 / kr as f64)
                || turn > 2.6
                || ae > 0.1 + sig
                || be > 0.1 + sig
            {
                continue;
            }
            if turn > 2.0 && kl.min(kr) < 2 * least {
                continue;
            }
            let den = at[0] * bt[1] - at[1] * bt[0];
            if den.abs() < 1e-12 {
                continue;
            }
            let e = sub2(bc, ac);
            let k = (e[0] * bt[1] - e[1] * bt[0]) / den;
            let cross = [ac[0] + at[0] * k, ac[1] + at[1] * k];
            let gap = (-2isize..=2)
                .map(|off| hypot2(sub2(get(i as isize + off), cross)))
                .fold(f64::INFINITY, f64::min);
            if gap > (0.42 * (turn / 2.0).tan()).min(1.0) + 0.7 * sig {
                continue;
            }
            let bend = (bt[0] * at[1] - bt[1] * at[0]).atan2(-dot2(at, bt));
            let score = turn - hypot2(sub2(cross, get(i as isize))) * 0.3 - ae - be;
            found.push(CornerHit {
                i,
                at: cross,
                bend,
                score,
            });
        }
    }

    found.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    let mut kept: Vec<CornerHit> = Vec::new();
    let angle = |a: [f64; 2], b: [f64; 2]| (a[0] * b[1] - a[1] * b[0]).atan2(dot2(a, b));
    for f in found {
        let keep = kept.iter().all(|k| {
            let d = if closed {
                ((f.i as isize - k.i as isize).rem_euclid(n as isize)) as usize
            } else {
                f.i.wrapping_sub(k.i)
            };
            let (a, b) = if (!closed && f.i >= k.i) || (closed && d <= n / 2) {
                (k, &f)
            } else {
                (&f, k)
            };
            let gap = if closed {
                d.min(n - d)
            } else {
                f.i.abs_diff(k.i)
            };
            if gap < 4 || gap > least + 2 {
                return gap >= 4;
            }
            if !closed && (a.i < 4 || b.i + 5 > n) {
                return false;
            }
            let la = if closed { least } else { least.min(a.i) };
            let lb = if closed { least } else { least.min(n.saturating_sub(1 + b.i)) };
            let (_, ta, _) = arm(a.i, -1, la);
            let (_, tb, _) = arm(b.i, 1, lb);
            let all = angle([-ta[0], -ta[1]], tb);
            let diff = all - a.bend - b.bend;
            diff.sin().atan2(diff.cos()).abs() < 0.6
        });
        if keep {
            kept.push(f);
        }
    }
    kept.sort_by_key(|a| a.i);
    kept
}

fn fit_cubic(
    p: &[[f64; 2]],
    i: usize,
    j: usize,
    a: &Knot,
    d: &Knot,
    w_inv: f64,
    w_each: f64,
) -> ([f64; 2], [f64; 2], f64) {
    let n = j - i;
    let step = ((n as f64 / 24.0).ceil() as usize).max(1);
    let len = (n as f64 * GAP).max(1e-6);
    let from = i.max(a.skip.unwrap_or(0));
    let to = j.min(d.skip.unwrap_or(usize::MAX));
    let mut ts = Vec::new();
    let mut k = from;
    while k <= to {
        ts.push((k - i) as f64 / n.max(1) as f64);
        k += step;
    }
    let aa = a.q;
    let dd = d.q;
    let third = [(dd[0] - aa[0]) / 3.0, (dd[1] - aa[1]) / 3.0];
    let ca: Vec<[f64; 2]> = if let Some(t) = a.t {
        vec![t]
    } else {
        vec![[1.0, 0.0], [0.0, 1.0]]
    };
    let cd: Vec<[f64; 2]> = if let Some(t) = d.t {
        vec![[-t[0], -t[1]]]
    } else {
        vec![[1.0, 0.0], [0.0, 1.0]]
    };
    let na = ca.len();
    let nn = na + cd.len();
    let mut dirs = ca;
    dirs.extend(cd);
    let most = (0.85 * hypot2(sub2(dd, aa))).max(0.1);

    let mut b = [0.0; 2];
    let mut c = [0.0; 2];
    let mut cost = 0.0;
    for _round in 0..3 {
        let mut m_mat = vec![vec![0.0f64; nn]; nn];
        let mut rhs = vec![0.0f64; nn];
        for g in 0..nn {
            m_mat[g][g] = 0.002 * (ts.len() + 1) as f64;
            rhs[g] = m_mat[g][g]
                * if g < na {
                    if a.t.is_some() { len / 3.0 } else { third[g] }
                } else if d.t.is_some() {
                    len / 3.0
                } else {
                    -third[g - na]
                };
        }
        for (m, &t) in ts.iter().enumerate() {
            let s = 1.0 - t;
            let q = p[from + m * step];
            let b1 = 3.0 * s * s * t;
            let b2 = 3.0 * s * t * t;
            let m0 = s * s * s + b1;
            let m1 = t * t * t + b2;
            let x = q[0] - m0 * aa[0] - m1 * dd[0];
            let y = q[1] - m0 * aa[1] - m1 * dd[1];
            for g in 0..nn {
                let v = dirs[g];
                let bg = if g < na { b1 } else { b2 };
                rhs[g] += bg * (v[0] * x + v[1] * y);
                for e in 0..=g {
                    let be = if e < na { b1 } else { b2 };
                    let val = bg * be * (v[0] * dirs[e][0] + v[1] * dirs[e][1]);
                    m_mat[g][e] += val;
                    if e < g {
                        m_mat[e][g] += val;
                    }
                }
            }
        }
        solve_linear(&mut m_mat, &mut rhs);
        if a.t.is_some() {
            rhs[0] = clamp_f64(rhs[0], 0.05 * most, most);
        }
        if d.t.is_some() {
            rhs[na] = clamp_f64(rhs[na], 0.05 * most, most);
        }
        b = if let Some(t) = a.t {
            [aa[0] + t[0] * rhs[0], aa[1] + t[1] * rhs[0]]
        } else {
            [aa[0] + rhs[0], aa[1] + rhs[1]]
        };
        c = if let Some(t) = d.t {
            [dd[0] - t[0] * rhs[na], dd[1] - t[1] * rhs[na]]
        } else {
            [dd[0] + rhs[na], dd[1] + rhs[na + 1]]
        };
        cost = 0.0;
        for (m, t_slot) in ts.iter_mut().enumerate() {
            let t = *t_slot;
            let s = 1.0 - t;
            let q = p[from + m * step];
            let e = sub2(bez(aa, b, c, dd, t), q);
            let d1 = [
                3.0 * (s * s * (b[0] - aa[0]) + 2.0 * s * t * (c[0] - b[0]) + t * t * (dd[0] - c[0])),
                3.0 * (s * s * (b[1] - aa[1]) + 2.0 * s * t * (c[1] - b[1]) + t * t * (dd[1] - c[1])),
            ];
            let z = (e[0] * d1[1] - e[1] * d1[0]).powi(2) / (dot2(d1, d1) + 1e-9) * w_inv;
            cost += z * (0.5 + z / 18.0);
            let d2 = [
                6.0 * (s * (c[0] - 2.0 * b[0] + aa[0]) + t * (dd[0] - 2.0 * c[0] + b[0])),
                6.0 * (s * (c[1] - 2.0 * b[1] + aa[1]) + t * (dd[1] - 2.0 * c[1] + b[1])),
            ];
            let den = dot2(d1, d1) + dot2(e, d2);
            if den > 1e-9 {
                *t_slot = clamp_f64(t - dot2(e, d1) / den, 0.0, 1.0);
            }
        }
    }
    (b, c, cost * step as f64 * w_each)
}

fn fit_straight(
    p: &[[f64; 2]],
    i: usize,
    j: usize,
    a: &Knot,
    d: &Knot,
    w_inv: f64,
    w_each: f64,
) -> (f64, [f64; 2], f64, f64) {
    let step = (((j - i) as f64 / 24.0).ceil() as usize).max(1);
    let v = sub2(d.q, a.q);
    let u = unit2(v);
    let mut cost = 0.0;
    let from = i.max(a.skip.unwrap_or(0));
    let to = j.min(d.skip.unwrap_or(usize::MAX));
    let mut k = from;
    while k <= to {
        let z = ((p[k][0] - a.q[0]) * u[1] - (p[k][1] - a.q[1]) * u[0]).powi(2) * w_inv;
        cost += z * (0.5 + z / 18.0);
        k += step;
    }
    let swing = |e: &Knot| -> f64 {
        if let Some(t) = e.t {
            let ang = clamp_f64(dot2(t, u), -1.0, 1.0).acos();
            let r = if e.r > 0.0 { e.r } else { 8.0 };
            (ang * r * GAP).powi(2) * w_inv * 0.5
        } else {
            0.0
        }
    };
    let same_pt = (a.q[0] - d.q[0]).abs() < 1e-12 && (a.q[1] - d.q[1]).abs() < 1e-12;
    let total = if same_pt {
        f64::INFINITY
    } else {
        cost * step as f64 * w_each
    };
    (total, u, swing(a), swing(d))
}

#[derive(Clone)]
struct FitStep {
    a_idx: usize,
    prev: usize,
    i: usize,
    j: usize,
    b: Option<[f64; 2]>,
    c: Option<[f64; 2]>,
    u: [f64; 2],
    a_q: [f64; 2],
    z_q: [f64; 2],
}

fn fit_run(
    p: &[[f64; 2]],
    sig: f64,
    a_knot: Option<&Knot>,
    z_knot: Option<&Knot>,
    is_loop: bool,
) -> Vec<FitStep> {
    let n = p.len().saturating_sub(1);
    if n == 0 {
        return Vec::new();
    }
    let w_inv = 1.0 / (sig * sig);
    let denom = (1.0 + 20.0 * (sig - 0.05).max(0.0)).min((n as f64 / 40.0).max(1.0));
    let w_each = GAP / (2.0 * denom);
    let lo = if is_loop {
        -((n >> 1) as isize)
    } else {
        let off = if a_knot.map(|k| k.corner).unwrap_or(false) {
            3
        } else {
            2
        };
        off.min(n >> 2) as isize
    };
    let hi = if is_loop {
        (n + (n >> 1)) as isize
    } else {
        let off = if z_knot.map(|k| k.corner).unwrap_or(false) {
            3
        } else {
            2
        };
        (n.saturating_sub(off.min(n >> 2))) as isize
    };
    let at = |idx: isize| -> [f64; 2] {
        if is_loop {
            p[idx.rem_euclid(n as isize) as usize]
        } else {
            p[idx.clamp(0, n as isize) as usize]
        }
    };
    let local = |i: usize| -> Option<Knot> {
        let mut best: Option<Knot> = None;
        for r in [3isize, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96] {
            let a = lo.max(i as isize - r);
            let b = hi.min(i as isize + r);
            if b - a < 4 {
                continue;
            }
            let mut f = parabola(at, a, b, i as isize);
            if best.is_some() && f.e > 1.3 * sig {
                break;
            }
            f.r = r as f64;
            best = Some(f);
            if a == lo && b == hi {
                break;
            }
        }
        best
    };

    let mut knots: Vec<Knot> = Vec::new();
    let mut i = if is_loop {
        0usize
    } else {
        2.max(lo.max(0) as usize)
    };
    let limit = if is_loop {
        n.saturating_sub(1)
    } else {
        n.saturating_sub(1).min(hi.max(0) as usize)
    };
    while i < limit && n > 5 {
        let Some(mut f) = local(i) else { break };
        f.i = i;
        let step = (f.r * 0.35).round() as usize;
        knots.push(f);
        i += step.max(2);
    }

    if is_loop {
        if knots.is_empty() {
            knots.push(Knot {
                i: 0,
                q: p[0],
                t: None,
                e: 0.0,
                r: 1.0,
                corner: false,
                skip: None,
            });
        }
        let mut end = knots[0].clone();
        end.i = n;
        knots.push(end);
    } else {
        let mut ak = a_knot.cloned().unwrap();
        ak.skip = Some(lo.max(0) as usize);
        ak.i = 0;
        let mut zk = z_knot.cloned().unwrap();
        zk.skip = Some(hi.max(0) as usize);
        zk.i = n;
        knots.insert(0, ak);
        knots.push(zk);
    }

    let kk = knots.len();
    if kk < 2 {
        return Vec::new();
    }
    let mut best = vec![[f64::INFINITY; 3]; kk];
    let mut from: Vec<[Option<FitStep>; 3]> = vec![[None, None, None]; kk];
    best[0] = [0.0, f64::INFINITY, f64::INFINITY];

    for a in 0..(kk - 1) {
        let mut bad = 0usize;
        for b in (a + 1)..kk {
            if bad >= 3 {
                break;
            }
            if is_loop && b - a == kk - 1 && kk > 2 {
                break;
            }
            let pp = &knots[a];
            let qq = &knots[b];
            let (s_cost, s_u, s_from, s_to) = fit_straight(p, pp.i, qq.i, pp, qq, w_inv, w_each);
            let (c_b, c_c, c_cost) = if qq.i - pp.i < 3 {
                (None, None, s_cost)
            } else {
                let (cb, cc, ccost) = fit_cubic(p, pp.i, qq.i, pp, qq, w_inv, w_each);
                (Some(cb), Some(cc), ccost)
            };
            let smooth = if best[a][0] <= best[a][1] { 0 } else { 1 };
            if c_b.is_some() {
                let corner_mult = 1.0 + (pp.corner as u8 + qq.corner as u8) as f64 / 2.0;
                let cost = best[a][smooth] + c_cost + PRICE * corner_mult;
                if cost < best[b][0] {
                    best[b][0] = cost;
                    from[b][0] = Some(FitStep {
                        a_idx: a,
                        prev: smooth,
                        i: pp.i,
                        j: qq.i,
                        b: c_b,
                        c: c_c,
                        u: s_u,
                        a_q: pp.q,
                        z_q: qq.q,
                    });
                }
            }
            let bend = from[a][2]
                .as_ref()
                .map(|st| dot2(st.u, s_u) < 0.93)
                .unwrap_or(false);
            for (prev, base_cost) in [
                (0usize, best[a][0] + s_from),
                (
                    2usize,
                    if bend {
                        best[a][2] + 0.2 * PRICE
                    } else {
                        f64::INFINITY
                    },
                ),
            ] {
                let c1 = base_cost + s_cost + s_to + 0.6 * PRICE;
                if c1 < best[b][1] {
                    best[b][1] = c1;
                    from[b][1] = Some(FitStep {
                        a_idx: a,
                        prev,
                        i: pp.i,
                        j: qq.i,
                        b: None,
                        c: None,
                        u: s_u,
                        a_q: pp.q,
                        z_q: qq.q,
                    });
                }
                if b + 1 < kk {
                    let c2 = base_cost + s_cost + 0.6 * PRICE;
                    if c2 < best[b][2] {
                        best[b][2] = c2;
                        from[b][2] = Some(FitStep {
                            a_idx: a,
                            prev,
                            i: pp.i,
                            j: qq.i,
                            b: None,
                            c: None,
                            u: s_u,
                            a_q: pp.q,
                            z_q: qq.q,
                        });
                    }
                }
            }
            if s_cost.min(c_cost) > 5.0 * PRICE {
                bad += 1;
            } else {
                bad = 0;
            }
        }
    }

    let mut out = Vec::new();
    let mut b = kk - 1;
    let mut m = if best[b][1] <= best[b][0] { 1 } else { 0 };
    while b > 0 {
        let Some(step) = from[b][m].clone() else { break };
        b = step.a_idx;
        m = step.prev;
        out.push(step);
    }
    out.reverse();
    out
}

fn heading(end: &PieceEnd, dirs: &[Dir], pieces: &[Piece], spots: &[Spot]) -> [f64; 2] {
    let dir = &dirs[end.dir];
    if let Some(lp) = dir.line_piece {
        let p0 = spots[pieces[lp].ends[0].spot].p;
        let p1 = spots[pieces[lp].ends[1].spot].p;
        let v = unit2(sub2(p1, p0));
        [v[0] * end.sign, v[1] * end.sign]
    } else {
        [dir.a.cos() * end.sign, dir.a.sin() * end.sign]
    }
}

fn control_pts(piece: &Piece, dirs: &[Dir], pieces: &[Piece], spots: &[Spot]) -> [[f64; 2]; 4] {
    let a = spots[piece.ends[0].spot].p;
    let d = spots[piece.ends[1].spot].p;
    if piece.line {
        let mix = |t: f64| [lerp(a[0], d[0], t), lerp(a[1], d[1], t)];
        return [a, mix(1.0 / 3.0), mix(2.0 / 3.0), d];
    }
    let t = heading(&piece.ends[0], dirs, pieces, spots);
    let u = heading(&piece.ends[1], dirs, pieces, spots);
    [
        a,
        [a[0] + t[0] * piece.ends[0].h, a[1] + t[1] * piece.ends[0].h],
        [d[0] - u[0] * piece.ends[1].h, d[1] - u[1] * piece.ends[1].h],
        d,
    ]
}

fn descend(blocks: &[(Vec<isize>, Vec<f64>)], own: &[f64], g: &[f64]) -> Vec<f64> {
    let n = g.len();
    let mut x = vec![0.0f64; n];
    let mut res = g.to_vec();
    let mut dir = vec![0.0f64; n];
    let mut y = vec![0.0f64; n];
    let mut diag = own.to_vec();

    for (id, m) in blocks {
        let l = id.len();
        for a in 0..l {
            if id[a] >= 0 {
                diag[id[a] as usize] += m[a * l + a];
            }
        }
    }

    let mut rz = 0.0;
    for i in 0..n {
        let d = if diag[i].abs() > 1e-12 { diag[i] } else { 1.0 };
        dir[i] = res[i] / d;
        rz += res[i] * dir[i];
    }
    let first = rz;
    for _it in 0..200 {
        if rz <= first * 1e-8 || rz == 0.0 {
            break;
        }
        for i in 0..n {
            y[i] = own[i] * dir[i];
        }
        for (id, m) in blocks {
            let l = id.len();
            for a in 0..l {
                if id[a] < 0 {
                    continue;
                }
                let mut v = 0.0;
                for b in 0..l {
                    if id[b] >= 0 {
                        v += m[a * l + b] * dir[id[b] as usize];
                    }
                }
                y[id[a] as usize] += v;
            }
        }
        let mut dy = 0.0;
        for i in 0..n {
            dy += dir[i] * y[i];
        }
        if dy.abs() < 1e-18 {
            break;
        }
        let k = rz / dy;
        let mut next = 0.0;
        for i in 0..n {
            x[i] += k * dir[i];
            res[i] -= k * y[i];
            let d = if diag[i].abs() > 1e-12 { diag[i] } else { 1.0 };
            next += (res[i] * res[i]) / d;
        }
        let beta = next / rz;
        for i in 0..n {
            let d = if diag[i].abs() > 1e-12 { diag[i] } else { 1.0 };
            dir[i] = res[i] / d + beta * dir[i];
        }
        rz = next;
    }
    x
}

#[allow(clippy::too_many_arguments)]
fn settle(
    chains: &mut [Chain],
    spots: &mut [Spot],
    dirs: &mut [Dir],
    pieces: &mut [Piece],
    sig: f64,
    w: f64,
    h: f64,
    rounds: usize,
    mut matcher: Option<&mut Matcher>,
) {
    let each = GAP / (sig * sig);
    let mut n = 0isize;
    for s in spots.iter_mut() {
        s.ix = if s.p[0] == 0.0 || s.p[0] == w {
            -1
        } else {
            let id = n;
            n += 1;
            id
        };
        s.iy = if s.p[1] == 0.0 || s.p[1] == h {
            -1
        } else {
            let id = n;
            n += 1;
            id
        };
    }

    let mut used_dirs = HashSet::new();
    let mut curve_pieces = Vec::new();
    for c in chains.iter() {
        for &pi in &c.pieces {
            if !pieces[pi].line {
                curve_pieces.push(pi);
                used_dirs.insert(pieces[pi].ends[0].dir);
                used_dirs.insert(pieces[pi].ends[1].dir);
            }
        }
    }
    let mut free_dirs: Vec<usize> = used_dirs
        .into_iter()
        .filter(|&di| dirs[di].line_piece.is_none())
        .collect();
    free_dirs.sort_unstable();
    for &di in &free_dirs {
        dirs[di].id = n;
        n += 1;
    }
    let mut end_ids = vec![[-1isize; 2]; pieces.len()];
    for &pi in &curve_pieces {
        end_ids[pi][0] = n;
        n += 1;
        end_ids[pi][1] = n;
        n += 1;
    }

    let nn = n as usize;
    for _round in 0..rounds {
        if let Some(m) = matcher.as_deref_mut() {
            for c in chains.iter_mut() {
                if c.fixed {
                    c.pts = c.ends.iter().map(|&si| spots[si].p).collect();
                    continue;
                }
                let mut np = Vec::new();
                for &pi in &c.pieces {
                    let pp = control_pts(&pieces[pi], dirs, pieces, spots);
                    let steps = pieces[pi].n.max(2);
                    np.push(pp[0]);
                    for k in 0..steps {
                        np.push(bez(pp[0], pp[1], pp[2], pp[3], (k as f64 + 0.5) / steps as f64));
                    }
                }
                if !c.closed {
                    if let Some(&last_pi) = c.pieces.last() {
                        np.push(spots[pieces[last_pi].ends[1].spot].p);
                    }
                }
                c.pts = np;
            }
            m.draw(chains);
        }

        let mut g = vec![0.0f64; nn];
        let mut own = vec![1.0f64; nn];
        let mut blocks: Vec<(Vec<isize>, Vec<f64>)> = Vec::new();

        for c in chains.iter() {
            for &pi in &c.pieces {
                let pp = control_pts(&pieces[pi], dirs, pieces, spots);
                let s_a = pieces[pi].ends[0].spot;
                let s_z = pieces[pi].ends[1].spot;
                let mut id = vec![spots[s_a].ix, spots[s_a].iy, spots[s_z].ix, spots[s_z].iy];
                let mut vv: Vec<[f64; 8]> = if pieces[pi].line {
                    vec![
                        [1.0, 0.0, 2.0 / 3.0, 0.0, 1.0 / 3.0, 0.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0, 2.0 / 3.0, 0.0, 1.0 / 3.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0 / 3.0, 0.0, 2.0 / 3.0, 0.0, 1.0, 0.0],
                        [0.0, 0.0, 0.0, 1.0 / 3.0, 0.0, 2.0 / 3.0, 0.0, 1.0],
                    ]
                } else {
                    vec![
                        [1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0],
                        [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0],
                        [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0],
                    ]
                };

                if !pieces[pi].line {
                    for k in 0..2 {
                        let e = &pieces[pi].ends[k];
                        let t = heading(e, dirs, pieces, spots);
                        let f = if k == 1 { -1.0 } else { 1.0 };
                        let mut put = |idx: isize, x: f64, y: f64| {
                            id.push(idx);
                            if k == 1 {
                                vv.push([0.0, 0.0, 0.0, 0.0, x, y, 0.0, 0.0]);
                            } else {
                                vv.push([0.0, 0.0, x, y, 0.0, 0.0, 0.0, 0.0]);
                            }
                        };
                        let eid = end_ids[pi][k];
                        put(eid, f * t[0], f * t[1]);
                        let nx = -t[1] * e.h * f;
                        let ny = t[0] * e.h * f;
                        let dir_obj = &dirs[e.dir];
                        if let Some(lp) = dir_obj.line_piece {
                            let lp_s0 = pieces[lp].ends[0].spot;
                            let lp_s1 = pieces[lp].ends[1].spot;
                            let v = sub2(spots[lp_s1].p, spots[lp_s0].p);
                            let q = (v[0] * v[0] + v[1] * v[1]).max(1.0);
                            for (sp_idx, mul) in [(lp_s1, 1.0), (lp_s0, -1.0)] {
                                put(spots[sp_idx].ix, (-nx * v[1] * mul) / q, (-ny * v[1] * mul) / q);
                                put(spots[sp_idx].iy, (nx * v[0] * mul) / q, (ny * v[0] * mul) / q);
                            }
                        } else {
                            put(dir_obj.id, nx, ny);
                        }
                        let even = (hypot2(sub2(pp[3], pp[0])) / 3.0).max(0.2);
                        let k2 = 4.0 / (even * even);
                        own[eid as usize] += k2;
                        g[eid as usize] += k2 * (even - e.h);
                    }
                }

                let ll = id.len();
                let mut m_mat = vec![0.0f64; ll * ll];
                let mut jj = vec![0.0f64; ll];
                let count = if matcher.is_some() {
                    pieces[pi].n.max(2)
                } else {
                    pieces[pi].t.len()
                };
                for m_idx in 0..count {
                    let t = if matcher.is_some() {
                        (m_idx as f64 + 0.5) / count as f64
                    } else {
                        pieces[pi].t[m_idx]
                    };
                    let s_t = 1.0 - t;
                    let q = bez(pp[0], pp[1], pp[2], pp[3], t);
                    let dx = 3.0
                        * (s_t * s_t * (pp[1][0] - pp[0][0])
                            + 2.0 * s_t * t * (pp[2][0] - pp[1][0])
                            + t * t * (pp[3][0] - pp[2][0]));
                    let dy = 3.0
                        * (s_t * s_t * (pp[1][1] - pp[0][1])
                            + 2.0 * s_t * t * (pp[2][1] - pp[1][1])
                            + t * t * (pp[3][1] - pp[2][1]));
                    let len_d = (dx * dx + dy * dy).sqrt().max(1e-9);
                    let nx = -dy / len_d;
                    let ny = dx / len_d;
                    let r = if let Some(m) = matcher.as_deref() {
                        m.shift(q[0], q[1], nx, ny, c.left, c.right, c.d, c.d2)
                    } else {
                        let pt = pieces[pi].pts[pieces[pi].from + m_idx];
                        let ex = q[0] - pt[0];
                        let ey = q[1] - pt[1];
                        pieces[pi].t[m_idx] =
                            clamp_f64(t - (ex * dx + ey * dy) / (len_d * len_d), 0.0, 1.0);
                        ex * nx + ey * ny
                    };
                    let b0 = s_t * s_t * s_t;
                    let b1 = 3.0 * s_t * s_t * t;
                    let b2 = 3.0 * s_t * t * t;
                    let b3 = t * t * t;
                    let weight_mult = if matcher.is_some() {
                        pieces[pi].n as f64 / count as f64
                    } else {
                        1.0
                    };
                    let f = (each * weight_mult) / (1.0 + (r * r) / (16.0 * sig * sig));
                    for a in 0..ll {
                        let v = vv[a];
                        jj[a] = nx * (b0 * v[0] + b1 * v[2] + b2 * v[4] + b3 * v[6])
                            + ny * (b0 * v[1] + b1 * v[3] + b2 * v[5] + b3 * v[7]);
                    }
                    for a in 0..ll {
                        if id[a] >= 0 {
                            g[id[a] as usize] -= f * jj[a] * r;
                            for b in 0..ll {
                                m_mat[a * ll + b] += f * jj[a] * jj[b];
                            }
                        }
                    }
                }
                blocks.push((id, m_mat));
            }
        }

        for s in spots.iter() {
            if let Some(home) = s.home {
                let v = sub2(home, s.p);
                let len = hypot2(v).max(1.0);
                let pull = 100.0 * (1.0 - 0.4 / len).max(0.0);
                if s.ix >= 0 {
                    own[s.ix as usize] += pull;
                    g[s.ix as usize] += pull * v[0];
                }
                if s.iy >= 0 {
                    own[s.iy as usize] += pull;
                    g[s.iy as usize] += pull * v[1];
                }
            }
        }

        let x = descend(&blocks, &own, &g);
        for s in spots.iter_mut() {
            let dx = if s.ix < 0 { 0.0 } else { x[s.ix as usize] };
            let dy = if s.iy < 0 { 0.0 } else { x[s.iy as usize] };
            let k = (0.5 / hypot2([dx, dy]).max(1.0)).min(1.0);
            s.p = [
                clamp_f64(s.p[0] + dx * k, 0.0, w),
                clamp_f64(s.p[1] + dy * k, 0.0, h),
            ];
        }
        for &di in &free_dirs {
            let id = dirs[di].id;
            if id >= 0 {
                dirs[di].a += clamp_f64(x[id as usize], -0.3, 0.3);
            }
        }
        for &pi in &curve_pieces {
            let max_h = (0.85
                * hypot2(sub2(
                    spots[pieces[pi].ends[1].spot].p,
                    spots[pieces[pi].ends[0].spot].p,
                )))
            .max(0.1);
            for k in 0..2 {
                let eid = end_ids[pi][k];
                if eid >= 0 {
                    pieces[pi].ends[k].h = clamp_f64(pieces[pi].ends[k].h + x[eid as usize], 0.05, max_h);
                }
            }
        }
    }
}

fn fit_chains(
    chains: &mut [Chain],
    o: &TraceOptions,
    w: f64,
    h: f64,
    mut matcher: Option<&mut Matcher>,
) {
    let tol = lerp(1.6, 0.12, (o.nodes / 100.0).powf(0.7));
    let stray = if matcher.is_some() {
        stray_of(chains)
    } else {
        0.2
    };
    let sig = stray.hypot((tol / 5.0).hypot(o.smooth / 500.0)).max(1e-4);

    let mut spots: Vec<Spot> = Vec::new();
    let mut dirs: Vec<Dir> = Vec::new();
    let mut pieces: Vec<Piece> = Vec::new();
    let mut nodes: HashMap<usize, usize> = HashMap::new();

    let new_spot = |spots: &mut Vec<Spot>, p: [f64; 2], home: Option<[f64; 2]>| -> usize {
        let idx = spots.len();
        spots.push(Spot { p, home, ix: -1, iy: -1 });
        idx
    };
    let mut get_node = |spots: &mut Vec<Spot>, v: usize, p: [f64; 2]| -> usize {
        *nodes.entry(v).or_insert_with(|| {
            let idx = spots.len();
            spots.push(Spot {
                p,
                home: None,
                ix: -1,
                iy: -1,
            });
            idx
        })
    };

    struct Run {
        p: Vec<[f64; 2]>,
        a_knot: Option<Knot>,
        z_knot: Option<Knot>,
        a_spot: usize,
        z_spot: usize,
        is_loop: bool,
    }

    #[derive(Clone)]
    struct EndRef {
        c_idx: usize,
        is_start: bool,
        d: f64,
        t: [f64; 2],
    }

    let mut chain_runs: Vec<Vec<Run>> = (0..chains.len()).map(|_| Vec::new()).collect();
    let mut end_map: HashMap<usize, Vec<EndRef>> = HashMap::new();
    let mut end_tangents: HashMap<(usize, bool), [f64; 2]> = HashMap::new();

    for (ci, c) in chains.iter_mut().enumerate() {
        let p = &c.pts;
        if p.is_empty() {
            continue;
        }
        if c.fixed {
            c.ends = if c.closed {
                p.iter().map(|&q| new_spot(&mut spots, q, None)).collect()
            } else {
                vec![
                    get_node(&mut spots, c.a, p[0]),
                    get_node(&mut spots, c.b, p[p.len() - 1]),
                ]
            };
            continue;
        }
        let corners = if o.corners {
            find_corners(p, c.closed, sig)
        } else {
            Vec::new()
        };
        if c.closed && corners.is_empty() {
            let mut lp = p.clone();
            lp.push(p[0]);
            chain_runs[ci].push(Run {
                p: lp,
                a_knot: None,
                z_knot: None,
                a_spot: 0,
                z_spot: 0,
                is_loop: true,
            });
            continue;
        }
        let mut stops: Vec<(usize, bool, usize)> = corners
            .iter()
            .map(|k| (k.i, true, new_spot(&mut spots, k.at, Some(k.at))))
            .collect();
        if c.closed {
            let first = stops[0];
            stops.push((first.0 + p.len(), true, first.2));
        } else {
            let sa = get_node(&mut spots, c.a, p[0]);
            let sz = get_node(&mut spots, c.b, p[p.len() - 1]);
            stops.insert(0, (0, false, sa));
            stops.push((p.len() - 1, false, sz));
        }
        let mut runs = Vec::new();
        for k in 1..stops.len() {
            let (ai, ac, asp) = stops[k - 1];
            let (zi, zc, zsp) = stops[k];
            let mut part = Vec::with_capacity(zi - ai + 1);
            for idx in ai..=zi {
                part.push(p[idx % p.len()]);
            }
            part[0] = spots[asp].p;
            let last = part.len() - 1;
            part[last] = spots[zsp].p;
            runs.push(Run {
                a_knot: Some(Knot {
                    i: ai,
                    q: spots[asp].p,
                    t: None,
                    e: 0.0,
                    r: 0.0,
                    corner: ac,
                    skip: None,
                }),
                z_knot: Some(Knot {
                    i: zi,
                    q: spots[zsp].p,
                    t: None,
                    e: 0.0,
                    r: 0.0,
                    corner: zc,
                    skip: None,
                }),
                a_spot: asp,
                z_spot: zsp,
                p: part,
                is_loop: false,
            });
        }
        if !c.closed && !runs.is_empty() {
            // Start tangent
            let q = &runs[0].p;
            let m = (q.len() - 1).min(8);
            let t = unit2(sub2(q[m], q[2.min(m.saturating_sub(1))]));
            end_map.entry(c.a).or_default().push(EndRef {
                c_idx: ci,
                is_start: true,
                d: 1.0,
                t,
            });
            // End tangent
            let q_last = &runs[runs.len() - 1].p;
            let qr: Vec<[f64; 2]> = q_last.iter().rev().copied().collect();
            let mr = (qr.len() - 1).min(8);
            let tr = unit2(sub2(qr[mr], qr[2.min(mr.saturating_sub(1))]));
            end_map.entry(c.b).or_default().push(EndRef {
                c_idx: ci,
                is_start: false,
                d: -1.0,
                t: tr,
            });
        }
        chain_runs[ci] = runs;
    }

    let mut pairs: Vec<(EndRef, EndRef)> = Vec::new();
    for list in end_map.values() {
        let mut best = -0.9f64;
        let mut chosen: Option<(EndRef, EndRef)> = None;
        for i in 0..list.len() {
            for j in (i + 1)..list.len() {
                let d = dot2(list[i].t, list[j].t);
                if d < best {
                    best = d;
                    chosen = Some((list[i].clone(), list[j].clone()));
                }
            }
        }
        if let Some((e0, e1)) = chosen {
            let t = unit2(sub2(e0.t, e1.t));
            end_tangents.insert((e0.c_idx, e0.is_start), [t[0] * e0.d, t[1] * e0.d]);
            end_tangents.insert((e1.c_idx, e1.is_start), [-t[0] * e1.d, -t[1] * e1.d]);
            pairs.push((e0, e1));
        }
    }

    // Apply junction tangents to runs
    for (ci, runs) in chain_runs.iter_mut().enumerate() {
        if runs.is_empty() {
            continue;
        }
        if let Some(&t) = end_tangents.get(&(ci, true)) {
            if let Some(ref mut ak) = runs[0].a_knot {
                ak.t = Some(t);
            }
        }
        if let Some(&t) = end_tangents.get(&(ci, false)) {
            if let Some(ref mut zk) = runs.last_mut().unwrap().z_knot {
                zk.t = Some(t);
            }
        }
    }

    let join = |pa: usize,
                ea: usize,
                pb: usize,
                eb: usize,
                sign: f64,
                pieces: &mut [Piece],
                dirs: &mut Vec<Dir>| {
        if pieces[pa].line && pieces[pb].line {
            return;
        }
        if pieces[pa].line {
            let d = dirs.len();
            dirs.push(Dir {
                a: 0.0,
                line_piece: Some(pa),
                id: -1,
            });
            pieces[pb].ends[eb].dir = d;
            pieces[pb].ends[eb].sign = sign;
        } else if pieces[pb].line {
            let d = dirs.len();
            dirs.push(Dir {
                a: 0.0,
                line_piece: Some(pb),
                id: -1,
            });
            pieces[pa].ends[ea].dir = d;
            pieces[pa].ends[ea].sign = sign;
        } else {
            let d = pieces[pa].ends[ea].dir;
            let s = pieces[pa].ends[ea].sign * sign;
            pieces[pb].ends[eb].dir = d;
            pieces[pb].ends[eb].sign = s;
        }
    };

    for (ci, c) in chains.iter_mut().enumerate() {
        if c.fixed {
            continue;
        }
        c.pieces.clear();
        for r in &chain_runs[ci] {
            let from_len = c.pieces.len();
            let m = r.p.len().saturating_sub(1);
            let mut last_spot: Option<usize> = None;
            let steps = fit_run(&r.p, sig, r.a_knot.as_ref(), r.z_knot.as_ref(), r.is_loop);
            for st in steps {
                let first_sp = last_spot.unwrap_or_else(|| {
                    if r.is_loop {
                        new_spot(&mut spots, st.a_q, None)
                    } else {
                        r.a_spot
                    }
                });
                let next_sp = if st.j < m {
                    new_spot(&mut spots, st.z_q, None)
                } else if r.is_loop {
                    c.pieces
                        .get(from_len)
                        .map(|&pi| pieces[pi].ends[0].spot)
                        .unwrap_or(first_sp)
                } else {
                    r.z_spot
                };
                let (e0, e1, is_line) = if let (Some(b), Some(c_pt)) = (st.b, st.c) {
                    let v0 = sub2(b, st.a_q);
                    let v1 = sub2(st.z_q, c_pt);
                    let d0 = dirs.len();
                    dirs.push(Dir {
                        a: v0[1].atan2(v0[0]),
                        line_piece: None,
                        id: -1,
                    });
                    let d1 = dirs.len();
                    dirs.push(Dir {
                        a: v1[1].atan2(v1[0]),
                        line_piece: None,
                        id: -1,
                    });
                    (
                        PieceEnd {
                            spot: first_sp,
                            dir: d0,
                            sign: 1.0,
                            h: hypot2(v0).max(0.05),
                        },
                        PieceEnd {
                            spot: next_sp,
                            dir: d1,
                            sign: 1.0,
                            h: hypot2(v1).max(0.05),
                        },
                        false,
                    )
                } else {
                    (
                        PieceEnd {
                            spot: first_sp,
                            dir: 0,
                            sign: 1.0,
                            h: 0.0,
                        },
                        PieceEnd {
                            spot: next_sp,
                            dir: 0,
                            sign: 1.0,
                            h: 0.0,
                        },
                        true,
                    )
                };
                let from_idx = st.i.max(if r.is_loop {
                    0
                } else {
                    r.a_knot.as_ref().and_then(|k| k.skip).unwrap_or(0)
                });
                let to_idx = st.j.min(if r.is_loop {
                    m
                } else {
                    r.z_knot.as_ref().and_then(|k| k.skip).unwrap_or(m)
                });
                let seg_n = (st.j - st.i).max(1);
                let mut t_arr = Vec::new();
                if to_idx >= from_idx {
                    for idx in from_idx..=to_idx {
                        t_arr.push((idx as f64 - st.i as f64) / seg_n as f64);
                    }
                }
                let pi = pieces.len();
                pieces.push(Piece {
                    line: is_line,
                    n: st.j - st.i,
                    pts: r.p.clone(),
                    from: from_idx,
                    t: t_arr,
                    ends: [e0, e1],
                });
                if last_spot.is_some() {
                    let prev_pi = *c.pieces.last().unwrap();
                    join(prev_pi, 1, pi, 0, 1.0, &mut pieces, &mut dirs);
                }
                c.pieces.push(pi);
                last_spot = Some(next_sp);
            }
            if r.is_loop && c.pieces.len() > from_len {
                let last_pi = *c.pieces.last().unwrap();
                let first_pi = c.pieces[from_len];
                join(last_pi, 1, first_pi, 0, 1.0, &mut pieces, &mut dirs);
            }
        }
    }

    for (e0, e1) in pairs {
        let p0 = if e0.d > 0.0 {
            chains[e0.c_idx].pieces.first().copied()
        } else {
            chains[e0.c_idx].pieces.last().copied()
        };
        let p1 = if e1.d > 0.0 {
            chains[e1.c_idx].pieces.first().copied()
        } else {
            chains[e1.c_idx].pieces.last().copied()
        };
        if let (Some(pa), Some(pb)) = (p0, p1) {
            let ea = if e0.d > 0.0 { 0 } else { 1 };
            let eb = if e1.d > 0.0 { 0 } else { 1 };
            join(pa, ea, pb, eb, -e0.d * e1.d, &mut pieces, &mut dirs);
        }
    }

    settle(chains, &mut spots, &mut dirs, &mut pieces, sig, w, h, 6, None);
    if let Some(m) = matcher.as_deref_mut() {
        settle(
            chains,
            &mut spots,
            &mut dirs,
            &mut pieces,
            sig,
            w,
            h,
            4,
            Some(m),
        );
    }

    for c in chains.iter_mut() {
        if c.fixed {
            if !c.ends.is_empty() {
                c.start = spots[c.ends[0]].p;
                c.segs = c.ends[1..].iter().map(|&si| spots[si].p.to_vec()).collect();
            }
        } else if !c.pieces.is_empty() {
            c.start = spots[pieces[c.pieces[0]].ends[0].spot].p;
            c.segs = c
                .pieces
                .iter()
                .map(|&pi| {
                    let pp = control_pts(&pieces[pi], &dirs, &pieces, &spots);
                    if pieces[pi].line {
                        vec![pp[3][0], pp[3][1]]
                    } else {
                        vec![pp[1][0], pp[1][1], pp[2][0], pp[2][1], pp[3][0], pp[3][1]]
                    }
                })
                .collect();
        }
    }
}

fn reversed(start: [f64; 2], segs: &[Vec<f64>]) -> ([f64; 2], Vec<Vec<f64>>) {
    let mut pts = Vec::with_capacity(segs.len() + 1);
    pts.push(start);
    for s in segs {
        pts.push([s[s.len() - 2], s[s.len() - 1]]);
    }
    let mut rev_segs = Vec::with_capacity(segs.len());
    for i in (0..segs.len()).rev() {
        let s = &segs[i];
        let e = pts[i];
        if s.len() == 2 {
            rev_segs.push(vec![e[0], e[1]]);
        } else {
            rev_segs.push(vec![s[2], s[3], s[0], s[1], e[0], e[1]]);
        }
    }
    (*pts.last().unwrap(), rev_segs)
}

fn loop_area(start: [f64; 2], segs: &[Vec<f64>]) -> f64 {
    let mut s = 0.0;
    let mut p = start;
    for g in segs {
        if g.len() == 6 {
            let a = p;
            for k in 1..8 {
                let q = bez(a, [g[0], g[1]], [g[2], g[3]], [g[4], g[5]], k as f64 / 8.0);
                s += p[0] * q[1] - q[0] * p[1];
                p = q;
            }
        }
        let q = [g[g.len() - 2], g[g.len() - 1]];
        s += p[0] * q[1] - q[0] * p[1];
        p = q;
    }
    s += p[0] * start[1] - start[0] * p[1];
    s / 2.0
}

#[derive(Clone)]
struct HalfEdge {
    start: [f64; 2],
    segs: Vec<Vec<f64>>,
    a: usize,
    b: usize,
    closed: bool,
    other: i32,
}

fn assemble(
    chains: &[Chain],
    w: f64,
    h: f64,
    lab: &[i32],
    colors: &[Vec<u8>],
    first: &[usize],
) -> VectorResult {
    let n = first.len();
    let mut halves: Vec<Vec<HalfEdge>> = vec![Vec::new(); n];
    let mut next: Vec<HashSet<usize>> = vec![HashSet::new(); n];
    for c in chains {
        if c.left >= 0 && c.right >= 0 {
            next[c.left as usize].insert(c.right as usize);
            next[c.right as usize].insert(c.left as usize);
        }
        if c.left >= 0 {
            halves[c.left as usize].push(HalfEdge {
                start: c.start,
                segs: c.segs.clone(),
                a: c.a,
                b: c.b,
                closed: c.closed,
                other: c.right,
            });
        }
        if c.right >= 0 {
            let (rs, rsegs) = reversed(c.start, &c.segs);
            halves[c.right as usize].push(HalfEdge {
                start: rs,
                segs: rsegs,
                a: c.b,
                b: c.a,
                closed: c.closed,
                other: c.left,
            });
        }
    }

    let is_clear = |c: usize| color_alpha(&colors[lab[first[c]] as usize]) == 0;
    let covered = |self_c: usize, start_c: usize| -> bool {
        let mut seen = HashSet::new();
        seen.insert(self_c);
        seen.insert(start_c);
        let mut stack = vec![start_c];
        while let Some(c) = stack.pop() {
            if is_clear(c) {
                return false;
            }
            for &k in &next[c] {
                if seen.insert(k) {
                    stack.push(k);
                }
            }
        }
        true
    };

    let mut shapes = Vec::new();
    let mut nodes = 0usize;
    for c in 0..n {
        if is_clear(c) {
            continue;
        }
        struct RawLoop {
            start: [f64; 2],
            segs: Vec<Vec<f64>>,
            other: i32,
            area: f64,
        }
        let mut loops: Vec<RawLoop> = Vec::new();
        let mut open: Vec<&HalfEdge> = Vec::new();
        let mut from_map: HashMap<usize, usize> = HashMap::new();
        for k in &halves[c] {
            if k.closed {
                loops.push(RawLoop {
                    start: k.start,
                    segs: k.segs.clone(),
                    other: k.other,
                    area: 0.0,
                });
            } else {
                let idx = open.len();
                open.push(k);
                from_map.insert(k.a, idx);
            }
        }
        let mut used = vec![false; open.len()];
        for (&_, &start_idx) in &from_map {
            if used[start_idx] {
                continue;
            }
            let mut lp = RawLoop {
                start: open[start_idx].start,
                segs: Vec::new(),
                other: open[start_idx].other,
                area: 0.0,
            };
            let mut cur = Some(start_idx);
            while let Some(ci) = cur {
                if used[ci] {
                    break;
                }
                used[ci] = true;
                lp.segs.extend(open[ci].segs.iter().cloned());
                cur = from_map.get(&open[ci].b).copied();
            }
            loops.push(lp);
        }
        for l in &mut loops {
            l.area = loop_area(l.start, &l.segs).abs();
            nodes += l.segs.len();
        }
        loops.sort_by(|a, b| b.area.partial_cmp(&a.area).unwrap_or(std::cmp::Ordering::Equal));
        if loops.is_empty() || loops[0].area < 1e-3 {
            continue;
        }
        let col = &colors[lab[first[c]] as usize];
        let area = loops[0].area;
        let out_loops: Vec<VectorLoop> = loops
            .into_iter()
            .enumerate()
            .map(|(i, l)| VectorLoop {
                start: l.start,
                segs: l.segs,
                solid: i > 0 && l.other >= 0 && covered(c, l.other as usize),
            })
            .collect();
        shapes.push(Shape {
            color: [col[0], col[1], col[2]],
            area,
            loops: out_loops,
        });
    }
    shapes.sort_by(|a, b| b.area.partial_cmp(&a.area).unwrap_or(std::cmp::Ordering::Equal));
    VectorResult {
        w,
        h,
        shapes,
        nodes,
    }
}

/// Traces segmented regions into shared-boundary Bezier vector shapes.
pub fn trace(
    src: &[u8],
    seg: &SegmentData,
    o: &TraceOptions,
    progress: Option<&ProgressCallback>,
    cancel: Option<&CancelFlag>,
) -> Option<VectorResult> {
    let real_src = seg.px.as_deref().unwrap_or(src);
    emit_progress(progress, "paths", None);
    let w = seg.w;
    let h = seg.h;
    let s = seg.s.max(1);
    let px = if o.alpha == "flat" {
        flatten(real_src, o.background)
    } else {
        real_src.to_vec()
    };

    let comps = components(&seg.lab, w, h);
    let at = |x: isize, y: isize| -> i32 {
        if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
            -1
        } else {
            comps.comp[y as usize * w + x as usize]
        }
    };
    let ww = w + 1;
    let has_edge = |x: usize, y: usize, d: usize| -> bool {
        let xi = x as isize;
        let yi = y as isize;
        match d {
            0 => at(xi, yi - 1) != at(xi, yi),
            2 => at(xi - 1, yi - 1) != at(xi - 1, yi),
            1 => at(xi - 1, yi) != at(xi, yi),
            _ => at(xi - 1, yi - 1) != at(xi, yi - 1),
        }
    };
    let join_at = |x: usize, y: usize| -> u8 {
        if x > 0 && y > 0 && x < w && y < h {
            comps.joins[y * w + x]
        } else {
            0
        }
    };
    let is_node = |x: usize, y: usize| -> bool {
        if (x == 0 || x == w) && (y == 0 || y == h) {
            return true;
        }
        let mut n = 0;
        for d in 0..4 {
            if has_edge(x, y, d) {
                n += 1;
            }
        }
        n == 3 || (n == 4 && join_at(x, y) == 0)
    };

    let cross = |p: usize, q: usize| -> f64 {
        if let Some(ref sure) = seg.sure {
            return 0.5 + (sure[p] as f64 - sure[q] as f64) / 510.0;
        }
        if !o.aa {
            return 0.5;
        }
        let aa = &seg.colors[seg.lab[p] as usize];
        let bb = &seg.colors[seg.lab[q] as usize];
        let mut len = 0.0;
        let mut tp = 0.0;
        let mut tq = 0.0;
        for k in 0..4 {
            let a = if color_alpha(aa) != 0 {
                aa.get(k).copied().unwrap_or(255) as f64
            } else {
                0.0
            };
            let b = if color_alpha(bb) != 0 {
                bb.get(k).copied().unwrap_or(255) as f64
            } else {
                0.0
            };
            let e = b - a;
            let meas = |i: usize| -> f64 {
                if k == 3 {
                    px[i * 4 + 3] as f64
                } else {
                    (px[i * 4 + k] as f64 * px[i * 4 + 3] as f64) / 255.0
                }
            };
            len += e * e;
            tp += (meas(p) - a) * e;
            tq += (meas(q) - a) * e;
        }
        if len < 100.0 {
            return 0.5;
        }
        tp = clamp_f64(tp / len, 0.0, 1.0);
        tq = clamp_f64(tq / len, 0.0, 1.0);
        if tp < 0.5 && tq >= 0.5 {
            (0.5 - tp) / (tq - tp)
        } else {
            0.5
        }
    };

    let mut seen_h = vec![0u8; ww * (h + 1)];
    let mut seen_v = vec![0u8; ww * (h + 1)];
    let edge_idx = |x: usize, y: usize, d: usize| -> usize {
        let ey = if d == 3 { y - 1 } else { y };
        let ex = if d == 2 { x - 1 } else { x };
        ey * ww + ex
    };

    let mut chains = Vec::new();
    let walk = |sx: usize,
                sy: usize,
                mut d: usize,
                closed: bool,
                seen_h: &mut [u8],
                seen_v: &mut [u8],
                chains: &mut Vec<Chain>| {
        let mut x = sx;
        let mut y = sy;
        let mut pts = Vec::new();
        let mut left = -1i32;
        let mut right = -1i32;
        loop {
            let k = edge_idx(x, y, d);
            let seen = if d & 1 != 0 { &mut *seen_v } else { &mut *seen_h };
            if seen[k] != 0 {
                break;
            }
            seen[k] = 1;
            if d & 1 != 0 {
                let ey = if d == 1 { y } else { y - 1 };
                let l = at(x as isize - 1, ey as isize);
                let r = at(x as isize, ey as isize);
                if d == 1 {
                    left = r;
                    right = l;
                } else {
                    left = l;
                    right = r;
                }
                let px_x = if l < 0 || r < 0 {
                    x as f64
                } else {
                    x as f64 - 0.5 + cross(ey * w + x - 1, ey * w + x)
                };
                pts.push([px_x, ey as f64 + 0.5]);
            } else {
                let ex = if d == 0 { x } else { x - 1 };
                let u = at(ex as isize, y as isize - 1);
                let b = at(ex as isize, y as isize);
                if d == 0 {
                    left = u;
                    right = b;
                } else {
                    left = b;
                    right = u;
                }
                let px_y = if u < 0 || b < 0 {
                    y as f64
                } else {
                    y as f64 - 0.5 + cross((y - 1) * w + ex, y * w + ex)
                };
                pts.push([ex as f64 + 0.5, px_y]);
            }
            x = (x as isize + DX[d]) as usize;
            y = (y as isize + DY[d]) as usize;
            if if closed {
                x == sx && y == sy && join_at(x, y) == 0
            } else {
                is_node(x, y)
            } {
                break;
            }
            let back = (d + 2) & 3;
            let j = join_at(x, y);
            if j != 0 {
                d = pair_dir(j, back);
            } else {
                for next_d in 0..4 {
                    if next_d != back && has_edge(x, y, next_d) {
                        d = next_d;
                        break;
                    }
                }
            }
        }
        if !pts.is_empty() {
            chains.push(Chain {
                left,
                right,
                closed,
                fixed: false,
                pts,
                home: Vec::new(),
                a: sy * ww + sx,
                b: y * ww + x,
                d: [0.0; 4],
                d2: 0.0,
                ends: Vec::new(),
                pieces: Vec::new(),
                start: [0.0; 2],
                segs: Vec::new(),
            });
        }
    };

    for y in 0..=h {
        for x in 0..=w {
            if is_node(x, y) {
                for d in 0..4 {
                    if has_edge(x, y, d) {
                        let k = edge_idx(x, y, d);
                        let is_seen = if d & 1 != 0 { seen_v[k] } else { seen_h[k] };
                        if is_seen == 0 {
                            walk(x, y, d, false, &mut seen_h, &mut seen_v, &mut chains);
                        }
                    }
                }
            }
        }
    }
    for y in 0..=h {
        for x in 0..w {
            if seen_h[y * ww + x] == 0 && has_edge(x, y, 0) {
                walk(x, y, 0, true, &mut seen_h, &mut seen_v, &mut chains);
            }
        }
    }

    if is_cancelled(cancel) {
        return None;
    }

    if !o.aa && seg.sure.is_none() {
        for c in &mut chains {
            if c.left >= 0 && c.right >= 0 {
                c.pts = destair(std::mem::take(&mut c.pts), c.closed);
            }
        }
    }
    place_nodes(&mut chains, w, h, ww);

    emit_progress(progress, "curves", None);
    let sf = s as f64;
    if s > 1 {
        for c in &mut chains {
            for p in &mut c.pts {
                p[0] /= sf;
                p[1] /= sf;
            }
        }
    }
    for c in &mut chains {
        c.fixed = c.left < 0 || c.right < 0;
        if !c.fixed {
            let base = if seg.sure.is_some() {
                relax(&c.pts, c.closed, 2)
            } else {
                c.pts.clone()
            };
            c.pts = resample(&base, c.closed, GAP);
        }
    }

    let mut chosen_matcher: Option<Matcher> = None;
    if seg.sure.is_some() {
        let home: Vec<Vec<[f64; 2]>> = chains.iter().map(|c| c.pts.clone()).collect();
        let modes: Vec<bool> = if o.image_type == "photo" {
            vec![false]
        } else {
            vec![false, true]
        };
        let mut ways: Vec<(Matcher, Vec<Vec<[f64; 2]>>, Vec<([f64; 4], f64)>, f64)> = Vec::new();
        for linear in modes {
            let mut m = Matcher::new(
                &mut chains,
                &seg.colors,
                &seg.lab,
                &comps.first,
                &px,
                w,
                s,
                seg.sigma,
                h / s,
                o,
                linear,
            );
            m.comp = comps.comp.clone();
            for (c, hp) in chains.iter_mut().zip(&home) {
                c.pts = hp.clone();
            }
            polish(&mut chains, &mut m, w as f64 / sf, h as f64 / sf, o);
            let miss = m.miss(&chains);
            let pts_snap = chains.iter().map(|c| c.pts.clone()).collect();
            let d_snap = chains.iter().map(|c| (c.d, c.d2)).collect();
            ways.push((m, pts_snap, d_snap, miss));
        }
        let pick_idx = if ways.len() > 1 && ways[1].3 < ways[0].3 * 0.15 {
            1
        } else {
            0
        };
        let (m, pts_snap, d_snap, _) = ways.swap_remove(pick_idx);
        for ((c, p), (d, d2)) in chains.iter_mut().zip(pts_snap).zip(d_snap) {
            c.pts = p;
            c.d = d;
            c.d2 = d2;
        }
        chosen_matcher = Some(m);
    }

    if is_cancelled(cancel) {
        return None;
    }

    fit_chains(
        &mut chains,
        o,
        w as f64 / sf,
        h as f64 / sf,
        chosen_matcher.as_mut(),
    );

    if let Some([fw, fh]) = seg.full {
        let kx = (fw * s) as f64 / w as f64;
        let ky = (fh * s) as f64 / h as f64;
        for c in &mut chains {
            c.start[0] *= kx;
            c.start[1] *= ky;
            for seg_v in &mut c.segs {
                for (idx, val) in seg_v.iter_mut().enumerate() {
                    *val *= if idx & 1 != 0 { ky } else { kx };
                }
            }
        }
        Some(assemble(
            &chains,
            fw as f64,
            fh as f64,
            &seg.lab,
            &seg.colors,
            &comps.first,
        ))
    } else {
        Some(assemble(
            &chains,
            w as f64 / sf,
            h as f64 / sf,
            &seg.lab,
            &seg.colors,
            &comps.first,
        ))
    }
}
