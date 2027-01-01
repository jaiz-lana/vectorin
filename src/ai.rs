//! Optional multi-provider AI Vector assistant proxy.
//!
//! Supports OpenAI, Google Gemini, Anthropic Claude, OpenRouter, and any
//! OpenAI-compatible Custom URL (Ollama, Groq, DeepSeek, LM Studio, etc.).
//! Focuses exclusively on 4 specialized Vector skills:
//! - `generate`: text -> clean SVG vector artwork
//! - `edit`: existing/selected SVG + instruction -> refined SVG
//! - `palette`: current drawing colors + style prompt -> harmonious palette & recolor map
//! - `trace_advisor`: raster preview image (vision) -> recommended Vectorin TraceOptions

use crate::config::AiConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Instant;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorAiRequest {
    /// "generate" | "edit" | "palette" | "trace_advisor"
    pub skill: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default = "default_lang")]
    pub lang: String,
    #[serde(default)]
    pub svg: Option<String>,
    #[serde(default)]
    pub colors: Option<Vec<String>>,
    #[serde(default)]
    pub image_base64: Option<String>,
    #[serde(default)]
    pub image_mime: Option<String>,
}

fn default_lang() -> String {
    "id".to_string()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTestResult {
    pub ok: bool,
    pub message: String,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorAiResponse {
    pub skill: String,
    pub summary: String,
    pub svg: Option<String>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub palette: Option<Vec<String>>,
    pub mapping: Option<Value>,
    pub options: Option<Value>,
    pub raw: Option<String>,
}

fn lang_name(code: &str) -> &'static str {
    match code {
        "id" => "Indonesian",
        "ar" => "Arabic",
        "ja" => "Japanese",
        "zh" => "Simplified Chinese",
        _ => "English",
    }
}

fn system_prompt_for(skill: &str, lang: &str) -> String {
    let ln = lang_name(lang);
    match skill {
        "generate" => format!(
            "You are Vectorin AI, a master vector graphics designer and SVG engineer. \
Your job is to generate clean, editable, production-quality SVG vector artwork from user descriptions. \
Rules:\n\
- Always reply with ONE strict JSON object and NO markdown prose outside JSON.\n\
- JSON format: {{\"summary\": \"...\", \"width\": 1024, \"height\": 1024, \"svg\": \"<svg xmlns=\\\"http://www.w3.org/2000/svg\\\" viewBox=\\\"0 0 1024 1024\\\">...</svg>\"}}\n\
- Write \"summary\" in {ln}.\n\
- Use clean geometric primitives (<path>, <circle>, <ellipse>, <rect>, <polygon>, <polyline>) with crisp Bezier curves and solid hex fill/stroke colors.\n\
- Do NOT use <image>, <script>, <foreignObject>, external URLs, or complex SVG filters.\n\
- Keep shapes layered logically back-to-front so the user can edit individual paths in Vectorin."
        ),
        "edit" => format!(
            "You are Vectorin AI, an expert vector graphics editor. \
Refine, simplify, restyle, or modify the provided SVG strictly following the user's instruction. \
Rules:\n\
- Always reply with ONE strict JSON object and NO prose outside JSON.\n\
- JSON format: {{\"summary\": \"...\", \"width\": 1024, \"height\": 1024, \"svg\": \"<svg ...>...</svg>\"}}\n\
- Write \"summary\" in {ln}.\n\
- Preserve the viewBox dimensions unless asked to change them.\n\
- Output clean, valid SVG shapes with solid hex colors only (no <image>, <script>, or external links)."
        ),
        "palette" => format!(
            "You are Vectorin AI, a color theory specialist for vector illustration and branding. \
Generate a harmonious vector color palette and map the existing drawing colors cleanly to new hex colors. \
Rules:\n\
- Always reply with ONE strict JSON object and NO prose outside JSON.\n\
- JSON format: {{\"summary\": \"...\", \"palette\": [\"#112233\", ...], \"mapping\": {{\"#oldhex\": \"#newhex\"}}}}\n\
- Write \"summary\" in {ln}.\n\
- Use lowercase 6-digit hex strings (#rrggbb). Map every provided existing color to a cohesive new color when existing colors are given."
        ),
        "trace_advisor" => format!(
            "You are Vectorin AI, an expert in raster-to-vector tracing parameters for Vectorin. \
Analyze the provided image preview and recommend the optimal tracing configuration. \
Rules:\n\
- Always reply with ONE strict JSON object and NO prose outside JSON.\n\
- JSON format: {{\"summary\": \"...\", \"options\": {{\"type\": \"aa\"|\"alias\"|\"photo\", \"quality\": \"high\"|\"medium\"|\"low\", \"colorMode\": \"flex\"|\"fixed\", \"nColors\": 2-24, \"complexity\": 0-100, \"smooth\": 0-100, \"nodes\": 0-100, \"corners\": true|false, \"removeBg\": \"none\"|\"edge\"|\"all\"}}}}\n\
- Write \"summary\" in {ln} explaining briefly why these settings best fit the image."
        ),
        _ => format!("You are Vectorin AI. Reply with valid JSON. Write summary in {ln}."),
    }
}

fn user_prompt_for(req: &VectorAiRequest) -> String {
    match req.skill.as_str() {
        "generate" => format!("Create clean vector artwork for: {}", req.prompt.trim()),
        "edit" => format!(
            "Instruction: {}\n\nCurrent SVG:\n{}",
            req.prompt.trim(),
            req.svg.as_deref().unwrap_or("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1024 1024\"></svg>")
        ),
        "palette" => {
            let cols = req
                .colors
                .as_ref()
                .map(|c| c.join(", "))
                .unwrap_or_else(|| "(none)".to_string());
            format!(
                "Palette goal: {}\n\nExisting drawing colors: {}",
                req.prompt.trim(),
                cols
            )
        }
        "trace_advisor" => {
            if req.prompt.trim().is_empty() {
                "Inspect this image and recommend the best Vectorin tracing parameters.".to_string()
            } else {
                format!(
                    "Inspect this image and recommend the best Vectorin tracing parameters. Extra goal: {}",
                    req.prompt.trim()
                )
            }
        }
        _ => req.prompt.trim().to_string(),
    }
}

fn extract_json_object(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some(v);
    }
    // Strip ```json ... ``` fences
    if let Some(start) = trimmed.find("```") {
        let after = &trimmed[start + 3..];
        let body = after
            .strip_prefix("json")
            .or_else(|| after.strip_prefix("JSON"))
            .unwrap_or(after);
        if let Some(end) = body.find("```") {
            let inner = body[..end].trim();
            if let Ok(v) = serde_json::from_str::<Value>(inner) {
                return Some(v);
            }
        }
    }
    // Fallback: slice from first '{' to last '}'
    let first = trimmed.find('{')?;
    let last = trimmed.rfind('}')?;
    if last > first {
        serde_json::from_str::<Value>(&trimmed[first..=last]).ok()
    } else {
        None
    }
}

