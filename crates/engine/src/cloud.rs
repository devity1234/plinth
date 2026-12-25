//! Snapmaker account and cloud printing for the U1.
//!
//! Snapmaker publishes no cloud API. This follows what its own apps do: an OAuth sign-in at id.snapmaker.com, a
//! personal certificate for the account's message broker, and Moonraker's JSON-RPC over that broker. Files go to the
//! account's storage and the printer fetches them itself. Snapmaker can change any of this at any time.

use crate::store::{write_atomic, App};
use anyhow::{bail, Context, Result};
use base64::Engine as _;
use parking_lot::Mutex;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS, TlsConfiguration, Transport};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::oneshot;

const GLOBAL: &str = "https://id.snapmaker.com/api";
const CHINA: &str = "https://api.snapmaker.cn/api";
/// Public root that Amazon's message brokers chain to.
const AMAZON_ROOT: &str = include_str!("../runtime/amazon-root-ca1.pem");

#[derive(Clone, Serialize, Deserialize)]
struct Tokens {
    china: bool,
    email: String,
    access: String,
    refresh: String,
    expires: i64,
}

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;
struct Broker {
    client: AsyncClient,
    waiting: Waiting,
    /// The printers it listens to. One connection serves them all: Snapmaker gives an account a single login,
    /// and a second connection with it would throw out the first.
    serials: Vec<String>,
    heard: Arc<tokio::sync::Notify>,
    /// Calls in a row that nobody answered.
    silent: u32,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Broker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub struct Account {
    path: PathBuf,
    tokens: Mutex<Option<Tokens>>,
    refreshing: tokio::sync::Mutex<()>,
    broker: tokio::sync::Mutex<Option<Broker>>,
    ids: AtomicU64,
}

impl Account {
    pub fn load(path: PathBuf) -> Account {
        let tokens = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok());
        Account { path, tokens: Mutex::new(tokens), refreshing: Default::default(), broker: Default::default(), ids: AtomicU64::new(rand::random::<u32>() as u64) }
    }

    pub fn email(&self) -> Option<String> {
        self.tokens.lock().as_ref().map(|t| t.email.clone())
    }

