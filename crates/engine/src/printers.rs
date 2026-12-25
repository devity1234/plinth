//! One set of actions for every kind of printer link.

use crate::{model::*, store::*};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

/// Sends one Moonraker call, over the network or through the Snapmaker cloud. Both speak the same JSON-RPC.
async fn rpc(app: &App, link: &Link, method: &str, params: Value) -> Result<Value> {
    if let Link::Cloud { serial, .. } = link {
        return app.cloud.rpc(app, serial, method, params).await;
    }
    let (url, key) = base(app, link).await?;
    let mut r = app.http.post(format!("{url}/server/jsonrpc")).timeout(Duration::from_secs(10));
    if !key.is_empty() {
        r = r.header("X-Api-Key", key);
    }
    let resp = r.json(&json!({ "jsonrpc": "2.0", "method": method, "params": params, "id": 1 })).send().await.context("The printer did not answer")?;
    if resp.status() == 401 || resp.status() == 403 {
        bail!("The printer refused the connection. Turn on LAN mode on its screen, or add its API key.");
    }
    let v: Value = resp.error_for_status()?.json().await.context("The printer's answer made no sense")?;
    if let Some(e) = v.get("error") {
        bail!("The printer said: {}", e["message"].as_str().unwrap_or("no"));
    }
    Ok(v["result"].clone())
}

async fn base(app: &App, link: &Link) -> Result<(String, String)> {
    Ok(match link {
        Link::Lan { url, key } => (url.trim_end_matches('/').to_string(), key.clone()),
        Link::Virtual => (app.virtual_url.get_or_try_init(crate::simulator::start).await?.clone(), String::new()),
        _ => bail!("Only available on your own network"),
    })
}

/// Accepts what people type: an address, a name, with or without http:// and a port.
pub fn lan_url(typed: &str) -> Result<String> {
    let t = typed.trim().trim_end_matches('/');
    let t = t.strip_prefix("http://").or(t.strip_prefix("https://")).unwrap_or(t);
    let host = host_of(t)?;
    Ok(if host.contains(':') { format!("http://{host}") } else { format!("http://{host}:7125") })
}

/// Only a name or address: the rest of a typed address must not reach the calls to the printer.
pub fn host_of(typed: &str) -> Result<&str> {
    let host = typed.trim().split('/').next().unwrap_or("");
    if host.is_empty() || host.contains([' ', '@', '?', '#', '\\']) {
        bail!("Type the printer's IP address, for example 192.168.1.50");
    }
    Ok(host)
}

/// Checks that something answers before the printer is saved. Returns its name.
pub async fn probe(app: &App, link: &mut Link) -> Result<String> {
    match link {
        Link::Sm2 { host, token } => {
            let host2 = host.clone();
            let v = sm2_connect(app, &host2, token).await?;
            Ok(v["readonly"].as_bool().map(|_| "Snapmaker 2.0".into()).unwrap_or("Snapmaker 2.0".to_string()))
        }
        _ => {
            let info = rpc(app, link, "printer.info", json!({})).await?;
            // The U1 calls itself "lava" on the network; the name its owner gave it is kept here.
            let own = rpc(app, link, "machine.system_info", json!({})).await.ok().and_then(|v| v["system_info"]["product_info"]["device_name"].as_str().map(String::from));
            Ok(own.or(info["hostname"].as_str().map(String::from)).filter(|s| !s.is_empty()).unwrap_or("Snapmaker U1".into()))
        }
    }
}

