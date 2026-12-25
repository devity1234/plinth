//! Will a build in parts go together? Looks at every two parts that meet: do they overlap, is there room to slide,
//! and is there a straight way in, in the order they are put on.

use crate::{
    bvh::{scatter, Bvh},
    checks::{check, place, Bed, Check, Level},
    mesh::*,
};

/// One part, where it sits in the finished thing.
pub struct Body {
    pub name: String,
    pub m: Mesh,
    pub bvh: Bvh,
    /// Which way it moves when it is put on. None: not joined to anything.
    pub into: Option<V3>,
}
impl Body {
    pub fn new(name: &str, m: Mesh, into: Option<V3>) -> Body {
        Body { name: name.into(), bvh: Bvh::new(&m), m, into }
    }
}

/// How far a snap may bend out of the way, in mm.
const SNAP: f32 = 1.3;
const AXES: [V3; 6] = [[0., 0., -1.], [0., 0., 1.], [-1., 0., 0.], [1., 0., 0.], [0., -1., 0.], [0., 1., 0.]];

fn on(p: V3, d: V3, t: f32) -> V3 {
    [0, 1, 2].map(|i| p[i] + d[i] * t)
}

/// Points on `a` near the box of `b`, about one per square millimetre, and the area each stands for.
fn near(a: &Body, b: &Body, room: f32) -> (Vec<(V3, V3)>, f32) {
    let (lo, hi) = b.m.bounds();
    let close = |t: &[u32; 3]| {
        let tri = a.m.tri(t);
        (0..3).all(|c| tri.iter().any(|p| p[c] >= lo[c] - room) && tri.iter().any(|p| p[c] <= hi[c] + room))
    };
    let area: f32 = a.m.t.iter().filter(|t| close(t)).map(|t| a.m.area(t)).sum();
    let count = (area as usize).clamp(800, 20_000);
    let list = scatter(&a.m, count, close).into_iter().filter(|(p, _)| (0..3).all(|c| p[c] >= lo[c] - room && p[c] <= hi[c] + room)).collect();
    (list, area / count as f32)
}

#[derive(Default)]
struct Meeting {
    /// How deep one is inside the other, and where.
    deep: f32,
    at: Vec<V3>,
    touches: bool,
    /// Area that slides along the other part when it is put on, and how much of that has no room at all.
    slides: f32,
    tight: f32,
}

fn meet(a: &Body, b: &Body, into: Option<V3>, slack: f32) -> Meeting {
    let mut out = Meeting::default();
    for (x, y) in [(a, b), (b, a)] {
        let (list, each) = near(x, y, 0.8);
        for (p, n) in list {
            let Some(d) = y.bvh.nearest(&y.m, p, 0.8).or_else(|| y.bvh.inside(&y.m, p).then(|| y.bvh.nearest(&y.m, p, 50.0).unwrap_or(50.0))) else { continue };
            out.touches = true;
            let inside = d > 0.01 && y.bvh.inside(&y.m, p);
            if inside && d > slack {
                out.deep = out.deep.max(d);
                out.at.push(p);
            }
            if into.is_some_and(|w| dot(n, w).abs() < 0.35) && d < 0.6 {
                out.slides += each;
                if inside || d < 0.03 {
                    out.tight += each;
                }
            }
        }
    }
    out
}

