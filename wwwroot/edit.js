// The editable drawing: objects, selection, history and the canvas tools that work on them.
// Objects are never changed in place, so a history entry is just the previous list.
import { layers, svgPath } from './export.js';
import { apply, bounds, combine, curves, fromNodes, mapLoops, move, pointAt, rotate, scale, SHAPES, split, times, toNodes, union } from './geometry.js';

const HANDLES = [[0, 0], [0.5, 0], [1, 0], [1, 0.5], [1, 1], [0.5, 1], [0, 1], [0, 0.5]], CURSORS = ['nwse', 'ns', 'nesw', 'ew', 'nwse', 'ns', 'nesw', 'ew'];
const dist = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1]);
const paths = new WeakMap(), anchors = new WeakMap(), probe = new OffscreenCanvas(1, 1).getContext('2d');
export const pathOf = (loops) => { if (!paths.has(loops)) paths.set(loops, new Path2D(svgPath(loops))); return paths.get(loops); };
const nodesOf = (loops) => { if (!anchors.has(loops)) anchors.set(loops, loops.map(toNodes)); return anchors.get(loops); };

// Fills and outlines one path. A see-through one is painted whole first, so its outline does not darken its own edge (as in SVG and PDF).
let whole = null;
export function ink(q, path, { color, line, width, opacity }) {
  const apart = opacity < 1 && color && line, { width: w, height: h } = q.canvas;
  let c = q;
  if (apart) { if (whole?.width !== w || whole.height !== h) whole = new OffscreenCanvas(w, h); c = whole.getContext('2d'); c.setTransform(1, 0, 0, 1, 0, 0); c.clearRect(0, 0, w, h); c.setTransform(q.getTransform()); c.lineJoin = 'round'; }
  c.globalAlpha = apart ? 1 : opacity;
  if (color) { c.fillStyle = `rgb(${color})`; c.fill(path, 'evenodd'); }
  if (line) { c.strokeStyle = `rgb(${line})`; c.lineWidth = width; c.stroke(path); }
  if (apart) { q.save(); q.setTransform(1, 0, 0, 1, 0, 0); q.globalAlpha = opacity; q.drawImage(whole, 0, 0); q.restore(); }
  c.globalAlpha = 1;
}

export class Editor {
  objects = []; sel = new Set(); tool = 'select'; shape = 'rect'; link = true; size = [0, 0];
  ink = { color: [40, 40, 44], line: null, width: 2, opacity: 1 }; // for new objects: the style last chosen
  live = null; draft = null; pen = null; node = null; box = null; hover = null;
  #base = this.objects; #undo = []; #redo = []; #merge = ''; #id = 0; #drag = null;

  // view: { z, x, y }. changed(): the drawing or selection changed. redraw(): only the canvas. askText(point): the text tool was used.
  constructor(view, { changed, redraw, askText }) { Object.assign(this, { view, changed, redraw, askText }); }

  /* ---------- document ---------- */