pub async fn status(app: &App, link: &Link) -> Result<Live> {
    if let Link::Sm2 { host, token } = link {
        let ask = || app.http.get(format!("http://{host}:8080/api/v1/status")).query(&[("token", token)]).timeout(Duration::from_secs(5)).send();
        let mut r = ask().await?;
        if matches!(r.status().as_u16(), 401 | 403) {
            // It was off or lost the network, and forgot who it talks to. It still knows the key from the first time.
            app.http.post(format!("http://{host}:8080/api/v1/connect")).form(&[("token", token)]).timeout(Duration::from_secs(8)).send().await?;
            r = ask().await?;
        }
        if matches!(r.status().as_u16(), 401 | 403) {
            bail!("The printer no longer knows Plinth. Remove it here, add it again and tap Yes on its screen.");
        }
        return Ok(sm2_live(&r.error_for_status()?.json().await?));
    }
    let want = json!({ "objects": { "print_stats": null, "virtual_sdcard": ["progress"], "display_status": ["progress"], "heater_bed": ["temperature", "target"],
        "extruder": ["temperature", "target"], "extruder1": ["temperature", "target"], "extruder2": ["temperature", "target"], "extruder3": ["temperature", "target"], "webhooks": ["state", "state_message"],
        "print_task_config": ["filament_type", "filament_vendor", "filament_color_rgba", "filament_exist"] } });
    let r = rpc(app, link, "printer.objects.query", want).await?;
    Ok(klipper_live(&r["status"]))
}

fn klipper_live(s: &Value) -> Live {
    let f = |v: &Value| v.as_f64().unwrap_or(0.0) as f32;
    let ps = &s["print_stats"];
    let ready = s["webhooks"]["state"].as_str().unwrap_or("ready");
    let state = match (ready, ps["state"].as_str().unwrap_or("standby")) {
        ("shutdown" | "error", _) => "error",
        ("startup", _) => "offline",
        (_, "printing") => "printing",
        (_, "paused") => "paused",
        (_, "complete") => "done",
        (_, "cancelled") => "cancelled",
        (_, "error") => "error",
        _ => "idle",
    };
    let message = if state == "error" { [&ps["message"], &s["webhooks"]["state_message"]].iter().find_map(|m| m.as_str().filter(|m| !m.is_empty())).unwrap_or("The printer reports a problem").to_string() } else { String::new() };
    let layer = |k: &str| ps["info"][k].as_u64().map(|x| x as u32);
    Live {
        state: state.into(),
        message,
        file: ps["filename"].as_str().unwrap_or("").into(),
        progress: if state == "done" { 1.0 } else { f(&s["virtual_sdcard"]["progress"]).max(f(&s["display_status"]["progress"])).clamp(0.0, 1.0) },
        elapsed: ps["print_duration"].as_f64().unwrap_or(0.0) as u32,
        layer: layer("current_layer"),
        layers: layer("total_layer"),
        // Whole degrees: the last digits never rest, and nobody reads them.
        nozzles: ["extruder", "extruder1", "extruder2", "extruder3"].iter().filter(|k| s[**k].is_object()).map(|k| [f(&s[*k]["temperature"]).round(), f(&s[*k]["target"])]).collect(),
        bed: s["heater_bed"].is_object().then(|| [f(&s["heater_bed"]["temperature"]).round(), f(&s["heater_bed"]["target"])]),
        filaments: filaments(&s["print_task_config"]),
    }
}

fn filaments(c: &Value) -> Vec<Filament> {
    let text = |k: &str, i: usize| c[k][i].as_str().unwrap_or("").to_string();
    (0..c["filament_type"].as_array().map_or(0, |a| a.len().min(4)))
        .map(|i| Filament {
            material: text("filament_type", i),
            brand: text("filament_vendor", i),
            colour: format!("#{}", text("filament_color_rgba", i).get(..6).unwrap_or("9AA0A6")),
            loaded: c["filament_exist"][i].as_bool().unwrap_or(true),
        })
        .collect()
}

/// Whether a toolhead holds the plastic a print was sliced for: “PETG” fits “Snapmaker PETG-CF @U1”.
fn holds(f: &Filament, material: &str) -> bool {
    let base = f.material.to_uppercase();
    let base = base.split([' ', '-']).next().unwrap_or("");
    // Support material is called after the plastic it is for, and falls apart as a print of its own.
    let support = |s: &str| s.to_uppercase().contains("SUPPORT");
    if support(&f.material) != support(material) {
        return false;
    }
    f.loaded && !base.is_empty() && material.split('@').next().unwrap_or("").to_uppercase().split([' ', '-']).any(|w| w == base)
}

