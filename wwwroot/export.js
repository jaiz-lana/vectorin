// Writers for every output format. Input is the engine's { w, h, shapes }, or { w, h, objects } once edited by hand.
// Options: mode 'stacked' | 'cutout' | 'grouped', stroke (px width, 0 = off), dxf 'splines' | 'lines', dxfDetail (lines per curve)

const f = (v) => String(+v.toFixed(3));
const hex = (c) => '#' + c.map((v) => v.toString(16).padStart(2, '0')).join('');

// One entry per path to draw, with holes resolved for the chosen shape mode.
// color: fill or null, line: outline color or null, width: of the outline, opacity: 0 to 1.
export function layers(vec, o) {
  if (vec.objects) return vec.objects.filter((s) => !s.hidden && (s.color || (s.line && s.width))).map((s) => {
    const gap = s.traced && !s.line && s.opacity === 1 && o.stroke;
    return { color: s.color, loops: s.loops, line: gap ? s.color : s.width ? s.line : null, width: gap || s.width, opacity: s.opacity };
  });
  const items = vec.shapes.map((s) => ({ color: s.color, line: o.stroke ? s.color : null, width: o.stroke, opacity: 1, loops: o.mode === 'stacked' ? s.loops.filter((l) => !l.solid) : s.loops }));
  if (o.mode !== 'grouped') return items;
  const by = new Map();
  for (const s of items) { const k = hex(s.color); if (!by.has(k)) by.set(k, []); by.get(k).push(s); }
  return [...by.values()].flat();
}

function draw(loops, move, line, curve, close) {
  for (const l of loops) {
    move(...l.start);
    for (const s of l.segs) s.length === 2 ? line(...s) : curve(...s);
    close();
  }
}

export function svgPath(loops) {
  let d = '';
  draw(loops, (x, y) => (d += `M${f(x)} ${f(y)}`), (x, y) => (d += `L${f(x)} ${f(y)}`),
    (...p) => (d += `C${p.map(f).join(' ')}`), () => (d += 'Z'));
  return d;
}

// Formats without opacity get the color it would have on white.
const opaque = (items) => items.map((s) => { const m = (c) => c && c.map((v) => Math.round(255 + (v - 255) * s.opacity)); return { ...s, color: m(s.color), line: m(s.line) }; });

export function toSVG(vec, o) {
  const out = [`<svg xmlns="http://www.w3.org/2000/svg" width="${vec.w}" height="${vec.h}" viewBox="0 0 ${vec.w} ${vec.h}" fill-rule="evenodd">`];
  const attrs = (s) => `fill="${s.color ? hex(s.color) : 'none'}"` + (s.line ? ` stroke="${hex(s.line)}" stroke-width="${f(s.width)}" stroke-linejoin="round"` : '')
    + (s.opacity < 1 ? ` opacity="${f(s.opacity)}"` : '');
  let open = null;
  for (const s of layers(vec, o)) {
    if (o.mode === 'grouped' && !vec.objects) {
      const k = hex(s.color);
      if (k !== open) { if (open) out.push('</g>'); out.push(`<g ${attrs(s)}>`); open = k; }
      out.push(`<path d="${svgPath(s.loops)}"/>`);
    } else out.push(`<path ${attrs(s)} d="${svgPath(s.loops)}"/>`);
  }
  if (open) out.push('</g>');
  return out.join('\n') + '\n</svg>\n';
}

const rgb = (c) => c.map((v) => f(v / 255)).join(' ');

export function toPDF(vec, o) {
  const c = [`1 0 0 -1 0 ${vec.h} cm 1 j`], states = new Map();
  for (const s of layers(vec, o)) {
    if (s.opacity < 1 || states.size) { if (!states.has(s.opacity)) states.set(s.opacity, `/A${states.size}`); c.push(`${states.get(s.opacity)} gs`); }
    if (s.color) c.push(`${rgb(s.color)} rg`);
    if (s.line) c.push(`${rgb(s.line)} RG ${f(s.width)} w`);
    draw(s.loops, (x, y) => c.push(`${f(x)} ${f(y)} m`), (x, y) => c.push(`${f(x)} ${f(y)} l`), (...p) => c.push(`${p.map(f).join(' ')} c`), () => c.push('h'));
    c.push(s.color && s.line ? 'B*' : s.line ? 'S' : 'f*');
  }
  const body = c.join('\n');
  const objs = ['<< /Type /Catalog /Pages 2 0 R >>', '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${vec.w} ${vec.h}] /Contents 4 0 R /Resources << ${states.size ? `/ExtGState << ${[...states].map(([a, n]) => `${n} << /ca ${f(a)} /CA ${f(a)} >>`).join(' ')} >> ` : ''}>> >>`,
    `<< /Length ${body.length} >>\nstream\n${body}\nendstream`];
  let pdf = '%PDF-1.4\n';
  const at = objs.map((s, i) => { const p = pdf.length; pdf += `${i + 1} 0 obj\n${s}\nendobj\n`; return p; });
  const x = pdf.length;
  pdf += `xref\n0 5\n0000000000 65535 f \n${at.map((p) => String(p).padStart(10, '0') + ' 00000 n \n').join('')}`;
  return pdf + `trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n${x}\n%%EOF\n`;
}

