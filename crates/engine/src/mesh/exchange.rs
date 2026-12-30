//! Strict exchange formats. Coordinates remain f64 until transformed into local mm.
use super::*;
use anyhow::ensure;
type D = [f64; 3];
const LIMIT: usize = 1_000_000;
#[derive(Default)]
struct Raw {
    v: Vec<D>,
    t: Vec<[u32; 3]>,
    work: usize,
}

impl Raw {
    fn vertex(&mut self, p: D) -> Result<()> {
        ensure!(
            self.v.len() < LIMIT && p.iter().all(|x| x.is_finite() && x.abs() <= 1e12),
            "Invalid vertex or too many points"
        );
        self.v.push(p);
        Ok(())
    }
    fn face(&mut self, mut ids: Vec<u32>) -> Result<()> {
        ensure!(
            (3..=256).contains(&ids.len()) && ids.iter().all(|&k| (k as usize) < self.v.len()),
            "Invalid face indices"
        );
        ensure!(self.t.len() + ids.len() - 2 <= LIMIT, "Too many triangles");
        if ids.len() == 3 {
            self.t.push([ids[0], ids[1], ids[2]]);
            return Ok(());
        }
        // Newell normal, projected onto the largest coordinate plane.
        let v = |i: u32| self.v[i as usize];
        let mut n = [0.; 3];
        for (i, &k) in ids.iter().enumerate() {
            let (a, b) = (v(k), v(ids[(i + 1) % ids.len()]));
            for j in 0..3 {
                let (u, w) = ((j + 1) % 3, (j + 2) % 3);
                n[j] += (a[u] - b[u]) * (a[w] + b[w]);
            }
        }
        let d = (0..3).max_by(|&i, &j| n[i].abs().total_cmp(&n[j].abs())).unwrap();
        ensure!(n[d] != 0., "Degenerate polygon");
        let (u, w) = ((d + 1) % 3, (d + 2) % 3);
        let side = |a, b, c| {
            let (a, b, c) = (v(a), v(b), v(c));
            n[d].signum() * ((b[u] - a[u]) * (c[w] - a[w]) - (b[w] - a[w]) * (c[u] - a[u]))
        };
        while ids.len() > 3 {
            let len = ids.len();
            self.work += len * len;
            ensure!(self.work < 100_000_000, "Polygon work limit");
            let mut ear = None;
            for j in 0..len {
                let (a, b, c) = (ids[(j + len - 1) % len], ids[j], ids[(j + 1) % len]);
                if side(a, b, c) > 0.
                    && !ids.iter().any(|&k| {
                        ![a, b, c].contains(&k) && side(a, b, k) >= 0. && side(b, c, k) >= 0. && side(c, a, k) >= 0.
                    })
                {
                    ear = Some(j);
                    self.t.push([a, b, c]);
                    break;
                }
            }
            ids.remove(ear.context("Non-simple polygon")?);
        }
        self.t.push([ids[0], ids[1], ids[2]]);
        Ok(())
    }
}
fn obj(s: &str) -> Result<Raw> {
    let mut raw = Raw::default();
    for line in s.lines() {
        ensure!(line.len() <= 65536, "OBJ line too long");
        let mut w = line.split('#').next().unwrap().split_ascii_whitespace();
        match w.next() {
            Some("v") => {
                let mut num = || -> Result<f64> { Ok(w.next().context("Missing coordinate")?.parse()?) };
                raw.vertex([num()?, num()?, num()?])?;
            }
            Some("f") => {
                let mut ids = vec![];
                for field in w.take(257) {
                    let i = field.split('/').next().unwrap().parse::<i64>()?;
                    let k = if i < 0 { raw.v.len() as i64 + i } else { i - 1 };
                    ids.push(u32::try_from(k)?);
                }
                raw.face(ids)?;
            }
            _ => {}
        }
    }
    Ok(raw)
}

