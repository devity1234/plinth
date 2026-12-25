//! Drives Snapmaker Orca without its window, using Snapmaker's own profiles.

use crate::{checks::*, mesh::Mesh, model::*, paint::Paint, store::App, tools};
use anyhow::{bail, Context, Result};
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

/// How much of the back of the plate the tower takes on which the nozzles are cleaned between colours.
const TOWER: f32 = 63.0;

type Profile = Map<String, Value>;
pub struct Profiles {
    all: HashMap<(&'static str, String), Profile>,
}

static CACHE: Mutex<Option<(PathBuf, Arc<Profiles>)>> = Mutex::new(None);

pub fn load(app: &App) -> Result<Arc<Profiles>> {
    let exe = tools::slicer(app).context("Snapmaker Orca is not installed. Install it in Settings.")?;
    let root = tools::profiles(&exe).context("Snapmaker Orca's printer profiles are missing. Install it again in Settings.")?;
    let mut cache = CACHE.lock();
    if let Some((p, c)) = &*cache {
        if *p == root {
            return Ok(c.clone());
        }
    }
    let mut all = HashMap::new();
    for kind in ["machine", "process", "filament"] {
        let mut dirs = vec![root.join(kind)];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d)?.flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "json") {
                    let text = std::fs::read_to_string(&p)?;
                    // Some of Snapmaker's files start with a byte order mark.
                    let Ok(v) = serde_json::from_str::<Profile>(text.trim_start_matches('\u{feff}')) else { continue };
                    let name = v.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                    all.insert((kind, name), v);
                }
            }
        }
    }
    let p = Arc::new(Profiles { all });
    *cache = Some((root, p.clone()));
    Ok(p)
}

impl Profiles {
    /// The profile with everything it inherits filled in; the command line slicer does not do that itself.
    fn flat(&self, kind: &'static str, name: &str) -> Result<Profile> {
        let mut chain = vec![];
        let mut next = Some(name.to_string());
        while let Some(n) = next {
            let p = self.all.get(&(kind, n.clone())).with_context(|| format!("Snapmaker Orca has no profile called “{n}”"))?;
            next = p.get("inherits").and_then(Value::as_str).filter(|s| !s.is_empty()).map(Into::into);
            chain.push(p);
            if chain.len() > 20 {
                bail!("the profile “{name}” refers to itself");
            }
        }
        let mut out = Profile::new();
        for p in chain.into_iter().rev() {
            out.extend(p.clone());
        }
        out.remove("inherits");
        out.insert("from".into(), json!("system"));
        Ok(out)
    }

    fn usable(&self, kind: &'static str) -> impl Iterator<Item = &String> {
        self.all.iter().filter(move |((k, _), p)| *k == kind && p.get("instantiation").and_then(Value::as_str) == Some("true")).map(|((_, n), _)| n)
    }

    pub fn machines(&self) -> Vec<String> {
        let mut v: Vec<_> = self.usable("machine").cloned().collect();
        v.sort();
        v
    }

    fn fitting(&self, kind: &'static str, machine: &str) -> Vec<String> {
        let mut v: Vec<_> = self
            .usable(kind)
            .filter(|n| {
                self.flat(kind, n).ok().is_some_and(|p| p.get("compatible_printers").and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| x == machine)))
            })
            .cloned()
            .collect();
        v.sort();
        v
    }

    /// Materials and qualities that work on this machine.
    pub fn choices(&self, machine: &str) -> Value {
        json!({ "machine": machine, "materials": self.fitting("filament", machine), "qualities": self.fitting("process", machine), "heads": self.heads(machine) })
    }

    /// Toolheads, which is how many colours fit in one print.
    pub fn heads(&self, machine: &str) -> usize {
        self.flat("machine", machine).ok().and_then(|p| p["nozzle_diameter"].as_array().map(Vec::len)).unwrap_or(1).max(1)
    }

    /// The low and the high corner of the plate.
    fn plate(&self, machine: &str) -> Result<([f32; 2], [f32; 2])> {
        let p = self.flat("machine", machine)?;
        let pts: Vec<[f32; 2]> = p["printable_area"]
            .as_array()
            .context("the printer profile has no plate size")?
            .iter()
            .filter_map(|s| s.as_str()?.split_once('x').and_then(|(a, b)| Some([a.parse().ok()?, b.parse().ok()?])))
            .collect();
        Ok(([0, 1].map(|i| pts.iter().map(|p| p[i]).fold(f32::MAX, f32::min)), [0, 1].map(|i| pts.iter().map(|p| p[i]).fold(f32::MIN, f32::max))))
    }

    pub fn bed(&self, machine: &str) -> Result<Bed> {
        let p = self.flat("machine", machine)?;
        let (lo, hi) = self.plate(machine)?;
        let span = |i: usize| hi[i] - lo[i];
        let number = |v: &Value| v.as_str().or_else(|| v[0].as_str()).and_then(|s| s.parse::<f32>().ok());
        // A little room for the brim and the purge line.
        Ok(Bed {
            size: [span(0) - 6.0, span(1) - 6.0, number(&p["printable_height"]).unwrap_or(200.0)],
            nozzle: number(&p["nozzle_diameter"]).unwrap_or(0.4),
        })
    }
}

