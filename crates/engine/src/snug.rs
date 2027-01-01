//! Does a case really fit its phone? Puts the exact shape of the device into the finished model and measures the room
//! around it on every side, the way a person would with a feeler gauge.

use crate::{
    bvh::{scatter, Bvh},
    checks::{check, place, Check, Level},
    devices::Shape,
    mesh::*,
    model::{DimItem, Fitted},
};

/// Rays start this deep inside the device, so that plastic reaching into it is measured too.
const DEEP: f32 = 1.5;
/// More room than this is an opening, not a loose fit.
const OPEN: f32 = 1.3;
/// Apple's real USB-C / charging connector shroud envelope (width × height in mm).
pub const PLUG_SHROUD: (f32, f32) = (12.4, 6.5);
/// Minimum structural wall thickness before flagging as fragile.
const MIN_WALL_MM: f32 = 1.2;
/// Below this wall thickness the case will fail structurally.
const FAIL_WALL_MM: f32 = 0.8;
/// Left-vs-right or top-vs-bottom clearance difference that warns or fails (catches asymmetric shifts).
const ASYM_WARN_MM: f32 = 0.20;
const ASYM_FAIL_MM: f32 = 0.35;

fn r3(x: f32) -> f32 {
    (x * 1000.0).round() / 1000.0 + 0.0
}

fn mm(x: f32) -> String {
    format!("{:.2}", (x * 100.0).round() / 100.0 + 0.0)
}

fn middle(mut v: Vec<f32>) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied()
}

