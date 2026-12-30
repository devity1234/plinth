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
    pub scans: crate::scan::ScanRegistry,
    pub dir: PathBuf,
    pub saved: Mutex<Saved>,
    saving: Mutex<()>,
    /// Held while a design is written, so its files and messages stay in order without stopping those who only read.
    writing: Mutex<()>,
    /// Uploads to printers that can still be stopped, by job.
    pub sending: Mutex<HashMap<String, CancellationToken>>,
    pub designs: Mutex<HashMap<String, Design>>,
    pub live: Mutex<HashMap<String, Live>>,
    pub events: broadcast::Sender<String>,
    /// Running pipelines by "design/version".
    pub running: Mutex<HashMap<String, CancellationToken>>,
    /// Stops answering, so the next Plinth can have the port.
    pub leaving: CancellationToken,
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
    /// What the newest release says about itself, when it is newer than this one.
    pub release: Mutex<Option<serde_json::Value>>,
    /// Whether the desktop app is around this engine, which can install updates.
    pub shell: std::sync::atomic::AtomicBool,
    /// A prompt that came with a link and waits for the window to pick it up.
    pub asked: Mutex<Option<String>>,
}

pub type Shared = Arc<App>;

/// Replaces the file in one step, so a crash never leaves half a file behind.
pub fn write_atomic(path: &Path, body: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("tmp{}", rand::random::<u32>()));
    let write = || {
        let mut f = std::fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut f, body)?;
        // On the disk before it takes the old one's place. After a power cut there would be an empty file otherwise.
        f.sync_all()
    };
    let mut r = write().and_then(|_| std::fs::rename(&tmp, path));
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

/// Work that was cut short is over: nothing is running any more, and nothing about it was approved.
pub fn interrupt(v: &mut Version, why: &str) {
    if v.status == Status::Working {
        (v.status, v.approved, v.error) = (Status::Cancelled, false, Some(why.into()));
        for s in &mut v.stages {
            if s.state == StageState::Running {
                s.state = StageState::Idle;
            }
        }
    }
}

/// Reads the saved state. A damaged file is put aside, and the copy from the last good start takes its place.
fn read_saved(file: &Path) -> Result<Saved> {
    let parse = |b: &[u8]| -> Result<Saved> {
        let raw: serde_json::Value = serde_json::from_slice(b)?;
        // Saved before there were goals: new designs start with the usual one, everything else stays.
        let older = raw["settings"]["defaults"].is_object() && raw["settings"]["defaults"]["goal"].is_null();
        let mut s: Saved = serde_json::from_value(raw)?;
        if older {
            let d = &mut s.settings.defaults;
            (d.goal, d.auto_material, d.auto_colour) = (Goal::Mix, true, true);
        }
        Ok(s)
    };
    let spare = file.with_extension("json.bak");
    let body = match std::fs::read(file) {
        Ok(b) => b,
        // The first start, or something took the file away. Then the copy still knows the printers and the phones.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(std::fs::read(&spare).ok().and_then(|b| parse(&b).ok()).unwrap_or_default()),
        // It is there but can't be read right now. Starting empty would write over it.
        Err(e) => return Err(e).with_context(|| format!("{} can't be read", file.display())),
    };
    match parse(&body) {
        Ok(s) => {
            let _ = write_atomic(&spare, &body);
            Ok(s)
        }
        Err(e) => {
            tracing::error!("app.json is damaged, using the copy from before: {e:#}");
            std::fs::rename(file, file.with_extension("json.damaged"))?;
            Ok(std::fs::read(&spare).ok().and_then(|b| parse(&b).ok()).unwrap_or_default())
        }
    }
}

