//! A small software renderer. It needs no graphics card, so the all-angle check
//! sees the same pictures on every computer.

use crate::mesh::*;
use anyhow::Result;
use image::{Rgba, RgbaImage};
use std::path::Path;

pub struct View {
    pub name: &'static str,
    /// Degrees around the model (0 = front) and above it.
    pub turn: f32,
    pub tilt: f32,
}
const fn v(name: &'static str, turn: f32, tilt: f32) -> View {
    View { name, turn, tilt }
}

/// Every side: all the way round at eye level, then from above, from below, top and underside.
pub const VIEWS: [View; 18] = [
    v("Front", 0., 8.),
    v("Front right", 45., 8.),
    v("Right", 90., 8.),
    v("Back right", 135., 8.),
    v("Back", 180., 8.),
    v("Back left", 225., 8.),
    v("Left", 270., 8.),
    v("Front left", 315., 8.),
    v("Top", 0., 90.),
    v("Above front right", 45., 40.),
    v("Above back right", 135., 40.),
    v("Above back left", 225., 40.),
    v("Above front left", 315., 40.),
    v("Below front right", 45., -35.),
    v("Below back right", 135., -35.),
    v("Below back left", 225., -35.),
    v("Below front left", 315., -35.),
    v("Underside", 0., -90.),
];

const SS: u32 = 2;

pub fn render(m: &Mesh, turn: f32, tilt: f32, px: u32, colour: [u8; 3], background: Option<[u8; 3]>) -> RgbaImage {
    render_painted(m, &[], turn, tilt, px, &[colour], background)
}

/// `of` says which of the colours each triangle has; triangles past its end have the first.
fn render_painted(m: &Mesh, of: &[u8], turn: f32, tilt: f32, px: u32, colours: &[[u8; 3]], background: Option<[u8; 3]>) -> RgbaImage {

    let (a, e) = (turn.to_radians(), tilt.to_radians());
    // Camera axes: right, up, and toward the viewer. Turn 0 looks along +y (from the front).
    let right = [a.cos(), a.sin(), 0.0];
    let toward = [a.sin() * e.cos(), -a.cos() * e.cos(), e.sin()];
    project_view(m,of,px,colours,background,right,toward)
}

