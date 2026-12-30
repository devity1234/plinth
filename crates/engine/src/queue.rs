//! The print queue. Watches every printer and starts the next job when it is safe to.

use crate::{model::*, printers, store::*};
use anyhow::{bail, Context, Result};
use std::time::Duration;

/// `only` is one plate of a print that takes several, to print that one again.
pub fn add(app: &App, design: &str, n: u32, printer: &str, copies: u32, only: Option<u32>) -> Result<()> {
    let d = app.design(design).context("That design is gone")?;
    let v = d.versions.iter().find(|v| v.n == n).context("That version is gone")?;
    crate::scan::ensure_printable(app,design,v)?;
    if !v.approved {
        bail!("Look at the model and approve it first");
    }
    let s = v.slice.as_ref().context("This version is not sliced yet")?;
    let p = app.printer(printer).context("That printer is gone")?;
    if s.options.machine != p.machine {
        bail!("This was sliced for {}, not {}. Slice it again for this printer.", s.options.machine, p.machine);
    }
    // Every plate of a print in parts waits for an empty plate of its own.
    let plates: Vec<(Option<u32>, String, u32, f32, Vec<String>)> = match &v.parts {
        Some(p) => {
            let title = |i: u32, names: &[String]| match (p.plates.len(), names) {
                (1, _) => d.title.clone(),
                // Named after what comes off the plate, so nobody has to remember what plate 3 was.
                (_, [one]) => format!("{}: {one}", d.title),
                (n, _) => format!("{}, plate {i} of {n}", d.title),
            };
            p.plates.iter().zip(1..).filter(|(_, i)| only.is_none_or(|o| o == *i)).map(|(x, i)| (Some(i), title(i, &x.names), x.minutes, x.grams, x.names.clone())).collect()
        }
        None => vec![(None, d.title.clone(), s.minutes, s.grams, vec![])],
    };
    if plates.is_empty() {
        bail!("This print has no plate {} any more. Queue the whole print again.", only.unwrap_or(1));
    }
    app.change(|a| {
        for (plate, title, minutes, grams, parts) in (0..copies.clamp(1, 50)).flat_map(|_| plates.clone()) {
            let id = uuid::Uuid::new_v4().simple().to_string();
            a.queue.push(Job {
                file: file_name(&title, n, &id),
                id,
                design: design.into(),
                version: n,
                plate,
                parts,
                title,
                printer: printer.into(),
                state: JobState::Waiting,
                added_at: chrono::Utc::now(),
                started_at: None,
                ended_at: None,
                minutes,
                grams,
                sent: 0.0,
                error: None,
            });
        }
    });
    Ok(())
}

/// What a plate is printed with when everything on it has one colour: that colour, and no paint.
pub fn in_ink(o: &SliceOptions, paint: &[String], ink: Option<u8>) -> (SliceOptions, Vec<String>) {
    let mut o = o.clone();
    match ink {
        None => return (o, paint.to_vec()),
        Some(0) => {}
        Some(k) => {
            if let Some(c) = paint.get(k as usize - 1) {
                o.colour = c.clone();
            }
        }
    }
    (o, vec![])
}

/// Where the files of one plate are.
pub fn plate_dir(version: std::path::PathBuf, plate: Option<u32>) -> std::path::PathBuf {
    match plate {
        Some(i) => version.join("plates").join(i.to_string()),
        None => version,
    }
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
                // Asking took a moment, in which the person may have taken their yes back.
                let Some(p) = app.printer(&id) else { return };
                if !live.filaments.is_empty() && live.filaments != p.spools {
                    let spools = live.filaments.clone();
                    app.change(|a| {
                        if let Some(p) = a.printers.iter_mut().find(|p| p.id == id) {
                            p.spools = spools;
                        }
                    });
                }
                follow(&app, &p, &live);
                // Whoever started it, something is on the plate now. After an error nobody knows.
                if p.plate_clear && matches!(live.state.as_str(), "printing" | "paused" | "error") {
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
            (p.plate_clear, p.clear_for) = (false, None);
        }
    });
}

fn publish(app: &App, id: &str, live: Live) {
    let before = app.live.lock().insert(id.into(), live.clone());
    // An idle printer says the same every second. Windows only need to hear what is new.
    if before.as_ref() != Some(&live) {
        app.emit("live", serde_json::json!({ "id": id, "live": live }));
    }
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
        // Right after a start this can still be about the print before it.
        "cancelled" if live.file == job.file || (ours && !fresh) => Some((JobState::Cancelled, None)),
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
        if let Some(e) = &error {
            tracing::warn!("a print stopped: {e}");
        }
        let next = app.change(|a| {
            if let Some(j) = a.queue.iter_mut().find(|j| j.id == job.id) {
                (j.state, j.error, j.ended_at) = (state, error, Some(chrono::Utc::now()));
                if state == JobState::Done {
                    let j = j.clone();
                    a.totals.get_or_insert_default().add(&j);
                }
            }
            a.queue.iter().find(|j| j.printer == p.id && j.state == JobState::Waiting).map(|j| j.title.clone())
        });
        app.emit("finished", serde_json::json!({ "title": job.title, "state": state, "printer": p.name, "next": next }));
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
    mine().find(|j| j.state == JobState::Waiting && Some(&j.id) == p.clear_for.as_ref()).cloned()
}

