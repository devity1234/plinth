//! Prompt in, printable file out: design, three quality checks, repair, slice, queue.

use crate::{agents, checks, devices, mesh::Mesh, model::*, queue, render, slicer, store::*, tools};
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const RUNNER: &str = include_str!("../runtime/run_model.py");
const DESIGNER: &str = include_str!("../runtime/designer.md");
const REVIEWER: &str = include_str!("../runtime/reviewer.md");

pub fn blank_version(n: u32, prompt: String, kind: Kind, engine: Engine, pick: Option<Pick>, options: SliceOptions) -> Version {
    Version {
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
        let first = if from == From::Slice { 4 } else { 0 };
        for s in &mut v.stages[first..] {
            (s.state, s.checks) = (StageState::Idle, vec![]);
            s.detail.clear();
        }
        v.slice = None;
        // A new shape needs a new look. Other print settings do not.
        v.approved &= from == From::Slice;
    });
    tokio::spawn(async move {
        let job = Job { app: app.clone(), id: design.clone(), n };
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
        self.edit(|v| {
            if let Some(s) = v.stages.iter_mut().find(|s| s.id == id) {
                (s.state, s.detail, s.checks) = (state, detail, list);
            }
        });
    }
    fn end(&self, status: Status, error: Option<String>) {
        self.edit(|v| {
            v.status = status;
            v.error = error.clone();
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
        let v = self.get()?;
        let scripted = matches!(v.kind, Kind::Prompt | Kind::Edit | Kind::Remix);
        let tries = if scripted { self.app.settings().max_attempts.clamp(1, 8) } else { 1 };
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
            match self.attempt(&v, scripted, &feedback).await? {
                None => return self.slice().await,
                Some(problem) => {
                    self.log(format!("Attempt {attempt}: {}", problem.lines().next().unwrap_or("needs work")));
                    feedback = problem;
                }
            }
        }
        // A model that was never built has nothing to review.
        if !self.dir().join("model.stl").is_file() {
            bail!("The AI could not build a working model in {tries} tries. {}", feedback.lines().last().unwrap_or(""));
        }
        self.end(Status::Review, None);
        Ok(())
    }

    /// One pass through design and checks. Some(problem) means it needs another go.
    async fn attempt(&self, first: &Version, scripted: bool, feedback: &str) -> Result<Option<String>> {
        let dir = self.dir();
        // ---- the model
        if scripted {
            self.stage("model", StageState::Running, if feedback.is_empty() { "Designing" } else { "Fixing what the checks found" }, vec![]);
            let r = self.design(first, feedback).await?;
            std::fs::write(dir.join("model.py"), &r.script)?;
            let base_title = first.kind != Kind::Edit;
            let profiles = slicer::load(&self.app).ok();
            self.edit(|v| {
                (v.engine, v.notes) = (r.engine, r.notes.clone());
                if let Some(p) = &profiles {
                    let before = v.options.clone();
                    slicer::choose(p, &mut v.options, &r.print);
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
        let path = dir.join("model.stl");
        let mesh = tokio::task::spawn_blocking(move || -> Result<Mesh> {
            let mut m = Mesh::load(&path)?;
            m.settle();
            m.save_stl(&path)?;
            Ok(m)
        })
        .await??;
        let mesh = std::sync::Arc::new(mesh);
        // Paint sticks to the triangles it was put on, so it only survives if the same model came out again.
        if !first.paint.is_empty() && crate::paint::load(&dir).is_none() {
            self.edit(|v| v.paint.clear());
        }
        let (m, d, colour) = (mesh.clone(), dir.clone(), first.options.colour.clone());
        tokio::task::spawn_blocking(move || render::write_thumb(&d, Some(&m), &colour)).await??;
        let s = mesh.size();
        self.stage("model", StageState::Passed, format!("{:.0} × {:.0} × {:.0} mm", s[0], s[1], s[2]), vec![]);

        // ---- check 1: is it a sound solid
        self.stage("mesh", StageState::Running, "", vec![]);
        let m = mesh.clone();
        let list = tokio::task::spawn_blocking(move || checks::mesh_checks(&m)).await?;
        let mesh_problem = self.judge("mesh", &list);

        // ---- check 2: will it print
        self.stage("print", StageState::Running, "", vec![]);
        // Without the slicer's profiles, assume the U1 so the checks still mean something.
        let bed = slicer::load(&self.app).and_then(|p| p.bed(&first.options.machine)).unwrap_or(checks::Bed { size: [264.0, 264.0, 270.0], nozzle: 0.4 });
        let m = mesh.clone();
        let (list, stats) = tokio::task::spawn_blocking(move || checks::print_checks(&m, bed)).await?;
        self.edit(|v| v.stats = Some(stats.clone()));
        let print_problem = self.judge("print", &list);
        if let Some(p) = mesh_problem.into_iter().chain(print_problem).reduce(|a, b| format!("{a}\n{b}")) {
            return Ok(Some(p));
        }

        // ---- check 3: every angle
        self.stage("angles", StageState::Running, "Taking pictures from 18 angles", vec![]);
        let (m, d) = (mesh.clone(), dir.join("views"));
        let sheets = tokio::task::spawn_blocking(move || render::write_views(&m, &d)).await??;
        let Some(pick) = self.app.settings().reviewer.or(first.pick.clone()) else {
            self.stage("angles", StageState::Skipped, "Pick an AI to have every angle checked", vec![]);
            return Ok(None);
        };
        self.stage("angles", StageState::Running, "Looking at all 18 angles", vec![]);
        let review = self.review(&pick, first, &stats, sheets.iter().map(|s| dir.join("views").join(s)).collect()).await?;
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

    /// Everything asked for so far, oldest first, following edits back through remixes.
    fn story(&self, v: &Version) -> Vec<String> {
        let mut out = vec![v.prompt.clone()];
        let (mut design, mut at) = (self.app.design(&self.id), v.parent);
        for _ in 0..40 {
            let Some(d) = &design else { break };
            match at.and_then(|n| d.versions.iter().find(|v| v.n == n)) {
                Some(p) => {
                    if !p.prompt.is_empty() {
                        out.push(p.prompt.clone());
                    }
                    at = p.parent;
                }
                None => match d.remixed_from.clone() {
                    Some(o) => {
                        design = self.app.design(&o.design);
                        at = Some(o.version);
                    }
                    None => break,
                },
            }
        }
        out.reverse();
        out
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
        if o.auto_material {
            let kinds = profiles.map(|p| slicer::plastics(&p, &o.machine)).filter(|k| !k.is_empty()).unwrap_or(vec!["PLA".into(), "PETG".into(), "TPU".into()]);
            q += &format!("You choose the plastic. Possible: {}.\n", kinds.join(", "));
        }
        if o.auto_colour {
            q += "You choose the colour: colour=#RRGGBB, one that suits the object.\n";
        }
        if o.auto_material || o.auto_colour {
            let all = self.app.saved.lock().printers.clone();
            let printer = all.iter().find(|p| Some(&p.id) == v.auto_print.as_ref()).or(all.iter().find(|p| p.machine == o.machine));
            let loaded: Vec<String> = printer
                .and_then(|p| Some(self.app.live.lock().get(&p.id)?.filaments.clone()))
                .unwrap_or_default()
                .iter()
                .enumerate()
                .filter(|(_, f)| f.loaded && !f.material.is_empty())
                .map(|(i, f)| format!("toolhead {}: {} in {}", i + 1, f.material, f.colour))
                .collect();
            if !loaded.is_empty() {
                q += &format!("In the printer now: {}. Choose from these, plastic and colour together, unless the object would fail in all of them. If it needs another plastic, choose that and say in NOTES what to load.\n", loaded.join("; "));
            }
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
        let runner = self.app.dir.join("run_model.py");
        write_atomic(&runner, RUNNER.as_bytes())?;
        let overrides: serde_json::Map<String, serde_json::Value> =
            if v.kind == Kind::Resize { v.params.iter().map(|p| (p.key.clone(), p.value.into())).collect() } else { Default::default() };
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
        let _turn = self.app.kernel.acquire().await?;
        let out = tokio::time::timeout(Duration::from_secs(300), c.output()).await.context("Building the shape took longer than 5 minutes")??;
        if !dir.join("model.stl").is_file() || !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).to_string();
            let why = err.lines().rev().find_map(|l| l.split_once("PLINTH_ERROR ").map(|x| x.1.to_string()));
            bail!("{}", why.unwrap_or_else(|| err.trim().lines().last().unwrap_or("The modelling program stopped without a reason").to_string()));
        }
        #[derive(Deserialize)]
        struct Info {
            params: Vec<Param>,
        }
        let info: Info = serde_json::from_slice(&std::fs::read(dir.join("info.json"))?)?;
        self.edit(|v| v.params = info.params);
        Ok(())
    }

    async fn review(&self, pick: &Pick, v: &Version, stats: &checks::Stats, sheets: Vec<PathBuf>) -> Result<Review> {
        let story = self.story(v);
        let mut q = String::from("What the person asked for, oldest first:\n");
        for s in story.iter().filter(|s| !s.is_empty()) {
            q += &format!("- {s}\n");
        }
        if v.kind == Kind::Import {
            q += "- (they dropped in their own finished file; only check that nothing is broken)\n";
        }
        let sizes = devices::facts(&story.join("\n"));
        if !sizes.is_empty() {
            q += &format!("\nReal sizes in mm of what it has to fit:\n- {}\n", sizes.join("\n- "));
        }
        q += &format!("\nMeasured: {:.1} × {:.1} × {:.1} mm, {:.1} cm³. It is watertight and in one piece.\n\nThe pictures, by number:\n", stats.size[0], stats.size[1], stats.size[2], stats.volume_cm3);
        for (i, view) in render::VIEWS.iter().enumerate() {
            q += &format!("{}: {}\n", i + 1, view.name);
        }
        let mut images = sheets;
        if !v.images.is_empty() {
            images.extend(v.images.iter().map(|n| self.dir().join(n)));
            q += "\nThe pictures after the two numbered sheets are the person's references.\n";
        }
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
        let stats = v.stats.clone().context("This model has not been measured yet")?;
        slicer::fit_options(&*slicer::load(&self.app)?, &mut v.options);
        let paint = (!v.paint.is_empty()).then(|| crate::paint::load(&self.dir())).flatten();
        if paint.is_none() && !v.paint.is_empty() {
            self.edit(|v| v.paint.clear());
        }
        let (slice, list) = slicer::slice(&self.app, &self.dir(), &v.options, &stats, paint.as_ref()).await?;
        if checks::failed(&list) {
            self.stage("slice", StageState::Failed, "The printer file is not safe to print", list);
            self.end(Status::Review, None);
            return Ok(());
        }
        self.stage("slice", StageState::Passed, format!("{} layers", slice.layers), list);
        self.edit(|v| {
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
}

/// Queues an approved version on the printer that was chosen for it.
pub fn to_printer(app: &App, id: &str, n: u32) -> Result<()> {
    let v = app.version(id, n).context("This design was deleted")?;
    let Some(printer) = v.auto_print.filter(|_| v.approved) else { return Ok(()) };
    // Once only: slicing again later must not print again.
    app.edit_version(id, n, |v| v.auto_print = None);
    queue::add(app, id, n, &printer, 1)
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
    for s in ["sheet1.png", "sheet2.png"] {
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
