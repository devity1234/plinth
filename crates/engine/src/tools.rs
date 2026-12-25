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
    // Inside a Linux AppImage, its own libraries crash programs of the computer (Blender, curl, claude and so on).
    if std::env::var_os("APPIMAGE").is_some() || std::env::var_os("APPDIR").is_some() {
        for k in ["LD_LIBRARY_PATH", "LD_PRELOAD", "APPIMAGE", "APPDIR", "OWD", "ARGV0", "PYTHONHOME", "PYTHONPATH", "PERLLIB", "QT_PLUGIN_PATH", "GSETTINGS_SCHEMA_DIR", "GDK_PIXBUF_MODULE_FILE", "GTK_DATA_PREFIX", "GTK_EXE_PREFIX", "GTK_IM_MODULE_FILE", "GTK_PATH", "GTK_THEME", "GIO_EXTRA_MODULES"] {
            c.env_remove(k);
        }
    }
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
    let half = own.join(UNFINISHED).is_file();
    // Without its printer profiles it can't slice anything.
    let whole = |p: &PathBuf| p.is_file() && profiles(p).is_some() && !(half && p.starts_with(&own));
    [
        own.join("Snapmaker_Orca/snapmaker-orca.exe"),
        own.join("squashfs-root/bin/snapmaker-orca"),
        own.join("Snapmaker Orca.app/Contents/MacOS/Snapmaker_Orca"),
        r"C:\Program Files\Snapmaker_Orca\snapmaker-orca.exe".into(),
        "/Applications/Snapmaker Orca.app/Contents/MacOS/Snapmaker_Orca".into(),
    ]
    .into_iter()
    .find(whole)
}

/// Lies in the slicer's folder while it is unpacked, so one that was cut short is not mistaken for a working one.
const UNFINISHED: &str = "unfinished";

/// Folder that holds Snapmaker's machine, material and quality profiles.
pub fn profiles(slicer: &Path) -> Option<PathBuf> {
    slicer.ancestors().skip(1).take(3).flat_map(|d| [d.join("resources"), d.join("Resources")]).map(|r| r.join("profiles/Snapmaker")).find(|p| p.is_dir())
}

pub async fn install(app: &App, id: &str) -> Result<()> {
    let at = list(app).iter().position(|t| t.id == id).context("Plinth does not know that program")?;
    let _turn = match app.installing[at].try_lock() {
        Ok(turn) => turn,
        Err(_) => {
            // Asked for twice, for example from the computer and a phone: the first one did the work for both.
            let turn = app.installing[at].lock().await;
            if list(app)[at].path.is_some() {
                return Ok(());
            }
            turn
        }
    };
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
    // Long enough for a slow line or a password that has to be found first, but not for ever.
    let out = tokio::time::timeout(std::time::Duration::from_secs(30 * 60), c.output()).await.with_context(|| format!("{what} took too long"))?.with_context(|| format!("{what} could not start"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{what} failed: {}", err.trim().lines().last().unwrap_or("no reason given"));
    }
    Ok(())
}

/// Address and checksum of the wanted file in the newest release. None when the release has no such file.
async fn newest(app: &App, project: &str, wanted: &str) -> Result<Option<(String, String)>> {
    let ask = app.http.get(format!("https://api.github.com/repos/{project}/releases/latest")).header("User-Agent", "plinth");
    let release: serde_json::Value = ask.send().await?.error_for_status()?.json().await?;
    let assets = release["assets"].as_array().context("the answer lists no files")?;
    let Some(a) = assets.iter().find(|x| x["name"].as_str().is_some_and(|n| n.ends_with(wanted))) else { return Ok(None) };
    let url = a["browser_download_url"].as_str().context("the download has no address")?;
    let digest = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).context("the download has no checksum")?;
    Ok(Some((url.into(), digest.into())))
}

async fn newest_from_page(app: &App, project: &str, wanted: &str) -> Result<(String, String)> {
    let get = |url: String| app.http.get(url).header("User-Agent", "plinth").send();
    let latest = get(format!("https://github.com/{project}/releases/latest")).await?.error_for_status()?;
    let tag = latest.url().path().split("/tag/").nth(1).context("GitHub did not say which version is newest")?.to_string();
    let page = get(format!("https://github.com/{project}/releases/expanded_assets/{tag}")).await?.error_for_status()?.text().await?;
    let (path, digest) = on_page(&page, wanted).context("There is no download for this computer")?;
    Ok((format!("https://github.com{path}"), digest))
}

