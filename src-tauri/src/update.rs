//! Installs a newer Plinth over this one. Only takes files signed with Plinth's own key.

use plinth_engine::{store::Shared, updates};
use serde_json::json;
use std::time::Duration;
use tauri::AppHandle;
use tauri_plugin_updater::UpdaterExt;

pub async fn install(app: AppHandle, engine: Shared) {
    static ONCE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    // Pressed twice: the first press is still at it.
    let Ok(_turn) = ONCE.try_lock() else { return };
    if let Err(e) = run(&app, &engine).await {
        engine.emit("updating", json!({ "error": format!("The update did not work: {e}. You can also get it from {}", updates::SITE) }));
    }
}

async fn run(app: &AppHandle, engine: &Shared) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let say = |text: String| engine.emit("updating", json!({ "text": text }));
    say("Getting the new version".into());
    let about = engine.release.lock().clone().ok_or("there is no newer version")?;
    let mut b = app.updater_builder();
    if updates::trial().is_some() {
        b = b.version_comparator(|_, _| true);
    }
    let found = b.build()?.restore_update(about)?.ok_or("there is no newer version")?;
    // With Plinth's own way to the internet: the updater's has no encryption unless the program sets one up for it.
    // Nothing is trusted because of where it came from. `install` checks the signature and the version.
    let mut answer = engine.http.get(found.download_url.clone()).timeout(Duration::from_secs(1800)).send().await?.error_for_status()?;
    let (all, mut file, mut said) = (answer.content_length().unwrap_or(u64::MAX).max(1), Vec::new(), 0);
    while let Some(part) = answer.chunk().await? {
        file.extend_from_slice(&part);
        let done = file.len() as u64 * 100 / all;
        if done >= said + 2 {
            said = done;
            say(format!("Getting the new version, {done}%"));
        }
    }
    // Something may have started while it was downloading.
    updates::free(engine).map_err(|e| e.to_string())?;
    say("Installing. Plinth opens again by itself.".into());
    plinth_engine::stop(engine).await;
    // On Windows this ends Plinth and the installer opens it again. Linux may ask for the password first.
    tauri::async_runtime::spawn_blocking(move || found.install(file)).await??;
    // The new one asks for the same port while this one is still closing.
    plinth_engine::leave(engine).await;
    app.restart()
}