fn build_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(90))
        .user_agent(format!("Vectorin/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

async fn call_provider(
    cfg: &AiConfig,
    system: &str,
    user: &str,
    image_b64: Option<&str>,
    image_mime: Option<&str>,
) -> Result<String, String> {
    let provider = cfg.provider.as_str();
    let api_key = cfg.api_key.trim();
    if api_key.is_empty() && provider != "custom" {
        return Err("API key is empty. Configure it in Settings first.".to_string());
    }
    let client = build_http_client()?;
    let base = cfg.effective_base_url();
    let model = cfg.effective_model();
    let temp = cfg.temperature.clamp(0.0, 1.5);

    match provider {
        "gemini" => {
            let url = format!("{base}/models/{model}:generateContent");
            let mut parts = vec![json!({ "text": user })];
            if let Some(b64) = image_b64 {
                parts.push(json!({
                    "inline_data": {
                        "mime_type": image_mime.unwrap_or("image/png"),
                        "data": b64
                    }
                }));
            }
            let body = json!({
                "system_instruction": { "parts": [{ "text": system }] },
                "contents": [{ "role": "user", "parts": parts }],
                "generationConfig": {
                    "temperature": temp,
                    "responseMimeType": "application/json"
                }
            });
            let resp = client
                .post(&url)
                .header("x-goog-api-key", api_key)
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("Gemini request failed: {e}"))?;
            let status = resp.status();
            let val: Value = resp
                .json()
                .await
                .map_err(|e| format!("Gemini response parse error: {e}"))?;
            if !status.is_success() {
                let msg = val
                    .pointer("/error/message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown Gemini error");
                return Err(format!("Gemini API ({status}): {msg}"));
            }
            val.pointer("/candidates/0/content/parts/0/text")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .ok_or_else(|| "Empty response from Gemini.".to_string())
        }
        "anthropic" => {
            let url = format!("{base}/v1/messages");
            let mut content = Vec::new();
            if let Some(b64) = image_b64 {
                content.push(json!({
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": image_mime.unwrap_or("image/png"),
                        "data": b64
                    }
                }));
            }
            content.push(json!({ "type": "text", "text": user }));
            let body = json!({
                "model": model,
                "max_tokens": 4096,
                "temperature": temp,
                "system": system,
                "messages": [{ "role": "user", "content": content }]
            });
            let resp = client
                .post(&url)
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01")
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("Anthropic request failed: {e}"))?;
            let status = resp.status();
            let val: Value = resp
                .json()
                .await
                .map_err(|e| format!("Anthropic response parse error: {e}"))?;
            if !status.is_success() {
                let msg = val
                    .pointer("/error/message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown Anthropic error");
                return Err(format!("Anthropic API ({status}): {msg}"));
            }
            val.pointer("/content/0/text")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .ok_or_else(|| "Empty response from Anthropic.".to_string())
        }
        _ => {
            // OpenAI, OpenRouter, and Custom OpenAI-compatible endpoints
            let url = format!("{base}/chat/completions");
            let user_content: Value = if let Some(b64) = image_b64 {
                let mime = image_mime.unwrap_or("image/png");
                json!([
                    { "type": "text", "text": user },
                    { "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{b64}") } }
                ])
            } else {
                json!(user)
            };
            let body = json!({
                "model": model,
                "temperature": temp,
                "messages": [
                    { "role": "system", "content": system },
                    { "role": "user", "content": user_content }
                ]
            });
            let mut req_builder = client.post(&url).json(&body);
            if !api_key.is_empty() {
                req_builder = req_builder.bearer_auth(api_key);
            }
            if provider == "openrouter" {
                req_builder = req_builder
                    .header("HTTP-Referer", "https://github.com/jaiz-lana/vectorin")
                    .header("X-Title", "Vectorin");
            }
            let resp = req_builder
                .send()
                .await
                .map_err(|e| format!("AI request failed: {e}"))?;
            let status = resp.status();
            let val: Value = resp
                .json()
                .await
                .map_err(|e| format!("AI response parse error: {e}"))?;
            if !status.is_success() {
                let msg = val
                    .pointer("/error/message")
                    .and_then(|v| v.as_str())
                    .or_else(|| val.get("message").and_then(|v| v.as_str()))
                    .unwrap_or("Unknown provider error");
                return Err(format!("AI API ({status}): {msg}"));
            }
            val.pointer("/choices/0/message/content")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .ok_or_else(|| "Empty response from AI provider.".to_string())
        }
    }
}

