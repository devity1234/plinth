//! Prompt in, printable file out: design, three quality checks, repair, slice, queue.

use crate::{audit, scan, agents, checks, devices, fit, mesh::Mesh, model::*, paint::Paint, printers, queue, render, slicer, snug, split, store::*, tools};
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const RUNNER: &str = include_str!("../runtime/run_model.py");
/// Exact shapes of devices, and the cases made from them. They lie next to the runner.
const FITTING: &str = include_str!("../runtime/fitting.py");
const DESIGNER: &str = include_str!("../runtime/designer.md");
const REVIEWER: &str = include_str!("../runtime/reviewer.md");

pub fn blank_version(n: u32, prompt: String, kind: Kind, engine: Engine, pick: Option<Pick>, options: SliceOptions) -> Version {
    Version {
        scan: None,
        n,
        parent: None,
        prompt,
        kind,
        engine,
        pick,
        created_at: chrono::Utc::now(),
        status: Status::Working,
        stages: STAGES.iter().map(|id| Stage { id: id.to_string(), state: StageState::Idle, detail: String::new(), checks: vec![] }).collect(),
        attempt: 0,
        notes: String::new(),
        params: vec![],
        stats: None,
        issues: vec![],
        options,
        paint: vec![],
        why: String::new(),
        slice: None,
        build: vec![],
        fits: vec![],
        rim: false,
        parts: None,
        approved: false,
        auto_print: None,
        images: vec![],
        log: vec![],
        error: None,
    }
}

/// Starts (or restarts) the work on a version in the background.
pub fn spawn(app: &Shared, design: &str, n: u32, from: From) {
    let (app, design) = (app.clone(), design.to_string());
    let key = format!("{design}/{n}");
    let stop = CancellationToken::new();
    if let Some(old) = app.running.lock().insert(key.clone(), stop.clone()) {
        old.cancel();
    }
    app.edit_version(&design, n, |v| {
        v.status = Status::Working;
        v.error = None;
        if let Some(s) = &mut v.scan {
            if from == From::Start {
                s.audit_summary = None;
                s.percent = 15;
                s.phase = "starting".into();
                v.auto_print = None;
            }
        }
        let first = if from == From::Slice { 4 } else { 0 };
        for s in &mut v.stages[first..] {
            (s.state, s.checks) = (StageState::Idle, vec![]);
            s.detail.clear();
        }
        v.slice = None;
        v.parts = None;
        // A new shape needs a new look. Other print settings do not.
        v.approved &= from == From::Slice;
    });
    tokio::spawn(async move {
        let job = Job {
            app: app.clone(),
            id: design.clone(),
            n,
            stop: stop.clone(),
        };
        scan::progress(&app, &design, n, "starting", 15, "Starting scan checks");
        let result = tokio::select! {
            r = job.run(from) => Some(r),
            _ = stop.cancelled() => None,
        };
        // A newer run of the same version owns the state now.
        if stop.is_cancelled() && app.running.lock().get(&key).is_some_and(|t| !t.is_cancelled()) {
            return;
        }
        app.running.lock().remove(&key);
        match result {
            Some(Ok(())) => {}
            Some(Err(e)) => job.end(Status::Failed, Some(format!("{e:#}"))),
            None => job.end(Status::Cancelled, None),
        }
        if let Ok(v) = job.get() {
            if v.scan.is_some() {
                let (phase, pct, detail) = match v.status {
                    Status::Review => ("review", 0, "Owner review required"),
                    Status::Failed => ("failed", 0, "Processing failed. Check the paired desktop."),
                    Status::Cancelled => ("cancelled", 0, "Processing cancelled"),
                    _ => ("done", 100, "Ready for approval"),
                };
                job.edit(|v| {
                    if let Some(s) = &mut v.scan {
                        s.phase = phase.into();
                        s.percent = s.percent.max(pct);
                    }
                });
                scan::progress(&app, &design, n, phase, pct, detail);
            }
        }
    });
}

#[derive(Clone, Copy, PartialEq)]
pub enum From {
    Start,
    /// Keep the model: only slice.
    Slice,
}

struct Job {
    app: Shared,
    id: String,
    n: u32,
    stop: CancellationToken,
}

#[derive(Deserialize)]
struct Review {
    pass: bool,
    #[serde(default)]
    score: f32,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    issues: Vec<Issue>,
}

/// Areas a script wants in another colour: the file with each shape and the number of its colour.
#[derive(Default)]
struct Wish {
    colours: Vec<String>,
    shapes: Vec<(String, usize)>,
    /// The colour of every part of a build.
    parts: Vec<usize>,
}

struct Reply {
    title: String,
    engine: Engine,
    notes: String,
    print: slicer::Choice,
    why: String,
    script: String,
}

impl Job {
    fn edit(&self, f: impl FnOnce(&mut Version)) {
        self.app.edit_version(&self.id, self.n, f);
    }
    fn get(&self) -> Result<Version> {
        self.app.version(&self.id, self.n).context("This design was deleted")
    }
    fn dir(&self) -> PathBuf {
        self.app.folder(&self.id, self.n)
    }
    fn log(&self, line: impl Into<String>) {
        let line = line.into();
        self.edit(|v| {
            v.log.push(line);
            let extra = v.log.len().saturating_sub(60);
            v.log.drain(..extra);
        });
    }
    fn stage(&self, id: &str, state: StageState, detail: impl Into<String>, list: Vec<checks::Check>) {
        let detail = detail.into();
        let pct = match id {
            "model" => 56,
            "mesh" => 65,
            "print" => 70,
            "angles" => 82,
            "slice" => 92,
            _ => 55,
        };
        scan::progress(&self.app, &self.id, self.n, id, pct, "Checking scan model");
        self.edit(|v| {
            if let Some(s)=&mut v.scan {s.phase=id.into();s.percent=s.percent.max(pct);}
            if let Some(s) = v.stages.iter_mut().find(|s| s.id == id) {
                (s.state, s.detail, s.checks) = (state, detail, list);
            }
        });
    }
    fn end(&self, status: Status, error: Option<String>) {
        if let (Status::Failed, Some(e)) = (status, &error) {
            tracing::warn!("a design did not work: {e}");
        }
        self.edit(|v| {
            v.status = status;
            v.error = error.clone();
            // A yes was for a print that did not come about. Trying again must not send it off without a new one.
            v.approved = false;
            for s in &mut v.stages {
                if s.state == StageState::Running {
                    s.state = if status == Status::Cancelled { StageState::Idle } else { StageState::Failed };
                    if let Some(e) = &error {
                        s.detail = e.clone();
                    }
                }
            }
        });
    }

