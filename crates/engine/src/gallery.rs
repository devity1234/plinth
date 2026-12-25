//! The public gallery: packing a design for it, and getting one from it.
//!
//! The gallery is a page on GitHub. What people send in is looked at by a person before it shows up there. A package
//! holds the model, its paint, a picture and the words that go with it. Never the script: nobody should run code that
//! a stranger wrote, and the prompt makes a new one.

use crate::{links, mesh::Mesh, model::*, paint, pipeline, render, store::*, updates::SITE};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

pub const NAME: &str = "Plinth gallery";
/// GitHub takes files up to 25 MB.
const LARGEST: usize = 24 << 20;

/// plinth.json in a package.
#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Card {
    /// The number of this format.
    pub plinth: u32,
    pub title: String,
    pub prompt: String,
    pub about: String,
    /// The AI that made it, like "opus".
    pub ai: String,
    pub engine: String,
    pub size: [f32; 3],
    pub colours: Vec<String>,
    pub material: String,
    pub minutes: u32,
    pub grams: f32,
    /// The gallery page this one builds on.
    pub remix_of: String,
    /// The parts of a build, in the order in which their triangles are in the model.
    pub parts: Vec<Component>,
    // Filled in by the gallery when it is published.
    pub author: String,
    pub url: String,
}

/// What the person can change before anything is packed.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Words {
    pub title: String,
    pub prompt: String,
    pub about: String,
}

/// Fills in a card, or says why this one can't be published.
pub fn card(app: &App, id: &str, n: u32) -> Result<Card> {
    let d = app.design(id).context("That design is gone")?;
    let v = d.versions.iter().find(|v| v.n == n).context("That version is gone")?;
    let theirs = d.source.as_ref().filter(|s| s.site != NAME);
    let (asked, from_file) = pipeline::history(app, id, v);
    if v.kind == Kind::Import || theirs.is_some() || (from_file && d.source.is_none()) {
        bail!("The gallery is for things made from a prompt in Plinth. This one started as somebody's file.");
    }
    let stats = v.stats.as_ref().context("There is no finished model yet")?;
    if v.stages.iter().any(|s| s.state == StageState::Failed || s.state == StageState::Running) {
        bail!("Only models that passed every check can go into the gallery");
    }
    let s = v.slice.as_ref().context("Slice it first, so people see how long it takes")?;
    Ok(Card {
        plinth: 1,
        title: d.title.clone(),
        prompt: asked.join("\n"),
        about: String::new(),
        ai: v.pick.as_ref().map(|p| p.model.clone()).unwrap_or_default(),
        engine: if v.engine == Engine::Blender { "Blender" } else { "CAD" }.into(),
        size: stats.size,
        colours: std::iter::once(v.options.colour.clone()).chain(v.paint.clone()).collect(),
        material: s.options.material.split('@').next().unwrap_or("").trim().into(),
        minutes: s.minutes,
        grams: s.grams,
        remix_of: d.source.as_ref().map(|s| s.url.clone()).unwrap_or_default(),
        parts: v.build.clone(),
        ..Default::default()
    })
}

pub fn pack(app: &App, id: &str, n: u32, words: Words) -> Result<(String, Vec<u8>)> {
    let mut card = card(app, id, n)?;
    let cut = |s: &str, most: usize| s.trim().chars().take(most).collect::<String>();
    (card.title, card.prompt, card.about) = (cut(&words.title, 80), cut(&words.prompt, 4000), cut(&words.about, 1000));
    if card.title.is_empty() || card.prompt.is_empty() {
        bail!("It needs a name and the prompt");
    }
    let dir = app.folder(id, n);
    let model = std::fs::read(dir.join("model.stl"))?;
    let mut picture = std::io::Cursor::new(vec![]);
    render::picture(&dir, None, &card.colours[0], 1000)?.write_to(&mut picture, image::ImageFormat::Png)?;
    let mut z = ZipWriter::new(std::io::Cursor::new(vec![]));
    let mut add = |name: &str, body: &[u8]| -> Result<()> {
        z.start_file(name, SimpleFileOptions::default().compression_level(Some(9)))?;
        Ok(z.write_all(body)?)
    };
    add("plinth.json", &serde_json::to_vec_pretty(&card)?)?;
    add("model.stl", &model)?;
    add("picture.png", picture.get_ref())?;
    if paint::load(&dir).is_some() {
        add("paint.json", &std::fs::read(dir.join("paint.json"))?)?;
    }
    let body = z.finish()?.into_inner();
    if body.len() > LARGEST {
        bail!("This model is too large for the gallery: {} MB, and GitHub takes 24", body.len() >> 20);
    }
    let name: String = card.title.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let name = name.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    Ok((format!("{}.plinth.zip", if name.is_empty() { "model" } else { &name }), body))
}

