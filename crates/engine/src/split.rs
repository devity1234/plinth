//! Turns a model into plates of parts: lays every part on its best side, cuts what is larger than the printer into
//! parts that fit, with holes for loose pins that line them up again, and works out how it all goes together.

use crate::{mesh::*, model::Step, paint};
use anyhow::{bail, Result};
use spade::{ConstrainedDelaunayTriangulation as Cdt, HasPosition, Point2, Triangulation};
use std::collections::{BTreeMap, HashMap};

/// Between parts on a plate, so that each can have a brim.
const GAP: f32 = 10.0;
/// More than this is a mistake in the size, not a project for a weekend.
const MOST: usize = 48;
/// Solid material that has to stay around a pin hole.
const WALL: f32 = 1.2;

/// Radius and depth of a pin hole in mm, the sturdy one first.
const HOLES: [(f32, f32); 2] = [(3.1, 10.5), (2.1, 7.5)];
/// How much thinner a pin is than its hole. Printed holes come out a little small.
const LOOSE: f32 = 0.2;
const ROUND: usize = 24;

type P2 = [f64; 2];

/// One solid that has to be printed, as it sits in the finished thing.
#[derive(Default)]
pub struct Whole {
    pub name: String,
    pub soup: Vec<[V3; 3]>,
    /// Paint codes by triangle.
    pub codes: BTreeMap<u32, String>,
    /// The side that lies on the plate, as a direction. None leaves it as it stands.
    pub down: Option<V3>,
    /// Which way it moves when it is put on, and what to do then.
    pub into: V3,
    pub how: String,
}

#[derive(Default)]
pub struct Plate {
    pub soup: Vec<[V3; 3]>,
    /// Paint codes by triangle, as in paint.json.
    pub codes: BTreeMap<u32, String>,
    /// The parts on it as they lie there, without the pins.
    pub parts: Vec<Mesh>,
    /// Their numbers in `Cut::items`.
    pub items: Vec<u32>,
    /// The colour when everything on it has the same one: 0 is the model's own, 1 the first painted one.
    pub ink: Option<u8>,
}
/// A part where it belongs in the finished thing.
pub struct Placed {
    pub name: String,
    pub soup: Vec<[V3; 3]>,
    pub ink: Option<u8>,
}
pub struct Cut {
    pub plates: Vec<Plate>,
    pub items: Vec<Placed>,
    pub steps: Vec<Step>,
    pub parts: usize,
    pub pins: usize,
    /// Places where two parts meet without room for a pin.
    pub plain: usize,
}

type Turn = [V3; 3];
fn times(r: &Turn, p: V3) -> V3 {
    r.map(|row| dot(row, p))
}
/// Where a part belongs: `turn` and then `off` take it from where it is now to its place in the finished thing.
#[derive(Clone)]
struct Home {
    turn: Turn,
    off: V3,
}
impl Default for Home {
    fn default() -> Self {
        Home { turn: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], off: [0.0; 3] }
    }
}

/// The turn that brings a direction to point straight down. Quarter turns come out exact.
pub fn lay(down: V3) -> Turn {
    let z = norm(down).map(|x| if x == 0.0 { 0.0 } else { -x });
    // Keep the left-right direction where that is possible, so things lie on the plate the way people picture them.
    let near = if z[0].abs() < 0.9 { [1., 0., 0.] } else { [0., 1., 0.] };
    let x = norm(sub(near, z.map(|c| c * dot(near, z))));
    [x, cross(z, x), z]
}

/// A solid with its paint, by triangle number.
#[derive(Clone, Default)]
struct Piece {
    m: Mesh,
    codes: HashMap<u32, String>,
    home: Home,
    /// Which part it came from, and which piece of it, counted along x, y and z before anything was turned.
    whole: usize,
    cell: [usize; 3],
}
type Loose = Vec<([V3; 3], Option<String>)>;

impl Piece {
    fn weld(soup: Loose) -> Piece {
        let tris: Vec<_> = soup.iter().map(|x| x.0).collect();
        let (m, kept) = Mesh::from_soup_kept(&tris);
        let codes = kept.iter().enumerate().filter_map(|(new, old)| Some((new as u32, soup[*old as usize].1.clone()?))).collect();
        Piece { m, codes, ..Default::default() }
    }
    /// Moves it, and remembers the way back.
    fn shift(&mut self, r: &Turn, off: V3) {
        for p in &mut self.m.v {
            let q = times(r, *p);
            *p = [0, 1, 2].map(|i| q[i] + off[i]);
        }
        // Backwards: off with the shift, then the turn undone, then what was there before.
        let t = &self.home.turn;
        let turn = [0, 1, 2].map(|i| [0, 1, 2].map(|j| (0..3).map(|k| t[i][k] * r[j][k]).sum::<f32>()));
        let back = times(&turn, off);
        self.home = Home { off: sub(self.home.off, back), turn };
    }
    fn settle(&mut self) {
        let (lo, hi) = self.m.bounds();
        self.shift(&Home::default().turn, [-(lo[0] + hi[0]) / 2.0, -(lo[1] + hi[1]) / 2.0, -lo[2]]);
    }
    fn turn(&mut self, degrees: f32) {
        let (s, c) = degrees.to_radians().sin_cos();
        self.shift(&[[c, -s, 0.], [s, c, 0.], [0., 0., 1.]], [0.0; 3]);
        self.settle();
    }
    fn placed(&self) -> Vec<[V3; 3]> {
        let v: Vec<V3> = self.m.v.iter().map(|p| { let q = times(&self.home.turn, *p); [0, 1, 2].map(|i| q[i] + self.home.off[i]) }).collect();
        self.m.t.iter().map(|t| t.map(|i| v[i as usize])).collect()
    }
    /// The colour, when it has only one.
    fn ink(&self) -> Option<u8> {
        if self.codes.is_empty() {
            return Some(0);
        }
        let c = paint::plain(self.codes.values().next()?)?;
        (self.codes.len() == self.m.t.len() && self.codes.values().all(|x| paint::plain(x) == Some(c))).then_some(c as u8)
    }
    /// The same piece without its share of a turn, for the pieces made from it.
    fn like(&self, m: Piece) -> Piece {
        Piece { home: self.home.clone(), whole: self.whole, cell: self.cell, ..m }
    }
}

/// The largest a part may be. Several colours need a corner of the plate to clean the nozzles on.
pub fn room(bed: V3, colours: usize) -> V3 {
    [bed[0] - 12.0, bed[1] - if colours > 1 { 66.0 } else { 12.0 }, bed[2] - 0.5]
}

