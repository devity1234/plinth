//! Deterministic 3D real-environment physics simulator for scan reconstruction QA.
//!
//! Simulates a person walking around real objects resting on a desk/workbench inside
//! a cluttered room (table at z = 0, walls 1.8-3.0 m away, nearby desk clutter),
//! ray-tracing realistic noisy handheld depth & confidence maps (Gaussian noise
//! scaling with z^2, 3-5% dropouts, silhouette flying pixels, low-confidence edges,
//! +/-0.8 mm translation jitter, +/-0.25 deg rotation drift, uneven orbit, unscanned bottom).

use super::{cleanup, fusion, schema::*};
use crate::{
    audit,
    bvh::Bvh,
    checks::{self, Bed, Level},
    mesh::*,
};
use serde_json::Value;
use spade::{ConstrainedDelaunayTriangulation as Cdt, Point2, Triangulation};
use std::f64::consts::{PI, TAU};
use std::fs;
use std::path::Path;
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------------------
// Deterministic PRNG (SplitMix64 + Box-Muller Gaussian)
// ---------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next_f64()
    }
    fn gauss(&mut self) -> f64 {
        let u1 = self.next_f64().max(1e-12);
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (TAU * u2).cos()
    }
}

// ---------------------------------------------------------------------------
// 3D Math Helpers (f64)
// ---------------------------------------------------------------------------

