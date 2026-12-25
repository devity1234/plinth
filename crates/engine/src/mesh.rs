//! Triangle meshes in millimetres: reading, writing and basic measurements.

use anyhow::{bail, Context, Result};
use std::{collections::HashMap, io::Read, path::Path};

pub type V3 = [f32; 3];

#[derive(Clone, Default, Debug)]
pub struct Mesh {
    pub v: Vec<V3>,
    pub t: Vec<[u32; 3]>,
}

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn norm(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l > 0.0 { [a[0] / l, a[1] / l, a[2] / l] } else { a }
}

impl Mesh {
    /// Builds a mesh from loose triangles, joining corners that sit on the same spot.
    pub fn from_soup(tris: &[[V3; 3]]) -> Mesh {
        Mesh::from_soup_kept(tris).0
    }

    /// The same, and which triangles are left: ones without any area are dropped.
    pub fn from_soup_kept(tris: &[[V3; 3]]) -> (Mesh, Vec<u32>) {
        let mut kept = Vec::with_capacity(tris.len());
        let mut index: HashMap<[i64; 3], u32> = HashMap::with_capacity(tris.len());
        let mut m = Mesh::default();
        for (n, tri) in tris.iter().enumerate() {
            let ids = tri.map(|p| {
                // A tenth of a micron: far below print resolution, above float noise.
                let key = p.map(|c| (c as f64 * 10_000.0).round() as i64);
                *index.entry(key).or_insert_with(|| {
                    m.v.push(p);
                    m.v.len() as u32 - 1
                })
            });
            if ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2] {
                m.t.push(ids);
                kept.push(n as u32);
            }
        }
        (m, kept)
    }

    /// Adds loose triangles as they are, without joining anything.
    pub fn add(&mut self, soup: &[[V3; 3]]) {
        for t in soup {
            let k = self.v.len() as u32;
            self.v.extend(t);
            self.t.push([k, k + 1, k + 2]);
        }
    }

    pub fn load(path: &Path) -> Result<Mesh> {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        Mesh::read(&std::fs::read(path).with_context(|| format!("reading {}", path.display()))?, &ext)
    }

    pub fn read(bytes: &[u8], ext: &str) -> Result<Mesh> {
        let mesh = match ext {
            "stl" => load_stl(bytes)?,
            "obj" => load_obj(&String::from_utf8_lossy(bytes))?,
            _ => bail!("{ext} files are not supported here"),
        };
        if mesh.t.is_empty() {
            bail!("the file has no triangles in it");
        }
        if mesh.v.iter().flatten().any(|c| !c.is_finite()) {
            bail!("the file has broken coordinates in it");
        }
        Ok(mesh)
    }

    pub fn save_stl(&self, path: &Path) -> Result<()> {
        let mut out = Vec::with_capacity(84 + self.t.len() * 50);
        out.extend([0u8; 80]);
        out.extend((self.t.len() as u32).to_le_bytes());
        for t in &self.t {
            for c in self.normal(t).iter().chain(self.tri(t).iter().flatten()) {
                out.extend(c.to_le_bytes());
            }
            out.extend([0u8; 2]);
        }
        crate::store::write_atomic(path, &out)
    }

    pub fn tri(&self, t: &[u32; 3]) -> [V3; 3] {
        t.map(|i| self.v[i as usize])
    }
    /// Unit normal.
    pub fn normal(&self, t: &[u32; 3]) -> V3 {
        let [a, b, c] = self.tri(t);
        norm(cross(sub(b, a), sub(c, a)))
    }
    pub fn area(&self, t: &[u32; 3]) -> f32 {
        let [a, b, c] = self.tri(t);
        let n = cross(sub(b, a), sub(c, a));
        dot(n, n).sqrt() / 2.0
    }

    pub fn bounds(&self) -> (V3, V3) {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in &self.v {
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        (lo, hi)
    }
    pub fn size(&self) -> V3 {
        let (lo, hi) = self.bounds();
        sub(hi, lo)
    }

    /// Signed volume in mm3 and the centre of mass.
    pub fn volume(&self) -> (f64, [f64; 3]) {
        let (mut vol, mut c) = (0f64, [0f64; 3]);
        for t in &self.t {
            let [a, b, d] = self.tri(t).map(|p| p.map(|x| x as f64));
            let v = (a[0] * (b[1] * d[2] - b[2] * d[1]) - a[1] * (b[0] * d[2] - b[2] * d[0])
                + a[2] * (b[0] * d[1] - b[1] * d[0]))
                / 6.0;
            vol += v;
            for i in 0..3 {
                c[i] += v * (a[i] + b[i] + d[i]) / 4.0;
            }
        }
        if vol.abs() > 1e-9 {
            c = c.map(|x| x / vol);
        }
        (vol, c)
    }

    /// Moves the model to stand on z = 0, centred on x and y.
    pub fn settle(&mut self) {
        let (lo, hi) = self.bounds();
        let off = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, lo[2]];
        for p in &mut self.v {
            *p = sub(*p, off);
        }
    }

    /// Which connected surface each triangle belongs to, numbered from 0.
    pub fn shells(&self) -> Vec<u32> {
        let mut parent: Vec<u32> = (0..self.v.len() as u32).collect();
        fn find(p: &mut [u32], mut i: u32) -> u32 {
            while p[i as usize] != i {
                p[i as usize] = p[p[i as usize] as usize];
                i = p[i as usize];
            }
            i
        }
        for t in &self.t {
            let a = find(&mut parent, t[0]);
            for &k in &t[1..] {
                let b = find(&mut parent, k);
                parent[b as usize] = a;
            }
        }
        let mut number = HashMap::new();
        self.t.iter().map(|t| { let r = find(&mut parent, t[0]); let n = number.len() as u32; *number.entry(r).or_insert(n) }).collect()
    }

    pub fn scale(&mut self, k: f32) {
        for p in &mut self.v {
            *p = p.map(|c| c * k);
        }
    }
}

