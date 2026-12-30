//! A copy of all designs in one zip file, and bringing one back, for a new computer or after a mishap.

use crate::{model::*, store::*};
use anyhow::{bail, Context, Result};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

/// Made again when they are needed.
const LEAVE: [&str; 1] = ["path.bin"];

fn files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for e in std::fs::read_dir(dir)? {
        let (e, name) = e.map(|e| { let n = e.file_name(); (e, n) })?;
        if e.file_type()?.is_dir() {
            files(&e.path(), out)?;
        } else if !LEAVE.iter().any(|l| name == *l) && !name.to_string_lossy().contains(".tmp") {
            out.push(e.path());
        }
    }
    Ok(())
}

/// Writes every design with all its versions into one file. Sign-ins and pairing keys stay out of it.
pub fn save(app: &App, to: &Path) -> Result<()> {
    let root = app.dir.join("designs");
    let mut z = ZipWriter::new(std::io::BufWriter::new(File::create(to)?));
    let mut list = vec![];
    // The list is copied first. Walking through all folders takes a while, and nobody else should wait for it.
    let ids: Vec<String> = app.designs.lock().keys().cloned().collect();
    for id in ids {
        let dir = root.join(id);
        if dir.is_dir() {
            files(&dir, &mut list)?;
        }
    }
    for f in list {
        let name = f.strip_prefix(&app.dir)?.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        // Deleted or replaced since the list was made: the rest is still worth having.
        let Ok(mut from) = File::open(&f) else { continue };
        let packed = f.extension().is_some_and(|e| e == "png");
        let how = SimpleFileOptions::default().compression_method(if packed { CompressionMethod::Stored } else { CompressionMethod::Deflated }).compression_level((!packed).then_some(3)).large_file(from.metadata()?.len() > u32::MAX as u64 / 2);
        z.start_file(name, how)?;
        std::io::copy(&mut from, &mut z)?;
    }
    z.finish()?.flush()?;
    Ok(())
}

/// The design and the path inside it, for "designs/<id>/v1/model.stl". None for anything that has no place there.
fn place(name: &str) -> Option<(&str, &str)> {
    let (id, rest) = name.strip_prefix("designs/")?.split_once('/')?;
    let plain = |s: &str| !s.is_empty() && !s.starts_with('.') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) && rest.split('/').all(plain)).then_some((id, rest))
}

/// Adds the designs of a copy that are not here yet. Nothing that is here is changed. Says how many came back.
pub fn restore(app: &App, from: &Path) -> Result<(usize, usize)> {
    let mut z = ZipArchive::new(std::io::BufReader::new(File::open(from)?)).context("That is not a copy made by Plinth")?;
    let names: Vec<String> = z.file_names().map(String::from).collect();
    let ids: std::collections::BTreeSet<&str> = names.iter().filter_map(|n| place(n)).filter(|(_, f)| *f == "design.json").map(|(id, _)| id).collect();
    if ids.is_empty() {
        bail!("There are no designs in that file. Use a copy that was made in Plinth's settings.");
    }
    let (mut came, mut here) = (0, 0);
    // Models and layers shrink to a tenth at best. A file that unpacks to far more is made to fill the disk.
    let mut room = std::fs::metadata(from)?.len().saturating_mul(100).max(1 << 30);
    for id in ids {
        if app.design(id).is_some() {
            here += 1;
            continue;
        }
        let mut body = vec![];
        z.by_name(&format!("designs/{id}/design.json"))?.take(64 << 20).read_to_end(&mut body)?;
        let mut d: Design = match serde_json::from_slice(&body) {
            Ok(d) => d,
            Err(e) => { tracing::warn!("a design in the copy is damaged: {e}"); continue }
        };
        if d.id != id || d.versions.is_empty() {
            continue;
        }
        // Written next to the others and moved in at the end, so a copy that breaks off leaves nothing half done.
        let half = app.dir.join("designs").join(format!("{id}.half"));
        let _ = std::fs::remove_dir_all(&half);
        settle(&mut d);
        std::fs::create_dir_all(&half)?;
        std::fs::write(half.join("design.json"), serde_json::to_vec_pretty(&d)?)?;
        for n in names.iter().filter(|n| place(n).is_some_and(|(i, f)| i == id && f != "design.json")) {
            let to = half.join(place(n).expect("checked").1);
            std::fs::create_dir_all(to.parent().context("no folder")?)?;
            let took = std::io::copy(&mut z.by_name(n)?.take(room), &mut File::create(&to)?)?;
            room -= took;
            if room == 0 {
                let _ = std::fs::remove_dir_all(&half);
                bail!("That file unpacks to far more than a copy of designs ever would, so Plinth stopped");
            }
        }
        for v in &mut d.versions {
            crate::scan::validate_restored(&half,v)?;
        }
        std::fs::rename(&half, app.dir.join("designs").join(id))?;
        app.put_design(d)?;
        came += 1;
    }
    Ok((came, here))
}

/// Whatever was going on when the copy was made is over, and a yes from back then no longer counts.
fn settle(d: &mut Design) {
    for v in &mut d.versions {
        interrupt(v, "This was still being made when the copy was saved.");
        (v.auto_print, v.approved) = (None, false);
        if v.status == Status::Ready {
            v.status = Status::Approve;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline;

    #[test]
    fn a_copy_comes_back_whole_and_never_overwrites() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let one = App::open(a.path().into()).unwrap();
        let id = "0123456789abcdef0123456789abcdef".to_string();
        let mut v = pipeline::blank_version(1, "a cube".into(), Kind::Prompt, Engine::Cad, None, one.settings().defaults);
        (v.status, v.approved) = (Status::Ready, true);
        let now = chrono::Utc::now();
        std::fs::create_dir_all(one.folder(&id, 1).join("plates/1")).unwrap();
        for f in ["model.stl", "path.bin", "plates/1/print.gcode"] {
            std::fs::write(one.folder(&id, 1).join(f), f).unwrap();
        }
        one.put_design(Design { id: id.clone(), title: "Cube".into(), created_at: now, updated_at: now, remixed_from: None, source: None, starred: true, versions: vec![v] }).unwrap();
        let file = a.path().join("copy.zip");
        save(&one, &file).unwrap();

        let two = App::open(b.path().into()).unwrap();
        assert_eq!(restore(&two, &file).unwrap(), (1, 0));
        let d = two.design(&id).unwrap();
        // It has to be approved again before it prints.
        assert!(d.starred && d.versions[0].status == Status::Approve && !d.versions[0].approved);
        assert_eq!(std::fs::read_to_string(two.folder(&id, 1).join("plates/1/print.gcode")).unwrap(), "plates/1/print.gcode");
        assert!(!two.folder(&id, 1).join("path.bin").exists());
        two.edit_design(&id, |d| d.title = "Mine".into());
        assert_eq!(restore(&two, &file).unwrap(), (0, 1));
        assert_eq!(two.design(&id).unwrap().title, "Mine");
    }

    #[test]
    fn nothing_leaves_the_designs_folder() {
        let id = "0123456789abcdef0123456789abcdef";
        assert!(place(&format!("designs/{id}/v1/model.stl")).is_some());
        for bad in ["app.json", "designs/x/design.json", "designs/../app.json", &format!("designs/{id}/../../app.json"), &format!("designs/{id}/v1/..\\x"), &format!("designs/{id}//x"), &format!("designs/{id}/C:x")] {
            assert!(place(bad).is_none(), "{bad}");
        }
    }
}
