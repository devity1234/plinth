//! Projective TSDF. Distances are millimetres and positive on the camera side.
use super::schema::*;
use crate::mesh::*;
use anyhow::{ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};
use tokio_util::sync::CancellationToken;

pub const AX: [usize; 3] = [0, 1, 2];
pub fn diff(a: D, b: D) -> D {
    AX.map(|i| a[i] - b[i])
}
pub fn plus(a: D, b: D) -> D {
    AX.map(|i| a[i] + b[i])
}
pub fn mul(a: D, k: f64) -> D {
    a.map(|x| x * k)
}
fn product(a: D, b: D) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn outer(a: D, b: D) -> D {
    AX.map(|i| a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3])
}
pub fn unit(a: D) -> D {
    mul(a, 1. / length(a))
}
pub fn apply(r: [D; 3], p: D) -> D {
    r.map(|row| product(row, p))
}
pub fn transpose(r: [D; 3]) -> [D; 3] {
    AX.map(|i| r.map(|row| row[i]))
}
pub fn rotation(q: [f64; 4]) -> [D; 3] {
    let [x, y, z, w] = q.map(|x| x / q.iter().map(|k| k * k).sum::<f64>().sqrt());
    [
        [1. - 2. * (y * y + z * z), 2. * (x * y - z * w), 2. * (x * z + y * w)],
        [2. * (x * y + z * w), 1. - 2. * (x * x + z * z), 2. * (y * z - x * w)],
        [2. * (x * z - y * w), 2. * (y * z + x * w), 1. - 2. * (x * x + y * y)],
    ]
}
impl Pose {
    pub fn world(&self, p: D) -> D {
        plus(apply(rotation(self.quaternion_xyzw), p), self.translation_m)
    }
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Calibration {
    pub origin_m: D,
    pub rotation: [D; 3],
    pub mm_per_m: f64,
    pub settle_mm: D,
}
impl Calibration {
    pub fn new(m: &Manifest) -> Self {
        let g = unit(m.gravity.unwrap_or([0., 0., -1.]));
        let q = if g[2] > 1. - 1e-12 {
            [1., 0., 0., 0.]
        } else {
            [-g[1], g[0], 0., 1. - g[2]]
        };
        let scale = m
            .caliper
            .as_ref()
            .map_or(1000., |a| a.known_mm / length(diff(a.point_a, a.point_b)));
        Self {
            origin_m: mul(plus(m.bounds.min, m.bounds.max), 0.5),
            rotation: rotation(q),
            mm_per_m: scale,
            settle_mm: [0.; 3],
        }
    }
    pub fn mm(&self, p: D) -> D {
        diff(
            mul(apply(self.rotation, diff(p, self.origin_m)), self.mm_per_m),
            self.settle_mm,
        )
    }
    pub fn world(&self, p: D) -> D {
        plus(
            self.origin_m,
            apply(
                transpose(self.rotation),
                mul(plus(p, self.settle_mm), 1. / self.mm_per_m),
            ),
        )
    }
}
pub fn confidence(arkit: bool, c: u8) -> f64 {
    if arkit {
        f64::from(c.min(2)) * 0.5
    } else {
        (c as f64 / 255.).powi(2)
    }
}
fn bilateral(raw: &[f64], weights: &[f64], k: &Intrinsics, stop: &CancellationToken) -> Result<Vec<f64>> {
    let mut out = vec![0.; raw.len()];
    let w = k.width;
    for (i, &z) in raw.iter().enumerate() {
        if i % 8192 == 0 {
            ensure!(!stop.is_cancelled(), "Cancelled")
        }
        if z <= 0. || weights[i] <= 0. {
            continue;
        }
        let (x, y) = (i % w, i / w);
        let sigma = (z * 0.006).max(0.5);
        let (mut total, mut mass) = (0., 0.);
        for v in y.saturating_sub(2)..=(y + 2).min(k.height - 1) {
            for u in x.saturating_sub(2)..=(x + 2).min(w - 1) {
                let j = u + v * w;
                let dz = (raw[j] - z) / sigma;
                if raw[j] <= 0. || dz.abs() > 3. {
                    continue;
                }
                let d = x.abs_diff(u).pow(2) + y.abs_diff(v).pow(2);
                let a = weights[j] * (-0.5 * (dz * dz + d as f64 / 2.25)).exp();
                total += a * raw[j];
                mass += a;
            }
        }
        out[i] = total / mass;
    }
    Ok(out)
}

struct View<'a> {
    k: &'a Intrinsics,
    z: Vec<f64>,
    w: Vec<f64>,
    eye: D,
    cam: [D; 3],
}
impl View<'_> {
    fn point(&self, i: usize) -> D {
        let k = self.k;
        let ray = [
            ((i % k.width) as f64 - k.cx) / k.fx,
            ((i / k.width) as f64 - k.cy) / k.fy,
            1.,
        ];
        plus(self.eye, apply(transpose(self.cam), mul(ray, self.z[i])))
    }
    fn sample(&self, p: D, mu: f64) -> Option<(f64, f64)> {
        let [x, y, z] = apply(self.cam, diff(p, self.eye));
        if z <= 0. {
            return None;
        }
        let k = self.k;
        let (u, v) = ((x * k.fx / z + k.cx).round(), (y * k.fy / z + k.cy).round());
        if u < 0. || v < 0. || u >= k.width as f64 || v >= k.height as f64 {
            return None;
        }
        let i = u as usize + v as usize * k.width;
        let delta = self.z[i] - z;
        if self.z[i] <= 0. || self.w[i] <= 0. || delta < -mu || delta > mu * 1.5 {
            return None;
        }
        Some(((delta / mu).min(1.), self.w[i] * z / (x * x + y * y + z * z).sqrt()))
    }
}

