//! Cross-platform browser launcher (Opsi B).
//!
//! - If the user explicitly passes `--browser <path>`, uses that executable.
//! - Otherwise detects the user's default browser:
//!   - If Chromium-based (Chrome, Chromium, Brave, Edge, Vivaldi, Opera) and `--no-app` is false:
//!     launches in clean standalone app window mode (`--app=<url>`).
//!   - Otherwise (Firefox, LibreWolf, Zen, Safari, etc.): opens in a normal tab via `open::that`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Cleans up stale isolated Chromium profile directories older than current session.
pub fn cleanup_old_profiles() {
    let tmp = std::env::temp_dir();
    let Ok(entries) = fs::read_dir(tmp) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let s = name.to_string_lossy();
        if s.starts_with("vectorin-profile-") {
            let path = entry.path();
            let lock = path.join("lockfile");
            let singleton = path.join("SingletonLock");
            if !lock.exists() && !singleton.exists() {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }
}

fn is_chromium_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    [
        "chrome",
        "chromium",
        "brave",
        "msedge",
        "microsoft-edge",
        "edge",
        "vivaldi",
        "opera",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

fn launch_chromium_app(exe: &Path, url: &str) -> std::io::Result<()> {
    let profile = std::env::temp_dir().join(format!("vectorin-profile-{}", uuid::Uuid::new_v4()));
    let _ = fs::create_dir_all(&profile);
    let mut cmd = Command::new(exe);
    cmd.arg(format!("--app={url}"))
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("--no-first-run")
        .arg("--disable-sync")
        .arg("--no-default-browser-check")
        .arg("--disable-background-mode")
        .arg("--disable-extensions")
        .arg("--autoplay-policy=no-user-gesture-required")
        .arg("--window-size=1440,900");
    cmd.spawn()?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn detect_default_chromium() -> Option<PathBuf> {
    let out = Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\http\UserChoice",
            "/v",
            "ProgId",
        ])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let prog_id = text
        .lines()
        .find(|l| l.contains("ProgId"))?
        .split_whitespace()
        .last()?;
    if !is_chromium_name(prog_id) {
        return None;
    }

    // Look up command path from HKCR\<ProgId>\shell\open\command
    let key = format!(r"HKCR\{prog_id}\shell\open\command");
    let cmd_out = Command::new("reg")
        .args(["query", &key, "/ve"])
        .output()
        .ok()?;
    let cmd_text = String::from_utf8_lossy(&cmd_out.stdout);
    let line = cmd_text.lines().find(|l| l.contains("REG_SZ"))?;
    let value = line.split("REG_SZ").nth(1)?.trim();
    let exe = if let Some(rest) = value.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        value.split_whitespace().next()?
    };
    let path = PathBuf::from(exe);
    if path.exists() {
        Some(path)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn detect_default_chromium() -> Option<PathBuf> {
    let out = Command::new("xdg-settings")
        .args(["get", "default-web-browser"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let desktop = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !is_chromium_name(&desktop) {
        return None;
    }

    let candidates = [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "brave-browser",
        "microsoft-edge",
        "microsoft-edge-stable",
        "vivaldi-stable",
        "opera",
    ];
    let dl = desktop.to_lowercase();
    for bin in candidates {
        let key = bin.split('-').next().unwrap_or(bin);
        if dl.contains(key) {
            if let Ok(which) = Command::new("which").arg(bin).output() {
                if which.status.success() {
                    let p = PathBuf::from(String::from_utf8_lossy(&which.stdout).trim());
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn detect_default_chromium() -> Option<PathBuf> {
    None
}

/// Opens Vectorin UI using the user's browser preference (Opsi B).
pub fn launch(url: &str, browser_override: Option<&str>, no_app: bool) {
    if let Some(custom) = browser_override {
        let path = PathBuf::from(custom);
        if !no_app && is_chromium_name(custom) {
            if launch_chromium_app(&path, url).is_ok() {
                return;
            }
        }
        if Command::new(custom).arg(url).spawn().is_ok() {
            return;
        }
        tracing::warn!("Could not launch browser '{custom}', falling back to default browser.");
    } else if !no_app {
        if let Some(chromium_exe) = detect_default_chromium() {
            if launch_chromium_app(&chromium_exe, url).is_ok() {
                return;
            }
        }
    }

    if let Err(e) = open::that(url) {
        tracing::error!("Failed to open browser for {url}: {e}");
        eprintln!(
            "Vectorin is running at {url}\nCould not open a browser automatically. Open this URL manually or pass --browser <path> / --serve."
        );
    }
}