fn dim(label: impl Into<String>, measured_mm: Option<f32>, target: impl Into<String>, status: &str, detail: impl Into<String>) -> DimItem {
    DimItem {
        label: label.into(),
        measured_mm: measured_mm.map(r3),
        target: target.into(),
        status: status.into(),
        detail: detail.into(),
    }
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
    let [w, h, t] = s.size;
    let outer = m.size();
    let mut found = Fitted {
        name: s.name.clone(),
        case,
        outer_mm: Some(outer.map(r3)),
        target_mm: Some(s.size.map(r3)),
        ..Default::default()
    };
    let (lo, hi) = guest.bounds();
    let look = Look { m, bvh: Bvh::new(m), zero: [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, lo[2]] };

    // Anything in the place of the device, wherever it is. A soft case may press on it a little.
    let press = if case && soft { 0.45 } else { 0.12 };
    let points = scatter(guest, 6000, |_| true);
    let hit: Vec<V3> = points.iter().map(|(p, n)| [0, 1, 2].map(|i| p[i] - n[i] * press)).filter(|p| look.bvh.inside(m, *p)).collect();
    let title = format!("Fits the {}", s.name);
    let (a, b) = m.bounds();
    let clash = (hit.len() > 12).then(|| {
        check(&title, Level::Fail, format!("The {} and the model are in the same place, {}. Its place must stay empty", s.name, place(&hit, a, b)))
    });
    if !case {
        let ok = clash.is_none();
        found.score_pct = Some(if ok { 100 } else { 0 });
        found.verdict = Some(if ok { "pass" } else { "fail" }.into());
        found.dims.push(dim(
            format!("{} clearance", s.name),
            None,
            "no collision",
            if ok { "ok" } else { "fail" },
            if ok { "Device sits cleanly with no interference".into() } else { format!("Interference detected {}", place(&hit, a, b)) },
        ));
        return (vec![clash.unwrap_or_else(|| check(&title, Level::Ok, "Nothing is in its way"))], found);
    }

    let mut out = vec![];
    let mut dims: Vec<DimItem> = vec![];

    let (hw, hh, bend_at) = (w / 2.0, h / 2.0, s.corner[0] + 2.0);
    let mid = t / 2.0;
    let side = |f: &dyn Fn(f32) -> (V3, V3), half: f32| {
        let list: Vec<f32> = steps(-half + bend_at, half - bend_at, 80).filter_map(|u| { let (p, d) = f(u); look.gap(p, d) }).collect();
        // Openings leave gaps in the row. A side with hardly any wall does not hold anything.
        if list.len() < 6 { None } else { middle(list) }
    };
    let left = side(&|y| ([-hw, y, mid], [-1., 0., 0.]), hh);
    let right = side(&|y| ([hw, y, mid], [1., 0., 0.]), hh);
    let top = side(&|x| ([x, hh, mid], [0., 1., 0.]), hw);
    let bottom = side(&|x| ([x, -hh, mid], [0., -1., 0.]), hw);
    let both = |a: Option<f32>, b: Option<f32>| Some((a? + b?) / 2.0);
    found.sides = both(left, right);
    found.ends = both(top, bottom);

    // Measure all 4 corners individually.
    let corner_defs = [("Corner NE", (1.0f32, 1.0f32)), ("Corner NW", (-1.0, 1.0)), ("Corner SW", (-1.0, -1.0)), ("Corner SE", (1.0, -1.0))];
    let mut corner_vals: Vec<(&'static str, Option<f32>)> = Vec::with_capacity(4);
    for (label, (cx, cy)) in corner_defs {
        let one: Vec<f32> = steps(20.0, 70.0, 15)
            .filter_map(|ang| {
                let (p, n) = bend(s, ang);
                look.gap([p[0] * cx, p[1] * cy, mid], [n[0] * cx, n[1] * cy, 0.])
            })
            .collect();
        corner_vals.push((label, middle(one)));
    }
    found.corners = corner_vals.iter().filter_map(|(_, v)| *v).reduce(|a, b| if (a - 0.1f32).abs() > (b - 0.1).abs() { a } else { b });

    // Around the edge of the screen, just inside the outline.
    let around = |inset: f32| -> Vec<V3> {
        let (x, y) = (hw - inset, hh - inset);
        steps(-hh + bend_at, hh - bend_at, 30)
            .flat_map(|v| [[x, v, 0.], [-x, v, 0.]])
            .chain(steps(-hw + bend_at, hw - bend_at, 16).flat_map(|u| [[u, y, 0.], [u, -y, 0.]]))
            .collect()
    };
    let own = Bvh::new(guest);
    let over = |p: V3| -> Option<f32> {
        let o = look.at([p[0], p[1], mid]);
        let far = look.bvh.hit(m, o, [0., 0., 1.], t + 6.0)?;
        Some(far - own.hit(guest, o, [0., 0., 1.], t)?)
    };
    let reach = (1..45)
        .map(|i| i as f32 * 0.1)
        .take_while(|i| {
            let p = around(*i);
            p.iter().filter(|p| over(**p).is_some()).count() * 2 > p.len()
        })
        .last()
        .unwrap_or(0.0);
    found.rim = r3(reach);

    // The edge of the glass is round, so the rim comes closest somewhere along its width: that is where the phone stops.
    let lid = (1..=((reach * 10.0) as usize).max(2)).filter_map(|i| middle(around(i as f32 * 0.1).into_iter().filter_map(over).collect())).reduce(f32::min);
    let floor = middle(
        steps(-hh + 8.0, hh - 8.0, 24)
            .flat_map(|y| steps(-hw + 6.0, hw - 6.0, 12).map(move |x| [x, y, 0.]))
            .filter_map(|p| look.gap(p, [0., 0., -1.]))
            .collect(),
    );
    // A rim without a back, for trying the fit, has nothing underneath.
    found.thick = lid.map(|l| r3(l + floor.unwrap_or(0.0)));
    let raised = m.bounds().1[2] - look.zero[2] - t;
    found.screen_raised_mm = Some(r3(raised));

    // Inner cavity W × H × T derived directly from individual wall & depth measurements.
    let inner_w = left.zip(right).map(|(l, r)| w + l + r);
    let inner_h = top.zip(bottom).map(|(tp, bt)| h + tp + bt);
    let inner_t = found.thick.map(|tk| t + tk);
    if let (Some(iw), Some(ih), Some(it)) = (inner_w, inner_h, inner_t) {
        found.inner_mm = Some([r3(iw), r3(ih), r3(it)]);
    }

    // Back wall thickness & side wall thickness.
    let back_wall = {
        let mut samples = vec![];
        for y in steps(-hh + 10.0, hh - 10.0, 16) {
            for x in steps(-hw + 10.0, hw - 10.0, 10) {
                if let Some(c) = &s.camera {
                    if (x - c.x).abs() < c.w / 2.0 + 3.0 && (y - c.y).abs() < c.h / 2.0 + 3.0 {
                        continue;
                    }
                }
                let o = look.at([x, y, 1.0]);
                if let Some(&(from, to)) = look.bvh.spans(m, o, [0., 0., -1.], 12.0).first() {
                    if from < 2.5 && to > from {
                        samples.push(to - from);
                    }
                }
            }
        }
        middle(samples)
    };
    found.camera_lip_mm = back_wall.map(r3);

    let side_wall = {
        let mut samples = vec![];
        for (side_name, e) in [("left", -1.0f32), ("right", 1.0f32)] {
            for y in steps(-hh + bend_at, hh - bend_at, 40) {
                let near_btn = s.buttons.iter().any(|b| b.side == side_name && (y - b.y).abs() < b.length / 2.0 + 6.0);
                if near_btn {
                    continue;
                }
                let o = look.at([e * (hw - 1.5), y, mid]);
                if let Some(&(from, to)) = look.bvh.spans(m, o, [e, 0., 0.], 12.0).first() {
                    if from < 3.5 && to > from {
                        samples.push(to - from);
                    }
                }
            }
        }
        middle(samples)
    };

    // ---- Fit verdict & individual clearance DimItems
    // Less room than `least` can't go in, more than `most` is loose. Between good and bad it is a note.
    let (least, tight, loose, most) = if soft { (-0.30, -0.15, 0.27, 0.45) } else { (0.02, 0.10, 0.38, 0.60) };
    let range_str = format!("{}..{} mm ({plastic})", mm(tight), mm(loose));
    let classify_gap = |v: f32| -> (&'static str, String) {
        if v < least {
            ("fail", format!("Too tight by {} mm (measured {} mm; min {} mm)", mm(tight - v), mm(v), mm(least)))
        } else if v > most {
            ("fail", format!("Too loose by {} mm (measured {} mm; max {} mm)", mm(v - loose), mm(v), mm(most)))
        } else if v < tight {
            ("warn", format!("Slightly tight ({} mm)", mm(v)))
        } else if v > loose {
            ("warn", format!("Slightly loose ({} mm)", mm(v)))
        } else {
            ("ok", format!("Exact fit clearance ({} mm)", mm(v)))
        }
    };

    let walls: [(&str, Option<f32>); 4] = [
        ("Left wall", left),
        ("Right wall", right),
        ("Top end", top),
        ("Bottom end", bottom),
    ];
    for (label, val) in walls {
        match val {
            Some(v) => {
                let (st, detail) = classify_gap(v);
                dims.push(dim(format!("{label} clearance"), Some(v), &range_str, st, detail));
            }
            None => dims.push(dim(format!("{label} clearance"), None, &range_str, "fail", format!("No {label} found to hold the phone"))),
        }
    }

    // X/Y centring (asymmetry check): catches shifted shells whose L+R average would otherwise look fine.
    let dx_diff = left.zip(right).map(|(l, r)| (r - l).abs());
    let dy_diff = top.zip(bottom).map(|(tp, bt)| (tp - bt).abs());
    let dx_shift = left.zip(right).map(|(l, r)| (r - l) / 2.0);
    let dy_shift = top.zip(bottom).map(|(tp, bt)| (tp - bt) / 2.0);
    let max_asym = match (dx_diff, dy_diff) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    };
    let asym_fail = max_asym.is_some_and(|d| d > ASYM_FAIL_MM);
    let asym_warn = !asym_fail && max_asym.is_some_and(|d| d > ASYM_WARN_MM);
    if let Some(d) = max_asym {
        let sx = dx_shift.unwrap_or(0.0);
        let sy = dy_shift.unwrap_or(0.0);
        let st = if asym_fail { "fail" } else if asym_warn { "warn" } else { "ok" };
        let detail = if asym_fail {
            format!(
                "Off-centre asymmetry: L/R diff {} mm (shift {:+.2} mm X), T/B diff {} mm (shift {:+.2} mm Y)",
                mm(dx_diff.unwrap_or(0.0)),
                sx,
                mm(dy_diff.unwrap_or(0.0)),
                sy
            )
        } else if asym_warn {
            format!("Slightly off-centre: L/R diff {} mm, T/B diff {} mm", mm(dx_diff.unwrap_or(0.0)), mm(dy_diff.unwrap_or(0.0)))
        } else {
            format!("Centred within {} mm (X {:+.2}, Y {:+.2} mm)", mm(d / 2.0), sx, sy)
        };
        dims.push(dim("X/Y centring", Some(d / 2.0), format!("<= {:.2} mm", ASYM_FAIL_MM / 2.0), st, detail));
    }

    // Individual corner clearances (all 4 corners).
    for &(label, val) in &corner_vals {
        match val {
            Some(v) => {
                let (st, detail) = classify_gap(v);
                dims.push(dim(label, Some(v), &range_str, st, detail));
            }
            None => dims.push(dim(label, None, &range_str, "fail", format!("{label} wall is missing"))),
        }
    }

    // Depth / thickness clearance (Z).
    let (depth_min, depth_max) = if soft { (-0.40, 0.40) } else { (0.00, 0.70) };
    let depth = found.thick.unwrap_or(0.0);
    let depth_bad = found.thick.is_none() || depth > depth_max || depth < depth_min;
    dims.push(match found.thick {
        Some(dk) if !depth_bad => dim(
            "Thickness clearance (Z)",
            Some(dk),
            format!("{}..{} mm ({plastic})", mm(depth_min), mm(depth_max)),
            "ok",
            format!("{} mm between back and rim", mm(dk)),
        ),
        Some(dk) => dim(
            "Thickness clearance (Z)",
            Some(dk),
            format!("{}..{} mm ({plastic})", mm(depth_min), mm(depth_max)),
            "fail",
            format!("{} mm between back and rim (expected {})", mm(dk), if soft { "about 0.00 mm" } else { "about 0.25 mm" }),
        ),
        None => dim("Thickness clearance (Z)", None, format!("{}..{} mm", mm(depth_min), mm(depth_max)), "fail", "No rim above screen to measure cavity depth"),
    });

    // Inner cavity W × H × T vs exact device dimensions.
    let cavity_status = |a: Option<f32>, b: Option<f32>| match (a, b) {
        (Some(x), Some(y)) => {
            if x < least || y < least || x > most || y > most {
                "fail"
            } else if x < tight || y < tight || x > loose || y > loose {
                "warn"
            } else {
                "ok"
            }
        }
        _ => "fail",
    };
    dims.push(dim(
        "Inner width (W)",
        inner_w,
        format!("{w:.2} mm (+clearance)"),
        cavity_status(left, right),
        inner_w.map_or_else(|| "Missing side wall".into(), |iw| format!("{iw:.2} mm vs device {w:.2} mm (delta {:+.2} mm)", iw - w)),
    ));
    dims.push(dim(
        "Inner height (H)",
        inner_h,
        format!("{h:.2} mm (+clearance)"),
        cavity_status(top, bottom),
        inner_h.map_or_else(|| "Missing end wall".into(), |ih| format!("{ih:.2} mm vs device {h:.2} mm (delta {:+.2} mm)", ih - h)),
    ));
    dims.push(dim(
        "Inner thickness (T)",
        inner_t,
        format!("{t:.2} mm (+clearance)"),
        if depth_bad { "fail" } else { "ok" },
        inner_t.map_or_else(|| "Missing rim/floor".into(), |it| format!("{it:.2} mm vs device {t:.2} mm (delta {:+.2} mm)", it - t)),
    ));

    // Aggregate per-side/end/corner measurements for the top-level "Fits" Check.
    let indiv: Vec<(&str, f32)> = walls
        .into_iter()
        .chain(corner_vals.iter().copied())
        .filter_map(|(n, v)| Some((n, v?)))
        .collect();
    let words = |l: &[(&str, f32)]| l.iter().map(|(n, v)| format!("{} mm at {n}", mm(*v))).collect::<Vec<_>>().join(", ");
    let pick = |f: &dyn Fn(f32) -> bool| indiv.iter().filter(|x| f(x.1)).cloned().collect::<Vec<_>>();
    {
        let (bad_tight, bad_loose, bit_tight, bit_loose) = (pick(&|v| v < least), pick(&|v| v > most), pick(&|v| v < tight), pick(&|v| v > loose));
        let missing_wall = left.is_none() || right.is_none() || top.is_none() || bottom.is_none();
        out.push(if !bad_tight.is_empty() {
            check(&title, Level::Fail, format!("Too tight: {}. It has to be between {} and {} mm", words(&bad_tight), mm(tight), mm(loose)))
        } else if missing_wall {
            check(&title, Level::Fail, "The walls do not go around the phone, so nothing holds it. Use case(...)")
        } else if !bad_loose.is_empty() {
            check(&title, Level::Fail, format!("Too loose, with air around the phone: {}. It has to be between {} and {} mm", words(&bad_loose), mm(tight), mm(loose)))
        } else if asym_fail {
            check(
                &title,
                Level::Fail,
                format!(
                    "Asymmetric off-centre fit: left {} mm vs right {} mm (X shift {:+.2} mm), top {} mm vs bottom {} mm (Y shift {:+.2} mm)",
                    mm(left.unwrap_or(0.0)),
                    mm(right.unwrap_or(0.0)),
                    dx_shift.unwrap_or(0.0),
                    mm(top.unwrap_or(0.0)),
                    mm(bottom.unwrap_or(0.0)),
                    dy_shift.unwrap_or(0.0)
                ),
            )
        } else if depth_bad {
            let prefix = if depth < depth_min { "Too tight: the" } else { "Too loose: the" };
            check(
                &title,
                Level::Fail,
                format!("{prefix} phone has {} mm of room between the back and the rim. It has to be {}", mm(depth), if soft { "about 0" } else { "about 0.25" }),
            )
        } else if let Some(c) = clash.clone() {
            c
        } else if !bit_tight.is_empty() || !bit_loose.is_empty() || asym_warn {
            if asym_warn {
                check(
                    &title,
                    Level::Warn,
                    format!(
                        "Slightly off-centre: left {} mm vs right {} mm, top {} mm vs bottom {} mm",
                        mm(left.unwrap_or(0.0)),
                        mm(right.unwrap_or(0.0)),
                        mm(top.unwrap_or(0.0)),
                        mm(bottom.unwrap_or(0.0))
                    ),
                )
            } else {
                let (l, how) = if bit_tight.is_empty() { (bit_loose, "a little loose") } else { (bit_tight, "a little tight") };
                check(&title, Level::Warn, format!("It is {how}: {}", words(&l)))
            }
        } else {
            let summary: Vec<(&str, f32)> = [("sides", found.sides), ("top and bottom", found.ends), ("corners", found.corners)]
                .into_iter()
                .filter_map(|(n, v)| Some((n, v?)))
                .collect();
            check(&title, Level::Ok, format!("Measured room: {}. That is right for {plastic}", words(&summary)))
        });
    }
    if clash.is_some() && !dims.iter().any(|d| d.status == "fail") {
        dims.push(dim("Device body clearance", None, "no collision", "fail", format!("Case intersects {} {}", s.name, place(&hit, a, b))));
    }

    // ---- Wall thickness checks (Back wall & Side wall)
    let mut wall_issues = vec![];
    let mut wall_fail = false;
    match back_wall {
        Some(bw) => {
            let st = if bw < FAIL_WALL_MM {
                wall_fail = true;
                wall_issues.push(format!("back wall is too thin ({} mm)", mm(bw)));
                "fail"
            } else if bw < MIN_WALL_MM {
                wall_issues.push(format!("back wall is fragile ({} mm < 1.20 mm)", mm(bw)));
                "warn"
            } else {
                "ok"
            };
            let detail = match &s.camera {
                Some(c) if c.lens > 0.0 => {
                    if bw >= c.lens {
                        format!("{} mm flat back (recesses full {:.2} mm lenses & {:.2} mm plateau)", mm(bw), c.lens, c.rise)
                    } else {
                        format!("{} mm flat back on z = 0 (camera plateau {:.2} mm, lenses {:.2} mm; prints flat without supports)", mm(bw), c.rise, c.lens)
                    }
                }
                _ => format!("{} mm flat back wall", mm(bw)),
            };
            dims.push(dim("Back wall / camera guard", Some(bw), ">= 1.20 mm (flat z = 0)", st, detail));
        }
        None => {
            dims.push(dim("Back wall / camera guard", None, ">= 1.20 mm (or open test rim)", "ok", "Open back (fit-test rim)"));
        }
    }
    match side_wall {
        Some(sw) => {
            let st = if sw < FAIL_WALL_MM {
                wall_fail = true;
                wall_issues.push(format!("side walls are too thin ({} mm)", mm(sw)));
                "fail"
            } else if sw < MIN_WALL_MM {
                wall_issues.push(format!("side walls are fragile ({} mm < 1.20 mm)", mm(sw)));
                "warn"
            } else {
                "ok"
            };
            dims.push(dim("Side wall thickness", Some(sw), ">= 1.20 mm", st, format!("{} mm solid perimeter wall", mm(sw))));
        }
        None => {
            wall_fail = true;
            wall_issues.push("side wall thickness could not be measured".into());
            dims.push(dim("Side wall thickness", None, ">= 1.20 mm", "fail", "No solid side wall detected"));
        }
    }

    // ---- what has to stay free (Openings)
    let mut shut = vec![];

    // 1. Active screen area
    let edge = s.screen + 0.2;
    let cover = steps(-hh + edge, hh - edge, 60)
        .flat_map(|y| steps(-hw + edge, hw - edge, 30).map(move |x| [x, y, t + 0.05]))
        .filter(|p| within(s, p[0], p[1], edge))
        .any(|p| look.blocked(p, [0., 0., 1.], 30.));
    if cover {
        shut.push("something covers the screen".to_string());
        dims.push(dim("Screen opening", None, format!("clear inside {:.2} mm bezel", s.screen), "fail", "Geometry covers active screen area"));
    } else {
        dims.push(dim("Screen opening", None, format!("clear inside {:.2} mm bezel", s.screen), "ok", "Active screen is completely unobstructed"));
    }

    // 2. Camera cutout obstruction + exact margin measurement
    if let Some(c) = &s.camera {
        let n = steps(-c.w / 2.0 + 1.2, c.w / 2.0 - 1.2, 16)
            .flat_map(|x| steps(-c.h / 2.0 + 1.2, c.h / 2.0 - 1.2, 16).map(move |y| (x, y)))
            .filter(|(x, y)| {
                let (u, v) = ((x.abs() - c.w / 2.0 + c.r).max(0.0), (y.abs() - c.h / 2.0 + c.r).max(0.0));
                u.hypot(v) < c.r.max(1.5) - 0.8 && look.blocked([c.x + x, c.y + y, 0.05], [0., 0., -1.], 30.)
            })
            .count();
        let cam_margin = if n == 0 && back_wall.is_some() {
            let z_probe = -back_wall.unwrap_or(1.6).min(1.6) * 0.35;
            let mut edges = vec![];
            // Measure radial margin along straight spans of -X, +X, -Y, +Y around camera plateau.
            let straight_y = (c.h / 2.0 - c.r - 0.5).max(0.0);
            let ys: Vec<f32> = if straight_y > 0.5 { steps(-straight_y, straight_y, 7).collect() } else { vec![0.0] };
            for dir in [-1.0f32, 1.0f32] {
                let hits: Vec<f32> = ys
                    .iter()
                    .filter_map(|&dy| look.bvh.hit(m, look.at([c.x + dir * (c.w / 2.0 - 1.0), c.y + dy, z_probe]), [dir, 0., 0.], 6.0).map(|d| d - 1.0))
                    .collect();
                if let Some(m_edge) = middle(hits) {
                    edges.push(m_edge);
                }
            }
            let straight_x = (c.w / 2.0 - c.r - 0.5).max(0.0);
            let xs: Vec<f32> = if straight_x > 0.5 { steps(-straight_x, straight_x, 7).collect() } else { vec![0.0] };
            for dir in [-1.0f32, 1.0f32] {
                let hits: Vec<f32> = xs
                    .iter()
                    .filter_map(|&dx| look.bvh.hit(m, look.at([c.x + dx, c.y + dir * (c.h / 2.0 - 1.0), z_probe]), [0., dir, 0.], 6.0).map(|d| d - 1.0))
                    .collect();
                if let Some(m_edge) = middle(hits) {
                    edges.push(m_edge);
                }
            }
            edges.into_iter().reduce(f32::min)
        } else {
            None
        };
        if n > 0 {
            shut.push("something covers the camera".into());
            dims.push(dim(
                "Camera cutout",
                None,
                format!("clear {:.2} × {:.2} mm (+0.20..3.00 mm margin)", c.w, c.h),
                "fail",
                "Case obstructs the camera plateau or lenses",
            ));
        } else if let Some(mg) = cam_margin {
            let (st, detail) = if mg < 0.15 {
                ("warn", format!("Clear of lenses, tight cutout margin ({} mm; plateau {:.2} mm, lenses {:.2} mm)", mm(mg), c.rise, c.lens))
            } else if mg > 3.50 {
                ("warn", format!("Camera cutout margin is oversized ({} mm)", mm(mg)))
            } else {
                ("ok", format!("Clear with {} mm margin around {:.2} × {:.2} mm plateau (rise {:.2} mm, lenses {:.2} mm)", mm(mg), c.w, c.h, c.rise, c.lens))
            };
            dims.push(dim("Camera cutout", Some(mg), "clear (+0.15..3.50 mm margin)", st, detail));
        } else {
            dims.push(dim("Camera cutout", None, format!("clear {:.2} × {:.2} mm", c.w, c.h), "ok", "Camera plateau and lenses are unobstructed"));
        }
    }

    // 3. Charging port (real 12.4 × 6.5 mm Apple shroud clearance!) and speaker/mic holes
    for k in &s.holes {
        let (e, kz) = (if k.end == "top" { 1.0 } else { -1.0 }, k.z.unwrap_or(mid));
        if k.plug {
            let (kw, kh) = PLUG_SHROUD;
            let blocked_n = steps(-kw / 2.0, kw / 2.0, 13)
                .flat_map(|x| steps(-kh / 2.0, kh / 2.0, 7).map(move |dz| (x, dz)))
                .filter(|(x, dz)| look.blocked([k.x + x, e * (hh - 0.5), kz + dz], [0., e, 0.], 12.))
                .count();
            // Measure actual clear port width & height at port centre (0.1 mm resolution).
            let scan_x = |dir: f32| -> f32 {
                (0..120)
                    .map(|i| i as f32 * 0.1)
                    .take_while(|&d| !look.blocked([k.x + dir * d, e * (hh - 0.5), kz], [0., e, 0.], 12.))
                    .last()
                    .unwrap_or(0.0)
            };
            let scan_z = |dir: f32| -> f32 {
                (0..60)
                    .map(|i| i as f32 * 0.1)
                    .take_while(|&d| !look.blocked([k.x, e * (hh - 0.5), kz + dir * d], [0., e, 0.], 12.))
                    .last()
                    .unwrap_or(0.0)
            };
            let open_w = if look.blocked([k.x, e * (hh - 0.5), kz], [0., e, 0.], 12.) { 0.0 } else { scan_x(-1.0) + scan_x(1.0) };
            let open_h = if look.blocked([k.x, e * (hh - 0.5), kz], [0., e, 0.], 12.) { 0.0 } else { scan_z(-1.0) + scan_z(1.0) };
            if blocked_n > 0 {
                shut.push(format!("a charging plug ({kw:.1} × {kh:.1} mm shroud) does not get through"));
                dims.push(dim(
                    &k.name,
                    Some(open_w),
                    format!("clear >= {kw:.1} × {kh:.1} mm"),
                    "fail",
                    format!("Measured opening {open_w:.1} × {open_h:.1} mm blocks a {kw:.1} × {kh:.1} mm charging plug shroud ({blocked_n} of 91 rays blocked)"),
                ));
            } else {
                dims.push(dim(
                    &k.name,
                    Some(open_w),
                    format!("clear >= {kw:.1} × {kh:.1} mm"),
                    "ok",
                    format!("Clear {open_w:.1} × {open_h:.1} mm opening passes {kw:.1} × {kh:.1} mm shroud"),
                ));
            }
        } else {
            let (kw, kh) = (k.w * 0.7, 0.6);
            let n = steps(-kw / 2.0, kw / 2.0, 11)
                .flat_map(|x| steps(-kh / 2.0, kh / 2.0, 5).map(move |dz| (x, dz)))
                .filter(|(x, dz)| look.blocked([k.x + x, e * (hh - 0.5), kz + dz], [0., e, 0.], 12.))
                .count();
            let side_lbl = if k.x < -1.0 {
                "Left speaker/mic holes"
            } else if k.x > 1.0 {
                "Right speaker/mic holes"
            } else {
                &k.name
            };
            if n > 27 {
                shut.push(format!("the {} are covered", k.name));
                dims.push(dim(side_lbl, None, format!("clear {:.1} mm span", k.w), "fail", format!("Covered ({n} of 55 rays blocked)")));
            } else if n > 12 {
                dims.push(dim(side_lbl, None, format!("clear {:.1} mm span", k.w), "warn", format!("Partially clipped ({n} of 55 rays blocked)")));
            } else {
                dims.push(dim(side_lbl, Some(k.w), format!("clear {:.1} mm span", k.w), "ok", "Clear acoustic opening"));
            }
        }
    }

    // 4. Every individual button (Action, Vol+, Vol-, Side, Camera Control, Mute switch)
    for b in &s.buttons {
        let e = if b.side == "right" { 1.0 } else { -1.0 };
        let bz = b.z.unwrap_or(mid);
        let bh = b.h.unwrap_or(3.0);
        let wall = |y: f32| {
            let o = look.at([e * (hw - 0.3), b.y + y, bz]);
            look.bvh.spans(m, o, [e, 0., 0.], 15.).first().map(|(from, to)| (from - 0.3, to - from))
        };
        let scan_open_len = || -> f32 {
            if look.blocked([e * (hw - 0.3), b.y, bz], [e, 0., 0.], 15.) {
                return 0.0;
            }
            let half = |dir: f32| -> f32 {
                (0..300)
                    .map(|i| i as f32 * 0.1)
                    .take_while(|&d| !look.blocked([e * (hw - 0.3), b.y + dir * d, bz], [e, 0., 0.], 15.))
                    .last()
                    .unwrap_or(0.0)
            };
            half(-1.0) + half(1.0)
        };
        let name_lower = b.name.to_lowercase();
        let is_cc = b.open && b.name.eq_ignore_ascii_case("Camera Control");

        if b.open {
            // Must be completely open across the full tactile/capacitive sensor face.
            let blocked_n = steps(-b.length * 0.45, b.length * 0.45, 11)
                .flat_map(|dy| steps(-bh * 0.35, bh * 0.35, 3).map(move |dz| (dy, dz)))
                .filter(|(dy, dz)| look.blocked([e * (hw - 0.3), b.y + dy, bz + dz], [e, 0., 0.], 15.))
                .count();
            let open_len = scan_open_len();
            let want_len = if is_cc { b.length + 6.0 } else { b.length + 2.0 };
            if blocked_n > 0 {
                shut.push(format!("the {name_lower} only works with a finger on it, so it needs an opening"));
                dims.push(dim(
                    &b.name,
                    Some(open_len),
                    format!("open >= {want_len:.1} mm"),
                    "fail",
                    format!("Sensor/switch obstructed ({blocked_n} of 33 rays blocked; open span {open_len:.1} mm)"),
                ));
            } else if is_cc && open_len < b.length + 3.5 {
                dims.push(dim(
                    &b.name,
                    Some(open_len),
                    format!("open >= {want_len:.1} mm"),
                    "warn",
                    format!("Open ({open_len:.1} mm), but tighter than recommended ergonomic thumb recess ({want_len:.1} mm)"),
                ));
            } else {
                dims.push(dim(
                    &b.name,
                    Some(open_len),
                    format!("open >= {want_len:.1} mm"),
                    "ok",
                    format!("Unobstructed {:.1} mm recess (sensor {:.1} mm, +{:.1} mm finger room)", open_len, b.length, (open_len - b.length).max(0.0)),
                ));
            }
        } else {
            // How close it comes to the button itself, and the thinnest place next to it: that is where it bends.
            let near = steps(-b.length * 0.3, b.length * 0.3, 7).filter_map(&wall).map(|w| w.0).reduce(f32::min);
            let thin = steps(-b.length / 2.0 - 2.0, b.length / 2.0 + 2.0, 40).filter_map(&wall).map(|w| w.1).reduce(f32::min).unwrap_or(0.0);
            match near {
                Some(_) if thin > 1.25 || !soft => {
                    shut.push(format!("the {name_lower} can't be pressed through {} mm of plastic", mm(thin)));
                    dims.push(dim(
                        &b.name,
                        Some(thin),
                        if soft { "flex <= 1.25 mm or open".into() } else { format!("open >= {:.1} mm", b.length) },
                        "fail",
                        format!("Blocked by {} mm of {plastic}", mm(thin)),
                    ));
                }
                Some(gap) if gap < b.rise - 0.15 => {
                    shut.push(format!("the case presses on the {name_lower} all the time"));
                    dims.push(dim(
                        &b.name,
                        Some(gap),
                        format!("clearance >= {:.2} mm", b.rise - 0.15),
                        "fail",
                        format!("Inner wall presses button continuously (clearance {} mm vs rise {:.2} mm)", mm(gap), b.rise),
                    ));
                }
                Some(gap) => {
                    dims.push(dim(
                        &b.name,
                        Some(thin),
                        "flex <= 1.25 mm",
                        "ok",
                        format!("Covered tactile flex wall {} mm, button clearance {} mm", mm(thin), mm(gap)),
                    ));
                }
                None => {
                    let open_len = scan_open_len();
                    dims.push(dim(
                        &b.name,
                        Some(open_len),
                        format!("open >= {:.1} mm", b.length),
                        "ok",
                        format!("Open cutout ({open_len:.1} mm wide)"),
                    ));
                }
            }
        }
    }

    out.push(if shut.is_empty() {
        check("Openings", Level::Ok, "Screen, camera, USB-C 12.4 × 6.5 mm shroud, speakers and all buttons are free")
    } else {
        let text = shut.join(", and ");
        check("Openings", Level::Fail, text[..1].to_uppercase() + &text[1..])
    });

    // ---- the edge over the screen (Rim & Raised Bezel)
    let rim_dim_status = if !soft && reach > 0.75 {
        "fail"
    } else if reach > s.screen + 0.1 {
        "fail"
    } else if (!soft && reach < 0.2) || (soft && reach < 0.5) {
        "warn"
    } else {
        "ok"
    };
    dims.push(dim(
        "Screen rim reach",
        Some(reach),
        if soft { format!("0.50..{:.2} mm (TPU)", s.screen) } else { "0.20..0.75 mm (snap-on)".into() },
        rim_dim_status,
        if !soft && reach > 0.75 {
            format!("Rim reaches {reach:.2} mm, too deep for stiff {plastic} to snap over (max 0.75 mm)")
        } else if soft && reach < 0.5 {
            format!("Rim only reaches {reach:.2} mm over screen edge (phone can slip out)")
        } else {
            format!("Holds phone with {reach:.2} mm lip over perimeter (inside {:.2} mm screen bezel)", s.screen)
        },
    ));

    let bezel_status = if raised < 0.0 { "fail" } else if raised < 0.6 { "warn" } else { "ok" };
    dims.push(dim(
        "Raised screen bezel",
        Some(raised),
        ">= 0.60 mm above glass",
        bezel_status,
        if raised < 0.6 {
            format!("Only {raised:.2} mm above screen glass (glass can touch flat table)")
        } else {
            format!("Screen sits {raised:.2} mm recessed below front lip")
        },
    ));

    out.push(if !soft && reach > 0.75 {
        check("Rim", Level::Fail, format!("The rim reaches {reach:.1} mm over the phone, and {plastic} can't stretch over it. Use TPU, or a rim of 0.5 mm"))
    } else if raised < 0.0 {
        check("Rim", Level::Fail, format!("The rim sits {:.1} mm below the screen glass, leaving the screen unprotected", -raised))
    } else if !soft {
        check("Rim", Level::Warn, format!("{plastic} is stiff, so the case only clips on ({reach:.1} mm rim, {raised:.1} mm raised bezel). TPU grips better and survives a fall"))
    } else if reach < 0.5 {
        check("Rim", Level::Warn, "Nothing reaches over the edge of the screen, so the phone can slip out")
    } else if raised < 0.6 {
        check("Rim", Level::Warn, format!("The rim is only {raised:.1} mm higher than the screen, so the glass can touch the table"))
    } else {
        check("Rim", Level::Ok, format!("It holds the phone with {reach:.1} mm over its edge and keeps the screen {raised:.1} mm off the table"))
    });

    if !wall_issues.is_empty() {
        out.push(check(
            "Wall thickness",
            if wall_fail { Level::Fail } else { Level::Warn },
            format!("Thin case walls: {}", wall_issues.join("; ")),
        ));
    }

    // ---- Deterministic score_pct (0..100) and verdict ("pass" | "warn" | "fail")
    let has_fail = out.iter().any(|c| c.level == Level::Fail) || dims.iter().any(|d| d.status == "fail");
    let has_warn = dims.iter().any(|d| d.status == "warn");
    let total = dims.len().max(1) as f32;
    let earned: f32 = dims
        .iter()
        .map(|d| match d.status.as_str() {
            "ok" => 1.0,
            "warn" => 0.5,
            _ => 0.0,
        })
        .sum();
    let mut score = ((earned / total) * 100.0).round().clamp(0.0, 100.0) as u8;
    if has_fail {
        score = score.min(90);
    }
    found.score_pct = Some(score);
    found.verdict = Some(if has_fail { "fail" } else if has_warn { "warn" } else { "pass" }.into());
    found.dims = dims;

    (out, found)
}