/// Downloads do not always say what they are.
pub fn looks_like_stl(b: &[u8]) -> bool {
    b.starts_with(b"solid") || (b.len() >= 84 && 84 + 50 * u32::from_le_bytes([b[80], b[81], b[82], b[83]]) as usize == b.len())
}

fn load_stl(b: &[u8]) -> Result<Mesh> {
    Ok(Mesh::from_soup(&stl_soup(b)?))
}

/// The triangles of an STL file exactly as they are in it.
pub fn stl_soup(b: &[u8]) -> Result<Vec<[V3; 3]>> {
    if b.len() >= 84 {
        let n = u32::from_le_bytes(b[80..84].try_into()?) as usize;
        // The length decides, not the word "solid": many binary files start with it too.
        if n.checked_mul(50).and_then(|x| x.checked_add(84)).is_some_and(|need| b.len() >= need) && n > 0 {
            let f = |o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            return Ok((0..n)
                .map(|i| {
                    let o = 84 + i * 50 + 12;
                    [0, 1, 2].map(|k| [0, 1, 2].map(|c| f(o + k * 12 + c * 4)))
                })
                .collect());
        }
    }
    let text = std::str::from_utf8(b).context("this STL file is cut short or damaged")?;
    let mut pts: Vec<V3> = vec![];
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("vertex") {
            let c: Vec<f32> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            if c.len() == 3 {
                pts.push([c[0], c[1], c[2]]);
            }
        }
    }
    Ok(pts.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
}

fn load_obj(text: &str) -> Result<Mesh> {
    let (mut v, mut soup): (Vec<V3>, Vec<[V3; 3]>) = (vec![], vec![]);
    for line in text.lines() {
        let mut w = line.split_whitespace();
        match w.next() {
            Some("v") => {
                let c: Vec<f32> = w.take(3).filter_map(|x| x.parse().ok()).collect();
                if c.len() != 3 {
                    bail!("this OBJ file has a broken point in it");
                }
                v.push([c[0], c[1], c[2]]);
            }
            Some("f") => {
                let mut ids = vec![];
                for x in w {
                    let i: i64 = x.split('/').next().unwrap_or("").parse().context("this OBJ file has a broken face in it")?;
                    let i = if i < 0 { v.len() as i64 + i } else { i - 1 };
                    ids.push(*v.get(i as usize).context("this OBJ file points at a missing corner")?);
                }
                for k in 1..ids.len().saturating_sub(1) {
                    soup.push([ids[0], ids[k], ids[k + 1]]);
                }
            }
            _ => {}
        }
    }
    Ok(Mesh::from_soup(&soup))
}