/// The number in "https://devity1234.github.io/plinth/gallery/12/".
pub fn number(link: &str) -> Option<u32> {
    let rest = link.trim().strip_prefix(SITE)?.strip_prefix("/gallery/")?;
    rest.split(['/', '?', '#']).next()?.parse().ok()
}

pub async fn get(app: &Shared, n: u32, pick: Option<Pick>) -> Result<String> {
    let body = links::fetch(&format!("{SITE}/gallery/{n}/model.zip")).await.context("The gallery did not give the model")?;
    let url = format!("{SITE}/gallery/{n}/");
    let to = app.clone();
    let id = tokio::task::spawn_blocking(move || open(&to, &body, Some(url), pick)).await??.context("That is not a model from the gallery")?;
    pipeline::spawn(app, &id, 1, pipeline::From::Start);
    Ok(id)
}

/// Takes in a package, with its paint and its words, and gives the new design. None when the zip is something else.
pub fn open(app: &App, body: &[u8], url: Option<String>, pick: Option<Pick>) -> Result<Option<String>> {
    let Ok(mut z) = ZipArchive::new(std::io::Cursor::new(body)) else { return Ok(None) };
    let mut file = |name: &str, most: u64| -> Result<Option<Vec<u8>>> {
        let Ok(f) = z.by_name(name) else { return Ok(None) };
        let mut b = vec![];
        f.take(most + 1).read_to_end(&mut b)?;
        if b.len() as u64 > most {
            bail!("{name} in that package is too large");
        }
        Ok(Some(b))
    };
    let Some(card) = file("plinth.json", 1 << 20)? else { return Ok(None) };
    let card: Card = serde_json::from_slice(&card).context("That package is damaged")?;
    let model = file("model.stl", 200 << 20)?.context("There is no model in that package")?;
    let painted = file("paint.json", 50 << 20)?;
    let triangles = Mesh::read(&model, "stl").context("The model in that package is damaged")?;
    if triangles.t.is_empty() {
        bail!("The model in that package is empty");
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let dir = app.folder(&id, 1);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("model.stl"), &model)?;
    let mut options = app.settings().defaults;
    if let Some(c) = card.colours.first().filter(|c| paint::is_colour(c)) {
        (options.colour, options.auto_colour) = (c.to_uppercase(), false);
    }
    links::suit(app, None, &mut options);
    let short = |s: &str, most: usize| s.chars().filter(|c| !c.is_control() || *c == '\n').take(most).collect::<String>().trim().to_string();
    let mut v = pipeline::blank_version(1, short(&card.prompt, 4000), Kind::Import, Engine::Import, pick, options);
    v.build = parts(&card.parts, crate::mesh::stl_soup(&model)?.len());
    if let Some(p) = painted.and_then(|b| serde_json::from_slice::<paint::Paint>(&b).ok()) {
        // Only paint that is sound and belongs to exactly this model.
        if p.colours.iter().all(|c| paint::is_colour(c)) && p.colours.len() < 8 && p.check(crate::mesh::stl_soup(&model)?.len()).is_ok() {
            std::fs::write(dir.join("paint.json"), serde_json::to_vec(&p)?)?;
            if paint::load(&dir).is_some() {
                v.paint = p.colours;
            }
        }
    }
    let title = Some(short(&card.title, 80)).filter(|t| !t.is_empty()).unwrap_or("Model".into());
    let source = url.map(|url| Source { url, site: NAME.into(), title: title.clone(), author: short(&card.author, 60), license: "CC BY 4.0".into() });
    let now = chrono::Utc::now();
    app.put_design(Design { id: id.clone(), title, created_at: now, updated_at: now, remixed_from: None, source, starred: false, versions: vec![v] })?;
    Ok(Some(id))
}