/// What a print can be made of: the spools in the printer it goes to, or else in the first one of that kind.
/// Remembered while the printer is off, and empty when nobody knows.
pub fn spools(app: &App, printer: Option<&str>, machine: &str) -> Vec<Filament> {
    let all = app.saved.lock().printers.clone();
    let Some(p) = all.iter().find(|p| Some(p.id.as_str()) == printer).or(all.iter().find(|p| p.machine == machine)) else { return vec![] };
    let now = app.live.lock().get(&p.id).map(|l| l.filaments.clone()).filter(|f| !f.is_empty());
    now.unwrap_or(p.spools.clone()).into_iter().filter(|f| f.loaded && !f.material.trim().is_empty()).collect()
}

/// The loaded colours of one plastic.
pub fn colours(spools: &[Filament], material: &str) -> Vec<String> {
    spools.iter().filter(|f| holds(f, material)).map(|f| f.colour.to_uppercase()).collect()
}
pub fn closest(list: &[String], colour: &str) -> Option<String> {
    list.iter().min_by_key(|c| far(c, colour)).cloned()
}

/// Keeps a design to what is in the printer: its plastic where Plinth picks that, and always its colour.
pub fn use_loaded(p: &crate::slicer::Profiles, o: &mut SliceOptions, spools: &[Filament]) {
    let fits = colours(spools, &o.material);
    // A colour the person picked decides which of the loaded plastics it is.
    let picked = spools.iter().find(|f| !o.auto_colour && f.colour.eq_ignore_ascii_case(&o.colour) && !fits.contains(&f.colour.to_uppercase()));
    if o.auto_material && (fits.is_empty() || picked.is_some()) {
        if let Some(f) = picked.or(spools.first()) {
            crate::slicer::use_plastic(p, o, &f.material);
        }
    }
    if let Some(c) = closest(&colours(spools, &o.material), &o.colour) {
        o.colour = c;
    }
}

/// The toolhead a print should use: the loaded one with the right plastic and the closest colour. The one the
/// person chose for this printer decides between equals, and where nothing fits.
pub fn toolhead(p: &Printer, live: &Live, o: &SliceOptions) -> u8 {
    if !p.machine.contains("U1") {
        return p.tool;
    }
    let fits = live.filaments.iter().enumerate().filter(|(_, f)| holds(f, &o.material));
    fits.min_by_key(|(i, f)| (far(&f.colour, &o.colour), *i != p.tool as usize)).map_or(p.tool, |(i, _)| i as u8)
}

/// One toolhead per colour of a print, its own colour first. Every one has to hold the same plastic.
pub fn toolheads(p: &Printer, live: &Live, o: &SliceOptions, paint: &[String]) -> Result<Vec<u8>> {
    let mut used = vec![toolhead(p, live, o)];
    for c in paint {
        let free = |i: usize| !used.contains(&(i as u8));
        let next = if live.filaments.is_empty() {
            // The printer does not say what it holds, so the next one it is.
            (0..4).find(|i| free(*i))
        } else {
            let fits = live.filaments.iter().enumerate().filter(|(i, f)| free(*i) && holds(f, &o.material));
            fits.min_by_key(|(_, f)| far(&f.colour, c)).map(|(i, _)| i)
        };
        let Some(i) = next else {
            bail!("This print has {} colours, but only {} of your toolheads {} its plastic loaded. Load another one, or take some paint off.", paint.len() + 1, used.len(), if used.len() == 1 { "has" } else { "have" });
        };
        used.push(i as u8);
    }
    Ok(used)
}

/// How different two colours look, roughly.
fn far(a: &str, b: &str) -> u32 {
    let (a, b) = (crate::render::parse_hex(a), crate::render::parse_hex(b));
    (0..3).map(|i| a[i].abs_diff(b[i]) as u32).sum()
}

