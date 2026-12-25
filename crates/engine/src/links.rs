//! Models from the web: a pasted link, or a file caught when the person presses a site's own
//! "open in slicer" or download button in Plinth's browser window.

use crate::{gallery, mesh, model::*, pipeline, slicer, store::*};
use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use reqwest::Url;
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    io::Read,
    net::{IpAddr, SocketAddr},
    time::Duration,
};

const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36";
const LARGEST: usize = 512 << 20;

/// A page about a model. Its file has to be downloaded there, by the person.
#[derive(Clone, Serialize, Debug, Default)]
pub struct Page {
    pub url: String,
    pub site: String,
    pub title: String,
    pub cover: String,
    pub author: String,
    pub license: String,
    pub minutes: Option<u32>,
    pub grams: Option<f32>,
}

pub enum Found {
    Page(Page),
    Designs(Vec<String>),
}

/// "bambustudio://open?file=https%3A%2F%2F..." and the like, as model sites use them. Gives the file's address.
pub fn slicer_link(link: &str) -> Option<String> {
    let (scheme, rest) = link.split_once(':')?;
    let scheme = scheme.to_lowercase();
    if !["bambustudio", "bambustudioopen", "orcaslicer", "snapmaker-orca", "snapmakerorca", "prusaslicer", "crealityprintlink", "cura", "elegooslicer", "plinth"].contains(&scheme.as_str()) {
        return None;
    }
    let file = match Url::parse(link).ok()?.query_pairs().find(|(k, _)| k == "file" || k == "url") {
        Some((_, v)) => v.into_owned(),
        // The Mac form has the address right after the slashes.
        None => Url::parse(&format!("http://x/?f={}", rest.trim_start_matches('/'))).ok()?.query_pairs().next()?.1.into_owned(),
    };
    file.starts_with("http").then_some(file)
}

/// Only addresses on the open internet. A link must not make Plinth talk to the router or to other devices at home.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            !(a.is_private() || a.is_loopback() || a.is_link_local() || a.is_unspecified() || a.is_multicast() || a.is_broadcast() || o[0] == 0 || o[0] >= 240 || (o[0] == 100 && (64..128).contains(&o[1])) || (o[0] == 192 && o[1] == 0 && o[2] == 0))
        }
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => public(v4.into()),
            None => a.segments()[0] & 0xe000 == 0x2000,
        },
    }
}

struct Got {
    name: String,
    html: bool,
    body: Vec<u8>,
}

async fn get(address: &str) -> Result<Got> {
    let mut url = Url::parse(address.trim()).context("That is not a link")?;
    for _ in 0..6 {
        if !matches!(url.scheme(), "https" | "http") {
            bail!("Use a link that starts with https://");
        }
        let host = url.host_str().context("That is not a link")?.to_string();
        let port = url.port_or_known_default().unwrap_or(443);
        let ips: Vec<SocketAddr> = tokio::net::lookup_host((host.trim_matches(['[', ']']), port)).await.with_context(|| format!("{host} can't be reached"))?.collect();
        if ips.is_empty() || !ips.iter().all(|a| public(a.ip())) {
            bail!("That link does not lead to a website");
        }
        // Connects to exactly the addresses that were just checked, and checks again after every redirect.
        let http = reqwest::Client::builder().user_agent(AGENT).redirect(reqwest::redirect::Policy::none()).no_proxy().resolve_to_addrs(&host, &ips).connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(300)).build()?;
        let r = http.get(url.clone()).send().await.with_context(|| format!("{host} does not answer"))?;
        if r.status().is_redirection() {
            let to = r.headers().get("location").and_then(|l| l.to_str().ok()).context("That link leads nowhere")?;
            url = url.join(to)?;
            continue;
        }
        if !r.status().is_success() {
            bail!("{host} refused the download ({})", r.status().as_u16());
        }
        let head = |k: &str| r.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let html = head("content-type").contains("text/html");
        let name = file_name(&head("content-disposition"), &url);
        let mut body = vec![];
        let mut s = r.bytes_stream();
        while let Some(part) = s.next().await {
            body.extend_from_slice(&part?);
            if body.len() > if html { 4 << 20 } else { LARGEST } {
                if html {
                    break;
                }
                bail!("That file is larger than 512 MB");
            }
        }
        return Ok(Got { name, html, body });
    }
    bail!("That link goes in circles")
}

