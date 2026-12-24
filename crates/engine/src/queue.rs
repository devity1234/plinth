//! The print queue. Watches every printer and starts the next job when it is safe to.

use crate::{model::*, printers, store::*};
use anyhow::{bail, Context, Result};
use std::time::Duration;

pub fn add(app: &App, design: &str, n: u32, printer: &str, copies: u32) -> Result<()> {
    let d = app.design(design).context("That design is gone")?;
    let v = d.versions.iter().find(|v| v.n == n).context("That version is gone")?;
    if !v.approved {
        bail!("Look at the model and approve it first");
    }
    let s = v.slice.as_ref().context("This version is not sliced yet")?;
    let p = app.printer(printer).context("That printer is gone")?;
    if s.options.machine != p.machine {
        bail!("This was sliced for {}, not {}. Slice it again for this printer.", s.options.machine, p.machine);
    }
    app.change(|a| {
        for _ in 0..copies.clamp(1, 50) {
            let id = uuid::Uuid::new_v4().simple().to_string();
            a.queue.push(Job {
                file: file_name(&d.title, n, &id),
                id,
                design: design.into(),
                version: n,
                title: d.title.clone(),
                printer: printer.into(),
                state: JobState::Waiting,
                added_at: chrono::Utc::now(),
                started_at: None,
                ended_at: None,
                minutes: s.minutes,
                grams: s.grams,
                sent: 0.0,
                error: None,
            });
        }
    });
    Ok(())
}

/// Unique per job, so an old print of the same design is never mistaken for this one.
fn file_name(title: &str, n: u32, id: &str) -> String {
    let t: String = title.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(32).collect();
    format!("{}_v{n}_{}.gcode", t.trim_matches('_'), &id[..6])
}

pub fn edit_job(app: &App, id: &str, f: impl FnOnce(&mut Job)) {
    app.change(|a| {
        if let Some(j) = a.queue.iter_mut().find(|j| j.id == id) {
            f(j);
        }
    });
}

/// Moves a waiting job to just before another one, or to the end.
pub fn reorder(app: &App, id: &str, before: Option<&str>) {
    app.change(|a| {
        if let Some(i) = a.queue.iter().position(|j| j.id == id) {
            let j = a.queue.remove(i);
            let at = before.and_then(|b| a.queue.iter().position(|x| x.id == b)).unwrap_or(a.queue.len());
            a.queue.insert(at, j);
        }
    });
}

