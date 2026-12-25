//! Talks to the AI subscriptions already signed in on this computer, through their own command line programs.
//! Each question is a fresh conversation without tools: the AI only ever sends back text.

use crate::{model::Pick, store::App, tools};
use anyhow::{bail, Context, Result};
use base64::Engine as _;
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
};

const LIMIT: Duration = Duration::from_secs(20 * 60);

fn find(names: &[&str], extra: &[PathBuf]) -> Option<PathBuf> {
    names.iter().find_map(|n| which::which(n).ok()).or_else(|| extra.iter().find(|p| p.is_file()).cloned())
}

/// Apps started from a dock or menu do not get the terminal's PATH, so the usual places are tried too.
pub fn cli(provider: &str) -> Option<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut places: Vec<PathBuf> = [".local/bin", ".volta/bin", ".bun/bin", ".npm-global/bin"].iter().map(|d| home.join(d)).chain(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]).collect();
    // nvm keeps one folder per version of node.
    places.extend(std::fs::read_dir(home.join(".nvm/versions/node")).into_iter().flatten().flatten().map(|e| e.path().join("bin")));
    let common = |exe: &str| places.iter().map(|d| d.join(exe)).collect::<Vec<_>>();
    match provider {
        "claude" => find(&["claude"], &[common("claude"), vec![home.join(".claude/local/claude"), home.join(".local/bin/claude.exe")]].concat()),
        "codex" => find(&["codex"], &[common("codex"), vec![home.join("AppData/Local/Programs/OpenAI/Codex/bin/codex.exe"), home.join("AppData/Roaming/npm/codex.cmd")]].concat()),
        "antigravity" => find(&["agy"], &[common("agy"), vec![home.join("AppData/Local/agy/bin/agy.exe")]].concat()),
        _ => None,
    }
}

/// A running program with everything it started. Some are only a small starter for the one that does the work,
/// so ending just the first would leave the AI busy in the background.
struct Running {
    child: Child,
    said: tokio::task::JoinHandle<String>,
}
impl Running {
    fn new(mut c: Command) -> std::io::Result<Running> {
        #[cfg(unix)]
        c.process_group(0);
        let mut child = c.spawn()?;
        let err = child.stderr.take();
        // Read all along: a program that has a lot to say stops when nobody listens.
        let said = tokio::spawn(async move {
            let (mut tail, mut part) = (vec![], [0u8; 4096]);
            if let Some(mut e) = err {
                while let Ok(n @ 1..) = e.read(&mut part).await {
                    tail.extend(&part[..n]);
                    let extra = tail.len().saturating_sub(16 << 10);
                    tail.drain(..extra);
                }
            }
            String::from_utf8_lossy(&tail).into_owned()
        });
        Ok(Running { child, said })
    }
    /// Hands over the question. One that ends at once says why in its other output, so a closed door here is no error yet.
    async fn tell(&mut self, text: &[u8]) -> Result<()> {
        let mut stdin = self.child.stdin.take().context("no input")?;
        match stdin.write_all(text).await {
            Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e.into()),
            _ => Ok(()),
        }
    }
    /// The last thing it complained about.
    async fn reason(&mut self) -> String {
        let s = tokio::time::timeout(Duration::from_secs(2), &mut self.said).await.ok().and_then(|r| r.ok()).unwrap_or_default();
        s.trim().lines().last().unwrap_or("no reason given").chars().take(300).collect()
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return;
        }
        let Some(id) = self.child.id() else { return };
        #[cfg(windows)]
        let c = {
            use std::os::windows::process::CommandExt;
            let mut c = std::process::Command::new("taskkill");
            c.args(["/T", "/F", "/PID", &id.to_string()]).creation_flags(0x0800_0000);
            c
        };
        #[cfg(unix)]
        let c = {
            let mut c = std::process::Command::new("kill");
            c.args(["-9", "--", &format!("-{id}")]);
            c
        };
        let mut c = c;
        let _ = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

pub fn start(exe: &Path) -> Command {
    let mut c = tools::command(exe);
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Leftovers from a surrounding Claude Code session change how a nested one behaves.
    for (k, _) in std::env::vars() {
        if k == "CLAUDECODE" || k.starts_with("CLAUDE_CODE_") {
            c.env_remove(k);
        }
    }
    // One installed with npm needs the node next to it, which an app started from a dock does not find by itself.
    if let Some(dir) = exe.parent().filter(|d| !d.as_os_str().is_empty()) {
        let old = std::env::var_os("PATH").unwrap_or_default();
        let all = std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&old));
        if let Ok(path) = std::env::join_paths(all) {
            c.env("PATH", path);
        }
    }
    c
}

