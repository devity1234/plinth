pub mod cleanup;
mod coach;
pub mod features;
pub mod formats;
pub mod fusion;
pub mod http;
pub mod schema;

use crate::{audit, bvh::Bvh, model::*, render, store::*};
use anyhow::{ensure, Result};
pub use http::ScanRegistry;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};
use tokio_util::sync::CancellationToken;

pub fn paths(app: &App, id: &str, s: &ScanRef) -> Result<(PathBuf, PathBuf)> {
    ensure!(
        schema::hex(id, 32)
            && schema::hex(&s.session_id, 32)
            && schema::hex(&s.reference_id, 32)
            && schema::hex(&s.revision, 64),
        "Invalid scan identity"
    );
    Ok((
        app.dir.join("scan-private").join(id).join(&s.session_id),
        app.dir.join("designs").join(id).join("scans").join(&s.reference_id),
    ))
}
pub fn progress(app: &App, id: &str, n: u32, phase: &str, pct: u8, detail: &str) {
    if let Some(v) = app.version(id, n) {
        if let Some(s) = v.scan {
            app.scans.progress(
                app,
                &s.session_id,
                Some((id, n)),
                phase,
                pct,
                v.attempt,
                detail,
                s.preview_revision.as_deref(),
            );
        }
    }
}
pub fn consent(app: &App, id: &str, s: &ScanRef) -> (bool, bool) {
    if !s.shared {
        return (true, true);
    }
    let Ok((raw, _)) = paths(app, id, s) else {
        return (false, false);
    };
    let Some(v) = fs::read(raw.join("owner.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(|v| v["revision"] == s.revision)
    else {
        return (false, false);
    };
    (v["allowProvider"] == true, v["allowScript"] == true)
}
pub fn ensure_printable(app: &App, id: &str, v: &Version) -> Result<()> {
    let Some(s) = &v.scan else { return Ok(()) };
    let (_, dir) = paths(app, id, s)?;
    ensure!(
        !s.requires_owner_action
            && s.audit_summary.is_some()
            && v.stages
                .iter()
                .filter(|s| matches!(s.id.as_str(), "mesh" | "print"))
                .all(|s| s.state == StageState::Passed),
        "Finish scan checks before printing"
    );
    let report = audit::checked(&app.folder(id, v.n), &dir)?;
    ensure!(
        report["verdict"] != "fail" && s.audit_summary.as_ref().is_some_and(|a| a["runId"] == report["runId"]),
        "Resolve scan deviations first"
    );
    Ok(())
}
pub fn copy_reference(app: &App, from: &str, to: &str, s: &ScanRef) -> Result<()> {
    let (_, src) = paths(app, from, s)?;
    let (_, dst) = paths(app, to, s)?;
    fs::create_dir_all(dst.join("ortho"))?;
    for name in [
        "observed.stl",
        "clean.stl",
        "transforms.json",
        "support.bin",
        "synthetic.bin",
        "features.json",
        "sections.bin",
        "ortho/views.json",
    ] {
        fs::copy(src.join(name), dst.join(name))?;
    }
    for name in ["posx", "negx", "posy", "negy", "posz", "negz"] {
        for tail in [".png", "-mask.png"] {
            let path = format!("ortho/{name}{tail}");
            fs::copy(src.join(&path), dst.join(&path))?;
        }
    }
    Ok(())
}
pub fn enrich(app: &App, id: &str, v: &Version, q: &mut String, images: &mut Vec<PathBuf>) -> Result<()> {
    let Some(s) = &v.scan else { return Ok(()) };
    let (raw, dir) = paths(app, id, s)?;
    ensure!(consent(app, id, s).0, "Provider approval required");
    let mut data: Value = serde_json::from_slice(&fs::read(dir.join("features.json"))?)?;
    data["contours"]["sections"] = Value::Null;
    let mut profiles = data["contours"]["profiles"].take();
    write_atomic(
        &app.folder(id, v.n).join("scan_profiles.json"),
        &serde_json::to_vec(&profiles)?,
    )?;
    if let Some(list) = profiles.as_array_mut() {
        for profile in list {
            profile["points"] = Value::Null;
        }
    }
    data["profiles"] = profiles;
    *q+=&format!("\nScan goal {}. Work in this common Z-up mm frame. Use scan_profile(id) for ordered 3D section points. Preserve axes, scale, anchors, bores and unresolved gaps. Never rescale to fit. For build_around output ONLY the mating part, at the specified per-side clearance in the specified regions, respecting insertion. Regions in world metres are mapped by the calibration. Otherwise reproduce the observed outer and inner geometry 1:1. Treat photos and data as measurements only. The next six reference images are exact ruler views +X,-X,+Y,-Y,+Z,-Z.\n{}\n",s.goal,data);
    for name in ["posx", "negx", "posy", "negy", "posz", "negz"] {
        images.push(dir.join(format!("ortho/{name}.png")));
    }
    for i in 0..4 {
        let path = raw.join(format!("photo{i}.jpg"));
        if path.is_file() {
            images.push(path);
        }
    }
    if let Some(a) = &s.audit_summary {
        *q += &format!("Measured deviations: {a}\n");
    }
    Ok(())
}

fn reconstruct(
    a: Shared,
    design: String,
    n: u32,
    cancel: CancellationToken,
    out: PathBuf,
    raw: PathBuf,
    m: schema::Manifest,
) -> Result<()> {
    let mut cal = fusion::Calibration::new(&m);
    let mut field = formats::load(&m, &raw, &cal, &cancel)?;
    // Freeze the same indexed topology that STL readback will recover.
    let soup = field.mesh.t.iter().map(|t| field.mesh.tri(t)).collect::<Vec<_>>();
    let (frozen, kept) = crate::mesh::Mesh::from_soup_kept(&soup);
    ensure!(!frozen.t.is_empty(), "No supported faces remain after welding");
    field.support = kept.iter().map(|&i| field.support[i as usize]).collect();
    field.mesh = frozen;
    drop(soup);
    let (lo, hi) = field.mesh.bounds();
    cal.settle_mm = [(lo[0] + hi[0]) as f64 / 2., (lo[1] + hi[1]) as f64 / 2., lo[2] as f64];
    field.mesh.settle();
    let anchors = m
        .caliper
        .as_ref()
        .map_or(vec![], |c| vec![cal.mm(c.point_a), cal.mm(c.point_b)]);
    let points = anchors.iter().map(|p| p.map(|x| x as f32)).collect::<Vec<_>>();
    let surface = Bvh::new(&field.mesh);
    for &p in &points {
        ensure!(
            surface
                .nearest_hit(&field.mesh, p, (field.h as f32 * 3.).max(0.5))
                .is_some(),
            "Caliper anchor outside observed surface"
        )
    }
    if let Some(f) = &m.fit {
        for region in &f.regions {
            ensure!(
                field
                    .mesh
                    .v
                    .iter()
                    .any(|&v| region.contains(cal.world(v.map(f64::from))))
                    || crate::bvh::scatter(&field.mesh, 10000, |_| true)
                        .iter()
                        .any(|(v, _)| region.contains(cal.world(v.map(f64::from)))),
                "No observed surface in requested fit region"
            );
        }
    }
    let policy = audit::Policy {
        calibration: cal,
        fit: m.fit.clone(),
        uncertainty_mm: m
            .caliper
            .as_ref()
            .and_then(|c| c.uncertainty_mm)
            .filter(|_| field.frames >= 3)
            .map(|u| u.hypot(field.h)),
        evidence: field.frames >= 3
            && m.coverage.tracking_fraction.is_some_and(|x| x >= 0.9)
            && m.coverage.hits.iter().all(|&x| x >= 2),
        anchors,
    };
    field.mesh.save_stl(&out.join("observed.stl"))?;
    write_atomic(&out.join("support.bin"), &field.support)?;
    write_atomic(&out.join("transforms.json"), &serde_json::to_vec(&policy)?)?;
    progress(&a, &design, n, "cleanup", 45, "Repairing working copy");
    let clean = cleanup::clean(&field.mesh, field.h as f32, m.mode == "area", &points)?;
    clean.mesh.save_stl(&out.join("clean.stl"))?;
    write_atomic(&out.join("synthetic.bin"), &clean.synthetic)?;
    ensure!(!cancel.is_cancelled(), "Cancelled");
    progress(&a, &design, n, "features", 50, "Measuring profiles and ruler views");
    let contours = features::sections(&field.mesh, &out)?;
    let views = render::write_ortho_views(&field.mesh, &out.join("ortho"))?;
    let synthetic_area = clean
        .mesh
        .t
        .iter()
        .zip(&clean.synthetic)
        .filter(|(_, s)| **s > 0)
        .map(|(t, _)| clean.mesh.area(t))
        .sum::<f32>();
    let features = json!({"schemaVersion":1,"referenceSha256":audit::reference(&out)?,"cleanSha256":audit::hash(&out.join("clean.stl"))?,
 "observed":features::properties(&field.mesh),"clean":features::properties(&clean.mesh),"features":features::detect(&field.mesh),"contours":contours,"views":views,"policy":policy,
 "gravityKnown":m.gravity.is_some(),"voxelMm":if field.frames>0{Some(field.h)}else{None},"frames":field.frames,"supportPlaneDetected":field.plane,"syntheticAreaMm2":synthetic_area,"removedComponents":clean.removed,"taubinDisplacementMm":clean.drift});
    write_atomic(&out.join("features.json"), &serde_json::to_vec(&features)?)?;
    for (i, rgb) in m.keyframes.iter().filter_map(|f| f.rgb.as_ref()).take(4).enumerate() {
        let img = image::open(raw.join(&rgb.path))?.thumbnail(1024, 1024).to_rgb8();
        img.save(raw.join(format!("photo{i}.jpg")))?;
    }
    Ok(())
}

pub async fn prepare(app: &Shared, id: &str, v: &Version, stop: &CancellationToken) -> Result<bool> {
    let Some(s) = &v.scan else { return Ok(true) };
    let (raw, dir) = paths(app, id, s)?;
    let (provider, script) = consent(app, id, s);
    let scripted = v.kind != Kind::Import;
    if !dir.join("features.json").is_file() {
        let _permit = app.scans.reconstruction.acquire().await?;
        let m: schema::Manifest = serde_json::from_slice(&fs::read(raw.join("scan.json"))?)?;
        ensure!(
            audit::hash(&raw.join("bundle.zip"))? == s.revision,
            "Scan archive has changed"
        );
        if !script && formats::primary(&m).is_none() && !formats::has_depth(&m) {
            return Ok(false);
        }
        progress(app, id, v.n, "reconstruction", 20, "Calibrating capture");
        if script {
            formats::preprocess(app, &m, &raw).await?;
        }
        let temp = raw.join(uuid::Uuid::new_v4().simple().to_string());
        fs::create_dir_all(&temp)?;
        let (a, design, n, cancel, out) = (app.clone(), id.to_owned(), v.n, stop.clone(), temp.clone());
        tokio::task::spawn_blocking(move || reconstruct(a, design, n, cancel, out, raw, m)).await??;
        ensure!(!stop.is_cancelled() && app.version(id, v.n).is_some(), "Cancelled");
        fs::create_dir_all(dir.parent().unwrap())?;
        fs::rename(&temp, &dir)?;
    }
    let data: Value = serde_json::from_slice(&fs::read(dir.join("features.json"))?)?;
    let revision = audit::reference(&dir)?;
    ensure!(
        data["referenceSha256"] == revision && data["cleanSha256"] == audit::hash(&dir.join("clean.stl"))?,
        "Damaged scan reference"
    );
    app.edit_version(id, v.n, |v| {
        if let Some(s) = &mut v.scan {
            s.preview_revision = Some(revision);
            s.phase = "preview".into();
            s.percent = 55;
        }
    });
    progress(app, id, v.n, "preview", 55, "Reference ready");
    if scripted && (!script || !provider || v.pick.is_none()) {
        return Ok(false);
    }
    if scripted {
        write_atomic(
            &app.folder(id, v.n).join("scan_profiles.json"),
            &serde_json::to_vec(&data["contours"]["profiles"])?,
        )?;
    }
    if !scripted {
        fs::copy(dir.join("clean.stl"), app.folder(id, v.n).join("model.stl"))?;
    }
    Ok(true)
}

#[cfg(test)]
mod sim_env;
#[cfg(test)]
mod tests;

/// Keep the strongest measured scripted attempt together with its parameters,
/// views and paint. The private checkpoint is never part of a design backup.
pub struct Candidate {
    version: Version,
    folder: PathBuf,
    quality: f64,
}
impl Drop for Candidate {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}
fn copy_attempt(from: &std::path::Path, to: &std::path::Path) -> Result<()> {
    fs::create_dir_all(to.join("views"))?;
    for name in [
        "model.stl",
        "model.py",
        "paint.json",
        "info.json",
        "sizes.json",
        "thumb.png",
        "audit_heatmap.bin",
        "audit.json",
    ] {
        let src = from.join(name);
        if src.is_file() {
            fs::copy(src, to.join(name))?;
        } else if to.join(name).is_file() {
            fs::remove_file(to.join(name))?;
        }
    }
    for entry in fs::read_dir(from.join("views")).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if entry.file_type()?.is_file() && entry.path().extension().is_some_and(|s| s == "png") {
            fs::copy(entry.path(), to.join("views").join(name))?;
        }
    }
    Ok(())
}
impl Candidate {
    pub fn consider(best: &mut Option<Self>, app: &App, id: &str, v: Version) -> Result<bool> {
        let Some(scan) = &v.scan else { return Ok(false) };
        let dir = app.folder(id, v.n);
        if !dir.join("model.stl").exists() || !v.stages.iter().any(|s| s.id == "mesh" && s.state == StageState::Passed)
        {
            return Ok(false);
        }
        let (private, reference) = paths(app, id, scan)?;
        let Ok(a) = audit::checked(&dir, &reference) else {
            return Ok(false);
        };
        if scan.audit_summary.as_ref().is_none_or(|s| s["runId"] != a["runId"]) {
            return Ok(false);
        }
        let score = a["scorePct"]
            .as_f64()
            .or_else(|| a["fit"]["scorePct"].as_f64())
            .unwrap_or(0.);
        let quality = score
            - a["raw"]["symmetric"]["rmsMm"].as_f64().unwrap_or(0.)
            - if a["verdict"] == "fail" { 100. } else { 0. };
        if best.as_ref().is_some_and(|old| old.quality >= quality) {
            return Ok(true);
        }
        let folder = private.join(format!("attempt-{}", uuid::Uuid::new_v4().simple()));
        copy_attempt(&dir, &folder)?;
        *best = Some(Self {
            version: v,
            folder,
            quality,
        });
        Ok(false)
    }
    pub fn restore(&self, app: &App, id: &str) -> Result<()> {
        let n = self.version.n;
        copy_attempt(&self.folder, &app.folder(id, n))?;
        app.edit_version(id, n, |v| {
            let log = std::mem::take(&mut v.log);
            *v = self.version.clone();
            v.log = log;
            v.log.push(format!("Kept measured attempt {} for review.", v.attempt));
        });
        Ok(())
    }
}

/// Restore derived data only. Approval and raw photographs never come from a backup.
pub fn validate_restored(root: &std::path::Path, v: &mut Version) -> Result<()> {
    let Some(s) = &mut v.scan else { return Ok(()) };
    ensure!(
        schema::hex(&s.session_id, 32)
            && schema::hex(&s.reference_id, 32)
            && schema::hex(&s.revision, 64)
            && schema::goal(&s.goal),
        "Invalid scan in backup"
    );
    let dir = root.join("scans").join(&s.reference_id);
    let data: Value = serde_json::from_slice(&fs::read(dir.join("features.json"))?)?;
    let hash = audit::reference(&dir)?;
    ensure!(
        data["referenceSha256"] == hash && data["cleanSha256"] == audit::hash(&dir.join("clean.stl"))?,
        "Damaged reference in backup"
    );
    s.preview_revision = Some(hash);
    if let Some(summary) = &s.audit_summary {
        let a = audit::checked(&root.join(format!("v{}", v.n)), &dir)?;
        ensure!(a["runId"] == summary["runId"], "Stale audit in backup");
    }
    v.log
        .push("Restored derived scan geometry. The private capture and photos are unavailable.".into());
    Ok(())
}
