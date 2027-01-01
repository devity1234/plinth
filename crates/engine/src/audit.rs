//! Common-frame metrology of final print geometry against a frozen reference.
use crate::{
    bvh::{Bvh, Hit},
    mesh::*,
    scan::{
        cleanup, features,
        fusion::*,
        schema::{length, Fit, D},
    },
    store::write_atomic,
};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BinaryHeap, path::Path};
use tokio_util::sync::CancellationToken;

pub fn hash(path: &Path) -> Result<String> {
    let mut sha = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}
pub fn reference(dir: &Path) -> Result<String> {
    let mut sha = Sha256::new();
    for name in ["observed.stl", "support.bin", "transforms.json"] {
        sha.update(hash(&dir.join(name))?)
    }
    Ok(format!("{:x}", sha.finalize()))
}
pub fn policy(fit: &Option<Fit>) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&("plinth-audit-v1", 0.5, 20000, 250000, 0.25, fit))?)
    ))
}
fn distance(a: V3, b: V3) -> f32 {
    let d = sub(a, b);
    dot(d, d).sqrt()
}
struct Surface<'a> {
    m: &'a Mesh,
    b: Bvh,
    area: f64,
    solid: bool,
}
impl<'a> Surface<'a> {
    fn new(m: &'a Mesh) -> Self {
        let b = Bvh::new(m);
        let solid = cleanup::closed(m) && !cleanup::self_intersection(m, &b);
        Self {
            m,
            b,
            area: m.t.iter().map(|t| m.area(t) as f64).sum(),
            solid,
        }
    }
    fn nearest(&self, p: V3) -> Hit {
        self.b
            .nearest_hit(self.m, p, f32::INFINITY)
            .expect("nonempty validated surface")
    }
    fn samples(&self, n: usize) -> impl Iterator<Item = (usize, V3)> + '_ {
        let mut tri = 0;
        let mut area = self.m.area(&self.m.t[0]) as f64;
        (0..n).map(move |i| {
            let target = self.area * (i as f64 + 0.5) / n as f64;
            while area < target && tri + 1 < self.m.t.len() {
                tri += 1;
                area += self.m.area(&self.m.t[tri]) as f64;
            }
            let [a, b, c] = self.m.tri(&self.m.t[tri]).map(|p| p.map(f64::from));
            let u = ((i as f64 + 1.) * 0.7548776662466927).fract().sqrt();
            let v = ((i as f64 + 1.) * 0.5698402909980532).fract();
            (
                tri,
                AX.map(|j| ((1. - u) * a[j] + u * ((1. - v) * b[j] + v * c[j])) as f32),
            )
        })
    }
}
#[derive(Default)]
struct Data {
    values: Vec<f32>,
    count: usize,
    area: f64,
    worst: V3,
    max: f32,
}
impl Data {
    fn push(&mut self, p: V3, d: f32, known: bool) {
        self.count += 1;
        if known {
            self.values.push(d);
            if d > self.max {
                self.max = d;
                self.worst = p;
            }
        }
    }
    fn pct(&self, t: f32) -> f64 {
        100. * self.values.iter().filter(|&&d| d <= t).count() as f64 / self.count.max(1) as f64
    }
    fn report(&mut self) -> Value {
        self.values.sort_unstable_by(f32::total_cmp);
        let n = self.values.len() as f64;
        let q = |f: f64| self.values.get(((n * f).ceil() as usize).saturating_sub(1)).copied();
        let (mean, rms) = if self.values.is_empty() {
            (None, None)
        } else {
            (
                Some(self.values.iter().map(|&v| v as f64).sum::<f64>() / n),
                Some((self.values.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / n).sqrt()),
            )
        };
        json!({"samples":self.count,"areaMm2":self.area,"knownAreaPct":n*100./self.count.max(1) as f64,
 "meanMm":mean,"rmsMm":rms,
 "p50Mm":q(0.5),"p95Mm":q(0.95),"maxSampleMm":self.values.last(),"within05Pct":self.pct(0.5),"within10Pct":self.pct(1.)})
    }
}
#[derive(PartialEq)]
struct Cell(f32, [V3; 3]);
impl Eq for Cell {}
impl PartialOrd for Cell {
    fn partial_cmp(&self, b: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(b))
    }
}
impl Ord for Cell {
    fn cmp(&self, b: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&b.0)
    }
}
// A 1-Lipschitz envelope remains valid when the subdivision budget is exhausted.
// Also bound each cell by distances to a single convex target triangle.
fn envelope(
    a: &Surface,
    b: &Surface,
    include_tri: impl Fn(usize) -> bool,
    data: &mut Data,
    stop: &CancellationToken,
) -> Result<f32> {
    if a.m.v == b.m.v && a.m.t == b.m.t {
        return Ok(data.max);
    }
    let mut heap = BinaryHeap::new();
    let add = |tri: [V3; 3], data: &mut Data, heap: &mut BinaryHeap<Cell>| {
        let c = AX.map(|i| (tri[0][i] + tri[1][i] + tri[2][i]) / 3.);
        let h = b.nearest(c);
        if h.dist > data.max {
            data.max = h.dist;
            data.worst = c;
        }
        let r = tri.map(|p| distance(p, c)).into_iter().fold(0., f32::max);
        let target = b.m.tri(&b.m.t[h.tri as usize]);
        let convex = tri
            .map(|p| distance(p, crate::bvh::project(p, target)))
            .into_iter()
            .fold(0., f32::max);
        let upper = (h.dist + r).min(convex);
        if upper > data.max {
            heap.push(Cell(upper, tri));
        }
    };
    let mut used_v = vec![false; a.m.v.len()];
    for (ti, t) in a.m.t.iter().enumerate() {
        if include_tri(ti) {
            for &k in t {
                used_v[k as usize] = true;
            }
        }
    }
    for (i, &p) in a.m.v.iter().enumerate() {
        if i % 4096 == 0 {
            ensure!(!stop.is_cancelled(), "Cancelled")
        }
        if !used_v[i] {
            continue;
        }
        let d = b.nearest(p).dist;
        if d > data.max {
            data.max = d;
            data.worst = p;
        }
    }
    for (ti, t) in a.m.t.iter().enumerate() {
        if include_tri(ti) {
            add(a.m.tri(t), data, &mut heap)
        }
    }
    for i in 0..16000 {
        if i % 512 == 0 {
            ensure!(!stop.is_cancelled(), "Cancelled")
        }
        if heap.peek().is_none_or(|c| c.0 <= data.max + 0.025) {
            break;
        }
        let Cell(_, t) = heap.pop().unwrap();
        let j = AX
            .into_iter()
            .max_by(|&i, &j| distance(t[i], t[(i + 1) % 3]).total_cmp(&distance(t[j], t[(j + 1) % 3])))
            .unwrap();
        let (a, b, c) = (t[j], t[(j + 1) % 3], t[(j + 2) % 3]);
        let mid = AX.map(|i| (a[i] + b[i]) * 0.5);
        add([a, mid, c], data, &mut heap);
        add([mid, b, c], data, &mut heap);
    }
    Ok(heap.peek().map_or(data.max, |c| c.0.max(data.max)))
}
fn measure(
    a: &Surface,
    b: &Surface,
    support: &[u8],
    synthetic: &[u8],
    n: usize,
    bounds: bool,
    stop: &CancellationToken,
) -> Result<(Value, f64, V3)> {
    let mut ab = Data {
        area: a.area,
        ..Default::default()
    };
    let syn_area: f64 = b
        .m
        .t
        .iter()
        .enumerate()
        .filter(|&(i, _)| synthetic.get(i) == Some(&1))
        .map(|(_, t)| b.m.area(t) as f64)
        .sum();
    let mut ba = Data {
        area: (b.area - syn_area).max(0.),
        ..Default::default()
    };
    for (i, (t, p)) in a.samples(n).enumerate() {
        if i % 2048 == 0 {
            ensure!(!stop.is_cancelled(), "Cancelled")
        }
        ab.push(p, b.nearest(p).dist, support[t] > 0);
    }
    for (t, p) in b.samples(n) {
        if synthetic.get(t) == Some(&1) {
            continue;
        }
        let h = a.nearest(p);
        ba.push(p, h.dist, support[h.tri as usize] > 0);
    }
    let mut sym = Data {
        area: ab.area + ba.area,
        count: ab.count + ba.count,
        values: [ab.values.as_slice(), ba.values.as_slice()].concat(),
        ..Default::default()
    };
    let score = ab.pct(0.5).min(ba.pct(0.5));
    let upper = if bounds {
        let u_ab = envelope(a, b, |t| support[t] > 0, &mut ab, stop)?;
        let u_ba = envelope(b, a, |t| synthetic.get(t) != Some(&1), &mut ba, stop)?;
        Some(u_ab.max(u_ba))
    } else {
        None
    };
    let worst = if ab.max > ba.max { ab.worst } else { ba.worst };
    let max = ab.max.max(ba.max);
    let eps = 32. * f32::EPSILON * a.m.v.iter().chain(&b.m.v).flatten().map(|x| x.abs()).fold(1., f32::max);
    let volume = (a.solid && b.solid).then(|| 100. * (b.m.volume().0 / a.m.volume().0 - 1.));
    Ok((
        json!({"refToModel":ab.report(),"modelToRef":ba.report(),"symmetric":sym.report(),"deltaSizeMm":sub(b.m.size(),a.m.size()),
 "volumeDeltaPct":volume,"sampledHausdorffMm":max,"boundsMm":upper.map(|u|[(max-eps).max(0.),u+eps]),"numericToleranceMm":eps,"converged":upper.map(|u|u-max<=0.025)}),
        score,
        worst,
    ))
}
fn solve(mut a: [[f64; 7]; 6]) -> Option<[f64; 6]> {
    for i in 0..6 {
        let k = (i..6).max_by(|&p, &q| a[p][i].abs().total_cmp(&a[q][i].abs()))?;
        a.swap(i, k);
        let pivot = a[i][i];
        if pivot.abs() < 1e-9 {
            return None;
        }
        for v in &mut a[i] {
            *v /= pivot;
        }
        for j in 0..6 {
            if j != i {
                let k = a[j][i];
                for l in i..=6 {
                    a[j][l] -= k * a[i][l];
                }
            }
        }
    }
    Some(a.map(|row| row[6]))
}
fn icp(a: &Surface, b: &Surface, support: &[u8], synthetic: &[u8], stop: &CancellationToken) -> Result<Option<Value>> {
    let mut rot = rotation([0., 0., 0., 1.]);
    let mut shift = [0.; 3];
    let mut overlap = 0.;
    let limit = (length(a.m.size().map(f64::from)) * 0.1).clamp(1., 10.);
    for _ in 0..16 {
        let mut mat = [[0.; 7]; 6];
        let mut hits = 0usize;
        let mut eligible = 0usize;
        for (t, p) in b.samples(1536) {
            if synthetic.get(t) == Some(&1) {
                continue;
            }
            eligible += 1;
            let q = plus(apply(rot, p.map(f64::from)), shift).map(|x| x as f32);
            let h = a.nearest(q);
            let n = h.normal;
            if h.dist as f64 > limit
                || support[h.tri as usize] == 0
                || dot(n, apply(rot, b.m.normal(&b.m.t[t]).map(f64::from)).map(|x| x as f32)) < 0.8
            {
                continue;
            }
            let [x, y, z] = cross(q, n);
            let row = [x, y, z, n[0], n[1], n[2], dot(n, sub(h.point, q))].map(f64::from);
            let w = 1. / (1. + (h.dist as f64).powi(2));
            for i in 0..6 {
                for j in 0..7 {
                    mat[i][j] += w * row[i] * row[j];
                }
            }
            hits += 1;
        }
        overlap = hits as f64 / eligible.max(1) as f64;
        if overlap < 0.55 {
            return Ok(None);
        }
        let Some([x, y, z, dx, dy, dz]) = solve(mat) else {
            return Ok(None);
        };
        let theta = length([x, y, z]);
        let offset = [dx, dy, dz];
        if theta > 0.2 || length(offset) > limit {
            return Ok(None);
        }
        // Rodrigues in quaternion half-angle form.
        let k = if theta < 1e-10 {
            0.5
        } else {
            (theta * 0.5).sin() / theta
        };
        let r = rotation([x * k, y * k, z * k, (theta * 0.5).cos()]);
        rot = r.map(|row| apply(transpose(rot), row));
        shift = plus(apply(r, shift), offset);
        if length(shift) > limit || rot[0][0] + rot[1][1] + rot[2][2] < 2.93 {
            return Ok(None);
        }
        if theta + length(offset) < 1e-6 {
            break;
        }
    }
    let mut mesh = b.m.clone();
    for v in &mut mesh.v {
        *v = plus(apply(rot, v.map(f64::from)), shift).map(|x| x as f32);
    }
    let measured = measure(a, &Surface::new(&mesh), support, synthetic, 20000, false, stop)?.0;
    let mut matrix = vec![];
    for j in AX {
        matrix.extend(rot[j]);
        matrix.push(shift[j]);
    }
    matrix.extend([0., 0., 0., 1.]);
    Ok(Some(
        json!({"matrixRowMajor":matrix,"overlapPct":overlap*100.,"measured":measured}),
    ))
}