fn file_name(disposition: &str, url: &Url) -> String {
    let given = disposition.split(';').find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        k.starts_with("filename").then(|| v.trim_matches('"').trim_start_matches("UTF-8''").to_string())
    });
    // Signed addresses often carry the real name in "name".
    let raw = given.or_else(|| url.query_pairs().find(|(k, _)| k == "name").map(|(_, v)| v.into_owned())).or_else(|| url.path_segments()?.next_back().map(String::from)).unwrap_or_default();
    let raw = Url::parse(&format!("http://x/?f={}", raw.replace('+', "%2B").replace('&', "%26").replace('#', "%23"))).ok().and_then(|u| u.query_pairs().next().map(|(_, v)| v.into_owned())).unwrap_or(raw);
    raw.rsplit(['/', '\\']).next().unwrap_or("").to_string()
}

fn id_after(url: &str, site: &str, word: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    let host = u.host_str()?;
    if host != site && !host.ends_with(&format!(".{site}")) {
        return None;
    }
    let mut parts = u.path_segments()?.skip_while(|p| *p != word);
    parts.next()?;
    let id: String = parts.next()?.chars().take_while(char::is_ascii_digit).collect();
    (!id.is_empty()).then_some(id)
}

/// What the site tells everyone about a model. None when it is not a page about one.
async fn about(app: &App, url: &str) -> Option<Page> {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let ask = |r: reqwest::RequestBuilder| async { r.header("user-agent", AGENT).timeout(Duration::from_secs(12)).send().await.ok()?.json::<Value>().await.ok() };
    if let Some(id) = id_after(url, "makerworld.com", "models") {
        let v = ask(app.http.get(format!("https://makerworld.com/api/v1/design-service/design/{id}"))).await.unwrap_or(Value::Null);
        let list = v["instances"].as_array().cloned().unwrap_or_default();
        let wanted = url.split("profileId-").nth(1).map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>());
        let i = list.iter().find(|i| wanted.as_ref().is_some_and(|w| i["profileId"].to_string() == *w)).or_else(|| list.iter().find(|i| i["id"] == v["defaultInstanceId"])).or(list.first()).cloned().unwrap_or(Value::Null);
        return Some(Page {
            url: url.into(),
            site: "MakerWorld".into(),
            title: text(&v["title"]),
            cover: text(&v["coverUrl"]),
            author: text(&v["designCreator"]["name"]),
            license: text(&v["license"]),
            minutes: i["prediction"].as_f64().map(|s| (s / 60.0).round() as u32).filter(|m| *m > 0),
            grams: i["weight"].as_f64().map(|g| g as f32).filter(|g| *g > 0.0),
        });
    }
    if let Some(id) = id_after(url, "printables.com", "model") {
        let q = json!({ "query": "query($id: ID!){ print(id:$id){ name image{filePath} user{publicUsername} license{name} } }", "variables": { "id": id } });
        let v = ask(app.http.post("https://api.printables.com/graphql/").json(&q)).await.map(|v| v["data"]["print"].clone()).unwrap_or(Value::Null);
        let cover = text(&v["image"]["filePath"]);
        return Some(Page {
            url: url.into(),
            site: "Printables".into(),
            title: text(&v["name"]),
            cover: if cover.is_empty() { cover } else { format!("https://media.printables.com/{cover}") },
            author: text(&v["user"]["publicUsername"]),
            license: text(&v["license"]["name"]),
            ..Default::default()
        });
    }
    None
}

fn site_of(url: &str) -> String {
    Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string())).unwrap_or_default()
}

