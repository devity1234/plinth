//! A browser window for model sites. The person uses the site as always and signs in themselves.
//! When they press its print or download button, the model goes to Plinth instead of a slicer.

use plinth_engine::{
    links::{self, Caught},
    store::Shared,
};
use std::{collections::HashMap, path::PathBuf, sync::Mutex};
use tauri::{
    webview::{DownloadEvent, NewWindowResponse},
    AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder,
};

const CATCH: &str = include_str!("../../extension/catch.js");

/// Sends a slicer link to the engine. False when the address is an ordinary one.
pub fn take(app: &AppHandle, url: &Url) -> bool {
    if url.scheme() == "plinth" && url.host_str() == Some("make") {
        // From the gallery. It only fills in the prompt; the person still presses the button.
        if let Some(p) = url.query_pairs().find(|(k, _)| k == "prompt").map(|(_, v)| v.chars().take(4000).collect::<String>()) {
            let engine = app.state::<Shared>();
            *engine.asked.lock() = Some(p);
            engine.emit("asked", ());
            crate::show(app);
        }
        return true;
    }
    let Some(file) = links::slicer_link(url.as_str()) else { return false };
    let page = url.query_pairs().find(|(k, _)| k == "page").map(|(_, v)| v.into_owned());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let page = page.unwrap_or_else(|| here(&app));
        links::caught(app.state::<Shared>().inner().clone(), Caught::Link(file), page).await;
    });
    true
}

fn here(app: &AppHandle) -> String {
    app.get_webview_window("web").and_then(|w| w.url().ok()).map(String::from).unwrap_or_default()
}

pub fn open(app: &AppHandle, url: Url) {
    if let Some(w) = app.get_webview_window("web") {
        let _ = w.navigate(url);
        let _ = w.unminimize();
        let _ = w.set_focus();
        return;
    }
    let (nav, new) = (app.clone(), app.clone());
    // Where each running download is being written. Some systems don't say it again at the end.
    let downloads: Mutex<HashMap<String, PathBuf>> = Default::default();
    let made = WebviewWindowBuilder::new(app, "web", WebviewUrl::External(url))
        .title("Find a model, then press its print or download button")
        .inner_size(1280.0, 860.0)
        .initialization_script_for_all_frames(CATCH)
        .on_navigation(move |u| !take(&nav, u))
        .on_new_window(move |u, how| {
            if take(&new, &u) {
                return NewWindowResponse::Deny;
            }
            // Sign-in windows ask for a size and must be able to talk back. Everything else stays in this window.
            if how.size().is_some() {
                return NewWindowResponse::Allow;
            }
            let app = new.clone();
            tauri::async_runtime::spawn(async move {
                if let Some(w) = app.get_webview_window("web") {
                    let _ = w.navigate(u);
                }
            });
            NewWindowResponse::Deny
        })
        .on_download(move |w, e| {
            match e {
                DownloadEvent::Requested { url, destination } => {
                    let name = destination.file_name().map(|n| n.to_owned()).unwrap_or_else(|| "model".into());
                    let id = format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
                    let dir = w.state::<Shared>().dir.join("caught").join(id);
                    if std::fs::create_dir_all(&dir).is_err() {
                        return false;
                    }
                    *destination = dir.join(name);
                    downloads.lock().unwrap().insert(url.to_string(), destination.clone());
                }
                DownloadEvent::Finished { url, path, success } => {
                    let mut all = downloads.lock().unwrap();
                    // A site may send the file from another address than the one that was asked for.
                    let known = all.iter().find(|(u, f)| *u == url.as_str() || path.as_ref() == Some(*f)).map(|(u, _)| u.clone()).or_else(|| all.keys().next().filter(|_| all.len() == 1).cloned());
                    let Some(file) = known.and_then(|u| all.remove(&u)) else { return true };
                    let app = w.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        if success {
                            links::caught(app.state::<Shared>().inner().clone(), Caught::File(file.clone()), here(&app)).await;
                        }
                        if let Some(dir) = file.parent() {
                            let _ = std::fs::remove_dir_all(dir);
                        }
                    });
                }
                _ => {}
            }
            true
        })
        .build();
    if let Err(e) = made {
        eprintln!("the browser window did not open: {e}");
    }
}
