//! The HTTP and WebSocket interface. The desktop window, the phone and a browser all use this.

use crate::{agents, backup, connect, gallery, journal, links, model::*, notify, path, pipeline, printers, queue, slicer, store::*, tools, updates};
use anyhow::{bail, Context, Result};
use axum::{
    body::Body,
    extract::{ws, ConnectInfo, DefaultBodyLimit, Multipart, Path, Query, Request, State, WebSocketUpgrade},
    http::{header, HeaderMap, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(rust_embed::RustEmbed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct Ui;

struct Fail(anyhow::Error);
impl<E: Into<anyhow::Error>> std::convert::From<E> for Fail {
    fn from(e: E) -> Self {
        Fail(e.into())
    }
}
impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("{:#}", self.0) }))).into_response()
    }
}
type Answer = std::result::Result<Json<Value>, Fail>;
type S = State<Shared>;
fn done() -> Answer {
    Ok(Json(json!({ "ok": true })))
}

pub fn router(app: Shared) -> Router {
    let api = Router::new()
        // With hundreds of designs this is megabytes of text, and phones load it over Wi-Fi.
        .route("/state", get(state).layer(tower_http::compression::CompressionLayer::new()))
        .route("/events", get(events))
        .route("/providers", get(providers))
        .route("/providers/{id}/connect", post(connect).delete(stop_connecting))
        .route("/providers/{id}/code", post(connect_code))
        .route("/settings", patch(settings))
        .route("/pairing", get(pairing).post(pair_anew))
        .route("/asked", post(asked))
        .route("/update", post(update))
        .route("/update/look", post(look_for_update))
        .route("/messages", post(messages))
        .route("/messages/test", post(message_test))
        .route("/report", get(report))
        .route("/backup", get(save_all).post(bring_back).layer(DefaultBodyLimit::disable()))
        .route("/tools/{id}/install", post(install))
        .route("/machines", get(machines))
        .route("/choices", get(choices))
        .route("/aim", post(aim))
        .route("/designs", post(create))
        .route("/import", post(import))
        .route("/designs/{id}", patch(rename).delete(remove))
        .route("/designs/{id}/{n}/resize", post(resize))
        .route("/designs/{id}/{n}/rim", post(rim))
        .route("/designs/{id}/{n}/slice", post(reslice))
        .route("/designs/{id}/{n}/colour", post(recolour))
        .route("/designs/{id}/{n}/paint", post(paint))
        .route("/designs/{id}/{n}/retry", post(retry))
        .route("/designs/{id}/{n}/card", get(card))
        .route("/designs/{id}/{n}/package", get(package))
        .route("/designs/{id}/{n}/cancel", post(cancel))
        .route("/files/{id}/{n}/{*name}", get(file))
        .route("/queue", post(enqueue))
        .route("/queue/{id}", patch(move_job).delete(drop_job))
        .route("/designs/{id}/{n}/approve", post(approve))
        .route("/link", post(follow))
        .route("/browse", post(browse))
        .route("/designs/{id}/{n}/path", get(design_path))
        .route("/printers/{id}/path", get(printer_path))
        .route("/queue/{id}/cancel", post(cancel_job))
        .route("/queue/{id}/again", post(again))
        .route("/printers", post(add_printer))
        .route("/printers/discover", get(discover))
        .route("/printers/{id}", patch(edit_printer).delete(drop_printer))
        .route("/printers/{id}/clear", post(plate_clear))
        .route("/printers/{id}/camera", get(camera))
        .route("/printers/{id}/{action}", post(printer_action))
        .route("/cloud", get(cloud))
        .route("/cloud/code", post(cloud_code))
        .route("/cloud/signin", post(cloud_signin))
        .route("/cloud/signout", post(cloud_signout))
        .layer(middleware::from_fn_with_state(app.clone(), guard));
    Router::new()
        .nest("/api", api)
        .fallback(ui)
        .layer(DefaultBodyLimit::max(512 << 20))
        .with_state(app.clone())
        .merge(crate::scan::http::router(app,false))
}

/// Every call needs the token. Pictures, downloads and the event stream cannot send headers, so they carry it in the
/// address. Addresses end up in places like the browser's history, so there it only opens what changes nothing.
async fn guard(State(app): S, ConnectInfo(from): ConnectInfo<std::net::SocketAddr>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>, req: Request, next: Next) -> Response {
    let text = |h: header::HeaderName| headers.get(h).and_then(|h| h.to_str().ok());
    let given = text(header::AUTHORIZATION).and_then(|h| h.strip_prefix("Bearer ")).map(String::from).or_else(|| q.get("token").filter(|_| req.method() == axum::http::Method::GET).cloned()).unwrap_or_default();
    // A browser says which page is asking. Another website has no business here, even with the key.
    let ours = match (text(header::ORIGIN), text(header::HOST)) {
        (Some(o), Some(h)) => o.split_once("://").is_some_and(|(_, o)| o == h),
        _ => true,
    };
    if ours && app.knows(&given) && welcome(&app, from) {
        next.run(req).await
    } else {
        (StatusCode::UNAUTHORIZED, Json(json!({ "error": "This device is not paired" }))).into_response()
    }
}

/// Other devices only while the person lets them. Lines that were open before the switch was turned off end too.
fn welcome(app: &App, from: std::net::SocketAddr) -> bool {
    from.ip().is_loopback() || app.settings().remote
}

pub(crate) async fn ui(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let (name, f) = match Ui::get(path) {
        Some(f) => (path, Some(f)),
        None => ("index.html", Ui::get("index.html")),
    };
    match f {
        Some(f) => ([(header::CONTENT_TYPE, mime_guess::from_path(name).first_or_octet_stream().to_string())], f.data).into_response(),
        None => (StatusCode::NOT_FOUND, "The interface was not built. Run: npm run build in web/").into_response(),
    }
}