/// How many parts a model this large becomes, at least.
pub fn count(size: V3, room: V3) -> usize {
    let n = |s: V3| (0..3).map(|i| (s[i] / room[i]).ceil().max(1.0) as usize).product::<usize>();
    n(size).min(n([size[1], size[0], size[2]]))
}
pub fn too_many(parts: usize) -> bool {
    parts > MOST
}

/// Everything the printer needs for these parts. `apart` gives every part a plate of its own.
pub fn split(wholes: Vec<Whole>, bed: V3, apart: bool) -> Result<Cut> {
    let mut parts: Vec<Piece> = vec![];
    // Pins lie with the part they belong to, so they come in its colour.
    let mut pins: Vec<(usize, Piece)> = vec![];
    let mut plain = 0;
    let (mut names, mut steps) = (vec![], vec![]);
    for (w, whole) in wholes.iter().enumerate() {
        let mut all = Piece::weld(whole.soup.iter().enumerate().map(|(i, t)| (*t, whole.codes.get(&(i as u32)).cloned())).collect());
        all.whole = w;
        if let Some(d) = whole.down {
            all.shift(&lay(d), [0.0; 3]);
        }
        all.settle();
        let one_colour = all.ink().is_some();
        let room = room(bed, if one_colour { 1 } else { 2 });
        let size = all.m.size();
        let (made, holes, bare) = if (0..3).all(|i| size[i] <= room[i]) || one_colour && (0..3).all(|i| size[i] <= bed[i]) {
            (vec![all], [0, 0], 0)
        } else {
            to_size(all, room).map_err(|e| if whole.name.is_empty() { e } else { e.context(whole.name.clone()) })?
        };
        plain += bare;
        let first = parts.len();
        for (k, n) in holes.iter().enumerate() {
            pins.extend((0..*n).map(|_| (first, pin(HOLES[k]))));
        }
        let glued = holes == [0, 0];
        join(&made, whole, first, glued, &mut names, &mut steps);
        parts.extend(made);
    }
    if parts.is_empty() {
        bail!("This model could not be cut into parts. Try it a little smaller, or ask the AI for a simpler shape.");
    }
    let items: Vec<Placed> = parts.iter().zip(names).map(|(p, name)| Placed { name, soup: p.placed(), ink: p.ink() }).collect();
    let (count, pin_count) = (parts.len(), pins.len());
    // One colour per plate where parts have only one, so nothing is wasted on cleaning nozzles.
    let mut groups: Vec<(Option<u8>, Vec<(Piece, Option<u32>)>)> = vec![];
    let first_of: Vec<_> = pins.into_iter().map(|(i, p)| (items[i].ink, i, p)).collect();
    for (i, p) in parts.into_iter().enumerate() {
        let ink = items[i].ink;
        let at = groups.iter().position(|g| g.0 == ink && !apart).unwrap_or_else(|| {
            groups.push((ink, vec![]));
            groups.len() - 1
        });
        groups[at].1.push((p, Some(i as u32)));
    }
    for (ink, i, p) in first_of {
        let at = groups.iter().position(|g| if apart { g.1.iter().any(|x| x.1 == Some(i as u32)) } else { g.0 == ink }).unwrap_or(0);
        groups[at].1.push((p, None));
    }
    let mut plates = vec![];
    for (ink, mut list) in groups {
        // Large ones first, and the pins into whatever gaps are left.
        list.sort_by(|a, b| (a.1.is_none(), area(&b.0.m)).partial_cmp(&(b.1.is_none(), area(&a.0.m))).unwrap_or(std::cmp::Ordering::Equal));
        let made = lay_out(list, room(bed, if ink.is_some() { 1 } else { 2 }))?;
        plates.extend(made.into_iter().map(|p| Plate { ink, ..p }));
    }
    // In the order in which they are needed.
    plates.sort_by_key(|p| p.items.iter().min().copied().unwrap_or(u32::MAX));
    Ok(Cut { plates, items, steps, parts: count, pins: pin_count, plain })
}

/// Names the pieces of one part and says how they go together, and then onto what is already there.
fn join(made: &[Piece], whole: &Whole, first: usize, glued: bool, names: &mut Vec<String>, steps: &mut Vec<Step>) {
    let most = [0, 1, 2].map(|a| made.iter().map(|p| p.cell[a]).max().unwrap_or(0) + 1);
    // Cells are counted along the axes the part had when it was cut. Which ones are those in the finished thing?
    let turn = made.first().map_or(Home::default().turn, |p| p.home.turn);
    let way = |a: usize| {
        let to = [turn[0][a], turn[1][a], turn[2][a]];
        let i = (0..3).max_by(|x, y| to[*x].abs().total_cmp(&to[*y].abs())).unwrap_or(a);
        (i, to[i] >= 0.0, to)
    };
    let word = |p: &Piece| {
        let mut w = [None, None, None];
        for a in (0..3).filter(|a| most[*a] > 1) {
            let (i, up, _) = way(a);
            let k = if up { p.cell[a] } else { most[a] - 1 - p.cell[a] };
            let list = [["left", "middle", "right"], ["front", "middle", "back"], ["bottom", "middle", "top"]][i];
            w[i] = Some(match (most[a], k) {
                (_, 0) => list[0].to_string(),
                (n, k) if k + 1 == n => list[2].to_string(),
                (3, _) => list[1].to_string(),
                (_, k) => format!("{} {}", ["column", "row", "level"][i], k + 1),
            });
        }
        let [x, y, z] = w;
        let place = [z, y, x].into_iter().flatten().collect::<Vec<_>>().join(" ");
        match (whole.name.is_empty(), place.is_empty()) {
            (true, true) => "Model".to_string(),
            (true, false) => place[..1].to_uppercase() + &place[1..],
            (false, true) => whole.name.clone(),
            (false, false) => format!("{}, {place}", whole.name),
        }
    };
    let words: Vec<String> = made.iter().map(word).collect();
    for (i, w) in words.iter().enumerate() {
        // Pieces of the same corner that no longer hang together, like two legs.
        let same = words.iter().filter(|x| *x == w).count();
        names.push(if same > 1 { format!("{w} {}", words[..i].iter().filter(|x| *x == w).count() + 1) } else { w.clone() });
    }
    let all: Vec<u32> = (0..made.len() as u32).map(|i| first as u32 + i).collect();
    let start = steps.is_empty();
    if made.len() == 1 {
        steps.push(Step { moves: all, into: if start { [0.0; 3] } else { whole.into }, how: whole.how.clone() });
        return;
    }
    // Rows first, then rows to layers, then layers on top of each other: pins only go in one way at a time.
    let how = if glued { "Glue it on" } else { "Put the pins in the holes and push it on" };
    let pick = |f: &dyn Fn([usize; 3]) -> bool| -> Vec<u32> { made.iter().zip(&all).filter(|(p, _)| f(p.cell)).map(|x| *x.1).collect() };
    let mut add = |moves: Vec<u32>, a: usize, first: bool| {
        if !moves.is_empty() {
            let to = way(a).2;
            steps.push(Step { moves, into: if first { [0.0; 3] } else { to.map(|x| if x == 0.0 { 0.0 } else { -x }) }, how: if first { String::new() } else { how.into() } });
        }
    };
    for z in 0..most[2] {
        let level = made.iter().filter(|p| p.cell[2] == z).count();
        for y in 0..most[1] {
            // One that is alone goes straight to its place instead of being started as a group.
            let row = made.iter().filter(|p| p.cell[2] == z && p.cell[1] == y).count();
            if z > 0 && level == 1 || y > 0 && row == 1 {
                if level > 1 {
                    add(pick(&|c| c[1] == y && c[2] == z), 1, false);
                }
                continue;
            }
            let mut begun = false;
            for x in 0..most[0] {
                let moves = pick(&|c| c == [x, y, z]);
                let some = !moves.is_empty();
                add(moves, 0, !begun);
                begun |= some;
            }
            if y > 0 {
                add(pick(&|c| c[1] == y && c[2] == z), 1, false);
            }
        }
        if z > 0 {
            add(pick(&|c| c[2] == z), 2, false);
        }
    }
    if !start {
        steps.push(Step { moves: all, into: whole.into, how: whole.how.clone() });
    }
}