/// Printing PLA settings into PETG ruins the print at best, so a known mismatch stops the job.
pub fn wrong_filament(p: &Printer, live: &Live, material: &str) -> Option<String> {
    let f = live.filaments.get(p.tool as usize)?;
    let n = p.tool + 1;
    if !f.loaded {
        return Some(format!("Toolhead {n} has no filament loaded"));
    }
    (!f.material.trim().is_empty() && !holds(f, material)).then(|| format!("Toolhead {n} holds {}, but this was sliced for {}. Pick another toolhead or slice it again.", f.material, material.split('@').next().unwrap_or("").trim()))
}

/// Reads a printer file back, to show a print that was started somewhere else. Changes nothing on the printer.
pub async fn download(app: &App, link: &Link, name: &str) -> Result<Vec<u8>> {
    if !matches!(link, Link::Lan { .. } | Link::Virtual) {
        bail!("Only a printer on your network can show the print of another app");
    }
    let (url, key) = base(app, link).await?;
    let mut at = reqwest::Url::parse(&url)?;
    at.path_segments_mut().map_err(|_| anyhow::anyhow!("bad printer address"))?.extend(["server", "files", "gcodes"]).extend(name.split('/'));
    let mut r = app.http.get(at).timeout(Duration::from_secs(300));
    if !key.is_empty() {
        r = r.header("X-Api-Key", key);
    }
    let mut r = r.send().await.context("The printer did not answer")?;
    if !r.status().is_success() {
        bail!("The printer did not hand over the file ({})", r.status());
    }
    // Counted as it arrives, because not every printer says beforehand how much it is.
    let mut all = vec![];
    while let Some(part) = r.chunk().await? {
        all.extend_from_slice(&part);
        if all.len() > 600 << 20 {
            bail!("That print is too large to show");
        }
    }
    Ok(all)
}

/// Puts the file on the printer. `sent` reports 0 to 1.
pub async fn upload(app: &App, link: &Link, file: &Path, name: &str, sent: impl Fn(f32) + Send + Sync + 'static) -> Result<String> {
    match link {
        Link::Cloud { serial, device } => app.cloud.send_file(app, serial, device, file, name, sent).await,
        Link::Sm2 { host, token } => {
            let form = reqwest::multipart::Form::new().text("token", token.clone()).text("type", "3DP").part("file", body(file, name, sent).await?);
            let r = app.http.post(format!("http://{host}:8080/api/v1/prepare_print")).multipart(form).timeout(Duration::from_secs(1800)).send().await?;
            if !r.status().is_success() {
                bail!("The printer refused the file ({})", r.status());
            }
            Ok(name.into())
        }
        _ => {
            let (url, key) = base(app, link).await?;
            let form = reqwest::multipart::Form::new().text("root", "gcodes").text("print", "false").part("file", body(file, name, sent).await?);
            let mut r = app.http.post(format!("{url}/server/files/upload")).multipart(form).timeout(Duration::from_secs(1800));
            if !key.is_empty() {
                r = r.header("X-Api-Key", key);
            }
            let r = r.send().await.context("The file did not reach the printer")?;
            if !r.status().is_success() {
                bail!("The printer refused the file ({})", r.status());
            }
            let v: Value = r.json().await?;
            Ok(v["item"]["path"].as_str().unwrap_or(name).to_string())
        }
    }
}

async fn body(file: &Path, name: &str, sent: impl Fn(f32) + Send + Sync + 'static) -> Result<reqwest::multipart::Part> {
    use futures_util::StreamExt;
    let f = tokio::fs::File::open(file).await?;
    let size = f.metadata().await?.len();
    let mut done = 0u64;
    let stream = tokio_util::io::ReaderStream::with_capacity(f, 256 * 1024).inspect(move |c| {
        if let Ok(c) = c {
            done += c.len() as u64;
            sent(done as f32 / size.max(1) as f32);
        }
    });
    Ok(reqwest::multipart::Part::stream_with_length(reqwest::Body::wrap_stream(stream), size).file_name(name.to_string()).mime_str("application/octet-stream")?)
}