async fn state(State(app): S) -> Json<Value> {
    let mut designs: Vec<Design> = app.designs.lock().values().cloned().collect();
    designs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let live = app.live.lock().clone();
    Json(json!({ "app": app.public(), "designs": designs, "live": live, "tools": tools::list(&app), "connecting": app.connecting.lock().values().map(|c| c.status.clone()).collect::<Vec<_>>(), "views": crate::render::VIEWS.iter().map(|v| v.name).collect::<Vec<_>>(), "computer": computer(), "platform": std::env::consts::OS, "version": env!("CARGO_PKG_VERSION"), "release": updates::public(&app), "installs": app.shell.load(std::sync::atomic::Ordering::Relaxed) }))
}

/// What this computer calls itself, so a phone paired with several can say which one it is using.
fn computer() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(ask_name)
}
fn ask_name() -> String {
    let file = || std::fs::read_to_string("/etc/hostname").ok();
    let ask = || String::from_utf8(std::process::Command::new("hostname").output().ok()?.stdout).ok();
    let name = std::env::var("COMPUTERNAME").ok().or_else(file).or_else(ask).unwrap_or_default();
    name.trim().trim_end_matches(".local").to_string()
}

async fn events(State(app): S, ConnectInfo(from): ConnectInfo<std::net::SocketAddr>, Query(q): Query<HashMap<String, String>>, up: WebSocketUpgrade) -> Response {
    up.on_upgrade(move |mut s: ws::WebSocket| async move {
        let mut rx = app.events.subscribe();
        let key = q.get("token").cloned().unwrap_or_default();
        loop {
            // A new pairing code also ends the connections that were made with the old one.
            if !app.knows(&key) || !welcome(&app, from) {
                return;
            }
            tokio::select! {
                m = rx.recv() => match m {
                    Ok(t) => if s.send(ws::Message::Text(t.into())).await.is_err() { return },
                    // Fell behind: tell the window to load everything again.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => if s.send(ws::Message::Text(event("reload", ()).into())).await.is_err() { return },
                    Err(_) => return,
                },
                m = s.recv() => if !matches!(m, Some(Ok(_))) { return },
                _ = tokio::time::sleep(std::time::Duration::from_secs(20)) => if s.send(ws::Message::Ping(Default::default())).await.is_err() { return },
            }
        }
    })
}

async fn providers(State(app): S, Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    Json(agents::providers(&app, q.contains_key("refresh")).await)
}

async fn connect(State(app): S, Path(id): Path<String>) -> Answer {
    connect::start(&app, &id)?;
    done()
}
async fn stop_connecting(State(app): S, Path(id): Path<String>) -> Answer {
    connect::cancel(&app, &id);
    done()
}
async fn connect_code(State(app): S, Path(id): Path<String>, Json(b): Json<Value>) -> Answer {
    connect::code(&app, &id, b["code"].as_str().unwrap_or(""))?;
    done()
}

async fn settings(State(app): S, ConnectInfo(from): ConnectInfo<std::net::SocketAddr>, Json(change): Json<Value>) -> Answer {
    let mut now = serde_json::to_value(app.settings())?;
    for (k, v) in change.as_object().context("expected settings")? {
        // These name programs that Plinth will run here, so only someone sitting here gets to say which.
        if (k.ends_with("Path") || k.starts_with("webScan")) && now[k] != *v && !from.ip().is_loopback() {
            bail_with("Change this on the computer itself")?;
        }
        now[k] = v.clone();
    }
    let new: Settings = serde_json::from_value(now).context("That setting is not valid")?;
    if new.web_scan_enabled && crate::scan::http::origin(&new).is_none() { bail_with("Set a valid HTTPS scan origin first")?; }
    if !new.remote || !new.web_scan_enabled || new.web_scan_origin != app.settings().web_scan_origin { app.scans.revoke(); }
    let started = new.autostart;
    if app.change(|a| std::mem::replace(&mut a.settings, new)).autostart != started {
        app.emit("autostart", started);
    }
    done()
}

/// The address another device opens to connect. Only useful once "remote" is on.
/// "also" lists this computer's other addresses (a Tailscale one works from anywhere), for the iPhone app to try.
async fn pairing(State(app): S) -> Answer {
    let all = crate::addresses();
    let first = local_ip_address::local_ip().map(|i| i.to_string()).ok().filter(|i| all.contains(i)).or(all.first().cloned()).context("This computer is not on a network")?;
    let also: Vec<_> = all.into_iter().filter(|i| *i != first).collect();
    let token = app.saved.lock().phone_token.clone();
    let tail = if also.is_empty() { String::new() } else { format!("&also={}", also.join(",")) };
    Ok(Json(json!({ "url": format!("http://{first}:{}/#pair={token}{tail}", app.port()), "on": app.settings().remote, "away": also.iter().any(|a| a.starts_with("100.")) || first.starts_with("100.") })))
}

/// A new pairing code. Every phone and browser that was paired before has to pair again.
async fn pair_anew(State(app): S, ConnectInfo(from): ConnectInfo<std::net::SocketAddr>) -> Answer {
    if !from.ip().is_loopback() {
        bail_with("Do this on the computer itself. The new code is shown there.")?;
    }
    app.change(|a| a.phone_token = uuid::Uuid::new_v4().simple().to_string());
    // Wakes up every connection, so the old ones notice.
    app.scans.revoke();
    app.emit("paired-anew", ());
    done()
}

/// A prompt that came with a link, once.
async fn asked(State(app): S) -> Json<Value> {
    Json(json!({ "prompt": app.asked.lock().take() }))
}

async fn update(State(app): S) -> Answer {
    updates::install(&app)?;
    done()
}
async fn look_for_update(State(app): S) -> Answer {
    updates::look(&app).await?;
    Ok(Json(updates::public(&app)))
}

/// Messages to the phone on or off. Turning them on makes a new channel.
async fn messages(State(app): S, Json(b): Json<Value>) -> Answer {
    let on = b["on"] == true;
    app.change(|a| a.settings.phone_messages = on.then(notify::channel));
    done()
}
async fn message_test(State(app): S) -> Answer {
    notify::send(&app, "Plinth can reach you", "You get a message like this when a print is done or needs you.").await?;
    done()
}