fn project_view(m:&Mesh,of:&[u8],px:u32,colours:&[[u8;3]],background:Option<[u8;3]>,right:V3,toward:V3)->RgbaImage{
    let n=px*SS;
    let up = cross(toward, right);
    let (lo, hi) = m.bounds();
    let mid = [0, 1, 2].map(|i| (lo[i] + hi[i]) / 2.0);
    let radius = dot(sub(hi, lo), sub(hi, lo)).sqrt() / 2.0;
    let k = n as f32 * 0.47 / radius.max(1e-3);
    let half = n as f32 / 2.0;
    let project = |p: V3| {
        let d = sub(p, mid);
        [half + dot(d, right) * k, half - dot(d, up) * k, dot(d, toward)]
    };
    let mut depth = vec![f32::MIN; (n * n) as usize];
    let mut shade = vec![0f32; (n * n) as usize];
    let mut paint = vec![0u8; (n * n) as usize];
    let light = norm([0, 1, 2].map(|i| toward[i] * 0.75 + up[i] * 0.55 - right[i] * 0.45));
    let pts: Vec<V3> = m.v.iter().map(|p| project(*p)).collect();
    for (tri, t) in m.t.iter().enumerate() {
        let [p, q, r] = t.map(|i| pts[i as usize]);
        let nrm = m.normal(t);
        // Back faces are drawn darker instead of hidden, so holes in the surface show up.
        let facing = dot(nrm, toward);
        let s = if facing >= 0.0 { 0.30 + 0.70 * dot(nrm, light).max(0.0) } else { 0.12 };
        let det = (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
        if det.abs() < 1e-9 {
            continue;
        }
        let range = |i: usize| {
            let (a, b) = (p[i].min(q[i]).min(r[i]), p[i].max(q[i]).max(r[i]));
            (a.floor().max(0.0) as u32, (b.ceil().max(0.0) as u32).min(n - 1))
        };
        let ((x0, x1), (y0, y1)) = (range(0), range(1));
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let u = ((fx - p[0]) * (r[1] - p[1]) - (fy - p[1]) * (r[0] - p[0])) / det;
                let w = ((q[0] - p[0]) * (fy - p[1]) - (q[1] - p[1]) * (fx - p[0])) / det;
                if u < -1e-4 || w < -1e-4 || u + w > 1.0001 {
                    continue;
                }
                let z = p[2] + u * (q[2] - p[2]) + w * (r[2] - p[2]);
                let i = (y * n + x) as usize;
                if z > depth[i] {
                    depth[i] = z;
                    shade[i] = s;
                    paint[i] = of.get(tri).copied().unwrap_or(0);
                }
            }
        }
    }
    // A thin dark line where depth jumps makes edges readable in a small picture.
    let jump = radius * 0.05;
    let edge = |x: u32, y: u32| {
        let d = depth[(y * n + x) as usize];
        [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| {
            let (a, b) = (x as i32 + dx, y as i32 + dy);
            a >= 0 && b >= 0 && a < n as i32 && b < n as i32 && d - depth[(b as u32 * n + a as u32) as usize] > jump
        })
    };
    let mut img = RgbaImage::new(px, px);
    for y in 0..px {
        for x in 0..px {
            let mut sum = [0f32; 4];
            for sy in 0..SS {
                for sx in 0..SS {
                    let (a, b) = (x * SS + sx, y * SS + sy);
                    let i = (b * n + a) as usize;
                    if depth[i] > f32::MIN {
                        let s = if edge(a, b) { shade[i] * 0.45 } else { shade[i] };
                        let colour = colours.get(paint[i] as usize).unwrap_or(&colours[0]);
                        for c in 0..3 {
                            sum[c] += (colour[c] as f32 * s * 1.08).min(255.0);
                        }
                        sum[3] += 1.0;
                    }
                }
            }
            let cover = sum[3] / (SS * SS) as f32;
            let solid = if sum[3] > 0.0 { [0, 1, 2].map(|c| sum[c] / sum[3]) } else { [0.0; 3] };
            img.put_pixel(
                x,
                y,
                match background {
                    Some(bg) => {
                        let m = [0, 1, 2].map(|c| (solid[c] * cover + bg[c] as f32 * (1.0 - cover)) as u8);
                        Rgba([m[0], m[1], m[2], 255])
                    }
                    None => Rgba([solid[0] as u8, solid[1] as u8, solid[2] as u8, (cover * 255.0) as u8]),
                },
            );
        }
    }
    img
}

/// Writes one picture per view plus numbered 3 x 3 sheets for the reviewer. Returns the sheet names.
/// Painted areas show in their colour; the rest is grey, on which shapes are easiest to judge.
pub fn write_views(m: &Mesh, dir: &Path, paint: Option<&crate::paint::Paint>) -> Result<Vec<String>> {
    std::fs::create_dir_all(dir)?;
    let mut colours = vec![[196, 202, 208]];
    let painted = match paint {
        Some(p) => {
            colours.extend(p.colours.iter().map(|c| parse_hex(c)));
            Some(p.cut(&m.t.iter().map(|t| m.tri(t)).collect::<Vec<_>>())?)
        }
        None => None,
    };
    let (m, of) = painted.as_ref().map_or((m, &[][..]), |(m, of)| (m, &of[..]));
    let colours = &colours;
    const PX: u32 = 420;
    let shots: Vec<RgbaImage> = std::thread::scope(|s| {
        let jobs: Vec<_> = VIEWS.iter().map(|v| s.spawn(move || render_painted(m, of, v.turn, v.tilt, PX, colours, Some([250, 250, 250])))).collect();
        jobs.into_iter().map(|j| j.join().expect("render thread")).collect()
    });
    let mut sheets = vec![];
    for (s, group) in shots.chunks(9).enumerate() {
        let mut sheet = RgbaImage::from_pixel(PX * 3, PX * 3, Rgba([250, 250, 250, 255]));
        for (i, shot) in group.iter().enumerate() {
            let (x, y) = (i as u32 % 3 * PX, i as u32 / 3 * PX);
            image::imageops::replace(&mut sheet, shot, x as i64, y as i64);
            number(&mut sheet, (s * 9 + i + 1) as u32, x + 12, y + 12);
            for p in 0..PX {
                sheet.put_pixel(x + p, y, Rgba([205, 205, 205, 255]));
                sheet.put_pixel(x, y + p, Rgba([205, 205, 205, 255]));
            }
        }
        let name = format!("sheet{}.png", s + 1);
        sheet.save(dir.join(&name))?;
        sheets.push(name);
    }
    for (i, shot) in shots.iter().enumerate() {
        image::imageops::thumbnail(shot, 210, 210).save(dir.join(format!("view{}.png", i + 1)))?;
    }
    Ok(sheets)
}