// Only accept a broad, near-horizontal plane seen outside the protected crop.
fn support(points: &[D], base: f64, h: f64) -> Option<(D, f64)> {
    if points.len() < 48 {
        return None;
    }
    let mut seed = 4837u32;
    let mut pick = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        points[seed as usize % points.len()]
    };
    let mut best = None;
    let mut count = points.len() / 2;
    for _ in 0..96 {
        let a = pick();
        let n = outer(diff(pick(), a), diff(pick(), a));
        if length(n) < 100. * h * h {
            continue;
        }
        let n = mul(unit(n), n[2].signum());
        let b = product(n, a);
        if n[2] < 0.9848 || (b - base).abs() > 6. * h {
            continue;
        }
        let hits = points.iter().filter(|&&p| (product(n, p) - b).abs() <= h).count();
        if hits > count {
            best = Some((n, b));
            count = hits;
        }
    }
    best
}
type Key = [i32; 3];
const N: i32 = 16;
fn split(p: Key) -> (Key, usize) {
    let [x, y, z] = p.map(|i| i.rem_euclid(N) as usize);
    (p.map(|i| i.div_euclid(N)), x + 16 * y + 256 * z)
}
fn pos(b: Key, i: usize) -> Key {
    AX.map(|d| b[d] * N + ((i >> (4 * d)) & 15) as i32)
}
#[derive(Default, Clone, Copy)]
struct Voxel {
    f: f32,
    w: f32,
    views: u16,
}
type Grid = BTreeMap<Key, Box<[Voxel]>>;
pub struct Field {
    pub mesh: Mesh,
    pub h: f64,
    pub support: Vec<u8>,
    pub frames: usize,
    pub plane: bool,
}

