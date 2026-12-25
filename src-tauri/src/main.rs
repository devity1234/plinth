//! The window around the engine: Plinth itself, a browser for model sites, the tray and notifications.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod update;
mod web;

use plinth_engine::{events::RecvError, model::JobState, notify, store::Shared};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    webview::{DownloadEvent, NewWindowResponse},
    AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

/// How the computer starts Plinth by itself: working, but without a window in the way.
const HIDDEN: &str = "--hidden";

fn main() {
    #[cfg(target_os = "linux")]
    linux::before_window();
    let run = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_deep_link::init())
        // Its page script would swallow every link that opens a new tab, also on model sites.
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::Builder::new().arg(HIDDEN).build())
        .setup(setup)
        .on_window_event(|w, e| {
            if let WindowEvent::CloseRequested { api, .. } = e {
                // Without the icon in the tray there would be no way to quit it any more.
                if w.label() == "main" && w.app_handle().tray_by_id("plinth").is_some() && w.try_state::<Shared>().is_some_and(|s| needed(&s)) {
                    api.prevent_close();
                    let _ = w.hide();
                    // Some desktops hide such icons, so say where it went. Once is enough.
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| {
                        let _ = w.app_handle().notification().builder().title("Plinth is still working").body("Your queue and your phone need it. Open Plinth again to get the window back.").show();
                    });
                }
            }
        })
        .build(tauri::generate_context!());
    match run {
        Ok(app) => app.run(|app, e| {
            if let (tauri::RunEvent::Exit, Some(s)) = (e, app.try_state::<Shared>()) {
                tauri::async_runtime::block_on(plinth_engine::stop(&s));
            }
        }),
        Err(e) => fail(&e.to_string()),
    }
}

/// NVIDIA's own driver and the page engine on Linux can disagree about how to hand over pictures, which closes the
/// window at once. Everyone else keeps the fast path untouched. See https://v2.tauri.app/develop/debug/linux-graphics/
#[cfg(target_os = "linux")]
mod linux {
    use std::{env, path::Path, time::Duration};

    fn set(key: &str) {
        // What someone chose for themselves wins.
        if env::var_os(key).is_none() {
            // SAFETY: called while starting, before anything else reads the environment.
            unsafe { env::set_var(key, "1") }
        }
    }

    pub fn before_window() {
        if Path::new("/proc/driver/nvidia/version").exists() {
            set(if env::var_os("WAYLAND_DISPLAY").is_some() { "__NV_DISABLE_EXPLICIT_SYNC" } else { "WEBKIT_DISABLE_DMABUF_RENDERER" });
        }
    }

    /// If the window did not survive its first seconds last time, this start uses the slower but safe way to draw.
    pub fn watch_first_picture(dir: &Path) -> impl Fn() + Send + Sync + 'static {
        let mark = dir.join("starting");
        if mark.exists() {
            set("WEBKIT_DISABLE_DMABUF_RENDERER");
        }
        let _ = std::fs::write(&mark, "");
        move || {
            let mark = mark.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(4));
                let _ = std::fs::remove_file(mark);
            });
        }
    }
}