export function toEPS(vec, o) {
  const c = ['%!PS-Adobe-3.0 EPSF-3.0', `%%BoundingBox: 0 0 ${vec.w} ${vec.h}`, '%%Creator: Vectorin', '%%LanguageLevel: 2', '%%Pages: 1', '%%EndComments',
    '/m{moveto}bind def /l{lineto}bind def /c{curveto}bind def /h{closepath}bind def', '%%Page: 1 1',
    `gsave 0 ${vec.h} translate 1 -1 scale 1 setlinejoin`];
  for (const s of opaque(layers(vec, o))) {
    c.push('newpath');
    draw(s.loops, (x, y) => c.push(`${f(x)} ${f(y)} m`), (x, y) => c.push(`${f(x)} ${f(y)} l`), (...p) => c.push(`${p.map(f).join(' ')} c`), () => c.push('h'));
    const fill = s.color && `${rgb(s.color)} setrgbcolor eofill`;
    c.push(s.line ? `${fill ? `gsave ${fill} grestore ` : ''}${rgb(s.line)} setrgbcolor ${f(s.width)} setlinewidth stroke` : fill);
  }
  return c.join('\n') + '\ngrestore\nshowpage\n%%EOF\n';
}

// Nearest standard CAD color; the exact color is in the layer name.
function aci([r, g, b]) {
  const mx = Math.max(r, g, b), mn = Math.min(r, g, b), v = mx / 255, s = mx ? (mx - mn) / mx : 0;
  if (s < 0.12) return v > 0.95 ? 7 : 250 + Math.min(5, Math.floor(v * 6));
  const d = mx - mn, hue = (mx === r ? ((g - b) / d + 6) % 6 : mx === g ? (b - r) / d + 2 : (r - g) / d + 4) * 60;
  const shade = v > 0.82 ? 0 : v > 0.57 ? 2 : v > 0.4 ? 4 : v > 0.22 ? 6 : 8;
  return 10 + (Math.round(hue / 15) % 24) * 10 + shade + (s < 0.5 ? 1 : 0);
}