    fn keep(&self, t: Option<Tokens>) -> Result<()> {
        match &t {
            Some(t) => {
                write_atomic(&self.path, &serde_json::to_vec(t)?)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600))?;
                }
            }
            None => {
                let _ = std::fs::remove_file(&self.path);
            }
        }
        *self.tokens.lock() = t;
        Ok(())
    }

    pub async fn sign_out(&self) -> Result<()> {
        *self.broker.lock().await = None;
        self.keep(None)
    }

    pub async fn send_code(&self, app: &App, email: &str, china: bool) -> Result<()> {
        call(app, china, None, "/common/accounts/sendVerificationCode", Some(json!({ "account": email, "action": "oauth" }))).await.map(|_| ())
    }

    pub async fn sign_in(&self, app: &App, email: &str, code: &str, china: bool) -> Result<()> {
        let form = [("grant_type", "urn:ietf:params:oauth:grant-type:email"), ("email", email), ("code", code), ("scope", "profile openid")];
        let t = token(app, china, email, &form).await?;
        *self.broker.lock().await = None;
        self.keep(Some(t))
    }

    /// A usable access token, renewed shortly before it runs out.
    async fn access(&self, app: &App) -> Result<(String, bool)> {
        let _one = self.refreshing.lock().await;
        let t = self.tokens.lock().clone().context("Sign in to your Snapmaker account first")?;
        if t.expires - 120 > chrono::Utc::now().timestamp() {
            return Ok((t.access, t.china));
        }
        let new = token(app, t.china, &t.email, &[("grant_type", "refresh_token"), ("refresh_token", &t.refresh)]).await.context("Your Snapmaker sign-in ran out. Sign in again")?;
        let out = (new.access.clone(), new.china);
        self.keep(Some(new))?;
        Ok(out)
    }

    async fn api(&self, app: &App, path: &str, body: Option<Value>) -> Result<Value> {
        let (token, china) = self.access(app).await?;
        call(app, china, Some(&token), path, body).await
    }

    pub async fn devices(&self, app: &App) -> Result<Vec<Value>> {
        let ask = json!({ "name": null, "mac": null, "sn": null, "productName": null, "productCode": null, "pageIndex": null, "pageRows": null });
        let d = self.api(app, "/user/device/list", Some(ask)).await?;
        let rows = d.as_array().or_else(|| d["list"].as_array()).cloned().unwrap_or_default();
        let pick = |d: &Value, keys: &[&str]| keys.iter().find_map(|k| d[*k].as_str().filter(|s| !s.is_empty()).map(String::from).or_else(|| d[*k].as_i64().map(|n| n.to_string()))).unwrap_or_default();
        Ok(rows
            .iter()
            .filter(|d| d["sn"].as_str().is_some_and(|s| !s.is_empty()))
            .map(|d| json!({ "serial": d["sn"], "device": pick(d, &["id", "deviceId"]), "name": pick(d, &["name", "deviceName", "nickname", "sn"]), "model": pick(d, &["productName", "deviceModel", "productCode"]), "online": d["online"] == 1 || d["online"] == true || d["online"] == "1" }))
            .collect())
    }

    // ------------------------------------------------------------ talking to the printer

    async fn connect(&self, app: &App, serial: &str) -> Result<Broker> {
        // The serial goes into topic names, where these characters would widen the subscription.
        if serial.is_empty() || serial.contains(['+', '#', '/']) {
            bail!("That printer has an odd serial number");
        }
        let c = self.api(app, "/user/device/getMqttCert", None).await?;
        let pick = |a: &str, b: &str| c[a].as_str().or(c[b].as_str()).filter(|s| !s.is_empty()).map(String::from).context("Snapmaker sent an incomplete printer login");
        let mut o = MqttOptions::new(pick("clientId", "clientid")?, pick("endpoint", "ip")?, c["port"].as_u64().unwrap_or(8883) as u16);
        o.set_transport(Transport::Tls(TlsConfiguration::Simple {
            ca: AMAZON_ROOT.into(),
            alpn: None,
            client_auth: Some((pick("cert", "secretId")?.into_bytes(), pick("key", "secretKey")?.into_bytes())),
        }));
        open(o, serial).await
    }

    /// One call to the printer. Reconnects once if the broker had dropped the line.
    pub async fn rpc(&self, app: &App, serial: &str, method: &str, params: Value) -> Result<Value> {
        let id = self.ids.fetch_add(1, Ordering::Relaxed) & 0x7fff_ffff;
        let (answer, waiting) = {
            let mut slot = self.broker.lock().await;
            // After sleep or a change of network a dead line still looks open, so silence counts too.
            if slot.as_ref().is_none_or(|b| b.task.is_finished() || b.silent >= 3) {
                *slot = None;
                *slot = Some(self.connect(app, serial).await?);
            }
            let b = slot.as_mut().expect("just connected");
            listen(b, serial).await?;
            (ask(b, serial, id, method, params).await?, b.waiting.clone())
        };
        let r = tokio::time::timeout(Duration::from_secs(15), answer).await;
        if let Some(b) = self.broker.lock().await.as_mut() {
            b.silent = if r.is_ok() { 0 } else { b.silent + 1 };
        }
        if r.is_err() {
            waiting.lock().remove(&id);
        }
        let v = r.context("The printer did not answer through the cloud. Check that it is on and online")?.context("The cloud connection dropped")?;
        if let Some(e) = v.get("error") {
            bail!("The printer said: {}", e["message"].as_str().unwrap_or("no"));
        }
        Ok(v["result"].clone())
    }

    /// Puts the file in the account's storage, then has the printer fetch it.
    pub async fn send_file(&self, app: &App, serial: &str, device: &str, file: &Path, name: &str, sent: impl Fn(f32)) -> Result<String> {
        let bytes = tokio::fs::read(file).await?;
        let size = bytes.len();
        let sum = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&bytes));
        let mut ask = json!({ "fileName": name, "checkSum": sum, "contentType": "application/octet-stream" });
        if !device.is_empty() {
            ask["deviceId"] = json!(device);
        }
        let target = self.api(app, "/user/device/upload/create", Some(ask.clone())).await?;
        let url = target["url"].as_str().filter(|u| u.starts_with("https://")).context("Snapmaker's cloud gave no place to put the file")?;
        sent(0.1);
        let put = app.http.put(url).header("Content-Type", "application/octet-stream").header("x-amz-checksum-sha256", &sum).body(bytes).timeout(Duration::from_secs(1800)).send().await;
        // Errors from here carry the signed address, so only the kind of failure is passed on.
        let ok = put.is_ok_and(|r| r.status().is_success());
        if let Some(id) = target.get("uploadId").filter(|v| !v.is_null()) {
            ask["uploadId"] = id.clone();
        }
        if !ok {
            let _ = self.api(app, "/user/device/upload/cancel", Some(json!({ "uploadId": ask["uploadId"] }))).await;
            bail!("The file did not reach Snapmaker's cloud");
        }
        let done = self.api(app, "/user/device/upload/completed", Some(ask)).await?;
        let place = done["url"].as_str().or(done["filePath"].as_str()).context("Snapmaker's cloud lost the file")?.to_string();
        sent(0.6);
        let saved = stored_name(&place).unwrap_or_else(|| name.to_string());
        let before = self.rpc(app, serial, "server.files.metadata", json!({ "filename": saved })).await.ok();
        let r = self.rpc(app, serial, "server.files.pull", json!({ "url": place, "type": "gcode", "auto_start": false, "size": size })).await?;
        if r["state"].as_str().is_some_and(|s| s != "success") {
            bail!("The printer could not fetch the file from the cloud");
        }
        let (mut idle, started) = (0, std::time::Instant::now());
        while started.elapsed() < Duration::from_secs(900) {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let s = self.rpc(app, serial, "server.files.get_status", json!({})).await.unwrap_or(Value::Null);
            if matches!(s["state"].as_str(), Some("downloading" | "extracting")) {
                idle = 0;
                sent(0.6 + 0.4 * (s["percent"].as_f64().unwrap_or(0.0) as f32 / 100.0));
                continue;
            }
            // Not fetching any more: only a new file of the right size counts as arrived.
            if let Ok(m) = self.rpc(app, serial, "server.files.metadata", json!({ "filename": saved })).await {
                let new = before.as_ref().is_none_or(|b| b["modified"] != m["modified"]);
                if m["size"].as_u64() == Some(size as u64) && new {
                    sent(1.0);
                    return Ok(saved);
                }
            }
            idle += 1;
            if idle > 10 {
                break;
            }
        }
        bail!("The printer did not finish fetching the file from the cloud")
    }
}