async fn report(State(app): S) -> Answer {
    let text = tokio::task::spawn_blocking(move || journal::report(&app)).await?;
    Ok(Json(json!({ "text": text })))
}

/// All designs in one file.
async fn save_all(State(app): S) -> std::result::Result<Response, Fail> {
    let file = app.dir.join(format!("copy-{}.zip", uuid::Uuid::new_v4().simple()));
    let to = file.clone();
    let made = tokio::task::spawn_blocking(move || backup::save(&app, &to)).await?;
    let opened = match made {
        Ok(()) => tokio::fs::File::open(&file).await.map_err(Into::into),
        Err(e) => Err(e),
    };
    // It stays readable until it is sent, and is gone afterwards even if the download breaks off.
    let _ = std::fs::remove_file(&file);
    let f = opened?;
    let name = format!("Plinth-designs-{}.zip", chrono::Local::now().format("%Y-%m-%d"));
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_LENGTH, f.metadata().await?.len())
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(f)))?)
}

async fn bring_back(State(app): S, mut form: Multipart) -> Answer {
    let mut f = form.next_field().await?.context("No file arrived")?;
    let file = app.dir.join(format!("copy-{}.zip", uuid::Uuid::new_v4().simple()));
    let r = async {
        // Straight to the disk: a large library does not fit into memory.
        let mut out = tokio::fs::File::create(&file).await?;
        while let Some(part) = f.chunk().await? {
            tokio::io::AsyncWriteExt::write_all(&mut out, &part).await?;
        }
        tokio::io::AsyncWriteExt::flush(&mut out).await?;
        let (a, from) = (app.clone(), file.clone());
        tokio::task::spawn_blocking(move || backup::restore(&a, &from)).await?
    }
    .await;
    let _ = std::fs::remove_file(&file);
    let (came, here) = r?;
    Ok(Json(json!({ "came": came, "here": here })))
}

async fn install(State(app): S, Path(id): Path<String>) -> Answer {
    tools::install(&app, &id).await?;
    app.emit("tools", tools::list(&app));
    done()
}

async fn machines(State(app): S) -> Answer {
    Ok(Json(json!(slicer::load(&app)?.machines())))
}
async fn choices(State(app): S, Query(q): Query<HashMap<String, String>>) -> Answer {
    let p = slicer::load(&app)?;
    Ok(Json(p.choices(q.get("machine").context("which machine?")?)))
}

/// The settings a goal stands for, so the person sees them before anything is made.
async fn aim(State(app): S, Json(mut o): Json<SliceOptions>) -> Answer {
    slicer::aim(&*slicer::load(&app)?, &mut o);
    Ok(Json(serde_json::to_value(o)?))
}

// ---------------------------------------------------------------- designs

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Create {
    prompt: String,
    pick: Pick,
    #[serde(default)]
    engine: Option<Engine>,
    /// data: addresses of reference pictures
    #[serde(default)]
    images: Vec<String>,
    #[serde(default)]
    print_on: Option<String>,
    #[serde(default)]
    from: Option<From>,
    #[serde(default)]
    options: Option<SliceOptions>,
}
#[derive(Deserialize)]
struct From {
    design: String,
    version: u32,
    /// A remix starts its own design; an edit adds a version.
    remix: bool,
}

fn save_images(app: &App, id: &str, n: u32, images: &[String]) -> Result<Vec<String>> {
    use base64::Engine as _;
    let dir = app.folder(id, n);
    std::fs::create_dir_all(&dir)?;
    images
        .iter()
        .take(8)
        .enumerate()
        .map(|(i, data)| {
            let b64 = data.split_once("base64,").context("That picture could not be read")?.1;
            let img = image::load_from_memory(&base64::engine::general_purpose::STANDARD.decode(b64)?).context("Use a PNG, JPEG or WebP picture")?;
            // Phone photos are far larger than any AI looks at.
            let img = if img.width().max(img.height()) > 1568 { img.resize(1568, 1568, image::imageops::FilterType::Triangle) } else { img };
            let name = format!("reference{}.png", i + 1);
            img.to_rgba8().save(dir.join(&name))?;
            Ok(name)
        })
        .collect()
}

/// The options a new design starts with: the defaults, matched to its goal and the printer it will go to.
/// `old` is what the version it builds on was made with.
pub fn starting_options(app: &App, printer: Option<&str>, given: Option<SliceOptions>, old: Option<&SliceOptions>) -> SliceOptions {
    let mut o = given.or(old.cloned()).unwrap_or(app.settings().defaults);
    let printer = printer.and_then(|id| app.printer(id));
    if let Some(p) = &printer {
        o.machine = p.machine.clone();
    }
    let Ok(profiles) = slicer::load(app) else { return o };
    slicer::fit_options(&profiles, &mut o);
    if !o.by_hand && old.is_none_or(|x| x.goal != o.goal) {
        slicer::aim(&profiles, &mut o);
    }
    let spools = printers::spools(app, printer.as_ref().map(|p| p.id.as_str()), &o.machine);
    // What is in the printer is the best guess until the AI has seen what it is for.
    if let Some(f) = printer.filter(|_| o.auto_material).and_then(|p| app.live.lock().get(&p.id)?.filaments.get(p.tool as usize).cloned()).filter(|f| f.loaded) {
        slicer::use_plastic(&profiles, &mut o, &f.material);
    }
    printers::use_loaded(&profiles, &mut o, &spools);
    o
}

