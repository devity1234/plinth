//! The two measured quality checks: is the mesh sound, and will it print.
//! Both look only at geometry, so the same model always gets the same answer.

use crate::{mesh::*, split};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Check {
    pub name: String,
    pub level: Level,
    pub detail: String,
}

fn check(name: &str, level: Level, detail: impl Into<String>) -> Check {
    Check { name: name.into(), level, detail: detail.into() }
}
pub fn failed(checks: &[Check]) -> bool {
    checks.iter().any(|c| c.level == Level::Fail)
}

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub size: V3,
    pub volume_cm3: f32,
    pub triangles: usize,
    pub needs_supports: bool,
    pub needs_brim: bool,
}

/// Printable box of the chosen printer in mm.
#[derive(Clone, Copy, Debug)]
pub struct Bed {
    pub size: V3,
    pub nozzle: f32,
}

// ---------------------------------------------------------------- check 1

pub fn mesh_checks(m: &Mesh) -> Vec<Check> {
    let mut directed: HashMap<(u32, u32), u32> = HashMap::with_capacity(m.t.len() * 3);
    for t in &m.t {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *directed.entry((a, b)).or_default() += 1;
        }
    }
    let (mut open, mut crowded, mut flipped) = (0usize, 0usize, 0usize);
    for (&(a, b), &n) in &directed {
        let back = directed.get(&(b, a)).copied().unwrap_or(0);
        if a > b && back > 0 {
            continue; // counted from the other side
        }
        match (n, back) {
            (1, 1) => {}
            (1, 0) => open += 1,
            (2, 0) => flipped += 1,
            // An even split means two solids touch along an edge, which slicers handle.
            _ => crowded += 1,
        }
    }
    let (volume, _) = m.volume();
    let mut out = vec![
        if open == 0 {
            check("Watertight", Level::Ok, "No holes in the surface")
        } else {
            check("Watertight", Level::Fail, format!("{open} open edges: the surface has holes"))
        },
        if crowded == 0 {
            check("Clean edges", Level::Ok, "Every edge joins two faces")
        } else if crowded * 200 < m.t.len() {
            check("Clean edges", Level::Warn, format!("{crowded} edges join more than two faces; the slicer can repair these"))
        } else {
            check("Clean edges", Level::Fail, format!("{crowded} edges join more than two faces"))
        },
        if flipped == 0 && volume > 0.0 {
            check("Facing outward", Level::Ok, "All faces point outward")
        } else {
            check("Facing outward", Level::Fail, "Some faces point inward, so inside and outside are mixed up")
        },
        if volume.abs() > 10.0 {
            check("Solid", Level::Ok, format!("{:.1} cm³ of material", volume.abs() / 1000.0))
        } else {
            check("Solid", Level::Fail, "There is almost no material in this model")
        },
    ];
    out.push(loose_parts(m));
    out
}

