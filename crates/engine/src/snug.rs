//! Does a case really fit its phone? Puts the exact shape of the device into the finished model and measures the room
//! around it on every side, the way a person would with a feeler gauge.

use crate::{
    bvh::{scatter, Bvh},
    checks::{check, place, Check, Level},
    devices::Shape,
    mesh::*,
    model::Fitted,
};

/// Rays start this deep inside the device, so that plastic reaching into it is measured too.
const DEEP: f32 = 1.5;
/// More room than this is an opening, not a loose fit.
const OPEN: f32 = 1.3;

fn middle(mut v: Vec<f32>) -> Option<f32> {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied()
}

struct Look<'a> {
    m: &'a Mesh,
    bvh: Bvh,
    /// Where the device's own zero is: the middle of its back.
    zero: V3,
}
impl Look<'_> {
    fn at(&self, p: V3) -> V3 {
        [0, 1, 2].map(|i| p[i] + self.zero[i])
    }
    /// Room between a point on the device and the model, in one direction. Negative: they overlap.
    fn gap(&self, p: V3, out: V3) -> Option<f32> {
        let o = self.at([0, 1, 2].map(|i| p[i] - out[i] * DEEP));
        if self.bvh.inside(self.m, o) {
            return Some(-DEEP);
        }
        self.bvh.hit(self.m, o, out, DEEP + OPEN).map(|t| t - DEEP)
    }
    fn blocked(&self, p: V3, out: V3, far: f32) -> bool {
        self.bvh.hit(self.m, self.at(p), out, far).is_some()
    }
}

/// Runs even over a range, without its ends.
fn steps(from: f32, to: f32, n: usize) -> impl Iterator<Item = f32> + Clone {
    (0..n).map(move |i| from + (to - from) * (i as f32 + 0.5) / n as f32)
}

/// A point on a corner of the outline and the way it faces, for an angle from 0 (the side) to 90 degrees (the top).
fn bend(s: &Shape, angle: f32) -> ([f32; 2], [f32; 2]) {
    let [a, p] = s.corner;
    let (sin, cos) = angle.to_radians().sin_cos();
    let (x, y) = (cos.max(0.0).powf(1.0 / (p - 1.0)), sin.max(0.0).powf(1.0 / (p - 1.0)));
    let k = (x.powf(p) + y.powf(p)).powf(1.0 / p);
    ([s.size[0] / 2.0 - a + a * x / k, s.size[1] / 2.0 - a + a * y / k], [cos, sin])
}

/// Is this point of the front at least `edge` in from the outline?
fn within(s: &Shape, x: f32, y: f32, edge: f32) -> bool {
    (0..=15).all(|i| {
        let (p, n) = bend(s, i as f32 * 6.0);
        x.abs() * n[0] + y.abs() * n[1] <= p[0] * n[0] + p[1] * n[1] - edge
    })
}