/// The page lists every file as a link, followed by that file's checksum before the next link.
fn on_page(page: &str, wanted: &str) -> Option<(String, String)> {
    let sum = regex::Regex::new(r"sha256:([0-9a-f]{64})").unwrap();
    page.split("href=\"").skip(1).find_map(|part| {
        let path = part.split('"').next()?;
        (path.contains("/releases/download/") && path.ends_with(wanted)).then_some(())?;
        Some((path.to_string(), sum.captures(part)?[1].to_string()))
    })
}

/// Newest release of a GitHub project: finds the wanted file, downloads it into `dir` and checks it is undamaged.
async fn download(app: &App, id: &str, project: &str, wanted: &str, dir: &Path) -> Result<PathBuf> {
    say(app, id, "Finding the newest version".into());
    let (url, digest) = match newest(app, project, wanted).await {
        Ok(Some(x)) => x,
        Ok(None) => bail!("There is no download for this computer"),
        // GitHub answers only so many questions an hour per network. Its release page says the same without a limit.
        Err(_) => newest_from_page(app, project, wanted).await?,
    };

    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    std::fs::create_dir_all(dir)?;
    let file = dir.join(format!("download-{}", wanted.trim_start_matches('.')));
    let mut r = app.http.get(&url).header("User-Agent", "plinth").send().await?.error_for_status()?;
    let total = r.content_length().unwrap_or(0).max(1);
    let (mut got, mut shown, mut hash) = (0u64, 0u64, Sha256::new());
    let mut out = tokio::fs::File::create(&file).await?;
    // A connection that went quiet would otherwise hold the install forever.
    while let Some(chunk) = tokio::time::timeout(std::time::Duration::from_secs(60), r.chunk()).await.context("The download stopped. Check your internet connection and try again.")?? {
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
    std::fs::write(dir.join(UNFINISHED), "")?;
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
    std::fs::remove_file(dir.join(UNFINISHED))?;
    let exe = slicer(app).context("The slicer unpacked, but its program is missing")?;
    profiles(&exe).context("The slicer unpacked, but its printer profiles are missing")?;
    if cfg!(target_os = "linux") {
        let out = command(&exe).arg("--help").output().await?;
        if let Some(why) = too_old(&String::from_utf8_lossy(&out.stderr)) {
            bail!("{why}");
        }
    }
    Ok(())
}

/// Snapmaker builds its slicer for recent Linux systems only. Older ones can't even start it.
pub fn too_old(said: &str) -> Option<&'static str> {
    (said.contains("GLIBC") && said.contains("not found")).then_some("Snapmaker's slicer needs a newer Linux than this one: Ubuntu 24.04, Debian 13, Fedora 40 or later. Everything else in Plinth works here.")
}

#[cfg(test)]
mod tests {
    use super::on_page;

    #[test]
    fn a_release_page_gives_the_right_file_with_its_own_checksum() {
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let page = format!(
            r#"<a href="/x/y/releases/download/v1/y-mac.dmg">y</a> <span>sha256:{a}</span> <a href="/x/y/releases/download/v1/y-win.zip">y</a> <span>sha256:{b}</span> <a href="/x/y/archive/v1-win.zip">src</a>"#
        );
        assert_eq!(on_page(&page, "win.zip"), Some(("/x/y/releases/download/v1/y-win.zip".into(), b)));
        assert_eq!(on_page(&page, ".rpm"), None);
        // Without a checksum it can't be checked, so it is not used.
        assert_eq!(on_page(r#"<a href="/x/y/releases/download/v1/y.zip">"#, ".zip"), None);
    }

    /// Asks the real site. Run by hand: cargo test -- --ignored github
    #[tokio::test]
    #[ignore]
    async fn github_page_and_answer_agree() {
        let http = reqwest::Client::new();
        for (project, wanted) in [("astral-sh/uv", "uv-x86_64-pc-windows-msvc.zip"), ("Snapmaker/OrcaSlicer", "x86_64.AppImage")] {
            let r = http.get(format!("https://github.com/{project}/releases/latest")).send().await.unwrap();
            let tag = r.url().path().split("/tag/").nth(1).unwrap().to_string();
            let page = http.get(format!("https://github.com/{project}/releases/expanded_assets/{tag}")).send().await.unwrap().text().await.unwrap();
            println!("{:?}", on_page(&page, wanted).unwrap());
        }
    }
}