/// Adds a printer to the ones this connection hears.
async fn listen(b: &mut Broker, serial: &str) -> Result<()> {
    if b.serials.iter().any(|s| s == serial) {
        return Ok(());
    }
    if serial.is_empty() || serial.contains(['+', '#', '/']) {
        bail!("That printer has an odd serial number");
    }
    // Listening before asking: the answer can be here before the next line is.
    let mut confirmed = std::pin::pin!(b.heard.notified());
    confirmed.as_mut().enable();
    b.client.subscribe(format!("{serial}/response"), QoS::AtMostOnce).await?;
    tokio::time::timeout(Duration::from_secs(15), confirmed).await.context("Snapmaker's cloud did not answer")?;
    b.serials.push(serial.into());
    Ok(())
}

async fn ask(b: &Broker, serial: &str, id: u64, method: &str, params: Value) -> Result<oneshot::Receiver<Value>> {
    let (tx, rx) = oneshot::channel();
    b.waiting.lock().insert(id, tx);
    let msg = json!({ "jsonrpc": "2.0", "method": method, "params": params, "id": id }).to_string();
    b.client.publish(format!("{serial}/request"), QoS::AtMostOnce, false, msg).await?;
    Ok(rx)
}

async fn open(mut o: MqttOptions, serial: &str) -> Result<Broker> {
    o.set_keep_alive(Duration::from_secs(30));
    o.set_max_packet_size(4 << 20, 4 << 20);
    let (client, mut events) = AsyncClient::new(o, 32);
    let topic = format!("{serial}/response");
    client.subscribe(&topic, QoS::AtMostOnce).await?;
    let waiting: Waiting = Default::default();
    // Wait until the subscription is confirmed, or the first answer could be missed.
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            match events.poll().await {
                Ok(Event::Incoming(Packet::SubAck(_))) => return Ok(()),
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("cloud broker: {e}");
                    bail!("Snapmaker's cloud refused the printer connection");
                }
            }
        }
    })
    .await
    .context("Snapmaker's cloud did not answer")??;
    let heard = Arc::new(tokio::sync::Notify::new());
    let (w, h) = (waiting.clone(), heard.clone());
    let task = tokio::spawn(async move {
        // Ends on the first error; the next call opens a fresh connection.
        while let Ok(e) = events.poll().await {
            if let Event::Incoming(Packet::SubAck(_)) = e {
                h.notify_waiters();
            } else if let Event::Incoming(Packet::Publish(p)) = e {
                if let Ok(v) = serde_json::from_slice::<Value>(&p.payload) {
                    if let Some(tx) = v["id"].as_u64().and_then(|id| w.lock().remove(&id)) {
                        let _ = tx.send(v);
                    }
                }
            }
        }
        w.lock().clear();
    });
    Ok(Broker { client, waiting, serials: vec![serial.into()], heard, silent: 0, task })
}

