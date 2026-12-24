//! Finds, installs and runs the programs Plinth builds on: Blender, the CAD kernel and Snapmaker Orca.

use crate::store::App;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::{io::AsyncWriteExt, process::Command};

pub const CAD_VERSION: &str = "build123d==0.14.0";

#[derive(Serialize)]
pub struct Tool {
    pub id: &'static str,
    pub name: &'static str,
    pub purpose: &'static str,
    pub path: Option<PathBuf>,
    pub installable: bool,
}

pub fn list(app: &App) -> Vec<Tool> {
    vec![
        Tool { id: "slicer", name: "Snapmaker Orca", purpose: "Turns models into printer files", path: slicer(app), installable: true },
        Tool { id: "cad", name: "CAD kernel", purpose: "Builds exact, functional parts", path: cad_python(app), installable: true },
        Tool { id: "blender", name: "Blender", purpose: "Sculpts figures and organic shapes", path: blender(app), installable: dnf() },
    ]
}

/// A command that never flashes a console window and dies with the app.
pub fn command(exe: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(exe);
    c.kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    c
}

fn first(paths: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    paths.into_iter().find(|p| p.is_file())
}

pub fn blender(app: &App) -> Option<PathBuf> {
    if let Some(p) = app.settings().blender_path.map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    // The newest installed version wins.
    let versions = |root: &str, exe: &str| {
        let number = |p: &PathBuf| -> f32 { p.file_name().and_then(|n| n.to_str()).and_then(|n| n.rsplit(' ').next()?.parse().ok()).unwrap_or(0.0) };
        let mut v: Vec<PathBuf> = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).collect();
        v.sort_by(|a, b| number(b).total_cmp(&number(a)));
        v.into_iter().map(|p| p.join(exe)).collect::<Vec<_>>()
    };
    let mut c = versions(r"C:\Program Files\Blender Foundation", "blender.exe");
    c.push("/Applications/Blender.app/Contents/MacOS/Blender".into());
    c.push("/snap/bin/blender".into());
    first(c).or_else(|| which::which("blender").ok())
}

pub fn cad_python(app: &App) -> Option<PathBuf> {
    let venv = app.dir.join("tools/cad");
    // Written last by the installer, so a half-finished install is not mistaken for a working one.
    if !venv.join("ready").is_file() {
        return None;
    }
    first([venv.join("Scripts/python.exe"), venv.join("bin/python")])
}

pub fn slicer(app: &App) -> Option<PathBuf> {
    if let Some(p) = app.settings().slicer_path.map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let own = app.dir.join("tools/slicer");
    first([
        own.join("Snapmaker_Orca/snapmaker-orca.exe"),
        own.join("squashfs-root/bin/snapmaker-orca"),
        own.join("Snapmaker Orca.app/Contents/MacOS/Snapmaker_Orca"),
        r"C:\Program Files\Snapmaker_Orca\snapmaker-orca.exe".into(),
        "/Applications/Snapmaker Orca.app/Contents/MacOS/Snapmaker_Orca".into(),
    ])
}

/// Folder that holds Snapmaker's machine, material and quality profiles.
pub fn profiles(slicer: &Path) -> Option<PathBuf> {
    slicer.ancestors().skip(1).take(3).flat_map(|d| [d.join("resources"), d.join("Resources")]).map(|r| r.join("profiles/Snapmaker")).find(|p| p.is_dir())
}

pub async fn install(app: &App, id: &str) -> Result<()> {
    std::fs::create_dir_all(app.dir.join("tools"))?;
    match id {
        "cad" => install_cad(app).await,
        "slicer" => install_slicer(app).await,
        "blender" => install_blender(app).await,
        _ => bail!("Plinth does not know that program"),
    }
}

fn say(app: &App, id: &str, text: String) {
    app.emit("install", serde_json::json!({ "id": id, "text": text }));
}

async fn run(mut c: Command, what: &str) -> Result<()> {
    let out = c.output().await.with_context(|| format!("{what} could not start"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{what} failed: {}", err.trim().lines().last().unwrap_or("no reason given"));
    }
    Ok(())
}

/// Newest release of a GitHub project: finds the wanted file, downloads it into `dir` and checks it is undamaged.
async fn download(app: &App, id: &str, project: &str, wanted: &str, dir: &Path) -> Result<PathBuf> {
    say(app, id, "Finding the newest version".into());
    let release: serde_json::Value = app
        .http
        .get(format!("https://api.github.com/repos/{project}/releases/latest"))
        .header("User-Agent", "plinth")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let asset = release["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"].as_str().is_some_and(|n| n.ends_with(wanted))))
        .context("There is no download for this computer")?;
    let url = asset["browser_download_url"].as_str().context("the download has no address")?;
    let digest = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).context("the download has no checksum")?;

    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    std::fs::create_dir_all(dir)?;
    let file = dir.join(format!("download-{}", wanted.trim_start_matches('.')));
    let mut r = app.http.get(url).header("User-Agent", "plinth").send().await?.error_for_status()?;
    let total = r.content_length().unwrap_or(0).max(1);
    let (mut got, mut shown, mut hash) = (0u64, 0u64, Sha256::new());
    let mut out = tokio::fs::File::create(&file).await?;
    while let Some(chunk) = r.chunk().await? {
        out.write_all(&chunk).await?;
        hash.update(&chunk);
        got += chunk.len() as u64;
        let pct = got * 100 / total;
        if pct != shown {
            shown = pct;
            say(app, id, format!("Downloading, {pct}%"));
        }
    }
    out.flush().await?;
    drop(out);
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if sum != digest {
        std::fs::remove_file(&file)?;
        bail!("The download was damaged on the way. Try again.");
    }
    Ok(file)
}

