//! Plinth's engine: everything except the window.

pub mod agents;
pub mod audit;
pub mod scan;
pub mod backup;
pub mod bvh;
pub mod checks;
pub mod cloud;
pub mod connect;
pub mod devices;
pub mod fit;
pub mod gallery;
pub mod journal;
pub mod links;
pub mod lookout;
pub mod mesh;
pub mod model;
pub mod notify;
pub mod paint;
pub mod path;
pub mod pipeline;
pub mod printers;
pub mod queue;
pub mod render;
pub mod server;
pub mod simulator;
pub mod slicer;
pub mod snug;
pub mod split;
pub mod store;
pub mod tools;
pub mod updates;

use anyhow::{Context, Result};
use std::{net::SocketAddr, path::PathBuf};

type Router = axum::extract::connect_info::IntoMakeServiceWithConnectInfo<axum::Router, SocketAddr>;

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
    journal::start(&dir);
    // First of all: two engines on one data folder would overwrite each other's queue.
    let door = tokio::net::TcpListener::bind(("127.0.0.1", port)).await;
    if door.is_err() && is_plinth(port).await {
        anyhow::bail!("Plinth is already running on this computer. Close the other one first.");
    }
    let app = store::App::open(dir)?;
    let local = match door {
        Ok(l) => l,
        // Paired phones know the usual port, so with them another one would only look like Plinth is off.
        Err(_) if app.settings().remote => anyhow::bail!("Another program uses port {port}, which your phone needs to reach Plinth. Close that program and open Plinth again."),
        Err(_) => tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.context("This computer did not give Plinth a port to work on")?,
    };
    let port = local.local_addr()?.port();
    app.port.store(port, std::sync::atomic::Ordering::Relaxed);
    let router = server::router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let url = format!("http://127.0.0.1:{port}");
    let token = app.saved.lock().token.clone();
    let r = router.clone();
    let leaving = app.leaving.clone();
    tokio::spawn(async move { leaving.run_until_cancelled(async { axum::serve(local, r).await }).await });
    let (leaving, doors) = (app.leaving.clone(), remote(app.clone(), router, port));
    tokio::spawn(async move { leaving.run_until_cancelled(doors).await });
    tokio::spawn(scan_listener(app.clone()));
    tokio::spawn(queue::run(app.clone()));
    tokio::spawn(updates::run(app.clone()));
    tokio::spawn(notify::run(app.clone()));
    tokio::spawn(lookout::run(app.clone()));
    tracing::info!("Plinth {} started", env!("CARGO_PKG_VERSION"));
    Ok(Running { url, token, app })
}

/// Whether the program behind a port is another Plinth.
async fn is_plinth(port: u16) -> bool {
    let ask = reqwest::Client::new().get(format!("http://127.0.0.1:{port}/api/state")).timeout(std::time::Duration::from_secs(3)).send();
    match ask.await {
        Ok(r) => r.text().await.is_ok_and(|t| t.contains("This device is not paired")),
        Err(_) => false,
    }
}

/// Ends what is running, so no AI or slicer keeps working after Plinth is gone.
pub async fn stop(app: &store::Shared) {
    let mut running: Vec<_> = app.running.lock().values().cloned().collect();
    running.extend(app.sending.lock().values().cloned());
    let connecting: Vec<String> = app.connecting.lock().keys().cloned().collect();
    connecting.iter().for_each(|id| connect::cancel(app, id));
    if running.is_empty() && connecting.is_empty() {
        return;
    }
    running.iter().for_each(|t| t.cancel());
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
}

/// Frees the port for the Plinth that opens next. This one answers nobody after that.
pub async fn leave(app: &store::Shared) {
    app.leaving.cancel();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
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
async fn remote(app: store::Shared, router: Router, port: u16) {
    let mut doors: std::collections::HashMap<String, tokio::task::JoinHandle<()>> = Default::default();
    // Addresses that did not work. Said once, because this looks again every second.
    let mut shut: std::collections::HashSet<String> = Default::default();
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
                    shut.remove(&ip);
                    let (r, leaving) = (router.clone(), app.leaving.clone());
                    doors.insert(ip, tokio::spawn(async move {
                        leaving.run_until_cancelled(async { axum::serve(l, r).await }).await;
                    }));
                }
                Err(e) => if shut.insert(ip) { tracing::warn!("could not open a door for phones on port {port}: {e}") },
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

/// Loopback upstream for a TLS terminator preserving the configured HTTPS Host.
/// Never forward the desktop listener or trust proxy-supplied identity headers.
pub async fn scan_listener(app: store::Shared) {
    let port = std::env::var("PLINTH_SCAN_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(7338);
    let mut task: Option<tokio::task::JoinHandle<()>> = None;
    let mut sweep = tokio::time::interval(std::time::Duration::from_secs(60));
    loop {
        let s = app.settings();
        if s.remote && s.web_scan_enabled && scan::http::origin(&s).is_some() {
            if task.as_ref().is_none_or(|t| t.is_finished()) {
                if let Ok(listener) = tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                    let router = scan::http::router(app.clone(), true).into_make_service_with_connect_info::<SocketAddr>();
                    task = Some(tokio::spawn(async move {
                        let _ = axum::serve(listener, router).await;
                    }));
                }
            }
        } else if let Some(t) = task.take() {
            t.abort();
        }
        tokio::select! {
            _=app.leaving.cancelled()=>{if let Some(t)=task{t.abort();}return}
            _=sweep.tick()=>app.scans.prune(&app),
            _=tokio::time::sleep(std::time::Duration::from_secs(1))=>{}
        }
    }
}
