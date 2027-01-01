//! Vectorin — Fast, private raster-to-vector converter & editor with optional Vector AI.

use clap::Parser;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tracing_subscriber::EnvFilter;
use vectorin::{browser, server};

#[derive(Parser, Debug)]
#[command(
    name = "vectorin",
    version,
    about = "Vectorin — Fast, private raster-to-vector converter & editor"
)]
struct Cli {
    /// Start the local server only without opening a browser window.
    #[arg(long)]
    serve: bool,

    /// Port for the local server (falls back to an ephemeral port if busy).
    #[arg(long, default_value_t = 47813)]
    port: u16,

    /// Explicit browser executable path or command name to launch.
    #[arg(long)]
    browser: Option<String>,

    /// Always open in a normal browser tab instead of Chromium --app mode.
    #[arg(long)]
    no_app: bool,

    /// Always start a separate Vectorin instance instead of reusing an existing one.
    #[arg(long)]
    new_instance: bool,

    /// Do not shut down automatically when all browser tabs disconnect.
    #[arg(long)]
    no_auto_exit: bool,

    /// Optional image or .vectorin project file to open immediately on launch.
    file: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstanceInfo {
    port: u16,
    token: String,
    pid: u32,
}

fn instance_file_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(xdg);
        if p.is_dir() {
            return p.join("vectorin-instance.json");
        }
    }
    std::env::temp_dir().join("vectorin-instance.json")
}

fn write_instance_file(info: &InstanceInfo) {
    let path = instance_file_path();
    let Ok(bytes) = serde_json::to_vec(info) else {
        return;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if let Ok(mut f) = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
        {
            let _ = f.write_all(&bytes);
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
    }
    #[cfg(not(unix))]
    {
        if let Ok(mut f) = fs::File::create(&path) {
            let _ = f.write_all(&bytes);
        }
    }
}

fn read_instance_file() -> Option<InstanceInfo> {
    let raw = fs::read_to_string(instance_file_path()).ok()?;
    serde_json::from_str(&raw).ok()
}

fn remove_instance_file() {
    let _ = fs::remove_file(instance_file_path());
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

async fn try_reuse_existing(
    initial_file: Option<&PathBuf>,
    browser_override: Option<&str>,
    no_app: bool,
) -> bool {
    let Some(info) = read_instance_file() else {
        return false;
    };
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_millis(300))
        .build()
    else {
        return false;
    };
    let ping_url = format!("http://127.0.0.1:{}/api/ping", info.port);
    let Ok(resp) = client
        .get(&ping_url)
        .header("X-Token", &info.token)
        .send()
        .await
    else {
        return false;
    };
    if !resp.status().is_success() {
        return false;
    }

    if let Some(f) = initial_file {
        let open_url = format!("http://127.0.0.1:{}/api/open-file", info.port);
        let delivered = client
            .post(&open_url)
            .header("X-Token", &info.token)
            .json(&serde_json::json!({ "path": f.to_string_lossy() }))
            .send()
            .await
            .ok()
            .and_then(|r| if r.status().is_success() { Some(r) } else { None });
        let was_delivered = if let Some(r) = delivered {
            r.json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|v| v.get("delivered").and_then(|b| b.as_bool()))
                .unwrap_or(false)
        } else {
            false
        };
        if !was_delivered {
            let url = format!(
                "http://127.0.0.1:{}/?f={}",
                info.port,
                percent_encode(&f.to_string_lossy())
            );
            browser::launch(&url, browser_override, no_app);
        }
    } else {
        let url = format!("http://127.0.0.1:{}/", info.port);
        browser::launch(&url, browser_override, no_app);
    }
    tracing::info!("Forwarded launch to existing Vectorin instance on port {}.", info.port);
    true
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("vectorin=info")),
        )
        .init();

    let cli = Cli::parse();
    browser::cleanup_old_profiles();
    server::cleanup_old_temp_exports();

    let initial_file = cli
        .file
        .as_ref()
        .and_then(|p| p.canonicalize().ok().or_else(|| Some(p.clone())));

    if !cli.serve && !cli.new_instance
        && try_reuse_existing(initial_file.as_ref(), cli.browser.as_deref(), cli.no_app).await
    {
        return;
    }

    let state = server::AppState::new(initial_file.clone());
    let app = server::build_router(state.clone());

    let preferred = SocketAddr::from(([127, 0, 0, 1], cli.port));
    let listener = match TcpListener::bind(preferred).await {
        Ok(l) => l,
        Err(_) => {
            tracing::info!("Port {} is busy, selecting an ephemeral localhost port.", cli.port);
            TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
                .await
                .expect("Vectorin could not bind to localhost.")
        }
    };

    let addr = listener.local_addr().expect("Failed to read bound address.");
    let url = if let Some(ref f) = initial_file {
        format!(
            "http://127.0.0.1:{}/?f={}",
            addr.port(),
            percent_encode(&f.to_string_lossy())
        )
    } else {
        format!("http://127.0.0.1:{}/", addr.port())
    };

    let wrote_instance = !cli.serve && !cli.new_instance;
    if wrote_instance {
        write_instance_file(&InstanceInfo {
            port: addr.port(),
            token: state.token.clone(),
            pid: std::process::id(),
        });
    }

    tracing::info!("Vectorin v{} running at {url}", env!("CARGO_PKG_VERSION"));

    if !cli.serve {
        let browser_override = cli.browser.clone();
        let no_app = cli.no_app;
        let launch_url = url.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            browser::launch(&launch_url, browser_override.as_deref(), no_app);
        });
    }

    let shutdown = Arc::new(Notify::new());
    if !cli.serve && !cli.no_auto_exit {
        let watch_state = state.clone();
        let watch_notify = shutdown.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(2));
            loop {
                ticker.tick().await;
                if watch_state.should_auto_exit() {
                    tracing::info!("All browser tabs closed; shutting down Vectorin...");
                    watch_notify.notify_one();
                    break;
                }
            }
        });
    }

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(shutdown))
        .await
        .expect("Vectorin server exited with an error.");

    if wrote_instance {
        remove_instance_file();
    }
}

async fn shutdown_signal(notify: Arc<Notify>) {
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("Shutting down Vectorin...");
        }
        _ = notify.notified() => {}
    }
}
