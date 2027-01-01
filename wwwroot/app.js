import { createAIController } from './ai.js';
import { Editor, ink, pathOf } from './edit.js';
import { defaults, fill, zap } from './engine_ops.js';
import { FORMATS, layers, svgPath, toSVG } from './export.js';
import { bounds, mapLoops, move, SHAPES, scale, times } from './geometry.js';
import { readPSD } from './psd.js';
import { play, setSounds, sounds } from './sound.js';
import { receive, refuse } from './upload.js';
import { $, ask, button, check, h, icon, iconButton, lang, langMeta, LANGS, menu, section, seg, select, setLang, store, t } from './ui.js';

const hex = (c) => '#' + c.slice(0, 3).map((v) => v.toString(16).padStart(2, '0')).join('');
const count = (n, k) => (lang === 'ar' ? `${t(k)}: ${n}` : `${n} ${t(k)}`);
const unhex = (s) => [1, 3, 5].map((i) => parseInt(s.slice(i, i + 2), 16));
const token = document.querySelector('meta[name=token]')?.content || '';
const IS_WEB = !token || token === '__TOKEN__' || document.querySelector('meta[name=vectorin-mode]')?.content === 'web';
const RELEASES_URL = 'https://github.com/jaiz-lana/vectorin/releases/latest';
const sessionId = (typeof crypto !== 'undefined' && crypto.randomUUID)
  ? crypto.randomUUID()
  : Math.random().toString(36).slice(2) + Date.now().toString(36);
const batchSessionId = 'batch-' + sessionId;

async function api(path, body, contentType) {
  const headers = { 'X-Token': token };
  if (contentType) headers['Content-Type'] = contentType;
  const r = await fetch('/api/' + path, { method: body !== undefined ? 'POST' : 'GET', headers, body });
  if (!r.ok) throw new Error((await r.text()) || String(r.status));
  return r;
}

function bytesToBase64(bytes) {
  let bin = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    bin += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
  }
  return btoa(bin);
}

/* ---------- native multi-core Rust engine client ---------- */

async function readNdjsonStream(resp, onStage) {
  const reader = resp.body.getReader();
  const dec = new TextDecoder();
  let buf = '';
  let last = null;
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    buf += dec.decode(value, { stream: true });
    let nl;
    while ((nl = buf.indexOf('\n')) >= 0) {
      const line = buf.slice(0, nl).trim();
      buf = buf.slice(nl + 1);
      if (!line) continue;
      const msg = JSON.parse(line);
      if (msg.stage) onStage?.(msg.stage, msg.part);
      else last = msg;
    }
  }
  if (buf.trim()) {
    const msg = JSON.parse(buf.trim());
    if (msg.stage) onStage?.(msg.stage, msg.part);
    else last = msg;
  }
  if (last?.cancelled) throw new DOMException('cancelled', 'AbortError');
  return last;
}

class RustEngine {
  #ctrl = null;
  #sid;

  constructor(sid = sessionId) {
    this.#sid = sid;
  }

  async uploadImage(px, w, h) {
    const r = await fetch(`/api/engine/image?w=${w}&h=${h}`, {
      method: 'POST',
      headers: { 'X-Token': token, 'Content-Type': 'application/octet-stream' },
      body: px,
    });
    if (!r.ok) throw new Error((await r.text()) || String(r.status));
    return (await r.json()).imageId;
  }

  async deleteImage(imageId) {
    if (!imageId) return;
    try {
      await fetch(`/api/engine/image/${encodeURIComponent(imageId)}`, {
        method: 'DELETE',
        headers: { 'X-Token': token },
      });
    } catch { /* ignore cleanup errors */ }
  }

  async analyze(imageId, alphaOpts = {}) {
    const r = await api('engine/analyze', JSON.stringify({ imageId, alphaOpts }), 'application/json');
    return r.json();
  }

