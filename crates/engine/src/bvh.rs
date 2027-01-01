//! Fast questions about a solid: does a ray meet it, is a point in it, how far away is it.

use crate::mesh::*;

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub dist: f32,
    pub point: V3,
    pub tri: u32,
    pub normal: V3,
}

pub struct Bvh {
    nodes: Vec<Node>,
    order: Vec<u32>,
}
struct Node {
    lo: V3,
    hi: V3,
    /// Leaf: first index and count into `order`. Branch: left child and 0 (right is stored in `right`).
    first: u32,
    count: u32,
    right: u32,
}

impl Bvh {
    pub fn new(m: &Mesh) -> Bvh {
        let mid: Vec<V3> = m
            .t
            .iter()
            .map(|t| {
                let [a, b, c] = m.tri(t);
                [0, 1, 2].map(|i| (a[i] + b[i] + c[i]) / 3.0)
            })
            .collect();
        let mut b = Bvh { nodes: vec![], order: (0..m.t.len() as u32).collect() };
        b.build(m, &mid, 0, m.t.len());
        b
    }
    fn build(&mut self, m: &Mesh, mid: &[V3], from: usize, to: usize) -> u32 {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for &i in &self.order[from..to] {
            for p in m.tri(&m.t[i as usize]) {
                for c in 0..3 {
                    lo[c] = lo[c].min(p[c]);
                    hi[c] = hi[c].max(p[c]);
                }
            }
        }
        let id = self.nodes.len() as u32;
        self.nodes.push(Node { lo, hi, first: from as u32, count: (to - from) as u32, right: 0 });
        if to - from > 6 {
            let d = sub(hi, lo);
            let axis = if d[0] > d[1] && d[0] > d[2] { 0 } else if d[1] > d[2] { 1 } else { 2 };
            let half = (from + to) / 2;
            self.order[from..to].select_nth_unstable_by(half - from, |&a, &b| mid[a as usize][axis].total_cmp(&mid[b as usize][axis]));
            let left = self.build(m, mid, from, half);
            let right = self.build(m, mid, half, to);
            let n = &mut self.nodes[id as usize];
            (n.first, n.count, n.right) = (left, 0, right);
        }
        id
    }
    /// Calls `f` with the distance to every surface on the way and whether the ray goes in there. `f` says how far to look on.
    fn walk(&self, m: &Mesh, o: V3, d: V3, mut max: f32, mut f: impl FnMut(f32, bool) -> f32) {
        if self.order.is_empty() {
            return;
        }
        let inv = d.map(|x| 1.0 / if x.abs() < 1e-12 { 1e-12 } else { x });
        let mut stack = Vec::with_capacity(64);
        stack.push(0u32);
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i as usize];
            let (mut near, mut far) = (0f32, max);
            for c in 0..3 {
                let (a, b) = ((n.lo[c] - o[c]) * inv[c], (n.hi[c] - o[c]) * inv[c]);
                near = near.max(a.min(b));
                far = far.min(a.max(b));
            }
            if near > far {
                continue;
            }
            if n.count == 0 {
                stack.extend([n.first, n.right]);
                continue;
            }
            for &k in &self.order[n.first as usize..(n.first + n.count) as usize] {
                let [a, b, c] = m.tri(&m.t[k as usize]);
                let (e1, e2) = (sub(b, a), sub(c, a));
                let p = cross(d, e2);
                let det = dot(e1, p);
                if det.abs() < 1e-10 {
                    continue;
                }
                let s = sub(o, a);
                let u = dot(s, p) / det;
                let q = cross(s, e1);
                let v = dot(d, q) / det;
                let w = dot(e2, q) / det;
                if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && w > 0.0 && w < max {
                    // det < 0 is a back face: the ray is coming out of the solid.
                    max = f(w, det > 0.0);
                }
            }
        }
    }
    /// Does the ray leave the solid within `max`? Only back faces count, so overlapping solids do not look thin.
    pub fn exit_within(&self, m: &Mesh, o: V3, d: V3, max: f32) -> bool {
        let mut out = false;
        self.walk(m, o, d, max, |_, enters| {
            out |= !enters;
            if enters { max } else { 0.0 }
        });
        out
    }
    /// Where the ray is in the material, as distances from and to.
    pub fn spans(&self, m: &Mesh, o: V3, d: V3, max: f32) -> Vec<(f32, f32)> {
        let mut hits = vec![];
        self.walk(m, o, d, max, |t, enters| {
            hits.push((t, enters));
            max
        });
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut out, mut from) = (vec![], None);
        for (t, enters) in hits {
            match (enters, from) {
                (true, None) => from = Some(t),
                (false, Some(f)) => {
                    out.push((f, t));
                    from = None;
                }
                // The first thing it meets is a way out: it started inside.
                (false, None) if out.is_empty() => out.push((0.0, t)),
                _ => {}
            }
        }
        // Still inside at the end of the look.
        out.extend(from.map(|f| (f, max)));
        out
    }
    /// How far the ray gets before it meets the surface.
    pub fn hit(&self, m: &Mesh, o: V3, d: V3, max: f32) -> Option<f32> {
        let mut first = None;
        self.walk(m, o, d, max, |t, _| {
            first = Some(t);
            t
        });
        first
    }
    /// Is the point in the material? Counts how often a ray comes out more than it goes in.
    pub fn inside(&self, m: &Mesh, p: V3) -> bool {
        let n = &self.nodes[0];
        if (0..3).any(|i| p[i] < n.lo[i] || p[i] > n.hi[i]) {
            return false;
        }
        let mut out = 0;
        // Not along an axis: designed parts are full of edges that a straight ray would run along.
        self.walk(m, p, norm([0.0137, 0.0291, 1.0]), f32::MAX, |_, enters| {
            out += if enters { -1 } else { 1 };
            f32::MAX
        });
        out > 0
    }
    /// Closest non-degenerate face, with a strict distance cutoff. Lower IDs win ties.
    pub fn nearest_hit(&self, m: &Mesh, p: V3, max: f32) -> Option<Hit> {
        if self.order.is_empty() || !(max > 0.) {
            return None;
        }
        let gap = |id: u32| {
            let n = &self.nodes[id as usize];
            (0..3)
                .map(|i| ((n.lo[i] as f64 - p[i] as f64).max(p[i] as f64 - n.hi[i] as f64).max(0.)).powi(2))
                .sum::<f64>()
        };
        // Median splits halve a u32-sized range on every level.
        let mut stack = [(0u32, 0.0); 34];
        let mut len = 1;
        let mut best = (max as f64).powi(2);
        let mut found: Option<Hit> = None;
        while len > 0 {
            len -= 1;
            let (id, lower) = stack[len];
            if lower > best {
                continue;
            }
            let n = &self.nodes[id as usize];
            if n.count == 0 {
                let (a, b) = ((n.first, gap(n.first)), (n.right, gap(n.right)));
                for child in if a.1 <= b.1 { [b, a] } else { [a, b] } {
                    if child.1 <= best {
                        stack[len] = child;
                        len += 1;
                    }
                }
                continue;
            }
            for &tri in &self.order[n.first as usize..(n.first + n.count) as usize] {
                let t = &m.t[tri as usize];
                let [a, b, c] = m.tri(t);
                let normal = norm(cross(sub(b, a), sub(c, a)));
                if normal == [0.; 3] {
                    continue;
                }
                let q = closest64(p, [a, b, c]);
                let d = (0..3).map(|i| (p[i] as f64 - q[i]).powi(2)).sum::<f64>();
                if d < best || (d == best && found.is_some_and(|h| tri < h.tri)) {
                    found = Some(Hit {
                        dist: d.sqrt() as f32,
                        point: q.map(|x| x as f32),
                        tri,
                        normal,
                    });
                    best = d;
                }
            }
        }
        found
    }
    /// Distance to the nearest surface, if that is less than `max`.
    pub fn nearest(&self, m: &Mesh, p: V3, max: f32) -> Option<f32> {
        if self.order.is_empty() {
            return None;
        }
        let (mut best, mut found) = (max * max, false);
        let mut stack = Vec::with_capacity(64);
        stack.push(0u32);
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i as usize];
            let gap: f32 = (0..3).map(|c| (n.lo[c] - p[c]).max(p[c] - n.hi[c]).max(0.0).powi(2)).sum();
            if gap >= best {
                continue;
            }
            if n.count == 0 {
                stack.extend([n.first, n.right]);
                continue;
            }
            for &k in &self.order[n.first as usize..(n.first + n.count) as usize] {
                let d = sub(p, closest(p, m.tri(&m.t[k as usize])));
                if dot(d, d) < best {
                    (best, found) = (dot(d, d), true);
                }
            }
        }
        found.then(|| best.sqrt())
    }
}

