//! WebAssembly wrapper for Vectorin's pure-Rust tracing engine.
//!
//! Runs completely client-side inside a browser Web Worker so no user image
//! ever leaves the device. Parallel `rayon` tile solving gracefully runs
//! single-threaded on `wasm32-unknown-unknown`.

#[path = "../../src/engine/mod.rs"]
mod engine;

use engine::{AlphaOptions, ProgressCallback, SegmentData, TraceOptions};
use serde_json::json;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use wasm_bindgen::prelude::*;

const MAX_WEB_PIXELS: usize = 2_100_000;
const MAX_STORED_ITEMS: usize = 3;

struct StoredImage {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

#[derive(Default)]
struct WasmStore {
    next_id: u32,
    images: HashMap<u32, StoredImage>,
    image_order: VecDeque<u32>,
    segs: HashMap<u32, SegmentData>,
    seg_order: VecDeque<u32>,
}

impl WasmStore {
    fn put_image(&mut self, img: StoredImage) -> u32 {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        self.images.insert(id, img);
        self.image_order.push_back(id);
        while self.image_order.len() > MAX_STORED_ITEMS {
            if let Some(old) = self.image_order.pop_front() {
                self.images.remove(&old);
            }
        }
        id
    }

    fn put_seg(&mut self, seg: SegmentData) -> u32 {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        self.segs.insert(id, seg);
        self.seg_order.push_back(id);
        while self.seg_order.len() > MAX_STORED_ITEMS {
            if let Some(old) = self.seg_order.pop_front() {
                self.segs.remove(&old);
            }
        }
        id
    }
}

thread_local! {
    static STORE: RefCell<WasmStore> = RefCell::new(WasmStore::default());
}

fn err_js(msg: impl ToString) -> JsValue {
    JsValue::from_str(&msg.to_string())
}

fn make_progress(cb: Option<js_sys::Function>) -> Option<ProgressCallback> {
    cb.map(|f| {
        // Safety: WASM executes on a single Web Worker thread.
        let send_f = SendJsFn(f);
        Arc::new(move |stage: &str, part: Option<f64>| {
            let s = JsValue::from_str(stage);
            let p = match part {
                Some(v) => JsValue::from_f64(v),
                None => JsValue::UNDEFINED,
            };
            let _ = send_f.0.call2(&JsValue::NULL, &s, &p);
        }) as ProgressCallback
    })
}

struct SendJsFn(js_sys::Function);
// On wasm32-unknown-unknown without threads, everything lives on the worker's single thread.
unsafe impl Send for SendJsFn {}
unsafe impl Sync for SendJsFn {}

#[wasm_bindgen]
pub fn upload_image(px: &[u8], w: usize, h: usize) -> Result<String, JsValue> {
    let pixels = w.saturating_mul(h);
    if w == 0 || h == 0 {
        return Err(err_js("Invalid image dimensions"));
    }
    if pixels > MAX_WEB_PIXELS {
        return Err(err_js("Image exceeds Web edition 2 MP limit"));
    }
    if px.len() != pixels.saturating_mul(4) {
        return Err(err_js("Invalid RGBA buffer length"));
    }
    let id = STORE.with(|st| {
        st.borrow_mut().put_image(StoredImage {
            w,
            h,
            px: px.to_vec(),
        })
    });
    Ok(id.to_string())
}

#[wasm_bindgen]
pub fn delete_image(image_id: &str) {
    let Ok(id) = image_id.parse::<u32>() else {
        return;
    };
    STORE.with(|st| {
        let mut s = st.borrow_mut();
        s.images.remove(&id);
        s.image_order.retain(|&x| x != id);
    });
}

#[wasm_bindgen]
pub fn analyze(image_id: &str, alpha_opts_json: &str) -> Result<String, JsValue> {
    let id = image_id.parse::<u32>().map_err(|_| err_js("Invalid imageId"))?;
    let alpha_opts: AlphaOptions = if alpha_opts_json.trim().is_empty() {
        AlphaOptions::default()
    } else {
        serde_json::from_str(alpha_opts_json).map_err(err_js)?
    };
    let (px, w, h) = STORE.with(|st| {
        let s = st.borrow();
        s.images
            .get(&id)
            .map(|img| (img.px.clone(), img.w, img.h))
            .ok_or_else(|| err_js("Image not found"))
    })?;
    let res = engine::palette::analyze(&px, w, h, &alpha_opts);
    serde_json::to_string(&res).map_err(err_js)
}

#[wasm_bindgen]
pub fn segment(
    image_id: &str,
    options_json: &str,
    on_progress: Option<js_sys::Function>,
) -> Result<String, JsValue> {
    let id = image_id.parse::<u32>().map_err(|_| err_js("Invalid imageId"))?;
    let options: TraceOptions = serde_json::from_str(options_json).map_err(err_js)?;
    let (px, w, h) = STORE.with(|st| {
        let s = st.borrow();
        s.images
            .get(&id)
            .map(|img| (img.px.clone(), img.w, img.h))
            .ok_or_else(|| err_js("Image not found"))
    })?;
    let prog = make_progress(on_progress);
    let seg = if options.precise {
        engine::refine::precise_segment(&px, w, h, &options, prog.as_ref(), None)
    } else {
        engine::segment::segment(&px, w, h, &options, prog.as_ref(), None)
    }
    .ok_or_else(|| err_js("Segmentation cancelled"))?;

    let meta = json!({
        "w": seg.w,
        "h": seg.h,
        "s": seg.s,
        "colors": seg.colors,
        "hasSure": seg.sure.is_some(),
        "downscaled": seg.full,
    });
    let seg_id = STORE.with(|st| st.borrow_mut().put_seg(seg));
    let mut out = meta;
    out["segId"] = json!(seg_id.to_string());
    serde_json::to_string(&out).map_err(err_js)
}

#[wasm_bindgen]
pub fn get_seg_lab(seg_id: &str) -> Result<js_sys::Int32Array, JsValue> {
    let id = seg_id.parse::<u32>().map_err(|_| err_js("Invalid segId"))?;
    STORE.with(|st| {
        let s = st.borrow();
        let seg = s.segs.get(&id).ok_or_else(|| err_js("Segment not found"))?;
        Ok(js_sys::Int32Array::from(seg.lab.as_slice()))
    })
}

#[wasm_bindgen]
pub fn put_seg(seg_id: &str, colors_json: &str, lab: &[i32]) -> Result<(), JsValue> {
    let id = seg_id.parse::<u32>().map_err(|_| err_js("Invalid segId"))?;
    let colors: Vec<Vec<u8>> = serde_json::from_str(colors_json).map_err(err_js)?;
    STORE.with(|st| {
        let mut s = st.borrow_mut();
        let seg = s.segs.get_mut(&id).ok_or_else(|| err_js("Segment not found"))?;
        if lab.len() != seg.w * seg.h {
            return Err(err_js("lab size mismatch"));
        }
        seg.colors = colors;
        seg.lab = lab.to_vec();
        Ok(())
    })
}

#[wasm_bindgen]
pub fn trace(
    image_id: &str,
    seg_id: &str,
    options_json: &str,
    on_progress: Option<js_sys::Function>,
) -> Result<String, JsValue> {
    let iid = image_id.parse::<u32>().map_err(|_| err_js("Invalid imageId"))?;
    let sid = seg_id.parse::<u32>().map_err(|_| err_js("Invalid segId"))?;
    let options: TraceOptions = serde_json::from_str(options_json).map_err(err_js)?;
    let (px, seg) = STORE.with(|st| {
        let s = st.borrow();
        let px = s
            .images
            .get(&iid)
            .map(|img| img.px.clone())
            .ok_or_else(|| err_js("Image not found"))?;
        let seg = s
            .segs
            .get(&sid)
            .cloned()
            .ok_or_else(|| err_js("Segment not found"))?;
        Ok::<_, JsValue>((px, seg))
    })?;
    let prog = make_progress(on_progress);
    let vec = engine::trace::trace(&px, &seg, &options, prog.as_ref(), None)
        .ok_or_else(|| err_js("Tracing cancelled"))?;
    serde_json::to_string(&vec).map_err(err_js)
}
