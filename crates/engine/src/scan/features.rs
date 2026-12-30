//! Area moments are integrated over triangles, independent of tessellation density.
use super::{cleanup, fusion::*, schema::D};
use crate::{bvh::Bvh, mesh::*};
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn jacobi(mut a: [D; 3]) -> ([D; 3], D) {
    let mut v = rotation([0., 0., 0., 1.]);
    for _ in 0..40 {
        let (p, q) = [(0, 1), (0, 2), (1, 2)]
            .into_iter()
            .max_by(|&(i, j), &(k, l)| a[i][j].abs().total_cmp(&a[k][l].abs()))
            .unwrap();
        if a[p][q].abs() < 1e-12 {
            break;
        }
        let (s, c) = (0.5 * (2. * a[p][q]).atan2(a[q][q] - a[p][p])).sin_cos();
        let turn = |m: &mut [D; 3]| {
            let (x, y) = (m[p], m[q]);
            m[p] = diff(mul(x, c), mul(y, s));
            m[q] = plus(mul(y, c), mul(x, s));
        };
        turn(&mut a);
        a = transpose(a);
        turn(&mut a);
        a = transpose(a);
        turn(&mut v);
    }
    let mut order = AX;
    order.sort_by(|&i, &j| a[j][j].total_cmp(&a[i][i]));
    let mut axes = order.map(|i| v[i]);
    for p in &mut axes {
        let k = AX
            .into_iter()
            .max_by(|&i, &j| p[i].abs().total_cmp(&p[j].abs()))
            .unwrap();
        if p[k] < 0. {
            *p = mul(*p, -1.)
        }
    }
    (axes, order.map(|i| a[i][i]))
}
pub fn properties(m: &Mesh) -> Value {
    let mut area = 0.;
    let mut center = [0.; 3];
    let mut cov = [[0.; 3]; 3];
    for t in &m.t {
        let a = m.area(t) as f64;
        area += a;
        let pts = m.tri(t).map(|p| p.map(f64::from));
        let sum = plus(plus(pts[0], pts[1]), pts[2]);
        center = plus(center, mul(sum, a / 3.));
        for i in AX {
            for j in AX {
                cov[i][j] += a * (sum[i] * sum[j] + pts.iter().map(|p| p[i] * p[j]).sum::<f64>()) / 12.;
            }
        }
    }
    center = mul(center, 1. / area);
    for i in AX {
        for j in AX {
            cov[i][j] = cov[i][j] / area - center[i] * center[j];
        }
    }
    let (axes, vals) = jacobi(cov);
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for &v in &m.v {
        let q = apply(axes, diff(v.map(f64::from), center));
        for i in AX {
            lo[i] = lo[i].min(q[i]);
            hi[i] = hi[i].max(q[i]);
        }
    }
    let (min, max) = m.bounds();
    let closed = cleanup::closed(m);
    json!({"minMm":min,"maxMm":max,"sizeMm":m.size(),"areaMm2":area,"closed":closed,"volumeCm3":closed.then(||m.volume().0/1000.),"centroidMm":center,"principalAxes":axes,"principalExtentsMm":diff(hi,lo),"ambiguousAxes":vals.windows(2).any(|v|(v[0]-v[1]).abs()<vals[0]*1e-6)})
}
type Key = (u32, u32);
/// Half-open section. Stitch by mesh edge identity, without rounding the section.
fn section(m: &Mesh, d: usize, z: f32) -> Vec<Vec<V3>> {
    let mut points = BTreeMap::new();
    let mut graph: BTreeMap<Key, Vec<Key>> = BTreeMap::new();
    for t in &m.t {
        let mut hits = vec![];
        for j in 0..3 {
            let (i, k) = (t[j], t[(j + 1) % 3]);
            let (a, b) = (m.v[i as usize], m.v[k as usize]);
            if (a[d] <= z) == (b[d] <= z) {
                continue;
            }
            let u = (z - a[d]) / (b[d] - a[d]);
            let key = if u == 0. {
                (i, i)
            } else if u == 1. {
                (k, k)
            } else {
                (i.min(k), i.max(k))
            };
            points.insert(key, AX.map(|l| a[l] + (b[l] - a[l]) * u));
            hits.push(key);
        }
        if let [a, b] = hits[..] {
            if a != b {
                graph.entry(a).or_default().push(b);
                graph.entry(b).or_default().push(a);
            }
        }
    }
    let mut out = vec![];
    let ends = graph
        .iter()
        .filter(|(_, l)| l.len() == 1)
        .map(|(&k, _)| k)
        .collect::<Vec<_>>();
    for &start in ends.iter().chain(points.keys()) {
        while graph.get(&start).is_some_and(|v| !v.is_empty()) {
            let mut line = vec![points[&start]];
            let mut p = start;
            while let Some(q) = graph.get_mut(&p).and_then(Vec::pop) {
                let neighbors = graph.get_mut(&q).unwrap();
                if let Some(i) = neighbors.iter().position(|&k| k == p) {
                    neighbors.swap_remove(i);
                }
                line.push(points[&q]);
                p = q;
                if p == start {
                    break;
                }
            }
            out.push(line);
        }
    }
    out
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Feature {
    pub id: String,
    pub kind: String,
    pub center_mm: V3,
    pub axis: V3,
    pub radius_mm: Option<f32>,
    pub area_mm2: f64,
    pub rms_mm: f32,
    pub length_mm: Option<f32>,
}
pub fn detect(m: &Mesh) -> Vec<Feature> {
    let mut planes = BTreeMap::new();
    for t in &m.t {
        let n = m.normal(t);
        let [a, b, c] = m.tri(t);
        let area = m.area(t) as f64;
        let key = (n.map(|x| (x * 1000.).round() as i32), (dot(n, a) * 100.).round() as i64);
        let e = planes.entry(key).or_insert((0., [0.; 3], n));
        e.0 += area;
        for j in AX {
            e.1[j] += area * (a[j] + b[j] + c[j]) as f64 / 3.;
        }
    }
    let mut list = planes.into_values().collect::<Vec<_>>();
    list.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out = vec![];
    for (a, c, n) in list.into_iter().take(48) {
        out.push(Feature {
            id: format!("plane{}", out.len()),
            kind: "plane".into(),
            center_mm: c.map(|x| (x / a) as f32),
            axis: n,
            radius_mm: None,
            area_mm2: a,
            rms_mm: 0.,
            length_mm: None,
        });
    }
    let (lo, hi) = m.bounds();
    let bvh = Bvh::new(m);
    for d in AX {
        let (u, v) = ((d + 1) % 3, (d + 2) % 3);
        for f in [0.5, 0.25, 0.75] {
            let z = lo[d] + f * (hi[d] - lo[d]);
            for line in section(m, d, z) {
                if line.len() < 9 || line.first() != line.last() || out.len() >= 128 {
                    continue;
                }
                // Recover a circle from the non-collinear polygon corners (skip triangulation diagonals).
                let pts: Vec<_> = (0..line.len() - 1)
                    .filter(|&i| {
                        let a = line[(i + line.len() - 2) % (line.len() - 1)];
                        let b = line[i];
                        let c = line[i + 1];
                        dot(norm(sub(b, a)), norm(sub(c, b))) < 0.999999
                    })
                    .map(|i| line[i])
                    .collect();
                if pts.len() < 8 {
                    continue;
                }
                let mut c = AX.map(|j| pts.iter().map(|p| p[j] as f64).sum::<f64>() as f32 / pts.len() as f32);
                let dist = |p: V3| {
                    let q = sub(p, c);
                    dot(q, q).sqrt()
                };
                let r = pts.iter().map(|&p| dist(p)).sum::<f32>() / pts.len() as f32;
                let rms = (pts.iter().map(|&p| (dist(p) - r).powi(2)).sum::<f32>() / pts.len() as f32).sqrt();
                if rms > 0.02 * r || r <= 0. {
                    continue;
                }
                let mut axis = [0.; 3];
                axis[d] = 1.;
                let mid = AX.map(|j| (pts[0][j] + pts[1][j]) * 0.5);
                let Some(h) = bvh.nearest_hit(m, mid, f32::INFINITY) else {
                    continue;
                };
                let inward = dot(h.normal, sub(mid, c)) < 0.;
                let mut eye = c;
                eye[d] = lo[d] - 1.;
                let hole = inward && bvh.hit(m, eye, axis, hi[d] - lo[d] + 2.).is_none();
                if out.iter().any(|e| {
                    e.axis == axis
                        && e.radius_mm.is_some_and(|a| (a - r).abs() < 0.05)
                        && (e.center_mm[u] - c[u]).abs() < 0.05
                        && (e.center_mm[v] - c[v]).abs() < 0.05
                }) {
                    continue;
                }
                let mut min = z;
                let mut max = z;
                for p in &m.v {
                    if (((p[u] - c[u]).powi(2) + (p[v] - c[v]).powi(2)).sqrt() - r).abs() < 0.02 * r {
                        min = min.min(p[d]);
                        max = max.max(p[d]);
                    }
                }
                c[d] = (min + max) * 0.5;
                out.push(Feature {
                    id: format!("round{}", out.len()),
                    kind: if hole {
                        "hole"
                    } else if inward {
                        "pocket"
                    } else {
                        "cylinder"
                    }
                    .into(),
                    center_mm: c,
                    axis,
                    radius_mm: Some(r),
                    area_mm2: (std::f32::consts::TAU * r * (max - min)) as f64,
                    rms_mm: rms,
                    length_mm: Some(max - min),
                });
            }
        }
    }
    out
}

pub fn sections(m: &Mesh, dir: &std::path::Path) -> Result<Value> {
    let mut bytes = vec![];
    let mut rows = vec![];
    let mut profiles = vec![];
    let (lo, hi) = m.bounds();
    for d in [2, 1, 0] {
        let span = hi[d] - lo[d];
        if span <= 0. {
            continue;
        }
        let n = ((span.ceil() as usize).max(1)).min((12_000_000 / m.t.len()).clamp(1, 256));
        let step = span / n as f32;
        for i in 0..n {
            let z = lo[d] + (i as f32 + 0.5) * step;
            let mut paths = vec![];
            for line in section(m, d, z) {
                let offset = bytes.len();
                let closed = line.first() == line.last();
                let (u, v) = ((d + 1) % 3, (d + 2) % 3);
                let area = line
                    .windows(2)
                    .map(|p| (p[0][u] * p[1][v] - p[1][u] * p[0][v]) as f64)
                    .sum::<f64>()
                    * 0.5;
                anyhow::ensure!(
                    bytes.len() + line.len() * 24 <= 64 << 20 && paths.len() < 4096,
                    "Section complexity limit"
                );
                for p in &line {
                    for &x in p {
                        bytes.extend((x as f64).to_le_bytes());
                    }
                }
                paths.push(
                    json!({"offset":offset,"count":line.len(),"closed":closed,"areaMm2":closed.then_some(area.abs())}),
                );
                if i == n / 2 && profiles.len() < 32 {
                    profiles.push(json!({"id":profiles.len(),"axis":d,"atMm":z,"closed":closed,"points":line.iter().step_by(line.len().div_ceil(64)).collect::<Vec<_>>()}));
                }
            }
            rows.push(json!({"plane":(["YZ","XZ","XY"][d]),"atMm":z,"spacingMm":step,"paths":paths}));
        }
    }
    crate::store::write_atomic(&dir.join("sections.bin"), &bytes)?;
    Ok(json!({"encoding":"xyz_f64le","sections":rows,"profiles":profiles}))
}