/// The number a layer profile starts with: “0.24mm Standard @…”.
pub fn layer_of(quality: &str) -> f32 {
    quality.split("mm").next().and_then(|x| x.trim().parse().ok()).unwrap_or(0.2)
}

/// The kind of plastic in a filament profile, like PLA or PETG.
fn kind_of(p: &Profiles, material: &str) -> String {
    p.flat("filament", material).ok().and_then(|f| f.get("filament_type").and_then(|t| t.as_str().or(t[0].as_str()).map(str::to_uppercase))).unwrap_or_default()
}

/// Every kind of plastic this machine has settings for, without the ones that only hold prints up.
pub fn plastics(p: &Profiles, machine: &str) -> Vec<String> {
    let mut v: Vec<_> = p.fitting("filament", machine).iter().filter(|m| !m.contains("Support")).map(|m| kind_of(p, m)).filter(|k| !k.is_empty() && !["PVA", "BVOH"].contains(&k.as_str())).collect();
    v.sort();
    v.dedup();
    v
}

/// Changes the plastic to one of this kind, keeping the one already chosen if it is that kind.
pub fn use_plastic(p: &Profiles, o: &mut SliceOptions, kind: &str) {
    let kind = kind.trim().to_uppercase();
    if kind.is_empty() || kind_of(p, &o.material) == kind {
        return;
    }
    let list: Vec<String> = p.fitting("filament", &o.machine).into_iter().filter(|m| !m.contains("Support") && kind_of(p, m) == kind).collect();
    let stem = |s: &str| s.split('@').next().unwrap_or("").trim().to_uppercase();
    // The plain kind first: nobody wants the wood or the glow version by surprise.
    let plain = [format!("SNAPMAKER {kind} BASIC"), format!("SNAPMAKER {kind}"), format!("GENERIC {kind}")];
    if let Some(m) = plain.iter().find_map(|w| list.iter().find(|m| stem(m) == *w)).or(list.first()) {
        o.material = m.clone();
    }
}

/// The plainest layer profile closest to this height.
pub fn use_layer(p: &Profiles, o: &mut SliceOptions, height: f32) {
    let far = |q: &String| ((layer_of(q) - height).abs() * 1000.0) as u32 * 2 + u32::from(!q.contains("Standard"));
    if let Some(q) = p.fitting("process", &o.machine).into_iter().filter(|q| !q.contains("Color Mixing")).min_by_key(far) {
        o.quality = q;
    }
}

/// Sets what a goal stands for. Measured on a 90 g phone stand: Plastic saves 30 % of the plastic and 27 % of the
/// time, Time saves 36 % of the time, and Mix sits between them.
pub fn aim(p: &Profiles, o: &mut SliceOptions) {
    let nozzle = p.bed(&o.machine).map_or(0.4, |b| b.nozzle);
    let (layer, infill, walls, hollow) = match o.goal {
        Goal::Normal => return,
        Goal::Mix => (0.6, 12, 0, true),
        Goal::Plastic => (0.5, 10, 0, true),
        Goal::Time => (0.7, 10, 0, true),
        Goal::Strong => (0.5, 30, 4, false),
    };
    (o.infill, o.walls, o.hollow, o.by_hand) = (infill, walls, hollow, false);
    use_layer(p, o, layer * nozzle);
}