/// Follows a link: a file becomes designs, a page is described.
/// `page` is where the person found the file, if they came from one.
pub async fn follow(app: &Shared, link: &str, page: Option<&str>, pick: Option<Pick>) -> Result<Found> {
    let link = slicer_link(link).unwrap_or_else(|| link.trim().to_string());
    let link = if link.contains("://") { link } else { format!("https://{link}") };
    if let Some(n) = gallery::number(&link) {
        return Ok(Found::Designs(vec![gallery::get(app, n, pick).await?]));
    }
    if page.is_none() {
        if let Some(p) = about(app, &link).await {
            return Ok(Found::Page(p));
        }
    }
    let got = match get(&link).await {
        Ok(g) => g,
        // Many model sites turn programs away but open fine in a browser.
        Err(e) if format!("{e:#}").contains("(403)") && page.is_none() => return Ok(Found::Page(Page { site: site_of(&link), url: link, ..Default::default() })),
        Err(e) => return Err(e),
    };
    if got.html {
        if page.is_some() {
            bail!("The site sent a web page instead of the model. Check that you are signed in there.");
        }
        let html = String::from_utf8_lossy(&got.body);
        let meta = |k: &str| {
            let re = regex::Regex::new(&format!(r#"(?i)<meta[^>]+(?:property|name)="{k}"[^>]+content="([^"]*)""#)).ok()?;
            Some(re.captures(&html)?[1].replace("&amp;", "&").replace("&#39;", "'").replace("&quot;", "\""))
        };
        return Ok(Found::Page(Page { site: site_of(&link), title: meta("og:title").unwrap_or_default(), cover: meta("og:image").filter(|c| c.starts_with("https://")).unwrap_or_default(), url: link, ..Default::default() }));
    }
    let source = match page {
        Some(p) => Some(source(app, p).await),
        None => Some(Source { site: site_of(&link), url: link, title: String::new(), author: String::new(), license: String::new() }),
    };
    Ok(Found::Designs(import(app, got.body, &got.name, source, pick, None).await?))
}

pub async fn source(app: &App, page: &str) -> Source {
    let p = about(app, page).await.unwrap_or_else(|| Page { url: page.into(), site: site_of(page), ..Default::default() });
    Source { url: p.url, site: p.site, title: p.title, author: p.author, license: p.license }
}

struct Piece {
    name: String,
    mesh: mesh::Mesh,
}

/// One file can hold several plates or, zipped, several models. Each becomes its own design.
fn unpack(body: Vec<u8>, name: &str) -> Result<Vec<Piece>> {
    open_file(body, name, true)
}
fn open_file(body: Vec<u8>, name: &str, outer: bool) -> Result<Vec<Piece>> {
    let ext = name.rsplit_once('.').map(|x| x.1.to_lowercase()).unwrap_or_default();
    let stem = |n: &str| n.rsplit(['/', '\\']).next().unwrap_or(n).rsplit_once('.').map_or(n, |x| x.0).replace(['_', '-', '+'], " ").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(70).collect::<String>();
    if body.starts_with(b"PK") {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&body)).context("that file is damaged")?;
        let names: Vec<String> = zip.file_names().map(String::from).collect();
        if !names.iter().any(|n| n.to_lowercase().ends_with(".model")) {
            // A zip in a zip in a zip would come back here for ever.
            if !outer {
                return Ok(vec![]);
            }
            let models: Vec<String> = names.into_iter().filter(|n| !n.contains("__MACOSX") && [".stl", ".obj", ".3mf"].iter().any(|e| n.to_lowercase().ends_with(e))).collect();
            if models.is_empty() {
                bail!("There is no STL, OBJ or 3MF model in that file");
            }
            if models.len() > 24 {
                bail!("That file holds {} models. Unpack it and drop the ones you want.", models.len());
            }
            let (mut out, mut total) = (vec![], 0);
            for n in models {
                let mut inner = vec![];
                zip.by_name(&n)?.take(LARGEST as u64).read_to_end(&mut inner)?;
                total += inner.len();
                if total > 2 * LARGEST as usize {
                    bail!("The models in that file are too large. Unpack it and drop the ones you want.");
                }
                if inner.starts_with(b"PK") && !n.to_lowercase().ends_with(".3mf") {
                    continue;
                }
                out.extend(open_file(inner, &n, false)?);
            }
            return Ok(out);
        }
        let plates = mesh::load_3mf(&body)?;
        let many = plates.len();
        return Ok(plates.into_iter().enumerate().map(|(i, (label, mesh))| Piece { name: if many == 1 { stem(name) } else if label.is_empty() { format!("{} (plate {} of {many})", stem(name), i + 1) } else { format!("{} ({label})", stem(name)) }, mesh }).collect());
    }
    let kind = if ["stl", "obj"].contains(&ext.as_str()) { ext } else if mesh::looks_like_stl(&body) { "stl".into() } else { bail!("Use an STL, OBJ or 3MF model, or a picture as a reference") };
    Ok(vec![Piece { name: stem(name), mesh: mesh::Mesh::read(&body, &kind)? }])
}

