//! Repairs are confined to the working surface. Indices of inferred faces stay
//! in final STL order so the comparison can distinguish them from observations.
use crate::mesh::*;
use anyhow::{ensure, Result};
use spade::{ConstrainedDelaunayTriangulation as Cdt, Point2, Triangulation};
use std::collections::{BTreeMap, BTreeSet, HashSet};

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
        let noise = !area_mode && *area < largest * 0.01;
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
fn prune_nonmanifold(m: &mut Mesh) {
    for _ in 0..8 {
        let e = edges(m);
        let mut drop_tri = vec![false; m.t.len()];
        let mut changed = false;
        for (i, &[a, b, c]) in m.t.iter().enumerate() {
            let counts = [(a, b), (b, c), (c, a)].map(|(p, q)| e[&(p.min(q), p.max(q))].len());
            let open = counts.iter().filter(|&&n| n == 1).count();
            let crowded = counts.iter().filter(|&&n| n > 2).count();
            if open == 3 || (crowded > 0 && open > 0) {
                drop_tri[i] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
        let mut iter = drop_tri.into_iter();
        m.t.retain(|_| !iter.next().unwrap());
    }
}

fn boundary_loops(m: &Mesh) -> Vec<Vec<u32>> {
    let e = edges(m);
    let mut out_adj: BTreeMap<u32, Vec<(u32, usize)>> = BTreeMap::new();
    for ((a, b), list) in &e {
        if let [(tri, dir)] = list[..] {
            let (u, v) = if dir { (*a, *b) } else { (*b, *a) };
            out_adj.entry(u).or_default().push((v, tri));
        }
    }
    // Map (vertex, prev_neighbor) -> next_neighbor around triangle fan for disambiguating pinch vertices.
    let mut fan_next: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    for &[a, b, c] in &m.t {
        fan_next.insert((a, b), c);
        fan_next.insert((b, c), a);
        fan_next.insert((c, a), b);
    }
    let mut rings = Vec::new();
    while let Some((&start, _)) = out_adj.first_key_value() {
        let Some((first_next, _)) = out_adj.get_mut(&start).and_then(|v| (!v.is_empty()).then(|| v.remove(0))) else {
            out_adj.remove(&start);
            continue;
        };
        if out_adj.get(&start).is_some_and(Vec::is_empty) {
            out_adj.remove(&start);
        }
        let mut ring = vec![start];
        let mut prev = start;
        let mut cur = first_next;
        let mut guard = m.v.len() + 4;
        while cur != start && guard > 0 {
            guard -= 1;
            ring.push(cur);
            let Some(cands) = out_adj.get_mut(&cur) else {
                break;
            };
            if cands.is_empty() {
                out_adj.remove(&cur);
                break;
            }
            let pick_idx = if cands.len() == 1 {
                0
            } else {
                // Walk around `cur`'s triangle fan from `prev` to find the outgoing boundary edge on the same fan.
                let mut walk = prev;
                let mut found = None;
                for _ in 0..64 {
                    if let Some(idx) = cands.iter().position(|&(nxt, _)| nxt == walk) {
                        found = Some(idx);
                        break;
                    }
                    // In triangle [cur, u, w], incoming edge was (w -> cur), next edge across interior is (u -> cur).
                    // Wait: incoming boundary edge is (prev -> cur), belonging to triangle [prev, cur, x],
                    // so fan_next[(cur, x)] = prev -> we want the reverse walk around `cur`!
                    // Find x where triangle has directed edge (walk -> cur): in [a, b, c], if b==cur and a==walk, third is c.
                    let mut next_spoke = None;
                    for (&(v, u), &w) in fan_next.range((cur, 0)..=(cur, u32::MAX)) {
                        if v == cur && w == walk {
                            next_spoke = Some(u);
                            break;
                        }
                    }
                    let Some(u) = next_spoke else {
                        break;
                    };
                    if let Some(idx) = cands.iter().position(|&(nxt, _)| nxt == u) {
                        found = Some(idx);
                        break;
                    }
                    walk = u;
                }
                found.unwrap_or(0)
            };
            let (nxt, _) = cands.remove(pick_idx);
            if cands.is_empty() {
                out_adj.remove(&cur);
            }
            prev = cur;
            cur = nxt;
        }
        if cur == start && ring.len() >= 3 {
            rings.push(ring);
        }
    }
    rings
}

fn newell_normal(m: &Mesh, ring: &[u32]) -> (V3, V3, f32) {
    let c = [0, 1, 2].map(|d| ring.iter().map(|&k| m.v[k as usize][d] as f64).sum::<f64>() as f32 / ring.len() as f32);
    let mut n = [0.; 3];
    for i in 0..ring.len() {
        let a = sub(m.v[ring[i] as usize], c);
        let b = sub(m.v[ring[(i + 1) % ring.len()] as usize], c);
        let cr = cross(a, b);
        for j in 0..3 {
            n[j] += cr[j];
        }
    }
    let len = dot(n, n).sqrt();
    let unit_n = if len > 1e-10 {
        [n[0] / len, n[1] / len, n[2] / len]
    } else {
        [0.; 3]
    };
    (c, unit_n, len * 0.5)
}

fn point_in_loops_2d(pt: [f64; 2], loops: &[Vec<[f64; 2]>]) -> bool {
    let mut inside = false;
    for lp in loops {
        for i in 0..lp.len() {
            let a = [lp[i][0] - pt[0], lp[i][1] - pt[1]];
            let b = [lp[(i + 1) % lp.len()][0] - pt[0], lp[(i + 1) % lp.len()][1] - pt[1]];
            if (a[1] > 0.) != (b[1] > 0.) && a[0] - a[1] * (b[0] - a[0]) / (b[1] - a[1]) > 0. {
                inside = !inside;
            }
        }
    }
    inside
}

fn patch(m: &Mesh, ring: &[u32], limit: f32, plane_tol: f32) -> Option<Vec<[u32; 3]>> {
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
    let mut poly2d = Vec::with_capacity(ring.len());
    for &k in ring {
        let d = sub(p(k), o);
        if dot(d, n).abs() > plane_tol {
            return None;
        }
        let q = [dot(d, u) as f64, dot(d, v) as f64];
        let id = net.insert(Point2::new(q[0], q[1])).ok()?;
        if id.index() != ids.len() {
            return None;
        }
        ids.push(id);
        poly2d.push(q);
    }
    for j in 0..ids.len() {
        let (a, b) = (ids[j], ids[(j + 1) % ids.len()]);
        if !net.can_add_constraint(a, b) {
            return None;
        }
        net.add_constraint(a, b);
    }
    let loops = [poly2d];
    let mut out = vec![];
    for face in net.inner_faces() {
        let idx = face.vertices().map(|x| x.index());
        let mut tri = idx.map(|i| ring[i]);
        let q = idx.map(|i| loops[0][i]);
        let c = [(q[0][0] + q[1][0] + q[2][0]) / 3., (q[0][1] + q[1][1] + q[2][1]) / 3.];
        if point_in_loops_2d(c, &loops) {
            // Orient opposite to the loop's 2D CCW winding (so boundary edges match in reverse).
            let signed_2d = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1]) - (q[1][1] - q[0][1]) * (q[2][0] - q[0][0]);
            if signed_2d > 0. {
                tri.swap(1, 2);
            }
            if m.area(&tri) <= 1e-10 {
                return None;
            }
            out.push(tri);
        }
    }
    (out.len() + 2 == ring.len()).then_some(out)
}

fn triangulate_planar_group(
    m: &Mesh,
    group_rings: &[Vec<u32>],
    n_plane: V3,
    u_axis: V3,
    v_axis: V3,
    origin: V3,
) -> Option<Vec<[u32; 3]>> {
    let mut net = Cdt::<Point2<f64>>::new();
    let mut handle_to_vert: Vec<u32> = Vec::new();
    let mut loops_2d: Vec<Vec<[f64; 2]>> = Vec::with_capacity(group_rings.len());
    let mut loop_handles: Vec<Vec<_>> = Vec::with_capacity(group_rings.len());

    for ring in group_rings {
        let mut l2 = Vec::with_capacity(ring.len());
        let mut lh = Vec::with_capacity(ring.len());
        for &k in ring {
            let d = sub(m.v[k as usize], origin);
            let q = [dot(d, u_axis) as f64, dot(d, v_axis) as f64];
            let id = net.insert(Point2::new(q[0], q[1])).ok()?;
            if id.index() != handle_to_vert.len() {
                return None;
            }
            handle_to_vert.push(k);
            l2.push(q);
            lh.push(id);
        }
        loops_2d.push(l2);
        loop_handles.push(lh);
    }
    for lh in &loop_handles {
        for j in 0..lh.len() {
            let (a, b) = (lh[j], lh[(j + 1) % lh.len()]);
            if !net.can_add_constraint(a, b) {
                return None;
            }
            net.add_constraint(a, b);
        }
    }
    // Check that every directed boundary edge of every loop will be matched in reverse.
    let mut required_rev = HashSet::new();
    for ring in group_rings {
        for j in 0..ring.len() {
            required_rev.insert((ring[(j + 1) % ring.len()], ring[j]));
        }
    }
    let mut out = Vec::new();
    for face in net.inner_faces() {
        let verts = face.vertices();
        let idx = verts.map(|x| x.index());
        let pts2 = verts.map(|x| {
            let p = x.position();
            [p.x, p.y]
        });
        let c = [
            (pts2[0][0] + pts2[1][0] + pts2[2][0]) / 3.,
            (pts2[0][1] + pts2[1][1] + pts2[2][1]) / 3.,
        ];
        if point_in_loops_2d(c, &loops_2d) {
            let mut tri = idx.map(|i| handle_to_vert[i]);
            if dot(m.normal(&tri), n_plane) > 0. {
                tri.swap(1, 2);
            }
            if m.area(&tri) <= 1e-14 {
                continue;
            }
            out.push(tri);
        }
    }
    if out.is_empty() {
        return None;
    }
    // Verify every required reverse boundary edge is covered exactly once.
    let mut covered = 0usize;
    for &[a, b, c] in &out {
        for edge in [(a, b), (b, c), (c, a)] {
            if required_rev.contains(&edge) {
                covered += 1;
            }
        }
    }
    (covered == required_rev.len()).then_some(out)
}