/// The file is sliced for filament 1 and up; the U1 maps each to the toolhead that really holds it.
fn mapping(tools: &[u8]) -> String {
    let tools: Vec<u8> = tools.iter().map(|t| (*t).min(3)).collect();
    let mut s: String = tools.iter().enumerate().map(|(i, t)| format!("SET_PRINT_EXTRUDER_MAP CONFIG_EXTRUDER={i} MAP_EXTRUDER={t}\n")).collect();
    s += &format!("SET_PRINT_USED_EXTRUDERS EXTRUDERS={}", tools.iter().map(u8::to_string).collect::<Vec<_>>().join(","));
    s
}

pub async fn start(app: &App, p: &Printer, file: &str, tools: &[u8]) -> Result<()> {
    if let Link::Sm2 { host, token } = &p.link {
        return sm2_post(app, host, token, "start_print").await;
    }
    let u1 = p.machine.contains("U1");
    if u1 {
        rpc(app, &p.link, "printer.gcode.script", json!({ "script": mapping(tools) })).await?;
    }
    rpc(app, &p.link, "printer.print.start", json!({ "filename": file })).await?;
    Ok(())
}

pub async fn action(app: &App, p: &Printer, what: &str) -> Result<()> {
    if !["pause", "resume", "cancel"].contains(&what) {
        bail!("Unknown action");
    }
    if let Link::Sm2 { host, token } = &p.link {
        return sm2_post(app, host, token, match what { "pause" => "pause_print", "resume" => "resume_print", _ => "stop_print" }).await;
    }
    rpc(app, &p.link, &format!("printer.print.{what}"), json!({})).await.map(|_| ())
}

/// A picture from inside the printer, and what kind of picture it is.
pub async fn camera(app: &App, link: &Link) -> Result<(String, Vec<u8>)> {
    match link {
        Link::Cloud { .. } => bail!("The camera only works on your own network. Add this printer there too."),
        Link::Sm2 { .. } => bail!("This printer has no camera that Plinth can see"),
        _ => {}
    }
    let (url, key) = base(app, link).await?;
    // The stock U1 only refreshes its picture for a while after being asked to.
    if let Err(e) = rpc(app, link, "camera.start_monitor", json!({ "domain": "lan", "interval": 0 })).await {
        // One without this call may still have a picture. One that is off has none, and asking on would take long.
        if e.downcast_ref::<reqwest::Error>().is_some_and(|e| e.is_connect() || e.is_timeout()) {
            bail!("The printer does not answer");
        }
    }
    for path in ["/webcam/snapshot.jpg", "/server/files/camera/monitor.jpg"] {
        let r = app.http.get(format!("{url}{path}")).header("X-Api-Key", &key).timeout(Duration::from_secs(5)).send().await;
        if let Ok(r) = r {
            let kind = r.headers().get("content-type").and_then(|c| c.to_str().ok()).unwrap_or("").to_string();
            if r.status().is_success() && kind.starts_with("image/") {
                return Ok((kind, r.bytes().await?.to_vec()));
            }
        }
    }
    bail!("This printer has no camera picture")
}

// ---------------------------------------------------------------- Snapmaker 2.0

/// Asks for access and waits for the tap on the touchscreen.
async fn sm2_connect(app: &App, host: &str, token: &mut String) -> Result<Value> {
    let url = format!("http://{host}:8080/api/v1");
    let r = app.http.post(format!("{url}/connect")).form(&[("token", token.as_str())]).timeout(Duration::from_secs(8)).send().await.context("No Snapmaker 2.0 answered at that address")?;
    let r = if r.status() == 403 && !token.is_empty() { app.http.post(format!("{url}/connect")).form(&[("token", "")]).timeout(Duration::from_secs(8)).send().await? } else { r };
    let v: Value = r.error_for_status()?.json().await?;
    *token = v["token"].as_str().context("The printer gave no access token")?.to_string();
    for _ in 0..45 {
        let s = app.http.get(format!("{url}/status")).query(&[("token", token.as_str())]).timeout(Duration::from_secs(5)).send().await?;
        match s.status().as_u16() {
            200 => return Ok(v),
            204 => tokio::time::sleep(Duration::from_secs(2)).await,
            _ => bail!("Access was refused on the printer's screen"),
        }
    }
    bail!("Nobody tapped Yes on the printer's screen in time")
}

