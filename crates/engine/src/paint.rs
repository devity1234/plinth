//! Colours painted onto a model, in the notation Orca itself uses: one short code per triangle.
//!
//! A code is a string of hex digits read from its end. A digit's lower two bits say how often the triangle is
//! split (0 or 3 here, 3 meaning into four), and an unsplit one says its colour in the upper two: 0 is the
//! model's own colour, 2 the first painted one, and 3 means the next digit plus 3. A split triangle is followed
//! by its four parts, the middle one first. `web/src/paint.ts` writes the same codes.

use crate::mesh::*;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Write, path::Path};

/// What is saved as paint.json next to the model.
#[derive(Clone, Serialize, Deserialize, Debug, Default)]
pub struct Paint {
    /// Painted colours, without the model's own.
    pub colours: Vec<String>,
    /// Triangle number in model.stl to its code.
    pub faces: BTreeMap<u32, String>,
    /// Fingerprint of the model.stl it was painted on. Codes mean nothing on another one.
    #[serde(default)]
    pub model: String,
}

/// Far finer than any brush needs; stops a damaged code from running away.
const DEEPEST: u32 = 16;

pub fn is_colour(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn fingerprint(model: &Path) -> Result<String> {
    Ok(format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(std::fs::read(model)?)))
}

/// The paint in a version's folder, if it still belongs to the model there.
pub fn load(dir: &Path) -> Option<Paint> {
    let p: Paint = serde_json::from_slice(&std::fs::read(dir.join("paint.json")).ok()?).ok()?;
    (!p.faces.is_empty() && fingerprint(&dir.join("model.stl")).ok()? == p.model).then_some(p)
}

/// Calls `leaf` with every unsplit part of a triangle and its colour: 0 the model's own, 1 the first painted one.
fn parts(code: &str, tri: [V3; 3], leaf: &mut impl FnMut([V3; 3], usize)) -> Result<()> {
    fn part(d: &mut impl Iterator<Item = u32>, t: [V3; 3], deep: u32, leaf: &mut impl FnMut([V3; 3], usize)) -> Result<()> {
        let n = d.next().context("a paint code is cut short")?;
        match n & 3 {
            0 => {
                let state = if n >> 2 == 3 { 3 + d.next().context("a paint code is cut short")? } else { n >> 2 };
                leaf(t, state.saturating_sub(1) as usize);
            }
            3 if deep < DEEPEST => {
                let mid = |a: V3, b: V3| [0, 1, 2].map(|i| (a[i] + b[i]) / 2.0);
                let [a, b, c] = t;
                let (ab, bc, ca) = (mid(a, b), mid(b, c), mid(c, a));
                for t in [[ab, bc, ca], [bc, c, ca], [ab, b, bc], [a, ab, ca]] {
                    part(d, t, deep + 1, leaf)?;
                }
            }
            _ => bail!("a paint code makes no sense"),
        }
        Ok(())
    }
    if !code.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("a paint code makes no sense");
    }
    let mut digits = code.chars().rev().filter_map(|c| c.to_digit(16));
    part(&mut digits, tri, 0, leaf)?;
    if digits.next().is_some() {
        bail!("a paint code is too long");
    }
    Ok(())
}

/// The colour of a triangle that is not split: 0 for the model's own, 1 for the first painted one.
pub fn plain(code: &str) -> Option<usize> {
    let mut found = None;
    (!code.ends_with('3')).then(|| parts(code, [[0.0; 3]; 3], &mut |_, c| found = Some(c)))?.ok()?;
    found
}
/// The code for a whole triangle in one of the painted colours, counted from 1.
pub fn solid(colour: usize) -> String {
    if colour < 2 { "8".into() } else { format!("{:X}C", colour - 2) }
}