async fn send(app: &Shared, p: &Printer, live: &Live, job: Job) {
    edit_job(app, &job.id, |j| j.state = JobState::Sending);
    let stop = tokio_util::sync::CancellationToken::new();
    app.sending.lock().insert(job.id.clone(), stop.clone());
    let r = async {
        let v = app.version(&job.design, job.version).context("That design is gone")?;
        crate::scan::ensure_printable(app,&job.design,&v)?;
        let cut = v.slice.context("The sliced file is gone. Slice it again.")?.options;
        // The person may have changed what kind of printer this is after it was queued.
        if cut.machine != p.machine {
            bail!("This was sliced for {}, not {}. Slice it again for this printer.", cut.machine, p.machine);
        }
        let material = cut.material;
        let ink = v.parts.as_ref().and_then(|p| p.plates.get(job.plate? as usize - 1)?.ink);
        let (options, paint) = in_ink(&v.options, &v.paint, ink);
        let tools = printers::toolheads(p, live, &options, &paint)?;
        let p = &Printer { tool: tools[0], ..p.clone() };
        if let Some(why) = printers::wrong_filament(p, live, &material) {
            bail!("{why}");
        }
        let file = plate_dir(app.folder(&job.design, job.version), job.plate).join("print.gcode");
        let (a, id) = (app.clone(), job.id.clone());
        let last = std::sync::atomic::AtomicU32::new(0);
        let up = printers::upload(app, &p.link, &file, &job.file, move |x| {
            let pct = (x * 50.0) as u32;
            if last.swap(pct, std::sync::atomic::Ordering::Relaxed) != pct {
                a.emit("sending", serde_json::json!({ "id": id, "sent": x }));
            }
        });
        let name = tokio::select! {
            r = up => r?,
            _ = stop.cancelled() => bail!("Cancelled"),
        };
        // The upload takes a while, in which someone may have used the printer.
        let now = printers::status(app, &p.link).await?;
        if !matches!(now.state.as_str(), "idle" | "done" | "cancelled") {
            bail!("The printer got busy with something else");
        }
        if let Some(why) = printers::wrong_filament(p, &now, &material) {
            bail!("{why}");
        }
        crate::scan::ensure_printable(app,&job.design,&app.version(&job.design,job.version).context("That design is gone")?)?;
        if app.change(|s| claim(s, &p.id, &job.id, &name)) {
            printers::start(app, p, &name, &tools).await?;
        }
        anyhow::Ok(())
    }
    .await;
    app.sending.lock().remove(&job.id);
    if let Err(e) = r {
        tracing::warn!("a print did not start: {e:#}");
        app.change(|s| failed(s, &p.id, &job.id, format!("{e:#}")));
    }
}

/// The last look before a print starts: is it still wanted, and does the yes for the plate still stand, and was it about
/// this print? Takes the yes, so from here on the plate counts as used, even if the start fails halfway.
fn claim(s: &mut Saved, printer: &str, job: &str, file: &str) -> bool {
    let Some(j) = s.queue.iter_mut().find(|j| j.id == job && j.state == JobState::Sending) else { return false };
    let clear = s.printers.iter_mut().find(|p| p.id == printer).is_some_and(|p| {
        let yes = p.plate_clear && p.clear_for.as_deref() == Some(job);
        if yes {
            (p.plate_clear, p.clear_for) = (false, None);
        }
        yes
    });
    if clear {
        (j.state, j.file, j.started_at, j.sent) = (JobState::Printing, file.into(), Some(chrono::Utc::now()), 1.0);
    } else {
        (j.state, j.sent) = (JobState::Waiting, 0.0);
    }
    clear
}

/// A yes counts for one print. When that one fails, the next has to ask again.
fn failed(s: &mut Saved, printer: &str, job: &str, why: String) {
    if let Some(p) = s.printers.iter_mut().find(|p| p.id == printer) {
        p.plate_clear = false;
    }
    // Someone may have cancelled it in the meantime. Then it stays cancelled.
    if let Some(j) = s.queue.iter_mut().find(|j| j.id == job && matches!(j.state, JobState::Sending | JobState::Printing)) {
        (j.state, j.error, j.ended_at) = (JobState::Failed, Some(why), Some(chrono::Utc::now()));
    }
}