/// What a crash or a closed computer left behind.
fn sweep(dir: &Path) {
    for d in ["ai", "caught"] {
        let _ = std::fs::remove_dir_all(dir.join(d));
    }
    let names = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()));
    for (name, path) in names(dir.into()) {
        if name.starts_with("copy-") && name.ends_with(".zip") {
            let _ = std::fs::remove_file(path);
        }
    }
    for (name, path) in names(dir.join("designs")) {
        if name.ends_with(".half") {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

/// Finished prints that stay in the list. The totals count all of them.
const HISTORY: usize = 200;

/// Rules that hold after every change, whoever made it.
fn tidy(s: &mut Saved) {
    // "The plate is empty" is an answer about one job. Take that job away or put another in front, and it has to be asked again.
    for p in s.printers.iter_mut().filter(|p| p.plate_clear) {
        let first = s.queue.iter().find(|j| j.printer == p.id && matches!(j.state, JobState::Waiting | JobState::Sending));
        if p.clear_for.is_none() || first.map(|j| &j.id) != p.clear_for.as_ref() {
            (p.plate_clear, p.clear_for) = (false, None);
        }
    }
    let over = |j: &Job| matches!(j.state, JobState::Done | JobState::Failed | JobState::Cancelled);
    let mut extra = s.queue.iter().filter(|j| over(j)).count().saturating_sub(HISTORY);
    if extra > 0 {
        s.queue.retain(|j| !over(j) || extra == 0 || { extra -= 1; false });
    }
}

impl App {
    pub fn open(dir: PathBuf) -> Result<Shared> {
        std::fs::create_dir_all(dir.join("designs"))?;
        // The pairing key and the Snapmaker sign-in are in here. Other people on this computer have no business with them.
        #[cfg(unix)]
        let _ = std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        sweep(&dir);
        let mut saved = read_saved(&dir.join("app.json"))?;
        let key = || uuid::Uuid::new_v4().simple().to_string();
        // There used to be one key for everything. Phones keep the one they know, the window gets its own.
        if saved.phone_token.is_empty() {
            (saved.phone_token, saved.token) = (std::mem::take(&mut saved.token), key());
        }
        if saved.phone_token.is_empty() {
            saved.phone_token = key();
        }
        if saved.totals.is_none() {
            let mut t = Totals::default();
            saved.queue.iter().filter(|j| j.state == JobState::Done).for_each(|j| t.add(j));
            saved.totals = Some(t);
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
                    d.versions.iter_mut().for_each(|v| interrupt(v, "Plinth closed before this finished."));
                    designs.insert(d.id.clone(), d);
                }
                Err(e2) => tracing::warn!("skipping a damaged design in {}: {e2}", e.path().display()),
            }
        }
        let app = Arc::new(App {
            scans: crate::scan::ScanRegistry::open(&dir, &designs),
            cloud: Account::load(dir.join("snapmaker-account.json")),
            dir,
            saved: Mutex::new(saved),
            saving: Default::default(),
            writing: Default::default(),
            sending: Default::default(),
            installing: Default::default(),
            designs: Mutex::new(designs),
            live: Default::default(),
            // Large enough for a phone on slow Wi-Fi to keep up while an AI writes. Falling behind means loading everything again.
            events: broadcast::channel(4096).0,
            running: Default::default(),
            leaving: Default::default(),
            virtual_url: Default::default(),
            http: reqwest::Client::builder().connect_timeout(std::time::Duration::from_secs(4)).build()?,
            port: Default::default(),
            providers: Default::default(),
            connecting: Default::default(),
            kernel: tokio::sync::Semaphore::new(1),
            release: Default::default(),
            shell: Default::default(),
            asked: Default::default(),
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
            self.not_saved(&e);
        }
    }

    /// The person has to know: everything still looks fine, but it would be gone after a restart.
    fn not_saved(&self, e: &anyhow::Error) {
        tracing::error!("could not save: {e:#}");
        self.emit("trouble", "Plinth can't save your changes. Check that the disk has free space.");
    }

    /// Changes settings, printers or the queue, saves, and tells every window.
    pub fn change<R>(&self, f: impl FnOnce(&mut Saved) -> R) -> R {
        let r = {
            let mut s = self.saved.lock();
            let r = f(&mut s);
            tidy(&mut s);
            r
        };
        self.save();
        self.emit("app", self.public());
        r
    }

    /// Whether a key opens Plinth: the one of the window, or the one phones got with the pairing code.
    pub fn knows(&self, given: &str) -> bool {
        let s = self.saved.lock();
        // Compared without stopping early, so timing gives nothing away.
        let same = |want: &str| !want.is_empty() && given.len() == want.len() && given.bytes().zip(want.bytes()).fold(0, |a, (x, y)| a | (x ^ y)) == 0;
        same(&s.token) | same(&s.phone_token)
    }

    /// The saved state without the keys.
    pub fn public(&self) -> serde_json::Value {
        let s = self.saved.lock();
        serde_json::json!({ "settings": s.settings, "printers": s.printers, "queue": s.queue, "totals": s.totals })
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
        let _turn = self.writing.lock();
        self.write_design(&d)?;
        // First in the list, then told: whoever hears of it may ask for it at once.
        self.designs.lock().insert(d.id.clone(), d.clone());
        self.emit("design", &d);
        Ok(())
    }

    fn write_design(&self, d: &Design) -> Result<()> {
        write_atomic(&self.dir.join("designs").join(&d.id).join("design.json"), &serde_json::to_vec_pretty(d)?)
    }

    pub fn design(&self, id: &str) -> Option<Design> {
        self.read().get(id).cloned()
    }

    /// Edits take a moment at most. Longer means that an edit asks for the designs it holds itself, and would wait for
    /// ever with everyone else behind it. Then only that one task fails, and Plinth goes on.
    fn read(&self) -> parking_lot::MutexGuard<'_, HashMap<String, Design>> {
        let most = std::time::Duration::from_millis(if cfg!(test) { 200 } else { 20_000 });
        self.designs.try_lock_for(most).expect("the designs are being edited by the one who asks for them")
    }

    pub fn edit_design<R>(&self, id: &str, f: impl FnOnce(&mut Design) -> R) -> Option<R> {
        let _turn = self.writing.lock();
        let (r, d) = {
            let mut all = self.designs.lock();
            let d = all.get_mut(id)?;
            let r = f(d);
            d.updated_at = chrono::Utc::now();
            (r, d.clone())
        };
        if let Err(e) = self.write_design(&d) {
            self.not_saved(&e);
        }
        self.emit("design", &d);
        Some(r)
    }

    /// Waits for an edit to end first. Otherwise that one would save into a folder that is gone.
    pub fn remove_design(&self, id: &str) -> Result<()> {
        let _turn = self.writing.lock();
        self.designs.lock().remove(id);
        std::fs::remove_dir_all(self.dir.join("designs").join(id))?;
        if crate::scan::schema::hex(id,32) {
            let _ = std::fs::remove_dir_all(self.dir.join("scan-private").join(id));
        }
        self.emit("removed", id);
        Ok(())
    }

    pub fn edit_version<R>(&self, id: &str, n: u32, f: impl FnOnce(&mut Version) -> R) -> Option<R> {
        self.edit_design(id, |d| d.versions.iter_mut().find(|v| v.n == n).map(f)).flatten()
    }

    pub fn version(&self, id: &str, n: u32) -> Option<Version> {
        self.read().get(id)?.versions.iter().find(|v| v.n == n).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pipeline, queue};

    #[test]
    fn an_edit_that_waits_for_itself_does_not_freeze_plinth() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(dir.path().into()).unwrap();
        let now = chrono::Utc::now();
        let id = "d1".to_string();
        app.put_design(Design { id: id.clone(), title: "Cube".into(), created_at: now, updated_at: now, remixed_from: None, source: None, starred: false, versions: vec![] }).unwrap();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.edit_design(&id, |_| app.design(&id).is_some())));
        assert!(r.is_err() && app.design(&id).is_some());
    }

    #[test]
    fn a_damaged_file_does_not_lock_anyone_out() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(dir.path().into()).unwrap();
        app.change(|a| a.settings.price_per_kg = 33.0);
        let key = app.saved.lock().token.clone();
        drop(app);
        // This start keeps a copy of what it read.
        drop(App::open(dir.path().into()).unwrap());
        std::fs::write(dir.path().join("app.json"), b"").unwrap();
        let app = App::open(dir.path().into()).unwrap();
        assert_eq!((app.settings().price_per_kg, app.saved.lock().token.clone()), (33.0, key));
        assert!(dir.path().join("app.json.damaged").is_file());
    }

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