pub fn fuse(m: &Manifest, dir: &Path, cal: &Calibration, stop: &CancellationToken) -> Result<Field> {
    let mut grid = Grid::new();
    let mut frames = 0;
    let mut h = 0.;
    let mut work = 0usize;
    let mut plane = false;
    let extent = mul(diff(m.bounds.max, m.bounds.min), cal.mm_per_m);
    let base = (0..8)
        .map(|i| {
            cal.mm(AX.map(|j| {
                if i & (1 << j) == 0 {
                    m.bounds.min[j]
                } else {
                    m.bounds.max[j]
                }
            }))[2]
        })
        .fold(f64::INFINITY, f64::min);
    for f in &m.keyframes {
        let (Some(d), Some(pose)) = (&f.depth, &f.camera_to_world) else {
            continue;
        };
        if f.tracking != "normal" || f.angular_speed_rad_s.is_some_and(|v| v > 1.5) {
            continue;
        }
        let k = &d.intrinsics;
        let data = std::fs::read(dir.join(&d.path))?;
        ensure!(data.len() == 2 * k.width * k.height, "Depth length");
        let raw = data
            .chunks_exact(2)
            .map(|p| {
                let v = u16::from_le_bytes([p[0], p[1]]);
                if v == u16::MAX {
                    0.
                } else {
                    v as f64 * d.unit_mm * cal.mm_per_m / 1000.
                }
            })
            .collect::<Vec<_>>();
        let w = if let Some(c) = &d.confidence {
            std::fs::read(dir.join(&c.path))?
                .into_iter()
                .map(|v| confidence(c.encoding == "arkit_012", v))
                .collect::<Vec<_>>()
        } else {
            vec![0.35; raw.len()]
        };
        ensure!(w.len() == raw.len(), "Confidence length");
        let fast = dir.join(format!("{}.filtered", d.path));
        let z = if fast.is_file() {
            let bytes = std::fs::read(fast)?;
            ensure!(bytes.len() == raw.len() * 8, "Invalid filter output");
            bytes
                .chunks_exact(8)
                .map(|p| f64::from_le_bytes(p.try_into().unwrap()))
                .collect()
        } else {
            bilateral(&raw, &w, k, stop)?
        };
        let r = rotation(pose.quaternion_xyzw);
        let mut view = View {
            k,
            z,
            w,
            eye: cal.mm(pose.translation_m),
            cam: transpose(cal.rotation.map(|row| apply(transpose(r), row))),
        };
        let mut valid = view.z.iter().copied().filter(|&x| x > 0.).collect::<Vec<_>>();
        let mid = valid.len() / 2;
        if mid == 0 {
            continue;
        }
        if frames == 0 {
            let median = *valid.select_nth_unstable_by(mid, f64::total_cmp).1;
            h = (median / k.fx.min(k.fy)).max(length(extent) / 512.).max(0.05);
        }
        frames += 1;
        let mu = 4. * h;
        let mut outside = vec![];
        if m.gravity.is_some() && m.mode != "area" {
            for i in (0..raw.len()).step_by((raw.len() / 4096).max(1)) {
                if view.z[i] > 0. {
                    let p = view.point(i);
                    if !m.bounds.contains(cal.world(p)) {
                        outside.push(p)
                    }
                }
            }
        }
        let table = support(&outside, base, h);
        plane |= table.is_some();
        // Delete only table pixels connected to the outer margin. A point raised
        // above the plane protects a small XY footprint, including its bottom face.
        if let Some((normal, b)) = table {
            let cell = |p: D| [(p[0] / (2. * h)).floor() as i32, (p[1] / (2. * h)).floor() as i32];
            let mut protected = BTreeSet::new();
            let mut pending = std::collections::VecDeque::new();
            let mut flat = vec![false; raw.len()];
            for i in 0..raw.len() {
                if view.z[i] <= 0. {
                    continue;
                }
                let p = view.point(i);
                let gap = product(normal, p) - b;
                if gap > 2. * h {
                    protected.insert(cell(p));
                }
                if gap.abs() < h {
                    flat[i] = true;
                    if !m.bounds.contains(cal.world(p)) {
                        pending.push_back(i);
                    }
                }
            }
            while let Some(i) = pending.pop_front() {
                if !flat[i] {
                    continue;
                }
                flat[i] = false;
                let [x, y] = cell(view.point(i));
                if (-1..=1).any(|dx| (-1..=1).any(|dy| protected.contains(&[x + dx, y + dy]))) {
                    continue;
                }
                view.w[i] = 0.;
                if i % k.width > 0 {
                    pending.push_back(i - 1)
                }
                if i % k.width + 1 < k.width {
                    pending.push_back(i + 1)
                }
                if i >= k.width {
                    pending.push_back(i - k.width)
                }
                if i + k.width < raw.len() {
                    pending.push_back(i + k.width)
                }
            }
        }
        let mut active = BTreeSet::new();
        for i in 0..raw.len() {
            if view.z[i] <= 0. {
                continue;
            }
            let p = view.point(i);
            let inside = m.bounds.contains(cal.world(p));
            if !inside && table.is_some_and(|(n, b)| (product(n, p) - b).abs() < h) {
                view.w[i] = 0.;
                continue;
            }
            if !inside && AX.iter().any(|&j| p[j].abs() > length(extent) * 0.5 + mu) {
                continue;
            }
            let low = p.map(|x| ((x / h - 5.) / 16.).floor() as i32);
            let high = p.map(|x| ((x / h + 5.) / 16.).floor() as i32);
            for z in low[2]..=high[2] {
                for y in low[1]..=high[1] {
                    for x in low[0]..=high[0] {
                        active.insert([x, y, z]);
                    }
                }
            }
            ensure!(active.len() <= 4096, "Reduce the scan bounds");
        }
        work += active.len() * 4096;
        ensure!(
            work <= 500_000_000,
            "Scan integration limit. Use fewer views or a smaller area."
        );
        for b in active {
            ensure!(!stop.is_cancelled(), "Cancelled");
            ensure!(grid.len() < 4096 || grid.contains_key(&b), "Scan memory limit");
            let block = grid
                .entry(b)
                .or_insert_with(|| vec![Voxel::default(); 4096].into_boxed_slice());
            for (i, v) in block.iter_mut().enumerate() {
                let p = pos(b, i).map(|x| x as f64 * h);
                if !m.bounds.contains(cal.world(p)) {
                    continue;
                }
                if let Some((f, w)) = view.sample(p, mu) {
                    let w = w as f32;
                    v.f = (v.w * v.f + w * f as f32) / (v.w + w);
                    v.w = (v.w + w).min(64.);
                    v.views += 1;
                }
            }
        }
    }
    ensure!(frames > 0, "No usable tracked exposures");
    let (mesh, support) = extract(&grid, h, stop)?;
    Ok(Field {
        mesh,
        h,
        support,
        frames,
        plane,
    })
}