/// Formats exact millimeter repair instructions for the AI loop whenever any case dimensional check fails.
pub fn repair_feedback(fits: &[Fitted]) -> Option<String> {
    let mut sections = vec![];
    for f in fits {
        let failed_dims: Vec<&DimItem> = f.dims.iter().filter(|d| d.status == "fail").collect();
        if f.verdict.as_deref() != Some("fail") && failed_dims.is_empty() {
            continue;
        }
        let mut lines = vec![format!(
            "1:1 Dimensional Audit FAILED for {} (score {}%):",
            f.name,
            f.score_pct.unwrap_or(0)
        )];
        if let (Some(t), Some(i)) = (f.target_mm, f.inner_mm) {
            lines.push(format!(
                "- Target device: {:.2} × {:.2} × {:.2} mm | Measured inner cavity: {:.2} × {:.2} × {:.2} mm (delta {:+.2}, {:+.2}, {:+.2} mm)",
                t[0], t[1], t[2], i[0], i[1], i[2], i[0] - t[0], i[1] - t[1], i[2] - t[2]
            ));
        }
        for d in failed_dims {
            let meas = d.measured_mm.map_or_else(|| "blocked/missing".into(), |v| format!("{v:.2} mm"));
            lines.push(format!("- {} [FAIL]: measured {meas}, target {} — {}", d.label, d.target, d.detail));
        }
        if f.case {
            lines.push(format!(
                "Fix: Start directly from case(\"{}\", wall=1.6, back=1.6, above=1.1, fit=P[\"fit\"]) without moving, scaling, or blocking any cavity wall, port, camera, screen, or button cutout.",
                f.name
            ));
        }
        sections.push(lines.join("\n"));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

pub fn is_soft(plastic: &str) -> bool {
    plastic.to_uppercase().split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with("TP") || w == "PEBA")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        checks::{mesh_checks, print_checks, Bed},
        devices::shape,
    };
    use std::path::PathBuf;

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

    fn shift_mesh(m: &Mesh, dx: f32, dy: f32, dz: f32) -> Mesh {
        let mut out = m.clone();
        for p in &mut out.v {
            p[0] += dx;
            p[1] += dy;
            p[2] += dz;
        }
        out
    }

    fn add_cuboid(m: &Mesh, lo: V3, hi: V3) -> Mesh {
        let mut out = m.clone();
        out.add(&crate::mesh::shapes::cuboid(lo, hi));
        out
    }

    /// Finds the installed CAD kernel Python without touching the live app data directory.
    fn find_cad_python() -> Option<PathBuf> {
        let venv = crate::data_dir().join("tools/cad");
        if !venv.join("ready").is_file() {
            return None;
        }
        [venv.join("Scripts/python.exe"), venv.join("bin/python")].into_iter().find(|p| p.is_file())
    }

    /// Builds a real phone case + device guest STL via `fitting.py` + `build123d` and settles both identically to `pipeline.rs`.
    fn build_real_case_stl(py: &std::path::Path, device_name: &str, plastic: &str, extra_py: &str) -> (Mesh, Mesh) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime");
        let case_stl = tmp.path().join("case.stl");
        let guest_stl = tmp.path().join("guest.stl");
        let script = format!(
            r#"import sys
sys.path.insert(0, r"{runtime}")
import fitting
from build123d import *

d = fitting.find({device:?})
k = fitting.Kernel(False)
shell, clear, facts = fitting.make_case(k, d, {plastic:?}, 1.6, 1.6, None, 1.1, 0.0, "covered")
guest = fitting.body(k, d, base=facts["back"])
{extra_py}
diag = shell.bounding_box().diagonal
export_stl(shell, r"{case_stl}", tolerance=min(0.05, diag / 2000), angular_tolerance=0.15)
export_stl(guest, r"{guest_stl}", tolerance=min(0.05, 200 / 2000), angular_tolerance=0.15)
"#,
            runtime = runtime.display(),
            device = device_name,
            plastic = plastic,
            extra_py = extra_py,
            case_stl = case_stl.display(),
            guest_stl = guest_stl.display(),
        );
        let script_path = tmp.path().join("gen.py");
        std::fs::write(&script_path, script).expect("write gen.py");
        let out = std::process::Command::new(py).arg(&script_path).output().expect("run build123d python");
        assert!(
            out.status.success(),
            "build123d failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let mut m = Mesh::load(&case_stl).expect("load case.stl");
        let mut g = Mesh::load(&guest_stl).expect("load guest.stl");
        let (lo, hi) = m.bounds();
        let off = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, lo[2]];
        m.settle();
        g.v.iter_mut().for_each(|p| *p = sub(*p, off));
        (m, g)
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

    #[test]
    fn old_fitted_json_loads_with_defaults() {
        let old = r#"{"name":"iPhone 16 Pro Max","case":true,"sides":0.06,"ends":0.12,"corners":0.09,"thick":0.0,"rim":1.1}"#;
        let f: Fitted = serde_json::from_str(old).expect("backward-compatible Fitted deserialize");
        assert_eq!(f.name, "iPhone 16 Pro Max");
        assert!(f.case && f.score_pct.is_none() && f.verdict.is_none() && f.dims.is_empty());
    }

    #[test]
    fn catches_asymmetric_shift_even_when_average_looks_good() {
        let s = shape("iPhone 16 Pro Max").unwrap();
        let guest = phone(s);
        let shifted = shift_mesh(&shell(s, 0.08, 1.1), 0.5, 0.0, 0.0);
        let (c, f) = measure(&shifted, &guest, s, true, "TPU");
        assert_eq!(f.verdict.as_deref(), Some("fail"), "{f:?}");
        assert_eq!(c[0].level, Level::Fail, "{c:?}");
        let xy = f.dims.iter().find(|d| d.label == "X/Y centring").expect("X/Y centring dim");
        assert_eq!(xy.status, "fail", "{xy:?}");
        let rw = f.dims.iter().find(|d| d.label == "Right wall clearance").expect("right wall");
        let lw = f.dims.iter().find(|d| d.label == "Left wall clearance").expect("left wall");
        assert!(rw.measured_mm.unwrap() > 0.50 && lw.measured_mm.unwrap() < -0.35, "left={lw:?} right={rw:?}");
        let fb = repair_feedback(&[f]).expect("repair feedback");
        assert!(fb.contains("X/Y centring") || fb.contains("Right wall"), "{fb}");
    }

    #[test]
    fn iphone_16_pro_max_case_tpu_and_pla_pass_full_dimensional_audit() {
        let Some(py) = find_cad_python() else {
            eprintln!("skipping iphone_16_pro_max_case_tpu_and_pla_pass_full_dimensional_audit: build123d not installed in this environment");
            return;
        };
        let s = shape("iPhone 16 Pro Max").unwrap();
        let bed = Bed { size: [264.0, 264.0, 270.0], nozzle: 0.4 };

        // Expected clearances from fitting.py ROOM:
        // TPU: gx = 77.58/2*0.0015 = 0.0582, gy = 163.03/2*0.0015 = 0.1223, deep = 0.000
        // PLA: gx = 0.0582 + 0.15 = 0.2082, gy = 0.1223 + 0.15 = 0.2723, real snap-rim Z clearance ~0.250
        let specs = [
            ("TPU", [77.58 + 2.0 * 0.0582, 163.03 + 2.0 * 0.1223, 8.25 + 0.000], 1.10f32),
            ("PLA", [77.58 + 2.0 * 0.2082, 163.03 + 2.0 * 0.2723, 8.25 + 0.250], 1.28f32),
        ];

        for (plastic, want_inner, want_raised) in specs {
            let (m, g) = build_real_case_stl(&py, "iPhone 16 Pro Max", plastic, "");
            let mc = mesh_checks(&m);
            let (pc, stats) = print_checks(&m, bed, true);
            let (fc, fitted) = measure(&m, &g, s, true, plastic);

            println!("\n=== iPhone 16 Pro Max ({plastic}) 1:1 Dimensional Audit ===");
            println!("Verdict: {:?} | Score: {:?}%", fitted.verdict, fitted.score_pct);
            println!("Target mm: {:?} | Inner mm: {:?} | Outer mm: {:?}", fitted.target_mm, fitted.inner_mm, fitted.outer_mm);
            println!("Back/camera guard: {:?} mm | Rim reach: {:.2} mm | Screen raised: {:?} mm", fitted.camera_lip_mm, fitted.rim, fitted.screen_raised_mm);
            println!("Mesh checks: {:?}", mc.iter().map(|c| (&c.name, c.level, &c.detail)).collect::<Vec<_>>());
            println!("Print checks: {:?} (needs_supports={})", pc.iter().map(|c| (&c.name, c.level, &c.detail)).collect::<Vec<_>>(), stats.needs_supports);
            for d in &fitted.dims {
                println!(
                    "  [{:4}] {:26} | meas: {:>10} | target: {:28} | {}",
                    d.status.to_uppercase(),
                    d.label,
                    d.measured_mm.map_or_else(|| "-".into(), |v| format!("{v:.3} mm")),
                    d.target,
                    d.detail
                );
            }

            // 1. Mesh checks: Watertight & sound solid
            assert_eq!(mc.iter().find(|c| c.name == "Watertight").unwrap().level, Level::Ok, "{plastic} watertight: {mc:?}");
            assert!(!crate::checks::failed(&mc), "{plastic} mesh_checks failed: {mc:?}");

            // 2. Print checks: Sits flat, overhangs (zero supports), walls thick enough
            assert_eq!(pc.iter().find(|c| c.name == "Sits flat").unwrap().level, Level::Ok, "{plastic} sits flat: {pc:?}");
            assert_eq!(pc.iter().find(|c| c.name == "Walls thick enough").unwrap().level, Level::Ok, "{plastic} walls: {pc:?}");
            assert_eq!(pc.iter().find(|c| c.name == "Supports").unwrap().level, Level::Ok, "{plastic} supports: {pc:?}");
            assert!(!stats.needs_supports, "{plastic} should print support-free");
            assert!(!crate::checks::failed(&pc), "{plastic} print_checks failed: {pc:?}");

            // 3. Dimensional audit verdict & score
            assert!(!crate::checks::failed(&fc), "{plastic} snug checks failed: {fc:?}");
            assert_eq!(fitted.verdict.as_deref(), Some("pass"), "{plastic} verdict failed: {fitted:?}");
            assert!(fitted.score_pct.unwrap_or(0) >= 95, "{plastic} score < 95: {:?}", fitted.score_pct);
            assert!(repair_feedback(&[fitted.clone()]).is_none());

            // 4. Exact measured inner cavity within ±0.08 mm of target + material clearance
            assert_eq!(fitted.target_mm, Some([77.58, 163.03, 8.25]));
            let inner = fitted.inner_mm.expect("inner_mm");
            for i in 0..3 {
                assert!(
                    (inner[i] - want_inner[i]).abs() <= 0.08,
                    "{plastic} inner[{i}]={} expected {} (±0.08 mm)",
                    inner[i],
                    want_inner[i]
                );
            }
            assert!((fitted.camera_lip_mm.unwrap() - 1.60).abs() <= 0.05, "{plastic} back wall {:?}", fitted.camera_lip_mm);
            assert!((fitted.screen_raised_mm.unwrap() - want_raised).abs() <= 0.08, "{plastic} raised {:?}", fitted.screen_raised_mm);

            // 5. ALL openings PASS (Screen, Camera, USB-C 12.4×6.5mm, Speakers, Action, Vol+, Vol-, Side, Camera Control)
            for required in [
                "Screen opening",
                "Camera cutout",
                "USB-C port",
                "Left speaker/mic holes",
                "Right speaker/mic holes",
                "Action button",
                "Volume up button",
                "Volume down button",
                "Side button",
                "Camera Control",
            ] {
                let item = fitted.dims.iter().find(|d| d.label == required).unwrap_or_else(|| panic!("missing DimItem {required} in {plastic}"));
                assert_eq!(item.status, "ok", "{plastic} {required} did not pass: {item:?}");
            }
            let cc = fitted.dims.iter().find(|d| d.label == "Camera Control").unwrap();
            assert!(cc.measured_mm.unwrap() >= 23.0, "{plastic} Camera Control cutout too narrow: {cc:?}");
        }
    }

    #[test]
    fn adversarial_defects_are_all_caught_on_real_iphone_16_pro_max_case() {
        let Some(py) = find_cad_python() else {
            eprintln!("skipping adversarial_defects_are_all_caught_on_real_iphone_16_pro_max_case: build123d not installed in this environment");
            return;
        };
        let s = shape("iPhone 16 Pro Max").unwrap();
        let (base_case, guest) = build_real_case_stl(&py, "iPhone 16 Pro Max", "TPU", "");
        let (glo, ghi) = guest.bounds();
        let zero = [(glo[0] + ghi[0]) / 2.0, (glo[1] + ghi[1]) / 2.0, glo[2]];
        let [w, h, t] = s.size;

        // 1. Case shrunk by 0.8 mm (scale X/Y by (w - 0.8) / w around centre) -> MUST FAIL ("Too tight") with exact mm delta
        let mut shrunk = base_case.clone();
        let sx = (w - 0.8) / w;
        let sy = (h - 0.8) / h;
        for p in &mut shrunk.v {
            p[0] = zero[0] + (p[0] - zero[0]) * sx;
            p[1] = zero[1] + (p[1] - zero[1]) * sy;
        }
        let (c, f) = measure(&shrunk, &guest, s, true, "TPU");
        assert_eq!(f.verdict.as_deref(), Some("fail"), "shrunk must fail: {f:?}");
        assert!(c[0].level == Level::Fail && c[0].detail.contains("Too tight"), "shrunk check: {c:?}");
        let fb = repair_feedback(&[f]).expect("shrunk repair feedback");
        assert!(fb.contains("Too tight") && fb.contains("mm"), "{fb}");

        // 2. Case shifted asymmetrically +0.5 mm in X -> MUST FAIL catching Left/Right asymmetry
        let shifted = shift_mesh(&base_case, 0.5, 0.0, 0.0);
        let (c, f) = measure(&shifted, &guest, s, true, "TPU");
        assert_eq!(f.verdict.as_deref(), Some("fail"), "shifted must fail: {f:?}");
        assert_eq!(c[0].level, Level::Fail, "shifted Fits check: {c:?}");
        assert_eq!(f.dims.iter().find(|d| d.label == "X/Y centring").unwrap().status, "fail");

        // 3. Camera Control covered -> MUST FAIL naming "camera control"
        let cc = s.buttons.iter().find(|b| b.name == "Camera Control").unwrap();
        let cc_z = zero[2] + cc.z.unwrap_or(t / 2.0);
        let cc_blocked = add_cuboid(
            &base_case,
            [zero[0] + w / 2.0 + 0.1, zero[1] + cc.y - cc.length / 2.0 - 2.0, cc_z - 3.5],
            [zero[0] + w / 2.0 + 2.0, zero[1] + cc.y + cc.length / 2.0 + 2.0, cc_z + 3.5],
        );
        let (c, f) = measure(&cc_blocked, &guest, s, true, "TPU");
        assert_eq!(f.verdict.as_deref(), Some("fail"), "cc blocked must fail");
        let open_chk = c.iter().find(|x| x.name == "Openings").unwrap();
        assert!(open_chk.level == Level::Fail && open_chk.detail.to_lowercase().contains("camera control"), "{open_chk:?}");
        assert_eq!(f.dims.iter().find(|d| d.label == "Camera Control").unwrap().status, "fail");

        // 4. USB-C port shrunk to 10.0 × 4.5 mm (smaller than 12.4 × 6.5 mm shroud) -> MUST FAIL naming charging plug
        let usbc = s.holes.iter().find(|h| h.plug).unwrap();
        let uz = zero[2] + usbc.z.unwrap_or(t / 2.0);
        let y_lo = zero[1] - h / 2.0 - 2.2;
        let y_hi = zero[1] - h / 2.0 - 0.15;
        // Fill the USB-C opening outside 10.0 × 4.5 mm with solid plastic blocks (left, right, bottom, top).
        let mut usbc_small = add_cuboid(&base_case, [zero[0] - 8.5, y_lo, uz - 4.5], [zero[0] - 5.0, y_hi, uz + 4.5]);
        usbc_small = add_cuboid(&usbc_small, [zero[0] + 5.0, y_lo, uz - 4.5], [zero[0] + 8.5, y_hi, uz + 4.5]);
        usbc_small = add_cuboid(&usbc_small, [zero[0] - 8.5, y_lo, uz - 4.5], [zero[0] + 8.5, y_hi, uz - 2.25]);
        usbc_small = add_cuboid(&usbc_small, [zero[0] - 8.5, y_lo, uz + 2.25], [zero[0] + 8.5, y_hi, uz + 4.5]);
        let (c, f) = measure(&usbc_small, &guest, s, true, "TPU");
        assert_eq!(f.verdict.as_deref(), Some("fail"), "small USB-C must fail");
        let open_chk = c.iter().find(|x| x.name == "Openings").unwrap();
        assert!(open_chk.level == Level::Fail && open_chk.detail.to_lowercase().contains("charging plug"), "{open_chk:?}");
        assert_eq!(f.dims.iter().find(|d| d.label == "USB-C port").unwrap().status, "fail");

        // 5. Camera lens blocked -> MUST FAIL naming camera
        let cam = s.camera.as_ref().unwrap();
        let cam_blocked = add_cuboid(
            &base_case,
            [zero[0] + cam.x - 10.0, zero[1] + cam.y - 10.0, 0.0],
            [zero[0] + cam.x + 10.0, zero[1] + cam.y + 10.0, zero[2] - 0.1],
        );
        let (c, f) = measure(&cam_blocked, &guest, s, true, "TPU");
        assert_eq!(f.verdict.as_deref(), Some("fail"), "blocked camera must fail");
        let open_chk = c.iter().find(|x| x.name == "Openings").unwrap();
        assert!(open_chk.level == Level::Fail && open_chk.detail.to_lowercase().contains("camera"), "{open_chk:?}");
        assert_eq!(f.dims.iter().find(|d| d.label == "Camera cutout").unwrap().status, "fail");

        // 6. Screen covered -> MUST FAIL naming screen
        let screen_blocked = add_cuboid(
            &base_case,
            [zero[0] - 20.0, zero[1] - 20.0, zero[2] + t + 0.3],
            [zero[0] + 20.0, zero[1] + 20.0, zero[2] + t + 1.1],
        );
        let (c, f) = measure(&screen_blocked, &guest, s, true, "TPU");
        assert_eq!(f.verdict.as_deref(), Some("fail"), "covered screen must fail");
        let open_chk = c.iter().find(|x| x.name == "Openings").unwrap();
        assert!(open_chk.level == Level::Fail && open_chk.detail.to_lowercase().contains("screen"), "{open_chk:?}");
        assert_eq!(f.dims.iter().find(|d| d.label == "Screen opening").unwrap().status, "fail");
    }

    #[test]
    fn all_pro_max_and_air_iphones_pass_tpu_dimensional_audit() {
        let Some(py) = find_cad_python() else {
            return;
        };
        let bed = Bed { size: [264.0, 264.0, 270.0], nozzle: 0.4 };
        for name in ["iPhone 14 Pro Max", "iPhone 15 Pro Max", "iPhone 16 Pro Max", "iPhone 17 Pro Max", "iPhone 18 Pro Max", "iPhone Air"] {
            let s = shape(name).unwrap();
            let (m, g) = build_real_case_stl(&py, name, "TPU", "");
            let mc = mesh_checks(&m);
            let (pc, stats) = print_checks(&m, bed, true);
            let (fc, fitted) = measure(&m, &g, s, true, "TPU");
            assert!(!crate::checks::failed(&mc), "{name} mesh failed: {mc:?}");
            assert!(!crate::checks::failed(&pc) && !stats.needs_supports, "{name} print failed: {pc:?}");
            assert!(!crate::checks::failed(&fc), "{name} snug failed: {fc:?}");
            assert_eq!(fitted.verdict.as_deref(), Some("pass"), "{name} verdict: {fitted:?}");
            assert!(fitted.score_pct.unwrap_or(0) >= 95, "{name} score: {:?}", fitted.score_pct);
        }
    }
}