async fn sm2_post(app: &App, host: &str, token: &str, what: &str) -> Result<()> {
    let r = app.http.post(format!("http://{host}:8080/api/v1/{what}")).form(&[("token", token)]).timeout(Duration::from_secs(10)).send().await.context("The printer did not answer")?;
    if !r.status().is_success() {
        bail!("The printer refused ({})", r.status());
    }
    Ok(())
}

fn sm2_live(v: &Value) -> Live {
    let f = |k: &str| v[k].as_f64().unwrap_or(0.0) as f32;
    let state = match v["status"].as_str().unwrap_or("").to_uppercase().as_str() {
        "RUNNING" => "printing",
        "PAUSED" => "paused",
        _ => "idle",
    };
    let nozzle = |a: &str, b: &str| v[a].is_number().then(|| [f(a), f(b)]);
    Live {
        state: state.into(),
        file: v["fileName"].as_str().unwrap_or("").into(),
        progress: f("progress").clamp(0.0, 1.0),
        elapsed: v["elapsedTime"].as_u64().unwrap_or(0) as u32,
        nozzles: [nozzle("nozzleTemperature", "nozzleTargetTemperature"), nozzle("nozzleTemperature1", "nozzleTargetTemperature1"), nozzle("nozzleTemperature2", "nozzleTargetTemperature2")].into_iter().flatten().collect(),
        bed: nozzle("heatedBedTemperature", "heatedBedTargetTemperature"),
        ..Default::default()
    }
}

// ---------------------------------------------------------------- finding printers

/// Listens for the U1's network announcement and calls out to Snapmaker 2.0 machines, for four seconds.
pub async fn discover() -> Vec<Value> {
    let (a, b, c) = tokio::join!(discover_u1(), discover_sm2(), knock());
    let mut all: Vec<Value> = vec![];
    // The direct look knows the owner's name for the printer, so it goes first.
    for v in c.into_iter().chain(a).chain(b) {
        if !all.iter().any(|x| x["address"] == v["address"]) {
            all.push(v);
        }
    }
    all
}

/// Many routers drop the announcements printers send, so also ask each address on this network directly.
async fn knock() -> Vec<Value> {
    let Ok(std::net::IpAddr::V4(me)) = local_ip_address::local_ip() else { return vec![] };
    let [a, b, c, d] = me.octets();
    let Ok(http) = reqwest::Client::builder().connect_timeout(Duration::from_millis(900)).timeout(Duration::from_secs(3)).build() else { return vec![] };
    let asks = (1..255u8).filter(|x| *x != d).map(|x| {
        let http = http.clone();
        async move {
            let ip = format!("{a}.{b}.{c}.{x}");
            let v: Value = http.get(format!("http://{ip}:7125/machine/system_info")).send().await.ok()?.json().await.ok()?;
            let info = &v["result"]["system_info"];
            info.is_object().then(|| json!({ "kind": "lan", "address": ip, "name": info["product_info"]["device_name"].as_str().unwrap_or("Klipper printer"), "model": info["product_info"]["machine_type"].as_str().unwrap_or("") }))
        }
    });
    futures_util::future::join_all(asks).await.into_iter().flatten().collect()
}