/// The code for a triangle whose colour is known point by point: 0 for the model's own, 1 for the first painted one.
/// None when nothing on it is painted.
pub fn code_for(tri: [V3; 3], colour: &dyn Fn(V3) -> usize) -> Option<String> {
    let mut out = String::new();
    (sample(tri, colour, 0, &mut out) != Some(0)).then_some(out)
}
/// Writes one triangle and says its colour if it has only one.
fn sample(t: [V3; 3], colour: &dyn Fn(V3) -> usize, deep: u32, out: &mut String) -> Option<usize> {
    let mix = |w: V3| [0, 1, 2].map(|i| t[0][i] * w[0] + t[1][i] * w[1] + t[2][i] * w[2]);
    let first = colour(mix([1.0 / 3.0; 3]));
    let write = |c: usize, out: &mut String| {
        use std::fmt::Write as _;
        let s = if c == 0 { 0 } else { c + 1 };
        let _ = if s < 3 { write!(out, "{:X}", s << 2) } else { write!(out, "{:X}C", s - 3) };
        Some(c)
    };
    let (ab, ac, bc) = (sub(t[1], t[0]), sub(t[2], t[0]), sub(t[2], t[1]));
    let longest = dot(ab, ab).max(dot(ac, ac)).max(dot(bc, bc)).sqrt();
    let n = cross(ab, ac);
    let area = dot(n, n).sqrt() / 2.0;
    // As fine as a printed line. Long thin triangles stop by area, or they would split for ever.
    if longest < 0.4 || area < 0.03 || deep + 2 > DEEPEST {
        return write(first, out);
    }
    const NEAR: [V3; 6] = [[0.94, 0.03, 0.03], [0.03, 0.94, 0.03], [0.03, 0.03, 0.94], [0.48, 0.48, 0.04], [0.04, 0.48, 0.48], [0.48, 0.04, 0.48]];
    let same = NEAR.iter().all(|w| colour(mix(*w)) == first);
    // Something small could still sit between the points of a large triangle.
    if same && (longest < 4.0 || area < 4.0) {
        return write(first, out);
    }
    let mid = |a: V3, b: V3| [0, 1, 2].map(|i| (a[i] + b[i]) / 2.0);
    let [a, b, c] = t;
    let (ab, bc, ca) = (mid(a, b), mid(b, c), mid(c, a));
    let start = out.len();
    let got = [[a, ab, ca], [ab, b, bc], [bc, c, ca], [ab, bc, ca]].map(|t| sample(t, colour, deep + 1, out));
    if got[0].is_some() && got.iter().all(|g| *g == got[0]) {
        out.truncate(start);
        return write(got[0]?, out);
    }
    out.push('3');
    None
}

/// A closed shape that says where a colour goes, quick to ask about many points.
struct Region {
    lo: V3,
    hi: V3,
    tris: Vec<[V3; 3]>,
    cells: Vec<Vec<u32>>,
}
const CELLS: usize = 96;
impl Region {
    fn new(m: &Mesh) -> Region {
        let (lo, hi) = m.bounds();
        let mut r = Region { lo, hi, tris: m.t.iter().map(|t| m.tri(t)).collect(), cells: vec![vec![]; CELLS * CELLS] };
        for i in 0..r.tris.len() {
            let t = r.tris[i];
            let span = |c: usize| (r.cell(c, t.iter().map(|p| p[c]).fold(f32::MAX, f32::min)), r.cell(c, t.iter().map(|p| p[c]).fold(f32::MIN, f32::max)));
            let ((x0, x1), (y0, y1)) = (span(0), span(1));
            for y in y0..=y1 {
                for x in x0..=x1 {
                    r.cells[y * CELLS + x].push(i as u32);
                }
            }
        }
        r
    }
    fn cell(&self, c: usize, x: f32) -> usize {
        (((x - self.lo[c]) / (self.hi[c] - self.lo[c]).max(1e-6) * CELLS as f32) as usize).min(CELLS - 1)
    }
    /// Counts the surface above the point: facing up closes the shape over it, facing down opens it.
    fn has(&self, p: V3) -> bool {
        if (0..3).any(|i| p[i] < self.lo[i] || p[i] > self.hi[i]) {
            return false;
        }
        let mut n = 0;
        for i in &self.cells[self.cell(1, p[1]) * CELLS + self.cell(0, p[0])] {
            let t = self.tris[*i as usize].map(|q| q.map(|x| x as f64));
            let (x, y) = (p[0] as f64, p[1] as f64);
            let mut turn = 0;
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let side = (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
                turn += i32::from(a[1] <= y && b[1] > y && side > 0.0) - i32::from(a[1] > y && b[1] <= y && side < 0.0);
            }
            if turn != 0 {
                let (u, w) = ([0, 1, 2].map(|c| t[1][c] - t[0][c]), [0, 1, 2].map(|c| t[2][c] - t[0][c]));
                let nz = u[0] * w[1] - u[1] * w[0];
                let (nx, ny) = (u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2]);
                if t[0][2] - (nx * (x - t[0][0]) + ny * (y - t[0][1])) / nz > p[2] as f64 {
                    n += turn;
                }
            }
        }
        n != 0
    }
}