// ---------------------------------------------------------------- what can be picked

pub async fn providers(app: &App, refresh: bool) -> Value {
    let mut cache = app.providers.lock().await;
    if let (Some(v), false) = (&*cache, refresh) {
        return v.clone();
    }
    let (claude, codex, agy) = tokio::join!(claude_models(), codex_models(), antigravity_models());
    let row = |id: &str, name: &str, r: Result<(Vec<Value>, String)>| match r {
        Ok((models, plan)) => json!({ "id": id, "name": name, "ready": true, "plan": plan, "models": models }),
        Err(e) => json!({ "id": id, "name": name, "ready": false, "installed": cli(id).is_some(), "problem": format!("{e:#}"), "models": [] }),
    };
    let v = json!([row("claude", "Claude", claude), row("codex", "Codex", codex), row("antigravity", "Antigravity", agy)]);
    *cache = Some(v.clone());
    v
}

/// Runs something short and returns what it said.
async fn quick(exe: &Path, args: &[&str]) -> Result<std::process::Output> {
    let mut c = start(exe);
    c.args(args).stdin(Stdio::null());
    Ok(tokio::time::timeout(Duration::from_secs(25), c.output()).await.context("The program did not answer")??)
}

async fn claude_models() -> Result<(Vec<Value>, String)> {
    let exe = cli("claude").context("Not connected yet")?;
    let mut c = start(&exe);
    c.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--safe-mode", "--no-chrome", "--strict-mcp-config", "--no-session-persistence", "--tools", ""]);
    let mut run = Running::new(c)?;
    let mut stdin = run.child.stdin.take().context("no input")?;
    stdin.write_all(b"{\"type\":\"control_request\",\"request_id\":\"1\",\"request\":{\"subtype\":\"initialize\"}}\n").await?;
    let mut lines = BufReader::new(run.child.stdout.take().context("no output")?).lines();
    let answer = tokio::time::timeout(Duration::from_secs(25), async {
        while let Some(l) = lines.next_line().await? {
            let v: Value = serde_json::from_str(&l).unwrap_or(Value::Null);
            if v["type"] == "control_response" {
                return Ok(v["response"]["response"].clone());
            }
        }
        bail!("Claude Code closed without answering")
    })
    .await
    .context("Claude Code did not answer")??;
    if !signed_in(&answer["account"]) {
        bail!("Not signed in yet. Press Connect.");
    }
    let models = answer["models"]
        .as_array()
        .context("Claude Code listed no models")?
        .iter()
        // "default" repeats one of the others.
        .filter(|m| m["value"] != "default")
        .map(|m| json!({ "id": m["value"], "name": m["displayName"], "about": m["description"], "older": m["overflow"] == true, "efforts": m["supportedEffortLevels"].as_array().cloned().unwrap_or_default(), "defaultEffort": "medium" }))
        .collect();
    Ok((models, answer["account"]["subscriptionType"].as_str().unwrap_or("").to_string()))
}

/// Claude Code describes an account even when nobody is signed in; then it says the sign-in comes from "none".
fn signed_in(account: &Value) -> bool {
    account.as_object().is_some_and(|a| !a.is_empty()) && account["tokenSource"] != "none"
}

async fn codex_models() -> Result<(Vec<Value>, String)> {
    let exe = cli("codex").context("Not connected yet")?;
    let home = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".codex"));
    // The sign-in can also be in the system's keyring; only then is it worth starting Codex to ask.
    if !home.join("auth.json").is_file() && !quick(&exe, &["login", "status"]).await.is_ok_and(|o| o.status.success()) {
        bail!("Not signed in yet. Press Connect.");
    }
    // Codex keeps its own current model list here and refreshes it whenever it runs. Right after signing in there is none.
    let body = match std::fs::read(home.join("models_cache.json")) {
        Ok(b) => b,
        Err(_) => quick(&exe, &["debug", "models"]).await?.stdout,
    };
    let v: Value = serde_json::from_slice(&body)?;
    let models = v["models"]
        .as_array()
        .context("Codex listed no models")?
        .iter()
        .filter(|m| m["visibility"] == "list")
        .map(|m| {
            let efforts: Vec<&Value> = m["supported_reasoning_levels"].as_array().into_iter().flatten().map(|r| &r["effort"]).collect();
            json!({ "id": m["slug"], "name": m["display_name"], "about": m["description"], "older": false, "efforts": efforts, "defaultEffort": m["default_reasoning_level"] })
        })
        .collect();
    Ok((models, "ChatGPT".into()))
}