/// Calibration maps to the original assembly frame. Move only by the same offset
/// applied to the candidate immediately before the final STL export.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    pub calibration: Calibration,
    pub fit: Option<Fit>,
    pub uncertainty_mm: Option<f64>,
    pub evidence: bool,
    pub anchors: Vec<D>,
}
impl Policy {
    fn region(&self, p: V3, off: V3) -> bool {
        self.fit.as_ref().is_none_or(|f| {
            f.regions
                .iter()
                .any(|r| r.contains(self.calibration.world(plus(p.map(f64::from), off.map(f64::from)))))
        })
    }
}
fn fit_report(a: &Surface, b: &Surface, p: &Policy, off: V3, n: usize) -> (Value, Option<Value>) {
    let f = p.fit.as_ref().unwrap();
    let tol = f.tolerance_mm as f32;
    let mut data = Data::default();
    let (mut tight, mut loose, mut penetration) = (0, 0, 0);
    let mut gap = f32::INFINITY;
    for (i, x) in a.samples(n) {
        if !p.region(x, off) {
            continue;
        }
        let h = b.nearest(x);
        let normal = a.m.normal(&a.m.t[i]);
        let signed = if b.solid && h.dist > 0.0001 && b.b.inside(b.m, x) {
            penetration += 1;
            -h.dist
        } else {
            h.dist
        };
        let contact = dot(h.normal, normal) < -0.5 && dot(sub(h.point, x), normal) >= -0.001;
        gap = gap.min(signed);
        let delta = signed - f.clearance_mm as f32;
        if delta < -tol {
            tight += 1
        } else if delta > tol || !contact {
            loose += 1
        }
        data.push(x, delta.abs(), contact);
    }
    let direction = f
        .insertion_direction
        .map(|v| apply(p.calibration.rotation, unit(v)).map(|x| -x as f32));
    let mut pair_budget = 8_000_000usize;
    let crossing = a.b.overlaps(&b.b, |i, j| {
        if pair_budget == 0 {
            return true;
        }
        pair_budget -= 1;
        cleanup::intersects(a.m.tri(&a.m.t[i]), b.m.tri(&b.m.t[j]), true)
    });
    if crossing {
        penetration += 1;
    }
    let mut blocked = false;
    for (_, x) in b.samples(n) {
        let h = a.nearest(x);
        if a.solid && h.dist > 0.0001 && a.b.inside(a.m, x) {
            penetration += 1;
        }
        if let Some(d) = direction {
            if a.b
                .hit(a.m, AX.map(|j| x[j] + d[j] * 0.001), d, f32::INFINITY)
                .is_some()
            {
                blocked = true;
            }
        }
    }
    data.area = a.area * data.count as f64 / n as f64;
    let score = data.pct(tol);
    let fail = penetration > 0 || blocked || score < 95.;
    let fit = json!({"scorePct":score,"requestedClearanceMm":f.clearance_mm,"minimumSampleGapMm":gap,"error":data.report(),"tightSamples":tight,"looseSamples":loose,"penetrationSamples":penetration,"supportedAreaMm2":data.area,"insertion":if blocked{"blocked"}else if direction.is_some(){"sampled_clear"}else{"unverified"}});
    (fit,fail.then(||json!({"code":"FIT_CLEARANCE","atMm":data.worst,"detail":format!("Target gap {:.3} mm, minimum sampled gap {gap:.3} mm, {score:.1}% contact within tolerance, {penetration} penetrations, insertion blocked {blocked}",f.clearance_mm)})))
}
fn heatmap(
    a: &Surface,
    b: &Surface,
    p: &Policy,
    off: V3,
    support: &[u8],
    synthetic: &[u8],
    model: &str,
    reference: &str,
) -> Result<Vec<u8>> {
    let count = b.m.t.len() as u32;
    let mut bytes = b"PLHA".to_vec();
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(if p.fit.is_some() { 2u16 } else { 0u16 }.to_le_bytes());
    bytes.extend(count.to_le_bytes());
    bytes.extend((3 * count).to_le_bytes());
    for hex in [model, reference] {
        for i in (0..64).step_by(2) {
            bytes.push(u8::from_str_radix(&hex[i..i + 2], 16)?);
        }
    }
    let vertex =
        b.m.v
            .iter()
            .map(|&x| {
                let h = a.nearest(x);
                if support[h.tri as usize] == 0 {
                    return (0., 4u8);
                }
                if !p.region(h.point, off) {
                    return (0., 8);
                }
                if let Some(f) = &p.fit {
                    let d = if a.solid && a.b.inside(a.m, x) { -h.dist } else { h.dist };
                    (d - f.clearance_mm as f32, 1)
                } else {
                    (h.dist, 1)
                }
            })
            .collect::<Vec<_>>();
    let mut flags = Vec::with_capacity(3 * count as usize);
    for (i, t) in b.m.t.iter().enumerate() {
        for &k in t {
            let (mut d, mut flag) = vertex[k as usize];
            if synthetic.get(i) == Some(&1) {
                d = 0.;
                flag = 2 | 4;
            }
            bytes.extend(d.to_le_bytes());
            flags.push(flag);
        }
    }
    bytes.extend(flags);
    Ok(bytes)
}

