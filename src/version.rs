//! Version check against Vectorin's GitHub Releases API.

use serde::Serialize;

pub const DEFAULT_GITHUB_REPO: &str = "jaiz-lana/vectorin";

pub fn default_repo_string() -> String {
    DEFAULT_GITHUB_REPO.to_string()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionCheckResult {
    pub current: String,
    pub latest: Option<String>,
    pub update_available: bool,
    pub release_url: Option<String>,
    pub repo: String,
    pub unconfigured: bool,
}

fn parse_semver(s: &str) -> Option<(u64, u64, u64)> {
    let clean = s.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub async fn check_latest_version(current: &str, repo: &str) -> VersionCheckResult {
    let repo = repo.trim();
    if repo.is_empty() || repo.contains("YOUR_GITHUB_USERNAME") {
        return VersionCheckResult {
            current: current.to_string(),
            latest: None,
            update_available: false,
            release_url: None,
            repo: repo.to_string(),
            unconfigured: true,
        };
    }

    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent(format!("Vectorin/{current}"))
        .build()
    {
        Ok(c) => c,
        Err(_) => {
            return VersionCheckResult {
                current: current.to_string(),
                latest: None,
                update_available: false,
                release_url: None,
                repo: repo.to_string(),
                unconfigured: false,
            };
        }
    };

    let Ok(resp) = client.get(&url).send().await else {
        return VersionCheckResult {
            current: current.to_string(),
            latest: None,
            update_available: false,
            release_url: None,
            repo: repo.to_string(),
            unconfigured: false,
        };
    };

    if !resp.status().is_success() {
        return VersionCheckResult {
            current: current.to_string(),
            latest: None,
            update_available: false,
            release_url: None,
            repo: repo.to_string(),
            unconfigured: false,
        };
    }

    let Ok(json) = resp.json::<serde_json::Value>().await else {
        return VersionCheckResult {
            current: current.to_string(),
            latest: None,
            update_available: false,
            release_url: None,
            repo: repo.to_string(),
            unconfigured: false,
        };
    };

    let tag = json.get("tag_name").and_then(|v| v.as_str()).unwrap_or("");
    let html_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let latest_clean = tag.trim().trim_start_matches(['v', 'V']);

    let update_available = match (parse_semver(current), parse_semver(latest_clean)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    };

    VersionCheckResult {
        current: current.to_string(),
        latest: if latest_clean.is_empty() {
            None
        } else {
            Some(latest_clean.to_string())
        },
        update_available,
        release_url: html_url,
        repo: repo.to_string(),
        unconfigured: false,
    }
}