/// A build with its parts pulled apart the way they come off, each in its own tint and with its number, from two sides.
pub fn write_apart(list: &[(Mesh, V3)], to: &Path) -> Result<()> {
    const TINTS: [[u8; 3]; 8] = [[120, 164, 214], [232, 163, 92], [134, 190, 134], [214, 126, 138], [168, 148, 210], [110, 190, 192], [210, 190, 104], [176, 158, 142]];
    const PX: u32 = 640;
    let (mut all, mut of, mut mids) = (Mesh::default(), vec![], vec![]);
    let mut whole = Mesh::default();
    list.iter().for_each(|(m, _)| whole.v.extend(&m.v));
    let size = whole.size();
    let gap = size.iter().cloned().fold(0.0, f32::max) * 0.28;
    let mut out: Vec<V3> = vec![];
    for (i, (m, into)) in list.iter().enumerate() {
        // Each further than the ones before it that came the same way, or it would land on top of them.
        let before = out.iter().filter(|o| dot(**o, *into) < -0.1).count() as f32;
        let way = into.map(|x| -x * gap * (1.0 + before * 0.7));
        out.push(way);
        let first = all.v.len() as u32;
        all.v.extend(m.v.iter().map(|p| [0, 1, 2].map(|c| p[c] + way[c])));
        all.t.extend(m.t.iter().map(|t| t.map(|k| k + first)));
        of.extend(std::iter::repeat_n((i % TINTS.len()) as u8, m.t.len()));
        let (lo, hi) = m.bounds();
        mids.push([0, 1, 2].map(|c| (lo[c] + hi[c]) / 2.0 + way[c]));
    }
    let mut sheet = RgbaImage::from_pixel(PX * 2, PX, Rgba([250, 250, 250, 255]));
    let (lo, hi) = all.bounds();
    for (k, (turn, tilt)) in [(35.0f32, 25.0f32), (215.0, 25.0)].into_iter().enumerate() {
        let shot = render_painted(&all, &of, turn, tilt, PX, &TINTS, Some([250, 250, 250]));
        image::imageops::replace(&mut sheet, &shot, (k as u32 * PX) as i64, 0);
        for (i, mid) in mids.iter().enumerate() {
            let [x, y] = see(*mid, lo, hi, turn, tilt, PX);
            let at = |v: f32| (v.max(4.0) as u32).min(PX - 60);
            number(&mut sheet, i as u32 + 1, k as u32 * PX + at(x - 9.0), at(y - 15.0));
        }
    }
    Ok(sheet.save(to)?)
}
/// Where a point ends up in a picture made by `render_painted`.
fn see(p: V3, lo: V3, hi: V3, turn: f32, tilt: f32, px: u32) -> [f32; 2] {
    let (a, e) = (turn.to_radians(), tilt.to_radians());
    let right = [a.cos(), a.sin(), 0.0];
    let toward = [a.sin() * e.cos(), -a.cos() * e.cos(), e.sin()];
    let up = cross(toward, right);
    let d = sub(p, [0, 1, 2].map(|i| (lo[i] + hi[i]) / 2.0));
    let k = px as f32 * 0.47 / (dot(sub(hi, lo), sub(hi, lo)).sqrt() / 2.0).max(1e-3);
    [px as f32 / 2.0 + dot(d, right) * k, px as f32 / 2.0 - dot(d, up) * k]
}

