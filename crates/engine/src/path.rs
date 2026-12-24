//! Turns a printer file into the lines the 3D view draws, so a print can be watched line by line.
//!
//! Layout, little endian: "PLP1", u32 layers, u32 lines,
//! then per layer [f32 height above plate, f32 thickness, f32 share of the time when it ends, u32 lines up to its end],
//! then per line 4 x i16 (from x, from y, to x, to y; 0.02 mm; 0,0 is the middle of the model),
//! then per line 3 x u8 (kind, width in 0.01 mm, toolhead).

use anyhow::{bail, Result};

const GRID: f32 = 50.0;
/// How far a joined line may stray from the real one. Far less than the eye or the nozzle resolves.
const STRAY: f32 = 0.04;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Wall = 0,
    Surface = 1,
    Inside = 2,
    Support = 3,
}

struct Line {
    a: [f32; 2],
    b: [f32; 2],
    kind: Kind,
    width: f32,
    tool: u8,
}
struct Layer {
    z: f32,
    thick: f32,
    seconds: f64,
    end: usize,
}

pub fn from_gcode(code: &str) -> Result<Vec<u8>> {
    let mut lines: Vec<Line> = vec![];
    let mut layers: Vec<Layer> = vec![];
    let (mut kind, mut width, mut tool) = (None, 0.42f32, 0u8);
    let (mut p, mut e, mut speed, mut relative) = ([0f32; 2], 0f32, 1500f32, true);
    // Points dropped from the line being joined, to know how far it strays.
    let mut dropped: Vec<[f32; 2]> = vec![];
    for l in code.lines() {
        if let Some(c) = l.strip_prefix(';') {
            if c.starts_with("LAYER_CHANGE") {
                layers.push(Layer { z: 0.0, thick: 0.2, seconds: 0.0, end: lines.len() });
                dropped.clear();
            } else if let Some(t) = c.strip_prefix("TYPE:") {
                kind = match t.trim() {
                    "Outer wall" | "Overhang wall" | "Bridge" => Some(Kind::Wall),
                    "Top surface" | "Bottom surface" | "Ironing" => Some(Kind::Surface),
                    "Support" | "Support interface" | "Support transition" | "Skirt" | "Brim" | "Prime tower" => Some(Kind::Support),
                    "Custom" => None,
                    _ => Some(Kind::Inside),
                };
            } else if let Some(v) = c.strip_prefix("WIDTH:").and_then(|v| v.trim().parse().ok()) {
                width = v;
            } else if let (Some(v), Some(y)) = (c.strip_prefix("Z:").and_then(|v| v.trim().parse().ok()), layers.last_mut()) {
                y.z = v;
            } else if let (Some(v), Some(y)) = (c.strip_prefix("HEIGHT:").and_then(|v| v.trim().parse().ok()), layers.last_mut()) {
                y.thick = v;
            }
            continue;
        }
        let mut words = l.split(';').next().unwrap_or("").split_whitespace();
        let Some(cmd) = words.next() else { continue };
        match cmd {
            "M82" => relative = false,
            "M83" => relative = true,
            "G92" => {
                if let Some(v) = words.find_map(|w| w.strip_prefix('E')?.parse().ok()) {
                    e = v;
                }
            }
            "G0" | "G1" | "G2" | "G3" => {
                let (mut to, mut push, mut mid) = (p, 0f32, [None::<f32>; 2]);
                for w in words {
                    let Some(v) = w.get(1..).and_then(|x| x.parse::<f32>().ok()) else { continue };
                    match w.as_bytes()[0] {
                        b'X' => to[0] = v,
                        b'Y' => to[1] = v,
                        b'I' => mid[0] = Some(v),
                        b'J' => mid[1] = Some(v),
                        b'F' => speed = v.max(1.0),
                        b'E' if relative => push = v,
                        b'E' => (push, e) = (v - e, v),
                        _ => {}
                    }
                }
                let route = if cmd == "G2" || cmd == "G3" { arc(p, to, [mid[0].unwrap_or(0.0), mid[1].unwrap_or(0.0)], cmd == "G2") } else { vec![to] };
                for q in route {
                    let far = dist(p, q);
                    if let Some(y) = layers.last_mut() {
                        y.seconds += (far / speed * 60.0) as f64;
                        if let (true, true, Some(k)) = (push > 0.0, far > 0.0, kind) {
                            let start = if layers.len() > 1 { layers[layers.len() - 2].end } else { 0 };
                            add(&mut lines, &mut dropped, start, Line { a: p, b: q, kind: k, width, tool });
                            if let Some(y) = layers.last_mut() {
                                y.end = lines.len();
                            }
                        }
                    }
                    p = q;
                }
            }
            t if t.len() <= 3 && t.starts_with('T') => tool = t[1..].parse().unwrap_or(tool),
            _ => {}
        }
    }
    if lines.is_empty() {
        bail!("there is nothing to draw in this printer file");
    }
    Ok(pack(&lines, &layers))
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Adds a line, or lengthens the previous one when the bend between them is too small to see.
fn add(lines: &mut Vec<Line>, dropped: &mut Vec<[f32; 2]>, layer_start: usize, n: Line) {
    if lines.len() > layer_start {
        let l = lines.last_mut().expect("not empty");
        if l.b == n.a && l.kind == n.kind && l.tool == n.tool && (l.width - n.width).abs() < 0.03 && dropped.len() < 24 {
            let len = dist(l.a, n.b);
            let off = |q: [f32; 2]| ((n.b[0] - l.a[0]) * (l.a[1] - q[1]) - (l.a[0] - q[0]) * (n.b[1] - l.a[1])).abs() / len;
            // Going back over itself would look straight too, so the line has to keep growing.
            if len > dist(l.a, l.b) && off(l.b) < STRAY && dropped.iter().all(|q| off(*q) < STRAY) {
                dropped.push(l.b);
                l.b = n.b;
                return;
            }
        }
    }
    dropped.clear();
    lines.push(n);
}

fn arc(a: [f32; 2], b: [f32; 2], off: [f32; 2], clockwise: bool) -> Vec<[f32; 2]> {
    use std::f32::consts::TAU;
    let c = [a[0] + off[0], a[1] + off[1]];
    let r = off[0].hypot(off[1]);
    if !(0.01..2000.0).contains(&r) {
        return vec![b];
    }
    let s = (a[1] - c[1]).atan2(a[0] - c[0]);
    let mut turn = (b[1] - c[1]).atan2(b[0] - c[0]) - s;
    if clockwise && turn >= -1e-4 {
        turn -= TAU;
    } else if !clockwise && turn <= 1e-4 {
        turn += TAU;
    }
    let steps = ((turn.abs() * r) / (8.0 * r * STRAY).sqrt()).ceil().clamp(1.0, 256.0) as usize;
    (1..=steps).map(|i| if i == steps { b } else { let t = s + turn * i as f32 / steps as f32; [c[0] + r * t.cos(), c[1] + r * t.sin()] }).collect()
}

fn pack(lines: &[Line], layers: &[Layer]) -> Vec<u8> {
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for l in lines.iter().filter(|l| l.kind != Kind::Support) {
        for q in [l.a, l.b] {
            for i in 0..2 {
                lo[i] = lo[i].min(q[i]);
                hi[i] = hi[i].max(q[i]);
            }
        }
    }
    let c = [0, 1].map(|i| if lo[i] <= hi[i] { (lo[i] + hi[i]) / 2.0 } else { 0.0 });
    let total = layers.iter().map(|l| l.seconds).sum::<f64>().max(1e-9);
    let mut out = Vec::with_capacity(12 + layers.len() * 16 + lines.len() * 11);
    out.extend(b"PLP1");
    out.extend((layers.len() as u32).to_le_bytes());
    out.extend((lines.len() as u32).to_le_bytes());
    let mut t = 0.0;
    for l in layers {
        t += l.seconds;
        for v in [l.z, l.thick, (t / total) as f32] {
            out.extend(v.to_le_bytes());
        }
        out.extend((l.end as u32).to_le_bytes());
    }
    for l in lines {
        for (i, v) in [l.a[0], l.a[1], l.b[0], l.b[1]].into_iter().enumerate() {
            out.extend((((v - c[i % 2]) * GRID).round() as i16).to_le_bytes());
        }
    }
    for l in lines {
        out.extend([l.kind as u8, (l.width * 100.0).clamp(1.0, 255.0) as u8, l.tool]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEAD: &str = "M83\n;TYPE:Custom\nG1 X-40 Y0 E9 F600\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\nG1 X10 Y10 F6000\n;TYPE:Outer wall\n;WIDTH:0.42\n";
    fn read(b: &[u8]) -> (u32, u32) {
        let n = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        assert_eq!(b.len() as u32, 12 + n(4) * 16 + n(8) * 11);
        (n(4), n(8))
    }

    #[test]
    fn joins_straight_runs_and_leaves_out_the_purge_line() {
        let square = format!("{HEAD}G1 X20 Y10 E1 F1200\nG1 X30 Y10 E1\nG1 X30 Y30 E1\nG1 X10 Y30 E1\nG1 X10 Y10 E1\n;LAYER_CHANGE\n;Z:0.4\nG1 X30 Y10 E1\nG1 X10 Y10 E1\n");
        let b = from_gcode(&square).unwrap();
        // Four sides, then there and back on layer two: a way back is never swallowed.
        assert_eq!(read(&b), (2, 6));
        assert_eq!(i16::from_le_bytes([b[44], b[45]]), -500);
        assert_eq!(f32::from_le_bytes(b[36..40].try_into().unwrap()), 1.0);
    }

    #[test]
    fn follows_arcs_and_absolute_extrusion() {
        let half = format!("{HEAD}M82\nG92 E0\nG3 X-10 Y10 I-10 J0 E5\nG1 X-10 Y40 E5\n");
        let (_, n) = read(&from_gcode(&half).unwrap());
        assert!((8..60).contains(&n), "{n}");
        assert!(from_gcode("G28\n").is_err());
    }
}