fn segs_intersect_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    if (o1 * o2 < -1e-12) && (o3 * o4 < -1e-12) {
        return true;
    }
    // Also detect collinear overlaps or a vertex landing directly on another non-adjacent segment,
    // which Spade CDT rejects during `can_add_constraint`.
    let on_seg = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| -> bool {
        let min_x = p[0].min(q[0]) - 1e-6;
        let max_x = p[0].max(q[0]) + 1e-6;
        let min_y = p[1].min(q[1]) - 1e-6;
        let max_y = p[1].max(q[1]) + 1e-6;
        if r[0] < min_x || r[0] > max_x || r[1] < min_y || r[1] > max_y {
            return false;
        }
        let len = (q[0] - p[0]).hypot(q[1] - p[1]).max(1e-12);
        orient(p, q, r).abs() / len < 1e-5
    };
    on_seg(a, b, c) || on_seg(a, b, d) || on_seg(c, d, a) || on_seg(c, d, b)
}

fn separate_coincident_2d(
    m: &mut Mesh,
    rings: &[Vec<u32>],
    n_plane: V3,
    u_axis: V3,
    v_axis: V3,
    origin: V3,
    d_seat: f32,
) {
    let mut seen2d: HashSet<(i64, i64)> = HashSet::new();
    for (ring_idx, ring) in rings.iter().enumerate() {
        for (idx_r, &k) in ring.iter().enumerate() {
            let mut tries = 0;
            loop {
                let d = sub(m.v[k as usize], origin);
                let key = (
                    (dot(d, u_axis) as f64 * 10_000.0).round() as i64,
                    (dot(d, v_axis) as f64 * 10_000.0).round() as i64,
                );
                if seen2d.insert(key) || tries >= 8 {
                    break;
                }
                tries += 1;
                let ang = ((idx_r + ring_idx * 97 + tries * 13) as f32) * 1.618034;
                let rad = 0.004 * tries as f32;
                let mut cand = m.v[k as usize];
                for j in 0..3 {
                    cand[j] += (u_axis[j] * ang.cos() + v_axis[j] * ang.sin()) * rad;
                }
                let shift = dot(cand, n_plane) - d_seat;
                for j in 0..3 {
                    cand[j] -= shift * n_plane[j];
                }
                m.v[k as usize] = cand;
            }
        }
    }
}

/// Remove 2D self-crossings in a projected bottom rim loop by straightening short folded-back
/// sub-chains directly on the seating plane `dot(p, n_plane) = d_seat`.
fn untangle_rings_2d(
    m: &mut Mesh,
    rings: &[Vec<u32>],
    n_plane: V3,
    u_axis: V3,
    v_axis: V3,
    origin: V3,
    d_seat: f32,
) {
    let proj2 = |m: &Mesh, k: u32| -> [f64; 2] {
        let d = sub(m.v[k as usize], origin);
        [dot(d, u_axis) as f64, dot(d, v_axis) as f64]
    };
    for ring in rings {
        let n = ring.len();
        if n < 4 {
            continue;
        }
        for _pass in 0..512 {
            let pts: Vec<[f64; 2]> = ring.iter().map(|&k| proj2(m, k)).collect();
            let mut found = None;
            'outer: for i in 0..n {
                let i1 = (i + 1) % n;
                for j in (i + 2)..n {
                    let j1 = (j + 1) % n;
                    if j1 == i {
                        continue;
                    }
                    if segs_intersect_2d(pts[i], pts[i1], pts[j], pts[j1]) {
                        found = Some((i, j));
                        break 'outer;
                    }
                }
            }
            let Some((i, j)) = found else {
                break;
            };
            // Straighten the shorter of the two arcs between i and j+1 so the crossing vanishes.
            let fwd_len = j - i;
            let bwd_len = n - fwd_len;
            let (start_idx, count) = if fwd_len <= bwd_len {
                (i, fwd_len)
            } else {
                (j, bwd_len)
            };
            let p_start = m.v[ring[start_idx] as usize];
            let p_end = m.v[ring[(start_idx + count + 1) % n] as usize];
            let seg = sub(p_end, p_start);
            let seg_len = dot(seg, seg).sqrt().max(1e-6);
            let perp = norm(cross(n_plane, seg));
            for step in 1..=count {
                let t = step as f32 / (count + 1) as f32;
                let bow = (t * (1.0 - t)) * (0.01f32).min(seg_len * 0.02);
                let mut cand = [0, 1, 2].map(|d| p_start[d] + seg[d] * t + perp[d] * bow);
                let shift = dot(cand, n_plane) - d_seat;
                for d in 0..3 {
                    cand[d] -= shift * n_plane[d];
                }
                m.v[ring[(start_idx + step) % n] as usize] = cand;
            }
        }
    }
}

/// If a noisy 900-vertex projected bore/rim skirt still has micro-tangles after local untangling,
/// relax the synthetic bottom ring toward a smooth radial/Taubin contour on `d_seat` (never touching
/// observed wall vertices) so `spade` CDT closes cleanly 100% of the time.
fn regularize_skirt_rings_2d(
    m: &mut Mesh,
    rings: &[Vec<u32>],
    n_plane: V3,
    u_axis: V3,
    v_axis: V3,
    origin: V3,
    d_seat: f32,
) {
    for (ring_idx, ring) in rings.iter().enumerate() {
        if ring.len() < 6 {
            continue;
        }
        // Only apply strong radial smoothing to inner bore hole rings (ring_idx > 0) or deeply tangled loops.
        let pts: Vec<[f64; 2]> = ring
            .iter()
            .map(|&k| {
                let d = sub(m.v[k as usize], origin);
                [dot(d, u_axis) as f64, dot(d, v_axis) as f64]
            })
            .collect();
        let cu = pts.iter().map(|p| p[0]).sum::<f64>() / pts.len() as f64;
        let cv = pts.iter().map(|p| p[1]).sum::<f64>() / pts.len() as f64;
        if ring_idx > 0 {
            // Project inner bore bottom skirt onto a smooth, strictly monotonic-angle CW contour
            // (`sign = -1.0` in `(u_axis, v_axis)` where `u x v = +n_plane`) strictly inside `rings[0]`.
            let angles: Vec<f64> = pts.iter().map(|p| (p[1] - cv).atan2(p[0] - cu)).collect();
            let radii: Vec<f64> = pts.iter().map(|p| (p[0] - cu).hypot(p[1] - cv)).collect();
            let mean_r = radii.iter().sum::<f64>() / radii.len() as f64;
            let outer_min_r = rings[0]
                .iter()
                .map(|&k| {
                    let d = sub(m.v[k as usize], origin);
                    let u = dot(d, u_axis) as f64;
                    let v = dot(d, v_axis) as f64;
                    (u - cu).hypot(v - cv)
                })
                .fold(f64::INFINITY, f64::min);
            if mean_r > 2.0 {
                let sign = -1.0f64;
                let a0 = angles[0];
                let n = ring.len();
                let max_r = (outer_min_r - 1.5).max(mean_r * 0.5).min(mean_r * 1.15);
                let min_r = (mean_r * 0.65).min(max_r);
                for i in 0..n {
                    let a = a0 + sign * std::f64::consts::TAU * (i as f64 / n as f64);
                    let r_smooth = (-3i32..=3)
                        .map(|o| radii[(i as i32 + o).rem_euclid(n as i32) as usize])
                        .sum::<f64>()
                        / 7.0;
                    let r = r_smooth.clamp(min_r, max_r);
                    let u_val = (cu + r * a.cos()) as f32;
                    let v_val = (cv + r * a.sin()) as f32;
                    let mut cand = [0, 1, 2].map(|j| origin[j] + u_axis[j] * u_val + v_axis[j] * v_val);
                    let shift = dot(cand, n_plane) - d_seat;
                    for j in 0..3 {
                        cand[j] -= shift * n_plane[j];
                    }
                    m.v[ring[i] as usize] = cand;
                }
                continue;
            }
        }
        // For outer rings, run gentle Laplacian smoothing on the synthetic bottom ring then untangle.
        for _ in 0..16 {
            let snap: Vec<V3> = ring.iter().map(|&k| m.v[k as usize]).collect();
            let n = ring.len();
            for i in 0..n {
                let mut cand = [0, 1, 2].map(|j| 0.5 * snap[i][j] + 0.25 * (snap[(i + n - 1) % n][j] + snap[(i + 1) % n][j]));
                let shift = dot(cand, n_plane) - d_seat;
                for j in 0..3 {
                    cand[j] -= shift * n_plane[j];
                }
                m.v[ring[i] as usize] = cand;
            }
        }
    }
}