/// Paints everything that lies inside a shape in its colour. Later shapes go over earlier ones.
/// `deep` is how far under the surface to look, so a shape that ends exactly at the surface still counts.
/// `base` is the colour of a triangle where no shape is.
pub fn from_shapes(m: &Mesh, shapes: &[(usize, Mesh)], deep: f32, base: &(dyn Fn(usize) -> usize + Sync)) -> BTreeMap<u32, String> {
    let shapes: Vec<_> = shapes.iter().map(|(c, m)| (*c, Region::new(m))).collect();
    let one = |i: usize, t: &[u32; 3]| {
        let base = base(i);
        let (tri, n) = (m.tri(t), m.normal(t));
        let near = |r: &Region| (0..3).all(|c| tri.iter().any(|p| p[c] >= r.lo[c] - deep) && tri.iter().any(|p| p[c] <= r.hi[c] + deep));
        let mine: Vec<_> = shapes.iter().filter(|(_, r)| near(r)).collect();
        if mine.is_empty() {
            return (base > 0).then(|| solid(base));
        }
        code_for(tri, &|p| {
            let p = [0, 1, 2].map(|i| p[i] - n[i] * deep);
            mine.iter().rev().find(|(_, r)| r.has(p)).map_or(base, |x| x.0)
        })
    };
    // Detailed figures have hundreds of thousands of triangles.
    let size = m.t.len().div_ceil(std::thread::available_parallelism().map_or(4, |n| n.get())).max(1);
    std::thread::scope(|s| {
        let jobs: Vec<_> = m.t.chunks(size).enumerate().map(|(k, part)| s.spawn(move || part.iter().enumerate().filter_map(|(i, t)| Some(((k * size + i) as u32, one(k * size + i, t)?))).collect::<Vec<_>>())).collect();
        jobs.into_iter().flat_map(|j| j.join().expect("paint thread")).collect()
    })
}

/// The paint of a triangle for a piece cut out of it.
pub fn moved(code: &str, from: [V3; 3], to: [V3; 3]) -> Option<String> {
    if !code.ends_with('3') {
        return Some(code.to_string());
    }
    let mut leaves = vec![];
    parts(code, from, &mut |t, c| leaves.push((t, c))).ok()?;
    let n = cross(sub(from[1], from[0]), sub(from[2], from[0]));
    // Looked at along the direction the triangle faces most, so it is never seen edge-on.
    let a = (0..3).max_by(|a, b| n[*a].abs().total_cmp(&n[*b].abs()))?;
    let (u, w) = ((a + 1) % 3, (a + 2) % 3);
    code_for(to, &|p| {
        // How far outside each piece the point is; rounding can put it just next to all of them.
        let off = |t: &[V3; 3]| {
            let turn = if n[a] > 0.0 { 1.0 } else { -1.0 };
            (0..3).map(|i| (t[i], t[(i + 1) % 3])).map(|(q, r)| -turn * ((r[u] - q[u]) * (p[w] - q[w]) - (r[w] - q[w]) * (p[u] - q[u]))).fold(f32::MIN, f32::max)
        };
        leaves.iter().min_by(|x, y| off(&x.0).max(0.0).total_cmp(&off(&y.0).max(0.0))).map_or(0, |l| l.1)
    })
}

