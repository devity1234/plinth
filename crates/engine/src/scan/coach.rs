use super::{http::*, schema::*};
use crate::{agents, store::Shared};
use axum::{
    extract::{Multipart, Path, State},
    response::IntoResponse,
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
const INSTRUCTIONS: &str = include_str!("../../runtime/scan_coach.md");
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Telemetry {
    seq: u64,
    time_us: u64,
    coverage: Coverage,
    tracking: String,
    depth_median_mm: Option<f64>,
    angular_speed_rad_s: Option<f64>,
    gravity: Option<D>,
    pressure_pa: Option<f64>,
    blur_fraction: Option<f64>,
    occlusion_fraction: Option<f64>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Advice {
    completeness: u8,
    quality: u8,
    missing_angles: Vec<String>,
    warnings: Vec<String>,
    coaching_tip: String,
    ready_to_finish: bool,
}
impl Advice {
    fn valid(&self) -> bool {
        self.completeness <= 100
            && self.quality <= 100
            && self.missing_angles.len() <= 32
            && self.warnings.len() <= 32
            && self
                .warnings
                .iter()
                .chain(&self.missing_angles)
                .all(|s| s.chars().count() <= 160)
            && self.coaching_tip.chars().count() <= 320
            && !self.coaching_tip.trim().is_empty()
    }
}
fn local(t: &Telemetry) -> Api<Advice> {
    let c = &t.coverage;
    if !c.valid()
        || !tracking(&t.tracking)
        || t.time_us > 86400000000
        || t.gravity.is_some_and(|v| !gravity(v))
        || t.pressure_pa.is_some_and(|x| x <= 0. || x > 200000.)
        || t.depth_median_mm.is_some_and(|x| x <= 0. || x > 1e6)
        || t.angular_speed_rad_s.is_some_and(|x| !(0.0..=1000.).contains(&x))
        || [t.blur_fraction, t.occlusion_fraction]
            .into_iter()
            .flatten()
            .any(|x| !(0.0..=1.).contains(&x))
    {
        return Err(err(422, "INVALID_TELEMETRY"));
    }
    let completeness = (100 * c.hits.iter().filter(|&&v| v >= 2).count() / c.hits.len()) as u8;
    let mut missing = vec![];
    for (i, _) in c.hits.iter().enumerate().filter(|(_, v)| **v < 2).take(32) {
        let (a, e) = (i % c.azimuth_bins, i / c.azimuth_bins);
        let az = |x| 360 * x / c.azimuth_bins;
        let el = |x| ((180 * x / c.elevation_bins) as i32) - 90;
        missing.push(format!("az{}-{}/el{}-{}", az(a), az(a + 1), el(e), el(e + 1)));
    }
    let mut warnings = vec![];
    let mut score = 0.;
    let mut weights = 0.;
    for (w, x, name) in [
        (4., c.tracking_fraction, "tracking"),
        (3., c.valid_depth_fraction, "depth"),
        (2., t.blur_fraction.map(|v| 1. - v), "sharpness"),
        (1., t.occlusion_fraction.map(|v| 1. - v), "visibility"),
    ] {
        if let Some(v) = x {
            score += v * w;
            weights += w;
            if v < 0.7 {
                warnings.push(format!("Low {name}"));
            }
        } else {
            warnings.push(format!("Missing {name} evidence"))
        }
    }
    let quality = if weights > 0. {
        (100. * score / weights).round() as u8
    } else {
        0
    };
    let stable = t.tracking == "normal" && t.angular_speed_rad_s.is_none_or(|x| x <= 1.);
    if !stable {
        warnings.push("Pause until tracking stabilizes".into());
    }
    let ready = stable
        && quality >= 80
        && completeness >= 90
        && c.tracking_fraction.is_some_and(|v| v >= 0.85)
        && c.valid_depth_fraction.is_some_and(|v| v >= 0.7);
    let tip = if !stable {
        "Hold the device still and keep the object in view.".into()
    } else if let Some(first) = missing.first() {
        format!("Move slowly toward {first} and hold for two clear views.")
    } else if !ready {
        "Improve lighting and keep the subject centered for another steady pass.".into()
    } else {
        "Check hidden edges and the underside before finishing.".into()
    };
    Ok(Advice {
        completeness,
        quality,
        missing_angles: missing,
        warnings,
        coaching_tip: tip,
        ready_to_finish: ready,
    })
}
#[derive(Default)]
pub(super) struct Cache {
    last: Option<Instant>,
    calls: usize,
    result: Option<(u64, [u8; 32], Advice, String)>,
}
fn reply(seq: u64, a: &Advice, source: &str) -> axum::response::Response {
    (
        [("x-coach-source", source.to_owned()), ("x-coach-seq", seq.to_string())],
        Json(a),
    )
        .into_response()
}
pub(super) async fn analyze(
    State(app): State<Shared>,
    Extension(a): Extension<Access>,
    Path(sid): Path<String>,
    mut form: Multipart,
) -> Api {
    let session = a.session(&app, &sid)?;
    let mut cache = session.coaching.try_lock().map_err(|_| err(429, "COACH_BUSY"))?;
    let (allowed, pick, dir) = session.coaching(&app);
    let mut telemetry = None;
    let mut images = vec![];
    let mut sha = Sha256::new();
    while let Some(field) = form.next_field().await.map_err(|_| bad())? {
        let name = field.name().unwrap_or_default().to_string();
        let bytes = field.bytes().await.map_err(|_| bad())?;
        sha.update((bytes.len() as u64).to_le_bytes());
        sha.update(&bytes);
        match name.as_str() {
            "telemetry" if telemetry.is_none() && bytes.len() <= 65536 => {
                telemetry = Some(serde_json::from_slice::<Telemetry>(&bytes).map_err(|_| bad())?)
            }
            "snapshot" if images.len() < 3 => {
                photo(&bytes, None).map_err(|_| err(422, "INVALID_IMAGE"))?;
                images.push(bytes);
            }
            _ => return Err(bad()),
        }
    }
    let t = telemetry.ok_or_else(bad)?;
    if images.is_empty() {
        return Err(bad());
    }
    let digest: [u8; 32] = sha.finalize().into();
    if let Some((seq, hash, advice, source)) = &cache.result {
        if *seq == t.seq && *hash == digest {
            return Ok(reply(t.seq, advice, source));
        }
        if *seq >= t.seq {
            return Err(err(409, "STALE_TELEMETRY"));
        }
    }
    let mut advice = local(&t)?;
    let mut source = "local";
    // A lost HTTP response or a cancelled provider must also erase sanitized images.
    struct Pictures(Vec<std::path::PathBuf>);
    impl Drop for Pictures {
        fn drop(&mut self) {
            for path in &self.0 {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    let mut pictures = Pictures(vec![]);
    let paths = &mut pictures.0;
    for (i, bytes) in images.into_iter().enumerate() {
        let path = dir.join(format!("snapshot{i}.jpg"));
        let output = path.clone();
        tokio::task::spawn_blocking(move || {
            image::load_from_memory(&bytes)?
                .thumbnail(1024, 1024)
                .to_rgb8()
                .save(output)
        })
        .await
        .map_err(|_| bad())?
        .map_err(|_| err(422, "INVALID_IMAGE"))?;
        paths.push(path);
    }
    if allowed && cache.calls < 20 && cache.last.is_none_or(|x| x.elapsed() >= Duration::from_secs(10)) {
        if let (Some(pick), Ok(_permit)) = (
            pick.or_else(|| app.settings().reviewer).or_else(|| app.last_pick()),
            app.scans.coaches.try_acquire(),
        ) {
            cache.calls += 1;
            cache.last = Some(Instant::now());
            let prompt = serde_json::json!({"telemetry":t,"local":advice}).to_string();
            let call = async {
                if !valid_pick(&app, &pick).await {
                    return None;
                }
                a.session(&app, &sid).ok()?;
                let result = agents::ask(&app, &pick, INSTRUCTIONS, &prompt, paths, |_| {})
                    .await
                    .ok()?;
                if result.len() > 16384 {
                    return None;
                }
                serde_json::from_str::<Advice>(&result).ok().filter(Advice::valid)
            };
            let response = tokio::select! {_=session.cancel.cancelled()=>None,v=tokio::time::timeout(Duration::from_secs(8),call)=>v.ok().flatten()};
            if let Some(ai) = response {
                source = "hybrid";
                advice.ready_to_finish &= ai.ready_to_finish;
                advice.coaching_tip = ai.coaching_tip;
                for w in ai.warnings {
                    if advice.warnings.len() < 32 && !advice.warnings.contains(&w) {
                        advice.warnings.push(w)
                    }
                }
            }
        }
    }
    drop(pictures);
    a.session(&app, &sid)?;
    cache.result = Some((t.seq, digest, advice.clone(), source.into()));
    Ok(reply(t.seq, &advice, source))
}