/// There may be no window yet to say it in.
fn fail(why: &str) -> ! {
    rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("Plinth can't start").set_description(why).show();
    std::process::exit(1)
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    let running = match tauri::async_runtime::block_on(plinth_engine::start(plinth_engine::data_dir(), plinth_engine::port())) {
        Ok(r) => r,
        Err(e) => fail(&format!("{e:#}")),
    };
    app.manage(running.app.clone());
    running.app.shell.store(true, std::sync::atomic::Ordering::Relaxed);
    let tray = tray(app).map_err(|e| eprintln!("no icon in the tray: {e}")).is_ok();
    // Without that icon a hidden window could not be found again.
    let hidden = tray && std::env::args().any(|a| a == HIDDEN);
    #[cfg(target_os = "linux")]
    let drawn = linux::watch_first_picture(&running.app.dir);

    // The page comes from the engine itself, so every system treats both as the same place.
    let home = json!({ "base": running.url, "token": running.token, "shell": "desktop" });
    let opener = handle.clone();
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(running.url.parse()?))
        .title("Plinth")
        .inner_size(1360.0, 860.0)
        .min_inner_size(380.0, 560.0)
        .visible(!hidden)
        .initialization_script(format!("if (location.origin === {}) window.__PLINTH__ = {home};", json!(running.url)))
        // Tauri would swallow dropped files; the page handles them itself.
        .disable_drag_drop_handler()
        .on_page_load(move |_, _p| {
            #[cfg(target_os = "linux")]
            if _p.event() == tauri::webview::PageLoadEvent::Finished {
                drawn();
            }
        })
        .on_new_window(move |url, _| {
            // Links to websites belong in the browser.
            if matches!(url.scheme(), "http" | "https") {
                let _ = opener.opener().open_url(url.as_str(), None::<&str>);
            }
            NewWindowResponse::Deny
        })
        .on_download(|w, e| {
            if let DownloadEvent::Requested { destination, .. } = e {
                if let (Ok(dir), Some(name)) = (w.path().download_dir(), destination.file_name().map(|n| n.to_owned())) {
                    *destination = free_name(dir.join(name));
                }
            }
            true
        })
        .build()?;
    // On a small screen the bottom of the window would be under the taskbar.
    if !hidden && window.current_monitor().ok().flatten().is_some_and(|m| { let s = m.size().to_logical::<f64>(m.scale_factor()); s.width < 1400.0 || s.height < 940.0 }) {
        let _ = window.maximize();
    }

    // Links from the browser extension, also the one that started Plinth.
    for url in app.deep_link().get_current().ok().flatten().unwrap_or_default() {
        web::take(&handle, &url);
    }
    let h = handle.clone();
    app.deep_link().on_open_url(move |e| e.urls().iter().for_each(|u| { web::take(&h, u); }));

    autostart(&handle, running.app.settings().autostart);
    tauri::async_runtime::spawn(listen(handle, running.app));
    Ok(())
}

fn tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let menu = Menu::with_items(app, &[&MenuItem::with_id(app, "open", "Open Plinth", true, None::<&str>)?, &MenuItem::with_id(app, "quit", "Quit Plinth", true, None::<&str>)?])?;
    TrayIconBuilder::with_id("plinth")
        .icon(app.default_window_icon().cloned().ok_or("no icon")?)
        .tooltip("Plinth")
        .menu(&menu)
        .on_menu_event(|app, e| match e.id().as_ref() {
            "open" => show(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

/// Keeps the computer's list of programs to start in step with the setting.
fn autostart(app: &AppHandle, on: bool) {
    let list = app.autolaunch();
    // Written again even if it is there already: an update may have moved the program.
    let r = if on { list.enable() } else if list.is_enabled().unwrap_or(false) { list.disable() } else { Ok(()) };
    if let Err(e) = r {
        eprintln!("starting with the computer: {e}");
    }
}

pub fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Closing the window must not stop a queue that still has work, or lock out a paired phone.
fn needed(engine: &Shared) -> bool {
    let a = engine.saved.lock();
    a.settings.remote || a.settings.autostart || a.queue.iter().any(|j| matches!(j.state, JobState::Waiting | JobState::Sending | JobState::Printing)) || !engine.running.lock().is_empty()
        // An installation that is cut off leaves half a program behind.
        || !engine.connecting.lock().is_empty() || engine.installing.iter().any(|m| m.try_lock().is_err())
}

/// "part.stl", "part (2).stl", ... so a download never replaces a file.
fn free_name(p: PathBuf) -> PathBuf {
    let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    std::iter::once(p.clone()).chain((2..).map(|i| Path::new(&p).with_file_name(format!("{stem} ({i}){ext}")))).find(|p| !p.exists()).unwrap_or(p)
}

/// What the engine says that concerns the windows or someone who is not looking.
async fn listen(app: AppHandle, engine: Shared) {
    let mut rx = engine.events.subscribe();
    loop {
        let text = match rx.recv().await {
            Ok(t) => t,
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => return,
        };
        if let Some((head, body)) = notify::words(&text) {
            if !app.get_webview_window("main").is_some_and(|w| w.is_focused().unwrap_or(false)) {
                let _ = app.notification().builder().title(head).body(body).show();
            }
            continue;
        }
        // Most messages are printer updates; those are not worth reading here.
        if !["browse", "caught", "autostart", "install-update"].iter().any(|k| text.contains(&format!("\"type\":\"{k}\""))) {
            continue;
        }
        let Ok(m) = serde_json::from_str::<Value>(&text) else { continue };
        let d = &m["data"];
        match m["type"].as_str() {
            Some("browse") => {
                if let Some(Ok(url)) = d.as_str().map(|u| u.parse()) {
                    web::open(&app, url);
                }
            }
            Some("caught") => show(&app),
            Some("autostart") => autostart(&app, d == true),
            Some("install-update") => {
                tauri::async_runtime::spawn(update::install(app.clone(), engine.clone()));
            }
            _ => {}
        }
    }
}