/// Measures a model around a device that lies in it. `soft` plastic can stretch over it, stiff plastic can't.
/// Without `case` it only looks whether the two are in each other's way.
pub fn measure(m: &Mesh, guest: &Mesh, s: &Shape, case: bool, plastic: &str) -> (Vec<Check>, Fitted) {
    let soft = is_soft(plastic);
    let mut found = Fitted { name: s.name.clone(), case, ..Default::default() };
    let (lo, hi) = guest.bounds();
    let look = Look { m, bvh: Bvh::new(m), zero: [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, lo[2]] };

    // Anything in the place of the device, wherever it is. A soft case may press on it a little.
    let press = if case && soft { 0.45 } else { 0.12 };
    let points = scatter(guest, 6000, |_| true);
    let hit: Vec<V3> = points.iter().map(|(p, n)| [0, 1, 2].map(|i| p[i] - n[i] * press)).filter(|p| look.bvh.inside(m, *p)).collect();
    let title = format!("Fits the {}", s.name);
    let (a, b) = m.bounds();
    let clash = (hit.len() > 12).then(|| check(&title, Level::Fail, format!("The {} and the model are in the same place, {}. Its place must stay empty", s.name, place(&hit, a, b))));
    if !case {
        return (vec![clash.unwrap_or_else(|| check(&title, Level::Ok, "Nothing is in its way"))], found);
    }
    let mut out = vec![];

    let [w, h, t] = s.size;
    let (hw, hh, bend_at) = (w / 2.0, h / 2.0, s.corner[0] + 2.0);
    let mid = t / 2.0;
    let side = |f: &dyn Fn(f32) -> (V3, V3), half: f32| {
        let list: Vec<f32> = steps(-half + bend_at, half - bend_at, 80).filter_map(|u| { let (p, d) = f(u); look.gap(p, d) }).collect();
        // Openings leave gaps in the row. A side with hardly any wall does not hold anything.
        if list.len() < 6 { None } else { middle(list) }
    };
    let right = side(&|y| ([hw, y, mid], [1., 0., 0.]), hh);
    let left = side(&|y| ([-hw, y, mid], [-1., 0., 0.]), hh);
    let top = side(&|x| ([x, hh, mid], [0., 1., 0.]), hw);
    let bottom = side(&|x| ([x, -hh, mid], [0., -1., 0.]), hw);
    let both = |a: Option<f32>, b: Option<f32>| Some((a? + b?) / 2.0);
    found.sides = both(left, right);
    found.ends = both(top, bottom);
    let mut round = vec![];
    for (x, y) in [(1., 1.), (-1., 1.), (-1., -1.), (1., -1.)] {
        let one: Vec<f32> = steps(20.0, 70.0, 15).filter_map(|a| { let (p, n) = bend(s, a); look.gap([p[0] * x, p[1] * y, mid], [n[0] * x, n[1] * y, 0.]) }).collect();
        round.extend(middle(one));
    }
    found.corners = round.iter().copied().reduce(|a, b| if (a - 0.1f32).abs() > (b - 0.1).abs() { a } else { b });

    // Around the edge of the screen, just inside the outline.
    let around = |inset: f32| -> Vec<V3> {
        let (x, y) = (hw - inset, hh - inset);
        steps(-hh + bend_at, hh - bend_at, 30).flat_map(|v| [[x, v, 0.], [-x, v, 0.]]).chain(steps(-hw + bend_at, hw - bend_at, 16).flat_map(|u| [[u, y, 0.], [u, -y, 0.]])).collect()
    };
    let own = Bvh::new(guest);
    let over = |p: V3| -> Option<f32> {
        let o = look.at([p[0], p[1], mid]);
        let far = look.bvh.hit(m, o, [0., 0., 1.], t + 6.0)?;
        Some(far - own.hit(guest, o, [0., 0., 1.], t)?)
    };
    let reach = (1..45).map(|i| i as f32 * 0.1).take_while(|i| { let p = around(*i); p.iter().filter(|p| over(**p).is_some()).count() * 2 > p.len() }).last().unwrap_or(0.0);
    found.rim = reach;
    // The edge of the glass is round, so the rim comes closest somewhere along its width: that is where the phone stops.
    let lid = (1..=((reach * 10.0) as usize).max(2)).filter_map(|i| middle(around(i as f32 * 0.1).into_iter().filter_map(over).collect())).reduce(f32::min);
    let floor = middle(steps(-hh + 8.0, hh - 8.0, 24).flat_map(|y| steps(-hw + 6.0, hw - 6.0, 12).map(move |x| [x, y, 0.])).filter_map(|p| look.gap(p, [0., 0., -1.])).collect());
    // A rim without a back, for trying the fit, has nothing underneath.
    found.thick = lid.map(|l| l + floor.unwrap_or(0.0));
    let raised = m.bounds().1[2] - look.zero[2] - t;

    // ---- the verdict
    // Less room than `least` can't go in, more than `most` is loose. Between good and bad it is a note.
    let (least, tight, loose, most) = if soft { (-0.5, -0.3, 0.27, 0.45) } else { (0.02, 0.1, 0.38, 0.6) };
    let mm = |x: f32| format!("{:.2}", (x * 100.0).round() / 100.0 + 0.0);
    let list: Vec<(&str, f32)> = [("sides", found.sides), ("top and bottom", found.ends), ("corners", found.corners)].into_iter().filter_map(|(n, v)| Some((n, v?))).collect();
    let words = |l: &[(&str, f32)]| l.iter().map(|(n, v)| format!("{} mm at the {n}", mm(*v))).collect::<Vec<_>>().join(", ");
    let pick = |f: &dyn Fn(f32) -> bool| list.iter().filter(|x| f(x.1)).cloned().collect::<Vec<_>>();
    {
        let (bad_tight, bad_loose, bit_tight, bit_loose) = (pick(&|v| v < least), pick(&|v| v > most), pick(&|v| v < tight), pick(&|v| v > loose));
        let depth = found.thick.unwrap_or(0.0);
        out.push(if !bad_tight.is_empty() {
            check(&title, Level::Fail, format!("Too tight: {}. It has to be between {} and {}", words(&bad_tight), mm(tight), mm(loose)))
        } else if list.is_empty() || (list.len() < 3 && bad_loose.is_empty()) {
            check(&title, Level::Fail, "The walls do not go around the phone, so nothing holds it. Use case(...)")
        } else if !bad_loose.is_empty() {
            check(&title, Level::Fail, format!("Too loose, with air around the phone: {}. It has to be between {} and {}", words(&bad_loose), mm(tight), mm(loose)))
        } else if depth > if soft { 0.4 } else { 0.7 } || depth < if soft { -0.4 } else { 0.0 } {
            check(&title, Level::Fail, format!("The phone has {} mm of room between the back and the rim. It has to be {}", mm(depth), if soft { "about 0" } else { "about 0.25" }))
        } else if let Some(c) = clash {
            c
        } else if !bit_tight.is_empty() || !bit_loose.is_empty() {
            let (l, how) = if bit_tight.is_empty() { (bit_loose, "a little loose") } else { (bit_tight, "a little tight") };
            check(&title, Level::Warn, format!("It is {how}: {}", words(&l)))
        } else {
            check(&title, Level::Ok, format!("Measured room: {}. That is right for {plastic}", words(&list)))
        });
    }

    // ---- what has to stay free
    let mut shut = vec![];
    let edge = s.screen + 0.2;
    let cover = steps(-hh + edge, hh - edge, 60).flat_map(|y| steps(-hw + edge, hw - edge, 30).map(move |x| [x, y, t + 0.05])).filter(|p| within(s, p[0], p[1], edge)).any(|p| look.blocked(p, [0., 0., 1.], 30.));
    if cover {
        shut.push("something covers the screen".to_string());
    }
    if let Some(c) = &s.camera {
        let n = steps(-c.w / 2.0 + 1.5, c.w / 2.0 - 1.5, 14).flat_map(|x| steps(-c.h / 2.0 + 1.5, c.h / 2.0 - 1.5, 14).map(move |y| (x, y))).filter(|(x, y)| {
            let (u, v) = ((x.abs() - c.w / 2.0 + c.r).max(0.0), (y.abs() - c.h / 2.0 + c.r).max(0.0));
            u.hypot(v) < c.r.max(1.5) - 1.0 && look.blocked([c.x + x, c.y + y, -0.05], [0., 0., -1.], 30.)
        }).count();
        if n > 0 {
            shut.push("something covers the camera".into());
        }
    }
    for k in &s.holes {
        let (e, z) = (if k.end == "top" { 1.0 } else { -1.0 }, k.z.unwrap_or(mid));
        let (kw, kh) = if k.plug { (11.0, 5.6) } else { (k.w * 0.7, 0.6) };
        let n = steps(-kw / 2.0, kw / 2.0, 11).flat_map(|x| steps(-kh / 2.0, kh / 2.0, 5).map(move |z| (x, z))).filter(|(x, dz)| look.blocked([k.x + x, e * (hh - 0.5), z + dz], [0., e, 0.], 12.)).count();
        if if k.plug { n > 0 } else { n > 27 } {
            shut.push(if k.plug { "a charging plug does not get through".into() } else { format!("the {} are covered", k.name) });
        }
    }
    for b in &s.buttons {
        let e = if b.side == "right" { 1.0 } else { -1.0 };
        let wall = |y: f32| {
            let o = look.at([e * (hw - 0.3), b.y + y, b.z.unwrap_or(mid)]);
            look.bvh.spans(m, o, [e, 0., 0.], 15.).first().map(|(from, to)| (from - 0.3, to - from))
        };
        // How close it comes to the button itself, and the thinnest place next to it: that is where it bends.
        let near = steps(-b.length * 0.3, b.length * 0.3, 7).filter_map(&wall).map(|w| w.0).reduce(f32::min);
        let thin = steps(-b.length / 2.0 - 2.0, b.length / 2.0 + 2.0, 40).filter_map(&wall).map(|w| w.1).reduce(f32::min).unwrap_or(0.0);
        let name = b.name.to_lowercase();
        match near {
            Some(_) if b.open => shut.push(format!("the {name} only works with a finger on it, so it needs an opening")),
            Some(_) if thin > 1.25 || !soft => shut.push(format!("the {name} can't be pressed through {} mm of plastic", mm(thin))),
            Some(gap) if gap < b.rise - 0.15 => shut.push(format!("the case presses on the {name} all the time")),
            _ => {}
        }
    }
    out.push(if shut.is_empty() {
        check("Openings", Level::Ok, "Screen, camera, charging port and buttons are free")
    } else {
        let text = shut.join(", and ");
        check("Openings", Level::Fail, text[..1].to_uppercase() + &text[1..])
    });

    // ---- the edge over the screen
    out.push(if !soft && reach > 0.75 {
        check("Rim", Level::Fail, format!("The rim reaches {reach:.1} mm over the phone, and {plastic} can't stretch over it. Use TPU, or a rim of 0.5 mm"))
    } else if !soft {
        check("Rim", Level::Warn, format!("{plastic} is stiff, so the case only clips on. TPU grips better and survives a fall"))
    } else if reach < 0.5 {
        check("Rim", Level::Warn, "Nothing reaches over the edge of the screen, so the phone can slip out")
    } else if raised < 0.6 {
        check("Rim", Level::Warn, format!("The rim is only {raised:.1} mm higher than the screen, so the glass can touch the table"))
    } else {
        check("Rim", Level::Ok, format!("It holds the phone with {reach:.1} mm over its edge and keeps the screen {raised:.1} mm off the table"))
    });
    (out, found)
}