/// Turns or cuts one part until it fits.
fn to_size(mut all: Piece, room: V3) -> Result<(Vec<Piece>, [usize; 2], usize)> {
    let (mut pins, mut plain) = ([0usize; 2], 0);
    let mut pieces = vec![];
    if let Some(degrees) = turn_to_fit(&all.m, room) {
        all.turn(degrees);
        pieces.push(all);
    } else {
        let size = all.m.size();
        let n = |s: V3| (0..3).map(|i| (s[i] / room[i]).ceil().max(1.0) as usize).product::<usize>();
        if too_many(count(size, room)) {
            bail!("This is so large that it would take more than {MOST} parts. Make it smaller.");
        }
        if n([size[1], size[0], size[2]]) < n(size) {
            all.turn(90.0);
        }
        let planes: Vec<Vec<f32>> = (0..3).map(|a| places(&all.m, a, room[a])).collect();
        pieces.push(all);
        for a in 0..3 {
            // Later cuts must not run through a pin.
            let ahead: Vec<(usize, f32)> = (a + 1..3).flat_map(|b| planes[b].iter().map(move |d| (b, *d))).collect();
            for &d in &planes[a] {
                let mut next = vec![];
                for mut p in pieces {
                    let (lo, hi) = p.m.bounds();
                    if lo[a] >= d || hi[a] <= d {
                        p.cell[a] += usize::from(lo[a] >= d);
                        next.push(p);
                        continue;
                    }
                    let c = cut(&p, a, d, &ahead);
                    for (side, half) in c.sides.into_iter().enumerate().filter(|x| !x.1.m.t.is_empty()) {
                        let mut half = p.like(half);
                        half.cell[a] += side;
                        next.push(half);
                    }
                    plain += c.plain;
                    for k in c.pins {
                        pins[k] += 1;
                    }
                }
                pieces = next;
            }
        }
    }
    let mut parts: Vec<Piece> = pieces.into_iter().flat_map(separate).collect();
    if parts.len() > 1 {
        parts.iter_mut().for_each(|p| stand(p, room));
    }
    Ok((parts, pins, plain))
}

fn area(m: &Mesh) -> f32 {
    let s = m.size();
    s[0] * s[1]
}

/// A long thin model often fits from corner to corner. Then nothing has to be cut.
fn turn_to_fit(m: &Mesh, room: V3) -> Option<f32> {
    if m.size()[2] > room[2] {
        return None;
    }
    let spare = |degrees: f32| {
        let (s, c) = degrees.to_radians().sin_cos();
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in &m.v {
            for (i, x) in [p[0] * c - p[1] * s, p[0] * s + p[1] * c].into_iter().enumerate() {
                lo[i] = lo[i].min(x);
                hi[i] = hi[i].max(x);
            }
        }
        (room[0] - hi[0] + lo[0]).min(room[1] - hi[1] + lo[1])
    };
    (0..36).map(|i| i as f32 * 5.0).map(|d| (d, spare(d))).filter(|x| x.1 >= 0.0).max_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
}

/// Where to cut along one axis: evenly, but moved a little to where pins have room and the cut is simple.
fn places(m: &Mesh, a: usize, room: f32) -> Vec<f32> {
    let (lo, hi) = m.bounds();
    let size = hi[a] - lo[a];
    let n = (size / room).ceil().max(1.0);
    let each = size / n;
    let slide = ((room - each) / 2.0).min(each * 0.2);
    (1..n as usize)
        .map(|i| {
            let even = lo[a] + each * i as f32;
            let tries = [0i32, 1, -1, 2, -2, 3, -3, 4, -4].map(|k| even + slide * k as f32 / 4.0);
            let score = |d: f32| {
                let s = Section::new(m, a, d);
                // A cut that only just misses a flat face leaves a sliver behind.
                let sliver = m.t.iter().any(|t| m.tri(t).iter().all(|p| (p[a] - d).abs() < 0.8));
                let bare = s.regions().iter().filter(|r| !s.spots(r, &[]).iter().any(|c| c.1 >= (HOLES[1].0 + WALL) as f64)).count();
                (bare * 4 + usize::from(sliver) * 3 + s.loops.len(), (d - even).abs())
            };
            let best = tries.into_iter().map(|d| (d, score(d))).min_by(|x, y| x.1 .0.cmp(&y.1 .0).then(x.1 .1.total_cmp(&y.1 .1))).map_or(even, |x| x.0);
            // Exactly on a flat face there is no telling which side it belongs to, so the cut moves a hair away from it.
            let on = |d: f32| m.v.iter().any(|p| (p[a] - d).abs() < 0.004);
            (0..8).map(|k| best + k as f32 * 0.01).find(|d| !on(*d)).unwrap_or(best)
        })
        .collect()
}

