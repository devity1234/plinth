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