/// The small picture of a version. `m` saves reading the model again.
pub fn write_thumb(dir: &Path, m: Option<&Mesh>, colour: &str) -> Result<()> {
    Ok(picture(dir, m, colour, 480)?.save(dir.join("thumb.png"))?)
}

/// A version in its colour and with its paint, on nothing.
pub fn picture(dir: &Path, m: Option<&Mesh>, colour: &str, px: u32) -> Result<RgbaImage> {
    let file = dir.join("model.stl");
    Ok(match (crate::paint::load(dir), m) {
        (Some(p), _) => {
            let (cut, of) = p.cut(&stl_soup(&std::fs::read(file)?)?)?;
            let colours: Vec<_> = std::iter::once(colour).chain(p.colours.iter().map(String::as_str)).map(parse_hex).collect();
            render_painted(&cut, &of, 32.0, 24.0, px, &colours, None)
        }
        (None, Some(m)) => render(m, 32.0, 24.0, px, parse_hex(colour), None),
        (None, None) => render(&Mesh::load(&file)?, 32.0, 24.0, px, parse_hex(colour), None),
    })
}

pub fn parse_hex(s: &str) -> [u8; 3] {
    let h = s.trim_start_matches('#');
    let at = |i: usize| h.get(i..i + 2).and_then(|x| u8::from_str_radix(x, 16).ok()).unwrap_or(160);
    [at(0), at(2), at(4)]
}