impl Paint {
    /// Makes sure that everything in it can be used on this model.
    pub fn check(&self, triangles: usize) -> Result<()> {
        if let Some(c) = self.colours.iter().find(|c| !is_colour(c)) {
            bail!("“{c}” is not a colour");
        }
        for (i, code) in &self.faces {
            if *i as usize >= triangles {
                bail!("This paint belongs to another model");
            }
            let mut most = 0;
            parts(code, [[0.0; 3]; 3], &mut |_, c| most = most.max(c))?;
            if most > self.colours.len() {
                bail!("The paint uses a colour that is not in its list");
            }
        }
        Ok(())
    }

    /// The model cut up along the paint, with the colour of every piece, for pictures.
    pub fn cut(&self, soup: &[[V3; 3]]) -> Result<(Mesh, Vec<u8>)> {
        let (mut m, mut of) = (Mesh::default(), vec![]);
        for (i, tri) in soup.iter().enumerate() {
            let mut add = |t: [V3; 3], c: usize| {
                let k = m.v.len() as u32;
                m.v.extend(t);
                m.t.push([k, k + 1, k + 2]);
                of.push(c as u8);
            };
            match self.faces.get(&(i as u32)) {
                Some(code) => parts(code, *tri, &mut add)?,
                None => add(*tri, 0),
            }
        }
        Ok((m, of))
    }