#[derive(Clone, Copy, PartialEq)]
enum Ty {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F,
    D,
}
impl Ty {
    fn parse(s: &str) -> Result<Self> {
        use Ty::*;
        Ok(match s {
            "char" | "int8" => I8,
            "uchar" | "uint8" => U8,
            "short" | "int16" => I16,
            "ushort" | "uint16" => U16,
            "int" | "int32" => I32,
            "uint" | "uint32" => U32,
            "float" | "float32" => F,
            "double" | "float64" => D,
            _ => bail!("Unknown PLY property type"),
        })
    }
    fn integer(self) -> bool {
        !matches!(self, Ty::F | Ty::D)
    }
}
enum Input<'a> {
    Binary(&'a [u8]),
    Ascii(std::str::SplitAsciiWhitespace<'a>),
}
impl Input<'_> {
    fn number(&mut self, ty: Ty) -> Result<f64> {
        macro_rules! get {
            ($t:ty) => {
                match self {
                    Self::Binary(b) => {
                        let (h, r) = b
                            .split_at_checked(std::mem::size_of::<$t>())
                            .context("Short PLY")?;
                        *b = r;
                        <$t>::from_le_bytes(h.try_into()?) as f64
                    }
                    Self::Ascii(s) => s.next().context("Short PLY")?.parse::<$t>()? as f64,
                }
            };
        }
        use Ty::*;
        let x = match ty {
            I8 => get!(i8),
            U8 => get!(u8),
            I16 => get!(i16),
            U16 => get!(u16),
            I32 => get!(i32),
            U32 => get!(u32),
            F => get!(f32),
            D => get!(f64),
        };
        ensure!(x.is_finite(), "Non-finite PLY value");
        Ok(x)
    }
}
struct Element<'a> {
    name: &'a str,
    count: usize,
    props: Vec<(&'a str, Option<Ty>, Ty)>,
}
fn ply(bytes: &[u8]) -> Result<Raw> {
    let mut data = bytes;
    let mut elements: Vec<Element> = Vec::new();
    let mut ascii = None;
    let mut count = 0;
    for i in 0.. {
        ensure!(bytes.len() - data.len() < 65536, "PLY header limit");
        let n = data
            .iter()
            .take(65536)
            .position(|&c| c == 10)
            .context("Missing PLY header")?;
        let line = std::str::from_utf8(&data[..n])?.trim_end();
        data = &data[n + 1..];
        let w = line.split_ascii_whitespace().collect::<Vec<_>>();
        match w.as_slice() {
            ["ply"] if i == 0 => {}
            ["format", fmt, "1.0"] if i == 1 => {
                ascii = Some(match *fmt {
                    "ascii" => true,
                    "binary_little_endian" => false,
                    _ => bail!("Use ASCII or binary little-endian PLY"),
                })
            }
            ["comment" | "obj_info", ..] => {}
            ["element", name, total] => {
                let total = total.parse::<u32>()? as usize;
                count += total;
                ensure!(
                    count <= 3 * LIMIT && total <= LIMIT && !elements.iter().any(|e| e.name == *name),
                    "Invalid PLY element count"
                );
                elements.push(Element {
                    name,
                    count: total,
                    props: vec![],
                });
            }
            ["property", ..] => {
                let e = elements.last_mut().context("No PLY element")?;
                let (name, list, t) = match w.as_slice() {
                    [_, t, name] => (*name, None, Ty::parse(t)?),
                    [_, "list", l, t, name] => {
                        let l = Ty::parse(l)?;
                        ensure!(l.integer(), "Invalid list count");
                        (*name, Some(l), Ty::parse(t)?)
                    }
                    _ => bail!("Bad PLY property"),
                };
                ensure!(
                    e.props.len() < 64 && !e.props.iter().any(|p| p.0 == name),
                    "Invalid PLY properties"
                );
                e.props.push((name, list, t));
            }
            ["end_header"] => break,
            _ => bail!("Invalid PLY header"),
        }
    }
    ensure!(
        bytes.starts_with(b"ply\n") || bytes.starts_with(b"ply\r\n"),
        "Invalid PLY magic"
    );
    let mut input = if ascii.context("Missing format")? {
        Input::Ascii(std::str::from_utf8(data)?.split_ascii_whitespace())
    } else {
        Input::Binary(data)
    };
    let mut raw = Raw::default();
    for e in elements {
        ensure!(!e.props.is_empty(), "Empty element");
        for _ in 0..e.count {
            let mut xyz = [f64::NAN; 3];
            let mut ids = vec![];
            for &(name, list, t) in &e.props {
                if let Some(l) = list {
                    let n = input.number(l)?;
                    ensure!((0.0..=4096.).contains(&n), "Invalid list length");
                    let face = e.name == "face" && matches!(name, "vertex_indices" | "vertex_index");
                    if face {
                        ensure!(t.integer() && n <= 256. && ids.is_empty(), "Invalid index list");
                    }
                    for _ in 0..n as usize {
                        let val = input.number(t)?;
                        if face {
                            ensure!(val >= 0., "Negative index");
                            ids.push(val as u32)
                        }
                    }
                } else {
                    let x = input.number(t)?;
                    if let Some(i) = ["x", "y", "z"].iter().position(|&key| key == name) {
                        xyz[i] = x;
                    }
                }
            }
            match e.name {
                "vertex" => raw.vertex(xyz)?,
                "face" => raw.face(ids)?,
                _ => {}
            }
        }
    }
    ensure!(
        match input {
            Input::Ascii(mut i) => i.next().is_none(),
            Input::Binary(b) => b.is_empty(),
        },
        "Trailing PLY bytes"
    );
    ensure!(
        !raw.t.is_empty(),
        "Point cloud has no faces. Export a triangulated mesh."
    );
    Ok(raw)
}