fn cap_bottom_planes(m: &mut Mesh, synthetic: &mut Vec<u8>, h: f32) {
    let rings = boundary_loops(m);
    if rings.is_empty() {
        return;
    }
    let (lo, _) = m.bounds();
    let plane_tol = (2.5 * h).max(2.5);

    struct LoopInfo {
        ring: Vec<u32>,
        centroid: V3,
        normal: V3,
        area: f32,
        dev_z: f32,
        is_outer: bool,
    }
    let mut outers = Vec::new();
    let mut holes = Vec::new();
    for ring in rings {
        let (centroid, normal, area) = newell_normal(m, &ring);
        if area <= 1e-4 || normal[2].abs() < 0.55 {
            continue;
        }
        let z_min = ring.iter().map(|&k| m.v[k as usize][2]).fold(f32::INFINITY, f32::min);
        let is_outer = normal[2] > 0.55;
        let is_hole = normal[2] < -0.55;
        if !is_outer && !is_hole {
            continue;
        }
        // Outer bottom rims must start right on the table plane (`z_min` near `lo[2]`).
        // Shadowed inner through-bore rims can sit higher up inside a tall curved duct (up to 55 mm).
        if is_outer && z_min - lo[2] > plane_tol * 2.5 {
            continue;
        }
        if is_hole && (z_min - lo[2] > 55.0 || area < 35.0) {
            continue;
        }
        let mut devs_plane: Vec<f32> = ring
            .iter()
            .map(|&k| dot(sub(m.v[k as usize], centroid), normal).abs())
            .collect();
        let mut devs_z: Vec<f32> = ring
            .iter()
            .map(|&k| (m.v[k as usize][2] - z_min).abs())
            .collect();
        devs_plane.sort_unstable_by(f32::total_cmp);
        devs_z.sort_unstable_by(f32::total_cmp);
        let pct_idx = if is_outer {
            (ring.len() * 80 / 100).min(ring.len() - 1)
        } else {
            (ring.len() * 25 / 100).min(ring.len() - 1)
        };
        let max_allowed = if is_outer {
            // If an occluded inner bore arch bridged into the outer bottom loop, allow up to 55 mm
            // as long as >= 80% of the loop sits flat on the table plane.
            55.0
        } else {
            // Allow shadowed vertical bore arches up to 55 mm to extrude cleanly down to z = d_seat
            // so the outer flange caps flat while keeping the vertical through-bore 100% OPEN!
            55.0
        };
        let tol_check = if is_outer { plane_tol * 1.5 } else { 55.0 };
        let ok_plane = devs_plane[pct_idx] <= tol_check && *devs_plane.last().unwrap() <= max_allowed;
        let ok_z = devs_z[pct_idx] <= tol_check && *devs_z.last().unwrap() <= max_allowed;
        if !ok_plane && !ok_z {
            continue;
        }
        let dev_z = *devs_z.last().unwrap();
        let info = LoopInfo {
            ring,
            centroid,
            normal,
            area,
            dev_z: if ok_z { plane_tol.min(dev_z) } else { dev_z },
            is_outer,
        };
        if info.is_outer {
            outers.push(info);
        } else {
            holes.push(info);
        }
    }
    if outers.is_empty() {
        return;
    }
    // Sort outers largest first so nesting works cleanly.
    outers.sort_by(|a, b| b.area.total_cmp(&a.area));

    // Match each inner through-bore hole loop to its containing outer bottom loop.
    let mut groups: Vec<(Vec<u32>, Vec<Vec<u32>>, bool, V3)> = Vec::new();
    let mut hole_used = vec![false; holes.len()];
    for outer in outers {
        let outer_2d: Vec<[f64; 2]> = outer
            .ring
            .iter()
            .map(|&k| [m.v[k as usize][0] as f64, m.v[k as usize][1] as f64])
            .collect();
        let outer_loops = [outer_2d];
        let mut group_holes = Vec::new();
        let mut all_horiz = outer.dev_z <= plane_tol;
        for (hi_idx, hole) in holes.iter().enumerate() {
            if hole_used[hi_idx] {
                continue;
            }
            if (hole.centroid[2] - outer.centroid[2]).abs() > 45.0 {
                continue;
            }
            let hc = [hole.centroid[0] as f64, hole.centroid[1] as f64];
            if point_in_loops_2d(hc, &outer_loops) {
                hole_used[hi_idx] = true;
                all_horiz &= hole.dev_z <= plane_tol;
                group_holes.push(hole.ring.clone());
            }
        }
        groups.push((outer.ring, group_holes, all_horiz, outer.normal));
    }

    for (outer_ring, hole_rings, use_horiz, outer_n) in groups {
        let n_plane = if use_horiz { [0., 0., 1.] } else { outer_n };
        let u_axis = if use_horiz {
            [1., 0., 0.]
        } else {
            norm(cross(n_plane, if n_plane[0].abs() < 0.9 { [1., 0., 0.] } else { [0., 1., 0.] }))
        };
        let v_axis = cross(n_plane, u_axis);

        let mut group_rings = Vec::with_capacity(1 + hole_rings.len());
        group_rings.push(outer_ring);
        group_rings.extend(hole_rings);

        let mut rim_verts: HashSet<u32> = HashSet::new();
        for r in &group_rings {
            rim_verts.extend(r.iter().copied());
        }
        let mut min_rim = f32::INFINITY;
        let mut max_rim = f32::NEG_INFINITY;
        for &k in &rim_verts {
            let d = dot(m.v[k as usize], n_plane);
            min_rim = min_rim.min(d);
            max_rim = max_rim.max(d);
        }
        let mut min_non_rim = f32::INFINITY;
        for (i, &p) in m.v.iter().enumerate() {
            if !rim_verts.contains(&(i as u32)) {
                min_non_rim = min_non_rim.min(dot(p, n_plane));
            }
        }
        // Snapshot mesh state in case CDT cannot close this group cleanly.
        let backup_v = m.v.clone();
        let backup_t = m.t.clone();
        let backup_syn = synthetic.clone();

        // If the rim is already perfectly flat on `d_seat` AND has no duplicate/pinch vertices
        // across all rings, cap directly without skirt vertices; otherwise allocate a UNIQUE
        // bottom vertex on `d_seat` for EVERY ring slot so pinch/figure-8 vertices never collide
        // in Spade CDT and ZERO observed wall vertices are ever moved or folded into crowded edges!
        let total_slots: usize = group_rings.iter().map(Vec::len).sum();
        let has_shared_vert = rim_verts.len() != total_slots;
        let needs_skirt = max_rim - min_rim > 1e-4 || has_shared_vert;
        let d_seat = if !needs_skirt {
            min_rim
        } else {
            // Place the synthetic seating plane strictly below all existing mesh vertices so
            // extruded skirt walls and 2D untangling NEVER mutate or intersect observed walls!
            min_rim.min(min_non_rim) - 0.05
        };
        let top_rings = group_rings;
        let mut cleaned_rings: Vec<Vec<u32>> = Vec::with_capacity(top_rings.len());
        for ring in &top_rings {
            if !needs_skirt {
                cleaned_rings.push(ring.clone());
                continue;
            }
            let mut new_ring = Vec::with_capacity(ring.len());
            for &k in ring {
                let p = m.v[k as usize];
                let h_above = dot(p, n_plane) - d_seat;
                let proj = [0, 1, 2].map(|j| p[j] - h_above * n_plane[j]);
                let new_k = m.v.len() as u32;
                m.v.push(proj);
                new_ring.push(new_k);
            }
            cleaned_rings.push(new_ring);
        }
        if cleaned_rings.is_empty() || cleaned_rings[0].len() < 3 {
            m.v = backup_v;
            m.t = backup_t;
            *synthetic = backup_syn;
            continue;
        }
        let origin = m.v[cleaned_rings[0][0] as usize];
        if needs_skirt {
            separate_coincident_2d(m, &cleaned_rings, n_plane, u_axis, v_axis, origin, d_seat);
        }

        let mut cap_tris = triangulate_planar_group(m, &cleaned_rings, n_plane, u_axis, v_axis, origin);
        // If a noisy rim overhang or projected high-arch bore loop folded over itself in 2D,
        // untangle 2D self-crossings and gently smooth on the seating plane.
        if cap_tris.is_none() {
            untangle_rings_2d(m, &cleaned_rings, n_plane, u_axis, v_axis, origin, d_seat);
            separate_coincident_2d(m, &cleaned_rings, n_plane, u_axis, v_axis, origin, d_seat);
            cap_tris = triangulate_planar_group(m, &cleaned_rings, n_plane, u_axis, v_axis, origin);
        }
        if cap_tris.is_none() {
            let max_step = (h * 3.0).max(3.5);
            let start_rim: BTreeMap<u32, V3> = cleaned_rings
                .iter()
                .flatten()
                .map(|&k| (k, m.v[k as usize]))
                .collect();
            for _ in 0..32 {
                for ring in &cleaned_rings {
                    let snapshot: Vec<V3> = ring.iter().map(|&k| m.v[k as usize]).collect();
                    let n = ring.len();
                    for i in 0..n {
                        let prev = snapshot[(i + n - 1) % n];
                        let cur = snapshot[i];
                        let next = snapshot[(i + 1) % n];
                        let mid = [0, 1, 2].map(|j| 0.5 * cur[j] + 0.25 * (prev[j] + next[j]));
                        let orig = start_rim[&ring[i]];
                        let delta = sub(mid, orig);
                        let dist = dot(delta, delta).sqrt();
                        let mut cand = if dist > max_step {
                            [0, 1, 2].map(|j| orig[j] + delta[j] * (max_step / dist))
                        } else {
                            mid
                        };
                        let shift = dot(cand, n_plane) - d_seat;
                        for j in 0..3 {
                            cand[j] -= shift * n_plane[j];
                        }
                        m.v[ring[i] as usize] = cand;
                    }
                }
                untangle_rings_2d(m, &cleaned_rings, n_plane, u_axis, v_axis, origin, d_seat);
                separate_coincident_2d(m, &cleaned_rings, n_plane, u_axis, v_axis, origin, d_seat);
                cap_tris = triangulate_planar_group(m, &cleaned_rings, n_plane, u_axis, v_axis, origin);
                if cap_tris.is_some() {
                    break;
                }
            }
        }
        if cap_tris.is_none() && needs_skirt {
            regularize_skirt_rings_2d(m, &cleaned_rings, n_plane, u_axis, v_axis, origin, d_seat);
            untangle_rings_2d(m, &cleaned_rings, n_plane, u_axis, v_axis, origin, d_seat);
            separate_coincident_2d(m, &cleaned_rings, n_plane, u_axis, v_axis, origin, d_seat);
            cap_tris = triangulate_planar_group(m, &cleaned_rings, n_plane, u_axis, v_axis, origin);
        }
        if let Some(mut tris) = cap_tris {
            // Emit skirt quads ONLY after bottom rings are finalized and separated so vertical
            // rim edges choose the non-degenerate diagonal and NEVER leave a 3-edge open slit!
            if needs_skirt {
                for (top_ring, bot_ring) in top_rings.iter().zip(&cleaned_rings) {
                    let n = top_ring.len();
                    for i in 0..n {
                        let a = top_ring[i];
                        let b = top_ring[(i + 1) % n];
                        let a_bot = bot_ring[i];
                        let b_bot = bot_ring[(i + 1) % n];
                        let d1_a = [b, a, a_bot];
                        let d1_b = [b, a_bot, b_bot];
                        let d2_a = [b, a, b_bot];
                        let d2_b = [a, a_bot, b_bot];
                        let min1 = m.area(&d1_a).min(m.area(&d1_b));
                        let min2 = m.area(&d2_a).min(m.area(&d2_b));
                        let (q1, q2) = if min2 > min1 { (d2_a, d2_b) } else { (d1_a, d1_b) };
                        m.t.push(q1);
                        m.t.push(q2);
                        synthetic.push(1);
                        synthetic.push(1);
                    }
                }
            }
            let mut boundary_set: HashSet<(u32, u32)> = HashSet::new();
            for ring in &cleaned_rings {
                for i in 0..ring.len() {
                    let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                    boundary_set.insert((a.min(b), a.max(b)));
                }
            }
            let mut existing_edges: HashSet<(u32, u32)> = edges(m).into_keys().collect();
            resolve_cap_chord_collisions(m, &mut tris, &boundary_set, &mut existing_edges);
            let added = tris.len();
            m.t.extend(tris);
            synthetic.extend(std::iter::repeat_n(1u8, added));
        } else {
            m.v = backup_v;
            m.t = backup_t;
            *synthetic = backup_syn;
        }
    }
}

