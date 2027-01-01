//! Local persistent configuration storage for Vectorin.
//!
//! Stores optional AI provider credentials and update settings outside browser `localStorage`,
//! enforcing `0600` file permissions on Unix (Debian/Linux).

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub default_base_url: &'static str,
    pub default_model: &'static str,
    pub suggested_models: &'static [&'static str],
    pub supports_vision: bool,
}

pub fn provider_presets() -> Vec<ProviderPreset> {
    vec![
        ProviderPreset {
            id: "openai",
            label: "OpenAI",
            default_base_url: "https://api.openai.com/v1",
            default_model: "gpt-4o-mini",
            suggested_models: &["gpt-4o", "gpt-4o-mini", "gpt-4.1", "gpt-4.1-mini"],
            supports_vision: true,
        },
        ProviderPreset {
            id: "gemini",
            label: "Google Gemini",
            default_base_url: "https://generativelanguage.googleapis.com/v1beta",
            default_model: "gemini-2.5-flash",
            suggested_models: &["gemini-2.5-flash", "gemini-2.5-pro"],
            supports_vision: true,
        },
        ProviderPreset {
            id: "anthropic",
            label: "Anthropic Claude",
            default_base_url: "https://api.anthropic.com",
            default_model: "claude-sonnet-4-20250514",
            suggested_models: &["claude-sonnet-4-20250514", "claude-3-5-haiku-20241022"],
            supports_vision: true,
        },
        ProviderPreset {
            id: "openrouter",
            label: "OpenRouter",
            default_base_url: "https://openrouter.ai/api/v1",
            default_model: "google/gemini-2.5-flash",
            suggested_models: &[
                "google/gemini-2.5-flash",
                "anthropic/claude-sonnet-4",
                "openai/gpt-4o-mini",
                "deepseek/deepseek-chat",
            ],
            supports_vision: true,
        },
        ProviderPreset {
            id: "custom",
            label: "Custom (OpenAI-Compatible)",
            default_base_url: "http://localhost:11434/v1",
            default_model: "llama3.2",
            suggested_models: &["llama3.2", "qwen2.5-coder", "deepseek-chat"],
            supports_vision: true,
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub api_key_in_keyring: bool,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
}

fn default_provider() -> String {
    "openai".to_string()
}

fn default_model() -> String {
    "gpt-4o-mini".to_string()
}

fn default_temperature() -> f32 {
    0.4
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: default_provider(),
            base_url: "https://api.openai.com/v1".to_string(),
            model: default_model(),
            api_key: String::new(),
            api_key_in_keyring: false,
            temperature: default_temperature(),
        }
    }
}

impl AiConfig {
    pub fn effective_base_url(&self) -> String {
        let trimmed = self.base_url.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
        provider_presets()
            .into_iter()
            .find(|p| p.id == self.provider)
            .map(|p| p.default_base_url.to_string())
            .unwrap_or_else(|| "https://api.openai.com/v1".to_string())
    }

    pub fn effective_model(&self) -> String {
        let trimmed = self.model.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
        provider_presets()
            .into_iter()
            .find(|p| p.id == self.provider)
            .map(|p| p.default_model.to_string())
            .unwrap_or_else(|| "gpt-4o-mini".to_string())
    }

    pub fn masked_key(&self) -> String {
        let k = self.api_key.trim();
        if k.is_empty() {
            return String::new();
        }
        let chars: Vec<char> = k.chars().collect();
        if chars.len() <= 8 {
            return "•".repeat(chars.len());
        }
        let prefix: String = chars[..4].iter().collect();
        let suffix: String = chars[chars.len() - 4..].iter().collect();
        format!("{prefix}••••{suffix}")
    }

    pub fn to_public(&self) -> PublicAiConfig {
        let has_key = !self.api_key.trim().is_empty();
        let key_storage = if !has_key {
            "none"
        } else if self.api_key_in_keyring {
            "keyring"
        } else {
            "file"
        };
        PublicAiConfig {
            enabled: self.enabled,
            provider: self.provider.clone(),
            base_url: self.base_url.clone(),
            model: self.model.clone(),
            temperature: self.temperature,
            has_key,
            key_storage: key_storage.to_string(),
            masked_key: self.masked_key(),
            presets: provider_presets(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicAiConfig {
    pub enabled: bool,
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub temperature: f32,
    pub has_key: bool,
    pub key_storage: String,
    pub masked_key: String,
    pub presets: Vec<ProviderPreset>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConfigUpdate {
    pub enabled: Option<bool>,
    pub provider: Option<String>,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub api_key: Option<String>,
    pub clear_key: Option<bool>,
    pub temperature: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default)]
    pub ai: AiConfig,
    #[serde(default = "crate::version::default_repo_string")]
    pub github_repo: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            ai: AiConfig::default(),
            github_repo: crate::version::default_repo_string(),
        }
    }
}

pub fn config_path() -> PathBuf {
    if let Some(proj) = ProjectDirs::from("io", "vectorin", "vectorin") {
        return proj.config_dir().join("config.json");
    }
    PathBuf::from("vectorin-config.json")
}

const KEYRING_SERVICE: &str = "vectorin";
const KEYRING_ACCOUNT: &str = "ai-api-key";

fn keyring_get() -> Option<String> {
    std::thread::spawn(|| {
        let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT).ok()?;
        entry.get_password().ok().filter(|s| !s.trim().is_empty())
    })
    .join()
    .ok()
    .flatten()
}

fn keyring_set(secret: &str) -> Result<(), String> {
    let owned = secret.to_string();
    std::thread::spawn(move || -> Result<(), String> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
            .map_err(|e| e.to_string())?;
        entry.set_password(&owned).map_err(|e| e.to_string())
    })
    .join()
    .map_err(|_| "Keyring thread panicked".to_string())?
}

fn keyring_delete() {
    let _ = std::thread::spawn(|| {
        if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT) {
            let _ = entry.delete_credential();
        }
    })
    .join();
}

pub fn load_config() -> AppConfig {
    let path = config_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return AppConfig::default();
    };
    let mut cfg: AppConfig = serde_json::from_str(&raw).unwrap_or_default();
    if cfg.ai.api_key.trim().is_empty() && cfg.ai.api_key_in_keyring {
        if let Some(secret) = keyring_get() {
            cfg.ai.api_key = secret;
        }
    }
    cfg
}

/// Saves config to disk (`0600` on Unix). Stores non-empty API keys in the OS keyring when
/// available, falling back cleanly to the `0600` config file. Returns whether the key is stored
/// in the OS keyring.
pub fn save_config(cfg: &AppConfig) -> std::io::Result<bool> {
    let mut disk_cfg = cfg.clone();
    let key = cfg.ai.api_key.trim();
    let stored_in_keyring = if key.is_empty() {
        keyring_delete();
        disk_cfg.ai.api_key.clear();
        disk_cfg.ai.api_key_in_keyring = false;
        false
    } else if keyring_set(key).is_ok() {
        disk_cfg.ai.api_key.clear();
        disk_cfg.ai.api_key_in_keyring = true;
        true
    } else {
        disk_cfg.ai.api_key = key.to_string();
        disk_cfg.ai.api_key_in_keyring = false;
        false
    };

    let path = config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let data = serde_json::to_vec_pretty(&disk_cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        f.write_all(&data)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let mut f = fs::File::create(&path)?;
        f.write_all(&data)?;
    }
    Ok(stored_in_keyring)
}