pub async fn cancel(app: &App, id: &str) -> Result<()> {
    let find = || app.saved.lock().queue.iter().find(|j| j.id == id).cloned().context("That job is gone");
    let mut job = find()?;
    if job.state == JobState::Sending {
        let stopped = app.change(|s| {
            let still = s.queue.iter().any(|j| j.id == id && j.state == JobState::Sending);
            if still {
                failed(s, &job.printer, id, String::new());
                if let Some(j) = s.queue.iter_mut().find(|j| j.id == id) {
                    (j.state, j.error) = (JobState::Cancelled, None);
                }
            }
            still
        });
        if stopped {
            if let Some(t) = app.sending.lock().get(id) {
                t.cancel();
            }
            return Ok(());
        }
        // It started in this very moment, so it has to be stopped as a print.
        job = find()?;
    }
    let mut note = None;
    if let (JobState::Printing, Some(p)) = (job.state, app.printer(&job.printer)) {
        let live = app.live.lock().get(&p.id).cloned().unwrap_or(Live { state: "offline".into(), ..Default::default() });
        let fresh = job.started_at.is_some_and(|t| chrono::Utc::now() - t < chrono::Duration::seconds(20));
        let running = matches!(live.state.as_str(), "printing" | "paused");
        // Never stops a print that somebody else started after this one.
        if (running && (live.file == job.file || live.file.is_empty())) || (fresh && !running && live.state != "offline") {
            printers::action(app, &p, "cancel").await?;
        } else if live.state == "offline" {
            // Otherwise a printer that never comes back would hold this job forever.
            note = Some("The printer did not answer, so it may still be printing. Check it yourself.".to_string());
        }
    }
    if matches!(job.state, JobState::Printing | JobState::Waiting) {
        app.change(|s| {
            if let Some(j) = s.queue.iter_mut().find(|j| j.id == id) {
                (j.state, j.error, j.ended_at) = (JobState::Cancelled, note, Some(chrono::Utc::now()));
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(clear: bool, state: JobState) -> Saved {
        let mut s = Saved::default();
        s.printers.push(Printer { id: "p".into(), name: "p".into(), link: Link::Virtual, machine: "Snapmaker U1 (0.4 nozzle)".into(), tool: 0, plate_clear: clear, clear_for: clear.then(|| "a".into()), spools: vec![] });
        for id in ["a", "b"] {
            s.queue.push(Job { id: id.into(), design: "d".into(), version: 1, plate: None, parts: vec![], title: "Cube".into(), printer: "p".into(), file: "x".into(), state: if id == "a" { state } else { JobState::Waiting }, added_at: chrono::Utc::now(), started_at: None, ended_at: None, minutes: 1, grams: 1.0, sent: 0.5, error: None });
        }
        s
    }

    #[test]
    fn a_yes_counts_for_one_print() {
        let mut s = saved(true, JobState::Sending);
        assert!(claim(&mut s, "p", "a", "f"));
        assert!(s.queue[0].state == JobState::Printing && !s.printers[0].plate_clear);

        // Failing on the way takes the yes with it, so the next print cannot start on its own.
        let mut s = saved(true, JobState::Sending);
        failed(&mut s, "p", "a", "no network".into());
        assert!(s.queue[0].state == JobState::Failed && !s.printers[0].plate_clear && s.queue[1].state == JobState::Waiting);
    }

    #[test]
    fn a_yes_does_not_move_to_another_job() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(dir.path().into()).unwrap();
        let live = Live { state: "idle".into(), ..Default::default() };
        let fresh = || app.change(|a| {
            let s = saved(true, JobState::Waiting);
            (a.printers, a.queue) = (s.printers, s.queue);
        });
        let starts = || next(&app, &app.printer("p").unwrap(), &live).map(|j| j.id);
        fresh();
        assert_eq!(starts().as_deref(), Some("a"));
        // The job is taken away: the one behind it has to ask by itself.
        app.change(|a| a.queue.retain(|j| j.id != "a"));
        assert!(starts().is_none() && !app.printer("p").unwrap().plate_clear);
        // Another one is put in front.
        fresh();
        reorder(&app, "b", Some("a"));
        assert!(starts().is_none() && !app.printer("p").unwrap().plate_clear);
    }

    #[test]
    fn a_yes_for_the_next_print_does_not_start_the_one_on_its_way() {
        let mut s = saved(true, JobState::Sending);
        s.printers[0].clear_for = Some("b".into());
        assert!(!claim(&mut s, "p", "a", "f"));
        assert!(s.queue[0].state == JobState::Waiting && s.printers[0].plate_clear);
    }

    #[test]
    fn a_yes_taken_back_during_the_upload_stops_the_start() {
        let mut s = saved(false, JobState::Sending);
        assert!(!claim(&mut s, "p", "a", "f"));
        assert!(s.queue[0].state == JobState::Waiting);
        // Cancelled during the upload: neither started nor turned into a failure later.
        let mut s = saved(true, JobState::Cancelled);
        assert!(!claim(&mut s, "p", "a", "f"));
        failed(&mut s, "p", "a", "late".into());
        assert!(s.queue[0].state == JobState::Cancelled && s.queue[0].error.is_none());
    }
}