/// What the AI picked for one design. Everything it left out stays as it was.
#[derive(Debug, Default, PartialEq, Clone)]
pub struct Choice {
    pub plastic: Option<String>,
    pub layer: Option<f32>,
    pub infill: Option<u8>,
    pub walls: Option<u8>,
    pub hollow: Option<bool>,
    pub colour: Option<String>,
}

/// Takes over the AI's choice, only where the person left the choice to it, and within what prints well.
pub fn choose(p: &Profiles, o: &mut SliceOptions, c: &Choice) {
    if let Some(k) = c.plastic.as_deref().filter(|_| o.auto_material) {
        use_plastic(p, o, k);
    }
    if let Some(c) = c.colour.clone().filter(|_| o.auto_colour) {
        o.colour = c;
    }
    if o.goal == Goal::Normal || o.by_hand {
        return;
    }
    if let Some(h) = c.layer {
        let nozzle = p.bed(&o.machine).map_or(0.4, |b| b.nozzle);
        use_layer(p, o, h.clamp(nozzle * 0.2, nozzle * 0.7));
    }
    if let Some(i) = c.infill {
        o.infill = i.clamp(5, 60);
    }
    if let Some(w) = c.walls {
        o.walls = w.clamp(2, 6);
    }
    if let Some(h) = c.hollow {
        o.hollow = h;
    }
}

/// The kind of plastic, from the name of a filament: “Snapmaker PLA SnapSpeed @U1” is PLA.
pub fn plastic(material: &str) -> String {
    let name = material.split('@').next().unwrap_or("").to_uppercase();
    let kinds = ["TPU", "TPE", "PETG", "PCTG", "PET", "PLA", "ABS", "ASA", "PC", "PA", "PEBA"];
    let mut words = name.split(|c: char| !c.is_alphanumeric());
    words.find_map(|w| kinds.iter().find(|k| w.starts_with(**k))).copied().unwrap_or("PLA").into()
}

/// Swaps in a material or quality that exists for the machine when the chosen one does not.
pub fn fit_options(p: &Profiles, o: &mut SliceOptions) {
    let nearest = |list: Vec<String>, want: &str, fallback: &str| {
        if list.iter().any(|x| x == want) {
            return want.to_string();
        }
        let stem = |s: &str| s.split('@').next().unwrap_or("").trim().to_string();
        list.iter().find(|x| stem(x) == stem(want)).or_else(|| list.iter().find(|x| x.contains(fallback))).or(list.first()).cloned().unwrap_or_else(|| want.into())
    };
    o.material = nearest(p.fitting("filament", &o.machine), &o.material, "PLA");
    o.quality = nearest(p.fitting("process", &o.machine), &o.quality, "Standard");
}