// ---------------------------------------------------------------- the face of a cut

/// Outlines of a model at one height of an axis, solid on their left when seen from further up the axis.
struct Section {
    a: usize,
    d: f32,
    edges: Vec<(P2, P2)>,
    loops: Vec<Vec<P2>>,
    rows: Vec<Vec<u32>>,
    low: f64,
    step: f64,
}

/// The two axes across, so that they and `a` are right-handed.
fn across(a: usize) -> (usize, usize) {
    ((a + 1) % 3, (a + 2) % 3)
}
fn above(p: V3, a: usize, d: f32) -> bool {
    p[a] >= d
}
/// Where an edge meets the cut. Both triangles at the edge have to get the very same point.
fn meet(p: V3, q: V3, a: usize, d: f32) -> V3 {
    let (p, q) = if p.iter().zip(&q).find(|(x, y)| x != y).is_some_and(|(x, y)| x > y) { (q, p) } else { (p, q) };
    let t = ((d - p[a]) as f64 / (q[a] - p[a]) as f64).clamp(0.0, 1.0);
    let mut r = [0, 1, 2].map(|i| (p[i] as f64 + (q[i] as f64 - p[i] as f64) * t) as f32);
    r[a] = d;
    r
}
/// Turns a triangle that crosses the cut so that the corner alone on its side comes first.
fn lone_first(t: [V3; 3], a: usize, d: f32) -> Option<[V3; 3]> {
    let s = t.map(|p| above(p, a, d));
    if s[0] == s[1] && s[1] == s[2] {
        return None;
    }
    let k = (0..3).find(|&k| s[(k + 1) % 3] == s[(k + 2) % 3]).unwrap_or(0);
    Some([t[k], t[(k + 1) % 3], t[(k + 2) % 3]])
}

impl Section {
    fn new(m: &Mesh, a: usize, d: f32) -> Section {
        let (u, w) = across(a);
        // Exactly the numbers of the mesh, only never one too tiny for the triangulation.
        let flat = |p: V3| [p[u], p[w]].map(|x| if x.abs() < 1e-9 { 0.0 } else { x as f64 });
        let mut edges = vec![];
        for t in &m.t {
            let Some([p, q, r]) = lone_first(m.tri(t), a, d) else { continue };
            let (x, y) = (flat(meet(p, q, a, d)), flat(meet(p, r, a, d)));
            if x != y {
                edges.push(if above(p, a, d) { (x, y) } else { (y, x) });
            }
        }
        let low = edges.iter().map(|e| e.0[1].min(e.1[1])).fold(f64::MAX, f64::min);
        let high = edges.iter().map(|e| e.0[1].max(e.1[1])).fold(f64::MIN, f64::max);
        let step = ((high - low) / 400.0).max(1e-3);
        let mut rows = vec![vec![]; if edges.is_empty() { 0 } else { ((high - low) / step) as usize + 1 }];
        for (i, e) in edges.iter().enumerate() {
            let row = |y: f64| ((y - low) / step) as usize;
            for r in row(e.0[1].min(e.1[1]))..=row(e.0[1].max(e.1[1])) {
                rows[r].push(i as u32);
            }
        }
        let loops = chain(&edges);
        Section { a, d, edges, loops, rows, low, step }
    }

    fn inside(&self, p: P2) -> bool {
        let r = (p[1] - self.low) / self.step;
        r >= 0.0 && self.rows.get(r as usize).is_some_and(|row| winding(row.iter().map(|i| self.edges[*i as usize]), p) > 0)
    }

    /// Outlines around solid material, without the ones around holes.
    fn regions(&self) -> Vec<&Vec<P2>> {
        self.loops.iter().filter(|l| spread(l) > 30.0).collect()
    }

    /// Points spread over one region with their distance to the nearest edge.
    fn spots(&self, region: &[P2], keep_off: &[(usize, f32)]) -> Vec<(P2, f64)> {
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in region {
            for i in 0..2 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let step = ((hi[0] - lo[0]).max(hi[1] - lo[1]) / 24.0).max(2.0);
        let (u, w) = across(self.a);
        let mut out = vec![];
        let n = |i: usize| ((hi[i] - lo[i]) / step) as usize + 1;
        for i in 0..n(0) {
            for j in 0..n(1) {
                let even = |i: usize, k: usize| (lo[i] + hi[i]) / 2.0 + (k as f64 - (n(i) - 1) as f64 / 2.0) * step;
                let p = [even(0, i), even(1, j)];
                if !self.inside(p) || winding(ring(region), p) == 0 {
                    continue;
                }
                let edge = self.edges.iter().map(|e| gap(p, *e)).fold(f64::MAX, f64::min);
                let plane = keep_off.iter().map(|(b, d)| (p[if *b == u { 0 } else { debug_assert!(*b == w); 1 }] - *d as f64).abs()).fold(f64::MAX, f64::min);
                out.push((p, edge.min(plane)));
            }
        }
        out
    }
}

fn ring(l: &[P2]) -> impl Iterator<Item = (P2, P2)> + '_ {
    (0..l.len()).map(|i| (l[i], l[(i + 1) % l.len()]))
}
/// Signed area: positive when it runs counter-clockwise, around material.
fn spread(l: &[P2]) -> f64 {
    ring(l).map(|(a, b)| a[0] * b[1] - a[1] * b[0]).sum::<f64>() / 2.0
}
fn winding(edges: impl Iterator<Item = (P2, P2)>, p: P2) -> i32 {
    let mut n = 0;
    for (a, b) in edges {
        let side = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        if a[1] <= p[1] && b[1] > p[1] && side > 0.0 {
            n += 1;
        } else if a[1] > p[1] && b[1] <= p[1] && side < 0.0 {
            n -= 1;
        }
    }
    n
}
/// Distance from a point to a line between two others.
fn gap(p: P2, (a, b): (P2, P2)) -> f64 {
    let (d, e) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let l = d[0] * d[0] + d[1] * d[1];
    let t = if l > 0.0 { ((d[0] * e[0] + d[1] * e[1]) / l).clamp(0.0, 1.0) } else { 0.0 };
    (e[0] - d[0] * t).hypot(e[1] - d[1] * t)
}
/// Joins loose edges into closed outlines.
fn chain(edges: &[(P2, P2)]) -> Vec<Vec<P2>> {
    let key = |p: P2| p.map(|x| (x * 1000.0).round() as i64);
    let mut from: HashMap<[i64; 2], Vec<usize>> = HashMap::new();
    for (i, e) in edges.iter().enumerate() {
        from.entry(key(e.0)).or_default().push(i);
    }
    let (mut used, mut out) = (vec![false; edges.len()], vec![]);
    for i in 0..edges.len() {
        let (mut l, mut at) = (vec![], i);
        while !used[at] {
            used[at] = true;
            l.push(edges[at].0);
            match from.get(&key(edges[at].1)).and_then(|v| v.iter().copied().find(|j| !used[*j])) {
                Some(j) => at = j,
                None => break,
            }
        }
        if l.len() > 2 {
            out.push(l);
        }
    }
    out
}