  get edited() { return this.objects !== this.#base; }
  get canUndo() { return this.#undo.length > 0; }
  get canRedo() { return this.#redo.length > 0; }
  get chosen() { return this.objects.filter((o) => this.sel.has(o.id)); }
  get movable() { return this.chosen.filter((o) => !o.locked && !o.hidden); }
  get frame() { const m = this.movable; return m.length ? union(m.map((o) => bounds(o.loops))) : null; }

  // A new tracing result. Manual work on the previous one stays reachable with undo; returns true if there was any.
  load(vec, o) {
    const kept = this.edited, old = { objects: this.objects, sel: this.sel };
    this.size = [vec.w, vec.h];
    if (!kept) this.#id = 0;
    this.objects = this.#base = layers(vec, o).map(({ color, loops }) => {
      const [x0, y0, x1, y1] = bounds(loops);
      return { id: ++this.#id, color, line: null, width: 0, opacity: 1, loops, traced: true, rot: 0, locked: x0 < 1 && y0 < 1 && x1 > vec.w - 1 && y1 > vec.h - 1 }; // a background should not move by accident
    });
    this.#undo = kept ? [...this.#undo, old] : []; this.#redo = [];
    this.#reset();
    return kept;
  }
  clear() { this.objects = this.#base = []; this.#undo = []; this.#redo = []; this.#reset(); this.tool = 'select'; }
  #reset(sel = new Set()) { this.sel = sel; this.live = this.draft = this.pen = this.node = this.box = this.#drag = null; this.#merge = ''; }

  // `merge` joins a run of small changes, such as dragging a slider, into one undo step.
  commit(objects, sel = this.sel, merge = '') {
    if (!merge || merge !== this.#merge) { this.#undo.push({ objects: this.objects, sel: this.sel }); if (this.#undo.length > 200) this.#undo.shift(); }
    this.#redo = []; this.#merge = merge;
    this.objects = objects; this.sel = sel;
    this.changed();
  }
  #step(from, to) { if (!from.length) return; to.push({ objects: this.objects, sel: this.sel }); const s = from.pop(); this.objects = s.objects; this.#reset(s.sel); this.changed(); }
  undo() { if (this.pen) { this.pen.pop(); if (!this.pen.length) this.pen = null; this.redraw(); } else this.#step(this.#undo, this.#redo); }
  redo() { this.#step(this.#redo, this.#undo); }

  select(ids) { this.sel = new Set(ids); this.node = null; this.#merge = ''; this.changed(); }
  setTool(tool) { this.tool = tool; this.pen = this.node = null; if (tool === 'node' && this.sel.size > 1) this.sel = new Set([[...this.sel].at(-1)]); this.changed(); }
  #edit(list, fn, merge) { const ids = new Set(list.map((o) => o.id)); if (ids.size) this.commit(this.objects.map((o) => (ids.has(o.id) ? { ...o, ...fn(o) } : o)), this.sel, merge && `${merge}:${[...ids]}`); }

  add(o, at = this.objects.length) {
    const id = ++this.#id, list = [...this.objects];
    list.splice(at, 0, { ...this.ink, width: this.ink.line ? this.ink.width : 0, rot: 0, ...o, id });
    this.commit(list, new Set([id]));
    return id;
  }
  style(patch, merge = '') { this.ink = { ...this.ink, ...patch }; this.#edit(this.chosen, () => patch, merge); }
  recolor(ids, color) { this.#edit(this.objects.filter((o) => ids.has(o.id)), () => ({ color }), 'recolor'); }
  patch(id, p) { this.#edit(this.objects.filter((o) => o.id === id), () => p); }
  transform(m, deg = 0, merge = '') {
    this.#edit(this.movable, (o) => ({ loops: mapLoops(o.loops, m), rot: (((o.rot + deg) % 360) + 360) % 360, ...(o.text && { text: { ...o.text, m: times(m, o.text.m) } }) }), merge);
  }
  place({ x, y, w, h }) { // moves or resizes the selection to these numbers
    const f = this.frame;
    if (!f) return;
    const W = f[2] - f[0], H = f[3] - f[1];
    let sx = w > 0 && W > 0 ? w / W : 1, sy = h > 0 && H > 0 ? h / H : 1;
    if (this.link) { if (w !== undefined) sy = sx; else if (h !== undefined) sx = sy; }
    const m = times(move((x ?? f[0]) - f[0], (y ?? f[1]) - f[1]), scale(sx, sy, f[0], f[1]));
    if (m.some((v, k) => Math.abs(v - [1, 0, 0, 1, 0, 0][k]) > 1e-9)) this.transform(m);
  }
  #middle() { const f = this.frame; return [(f[0] + f[2]) / 2, (f[1] + f[3]) / 2]; }
  turn(deg, merge) { if (this.frame) this.transform(rotate(deg, ...this.#middle()), deg, merge); }
  flip(x, y) { if (this.frame) this.transform(scale(x, y, ...this.#middle())); }
  center() { const f = this.frame; if (f) this.transform(move((this.size[0] - f[0] - f[2]) / 2, (this.size[1] - f[1] - f[3]) / 2)); }
  remove() { const ids = new Set(this.movable.map((o) => o.id)); if (ids.size) this.commit(this.objects.filter((o) => !ids.has(o.id)), new Set()); }
  duplicate() {
    const by = move(this.size[0] / 40, this.size[0] / 40), copies = this.movable.map((o) => ({ ...o, id: ++this.#id, loops: mapLoops(o.loops, by), ...(o.text && { text: { ...o.text, m: times(by, o.text.m) } }) }));
    if (copies.length) this.commit([...this.objects, ...copies], new Set(copies.map((o) => o.id)));
  }
  order(to) { // 'front' | 'back' | 'up' | 'down'
    const mine = (o) => this.sel.has(o.id), list = [...this.objects];
    if (to === 'front' || to === 'back') { const a = list.filter(mine), b = list.filter((o) => !mine(o)); return this.commit(to === 'front' ? [...b, ...a] : [...a, ...b]); }
    if (to === 'down') list.reverse();
    for (let i = list.length - 2; i >= 0; i--) if (mine(list[i]) && !mine(list[i + 1])) [list[i], list[i + 1]] = [list[i + 1], list[i]];
    this.commit(to === 'down' ? list.reverse() : list);
  }
  // Returns false when nothing would be left.
  combine(kind) {
    const list = this.movable;
    if (list.length < 2) return true;
    const keep = kind === 'subtract' ? list[0] : list.at(-1);
    const join = (a) => { if (a.length === 1) return a[0]; const m = a.length >> 1; return combine(join(a.slice(0, m)), join(a.slice(m)), kind); }; // pairs of similar size stay fast
    const loops = kind === 'union' || kind === 'exclude' ? join(list.map((o) => o.loops)) : list.slice(1).reduce((r, o) => combine(r, o.loops, kind), list[0].loops);
    if (!loops.length) return false;
    const ids = new Set(list.map((o) => o.id));
    this.commit(this.objects.flatMap((o) => (o === keep ? [{ ...o, loops, text: undefined }] : ids.has(o.id) ? [] : [o])), new Set([keep.id]));
    return true;
  }

  /* ---------- canvas tools ---------- */

  hit([x, y]) {
    for (let i = this.objects.length - 1; i >= 0; i--) {
      const o = this.objects[i], [x0, y0, x1, y1] = bounds(o.loops), r = Math.max(o.width / 2, 4 / this.view.z);
      if (o.hidden || x < x0 - r || y < y0 - r || x > x1 + r || y > y1 + r) continue;
      if (o.color && probe.isPointInPath(pathOf(o.loops), x, y, 'evenodd')) return o;
      if (o.line || !o.color) { probe.lineWidth = 2 * r; if (probe.isPointInStroke(pathOf(o.loops), x, y)) return o; }
    }
    return null;
  }
  #grips() { // screen-size handles around the selection, in image coordinates
    const f = this.frame;
    if (!f || this.tool !== 'select') return [];
    const e = 6 / this.view.z, [x0, y0, x1, y1] = [f[0] - e, f[1] - e, f[2] + e, f[3] + e];
    return [...HANDLES.map(([u, v], i) => ({ i, at: [x0 + (x1 - x0) * u, y0 + (y1 - y0) * v] })), { i: 8, at: [(x0 + x1) / 2, y0 - 22 / this.view.z] }];
  }
  #grip(p) { return this.#grips().find((g) => dist(g.at, p) < 9 / this.view.z); }
  #nodeAt(p) {
    const o = this.movable[0];
    if (!o) return null;
    const near = 8 / this.view.z, all = nodesOf(o.loops), n = this.node && all[this.node.l]?.[this.node.i];
    for (const k of ['a', 'b']) if (n?.[k] && dist(n[k], p) < near && dist(n[k], n.p) > near / 4) return { ...this.node, k };
    let best = null, d = near;
    all.forEach((loop, l) => loop.forEach((q, i) => { const e = dist(q.p, p); if (e < d) { d = e; best = { l, i, k: 'p' }; } }));
    return best;
  }
  cursor(p) {
    if (this.#drag) return this.#drag.cursor || '';
    if (this.tool === 'select') { const g = this.#grip(p), o = g ? null : this.hit(p); return g ? (g.i === 8 ? 'grab' : CURSORS[g.i] + '-resize') : o && !o.locked ? 'move' : 'default'; }
    return this.tool === 'node' ? (this.#nodeAt(p) ? 'move' : 'default') : this.tool === 'text' ? 'text' : 'crosshair';
  }

  down(p, e) {
    this.#merge = '';
    if (this.tool === 'text') { this.askText(p); return; }
    if (this.tool === 'shape') { this.#drag = { kind: 'shape', p }; return; }
    if (this.tool === 'pen') {
      if (this.pen?.length > 1 && dist(this.pen[0].p, p) < 9 / this.view.z) { this.closePen(); return; }
      const n = { p, a: null, b: null };
      this.pen = [...(this.pen || []), n];
      this.#drag = { kind: 'pen', n }; this.redraw();
      return;
    }
    if (this.tool === 'node') {
      const at = this.#nodeAt(p);
      if (at) { this.node = { l: at.l, i: at.i }; this.#drag = { kind: 'node', at, p, o: this.movable[0] }; this.redraw(); return; }
      const o = this.hit(p);
      this.select(o && !o.locked ? [o.id] : []);
      return;
    }
    const g = this.#grip(p);
    if (g) { const f = this.frame; this.#drag = { kind: g.i === 8 ? 'turn' : 'size', g, f, p, cursor: g.i === 8 ? 'grabbing' : CURSORS[g.i] + '-resize', mid: this.#middle() }; return; }
    const o = this.hit(p), was = o && this.sel.has(o.id);
    if (e.shiftKey) { if (o) this.select(was ? [...this.sel].filter((k) => k !== o.id) : [...this.sel, o.id]); }
    else if (!was) this.select(o ? [o.id] : []);
    this.#drag = o && !o.locked && this.sel.has(o.id) ? { kind: 'move', p, only: was && !e.shiftKey && o.id, cursor: 'move' } : { kind: 'marquee', p, before: e.shiftKey ? [...this.sel] : [] };
  }

  drag(p, e) {
    const d = this.#drag;
    this.hover = p;
    if (!d) { if (this.pen) this.redraw(); return; }
    if (!d.moved && dist(d.p || d.n.p, p) * this.view.z < 3) return; // a click, not a drag
    d.moved = true;
    const dx = p[0] - (d.p?.[0] ?? 0), dy = p[1] - (d.p?.[1] ?? 0);
    if (d.kind === 'move') this.live = e.shiftKey ? (Math.abs(dx) > Math.abs(dy) ? move(dx, 0) : move(0, dy)) : move(dx, dy);
    else if (d.kind === 'turn') {
      const a = (q) => (Math.atan2(q[1] - d.mid[1], q[0] - d.mid[0]) * 180) / Math.PI;
      d.deg = a(p) - a(d.p); if (e.shiftKey) d.deg = Math.round(d.deg / 15) * 15;
      this.live = rotate(d.deg, ...d.mid);
    } else if (d.kind === 'size') {
      const [u, v] = HANDLES[d.g.i], [x0, y0, x1, y1] = d.f, W = x1 - x0 || 1e-6, H = y1 - y0 || 1e-6, k = e.altKey ? 2 : 1, some = (s) => (Math.abs(s) < 0.01 ? 0.01 : s);
      let sx = u === 0.5 ? 1 : some(1 + ((u ? dx : -dx) * k) / W), sy = v === 0.5 ? 1 : some(1 + ((v ? dy : -dy) * k) / H);
      if (u !== 0.5 && v !== 0.5 && this.link !== e.shiftKey) { const s = Math.max(Math.abs(sx), Math.abs(sy)); sx = s * Math.sign(sx); sy = s * Math.sign(sy); }
      this.live = scale(sx, sy, ...(e.altKey ? d.mid : [u ? x0 : x1, v ? y0 : y1]));
    } else if (d.kind === 'marquee') {
      this.box = [Math.min(d.p[0], p[0]), Math.min(d.p[1], p[1]), Math.max(d.p[0], p[0]), Math.max(d.p[1], p[1])];
    } else if (d.kind === 'shape') {
      let w = dx, h = dy;
      if (e.shiftKey) { const s = Math.max(Math.abs(w), Math.abs(h)); w = s * Math.sign(w || 1); h = s * Math.sign(h || 1); }
      this.draft = mapLoops(SHAPES[this.shape](), times(move(Math.min(d.p[0], d.p[0] + w), Math.min(d.p[1], d.p[1] + h)), scale(Math.abs(w) || 0.1, Math.abs(h) || 0.1)));
    } else if (d.kind === 'pen') { d.n.b = p; d.n.a = [2 * d.n.p[0] - p[0], 2 * d.n.p[1] - p[1]]; }
    else if (d.kind === 'node') {
      const all = nodesOf(d.o.loops), { l, i, k } = d.at, n = all[l][i], next = { ...n }, by = (q) => q && [q[0] + dx, q[1] + dy];
      if (k === 'p') Object.assign(next, { p: by(n.p), a: by(n.a), b: by(n.b) });
      else {
        const o = k === 'a' ? 'b' : 'a';
        next[k] = by(n[k]);
        if (n[o] && !e.altKey) { // a smooth point stays smooth
          const r = dist(n[o], n.p), was = dist(n[k], n.p), cross = ((n.a[0] - n.p[0]) * (n.b[1] - n.p[1]) - (n.a[1] - n.p[1]) * (n.b[0] - n.p[0])) / (r * was || 1), s = dist(next[k], n.p) || 1;
          if (Math.abs(cross) < 0.05) next[o] = [n.p[0] - ((next[k][0] - n.p[0]) * r) / s, n.p[1] - ((next[k][1] - n.p[1]) * r) / s];
        }
      }
      d.loops = d.o.loops.map((q, j) => (j === l ? fromNodes(all[l].map((m, a) => (a === i ? next : m))) : q));
      this.draft = d.loops;
    }
    this.redraw();
  }

  up() {
    const d = this.#drag, live = this.live, draft = this.draft, area = this.box;
    this.#drag = this.live = this.box = this.draft = null;
    if (!d) return;
    if (d.kind === 'move' && !d.moved && d.only) this.select([d.only]);
    else if (live) this.transform(live, d.deg || 0);
    else if (area) this.select([...new Set([...d.before, ...this.objects.filter((o) => { const b = bounds(o.loops); return !o.hidden && !o.locked && b[0] >= area[0] && b[1] >= area[1] && b[2] <= area[2] && b[3] <= area[3]; }).map((o) => o.id)])]);
    else if (d.kind === 'shape') {
      const s = Math.max(...this.size) / 5;
      this.tool = 'select';
      this.add({ loops: draft || mapLoops(SHAPES[this.shape](), times(move(d.p[0] - s / 2, d.p[1] - s / 2), scale(s, s))) });
    } else if (d.kind === 'node' && d.loops) this.#edit([d.o], () => ({ loops: d.loops, text: undefined }));
    else this.redraw();
  }
  cancel() { this.#drag = this.live = this.box = this.draft = null; this.redraw(); }

  double(p) { // points: add one on a side, or switch one between corner and smooth
    const o = this.tool === 'node' && this.movable[0];
    if (!o) return false;
    const all = nodesOf(o.loops), at = this.#nodeAt(p);
    if (at) {
      const loop = all[at.l], n = loop[at.i], q = loop[(at.i + loop.length - 1) % loop.length].p, r = loop[(at.i + 1) % loop.length].p, d = [(r[0] - q[0]) / 6, (r[1] - q[1]) / 6];
      const next = n.a || n.b ? { p: n.p, a: null, b: null } : { p: n.p, a: [n.p[0] - d[0], n.p[1] - d[1]], b: [n.p[0] + d[0], n.p[1] + d[1]] };
      this.#edit([o], () => ({ text: undefined, loops: o.loops.map((l, j) => (j === at.l ? fromNodes(loop.map((m, i) => (i === at.i ? next : m))) : l)) }));
      return true;
    }
    let best = null, near = 8 / this.view.z;
    o.loops.forEach((loop, l) => curves(loop).forEach((c, i) => { for (let k = 1; k < 32; k++) { const d = dist(pointAt(c, k / 32), p); if (d < near) { near = d; best = { l, i, t: k / 32 }; } } }));
    if (!best) return false;
    this.node = { l: best.l, i: best.i + 1 };
    this.#edit([o], () => ({ text: undefined, loops: o.loops.map((loop, l) => {
      if (l !== best.l) return loop;
      const cs = curves(loop); cs.splice(best.i, 1, ...split(cs[best.i], best.t));
      return { start: [cs[0][0], cs[0][1]], segs: cs.map((c) => (c.line ? c.slice(6) : c.slice(2))) };
    }) }));
    return true;
  }
  removeNode() {
    const o = this.movable[0], n = this.node;
    if (!o || !n) return;
    const nodes = nodesOf(o.loops)[n.l].filter((_, i) => i !== n.i), loops = o.loops.flatMap((l, j) => (j !== n.l ? [l] : nodes.length > 1 ? [fromNodes(nodes)] : []));
    this.node = null;
    if (loops.length) this.#edit([o], () => ({ loops, text: undefined })); else this.remove();
  }
  closePen() {
    const n = this.pen;
    this.pen = null;
    if (n?.length > 2 || (n?.length === 2 && n.some((q) => q.b))) { this.tool = 'select'; this.add({ loops: [fromNodes(n)] }); } else this.redraw();
  }

  /* ---------- drawing on top of the picture ---------- */

  paint(g, toWorld, color) {
    const z = this.view.z, line = (w, c = color) => { g.lineWidth = w / z; g.strokeStyle = c; }, dot = ([x, y], r, fill, round) => {
      g.beginPath(); if (round) g.arc(x, y, r / z, 0, 7); else g.rect(x - r / z, y - r / z, (2 * r) / z, (2 * r) / z);
      g.fillStyle = fill; g.fill(); line(1.5); g.stroke();
    };
    toWorld(); g.lineJoin = 'round';
    const chosen = this.chosen.filter((o) => !o.hidden), node = this.tool === 'node';
    line(1.25);
    if (chosen.length < 300) for (const o of chosen) {
      g.save(); if (this.live && !o.locked) g.transform(...this.live);
      line(1.25 / (this.live && !o.locked ? Math.sqrt(Math.abs(this.live[0] * this.live[3] - this.live[1] * this.live[2])) || 1 : 1));
      g.stroke(pathOf(node && this.draft ? this.draft : o.loops)); g.restore();
    }
    if (this.draft && !node) { g.fillStyle = this.ink.color ? `rgb(${this.ink.color})` : 'transparent'; g.globalAlpha = 0.7; g.fill(pathOf(this.draft), 'evenodd'); g.globalAlpha = 1; line(1.25); g.stroke(pathOf(this.draft)); }
    if (this.tool === 'select') {
      const f = this.frame;
      if (f) {
        const grips = this.#grips(), at = (p) => (this.live ? apply(this.live, ...p) : p), c = [0, 2, 4, 6].map((i) => at(grips[i].at));
        line(1); g.beginPath(); c.forEach((p, i) => (i ? g.lineTo(...p) : g.moveTo(...p))); g.closePath();
        g.moveTo(...at(grips[1].at)); g.lineTo(...at(grips[8].at)); g.stroke();
        for (const q of grips) dot(at(q.at), 4, '#fff', q.i === 8);
      }
    }
    if (node && this.movable[0]) {
      const all = this.draft ? this.draft.map(toNodes) : nodesOf(this.movable[0].loops), n = this.node && all[this.node.l]?.[this.node.i];
      if (n) for (const k of ['a', 'b']) if (n[k]) { line(1); g.beginPath(); g.moveTo(...n.p); g.lineTo(...n[k]); g.stroke(); dot(n[k], 3.5, color, true); }
      for (const loop of all) for (const q of loop) dot(q.p, 3.2, q === n ? color : '#fff');
    }
    if (this.pen) {
      const n = this.pen, last = n.at(-1), rubber = this.hover && !this.#drag ? [{ p: this.hover, a: null, b: null }] : [];
      g.beginPath(); g.moveTo(...n[0].p);
      [...n, ...rubber].forEach((q, i, l) => { if (!i) return; const b = l[i - 1]; b.b || q.a ? g.bezierCurveTo(...(b.b || b.p), ...(q.a || q.p), ...q.p) : g.lineTo(...q.p); });
      line(1.5); g.stroke();
      if (last.b) { line(1); g.beginPath(); g.moveTo(...last.a); g.lineTo(...last.b); g.stroke(); dot(last.a, 3, color, true); dot(last.b, 3, color, true); }
      n.forEach((q, i) => dot(q.p, i ? 3.5 : 5, i ? '#fff' : color));
    }
    if (this.box) { const [x0, y0, x1, y1] = this.box; line(1); g.globalAlpha = 0.15; g.fillStyle = color; g.fillRect(x0, y0, x1 - x0, y1 - y0); g.globalAlpha = 1; g.strokeRect(x0, y0, x1 - x0, y1 - y0); }
  }
}