/// Settings that this printer has, in a plastic and colour that are loaded.
pub fn suit(app: &App, print_on: Option<&str>, options: &mut SliceOptions) {
    if let Some(q) = print_on.and_then(|id| app.printer(id)) {
        options.machine = q.machine;
    }
    if let Ok(profiles) = slicer::load(app) {
        slicer::fit_options(&profiles, options);
        let spools = crate::printers::spools(app, print_on, &options.machine);
        crate::printers::use_loaded(&profiles, options, &spools);
    }
}

/// A file from the open internet.
pub async fn fetch(address: &str) -> Result<Vec<u8>> {
    let got = get(address).await?;
    if got.html {
        bail!("There is no file behind that link");
    }
    Ok(got.body)
}

pub async fn import(app: &Shared, body: Vec<u8>, name: &str, source: Option<Source>, pick: Option<Pick>, print_on: Option<String>) -> Result<Vec<String>> {
    if body.starts_with(b"PK") && body.len() < 64 << 20 {
        // A package that was made for the gallery, handed over as a file.
        let (to, b, who) = (app.clone(), body.clone(), pick.clone());
        if let Some(id) = tokio::task::spawn_blocking(move || gallery::open(&to, &b, None, who)).await?? {
            pipeline::spawn(app, &id, 1, pipeline::From::Start);
            return Ok(vec![id]);
        }
    }
    let n = name.to_string();
    let pieces = tokio::task::spawn_blocking(move || unpack(body, &n)).await??;
    let title = source.as_ref().map(|s| s.title.clone()).unwrap_or_default();
    let many = pieces.len();
    let mut ids = vec![];
    for (i, p) in pieces.into_iter().enumerate() {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let dir = app.folder(&id, 1);
        std::fs::create_dir_all(&dir)?;
        let out = dir.join("model.stl");
        let mesh = p.mesh;
        tokio::task::spawn_blocking(move || mesh.save_stl(&out)).await??;
        let mut options = app.settings().defaults;
        suit(app, print_on.as_deref(), &mut options);
        let mut v = pipeline::blank_version(1, String::new(), Kind::Import, Engine::Import, pick.clone(), options);
        v.auto_print = print_on.clone();
        let name = match (title.is_empty(), many) {
            (true, _) if p.name.is_empty() => "Model".to_string(),
            (true, _) => p.name,
            (false, 1) => title.clone(),
            (false, _) => format!("{title} ({} of {many})", i + 1),
        };
        let now = chrono::Utc::now();
        app.put_design(Design { id: id.clone(), title: name, created_at: now, updated_at: now, remixed_from: None, source: source.clone(), starred: false, versions: vec![v] })?;
        pipeline::spawn(app, &id, 1, pipeline::From::Start);
        ids.push(id);
    }
    Ok(ids)
}