    async fn run(&self, from: From) -> Result<()> {
        std::fs::create_dir_all(self.dir())?;
        if from == From::Slice {
            return self.slice().await;
        }
        let initial = self.get()?;
        if !scan::prepare(&self.app, &self.id, &initial, &self.stop).await? {
            self.edit(|v| {
                if let Some(s) = &mut v.scan {
                    s.requires_owner_action = true;
                }
            });
            self.end(
                Status::Review,
                Some("Choose a provider and approve processing of this scan revision.".into()),
            );
            return Ok(());
        }
        let v = self.get()?;
        let scripted = matches!(v.kind, Kind::Prompt | Kind::Edit | Kind::Remix);
        let tries = if scripted { self.app.settings().max_attempts.clamp(1, 8) } else { 1 };
        let mut best = None;
        let mut feedback = String::new();
        for attempt in 1..=tries {
            self.edit(|v| {
                v.attempt = attempt;
                v.issues.clear();
                for s in &mut v.stages {
                    (s.state, s.checks) = (StageState::Idle, vec![]);
                    s.detail.clear();
                }
            });
            // Supports that are hard to take off are worth another try, but not all of them.
            let strict = scripted && attempt < tries && attempt <= 2;
            let result = self.attempt(&v, scripted, strict, &feedback).await;
            if result.is_err() && best.is_some() { break; }
            match result? {
                None => return self.slice().await,
                Some(problem) => {
                    self.log(format!("Attempt {attempt}: {}", problem.lines().next().unwrap_or("needs work")));
                    feedback = problem;
                    if scripted && v.scan.is_some() && scan::Candidate::consider(&mut best, &self.app, &self.id, self.get()?)? {
                        break;
                    }
                }
            }
        }
        if let Some(candidate) = best {
            candidate.restore(&self.app, &self.id)?;
        }
        // A model that was never built has nothing to review.
        if !self.dir().join("model.stl").is_file() {
            bail!("The AI could not build a working model in {tries} tries. {}", feedback.lines().last().unwrap_or(""));
        }
        self.end(Status::Review, None);
        Ok(())
    }

    /// One pass through design and checks. Some(problem) means it needs another go.
    async fn attempt(&self, first: &Version, scripted: bool, strict: bool, feedback: &str) -> Result<Option<String>> {
        let dir = self.dir();
        // ---- the model
        if scripted {
            self.stage("model", StageState::Running, if feedback.is_empty() { "Designing" } else { "Fixing what the checks found" }, vec![]);
            let r = self.design(first, feedback).await?;
            std::fs::write(dir.join("model.py"), &r.script)?;
            let base_title = first.kind != Kind::Edit;
            let profiles = slicer::load(&self.app).ok();
            let spools = printers::spools(&self.app, first.auto_print.as_deref(), &first.options.machine);
            // Asked before the edit, which must never read the designs itself: they are locked while it runs.
            let case = self.case_for(first).is_some();
            self.edit(|v| {
                (v.engine, v.notes) = (r.engine, r.notes.clone());
                if let Some(p) = &profiles {
                    let before = v.options.clone();
                    slicer::choose(p, &mut v.options, &r.print);
                    // A case that has to stretch is worth loading another spool for. For anything else it is what is there.
                    let stretch = case && snug::is_soft(&v.options.material);
                    if !stretch || spools.iter().any(|s| snug::is_soft(&s.material)) {
                        printers::use_loaded(p, &mut v.options, &spools);
                    }
                    // A reason without a choice of its own would only confuse.
                    let chose = v.options != before || v.options.auto_material || v.options.auto_colour || (v.options.goal != Goal::Normal && !v.options.by_hand);
                    v.why = if chose { r.why.clone() } else { String::new() };
                }
            });
            if base_title && !r.title.is_empty() {
                self.app.edit_design(&self.id, |d| d.title = r.title.clone());
            }
            self.stage("model", StageState::Running, "Building the shape", vec![]);
        } else {
            self.stage("model", StageState::Running, if first.kind == Kind::Import { "Reading the file" } else { "Rebuilding with your sizes" }, vec![]);
        }
        if first.kind != Kind::Import {
            if let Err(e) = self.build().await {
                let e = format!("{e:#}");
                if !scripted {
                    bail!("{e}");
                }
                self.stage("model", StageState::Failed, e.clone(), vec![]);
                return Ok(Some(format!("The script did not run.\n{e}")));
            }
        }
        let (d, wish, plan, guests) = (dir.clone(), self.script_colours()?, self.get()?.build, self.get()?.fits.len());
        let sculpted = self.get()?.engine == Engine::Blender;
        let deep = if sculpted { 0.5 } else { 0.05 };
        let (mesh, painted, plan, guests, off) = tokio::task::spawn_blocking(move || -> Result<_> {
            let path = d.join("model.stl");
            let (mut m, plan) = load_build(&path, plan)?;
            let (lo, hi) = m.bounds();
            let off = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, lo[2]];
            m.settle();
            m.save_stl(&path)?;
            let mut shapes = vec![];
            for (file, colour) in &wish.shapes {
                let mut s = Mesh::load(&d.join(file))?;
                s.v.iter_mut().for_each(|p| *p = crate::mesh::sub(*p, off));
                shapes.push((*colour, s));
            }
            // They were made at the place where the script put them.
            let guests = (1..=guests).map(|i| {
                let mut g = Mesh::load(&d.join(format!("guest{i}.stl")))?;
                g.v.iter_mut().for_each(|p| *p = crate::mesh::sub(*p, off));
                Ok(g)
            }).collect::<Result<Vec<_>>>()?;
            let part = |i: usize| plan.iter().position(|c| (c.from as usize..(c.from + c.count) as usize).contains(&i));
            let base = |i: usize| part(i).and_then(|k| wish.parts.get(k)).copied().unwrap_or(0);
            let faces = if wish.colours.is_empty() { Default::default() } else { crate::paint::from_shapes(&m, &shapes, deep, &base) };
            if faces.is_empty() {
                return Ok((m, None, plan, guests, off));
            }
            let p = Paint { colours: wish.colours, faces, model: crate::paint::fingerprint(&path)? };
            write_atomic(&d.join("paint.json"), &serde_json::to_vec(&p)?)?;
            Ok((m, Some(p.colours), plan, guests, off))
        })
        .await??;
        self.edit(|v| v.build = plan.clone());
        let mesh = std::sync::Arc::new(mesh);
        match painted {
            Some(colours) => self.edit(|v| v.paint = colours),
            // Paint sticks to the triangles it was put on, so it only survives if the same model came out again.
            None if crate::paint::load(&dir).is_none() => self.edit(|v| v.paint.clear()),
            None => {}
        }
        let (m, d, colour) = (mesh.clone(), dir.clone(), self.get()?.options.colour);
        tokio::task::spawn_blocking(move || render::write_thumb(&d, Some(&m), &colour)).await??;
        let s = mesh.size();
        let count = if plan.is_empty() { String::new() } else { format!(", {}", some(plan.len(), "part")) };
        self.stage("model", StageState::Passed, format!("{:.0} × {:.0} × {:.0} mm{count}", s[0], s[1], s[2]), vec![]);

        // ---- check 1: is it a sound solid
        self.stage("mesh", StageState::Running, "", vec![]);
        let (m, plan2) = (mesh.clone(), plan.clone());
        let list = tokio::task::spawn_blocking(move || if plan2.is_empty() { checks::mesh_checks(&m) } else { each_part(&m, &plan2, |_, m| checks::mesh_checks(&m)) }).await?;
        let mesh_problem = self.judge("mesh", &list);

