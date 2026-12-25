//! Looks at a running print through the printer's camera now and then, and pauses it when it has clearly gone wrong.
//! Off until the person turns it on: every look is a question to their AI.

use crate::{agents, model::*, printers, store::*};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{collections::HashMap, time::Duration};
use tokio::time::Instant;

const WATCHER: &str = include_str!("../runtime/watcher.md");
/// The first look comes early, because most prints that fail let go of the plate in their first layers.
const FIRST: Duration = Duration::from_secs(5 * 60);
const EVERY: Duration = Duration::from_secs(12 * 60);

#[derive(Deserialize, Debug)]
struct Seen {
    failed: bool,
    #[serde(default)]
    sure: f32,
    #[serde(default)]
    problem: String,
}
impl Seen {
    /// A pause costs little, but a wrong one in the night costs hours.
    fn bad(&self) -> bool {
        self.failed && self.sure >= 80.0
    }
}

fn read(text: &str) -> Result<Seen> {
    let (a, b) = (text.find('{').context("no answer")?, text.rfind('}').context("no answer")?);
    Ok(serde_json::from_str(text.get(a..=b).context("no answer")?)?)
}

/// The print of ours that runs on this printer, if its camera can be seen from here.
fn printing(app: &App, p: &Printer) -> Option<Job> {
    if !matches!(p.link, Link::Lan { .. }) {
        return None;
    }
    let live = app.live.lock().get(&p.id).cloned()?;
    app.saved.lock().queue.iter().find(|j| j.printer == p.id && j.state == JobState::Printing && live.state == "printing" && live.file == j.file).cloned()
}

async fn look(app: &App, p: &Printer, j: &Job, pick: &Pick) -> Result<Seen> {
    let (kind, picture) = printers::camera(app, &p.link).await?;
    let ext = match kind.split(';').next().unwrap_or("") {
        "image/png" => "png",
        "image/webp" => "webp",
        _ => "jpg",
    };
    let file = app.dir.join(format!("look-{}.{ext}", j.id));
    std::fs::write(&file, picture)?;
    let mut images = vec![file.clone()];
    let thumb = app.folder(&j.design, j.version).join("thumb.png");
    if thumb.is_file() {
        images.push(thumb);
    }
    let part = app.live.lock().get(&p.id).map_or(0.0, |l| l.progress);
    let q = format!("Printing now: {}. It is {:.0}% done.", j.title, part * 100.0);
    let r = agents::ask(app, pick, WATCHER, &q, &images, |_| {}).await;
    let _ = std::fs::remove_file(file);
    read(&r?)
}

/// Looks twice, because one odd picture is no reason to stop anything.
async fn check(app: &Shared, p: &Printer, j: &Job) -> Result<()> {
    let pick = app.settings().reviewer.or(app.last_pick()).context("no AI was picked yet")?;
    if !look(app, p, j, &pick).await?.bad() {
        return Ok(());
    }
    tokio::time::sleep(Duration::from_secs(30)).await;
    let again = look(app, p, j, &pick).await?;
    // The answers took a while. By now it may be done, or another print may run.
    if !again.bad() || printing(app, p).is_none_or(|now| now.id != j.id) || !app.settings().watch_prints {
        return Ok(());
    }
    let paused = printers::action(app, p, "pause").await;
    if let Err(e) = &paused {
        tracing::warn!("a print looks wrong but could not be paused: {e:#}");
    }
    app.emit("lookout", serde_json::json!({ "title": j.title, "printer": p.name, "problem": again.problem, "paused": paused.is_ok() }));
    Ok(())
}

pub async fn run(app: Shared) {
    // When to look at each print again. A print that was paused and carried on gets a full round of peace.
    let mut due: HashMap<String, Instant> = Default::default();
    loop {
        tokio::time::sleep(Duration::from_secs(10)).await;
        // On its own line, so the lock is open again before `printing` asks for it.
        let printers = if app.settings().watch_prints { app.saved.lock().printers.clone() } else { vec![] };
        let all: Vec<(Printer, Job)> = printers.into_iter().filter_map(|p| printing(&app, &p).map(|j| (p, j))).collect();
        due.retain(|id, _| all.iter().any(|(_, j)| j.id == *id));
        for (p, j) in all {
            let at = due.entry(j.id.clone()).or_insert_with(|| Instant::now() + soon());
            if Instant::now() < *at {
                continue;
            }
            *at = Instant::now() + EVERY;
            let app = app.clone();
            tokio::spawn(async move {
                if let Err(e) = check(&app, &p, &j).await {
                    tracing::warn!("watching a print: {e:#}");
                }
            });
        }
    }
}

/// PLINTH_LOOK_AFTER makes the first look come sooner, for testing.
fn soon() -> Duration {
    std::env::var("PLINTH_LOOK_AFTER").ok().and_then(|s| s.parse().ok()).map_or(FIRST, Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_sure_answer_counts() {
        assert!(read("```json\n{\"failed\": true, \"sure\": 95, \"problem\": \"Loose strands\"}\n```").unwrap().bad());
        assert!(!read("{\"failed\": true, \"sure\": 60}").unwrap().bad());
        assert!(!read("{\"failed\": false, \"sure\": 99}").unwrap().bad());
        assert!(read("I can't see anything").is_err() && read("} {").is_err());
    }
}