type M34 = [f32; 12];
const IDENTITY: M34 = [1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.];

fn parse_m34(s: Option<&str>) -> M34 {
    let c: Vec<f32> = s.unwrap_or("").split_whitespace().filter_map(|x| x.parse().ok()).collect();
    c.try_into().unwrap_or(IDENTITY)
}
/// 3MF matrices are row vectors: point * matrix.
fn apply(m: &M34, p: V3) -> V3 {
    [0, 1, 2].map(|c| p[0] * m[c] + p[1] * m[3 + c] + p[2] * m[6 + c] + m[9 + c])
}

/// Every plate in the file as its own mesh, with the plate's name if it has one.
/// Slicer projects keep plates and helper shapes in their own settings file next to the model.
pub fn load_3mf(b: &[u8]) -> Result<Vec<(String, Mesh)>> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(b)).context("this 3MF file is damaged")?;
    let mut docs: HashMap<String, String> = HashMap::new();
    let mut settings = String::new();
    let mut room: u64 = 1 << 30;
    for i in 0..zip.len() {
        let f = zip.by_index(i)?;
        let name = f.name().to_string();
        let model = name.to_lowercase().ends_with(".model");
        if model || name.ends_with("model_settings.config") {
            let mut s = String::new();
            // A small zip can unpack to gigabytes; no real model needs more than this in total.
            f.take(room + 1).read_to_string(&mut s)?;
            room = room.checked_sub(s.len() as u64).context("this 3MF file is too large")?;
            if model {
                docs.insert(format!("/{name}"), s);
            } else {
                settings = s;
            }
        }
    }
    let parsed: HashMap<&str, roxmltree::Document> =
        docs.iter().map(|(k, s)| Ok((k.as_str(), roxmltree::Document::parse(s)?))).collect::<Result<_>>()?;
    let (root, doc) = parsed
        .iter()
        .find(|(_, d)| d.descendants().any(|n| n.has_tag_name_local("item")))
        .context("this 3MF file has nothing on its plate")?;
    let unit = match doc.root_element().attribute("unit").unwrap_or("millimeter") {
        "micron" => 0.001,
        "centimeter" => 10.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.0,
        _ => 1.0,
    };
    let project = Project::read(&settings);
    let mut soups: Vec<Vec<[V3; 3]>> = vec![vec![]; project.names.len().max(1)];
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for item in doc.descendants().filter(|n| n.has_tag_name_local("item")) {
        let id = item.attribute("objectid").unwrap_or("");
        let copy = seen.entry(id).or_default();
        let plate = project.plate.get(&(id.to_string(), *copy)).copied().unwrap_or(0);
        *copy += 1;
        if item.attribute("printable") == Some("0") {
            continue;
        }
        collect_3mf(&parsed, root, id, &[parse_m34(item.attribute("transform"))], &project.helpers, &mut soups[plate], 0)?;
    }
    let mut out = vec![];
    for (i, soup) in soups.iter().enumerate().filter(|(_, s)| !s.is_empty()) {
        let mut mesh = Mesh::from_soup(soup);
        mesh.scale(unit);
        out.push((project.names.get(i).cloned().unwrap_or_default(), mesh));
    }
    if out.is_empty() {
        bail!("this 3MF file has nothing on its plate");
    }
    Ok(out)
}