/// The file name at the end of a storage address, if it is a plain one.
fn stored_name(place: &str) -> Option<String> {
    let last = place.split(['?', '#']).next()?.rsplit('/').next()?;
    let mut out = vec![];
    let mut b = last.bytes();
    while let Some(c) = b.next() {
        out.push(if c == b'%' { u8::from_str_radix(std::str::from_utf8(&[b.next()?, b.next()?]).ok()?, 16).ok()? } else { c });
    }
    String::from_utf8(out).ok().filter(|s| !s.is_empty() && !s.starts_with('.') && !s.contains(['/', '\\']))
}

async fn token(app: &App, china: bool, email: &str, form: &[(&str, &str)]) -> Result<Tokens> {
    // The public client id Snapmaker's own apps identify themselves with; it is not a secret of this user.
    let (base, client) = if china { (CHINA, "app-cn") } else { (GLOBAL, "mall-app") };
    let r = app.http.post(format!("{base}/oauth2/token")).basic_auth(client, Some("123456")).form(form).timeout(Duration::from_secs(20)).send().await.context("Snapmaker's sign-in did not answer")?;
    let v: Value = r.json().await.context("Snapmaker's sign-in did not answer properly")?;
    let d = &v["data"];
    let Some(access) = d["access_token"].as_str().filter(|s| !s.is_empty()) else {
        bail!("Snapmaker did not accept that: {}", v["msg"].as_str().or(v["message"].as_str()).unwrap_or("wrong or expired code"));
    };
    let old = form.iter().find(|f| f.0 == "refresh_token").map(|f| f.1);
    Ok(Tokens {
        china,
        email: email.into(),
        access: access.into(),
        refresh: d["refresh_token"].as_str().or(old).context("Snapmaker sent an incomplete sign-in")?.into(),
        expires: chrono::Utc::now().timestamp() + d["expires_in"].as_i64().unwrap_or(3600),
    })
}

async fn call(app: &App, china: bool, token: Option<&str>, path: &str, body: Option<Value>) -> Result<Value> {
    let url = format!("{}{path}", if china { CHINA } else { GLOBAL });
    let mut r = match body {
        Some(b) => app.http.post(url).json(&b),
        None => app.http.get(url),
    };
    if let Some(t) = token {
        r = r.bearer_auth(t);
    }
    let r = r.timeout(Duration::from_secs(20)).send().await.context("Snapmaker's cloud did not answer")?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if !status.is_success() || v["code"].as_i64() != Some(200) {
        bail!("Snapmaker's cloud said: {}", v["msg"].as_str().unwrap_or(status.as_str()));
    }
    Ok(v["data"].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_names() {
        assert_eq!(stored_name("https://x.com/a/My%20part.gcode?sig=1").as_deref(), Some("My part.gcode"));
        assert_eq!(stored_name("https://x.com/a/..%2Fb"), None);
        assert_eq!(stored_name("https://x.com/a/"), None);
    }
}
