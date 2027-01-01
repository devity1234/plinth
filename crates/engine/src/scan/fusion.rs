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
fn discontinuity_filter(
    raw: &[f64],
    weights: &mut [f64],
    k: &Intrinsics,
    has_conf: bool,
    stop: &CancellationToken,
) -> Result<Vec<f64>> {
    let w = k.width;
    let h = k.height;
    let mut pass1 = vec![0.; raw.len()];
    for (i, &z) in raw.iter().enumerate() {
        if i % 8192 == 0 {
            ensure!(!stop.is_cancelled(), "Cancelled");
        }
        if z <= 0. || weights[i] <= 0. {
            weights[i] = 0.;
            continue;
        }
        if has_conf && weights[i] < 0.12 {
            weights[i] = 0.;
            continue;
        }
        let (x, y) = (i % w, i / w);
        let thresh = (0.035 * z).max(15.0);
        let low_conf = has_conf && weights[i] < 0.26;
        let mut behind_jumps = 0usize;
        let mut front_jumps = 0usize;
        let mut consistent = 0usize;
        // 4-neighbor jump detection (kills flying edge pixels)
        let mut check4 = |j: usize| {
            let zn = raw[j];
            if zn > 0. {
                let diff_z = z - zn;
                if diff_z > thresh {
                    behind_jumps += 1;
                } else if -diff_z > thresh {
                    front_jumps += 1;
                } else if weights[j] > 0. {
                    consistent += 1;
                }
            }
        };
        if x > 0 {
            check4(i - 1);
        }
        if x + 1 < w {
            check4(i + 1);
        }
        if y > 0 {
            check4(i - w);
        }
        if y + 1 < h {
            check4(i + w);
        }
        // Include diagonal neighbors for consistent-neighbor count so random dropouts on
        // steep grazing bore walls never cascade into Swiss-cheese holes.
        if consistent < 2 {
            for dy in [-1isize, 1] {
                for dx in [-1isize, 1] {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx >= 0 && nx < w as isize && ny >= 0 && ny < h as isize {
                        let j = nx as usize + ny as usize * w;
                        if raw[j] > 0. && weights[j] > 0. && (z - raw[j]).abs() <= thresh {
                            consistent += 1;
                        }
                    }
                }
            }
        }
        let reject = behind_jumps > 0
            || front_jumps >= 2
            || (low_conf && front_jumps > 0)
            || consistent < 2;
        if !reject {
            pass1[i] = z;
        }
    }
    // Second speck pass (8-neighborhood): remove isolated specks with < 2 valid consistent neighbors.
    let mut out = vec![0.; raw.len()];
    for (i, &z) in pass1.iter().enumerate() {
        if z <= 0. {
            weights[i] = 0.;
            continue;
        }
        let (x, y) = (i % w, i / w);
        let thresh = (0.035 * z).max(15.0);
        let mut consistent = 0usize;
        for dy in -1isize..=1 {
            for dx in -1isize..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nx = x as isize + dx;
                let ny = y as isize + dy;
                if nx >= 0 && nx < w as isize && ny >= 0 && ny < h as isize {
                    let j = nx as usize + ny as usize * w;
                    if pass1[j] > 0. && (z - pass1[j]).abs() <= thresh {
                        consistent += 1;
                    }
                }
            }
        }
        if consistent >= 2 {
            out[i] = z;
        } else {
            weights[i] = 0.;
        }
    }
    Ok(out)
}

fn bilateral_masked(
    raw: &[f64],
    weights: &mut [f64],
    kind: &[u8],
    k: &Intrinsics,
    stop: &CancellationToken,
) -> Result<Vec<f64>> {
    let mut out = vec![0.; raw.len()];
    let w = k.width;
    for (i, &z) in raw.iter().enumerate() {
        if i % 8192 == 0 {
            ensure!(!stop.is_cancelled(), "Cancelled")
        }
        let ki = kind[i];
        if z <= 0. || weights[i] <= 0. || ki == 0 {
            continue;
        }
        let (x, y) = (i % w, i / w);
        // Compute 3x3 same-class median as robust reference to kill 3-sigma spikes in the
        // 7-15 mm dead zone between bilateral range sigma and discontinuity jump threshold.
        let mut win3 = [0.0f64; 9];
        let mut n3 = 0usize;
        let jump_tol = (0.035 * z).max(15.0);
        for v in y.saturating_sub(1)..=(y + 1).min(k.height - 1) {
            for u in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                let j = u + v * w;
                if kind[j] == ki && raw[j] > 0. && weights[j] > 0. && (raw[j] - z).abs() <= jump_tol {
                    win3[n3] = raw[j];
                    n3 += 1;
                }
            }
        }
        if n3 < 3 {
            weights[i] = 0.;
            continue;
        }
        win3[..n3].sort_unstable_by(f64::total_cmp);
        let z_ref = win3[n3 / 2];
        let sigma = (z_ref * 0.0075).max(0.5);
        // Reject strong isolated noise spikes that deviate from their 3x3 median by > 2.5 sigma.
        if (z - z_ref).abs() > 2.5 * sigma {
            weights[i] = 0.;
            continue;
        }
        let (mut total, mut mass) = (0., 0.);
        let mut nb_count = 0usize;
        for v in y.saturating_sub(2)..=(y + 2).min(k.height - 1) {
            for u in x.saturating_sub(2)..=(x + 2).min(w - 1) {
                let j = u + v * w;
                if kind[j] != ki || raw[j] <= 0. || weights[j] <= 0. {
                    continue;
                }
                let dz = (raw[j] - z_ref) / sigma;
                if dz.abs() > 3. {
                    continue;
                }
                if j != i {
                    nb_count += 1;
                }
                let d = x.abs_diff(u).pow(2) + y.abs_diff(v).pow(2);
                let a = weights[j] * (-0.5 * (dz * dz + d as f64 / 2.25)).exp();
                total += a * raw[j];
                mass += a;
            }
        }
        if mass > 0. && nb_count >= 2 {
            out[i] = total / mass;
        } else {
            weights[i] = 0.;
        }
    }
    Ok(out)
}