        // ---- check 2: will it print
        self.stage("print", StageState::Running, "", vec![]);
        // Without the slicer's profiles, assume the U1 so the checks still mean something.
        let bed = slicer::load(&self.app).and_then(|p| p.bed(&first.options.machine)).unwrap_or(checks::Bed { size: [264.0, 264.0, 270.0], nozzle: 0.4 });
        let (m, sound, rim) = (mesh.clone(), mesh_problem.is_none(), first.rim);
        let (list, stats, plan) = tokio::task::spawn_blocking(move || {
            if plan.is_empty() {
                let (mut list, mut stats) = checks::print_checks(&m, bed, strict);
                if rim {
                    // Bridges over the openings may sag a little in a test. Picking supports out of it would spoil the fit.
                    stats.needs_supports = false;
                    list.retain(|c| c.name != "Supports");
                }
                (list, stats, plan)
            } else {
                check_build(&m, plan, bed, strict, !sculpted, sound)
            }
        })
        .await?;
        let now = self.get()?;
        let plastic = slicer::plastic(&now.options.material);
        let (m, asked) = (mesh.clone(), now.fits.clone());
        let (mut list, mut fits) = (list, vec![]);
        for (a, f) in tokio::task::spawn_blocking(move || {
            let shapes = asked.iter().zip(&guests).filter_map(|(f, g)| Some((devices::shape(&f.name)?, f.case, g)));
            shapes.map(|(s, case, g)| snug::measure(&m, g, s, case, &plastic)).collect::<Vec<_>>()
        })
        .await? {
            list.extend(a);
            fits.push(f);
        }
        if let Some(s) = self.case_for(first).filter(|_| scripted && !fits.iter().any(|f| f.case)) {
            list.push(checks::check(&format!("Fits the {}", s.name), checks::Level::Fail, format!("Its exact shape is known. Start from case(\"{}\", ...) and decorate that, so that it really fits", s.name)));
        }
        let case_repair = snug::repair_feedback(&fits);
        self.edit(|v| (v.stats, v.build, v.fits) = (Some(stats.clone()), plan.clone(), fits));
        if let Some(s) = &first.scan {
            let (_, reference) = scan::paths(&self.app, &self.id, s)?;
            let (m, d, stop) = (mesh.clone(), dir.clone(), self.stop.clone());
            let url = format!("/api/designs/{}/{}/audit/heatmap", self.id, self.n);
            let direct = first.kind == Kind::Import;
            let report = tokio::task::spawn_blocking(move || audit::run(&reference, &d, &m, off, direct, &url, &stop)).await??;
            let level = match report["verdict"].as_str() {
                Some("fail") => checks::Level::Fail,
                Some("pass") => checks::Level::Ok,
                _ => checks::Level::Warn,
            };
            let mut detail = format!(
                "Agreement with observed scan: {}. Physical accuracy unverified. ",
                report["scorePct"]
                    .as_f64()
                    .map_or_else(|| "see fit or support report".into(), |p| format!("{p:.2}%"))
            );
            for issue in report["issues"].as_array().into_iter().flatten().take(6) {
                detail.push_str(issue["detail"].as_str().unwrap_or_default());
                detail.push(' ');
            }
            let summary = serde_json::json!({"kind":report["kind"],"verdict":report["verdict"],"scorePct":report["scorePct"],"runId":report["runId"],"modelSha256":report["modelSha256"],"detail":detail});
            self.edit(|v| {
                if let Some(s) = &mut v.scan {
                    s.audit_summary = Some(summary);
                    s.phase = "audit".into();
                    s.percent = s.percent.max(78);
                }
            });
            scan::progress(&self.app, &self.id, self.n, "audit", 78, "Measured against observed scan");
            list.push(checks::check("1:1 metrology", level, detail));
        }
        let mut print_problem = self.judge("print", &list);
        if let Some(extra) = case_repair {
            match &mut print_problem {
                Some(p) => {
                    p.push_str("\n\n");
                    p.push_str(&extra);
                }
                None => print_problem = Some(extra),
            }
        }
        if let Some(p) = mesh_problem.into_iter().chain(print_problem).reduce(|a, b| format!("{a}\n{b}")) {
            return Ok(Some(p));
        }