fn stl(b: &[u8]) -> Result<Raw> {
    let mut raw = Raw::default();
    if b.len() >= 84 && 84 + 50 * u32::from_le_bytes(b[80..84].try_into()?) as usize == b.len() {
        ensure!(b.len() <= 84 + 50 * LIMIT, "STL face limit");
        for face in b[84..].chunks_exact(50) {
            let k = raw.v.len() as u32;
            for p in face[12..48].chunks_exact(12) {
                raw.v
                    .push([0, 4, 8].map(|i| f32::from_le_bytes(p[i..i + 4].try_into().unwrap()) as f64));
            }
            raw.t.push([k, k + 1, k + 2]);
        }
    } else {
        let mut lines = std::str::from_utf8(b)?.lines().map(str::trim).filter(|s| !s.is_empty());
        ensure!(lines.next().is_some_and(|l| l.starts_with("solid")), "Invalid STL");
        loop {
            let line = lines.next().context("Truncated STL")?;
            if line.starts_with("endsolid") {
                ensure!(lines.next().is_none(), "Trailing STL data");
                break;
            }
            ensure!(
                line.starts_with("facet normal ") && lines.next() == Some("outer loop"),
                "Malformed STL face"
            );
            let k = raw.v.len() as u32;
            for _ in 0..3 {
                let mut it = lines.next().context("Missing STL vertex")?.split_ascii_whitespace();
                ensure!(it.next() == Some("vertex"), "Malformed STL vertex");
                let mut p = [0.; 3];
                for x in &mut p {
                    *x = it.next().context("Missing coordinate")?.parse()?
                }
                ensure!(it.next().is_none(), "Invalid coordinate");
                raw.vertex(p)?;
            }
            ensure!(
                lines.next() == Some("endloop") && lines.next() == Some("endfacet"),
                "Malformed STL"
            );
            raw.t.push([k, k + 1, k + 2]);
        }
    }
    Ok(raw)
}
pub fn transform_f64(bytes: &[u8], ext: &str, transform: impl Fn(D) -> D) -> Result<Mesh> {
    let raw = match ext {
        "obj" => obj(std::str::from_utf8(bytes)?)?,
        "ply" => ply(bytes)?,
        "stl" => stl(bytes)?,
        _ => bail!("Unsupported mesh"),
    };
    let v = raw
        .v
        .into_iter()
        .map(|p| transform(p).map(|x| x as f32))
        .collect::<Vec<_>>();
    ensure!(
        v.iter().flatten().all(|x| x.is_finite() && x.abs() <= 1e7),
        "Coordinates out of range"
    );
    let soup = raw.t.into_iter().map(|t| t.map(|k| v[k as usize])).collect::<Vec<_>>();
    let mut m = Mesh::from_soup(&soup);
    let points = &m.v;
    m.t.retain(|t| {
        let [a, b, c] = t.map(|i| points[i as usize]);
        let n = cross(sub(b, a), sub(c, a));
        dot(n, n) > 0.
    });
    ensure!(!m.t.is_empty(), "No usable triangles");
    Ok(m)
}
pub fn from_obj_exact(text: &str) -> Result<Mesh> {
    transform_f64(text.as_bytes(), "obj", |p| p)
}
pub fn from_ply(bytes: &[u8]) -> Result<Mesh> {
    transform_f64(bytes, "ply", |p| p)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ply_formats() {
        for binary in [false, true] {
            let fmt = if binary { "binary_little_endian" } else { "ascii" };
            let mut b=format!("ply\nformat {fmt} 1.0\nelement vertex 3\nproperty uchar red\nproperty float z\nproperty float x\nproperty float y\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n").into_bytes();
            if binary {
                for p in [[0f32, 0., 0.], [0., 1., 0.], [0., 0., 1.]] {
                    b.push(12);
                    b.extend(p.into_iter().flat_map(f32::to_le_bytes))
                }
                b.push(3);
                b.extend([0i32, 1, 2].into_iter().flat_map(i32::to_le_bytes));
            } else {
                b.extend(b"12 0 0 0 12 0 1 0 12 0 0 1 3 0 1 2");
            }
            assert_eq!(from_ply(&b).unwrap().size(), [1., 1., 0.]);
            b.pop();
            assert!(from_ply(&b).is_err());
        }
    }
    #[test]
    fn concave_and_precision() {
        let m = from_obj_exact("v 0 0 0\nv 2 0 0\nv 2 2 0\nv 1 0.5 0\nv 0 2 0\nf -5 -4 -3 -2 -1").unwrap();
        assert_eq!(m.t.iter().map(|t| m.area(t)).sum::<f32>(), 2.5);
        let m = transform_f64(
            b"v 9999 0 0\nv 9999.00001 0 0\nv 9999 1 0\nf 1 2 3",
            "obj",
            |[x, y, z]| [(x - 9999.) * 1000., y * 1000., z],
        )
        .unwrap();
        assert!((m.size()[0] - 0.01).abs() < 1e-5);
    }
}