struct View<'a> {
    k: &'a Intrinsics,
    z: Vec<f64>,
    w: Vec<f64>,
    /// 0 = invalid, 1 = object surface, 2 = table / background (free-space carving only)
    kind: Vec<u8>,
    /// Surface incidence cosine |dot(normal, ray_dir)| in [0.20, 1.0] to convert projective
    /// ray delta into true perpendicular signed distance (prevents grazing bore/cavity holes).
    cos_inc: Vec<f64>,
    /// True when pixel and its 4-neighbors are valid & continuous (safe for free-space carving)
    safe_carve: Vec<bool>,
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
    /// Returns `Some((tsdf, weight, is_free_space_carve))`.
    fn sample(&self, p: D, mu: f64, mu_neg: f64, carve_margin: f64) -> Option<(f64, f64, bool)> {
        let [x, y, z] = apply(self.cam, diff(p, self.eye));
        if z <= 0. {
            return None;
        }
        let k = self.k;
        let uf = x * k.fx / z + k.cx;
        let vf = y * k.fy / z + k.cy;
        if uf < -0.5 || vf < -0.5 || uf >= k.width as f64 - 0.5 || vf >= k.height as f64 - 0.5 {
            return None;
        }
        let u_near = uf.round().clamp(0., (k.width - 1) as f64) as usize;
        let v_near = vf.round().clamp(0., (k.height - 1) as f64) as usize;
        let i_near = u_near + v_near * k.width;
        let kd = self.kind[i_near];
        if kd == 0 {
            return None;
        }

        let (mut z_val, mut w_val, mut c_inc) = (self.z[i_near], self.w[i_near], self.cos_inc[i_near]);
        if kd == 1 && uf >= 0. && vf >= 0. && uf < (k.width - 1) as f64 && vf < (k.height - 1) as f64 {
            let (u0, v0) = (uf.floor() as usize, vf.floor() as usize);
            let i00 = u0 + v0 * k.width;
            let i10 = i00 + 1;
            let i01 = i00 + k.width;
            let i11 = i01 + 1;
            if self.kind[i00] == 1 && self.kind[i10] == 1 && self.kind[i01] == 1 && self.kind[i11] == 1 {
                let zs = [self.z[i00], self.z[i10], self.z[i01], self.z[i11]];
                let ws = [self.w[i00], self.w[i10], self.w[i01], self.w[i11]];
                let cs = [
                    self.cos_inc[i00],
                    self.cos_inc[i10],
                    self.cos_inc[i01],
                    self.cos_inc[i11],
                ];
                let z_min = zs.into_iter().fold(f64::INFINITY, f64::min);
                let z_max = zs.into_iter().fold(f64::NEG_INFINITY, f64::max);
                if z_min > 0. && z_max - z_min <= (0.025 * z_min).max(10.0) {
                    let tx = uf - u0 as f64;
                    let ty = vf - v0 as f64;
                    z_val = (1. - ty) * ((1. - tx) * zs[0] + tx * zs[1])
                        + ty * ((1. - tx) * zs[2] + tx * zs[3]);
                    w_val = (1. - ty) * ((1. - tx) * ws[0] + tx * ws[1])
                        + ty * ((1. - tx) * ws[2] + tx * ws[3]);
                    c_inc = (1. - ty) * ((1. - tx) * cs[0] + tx * cs[1])
                        + ty * ((1. - tx) * cs[2] + tx * cs[3]);
                }
            }
        }
        if z_val <= 0. || w_val <= 0. {
            return None;
        }
        let delta_ray = z_val - z;
        let cos_ray = z / (x * x + y * y + z * z).sqrt();
        if kd == 2 {
            // Table or background pixel: NEVER write a surface, only carve free space strictly in front.
            // Unbiased silhouette carving kills the outward jitter bloat around all object edges.
            if delta_ray > carve_margin {
                let cw = if self.safe_carve[i_near] { 0.35 } else { 0.22 };
                return Some((1.0, cw * w_val * cos_ray, true));
            }
            return None;
        }
        // Convert projective ray delta to perpendicular signed distance for grazing bore/cavity walls.
        let delta = delta_ray * c_inc;
        if delta < -mu_neg {
            return None;
        }
        if delta > mu * 1.5 {
            if self.safe_carve[i_near] && delta_ray > carve_margin * 1.5 {
                return Some((1.0, 0.12 * w_val * cos_ray, true));
            }
            return None;
        }
        // Weight strongly by incidence cosine so front-facing views dominate over noisy grazing views.
        Some(((delta / mu).min(1.), w_val * cos_ray * c_inc * c_inc.sqrt(), false))
    }
}

fn solve_3x3(mut a: [[f64; 4]; 3]) -> Option<[f64; 3]> {
    for i in 0..3 {
        let k = (i..3).max_by(|&p, &q| a[p][i].abs().total_cmp(&a[q][i].abs()))?;
        a.swap(i, k);
        let pivot = a[i][i];
        if pivot.abs() < 1e-12 {
            return None;
        }
        for v in &mut a[i] {
            *v /= pivot;
        }
        for j in 0..3 {
            if j != i {
                let f = a[j][i];
                for l in i..=3 {
                    a[j][l] -= f * a[i][l];
                }
            }
        }
    }
    Some([a[0][3], a[1][3], a[2][3]])
}

fn refit_horizontal_plane(points: &[D], init: (D, f64), tol: f64) -> Option<(D, f64)> {
    let mut mat = [[0.0f64; 4]; 3];
    let mut count = 0usize;
    for &p in points {
        if (product(init.0, p) - init.1).abs() <= tol {
            let row = [p[0], p[1], 1.0, p[2]];
            for i in 0..3 {
                for j in 0..4 {
                    mat[i][j] += row[i] * row[j];
                }
            }
            count += 1;
        }
    }
    if count < 24 {
        return Some(init);
    }
    let [a, c, d] = solve_3x3(mat)?;
    let n = unit([-a, -c, 1.0]);
    let b = d * n[2];
    (n[2] >= 0.9902).then_some((n, b))
}

