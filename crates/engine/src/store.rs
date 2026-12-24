//! The app's state: held in memory, written to plain JSON files as it changes.

use crate::{cloud::Account, connect::Connecting, model::*};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

pub struct App {
    pub dir: PathBuf,
    pub saved: Mutex<Saved>,
    saving: Mutex<()>,
    pub designs: Mutex<HashMap<String, Design>>,
    pub live: Mutex<HashMap<String, Live>>,
    pub events: broadcast::Sender<String>,
    /// Running pipelines by "design/version".
    pub running: Mutex<HashMap<String, CancellationToken>>,
    pub cloud: Account,
    pub virtual_url: tokio::sync::OnceCell<String>,
    pub http: reqwest::Client,
    pub port: std::sync::atomic::AtomicU16,
    pub providers: tokio::sync::Mutex<Option<serde_json::Value>>,
    /// Subscriptions that are being connected right now, by id.
    pub connecting: Mutex<HashMap<String, Connecting>>,
    /// One model program at a time: Blender and the CAD kernel each want the whole computer.
    pub kernel: tokio::sync::Semaphore,
    /// Two installs of the same program would trip over each other's files. Different programs can go side by side.
    pub installing: [tokio::sync::Mutex<()>; 3],
}

pub type Shared = Arc<App>;

/// Replaces the file in one step, so a crash never leaves half a file behind.
pub fn write_atomic(path: &Path, body: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("tmp{}", rand::random::<u32>()));
    let mut r = std::fs::write(&tmp, body).and_then(|_| std::fs::rename(&tmp, path));
    // On Windows a virus scanner or backup may hold the old file for a moment.
    for _ in 0..if cfg!(windows) { 10 } else { 0 } {
        if r.is_ok() || !tmp.is_file() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        r = std::fs::rename(&tmp, path);
    }
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r.with_context(|| format!("saving {}", path.display()))
}

impl App {
    pub fn open(dir: PathBuf) -> Result<Shared> {
        std::fs::create_dir_all(dir.join("designs"))?;
        // The pairing key and the Snapmaker sign-in are in here. Other people on this computer have no business with them.
        #[cfg(unix)]
        let _ = std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let mut saved: Saved = match std::fs::read(dir.join("app.json")) {
            Ok(b) => {
                let raw: serde_json::Value = serde_json::from_slice(&b).context("app.json is damaged")?;
                // Saved before there were goals: new designs start with the usual one, everything else stays.
                let older = raw["settings"]["defaults"].is_object() && raw["settings"]["defaults"]["goal"].is_null();
                let mut s: Saved = serde_json::from_value(raw).context("app.json is damaged")?;
                if older {
                    let d = &mut s.settings.defaults;
                    (d.goal, d.auto_material, d.auto_colour) = (Goal::Mix, true, true);
                }
                s
            }
            Err(_) => Saved::default(),
        };
        if saved.token.is_empty() {
            saved.token = uuid::Uuid::new_v4().simple().to_string();
        }
        // The app closed while a file was on its way. Whether the printer has it is unknown, so ask instead of resending.
        for j in &mut saved.queue {
            if j.state == JobState::Sending {
                j.state = JobState::Failed;
                j.error = Some("Plinth closed while sending this. Check the printer, then queue it again.".into());
            }
        }
        // Anything may have been printed while Plinth was closed, so the plate has to be confirmed again.
        for p in &mut saved.printers {
            p.plate_clear = false;
        }
        let mut designs = HashMap::new();
        for e in std::fs::read_dir(dir.join("designs"))?.flatten() {
            let Ok(b) = std::fs::read(e.path().join("design.json")) else { continue };
            match serde_json::from_slice::<Design>(&b) {
                Ok(mut d) => {
                    for v in &mut d.versions {
                        if v.status == Status::Working {
                            v.status = Status::Cancelled;
                            v.approved = false;
                            v.error = Some("Plinth closed before this finished.".into());
                            for s in &mut v.stages {
                                if s.state == StageState::Running {
                                    s.state = StageState::Idle;
                                }
                            }
                        }
                    }
                    designs.insert(d.id.clone(), d);
                }
                Err(e2) => tracing::warn!("skipping a damaged design in {}: {e2}", e.path().display()),
            }
        }
        let app = Arc::new(App {
            cloud: Account::load(dir.join("snapmaker-account.json")),
            dir,
            saved: Mutex::new(saved),
            saving: Default::default(),
            installing: Default::default(),
            designs: Mutex::new(designs),
            live: Default::default(),
            events: broadcast::channel(512).0,
            running: Default::default(),
            virtual_url: Default::default(),
            http: reqwest::Client::builder().connect_timeout(std::time::Duration::from_secs(4)).build()?,
            port: Default::default(),
            providers: Default::default(),
            connecting: Default::default(),
            kernel: tokio::sync::Semaphore::new(1),
        });
        app.save();
        Ok(app)
    }

