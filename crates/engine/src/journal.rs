//! Plinth's own notes about what went wrong, and the report a person can send along with a problem.

use crate::{store::App, tools};
use std::sync::Mutex;
use std::{
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tracing_subscriber::{fmt::writer::MakeWriterExt, EnvFilter};

/// Two files of this size are kept, so the notes never fill a disk.
const LARGEST: u64 = 1 << 20;

struct Roll {
    path: PathBuf,
    file: File,
    size: u64,
}

impl Roll {
    fn open(path: PathBuf) -> io::Result<Roll> {
        let file = File::options().create(true).append(true).open(&path)?;
        let size = file.metadata()?.len();
        Ok(Roll { path, file, size })
    }
}
impl Write for Roll {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if self.size > LARGEST {
            // If the old file can't be moved, keep writing to it: a long file is better than none.
            if std::fs::rename(&self.path, self.path.with_extension("old.txt")).is_ok() {
                *self = Roll::open(self.path.clone())?;
            }
        }
        let n = self.file.write(b)?;
        self.size += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Starts writing to log.txt in the data folder. Only the first call counts.
pub fn start(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,plinth_engine=info".into());
    let Ok(roll) = Roll::open(dir.join("log.txt")) else { return };
    let made = tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_target(false).with_writer(Mutex::new(roll).and(io::stderr)).try_init();
    if made.is_ok() {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |p| {
            tracing::error!("stopped unexpectedly: {p}");
            before(p);
        }));
    }
}

/// Takes out what is nobody's business: addresses at home, sign-in keys in links, mail addresses and the person's folder.
fn tidy(text: &str) -> String {
    let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned()).filter(|h| h.len() > 3);
    let mut t = home.map_or(text.to_string(), |h| text.replace(&h, "~").replace(&h.replace('\\', "\\\\"), "~").replace(&h.replace('\\', "/"), "~"));
    for (find, put) in [(r"\?[^\s)\]\x22']+", "?…"), (r"\b\d{1,3}(\.\d{1,3}){3}\b", "[address]"), (r"[\w.+-]+@[\w-]+\.[\w.]+", "[mail]"), (r"\b[0-9a-fA-F]{24,}\b", "[id]")] {
        t = regex::Regex::new(find).expect("a fixed pattern").replace_all(&t, put).into_owned();
    }
    t
}

/// What helps to solve a problem. The person reads it before they send it anywhere.
pub fn report(app: &App) -> String {
    let mut out = format!("Plinth {} on {} ({})\n", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    for t in tools::list(app) {
        out += &format!("{}: {}\n", t.name, if t.path.is_some() { "installed" } else { "not installed" });
    }
    for (i, p) in app.saved.lock().printers.iter().enumerate() {
        let via = match p.link {
            crate::model::Link::Lan { .. } => "own network",
            crate::model::Link::Cloud { .. } => "Snapmaker account",
            crate::model::Link::Sm2 { .. } => "own network, Snapmaker 2.0",
            crate::model::Link::Virtual => "virtual",
        };
        let state = app.live.lock().get(&p.id).map(|l| l.state.clone()).unwrap_or("not asked yet".into());
        out += &format!("Printer {}: {} over {via}, {state}\n", i + 1, p.machine);
    }
    let log = std::fs::read(app.dir.join("log.txt")).unwrap_or_default();
    let text = String::from_utf8_lossy(&log[log.len().saturating_sub(60_000)..]).into_owned();
    let lines: Vec<&str> = text.lines().collect();
    out += "\nThe last things that were noted:\n";
    out += &lines[lines.len().saturating_sub(60)..].join("\n");
    tidy(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_says_nothing_private() {
        let t = tidy("http://192.168.1.20:7125/x?token=abc123 failed for some.one@mail.com, key 0123456789abcdef0123456789abcdef");
        assert_eq!(t, "http://[address]:7125/x?… failed for [mail], key [id]");
        if let Some(h) = dirs::home_dir() {
            assert!(!tidy(&format!("in {}", h.join("x").display())).contains(&*h.to_string_lossy()));
        }
    }

    #[test]
    fn the_notes_never_grow_past_two_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = Roll::open(dir.path().join("log.txt")).unwrap();
        for _ in 0..40 {
            r.write_all(&[b'x'; 100_000]).unwrap();
        }
        let total: u64 = std::fs::read_dir(dir.path()).unwrap().flatten().map(|f| f.metadata().unwrap().len()).sum();
        assert!(total <= 2 * LARGEST + 300_000 && dir.path().join("log.old.txt").is_file(), "{total}");
    }
}