// ---------------------------------------------------------------- cutting

struct Halves {
    sides: [Piece; 2],
    /// Which kind of hole each pin goes in.
    pins: Vec<usize>,
    plain: usize,
}

fn cut(p: &Piece, a: usize, d: f32, ahead: &[(usize, f32)]) -> Halves {
    let s = Section::new(&p.m, a, d);
    let (pins, plain) = pins(&p.m, &s, ahead);
    let mut out: [Loose; 2] = Default::default();
    for (i, t) in p.m.t.iter().enumerate() {
        let (tri, code) = (p.m.tri(t), p.codes.get(&(i as u32)));
        let Some([p, q, r]) = lone_first(tri, a, d) else {
            out[above(tri[0], a, d) as usize].push((tri, code.cloned()));
            continue;
        };
        let (x, y) = (meet(p, q, a, d), meet(p, r, a, d));
        let mut add = |side: bool, t: [V3; 3]| out[side as usize].push((t, code.and_then(|c| paint::moved(c, tri, t))));
        add(above(p, a, d), [p, x, y]);
        add(above(q, a, d), [x, q, r]);
        add(above(q, a, d), [x, r, y]);
    }
    for t in cap(&s, &pins) {
        out[0].push((t, None));
        out[1].push(([t[0], t[2], t[1]], None));
    }
    for (at, kind) in &pins {
        let (r, deep) = HOLES[*kind];
        let ring = circle(*at, r, a);
        for (side, z) in [(0, d - deep), (1, d + deep)] {
            let put = |p: P2, z: f32| lift(p, a, z);
            for i in 0..ROUND {
                let (p, q) = (ring[i], ring[(i + 1) % ROUND]);
                for t in [[put(p, d), put(q, d), put(q, z)], [put(p, d), put(q, z), put(p, z)], [put(ring[0], z), put(p, z), put(q, z)]] {
                    out[side].push((if side == 0 { t } else { [t[0], t[2], t[1]] }, None));
                }
            }
        }
    }
    Halves { sides: out.map(Piece::weld), pins: pins.iter().map(|p| p.1).collect(), plain }
}

fn lift(p: P2, a: usize, z: f32) -> V3 {
    let (u, w) = across(a);
    let mut out = [z; 3];
    (out[u], out[w]) = (p[0] as f32, p[1] as f32);
    out
}
fn circle(at: P2, r: f32, a: usize) -> Vec<P2> {
    // Sideways holes get a corner at the top instead of a flat piece, which prints without sagging.
    let off = if a == 2 { 0.0 } else { std::f64::consts::PI / ROUND as f64 * 2.0 };
    // Through f32, so they are the same numbers as in the mesh.
    (0..ROUND).map(|i| (off + i as f64 / ROUND as f64 * std::f64::consts::TAU).sin_cos()).map(|(s, c)| [(at[0] + c * r as f64) as f32 as f64, (at[1] + s * r as f64) as f32 as f64]).collect()
}

struct Dot(Point2<f64>);
impl HasPosition for Dot {
    type Scalar = f64;
    fn position(&self) -> Point2<f64> {
        self.0
    }
}

/// The new flat face, seen from above the cut, with openings for the pins.
fn cap(s: &Section, pins: &[(P2, usize)]) -> Vec<[V3; 3]> {
    let holes: Vec<Vec<P2>> = pins.iter().map(|(at, k)| circle(*at, HOLES[*k].0, s.a)).collect();
    let mut net: Cdt<Dot> = Cdt::new();
    for (p, q) in s.edges.iter().copied().chain(holes.iter().flat_map(|h| ring(h))) {
        let mut dot = |p: P2| net.insert(Dot(Point2::new(p[0], p[1])));
        if let (Ok(a), Ok(b)) = (dot(p), dot(q)) {
            if a != b {
                // Outlines of solids that overlap cross each other.
                net.add_constraint_and_split(a, b, Dot);
            }
        }
    }
    net.inner_faces()
        .filter_map(|f| {
            let t = f.vertices().map(|v| [v.position().x, v.position().y]);
            let c = [0, 1].map(|i| (t[0][i] + t[1][i] + t[2][i]) / 3.0);
            (s.inside(c) && !holes.iter().any(|h| winding(ring(h), c) != 0)).then(|| t.map(|p| lift(p, s.a, s.d)))
        })
        .collect()
}

/// Picks where pins go: far apart, and only where the whole pin is surrounded by material.
fn pins(m: &Mesh, s: &Section, ahead: &[(usize, f32)]) -> (Vec<(P2, usize)>, usize) {
    let (mut out, mut plain) = (vec![], 0);
    for region in s.regions() {
        let spots = s.spots(region, ahead);
        let size = spread(region);
        let want = if size < 250.0 { 1 } else if size < 4000.0 { 2 } else { 4 };
        let mut mine: Vec<(P2, usize)> = vec![];
        for (k, (r, deep)) in HOLES.iter().enumerate() {
            let need = (r + WALL) as f64;
            let mut free: Vec<_> = spots.iter().filter(|x| x.1 >= need).copied().collect();
            let mut tries = 60;
            while mine.len() < want && !free.is_empty() && tries > 0 {
                tries -= 1;
                let mid = [0, 1].map(|i| free.iter().map(|x| x.0[i]).sum::<f64>() / free.len() as f64);
                let far = |x: &(P2, f64)| {
                    let to = |q: P2| (x.0[0] - q[0]).hypot(x.0[1] - q[1]);
                    // One pin alone sits where there is most material; several go to opposite ends.
                    if want == 1 { x.1 } else if mine.is_empty() { to(mid) } else { mine.iter().map(|q| to(q.0)).fold(f64::MAX, f64::min) }
                };
                let i = (0..free.len()).max_by(|a, b| far(&free[*a]).total_cmp(&far(&free[*b]))).unwrap_or(0);
                let (at, _) = free.swap_remove(i);
                if !mine.is_empty() && mine.iter().any(|q| (at[0] - q.0[0]).hypot(at[1] - q.0[1]) < need * 3.0) {
                    break;
                }
                if solid(m, s.a, s.d, at, need, deep + WALL) {
                    mine.push((at, k));
                }
            }
            if !mine.is_empty() {
                break;
            }
        }
        plain += usize::from(mine.is_empty());
        out.extend(mine);
    }
    (out, plain)
}