// shortcut: minimal DXF without full table/object sections, add them if a strict CAD program refuses the spline variant
export function toDXF(vec, o) {
  const H = vec.h, out = [], put = (...a) => { for (let i = 0; i < a.length; i += 2) out.push(a[i], a[i + 1]); };
  const splines = o.dxf === 'splines', items = opaque(layers(vec, o)).map((s) => ({ ...s, color: s.color || s.line })); // CAD drawings have outlines only
  const names = new Map(items.map((s) => ['C' + hex(s.color).slice(1).toUpperCase(), s.color]));
  put(0, 'SECTION', 2, 'HEADER', 9, '$ACADVER', 1, splines ? 'AC1015' : 'AC1009', 9, '$EXTMIN', 10, 0, 20, 0, 9, '$EXTMAX', 10, vec.w, 20, H, 0, 'ENDSEC');
  put(0, 'SECTION', 2, 'TABLES', 0, 'TABLE', 2, 'LAYER', 70, names.size);
  let id = 256;
  for (const [n, c] of names) {
    put(0, 'LAYER');
    if (splines) put(5, (id++).toString(16).toUpperCase(), 100, 'AcDbSymbolTableRecord', 100, 'AcDbLayerTableRecord');
    put(2, n, 70, 0, 62, aci(c), 6, 'CONTINUOUS');
  }
  put(0, 'ENDTAB', 0, 'ENDSEC', 0, 'SECTION', 2, 'ENTITIES');
  const steps = Math.max(1, o.dxfDetail || 8);
  for (const s of items) {
    const layer = 'C' + hex(s.color).slice(1).toUpperCase();
    const head = (type, cls) => { put(0, type); if (splines) put(5, (id++).toString(16).toUpperCase(), 100, 'AcDbEntity'); put(8, layer); if (splines) put(100, cls); };
    for (const l of s.loops) {
      let p = l.start;
      if (splines) {
        for (const g of l.segs) {
          const e = g.slice(-2);
          if (g.length === 2) { if (p[0] !== e[0] || p[1] !== e[1]) { head('LINE', 'AcDbLine'); put(10, f(p[0]), 20, f(H - p[1]), 30, 0, 11, f(e[0]), 21, f(H - e[1]), 31, 0); } }
          else {
            head('SPLINE', 'AcDbSpline');
            put(70, 8, 71, 3, 72, 8, 73, 4, 74, 0);
            for (const k of [0, 0, 0, 0, 1, 1, 1, 1]) put(40, k);
            for (const [x, y] of [p, [g[0], g[1]], [g[2], g[3]], e]) put(10, f(x), 20, f(H - y), 30, 0);
          }
          p = e;
        }
      } else {
        put(0, 'POLYLINE', 8, layer, 66, 1, 70, 1, 10, 0, 20, 0, 30, 0);
        const v = (x, y) => put(0, 'VERTEX', 8, layer, 10, f(x), 20, f(H - y), 30, 0);
        for (const q of flattenLoop(l, steps)) v(...q);
        put(0, 'SEQEND', 8, layer);
      }
    }
  }
  put(0, 'ENDSEC', 0, 'EOF');
  return out.join('\r\n') + '\r\n';
}
export function flattenLoop(l, steps) {
  const pts = [l.start];
  let p = l.start;
  for (const g of l.segs) {
    if (g.length === 6) for (let k = 1; k < steps; k++) {
      const t = k / steps, s = 1 - t, A = s * s * s, B = 3 * s * s * t, C = 3 * s * t * t, D = t * t * t;
      pts.push([A * p[0] + B * g[0] + C * g[2] + D * g[4], A * p[1] + B * g[1] + C * g[3] + D * g[5]]);
    }
    p = g.slice(-2);
    pts.push(p);
  }
  if (pts.length > 1 && pts[0][0] === p[0] && pts[0][1] === p[1]) pts.pop();
  return pts;
}

export function toEMF(vec, o) {
  const S = 32, recs = [], q = (v) => Math.round(v * S);
  let bytes = 88;
  const rec = (type, ...v) => { const r = [type, 8 + v.length * 4, ...v]; recs.push(r); bytes += r[1]; };
  const B = [0, 0, vec.w * S, vec.h * S];
  rec(17, 8); rec(10, 0, 0); rec(9, vec.w * S, vec.h * S); rec(12, 0, 0); rec(11, vec.w, vec.h);
  rec(19, 1);
  rec(37, 0x80000008);
  const ref = (c) => c[0] | (c[1] << 8) | (c[2] << 16);
  for (const s of opaque(layers(vec, o))) {
    if (s.color) { rec(39, 1, 0, ref(s.color), 0); rec(37, 1); }
    if (s.line) { rec(38, 2, 0, q(s.width), 0, ref(s.line)); rec(37, 2); }
    rec(59);
    draw(s.loops, (x, y) => rec(27, q(x), q(y)), (x, y) => rec(54, q(x), q(y)), (...p) => rec(5, ...B, 3, ...p.map(q)), () => rec(61));
    rec(60);
    rec(s.color && s.line ? 63 : s.line ? 64 : 62, ...B);
    if (s.color) { rec(37, 0x80000000); rec(40, 1); }
    if (s.line) { rec(37, 0x80000008); rec(40, 2); }
  }
  rec(14, 0, 16, 20);
  const buf = new ArrayBuffer(bytes), d = new DataView(buf);
  let p = 0;
  const put = (v) => { d.setUint32(p, v >>> 0, true); p += 4; };
  // Header: 96 dpi reference device, frame in 0.01 mm.
  [1, 88, 0, 0, vec.w - 1, vec.h - 1, 0, 0, Math.round((vec.w * 2540) / 96), Math.round((vec.h * 2540) / 96),
    0x464d4520, 0x10000, bytes, recs.length + 1, 3, 0, 0, 0, 1920, 1080, 508, 286].forEach(put);
  for (const r of recs) r.forEach(put);
  return new Uint8Array(buf);
}

export const FORMATS = {
  svg: { mime: 'image/svg+xml', write: toSVG },
  pdf: { mime: 'application/pdf', write: toPDF },
  eps: { mime: 'application/postscript', write: toEPS },
  ai: { mime: 'application/pdf', write: toPDF }, // Illustrator's own files are PDF based
  dxf: { mime: 'image/vnd.dxf', write: toDXF },
  emf: { mime: 'image/emf', write: toEMF },
};
