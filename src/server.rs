//! Axum HTTP server embedding `wwwroot/` and exposing native Rust APIs.

use crate::{
    ai::{self, VectorAiRequest},
    config::{self, AiConfigUpdate, AppConfig},
    engine::{self, AlphaOptions, CancelFlag, ProgressCallback, SegmentData, TraceOptions},
    fonts::{self, TextRequest},
    version,
};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path as AxumPath, Query, Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use base64::Engine as _;
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

pub const MAX_IMAGE_PIXELS: usize = 16_000_000;

#[derive(RustEmbed)]
#[folder = "wwwroot/"]
struct Assets;

const MAX_STORED_IMAGES: usize = 6;
const MAX_STORED_SEGS: usize = 6;

pub struct StoredImage {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

#[derive(Default)]
pub struct EngineStore {
    images: HashMap<String, Arc<StoredImage>>,
    image_order: VecDeque<String>,
    segs: HashMap<String, Arc<SegmentData>>,
    seg_order: VecDeque<String>,
}

impl EngineStore {
    fn put_image(&mut self, img: StoredImage) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.images.insert(id.clone(), Arc::new(img));
        self.image_order.push_back(id.clone());
        while self.image_order.len() > MAX_STORED_IMAGES {
            if let Some(old) = self.image_order.pop_front() {
                self.images.remove(&old);
            }
        }
        id
    }

    fn get_image(&self, id: &str) -> Option<Arc<StoredImage>> {
        self.images.get(id).cloned()
    }

    fn remove_image(&mut self, id: &str) {
        self.images.remove(id);
        self.image_order.retain(|x| x != id);
    }

    fn put_seg(&mut self, seg: SegmentData) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.segs.insert(id.clone(), Arc::new(seg));
        self.seg_order.push_back(id.clone());
        while self.seg_order.len() > MAX_STORED_SEGS {
            if let Some(old) = self.seg_order.pop_front() {
                self.segs.remove(&old);
            }
        }
        id
    }

    fn put_seg_with_id(&mut self, id: String, seg: SegmentData) {
        if !self.segs.contains_key(&id) {
            self.seg_order.push_back(id.clone());
        }
        self.segs.insert(id, Arc::new(seg));
        while self.seg_order.len() > MAX_STORED_SEGS {
            if let Some(old) = self.seg_order.pop_front() {
                self.segs.remove(&old);
            }
        }
    }

    fn get_seg(&self, id: &str) -> Option<Arc<SegmentData>> {
        self.segs.get(id).cloned()
    }
}

#[derive(Clone)]
pub struct AppState {
    pub token: String,
    pub version: String,
    pub config: Arc<Mutex<AppConfig>>,
    pub engine: Arc<Mutex<EngineStore>>,
    pub allowed_files: Arc<Mutex<HashSet<PathBuf>>>,
    pub allowed_dirs: Arc<Mutex<HashMap<String, PathBuf>>>,
    pub active_cancels: Arc<Mutex<HashMap<String, CancelFlag>>>,
    pub sessions: Arc<Mutex<HashMap<String, Instant>>>,
    pub had_client: Arc<AtomicBool>,
    pub last_activity: Arc<Mutex<Instant>>,
    pub pending_files: Arc<Mutex<VecDeque<PathBuf>>>,
}