/// Whether nothing of the surface comes near a pin, on either side of the cut.
fn solid(m: &Mesh, a: usize, d: f32, at: P2, r: f64, deep: f32) -> bool {
    let (u, w) = across(a);
    let (lo, hi) = (d - deep, d + deep);
    !m.t.iter().any(|t| {
        let tri = m.tri(t);
        let out = |i: usize, lo: f32, hi: f32| tri.iter().all(|p| p[i] < lo) || tri.iter().all(|p| p[i] > hi);
        if out(a, lo, hi) || out(u, (at[0] - r) as f32, (at[0] + r) as f32) || out(w, (at[1] - r) as f32, (at[1] + r) as f32) {
            return false;
        }
        // Only the piece of the triangle that is level with the pin counts.
        let mut shape = tri.to_vec();
        for (level, up) in [(lo, true), (hi, false)] {
            let keep = |p: V3| if up { p[a] >= level } else { p[a] <= level };
            let old = std::mem::take(&mut shape);
            for i in 0..old.len() {
                let (p, q) = (old[i], old[(i + 1) % old.len()]);
                if keep(p) {
                    shape.push(p);
                }
                if keep(p) != keep(q) {
                    shape.push(meet(p, q, a, level));
                }
            }
        }
        let flat: Vec<P2> = shape.iter().map(|p| [p[u] as f64, p[w] as f64]).collect();
        !flat.is_empty() && (winding(ring(&flat), at) != 0 || ring(&flat).any(|e| gap(at, e) < r))
    })
}

/// A loose pin lying on one of its eight sides, for a hole of this size on either side of a cut.
fn pin((r, deep): (f32, f32)) -> Piece {
    let (r, half) = (r - LOOSE, deep - 0.4);
    let c: Vec<[f32; 2]> = (0..8).map(|i| ((i as f32 + 0.5) * std::f32::consts::FRAC_PI_4).sin_cos()).map(|(s, c)| [c * r, s * r]).collect();
    let at = |i: usize, x: f32| [x, c[i % 8][0], c[i % 8][1]];
    let mut t = vec![];
    for i in 0..8 {
        t.extend([[at(i, -half), at(i + 1, -half), at(i + 1, half)], [at(i, -half), at(i + 1, half), at(i, half)]]);
        if (1..7).contains(&i) {
            t.extend([[at(0, half), at(i, half), at(i + 1, half)], [at(0, -half), at(i + 1, -half), at(i, -half)]]);
        }
    }
    Piece { m: Mesh::from_soup(&t), ..Default::default() }
}