/// Print settings that let supports come off by hand. The gap above them is what counts: too small and they fuse with
/// the model, too large and its underside sags. Soft and sticky plastics need more of it.
fn easy_supports(plastic: &str, layer: f32, h: &Hang) -> Vec<(&'static str, String)> {
    let soft = plastic.starts_with("TP");
    let sticky = ["PET", "PCTG", "PC", "PA"].iter().any(|k| plastic.starts_with(k));
    // Everything grows with the layers: how far above them the model starts, and how far apart their top lines are.
    let thick = ((layer - 0.12) / 0.16).clamp(0.0, 1.0);
    let (gap, lines, side, speed) = if soft {
        ((layer + 0.1).clamp(0.24, 0.34).max(layer + 0.04), 0.45 + 0.1 * thick, 0.55, [60, 35])
    } else if sticky {
        ((layer + 0.08).min(0.32).max(layer + 0.04), 0.35 + 0.1 * thick, 0.45, [100, 50])
    } else {
        ((layer + 0.04).min(0.28).max(layer), 0.25 + 0.15 * thick, 0.4, [120, 60])
    };
    let mut v = vec![
        ("support_top_z_distance", format!("{gap:.2}")),
        ("support_bottom_z_distance", format!("{gap:.2}")),
        ("support_interface_spacing", format!("{lines:.2}")),
        ("support_object_xy_distance", format!("{side:.2}")),
        ("support_interface_top_layers", if soft { "2" } else { "3" }.into()),
        ("support_interface_bottom_layers", "2".into()),
        ("support_interface_pattern", "rectilinear".into()),
        ("support_base_pattern", "rectilinear".into()),
        ("support_base_pattern_spacing", if soft { "3" } else { "2.5" }.into()),
        ("support_speed", speed[0].to_string()),
        ("support_interface_speed", speed[1].to_string()),
        // Lets the gap be exactly this instead of whole layers.
        ("independent_support_layer_height", "1".into()),
        ("support_remove_small_overhang", "1".into()),
        ("bridge_no_support", "1".into()),
        ("support_critical_regions_only", "0".into()),
        ("enforce_support_layers", "0".into()),
        ("support_on_build_plate_only", if h.area > 0.0 && h.on_model == 0.0 { "1" } else { "0" }.into()),
    ];
    // Under a shelf, straight supports peel off in one sheet, in half the time and plastic. Trees suit figures: they
    // reach around the model and touch it at few points.
    let share = h.flat / h.area.max(1.0);
    let (kind, style) = match () {
        _ if h.shelf >= 150.0 && share >= 0.55 && h.top <= 80.0 => ("normal(auto)", "snug"),
        _ if h.shelf >= 150.0 && share >= 0.25 => ("tree(auto)", "tree_hybrid"),
        // The organic kind rounds the gap to whole layers, which is too little for these.
        _ if soft || sticky => ("tree(auto)", "tree_slim"),
        _ => ("tree(auto)", "organic"),
    };
    v.extend([("support_type", kind.into()), ("support_style", style.into())]);
    v
}

/// The kind of plate, which decides how hot it gets. Without one the slicer assumes a cool plate and leaves some
/// plastics on a cold bed.
fn plate_kind(machine: &Profile, filament: &Profile) -> String {
    if let Some(k) = machine.get("default_bed_type").and_then(Value::as_str).filter(|k| !k.is_empty()) {
        return k.into();
    }
    let hot = |key: &str| filament.get(key).and_then(|v| v.as_str().or(v[0].as_str())).and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0) > 0.0;
    [("textured_plate_temp", "Textured PEI Plate"), ("hot_plate_temp", "High Temp Plate"), ("eng_plate_temp", "Engineering Plate")].iter().find(|(k, _)| hot(k)).map_or("Cool Plate", |x| x.1).into()
}