impl AppState {
    pub fn new(initial_file: Option<PathBuf>) -> Self {
        let mut allowed_files = HashSet::new();
        if let Some(f) = initial_file {
            if let Ok(canon) = f.canonicalize() {
                allowed_files.insert(canon);
            } else {
                allowed_files.insert(f);
            }
        }
        Self {
            token: uuid::Uuid::new_v4().simple().to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            config: Arc::new(Mutex::new(config::load_config())),
            engine: Arc::new(Mutex::new(EngineStore::default())),
            allowed_files: Arc::new(Mutex::new(allowed_files)),
            allowed_dirs: Arc::new(Mutex::new(HashMap::new())),
            active_cancels: Arc::new(Mutex::new(HashMap::new())),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            had_client: Arc::new(AtomicBool::new(false)),
            last_activity: Arc::new(Mutex::new(Instant::now())),
            pending_files: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    pub fn should_auto_exit(&self) -> bool {
        if !self.had_client.load(Ordering::Relaxed) {
            return false;
        }
        let now = Instant::now();
        let active_empty = if let Ok(mut s) = self.sessions.lock() {
            s.retain(|_, ts| now.duration_since(*ts) <= Duration::from_secs(20));
            s.is_empty()
        } else {
            false
        };
        if !active_empty {
            return false;
        }
        self.last_activity
            .lock()
            .map(|t| now.duration_since(*t) > Duration::from_secs(5))
            .unwrap_or(false)
    }

    fn touch_activity(&self) {
        if let Ok(mut t) = self.last_activity.lock() {
            *t = Instant::now();
        }
    }
}

pub fn cleanup_old_temp_exports() {
    let dir = std::env::temp_dir().join("vectorin-open");
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(24 * 3600))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                if let Ok(mtime) = meta.modified() {
                    if mtime < cutoff {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
        }
    }
}

fn is_local_host(raw: &str) -> bool {
    let s = raw.trim().to_ascii_lowercase();
    let host = if let Some(rest) = s.strip_prefix('[') {
        match rest.split_once(']') {
            Some((inner, _)) => format!("[{inner}]"),
            None => return false,
        }
    } else {
        s.split(':').next().unwrap_or("").to_string()
    };
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
}

fn is_local_origin(raw: &str) -> bool {
    let s = raw.trim().to_ascii_lowercase();
    for prefix in ["http://127.0.0.1", "http://localhost", "http://[::1]"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            if rest.is_empty() || rest.starts_with(':') {
                return true;
            }
        }
    }
    false
}

async fn guard_local_origin(req: Request, next: Next) -> Response {
    if let Some(host) = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()) {
        if !is_local_host(host) {
            return (StatusCode::FORBIDDEN, "Forbidden host").into_response();
        }
    }
    if let Some(origin) = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
    {
        if !is_local_origin(origin) {
            return (StatusCode::FORBIDDEN, "Forbidden origin").into_response();
        }
    }
    next.run(req).await
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

async fn require_token(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let provided = req
        .headers()
        .get("x-token")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .or_else(|| {
            // Only POST /api/bye may pass token via query string (for navigator.sendBeacon)
            if req.method() == axum::http::Method::POST && req.uri().path() == "/bye" {
                req.uri()
                    .query()
                    .and_then(|q| query_param(q, "token"))
                    .map(|s| s.to_string())
            } else {
                None
            }
        })
        .unwrap_or_default();
    if provided != state.token {
        return (StatusCode::FORBIDDEN, "Invalid token").into_response();
    }
    next.run(req).await
}

pub fn build_router(state: AppState) -> Router {
    let api = Router::new()
        // Lifecycle & single-instance
        .route("/ping", get(api_ping))
        .route("/heartbeat", post(api_heartbeat))
        .route("/bye", post(api_bye))
        .route("/open-file", post(api_open_file))
        // Host utilities
        .route("/fonts", get(api_fonts))
        .route("/text", post(api_text))
        .route("/decode", post(api_decode))
        .route("/open", post(api_open))
        .route("/file", get(api_file))
        .route("/open-url", post(api_open_url))
        // Cross-browser native dialogs
        .route("/dialog/save", post(api_dialog_save))
        .route("/dialog/folder", post(api_dialog_folder))
        .route("/save-to-folder", post(api_save_to_folder))
        // Multi-core native Rust engine
        .route("/engine/image", post(api_engine_upload_image))
        .route("/engine/image/:id", delete(api_engine_delete_image))
        .route("/engine/analyze", post(api_engine_analyze))
        .route("/engine/segment", post(api_engine_segment))
        .route("/engine/seg/:id/lab", get(api_engine_get_lab))
        .route("/engine/seg/:id", put(api_engine_put_seg))
        .route("/engine/trace", post(api_engine_trace))
        .route("/engine/cancel", post(api_engine_cancel))
        // Optional AI Vector & Version check
        .route("/ai/config", get(api_ai_get_config).post(api_ai_set_config))
        .route("/ai/test", post(api_ai_test))
        .route("/ai/vector", post(api_ai_vector))
        .route("/version/check", get(api_version_check))
        .layer(middleware::from_fn_with_state(state.clone(), require_token));

    Router::new()
        .nest("/api", api)
        .route("/", get(serve_index))
        .route("/*path", get(serve_static))
        .layer(middleware::from_fn(guard_local_origin))
        .layer(DefaultBodyLimit::max(128 * 1024 * 1024)) // 128 MB for large RGBA uploads
        .with_state(state)
}