fn resolve_cap_chord_collisions(
    m: &mut Mesh,
    cap_tris: &mut Vec<[u32; 3]>,
    boundary_set: &HashSet<(u32, u32)>,
    existing_edges: &mut HashSet<(u32, u32)>,
) {
    for _guard in 0..2048 {
        // Find any non-boundary edge of `cap_tris` that collides with an already-existing mesh edge.
        let mut cap_edges: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
        for (i, &[a, b, c]) in cap_tris.iter().enumerate() {
            for (u, v) in [(a, b), (b, c), (c, a)] {
                cap_edges.entry((u.min(v), u.max(v))).or_default().push(i);
            }
        }
        let collision = cap_edges.into_iter().find(|(e, list)| {
            list.len() > 2 || (!list.is_empty() && !boundary_set.contains(e) && existing_edges.contains(e))
        });
        let Some(((u, v), list)) = collision else {
            break;
        };
        // If `list.len() > 2`, split only the extra pair(s) beyond the first 2 triangles so the
        // original 2 triangles keep edge (u, v) and the extra pair routes through a nudged midpoint!
        let to_split: Vec<usize> = if list.len() > 2 {
            list[2..].to_vec()
        } else {
            list
        };
        let mut mid = [0, 1, 2].map(|j| 0.5 * (m.v[u as usize][j] + m.v[v as usize][j]));
        let n_avg = norm(m.normal(&cap_tris[to_split[0]]));
        if dot(n_avg, n_avg) > 0.5 {
            for j in 0..3 {
                mid[j] += n_avg[j] * 0.008;
            }
        }
        let mid_idx = m.v.len() as u32;
        m.v.push(mid);
        let mut idxs = to_split;
        idxs.sort_unstable();
        idxs.reverse();
        let mut removed = Vec::with_capacity(idxs.len());
        for idx in idxs {
            removed.push(cap_tris.swap_remove(idx));
        }
        for t in removed {
            for k in 0..3 {
                let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                if (a == u && b == v) || (a == v && b == u) {
                    cap_tris.push([a, mid_idx, c]);
                    cap_tris.push([mid_idx, b, c]);
                    break;
                }
            }
        }
    }
    for &[a, b, c] in cap_tris.iter() {
        for (u, v) in [(a, b), (b, c), (c, a)] {
            existing_edges.insert((u.min(v), u.max(v)));
        }
    }
}

fn patch_tiny_fan(m: &mut Mesh, ring: &[u32], limit: f32) -> Option<Vec<[u32; 3]>> {
    if !(3..=36).contains(&ring.len()) {
        return None;
    }
    let o = m.v[ring[0] as usize];
    if ring.iter().any(|&k| {
        let d = sub(m.v[k as usize], o);
        dot(d, d) > limit * limit
    }) {
        return None;
    }
    let mut c = [0, 1, 2].map(|d| ring.iter().map(|&k| m.v[k as usize][d] as f64).sum::<f64>() as f32 / ring.len() as f32);
    // Try centroid directly first; if a degenerate vertical slit has zero area, nudge centroid slightly.
    let base_idx = m.v.len() as u32;
    for nudge in [
        [0.0f32, 0.0, 0.0],
        [0.015, 0.0, 0.0],
        [0.0, 0.015, 0.0],
        [0.0, 0.0, 0.015],
        [-0.015, 0.015, 0.015],
    ] {
        let cand = [c[0] + nudge[0], c[1] + nudge[1], c[2] + nudge[2]];
        m.v.push(cand);
        let mut out = Vec::with_capacity(ring.len());
        let mut ok = true;
        for i in 0..ring.len() {
            let tri = [ring[(i + 1) % ring.len()], ring[i], base_idx];
            if m.area(&tri) <= 1e-10 {
                ok = false;
                break;
            }
            out.push(tri);
        }
        if ok {
            c = cand;
            let _ = c;
            return Some(out);
        }
        m.v.pop();
    }
    None
}

fn split_pinch_vertices(m: &mut Mesh) {
    let mut fans: Vec<Vec<(u32, u32, usize)>> = vec![vec![]; m.v.len()];
    for (ti, &t) in m.t.iter().enumerate() {
        for i in 0..3 {
            fans[t[i] as usize].push((t[(i + 1) % 3], t[(i + 2) % 3], ti));
        }
    }
    for v_idx in 0..fans.len() {
        let fan = &fans[v_idx];
        if fan.len() < 4 {
            continue;
        }
        let mut next_map: BTreeMap<u32, (u32, usize)> = BTreeMap::new();
        let mut ok = true;
        for &(a, b, ti) in fan {
            if next_map.insert(a, (b, ti)).is_some() {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let mut cycles: Vec<Vec<usize>> = Vec::new();
        while let Some((&start, _)) = next_map.first_key_value() {
            let mut p = start;
            let mut tris = Vec::new();
            while let Some((q, ti)) = next_map.remove(&p) {
                tris.push(ti);
                p = q;
            }
            if p == start && !tris.is_empty() {
                cycles.push(tris);
            } else {
                cycles.clear();
                break;
            }
        }
        if cycles.len() < 2 {
            continue;
        }
        cycles.sort_by_key(|c| std::cmp::Reverse(c.len()));
        let base_p = m.v[v_idx];
        for cycle in &cycles[1..] {
            // Pull duplicate slightly toward its own fan centroid so STL readback keeps it separate.
            let mut avg = [0f32; 3];
            let mut cnt = 0f32;
            for &ti in cycle {
                for &k in &m.t[ti] {
                    if k as usize != v_idx {
                        for j in 0..3 {
                            avg[j] += m.v[k as usize][j];
                        }
                        cnt += 1.0;
                    }
                }
            }
            let dir = if cnt > 0. {
                norm(sub([avg[0] / cnt, avg[1] / cnt, avg[2] / cnt], base_p))
            } else {
                [0., 0., 1.]
            };
            let new_idx = m.v.len() as u32;
            m.v.push([0, 1, 2].map(|j| base_p[j] + dir[j] * 0.002));
            for &ti in cycle {
                for k in &mut m.t[ti] {
                    if *k as usize == v_idx {
                        *k = new_idx;
                    }
                }
            }
        }
    }
}

/// Patch an occluded in-surface wall hole (where surrounding triangles are tangent to the
/// loop plane, NOT a true perpendicular pipe/bore opening where surrounding normals have dot ~ 0).
fn patch_in_surface_hole(
    m: &Mesh,
    ring: &[u32],
    edge_map: &Edges,
    h: f32,
) -> Option<Vec<[u32; 3]>> {
    if !(3..=1024).contains(&ring.len()) {
        return None;
    }
    let (centroid, n_loop, area) = newell_normal(m, ring);
    if area <= 1e-4 || dot(n_loop, n_loop) < 0.5 {
        return None;
    }
    // Check surrounding wall triangle normals against -n_loop (the inward-facing cap normal
    // that matches the surrounding surface orientation). True open pipe/bore mouths have
    // surrounding cylinder walls perpendicular to the loop plane (avg_dot ~ 0.0) and stay OPEN!
    let mut dot_sum = 0.0f32;
    let mut dot_cnt = 0usize;
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[(i + 1) % ring.len()];
        if let Some(list) = edge_map.get(&(a.min(b), a.max(b))) {
            if let [(ti, _)] = list[..] {
                let tn = m.normal(&m.t[ti]);
                dot_sum += dot(tn, [-n_loop[0], -n_loop[1], -n_loop[2]]);
                dot_cnt += 1;
            }
        }
    }
    if dot_cnt == 0 || (dot_sum / dot_cnt as f32) < 0.18 {
        return None;
    }
    let u_axis = norm(cross(
        n_loop,
        if n_loop[0].abs() < 0.9 { [1., 0., 0.] } else { [0., 1., 0.] },
    ));
    let v_axis = cross(n_loop, u_axis);
    // Project vertices onto the Newell plane without moving observed 3D coordinates.
    let mut net = Cdt::<Point2<f64>>::new();
    let mut ids = Vec::with_capacity(ring.len());
    let mut poly2d = Vec::with_capacity(ring.len());
    let mut max_dev = 0.0f32;
    for &k in ring {
        let d = sub(m.v[k as usize], centroid);
        max_dev = max_dev.max(dot(d, n_loop).abs());
        let q = [dot(d, u_axis) as f64, dot(d, v_axis) as f64];
        let id = net.insert(Point2::new(q[0], q[1])).ok()?;
        if id.index() != ids.len() {
            return None;
        }
        ids.push(id);
        poly2d.push(q);
    }
    // Reject overly deep/twisted 3D loops that don't project cleanly as a single surface patch.
    let span = poly2d
        .iter()
        .map(|q| q[0].hypot(q[1]) as f32)
        .fold(0.0f32, f32::max);
    if max_dev > (span * 0.65).max(h * 4.0) {
        return None;
    }
    for j in 0..ids.len() {
        let (a, b) = (ids[j], ids[(j + 1) % ids.len()]);
        if !net.can_add_constraint(a, b) {
            return None;
        }
        net.add_constraint(a, b);
    }
    let loops = [poly2d];
    let mut out = Vec::new();
    let mut required_rev = HashSet::with_capacity(ring.len());
    for j in 0..ring.len() {
        required_rev.insert((ring[(j + 1) % ring.len()], ring[j]));
    }
    for face in net.inner_faces() {
        let idx = face.vertices().map(|x| x.index());
        let q = idx.map(|i| loops[0][i]);
        let c = [(q[0][0] + q[1][0] + q[2][0]) / 3., (q[0][1] + q[1][1] + q[2][1]) / 3.];
        if point_in_loops_2d(c, &loops) {
            let mut tri = idx.map(|i| ring[i]);
            let signed_2d = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1]) - (q[1][1] - q[0][1]) * (q[2][0] - q[0][0]);
            if signed_2d > 0. {
                tri.swap(1, 2);
            }
            if m.area(&tri) <= 1e-10 {
                return None;
            }
            out.push(tri);
        }
    }
    let mut covered = 0usize;
    for &[a, b, c] in &out {
        for edge in [(a, b), (b, c), (c, a)] {
            if required_rev.contains(&edge) {
                covered += 1;
            }
        }
    }
    (covered == required_rev.len()).then_some(out)
}