    pub fn port(&self) -> u16 {
        self.port.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The AI used last. Checks models that arrive without anyone picking one.
    pub fn last_pick(&self) -> Option<Pick> {
        let all = self.designs.lock();
        all.values().flat_map(|d| &d.versions).filter(|v| v.pick.is_some()).max_by_key(|v| v.created_at).and_then(|v| v.pick.clone())
    }

    pub fn emit(&self, kind: &str, data: impl serde::Serialize) {
        let _ = self.events.send(event(kind, data));
    }

    fn save(&self) {
        // Held until it is written, so an older state never lands on top of a newer one.
        let _turn = self.saving.lock();
        let body = serde_json::to_vec_pretty(&*self.saved.lock()).expect("state serialises");
        if let Err(e) = write_atomic(&self.dir.join("app.json"), &body) {
            tracing::error!("could not save app.json: {e:#}");
        }
    }

    /// Changes settings, printers or the queue, saves, and tells every window.
    pub fn change<R>(&self, f: impl FnOnce(&mut Saved) -> R) -> R {
        let r = f(&mut self.saved.lock());
        self.save();
        self.emit("app", self.public());
        r
    }

    /// The saved state without the pairing token.
    pub fn public(&self) -> serde_json::Value {
        let s = self.saved.lock();
        serde_json::json!({ "settings": s.settings, "printers": s.printers, "queue": s.queue })
    }

    pub fn settings(&self) -> Settings {
        self.saved.lock().settings.clone()
    }
    pub fn printer(&self, id: &str) -> Option<Printer> {
        self.saved.lock().printers.iter().find(|p| p.id == id).cloned()
    }

    pub fn folder(&self, design: &str, version: u32) -> PathBuf {
        self.dir.join("designs").join(design).join(format!("v{version}"))
    }

    pub fn put_design(&self, d: Design) -> Result<()> {
        std::fs::create_dir_all(self.dir.join("designs").join(&d.id))?;
        self.write_design(&d);
        self.emit("design", &d);
        self.designs.lock().insert(d.id.clone(), d);
        Ok(())
    }

    fn write_design(&self, d: &Design) {
        let path = self.dir.join("designs").join(&d.id).join("design.json");
        if let Err(e) = serde_json::to_vec_pretty(d).map_err(Into::into).and_then(|b| write_atomic(&path, &b)) {
            tracing::error!("could not save a design: {e:#}");
        }
    }

    pub fn design(&self, id: &str) -> Option<Design> {
        self.designs.lock().get(id).cloned()
    }

    pub fn edit_design<R>(&self, id: &str, f: impl FnOnce(&mut Design) -> R) -> Option<R> {
        let mut all = self.designs.lock();
        let d = all.get_mut(id)?;
        let r = f(d);
        d.updated_at = chrono::Utc::now();
        self.write_design(d);
        self.emit("design", &*d);
        Some(r)
    }

    pub fn edit_version<R>(&self, id: &str, n: u32, f: impl FnOnce(&mut Version) -> R) -> Option<R> {
        self.edit_design(id, |d| d.versions.iter_mut().find(|v| v.n == n).map(f)).flatten()
    }

    pub fn version(&self, id: &str, n: u32) -> Option<Version> {
        self.designs.lock().get(id)?.versions.iter().find(|v| v.n == n).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pipeline, queue};

    /// Slicing comes before the question, so neither a slice nor a restart may ever count as a yes.
    #[test]
    fn a_restart_does_not_approve_anything() {
        let dir = std::env::temp_dir().join(format!("plinth-test-{}", uuid::Uuid::new_v4().simple()));
        let app = App::open(dir.clone()).unwrap();
        let options = app.settings().defaults;
        let mut v = pipeline::blank_version(1, "a cube".into(), Kind::Prompt, Engine::Cad, None, options.clone());
        v.status = Status::Approve;
        v.slice = Some(Slice { options, minutes: 10, grams: 5.0, metres: 1.0, cost: 0.1, layers: 50, supports: false });
        let now = chrono::Utc::now();
        app.put_design(Design { id: "d1".into(), title: "Cube".into(), created_at: now, updated_at: now, remixed_from: None, source: None, starred: false, versions: vec![v] }).unwrap();
        drop(app);

        let app = App::open(dir.clone()).unwrap();
        let v = app.version("d1", 1).unwrap();
        assert!(!v.approved && v.status == Status::Approve);
        assert!(queue::add(&app, "d1", 1, "any", 1, None).unwrap_err().to_string().contains("approve"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