async fn create(State(app): S, Json(c): Json<Create>) -> Answer {
    let prompt = c.prompt.trim().to_string();
    if prompt.is_empty() {
        bail_with("Say what to make first")?;
    }
    let engine = c.engine.unwrap_or(Engine::Auto);
    let now = chrono::Utc::now();
    let id;
    let n;
    match &c.from {
        Some(f) => {
            let src = app.design(&f.design).context("That design is gone")?;
            let old = src.versions.iter().find(|v| v.n == f.version).context("That version is gone")?.clone();
            if !app.folder(&src.id, old.n).join("model.stl").is_file() {
                bail_with("That version has no model to build on yet")?;
            }
            id = if f.remix { uuid::Uuid::new_v4().simple().to_string() } else { src.id.clone() };
            n = if f.remix { 1 } else { src.versions.iter().map(|v| v.n).max().unwrap_or(0) + 1 };
            // An edit keeps the engine: the script it changes is written for that one.
            let engine = if old.engine == Engine::Import { Engine::Blender } else { old.engine };
            let options = starting_options(&app, c.print_on.as_deref(), c.options, Some(&old.options));
            let mut v = pipeline::blank_version(n, prompt, if f.remix { Kind::Remix } else { Kind::Edit }, engine, Some(c.pick), options);
            v.images = save_images(&app, &id, n, &c.images)?;
            v.scan = old.scan.clone();
            if let Some(s) = &mut v.scan {
                if s.requires_owner_action {
                    bail_with("Approve this scan before editing")?;
                }
                s.audit_summary = None;
                if f.remix {
                    crate::scan::copy_reference(&app, &src.id, &id, s)?;
                    // An explicit paired remix has its own authorization and no private capture files.
                    s.session_id = uuid::Uuid::new_v4().simple().to_string();
                    s.shared = false;
                }
            } else {
                v.auto_print = c.print_on;
            }
            pipeline::inherit(&app, (&src.id, old.n), (&id, n))?;
            if f.remix {
                let origin = Origin { design: src.id.clone(), version: old.n, title: src.title.clone() };
                app.put_design(Design { id: id.clone(), title: format!("{} remix", src.title), created_at: now, updated_at: now, remixed_from: Some(origin), source: src.source.clone(), starred: false, versions: vec![v] })?;
            } else {
                v.parent = Some(old.n);
                app.edit_design(&id, |d| d.versions.push(v));
            }
        }
        None => {
            id = uuid::Uuid::new_v4().simple().to_string();
            n = 1;
            let options = starting_options(&app, c.print_on.as_deref(), c.options, None);
            let title: String = prompt.chars().take(48).collect();
            let mut v = pipeline::blank_version(1, prompt, Kind::Prompt, engine, Some(c.pick), options);
            v.images = save_images(&app, &id, 1, &c.images)?;
            v.auto_print = c.print_on;
            app.put_design(Design { id: id.clone(), title, created_at: now, updated_at: now, remixed_from: None, source: None, starred: false, versions: vec![v] })?;
        }
    }
    pipeline::spawn(&app, &id, n, pipeline::From::Start);
    Ok(Json(json!({ "id": id, "version": n })))
}

fn bail_with(m: &str) -> Result<()> {
    bail!("{m}")
}

/// A dropped file goes through the same checks as a generated model.
async fn import(State(app): S, mut form: Multipart) -> Answer {
    let (mut body, mut name, mut pick, mut print_on, mut page) = (None, String::new(), None, None, None);
    while let Some(f) = form.next_field().await? {
        match f.name().unwrap_or("") {
            "file" => {
                name = f.file_name().unwrap_or("model.stl").to_string();
                body = Some(f.bytes().await?.to_vec());
            }
            "pick" => pick = serde_json::from_str(&f.text().await?).ok(),
            "printOn" => print_on = Some(f.text().await?).filter(|s| !s.is_empty()),
            "page" => page = Some(f.text().await?).filter(|s| s.starts_with("http")),
            _ => {}
        }
    }
    let source = match page {
        Some(p) => Some(links::source(&app, &p).await),
        None => None,
    };
    let ids = links::import(&app, body.context("No file arrived")?, &name, source, pick.or(app.last_pick()), print_on).await?;
    Ok(Json(json!({ "ids": ids })))
}

#[derive(Deserialize)]
struct Follow {
    url: String,
    /// The page the person was on when they pressed the site's button.
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    pick: Option<Pick>,
}
async fn follow(State(app): S, Json(f): Json<Follow>) -> Answer {
    Ok(Json(match links::follow(&app, &f.url, f.page.as_deref(), f.pick.or(app.last_pick())).await? {
        links::Found::Page(p) => json!({ "page": p }),
        links::Found::Designs(ids) => json!({ "ids": ids }),
    }))
}

/// Asks the desktop app to open a model site in its own window, where it can catch the file.
async fn browse(State(app): S, Json(b): Json<Value>) -> Answer {
    let url = b["url"].as_str().filter(|u| u.starts_with("https://")).context("That is not a link to a website")?;
    app.emit("browse", url);
    done()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Approve {
    #[serde(default)]
    print_on: Option<String>,
    #[serde(default)]
    options: Option<SliceOptions>,
}
/// The user has seen the model and wants it. Nothing gets into a queue without passing here once.
async fn approve(State(app): S, Path((id, n)): Path<(String, u32)>, Json(a): Json<Approve>) -> Answer {
    let v = idle(&app, &id, n)?;
    crate::scan::ensure_printable(&app,&id,&v)?;
    if v.stats.is_none() || !app.folder(&id, n).join("model.stl").is_file() {
        bail_with("There is no finished model to approve")?;
    }
    let printer = match a.print_on.as_deref() {
        Some(p) => Some(app.printer(p).context("That printer is gone")?),
        None => None,
    };
    let mut options = a.options.unwrap_or(v.options.clone());
    if let Some(p) = &printer {
        options.machine = p.machine.clone();
    }
    let as_seen = v.status == Status::Approve && v.slice.as_ref().is_some_and(|s| s.options == options);
    // Another printer may need the model cut into other parts, and one that was never sliced has not shown its print.
    // Nobody has seen those yet, so it asks once more.
    let same = v.slice.is_some_and(|s| s.options.machine == options.machine);
    app.edit_version(&id, n, |v| {
        (v.options, v.approved) = (options, same);
        v.auto_print = printer.map(|p| p.id);
        if as_seen {
            v.status = Status::Ready;
        }
    });
    if as_seen {
        pipeline::to_printer(&app, &id, n)?;
    } else {
        pipeline::spawn(&app, &id, n, pipeline::From::Slice);
    }
    done()
}

#[derive(Deserialize)]
struct Rename {
    title: Option<String>,
    starred: Option<bool>,
}
async fn rename(State(app): S, Path(id): Path<String>, Json(r): Json<Rename>) -> Answer {
    app.edit_design(&id, |d| {
        if let Some(t) = r.title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
            d.title = t;
        }
        if let Some(s) = r.starred {
            d.starred = s;
        }
    })
    .context("That design is gone")?;
    done()
}

