// Minimal self-contained SVG -> Vectorin objects parser for AI-generated & edited SVGs.
import { mapLoops, move, rotate, scale, times } from './geometry.js';

const IDENTITY = [1, 0, 0, 1, 0, 0];

function parseColor(str) {
  if (!str) return undefined;
  const s = str.trim().toLowerCase();
  if (s === 'none' || s === 'transparent') return null;
  if (s.startsWith('#')) {
    const h = s.slice(1);
    if (h.length === 3) return [parseInt(h[0] + h[0], 16), parseInt(h[1] + h[1], 16), parseInt(h[2] + h[2], 16)];
    if (h.length >= 6) return [parseInt(h.slice(0, 2), 16), parseInt(h.slice(2, 4), 16), parseInt(h.slice(4, 6), 16)];
  }
  const m = s.match(/rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)/);
  if (m) return [+m[1] | 0, +m[2] | 0, +m[3] | 0];
  const NAMED = { black: [0, 0, 0], white: [255, 255, 255], red: [255, 0, 0], green: [0, 128, 0], blue: [0, 0, 255], orange: [255, 165, 0], yellow: [255, 255, 0], gray: [128, 128, 128], grey: [128, 128, 128] };
  return NAMED[s] ?? undefined;
}

function parseTransform(attr) {
  if (!attr) return IDENTITY;
  let m = IDENTITY;
  const re = /(translate|scale|rotate|matrix)\s*\(([^)]+)\)/gi;
  let hit;
  while ((hit = re.exec(attr))) {
    const fn = hit[1].toLowerCase();
    const nums = hit[2].trim().split(/[\s,]+/).map(Number).filter(Number.isFinite);
    let t = IDENTITY;
    if (fn === 'translate') t = move(nums[0] || 0, nums[1] || 0);
    else if (fn === 'scale') t = scale(nums[0] ?? 1, nums[1] ?? nums[0] ?? 1);
    else if (fn === 'rotate') t = rotate(nums[0] || 0, nums[1] || 0, nums[2] || 0);
    else if (fn === 'matrix' && nums.length >= 6) t = nums.slice(0, 6);
    m = times(m, t);
  }
  return m;
}

function styleMap(el) {
  const out = {};
  const s = el.getAttribute('style') || '';
  for (const part of s.split(';')) {
    const idx = part.indexOf(':');
    if (idx > 0) out[part.slice(0, idx).trim().toLowerCase()] = part.slice(idx + 1).trim();
  }
  return out;
}

