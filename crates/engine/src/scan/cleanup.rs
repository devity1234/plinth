//! Repairs are confined to the working surface. Indices of inferred faces stay
//! in final STL order so the comparison can distinguish them from observations.
use crate::mesh::*;
use anyhow::{ensure, Result};
use spade::{ConstrainedDelaunayTriangulation as Cdt, Point2, Triangulation};
use std::collections::{BTreeMap, HashSet};

pub type Edges = BTreeMap<(u32, u32), Vec<(usize, bool)>>;
pub fn edges(m: &Mesh) -> Edges {
    let mut e = Edges::new();
    for (i, &[a, b, c]) in m.t.iter().enumerate() {
        for (p, q) in [(a, b), (b, c), (c, a)] {
            e.entry((p.min(q), p.max(q))).or_default().push((i, p < q));
        }
    }
    e
}
pub fn closed(m: &Mesh) -> bool {
    if m.volume().0 <= 0. {
        return false;
    }
    let mut seen = HashSet::new();
    let mut fans = vec![vec![]; m.v.len()];
    for &t in &m.t {
        let mut key = t;
        key.sort_unstable();
        if !seen.insert(key) || m.area(&t) <= 0. {
            return false;
        }
        for i in 0..3 {
            fans[t[i] as usize].push((t[(i + 1) % 3], t[(i + 2) % 3]));
        }
    }
    // Each vertex link must be exactly one directed cycle.
    fans.into_iter().all(|fan| {
        if fan.len() < 3 {
            return false;
        }
        let start = fan[0].0;
        let n = fan.len();
        let mut map = fan.into_iter().collect::<BTreeMap<_, _>>();
        if map.len() != n {
            return false;
        }
        let mut p = start;
        while let Some(q) = map.remove(&p) {
            p = q;
        }
        p == start && map.is_empty()
    })
}
fn orient(m: &mut Mesh, area_mode: bool) -> usize {
    let mut graph = vec![vec![]; m.t.len()];
    for list in edges(m).values() {
        if let [(a, u), (b, v)] = list[..] {
            graph[a].push((b, u == v));
            graph[b].push((a, u == v));
        }
    }
    let mut flip = vec![None; m.t.len()];
    let mut groups = vec![];
    let mut largest = 0f32;
    for i in 0..m.t.len() {
        if flip[i].is_some() {
            continue;
        }
        let mut todo = vec![i];
        let mut group = vec![];
        flip[i] = Some(false);
        let (mut area, mut volume, mut sealed) = (0., 0., true);
        while let Some(k) = todo.pop() {
            let reverse = flip[k].unwrap();
            if reverse {
                m.t[k].swap(1, 2)
            }
            group.push(k);
            area += m.area(&m.t[k]);
            let [a, b, c] = m.tri(&m.t[k]);
            volume += dot(a, cross(b, c)) as f64;
            sealed &= graph[k].len() == 3;
            for &(j, toggle) in &graph[k] {
                if flip[j].is_none() {
                    flip[j] = Some(reverse ^ toggle);
                    todo.push(j);
                }
            }
        }
        largest = largest.max(area);
        groups.push((area, group, sealed, volume < 0.));
    }
    let mut remove = vec![false; m.t.len()];
    let mut count = 0;
    for (area, group, sealed, inward) in &groups {
        let noise = !area_mode && *area < (largest * 0.0001).min(1.);
        if noise {
            count += 1
        }
        for &i in group {
            remove[i] = noise;
            if *sealed && *inward {
                m.t[i].swap(1, 2);
            }
        }
    }
    // A second closed shell inside a solid describes a void. Orient all
    // shells outward for containment testing, then invert odd nesting levels.
    let solids = groups
        .iter()
        .filter(|(_, g, sealed, _)| *sealed && !remove[g[0]])
        .collect::<Vec<_>>();
    if (2..=128).contains(&solids.len()) {
        let mut inside = vec![false; solids.len()];
        for (i, (_, group, _, _)) in solids.iter().enumerate() {
            let shell = Mesh::from_soup(&group.iter().map(|&k| m.tri(&m.t[k])).collect::<Vec<_>>());
            let bvh = crate::bvh::Bvh::new(&shell);
            for (j, (_, other, _, _)) in solids.iter().enumerate() {
                if i != j && bvh.inside(&shell, m.tri(&m.t[other[0]])[0]) {
                    inside[j] = !inside[j];
                }
            }
        }
        for ((_, group, _, _), invert) in solids.into_iter().zip(inside) {
            if invert {
                for &k in group {
                    m.t[k].swap(1, 2);
                }
            }
        }
    }
    let mut iter = remove.into_iter();
    m.t.retain(|_| !iter.next().unwrap());
    count
}
fn taubin(m: &mut Mesh, budget: f32, anchors: &[V3]) -> f32 {
    let mut near = vec![vec![]; m.v.len()];
    let mut fixed = vec![false; m.v.len()];
    for ((a, b), list) in edges(m) {
        let (i, j) = (a as usize, b as usize);
        near[i].push(j);
        near[j].push(i);
        if list.len() != 2 || dot(m.normal(&m.t[list[0].0]), m.normal(&m.t[list[1].0])) < 0.85 {
            fixed[i] = true;
            fixed[j] = true;
        }
    }
    for (i, p) in m.v.iter().enumerate() {
        fixed[i] |= anchors.iter().any(|&q| {
            let d = sub(*p, q);
            dot(d, d) < 1.
        });
    }
    let start = m.v.clone();
    let volume = m.volume().0;
    let mut accepted = 0.;
    for _ in 0..3 {
        let before = m.v.clone();
        for k in [0.5, -0.53] {
            let prev = m.v.clone();
            for (i, p) in m.v.iter_mut().enumerate() {
                if fixed[i] || near[i].is_empty() {
                    continue;
                }
                for d in 0..3 {
                    p[d] += k * near[i].iter().map(|&j| prev[j][d] - prev[i][d]).sum::<f32>() / near[i].len() as f32;
                }
            }
        }
        let drift =
            m.v.iter()
                .zip(&start)
                .map(|(&a, &b)| {
                    let d = sub(a, b);
                    dot(d, d).sqrt()
                })
                .fold(0., f32::max);
        if drift > budget || (volume.abs() > 1. && (m.volume().0 - volume).abs() > volume.abs() * 0.005) {
            m.v = before;
            break;
        }
        accepted = drift;
    }
    accepted
}
fn patch(m: &Mesh, ring: &[u32], limit: f32) -> Option<Vec<[u32; 3]>> {
    let p = |i: u32| m.v[i as usize];
    let o = p(ring[0]);
    let mut n = [0.; 3];
    for i in 0..ring.len() {
        let a = sub(p(ring[i]), o);
        let b = sub(p(ring[(i + 1) % ring.len()]), o);
        if dot(a, a) > limit * limit {
            return None;
        }
        let c = cross(a, b);
        for j in 0..3 {
            n[j] += c[j];
        }
    }
    if dot(n, n) < 1e-10 {
        return None;
    }
    n = norm(n);
    let u = norm(cross(n, if n[0].abs() < 0.9 { [1., 0., 0.] } else { [0., 1., 0.] }));
    let v = cross(n, u);
    let mut net = Cdt::<Point2<f64>>::new();
    let mut ids = vec![];
    for &k in ring {
        let d = sub(p(k), o);
        if dot(d, n).abs() > 0.03 {
            return None;
        }
        let id = net.insert(Point2::new(dot(d, u) as f64, dot(d, v) as f64)).ok()?;
        if id.index() != ids.len() {
            return None;
        }
        ids.push(id);
    }
    for j in 0..ids.len() {
        let (a, b) = (ids[j], ids[(j + 1) % ids.len()]);
        if !net.can_add_constraint(a, b) {
            return None;
        }
        net.add_constraint(a, b);
    }
    let mut out = vec![];
    for face in net.inner_faces() {
        let mut tri = face.vertices().map(|x| ring[x.index()]);
        let pts = m.tri(&tri);
        let c = [0, 1, 2].map(|d| pts.iter().map(|p| p[d]).sum::<f32>() / 3.);
        let mut inside = false;
        for i in 0..ring.len() {
            let [a, b] = [ring[i], ring[(i + 1) % ring.len()]].map(|k| {
                let d = sub(p(k), c);
                [dot(d, u), dot(d, v)]
            });
            if (a[1] > 0.) != (b[1] > 0.) && a[0] - a[1] * (b[0] - a[0]) / (b[1] - a[1]) > 0. {
                inside = !inside;
            }
        }
        if inside {
            if dot(m.normal(&tri), n) > 0. {
                tri.swap(1, 2)
            }
            out.push(tri);
        }
    }
    (out.len() + 2 == ring.len()).then_some(out)
}
fn cap(m: &mut Mesh, limit: f32) {
    let mut next = BTreeMap::new();
    for ((a, b), e) in edges(m) {
        if let [(_, dir)] = e[..] {
            let (a, b) = if dir { (a, b) } else { (b, a) };
            if next.insert(a, b).is_some() {
                return;
            }
        }
    }
    while let Some((&a, _)) = next.first_key_value() {
        let mut ring = vec![];
        let mut p = a;
        while let Some(q) = next.remove(&p) {
            ring.push(p);
            p = q;
        }
        if p == a && (3..=128).contains(&ring.len()) {
            if let Some(tris) = patch(m, &ring, limit) {
                m.t.extend(tris);
            }
        }
    }
}
pub struct Clean {
    pub mesh: Mesh,
    pub synthetic: Vec<u8>,
    pub drift: f32,
    pub removed: usize,
}
pub fn clean(observed: &Mesh, h: f32, area: bool, anchors: &[V3]) -> Result<Clean> {
    let mut m = Mesh::from_soup(&observed.t.iter().map(|t| observed.tri(t)).collect::<Vec<_>>());
    let mut seen = HashSet::new();
    let pts = &m.v;
    m.t.retain(|&t| {
        let mut key = t;
        key.sort_unstable();
        let [a, b, c] = t.map(|i| pts[i as usize]);
        let v = cross(sub(b, a), sub(c, a));
        dot(v, v) > 1e-16 && seen.insert(key)
    });
    ensure!(!m.t.is_empty(), "No usable scan faces");
    let removed = orient(&mut m, area);
    let mut m = Mesh::from_soup(&m.t.iter().map(|t| m.tri(t)).collect::<Vec<_>>());
    let drift = taubin(&mut m, (h * 0.2).min(0.1), anchors);
    let old = m.t.len();
    if !area {
        cap(&mut m, (h * 3.).clamp(0.25, 2.));
    }
    let synthetic = (0..m.t.len()).map(|i| u8::from(i >= old)).collect();
    Ok(Clean {
        mesh: m,
        synthetic,
        drift,
        removed,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_edges_and_closes_small_patch() {
        let mut m = Mesh::from_soup(&shapes::cuboid([0.; 3], [1.; 3]));
        m.t.remove(1);
        m.t[4].swap(1, 2);
        let c = clean(&m, 0.6, false, &[]).unwrap();
        assert!(closed(&c.mesh));
        assert_eq!(c.synthetic.iter().sum::<u8>(), 1);
        assert_eq!(m.t.len(), 11);
        assert_eq!(c.mesh.size(), [1.; 3]);
    }
    #[test]
    fn taubin_budget() {
        let mut m = Mesh::from_soup(&[
            [[0., 0., 0.], [1., 0., 0.], [0.5, 0.5, 0.04]],
            [[1., 0., 0.], [1., 1., 0.], [0.5, 0.5, 0.04]],
            [[1., 1., 0.], [0., 1., 0.], [0.5, 0.5, 0.04]],
            [[0., 1., 0.], [0., 0., 0.], [0.5, 0.5, 0.04]],
        ]);
        let start = m.v.clone();
        assert_eq!(taubin(&mut m, 0.00001, &[]), 0.);
        assert_eq!(m.v, start);
        assert!(taubin(&mut m, 0.05, &[]) > 0.);
    }
}

/// Separating axes include in-plane edge normals to cover coplanar triangles.
/// Touching at a nonshared vertex is ambiguous for a solid and blocks approval.
pub fn intersects(a: [V3; 3], b: [V3; 3], allow_contact: bool) -> bool {
    let e = |t: [V3; 3]| [0, 1, 2].map(|i| sub(t[(i + 1) % 3], t[i]));
    let (u, v) = (e(a), e(b));
    let (n, m) = (cross(u[0], u[1]), cross(v[0], v[1]));
    let separated = |axis: V3| {
        if dot(axis, axis) < 1e-25 {
            return false;
        }
        let axis = norm(axis);
        let interval = |t: [V3; 3]| {
            let p = t.map(|x| dot(sub(x, a[0]), axis));
            (
                p.into_iter().fold(f32::INFINITY, f32::min),
                p.into_iter().fold(f32::NEG_INFINITY, f32::max),
            )
        };
        let ((l, h), (s, t)) = (interval(a), interval(b));
        if allow_contact {
            h <= s + 1e-5 || t <= l + 1e-5
        } else {
            h < s - 1e-5 || t < l - 1e-5
        }
    };
    if separated(n) || separated(m) {
        return false;
    }
    for x in u {
        if separated(cross(n, x)) {
            return false;
        }
        for y in v {
            if separated(cross(x, y)) {
                return false;
            }
        }
    }
    !v.iter().any(|&y| separated(cross(m, y)))
}

pub fn self_intersection(m: &Mesh, bvh: &crate::bvh::Bvh) -> bool {
    let mut budget = 32_000_000usize;
    bvh.overlaps(bvh, |i, j| {
        if budget == 0 {
            return true;
        }
        budget -= 1;
        let (a, b) = (m.t[i], m.t[j]);
        if a.iter().any(|v| b.contains(v)) {
            return false;
        }
        let (a, b) = (m.tri(&a), m.tri(&b));
        if (0..3)
            .any(|k| a.iter().all(|x| b.iter().all(|y| x[k] > y[k])) || a.iter().all(|x| b.iter().all(|y| x[k] < y[k])))
        {
            return false;
        }
        intersects(a, b, false)
    })
}