/// uv brings the exact Python the CAD kernel is made for, so it does not matter which one the system has, if any.
async fn uv(app: &App) -> Result<PathBuf> {
    if let Ok(p) = which::which("uv") {
        return Ok(p);
    }
    let dir = app.dir.join("tools/uv");
    let name = if cfg!(windows) { "uv.exe" } else { "uv" };
    let wanted = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", _) => "uv-x86_64-pc-windows-msvc.zip",
        ("macos", "aarch64") => "uv-aarch64-apple-darwin.tar.gz",
        ("macos", _) => "uv-x86_64-apple-darwin.tar.gz",
        (_, "aarch64") => "uv-aarch64-unknown-linux-gnu.tar.gz",
        _ => "uv-x86_64-unknown-linux-gnu.tar.gz",
    };
    let find = || first([dir.join(name), dir.join(wanted.trim_end_matches(".tar.gz")).join(name)]);
    if let Some(p) = find() {
        return Ok(p);
    }
    let file = download(app, "cad", "astral-sh/uv", wanted, &dir).await?;
    if cfg!(windows) {
        let (file, dir) = (file.clone(), dir.clone());
        tokio::task::spawn_blocking(move || -> Result<()> { Ok(zip::ZipArchive::new(std::fs::File::open(file)?)?.extract(dir)?) }).await??;
    } else {
        let mut c = command("tar");
        c.arg("-xzf").arg(&file).arg("-C").arg(&dir);
        run(c, "Unpacking uv").await?;
    }
    std::fs::remove_file(&file)?;
    find().context("uv unpacked, but its program is missing")
}

async fn install_cad(app: &App) -> Result<()> {
    let venv = app.dir.join("tools/cad");
    if venv.exists() {
        std::fs::remove_dir_all(&venv)?;
    }
    let uv = uv(app).await?;
    say(app, "cad", "Setting up Python".into());
    let mut c = command(&uv);
    c.args(["venv", "--python", "3.12"]).arg(&venv);
    run(c, "Python setup").await?;
    let python = if cfg!(windows) { venv.join("Scripts/python.exe") } else { venv.join("bin/python") };
    say(app, "cad", "Downloading the CAD kernel".into());
    let mut c = command(&uv);
    c.args(["pip", "install", "--python"]).arg(&python).arg(CAD_VERSION);
    run(c, "The CAD kernel download").await?;
    say(app, "cad", "Checking it works".into());
    let mut c = command(&python);
    c.args(["-c", "import build123d"]);
    run(c, "The CAD kernel").await?;
    std::fs::write(venv.join("ready"), CAD_VERSION)?;
    Ok(())
}

/// Fedora has Blender in its own software. The system asks for the password in its own window.
async fn install_blender(app: &App) -> Result<()> {
    if !dnf() {
        bail!("Plinth can't install this one here. Get it from blender.org.");
    }
    say(app, "blender", "Installing from Fedora. Your system asks for your password".into());
    let mut c = command("pkexec");
    c.args(["dnf", "install", "-y", "blender"]);
    run(c, "Installing Blender").await?;
    blender(app).map(|_| ()).context("Blender was installed, but Plinth can't find it")
}

fn dnf() -> bool {
    cfg!(target_os = "linux") && which::which("dnf").is_ok() && which::which("pkexec").is_ok()
}

async fn install_slicer(app: &App) -> Result<()> {
    let wanted = if cfg!(windows) {
        "portable.zip"
    } else if cfg!(target_os = "macos") {
        ".dmg"
    } else {
        "x86_64.AppImage"
    };
    let dir = app.dir.join("tools/slicer");
    let file = download(app, "slicer", "Snapmaker/OrcaSlicer", wanted, &dir).await?;
    say(app, "slicer", "Unpacking".into());
    if cfg!(windows) {
        let (file, dir) = (file.clone(), dir.clone());
        tokio::task::spawn_blocking(move || -> Result<()> { Ok(zip::ZipArchive::new(std::fs::File::open(file)?)?.extract(dir)?) }).await??;
    } else if cfg!(target_os = "macos") {
        let mount = dir.join("mount");
        let mut c = command("hdiutil");
        c.args(["attach", "-nobrowse", "-readonly", "-mountpoint"]).arg(&mount).arg(&file);
        run(c, "Opening the download").await?;
        let copied = async {
            let app_dir = std::fs::read_dir(&mount)?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "app")).context("the download has no app in it")?;
            let mut c = command("ditto");
            c.arg(app_dir).arg(dir.join("Snapmaker Orca.app"));
            run(c, "Copying the slicer").await
        }
        .await;
        let mut c = command("hdiutil");
        c.arg("detach").arg(&mount);
        let _ = c.output().await;
        copied?;
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
        }
        let mut c = command(&file);
        c.arg("--appimage-extract").current_dir(&dir);
        run(c, "Unpacking the slicer").await?;
    }
    std::fs::remove_file(&file)?;
    let exe = slicer(app).context("The slicer unpacked, but its program is missing")?;
    profiles(&exe).context("The slicer unpacked, but its printer profiles are missing")?;
    Ok(())
}