async fn remove(State(app): S, Path(id): Path<String>) -> Answer {
    // Looked up first: only an id that exists ever becomes a folder to delete.
    let d = app.design(&id).context("That design is gone")?;
    if app.saved.lock().queue.iter().any(|j| j.design == d.id && matches!(j.state, JobState::Waiting | JobState::Sending | JobState::Printing)) {
        bail_with("This design is in the print queue. Take it out of the queue first.")?;
    }
    for v in &d.versions {
        if let Some(t) = app.running.lock().get(&format!("{}/{}", d.id, v.n)) {
            t.cancel();
        }
    }
    app.remove_design(&d.id)?;
    done()
}

/// New sizes for a scripted model: rebuilt from its own script, without asking the AI to write anything.
async fn resize(State(app): S, Path((id, n)): Path<(String, u32)>, Json(values): Json<HashMap<String, f64>>) -> Answer {
    let d = app.design(&id).context("That design is gone")?;
    let old = d.versions.iter().find(|v| v.n == n).context("That version is gone")?.clone();
    if old.params.is_empty() {
        bail_with("This model has no sizes to change")?;
    }
    let changed: Vec<String> = old.params.iter().filter_map(|p| values.get(&p.key).filter(|x| **x != p.value).map(|x| format!("{} {}", p.label, (x * 100.0).round() / 100.0))).collect();
    if changed.is_empty() {
        bail_with("Move a slider first")?;
    }
    let mut v = rebuilt(&old, changed.join(", "));
    v.params = old.params.iter().cloned().map(|mut p| {
        p.value = values.get(&p.key).copied().unwrap_or(p.value).clamp(p.min, p.max);
        p
    }).collect();
    rebuild(&app, &id, v)
}
/// The same script once more, for something other than its words. The caller changes what is different.
fn rebuilt(old: &Version, why: String) -> Version {
    let mut v = pipeline::blank_version(0, why, Kind::Resize, old.engine, old.pick.clone(), old.options.clone());
    v.scan = old.scan.clone();
    if let Some(s) = &mut v.scan { s.audit_summary = None; }
    (v.parent, v.notes, v.params) = (Some(old.n), old.notes.clone(), old.params.clone());
    v
}
fn rebuild(app: &Shared, id: &str, mut v: Version) -> Answer {
    v.n = app.design(id).context("That design is gone")?.versions.iter().map(|v| v.n).max().unwrap_or(0) + 1;
    let (n, from) = (v.n, v.parent.context("It has nothing to build on")?);
    pipeline::inherit(app, (id, from), (id, n))?;
    app.edit_design(id, |d| d.versions.push(v));
    pipeline::spawn(app, id, n, pipeline::From::Start);
    Ok(Json(json!({ "id": id, "version": n })))
}

/// Only the rim of a case, as a version of its own: a few grams that show whether the phone fits before all of it is printed.
async fn rim(State(app): S, Path((id, n)): Path<(String, u32)>) -> Answer {
    let d = app.design(&id).context("That design is gone")?;
    let old = d.versions.iter().find(|v| v.n == n).context("That version is gone")?.clone();
    if old.rim || !old.fits.iter().any(|f| f.case) {
        bail_with("Only a phone case has a rim to try")?;
    }
    let mut v = rebuilt(&old, "Fit test, only the rim".into());
    v.rim = true;
    v.notes = "Print this first. If the phone sits tight without force, print the whole case. If not, change how tight it is on the whole case and try again.".into();
    rebuild(&app, &id, v)
}

fn idle(app: &App, id: &str, n: u32) -> Result<Version> {
    let v = app.version(id, n).context("That version is gone")?;
    if v.status == Status::Working {
        bail!("This version is still being worked on");
    }
    // Slicing again replaces the printer file a queued job is about to send.
    if app.saved.lock().queue.iter().any(|j| j.design == id && j.version == n && matches!(j.state, JobState::Waiting | JobState::Sending | JobState::Printing)) {
        bail!("This version is printing or waiting in the queue. Remix it, or wait until it is done.");
    }
    Ok(v)
}

/// Slices again with other settings. An unapproved model stays unapproved.
async fn reslice(State(app): S, Path((id, n)): Path<(String, u32)>, Json(o): Json<Option<SliceOptions>>) -> Answer {
    crate::scan::ensure_printable(&app,&id,&idle(&app,&id,n)?)?;
    if !app.folder(&id, n).join("model.stl").is_file() || idle(&app, &id, n)?.stats.is_none() {
        bail_with("There is no finished model to slice")?;
    }
    if let Some(o) = o {
        // Rubber sits tight, hard plastic needs room to go over the phone. So another plastic needs another case.
        let old = app.version(&id, n).context("That version is gone")?;
        let (was, now) = (slicer::plastic(&old.options.material), slicer::plastic(&o.material));
        if was != now && old.kind != Kind::Import && old.fits.iter().any(|f| f.case) {
            let mut v = rebuilt(&old, format!("Made for {now} instead of {was}"));
            (v.options, v.rim) = (o, old.rim);
            return rebuild(&app, &id, v);
        }
        app.edit_version(&id, n, |v| {
            v.approved &= v.options.machine == o.machine;
            v.options = o;
        });
    }
    pipeline::spawn(&app, &id, n, pipeline::From::Slice);
    done()
}

