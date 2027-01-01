// Web Worker running Vectorin's pure-Rust WASM tracing engine 100% client-side.
import init, {
  upload_image,
  delete_image,
  analyze,
  segment,
  get_seg_lab,
  put_seg,
  trace,
} from './pkg/vectorin_wasm.js';

let ready = null;
function ensureInit() {
  if (!ready) ready = init();
  return ready;
}

self.onmessage = async (ev) => {
  const { id, op, args } = ev.data || {};
  try {
    await ensureInit();
    const progress = (stage, part) => {
      self.postMessage({ id, progress: { stage, part } });
    };

    if (op === 'upload') {
      const imageId = upload_image(args.px, args.w, args.h);
      self.postMessage({ id, ok: true, data: imageId });
    } else if (op === 'delete') {
      delete_image(args.imageId);
      self.postMessage({ id, ok: true, data: true });
    } else if (op === 'analyze') {
      const raw = analyze(args.imageId, JSON.stringify(args.alphaOpts || {}));
      self.postMessage({ id, ok: true, data: JSON.parse(raw) });
    } else if (op === 'segment') {
      const meta = JSON.parse(segment(args.imageId, JSON.stringify(args.options), progress));
      const lab = get_seg_lab(meta.segId);
      // Copy into an independent transferable Int32Array outside WASM linear memory.
      const out = new Int32Array(lab.length);
      out.set(lab);
      self.postMessage({ id, ok: true, data: { ...meta, lab: out } }, [out.buffer]);
    } else if (op === 'put_seg') {
      put_seg(args.segId, JSON.stringify(args.colors), args.lab);
      self.postMessage({ id, ok: true, data: true });
    } else if (op === 'trace') {
      const raw = trace(args.imageId, args.segId, JSON.stringify(args.options), progress);
      self.postMessage({ id, ok: true, data: JSON.parse(raw) });
    } else {
      throw new Error(`Unknown worker op: ${op}`);
    }
  } catch (err) {
    self.postMessage({ id, ok: false, error: err?.message || String(err) });
  }
};