        // ---- check 3: every angle
        self.stage("angles", StageState::Running, "Taking pictures from 18 angles", vec![]);
        let (m, d) = (mesh.clone(), dir.clone());
        let sheets = tokio::task::spawn_blocking(move || -> Result<_> {
            let mut sheets = render::write_views(&m, &d.join("views"), crate::paint::load(&d).as_ref())?;
            let apart = d.join("views/parts.png");
            let _ = std::fs::remove_file(&apart);
            if !plan.is_empty() {
                let list: Vec<_> = plan.iter().map(|c| (part_of(&m, c), c.into.unwrap_or([0.0; 3]))).collect();
                render::write_apart(&list, &apart)?;
                sheets.push("parts.png".into());
            }
            Ok(sheets)
        })
        .await??;
        let permitted=first.scan.as_ref().is_none_or(|s|scan::consent(&self.app,&self.id,s).0);
        let Some(pick) = self.app.settings().reviewer.or(first.pick.clone()).filter(|_|permitted) else {
            self.stage("angles", StageState::Skipped, "Pick an AI to have every angle checked", vec![]);
            return Ok(None);
        };
        self.stage("angles", StageState::Running, "Looking at all 18 angles", vec![]);
        let review = self.review(&pick, &self.get()?, &stats, sheets.iter().map(|s| dir.join("views").join(s)).collect()).await?;
        self.edit(|v| v.issues = review.issues.clone());
        let detail = format!("{} ({:.0}/100)", review.summary, review.score);
        self.stage("angles", if review.pass { StageState::Passed } else { StageState::Failed }, detail, vec![]);
        if review.pass {
            return Ok(None);
        }
        let list: Vec<String> = review
            .issues
            .iter()
            .map(|i| {
                let names: Vec<&str> = i.views.iter().filter_map(|n| render::VIEWS.get(n.wrapping_sub(1)).map(|v| v.name)).collect();
                format!("- {} (seen from: {}). Fix: {}", i.problem, names.join(", "), i.fix)
            })
            .collect();
        Ok(Some(format!("Seen from every angle, the model was rejected: {}\n{}", review.summary, list.join("\n"))))
    }

    /// The shapes the script wants in other colours, matched to what is loaded. Colours that come out the same are one.
    fn script_colours(&self) -> Result<Wish> {
        let (v, dir) = (self.get()?, self.dir());
        #[derive(Deserialize)]
        struct Info {
            #[serde(default)]
            paint: Vec<String>,
            #[serde(default)]
            parts: Vec<Component>,
        }
        let mut w = Wish::default();
        if v.kind == Kind::Import {
            return Ok(w);
        }
        let info: Info = serde_json::from_slice(&std::fs::read(dir.join("info.json"))?)?;
        let loaded = printers::colours(&printers::spools(&self.app, v.auto_print.as_deref(), &v.options.machine), &v.options.material);
        // Parts in one colour get a plate for that colour, so there only the spools limit how many there can be.
        let heads = if info.paint.is_empty() { 8 } else { slicer::load(&self.app).map_or(1, |p| p.heads(&v.options.machine)) };
        let own = v.options.colour.to_uppercase();
        let number = |c: &str, w: &mut Wish, area: bool| {
            // Another area should stand out, so it takes the closest colour that the model does not have itself.
            // A whole part may well have the same one.
            let others: Vec<String> = loaded.iter().filter(|x| !area || **x != own).cloned().collect();
            let c = if loaded.is_empty() { c.to_uppercase() } else { printers::closest(&others, c).unwrap_or(own.clone()) };
            let known = w.colours.iter().position(|x| *x == c);
            // With no toolhead left it stays in the model's own colour.
            if c == own || (known.is_none() && w.colours.len() + 1 >= heads) {
                return 0;
            }
            known.unwrap_or_else(|| {
                w.colours.push(c);
                w.colours.len() - 1
            }) + 1
        };
        for (i, c) in info.paint.iter().enumerate().filter(|(_, c)| crate::paint::is_colour(c)) {
            let k = number(c, &mut w, true);
            w.shapes.push((format!("paint{}.stl", i + 1), k));
        }
        for p in &info.parts {
            let k = p.colour.as_deref().filter(|c| crate::paint::is_colour(c)).map_or(0, |c| number(c, &mut w, false));
            w.parts.push(k);
        }
        if w.colours.is_empty() {
            w.shapes.clear();
        }
        Ok(w)
    }

    /// Records a measured check and returns what failed, worded for the AI.
    fn judge(&self, id: &str, list: &[checks::Check]) -> Option<String> {
        let bad: Vec<_> = list.iter().filter(|c| c.level == checks::Level::Fail).collect();
        let warn = list.iter().filter(|c| c.level == checks::Level::Warn).count();
        let detail = match (bad.len(), warn) {
            (0, 0) => format!("All {} passed", list.len()),
            (0, w) => format!("Passed with {w} note{}", if w == 1 { "" } else { "s" }),
            (b, _) => format!("{b} of {} failed", list.len()),
        };
        self.stage(id, if bad.is_empty() { StageState::Passed } else { StageState::Failed }, detail, list.to_vec());
        (!bad.is_empty()).then(|| bad.iter().map(|c| format!("- {}: {}", c.name, c.detail)).collect::<Vec<_>>().join("\n"))
    }

    /// The phone this design is a case for, whichever of the requests said so.
    fn case_for(&self, v: &Version) -> Option<&'static devices::Shape> {
        devices::wants_case(&self.story(v).join("\n"))
    }

    fn story(&self, v: &Version) -> Vec<String> {
        history(&self.app, &self.id, v).0
    }

    async fn design(&self, v: &Version, feedback: &str) -> Result<Reply> {
        let pick = v.pick.clone().context("Pick an AI first")?;
        let dir = self.dir();
        let story = self.story(v);
        // An earlier try may have changed the settings, so they are read again.
        let mut q = self.printing(&self.get()?);
        let sizes = devices::facts(&story.join("\n"));
        if !sizes.is_empty() {
            q += &format!("\nReal sizes in mm, measured by the makers. Use exactly these:\n- {}\n\n", sizes.join("\n- "));
        }
        let has_base = dir.join("base.stl").is_file();
        let engine = if has_base { Engine::Blender } else { v.engine };
        match engine {
            Engine::Cad => q += "Use ENGINE: cad.\n",
            Engine::Blender => q += "Use ENGINE: blender.\n",
            _ => q += "Choose the engine that suits the object.\n",
        }
        if tools::cad_python(&self.app).is_none() {
            q += "Only the blender engine is installed.\n";
        } else if tools::blender(&self.app).is_none() {
            q += "Only the cad engine is installed.\n";
        }
        if story.len() > 1 {
            q += "\nWhat was asked for earlier:\n";
            for s in &story[..story.len() - 1] {
                q += &format!("- {s}\n");
            }
        }
        if has_base {
            q += "\nThe person's own model is in the scene as the object `base`, standing on z = 0 and centred. The first pictures show it.\n";
        }
        let script = dir.join("model.py");
        let mut images: Vec<PathBuf> = vec![];
        if script.is_file() {
            q += &format!("\nThe current script:\n```python\n{}\n```\n", std::fs::read_to_string(&script)?);
        }
        // Show the AI what its script made, not only the words of the reviewer.
        let sheets = dir.join("views");
        for s in ["sheet1.png", "sheet2.png"] {
            if sheets.join(s).is_file() {
                images.push(sheets.join(s));
            }
        }
        if !images.is_empty() {
            q += "\nThe first two pictures show the current model from 18 numbered angles.\n";
            if sheets.join("parts.png").is_file() {
                images.push(sheets.join("parts.png"));
                q += "The third shows its parts pulled apart, numbered in the order of `parts`.\n";
            }
        }
        images.extend(v.images.iter().map(|n| dir.join(n)));
        if !v.images.is_empty() {
            q += &format!("\nThe last {} picture(s) are references from the person.\n", v.images.len());
        }
        if feedback.is_empty() {
            q += &format!("\nWhat they want now: {}\n", v.prompt);
            if script.is_file() {
                q += "\nChange the current script to do this. Keep everything they did not ask to change. Make the change clearly visible, not timid. Reply with the whole new script.";
            }
        } else {
            q += &format!("\nWhat they want: {}\n\nYour script was run and checked, and this has to be fixed:\n{feedback}\n\nFix the cause. Reply with the whole corrected script.", v.prompt);
        }
        scan::enrich(&self.app,&self.id,&self.get()?,&mut q,&mut images)?;
        let (app, id, n) = (self.app.clone(), self.id.clone(), self.n);
        let text = agents::ask(&self.app, &pick, DESIGNER, &q, &images, move |t| app.emit("stream", serde_json::json!({ "design": id, "version": n, "text": t }))).await?;
        let mut r = parse_reply(&text)?;
        if engine != Engine::Auto && engine != Engine::Import {
            r.engine = engine;
        }
        Ok(r)
    }

    /// How this will be printed, in words the AI can design for.
    fn printing(&self, v: &Version) -> String {
        let o = &v.options;
        let profiles = slicer::load(&self.app).ok();
        let bed = profiles.as_ref().and_then(|p| p.bed(&o.machine).ok()).unwrap_or(checks::Bed { size: [264.0, 264.0, 270.0], nozzle: 0.4 });
        let plastic = o.material.split('@').next().unwrap_or("PLA").trim();
        let line = bed.nozzle * 1.05;
        let mut q = format!(
            "Build space: {:.0} × {:.0} × {:.0} mm.\nPrint settings: {plastic}, {:.2} mm layers, {:.1} mm nozzle (one line is {line:.2} mm wide), {} around the outside, {}% infill{}.\n",
            bed.size[0], bed.size[1], bed.size[2],
            slicer::layer_of(&o.quality),
            bed.nozzle,
            if o.walls > 0 { format!("{} lines", o.walls) } else { "2 lines".into() },
            o.infill,
            if o.hollow { ", hollow inside (only thin branches hold up the top surfaces)" } else { "" }
        );
        q += match o.goal {
            Goal::Normal => "Goal: none. Design it the usual way.\n",
            Goal::Mix => "Goal: a good mix of little plastic, little time and enough strength.\n",
            Goal::Plastic => "Goal: save plastic. Use as few grams as the job allows.\n",
            Goal::Time => "Goal: save time. Make it print as fast as the job allows.\n",
            Goal::Strong => "Goal: strength. It has to take real loads.\n",
        };
        let tune = o.goal != Goal::Normal && !o.by_hand;
        let spools = printers::spools(&self.app, v.auto_print.as_deref(), &o.machine);
        let heads = profiles.as_ref().map_or(1, |p| p.heads(&o.machine));
        if !spools.is_empty() {
            let list: Vec<String> = spools.iter().map(|f| format!("{} in {}", f.material, f.colour.to_uppercase())).collect();
            q += &format!("In the printer now: {}. Nothing else can be printed with.\n", list.join("; "));
        }
        if o.auto_material {
            let mut kinds: Vec<String> = spools.iter().map(|f| f.material.clone()).collect();
            kinds.sort();
            kinds.dedup();
            if kinds.is_empty() {
                kinds = profiles.map(|p| slicer::plastics(&p, &o.machine)).filter(|k| !k.is_empty()).unwrap_or(vec!["PLA".into(), "PETG".into(), "TPU".into()]);
            }
            if self.case_for(v).is_some() && !kinds.iter().any(|k| snug::is_soft(k)) {
                q += "This is a phone case, which has to stretch over the phone. Choose TPU even though it is not loaded, and say in NOTES that a spool of TPU has to be put in.\n";
                kinds.push("TPU".into());
            }
            q += &format!("You choose the plastic. Possible: {}. If another one would really be better, still use the best of these and say in NOTES what to load instead.\n", kinds.join(", "));
        }
        if o.auto_colour {
            q += if spools.is_empty() { "You choose the colour: colour=#RRGGBB, one that suits the object.\n" } else { "You choose the colour: colour=#RRGGBB, one of those in the printer that has the plastic you chose.\n" };
        }
        if heads > 1 {
            // One print is one plastic, so what counts is how many colours there are of the same.
            let most = if o.auto_material { spools.iter().map(|f| printers::colours(&spools, &f.material).len()).max() } else { Some(printers::colours(&spools, &o.material).len()) };
            let limit = if spools.is_empty() { heads } else { heads.min(most.unwrap_or(1)) };
            q += &if limit < 2 {
                "Only one colour of a plastic is loaded, so leave out `paint`.\n".to_string()
            } else if o.several {
                format!("Print it in several colours: up to {limit} in total, all of the same plastic. Use `paint` for the areas that should stand out.\n")
            } else {
                format!("Up to {limit} colours of the same plastic are possible with `paint`. Use it only if the person asks for more than one colour.\n")
            };
        } else {
            q += "This printer has one colour per print, so leave out `paint`.\n";
        }
        if tune {
            q += "You choose the layer height, infill, walls and whether it is hollow. The settings above are the starting point for this goal.\n";
        }
        q += if o.auto_material || o.auto_colour || tune { "Give your choices in PRINT and the reason in WHY.\n" } else { "The person chose these settings. Design for them and leave out PRINT and WHY.\n" };
        if let Some(s) = v.parent.and_then(|n| self.app.version(&self.id, n)).and_then(|p| p.slice) {
            q += &format!("The version being changed took {} minutes and {:.0} g of plastic.\n", s.minutes, s.grams);
        }
        q
    }

    async fn build(&self) -> Result<()> {
        let v = self.get()?;
        let dir = self.dir();
        let blender = v.engine == Engine::Blender;
        let mut c = if blender {
            let mut c = tools::command(tools::blender(&self.app).context("Blender is not installed. Get it from blender.org.")?);
            c.args(["-b", "--factory-startup", "-noaudio", "-P"]);
            c
        } else {
            tools::command(tools::cad_python(&self.app).context("The CAD kernel is not installed. Install it in Settings.")?)
        };
        // One at a time from here on: they share the runner.
        let _turn = self.app.kernel.acquire().await?;
        let runner = self.app.dir.join("run_model.py");
        write_atomic(&runner, RUNNER.as_bytes())?;
        write_atomic(&self.app.dir.join("fitting.py"), FITTING.as_bytes())?;
        write_atomic(&self.app.dir.join("devices.json"), devices::TABLE.as_bytes())?;
        let mut overrides: serde_json::Map<String, serde_json::Value> =
            if v.kind == Kind::Resize { v.params.iter().map(|p| (p.key.clone(), p.value.into())).collect() } else { Default::default() };
        // Not sizes, but what a case has to know: how the plastic behaves, and whether only its rim is wanted.
        overrides.insert("_plastic".into(), slicer::plastic(&v.options.material).into());
        if v.rim {
            overrides.insert("_rim".into(), true.into());
        }
        std::fs::write(dir.join("sizes.json"), serde_json::to_vec(&overrides)?)?;
        let _ = std::fs::remove_file(dir.join("model.stl"));
        c.arg(&runner).args(["--", "model.py", "model.stl", "info.json", "sizes.json"]);
        if dir.join("base.stl").is_file() {
            c.arg("base.stl");
        }
        c.current_dir(&dir);
        // The script needs no secrets from the environment.
        for (k, _) in std::env::vars() {
            let k2 = k.to_uppercase();
            if ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"].iter().any(|s| k2.contains(s)) {
                c.env_remove(k);
            }
        }
        let out = tokio::time::timeout(Duration::from_secs(300), c.output()).await.context("Building the shape took longer than 5 minutes")??;
        if !dir.join("model.stl").is_file() || !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).to_string();
            let why = err.lines().rev().find_map(|l| l.split_once("PLINTH_ERROR ").map(|x| x.1.to_string()));
            bail!("{}", why.unwrap_or_else(|| err.trim().lines().last().unwrap_or("The modelling program stopped without a reason").to_string()));
        }
        #[derive(Deserialize)]
        struct Info {
            params: Vec<Param>,
            #[serde(default)]
            parts: Vec<Component>,
            #[serde(default)]
            fits: Vec<Fitted>,
        }
        let info: Info = serde_json::from_slice(&std::fs::read(dir.join("info.json"))?)?;
        self.edit(|v| (v.params, v.build, v.fits) = (info.params, info.parts, info.fits));
        Ok(())
    }

    async fn review(&self, pick: &Pick, v: &Version, stats: &checks::Stats, sheets: Vec<PathBuf>) -> Result<Review> {
        let story = self.story(v);
        let mut q = String::from("What the person asked for, oldest first:\n");
        for s in story.iter().filter(|s| !s.is_empty()) {
            q += &format!("- {s}\n");
        }
        if v.kind == Kind::Import && v.scan.is_none() {
            q += "- (they dropped in their own finished file; only check that nothing is broken)\n";
        }
        let sizes = devices::facts(&story.join("\n"));
        if !sizes.is_empty() {
            q += &format!("\nReal sizes in mm of what it has to fit:\n- {}\n", sizes.join("\n- "));
        }
        if !v.paint.is_empty() {
            q += &format!("\nIt prints in {} colours. Grey in the pictures is the model's own colour, {}. The coloured areas print in {}.\n", v.paint.len() + 1, v.options.colour, v.paint.join(", "));
        }
        q += &format!("\nMeasured: {:.1} × {:.1} × {:.1} mm, {:.1} cm³. {}\n\nThe pictures, by number:\n", stats.size[0], stats.size[1], stats.size[2], stats.volume_cm3, if v.build.is_empty() {
            "It is watertight and in one piece.".to_string()
        } else {
            let names: Vec<String> = v.build.iter().enumerate().map(|(i, c)| format!("{} {}", i + 1, c.name)).collect();
            format!("It is a build of {} parts that are printed separately and put together afterwards, so seams between them are meant to be there. That they fit was measured. The numbered pictures show it put together; the picture after them shows the parts pulled apart: {}.", names.len(), names.join(", "))
        });
        for (i, view) in render::VIEWS.iter().enumerate() {
            q += &format!("{}: {}\n", i + 1, view.name);
        }
        let mut images = sheets;
        if !v.images.is_empty() {
            images.extend(v.images.iter().map(|n| self.dir().join(n)));
            q += "\nThe pictures after the two numbered sheets are the person's references.\n";
        }
        scan::enrich(&self.app,&self.id,v,&mut q,&mut images)?;
        for again in [false, true] {
            let text = agents::ask(&self.app, pick, REVIEWER, &q, &images, |_| {}).await?;
            match parse_review(&text) {
                Ok(r) => return Ok(r),
                Err(e) if again => bail!("The reviewer's answer could not be read: {e}"),
                Err(_) => {}
            }
        }
        unreachable!()
    }

    async fn slice(&self) -> Result<()> {
        self.stage("slice", StageState::Running, "Slicing", vec![]);
        let mut v = self.get()?;
        scan::ensure_printable(&self.app,&self.id,&v)?;
        let stats = v.stats.clone().context("This model has not been measured yet")?;
        if v.scan.is_some() && tools::slicer(&self.app).is_none() {
            let why = "The scan and audit are ready. Install the slicer to continue.";
            self.stage("slice", StageState::Skipped, why, vec![]);
            self.end(Status::Review, Some(why.into()));
            return Ok(());
        }
        slicer::fit_options(&*slicer::load(&self.app)?, &mut v.options);
        let paint = (!v.paint.is_empty()).then(|| crate::paint::load(&self.dir())).flatten();
        if paint.is_none() && !v.paint.is_empty() {
            self.edit(|v| v.paint.clear());
        }
        let bed = slicer::load(&self.app)?.bed(&v.options.machine)?;
        let plates = self.dir().join("plates");
        if plates.exists() {
            std::fs::remove_dir_all(&plates)?;
        }
        // Several colours leave less of the plate: behind the model is where the nozzles are cleaned.
        let space = split::room(bed.size, 2);
        let clear = paint.is_none() || (stats.size[0] <= space[0] && stats.size[1] <= space[1]);
        let (slice, list, parts) = if v.build.is_empty() && clear && checks::fits(stats.size, bed) {
            let (slice, list) = slicer::slice(&self.app, &self.dir(), &v.options, &stats, paint.as_ref()).await?;
            (slice, list, None)
        } else {
            let (slice, list, parts) = self.slice_parts(&v, bed, paint).await?;
            (slice, list, Some(parts))
        };
        if checks::failed(&list) {
            self.stage("slice", StageState::Failed, "The printer file is not safe to print", list);
            self.end(Status::Review, None);
            return Ok(());
        }
        let detail = match &parts {
            Some(p) => format!("{} on {}", some(p.parts as usize, "part"), some(p.plates.len(), "plate")),
            None => format!("{} layers", slice.layers),
        };
        self.stage("slice", StageState::Passed, detail, list);
        self.edit(|v| {
            v.parts = parts;
            v.options = slice.options.clone();
            v.slice = Some(slice);
            v.status = if v.approved { Status::Ready } else { Status::Approve };
        });
        if !v.approved {
            let title = self.app.design(&self.id).map(|d| d.title).unwrap_or_default();
            self.app.emit("approve", serde_json::json!({ "id": self.id, "title": title }));
        }
        to_printer(&self.app, &self.id, self.n)
    }

    /// Lays out the parts of a build, cuts what is too large, and slices every plate on its own.
    async fn slice_parts(&self, v: &Version, bed: checks::Bed, paint: Option<Paint>) -> Result<(Slice, Vec<checks::Check>, Parts)> {
        let (o, plan) = (&v.options, v.build.clone());
        self.stage("slice", StageState::Running, if plan.is_empty() { "Cutting it into parts that fit your printer" } else { "Laying out the parts" }, vec![]);
        // Files of an earlier print in one piece would be of the wrong thing now.
        for f in ["print.gcode", "path.bin"] {
            let _ = std::fs::remove_file(self.dir().join(f));
        }
        let (dir, apart, planned) = (self.dir(), o.apart, !plan.is_empty());
        struct Ready {
            dir: PathBuf,
            stats: checks::Stats,
            paint: Option<Paint>,
            names: Vec<String>,
            ink: Option<u8>,
        }
        let (plates, mut parts) = tokio::task::spawn_blocking(move || -> Result<(Vec<Ready>, Parts)> {
            let soup = crate::mesh::stl_soup(&std::fs::read(dir.join("model.stl"))?)?;
            let whole = |from: usize, to: usize, c: Option<&Component>| -> Result<split::Whole> {
                Ok(split::Whole {
                    name: c.map(|c| c.name.clone()).unwrap_or_default(),
                    soup: soup.get(from..to).context("The model does not match its list of parts. Build it again.")?.to_vec(),
                    codes: paint.iter().flat_map(|p| p.faces.range(from as u32..to as u32)).map(|(i, c)| (i - from as u32, c.clone())).collect(),
                    down: c.and_then(|c| c.down),
                    into: c.and_then(|c| c.into).unwrap_or([0.0; 3]),
                    how: c.map(|c| c.how.clone()).unwrap_or_default(),
                })
            };
            let wholes = if plan.is_empty() { vec![whole(0, soup.len(), None)?] } else { plan.iter().map(|c| whole(c.from as usize, (c.from + c.count) as usize, Some(c))).collect::<Result<_>>()? };
            let cut = split::split(wholes, bed.size, apart)?;
            // Everything in its place, for the guide that shows how it goes together.
            let mut list = vec![];
            let mut together = Mesh::default();
            for (i, item) in cut.items.iter().enumerate() {
                let plate = cut.plates.iter().position(|p| p.items.contains(&(i as u32))).map_or(0, |p| p as u32 + 1);
                list.push(Item { name: item.name.clone(), plate, from: together.t.len() as u32, count: item.soup.len() as u32, ink: item.ink });
                together.add(&item.soup);
            }
            together.save_stl(&dir.join("together.stl"))?;
            let mut out = vec![];
            for (i, plate) in cut.plates.into_iter().enumerate() {
                let to = dir.join("plates").join((i + 1).to_string());
                std::fs::create_dir_all(&to)?;
                let whole = Mesh { v: plate.soup.iter().flatten().copied().collect(), t: (0..plate.soup.len() as u32).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect() };
                whole.save_stl(&to.join("model.stl"))?;
                // What each part needs, not what the plate as a whole looks like.
                let each: Vec<_> = plate.parts.iter().map(|m| checks::print_checks(m, bed, false).1).collect();
                let stats = checks::Stats { size: whole.size(), triangles: whole.t.len(), needs_supports: each.iter().any(|s| s.needs_supports), needs_brim: each.iter().any(|s| s.needs_brim), hang: each.iter().fold(Default::default(), |a: checks::Hang, s| a.with(s.hang)), ..Default::default() };
                let paint = match &paint {
                    Some(p) => {
                        let p = Paint { colours: p.colours.clone(), faces: plate.codes, model: crate::paint::fingerprint(&to.join("model.stl"))? };
                        write_atomic(&to.join("paint.json"), &serde_json::to_vec(&p)?)?;
                        Some(p)
                    }
                    None => None,
                };
                out.push(Ready { dir: to, stats, paint, names: plate.items.iter().map(|i| cut.items[*i as usize].name.clone()).collect(), ink: plate.ink });
            }
            Ok((out, Parts { parts: cut.parts as u32, pins: cut.pins as u32, plain: cut.plain as u32, plates: vec![], list, steps: cut.steps }))
        })
        .await
        .map_err(|_| anyhow::anyhow!("This model could not be cut into parts. Try it a little smaller, or ask the AI for a simpler shape."))??;

        let n = plates.len();
        let mut total = Slice { options: o.clone(), minutes: 0, grams: 0.0, metres: 0.0, cost: 0.0, layers: 0, supports: false };
        let mut checks: Vec<checks::Check> = vec![];
        for (i, p) in plates.into_iter().enumerate() {
            self.stage("slice", StageState::Running, if n > 1 { format!("Slicing plate {} of {n}", i + 1) } else { "Slicing".into() }, vec![]);
            let (o, _) = queue::in_ink(o, &v.paint, p.ink);
            let (s, list) = slicer::slice(&self.app, &p.dir, &o, &p.stats, p.paint.as_ref().filter(|_| p.ink.is_none())).await.with_context(|| format!("Plate {}", i + 1))?;
            total.minutes += s.minutes;
            total.grams += s.grams;
            total.metres += s.metres;
            total.cost += s.cost;
            total.layers += s.layers;
            total.supports |= s.supports;
            parts.plates.push(Plate { parts: p.names.len() as u32, minutes: s.minutes, grams: s.grams, layers: s.layers, names: p.names, ink: p.ink });
            // A colour that is only on another plate is no news.
            for mut c in list.into_iter().filter(|c| c.name != "Paint") {
                match checks.iter_mut().find(|x| x.name == c.name) {
                    Some(x) if x.level == checks::Level::Ok && c.level != checks::Level::Ok => {
                        c.detail = format!("Plate {}: {}", i + 1, c.detail);
                        *x = c;
                    }
                    Some(_) => {}
                    None => checks.push(c),
                }
            }
        }
        if let Some(c) = checks.iter_mut().find(|c| c.name == "Complete") {
            c.detail = format!("{} layers over {}", total.layers, some(n, "plate"));
        }
        let how = match (parts.parts, parts.pins, parts.plain) {
            (p, 0, 0) if planned => format!("{} on {}, with instructions for putting them together", some(p as usize, "part"), some(n, "plate")),
            (1, ..) => "It fits in one piece when it lies at an angle".to_string(),
            (p, 0, _) => format!("{p} parts that need glue: they are too thin for pins"),
            (p, pins, 0) => format!("{p} parts with {}", some(pins as usize, "pin")),
            (p, pins, plain) => format!("{p} parts with {}. {} too thin for one and {} glue", some(pins as usize, "pin"), if plain == 1 { "One joint is".into() } else { format!("{plain} joints are") }, if plain == 1 { "needs" } else { "need" }),
        };
        checks.insert(0, checks::Check { name: "Parts".into(), level: checks::Level::Ok, detail: how });
        Ok((total, checks, parts))
    }
}