#[derive(Deserialize)]
struct Recolour {
    colour: String,
    /// Which painted colour to change. None is the model's own.
    #[serde(default)]
    spot: Option<usize>,
}
/// Refuses colours that are not in the printer. Where nobody knows what is in it, every colour is fine.
fn only_loaded(app: &App, v: &Version, want: &[&String]) -> Result<()> {
    let have = printers::colours(&printers::spools(app, v.auto_print.as_deref(), &v.options.machine), &v.options.material);
    if !have.is_empty() && want.iter().any(|c| !have.contains(&c.to_uppercase())) {
        bail!("That colour is not in your printer. Load it first, or pick one that is.");
    }
    Ok(())
}

/// Another colour of the same plastic changes nothing about the lines, so nothing is sliced again.
async fn recolour(State(app): S, Path((id, n)): Path<(String, u32)>, Json(c): Json<Recolour>) -> Answer {
    if !crate::paint::is_colour(&c.colour) {
        bail_with("That is not a colour")?;
    }
    let v = app.version(&id, n).context("That version is gone")?;
    if v.status == Status::Working {
        bail_with("This version is still being worked on")?;
    }
    only_loaded(&app, &v, &[&c.colour])?;
    let (dir, mut own) = (app.folder(&id, n), v.options.colour);
    match c.spot {
        None => own = c.colour.clone(),
        Some(i) => {
            let mut p = crate::paint::load(&dir).context("This version has no paint on it")?;
            *p.colours.get_mut(i).context("There is no such paint")? = c.colour.clone();
            crate::store::write_atomic(&dir.join("paint.json"), &serde_json::to_vec(&p)?)?;
        }
    }
    // The picture first: the window asks for it as soon as it hears about the new colour.
    if dir.join("model.stl").is_file() {
        tokio::task::spawn_blocking(move || crate::render::write_thumb(&dir, None, &own)).await??;
    }
    app.edit_version(&id, n, |v| match c.spot {
        Some(i) => {
            if let Some(x) = v.paint.get_mut(i) {
                *x = c.colour.clone();
            }
        }
        None => {
            for o in [Some(&mut v.options), v.slice.as_mut().map(|s| &mut s.options)].into_iter().flatten() {
                (o.colour, o.auto_colour) = (c.colour.clone(), false);
            }
        }
    });
    done()
}

/// Puts painted areas on a model, or takes them off when there are none, and slices it again.
async fn paint(State(app): S, Path((id, n)): Path<(String, u32)>, Json(mut p): Json<crate::paint::Paint>) -> Answer {
    let v = idle(&app, &id, n)?;
    let dir = app.folder(&id, n);
    if v.stats.is_none() || !dir.join("model.stl").is_file() {
        bail_with("There is no finished model to paint")?;
    }
    if p.faces.is_empty() {
        p.colours.clear();
    }
    let heads = slicer::load(&app)?.heads(&v.options.machine);
    if p.colours.len() >= heads.max(1) && !p.colours.is_empty() {
        bail_with(&format!("This printer has room for {heads} {} in one print", if heads == 1 { "colour" } else { "colours" }))?;
    }
    // Paint from before a spool was swapped may stay; it prints in the closest colour.
    only_loaded(&app, &v, &p.colours.iter().filter(|c| !v.paint.contains(c)).collect::<Vec<_>>())?;
    let (colours, own) = (p.colours.clone(), v.options.colour);
    // Taken before the work begins, so nothing queues the old print while its files change.
    app.edit_version(&id, n, |v| (v.status, v.approved) = (Status::Working, false));
    let done_painting = tokio::task::spawn_blocking(move || -> Result<()> {
        p.check(crate::mesh::stl_soup(&std::fs::read(dir.join("model.stl"))?)?.len())?;
        p.model = crate::paint::fingerprint(&dir.join("model.stl"))?;
        crate::store::write_atomic(&dir.join("paint.json"), &serde_json::to_vec(&p)?)?;
        crate::render::write_thumb(&dir, None, &own)
    })
    .await;
    if let Err(e) = done_painting.map_err(anyhow::Error::from).flatten() {
        app.edit_version(&id, n, |x| (x.status, x.approved) = (v.status, v.approved));
        return Err(e.into());
    }
    // It looks different now, so it needs a new yes.
    app.edit_version(&id, n, |v| v.paint = colours);
    pipeline::spawn(&app, &id, n, pipeline::From::Slice);
    done()
}

/// What the gallery would show about a version.
async fn card(State(app): S, Path((id, n)): Path<(String, u32)>) -> Answer {
    Ok(Json(serde_json::to_value(gallery::card(&app, &id, n)?)?))
}
/// The file to hand in to the gallery.
async fn package(State(app): S, Path((id, n)): Path<(String, u32)>, Query(words): Query<gallery::Words>) -> std::result::Result<Response, Fail> {
    let (name, body) = tokio::task::spawn_blocking(move || gallery::pack(&app, &id, n, words)).await??;
    Ok(([(header::CONTENT_TYPE, "application/zip".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))], body).into_response())
}

async fn retry(State(app): S, Path((id, n)): Path<(String, u32)>) -> Answer {
    idle(&app, &id, n)?;
    pipeline::spawn(&app, &id, n, pipeline::From::Start);
    done()
}

async fn cancel(State(app): S, Path((id, n)): Path<(String, u32)>) -> Answer {
    if let Some(t) = app.running.lock().get(&format!("{id}/{n}")) {
        t.cancel();
    }
    done()
}