/// Detect a broad, near-horizontal supporting table plane (normal within 8° of +Z)
/// considering points outside bounds AND points in the lower band near `base` inside
/// loose bounds, while verifying the plane supports an elevated object and extends
/// wider than the object's elevated footprint.
fn support(inside: &[D], outside: &[D], base: f64) -> Option<(D, f64)> {
    if inside.len() < 24 {
        return None;
    }
    let mut zs: Vec<f64> = inside.iter().map(|p| p[2]).collect();
    zs.sort_unstable_by(f64::total_cmp);
    let z_lo = zs[zs.len() / 50];
    let z_hi = zs[(zs.len() * 98 / 100).min(zs.len() - 1)];
    let low_band_top = z_lo + ((z_hi - z_lo) * 0.45).clamp(15.0, 80.0);

    let mut candidates = Vec::new();
    for &p in inside {
        if p[2] <= low_band_top {
            candidates.push(p);
        }
    }
    let out_z_lo = base.min(z_lo) - 120.0;
    let out_z_hi = z_lo + 60.0;
    for &p in outside {
        if p[2] >= out_z_lo && p[2] <= out_z_hi && p[0].hypot(p[1]) <= 1500.0 {
            candidates.push(p);
        }
    }
    if candidates.len() < 48 {
        return None;
    }
    // Downsample RANSAC pool if very large for fast deterministic fitting.
    let stride = (candidates.len() / 6000).max(1);
    let pool: Vec<D> = candidates.iter().step_by(stride).copied().collect();
    let in_stride = (inside.len() / 4000).max(1);
    let in_sample: Vec<D> = inside.iter().step_by(in_stride).copied().collect();

    let mut seed = 4837u32;
    let mut pick = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        pool[seed as usize % pool.len()]
    };
    let tol = 4.0;
    let mut best: Option<(D, f64)> = None;
    let mut best_hits = 48usize;
    for _ in 0..320 {
        let a = pick();
        let b_pt = pick();
        let c_pt = pick();
        let n = outer(diff(b_pt, a), diff(c_pt, a));
        if length(n) < 400.0 {
            continue;
        }
        let n = mul(unit(n), if n[2] < 0. { -1. } else { 1. });
        // Within 8° of gravity +Z (cos 8° ≈ 0.99027).
        if n[2] < 0.9902 {
            continue;
        }
        let b = product(n, a);
        // Must sit underneath the object (few inside points significantly below the plane).
        let mut below = 0usize;
        let mut above = 0usize;
        for &p in &in_sample {
            let g = product(n, p) - b;
            if g < -6.0 {
                below += 1;
            } else if g > 3.5 {
                above += 1;
            }
        }
        if above < 16 || below * 100 > in_sample.len() * 8 {
            continue;
        }
        let hits = pool.iter().filter(|&&p| (product(n, p) - b).abs() <= tol).count();
        if hits > best_hits {
            best_hits = hits;
            best = Some((n, b));
        }
    }
    let (n, b) = refit_horizontal_plane(&candidates, best?, tol)?;

    // Verify supporting property and broadness vs elevated object footprint.
    let mut elev = Vec::new();
    let mut below = 0usize;
    let mut inliers = Vec::new();
    for &p in inside {
        let g = product(n, p) - b;
        if g < -6.0 {
            below += 1;
        } else if g > 3.5 {
            elev.push(p);
        } else if g.abs() <= tol {
            inliers.push(p);
        }
    }
    for &p in outside {
        if (product(n, p) - b).abs() <= tol && p[0].hypot(p[1]) <= 1500.0 {
            inliers.push(p);
        }
    }
    if elev.len() < 24 || inliers.len() < 64 || below * 100 > inside.len() * 8 {
        return None;
    }
    // Robust XY bounds of elevated points (2nd..98th percentile).
    let mut ex: Vec<f64> = elev.iter().map(|p| p[0]).collect();
    let mut ey: Vec<f64> = elev.iter().map(|p| p[1]).collect();
    ex.sort_unstable_by(f64::total_cmp);
    ey.sort_unstable_by(f64::total_cmp);
    let lo_idx = ex.len() / 50;
    let hi_idx = (ex.len() * 98 / 100).min(ex.len() - 1);
    let (ex_min, ex_max) = (ex[lo_idx], ex[hi_idx]);
    let (ey_min, ey_max) = (ey[lo_idx], ey[hi_idx]);

    let (mut px_min, mut px_max) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut py_min, mut py_max) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut outside_elev = 0usize;
    for &p in &inliers {
        px_min = px_min.min(p[0]);
        px_max = px_max.max(p[0]);
        py_min = py_min.min(p[1]);
        py_max = py_max.max(p[1]);
        if p[0] < ex_min - 5.0 || p[0] > ex_max + 5.0 || p[1] < ey_min - 5.0 || p[1] > ey_max + 5.0 {
            outside_elev += 1;
        }
    }
    let wider = (px_max - px_min) > (ex_max - ex_min) + 20.0 || (py_max - py_min) > (ey_max - ey_min) + 20.0;
    if !wider || outside_elev < 32 {
        return None;
    }
    Some((n, b))
}