async fn discover_u1() -> Vec<Value> {
    let found = tokio::task::spawn_blocking(|| {
        let mut out: Vec<Value> = vec![];
        let Ok(d) = mdns_sd::ServiceDaemon::new() else { return out };
        let (Ok(a), Ok(b)) = (d.browse("_snapmaker._tcp.local."), d.browse("_moonraker._tcp.local.")) else { return out };
        let end = std::time::Instant::now() + Duration::from_secs(4);
        while std::time::Instant::now() < end {
            for rx in [&a, &b] {
                while let Ok(e) = rx.recv_timeout(Duration::from_millis(100)) {
                    if let mdns_sd::ServiceEvent::ServiceResolved(i) = e {
                        let text = |k: &str| i.get_property_val_str(k).unwrap_or("").to_string();
                        let ip = Some(text("ip")).filter(|s| !s.is_empty()).or_else(|| i.get_addresses_v4().iter().next().map(|a| a.to_string()));
                        if let Some(ip) = ip {
                            let name = [text("device_name"), i.get_hostname().trim_end_matches(".local.").to_string()].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
                            if !out.iter().any(|o| o["address"] == ip) {
                                out.push(json!({ "kind": "lan", "address": ip, "name": name, "model": text("machine_type") }));
                            }
                        }
                    }
                }
            }
        }
        let _ = d.shutdown();
        out
    });
    found.await.unwrap_or_default()
}

async fn discover_sm2() -> Vec<Value> {
    let mut out = vec![];
    let Ok(s) = tokio::net::UdpSocket::bind("0.0.0.0:0").await else { return out };
    let _ = s.set_broadcast(true);
    let _ = s.send_to(b"discover", "255.255.255.255:20054").await;
    let mut buf = [0u8; 1500];
    let end = tokio::time::Instant::now() + Duration::from_secs(4);
    while let Ok(Ok((n, _))) = tokio::time::timeout_at(end, s.recv_from(&mut buf)).await {
        if let Some(v) = parse_sm2(&String::from_utf8_lossy(&buf[..n])) {
            out.push(v);
        }
    }
    out
}

