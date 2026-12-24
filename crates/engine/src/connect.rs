//! Connects an AI subscription with one button: fetches its program if it is missing, then opens its own sign-in page.
//! Plinth never sees a password; the program keeps the sign-in for itself, exactly as it does in a terminal.

use crate::{agents, store::Shared};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;

/// Long enough to find a password, short enough that a forgotten sign-in does not wait forever.
const PATIENCE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Serialize)]
pub struct Status {
    pub id: String,
    pub text: String,
    /// The sign-in page, for when the browser did not open by itself.
    pub url: Option<String>,
    /// The page may show a code to type in here.
    pub code: bool,
    pub error: Option<String>,
}

pub struct Connecting {
    pub status: Status,
    stop: CancellationToken,
    code: mpsc::Sender<String>,
}

struct Way {
    name: &'static str,
    unix: &'static str,
    windows: &'static str,
    login: &'static [&'static str],
    takes_code: bool,
}

fn way(id: &str) -> Result<Way> {
    // Each maker's own installer; all three check what they download and need no administrator rights.
    Ok(match id {
        "claude" => Way { name: "Claude Code", unix: "https://claude.ai/install.sh", windows: "https://claude.ai/install.ps1", login: &["auth", "login"], takes_code: true },
        "codex" => Way { name: "Codex", unix: "https://chatgpt.com/codex/install.sh", windows: "https://chatgpt.com/codex/install.ps1", login: &["login"], takes_code: false },
        "antigravity" => Way { name: "Antigravity", unix: "https://antigravity.google/cli/install.sh", windows: "https://antigravity.google/cli/install.ps1", login: &["login"], takes_code: true },
        _ => bail!("Plinth does not know that subscription"),
    })
}

/// Starts connecting in the background. Progress arrives as "connect" events.
pub fn start(app: &Shared, id: &str) -> Result<()> {
    let w = way(id)?;
    let (code, codes) = mpsc::channel(4);
    let stop = CancellationToken::new();
    {
        let mut all = app.connecting.lock();
        if all.get(id).is_some_and(|c| c.status.error.is_none()) {
            return Ok(());
        }
        let status = Status { id: id.into(), text: "Starting".into(), url: None, code: false, error: None };
        app.emit("connect", &status);
        all.insert(id.into(), Connecting { status, stop: stop.clone(), code });
    }
    let (app, id) = (app.clone(), id.to_string());
    tokio::spawn(async move {
        let r = tokio::select! {
            r = tokio::time::timeout(PATIENCE, work(&app, &id, &w, codes)) => r.unwrap_or_else(|_| Err(anyhow::anyhow!("Nobody signed in for 15 minutes. Press Connect to try again."))),
            // Already taken off the list, and perhaps started again.
            _ = stop.cancelled() => return,
        };
        match r {
            Ok(()) => {
                app.connecting.lock().remove(&id);
                app.emit("connect", serde_json::json!({ "id": id, "done": true }));
            }
            Err(e) => say(&app, &id, |s| {
                s.url = None;
                s.code = false;
                s.error = Some(format!("{e:#}"));
            }),
        }
    });
    Ok(())
}

pub fn cancel(app: &Shared, id: &str) {
    if let Some(c) = app.connecting.lock().remove(id) {
        c.stop.cancel();
    }
    app.emit("connect", serde_json::json!({ "id": id, "done": true }));
}

pub fn code(app: &Shared, id: &str, code: &str) -> Result<()> {
    // One line only: a line break would answer the program's next question as well.
    let code = code.trim();
    if code.is_empty() || code.chars().any(char::is_control) {
        bail!("Paste the code from the sign-in page");
    }
    let all = app.connecting.lock();
    all.get(id).context("That sign-in is no longer open. Press Connect again.")?.code.try_send(code.into()).ok().context("The sign-in is not waiting for a code")
}

fn say(app: &Shared, id: &str, change: impl FnOnce(&mut Status)) {
    if let Some(c) = app.connecting.lock().get_mut(id) {
        change(&mut c.status);
        app.emit("connect", &c.status);
    }
}

async fn ready(app: &Shared, id: &str) -> Result<()> {
    let all = agents::providers(app, true).await;
    let row = all.as_array().and_then(|a| a.iter().find(|p| p["id"] == id)).context("That subscription is missing")?;
    if row["ready"] != true {
        bail!("{}", row["problem"].as_str().unwrap_or("Not connected"));
    }
    app.emit("providers", &all);
    Ok(())
}

async fn work(app: &Shared, id: &str, w: &Way, codes: mpsc::Receiver<String>) -> Result<()> {
    if agents::cli(id).is_none() {
        say(app, id, |s| s.text = format!("Installing {}", w.name));
        install(w).await?;
        agents::cli(id).with_context(|| format!("{} was installed, but Plinth can't find it", w.name))?;
    }
    say(app, id, |s| s.text = "Checking".into());
    if ready(app, id).await.is_ok() {
        return Ok(());
    }
    login(app, id, w, codes).await?;
    say(app, id, |s| {
        s.text = "Fetching your models".into();
        s.url = None;
        s.code = false;
    });
    ready(app, id).await
}