/// 3 x 5 digits; the sheets only ever need numbers.
fn number(img: &mut RgbaImage, n: u32, x: u32, y: u32) {
    const D: [u16; 10] = [0o75557, 0o26227, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71111, 0o75757, 0o75717];
    for (i, ch) in n.to_string().bytes().enumerate() {
        let bits = D[(ch - b'0') as usize];
        for row in 0..5u32 {
            for col in 0..3u32 {
                if bits >> (14 - (row * 3 + col)) & 1 == 1 {
                    for a in 0..6 {
                        for b in 0..6 {
                            img.put_pixel(x + i as u32 * 24 + col * 6 + a, y + row * 6 + b, Rgba([200, 30, 30, 255]));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::shapes::cuboid;

    #[test]
    fn each_side_shows_the_right_face() {
        // A wide box with a small post at the front right corner.
        let mut s = cuboid([0.; 3], [60., 30., 10.]);
        s.extend(cuboid([50., 0., 10.], [60., 10., 40.]));
        let m = Mesh::from_soup(&s);
        let middle_of_mass_x = |turn: f32| {
            let img = render(&m, turn, 0.0, 100, [200; 3], None);
            let top: Vec<u32> = (0..100).flat_map(|y| (0..100).map(move |x| (x, y))).filter(|&(x, y)| y < 45 && img.get_pixel(x, y)[3] > 0).map(|(x, _)| x).collect();
            top.iter().sum::<u32>() as f32 / top.len() as f32
        };
        assert!(middle_of_mass_x(0.0) > 60.0, "from the front the post is on the right");
        assert!(middle_of_mass_x(180.0) < 40.0, "from the back it is on the left");
    }

    #[test]
    fn writes_all_views() {
        let dir = tempfile::tempdir().unwrap();
        let sheets = write_views(&Mesh::from_soup(&cuboid([0.; 3], [20.; 3])), dir.path(), None).unwrap();
        assert_eq!(sheets.len(), 2);
        assert!(dir.path().join("view18.png").exists());
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrthoMeta {
    pub view: String,
    pub right: V3,
    pub up: V3,
    pub toward: V3,
    pub origin_mm: V3,
    pub pixels_per_mm: f32,
    pub width: u32,
    pub height: u32,
    pub grid_mm: f32,
    pub bar_mm: f32,
}

/// All six exposures share the same scale and center. Pixel coordinates are
/// measured from the upper left edge (centers at half-integers).
pub fn write_ortho_views(mesh: &Mesh, dir: &Path) -> Result<Vec<OrthoMeta>> {
    const PX: u32 = 640;
    std::fs::create_dir_all(dir)?;
    let (lo, hi) = mesh.bounds();
    let origin_mm = [0, 1, 2].map(|i| (lo[i] + hi[i]) * 0.5);
    let k = PX as f32 * 0.47 / (dot(mesh.size(), mesh.size()).sqrt() * 0.5).max(1e-3);
    let mut grid = 1.;
    while k * grid < 14. {
        grid *= 2.;
    }
    while k * grid > 90. {
        grid *= 0.5;
    }
    let mut all = vec![];
    for (axis, name) in ["x", "y", "z"].iter().enumerate() {
        for sign in [1., -1.] {
            let mut toward = [0.; 3];
            toward[axis] = sign;
            let right = if axis == 2 {
                [1., 0., 0.]
            } else {
                cross([0., 0., 1.], toward)
            };
            let view = format!("{}{name}", if sign > 0. { "pos" } else { "neg" });
            let mut img = project_view(mesh, &[], PX, &[[144, 185, 219]], None, right, toward);
            image::GrayImage::from_fn(PX, PX, |x, y| image::Luma([img[(x, y)][3]]))
                .save(dir.join(format!("{view}-mask.png")))?;
            for (x, y, p) in img.enumerate_pixels_mut() {
                if p[3] == 0 {
                    *p = Rgba([249, 251, 253, 255]);
                }
                let line = |x: u32| {
                    let d = x.abs_diff(PX / 2) as f32;
                    (d - (d / (grid * k)).round() * grid * k).abs() <= 0.5
                };
                if x == PX / 2 || y == PX / 2 {
                    *p = Rgba([180, 70, 50, 255])
                } else if line(x) || line(y) {
                    for i in 0..3 {
                        p[i] = ((3 * p[i] as u16 + 75) / 4) as u8;
                    }
                }
                p[3] = 255;
            }
            let bar = grid * 4.;
            let end = 20 + (bar * k).round() as u32;
            for x in 20..=end {
                let tick = if x == 20 || x == end { 8 } else { 2 };
                for y in PX - 20 - tick..=PX - 20 + tick {
                    img[(x, y)] = Rgba([20, 31, 45, 255]);
                }
            }
            let (mut digits, mut decimals) = (bar, 0);
            while digits.fract() != 0. && decimals < 8 {
                digits *= 10.;
                decimals += 1;
            }
            let label = format!("{bar:.decimals$}");
            let mut x = end + 12;
            for c in label.bytes() {
                if c == b'.' {
                    for i in 0..5 {
                        for j in 0..5 {
                            img[(x + i, PX - 10 + j)] = Rgba([200, 30, 30, 255]);
                        }
                    }
                    x += 9;
                } else {
                    number(&mut img, (c - b'0') as u32, x, PX - 35);
                    x += 24;
                }
            }
            for at in [x, x + 18] {
                for i in 0..15 {
                    for j in 0..14 {
                        if j < 3 || i % 6 < 3 {
                            img[(at + i, PX - 19 + j)] = Rgba([200, 30, 30, 255]);
                        }
                    }
                }
            }
            img.save(dir.join(format!("{view}.png")))?;
            all.push(OrthoMeta {
                view,
                right,
                up: cross(toward, right),
                toward,
                origin_mm,
                pixels_per_mm: k,
                width: PX,
                height: PX,
                grid_mm: grid,
                bar_mm: bar,
            });
        }
    }
    crate::store::write_atomic(&dir.join("views.json"), &serde_json::to_vec(&all)?)?;
    Ok(all)
}