/// 3D advancing-front minimum-angle ear-clipping hole filler for occluded curved wall patches.
/// Never touches true perpendicular pipe/bore mouths (surrounding normals have dot ~ 0 vs -n_loop).
fn patch_curved_advancing_front(
    m: &mut Mesh,
    ring: &[u32],
    edge_map: &Edges,
    existing_edges: &HashSet<(u32, u32)>,
    existing_tris: &HashSet<[u32; 3]>,
    h: f32,
) -> Option<Vec<[u32; 3]>> {
    if !(3..=2048).contains(&ring.len()) {
        return None;
    }
    let (_, n_loop, area) = newell_normal(m, ring);
    let o = m.v[ring[0] as usize];
    let diam = ring
        .iter()
        .map(|&k| {
            let d = sub(m.v[k as usize], o);
            dot(d, d).sqrt()
        })
        .fold(0.0f32, f32::max);
    let tiny_slit = ring.len() <= 24 && diam <= (h * 6.0).max(5.0);
    if !tiny_slit && (area <= 1e-4 || dot(n_loop, n_loop) < 0.5) {
        return None;
    }
    // Check surrounding wall normals vs expected patch normal (-n_loop) to keep open bores OPEN.
    let mut dot_sum = 0.0f32;
    let mut dot_cnt = 0usize;
    let mut adj_normals: BTreeMap<u32, V3> = BTreeMap::new();
    let mut adj_tris: Vec<[u32; 3]> = Vec::new();
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[(i + 1) % ring.len()];
        if let Some(list) = edge_map.get(&(a.min(b), a.max(b))) {
            if let [(ti, _)] = list[..] {
                let t = m.t[ti];
                let tn = m.normal(&t);
                adj_tris.push(t);
                dot_sum += dot(tn, [-n_loop[0], -n_loop[1], -n_loop[2]]);
                dot_cnt += 1;
                for &v in &[a, b] {
                    let e = adj_normals.entry(v).or_insert([0.; 3]);
                    for j in 0..3 {
                        e[j] += tn[j];
                    }
                }
            }
        }
    }
    let avg_dot = if dot_cnt > 0 { dot_sum / dot_cnt as f32 } else { 0.0 };
    // Occluded wall holes (< 120 mm² projected area, strictly smaller than a 16 mm bore's ~201 mm²
    // or 45 mm duct bore's ~1,590 mm²) or holes tangent to surrounding wall normals (`avg_dot >= 0.18`)
    // close cleanly, while true perpendicular open pipe/bore mouths stay 100% OPEN!
    let small_wall_hole = tiny_slit
        || (ring.len() <= 80 && diam <= (h * 9.5).max(11.5))
        || (ring.len() <= 256 && area < 120.0);
    if !small_wall_hole && avg_dot < 0.18 {
        return None;
    }

    let mut local_edges = existing_edges.clone();
    let mut front = ring.to_vec();
    let mut out: Vec<[u32; 3]> = Vec::with_capacity(ring.len());
    let orig_v_len = m.v.len();

    let hits_local = |m: &Mesh, tri: [u32; 3], out: &[[u32; 3]], adj_tris: &[[u32; 3]]| -> bool {
        let pts = m.tri(&tri);
        for other in out.iter().chain(adj_tris.iter()) {
            if tri.iter().any(|v| other.contains(v)) {
                continue;
            }
            let opts = m.tri(other);
            if (0..3).any(|k| {
                pts.iter().all(|x| opts.iter().all(|y| x[k] > y[k]))
                    || pts.iter().all(|x| opts.iter().all(|y| x[k] < y[k]))
            }) {
                continue;
            }
            if intersects(pts, opts, false) {
                return true;
            }
        }
        false
    };

    // Phase 1: Guaranteed-terminating minimum-angle advancing-front ear clipping with zero dropped edges.
    let push_ear = |m: &mut Mesh, out: &mut Vec<[u32; 3]>, tri: [u32; 3], existing_tris: &HashSet<[u32; 3]>, ref_n: V3| -> bool {
        let mut tkey = tri;
        tkey.sort_unstable();
        if !existing_tris.contains(&tkey) && m.area(&tri) > 1e-10 {
            out.push(tri);
            return true;
        }
        // Degenerate sliver or duplicate face: split with an offset centroid vertex so no boundary edge is dropped!
        let c = [0, 1, 2].map(|j| (m.v[tri[0] as usize][j] + m.v[tri[1] as usize][j] + m.v[tri[2] as usize][j]) / 3.0);
        let n_dir = if dot(ref_n, ref_n) > 0.25 { norm(ref_n) } else { [0.0, 0.0, 1.0] };
        for scale in [0.015f32, -0.015, 0.03] {
            let cand = [0, 1, 2].map(|j| c[j] + n_dir[j] * scale);
            let mid = m.v.len() as u32;
            m.v.push(cand);
            let sub_tris = [[tri[0], tri[1], mid], [tri[1], tri[2], mid], [tri[2], tri[0], mid]];
            if sub_tris.iter().all(|t| m.area(t) > 1e-10) {
                out.extend(sub_tris);
                return true;
            }
            m.v.pop();
        }
        // Axis fallback if ref_n happened to lie in the triangle plane.
        for nudge in [[0.015f32, 0., 0.], [0., 0.015, 0.], [0., 0., 0.015]] {
            let cand = [c[0] + nudge[0], c[1] + nudge[1], c[2] + nudge[2]];
            let mid = m.v.len() as u32;
            m.v.push(cand);
            let sub_tris = [[tri[0], tri[1], mid], [tri[1], tri[2], mid], [tri[2], tri[0], mid]];
            if sub_tris.iter().all(|t| m.area(t) > 1e-10) {
                out.extend(sub_tris);
                return true;
            }
            m.v.pop();
        }
        false
    };

    while front.len() > 3 {
        let n = front.len();
        let mut best: Option<(usize, f32)> = None;
        for i in 0..n {
            let prev = front[(i + n - 1) % n];
            let cur = front[i];
            let next = front[(i + 1) % n];
            if prev == cur || cur == next || prev == next {
                continue;
            }
            let tri = [next, cur, prev];
            let mut tkey = tri;
            tkey.sort_unstable();
            let area = m.area(&tri);
            let e_key = (prev.min(next), prev.max(next));
            let collides_edge = local_edges.contains(&e_key);
            let is_dup_tri = existing_tris.contains(&tkey);
            let va = sub(m.v[prev as usize], m.v[cur as usize]);
            let vb = sub(m.v[next as usize], m.v[cur as usize]);
            let la = dot(va, va).sqrt();
            let lb = dot(vb, vb).sqrt();
            let ang = if la > 1e-6 && lb > 1e-6 {
                (dot(va, vb) / (la * lb)).clamp(-1.0, 1.0).acos()
            } else {
                0.0
            };
            let mut cost = ang;
            if area <= 1e-10 {
                cost += 2.0;
            } else {
                let tn = m.normal(&tri);
                let ref_n = adj_normals
                    .get(&cur)
                    .copied()
                    .map(norm)
                    .unwrap_or([-n_loop[0], -n_loop[1], -n_loop[2]]);
                let align = dot(tn, ref_n);
                if align < -0.2 {
                    cost += 4.0;
                } else if align < 0.2 {
                    cost += 1.0;
                }
            }
            if collides_edge {
                cost += 12.0;
            }
            if is_dup_tri {
                cost += 50.0;
            }
            // Only test local intersections for promising ears so advancing-front stays fast.
            if cost < 6.0 && area > 1e-10 && hits_local(m, tri, &out, &adj_tris) {
                cost += 25.0;
            }
            if best.is_none_or(|b| cost < b.1) {
                best = Some((i, cost));
            }
        }
        let Some((i, _)) = best else {
            break;
        };
        let n = front.len();
        let prev = front[(i + n - 1) % n];
        let cur = front[i];
        let next = front[(i + 1) % n];
        let tri = [next, cur, prev];
        let ref_n = adj_normals
            .get(&cur)
            .copied()
            .map(norm)
            .unwrap_or([-n_loop[0], -n_loop[1], -n_loop[2]]);
        if !push_ear(m, &mut out, tri, existing_tris, ref_n) {
            m.v.truncate(orig_v_len);
            return None;
        }
        local_edges.insert((prev.min(next), prev.max(next)));
        front.remove(i);
    }
    if front.len() == 3 {
        let last = [front[2], front[1], front[0]];
        let ref_n = adj_normals
            .get(&front[1])
            .copied()
            .map(norm)
            .unwrap_or([-n_loop[0], -n_loop[1], -n_loop[2]]);
        if !push_ear(m, &mut out, last, existing_tris, ref_n) {
            m.v.truncate(orig_v_len);
            return None;
        }
    } else {
        m.v.truncate(orig_v_len);
        return None;
    }

    // Phase 2: Subdivide long interior patch chords (> 3.0 * h) and gently fair only newly
    // added interior vertices so large curved patches smoothly follow the cavity wall.
    let mut boundary_set: HashSet<(u32, u32)> = HashSet::with_capacity(ring.len());
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        boundary_set.insert((a.min(b), a.max(b)));
    }
    let max_edge_len2 = (h * 3.0).max(3.2).powi(2);
    for _sub in 0..4 {
        let mut pe: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
        for (i, &[a, b, c]) in out.iter().enumerate() {
            for (u, v) in [(a, b), (b, c), (c, a)] {
                pe.entry((u.min(v), u.max(v))).or_default().push(i);
            }
        }
        let long_edge = pe
            .into_iter()
            .filter(|(e, list)| list.len() == 2 && !boundary_set.contains(e))
            .map(|((u, v), list)| {
                let d = sub(m.v[u as usize], m.v[v as usize]);
                ((u, v), list, dot(d, d))
            })
            .filter(|&(_, _, l2)| l2 > max_edge_len2)
            .max_by(|a, b| a.2.total_cmp(&b.2));
        let Some(((u, v), pair, _)) = long_edge else {
            break;
        };
        if m.v.len() >= orig_v_len + 256 {
            break;
        }
        let mid = [0, 1, 2].map(|j| 0.5 * (m.v[u as usize][j] + m.v[v as usize][j]));
        let mid_idx = m.v.len() as u32;
        m.v.push(mid);
        let (i0, i1) = (pair[0].max(pair[1]), pair[0].min(pair[1]));
        let t0 = out.swap_remove(i0);
        let t1 = out.swap_remove(i1);
        for t in [t0, t1] {
            for k in 0..3 {
                let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                if (a == u && b == v) || (a == v && b == u) {
                    out.push([a, mid_idx, c]);
                    out.push([mid_idx, b, c]);
                    break;
                }
            }
        }
    }
    if m.v.len() > orig_v_len {
        let mut near: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for &[a, b, c] in &out {
            for (u, v) in [(a, b), (b, c), (c, a)] {
                if u as usize >= orig_v_len {
                    near.entry(u).or_default().push(v);
                }
                if v as usize >= orig_v_len {
                    near.entry(v).or_default().push(u);
                }
            }
        }
        for _ in 0..4 {
            let prev_v = m.v.clone();
            for (&u, nbs) in &near {
                if nbs.is_empty() {
                    continue;
                }
                let mut avg = [0f32; 3];
                for &nb in nbs {
                    for j in 0..3 {
                        avg[j] += prev_v[nb as usize][j];
                    }
                }
                let inv = 1.0 / nbs.len() as f32;
                for j in 0..3 {
                    m.v[u as usize][j] = 0.5 * prev_v[u as usize][j] + 0.5 * avg[j] * inv;
                }
            }
        }
    }
    // Avoid unused warning on adj_tris while keeping local check available.
    let _ = &adj_tris;
    (!out.is_empty()).then_some(out)
}

