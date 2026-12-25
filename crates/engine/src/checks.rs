//! The two measured quality checks: is the mesh sound, and will it print.
//! Both look only at geometry, so the same model always gets the same answer.

use crate::{bvh::{scatter, Bvh}, mesh::*, split};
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

pub fn check(name: &str, level: Level, detail: impl Into<String>) -> Check {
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
    #[serde(default)]
    pub hang: Hang,
}

/// What supports would have to hold up, and how well they would come off again. Areas in mm².
#[derive(Clone, Copy, Serialize, Deserialize, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Hang {
    pub area: f32,
    /// How much of it is level, like the underside of a shelf.
    pub flat: f32,
    /// The largest level area at one height.
    pub shelf: f32,
    /// How high above the plate the highest of it is, in mm.
    pub top: f32,
    /// Under this much, the supports stand on the model instead of on the plate.
    pub on_model: f32,
    /// Under this much, no tool gets to the supports.
    pub trapped: f32,
    /// This much is on parts so thin that they may break off with the supports.
    pub thin: f32,
}
impl Hang {
    /// Several parts on one plate share their settings, so the hardest one counts.
    pub fn with(self, o: Hang) -> Hang {
        Hang {
            area: self.area + o.area,
            flat: self.flat + o.flat,
            shelf: self.shelf.max(o.shelf),
            top: self.top.max(o.top),
            on_model: self.on_model + o.on_model,
            trapped: self.trapped + o.trapped,
            thin: self.thin + o.thin,
        }
    }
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

/// `strict` also turns down supports that would be hard to take off. That is for a model the AI can still improve.
pub fn print_checks(m: &Mesh, bed: Bed, strict: bool) -> (Vec<Check>, Stats) {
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
        } else if hangs(m, t, lo[2]) {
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
    let bvh = Bvh::new(m);
    let thin = thin_share(m, &bvh, bed.nozzle * 1.05);
    let weak = thin_share(m, &bvh, bed.nozzle * 2.0);
    out.push(if thin > 0.03 {
        check("Walls thick enough", Level::Fail, format!("{:.0}% of the surface is thinner than one {} mm line", thin * 100.0, bed.nozzle))
    } else if weak > 0.08 {
        check("Walls thick enough", Level::Warn, format!("{:.0}% of the surface is under {:.1} mm and may be fragile", weak * 100.0, bed.nozzle * 2.0))
    } else {
        check("Walls thick enough", Level::Ok, "Walls are thick enough to print")
    });

    // Engraved lines, narrow slots and the rim of a phone case print in the air. Supports in there would only be a pain to pick out.
    let limit = (surface * 0.004).max(15.0);
    let spots = if overhang > limit { scatter(m, 1500, |t| hangs(m, t, lo[2])) } else { vec![] };
    let each = overhang / spots.len().max(1) as f32;
    let spots: Vec<_> = spots.into_iter().filter(|(p, _)| p[2] - lo[2] > 0.3 && !holds_itself(m, &bvh, *p, lo[2])).collect();
    let overhang = spots.len() as f32 * each;
    let needs_supports = overhang > limit;
    let (hang, problem) = if needs_supports { hang(m, &bvh, spots, each, strict) } else { Default::default() };
    out.push(match problem {
        _ if !needs_supports => check("Supports", Level::Ok, "Prints without supports"),
        Some(p) => check("Supports", if strict { Level::Fail } else { Level::Warn }, p),
        None if hang.on_model > overhang * 0.1 => {
            check("Supports", Level::Warn, format!("{:.0}% of the supports stand on the model and can leave light marks there. The rest stand on the plate", hang.on_model / overhang * 100.0))
        }
        None if overhang > surface * 0.3 => check("Supports", Level::Warn, "It needs a lot of support. All of it stands on the plate and comes off by hand"),
        None => check("Supports", Level::Ok, "It needs some supports. They stand on the plate and come off by hand"),
    });

    let stats = Stats {
        size,
        volume_cm3: (m.volume().0.abs() / 1000.0) as f32,
        triangles: m.t.len(),
        needs_supports,
        needs_brim: contact < 200.0 || lean > 5.0,
        hang,
    };
    (out, stats)
}

/// Just past 45 degrees, so a plain 45 degree chamfer does not count.
fn hangs(m: &Mesh, t: &[u32; 3], floor: f32) -> bool {
    m.normal(t)[2] < -0.73 && m.tri(t).iter().map(|p| p[2]).fold(f32::MIN, f32::max) - floor > 0.3
}

/// Whether an underside prints without support: a short bridge from wall to wall, a longer one that is only a narrow
/// strip (the top of a port opening), or a ledge hardly wider than its wall.
fn holds_itself(m: &Mesh, bvh: &Bvh, p: V3, floor: f32) -> bool {
    let below = bvh.hit(m, [p[0], p[1], p[2] - 0.02], [0.0, 0.0, -1.0], 3.0).unwrap_or(3.0).min(p[2] - floor);
    // Looking from a little lower down, a gentle slope is far from its own body, so it does not pass for a ledge.
    let from = [p[0], p[1], p[2] - below / 2.0];
    let far = |from: V3, i: usize, max: f32| {
        let (y, x) = (i as f32 * std::f32::consts::TAU / 16.0).sin_cos();
        bvh.hit(m, from, [x, y, 0.0], max).unwrap_or(f32::MAX)
    };
    let wall: [f32; 16] = std::array::from_fn(|i| far(from, i, 20.0));
    let above = [p[0], p[1], p[2] + 0.15];
    wall.iter().any(|d| *d <= 1.2)
        || (0..8).any(|i| match wall[i] + wall[i + 8] {
            // What rubber still bridges, the plastic that sags most.
            gap if gap <= 6.0 => true,
            gap => gap <= 20.0 && far(above, i + 4, 4.0) + far(above, i + 12, 4.0) <= 4.0,
        })
}

/// Measures the supports a model needs, and says what is wrong if they would be hard to take off. Every spot stands for `each` mm².
fn hang(m: &Mesh, bvh: &Bvh, spots: Vec<(V3, V3)>, each: f32, strict: bool) -> (Hang, Option<String>) {
    let (lo, hi) = m.bounds();
    let area = spots.len() as f32 * each;
    let mut h = Hang { area, ..Default::default() };
    // Level areas by height, half a millimetre at a time.
    let mut shelves: HashMap<i32, f32> = HashMap::new();
    for (p, n) in &spots {
        let z = p[2] - lo[2];
        h.top = h.top.max(z);
        if n[2] < -0.96 {
            h.flat += each;
            *shelves.entry((z * 2.0).round() as i32).or_default() += each;
        }
    }
    h.shelf = shelves.into_values().fold(0.0, f32::max);

    let far = dot(sub(hi, lo), sub(hi, lo)).sqrt();
    // From the middle of a support, is there a straight way out for pliers?
    let reach = |p: V3| {
        [0f32, 30., 60., -30.].iter().any(|up| {
            let (s, c) = up.to_radians().sin_cos();
            (0..16).any(|i| {
                let (y, x) = (i as f32 * std::f32::consts::TAU / 16.0).sin_cos();
                // Three lines next to each other are a way 3 mm wide.
                [0f32, 1.5, -1.5].iter().all(|k| bvh.hit(m, [p[0] - y * k, p[1] + x * k, p[2]], [x * c, y * c, s], far).is_none())
            })
        })
    };
    let (mut stuck, mut stands, mut frail) = (vec![], vec![], vec![]);
    for (p, n) in spots {
        let from = [0, 1, 2].map(|i| p[i] + n[i] * 0.02);
        // Where solids overlap, one of them has a surface inside the other. Nothing gets printed under that.
        if bvh.inside(m, from) {
            continue;
        }
        if let Some(d) = bvh.hit(m, from, [0.0, 0.0, -1.0], far) {
            stands.push(p);
            if !reach([from[0], from[1], from[2] - d / 2.0]) {
                stuck.push(p);
            }
        }
        // Thin like a finger or a horn, not like a plate: a plate has something left to hold on to.
        if bvh.exit_within(m, [0, 1, 2].map(|i| p[i] - n[i] * 0.002), n.map(|x| -x), 1.6) {
            let core = [0, 1, 2].map(|i| p[i] - n[i] * 0.4);
            let ends = |a: f32| [1.0, -1.0].iter().all(|k| bvh.exit_within(m, core, [a.cos() * k, a.sin() * k, 0.0], 2.5));
            if (0..4).any(|i| ends(i as f32 * std::f32::consts::FRAC_PI_4)) {
                frail.push(p);
            }
        }
    }
    (h.on_model, h.trapped, h.thin) = (stands.len() as f32 * each, stuck.len() as f32 * each, frail.len() as f32 * each);

    let help = |what: &str| if strict { format!(". {what}") } else { String::new() };
    let problem = if h.trapped > (area * 0.05).max(25.0) {
        Some(format!("{:.1} cm² of support sits where no tool gets to it, {}{}", h.trapped / 100.0, place(&stuck, lo, hi), help("Close that space, slope its ceiling to 45 degrees or steeper, open it to one side, or make it a part of its own")))
    } else if h.thin > (area * 0.25).max(60.0) {
        Some(format!("Supports hold on to thin features that can break off with them, {}{}", place(&frail, lo, hi), help("Make those at least 2 mm thick, slope them to 45 degrees or steeper, or rest them against the body")))
    } else if h.on_model > (area * 0.5).max(400.0) {
        Some(format!("{:.0}% of the supports stand on the model itself and will leave marks, {}{}", h.on_model / area * 100.0, place(&stands, lo, hi), help("Slope those undersides to 45 degrees or steeper, bring them down to the body or the plate, or print that as a part of its own")))
    } else {
        None
    };
    (h, problem)
}

/// Says in words where on a model a few points are.
pub fn place(points: &[V3], lo: V3, hi: V3) -> String {
    let mid = [0, 1, 2].map(|i| points.iter().map(|p| p[i]).sum::<f32>() / points.len().max(1) as f32);
    let word = |i: usize, low: &'static str, high: &'static str| match (mid[i] - lo[i]) / (hi[i] - lo[i]).max(0.01) {
        x if x < 0.38 => Some(low),
        x if x > 0.62 => Some(high),
        _ => None,
    };
    let side = [word(1, "front", "back"), word(0, "left", "right")].into_iter().flatten().collect::<Vec<_>>().join(" ");
    format!("{}about {:.0} mm up", if side.is_empty() { "in the middle, ".into() } else { format!("at the {side}, ") }, mid[2] - lo[2])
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
fn thin_share(m: &Mesh, bvh: &Bvh, limit: f32) -> f32 {
    let list = scatter(m, 4000, |_| true);
    if list.is_empty() {
        return 1.0;
    }
    let thin = list.iter().filter(|(p, n)| bvh.exit_within(m, [0, 1, 2].map(|i| p[i] - n[i] * 0.002), n.map(|x| -x), limit)).count();
    thin as f32 / list.len() as f32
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
        let (c, s) = print_checks(&m, BED, true);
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
        assert_eq!(level(&print_checks(&sheet, BED, true).0, "Walls thick enough"), Level::Fail);
        let big = Mesh::from_soup(&cuboid([0.; 3], [300., 30., 20.]));
        let list = print_checks(&big, BED, true).0;
        assert!(list[0].level == Level::Ok && list[0].detail.contains("in parts"), "{list:?}");
        let vast = Mesh::from_soup(&cuboid([0.; 3], [3000., 3000., 3000.]));
        assert_eq!(level(&print_checks(&vast, BED, true).0, "Fits the printer"), Level::Fail);
        let pole = Mesh::from_soup(&cuboid([0.; 3], [5., 5., 200.]));
        assert_eq!(level(&print_checks(&pole, BED, true).0, "Stays upright"), Level::Fail);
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
        let (_, s) = print_checks(&m, BED, true);
        assert!(s.needs_supports);
    }

    #[test]
    fn small_gaps_print_without_supports() {
        // Undersides `gap` mm wide between legs, all across a plate that is 1 mm off the bed.
        let grooves = |gap: f32| {
            let mut soup = cuboid([0., 0., 1.], [100., 60., 3.]);
            let mut x = 0.0;
            while x < 100.0 {
                soup.extend(cuboid([x, 0., 0.], [x + 3.0, 60., 1.2]));
                x += 3.0 + gap;
            }
            print_checks(&Mesh::from_soup(&soup), BED, true).1.needs_supports
        };
        assert!(!grooves(2.4) && !grooves(5.0) && grooves(12.0));
        // A wall with a ledge all along it.
        let ledge = |out: f32| {
            let mut soup = cuboid([0.; 3], [100., 20., 20.]);
            soup.extend(cuboid([0., 19., 15.], [100., 20. + out, 20.]));
            print_checks(&Mesh::from_soup(&soup), BED, true).1.needs_supports
        };
        assert!(!ledge(1.1) && ledge(5.0));
        // Ten openings side by side in a wall, 16 mm wide like the one for a plug. In a thin wall the top is only a strip.
        let openings = |thick: f32| {
            let mut soup = cuboid([0., 0., 10.], [186., thick, 14.]);
            for i in 0..11 {
                let x = i as f32 * 18.0;
                soup.extend(cuboid([x, 0., 0.], [x + 2.0, thick, 10.2]));
            }
            print_checks(&Mesh::from_soup(&soup), BED, true).1.needs_supports
        };
        assert!(!openings(3.0) && openings(12.0));
        // An underside that rises gently away from its foot is no ledge.
        let (n, r, h) = (48, 40.0f32, 10.0f32);
        let at = |i: usize, r: f32, z: f32| { let (s, c) = (i as f32 * std::f32::consts::TAU / n as f32).sin_cos(); [r * c, r * s, z] };
        let soup: Vec<_> = (0..n).flat_map(|i| {
            let j = (i + 1) % n;
            let (a, b, c, d) = (at(i, 5.0, 0.0), at(j, 5.0, 0.0), at(i, r, h), at(j, r, h));
            [[[0., 0., 0.], b, a], [a, b, d], [a, d, c], [[0., 0., h], c, d]]
        }).collect();
        let (_, s) = print_checks(&Mesh::from_soup(&soup), BED, true);
        assert!(s.needs_supports && s.hang.area > 4000.0, "{:?}", s.hang);
    }

    #[test]
    fn tells_easy_supports_from_hard_ones() {
        // Both are a slab on a foot. The first is open all round, the second is a box with a lid held up inside.
        let mut open = cuboid([0.; 3], [30., 30., 3.]);
        open.extend(cuboid([12., 12., 2.5], [18., 18., 20.5]));
        open.extend(cuboid([0., 0., 20.], [30., 30., 24.]));
        let (c, s) = print_checks(&Mesh::from_soup(&open), BED, true);
        assert!(s.needs_supports && s.hang.on_model > s.hang.area * 0.9 && s.hang.trapped < 25.0, "{:?}", s.hang);
        assert_eq!(level(&c, "Supports"), Level::Fail);
        assert_eq!(level(&print_checks(&Mesh::from_soup(&open), BED, false).0, "Supports"), Level::Warn);

        let mut shut = cuboid([0.; 3], [40., 40., 40.]);
        shut.extend(cuboid([3.; 3], [37.; 3]).into_iter().map(|[a, b, c]| [a, c, b]));
        let (c, s) = print_checks(&Mesh::from_soup(&shut), BED, true);
        assert!(s.hang.trapped > 900.0, "{:?}", s.hang);
        let d = &c.iter().find(|c| c.name == "Supports").unwrap().detail;
        assert!(d.contains("no tool gets to it, in the middle, about 37 mm up"), "{d}");

        // A plain table: everything stands on the plate.
        let mut table = cuboid([0., 0., 20.], [40., 40., 24.]);
        table.extend(cuboid([15., 15., 0.], [25., 25., 20.5]));
        let (c, s) = print_checks(&Mesh::from_soup(&table), BED, true);
        assert!(s.hang.on_model == 0.0 && (1400.0..1510.0).contains(&s.hang.shelf) && (s.hang.flat - s.hang.area).abs() < 1.0, "{:?}", s.hang);
        assert_eq!(level(&c, "Supports"), Level::Warn, "{c:?}");
    }
}