pub async fn test_connection(cfg: &AiConfig) -> AiTestResult {
    let started = Instant::now();
    match call_provider(
        cfg,
        "Reply ONLY with valid JSON: {\"ok\": true, \"message\": \"connected\"}",
        "ping",
        None,
        None,
    )
    .await
    {
        Ok(reply) => AiTestResult {
            ok: true,
            message: format!("OK — {}", reply.chars().take(120).collect::<String>()),
            latency_ms: started.elapsed().as_millis() as u64,
        },
        Err(err) => AiTestResult {
            ok: false,
            message: err,
            latency_ms: started.elapsed().as_millis() as u64,
        },
    }
}

pub async fn run_vector_skill(
    cfg: &AiConfig,
    req: &VectorAiRequest,
) -> Result<VectorAiResponse, String> {
    if !cfg.enabled {
        return Err("AI Vector is disabled. Enable it in Settings.".to_string());
    }
    let system = system_prompt_for(&req.skill, &req.lang);
    let user = user_prompt_for(req);
    let raw = call_provider(
        cfg,
        &system,
        &user,
        req.image_base64.as_deref(),
        req.image_mime.as_deref(),
    )
    .await?;

    let parsed = extract_json_object(&raw).unwrap_or_else(|| {
        // If provider returned raw SVG directly, wrap it cleanly
        if raw.contains("<svg") {
            let start = raw.find("<svg").unwrap_or(0);
            let end = raw.rfind("</svg>").map(|i| i + 6).unwrap_or(raw.len());
            json!({
                "summary": "SVG generated",
                "svg": &raw[start..end]
            })
        } else {
            json!({ "summary": raw.trim() })
        }
    });

    let summary = parsed
        .get("summary")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let svg = parsed
        .get("svg")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let width = parsed.get("width").and_then(|v| v.as_f64());
    let height = parsed.get("height").and_then(|v| v.as_f64());
    let palette = parsed.get("palette").and_then(|v| {
        v.as_array().map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
    });
    let mapping = parsed.get("mapping").cloned();
    let options = parsed.get("options").cloned();

    Ok(VectorAiResponse {
        skill: req.skill.clone(),
        summary,
        svg,
        width,
        height,
        palette,
        mapping,
        options,
        raw: Some(raw),
    })
}
