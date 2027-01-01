// Geometry of editable objects. A loop is { start: [x, y], segs: [[x, y] | [x1, y1, x2, y2, x, y]] }, filled even-odd.
import { flattenLoop } from './export.js';

/* ---------- matrices: [a, b, c, d, e, f], as in SVG ---------- */

export const apply = (m, x, y) => [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
export const times = (m, n) => [m[0] * n[0] + m[2] * n[1], m[1] * n[0] + m[3] * n[1], m[0] * n[2] + m[2] * n[3], m[1] * n[2] + m[3] * n[3], ...apply(m, n[4], n[5])];
export const move = (x, y) => [1, 0, 0, 1, x, y];
export const scale = (x, y, cx = 0, cy = 0) => [x, 0, 0, y, cx - x * cx, cy - y * cy];
export const rotate = (deg, cx, cy) => { const a = (deg * Math.PI) / 180, c = Math.cos(a), s = Math.sin(a); return [c, s, -s, c, cx - c * cx + s * cy, cy - s * cx - c * cy]; };
export const mapLoops = (loops, m) => loops.map((l) => ({
  start: apply(m, ...l.start),
  segs: l.segs.map((s) => { const o = []; for (let i = 0; i < s.length; i += 2) o.push(...apply(m, s[i], s[i + 1])); return o; }),
}));

/* ---------- curves ---------- */

const mix = (a, b, t) => a + (b - a) * t;
export function curves(loop) { // every side as a cubic [x0, y0, x1, y1, x2, y2, x3, y3], the closing one included
  const out = [];
  let [x, y] = loop.start;
  const line = (u, v) => { const c = [x, y, mix(x, u, 1 / 3), mix(y, v, 1 / 3), mix(x, u, 2 / 3), mix(y, v, 2 / 3), u, v]; c.line = true; return c; };
  for (const s of [...loop.segs, loop.start]) {
    const [u, v] = s.slice(-2);
    if (s.length === 6) out.push([x, y, ...s]);
    else if (Math.hypot(u - x, v - y) > 1e-9) out.push(line(u, v));
    x = u; y = v;
  }
  return out;
}
export function split(c, t) {
  const p = (i, j) => [mix(i[0], j[0], t), mix(i[1], j[1], t)], [a, b, d, e] = [[c[0], c[1]], [c[2], c[3]], [c[4], c[5]], [c[6], c[7]]];
  const ab = p(a, b), bd = p(b, d), de = p(d, e), l = p(ab, bd), r = p(bd, de), m = p(l, r);
  const out = [[...a, ...ab, ...l, ...m], [...m, ...r, ...de, ...e]];
  if (c.line) out[0].line = out[1].line = true;
  return out;
}
export const pointAt = (c, t) => { const s = 1 - t, A = s * s * s, B = 3 * s * s * t, C = 3 * s * t * t, D = t * t * t; return [A * c[0] + B * c[2] + C * c[4] + D * c[6], A * c[1] + B * c[3] + C * c[5] + D * c[7]]; };

const boxes = new WeakMap();
export function bounds(loops) { // exact: [x0, y0, x1, y1]
  if (boxes.has(loops)) return boxes.get(loops);
  const b = [Infinity, Infinity, -Infinity, -Infinity];
  const add = ([x, y]) => { b[0] = Math.min(b[0], x); b[1] = Math.min(b[1], y); b[2] = Math.max(b[2], x); b[3] = Math.max(b[3], y); };
  for (const l of loops) {
    add(l.start);
    for (const c of curves(l)) {
      add([c[6], c[7]]);
      if (!c.line) for (const k of [0, 1]) { // where the curve turns back
        const p = c[k + 2] - c[k], q = c[k + 4] - c[k + 2], r = c[k + 6] - c[k + 4], A = p - 2 * q + r, B = q - p, D = B * B - A * p;
        const ts = Math.abs(A) < 1e-9 ? [-p / (2 * B)] : D < 0 ? [] : [(-B + Math.sqrt(D)) / A, (-B - Math.sqrt(D)) / A];
        for (const t of ts) if (t > 0 && t < 1) add(pointAt(c, t));
      }
    }
  }
  boxes.set(loops, b);
  return b;
}
export const union = (list) => list.reduce((a, b) => [Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.max(a[2], b[2]), Math.max(a[3], b[3])], [Infinity, Infinity, -Infinity, -Infinity]);

const crossings = (poly, x, y) => { if (poly.box && (y < poly.box[1] || y > poly.box[3] || x > poly.box[2])) return 0; let n = 0; for (let i = 0, j = poly.length - 1; i < poly.length; j = i++) { const [a, b] = poly[i], [c, d] = poly[j]; if ((b > y) !== (d > y) && x < ((c - a) * (y - b)) / (d - b) + a) n++; } return n; };
export const inside = (polys, x, y) => polys.reduce((n, p) => n + crossings(p, x, y), 0) % 2 === 1;

/* ---------- ready-made shapes, in a unit square ---------- */

const poly = (pts) => [{ start: pts[0], segs: [...pts.slice(1), pts[0]].map((p) => [...p]) }];
const K = 0.5 * (1 - 0.5522847);
export const SHAPES = {
  rect: () => poly([[0, 0], [1, 0], [1, 1], [0, 1]]),
  ellipse: () => [{ start: [0.5, 0], segs: [[1 - K, 0, 1, K, 1, 0.5], [1, 1 - K, 1 - K, 1, 0.5, 1], [K, 1, 0, 1 - K, 0, 0.5], [0, K, K, 0, 0.5, 0]] }],
  triangle: () => poly([[0.5, 0], [1, 1], [0, 1]]),
  star: () => {
    const p = Array.from({ length: 10 }, (_, i) => { const a = (i * Math.PI) / 5, r = i % 2 ? 0.381966 : 1; return [r * Math.sin(a), -r * Math.cos(a)]; });
    const [x0, y0, x1, y1] = bounds(poly(p));
    return poly(p.map(([x, y]) => [(x - x0) / (x1 - x0), (y - y0) / (y1 - y0)]));
  },
};

/* ---------- anchor points ---------- */

// { p, a, b }: the point, the handle before it and the one after it (null = straight side).
export function toNodes(loop) {
  const cs = curves(loop);
  return cs.map((c, i) => { const q = cs[(i + cs.length - 1) % cs.length]; return { p: [c[0], c[1]], a: q.line ? null : [q[4], q[5]], b: c.line ? null : [c[2], c[3]] }; });
}
export const fromNodes = (nodes) => ({
  start: [...nodes[0].p],
  segs: nodes.map((n, i) => { const m = nodes[(i + 1) % nodes.length]; return n.b || m.a ? [...(n.b || n.p), ...(m.a || m.p), ...m.p] : [...m.p]; }),
});

/* ---------- boolean operations ---------- */

const box = (c) => [Math.min(c[0], c[2], c[4], c[6]), Math.min(c[1], c[3], c[5], c[7]), Math.max(c[0], c[2], c[4], c[6]), Math.max(c[1], c[3], c[5], c[7])];
const apart = (a, b, e = 1e-6) => a[2] < b[0] - e || b[2] < a[0] - e || a[3] < b[1] - e || b[3] < a[1] - e;

// Parameters [t, u] where two sides meet.
function meet(a, b) {
  const out = [];
  if (a.line && b.line) {
    const dx = a[6] - a[0], dy = a[7] - a[1], ex = b[6] - b[0], ey = b[7] - b[1], den = dx * ey - dy * ex, la = Math.hypot(dx, dy), lb = Math.hypot(ex, ey);
    const on = (x, y) => ((x - a[0]) * dx + (y - a[1]) * dy) / (la * la), off = (x, y) => Math.abs((x - a[0]) * dy - (y - a[1]) * dx) / la;
    if (Math.abs(den) < 1e-9 * la * lb) { // parallel: they may overlap
      if (off(b[0], b[1]) > 1e-3) return out;
      const back = (x, y) => ((x - b[0]) * ex + (y - b[1]) * ey) / (lb * lb);
      out.push([on(b[0], b[1]), 0], [on(b[6], b[7]), 1], [0, back(a[0], a[1])], [1, back(a[6], a[7])]);
    } else out.push([((b[0] - a[0]) * ey - (b[1] - a[1]) * ex) / den, ((b[0] - a[0]) * dy - (b[1] - a[1]) * dx) / den]);
    return out.filter(([t, u]) => t > -1e-6 && t < 1 + 1e-6 && u > -1e-6 && u < 1 + 1e-6);
  }
  if (a.every((v, k) => Math.abs(v - b[k]) < 1e-3) || a.every((v, k) => Math.abs(v - b[(6 - (k & 6)) + (k & 1)]) < 1e-3)) return out; // the same side, as neighbours have
  const add = (t, u) => { if (t > -1e-6 && t < 1 + 1e-6 && u > -1e-6 && u < 1 + 1e-6 && !out.some(([v, w]) => Math.abs(v - t) < 1e-3 && Math.abs(w - u) < 1e-3)) out.push([t, u]); };
  // Halve both until they are practically straight, cross those lines, then polish the crossing on the curves.
  const dig = (p, t0, t1, q, u0, u1) => {
    if (apart(box(p), box(q), 0.01)) return;
    const bp = bend(p), bq = bend(q);
    if (bp > 0.01 && bp >= bq) { const [l, r] = split(p, 0.5), m = (t0 + t1) / 2; dig(l, t0, m, q, u0, u1); dig(r, m, t1, q, u0, u1); return; }
    if (bq > 0.01) { const [l, r] = split(q, 0.5), m = (u0 + u1) / 2; dig(p, t0, t1, l, u0, m); dig(p, t0, t1, r, m, u1); return; }
    const dx = p[6] - p[0], dy = p[7] - p[1], ex = q[6] - q[0], ey = q[7] - q[1], den = dx * ey - dy * ex;
    if (Math.abs(den) < 1e-6 * Math.hypot(dx, dy) * Math.hypot(ex, ey)) return;
    const s = ((q[0] - p[0]) * ey - (q[1] - p[1]) * ex) / den, v = ((q[0] - p[0]) * dy - (q[1] - p[1]) * dx) / den;
    if (s < -0.05 || s > 1.05 || v < -0.05 || v > 1.05) return;
    let t = mix(t0, t1, s), u = mix(u0, u1, v);
    for (let k = 0; k < 5; k++) {
      const [x, y] = pointAt(a, t), [z, w] = pointAt(b, u), [fx, fy] = slope(a, t), [gx, gy] = slope(b, u), d = fy * gx - fx * gy;
      if (Math.abs(d) < 1e-9) break;
      t += ((x - z) * gy - (y - w) * gx) / d; u += ((x - z) * fy - (y - w) * fx) / d;
    }
    if (Math.abs(t - mix(t0, t1, s)) < 0.05 && dist2(pointAt(a, t), pointAt(b, u)) < 1e-6) add(clip(t), clip(u));
  };
  dig(a, 0, 1, b, 0, 1);
  // An end of one lying on the other: they touch there or start to run together.
  for (const [t, x, y] of [[0, a[0], a[1]], [1, a[6], a[7]]]) { const u = closest(b, x, y); if (u >= 0) add(t, u); }
  for (const [u, x, y] of [[0, b[0], b[1]], [1, b[6], b[7]]]) { const t = closest(a, x, y); if (t >= 0) add(t, u); }
  return out;
}
const clip = (t) => (Math.abs(t) < 1e-5 ? 0 : Math.abs(t - 1) < 1e-5 ? 1 : t), dist2 = (p, q) => (p[0] - q[0]) ** 2 + (p[1] - q[1]) ** 2;
const bend = (c) => (c.line ? 0 : Math.max(Math.abs(3 * c[2] - 2 * c[0] - c[6]), Math.abs(3 * c[3] - 2 * c[1] - c[7]), Math.abs(3 * c[4] - c[0] - 2 * c[6]), Math.abs(3 * c[5] - c[1] - 2 * c[7])) / 3); // distance from an evenly travelled straight line
const slope = (c, t) => { const s = 1 - t, A = 3 * s * s, B = 6 * s * t, C = 3 * t * t; return [0, 1].map((k) => A * (c[k + 2] - c[k]) + B * (c[k + 4] - c[k + 2]) + C * (c[k + 6] - c[k + 4])); };
function closest(c, x, y) { // where the side passes through a point, or -1
  const b = box(c);
  if (x < b[0] - 0.01 || y < b[1] - 0.01 || x > b[2] + 0.01 || y > b[3] + 0.01) return -1;
  let t = 0, best = Infinity;
  for (let k = 0; k <= 16; k++) { const d = dist2(pointAt(c, k / 16), [x, y]); if (d < best) { best = d; t = k / 16; } }
  for (let h = 1 / 32; h > 1e-7; h /= 2) for (const v of [t - h, t + h]) if (v >= 0 && v <= 1) { const d = dist2(pointAt(c, v), [x, y]); if (d < best) { best = d; t = v; } }
  return best < 25e-6 ? clip(t) : -1;
}

const flat = (loops) => loops.map((l) => { const p = flattenLoop(l, 24); p.box = bounds([l]); return p; });
const area = (p) => p.reduce((t, [x, y], i) => { const [u, v] = p[(i + 1) % p.length]; return t + x * v - u * y; }, 0) / 2;
const turned = (c) => { const r = [c[6], c[7], c[4], c[5], c[2], c[3], c[0], c[1]]; if (c.line) r.line = true; return r; };

// kind: 'union' | 'subtract' (A minus B) | 'intersect' | 'exclude'
// shortcut: loops of one object must not cross each other or themselves (a pen path drawn across itself may); resolve those first if it matters.
export function combine(A, B, kind) {
  const polys = [flat(A), flat(B)], near = new Map(), CELL = 0.02;
  const id = (x, y) => { // points closer than CELL / 2 are one point
    const cx = Math.floor(x / CELL), cy = Math.floor(y / CELL);
    for (let i = -1; i < 2; i++) for (let j = -1; j < 2; j++) for (const p of near.get(`${cx + i},${cy + j}`) || []) if (Math.hypot(p[0] - x, p[1] - y) < CELL / 2) return p;
    const p = [x, y], k = `${cx},${cy}`;
    near.has(k) ? near.get(k).push(p) : near.set(k, [p]);
    return p;
  };
  // Turn every loop so that the filled side is always on the same hand.
  const sides = [A, B].map((loops, s) => loops.flatMap((l, i) => {
    const cs = curves(l);
    if (!cs.length) return [];
    const [x, y] = pointAt(cs[0], 0.5), hole = polys[s].filter((p, j) => j !== i && crossings(p, x, y) % 2).length % 2 === 1;
    return (area(polys[s][i]) > 0) === hole ? cs.map(turned).reverse() : cs;
  }));
  const cuts = sides.map((cs) => cs.map(() => [])), hulls = sides.map((cs) => cs.map(box));
  sides[0].forEach((a, i) => sides[1].forEach((b, j) => {
    if (apart(hulls[0][i], hulls[1][j])) return;
    for (const [t, u] of meet(a, b)) { cuts[0][i].push(t); cuts[1][j].push(u); }
  }));
  const pieces = sides.map((cs, s) => cs.flatMap((c, i) => {
    const out = [];
    let rest = c, from = 0;
    for (const t of cuts[s][i].sort((p, q) => p - q)) {
      if (t - from < 1e-7 || t > 1 - 1e-7) continue;
      const [l, r] = split(rest, (t - from) / (1 - from));
      out.push(l); rest = r; from = t;
    }
    out.push(rest);
    return out.map((q) => ({ c: q, from: id(q[0], q[1]), to: id(q[6], q[7]), mid: pointAt(q, 0.5) })).filter((q) => q.from !== q.to || Math.hypot(q.mid[0] - q.from[0], q.mid[1] - q.from[1]) > CELL);
  }));
  const at = new Map();
  for (const q of pieces[1]) at.has(q.from) ? at.get(q.from).push(q) : at.set(q.from, [q]);
  const twin = (q, from, to) => (at.get(from) || []).find((r) => !r.used && r.to === to && Math.hypot(r.mid[0] - q.mid[0], r.mid[1] - q.mid[1]) < 0.05);
  const keep = [], wantIn = kind === 'intersect', back = (q) => ({ c: turned(q.c), from: q.to, to: q.from });
  for (const q of pieces[0]) {
    const same = twin(q, q.from, q.to), facing = same ? null : twin(q, q.to, q.from);
    if (same || facing) { (same || facing).used = true; if (kind !== 'exclude' && (kind === 'subtract' ? facing : same)) keep.push(q); } // both have this side
    else { const within = inside(polys[1], ...q.mid); if (kind === 'exclude') keep.push(within ? back(q) : q); else if (within === wantIn) keep.push(q); }
  }
  for (const q of pieces[1]) if (!q.used) { const within = inside(polys[0], ...q.mid); if (kind === 'exclude' || within === (kind !== 'union')) keep.push(within && kind !== 'intersect' ? back(q) : q); }
  // Walk from side to side until each loop closes.
  const next = new Map(), loops = [];
  for (const q of keep) next.has(q.from) ? next.get(q.from).push(q) : next.set(q.from, [q]);
  for (const first of keep) {
    if (first.done) continue;
    const segs = [];
    for (let q = first; q; q = q.to === first.from ? null : next.get(q.to)?.find((r) => !r.done)) { q.done = true; segs.push(q.c.line ? [...q.to] : [...q.c.slice(2, 6), ...q.to]); }
    if (Math.abs(area(flattenLoop({ start: first.from, segs }, 8))) > 1e-3) loops.push({ start: [...first.from], segs });
  }
  return loops;
}
