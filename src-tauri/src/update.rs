//! Installs a newer Plinth over this one. Only takes files signed with Plinth's own key.

use plinth_engine::{store::Shared, updates};
use serde_json::json;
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
    let (mut got, mut said) = (0, 0);
    let file = found
        .download(
            |n, all| {
                got += n as u64;
                let part = got * 100 / all.unwrap_or(u64::MAX).max(1);
                if part >= said + 2 {
                    said = part;
                    say(format!("Getting the new version, {part}%"));
                }
            },
            || {},
        )
        .await?;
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