/// Reads a model whose parts lie one after the other in the file. Parts that touch must not grow together, so each is
/// put together on its own.
fn load_build(path: &Path, plan: Vec<Component>) -> Result<(Mesh, Vec<Component>)> {
    if plan.is_empty() {
        return Ok((Mesh::load(path)?, plan));
    }
    let soup = crate::mesh::stl_soup(&std::fs::read(path)?)?;
    let (mut m, mut out, mut at) = (Mesh::default(), vec![], 0);
    for c in plan {
        let piece = Mesh::from_soup(soup.get(at..at + c.count as usize).context("The model does not match its list of parts")?);
        at += c.count as usize;
        if piece.t.is_empty() {
            bail!("The part {} is empty", c.name);
        }
        let (from, first) = (m.t.len() as u32, m.v.len() as u32);
        m.t.extend(piece.t.iter().map(|t| t.map(|i| i + first)));
        m.v.extend(piece.v);
        out.push(Component { from, count: m.t.len() as u32 - from, ..c });
    }
    if m.v.iter().flatten().any(|c| !c.is_finite()) {
        bail!("the file has broken coordinates in it");
    }
    Ok((m, out))
}

/// One part of a build as a mesh of its own.
fn part_of(m: &Mesh, c: &Component) -> Mesh {
    Mesh::from_soup(&m.t[c.from as usize..(c.from + c.count) as usize].iter().map(|t| m.tri(t)).collect::<Vec<_>>())
}