  async segment(imageId, options, onStage, independent = false) {
    if (!independent) this.cancel();
    const ctrl = new AbortController();
    if (!independent) this.#ctrl = ctrl;
    const resp = await fetch('/api/engine/segment', {
      method: 'POST',
      headers: { 'X-Token': token, 'Content-Type': 'application/json' },
      body: JSON.stringify({ imageId, options, independent, sessionId: this.#sid }),
      signal: ctrl.signal,
    });
    if (!resp.ok) throw new Error((await resp.text()) || String(resp.status));
    const meta = await readNdjsonStream(resp, onStage);
    if (!meta?.done) throw new Error('Segmentation ended unexpectedly');
    if (independent) return meta; // batch skips pulling raw lab bytes
    const labResp = await fetch(`/api/engine/seg/${encodeURIComponent(meta.segId)}/lab`, {
      headers: { 'X-Token': token },
      signal: ctrl.signal,
    });
    if (!labResp.ok) throw new Error('Could not fetch segment labels');
    const labBuf = await labResp.arrayBuffer();
    return {
      segId: meta.segId,
      w: meta.w,
      h: meta.h,
      s: meta.s,
      colors: meta.colors,
      lab: new Int32Array(labBuf),
      hasSure: meta.hasSure,
      downscaled: meta.downscaled || null,
    };
  }

  async syncSeg(seg) {
    if (!seg?.segId) return;
    const bytes = new Uint8Array(seg.lab.buffer, seg.lab.byteOffset, seg.lab.byteLength);
    const r = await fetch(`/api/engine/seg/${encodeURIComponent(seg.segId)}`, {
      method: 'PUT',
      headers: { 'X-Token': token, 'Content-Type': 'application/json' },
      body: JSON.stringify({ colors: seg.colors, labBase64: bytesToBase64(bytes) }),
    });
    if (!r.ok) throw new Error((await r.text()) || String(r.status));
  }

  async trace(imageId, segId, options, onStage, independent = false) {
    if (!independent) this.cancel();
    const ctrl = new AbortController();
    if (!independent) this.#ctrl = ctrl;
    const resp = await fetch('/api/engine/trace', {
      method: 'POST',
      headers: { 'X-Token': token, 'Content-Type': 'application/json' },
      body: JSON.stringify({ imageId, segId, options, independent, sessionId: this.#sid }),
      signal: ctrl.signal,
    });
    if (!resp.ok) throw new Error((await resp.text()) || String(resp.status));
    const msg = await readNdjsonStream(resp, onStage);
    if (!msg?.done) throw new Error('Tracing ended unexpectedly');
    return msg.result;
  }

  cancel() {
    if (this.#ctrl) {
      this.#ctrl.abort();
      this.#ctrl = null;
      api('engine/cancel', JSON.stringify({ sessionId: this.#sid }), 'application/json').catch(() => {});
    }
  }
}

class WasmWorkerEngine {
  #worker = null;
  #seq = 0;
  #pending = new Map();
  #lastImage = null;
  #lastSeg = null;
  #imageId = null;

  #ensureWorker() {
    if (!this.#worker) {
      this.#worker = new Worker(new URL('./wasm_worker.js', import.meta.url), { type: 'module' });
      this.#worker.onmessage = (ev) => {
        const msg = ev.data;
        const job = this.#pending.get(msg.id);
        if (!job) return;
        if (msg.progress) {
          job.onStage?.(msg.progress.stage, msg.progress.part);
          return;
        }
        this.#pending.delete(msg.id);
        if (msg.ok) job.resolve(msg.data);
        else job.reject(new Error(msg.error || 'WASM error'));
      };
      this.#worker.onerror = (err) => {
        const error = new Error(err.message || 'WASM Worker crashed');
        for (const job of this.#pending.values()) job.reject(error);
        this.#pending.clear();
        this.#worker?.terminate();
        this.#worker = null;
      };
    }
    return this.#worker;
  }

  #call(op, args, onStage, transfer = []) {
    const worker = this.#ensureWorker();
    const id = ++this.#seq;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject, onStage });
      worker.postMessage({ id, op, args }, transfer);
    });
  }

  async uploadImage(px, w, h) {
    const copy = new Uint8Array(px.buffer ? px.slice() : px);
    this.#lastImage = { px: copy, w, h };
    this.#lastSeg = null;
    const tx = copy.slice();
    const id = await this.#call('upload', { px: tx, w, h }, null, [tx.buffer]);
    this.#imageId = id;
    return id;
  }

  async deleteImage(imageId) {
    if (!imageId || !this.#worker) return;
    if (this.#imageId === imageId) {
      this.#lastImage = null;
      this.#lastSeg = null;
      this.#imageId = null;
    }
    try { await this.#call('delete', { imageId }); } catch {}
  }

  async #ensureImage(imageId) {
    if (this.#imageId === imageId && this.#worker) return imageId;
    if (this.#lastImage) {
      const tx = this.#lastImage.px.slice();
      const id = await this.#call('upload', { px: tx, w: this.#lastImage.w, h: this.#lastImage.h }, null, [tx.buffer]);
      this.#imageId = id;
      return id;
    }
    return imageId;
  }

  async analyze(imageId, alphaOpts = {}) {
    const id = await this.#ensureImage(imageId);
    return this.#call('analyze', { imageId: id, alphaOpts });
  }

  async segment(imageId, options, onStage) {
    this.cancel();
    const id = await this.#ensureImage(imageId);
    const seg = await this.#call('segment', { imageId: id, options }, onStage);
    this.#lastSeg = seg;
    return seg;
  }

  async syncSeg(seg) {
    if (!seg?.segId) return;
    this.#lastSeg = seg;
    await this.#call('put_seg', { segId: seg.segId, colors: seg.colors, lab: seg.lab });
  }

  async trace(imageId, segId, options, onStage) {
    this.cancel();
    const id = await this.#ensureImage(imageId);
    let sid = segId;
    if (!this.#worker) sid = this.#lastSeg?.segId || segId;
    try {
      return await this.#call('trace', { imageId: id, segId: sid, options }, onStage);
    } catch (e) {
      if (e?.message?.includes('Segment not found') && this.#lastSeg) {
        const seg = await this.#call('segment', { imageId: id, options }, onStage);
        this.#lastSeg = seg;
        return this.#call('trace', { imageId: id, segId: seg.segId, options }, onStage);
      }
      throw e;
    }
  }

  cancel() {
    if (this.#pending.size > 0 && this.#worker) {
      for (const job of this.#pending.values()) job.reject(new DOMException('cancelled', 'AbortError'));
      this.#pending.clear();
      this.#worker.terminate();
      this.#worker = null;
      this.#imageId = null;
    }
  }
}

const engine = IS_WEB ? new WasmWorkerEngine() : new RustEngine();
const cancelled = (e) => e?.name === 'AbortError';
const STAGE = { palette: 'sPalette', segments: 'sSegments', refine: 'sRefine', paths: 'sPaths', curves: 'sCurves' };

/* ---------- state ---------- */

const S = {
  img: null, // { name, w, h, px, canvas, imageId }
  info: null, o: null, seg: null, segCanvas: null, vec: null, home: false, saved: null,
  mode: store.get('mode', 'auto'), layer: 'vector', held: null, paths: false, split: 0.5,
  z: 1, x: 0, y: 0, editing: false, tool: 'pan', color: 0, base: null, undo: [], redo: [], edited: false,
  swatch: -1, sample: null, stale: false, auto: true, need: null, dir: null, load: 0,
  tab: 'trace', grid: store.get('grid', true), theme: store.get('theme', 'dark'), size: store.get('size', 1), quiet: false, space: false, layTop: 0,
};
const X = { format: 'svg', mode: 'stacked', stroke: true, dxf: 'splines', scale: 1, ...store.get('export', {}) };
const exportOpts = (vec) => ({ mode: X.mode, stroke: X.stroke ? +(0.3 * Math.max(1, Math.max(vec.w, vec.h) / 1000)).toFixed(2) : 0, dxf: X.dxf === 'splines' ? 'splines' : 'lines', dxfDetail: +X.dxf || 8 });
const E = new Editor(S, { changed: () => { scheduleDraftSave(); render(!S.quiet); }, redraw: () => draw(), askText: (p) => openText(p) });

/* ---------- live metrics & draft recovery ---------- */

let metricsCache = { ref: null, nodes: 0, svgBytes: 0 };
function countNodes(objects) {
  let n = 0;
  for (const o of objects) for (const l of o.loops) n += l.segs.length;
  return n;
}
function liveMetrics() {
  if (!S.vec) return { nodes: 0, svgBytes: 0 };
  if (metricsCache.ref !== E.objects) {
    const nodes = countNodes(E.objects);
    let svgBytes = 0;
    try {
      svgBytes = toSVG(out(), exportOpts(S.vec)).length;
    } catch { svgBytes = 0; }
    metricsCache = { ref: E.objects, nodes, svgBytes };
  }
  return metricsCache;
}
const fmtBytes = (b) => (b < 1024 ? `${b} B` : b < 1048576 ? `${(b / 1024).toFixed(1)} KB` : `${(b / 1048576).toFixed(2)} MB`);

const DRAFT_KEY = 'vectorin_draft_v1';
let draftTimer = 0;
function clearDraft() {
  clearTimeout(draftTimer);
  try { localStorage.removeItem(DRAFT_KEY); } catch {}
  const b = $('draftBanner');
  if (b) b.hidden = true;
}
function scheduleDraftSave() {
  clearTimeout(draftTimer);
  if (!S.vec || !E.edited) return;
  draftTimer = setTimeout(() => {
    try {
      const payload = JSON.stringify({
        format: 'vectorin-project',
        version: 1,
        name: S.img?.name || 'untitled',
        w: S.vec.w,
        h: S.vec.h,
        options: S.o,
        exportOpts: X,
        objects: E.objects,
      });
      if (payload.length < 1_500_000) localStorage.setItem(DRAFT_KEY, payload);
    } catch { /* ignore quota errors */ }
  }, 1500);
}
function applyProjectData(data, fallbackName = 'project') {
  if (!data || data.format !== 'vectorin-project' || !Array.isArray(data.objects)) {
    throw new Error('Not a valid .vectorin project file');
  }
  const w = Math.max(16, Math.round(data.w || 1024));
  const hh = Math.max(16, Math.round(data.h || 1024));
  ensureBlankCanvas(w, hh);
  S.img.name = data.name || fallbackName;
  if (data.options && typeof data.options === 'object') S.o = { ...S.o, ...data.options };
  if (data.exportOpts && typeof data.exportOpts === 'object') {
    Object.assign(X, data.exportOpts);
    store.set('export', X);
  }
  E.commit(data.objects, new Set());
  S.saved = E.objects;
  S.home = false;
  resize(); fit(); render();
}
const out = () => (E.edited ? { w: S.vec.w, h: S.vec.h, objects: E.objects } : S.vec);
const unsaved = () => (E.edited || S.edited) && S.saved !== E.objects;
const ALL = [...Object.keys(FORMATS), 'png', 'jpg'];
const optionsFor = (info) => ({
  type: info.type, quality: info.quality, colorMode: 'flex', nColors: info.suggested, palette: null,
  alpha: 'keep', background: [255, 255, 255], removeBg: 'none', precise: store.get('precise', true), ...defaults(info.type, info.quality),
});

let toastTimer;
function toast(msg) {
  const e = $('toast');
  e.textContent = msg; e.hidden = false;
  e.hidePopover?.(); e.showPopover?.();
  clearTimeout(toastTimer); toastTimer = setTimeout(() => (e.hidden = true), 6000);
}
const REACH = { loading: [0.02, 0.05], analyzing: [0.05, 0.12], sPalette: [0.12, 0.2], sSegments: [0.2, 0.4], sRefine: [0.4, 0.75], sPaths: [0.75, 0.85], sCurves: [0.85, 0.99] };
let row = null;
function busy(key, part) {
  if (row && !row.done) { if (key) { const [a, b] = REACH[key]; row.step(t(key), a + (b - a) * (part || 0)); } else { row.remove(); row = null; } }
  $('busy').hidden = !key; $('state').className = key ? 'working' : ''; $('stateText').textContent = t(key ? 'working' : 'ready'); if (key) $('busyText').textContent = t(key) + (part === undefined ? '' : ` ${Math.round(part * 100)}%`);
}
const guard = (fn) => async (...a) => { try { return await fn(...a); } catch (e) { if (!cancelled(e)) { console.error(e); toast(t('failed') + e.message); } } };

/* ---------- AI Vector integration ---------- */

function ensureBlankCanvas(w, hh) {
  const cw = Math.max(64, Math.round(w || 1024));
  const ch = Math.max(64, Math.round(hh || 1024));
  const canvas = document.createElement('canvas');
  canvas.width = cw; canvas.height = ch;
  S.img = { name: 'vectorin-ai', w: cw, h: ch, px: null, canvas, imageId: null };
  S.vec = { w: cw, h: ch, shapes: [], nodes: 0 };
  S.info = { type: 'aa', quality: 'high', hasAlpha: true, palettes: [], suggested: 4 };
  S.o = optionsFor(S.info);
  S.layer = 'vector';
  S.home = false;
  E.size = [cw, ch];
  resize(); fit();
}

function applyTraceOptionsFromAI(patch) {
  if (!S.o || !patch) return;
  const needSeg = ['type', 'quality', 'colorMode', 'nColors', 'complexity', 'removeBg', 'alpha'].some((k) => patch[k] !== undefined);
  Object.assign(S.o, patch);
  if (patch.type || patch.quality) {
    Object.assign(S.o, defaults(S.o.type, S.o.quality), patch);
  }
  changed(needSeg ? 'segment' : 'trace');
  render();
}

const aiCtrl = createAIController({
  api,
  S,
  E,
  exportOpts,
  ensureCanvas: ensureBlankCanvas,
  applyTraceOptions: applyTraceOptionsFromAI,
  toast,
  render,
  ask,
  openSettings: () => { $('settingsWin').showModal(); renderSettings(); },
});

/* ---------- loading ---------- */

async function decode(file) {
  const ext = file.name.split('.').pop().toLowerCase();
  let src;
  if (ext === 'psd') {
    const data = readPSD(await file.arrayBuffer());
    src = document.createElement('canvas');
    src.width = data.width; src.height = data.height;
    src.getContext('2d').putImageData(data, 0, 0);
  } else if (ext === 'svg') {
    src = new Image();
    src.src = URL.createObjectURL(file);
    await src.decode();
  } else {
    try { src = await createImageBitmap(file); }
    catch { src = await createImageBitmap(await (await api('decode', file)).blob()); }
  }
  let w = src.width, hh = src.height;
  if (!w || !hh) throw new Error(file.name);
  const MAX = IS_WEB ? 2e6 : 16e6, k = Math.min(1, Math.sqrt(MAX / (w * hh)));
  w = Math.max(1, Math.floor(w * k)); hh = Math.max(1, Math.floor(hh * k));
  const canvas = document.createElement('canvas');
  canvas.width = w; canvas.height = hh;
  const g = canvas.getContext('2d', { willReadFrequently: true });
  g.imageSmoothingQuality = 'high';
  g.drawImage(src, 0, 0, w, hh);
  return { name: file.name.replace(/\.[^.]+$/, '') || 'image', w, h: hh, px: g.getImageData(0, 0, w, hh).data, canvas, shrunk: k < 1, imageId: null };
}

function setImage(img) {
  clearTimeout(timer);
  if (S.img?.imageId && S.img.imageId !== img.imageId) engine.deleteImage(S.img.imageId);
  E.clear();
  Object.assign(S, { img, o: null, info: null, seg: null, vec: null, segCanvas: null, undo: [], redo: [], edited: false, editing: false, tool: 'pan', swatch: -1, stale: false, layer: 'bitmap', home: !!row, fresh: !!row, saved: null, tab: 'trace' });
  render(); fit();
}
function home(on) { S.home = on; if (on) $('toast').hidden = true; render(); if (!on && S.fresh) { S.fresh = false; resize(); fit(); } $(on ? 'btnOpen2' : 'view').focus(); }

async function load(file) {
  if (unsaved() && !(await ask(t('loseEdits'), t('discard')))) return;
  if (file.name.toLowerCase().endsWith('.vectorin')) {
    try {
      const data = JSON.parse(await file.text());
      applyProjectData(data, file.name.replace(/\.vectorin$/i, ''));
      clearDraft();
    } catch (e) {
      toast(t('badProject') + e.message);
    }
    return;
  }
  const id = ++S.load;
  engine.cancel();
  row?.remove();
  row = $('empty').hidden ? null : receive(file);
  busy('loading');
  let img;
  try { img = await decode(file); }
  catch (e) { if (id === S.load) { const start = !!row; busy(null); (start ? refuse : toast)(t('badImage') + file.name); } console.error(e); return; }
  if (id !== S.load) return;
  if (img.shrunk) toast(IS_WEB ? `${t('webLimitShrunk')}${img.w} × ${img.h})` : `${t('shrunk')}${img.w} × ${img.h}`);
  setImage(img);
  row?.show(img.canvas);
  try {
    busy('analyzing');
    img.imageId = await engine.uploadImage(img.px, img.w, img.h);
    if (id !== S.load) { engine.deleteImage(img.imageId); return; }
    S.info = await engine.analyze(img.imageId);
    S.o = optionsFor(S.info);
    S.layer = 'vector';
    render(); resize(); fit();
    await process('segment');
    if (id === S.load && S.vec && !S.stale) play('done');
  } catch (e) { if (!cancelled(e)) { busy(null); toast(t('failed') + e.message); } }
}

/* ---------- processing ---------- */

async function process(from) {
  const { img, o } = S;
  if (!img?.imageId || !o) return;
  if (S.need === 'segment') from = 'segment';
  S.need = from;
  S.stale = true;
  const stage = (s, part) => busy(STAGE[s], part);
  try {
    if (from === 'segment' || !S.seg) {
      const segData = await engine.segment(img.imageId, o, stage);
      if (S.edited) { pushUndo(); toast(t('editsKept')); }
      S.edited = false;
      setSeg(segData);
      if (segData.downscaled) toast(t('preciseOptimized'));
      S.base = { lab: segData.lab.slice(), colors: segData.colors.map((c) => c.slice()) };
      S.need = 'trace';
    } else if (S.edited) {
      await engine.syncSeg(S.seg);
    }
    S.vec = await engine.trace(img.imageId, S.seg.segId, o, stage);
    S.need = null; S.stale = false;
    if (E.load(S.vec, exportOpts(S.vec))) toast(t('docKept'));
    if (row && !row.done) { const mine = row; mine.finish(() => { if (row === mine) row = null; if (S.home) home(false); }); }
    busy(null); render();
  } catch (e) {
    if (cancelled(e)) return;
    busy(null); toast(t('failed') + e.message); render();
  }
}
let timer;
function changed(from) {
  if (S.need !== 'segment') S.need = from;
  S.stale = true;
  clearTimeout(timer);
  if (S.auto) timer = setTimeout(() => process(from), from === 'trace' ? 140 : 260);
  else { engine.cancel(); busy(null); }
  render(false);
}

function setSeg(segData) {
  S.seg = segData;
  const { w, h: hh, lab, colors } = segData, im = new ImageData(w, hh), u = new Uint32Array(im.data.buffer);
  const pal = Uint32Array.from(colors, (c) => (((c[3] ?? 255) << 24) | (c[2] << 16) | (c[1] << 8) | c[0]) >>> 0);
  for (let i = 0; i < lab.length; i++) u[i] = pal[lab[i]];
  const c = document.createElement('canvas');
  c.width = w; c.height = hh;
  c.getContext('2d').putImageData(im, 0, 0);
  S.segCanvas = c;
  if (S.color >= colors.length) S.color = 0;
}

/* ---------- canvas ---------- */

const cv = $('view'), g = cv.getContext('2d');
let dpr = 1, queued = false, checker;
function resize() {
  dpr = devicePixelRatio;
  const r = $('stage').getBoundingClientRect();
  cv.width = Math.round(r.width * dpr); cv.height = Math.round(r.height * dpr);
  draw();
}
function draw() { if (!queued) { queued = true; requestAnimationFrame(() => { queued = false; paint(); }); } }
const currentLayer = () => S.held || S.layer;

const OVER = '#ff6a3d';
const sheet = document.createElement('canvas');
let sheetKey = [];
function drawing(world) {
  const { w, h: hh } = S.img, gap = exportOpts(S.vec).stroke, moved = E.tool === 'node' ? E.draft : null;
  const key = [E.objects, E.live, moved, S.z, S.x, S.y, cv.width, cv.height, dpr, gap];
  if (key.some((v, i) => v !== sheetKey[i])) {
    sheetKey = key;
    sheet.width = cv.width; sheet.height = cv.height;
    const q = sheet.getContext('2d');
    q.setTransform(S.z * dpr, 0, 0, S.z * dpr, S.x * dpr, S.y * dpr);
    q.beginPath(); q.rect(0, 0, w, hh); q.clip(); q.lineJoin = 'round';
    for (const o of E.objects) {
      if (o.hidden) continue;
      const mine = !o.locked && E.sel.has(o.id), live = mine && E.live, p = pathOf(mine && moved ? moved : o.loops), own = o.line && o.width;
      if (live) { q.save(); q.transform(...live); }
      const seam = !own && gap && o.color && o.traced && o.opacity === 1, k = live ? Math.sqrt(Math.abs(live[0] * live[3] - live[1] * live[2])) || 1 : 1;
      ink(q, p, { color: o.color, line: own ? o.line : seam ? o.color : null, width: (own ? o.width : Math.max(gap, 0.8 / S.z / dpr)) / k, opacity: o.opacity });
      if (live) q.restore();
    }
  }
  g.setTransform(1, 0, 0, 1, 0, 0); g.drawImage(sheet, 0, 0); world();
}

function paint() {
  const W = cv.width / dpr, H = cv.height / dpr;
  g.setTransform(1, 0, 0, 1, 0, 0);
  g.clearRect(0, 0, cv.width, cv.height);
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  if (S.grid) {
    const z = S.img && !S.home ? S.z : 1, step = z * 2 ** Math.ceil(Math.log2(32 / z)), from = (v) => ((v % step) + step) % step;
    g.beginPath(); g.lineWidth = 1; g.strokeStyle = S.theme === 'dark' ? '#ffffff12' : '#00000012';
    for (let x = from(S.img && !S.home ? S.x : 0); x < W; x += step) { g.moveTo(Math.round(x) + 0.5, 0); g.lineTo(Math.round(x) + 0.5, H); }
    for (let y = from(S.img && !S.home ? S.y : 0); y < H; y += step) { g.moveTo(0, Math.round(y) + 0.5); g.lineTo(W, Math.round(y) + 0.5); }
    g.stroke();
  }
  if (!S.img || S.home) return;
  const { w, h: hh } = S.img;
  const world = () => g.setTransform(S.z * dpr, 0, 0, S.z * dpr, S.x * dpr, S.y * dpr);
  if (!checker) {
    const c = document.createElement('canvas'); c.width = 16; c.height = 16;
    const k = c.getContext('2d');
    k.fillStyle = '#fff'; k.fillRect(0, 0, 16, 16); k.fillStyle = '#e4e4e6'; k.fillRect(0, 0, 8, 8); k.fillRect(8, 8, 8, 8);
    checker = g.createPattern(c, 'repeat');
  }
  g.fillStyle = checker;
  g.fillRect(S.x, S.y, w * S.z, hh * S.z);
  const raster = (c) => { world(); g.imageSmoothingEnabled = S.z < 1; g.drawImage(c, 0, 0, w, hh); };
  const layer = currentLayer();
  if (layer === 'segments') raster(S.segCanvas || S.img.canvas);
  else if (layer === 'bitmap' || !S.vec) raster(S.img.canvas);
  else drawing(world);
  if (layer === 'compare') {
    const sx = W * S.split;
    g.save(); g.setTransform(dpr, 0, 0, dpr, 0, 0); g.beginPath(); g.rect(0, 0, sx, H); g.clip();
    g.fillStyle = checker; g.fillRect(S.x, S.y, w * S.z, hh * S.z);
    raster(S.img.canvas); g.restore();
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.fillStyle = OVER; g.fillRect(sx - 1, 0, 2, H);
    g.beginPath(); g.arc(sx, H / 2, 11, 0, 7); g.fill();
    g.fillStyle = '#1b0d07'; g.beginPath(); g.moveTo(sx - 7, H / 2); g.lineTo(sx - 2, H / 2 - 4); g.lineTo(sx - 2, H / 2 + 4); g.moveTo(sx + 7, H / 2); g.lineTo(sx + 2, H / 2 - 4); g.lineTo(sx + 2, H / 2 + 4); g.fill();
  }
  if (S.paths && S.vec) {
    world();
    g.strokeStyle = OVER; g.lineWidth = 1.2 / S.z;
    const shown = E.objects.filter((o) => !o.hidden);
    for (const o of shown) g.stroke(pathOf(o.loops));
    if (S.z >= 2.5) {
      const r = 2.5 / S.z, x0 = -S.x / S.z, y0 = -S.y / S.z, x1 = x0 + W / S.z, y1 = y0 + H / S.z;
      g.fillStyle = '#fff'; g.lineWidth = 1 / S.z; g.beginPath();
      for (const s of shown) for (const l of s.loops) for (const q of l.segs) {
        const [x, y] = q.slice(-2);
        if (x >= x0 && x <= x1 && y >= y0 && y <= y1) g.rect(x - r, y - r, 2 * r, 2 * r);
      }
      g.fill(); g.stroke();
    }
  }
  if (canDraw()) E.paint(g, world, OVER);
  $('zoomText').textContent = Math.round(S.z * 100) + '%';
}
function fit() {
  if (!S.img) return;
  const W = cv.width / dpr, H = cv.height / dpr;
  S.z = Math.min(16, Math.max(0.05, Math.min((W - 60) / S.img.w, (H - 60) / S.img.h)));
  S.x = (W - S.img.w * S.z) / 2; S.y = (H - S.img.h * S.z) / 2;
  draw();
}
function zoomTo(z, cx = cv.width / dpr / 2, cy = cv.height / dpr / 2) {
  z = Math.min(64, Math.max(0.05, z));
  S.x = cx - ((cx - S.x) * z) / S.z; S.y = cy - ((cy - S.y) * z) / S.z; S.z = z;
  draw();
}

/* ---------- pointer tools ---------- */

const canDraw = () => !!S.vec && !S.home && !S.editing && S.swatch < 0 && currentLayer() === 'vector';
const at = (e) => { const r = cv.getBoundingClientRect(); return [(e.clientX - r.left - S.x) / S.z, (e.clientY - r.top - S.y) / S.z]; };
const pixelAt = (e) => {
  const r = cv.getBoundingClientRect(), x = Math.floor((e.clientX - r.left - S.x) / S.z), y = Math.floor((e.clientY - r.top - S.y) / S.z);
  return S.img && x >= 0 && y >= 0 && x < S.img.w && y < S.img.h ? [x, y] : null;
};
const cellAt = (e) => {
  const r = cv.getBoundingClientRect(), kx = S.seg.w / S.img.w, ky = S.seg.h / S.img.h;
  return Math.floor(((e.clientY - r.top - S.y) / S.z) * ky) * S.seg.w + Math.floor(((e.clientX - r.left - S.x) / S.z) * kx);
};
const nearSplit = (e) => currentLayer() === 'compare' && Math.abs(e.clientX - cv.getBoundingClientRect().left - cv.clientWidth * S.split) < 14;

const snapshot = () => ({ lab: S.seg.lab.slice(), colors: S.seg.colors.map((c) => c.slice()) });
function pushUndo(snap = snapshot()) {
  S.undo.push(snap); S.redo = [];
  const most = Math.min(20, Math.max(1, Math.floor(300e6 / snap.lab.byteLength)));
  while (S.undo.length > most) S.undo.shift();
}
function restore(snap) { setSeg({ ...S.seg, ...snap }); S.edited = true; changed('trace'); render(); }
function undo() { if (S.undo.length) { S.redo.push(snapshot()); restore(S.undo.pop()); } }
function redo() { if (S.redo.length) { S.undo.push(snapshot()); restore(S.redo.pop()); } }
function revert() { if (S.base) { pushUndo(); restore({ lab: S.base.lab.slice(), colors: S.base.colors.map((c) => c.slice()) }); S.edited = false; } }
function setTool(k) { S.tool = S.tool === k ? 'pan' : k; render(); }

function pencil([x0, y0], [x1, y1]) {
  const n = Math.max(Math.abs(x1 - x0), Math.abs(y1 - y0), 1), k = S.segCanvas.getContext('2d'), c = S.seg.colors[S.color], kx = S.seg.w / S.img.w, ky = S.seg.h / S.img.h;
  k.fillStyle = hex(c);
  for (let i = 0; i <= n; i++) {
    const x = Math.round(x0 + ((x1 - x0) * i) / n), y = Math.round(y0 + ((y1 - y0) * i) / n);
    const u0 = Math.floor(x * kx), v0 = Math.floor(y * ky), u1 = Math.max(u0 + 1, Math.floor((x + 1) * kx)), v1 = Math.max(v0 + 1, Math.floor((y + 1) * ky));
    for (let v = v0; v < v1; v++) S.seg.lab.fill(S.color, v * S.seg.w + u0, v * S.seg.w + u1);
    k[c[3] ? 'fillRect' : 'clearRect'](u0, v0, u1 - u0, v1 - v0);
  }
  draw();
}

let drag = null;
cv.onpointerdown = (e) => {
  if (!S.img || S.home || e.button > 1) return;
  cv.setPointerCapture(e.pointerId);
  const p = pixelAt(e), i = p && p[1] * S.img.w + p[0];
  if (e.button === 1 || S.space) { drag = { kind: 'pan', x: e.clientX - S.x, y: e.clientY - S.y }; return; }
  if (nearSplit(e)) { drag = { kind: 'split' }; return; }
  if (canDraw() && E.tool !== 'hand') { drag = { kind: 'edit' }; E.down(at(e), e); return; }
  if (e.button === 0 && p && S.swatch >= 0 && S.o?.colorMode === 'fixed' && S.img.px) {
    const c = [...S.img.px.slice(i * 4, i * 4 + 3)];
    S.sample = e.ctrlKey && S.sample ? { n: S.sample.n + 1, s: S.sample.s.map((v, k) => v + c[k]) } : { n: 1, s: c };
    S.o.palette[S.swatch] = S.sample.s.map((v) => Math.round(v / S.sample.n));
    changed('segment'); render();
    return;
  }
  if (e.button === 0 && p && S.editing && S.seg && S.tool !== 'pan') {
    const cell = cellAt(e);
    if (S.tool === 'pick') { S.color = S.seg.lab[cell]; S.tool = S.lastTool || 'pencil'; render(); return; }
    const before = snapshot();
    if (S.tool === 'pencil') { pencil(p, p); drag = { kind: 'pencil', p, before }; return; }
    if (S.tool === 'zap' && !zap(S.seg, S.img.px, cell)) { restoreQuiet(before); toast(t('zapNone')); return; }
    if (S.tool === 'fill') { if (S.seg.lab[cell] === S.color) return; fill(S.seg, cell, S.color); }
    commitEdit(before);
    return;
  }
  drag = { kind: 'pan', x: e.clientX - S.x, y: e.clientY - S.y };
};
function restoreQuiet(snap) { S.seg.lab = snap.lab; S.seg.colors = snap.colors; }
function commitEdit(before) { pushUndo(before); S.edited = true; setSeg(S.seg); changed('trace'); render(); }
cv.onpointermove = (e) => {
  const picking = S.swatch >= 0 && S.o?.colorMode === 'fixed';
  if (!S.img || S.home) { cv.style.cursor = ''; return; }
  const vector = canDraw() && E.tool !== 'hand' && !S.space && drag?.kind !== 'pan';
  cv.style.cursor = nearSplit(e) ? 'ew-resize' : vector ? E.cursor(at(e)) : picking || (S.editing && S.tool !== 'pan') ? 'crosshair' : drag?.kind === 'pan' ? 'grabbing' : 'grab';
  if (vector) { E.drag(at(e), e); return; }
  if (!drag) return;
  if (drag.kind === 'pan') { S.x = e.clientX - drag.x; S.y = e.clientY - drag.y; draw(); }
  else if (drag.kind === 'split') { S.split = Math.min(1, Math.max(0, (e.clientX - cv.getBoundingClientRect().left) / cv.clientWidth)); draw(); }
  else if (drag.kind === 'pencil') { const p = pixelAt(e); if (p) { pencil(drag.p, p); drag.p = p; } }
};
cv.onpointerup = cv.onpointercancel = () => {
  const d = drag; drag = null;
  if (d?.kind === 'pencil') commitEdit(d.before);
  if (d?.kind === 'edit') { if (S.tab === 'trace' && E.sel.size) S.tab = 'transform'; E.up(); if (E.sel.size && S.tab === 'trace') S.tab = 'transform'; render(); }
};
cv.ondblclick = (e) => {
  if (!canDraw()) return;
  const o = E.tool === 'select' && E.hit(at(e));
  if (o?.text && !o.locked) openText(null, o); else if (o && !o.locked) { E.select([o.id]); setVectorTool('node'); } else E.double(at(e));
};
cv.oncontextmenu = (e) => {
  e.preventDefault();
  if (!canDraw()) return;
  const o = E.hit(at(e));
  if (!E.sel.has(o?.id)) E.select(o ? [o.id] : []);
  menu({ x: e.clientX, y: e.clientY }, o ? [
    o.text ? { icon: 'text', label: t('editText'), run: () => openText(null, o), off: o.locked } : { icon: 'node', label: t('editPath'), run: () => setVectorTool('node'), off: o.locked },
    { icon: 'same', label: t('sameColor'), run: selectSame, off: !o.color }, '-',
    ...ORDER.map(([k, i, hint]) => ({ icon: i, label: t(i), hint, run: () => E.order(k) })), '-',
    { icon: o.locked ? 'unlock' : 'lock', label: t(o.locked ? 'unlock' : 'lock'), run: () => E.patch(o.id, { locked: !o.locked }) },
    { icon: 'copy', label: t('copy'), hint: 'Ctrl+D', run: () => E.duplicate(), off: !E.movable.length }, { icon: 'trash', label: t('trash'), hint: 'Delete', run: remove, off: !E.movable.length },
  ] : [{ icon: 'select', label: t('selectAll'), hint: 'Ctrl+A', run: selectAll }, { icon: 'fit', label: t('fitAll'), hint: 'Ctrl+0', run: fit }]);
};
cv.addEventListener('wheel', (e) => {
  e.preventDefault();
  if (!S.img || S.home) return;
  const r = cv.getBoundingClientRect();
  zoomTo(S.z * 2 ** (-e.deltaY / 400), e.clientX - r.left, e.clientY - r.top);
}, { passive: false });

/* ---------- cross-browser file & folder export ---------- */

const bitmapSize = (vec) => {
  const k = Math.min(+X.scale, Math.sqrt(2e8 / (vec.w * vec.h)));
  return { k, w: Math.round(vec.w * k), h: Math.round(vec.h * k) };
};
const sizeNote = (vec, format) => {
  const b = bitmapSize(vec);
  return FORMATS[format] || b.k >= X.scale ? '' : ` (${t('reduced')}${b.w} × ${b.h})`;
};
async function build(vec, format) {
  if (FORMATS[format]) return new Blob([FORMATS[format].write(vec, exportOpts(vec))], { type: FORMATS[format].mime });
  const { k, w, h: hh } = bitmapSize(vec), c = document.createElement('canvas');
  c.width = w; c.height = hh;
  const q = c.getContext('2d'), o = exportOpts(vec);
  if (format === 'jpg') { q.fillStyle = '#fff'; q.fillRect(0, 0, c.width, c.height); }
  q.scale(k, k); q.lineJoin = 'round';
  for (const s of layers(vec, o)) ink(q, new Path2D(svgPath(s.loops)), s);
  return new Promise((ok) => c.toBlob(ok, format === 'png' ? 'image/png' : 'image/jpeg', 0.95));
}
async function writeHandle(handle, blob) { const s = await handle.createWritable(); await s.write(blob); await s.close(); }
async function writeNew(dir, name, ext, blob) {
  // Native Rust folder handle fallback (Firefox / Safari)
  if (dir?.kind === 'rust-dir') {
    const r = await api(`save-to-folder?dirId=${encodeURIComponent(dir.id)}&name=${encodeURIComponent(name)}&ext=${encodeURIComponent(ext)}`, blob);
    return (await r.json()).name;
  }
  for (let n = 0; ; n++) {
    const full = `${name}${n ? ` (${n})` : ''}.${ext}`;
    try { await dir.getFileHandle(full); } catch (e) {
      if (e.name === 'TypeMismatchError') continue;
      if (e.name !== 'NotFoundError') throw e;
      await writeHandle(await dir.getFileHandle(full, { create: true }), blob);
      return full;
    }
  }
}
const pickDir = async () => {
  if (typeof showDirectoryPicker === 'function') {
    return showDirectoryPicker({ id: 'export', mode: 'readwrite' });
  }
  const r = await api('dialog/folder', '{}', 'application/json');
  const data = await r.json();
  if (data.cancelled) throw new DOMException('cancelled', 'AbortError');
  return { kind: 'rust-dir', id: data.id, name: data.name };
};
const saveAs = guard(async () => {
  if (!S.vec) return;
  const blob = await build(out(), X.format);
  const suggested = `${S.img.name}.${X.format}`;
  const now = E.objects;
  if (typeof showSaveFilePicker === 'function') {
    const mime = FORMATS[X.format]?.mime || (X.format === 'png' ? 'image/png' : 'image/jpeg');
    const handle = await showSaveFilePicker({ id: 'save', suggestedName: suggested, types: [{ description: X.format.toUpperCase(), accept: { [mime]: ['.' + X.format] } }] });
    await writeHandle(handle, blob);
    S.saved = now;
    clearDraft();
    toast(t('saved') + handle.name + sizeNote(S.vec, X.format));
    return;
  }
  if (IS_WEB) {
    const url = URL.createObjectURL(blob);
    const a = Object.assign(document.createElement('a'), { href: url, download: suggested });
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 10000);
    S.saved = now;
    clearDraft();
    toast(t('saved') + suggested + sizeNote(S.vec, X.format));
    return;
  }
  // Cross-browser native Rust save dialog (`rfd`)
  if (IS_WEB) {
    const url = URL.createObjectURL(blob);
    const a = Object.assign(document.createElement('a'), { href: url, download: suggested });
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 10000);
    S.saved = now;
    clearDraft();
    toast(t('projectSaved') + suggested);
    return;
  }
  try {
    const r = await api(`dialog/save?name=${encodeURIComponent(suggested)}`, blob);
    const data = await r.json();
    if (data.saved) {
      S.saved = now;
      clearDraft();
      toast(t('saved') + data.name + sizeNote(S.vec, X.format));
    }
  } catch {
    const url = URL.createObjectURL(blob);
    const a = Object.assign(document.createElement('a'), { href: url, download: suggested });
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 10000);
    S.saved = now;
    clearDraft();
    toast(t('saved') + suggested + sizeNote(S.vec, X.format));
  }
});
const saveProject = guard(async () => {
  if (!S.vec) return;
  const payload = JSON.stringify({
    format: 'vectorin-project',
    version: 1,
    name: S.img?.name || 'project',
    w: S.vec.w,
    h: S.vec.h,
    options: S.o,
    exportOpts: X,
    objects: E.objects,
  });
  const blob = new Blob([payload], { type: 'application/json' });
  const suggested = `${S.img?.name || 'project'}.vectorin`;
  const now = E.objects;
  if (typeof showSaveFilePicker === 'function') {
    const handle = await showSaveFilePicker({ id: 'project', suggestedName: suggested, types: [{ description: 'Vectorin Project', accept: { 'application/json': ['.vectorin'] } }] });
    await writeHandle(handle, blob);
    S.saved = now;
    clearDraft();
    toast(t('projectSaved') + handle.name);
    return;
  }
  if (IS_WEB) {
    const url = URL.createObjectURL(blob);
    const a = Object.assign(document.createElement('a'), { href: url, download: suggested });
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 10000);
    S.saved = now;
    clearDraft();
    toast(t('projectSaved') + suggested);
    return;
  }
  try {
    const r = await api(`dialog/save?name=${encodeURIComponent(suggested)}`, blob);
    const data = await r.json();
    if (data.saved) {
      S.saved = now;
      clearDraft();
      toast(t('projectSaved') + data.name);
    }
  } catch {
    const url = URL.createObjectURL(blob);
    const a = Object.assign(document.createElement('a'), { href: url, download: suggested });
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 10000);
    S.saved = now;
    clearDraft();
    toast(t('projectSaved') + suggested);
  }
});
const quickSave = guard(async () => {
  S.dir ||= await pickDir();
  const now = E.objects, name = await writeNew(S.dir, S.img.name, X.format, await build(out(), X.format));
  S.saved = now;
  clearDraft();
  toast(`${t('saved')}${S.dir.name}/${name}${sizeNote(S.vec, X.format)}`);
});
const openIn = guard(async () => { await api('open?name=' + encodeURIComponent(`${S.img.name}.${X.format}`), await build(out(), X.format)); const note = sizeNote(S.vec, X.format); if (note) toast(note); });

/* ---------- panel ---------- */

const slider = (key, from, max = 100) => {
  const outEl = h('output', {}, String(S.o[key]));
  return h('label', { class: 'slide' }, h('span', {}, t(key)), outEl,
    h('input', { type: 'range', min: 0, max, 'data-k': key, value: S.o[key], style: `--at:${(S.o[key] / max) * 100}%`, oninput: (e) => { outEl.textContent = S.o[key] = +e.target.value; e.target.style.setProperty('--at', `${(e.target.value / max) * 100}%`); changed(from); } }));
};
const TYPE_ART = {
  aa: '<path d="M6 38C8 20 20 8 38 6v32z" fill="#e29a55"/>',
  alias: '<path d="M6 38V26h6v-6h6v-6h8V8h12v30z" fill="#e29a55"/>',
  photo: '<rect y="26" width="44" height="18" fill="#567a5e"/><path d="M0 30 14 16l9 9 7-6 14 13v6H0z" fill="#3c5a52"/><circle cx="33" cy="11" r="5" fill="#f0b04a"/>',
};
function setType(type, quality) { Object.assign(S.o, { type, quality }, defaults(type, quality)); changed('segment'); render(); }
function setColors(colorMode, n) {
  S.swatch = -1; S.o.colorMode = colorMode;
  if (colorMode === 'fixed') { let k = Math.min(24, Math.max(1, n)); while (k > 1 && !S.info.palettes[k]) k--; S.o.nColors = k; S.o.palette = S.info.palettes[k]?.map((c) => c.slice()) || [[0, 0, 0]]; }
  else S.o.palette = null;
  changed('segment'); render();
}
const setAlpha = guard(async (patch) => {
  Object.assign(S.o, patch);
  S.need = 'segment'; S.stale = true;
  if (S.info.hasAlpha && S.img?.imageId) {
    const img = S.img, info = await engine.analyze(img.imageId, S.o);
    if (img === S.img) { S.info.palettes = info.palettes; if (S.o.colorMode === 'fixed') setColors('fixed', S.o.nColors); }
  }
  changed('segment'); render();
});

function colorSection() {
  const { o, info } = S, two = o.colorMode === 'fixed' && o.palette.length === 2;
  const kids = [seg('colorMode', [['flex', 'flex'], ['fixed', 'fixed'], ['two', 'two']], two ? 'two' : o.colorMode, (v) => setColors(v === 'flex' ? 'flex' : 'fixed', v === 'two' ? 2 : Math.max(3, info.suggested)))];
  if (o.colorMode === 'flex') {
    kids.push(h('p', { class: 'hint' }, t('flexHint')));
    if (S.mode === 'advanced' && o.type !== 'photo') kids.push(h('span', {}, t('sensitivity')), seg('sensitivity', [[0, 'low'], [1, 'medium'], [2, 'high']], o.sensitivity, (v) => { o.sensitivity = v; changed('segment'); render(); }));
  } else {
    const edit = (fn) => { fn(); o.nColors = o.palette.length; S.sample = null; changed('segment'); render(); };
    kids.push(h('p', { class: 'hint' }, t('palHint')),
      h('div', { class: 'swatches' }, ...o.palette.map((c, i) => button('sw' + i, '', () => { S.swatch = S.swatch === i ? -1 : i; S.sample = null; render(); }, { style: `background:${hex(c)}`, 'aria-label': hex(c), title: hex(c), 'aria-pressed': String(i === S.swatch) }))),
      h('div', { class: 'row' },
        button('add', t('addColor'), () => edit(() => { S.swatch = o.palette.push([128, 128, 128]) - 1; }), { disabled: o.palette.length >= 24 }),
        button('del', t('delColor'), () => edit(() => { o.palette.splice(S.swatch, 1); S.swatch = -1; }), { disabled: S.swatch < 0 || o.palette.length < 2 }),
        S.swatch >= 0 ? h('input', { type: 'color', 'aria-label': t('editColor'), title: t('editColor'), value: hex(o.palette[S.swatch]), onchange: (e) => edit(() => { o.palette[S.swatch] = unhex(e.target.value); }) }) : null),
      h('span', {}, t('quick')),
      h('div', { class: 'quick' }, ...(info.palettes || []).map((p, n) => p && n > 1 ? button('q' + n, '', () => setColors('fixed', n), { 'aria-pressed': String(JSON.stringify(p) === JSON.stringify(o.palette)) }) : null).filter(Boolean).map((b) => {
        const n = +b.dataset.k.slice(1);
        b.append(h('span', { class: 'n' }, String(n)), h('i', {}, ...info.palettes[n].map((c) => h('u', { style: `background:${hex(c)}` }))), n === info.suggested ? h('em', {}, t('recommended')) : '');
        return b;
      })));
  }
  return section('colors', ...kids);
}

const PRESETS = [
  ['logo', 'presetLogo', { type: 'aa', quality: 'high', colorMode: 'flex', palette: null, removeBg: 'none', precise: true, ...defaults('aa', 'high') }],
  ['sketch', 'presetSketch', { type: 'aa', quality: 'high', colorMode: 'fixed', removeBg: 'none', precise: true, ...defaults('aa', 'high'), nColors: 2 }],
  ['photo', 'presetPhoto', { type: 'photo', quality: 'medium', colorMode: 'flex', palette: null, removeBg: 'none', precise: false, ...defaults('photo', 'medium') }],
  ['pixel', 'presetPixel', { type: 'alias', quality: 'high', colorMode: 'flex', palette: null, removeBg: 'none', precise: false, ...defaults('alias', 'high') }],
];

function applyPreset(id) {
  const hit = PRESETS.find(([k]) => k === id);
  if (!hit || !S.o) return;
  const patch = structuredClone(hit[2]);
  if (id === 'sketch') {
    patch.palette = S.info?.palettes?.[2]?.map((c) => c.slice()) || [[0, 0, 0], [255, 255, 255]];
    patch.nColors = patch.palette.length;
  }
  S.preset = id;
  S.swatch = -1;
  Object.assign(S.o, patch);
  changed('segment');
  render();
}

function presetSection() {
  return section('presets', h('div', { class: 'presets' }, ...PRESETS.map(([k, label]) =>
    button('preset:' + k, t(label), () => applyPreset(k), { 'aria-pressed': String(S.preset === k) })
  )));
}

function traceTab() {
  const { o, mode } = S, list = [];
  if (mode === 'auto' || mode === 'basic') list.push(presetSection());
  if (o.type !== 'alias') list.push(section('accuracy', seg('precise', [[false, 'fast'], [true, 'best']], o.precise, (v) => { o.precise = v; store.set('precise', v); changed('segment'); render(); }), h('p', { class: 'hint' }, t('accuracyHint'))));
  if (mode === 'auto') {
    list.push(section('detected', h('p', {}, `${t(o.type)} · ${t(o.quality)} · ${o.colorMode === 'flex' ? t('flex') : count(o.palette.length, 'colorsN')}`), h('p', { class: 'hint' }, t('autoHint')),
      button('redetect', t('redetect'), () => { S.o = optionsFor(S.info); S.swatch = -1; changed('segment'); render(); })));
  } else {
    list.push(section('type', h('div', { class: 'types' }, ...['aa', 'alias', 'photo'].map((k) => button('type:' + k, '', () => setType(k, o.quality), { 'aria-pressed': String(k === o.type) })).map((b, i) => {
      const k = ['aa', 'alias', 'photo'][i];
      b.innerHTML = `<svg viewBox="0 0 44 44" aria-hidden="true">${TYPE_ART[k]}</svg>`;
      b.append(h('span', {}, h('b', {}, t(k)), h('small', {}, t(k + 'T'))));
      return b;
    }))));
    list.push(section(o.type === 'photo' ? 'detail' : 'quality', seg('quality', [['high', 'high'], ['medium', 'medium'], ['low', 'low']], o.quality, (q) => setType(o.type, q)), o.type === 'photo' ? null : h('p', { class: 'hint' }, t('qualityHint'))));
    list.push(colorSection());
    const isWhite = o.background.every((v) => v === 255);
    list.push(section('alpha',
      S.info.hasAlpha ? seg('alpha', [['keep', 'keep'], ['white', 'white'], ['custom', 'custom']], o.alpha === 'keep' ? 'keep' : isWhite ? 'white' : 'custom',
        (v) => setAlpha(v === 'keep' ? { alpha: 'keep' } : { alpha: 'flat', background: v === 'white' ? [255, 255, 255] : isWhite ? [0, 0, 0] : o.background })) : null,
      S.info.hasAlpha && o.alpha === 'flat' && !isWhite ? h('input', { type: 'color', 'aria-label': t('custom'), value: hex(o.background), onchange: (e) => setAlpha({ background: unhex(e.target.value) }) }) : null,
      h('span', {}, t('removeBg')), seg('removeBg', [['none', 'none'], ['edge', 'edge'], ['all', 'all']], o.removeBg, (v) => { o.removeBg = v; changed('segment'); render(); })));
  }
  if (mode === 'advanced') {
    list.push(section('segTitle', slider('complexity', 'segment'),
      h('label', { class: 'field' }, t('minPixels'), h('input', { type: 'number', min: 0, max: 100000, 'data-k': 'minPixels', value: o.minPixels, onchange: (e) => { o.minPixels = Math.max(0, +e.target.value || 0); changed('segment'); } })),
      o.type === 'photo' ? null : check('aaEngine', o.aa, (v) => { o.aa = v; changed('segment'); }),
      o.colorMode === 'flex' ? check('cluster', o.cluster, (v) => { o.cluster = v; changed('segment'); }) : null));
    list.push(section('smoothTitle', slider('smooth', 'trace'), slider('nodes', 'trace'), check('corners', o.corners, (v) => { o.corners = v; changed('trace'); })));
  }
  if (mode !== 'auto' || !S.auto) list.push(h('section', {}, check('autoUpdate', S.auto, (v) => { S.auto = v; if (v && S.stale) process(S.need || 'trace'); render(); }),
    S.auto ? null : button('update', t('update'), () => process(S.need || 'trace'), { id: 'btnUpdate', disabled: !S.stale })));
  list.push(section('editTitle', button('edit', t(S.editing ? 'editDone' : 'edit'), () => { S.editing = !S.editing; S.layer = S.editing ? 'segments' : 'vector'; S.tool = S.editing ? 'zap' : 'pan'; S.swatch = -1; render(); }, { disabled: !S.seg })));
  if (mode === 'advanced') list.push(profileSection());
  return list;
}
const dxfChoices = () => [['splines', t('splines')], [4, t('linesFew')], [8, t('linesMid')], [24, t('linesFine')]];
function dragOut(e) {
  if (!FORMATS[X.format]) { e.preventDefault(); toast(t('failed') + X.format.toUpperCase()); return; }
  const { mime, write: make } = FORMATS[X.format], url = URL.createObjectURL(new Blob([make(out(), exportOpts(S.vec))], { type: mime }));
  e.dataTransfer.setData('DownloadURL', `${mime}:${S.img.name}.${X.format}:${url}`);
  e.dataTransfer.effectAllowed = 'copy';
  setTimeout(() => URL.revokeObjectURL(url), 60000);
}

function profileSection() {
  const list = store.get('profiles', []), save = () => { store.set('profiles', list); render(); };
  const name = h('input', { type: 'text', 'data-k': 'profileName', placeholder: t('profileName'), 'aria-label': t('profileName'), style: 'flex:1;min-width:0' });
  return section('profiles', list.length ? null : h('p', { class: 'hint' }, t('noProfiles')),
    ...list.map((p, i) => h('div', { class: 'profile' },
      button('p' + i, p.name, () => { S.o = { ...S.o, ...structuredClone(p.o) }; S.swatch = -1; changed('segment'); render(); }),
      button('pr' + i, t('rename'), () => { if (name.value.trim()) { p.name = name.value.trim(); save(); } else name.focus(); }),
      button('pd' + i, t('del'), () => { list.splice(i, 1); save(); }))),
    h('div', { class: 'row' }, name, button('saveProfile', t('saveProfile'), () => { if (!name.value.trim()) return name.focus(); list.push({ name: name.value.trim(), o: S.o }); save(); })));
}

/* ---------- vector tools ---------- */

const TOOLS = [['select', 'V'], ['hand', 'H'], ['pen', 'P'], ['shape', 'S'], ['text', 'T'], ['node', 'A']];
const ORDER = [['front', 'front', 'Ctrl+Shift+]'], ['up', 'up', 'Ctrl+]'], ['down', 'lower', 'Ctrl+['], ['back', 'back', 'Ctrl+Shift+[']];
function setVectorTool(k) { Object.assign(S, { editing: false, layer: 'vector', swatch: -1, tool: 'pan' }); E.setTool(k); }
function remove() { if (E.movable.length) E.remove(); else if (E.sel.size) toast(t('isLocked')); }
const selectAll = () => E.select(E.objects.filter((o) => !o.locked && !o.hidden).map((o) => o.id));
function selectSame() { const c = E.chosen[0]?.color; if (c) E.select(E.objects.filter((o) => !o.hidden && o.color && hex(o.color) === hex(c)).map((o) => o.id)); }
const boolean = guard(async (kind) => { if (!E.combine(kind)) toast(t('nothingLeft')); });
const quiet = (fn) => { S.quiet = true; try { fn(); } finally { S.quiet = false; } };

function pickDefaultFont(list) {
  if (!list?.length) return 'sans-serif';
  const preferred = ['Inter', 'Noto Sans', 'DejaVu Sans', 'Liberation Sans', 'Segoe UI', 'Arial', 'Ubuntu', 'Cantarell', 'Roboto', 'Helvetica'];
  for (const want of preferred) {
    const exact = list.find((f) => f.toLowerCase() === want.toLowerCase());
    if (exact) return exact;
  }
  for (const want of preferred) {
    const partial = list.find((f) => f.toLowerCase().includes(want.toLowerCase()));
    if (partial) return partial;
  }
  const nonMono = list.find((f) => !/mono|courier|consolas|menlo|fixed/i.test(f));
  return nonMono || list[0];
}

let editing = null, fonts = null;
const openText = guard(async (p, o) => {
  if (IS_WEB) { toast(t('webTextNotice')); return; }
  editing = { p, id: o?.id, was: o?.text };
  if (!fonts) { fonts = await (await api('fonts')).json(); $('txFont').replaceChildren(...fonts.map((f) => h('option', { value: f, style: `font-family:"${f.replace(/["\\]/g, '')}"` }, f))); }
  const like = o?.text || { s: '', bold: false, ...store.get('textStyle', { font: pickDefaultFont(fonts) }) };
  $('txWords').value = like.s; $('txBold').checked = like.bold; $('txFont').value = like.font;
  if ($('txFont').selectedIndex < 0) $('txFont').selectedIndex = 0;
  editing.size = like.m ? 100 * Math.sqrt(Math.abs(like.m[0] * like.m[3] - like.m[1] * like.m[2])) : Math.max(S.img.w, S.img.h) / 8;
  $('txSize').value = +editing.size.toFixed(1);
  textLook(); $('textWin').showModal(); $('txWords').focus();
});
function textLook() { Object.assign($('txWords').style, { fontFamily: `"${$('txFont').value}", sans-serif`, fontWeight: $('txBold').checked ? 700 : 400 }); }
$('txFont').onchange = $('txBold').onchange = textLook;
$('txCancel').onclick = () => $('textWin').close();
$('textForm').onsubmit = guard(async (e) => {
  e.preventDefault();
  const s = $('txWords').value.trim(), font = $('txFont').value, bold = $('txBold').checked, size = +$('txSize').value, { p, id, was, size: old } = editing;
  if (!s) return $('txWords').focus();
  $('txOk').disabled = true;
  try {
    const loops = await (await api('text', JSON.stringify({ s, font, bold }), 'application/json')).json();
    if (!loops.length) return toast(t('noText'));
    const m = was ? times(was.m, scale(size / old, size / old)) : times(move(p[0], p[1] - size * 0.6), scale(size / 100, size / 100));
    const made = { loops: mapLoops(loops, m), text: { s, font, bold, m } };
    store.set('textStyle', { font, bold });
    $('textWin').close();
    if (E.objects.some((o) => o.id === id)) E.patch(id, made); else { E.tool = 'select'; S.tab = 'transform'; E.add(made); }
  } finally { $('txOk').disabled = false; }
});

/* ---------- side panel ---------- */

const num = (key, label, value, set, extra = {}) => h('label', { class: 'num' }, h('span', {}, label), h('input', { type: 'number', step: 'any', dir: 'ltr', 'data-k': key, value: +value.toFixed(2), onchange: (e) => { const v = parseFloat(e.target.value); if (Number.isFinite(v)) set(v); render(); }, ...extra }));
const tip = (key, name, run, extra) => iconButton(key, name, extra?.tip || name, run, { ...extra, tip: undefined });

function transformTab() {
  const f = E.frame, one = E.chosen[0];
  if (!f) return [section('position', h('p', { class: 'hint' }, t(E.sel.size ? 'isLocked' : 'pickFirst'))), lookSection()];
  return [section('position',
    h('div', { class: 'place', dir: 'ltr' }, num('x', 'X', f[0], (x) => E.place({ x })), num('y', 'Y', f[1], (y) => E.place({ y })), num('w', 'W', f[2] - f[0], (w) => E.place({ w })), num('h', 'H', f[3] - f[1], (hh) => E.place({ h: hh })),
      iconButton('link', 'link', 'link', () => { E.link = !E.link; render(); }, { class: 'ib boxed', 'aria-pressed': String(E.link) })),
    h('div', { class: 'row', dir: 'ltr' }, num('rot', icon('turn'), one.rot, (v) => E.turn(v - one.rot), { 'aria-label': t('rotation'), title: t('rotation') }), h('span', {}, '°'), h('span', { class: 'grow' }),
      tip('left', 'left', () => E.turn(-90), { tip: 'turnLeft' }), tip('right', 'turn', () => E.turn(90), { tip: 'turnRight' }), tip('flipX', 'flipX', () => E.flip(-1, 1)), tip('flipY', 'flipY', () => E.flip(1, -1)), tip('center', 'center', () => E.center()))),
  arrangeSection(), lookSection()];
}
const arrangeSection = () => section('arrange', h('div', { class: 'row', dir: 'ltr' }, ...ORDER.map(([k, i, hint]) => iconButton('o:' + k, i, i, () => E.order(k), { title: `${t(i)} (${hint})`, disabled: !E.sel.size })), h('span', { class: 'grow' }),
  iconButton('copy', 'copy', 'copy', () => E.duplicate(), { title: `${t('copy')} (Ctrl+D)`, disabled: !E.movable.length }), iconButton('trash', 'trash', 'trash', remove, { title: `${t('trash')} (Delete)`, disabled: !E.movable.length })));

const well = (key, label, color, pick, none, noneTip) => {
  const name = h('span', { dir: 'ltr', class: 'grow' }, color ? hex(color).toUpperCase() : t('noneColor'));
  return h('div', { class: 'prop' }, h('span', {}, t(label)), h('div', { class: 'well' },
    h('input', { type: 'color', 'data-k': key, class: color ? '' : 'empty', 'aria-label': t(label), value: color ? hex(color) : '#7f7f7e', oninput: (e) => { name.textContent = e.target.value.toUpperCase(); e.target.className = ''; quiet(() => pick(unhex(e.target.value))); }, onchange: () => render() }),
    name, none ? iconButton(key + ':none', 'none', noneTip, none, { 'aria-pressed': String(!color) }) : null));
};
function lookSection() {
  const o = E.chosen[0] || E.ink, first = Math.max(1, Math.round(Math.max(S.vec?.w || 0, S.vec?.h || 0) / 200)), pct = Math.round(o.opacity * 100);
  const outEl = h('output', { dir: 'ltr' }, pct + '%');
  return section('look', E.sel.size ? null : h('p', { class: 'hint' }, t('forNew')),
    well('fillColor', 'fillColor', o.color, (color) => E.style({ color }, 'fill'), () => E.style({ color: null }), 'noFill'),
    well('strokeColor', 'strokeColor', o.width ? o.line : null, (line) => E.style({ line, width: o.width || first }, 'line'), () => E.style({ line: null }), 'noStroke'),
    h('div', { class: 'prop' }, h('span', {}, t('strokeWidth')), h('input', { type: 'number', min: 0, step: 'any', dir: 'ltr', 'data-k': 'strokeWidth', 'aria-label': t('strokeWidth'), value: o.line ? +(+o.width).toFixed(2) : 0, onchange: (e) => { const width = Math.max(0, +e.target.value || 0); E.style({ width, line: o.line || (width ? [0, 0, 0] : null) }); } })),
    h('label', { class: 'slide' }, h('span', {}, t('opacity')), outEl, h('input', { type: 'range', min: 0, max: 100, 'data-k': 'opacity', value: pct, style: `--at:${pct}%`, oninput: (e) => { outEl.textContent = e.target.value + '%'; e.target.style.setProperty('--at', e.target.value + '%'); quiet(() => E.style({ opacity: +e.target.value / 100 }, 'opacity')); }, onchange: () => render() })),
    E.chosen[0]?.color ? button('same', [icon('same'), t('sameColor')], selectSame) : null,
    E.chosen.length === 1 && o.text ? button('editText', [icon('text'), t('editText')], () => openText(null, o), { disabled: o.locked }) : null);
}
function lookTab() {
  const by = new Map();
  for (const o of E.objects) if (o.color) { const k = hex(o.color); by.has(k) ? by.get(k).push(o.id) : by.set(k, [o.id]); }
  const rows = [...by].sort((a, b) => b[1].length - a[1].length).slice(0, 60);
  return [lookSection(), section('drawingColors', h('p', { class: 'hint' }, t('recolorHint')), h('div', { class: 'inks', dir: 'ltr' }, ...rows.map(([k, ids]) => h('label', { title: `${k.toUpperCase()} · ${ids.length}` },
    h('input', { type: 'color', 'data-k': 'ink' + k, 'aria-label': `${k} ${ids.length}`, value: k, oninput: (e) => quiet(() => E.recolor(new Set(ids), unhex(e.target.value))), onchange: () => render() }), h('small', {}, String(ids.length))))))];
}

const ROW = 38;
let anchor = 0, seen = null;
function objectsTab() {
  if (!E.objects.length) return [h('p', { class: 'hint' }, t('noObjects'))];
  const list = h('div', { id: 'objects', role: 'listbox', 'aria-multiselectable': 'true', 'aria-label': t('objects'), tabindex: 0, 'data-k': 'objects', onscroll: (e) => { S.layTop = e.target.scrollTop; fillRows(); }, onkeydown: (e) => {
    const d = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (d) { e.preventDefault(); e.stopPropagation(); pickRow(Math.max(0, Math.min(E.objects.length - 1, anchor + d)), {}); }
  } }, h('div', { style: `height:${E.objects.length * ROW}px` }));
  return [list, arrangeSection()];
}
const objectAt = (r) => E.objects[E.objects.length - 1 - r];
function pickRow(r, e) {
  const id = objectAt(r).id;
  if (e.shiftKey) { const [a, b] = [Math.min(anchor, r), Math.max(anchor, r)]; E.select(Array.from({ length: b - a + 1 }, (_, i) => objectAt(a + i).id)); return; }
  anchor = r;
  E.select(e.ctrlKey ? (E.sel.has(id) ? [...E.sel].filter((k) => k !== id) : [...E.sel, id]) : [id]);
}
function fillRows() {
  const list = $('objects');
  if (!list) return;
  const from = Math.max(0, Math.floor(list.scrollTop / ROW) - 3), to = Math.min(E.objects.length, from + Math.ceil(list.clientHeight / ROW) + 7);
  list.firstChild.replaceChildren(...Array.from({ length: to - from }, (_, i) => {
    const r = from + i, o = objectAt(r), [x0, y0, x1, y1] = bounds(o.loops), pad = Math.max(x1 - x0, y1 - y0, 1) * 0.06, art = document.createElementNS('http://www.w3.org/2000/svg', 'svg'), p = document.createElementNS(art.namespaceURI, 'path');
    art.setAttribute('viewBox', [x0 - pad, y0 - pad, x1 - x0 + 2 * pad, y1 - y0 + 2 * pad].join(' '));
    p.setAttribute('d', svgPath(o.loops)); p.setAttribute('fill', o.color ? hex(o.color) : 'none'); p.setAttribute('fill-rule', 'evenodd');
    if (!o.color) { p.setAttribute('stroke', o.line ? hex(o.line) : '#888'); p.setAttribute('stroke-width', pad); }
    art.append(p);
    return h('div', { class: 'layer' + (o.hidden ? ' off' : ''), role: 'option', 'aria-selected': String(E.sel.has(o.id)), style: `top:${r * ROW}px`, onclick: (e) => pickRow(r, e) },
      h('span', { class: 'thumb' }, art), h('span', { class: 'name', dir: 'auto' }, o.text?.s || `${t('shape')} ${o.id}`),
      iconButton('eye' + o.id, o.hidden ? 'hidden' : 'eye', o.hidden ? 'show' : 'hide', (e) => { e.stopPropagation(); E.patch(o.id, { hidden: !o.hidden }); }, { 'aria-pressed': String(!!o.hidden) }),
      iconButton('lock' + o.id, o.locked ? 'lock' : 'unlock', o.locked ? 'unlock' : 'lock', (e) => { e.stopPropagation(); E.patch(o.id, { locked: !o.locked }); }, { 'aria-pressed': String(!!o.locked) }));
  }));
}
function showRows() {
  const list = $('objects');
  if (!list) return;
  if (seen !== E.sel && E.sel.size) {
    const r = E.objects.length - 1 - E.objects.findIndex((o) => E.sel.has(o.id));
    if (E.sel.size === 1) anchor = r;
    if ((r + 1) * ROW > S.layTop + list.clientHeight || r * ROW < S.layTop) S.layTop = Math.max(0, r * ROW - list.clientHeight / 2);
  }
  seen = E.sel;
  list.scrollTop = S.layTop; fillRows();
}

/* ---------- windows ---------- */

function setExport(k, v) { X[k] = v; store.set('export', X); if (k === 'mode' && S.vec && !E.edited) E.load(S.vec, exportOpts(S.vec)); render(); }
function renderExport() {
  const ready = { disabled: !S.vec }, flat = ['eps', 'dxf', 'emf'].includes(X.format) && E.objects.some((o) => o.opacity < 1);
  const m = S.vec ? liveMetrics() : null;
  const canQuick = !IS_WEB || typeof showDirectoryPicker === 'function';
  $('exportBox').replaceChildren(
    m ? h('p', { class: 'export-meta' }, `${count(E.objects.length, 'shapes')}  ·  ${count(m.nodes, 'nodesN')}  ·  ~${fmtBytes(m.svgBytes)} SVG (${t('estSize')})`) : '',
    h('div', { class: 'formats', role: 'group', 'aria-label': t('format'), dir: 'ltr' }, ...ALL.map((f) => button('f:' + f, f.toUpperCase(), () => setExport('format', f), { 'aria-pressed': String(f === X.format) }))),
    select('shapeMode', ['stacked', 'cutout', 'grouped'].map((v) => [v, t(v)]), X.mode, (v) => setExport('mode', v), E.edited), E.edited ? h('p', { class: 'hint' }, t('modeLocked')) : '',
    X.format === 'dxf' ? select('dxfMode', dxfChoices(), X.dxf, (v) => setExport('dxf', v)) : '',
    FORMATS[X.format] ? '' : select('scale', [1, 2, 4, 8].map((v) => [v, `${v}×  ${S.vec ? `(${Math.round(S.vec.w * v)} × ${Math.round(S.vec.h * v)})` : ''}`]), X.scale, (v) => setExport('scale', +v)),
    check('stroke', X.stroke, (v) => setExport('stroke', v)), flat ? h('p', { class: 'hint' }, t('noOpacity')) : '',
    FORMATS[X.format] ? h('div', { class: 'drag', draggable: 'true', ondragstart: dragOut }, icon('export'), t('drag')) : '',
    h('div', { class: 'row' }, button('saveProj', t('saveProject'), saveProject, ready), h('span', { class: 'grow' }), IS_WEB ? '' : button('openIn', t('openIn'), openIn, ready)),
    h('div', { class: 'row' }, canQuick ? button('quick', t('quickSave'), quickSave, ready) : '', h('span', { class: 'grow' }), button('save', t('saveAs'), saveAs, { class: 'primary', ...ready })));
}
const KEYS = [['selectTip2', 'V'], ['hand', 'H'], ['pen', 'P'], ['shape', 'S'], ['text', 'T'], ['node', 'A'], ['holdOriginal', 'B'], ['undo', 'Ctrl+Z'], ['redo', 'Ctrl+Y'], ['copy', 'Ctrl+D'], ['selectAll', 'Ctrl+A'], ['up', 'Ctrl+]'], ['lower', 'Ctrl+['], ['nudge', '← ↑ ↓ →'], ['open', 'Ctrl+O'], ['save', 'Ctrl+S'], ['saveProject', 'Ctrl+Shift+S'], ['export', 'Ctrl+E'], ['fitAll', 'Ctrl+0']];
let settingsCat = 'general';
const SETTINGS_CATS = [
  ['general', 'settings', 'settingsCatGeneral'],
  ['ai', 'ai', 'settingsCatAi'],
  ['shortcuts', 'keyboard', 'settingsCatShortcuts'],
  ['updates', 'refresh', 'settingsCatUpdates'],
];
async function renderSettings() {
  const box = $('settingsBox');
  const nav = h('nav', { class: 'settings-nav', role: 'tablist', 'aria-label': t('settings') },
    ...SETTINGS_CATS.map(([id, ico, labelKey]) =>
      button('scat:' + id, [icon(ico), h('span', {}, t(labelKey))], () => {
        settingsCat = id;
        renderSettings();
      }, { role: 'tab', 'aria-selected': String(settingsCat === id) })
    )
  );
  const pane = h('div', { class: 'settings-pane', role: 'tabpanel' });
  const activeMeta = SETTINGS_CATS.find(([id]) => id === settingsCat) || SETTINGS_CATS[0];
  pane.append(h('h3', {}, t(activeMeta[2])));

  if (settingsCat === 'general') {
    const langSelect = h('select', {
      'data-k': 'language',
      'aria-label': t('language'),
      onchange: (e) => { setLang(e.target.value); applyLang(); renderSettings(); },
    }, ...LANGS.map((l) => h('option', { value: l.code, selected: l.code === lang }, l.name)));
    pane.append(
      h('div', { class: 'prop' }, h('span', {}, t('language')), langSelect),
      h('div', { class: 'prop' }, h('span', {}, t('appearance')), seg('theme', [['dark', 'dark'], ['light', 'light']], S.theme, setTheme)),
      h('div', { class: 'prop wide' }, h('span', {}, t('uiSize')), seg('size', [[1, 'sizeS'], [1.15, 'sizeM'], [1.3, 'sizeL'], [1.5, 'sizeXL']], S.size, (v) => { S.size = v; store.set('size', v); setSize(); renderSettings(); resize(); if (S.img) fit(); })),
      check('showGrid', S.grid, setGrid),
      check('sounds', sounds, setSounds)
    );
  } else if (settingsCat === 'ai') {
    if (IS_WEB) {
      pane.append(h('div', { class: 'web-cta-card' },
        h('h4', {}, t('webDesktopOnlyTitle')),
        h('p', {}, t('webAiNotice')),
        h('a', { href: RELEASES_URL, target: '_blank', rel: 'noopener noreferrer', class: 'primary' }, icon('export'), t('desktopApp'))
      ));
      box.replaceChildren(nav, pane);
      return;
    }
    box.replaceChildren(nav, pane);
    await aiCtrl.refreshConfig();
    aiCtrl.renderSettingsSection(pane);
    return;
  } else if (settingsCat === 'shortcuts') {
    pane.append(h('dl', {}, ...KEYS.map(([k, v]) => h('div', {}, h('dt', {}, t(k === 'selectTip2' ? 'select' : k)), h('dd', { dir: 'ltr' }, h('kbd', {}, v))))));
  } else if (settingsCat === 'updates') {
    const curVer = document.querySelector('meta[name=version]')?.content || '0.0.1';
    if (IS_WEB) {
      pane.append(
        h('div', { class: 'settings-ver' }, h('span', {}, t('versionLabel')), h('strong', { dir: 'ltr' }, `Vectorin Web v${curVer}`)),
        h('div', { class: 'web-cta-card' },
          h('h4', {}, t('webDesktopOnlyTitle')),
          h('p', {}, t('webUpdatesInfo')),
          h('a', { href: RELEASES_URL, target: '_blank', rel: 'noopener noreferrer', class: 'primary' }, icon('export'), t('desktopApp'))
        )
      );
      box.replaceChildren(nav, pane);
      return;
    }
    const statusEl = h('p', { class: 'hint', role: 'status' }, '');
    const checkBtn = button('checkVer', t('checkNow'), async () => {
      checkBtn.disabled = true;
      statusEl.textContent = t('checkingUpdate');
      try {
        const res = await (await api('version/check')).json();
        if (res.unconfigured) {
          statusEl.textContent = t('updateNotConfigured');
        } else if (res.updateAvailable && res.latest) {
          latestReleaseUrl = res.releaseUrl || null;
          $('newNumber').textContent = res.latest;
          $('newVersion').hidden = false;
          statusEl.replaceChildren(
            h('span', {}, `${t('newVersion')} ${res.latest} — `),
            latestReleaseUrl ? button('dlNow', t('download'), () => api('open-url', JSON.stringify({ url: latestReleaseUrl }), 'application/json'), { class: 'primary' }) : ''
          );
        } else {
          statusEl.textContent = t('upToDate');
        }
      } catch (e) {
        statusEl.textContent = `${t('failed')}${e.message}`;
      } finally {
        checkBtn.disabled = false;
      }
    });
    pane.append(
      h('div', { class: 'settings-ver' }, h('span', {}, t('versionLabel')), h('strong', { dir: 'ltr' }, `Vectorin v${curVer}`)),
      check('updates', store.get('updates', true), setUpdates),
      h('p', { class: 'hint' }, t('updatesText')),
      h('div', { class: 'row' }, checkBtn),
      statusEl
    );
  }
  box.replaceChildren(nav, pane);
}
function setUpdates(v) { store.set('updates', v); $('newVersion').hidden = true; checkVersion(); }
let latestReleaseUrl = null;
async function checkVersion() {
  if (IS_WEB || !store.get('updates', true)) return;
  try {
    const res = await (await api('version/check')).json();
    if (res.unconfigured || !res.updateAvailable || !res.latest) return;
    if (res.latest === store.get('skipVersion', '')) return;
    latestReleaseUrl = res.releaseUrl || null;
    $('newNumber').textContent = res.latest;
    $('newVersion').hidden = false;
  } catch (e) { console.info('No version check:', e.message); }
}
$('btnLater').onclick = () => { store.set('skipVersion', $('newNumber').textContent); $('newVersion').hidden = true; };
$('btnGet').onclick = guard(async () => {
  if (latestReleaseUrl) await api('open-url', JSON.stringify({ url: latestReleaseUrl }), 'application/json');
});
function setGrid(v) { S.grid = v; store.set('grid', v); render(); }
function setSize() {
  const k = S.size > 1
    ? Math.max(0.85, Math.min(S.size, innerWidth / 900))
    : (innerWidth < 520 ? Math.max(0.85, innerWidth / 520) : 1);
  const root = document.documentElement;
  root.style.setProperty('--ui', k);
  root.classList.toggle('narrow', innerWidth / k <= 1100);
  root.classList.toggle('slim', innerWidth / k <= 1000);
}
addEventListener('resize', setSize);
function setTheme(v) {
  S.theme = v; store.set('theme', v);
  document.documentElement.dataset.theme = v;
  document.querySelector('meta[name=theme-color]').content = v === 'dark' ? '#1c1b1f' : '#ebe7e1';
  $('btnTheme').replaceChildren(icon(v === 'dark' ? 'sun' : 'moon'));
  render();
}

/* ---------- render ---------- */

let pressed = false, waiting = null;
addEventListener('pointerdown', (e) => { pressed = !!e.target.closest?.('button'); }, true);
const letGo = (e) => (e.type !== 'blur' || e.target === window) && setTimeout(() => { pressed = false; if (waiting !== null) { const full = waiting; waiting = null; render(full); } });
for (const k of ['pointerup', 'pointercancel', 'blur']) addEventListener(k, letGo, true);

function render(full = true) {
  if (pressed) { waiting = waiting || full; draw(); return; }
  const key = document.activeElement?.dataset?.k, work = !!S.img && !S.home, vec = !!S.vec && work;
  $('fileName').textContent = S.img ? S.img.name : '';
  $('empty').hidden = work; $('btnBack').hidden = !S.img;
  $('btnHome').setAttribute('aria-current', String(!work));
  $('btnSave').disabled = $('btnExport').disabled = !S.vec;
  $('toolList').replaceChildren(...TOOLS.map(([k, letter]) => button('v:' + k, [icon(k === 'shape' ? E.shape : k), h('span', {}, t(k)), k === 'shape' ? icon('down') : ''],
    k === 'shape' ? (e) => menu(e.currentTarget, Object.keys(SHAPES).map((s) => ({ key: 's:' + s, icon: s, label: t(s), run: () => { E.shape = s; setVectorTool('shape'); } }))) : () => setVectorTool(k),
    { disabled: !vec || (IS_WEB && k === 'text'), title: IS_WEB && k === 'text' ? t('webTextNotice') : `${t(k)} (${letter})`, 'aria-label': t(k), 'aria-pressed': String(vec && canDraw() && E.tool === k), 'aria-haspopup': k === 'shape' && 'menu' })),
  button('boolean', [icon('union'), h('span', {}, t('boolean')), icon('down')], (e) => menu(e.currentTarget, [
    ...(E.movable.length < 2 ? [{ icon: 'about', label: t('needTwo'), off: true }, '-'] : []),
    ...['union', 'subtract', 'intersect', 'exclude'].map((k) => ({ key: 'b:' + k, icon: k, label: t(k), off: E.movable.length < 2, run: () => boolean(k) }))]), { disabled: !vec, title: t('boolean'), 'aria-label': t('boolean'), 'aria-haspopup': 'menu' }));
  $('btnUndo').disabled = !(work && (S.editing ? S.undo.length : E.canUndo || E.pen));
  $('btnRedo').disabled = !(work && (S.editing ? S.redo.length : E.canRedo));
  $('btnZoom').disabled = !work;
  $('btnCompare').disabled = !vec || !S.img?.px; $('btnCompare').setAttribute('aria-pressed', String(vec && currentLayer() === 'compare'));
  $('hint').textContent = vec && canDraw() ? t(E.tool + 'Tip') : '';
  $('layers').hidden = !work || !(S.vec || S.seg);
  $('layers').replaceChildren(...['bitmap', 'segments', 'vector'].map((k) => button('l:' + k, t(k), () => { S.layer = k; render(); }, { 'aria-pressed': String(currentLayer() === k) })));
  $('views').replaceChildren(iconButton('paths', 'node', 'paths', () => { S.paths = !S.paths; render(); }, { 'aria-pressed': String(S.paths), disabled: !vec }), iconButton('grid', 'grid', 'grid', () => setGrid(!S.grid), { 'aria-pressed': String(S.grid) }));
  $('tools').hidden = !(S.editing && S.seg && work);
  if (S.editing && S.seg) {
    const kbd = (k) => h('kbd', {}, k);
    const tool = (k, letter) => button('t:' + k, [t(k), kbd(letter)], () => { if (k === 'pick') { S.lastTool = S.tool === 'pick' ? S.lastTool : S.tool; S.tool = 'pick'; render(); } else setTool(k); }, { 'aria-pressed': String(S.tool === k) });
    const act = (k, letter, fn, off) => button('a:' + k, [t(k), letter ? kbd(letter) : ''], fn, { disabled: off });
    $('tools').replaceChildren(tool('pan', 'P'), tool('zap', 'Z'), tool('fill', 'F'), tool('pencil', 'D'), tool('pick', 'C'),
      h('input', { type: 'color', 'aria-label': t('editColor'), value: hex(S.seg.colors[S.color]), onchange: (e) => { S.color = S.seg.colors.push([...unhex(e.target.value), 255]) - 1; } }),
      act('undo', 'U', undo, !S.undo.length), act('redo', 'R', redo, !S.redo.length), act('revert', '', revert, !S.edited), button('a:done', t('done'), () => { S.editing = false; S.layer = 'vector'; S.tool = 'pan'; render(); }));
  }
  const m = S.vec ? liveMetrics() : null;
  const n = S.vec ? [count(E.objects.length, 'shapes'), count(m.nodes, 'nodesN'), count(new Set(E.objects.map((o) => String(o.color))).size, 'colorsN'), `~${fmtBytes(m.svgBytes)}`] : [];
  $('stats').textContent = S.img ? [`${S.img.w} × ${S.img.h}`, ...n, S.stale && !S.auto ? t('stale') : ''].filter(Boolean).join('  ·  ') : '';
  $('panel').hidden = !work || (!S.o && !S.info);
  $('panel').inert = !S.o;
  if (S.o && full) {
    if (!S.vec) S.tab = 'trace';
    const top = $('controls').scrollTop, typed = $('controls').querySelector('[data-k=profileName]')?.value, same = $('controls').dataset.tab === S.tab;
    $('tabs').replaceChildren(...[['trace', 'trace'], ['transform', 'transform'], ['look', 'look'], ['objects', 'layers']].map(([k, i]) => button('tab:' + k, [icon(i), h('span', {}, t(k))], () => { S.tab = k; seen = null; render(); }, { role: 'tab', 'aria-selected': String(k === S.tab), disabled: k !== 'trace' && !S.vec })));
    $('modes').hidden = S.tab !== 'trace';
    $('modes').replaceChildren(...['auto', 'basic', 'advanced'].map((m) => button('m:' + m, t(m), () => { S.mode = m; S.swatch = -1; store.set('mode', m); render(); }, { 'aria-pressed': String(m === S.mode) })));
    $('controls').dataset.tab = S.tab;
    $('controls').replaceChildren(...{ trace: traceTab, transform: transformTab, look: lookTab, objects: objectsTab }[S.tab]());
    const box = $('controls').querySelector('[data-k=profileName]');
    if (box && typed) box.value = typed;
    $('controls').scrollTop = same ? top : 0;
    showRows();
  } else if ($('btnUpdate')) $('btnUpdate').disabled = !S.stale;
  if ($('exportWin').open) renderExport();
  if ($('aiWin').open) aiCtrl.renderDialog();
  if (key && !document.activeElement?.dataset?.k) document.querySelector(`[data-k="${CSS.escape(key)}"]`)?.focus({ preventScroll: true });
  draw();
}
function applyLang() {
  const meta = langMeta();
  document.documentElement.lang = meta.code;
  document.documentElement.dir = meta.dir;
  document.querySelectorAll('[data-t]').forEach((e) => (e.textContent = t(e.dataset.t)));
  document.querySelectorAll('[data-tip]').forEach((e) => { e.title = t(e.dataset.tip); e.setAttribute('aria-label', e.title); });
  document.querySelectorAll('[data-aria]').forEach((e) => { e.placeholder = t(e.dataset.aria); e.setAttribute('aria-label', e.placeholder); });
  $('btnLang').textContent = meta.name;
  if ($('busy').hidden) busy(null);
  render(); if (!IS_WEB) renderBatch();
}

/* ---------- batch ---------- */

const B = { files: [], dir: null, auto: true, running: false, stop: false, log: [], engine: IS_WEB ? null : new RustEngine(batchSessionId) };
const logLine = (s) => { B.log.push(s); $('bLog').textContent = B.log.join('\n'); };
function renderBatch() {
  const doneCount = B.files.filter((f) => f.state === 'done' || f.state === 'error').length;
  const showProg = B.files.length > 0 && (B.running || doneCount > 0);
  $('bProg').hidden = !showProg;
  $('bProgFill').style.width = B.files.length ? `${Math.round((doneCount / B.files.length) * 100)}%` : '0%';
  $('bList').replaceChildren(...B.files.map((f) => h('li', {}, h('span', { dir: 'auto' }, f.file.name), h('small', { class: f.state === 'error' ? 'err' : '' }, f.note || t(f.state)),
    button('', t('remove'), () => { B.files.splice(B.files.indexOf(f), 1); renderBatch(); }, { disabled: B.running }))));
  $('bDir').textContent = B.dir?.name || '';
  $('bOpts').replaceChildren(
    select('bSettings', [['auto', t('bAuto')], ...(S.o ? [['current', t('bCurrent')]] : [])], B.auto || !S.o ? 'auto' : 'current', (v) => { B.auto = v === 'auto'; }),
    select('format', ALL.map((f) => [f, f.toUpperCase()]), X.format, (v) => { setExport('format', v); renderBatch(); }),
    select('shapeMode', ['stacked', 'cutout', 'grouped'].map((v) => [v, t(v)]), X.mode, (v) => setExport('mode', v)),
    X.format === 'dxf' ? select('dxfMode', dxfChoices(), X.dxf, (v) => setExport('dxf', v)) : check('stroke', X.stroke, (v) => setExport('stroke', v)));
  for (const id of ['bAdd', 'bClear', 'bFolder']) $(id).disabled = B.running;
  $('bOpts').querySelectorAll('select, input').forEach((e) => (e.disabled = B.running));
  $('bRun').textContent = t(B.running ? 'stop' : 'runBatch');
  $('bRun').disabled = B.stop || (!B.running && (!B.files.length || !B.dir));
}
async function runBatch() {
  if (B.running) { B.stop = true; B.engine.cancel(); renderBatch(); return; }
  B.running = true; B.log = [];
  logLine(`${B.files.length} images -> ${B.dir.name} (${X.format.toUpperCase()})`);
  const shared = B.auto || !S.o ? null : structuredClone(S.o), format = X.format;
  for (const f of B.files) { f.state = 'waiting'; f.note = ''; }
  for (const f of B.files) {
    if (B.stop) break;
    f.state = 'working'; renderBatch();
    let imageId = null;
    try {
      const startAt = performance.now(), img = await decode(f.file);
      imageId = await B.engine.uploadImage(img.px, img.w, img.h);
      const o = shared || optionsFor(await B.engine.analyze(imageId));
      const segMeta = await B.engine.segment(imageId, o, null, true);
      const vec = await B.engine.trace(imageId, segMeta.segId, o, null, true);
      const name = await writeNew(B.dir, img.name, format, await build(vec, format));
      f.state = 'done'; f.note = `${t('done')} · ${count(vec.shapes.length, 'shapes')}${sizeNote(vec, format)}`;
      logLine(`OK   ${f.file.name} -> ${name} | ${o.type}, ${o.quality}, ${vec.shapes.length} shapes, ${vec.nodes} nodes, ${((performance.now() - startAt) / 1000).toFixed(1)}s`);
    } catch (e) {
      f.state = cancelled(e) ? 'waiting' : 'error';
      logLine(`${cancelled(e) ? 'STOP' : 'FAIL'} ${f.file.name}: ${e.message}`);
    } finally {
      if (imageId) B.engine.deleteImage(imageId);
    }
  }
  B.running = B.stop = false;
  renderBatch();
}

/* ---------- commands ---------- */

const IMAGE_TYPES = [{ description: 'Images & Projects', accept: { 'image/*': ['.png', '.jpg', '.jpeg', '.gif', '.bmp', '.webp', '.avif', '.svg', '.tif', '.tiff', '.ico', '.psd', '.jxr', '.heic'], 'application/json': ['.vectorin'] } }];
const SUPPORTED_EXT = /\.(png|jpe?g|gif|bmp|webp|avif|svg|tiff?|ico|psd|jxr|heic)$/i;

async function collectDroppedFiles(dt) {
  const entries = [...(dt.items || [])].map((it) => it.webkitGetAsEntry?.()).filter(Boolean);
  if (!entries.length) return [...dt.files];
  const out = [];
  const walk = async (entry) => {
    if (entry.isFile) {
      await new Promise((resolve) => entry.file((f) => { out.push(f); resolve(); }, () => resolve()));
    } else if (entry.isDirectory) {
      const reader = entry.createReader();
      const readBatch = () => new Promise((resolve) => reader.readEntries(resolve, () => resolve([])));
      let batch;
      while ((batch = await readBatch()).length) {
        for (const child of batch) await walk(child);
      }
    }
  };
  for (const e of entries) await walk(e);
  return out.length === 1 ? out : out.filter((f) => SUPPORTED_EXT.test(f.name) || f.type.startsWith('image/'));
}
let fileInputResolve = null;
$('fileInput').onchange = (e) => {
  const files = [...(e.target.files || [])];
  if (fileInputResolve) {
    const fn = fileInputResolve;
    fileInputResolve = null;
    fn(files);
    return;
  }
  if (!files.length) return;
  if ($('batch').open) { if (!B.running) addBatch(files); }
  else if (files.length > 1) { addBatch(files); $('batch').showModal(); }
  else load(files[0]);
};
const pickFiles = async (multiple) => {
  if (typeof showOpenFilePicker === 'function') {
    return Promise.all((await showOpenFilePicker({ id: 'open', multiple, types: IMAGE_TYPES })).map((x) => x.getFile()));
  }
  return new Promise((ok) => {
    const inp = $('fileInput');
    inp.multiple = multiple;
    inp.value = '';
    fileInputResolve = ok;
    inp.click();
  });
};
const open = guard(async () => { const [f] = await pickFiles(false); if (f) load(f); });
const paste = guard(async () => {
  if (!navigator.clipboard?.read) return toast(t('noClip'));
  for (const item of await navigator.clipboard.read()) {
    const type = item.types.find((x) => x.startsWith('image/'));
    if (type) return load(new File([await item.getType(type)], 'clipboard.png', { type }));
  }
  toast(t('noClip'));
});
$('btnOpen').onclick = $('btnOpen2').onclick = open;
$('btnHome').onclick = () => home(true);
$('btnBack').onclick = () => home(false);
$('btnStop').onclick = () => { S.load++; engine.cancel(); busy(null); if (!S.vec) S.img = S.o = S.info = S.seg = null; render(); };
$('btnSave').onclick = saveAs;
$('btnExport').onclick = () => { $('exportWin').showModal(); renderExport(); };
$('btnAI').onclick = guard(() => aiCtrl.openDialog());
$('btnSettings').onclick = () => { $('settingsWin').showModal(); renderSettings(); };
$('btnAbout').onclick = () => $('aboutWin').showModal();
$('btnTheme').onclick = () => setTheme(S.theme === 'dark' ? 'light' : 'dark');
$('btnPaste').onclick = paste;
$('btnLang').onclick = (e) => menu(e.currentTarget, LANGS.map((l) => ({
  key: 'lang:' + l.code,
  icon: '',
  label: l.name,
  on: l.code === lang,
  run: () => { setLang(l.code); applyLang(); },
})));
$('btnCancel').onclick = () => { S.load++; engine.cancel(); busy(null); S.auto = false; render(); };
$('btnBatch').onclick = () => {
  if (IS_WEB) {
    const body = $('batch').querySelector('.body');
    body.replaceChildren(
      h('div', { class: 'web-cta-card' },
        h('h4', {}, t('webDesktopOnlyTitle')),
        h('p', {}, t('webBatchNotice')),
        h('a', { href: RELEASES_URL, target: '_blank', rel: 'noopener noreferrer', class: 'primary' }, icon('export'), t('desktopApp'))
      ),
      h('div', { class: 'row end' }, button('bCloseWeb', t('close'), () => $('batch').close()))
    );
    $('batch').showModal();
    return;
  }
  renderBatch(); $('batch').showModal();
};
$('bClose').onclick = () => $('batch').close();
$('bAdd').onclick = guard(async () => { const fs = await pickFiles(true); if (fs.length) addBatch(fs); });
$('bClear').onclick = () => { B.files = []; renderBatch(); };
$('bFolder').onclick = guard(async () => { B.dir = await pickDir(); renderBatch(); });
$('bRun').onclick = guard(runBatch);
const addBatch = (files) => { B.files.push(...files.map((file) => ({ file, state: 'waiting' }))); renderBatch(); };

const undoAny = () => { if (S.editing) undo(); else { E.undo(); render(); } }, redoAny = () => { if (S.editing) redo(); else E.redo(); };
$('btnUndo').onclick = undoAny;
$('btnRedo').onclick = redoAny;
$('btnZoom').onclick = (e) => menu(e.currentTarget, [{ icon: 'fit', label: t('fitAll'), hint: 'Ctrl+0', run: fit }, { icon: 'plus', label: t('zoomIn'), hint: 'Ctrl++', run: () => zoomTo(S.z * 1.25) }, { icon: 'minus', label: t('zoomOut'), hint: 'Ctrl+-', run: () => zoomTo(S.z / 1.25) }, '-',
  ...[0.5, 1, 2, 4, 8].map((z) => ({ icon: '', label: z * 100 + '%', on: Math.abs(S.z - z) < 0.005, run: () => zoomTo(z) }))]);
$('btnCompare').onclick = () => { S.editing = false; S.layer = S.layer === 'compare' ? 'vector' : 'compare'; render(); };
$('btnFull').onclick = guard(() => (document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen()));
addEventListener('fullscreenchange', () => $('btnFull').setAttribute('aria-pressed', String(!!document.fullscreenElement)));
addEventListener('beforeunload', (e) => { if (unsaved()) e.preventDefault(); });

addEventListener('paste', (e) => {
  const f = [...(e.clipboardData?.files || [])].find((x) => x.type.startsWith('image/'));
  if (f && !document.querySelector('dialog[open]')) load(f);
});
addEventListener('dragover', (e) => { e.preventDefault(); if (e.dataTransfer.types.includes('Files')) $('stage').classList.add('drop-here'); });
addEventListener('dragleave', (e) => { if (!e.relatedTarget) $('stage').classList.remove('drop-here'); });
addEventListener('drop', guard(async (e) => {
  e.preventDefault(); $('stage').classList.remove('drop-here');
  const files = await collectDroppedFiles(e.dataTransfer);
  if (!files.length) return;
  if (IS_WEB && files.length > 1) { toast(t('webBatchNotice')); return; }
  if ($('batch').open) { if (!B.running) addBatch(files); }
  else if (document.querySelector('dialog[open]')) return;
  else if (files.length > 1) { addBatch(files); $('batch').showModal(); }
  else load(files[0]);
}));

const TOOL_KEYS = { KeyP: 'pan', KeyZ: 'zap', KeyF: 'fill', KeyD: 'pencil', KeyC: 'pick' };
addEventListener('keydown', (e) => {
  if (document.querySelector('dialog[open]') || $('menu').matches(':popover-open') || e.altKey) return;
  const typing = e.target.matches('input[type=text], input[type=number], select, textarea'), vec = canDraw() && !typing, plain = !typing || e.target.type === 'number';
  if (e.ctrlKey || e.metaKey) {
    const fn = { KeyO: open, KeyS: S.vec && (e.shiftKey ? saveProject : saveAs), KeyE: S.vec && $('btnExport').onclick, KeyZ: plain && S.img && (e.shiftKey ? redoAny : undoAny), KeyY: plain && S.img && redoAny, Digit0: S.img && fit,
      Equal: S.img && (() => zoomTo(S.z * 1.25)), Minus: S.img && (() => zoomTo(S.z / 1.25)), KeyA: vec && selectAll, KeyD: vec && (() => E.duplicate()),
      BracketRight: vec && E.sel.size && (() => E.order(e.shiftKey ? 'front' : 'up')), BracketLeft: vec && E.sel.size && (() => E.order(e.shiftKey ? 'back' : 'down')) }[e.code];
    if (fn) { e.preventDefault(); fn(); }
    return;
  }
  if (e.key === 'Enter' && e.target.type === 'number') { cv.focus(); return; }
  if (typing || !S.img || S.home) return;
  if (e.code === 'Space' && !e.target.closest('button, summary, input')) { S.space = true; cv.style.cursor = 'grab'; e.preventDefault(); return; }
  if (e.code === 'KeyB' || (e.code === 'KeyV' && !canDraw())) { if (!e.repeat) { S.held = e.code === 'KeyB' ? 'bitmap' : 'vector'; render(false); } return; }
  if (S.editing) {
    if (TOOL_KEYS[e.code]) return document.querySelector(`[data-k="t:${TOOL_KEYS[e.code]}"]`)?.click();
    if (e.code === 'KeyU') return undo();
    if (e.code === 'KeyR') return redo();
  } else if (S.vec) {
    const k = TOOLS.find(([, letter]) => e.code === 'Key' + letter)?.[0], step = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
    if (k) { if (IS_WEB && k === 'text') toast(t('webTextNotice')); else setVectorTool(k); return; }
    if (vec) {
      if (e.key === 'Enter' && E.pen) return E.closePen();
      if (e.key === 'Escape') { if (drag?.kind === 'edit') { drag = null; E.cancel(); } else if (E.pen) { E.pen = null; render(); } else if (E.tool !== 'select') setVectorTool('select'); else E.select([]); return; }
      if (e.key === 'Delete' || e.key === 'Backspace') { e.preventDefault(); if (E.tool === 'node' && E.node) E.removeNode(); else remove(); return; }
      if (step && E.frame && !e.target.matches('input')) { e.preventDefault(); const by = e.shiftKey ? 10 : 1; E.transform(move(step[0] * by, step[1] * by), 0, 'nudge'); return; }
    }
  }
  if (e.target === cv && e.key.startsWith('Arrow')) {
    S.x += { ArrowLeft: 60, ArrowRight: -60 }[e.key] || 0; S.y += { ArrowUp: 60, ArrowDown: -60 }[e.key] || 0;
    draw(); e.preventDefault();
  }
});
const release = () => { S.space = false; if (S.held) { S.held = null; render(false); } };
addEventListener('keyup', (e) => { if (['KeyB', 'KeyV', 'Space'].includes(e.code)) release(); });
addEventListener('blur', release);

document.querySelectorAll('[data-i]').forEach((e) => e.prepend(icon(e.dataset.i)));
if (IS_WEB) {
  const pill = h('span', { class: 'web-pill', id: 'webPill', 'data-t': 'webBadge' }, t('webBadge'));
  $('title')?.querySelector('strong')?.after(pill);
  const dlLink = h('a', {
    id: 'btnDesktop',
    class: 'side-link',
    href: RELEASES_URL,
    target: '_blank',
    rel: 'noopener noreferrer',
    title: t('desktopApp'),
  }, icon('export'), h('span', { 'data-t': 'desktopApp' }, t('desktopApp')));
  $('side')?.append(dlLink);
}
new ResizeObserver(() => { resize(); fillRows(); }).observe($('stage'));
setSize();
setTheme(S.theme);
applyLang();
if (!IS_WEB) aiCtrl.refreshConfig();

const leave = () => { $('splash')?.classList.add('gone'); removeEventListener('keydown', skip, true); setTimeout(() => $('splash')?.remove(), 300); };
const skip = (e) => { e.preventDefault(); e.stopPropagation(); leave(); };
$('splash').onclick = leave;
addEventListener('keydown', skip, true);
setTimeout(leave, 850);
checkVersion();

// Draft recovery banner check
try {
  const rawDraft = localStorage.getItem(DRAFT_KEY);
  if (rawDraft) {
    const parsedDraft = JSON.parse(rawDraft);
    if (parsedDraft?.format === 'vectorin-project' && Array.isArray(parsedDraft.objects) && parsedDraft.objects.length) {
      $('draftBanner').hidden = false;
      $('btnRestoreDraft').onclick = () => {
        try { applyProjectData(parsedDraft); } catch (e) { toast(t('badProject') + e.message); }
        $('draftBanner').hidden = true;
      };
      $('btnDiscardDraft').onclick = clearDraft;
    }
  }
} catch { /* ignore corrupt draft */ }

// Per-tab heartbeat & single-instance open-file polling (Desktop only)
if (!IS_WEB) {
  async function sendHeartbeat() {
    try {
      const r = await api('heartbeat', JSON.stringify({ sessionId }), 'application/json');
      const data = await r.json();
      if (data?.openFile) {
        const fResp = await api('file?name=' + encodeURIComponent(data.openFile));
        const blob = await fResp.blob();
        load(new File([blob], data.openFile.split(/[\\/]/).pop()));
      }
    } catch { /* ignore transient offline */ }
  }
  sendHeartbeat();
  setInterval(sendHeartbeat, 5000);
  addEventListener('pagehide', () => {
    try {
      navigator.sendBeacon?.(`/api/bye?token=${encodeURIComponent(token)}&sid=${encodeURIComponent(sessionId)}`);
    } catch {}
  });
}

const start = new URLSearchParams(location.search).get('f');
if (start) guard(async () => load(new File([await (await api('file?name=' + encodeURIComponent(start))).blob()], start.split(/[\\/]/).pop())))();
