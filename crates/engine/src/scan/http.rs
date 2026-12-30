//! The public listener deliberately never installs the paired application router.
use super::{coach, schema};
use crate::{agents, audit, model::*, pipeline, server, store::*, tools};
use axum::{
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, FromRequest, Multipart, Path, Query, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive},
        IntoResponse, Response, Sse,
    },
    routing::{delete, get, post},
    Extension, Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::Utc;
use futures_util::StreamExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    net::SocketAddr,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    sync::{broadcast, Semaphore},
    time::timeout,
};
use tokio_util::sync::CancellationToken;
const CHUNK: u64 = 8 << 20;
const MAX: u64 = schema::MAX;
fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
fn secret() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}
fn digest(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}
fn equal(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0, |v, (x, y)| v | (x ^ y)) == 0
}

#[derive(Debug)]
pub(super) struct ScanError(u16, &'static str, Option<u64>);
impl IntoResponse for ScanError {
    fn into_response(self) -> Response {
        let mut value =
            json!({"error":self.1.replace('_'," "),"code":self.1,"retryable":matches!(self.0,408|409|429|503)});
        if let Some(n) = self.2 {
            value["nextOffset"] = json!(n);
        }
        (StatusCode::from_u16(self.0).unwrap(), Json(value)).into_response()
    }
}
impl From<std::io::Error> for ScanError {
    fn from(e: std::io::Error) -> Self {
        tracing::warn!("Scan storage: {e}");
        err(503, "STORAGE_UNAVAILABLE")
    }
}
pub(super) fn err(status: u16, code: &'static str) -> ScanError {
    ScanError(status, code, None)
}
pub(super) type Api<T = Response> = Result<T, ScanError>;
pub(super) fn bad() -> ScanError {
    err(400, "INVALID_REQUEST")
}
fn denied() -> ScanError {
    err(401, "UNAUTHORIZED")
}
fn quota() -> ScanError {
    err(429, "SCAN_LIMIT")
}
fn large() -> ScanError {
    err(413, "SIZE_LIMIT")
}
fn expired() -> ScanError {
    err(410, "SESSION_EXPIRED")
}
fn io_error<E: std::fmt::Debug>(e: E) -> ScanError {
    tracing::debug!("scan operation: {e:?}");
    err(503, "STORAGE_UNAVAILABLE")
}
fn json_response(code: u16, v: Value) -> Response {
    (StatusCode::from_u16(code).unwrap(), Json(v)).into_response()
}

struct Grant {
    hash: [u8; 32],
    expires: Time,
    claimed: bool,
    coach: bool,
    goal: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    id: String,
    expires: Time,
    request: schema::Request,
    principal: String,
    share: Option<String>,
    coach: bool,
    total: u64,
    offset: u64,
    sha: String,
    chunks: Vec<String>,
    design: Option<String>,
    committed: bool,
}
impl Record {
    fn path(&self, app: &App) -> PathBuf {
        app.dir.join("scan-inbox").join(&self.id)
    }
    fn save(&self, app: &App) -> Api<()> {
        write_atomic(
            &self.path(app).join("state.json"),
            &serde_json::to_vec(self).map_err(io_error)?,
        )
        .map_err(io_error)
    }
    fn receipt(&self) -> Value {
        json!({"id":self.id,"designId":self.design,"version":1,"state":"committed","eventsUrl":format!("/api/scans/{}/events",self.id)})
    }
}
struct History {
    seq: u64,
    pct: u8,
    run: String,
    ring: VecDeque<Value>,
}
pub(super) struct Session {
    record: Mutex<Record>,
    writer: tokio::sync::Mutex<()>,
    pub(super) cancel: CancellationToken,
    token: Option<[u8; 32]>,
    events: broadcast::Sender<Value>,
    history: Mutex<History>,
    pub(super) coaching: tokio::sync::Mutex<coach::Cache>,
}
impl Session {
    fn new(r: Record, token: Option<[u8; 32]>) -> Self {
        Self {
            record: Mutex::new(r),
            writer: Default::default(),
            cancel: CancellationToken::new(),
            token,
            events: broadcast::channel(128).0,
            history: Mutex::new(History {
                seq: 0,
                pct: 0,
                run: id(),
                ring: VecDeque::new(),
            }),
            coaching: Default::default(),
        }
    }
    pub(super) fn coaching(&self, app: &App) -> (bool, Option<Pick>, PathBuf) {
        let r = self.record.lock();
        (r.coach, r.request.pick.clone(), r.path(app))
    }
    fn snapshot(&self) -> Value {
        let r = self.record.lock();
        let h = self.history.lock();
        let mut v = h.ring.back().cloned().unwrap_or_else(
            || json!({"phase":"upload","percent":0,"seq":0,"runId":h.run,"attempt":0,"detail":"Ready"}),
        );
        v["id"] = json!(r.id);
        v["expiresAt"] = json!(r.expires);
        v["received"] = json!(r.offset);
        v["total"] = json!(r.total);
        v["nextOffset"] = json!(r.offset);
        if r.committed && h.ring.is_empty() {
            v["phase"] = json!("committed");
            v["percent"] = json!(18);
        }
        if r.committed {
            v["receipt"] = r.receipt();
            v["designId"] = json!(r.design);
            v["version"] = json!(1);
        }
        v
    }
}
pub struct ScanRegistry {
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    grants: Mutex<HashMap<String, Grant>>,
    pub(super) reconstruction: Semaphore,
    pub(super) coaches: Semaphore,
    uploads: Semaphore,
    attempts: Mutex<(i64, u32)>,
}
impl ScanRegistry {
    pub fn open(root: &std::path::Path, designs: &HashMap<String, Design>) -> Self {
        let mut sessions = HashMap::new();
        for e in fs::read_dir(root.join("scan-inbox")).into_iter().flatten().flatten() {
            let path = e.path();
            let Some(mut r) = fs::read(path.join("state.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Record>(&b).ok())
            else {
                continue;
            };
            if !schema::hex(&r.id, 32)
                || e.file_name() != r.id.as_str()
                || r.offset > r.total
                || r.total > MAX
                || r.design.as_ref().is_some_and(|s| !schema::hex(s, 32))
            {
                continue;
            }
            if !r.committed && r.design.as_ref().is_some_and(|d| designs.contains_key(d)) {
                r.committed = true;
                if let Ok(json) = serde_json::to_vec(&r) {
                    let _ = write_atomic(&path.join("state.json"), &json);
                }
            }
            if r.expires <= Utc::now() && !r.committed {
                let _ = fs::remove_dir_all(path);
                continue;
            }
            if !r.committed {
                if let Ok(f) = fs::OpenOptions::new().write(true).open(path.join("bundle.part")) {
                    if f.metadata().is_ok_and(|info| info.len() < r.offset) {
                        r.offset = 0;
                        r.chunks.clear();
                    }
                    let _ = f.set_len(r.offset);
                }
            }
            sessions.insert(r.id.clone(), Arc::new(Session::new(r, None)));
        }
        Self {
            sessions: Mutex::new(sessions),
            grants: Default::default(),
            reconstruction: Semaphore::new(1),
            coaches: Semaphore::new(2),
            uploads: Semaphore::new(2),
            attempts: Default::default(),
        }
    }
    pub fn revoke(&self) {
        self.grants.lock().clear();
    }
    pub fn progress(
        &self,
        app: &App,
        sid: &str,
        design: Option<(&str, u32)>,
        phase: &str,
        pct: u8,
        attempt: u32,
        detail: &str,
        preview: Option<&str>,
    ) {
        let session = self.sessions.lock().get(sid).cloned();
        let Some(s) = session else { return };
        let mut h = s.history.lock();
        if phase == "starting" {
            h.run = id();
            h.pct = 15;
        }
        h.pct = h.pct.max(pct);
        h.seq += 1;
        let mut e =
            json!({"id":sid,"seq":h.seq,"runId":h.run,"phase":phase,"percent":h.pct,"attempt":attempt,"detail":detail});
        if let Some((d, n)) = design {
            e["designId"] = json!(d);
            e["version"] = json!(n);
        }
        if let Some(rev) = preview {
            e["previewRevision"] = json!(rev);
        }
        if phase == "failed" {
            e["code"] = json!("PROCESSING_FAILED");
        }
        if h.ring.len() >= 128 {
            h.ring.pop_front();
        }
        h.ring.push_back(e.clone());
        let _ = s.events.send(e.clone());
        app.emit("scanProgress", e);
    }
    pub(crate) fn prune(&self, app: &App) {
        let now = Utc::now();
        self.grants.lock().retain(|_, g| g.expires > now);
        self.sessions.lock().retain(|_, s| {
            let r = s.record.lock();
            if r.expires <= now && !r.committed && s.writer.try_lock().is_ok() {
                s.cancel.cancel();
                let _ = fs::remove_dir_all(r.path(app));
                false
            } else {
                true
            }
        });
    }
}
pub fn origin(s: &Settings) -> Option<String> {
    let raw = s.web_scan_origin.as_deref()?.trim_end_matches('/');
    let u = reqwest::Url::parse(raw).ok()?;
    (u.scheme() == "https" && u.host_str().is_some() && u.origin().ascii_serialization() == raw).then(|| raw.into())
}
#[derive(Clone)]
pub(super) struct Access {
    web: bool,
    local: bool,
    token: String,
}
impl Access {
    fn paired(&self, app: &App) -> bool {
        if !(self.local || app.settings().remote) || !app.knows(&self.token) {
            return false;
        }
        !self.web || self.token == app.saved.lock().phone_token
    }
    fn owner(&self, app: &App) -> bool {
        self.local && !self.web && self.paired(app) && self.token == app.saved.lock().token
    }
    fn check(&self, app: &App, s: &Session) -> Api<()> {
        let settings = app.settings();
        if self.web && (!settings.remote || !settings.web_scan_enabled) || !self.local && !settings.remote {
            return Err(denied());
        }
        let r = s.record.lock();
        if !self.paired(app) {
            let Some(share) = &r.share else { return Err(denied()) };
            if !settings.remote
                || !settings.web_scan_enabled
                || !s.token.is_some_and(|t| equal(&t, &digest(&self.token)))
                || !app
                    .scans
                    .grants
                    .lock()
                    .get(share)
                    .is_some_and(|g| g.claimed && g.expires > Utc::now())
            {
                return Err(denied());
            }
        }
        if s.cancel.is_cancelled() || r.expires <= Utc::now() {
            return Err(expired());
        }
        Ok(())
    }
    pub(super) fn session(&self, app: &App, sid: &str) -> Api<Arc<Session>> {
        let s = app
            .scans
            .sessions
            .lock()
            .get(sid)
            .cloned()
            .ok_or_else(|| err(404, "SESSION_NOT_FOUND"))?;
        self.check(app, &s)?;
        Ok(s)
    }
}
fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}
async fn guard(
    State((app, web)): State<(Shared, bool)>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    mut req: Request,
    next: Next,
) -> Api {
    let headers = req.headers();
    let host = header_value(headers, "host").unwrap_or_default();
    let page = header_value(headers, "origin");
    let local = from.ip().is_loopback();
    let settings = app.settings();
    if web {
        let base = origin(&settings).ok_or_else(denied)?;
        if !local
            || !settings.remote
            || !settings.web_scan_enabled
            || host != base.trim_start_matches("https://")
            || page.is_some_and(|v| v != base)
        {
            return Err(denied());
        }
    } else if !local && !settings.remote || page.is_some_and(|p| !p.split_once("://").is_some_and(|(_, h)| h == host)) {
        return Err(denied());
    }
    let path = req.uri().path();
    if path.starts_with("/api/") {
        let token = header_value(headers, "authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .filter(|v| !v.is_empty() && v.len() <= 128)
            .ok_or_else(denied)?
            .to_string();
        if req.uri().query().is_some_and(|q| q.contains("token")) {
            return Err(denied());
        }
        let auth = Access { web, local, token };
        if path.starts_with("/api/designs/") && !auth.paired(&app) {
            return Err(denied());
        }
        req.extensions_mut().insert(auth);
    }
    let mut res = next.run(req).await;
    res.headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    res.headers_mut().insert("x-accel-buffering", "no".parse().unwrap());
    Ok(res)
}
pub fn router(app: Shared, web: bool) -> Router {
    let mut r = Router::new()
        .route("/api/scans/session", post(create).layer(DefaultBodyLimit::max(16384)))
        .route("/api/scans/{id}", get(status).delete(cancel))
        .route(
            "/api/scans/{id}/upload",
            post(upload).layer(DefaultBodyLimit::max((MAX + 65536) as usize)),
        )
        .route("/api/scans/{id}/events", get(events))
        .route(
            "/api/scans/{id}/analyze",
            post(coach::analyze).layer(DefaultBodyLimit::max(4 << 20)),
        );
    if web {
        r = r
            .route("/upload", get(server::ui))
            .route("/assets/{*file}", get(server::ui));
    } else {
        r = r
            .route("/api/scans/shares", post(share).layer(DefaultBodyLimit::max(16384)))
            .route("/api/scans/shares/{share}", delete(revoke))
            .route(
                "/api/scans/{id}/resume",
                post(resume).layer(DefaultBodyLimit::max(16384)),
            )
            .route("/api/designs/{id}/{n}/audit", get(report))
            .route("/api/designs/{id}/{n}/audit/heatmap", get(heatmap))
            .route("/api/designs/{id}/{n}/scan-preview", get(preview));
    }
    r.layer(middleware::from_fn_with_state((app.clone(), web), guard))
        .with_state(app)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Share {
    expires_in_sec: Option<i64>,
    allow_coach: Option<bool>,
    build_goal: Option<String>,
}
async fn share(State(app): State<Shared>, Extension(auth): Extension<Access>, body: axum::body::Bytes) -> Api {
    let b: Share = serde_json::from_slice(&body).map_err(|_| bad())?;
    let settings = app.settings();
    if !auth.owner(&app) || !settings.remote || !settings.web_scan_enabled {
        return Err(err(403, "WEB_SCAN_DISABLED"));
    }
    let base = origin(&settings).ok_or_else(|| err(422, "HTTPS_ORIGIN_REQUIRED"))?;
    if b.build_goal.as_deref().is_some_and(|v| !schema::goal(v)) {
        return Err(bad());
    }
    app.scans.prune(&app);
    let (sid, token) = (id(), secret());
    let expires = Utc::now() + chrono::Duration::seconds(b.expires_in_sec.unwrap_or(600).clamp(1, 86400));
    let mut grants = app.scans.grants.lock();
    if grants.len() >= 128 {
        return Err(quota());
    }
    grants.insert(
        sid.clone(),
        Grant {
            hash: digest(&token),
            expires,
            claimed: false,
            coach: b.allow_coach.unwrap_or(false),
            goal: b.build_goal,
        },
    );
    Ok(json_response(
        201,
        json!({"shareId":sid,"url":format!("{base}/upload#scan={token}"),"expiresAt":expires}),
    ))
}
async fn revoke(State(app): State<Shared>, Extension(auth): Extension<Access>, Path(key): Path<String>) -> Api {
    if !auth.owner(&app) {
        return Err(denied());
    }
    app.scans.grants.lock().remove(&key);
    Ok(StatusCode::NO_CONTENT.into_response())
}
pub(super) async fn valid_pick(app: &App, p: &Pick) -> bool {
    let rows = agents::providers(app, false).await;
    rows.as_array().is_some_and(|rows| {
        rows.iter().any(|r| {
            r["ready"] == true
                && r["id"] == p.provider
                && r["models"].as_array().is_some_and(|ms| {
                    ms.iter().any(|m| {
                        m["id"] == p.model
                            && p.effort
                                .as_ref()
                                .is_none_or(|e| m["efforts"].as_array().is_some_and(|v| v.iter().any(|x| x == e)))
                    })
                })
        })
    })
}
fn session_reply(app: &App, r: &Record, token: Option<String>, code: u16) -> Response {
    let sid = &r.id;
    let mut value = json!({"id":sid,"expiresAt":r.expires,"maxBytes":MAX,"chunkBytes":CHUNK,"capabilities":{"usdZ":tools::blender(app).is_some(),"depth":true,"coach":r.coach},"eventsUrl":format!("/api/scans/{sid}/events"),"statusUrl":format!("/api/scans/{sid}")});
    if let Some(t) = token {
        value["sessionToken"] = json!(t);
    }
    json_response(code, value)
}
async fn create(State(app): State<Shared>, Extension(auth): Extension<Access>, body: axum::body::Bytes) -> Api {
    let req: schema::Request = serde_json::from_slice(&body).map_err(|_| bad())?;
    if !req.valid() {
        return Err(err(422, "INVALID_SESSION"));
    }
    let paired = auth.paired(&app);
    if !paired && (req.pick.is_some() || req.allow_coach.is_some()) {
        return Err(err(403, "SHARE_SCOPE"));
    }
    if let Some(p) = &req.pick {
        if !valid_pick(&app, p).await {
            return Err(err(422, "INVALID_PROVIDER"));
        }
    }
    app.scans.prune(&app);
    let mut sessions = app.scans.sessions.lock();
    let principal = if auth.owner(&app) {
        "desktop"
    } else if paired {
        "phone"
    } else {
        "share"
    };
    if paired {
        for s in sessions.values() {
            let r = s.record.lock();
            if r.principal == principal && r.request.capture_id == req.capture_id {
                if r.request != req {
                    return Err(err(409, "CAPTURE_CONFLICT"));
                }
                return Ok(session_reply(&app, &r, None, 200));
            }
        }
    }
    if sessions.values().filter(|s| !s.record.lock().committed).count() >= 8 {
        return Err(quota());
    }
    let mut token = None;
    let mut share = None;
    let mut coach = req.allow_coach.unwrap_or(false);
    let mut expires = Utc::now() + chrono::Duration::hours(2);
    if !paired {
        let settings = app.settings();
        if !settings.remote || !settings.web_scan_enabled {
            return Err(denied());
        }
        let mut tries = app.scans.attempts.lock();
        let minute = Utc::now().timestamp() / 60;
        if tries.0 != minute {
            *tries = (minute, 0)
        }
        tries.1 += 1;
        if tries.1 > 120 {
            return Err(quota());
        }
        let hash = digest(&auth.token);
        let mut grants = app.scans.grants.lock();
        let (key, g) = grants
            .iter_mut()
            .find(|(_, g)| !g.claimed && g.expires > Utc::now() && equal(&g.hash, &hash))
            .ok_or_else(denied)?;
        if g.goal.as_ref().is_some_and(|v| *v != req.build_goal) {
            return Err(err(403, "SHARE_SCOPE"));
        }
        g.claimed = true;
        share = Some(key.clone());
        coach = g.coach;
        expires = expires.min(g.expires);
        token = Some(secret());
    }
    let r = Record {
        id: id(),
        expires,
        request: req,
        principal: principal.into(),
        share,
        coach,
        total: 0,
        offset: 0,
        sha: String::new(),
        chunks: vec![],
        design: None,
        committed: false,
    };
    fs::create_dir_all(r.path(&app))?;
    r.save(&app)?;
    sessions.insert(
        r.id.clone(),
        Arc::new(Session::new(r.clone(), token.as_deref().map(digest))),
    );
    Ok(session_reply(&app, &r, token, 201))
}
async fn status(State(app): State<Shared>, Extension(a): Extension<Access>, Path(sid): Path<String>) -> Api {
    Ok(Json(a.session(&app, &sid)?.snapshot()).into_response())
}
async fn cancel(State(app): State<Shared>, Extension(a): Extension<Access>, Path(sid): Path<String>) -> Api {
    let s = a.session(&app, &sid)?;
    {
        let r = s.record.lock();
        if r.committed {
            return Err(err(409, "ALREADY_COMMITTED"));
        }
        s.cancel.cancel();
    }
    let _lock = s.writer.lock().await;
    let r = s.record.lock();
    let _ = fs::remove_dir_all(r.path(&app));
    drop(r);
    app.scans
        .progress(&app, &sid, None, "cancelled", 0, 0, "Cancelled", None);
    app.scans.sessions.lock().remove(&sid);
    Ok(StatusCode::NO_CONTENT.into_response())
}
async fn events(
    State(app): State<Shared>,
    Extension(a): Extension<Access>,
    Path(sid): Path<String>,
    headers: HeaderMap,
) -> Api {
    let s = a.session(&app, &sid)?;
    let rx = s.events.subscribe();
    let last = header_value(&headers, "last-event-id")
        .and_then(|x| x.parse::<u64>().ok())
        .unwrap_or(0);
    let mut backlog = s
        .history
        .lock()
        .ring
        .iter()
        .filter(|e| e["seq"].as_u64().unwrap() > last)
        .cloned()
        .collect::<VecDeque<_>>();
    if backlog.is_empty()
        || backlog
            .front()
            .is_some_and(|e| e["seq"].as_u64().unwrap() > last.saturating_add(1))
    {
        backlog = VecDeque::from([s.snapshot()]);
    }
    let stream = futures_util::stream::unfold(
        (rx, backlog, app, a, s, None),
        |(mut rx, mut pending, app, a, s, seen)| async move {
            loop {
                if a.check(&app, &s).is_err() {
                    return None;
                }
                let v = if let Some(e) = pending.pop_front() {
                    e
                } else {
                    match timeout(Duration::from_secs(5), rx.recv()).await {
                        Err(_) => continue,
                        Ok(Ok(e)) => e,
                        Ok(Err(broadcast::error::RecvError::Lagged(_))) => s.snapshot(),
                        _ => return None,
                    }
                };
                let seq = v["seq"].as_u64().unwrap_or(0);
                if seen.is_some_and(|prev| seq <= prev) {
                    continue;
                }
                let kind = match v["phase"].as_str() {
                    Some(k @ ("preview" | "audit" | "done" | "review" | "cancelled" | "failed")) => k,
                    _ => "progress",
                };
                let event = Event::default()
                    .event(kind)
                    .id(v["seq"].to_string())
                    .data(v.to_string());
                return Some((
                    Ok::<_, std::convert::Infallible>(event),
                    (rx, pending, app, a, s, Some(seq)),
                ));
            }
        },
    );
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::default().interval(Duration::from_secs(15)))
        .into_response())
}

fn range(h: &HeaderMap) -> Api<(u64, u64, u64, String)> {
    let value = header_value(h, "content-range")
        .and_then(|s| s.strip_prefix("bytes "))
        .ok_or_else(bad)?;
    let (span, total) = value.split_once('/').ok_or_else(bad)?;
    let (start, end) = span.split_once('-').ok_or_else(bad)?;
    let parse = |s: &str| s.parse::<u64>().map_err(|_| bad());
    let (start, end, total) = (parse(start)?, parse(end)?, parse(total)?);
    if total > MAX {
        return Err(large());
    }
    if start > end || end >= total || start % CHUNK != 0 || end + 1 != (start + CHUNK).min(total) {
        return Err(bad());
    }
    let sha = header_value(h, "x-chunk-sha256")
        .filter(|s| schema::hex(s, 64))
        .ok_or_else(bad)?;
    Ok((start, end - start + 1, total, sha.into()))
}
async fn upload(
    State(app): State<Shared>,
    Extension(auth): Extension<Access>,
    Path(sid): Path<String>,
    req: Request,
) -> Api {
    let s = auth.session(&app, &sid)?;
    let _lock = s.writer.try_lock().map_err(|_| err(409, "UPLOAD_BUSY"))?;
    let _permit = app.scans.uploads.try_acquire().map_err(|_| quota())?;
    let mut r = s.record.lock().clone();
    let sha = header_value(req.headers(), "x-bundle-sha256")
        .filter(|x| schema::hex(x, 64))
        .ok_or_else(bad)?
        .to_string();
    let conflict = || ScanError(409, "OFFSET_CONFLICT", Some(r.offset));
    if !r.sha.is_empty() && r.sha != sha {
        return Err(conflict());
    }
    let mime = header_value(req.headers(), "content-type")
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default();
    let raw = mime == "application/octet-stream";
    if !raw && mime != "multipart/form-data" {
        return Err(err(415, "EXPECTED_SCAN_BUNDLE"));
    }
    let (start, len, mut total, chunk_sha) = if raw {
        range(req.headers())?
    } else {
        (0, MAX, 0, sha.clone())
    };
    if raw
        && (start > r.offset
            || r.total != 0 && r.total != total
            || r.request.expected_bytes.is_some_and(|n| n != total))
    {
        return Err(conflict());
    }
    let dir = r.path(&app);
    let tmp = dir.join("chunk.tmp");
    let part = dir.join("bundle.part");
    struct Temporary(PathBuf);
    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let _temporary = Temporary(tmp.clone());
    let mut out = tokio::fs::File::create(&tmp).await?;
    let mut hash = Sha256::new();
    let mut n = 0u64;
    macro_rules! write_chunk {
        ($bytes:expr) => {{
            let b = $bytes;
            n += b.len() as u64;
            if n > len {
                return Err(large());
            }
            auth.check(&app, &s)?;
            hash.update(&b);
            out.write_all(&b).await?;
        }};
    }
    macro_rules! read_chunk {
        ($expr:expr) => {
            tokio::select! {
            _=s.cancel.cancelled()=>return Err(expired()),
            v=timeout(Duration::from_secs(30),$expr)=>v.map_err(|_|err(408,"UPLOAD_TIMEOUT"))?
            }
        };
    }
    if raw {
        let mut stream = req.into_body().into_data_stream();
        while let Some(chunk) = read_chunk!(stream.next()) {
            write_chunk!(chunk.map_err(|_| bad())?);
        }
    } else {
        let mut form = Multipart::from_request(req, &app).await.map_err(|_| bad())?;
        let mut field = read_chunk!(form.next_field()).map_err(|_| bad())?.ok_or_else(bad)?;
        if field.name() != Some("bundle") {
            return Err(bad());
        }
        while let Some(chunk) = read_chunk!(field.chunk()).map_err(|_| bad())? {
            write_chunk!(chunk);
        }
        drop(field);
        if read_chunk!(form.next_field()).map_err(|_| bad())?.is_some() {
            return Err(bad());
        }
        total = n;
    }
    if n == 0 || raw && n != len || r.request.expected_bytes.is_some_and(|v| v != total) {
        return Err(bad());
    }
    if format!("{:x}", hash.finalize()) != chunk_sha {
        return Err(err(422, "CHUNK_DIGEST_MISMATCH"));
    }
    out.sync_all().await?;
    drop(out);
    if start < r.offset {
        let _ = fs::remove_file(&tmp);
        if total != r.total
            || if raw {
                r.chunks.get((start / CHUNK) as usize) != Some(&chunk_sha)
            } else {
                r.offset != n
            }
        {
            return Err(conflict());
        }
        if r.committed {
            return Ok(json_response(202, r.receipt()));
        }
    } else {
        let mut dest = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&part)
            .await?;
        dest.set_len(r.offset).await?;
        tokio::io::AsyncSeekExt::seek(&mut dest, std::io::SeekFrom::Start(r.offset)).await?;
        let mut src = tokio::fs::File::open(&tmp).await?;
        if tokio::io::copy(&mut src, &mut dest).await? != n {
            return Err(io_error(()));
        }
        dest.sync_all().await?;
        drop(dest);
        drop(src);
        let _ = fs::remove_file(&tmp);
        auth.check(&app, &s)?;
        r.offset += n;
        r.total = total;
        r.sha = sha;
        r.chunks.push(chunk_sha);
        r.save(&app)?;
        *s.record.lock() = r.clone();
        app.scans.progress(
            &app,
            &sid,
            None,
            "upload",
            (15 * r.offset / total) as u8,
            0,
            "Receiving scan",
            None,
        );
    }
    if r.offset < total {
        return Ok(json_response(
            200,
            json!({"id":sid,"received":r.offset,"nextOffset":r.offset,"total":total}),
        ));
    }
    app.scans.progress(
        &app,
        &sid,
        None,
        "validation",
        16,
        0,
        "Checking archive and calibration",
        None,
    );
    let design = r.design.get_or_insert_with(id).clone();
    r.save(&app)?;
    *s.record.lock() = r.clone();
    let private = app.dir.join("scan-private").join(&design).join(&sid);
    let staged = dir.join("validated");
    let file = if part.is_file() {
        part.clone()
    } else {
        private.join("bundle.zip")
    };
    let (source, dest, request, expected) = (file.clone(), staged.clone(), r.request.clone(), r.sha.clone());
    let cancelled = s.cancel.clone();
    let validate = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        anyhow::ensure!(audit::hash(&source)? == expected, "Bad bundle digest");
        let m = schema::unpack(&source, &dest, &request)?;
        if super::formats::primary(&m).is_some() {
            super::formats::load(&m, &dest, &super::fusion::Calibration::new(&m), &cancelled)?;
        }
        Ok(m)
    })
    .await
    .map_err(io_error)?;
    let m = match validate {
        Ok(m) => m,
        Err(_) => {
            app.scans
                .progress(&app, &sid, None, "failed", 16, 0, "Invalid bundle or geometry", None);
            let _ = fs::remove_dir_all(&staged);
            return Err(err(422, "INVALID_BUNDLE"));
        }
    };
    if super::formats::primary(&m).is_none() && !super::formats::has_depth(&m) && tools::blender(&app).is_none() {
        let _ = fs::remove_dir_all(&staged);
        return Err(err(503, "USDZ_DECODER_REQUIRED"));
    }
    if let Err(e) = auth.check(&app, &s) {
        let _ = fs::remove_dir_all(&staged);
        return Err(e);
    }
    let direct = m.build_goal == "clone_mesh";
    let shared = r.share.is_some();
    let pick = if shared {
        None
    } else {
        r.request
            .pick
            .clone()
            .or_else(|| app.settings().reviewer)
            .or_else(|| app.last_pick())
    };
    let options = server::starting_options(&app, None, None, None);
    let mut v = pipeline::blank_version(
        1,
        m.prompt,
        if direct { Kind::Import } else { Kind::Prompt },
        if direct { Engine::Import } else { Engine::Auto },
        pick,
        options,
    );
    v.scan = Some(ScanRef {
        session_id: sid.clone(),
        goal: m.build_goal,
        mode: m.mode,
        reference_id: id(),
        revision: r.sha.clone(),
        phase: "validation".into(),
        percent: 18,
        preview_revision: None,
        audit_summary: None,
        requires_owner_action: shared && !direct,
        shared,
    });
    let now = Utc::now();
    {
        let mut record = s.record.lock();
        if s.cancel.is_cancelled() {
            return Err(expired());
        }
        if !private.is_dir() {
            fs::create_dir_all(private.parent().unwrap())?;
            fs::rename(&staged, &private)?;
        }
        if part.is_file() {
            fs::rename(&part, private.join("bundle.zip"))?;
        }
        if app.design(&design).is_none() {
            app.put_design(Design {
                id: design.clone(),
                title: "3D scan".into(),
                created_at: now,
                updated_at: now,
                remixed_from: None,
                source: None,
                starred: false,
                versions: vec![v],
            })
            .map_err(io_error)?;
        }
        r.committed = true;
        *record = r.clone();
        r.save(&app)?;
    }
    pipeline::spawn(&app, &design, 1, pipeline::From::Start);
    Ok(json_response(202, r.receipt()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Approval {
    revision: String,
    allow_provider: bool,
    allow_script: bool,
    pick: Option<Pick>,
}
async fn resume(
    State(app): State<Shared>,
    Extension(a): Extension<Access>,
    Path(sid): Path<String>,
    body: axum::body::Bytes,
) -> Api {
    if !a.paired(&app) || a.web {
        return Err(denied());
    }
    let approval: Approval = serde_json::from_slice(&body).map_err(|_| bad())?;
    let session = app
        .scans
        .sessions
        .lock()
        .get(&sid)
        .cloned()
        .ok_or_else(|| err(404, "SESSION_NOT_FOUND"))?;
    let _lock = session.writer.try_lock().map_err(|_| quota())?;
    let r = session.record.lock().clone();
    let design = r
        .design
        .as_ref()
        .filter(|_| r.committed)
        .ok_or_else(|| err(409, "NOT_COMMITTED"))?;
    let v = app.version(design, 1).ok_or_else(|| err(404, "DESIGN_NOT_FOUND"))?;
    let scan = v.scan.ok_or_else(bad)?;
    if v.status == Status::Working
        || !scan.requires_owner_action
        || scan.revision != approval.revision
        || r.sha != approval.revision
    {
        return Err(err(409, "REVISION_CONFLICT"));
    }
    let pick = approval
        .pick
        .or_else(|| app.settings().reviewer)
        .or_else(|| app.last_pick());
    if scan.goal != "clone_mesh" && (!approval.allow_provider || !approval.allow_script || pick.is_none()) {
        return Err(err(403, "APPROVAL_REQUIRED"));
    }
    if let Some(p) = &pick {
        if !valid_pick(&app, p).await {
            return Err(err(422, "INVALID_PROVIDER"));
        }
    }
    let (raw, _) = super::paths(&app, design, &scan).map_err(io_error)?;
    write_atomic(&raw.join("owner.json"),json!({"revision":approval.revision,"allowProvider":approval.allow_provider,"allowScript":approval.allow_script,"pick":pick}).to_string().as_bytes()).map_err(io_error)?;
    app.edit_version(design, 1, |v| {
        v.pick = pick;
        v.scan.as_mut().unwrap().requires_owner_action = false;
    });
    pipeline::spawn(&app, design, 1, pipeline::From::Start);
    Ok(json_response(202, r.receipt()))
}
fn lookup(app: &App, id: &str, n: u32) -> Api<(PathBuf, PathBuf, ScanRef)> {
    let s = app
        .version(id, n)
        .and_then(|v| v.scan)
        .ok_or_else(|| err(404, "NO_SCAN"))?;
    let (_, dir) = super::paths(app, id, &s).map_err(|_| bad())?;
    Ok((app.folder(id, n), dir, s))
}
fn stale() -> ScanError {
    err(409, "STALE_AUDIT")
}
async fn checked(app: &App, id: &str, n: u32) -> Api<(PathBuf, Value)> {
    let (dir, reference, s) = lookup(app, id, n)?;
    if s.audit_summary.is_none() {
        return Err(if app.version(id, n).is_some_and(|v| v.status == Status::Working) {
            err(202, "AUDIT_PENDING")
        } else {
            err(404, "NO_AUDIT")
        });
    }
    let base = dir.clone();
    let value = tokio::task::spawn_blocking(move || audit::checked(&base, &reference))
        .await
        .map_err(io_error)?
        .map_err(|_| stale())?;
    if s.audit_summary.unwrap()["runId"] != value["runId"] {
        return Err(stale());
    }
    Ok((dir, value))
}
async fn report(State(app): State<Shared>, Path((id, n)): Path<(String, u32)>) -> Api {
    match checked(&app, &id, n).await {
        Ok((_, v)) => Ok(Json(v).into_response()),
        Err(e) if e.0 == 202 => {
            let mut r = e.into_response();
            r.headers_mut().insert(header::RETRY_AFTER, "2".parse().unwrap());
            Ok(r)
        }
        Err(e) => Err(e),
    }
}
async fn binary(path: PathBuf, revision: &str, mime: &str) -> Api {
    let f = tokio::fs::File::open(path).await.map_err(|_| err(404, "NOT_READY"))?;
    let size = f.metadata().await?.len();
    if size > 64 << 20 {
        return Err(large());
    }
    Ok((
        [
            (header::CONTENT_TYPE, mime.to_owned()),
            (header::CONTENT_LENGTH, size.to_string()),
            (header::ETAG, format!("\"{revision}\"")),
        ],
        Body::from_stream(tokio_util::io::ReaderStream::new(f)),
    )
        .into_response())
}
async fn heatmap(
    State(app): State<Shared>,
    Path((id, n)): Path<(String, u32)>,
    Query(q): Query<HashMap<String, String>>,
) -> Api {
    let (dir, r) = checked(&app, &id, n).await?;
    if q.get("model").map(String::as_str) != r["modelSha256"].as_str() {
        return Err(stale());
    }
    binary(
        dir.join("audit_heatmap.bin"),
        r["heatmap"]["sha256"].as_str().ok_or_else(stale)?,
        "application/octet-stream",
    )
    .await
}
async fn preview(State(app): State<Shared>, Path((id, n)): Path<(String, u32)>) -> Api {
    let (_, dir, s) = lookup(&app, &id, n)?;
    let revision = s.preview_revision.ok_or_else(|| err(404, "NOT_READY"))?;
    if audit::reference(&dir).map_err(io_error)? != revision {
        return Err(stale());
    }
    binary(dir.join("observed.stl"), &revision, "model/stl").await
}