#[derive(Default)]
struct Project {
    names: Vec<String>,
    /// (object, which copy of it) -> plate
    plate: HashMap<(String, usize), usize>,
    /// (object, part) of shapes that only steer the slicer and are never printed
    helpers: std::collections::HashSet<(String, String)>,
}
impl Project {
    fn read(xml: &str) -> Project {
        let mut p = Project::default();
        let Ok(doc) = roxmltree::Document::parse(xml) else { return p };
        let value = |n: &roxmltree::Node, key: &str| n.children().find(|m| m.has_tag_name_local("metadata") && m.attribute("key") == Some(key)).and_then(|m| m.attribute("value")).map(String::from);
        for o in doc.descendants().filter(|n| n.has_tag_name_local("object")) {
            for part in o.children().filter(|n| n.has_tag_name_local("part") && n.attribute("subtype").is_some_and(|t| t != "normal_part")) {
                p.helpers.insert((o.attribute("id").unwrap_or("").into(), part.attribute("id").unwrap_or("").into()));
            }
        }
        for plate in doc.descendants().filter(|n| n.has_tag_name_local("plate")) {
            let at = p.names.len();
            p.names.push(value(&plate, "plater_name").unwrap_or_default());
            for m in plate.children().filter(|n| n.has_tag_name_local("model_instance")) {
                if let Some(o) = value(&m, "object_id") {
                    p.plate.insert((o, value(&m, "instance_id").and_then(|i| i.parse().ok()).unwrap_or(0)), at);
                }
            }
        }
        p
    }
}

trait LocalTag {
    fn has_tag_name_local(&self, name: &str) -> bool;
}
impl LocalTag for roxmltree::Node<'_, '_> {
    fn has_tag_name_local(&self, name: &str) -> bool {
        self.is_element() && self.tag_name().name() == name
    }
}

fn collect_3mf(
    docs: &HashMap<&str, roxmltree::Document>,
    path: &str,
    id: &str,
    chain: &[M34],
    helpers: &std::collections::HashSet<(String, String)>,
    out: &mut Vec<[V3; 3]>,
    depth: usize,
) -> Result<()> {
    if depth > 8 {
        bail!("this 3MF file nests its parts too deeply");
    }
    let doc = docs.get(path).context("this 3MF file is missing a part")?;
    let obj = doc
        .descendants()
        .find(|n| n.has_tag_name_local("object") && n.attribute("id") == Some(id))
        .context("this 3MF file is missing a part")?;
    let place = |p: V3| chain.iter().rev().fold(p, |p, m| apply(m, p));
    if let Some(mesh) = obj.children().find(|n| n.has_tag_name_local("mesh")) {
        let num = |n: &roxmltree::Node, a: &str| n.attribute(a).and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0);
        let pts: Vec<V3> = mesh
            .descendants()
            .filter(|n| n.has_tag_name_local("vertex"))
            .map(|n| place([num(&n, "x"), num(&n, "y"), num(&n, "z")]))
            .collect();
        for t in mesh.descendants().filter(|n| n.has_tag_name_local("triangle")) {
            let at = |a: &str| t.attribute(a).and_then(|x| x.parse::<usize>().ok()).and_then(|i| pts.get(i).copied());
            if let (Some(a), Some(b), Some(c)) = (at("v1"), at("v2"), at("v3")) {
                out.push([a, b, c]);
            }
        }
    }
    for c in obj.descendants().filter(|n| n.has_tag_name_local("component")) {
        let sub_path = c.attributes().find(|a| a.name() == "path").map(|a| a.value()).unwrap_or(path);
        let part = c.attribute("objectid").unwrap_or("");
        if depth == 0 && helpers.contains(&(id.to_string(), part.to_string())) {
            continue;
        }
        let mut next = chain.to_vec();
        next.push(parse_m34(c.attribute("transform")));
        collect_3mf(docs, sub_path, part, &next, helpers, out, depth + 1)?;
    }
    Ok(())
}

#[cfg(test)]
pub mod shapes {
    use super::*;
    /// An axis-aligned box, outward facing.
    pub fn cuboid(lo: V3, hi: V3) -> Vec<[V3; 3]> {
        let p = |i: usize| [if i & 1 == 0 { lo[0] } else { hi[0] }, if i & 2 == 0 { lo[1] } else { hi[1] }, if i & 4 == 0 { lo[2] } else { hi[2] }];
        [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]]
            .iter()
            .flat_map(|q| [[p(q[0]), p(q[1]), p(q[2])], [p(q[0]), p(q[2]), p(q[3])]])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{shapes::cuboid, *};