/// "Snapmaker A350@192.168.1.20|model:Snapmaker 2 Model A350|status:IDLE"
fn parse_sm2(s: &str) -> Option<Value> {
    let (id, rest) = s.split_once('|')?;
    let (name, ip) = id.rsplit_once('@')?;
    ip.parse::<std::net::Ipv4Addr>().ok()?;
    let model = rest.split('|').find_map(|p| p.strip_prefix("model:")).unwrap_or("");
    // J1 and Artisan speak another protocol that Plinth does not.
    let kind = if s.contains("SACP:1") { "unsupported" } else { "sm2" };
    Some(json!({ "kind": kind, "address": ip, "name": name, "model": model }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_people_type() {
        assert_eq!(lan_url(" 192.168.1.50 ").unwrap(), "http://192.168.1.50:7125");
        assert_eq!(lan_url("http://u1.local:80/").unwrap(), "http://u1.local:80");
        assert!(lan_url("my printer").is_err());
        assert!(lan_url("a@evil").is_err());
    }

    #[test]
    fn reads_discovery_answers() {
        let v = parse_sm2("Snapmaker A350@192.168.1.20|model:Snapmaker 2 Model A350|status:IDLE").unwrap();
        assert_eq!((v["kind"].as_str(), v["address"].as_str()), (Some("sm2"), Some("192.168.1.20")));
        assert_eq!(parse_sm2("J1@10.0.0.2|model:Snapmaker J1|SACP:1").unwrap()["kind"], "unsupported");
        assert!(parse_sm2("hello").is_none());
    }

    #[test]
    fn a_shut_down_printer_is_an_error_even_if_it_says_printing() {
        let l = klipper_live(&json!({ "webhooks": { "state": "shutdown", "state_message": "Lost heater" }, "print_stats": { "state": "printing" } }));
        assert_eq!((l.state.as_str(), l.message.as_str()), ("error", "Lost heater"));
    }

    #[test]
    fn stops_the_wrong_plastic() {
        // Values as a real U1 reports them.
        let l = klipper_live(&json!({ "print_task_config": { "filament_type": ["PETG", "PLA"], "filament_vendor": ["Generic", "Polymaker"], "filament_color_rgba": ["000000FF", "6F4C2FFF"], "filament_exist": [true, false] } }));
        assert_eq!(l.filaments[1].colour, "#6F4C2F");
        let mut p = Printer { id: "a".into(), name: "a".into(), link: Link::Virtual, machine: "Snapmaker U1 (0.4 nozzle)".into(), tool: 0, plate_clear: true, clear_for: None, spools: vec![] };
        assert!(wrong_filament(&p, &l, "Snapmaker PLA SnapSpeed @U1").unwrap().contains("holds PETG"));
        assert!(wrong_filament(&p, &l, "Generic PETG-CF @U1").is_none());
        assert!(wrong_filament(&p, &l, "Snapmaker PETG Support @U1").is_some());
        p.tool = 1;
        assert!(wrong_filament(&p, &l, "Snapmaker PLA @U1").unwrap().contains("no filament"));
        p.tool = 3;
        assert!(wrong_filament(&p, &l, "Snapmaker PLA @U1").is_none());
    }

    #[test]
    fn finds_the_toolhead_with_the_right_plastic_and_colour() {
        let l = klipper_live(&json!({ "print_task_config": { "filament_type": ["PLA", "TPU", "PLA", "PLA"], "filament_vendor": ["", "", "", ""], "filament_color_rgba": ["000000FF", "FF0000FF", "E03020FF", "FF0000FF"], "filament_exist": [true, true, true, false] } }));
        let p = Printer { id: "a".into(), name: "a".into(), link: Link::Virtual, machine: "Snapmaker U1 (0.4 nozzle)".into(), tool: 0, plate_clear: true, clear_for: None, spools: vec![] };
        let o = |material: &str, colour: &str, auto_material| SliceOptions { material: material.into(), colour: colour.into(), auto_material, ..Settings::default().defaults };
        // Red PLA: not the red TPU, and not the empty toolhead.
        assert_eq!(toolhead(&p, &l, &o("Snapmaker PLA Basic @U1", "#FF0000", true)), 2);
        assert_eq!(toolhead(&p, &l, &o("Generic TPU @U1", "#000000", true)), 1);
        // A painted print needs a toolhead each: the closest colour first, never one twice.
        let both = o("Snapmaker PLA Basic @U1", "#FF0000", true);
        assert_eq!(toolheads(&p, &l, &both, &["#FF0000".into()]).unwrap(), [2, 0]);
        assert!(toolheads(&p, &l, &both, &["#FF0000".into(), "#00FF00".into()]).unwrap_err().to_string().contains("only 2 of your toolheads have"));
        assert_eq!(toolheads(&p, &Live::default(), &both, &["#FF0000".into()]).unwrap(), [0, 1]);
        assert_eq!(mapping(&[2, 0]), "SET_PRINT_EXTRUDER_MAP CONFIG_EXTRUDER=0 MAP_EXTRUDER=2\nSET_PRINT_EXTRUDER_MAP CONFIG_EXTRUDER=1 MAP_EXTRUDER=0\nSET_PRINT_USED_EXTRUDERS EXTRUDERS=2,0");
        // Nothing fits: the toolhead they set stays, and the plastic check decides.
        assert_eq!(toolhead(&p, &l, &o("Generic PETG @U1", "#FF0000", true)), 0);
        // A colour is always a loaded one, so it decides even when the person chose the plastic.
        assert_eq!(toolhead(&p, &l, &o("Snapmaker PLA Basic @U1", "#FF0000", false)), 2);
        assert_eq!(colours(&l.filaments, "Snapmaker PLA Basic @U1"), ["#000000", "#E03020"]);
        assert_eq!(closest(&colours(&l.filaments, "Generic PLA @U1"), "#FF8800").as_deref(), Some("#E03020"));
        assert_eq!(closest(&colours(&l.filaments, "Generic PETG @U1"), "#FF8800"), None);
    }
}