function arcToCubics(x0, y0, rx, ry, rotDeg, largeArc, sweep, x, y) {
  if (rx === 0 || ry === 0) return [[x, y]];
  rx = Math.abs(rx); ry = Math.abs(ry);
  const phi = (rotDeg * Math.PI) / 180, cos = Math.cos(phi), sin = Math.sin(phi);
  const dx = (x0 - x) / 2, dy = (y0 - y) / 2;
  const x1p = cos * dx + sin * dy, y1p = -sin * dx + cos * dy;
  const lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
  if (lambda > 1) { const k = Math.sqrt(lambda); rx *= k; ry *= k; }
  const sign = largeArc === sweep ? -1 : 1;
  const rx2 = rx * rx, ry2 = ry * ry, x1p2 = x1p * x1p, y1p2 = y1p * y1p;
  const sq = Math.max(0, (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2) / (rx2 * y1p2 + ry2 * x1p2 || 1));
  const coef = sign * Math.sqrt(sq);
  const cxp = coef * ((rx * y1p) / ry), cyp = coef * (-(ry * x1p) / rx);
  const cx = cos * cxp - sin * cyp + (x0 + x) / 2;
  const cy = sin * cxp + cos * cyp + (y0 + y) / 2;
  const ang = (ux, uy, vx, vy) => {
    const dot = ux * vx + uy * vy, len = Math.hypot(ux, uy) * Math.hypot(vx, vy) || 1;
    const a = Math.acos(Math.max(-1, Math.min(1, dot / len)));
    return ux * vy - uy * vx < 0 ? -a : a;
  };
  let theta1 = ang(1, 0, (x1p - cxp) / rx, (y1p - cyp) / ry);
  let dTheta = ang((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry);
  if (!sweep && dTheta > 0) dTheta -= Math.PI * 2;
  if (sweep && dTheta < 0) dTheta += Math.PI * 2;
  const segs = Math.max(1, Math.ceil(Math.abs(dTheta) / (Math.PI / 2))), dt = dTheta / segs, out = [];
  for (let i = 0; i < segs; i++) {
    const t1 = theta1 + i * dt, t2 = t1 + dt, alpha = (4 / 3) * Math.tan(dt / 4);
    const c1 = Math.cos(t1), s1 = Math.sin(t1), c2 = Math.cos(t2), s2 = Math.sin(t2);
    const pt = (px, py) => [cx + rx * cos * px - ry * sin * py, cy + rx * sin * px + ry * cos * py];
    const [p1x, p1y] = pt(c1 - alpha * s1, s1 + alpha * c1);
    const [p2x, p2y] = pt(c2 + alpha * s2, s2 - alpha * c2);
    const [ex, ey] = pt(c2, s2);
    out.push([p1x, p1y, p2x, p2y, ex, ey]);
  }
  return out;
}

function parsePathData(d) {
  const tokens = (d || '').match(/[a-zA-Z]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/g) || [];
  let i = 0, cmd = '', cx = 0, cy = 0, sx = 0, sy = 0, prevCtrl = null, prevCmd = '';
  const loops = [];
  let cur = null;
  const next = () => parseFloat(tokens[i++]);
  const isNum = () => i < tokens.length && !/^[a-zA-Z]$/.test(tokens[i]);
  const startLoop = (x, y) => { if (cur && cur.segs.length) loops.push(cur); cur = { start: [x, y], segs: [] }; sx = cx = x; sy = cy = y; };
  while (i < tokens.length) {
    if (/^[a-zA-Z]$/.test(tokens[i])) cmd = tokens[i++];
    const rel = cmd === cmd.toLowerCase(), C = cmd.toUpperCase();
    if (C === 'M') {
      const x = next() + (rel ? cx : 0), y = next() + (rel ? cy : 0);
      startLoop(x, y); cmd = rel ? 'l' : 'L'; prevCtrl = null;
    } else if (C === 'L') {
      while (isNum()) { const x = next() + (rel ? cx : 0), y = next() + (rel ? cy : 0); cur?.segs.push([x, y]); cx = x; cy = y; }
      prevCtrl = null;
    } else if (C === 'H') {
      while (isNum()) { cx = next() + (rel ? cx : 0); cur?.segs.push([cx, cy]); }
      prevCtrl = null;
    } else if (C === 'V') {
      while (isNum()) { cy = next() + (rel ? cy : 0); cur?.segs.push([cx, cy]); }
      prevCtrl = null;
    } else if (C === 'C') {
      while (isNum()) {
        const x1 = next() + (rel ? cx : 0), y1 = next() + (rel ? cy : 0);
        const x2 = next() + (rel ? cx : 0), y2 = next() + (rel ? cy : 0);
        const x = next() + (rel ? cx : 0), y = next() + (rel ? cy : 0);
        cur?.segs.push([x1, y1, x2, y2, x, y]);
        prevCtrl = [x2, y2]; cx = x; cy = y;
      }
    } else if (C === 'S') {
      while (isNum()) {
        const x1 = prevCmd === 'C' || prevCmd === 'S' ? 2 * cx - prevCtrl[0] : cx;
        const y1 = prevCmd === 'C' || prevCmd === 'S' ? 2 * cy - prevCtrl[1] : cy;
        const x2 = next() + (rel ? cx : 0), y2 = next() + (rel ? cy : 0);
        const x = next() + (rel ? cx : 0), y = next() + (rel ? cy : 0);
        cur?.segs.push([x1, y1, x2, y2, x, y]);
        prevCtrl = [x2, y2]; cx = x; cy = y; prevCmd = 'S';
      }
    } else if (C === 'Q') {
      while (isNum()) {
        const qx = next() + (rel ? cx : 0), qy = next() + (rel ? cy : 0);
        const x = next() + (rel ? cx : 0), y = next() + (rel ? cy : 0);
        const c1x = cx + (2 / 3) * (qx - cx), c1y = cy + (2 / 3) * (qy - cy);
        const c2x = x + (2 / 3) * (qx - x), c2y = y + (2 / 3) * (qy - y);
        cur?.segs.push([c1x, c1y, c2x, c2y, x, y]);
        prevCtrl = [qx, qy]; cx = x; cy = y; prevCmd = 'Q';
      }
    } else if (C === 'T') {
      while (isNum()) {
        const qx = prevCmd === 'Q' || prevCmd === 'T' ? 2 * cx - prevCtrl[0] : cx;
        const qy = prevCmd === 'Q' || prevCmd === 'T' ? 2 * cy - prevCtrl[1] : cy;
        const x = next() + (rel ? cx : 0), y = next() + (rel ? cy : 0);
        const c1x = cx + (2 / 3) * (qx - cx), c1y = cy + (2 / 3) * (qy - cy);
        const c2x = x + (2 / 3) * (qx - x), c2y = y + (2 / 3) * (qy - y);
        cur?.segs.push([c1x, c1y, c2x, c2y, x, y]);
        prevCtrl = [qx, qy]; cx = x; cy = y; prevCmd = 'T';
      }
    } else if (C === 'A') {
      while (isNum()) {
        const rx = next(), ry = next(), rot = next(), la = next(), sw = next();
        const x = next() + (rel ? cx : 0), y = next() + (rel ? cy : 0);
        for (const s of arcToCubics(cx, cy, rx, ry, rot, !!la, !!sw, x, y)) cur?.segs.push(s);
        cx = x; cy = y;
      }
      prevCtrl = null;
    } else if (C === 'Z') {
      if (cur && cur.segs.length) loops.push(cur);
      cur = null; cx = sx; cy = sy; prevCtrl = null;
    } else { i++; }
    prevCmd = C;
  }
  if (cur && cur.segs.length) loops.push(cur);
  return loops;
}

function ellipseLoops(cx, cy, rx, ry) {
  const kx = rx * 0.5522847498, ky = ry * 0.5522847498;
  return [{
    start: [cx, cy - ry],
    segs: [
      [cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy],
      [cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry],
      [cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy],
      [cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry],
    ],
  }];
}

const BLOCKED_SVG_TAGS = new Set([
  'script', 'foreignobject', 'iframe', 'object', 'embed', 'applet',
  'meta', 'link', 'style', 'animate', 'set', 'handler', 'image',
]);

function isUnsafeUrl(val) {
  const s = (val || '').trim().toLowerCase();
  if (!s) return false;
  return (
    s.startsWith('javascript:') ||
    s.startsWith('data:text/html') ||
    s.startsWith('http:') ||
    s.startsWith('https:') ||
    s.startsWith('//')
  );
}

export function sanitizeSVG(svgText) {
  const doc = new DOMParser().parseFromString(String(svgText || ''), 'image/svg+xml');
  if (doc.querySelector('parsererror')) throw new Error('Invalid SVG markup');
  const root = doc.querySelector('svg');
  if (!root) throw new Error('Invalid SVG markup');

  const cleanNode = (el) => {
    for (const child of [...el.children]) {
      const tag = (child.localName || child.tagName || '').toLowerCase();
      if (BLOCKED_SVG_TAGS.has(tag)) {
        child.remove();
        continue;
      }
      cleanNode(child);
    }
    for (const attr of [...el.attributes]) {
      const name = attr.name.toLowerCase();
      if (name.startsWith('on')) {
        el.removeAttribute(attr.name);
      } else if ((name === 'href' || name === 'xlink:href' || name === 'src') && isUnsafeUrl(attr.value)) {
        el.removeAttribute(attr.name);
      }
    }
  };

  cleanNode(root);
  return new XMLSerializer().serializeToString(root);
}

export function parseSVG(svgText) {
  const safe = typeof DOMParser !== 'undefined' && typeof XMLSerializer !== 'undefined'
    ? sanitizeSVG(svgText)
    : svgText;
  const doc = new DOMParser().parseFromString(safe, 'image/svg+xml');
  const root = doc.querySelector('svg');
  if (!root) throw new Error('Invalid SVG markup');

  let w = parseFloat(root.getAttribute('width')) || 1024;
  let h = parseFloat(root.getAttribute('height')) || 1024;
  const vb = root.getAttribute('viewBox');
  if (vb) {
    const nums = vb.trim().split(/[\s,]+/).map(Number);
    if (nums.length === 4 && nums[2] > 0 && nums[3] > 0) { w = nums[2]; h = nums[3]; }
  }

  const objects = [];
  const walk = (el, mat, inh) => {
    const st = styleMap(el);
    const localM = times(mat, parseTransform(el.getAttribute('transform')));
    const fillAttr = st.fill ?? el.getAttribute('fill');
    const strokeAttr = st.stroke ?? el.getAttribute('stroke');
    const swAttr = st['stroke-width'] ?? el.getAttribute('stroke-width');
    const opAttr = st.opacity ?? el.getAttribute('opacity');
    const color = fillAttr !== null && fillAttr !== undefined ? parseColor(fillAttr) : inh.color;
    const line = strokeAttr !== null && strokeAttr !== undefined ? parseColor(strokeAttr) : inh.line;
    const width = swAttr ? parseFloat(swAttr) || 0 : inh.width;
    const opacity = opAttr ? Math.max(0, Math.min(1, parseFloat(opAttr))) * inh.opacity : inh.opacity;
    const nextInh = { color: color === undefined ? [0, 0, 0] : color, line: line === undefined ? null : line, width, opacity };

    const tag = el.tagName.toLowerCase();
    let loops = null;
    if (tag === 'g' || tag === 'svg') {
      for (const child of el.children) walk(child, localM, nextInh);
      return;
    } else if (tag === 'path') {
      loops = parsePathData(el.getAttribute('d'));
    } else if (tag === 'rect') {
      const x = parseFloat(el.getAttribute('x')) || 0, y = parseFloat(el.getAttribute('y')) || 0;
      const rw = parseFloat(el.getAttribute('width')) || 0, rh = parseFloat(el.getAttribute('height')) || 0;
      if (rw > 0 && rh > 0) loops = [{ start: [x, y], segs: [[x + rw, y], [x + rw, y + rh], [x, y + rh], [x, y]] }];
    } else if (tag === 'circle') {
      const cx = parseFloat(el.getAttribute('cx')) || 0, cy = parseFloat(el.getAttribute('cy')) || 0, r = parseFloat(el.getAttribute('r')) || 0;
      if (r > 0) loops = ellipseLoops(cx, cy, r, r);
    } else if (tag === 'ellipse') {
      const cx = parseFloat(el.getAttribute('cx')) || 0, cy = parseFloat(el.getAttribute('cy')) || 0;
      const rx = parseFloat(el.getAttribute('rx')) || 0, ry = parseFloat(el.getAttribute('ry')) || 0;
      if (rx > 0 && ry > 0) loops = ellipseLoops(cx, cy, rx, ry);
    } else if (tag === 'polygon' || tag === 'polyline') {
      const nums = (el.getAttribute('points') || '').trim().split(/[\s,]+/).map(Number).filter(Number.isFinite);
      if (nums.length >= 4) {
        const pts = [];
        for (let k = 0; k + 1 < nums.length; k += 2) pts.push([nums[k], nums[k + 1]]);
        loops = [{ start: pts[0], segs: pts.slice(1).concat(tag === 'polygon' ? [pts[0]] : []) }];
      }
    } else if (tag === 'line') {
      const x1 = parseFloat(el.getAttribute('x1')) || 0, y1 = parseFloat(el.getAttribute('y1')) || 0;
      const x2 = parseFloat(el.getAttribute('x2')) || 0, y2 = parseFloat(el.getAttribute('y2')) || 0;
      loops = [{ start: [x1, y1], segs: [[x2, y2]] }];
    }

    if (loops?.length && (nextInh.color || (nextInh.line && nextInh.width))) {
      objects.push({
        color: nextInh.color,
        line: nextInh.line,
        width: nextInh.line ? nextInh.width : 0,
        opacity: nextInh.opacity,
        loops: mapLoops(loops, localM),
        rot: 0,
        traced: false,
      });
    }
  };

  walk(root, IDENTITY, { color: [0, 0, 0], line: null, width: 1, opacity: 1 });
  return { w, h, objects };
}