/// Finds pieces that hang in the air with nothing under or around them.
fn loose_parts(m: &Mesh) -> Check {
    let mut boxes: HashMap<u32, (V3, V3)> = HashMap::new();
    for (t, shell) in m.t.iter().zip(m.shells()) {
        let e = boxes.entry(shell).or_insert(([f32::MAX; 3], [f32::MIN; 3]));
        for p in m.tri(t) {
            for c in 0..3 {
                e.0[c] = e.0[c].min(p[c]);
                e.1[c] = e.1[c].max(p[c]);
            }
        }
    }
    let boxes: Vec<_> = boxes.into_values().collect();
    let floor = m.bounds().0[2];
    let touches = |a: &(V3, V3), b: &(V3, V3)| (0..3).all(|c| a.0[c] <= b.1[c] + 0.05 && b.0[c] <= a.1[c] + 0.05);
    // Grow the grounded set outward from the plate until nothing new touches it.
    let mut grounded: Vec<bool> = boxes.iter().map(|b| b.0[2] < floor + 0.3).collect();
    loop {
        let mut grew = false;
        for i in 0..boxes.len() {
            if !grounded[i] && (0..boxes.len()).any(|j| grounded[j] && touches(&boxes[i], &boxes[j])) {
                grounded[i] = true;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    let floating = grounded.iter().filter(|g| !**g).count();
    match (boxes.len(), floating) {
        (1, _) => check("In one piece", Level::Ok, "A single solid piece"),
        (n, 0) => check("In one piece", Level::Warn, format!("{n} separate pieces, all resting on the plate or on each other")),
        (_, f) => check("In one piece", Level::Fail, format!("{f} pieces float in the air, attached to nothing")),
    }
}

// ---------------------------------------------------------------- check 2

/// Whether a model goes on the plate in one go, straight or turned by a quarter.
pub fn fits(size: V3, bed: Bed) -> bool {
    (size[0] <= bed.size[0] && size[1] <= bed.size[1] || size[1] <= bed.size[0] && size[0] <= bed.size[1]) && size[2] <= bed.size[2]
}

pub fn print_checks(m: &Mesh, bed: Bed) -> (Vec<Check>, Stats) {
    let mut out = vec![];
    let size = m.size();
    let (lo, _) = m.bounds();
    let whole = fits(size, bed);
    let dims = format!("{:.0} × {:.0} × {:.0} mm", size[0], size[1], size[2]);
    let parts = split::count(size, split::room(bed.size, 1));
    out.push(if whole {
        check("Fits the printer", Level::Ok, dims)
    } else if split::too_many(parts) {
        check("Fits the printer", Level::Fail, format!("{dims} is far larger than the {:.0} × {:.0} × {:.0} mm build space. It would take {parts} parts", bed.size[0], bed.size[1], bed.size[2]))
    } else {
        check("Fits the printer", Level::Ok, format!("{dims} is larger than the plate, so it is made in parts that fit together"))
    });

    // Resting surface.
    let (mut contact, mut overhang, mut surface) = (0f32, 0f32, 0f32);
    let mut feet: Vec<[f32; 2]> = vec![];
    for t in &m.t {
        let (tri, n, area) = (m.tri(t), m.normal(t), m.area(t));
        surface += area;
        let on_plate = tri.iter().all(|p| p[2] - lo[2] < 0.08);
        if on_plate && n[2] < -0.9 {
            contact += area;
            feet.extend(tri.iter().map(|p| [p[0], p[1]]));
        } else if n[2] < -0.73 && tri.iter().map(|p| p[2]).fold(f32::MAX, f32::min) - lo[2] > 0.3 {
            // Just past 45 degrees, so a plain 45 degree chamfer does not count.
            overhang += area;
        }
    }
    let need = (size[0] * size[1] * 0.02).clamp(12.0, 150.0);
    out.push(if contact >= need {
        check("Sits flat", Level::Ok, format!("{contact:.0} mm² touches the plate"))
    } else {
        check("Sits flat", Level::Fail, format!("Only {contact:.0} mm² touches the plate; it needs at least {need:.0} mm² of flat base"))
    });

    // Balance.
    let (_, com) = m.volume();
    let margin = hull_margin(&hull(feet), [com[0] as f32, com[1] as f32]);
    let lean = (com[2] as f32 - lo[2]) / margin.max(0.01);
    out.push(if !whole {
        check("Stays upright", Level::Ok, "Every part stands on its own flat side")
    } else if margin <= 0.0 {
        check("Stays upright", Level::Fail, "The weight sits outside the base, so it would tip over")
    } else if lean > 15.0 {
        check("Stays upright", Level::Fail, "Too tall for its base: it would wobble loose while printing")
    } else if lean > 6.0 {
        check("Stays upright", Level::Warn, "Tall for its base; a brim will hold it down")
    } else {
        check("Stays upright", Level::Ok, "The weight sits well inside the base")
    });

    // Walls.
    let thin = thin_share(m, bed.nozzle * 1.05);
    let weak = thin_share(m, bed.nozzle * 2.0);
    out.push(if thin > 0.03 {
        check("Walls thick enough", Level::Fail, format!("{:.0}% of the surface is thinner than one {} mm line", thin * 100.0, bed.nozzle))
    } else if weak > 0.08 {
        check("Walls thick enough", Level::Warn, format!("{:.0}% of the surface is under {:.1} mm and may be fragile", weak * 100.0, bed.nozzle * 2.0))
    } else {
        check("Walls thick enough", Level::Ok, "Walls are thick enough to print")
    });

    let needs_supports = overhang > (surface * 0.004).max(15.0);
    out.push(if !needs_supports {
        check("Overhangs", Level::Ok, "Prints without supports")
    } else if overhang > surface * 0.3 {
        check("Overhangs", Level::Warn, format!("{:.0} cm² overhangs; it will need a lot of support", overhang / 100.0))
    } else {
        check("Overhangs", Level::Warn, format!("{:.1} cm² overhangs; tree supports will be added", overhang / 100.0))
    });

    let stats = Stats {
        size,
        volume_cm3: (m.volume().0.abs() / 1000.0) as f32,
        triangles: m.t.len(),
        needs_supports,
        needs_brim: contact < 200.0 || lean > 5.0,
    };
    (out, stats)
}

/// Convex hull, counter-clockwise (monotone chain).
fn hull(mut p: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    p.dedup();
    if p.len() < 3 {
        return vec![];
    }
    let turn = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let half = |pts: &mut dyn Iterator<Item = [f32; 2]>| {
        let mut h: Vec<[f32; 2]> = vec![];
        for q in pts {
            while h.len() >= 2 && turn(h[h.len() - 2], h[h.len() - 1], q) <= 0.0 {
                h.pop();
            }
            h.push(q);
        }
        h.pop();
        h
    };
    let mut h = half(&mut p.iter().copied());
    h.extend(half(&mut p.iter().rev().copied()));
    h
}

/// Distance from the point to the nearest hull edge; zero or less when outside.
fn hull_margin(h: &[[f32; 2]], p: [f32; 2]) -> f32 {
    if h.len() < 3 {
        return 0.0;
    }
    (0..h.len())
        .map(|i| {
            let (a, b) = (h[i], h[(i + 1) % h.len()]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            (dx * (p[1] - a[1]) - dy * (p[0] - a[0])) / (dx * dx + dy * dy).sqrt().max(1e-6)
        })
        .fold(f32::MAX, f32::min)
}

/// Share of the surface (by area) where the material behind it is thinner than `limit`.
fn thin_share(m: &Mesh, limit: f32) -> f32 {
    const SAMPLES: usize = 4000;
    let total: f32 = m.t.iter().map(|t| m.area(t)).sum();
    if total <= 0.0 {
        return 1.0;
    }
    let bvh = Bvh::new(m);
    let (step, mut next, mut run) = (total / SAMPLES as f32, 0.0f32, 0.0f32);
    let (mut thin, mut seen, mut seed) = (0usize, 0usize, 0x2545_F491u32);
    // Fixed seed: a check must not change its mind between runs.
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32
    };
    for t in &m.t {
        run += m.area(t);
        while next < run && seen < SAMPLES {
            next += step;
            seen += 1;
            let (mut u, mut v) = (rnd(), rnd());
            if u + v > 1.0 {
                (u, v) = (1.0 - u, 1.0 - v);
            }
            let ([a, b, c], n) = (m.tri(t), m.normal(t));
            let p = [0, 1, 2].map(|i| a[i] + u * (b[i] - a[i]) + v * (c[i] - a[i]) - n[i] * 0.002);
            if bvh.exit_within(m, p, n.map(|x| -x), limit) {
                thin += 1;
            }
        }
    }
    thin as f32 / seen.max(1) as f32
}

struct Bvh {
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
    fn new(m: &Mesh) -> Bvh {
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
    /// Does the ray leave the solid within `max`? Only back faces count, so overlapping solids do not look thin.
    fn exit_within(&self, m: &Mesh, o: V3, d: V3, max: f32) -> bool {
        let inv = d.map(|x| 1.0 / if x.abs() < 1e-12 { 1e-12 } else { x });
        let mut stack = vec![0u32];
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
                // det < 0 is a back face: the ray is coming out of the solid.
                if det > -1e-10 {
                    continue;
                }
                let s = sub(o, a);
                let u = dot(s, p) / det;
                let q = cross(s, e1);
                let v = dot(d, q) / det;
                let w = dot(e2, q) / det;
                if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && w > 0.0 && w < max {
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::shapes::cuboid;

    const BED: Bed = Bed { size: [270.0, 270.0, 270.0], nozzle: 0.4 };
    fn level(c: &[Check], name: &str) -> Level {
        c.iter().find(|c| c.name == name).unwrap().level
    }

    #[test]
    fn a_plain_box_passes_everything() {
        let m = Mesh::from_soup(&cuboid([0.; 3], [30., 30., 20.]));
        assert!(mesh_checks(&m).iter().all(|c| c.level == Level::Ok), "{:?}", mesh_checks(&m));
        let (c, s) = print_checks(&m, BED);
        assert!(c.iter().all(|c| c.level == Level::Ok), "{c:?}");
        assert!(!s.needs_supports);
    }

    #[test]
    fn a_missing_face_is_not_watertight() {
        let mut soup = cuboid([0.; 3], [30.; 3]);
        soup.pop();
        assert_eq!(level(&mesh_checks(&Mesh::from_soup(&soup)), "Watertight"), Level::Fail);
    }

    #[test]
    fn flipped_faces_are_found() {
        let mut soup = cuboid([0.; 3], [30.; 3]);
        soup[3].swap(0, 1);
        assert_eq!(level(&mesh_checks(&Mesh::from_soup(&soup)), "Facing outward"), Level::Fail);
        let inside_out: Vec<_> = cuboid([0.; 3], [30.; 3]).into_iter().map(|[a, b, c]| [b, a, c]).collect();
        assert_eq!(level(&mesh_checks(&Mesh::from_soup(&inside_out)), "Facing outward"), Level::Fail);
    }

    #[test]
    fn a_floating_piece_fails_but_two_grounded_pieces_do_not() {
        let mut a = cuboid([0.; 3], [10.; 3]);
        a.extend(cuboid([50., 0., 40.], [60., 10., 50.]));
        assert_eq!(level(&mesh_checks(&Mesh::from_soup(&a)), "In one piece"), Level::Fail);
        let mut b = cuboid([0.; 3], [10.; 3]);
        b.extend(cuboid([50., 0., 0.], [60., 10., 10.]));
        assert_eq!(level(&mesh_checks(&Mesh::from_soup(&b)), "In one piece"), Level::Warn);
    }

    #[test]
    fn thin_walls_big_parts_and_tippy_parts_fail() {
        let sheet = Mesh::from_soup(&cuboid([0.; 3], [30., 0.3, 20.]));
        assert_eq!(level(&print_checks(&sheet, BED).0, "Walls thick enough"), Level::Fail);
        let big = Mesh::from_soup(&cuboid([0.; 3], [300., 30., 20.]));
        let list = print_checks(&big, BED).0;
        assert!(list[0].level == Level::Ok && list[0].detail.contains("in parts"), "{list:?}");
        let vast = Mesh::from_soup(&cuboid([0.; 3], [3000., 3000., 3000.]));
        assert_eq!(level(&print_checks(&vast, BED).0, "Fits the printer"), Level::Fail);
        let pole = Mesh::from_soup(&cuboid([0.; 3], [5., 5., 200.]));
        assert_eq!(level(&print_checks(&pole, BED).0, "Stays upright"), Level::Fail);
    }

    #[test]
    fn a_tee_shape_asks_for_supports() {
        // One closed outline (a T, extruded), so there are no hidden inner faces.
        let o = [[10., 0.], [20., 0.], [20., 20.], [40., 20.], [40., 25.], [-10., 25.], [-10., 20.], [10., 20.]];
        let quad = |a: V3, b: V3, c: V3, d: V3| vec![[a, b, c], [a, c, d]];
        let mut soup = vec![];
        for i in 0..o.len() {
            let (p, q) = (o[i], o[(i + 1) % o.len()]);
            soup.extend(quad([p[0], 0., p[1]], [q[0], 0., q[1]], [q[0], 20., q[1]], [p[0], 20., p[1]]).into_iter().map(|[a, b, c]| [b, a, c]));
        }
        for (y, flip) in [(0., false), (20., true)] {
            for t in [[0, 1, 2], [0, 2, 7], [7, 2, 5], [7, 5, 6], [2, 3, 4], [2, 4, 5]] {
                let [a, b, c] = t.map(|i: usize| [o[i][0], y, o[i][1]]);
                soup.push(if flip { [b, a, c] } else { [a, b, c] });
            }
        }
        let m = Mesh::from_soup(&soup);
        assert!(!failed(&mesh_checks(&m)), "{:?}", mesh_checks(&m));
        let (_, s) = print_checks(&m, BED);
        assert!(s.needs_supports);
    }
}
