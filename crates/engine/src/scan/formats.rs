use super::{fusion::*, schema::*};
use crate::{
    mesh::*,
    store::{write_atomic, App},
    tools,
};
use anyhow::{ensure, Context, Result};
use std::{path::Path, process::Stdio, time::Duration};
use tokio_util::sync::CancellationToken;
const USD: &str = include_str!("../../runtime/import_usdz.py");
const NUMPY: &str = include_str!("../../runtime/reconstruct_scan.py");

pub fn primary(m: &Manifest) -> Option<&Surface> {
    m.meshes.iter().find(|x| x.meters_per_unit.is_some())
}
pub fn has_depth(m: &Manifest) -> bool {
    m.keyframes.iter().any(|f| f.depth.is_some() && f.tracking == "normal")
}
fn command(exe: &Path, dir: &Path) -> tokio::process::Command {
    let mut c = tools::command(exe);
    c.current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_clear();
    for key in ["SystemRoot", "WINDIR", "PATH", "LANG", "TMPDIR", "TEMP", "TMP"] {
        if let Some(v) = std::env::var_os(key) {
            c.env(key, v);
        }
    }
    c.env("HOME", dir)
        .env("USERPROFILE", dir)
        .env("APPDATA", dir)
        .env("LOCALAPPDATA", dir);
    c
}
pub async fn preprocess(app: &App, m: &Manifest, dir: &Path) -> Result<()> {
    if primary(m).is_some() {
        return Ok(());
    }
    if has_depth(m) {
        if let Some(python) = tools::cad_python(app).filter(|_| std::env::var_os("PLINTH_SCAN_NUMPY").is_some()) {
            write_atomic(&dir.join("filter.py"), NUMPY.as_bytes())?;
            let mut c = command(&python, dir);
            c.args([
                "-I",
                "-B",
                "filter.py",
                &(Calibration::new(m).mm_per_m / 1000.).to_string(),
            ]);
            ensure!(
                tokio::time::timeout(Duration::from_secs(180), c.status())
                    .await??
                    .success(),
                "NumPy scan filtering failed. Disable PLINTH_SCAN_NUMPY to use Rust."
            );
        }
        return Ok(());
    }
    let blender = tools::blender(app).context(
        "USDZ_DECODER_REQUIRED: Install Blender with USD support or include an OBJ, STL, PLY or tracked depth.",
    )?;
    write_atomic(&dir.join("import_usdz.py"), USD.as_bytes())?;
    let _ = std::fs::remove_file(dir.join("converted.obj"));
    let mut c = command(&blender, dir);
    c.args([
        "--background",
        "--factory-startup",
        "--disable-autoexec",
        "--offline-mode",
        "--python-exit-code",
        "9",
        "--python",
        "import_usdz.py",
        "--",
        &m.meshes[0].path,
    ]);
    ensure!(
        tokio::time::timeout(Duration::from_secs(120), c.status())
            .await??
            .success(),
        "USDZ conversion failed. Supply a static companion mesh."
    );
    Ok(())
}
pub fn load(m: &Manifest, dir: &Path, cal: &Calibration, stop: &CancellationToken) -> Result<Field> {
    if primary(m).is_none() && has_depth(m) {
        return fuse(m, dir, cal, stop);
    }
    let spec = primary(m).or_else(|| m.meshes.first()).context("Missing surface")?;
    let name = if spec.meters_per_unit.is_none() {
        "converted.obj"
    } else {
        &spec.path
    };
    let path = dir.join(name);
    ensure!(path.metadata()?.len() <= 128 << 20, "Mesh limit");
    let mesh = transform_f64(&std::fs::read(path)?, name.rsplit('.').next().unwrap(), |v| {
        cal.mm(spec.mesh_to_world.world(mul(v, spec.meters_per_unit.unwrap_or(1.))))
    })?;
    // Clip in source coordinates, before gravity alignment changes the crop axes.
    let mut soup = vec![];
    for (i, t) in mesh.t.iter().enumerate() {
        if i % 4096 == 0 {
            ensure!(!stop.is_cancelled(), "Cancelled")
        }
        let mut poly = mesh.tri(t).map(|v| cal.world(v.map(f64::from))).to_vec();
        for d in AX {
            for (edge, sign) in [(m.bounds.min[d], 1.), (m.bounds.max[d], -1.)] {
                let mut next = vec![];
                for j in 0..poly.len() {
                    let (a, b) = (poly[j], poly[(j + 1) % poly.len()]);
                    let inside = |v: D| (v[d] - edge) * sign >= -1e-9;
                    if inside(a) {
                        next.push(a)
                    }
                    if inside(a) != inside(b) {
                        next.push(plus(a, mul(diff(b, a), (edge - a[d]) / (b[d] - a[d]))));
                    }
                }
                poly = next;
            }
        }
        for j in 2..poly.len() {
            soup.push([poly[0], poly[j - 1], poly[j]].map(|v| cal.mm(v).map(|x| x as f32)));
        }
        ensure!(soup.len() <= 1_000_000, "Crop complexity limit");
    }
    let mesh = Mesh::from_soup(&soup);
    ensure!(!mesh.t.is_empty(), "No surface inside capture bounds");
    Ok(Field {
        support: vec![1; mesh.t.len()],
        mesh,
        h: 0.1,
        frames: 0,
        plane: false,
    })
}