async fn file(State(app): S, Path((id, n, name)): Path<(String, u32, String)>, Query(q): Query<HashMap<String, String>>) -> std::result::Result<Response, Fail> {
    let d = app.design(&id).context("That design is gone")?;
    // Only names the app itself writes; nothing typed into the address reaches the file system.
    let view = |s: &str| s.strip_prefix("views/view").and_then(|s| s.strip_suffix(".png")).and_then(|s| s.parse::<u8>().ok()).is_some_and(|k| (1..=18).contains(&k));
    let reference = |s: &str| s.strip_prefix("reference").and_then(|s| s.strip_suffix(".png")).and_then(|s| s.parse::<u8>().ok()).is_some();
    // A print that takes several plates has its files once per plate.
    let plate = name.strip_prefix("plates/").and_then(|s| s.split_once('/')).and_then(|(i, f)| Some((i.parse::<u32>().ok()?, f)));
    let of_plate = plate.is_some_and(|(_, f)| ["model.stl", "print.gcode", "paint.json"].contains(&f));
    let path = match plate.filter(|_| of_plate) {
        Some((i, f)) => queue::plate_dir(app.folder(&d.id, n), Some(i)).join(f),
        None => app.folder(&d.id, n).join(&name),
    };
    if !(of_plate || ["model.stl", "together.stl", "thumb.png", "print.gcode", "model.py", "paint.json"].contains(&name.as_str()) || view(&name) || reference(&name)) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let Ok(f) = tokio::fs::File::open(path).await else { return Ok(StatusCode::NOT_FOUND.into_response()) };
    let kind = mime_guess::from_path(&name).first_or_octet_stream().to_string();
    let mut r = Response::builder().header(header::X_CONTENT_TYPE_OPTIONS, "nosniff").header(header::CONTENT_SECURITY_POLICY, "sandbox").header(header::CONTENT_TYPE, kind).header(header::CONTENT_LENGTH, f.metadata().await?.len()).header(header::CACHE_CONTROL, "no-cache");
    if q.contains_key("download") {
        let title: String = d.title.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        let ext = name.rsplit('.').next().unwrap_or("");
        let part = plate.map(|(i, _)| format!("_plate{i}")).unwrap_or_default();
        r = r.header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{title}_v{n}{part}.{ext}\""));
    }
    Ok(r.body(Body::from_stream(tokio_util::io::ReaderStream::new(f)))?)
}

/// The print, line by line, for the 3D view.
async fn design_path(State(app): S, Path((id, n)): Path<(String, u32)>, Query(q): Query<HashMap<String, String>>) -> std::result::Result<Response, Fail> {
    let dir = queue::plate_dir(app.folder(&app.design(&id).context("That design is gone")?.id, n), q.get("plate").and_then(|p| p.parse().ok()));
    drawn(dir.join("print.gcode"), dir.join("path.bin")).await
}

/// The same for a print that was started somewhere else: its file is read back from the printer.
async fn printer_path(State(app): S, Path(id): Path<String>) -> std::result::Result<Response, Fail> {
    let p = app.printer(&id).context("That printer is gone")?;
    let file = app.live.lock().get(&id).map(|l| l.file.clone()).filter(|f| !f.is_empty()).context("Nothing is printing")?;
    let dir = app.dir.join("seen").join(&p.id);
    let name = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(file.as_bytes()));
    let code = dir.join(&name[..16]).with_extension("gcode");
    // Two windows ask at the same time. The second one finds the file the first one fetched.
    static FETCHING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let turn = FETCHING.lock().await;
    if !code.is_file() {
        // Only the running print matters, so older ones go.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let body = printers::download(&app, &p.link, &file).await?;
        crate::store::write_atomic(&code, &body)?;
    }
    drop(turn);
    drawn(code.clone(), code.with_extension("bin")).await
}

async fn drawn(code: std::path::PathBuf, cache: std::path::PathBuf) -> std::result::Result<Response, Fail> {
    let body = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let age = |p: &std::path::Path| p.metadata().and_then(|m| m.modified()).ok();
        let made = age(&code).context("This version is not sliced yet")?;
        if age(&cache).is_some_and(|t| t >= made) {
            return Ok(std::fs::read(&cache)?);
        }
        let b = path::from_gcode(&String::from_utf8_lossy(&std::fs::read(&code)?))?;
        crate::store::write_atomic(&cache, &b)?;
        Ok(b)
    })
    .await??;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream"), (header::CACHE_CONTROL, "no-cache")], body).into_response())
}

// ---------------------------------------------------------------- queue

#[derive(Deserialize)]
struct Enqueue {
    design: String,
    version: u32,
    printer: String,
    #[serde(default)]
    copies: Option<u32>,
    /// Only this plate of a print that takes several.
    #[serde(default)]
    plate: Option<u32>,
}
async fn enqueue(State(app): S, Json(e): Json<Enqueue>) -> Answer {
    queue::add(&app, &e.design, e.version, &e.printer, e.copies.unwrap_or(1), e.plate)?;
    done()
}
async fn move_job(State(app): S, Path(id): Path<String>, Json(b): Json<Value>) -> Answer {
    queue::reorder(&app, &id, b["before"].as_str());
    done()
}
async fn cancel_job(State(app): S, Path(id): Path<String>) -> Answer {
    queue::cancel(&app, &id).await?;
    done()
}
async fn drop_job(State(app): S, Path(id): Path<String>) -> Answer {
    app.change(|a| a.queue.retain(|j| j.id != id || matches!(j.state, JobState::Sending | JobState::Printing)));
    done()
}
async fn again(State(app): S, Path(id): Path<String>) -> Answer {
    let j = app.saved.lock().queue.iter().find(|j| j.id == id).cloned().context("That job is gone")?;
    queue::add(&app, &j.design, j.version, &j.printer, 1, j.plate)?;
    done()
}

// ---------------------------------------------------------------- printers

