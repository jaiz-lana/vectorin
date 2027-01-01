use serde_json::{json, Value};
use std::io::Cursor;
use tokio::net::TcpListener;
use vectorin::config::AppConfig;
use vectorin::server::{build_router, AppState};

async fn spawn_server() -> (String, String, tokio::task::JoinHandle<()>) {
    let state = AppState::new(None);
    *state.config.lock().unwrap() = AppConfig::default();
    let token = state.token.clone();
    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind failed");
    let addr = listener.local_addr().expect("local_addr failed");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://127.0.0.1:{}", addr.port()), token, handle)
}

#[tokio::test]
async fn full_api_integration_suite() {
    let (base, token, handle) = spawn_server().await;
    let client = reqwest::Client::new();

    // 1. Index HTML injects token & version, static assets work
    let html = client
        .get(format!("{base}/"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!html.contains("__TOKEN__"));
    assert!(!html.contains("__VERSION__"));
    assert!(html.contains(&token));
    assert!(html.contains(env!("CARGO_PKG_VERSION")));

    let icon = client.get(format!("{base}/icon.svg")).send().await.unwrap();
    assert_eq!(icon.status(), 200);

    // 2. DNS rebinding / Origin security guards
    let bad_host = client
        .get(format!("{base}/"))
        .header("Host", "evil.example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_host.status(), 403);

    let bad_origin = client
        .get(format!("{base}/api/fonts"))
        .header("X-Token", &token)
        .header("Origin", "https://evil.example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_origin.status(), 403);

    // 3. Token guard & fonts
    let no_tok = client
        .get(format!("{base}/api/fonts"))
        .send()
        .await
        .unwrap();
    assert_eq!(no_tok.status(), 403);

    let fonts: Vec<String> = client
        .get(format!("{base}/api/fonts"))
        .header("X-Token", &token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!fonts.is_empty());

    // 4. BiDi text shaping (Latin, Arabic, Japanese graceful check)
    for (label, txt, must_nonempty) in [
        ("Latin", "Vectorin", true),
        ("Arabic", "مرحبا", true),
        ("Japanese", "テスト", false),
    ] {
        let resp = client
            .post(format!("{base}/api/text"))
            .header("X-Token", &token)
            .json(&json!({ "s": txt, "font": fonts[0], "bold": false }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "text {label} failed");
        let loops: Value = resp.json().await.unwrap();
        let arr = loops.as_array().unwrap();
        if must_nonempty {
            assert!(!arr.is_empty(), "text {label} returned empty loops");
        }
    }

    // 5. Image decode endpoint
    let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([220, 100, 50, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .unwrap();
    let decoded = client
        .post(format!("{base}/api/decode"))
        .header("X-Token", &token)
        .body(png_bytes)
        .send()
        .await
        .unwrap();
    assert_eq!(decoded.status(), 200);
    assert_eq!(decoded.headers().get("content-type").unwrap(), "image/png");

    // 6. Oversized image guard (5000x5000 > 16 MP -> 413)
    let too_big = client
        .post(format!("{base}/api/engine/image?w=5000&h=5000"))
        .header("X-Token", &token)
        .body(vec![0u8; 4])
        .send()
        .await
        .unwrap();
    assert_eq!(too_big.status(), 413);

    // 7. Engine pipeline (fast & precise with sessionId)
    let (w, h) = (64usize, 64usize);
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let c = if (16..48).contains(&x) && (16..48).contains(&y) {
                [230u8, 80, 40, 255]
            } else {
                [245u8, 245, 245, 255]
            };
            rgba[i..i + 4].copy_from_slice(&c);
        }
    }
    let up: Value = client
        .post(format!("{base}/api/engine/image?w={w}&h={h}"))
        .header("X-Token", &token)
        .body(rgba)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let image_id = up["imageId"].as_str().unwrap().to_string();

    let analyze: Value = client
        .post(format!("{base}/api/engine/analyze"))
        .header("X-Token", &token)
        .json(&json!({ "imageId": image_id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(analyze["suggested"].as_u64().unwrap() >= 2);

    for precise in [false, true] {
        let opts = json!({
            "type": if precise { "aa" } else { "alias" },
            "quality": "high",
            "precise": precise,
            "aa": precise
        });
        let seg_text = client
            .post(format!("{base}/api/engine/segment"))
            .header("X-Token", &token)
            .json(&json!({
                "imageId": image_id,
                "options": opts,
                "sessionId": "test-session-1"
            }))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let seg_done: Value = seg_text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .last()
            .and_then(|l| serde_json::from_str(l).ok())
            .unwrap();
        assert_eq!(seg_done["done"], true);
        let seg_id = seg_done["segId"].as_str().unwrap();
        let sw = seg_done["w"].as_u64().unwrap() as usize;
        let sh = seg_done["h"].as_u64().unwrap() as usize;

        let lab = client
            .get(format!("{base}/api/engine/seg/{seg_id}/lab"))
            .header("X-Token", &token)
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(lab.len(), sw * sh * 4);

        let trace_text = client
            .post(format!("{base}/api/engine/trace"))
            .header("X-Token", &token)
            .json(&json!({
                "imageId": image_id,
                "segId": seg_id,
                "options": opts,
                "sessionId": "test-session-1"
            }))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let tr_done: Value = trace_text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .last()
            .and_then(|l| serde_json::from_str(l).ok())
            .unwrap();
        assert_eq!(tr_done["done"], true);
        assert!(!tr_done["result"]["shapes"].as_array().unwrap().is_empty());
        assert!(tr_done["result"]["nodes"].as_u64().unwrap() > 0);
    }

    let del = client
        .delete(format!("{base}/api/engine/image/{image_id}"))
        .header("X-Token", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(del.status(), 200);

    // 8. Heartbeat + open-file delivery + bye via query token
    let hb1: Value = client
        .post(format!("{base}/api/heartbeat"))
        .header("X-Token", &token)
        .json(&json!({ "sessionId": "tab-a" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hb1["ok"], true);
    assert!(hb1["openFile"].is_null());

    let dummy_path = std::env::temp_dir().join("vectorin-open-test.png");
    std::fs::write(&dummy_path, b"png").unwrap();
    let of_resp: Value = client
        .post(format!("{base}/api/open-file"))
        .header("X-Token", &token)
        .json(&json!({ "path": dummy_path.to_string_lossy() }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(of_resp["delivered"], true);

    let hb2: Value = client
        .post(format!("{base}/api/heartbeat"))
        .header("X-Token", &token)
        .json(&json!({ "sessionId": "tab-a" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(hb2["openFile"].as_str().unwrap().contains("vectorin-open-test.png"));
    let _ = std::fs::remove_file(&dummy_path);

    let bye = client
        .post(format!("{base}/api/bye?token={token}&sid=tab-a"))
        .send()
        .await
        .unwrap();
    assert_eq!(bye.status(), 200);

    // 9. AI config & version check
    let ai_cfg: Value = client
        .get(format!("{base}/api/ai/config"))
        .header("X-Token", &token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ai_cfg["enabled"], false);
    assert_eq!(ai_cfg["hasKey"], false);
    assert_eq!(ai_cfg["keyStorage"], "none");

    let ver: Value = client
        .get(format!("{base}/api/version/check"))
        .header("X-Token", &token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ver["current"], env!("CARGO_PKG_VERSION"));
    assert_eq!(ver["unconfigured"], false);
    assert_eq!(ver["repo"], "jaiz-lana/vectorin");

    handle.abort();
}