pub fn run(
    reference_dir: &Path,
    dir: &Path,
    model: &Mesh,
    off: V3,
    direct: bool,
    url: &str,
    stop: &CancellationToken,
) -> Result<Value> {
    let p: Policy = serde_json::from_slice(&std::fs::read(reference_dir.join("transforms.json"))?)?;
    let mut observed = Mesh::load(&reference_dir.join("observed.stl"))?;
    for v in &mut observed.v {
        *v = sub(*v, off);
    }
    let model_sha = hash(&dir.join("model.stl"))?;
    let ref_sha = reference(reference_dir)?;
    let support = std::fs::read(reference_dir.join("support.bin"))?;
    let synthetic = if direct {
        std::fs::read(reference_dir.join("synthetic.bin"))?
    } else {
        vec![]
    };
    ensure!(
        support.len() == observed.t.len() && (!direct || synthetic.len() == model.t.len()),
        "Invalid reference mask"
    );
    let a = Surface::new(&observed);
    let b = Surface::new(model);
    ensure!(
        a.area > 0. && b.area > 0. && a.area.is_finite() && b.area.is_finite(),
        "No valid comparison surface"
    );
    let n = ((a.area.max(b.area) * 4.).ceil() as usize).clamp(20000, 250000);
    let mut issues = vec![];
    let mut features = vec![];
    let mut raw = Value::Null;
    let mut rigid = None;
    let mut fit = Value::Null;
    let mut score = None;
    let tol = p.fit.as_ref().map_or(0.5, |f| f.tolerance_mm);
    if !b.solid {
        issues.push(json!({"code":"OPEN_MODEL","detail":"The final mesh is not a closed oriented solid."}));
    }
    if p.fit.is_some() {
        let (report, issue) = fit_report(&a, &b, &p, off, n);
        fit = report;
        issues.extend(issue);
    } else {
        let (measured, agreement, at) = measure(&a, &b, &support, &synthetic, n, true, stop)?;
        raw = measured;
        if !support.contains(&0) {
            score = Some(agreement);
        }
        let delta = sub(model.size(), observed.size());
        if agreement < 95.
            || delta.iter().any(|x| x.abs() as f64 > tol)
            || raw["sampledHausdorffMm"].as_f64().unwrap_or(0.) > tol
        {
            issues.push(json!({"code":"DEVIATION","atMm":at,"detail":format!("Model minus reference XYZ {delta:.3?} mm, worst sampled distance {:.4} mm near {at:.3?} mm. Correct dimensions and local profile.",raw["sampledHausdorffMm"].as_f64().unwrap_or_default())}));
        }
        if raw["sampledHausdorffMm"].as_f64().is_some_and(|x| x > 0.001) {
            rigid = icp(&a, &b, &support, &synthetic, stop)?;
        }
        for anchor in &p.anchors {
            let at = sub(anchor.map(|x| x as f32), off);
            let hit = b.nearest(at);
            if hit.dist as f64 > tol {
                issues.push(json!({"code":"ANCHOR_MISS","atMm":at,"detail":format!("Scale anchor misses model by {:.4} mm",hit.dist)}));
            }
        }
        let candidate = features::detect(model);
        for f in features::detect(&observed) {
            let closest = candidate
                .iter()
                .filter(|q| q.kind == f.kind && dot(q.axis, f.axis) > 0.98)
                .min_by(|x, y| distance(f.center_mm, x.center_mm).total_cmp(&distance(f.center_mm, y.center_mm)));
            let error = closest.map(|q| {
                distance(q.center_mm, f.center_mm)
                    .max((q.radius_mm.unwrap_or_default() - f.radius_mm.unwrap_or_default()).abs())
            });
            if f.radius_mm.is_some() && error.is_none_or(|e| e as f64 > tol) {
                issues.push(json!({"code":"FEATURE_MISS","featureId":f.id,"atMm":f.center_mm,"detail":format!("Restore {} radius {:.4} mm at {:?} mm",f.kind,f.radius_mm.unwrap(),f.center_mm)}));
            }
            features.push(json!({"id":f.id,"target":f,"measured":closest,"errorMm":error}));
        }
    }
    if p.fit.is_some() {
        let candidate = features::detect(model);
        for f in features::detect(&observed)
            .into_iter()
            .filter(|f| f.radius_mm.is_some() && p.region(f.center_mm, off))
        {
            let q = candidate
                .iter()
                .filter(|q| q.radius_mm.is_some() && dot(q.axis, f.axis).abs() > 0.98)
                .min_by(|x, y| distance(f.center_mm, x.center_mm).total_cmp(&distance(f.center_mm, y.center_mm)));
            let error = q.map(|q| {
                let r = cross(sub(q.center_mm, f.center_mm), f.axis);
                dot(r, r).sqrt()
            });
            features.push(json!({"id":f.id,"target":f,"measured":q,"errorMm":error}));
        }
    }
    let verdict = if !issues.is_empty() {
        "fail"
    } else if !a.solid
        || !p.evidence
        || support.contains(&0)
        || p.uncertainty_mm.is_none_or(|u| u >= tol)
        || p.fit.as_ref().is_some_and(|f| f.insertion_direction.is_none())
    {
        "inconclusive"
    } else {
        "pass"
    };
    if verdict == "inconclusive" {
        issues.push(json!({"code":"UNVERIFIED","detail":"Insufficient independent capture, support or insertion evidence. Agreement is relative to the observed scan."}));
    }
    let bytes = heatmap(&a, &b, &p, off, &support, &synthetic, &model_sha, &ref_sha)?;
    let report = json!({"schemaVersion":1,"kind":if p.fit.is_some(){"fit"}else{"clone"},"verdict":verdict,"modelSha256":model_sha,"referenceSha256":ref_sha,"policySha256":policy(&p.fit)?,
 "runId":uuid::Uuid::new_v4().simple().to_string(),"toleranceMm":tol,"scorePct":score,"raw":raw,"rigid":rigid,"uncertaintyMm":p.uncertainty_mm,"physicalVerification":"unverified",
 "features":features,"fit":fit,"issues":issues,"settleOffsetMm":off,"heatmap":{"url":format!("{url}?model={model_sha}"),"corners":model.t.len()*3,"metric":if p.fit.is_some(){"clearance_error"}else{"absolute"},"sha256":format!("{:x}",Sha256::digest(&bytes))}});
    ensure!(
        !stop.is_cancelled() && hash(&dir.join("model.stl"))? == model_sha,
        "Audit superseded"
    );
    write_atomic(&dir.join("audit_heatmap.bin"), &bytes)?;
    ensure!(!stop.is_cancelled(), "Cancelled");
    write_atomic(&dir.join("audit.json"), &serde_json::to_vec(&report)?)?;
    Ok(report)
}
pub fn checked(dir: &Path, reference_dir: &Path) -> Result<Value> {
    let a: Value = serde_json::from_slice(&std::fs::read(dir.join("audit.json"))?)?;
    let p: Policy = serde_json::from_slice(&std::fs::read(reference_dir.join("transforms.json"))?)?;
    ensure!(
        a["modelSha256"] == hash(&dir.join("model.stl"))?
            && a["referenceSha256"] == reference(reference_dir)?
            && a["policySha256"] == policy(&p.fit)?
            && a["heatmap"]["sha256"] == hash(&dir.join("audit_heatmap.bin"))?,
        "Stale scan report"
    );
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::shapes::cuboid;
    fn compare(observed: &Mesh, model: &Mesh, fit: Option<Fit>) -> (Value, Vec<u8>) {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        let p = Policy {
            calibration: Calibration {
                origin_m: [0.; 3],
                rotation: rotation([0., 0., 0., 1.]),
                mm_per_m: 1000.,
                settle_mm: [0.; 3],
            },
            fit,
            uncertainty_mm: Some(0.1),
            evidence: true,
            anchors: vec![],
        };
        observed.save_stl(&dir.join("observed.stl")).unwrap();
        model.save_stl(&dir.join("model.stl")).unwrap();
        std::fs::write(dir.join("transforms.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        std::fs::write(dir.join("support.bin"), vec![1; observed.t.len()]).unwrap();
        let report = run(dir, dir, model, [0.; 3], false, "heat", &CancellationToken::new()).unwrap();
        assert_eq!(checked(dir, dir).unwrap()["runId"], report["runId"]);
        let bytes = std::fs::read(dir.join("audit_heatmap.bin")).unwrap();
        assert_eq!(bytes.len(), 80 + model.t.len() * 15);
        assert_eq!(
            &bytes[16..48],
            Sha256::digest(std::fs::read(dir.join("model.stl")).unwrap()).as_slice()
        );
        (report, bytes)
    }
    #[test]
    fn identity() {
        let m = Mesh::from_soup(&cuboid([0.; 3], [10., 20., 30.]));
        let (v, b) = compare(&m, &m, None);
        assert_eq!(v["verdict"], "pass");
        assert_eq!(v["scorePct"], 100.);
        assert_eq!(&b[..8], b"PLHA\x01\0\0\0");
        assert!(b[224..].iter().all(|&x| x == 1));
        assert!(v["raw"]["sampledHausdorffMm"].as_f64().unwrap() < 1e-4);
    }
    #[test]
    fn scaled_and_heat_order() {
        let m = Mesh::from_soup(&cuboid([0.; 3], [100.; 3]));
        let mut large = m.clone();
        large.scale(1.02);
        let (v, b) = compare(&m, &large, None);
        assert_eq!(v["verdict"], "fail");
        assert!(v["scorePct"].as_f64().unwrap() < 60.);
        let bounds = &v["raw"]["boundsMm"];
        let expected = 12f64.sqrt();
        assert!(bounds[0].as_f64().unwrap() <= expected && bounds[1].as_f64().unwrap() >= expected);
        for (i, &k) in large.t.iter().flatten().enumerate() {
            let p = large.v[k as usize];
            let d = distance(p, p.map(|x| x.min(100.)));
            assert!((f32::from_le_bytes(b[80 + i * 4..84 + i * 4].try_into().unwrap()) - d).abs() < 1e-5);
        }
    }
    #[test]
    fn missing_small_feature_is_not_hidden_by_score() {
        let mut soup = cuboid([0.; 3], [80.; 3]);
        let plain = Mesh::from_soup(&soup);
        soup.extend(cuboid([35., 35., 81.], [37., 37., 84.]));
        let (v, _) = compare(&Mesh::from_soup(&soup), &plain, None);
        assert_eq!(v["verdict"], "fail");
        assert!(v["scorePct"].as_f64().unwrap() > 99.);
        assert!(v["issues"][0]["atMm"][2].as_f64().unwrap() > 83.);
    }
    #[test]
    fn icp_does_not_change_raw_verdict() {
        let m = Mesh::from_soup(&cuboid([0.; 3], [20.; 3]));
        let t = Mesh::from_soup(&cuboid([1., 0., 0.], [21., 20., 20.]));
        let (v, _) = compare(&m, &t, None);
        assert_eq!(v["verdict"], "fail");
        assert!(v["rigid"]["measured"]["symmetric"]["rmsMm"].as_f64().unwrap() < 0.001);
    }
    #[test]
    fn fit_is_not_a_clone() {
        let m = Mesh::from_soup(&cuboid([0.; 3], [10.; 3]));
        let t = Mesh::from_soup(&cuboid([0., 0., 11.], [10., 10., 20.]));
        let fit = Fit {
            regions: vec![crate::scan::schema::Bounds {
                min: [0.001, 0.001, 0.0099],
                max: [0.009, 0.009, 0.0101],
            }],
            clearance_mm: 1.,
            tolerance_mm: 0.1,
            insertion_direction: Some([0., 0., -1.]),
        };
        let (v, b) = compare(&m, &t, Some(fit));
        assert_eq!(v["kind"], "fit");
        assert!(v["scorePct"].is_null());
        assert_eq!(v["fit"]["scorePct"], 100.);
        assert_eq!(b[6], 2);
    }
}