    #[test]
    fn stl_round_trip_keeps_volume() {
        let m = Mesh::from_soup(&cuboid([0.; 3], [10., 20., 30.]));
        assert_eq!((m.v.len(), m.t.len()), (8, 12));
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.stl");
        m.save_stl(&p).unwrap();
        let back = Mesh::load(&p).unwrap();
        assert!((back.volume().0 - 6000.0).abs() < 0.01);
    }

    fn pack(files: &[(&str, &str)]) -> Vec<u8> {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        for (name, text) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(text.as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    /// The way Bambu Studio and Orca save a project: parts in their own file, plates and helpers in the settings.
    #[test]
    fn slicer_projects_split_into_plates_without_helper_shapes() {
        let part = |id: u32, s: u32| format!(r#"<object id="{id}"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="{s}" y="0" z="0"/><vertex x="0" y="{s}" z="0"/><vertex x="0" y="0" z="{s}"/></vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/><triangle v1="0" v2="3" v3="2"/><triangle v1="1" v2="2" v3="3"/></triangles></mesh></object>"#);
        let ns = r#"xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06""#;
        let parts = format!(r#"<model unit="millimeter" {ns}><resources>{}{}</resources></model>"#, part(1, 10), part(2, 99));
        let root = format!(r#"<model unit="millimeter" {ns}><resources><object id="5"><components><component p:path="/3D/Objects/a.model" objectid="1"/><component p:path="/3D/Objects/a.model" objectid="2"/></components></object></resources>
            <build><item objectid="5" printable="1"/><item objectid="5" transform="2 0 0 0 2 0 0 0 2 300 0 0" printable="1"/><item objectid="5" printable="0"/></build></model>"#);
        let config = r#"<config><object id="5"><part id="1" subtype="normal_part"/><part id="2" subtype="modifier_part"/></object>
            <plate><metadata key="plater_name" value="Body"/><model_instance><metadata key="object_id" value="5"/><metadata key="instance_id" value="0"/></model_instance></plate>
            <plate><metadata key="plater_name" value=""/><model_instance><metadata key="object_id" value="5"/><metadata key="instance_id" value="1"/></model_instance></plate></config>"#;
        let got = load_3mf(&pack(&[("3D/3dmodel.model", &root), ("3D/Objects/a.model", &parts), ("Metadata/model_settings.config", config)])).unwrap();
        assert_eq!(got.iter().map(|(n, m)| (n.as_str(), m.size()[0])).collect::<Vec<_>>(), [("Body", 10.0), ("", 20.0)]);
    }

    #[test]
    fn three_mf_applies_nested_transforms_and_units() {
        let model = r#"<model unit="centimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>
          <object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/><vertex x="0" y="0" z="1"/></vertices>
          <triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/><triangle v1="0" v2="3" v3="2"/><triangle v1="1" v2="2" v3="3"/></triangles></mesh></object>
          <object id="2"><components><component objectid="1" transform="2 0 0 0 2 0 0 0 2 0 0 0"/></components></object></resources>
          <build><item objectid="2" transform="1 0 0 0 1 0 0 0 1 5 0 0"/></build></model>"#;
        let m = &load_3mf(&pack(&[("3D/3dmodel.model", model)])).unwrap()[0].1;
        let (lo, hi) = m.bounds();
        assert_eq!((lo[0], hi[0], hi[2]), (50.0, 70.0, 20.0));
        assert!(m.volume().0 > 0.0);
    }

    #[test]
    fn damaged_files_are_errors_not_panics() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_3mf(b"nope").is_err());
        for (name, body) in [("a.stl", &b"\xff\xfe\x00"[..]), ("b.obj", b"v 0 0 0\nf 1 2 3"), ("d.stl", b"")] {
            let p = dir.path().join(name);
            std::fs::write(&p, body).unwrap();
            assert!(Mesh::load(&p).is_err(), "{name}");
        }
    }
}
