//! Plinth's engine: everything except the window.

pub mod agents;
pub mod checks;
pub mod cloud;
pub mod connect;
pub mod devices;
pub mod links;
pub mod mesh;
pub mod model;
pub mod paint;
pub mod path;
pub mod pipeline;
pub mod printers;
pub mod queue;
pub mod render;
pub mod server;
pub mod simulator;
pub mod slicer;
pub mod split;
pub mod store;
pub mod tools;

use anyhow::{Context, Result};
use std::path::PathBuf;

/// So the window can listen along without its own copy of tokio.
pub use tokio::sync::broadcast::error as events;

pub const PORT: u16 = 7337;

/// Where the engine listens. PLINTH_PORT lets a second copy run next to the first, for testing.
pub fn port() -> u16 {
    std::env::var("PLINTH_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT)
}

pub struct Running {
    pub url: String,
    pub token: String,
    pub app: store::Shared,
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("PLINTH_DATA").map(PathBuf::from).unwrap_or_else(|| dirs::data_local_dir().unwrap_or_default().join("Plinth"))
}

/// Opens the data folder, starts the queue and serves the interface. Keeps running in the background.
pub async fn start(dir: PathBuf, port: u16) -> Result<Running> {
    let app = store::App::open(dir)?;
    app.port.store(port, std::sync::atomic::Ordering::Relaxed);
    let router = server::router(app.clone());
    let local = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.with_context(|| format!("Port {port} is taken. Is Plinth already open?"))?;
    let url = format!("http://{}", local.local_addr()?);
    let token = app.saved.lock().token.clone();
    let r = router.clone();
    tokio::spawn(async move { axum::serve(local, r).await });
    tokio::spawn(remote(app.clone(), router, port));
    tokio::spawn(queue::run(app.clone()));
    Ok(Running { url, token, app })
}

/// This computer's own addresses at home and on a private network such as Tailscale. Never public ones.
pub fn addresses() -> Vec<String> {
    let mut all: Vec<std::net::Ipv4Addr> = local_ip_address::list_afinet_netifas()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, ip)| match ip {
            std::net::IpAddr::V4(a) if a.is_private() || (a.octets()[0] == 100 && (64..128).contains(&a.octets()[1])) => Some(a),
            _ => None,
        })
        .collect();
    all.sort();
    all.dedup();
    all.iter().map(|a| a.to_string()).collect()
}

/// Opens the door to other devices only while the user has it switched on.
async fn remote(app: store::Shared, router: axum::Router, port: u16) {
    let mut doors: std::collections::HashMap<String, tokio::task::JoinHandle<()>> = Default::default();
    loop {
        // Looked up again and again: a laptop changes networks.
        let want = if app.settings().remote { addresses() } else { vec![] };
        doors.retain(|ip, d| (want.contains(ip) && !d.is_finished()) || { d.abort(); false });
        for ip in want {
            if doors.contains_key(&ip) {
                continue;
            }
            match tokio::net::TcpListener::bind((ip.as_str(), port)).await {
                Ok(l) => {
                    let r = router.clone();
                    doors.insert(ip, tokio::spawn(async move {
                        let _ = axum::serve(l, r).await;
                    }));
                }
                Err(e) => tracing::warn!("could not open {ip}:{port}: {e}"),
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}