async fn install(w: &Way) -> Result<()> {
    let mut script_file = None;
    let mut c = if cfg!(windows) {
        let mut c = agents::start("powershell".as_ref());
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &format!("$ProgressPreference='SilentlyContinue'; irm {} | iex", w.windows)]);
        c
    } else {
        // Download the installer in Rust so we never depend on host curl or AppImage TLS libraries.
        let body = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?
            .get(w.unix)
            .send()
            .await
            .with_context(|| format!("Could not download the {} installer", w.name))?
            .error_for_status()
            .with_context(|| format!("The {} installer download failed", w.name))?
            .text()
            .await?;
        // A name of its own: two subscriptions can be connecting at the same time.
        let path = std::env::temp_dir().join(format!("plinth-install-{}.sh", uuid::Uuid::new_v4().simple()));
        tokio::fs::write(&path, body).await?;
        script_file = Some(path.clone());
        let mut c = agents::start("bash".as_ref());
        c.arg(&path);
        c
    };
    c.env("CODEX_NON_INTERACTIVE", "1").stdin(Stdio::null());
    let out = c.output().await.with_context(|| format!("The {} installer could not start", w.name))?;
    if let Some(path) = script_file {
        let _ = tokio::fs::remove_file(path).await;
    }
    if !out.status.success() {
        let all = [out.stderr, out.stdout].concat();
        bail!("{} could not be installed: {}", w.name, last_line(&String::from_utf8_lossy(&all)));
    }
    Ok(())
}

async fn login(app: &Shared, id: &str, w: &Way, mut codes: mpsc::Receiver<String>) -> Result<()> {
    let mut c: Command = agents::start(&agents::cli(id).context("The program is gone")?);
    c.args(w.login);
    let mut child = c.spawn().with_context(|| format!("{} could not start", w.name))?;
    let mut stdin = child.stdin.take().context("no input")?;
    let (mut out, mut err) = (child.stdout.take().context("no output")?, child.stderr.take().context("no output")?);
    say(app, id, |s| s.text = "Sign in on the page that opened in your browser".into());
    let (mut heard, mut a, mut b) = (String::new(), [0u8; 2048], [0u8; 2048]);
    let (mut out_open, mut err_open, mut codes_open) = (true, true, true);
    while out_open || err_open {
        tokio::select! {
            n = out.read(&mut a), if out_open => match n? { 0 => out_open = false, n => heard += &String::from_utf8_lossy(&a[..n]) },
            n = err.read(&mut b), if err_open => match n? { 0 => err_open = false, n => heard += &String::from_utf8_lossy(&b[..n]) },
            code = codes.recv(), if codes_open => match code {
                Some(code) => {
                    stdin.write_all(format!("{code}\n").as_bytes()).await?;
                    stdin.flush().await?;
                }
                None => codes_open = false,
            },
        }
        let url = page(&heard);
        if url.is_some() && app.connecting.lock().get(id).is_some_and(|c| c.status.url != url) {
            say(app, id, |s| {
                s.url = url;
                s.code = w.takes_code;
            });
        }
    }
    if !child.wait().await?.success() {
        bail!("Signing in did not work: {}", last_line(&heard));
    }
    Ok(())
}

/// The first full web address in what a program printed. One still being printed has nothing after it yet.
fn page(text: &str) -> Option<String> {
    let from = text.find("https://")?;
    let rest = &text[from..];
    let end = rest.find(|c: char| c.is_whitespace() || c.is_control())?;
    Some(rest[..end].trim_end_matches(['.', ',', ')']).to_string())
}

fn last_line(text: &str) -> String {
    let plain = regex::Regex::new(r"\x1b(\[[0-9;?]*[A-Za-z]|\][^\x07\x1b]*(\x07|\x1b\\))").expect("valid pattern").replace_all(text, "").to_string();
    plain.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("no reason given").chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_sign_in_page_once_it_is_complete() {
        assert_eq!(page("Local server on http://localhost:1455.\nOpen https://auth.example.com/a?b=c"), None);
        assert_eq!(page("Local server on http://localhost:1455.\nOpen https://auth.example.com/a?b=c\n").as_deref(), Some("https://auth.example.com/a?b=c"));
        assert_eq!(page("visit: \x1b[4mhttps://x.example/y\x1b[0m\n").as_deref(), Some("https://x.example/y"));
        assert_eq!(page("nothing here\n"), None);
    }

    #[test]
    fn reasons_come_without_colour_codes() {
        assert_eq!(last_line("one\n\x1b[31mLogin failed\x1b[0m\n\n"), "Login failed");
        assert_eq!(last_line(""), "no reason given");
    }
}
