// Lightweight client-side helpers for instant segment editing (Zap, Fill, Defaults).
// Heavy tracing/segmentation runs on the native multi-core Rust backend (/api/engine/*).

export function defaults(type, quality) {
  const q = { high: 0, medium: 1, low: 2 }[quality] ?? 0;
  if (type === 'photo')
    return { aa: false, sensitivity: 1, complexity: [80, 55, 25][q], minPixels: 0, cluster: false, smooth: [35, 45, 60][q], corners: false, nodes: [70, 55, 35][q] };
  if (type === 'alias')
    return { aa: false, sensitivity: [2, 1, 0][q], complexity: [95, 65, 35][q], minPixels: 0, cluster: true, smooth: [30, 45, 65][q], corners: true, nodes: [60, 50, 40][q] };
  return { aa: true, sensitivity: [2, 1, 0][q], complexity: [92, 65, 35][q], minPixels: 0, cluster: true, smooth: [5, 25, 55][q], corners: true, nodes: [88, 70, 50][q] };
}

export function regionAt(lab, w, h, start) {
  const l = lab[start], seen = new Uint8Array(w * h), st = [start], out = [];
  seen[start] = 1;
  while (st.length) {
    const i = st.pop(), x = i % w;
    out.push(i);
    for (const j of [x ? i - 1 : -1, x + 1 < w ? i + 1 : -1, i - w, i + w])
      if (j >= 0 && j < seen.length && !seen[j] && lab[j] === l) { seen[j] = 1; st.push(j); }
  }
  return out;
}

function dissolve(lab, w, h, pixels, colors, px, s = 1) {
  let todo = pixels;
  const self = lab[pixels[0]];
  const inside = new Set(pixels);
  const iw = Math.round(w / s);
  while (todo.length) {
    const next = [], set = [];
    for (const i of todo) {
      const x = i % w, y = (i / w) | 0;
      const p = (((y / s) | 0) * iw + ((x / s) | 0)) * 4;
      let best = -1, bd = Infinity;
      for (const j of [x ? i - 1 : -1, x + 1 < w ? i + 1 : -1, y ? i - w : -1, y + 1 < h ? i + w : -1]) {
        if (j < 0 || inside.has(j) || lab[j] === self) continue;
        const c = colors[lab[j]];
        const a = px[p + 3] / 255, ca = c[3] / 255;
        const d = (px[p] * a - c[0] * ca) ** 2 + (px[p + 1] * a - c[1] * ca) ** 2 + (px[p + 2] * a - c[2] * ca) ** 2 + (px[p + 3] - c[3]) ** 2;
        if (d < bd) { bd = d; best = lab[j]; }
      }
      if (best < 0) next.push(i); else set.push(i, best);
    }
    if (!set.length) return false;
    for (let k = 0; k < set.length; k += 2) { lab[set[k]] = set[k + 1]; inside.delete(set[k]); }
    todo = next;
  }
  return true;
}

export const zap = (seg, px, i) => dissolve(seg.lab, seg.w, seg.h, regionAt(seg.lab, seg.w, seg.h, i), seg.colors, seg.px || px, seg.s || 1);
export function fill(seg, i, color) { for (const p of regionAt(seg.lab, seg.w, seg.h, i)) seg.lab[p] = color; }