/// The point of a triangle that is closest to `p` (Ericson, Real-Time Collision Detection).
fn closest(p: V3, [a, b, c]: [V3; 3]) -> V3 {
    let on = |a: V3, d: V3, t: f32| [0, 1, 2].map(|i| a[i] + d[i] * t);
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return on(a, ab, d1 / (d1 - d3));
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return on(a, ac, d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        return on(b, sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let k = 1.0 / (va + vb + vc);
    on(on(a, ab, vb * k), ac, vc * k)
}

fn closest64(p: V3, [a, b, c]: [V3; 3]) -> [f64; 3] {
    type D = [f64; 3];
    let [a, b, c, p] = [a, b, c, p].map(|v| v.map(f64::from));
    let sub = |x: D, y: D| [0, 1, 2].map(|i| x[i] - y[i]);
    let dot = |x: D, y: D| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let on = |a: D, d: D, t: f64| [0, 1, 2].map(|i| a[i] + d[i] * t);
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return on(a, ab, d1 / (d1 - d3));
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return on(a, ac, d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        return on(b, sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let k = 1.0 / (va + vb + vc);
    on(on(a, ab, vb * k), ac, vc * k)
}
/// Points spread evenly by area over the triangles that `wanted` picks, with the way the surface faces there.
/// Always the same ones for the same model: a check must not change its mind between runs.
pub fn scatter(m: &Mesh, count: usize, wanted: impl Fn(&[u32; 3]) -> bool) -> Vec<(V3, V3)> {
    let list: Vec<&[u32; 3]> = m.t.iter().filter(|t| wanted(t)).collect();
    let total: f32 = list.iter().map(|t| m.area(t)).sum();
    if total <= 0.0 || count == 0 {
        return vec![];
    }
    let (step, mut next, mut run, mut seed) = (total / count as f32, 0.0f32, 0.0f32, 0x2545_F491u32);
    let mut out = Vec::with_capacity(count);
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32
    };
    for t in list {
        run += m.area(t);
        while next < run && out.len() < count {
            next += step;
            let (mut u, mut v) = (rnd(), rnd());
            if u + v > 1.0 {
                (u, v) = (1.0 - u, 1.0 - v);
            }
            let [a, b, c] = m.tri(t);
            out.push(([0, 1, 2].map(|i| a[i] + u * (b[i] - a[i]) + v * (c[i] - a[i])), m.normal(t)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::shapes::cuboid;

    #[test]
    fn knows_inside_outside_and_how_far() {
        let mut s = cuboid([0.; 3], [20., 20., 20.]);
        // A room inside it, facing the other way.
        s.extend(cuboid([5.; 3], [15.; 3]).into_iter().map(|[a, b, c]| [a, c, b]));
        let m = Mesh::from_soup(&s);
        let b = Bvh::new(&m);
        assert!(b.inside(&m, [2., 10., 10.]) && !b.inside(&m, [10., 10., 10.]) && !b.inside(&m, [30., 10., 10.]));
        assert!((b.nearest(&m, [2., 10., 10.], 9.).unwrap() - 2.0).abs() < 1e-4);
        assert!((b.nearest(&m, [23., 24., 10.], 9.).unwrap() - 5.0).abs() < 1e-4);
        assert!(b.nearest(&m, [40., 10., 10.], 9.).is_none());
        assert!((b.hit(&m, [10., 10., 10.], [0., 0., -1.], 99.).unwrap() - 5.0).abs() < 1e-4);
        assert!(b.exit_within(&m, [0.1, 10., 10.], [1., 0., 0.], 6.) && !b.exit_within(&m, [0.1, 10., 10.], [1., 0., 0.], 4.));
    }

    #[test]
    fn projections_ties_and_cutoffs() {
        let m = Mesh::from_soup(&cuboid([0.; 3], [2.; 3]));
        let b = Bvh::new(&m);
        let h = b.nearest_hit(&m, [1.; 3], 2.).unwrap();
        assert_eq!((h.tri, h.point, h.normal), (0, [1., 1., 0.], [0., 0., -1.]));
        assert!(b.nearest_hit(&m, [1.; 3], 1.).is_none());
        assert_eq!(b.nearest_hit(&m, [3., 4., 1.], 9.).unwrap().point, [2., 2., 1.]);
        let m = Mesh {
            v: vec![[0.; 3]],
            t: vec![[0; 3]],
        };
        assert!(Bvh::new(&m).nearest_hit(&m, [0.; 3], 9.).is_none());
    }
    #[test]
    fn scatters_by_area() {
        let m = Mesh::from_soup(&cuboid([0.; 3], [30., 10., 10.]));
        let p = scatter(&m, 1400, |_| true);
        assert_eq!(p.len(), 1400);
        let top = p.iter().filter(|x| x.1[2] > 0.9).count();
        assert!((295..=305).contains(&top), "{top}");
    }
}

pub(crate) fn project(p: V3, tri: [V3; 3]) -> V3 {
    closest64(p, tri).map(|x| x as f32)
}

/// Enumerate possible contacts without a quadratic triangle scan. The visitor
/// can stop early once it has a witness, or when an assessment budget is spent.
impl Bvh {
    pub(crate) fn overlaps(&self, other: &Self, mut visit: impl FnMut(usize, usize) -> bool) -> bool {
        if self.order.is_empty() || other.order.is_empty() {
            return false;
        }
        let same = std::ptr::eq(self, other);
        let mut stack = vec![(0u32, 0u32)];
        while let Some((i, j)) = stack.pop() {
            if same && i > j {
                continue;
            }
            let (a, b) = (&self.nodes[i as usize], &other.nodes[j as usize]);
            if (0..3).any(|d| a.lo[d] > b.hi[d] || a.hi[d] < b.lo[d]) {
                continue;
            }
            if a.count == 0 {
                if same && i == j {
                    stack.extend([(a.first, a.first), (a.first, a.right), (a.right, a.right)]);
                } else {
                    stack.extend([(a.first, j), (a.right, j)]);
                }
            } else if b.count == 0 {
                stack.extend([(i, b.first), (i, b.right)]);
            } else {
                for &u in &self.order[a.first as usize..(a.first + a.count) as usize] {
                    for &v in &other.order[b.first as usize..(b.first + b.count) as usize] {
                        if !(same && (i == j && u >= v || u == v)) && visit(u as usize, v as usize) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    pub(crate) fn ray_hits(&self, m: &Mesh, o: V3, d: V3, max: f32, out: &mut Vec<f32>) {
        out.clear();
        self.walk(m, o, d, max, |t, _| {
            out.push(t);
            max
        });
        out.sort_unstable_by(f32::total_cmp);
    }

    pub(crate) fn query_aabb(&self, lo: V3, hi: V3, mut visit: impl FnMut(usize) -> bool) -> bool {
        if self.order.is_empty() {
            return false;
        }
        let mut stack = Vec::with_capacity(64);
        stack.push(0u32);
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i as usize];
            if (0..3).any(|d| n.lo[d] > hi[d] || n.hi[d] < lo[d]) {
                continue;
            }
            if n.count == 0 {
                stack.extend([n.first, n.right]);
            } else {
                for &u in &self.order[n.first as usize..(n.first + n.count) as usize] {
                    if visit(u as usize) {
                        return true;
                    }
                }
            }
        }
        false
    }
}
