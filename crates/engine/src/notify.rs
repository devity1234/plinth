//! Messages for someone who is not looking at Plinth: on this computer's desktop, and on a phone through ntfy.
//!
//! Phones only wake up for messages from a server. ntfy.sh is a free one without accounts: whoever knows the name of
//! a channel gets its messages, so the name is long and random. Off until the person turns it on.

use crate::store::*;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

const SERVER: &str = "https://ntfy.sh";

/// The words for an event, or None when it is nothing to disturb anyone for.
pub fn words(event: &str) -> Option<(String, String)> {
    // Most events are printer updates; those are not worth reading here.
    if !["finished", "approve", "lookout"].iter().any(|k| event.contains(&format!("\"type\":\"{k}\""))) {
        return None;
    }
    let m: Value = serde_json::from_str(event).ok()?;
    let d = &m["data"];
    let t = |k: &str| d[k].as_str().unwrap_or("").to_string();
    Some(match m["type"].as_str()? {
        "approve" => ("Ready for you to approve".into(), t("title")),
        "finished" => {
            let head = if d["state"] == "done" { "Print finished" } else { "Print stopped" };
            let next = d["next"].as_str().map(|n| format!(". Empty the plate, then {n} can start.")).unwrap_or_default();
            (head.into(), format!("{} on {}{next}", t("title"), t("printer")))
        }
        "lookout" => (if d["paused"] == true { "Print paused, please look" } else { "Please look at your print" }.into(), format!("{} on {}: {}", t("title"), t("printer"), t("problem"))),
        _ => return None,
    })
}

/// A channel nobody can guess.
pub fn channel() -> String {
    format!("plinth-{}", uuid::Uuid::new_v4().simple())
}

pub async fn send(app: &App, title: &str, text: &str) -> Result<()> {
    let topic = app.settings().phone_messages.context("Turn on messages first")?;
    let r = app.http.post(SERVER).json(&json!({ "topic": topic, "title": title, "message": text })).timeout(Duration::from_secs(15)).send().await.map_err(|_| anyhow::anyhow!("ntfy.sh does not answer"))?;
    if !r.status().is_success() {
        bail!("ntfy.sh did not take the message ({})", r.status().as_u16());
    }
    Ok(())
}

pub async fn run(app: Shared) {
    let mut rx = app.events.subscribe();
    loop {
        match rx.recv().await {
            Ok(e) => {
                if app.saved.lock().settings.phone_messages.is_none() {
                    continue;
                }
                let Some((title, text)) = words(&e) else { continue };
                let app = app.clone();
                tokio::spawn(async move {
                    if let Err(e) = send(&app, &title, &text).await {
                        tracing::warn!("message to the phone: {e:#}");
                    }
                });
            }
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::event;

    #[test]
    fn says_what_happened_in_words() {
        let done = event("finished", json!({ "title": "Hook", "state": "done", "printer": "U1", "next": "Fox" }));
        assert_eq!(words(&done).unwrap(), ("Print finished".into(), "Hook on U1. Empty the plate, then Fox can start.".into()));
        assert_eq!(words(&event("live", json!({ "id": "finished" }))), None);
        assert!(channel().len() > 30 && channel() != channel());
    }
}