async fn antigravity_models() -> Result<(Vec<Value>, String)> {
    let exe = cli("antigravity").context("Not connected yet")?;
    if !quick(&exe, &["login", "--status"]).await?.status.success() {
        bail!("Not signed in yet. Press Connect.");
    }
    let out = quick(&exe, &["models"]).await?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() {
        bail!("Antigravity could not list its models");
    }
    let models: Vec<Value> = text
        .lines()
        .map(|l| l.trim().trim_start_matches(['*', '-', ' ']))
        .filter(|l| !l.is_empty() && !l.ends_with("...") && !l.ends_with(':'))
        .map(|l| {
            let id = l.split_whitespace().next().unwrap_or(l);
            json!({ "id": id, "name": l, "about": "", "older": false, "efforts": ["low", "medium", "high"], "defaultEffort": "high" })
        })
        .collect();
    if models.is_empty() {
        bail!("Antigravity listed no models");
    }
    Ok((models, "Google".into()))
}

// ---------------------------------------------------------------- asking

/// Sends one question and returns the whole answer. `on_text` gets it piece by piece where the program can stream.
pub async fn ask(app: &App, pick: &Pick, system: &str, prompt: &str, images: &[PathBuf], on_text: impl Fn(&str) + Send) -> Result<String> {
    let exe = cli(&pick.provider).with_context(|| format!("{} is not installed on this computer", pick.provider))?;
    // An empty folder of its own: nothing nearby for the AI to read or pick up instructions from.
    let room = app.dir.join("ai").join(uuid::Uuid::new_v4().simple().to_string());
    std::fs::create_dir_all(&room)?;
    let _gone = Room(&room);
    let r = tokio::time::timeout(LIMIT, async {
        match pick.provider.as_str() {
            "claude" => ask_claude(&exe, &room, pick, system, prompt, images, on_text).await,
            "codex" => ask_codex(&exe, &room, pick, system, prompt, images, on_text).await,
            _ => ask_antigravity(&exe, &room, pick, system, prompt, images).await,
        }
    })
    .await;
    let text = r.context("The AI took longer than 20 minutes")??;
    if text.trim().is_empty() {
        bail!("The AI sent back an empty answer");
    }
    Ok(text)
}

/// Clears the folder of a question away, also when it is cancelled halfway.
struct Room<'a>(&'a Path);
impl Drop for Room<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0);
    }
}

async fn ask_claude(exe: &Path, room: &Path, pick: &Pick, system: &str, prompt: &str, images: &[PathBuf], on_text: impl Fn(&str)) -> Result<String> {
    std::fs::write(room.join("system.md"), system)?;
    let mut content = vec![];
    for p in images {
        let kind = mime_guess::from_path(p).first_or(mime_guess::mime::IMAGE_PNG);
        let data = base64::engine::general_purpose::STANDARD.encode(std::fs::read(p)?);
        content.push(json!({ "type": "image", "source": { "type": "base64", "media_type": kind.essence_str(), "data": data } }));
    }
    content.push(json!({ "type": "text", "text": prompt }));
    let mut c = start(exe);
    c.current_dir(room)
        .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages"])
        .args(["--safe-mode", "--no-chrome", "--strict-mcp-config", "--no-session-persistence", "--tools", ""])
        .args(["--system-prompt-file", "system.md", "--model", &pick.model]);
    if let Some(e) = &pick.effort {
        c.args(["--effort", e]);
    }
    let mut run = Running::new(c).context("Claude Code could not start")?;
    run.tell(format!("{}\n", json!({ "type": "user", "message": { "role": "user", "content": content } })).as_bytes()).await?;
    let mut lines = BufReader::new(run.child.stdout.take().context("no output")?).lines();
    while let Some(l) = lines.next_line().await? {
        let v: Value = serde_json::from_str(&l).unwrap_or(Value::Null);
        if let Some(t) = v["event"]["delta"]["text"].as_str() {
            on_text(t);
        }
        if v["type"] == "result" {
            let text = v["result"].as_str().unwrap_or("").to_string();
            if v["is_error"] == true {
                bail!("Claude: {}", if text.is_empty() { "the request failed" } else { &text });
            }
            return Ok(text);
        }
    }
    bail!("Claude stopped early: {}", run.reason().await)
}