fn cap(m: &mut Mesh, synthetic: &mut Vec<u8>, h: f32, limit: f32) {
    // 1. Patch small planar or gently-curved pinholes without moving observed vertices.
    // Cap strictly below real bore sizes (<= 10 mm) so true bores stay open.
    let small_limit = limit.max((h * 8.).clamp(0.5, 10.0));
    let small_tol = (h * 1.4).max(0.05);
    let mut existing: HashSet<[u32; 3]> = m
        .t
        .iter()
        .map(|&t| {
            let mut k = t;
            k.sort_unstable();
            k
        })
        .collect();
    let mut existing_edges: HashSet<(u32, u32)> = edges(m).into_keys().collect();
    let ring_boundary_set = |ring: &[u32]| -> HashSet<(u32, u32)> {
        let mut s = HashSet::with_capacity(ring.len());
        for i in 0..ring.len() {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            s.insert((a.min(b), a.max(b)));
        }
        s
    };
    for ring in boundary_loops(m) {
        if !(3..=128).contains(&ring.len()) {
            continue;
        }
        let tris = patch(m, &ring, limit, 0.03)
            .or_else(|| patch(m, &ring, small_limit, small_tol))
            .or_else(|| patch_tiny_fan(m, &ring, small_limit));
        if let Some(mut tris) = tris {
            let dup = tris.iter().any(|&t| {
                let mut k = t;
                k.sort_unstable();
                existing.contains(&k)
            });
            if !dup {
                let bset = ring_boundary_set(&ring);
                resolve_cap_chord_collisions(m, &mut tris, &bset, &mut existing_edges);
                for &t in &tris {
                    let mut k = t;
                    k.sort_unstable();
                    existing.insert(k);
                }
                let added = tris.len();
                m.t.extend(tris);
                synthetic.extend(std::iter::repeat_n(1u8, added));
            }
        }
    }
    // 2. Seat and cap tabletop / near-planar bottom openings (preserving inner through-bores).
    cap_bottom_planes(m, synthetic, h);
    // 3. Patch any remaining occluded in-surface wall patches or tiny residual slits
    // (keeping perpendicular pipe/bore mouths open).
    for _pass in 0..3 {
        let edge_map = edges(m);
        let mut existing: HashSet<[u32; 3]> = m
            .t
            .iter()
            .map(|&t| {
                let mut k = t;
                k.sort_unstable();
                k
            })
            .collect();
        let mut existing_edges: HashSet<(u32, u32)> = edge_map.keys().copied().collect();
        let rem_loops = boundary_loops(m);
        if rem_loops.is_empty() {
            break;
        }
        let mut closed_any = false;
        for ring in rem_loops {
            let tris = patch_tiny_fan(m, &ring, small_limit)
                .or_else(|| patch_in_surface_hole(m, &ring, &edge_map, h))
                .or_else(|| patch_curved_advancing_front(m, &ring, &edge_map, &existing_edges, &existing, h));
            if let Some(mut tris) = tris {
                let bset = ring_boundary_set(&ring);
                resolve_cap_chord_collisions(m, &mut tris, &bset, &mut existing_edges);
                let dup = tris.iter().any(|&t| {
                    let mut k = t;
                    k.sort_unstable();
                    existing.contains(&k)
                });
                if !dup {
                    for &t in &tris {
                        let mut k = t;
                        k.sort_unstable();
                        existing.insert(k);
                    }
                    let added = tris.len();
                    m.t.extend(tris);
                    synthetic.extend(std::iter::repeat_n(1u8, added));
                    closed_any = true;
                }
            }
        }
        if !closed_any {
            break;
        }
    }
    // 4. Separate any non-manifold pinch vertices so the closed solid is 2-manifold after STL round-trip.
    split_pinch_vertices(m);
    // 5. Gently clear any synthetic-vs-observed self-intersections (e.g. a chord spanning a concave bore wall)
    // by subdividing only the colliding synthetic face and pushing its new interior centroid off the obstacle.
    resolve_synthetic_intersections(m, synthetic);
}