pub async fn slice(app: &App, dir: &Path, o: &SliceOptions, stats: &Stats, paint: Option<&Paint>) -> Result<(Slice, Vec<Check>)> {
    let exe = tools::slicer(app).context("Snapmaker Orca is not installed. Install it in Settings.")?;
    let p = load(app)?;
    let colours: Vec<&String> = std::iter::once(&o.colour).chain(paint.iter().flat_map(|p| &p.colours)).collect();
    if colours.len() > p.heads(&o.machine) {
        bail!("{} can't print {} colours at once. Take some paint off, or pick another printer.", o.machine, colours.len());
    }
    let supports = o.supports.unwrap_or(stats.needs_supports);
    let mut process = p.flat("process", &o.quality)?;
    process.insert("sparse_infill_density".into(), json!(format!("{}%", o.infill.min(100))));
    if o.hollow {
        process.insert("sparse_infill_pattern".into(), json!("lightning"));
    }
    if o.walls > 0 {
        process.insert("wall_loops".into(), json!(o.walls.min(10).to_string()));
    }
    process.insert("enable_support".into(), json!(if supports { "1" } else { "0" }));
    if supports {
        for (k, v) in easy_supports(&kind_of(&p, &o.material), layer_of(&o.quality), &stats.hang) {
            // A slow machine stays as slow as its maker wants it.
            let known = process.get(k).and_then(|x| x.as_str().or(x[0].as_str())).and_then(|x| x.parse::<f32>().ok());
            if k.ends_with("_speed") && known.zip(v.parse().ok()).is_some_and(|(a, b)| a <= b) {
                continue;
            }
            process.insert(k.into(), json!(v));
        }
    }
    let bed = p.bed(&o.machine)?;
    // From here on there is no room left around it for a brim and the line around that.
    let tight = (0..2).any(|i| stats.size[i] > bed.size[i] - 12.0);
    if tight {
        process.insert("skirt_loops".into(), json!("0"));
        process.insert("brim_type".into(), json!("no_brim"));
    } else if stats.needs_brim {
        process.insert("brim_type".into(), json!("outer_only"));
        process.insert("brim_width".into(), json!("5"));
    }
    let (plate_lo, plate_hi) = p.plate(&o.machine)?;
    if paint.is_some() {
        process.insert("wipe_tower_x".into(), json!([(plate_lo[0] + 14.5).to_string()]));
        process.insert("wipe_tower_y".into(), json!([(plate_hi[1] - 51.0).to_string()]));
    }
    let machine = p.flat("machine", &o.machine)?;
    let mut filament = p.flat("filament", &o.material)?;
    process.insert("curr_bed_type".into(), json!(plate_kind(&machine, &filament)));

    let work = dir.join("slicing");
    if work.exists() {
        std::fs::remove_dir_all(&work)?;
    }
    std::fs::create_dir_all(&work)?;
    std::fs::write(work.join("machine.json"), serde_json::to_vec(&machine)?)?;
    std::fs::write(work.join("process.json"), serde_json::to_vec(&process)?)?;
    let mut spools = vec![];
    for (i, c) in colours.iter().enumerate() {
        filament.insert("filament_colour".into(), json!([c]));
        spools.push(format!("filament{i}.json"));
        std::fs::write(work.join(&spools[i]), serde_json::to_vec(&filament)?)?;
    }
    // Orca writes the input path into the printer file, so it gets a plain name in its own folder.
    let model = if paint.is_some() { "model.3mf" } else { "model.stl" };
    // The slicer gives up on a full plate when it arranges it itself, so the model gets its place here.
    let mut soup = crate::mesh::stl_soup(&std::fs::read(dir.join("model.stl"))?)?;
    let ends = [0, 1].map(|i| soup.iter().flatten().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[i]), h.max(p[i]))));
    let mut middle = [0, 1].map(|i| (plate_lo[i] + plate_hi[i]) / 2.0);
    if paint.is_some() {
        middle[1] = middle[1].min(plate_hi[1] - TOWER - (ends[1].1 - ends[1].0) / 2.0);
    }
    for p in soup.iter_mut().flatten() {
        for i in 0..2 {
            p[i] += middle[i] - (ends[i].0 + ends[i].1) / 2.0;
        }
    }
    match paint {
        Some(p) => p.write_3mf(&soup, &work.join(model))?,
        None => Mesh { v: soup.iter().flatten().copied().collect(), t: (0..soup.len() as u32).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect() }.save_stl(&work.join(model))?,
    }

    // The slicer likes to turn parts on the plate. What was approved on screen should be what prints,
    // so it may only do that when the part would not fit otherwise.
    let turn = stats.size[0] > bed.size[0] || stats.size[1] > bed.size[1];
    let mut c = tools::command(&exe);
    c.current_dir(&work)
        .args(["--slice", "0", "--arrange", if turn { "1" } else { "0" }, if turn { "--allow-rotations=1" } else { "--allow-rotations=0" }, "--load-settings", "machine.json;process.json", "--load-filaments", &spools.join(";"), "--outputdir", "out", "--debug", "2", model]);
    std::fs::create_dir_all(work.join("out"))?;
    let out = tokio::time::timeout(std::time::Duration::from_secs(600), c.output()).await.context("The slicer took longer than 10 minutes")??;
    let made = work.join("out/plate_1.gcode");
    if !made.is_file() {
        let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
        if let Some(why) = tools::too_old(&text) {
            bail!("{why}");
        }
        let why = text.lines().rev().find(|l| l.contains("[error]") || l.contains("error")).unwrap_or("it gave no reason");
        bail!("The slicer could not prepare this model: {}", why.rsplit(']').next().unwrap_or(why).trim());
    }
    let code = std::fs::read_to_string(&made)?;
    let (mut slice, mut checks) = read_gcode(&code, o, bed, supports)?;
    checks.extend(paint_check(&code, colours.len()));
    slice.cost = slice.grams / 1000.0 * app.settings().price_per_kg;
    std::fs::rename(&made, dir.join("print.gcode"))?;
    std::fs::remove_dir_all(&work)?;
    Ok((slice, checks))
}