/// How much of `a` runs into the others when it is pulled out again, and which one is in the way.
fn blocked(a: &Body, others: &[Body], into: V3, slack: f32) -> Option<(f32, usize)> {
    let reach = |m: &Mesh| m.v.iter().map(|p| dot(*p, into)).fold((f32::MAX, f32::MIN), |(l, h), x| (l.min(x), h.max(x)));
    let (low, high) = reach(&a.m);
    // Two directions across the way, to look for a side exit.
    let u = norm(cross(into, if into[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] }));
    let w = cross(into, u);
    let sides: Vec<V3> = (0..8).map(|i| (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos()).map(|(s, c)| [0, 1, 2].map(|k| u[k] * c + w[k] * s)).collect();
    // A little back from the surface, so that what it rests against counts as well.
    let back = slack + 0.02;
    let mut worst: Option<(f32, usize)> = None;
    for (j, b) in others.iter().enumerate() {
        // Out of the other part, or well clear of where it sat: past that people find their own way.
        let travel = (high - reach(&b.m).0).min(high - low + 20.0);
        if travel <= 0.0 {
            continue;
        }
        for (x, y, d) in [(a, b, into.map(|c| -c)), (b, a, into)] {
            let ahead = |t: &[u32; 3]| dot(x.m.normal(t), d) > 0.05;
            let area: f32 = x.m.t.iter().filter(|t| ahead(t)).map(|t| x.m.area(t)).sum();
            let count = (area as usize).clamp(600, 6000);
            let hits = scatter(&x.m, count, ahead).iter().filter(|(p, _)| {
                let list = y.bvh.spans(&y.m, on(*p, d, -back), d, travel + back);
                list.iter().any(|(from, to)| {
                    let long = to - from;
                    // What only catches by an edge bends away, as a snap should.
                    long > 0.1 && {
                        let c = on(*p, d, from - back + (long / 2.0).min(0.5));
                        !sides.iter().any(|s| y.bvh.exit_within(&y.m, c, *s, SNAP))
                    }
                })
            }).count();
            let hit = hits as f32 * area / count as f32;
            if hits > 2 && hit > 4.0 && worst.is_none_or(|w| hit > w.0) {
                worst = Some((hit, j));
            }
        }
    }
    worst
}

/// Checks how the parts go together, in their order. Finds a way in for parts where the planned one is blocked.
/// `fine` is for exact shapes; sculpted ones are a little uneven.
pub fn assemble(list: &mut [Body], fine: bool) -> Vec<Check> {
    let slack = if fine { 0.08 } else { 0.25 };
    let all: &[Body] = list;
    let boxes: Vec<(V3, V3)> = all.iter().map(|b| b.m.bounds()).collect();
    let close = |i: usize, j: usize| (0..3).all(|c| boxes[i].0[c] <= boxes[j].1[c] + 0.8 && boxes[j].0[c] <= boxes[i].1[c] + 0.8);

    type Way = (Option<V3>, Option<usize>);
    let (meets, ways): (Vec<(usize, usize, Meeting)>, Vec<Way>) = std::thread::scope(|s| {
        let pairs: Vec<_> = (0..all.len()).flat_map(|i| (0..i).map(move |j| (i, j))).filter(|(i, j)| close(*i, *j)).map(|(i, j)| s.spawn(move || (i, j, meet(&all[i], &all[j], all[i].into, slack)))).collect();
        let meets: Vec<_> = pairs.into_iter().map(|h| h.join().expect("fit thread")).collect();
        let ways: Vec<_> = (0..all.len()).map(|i| {
            let touches = meets.iter().any(|m| m.0 == i && m.2.touches);
            s.spawn(move || {
                let a = &all[i];
                if i == 0 || (a.into.is_none() && !touches) {
                    return (a.into, None);
                }
                let mut first = None;
                for d in a.into.into_iter().chain(AXES) {
                    match blocked(a, &all[..i], d, slack) {
                        None => return (Some(d), None),
                        Some((_, j)) => first = first.or(Some(j)),
                    }
                }
                (a.into, first)
            })
        }).collect();
        (meets, ways.into_iter().map(|h| h.join().expect("fit thread")).collect())
    });

    let (mut overlap, mut tight, mut loose, mut shut) = (vec![], vec![], vec![], vec![]);
    for (i, j, m) in &meets {
        let (a, b) = (&all[*i], &all[*j]);
        if m.deep > slack {
            overlap.push(format!("{} and {} are in the same place, {:.1} mm deep, {}", b.name, a.name, m.deep, place(&m.at, boxes[*j].0, boxes[*j].1)));
        } else if fine && m.tight > (m.slides * 0.4).max(6.0) {
            tight.push(format!("{} rubs along {} on {:.0} mm² with no room between them", a.name, b.name, m.tight));
        }
    }
    for (i, a) in all.iter().enumerate() {
        if (i > 0 && a.into.is_some()) && !meets.iter().any(|(x, y, m)| (*x == i || *y == i) && m.touches) {
            loose.push(a.name.clone());
        }
        if let Some(j) = ways[i].1 {
            shut.push(format!("There is no straight way to put on {}: {} is in the way", a.name, all[j].name));
        }
    }
    let say = |name: &str, bad: Vec<String>, good: &str, help: &str| {
        if bad.is_empty() { check(name, Level::Ok, good) } else { check(name, Level::Fail, format!("{}. {help}", bad.iter().take(4).cloned().collect::<Vec<_>>().join("; "))) }
    };
    let out = vec![
        say("No collisions", overlap, "No two parts are in the same place", "Cut the shape of one, grown by the clearance, out of the other"),
        say("Room to fit", tight, "Parts that slide have room to", "Leave 0.1 to 0.2 mm on each side for joints that hold, 0.25 to 0.4 mm for parts that move"),
        say("Joined", loose.iter().map(|n| format!("{n} touches no other part")).collect(), "Every part has something to hold on to", "Move it to where it belongs, or leave out `into` for something that is not joined"),
        say("Goes together", shut, "Every part has a straight way in, in this order", "Change the order, open the path, or split the part that is in the way into two halves"),
    ];
    for (b, w) in list.iter_mut().zip(ways) {
        b.into = w.0;
    }
    out
}