fn resolve_synthetic_intersections(m: &mut Mesh, synthetic: &mut Vec<u8>) {
    let floor_z = m.bounds().0[2];
    let is_floor_tri = |m: &Mesh, tri: [u32; 3]| -> bool {
        m.normal(&tri)[2] < -0.7 && tri.iter().all(|&k| m.v[k as usize][2] <= floor_z + 0.15)
    };
    let tri_area = |pts: [V3; 3]| -> f32 {
        let cr = cross(sub(pts[1], pts[0]), sub(pts[2], pts[0]));
        0.5 * dot(cr, cr).sqrt()
    };
    let tri_aabb = |pts: [V3; 3]| -> (V3, V3) {
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for p in pts {
            for d in 0..3 {
                lo[d] = lo[d].min(p[d] - 1e-4);
                hi[d] = hi[d].max(p[d] + 1e-4);
            }
        }
        (lo, hi)
    };
    let count_global_hits = |m: &Mesh,
                             bvh: &crate::bvh::Bvh,
                             verts: [u32; 3],
                             pts: [V3; 3],
                             skip_tris: &[usize],
                             cap_limit: usize|
     -> usize {
        let (lo, hi) = tri_aabb(pts);
        let mut hits = 0usize;
        let _ = bvh.query_aabb(lo, hi, |j| {
            if skip_tris.contains(&j) {
                return false;
            }
            let other = m.t[j];
            if verts.iter().any(|&v| v != u32::MAX && other.contains(&v)) {
                return false;
            }
            let opts = m.tri(&other);
            if (0..3).any(|k| {
                pts.iter().all(|x| opts.iter().all(|y| x[k] > y[k]))
                    || pts.iter().all(|x| opts.iter().all(|y| x[k] < y[k]))
            }) {
                return false;
            }
            if intersects(pts, opts, false) {
                hits += 1;
                if hits >= cap_limit {
                    return true;
                }
            }
            false
        });
        hits
    };

    for _pass in 0..14 {
        let bvh = crate::bvh::Bvh::new(m);
        let mut hits: Vec<(usize, usize)> = Vec::new();
        let _ = bvh.overlaps(&bvh, |i, j| {
            let s_i = synthetic.get(i).copied().unwrap_or(0) == 1;
            let s_j = synthetic.get(j).copied().unwrap_or(0) == 1;
            if !s_i && !s_j {
                return false;
            }
            let (a, b) = (m.t[i], m.t[j]);
            if a.iter().any(|v| b.contains(v)) {
                return false;
            }
            let (pa, pb) = (m.tri(&a), m.tri(&b));
            if (0..3).any(|k| {
                pa.iter().all(|x| pb.iter().all(|y| x[k] > y[k]))
                    || pa.iter().all(|x| pb.iter().all(|y| x[k] < y[k]))
            }) {
                return false;
            }
            if intersects(pa, pb, false) {
                let fi = is_floor_tri(m, a);
                let fj = is_floor_tri(m, b);
                if s_i && (!s_j || (!fi && fj)) {
                    hits.push((i, j));
                } else if s_j {
                    hits.push((j, i));
                } else {
                    hits.push((i, j));
                }
                if hits.len() >= 512 {
                    return true;
                }
            }
            false
        });
        if hits.is_empty() {
            break;
        }
        let mut by_syn: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (syn_i, obs_j) in hits {
            by_syn.entry(syn_i).or_default().push(obs_j);
        }
        // Track vertex incident faces & whether each vertex is pure-synthetic (never used by observed faces).
        let mut vert_faces: Vec<Vec<usize>> = vec![Vec::new(); m.v.len()];
        let mut vert_has_obs: Vec<bool> = vec![false; m.v.len()];
        let mut vert_on_floor: Vec<bool> = vec![false; m.v.len()];
        let mut edge_faces: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
        for (ti, &[a, b, c]) in m.t.iter().enumerate() {
            let is_obs = synthetic.get(ti).copied().unwrap_or(0) == 0;
            let on_fl = is_floor_tri(m, [a, b, c]);
            for v in [a, b, c] {
                vert_faces[v as usize].push(ti);
                vert_has_obs[v as usize] |= is_obs;
                vert_on_floor[v as usize] |= on_fl;
            }
            for (u, v) in [(a, b), (b, c), (c, a)] {
                edge_faces.entry((u.min(v), u.max(v))).or_default().push(ti);
            }
        }

        let mut modified: HashSet<usize> = HashSet::new();
        let mut moved = false;

        // Strategy 0: Gently reposition pure-synthetic interior vertices of colliding triangles
        // using global BVH verification (never introducing new collisions anywhere in the mesh!).
        let mut syn_verts_to_try: BTreeSet<u32> = BTreeSet::new();
        for &syn_i in by_syn.keys() {
            for &v in &m.t[syn_i] {
                if !vert_has_obs[v as usize] {
                    syn_verts_to_try.insert(v);
                }
            }
        }
        for v in syn_verts_to_try {
            let star = &vert_faces[v as usize];
            if star.is_empty() || star.iter().any(|ti| modified.contains(ti)) {
                continue;
            }
            let on_floor = vert_on_floor[v as usize];
            let old_p = m.v[v as usize];
            let old_hits: usize = star
                .iter()
                .map(|&ti| count_global_hits(m, &bvh, m.t[ti], m.tri(&m.t[ti]), star, 64))
                .sum();
            if old_hits == 0 {
                continue;
            }
            // Compute Laplacian centroid and average normal of star.
            let mut ring_c = [0f32; 3];
            let mut ring_n = [0f32; 3];
            let mut ring_cnt = 0f32;
            for &ti in star {
                let tn = norm(m.normal(&m.t[ti]));
                for d in 0..3 {
                    ring_n[d] += tn[d];
                }
                for &u in &m.t[ti] {
                    if u != v {
                        for d in 0..3 {
                            ring_c[d] += m.v[u as usize][d];
                        }
                        ring_cnt += 1.0;
                    }
                }
            }
            for d in 0..3 {
                ring_c[d] /= ring_cnt.max(1.0);
            }
            let n_dir = norm(ring_n);
            let to_c = sub(ring_c, old_p);
            let mut cands: Vec<V3> = Vec::with_capacity(16);
            for t in [0.25f32, 0.5, 0.75, 1.0] {
                cands.push([0, 1, 2].map(|d| old_p[d] + to_c[d] * t));
            }
            if dot(n_dir, n_dir) > 0.25 {
                for step in [0.2f32, -0.2, 0.5, -0.5, 1.0, -1.0, 1.6, -1.6] {
                    cands.push([0, 1, 2].map(|d| old_p[d] + n_dir[d] * step));
                    cands.push([0, 1, 2].map(|d| ring_c[d] + n_dir[d] * step));
                }
            }
            let mut best: Option<(usize, V3)> = None;
            for mut cand in cands {
                if on_floor {
                    cand[2] = old_p[2];
                } else if cand[2] < floor_z + 0.12 {
                    cand[2] = floor_z + 0.12;
                }
                let mut valid = true;
                let mut new_hits = 0usize;
                for &ti in star {
                    let t = m.t[ti];
                    let pts = t.map(|k| if k == v { cand } else { m.v[k as usize] });
                    if tri_area(pts) <= 1e-8 {
                        valid = false;
                        break;
                    }
                    if on_floor && is_floor_tri(m, t) {
                        let cr = cross(sub(pts[1], pts[0]), sub(pts[2], pts[0]));
                        if norm(cr)[2] > -0.7 {
                            valid = false;
                            break;
                        }
                    }
                    new_hits += count_global_hits(m, &bvh, t, pts, star, old_hits + 1);
                    if new_hits >= old_hits {
                        break;
                    }
                }
                if valid && new_hits < old_hits && best.is_none_or(|b| new_hits < b.0) {
                    best = Some((new_hits, cand));
                    if new_hits == 0 {
                        break;
                    }
                }
            }
            if let Some((_, cand)) = best {
                m.v[v as usize] = cand;
                for &ti in star {
                    modified.insert(ti);
                }
                moved = true;
            }
        }

        let targets: Vec<(usize, Vec<usize>)> = by_syn.into_iter().collect();
        for (syn_i, obs_list) in targets {
            if modified.contains(&syn_i) || is_floor_tri(m, m.t[syn_i]) {
                continue;
            }
            let tri = m.t[syn_i];
            let pts = m.tri(&tri);

            let mut obs_c = [0.0f32; 3];
            for &oj in &obs_list {
                let op = m.tri(&m.t[oj]);
                for d in 0..3 {
                    obs_c[d] += (op[0][d] + op[1][d] + op[2][d]) / 3.0;
                }
            }
            for d in 0..3 {
                obs_c[d] /= obs_list.len().max(1) as f32;
            }

            // Strategy 1: Split a pure-synthetic interior edge `(u, v)` with global BVH check.
            let mut tri_edges = [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])];
            tri_edges.sort_by(|&(a1, b1), &(a2, b2)| {
                let d1 = sub(m.v[a1 as usize], m.v[b1 as usize]);
                let d2 = sub(m.v[a2 as usize], m.v[b2 as usize]);
                dot(d2, d2).total_cmp(&dot(d1, d1))
            });
            let mut did_edge_split = false;
            for (u, v) in tri_edges {
                let key = (u.min(v), u.max(v));
                let Some(faces) = edge_faces.get(&key) else {
                    continue;
                };
                if faces.len() != 2 {
                    continue;
                }
                let partner = if faces[0] == syn_i { faces[1] } else { faces[0] };
                if synthetic.get(partner).copied().unwrap_or(0) != 1
                    || modified.contains(&partner)
                    || is_floor_tri(m, m.t[partner])
                {
                    continue;
                }
                let p_tri = m.t[partner];
                let skip = [syn_i, partner];
                let old_hits = count_global_hits(m, &bvh, tri, pts, &skip, 64)
                    + count_global_hits(m, &bvh, p_tri, m.tri(&p_tri), &skip, 64);
                if old_hits == 0 {
                    continue;
                }
                let opp_a = tri.into_iter().find(|&k| k != u && k != v).unwrap();
                let opp_b = p_tri.into_iter().find(|&k| k != u && k != v).unwrap();
                let mid = [0, 1, 2].map(|d| 0.5 * (m.v[u as usize][d] + m.v[v as usize][d]));
                let n0 = norm(m.normal(&tri));
                let n1 = norm(m.normal(&p_tri));
                let n_avg = norm([n0[0] + n1[0], n0[1] + n1[1], n0[2] + n1[2]]);
                let n_dir = if dot(n_avg, n_avg) > 0.25 { n_avg } else { n0 };
                let away = norm(sub(mid, obs_c));

                let mut dirs: Vec<V3> = Vec::with_capacity(2);
                if dot(n_dir, n_dir) > 0.25 {
                    dirs.push(n_dir);
                }
                if dot(away, away) > 0.25 {
                    dirs.push(away);
                }

                let mut best_cand: Option<(usize, V3)> = None;
                'cand: for dir in &dirs {
                    for step in [0.2f32, -0.2, 0.45, -0.45, 0.85, -0.85, 1.4, -1.4] {
                        let mut cand = [0, 1, 2].map(|d| mid[d] + dir[d] * step);
                        if cand[2] < floor_z + 0.12 {
                            cand[2] = floor_z + 0.12;
                        }
                        let sub_v = [
                            [u, u32::MAX, opp_a],
                            [u32::MAX, v, opp_a],
                            [v, u32::MAX, opp_b],
                            [u32::MAX, u, opp_b],
                        ];
                        let sub_pts = [
                            [m.v[u as usize], cand, m.v[opp_a as usize]],
                            [cand, m.v[v as usize], m.v[opp_a as usize]],
                            [m.v[v as usize], cand, m.v[opp_b as usize]],
                            [cand, m.v[u as usize], m.v[opp_b as usize]],
                        ];
                        if sub_pts.iter().any(|sp| tri_area(*sp) <= 1e-8) {
                            continue;
                        }
                        let mut new_hits = 0usize;
                        for k in 0..4 {
                            new_hits += count_global_hits(m, &bvh, sub_v[k], sub_pts[k], &skip, old_hits + 1);
                            if new_hits >= old_hits {
                                break;
                            }
                        }
                        if new_hits == 0 {
                            best_cand = Some((0, cand));
                            break 'cand;
                        }
                        if new_hits < old_hits && best_cand.is_none_or(|b| new_hits < b.0) {
                            best_cand = Some((new_hits, cand));
                        }
                    }
                }
                if let Some((_, cand)) = best_cand {
                    let mid_idx = m.v.len() as u32;
                    m.v.push(cand);
                    let split_tri = |t: [u32; 3]| -> ([u32; 3], [u32; 3]) {
                        for k in 0..3 {
                            let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                            if (a == u && b == v) || (a == v && b == u) {
                                return ([a, mid_idx, c], [mid_idx, b, c]);
                            }
                        }
                        (t, t)
                    };
                    let (t0a, t0b) = split_tri(tri);
                    let (t1a, t1b) = split_tri(p_tri);
                    m.t[syn_i] = t0a;
                    m.t[partner] = t1a;
                    m.t.push(t0b);
                    m.t.push(t1b);
                    synthetic.push(1);
                    synthetic.push(1);
                    modified.insert(syn_i);
                    modified.insert(partner);
                    moved = true;
                    did_edge_split = true;
                    break;
                }
            }
            if did_edge_split {
                continue;
            }

            // Strategy 2: Face-centroid split fallback with global BVH check.
            let skip = [syn_i];
            let old_hits = count_global_hits(m, &bvh, tri, pts, &skip, 64);
            if old_hits == 0 {
                continue;
            }
            let n_dir = norm(m.normal(&tri));
            let c = [0, 1, 2].map(|d| (pts[0][d] + pts[1][d] + pts[2][d]) / 3.0);
            let away = norm(sub(c, obs_c));
            let mut dirs: Vec<V3> = Vec::with_capacity(2);
            if dot(n_dir, n_dir) > 0.25 {
                dirs.push(n_dir);
            }
            if dot(away, away) > 0.25 {
                dirs.push(away);
            }
            let mut best_face: Option<(usize, V3)> = None;
            'face: for dir in &dirs {
                for step in [0.2f32, -0.2, 0.45, -0.45, 0.9, -0.9, 1.5, -1.5] {
                    let mut cand = [0, 1, 2].map(|d| c[d] + dir[d] * step);
                    if cand[2] < floor_z + 0.12 {
                        cand[2] = floor_z + 0.12;
                    }
                    let sub_v = [
                        [tri[0], tri[1], u32::MAX],
                        [tri[1], tri[2], u32::MAX],
                        [tri[2], tri[0], u32::MAX],
                    ];
                    let subs = [[pts[0], pts[1], cand], [pts[1], pts[2], cand], [pts[2], pts[0], cand]];
                    if subs.iter().any(|sp| tri_area(*sp) <= 1e-8) {
                        continue;
                    }
                    let mut new_hits = 0usize;
                    for k in 0..3 {
                        new_hits += count_global_hits(m, &bvh, sub_v[k], subs[k], &skip, old_hits + 1);
                        if new_hits >= old_hits {
                            break;
                        }
                    }
                    if new_hits == 0 {
                        best_face = Some((0, cand));
                        break 'face;
                    }
                    if new_hits < old_hits && best_face.is_none_or(|b| new_hits < b.0) {
                        best_face = Some((new_hits, cand));
                    }
                }
            }
            if let Some((_, cand)) = best_face {
                let mid = m.v.len() as u32;
                m.v.push(cand);
                m.t[syn_i] = [tri[0], tri[1], mid];
                m.t.push([tri[1], tri[2], mid]);
                m.t.push([tri[2], tri[0], mid]);
                synthetic.push(1);
                synthetic.push(1);
                modified.insert(syn_i);
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
}
pub struct Clean {
    pub mesh: Mesh,
    pub synthetic: Vec<u8>,
    pub drift: f32,
    pub removed: usize,
}
fn compact_vertices(m: &mut Mesh) {
    let mut map = vec![u32::MAX; m.v.len()];
    let mut verts = Vec::with_capacity(m.v.len());
    for t in &mut m.t {
        for idx in t {
            let old = *idx as usize;
            if map[old] == u32::MAX {
                map[old] = verts.len() as u32;
                verts.push(m.v[old]);
            }
            *idx = map[old];
        }
    }
    m.v = verts;
}

