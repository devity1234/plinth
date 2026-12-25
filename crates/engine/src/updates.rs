//! Looks whether there is a newer Plinth. The desktop app installs it; everywhere else a link says where to get it.

use crate::{model::JobState, store::*};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub const REPO: &str = "https://github.com/devity1234/plinth";
/// The website, with the gallery below it.
pub const SITE: &str = "https://devity1234.github.io/plinth";

/// Another place to look, for trying out updates before there is one. Then every version counts as newer.
pub fn trial() -> Option<String> {
    std::env::var("PLINTH_UPDATES").ok().filter(|u| !u.is_empty())
}

fn newer(theirs: &str, ours: &str) -> bool {
    let n = |v: &str| v.trim_start_matches('v').split(['.', '-', '+']).take(3).map(|x| x.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    n(theirs) > n(ours)
}

/// Reads what the newest release says about itself. Some when it is newer than this one.
pub async fn look(app: &App) -> Result<Option<Value>> {
    let at = trial().unwrap_or(format!("{REPO}/releases/latest/download/latest.json"));
    let r = app.http.get(at).timeout(Duration::from_secs(20)).send().await.context("GitHub does not answer")?;
    if !r.status().is_success() {
        bail!("GitHub did not say what the newest version is ({})", r.status().as_u16());
    }
    let v: Value = r.json().await.context("The newest version could not be read")?;
    let is = v["version"].as_str().context("The newest version could not be read")?;
    let found = (trial().is_some() || newer(is, env!("CARGO_PKG_VERSION"))).then_some(v.clone());
    *app.release.lock() = found.clone();
    app.emit("release", public(app));
    Ok(found)
}

/// What the windows need to know about the newer version, or null.
pub fn public(app: &App) -> Value {
    app.release.lock().as_ref().map_or(Value::Null, |v| json!({ "version": v["version"], "notes": v["notes"] }))
}

pub async fn run(app: Shared) {
    // The start has more important things to load.
    tokio::time::sleep(Duration::from_secs(8)).await;
    loop {
        if app.settings().updates {
            if let Err(e) = look(&app).await {
                tracing::info!("looking for a newer version: {e:#}");
            }
        }
        tokio::time::sleep(Duration::from_secs(12 * 3600)).await;
    }
}

/// Asks the desktop app to install it. Never in the middle of something that a restart would break.
pub fn install(app: &App) -> Result<()> {
    if app.release.lock().is_none() {
        bail!("This is the newest version");
    }
    if !app.shell.load(std::sync::atomic::Ordering::Relaxed) {
        bail!("Get the new version from {SITE}");
    }
    free(app)?;
    app.emit("install-update", ());
    Ok(())
}

/// Whether nothing is going on that a restart would break. A running print goes on by itself.
pub fn free(app: &App) -> Result<()> {
    if !app.running.lock().is_empty() {
        bail!("Plinth is still making a model. Update when it is done.");
    }
    if app.saved.lock().queue.iter().any(|j| j.state == JobState::Sending) {
        bail!("Plinth is sending a print to the printer. Update when that is done.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_what_is_newer() {
        assert!(newer("0.5.0", "0.4.9") && newer("v1.0.0", "0.10.2") && newer("0.10.0", "0.9.0"));
        assert!(!newer("0.5.0", "0.5.0") && !newer("0.4.9", "0.5.0") && !newer("nonsense", "0.1.0"));
    }
}