pub fn is_soft(plastic: &str) -> bool {
    plastic.to_uppercase().split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with("TP") || w == "PEBA")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::shape;

    /// The outline of the phone, `grow` larger, at this height.
    fn ring(s: &Shape, grow: f32, z: f32) -> Vec<V3> {
        let mut ring: Vec<V3> = vec![];
        for (k, (x, y)) in [(1., 1.), (-1., 1.), (-1., -1.), (1., -1.)].into_iter().enumerate() {
            let mut q: Vec<V3> = (0..=30).map(|i| { let (p, n) = bend(s, i as f32 * 3.0); [(p[0] + n[0] * grow) * x, (p[1] + n[1] * grow) * y, z] }).collect();
            if k % 2 == 1 {
                q.reverse();
            }
            ring.extend(q);
        }
        ring
    }
    /// A closed skin over a row of rings, from the first to the last.
    fn skin(rings: &[Vec<V3>]) -> Mesh {
        let n = rings[0].len();
        let mut out = vec![];
        for i in 0..n {
            let j = (i + 1) % n;
            for w in rings.windows(2) {
                out.extend([[w[0][i], w[0][j], w[1][j]], [w[0][i], w[1][j], w[1][i]]]);
            }
            let (a, b) = (&rings[0], &rings[rings.len() - 1]);
            out.extend([[[0., 0., a[0][2]], a[j], a[i]], [[0., 0., b[0][2]], b[i], b[j]]]);
        }
        Mesh::from_soup(&out)
    }
    fn phone(s: &Shape) -> Mesh {
        skin(&[ring(s, 0.0, 0.0), ring(s, 0.0, s.size[2])])
    }
    /// A plain case with this much room and a rim that reaches this far in. It has no openings.
    fn shell(s: &Shape, room: f32, rim: f32) -> Mesh {
        let t = s.size[2];
        let r = |g: f32, z: f32| ring(s, g, z);
        // Up the outside, over the edge and down the inside.
        skin(&[r(room + 1.6, -1.6), r(room + 1.6, t + 1.1), r(-rim, t + 1.1), r(-rim, t), r(room, t), r(room, 0.0)])
    }

    #[test]
    fn tells_tight_from_loose() {
        let s = shape("iPhone 16 Pro Max").unwrap();
        let phone = phone(s);
        let run = |room: f32, rim: f32, plastic: &str| measure(&shell(s, room, rim), &phone, s, true, plastic);
        let level = |c: &[Check], n: &str| c.iter().find(|c| c.name.starts_with(n)).unwrap().level;
        let (c, f) = run(0.08, 1.1, "TPU");
        assert_eq!(level(&c, "Fits"), Level::Ok, "{f:?} {c:?}");
        for x in [f.sides, f.ends, f.corners] {
            assert!((x.unwrap() - 0.08).abs() < 0.03, "{f:?}");
        }
        assert!((f.rim - 1.1).abs() < 0.15, "{f:?}");
        assert_eq!(level(&run(0.35, 1.1, "TPU").0, "Fits"), Level::Warn);
        assert_eq!(level(&run(0.7, 1.1, "TPU").0, "Fits"), Level::Fail);
        assert_eq!(level(&run(-0.7, 1.1, "TPU").0, "Fits"), Level::Fail);
        assert_eq!(level(&run(0.0, 0.5, "PLA").0, "Fits"), Level::Fail);
        assert_eq!(level(&run(0.25, 1.1, "PLA").0, "Rim"), Level::Fail);
        // Nothing is cut open yet.
        let c = run(0.08, 1.1, "TPU").0;
        let o = c.iter().find(|c| c.name == "Openings").unwrap();
        assert!(o.level == Level::Fail && o.detail.contains("camera") && o.detail.contains("plug"), "{o:?}");
    }

    #[test]
    fn a_round_corner_does_not_fit_a_phone() {
        // The mistake that ruins most printed cases: a guessed radius instead of the real curve.
        let s = shape("iPhone 16 Pro Max").unwrap();
        let round = Shape { corner: [18.0, 2.0], name: s.name.clone(), size: s.size, screen: s.screen, camera: None, buttons: vec![], holes: vec![] };
        let phone = phone(s);
        let (c, f) = measure(&shell(&round, 0.35, 1.0), &phone, s, true, "TPU");
        assert!(f.corners.unwrap() < -0.8 && c[0].level == Level::Fail, "{f:?} {c:?}");
    }

    #[test]
    fn a_stand_must_leave_its_place_empty() {
        let s = shape("iPhone 16 Pro Max").unwrap();
        let phone = phone(s);
        let block = |z: f32| Mesh::from_soup(&crate::mesh::shapes::cuboid([-20., -20., z], [20., 20., z + 10.]));
        assert_eq!(measure(&block(-10.0), &phone, s, false, "PLA").0[0].level, Level::Ok);
        assert_eq!(measure(&block(-8.0), &phone, s, false, "PLA").0[0].level, Level::Fail);
    }
}