/// Runs checks on every part at the same time and makes one list of them.
fn each_part(m: &Mesh, plan: &[Component], f: impl Fn(&Component, Mesh) -> Vec<checks::Check> + Sync) -> Vec<checks::Check> {
    let lists = std::thread::scope(|s| {
        let jobs: Vec<_> = plan.iter().map(|c| { let f = &f; s.spawn(move || f(c, part_of(m, c))) }).collect();
        jobs.into_iter().map(|j| j.join().expect("check thread")).collect::<Vec<_>>()
    });
    merge(plan, lists)
}

/// The worst answer for every check counts, with the names of the parts it is about.
fn merge(plan: &[Component], lists: Vec<Vec<checks::Check>>) -> Vec<checks::Check> {
    let mut out: Vec<checks::Check> = vec![];
    for k in 0..lists.first().map_or(0, Vec::len) {
        let same: Vec<_> = lists.iter().map(|l| &l[k]).collect();
        let level = if same.iter().any(|c| c.level == checks::Level::Fail) { checks::Level::Fail } else if same.iter().any(|c| c.level == checks::Level::Warn) { checks::Level::Warn } else { checks::Level::Ok };
        let about: Vec<String> = same.iter().zip(plan).filter(|(c, _)| c.level == level).map(|(c, p)| format!("{}: {}", p.name, c.detail)).collect();
        let detail = match (level, same.iter().all(|c| c.detail == same[0].detail)) {
            (_, true) => same[0].detail.clone(),
            (checks::Level::Ok, _) => format!("Good for all {} parts", plan.len()),
            _ if about.len() > 4 => format!("{}; and {} more", about[..4].join("; "), about.len() - 4),
            _ => about.join("; "),
        };
        out.push(checks::check(&same[0].name, level, detail));
    }
    out
}