    /// The model with its paint as a 3MF file, the only format the slicer takes paint in.
    pub fn write_3mf(&self, soup: &[[V3; 3]], to: &Path) -> Result<()> {
        use std::fmt::Write as _;
        let (m, kept) = Mesh::from_soup_kept(soup);
        let mut x = String::with_capacity(m.v.len() * 48 + m.t.len() * 48);
        x += "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n<resources><object id=\"1\" type=\"model\"><mesh><vertices>\n";
        for [a, b, c] in &m.v {
            writeln!(x, "<vertex x=\"{a}\" y=\"{b}\" z=\"{c}\"/>")?;
        }
        x += "</vertices><triangles>\n";
        for ([a, b, c], i) in m.t.iter().zip(kept) {
            write!(x, "<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"")?;
            if let Some(code) = self.faces.get(&i) {
                write!(x, " paint_color=\"{code}\"")?;
            }
            x += "/>\n";
        }
        x += "</triangles></mesh></object></resources><build><item objectid=\"1\"/></build></model>";
        let mut z = zip::ZipWriter::new(std::fs::File::create(to)?);
        let o = zip::write::SimpleFileOptions::default();
        for (name, body) in [
            ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>"#),
            ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel-1" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#),
            ("3D/3dmodel.model", &x),
        ] {
            z.start_file(name, o)?;
            z.write_all(body.as_bytes())?;
        }
        z.finish()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const T: [V3; 3] = [[0., 0., 0.], [4., 0., 0.], [0., 4., 0.]];
    fn read(code: &str) -> Vec<(V3, usize)> {
        let mut out = vec![];
        parts(code, T, &mut |t, c| out.push((t[0], c))).unwrap();
        out
    }

    #[test]
    fn reads_the_codes_orca_uses() {
        // These four are the whole-triangle codes in Orca's own source.
        assert_eq!(["4", "8", "0C", "1C"].map(|c| read(c)[0].1), [0, 1, 2, 3]);
        // Split in four, only the corner at the first point painted: it is written last, so it is the first digit.
        let p = read("80003");
        assert_eq!(p.len(), 4);
        assert_eq!(p.iter().filter(|(_, c)| *c == 1).collect::<Vec<_>>(), [&([0., 0., 0.], 1)]);
    }

    #[test]
    fn writes_codes_that_read_back_the_same() {
        assert_eq!(code_for(T, &|_| 0), None);
        assert_eq!(code_for(T, &|_| 1).as_deref(), Some("8"));
        assert_eq!(code_for(T, &|_| 3).as_deref(), Some("1C"));
        let code = code_for(T, &|p| if p[0] < 1.0 { 2 } else { 0 }).unwrap();
        let mut area = [0.0; 3];
        parts(&code, T, &mut |t, c| { let n = cross(sub(t[1], t[0]), sub(t[2], t[0])); area[c] += dot(n, n).sqrt() / 2.0 }).unwrap();
        // Left of the line: 8 minus the 4.5 to its right.
        assert!((area[2] - 3.5).abs() < 0.3 && area[1] == 0.0, "{area:?}");
        // Half of it cut off: what is painted on the rest stays.
        let half = moved(&code, T, [[0., 0., 0.], [4., 0., 0.], [0., 2., 0.]]).unwrap();
        let mut left = 0.0;
        parts(&half, [[0., 0., 0.], [4., 0., 0.], [0., 2., 0.]], &mut |t, c| if c == 2 { let n = cross(sub(t[1], t[0]), sub(t[2], t[0])); left += dot(n, n).sqrt() / 2.0 }).unwrap();
        assert!((left - 1.75).abs() < 0.3, "{left}");
    }

    #[test]
    fn colours_what_lies_inside_a_shape() {
        use crate::mesh::shapes::cuboid;
        let area = |codes: &BTreeMap<u32, String>, m: &Mesh, colour: usize| {
            let mut sum = 0.0;
            for (i, code) in codes {
                parts(code, m.tri(&m.t[*i as usize]), &mut |t, c| if c == colour { let n = cross(sub(t[1], t[0]), sub(t[2], t[0])); sum += dot(n, n).sqrt() / 2.0 }).unwrap();
            }
            sum
        };
        let m = Mesh::from_soup(&cuboid([0.; 3], [40., 40., 10.]));
        // A 10 mm square inlay in the middle of the top that ends exactly at the surface, and one that is not on it at all.
        let inlay = Mesh::from_soup(&cuboid([15., 15., 9.], [25., 25., 10.]));
        let away = Mesh::from_soup(&cuboid([90., 90., 0.], [95., 95., 9.]));
        let codes = from_shapes(&m, &[(1, inlay), (2, away)], 0.05, &|_| 0);
        assert!((area(&codes, &m, 1) - 100.0).abs() < 8.0, "{}", area(&codes, &m, 1));
        assert_eq!(area(&codes, &m, 2), 0.0);
        // The lower half all around, sides and bottom.
        let half = Mesh::from_soup(&cuboid([-1., -1., -1.], [41., 41., 5.]));
        assert_eq!((plain("8"), plain(&solid(1)), plain(&solid(2)), plain(&solid(4)), plain("80003")), (Some(1), Some(1), Some(2), Some(4), None));
        // On a model that has another colour to begin with, the rest gets that one.
        let all = from_shapes(&m, &[(1, half.clone())], 0.05, &|_| 2);
        assert!(all.len() == m.t.len() && area(&all, &m, 2) > 0.0 && area(&all, &m, 1) > 0.0);
        let codes = from_shapes(&m, &[(1, half)], 0.05, &|_| 0);
        assert!((area(&codes, &m, 1) - 2400.0).abs() < 60.0, "{}", area(&codes, &m, 1));
    }

    #[test]
    fn refuses_what_it_cannot_use() {
        let p = |code: &str| Paint { colours: vec!["#FF0000".into()], faces: [(0, code.to_string())].into(), model: String::new() };
        assert!(p("8").check(1).is_ok());
        assert!(p("8").check(0).is_err(), "no such triangle");
        assert!(p("0C").check(1).is_err(), "no such colour");
        for bad in ["", "3", "88", "803", "x", "\"/>", "1"] {
            assert!(p(bad).check(1).is_err(), "{bad}");
        }
    }

    #[test]
    fn keeps_paint_on_its_triangle_when_a_flat_one_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let flat = [[0., 0., 0.], [0., 0., 0.], [1., 0., 0.]];
        let p = Paint { colours: vec!["#FF0000".into()], faces: [(1, "8".to_string())].into(), model: String::new() };
        let f = dir.path().join("a.3mf");
        p.write_3mf(&[flat, T], &f).unwrap();
        let mut z = zip::ZipArchive::new(std::fs::File::open(&f).unwrap()).unwrap();
        let x = std::io::read_to_string(z.by_name("3D/3dmodel.model").unwrap()).unwrap();
        assert_eq!((x.matches("<triangle ").count(), x.matches("paint_color=\"8\"").count()), (1, 1));
        let (m, of) = p.cut(&[flat, T]).unwrap();
        assert_eq!((m.t.len(), of), (2, vec![0, 1]));
    }
}