async fn serve_index(State(state): State<AppState>) -> Response {
    let Some(file) = Assets::get("index.html") else {
        return (StatusCode::NOT_FOUND, "index.html missing").into_response();
    };
    let html = String::from_utf8_lossy(&file.data)
        .replace("__TOKEN__", &state.token)
        .replace("__VERSION__", &state.version);
    let mut resp = (StatusCode::OK, html).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn serve_static(AxumPath(path): AxumPath<String>) -> Response {
    let clean = path.trim_start_matches('/');
    if clean.is_empty() {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let Some(asset) = Assets::get(clean) else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    let mime = mime_guess::from_path(clean).first_or_octet_stream();
    let mut resp = (StatusCode::OK, asset.data.into_owned()).into_response();
    if let Ok(val) = HeaderValue::from_str(mime.as_ref()) {
        resp.headers_mut().insert(header::CONTENT_TYPE, val);
    }
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/* ---------- lifecycle & single-instance routes ---------- */

async fn api_ping(State(state): State<AppState>) -> Response {
    Json(json!({ "ok": true, "version": state.version })).into_response()
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SessionBody {
    #[serde(default)]
    session_id: Option<String>,
}

async fn api_heartbeat(State(state): State<AppState>, body: Bytes) -> Response {
    let parsed: SessionBody = if body.is_empty() {
        SessionBody::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let sid = parsed.session_id.unwrap_or_else(|| "default".to_string());
    state.had_client.store(true, Ordering::Relaxed);
    state.touch_activity();
    if let Ok(mut s) = state.sessions.lock() {
        s.insert(sid, Instant::now());
    }
    let next_file = state
        .pending_files
        .lock()
        .ok()
        .and_then(|mut q| q.pop_front())
        .map(|p| p.to_string_lossy().to_string());
    Json(json!({ "ok": true, "openFile": next_file })).into_response()
}

#[derive(Deserialize, Default)]
struct ByeQuery {
    #[serde(default)]
    sid: Option<String>,
}

async fn api_bye(
    State(state): State<AppState>,
    Query(q): Query<ByeQuery>,
    body: Bytes,
) -> Response {
    let parsed: SessionBody = if body.is_empty() {
        SessionBody::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let sid = q
        .sid
        .or(parsed.session_id)
        .unwrap_or_else(|| "default".to_string());
    if let Ok(mut s) = state.sessions.lock() {
        s.remove(&sid);
    }
    if let Ok(mut cancels) = state.active_cancels.lock() {
        if let Some(flag) = cancels.remove(&sid) {
            flag.store(true, Ordering::Relaxed);
        }
    }
    state.touch_activity();
    (StatusCode::OK, "ok").into_response()
}

#[derive(Deserialize)]
struct OpenFileBody {
    path: String,
}

async fn api_open_file(
    State(state): State<AppState>,
    Json(body): Json<OpenFileBody>,
) -> Response {
    let requested = PathBuf::from(&body.path);
    let canon = requested.canonicalize().unwrap_or(requested);
    if !canon.is_file() {
        return (StatusCode::NOT_FOUND, "File not found").into_response();
    }
    if let Ok(mut allowed) = state.allowed_files.lock() {
        allowed.insert(canon.clone());
    }
    let now = Instant::now();
    let has_active = state
        .sessions
        .lock()
        .map(|mut s| {
            s.retain(|_, ts| now.duration_since(*ts) <= Duration::from_secs(15));
            !s.is_empty()
        })
        .unwrap_or(false);
    if has_active {
        if let Ok(mut q) = state.pending_files.lock() {
            q.push_back(canon);
        }
        state.touch_activity();
    }
    Json(json!({ "ok": true, "delivered": has_active })).into_response()
}

/* ---------- host utility routes ---------- */

async fn api_fonts() -> Response {
    match tokio::task::spawn_blocking(fonts::list_system_fonts).await {
        Ok(list) => Json(list).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_text(body: Bytes) -> Response {
    let req: TextRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("Invalid JSON: {e}")).into_response(),
    };
    match tokio::task::spawn_blocking(move || fonts::text_to_loops(&req)).await {
        Ok(Ok(loops)) => Json(loops).into_response(),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, msg).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_decode(body: Bytes) -> Response {
    let res = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let img = image::load_from_memory(&body).map_err(|e| format!("Decode failed: {e}"))?;
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|e| format!("PNG encode failed: {e}"))?;
        Ok(png)
    })
    .await;

    match res {
        Ok(Ok(bytes)) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            resp.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
            resp
        }
        Ok(Err(msg)) => (StatusCode::UNSUPPORTED_MEDIA_TYPE, msg).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct NameQuery {
    name: String,
}

fn safe_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("vectorin-output.svg");
    let cleaned: String = base
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    if cleaned.trim().is_empty() {
        "vectorin-output.svg".to_string()
    } else {
        cleaned
    }
}

async fn api_open(Query(q): Query<NameQuery>, body: Bytes) -> Response {
    let fname = safe_filename(&q.name);
    let target = std::env::temp_dir()
        .join("vectorin-open")
        .join(format!("{}-{fname}", uuid::Uuid::new_v4().simple()));
    if let Some(parent) = target.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(e) = fs::write(&target, &body) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    if let Err(e) = open::that(&target) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    (StatusCode::OK, "ok").into_response()
}

async fn api_file(State(state): State<AppState>, Query(q): Query<NameQuery>) -> Response {
    let requested = PathBuf::from(&q.name);
    let canon = requested.canonicalize().unwrap_or(requested);
    let allowed = state
        .allowed_files
        .lock()
        .map(|s| s.contains(&canon))
        .unwrap_or(false);
    if !allowed {
        return (StatusCode::FORBIDDEN, "File not allowed").into_response();
    }
    match fs::read(&canon) {
        Ok(bytes) => {
            let mime = mime_guess::from_path(&canon).first_or_octet_stream();
            let mut resp = (StatusCode::OK, bytes).into_response();
            if let Ok(val) = HeaderValue::from_str(mime.as_ref()) {
                resp.headers_mut().insert(header::CONTENT_TYPE, val);
            }
            resp
        }
        Err(e) => (StatusCode::NOT_FOUND, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct OpenUrlBody {
    url: String,
}

async fn api_open_url(Json(body): Json<OpenUrlBody>) -> Response {
    if !body.url.starts_with("https://") {
        return (StatusCode::BAD_REQUEST, "Only https:// URLs are allowed").into_response();
    }
    match open::that(&body.url) {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/* ---------- cross-browser native file/folder dialogs ---------- */

async fn api_dialog_save(Query(q): Query<NameQuery>, body: Bytes) -> Response {
    let suggested = safe_filename(&q.name);
    let ext = Path::new(&suggested)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();

    let picked = tokio::task::spawn_blocking(move || {
        let mut dlg = rfd::FileDialog::new().set_file_name(&suggested);
        if !ext.is_empty() {
            dlg = dlg.add_filter(ext.to_uppercase(), &[ext.as_str()]);
        }
        dlg.save_file()
    })
    .await;

    let Ok(maybe_path) = picked else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Dialog failed").into_response();
    };
    let Some(path) = maybe_path else {
        return Json(json!({ "saved": false })).into_response();
    };
    if let Err(e) = fs::write(&path, &body) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    Json(json!({ "saved": true, "name": name })).into_response()
}

async fn api_dialog_folder(State(state): State<AppState>) -> Response {
    let picked = tokio::task::spawn_blocking(|| rfd::FileDialog::new().pick_folder()).await;
    let Ok(maybe_dir) = picked else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Dialog failed").into_response();
    };
    let Some(dir) = maybe_dir else {
        return Json(json!({ "cancelled": true })).into_response();
    };
    let id = uuid::Uuid::new_v4().simple().to_string();
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| dir.display().to_string());
    if let Ok(mut map) = state.allowed_dirs.lock() {
        map.insert(id.clone(), dir);
    }
    Json(json!({ "id": id, "name": name })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveToFolderQuery {
    dir_id: String,
    name: String,
    ext: String,
}

async fn api_save_to_folder(
    State(state): State<AppState>,
    Query(q): Query<SaveToFolderQuery>,
    body: Bytes,
) -> Response {
    let Some(dir) = state
        .allowed_dirs
        .lock()
        .ok()
        .and_then(|m| m.get(&q.dir_id).cloned())
    else {
        return (StatusCode::FORBIDDEN, "Unknown folder id").into_response();
    };
    let base_stem = safe_filename(&q.name);
    let ext = q
        .ext
        .trim()
        .trim_start_matches('.')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>();
    if ext.is_empty() {
        return (StatusCode::BAD_REQUEST, "Invalid extension").into_response();
    }

    // Never overwrite existing file: picks "name (1).ext" when taken
    let mut n = 0usize;
    let (target, final_name) = loop {
        let candidate_name = if n == 0 {
            format!("{base_stem}.{ext}")
        } else {
            format!("{base_stem} ({n}).{ext}")
        };
        let p = dir.join(&candidate_name);
        if !p.exists() {
            break (p, candidate_name);
        }
        n += 1;
    };

    if let Err(e) = fs::write(&target, &body) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(json!({ "name": final_name })).into_response()
}

/* ---------- multi-core native Rust tracing engine routes ---------- */

#[derive(Deserialize)]
struct ImageDimQuery {
    w: usize,
    h: usize,
}

async fn api_engine_upload_image(
    State(state): State<AppState>,
    Query(q): Query<ImageDimQuery>,
    body: Bytes,
) -> Response {
    let pixels = q.w.saturating_mul(q.h);
    if pixels > MAX_IMAGE_PIXELS {
        return (StatusCode::PAYLOAD_TOO_LARGE, "Image exceeds 16 MP limit").into_response();
    }
    let expected = pixels.saturating_mul(4);
    if q.w == 0 || q.h == 0 || body.len() != expected {
        return (StatusCode::BAD_REQUEST, "Invalid RGBA dimensions or length").into_response();
    }
    let id = state
        .engine
        .lock()
        .unwrap()
        .put_image(StoredImage {
            w: q.w,
            h: q.h,
            px: body.to_vec(),
        });
    Json(json!({ "imageId": id })).into_response()
}

async fn api_engine_delete_image(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    state.engine.lock().unwrap().remove_image(&id);
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnalyzeReq {
    image_id: String,
    #[serde(default)]
    alpha_opts: AlphaOptions,
}

async fn api_engine_analyze(
    State(state): State<AppState>,
    Json(req): Json<AnalyzeReq>,
) -> Response {
    let Some(img) = state.engine.lock().unwrap().get_image(&req.image_id) else {
        return (StatusCode::NOT_FOUND, "Image not found").into_response();
    };
    match tokio::task::spawn_blocking(move || {
        engine::palette::analyze(&img.px, img.w, img.h, &req.alpha_opts)
    })
    .await
    {
        Ok(res) => Json(res).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_engine_cancel(State(state): State<AppState>, body: Bytes) -> Response {
    let parsed: SessionBody = if body.is_empty() {
        SessionBody::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let sid = parsed.session_id.unwrap_or_else(|| "default".to_string());
    if let Some(flag) = state.active_cancels.lock().unwrap().get(&sid) {
        flag.store(true, Ordering::Relaxed);
    }
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SegmentReq {
    image_id: String,
    options: TraceOptions,
    #[serde(default)]
    independent: bool,
    #[serde(default)]
    session_id: Option<String>,
}

fn ndjson_response(rx: mpsc::Receiver<Result<String, std::io::Error>>) -> Response {
    let body = axum::body::Body::from_stream(ReceiverStream::new(rx));
    let mut resp = Response::new(body);
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-ndjson; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn api_engine_segment(
    State(state): State<AppState>,
    Json(req): Json<SegmentReq>,
) -> Response {
    let Some(img) = state.engine.lock().unwrap().get_image(&req.image_id) else {
        return (StatusCode::NOT_FOUND, "Image not found").into_response();
    };

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_key = req
        .session_id
        .clone()
        .unwrap_or_else(|| "default".to_string());
    if !req.independent || req.session_id.is_some() {
        if let Some(prev) = state
            .active_cancels
            .lock()
            .unwrap()
            .insert(cancel_key, cancel.clone())
        {
            prev.store(true, Ordering::Relaxed);
        }
    }

    let (tx, rx) = mpsc::channel::<Result<String, std::io::Error>>(64);
    let engine_store = state.engine.clone();

    tokio::task::spawn_blocking(move || {
        let tx_prog = tx.clone();
        let cancel_prog = cancel.clone();
        let progress: ProgressCallback = Arc::new(move |stage: &str, part: Option<f64>| {
            if tx_prog.is_closed() {
                cancel_prog.store(true, Ordering::Relaxed);
                return;
            }
            let line = match part {
                Some(p) => format!("{}\n", json!({ "stage": stage, "part": p })),
                None => format!("{}\n", json!({ "stage": stage })),
            };
            let _ = tx_prog.try_send(Ok(line));
        });

        let result = if req.options.precise {
            engine::refine::precise_segment(
                &img.px,
                img.w,
                img.h,
                &req.options,
                Some(&progress),
                Some(&cancel),
            )
        } else {
            engine::segment::segment(
                &img.px,
                img.w,
                img.h,
                &req.options,
                Some(&progress),
                Some(&cancel),
            )
        };

        let msg = match result {
            Some(seg) => {
                let w = seg.w;
                let h = seg.h;
                let s = seg.s;
                let colors = seg.colors.clone();
                let has_sure = seg.sure.is_some();
                let downscaled = seg.full;
                let seg_id = engine_store.lock().unwrap().put_seg(seg);
                json!({
                    "done": true,
                    "segId": seg_id,
                    "w": w,
                    "h": h,
                    "s": s,
                    "colors": colors,
                    "hasSure": has_sure,
                    "downscaled": downscaled
                })
            }
            None => json!({ "cancelled": true }),
        };
        let _ = tx.blocking_send(Ok(format!("{msg}\n")));
    });

    ndjson_response(rx)
}

async fn api_engine_get_lab(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let Some(seg) = state.engine.lock().unwrap().get_seg(&id) else {
        return (StatusCode::NOT_FOUND, "Segment not found").into_response();
    };
    let mut bytes = Vec::with_capacity(seg.lab.len() * 4);
    for &v in &seg.lab {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    let mut resp = (StatusCode::OK, bytes).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    resp
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PutSegBody {
    colors: Vec<Vec<u8>>,
    lab_base64: String,
}

async fn api_engine_put_seg(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<PutSegBody>,
) -> Response {
    let raw = match base64::engine::general_purpose::STANDARD.decode(&body.lab_base64) {
        Ok(b) => b,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("Invalid base64: {e}")).into_response(),
    };
    if raw.len() % 4 != 0 {
        return (StatusCode::BAD_REQUEST, "lab byte length must be multiple of 4").into_response();
    }
    let lab: Vec<i32> = raw
        .chunks_exact(4)
        .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();

    let mut store = state.engine.lock().unwrap();
    let Some(old) = store.get_seg(&id) else {
        return (StatusCode::NOT_FOUND, "Segment not found").into_response();
    };
    if lab.len() != old.w * old.h {
        return (StatusCode::BAD_REQUEST, "lab size mismatch").into_response();
    }
    let updated = SegmentData {
        w: old.w,
        h: old.h,
        s: old.s,
        lab,
        colors: body.colors,
        sure: old.sure.clone(),
        px: old.px.clone(),
        full: old.full,
        sigma: old.sigma,
        slack: old.slack,
        noise: old.noise,
    };
    store.put_seg_with_id(id, updated);
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TraceReq {
    image_id: String,
    seg_id: String,
    options: TraceOptions,
    #[serde(default)]
    independent: bool,
    #[serde(default)]
    session_id: Option<String>,
}

async fn api_engine_trace(
    State(state): State<AppState>,
    Json(req): Json<TraceReq>,
) -> Response {
    let (img, seg) = {
        let store = state.engine.lock().unwrap();
        (store.get_image(&req.image_id), store.get_seg(&req.seg_id))
    };
    let (Some(img), Some(seg)) = (img, seg) else {
        return (StatusCode::NOT_FOUND, "Image or segment not found").into_response();
    };

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_key = req
        .session_id
        .clone()
        .unwrap_or_else(|| "default".to_string());
    if !req.independent || req.session_id.is_some() {
        if let Some(prev) = state
            .active_cancels
            .lock()
            .unwrap()
            .insert(cancel_key, cancel.clone())
        {
            prev.store(true, Ordering::Relaxed);
        }
    }

    let (tx, rx) = mpsc::channel::<Result<String, std::io::Error>>(32);
    tokio::task::spawn_blocking(move || {
        let tx_prog = tx.clone();
        let cancel_prog = cancel.clone();
        let progress: ProgressCallback = Arc::new(move |stage: &str, part: Option<f64>| {
            if tx_prog.is_closed() {
                cancel_prog.store(true, Ordering::Relaxed);
                return;
            }
            let line = match part {
                Some(p) => format!("{}\n", json!({ "stage": stage, "part": p })),
                None => format!("{}\n", json!({ "stage": stage })),
            };
            let _ = tx_prog.try_send(Ok(line));
        });

        let msg = match engine::trace::trace(&img.px, &seg, &req.options, Some(&progress), Some(&cancel)) {
            Some(vec) => json!({ "done": true, "result": vec }),
            None => json!({ "cancelled": true }),
        };
        let _ = tx.blocking_send(Ok(format!("{msg}\n")));
    });

    ndjson_response(rx)
}

/* ---------- AI Vector & version routes ---------- */

async fn api_ai_get_config(State(state): State<AppState>) -> Response {
    let pub_cfg = state.config.lock().unwrap().ai.to_public();
    Json(pub_cfg).into_response()
}

async fn api_ai_set_config(
    State(state): State<AppState>,
    Json(update): Json<AiConfigUpdate>,
) -> Response {
    let snapshot = {
        let mut cfg = state.config.lock().unwrap();
        if let Some(v) = update.enabled {
            cfg.ai.enabled = v;
        }
        if let Some(v) = update.provider {
            cfg.ai.provider = v;
        }
        if let Some(v) = update.base_url {
            cfg.ai.base_url = v;
        }
        if let Some(v) = update.model {
            cfg.ai.model = v;
        }
        if let Some(v) = update.temperature {
            cfg.ai.temperature = v.clamp(0.0, 1.5);
        }
        if update.clear_key.unwrap_or(false) {
            cfg.ai.api_key.clear();
        } else if let Some(k) = update.api_key {
            if !k.trim().is_empty() {
                cfg.ai.api_key = k.trim().to_string();
            }
        }
        cfg.clone()
    };
    match config::save_config(&snapshot) {
        Ok(in_keyring) => {
            let mut cfg = state.config.lock().unwrap();
            cfg.ai.api_key_in_keyring = in_keyring;
            Json(cfg.ai.to_public()).into_response()
        }
        Err(e) => {
            (StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to save config: {e}"))
                .into_response()
        }
    }
}

async fn api_ai_test(State(state): State<AppState>) -> Response {
    let ai_cfg = state.config.lock().unwrap().ai.clone();
    let res = ai::test_connection(&ai_cfg).await;
    Json(res).into_response()
}

async fn api_ai_vector(
    State(state): State<AppState>,
    Json(req): Json<VectorAiRequest>,
) -> Response {
    let ai_cfg = state.config.lock().unwrap().ai.clone();
    match ai::run_vector_skill(&ai_cfg, &req).await {
        Ok(res) => Json(res).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
    }
}

async fn api_version_check(State(state): State<AppState>) -> Response {
    let repo = state.config.lock().unwrap().github_repo.clone();
    let res = version::check_latest_version(&state.version, &repo).await;
    Json(res).into_response()
}