/// Paint thinner than a printed line silently disappears, so the printer file is asked which colours it really uses.
fn paint_check(code: &str, colours: usize) -> Option<Check> {
    if colours < 2 {
        return None;
    }
    let grams: Vec<f32> = code.lines().find_map(|l| l.strip_prefix("; filament used [g] =")).unwrap_or("").split(',').map(|x| x.trim().parse().unwrap_or(0.0)).collect();
    let lost = (1..colours).filter(|i| grams.get(*i).is_none_or(|g| *g <= 0.0)).count();
    let (level, detail) = match lost {
        0 => (Level::Ok, format!("{colours} colours, one toolhead each")),
        1 => (Level::Warn, "One painted colour covers too little to print".into()),
        n => (Level::Warn, format!("{n} painted colours cover too little to print")),
    };
    Some(Check { name: "Paint".into(), level, detail })
}

/// Reads the finished printer file back and checks it, instead of trusting that the slicer got it right.
pub fn read_gcode(code: &str, o: &SliceOptions, bed: Bed, supports: bool) -> Result<(Slice, Vec<Check>)> {
    let (mut minutes, mut grams, mut mm, mut layers) = (0u32, 0f32, 0f32, 0u32);
    let (mut lo, mut hi, mut top, mut hottest) = ([f32::MAX; 2], [f32::MIN; 2], 0f32, 0f32);
    let (mut pos, mut printing) = ([0f32; 3], false);
    let after = |l: &str| l.split('=').nth(1).and_then(|x| x.trim().split([',', ' ']).next()?.parse::<f32>().ok()).unwrap_or(0.0);
    for line in code.lines() {
        if let Some(rest) = line.strip_prefix("M73 P0 R") {
            minutes = minutes.max(rest.split(' ').next().and_then(|x| x.parse().ok()).unwrap_or(0));
        } else if line.starts_with("; total filament used [g]") {
            grams = after(line);
        } else if line.starts_with("; filament used [mm]") {
            // One number per colour.
            mm = line.split('=').nth(1).unwrap_or("").split(',').filter_map(|x| x.trim().parse::<f32>().ok()).sum();
        } else if line.starts_with(";LAYER_CHANGE") {
            layers += 1;
            printing = true;
        } else if line.starts_with("; EXECUTABLE_BLOCK_END") || line.starts_with(";TYPE:Custom") {
            printing = false;
        } else if line.starts_with(";TYPE:") {
            printing = true;
        } else if line.starts_with("M104") || line.starts_with("M109") {
            hottest = line.split(' ').find_map(|w| w.strip_prefix('S')?.parse::<f32>().ok()).unwrap_or(0.0).max(hottest);
        } else if ["G0 ", "G1 ", "G2 ", "G3 "].iter().any(|g| line.starts_with(g)) {
            let mut push = false;
            for w in line.split(';').next().unwrap_or("").split(' ').skip(1) {
                let Some(v) = w.get(1..).and_then(|x| x.parse::<f32>().ok()) else { continue };
                match w.as_bytes()[0] {
                    b'X' => pos[0] = v,
                    b'Y' => pos[1] = v,
                    b'Z' => pos[2] = v,
                    b'E' => push = v > 0.0,
                    _ => {}
                }
            }
            if push && printing {
                for i in 0..2 {
                    lo[i] = lo[i].min(pos[i]);
                    hi[i] = hi[i].max(pos[i]);
                }
                top = top.max(pos[2]);
            }
        }
    }
    if layers == 0 || grams <= 0.0 {
        bail!("The slicer produced an empty print");
    }
    let inside = lo[0] > -1.0 && lo[1] > -1.0 && hi[0] < bed.size[0] + 7.0 && hi[1] < bed.size[1] + 7.0 && top <= bed.size[2] + 0.5;
    let ok = |name: &str, good: bool, yes: String, no: String| Check { name: name.into(), level: if good { Level::Ok } else { Level::Fail }, detail: if good { yes } else { no } };
    let checks = vec![
        ok("Stays on the plate", inside, "Every line lands inside the print area".into(), "The printer file leaves the print area".into()),
        ok("Safe temperature", hottest > 150.0 && hottest <= 320.0, format!("Nozzle peaks at {hottest:.0} °C"), format!("The printer file asks for {hottest:.0} °C")),
        ok("Complete", true, format!("{layers} layers"), String::new()),
    ];
    Ok((Slice { options: o.clone(), minutes, grams, metres: mm / 1000.0, cost: 0.0, layers, supports }, checks))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BED: Bed = Bed { size: [264.0, 264.0, 270.0], nozzle: 0.4 };
    fn file(x: &str, temp: &str) -> String {
        format!("M73 P0 R13\n;TYPE:Custom\nM109 S{temp}\nG1 X-40 Y5 E9\n;LAYER_CHANGE\n;TYPE:Outer wall\nG1 X{x} Y20 Z0.2 E1\nG1 X30 Y30 E.5\n; EXECUTABLE_BLOCK_END\n; filament used [mm] = 2967.57\n; total filament used [g] = 8.85\n")
    }

    #[test]
    fn reads_totals_and_ignores_the_purge_line() {
        let (s, c) = read_gcode(&file("20", "220"), &Settings::default().defaults, BED, false).unwrap();
        assert_eq!((s.minutes, s.layers, s.grams), (13, 1, 8.85));
        assert!(!failed(&c), "{c:?}");
    }

    #[test]
    fn adds_up_colours_and_notices_lost_paint() {
        let two = file("20", "220").replace("[mm] = 2967.57", "[mm] = 2000.00, 500.00");
        assert_eq!(read_gcode(&two, &Settings::default().defaults, BED, false).unwrap().0.metres, 2.5);
        assert!(paint_check("; filament used [g] = 9.1", 1).is_none());
        assert!(paint_check("; filament used [g] = 9.1, 2.0", 2).unwrap().level == Level::Ok);
        assert!(paint_check("; filament used [g] = 9.1, 0.0", 2).unwrap().level == Level::Warn);
        assert!(paint_check("; filament used [g] = 9.1", 3).unwrap().detail.starts_with("2 painted"));
    }

    #[test]
    fn supports_suit_the_plastic_and_the_shape() {
        let get = |k: &str, layer: f32, h: &Hang| easy_supports(k, layer, h).into_iter().collect::<HashMap<_, _>>();
        let figure = Hang { area: 900.0, flat: 90.0, shelf: 30.0, top: 60.0, on_model: 100.0, ..Default::default() };
        let shelf = Hang { area: 900.0, flat: 900.0, shelf: 800.0, top: 30.0, ..Default::default() };
        let a = get("PLA", 0.2, &figure);
        assert_eq!((&a["support_top_z_distance"][..], &a["support_style"][..], &a["support_on_build_plate_only"][..]), ("0.24", "organic", "0"));
        let b = get("PETG", 0.2, &shelf);
        assert_eq!((&b["support_top_z_distance"][..], &b["support_style"][..], &b["support_on_build_plate_only"][..]), ("0.28", "snug", "1"));
        assert_eq!(get("PETG-CF", 0.2, &figure)["support_style"], "tree_slim");
        assert_eq!(get("TPU", 0.12, &figure)["support_top_z_distance"], "0.24");
        // Never closer than a layer, however thick that is.
        assert!(["PLA", "PETG", "TPU"].iter().all(|k| get(k, 0.4, &shelf)["support_top_z_distance"].parse::<f32>().unwrap() >= 0.4));
    }

    #[test]
    fn catches_moves_off_the_plate_and_wild_heat() {
        let o = Settings::default().defaults;
        assert!(failed(&read_gcode(&file("400", "220"), &o, BED, false).unwrap().1));
        assert!(failed(&read_gcode(&file("20", "450"), &o, BED, false).unwrap().1));
        assert!(read_gcode("G28\n", &o, BED, false).is_err());
    }
}