/// The list of parts from a package, or nothing when it does not describe this model. Then it is one piece.
fn parts(list: &[Component], triangles: usize) -> Vec<Component> {
    let way = |d: Option<crate::mesh::V3>| d.filter(|d| d.iter().all(|x| x.is_finite()) && (crate::mesh::dot(*d, *d) - 1.0).abs() < 0.01);
    let clean = |s: &str, most: usize| s.chars().filter(|c| !c.is_control()).take(most).collect::<String>().trim().to_string();
    if !(2..=24).contains(&list.len()) || list.iter().any(|c| c.count == 0) || list.iter().map(|c| c.count as usize).sum::<usize>() != triangles {
        return vec![];
    }
    let mut from = 0;
    list.iter().enumerate().map(|(i, c)| {
        let name = Some(clean(&c.name, 40)).filter(|n| !n.is_empty()).unwrap_or(format!("Part {}", i + 1));
        let c = Component { name, from, count: c.count, down: way(c.down), into: way(c.into), how: clean(&c.how, 200), colour: None };
        from += c.count;
        c
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_keeps_the_model_the_paint_and_the_words() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(dir.path().into()).unwrap();
        let options = app.settings().defaults;
        let mut v = pipeline::blank_version(1, "A cube with a red top".into(), Kind::Prompt, Engine::Cad, Some(Pick { provider: "claude".into(), model: "opus".into(), effort: None }), options.clone());
        v.stats = Some(crate::checks::Stats { size: [10.0; 3], ..Default::default() });
        v.slice = Some(Slice { options, minutes: 12, grams: 3.0, metres: 1.0, cost: 0.1, layers: 50, supports: false });
        v.paint = vec!["#E4572E".into()];
        let (id, now) = ("0123456789abcdef0123456789abcdef".to_string(), chrono::Utc::now());
        let at = app.folder(&id, 1);
        std::fs::create_dir_all(&at).unwrap();
        Mesh::from_soup(&crate::mesh::shapes::cuboid([0.0; 3], [10.0; 3])).save_stl(&at.join("model.stl")).unwrap();
        let p = paint::Paint { colours: v.paint.clone(), faces: [(0, "8".to_string())].into(), model: paint::fingerprint(&at.join("model.stl")).unwrap() };
        std::fs::write(at.join("paint.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        std::fs::write(at.join("model.py"), "secret").unwrap();
        app.put_design(Design { id: id.clone(), title: "Cube".into(), created_at: now, updated_at: now, remixed_from: None, source: None, starred: false, versions: vec![v] }).unwrap();

        let (name, body) = pack(&app, &id, 1, Words { title: "Red & cube!".into(), prompt: "A cube".into(), about: String::new() }).unwrap();
        assert_eq!(name, "Red-cube.plinth.zip");
        let z = ZipArchive::new(std::io::Cursor::new(&body)).unwrap();
        let mut names: Vec<&str> = z.file_names().collect();
        names.sort();
        assert_eq!(names, ["model.stl", "paint.json", "picture.png", "plinth.json"]);

        let new = open(&app, &body, Some(format!("{SITE}/gallery/7/")), None).unwrap().unwrap();
        let d = app.design(&new).unwrap();
        assert_eq!((d.title.as_str(), d.versions[0].prompt.as_str(), d.versions[0].paint.len()), ("Red & cube!", "A cube", 1));
        assert_eq!(d.source.unwrap().site, NAME);
        // Somebody else's model can't be handed in as one's own.
        assert!(card(&app, &new, 1).is_err());
        assert!(open(&app, b"PK nonsense", None, None).unwrap().is_none());
    }

    #[test]
    fn a_strange_list_of_parts_is_left_out() {
        let c = |name: &str, count: u32, into: [f32; 3]| Component { name: name.into(), from: 99, count, down: None, into: Some(into), how: "Push\u{7} it".into(), colour: Some("x".into()) };
        let good = parts(&[c("Base", 12, [0., 0., -1.]), c(" ", 8, [f32::NAN, 0., 0.])], 20);
        assert_eq!(good.iter().map(|c| (c.name.as_str(), c.from, c.into, c.how.as_str())).collect::<Vec<_>>(), [("Base", 0, Some([0., 0., -1.]), "Push it"), ("Part 2", 12, None, "Push it")]);
        assert!(parts(&[c("Base", 12, [0., 0., 1.]), c("Lid", 9, [0., 0., 1.])], 20).is_empty());
        assert!(parts(&[c("Base", u32::MAX, [0., 0., 1.]), c("Lid", 21, [0., 0., 1.])], 20).is_empty());
        assert!(parts(&[c("Base", 20, [0., 0., 1.])], 20).is_empty());
    }

    #[test]
    fn knows_its_own_links() {
        assert_eq!(number("https://devity1234.github.io/plinth/gallery/12/"), Some(12));
        assert_eq!(number("https://devity1234.github.io/plinth/gallery/12?x#y"), Some(12));
        for no in ["https://devity1234.github.io/plinth/gallery/", "https://evil.example/plinth/gallery/12/", "https://devity1234.github.io/plinth/gallery/../../x"] {
            assert_eq!(number(no), None);
        }
    }
}