/// One loop per printer, started and stopped as printers come and go.
pub async fn run(app: Shared) {
    let mut watched: std::collections::HashMap<String, tokio::task::JoinHandle<()>> = Default::default();
    loop {
        let ids: Vec<String> = app.saved.lock().printers.iter().map(|p| p.id.clone()).collect();
        watched.retain(|id, h| ids.contains(id) || { h.abort(); app.live.lock().remove(id); false });
        for id in ids {
            watched.entry(id.clone()).or_insert_with(|| tokio::spawn(watch(app.clone(), id)));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn watch(app: Shared, id: String) {
    let mut misses = 0;
    loop {
        let Some(p) = app.printer(&id) else { return };
        match printers::status(&app, &p.link).await {
            Ok(live) => {
                misses = 0;
                publish(&app, &id, live.clone());
                follow(&app, &p, &live);
                // Whoever started it, something is on the plate now.
                if p.plate_clear && matches!(live.state.as_str(), "printing" | "paused") {
                    used(&app, &id);
                }
                if let Some(job) = next(&app, &p, &live) {
                    send(&app, &p, &live, job).await;
                }
            }
            Err(e) => {
                misses += 1;
                // One lost answer on Wi-Fi is not worth an alarm.
                if misses >= 3 {
                    if p.plate_clear {
                        used(&app, &id);
                    }
                    publish(&app, &id, Live { state: "offline".into(), message: format!("{e:#}"), ..Default::default() });
                }
            }
        }
        let pause = match p.link {
            Link::Cloud { .. } => 5,
            _ if misses >= 3 => 5,
            _ => 1,
        };
        tokio::time::sleep(Duration::from_secs(pause)).await;
    }
}

/// The plate has to be confirmed empty again before the next print.
fn used(app: &App, id: &str) {
    app.change(|a| {
        if let Some(p) = a.printers.iter_mut().find(|p| p.id == id) {
            p.plate_clear = false;
        }
    });
}

fn publish(app: &App, id: &str, live: Live) {
    app.emit("live", serde_json::json!({ "id": id, "live": live }));
    app.live.lock().insert(id.into(), live);
}

/// Matches what the printer reports to the job that is running on it.
fn follow(app: &App, p: &Printer, live: &Live) {
    let job = app.saved.lock().queue.iter().find(|j| j.printer == p.id && j.state == JobState::Printing).cloned();
    let Some(job) = job else { return };
    let ours = live.file == job.file || live.file.is_empty();
    // The printer needs a moment to report a job that was only just started.
    let fresh = job.started_at.is_some_and(|t| chrono::Utc::now() - t < chrono::Duration::seconds(20));
    let end = match live.state.as_str() {
        "printing" | "paused" if ours => None,
        "done" if ours && live.file == job.file => Some((JobState::Done, None)),
        "cancelled" if ours => Some((JobState::Cancelled, None)),
        "error" => Some((JobState::Failed, Some(live.message.clone()))),
        "idle" if !fresh => match p.link {
            // Snapmaker 2.0 goes straight back to idle and does not say how it ended.
            Link::Sm2 { .. } => Some((JobState::Done, None)),
            _ => Some((JobState::Failed, Some("The printer stopped without saying why".into()))),
        },
        "printing" | "paused" | "done" if !fresh => Some((JobState::Failed, Some("The printer is running a different file".into()))),
        _ => None,
    };
    if let Some((state, error)) = end {
        edit_job(app, &job.id, |j| {
            (j.state, j.error, j.ended_at) = (state, error, Some(chrono::Utc::now()));
        });
        app.emit("finished", serde_json::json!({ "title": job.title, "state": state, "printer": p.name }));
    }
}

/// The job to start now, if the printer is free and the user said the plate is empty.
fn next(app: &App, p: &Printer, live: &Live) -> Option<Job> {
    if !p.plate_clear || !matches!(live.state.as_str(), "idle" | "done" | "cancelled") {
        return None;
    }
    let a = app.saved.lock();
    let mine = || a.queue.iter().filter(|j| j.printer == p.id);
    if mine().any(|j| matches!(j.state, JobState::Sending | JobState::Printing)) {
        return None;
    }
    mine().find(|j| j.state == JobState::Waiting).cloned()
}

async fn send(app: &Shared, p: &Printer, live: &Live, job: Job) {
    edit_job(app, &job.id, |j| j.state = JobState::Sending);
    let r = async {
        let v = app.version(&job.design, job.version).context("That design is gone")?;
        let material = v.slice.context("The sliced file is gone. Slice it again.")?.options.material;
        let tools = printers::toolheads(p, live, &v.options, &v.paint)?;
        let p = &Printer { tool: tools[0], ..p.clone() };
        if let Some(why) = printers::wrong_filament(p, live, &material) {
            bail!("{why}");
        }
        let file = app.folder(&job.design, job.version).join("print.gcode");
        let (a, id) = (app.clone(), job.id.clone());
        let last = std::sync::atomic::AtomicU32::new(0);
        let name = printers::upload(app, &p.link, &file, &job.file, move |x| {
            let pct = (x * 50.0) as u32;
            if last.swap(pct, std::sync::atomic::Ordering::Relaxed) != pct {
                a.emit("sending", serde_json::json!({ "id": id, "sent": x }));
            }
        })
        .await?;
        // The upload takes a while. Check that nobody cancelled it or used the plate in the meantime.
        let still = app.saved.lock().queue.iter().any(|j| j.id == job.id && j.state == JobState::Sending);
        if !still {
            return Ok(false);
        }
        let now = printers::status(app, &p.link).await?;
        if !matches!(now.state.as_str(), "idle" | "done" | "cancelled") {
            bail!("The printer got busy with something else");
        }
        // From here on the plate counts as used, even if the start fails halfway.
        app.change(|s| {
            if let Some(p) = s.printers.iter_mut().find(|x| x.id == p.id) {
                p.plate_clear = false;
            }
            if let Some(j) = s.queue.iter_mut().find(|j| j.id == job.id) {
                (j.state, j.file, j.started_at, j.sent) = (JobState::Printing, name.clone(), Some(chrono::Utc::now()), 1.0);
            }
        });
        printers::start(app, p, &name, &tools).await?;
        anyhow::Ok(true)
    }
    .await;
    if let Err(e) = r {
        edit_job(app, &job.id, |j| {
            (j.state, j.error, j.ended_at) = (JobState::Failed, Some(format!("{e:#}")), Some(chrono::Utc::now()));
        });
    }
}

pub async fn cancel(app: &App, id: &str) -> Result<()> {
    let job = app.saved.lock().queue.iter().find(|j| j.id == id).cloned().context("That job is gone")?;
    if job.state == JobState::Printing {
        let p = app.printer(&job.printer).context("That printer is gone")?;
        printers::action(app, &p, "cancel").await?;
    }
    if matches!(job.state, JobState::Printing | JobState::Sending | JobState::Waiting) {
        edit_job(app, id, |j| (j.state, j.ended_at) = (JobState::Cancelled, Some(chrono::Utc::now())));
    }
    Ok(())
}