async fn ask_codex(exe: &Path, room: &Path, pick: &Pick, system: &str, prompt: &str, images: &[PathBuf], on_text: impl Fn(&str)) -> Result<String> {
    let mut c = start(exe);
    c.current_dir(room).args(["exec", "--json", "--skip-git-repo-check", "--ephemeral", "--ignore-user-config", "--ignore-rules", "-s", "read-only", "-m", &pick.model]);
    if let Some(e) = &pick.effort {
        c.args(["--effort", e]);
    }
    for (i, p) in images.iter().enumerate() {
        // Copied in under a plain name: the npm launcher on Windows is a batch file and is picky about arguments.
        let name = format!("picture{}.{}", i + 1, p.extension().and_then(|e| e.to_str()).unwrap_or("png"));
        std::fs::copy(p, room.join(&name))?;
        c.args(["-i", &name]);
    }
    c.arg("-");
    let mut run = Running::new(c).context("Codex could not start")?;
    run.tell(format!("{system}\n\nAnswer directly in your reply. Do not run commands or look at files.\n\n---\n\n{prompt}").as_bytes()).await?;
    let mut lines = BufReader::new(run.child.stdout.take().context("no output")?).lines();
    let (mut answer, mut problem) = (String::new(), String::new());
    while let Some(l) = lines.next_line().await? {
        let v: Value = serde_json::from_str(&l).unwrap_or(Value::Null);
        match v["type"].as_str() {
            Some("item.completed") if v["item"]["type"] == "agent_message" => {
                answer = v["item"]["text"].as_str().unwrap_or("").to_string();
                on_text(&answer);
            }
            Some("error") => problem = v["message"].as_str().unwrap_or("the request failed").to_string(),
            Some("turn.failed") => problem = v["error"]["message"].as_str().unwrap_or("the request failed").to_string(),
            _ => {}
        }
    }
    if answer.is_empty() {
        if problem.is_empty() {
            problem = run.reason().await;
        }
        bail!("Codex: {problem}");
    }
    Ok(answer)
}

async fn ask_antigravity(exe: &Path, room: &Path, pick: &Pick, system: &str, prompt: &str, images: &[PathBuf]) -> Result<String> {
    // Its print mode takes text only, so long questions and pictures are left in the folder for it to read.
    std::fs::write(room.join("task.md"), format!("{system}\n\n---\n\n{prompt}"))?;
    let mut names = vec![];
    for (i, p) in images.iter().enumerate() {
        let name = format!("picture{}.{}", i + 1, p.extension().and_then(|e| e.to_str()).unwrap_or("png"));
        std::fs::copy(p, room.join(&name))?;
        names.push(name);
    }
    let mut ask = "Read task.md in this folder and reply with exactly what it asks for. Do not change any files.".to_string();
    if !names.is_empty() {
        ask += &format!(" The pictures it talks about are {}.", names.join(", "));
    }
    let mut c = start(exe);
    c.current_dir(room).args(["--mode", "plan", "--sandbox", "--output-format", "json", "--model", &pick.model]);
    if let Some(e) = &pick.effort {
        c.args(["--effort", e]);
    }
    c.args(["--print", &ask]).stdin(Stdio::null());
    let out = c.output().await.context("Antigravity could not start")?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() {
        bail!("Antigravity: {}", String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("the request failed"));
    }
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    Ok(["result", "response", "text"].iter().find_map(|k| v[k].as_str()).map(Into::into).unwrap_or(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One that talks more than a pipe holds used to stop for ever, because nobody read it.
    #[tokio::test]
    async fn a_talkative_program_is_heard_out() {
        let mut c = if cfg!(windows) { let mut c = start("powershell".as_ref()); c.args(["-NoProfile", "-Command", "1..4000 | % { [Console]::Error.WriteLine('a line of trouble') }; [Console]::Error.WriteLine('the end'); 'done'"]); c } else { let mut c = start("sh".as_ref()); c.args(["-c", "for i in $(seq 9000); do echo a line of trouble >&2; done; echo the end >&2; echo done"]); c };
        c.kill_on_drop(true);
        let mut run = Running::new(c).unwrap();
        run.tell(b"hello").await.unwrap();
        let mut lines = BufReader::new(run.child.stdout.take().unwrap()).lines();
        let first = tokio::time::timeout(Duration::from_secs(30), lines.next_line()).await.expect("it must not hang").unwrap();
        assert_eq!(first.unwrap().trim(), "done");
        assert_eq!(run.reason().await, "the end");
    }

    #[test]
    fn an_account_from_nowhere_is_not_signed_in() {
        assert!(!signed_in(&Value::Null));
        assert!(!signed_in(&json!({})));
        assert!(!signed_in(&json!({ "tokenSource": "none", "apiProvider": "firstParty" })));
        assert!(signed_in(&json!({ "subscriptionType": "Claude Max", "apiProvider": "firstParty" })));
    }
}