/// Bits that no longer hang together after the cuts are parts of their own, like the four legs of a table.
fn separate(p: Piece) -> Vec<Piece> {
    let shells = p.m.shells();
    let mut boxes: Vec<(V3, V3)> = vec![];
    for (t, s) in p.m.t.iter().zip(&shells) {
        if boxes.len() <= *s as usize {
            boxes.resize(*s as usize + 1, ([f32::MAX; 3], [f32::MIN; 3]));
        }
        let b = &mut boxes[*s as usize];
        for q in p.m.tri(t) {
            for i in 0..3 {
                b.0[i] = b.0[i].min(q[i]);
                b.1[i] = b.1[i].max(q[i]);
            }
        }
    }
    // Shells whose boxes meet stay together: one may be the hollow inside another, or lean on it.
    let mut group: Vec<usize> = (0..boxes.len()).collect();
    if boxes.len() > 2000 {
        return vec![p];
    }
    loop {
        let mut grew = false;
        for i in 0..boxes.len() {
            for j in 0..i {
                let near = (0..3).all(|c| boxes[i].0[c] <= boxes[j].1[c] + 0.05 && boxes[j].0[c] <= boxes[i].1[c] + 0.05);
                if group[i] != group[j] && near {
                    let (a, b) = (group[i].min(group[j]), group[i].max(group[j]));
                    group.iter_mut().filter(|g| **g == b).for_each(|g| *g = a);
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }
    let mut out: BTreeMap<usize, Loose> = BTreeMap::new();
    for (i, (t, s)) in p.m.t.iter().zip(&shells).enumerate() {
        out.entry(group[*s as usize]).or_default().push((p.m.tri(t), p.codes.get(&(i as u32)).cloned()));
    }
    // Dust from a cut along a face is not a part.
    out.into_values().map(|l| p.like(Piece::weld(l))).filter(|p| p.m.volume().0.abs() > 2.0).collect()
}

/// Lays a part on its best flat side when it would rest on an edge or stand like a pole. Cuts always leave one.
fn stand(p: &mut Piece, room: V3) {
    // New x, y and z as an axis and a direction. What goes down is the low end of the new z.
    const WAYS: [[(usize, f32); 3]; 6] = [
        [(0, 1.0), (1, 1.0), (2, 1.0)],
        [(0, 1.0), (1, -1.0), (2, -1.0)],
        [(2, -1.0), (1, 1.0), (0, 1.0)],
        [(2, 1.0), (1, 1.0), (0, -1.0)],
        [(2, 1.0), (0, 1.0), (1, 1.0)],
        [(0, 1.0), (2, 1.0), (1, -1.0)],
    ];
    let (lo, hi) = p.m.bounds();
    let size = p.m.size();
    // Flat area it would rest on, and whether it stands well on it.
    let rest = |w: &[(usize, f32); 3]| {
        let (a, dir) = w[2];
        let floor = if dir > 0.0 { lo[a] } else { hi[a] };
        let (mut area, mut l, mut h) = (0.0, [f32::MAX; 2], [f32::MIN; 2]);
        for t in &p.m.t {
            let tri = p.m.tri(t);
            if tri.iter().all(|q| (q[a] - floor).abs() < 0.08) && p.m.normal(t)[a] * dir < -0.9 {
                area += p.m.area(t);
                for q in tri {
                    for i in 0..2 {
                        l[i] = l[i].min(q[w[i].0]);
                        h[i] = h[i].max(q[w[i].0]);
                    }
                }
            }
        }
        let [x, y, z] = w.map(|w| size[w.0]);
        let fits = z <= room[2] && (x <= room[0] && y <= room[1] || y <= room[0] && x <= room[1]);
        (area, fits && area >= (x * y * 0.02).clamp(12.0, 150.0) && z < 8.0 * (h[0] - l[0]).min(h[1] - l[1]), fits)
    };
    let all = WAYS.map(|w| rest(&w));
    if all[0].1 {
        return;
    }
    let best = (0..6).filter(|i| all[*i].2).max_by(|a, b| (all[*a].1, all[*a].0).partial_cmp(&(all[*b].1, all[*b].0)).unwrap()).unwrap_or(0);
    let turn = WAYS[best].map(|(a, dir)| { let mut row = [0.0; 3]; row[a] = dir; row });
    p.shift(&turn, [0.0; 3]);
}

/// Puts parts on plates: each into the lowest free corner of the first plate that has one. Pins have no number.
fn lay_out(items: Vec<(Piece, Option<u32>)>, room: V3) -> Result<Vec<Plate>> {
    let mut plates: Vec<(Plate, Vec<[f32; 4]>)> = vec![];
    for (mut p, item) in items {
        let spot = |taken: &[[f32; 4]], w: f32, d: f32| {
            let xs = std::iter::once(0.0).chain(taken.iter().map(|t| t[0] + t[2] + GAP));
            let ys: Vec<f32> = std::iter::once(0.0).chain(taken.iter().map(|t| t[1] + t[3] + GAP)).collect();
            xs.flat_map(|x| ys.iter().map(move |y| (x, *y)))
                .filter(|(x, y)| x + w <= room[0] + 0.01 && y + d <= room[1] + 0.01 && !taken.iter().any(|t| x - GAP < t[0] + t[2] - 0.01 && t[0] - GAP < x + w - 0.01 && y - GAP < t[1] + t[3] - 0.01 && t[1] - GAP < y + d - 0.01))
                .min_by(|a, b| (a.1, a.0).partial_cmp(&(b.1, b.0)).unwrap())
        };
        let s = p.m.size();
        if plates.is_empty() {
            plates.push(Default::default());
        }
        let find = |taken: &[[f32; 4]]| spot(taken, s[0], s[1]).map(|x| (x, false)).or_else(|| spot(taken, s[1], s[0]).map(|x| (x, true)));
        let (at, ((x, y), turned)) = match plates.iter().enumerate().find_map(|(i, q)| Some((i, find(&q.1)?))) {
            Some(x) => x,
            None => {
                // One that needs the space for the brim as well gets the plate for itself.
                let x = find(&[]).unwrap_or(((0.0, 0.0), false));
                if !plates[plates.len() - 1].1.is_empty() {
                    plates.push(Default::default());
                }
                (plates.len() - 1, x)
            }
        };
        if turned {
            p.turn(90.0);
        }
        p.settle();
        let s = p.m.size();
        for v in &mut p.m.v {
            (v[0], v[1]) = (v[0] + x + s[0] / 2.0, v[1] + y + s[1] / 2.0);
        }
        let (plate, taken) = &mut plates[at];
        let first = plate.soup.len() as u32;
        plate.soup.extend(p.m.t.iter().map(|t| p.m.tri(t)));
        plate.codes.extend(p.codes.into_iter().map(|(i, c)| (first + i, c)));
        taken.push([x, y, s[0], s[1]]);
        if let Some(i) = item {
            plate.parts.push(p.m);
            plate.items.push(i);
        }
    }
    Ok(plates.into_iter().map(|p| p.0).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{checks::{failed, mesh_checks}, mesh::shapes::cuboid};

    const BED: V3 = [264.0, 264.0, 270.0];
    const ROOM: V3 = [252.0, 252.0, 269.5];
    fn one(soup: &[[V3; 3]], codes: &BTreeMap<u32, String>) -> Result<Cut> {
        split(vec![Whole { soup: soup.to_vec(), codes: codes.clone(), ..Default::default() }], BED, false)
    }
    fn volume(c: &Cut) -> f64 {
        c.plates.iter().map(|p| Mesh::from_soup(&p.soup).volume().0).sum()
    }
    fn sound(c: &Cut) {
        for p in &c.plates {
            for m in &p.parts {
                let list = mesh_checks(m);
                assert!(!failed(&list), "{list:?}");
                let s = m.size();
                assert!(s[2] <= ROOM[2] + 0.01 && s[0] <= ROOM[0] + 0.01 && s[1] <= ROOM[1] + 0.01, "{s:?}");
                assert!(m.bounds().0[2].abs() < 0.001, "stands on the plate");
            }
        }
    }
    fn pin_volume((r, deep): (f32, f32), hole: bool) -> f64 {
        let (n, r, h) = if hole { (24.0, r as f64, deep as f64 * 2.0) } else { (8.0, (r - LOOSE) as f64, (deep - 0.4) as f64 * 2.0) };
        n / 2.0 * r * r * (std::f64::consts::TAU / n).sin() * h
    }

    #[test]
    fn a_big_box_becomes_parts_that_fit_and_nothing_is_lost() {
        let c = one(&cuboid([0.; 3], [600., 300., 40.]), &Default::default()).unwrap();
        assert_eq!((c.parts, c.plain), (6, 0));
        // Two cuts across one way and one the other: seven faces between parts, each with pins.
        assert!(c.pins >= 14, "{}", c.pins);
        sound(&c);
        let want = 600. * 300. * 40. - c.pins as f64 * (pin_volume(HOLES[0], true) - pin_volume(HOLES[0], false));
        assert!((volume(&c) - want).abs() < want * 1e-4, "{} {want}", volume(&c));
    }

    #[test]
    fn a_long_thin_one_is_only_turned() {
        let c = one(&cuboid([0.; 3], [330., 12., 8.]), &Default::default()).unwrap();
        assert_eq!((c.parts, c.pins, c.plates.len()), (1, 0, 1));
        sound(&c);
    }

    #[test]
    fn hollow_thin_things_are_cut_without_pins() {
        // A square tube with 1.6 mm walls, 500 mm tall: a hole in the cut, and no room for pins.
        let mut t = cuboid([0.; 3], [80., 80., 500.]);
        t.extend(cuboid([1.6, 1.6, 1.6], [78.4, 78.4, 498.4]).into_iter().map(|[a, b, c]| [a, c, b]));
        let c = one(&t, &Default::default()).unwrap();
        assert_eq!((c.parts, c.pins, c.plain, c.plates.len()), (2, 0, 1, 1));
        sound(&c);
        let want = 80. * 80. * 500. - 76.8 * 76.8 * 496.8;
        assert!((volume(&c) - want).abs() < want * 1e-3, "{} {want}", volume(&c));
    }

    #[test]
    fn legs_come_apart_and_lie_next_to_each_other() {
        // A table: a top on four legs, 400 mm tall. The cut goes through the legs only.
        let top = [[0., 0., 380.], [240., 240., 400.]];
        let mut t = cuboid(top[0], top[1]);
        for (x, y) in [(5., 5.), (205., 5.), (5., 205.), (205., 205.)] {
            t.extend(cuboid([x, y, 0.], [x + 30., y + 30., 380.5]));
        }
        let c = one(&t, &Default::default()).unwrap();
        assert_eq!((c.parts, c.pins, c.plain), (5, 8, 0));
        assert_eq!(c.plates.len(), 2);
    }

    #[test]
    fn a_pole_is_printed_lying_down() {
        let c = one(&cuboid([0.; 3], [9., 9., 600.]), &Default::default()).unwrap();
        assert_eq!((c.parts, c.plates.len()), (3, 1));
        assert!(c.plates[0].parts.iter().all(|m| m.size()[2] < 9.1), "lying down");
        sound(&c);
    }

    #[test]
    fn paint_stays_where_it_was() {
        let b = cuboid([0.; 3], [400., 100., 20.]);
        // The whole top, and one corner of a triangle at the bottom.
        let top: BTreeMap<u32, String> = (0..12u32).filter(|i| b[*i as usize].iter().all(|p| p[2] > 19.)).map(|i| (i, "8".to_string())).collect();
        let c = one(&b, &top).unwrap();
        let mut painted = 0.0;
        for p in &c.plates {
            let m = Mesh { v: p.soup.iter().flatten().copied().collect(), t: (0..p.soup.len() as u32).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect() };
            for i in p.codes.keys() {
                assert!((m.tri(&m.t[*i as usize])[0][2] - 20.).abs() < 0.01);
                painted += m.area(&m.t[*i as usize]);
            }
        }
        assert!((painted - 40_000.).abs() < 10., "{painted}");
    }

    #[test]
    fn refuses_what_nobody_would_print() {
        assert!(one(&cuboid([0.; 3], [5000., 5000., 5000.]), &Default::default()).is_err());
    }

    #[test]
    fn every_piece_knows_its_place_and_its_name() {
        let b = cuboid([-300., -150., 0.], [300., 150., 40.]);
        let c = one(&b, &Default::default()).unwrap();
        let names: Vec<&str> = c.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names.len(), 6);
        for (name, at) in [("Front left", [-1., -1.]), ("Front middle", [0., -1.]), ("Back right", [1., 1.])] {
            let i = c.items.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("{names:?}"));
            let (lo, hi) = Mesh::from_soup(&i.soup).bounds();
            for a in 0..2 {
                let mid = (lo[a] + hi[a]) / 2.0;
                assert!((mid / [200., 75.][a] - at[a]).abs() < 0.2, "{name} {mid}");
            }
        }
        // Back where they came from, they are the model again.
        let all: Vec<_> = c.items.iter().flat_map(|i| i.soup.clone()).collect();
        let (lo, hi) = Mesh::from_soup(&all).bounds();
        assert!((0..3).all(|i| (lo[i] - [-300., -150., 0.][i]).abs() < 0.01 && (hi[i] - [300., 150., 40.][i]).abs() < 0.01), "{lo:?} {hi:?}");
        // Two rows of three, then one row onto the other.
        assert_eq!(c.steps.iter().map(|s| s.moves.len()).collect::<Vec<_>>(), [1, 1, 1, 1, 1, 1, 3]);
        assert!(c.steps[6].into[1] < -0.99 && c.steps[1].into[0] < -0.99, "{:?}", c.steps);
        // Every part is on a plate exactly once.
        let mut on: Vec<u32> = c.plates.iter().flat_map(|p| p.items.clone()).collect();
        on.sort();
        assert_eq!(on, (0..6).collect::<Vec<_>>());
    }

    #[test]
    fn a_build_lies_on_its_best_sides_and_is_sorted_by_colour() {
        let solid = |lo: V3, hi: V3, colour: usize| {
            let soup = cuboid(lo, hi);
            (soup.clone(), if colour > 0 { (0..soup.len() as u32).map(|i| (i, paint::solid(colour))).collect() } else { BTreeMap::new() })
        };
        let whole = |name: &str, (soup, codes), down, into| Whole { name: name.into(), soup, codes, down, into, how: "Push".into() };
        let list = || vec![
            whole("Base", solid([0.; 3], [80., 60., 10.], 0), None, [0.; 3]),
            whole("Arm", solid([10., 10., 10.], [20., 20., 150.], 2), Some([-1., 0., 0.]), [0., 0., -1.]),
            whole("Knob", solid([10., 10., 150.], [30., 30., 160.], 0), Some([0., 0., 1.]), [0., 0., -1.]),
        ];
        let c = split(list(), BED, false).unwrap();
        assert_eq!(c.plates.iter().map(|p| (p.items.clone(), p.ink)).collect::<Vec<_>>(), [(vec![0, 2], Some(0)), (vec![1], Some(2))]);
        assert_eq!(c.plates[1].parts[0].size().map(f32::round), [10., 140., 10.]);
        sound(&c);
        let (lo, hi) = Mesh::from_soup(&c.items[1].soup).bounds();
        assert!(lo == [10., 10., 10.] && hi == [20., 20., 150.], "{lo:?} {hi:?}");
        assert_eq!(c.steps.iter().map(|s| (s.moves.clone(), s.into[2])).collect::<Vec<_>>(), [(vec![0], 0.), (vec![1], -1.), (vec![2], -1.)]);
        assert_eq!(split(list(), BED, true).unwrap().plates.len(), 3);
    }
}