/// The second check for a build: every part as it lies on the plate, and then whether they go together.
fn check_build(m: &Mesh, mut plan: Vec<Component>, bed: checks::Bed, strict: bool, fine: bool, sound: bool) -> (Vec<checks::Check>, checks::Stats, Vec<Component>) {
    let mut bodies: Vec<fit::Body> = std::thread::scope(|s| {
        let jobs: Vec<_> = plan.iter().map(|c| s.spawn(move || fit::Body::new(&c.name, part_of(m, c), c.into))).collect();
        jobs.into_iter().map(|j| j.join().expect("check thread")).collect()
    });
    for (c, b) in plan.iter_mut().zip(&bodies) {
        c.down = Some(fit::best_down(&b.m, c.down, bed));
    }
    let made: Vec<_> = std::thread::scope(|s| {
        let jobs: Vec<_> = plan.iter().zip(&bodies).map(|(c, b)| s.spawn(move || {
            let turn = split::lay(c.down.unwrap_or([0.0, 0.0, -1.0]));
            let mut p = b.m.clone();
            p.v.iter_mut().for_each(|v| *v = turn.map(|row| crate::mesh::dot(row, *v)));
            p.settle();
            checks::print_checks(&p, bed, strict)
        })).collect();
        jobs.into_iter().map(|j| j.join().expect("check thread")).collect()
    });
    let each: Vec<checks::Stats> = made.iter().map(|x| x.1.clone()).collect();
    let mut list = merge(&plan, made.into_iter().map(|x| x.0).collect());
    // A surface with holes has no inside, so there is no telling what is in it.
    if sound {
        list.extend(fit::assemble(&mut bodies, fine));
        for (c, b) in plan.iter_mut().zip(&bodies) {
            c.into = b.into;
        }
    }
    let stats = checks::Stats {
        size: m.size(),
        volume_cm3: each.iter().map(|s| s.volume_cm3).sum(),
        triangles: m.t.len(),
        needs_supports: each.iter().any(|s| s.needs_supports),
        needs_brim: each.iter().any(|s| s.needs_brim),
        hang: each.iter().fold(Default::default(), |a: checks::Hang, s| a.with(s.hang)),
    };
    (list, stats, plan)
}

