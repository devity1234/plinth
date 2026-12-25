//! A pretend U1. It speaks the same network protocol as the real one, so the virtual printer
//! and the tests exercise the real connection code. It prints about 60 times faster.

use anyhow::Result;
use axum::{
    extract::{DefaultBodyLimit, Multipart, State},
    http::{header, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Arc, time::Instant};

#[derive(Default)]
struct Sim {
    files: HashMap<String, (f32, u32)>,
    bodies: HashMap<String, axum::body::Bytes>,
    file: String,
    state: &'static str,
    done: f32,
    total: f32,
    layers: u32,
    since: Option<Instant>,
}
type Shared = Arc<Mutex<Sim>>;

impl Sim {
    fn tick(&mut self) {
        if let Some(t) = self.since {
            self.done += t.elapsed().as_secs_f32();
            self.since = Some(Instant::now());
            if self.done >= self.total {
                (self.state, self.since) = ("complete", None);
            }
        }
    }
}

pub async fn start() -> Result<String> {
    let sim: Shared = Arc::new(Mutex::new(Sim { state: "standby", ..Default::default() }));
    let app = Router::new()
        .route("/server/jsonrpc", post(rpc))
        .route("/server/files/upload", post(upload))
        .route("/server/files/gcodes/{name}", get(read))
        .route("/webcam/snapshot.jpg", get(camera))
        .layer(DefaultBodyLimit::max(1 << 30))
        .with_state(sim);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", l.local_addr()?);
    tokio::spawn(async move { axum::serve(l, app).await });
    Ok(url)
}

async fn upload(State(s): State<Shared>, mut form: Multipart) -> impl IntoResponse {
    while let Ok(Some(f)) = form.next_field().await {
        if f.name() == Some("file") {
            let name = f.file_name().unwrap_or("x.gcode").to_string();
            let Ok(body) = f.bytes().await else { return (StatusCode::BAD_REQUEST, Json(json!({}))) };
            let text = String::from_utf8_lossy(&body);
            let number = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.trim().split(' ').next()?.parse::<f32>().ok());
            let minutes = number("M73 P0 R").unwrap_or(10.0);
            let layers = number("; total layer number:").unwrap_or(100.0) as u32;
            let mut s = s.lock();
            s.files.insert(name.clone(), (minutes.max(15.0), layers));
            // Only the newest: these can be hundreds of megabytes.
            s.bodies = [(name.clone(), body.clone())].into();
            return (StatusCode::CREATED, Json(json!({ "item": { "path": name, "root": "gcodes" }, "action": "create_file" })));
        }
    }
    (StatusCode::BAD_REQUEST, Json(json!({})))
}

async fn read(State(s): State<Shared>, axum::extract::Path(name): axum::extract::Path<String>) -> impl IntoResponse {
    s.lock().bodies.get(&name).cloned().ok_or(StatusCode::NOT_FOUND)
}

async fn rpc(State(s): State<Shared>, Json(q): Json<Value>) -> Json<Value> {
    let mut s = s.lock();
    s.tick();
    let fail = |m: &str| json!({ "error": { "code": 400, "message": m } });
    let ok = |r: Value| json!({ "result": r });
    let mut a = match q["method"].as_str().unwrap_or("") {
        "printer.info" => ok(json!({ "hostname": "Virtual U1", "state": "ready" })),
        "printer.gcode.script" | "camera.start_monitor" => ok(json!("ok")),
        "printer.print.start" => {
            let name = q["params"]["filename"].as_str().unwrap_or("").to_string();
            match s.files.get(&name).copied() {
                _ if matches!(s.state, "printing" | "paused") => fail("already printing"),
                None => fail("no such file"),
                Some((seconds, layers)) => {
                    (s.file, s.state, s.done, s.total, s.layers, s.since) = (name, "printing", 0.0, seconds, layers, Some(Instant::now()));
                    ok(json!("ok"))
                }
            }
        }
        "printer.print.pause" if s.state == "printing" => {
            (s.state, s.since) = ("paused", None);
            ok(json!("ok"))
        }
        "printer.print.resume" if s.state == "paused" => {
            (s.state, s.since) = ("printing", Some(Instant::now()));
            ok(json!("ok"))
        }
        "printer.print.cancel" if matches!(s.state, "printing" | "paused") => {
            (s.state, s.since) = ("cancelled", None);
            ok(json!("ok"))
        }
        "printer.objects.query" => {
            let p = if s.total > 0.0 { (s.done / s.total).min(1.0) } else { 0.0 };
            let hot = matches!(s.state, "printing" | "paused");
            let t = if hot { 220.0 } else { 26.0 };
            ok(json!({ "status": {
                "print_stats": { "state": s.state, "filename": s.file, "print_duration": s.done * 60.0, "message": "", "info": { "current_layer": (p * s.layers as f32) as u32, "total_layer": s.layers } },
                "virtual_sdcard": { "progress": p },
                "extruder": { "temperature": t, "target": if hot { 220.0 } else { 0.0 } },
                "extruder1": { "temperature": 25.0, "target": 0.0 }, "extruder2": { "temperature": 25.0, "target": 0.0 }, "extruder3": { "temperature": 25.0, "target": 0.0 },
                "heater_bed": { "temperature": if hot { 60.0 } else { 24.0 }, "target": if hot { 60.0 } else { 0.0 } },
                "webhooks": { "state": "ready" },
                "print_task_config": { "filament_type": ["PLA", "PLA", "PETG", "TPU"], "filament_vendor": ["Snapmaker", "Polymaker", "Generic", "Generic"], "filament_color_rgba": ["2F6FDEFF", "F1EFEAFF", "1E1F22FF", "E4572EFF"], "filament_exist": [true, true, true, true] },
            } }))
        }
        _ => fail("not possible right now"),
    };
    a["jsonrpc"] = json!("2.0");
    a["id"] = q["id"].clone();
    Json(a)
}

/// A drawing of the plate, with the print still on it until the next one starts.
async fn camera(State(s): State<Shared>) -> impl IntoResponse {
    let mut s = s.lock();
    s.tick();
    let high = if s.total > 0.0 { 190.0 * (s.done / s.total).min(1.0) } else { 0.0 };
    let part = if high > 0.0 { format!(r##"<path d="M520 {t}h240v{high}h-240z" fill="#2f6fde"/><path d="M520 {t}l50-34h240l-50 34z" fill="#5b8fe8"/><path d="M760 {t}l50-34v{high}l-50 34z" fill="#2557b3"/>"##, t = 520.0 - high) } else { String::new() };
    let lines: String = (1..12).map(|i| format!("M{} 400L{} 640", 330 + i * 52, 140 + i * 84)).collect();
    ([(header::CONTENT_TYPE, "image/svg+xml")], format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1280 720"><path fill="#15181b" d="M0 0h1280v720H0z"/><path fill="#22272b" d="M150 60h980l80 420H70z"/><path fill="#3a4147" d="M330 400h624l194 240H140z"/><path d="{lines}M286 455h712M231 523h828" stroke="#566068" stroke-width="2" fill="none"/>{part}</svg>"##))
}