/// A file caught in the browser window. Every open window hears about it, good or bad.
pub async fn caught(app: Shared, what: Caught, page: String) {
    app.emit("fetching", json!({ "page": page }));
    let r = match what {
        Caught::Link(l) => follow(&app, &l, Some(&page), app.last_pick()).await,
        Caught::File(path) => async {
            let body = tokio::fs::read(&path).await?;
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("model").to_string();
            let _ = tokio::fs::remove_file(&path).await;
            Ok(Found::Designs(import(&app, body, &name, Some(source(&app, &page).await), app.last_pick(), None).await?))
        }
        .await,
    };
    match r {
        Ok(Found::Designs(ids)) => app.emit("caught", json!({ "ids": ids })),
        Ok(Found::Page(_)) => app.emit("caught", json!({ "error": "That button did not lead to a model" })),
        Err(e) => app.emit("caught", json!({ "error": format!("{e:#}") })),
    }
}
pub enum Caught {
    Link(String),
    File(std::path::PathBuf),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_links_model_sites_use() {
        let want = Some("https://cdn.example.com/a b.3mf?sig=1&x=2".to_string());
        assert_eq!(slicer_link("bambustudio://open?file=https%3A%2F%2Fcdn.example.com%2Fa%20b.3mf%3Fsig%3D1%26x%3D2"), want);
        assert_eq!(slicer_link("bambustudioopen://https%3A%2F%2Fcdn.example.com%2Fa%20b.3mf%3Fsig%3D1%26x%3D2"), want);
        assert_eq!(slicer_link("prusaslicer://open?file=https%3A%2F%2Fcdn.example.com%2Fa%20b.3mf%3Fsig%3D1%26x%3D2"), want);
        assert_eq!(slicer_link("bambustudio://open?file=file%3A%2F%2F%2Fetc%2Fpasswd"), None);
        assert_eq!(slicer_link("mailto:a@b.c"), None);
        assert_eq!(slicer_link("https://makerworld.com/en/models/1"), None);
    }

    #[test]
    fn never_calls_home_devices() {
        for bad in ["127.0.0.1", "192.168.1.1", "10.1.2.3", "172.20.0.1", "169.254.169.254", "100.100.1.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:192.168.1.1", "224.0.0.1"] {
            assert!(!public(bad.parse().unwrap()), "{bad}");
        }
        assert!(public("104.18.2.3".parse().unwrap()) && public("2606:4700::1".parse().unwrap()));
    }

    #[tokio::test]
    async fn refuses_addresses_inside_the_house() {
        for bad in ["http://127.0.0.1:7337/api/state", "http://localhost/x.stl", "http://[::1]/a.stl", "file:///C:/x.stl", "http://0x7f000001/a.stl"] {
            assert!(get(bad).await.is_err(), "{bad}");
        }
    }

    #[test]
    fn finds_model_numbers() {
        assert_eq!(id_after("https://makerworld.com/en/models/40146-benchy?from=search#profileId-35438952", "makerworld.com", "models").as_deref(), Some("40146"));
        assert_eq!(id_after("https://www.printables.com/model/3161-3d-benchy", "printables.com", "model").as_deref(), Some("3161"));
        assert_eq!(id_after("https://notmakerworld.com/en/models/1", "makerworld.com", "models"), None);
        assert_eq!(id_after("https://makerworld.com/en/search", "makerworld.com", "models"), None);
    }

    #[test]
    fn a_zip_gives_every_model_in_it() {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        let stl = |s: f32| {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("a.stl");
            mesh::Mesh::from_soup(&mesh::shapes::cuboid([0.0; 3], [s, s, s])).save_stl(&p).unwrap();
            std::fs::read(p).unwrap()
        };
        for (n, s) in [("files/left_arm.stl", 5.0), ("readme.txt", 1.0), ("__MACOSX/files/._left_arm.stl", 1.0), ("body.STL", 9.0)] {
            z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(&stl(s)).unwrap();
        }
        let got = unpack(z.finish().unwrap().into_inner(), "thing.zip").unwrap();
        assert_eq!(got.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["left arm", "body"]);
    }
}