/// Isolate the primary elevated target object inside (possibly loose) bounds via 2D XY clustering.
fn object_roi(
    inside_with_z: &[(D, f64)],
    table: Option<(D, f64)>,
    m: &Manifest,
    cal: &Calibration,
) -> (D, D, Vec<f64>) {
    let mut bounds_lo = [f64::INFINITY; 3];
    let mut bounds_hi = [f64::NEG_INFINITY; 3];
    for i in 0..8 {
        let c = cal.mm(AX.map(|j| if i & (1 << j) == 0 { m.bounds.min[j] } else { m.bounds.max[j] }));
        for j in AX {
            bounds_lo[j] = bounds_lo[j].min(c[j]);
            bounds_hi[j] = bounds_hi[j].max(c[j]);
        }
    }
    let Some((n, b)) = table else {
        let depths: Vec<f64> = inside_with_z.iter().map(|&(_, z)| z).collect();
        return (bounds_lo, bounds_hi, depths);
    };
    // Measure actual noise sigma of table inliers so desk spikes never bridge clusters.
    let mut inlier_abs: Vec<f64> = inside_with_z
        .iter()
        .map(|&(p, _)| (product(n, p) - b).abs())
        .filter(|&g| g <= 4.5)
        .collect();
    let sigma_table = if inlier_abs.len() >= 20 {
        let mid = inlier_abs.len() / 2;
        (*inlier_abs.select_nth_unstable_by(mid, f64::total_cmp).1 * 1.4826).clamp(0.4, 2.5)
    } else {
        1.2
    };
    let elev_thresh = (3.8 * sigma_table).clamp(4.2, 6.5);
    let elev: Vec<(D, f64)> = inside_with_z
        .iter()
        .copied()
        .filter(|&(p, _)| product(n, p) - b > elev_thresh)
        .collect();
    if elev.len() < 16 {
        let depths: Vec<f64> = inside_with_z.iter().map(|&(_, z)| z).collect();
        return (bounds_lo, bounds_hi, depths);
    }

    // 2D XY grid connected components at 10 mm cell size; require >= min_cell_pts per cell
    // so stray noisy desk pixels never bridge separate objects / clutter blocks.
    let cell_mm = 10.0;
    let mut grid_cells: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (idx, &(p, _)) in elev.iter().enumerate() {
        let key = ((p[0] / cell_mm).floor() as i32, (p[1] / cell_mm).floor() as i32);
        grid_cells.entry(key).or_default().push(idx);
    }
    let min_cell_pts = if elev.len() >= 600 { 3usize } else if elev.len() >= 150 { 2 } else { 1 };
    let dense_cells: HashMap<(i32, i32), Vec<usize>> = grid_cells
        .into_iter()
        .filter(|(_, list)| list.len() >= min_cell_pts)
        .collect();
    let active_cells = if dense_cells.is_empty() {
        let mut fallback: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (idx, &(p, _)) in elev.iter().enumerate() {
            let key = ((p[0] / cell_mm).floor() as i32, (p[1] / cell_mm).floor() as i32);
            fallback.entry(key).or_default().push(idx);
        }
        fallback
    } else {
        dense_cells
    };
    let mut visited: BTreeSet<(i32, i32)> = BTreeSet::new();
    let mut clusters: Vec<Vec<usize>> = Vec::new();
    let keys: Vec<(i32, i32)> = active_cells.keys().copied().collect();
    for start in keys {
        if !visited.insert(start) {
            continue;
        }
        let mut queue = std::collections::VecDeque::from([start]);
        let mut members = Vec::new();
        while let Some((cx, cy)) = queue.pop_front() {
            if let Some(list) = active_cells.get(&(cx, cy)) {
                members.extend(list.iter().copied());
            }
            for dx in -1..=1 {
                for dy in -1..=1 {
                    let nb = (cx + dx, cy + dy);
                    if active_cells.contains_key(&nb) && visited.insert(nb) {
                        queue.push_back(nb);
                    }
                }
            }
        }
        clusters.push(members);
    }
    let max_size = clusters.iter().map(Vec::len).max().unwrap_or(0);
    let anchors_cal: Vec<D> = m
        .caliper
        .as_ref()
        .map_or(vec![], |c| vec![cal.mm(c.point_a), cal.mm(c.point_b)]);
    let best_cluster = clusters
        .into_iter()
        .filter(|c| c.len() >= (max_size / 8).max(12))
        .min_by(|a, b_c| {
            let score = |cl: &[usize]| -> f64 {
                let (mut sx, mut sy) = (0., 0.);
                let (mut x0, mut x1, mut y0, mut y1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
                for &i in cl {
                    let p = elev[i].0;
                    sx += p[0];
                    sy += p[1];
                    x0 = x0.min(p[0]);
                    x1 = x1.max(p[0]);
                    y0 = y0.min(p[1]);
                    y1 = y1.max(p[1]);
                }
                if !anchors_cal.is_empty()
                    && anchors_cal
                        .iter()
                        .any(|a| a[0] >= x0 - 15. && a[0] <= x1 + 15. && a[1] >= y0 - 15. && a[1] <= y1 + 15.)
                {
                    return -1e9 - cl.len() as f64;
                }
                let (cx, cy) = (sx / cl.len() as f64, sy / cl.len() as f64);
                // Distance from bounds center (0, 0), giving strong preference to clusters containing (0, 0).
                let dx = if 0. < x0 { x0 } else if 0. > x1 { -x1 } else { 0. };
                let dy = if 0. < y0 { y0 } else if 0. > y1 { -y1 } else { 0. };
                dx.hypot(dy) * 10.0 + cx.hypot(cy)
            };
            score(a).total_cmp(&score(b_c))
        })
        .unwrap_or_else(|| (0..elev.len()).collect());

    let mut xs: Vec<f64> = best_cluster.iter().map(|&i| elev[i].0[0]).collect();
    let mut ys: Vec<f64> = best_cluster.iter().map(|&i| elev[i].0[1]).collect();
    let mut zs: Vec<f64> = best_cluster.iter().map(|&i| elev[i].0[2]).collect();
    xs.sort_unstable_by(f64::total_cmp);
    ys.sort_unstable_by(f64::total_cmp);
    zs.sort_unstable_by(f64::total_cmp);
    let n_pts = xs.len();
    let lo_i = (n_pts / 200).min(n_pts - 1);
    let hi_i = (n_pts - 1).saturating_sub(n_pts / 200);
    let obj_lo = [xs[lo_i], ys[lo_i], b];
    let obj_hi = [xs[hi_i], ys[hi_i], zs[hi_i]];
    let obj_diag = length(diff(obj_hi, obj_lo));
    let pad_xy = (obj_diag * 0.08).clamp(12.0, 22.0);
    let pad_z = (obj_diag * 0.08).clamp(10.0, 22.0);
    let roi_lo = [
        (obj_lo[0] - pad_xy).max(bounds_lo[0]),
        (obj_lo[1] - pad_xy).max(bounds_lo[1]),
        (b - 3.0).max(bounds_lo[2]),
    ];
    let roi_hi = [
        (obj_hi[0] + pad_xy).min(bounds_hi[0]),
        (obj_hi[1] + pad_xy).min(bounds_hi[1]),
        (obj_hi[2] + pad_z).min(bounds_hi[2]),
    ];
    let depths: Vec<f64> = best_cluster.iter().map(|&i| elev[i].1).collect();
    (roi_lo, roi_hi, depths)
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

fn load_raw_frame(d: &Depth, dir: &Path, cal: &Calibration) -> Result<(Vec<f64>, Vec<f64>, bool)> {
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
    let has_conf = d.confidence.is_some();
    let w = if let Some(c) = &d.confidence {
        std::fs::read(dir.join(&c.path))?
            .into_iter()
            .map(|v| confidence(c.encoding == "arkit_012", v))
            .collect::<Vec<_>>()
    } else {
        vec![0.35; raw.len()]
    };
    ensure!(w.len() == raw.len(), "Confidence length");
    Ok((raw, w, has_conf))
}

/// Zero-bias symmetric-pair TSDF scalar smoothing for multi-view noisy scans.
/// Only averages opposite neighbor pairs `(p - d, p + d)` when both exist, so
/// linear SDF planes and thin walls suffer zero shrinkage or boundary drift.
fn smooth_tsdf(grid: &mut Grid, frames: usize) {
    if frames < 6 {
        return;
    }
    let min_w = 0.08f32;
    let get = |grid: &Grid, key: Key| -> Option<Voxel> {
        let (bk, idx) = split(key);
        let v = grid.get(&bk)?[idx];
        (v.w >= min_w).then_some(v)
    };
    let axes = [[1, 0, 0], [0, 1, 0], [0, 0, 1]];
    for _pass in 0..2 {
        let mut updates: Vec<(Key, usize, f32)> = Vec::new();
        for (&bk, block) in grid.iter() {
            for (idx, &v) in block.iter().enumerate() {
                if v.w < min_w {
                    continue;
                }
                let p = pos(bk, idx);
                let mut sum = v.f * 0.52;
                let mut mass = 0.52f32;
                for d in axes {
                    let pm = [p[0] - d[0], p[1] - d[1], p[2] - d[2]];
                    let pp = [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
                    if let (Some(a), Some(b)) = (get(grid, pm), get(grid, pp)) {
                        // Skip smoothing across opposite-side thin-wall reversals (second derivative spike).
                        let avg_pair = 0.5 * (a.f + b.f);
                        if (avg_pair - v.f).abs() <= 0.35 {
                            sum += 0.16 * avg_pair;
                            mass += 0.16;
                        }
                    }
                }
                updates.push((bk, idx, sum / mass));
            }
        }
        for (bk, idx, f_new) in updates {
            if let Some(block) = grid.get_mut(&bk) {
                block[idx].f = f_new;
            }
        }
    }
}

fn extend_to_table(grid: &mut Grid, h: f64, frames: usize, normal: D, b_plane: f64, table_cut: f64) {
    let min_w: f32 = if frames >= 6 { 0.08 } else if frames >= 3 { 0.05 } else { 0.01 };
    let min_views: u16 = if frames >= 6 { 2 } else { 1 };
    let cut_layers = ((table_cut / h).ceil() as i32 + 1).clamp(2, 4);
    let max_layers = cut_layers + 3;
    // Gather all XY columns present near the bottom of the grid.
    let mut columns: HashMap<(i32, i32), Vec<(i32, Voxel)>> = HashMap::new();
    let mut to_clear: Vec<Key> = Vec::new();
    for (&bk, block) in grid.iter() {
        for (idx, &v) in block.iter().enumerate() {
            if v.w <= 0. {
                continue;
            }
            let p_key = pos(bk, idx);
            let p = p_key.map(|x| x as f64 * h);
            let gap = product(normal, p) - b_plane;
            if gap < -0.5 * h {
                to_clear.push(p_key);
            } else if gap <= (max_layers as f64 + 1.5) * h {
                columns.entry((p_key[0], p_key[1])).or_default().push((p_key[2], v));
            }
        }
    }
    for key in to_clear {
        let (bk, idx) = split(key);
        if let Some(block) = grid.get_mut(&bk) {
            block[idx] = Voxel::default();
        }
    }
    let mut updates: Vec<(Key, Voxel)> = Vec::new();
    for ((ix, iy), mut col) in columns {
        let z_table_mm = (b_plane - normal[0] * (ix as f64 * h) - normal[1] * (iy as f64 * h)) / normal[2];
        let iz_table = (z_table_mm / h).round() as i32;
        col.sort_unstable_by_key(|&(iz, _)| iz);
        // Clear any voxels strictly below iz_table so the bottom rim terminates cleanly on iz_table.
        for &(iz, _) in &col {
            if iz < iz_table {
                updates.push(([ix, iy, iz], Voxel::default()));
            }
        }
        // Extrude the lowest clean wall voxel above `table_cut` straight down to `iz_table`.
        let src = col.iter().copied().find(|&(iz, v)| {
            iz >= iz_table + cut_layers && iz <= iz_table + max_layers && v.w >= min_w && v.views >= min_views
        });
        if let Some((iz_src, v_src)) = src {
            for iz in iz_table..iz_src {
                updates.push(([ix, iy, iz], v_src));
            }
        }
    }
    for (key, v) in updates {
        let (bk, idx) = split(key);
        if let Some(block) = grid.get_mut(&bk) {
            block[idx] = v;
        } else if v.w > 0. && grid.len() < 4096 {
            let block = grid
                .entry(bk)
                .or_insert_with(|| vec![Voxel::default(); 4096].into_boxed_slice());
            block[idx] = v;
        }
    }
}

pub fn fuse(m: &Manifest, dir: &Path, cal: &Calibration, stop: &CancellationToken) -> Result<Field> {
    let usable: Vec<(&Frame, &Depth, &Pose)> = m
        .keyframes
        .iter()
        .filter_map(|f| {
            let (Some(d), Some(pose)) = (&f.depth, &f.camera_to_world) else {
                return None;
            };
            if f.tracking != "normal" || f.angular_speed_rad_s.is_some_and(|v| v > 1.5) {
                return None;
            }
            Some((f, d, pose))
        })
        .collect();
    ensure!(!usable.is_empty(), "No usable tracked exposures");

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

    // Pass 1: Subsample clean points across frames for global table-plane detection,
    // tight object ROI isolation, and adaptive fine voxel sizing.
    let mut inside_pts_z: Vec<(D, f64)> = Vec::new();
    let mut outside_pts: Vec<D> = Vec::new();
    let mut all_valid_z: Vec<f64> = Vec::new();
    let mut min_focal = f64::INFINITY;
    let frame_stride = (usable.len() / 48).max(1);
    for &(_, d, pose) in usable.iter().step_by(frame_stride) {
        ensure!(!stop.is_cancelled(), "Cancelled");
        let k = &d.intrinsics;
        min_focal = min_focal.min(k.fx.min(k.fy));
        let (raw, w, has_conf) = load_raw_frame(d, dir, cal)?;
        let r = rotation(pose.quaternion_xyzw);
        let eye = cal.mm(pose.translation_m);
        let cam = transpose(cal.rotation.map(|row| apply(transpose(r), row)));
        let cam_t = transpose(cam);
        let px_stride = (raw.len() / 2048).max(1);
        for i in (0..raw.len()).step_by(px_stride) {
            let z = raw[i];
            if z <= 0. || w[i] <= 0. || (has_conf && w[i] < 0.25) {
                continue;
            }
            let (x, y) = (i % k.width, i / k.width);
            let thresh = (0.035 * z).max(15.0);
            let mut jump = false;
            let mut vals = [0.0f64; 5];
            let mut nv = 1usize;
            vals[0] = z;
            for j in [
                (x > 0).then(|| i - 1),
                (x + 1 < k.width).then(|| i + 1),
                (y > 0).then(|| i - k.width),
                (y + 1 < k.height).then(|| i + k.width),
            ]
            .into_iter()
            .flatten()
            {
                if raw[j] > 0. {
                    if (z - raw[j]).abs() > thresh {
                        jump = true;
                        break;
                    } else if w[j] > 0. {
                        vals[nv] = raw[j];
                        nv += 1;
                    }
                }
            }
            if jump || nv < 3 {
                continue;
            }
            // 5-point cross median crushes raw depth noise before plane & ROI clustering.
            vals[..nv].sort_unstable_by(f64::total_cmp);
            let z_med = vals[nv / 2];
            all_valid_z.push(z_med);
            let ray = [
                (x as f64 - k.cx) / k.fx,
                (y as f64 - k.cy) / k.fy,
                1.,
            ];
            let p = plus(eye, apply(cam_t, mul(ray, z_med)));
            if m.bounds.contains(cal.world(p)) {
                inside_pts_z.push((p, z));
            } else {
                outside_pts.push(p);
            }
        }
    }
    ensure!(!all_valid_z.is_empty(), "No usable tracked exposures");

    let inside_only: Vec<D> = inside_pts_z.iter().map(|&(p, _)| p).collect();
    let table = if m.gravity.is_some() && m.mode != "area" {
        support(&inside_only, &outside_pts, base)
    } else {
        None
    };
    let plane = table.is_some();
    let (roi_lo, roi_hi, mut obj_depths) = object_roi(&inside_pts_z, table, m, cal);
    if obj_depths.is_empty() {
        obj_depths = all_valid_z;
    }
    let mid = obj_depths.len() / 2;
    let obj_median = *obj_depths.select_nth_unstable_by(mid, f64::total_cmp).1;
    let roi_extent = diff(roi_hi, roi_lo);
    let roi_diag = length(roi_extent).max(1.0);
    let multi_view = if usable.len() >= 8 { 0.58 } else { 1.0 };
    let mut h = (obj_median / min_focal * multi_view)
        .max(roi_diag / 185.)
        .max(if table.is_none() { length(extent) / 512. } else { 0. })
        .max(0.05);
    // Keep sparse surface block count comfortably below the 4096-block memory limit.
    let area = 2.0
        * (roi_extent[0] * roi_extent[1]
            + roi_extent[1] * roi_extent[2]
            + roi_extent[2] * roi_extent[0]);
    let est_shell_blocks = (area / (256.0 * h * h)) * 3.0;
    let est_vol_blocks = (roi_extent[0] / (16.0 * h)).ceil()
        * (roi_extent[1] / (16.0 * h)).ceil()
        * (roi_extent[2] / (16.0 * h)).ceil();
    if est_shell_blocks.min(est_vol_blocks) > 2200.0 {
        let scale = (est_shell_blocks.min(est_vol_blocks) / 2200.0).sqrt();
        h *= scale;
    }

    let mu = if usable.len() >= 8 { 2.6 * h } else { 4.0 * h };
    let mu_neg = if usable.len() >= 8 { 0.72 * mu } else { mu };
    let table_cut = (2.2 * h).max(2.4);
    let carve_margin = (2.5 * h).max(2.8);

    // Pass 2: Full discontinuity filter + class-separated bilateral filter + robust TSDF integration.
    let mut grid = Grid::new();
    let mut frames = 0usize;
    let mut work = 0usize;
    for &(_, d, pose) in &usable {
        let k = &d.intrinsics;
        let (raw, mut w, has_conf) = load_raw_frame(d, dir, cal)?;
        let r = rotation(pose.quaternion_xyzw);
        let eye = cal.mm(pose.translation_m);
        let cam = transpose(cal.rotation.map(|row| apply(transpose(r), row)));
        let cam_t = transpose(cam);

        let fast = dir.join(format!("{}.filtered", d.path));
        let (z, kind) = if fast.is_file() {
            let bytes = std::fs::read(fast)?;
            ensure!(bytes.len() == raw.len() * 8, "Invalid filter output");
            let z: Vec<f64> = bytes
                .chunks_exact(8)
                .map(|p| f64::from_le_bytes(p.try_into().unwrap()))
                .collect();
            let mut kind = vec![0u8; raw.len()];
            for i in 0..raw.len() {
                if z[i] > 0. && w[i] > 0. {
                    kind[i] = 1;
                }
            }
            (z, kind)
        } else {
            let clean_raw = discontinuity_filter(&raw, &mut w, k, has_conf, stop)?;
            let mut kind = vec![0u8; raw.len()];
            for i in 0..raw.len() {
                if clean_raw[i] > 0. && w[i] > 0. {
                    kind[i] = 1;
                }
            }
            // Classify table & outside-ROI pixels BEFORE bilateral filtering using 5-point cross
            // median depth so desk noise never bleeds into vertical walls or forms a bottom skirt!
            if let Some((normal, b)) = table {
                for py in 0..k.height {
                    for px in 0..k.width {
                        let i = px + py * k.width;
                        if kind[i] == 0 {
                            continue;
                        }
                        let zi = clean_raw[i];
                        let tol = (0.03 * zi).max(12.0);
                        let mut vals = [0.0f64; 5];
                        let mut nv = 1usize;
                        vals[0] = zi;
                        for j in [
                            (px > 0).then(|| i - 1),
                            (px + 1 < k.width).then(|| i + 1),
                            (py > 0).then(|| i - k.width),
                            (py + 1 < k.height).then(|| i + k.width),
                        ]
                        .into_iter()
                        .flatten()
                        {
                            let zn = clean_raw[j];
                            if zn > 0. && (zi - zn).abs() <= tol {
                                vals[nv] = zn;
                                nv += 1;
                            }
                        }
                        vals[..nv].sort_unstable_by(f64::total_cmp);
                        let z_med = vals[nv / 2];
                        let ray = [
                            (px as f64 - k.cx) / k.fx,
                            (py as f64 - k.cy) / k.fy,
                            1.,
                        ];
                        let p = plus(eye, apply(cam_t, mul(ray, z_med)));
                        let in_roi = AX.iter().all(|&j| p[j] >= roi_lo[j] && p[j] <= roi_hi[j]);
                        let gap = product(normal, p) - b;
                        if !in_roi || gap <= table_cut {
                            kind[i] = 2;
                        }
                    }
                }
            }
            let z = bilateral_masked(&clean_raw, &mut w, &kind, k, stop)?;
            (z, kind)
        };

        let mut kind = kind;
        let mut safe_carve = vec![false; raw.len()];
        let mut cos_inc = vec![1.0f64; raw.len()];
        let mut view = View {
            k,
            z,
            w,
            kind: std::mem::take(&mut kind),
            cos_inc: Vec::new(),
            safe_carve: Vec::new(),
            eye,
            cam,
        };
        if !view.z.iter().any(|&x| x > 0.) {
            continue;
        }
        frames += 1;
        if let Some((normal, b)) = table {
            for i in 0..raw.len() {
                if view.kind[i] == 1 && view.z[i] > 0. {
                    let p = view.point(i);
                    let in_roi = AX.iter().all(|&j| p[j] >= roi_lo[j] && p[j] <= roi_hi[j]);
                    let gap = product(normal, p) - b;
                    if !in_roi || gap <= table_cut {
                        view.kind[i] = 2;
                    }
                }
            }
        }
        // Estimate local surface incidence cosine |dot(normal, ray_dir)| in camera coordinates
        // (valid for multi-view scans; single-frame stays 1.0 unless tilted).
        if usable.len() >= 3 {
            let cam_pt = |px: usize, py: usize, zv: f64| -> D {
                [
                    (px as f64 - k.cx) / k.fx * zv,
                    (py as f64 - k.cy) / k.fy * zv,
                    zv,
                ]
            };
            for py in 0..k.height {
                for px in 0..k.width {
                    let i = px + py * k.width;
                    let zi = view.z[i];
                    if view.kind[i] != 1 || zi <= 0. {
                        continue;
                    }
                    let tol = (0.04 * zi).max(15.0);
                    let p0 = cam_pt(px, py, zi);
                    let dx = if px > 0
                        && px + 1 < k.width
                        && view.kind[i - 1] == 1
                        && view.kind[i + 1] == 1
                        && (view.z[i - 1] - zi).abs() <= tol
                        && (view.z[i + 1] - zi).abs() <= tol
                    {
                        Some(diff(cam_pt(px + 1, py, view.z[i + 1]), cam_pt(px - 1, py, view.z[i - 1])))
                    } else if px + 1 < k.width && view.kind[i + 1] == 1 && (view.z[i + 1] - zi).abs() <= tol {
                        Some(diff(cam_pt(px + 1, py, view.z[i + 1]), p0))
                    } else if px > 0 && view.kind[i - 1] == 1 && (view.z[i - 1] - zi).abs() <= tol {
                        Some(diff(p0, cam_pt(px - 1, py, view.z[i - 1])))
                    } else {
                        None
                    };
                    let dy = if py > 0
                        && py + 1 < k.height
                        && view.kind[i - k.width] == 1
                        && view.kind[i + k.width] == 1
                        && (view.z[i - k.width] - zi).abs() <= tol
                        && (view.z[i + k.width] - zi).abs() <= tol
                    {
                        Some(diff(
                            cam_pt(px, py + 1, view.z[i + k.width]),
                            cam_pt(px, py - 1, view.z[i - k.width]),
                        ))
                    } else if py + 1 < k.height
                        && view.kind[i + k.width] == 1
                        && (view.z[i + k.width] - zi).abs() <= tol
                    {
                        Some(diff(cam_pt(px, py + 1, view.z[i + k.width]), p0))
                    } else if py > 0
                        && view.kind[i - k.width] == 1
                        && (view.z[i - k.width] - zi).abs() <= tol
                    {
                        Some(diff(p0, cam_pt(px, py - 1, view.z[i - k.width])))
                    } else {
                        None
                    };
                    if let (Some(dx), Some(dy)) = (dx, dy) {
                        let n = outer(dx, dy);
                        let nl = length(n);
                        let pl = length(p0);
                        if nl > 1e-6 && pl > 1e-6 {
                            cos_inc[i] = (product(n, p0) / (nl * pl)).abs().clamp(0.32, 1.0);
                        }
                    }
                }
            }
        }
        view.cos_inc = cos_inc;
        // Erode safe free-space carving mask by 2 px from any depth jump or class boundary
        // so +/-0.25 deg handheld pose drift never carves into real thin walls or bore edges.
        let mut safe1 = vec![false; raw.len()];
        for py in 1..k.height.saturating_sub(1) {
            for px in 1..k.width.saturating_sub(1) {
                let i = px + py * k.width;
                let zi = view.z[i];
                let ki = view.kind[i];
                if zi <= 0. || view.w[i] <= 0. || ki == 0 {
                    continue;
                }
                let tol = (0.025 * zi).max(10.0);
                safe1[i] = [i - 1, i + 1, i - k.width, i + k.width]
                    .into_iter()
                    .all(|j| view.kind[j] == ki && view.z[j] > 0. && view.w[j] > 0. && (zi - view.z[j]).abs() <= tol);
            }
        }
        for py in 2..k.height.saturating_sub(2) {
            for px in 2..k.width.saturating_sub(2) {
                let i = px + py * k.width;
                safe_carve[i] = safe1[i]
                    && safe1[i - 1]
                    && safe1[i + 1]
                    && safe1[i - k.width]
                    && safe1[i + k.width];
            }
        }
        view.safe_carve = safe_carve;

        let mut active = BTreeSet::new();
        for i in 0..raw.len() {
            if view.kind[i] != 1 {
                continue;
            }
            let p = view.point(i);
            if AX.iter().any(|&j| p[j] < roi_lo[j] - mu || p[j] > roi_hi[j] + mu) {
                continue;
            }
            let inside = m.bounds.contains(cal.world(p));
            if !inside && AX.iter().any(|&j| p[j].abs() > length(extent) * 0.5 + mu) {
                continue;
            }
            let low = p.map(|x| ((x / h - 4.) / 16.).floor() as i32);
            let high = p.map(|x| ((x / h + 4.) / 16.).floor() as i32);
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
        for b_key in active {
            ensure!(!stop.is_cancelled(), "Cancelled");
            ensure!(grid.len() < 4096 || grid.contains_key(&b_key), "Scan memory limit");
            let block = grid
                .entry(b_key)
                .or_insert_with(|| vec![Voxel::default(); 4096].into_boxed_slice());
            for (i, v) in block.iter_mut().enumerate() {
                let p = pos(b_key, i).map(|x| x as f64 * h);
                if AX.iter().any(|&j| p[j] < roi_lo[j] || p[j] > roi_hi[j]) {
                    continue;
                }
                if !m.bounds.contains(cal.world(p)) {
                    continue;
                }
                if let Some((normal, b_plane)) = table {
                    if product(normal, p) - b_plane < -0.5 * h {
                        continue;
                    }
                }
                if let Some((f, w, is_carve)) = view.sample(p, mu, mu_neg, carve_margin) {
                    let f = f as f32;
                    let mut w = w as f32;
                    if is_carve {
                        // Protect established solid interiors (by surface view count, so low-weight
                        // ARCore / grazing bore walls stay safe) while freely carving outer air ghosts.
                        if (v.views >= 4 || v.w >= 3.5) && v.f < -0.20 {
                            continue;
                        }
                        v.f = (v.w * v.f + w * f) / (v.w + w);
                        v.w = (v.w + w).min(64.);
                        v.views = v.views.max(1);
                    } else {
                        if v.w >= 4.0 {
                            // Huber-style robust down-weighting / outlier rejection on established voxels.
                            let r = (f - v.f).abs();
                            if r >= 0.90 {
                                continue;
                            }
                            if r > 0.35 {
                                w *= (0.35 / r) * ((0.90 - r) / 0.55);
                            }
                        }
                        v.f = (v.w * v.f + w * f) / (v.w + w);
                        v.w = (v.w + w).min(64.);
                        v.views = v.views.saturating_add(1);
                    }
                }
            }
        }
    }
    ensure!(frames > 0, "No usable tracked exposures");
    smooth_tsdf(&mut grid, frames);
    if let Some((normal, b_plane)) = table {
        extend_to_table(&mut grid, h, frames, normal, b_plane, table_cut);
    }
    let (mesh, support) = extract(&grid, h, frames, stop)?;
    Ok(Field {
        mesh,
        h,
        support,
        frames,
        plane,
    })
}

fn extract(grid: &Grid, h: f64, frames: usize, stop: &CancellationToken) -> Result<(Mesh, Vec<u8>)> {
    let mut m = Mesh::default();
    let mut support = vec![];
    let mut cache = HashMap::new();
    let min_corner_w: f32 = if frames >= 6 {
        0.06
    } else if frames >= 3 {
        0.04
    } else {
        0.0
    };
    let min_avg_w: f32 = if frames >= 6 { 0.14 } else { 0.0 };
    let min_max_views: u16 = if frames >= 6 { 2 } else { 1 };
    for (&b, block) in grid {
        ensure!(!stop.is_cancelled(), "Cancelled");
        'cells: for (i, first) in block.iter().enumerate() {
            if first.w <= 0. || first.w < min_corner_w {
                continue;
            }
            let p = pos(b, i);
            let corners: [Key; 8] = std::array::from_fn(|k| AX.map(|j| p[j] + ((k >> j) & 1) as i32));
            let mut values = [0f32; 8];
            let mut views = u16::MAX;
            let mut max_views = 0u16;
            let mut w_sum = 0f32;
            for (j, &key) in corners.iter().enumerate() {
                let (n, idx) = split(key);
                let v = if n == b {
                    block[idx]
                } else if let Some(a) = grid.get(&n) {
                    a[idx]
                } else {
                    continue 'cells;
                };
                if v.w <= 0. || v.w < min_corner_w {
                    continue 'cells;
                }
                // Perturb tiny near-zero values strictly off 0 on multi-view scans so Marching
                // Tetrahedra is guaranteed 2-manifold (no exact-zero saddle pinches or sub-micron slivers).
                values[j] = if frames >= 3 && v.f.abs() < 1e-3 {
                    1e-3
                } else {
                    v.f
                };
                views = views.min(v.views);
                max_views = max_views.max(v.views);
                w_sum += v.w;
            }
            if w_sum < min_avg_w * 8.0 || max_views < min_max_views {
                continue;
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