fn extract(grid: &Grid, h: f64, stop: &CancellationToken) -> Result<(Mesh, Vec<u8>)> {
    let mut m = Mesh::default();
    let mut support = vec![];
    let mut cache = HashMap::new();
    for (&b, block) in grid {
        ensure!(!stop.is_cancelled(), "Cancelled");
        'cells: for (i, first) in block.iter().enumerate() {
            if first.w == 0. {
                continue;
            }
            let p = pos(b, i);
            let corners: [Key; 8] = std::array::from_fn(|k| AX.map(|j| p[j] + ((k >> j) & 1) as i32));
            let mut values = [0f32; 8];
            let mut views = u16::MAX;
            for (j, &key) in corners.iter().enumerate() {
                let (n, idx) = split(key);
                let v = if n == b {
                    block[idx]
                } else if let Some(a) = grid.get(&n) {
                    a[idx]
                } else {
                    continue 'cells;
                };
                if v.w == 0. {
                    continue 'cells;
                }
                values[j] = v.f;
                views = views.min(v.views);
            }
            if values.iter().all(|&x| x >= 0.) || values.iter().all(|&x| x < 0.) {
                continue;
            }
            for (a, c) in [(1, 3), (3, 2), (2, 6), (6, 4), (4, 5), (5, 1)] {
                let mut t = [0, a, c, 7];
                t.sort_unstable_by_key(|&i| values[i] >= 0.);
                let count = t.iter().take_while(|&&j| values[j] < 0.).count();
                if count == 0 || count == 4 {
                    continue;
                }
                let mut edge = |i: usize, j: usize| -> u32 {
                    let (x, y) = (t[i], t[j]);
                    let (u, v) = (corners[x], corners[y]);
                    let key = if values[y] == 0. {
                        (v, v)
                    } else if u < v {
                        (u, v)
                    } else {
                        (v, u)
                    };
                    *cache.entry(key).or_insert_with(|| {
                        let f = values[x] as f64 / (values[x] as f64 - values[y] as f64);
                        m.v.push(AX.map(|l| ((u[l] as f64 + (v[l] - u[l]) as f64 * f) * h) as f32));
                        m.v.len() as u32 - 1
                    })
                };
                let tris = match count {
                    1 => [[edge(0, 1), edge(0, 2), edge(0, 3)], [0; 3]],
                    2 => [
                        [edge(0, 2), edge(0, 3), edge(1, 3)],
                        [edge(0, 2), edge(1, 3), edge(1, 2)],
                    ],
                    _ => [[edge(0, 3), edge(1, 3), edge(2, 3)], [0; 3]],
                };
                let toward = AX.map(|j| (corners[t[3]][j] - corners[t[0]][j]) as f32);
                for mut tri in tris {
                    if m.area(&tri) <= 1e-10 {
                        continue;
                    }
                    if dot(m.normal(&tri), toward) < 0. {
                        tri.swap(1, 2)
                    }
                    m.t.push(tri);
                    support.push(views.min(255) as u8);
                    ensure!(m.t.len() <= 1_000_000, "Surface limit. Reduce the scan bounds");
                }
            }
        }
    }
    m.t.first()
        .context("No supported zero crossing. Check poses, scale and crop.")?;
    Ok((m, support))
}