fn v_sub(a: D, b: D) -> D {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn v_add(a: D, b: D) -> D {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn v_scale(a: D, k: f64) -> D {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn v_dot(a: D, b: D) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn v_cross(a: D, b: D) -> D {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn v_norm(a: D) -> D {
    let l = v_dot(a, a).sqrt();
    if l > 0.0 {
        v_scale(a, 1.0 / l)
    } else {
        a
    }
}

/// Convert a 3x3 rotation matrix (row-major) into a unit quaternion [x, y, z, w].
fn mat_to_quat(m: [D; 3]) -> [f64; 4] {
    let tr = m[0][0] + m[1][1] + m[2][2];
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [
            (m[2][1] - m[1][2]) / s,
            (m[0][2] - m[2][0]) / s,
            (m[1][0] - m[0][1]) / s,
            0.25 * s,
        ]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [
            0.25 * s,
            (m[0][1] + m[1][0]) / s,
            (m[0][2] + m[2][0]) / s,
            (m[2][1] - m[1][2]) / s,
        ]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [
            (m[0][1] + m[1][0]) / s,
            0.25 * s,
            (m[1][2] + m[2][1]) / s,
            (m[0][2] - m[2][0]) / s,
        ]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [
            (m[0][2] + m[2][0]) / s,
            (m[1][2] + m[2][1]) / s,
            0.25 * s,
            (m[1][0] - m[0][1]) / s,
        ]
    };
    let l = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    q.map(|x| x / l)
}

fn quat_mul(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    let q = [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ];
    let l = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    q.map(|x| x / l)
}

fn euler_quat(rx: f64, ry: f64, rz: f64) -> [f64; 4] {
    let (sx, cx) = (rx * 0.5).sin_cos();
    let (sy, cy) = (ry * 0.5).sin_cos();
    let (sz, cz) = (rz * 0.5).sin_cos();
    quat_mul(quat_mul([0., 0., sz, cz], [0., sy, 0., cy]), [sx, 0., 0., cx])
}

/// Camera-to-world pose looking from `eye_m` toward `target_m` (+Z forward, +X right, +Y down).
fn look_at(eye_m: D, target_m: D) -> Pose {
    let z_cam = v_norm(v_sub(target_m, eye_m));
    let world_up = if z_cam[2].abs() > 0.98 { [0., 1., 0.] } else { [0., 0., 1.] };
    let x_cam = v_norm(v_cross(z_cam, world_up));
    let y_cam = v_cross(z_cam, x_cam);
    // Columns of camera-to-world rotation are x_cam, y_cam, z_cam.
    let r = [
        [x_cam[0], y_cam[0], z_cam[0]],
        [x_cam[1], y_cam[1], z_cam[1]],
        [x_cam[2], y_cam[2], z_cam[2]],
    ];
    Pose {
        translation_m: eye_m,
        quaternion_xyzw: mat_to_quat(r),
    }
}

// ---------------------------------------------------------------------------
// Watertight Ground-Truth Geometry Builders
// ---------------------------------------------------------------------------

fn point_in_loops(pt: [f64; 2], loops: &[&[[f64; 2]]]) -> bool {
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

fn triangulate_2d_with_holes(
    outer: &[[f64; 2]],
    holes: &[Vec<[f64; 2]>],
    z: f32,
    face_up: bool,
) -> Vec<[V3; 3]> {
    let mut net = Cdt::<Point2<f64>>::new();
    let mut all_pts: Vec<[f64; 2]> = Vec::new();
    let mut rings_handles = Vec::new();

    let mut insert_ring = |ring: &[[f64; 2]]| {
        let mut h = Vec::with_capacity(ring.len());
        for &p in ring {
            let id = net.insert(Point2::new(p[0], p[1])).unwrap();
            assert_eq!(id.index(), all_pts.len(), "duplicate vertex in ground-truth loop");
            all_pts.push(p);
            h.push(id);
        }
        h
    };
    rings_handles.push(insert_ring(outer));
    for hole in holes {
        rings_handles.push(insert_ring(hole));
    }
    for rh in &rings_handles {
        for i in 0..rh.len() {
            net.add_constraint(rh[i], rh[(i + 1) % rh.len()]);
        }
    }
    let mut loop_refs: Vec<&[[f64; 2]]> = Vec::with_capacity(1 + holes.len());
    loop_refs.push(outer);
    for h in holes {
        loop_refs.push(h.as_slice());
    }

    let mut tris = Vec::new();
    for face in net.inner_faces() {
        let vs = face.vertices().map(|x| all_pts[x.index()]);
        let c = [
            (vs[0][0] + vs[1][0] + vs[2][0]) / 3.0,
            (vs[0][1] + vs[1][1] + vs[2][1]) / 3.0,
        ];
        if !point_in_loops(c, &loop_refs) {
            continue;
        }
        let cross_z = (vs[1][0] - vs[0][0]) * (vs[2][1] - vs[0][1])
            - (vs[1][1] - vs[0][1]) * (vs[2][0] - vs[0][0]);
        let mut p = vs.map(|q| [q[0] as f32, q[1] as f32, z]);
        if (cross_z < 0.0) == face_up {
            p.swap(1, 2);
        }
        tris.push(p);
    }
    tris
}

fn extrude_wall(loop_2d: &[[f64; 2]], z0: f32, z1: f32, outward_ccw: bool) -> Vec<[V3; 3]> {
    let mut tris = Vec::with_capacity(loop_2d.len() * 2);
    for i in 0..loop_2d.len() {
        let a = loop_2d[i];
        let b = loop_2d[(i + 1) % loop_2d.len()];
        let (a0, b0, b1, a1) = (
            [a[0] as f32, a[1] as f32, z0],
            [b[0] as f32, b[1] as f32, z0],
            [b[0] as f32, b[1] as f32, z1],
            [a[0] as f32, a[1] as f32, z1],
        );
        if outward_ccw {
            tris.push([a0, b0, b1]);
            tris.push([a0, b1, a1]);
        } else {
            tris.push([a0, b1, b0]);
            tris.push([a0, a1, b1]);
        }
    }
    tris
}

fn rounded_rect_loop(x0: f64, x1: f64, y0: f64, y1: f64, r: f64, segs: usize) -> Vec<[f64; 2]> {
    let corners = [
        (x1 - r, y0 + r, -PI * 0.5, 0.0),
        (x1 - r, y1 - r, 0.0, PI * 0.5),
        (x0 + r, y1 - r, PI * 0.5, PI),
        (x0 + r, y0 + r, PI, 1.5 * PI),
    ];
    let mut pts = Vec::with_capacity(corners.len() * (segs + 1));
    for (cx, cy, a0, a1) in corners {
        for s in 0..=segs {
            let a = a0 + (a1 - a0) * (s as f64 / segs as f64);
            pts.push([cx + r * a.cos(), cy + r * a.sin()]);
        }
    }
    pts
}

fn circle_loop(cx: f64, cy: f64, r: f64, segs: usize) -> Vec<[f64; 2]> {
    (0..segs)
        .map(|i| {
            let a = TAU * i as f64 / segs as f64;
            [cx + r * a.cos(), cy + r * a.sin()]
        })
        .collect()
}

/// 1. iPhone 16 Pro Max: 77.58 x 163.03 x 8.25 mm rounded body + 44.18 x 45.50 x 2.05 mm camera plateau.
fn gt_iphone_16_pro_max() -> Mesh {
    let body = rounded_rect_loop(-38.79, 38.79, -81.515, 81.515, 9.5, 8);
    let px0 = -38.79 + 4.5;
    let px1 = px0 + 44.18;
    let py1 = 81.515 - 4.5;
    let py0 = py1 - 45.50;
    let plateau = rounded_rect_loop(px0, px1, py0, py1, 7.5, 6);

    let mut soup = Vec::new();
    soup.extend(triangulate_2d_with_holes(&body, &[], 0.0, false));
    soup.extend(extrude_wall(&body, 0.0, 8.25, true));
    soup.extend(triangulate_2d_with_holes(&body, &[plateau.clone()], 8.25, true));
    soup.extend(extrude_wall(&plateau, 8.25, 10.30, true));
    soup.extend(triangulate_2d_with_holes(&plateau, &[], 10.30, true));
    Mesh::from_soup(&soup)
}

/// 2. Audi-style Flanged Air Intake Duct: 140 x 90 x 75 mm stepped/curved hollow duct
///    with a 45 mm circular through-bore and flat mounting flange.
fn gt_audi_intake_duct() -> Mesh {
    let segs = 48usize;
    let flange = rounded_rect_loop(-70.0, 70.0, -45.0, 45.0, 14.0, 8);
    let r_in = 22.5;
    let center_x = |z: f64| -> f64 {
        let t = (z / 75.0).clamp(0.0, 1.0);
        -6.0 + 12.0 * (3.0 * t * t - 2.0 * t * t * t)
    };
    let outer_r = |z: f64| -> f64 {
        if z <= 38.0 {
            34.0
        } else if z <= 43.0 {
            let t = (z - 38.0) / 5.0;
            34.0 - 3.5 * t
        } else {
            30.5
        }
    };

    let bore_zs: Vec<f64> = (0..=24).map(|i| 75.0 * i as f64 / 24.0).collect();
    let duct_zs: Vec<f64> = vec![
        12.0, 15.0, 18.0, 21.0, 24.0, 27.0, 30.0, 33.0, 36.0, 38.0, 40.5, 43.0, 46.0, 50.0, 54.0,
        58.0, 62.0, 66.0, 70.5, 75.0,
    ];

    let bore_ring = |z: f64| circle_loop(center_x(z), 0.0, r_in, segs);
    let outer_ring = |z: f64| circle_loop(center_x(z), 0.0, outer_r(z), segs);

    let mut soup = Vec::new();
    // Bottom flange face with 45 mm bore cutout
    soup.extend(triangulate_2d_with_holes(&flange, &[bore_ring(0.0)], 0.0, false));
    // Flange perimeter wall
    soup.extend(extrude_wall(&flange, 0.0, 12.0, true));
    // Top of flange minus duct base outer ring
    soup.extend(triangulate_2d_with_holes(&flange, &[outer_ring(12.0)], 12.0, true));

    // Lofted outer curved/stepped duct wall (outward normals)
    let outer_rings: Vec<Vec<V3>> = duct_zs
        .iter()
        .map(|&z| outer_ring(z).into_iter().map(|p| [p[0] as f32, p[1] as f32, z as f32]).collect())
        .collect();
    for k in 0..outer_rings.len() - 1 {
        for i in 0..segs {
            let j = (i + 1) % segs;
            let (a0, b0, b1, a1) = (
                outer_rings[k][i],
                outer_rings[k][j],
                outer_rings[k + 1][j],
                outer_rings[k + 1][i],
            );
            soup.push([a0, b0, b1]);
            soup.push([a0, b1, a1]);
        }
    }

    // Lofted inner 45 mm circular through-bore wall (inward normals)
    let bore_rings: Vec<Vec<V3>> = bore_zs
        .iter()
        .map(|&z| bore_ring(z).into_iter().map(|p| [p[0] as f32, p[1] as f32, z as f32]).collect())
        .collect();
    for k in 0..bore_rings.len() - 1 {
        for i in 0..segs {
            let j = (i + 1) % segs;
            let (a0, b0, b1, a1) = (
                bore_rings[k][i],
                bore_rings[k][j],
                bore_rings[k + 1][j],
                bore_rings[k + 1][i],
            );
            soup.push([a0, b1, b0]);
            soup.push([a0, a1, b1]);
        }
    }

    // Top duct rim annulus at z = 75 mm
    let top_out = outer_rings.last().unwrap();
    let top_in = bore_rings.last().unwrap();
    for i in 0..segs {
        let j = (i + 1) % segs;
        soup.push([top_out[i], top_out[j], top_in[j]]);
        soup.push([top_out[i], top_in[j], top_in[i]]);
    }

    Mesh::from_soup(&soup)
}

/// 3. Precision Stepped Mechanical Bracket: 100 x 60 x 40 mm stepped L-bracket
///    with a 16 mm circular through-bore and thin 4 mm upright wall.
fn gt_stepped_bracket() -> Mesh {
    let bore = circle_loop(-24.0, -2.0, 8.0, 32);
    // Split outer perimeter cleanly at seam coordinates so zero T-junctions occur.
    let base_outer = vec![
        [-50.0, -30.0],
        [-4.0, -30.0],
        [50.0, -30.0],
        [50.0, 26.0],
        [50.0, 30.0],
        [-50.0, 30.0],
        [-50.0, 26.0],
    ];
    let step_left = vec![[-50.0, -30.0], [-4.0, -30.0], [-4.0, 26.0], [-50.0, 26.0]];
    let step_right = vec![[-4.0, -30.0], [50.0, -30.0], [50.0, 26.0], [-4.0, 26.0]];
    let wall_top = vec![[-50.0, 26.0], [-4.0, 26.0], [50.0, 26.0], [50.0, 30.0], [-50.0, 30.0]];

    let mut soup = Vec::new();
    // Horizontal faces
    soup.extend(triangulate_2d_with_holes(&base_outer, &[bore.clone()], 0.0, false));
    soup.extend(triangulate_2d_with_holes(&step_left, &[bore.clone()], 18.0, true));
    soup.extend(triangulate_2d_with_holes(&step_right, &[], 10.0, true));
    soup.extend(triangulate_2d_with_holes(&wall_top, &[], 40.0, true));

    // Inner 16 mm through-bore wall (z = 0..18)
    soup.extend(extrude_wall(&bore, 0.0, 18.0, false));

    let quad = |soup: &mut Vec<[V3; 3]>, a: V3, b: V3, c: V3, d: V3| {
        soup.push([a, b, c]);
        soup.push([a, c, d]);
    };

    // Back wall (y = 30, normal +Y): split cleanly at z = 10 and z = 18 to match left & right wall vertices
    quad(&mut soup, [50., 30., 0.], [-50., 30., 0.], [-50., 30., 10.], [50., 30., 10.]);
    quad(&mut soup, [50., 30., 10.], [-50., 30., 10.], [-50., 30., 18.], [50., 30., 18.]);
    quad(&mut soup, [50., 30., 18.], [-50., 30., 18.], [-50., 30., 40.], [50., 30., 40.]);

    // Front wall (y = -30, normal -Y): left x = -50..-4 (z = 0..10..18), right x = -4..50 (z = 0..10)
    quad(&mut soup, [-50., -30., 0.], [-4., -30., 0.], [-4., -30., 10.], [-50., -30., 10.]);
    quad(&mut soup, [-50., -30., 10.], [-4., -30., 10.], [-4., -30., 18.], [-50., -30., 18.]);
    quad(&mut soup, [-4., -30., 0.], [50., -30., 0.], [50., -30., 10.], [-4., -30., 10.]);

    // Left wall (x = -50, normal -X): front y = -30..26 (z=0..10..18), back y = 26..30 (z=0..18..40)
    quad(&mut soup, [-50., 26., 0.], [-50., -30., 0.], [-50., -30., 10.], [-50., 26., 10.]);
    quad(&mut soup, [-50., 26., 10.], [-50., -30., 10.], [-50., -30., 18.], [-50., 26., 18.]);
    quad(&mut soup, [-50., 30., 0.], [-50., 26., 0.], [-50., 26., 10.], [-50., 30., 10.]);
    quad(&mut soup, [-50., 30., 10.], [-50., 26., 10.], [-50., 26., 18.], [-50., 30., 18.]);
    quad(&mut soup, [-50., 30., 18.], [-50., 26., 18.], [-50., 26., 40.], [-50., 30., 40.]);

    // Right wall (x = 50, normal +X): front y = -30..26 (z=0..10), back y = 26..30 (z=0..10..18..40)
    quad(&mut soup, [50., -30., 0.], [50., 26., 0.], [50., 26., 10.], [50., -30., 10.]);
    quad(&mut soup, [50., 26., 0.], [50., 30., 0.], [50., 30., 10.], [50., 26., 10.]);
    quad(&mut soup, [50., 26., 10.], [50., 30., 10.], [50., 30., 18.], [50., 26., 18.]);
    quad(&mut soup, [50., 26., 18.], [50., 30., 18.], [50., 30., 40.], [50., 26., 40.]);

    // Back wall needs matching z=10, z=18? No, back wall edges at x=50 and x=-50!
    // Wait: back wall (y = 30) spans x = -50..50, z = 0..40, so match its left/right edges at z = 10 and z = 18 too!

    // Internal step riser at x = -4 (normal +X): y = -30..26, z = 10..18
    quad(&mut soup, [-4., -30., 10.], [-4., 26., 10.], [-4., 26., 18.], [-4., -30., 18.]);

    // Upright wall front face at y = 26 (normal -Y):
    // Left half x = -50..-4, z = 18..40
    quad(&mut soup, [-50., 26., 18.], [-4., 26., 18.], [-4., 26., 40.], [-50., 26., 40.]);
    // Right half x = -4..50, z = 10..18 and z = 18..40 (shared vertex (-4, 26, 18) cleanly matched!)
    quad(&mut soup, [-4., 26., 10.], [50., 26., 10.], [50., 26., 18.], [-4., 26., 18.]);
    quad(&mut soup, [-4., 26., 18.], [50., 26., 18.], [50., 26., 40.], [-4., 26., 40.]);

    Mesh::from_soup(&soup)
}

/// 4. Sculpted Mug / Cup with Handle: 82 mm OD, 95 mm tall hollow cylinder + curved handle loop.
fn gt_sculpted_mug() -> Mesh {
    let n_ang = 48usize;
    let n_z = 20usize;
    let r_out = 41.0f64;
    let r_in = 34.0f64;
    let height = 95.0f64;
    let floor_z = 8.0f64;

    let cyl_pt = |k: usize, iz: usize| -> V3 {
        let a = TAU * (k % n_ang) as f64 / n_ang as f64;
        let z = height * iz as f64 / n_z as f64;
        [(r_out * a.cos()) as f32, (r_out * a.sin()) as f32, z as f32]
    };

    // Ports on +X side spanning angular cells [47, 0] and z-cells [3..5] (low) & [14..16] (high).
    let is_port_cell = |k: usize, iz: usize| -> bool {
        let ang_hit = k == n_ang - 1 || k == 0;
        let low_hit = iz == 3 || iz == 4;
        let high_hit = iz == 14 || iz == 15;
        ang_hit && (low_hit || high_hit)
    };

    let mut soup = Vec::new();
    // Outer cylinder wall (skipping the two 2x2 handle attachment ports)
    for iz in 0..n_z {
        for k in 0..n_ang {
            if is_port_cell(k, iz) {
                continue;
            }
            let kn = (k + 1) % n_ang;
            let (a0, b0, b1, a1) = (
                cyl_pt(k, iz),
                cyl_pt(kn, iz),
                cyl_pt(kn, iz + 1),
                cyl_pt(k, iz + 1),
            );
            soup.push([a0, b0, b1]);
            soup.push([a0, b1, a1]);
        }
    }

    // Smooth curved D-handle tube joining upper port (z_idx 14..16) to lower port (z_idx 3..5).
    let k0 = n_ang - 1;
    let k1 = 0usize;
    let k2 = 1usize;
    let upper_port = [
        cyl_pt(k0, 14),
        cyl_pt(k1, 14),
        cyl_pt(k2, 14),
        cyl_pt(k2, 15),
        cyl_pt(k2, 16),
        cyl_pt(k1, 16),
        cyl_pt(k0, 16),
        cyl_pt(k0, 15),
    ];
    let lower_port = [
        cyl_pt(k0, 5),
        cyl_pt(k1, 5),
        cyl_pt(k2, 5),
        cyl_pt(k2, 4),
        cyl_pt(k2, 3),
        cyl_pt(k1, 3),
        cyl_pt(k0, 3),
        cyl_pt(k0, 4),
    ];

    // 8-point rounded-octagon local cross-section offsets (by, bn) matching the port vertex order.
    let c45 = 0.82f64;
    let profile = [
        (-c45, -c45),
        (0.0, -1.0),
        (c45, -c45),
        (1.0, 0.0),
        (c45, c45),
        (0.0, 1.0),
        (-c45, c45),
        (-1.0, 0.0),
    ];
    let z_hi_c = height * 15.0 / n_z as f64;
    let z_lo_c = height * 4.0 / n_z as f64;
    let z_mid = 0.5 * (z_hi_c + z_lo_c);
    let z_rad = 0.5 * (z_hi_c - z_lo_c); // ~26.125 mm
    let x_reach = 21.5; // centerline reaches x = 40.5 + 21.5 = 62 mm -> outer edge at x = 67 mm!
    let rx_tube = 5.0;
    let ry_tube = 5.5;
    let m_steps = 18usize;

    let mut handle_rings: Vec<[V3; 8]> = Vec::with_capacity(m_steps + 1);
    handle_rings.push(upper_port);
    for s in 1..m_steps {
        let u = s as f64 / m_steps as f64; // 0 -> 1 from upper port to lower port
        let phi = PI * 0.5 - PI * u; // +pi/2 (top) -> 0 (outermost) -> -pi/2 (bottom)
        let cx = r_out + x_reach * phi.cos().powf(0.85);
        let cz = z_mid + z_rad * phi.sin();
        // Smooth outward normal in XZ plane rotating from +Z (u=0) -> +X (u=0.5) -> -Z (u=1)
        let n_ang_xz = PI * 0.5 - PI * u;
        let nx = n_ang_xz.cos();
        let nz = n_ang_xz.sin();
        let mut ring = [[0f32; 3]; 8];
        for (j, &(by, bn)) in profile.iter().enumerate() {
            let y = by * ry_tube;
            let x = cx + bn * rx_tube * nx;
            let z = cz + bn * rx_tube * nz;
            ring[j] = [x as f32, y as f32, z as f32];
        }
        handle_rings.push(ring);
    }
    handle_rings.push(lower_port);

    for s in 0..m_steps {
        for j in 0..8 {
            let jn = (j + 1) % 8;
            let (a0, b0, b1, a1) = (
                handle_rings[s][j],
                handle_rings[s][jn],
                handle_rings[s + 1][jn],
                handle_rings[s + 1][j],
            );
            soup.push([a0, b0, b1]);
            soup.push([a0, b1, a1]);
        }
    }

    // Bottom face (z = 0), top rim (z = 95), inner cavity wall (z = 8..95), inner floor (z = 8)
    let outer_2d = circle_loop(0.0, 0.0, r_out, n_ang);
    let inner_2d = circle_loop(0.0, 0.0, r_in, n_ang);
    soup.extend(triangulate_2d_with_holes(&outer_2d, &[], 0.0, false));
    soup.extend(extrude_wall(&inner_2d, floor_z as f32, height as f32, false));
    soup.extend(triangulate_2d_with_holes(&inner_2d, &[], floor_z as f32, true));
    for i in 0..n_ang {
        let j = (i + 1) % n_ang;
        let o0 = [outer_2d[i][0] as f32, outer_2d[i][1] as f32, height as f32];
        let o1 = [outer_2d[j][0] as f32, outer_2d[j][1] as f32, height as f32];
        let i1 = [inner_2d[j][0] as f32, inner_2d[j][1] as f32, height as f32];
        let i0 = [inner_2d[i][0] as f32, inner_2d[i][1] as f32, height as f32];
        soup.push([o0, o1, i1]);
        soup.push([o0, i1, i0]);
    }

    Mesh::from_soup(&soup)
}

// ---------------------------------------------------------------------------
// Real Cluttered Room Geometry (Table at z = 0, Walls 1.8-3.0 m, Desk Clutter)
// ---------------------------------------------------------------------------

fn build_room_scene() -> Mesh {
    let mut soup = Vec::new();
    // Large workbench / desk surface at z = 0 (2.0m x 2.0m, 30mm thick slab)
    soup.extend(shapes::cuboid([-1000., -1000., -30.], [1000., 1000., 0.]));
    // Background room walls 1.8m - 2.8m behind the object (inward-facing interior faces)
    // West wall at x = -2100 mm
    soup.extend(shapes::cuboid([-2200., -2400., -750.], [-2100., 2800., 2400.]));
    // East wall at x = +2400 mm
    soup.extend(shapes::cuboid([2400., -2400., -750.], [2500., 2800., 2400.]));
    // South wall at y = -1900 mm
    soup.extend(shapes::cuboid([-2200., -2000., -750.], [2500., -1900., 2400.]));
    // North wall at y = +2700 mm
    soup.extend(shapes::cuboid([-2200., 2700., -750.], [2500., 2800., 2400.]));
    // Ceiling at z = 2400 mm
    soup.extend(shapes::cuboid([-2200., -2000., 2400.], [2500., 2800., 2450.]));

    // Nearby clutter blocks resting on the desk at z = 0
    soup.extend(shapes::cuboid([220., 160., 0.], [340., 260., 38.]));
    soup.extend(shapes::cuboid([-340., 150., 0.], [-230., 240., 95.]));
    soup.extend(shapes::cuboid([-270., -310., 0.], [-170., -210., 65.]));
    soup.extend(shapes::cuboid([210., -275., 0.], [300., -185., 52.]));
    Mesh::from_soup(&soup)
}

// ---------------------------------------------------------------------------
// Realistic Handheld Ray-Tracing & Sensor Noise Simulator
// ---------------------------------------------------------------------------

struct SimConfig {
    seed: u64,
    arkit: bool,
    width: usize,
    height: usize,
    fx: f64,
    fy: f64,
    orbit_radius_mm: f64,
    main_ring_frames: usize,
    mid_ring_frames: usize,
    high_ring_frames: usize,
    /// Padding around object for scan bounds in mm (XY, Z_below_table, Z_above_obj)
    bounds_pad_mm: [f64; 3],
}

impl SimConfig {
    fn standard(seed: u64, arkit: bool, orbit_radius_mm: f64) -> Self {
        Self {
            seed,
            arkit,
            width: 192,
            height: 144,
            fx: 210.0,
            fy: 210.0,
            orbit_radius_mm,
            main_ring_frames: 20,
            mid_ring_frames: 16,
            high_ring_frames: 14,
            // Loose real-world bounds that include the desk surface inside bounds!
            bounds_pad_mm: [50.0, 25.0, 45.0],
        }
    }
}

fn ray_hit_normal(mesh: &Mesh, bvh: &Bvh, o: V3, d: V3, max_t: f32) -> Option<(f32, V3)> {
    let t = bvh.hit(mesh, o, d, max_t)?;
    let p = [o[0] + d[0] * t, o[1] + d[1] * t, o[2] + d[2] * t];
    let n = bvh
        .nearest_hit(mesh, p, 2.0)
        .map_or([0., 0., 1.], |h| h.normal);
    Some((t, n))
}

fn simulate_capture(
    gt: &Mesh,
    room: &Mesh,
    cfg: &SimConfig,
    dir: &Path,
) -> Manifest {
    let obj_bvh = Bvh::new(gt);
    let room_bvh = Bvh::new(room);
    let (lo, hi) = gt.bounds();
    let target_mm = [
        0.5 * (lo[0] + hi[0]) as f64,
        0.5 * (lo[1] + hi[1]) as f64,
        (0.45 * hi[2] as f64).max(4.0),
    ];

    let mut rng = Rng::new(cfg.seed);
    let mut poses_true: Vec<Pose> = Vec::new();

    // Ring 1: Imperfect human 360 deg walk-around (~29 deg, uneven speed, subtle hand bobbing)
    for i in 0..cfg.main_ring_frames {
        let base_a = TAU * i as f64 / cfg.main_ring_frames as f64;
        let a = base_a + 0.11 * (2.0 * base_a + 0.4).sin() + rng.range(-0.025, 0.025);
        let elev = (29.0 + 4.0 * (3.0 * base_a).sin() + rng.range(-2.0, 2.0)).to_radians();
        let rad = cfg.orbit_radius_mm * (1.0 + 0.05 * (base_a + 1.1).cos() + rng.range(-0.02, 0.02));
        let eye_mm = [
            target_mm[0] + rad * elev.cos() * a.cos(),
            target_mm[1] + rad * elev.cos() * a.sin(),
            (target_mm[2] + rad * elev.sin()).max(115.0),
        ];
        poses_true.push(look_at(v_scale(eye_mm, 0.001), v_scale(target_mm, 0.001)));
    }

    // Ring 2: Mid-high ring (~57 deg) capturing sloped duct bores, steps, and upper walls
    for i in 0..cfg.mid_ring_frames {
        let base_a = TAU * (i as f64 + 0.25) / cfg.mid_ring_frames as f64;
        let a = base_a + 0.09 * (2.0 * base_a + 1.0).sin() + rng.range(-0.03, 0.03);
        let elev = (57.0 + 3.5 * (2.0 * base_a).sin() + rng.range(-2.0, 2.0)).to_radians();
        let rad = cfg.orbit_radius_mm * (0.98 + rng.range(-0.03, 0.03));
        let eye_mm = [
            target_mm[0] + rad * elev.cos() * a.cos(),
            target_mm[1] + rad * elev.cos() * a.sin(),
            (target_mm[2] + rad * elev.sin()).max(195.0),
        ];
        poses_true.push(look_at(v_scale(eye_mm, 0.001), v_scale(target_mm, 0.001)));
    }

    // Ring 3: Overhead ring (~74 deg) looking straight down into bores, mug cavity, and camera plateau
    for i in 0..cfg.high_ring_frames {
        let base_a = TAU * (i as f64 + 0.5) / cfg.high_ring_frames as f64;
        let a = base_a + 0.08 * (2.0 * base_a).cos() + rng.range(-0.03, 0.03);
        let elev = (74.0 + 3.5 * (2.0 * base_a).sin() + rng.range(-2.0, 2.0)).to_radians();
        let rad = cfg.orbit_radius_mm * (0.95 + rng.range(-0.03, 0.03));
        let eye_mm = [
            target_mm[0] + rad * elev.cos() * a.cos(),
            target_mm[1] + rad * elev.cos() * a.sin(),
            (target_mm[2] + rad * elev.sin()).max(260.0),
        ];
        poses_true.push(look_at(v_scale(eye_mm, 0.001), v_scale(target_mm, 0.001)));
    }

    let k = Intrinsics {
        width: cfg.width,
        height: cfg.height,
        fx: cfg.fx,
        fy: cfg.fy,
        cx: (cfg.width as f64 - 1.0) * 0.5,
        cy: (cfg.height as f64 - 1.0) * 0.5,
    };
    let n_px = k.width * k.height;
    let mut keyframes = Vec::with_capacity(poses_true.len());
    let mut files = Vec::new();
    let unit_mm = if cfg.arkit { 0.2 } else { 1.0 };

    for (idx, true_pose) in poses_true.iter().enumerate() {
        let r_true = fusion::rotation(true_pose.quaternion_xyzw);
        let eye_mm = v_scale(true_pose.translation_m, 1000.0);
        let eye_f32 = eye_mm.map(|x| x as f32);

        // 1. Exact ray-tracing against ground-truth object + room scene
        let mut z_clean = vec![0.0f64; n_px];
        let mut cos_inc = vec![1.0f64; n_px];
        let mut hit_obj = vec![false; n_px];

        for py in 0..k.height {
            let ry = (py as f64 - k.cy) / k.fy;
            for px in 0..k.width {
                let rx = (px as f64 - k.cx) / k.fx;
                let ray_len = (rx * rx + ry * ry + 1.0).sqrt();
                let dir_cam = [rx / ray_len, ry / ray_len, 1.0 / ray_len];
                let dir_w = fusion::apply(r_true, dir_cam);
                let dir_f32 = dir_w.map(|x| x as f32);

                let obj_hit = ray_hit_normal(gt, &obj_bvh, eye_f32, dir_f32, 6000.0);
                let room_max = obj_hit.map_or(6000.0, |(t, _)| t);
                let room_hit = ray_hit_normal(room, &room_bvh, eye_f32, dir_f32, room_max);

                let (t_hit, n_hit, is_obj) = match (obj_hit, room_hit) {
                    (_, Some((tr, nr))) => (tr as f64, nr.map(f64::from), false),
                    (Some((to, no)), None) => (to as f64, no.map(f64::from), true),
                    (None, None) => continue,
                };
                let i = px + py * k.width;
                z_clean[i] = t_hit / ray_len;
                cos_inc[i] = v_dot(dir_w, n_hit).abs().clamp(0.0, 1.0);
                hit_obj[i] = is_obj;
            }
        }

        // 2. Apply realistic LiDAR/ToF sensor imperfections:
        //    - Flying edge pixels (interpolated depth across sharp silhouettes)
        //    - Gaussian depth noise sigma = 1.5-3.0 mm increasing with z^2
        //    - 4% random depth dropouts
        //    - Low-confidence noisy boundary pixels (ARKit 0/1, ARCore < 128)
        let mut depth_u16 = Vec::with_capacity(n_px * 2);
        let mut conf_u8 = Vec::with_capacity(n_px);

        for py in 0..k.height {
            for px in 0..k.width {
                let i = px + py * k.width;
                let z0 = z_clean[i];
                if z0 <= 0.0 || rng.next_f64() < 0.04 {
                    depth_u16.extend_from_slice(&0u16.to_le_bytes());
                    conf_u8.push(0u8);
                    continue;
                }

                // Detect sharp silhouette boundary vs 4-neighbors
                let mut far_nb = None;
                let mut max_jump = 0.0f64;
                for j in [
                    (px > 0).then(|| i - 1),
                    (px + 1 < k.width).then(|| i + 1),
                    (py > 0).then(|| i - k.width),
                    (py + 1 < k.height).then(|| i + k.width),
                ]
                .into_iter()
                .flatten()
                {
                    let zn = z_clean[j];
                    if zn > 0.0 {
                        let jump = (z0 - zn).abs();
                        if jump > 25.0 && jump > max_jump {
                            max_jump = jump;
                            far_nb = Some(zn);
                        }
                    }
                }

                let mut z_noisy = z0;
                let mut is_flying = false;
                if let Some(z_other) = far_nb {
                    if rng.next_f64() < 0.65 {
                        let alpha = rng.range(0.15, 0.85);
                        z_noisy = alpha * z0 + (1.0 - alpha) * z_other;
                        is_flying = true;
                    }
                }

                let z_m = z_noisy / 1000.0;
                // Gaussian sigma = 1.6..2.8 mm at 0.35-0.45 m, growing with z^2 at wall distances
                let mut sigma_mm = (1.5 + 1.15 * (z_m / 0.45).powi(2)).min(35.0);
                if cos_inc[i] < 0.35 {
                    sigma_mm *= 1.45;
                }
                if is_flying {
                    sigma_mm *= 2.0;
                }
                z_noisy += rng.gauss() * sigma_mm;

                // Confidence generation (ARKit 0/1/2 vs ARCore 0..255)
                let conf = if is_flying {
                    if cfg.arkit {
                        if rng.next_f64() < 0.7 { 0 } else { 1 }
                    } else {
                        rng.range(20.0, 120.0) as u8
                    }
                } else if far_nb.is_some() || cos_inc[i] < 0.32 {
                    // Noisy grazing / boundary pixels
                    z_noisy += rng.gauss() * 1.2;
                    if cfg.arkit {
                        if rng.next_f64() < 0.25 { 0 } else { 1 }
                    } else {
                        rng.range(70.0, 155.0) as u8
                    }
                } else if hit_obj[i] || z0 < 1200.0 {
                    if cfg.arkit {
                        if rng.next_f64() < 0.92 { 2 } else { 1 }
                    } else {
                        rng.range(205.0, 255.0) as u8
                    }
                } else {
                    // Distant room walls
                    if cfg.arkit { 1 } else { rng.range(140.0, 210.0) as u8 }
                };

                let q = if z_noisy > 10.0 {
                    (z_noisy / unit_mm).round().clamp(1.0, (u16::MAX - 1) as f64) as u16
                } else {
                    0u16
                };
                depth_u16.extend_from_slice(&q.to_le_bytes());
                conf_u8.push(conf);
            }
        }

        // 3. Handheld pose jitter (+/-0.8 mm translation, +/-0.25 deg rotation + subtle loop drift)
        let phase = TAU * idx as f64 / poses_true.len() as f64;
        let drift_t = [
            0.00035 * phase.sin() + rng.gauss().clamp(-2.0, 2.0) * 0.0004,
            0.00035 * phase.cos() + rng.gauss().clamp(-2.0, 2.0) * 0.0004,
            0.00025 * (2.0 * phase).sin() + rng.gauss().clamp(-2.0, 2.0) * 0.00035,
        ];
        let drift_r = euler_quat(
            (0.08 * phase.sin() + rng.gauss().clamp(-2.0, 2.0) * 0.12).to_radians(),
            (0.08 * phase.cos() + rng.gauss().clamp(-2.0, 2.0) * 0.12).to_radians(),
            (0.10 * (2.0 * phase).sin() + rng.gauss().clamp(-2.0, 2.0) * 0.12).to_radians(),
        );
        let reported_pose = Pose {
            translation_m: v_add(true_pose.translation_m, drift_t),
            quaternion_xyzw: quat_mul(true_pose.quaternion_xyzw, drift_r),
        };

        let d_name = format!("f{:06}.d16", idx + 1);
        let c_name = format!("f{:06}.c8", idx + 1);
        fs::write(dir.join(&d_name), &depth_u16).unwrap();
        fs::write(dir.join(&c_name), &conf_u8).unwrap();
        files.push(Asset {
            path: d_name.clone(),
            bytes: depth_u16.len() as u64,
            sha256: "0".repeat(64),
        });
        files.push(Asset {
            path: c_name.clone(),
            bytes: conf_u8.len() as u64,
            sha256: "0".repeat(64),
        });
        keyframes.push(Frame {
            time_us: (idx as u64 + 1) * 100_000,
            tracking: "normal".into(),
            camera_to_world: Some(reported_pose),
            depth: Some(Depth {
                path: d_name,
                time_us: (idx as u64 + 1) * 100_000,
                source: if cfg.arkit { "lidar".into() } else { "arcore_raw_depth".into() },
                intrinsics: k.clone(),
                encoding: "u16le_z".into(),
                unit_mm,
                confidence: Some(Confidence {
                    path: c_name,
                    encoding: if cfg.arkit { "arkit_012".into() } else { "u8_255".into() },
                }),
            }),
            rgb: None,
            gravity: Some([0., 0., -1.]),
            angular_speed_rad_s: Some(0.35),
            pressure_pa: None,
        });
    }

    let bounds = Bounds {
        min: [
            (lo[0] as f64 - cfg.bounds_pad_mm[0]) * 0.001,
            (lo[1] as f64 - cfg.bounds_pad_mm[0]) * 0.001,
            (lo[2] as f64 - cfg.bounds_pad_mm[1]) * 0.001,
        ],
        max: [
            (hi[0] as f64 + cfg.bounds_pad_mm[0]) * 0.001,
            (hi[1] as f64 + cfg.bounds_pad_mm[0]) * 0.001,
            (hi[2] as f64 + cfg.bounds_pad_mm[2]) * 0.001,
        ],
    };

    Manifest {
        schema_version: 1,
        capture_id: "00000000000040008000000000000099".into(),
        captured_at: "2026-12-31T12:00:00Z".into(),
        device: Device {
            platform: if cfg.arkit { "ios".into() } else { "android".into() },
            model: if cfg.arkit { "iPhone16,2".into() } else { "Pixel 9 Pro".into() },
            os_version: "18.0".into(),
        },
        sensors: vec![if cfg.arkit {
            "lidar".into()
        } else {
            "arcore_raw_depth".into()
        }],
        mode: "object".into(),
        build_goal: "clone_mesh".into(),
        prompt: "Reconstruct scanned object 1:1.".into(),
        world: "right_handed_m".into(),
        gravity: Some([0., 0., -1.]),
        bounds,
        caliper: None,
        coverage: Coverage {
            azimuth_bins: 12,
            elevation_bins: 2,
            hits: vec![3; 24],
            valid_depth_fraction: Some(0.92),
            tracking_fraction: Some(1.0),
        },
        keyframes,
        meshes: vec![],
        files,
        fit: None,
    }
}

struct EvalResult {
    name: String,
    gt_size: V3,
    rec_size: V3,
    delta_size: V3,
    mean_mm: f64,
    p95_mm: f64,
    within05_pct: f64,
    within10_pct: f64,
    obs_mean_mm: f64,
    obs_within05_pct: f64,
    watertight: bool,
    no_self_intersect: bool,
    mesh_ok: bool,
    print_ok: bool,
    plane_detected: bool,
    synthetic_tris: usize,
    voxel_h: f64,
    print_issues: Vec<String>,
}

fn run_audit_pair(
    reference_mesh: &Mesh,
    support: &[u8],
    candidate_mesh: &Mesh,
    off: V3,
    synthetic: Option<&[u8]>,
) -> (Value, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let policy = audit::Policy {
        calibration: fusion::Calibration {
            origin_m: [0.; 3],
            rotation: fusion::rotation([0., 0., 0., 1.]),
            mm_per_m: 1000.,
            settle_mm: [0.; 3],
        },
        fit: None,
        uncertainty_mm: Some(0.1),
        evidence: true,
        anchors: vec![],
    };
    reference_mesh.save_stl(&d.join("observed.stl")).unwrap();
    candidate_mesh.save_stl(&d.join("model.stl")).unwrap();
    fs::write(d.join("transforms.json"), serde_json::to_vec(&policy).unwrap()).unwrap();
    fs::write(d.join("support.bin"), support).unwrap();
    let direct = if let Some(syn) = synthetic {
        fs::write(d.join("synthetic.bin"), syn).unwrap();
        true
    } else {
        false
    };
    let report = audit::run(d, d, candidate_mesh, off, direct, "heat", &CancellationToken::new()).unwrap();
    let heatmap = fs::read(d.join("audit_heatmap.bin")).unwrap();
    assert_eq!(&heatmap[..4], b"PLHA");
    assert_eq!(heatmap.len(), 80 + candidate_mesh.t.len() * 15);
    (report, heatmap)
}

fn evaluate_object(name: &str, mut gt: Mesh, room: &Mesh, cfg: &SimConfig) -> EvalResult {
    gt.settle();
    assert!(cleanup::closed(&gt), "{name} ground truth must be watertight");
    assert!(
        !cleanup::self_intersection(&gt, &Bvh::new(&gt)),
        "{name} ground truth must not self-intersect"
    );

    let tmp = tempfile::tempdir().unwrap();
    let manifest = simulate_capture(&gt, room, cfg, tmp.path());
    let cal = fusion::Calibration::new(&manifest);
    let mut field = fusion::fuse(&manifest, tmp.path(), &cal, &CancellationToken::new()).unwrap();

    // Match scan/mod.rs reconstruct() weld + settle flow
    field.mesh.settle();
    let soup = field.mesh.t.iter().map(|t| field.mesh.tri(t)).collect::<Vec<_>>();
    let (frozen, kept) = Mesh::from_soup_kept(&soup);
    field.support = kept.iter().map(|&i| field.support[i as usize]).collect();
    field.mesh = frozen;
    let _ = &cal;

    let mut clean = cleanup::clean(&field.mesh, field.h as f32, false, &[]).unwrap();
    let (clo, chi) = clean.mesh.bounds();
    let clean_off = [(clo[0] + chi[0]) / 2.0, (clo[1] + chi[1]) / 2.0, clo[2]];
    clean.mesh.settle();

    // Round-trip through STL just like production Plinth does
    let stl_path = tmp.path().join("clean.stl");
    clean.mesh.save_stl(&stl_path).unwrap();
    let rec = Mesh::load(&stl_path).unwrap();

    let watertight = cleanup::closed(&rec);
    let no_self_intersect = !cleanup::self_intersection(&rec, &Bvh::new(&rec));
    if !watertight {
        let e = cleanup::edges(&rec);
        let open = e.values().filter(|v| v.len() == 1).count();
        let crowded = e.values().filter(|v| v.len() > 2).count();
        let mut flipped = 0usize;
        for list in e.values() {
            if let [(_, d0), (_, d1)] = list[..] {
                if d0 == d1 {
                    flipped += 1;
                }
            }
        }
        let open_verts: Vec<V3> = e
            .iter()
            .filter(|(_, v)| v.len() == 1)
            .map(|(&(a, _), _)| rec.v[a as usize])
            .collect();
        let z_min_open = open_verts.iter().map(|p| p[2]).fold(f32::INFINITY, f32::min);
        let z_max_open = open_verts.iter().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max);
        println!(
            "   [DIAG {name}] not closed: tris={}, verts={}, vol={:.1}, open_edges={open} (z={z_min_open:.1}..{z_max_open:.1}), crowded={crowded}, flipped={flipped}, size={:?}, obs_tris={}",
            rec.t.len(), rec.v.len(), rec.volume().0, rec.size(), field.mesh.t.len()
        );
    }

    // Audit 1: Clean reconstructed model vs exact Ground-Truth mesh
    let (gt_report, _) = run_audit_pair(&gt, &vec![1u8; gt.t.len()], &rec, [0.; 3], None);
    let sym = &gt_report["raw"]["symmetric"];
    let mean_mm = sym["meanMm"].as_f64().unwrap();
    let p95_mm = sym["p95Mm"].as_f64().unwrap();
    let within05_pct = sym["within05Pct"].as_f64().unwrap();
    let within10_pct = sym["within10Pct"].as_f64().unwrap();

    // Audit 2: Clean reconstructed model vs Observed TSDF mesh (direct mode with synthetic bottom cap)
    let (obs_report, obs_heat) = run_audit_pair(
        &field.mesh,
        &field.support,
        &clean.mesh,
        clean_off,
        Some(&clean.synthetic),
    );
    let obs_sym = &obs_report["raw"]["symmetric"];
    let obs_mean_mm = obs_sym["meanMm"].as_f64().unwrap();
    let obs_within05_pct = obs_sym["within05Pct"].as_f64().unwrap();
    // Verify synthetic cap corners are flagged (2 | 4 = 6) in PLHA heatmap
    let syn_count = clean.synthetic.iter().filter(|&&s| s == 1).count();
    if syn_count > 0 {
        let flags_offset = 80 + clean.mesh.t.len() * 12;
        let flagged = obs_heat[flags_offset..].iter().filter(|&&f| f == 6).count();
        assert_eq!(flagged, syn_count * 3, "{name}: synthetic PLHA flags mismatch");
    }

    // Plinth mesh & printability checks (264 x 264 x 270 mm bed, 0.4 mm nozzle)
    let bed = Bed {
        size: [264.0, 264.0, 270.0],
        nozzle: 0.4,
    };
    let m_checks = checks::mesh_checks(&rec);
    let (p_checks, _stats) = checks::print_checks(&rec, bed, false);
    let mesh_ok = !checks::failed(&m_checks);
    let print_ok = !checks::failed(&p_checks);
    let mut print_issues = Vec::new();
    for c in m_checks.iter().chain(&p_checks) {
        if c.level == Level::Fail {
            print_issues.push(format!("{}: {}", c.name, c.detail));
        }
    }

    let gt_size = gt.size();
    let rec_size = rec.size();
    let delta_size = sub(rec_size, gt_size);

    EvalResult {
        name: name.into(),
        gt_size,
        rec_size,
        delta_size,
        mean_mm,
        p95_mm,
        within05_pct,
        within10_pct,
        obs_mean_mm,
        obs_within05_pct,
        watertight,
        no_self_intersect,
        mesh_ok,
        print_ok,
        plane_detected: field.plane,
        synthetic_tris: syn_count,
        voxel_h: field.h,
        print_issues,
    }
}

#[test]
fn real_room_four_objects_full_reconstruction() {
    let room = build_room_scene();
    let cases = [
        (
            "iPhone 16 Pro Max",
            gt_iphone_16_pro_max(),
            SimConfig::standard(101, true, 360.0),
        ),
        (
            "Audi Intake Duct",
            gt_audi_intake_duct(),
            SimConfig::standard(202, true, 410.0),
        ),
        (
            "Stepped Bracket",
            gt_stepped_bracket(),
            SimConfig::standard(303, false, 350.0),
        ),
        (
            "Sculpted Mug",
            gt_sculpted_mug(),
            SimConfig::standard(404, false, 390.0),
        ),
    ];

    let mut results = Vec::new();
    for (name, gt, cfg) in cases {
        results.push(evaluate_object(name, gt, &room, &cfg));
    }

    println!("\n================================================================================================================================");
    println!(
        "{:<19} | {:<21} | {:<21} | {:<21} | {:>6} | {:>6} | {:>6} | {:<10} | {:<10}",
        "Object", "Ground Truth (mm)", "Reconstructed (mm)", "dX / dY / dZ (mm)", "Mean", "P95", "<1mm%", "Watertight", "Printable"
    );
    println!("--------------------------------------------------------------------------------------------------------------------------------");
    for r in &results {
        println!(
            "{:<19} | {:5.1} x {:5.1} x {:5.1} | {:5.1} x {:5.1} x {:5.1} | {:+5.2}/{:+5.2}/{:+5.2} | {:6.3} | {:6.3} | {:5.1}% | {:<10} | {:<10}",
            r.name,
            r.gt_size[0], r.gt_size[1], r.gt_size[2],
            r.rec_size[0], r.rec_size[1], r.rec_size[2],
            r.delta_size[0], r.delta_size[1], r.delta_size[2],
            r.mean_mm,
            r.p95_mm,
            r.within10_pct,
            if r.watertight && r.no_self_intersect { "YES" } else if r.watertight { "CLOSED*" } else { "NO" },
            if r.mesh_ok && r.print_ok { "PASS" } else { "FAIL" },
        );
        if !r.print_issues.is_empty() {
            println!("   issues: {:?}", r.print_issues);
        }
        println!(
            "   detail: h={:.2}mm, table={}, syn_tris={}, within0.5mm={:.1}%, obs_mean={:.3}mm, obs_<0.5mm={:.1}%",
            r.voxel_h, r.plane_detected, r.synthetic_tris, r.within05_pct, r.obs_mean_mm, r.obs_within05_pct
        );
    }
    println!("================================================================================================================================\n");

    for r in &results {
        assert!(r.plane_detected, "{}: failed to detect supporting table plane", r.name);
        assert!(r.watertight, "{}: reconstructed mesh is not watertight/manifold", r.name);
        assert!(r.no_self_intersect, "{}: reconstructed mesh has self-intersections", r.name);
        assert!(r.mesh_ok, "{}: failed mesh checks: {:?}", r.name, r.print_issues);
        assert!(r.print_ok, "{}: failed print checks: {:?}", r.name, r.print_issues);
        assert!(r.synthetic_tris > 0, "{}: bottom cap was not marked synthetic", r.name);
        assert!(
            r.delta_size.iter().all(|&d| d.abs() <= 2.5),
            "{}: dimension delta too large: {:?}",
            r.name,
            r.delta_size
        );
        assert!(r.mean_mm <= 1.0, "{}: mean error too high: {:.3} mm", r.name, r.mean_mm);
        assert!(r.p95_mm <= 2.2, "{}: p95 error too high: {:.3} mm", r.name, r.p95_mm);
        assert!(
            r.obs_mean_mm <= 0.35 && r.obs_within05_pct >= 90.0,
            "{}: clean vs observed audit degraded: mean={:.3}mm, <0.5mm={:.1}%",
            r.name,
            r.obs_mean_mm,
            r.obs_within05_pct
        );
    }
}

#[test]
fn loose_room_bounds_with_desk_and_clutter_stays_tight_and_accurate() {
    let room = build_room_scene();
    let gt = gt_iphone_16_pro_max();
    let mut cfg = SimConfig::standard(505, true, 370.0);
    // Deliberately HUGE bounds covering the desk AND surrounding clutter blocks!
    cfg.bounds_pad_mm = [360.0, 80.0, 220.0];
    let r = evaluate_object("iPhone (Huge Bounds)", gt, &room, &cfg);
    println!(
        "Huge-bounds test: size={:.1}x{:.1}x{:.1}mm, delta={:+.2}/{:+.2}/{:+.2}mm, mean={:.3}mm, p95={:.3}mm, h={:.2}mm, watertight={}, print={}",
        r.rec_size[0], r.rec_size[1], r.rec_size[2],
        r.delta_size[0], r.delta_size[1], r.delta_size[2],
        r.mean_mm, r.p95_mm, r.voxel_h, r.watertight, r.print_ok
    );
    assert!(r.plane_detected);
    assert!(r.voxel_h < 1.5, "huge bounds blew up voxel size h={}", r.voxel_h);
    assert!(r.watertight && r.no_self_intersect && r.mesh_ok && r.print_ok);
    assert!(r.delta_size.iter().all(|&d| d.abs() <= 2.5), "{:?}", r.delta_size);
    assert!(r.mean_mm <= 1.0, "mean={}", r.mean_mm);
}

#[test]
fn through_bore_stays_open_after_tabletop_closure() {
    let room = build_room_scene();
    let gt = gt_audi_intake_duct();
    let cfg = SimConfig::standard(606, true, 410.0);
    let tmp = tempfile::tempdir().unwrap();
    let manifest = simulate_capture(&gt, &room, &cfg, tmp.path());
    let cal = fusion::Calibration::new(&manifest);
    let mut field = fusion::fuse(&manifest, tmp.path(), &cal, &CancellationToken::new()).unwrap();
    field.mesh.settle();
    let mut clean = cleanup::clean(&field.mesh, field.h as f32, false, &[]).unwrap();
    clean.mesh.settle();

    assert!(cleanup::closed(&clean.mesh), "duct must be watertight");
    // Cast a vertical ray straight down through the curved 45 mm bore centerline
    let bvh = Bvh::new(&clean.mesh);
    assert!(
        !cleanup::self_intersection(&clean.mesh, &bvh),
        "duct must have zero self-intersections"
    );
    let hit = bvh.hit(&clean.mesh, [0.0, 0.0, 100.0], [0.0, 0.0, -1.0], 120.0);
    assert!(
        hit.is_none(),
        "45 mm vertical through-bore was accidentally sealed at dist={hit:?}!"
    );
}