#[derive(Deserialize)]
struct AddPrinter {
    link: Link,
    #[serde(default)]
    name: String,
    #[serde(default)]
    machine: Option<String>,
}
async fn add_printer(State(app): S, Json(a): Json<AddPrinter>) -> Answer {
    let mut link = a.link;
    match &mut link {
        Link::Lan { url, .. } => *url = printers::lan_url(url)?,
        Link::Sm2 { host, .. } => *host = printers::host_of(host)?.to_string(),
        _ => {}
    }
    let same = |p: &Printer| match (&p.link, &link) {
        (Link::Lan { url: a, .. }, Link::Lan { url: b, .. }) => a == b,
        (Link::Cloud { serial: a, .. }, Link::Cloud { serial: b, .. }) => a == b,
        (Link::Sm2 { host: a, .. }, Link::Sm2 { host: b, .. }) => a == b,
        (Link::Virtual, Link::Virtual) => true,
        _ => false,
    };
    if app.saved.lock().printers.iter().any(same) {
        bail_with("That printer is already added")?;
    }
    let found = printers::probe(&app, &mut link).await?;
    let machine = a.machine.unwrap_or_else(|| if matches!(link, Link::Sm2 { .. }) { "Snapmaker A350 (0.4 nozzle)".into() } else { "Snapmaker U1 (0.4 nozzle)".into() });
    let id = uuid::Uuid::new_v4().simple().to_string();
    let name = if a.name.trim().is_empty() { found } else { a.name.trim().to_string() };
    app.change(|s| s.printers.push(Printer { id: id.clone(), name, link, machine, tool: 0, plate_clear: false, clear_for: None, spools: vec![] }));
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize)]
struct EditPrinter {
    name: Option<String>,
    machine: Option<String>,
    tool: Option<u8>,
    /// Routers hand out new addresses now and then.
    address: Option<String>,
}
async fn edit_printer(State(app): S, Path(id): Path<String>, Json(e): Json<EditPrinter>) -> Answer {
    let old = app.printer(&id).context("That printer is gone")?;
    let mut link = old.link.clone();
    if let Some(a) = e.address.as_deref().filter(|a| !a.trim().is_empty()) {
        match &mut link {
            Link::Lan { url, .. } => *url = printers::lan_url(a)?,
            Link::Sm2 { host, .. } => *host = printers::host_of(a)?.to_string(),
            _ => bail_with("Only a printer on your network has an address")?,
        }
        if link != old.link {
            printers::status(&app, &link).await.context("No printer answers at that address")?;
        }
    }
    app.change(|a| {
        if let Some(p) = a.printers.iter_mut().find(|p| p.id == id) {
            p.name = e.name.filter(|n| !n.trim().is_empty()).unwrap_or(p.name.clone());
            p.machine = e.machine.unwrap_or(p.machine.clone());
            p.tool = e.tool.unwrap_or(p.tool).min(3);
            p.link = link;
        }
    });
    done()
}
async fn drop_printer(State(app): S, Path(id): Path<String>) -> Answer {
    if app.saved.lock().queue.iter().any(|j| j.printer == id && matches!(j.state, JobState::Sending | JobState::Printing)) {
        bail_with("This printer is printing. Wait until it is done or cancel the print.")?;
    }
    app.change(|a| {
        a.printers.retain(|p| p.id != id);
        a.queue.retain(|j| j.printer != id || j.state != JobState::Waiting);
    });
    let _ = std::fs::remove_dir_all(app.dir.join("seen").join(&id));
    done()
}
async fn plate_clear(State(app): S, Path(id): Path<String>, Json(b): Json<Value>) -> Answer {
    let clear = b["clear"].as_bool().unwrap_or(true);
    let state = app.live.lock().get(&id).map(|l| l.state.clone()).unwrap_or_default();
    // A yes given now must not wait for later, when it may no longer be true.
    match state.as_str() {
        _ if !clear => {}
        "idle" | "done" | "cancelled" => {}
        "printing" | "paused" => bail_with("The printer is still printing")?,
        "error" => bail_with("The printer reports a problem. Solve that first.")?,
        _ => bail_with("The printer does not answer")?,
    }
    if clear && app.saved.lock().queue.iter().any(|j| j.printer == id && j.state == JobState::Sending) {
        bail_with("A print is on its way to this printer")?;
    }
    let given = app.change(|a| {
        let job = a.queue.iter().find(|j| j.printer == id && j.state == JobState::Waiting).map(|j| j.id.clone());
        if let Some(p) = a.printers.iter_mut().find(|p| p.id == id) {
            (p.plate_clear, p.clear_for) = (clear && job.is_some(), job.clone().filter(|_| clear));
        }
        job.is_some()
    });
    // Without a print to start, the answer would be about whatever comes hours later.
    if clear && !given {
        bail_with("Nothing is waiting for this printer")?;
    }
    done()
}
async fn printer_action(State(app): S, Path((id, action)): Path<(String, String)>) -> Answer {
    let p = app.printer(&id).context("That printer is gone")?;
    printers::action(&app, &p, &action).await?;
    done()
}
async fn camera(State(app): S, Path(id): Path<String>) -> std::result::Result<Response, Fail> {
    let p = app.printer(&id).context("That printer is gone")?;
    let (kind, b) = printers::camera(&app, &p.link).await?;
    Ok(([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "no-store".into()), (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()), (header::CONTENT_SECURITY_POLICY, "sandbox".into())], b).into_response())
}
async fn discover() -> Json<Value> {
    Json(json!(printers::discover().await))
}

// ---------------------------------------------------------------- Snapmaker account

#[derive(Deserialize)]
struct SignIn {
    email: String,
    #[serde(default)]
    code: String,
    #[serde(default)]
    china: bool,
}
async fn cloud(State(app): S) -> Answer {
    let email = app.cloud.email();
    let (devices, problem) = match &email {
        Some(_) => match app.cloud.devices(&app).await {
            Ok(d) => (d, None),
            Err(e) => (vec![], Some(format!("{e:#}"))),
        },
        None => (vec![], None),
    };
    Ok(Json(json!({ "email": email, "devices": devices, "problem": problem })))
}
async fn cloud_code(State(app): S, Json(s): Json<SignIn>) -> Answer {
    app.cloud.send_code(&app, s.email.trim(), s.china).await?;
    done()
}
async fn cloud_signin(State(app): S, Json(s): Json<SignIn>) -> Answer {
    app.cloud.sign_in(&app, s.email.trim(), s.code.trim(), s.china).await?;
    done()
}
async fn cloud_signout(State(app): S) -> Answer {
    app.cloud.sign_out().await?;
    done()
}