/// The side a part should lie on: the planned one if it can stand on it, otherwise the one that needs the least support.
pub fn best_down(m: &Mesh, wish: Option<V3>, bed: Bed) -> V3 {
    let (lo, hi) = m.bounds();
    let size = sub(hi, lo);
    // Whether it stands on that side, the area that would need support, and the height.
    let look = |d: V3| {
        let floor = m.v.iter().map(|p| dot(*p, d)).fold(f32::MIN, f32::max);
        let (mut flat, mut hangs) = (0.0, 0.0);
        for t in &m.t {
            let up = dot(m.normal(t), d);
            if up > 0.73 {
                let gap = m.tri(t).iter().map(|p| floor - dot(*p, d)).fold((f32::MAX, f32::MIN), |(l, h), x| (l.min(x), h.max(x)));
                if gap.1 < 0.08 && up > 0.9 {
                    flat += m.area(t);
                } else if gap.0 > 0.3 {
                    hangs += m.area(t);
                }
            }
        }
        let a = (0..3).max_by(|x, y| d[*x].abs().total_cmp(&d[*y].abs())).unwrap_or(2);
        let (x, y, tall) = (size[(a + 1) % 3], size[(a + 2) % 3], size[a]);
        let stands = flat >= (x * y * 0.02).clamp(12.0, 150.0) && tall < 8.0 * x.min(y).max(flat.sqrt());
        (stands, crate::checks::fits([x, y, tall], bed), hangs, tall)
    };
    if let Some(d) = wish.filter(|d| look(*d).0) {
        return d;
    }
    let all = AXES.map(|d| (d, look(d)));
    let best = all.iter().min_by(|(_, a), (_, b)| (!a.0, !a.1, a.2.round(), a.3).partial_cmp(&(!b.0, !b.1, b.2.round(), b.3)).unwrap_or(std::cmp::Ordering::Equal));
    best.map_or([0., 0., -1.], |x| x.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::shapes::cuboid;

    fn body(name: &str, soups: &[Vec<[V3; 3]>], into: Option<V3>) -> Body {
        Body::new(name, Mesh::from_soup(&soups.concat()), into)
    }
    /// A block with a square hole from the top, made as one skin.
    fn block(hole: f32, deep: f32) -> Vec<[V3; 3]> {
        let (a, b) = (20.0 - hole / 2.0, 20.0 + hole / 2.0);
        let floor = 20.0 - deep;
        let mut s = cuboid([0.; 3], [40., 40., 20.]);
        s.retain(|t| !t.iter().all(|p| p[2] == 20.0));
        let quad = |p: V3, q: V3, r: V3, t: V3| vec![[p, q, r], [p, r, t]];
        for (x0, y0, x1, y1) in [(0., 0., 40., a), (0., b, 40., 40.), (0., a, a, b), (b, a, 40., b)] {
            s.extend(quad([x0, y0, 20.], [x1, y0, 20.], [x1, y1, 20.], [x0, y1, 20.]));
        }
        s.extend(quad([a, a, floor], [b, a, floor], [b, b, floor], [a, b, floor]));
        let ring = [[a, a], [b, a], [b, b], [a, b]];
        for i in 0..4 {
            let (p, q) = (ring[i], ring[(i + 1) % 4]);
            s.extend(quad([p[0], p[1], floor], [p[0], p[1], 20.], [q[0], q[1], 20.], [q[0], q[1], floor]));
        }
        s
    }
    fn peg(width: f32, from: f32) -> Vec<[V3; 3]> {
        let (a, b) = (20.0 - width / 2.0, 20.0 + width / 2.0);
        cuboid([a, a, from], [b, b, 40.])
    }
    fn levels(list: &mut [Body]) -> Vec<Level> {
        let c = assemble(list, true);
        println!("{c:?}");
        c.iter().map(|c| c.level).collect()
    }
    const DOWN: Option<V3> = Some([0., 0., -1.]);
    use Level::{Fail, Ok};

    #[test]
    fn a_peg_with_room_goes_in_and_one_without_does_not() {
        assert_eq!(levels(&mut [body("Block", &[block(10.0, 15.0)], None), body("Peg", &[peg(9.7, 5.0)], DOWN)]), [Ok; 4]);
        assert_eq!(levels(&mut [body("Block", &[block(10.0, 15.0)], None), body("Peg", &[peg(10.0, 5.0)], DOWN)]), [Ok, Fail, Ok, Ok]);
        assert_eq!(levels(&mut [body("Block", &[block(10.0, 15.0)], None), body("Peg", &[peg(12.0, 5.0)], DOWN)])[0], Fail);
    }

    #[test]
    fn a_wrong_way_in_is_put_right() {
        let mut l = [body("Block", &[block(10.0, 15.0)], None), body("Peg", &[peg(9.7, 5.0)], Some([1., 0., 0.]))];
        assert_eq!(levels(&mut l), [Ok; 4]);
        assert_eq!(l[1].into, DOWN);
        // Not told which way: it is found.
        let mut l = [body("Block", &[block(10.0, 15.0)], None), body("Peg", &[peg(9.7, 5.0)], None)];
        assert_eq!(levels(&mut l), [Ok; 4]);
        assert_eq!(l[1].into, DOWN);
    }

    #[test]
    fn what_is_locked_in_or_hangs_in_the_air_is_found() {
        // A cube inside a closed box.
        let hollow = [cuboid([0.; 3], [40.; 3]), cuboid([4.; 3], [36.; 3]).into_iter().map(|[a, b, c]| [a, c, b]).collect()];
        let l = levels(&mut [body("Box", &hollow, None), body("Cube", &[cuboid([10., 10., 4.], [30., 30., 24.])], DOWN)]);
        assert_eq!(l, [Ok, Ok, Ok, Fail]);
        let far = || cuboid([100., 0., 0.], [110., 10., 10.]);
        assert_eq!(levels(&mut [body("Box", &hollow, None), body("Cube", &[far()], DOWN)]), [Ok, Ok, Fail, Ok]);
        // Not meant to be joined.
        assert_eq!(levels(&mut [body("Box", &hollow, None), body("Cube", &[far()], None)]), [Ok; 4]);
    }

    #[test]
    fn a_small_snap_is_no_obstacle() {
        // The peg has a ridge that catches under a lip by half a millimetre.
        let lip = |x0: f32, x1: f32| cuboid([x0, 15., 17.], [x1, 25., 19.]);
        let base = [block(10.0, 15.0), lip(14.0, 15.6)];
        let snap = [peg(8.6, 5.0), cuboid([15.1, 16., 12.], [16., 24., 15.])];
        assert_eq!(levels(&mut [body("Block", &base, None), body("Peg", &snap, DOWN)])[3], Ok);
    }

    #[test]
    fn picks_the_side_to_lie_on() {
        let bed = Bed { size: [264., 264., 270.], nozzle: 0.4 };
        // A slab on a foot is printed upside down.
        let tee = Mesh::from_soup(&[cuboid([0., 0., 20.], [40., 40., 24.]), cuboid([15., 15., 0.], [25., 25., 20.])].concat());
        assert_eq!(best_down(&tee, None, bed), [0., 0., 1.]);
        // What was planned counts as long as it works.
        assert_eq!(best_down(&tee, Some([0., 0., -1.]), bed), [0., 0., -1.]);
        let pole = Mesh::from_soup(&cuboid([0.; 3], [8., 8., 200.]));
        assert!(best_down(&pole, Some([0., 0., -1.]), bed)[2] == 0.0);
    }
}