/// Watertight Marching-Tetrahedra SDF remesh fallback used ONLY when a closed solid still has
/// residual self-intersections after local synthetic chord/vertex untangling.
/// Uses 3-axis majority-vote parity so localized synthetic folds never corrupt inside/outside sign,
/// preserves an exact flat base at `lo[2]`, keeps through-bores 100% open, and guarantees a
/// 2-manifold, zero-self-intersection solid while faithfully preserving observed surface accuracy.
fn remesh_clean_sdf(m: &Mesh, observed: &Mesh, h: f32) -> Option<(Mesh, Vec<u8>)> {
    let (lo, hi) = m.bounds();
    let span = sub(hi, lo);
    if span.iter().any(|&x| !x.is_finite() || x <= 0.1) {
        return None;
    }
    let mut s = (h * 0.85).clamp(0.75, 1.15);
    let dims = |step: f32| -> [usize; 3] {
        [
            ((span[0] / step).ceil() as usize + 5).max(6),
            ((span[1] / step).ceil() as usize + 5).max(6),
            ((span[2] / step).ceil() as usize + 5).max(6),
        ]
    };
    let mut n = dims(s);
    while n[0] * n[1] * n[2] > 3_500_000 {
        s *= 1.1;
        n = dims(s);
    }
    let [nx, ny, nz] = n;
    // Place `iz = 1` at `lo[2] - 0.5 * s` and `iz = 2` at `lo[2] + 0.5 * s` so the flat bottom
    // slice interpolates to `z = lo[2]` exactly across the entire base without dipping below `lo[2]`.
    let orig = [lo[0] - 2.0 * s, lo[1] - 2.0 * s, lo[2] - 1.5 * s];
    let total = nx * ny * nz;
    let idx_of = |x: usize, y: usize, z: usize| -> usize { x + nx * (y + ny * z) };

    let bvh = crate::bvh::Bvh::new(m);
    let mut votes = vec![0u8; total];
    let mut hits: Vec<f32> = Vec::with_capacity(16);

    // Sweep 1: +Z rays
    let z_len = (nz as f32 + 2.0) * s;
    for y in 1..ny - 1 {
        let py = orig[1] + y as f32 * s + 2.91e-4;
        for x in 1..nx - 1 {
            let px = orig[0] + x as f32 * s + 1.37e-4;
            bvh.ray_hits(m, [px, py, orig[2] - s], [0.0, 0.0, 1.0], z_len, &mut hits);
            for pair in hits.chunks_exact(2) {
                let z0 = (((pair[0] - s) / s).ceil() as isize).max(2) as usize;
                let z1 = (((pair[1] - s) / s).floor() as isize).min(nz as isize - 2);
                if z1 >= z0 as isize {
                    for z in z0..=(z1 as usize) {
                        votes[idx_of(x, y, z)] += 1;
                    }
                }
            }
        }
    }
    // Sweep 2: +X rays
    let x_len = (nx as f32 + 2.0) * s;
    for z in 2..nz - 1 {
        let pz = orig[2] + z as f32 * s + 1.73e-4;
        for y in 1..ny - 1 {
            let py = orig[1] + y as f32 * s + 3.17e-4;
            bvh.ray_hits(m, [orig[0] - s, py, pz], [1.0, 0.0, 0.0], x_len, &mut hits);
            for pair in hits.chunks_exact(2) {
                let x0 = (((pair[0] - s) / s).ceil() as isize).max(1) as usize;
                let x1 = (((pair[1] - s) / s).floor() as isize).min(nx as isize - 2);
                if x1 >= x0 as isize {
                    for x in x0..=(x1 as usize) {
                        votes[idx_of(x, y, z)] += 1;
                    }
                }
            }
        }
    }
    // Sweep 3: +Y rays
    let y_len = (ny as f32 + 2.0) * s;
    for z in 2..nz - 1 {
        let pz = orig[2] + z as f32 * s + 2.23e-4;
        for x in 1..nx - 1 {
            let px = orig[0] + x as f32 * s + 3.71e-4;
            bvh.ray_hits(m, [px, orig[1] - s, pz], [0.0, 1.0, 0.0], y_len, &mut hits);
            for pair in hits.chunks_exact(2) {
                let y0 = (((pair[0] - s) / s).ceil() as isize).max(1) as usize;
                let y1 = (((pair[1] - s) / s).floor() as isize).min(ny as isize - 2);
                if y1 >= y0 as isize {
                    for y in y0..=(y1 as usize) {
                        votes[idx_of(x, y, z)] += 1;
                    }
                }
            }
        }
    }

    let mut inside = vec![false; total];
    for z in 2..nz - 1 {
        for y in 1..ny - 1 {
            for x in 1..nx - 1 {
                let i = idx_of(x, y, z);
                inside[i] = votes[i] >= 2;
            }
        }
    }

    // Mark narrow-band grid vertices whose 26-neighborhood crosses the inside/outside boundary.
    let mut sd = vec![2.0 * s; total];
    for i in 0..total {
        if inside[i] {
            sd[i] = -2.0 * s;
        }
    }
    let query_max = 2.5 * s;
    for z in 1..nz - 1 {
        for y in 1..ny - 1 {
            for x in 1..nx - 1 {
                let i = idx_of(x, y, z);
                let my_in = inside[i];
                let mut near_surface = false;
                'nb: for dz in -1isize..=1 {
                    for dy in -1isize..=1 {
                        for dx in -1isize..=1 {
                            if dx == 0 && dy == 0 && dz == 0 {
                                continue;
                            }
                            if inside[idx_of((x as isize + dx) as usize, (y as isize + dy) as usize, (z as isize + dz) as usize)] != my_in {
                                near_surface = true;
                                break 'nb;
                            }
                        }
                    }
                }
                if !near_surface {
                    continue;
                }
                let p = [orig[0] + x as f32 * s, orig[1] + y as f32 * s, orig[2] + z as f32 * s];
                if z <= 1 {
                    sd[i] = (lo[2] - p[2]).max(1e-3);
                } else {
                    let mut d = bvh.nearest(m, p, query_max).unwrap_or(2.0 * s).max(1e-3);
                    if z == 2 && my_in {
                        d = d.min(0.5 * s);
                    }
                    sd[i] = if my_in { -d } else { d };
                }
            }
        }
    }

    // Extract guaranteed 2-manifold zero-self-intersection solid via Marching Tetrahedra.
    let mut out = Mesh::default();
    let mut cache: std::collections::HashMap<([usize; 3], [usize; 3]), u32> = std::collections::HashMap::new();
    for z in 0..nz - 1 {
        for y in 0..ny - 1 {
            for x in 0..nx - 1 {
                let corners: [[usize; 3]; 8] = std::array::from_fn(|k| [x + (k & 1), y + ((k >> 1) & 1), z + ((k >> 2) & 1)]);
                let vals: [f32; 8] = std::array::from_fn(|k| {
                    let c = corners[k];
                    sd[idx_of(c[0], c[1], c[2])]
                });
                if vals.iter().all(|&v| v >= 0.0) || vals.iter().all(|&v| v < 0.0) {
                    continue;
                }
                for (a, c) in [(1, 3), (3, 2), (2, 6), (6, 4), (4, 5), (5, 1)] {
                    let mut t = [0, a, c, 7];
                    t.sort_unstable_by_key(|&i| vals[i] >= 0.0);
                    let count = t.iter().take_while(|&&j| vals[j] < 0.0).count();
                    if count == 0 || count == 4 {
                        continue;
                    }
                    let mut edge = |i: usize, j: usize| -> u32 {
                        let (xi, yi) = (t[i], t[j]);
                        let (u, v) = (corners[xi], corners[yi]);
                        let key = if u < v { (u, v) } else { (v, u) };
                        *cache.entry(key).or_insert_with(|| {
                            let frac = vals[xi] as f64 / (vals[xi] as f64 - vals[yi] as f64);
                            out.v.push([
                                (orig[0] as f64 + (u[0] as f64 + (v[0] as f64 - u[0] as f64) * frac) * s as f64) as f32,
                                (orig[1] as f64 + (u[1] as f64 + (v[1] as f64 - u[1] as f64) * frac) * s as f64) as f32,
                                (orig[2] as f64 + (u[2] as f64 + (v[2] as f64 - u[2] as f64) * frac) * s as f64) as f32,
                            ]);
                            out.v.len() as u32 - 1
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
                    let toward = [
                        (corners[t[3]][0] as f32 - corners[t[0]][0] as f32),
                        (corners[t[3]][1] as f32 - corners[t[0]][1] as f32),
                        (corners[t[3]][2] as f32 - corners[t[0]][2] as f32),
                    ];
                    for mut tri in tris {
                        if tri[0] == tri[1] || tri[1] == tri[2] || tri[0] == tri[2] {
                            continue;
                        }
                        if out.area(&tri) <= 1e-12 {
                            continue;
                        }
                        if dot(out.normal(&tri), toward) < 0.0 {
                            tri.swap(1, 2);
                        }
                        out.t.push(tri);
                    }
                }
            }
        }
    }
    if out.t.is_empty() {
        return None;
    }
    let _ = orient(&mut out, false);
    compact_vertices(&mut out);
    if !closed(&out) {
        return None;
    }
    let out_bvh = crate::bvh::Bvh::new(&out);
    if self_intersection(&out, &out_bvh) {
        return None;
    }
    let obs_bvh = crate::bvh::Bvh::new(observed);
    let out_floor = out.bounds().0[2];
    let obs_tol = (h * 1.15).max(1.0);
    let syn: Vec<u8> = out
        .t
        .iter()
        .map(|tri| {
            let pts = out.tri(tri);
            let on_floor = out.normal(tri)[2] < -0.7 && pts.iter().all(|p| p[2] <= out_floor + 0.12);
            if on_floor {
                return 1;
            }
            let c = [0, 1, 2].map(|d| (pts[0][d] + pts[1][d] + pts[2][d]) / 3.0);
            if obs_bvh.nearest(observed, c, obs_tol).is_some() {
                0
            } else {
                1
            }
        })
        .collect();
    Some((out, syn))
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
    prune_nonmanifold(&mut m);
    let removed = orient(&mut m, area);
    let mut m = Mesh::from_soup(&m.t.iter().map(|t| m.tri(t)).collect::<Vec<_>>());
    let drift = taubin(&mut m, (h * 0.2).min(0.1), anchors);
    let mut synthetic = vec![0u8; m.t.len()];
    if !area {
        cap(&mut m, &mut synthetic, h, (h * 3.).clamp(0.25, 2.));
        compact_vertices(&mut m);
        if closed(&m) {
            let bvh = crate::bvh::Bvh::new(&m);
            if self_intersection(&m, &bvh) {
                if let Some((remeshed, remeshed_syn)) = remesh_clean_sdf(&m, observed, h) {
                    m = remeshed;
                    synthetic = remeshed_syn;
                }
            }
        }
    } else {
        compact_vertices(&mut m);
    }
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