/// Everything asked for so far, oldest first, following edits back through remixes. And whether it began as a file.
pub fn history(app: &App, id: &str, v: &Version) -> (Vec<String>, bool) {
    let mut out = vec![v.prompt.clone()];
    let mut file = v.kind == Kind::Import || v.scan.is_some();
    let (mut design, mut at) = (app.design(id), v.parent);
    for _ in 0..40 {
        let Some(d) = &design else { break };
        match at.and_then(|n| d.versions.iter().find(|v| v.n == n)) {
            Some(p) => {
                if !p.prompt.is_empty() {
                    out.push(p.prompt.clone());
                }
                file |= p.kind == Kind::Import || p.scan.is_some();
                at = p.parent;
            }
            None => match d.remixed_from.clone() {
                Some(o) => {
                    design = app.design(&o.design);
                    at = Some(o.version);
                }
                None => break,
            },
        }
    }
    out.reverse();
    (out, file)
}

/// “1 part”, “3 parts”.
fn some(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Queues an approved version on the printer that was chosen for it.
pub fn to_printer(app: &App, id: &str, n: u32) -> Result<()> {
    let v = app.version(id, n).context("This design was deleted")?;
    let Some(printer) = v.auto_print.filter(|_| v.approved) else { return Ok(()) };
    // Once only: slicing again later must not print again.
    app.edit_version(id, n, |v| v.auto_print = None);
    queue::add(app, id, n, &printer, 1, None)
}

fn parse_reply(text: &str) -> Result<Reply> {
    let field = |name: &str| {
        text.lines().find_map(|l| l.trim().trim_matches('*').strip_prefix(name).map(|x| x.trim_matches([':', '*', ' ']).to_string())).unwrap_or_default()
    };
    // The last fence closes the script, so a ``` inside a comment does not cut it short.
    let start = text.find("```python").map(|i| i + 9).or_else(|| text.find("```").map(|i| i + 3)).context("The AI's answer had no script in it")?;
    let end = text[start..].rfind("```").map(|i| start + i).context("The AI's answer was cut off")?;
    let script = text[start..end].trim().to_string();
    if script.is_empty() {
        bail!("The AI's answer had no script in it");
    }
    let engine = match field("ENGINE").to_lowercase().as_str() {
        e if e.starts_with("blender") => Engine::Blender,
        e if e.starts_with("cad") => Engine::Cad,
        _ if script.contains("import bpy") => Engine::Blender,
        _ => Engine::Cad,
    };
    // Only the lines above the script count; a comment in it could start with the same word.
    let head = &text[..start];
    let line = |name: &str| head.lines().find_map(|l| l.trim().trim_matches('*').strip_prefix(name).map(|x| x.trim_matches([':', '*', ' ']).to_string())).unwrap_or_default();
    Ok(Reply { title: field("TITLE").chars().take(60).collect(), engine, notes: field("NOTES"), print: parse_print(&line("PRINT")), why: line("WHY").chars().take(300).collect(), script })
}

/// Reads “plastic=PETG; layer=0.24; infill=12; walls=3; inside=hollow”. Anything unclear is left out.
fn parse_print(text: &str) -> slicer::Choice {
    let mut c = slicer::Choice::default();
    for part in text.split([';', ',']) {
        let Some((k, v)) = part.split_once(['=', ':']) else { continue };
        let v = v.trim().trim_matches('`');
        let number = v.trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<f32>().ok();
        match k.trim().trim_matches('`').to_lowercase().as_str() {
            "plastic" | "material" => c.plastic = Some(v.to_string()).filter(|v| !v.is_empty()),
            "layer" | "layers" => c.layer = number,
            "infill" => c.infill = number.map(|n| n.clamp(0.0, 100.0) as u8),
            "walls" => c.walls = number.map(|n| n.clamp(0.0, 20.0) as u8),
            "colour" | "color" => c.colour = Some(v.to_uppercase()).filter(|v| v.len() == 7 && v.starts_with('#') && v[1..].bytes().all(|b| b.is_ascii_hexdigit())),
            "inside" => c.hollow = Some(v.to_lowercase().starts_with("hollow")),
            _ => {}
        }
    }
    c
}

fn parse_review(text: &str) -> Result<Review> {
    let (a, b) = (text.find('{').context("no JSON")?, text.rfind('}').context("no JSON")?);
    if b < a {
        bail!("no JSON");
    }
    Ok(serde_json::from_str(&text[a..=b])?)
}

/// Copies what a new version builds on into its own folder.
pub fn inherit(app: &App, from: (&str, u32), to: (&str, u32)) -> Result<()> {
    let (src, dst) = (app.folder(from.0, from.1), app.folder(to.0, to.1));
    std::fs::create_dir_all(dst.join("views"))?;
    let copy = |a: &Path, b: &Path| if a.is_file() { std::fs::copy(a, b).map(|_| ()) } else { Ok(()) };
    copy(&src.join("model.py"), &dst.join("model.py"))?;
    copy(&src.join("base.stl"), &dst.join("base.stl"))?;
    for s in ["sheet1.png", "sheet2.png", "parts.png"] {
        copy(&src.join("views").join(s), &dst.join("views").join(s))?;
    }
    // A dropped-in file has no script: the model itself becomes the starting point.
    if !src.join("model.py").is_file() {
        copy(&src.join("model.stl"), &dst.join("base.stl"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_reply() {
        let r = parse_reply("TITLE: Desk hook\n**ENGINE: cad**\nNOTES: Holds a bag.\n```python\nfrom build123d import *\n# ``` in a comment\nresult = Box(1,1,1)\n```\n").unwrap();
        assert_eq!((r.title.as_str(), r.engine, r.notes.as_str()), ("Desk hook", Engine::Cad, "Holds a bag."));
        assert!(r.script.ends_with("result = Box(1,1,1)"));
        assert!(parse_reply("Sorry, no.").is_err());
        assert!(parse_reply("```python\nx = 1").is_err());
    }

    #[test]
    fn reads_the_print_settings_the_ai_picked() {
        let r = parse_reply("TITLE: Hook\nENGINE: cad\nNOTES: Ok.\nPRINT: plastic=PETG; layer=0.24 mm; infill=20%; walls=3; inside=filled; colour=#1f2326\nWHY: It carries weight.\n```python\nWHY = 1\nPRINT = 2\n```").unwrap();
        assert_eq!(r.print, slicer::Choice { plastic: Some("PETG".into()), layer: Some(0.24), infill: Some(20), walls: Some(3), hollow: Some(false), colour: Some("#1F2326".into()) });
        assert_eq!(r.why, "It carries weight.");
        // Nothing picked, nothing changed, even with the words inside the script.
        let r = parse_reply("TITLE: Hook\nENGINE: cad\nNOTES: Ok.\n```python\nPRINT = 2\n```").unwrap();
        assert_eq!((r.print, r.why.as_str()), (slicer::Choice::default(), ""));
        assert_eq!(parse_print("infill=lots; walls=; nonsense; colour=blue"), slicer::Choice::default());
    }

    #[test]
    fn reads_a_review_wrapped_in_prose() {
        let r = parse_review("Here you go:\n```json\n{\"pass\": false, \"score\": 40, \"summary\": \"No tail\", \"issues\": [{\"views\": [5], \"problem\": \"no tail\"}]}\n```").unwrap();
        assert!(!r.pass && r.issues[0].views == [5]);
        assert!(parse_review("looks good").is_err());
    }
}
